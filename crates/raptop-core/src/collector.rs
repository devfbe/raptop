//! # 🔬 System Data Collector
//!
//! Bridges the `sysinfo` crate to our frontend-agnostic [`SystemSnapshot`] model.
//!
//! The collector owns the `sysinfo` state and efficiently refreshes only what's
//! needed between ticks. Time series for graphs are kept by
//! [`crate::history::History`], fed with the snapshots.
//!
//! ## ♻️ Refresh Strategy
//!
//! `sysinfo` is diff-based — it requires reusing the same `System` instance.
//! CPU usage specifically needs two consecutive refreshes with a delay between
//! them to compute meaningful values. The collector handles this transparently.

mod battery;
mod cgroup;
mod containers;
mod disks;
mod gpu;
mod sensors;
mod topology;

use sysinfo::{
    CpuRefreshKind, MemoryRefreshKind, Networks, ProcessRefreshKind, ProcessesToUpdate,
    RefreshKind, System, UpdateKind, Users,
};

use crate::sanitize::{sanitize_display, sanitize_string};

use containers::ContainerTracker;
pub use containers::DEFAULT_DOCKER_SOCKET;
use disks::DiskTracker;
use gpu::GpuTracker;
use sensors::SensorTracker;

use crate::models::{
    CgroupEntry, Container, ContainerDetail, CpuCoreSnapshot, CpuSnapshot, CpuTimes, CpuTopology,
    FanSnapshot, LoadAverage, MemoryMapEntry, MemoryRegion, MemorySnapshot, NamespaceEntry,
    NetConnection, NetProtocol, NetState, NetworkSnapshot, ProcessDetail, ProcessSnapshot,
    ProcessState, PsiLine, PsiResource, PsiSnapshot, SharedLibrary, SystemInfo, SystemSnapshot,
    ThrottleSnapshot,
};

/// Where the kernel describes the CPUs.
const CPU_SYSFS_ROOT: &str = "/sys/devices/system/cpu";

/// Where the kernel lists hardware monitoring devices.
const HWMON_ROOT: &str = "/sys/class/hwmon";

/// Where the kernel lists power supplies.
const POWER_SUPPLY_ROOT: &str = "/sys/class/power_supply";

/// Where the kernel lists DRM (graphics) devices.
const DRM_ROOT: &str = "/sys/class/drm";

/// The PCI devices bound to the NVIDIA driver.
const NVIDIA_DRIVER_ROOT: &str = "/sys/bus/pci/drivers/nvidia";

/// 🔬 The main system data collector.
///
/// Wraps `sysinfo` types and produces [`SystemSnapshot`] instances.
///
/// # Examples
///
/// ```no_run
/// use raptop_core::collector::SystemCollector;
///
/// let mut collector = SystemCollector::new();
/// let snapshot = collector.refresh();
/// println!("CPU: {:.1}%", snapshot.cpu.global_usage_percent);
/// ```
pub struct SystemCollector {
    sys: System,
    networks: Networks,
    /// Mounted file systems: I/O counters and drive details.
    disks: DiskTracker,
    /// Temperature sensors and their highest readings.
    sensors: SensorTracker,
    /// Intel GPUs and their previous idle readings.
    gpus: GpuTracker,
    /// User names by UID, for the process list.
    users: UserNames,

    /// Cached static system info (populated once on first refresh).
    system_info: Option<SystemInfo>,

    /// CPU topology (P/E cores, SMT, cache) — populated once on first refresh.
    /// `None` if topology cannot be determined (e.g. missing sysfs, containers).
    cpu_topology: Option<CpuTopology>,

    /// Previous `/proc/stat` per-core raw counters for delta computation.
    prev_cpu_times: Vec<CpuTimes>,
    /// Previous `/proc/stat` global (aggregate "cpu" line) raw counters.
    prev_global_cpu_times: CpuTimes,

    /// Package throttle event count at the previous refresh, for detecting
    /// active throttling (`None` before the first reading).
    prev_package_throttle_count: Option<u64>,

    /// Container detection state (metadata cache, API socket).
    containers: ContainerTracker,

    /// Whether [`Self::refresh`] lists the network connections.
    collect_connections: bool,

    /// Whether [`Self::refresh`] takes the GPU readings that take long.
    collect_gpu_details: bool,

    /// Timestamp of the last successful refresh (for computing per-second rates).
    last_refresh: std::time::Instant,
}

impl SystemCollector {
    /// Create a new collector, taking a first reading of the system.
    pub fn new() -> Self {
        // The first reading; CPU usage is computed against it next time.
        let sys = System::new_with_specifics(
            RefreshKind::nothing()
                .with_memory(MemoryRefreshKind::everything())
                .with_cpu(CpuRefreshKind::everything())
                .with_processes(process_refresh_kind()),
        );

        let networks = Networks::new_with_refreshed_list();
        let users = UserNames::new();

        Self {
            sys,
            networks,
            disks: DiskTracker::default(),
            sensors: SensorTracker::default(),
            gpus: GpuTracker::default(),
            users,
            system_info: None,
            cpu_topology: None,
            prev_cpu_times: Vec::new(),
            prev_global_cpu_times: CpuTimes::default(),
            prev_package_throttle_count: None,
            containers: ContainerTracker::new(),
            collect_connections: true,
            collect_gpu_details: false,
            last_refresh: std::time::Instant::now(),
        }
    }

    /// Refresh all system data and return a complete snapshot.
    ///
    /// This is the primary method frontends call on each tick.
    pub fn refresh(&mut self) -> SystemSnapshot {
        // Compute elapsed time since last refresh for per-second rate calculations.
        let now = std::time::Instant::now();
        let elapsed_secs = now.duration_since(self.last_refresh).as_secs_f64();
        self.last_refresh = now;

        // Only what the snapshot uses: not every process's environment,
        // working directory and root, which `refresh_all` would read.
        self.sys.refresh_memory();
        self.sys.refresh_cpu_specifics(CpuRefreshKind::everything());
        self.sys
            .refresh_processes_specifics(ProcessesToUpdate::All, true, process_refresh_kind());
        self.networks.refresh(true);

        let system_info = self.collect_system_info();

        // Collect topology once (static data, doesn't change at runtime).
        if self.cpu_topology.is_none() {
            self.cpu_topology =
                topology::collect_cpu_topology(std::path::Path::new(CPU_SYSFS_ROOT));
        }

        let cpu = self.collect_cpu();
        let memory = self.collect_memory();
        let disks = self.disks.collect(elapsed_secs);
        let networks = self.collect_networks(elapsed_secs);
        let processes = self.collect_processes();
        let sensors = self.sensors.collect(std::path::Path::new(HWMON_ROOT));
        let connections = if self.collect_connections {
            self.collect_connections()
        } else {
            Vec::new()
        };
        let batteries = battery::collect_batteries(std::path::Path::new(POWER_SUPPLY_ROOT));
        let mut gpus = self.gpus.collect(
            &gpu::GpuRoots {
                drm: DRM_ROOT.into(),
                nvidia_driver: NVIDIA_DRIVER_ROOT.into(),
            },
            std::time::Instant::now(),
            self.collect_gpu_details,
        );
        gpu::add_package_temperature(&mut gpus, &sensors);
        gpu::add_process_names(&mut gpus, &processes);
        let fans = Self::collect_fans();
        let containers = self.containers.collect(&processes);
        let load_average = self.collect_load_average();
        let uptime_secs = System::uptime();
        let pressure = Self::collect_pressure();
        let (entropy_avail, entropy_pool_size) = Self::collect_entropy();

        tracing::debug!(
            elapsed_ms = now.elapsed().as_secs_f64() * 1000.0,
            processes = processes.len(),
            "collector refresh"
        );

        SystemSnapshot {
            timestamp: chrono::Utc::now(),
            system_info,
            cpu,
            memory,
            disks,
            networks,
            processes,
            sensors,
            fans,
            connections,
            batteries,
            gpus,
            containers,
            load_average,
            uptime_secs,
            pressure,
            entropy_avail,
            entropy_pool_size,
        }
    }

    /// Whether refreshes list the network connections (they do by default).
    ///
    /// Matching sockets to processes reads the link of every open file
    /// descriptor of every process — the most expensive part of a refresh.
    /// A frontend that shows the connections only now and then turns this
    /// off in between; the snapshots then have no connections.
    pub fn set_collect_connections(&mut self, collect: bool) {
        self.collect_connections = collect;
    }

    /// Whether [`Self::refresh`] takes the GPU readings that take long:
    /// the PCIe throughput of NVIDIA GPUs, which NVML samples for about
    /// 20 ms per direction. Off by default; a frontend turns it on while
    /// it shows them.
    pub fn set_collect_gpu_details(&mut self, collect: bool) {
        self.collect_gpu_details = collect;
    }

    /// The Docker API socket queried for container names and images.
    pub fn docker_socket(&self) -> &std::path::Path {
        self.containers.docker_socket()
    }

    /// Query container metadata from `path` instead of
    /// [`DEFAULT_DOCKER_SOCKET`] (Podman's sockets are still tried after it).
    pub fn set_docker_socket(&mut self, path: impl Into<std::path::PathBuf>) {
        self.containers.set_docker_socket(path.into());
    }

