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
use crossterm::event::{self, Event as TermEvent, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

mod app;
mod device;
mod logbuf;
mod signal;
mod ui;

use app::{App, Panel, Prompt, PromptKind};
use device::{Command, Device, Event};
use logbuf::LogBuffer;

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
    let mut port = None;
    let mut verbosity = 0;
    for argument in std::env::args().skip(1) {
        match argument.as_str() {
            "-v" => verbosity = 1,
            "-vv" => verbosity = 2,
            other => port = Some(other.to_string()),
        }
    }

    // Installed before the device opens so the log panel catches the probing
    // that goes on during open(), which is exactly when things go wrong.
    let log = LogBuffer::new();
    log.install(match verbosity {
        0 => log::LevelFilter::Info,
        1 => log::LevelFilter::Debug,
        _ => log::LevelFilter::Trace,
    });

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

    // Must be in place before the supply can be switched on, so a killed
    // session still reaches the tidy-up.
    signal::install();

    // Installs a panic hook that restores the terminal first, so a backtrace is
    // readable and the shell is not left in raw mode.
    let mut terminal = ratatui::init();
    let result = run(&mut terminal, bp, target, log);
    ratatui::restore();

    match result {
        Ok(notes) => {
            // Printed after restore(), or they would land in the alternate
            // screen and vanish with it. What the session changed on the device
            // is worth knowing once the UI is gone.
            for note in notes {
                eprintln!("{note}");
            }
            ExitCode::from(exit::OK)
        }
        Err(e) => {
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

fn run(
    terminal: &mut ratatui::DefaultTerminal,
    bp: BusPirate,
    target: Target,
    log: LogBuffer,
) -> io::Result<Vec<String>> {
    let mut app = App::new(target, log);
    let device = Device::spawn(bp);
    let mut notes = Vec::new();

    while app.running {
        // A termination signal leaves through the normal path rather than
        // killing the process, so the supply gets put back.
        if signal::terminating() {
            app.running = false;
        }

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
                Event::CommandFailed(message) => app.alert = Some(message),
                Event::Note(message) => {
                    notes.push(message.clone());
                    app.note = Some(message);
                }
                Event::ScanResult(found) => app.i2c.found = Some(found),
                Event::I2cResult(text) => app.push_i2c(false, text),
                Event::OneWireResult(text) => app.push_onewire(false, text),
                Event::SpiResult(data) => {
                    let hex = data
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect::<Vec<_>>()
                        .join(" ");
                    let decoded = jedec_note(&data);
                    app.push_spi(false, format!("{hex}{decoded}"));
                }
                Event::UartRx(bytes) => app.push_uart_rx(&bytes),
                Event::Busy(busy) => app.busy = busy,
                Event::Stopped => app.device_stopped = true,
            }
        }

        terminal.draw(|frame| ui::draw(frame, &app))?;

        if event::poll(FRAME)?
            && let TermEvent::Key(key) = event::read()?
            && key.kind == KeyEventKind::Press
        {
            handle_key(&mut app, &device, key);
        }
    }

    // Stops the thread and waits for it, which puts the supply back and
    // releases the serial port before the process exits.
    notes.extend(device.shutdown());
    Ok(notes)
}

fn handle_key(app: &mut App, device: &Device, key: KeyEvent) {
    // Ctrl-C is a key event once the terminal is in raw mode, not a signal, so
    // it has to be handled here to mean anything. It works everywhere,
    // including inside a prompt and the UART input.
    if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
        app.running = false;
        return;
    }

    if app.prompt.is_some() {
        handle_prompt_key(app, device, key);
        return;
    }

    // Clearing on any keypress: a stale message next to a fresh action reads as
    // though the action failed.
    app.note = None;
    app.alert = None;

    // The UART and SPI panels take printable keys for their input lines, so
    // panel switching there is tab only. Elsewhere the number keys work too.
    let typing = matches!(
        app.panel,
        Panel::Uart | Panel::Spi | Panel::OneWire | Panel::I2c
    );

    match key.code {
        KeyCode::Tab => app.panel = app.panel.next(),
        _ if typing && app.panel == Panel::I2c => handle_i2c_key(app, device, key),
        _ if typing && app.panel == Panel::Spi => handle_spi_key(app, device, key),
        _ if typing && app.panel == Panel::OneWire => handle_onewire_key(app, device, key),
        _ if typing => handle_uart_key(app, device, key),
        KeyCode::Char('q') | KeyCode::Esc => app.running = false,
        KeyCode::Char('1') => app.panel = Panel::Pins,
        KeyCode::Char('2') => app.panel = Panel::I2c,
        KeyCode::Char('3') => app.panel = Panel::Spi,
        KeyCode::Char('4') => app.panel = Panel::OneWire,
        KeyCode::Char('5') => app.panel = Panel::Uart,
        KeyCode::Char('6') => app.panel = Panel::Log,
        _ => match app.panel {
            Panel::Pins => handle_pins_key(app, device, key),
            // The rest take printable keys and are dispatched above.
            Panel::I2c | Panel::Spi | Panel::OneWire | Panel::Uart | Panel::Log => {}
        },
    }
}

