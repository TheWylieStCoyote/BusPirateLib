//! UART mode.
//!
//! Unlike I2C, SPI and 1-Wire, UART has no framing conditions: a transaction
//! is just `data_write` and/or `bytes_read`, with `start`/`stop` unused.
//!
//! # The supply must be on
//!
//! **Enable the power supply before expecting to receive anything.** The IO
//! pins run through direction buffers that are unpowered when the supply is
//! off, so TX does not drive and RX reads nothing. The failure is silent: reads
//! return `Protocol request failed`, which is the firmware's generic string for
//! "my receive timeout expired", and looks exactly like a wiring fault.
//!
//! Measured with a jumper from IO4 to IO5: supply off, no byte ever arrives;
//! supply on, the loopback is byte-exact.
//!
//! # Unsolicited receive
//!
//! UART is the one mode where the device sends data you did not ask for. Bytes
//! arriving on RX are pushed as `DataResponse` frames flagged `is_async`, which
//! the transport sets aside rather than mistaking for a reply. Drain them with
//! [`Uart::monitor`], which waits, or [`Uart::read_async`], which does not.
//!
//! A spurious leading `0x00` sometimes appears on the receive path after
//! entering UART mode. It showed up on four consecutive runs and then on none
//! of the next ten, across mode transitions, resets and power cycles, so the
//! trigger is not known. It has only ever been seen through the unsolicited
//! route, never through an immediate `read` or `write_read`. Treat a lone
//! leading NUL from [`Uart::monitor`] as suspect rather than as data.

use std::collections::VecDeque;
use std::time::Duration;

use crate::bpio_generated::bpio::ModeConfigurationT;
use crate::device::BusPirate;
use crate::error::{Error, Result};

pub const MODE_NAME: &str = "UART";

/// Parity setting.
///
/// The wire protocol carries this as a single bool, so only these two are
/// expressible; odd parity is not available.
/// `#[non_exhaustive]`: the protocol carries a bool today, but odd parity would
/// be the obvious addition if that ever widens.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Parity {
    #[default]
    None,
    Even,
}

#[derive(Debug, Clone, Copy)]
pub struct UartConfig {
    /// Baud rate.
    pub baud: u32,
    /// Data bits, 5-8.
    pub data_bits: u8,
    pub parity: Parity,
    /// Stop bits, 1 or 2.
    pub stop_bits: u8,
    /// Hardware flow control (RTS/CTS on IO6/IO7).
    pub flow_control: bool,
    /// Invert the TX and RX signals.
    pub signal_inversion: bool,
}

impl Default for UartConfig {
    fn default() -> Self {
        Self {
            baud: 115_200,
            data_bits: 8,
            parity: Parity::None,
            stop_bits: 1,
            flow_control: false,
            signal_inversion: false,
        }
    }
}

impl UartConfig {
    /// Translate into the wire-level mode configuration.
    pub(crate) fn to_mode_configuration(self) -> ModeConfigurationT {
        ModeConfigurationT {
            speed: self.baud,
            data_bits: self.data_bits,
            parity: self.parity == Parity::Even,
            stop_bits: self.stop_bits,
            flow_control: self.flow_control,
            signal_inversion: self.signal_inversion,
            ..Default::default()
        }
    }

    fn validate(&self) -> Result<()> {
        if !(5..=8).contains(&self.data_bits) {
            return Err(Error::Device(format!(
                "data_bits must be 5-8, got {}",
                self.data_bits
            )));
        }
        if !(1..=2).contains(&self.stop_bits) {
            return Err(Error::Device(format!(
                "stop_bits must be 1 or 2, got {}",
                self.stop_bits
            )));
        }
        if self.baud == 0 {
            return Err(Error::Device("baud must be non-zero".to_string()));
        }
        Ok(())
    }
}

/// A UART. Borrows the [`BusPirate`] so no other mode can be active at once.
///
/// Pins are TX on IO4, RX on IO5, and with flow control CTS on IO6 and RTS on
/// IO7.
///
/// Implements [`embedded_io::Read`] and [`embedded_io::Write`], which is what
/// generic byte-stream code expects since embedded-hal 1.0 dropped its own
/// serial traits.
pub struct Uart<'a> {
    bp: &'a mut BusPirate,
    /// Bytes received but not yet handed to a caller.
    ///
    /// `embedded_io::Read` must return as soon as *any* data is available,
    /// while BPIO2 only offers "read exactly N". Buffering bridges the two:
    /// unsolicited data lands here in whole frames and is then drained in
    /// whatever sizes the caller asks for.
    rx: VecDeque<u8>,
}

