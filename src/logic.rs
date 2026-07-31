//! Pin-level digital IO and analog sampling.
//!
//! # Scope, and what BPIO2 cannot do
//!
//! This module offers *polled* pin access over BPIO2: set directions, drive
//! levels, read levels back, and sample the per-pin ADC. That is enough for
//! bit-level poking and slow signal checks.
//!
//! It is **not** a logic analyzer. Timed capture lives behind the SUMP binmode,
//! which is a different binary protocol on the same port — selecting it means
//! leaving BPIO2, so the two cannot be used in one session. Driving SUMP would
//! be a separate client (and a separate connection) rather than an addition to
//! this type.

use embedded_hal::digital::{ErrorType, InputPin, OutputPin, StatefulOutputPin};

use crate::bpio_generated::bpio::ConfigurationRequestT;
use crate::device::BusPirate;
use crate::error::{Error, Result};

/// Number of IO pins.
pub const PIN_COUNT: u8 = 8;

/// A snapshot of every IO pin.
/// Returned by a snapshot rather than constructed, so `#[non_exhaustive]` lets
/// the pin fields follow the schema without a breaking change.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub struct PinState {
    /// Bit per pin: 1 = output, 0 = input.
    pub direction: u8,
    /// Bit per pin: 1 = high, 0 = low.
    pub value: u8,
    /// Measured voltage per pin, in millivolts.
    pub adc_mv: Vec<u32>,
}

pub struct Io<'a> {
    bp: &'a mut BusPirate,
}

impl<'a> Io<'a> {
    pub(crate) fn new(bp: &'a mut BusPirate) -> Self {
        Self { bp }
    }

    /// Set pin directions. Only pins set in `mask` are touched; in
    /// `direction`, 1 = output and 0 = input.
    pub fn set_direction(&mut self, mask: u8, direction: u8) -> Result<()> {
        self.bp.configure(ConfigurationRequestT {
            io_direction_mask: mask,
            io_direction: direction,
            ..Default::default()
        })
    }

    /// Drive pin levels. Only pins set in `mask` are touched; in `value`,
    /// 1 = high and 0 = low.
    pub fn write(&mut self, mask: u8, value: u8) -> Result<()> {
        self.bp.configure(ConfigurationRequestT {
            io_value_mask: mask,
            io_value: value,
            ..Default::default()
        })
    }

    /// Configure one pin as an output and drive it.
    pub fn set_pin(&mut self, pin: u8, high: bool) -> Result<()> {
        let bit = 1u8 << pin;
        self.bp.configure(ConfigurationRequestT {
            io_direction_mask: bit,
            io_direction: bit,
            io_value_mask: bit,
            io_value: if high { bit } else { 0 },
            ..Default::default()
        })
    }

    /// Read the current level of every pin, one bit each.
    pub fn read(&mut self) -> Result<u8> {
        Ok(self.bp.status()?.io_value)
    }

    /// Read one pin's level.
    pub fn read_pin(&mut self, pin: u8) -> Result<bool> {
        Ok(self.read()? & (1 << pin) != 0)
    }

    /// Sample every pin's ADC, in millivolts.
    ///
    /// Each pin has its own analog input, so this is eight simultaneous
    /// voltage readings from one round trip.
    ///
    /// # Accuracy
    ///
    /// Measured against the programmable supply on a Bus Pirate 6: a pin driven
    /// high read within **±6 mV** of the supply's own measurement at 1.5 V,
    /// 3.3 V and 5 V. A pin driven low reads a floor of about **25 mV** rather
    /// than zero, so treat anything under ~50 mV as ground.
    pub fn adc_mv(&mut self) -> Result<Vec<u32>> {
        Ok(self.bp.status()?.adc_mv)
    }

    /// Sample one pin's ADC, in millivolts.
    ///
    /// Costs the same round trip as [`Io::adc_mv`], which returns all eight —
    /// prefer that when reading more than one.
    pub fn adc_mv_pin(&mut self, pin: u8) -> Result<u32> {
        let all = self.adc_mv()?;
        all.get(pin as usize).copied().ok_or_else(|| {
            Error::Device(format!(
                "pin {pin} out of range; the device reported {} ADC channels",
                all.len()
            ))
        })
    }

