//! # ⏱️ Pressure Stall Information (PSI) Models
//!
//! Data structures for Linux PSI metrics from `/proc/pressure/{cpu,memory,io}`.
//!
//! PSI quantifies the amount of time tasks are stalled due to resource
//! contention. Each resource has two stall levels:
//!
//! - **some**: at least one task is stalled on the resource
//! - **full**: all non-idle tasks are stalled simultaneously
//!
//! CPU only has `some` (there's no "full" CPU stall by definition — the
//! kernel always has *something* to run, even if it's the idle task).

use serde::{Deserialize, Serialize};

/// ⏱️ A single PSI stall line (some or full).
///
/// Contains exponentially weighted moving averages over 10s, 60s, and 300s
/// windows, plus total accumulated stall time in microseconds.
///
/// # Examples
///
/// ```
/// use raptop_core::models::PsiLine;
///
/// let line = PsiLine::default();
/// assert_eq!(line.avg10, 0.0);
/// assert_eq!(line.total_us, 0);
/// ```
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq)]
pub struct PsiLine {
    /// Average percentage of time stalled over the last 10 seconds.
    pub avg10: f32,
    /// Average percentage of time stalled over the last 60 seconds.
    pub avg60: f32,
    /// Average percentage of time stalled over the last 300 seconds.
    pub avg300: f32,
    /// Total accumulated stall time in microseconds.
    pub total_us: u64,
}

/// ⏱️ PSI metrics for a single resource (cpu, memory, or io).
///
/// # Examples
///
/// ```
/// use raptop_core::models::PsiResource;
///
/// let res = PsiResource::default();
/// assert_eq!(res.some.avg10, 0.0);
/// assert!(res.full.is_none()); // CPU has no "full" line
/// ```
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct PsiResource {
    /// "some" — at least one task stalled on this resource.
    pub some: PsiLine,
    /// "full" — all non-idle tasks stalled simultaneously.
    /// `None` for CPU (which has no "full" line).
    pub full: Option<PsiLine>,
}

/// ⏱️ Complete PSI snapshot across all three resource types.
///
/// # Examples
///
/// ```
/// use raptop_core::models::PsiSnapshot;
///
/// let psi = PsiSnapshot::default();
/// assert_eq!(psi.cpu.some.avg10, 0.0);
/// assert!(psi.cpu.full.is_none());
/// assert!(psi.memory.full.is_some());
/// ```
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct PsiSnapshot {
    /// CPU pressure — only `some` (no `full`).
    pub cpu: PsiResource,
    /// Memory pressure — both `some` and `full`.
    pub memory: PsiResource,
    /// I/O pressure — both `some` and `full`.
    pub io: PsiResource,
}

impl Default for PsiSnapshot {
    fn default() -> Self {
        Self {
            cpu: PsiResource::default(),
            memory: PsiResource {
                some: PsiLine::default(),
                full: Some(PsiLine::default()),
            },
            io: PsiResource {
                some: PsiLine::default(),
                full: Some(PsiLine::default()),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_psi_line_default() {
        let line = PsiLine::default();
        assert_eq!(line.avg10, 0.0);
        assert_eq!(line.avg60, 0.0);
        assert_eq!(line.avg300, 0.0);
        assert_eq!(line.total_us, 0);
    }

    #[test]
    fn test_psi_resource_default() {
        let res = PsiResource::default();
        assert_eq!(res.some.avg10, 0.0);
        assert!(res.full.is_none());
    }

    #[test]
    fn test_psi_snapshot_default() {
        let psi = PsiSnapshot::default();
        assert!(psi.cpu.full.is_none());
        assert!(psi.memory.full.is_some());
        assert!(psi.io.full.is_some());
    }

    #[test]
    fn test_psi_line_equality() {
        let a = PsiLine {
            avg10: 1.5,
            avg60: 2.0,
            avg300: 0.5,
            total_us: 1000,
        };
        let b = PsiLine {
            avg10: 1.5,
            avg60: 2.0,
            avg300: 0.5,
            total_us: 1000,
        };
        assert_eq!(a, b);
    }

    #[test]
    fn test_psi_snapshot_serialization() {
        let psi = PsiSnapshot::default();
        let json = serde_json::to_string(&psi).expect("should serialize");
        assert!(json.contains("cpu"));
        assert!(json.contains("memory"));
        assert!(json.contains("io"));
        let deserialized: PsiSnapshot = serde_json::from_str(&json).expect("should deserialize");
        assert_eq!(deserialized.cpu.some.avg10, 0.0);
    }
}
