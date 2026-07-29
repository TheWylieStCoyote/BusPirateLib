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

use crate::bpio_generated::bpio::ConfigurationRequestT;
use crate::device::BusPirate;
use crate::error::Result;

/// A snapshot of every IO pin.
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
    pub fn adc_mv(&mut self) -> Result<Vec<u32>> {
        Ok(self.bp.status()?.adc_mv)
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
