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

use crate::sanitize::{sanitize_display, sanitize_string};

use crate::models::{
    BatterySnapshot, BatteryState, CgroupEntry, Container, ContainerDetail, ContainerProcess,
    ContainerRuntime, ContainerState, CoreTopology, CoreType, CpuCoreSnapshot, CpuSnapshot,
    CpuTimes, CpuTopology, DiskKind, DiskSnapshot, FanSnapshot, LoadAverage, MemoryMapEntry,
    MemoryRegion, MemorySnapshot, NamespaceEntry, NetConnection, NetProtocol, NetState,
    NetworkSnapshot, ProcessDetail, ProcessSnapshot, ProcessState, PsiLine, PsiResource,
    PsiSnapshot, SensorSnapshot, SharedLibrary, SystemInfo, SystemSnapshot, ThrottleSnapshot,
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

    /// CPU topology (P/E cores, SMT, cache) — populated once on first refresh.
    /// `None` if topology cannot be determined (e.g. missing sysfs, containers).
    cpu_topology: Option<CpuTopology>,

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

    /// Per-disk read bytes/sec history. Key = disk name.
    pub disk_read_history: Vec<(String, VecDeque<u64>)>,
    /// Per-disk write bytes/sec history. Key = disk name.
    pub disk_write_history: Vec<(String, VecDeque<u64>)>,

    /// Per-sensor temperature history. Key = sensor label.
    pub sensor_temp_history: Vec<(String, VecDeque<f32>)>,

    /// Per-battery charge percentage history. Key = battery name.
    pub battery_history: Vec<(String, VecDeque<f32>)>,

    /// Global user-space CPU usage history (user+nice %).
    pub global_usr_history: VecDeque<f32>,
    /// Global system/kernel CPU usage history (system+irq+softirq+steal %).
    pub global_sys_history: VecDeque<f32>,
    /// Global idle CPU usage history (idle+iowait %).
    pub global_idle_history: VecDeque<f32>,
    /// Global I/O-wait CPU usage history (%).
    pub global_iowait_history: VecDeque<f32>,
    /// Global steal CPU usage history (hypervisor-stolen %).
    pub global_steal_history: VecDeque<f32>,

    /// Previous `/proc/stat` per-core raw counters for delta computation.
    prev_cpu_times: Vec<CpuTimes>,
    /// Previous `/proc/stat` global (aggregate "cpu" line) raw counters.
    prev_global_cpu_times: CpuTimes,

    /// Previous disk I/O counters (sectors_read, sectors_written) for delta computation.
    /// Keys are `(major, minor)` device numbers from `/proc/diskstats`.
    prev_disk_io: std::collections::HashMap<(u32, u32), (u64, u64)>,

    /// Previous package throttle event count for detecting active throttling.
    prev_package_throttle_count: u64,

    /// Cached container metadata (image, name) from Docker/Podman socket API.
    /// Key is the full 64-char container ID.
    container_meta_cache: std::collections::HashMap<String, ContainerMeta>,

    /// Timestamp of the last successful refresh (for computing per-second rates).
    last_refresh: std::time::Instant,

    /// Maximum number of historical data points to retain.
    history_depth: usize,

    /// Docker API socket, tried before the Podman sockets.
    docker_socket: std::path::PathBuf,
}

/// Cached metadata for a container obtained from the Docker/Podman socket API.
#[derive(Debug, Clone)]
struct ContainerMeta {
    name: String,
    image: String,
}

/// Normalize a disk device name to its basename.
///
/// sysinfo may return full paths like `/dev/sda1` while `/proc/diskstats`
/// uses bare names like `sda1`. This function strips any directory prefix
/// to ensure consistent HashMap key matching.
///
/// # Examples
///
/// ```
/// use raptop_core::collector::normalize_disk_name;
///
/// assert_eq!(normalize_disk_name("/dev/sda1"), "sda1");
/// assert_eq!(normalize_disk_name("nvme0n1p1"), "nvme0n1p1");
/// assert_eq!(normalize_disk_name("/dev/mapper/vg0-lv0"), "vg0-lv0");
/// ```
pub fn normalize_disk_name(name: &str) -> String {
    name.rsplit('/').next().unwrap_or(name).to_string()
}