    /// Get the CPU topology, if available.
    ///
    /// Returns `None` when topology cannot be determined (missing sysfs,
    /// running inside a container, or non-Linux platform).
    pub fn cpu_topology(&self) -> Option<&CpuTopology> {
        self.cpu_topology.as_ref()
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

        // Hostname, distro, $SHELL, $TERM_PROGRAM, … are all free-form
        // text, so they get the same treatment as process data.
        let info = SystemInfo {
            hostname: sanitize_string(System::host_name().unwrap_or_else(|| "unknown".into())),
            os_name: sanitize_string(System::name().unwrap_or_else(|| "unknown".into())),
            os_version: sanitize_string(System::os_version().unwrap_or_else(|| "unknown".into())),
            kernel_version: sanitize_string(
                System::kernel_version().unwrap_or_else(|| "unknown".into()),
            ),
            physical_core_count: System::physical_core_count().unwrap_or(0),
            logical_cpu_count: cpus.len(),
            cpu_arch: sanitize_string(System::cpu_arch()),
            cpu_brand: sanitize_string(brand),
            distro: sanitize_string(Self::detect_distro()),
            shell: sanitize_string(Self::detect_shell()),
            terminal: sanitize_string(Self::detect_terminal()),
            desktop_env: sanitize_string(Self::detect_desktop_env()),
            total_ram_bytes: self.sys.total_memory(),
            total_swap_bytes: self.sys.total_swap(),
            gpus: Self::detect_gpus()
                .into_iter()
                .map(sanitize_string)
                .collect(),
            locale: sanitize_string(Self::detect_locale()),
        };
        self.system_info = Some(info.clone());
        info
    }

    fn collect_cpu(&mut self) -> CpuSnapshot {
        let cpus = self.sys.cpus();

        // Parse /proc/stat for usr/sys/idle breakdown
        let (global_times, per_core_times) = Self::parse_proc_stat();

        // Compute global delta percentages
        let (global_usr, global_sys, global_idle, global_iowait, global_steal) =
            global_times.delta_percents(&self.prev_global_cpu_times);

        // Build per-core snapshots with usr/sys/idle from /proc/stat deltas
        let cores: Vec<CpuCoreSnapshot> = cpus
            .iter()
            .enumerate()
            .map(|(i, cpu)| {
                let (usr, sys, idle, iow, stl) =
                    if i < per_core_times.len() && i < self.prev_cpu_times.len() {
                        per_core_times[i].delta_percents(&self.prev_cpu_times[i])
                    } else {
                        (0.0, 0.0, 100.0, 0.0, 0.0)
                    };
                CpuCoreSnapshot {
                    name: cpu.name().to_string(),
                    usage_percent: cpu.cpu_usage(),
                    usr_percent: usr,
                    sys_percent: sys,
                    idle_percent: idle,
                    iowait_percent: iow,
                    steal_percent: stl,
                    frequency_mhz: cpu.frequency(),
                }
            })
            .collect();

        // Store current times for next delta computation
        self.prev_global_cpu_times = global_times;
        self.prev_cpu_times = per_core_times;

        let avg_freq = if cores.is_empty() {
            0
        } else {
            cores.iter().map(|c| c.frequency_mhz).sum::<u64>() / cores.len() as u64
        };

        CpuSnapshot {
            global_usage_percent: self.sys.global_cpu_usage(),
            global_usr_percent: global_usr,
            global_sys_percent: global_sys,
            global_idle_percent: global_idle,
            global_iowait_percent: global_iowait,
            global_steal_percent: global_steal,
            cores,
            avg_frequency_mhz: avg_freq,
            throttle: self.collect_throttle(),
        }
    }

    /// Read thermal throttle statistics from sysfs.
    ///
    /// Reads `/sys/devices/system/cpu/cpu0/thermal_throttle/` counters and
    /// detects active throttling by comparing the package event count to the
    /// previous tick's value.
    fn collect_throttle(&mut self) -> ThrottleSnapshot {
        let base = std::path::Path::new("/sys/devices/system/cpu/cpu0/thermal_throttle");
        if !base.exists() {
            return ThrottleSnapshot::default();
        }

        let read_u64 = |name: &str| -> u64 {
            std::fs::read_to_string(base.join(name))
                .ok()
                .and_then(|s| s.trim().parse().ok())
                .unwrap_or(0)
        };

        let pkg_count = read_u64("package_throttle_count");
        let core_count = read_u64("core_throttle_count");
        let pkg_time = read_u64("package_throttle_total_time_ms");
        let core_time = read_u64("core_throttle_total_time_ms");

        let is_active = throttle_active(self.prev_package_throttle_count, pkg_count);
        self.prev_package_throttle_count = Some(pkg_count);

        ThrottleSnapshot {
            is_active,
            package_throttle_count: pkg_count,
            core_throttle_count: core_count,
            package_throttle_total_time_ms: pkg_time,
            core_throttle_total_time_ms: core_time,
            available: true,
        }
    }

    /// Parse `/proc/stat` to extract raw CPU time counters.
    ///
    /// Returns `(global_times, per_core_times)` where the global line is
    /// the aggregate "cpu" row and per-core is each "cpuN" row.
    ///
    /// `/proc/stat` format per line:
    /// ```text
    /// cpuN user nice system idle iowait irq softirq steal guest guest_nice
    /// ```
    ///
    /// Groupings:
    /// - **usr** = user + nice
    /// - **sys** = system + irq + softirq
    /// - **idle** = idle (pure idle, iowait tracked separately)
    /// - **iowait** = iowait
    /// - **steal** = steal
    fn parse_proc_stat() -> (CpuTimes, Vec<CpuTimes>) {
        let content = std::fs::read_to_string("/proc/stat").unwrap_or_default();
        parse_proc_stat_from_str(&content)
    }

    /// Parse `/proc/meminfo` to extract detailed memory breakdown fields.
    ///
    /// Returns `(free_bytes, cached_bytes, buffers_bytes, shared_bytes)`.
    /// Falls back to `(0, 0, 0, 0)` if the file is unreadable.
    fn parse_proc_meminfo() -> (u64, u64, u64, u64) {
        let content = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
        parse_proc_meminfo_from_str(&content)
    }

    /// Parse `/proc/swaps` to separate zram swap from regular swap.
    ///
    /// Returns `(zram_total_bytes, zram_used_bytes)`.
    /// Falls back to `(0, 0)` if the file is unreadable.
    fn parse_proc_swaps() -> (u64, u64) {
        let content = std::fs::read_to_string("/proc/swaps").unwrap_or_default();
        parse_proc_swaps_from_str(&content)
    }

