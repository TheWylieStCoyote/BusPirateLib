//! The [`BusPirate`] handle: connection, status, and the request plumbing the
//! mode wrappers are built on.

use std::time::Duration;

use crate::bpio_generated::bpio::*;
use crate::error::{Error, Result};
use crate::i2c::{I2c, I2cConfig};
use crate::logic::Io;
use crate::power::{Power, PsuStatus};
use crate::spi::{Spi, SpiConfig};
use crate::transport::Transport;

/// BPIO protocol version this crate speaks.
pub const BPIO_VERSION_MAJOR: u8 = 2;
pub const BPIO_VERSION_MINOR: u16 = 0;

const DEFAULT_TIMEOUT: Duration = Duration::from_millis(1000);

/// An open connection to a Bus Pirate's BPIO2 binmode port.
pub struct BusPirate {
    transport: Transport,
}

impl BusPirate {
    /// Open the binmode serial port — the *second* CDC interface, e.g.
    /// `/dev/ttyACM2` on Linux.
    pub fn open(path: &str) -> Result<Self> {
        Self::open_with_timeout(path, DEFAULT_TIMEOUT)
    }

    pub fn open_with_timeout(path: &str, timeout: Duration) -> Result<Self> {
        Ok(Self {
            transport: Transport::open(path, timeout)?,
        })
    }

    /// Raise the response timeout — worth doing before long reads or a self-test.
    pub fn set_timeout(&mut self, timeout: Duration) -> Result<()> {
        self.transport.set_timeout(timeout)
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
        })
    }

    /// Enter I2C mode and return a bus handle.
    pub fn i2c(&mut self, config: I2cConfig) -> Result<I2c<'_>> {
        I2c::new(self, config)
    }

    /// Enter SPI mode and return a bus handle.
    pub fn spi(&mut self, config: SpiConfig) -> Result<Spi<'_>> {
        Spi::new(self, config)
    }

    /// Power supply and pull-up control. Independent of the active bus mode.
    pub fn power(&mut self) -> Power<'_> {
        Power::new(self)
    }

    /// Direct pin direction/level access and ADC sampling.
    pub fn io(&mut self) -> Io<'_> {
        Io::new(self)
    }

    /// Reset the Bus Pirate. The connection is dropped; reopen afterwards.
    pub fn reset(&mut self) -> Result<()> {
        self.configure(ConfigurationRequestT {
            hardware_reset: true,
            ..Default::default()
        })
    }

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
        match self.exchange(contents)? {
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
        match self.exchange(RequestPacketContentsT::ConfigurationRequest(Box::new(
            request,
        )))? {
            ResponsePacketContentsT::ConfigurationResponse(r) => check(r.error.as_deref()),
            _ => Err(Error::UnexpectedResponse {
                expected: "ConfigurationResponse",
            }),
        }
    }

    pub(crate) fn transfer(&mut self, request: DataRequestT) -> Result<Vec<u8>> {
        match self.exchange(RequestPacketContentsT::DataRequest(Box::new(request)))? {
            ResponsePacketContentsT::DataResponse(r) => {
                check(r.error.as_deref())?;
                Ok(r.data_read.unwrap_or_default())
            }
            _ => Err(Error::UnexpectedResponse {
                expected: "DataResponse",
            }),
        }
    }

    fn exchange(&mut self, contents: RequestPacketContentsT) -> Result<ResponsePacketContentsT> {
        let packet = RequestPacketT {
            version_major: BPIO_VERSION_MAJOR,
            minimum_version_minor: BPIO_VERSION_MINOR,
            contents,
        };

        let mut fbb = flatbuffers::FlatBufferBuilder::new();
        let root = packet.pack(&mut fbb);
        fbb.finish(root, None);

        let response = self.transport.round_trip(fbb.finished_data())?;
        let parsed = root_as_response_packet(&response)?.unpack();
        check(parsed.error.as_deref())?;
        Ok(parsed.contents)
    }
}

/// Treat a non-empty `error` string anywhere in the response as a failure.
fn check(error: Option<&str>) -> Result<()> {
    match error {
        Some(e) if !e.is_empty() => Err(Error::Device(e.to_string())),
        _ => Ok(()),
    }
}

/// A snapshot of everything the device reports about itself.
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
