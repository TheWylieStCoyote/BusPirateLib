//! The device thread.
//!
//! Owns the [`BusPirate`] outright. Nothing else may touch it, because every
//! call blocks: the firmware allows itself a full second per byte on a UART
//! read, so a 16-byte read holds the device for 16 seconds. Inline, that would
//! be 16 seconds of frozen UI.

use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use buspiratelib::i2c::I2cConfig;
use buspiratelib::power::PsuStatus;
use buspiratelib::safety;
use buspiratelib::spi::{SpiConfig, SpiMode};
use buspiratelib::uart::UartConfig;
use buspiratelib::{BusPirate, Status};

/// How often the header is refreshed when nothing else is happening.
///
/// One `StatusRequest` carries the PSU, pull-ups, ADC and both pin registers,
/// so this is a single 5.3 ms round trip — about 2.5% of the device's time.
const REFRESH: Duration = Duration::from_millis(200);

/// How long to listen for unsolicited UART data in one go. Short, so a command
/// typed during the wait is picked up promptly.
const LISTEN: Duration = Duration::from_millis(50);

/// Idle sleep when there is nothing else to do.
const TICK: Duration = Duration::from_millis(10);

/// Settling time after switching the supply on, before the bus is trusted.
const SETTLE: Duration = Duration::from_millis(200);

impl Command {
    /// What to write in the log panel. The library logs only unusual events —
    /// a healthy status poll produces nothing — so without this the panel looks
    /// broken rather than quiet.
    fn describe(&self) -> String {
        match self {
            Command::Shutdown => "shutdown".to_string(),
            Command::SetSupply {
                millivolts,
                milliamps,
            } => format!("supply on: {millivolts} mV, {milliamps} mA limit"),
            Command::SupplyOff => "supply off".to_string(),
            Command::Pullups(on) => format!("pull-ups {}", if *on { "on" } else { "off" }),
            Command::SetPin { pin, level } => match level {
                Some(true) => format!("IO{pin} driven high"),
                Some(false) => format!("IO{pin} driven low"),
                None => format!("IO{pin} released to input"),
            },
            Command::I2cScan { power } => {
                format!(
                    "i2c scan{}",
                    if *power {
                        " with power and pull-ups"
                    } else {
                        ""
                    }
                )
            }
            Command::I2cTransfer {
                address,
                write,
                read_length,
            } => format!(
                "i2c 0x{address:02x}: write {} bytes, read {read_length}",
                write.len()
            ),
            Command::SpiEnter { speed_hz, mode } => {
                format!("enter SPI at {speed_hz} Hz, mode {mode}")
            }
            Command::SpiTransfer {
                write,
                read_length,
                duplex,
            } => {
                if *duplex {
                    format!("spi duplex transfer of {} bytes", write.len())
                } else {
                    format!("spi write {} bytes, read {read_length}", write.len())
                }
            }
            Command::OneWireEnter => "enter 1-Wire".to_string(),
            Command::OneWirePresence => "1-wire reset".to_string(),
            Command::OneWireReadRom => "1-wire read rom".to_string(),
            Command::OneWireTransfer { write, read_length } => {
                format!("1-wire write {} bytes, read {read_length}", write.len())
            }
            Command::UartEnter { baud } => format!("enter UART at {baud} baud"),
            Command::UartWrite(bytes) => format!("uart transmit {} bytes", bytes.len()),
        }
    }
}

pub enum Command {
    Shutdown,
    SetSupply {
        millivolts: u32,
        milliamps: u16,
    },
    SupplyOff,
    Pullups(bool),
    /// Drive a pin. `None` releases it back to an input.
    SetPin {
        pin: u8,
        level: Option<bool>,
    },
    /// Probe every non-reserved address, optionally powering the bus first.
    I2cScan {
        power: bool,
    },
    /// One I2C transaction against `address`: write, then read if asked.
    I2cTransfer {
        address: u8,
        write: Vec<u8>,
        read_length: usize,
    },
    /// Enter SPI mode and stay there.
    SpiEnter {
        speed_hz: u32,
        mode: u8,
    },
    /// One SPI transaction. `duplex` uses the firmware's simultaneous
    /// bidirectional path; otherwise it writes then clocks `read_length` bytes.
    SpiTransfer {
        write: Vec<u8>,
        read_length: usize,
        duplex: bool,
    },
    /// Enter 1-Wire mode and stay there.
    OneWireEnter,
    /// Reset the bus and report whether anything answered.
    OneWirePresence,
    /// Reset, then READ ROM. Single device only; the CRC is checked.
    OneWireReadRom,
    /// Reset, write bytes, then read.
    OneWireTransfer {
        write: Vec<u8>,
        read_length: usize,
    },
    /// Enter UART mode and stay there, so later writes cost one round trip.
    UartEnter {
        baud: u32,
    },
    UartWrite(Vec<u8>),
}

