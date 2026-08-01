//! Termination signals.
//!
//! Ctrl-C arrives as a key event once the terminal is in raw mode, so it needs
//! no handler. SIGTERM and SIGHUP do: `tmux kill-session`, a closed terminal
//! window, or `kill` would otherwise take the process down between the supply
//! being switched on and the tidy-up that switches it back off — leaving a live
//! rail behind with the UI gone. Found exactly that way.

use std::sync::atomic::{AtomicBool, Ordering};

static TERMINATING: AtomicBool = AtomicBool::new(false);

/// True once a termination signal has arrived. The UI loop polls this and
/// exits through its normal path, which is what runs the restore.
pub fn terminating() -> bool {
    TERMINATING.load(Ordering::SeqCst)
}

#[cfg(unix)]
pub fn install() {
    // SAFETY: the handler touches nothing but an atomic, which is
    // async-signal-safe.
    unsafe {
        libc::signal(libc::SIGTERM, handle as *const () as usize);
        libc::signal(libc::SIGHUP, handle as *const () as usize);
    }
}

#[cfg(not(unix))]
pub fn install() {}

#[cfg(unix)]
extern "C" fn handle(_signal: libc::c_int) {
    // Only a flag. Restoring the supply means serial I/O, which is not legal in
    // a signal handler; the main loop does it a few milliseconds later.
    TERMINATING.store(true, Ordering::SeqCst);
}