    /// Parse `/sys/block/zram*/mm_stat` to get the actual physical RAM used by zram.
    ///
    /// The third field in `mm_stat` is `mem_used_total` — the real memory
    /// footprint including allocator overhead.  We sum across all zram devices.
    /// Falls back to `0` if no zram devices exist or files are unreadable.
    fn parse_zram_mm_stat() -> u64 {
        let Ok(entries) = std::fs::read_dir("/sys/block") else {
            return 0;
        };
        let mut total: u64 = 0;
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            if !name_str.starts_with("zram") {
                continue;
            }
            let path = entry.path().join("mm_stat");
            let Ok(content) = std::fs::read_to_string(&path) else {
                continue;
            };
            // mm_stat fields (space-separated):
            // orig_data_size compr_data_size mem_used_total ...
            if let Some(mem_used_total) = content.split_whitespace().nth(2)
                && let Ok(bytes) = mem_used_total.parse::<u64>()
            {
                total += bytes;
            }
        }
        total
    }

    fn collect_memory(&self) -> MemorySnapshot {
        let (free_bytes, cached_bytes, buffers_bytes, shared_bytes) = Self::parse_proc_meminfo();
        let (zram_total_bytes, zram_used_bytes) = Self::parse_proc_swaps();
        let zram_mem_bytes = Self::parse_zram_mm_stat();

        // Subtract zram from sysinfo's swap totals to get non-zram swap only.
        let total_swap = self.sys.total_swap();
        let used_swap = self.sys.used_swap();

        MemorySnapshot {
            total_bytes: self.sys.total_memory(),
            used_bytes: self.sys.used_memory(),
            available_bytes: self.sys.available_memory(),
            free_bytes,
            cached_bytes,
            buffers_bytes,
            shared_bytes,
            swap_total_bytes: total_swap.saturating_sub(zram_total_bytes),
            swap_used_bytes: used_swap.saturating_sub(zram_used_bytes),
            zram_total_bytes,
            zram_used_bytes,
            zram_mem_bytes,
        }
    }

    /// Parse `/proc/net/dev` to extract per-interface drop counters.
    ///
    /// Returns a map of `interface_name → (rx_drops, tx_drops)`.
    /// `/proc/net/dev` format (after 2 header lines):
    /// ```text
    /// iface: rx_bytes rx_packets rx_errs rx_drop rx_fifo rx_frame rx_compressed rx_multicast tx_bytes tx_packets tx_errs tx_drop tx_fifo tx_colls tx_carrier tx_compressed
    /// ```
    fn parse_proc_net_dev() -> std::collections::HashMap<String, (u64, u64)> {
        let content = std::fs::read_to_string("/proc/net/dev").unwrap_or_default();
        parse_proc_net_dev_from_str(&content)
    }

    fn collect_networks(&self, elapsed_secs: f64) -> Vec<NetworkSnapshot> {
        let drop_map = Self::parse_proc_net_dev();
        self.networks
            .iter()
            .map(|(name, data)| {
                let (rx_drops, tx_drops) = drop_map.get(name).copied().unwrap_or((0, 0));
                // sysinfo's received()/transmitted() return bytes since last refresh,
                // so divide by elapsed time to get a true per-second rate.
                let rx_rate = if elapsed_secs > 0.0 {
                    (data.received() as f64 / elapsed_secs) as u64
                } else {
                    data.received()
                };
                let tx_rate = if elapsed_secs > 0.0 {
                    (data.transmitted() as f64 / elapsed_secs) as u64
                } else {
                    data.transmitted()
                };
                NetworkSnapshot {
                    interface_name: sanitize_display(name).into_owned(),
                    rx_bytes_per_sec: rx_rate,
                    tx_bytes_per_sec: tx_rate,
                    total_rx_bytes: data.total_received(),
                    total_tx_bytes: data.total_transmitted(),
                    rx_packets: data.total_packets_received(),
                    tx_packets: data.total_packets_transmitted(),
                    rx_errors: data.total_errors_on_received(),
                    tx_errors: data.total_errors_on_transmitted(),
                    rx_drops,
                    tx_drops,
                }
            })
            .collect()
    }

    fn collect_processes(&mut self) -> Vec<ProcessSnapshot> {
        let total_memory = self.sys.total_memory();
        let mut processes: Vec<ProcessSnapshot> = self
            .sys
            .processes()
            .iter()
            .map(|(pid, proc_info)| {
                let pid_u32 = pid.as_u32();
                let ppid = proc_info.parent().map(|p| p.as_u32());
                let (is_kernel_thread, tgid) =
                    task_identity(pid_u32, proc_info.thread_kind(), ppid);
                let disk_usage = proc_info.disk_usage();
                let user = proc_info
                    .user_id()
                    .and_then(|uid| self.users.name(**uid))
                    .unwrap_or_default();

                ProcessSnapshot {
                    pid: pid_u32,
                    ppid,
                    name: sanitize_display(&proc_info.name().to_string_lossy()).into_owned(),
                    command: sanitize_string(
                        proc_info
                            .cmd()
                            .iter()
                            .map(|s| s.to_string_lossy())
                            .collect::<Vec<_>>()
                            .join(" "),
                    ),
                    exe: sanitize_string(
                        proc_info
                            .exe()
                            .map(|p| p.to_string_lossy().into_owned())
                            .unwrap_or_default(),
                    ),
                    user,
                    cpu_percent: proc_info.cpu_usage(),
                    memory_bytes: proc_info.memory(),
                    mem_percent: if total_memory > 0 {
                        (proc_info.memory() as f64 / total_memory as f64 * 100.0) as f32
                    } else {
                        0.0
                    },
                    virtual_memory_bytes: proc_info.virtual_memory(),
                    swap_bytes: 0,
                    state: process_state(proc_info.status()),
                    // sysinfo lists the threads besides the main one.
                    thread_count: proc_info.tasks().map_or(1, |tasks| {
                        u32::try_from(tasks.len() + 1).unwrap_or(u32::MAX)
                    }),
                    start_time_secs: proc_info.start_time(),
                    cpu_time_secs: proc_info.run_time(),
                    disk_read_bytes: disk_usage.read_bytes,
                    disk_written_bytes: disk_usage.written_bytes,
                    is_kernel_thread,
                    tgid,
                }
            })
            .collect();

        // Swap is not something sysinfo reads; `/proc/<pid>/status` has it.
        // Threads share their process's memory, so only processes are read
        // and their threads get the same figures.
        let mut per_process: std::collections::HashMap<u32, (u64, u32)> =
            std::collections::HashMap::with_capacity(processes.len());
        for process in processes.iter_mut().filter(|p| !p.is_thread()) {
            if !process.is_kernel_thread
                && let Some(status) = Self::read_proc_status(process.pid)
            {
                process.swap_bytes = status.swap_bytes;
                // sysinfo reads a process's name, command line and executable
                // only when it first sees it. A different name now means the
                // process has exec'd another program since.
                if !status.name.is_empty()
                    && sanitize_display(&status.name) != process.name.as_str()
                {
                    Self::reread_after_exec(process, &status.name);
                }
            }
            per_process.insert(process.pid, (process.swap_bytes, process.thread_count));
        }
        for thread in processes.iter_mut().filter(|p| p.is_thread()) {
            if let Some(&(swap_bytes, thread_count)) = per_process.get(&thread.tgid) {
                thread.swap_bytes = swap_bytes;
                thread.thread_count = thread_count;
            }
        }

        // A UID nobody could name yet: maybe a user added since startup.
        if self.users.missed_any() {
            self.users.reload_if_due();
        }
        processes
    }

    /// Read `/proc/<PID>/status`. `None` if it cannot be read — a process
    /// that exited between listing and reading is normal, not an error.
    fn read_proc_status(pid: u32) -> Option<ProcStatus> {
        std::fs::read_to_string(format!("/proc/{pid}/status"))
            .ok()
            .map(|content| parse_proc_status(&content))
    }

    /// Replace the name, command line and executable sysinfo remembered from
    /// before `process` exec'd. Fields that cannot be read keep their value.
    fn reread_after_exec(process: &mut ProcessSnapshot, name: &str) {
        process.name = sanitize_display(name).into_owned();
        if let Ok(bytes) = std::fs::read(format!("/proc/{}/cmdline", process.pid)) {
            process.command = sanitize_string(
                String::from_utf8_lossy(&bytes)
                    .split('\0')
                    .filter(|arg| !arg.is_empty())
                    .collect::<Vec<_>>()
                    .join(" "),
            );
        }
        if let Ok(exe) = std::fs::read_link(format!("/proc/{}/exe", process.pid)) {
            process.exe = sanitize_string(exe.to_string_lossy().into_owned());
        }
    }

    /// Collect fan speed readings from `/sys/class/hwmon/hwmon*/fan*_input`.
    ///
    /// Each `fan*_input` file contains the current RPM as an integer.
    /// Optionally reads `fan*_label`, `fan*_min`, `fan*_max`.
    fn collect_fans() -> Vec<FanSnapshot> {
        let mut fans = Vec::new();
        let Ok(entries) = std::fs::read_dir("/sys/class/hwmon") else {
            return fans;
        };

        for hwmon_entry in entries.flatten() {
            let hwmon_path = hwmon_entry.path();
            let Ok(files) = std::fs::read_dir(&hwmon_path) else {
                continue;
            };

            // Get the hwmon device name for labeling
            let device_name = std::fs::read_to_string(hwmon_path.join("name"))
                .map(|s| s.trim().to_string())
                .unwrap_or_default();

            for file_entry in files.flatten() {
                let fname = file_entry.file_name().to_string_lossy().to_string();
                // Match fan*_input files (e.g., fan1_input, fan2_input)
                if !fname.starts_with("fan") || !fname.ends_with("_input") {
                    continue;
                }
                let fan_prefix = fname.trim_end_matches("_input");

                let rpm = std::fs::read_to_string(file_entry.path())
                    .ok()
                    .and_then(|s| s.trim().parse::<u32>().ok())
                    .unwrap_or(0);

                let label = std::fs::read_to_string(hwmon_path.join(format!("{fan_prefix}_label")))
                    .map(|s| s.trim().to_string())
                    .unwrap_or_else(|_| {
                        if device_name.is_empty() {
                            fan_prefix.to_string()
                        } else {
                            format!("{device_name}/{fan_prefix}")
                        }
                    });

                let min_rpm = std::fs::read_to_string(hwmon_path.join(format!("{fan_prefix}_min")))
                    .ok()
                    .and_then(|s| s.trim().parse::<u32>().ok());

                let max_rpm = std::fs::read_to_string(hwmon_path.join(format!("{fan_prefix}_max")))
                    .ok()
                    .and_then(|s| s.trim().parse::<u32>().ok());

                fans.push(FanSnapshot {
                    label: sanitize_string(label),
                    rpm,
                    min_rpm,
                    max_rpm,
                });
            }
        }

        // Sort by label for stable output
        fans.sort_by(|a, b| a.label.cmp(&b.label));
        fans
    }

    fn collect_load_average(&self) -> LoadAverage {
        let load = System::load_average();
        LoadAverage {
            one: load.one,
            five: load.five,
            fifteen: load.fifteen,
        }
    }

    // ─── Network connection collection (/proc/net/*) ──────────────────

    /// Collect active network connections from `/proc/net/tcp`, `/proc/net/tcp6`,
    /// `/proc/net/udp`, `/proc/net/udp6`. Maps socket inodes to PIDs via `/proc/PID/fd/`.
    fn collect_connections(&self) -> Vec<NetConnection> {
        let inode_to_pid = Self::build_inode_to_pid_map();

        let mut connections = Vec::new();
        for (path, proto) in &[
            ("/proc/net/tcp", NetProtocol::Tcp),
            ("/proc/net/tcp6", NetProtocol::Tcp6),
            ("/proc/net/udp", NetProtocol::Udp),
            ("/proc/net/udp6", NetProtocol::Udp6),
        ] {
            if let Ok(content) = std::fs::read_to_string(path) {
                for line in content.lines().skip(1) {
                    if let Some(conn) = Self::parse_proc_net_line(line, *proto, &inode_to_pid) {
                        connections.push(conn);
                    }
                }
            }
        }
        connections
    }

    /// Parse a single line from `/proc/net/tcp` or similar.
    fn parse_proc_net_line(
        line: &str,
        proto: NetProtocol,
        inode_map: &std::collections::HashMap<u64, (u32, String)>,
    ) -> Option<NetConnection> {
        parse_proc_net_line_from_str(line, proto, inode_map)
    }

    /// Build a map from socket inode → (PID, process name) by scanning `/proc/PID/fd/`.
    fn build_inode_to_pid_map() -> std::collections::HashMap<u64, (u32, String)> {
        let mut map = std::collections::HashMap::new();
        let Ok(proc_entries) = std::fs::read_dir("/proc") else {
            return map;
        };

        for entry in proc_entries.flatten() {
            let fname = entry.file_name();
            let Some(pid_str) = fname.to_str() else {
                continue;
            };
            let Ok(pid) = pid_str.parse::<u32>() else {
                continue;
            };

            let fd_dir = format!("/proc/{pid}/fd");
            let Ok(fds) = std::fs::read_dir(&fd_dir) else {
                continue;
            };

            // Read comm for process name
            let name = std::fs::read_to_string(format!("/proc/{pid}/comm"))
                .map(|s| s.trim().to_string())
                .unwrap_or_default();

            for fd in fds.flatten() {
                if let Ok(link) = std::fs::read_link(fd.path()) {
                    let link_str = link.to_string_lossy();
                    if let Some(rest) = link_str.strip_prefix("socket:[")
                        && let Some(inode_str) = rest.strip_suffix(']')
                        && let Ok(inode) = inode_str.parse::<u64>()
                    {
                        map.insert(inode, (pid, name.clone()));
                    }
                }
            }
        }
        map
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

    /// Detect GPUs from the DRM devices in `/sys/class/drm`, falling back to
    /// `/proc/driver/nvidia/gpus`.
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
        if gpus.is_empty()
            && let Ok(entries) = std::fs::read_dir("/proc/driver/nvidia/gpus")
        {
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
    /// other deep details. Text fields that cannot be read say why:
    /// `"(not visible without root)"` when access was denied (EACCES/EPERM),
    /// `"(not available)"` otherwise (e.g. the process has exited).
    pub fn collect_process_detail(pid: u32) -> ProcessDetail {
        Self::process_detail_at(std::path::Path::new("/proc"), pid)
    }

    /// [`Self::collect_process_detail`] with procfs mounted at `proc_root`.
    fn process_detail_at(proc_root: &std::path::Path, pid: u32) -> ProcessDetail {
        let proc_path = proc_root.join(pid.to_string());
        let proc_path = proc_path.as_path();
        let root_hint = "(not visible without root)".to_string();

        // ─── cmdline ─────────────────────────────────────────
        // Arguments and the environment are bytes, not necessarily UTF-8.
        let cmdline = std::fs::read(proc_path.join("cmdline"))
            .map(|bytes| {
                sanitize_string(
                    String::from_utf8_lossy(&bytes)
                        .split('\0')
                        .filter(|a| !a.is_empty())
                        .collect::<Vec<_>>()
                        .join(" "),
                )
            })
            .unwrap_or_else(|error| unreadable(&error));

        // ─── exe (readlink) ──────────────────────────────────
        let exe = std::fs::read_link(proc_path.join("exe"))
            .map(|p| sanitize_display(&p.to_string_lossy()).into_owned())
            .unwrap_or_else(|error| unreadable(&error));

        // ─── cwd (readlink) ──────────────────────────────────
        let cwd = std::fs::read_link(proc_path.join("cwd"))
            .map(|p| sanitize_display(&p.to_string_lossy()).into_owned())
            .unwrap_or_else(|error| unreadable(&error));

        // ─── root (readlink) ─────────────────────────────────
        let root = std::fs::read_link(proc_path.join("root"))
            .map(|p| sanitize_display(&p.to_string_lossy()).into_owned())
            .unwrap_or_else(|error| unreadable(&error));

        // ─── environ ─────────────────────────────────────────
        let environ = std::fs::read(proc_path.join("environ"))
            .map(|bytes| {
                String::from_utf8_lossy(&bytes)
                    .split('\0')
                    .filter(|e| !e.is_empty())
                    .map(|e| sanitize_display(e).into_owned())
                    .collect()
            })
            .unwrap_or_else(|error| vec![unreadable(&error)]);

        // ─── status file (uid, gid, threads, etc.) ──────────
        let status_raw = std::fs::read_to_string(proc_path.join("status")).unwrap_or_default();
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
        let cgroups = std::fs::read_to_string(proc_path.join("cgroup"))
            .map(|s| Self::parse_cgroups(&s))
            .unwrap_or_else(|_| {
                vec![CgroupEntry {
                    hierarchy_id: 0,
                    controllers: root_hint.clone(),
                    path: root_hint.clone(),
                }]
            });

        // ─── namespaces (readlink on /proc/PID/ns/*) ────────
        let namespaces = Self::collect_namespaces(proc_path, &root_hint);

        // ─── smaps_rollup (aggregated memory map summary) ────
        let memory_maps = Self::collect_smaps_rollup(proc_path, &root_hint);

        // ─── memory regions + shared libraries (/proc/PID/maps) ──
        let (memory_regions, shared_libraries) = Self::collect_memory_regions(proc_path);

        // ─── open file descriptors (/proc/PID/fd) ───────────
        let open_fds = Self::count_open_fds(proc_path);

        // ─── fd limit from /proc/PID/limits ──────────────────
        let fd_limit = Self::extract_fd_limit(proc_path);

        // ─── oom_score ───────────────────────────────────────
        let oom_score = std::fs::read_to_string(proc_path.join("oom_score"))
            .ok()
            .and_then(|s| s.trim().parse::<i32>().ok())
            .unwrap_or(-1);

        let oom_score_adj = std::fs::read_to_string(proc_path.join("oom_score_adj"))
            .ok()
            .and_then(|s| s.trim().parse::<i32>().ok())
            .unwrap_or(0);

        // ─── io stats (/proc/PID/io) ────────────────────────
        let io_raw = std::fs::read_to_string(proc_path.join("io")).unwrap_or_default();
        let io_read_bytes = Self::extract_io_field(&io_raw, "read_bytes:");
        let io_write_bytes = Self::extract_io_field(&io_raw, "write_bytes:");
        let io_read_syscalls = Self::extract_io_field(&io_raw, "syscr:");
        let io_write_syscalls = Self::extract_io_field(&io_raw, "syscw:");

        // ─── loginuid ────────────────────────────────────────
        let loginuid = std::fs::read_to_string(proc_path.join("loginuid"))
            .map(|s| sanitize_display(s.trim()).into_owned())
            .unwrap_or_else(|_| "N/A".into());

        // ─── cpuset ──────────────────────────────────────────
        let cpuset = std::fs::read_to_string(proc_path.join("cpuset"))
            .map(|s| sanitize_display(s.trim()).into_owned())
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
            memory_regions,
            shared_libraries,
        }
    }

    /// Collect detailed information for a single container.
    ///
    /// Looks up the container by ID in `containers`, reads its cgroup's
    /// limits and counters (memory, CPU, PIDs — v2 or v1) and lists its
    /// processes. Whatever cannot be read is left `None`.
    pub fn collect_container_detail(
        container_id: &str,
        containers: &[Container],
        processes: &[ProcessSnapshot],
    ) -> ContainerDetail {
        containers::collect_container_detail(container_id, containers, processes)
    }

    // ─── Parsing helpers for process detail ──────────────────────────

    // ─── Parsing helpers for process detail ──────────────────────────

    /// Extract a value from `/proc/PID/status` by field prefix.
    fn extract_status_field(status: &str, prefix: &str) -> String {
        status
            .lines()
            .find(|line| line.starts_with(prefix))
            // Multi-value fields (Uid:, Gid:) are tab-separated; tabs are
            // control characters and must not reach the terminal.
            .map(|line| {
                sanitize_string(
                    line[prefix.len()..]
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" "),
                )
            })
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
                        controllers: sanitize_display(parts[1]).into_owned(),
                        path: sanitize_display(parts[2]).into_owned(),
                    })
                } else {
                    None
                }
            })
            .collect()
    }

    /// Read namespace inode info from `/proc/PID/ns/`.
    fn collect_namespaces(proc_path: &std::path::Path, root_hint: &str) -> Vec<NamespaceEntry> {
        let ns_path = proc_path.join("ns");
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
                let link = std::fs::read_link(ns_path.join(name));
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
                    .map(|p| sanitize_display(&p.to_string_lossy()).into_owned())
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
    fn collect_smaps_rollup(proc_path: &std::path::Path, root_hint: &str) -> Vec<MemoryMapEntry> {
        let path = proc_path.join("smaps_rollup");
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

    /// Parse `/proc/PID/maps` to extract aggregated memory regions and shared
    /// libraries.
    ///
    /// Each line in `/proc/PID/maps` has the format:
    /// ```text
    /// address           perms offset  dev   inode   pathname
    /// 55f3c0000-55f3c2000 r--p 00000000 08:01 12345  /usr/bin/foo
    /// ```
    ///
    /// Regions are classified as:
    /// - `[heap]`, `[stack]`, `[vdso]`, `[vvar]`, `[vsyscall]` — special kernel
    ///   regions
    /// - File paths ending in `.so` or containing `.so.` — shared libraries
    /// - Other file-backed mappings — the binary itself or other mapped files
    /// - Anonymous (no pathname, no special tag) — anonymous mappings
    ///
    /// Returns `(memory_regions, shared_libraries)`.
    fn collect_memory_regions(
        proc_path: &std::path::Path,
    ) -> (Vec<MemoryRegion>, Vec<SharedLibrary>) {
        let path = proc_path.join("maps");
        match std::fs::read_to_string(&path) {
            Ok(content) => parse_memory_regions_from_str(&content),
            Err(_) => (Vec::new(), Vec::new()),
        }
    }

    /// Classify a pathname from `/proc/PID/maps` into a region type label.
    fn classify_maps_region(pathname: &str) -> String {
        match pathname {
            "[heap]" => "Heap".to_string(),
            "[stack]" => "Stack".to_string(),
            "[vdso]" => "[vdso]".to_string(),
            "[vvar]" | "[vvar_vclock]" => "[vvar]".to_string(),
            "[vsyscall]" => "[vsyscall]".to_string(),
            "" => "Anonymous".to_string(),
            p if Self::is_shared_library(p) => "Shared Libraries".to_string(),
            _ => "Mapped Files".to_string(),
        }
    }

    /// Check if a pathname looks like a shared library (`.so` suffix or
    /// contains `.so.`).
    fn is_shared_library(pathname: &str) -> bool {
        let name = pathname.rsplit('/').next().unwrap_or(pathname);
        name.ends_with(".so") || name.contains(".so.")
    }

    /// Count open file descriptors in `/proc/PID/fd/`.
    fn count_open_fds(proc_path: &std::path::Path) -> u32 {
        std::fs::read_dir(proc_path.join("fd"))
            .map(|entries| entries.count() as u32)
            .unwrap_or(0)
    }

    /// Extract the file descriptor limit from `/proc/PID/limits`.
    fn extract_fd_limit(proc_path: &std::path::Path) -> u64 {
        std::fs::read_to_string(proc_path.join("limits"))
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

    // ─── Pressure Stall Information (/proc/pressure/*) ──────────────────

    /// Parse `/proc/pressure/{cpu,memory,io}` into a [`PsiSnapshot`].
    ///
    /// Falls back to defaults if the files are unreadable (e.g., older kernels
    /// without PSI support).
    fn collect_pressure() -> PsiSnapshot {
        let cpu = Self::parse_psi_file("/proc/pressure/cpu");
        let memory = Self::parse_psi_file("/proc/pressure/memory");
        let io = Self::parse_psi_file("/proc/pressure/io");
        PsiSnapshot { cpu, memory, io }
    }

    /// Parse a single `/proc/pressure/*` file into a [`PsiResource`].
    ///
    /// Each file has one or two lines:
    /// ```text
    /// some avg10=1.00 avg60=0.99 avg300=0.94 total=81311029
    /// full avg10=0.00 avg60=0.00 avg300=0.00 total=0
    /// ```
    fn parse_psi_file(path: &str) -> PsiResource {
        let content = std::fs::read_to_string(path).unwrap_or_default();
        let mut resource = PsiResource::default();

        for line in content.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("some ") {
                resource.some = Self::parse_psi_line(rest);
            } else if let Some(rest) = trimmed.strip_prefix("full ") {
                resource.full = Some(Self::parse_psi_line(rest));
            }
        }

        resource
    }

    /// Parse the key=value pairs from a PSI line.
    ///
    /// Input: `avg10=1.00 avg60=0.99 avg300=0.94 total=81311029`
    fn parse_psi_line(s: &str) -> PsiLine {
        let mut line = PsiLine::default();
        for token in s.split_whitespace() {
            if let Some((key, val)) = token.split_once('=') {
                match key {
                    "avg10" => line.avg10 = val.parse().unwrap_or(0.0),
                    "avg60" => line.avg60 = val.parse().unwrap_or(0.0),
                    "avg300" => line.avg300 = val.parse().unwrap_or(0.0),
                    "total" => line.total_us = val.parse().unwrap_or(0),
                    _ => {}
                }
            }
        }
        line
    }

    // ─── Entropy pool (/proc/sys/kernel/random/) ────────────────────────

    /// Read the kernel entropy pool status.
    ///
    /// Returns `(entropy_avail, pool_size)` in bits.
    fn collect_entropy() -> (u32, u32) {
        let avail = std::fs::read_to_string("/proc/sys/kernel/random/entropy_avail")
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);
        let pool_size = std::fs::read_to_string("/proc/sys/kernel/random/poolsize")
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);
        (avail, pool_size)
    }
}