fn handle_prompt_key(app: &mut App, device: &Device, key: KeyEvent) {
    let Some(prompt) = &mut app.prompt else {
        return;
    };
    match key.code {
        KeyCode::Esc => app.prompt = None,
        KeyCode::Backspace => {
            prompt.input.pop();
        }
        KeyCode::Char(c) if c.is_ascii_digit() => prompt.input.push(c),
        KeyCode::Enter => {
            let kind = prompt.kind;
            let value: Result<u32, _> = prompt.input.parse();
            app.prompt = None;
            match (kind, value) {
                (PromptKind::SupplyMillivolts, Ok(millivolts)) => {
                    // Checked again on the device thread; doing it here too
                    // means the refusal appears instantly rather than after a
                    // round trip.
                    match buspiratelib::safety::check_supply_mv(millivolts) {
                        Ok(()) => device.send(Command::SetSupply {
                            millivolts,
                            milliamps: 300,
                        }),
                        Err(message) => app.alert = Some(message),
                    }
                }
                (PromptKind::I2cReadLength, Ok(length)) => {
                    app.i2c.read_length = length as usize;
                }
                (PromptKind::SpiReadLength, Ok(length)) => {
                    app.spi.read_length = length as usize;
                }
                (PromptKind::SpiSpeed, Ok(speed)) if speed > 0 => {
                    app.spi.speed_hz = speed;
                    if app.spi.connected {
                        device.send(Command::SpiEnter {
                            speed_hz: speed,
                            mode: app.spi.mode,
                        });
                    }
                }
                (PromptKind::OneWireReadLength, Ok(length)) => {
                    app.onewire.read_length = length as usize;
                }
                (PromptKind::UartBaud, Ok(baud)) if baud > 0 => {
                    app.uart.baud = baud;
                    if app.uart.connected {
                        device.send(Command::UartEnter { baud });
                    }
                }
                (_, _) => app.alert = Some("not a number".to_string()),
            }
        }
        _ => {}
    }
}

fn handle_pins_key(app: &mut App, device: &Device, key: KeyEvent) {
    match key.code {
        KeyCode::Up => app.selected_pin = app.selected_pin.saturating_sub(1),
        KeyCode::Down => {
            app.selected_pin = (app.selected_pin + 1).min(buspiratelib::safety::PIN_COUNT - 1);
        }
        KeyCode::Char('h') => device.send(Command::SetPin {
            pin: app.selected_pin,
            level: Some(true),
        }),
        KeyCode::Char('l') => device.send(Command::SetPin {
            pin: app.selected_pin,
            level: Some(false),
        }),
        KeyCode::Char('i') => device.send(Command::SetPin {
            pin: app.selected_pin,
            level: None,
        }),
        KeyCode::Char('p') => {
            app.prompt = Some(Prompt {
                label: "supply mV".to_string(),
                input: "3300".to_string(),
                kind: PromptKind::SupplyMillivolts,
            })
        }
        KeyCode::Char('o') => device.send(Command::SupplyOff),
        KeyCode::Char('u') => {
            let on = app
                .snapshot
                .as_ref()
                .is_some_and(|s| s.status.pullup_enabled);
            device.send(Command::Pullups(!on));
        }
        _ => {}
    }
}

