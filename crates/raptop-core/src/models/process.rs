//! # 📋 Process Models
//!
//! Data structures for per-process metrics — the core of any process monitor.

use serde::{Deserialize, Serialize};

/// 📋 Snapshot of a single process.
///
/// Combines identification, resource usage, and I/O metrics.
/// Designed to support all the columns from htop + sorting/filtering from btop.
///
/// # Examples
///
/// ```
/// use raptop_core::models::ProcessSnapshot;
///
/// let proc = ProcessSnapshot::default();
/// assert_eq!(proc.pid, 0);
/// assert!(proc.name.is_empty());
/// ```
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProcessSnapshot {
    /// Process ID.
    pub pid: u32,
    /// Parent process ID.
    pub ppid: Option<u32>,
    /// Thread group ID — the PID of the process this task belongs to.
    ///
    /// Equal to [`Self::pid`] for a real process. A thread reports its parent
    /// process's PID here, which is how [`Self::is_thread`] tells the two
    /// apart. `0` when `/proc/<pid>/status` could not be read.
    pub tgid: u32,
    /// Process name (short, from comm).
    pub name: String,
    /// Full command line (program + arguments).
    pub command: String,
    /// Executable path.
    pub exe: String,
    /// Username of the process owner.
    pub user: String,

    // — Resource usage —
    /// CPU usage percentage (0.0 — 100.0 per core, can exceed 100% on multi-core).
    pub cpu_percent: f32,
    /// Resident memory in bytes.
    pub memory_bytes: u64,
    /// Memory usage as a percentage of total system RAM (0.0 — 100.0).
    pub mem_percent: f32,
    /// Virtual memory in bytes.
    pub virtual_memory_bytes: u64,
    /// Swap usage in bytes (from `/proc/<PID>/status` VmSwap).
    pub swap_bytes: u64,

    // — Process state —
    /// Current process state.
    pub state: ProcessState,
    /// Number of threads.
    pub thread_count: u32,

    // — Time —
    /// Process start time (Unix timestamp).
    pub start_time_secs: u64,
    /// Total CPU time consumed in seconds.
    pub cpu_time_secs: u64,

    // — I/O —
    /// Disk read bytes since last refresh.
    pub disk_read_bytes: u64,
    /// Disk written bytes since last refresh.
    pub disk_written_bytes: u64,

    // — Classification —
    /// Whether this is a kernel thread (ppid == 2 or kthreadd itself).
    pub is_kernel_thread: bool,
}

/// 🔄 Process execution state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProcessState {
    /// Running or runnable.
    Running,
    /// Sleeping (interruptible).
    #[default]
    Sleeping,
    /// Stopped (e.g., by a signal).
    Stopped,
    /// Zombie — terminated but not reaped.
    Zombie,
    /// Uninterruptible sleep (usually I/O).
    Idle,
    /// Dead / unknown state.
    Dead,
    /// Unknown state not covered above.
    Unknown,
}

impl ProcessSnapshot {
    /// Whether this entry is a thread of another process rather than a process.
    ///
    /// The kernel exposes every thread under `/proc` exactly like a process, so
    /// a busy JVM shows up as two hundred near-identical rows carrying the same
    /// memory figure. Callers that want one row per program filter these out.
    ///
    /// # Examples
    ///
    /// ```
    /// use raptop_core::models::ProcessSnapshot;
    ///
    /// let main = ProcessSnapshot { pid: 1234, tgid: 1234, ..Default::default() };
    /// let worker = ProcessSnapshot { pid: 1240, tgid: 1234, ..Default::default() };
    /// assert!(!main.is_thread());
    /// assert!(worker.is_thread());
    /// ```
    pub fn is_thread(&self) -> bool {
        self.tgid != 0 && self.tgid != self.pid
    }
}

impl std::fmt::Display for ProcessState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Running => write!(f, "R"),
            Self::Sleeping => write!(f, "S"),
            Self::Stopped => write!(f, "T"),
            Self::Zombie => write!(f, "Z"),
            Self::Idle => write!(f, "I"),
            Self::Dead => write!(f, "X"),
            Self::Unknown => write!(f, "?"),
        }
    }
}

/// 🔀 Criteria for sorting the process list.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProcessSortField {
    Pid,
    Name,
    #[default]
    CpuPercent,
    MemoryBytes,
    VirtualMemory,
    MemPercent,
    User,
    State,
    ThreadCount,
    CpuTime,
    DiskRead,
    DiskWrite,
    Swap,
    Command,
}

impl ProcessSortField {
    /// All available sort fields for UI enumeration.
    pub const ALL: &'static [Self] = &[
        Self::Pid,
        Self::Name,
        Self::CpuPercent,
        Self::MemoryBytes,
        Self::VirtualMemory,
        Self::MemPercent,
        Self::User,
        Self::State,
        Self::ThreadCount,
        Self::CpuTime,
        Self::DiskRead,
        Self::DiskWrite,
        Self::Swap,
        Self::Command,
    ];
}

impl std::fmt::Display for ProcessSortField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Pid => write!(f, "PID"),
            Self::Name => write!(f, "Name"),
            Self::CpuPercent => write!(f, "CPU%"),
            Self::MemoryBytes => write!(f, "MEM"),
            Self::VirtualMemory => write!(f, "VIRT"),
            Self::MemPercent => write!(f, "MEM%"),
            Self::User => write!(f, "User"),
            Self::State => write!(f, "State"),
            Self::ThreadCount => write!(f, "Threads"),
            Self::CpuTime => write!(f, "Time"),
            Self::DiskRead => write!(f, "Read"),
            Self::DiskWrite => write!(f, "Write"),
            Self::Swap => write!(f, "Swap"),
            Self::Command => write!(f, "Command"),
        }
    }
}

