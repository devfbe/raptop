//! # 🎮 GPUs
//!
//! Collects every GPU the machine has into vendor-neutral
//! [`GpuSnapshot`]s. The DRM cards under `/sys/class/drm` and the PCI
//! devices bound to `nvidia` are listed now and then; each vendor's
//! submodule reads the GPUs of its drivers:
//!
//! - [`intel`] — `i915` and `xe`
//! - [`amd`] — `amdgpu`
//! - [`nvidia`] — `nvidia`, through NVML
//!
//! The result lists integrated GPUs first, then the others by PCI slot.

mod amd;
mod intel;
mod nvidia;
mod sysfs;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::models::{GpuSnapshot, ProcessSnapshot};
use crate::sanitize::sanitize_display;

pub(super) use intel::add_package_temperature;

/// How many refreshes the list of cards is reused before `/sys/class/drm`
/// is listed again.
const RESCAN_EVERY: u32 = 30;

/// Idle readings in a row after which a dGPU that runtime PM may power
/// down is read less often.
const IDLE_READINGS_BEFORE_BACKOFF: u32 = 3;

/// How often, in refreshes, an idle dGPU that runtime PM may power down is
/// read: reading it every second would keep it from ever powering down.
const IDLE_READ_EVERY: u32 = 30;

/// Where the GPUs are listed in sysfs.
#[derive(Debug, Clone)]
pub(super) struct GpuRoots {
    /// The DRM cards: `/sys/class/drm`.
    pub(super) drm: PathBuf,
    /// The PCI devices bound to `nvidia`: `/sys/bus/pci/drivers/nvidia`.
    pub(super) nvidia_driver: PathBuf,
}

/// Keeps the list of DRM cards and each vendor's state between refreshes.
#[derive(Debug, Default)]
pub(super) struct GpuTracker {
    intel: intel::IntelTracker,
    /// The cards driven by `amdgpu`.
    amd: Vec<sysfs::DrmCard>,
    /// The PCI devices bound to `nvidia`.
    nvidia_gpus: Vec<sysfs::PciGpu>,
    nvidia: nvidia::NvidiaTracker,
    /// Spaces out the readings of idle dGPUs that may power down.
    idle: IdleBackoff,
    /// Refreshes left until the cards are listed again.
    until_rescan: u32,
}

/// Spaces out the readings of an idle dGPU whose runtime PM may power it
/// down (`power/control` is `auto`): every sysfs or NVML reading counts as
/// use and restarts its autosuspend timer, so reading it every refresh
/// would keep it awake for good. Once it has been idle (busy under 1 %, no
/// processes) for [`IDLE_READINGS_BEFORE_BACKOFF`] readings, it is read
/// every [`IDLE_READ_EVERY`] refreshes, and its last reading stands in
/// between. Whether it went to sleep is checked every refresh: that file
/// does not wake it.
#[derive(Debug, Default)]
struct IdleBackoff {
    /// By PCI slot.
    gpus: HashMap<String, IdleState>,
}

/// One dGPU's idle streak and last reading.
#[derive(Debug, Default)]
struct IdleState {
    /// Idle readings in a row.
    streak: u32,
    /// Refreshes left in which the last reading stands in.
    skip: u32,
    last: GpuSnapshot,
}

impl IdleBackoff {
    /// The last reading of the dGPU at `slot`, if it is not to be read
    /// this refresh.
    fn stand_in(&mut self, slot: &str, device_dir: &Path) -> Option<GpuSnapshot> {
        let state = self.gpus.get_mut(slot)?;
        if state.skip == 0 || sysfs::is_suspended(device_dir) || !sysfs::may_power_down(device_dir)
        {
            return None;
        }
        state.skip -= 1;
        Some(state.last.clone())
    }

    /// Take a fresh reading of the dGPU at `slot`.
    fn record(&mut self, slot: &str, gpu: &GpuSnapshot) {
        let state = self.gpus.entry(slot.to_string()).or_default();
        let idle = !gpu.is_asleep()
            && gpu.busy_percent.is_none_or(|busy| busy < 1.0)
            && gpu.processes.is_empty();
        state.streak = if idle {
            state.streak.saturating_add(1)
        } else {
            0
        };
        state.skip = if state.streak >= IDLE_READINGS_BEFORE_BACKOFF {
            IDLE_READ_EVERY - 1
        } else {
            0
        };
        state.last = gpu.clone();
    }

    /// Forget the dGPUs not among `slots`.
    fn keep_only(&mut self, slots: &[&str]) {
        self.gpus.retain(|slot, _| slots.contains(&slot.as_str()));
    }
}

impl GpuTracker {
    /// A tracker reading NVIDIA GPUs through `source` instead of NVML.
    #[cfg(test)]
    fn with_nvidia_source(source: Box<dyn nvidia::NvidiaSource>) -> Self {
        Self {
            nvidia: nvidia::NvidiaTracker::new(source),
            ..Self::default()
        }
    }

