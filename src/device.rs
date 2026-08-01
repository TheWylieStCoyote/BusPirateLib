//! The [`BusPirate`] handle: connection, status, and the request plumbing the
//! mode wrappers are built on.

use std::time::Duration;

use crate::bpio_generated::bpio::*;
use crate::error::{Error, Result};
use crate::i2c::{I2c, I2cConfig};
use crate::led::{Led, LedType};
use crate::logic::{Io, Pin};
use crate::onewire::OneWire;
use crate::power::{Power, PsuStatus};
use crate::spi::{Spi, SpiBusHandle, SpiConfig};
use crate::transport::Transport;
use crate::uart::{Uart, UartConfig};

/// BPIO protocol version this crate speaks.
pub const BPIO_VERSION_MAJOR: u8 = 2;
pub const BPIO_VERSION_MINOR: u16 = 0;

const DEFAULT_TIMEOUT: Duration = Duration::from_millis(1000);

/// Dangerous Prototypes USB vendor/product IDs, used by [`BusPirate::find`].
pub const USB_VID: u16 = 0x1209;
pub const USB_PID: u16 = 0x7331;
/// The CDC interface carrying binmode; interface 0 is the terminal.
const BINMODE_INTERFACE: u8 = 2;

/// The error the firmware wrongly reports for a *successful* LED write.
/// See [`BusPirate::led_exchange`].
const LED_MISREPORTED_WRITE: &str = "Protocol request failed";

/// Bit order for modes that can shift either way — SPI, 2-wire and 3-wire.
///
/// The wire protocol carries this as two independent booleans
/// (`mode_bitorder_msb` / `mode_bitorder_lsb`), which can express the
/// contradictory "both" and meaningless "neither". Modelling it as an enum
/// makes those unrepresentable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BitOrder {
    /// Most significant bit first — the usual default.
    #[default]
    MsbFirst,
    /// Least significant bit first.
    LsbFirst,
}

impl BitOrder {
    /// The protocol's `(mode_bitorder_msb, mode_bitorder_lsb)` pair. Exactly
    /// one is always set.
    fn as_flags(self) -> (bool, bool) {
        match self {
            BitOrder::MsbFirst => (true, false),
            BitOrder::LsbFirst => (false, true),
        }
    }
}

/// A Bus Pirate binmode port found by [`BusPirate::find_all`].
///
/// # These cannot reliably tell two devices apart
///
/// Nothing available over USB or BPIO2 uniquely identifies a Bus Pirate:
///
/// - **`usb_serial` is a constant.** The device reports a fixed string
///   (`"6buspirate"` on a Bus Pirate 6), not a per-unit serial, so two of them
///   look identical. Contrast a typical peripheral, which reports something
///   like `"4ADED2F9E3B159B5"`.
/// - **BPIO2 carries no serial at all.** `StatusResponse` has hardware,
///   firmware and build fields, but no unit identifier.
/// - **`port` is not stable.** `/dev/ttyACM*` numbering changes across replugs
///   and reboots, and this hardware re-enumerates readily.
///
/// The device *does* have a unique serial, but it is only reachable through the
/// `i` command on the **terminal** interface, not through BPIO2.
///
/// So with several attached, treat identity as *which USB socket it is plugged
/// into* — stable as long as the cabling is — and not as a property of the
/// device itself. Probe [`BusPirate::status`] after opening if you need to
/// confirm hardware or firmware revision.
/// `#[non_exhaustive]`: identification is an open problem (see above), so this
/// is likely to gain fields — a USB topology path, or a real serial read from
/// the terminal interface.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    /// Serial port path of the binmode interface, e.g. `/dev/ttyACM2`.
    pub port: String,
    /// USB descriptor serial. Constant across units — see the type docs.
    pub usb_serial: Option<String>,
    /// USB product string, e.g. `"Bus Pirate 6"`.
    pub product: Option<String>,
}

impl DeviceInfo {
    /// Open this device.
    pub fn open(&self) -> Result<BusPirate> {
        BusPirate::open(&self.port)
    }

    /// Open this device and confirm it answers BPIO2.
    pub fn open_checked(&self) -> Result<BusPirate> {
        BusPirate::open_checked(&self.port)
    }
}

