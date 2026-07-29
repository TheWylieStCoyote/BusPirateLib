//! I2C master mode.
//!
//! Addresses in this module's inherent methods are **7-bit**. BPIO2 wants the
//! 8-bit form as the first byte of the write buffer and sets the read/write bit
//! itself, so `addr << 1` is what actually goes on the wire.

use embedded_hal::i2c::{ErrorType, Operation, SevenBitAddress};

use crate::bpio_generated::bpio::{DataRequestT, ModeConfigurationT};
use crate::device::BusPirate;
use crate::error::{Error, Result};

pub const MODE_NAME: &str = "I2C";

#[derive(Debug, Clone, Copy)]
pub struct I2cConfig {
    pub speed_hz: u32,
    /// Allow the target to hold SCL low to pace the master.
    pub clock_stretch: bool,
}

impl Default for I2cConfig {
    fn default() -> Self {
        Self {
            speed_hz: 400_000,
            clock_stretch: false,
        }
    }
}

/// An I2C bus. Borrows the [`BusPirate`] so no other mode can be active at once.
pub struct I2c<'a> {
    bp: &'a mut BusPirate,
    max_write: u32,
    max_read: u32,
}

impl<'a> I2c<'a> {
    pub(crate) fn new(bp: &'a mut BusPirate, config: I2cConfig) -> Result<Self> {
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
                clock_stretch: config.clock_stretch,
                ..Default::default()
            },
        )?;

        // Transfer limits are mode-dependent, so re-read them after switching.
        let status = bp.status()?;
        Ok(Self {
            bp,
            max_write: status.mode_max_write,
            max_read: status.mode_max_read,
        })
    }

    /// START, address+W, `data`, STOP.
    pub fn write(&mut self, address: SevenBitAddress, data: &[u8]) -> Result<()> {
        self.exchange(address, data, 0, true)?;
        Ok(())
    }

    /// START, address+R, read `buf.len()` bytes, STOP.
    pub fn read(&mut self, address: SevenBitAddress, buf: &mut [u8]) -> Result<()> {
        let data = self.exchange(address, &[], buf.len(), true)?;
        fill(buf, data)
    }

    /// START, address+W, `write`, repeated START, address+R, read, STOP.
    pub fn write_read(
        &mut self,
        address: SevenBitAddress,
        write: &[u8],
        read: &mut [u8],
    ) -> Result<()> {
        let data = self.exchange(address, write, read.len(), true)?;
        fill(read, data)
    }

    /// Probe every 7-bit address and return those that acknowledge.
    ///
    /// Addresses 0x00-0x07 and 0x78-0x7f are reserved by the I2C spec and are
    /// skipped.
    ///
    /// # The bus must be powered and pulled up
    ///
    /// ACK detection reads the state of SDA. On an unpowered bus with no
    /// pull-ups SDA floats, every address appears to acknowledge, and this
    /// returns all 112 addresses. Enable the supply and the pull-ups first:
    ///
    /// ```no_run
    /// # use buspiratelib::{BusPirate, i2c::I2cConfig};
    /// # let mut bp = BusPirate::open("/dev/ttyACM2")?;
    /// bp.power().enable(3300, 300)?;
    /// bp.power().pullups(true)?;
    /// let mut i2c = bp.i2c(I2cConfig::default())?;
    /// let found = i2c.scan()?;
    /// # Ok::<(), buspiratelib::Error>(())
    /// ```
    pub fn scan(&mut self) -> Result<Vec<SevenBitAddress>> {
        let mut found = Vec::new();
        for address in 0x08..=0x77u8 {
            // A zero-length write is the conventional presence probe: the
            // target NAKs the address byte if nothing is listening.
            if self.exchange(address, &[], 0, true).is_ok() {
                found.push(address);
            }
        }
        Ok(found)
    }

    /// One BPIO2 `DataRequest`. `write` excludes the address byte.
    fn exchange(
        &mut self,
        address: SevenBitAddress,
        write: &[u8],
        read_len: usize,
        stop: bool,
    ) -> Result<Vec<u8>> {
        // +1 for the address byte the firmware expects to lead the buffer.
        if self.max_write > 0 && write.len() as u64 + 1 > self.max_write as u64 {
            return Err(Error::Device(format!(
                "write of {} bytes exceeds the mode limit of {}",
                write.len() + 1,
                self.max_write
            )));
        }
        if self.max_read > 0 && read_len as u64 > self.max_read as u64 {
            return Err(Error::Device(format!(
                "read of {read_len} bytes exceeds the mode limit of {}",
                self.max_read
            )));
        }

        let mut data_write = Vec::with_capacity(write.len() + 1);
        data_write.push(address << 1);
        data_write.extend_from_slice(write);

        let bytes_read = u16::try_from(read_len).map_err(|_| {
            Error::Device(format!(
                "read of {read_len} bytes exceeds the 65535-byte field width"
            ))
        })?;

        self.bp.transfer(DataRequestT {
            start_main: true,
            data_write: Some(data_write),
            bytes_read,
            stop_main: stop,
            ..Default::default()
        })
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

impl ErrorType for I2c<'_> {
    type Error = Error;
}

impl embedded_hal::i2c::I2c<SevenBitAddress> for I2c<'_> {
    /// Each operation becomes one `DataRequest`. Every one opens with a START
    /// (a repeated START for all but the first), and only the last carries the
    /// STOP — the `embedded-hal` transaction contract.
    fn transaction(
        &mut self,
        address: SevenBitAddress,
        operations: &mut [Operation<'_>],
    ) -> Result<()> {
        let last = operations.len().saturating_sub(1);
        for (i, op) in operations.iter_mut().enumerate() {
            let stop = i == last;
            match op {
                Operation::Write(w) => {
                    self.exchange(address, w, 0, stop)?;
                }
                Operation::Read(r) => {
                    let data = self.exchange(address, &[], r.len(), stop)?;
                    fill(r, data)?;
                }
            }
        }
        Ok(())
    }
}
