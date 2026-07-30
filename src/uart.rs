//! UART mode.
//!
//! Unlike I2C, SPI and 1-Wire, UART has no framing conditions: a transaction
//! is just `data_write` and/or `bytes_read`, with `start`/`stop` unused.
//!
//! # Unsolicited receive
//!
//! UART is the one mode where the device sends data you did not ask for. Bytes
//! arriving on RX are pushed as `DataResponse` frames flagged `is_async`, which
//! the transport sets aside rather than mistaking for a reply. Drain them with
//! [`Uart::read_async`].

use crate::bpio_generated::bpio::ModeConfigurationT;
use crate::device::BusPirate;
use crate::error::{Error, Result};

pub const MODE_NAME: &str = "UART";

/// Parity setting.
///
/// The wire protocol carries this as a single bool, so only these two are
/// expressible; odd parity is not available.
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
pub struct Uart<'a> {
    bp: &'a mut BusPirate,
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
        Ok(Self { bp })
    }

    /// Transmit `data`.
    pub fn write(&mut self, data: &[u8]) -> Result<()> {
        self.bp.uart_exchange(data, 0)?;
        Ok(())
    }

    /// Receive exactly `buf.len()` bytes.
    ///
    /// The device answers when it has that many, so with a quiet line this
    /// blocks until the response timeout expires and returns
    /// [`Error::Timeout`]. Raise it with [`BusPirate::set_timeout`] when
    /// waiting on a slow talker, or prefer [`Uart::read_async`], which returns
    /// whatever has already arrived without waiting.
    pub fn read(&mut self, buf: &mut [u8]) -> Result<()> {
        let data = self.bp.uart_exchange(&[], buf.len())?;
        fill(buf, data)
    }

    /// Transmit `write`, then receive exactly `read.len()` bytes.
    pub fn write_read(&mut self, write: &[u8], read: &mut [u8]) -> Result<()> {
        let data = self.bp.uart_exchange(write, read.len())?;
        fill(read, data)
    }

    /// Take any unsolicited received data that has arrived so far, oldest
    /// first, without waiting.
    ///
    /// These are the `is_async` frames the device pushes when bytes land on RX.
    /// They accumulate as a side effect of other requests, so poll this
    /// alongside whatever else you are doing.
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