impl Default for SystemCollector {
    fn default() -> Self {
        Self::new()
    }
}

// ─── Decoupled parsers (testable without filesystem) ───────────────────

/// What to show instead of a `/proc` value that could not be read: the
/// root hint only when permissions were the problem.
fn unreadable(error: &std::io::Error) -> String {
    match error.kind() {
        std::io::ErrorKind::PermissionDenied => "(not visible without root)".to_string(),
        _ => "(not available)".to_string(),
    }
}

/// Whether a `/proc` entry is a kernel thread, and the process (thread
/// group) it belongs to: `(is_kernel_thread, tgid)`. `parent` is what
/// sysinfo reports as parent — for a thread, the process owning it.
fn task_identity(
    pid: u32,
    thread_kind: Option<sysinfo::ThreadKind>,
    parent: Option<u32>,
) -> (bool, u32) {
    match thread_kind {
        // sysinfo reads the PF_KTHREAD flag; PIDs say nothing in a PID
        // namespace, where PID 2 can be any process.
        Some(sysinfo::ThreadKind::Kernel) => (true, pid),
        Some(sysinfo::ThreadKind::Userland) => (false, parent.unwrap_or(pid)),
        None => (false, pid),
    }
}

/// What sysinfo refreshes per process: no environment, working directory
/// or root, which nothing shows; command line, executable and user only
/// once per process.
fn process_refresh_kind() -> ProcessRefreshKind {
    ProcessRefreshKind::nothing()
        .with_cpu()
        .with_memory()
        .with_disk_usage()
        .with_user(UpdateKind::OnlyIfNotSet)
        .with_cmd(UpdateKind::OnlyIfNotSet)
        .with_exe(UpdateKind::OnlyIfNotSet)
        .with_tasks()
}

