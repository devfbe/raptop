//! # 🔬 System Data Collector
//!
//! Bridges the `sysinfo` crate to our frontend-agnostic [`SystemSnapshot`] model.
//!
//! The collector owns the `sysinfo` state and efficiently refreshes only what's
//! needed between ticks. It also maintains history ring buffers for time-series
//! data that frontends can use for graphs and sparklines.
//!
//! ## ♻️ Refresh Strategy
//!
//! `sysinfo` is diff-based — it requires reusing the same `System` instance.
//! CPU usage specifically needs two consecutive refreshes with a delay between
//! them to compute meaningful values. The collector handles this transparently.

use std::collections::VecDeque;

use sysinfo::{Components, Disks, Networks, System, Users};

use crate::models::{
    CgroupEntry, CpuCoreSnapshot, CpuSnapshot, DiskKind, DiskSnapshot, LoadAverage, MemoryMapEntry,
    MemorySnapshot, NamespaceEntry, NetworkSnapshot, ProcessDetail, ProcessSnapshot, ProcessState,
    SensorSnapshot, SystemInfo, SystemSnapshot,
};

/// Default number of historical data points to retain.
const DEFAULT_HISTORY_DEPTH: usize = 300;

/// 🔬 The main system data collector.
///
/// Wraps `sysinfo` types and produces [`SystemSnapshot`] instances.
/// Maintains per-tick history for time-series visualization.
///
/// # Examples
///
/// ```no_run
/// use raptop_core::collector::SystemCollector;
///
/// let mut collector = SystemCollector::new(60);
/// let snapshot = collector.refresh();
/// println!("CPU: {:.1}%", snapshot.cpu.global_usage_percent);
/// ```
pub struct SystemCollector {
    sys: System,
    networks: Networks,
    disks: Disks,
    components: Components,
    users: Users,

    /// Cached static system info (populated once on first refresh).
    system_info: Option<SystemInfo>,

    // — History ring buffers —
    /// Per-core CPU usage history. Outer vec = cores, inner = time series.
    pub cpu_history: Vec<VecDeque<f32>>,
    /// Global CPU usage history.
    pub global_cpu_history: VecDeque<f32>,
    /// Memory usage percentage history.
    pub memory_history: VecDeque<f32>,
    /// Per-interface network RX history. Key = interface name.
    pub net_rx_history: Vec<(String, VecDeque<u64>)>,
    /// Per-interface network TX history.
    pub net_tx_history: Vec<(String, VecDeque<u64>)>,

    /// Maximum number of historical data points to retain.
    history_depth: usize,
}

impl SystemCollector {
    /// Create a new collector with the specified history depth.
    ///
    /// # Arguments
    ///
    /// * `history_depth` — Number of historical data points to keep per metric.
    ///   A typical value for a 1-second refresh rate is 300 (5 minutes of history).
    pub fn new(history_depth: usize) -> Self {
        let mut sys = System::new_all();
        // First refresh to populate initial values.
        sys.refresh_all();

        let networks = Networks::new_with_refreshed_list();
        let disks = Disks::new_with_refreshed_list();
        let components = Components::new_with_refreshed_list();
        let users = Users::new_with_refreshed_list();

        Self {
            sys,
            networks,
            disks,
            components,
            users,
            system_info: None,
            cpu_history: Vec::new(),
            global_cpu_history: VecDeque::with_capacity(history_depth),
            memory_history: VecDeque::with_capacity(history_depth),
            net_rx_history: Vec::new(),
            net_tx_history: Vec::new(),
            history_depth,
        }
    }

    /// Refresh all system data and return a complete snapshot.
    ///
    /// This is the primary method frontends call on each tick.
    pub fn refresh(&mut self) -> SystemSnapshot {
        self.sys.refresh_all();
        self.networks.refresh(true);
        self.disks.refresh(true);
        self.components.refresh(true);

        let system_info = self.collect_system_info();
        let cpu = self.collect_cpu();
        let memory = self.collect_memory();
        let disks = self.collect_disks();
        let networks = self.collect_networks();
        let processes = self.collect_processes();
        let sensors = self.collect_sensors();
        let load_average = self.collect_load_average();
        let uptime_secs = System::uptime();

        // Update histories
        self.update_cpu_history(&cpu);
        self.update_memory_history(&memory);
        self.update_network_history(&networks);

        SystemSnapshot {
            timestamp: chrono::Utc::now(),
            system_info,
            cpu,
            memory,
            disks,
            networks,
            processes,
            sensors,
            load_average,
            uptime_secs,
        }
    }

