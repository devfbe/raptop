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

/// 🔄 Process execution state, as in the `State:` of `/proc/<pid>/status`.
///
/// More states may be added; match with a wildcard arm.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum ProcessState {
    /// Running or runnable (`R`).
    Running,
    /// Sleeping, interruptible (`S`).
    #[default]
    Sleeping,
    /// Uninterruptible sleep, usually waiting for disk I/O (`D`).
    DiskSleep,
    /// Stopped by a job-control signal (`T`).
    Stopped,
    /// Stopped by a debugger, ptrace (`t`).
    TracingStop,
    /// Zombie — terminated but not reaped (`Z`).
    Zombie,
    /// Idle kernel thread (`I`).
    Idle,
    /// Dead (`X`).
    Dead,
    /// Unknown state not covered above (`?`).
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

impl ProcessState {
    /// The one-letter code `ps` and `/proc/<pid>/stat` use (`?` if unknown).
    ///
    /// # Examples
    ///
    /// ```
    /// use raptop_core::models::ProcessState;
    ///
    /// assert_eq!(ProcessState::Running.letter(), 'R');
    /// ```
    pub fn letter(self) -> char {
        match self {
            Self::Running => 'R',
            Self::Sleeping => 'S',
            Self::DiskSleep => 'D',
            Self::Stopped => 'T',
            Self::TracingStop => 't',
            Self::Zombie => 'Z',
            Self::Idle => 'I',
            Self::Dead => 'X',
            Self::Unknown => '?',
        }
    }
}

impl std::fmt::Display for ProcessState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.letter())
    }
}