pub enum Event {
    Snapshot(Box<Snapshot>),
    /// A poll failed. The thread keeps going; one bad poll is not fatal, and
    /// the next good one clears it.
    Failed(String),
    /// A command the user asked for failed. Distinct from `Failed` because it
    /// must not be wiped by the next successful poll 200 ms later.
    CommandFailed(String),
    /// Something worth telling the user that is not an error.
    Note(String),
    ScanResult(Vec<u8>),
    /// A line for the I2C panel.
    I2cResult(String),
    /// Bytes returned by an SPI transaction.
    SpiResult(Vec<u8>),
    /// A line for the 1-Wire panel.
    OneWireResult(String),
    /// Bytes that arrived on UART RX without being asked for.
    UartRx(Vec<u8>),
    /// A long operation started or finished, so the UI can say it is busy.
    Busy(bool),
    /// The thread has stopped and will send nothing further.
    Stopped,
}

pub struct Snapshot {
    pub status: Status,
    /// How long the request took. On screen because it is the first sign the
    /// device is struggling.
    pub round_trip: Duration,
}

pub struct Device {
    commands: Sender<Command>,
    pub events: Receiver<Event>,
    thread: Option<JoinHandle<()>>,
}

impl Device {
    /// Take ownership of an already-open device and start polling it.
    ///
    /// Opening happens on the caller's thread deliberately: a missing or silent
    /// device should be reported as ordinary text before the terminal is put
    /// into raw mode, not flashed behind a UI that is about to exit.
    pub fn spawn(bp: BusPirate) -> Self {
        let (commands, command_rx) = channel();
        let (event_tx, events) = channel();

        let thread = thread::spawn(move || {
            let mut worker = Worker {
                bp,
                events: event_tx,
                uart_active: false,
                original_supply: None,
            };
            worker.run(&command_rx);
        });

        Self {
            commands,
            events,
            thread: Some(thread),
        }
    }

    /// Stop the thread and collect anything it said on the way out.
    ///
    /// The supply restore happens during shutdown, so its note is produced
    /// after the UI has stopped reading events. Draining here is what keeps it
    /// from being written to a channel nobody is listening to.
    pub fn shutdown(mut self) -> Vec<String> {
        let _ = self.commands.send(Command::Shutdown);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let mut notes = Vec::new();
        while let Ok(event) = self.events.try_recv() {
            if let Event::Note(message) = event {
                notes.push(message);
            }
        }
        notes
    }

