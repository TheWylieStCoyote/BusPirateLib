//! Captures the crate's `log` output into a ring buffer the UI can render.
//!
//! Worth the few lines: the library is already instrumented, but the only way
//! to see any of it today is `-vv` on the CLI, which is useless here because it
//! would scribble over the display. A pane is the difference between "it didn't
//! work" and knowing which request failed.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

/// Kept small. This is a tail for diagnosing what just happened, not a log
/// file, and an unbounded buffer in a long-lived UI is a leak.
const CAPACITY: usize = 500;

#[derive(Clone)]
pub struct LogBuffer {
    lines: Arc<Mutex<VecDeque<Entry>>>,
}

pub struct Entry {
    pub level: log::Level,
    pub message: String,
}

impl LogBuffer {
    pub fn new() -> Self {
        Self {
            lines: Arc::new(Mutex::new(VecDeque::with_capacity(CAPACITY))),
        }
    }

    /// Install as the global logger. Fails silently if one is already set,
    /// which is not worth surfacing in a UI.
    ///
    /// Leaks one clone rather than using `set_boxed_logger`, which needs the
    /// `log` crate's `std` feature that this crate does not enable. The logger
    /// lives for the whole process either way, so the leak is the honest
    /// spelling of what is happening.
    pub fn install(&self, level: log::LevelFilter) {
        let logger: &'static LogBuffer = Box::leak(Box::new(self.clone()));
        if log::set_logger(logger).is_ok() {
            log::set_max_level(level);
        }
    }

    pub fn with_lines<T>(&self, f: impl FnOnce(&VecDeque<Entry>) -> T) -> T {
        match self.lines.lock() {
            Ok(lines) => f(&lines),
            // A poisoned lock means a logging thread panicked. The UI showing
            // nothing beats the UI panicking too.
            Err(poisoned) => f(&poisoned.into_inner()),
        }
    }
}

impl log::Log for LogBuffer {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        let Ok(mut lines) = self.lines.lock() else {
            return;
        };
        if lines.len() == CAPACITY {
            lines.pop_front();
        }
        lines.push_back(Entry {
            level: record.level(),
            message: record.args().to_string(),
        });
    }

    fn flush(&self) {}
}