/// User names by UID.
///
/// Looking a name up is a hash lookup instead of a scan of all users per
/// process; UIDs not found make the list be reloaded, at most every
/// [`Self::RELOAD_INTERVAL`], so users created after startup get a name.
struct UserNames {
    names: std::collections::HashMap<u32, String>,
    /// Whether a lookup failed since the last reload.
    missed: std::cell::Cell<bool>,
    loaded_at: std::time::Instant,
}

impl UserNames {
    const RELOAD_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60);

    fn new() -> Self {
        Self {
            names: Self::load(),
            missed: std::cell::Cell::new(false),
            loaded_at: std::time::Instant::now(),
        }
    }

    fn load() -> std::collections::HashMap<u32, String> {
        Users::new_with_refreshed_list()
            .iter()
            .map(|user| (**user.id(), sanitize_display(user.name()).into_owned()))
            .collect()
    }

    /// The name of `uid`, if known.
    fn name(&self, uid: u32) -> Option<String> {
        let name = self.names.get(&uid).cloned();
        if name.is_none() {
            self.missed.set(true);
        }
        name
    }

    fn missed_any(&self) -> bool {
        self.missed.get()
    }

    /// Reload the user list if the last load is old enough.
    fn reload_if_due(&mut self) {
        if self.loaded_at.elapsed() >= Self::RELOAD_INTERVAL {
            self.names = Self::load();
            self.loaded_at = std::time::Instant::now();
            self.missed.set(false);
        }
    }
}

/// Our name for a sysinfo process status.
fn process_state(status: sysinfo::ProcessStatus) -> ProcessState {
    match status {
        sysinfo::ProcessStatus::Run => ProcessState::Running,
        sysinfo::ProcessStatus::Sleep => ProcessState::Sleeping,
        sysinfo::ProcessStatus::UninterruptibleDiskSleep => ProcessState::DiskSleep,
        sysinfo::ProcessStatus::Stop => ProcessState::Stopped,
        sysinfo::ProcessStatus::Tracing => ProcessState::TracingStop,
        sysinfo::ProcessStatus::Zombie => ProcessState::Zombie,
        sysinfo::ProcessStatus::Idle => ProcessState::Idle,
        sysinfo::ProcessStatus::Dead => ProcessState::Dead,
        _ => ProcessState::Unknown,
    }
}

/// Whether the package was throttled since the previous reading of its
/// throttle event counter (`previous`, `None` before the first reading).
fn throttle_active(previous: Option<u64>, now: u64) -> bool {
    previous.is_some_and(|previous| now > previous)
}

/// Parse `/proc/stat` content into global and per-core CPU times.
fn parse_proc_stat_from_str(content: &str) -> (CpuTimes, Vec<CpuTimes>) {
    let mut global = CpuTimes::default();
    let mut per_core = Vec::new();

    for line in content.lines() {
        if !line.starts_with("cpu") {
            continue;
        }
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 8 {
            continue;
        }

        let parse =
            |idx: usize| -> u64 { fields.get(idx).and_then(|v| v.parse().ok()).unwrap_or(0) };

        let user = parse(1);
        let nice = parse(2);
        let system = parse(3);
        let idle_val = parse(4);
        let iowait = parse(5);
        let irq = parse(6);
        let softirq = parse(7);
        let steal = if fields.len() > 8 { parse(8) } else { 0 };

        let usr = user + nice;
        let sys = system + irq + softirq;
        let total = usr + sys + idle_val + iowait + steal;

        let times = CpuTimes {
            user: usr,
            system: sys,
            idle: idle_val,
            iowait,
            steal,
            total,
        };

        if fields[0] == "cpu" {
            global = times;
        } else {
            per_core.push(times);
        }
    }

    (global, per_core)
}

/// Parse `/proc/meminfo` content into `(free_bytes, cached_bytes, buffers_bytes, shared_bytes)`.
fn parse_proc_meminfo_from_str(content: &str) -> (u64, u64, u64, u64) {
    let mut mem_free: u64 = 0;
    let mut cached: u64 = 0;
    let mut buffers: u64 = 0;
    let mut shmem: u64 = 0;

    for line in content.lines() {
        let mut parts = line.split_whitespace();
        let Some(key) = parts.next() else { continue };
        let Some(val_str) = parts.next() else {
            continue;
        };
        let Ok(val_kb) = val_str.parse::<u64>() else {
            continue;
        };
        match key {
            "MemFree:" => mem_free = val_kb * 1024,
            "Cached:" => cached = val_kb * 1024,
            "Buffers:" => buffers = val_kb * 1024,
            "Shmem:" => shmem = val_kb * 1024,
            _ => {}
        }
    }

    (mem_free, cached, buffers, shmem)
}