/// An open connection to a Bus Pirate's BPIO2 binmode port.
pub struct BusPirate {
    transport: Transport,
    /// Transfer limits for the active mode, refreshed on every mode entry.
    /// Zero means "not yet known" and disables the check.
    max_write: u32,
    max_read: u32,
    /// Unsolicited (`is_async`) frames set aside during an exchange.
    async_data: Vec<Vec<u8>>,
}

impl BusPirate {
    /// Open the binmode serial port — the *second* CDC interface, e.g.
    /// `/dev/ttyACM2` on Linux.
    pub fn open(path: &str) -> Result<Self> {
        Self::open_with_timeout(path, DEFAULT_TIMEOUT)
    }

    pub fn open_with_timeout(path: &str, timeout: Duration) -> Result<Self> {
        let mut transport = Transport::open(path, timeout)?;
        // A previous process may have died mid-exchange, leaving a reply or a
        // partial frame in the kernel buffer. Nothing queued before we opened
        // belongs to us, so start from a known-empty stream rather than
        // decoding someone else's leftovers.
        transport.flush_input()?;

        Ok(Self {
            transport,
            max_write: 0,
            max_read: 0,
            async_data: Vec::new(),
        })
    }

    /// Open the port *and* confirm the device is actually speaking BPIO2.
    ///
    /// [`BusPirate::open`] only opens the serial port, so a device sitting in
    /// the wrong binmode surfaces later as a bare timeout on the first real
    /// call. This performs a status query up front and reports what is wrong.
    pub fn open_checked(path: &str) -> Result<Self> {
        let mut bp = Self::open(path)?;
        match bp.status() {
            Ok(_) => Ok(bp),
            Err(Error::Timeout) => Err(Error::NotBpio2 {
                path: path.to_string(),
            }),
            Err(e) => Err(e),
        }
    }

    /// Every Bus Pirate binmode port currently attached.
    ///
    /// Matches the Dangerous Prototypes USB vendor/product IDs and keeps the
    /// *second* CDC interface, which is the binmode port; interface 0 is the
    /// human-facing terminal.
    ///
    /// See [`DeviceInfo`] before relying on this to tell two devices apart —
    /// the short version is that you cannot.
    pub fn find_all() -> Result<Vec<DeviceInfo>> {
        let mut found = Vec::new();

        for port in serialport::available_ports()? {
            if let serialport::SerialPortType::UsbPort(usb) = &port.port_type
                && usb.vid == USB_VID
                && usb.pid == USB_PID
            {
                // Older serialport builds without the interface feature report
                // None, in which case every Bus Pirate port is a candidate.
                let is_binmode = matches!(usb.interface, Some(BINMODE_INTERFACE) | None);
                if is_binmode {
                    found.push(DeviceInfo {
                        port: port.port_name.clone(),
                        usb_serial: usb.serial_number.clone(),
                        product: usb.product.clone(),
                    });
                }
            }
        }

        found.sort_by(|a, b| a.port.cmp(&b.port));
        Ok(found)
    }

