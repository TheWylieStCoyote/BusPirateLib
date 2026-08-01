//! I2C master mode.
//!
//! Addresses in this module's inherent methods are **7-bit**. BPIO2 wants the
//! 8-bit form as the first byte of the write buffer and sets the read/write bit
//! itself, so `addr << 1` is what actually goes on the wire.

use embedded_hal::i2c::{ErrorType, Operation, SevenBitAddress};

use crate::bpio_generated::bpio::ModeConfigurationT;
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

        Ok(Self { bp })
    }

    /// START, address+W, `data`, STOP.
    pub fn write(&mut self, address: SevenBitAddress, data: &[u8]) -> Result<()> {
        self.exchange(address, data, 0, true)
            .map_err(|e| no_ack(address, e))?;
        Ok(())
    }

    /// START, address+R, read `buf.len()` bytes, STOP.
    pub fn read(&mut self, address: SevenBitAddress, buf: &mut [u8]) -> Result<()> {
        let data = self
            .exchange(address, &[], buf.len(), true)
            .map_err(|e| no_ack(address, e))?;
        fill(buf, data)
    }

    /// START, address+W, `write`, repeated START, address+R, read, STOP.
    pub fn write_read(
        &mut self,
        address: SevenBitAddress,
        write: &[u8],
        read: &mut [u8],
    ) -> Result<()> {
        let data = self
            .exchange(address, write, read.len(), true)
            .map_err(|e| no_ack(address, e))?;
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
        self.bp.i2c_scan()
    }

    /// One BPIO2 `DataRequest`. `write` excludes the address byte.
    ///
    /// Failures are relabelled with the address, since the firmware's generic
    /// string says nothing about which device did not answer.
    fn exchange(
        &mut self,
        address: SevenBitAddress,
        write: &[u8],
        read_len: usize,
        stop: bool,
    ) -> Result<Vec<u8>> {
        self.bp.i2c_exchange(address, write, read_len, stop)
    }
}

/// Say which address failed, and be honest about what is not knowable.
///
/// The firmware's I2C handler distinguishes `HWI2C_NACK` from `HWI2C_TIMEOUT`,
/// but `bpio.c` collapses every non-zero return into one string
/// ("Protocol request failed"), so the difference is lost at the protocol
/// boundary and this cannot report which of the two happened.
fn no_ack(address: u8, error: Error) -> Error {
    match error {
        Error::Device(message) if message == "Protocol request failed" => Error::Device(format!(
            "no answer from 0x{address:02x} — either it did not acknowledge, or the bus \
             timed out. BPIO2 reports both the same way, so this cannot tell you which. \
             Check the pull-ups and that something is actually at that address"
        )),
        other => other,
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