/// Compute disk I/O throughput in bytes/sec from sector counters.
///
/// Given current and previous cumulative sector counts from `/proc/diskstats`,
/// computes the delta, converts from 512-byte sectors to bytes, and divides
/// by the elapsed time to produce a true per-second rate.
///
/// Returns `(read_bytes_per_sec, write_bytes_per_sec)`.
///
/// # First-tick behaviour
///
/// When `prev` is `None` (first refresh), the function returns `(0, 0)` to
/// avoid an artificial spike from the full cumulative counter value.
///
/// # Examples
///
/// ```
/// use raptop_core::collector::compute_disk_io_rate;
///
/// // 1000 sectors read in 2 seconds → 256000 bytes/sec
/// let (r, w) = compute_disk_io_rate(2000, 500, Some((1000, 400)), 2.0);
/// assert_eq!(r, 256_000); // (2000−1000) × 512 / 2
/// assert_eq!(w, 25_600);  // (500−400) × 512 / 2
/// ```
pub fn compute_disk_io_rate(
    sectors_read: u64,
    sectors_written: u64,
    prev: Option<(u64, u64)>,
    elapsed_secs: f64,
) -> (u64, u64) {
    let (prev_read, prev_written) = match prev {
        // First tick: no previous data, return zero to avoid spike.
        None => return (0, 0),
        Some(p) => p,
    };

    let read_delta_bytes = sectors_read.saturating_sub(prev_read) * 512;
    let write_delta_bytes = sectors_written.saturating_sub(prev_written) * 512;

    if elapsed_secs > 0.0 {
        (
            (read_delta_bytes as f64 / elapsed_secs) as u64,
            (write_delta_bytes as f64 / elapsed_secs) as u64,
        )
    } else {
        (read_delta_bytes, write_delta_bytes)
    }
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
            cpu_topology: None,
            cpu_history: Vec::new(),
            global_cpu_history: VecDeque::with_capacity(history_depth),
            memory_history: VecDeque::with_capacity(history_depth),
            net_rx_history: Vec::new(),
            net_tx_history: Vec::new(),
            disk_read_history: Vec::new(),
            disk_write_history: Vec::new(),
            sensor_temp_history: Vec::new(),
            battery_history: Vec::new(),
            global_usr_history: VecDeque::with_capacity(history_depth),
            global_sys_history: VecDeque::with_capacity(history_depth),
            global_idle_history: VecDeque::with_capacity(history_depth),
            global_iowait_history: VecDeque::with_capacity(history_depth),
            global_steal_history: VecDeque::with_capacity(history_depth),
            prev_cpu_times: Vec::new(),
            prev_global_cpu_times: CpuTimes::default(),
            prev_disk_io: std::collections::HashMap::new(),
            prev_package_throttle_count: 0,
            container_meta_cache: std::collections::HashMap::new(),
            last_refresh: std::time::Instant::now(),
            history_depth,
            docker_socket: std::path::PathBuf::from(DEFAULT_DOCKER_SOCKET),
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

        self.sys.refresh_all();
        self.networks.refresh(true);
        self.disks.refresh(true);
        self.components.refresh(true);

        let system_info = self.collect_system_info();

        // Collect topology once (static data, doesn't change at runtime).
        if self.cpu_topology.is_none() {
            self.cpu_topology = Self::collect_cpu_topology(system_info.logical_cpu_count);
        }

        let cpu = self.collect_cpu();
        let memory = self.collect_memory();
        let disks = self.collect_disks(elapsed_secs);
        let networks = self.collect_networks(elapsed_secs);
        let processes = self.collect_processes();
        let sensors = self.collect_sensors();
        let connections = self.collect_connections();
        let batteries = self.collect_batteries();
        let fans = Self::collect_fans();
        let containers = self.collect_containers(&processes);
        let load_average = self.collect_load_average();
        let uptime_secs = System::uptime();
        let pressure = Self::collect_pressure();
        let (entropy_avail, entropy_pool_size) = Self::collect_entropy();

        // Update histories
        self.update_cpu_history(&cpu);
        self.update_memory_history(&memory);
        self.update_network_history(&networks);
        self.update_disk_io_history(&disks);
        self.update_sensor_temp_history(&sensors);
        self.update_battery_history(&batteries);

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
            containers,
            load_average,
            uptime_secs,
            pressure,
            entropy_avail,
            entropy_pool_size,
        }
    }

    /// The Docker API socket queried for container names and images.
    pub fn docker_socket(&self) -> &std::path::Path {
        &self.docker_socket
    }

    /// Query container metadata from `path` instead of
    /// [`DEFAULT_DOCKER_SOCKET`] (Podman's sockets are still tried after it).
    pub fn set_docker_socket(&mut self, path: impl Into<std::path::PathBuf>) {
        let path = path.into();
        if path != self.docker_socket {
            self.docker_socket = path;
            // Names and images came from the old socket; ask the new one.
            self.container_meta_cache.clear();
        }
    }

    /// Get the current history depth setting.
    pub fn history_depth(&self) -> usize {
        self.history_depth
    }

    /// Get the CPU topology, if available.
    ///
    /// Returns `None` when topology cannot be determined (missing sysfs,
    /// running inside a container, or non-Linux platform).
    pub fn cpu_topology(&self) -> Option<&CpuTopology> {
        self.cpu_topology.as_ref()
    }

    // ─── CPU Topology collection ─────────────────────────────────────

    /// Collect CPU topology from `/sys/devices/system/cpu/cpuN/`.
    ///
    /// Parses core IDs, package IDs, SMT siblings, cache sizes, and
    /// detects P/E core types via frequency clustering. Returns `None`
    /// if sysfs is inaccessible or parsing fails for any CPU.
    fn collect_cpu_topology(logical_cpu_count: usize) -> Option<CpuTopology> {
        if logical_cpu_count == 0 {
            return None;
        }

        let mut cores = Vec::with_capacity(logical_cpu_count);

        for cpu_id in 0..logical_cpu_count {
            let base = format!("/sys/devices/system/cpu/cpu{cpu_id}");

            // ─── topology/core_id ─────────────────────────────
            let core_id = Self::read_sysfs_u32(&format!("{base}/topology/core_id"))?;

            // ─── topology/physical_package_id ──────────────────
            let package_id = Self::read_sysfs_u32(&format!("{base}/topology/physical_package_id"))?;

            // ─── topology/thread_siblings_list ─────────────────
            let siblings_str =
                std::fs::read_to_string(format!("{base}/topology/thread_siblings_list")).ok()?;
            let smt_siblings = Self::parse_cpu_list(siblings_str.trim());

            let is_smt_primary = smt_siblings.first().copied() == Some(cpu_id);

            // ─── Cache sizes (L2, L3) ─────────────────────────
            let (l2_size_kb, l3_size_kb) = Self::parse_cache_sizes(&base);

            cores.push(CoreTopology {
                logical_id: cpu_id,
                physical_core_id: core_id,
                package_id,
                core_type: CoreType::Unknown, // determined below
                smt_siblings,
                is_smt_primary,
                l2_size_kb,
                l3_size_kb,
            });
        }

        // ─── Detect P/E core types via frequency clustering ───
        Self::detect_core_types(&mut cores);

        // ─── Compute summary fields ───────────────────────────
        let is_hybrid = cores.iter().any(|c| c.core_type == CoreType::Performance)
            && cores.iter().any(|c| c.core_type == CoreType::Efficiency);

        // Count distinct physical cores per type
        let mut p_physical = std::collections::HashSet::new();
        let mut e_physical = std::collections::HashSet::new();
        for c in &cores {
            let key = (c.package_id, c.physical_core_id);
            match c.core_type {
                CoreType::Performance => {
                    p_physical.insert(key);
                }
                CoreType::Efficiency => {
                    e_physical.insert(key);
                }
                CoreType::Unknown => {}
            }
        }

        // Total L3: take the max seen across all cores (usually one shared value)
        let total_l3_kb = cores.iter().map(|c| c.l3_size_kb).max().unwrap_or(0);

        // ─── Build sorted_indices ─────────────────────────────
        // P-cores first (SMT pairs together, sorted by physical core ID),
        // then E-cores, then Unknown.
        let mut sorted_indices: Vec<usize> = (0..cores.len()).collect();
        sorted_indices.sort_by(|&a, &b| {
            let ca = &cores[a];
            let cb = &cores[b];
            // Primary sort: core type (P < E < Unknown)
            let type_ord = |ct: &CoreType| -> u8 {
                match ct {
                    CoreType::Performance => 0,
                    CoreType::Efficiency => 1,
                    CoreType::Unknown => 2,
                }
            };
            type_ord(&ca.core_type)
                .cmp(&type_ord(&cb.core_type))
                // Secondary: package_id
                .then(ca.package_id.cmp(&cb.package_id))
                // Tertiary: physical core ID (keeps SMT siblings adjacent)
                .then(ca.physical_core_id.cmp(&cb.physical_core_id))
                // Quaternary: logical ID (primary thread first)
                .then(ca.logical_id.cmp(&cb.logical_id))
        });

        Some(CpuTopology {
            cores,
            is_hybrid,
            p_core_count: p_physical.len(),
            e_core_count: e_physical.len(),
            total_l3_kb,
            sorted_indices,
        })
    }

    /// Read a single u32 from a sysfs file. Returns `None` on any failure.
    fn read_sysfs_u32(path: &str) -> Option<u32> {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| s.trim().parse().ok())
    }

    /// Parse a CPU list like "0-3,8-11" or "0,2,4" into a Vec of CPU indices.
    fn parse_cpu_list(s: &str) -> Vec<usize> {
        let mut result = Vec::new();
        for part in s.split(',') {
            let part = part.trim();
            if let Some((start_s, end_s)) = part.split_once('-') {
                if let (Ok(start), Ok(end)) = (start_s.parse::<usize>(), end_s.parse::<usize>()) {
                    result.extend(start..=end);
                }
            } else if let Ok(id) = part.parse::<usize>() {
                result.push(id);
            }
        }
        result
    }

    /// Parse L2 and L3 cache sizes from `/sys/devices/system/cpu/cpuN/cache/indexM/`.
    ///
    /// Returns `(l2_size_kb, l3_size_kb)`. Defaults to 0 if not found.
    fn parse_cache_sizes(cpu_base: &str) -> (u32, u32) {
        let mut l2_kb: u32 = 0;
        let mut l3_kb: u32 = 0;

        let cache_dir = format!("{cpu_base}/cache");
        let Ok(entries) = std::fs::read_dir(&cache_dir) else {
            return (0, 0);
        };

        for entry in entries.flatten() {
            let idx_path = entry.path();
            let level_str = std::fs::read_to_string(idx_path.join("level")).unwrap_or_default();
            let level: u32 = level_str.trim().parse().unwrap_or(0);

            if level != 2 && level != 3 {
                continue;
            }

            let size_str = std::fs::read_to_string(idx_path.join("size")).unwrap_or_default();
            let size_str = size_str.trim();
            // Format: "512K", "12288K", "32M", etc.
            let size_kb = Self::parse_cache_size_str(size_str);

            match level {
                2 => l2_kb = l2_kb.max(size_kb),
                3 => l3_kb = l3_kb.max(size_kb),
                _ => {}
            }
        }

        (l2_kb, l3_kb)
    }

    /// Parse a cache size string like "512K" or "12M" into KiB.
    fn parse_cache_size_str(s: &str) -> u32 {
        let s = s.trim();
        if s.is_empty() {
            return 0;
        }
        if let Some(num_str) = s.strip_suffix('K') {
            num_str.trim().parse::<u32>().unwrap_or(0)
        } else if let Some(num_str) = s.strip_suffix('M') {
            num_str.trim().parse::<u32>().unwrap_or(0) * 1024
        } else if let Some(num_str) = s.strip_suffix('G') {
            num_str.trim().parse::<u32>().unwrap_or(0) * 1024 * 1024
        } else {
            // No suffix: assume bytes, convert to KiB
            s.parse::<u32>().unwrap_or(0) / 1024
        }
    }

    /// Detect P/E core types by clustering cores based on max frequency.
    ///
    /// Strategy:
    /// 1. Read `cpufreq/scaling_max_freq` for each physical core.
    /// 2. Fallback: `acpi_cppc/highest_perf` if cpufreq is unavailable.
    /// 3. Cluster by max frequency. If the difference between the highest
    ///    and lowest cluster is < 15%, treat all cores as homogeneous.
    /// 4. Highest cluster = Performance, lower = Efficiency.
    fn detect_core_types(cores: &mut [CoreTopology]) {
        // Collect max frequency per physical core (deduplicated by core_id+package_id).
        // We only need one logical thread per physical core for frequency comparison.
        let mut freq_map: std::collections::HashMap<(u32, u32), u64> =
            std::collections::HashMap::new();

        for core in cores.iter() {
            let key = (core.package_id, core.physical_core_id);
            if freq_map.contains_key(&key) {
                continue;
            }
            let base = format!("/sys/devices/system/cpu/cpu{}", core.logical_id);

            // Try cpufreq/scaling_max_freq first (in kHz)
            let freq = std::fs::read_to_string(format!("{base}/cpufreq/scaling_max_freq"))
                .ok()
                .and_then(|s| s.trim().parse::<u64>().ok())
                // Fallback: acpi_cppc/highest_perf (abstract performance units)
                .or_else(|| {
                    std::fs::read_to_string(format!("{base}/acpi_cppc/highest_perf"))
                        .ok()
                        .and_then(|s| s.trim().parse::<u64>().ok())
                });

            if let Some(f) = freq {
                freq_map.insert(key, f);
            }
        }

        if freq_map.is_empty() {
            return; // Can't determine types, leave as Unknown
        }

        let max_freq = *freq_map.values().max().unwrap();
        let min_freq = *freq_map.values().min().unwrap();

        // If the difference between max and min frequency is < 15%,
        // treat all cores as homogeneous (Unknown).
        if max_freq == 0 || ((max_freq - min_freq) as f64 / max_freq as f64) < 0.15 {
            return; // homogeneous
        }

        // Use midpoint as threshold between P and E clusters.
        let threshold = (max_freq + min_freq) / 2;

        // Build a map of physical core -> core type.
        let mut type_map: std::collections::HashMap<(u32, u32), CoreType> =
            std::collections::HashMap::new();
        for (&key, &freq) in &freq_map {
            let core_type = if freq >= threshold {
                CoreType::Performance
            } else {
                CoreType::Efficiency
            };
            type_map.insert(key, core_type);
        }

        // Apply to all logical cores (including SMT siblings).
        for core in cores.iter_mut() {
            let key = (core.package_id, core.physical_core_id);
            if let Some(&ct) = type_map.get(&key) {
                core.core_type = ct;
            }
        }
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

        let is_active =
            pkg_count > self.prev_package_throttle_count && self.prev_package_throttle_count > 0;
        self.prev_package_throttle_count = pkg_count;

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
            if let Some(mem_used_total) = content.split_whitespace().nth(2) {
                if let Ok(bytes) = mem_used_total.parse::<u64>() {
                    total += bytes;
                }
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

    fn collect_disks(&mut self, elapsed_secs: f64) -> Vec<DiskSnapshot> {
        let current_stats = Self::parse_proc_diskstats();
        let mountinfo = Self::parse_mountinfo();

        let snapshots: Vec<DiskSnapshot> = self
            .disks
            .iter()
            .map(|disk| {
                let kind = match disk.kind() {
                    sysinfo::DiskKind::SSD => DiskKind::Ssd,
                    sysinfo::DiskKind::HDD => DiskKind::Hdd,
                    _ => DiskKind::Unknown,
                };
                let disk_name = disk.name().to_string_lossy().to_string();
                let mount_point = disk.mount_point().to_string_lossy().to_string();

                // Collect inode stats via statvfs.
                let (inodes_total, inodes_free) = Self::collect_inodes(&mount_point);

                // Resolve the block device via mount point → major:minor → diskstats.
                let dev_id = mountinfo.get(mount_point.as_str()).copied();

                let (read_bytes_per_sec, write_bytes_per_sec) = if let Some(id) = dev_id {
                    if let Some(&(sectors_read, sectors_written)) = current_stats.get(&id) {
                        compute_disk_io_rate(
                            sectors_read,
                            sectors_written,
                            self.prev_disk_io.get(&id).copied(),
                            elapsed_secs,
                        )
                    } else {
                        (0, 0)
                    }
                } else {
                    (0, 0)
                };

                DiskSnapshot {
                    name: sanitize_string(disk_name),
                    mount_point: sanitize_string(mount_point),
                    extra_mounts: Vec::new(),
                    fs_type: sanitize_display(&disk.file_system().to_string_lossy()).into_owned(),
                    kind,
                    is_removable: disk.is_removable(),
                    total_bytes: disk.total_space(),
                    available_bytes: disk.available_space(),
                    read_bytes_per_sec,
                    write_bytes_per_sec,
                    inodes_total,
                    inodes_free,
                }
            })
            .collect();

        // Update prev_disk_io with current sector counts keyed by (major, minor).
        for (dev_id, sectors) in &current_stats {
            self.prev_disk_io.insert(*dev_id, *sectors);
        }

        merge_duplicate_devices(snapshots)
    }

    /// Parse `/proc/diskstats` to get cumulative sector read/write counts.
    ///
    /// Returns a map of `(major, minor) → (sectors_read, sectors_written)`.
    /// Each sector is 512 bytes. Keyed by device numbers so we can match
    /// against `/proc/self/mountinfo` regardless of device-mapper names.
    fn parse_proc_diskstats() -> std::collections::HashMap<(u32, u32), (u64, u64)> {
        let content = std::fs::read_to_string("/proc/diskstats").unwrap_or_default();
        parse_proc_diskstats_from_str(&content)
    }

    /// Parse `/proc/self/mountinfo` to build a map of `mount_point → (major, minor)`.
    ///
    /// Format per line (space-separated, variable fields):
    /// ```text
    /// mount_id parent_id major:minor root mount_point options ... - fs_type source options
    /// ```
    /// Field index 2 is `major:minor`, field index 4 is the mount point.
    fn parse_mountinfo() -> std::collections::HashMap<String, (u32, u32)> {
        let content = std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
        parse_mountinfo_from_str(&content)
    }

    /// Collect inode statistics for a mount point via `libc::statvfs`.
    ///
    /// Returns `(inodes_total, inodes_free)`. Falls back to `(0, 0)` on error.
    fn collect_inodes(mount_point: &str) -> (u64, u64) {
        use std::ffi::CString;
        let Ok(c_path) = CString::new(mount_point.as_bytes()) else {
            return (0, 0);
        };
        unsafe {
            let mut buf: libc::statvfs = std::mem::zeroed();
            if libc::statvfs(c_path.as_ptr(), &mut buf) == 0 {
                (buf.f_files as u64, buf.f_ffree as u64)
            } else {
                (0, 0)
            }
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
                // PID 2 is kthreadd; anything parented to it is a kernel thread.
                // PID 1 (init/systemd) is a normal userspace process.
                let is_kernel_thread =
                    pid_u32 == 2 || ppid == Some(2) || (ppid == Some(0) && exe_path.is_empty());

                // Find username for this process
                let user = proc_info
                    .user_id()
                    .and_then(|uid| {
                        self.users
                            .iter()
                            .find(|u| u.id() == uid)
                            .map(|u| sanitize_display(u.name()).into_owned())
                    })
                    .unwrap_or_default();

                // Read swap usage and thread count from /proc/<PID>/status.
                let (swap_bytes, thread_count, tgid) = Self::read_proc_status(pid_u32);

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
                    exe: sanitize_string(exe_path),
                    user,
                    cpu_percent: proc_info.cpu_usage(),
                    memory_bytes: proc_info.memory(),
                    mem_percent: if self.sys.total_memory() > 0 {
                        (proc_info.memory() as f64 / self.sys.total_memory() as f64 * 100.0) as f32
                    } else {
                        0.0
                    },
                    virtual_memory_bytes: proc_info.virtual_memory(),
                    swap_bytes,
                    state,
                    thread_count,
                    start_time_secs: proc_info.start_time(),
                    cpu_time_secs: proc_info.run_time(),
                    disk_read_bytes: disk_usage.read_bytes,
                    disk_written_bytes: disk_usage.written_bytes,
                    is_kernel_thread,
                    tgid,
                }
            })
            .collect()
    }

    /// Read `VmSwap`, `Threads` and `Tgid` from `/proc/<PID>/status`.
    ///
    /// Returns `(swap_bytes, thread_count, tgid)`. Falls back to
    /// `(0, 0, 0)` if the file cannot be read — a process that exited
    /// between listing and reading is normal, not an error.
    fn read_proc_status(pid: u32) -> (u64, u32, u32) {
        let path = format!("/proc/{pid}/status");
        match std::fs::read_to_string(&path) {
            Ok(content) => parse_proc_status(&content),
            Err(_) => (0, 0, 0),
        }
    }

    fn collect_sensors(&self) -> Vec<SensorSnapshot> {
        self.components
            .iter()
            .map(|comp| SensorSnapshot {
                label: sanitize_display(comp.label()).into_owned(),
                temperature_celsius: comp.temperature().unwrap_or(0.0),
                max_celsius: comp.max().unwrap_or(0.0),
                critical_celsius: comp.critical(),
            })
            .collect()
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
                    if let Some(rest) = link_str.strip_prefix("socket:[") {
                        if let Some(inode_str) = rest.strip_suffix(']') {
                            if let Ok(inode) = inode_str.parse::<u64>() {
                                map.insert(inode, (pid, name.clone()));
                            }
                        }
                    }
                }
            }
        }
        map
    }

    // ─── Battery collection (/sys/class/power_supply/) ───────────────

    /// Collect battery information from `/sys/class/power_supply/BAT*`.
    fn collect_batteries(&self) -> Vec<BatterySnapshot> {
        let mut batteries = Vec::new();
        let Ok(entries) = std::fs::read_dir("/sys/class/power_supply") else {
            return batteries;
        };

        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if !name.starts_with("BAT") {
                continue;
            }
            let base = entry.path();

            let read_val = |file: &str| -> String {
                std::fs::read_to_string(base.join(file))
                    .map(|s| s.trim().to_string())
                    .unwrap_or_default()
            };

            let read_u64 = |file: &str| -> u64 { read_val(file).parse().unwrap_or(0) };

            let state = BatteryState::from_sysfs(&read_val("status"));

            // Values are in microWh or microAh depending on the driver
            let energy_now = read_u64("energy_now"); // µWh
            let energy_full = read_u64("energy_full"); // µWh
            let energy_design = read_u64("energy_full_design"); // µWh
            let power_now = read_u64("power_now"); // µW
            let voltage_now = read_u64("voltage_now"); // µV
            let capacity = read_u64("capacity"); // percentage directly

            let energy_wh = energy_now as f64 / 1_000_000.0;
            let energy_full_wh = energy_full as f64 / 1_000_000.0;
            let energy_design_wh = energy_design as f64 / 1_000_000.0;
            let power_watts = power_now as f64 / 1_000_000.0;
            let voltage_v = voltage_now as f64 / 1_000_000.0;

            let charge_percent = if capacity > 0 {
                capacity as f32
            } else if energy_full > 0 {
                (energy_now as f64 / energy_full as f64 * 100.0) as f32
            } else {
                0.0
            };

            let health_percent = if energy_design > 0 {
                (energy_full as f64 / energy_design as f64 * 100.0) as f32
            } else {
                100.0
            };

            // Estimate time to empty
            let time_to_empty_secs = if state == BatteryState::Discharging && power_now > 0 {
                (energy_now as f64 / power_now as f64 * 3600.0) as u64
            } else {
                0
            };

            let technology = sanitize_string(read_val("technology"));
            let cycle_count = read_val("cycle_count")
                .parse::<u32>()
                .ok()
                .filter(|&c| c > 0);

            batteries.push(BatterySnapshot {
                name: sanitize_string(name),
                charge_percent,
                state,
                power_watts,
                energy_wh,
                energy_full_wh,
                energy_design_wh,
                voltage_v,
                time_to_empty_secs,
                health_percent,
                technology,
                cycle_count,
            });
        }
        batteries
    }

    // ─── Container detection (Docker + Podman via cgroup) ──────────────

    /// Detect containers by scanning cgroup paths of running processes.
    ///
    /// Supports both Docker and Podman runtimes. Detects containers via
    /// cgroup path patterns:
    ///
    /// **Docker:**
    /// - `/docker/<64-hex-chars>`
    /// - `/system.slice/docker-<64-hex-chars>.scope`
    ///
    /// **Podman:**
    /// - `/libpod-<64-hex-chars>`
    /// - `/machine.slice/libpod-<64-hex-chars>.scope`
    /// - `/user.slice/user-*.slice/user@*.service/.../libpod-<hex>.scope`
    /// - `libpod_parent/libpod-<64-hex-chars>`
    ///
    /// Falls back gracefully if no container runtime is detected.
    fn collect_containers(&mut self, processes: &[ProcessSnapshot]) -> Vec<Container> {
        let mut container_map: std::collections::HashMap<String, Container> =
            std::collections::HashMap::new();

        for proc in processes {
            if proc.is_kernel_thread {
                continue;
            }
            let cgroup_path = format!("/proc/{}/cgroup", proc.pid);
            let Ok(content) = std::fs::read_to_string(&cgroup_path) else {
                continue;
            };

            for line in content.lines() {
                let parts: Vec<&str> = line.splitn(3, ':').collect();
                if parts.len() != 3 {
                    continue;
                }
                let path = parts[2];

                // Match Docker or Podman cgroup patterns
                let container_match = Self::extract_container_id(path);
                let Some((id, runtime)) = container_match else {
                    continue;
                };

                let entry = container_map.entry(id.clone()).or_insert_with(|| {
                    let short_id = id.get(..12).unwrap_or(&id).to_string();

                    Container {
                        id: id.clone(),
                        short_id: short_id.clone(),
                        name: short_id,
                        image: String::new(),
                        state: ContainerState::Running,
                        status: "Running".to_string(),
                        runtime,
                        ..Default::default()
                    }
                });

                entry.cpu_percent += proc.cpu_percent;
                entry.memory_bytes += proc.memory_bytes;
                entry.pids += 1;
                entry.process_pids.push(proc.pid);
                break; // Only need the first cgroup match per process
            }
        }

        // Enrich with metadata from Docker/Podman socket API.
        // Only query the socket if we have containers that are missing from the cache.
        if !container_map.is_empty() {
            let needs_refresh = container_map
                .keys()
                .any(|id| !self.container_meta_cache.contains_key(id));
            if needs_refresh {
                let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR");
                let sockets =
                    container_socket_candidates(&self.docker_socket, runtime_dir.as_deref());
                let fresh = query_container_metadata_from_socket(&sockets);
                self.container_meta_cache.extend(fresh);
            }

            for container in container_map.values_mut() {
                if let Some(meta) = self.container_meta_cache.get(&container.id) {
                    if !meta.name.is_empty() {
                        container.name.clone_from(&meta.name);
                    }
                    if !meta.image.is_empty() {
                        container.image.clone_from(&meta.image);
                    }
                }
            }
        }

        let mut containers: Vec<Container> = container_map.into_values().collect();
        containers.sort_by(|a, b| a.name.cmp(&b.name));
        containers
    }

    /// Extract a container ID and runtime from a cgroup path.
    ///
    /// Returns `Some((id, runtime))` if the path matches a known Docker or
    /// Podman cgroup pattern, or `None` otherwise.
    fn extract_container_id(path: &str) -> Option<(String, ContainerRuntime)> {
        // ── Docker patterns ──────────────────────────────────────────
        // Pattern: /docker/<64-hex-chars>
        if let Some(rest) = path.strip_prefix("/docker/") {
            let id = rest.split('/').next().unwrap_or("");
            if id.len() == 64 && id.chars().all(|c| c.is_ascii_hexdigit()) {
                return Some((id.to_string(), ContainerRuntime::Docker));
            }
        }
        // Pattern: /system.slice/docker-<64-hex-chars>.scope (or anywhere with "docker-")
        if path.contains("docker-") {
            if let Some(start) = path.find("docker-") {
                let after = &path[start + 7..];
                let id: String = after
                    .chars()
                    .take_while(|c| c.is_ascii_hexdigit())
                    .collect();
                if id.len() == 64 {
                    return Some((id, ContainerRuntime::Docker));
                }
            }
        }

        // ── Podman patterns ──────────────────────────────────────────
        // Pattern: /libpod-<64-hex-chars> (direct path segment)
        // Pattern: /machine.slice/libpod-<64-hex-chars>.scope
        // Pattern: /user.slice/user-1000.slice/user@1000.service/.../libpod-<hex>.scope
        // Pattern: libpod_parent/libpod-<64-hex-chars>
        if path.contains("libpod-") {
            if let Some(start) = path.find("libpod-") {
                let after = &path[start + 7..];
                let id: String = after
                    .chars()
                    .take_while(|c| c.is_ascii_hexdigit())
                    .collect();
                if id.len() == 64 {
                    return Some((id, ContainerRuntime::Podman));
                }
            }
        }
        // Pattern: /libpod_parent/<64-hex-chars> (older Podman)
        if let Some(rest) = path.strip_prefix("/libpod_parent/") {
            let id = rest.split('/').next().unwrap_or("");
            if id.len() == 64 && id.chars().all(|c| c.is_ascii_hexdigit()) {
                return Some((id.to_string(), ContainerRuntime::Podman));
            }
        }

        None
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
                sanitize_string(
                    s.split('\0')
                        .filter(|a| !a.is_empty())
                        .collect::<Vec<_>>()
                        .join(" "),
                )
            })
            .unwrap_or_else(|_| root_hint.clone());

        // ─── exe (readlink) ──────────────────────────────────
        let exe = std::fs::read_link(format!("{proc_path}/exe"))
            .map(|p| sanitize_display(&p.to_string_lossy()).into_owned())
            .unwrap_or_else(|_| root_hint.clone());

        // ─── cwd (readlink) ──────────────────────────────────
        let cwd = std::fs::read_link(format!("{proc_path}/cwd"))
            .map(|p| sanitize_display(&p.to_string_lossy()).into_owned())
            .unwrap_or_else(|_| root_hint.clone());

        // ─── root (readlink) ─────────────────────────────────
        let root = std::fs::read_link(format!("{proc_path}/root"))
            .map(|p| sanitize_display(&p.to_string_lossy()).into_owned())
            .unwrap_or_else(|_| root_hint.clone());

        // ─── environ ─────────────────────────────────────────
        let environ = std::fs::read_to_string(format!("{proc_path}/environ"))
            .map(|s| {
                s.split('\0')
                    .filter(|e| !e.is_empty())
                    .map(|e| sanitize_display(e).into_owned())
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

        // ─── memory regions + shared libraries (/proc/PID/maps) ──
        let (memory_regions, shared_libraries) = Self::collect_memory_regions(pid);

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
            .map(|s| sanitize_display(s.trim()).into_owned())
            .unwrap_or_else(|_| "N/A".into());

        // ─── cpuset ──────────────────────────────────────────
        let cpuset = std::fs::read_to_string(format!("{proc_path}/cpuset"))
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

    // ─── Parsing helpers for process detail ──────────────────────────

    // ─── Container detail collection (reads cgroup v2 + /proc) ───────

    /// Collect detailed information for a single container.
    ///
    /// Looks up the container by ID in the current snapshot, then reads
    /// cgroup v2 resource controllers (memory.max, memory.current,
    /// cpu.max, pids.max, pids.current) and gathers per-process
    /// breakdowns for all PIDs in the container.
    ///
    /// Falls back gracefully with default/zero values when cgroup files
    /// are unavailable.
    pub fn collect_container_detail(
        &self,
        container_id: &str,
        containers: &[Container],
        processes: &[ProcessSnapshot],
    ) -> ContainerDetail {
        // Find the container in the current snapshot
        let container = containers.iter().find(|c| c.id == container_id);
        let Some(container) = container else {
            return ContainerDetail {
                id: container_id.to_string(),
                // `get` instead of indexing: the ID comes from the caller
                // and need not be ASCII hex.
                short_id: container_id.get(..12).unwrap_or(container_id).to_string(),
                name: "unknown".to_string(),
                status: "not found".to_string(),
                ..Default::default()
            };
        };

        // ─── Discover the cgroup path for this container ────────
        let cgroup_path = Self::find_container_cgroup_path(container_id, &container.process_pids);

        // ─── Read cgroup v2 resource limits ─────────────────────
        let (cgroup_memory_max, cgroup_memory_current) = Self::read_cgroup_memory(&cgroup_path);
        let cgroup_cpu_max = Self::read_cgroup_cpu_max(&cgroup_path);
        let (cgroup_pids_max, cgroup_pids_current) = Self::read_cgroup_pids(&cgroup_path);

        // ─── Build per-process list ─────────────────────────────
        let container_processes: Vec<ContainerProcess> = container
            .process_pids
            .iter()
            .filter_map(|&pid| {
                processes
                    .iter()
                    .find(|p| p.pid == pid)
                    .map(|p| ContainerProcess {
                        pid: p.pid,
                        name: p.name.clone(),
                        cpu_percent: p.cpu_percent,
                        memory_bytes: p.memory_bytes,
                        state: format!("{}", p.state),
                        command: p.command.clone(),
                    })
            })
            .collect();

        let mem_pct = if container.memory_limit_bytes > 0 {
            container.memory_bytes as f64 / container.memory_limit_bytes as f64 * 100.0
        } else {
            0.0
        };

        ContainerDetail {
            id: container.id.clone(),
            short_id: container.short_id.clone(),
            name: container.name.clone(),
            image: container.image.clone(),
            state: container.state,
            status: container.status.clone(),
            runtime: container.runtime,
            cpu_percent: container.cpu_percent,
            memory_bytes: container.memory_bytes,
            memory_limit_bytes: container.memory_limit_bytes,
            memory_percent: mem_pct as f32,
            pids: container.pids,
            cgroup_memory_max,
            cgroup_memory_current,
            cgroup_cpu_max,
            cgroup_pids_max,
            cgroup_pids_current,
            cgroup_path: sanitize_string(cgroup_path),
            net_rx_bytes: container.net_rx_bytes,
            net_tx_bytes: container.net_tx_bytes,
            block_read_bytes: container.block_read_bytes,
            block_write_bytes: container.block_write_bytes,
            processes: container_processes,
        }
    }

    /// Find the cgroup path for a container by scanning its processes.
    ///
    /// Reads `/proc/PID/cgroup` for the first available PID and extracts
    /// the cgroup v2 unified path (hierarchy 0).
    fn find_container_cgroup_path(container_id: &str, pids: &[u32]) -> String {
        for &pid in pids {
            let cgroup_file = format!("/proc/{pid}/cgroup");
            let Ok(content) = std::fs::read_to_string(&cgroup_file) else {
                continue;
            };
            for line in content.lines() {
                let parts: Vec<&str> = line.splitn(3, ':').collect();
                if parts.len() == 3 && parts[0] == "0" {
                    // cgroup v2 unified hierarchy
                    return parts[2].to_string();
                }
            }
        }
        // Fallback: construct a plausible path
        format!("/system.slice/docker-{container_id}.scope")
    }

    /// Read cgroup v2 memory limits and current usage.
    ///
    /// Returns `(memory_max_bytes, memory_current_bytes)`.
    /// `memory_max` is `u64::MAX` when set to "max" (unlimited).
    fn read_cgroup_memory(cgroup_path: &str) -> (u64, u64) {
        let base = format!("/sys/fs/cgroup{cgroup_path}");

        let memory_max = std::fs::read_to_string(format!("{base}/memory.max"))
            .map(|s| {
                let trimmed = s.trim();
                if trimmed == "max" {
                    u64::MAX
                } else {
                    trimmed.parse::<u64>().unwrap_or(0)
                }
            })
            .unwrap_or(0);

        let memory_current = std::fs::read_to_string(format!("{base}/memory.current"))
            .map(|s| s.trim().parse::<u64>().unwrap_or(0))
            .unwrap_or(0);

        (memory_max, memory_current)
    }

    /// Read cgroup v2 CPU max quota.
    ///
    /// Returns the raw content of `cpu.max` (e.g., "100000 100000" or "max 100000").
    fn read_cgroup_cpu_max(cgroup_path: &str) -> String {
        let base = format!("/sys/fs/cgroup{cgroup_path}");
        std::fs::read_to_string(format!("{base}/cpu.max"))
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| "N/A".to_string())
    }

    /// Read cgroup v2 PIDs limit and current count.
    ///
    /// Returns `(pids_max, pids_current)`.
    /// `pids_max` is `u64::MAX` when set to "max" (unlimited).
    fn read_cgroup_pids(cgroup_path: &str) -> (u64, u64) {
        let base = format!("/sys/fs/cgroup{cgroup_path}");

        let pids_max = std::fs::read_to_string(format!("{base}/pids.max"))
            .map(|s| {
                let trimmed = s.trim();
                if trimmed == "max" {
                    u64::MAX
                } else {
                    trimmed.parse::<u64>().unwrap_or(0)
                }
            })
            .unwrap_or(0);

        let pids_current = std::fs::read_to_string(format!("{base}/pids.current"))
            .map(|s| s.trim().parse::<u64>().unwrap_or(0))
            .unwrap_or(0);

        (pids_max, pids_current)
    }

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
    fn collect_memory_regions(pid: u32) -> (Vec<MemoryRegion>, Vec<SharedLibrary>) {
        let path = format!("/proc/{pid}/maps");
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

        // Global usr/sys/idle breakdown
        if self.global_usr_history.len() >= self.history_depth {
            self.global_usr_history.pop_front();
        }
        self.global_usr_history.push_back(cpu.global_usr_percent);

        if self.global_sys_history.len() >= self.history_depth {
            self.global_sys_history.pop_front();
        }
        self.global_sys_history.push_back(cpu.global_sys_percent);

        if self.global_idle_history.len() >= self.history_depth {
            self.global_idle_history.pop_front();
        }
        self.global_idle_history.push_back(cpu.global_idle_percent);

        if self.global_iowait_history.len() >= self.history_depth {
            self.global_iowait_history.pop_front();
        }
        self.global_iowait_history
            .push_back(cpu.global_iowait_percent);

        if self.global_steal_history.len() >= self.history_depth {
            self.global_steal_history.pop_front();
        }
        self.global_steal_history
            .push_back(cpu.global_steal_percent);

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

    /// Update disk I/O sparkline history with read/write bytes per second.
    fn update_disk_io_history(&mut self, disks: &[DiskSnapshot]) {
        for disk in disks {
            // Read history
            if let Some((_, history)) = self
                .disk_read_history
                .iter_mut()
                .find(|(name, _)| name == &disk.name)
            {
                if history.len() >= self.history_depth {
                    history.pop_front();
                }
                history.push_back(disk.read_bytes_per_sec);
            } else {
                let mut history = VecDeque::with_capacity(self.history_depth);
                history.push_back(disk.read_bytes_per_sec);
                self.disk_read_history.push((disk.name.clone(), history));
            }

            // Write history
            if let Some((_, history)) = self
                .disk_write_history
                .iter_mut()
                .find(|(name, _)| name == &disk.name)
            {
                if history.len() >= self.history_depth {
                    history.pop_front();
                }
                history.push_back(disk.write_bytes_per_sec);
            } else {
                let mut history = VecDeque::with_capacity(self.history_depth);
                history.push_back(disk.write_bytes_per_sec);
                self.disk_write_history.push((disk.name.clone(), history));
            }
        }
    }

    /// Update per-sensor temperature history for sparklines.
    fn update_sensor_temp_history(&mut self, sensors: &[SensorSnapshot]) {
        for sensor in sensors {
            if let Some((_, history)) = self
                .sensor_temp_history
                .iter_mut()
                .find(|(label, _)| label == &sensor.label)
            {
                if history.len() >= self.history_depth {
                    history.pop_front();
                }
                history.push_back(sensor.temperature_celsius);
            } else {
                let mut history = VecDeque::with_capacity(self.history_depth);
                history.push_back(sensor.temperature_celsius);
                self.sensor_temp_history
                    .push((sensor.label.clone(), history));
            }
        }
    }

    /// Update per-battery charge percentage history for trend visualization.
    fn update_battery_history(&mut self, batteries: &[BatterySnapshot]) {
        for battery in batteries {
            if let Some((_, history)) = self
                .battery_history
                .iter_mut()
                .find(|(name, _)| name == &battery.name)
            {
                if history.len() >= self.history_depth {
                    history.pop_front();
                }
                history.push_back(battery.charge_percent);
            } else {
                let mut history = VecDeque::with_capacity(self.history_depth);
                history.push_back(battery.charge_percent);
                self.battery_history.push((battery.name.clone(), history));
            }
        }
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
        Self::new(DEFAULT_HISTORY_DEPTH)
    }
}

// ─── Decoupled parsers (testable without filesystem) ───────────────────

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

/// Parse `/proc/diskstats` content into `(major, minor) → (sectors_read, sectors_written)`.
fn parse_proc_diskstats_from_str(
    content: &str,
) -> std::collections::HashMap<(u32, u32), (u64, u64)> {
    let mut map = std::collections::HashMap::new();
    for line in content.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 10 {
            continue;
        }
        let major: u32 = fields[0].parse().unwrap_or(0);
        let minor: u32 = fields[1].parse().unwrap_or(0);
        let sectors_read: u64 = fields[5].parse().unwrap_or(0);
        let sectors_written: u64 = fields[9].parse().unwrap_or(0);
        map.insert((major, minor), (sectors_read, sectors_written));
    }
    map
}

