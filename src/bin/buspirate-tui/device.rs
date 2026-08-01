//! The device thread.
//!
//! Owns the [`BusPirate`] outright. Nothing else may touch it, because every
//! call blocks: the firmware allows itself a full second per byte on a UART
//! read, so a 16-byte read holds the device for 16 seconds. Inline, that would
//! be 16 seconds of frozen UI.

use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use buspiratelib::{BusPirate, Status};

/// How often the header is refreshed when nothing else is happening.
///
/// One `StatusRequest` carries the PSU, pull-ups, ADC and both pin registers,
/// so this is a single 5.3 ms round trip — about 2.5% of the device's time.
const REFRESH: Duration = Duration::from_millis(200);

/// Idle sleep. Short enough that a keystroke-driven command is picked up
/// promptly, long enough not to spin a core.
const TICK: Duration = Duration::from_millis(10);

pub enum Command {
    /// Stop, tidy up, and drop the device.
    Shutdown,
}

pub enum Event {
    /// A fresh reading of everything the header shows.
    Snapshot(Box<Snapshot>),
    /// A request failed. The thread keeps going; one bad poll is not fatal.
    Failed(String),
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
    pub fn spawn(mut bp: BusPirate) -> Self {
        let (commands, command_rx) = channel();
        let (event_tx, events) = channel();

        let thread = thread::spawn(move || {
            let mut last_refresh: Option<Instant> = None;

            loop {
                match command_rx.try_recv() {
                    Ok(Command::Shutdown) | Err(TryRecvError::Disconnected) => break,
                    Err(TryRecvError::Empty) => {}
                }

                let due = last_refresh.is_none_or(|at| at.elapsed() >= REFRESH);
                if due {
                    let started = Instant::now();
                    let event = match bp.status() {
                        Ok(status) => Event::Snapshot(Box::new(Snapshot {
                            status,
                            round_trip: started.elapsed(),
                        })),
                        Err(e) => Event::Failed(e.to_string()),
                    };
                    last_refresh = Some(Instant::now());
                    // A send failure means the UI is gone; there is nothing
                    // left to report to.
                    if event_tx.send(event).is_err() {
                        break;
                    }
                }

                thread::sleep(TICK);
            }

            // Tidy-up goes here as panels gain the ability to change device
            // state. Nothing yet changes it, so there is nothing to undo —
            // said explicitly so the gap is not mistaken for an oversight.
            let _ = event_tx.send(Event::Stopped);
        });

        Self {
            commands,
            events,
            thread: Some(thread),
        }
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        // Ask first, then wait. The thread holds the serial port, and leaving
        // it running past the UI would keep the port open against the next run.
        let _ = self.commands.send(Command::Shutdown);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