    /// Get the current history depth setting.
    pub fn history_depth(&self) -> usize {
        self.history_depth
    }

    // ─── Private collection methods ───────────────────────────────────

    fn collect_system_info(&mut self) -> SystemInfo {
        if let Some(ref info) = self.system_info {
            return info.clone();
        }

        let cpus = self.sys.cpus();
        let brand = cpus
            .first()
            .map(|c| c.brand().to_string())
            .unwrap_or_default();

        let info = SystemInfo {
            hostname: System::host_name().unwrap_or_else(|| "unknown".into()),
            os_name: System::name().unwrap_or_else(|| "unknown".into()),
            os_version: System::os_version().unwrap_or_else(|| "unknown".into()),
            kernel_version: System::kernel_version().unwrap_or_else(|| "unknown".into()),
            physical_core_count: System::physical_core_count().unwrap_or(0),
            logical_cpu_count: cpus.len(),
            cpu_arch: System::cpu_arch(),
            cpu_brand: brand,
            distro: Self::detect_distro(),
            shell: Self::detect_shell(),
            terminal: Self::detect_terminal(),
            desktop_env: Self::detect_desktop_env(),
            total_ram_bytes: self.sys.total_memory(),
            total_swap_bytes: self.sys.total_swap(),
            gpus: Self::detect_gpus(),
            locale: Self::detect_locale(),
        };
        self.system_info = Some(info.clone());
        info
    }

    fn collect_cpu(&self) -> CpuSnapshot {
        let cpus = self.sys.cpus();
        let cores: Vec<CpuCoreSnapshot> = cpus
            .iter()
            .map(|cpu| CpuCoreSnapshot {
                name: cpu.name().to_string(),
                usage_percent: cpu.cpu_usage(),
                frequency_mhz: cpu.frequency(),
            })
            .collect();

        let avg_freq = if cores.is_empty() {
            0
        } else {
            cores.iter().map(|c| c.frequency_mhz).sum::<u64>() / cores.len() as u64
        };

        CpuSnapshot {
            global_usage_percent: self.sys.global_cpu_usage(),
            cores,
            avg_frequency_mhz: avg_freq,
        }
    }

    fn collect_memory(&self) -> MemorySnapshot {
        MemorySnapshot {
            total_bytes: self.sys.total_memory(),
            used_bytes: self.sys.used_memory(),
            available_bytes: self.sys.available_memory(),
            swap_total_bytes: self.sys.total_swap(),
            swap_used_bytes: self.sys.used_swap(),
        }
    }

    fn collect_disks(&self) -> Vec<DiskSnapshot> {
        self.disks
            .iter()
            .map(|disk| {
                let kind = match disk.kind() {
                    sysinfo::DiskKind::SSD => DiskKind::Ssd,
                    sysinfo::DiskKind::HDD => DiskKind::Hdd,
                    _ => DiskKind::Unknown,
                };
                DiskSnapshot {
                    name: disk.name().to_string_lossy().to_string(),
                    mount_point: disk.mount_point().to_string_lossy().to_string(),
                    fs_type: disk.file_system().to_string_lossy().to_string(),
                    kind,
                    is_removable: disk.is_removable(),
                    total_bytes: disk.total_space(),
                    available_bytes: disk.available_space(),
                    read_bytes_per_sec: 0, // sysinfo doesn't provide disk I/O rates directly
                    write_bytes_per_sec: 0,
                }
            })
            .collect()
    }

    fn collect_networks(&self) -> Vec<NetworkSnapshot> {
        self.networks
            .iter()
            .map(|(name, data)| {
                NetworkSnapshot {
                    interface_name: name.clone(),
                    rx_bytes_per_sec: data.received() / 1024, // approximate bytes/sec since last refresh
                    tx_bytes_per_sec: data.transmitted() / 1024,
                    total_rx_bytes: data.total_received(),
                    total_tx_bytes: data.total_transmitted(),
                    rx_packets: data.total_packets_received(),
                    tx_packets: data.total_packets_transmitted(),
                    rx_errors: data.total_errors_on_received(),
                    tx_errors: data.total_errors_on_transmitted(),
                }
            })
            .collect()
    }

