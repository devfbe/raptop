//! # 🔫 Process Signal Models
//!
//! Types for sending Unix signals to processes from the TUI.
//! Wraps the `kill(2)` syscall with safe, typed signal variants.

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

use serde::{Deserialize, Serialize};

use super::ProcessSnapshot;

/// 🔫 Unix signals that can be sent to a process.
///
/// Only includes commonly used signals for an interactive process monitor.
///
/// # Examples
///
/// ```
/// use raptop_core::models::ProcessSignal;
///
/// let sig = ProcessSignal::Term;
/// assert_eq!(sig.as_raw(), 15);
/// assert_eq!(sig.to_string(), "SIGTERM");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ProcessSignal {
    /// 📭 SIGTERM (15) — Graceful termination request.
    Term,
    /// 💀 SIGKILL (9) — Forceful immediate termination (cannot be caught).
    Kill,
    /// ⏸️ SIGSTOP (19) — Suspend the process (cannot be caught).
    Stop,
    /// ▶️ SIGCONT (18) — Resume a stopped process.
    Cont,
    /// 🔄 SIGHUP (1) — Hangup / reload configuration.
    Hup,
    /// ⚡ SIGINT (2) — Interrupt (like Ctrl+C).
    Int,
    /// 🧑‍💻 SIGUSR1 (10) — User-defined signal 1.
    Usr1,
    /// 🧑‍💻 SIGUSR2 (12) — User-defined signal 2.
    Usr2,
}

impl ProcessSignal {
    /// All available signals for UI enumeration.
    pub const ALL: &'static [Self] = &[
        Self::Term,
        Self::Kill,
        Self::Stop,
        Self::Cont,
        Self::Hup,
        Self::Int,
        Self::Usr1,
        Self::Usr2,
    ];

    /// Convert to the raw signal number of the platform.
    pub fn as_raw(self) -> libc::c_int {
        match self {
            Self::Term => libc::SIGTERM,
            Self::Kill => libc::SIGKILL,
            Self::Stop => libc::SIGSTOP,
            Self::Cont => libc::SIGCONT,
            Self::Hup => libc::SIGHUP,
            Self::Int => libc::SIGINT,
            Self::Usr1 => libc::SIGUSR1,
            Self::Usr2 => libc::SIGUSR2,
        }
    }

    /// Human-readable description of what the signal does.
    pub fn description(self) -> &'static str {
        match self {
            Self::Term => "Graceful termination (can be caught)",
            Self::Kill => "Forceful kill (CANNOT be caught!)",
            Self::Stop => "Suspend/pause the process",
            Self::Cont => "Resume a stopped process",
            Self::Hup => "Hangup / reload config",
            Self::Int => "Interrupt (like Ctrl+C)",
            Self::Usr1 => "User-defined signal 1",
            Self::Usr2 => "User-defined signal 2",
        }
    }
}

impl std::fmt::Display for ProcessSignal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Term => write!(f, "SIGTERM"),
            Self::Kill => write!(f, "SIGKILL"),
            Self::Stop => write!(f, "SIGSTOP"),
            Self::Cont => write!(f, "SIGCONT"),
            Self::Hup => write!(f, "SIGHUP"),
            Self::Int => write!(f, "SIGINT"),
            Self::Usr1 => write!(f, "SIGUSR1"),
            Self::Usr2 => write!(f, "SIGUSR2"),
        }
    }
}

/// 📋 Result of sending a signal to a process.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignalResult {
    /// Target process ID.
    pub pid: u32,
    /// Signal that was sent.
    pub signal: ProcessSignal,
    /// Whether the signal was successfully delivered.
    pub success: bool,
    /// Error message if the signal failed.
    pub error: Option<String>,
}

/// Why a signal could not be sent.
#[derive(Debug, thiserror::Error)]
pub enum SignalError {
    /// The PID is outside `1..=i32::MAX`. `kill(2)` reads 0 and negative
    /// values as process *groups* (-1: every process we may signal), so such
    /// a PID must never reach it.
    #[error("invalid PID {0}")]
    InvalidPid(u32),
    /// The PID now belongs to a different process than the one the user
    /// picked: the original exited and the number was handed out again.
    #[error("PID {0} now belongs to a different process; not signalled")]
    PidReused(u32),
    /// The process exited before the signal could be sent.
    #[error("process {0} has already exited")]
    Exited(u32),
    /// The kernel refused (no such process, permission denied, …).
    #[error(transparent)]
    Os(#[from] std::io::Error),
}

/// How far two start times of the same process may be apart.
///
/// Start times are whole seconds since the epoch, derived from the boot
/// time in `/proc/stat`. The kernel recomputes that boot time from the wall
/// clock, so NTP adjustments can move it by a second between two reads.
const START_TIME_TOLERANCE_SECS: u64 = 1;

/// A process, identified in a way that survives PID reuse.
///
/// A bare PID is only a number: once its process exits the kernel hands it
/// to the next process that starts. Pairing it with the start time pins it
/// to one particular process, so an action picked by the user (a tag, a
/// pending signal) can be checked right before it happens.
///
/// # Examples
///
/// ```
/// use raptop_core::models::{ProcessIdentity, ProcessSnapshot};
///
/// let proc = ProcessSnapshot { pid: 42, start_time_secs: 1_700_000_000, ..Default::default() };
/// let identity = ProcessIdentity::of(&proc);
/// assert_eq!(identity, ProcessIdentity::new(42, 1_700_000_000));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ProcessIdentity {
    /// Process ID.
    pub pid: u32,
    /// Start time in seconds since the Unix epoch, as in
    /// [`ProcessSnapshot::start_time_secs`].
    pub start_time_secs: u64,
}