fn handle_i2c_key(app: &mut App, device: &Device, key: KeyEvent) {
    let control = key.modifiers.contains(KeyModifiers::CONTROL);
    match key.code {
        // Only hex digits and spaces reach the input, which leaves the other
        // letters free as commands — no control-key soup for `scan`.
        KeyCode::Char(c) if !control && (c.is_ascii_hexdigit() || c == ' ') => {
            app.i2c.input.push(c)
        }
        KeyCode::Char('s') if !control => {
            app.i2c.found = None;
            device.send(Command::I2cScan { power: false });
        }
        KeyCode::Char('P') if !control => {
            app.i2c.found = None;
            device.send(Command::I2cScan { power: true });
        }
        KeyCode::Up => app.select_neighbour(false),
        KeyCode::Down => app.select_neighbour(true),
        KeyCode::Backspace => {
            app.i2c.input.pop();
        }
        KeyCode::Char('l') if control => app.i2c.history.clear(),
        KeyCode::Char('n') if control => {
            app.prompt = Some(Prompt {
                label: "read bytes".to_string(),
                input: app.i2c.read_length.to_string(),
                kind: PromptKind::I2cReadLength,
            })
        }
        // A bare read, for parts that stream from an internal pointer.
        KeyCode::Char('r') if control => {
            app.push_i2c(
                true,
                format!(
                    "read {} from 0x{:02x}",
                    app.i2c.read_length, app.i2c.address
                ),
            );
            device.send(Command::I2cTransfer {
                address: app.i2c.address,
                write: Vec::new(),
                read_length: app.i2c.read_length,
            });
        }
        KeyCode::Enter => {
            let text = std::mem::take(&mut app.i2c.input);
            match buspiratelib::hex::parse_bytes(std::slice::from_ref(&text)) {
                Ok(bytes) if bytes.is_empty() => {
                    app.alert = Some("nothing to send".to_string());
                }
                Ok(bytes) => {
                    app.push_i2c(
                        true,
                        format!(
                            "0x{:02x} <- {text}   then read {}",
                            app.i2c.address, app.i2c.read_length
                        ),
                    );
                    device.send(Command::I2cTransfer {
                        address: app.i2c.address,
                        write: bytes,
                        read_length: app.i2c.read_length,
                    });
                }
                Err(message) => {
                    app.i2c.input = text;
                    app.alert = Some(message);
                }
            }
        }
        _ => {}
    }
}

/// Decode the manufacturer byte of a JEDEC ID, the one SPI reply common
/// enough to be worth naming. Silent unless it looks like a real answer.
fn jedec_note(data: &[u8]) -> String {
    if data.len() < 3 || data.iter().all(|b| *b == 0xff) || data.iter().all(|b| *b == 0) {
        return String::new();
    }
    let maker = match data[0] {
        0xef => "Winbond",
        0xc2 => "Macronix",
        0x20 => "Micron/ST",
        0x01 => "Spansion/Cypress",
        0xbf => "SST",
        0x1f => "Atmel/Adesto",
        0x9d => "ISSI",
        0xc8 => "GigaDevice",
        _ => return String::new(),
    };
    // 2^capacity bytes, the usual encoding of the third byte.
    let size = 1u64 << data[2];
    format!("   ({maker}, {} KiB)", size / 1024)
}

fn handle_spi_key(app: &mut App, device: &Device, key: KeyEvent) {
    let control = key.modifiers.contains(KeyModifiers::CONTROL);
    match key.code {
        KeyCode::Char('d') if control => app.spi.duplex = !app.spi.duplex,
        KeyCode::Char('l') if control => app.spi.history.clear(),
        KeyCode::Char('m') if control => {
            app.spi.mode = (app.spi.mode + 1) % 4;
            if app.spi.connected {
                device.send(Command::SpiEnter {
                    speed_hz: app.spi.speed_hz,
                    mode: app.spi.mode,
                });
            }
        }
        KeyCode::Char('s') if control => {
            app.prompt = Some(Prompt {
                label: "speed Hz".to_string(),
                input: app.spi.speed_hz.to_string(),
                kind: PromptKind::SpiSpeed,
            })
        }
        KeyCode::Char('r') if control => {
            app.prompt = Some(Prompt {
                label: "read bytes".to_string(),
                input: app.spi.read_length.to_string(),
                kind: PromptKind::SpiReadLength,
            })
        }
        // The one probe worth a shortcut: 0x9f is the JEDEC ID command on
        // essentially every SPI flash part, so it answers "is anything there?"
        KeyCode::Char('j') if control => {
            if app.spi.connected {
                app.push_spi(true, "9f   (JEDEC ID)".to_string());
                device.send(Command::SpiTransfer {
                    write: vec![0x9f],
                    read_length: 3,
                    duplex: false,
                });
            }
        }
        KeyCode::Enter => {
            if !app.spi.connected {
                device.send(Command::SpiEnter {
                    speed_hz: app.spi.speed_hz,
                    mode: app.spi.mode,
                });
                app.spi.connected = true;
                return;
            }
            let text = std::mem::take(&mut app.spi.input);
            // Parsed here, before anything is sent, so a typo reports the typo
            // rather than confusing the device.
            match buspiratelib::hex::parse_bytes(std::slice::from_ref(&text)) {
                Ok(bytes) if bytes.is_empty() => {
                    app.alert = Some("nothing to send".to_string());
                }
                Ok(bytes) => {
                    app.push_spi(true, text);
                    device.send(Command::SpiTransfer {
                        write: bytes,
                        read_length: app.spi.read_length,
                        duplex: app.spi.duplex,
                    });
                }
                Err(message) => {
                    app.spi.input = text;
                    app.alert = Some(message);
                }
            }
        }
        KeyCode::Backspace => {
            app.spi.input.pop();
        }
        KeyCode::Char(c) if !control => app.spi.input.push(c),
        _ => {}
    }
}

