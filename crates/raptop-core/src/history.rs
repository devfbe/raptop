//! # 📈 History
//!
//! Ring buffers of recent values for the graphs and sparklines a frontend
//! draws, filled from one [`SystemSnapshot`] after another.
//!
//! Series of things that come and go — network interfaces (every container
//! adds a veth), mounts, GPUs (an eGPU is unplugged) — are dropped once they
//! have not been seen for [`History::FORGET_AFTER`] snapshots, so the
//! buffers do not grow without bound on a busy host.

use std::collections::VecDeque;

use crate::models::{GpuSnapshot, SystemSnapshot};

/// Per-key series, e.g. one per network interface.
#[derive(Debug, Clone)]
struct KeyedSeries<T> {
    /// `(key, values)`, in the order the keys first appeared.
    series: Vec<(String, VecDeque<T>)>,
    /// When each key was last seen, by snapshot number (same order).
    last_seen: Vec<u64>,
}

impl<T> Default for KeyedSeries<T> {
    fn default() -> Self {
        Self {
            series: Vec::new(),
            last_seen: Vec::new(),
        }
    }
}

impl<T> KeyedSeries<T> {
    /// Append `value` to the series of `key`, unless snapshot `tick`
    /// already added one to it (two entries sharing a key).
    fn push(&mut self, key: &str, value: T, tick: u64, depth: usize) {
        match self.series.iter().position(|(name, _)| name == key) {
            Some(index) => {
                if self.last_seen[index] == tick {
                    return;
                }
                self.last_seen[index] = tick;
                push_bounded(&mut self.series[index].1, value, depth);
            }
            None => {
                let mut values = VecDeque::with_capacity(depth.min(64));
                push_bounded(&mut values, value, depth);
                self.series.push((key.to_string(), values));
                self.last_seen.push(tick);
            }
        }
    }

    /// The series of `key`.
    fn get(&self, key: &str) -> Option<&VecDeque<T>> {
        self.series
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, values)| values)
    }

    /// Drop the series not seen since snapshot `oldest_kept`.
    fn forget_before(&mut self, oldest_kept: u64) {
        let mut index = 0;
        while index < self.series.len() {
            if self.last_seen[index] < oldest_kept {
                self.series.remove(index);
                self.last_seen.remove(index);
            } else {
                index += 1;
            }
        }
    }
}

/// 🎮 One GPU's readings at one snapshot, for its charts. All `None` while
/// the GPU sleeps, so a chart shows a gap rather than a made-up zero.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GpuSample {
    /// How busy the GPU was, in percent.
    pub busy: Option<f32>,
    /// Video memory in use, in percent of the total.
    pub vram_percent: Option<f32>,
    /// Temperature in °C.
    pub temperature: Option<f32>,
    /// Power draw in watts.
    pub power_watts: Option<f32>,
    /// Graphics clock in MHz, while awake ([`GpuSnapshot::awake_mhz`]).
    pub graphics_mhz: Option<f32>,
}

impl GpuSample {
    /// The sample of `gpu`'s readings.
    pub fn of(gpu: &GpuSnapshot) -> Self {
        if gpu.is_asleep() {
            return Self::default();
        }
        Self {
            busy: gpu.busy_percent,
            vram_percent: match (gpu.vram_used_bytes, gpu.vram_total_bytes) {
                (Some(used), Some(total)) if total > 0 => {
                    Some((used as f64 * 100.0 / total as f64) as f32)
                }
                _ => None,
            },
            temperature: gpu.temperature.map(|temperature| temperature.celsius),
            power_watts: gpu.power_watts,
            graphics_mhz: gpu.awake_mhz().map(|mhz| mhz as f32),
        }
    }
}

/// Append `value`, dropping the oldest values beyond `depth`.
fn push_bounded<T>(values: &mut VecDeque<T>, value: T, depth: usize) {
    while values.len() >= depth.max(1) {
        values.pop_front();
    }
    values.push_back(value);
}

/// 📈 Recent values of the metrics frontends graph over time.
///
/// # Examples
///
/// ```
/// use raptop_core::history::History;
/// use raptop_core::models::SystemSnapshot;
///
/// let mut history = History::new(60);
/// let mut snapshot = SystemSnapshot::default();
/// snapshot.cpu.global_usage_percent = 12.5;
/// history.record(&snapshot);
/// assert_eq!(history.global_cpu().back(), Some(&12.5));
/// ```
#[derive(Debug, Clone)]
pub struct History {
    depth: usize,
    /// Snapshots recorded so far.
    tick: u64,
    global_cpu: VecDeque<f32>,
    usr: VecDeque<f32>,
    sys: VecDeque<f32>,
    idle: VecDeque<f32>,
    iowait: VecDeque<f32>,
    steal: VecDeque<f32>,
    net_rx: KeyedSeries<u64>,
    net_tx: KeyedSeries<u64>,
    disk_read: KeyedSeries<u64>,
    disk_write: KeyedSeries<u64>,
    gpus: KeyedSeries<GpuSample>,
}

