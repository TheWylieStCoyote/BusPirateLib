//! 1-Wire master mode.
//!
//! BPIO2 maps 1-Wire onto the same generic `DataRequest` as the other modes:
//! `start_main` is the **reset pulse**, and there is no stop condition. A
//! transaction is therefore reset, then write, then read, in one request.
//!
//! # ROM search is not available
//!
//! The 1-Wire search algorithm needs bit-level access — for every ROM bit it
//! reads a bit, reads its complement, then writes a direction bit. BPIO2's
//! data model is byte-oriented (`data_write` is a byte array, `bytes_read` a
//! byte count) with no way to express a partial byte, so [`OneWire::read_rom`]
//! (single device only) and [`OneWire::match_rom`] (address already known) are
//! the available addressing options.

use crate::device::BusPirate;
use crate::error::{Error, Result};

pub const MODE_NAME: &str = "1WIRE";

/// Standard 1-Wire ROM commands.
pub mod rom_command {
    /// Read the 64-bit ROM code. Only valid with exactly one device present.
    pub const READ: u8 = 0x33;
    /// Address a specific device by its 64-bit ROM code.
    pub const MATCH: u8 = 0x55;
    /// Address every device at once. Only safe with one device present.
    pub const SKIP: u8 = 0xCC;
    /// Enumerate devices. Needs bit-level access, which BPIO2 cannot express.
    pub const SEARCH: u8 = 0xF0;
}

/// A 1-Wire bus. Borrows the [`BusPirate`] so no other mode can be active.
pub struct OneWire<'a> {
    bp: &'a mut BusPirate,
}

impl<'a> OneWire<'a> {
    pub(crate) fn new(bp: &'a mut BusPirate) -> Result<Self> {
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

        // 1-Wire takes no mode configuration.
        bp.enter_mode(MODE_NAME, Default::default())?;
        Ok(Self { bp })
    }

    /// Issue a reset pulse, failing if nothing answers.
    ///
    /// **The pull-ups must be on**, or this is meaningless. 1-Wire is open
    /// drain: the bus idles high through a pull-up and devices answer by
    /// pulling it down, so with no pull-up the line never rises and the reset
    /// always reads a presence pulse. An earlier version of this documentation
    /// claimed BPIO2 did not surface presence at all — that conclusion came
    /// from testing a bare bus with the pull-ups off, which can only ever
    /// report a device.
    ///
    /// With them on, the firmware does report absence: `onewire_reset` returns
    /// no-detect and the handler fails the request.
    ///
    /// See [`OneWire::presence`] for the same thing as a `bool`.
    pub fn reset(&mut self) -> Result<()> {
        self.bp.onewire_exchange(true, &[], 0).map_err(no_device)?;
        Ok(())
    }