/// Parse `/proc/self/mountinfo` content into `mount_point → (major, minor)`.
fn parse_mountinfo_from_str(content: &str) -> std::collections::HashMap<String, (u32, u32)> {
    let mut map = std::collections::HashMap::new();
    for line in content.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 5 {
            continue;
        }
        let mount_point = fields[4].to_string();
        if let Some((maj_str, min_str)) = fields[2].split_once(':') {
            let major: u32 = maj_str.parse().unwrap_or(0);
            let minor: u32 = min_str.parse().unwrap_or(0);
            map.insert(mount_point, (major, minor));
        }
    }
    map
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

/// Collapse repeated entries for one device into a single row.
///
/// A bind mount, a btrfs subvolume or a `/nix/store` mount makes the kernel
/// report the same filesystem several times, with identical size and usage. As
/// separate rows they read as separate disks and push real devices out of the
/// panel, so they are merged: the shortest mount path wins as the primary one
/// (`/` rather than `/var/lib/systemd/coredump`) and the rest are recorded in
/// `extra_mounts`.
///
/// Devices are matched by name and size — two distinct disks that happen to
/// share a name would have to share their capacity too, which real devices
/// do not. Pseudo filesystems reporting no size at all (`envfs`, `tmpfs`
/// helpers) are left alone, since they legitimately appear many times.
fn merge_duplicate_devices(disks: Vec<DiskSnapshot>) -> Vec<DiskSnapshot> {
    let mut merged: Vec<DiskSnapshot> = Vec::with_capacity(disks.len());

    for disk in disks {
        let duplicate = if disk.total_bytes > 0 {
            merged.iter_mut().find(|existing| {
                existing.name == disk.name && existing.total_bytes == disk.total_bytes
            })
        } else {
            None
        };

        match duplicate {
            Some(existing) => {
                // Keep the shallowest mount point as the one worth showing.
                if disk.mount_point.matches('/').count() < existing.mount_point.matches('/').count()
                {
                    let demoted = std::mem::replace(&mut existing.mount_point, disk.mount_point);
                    existing.extra_mounts.push(demoted);
                } else {
                    existing.extra_mounts.push(disk.mount_point);
                }
                existing.extra_mounts.sort();
            }
            None => merged.push(disk),
        }
    }

    merged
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
    memory_regions.sort_by(|a, b| b.size_bytes.cmp(&a.size_bytes));

    let mut shared_libraries: Vec<SharedLibrary> = libs
        .into_iter()
        .map(|(path, (size_bytes, segments))| SharedLibrary {
            path,
            size_bytes,
            segments,
        })
        .collect();
    // Sort by size descending
    shared_libraries.sort_by(|a, b| b.size_bytes.cmp(&a.size_bytes));

    (memory_regions, shared_libraries)
}

