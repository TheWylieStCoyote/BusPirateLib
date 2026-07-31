//! Programmable power supply and pull-up resistors.
//!
//! Both are independent of the active bus mode, so they can be driven before
//! entering I2C/SPI or while a bus handle is not held.

use crate::bpio_generated::bpio::ConfigurationRequestT;
use crate::device::BusPirate;
use crate::error::Result;

/// Measured and configured supply state, from a status query.
/// Callers receive this from a status query rather than building it, so it is
/// `#[non_exhaustive]`: the supply fields track the schema and may grow.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PsuStatus {
    pub enabled: bool,
    pub set_mv: u32,
    pub set_ma: u32,
    pub measured_mv: u32,
    pub measured_ma: u32,
    /// The current limit tripped.
    pub current_error: bool,
}

pub struct Power<'a> {
    bp: &'a mut BusPirate,
}

impl<'a> Power<'a> {
    pub(crate) fn new(bp: &'a mut BusPirate) -> Self {
        Self { bp }
    }

    /// Enable the supply at `mv` millivolts with a `ma` milliamp current limit.
    /// A limit of `0` means unlimited.
    pub fn enable(&mut self, mv: u32, ma: u16) -> Result<()> {
        self.bp.configure(ConfigurationRequestT {
            psu_enable: true,
            psu_set_mv: mv,
            psu_set_ma: ma,
            ..Default::default()
        })
    }

    pub fn disable(&mut self) -> Result<()> {
        self.bp.configure(ConfigurationRequestT {
            psu_disable: true,
            ..Default::default()
        })
    }

    /// Enable or disable the on-board pull-up resistors.
    pub fn pullups(&mut self, enabled: bool) -> Result<()> {
        self.bp.configure(ConfigurationRequestT {
            pullup_enable: enabled,
            pullup_disable: !enabled,
            ..Default::default()
        })
    }

    /// Read back the supply's configured and measured values.
    pub fn measure(&mut self) -> Result<PsuStatus> {
        Ok(self.bp.status()?.psu)
    }

    /// Set the on-board LEDs to `colors`, each `0xRRGGBB`.
    pub fn leds(&mut self, colors: &[u32]) -> Result<()> {
        self.bp.configure(ConfigurationRequestT {
            led_color: Some(colors.to_vec()),
            ..Default::default()
        })
    }

    /// Hand the LEDs back to the firmware's own effect.
    pub fn leds_resume(&mut self) -> Result<()> {
        self.bp.configure(ConfigurationRequestT {
            led_resume: true,
            ..Default::default()
        })
    }
}
