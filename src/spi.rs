//! SPI master mode.
//!
//! # Half-duplex only
//!
//! BPIO2's `DataRequest` carries a write buffer and a read *count*, so the
//! Bus Pirate always writes first and then clocks out the requested number of
//! read bytes. There is no way to express a simultaneous bidirectional
//! transfer, so [`Operation::Transfer`] and [`Operation::TransferInPlace`]
//! return [`Error::FullDuplexUnsupported`]. Write-then-read is what flash
//! chips, EEPROMs, displays and most register-based parts actually use, so
//! this covers the common cases.

use std::thread::sleep;
use std::time::Duration;

use embedded_hal::spi::{ErrorType, Operation};

use crate::bpio_generated::bpio::{DataRequestT, ModeConfigurationT};
use crate::device::BusPirate;
use crate::error::{Error, Result};

pub const MODE_NAME: &str = "SPI";

/// Clock polarity and phase, in the conventional numbering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SpiMode {
    /// CPOL=0, CPHA=0
    #[default]
    Mode0,
    /// CPOL=0, CPHA=1
    Mode1,
    /// CPOL=1, CPHA=0
    Mode2,
    /// CPOL=1, CPHA=1
    Mode3,
}

impl SpiMode {
    /// Clock idle level: `true` = idle high.
    fn polarity(self) -> bool {
        matches!(self, SpiMode::Mode2 | SpiMode::Mode3)
    }

    /// Sampling edge: `false` = leading, `true` = trailing.
    fn phase(self) -> bool {
        matches!(self, SpiMode::Mode1 | SpiMode::Mode3)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SpiConfig {
    pub speed_hz: u32,
    pub mode: SpiMode,
    pub data_bits: u8,
    /// Chip-select level when idle. `true` = idle high (active low CS).
    pub chip_select_idle_high: bool,
}

impl Default for SpiConfig {
    fn default() -> Self {
        Self {
            speed_hz: 1_000_000,
            mode: SpiMode::Mode0,
            data_bits: 8,
            chip_select_idle_high: true,
        }
    }
}

/// An SPI bus with the Bus Pirate driving chip select.
pub struct Spi<'a> {
    bp: &'a mut BusPirate,
    max_write: u32,
    max_read: u32,
}

impl<'a> Spi<'a> {
    pub(crate) fn new(bp: &'a mut BusPirate, config: SpiConfig) -> Result<Self> {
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

        bp.enter_mode(
            MODE_NAME,
            ModeConfigurationT {
                speed: config.speed_hz,
                data_bits: config.data_bits,
                clock_polarity: config.mode.polarity(),
                clock_phase: config.mode.phase(),
                chip_select_idle: config.chip_select_idle_high,
                ..Default::default()
            },
        )?;

        let status = bp.status()?;
        Ok(Self {
            bp,
            max_write: status.mode_max_write,
            max_read: status.mode_max_read,
        })
    }

    /// Assert CS, write `write`, clock out `read_len` bytes, release CS.
    pub fn write_read(&mut self, write: &[u8], read: &mut [u8]) -> Result<()> {
        let data = self.exchange(write, read.len(), true, true)?;
        if data.len() != read.len() {
            return Err(Error::ShortRead {
                got: data.len(),
                expected: read.len(),
            });
        }
        read.copy_from_slice(&data);
        Ok(())
    }

    /// Assert CS, write `data`, release CS.
    pub fn write(&mut self, data: &[u8]) -> Result<()> {
        self.exchange(data, 0, true, true)?;
        Ok(())
    }

    /// Assert CS, clock out `buf.len()` bytes, release CS.
    pub fn read(&mut self, buf: &mut [u8]) -> Result<()> {
        self.write_read(&[], buf)
    }

    /// One BPIO2 `DataRequest`. `start`/`stop` drive chip select.
    fn exchange(
        &mut self,
        write: &[u8],
        read_len: usize,
        start: bool,
        stop: bool,
    ) -> Result<Vec<u8>> {
        if self.max_write > 0 && write.len() as u64 > self.max_write as u64 {
            return Err(Error::Device(format!(
                "write of {} bytes exceeds the mode limit of {}",
                write.len(),
                self.max_write
            )));
        }
        if self.max_read > 0 && read_len as u64 > self.max_read as u64 {
            return Err(Error::Device(format!(
                "read of {read_len} bytes exceeds the mode limit of {}",
                self.max_read
            )));
        }

        let bytes_read = u16::try_from(read_len).map_err(|_| {
            Error::Device(format!(
                "read of {read_len} bytes exceeds the 65535-byte field width"
            ))
        })?;

        self.bp.transfer(DataRequestT {
            start_main: start,
            data_write: (!write.is_empty()).then(|| write.to_vec()),
            bytes_read,
            stop_main: stop,
            ..Default::default()
        })
    }
}

impl ErrorType for Spi<'_> {
    type Error = Error;
}

impl embedded_hal::spi::SpiDevice<u8> for Spi<'_> {
    /// CS is asserted on the first operation and released after the last, so
    /// the whole slice is one chip-select transaction.
    fn transaction(&mut self, operations: &mut [Operation<'_, u8>]) -> Result<()> {
        // Delays carry no bus activity, so chip select must be framed by the
        // first and last operations that actually touch the bus.
        let bus_ops: Vec<usize> = operations
            .iter()
            .enumerate()
            .filter(|(_, op)| !matches!(op, Operation::DelayNs(_)))
            .map(|(i, _)| i)
            .collect();
        let (first, last) = match (bus_ops.first(), bus_ops.last()) {
            (Some(&f), Some(&l)) => (f, l),
            _ => return Ok(()),
        };

        for (i, op) in operations.iter_mut().enumerate() {
            let start = i == first;
            let stop = i == last;
            match op {
                Operation::Write(w) => {
                    self.exchange(w, 0, start, stop)?;
                }
                Operation::Read(r) => {
                    let data = self.exchange(&[], r.len(), start, stop)?;
                    if data.len() != r.len() {
                        return Err(Error::ShortRead {
                            got: data.len(),
                            expected: r.len(),
                        });
                    }
                    r.copy_from_slice(&data);
                }
                Operation::Transfer(_, _) | Operation::TransferInPlace(_) => {
                    return Err(Error::FullDuplexUnsupported);
                }
                Operation::DelayNs(ns) => sleep(Duration::from_nanos(u64::from(*ns))),
            }
        }
        Ok(())
    }
}
