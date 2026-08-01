//! UI state. Holds the last thing the device said; never asks it anything.

use std::collections::VecDeque;

use crate::Target;
use crate::device::Snapshot;
use crate::logbuf::LogBuffer;

/// Scrollback kept for the UART terminal.
const UART_SCROLLBACK: usize = 2000;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    Pins,
    I2c,
    Spi,
    Uart,
    Log,
}

impl Panel {
    pub const ALL: [Panel; 5] = [Panel::Pins, Panel::I2c, Panel::Spi, Panel::Uart, Panel::Log];

    pub fn title(self) -> &'static str {
        match self {
            Panel::Pins => "Pins",
            Panel::I2c => "I2C",
            Panel::Spi => "SPI",
            Panel::Uart => "UART",
            Panel::Log => "Log",
        }
    }

    pub fn next(self) -> Panel {
        let index = Self::ALL.iter().position(|p| *p == self).unwrap_or(0);
        Self::ALL[(index + 1) % Self::ALL.len()]
    }
}

/// A prompt that takes over the keyboard until answered.
///
/// Needed because a supply voltage cannot be a keystroke. Modal input is
/// unusual in a TUI, so the footer says so while one is up.
pub struct Prompt {
    pub label: String,
    pub input: String,
    pub kind: PromptKind,
}

#[derive(Clone, Copy)]
pub enum PromptKind {
    SupplyMillivolts,
    UartBaud,
    SpiReadLength,
    SpiSpeed,
}

pub struct I2cState {
    /// Addresses that answered the last scan, or `None` before one is run.
    pub found: Option<Vec<u8>>,
}

pub struct SpiState {
    pub speed_hz: u32,
    /// Clock polarity and phase, 0-3.
    pub mode: u8,
    /// True once the device has been put into SPI mode.
    pub connected: bool,
    /// Full duplex rather than write-then-read. Available because the firmware
    /// exposes it through `start_alt`; see src/spi.rs.
    pub duplex: bool,
    /// Bytes to clock out after the write, when not in duplex mode.
    pub read_length: usize,
    pub input: String,
    pub history: VecDeque<Line>,
}

pub struct UartState {
    pub baud: u32,
    /// True once the device has been put into UART mode.
    pub connected: bool,
    /// What has been received and sent, newest last.
    pub scrollback: VecDeque<Line>,
    pub input: String,
    /// Render received bytes as hex rather than text.
    pub hex: bool,
    /// A carriage return ended the previous frame. Needed because the device
    /// batches receive data in two- and three-byte chunks, so a CRLF can be
    /// split across two frames and would otherwise show as two line breaks.
    pub pending_cr: bool,
    /// Appended to each line sent. CRLF suits the AT-command style devices
    /// this gets pointed at most often.
    pub line_ending: &'static str,
}

pub struct Line {
    pub sent: bool,
    pub text: String,
}

pub struct App {
    pub target: Target,
    /// The most recent reading, or `None` before the first one arrives.
    pub snapshot: Option<Snapshot>,
    /// Last failure. Kept rather than shown once and lost: a poll that fails
    /// intermittently is exactly the thing you need to still be able to read.
    pub error: Option<String>,
    /// A complaint about what was just typed. Separate from `error` because
    /// that one is cleared by the next successful poll, which happens within
    /// 200 ms — long enough to see the message flash and not read it. This one
    /// survives until the next keypress.
    pub usage: Option<String>,
    pub note: Option<String>,
    pub panel: Panel,
    pub running: bool,
    /// Set when the device thread stops, so the UI can say so instead of
    /// silently showing a frozen header.
    pub device_stopped: bool,
    pub busy: bool,
    pub prompt: Option<Prompt>,
    /// Which pin the Pins panel acts on.
    pub selected_pin: u8,
    pub i2c: I2cState,
    pub spi: SpiState,
    pub uart: UartState,
    pub log: LogBuffer,
}

impl App {
    pub fn new(target: Target, log: LogBuffer) -> Self {
        Self {
            target,
            snapshot: None,
            error: None,
            usage: None,
            note: None,
            panel: Panel::Pins,
            running: true,
            device_stopped: false,
            busy: false,
            prompt: None,
            selected_pin: 0,
            i2c: I2cState { found: None },
            spi: SpiState {
                speed_hz: 1_000_000,
                mode: 0,
                connected: false,
                duplex: true,
                read_length: 4,
                input: String::new(),
                history: VecDeque::new(),
            },
            uart: UartState {
                baud: 115_200,
                connected: false,
                scrollback: VecDeque::new(),
                input: String::new(),
                hex: false,
                pending_cr: false,
                line_ending: "\r\n",
            },
            log,
        }
    }

