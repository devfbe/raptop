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

    /// Convert to the raw signal number (Linux).
    pub fn as_raw(self) -> i32 {
        match self {
            Self::Term => 15,
            Self::Kill => 9,
            Self::Stop => 19,
            Self::Cont => 18,
            Self::Hup => 1,
            Self::Int => 2,
            Self::Usr1 => 10,
            Self::Usr2 => 12,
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

/// 🔫 Send a Unix signal to a process via `kill(2)`.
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
    // Safety: kill(2) with a valid PID and signal number is safe.
    // We're using libc::kill directly for minimal overhead.
    let ret = unsafe { libc::kill(pid as i32, signal.as_raw()) };

    if ret == 0 {
        SignalResult {
            pid,
            signal,
            success: true,
            error: None,
        }
    } else {
        let errno = std::io::Error::last_os_error();
        SignalResult {
            pid,
            signal,
            success: false,
            error: Some(errno.to_string()),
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