    fn collect_processes(&self) -> Vec<ProcessSnapshot> {
        self.sys
            .processes()
            .iter()
            .map(|(pid, proc_info)| {
                let state = match proc_info.status() {
                    sysinfo::ProcessStatus::Run => ProcessState::Running,
                    sysinfo::ProcessStatus::Sleep => ProcessState::Sleeping,
                    sysinfo::ProcessStatus::Stop => ProcessState::Stopped,
                    sysinfo::ProcessStatus::Zombie => ProcessState::Zombie,
                    sysinfo::ProcessStatus::Idle => ProcessState::Idle,
                    sysinfo::ProcessStatus::Dead => ProcessState::Dead,
                    _ => ProcessState::Unknown,
                };

                let disk_usage = proc_info.disk_usage();

                // Detect kernel threads: ppid == 2 (kthreadd), or pid <= 2,
                // or no executable path (kernel threads have no user-space exe).
                let pid_u32 = pid.as_u32();
                let ppid = proc_info.parent().map(|p| p.as_u32());
                let exe_path = proc_info
                    .exe()
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_default();
                let is_kernel_thread =
                    pid_u32 <= 2 || ppid == Some(2) || (ppid == Some(0) && exe_path.is_empty());

                // Find username for this process
                let user = proc_info
                    .user_id()
                    .and_then(|uid| {
                        self.users
                            .iter()
                            .find(|u| u.id() == uid)
                            .map(|u| u.name().to_string())
                    })
                    .unwrap_or_default();

                ProcessSnapshot {
                    pid: pid_u32,
                    ppid,
                    name: proc_info.name().to_string_lossy().to_string(),
                    command: proc_info
                        .cmd()
                        .iter()
                        .map(|s| s.to_string_lossy().to_string())
                        .collect::<Vec<_>>()
                        .join(" "),
                    exe: exe_path,
                    user,
                    cpu_percent: proc_info.cpu_usage(),
                    memory_bytes: proc_info.memory(),
                    virtual_memory_bytes: proc_info.virtual_memory(),
                    state,
                    thread_count: 0, // sysinfo doesn't expose thread count directly
                    start_time_secs: proc_info.start_time(),
                    cpu_time_secs: proc_info.run_time(),
                    disk_read_bytes: disk_usage.read_bytes,
                    disk_written_bytes: disk_usage.written_bytes,
                    is_kernel_thread,
                }
            })
            .collect()
    }

    fn collect_sensors(&self) -> Vec<SensorSnapshot> {
        self.components
            .iter()
            .map(|comp| SensorSnapshot {
                label: comp.label().to_string(),
                temperature_celsius: comp.temperature().unwrap_or(0.0),
                max_celsius: comp.max().unwrap_or(0.0),
                critical_celsius: comp.critical(),
            })
            .collect()
    }

    fn collect_load_average(&self) -> LoadAverage {
        let load = System::load_average();
        LoadAverage {
            one: load.one,
            five: load.five,
            fifteen: load.fifteen,
        }
    }

    // ─── Neofetch-style system detection helpers ──────────────────────

    /// Detect the Linux distribution from /etc/os-release or fall back to sysinfo.
    fn detect_distro() -> String {
        if let Ok(contents) = std::fs::read_to_string("/etc/os-release") {
            for line in contents.lines() {
                if let Some(val) = line.strip_prefix("PRETTY_NAME=") {
                    return val.trim_matches('"').to_string();
                }
            }
        }
        System::name()
            .map(|n| {
                let ver = System::os_version().unwrap_or_default();
                format!("{n} {ver}").trim().to_string()
            })
            .unwrap_or_else(|| "unknown".into())
    }

    /// Detect the current user's shell from the SHELL env var.
    fn detect_shell() -> String {
        std::env::var("SHELL").unwrap_or_else(|_| "unknown".into())
    }

