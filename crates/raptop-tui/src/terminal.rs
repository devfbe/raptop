//! Terminal setup and teardown that survives panics, signals and errors.
//!
//! raptop puts the terminal into raw mode, switches to the alternate screen
//! and turns on mouse capture (clicks, wheel and drags — not bare pointer
//! motion, which would wake the app up on every mouse move). All three must be
//! undone however the process ends, or the user's shell is left unusable:
//!
//! - normal exit or an early `?` return → [`TerminalGuard`]'s `Drop`
//! - panic → a chained panic hook installed by [`init`]
//! - `SIGTERM` / `SIGHUP` / `SIGINT` → a flag the event loop polls via
//!   `quit_requested`, so the loop ends and the guard restores
//! - Ctrl+Z / `SIGTSTP` → `suspend` restores the terminal, stops the
//!   process and sets everything up again on `SIGCONT`

use std::io::{self, stdout};
use std::sync::atomic::{AtomicBool, Ordering};

use crossterm::{
    cursor::Show,
    event::DisableMouseCapture,
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{DefaultTerminal, Terminal, backend::CrosstermBackend};

/// Set from the signal handler on SIGTERM, SIGHUP or SIGINT.
static QUIT_REQUESTED: AtomicBool = AtomicBool::new(false);
/// Set from the signal handler on SIGTSTP.
static SUSPEND_REQUESTED: AtomicBool = AtomicBool::new(false);
/// Whether mouse capture is wanted, so resuming after Ctrl+Z restores
/// the state the user chose instead of always turning it on.
static MOUSE_CAPTURE: AtomicBool = AtomicBool::new(true);

/// Restores the terminal when dropped. Returned by [`init`].
#[must_use = "dropping the guard restores the terminal immediately"]
pub struct TerminalGuard {
    _private: (),
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        restore();
    }
}

/// Take over the terminal: raw mode, alternate screen, mouse capture.
///
/// Also installs the panic hook and signal handlers described in the module
/// docs. Keep the returned guard alive for as long as the UI runs. If setup
/// fails half-way, whatever was already switched on is switched off again
/// before the error is returned.
///
/// # Errors
///
/// Fails when a signal handler cannot be installed or the terminal cannot
/// be switched into raw mode / the alternate screen.
pub fn init() -> io::Result<(TerminalGuard, DefaultTerminal)> {
    install_signal_handlers()?;
    install_panic_hook();
    // Created before touching the terminal so a failure below still restores.
    let guard = TerminalGuard { _private: () };
    enter()?;
    let terminal = Terminal::new(CrosstermBackend::new(stdout()))?;
    Ok((guard, terminal))
}

/// Undo everything [`init`] did to the terminal. Safe to call repeatedly.
pub(crate) fn restore() {
    // Errors are ignored on purpose: this runs on the way out (drop, panic,
    // suspend) where there is nobody left to report them to, and each step
    // should be attempted even if an earlier one failed.
    let _ = execute!(stdout(), DisableMouseCapture);
    let _ = disable_raw_mode();
    let _ = execute!(stdout(), LeaveAlternateScreen, Show);
}

/// Whether a termination signal (SIGTERM, SIGHUP, SIGINT) has arrived.
pub(crate) fn quit_requested() -> bool {
    QUIT_REQUESTED.load(Ordering::Relaxed)
}

/// Whether SIGTSTP arrived since the last call; clears the request.
pub(crate) fn take_suspend_request() -> bool {
    SUSPEND_REQUESTED.swap(false, Ordering::Relaxed)
}

/// Hand the terminal back to the shell and stop the process (like Ctrl+Z
/// in any other program). Returns after the shell resumes us (`fg`), with
/// the terminal set up and cleared for a full redraw.
///
/// # Errors
///
/// Fails when the terminal cannot be set up again after resuming.
pub(crate) fn suspend(terminal: &mut DefaultTerminal) -> io::Result<()> {
    restore();
    // Stop with the default action; our own SIGTSTP handler would just set
    // the flag again.
    set_signal_handler(libc::SIGTSTP, libc::SIG_DFL)?;
    // SAFETY: raise() has no memory-safety preconditions.
    unsafe {
        libc::raise(libc::SIGTSTP);
    }
    // Execution continues here after SIGCONT.
    set_signal_handler(
        libc::SIGTSTP,
        on_suspend_signal as *const () as libc::sighandler_t,
    )?;
    enter()?;
    terminal.clear()
}