    /// Reset the bus and report whether anything answered.
    ///
    /// The same operation as [`OneWire::reset`], with "nothing there" returned
    /// rather than raised — which is usually what a caller probing a bus wants.
    /// Requires the pull-ups; see [`OneWire::reset`].
    pub fn presence(&mut self) -> Result<bool> {
        match self.bp.onewire_exchange(true, &[], 0) {
            Ok(_) => Ok(true),
            // The firmware's one failure path in 1-Wire mode is the reset
            // finding no device, so this generic string can only mean that.
            Err(Error::Device(message)) if message == "Protocol request failed" => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Write bytes without a preceding reset.
    pub fn write(&mut self, data: &[u8]) -> Result<()> {
        self.bp.onewire_exchange(false, data, 0)?;
        Ok(())
    }

    /// Read bytes without a preceding reset.
    pub fn read(&mut self, buf: &mut [u8]) -> Result<()> {
        let data = self.bp.onewire_exchange(false, &[], buf.len())?;
        fill(buf, data)
    }

    /// Reset, write `write`, then read into `read` — one whole transaction.
    pub fn transfer(&mut self, write: &[u8], read: &mut [u8]) -> Result<()> {
        let data = self
            .bp
            .onewire_exchange(true, write, read.len())
            .map_err(no_device)?;
        fill(read, data)
    }

    /// Reset then SKIP ROM, addressing every device on the bus at once.
    ///
    /// Only meaningful with a single device attached; with several, they will
    /// all respond simultaneously and corrupt each other's replies.
    pub fn skip_rom(&mut self) -> Result<()> {
        self.bp
            .onewire_exchange(true, &[rom_command::SKIP], 0)
            .map_err(no_device)
            .map(|_| ())
    }

    /// Reset then READ ROM, returning the 64-bit ROM code.
    ///
    /// Only valid with exactly one device on the bus — several devices
    /// answering at once produce a bitwise-AND of their codes, which is why
    /// the CRC is checked here rather than left to the caller.
    pub fn read_rom(&mut self) -> Result<[u8; 8]> {
        let mut rom = [0u8; 8];
        self.transfer(&[rom_command::READ], &mut rom)?;

        if !rom_is_valid(&rom) {
            return Err(Error::Device(format!(
                "ROM code {rom:02x?} failed its CRC; \
                 either nothing answered or several devices answered at once"
            )));
        }
        Ok(rom)
    }

    /// Reset then MATCH ROM, addressing one device by its 64-bit code.
    pub fn match_rom(&mut self, rom: &[u8; 8]) -> Result<()> {
        let mut frame = [0u8; 9];
        frame[0] = rom_command::MATCH;
        frame[1..].copy_from_slice(rom);
        self.bp.onewire_exchange(true, &frame, 0).map(|_| ())
    }
}

/// Translate the firmware's one generic failure string.
///
/// In 1-Wire mode `bpio_hw1wire_transaction` has a single error path — the
/// reset finding no device — so "Protocol request failed" can only ever mean
/// that. Passing it through unchanged makes an empty bus look like a protocol
/// fault, and sends people looking in the wrong place.
fn no_device(error: Error) -> Error {
    match error {
        Error::Device(message) if message == "Protocol request failed" => Error::Device(
            "no device answered the 1-Wire reset. If the bus is not empty, check the \
             pull-ups — without them the line never idles high and a reset cannot work"
                .to_string(),
        ),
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

/// Dallas/Maxim 1-Wire CRC-8 (polynomial x^8 + x^5 + x^4 + 1, reflected 0x8C).
///
/// Running it over a buffer whose final byte is the CRC yields 0 when the data
/// is intact, which is how [`rom_is_valid`] works.
pub fn crc8(data: &[u8]) -> u8 {
    let mut crc = 0u8;
    for &byte in data {
        crc ^= byte;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0x8C
            } else {
                crc >> 1
            };
        }
    }
    crc
}

/// True if a 64-bit ROM code's trailing CRC byte checks out.
///
/// Also rejects the all-zero and all-ones codes, which are what a bus with
/// nothing attached (or everything attached) reads back as — both happen to
/// have a self-consistent CRC of 0.
pub fn rom_is_valid(rom: &[u8; 8]) -> bool {
    if rom.iter().all(|&b| b == 0x00) || rom.iter().all(|&b| b == 0xFF) {
        return false;
    }
    crc8(rom) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc8_matches_known_vectors() {
        assert_eq!(crc8(&[]), 0x00);
        assert_eq!(crc8(&[0x00]), 0x00);
        // Maxim application note AN27's worked example.
        assert_eq!(crc8(&[0x02, 0x1C, 0xB8, 0x01, 0x00, 0x00, 0x00]), 0xA2);
        assert_eq!(crc8(&[0x28, 0xFF, 0x64, 0x1E, 0x8C, 0x5D, 0x18]), 0x13);
    }

    #[test]
    fn a_rom_code_including_its_crc_sums_to_zero() {
        // Appending the CRC byte makes the whole buffer check to 0.
        let body = [0x28, 0xFF, 0x64, 0x1E, 0x8C, 0x5D, 0x18];
        let mut rom = [0u8; 8];
        rom[..7].copy_from_slice(&body);
        rom[7] = crc8(&body);
        assert_eq!(crc8(&rom), 0);
        assert!(rom_is_valid(&rom));
    }

    #[test]
    fn empty_bus_patterns_are_rejected() {
        // Both have a CRC of 0 but neither is a real device.
        assert!(!rom_is_valid(&[0x00; 8]));
        assert!(!rom_is_valid(&[0xFF; 8]));
    }

    #[test]
    fn a_corrupted_rom_is_rejected() {
        let body = [0x28, 0xFF, 0x64, 0x1E, 0x8C, 0x5D, 0x18];
        let mut rom = [0u8; 8];
        rom[..7].copy_from_slice(&body);
        rom[7] = crc8(&body);
        rom[3] ^= 0x01; // flip one bit
        assert!(!rom_is_valid(&rom));
    }
}