/// Parse `/proc/swaps` content into `(zram_total_bytes, zram_used_bytes)`.
fn parse_proc_swaps_from_str(content: &str) -> (u64, u64) {
    let mut zram_total: u64 = 0;
    let mut zram_used: u64 = 0;

    for line in content.lines().skip(1) {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 4 {
            continue;
        }
        let filename = parts[0];
        let Ok(size_kb) = parts[2].parse::<u64>() else {
            continue;
        };
        let Ok(used_kb) = parts[3].parse::<u64>() else {
            continue;
        };
        if filename.starts_with("/dev/zram") {
            zram_total += size_kb * 1024;
            zram_used += used_kb * 1024;
        }
    }

    (zram_total, zram_used)
}

/// Parse `/proc/net/dev` content into `interface → (rx_drops, tx_drops)`.
fn parse_proc_net_dev_from_str(content: &str) -> std::collections::HashMap<String, (u64, u64)> {
    let mut map = std::collections::HashMap::new();
    for line in content.lines().skip(2) {
        let Some((iface, rest)) = line.split_once(':') else {
            continue;
        };
        let iface = iface.trim().to_string();
        let fields: Vec<u64> = rest
            .split_whitespace()
            .filter_map(|v| v.parse().ok())
            .collect();
        if fields.len() >= 12 {
            map.insert(iface, (fields[3], fields[11]));
        }
    }
    map
}

/// Aggregate the lines of a `/proc/PID/maps` file into memory regions and
/// shared libraries. See [`SystemCollector::collect_memory_regions`].
fn parse_memory_regions_from_str(content: &str) -> (Vec<MemoryRegion>, Vec<SharedLibrary>) {
    // Accumulators: region_type -> (total_bytes, count)
    let mut regions: std::collections::HashMap<String, (u64, u32)> =
        std::collections::HashMap::new();
    // lib_path -> (total_bytes, segment_count)
    let mut libs: std::collections::HashMap<String, (u64, u32)> = std::collections::HashMap::new();

    for line in content.lines() {
        // Parse address range (first field: "start-end")
        let Some(addr_range) = line.split_whitespace().next() else {
            continue;
        };
        let Some((start_hex, end_hex)) = addr_range.split_once('-') else {
            continue;
        };
        let Ok(start) = u64::from_str_radix(start_hex, 16) else {
            continue;
        };
        let Ok(end) = u64::from_str_radix(end_hex, 16) else {
            continue;
        };
        let size = end.saturating_sub(start);

        // Extract pathname (everything after the 5th field, trimmed)
        let parts: Vec<&str> = line.splitn(6, char::is_whitespace).collect();
        let pathname = parts
            .get(5)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or("");

        let region_type = SystemCollector::classify_maps_region(pathname);

        let entry = regions.entry(region_type).or_insert((0, 0));
        entry.0 += size;
        entry.1 += 1;

        // Track shared libraries separately
        if SystemCollector::is_shared_library(pathname) {
            let lib_entry = libs
                .entry(sanitize_display(pathname).into_owned())
                .or_insert((0, 0));
            lib_entry.0 += size;
            lib_entry.1 += 1;
        }
    }

    // Convert to sorted vectors
    let mut memory_regions: Vec<MemoryRegion> = regions
        .into_iter()
        .map(|(region_type, (size_bytes, count))| MemoryRegion {
            region_type,
            size_bytes,
            count,
        })
        .collect();
    // Sort by size descending for display
    memory_regions.sort_by_key(|region| std::cmp::Reverse(region.size_bytes));

    let mut shared_libraries: Vec<SharedLibrary> = libs
        .into_iter()
        .map(|(path, (size_bytes, segments))| SharedLibrary {
            path,
            size_bytes,
            segments,
        })
        .collect();
    // Sort by size descending
    shared_libraries.sort_by_key(|lib| std::cmp::Reverse(lib.size_bytes));

    (memory_regions, shared_libraries)
}

/// The fields raptop needs from `/proc/<pid>/status`.
#[derive(Debug, Default, PartialEq)]
struct ProcStatus {
    /// The current program name (`comm`), as the kernel escapes it.
    name: String,
    /// Swapped-out memory in bytes.
    swap_bytes: u64,
}

/// Parse a `/proc/<pid>/status` body; a field missing from the text is empty
/// or `0`.
fn parse_proc_status(content: &str) -> ProcStatus {
    let mut status = ProcStatus::default();
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("Name:") {
            status.name = rest.trim_start_matches('\t').to_string();
        } else if let Some(rest) = line.strip_prefix("VmSwap:") {
            // Value is in kB: "VmSwap:       128 kB"
            if let Some(kb_str) = rest.trim().strip_suffix(" kB") {
                status.swap_bytes = kb_str.trim().parse::<u64>().unwrap_or(0) * 1024;
            }
        }
    }
    status
}

/// Parse hex-encoded IP:port from `/proc/net/tcp` format.
fn parse_hex_addr_from_str(hex: &str, proto: NetProtocol) -> (String, u16) {
    if let Some((addr_hex, port_hex)) = hex.split_once(':') {
        let port = u16::from_str_radix(port_hex, 16).unwrap_or(0);
        let addr = match proto {
            NetProtocol::Tcp | NetProtocol::Udp => {
                if let Ok(n) = u32::from_str_radix(addr_hex, 16) {
                    // The kernel prints the address as a host-order word,
                    // so its memory layout is the native byte order.
                    let bytes = n.to_ne_bytes();
                    format!("{}.{}.{}.{}", bytes[0], bytes[1], bytes[2], bytes[3])
                } else {
                    addr_hex.to_string()
                }
            }
            NetProtocol::Tcp6 | NetProtocol::Udp6 => {
                // /proc stores the address as four 32-bit words in host byte
                // order. Rebuild the 16 raw bytes and let `Ipv6Addr` render
                // them — its Display is RFC 5952 (zero compression, and
                // v4-mapped addresses printed as `::ffff:a.b.c.d`).
                let mut octets = [0u8; 16];
                let mut parsed_words = 0;
                if addr_hex.len() == 32 {
                    for word in 0..4 {
                        let group = &addr_hex[word * 8..(word + 1) * 8];
                        let Ok(n) = u32::from_str_radix(group, 16) else {
                            break;
                        };
                        octets[word * 4..(word + 1) * 4].copy_from_slice(&n.to_ne_bytes());
                        parsed_words += 1;
                    }
                }

                if parsed_words == 4 {
                    let addr = std::net::Ipv6Addr::from(octets);
                    // A v4-mapped socket is really an IPv4 endpoint — show it as one.
                    match addr.to_ipv4_mapped() {
                        Some(v4) => v4.to_string(),
                        None => addr.to_string(),
                    }
                } else {
                    addr_hex.to_string()
                }
            }
        };
        (addr, port)
    } else {
        (hex.to_string(), 0)
    }
}