/// 🔃 Sort direction.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SortDirection {
    #[default]
    Descending,
    Ascending,
}

impl SortDirection {
    /// Toggle between ascending and descending.
    pub fn toggle(&self) -> Self {
        match self {
            Self::Ascending => Self::Descending,
            Self::Descending => Self::Ascending,
        }
    }
}

/// Sort a process list in-place by the given field and direction.
pub fn sort_processes(
    procs: &mut [ProcessSnapshot],
    field: ProcessSortField,
    direction: SortDirection,
) {
    procs.sort_by(|a, b| {
        let ordering = match field {
            ProcessSortField::Pid => a.pid.cmp(&b.pid),
            ProcessSortField::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            ProcessSortField::CpuPercent => a
                .cpu_percent
                .partial_cmp(&b.cpu_percent)
                .unwrap_or(std::cmp::Ordering::Equal),
            ProcessSortField::MemoryBytes => a.memory_bytes.cmp(&b.memory_bytes),
            ProcessSortField::VirtualMemory => {
                a.virtual_memory_bytes.cmp(&b.virtual_memory_bytes)
            }
            ProcessSortField::MemPercent => a
                .mem_percent
                .partial_cmp(&b.mem_percent)
                .unwrap_or(std::cmp::Ordering::Equal),
            ProcessSortField::User => a.user.cmp(&b.user),
            ProcessSortField::State => a.state.to_string().cmp(&b.state.to_string()),
            ProcessSortField::ThreadCount => a.thread_count.cmp(&b.thread_count),
            ProcessSortField::CpuTime => a.cpu_time_secs.cmp(&b.cpu_time_secs),
            ProcessSortField::DiskRead => a.disk_read_bytes.cmp(&b.disk_read_bytes),
            ProcessSortField::DiskWrite => a.disk_written_bytes.cmp(&b.disk_written_bytes),
            ProcessSortField::Swap => a.swap_bytes.cmp(&b.swap_bytes),
            ProcessSortField::Command => a.command.cmp(&b.command),
        };
        match direction {
            SortDirection::Ascending => ordering,
            SortDirection::Descending => ordering.reverse(),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_process_state_display() {
        assert_eq!(ProcessState::Running.to_string(), "R");
        assert_eq!(ProcessState::Sleeping.to_string(), "S");
        assert_eq!(ProcessState::Zombie.to_string(), "Z");
        assert_eq!(ProcessState::Unknown.to_string(), "?");
    }

    #[test]
    fn test_sort_direction_toggle() {
        assert_eq!(SortDirection::Ascending.toggle(), SortDirection::Descending);
        assert_eq!(SortDirection::Descending.toggle(), SortDirection::Ascending);
    }

    #[test]
    fn test_sort_processes_by_cpu() {
        let mut procs = vec![
            ProcessSnapshot {
                pid: 1,
                name: "low".into(),
                cpu_percent: 10.0,
                ..Default::default()
            },
            ProcessSnapshot {
                pid: 2,
                name: "high".into(),
                cpu_percent: 90.0,
                ..Default::default()
            },
            ProcessSnapshot {
                pid: 3,
                name: "mid".into(),
                cpu_percent: 50.0,
                ..Default::default()
            },
        ];

        sort_processes(
            &mut procs,
            ProcessSortField::CpuPercent,
            SortDirection::Descending,
        );
        assert_eq!(procs[0].pid, 2); // highest CPU first
        assert_eq!(procs[1].pid, 3);
        assert_eq!(procs[2].pid, 1);
    }

    #[test]
    fn test_sort_processes_by_name_ascending() {
        let mut procs = vec![
            ProcessSnapshot {
                name: "Zsh".into(),
                ..Default::default()
            },
            ProcessSnapshot {
                name: "bash".into(),
                ..Default::default()
            },
            ProcessSnapshot {
                name: "Awk".into(),
                ..Default::default()
            },
        ];

        sort_processes(&mut procs, ProcessSortField::Name, SortDirection::Ascending);
        assert_eq!(procs[0].name, "Awk");
        assert_eq!(procs[1].name, "bash");
        assert_eq!(procs[2].name, "Zsh");
    }

    #[test]
    fn test_sort_processes_by_memory() {
        let mut procs = vec![
            ProcessSnapshot {
                pid: 1,
                memory_bytes: 100,
                ..Default::default()
            },
            ProcessSnapshot {
                pid: 2,
                memory_bytes: 999,
                ..Default::default()
            },
        ];
        sort_processes(
            &mut procs,
            ProcessSortField::MemoryBytes,
            SortDirection::Descending,
        );
        assert_eq!(procs[0].pid, 2);
    }

    #[test]
    fn test_process_sort_field_all() {
        assert_eq!(ProcessSortField::ALL.len(), 14);
    }

    #[test]
    fn test_process_sort_field_display() {
        assert_eq!(ProcessSortField::CpuPercent.to_string(), "CPU%");
        assert_eq!(ProcessSortField::MemoryBytes.to_string(), "MEM");
        assert_eq!(ProcessSortField::Pid.to_string(), "PID");
    }
}
