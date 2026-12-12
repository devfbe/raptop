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
//! - the terminal vanishes (window closed, SSH dropped, tmux pane killed)
//!   → `wait_for_input` on the `input` terminal reports the hangup and
//!   the loop ends. crossterm runs with its `use-dev-tty` reader, which on
//!   a hung-up terminal returns after its timeout: its default mio reader
//!   spins forever on `read() == 0`, deaf even to SIGTERM.

use std::io::{self, stdout};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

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

/// The terminal crossterm reads input from — stdin if it is a terminal,
/// else `/dev/tty` — for [`wait_for_input`] to watch.
///
/// # Errors
///
/// Fails when stdin cannot be duplicated or `/dev/tty` cannot be opened
/// (no controlling terminal).
pub(crate) fn input() -> io::Result<OwnedFd> {
    let stdin = io::stdin();
    // SAFETY: isatty(3) only inspects the descriptor, which stdin keeps open.
    if unsafe { libc::isatty(stdin.as_fd().as_raw_fd()) } == 1 {
        stdin.as_fd().try_clone_to_owned()
    } else {
        Ok(std::fs::File::open("/dev/tty")?.into())
    }
}

/// What [`wait_for_input`] found on the terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Input {
    /// Input is waiting, or a signal (a resize) cut the wait short.
    Ready,
    /// Nothing arrived before the timeout.
    Idle,
    /// The terminal is gone: nothing will ever arrive again.
    HungUp,
}

/// Wait up to `timeout` for input on the terminal `tty`.
///
/// A hangup wins over waiting input: a vanished terminal reads as both.
///
/// # Errors
///
/// Fails when poll(2) fails for another reason than a signal.
pub(crate) fn wait_for_input(tty: BorrowedFd<'_>, timeout: Duration) -> io::Result<Input> {
    let mut pollfd = libc::pollfd {
        fd: tty.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    let millis = libc::c_int::try_from(timeout.as_millis()).unwrap_or(libc::c_int::MAX);
    // SAFETY: `pollfd` is one valid, initialised entry, and its descriptor
    // is borrowed for the whole call.
    let ready = unsafe { libc::poll(&raw mut pollfd, 1, millis) };
    if ready < 0 {
        let error = io::Error::last_os_error();
        return if error.kind() == io::ErrorKind::Interrupted {
            Ok(Input::Ready)
        } else {
            Err(error)
        };
    }
    if pollfd.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
        Ok(Input::HungUp)
    } else if pollfd.revents & libc::POLLIN != 0 {
        Ok(Input::Ready)
    } else {
        Ok(Input::Idle)
    }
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

    use std::os::fd::{AsFd, FromRawFd, OwnedFd};

    /// A pipe: `(read end, write end)`.
    fn pipe() -> (OwnedFd, OwnedFd) {
        let mut fds = [0; 2];
        // SAFETY: `fds` has room for the two descriptors pipe(2) writes.
        let result = unsafe { libc::pipe(fds.as_mut_ptr()) };
        assert_eq!(result, 0, "pipe: {}", io::Error::last_os_error());
        // SAFETY: pipe(2) succeeded, so both are open and owned by nobody else.
        unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) }
    }

    #[test]
    fn test_wait_for_input_times_out_without_input() {
        let (reader, _writer) = pipe();
        let input = wait_for_input(reader.as_fd(), Duration::from_millis(10)).expect("poll");
        assert_eq!(input, Input::Idle);
    }

    #[test]
    fn test_wait_for_input_reports_waiting_input() {
        let (reader, writer) = pipe();
        let written = write_bytes(&writer, b"q");
        assert_eq!(written, 1);
        let input = wait_for_input(reader.as_fd(), Duration::from_secs(5)).expect("poll");
        assert_eq!(input, Input::Ready);
    }

    #[test]
    fn test_wait_for_input_reports_a_hung_up_terminal_even_with_input_left() {
        // A vanished terminal reads as readable *and* hung up; crossterm
        // would then spin forever on read() == 0, so the hangup must win.
        let (reader, writer) = pipe();
        write_bytes(&writer, b"q");
        drop(writer);
        let input = wait_for_input(reader.as_fd(), Duration::from_secs(5)).expect("poll");
        assert_eq!(input, Input::HungUp);
    }

    /// write(2) `bytes` to `fd`.
    fn write_bytes(fd: &OwnedFd, bytes: &[u8]) -> isize {
        // SAFETY: `bytes` is valid for its length; `fd` is open.
        unsafe { libc::write(fd.as_raw_fd(), bytes.as_ptr().cast(), bytes.len()) }
    }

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