impl ProcessIdentity {
    /// Identity from its two parts.
    pub fn new(pid: u32, start_time_secs: u64) -> Self {
        Self {
            pid,
            start_time_secs,
        }
    }

    /// Identity of the process in a snapshot.
    pub fn of(process: &ProcessSnapshot) -> Self {
        Self::new(process.pid, process.start_time_secs)
    }

    /// Identity of whatever process runs as `pid` right now, read from
    /// `/proc`. `None` if there is no such process.
    pub fn current(pid: u32) -> Option<Self> {
        read_start_time_secs(pid).map(|start| Self::new(pid, start))
    }

    /// Whether this process is still running (and its PID not reused).
    pub fn is_running(&self) -> bool {
        read_start_time_secs(self.pid).is_some_and(|start| self.started_at(start))
    }

    /// Whether a process that started at `start_time_secs` is this one.
    fn started_at(&self, start_time_secs: u64) -> bool {
        self.start_time_secs.abs_diff(start_time_secs) <= START_TIME_TOLERANCE_SECS
    }
}

/// Start time of `pid` in seconds since the epoch, computed like sysinfo
/// does (and so comparable with [`ProcessSnapshot::start_time_secs`]):
/// boot time from `/proc/stat` plus field 22 of `/proc/<pid>/stat`.
fn read_start_time_secs(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let ticks = parse_stat_start_ticks(&stat)?;
    let boot_time = std::fs::read_to_string("/proc/stat")
        .ok()?
        .lines()
        .find_map(|line| line.strip_prefix("btime "))?
        .trim()
        .parse::<u64>()
        .ok()?;
    // SAFETY: sysconf() has no memory-safety preconditions.
    let ticks_per_sec = u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) })
        .ok()
        .filter(|&t| t > 0)?;
    Some(boot_time + ticks / ticks_per_sec)
}

/// Field 22 (`starttime`, in clock ticks since boot) of `/proc/<pid>/stat`.
///
/// The command name (field 2) is in parentheses and may itself contain
/// spaces and `)`, so fields are counted from the *last* `)`.
fn parse_stat_start_ticks(stat: &str) -> Option<u64> {
    let after_comm = &stat[stat.rfind(')')? + 1..];
    // Field 3 (state) is the first after the name, so field 22 is the 20th.
    after_comm.split_whitespace().nth(19)?.parse().ok()
}

/// Convert a PID to the `pid_t` `kill(2)` expects, rejecting every value
/// that `kill` would interpret as a process group instead of one process.
fn target_pid(pid: u32) -> Result<libc::pid_t, SignalError> {
    match libc::pid_t::try_from(pid) {
        Ok(raw) if raw > 0 => Ok(raw),
        _ => Err(SignalError::InvalidPid(pid)),
    }
}

/// 🔫 Send a Unix signal to a process via `kill(2)`.
///
/// PIDs outside `1..=i32::MAX` are refused rather than passed on, since
/// `kill` would treat them as process groups.
///
/// # Arguments
///
/// * `pid` — Target process ID.
/// * `signal` — The signal to send.
///
/// # Examples
///
/// ```no_run
/// use raptop_core::models::{ProcessSignal, send_signal};
///
/// let result = send_signal(1234, ProcessSignal::Term);
/// if result.success {
///     println!("Signal sent successfully");
/// }
/// ```
pub fn send_signal(pid: u32, signal: ProcessSignal) -> SignalResult {
    SignalResult::from_outcome(pid, signal, kill(pid, signal))
}

fn kill(pid: u32, signal: ProcessSignal) -> Result<(), SignalError> {
    let raw_pid = target_pid(pid)?;
    // SAFETY: kill(2) has no memory-safety preconditions; it only takes
    // integers. `raw_pid` is positive, so it names exactly one process.
    let ret = unsafe { libc::kill(raw_pid, signal.as_raw()) };
    if ret == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error().into())
    }
}