impl<'a> Uart<'a> {
    pub(crate) fn new(bp: &'a mut BusPirate, config: UartConfig) -> Result<Self> {
        config.validate()?;

        let status = bp.status()?;
        if !status
            .modes_available
            .iter()
            .any(|m| m.eq_ignore_ascii_case(MODE_NAME))
        {
            return Err(Error::ModeUnavailable {
                requested: MODE_NAME.to_string(),
                available: status.modes_available,
            });
        }

        bp.enter_mode(MODE_NAME, config.to_mode_configuration())?;
        Ok(Self {
            bp,
            rx: VecDeque::new(),
        })
    }

    /// Transmit `data`.
    pub fn write(&mut self, data: &[u8]) -> Result<()> {
        self.bp.uart_exchange(data, 0)?;
        Ok(())
    }

    /// Receive exactly `buf.len()` bytes.
    ///
    /// **Set the timeout to at least one second per byte first.** The firmware
    /// waits up to 1 s for *each* byte, resetting that clock every time one
    /// arrives, so a 16-byte read can legitimately take 16 s. A host timeout
    /// shorter than the device's leaves the stream offset rather than merely
    /// failing: the device is still blocked when the next request is sent, and
    /// the firmware's reader drains several queued requests in one go and
    /// answers only the first, discarding the rest unanswered. Symptom is a run
    /// of timeouts followed by `Protocol request failed`.
    ///
    /// Note also that a device-side timeout **discards the bytes it already
    /// collected** (`data_read_truncate(B, 0)`). They are gone from the UART
    /// FIFO, not merely delayed.
    ///
    /// For a line whose traffic you do not control, use [`Uart::monitor`]
    /// instead; this call is for request/response protocols where the reply
    /// length is known.
    pub fn read(&mut self, buf: &mut [u8]) -> Result<()> {
        let data = self.bp.uart_exchange(&[], buf.len())?;
        fill(buf, data)
    }

    /// Transmit `write`, then receive exactly `read.len()` bytes.
    pub fn write_read(&mut self, write: &[u8], read: &mut [u8]) -> Result<()> {
        let data = self.bp.uart_exchange(write, read.len())?;
        fill(read, data)
    }

    /// Listen for unsolicited receive data for up to `timeout`, sending
    /// nothing. Returns an empty vector if the line stayed quiet.
    ///
    /// **This is the only workable way to monitor a UART**, and the reason is
    /// the firmware's, not this crate's. There is no non-blocking read and no
    /// way to ask how many bytes are buffered: `bytes_read: N` blocks until all
    /// N arrive. Polling with small reads therefore does not work — see
    /// [`Uart::read`] for what it costs — and worse, it suppresses the async
    /// push, which the firmware performs only while no request is outstanding.
    ///
    /// Call this in a loop and send nothing else.
    pub fn monitor(&mut self, timeout: Duration) -> Result<Vec<Vec<u8>>> {
        self.bp.poll_async(timeout)
    }

    /// Take any unsolicited received data that has arrived so far, oldest
    /// first, without waiting.
    ///
    /// These are the `is_async` frames the device pushes when bytes land on RX.
    /// They accumulate only as a side effect of *other* requests, so a loop
    /// that calls nothing but this can never see anything. Use it to pick up
    /// what arrived alongside traffic you were sending anyway; to monitor a
    /// line, use [`Uart::monitor`], which waits.
    pub fn read_async(&mut self) -> Vec<Vec<u8>> {
        self.bp.take_async_data()
    }

    /// True if unsolicited received data is waiting.
    pub fn has_async_data(&self) -> bool {
        self.bp.has_async_data()
    }
}

fn fill(buf: &mut [u8], data: Vec<u8>) -> Result<()> {
    if data.len() != buf.len() {
        return Err(Error::ShortRead {
            got: data.len(),
            expected: buf.len(),
        });
    }
    buf.copy_from_slice(&data);
    Ok(())
}