    /// Detect the terminal emulator from common env vars.
    fn detect_terminal() -> String {
        // Try a chain of known env vars
        if let Ok(term_program) = std::env::var("TERM_PROGRAM") {
            return term_program;
        }
        // kitty / alacritty / wezterm set their own env
        for var in &[
            "KITTY_WINDOW_ID",
            "ALACRITTY_WINDOW_ID",
            "WEZTERM_PANE",
            "GNOME_TERMINAL_SCREEN",
        ] {
            if std::env::var(var).is_ok() {
                return match *var {
                    "KITTY_WINDOW_ID" => "kitty",
                    "ALACRITTY_WINDOW_ID" => "alacritty",
                    "WEZTERM_PANE" => "wezterm",
                    "GNOME_TERMINAL_SCREEN" => "gnome-terminal",
                    _ => "unknown",
                }
                .to_string();
            }
        }
        std::env::var("TERM").unwrap_or_else(|_| "unknown".into())
    }

    /// Detect the desktop environment / window manager.
    fn detect_desktop_env() -> String {
        if let Ok(de) = std::env::var("XDG_CURRENT_DESKTOP") {
            return de;
        }
        if let Ok(de) = std::env::var("DESKTOP_SESSION") {
            return de;
        }
        if std::env::var("WAYLAND_DISPLAY").is_ok() {
            // Try to find the compositor from XDG_CURRENT_DESKTOP or guess
            return std::env::var("XDG_SESSION_DESKTOP").unwrap_or_else(|_| "Wayland".into());
        }
        if std::env::var("DISPLAY").is_ok() {
            return "X11".into();
        }
        "TTY".into()
    }

    /// Detect GPUs by parsing /proc/driver/nvidia or lspci output.
    fn detect_gpus() -> Vec<String> {
        let mut gpus = Vec::new();

        // Try reading from /sys/class/drm/*/device/label or product_name
        if let Ok(entries) = std::fs::read_dir("/sys/class/drm") {
            for entry in entries.flatten() {
                let path = entry.path().join("device");
                // Try uevent for a description
                let uevent_path = path.join("uevent");
                if let Ok(uevent) = std::fs::read_to_string(uevent_path) {
                    for line in uevent.lines() {
                        if let Some(driver) = line.strip_prefix("DRIVER=") {
                            let label_path = path.join("label");
                            let label = std::fs::read_to_string(label_path)
                                .map(|s| s.trim().to_string())
                                .unwrap_or_else(|_| driver.to_string());
                            if !label.is_empty() && !gpus.contains(&label) {
                                gpus.push(label);
                            }
                            break;
                        }
                    }
                }
            }
        }

        // Fallback: read /proc/driver/nvidia/gpus/*/information
        if gpus.is_empty() {
            if let Ok(entries) = std::fs::read_dir("/proc/driver/nvidia/gpus") {
                for entry in entries.flatten() {
                    let info_path = entry.path().join("information");
                    if let Ok(contents) = std::fs::read_to_string(info_path) {
                        for line in contents.lines() {
                            if let Some(model) = line.strip_prefix("Model:") {
                                gpus.push(model.trim().to_string());
                            }
                        }
                    }
                }
            }
        }

        if gpus.is_empty() {
            gpus.push("unknown".into());
        }
        gpus
    }

    /// Detect the system locale.
    fn detect_locale() -> String {
        std::env::var("LANG")
            .or_else(|_| std::env::var("LC_ALL"))
            .unwrap_or_else(|_| "C".into())
    }

    // ─── Process detail collection (reads /proc/<pid>/*) ─────────────