impl History {
    /// How many snapshots a network interface, mount or GPU may be missing
    /// before its series is dropped.
    pub const FORGET_AFTER: u64 = 30;

    /// An empty history keeping the last `depth` values of each series.
    pub fn new(depth: usize) -> Self {
        Self {
            depth,
            tick: 0,
            global_cpu: VecDeque::new(),
            usr: VecDeque::new(),
            sys: VecDeque::new(),
            idle: VecDeque::new(),
            iowait: VecDeque::new(),
            steal: VecDeque::new(),
            net_rx: KeyedSeries::default(),
            net_tx: KeyedSeries::default(),
            disk_read: KeyedSeries::default(),
            disk_write: KeyedSeries::default(),
            gpus: KeyedSeries::default(),
        }
    }

    /// How many values each series keeps.
    pub fn depth(&self) -> usize {
        self.depth
    }

    /// Add the values of `snapshot`.
    pub fn record(&mut self, snapshot: &SystemSnapshot) {
        self.tick += 1;
        let (tick, depth) = (self.tick, self.depth);

        let cpu = &snapshot.cpu;
        push_bounded(&mut self.global_cpu, cpu.global_usage_percent, depth);
        push_bounded(&mut self.usr, cpu.global_usr_percent, depth);
        push_bounded(&mut self.sys, cpu.global_sys_percent, depth);
        push_bounded(&mut self.idle, cpu.global_idle_percent, depth);
        push_bounded(&mut self.iowait, cpu.global_iowait_percent, depth);
        push_bounded(&mut self.steal, cpu.global_steal_percent, depth);

        for net in &snapshot.networks {
            let name = &net.interface_name;
            self.net_rx.push(name, net.rx_bytes_per_sec, tick, depth);
            self.net_tx.push(name, net.tx_bytes_per_sec, tick, depth);
        }
        for disk in &snapshot.disks {
            let mount = &disk.mount_point;
            self.disk_read
                .push(mount, disk.read_bytes_per_sec, tick, depth);
            self.disk_write
                .push(mount, disk.write_bytes_per_sec, tick, depth);
        }

        for gpu in &snapshot.gpus {
            self.gpus
                .push(gpu.history_key(), GpuSample::of(gpu), tick, depth);
        }

        let oldest_kept = tick.saturating_sub(Self::FORGET_AFTER);
        for series in [
            &mut self.net_rx,
            &mut self.net_tx,
            &mut self.disk_read,
            &mut self.disk_write,
        ] {
            series.forget_before(oldest_kept);
        }
        self.gpus.forget_before(oldest_kept);
    }

    /// Overall CPU usage in percent.
    pub fn global_cpu(&self) -> &VecDeque<f32> {
        &self.global_cpu
    }

    /// CPU time in user space (user + nice), in percent.
    pub fn usr(&self) -> &VecDeque<f32> {
        &self.usr
    }

    /// CPU time in the kernel (system + irq + softirq), in percent.
    pub fn sys(&self) -> &VecDeque<f32> {
        &self.sys
    }

    /// Idle CPU time (not counting I/O wait), in percent.
    pub fn idle(&self) -> &VecDeque<f32> {
        &self.idle
    }

    /// CPU time waiting for I/O, in percent.
    pub fn iowait(&self) -> &VecDeque<f32> {
        &self.iowait
    }

    /// CPU time stolen by the hypervisor, in percent.
    pub fn steal(&self) -> &VecDeque<f32> {
        &self.steal
    }

    /// Bytes/s received, per network interface name.
    pub fn net_rx(&self) -> &[(String, VecDeque<u64>)] {
        &self.net_rx.series
    }

    /// Bytes/s sent, per network interface name.
    pub fn net_tx(&self) -> &[(String, VecDeque<u64>)] {
        &self.net_tx.series
    }

    /// Bytes/s read, per mount point.
    pub fn disk_read(&self) -> &[(String, VecDeque<u64>)] {
        &self.disk_read.series
    }

    /// Bytes/s written, per mount point.
    pub fn disk_write(&self) -> &[(String, VecDeque<u64>)] {
        &self.disk_write.series
    }