    /// Find *the* Bus Pirate binmode port, when there is exactly one.
    ///
    /// Errors rather than guessing when several are attached; use
    /// [`BusPirate::find_all`] then pick one deliberately.
    pub fn find() -> Result<String> {
        let mut found = Self::find_all()?;

        match found.len() {
            1 => Ok(found.remove(0).port),
            0 => {
                // Distinguish "no Bus Pirate" from "a Bus Pirate whose binmode
                // interface did not enumerate", which are different problems.
                let any = serialport::available_ports()?.iter().any(|p| {
                    matches!(&p.port_type,
                        serialport::SerialPortType::UsbPort(u)
                            if u.vid == USB_VID && u.pid == USB_PID)
                });
                Err(Error::NoDevice(if any {
                    "found a Bus Pirate but no binmode interface; \
                     is it enumerating both CDC ports?"
                        .to_string()
                } else {
                    "no Bus Pirate found on any serial port".to_string()
                }))
            }
            _ => Err(Error::NoDevice(format!(
                "{} Bus Pirates attached ({}); use find_all() and pick one",
                found.len(),
                found
                    .iter()
                    .map(|d| d.port.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))),
        }
    }

    /// Largest write the active mode accepts, in bytes. Zero until a mode is entered.
    pub fn max_write(&self) -> u32 {
        self.max_write
    }

    /// Largest read the active mode accepts, in bytes. Zero until a mode is entered.
    pub fn max_read(&self) -> u32 {
        self.max_read
    }

    /// Raise the response timeout — worth doing before an unusually long read.
    pub fn set_timeout(&mut self, timeout: Duration) -> Result<()> {
        self.transport.set_timeout(timeout)
    }

    /// The current response timeout, so callers can raise it and put it back.
    pub fn timeout(&self) -> Duration {
        self.transport.timeout()
    }

    /// Full device status: versions, current mode, PSU, pull-ups, pin state.
    pub fn status(&mut self) -> Result<Status> {
        let raw = self.status_raw()?;
        Ok(Status::from_raw(*raw))
    }

    /// Enter `mode` with the given configuration.
    ///
    /// Mode names come from [`Status::modes_available`] — `"I2C"`, `"SPI"`,
    /// `"UART"` and so on. Prefer [`BusPirate::i2c`] / [`BusPirate::spi`],
    /// which set this up for you.
    pub fn enter_mode(&mut self, mode: &str, config: ModeConfigurationT) -> Result<()> {
        self.configure(ConfigurationRequestT {
            mode: Some(mode.to_string()),
            mode_configuration: Some(Box::new(config)),
            ..Default::default()
        })?;
        // Transfer limits are mode-dependent, so refresh them on every entry.
        let status = self.status()?;
        self.max_write = status.mode_max_write;
        self.max_read = status.mode_max_read;
        log::debug!(
            "entered {mode} (device reports {:?}); limits write={} read={}",
            status.mode_current,
            self.max_write,
            self.max_read
        );
        Ok(())
    }

    /// One I2C transaction: START, `address`+R/W, `write`, an optional read of
    /// `read_len` bytes, and a STOP if `stop`.
    ///
    /// `address` is 7-bit; the firmware sets the read/write bit itself. This is
    /// the low-level entry point shared by [`crate::i2c::I2c`] and the Python
    /// bindings, so the framing lives in exactly one place.
    pub fn i2c_exchange(
        &mut self,
        address: u8,
        write: &[u8],
        read_len: usize,
        stop: bool,
    ) -> Result<Vec<u8>> {
        // +1 for the address byte the firmware expects to lead the buffer.
        self.check_limits(write.len() + 1, read_len)?;

        let mut data_write = Vec::with_capacity(write.len() + 1);
        data_write.push(address << 1);
        data_write.extend_from_slice(write);

        self.transfer(DataRequestT {
            start_main: true,
            data_write: Some(data_write),
            bytes_read: to_u16(read_len)?,
            stop_main: stop,
            ..Default::default()
        })
    }

    /// Probe every non-reserved 7-bit I2C address; returns those that ACK.
    ///
    /// The bus must be powered and pulled up, or every address appears to
    /// acknowledge. See [`crate::i2c::I2c::scan`] for the full caveat.
    pub fn i2c_scan(&mut self) -> Result<Vec<u8>> {
        let mut found = Vec::new();
        for address in 0x08..=0x77u8 {
            // A zero-length write is the conventional presence probe: the
            // target NAKs the address byte if nothing is listening.
            if self.i2c_exchange(address, &[], 0, true).is_ok() {
                found.push(address);
            }
        }
        Ok(found)
    }

    /// One 1-Wire transaction: an optional reset pulse, then `write`, then a
    /// read of `read_len` bytes.
    ///
    /// 1-Wire has no stop condition, and BPIO2 maps the reset pulse onto
    /// `start_main`.
    pub fn onewire_exchange(
        &mut self,
        reset: bool,
        write: &[u8],
        read_len: usize,
    ) -> Result<Vec<u8>> {
        self.check_limits(write.len(), read_len)?;

        self.transfer(DataRequestT {
            start_main: reset,
            data_write: (!write.is_empty()).then(|| write.to_vec()),
            bytes_read: to_u16(read_len)?,
            ..Default::default()
        })
    }

    /// Enter 1-Wire mode and return a bus handle.
    pub fn onewire(&mut self) -> Result<OneWire<'_>> {
        OneWire::new(self)
    }