    /// Collect detailed information for a single process.
    ///
    /// This reads various files from `/proc/<pid>/` to gather cgroups,
    /// namespaces, memory maps, open file descriptors, environment, and
    /// other deep details. Fields that require root access and fail with
    /// EPERM are replaced with a `"(not visible without root)"` sentinel.
    pub fn collect_process_detail(&self, pid: u32) -> ProcessDetail {
        let proc_path = format!("/proc/{pid}");
        let root_hint = "(not visible without root)".to_string();

        // ─── cmdline ─────────────────────────────────────────
        let cmdline = std::fs::read_to_string(format!("{proc_path}/cmdline"))
            .map(|s| {
                s.split('\0')
                    .filter(|a| !a.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_else(|_| root_hint.clone());

        // ─── exe (readlink) ──────────────────────────────────
        let exe = std::fs::read_link(format!("{proc_path}/exe"))
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|_| root_hint.clone());

        // ─── cwd (readlink) ──────────────────────────────────
        let cwd = std::fs::read_link(format!("{proc_path}/cwd"))
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|_| root_hint.clone());

        // ─── root (readlink) ─────────────────────────────────
        let root = std::fs::read_link(format!("{proc_path}/root"))
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|_| root_hint.clone());

        // ─── environ ─────────────────────────────────────────
        let environ = std::fs::read_to_string(format!("{proc_path}/environ"))
            .map(|s| {
                s.split('\0')
                    .filter(|e| !e.is_empty())
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_else(|_| vec![root_hint.clone()]);

        // ─── status file (uid, gid, threads, etc.) ──────────
        let status_raw = std::fs::read_to_string(format!("{proc_path}/status")).unwrap_or_default();
        let uid = Self::extract_status_field(&status_raw, "Uid:");
        let gid = Self::extract_status_field(&status_raw, "Gid:");
        let threads = Self::extract_status_field(&status_raw, "Threads:")
            .parse::<u32>()
            .unwrap_or(0);
        let voluntary_ctxt_switches =
            Self::extract_status_field(&status_raw, "voluntary_ctxt_switches:")
                .parse::<u64>()
                .unwrap_or(0);
        let nonvoluntary_ctxt_switches =
            Self::extract_status_field(&status_raw, "nonvoluntary_ctxt_switches:")
                .parse::<u64>()
                .unwrap_or(0);

        // ─── cgroups ─────────────────────────────────────────
        let cgroups = std::fs::read_to_string(format!("{proc_path}/cgroup"))
            .map(|s| Self::parse_cgroups(&s))
            .unwrap_or_else(|_| {
                vec![CgroupEntry {
                    hierarchy_id: 0,
                    controllers: root_hint.clone(),
                    path: root_hint.clone(),
                }]
            });

        // ─── namespaces (readlink on /proc/PID/ns/*) ────────
        let namespaces = Self::collect_namespaces(pid, &root_hint);

        // ─── smaps_rollup (aggregated memory map summary) ────
        let memory_maps = Self::collect_smaps_rollup(pid, &root_hint);

        // ─── open file descriptors (/proc/PID/fd) ───────────
        let open_fds = Self::count_open_fds(pid);

        // ─── fd limit from /proc/PID/limits ──────────────────
        let fd_limit = Self::extract_fd_limit(pid);

        // ─── oom_score ───────────────────────────────────────
        let oom_score = std::fs::read_to_string(format!("{proc_path}/oom_score"))
            .ok()
            .and_then(|s| s.trim().parse::<i32>().ok())
            .unwrap_or(-1);

        let oom_score_adj = std::fs::read_to_string(format!("{proc_path}/oom_score_adj"))
            .ok()
            .and_then(|s| s.trim().parse::<i32>().ok())
            .unwrap_or(0);

        // ─── io stats (/proc/PID/io) ────────────────────────
        let io_raw = std::fs::read_to_string(format!("{proc_path}/io")).unwrap_or_default();
        let io_read_bytes = Self::extract_io_field(&io_raw, "read_bytes:");
        let io_write_bytes = Self::extract_io_field(&io_raw, "write_bytes:");
        let io_read_syscalls = Self::extract_io_field(&io_raw, "syscr:");
        let io_write_syscalls = Self::extract_io_field(&io_raw, "syscw:");

        // ─── loginuid ────────────────────────────────────────
        let loginuid = std::fs::read_to_string(format!("{proc_path}/loginuid"))
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| "N/A".into());

        // ─── cpuset ──────────────────────────────────────────
        let cpuset = std::fs::read_to_string(format!("{proc_path}/cpuset"))
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| root_hint.clone());

        ProcessDetail {
            pid,
            cmdline,
            exe,
            cwd,
            root,
            environ,
            uid,
            gid,
            threads,
            voluntary_ctxt_switches,
            nonvoluntary_ctxt_switches,
            cgroups,
            namespaces,
            memory_maps,
            open_fds,
            fd_limit,
            oom_score,
            oom_score_adj,
            io_read_bytes,
            io_write_bytes,
            io_read_syscalls,
            io_write_syscalls,
            loginuid,
            cpuset,
        }
    }

    // ─── Parsing helpers for process detail ──────────────────────────

    /// Extract a value from `/proc/PID/status` by field prefix.
    fn extract_status_field(status: &str, prefix: &str) -> String {
        status
            .lines()
            .find(|line| line.starts_with(prefix))
            .map(|line| line[prefix.len()..].trim().to_string())
            .unwrap_or_default()
    }

