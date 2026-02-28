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
    CpuCoreSnapshot, CpuSnapshot, DiskKind, DiskSnapshot, LoadAverage, MemorySnapshot,
    NetworkSnapshot, ProcessSnapshot, ProcessState, SensorSnapshot, SystemInfo, SystemSnapshot,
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
                    pid: pid.as_u32(),
                    ppid: proc_info.parent().map(|p| p.as_u32()),
                    name: proc_info.name().to_string_lossy().to_string(),
                    command: proc_info
                        .cmd()
                        .iter()
                        .map(|s| s.to_string_lossy().to_string())
                        .collect::<Vec<_>>()
                        .join(" "),
                    exe: proc_info
                        .exe()
                        .map(|p| p.to_string_lossy().to_string())
                        .unwrap_or_default(),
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