fn handle_onewire_key(app: &mut App, device: &Device, key: KeyEvent) {
    let control = key.modifiers.contains(KeyModifiers::CONTROL);
    if !app.onewire.connected {
        if key.code == KeyCode::Enter {
            device.send(Command::OneWireEnter);
            app.onewire.connected = true;
        }
        return;
    }

    match key.code {
        KeyCode::Char('r') if control => {
            app.push_onewire(true, "reset".to_string());
            device.send(Command::OneWirePresence);
        }
        KeyCode::Char('o') if control => {
            app.push_onewire(true, "read rom (33)".to_string());
            device.send(Command::OneWireReadRom);
        }
        KeyCode::Char('k') if control => {
            app.push_onewire(true, "skip rom (cc)".to_string());
            device.send(Command::OneWireTransfer {
                write: vec![0xcc],
                read_length: 0,
            });
        }
        KeyCode::Char('l') if control => app.onewire.history.clear(),
        KeyCode::Char('n') if control => {
            app.prompt = Some(Prompt {
                label: "read bytes".to_string(),
                input: app.onewire.read_length.to_string(),
                kind: PromptKind::OneWireReadLength,
            })
        }
        KeyCode::Enter => {
            let text = std::mem::take(&mut app.onewire.input);
            match buspiratelib::hex::parse_bytes(std::slice::from_ref(&text)) {
                Ok(bytes) if bytes.is_empty() => {
                    app.alert = Some("nothing to send".to_string());
                }
                Ok(bytes) => {
                    app.push_onewire(true, text);
                    device.send(Command::OneWireTransfer {
                        write: bytes,
                        read_length: app.onewire.read_length,
                    });
                }
                Err(message) => {
                    app.onewire.input = text;
                    app.alert = Some(message);
                }
            }
        }
        KeyCode::Backspace => {
            app.onewire.input.pop();
        }
        KeyCode::Char(c) if !control => app.onewire.input.push(c),
        _ => {}
    }
}

fn handle_uart_key(app: &mut App, device: &Device, key: KeyEvent) {
    let control = key.modifiers.contains(KeyModifiers::CONTROL);
    match key.code {
        KeyCode::Char('h') if control => {
            app.uart.hex = !app.uart.hex;
        }
        KeyCode::Char('l') if control => app.uart.scrollback.clear(),
        KeyCode::Char('b') if control => {
            app.prompt = Some(Prompt {
                label: "baud".to_string(),
                input: app.uart.baud.to_string(),
                kind: PromptKind::UartBaud,
            })
        }
        KeyCode::Enter => {
            if !app.uart.connected {
                // First Enter connects. Entering the mode is deferred until now
                // rather than done on panel switch, so simply looking at the
                // panel does not knock the device out of whatever mode it is in.
                device.send(Command::UartEnter {
                    baud: app.uart.baud,
                });
                app.uart.connected = true;
                return;
            }
            let text = std::mem::take(&mut app.uart.input);
            let mut bytes = text.clone().into_bytes();
            bytes.extend_from_slice(app.uart.line_ending.as_bytes());
            device.send(Command::UartWrite(bytes));
            app.push_uart(true, text);
        }
        KeyCode::Backspace => {
            app.uart.input.pop();
        }
        KeyCode::Char(c) if !control => app.uart.input.push(c),
        _ => {}
    }
}