    /// Read every GPU found under `roots` at `now`.
    /// `details` adds the readings that take long (NVIDIA PCIe throughput).
    pub(super) fn collect(
        &mut self,
        roots: &GpuRoots,
        now: Instant,
        details: bool,
    ) -> Vec<GpuSnapshot> {
        if self.until_rescan == 0 {
            let cards = sysfs::list_drm_cards(&roots.drm);
            self.intel.update(&cards);
            self.amd = cards
                .iter()
                .filter(|card| card.driver == "amdgpu")
                .cloned()
                .collect();
            self.nvidia_gpus = sysfs::list_bound_devices(&roots.nvidia_driver, "nvidia", &cards);
            let slots: Vec<&str> = self
                .amd
                .iter()
                .filter_map(|card| card.pci_slot.as_deref())
                .chain(self.nvidia_gpus.iter().map(|gpu| gpu.slot.as_str()))
                .collect();
            self.idle.keep_only(&slots);
            self.until_rescan = RESCAN_EVERY;
        }
        self.until_rescan -= 1;

        let mut gpus = self.intel.collect(now);
        for card in &self.amd {
            let slot = card.pci_slot.as_deref().unwrap_or(card.name.as_str());
            match self.idle.stand_in(slot, &card.dir.join("device")) {
                Some(last) => gpus.push(last),
                None => {
                    let gpu = amd::read(card);
                    self.idle.record(slot, &gpu);
                    gpus.push(gpu);
                }
            }
        }

        let mut due = Vec::with_capacity(self.nvidia_gpus.len());
        for gpu in &self.nvidia_gpus {
            match self.idle.stand_in(&gpu.slot, &gpu.device_dir) {
                Some(last) => gpus.push(last),
                None => due.push(gpu.clone()),
            }
        }
        // With every NVIDIA GPU standing in, leave NVML as it is.
        if !due.is_empty() || self.nvidia_gpus.is_empty() {
            for gpu in self.nvidia.collect(&due, details) {
                if let Some(slot) = gpu.pci_slot.as_deref() {
                    self.idle.record(slot, &gpu);
                }
                gpus.push(gpu);
            }
        }
        gpus.sort_by(|a, b| (!a.integrated, &a.pci_slot).cmp(&(!b.integrated, &b.pci_slot)));
        gpus
    }
}

