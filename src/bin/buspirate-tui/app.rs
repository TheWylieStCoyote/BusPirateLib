//! UI state. Holds the last thing the device said; never asks it anything.

use crate::Target;
use crate::device::Snapshot;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    Pins,
    I2c,
    Uart,
    Log,
}

impl Panel {
    pub const ALL: [Panel; 4] = [Panel::Pins, Panel::I2c, Panel::Uart, Panel::Log];

    pub fn title(self) -> &'static str {
        match self {
            Panel::Pins => "Pins",
            Panel::I2c => "I2C",
            Panel::Uart => "UART",
            Panel::Log => "Log",
        }
    }
}

pub struct App {
    pub target: Target,
    /// The most recent reading, or `None` before the first one arrives.
    pub snapshot: Option<Snapshot>,
    /// Last failure. Kept rather than shown once and lost: a poll that fails
    /// intermittently is exactly the thing you need to still be able to read.
    pub error: Option<String>,
    pub panel: Panel,
    pub running: bool,
    /// Set when the device thread stops, so the UI can say so instead of
    /// silently showing a frozen header.
    pub device_stopped: bool,
}

impl App {
    pub fn new(target: Target) -> Self {
        Self {
            target,
            snapshot: None,
            error: None,
            panel: Panel::Pins,
            running: true,
            device_stopped: false,
        }
    }
}