    /// True if the supply is on, as far as the last reading knows.
    ///
    /// Used to warn in the UART panel, where a supply that is off means receive
    /// silently sees nothing — the IO buffers are unpowered.
    pub fn supply_on(&self) -> bool {
        self.snapshot.as_ref().is_some_and(|s| s.status.psu.enabled)
    }

    pub fn push_spi(&mut self, sent: bool, text: String) {
        if self.spi.history.len() == UART_SCROLLBACK {
            self.spi.history.pop_front();
        }
        self.spi.history.push_back(Line { sent, text });
    }

    pub fn push_uart(&mut self, sent: bool, text: String) {
        if self.uart.scrollback.len() == UART_SCROLLBACK {
            self.uart.scrollback.pop_front();
        }
        self.uart.scrollback.push_back(Line { sent, text });
    }

    /// Append received bytes, continuing the previous received line.
    ///
    /// The device pushes UART data in two- and three-byte fragments, so
    /// treating each frame as its own line would shred every message into
    /// confetti. Verified against the loopback: "ASYNC PUSH" arrives as
    /// "AS", "YNC", " P", "USH".
    pub fn push_uart_rx(&mut self, bytes: &[u8]) {
        if self.uart.hex {
            let hex: String = bytes.iter().map(|b| format!("{b:02x} ")).collect();
            self.append_received(&hex);
            return;
        }

        let mut text = String::with_capacity(bytes.len());
        let mut pending_cr = self.uart.pending_cr;
        for byte in bytes {
            match byte {
                b'\r' => {
                    text.push('\n');
                    pending_cr = true;
                }
                // The other half of a CRLF that has already broken the line.
                b'\n' => {
                    if !pending_cr {
                        text.push('\n');
                    }
                    pending_cr = false;
                }
                // Control bytes as a dot, so a baud mismatch looks like noise
                // instead of scrambling the display.
                0x00..=0x1f | 0x7f => {
                    text.push('.');
                    pending_cr = false;
                }
                other => {
                    text.push(*other as char);
                    pending_cr = false;
                }
            }
        }
        self.uart.pending_cr = pending_cr;

        let mut parts = text.split('\n');
        if let Some(first) = parts.next() {
            self.append_received(first);
        }
        for part in parts {
            self.push_uart(false, part.to_string());
        }
    }

    /// Add to the line being received, or start one if the last thing on
    /// screen was something we sent.
    fn append_received(&mut self, text: &str) {
        match self.uart.scrollback.back_mut() {
            Some(last) if !last.sent => last.text.push_str(text),
            _ => self.push_uart(false, text.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> App {
        App::new(
            Target {
                port: "/dev/null".to_string(),
                product: None,
            },
            LogBuffer::new(),
        )
    }

    fn shown(app: &App) -> Vec<String> {
        app.uart
            .scrollback
            .iter()
            .map(|l| format!("{}{}", if l.sent { "> " } else { "" }, l.text))
            .collect()
    }

    #[test]
    fn fragments_are_reassembled_into_one_line() {
        // Exactly how the device delivered "ASYNC PUSH" over the loopback.
        let mut app = app();
        for frame in [&b"AS"[..], b"YNC", b" P", b"USH"] {
            app.push_uart_rx(frame);
        }
        assert_eq!(shown(&app), vec!["ASYNC PUSH"]);
    }

    #[test]
    fn a_crlf_split_across_frames_breaks_the_line_once() {
        // The batching window can land between the CR and the LF, which would
        // otherwise double-space everything received.
        let mut app = app();
        app.push_uart_rx(b"one\r");
        app.push_uart_rx(b"\ntwo");
        assert_eq!(shown(&app), vec!["one", "two"]);
    }

    #[test]
    fn a_crlf_inside_one_frame_also_breaks_once() {
        let mut app = app();
        app.push_uart_rx(b"one\r\ntwo");
        assert_eq!(shown(&app), vec!["one", "two"]);
    }

    #[test]
    fn received_data_does_not_continue_a_sent_line() {
        let mut app = app();
        app.push_uart(true, "AT".to_string());
        app.push_uart_rx(b"OK");
        assert_eq!(shown(&app), vec!["> AT", "OK"]);
    }

    #[test]
    fn unprintable_bytes_show_as_dots_rather_than_scrambling_the_screen() {
        // What a baud mismatch looks like. It must not emit escape sequences.
        let mut app = app();
        app.push_uart_rx(&[0x00, 0x1b, 0xfe, b'A']);
        assert_eq!(shown(&app), vec!["..\u{fe}A"]);
    }

    #[test]
    fn hex_mode_does_not_split_on_newline_bytes() {
        let mut app = app();
        app.uart.hex = true;
        app.push_uart_rx(b"A\r\n");
        assert_eq!(shown(&app), vec!["41 0d 0a "]);
    }
}