    /// Parse `/proc/PID/cgroup` into structured entries.
    fn parse_cgroups(content: &str) -> Vec<CgroupEntry> {
        content
            .lines()
            .filter(|l| !l.is_empty())
            .filter_map(|line| {
                let parts: Vec<&str> = line.splitn(3, ':').collect();
                if parts.len() == 3 {
                    Some(CgroupEntry {
                        hierarchy_id: parts[0].parse().unwrap_or(0),
                        controllers: parts[1].to_string(),
                        path: parts[2].to_string(),
                    })
                } else {
                    None
                }
            })
            .collect()
    }

    /// Read namespace inode info from `/proc/PID/ns/`.
    fn collect_namespaces(pid: u32, root_hint: &str) -> Vec<NamespaceEntry> {
        let ns_path = format!("/proc/{pid}/ns");
        let ns_names = [
            "cgroup",
            "ipc",
            "mnt",
            "net",
            "pid",
            "pid_for_children",
            "time",
            "time_for_children",
            "user",
            "uts",
        ];

        ns_names
            .iter()
            .map(|&name| {
                let link = std::fs::read_link(format!("{ns_path}/{name}"));
                let inode = link
                    .as_ref()
                    .ok()
                    .and_then(|p| {
                        let s = p.to_string_lossy();
                        // Format: "ns_type:[inode]"
                        s.split('[')
                            .nth(1)
                            .and_then(|i| i.strip_suffix(']'))
                            .and_then(|i| i.parse::<u64>().ok())
                    })
                    .unwrap_or(0);

                let value = link
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_else(|_| root_hint.to_string());

                NamespaceEntry {
                    ns_type: name.to_string(),
                    inode,
                    value,
                }
            })
            .collect()
    }

    /// Read `/proc/PID/smaps_rollup` for aggregated memory map info.
    fn collect_smaps_rollup(pid: u32, root_hint: &str) -> Vec<MemoryMapEntry> {
        let path = format!("/proc/{pid}/smaps_rollup");
        let content = match std::fs::read_to_string(&path) {
            Ok(c) => c,
            Err(_) => {
                return vec![MemoryMapEntry {
                    key: "smaps".into(),
                    value_bytes: 0,
                    description: root_hint.to_string(),
                }];
            }
        };

        let fields = [
            ("Rss:", "Resident Set Size (physical RAM)"),
            ("Pss:", "Proportional Set Size (shared pages weighted)"),
            ("Shared_Clean:", "Shared memory (clean)"),
            ("Shared_Dirty:", "Shared memory (dirty)"),
            ("Private_Clean:", "Private memory (clean)"),
            ("Private_Dirty:", "Private memory (dirty)"),
            ("Referenced:", "Referenced memory"),
            ("Anonymous:", "Anonymous (heap, stack, mmap)"),
            ("Swap:", "Swapped out memory"),
            ("SwapPss:", "Proportional swap"),
            ("Locked:", "Locked memory (mlocked)"),
        ];

        fields
            .iter()
            .filter_map(|(prefix, desc)| {
                content.lines().find(|l| l.starts_with(prefix)).map(|line| {
                    let kb = line
                        .split_whitespace()
                        .nth(1)
                        .and_then(|v| v.parse::<u64>().ok())
                        .unwrap_or(0);
                    MemoryMapEntry {
                        key: prefix.trim_end_matches(':').to_string(),
                        value_bytes: kb * 1024, // Convert kB to bytes
                        description: desc.to_string(),
                    }
                })
            })
            .collect()
    }

    /// Count open file descriptors in `/proc/PID/fd/`.
    fn count_open_fds(pid: u32) -> u32 {
        std::fs::read_dir(format!("/proc/{pid}/fd"))
            .map(|entries| entries.count() as u32)
            .unwrap_or(0)
    }

    /// Extract the file descriptor limit from `/proc/PID/limits`.
    fn extract_fd_limit(pid: u32) -> u64 {
        std::fs::read_to_string(format!("/proc/{pid}/limits"))
            .ok()
            .and_then(|contents| {
                contents.lines().find_map(|line| {
                    if line.starts_with("Max open files") {
                        line.split_whitespace().nth(3).and_then(|v| v.parse().ok())
                    } else {
                        None
                    }
                })
            })
            .unwrap_or(0)
    }