    /// One UART transaction: transmit `write`, then receive `read_len` bytes.
    ///
    /// UART has no framing conditions, so neither start nor stop is set.
    pub fn uart_exchange(&mut self, write: &[u8], read_len: usize) -> Result<Vec<u8>> {
        self.check_limits(write.len(), read_len)?;

        self.transfer(DataRequestT {
            data_write: (!write.is_empty()).then(|| write.to_vec()),
            bytes_read: to_u16(read_len)?,
            ..Default::default()
        })
    }

    /// Enter UART mode and return a handle.
    pub fn uart(&mut self, config: UartConfig) -> Result<Uart<'_>> {
        Uart::new(self, config)
    }

    /// One LED transaction: `data` framed by `start` and `stop`.
    ///
    /// For WS2812 and the on-board LED the framing is the reset pulse; for
    /// APA102 it is the start and end frames.
    ///
    /// # A firmware bug is worked around here
    ///
    /// `bpio_led_transaction` ends with `return bytes_written`, but its caller
    /// treats any non-zero return as a failure:
    ///
    /// ```text
    /// else if(bpio_handler(&request, data_write, data_read)){
    ///     ... error = "Protocol request failed";
    /// ```
    ///
    /// So every LED write of one byte or more is reported as failed *because*
    /// it succeeded, while a zero-byte write returns 0 and is reported as OK.
    /// The pixels are written before that return, so the hardware does update —
    /// confirmed visually on a Bus Pirate 6, where the on-board LED changed
    /// colour on a write that reported failure.
    ///
    /// The handler has no failure path at all — it cannot return anything but a
    /// byte count — so in LED mode this exact message never signals a real
    /// error, and swallowing it hides nothing. If the firmware is fixed to
    /// return 0, successful writes stop producing it and this becomes dead
    /// code rather than a mask.
    pub fn led_exchange(&mut self, data: &[u8], start: bool, stop: bool) -> Result<()> {
        self.check_limits(data.len(), 0)?;

        let result = self.transfer(DataRequestT {
            start_main: start,
            data_write: (!data.is_empty()).then(|| data.to_vec()),
            stop_main: stop,
            ..Default::default()
        });

        match result {
            // Only for a write that actually carried data: a zero-byte
            // transaction reports honestly and is left alone.
            Err(Error::Device(msg)) if !data.is_empty() && msg == LED_MISREPORTED_WRITE => {
                // Logged because this is the one place the crate ignores a
                // device-reported error; if LED writes ever misbehave, this
                // line is the first thing to look at.
                log::debug!(
                    "ignoring the firmware's bogus {msg:?} for a {}-byte LED write",
                    data.len()
                );
                Ok(())
            }
            other => other.map(|_| ()),
        }
    }

    /// Enter LED mode and return a chain handle.
    pub fn led(&mut self, led_type: LedType) -> Result<Led<'_>> {
        Led::new(self, led_type)
    }

    /// One SPI transaction: `write` then a read of `read_len` bytes, with
    /// `start`/`stop` driving chip select.
    ///
    /// Low-level entry point shared by [`crate::spi::Spi`] and the Python
    /// bindings.
    /// One simultaneous bidirectional SPI transfer: every byte written yields
    /// a byte read, in the same clock cycles.
    ///
    /// This uses `start_alt`, which the schema describes only as an "alternate
    /// start condition". In the firmware's SPI handler it selects a different
    /// write loop, one that captures the received byte for each byte sent
    /// (`bpio_spi.c`) — so full duplex was always available and this crate
    /// simply never asked for it.
    ///
    /// `start_alt` also asserts chip select, so a transfer always begins with
    /// CS active; `stop` controls whether it is released afterwards.
    pub fn spi_transfer(&mut self, write: &[u8], stop: bool) -> Result<Vec<u8>> {
        self.check_limits(write.len(), write.len())?;

        self.transfer(DataRequestT {
            start_alt: true,
            data_write: (!write.is_empty()).then(|| write.to_vec()),
            bytes_read: 0,
            stop_alt: stop,
            ..Default::default()
        })
    }

    pub fn spi_exchange(
        &mut self,
        write: &[u8],
        read_len: usize,
        start: bool,
        stop: bool,
    ) -> Result<Vec<u8>> {
        self.check_limits(write.len(), read_len)?;

        self.transfer(DataRequestT {
            start_main: start,
            data_write: (!write.is_empty()).then(|| write.to_vec()),
            bytes_read: to_u16(read_len)?,
            stop_main: stop,
            ..Default::default()
        })
    }

    fn check_limits(&self, write_len: usize, read_len: usize) -> Result<()> {
        if self.max_write > 0 && write_len as u64 > self.max_write as u64 {
            return Err(Error::TransferTooLarge {
                direction: "write",
                got: write_len,
                limit: self.max_write,
            });
        }
        if self.max_read > 0 && read_len as u64 > self.max_read as u64 {
            return Err(Error::TransferTooLarge {
                direction: "read",
                got: read_len,
                limit: self.max_read,
            });
        }
        Ok(())
    }

    /// Enter I2C mode and return a bus handle.
    pub fn i2c(&mut self, config: I2cConfig) -> Result<I2c<'_>> {
        I2c::new(self, config)
    }

    /// Enter SPI mode and return a handle that drives chip select for you,
    /// implementing [`embedded_hal::spi::SpiDevice`].
    pub fn spi(&mut self, config: SpiConfig) -> Result<Spi<'_>> {
        Spi::new(self, config)
    }

    /// Enter SPI mode and return a CS-less bus handle, implementing
    /// [`embedded_hal::spi::SpiBus`].
    ///
    /// Chip select is left alone, so something else must sequence it — see
    /// [`SpiBusHandle`] for why that cannot be another pin on this same device.
    /// Most callers want [`BusPirate::spi`] instead.
    pub fn spi_bus(&mut self, config: SpiConfig) -> Result<SpiBusHandle<'_>> {
        SpiBusHandle::new(self, config)
    }

    /// Power supply and pull-up control. Independent of the active bus mode.
    pub fn power(&mut self) -> Power<'_> {
        Power::new(self)
    }

    /// Direct pin direction/level access and ADC sampling.
    pub fn io(&mut self) -> Io<'_> {
        Io::new(self)
    }

    /// A single IO pin as an `embedded-hal` digital pin (`OutputPin` /
    /// `InputPin`), so GPIO driver crates work against the Bus Pirate.
    ///
    /// `index` is 0-7. Borrows the device, so only one pin handle exists at a
    /// time — each operation is a round trip anyway.
    pub fn pin(&mut self, index: u8) -> Result<Pin<'_>> {
        Pin::new(self, index)
    }

    /// Reset the Bus Pirate. The connection is dropped; reopen afterwards.
    pub fn reset(&mut self) -> Result<()> {
        self.configure(ConfigurationRequestT {
            hardware_reset: true,
            ..Default::default()
        })
    }

    /// Set the bit order used by the active mode.
    ///
    /// Only meaningful for modes that can shift either way (SPI, 2-wire,
    /// 3-wire); the others ignore it.
    pub fn set_bit_order(&mut self, order: BitOrder) -> Result<()> {
        let (msb, lsb) = order.as_flags();
        self.configure(ConfigurationRequestT {
            mode_bitorder_msb: msb,
            mode_bitorder_lsb: lsb,
            ..Default::default()
        })
    }

    /// Read back the active mode's bit order.
    pub fn bit_order(&mut self) -> Result<BitOrder> {
        Ok(if self.status()?.mode_bitorder_msb {
            BitOrder::MsbFirst
        } else {
            BitOrder::LsbFirst
        })
    }

    // The schema's `hardware_selftest` flag is deliberately not exposed. The
    // firmware accepts it but never runs a test:
    //
    //     uint8_t selftest_result = false; //cmd_mcu_selftest();
    //
    // The call is commented out and the result hardcoded, so the error branch
    // is unreachable and the request always reports success. Measured at 1.4 ms
    // on a Bus Pirate 6 — a bare round trip, not a hardware test. Exposing it
    // would hand callers a self-test that always passes without testing
    // anything, which is worse than not having one. Use `~` on the terminal
    // until the firmware implements it; then this becomes a few lines.

    /// Print a string on the device's terminal display.
    pub fn print(&mut self, text: &str) -> Result<()> {
        self.configure(ConfigurationRequestT {
            print_string: Some(text.to_string()),
            ..Default::default()
        })
    }

    // --- request plumbing, shared by the mode wrappers -------------------

    pub(crate) fn status_raw(&mut self) -> Result<Box<StatusResponseT>> {
        let contents = RequestPacketContentsT::StatusRequest(Box::new(StatusRequestT {
            // An empty query list means "everything".
            ..Default::default()
        }));
        match self.exchange(contents, ResponseKind::Status)? {
            ResponsePacketContentsT::StatusResponse(s) => {
                check(s.error.as_deref())?;
                Ok(s)
            }
            _ => Err(Error::UnexpectedResponse {
                expected: "StatusResponse",
            }),
        }
    }

    pub(crate) fn configure(&mut self, request: ConfigurationRequestT) -> Result<()> {
        match self.exchange(
            RequestPacketContentsT::ConfigurationRequest(Box::new(request)),
            ResponseKind::Configuration,
        )? {
            ResponsePacketContentsT::ConfigurationResponse(r) => check(r.error.as_deref()),
            _ => Err(Error::UnexpectedResponse {
                expected: "ConfigurationResponse",
            }),
        }
    }

    pub(crate) fn transfer(&mut self, request: DataRequestT) -> Result<Vec<u8>> {
        match self.exchange(
            RequestPacketContentsT::DataRequest(Box::new(request)),
            ResponseKind::Data,
        )? {
            ResponsePacketContentsT::DataResponse(r) => {
                check(r.error.as_deref())?;
                Ok(r.data_read.unwrap_or_default())
            }
            _ => Err(Error::UnexpectedResponse {
                expected: "DataResponse",
            }),
        }
    }

    /// Unsolicited frames received while waiting for a reply, oldest first.
    ///
    /// BPIO 2.2 added `is_async` on `DataResponse` to mark data the device
    /// sends on its own (streaming UART receive, for example) rather than as
    /// an answer to a request. Those are set aside here so they cannot be
    /// mistaken for a reply; drain them with this.
    pub fn take_async_data(&mut self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.async_data)
    }

    /// True if any unsolicited data is waiting.
    pub fn has_async_data(&self) -> bool {
        !self.async_data.is_empty()
    }

    /// Listen for unsolicited frames for up to `timeout`, **sending nothing**.
    ///
    /// This is the only correct way to monitor a stream, and the "sending
    /// nothing" is the whole point. The firmware emits async frames from
    /// `bpio_check_async_data`, which it runs only when the host has no request
    /// outstanding:
    ///
    /// ```text
    /// // Check for async data if no request is pending
    /// if (!tud_cdc_n_available(CDC_INTF)) { ... bpio_check_async_data(B, buf); }
    /// ```
    ///
    /// So polling with read requests actively *suppresses* the very data it is
    /// trying to collect. Call this instead, in a loop, and send nothing else.
    ///
    /// Returns an empty vector when nothing arrived; that is the ordinary case
    /// for a quiet line, not an error. Any solicited reply that turns up (a
    /// late answer to a request that already timed out) is discarded, since by
    /// definition nobody is waiting for it.
    ///
    /// Verified present in firmware `d821f13`, which reports itself as BPIO 2.0
    /// even though `is_async` is documented as a 2.2 addition — so do not gate
    /// use of this on the reported version.
    pub fn poll_async(&mut self, timeout: Duration) -> Result<Vec<Vec<u8>>> {
        let previous = self.transport.timeout();
        self.transport.set_timeout(timeout)?;
        let result = self.transport.recv();
        // Put the caller's timeout back before anything can return early.
        self.transport.set_timeout(previous)?;

        let frame = match result {
            Ok(frame) => frame,
            // Nothing arrived in the window. Expected, not a failure.
            Err(Error::Timeout) => return Ok(self.take_async_data()),
            Err(e) => return Err(e),
        };

        let parsed = root_as_response_packet(&frame)?.unpack();
        check(parsed.error.as_deref())?;
        match parsed.contents {
            ResponsePacketContentsT::DataResponse(r) if r.is_async => {
                let data = r.data_read.unwrap_or_default();
                log::debug!("received {} bytes of unsolicited data", data.len());
                self.async_data.push(data);
            }
            other => log::warn!(
                "discarding an unexpected {} while listening — probably a late \
                 reply to an abandoned request",
                response_kind_name(&other)
            ),
        }
        Ok(self.take_async_data())
    }

    fn exchange(
        &mut self,
        contents: RequestPacketContentsT,
        expected: ResponseKind,
    ) -> Result<ResponsePacketContentsT> {
        let packet = RequestPacketT {
            version_major: BPIO_VERSION_MAJOR,
            minimum_version_minor: BPIO_VERSION_MINOR,
            contents,
        };

        let mut fbb = flatbuffers::FlatBufferBuilder::new();
        let root = packet.pack(&mut fbb);
        fbb.finish(root, None);
        self.transport.send(fbb.finished_data())?;

        // Two kinds of frame can turn up before the reply, and consuming either
        // as "the answer" desyncs the stream permanently — every later exchange
        // would read the previous request's response.
        //
        //   1. Unsolicited data (`is_async`), e.g. UART receive. Stashed.
        //   2. A late answer to an earlier request that timed out. Its type
        //      will not match what we just asked for, so it is discarded.
        //
        // Case 2 is not hypothetical: a UART read that times out on a quiet
        // line is answered afterwards, and without this the next call fails
        // with UnexpectedResponse.
        loop {
            let response = match self.transport.recv() {
                Ok(r) => r,
                Err(e) => {
                    // This request may still be answered after we give up, so
                    // drop anything already buffered. The type check above
                    // handles a reply that arrives after this point.
                    let _ = self.transport.flush_input();
                    return Err(e);
                }
            };

            let parsed = root_as_response_packet(&response)?.unpack();
            check(parsed.error.as_deref())?;

            if let ResponsePacketContentsT::DataResponse(r) = &parsed.contents
                && r.is_async
            {
                let data = r.data_read.clone().unwrap_or_default();
                log::debug!("stashed {} bytes of unsolicited data", data.len());
                self.async_data.push(data);
                continue;
            }

            if !expected.matches(&parsed.contents) {
                // Almost certainly a late answer to a request that already timed
                // out. Worth a warning: it means an earlier call gave up, and
                // seeing this is how you'd notice.
                log::warn!(
                    "discarding a {} while waiting for a {expected:?} — \
                     probably a late reply to an abandoned request",
                    response_kind_name(&parsed.contents)
                );
                continue;
            }
            return Ok(parsed.contents);
        }
    }
}