/// Name the processes using each GPU after the process list, by PID.
pub(super) fn add_process_names(gpus: &mut [GpuSnapshot], processes: &[ProcessSnapshot]) {
    for process in gpus.iter_mut().flat_map(|gpu| gpu.processes.iter_mut()) {
        if let Some(known) = processes.iter().find(|known| known.pid == process.pid) {
            process.name = sanitize_display(&known.name).into_owned();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::sysfs::testing::{card, pci_device, roots, write};
    use super::*;
    use crate::models::{GpuProcess, GpuProcessKind, GpuVendor, ProcessSnapshot};

    #[test]
    fn test_amd_cards_are_collected_after_the_integrated_gpu() {
        let root = tempfile::tempdir().expect("tempdir");
        let amd = card(root.path(), "card0", "0000:03:00.0", "amdgpu");
        write(&amd, "device/gpu_busy_percent", "10");
        card(root.path(), "card1", "0000:00:02.0", "i915");

        let gpus = GpuTracker::default().collect(&roots(root.path()), Instant::now(), false);

        let vendors: Vec<_> = gpus
            .iter()
            .map(|gpu| (gpu.vendor, gpu.integrated))
            .collect();
        assert_eq!(vendors, [(GpuVendor::Intel, true), (GpuVendor::Amd, false)]);
        assert_eq!(gpus[1].busy_percent, Some(10.0));
    }

    /// An NVIDIA source whose library never loads.
    struct MissingNvml;

    impl nvidia::NvidiaSource for MissingNvml {
        fn open(&mut self) -> Result<(), String> {
            Err("not installed".into())
        }
        fn close(&mut self) {}
        fn is_open(&self) -> bool {
            false
        }
        fn read(&mut self, _: &str, _: bool) -> Option<GpuSnapshot> {
            None
        }
    }

    #[test]
    fn test_nvidia_cards_are_collected_after_the_integrated_gpu() {
        let root = tempfile::tempdir().expect("tempdir");
        card(root.path(), "card0", "0000:56:00.0", "nvidia");
        card(root.path(), "card1", "0000:00:02.0", "i915");
        let mut tracker = GpuTracker::with_nvidia_source(Box::new(MissingNvml));

        let gpus = tracker.collect(&roots(root.path()), Instant::now(), false);

        let vendors: Vec<_> = gpus.iter().map(|gpu| gpu.vendor).collect();
        assert_eq!(vendors, [GpuVendor::Intel, GpuVendor::Nvidia]);
        assert!(gpus[1].nvml_unavailable);
    }

    #[test]
    fn test_nvidia_gpus_without_a_drm_card_are_collected() {
        // A headless CUDA server: `nvidia` is bound, `nvidia_drm` is not
        // loaded, so there is no DRM card.
        let root = tempfile::tempdir().expect("tempdir");
        pci_device(root.path(), "0000:65:00.0", "nvidia");
        let mut tracker = GpuTracker::with_nvidia_source(Box::new(MissingNvml));

        let gpus = tracker.collect(&roots(root.path()), Instant::now(), false);

        assert_eq!(gpus.len(), 1);
        assert_eq!(gpus[0].vendor, GpuVendor::Nvidia);
        assert_eq!(gpus[0].pci_slot.as_deref(), Some("0000:65:00.0"));
        assert_eq!(gpus[0].card, None);
    }

    /// An idle AMD dGPU at `0000:03:00.0` whose runtime PM is `control`.
    fn idle_amd(root: &std::path::Path, control: &str) -> std::path::PathBuf {
        let dir = card(root, "card0", "0000:03:00.0", "amdgpu");
        write(&dir, "device/gpu_busy_percent", "0");
        write(&dir, "device/power/control", control);
        write(&dir, "device/power/runtime_status", "active");
        dir
    }

    /// The busy share the tracker reports for the only GPU.
    fn busy(tracker: &mut GpuTracker, root: &std::path::Path) -> Option<f32> {
        tracker.collect(&roots(root), Instant::now(), false)[0].busy_percent
    }

    #[test]
    fn test_idle_dgpu_that_can_power_down_is_read_less_often() {
        let root = tempfile::tempdir().expect("tempdir");
        let dir = idle_amd(root.path(), "auto");
        let mut tracker = GpuTracker::default();
        for _ in 0..IDLE_READINGS_BEFORE_BACKOFF {
            assert_eq!(busy(&mut tracker, root.path()), Some(0.0));
        }

        write(&dir, "device/gpu_busy_percent", "50");
        for refresh in 1..IDLE_READ_EVERY {
            assert_eq!(
                busy(&mut tracker, root.path()),
                Some(0.0),
                "refresh {refresh} shows the last reading"
            );
        }
        assert_eq!(busy(&mut tracker, root.path()), Some(50.0), "read again");
        assert_eq!(
            busy(&mut tracker, root.path()),
            Some(50.0),
            "busy: every refresh"
        );
    }

    #[test]
    fn test_idle_dgpu_without_runtime_pm_is_read_every_refresh() {
        let root = tempfile::tempdir().expect("tempdir");
        let dir = idle_amd(root.path(), "on");
        let mut tracker = GpuTracker::default();
        for _ in 0..IDLE_READINGS_BEFORE_BACKOFF {
            busy(&mut tracker, root.path());
        }

        write(&dir, "device/gpu_busy_percent", "50");

        assert_eq!(busy(&mut tracker, root.path()), Some(50.0));
    }

    #[test]
    fn test_idle_dgpu_going_to_sleep_shows_asleep_right_away() {
        let root = tempfile::tempdir().expect("tempdir");
        let dir = idle_amd(root.path(), "auto");
        let mut tracker = GpuTracker::default();
        for _ in 0..IDLE_READINGS_BEFORE_BACKOFF {
            busy(&mut tracker, root.path());
        }

        write(&dir, "device/power/runtime_status", "suspended");
        let gpus = tracker.collect(&roots(root.path()), Instant::now(), false);

        assert!(gpus[0].is_asleep());
    }

    #[test]
    fn test_gpu_process_names_come_from_the_process_list_sanitised() {
        let mut gpus = vec![GpuSnapshot {
            processes: vec![
                GpuProcess {
                    pid: 42,
                    name: String::new(),
                    kind: GpuProcessKind::Graphics,
                    vram_bytes: Some(1),
                },
                GpuProcess {
                    pid: 7,
                    name: String::new(),
                    kind: GpuProcessKind::Compute,
                    vram_bytes: None,
                },
            ],
            ..GpuSnapshot::default()
        }];
        let processes = [ProcessSnapshot {
            pid: 42,
            name: "evil\x1b[2Jname".into(),
            ..ProcessSnapshot::default()
        }];

        add_process_names(&mut gpus, &processes);

        let names: Vec<_> = gpus[0].processes.iter().map(|p| p.name.as_str()).collect();
        assert!(!names[0].contains('\x1b'), "{:?}", names[0]);
        assert!(names[0].starts_with("evil"), "{:?}", names[0]);
        assert_eq!(names[1], "", "unknown PID keeps no name");
    }

    #[test]
    fn test_cards_of_unknown_drivers_are_left_out() {
        let root = tempfile::tempdir().expect("tempdir");
        card(root.path(), "card0", "0000:01:00.0", "nouveau");
        card(root.path(), "card1", "0000:02:00.0", "simpledrm");

        let gpus = GpuTracker::default().collect(&roots(root.path()), Instant::now(), false);

        assert!(gpus.is_empty());
    }

    #[test]
    fn test_missing_drm_directory_means_no_gpus() {
        let root = tempfile::tempdir().expect("tempdir");
        let gpus = GpuTracker::default().collect(
            &GpuRoots {
                drm: root.path().join("nope"),
                nvidia_driver: root.path().join("nope"),
            },
            Instant::now(),
            false,
        );
        assert!(gpus.is_empty());
    }
}