// --- embedded-io --------------------------------------------------------

impl embedded_io::Error for Error {
    fn kind(&self) -> embedded_io::ErrorKind {
        match self {
            Error::Timeout => embedded_io::ErrorKind::TimedOut,
            // embedded_io::ErrorKind has no From<std::io::ErrorKind>, so map
            // the ones that carry the same meaning and widen the rest.
            Error::Io(e) => match e.kind() {
                std::io::ErrorKind::TimedOut => embedded_io::ErrorKind::TimedOut,
                std::io::ErrorKind::NotFound => embedded_io::ErrorKind::NotFound,
                std::io::ErrorKind::PermissionDenied => embedded_io::ErrorKind::PermissionDenied,
                std::io::ErrorKind::BrokenPipe => embedded_io::ErrorKind::BrokenPipe,
                std::io::ErrorKind::Interrupted => embedded_io::ErrorKind::Interrupted,
                _ => embedded_io::ErrorKind::Other,
            },
            _ => embedded_io::ErrorKind::Other,
        }
    }
}

impl embedded_io::ErrorType for Uart<'_> {
    type Error = Error;
}

impl embedded_io::Read for Uart<'_> {
    /// Read what is available, blocking only until at least one byte is.
    ///
    /// Unsolicited frames are drained first, since they cost nothing. Only when
    /// nothing is buffered does this fall back to asking the device for a
    /// single byte — which is one round trip, so a caller reading a long
    /// message byte-by-byte will be slow. Prefer [`Uart::read`] when the length
    /// is known in advance; it fetches the whole lot in one exchange.
    fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }

        if self.rx.is_empty() {
            for frame in self.bp.take_async_data() {
                self.rx.extend(frame);
            }
        }

        // Still nothing, so block for the smallest amount that satisfies the
        // contract rather than guessing at how much is coming.
        if self.rx.is_empty() {
            let one = self.bp.uart_exchange(&[], 1)?;
            self.rx.extend(one);
        }

        let n = buf.len().min(self.rx.len());
        for slot in buf.iter_mut().take(n) {
            *slot = self.rx.pop_front().expect("length checked above");
        }
        Ok(n)
    }
}

impl embedded_io::Write for Uart<'_> {
    /// Transmits the whole buffer; short writes do not occur.
    fn write(&mut self, buf: &[u8]) -> Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        self.bp.uart_exchange(buf, 0)?;
        Ok(buf.len())
    }

    /// A no-op: nothing is buffered on the host side, and the device has
    /// already transmitted by the time a write returns.
    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_115200_8n1() {
        let c = UartConfig::default();
        assert_eq!(c.baud, 115_200);
        assert_eq!(c.data_bits, 8);
        assert_eq!(c.parity, Parity::None);
        assert_eq!(c.stop_bits, 1);
        assert!(!c.flow_control);
        assert!(c.validate().is_ok());
    }

    #[test]
    fn parity_maps_onto_the_protocol_bool() {
        assert!(!UartConfig::default().to_mode_configuration().parity);
        let even = UartConfig {
            parity: Parity::Even,
            ..Default::default()
        };
        assert!(even.to_mode_configuration().parity);
    }

    #[test]
    fn config_is_carried_through_verbatim() {
        let c = UartConfig {
            baud: 9600,
            data_bits: 7,
            parity: Parity::Even,
            stop_bits: 2,
            flow_control: true,
            signal_inversion: true,
        };
        let m = c.to_mode_configuration();
        assert_eq!(m.speed, 9600);
        assert_eq!(m.data_bits, 7);
        assert_eq!(m.stop_bits, 2);
        assert!(m.parity && m.flow_control && m.signal_inversion);
    }

    #[test]
    fn out_of_range_framing_is_rejected() {
        for bits in [0u8, 4, 9] {
            let c = UartConfig {
                data_bits: bits,
                ..Default::default()
            };
            assert!(c.validate().is_err(), "data_bits {bits} should be rejected");
        }
        for stop in [0u8, 3] {
            let c = UartConfig {
                stop_bits: stop,
                ..Default::default()
            };
            assert!(c.validate().is_err(), "stop_bits {stop} should be rejected");
        }
        let c = UartConfig {
            baud: 0,
            ..Default::default()
        };
        assert!(c.validate().is_err());
    }
}