/// Which response variant a request expects, so stale replies left over from a
/// timed-out request can be recognised and discarded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResponseKind {
    Status,
    Configuration,
    Data,
}

/// The variant actually received, for log messages.
fn response_kind_name(contents: &ResponsePacketContentsT) -> &'static str {
    match contents {
        ResponsePacketContentsT::StatusResponse(_) => "StatusResponse",
        ResponsePacketContentsT::ConfigurationResponse(_) => "ConfigurationResponse",
        ResponsePacketContentsT::DataResponse(_) => "DataResponse",
        ResponsePacketContentsT::NONE => "NONE",
    }
}

impl ResponseKind {
    fn matches(self, contents: &ResponsePacketContentsT) -> bool {
        matches!(
            (self, contents),
            (
                ResponseKind::Status,
                ResponsePacketContentsT::StatusResponse(_)
            ) | (
                ResponseKind::Configuration,
                ResponsePacketContentsT::ConfigurationResponse(_)
            ) | (ResponseKind::Data, ResponsePacketContentsT::DataResponse(_))
        )
    }
}

/// `bytes_read` is a 16-bit field in the schema.
fn to_u16(read_len: usize) -> Result<u16> {
    u16::try_from(read_len).map_err(|_| {
        Error::Device(format!(
            "read of {read_len} bytes exceeds the 65535-byte field width"
        ))
    })
}