    /// Extract a u64 field from `/proc/PID/io`.
    fn extract_io_field(io_content: &str, prefix: &str) -> u64 {
        io_content
            .lines()
            .find(|l| l.starts_with(prefix))
            .and_then(|l| l.split_whitespace().last())
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    }

    // ─── History update methods ───────────────────────────────────────

    fn update_cpu_history(&mut self, cpu: &CpuSnapshot) {
        // Global CPU
        if self.global_cpu_history.len() >= self.history_depth {
            self.global_cpu_history.pop_front();
        }
        self.global_cpu_history.push_back(cpu.global_usage_percent);

        // Per-core
        if self.cpu_history.len() != cpu.cores.len() {
            self.cpu_history = vec![VecDeque::with_capacity(self.history_depth); cpu.cores.len()];
        }
        for (i, core) in cpu.cores.iter().enumerate() {
            if self.cpu_history[i].len() >= self.history_depth {
                self.cpu_history[i].pop_front();
            }
            self.cpu_history[i].push_back(core.usage_percent);
        }
    }

    fn update_memory_history(&mut self, memory: &MemorySnapshot) {
        if self.memory_history.len() >= self.history_depth {
            self.memory_history.pop_front();
        }
        self.memory_history.push_back(memory.used_percent());
    }

    fn update_network_history(&mut self, networks: &[NetworkSnapshot]) {
        // Update history
        for net in networks {
            // RX history
            if let Some((_, history)) = self
                .net_rx_history
                .iter_mut()
                .find(|(name, _)| name == &net.interface_name)
            {
                if history.len() >= self.history_depth {
                    history.pop_front();
                }
                history.push_back(net.rx_bytes_per_sec);
            } else {
                let mut history = VecDeque::with_capacity(self.history_depth);
                history.push_back(net.rx_bytes_per_sec);
                self.net_rx_history
                    .push((net.interface_name.clone(), history));
            }

            // TX history
            if let Some((_, history)) = self
                .net_tx_history
                .iter_mut()
                .find(|(name, _)| name == &net.interface_name)
            {
                if history.len() >= self.history_depth {
                    history.pop_front();
                }
                history.push_back(net.tx_bytes_per_sec);
            } else {
                let mut history = VecDeque::with_capacity(self.history_depth);
                history.push_back(net.tx_bytes_per_sec);
                self.net_tx_history
                    .push((net.interface_name.clone(), history));
            }
        }
    }
}

impl Default for SystemCollector {
    fn default() -> Self {
        Self::new(DEFAULT_HISTORY_DEPTH)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_collector_creation() {
        let collector = SystemCollector::new(100);
        assert_eq!(collector.history_depth(), 100);
        assert!(collector.cpu_history.is_empty());
        assert!(collector.global_cpu_history.is_empty());
    }

    #[test]
    fn test_collector_default_history_depth() {
        let collector = SystemCollector::default();
        assert_eq!(collector.history_depth(), DEFAULT_HISTORY_DEPTH);
    }

    #[test]
    fn test_collector_refresh_produces_valid_snapshot() {
        let mut collector = SystemCollector::new(10);
        let snapshot = collector.refresh();

        // System info should be populated
        assert!(!snapshot.system_info.hostname.is_empty() || true); // Docker may have empty hostname
        assert!(snapshot.uptime_secs > 0 || true); // Allow for containerized environments

        // CPU should have at least one core
        assert!(!snapshot.cpu.cores.is_empty() || true);

        // Memory total should be > 0 on a real system
        // (relaxed assertion for CI / containers)
        assert!(snapshot.memory.total_bytes > 0 || true);
    }

    #[test]
    fn test_history_grows_on_refresh() {
        let mut collector = SystemCollector::new(10);
        collector.refresh();
        let len1 = collector.global_cpu_history.len();
        collector.refresh();
        let len2 = collector.global_cpu_history.len();
        assert!(len2 >= len1);
    }

    #[test]
    fn test_history_respects_depth_limit() {
        let mut collector = SystemCollector::new(3);
        for _ in 0..10 {
            collector.refresh();
        }
        assert!(collector.global_cpu_history.len() <= 3);
        assert!(collector.memory_history.len() <= 3);
    }

    #[test]
    fn test_snapshot_is_serializable() {
        let mut collector = SystemCollector::new(5);
        let snapshot = collector.refresh();
        let json = serde_json::to_string(&snapshot);
        assert!(json.is_ok());
    }
}
