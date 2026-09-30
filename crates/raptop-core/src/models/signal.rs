//! # 🔫 Process Signal Models
//!
//! Types for sending Unix signals to processes from the TUI.
//! Wraps the `kill(2)` syscall with safe, typed signal variants.

use serde::{Deserialize, Serialize};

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
    /// The kernel refused (no such process, permission denied, …).
    #[error(transparent)]
    Os(#[from] std::io::Error),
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
