//! Signal handling.
//!
//! Two separate problems, both of which are the Rust runtime doing the right
//! thing for a library and the wrong thing for a command-line tool.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

/// True once the user has pressed Ctrl-C.
///
/// Long-running loops poll this and unwind normally, which is what lets
/// `i2c scan --power` put the supply back rather than dying with the rail live.
pub fn interrupted() -> bool {
    INTERRUPTED.load(Ordering::SeqCst)
}

/// Sleep, waking early if interrupted. Returns `false` if it was.
///
/// A plain `thread::sleep` would hold Ctrl-C off for its whole duration, which
/// is what makes an interrupted `adc --watch --interval 5000` feel hung.
pub fn sleep(total: Duration) -> bool {
    // Short enough that Ctrl-C feels immediate, long enough not to spin.
    const SLICE: Duration = Duration::from_millis(50);
    let deadline = Instant::now() + total;
    loop {
        if interrupted() {
            return false;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return true;
        }
        std::thread::sleep(remaining.min(SLICE));
    }
}

#[cfg(unix)]
pub fn install() {
    // SAFETY: `signal` is async-signal-safe to call here, and the handler
    // installed below touches nothing but an atomic and `_exit`.
    unsafe {
        // Rust ignores SIGPIPE at startup so that writing to a closed pipe
        // returns EPIPE rather than killing the process — correct for a
        // library, wrong here. Without this, `buspirate completions bash | head`
        // panics with "failed printing to stdout: Broken pipe" and exits 101,
        // where every other unix tool exits quietly. Restoring the default
        // disposition costs nothing and makes the tool pipe-safe.
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);

        // Catch rather than die, so the tidy-up paths run.
        libc::signal(libc::SIGINT, handle as *const () as usize);
        libc::signal(libc::SIGTERM, handle as *const () as usize);
    }
}

#[cfg(not(unix))]
pub fn install() {
    // No SIGPIPE to restore, and this crate has only ever been built on Linux
    // (serialport links libudev). Ctrl-C keeps its default behaviour, so an
    // interrupted `i2c scan --power` can leave the supply enabled.
}

/// One test, deliberately. The handler is process-wide state and a *second*
/// SIGINT calls `_exit`, which would take the test runner down with it.
#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn sigint_sets_the_flag_and_shortens_a_sleep() {
        install();
        assert!(!interrupted(), "flag set before any signal");

        // SAFETY: raising SIGINT at ourselves; the handler only touches an
        // atomic. Exactly once — twice would `_exit`.
        unsafe { libc::raise(libc::SIGINT) };
        assert!(
            interrupted(),
            "handler did not run, or did not set the flag"
        );

        // The point of the flag: a long sleep gives up promptly rather than
        // holding Ctrl-C off for its full duration.
        let started = Instant::now();
        assert!(
            !sleep(Duration::from_secs(30)),
            "sleep ignored the interrupt"
        );
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "sleep took {:?}, so Ctrl-C would feel hung",
            started.elapsed()
        );

        // Leave the flag set: there is no way to un-raise a signal, and no
        // other test in this binary reads it.
    }
}

#[cfg(unix)]
extern "C" fn handle(_signal: libc::c_int) {
    // A second interrupt leaves at once. Whatever the tidy-up was doing is
    // evidently not working, and trapping someone in a process that will not
    // quit is worse than skipping it.
    if INTERRUPTED.swap(true, Ordering::SeqCst) {
        // `_exit`, not `exit`: only async-signal-safe calls are legal in a
        // handler, and `exit` runs atexit hooks and flushes stdio.
        unsafe { libc::_exit(super::exit::INTERRUPTED as libc::c_int) };
    }
}