/// Treat a non-empty `error` string anywhere in the response as a failure.
fn check(error: Option<&str>) -> Result<()> {
    match error {
        Some(e) if !e.is_empty() => Err(Error::Device(e.to_string())),
        _ => Ok(()),
    }
}

/// A snapshot of everything the device reports about itself.
/// # Non-exhaustive
///
/// This mirrors the BPIO2 `StatusResponse`, and upstream is actively extending
/// that schema — the device reports 2.0 while the published schema is at 2.2.
/// Regenerating could add fields, so the struct is `#[non_exhaustive]` to keep
/// that a minor change rather than breaking downstream struct literals.
#[non_exhaustive]
#[derive(Debug, Clone)]
pub struct Status {
    pub bpio_version: (u8, u16),
    pub hardware_version: (u8, u8),
    pub firmware_version: (u8, u8),
    pub firmware_git_hash: Option<String>,
    pub firmware_date: Option<String>,
    pub modes_available: Vec<String>,
    pub mode_current: Option<String>,
    pub mode_pin_labels: Vec<String>,
    pub mode_bitorder_msb: bool,
    pub mode_max_packet_size: u32,
    pub mode_max_write: u32,
    pub mode_max_read: u32,
    pub psu: PsuStatus,
    pub pullup_enabled: bool,
    /// Measured voltage on each IO pin, in millivolts.
    pub adc_mv: Vec<u32>,
    /// Bit per IO pin: 1 = output, 0 = input.
    pub io_direction: u8,
    /// Bit per IO pin: 1 = high, 0 = low.
    pub io_value: u8,
    pub disk_size_mb: f32,
    pub disk_used_mb: f32,
    pub led_count: u8,
}