    /// The samples of the GPU with [`GpuSnapshot::history_key`] `key`,
    /// oldest first.
    pub fn gpu(&self, key: &str) -> Option<&VecDeque<GpuSample>> {
        self.gpus.get(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{
        DiskSnapshot, GpuPowerState, GpuSnapshot, GpuTemperature, GpuTemperatureSource,
        NetworkSnapshot,
    };

    fn gpu(slot: &str, busy: f32) -> GpuSnapshot {
        GpuSnapshot {
            pci_slot: Some(slot.to_string()),
            busy_percent: Some(busy),
            vram_used_bytes: Some(2),
            vram_total_bytes: Some(8),
            temperature: Some(GpuTemperature {
                celsius: 61.0,
                source: GpuTemperatureSource::Gpu,
            }),
            power_watts: Some(120.0),
            graphics_mhz: Some(1800),
            ..GpuSnapshot::default()
        }
    }

    fn with_gpus(gpus: Vec<GpuSnapshot>) -> SystemSnapshot {
        SystemSnapshot {
            gpus,
            ..Default::default()
        }
    }

    fn with_interfaces(names: &[&str]) -> SystemSnapshot {
        SystemSnapshot {
            networks: names
                .iter()
                .map(|name| NetworkSnapshot {
                    interface_name: name.to_string(),
                    rx_bytes_per_sec: 10,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    fn names(series: &[(String, VecDeque<u64>)]) -> Vec<&str> {
        series.iter().map(|(name, _)| name.as_str()).collect()
    }

    #[test]
    fn test_history_respects_depth() {
        let mut history = History::new(3);
        for i in 0..10 {
            let mut snapshot = SystemSnapshot::default();
            snapshot.cpu.global_usage_percent = i as f32;
            history.record(&snapshot);
        }
        assert_eq!(history.global_cpu(), &VecDeque::from([7.0, 8.0, 9.0]));
    }

    #[test]
    fn test_history_forgets_interfaces_that_are_gone() {
        // Every container start adds a veth; they must not pile up forever.
        let mut history = History::new(300);
        history.record(&with_interfaces(&["eth0", "veth1a2b"]));
        for _ in 0..History::FORGET_AFTER {
            history.record(&with_interfaces(&["eth0"]));
        }
        assert_eq!(names(history.net_rx()), vec!["eth0", "veth1a2b"]);
        history.record(&with_interfaces(&["eth0"]));
        assert_eq!(names(history.net_rx()), vec!["eth0"]);
        assert_eq!(names(history.net_tx()), vec!["eth0"]);
    }

    #[test]
    fn test_gpu_history_records_a_sample_per_snapshot() {
        let mut history = History::new(300);
        history.record(&with_gpus(vec![gpu("0000:01:00.0", 10.0)]));
        history.record(&with_gpus(vec![gpu("0000:01:00.0", 90.0)]));
        let samples = history.gpu("0000:01:00.0").expect("series");
        assert_eq!(samples.len(), 2);
        let last = samples.back().expect("sample");
        assert_eq!(last.busy, Some(90.0));
        assert_eq!(last.vram_percent, Some(25.0));
        assert_eq!(last.temperature, Some(61.0));
        assert_eq!(last.power_watts, Some(120.0));
        assert_eq!(last.graphics_mhz, Some(1800.0));
    }

    #[test]
    fn test_gpu_history_takes_the_requested_clock_when_caught_in_rc6() {
        // An idle Intel iGPU naps between frames and reads 0 MHz; the
        // clock it runs at while awake is the requested one.
        let mut napping = gpu("0000:00:02.0", 3.0);
        napping.graphics_mhz = Some(0);
        napping.requested_mhz = Some(500);
        assert_eq!(GpuSample::of(&napping).graphics_mhz, Some(500.0));
    }

    #[test]
    fn test_gpu_history_records_a_gap_while_asleep() {
        let mut history = History::new(300);
        let mut asleep = gpu("0000:01:00.0", 10.0);
        asleep.power_state = GpuPowerState::Suspended;
        history.record(&with_gpus(vec![asleep]));
        let samples = history.gpu("0000:01:00.0").expect("series");
        assert_eq!(samples.back(), Some(&GpuSample::default()));
    }

    #[test]
    fn test_gpu_history_forgets_gpus_that_are_gone() {
        let mut history = History::new(300);
        history.record(&with_gpus(vec![gpu("a", 1.0), gpu("b", 1.0)]));
        for _ in 0..=History::FORGET_AFTER {
            history.record(&with_gpus(vec![gpu("a", 1.0)]));
        }
        assert!(history.gpu("a").is_some());
        assert!(history.gpu("b").is_none());
    }

    #[test]
    fn test_history_adds_one_value_per_key_and_snapshot() {
        // Two mounts of one device share a name but not a mount point; two
        // entries with the same key must not push twice in one snapshot.
        let disk = |mount: &str| DiskSnapshot {
            name: "overlay".to_string(),
            mount_point: mount.to_string(),
            read_bytes_per_sec: 5,
            ..Default::default()
        };
        let snapshot = SystemSnapshot {
            disks: vec![disk("/a"), disk("/b"), disk("/a")],
            ..Default::default()
        };
        let mut history = History::new(300);
        history.record(&snapshot);
        history.record(&snapshot);
        assert_eq!(names(history.disk_read()), vec!["/a", "/b"]);
        assert!(
            history
                .disk_read()
                .iter()
                .all(|(_, values)| values.len() == 2)
        );
    }
}