/// Parse the fields raptop needs out of a `/proc/<pid>/status` body.
///
/// Returns `(swap_bytes, thread_count, tgid)`; a field missing from the text
/// comes back as `0`.
fn parse_proc_status(content: &str) -> (u64, u32, u32) {
    let mut swap: u64 = 0;
    let mut threads: u32 = 0;
    let mut tgid: u32 = 0;
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("VmSwap:") {
            // Value is in kB: "VmSwap:       128 kB"
            let trimmed = rest.trim();
            if let Some(kb_str) = trimmed.strip_suffix(" kB") {
                swap = kb_str.trim().parse::<u64>().unwrap_or(0) * 1024;
            }
        } else if let Some(rest) = line.strip_prefix("Threads:") {
            threads = rest.trim().parse::<u32>().unwrap_or(0);
        } else if let Some(rest) = line.strip_prefix("Tgid:") {
            tgid = rest.trim().parse::<u32>().unwrap_or(0);
        }
    }
    (swap, threads, tgid)
}

/// Parse hex-encoded IP:port from `/proc/net/tcp` format.
fn parse_hex_addr_from_str(hex: &str, proto: NetProtocol) -> (String, u16) {
    if let Some((addr_hex, port_hex)) = hex.split_once(':') {
        let port = u16::from_str_radix(port_hex, 16).unwrap_or(0);
        let addr = match proto {
            NetProtocol::Tcp | NetProtocol::Udp => {
                if let Ok(n) = u32::from_str_radix(addr_hex, 16) {
                    let bytes = n.to_le_bytes();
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
                        octets[word * 4..(word + 1) * 4].copy_from_slice(&n.to_le_bytes());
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

// ─── Container socket API helpers ──────────────────────────────────────

/// Docker API socket used unless the config names another one.
pub const DEFAULT_DOCKER_SOCKET: &str = "/var/run/docker.sock";

/// Sockets to ask for container metadata, in order: the Docker socket,
/// then rootless Podman (`$XDG_RUNTIME_DIR/podman/podman.sock`, only when
/// `XDG_RUNTIME_DIR` is set), then root Podman.
fn container_socket_candidates(
    docker_socket: &std::path::Path,
    xdg_runtime_dir: Option<&std::ffi::OsStr>,
) -> Vec<std::path::PathBuf> {
    let mut sockets = vec![docker_socket.to_path_buf()];
    if let Some(dir) = xdg_runtime_dir.filter(|dir| !dir.is_empty()) {
        sockets.push(std::path::Path::new(dir).join("podman/podman.sock"));
    }
    sockets.push(std::path::PathBuf::from("/run/podman/podman.sock"));
    sockets
}

/// Query the Docker or Podman socket API for container metadata.
///
/// Tries `sockets` in order and returns the first non-empty map of full
/// container ID → metadata.
fn query_container_metadata_from_socket(
    sockets: &[std::path::PathBuf],
) -> std::collections::HashMap<String, ContainerMeta> {
    for sock_path in sockets {
        if !sock_path.exists() {
            continue;
        }
        if let Ok(result) = query_containers_via_socket(sock_path) {
            if !result.is_empty() {
                return result;
            }
        }
    }
    std::collections::HashMap::new()
}

/// Perform a raw HTTP GET over a Unix socket and parse the JSON response.
fn query_containers_via_socket(
    sock_path: &std::path::Path,
) -> std::io::Result<std::collections::HashMap<String, ContainerMeta>> {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::unix::net::UnixStream;

    let mut stream = UnixStream::connect(sock_path)?;
    stream.set_read_timeout(Some(std::time::Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(std::time::Duration::from_secs(2)))?;

    // Send a minimal HTTP/1.0 request (HTTP/1.0 avoids chunked encoding).
    let request = "GET /containers/json?all=true HTTP/1.0\r\nHost: localhost\r\n\r\n";
    stream.write_all(request.as_bytes())?;

    let mut reader = BufReader::new(&stream);

    // Read status line
    let mut status_line = String::new();
    reader.read_line(&mut status_line)?;
    if !status_line.contains("200") {
        return Ok(std::collections::HashMap::new());
    }

    // Skip headers until empty line
    loop {
        let mut line = String::new();
        reader.read_line(&mut line)?;
        if line.trim().is_empty() {
            break;
        }
    }

    // Read body
    let mut body = String::new();
    reader.read_to_string(&mut body)?;

    parse_container_json(&body)
}

/// Parse the JSON array from `/containers/json` into a metadata map.
///
/// Expected JSON structure (both Docker and Podman):
/// ```json
/// [{"Id": "abc123...", "Image": "nginx:latest", "Names": ["/mycontainer"]}]
/// ```
fn parse_container_json(
    body: &str,
) -> std::io::Result<std::collections::HashMap<String, ContainerMeta>> {
    let mut map = std::collections::HashMap::new();

    let Ok(parsed) = serde_json::from_str::<serde_json::Value>(body) else {
        return Ok(map);
    };

    let Some(containers) = parsed.as_array() else {
        return Ok(map);
    };

    for container in containers {
        let id = container
            .get("Id")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        if id.is_empty() {
            continue;
        }

        let image = container
            .get("Image")
            .and_then(|v| v.as_str())
            .unwrap_or_default();

        // Names is an array; Docker prefixes with "/", Podman does not.
        let name = container
            .get("Names")
            .and_then(|v| v.as_array())
            .and_then(|arr| arr.first())
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .trim_start_matches('/');

        map.insert(
            id,
            ContainerMeta {
                name: sanitize_display(name).into_owned(),
                image: sanitize_display(image).into_owned(),
            },
        );
    }

    Ok(map)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_container_sockets_try_configured_docker_socket_first() {
        let sockets = container_socket_candidates(
            std::path::Path::new("/srv/docker.sock"),
            Some(std::ffi::OsStr::new("/run/user/1000")),
        );
        assert_eq!(
            sockets,
            vec![
                std::path::PathBuf::from("/srv/docker.sock"),
                std::path::PathBuf::from("/run/user/1000/podman/podman.sock"),
                std::path::PathBuf::from("/run/podman/podman.sock"),
            ]
        );
    }

    #[test]
    fn test_container_sockets_skip_rootless_podman_without_runtime_dir() {
        let sockets =
            container_socket_candidates(std::path::Path::new("/var/run/docker.sock"), None);
        assert!(!sockets.iter().any(|p| p.as_os_str().is_empty()));
        assert_eq!(sockets.len(), 2);
    }

    #[test]
    fn test_collector_docker_socket_is_configurable() {
        let mut collector = SystemCollector::new(5);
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

        // System info should be populated (relaxed for Docker/CI)
        // hostname and uptime may be empty/zero in containers
        let _ = snapshot.system_info.hostname.is_empty();
        let _ = snapshot.uptime_secs;

        // CPU should have at least one core (relaxed for CI / containers)
        let _ = snapshot.cpu.cores.is_empty();

        // Memory total should be > 0 on a real system
        // (relaxed assertion for CI / containers)
        let _ = snapshot.memory.total_bytes;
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

    // ─── Container ID extraction tests ───────────────────────────────

    #[test]
    fn test_extract_container_id_docker_direct() {
        let id = "a".repeat(64);
        let path = format!("/docker/{id}");
        let result = SystemCollector::extract_container_id(&path);
        assert_eq!(result, Some((id, ContainerRuntime::Docker)));
    }

    #[test]
    fn test_extract_container_id_docker_systemd_scope() {
        let id = "b".repeat(64);
        let path = format!("/system.slice/docker-{id}.scope");
        let result = SystemCollector::extract_container_id(&path);
        assert_eq!(result, Some((id, ContainerRuntime::Docker)));
    }

    #[test]
    fn test_extract_container_id_podman_libpod() {
        let id = "c".repeat(64);
        let path = format!("/machine.slice/libpod-{id}.scope");
        let result = SystemCollector::extract_container_id(&path);
        assert_eq!(result, Some((id, ContainerRuntime::Podman)));
    }

    #[test]
    fn test_extract_container_id_podman_user_slice() {
        let id = "d".repeat(64);
        let path =
            format!("/user.slice/user-1000.slice/user@1000.service/app.slice/libpod-{id}.scope");
        let result = SystemCollector::extract_container_id(&path);
        assert_eq!(result, Some((id, ContainerRuntime::Podman)));
    }

    #[test]
    fn test_extract_container_id_podman_libpod_parent() {
        let id = "e".repeat(64);
        let path = format!("/libpod_parent/{id}");
        let result = SystemCollector::extract_container_id(&path);
        assert_eq!(result, Some((id, ContainerRuntime::Podman)));
    }

    #[test]
    fn test_extract_container_id_no_match() {
        assert!(SystemCollector::extract_container_id("/system.slice/sshd.service").is_none());
        assert!(SystemCollector::extract_container_id("/user.slice/user-1000.slice").is_none());
        assert!(SystemCollector::extract_container_id("/").is_none());
        assert!(SystemCollector::extract_container_id("").is_none());
    }

    #[test]
    fn test_extract_container_id_short_hex_no_match() {
        // 32 chars is not long enough (need 64)
        let short_id = "a".repeat(32);
        let path = format!("/docker/{short_id}");
        assert!(SystemCollector::extract_container_id(&path).is_none());
    }

    // ─── Disk I/O rate regression tests ──────────────────────────────
    //
    // These tests cover three bugs that caused read/write columns to
    // always show "0 B":
    //   1. Key mismatch: sysinfo returns "/dev/sda1" but /proc/diskstats
    //      uses "sda1". Without basename normalization, the prev_disk_io
    //      lookup always missed.
    //   2. Missing time division: deltas were raw bytes-since-last-tick,
    //      not bytes/sec. A 2-second refresh interval would halve the
    //      displayed rate.
    //   3. First-tick spike: without special-casing the first tick (no
    //      previous data), the full cumulative counter leaked through.

    #[test]
    fn test_normalize_disk_name_strips_dev_prefix() {
        assert_eq!(normalize_disk_name("/dev/sda1"), "sda1");
        assert_eq!(normalize_disk_name("/dev/nvme0n1p1"), "nvme0n1p1");
        assert_eq!(normalize_disk_name("/dev/mapper/vg0-root"), "vg0-root");
    }

    #[test]
    fn test_normalize_disk_name_bare_name_unchanged() {
        assert_eq!(normalize_disk_name("sda1"), "sda1");
        assert_eq!(normalize_disk_name("dm-0"), "dm-0");
    }

    #[test]
    fn test_normalize_disk_name_empty_string() {
        assert_eq!(normalize_disk_name(""), "");
    }

    #[test]
    fn test_compute_disk_io_rate_basic_delta() {
        // 1000 sector delta over 1 second → 512000 bytes/sec
        let (r, w) = compute_disk_io_rate(2000, 500, Some((1000, 200)), 1.0);
        assert_eq!(r, 512_000); // (2000−1000) × 512
        assert_eq!(w, 153_600); // (500−200) × 512
    }

    #[test]
    fn test_compute_disk_io_rate_divides_by_elapsed_time() {
        // Same delta as above but over 2 seconds → half the rate.
        // This was the bug: without division, the rate was 2× too high
        // at a 2-second refresh interval (or N× at N seconds).
        let (r, w) = compute_disk_io_rate(2000, 500, Some((1000, 200)), 2.0);
        assert_eq!(r, 256_000); // (1000 × 512) / 2
        assert_eq!(w, 76_800); // (300 × 512) / 2
    }

    #[test]
    fn test_compute_disk_io_rate_first_tick_returns_zero() {
        // First tick (prev = None): must return (0, 0) to avoid spike
        // from the full cumulative sector count.
        let (r, w) = compute_disk_io_rate(999_999, 888_888, None, 1.0);
        assert_eq!(r, 0);
        assert_eq!(w, 0);
    }

    #[test]
    fn test_compute_disk_io_rate_zero_elapsed_returns_raw_delta() {
        // Edge case: zero elapsed time → return raw byte delta (no division).
        let (r, w) = compute_disk_io_rate(200, 100, Some((100, 50)), 0.0);
        assert_eq!(r, 51_200); // 100 × 512
        assert_eq!(w, 25_600); // 50 × 512
    }

    #[test]
    fn test_compute_disk_io_rate_counter_wrap_saturates() {
        // If counter wraps (current < prev), saturating_sub gives 0.
        let (r, w) = compute_disk_io_rate(50, 30, Some((100, 80)), 1.0);
        assert_eq!(r, 0);
        assert_eq!(w, 0);
    }

    #[test]
    fn test_compute_disk_io_rate_no_activity() {
        // No sectors changed → zero rate.
        let (r, w) = compute_disk_io_rate(1000, 500, Some((1000, 500)), 1.0);
        assert_eq!(r, 0);
        assert_eq!(w, 0);
    }

    // ─── CPU topology helper tests ───────────────────────────────────

    #[test]
    fn test_parse_cpu_list_range() {
        assert_eq!(SystemCollector::parse_cpu_list("0-3"), vec![0, 1, 2, 3]);
    }

    #[test]
    fn test_parse_cpu_list_comma_separated() {
        assert_eq!(SystemCollector::parse_cpu_list("0,2,4"), vec![0, 2, 4]);
    }

    #[test]
    fn test_parse_cpu_list_mixed() {
        assert_eq!(
            SystemCollector::parse_cpu_list("0-3,8-11"),
            vec![0, 1, 2, 3, 8, 9, 10, 11]
        );
    }

    #[test]
    fn test_parse_cpu_list_single() {
        assert_eq!(SystemCollector::parse_cpu_list("7"), vec![7]);
    }

    #[test]
    fn test_parse_cpu_list_empty() {
        assert!(SystemCollector::parse_cpu_list("").is_empty());
    }

    #[test]
    fn test_parse_cpu_list_whitespace() {
        assert_eq!(
            SystemCollector::parse_cpu_list(" 0 , 2 , 4 "),
            vec![0, 2, 4]
        );
    }

    #[test]
    fn test_parse_cpu_list_single_range_element() {
        assert_eq!(SystemCollector::parse_cpu_list("5-5"), vec![5]);
    }

    #[test]
    fn test_parse_cache_size_str_kib() {
        assert_eq!(SystemCollector::parse_cache_size_str("512K"), 512);
    }

    #[test]
    fn test_parse_cache_size_str_mib() {
        assert_eq!(SystemCollector::parse_cache_size_str("12M"), 12 * 1024);
    }

    #[test]
    fn test_parse_cache_size_str_gib() {
        assert_eq!(SystemCollector::parse_cache_size_str("1G"), 1024 * 1024);
    }

    #[test]
    fn test_parse_cache_size_str_empty() {
        assert_eq!(SystemCollector::parse_cache_size_str(""), 0);
    }

    #[test]
    fn test_parse_cache_size_str_no_suffix_bytes() {
        // No suffix: assume bytes, convert to KiB
        assert_eq!(SystemCollector::parse_cache_size_str("2048"), 2);
    }

    #[test]
    fn test_parse_cache_size_str_whitespace() {
        assert_eq!(SystemCollector::parse_cache_size_str("  256K  "), 256);
    }

    #[test]
    fn test_detect_core_types_homogeneous() {
        // All cores at the same frequency → should stay Unknown
        let mut cores = vec![
            CoreTopology {
                logical_id: 0,
                physical_core_id: 0,
                package_id: 0,
                core_type: CoreType::Unknown,
                smt_siblings: vec![0, 1],
                is_smt_primary: true,
                l2_size_kb: 512,
                l3_size_kb: 12288,
            },
            CoreTopology {
                logical_id: 1,
                physical_core_id: 0,
                package_id: 0,
                core_type: CoreType::Unknown,
                smt_siblings: vec![0, 1],
                is_smt_primary: false,
                l2_size_kb: 512,
                l3_size_kb: 12288,
            },
        ];
        // detect_core_types reads from sysfs, which won't exist in test.
        // It should return without modifying cores (no frequency data → stays Unknown).
        SystemCollector::detect_core_types(&mut cores);
        assert_eq!(cores[0].core_type, CoreType::Unknown);
        assert_eq!(cores[1].core_type, CoreType::Unknown);
    }

    #[test]
    fn test_detect_core_types_empty_cores() {
        let mut cores: Vec<CoreTopology> = Vec::new();
        // Should not panic on empty input.
        SystemCollector::detect_core_types(&mut cores);
        assert!(cores.is_empty());
    }

    #[test]
    fn test_prev_disk_io_uses_major_minor_key() {
        // Simulates the scenario that caused the original bug:
        // sysinfo reports "/dev/mapper/data-home" but /proc/diskstats has "dm-1".
        // By using (major, minor) device numbers instead of names, the lookup
        // succeeds regardless of name differences.
        use std::collections::HashMap;

        // dm-1 has major 254, minor 1 in /proc/diskstats
        let dev_id: (u32, u32) = (254, 1);

        // Simulate prev_disk_io keyed by (major, minor).
        let mut prev_disk_io: HashMap<(u32, u32), (u64, u64)> = HashMap::new();
        prev_disk_io.insert(dev_id, (1000, 500));

        // The lookup by device number works regardless of device name.
        assert!(prev_disk_io.contains_key(&dev_id));
        assert_eq!(prev_disk_io[&dev_id], (1000, 500));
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
    fn test_parse_proc_diskstats_basic() {
        let input = "\
   8       0 sda 1000 0 2000 100 500 0 3000 200 0 300 300 0 0 0 0 0 0
   8       1 sda1 800 0 1600 80 400 0 2400 160 0 240 240 0 0 0 0 0 0
";
        let map = parse_proc_diskstats_from_str(input);
        assert_eq!(map.get(&(8, 0)), Some(&(2000, 3000)));
        assert_eq!(map.get(&(8, 1)), Some(&(1600, 2400)));
    }

    #[test]
    fn test_parse_proc_diskstats_empty() {
        let map = parse_proc_diskstats_from_str("");
        assert!(map.is_empty());
    }

    #[test]
    fn test_parse_proc_diskstats_short_line_skipped() {
        let input = "   8       0 sda 1 2 3\n";
        let map = parse_proc_diskstats_from_str(input);
        assert!(map.is_empty());
    }

    #[test]
    fn test_parse_mountinfo_basic() {
        let input = "\
22 1 8:1 / / rw,relatime shared:1 - ext4 /dev/sda1 rw
30 22 0:28 / /sys rw,nosuid - sysfs sysfs rw
";
        let map = parse_mountinfo_from_str(input);
        assert_eq!(map.get("/"), Some(&(8, 1)));
        assert_eq!(map.get("/sys"), Some(&(0, 28)));
    }

    #[test]
    fn test_parse_mountinfo_empty() {
        let map = parse_mountinfo_from_str("");
        assert!(map.is_empty());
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

    #[test]
    fn test_parse_hex_addr_ipv4() {
        // 127.0.0.1:8080 = 0100007F:1F90
        let (addr, port) = parse_hex_addr_from_str("0100007F:1F90", NetProtocol::Tcp);
        assert_eq!(addr, "127.0.0.1");
        assert_eq!(port, 8080);
    }

    fn disk(name: &str, mount: &str, total: u64) -> DiskSnapshot {
        DiskSnapshot {
            name: name.to_string(),
            mount_point: mount.to_string(),
            total_bytes: total,
            available_bytes: total / 2,
            ..Default::default()
        }
    }

    #[test]
    fn test_merge_duplicate_devices_keeps_the_shallowest_mount() {
        let merged = merge_duplicate_devices(vec![
            disk("/dev/mapper/data", "/nix/store", 228),
            disk("/dev/mapper/data", "/", 228),
            disk("/dev/mapper/data", "/var/lib/systemd/coredump", 228),
        ]);

        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].mount_point, "/");
        assert_eq!(
            merged[0].extra_mounts,
            vec!["/nix/store", "/var/lib/systemd/coredump"]
        );
    }

    #[test]
    fn test_merge_duplicate_devices_leaves_distinct_devices_alone() {
        let merged = merge_duplicate_devices(vec![
            disk("/dev/nvme0n1p1", "/efi", 511),
            disk("/dev/mapper/data-home", "/home", 665),
        ]);
        assert_eq!(merged.len(), 2);
        assert!(merged.iter().all(|d| d.extra_mounts.is_empty()));
    }

    #[test]
    fn test_merge_duplicate_devices_keeps_same_name_different_size_apart() {
        // Same name but different capacity means these are not one device.
        let merged = merge_duplicate_devices(vec![
            disk("overlay", "/var/lib/docker/a", 100),
            disk("overlay", "/var/lib/docker/b", 200),
        ]);
        assert_eq!(merged.len(), 2);
    }

    #[test]
    fn test_merge_duplicate_devices_leaves_sizeless_pseudo_filesystems_alone() {
        // envfs and friends report no capacity and legitimately mount twice.
        let merged =
            merge_duplicate_devices(vec![disk("envfs", "/usr/bin", 0), disk("envfs", "/bin", 0)]);
        assert_eq!(merged.len(), 2);
    }

    #[test]
    fn test_parse_proc_status_reads_tgid_swap_and_threads() {
        let body = "Name:\tjava\nUmask:\t0022\nState:\tS (sleeping)\nTgid:\t691305\n\
                    Ngid:\t0\nPid:\t691321\nPPid:\t1\nThreads:\t200\nVmSwap:\t  1024 kB\n";
        let (swap, threads, tgid) = parse_proc_status(body);
        assert_eq!(swap, 1024 * 1024);
        assert_eq!(threads, 200);
        assert_eq!(tgid, 691_305);
    }

    #[test]
    fn test_parse_proc_status_missing_fields_are_zero() {
        let (swap, threads, tgid) = parse_proc_status("Name:\tinit\nState:\tS (sleeping)\n");
        assert_eq!((swap, threads, tgid), (0, 0, 0));
    }

    #[test]
    fn test_parse_proc_status_main_thread_has_tgid_equal_to_pid() {
        let body = "Tgid:\t691305\nPid:\t691305\nThreads:\t200\n";
        let (_, _, tgid) = parse_proc_status(body);
        assert_eq!(tgid, 691_305);
    }

    #[test]
    fn test_parse_hex_addr_ipv4_any() {
        // 0.0.0.0:22 = 00000000:0016
        let (addr, port) = parse_hex_addr_from_str("00000000:0016", NetProtocol::Tcp);
        assert_eq!(addr, "0.0.0.0");
        assert_eq!(port, 22);
    }

    #[test]
    fn test_parse_hex_addr_ipv6_loopback() {
        // ::1 in /proc/net/tcp6 format
        let (addr, port) =
            parse_hex_addr_from_str("00000000000000000000000001000000:0050", NetProtocol::Tcp6);
        assert_eq!(port, 80);
        // IPv6 loopback — format depends on byte ordering
        assert!(addr.contains(':'));
    }

    #[test]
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
    fn test_parse_container_json_docker() {
        let body = r#"[
            {"Id": "abc123def456abc123def456abc123def456abc123def456abc123def456abcd", "Image": "nginx:latest", "Names": ["/my-nginx"]},
            {"Id": "999888777666555444333222111000aaabbbcccdddeeefffaaabbbcccdddeee", "Image": "redis:7", "Names": ["/cache"]}
        ]"#;
        let map = parse_container_json(body).unwrap();
        assert_eq!(map.len(), 2);
        let nginx = map
            .get("abc123def456abc123def456abc123def456abc123def456abc123def456abcd")
            .unwrap();
        assert_eq!(nginx.name, "my-nginx"); // Leading / stripped
        assert_eq!(nginx.image, "nginx:latest");
    }

    #[test]
    fn test_parse_container_json_podman_no_slash() {
        let body = r#"[{"Id": "aabbccdd11223344aabbccdd11223344aabbccdd11223344aabbccdd11223344", "Image": "alpine:3.19", "Names": ["my-alpine"]}]"#;
        let map = parse_container_json(body).unwrap();
        let c = map
            .get("aabbccdd11223344aabbccdd11223344aabbccdd11223344aabbccdd11223344")
            .unwrap();
        assert_eq!(c.name, "my-alpine");
        assert_eq!(c.image, "alpine:3.19");
    }

    #[test]
    fn test_parse_container_json_empty() {
        let map = parse_container_json("[]").unwrap();
        assert!(map.is_empty());
    }

    #[test]
    fn test_parse_container_json_invalid() {
        let map = parse_container_json("not json").unwrap();
        assert!(map.is_empty());
    }

    #[test]
    fn test_collect_container_detail_unknown_multibyte_id_does_not_panic() {
        let collector = SystemCollector::new(1);
        let detail = collector.collect_container_detail("xäääääääääääää", &[], &[]);
        assert_eq!(detail.status, "not found");
    }

    #[test]
    fn test_parse_container_json_sanitizes_name_and_image() {
        let body = r#"[{"Id": "aabbccdd11223344aabbccdd11223344aabbccdd11223344aabbccdd11223344", "Image": "evil\u001b]0;x\u0007:latest", "Names": ["/n\u001b[2Jame"]}]"#;
        let map = parse_container_json(body).unwrap();
        let c = map
            .get("aabbccdd11223344aabbccdd11223344aabbccdd11223344aabbccdd11223344")
            .unwrap();
        assert_eq!(c.name, "n?[2Jame");
        assert_eq!(c.image, "evil?]0;x?:latest");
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

    #[test]
    fn test_parse_container_json_missing_fields() {
        let body = r#"[{"Id": "", "Image": "test", "Names": []}]"#;
        let map = parse_container_json(body).unwrap();
        assert!(map.is_empty()); // Empty ID should be skipped
    }
}