impl Status {
    pub(crate) fn from_raw(r: StatusResponseT) -> Self {
        Self {
            bpio_version: (r.version_flatbuffers_major, r.version_flatbuffers_minor),
            hardware_version: (r.version_hardware_major, r.version_hardware_minor),
            firmware_version: (r.version_firmware_major, r.version_firmware_minor),
            firmware_git_hash: r.version_firmware_git_hash,
            firmware_date: r.version_firmware_date,
            modes_available: r.modes_available.unwrap_or_default(),
            mode_current: r.mode_current,
            mode_pin_labels: r.mode_pin_labels.unwrap_or_default(),
            mode_bitorder_msb: r.mode_bitorder_msb,
            mode_max_packet_size: r.mode_max_packet_size,
            mode_max_write: r.mode_max_write,
            mode_max_read: r.mode_max_read,
            psu: PsuStatus {
                enabled: r.psu_enabled,
                set_mv: r.psu_set_mv,
                set_ma: r.psu_set_ma,
                measured_mv: r.psu_measured_mv,
                measured_ma: r.psu_measured_ma,
                current_error: r.psu_current_error,
            },
            pullup_enabled: r.pullup_enabled,
            adc_mv: r.adc_mv.unwrap_or_default(),
            io_direction: r.io_direction,
            io_value: r.io_value,
            disk_size_mb: r.disk_size_mb,
            disk_used_mb: r.disk_used_mb,
            led_count: r.led_count,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The wire protocol carries bit order as two independent booleans, which
    /// can express "both" and "neither". The enum exists to make those
    /// unrepresentable, so check the mapping actually holds that invariant.
    #[test]
    fn bit_order_always_sets_exactly_one_flag() {
        for order in [BitOrder::MsbFirst, BitOrder::LsbFirst] {
            let (msb, lsb) = order.as_flags();
            assert!(msb ^ lsb, "{order:?} must set exactly one of msb/lsb");
        }
        assert_eq!(BitOrder::MsbFirst.as_flags(), (true, false));
        assert_eq!(BitOrder::LsbFirst.as_flags(), (false, true));
    }

    #[test]
    fn msb_first_is_the_default() {
        assert_eq!(BitOrder::default(), BitOrder::MsbFirst);
    }
}