/// 🔫 Send a signal to exactly the process `target` identifies.
///
/// Unlike [`send_signal`], this refuses when the PID no longer belongs to
/// the process the user picked. Where available (Linux ≥ 5.3) the check and
/// the signal go through a pidfd, so the PID cannot be recycled between
/// checking and signalling either.
///
/// # Examples
///
/// ```no_run
/// use raptop_core::models::{send_signal_to, ProcessIdentity, ProcessSignal};
///
/// if let Some(target) = ProcessIdentity::current(1234) {
///     let result = send_signal_to(target, ProcessSignal::Term);
///     println!("sent: {}", result.success);
/// }
/// ```
pub fn send_signal_to(target: ProcessIdentity, signal: ProcessSignal) -> SignalResult {
    SignalResult::from_outcome(target.pid, signal, kill_identified(target, signal))
}

fn kill_identified(target: ProcessIdentity, signal: ProcessSignal) -> Result<(), SignalError> {
    let raw_pid = target_pid(target.pid)?;
    // Open the pidfd *before* checking: it keeps referring to the process
    // it was opened for, so a check that passes is a check of that process.
    let pidfd = match pidfd_open(raw_pid) {
        Ok(fd) => Some(fd),
        Err(e) if e.raw_os_error() == Some(libc::ESRCH) => {
            return Err(SignalError::Exited(target.pid));
        }
        // Kernels before 5.3 (or seccomp filters) lack pidfds: fall back
        // to check-then-kill, which leaves only a tiny race window.
        Err(e) if e.raw_os_error() == Some(libc::ENOSYS) => None,
        Err(e) => return Err(e.into()),
    };

    match read_start_time_secs(target.pid) {
        None => return Err(SignalError::Exited(target.pid)),
        Some(start) if !target.started_at(start) => return Err(SignalError::PidReused(target.pid)),
        Some(_) => {}
    }

    match pidfd {
        Some(fd) => pidfd_send_signal(&fd, signal),
        None => kill(target.pid, signal),
    }
}

fn pidfd_open(pid: libc::pid_t) -> std::io::Result<OwnedFd> {
    // SAFETY: pidfd_open(2) takes plain integers and returns a new file
    // descriptor or -1; it touches no memory of ours.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let fd = libc::c_int::try_from(fd).map_err(|_| std::io::Error::other("pidfd out of range"))?;
    // SAFETY: `fd` was just returned by the kernel and is owned by nobody else.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn pidfd_send_signal(pidfd: &OwnedFd, signal: ProcessSignal) -> Result<(), SignalError> {
    // SAFETY: the pidfd is valid for the duration of the call; a null
    // siginfo pointer is documented as "behave like kill(2)", and flags
    // must be 0.
    let ret = unsafe {
        libc::syscall(
            libc::SYS_pidfd_send_signal,
            pidfd.as_raw_fd(),
            signal.as_raw(),
            std::ptr::null::<libc::siginfo_t>(),
            0,
        )
    };
    if ret == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error().into())
    }
}