/// Turn mouse capture on or off while the UI runs.
///
/// With capture off the terminal handles the mouse itself again, so text
/// can be selected and copied as usual.
///
/// # Errors
///
/// Fails when the escape sequence cannot be written to the terminal.
pub(crate) fn set_mouse_capture(enabled: bool) -> io::Result<()> {
    MOUSE_CAPTURE.store(enabled, Ordering::Relaxed);
    if enabled {
        execute!(stdout(), EnableClickCapture)
    } else {
        execute!(stdout(), DisableMouseCapture)
    }
}

fn enter() -> io::Result<()> {
    enable_raw_mode()?;
    execute!(stdout(), EnterAlternateScreen)?;
    if MOUSE_CAPTURE.load(Ordering::Relaxed) {
        execute!(stdout(), EnableClickCapture)?;
    }
    Ok(())
}

/// crossterm's `EnableMouseCapture` without any-motion tracking (`?1003h`).
///
/// raptop only uses clicks, the wheel and button drags. With any-motion
/// tracking the terminal reports every pointer movement, each of which wakes
/// the event loop. [`DisableMouseCapture`] still switches all of these off.
struct EnableClickCapture;

impl crossterm::Command for EnableClickCapture {
    fn write_ansi(&self, f: &mut impl std::fmt::Write) -> std::fmt::Result {
        f.write_str(concat!(
            "\x1b[?1000h", // normal tracking: button presses and releases
            "\x1b[?1002h", // button-event tracking: motion only while pressed
            "\x1b[?1015h", // RXVT extended coordinates
            "\x1b[?1006h", // SGR extended coordinates
        ))
    }

    #[cfg(windows)]
    fn execute_winapi(&self) -> io::Result<()> {
        crossterm::event::EnableMouseCapture.execute_winapi()
    }
}

fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore();
        previous(info);
    }));
}

fn install_signal_handlers() -> io::Result<()> {
    for signal in [libc::SIGTERM, libc::SIGHUP, libc::SIGINT] {
        set_signal_handler(signal, on_quit_signal as *const () as libc::sighandler_t)?;
    }
    set_signal_handler(
        libc::SIGTSTP,
        on_suspend_signal as *const () as libc::sighandler_t,
    )
}

extern "C" fn on_quit_signal(_: libc::c_int) {
    // Only an atomic store: anything else is not async-signal-safe.
    QUIT_REQUESTED.store(true, Ordering::Relaxed);
}

extern "C" fn on_suspend_signal(_: libc::c_int) {
    SUSPEND_REQUESTED.store(true, Ordering::Relaxed);
}

fn set_signal_handler(signal: libc::c_int, handler: libc::sighandler_t) -> io::Result<()> {
    // SAFETY: `action` is fully initialised (zeroed, then the handler, flags
    // and an empty mask set) before it is passed to sigaction(), and the
    // handlers only perform atomic stores, which are async-signal-safe.
    // SA_RESTART keeps blocking reads/writes from failing with EINTR.
    let result = unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = handler;
        action.sa_flags = libc::SA_RESTART;
        libc::sigemptyset(&mut action.sa_mask);
        libc::sigaction(signal, &action, std::ptr::null_mut())
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mouse_capture_does_not_ask_for_motion_events() {
        use crossterm::Command;
        let mut ansi = String::new();
        EnableClickCapture
            .write_ansi(&mut ansi)
            .expect("write to a String");
        assert!(!ansi.contains("?1003h"), "no any-motion tracking: {ansi:?}");
        for mode in ["?1000h", "?1002h", "?1006h"] {
            assert!(ansi.contains(mode), "{mode} missing from {ansi:?}");
        }
    }

    #[test]
    fn test_termination_signals_request_quit() {
        install_signal_handlers().expect("install handlers");
        for signal in [libc::SIGTERM, libc::SIGHUP, libc::SIGINT] {
            QUIT_REQUESTED.store(false, Ordering::Relaxed);
            // SAFETY: raise() has no memory-safety preconditions; the handler
            // installed above turns the signal into a flag.
            unsafe {
                libc::raise(signal);
            }
            assert!(quit_requested(), "signal {signal} should request quit");
        }
    }

    #[test]
    fn test_sigtstp_requests_suspend_once() {
        install_signal_handlers().expect("install handlers");
        // SAFETY: as above; the handler keeps SIGTSTP from stopping the test.
        unsafe {
            libc::raise(libc::SIGTSTP);
        }
        assert!(take_suspend_request());
        assert!(!take_suspend_request(), "the request is consumed");
    }
}