/// Parse a single line from `/proc/net/tcp` or similar.
fn parse_proc_net_line_from_str(
    line: &str,
    proto: NetProtocol,
    inode_map: &std::collections::HashMap<u64, (u32, String)>,
) -> Option<NetConnection> {
    let fields: Vec<&str> = line.split_whitespace().collect();
    if fields.len() < 10 {
        return None;
    }

    let local = fields[1];
    let remote = fields[2];
    let state_hex = fields[3];
    let queue = fields[4];
    let inode: u64 = fields[9].parse().unwrap_or(0);

    let (local_addr, local_port) = parse_hex_addr_from_str(local, proto);
    let (remote_addr, remote_port) = parse_hex_addr_from_str(remote, proto);

    let state = match proto {
        NetProtocol::Udp | NetProtocol::Udp6 => NetState::Stateless,
        _ => NetState::from_hex(state_hex),
    };

    let (tx_queue, rx_queue) = if let Some((tx, rx)) = queue.split_once(':') {
        (
            u64::from_str_radix(tx, 16).unwrap_or(0),
            u64::from_str_radix(rx, 16).unwrap_or(0),
        )
    } else {
        (0, 0)
    };

    let (pid, process_name) = inode_map
        .get(&inode)
        .map(|(p, n)| (Some(*p), Some(sanitize_display(n).into_owned())))
        .unwrap_or((None, None));

    Some(NetConnection {
        protocol: proto,
        local_addr,
        local_port,
        remote_addr,
        remote_port,
        state,
        pid,
        process_name,
        inode,
        rx_queue,
        tx_queue,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_collector_docker_socket_is_configurable() {
        let mut collector = SystemCollector::new();
        assert_eq!(
            collector.docker_socket(),
            std::path::Path::new(DEFAULT_DOCKER_SOCKET)
        );
        collector.set_docker_socket("/srv/docker.sock");
        assert_eq!(
            collector.docker_socket(),
            std::path::Path::new("/srv/docker.sock")
        );
    }

    #[test]
    fn test_collector_refresh_produces_valid_snapshot() {
        // Only what holds on any Linux box, CI containers included.
        let mut collector = SystemCollector::new();
        let snapshot = collector.refresh();

        assert!(!snapshot.cpu.cores.is_empty(), "/proc/stat lists a CPU");
        assert_eq!(
            snapshot.cpu.cores.len(),
            snapshot.system_info.logical_cpu_count
        );
        assert!((0.0..=100.0).contains(&snapshot.cpu.global_usage_percent));

        let memory = &snapshot.memory;
        assert!(memory.total_bytes > 0, "/proc/meminfo has MemTotal");
        assert!(memory.used_bytes <= memory.total_bytes);
        assert!(memory.available_bytes <= memory.total_bytes);

        let me = std::process::id();
        let this = snapshot
            .processes
            .iter()
            .find(|p| p.pid == me)
            .expect("the test process lists itself");
        assert!(!this.is_kernel_thread);
        assert!(this.memory_bytes > 0);

        assert!(snapshot.uptime_secs > 0);
        for disk in &snapshot.disks {
            assert!(disk.free_bytes >= disk.available_bytes, "{disk:?}");
            assert!(disk.total_bytes >= disk.free_bytes, "{disk:?}");
        }
    }

    #[test]
    fn test_connections_are_only_listed_when_wanted() {
        let mut collector = SystemCollector::new();
        collector.set_collect_connections(false);
        assert!(collector.refresh().connections.is_empty());
    }

    #[test]
    fn test_snapshot_is_serializable() {
        let mut collector = SystemCollector::new();
        let snapshot = collector.refresh();
        let json = serde_json::to_string(&snapshot);
        assert!(json.is_ok());
    }

    #[test]
    fn test_classify_maps_region_heap() {
        assert_eq!(SystemCollector::classify_maps_region("[heap]"), "Heap");
    }

    #[test]
    fn test_classify_maps_region_stack() {
        assert_eq!(SystemCollector::classify_maps_region("[stack]"), "Stack");
    }

    #[test]
    fn test_classify_maps_region_vdso() {
        assert_eq!(SystemCollector::classify_maps_region("[vdso]"), "[vdso]");
    }

    #[test]
    fn test_classify_maps_region_vvar_variants() {
        assert_eq!(SystemCollector::classify_maps_region("[vvar]"), "[vvar]");
        assert_eq!(
            SystemCollector::classify_maps_region("[vvar_vclock]"),
            "[vvar]"
        );
    }

    #[test]
    fn test_classify_maps_region_anonymous() {
        assert_eq!(SystemCollector::classify_maps_region(""), "Anonymous");
    }

    #[test]
    fn test_classify_maps_region_shared_library() {
        assert_eq!(
            SystemCollector::classify_maps_region("/usr/lib/libc.so.6"),
            "Shared Libraries"
        );
        assert_eq!(
            SystemCollector::classify_maps_region("/lib/libm.so"),
            "Shared Libraries"
        );
    }

    #[test]
    fn test_classify_maps_region_mapped_file() {
        assert_eq!(
            SystemCollector::classify_maps_region("/usr/bin/bash"),
            "Mapped Files"
        );
    }

    #[test]
    fn test_is_shared_library_so_suffix() {
        assert!(SystemCollector::is_shared_library("/usr/lib/libm.so"));
    }

    #[test]
    fn test_is_shared_library_versioned() {
        assert!(SystemCollector::is_shared_library("/usr/lib/libc.so.6"));
        assert!(SystemCollector::is_shared_library(
            "/lib/x86_64-linux-gnu/libpthread.so.0"
        ));
    }

    #[test]
    fn test_is_shared_library_not_library() {
        assert!(!SystemCollector::is_shared_library("/usr/bin/bash"));
        assert!(!SystemCollector::is_shared_library("[heap]"));
        assert!(!SystemCollector::is_shared_library(""));
    }

    // ─── Decoupled parser tests ──────────────────────────────────────

    #[test]
    fn test_process_detail_shows_non_utf8_cmdline_and_environ() {
        let proc_root = tempfile::tempdir().expect("tempdir");
        let dir = proc_root.path().join("42");
        std::fs::create_dir_all(&dir).expect("mkdir");
        // Latin-1 "café" — any bytes are allowed in argv and the environment.
        std::fs::write(dir.join("cmdline"), b"/usr/bin/caf\xe9\0--now\0").expect("write");
        std::fs::write(dir.join("environ"), b"LANG=C\0NAME=caf\xe9\0").expect("write");

        let detail = SystemCollector::process_detail_at(proc_root.path(), 42);
        assert_eq!(detail.cmdline, "/usr/bin/caf\u{fffd} --now");
        assert_eq!(detail.environ, vec!["LANG=C", "NAME=caf\u{fffd}"]);
        // A file that is simply not there is not a permission problem.
        assert_ne!(detail.cwd, "(not visible without root)");
    }

    #[test]
    fn test_task_identity_tells_kernel_threads_by_their_flag() {
        use sysinfo::ThreadKind;
        // A kernel thread is one by its PF_KTHREAD flag, whatever its PIDs.
        assert_eq!(
            task_identity(97, Some(ThreadKind::Kernel), Some(2)),
            (true, 97)
        );
        // In a PID namespace (a container), PID 2 and its children are
        // ordinary processes.
        assert_eq!(task_identity(2, None, Some(1)), (false, 2));
        assert_eq!(task_identity(5, None, Some(2)), (false, 5));
        // A user thread belongs to the process sysinfo lists as its parent.
        assert_eq!(
            task_identity(1240, Some(ThreadKind::Userland), Some(1234)),
            (false, 1234)
        );
    }

    #[test]
    fn test_process_state_knows_disk_sleep_and_tracing_stop() {
        assert_eq!(
            process_state(sysinfo::ProcessStatus::UninterruptibleDiskSleep).letter(),
            'D'
        );
        assert_eq!(process_state(sysinfo::ProcessStatus::Tracing).letter(), 't');
        assert_eq!(process_state(sysinfo::ProcessStatus::Stop).letter(), 'T');
    }

    #[test]
    fn test_throttle_active_counts_the_first_ever_event() {
        // The counter is cumulative since boot: 0 → 1 is a throttle event.
        assert!(throttle_active(Some(0), 1));
        assert!(throttle_active(Some(41), 42));
        assert!(!throttle_active(Some(42), 42));
        // Before the first reading the count since boot says nothing new.
        assert!(!throttle_active(None, 42));
    }

    #[test]
    fn test_parse_proc_stat_basic() {
        let input = "\
cpu  10000 500 3000 80000 200 100 50 30 0 0
cpu0 5000 250 1500 40000 100 50 25 15 0 0
cpu1 5000 250 1500 40000 100 50 25 15 0 0
intr 1234567
";
        let (global, per_core) = parse_proc_stat_from_str(input);
        assert_eq!(per_core.len(), 2);
        // global: user=10000+500=10500, system=3000+100+50=3150
        assert_eq!(global.user, 10500);
        assert_eq!(global.system, 3150);
        assert_eq!(global.idle, 80000);
        assert_eq!(global.iowait, 200);
        assert_eq!(global.steal, 30);
        assert_eq!(global.total, 10500 + 3150 + 80000 + 200 + 30);
    }

    #[test]
    fn test_parse_proc_stat_no_steal_field() {
        // Older kernels may only have 7 fields after "cpu"
        let input = "cpu  1000 0 500 5000 10 20 30\n";
        let (global, _) = parse_proc_stat_from_str(input);
        assert_eq!(global.steal, 0);
        assert_eq!(global.user, 1000);
        assert_eq!(global.system, 550); // 500+20+30
    }

    #[test]
    fn test_parse_proc_stat_empty() {
        let (global, per_core) = parse_proc_stat_from_str("");
        assert_eq!(global.total, 0);
        assert!(per_core.is_empty());
    }

    #[test]
    fn test_parse_proc_stat_skips_non_cpu_lines() {
        let input = "\
cpu  100 0 50 500 0 0 0 0 0 0
processes 12345
procs_running 2
cpu0 50 0 25 250 0 0 0 0 0 0
";
        let (_, per_core) = parse_proc_stat_from_str(input);
        assert_eq!(per_core.len(), 1);
    }

    #[test]
    fn test_parse_proc_meminfo_basic() {
        let input = "\
MemTotal:       16384000 kB
MemFree:         2048000 kB
MemAvailable:    8192000 kB
Buffers:          512000 kB
Cached:          4096000 kB
SwapCached:            0 kB
Shmem:            256000 kB
";
        let (free, cached, buffers, shmem) = parse_proc_meminfo_from_str(input);
        assert_eq!(free, 2_048_000 * 1024);
        assert_eq!(cached, 4_096_000 * 1024);
        assert_eq!(buffers, 512_000 * 1024);
        assert_eq!(shmem, 256_000 * 1024);
    }

    #[test]
    fn test_parse_proc_meminfo_empty() {
        let (free, cached, buffers, shmem) = parse_proc_meminfo_from_str("");
        assert_eq!(free, 0);
        assert_eq!(cached, 0);
        assert_eq!(buffers, 0);
        assert_eq!(shmem, 0);
    }

    #[test]
    fn test_parse_proc_meminfo_partial() {
        let input = "MemFree:  1024 kB\n";
        let (free, cached, _, _) = parse_proc_meminfo_from_str(input);
        assert_eq!(free, 1024 * 1024);
        assert_eq!(cached, 0);
    }

    #[test]
    fn test_parse_proc_swaps_zram() {
        let input = "\
Filename                Type        Size       Used    Priority
/dev/zram0              partition   4194304    1048576 100
/dev/sda5               partition   8388608    0       -2
";
        let (total, used) = parse_proc_swaps_from_str(input);
        assert_eq!(total, 4_194_304 * 1024);
        assert_eq!(used, 1_048_576 * 1024);
    }

    #[test]
    fn test_parse_proc_swaps_multiple_zram() {
        let input = "\
Filename                Type        Size     Used    Priority
/dev/zram0              partition   2097152  524288  100
/dev/zram1              partition   2097152  262144  100
";
        let (total, used) = parse_proc_swaps_from_str(input);
        assert_eq!(total, (2_097_152 + 2_097_152) * 1024);
        assert_eq!(used, (524_288 + 262_144) * 1024);
    }

    #[test]
    fn test_parse_proc_swaps_no_zram() {
        let input = "\
Filename                Type        Size       Used    Priority
/dev/sda5               partition   8388608    512000  -2
";
        let (total, used) = parse_proc_swaps_from_str(input);
        assert_eq!(total, 0);
        assert_eq!(used, 0);
    }

    #[test]
    fn test_parse_proc_swaps_empty() {
        let (total, used) = parse_proc_swaps_from_str("");
        assert_eq!(total, 0);
        assert_eq!(used, 0);
    }

    #[test]
    fn test_parse_proc_net_dev_basic() {
        let input = "\
Inter-|   Receive                                                |  Transmit
 face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop
    lo: 1000 10 0 0 0 0 0 0 1000 10 0 0 0 0 0 0
  eth0: 500000 1000 5 3 0 0 0 0 200000 800 2 1 0 0 0 0
";
        let map = parse_proc_net_dev_from_str(input);
        assert_eq!(map.get("lo"), Some(&(0, 0)));
        assert_eq!(map.get("eth0"), Some(&(3, 1))); // rx_drop=3, tx_drop=1
    }

    #[test]
    fn test_parse_proc_net_dev_empty() {
        let map = parse_proc_net_dev_from_str("");
        assert!(map.is_empty());
    }

    /// How the kernel prints an IPv4 address in `/proc/net/tcp`: its bytes
    /// read as one host-order word.
    fn proc_ipv4(octets: [u8; 4]) -> String {
        format!("{:08X}", u32::from_ne_bytes(octets))
    }

    #[test]
    fn test_parse_hex_addr_ipv4_in_host_byte_order() {
        // Little- and big-endian kernels print 127.0.0.1 differently
        // (0100007F vs 7F000001); either way it must come out right.
        let hex = format!("{}:0050", proc_ipv4([192, 168, 1, 20]));
        let (addr, port) = parse_hex_addr_from_str(&hex, NetProtocol::Tcp);
        assert_eq!(addr, "192.168.1.20");
        assert_eq!(port, 80);
    }

    #[test]
    #[cfg(target_endian = "little")]
    fn test_parse_hex_addr_ipv4() {
        // 127.0.0.1:8080 = 0100007F:1F90
        let (addr, port) = parse_hex_addr_from_str("0100007F:1F90", NetProtocol::Tcp);
        assert_eq!(addr, "127.0.0.1");
        assert_eq!(port, 8080);
    }

    #[test]
    fn test_parse_proc_status_reads_name_and_swap() {
        let body = "Name:\tjava\nUmask:\t0022\nState:\tS (sleeping)\nTgid:\t691305\n\
                    Ngid:\t0\nPid:\t691321\nPPid:\t1\nThreads:\t200\nVmSwap:\t  1024 kB\n";
        let status = parse_proc_status(body);
        assert_eq!(status.name, "java");
        assert_eq!(status.swap_bytes, 1024 * 1024);
    }

    #[test]
    fn test_parse_proc_status_keeps_spaces_in_the_name() {
        let status = parse_proc_status("Name:\tWeb Content\nVmSwap:\t0 kB\n");
        assert_eq!(status.name, "Web Content");
    }

    #[test]
    fn test_parse_proc_status_missing_fields_are_empty() {
        let status = parse_proc_status("State:\tS (sleeping)\n");
        assert_eq!(status, ProcStatus::default());
    }

    #[test]
    fn test_parse_hex_addr_ipv4_any() {
        // 0.0.0.0:22 = 00000000:0016
        let (addr, port) = parse_hex_addr_from_str("00000000:0016", NetProtocol::Tcp);
        assert_eq!(addr, "0.0.0.0");
        assert_eq!(port, 22);
    }

    #[test]
    #[cfg(target_endian = "little")] // fixture as a little-endian kernel prints it
    fn test_parse_hex_addr_ipv6_loopback() {
        // ::1 in /proc/net/tcp6 format
        let (addr, port) =
            parse_hex_addr_from_str("00000000000000000000000001000000:0050", NetProtocol::Tcp6);
        assert_eq!(port, 80);
        // IPv6 loopback — format depends on byte ordering
        assert!(addr.contains(':'));
    }

    #[test]
    #[cfg(target_endian = "little")] // fixture as a little-endian kernel prints it
    fn test_parse_hex_addr_ipv6_compressed() {
        // ::1 must render RFC 5952 style, not as eight zero-padded groups.
        let (addr, _) =
            parse_hex_addr_from_str("00000000000000000000000001000000:0050", NetProtocol::Tcp6);
        assert_eq!(addr, "::1");
    }

    #[test]
    fn test_parse_hex_addr_ipv6_unspecified() {
        let (addr, port) =
            parse_hex_addr_from_str("00000000000000000000000000000000:1F90", NetProtocol::Tcp6);
        assert_eq!(addr, "::");
        assert_eq!(port, 8080);
    }

    #[test]
    #[cfg(target_endian = "little")] // fixture as a little-endian kernel prints it
    fn test_parse_hex_addr_ipv6_mapped_v4_shown_as_v4() {
        // ::ffff:127.0.0.1 — a v4-mapped socket should read as the v4 address.
        let (addr, _) =
            parse_hex_addr_from_str("0000000000000000FFFF00000100007F:0050", NetProtocol::Tcp6);
        assert_eq!(addr, "127.0.0.1");
    }

    #[test]
    fn test_parse_hex_addr_no_colon() {
        let (addr, port) = parse_hex_addr_from_str("malformed", NetProtocol::Tcp);
        assert_eq!(addr, "malformed");
        assert_eq!(port, 0);
    }

    #[test]
    fn test_parse_hex_addr_ipv6_short() {
        // Non-standard length should fall back to raw string
        let (addr, port) = parse_hex_addr_from_str("ABCD:1234", NetProtocol::Tcp6);
        assert_eq!(addr, "ABCD");
        assert_eq!(port, 0x1234);
    }

    #[test]
    #[cfg(target_endian = "little")] // fixture as a little-endian kernel prints it
    fn test_parse_proc_net_line_tcp() {
        let line = "   0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000   1000        0 12345 1 0000000000000000 100 0 0 10 0";
        let inode_map = std::collections::HashMap::from([(12345u64, (42u32, "myapp".to_string()))]);
        let conn =
            parse_proc_net_line_from_str(line, NetProtocol::Tcp, &inode_map).expect("should parse");
        assert_eq!(conn.local_addr, "127.0.0.1");
        assert_eq!(conn.local_port, 8080);
        assert_eq!(conn.remote_addr, "0.0.0.0");
        assert_eq!(conn.remote_port, 0);
        assert_eq!(conn.state, NetState::Listen);
        assert_eq!(conn.pid, Some(42));
        assert_eq!(conn.process_name, Some("myapp".to_string()));
        assert_eq!(conn.inode, 12345);
    }

    #[test]
    fn test_parse_proc_net_line_udp_stateless() {
        let line = "   0: 00000000:0035 00000000:0000 07 00000000:00000000 00:00000000 00000000     0        0 99999 2 0000000000000000 0";
        let inode_map = std::collections::HashMap::new();
        let conn =
            parse_proc_net_line_from_str(line, NetProtocol::Udp, &inode_map).expect("should parse");
        assert_eq!(conn.state, NetState::Stateless);
        assert_eq!(conn.local_port, 53); // DNS
    }

    #[test]
    fn test_parse_proc_net_line_too_short() {
        let line = "  0: foo bar";
        let inode_map = std::collections::HashMap::new();
        assert!(parse_proc_net_line_from_str(line, NetProtocol::Tcp, &inode_map).is_none());
    }

    #[test]
    fn test_parse_proc_net_line_queue_parsing() {
        let line = "   0: 0100007F:0050 0100007F:C000 01 0000000A:00000014 00:00000000 00000000  1000        0 55555 1 0000000000000000 100 0 0 10 0";
        let inode_map = std::collections::HashMap::new();
        let conn =
            parse_proc_net_line_from_str(line, NetProtocol::Tcp, &inode_map).expect("should parse");
        assert_eq!(conn.tx_queue, 10); // 0x0A
        assert_eq!(conn.rx_queue, 20); // 0x14
    }

    #[test]
    fn test_parse_cgroups_sanitizes_path() {
        let entries = SystemCollector::parse_cgroups("0::/user.slice/\x1b]0;x\x07.scope\n");
        assert_eq!(entries[0].path, "/user.slice/?]0;x?.scope");
    }

    #[test]
    fn test_parse_memory_regions_sanitizes_library_path() {
        let maps = "7f0000000000-7f0000001000 r-xp 00000000 08:01 1 /lib/\x1b]0;x\x07.so\n";
        let (_, libs) = parse_memory_regions_from_str(maps);
        assert_eq!(libs[0].path, "/lib/?]0;x?.so");
    }

    #[test]
    fn test_parse_proc_net_line_sanitizes_process_name() {
        let mut inode_map = std::collections::HashMap::new();
        inode_map.insert(12345_u64, (42_u32, "\x1b]0;x\x07".to_string()));
        let line = "   0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 12345 1 0000000000000000 100 0 0 10 0";
        let conn =
            parse_proc_net_line_from_str(line, NetProtocol::Tcp, &inode_map).expect("should parse");
        assert_eq!(conn.process_name.as_deref(), Some("?]0;x?"));
    }
}
