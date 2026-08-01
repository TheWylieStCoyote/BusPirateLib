//! `buspirate-tui` — an interactive terminal workbench for a Bus Pirate 5/6.
//!
//! See `docs/TUI.md` for the design. The short version: a worker thread owns
//! the device because every call to it blocks, and this binary exists for the
//! one thing the `buspirate` CLI structurally cannot do — hold a live session,
//! so you can type at a UART and watch the replies.

use std::io;
use std::process::ExitCode;
use std::time::Duration;

use buspiratelib::BusPirate;
use crossterm::event::{self, Event as TermEvent, KeyCode, KeyEventKind};

mod app;
mod device;
mod ui;

use app::{App, Panel};
use device::{Device, Event};

/// Redraw cadence. Independent of the device poll rate — the UI stays
/// responsive to keys whether or not a reading has arrived.
const FRAME: Duration = Duration::from_millis(33);

/// Matches the CLI's codes so scripts wrapping either tool can treat them
/// alike: 0 success, 1 device error, 3 nothing to talk to.
mod exit {
    pub const OK: u8 = 0;
    pub const DEVICE_ERROR: u8 = 1;
    pub const NO_DEVICE: u8 = 3;
}

fn main() -> ExitCode {
    let port = std::env::args().nth(1);

    // Open before touching the terminal. A missing device should print an
    // ordinary error, not flash a UI that is already exiting.
    let (bp, target) = match open(port.as_deref()) {
        Ok(pair) => pair,
        Err(message) => {
            eprintln!("error: {message}");
            // Never entering the UI is a failure, whatever the reason. Exiting
            // 0 here would tell a wrapper script the session ran fine.
            return ExitCode::from(exit::NO_DEVICE);
        }
    };

    // Installs a panic hook that restores the terminal first, so a backtrace is
    // readable and the shell is not left in raw mode.
    let mut terminal = ratatui::init();
    let result = run(&mut terminal, bp, target);
    ratatui::restore();

    match result {
        Ok(()) => ExitCode::from(exit::OK),
        Err(e) => {
            // Printed after restore(), or it would land in the alternate screen
            // and vanish with it.
            eprintln!("error: {e}");
            ExitCode::from(exit::DEVICE_ERROR)
        }
    }
}

/// Where we connected and what it calls itself. Deliberately not `DeviceInfo`:
/// that type is `#[non_exhaustive]`, so this crate cannot build one for a port
/// given on the command line, and widening the library API for a header label
/// would be the wrong way round.
pub struct Target {
    pub port: String,
    pub product: Option<String>,
}

fn open(port: Option<&str>) -> Result<(BusPirate, Target), String> {
    let path = match port {
        Some(path) => path.to_string(),
        None => BusPirate::find().map_err(|e| e.to_string())?,
    };

    // Prefer the USB descriptor so the header can name the product, but do not
    // require it: an explicit port should still work if enumeration does not
    // recognise the device.
    let product = BusPirate::find_all()
        .unwrap_or_default()
        .into_iter()
        .find(|d| d.port == path)
        .and_then(|d| d.product);

    let bp = BusPirate::open(&path).map_err(|e| e.to_string())?;
    Ok((
        bp,
        Target {
            port: path,
            product,
        },
    ))
}

fn run(terminal: &mut ratatui::DefaultTerminal, bp: BusPirate, target: Target) -> io::Result<()> {
    let mut app = App::new(target);
    let device = Device::spawn(bp);

    while app.running {
        // Everything the device has said since the last frame. Draining rather
        // than taking one keeps the display on the newest reading when the UI
        // falls behind.
        while let Ok(event) = device.events.try_recv() {
            match event {
                Event::Snapshot(snapshot) => {
                    app.snapshot = Some(*snapshot);
                    app.error = None;
                }
                Event::Failed(message) => app.error = Some(message),
                Event::Stopped => app.device_stopped = true,
            }
        }

        terminal.draw(|frame| ui::draw(frame, &app))?;

        if event::poll(FRAME)?
            && let TermEvent::Key(key) = event::read()?
            && key.kind == KeyEventKind::Press
        {
            match key.code {
                // Ctrl-C is a key event once the terminal is in raw mode, not a
                // signal, so it has to be handled here to mean anything.
                KeyCode::Char('q') | KeyCode::Esc => app.running = false,
                KeyCode::Char('c') if key.modifiers.contains(event::KeyModifiers::CONTROL) => {
                    app.running = false;
                }
                KeyCode::Char('1') => app.panel = Panel::Pins,
                KeyCode::Char('2') => app.panel = Panel::I2c,
                KeyCode::Char('3') => app.panel = Panel::Uart,
                KeyCode::Char('4') => app.panel = Panel::Log,
                _ => {}
            }
        }
    }

    // Dropping the device asks its thread to stop and waits for it, which
    // releases the serial port before the process exits.
    drop(device);
    Ok(())
}