    pub fn send(&self, command: Command) {
        // A dead thread shows up as the event channel closing; there is nothing
        // useful to do with the failure here.
        let _ = self.commands.send(command);
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        // Ask first, then wait. The thread holds the serial port and may still
        // have the supply to put back, and leaving it running past the UI would
        // keep the port open against the next run.
        let _ = self.commands.send(Command::Shutdown);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The 1-Wire family code, the first ROM byte. Only the parts someone is
/// likely to have on a bench; anything else is reported as its number.
fn family_name(family: u8) -> &'static str {
    match family {
        0x01 => "DS1990A serial number",
        0x10 => "DS18S20 thermometer",
        0x28 => "DS18B20 thermometer",
        0x22 => "DS1822 thermometer",
        0x26 => "DS2438 battery monitor",
        0x2d => "DS2431 EEPROM",
        0x3a => "DS2413 dual switch",
        _ => "unknown",
    }
}

struct Worker {
    bp: BusPirate,
    events: Sender<Event>,
    /// Whether the device is currently in UART mode. Tracked so a keystroke
    /// costs one round trip instead of re-entering the mode every time — and
    /// because re-entering it risks discarding buffered receive data.
    uart_active: bool,
    /// The supply state before this session first touched it, so exiting can
    /// put it back. Recorded on the first change, never overwritten.
    original_supply: Option<PsuStatus>,
}

impl Worker {
    fn run(&mut self, commands: &Receiver<Command>) {
        let mut last_refresh: Option<Instant> = None;

        loop {
            match commands.try_recv() {
                Ok(Command::Shutdown) | Err(TryRecvError::Disconnected) => break,
                Ok(command) => {
                    // Long operations are announced so the UI can show it is
                    // busy rather than looking frozen.
                    let _ = self.events.send(Event::Busy(true));
                    let description = command.describe();
                    let started = Instant::now();
                    self.execute(command);
                    log::info!(
                        "{description} ({:.0} ms)",
                        started.elapsed().as_secs_f64() * 1000.0
                    );
                    let _ = self.events.send(Event::Busy(false));
                    // Force a refresh: a command almost always changes
                    // something the header shows.
                    last_refresh = None;
                    continue;
                }
                Err(TryRecvError::Empty) => {}
            }

            if last_refresh.is_none_or(|at| at.elapsed() >= REFRESH) {
                let started = Instant::now();
                let event = match self.bp.status() {
                    Ok(status) => Event::Snapshot(Box::new(Snapshot {
                        status,
                        round_trip: started.elapsed(),
                    })),
                    Err(e) => Event::Failed(e.to_string()),
                };
                last_refresh = Some(Instant::now());
                if self.events.send(event).is_err() {
                    break;
                }
                continue;
            }

            if self.uart_active {
                // Listening sends nothing, which is what makes it work: the
                // firmware pushes received data only while no request is
                // outstanding. This doubles as the idle sleep.
                match self.bp.poll_async(LISTEN) {
                    Ok(frames) => {
                        for frame in frames {
                            if !frame.is_empty() {
                                let _ = self.events.send(Event::UartRx(frame));
                            }
                        }
                    }
                    Err(e) => {
                        let _ = self.events.send(Event::Failed(e.to_string()));
                    }
                }
            } else {
                thread::sleep(TICK);
            }
        }

        self.restore();
        let _ = self.events.send(Event::Stopped);
    }