    /// Sample one pin's ADC, in volts.
    pub fn volts(&mut self, pin: u8) -> Result<f32> {
        Ok(self.adc_mv_pin(pin)? as f32 / 1000.0)
    }

    /// Directions, levels and ADC readings in one round trip.
    pub fn snapshot(&mut self) -> Result<PinState> {
        let status = self.bp.status()?;
        Ok(PinState {
            direction: status.io_direction,
            value: status.io_value,
            adc_mv: status.adc_mv,
        })
    }
}

// --- embedded-hal digital ----------------------------------------------

/// A single IO pin, implementing the `embedded-hal` digital traits so GPIO
/// driver crates work against the Bus Pirate.
///
/// Every operation is a USB round trip (~5 ms), so this suits slow signalling
/// — chip selects, resets, mode straps, bit-banged protocols with no timing
/// requirements — and not anything rate-sensitive.
pub struct Pin<'a> {
    bp: &'a mut BusPirate,
    bit: u8,
}

impl<'a> Pin<'a> {
    pub(crate) fn new(bp: &'a mut BusPirate, index: u8) -> Result<Self> {
        if index >= PIN_COUNT {
            return Err(Error::Device(format!(
                "pin {index} out of range; the Bus Pirate has IO0-IO{}",
                PIN_COUNT - 1
            )));
        }
        Ok(Self {
            bp,
            bit: 1 << index,
        })
    }

    /// Make the pin an input (high-impedance).
    pub fn set_as_input(&mut self) -> Result<()> {
        self.bp.configure(ConfigurationRequestT {
            io_direction_mask: self.bit,
            io_direction: 0,
            ..Default::default()
        })
    }

    /// Make the pin an output without changing its level.
    pub fn set_as_output(&mut self) -> Result<()> {
        self.bp.configure(ConfigurationRequestT {
            io_direction_mask: self.bit,
            io_direction: self.bit,
            ..Default::default()
        })
    }

    fn drive(&mut self, high: bool) -> Result<()> {
        // Set direction and level together, so a pin that was an input is
        // driven correctly by a bare set_high()/set_low() as the trait implies.
        self.bp.configure(ConfigurationRequestT {
            io_direction_mask: self.bit,
            io_direction: self.bit,
            io_value_mask: self.bit,
            io_value: if high { self.bit } else { 0 },
            ..Default::default()
        })
    }

    fn level(&mut self) -> Result<bool> {
        Ok(self.bp.status()?.io_value & self.bit != 0)
    }
}

impl ErrorType for Pin<'_> {
    type Error = Error;
}

impl OutputPin for Pin<'_> {
    fn set_low(&mut self) -> Result<()> {
        self.drive(false)
    }

    fn set_high(&mut self) -> Result<()> {
        self.drive(true)
    }
}

impl StatefulOutputPin for Pin<'_> {
    /// Reads the pin back rather than caching, so this reflects what the pin
    /// is actually at — including a driven-low bus fighting the output.
    fn is_set_high(&mut self) -> Result<bool> {
        self.level()
    }

    fn is_set_low(&mut self) -> Result<bool> {
        Ok(!self.level()?)
    }
}

impl InputPin for Pin<'_> {
    fn is_high(&mut self) -> Result<bool> {
        self.level()
    }

    fn is_low(&mut self) -> Result<bool> {
        Ok(!self.level()?)
    }
}

/// A blocking [`embedded_hal::delay::DelayNs`] implementation.
///
/// Driver crates routinely need a delay alongside a bus; this saves callers
/// writing their own. Resolution is whatever `std::thread::sleep` gives, which
/// is coarse next to the ~5 ms round trips anyway.
#[derive(Debug, Clone, Copy, Default)]
pub struct Delay;

impl embedded_hal::delay::DelayNs for Delay {
    fn delay_ns(&mut self, ns: u32) {
        std::thread::sleep(std::time::Duration::from_nanos(u64::from(ns)));
    }
}