impl SignalResult {
    fn from_outcome(pid: u32, signal: ProcessSignal, outcome: Result<(), SignalError>) -> Self {
        Self {
            pid,
            signal,
            success: outcome.is_ok(),
            error: outcome.err().map(|e| e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_signal_raw_values() {
        assert_eq!(ProcessSignal::Term.as_raw(), 15);
        assert_eq!(ProcessSignal::Kill.as_raw(), 9);
        assert_eq!(ProcessSignal::Stop.as_raw(), 19);
        assert_eq!(ProcessSignal::Cont.as_raw(), 18);
        assert_eq!(ProcessSignal::Hup.as_raw(), 1);
        assert_eq!(ProcessSignal::Int.as_raw(), 2);
        assert_eq!(ProcessSignal::Usr1.as_raw(), 10);
        assert_eq!(ProcessSignal::Usr2.as_raw(), 12);
    }

    #[test]
    fn test_signal_display() {
        assert_eq!(ProcessSignal::Term.to_string(), "SIGTERM");
        assert_eq!(ProcessSignal::Kill.to_string(), "SIGKILL");
        assert_eq!(ProcessSignal::Stop.to_string(), "SIGSTOP");
        assert_eq!(ProcessSignal::Cont.to_string(), "SIGCONT");
    }

    #[test]
    fn test_signal_description() {
        assert!(!ProcessSignal::Term.description().is_empty());
        assert!(ProcessSignal::Kill.description().contains("CANNOT"));
    }

    #[test]
    fn test_all_signals_count() {
        assert_eq!(ProcessSignal::ALL.len(), 8);
    }

    #[test]
    fn test_send_signal_to_nonexistent_pid() {
        // PID 99999999 almost certainly doesn't exist
        let result = send_signal(99_999_999, ProcessSignal::Term);
        assert!(!result.success);
        assert!(result.error.is_some());
    }

    #[test]
    fn test_signal_raw_values_match_libc() {
        assert_eq!(ProcessSignal::Term.as_raw(), libc::SIGTERM);
        assert_eq!(ProcessSignal::Kill.as_raw(), libc::SIGKILL);
        assert_eq!(ProcessSignal::Stop.as_raw(), libc::SIGSTOP);
        assert_eq!(ProcessSignal::Cont.as_raw(), libc::SIGCONT);
        assert_eq!(ProcessSignal::Hup.as_raw(), libc::SIGHUP);
        assert_eq!(ProcessSignal::Int.as_raw(), libc::SIGINT);
        assert_eq!(ProcessSignal::Usr1.as_raw(), libc::SIGUSR1);
        assert_eq!(ProcessSignal::Usr2.as_raw(), libc::SIGUSR2);
    }

    #[test]
    fn test_target_pid_rejects_pids_kill_would_treat_as_groups() {
        // 0 = own process group, > i32::MAX wraps negative (a group),
        // u32::MAX wraps to -1 = every process we may signal.
        for pid in [0, i32::MAX as u32 + 1, u32::MAX] {
            assert!(target_pid(pid).is_err(), "pid {pid} must be rejected");
        }
    }

    #[test]
    fn test_target_pid_accepts_ordinary_pids() {
        assert_eq!(target_pid(1).ok(), Some(1));
        assert_eq!(target_pid(i32::MAX as u32).ok(), Some(i32::MAX));
    }

    #[test]
    fn test_send_signal_to_pid_zero_is_refused() {
        // SIGCONT keeps this harmless even if the guard were missing: pid 0
        // would address our own process group.
        let result = send_signal(0, ProcessSignal::Cont);
        assert!(!result.success);
        assert!(result.error.is_some_and(|e| e.contains("invalid PID")));
    }

    /// A child that waits on its stdin until killed.
    fn spawn_child() -> std::process::Child {
        std::process::Command::new("sh")
            .args(["-c", "read -r line"])
            .stdin(std::process::Stdio::piped())
            .spawn()
            .expect("spawn sh")
    }

    #[test]
    fn test_parse_stat_start_ticks_survives_parens_in_comm() {
        let stat = "1234 (evil) 1 2 3) S 1 1234 1234 0 -1 4194560 100 0 0 0 1 2 0 0 20 0 1 0 98765 1000 200";
        assert_eq!(parse_stat_start_ticks(stat), Some(98765));
    }

    #[test]
    fn test_parse_stat_start_ticks_rejects_garbage() {
        assert_eq!(parse_stat_start_ticks("1234 (x) S 1"), None);
        assert_eq!(parse_stat_start_ticks(""), None);
    }

    #[test]
    fn test_identity_of_a_running_process_is_current() {
        let mut child = spawn_child();
        let identity = ProcessIdentity::current(child.id()).expect("child is running");
        assert_eq!(identity.pid, child.id());
        assert!(identity.is_running());
        child.kill().expect("kill child");
        child.wait().expect("reap child");
        assert!(!identity.is_running(), "an exited process is not running");
    }

    #[test]
    fn test_send_signal_to_signals_the_identified_process() {
        let mut child = spawn_child();
        let identity = ProcessIdentity::current(child.id()).expect("child is running");
        let result = send_signal_to(identity, ProcessSignal::Kill);
        assert!(result.success, "{:?}", result.error);
        let status = child.wait().expect("reap child");
        assert!(!status.success(), "child was killed");
    }

    #[test]
    fn test_send_signal_to_refuses_a_reused_pid() {
        let mut child = spawn_child();
        let current = ProcessIdentity::current(child.id()).expect("child is running");
        // Same PID, but started long before: the PID has been recycled.
        let stale = ProcessIdentity::new(current.pid, current.start_time_secs - 1000);
        let result = send_signal_to(stale, ProcessSignal::Kill);
        assert!(!result.success);
        assert!(
            result
                .error
                .is_some_and(|e| e.contains("different process"))
        );
        assert!(
            child.try_wait().expect("try_wait").is_none(),
            "the new owner of the PID must not be signalled"
        );
        child.kill().expect("kill child");
        child.wait().expect("reap child");
    }

    #[test]
    fn test_send_signal_to_an_exited_process_fails() {
        let mut child = spawn_child();
        let identity = ProcessIdentity::current(child.id()).expect("child is running");
        child.kill().expect("kill child");
        child.wait().expect("reap child");
        let result = send_signal_to(identity, ProcessSignal::Term);
        assert!(!result.success);
    }

    #[test]
    fn test_signal_result_serialization() {
        let result = SignalResult {
            pid: 1234,
            signal: ProcessSignal::Term,
            success: true,
            error: None,
        };
        let json = serde_json::to_string(&result).expect("should serialize");
        assert!(json.contains("1234"));
        assert!(json.contains("Term"));
    }
}