    fn execute(&mut self, command: Command) {
        let result = match command {
            // Handled by the caller.
            Command::Shutdown => Ok(()),

            Command::SetSupply {
                millivolts,
                milliamps,
            } => {
                if let Err(message) = safety::check_supply_mv(millivolts) {
                    let _ = self.events.send(Event::CommandFailed(message));
                    return;
                }
                self.remember_supply();
                self.bp.power().enable(millivolts, milliamps).map(|_| ())
            }

            Command::SupplyOff => {
                self.remember_supply();
                self.bp.power().disable()
            }

            Command::Pullups(on) => {
                self.remember_supply();
                self.bp.power().pullups(on)
            }

            Command::SetPin { pin, level } => match level {
                Some(high) => self.bp.io().set_pin(pin, high),
                // Direction bit cleared for this pin only: back to an input,
                // leaving the other seven alone.
                None => self.bp.io().set_direction(1 << pin, 0),
            },

            Command::I2cScan { power } => {
                // Entering I2C mode ends UART mode on the device, so stop
                // listening for pushes that can no longer arrive.
                self.uart_active = false;
                self.scan(power)
            }

            Command::I2cTransfer {
                address,
                write,
                read_length,
            } => {
                // Entering I2C ends UART mode on the device.
                self.uart_active = false;
                let mut buf = vec![0u8; read_length];
                let outcome = self.bp.i2c(I2cConfig::default()).and_then(|mut i2c| {
                    match (write.is_empty(), read_length) {
                        // A bare read, for parts that stream from an internal
                        // pointer rather than taking a register number.
                        (true, _) => i2c.read(address, &mut buf).map(|()| true),
                        (false, 0) => i2c.write(address, &write).map(|()| false),
                        (false, _) => i2c.write_read(address, &write, &mut buf).map(|()| true),
                    }
                });
                match outcome {
                    Ok(true) => {
                        let hex = buf
                            .iter()
                            .map(|b| format!("{b:02x}"))
                            .collect::<Vec<_>>()
                            .join(" ");
                        let _ = self.events.send(Event::I2cResult(hex));
                        Ok(())
                    }
                    Ok(false) => {
                        let _ = self
                            .events
                            .send(Event::I2cResult(format!("wrote {} bytes", write.len())));
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            }

            Command::SpiEnter { speed_hz, mode } => {
                // Entering SPI ends UART mode on the device.
                self.uart_active = false;
                let config = SpiConfig {
                    speed_hz,
                    mode: match mode {
                        1 => SpiMode::Mode1,
                        2 => SpiMode::Mode2,
                        3 => SpiMode::Mode3,
                        _ => SpiMode::Mode0,
                    },
                    ..Default::default()
                };
                self.bp.spi(config).map(|_| ())
            }

            Command::SpiTransfer {
                write,
                read_length,
                duplex,
            } => {
                let result = if duplex {
                    self.bp.spi_transfer(&write, true)
                } else {
                    self.bp.spi_exchange(&write, read_length, true, true)
                };
                match result {
                    Ok(data) => {
                        let _ = self.events.send(Event::SpiResult(data));
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            }

            Command::OneWireEnter => {
                self.uart_active = false;
                self.bp.onewire().map(|_| ())
            }

            Command::OneWirePresence => match self.bp.onewire().and_then(|mut w| w.presence()) {
                Ok(present) => {
                    let _ = self.events.send(Event::OneWireResult(
                        if present {
                            "a device answered the reset"
                        } else {
                            "nothing answered the reset"
                        }
                        .to_string(),
                    ));
                    Ok(())
                }
                Err(e) => Err(e),
            },

            Command::OneWireReadRom => match self.bp.onewire().and_then(|mut w| w.read_rom()) {
                Ok(rom) => {
                    let hex = rom
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect::<Vec<_>>()
                        .join(" ");
                    // The family code is the first byte and identifies the part
                    // type, which is the one thing worth decoding here.
                    let _ = self.events.send(Event::OneWireResult(format!(
                        "{hex}   (family {:02x}: {})",
                        rom[0],
                        family_name(rom[0])
                    )));
                    Ok(())
                }
                Err(e) => Err(e),
            },

            Command::OneWireTransfer { write, read_length } => {
                let mut buf = vec![0u8; read_length];
                match self
                    .bp
                    .onewire()
                    .and_then(|mut w| w.transfer(&write, &mut buf))
                {
                    Ok(()) => {
                        let hex = buf
                            .iter()
                            .map(|b| format!("{b:02x}"))
                            .collect::<Vec<_>>()
                            .join(" ");
                        let _ = self.events.send(Event::OneWireResult(hex));
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            }

            Command::UartEnter { baud } => {
                let config = UartConfig {
                    baud,
                    ..Default::default()
                };
                match self.bp.uart(config) {
                    Ok(_) => {
                        self.uart_active = true;
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            }

            Command::UartWrite(bytes) => {
                // Deliberately not `bp.uart()`: that re-enters the mode, which
                // costs two extra round trips per line and risks discarding
                // buffered receive data.
                self.bp.uart_exchange(&bytes, 0).map(|_| ())
            }
        };

        if let Err(e) = result {
            log::warn!("request failed: {e}");
            let _ = self.events.send(Event::CommandFailed(e.to_string()));
        }
    }

    fn scan(&mut self, power: bool) -> buspiratelib::Result<()> {
        if power {
            self.remember_supply();
            self.bp.power().enable(3300, 300)?;
            self.bp.power().pullups(true)?;
            thread::sleep(SETTLE);
        }

        let found = self
            .bp
            .i2c(I2cConfig::default())
            .and_then(|mut i2c| i2c.scan())?;

        let _ = self.events.send(Event::ScanResult(found));
        Ok(())
    }

    /// Record the supply state before this session first changes it.
    ///
    /// Called before every change and deliberately keeps only the first one:
    /// what matters on exit is how the device looked when we arrived, not how
    /// it looked one step ago.
    fn remember_supply(&mut self) {
        if self.original_supply.is_none()
            && let Ok(psu) = self.bp.power().measure()
        {
            self.original_supply = Some(psu);
        }
    }

    /// Put the supply back the way it was found.
    ///
    /// A live rail outliving the UI that switched it on is the failure this
    /// project keeps circling back to. For a supply that persists past the
    /// session, `buspirate power on` is the tool.
    fn restore(&mut self) {
        let Some(original) = self.original_supply.take() else {
            return;
        };

        let changed = match self.bp.power().measure() {
            Ok(now) => now.enabled != original.enabled,
            // Cannot tell, so act on the safer assumption.
            Err(_) => true,
        };
        if !changed {
            return;
        }

        let outcome = if original.enabled {
            self.bp
                .power()
                .enable(original.set_mv, original.set_ma as u16)
                .map(|_| ())
        } else {
            let _ = self.bp.power().pullups(false);
            self.bp.power().disable()
        };

        let note = match (outcome, original.enabled) {
            (Ok(()), true) => format!("supply restored to {} mV", original.set_mv),
            (Ok(()), false) => "supply and pull-ups switched back off".to_string(),
            (Err(e), _) => format!("could not restore the supply: {e}"),
        };
        let _ = self.events.send(Event::Note(note));
    }
}