/// 🔀 Criteria for sorting the process list.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum ProcessSortField {
    /// Process ID.
    Pid,
    /// Process name.
    Name,
    /// CPU usage in percent.
    #[default]
    CpuPercent,
    /// Resident memory in bytes.
    MemoryBytes,
    /// Virtual memory size.
    VirtualMemory,
    /// Resident memory in percent of RAM.
    MemPercent,
    /// Owning user name.
    User,
    /// Process state letter.
    State,
    /// Number of threads.
    ThreadCount,
    /// Accumulated CPU time.
    CpuTime,
    /// Bytes read from disk since the last refresh.
    DiskRead,
    /// Bytes written to disk since the last refresh.
    DiskWrite,
    /// Swapped-out memory.
    Swap,
    /// Full command line.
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

    /// The name this field goes by in the config file (`"cpu"`, `"mem"`, …).
    ///
    /// # Examples
    ///
    /// ```
    /// use raptop_core::models::ProcessSortField;
    ///
    /// assert_eq!(ProcessSortField::CpuPercent.config_key(), "cpu");
    /// ```
    pub fn config_key(self) -> &'static str {
        match self {
            Self::Pid => "pid",
            Self::Name => "name",
            Self::CpuPercent => "cpu",
            Self::MemoryBytes => "mem",
            Self::VirtualMemory => "virt",
            Self::MemPercent => "mem%",
            Self::User => "user",
            Self::State => "state",
            Self::ThreadCount => "threads",
            Self::CpuTime => "time",
            Self::DiskRead => "read",
            Self::DiskWrite => "write",
            Self::Swap => "swap",
            Self::Command => "command",
        }
    }

    /// Parse a config-file name, case-insensitively.
    ///
    /// Accepts [`config_key`](Self::config_key) names, the column labels
    /// shown in the table (`"CPU%"`, `"MEM"`) and a few long forms
    /// (`"memory"`, `"cpu_time"`).
    ///
    /// # Examples
    ///
    /// ```
    /// use raptop_core::models::ProcessSortField;
    ///
    /// assert_eq!(ProcessSortField::from_config_key("CPU%"), Some(ProcessSortField::CpuPercent));
    /// assert_eq!(ProcessSortField::from_config_key("bogus"), None);
    /// ```
    pub fn from_config_key(key: &str) -> Option<Self> {
        match key.to_lowercase().as_str() {
            "pid" => Some(Self::Pid),
            "name" => Some(Self::Name),
            "cpu" | "cpu%" => Some(Self::CpuPercent),
            "mem" | "memory" | "memory_bytes" => Some(Self::MemoryBytes),
            "virt" | "virtual" | "virtual_memory" => Some(Self::VirtualMemory),
            "mem%" => Some(Self::MemPercent),
            "user" => Some(Self::User),
            "state" => Some(Self::State),
            "threads" | "thread_count" => Some(Self::ThreadCount),
            "time" | "cpu_time" => Some(Self::CpuTime),
            "read" | "disk_read" => Some(Self::DiskRead),
            "write" | "disk_write" => Some(Self::DiskWrite),
            "swap" => Some(Self::Swap),
            "command" | "cmd" => Some(Self::Command),
            _ => None,
        }
    }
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
    /// Largest first.
    #[default]
    Descending,
    /// Smallest first.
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
///
/// Floating-point fields compare with `total_cmp`, so a NaN reading cannot
/// break the total order `sort_by` relies on (it sorts above every number).
/// Text fields compare without allocating per comparison.
pub fn sort_processes(
    procs: &mut [ProcessSnapshot],
    field: ProcessSortField,
    direction: SortDirection,
) {
    procs.sort_by(|a, b| {
        let ordering = match field {
            ProcessSortField::Pid => a.pid.cmp(&b.pid),
            ProcessSortField::Name => cmp_ignore_case(&a.name, &b.name),
            ProcessSortField::CpuPercent => a.cpu_percent.total_cmp(&b.cpu_percent),
            ProcessSortField::MemoryBytes => a.memory_bytes.cmp(&b.memory_bytes),
            ProcessSortField::VirtualMemory => a.virtual_memory_bytes.cmp(&b.virtual_memory_bytes),
            ProcessSortField::MemPercent => a.mem_percent.total_cmp(&b.mem_percent),
            ProcessSortField::User => a.user.cmp(&b.user),
            ProcessSortField::State => a.state.letter().cmp(&b.state.letter()),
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

/// Compare two strings as if both were lowercased, without allocating.
fn cmp_ignore_case(a: &str, b: &str) -> std::cmp::Ordering {
    a.chars()
        .flat_map(char::to_lowercase)
        .cmp(b.chars().flat_map(char::to_lowercase))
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

    fn with_cpu(pid: u32, cpu: f32) -> ProcessSnapshot {
        ProcessSnapshot {
            pid,
            cpu_percent: cpu,
            mem_percent: cpu,
            ..Default::default()
        }
    }

    #[test]
    fn test_sort_processes_with_nan_readings_is_a_total_order() {
        // A NaN reading must neither panic the sort nor scramble the rest.
        for field in [ProcessSortField::CpuPercent, ProcessSortField::MemPercent] {
            let mut procs: Vec<ProcessSnapshot> = (0..200u32)
                .map(|pid| {
                    with_cpu(
                        pid,
                        if pid % 7 == 0 {
                            f32::NAN
                        } else {
                            (pid * 37 % 101) as f32
                        },
                    )
                })
                .collect();
            sort_processes(&mut procs, field, SortDirection::Descending);
            let readings: Vec<f32> = procs
                .iter()
                .map(|p| p.cpu_percent)
                .filter(|c| !c.is_nan())
                .collect();
            assert!(
                readings.windows(2).all(|w| w[0] >= w[1]),
                "{field:?}: {readings:?}"
            );
        }
    }

    #[test]
    fn test_sort_processes_by_name_ignores_case() {
        let named = |name: &str| ProcessSnapshot {
            name: name.into(),
            ..Default::default()
        };
        let mut procs = vec![named("zsh"), named("Xorg"), named("bash"), named("Äpfel")];
        sort_processes(&mut procs, ProcessSortField::Name, SortDirection::Ascending);
        let names: Vec<&str> = procs.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["bash", "Xorg", "zsh", "Äpfel"]);
    }

    #[test]
    fn test_sort_processes_by_state_follows_the_shown_letter() {
        let in_state = |state| ProcessSnapshot {
            state,
            ..Default::default()
        };
        let mut procs = vec![
            in_state(ProcessState::Zombie),
            in_state(ProcessState::Running),
            in_state(ProcessState::Idle),
            in_state(ProcessState::Sleeping),
        ];
        sort_processes(
            &mut procs,
            ProcessSortField::State,
            SortDirection::Ascending,
        );
        let letters: String = procs.iter().map(|p| p.state.to_string()).collect();
        assert_eq!(letters, "IRSZ");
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
    fn test_process_sort_field_from_config_key_known_values() {
        let parse = ProcessSortField::from_config_key;
        assert_eq!(parse("cpu"), Some(ProcessSortField::CpuPercent));
        assert_eq!(parse("CPU%"), Some(ProcessSortField::CpuPercent));
        assert_eq!(parse("pid"), Some(ProcessSortField::Pid));
        assert_eq!(parse("PID"), Some(ProcessSortField::Pid));
        assert_eq!(parse("mem"), Some(ProcessSortField::MemoryBytes));
        assert_eq!(parse("MEM"), Some(ProcessSortField::MemoryBytes));
        assert_eq!(parse("mem%"), Some(ProcessSortField::MemPercent));
        assert_eq!(parse("name"), Some(ProcessSortField::Name));
        assert_eq!(parse("swap"), Some(ProcessSortField::Swap));
        assert_eq!(parse("threads"), Some(ProcessSortField::ThreadCount));
        assert_eq!(parse("command"), Some(ProcessSortField::Command));
        assert_eq!(parse("cmd"), Some(ProcessSortField::Command));
    }

    #[test]
    fn test_process_sort_field_from_config_key_unknown_returns_none() {
        assert_eq!(ProcessSortField::from_config_key(""), None);
        assert_eq!(ProcessSortField::from_config_key("invalid"), None);
    }

    #[test]
    fn test_process_sort_field_config_key_roundtrips() {
        for &field in ProcessSortField::ALL {
            assert_eq!(
                ProcessSortField::from_config_key(field.config_key()),
                Some(field)
            );
        }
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
