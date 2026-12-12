//! # 🎮 Intel GPUs
//!
//! Reads the Intel GPUs among the DRM cards under `/sys/class/drm`: those
//! driven by `i915` or `xe`. Both drivers offer the same readings under
//! different paths:
//!
//! | Reading        | `i915` (below `cardN/`)                          | `xe` (below `cardN/device/tile0/gt0/`) |
//! |----------------|--------------------------------------------------|----------------------------------------|
//! | idle residency | `gt/gt0/rc6_residency_ms`, `power/rc6_residency_ms` | `gtidle/idle_residency_ms`          |
//! | clocks         | `gt/gt0/rps_{act,cur,RP0}_freq_mhz`, `gt_{act,cur,RP0}_freq_mhz` | `freq0/{act,cur,rp0}_freq` |
//! | throttling     | `gt/gt0/throttle_reason_{status,pl1,…}`          | `freq0/throttle/{status,reason_pl1,…}` |
//!
//! How busy a GPU is follows from its idle residency: the milliseconds it
//! spent asleep since the previous refresh, against the time that passed.
//! Integrated graphics have no temperature sensor of their own; they get
//! the CPU package's, which they share a die with.

use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::models::{
    GpuSnapshot, GpuTemperature, GpuTemperatureSource, GpuThrottle, GpuThrottleReason, GpuVendor,
    SensorSnapshot,
};
use crate::sanitize::sanitize_display;

/// How many refreshes the list of cards is reused before `/sys/class/drm`
/// is listed again.
const RESCAN_EVERY: u32 = 30;

/// The PCI slot of the graphics built into Intel CPUs.
const INTEGRATED_PCI_SLOT: &str = ":00:02.0";

/// The sysfs files of one GPU, found when listing the cards.
#[derive(Debug, Clone, Default, PartialEq)]
struct GpuFiles {
    /// Milliseconds spent idle (RC6 / gt-idle) since boot.
    idle_residency_ms: Option<PathBuf>,
    /// Actual clock.
    actual_frequency: Option<PathBuf>,
    /// Requested clock.
    requested_frequency: Option<PathBuf>,
    /// Highest hardware clock (RP0).
    max_frequency: Option<PathBuf>,
    /// `1` while the clock is held back.
    throttle_status: Option<PathBuf>,
    /// One `0`/`1` file per limit.
    throttle_reasons: Vec<(GpuThrottleReason, PathBuf)>,
    /// The GPU's own temperature input, in millidegrees.
    temperature: Option<PathBuf>,
}

/// The kernel driver of an Intel GPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IntelDriver {
    /// `i915` — Intel graphics up to Meteor Lake and Arc Alchemist.
    I915,
    /// `xe` — Lunar Lake, Arc Battlemage and newer.
    Xe,
}

impl IntelDriver {
    /// The driver's kernel module name.
    fn name(self) -> &'static str {
        match self {
            Self::I915 => "i915",
            Self::Xe => "xe",
        }
    }
}

/// One Intel GPU and its previous idle reading.
#[derive(Debug, Clone)]
struct GpuCard {
    card: String,
    driver: IntelDriver,
    pci_slot: Option<String>,
    integrated: bool,
    files: GpuFiles,
    /// Idle residency and when it was read, at the previous refresh.
    previous_idle: Option<(u64, Instant)>,
}

/// Keeps the list of Intel GPUs and their previous idle readings.
#[derive(Debug, Default)]
pub(in crate::collector) struct GpuTracker {
    cards: Vec<GpuCard>,
    /// Refreshes left until the cards are listed again.
    until_rescan: u32,
}

impl GpuTracker {
    /// Read every Intel GPU under `drm_root` (`/sys/class/drm`) at `now`.
    pub(in crate::collector) fn collect(
        &mut self,
        drm_root: &Path,
        now: Instant,
    ) -> Vec<GpuSnapshot> {
        if self.until_rescan == 0 {
            let previous = std::mem::take(&mut self.cards);
            self.cards = list_cards(drm_root);
            // A card that is still there keeps its idle reading.
            for card in &mut self.cards {
                card.previous_idle = previous
                    .iter()
                    .find(|old| old.card == card.card && old.files == card.files)
                    .and_then(|old| old.previous_idle);
            }
            self.until_rescan = RESCAN_EVERY;
        }
        self.until_rescan -= 1;

        self.cards.iter_mut().map(|card| card.read(now)).collect()
    }
}

impl GpuCard {
    /// Take this refresh's readings.
    fn read(&mut self, now: Instant) -> GpuSnapshot {
        let files = &self.files;
        let idle = files.idle_residency_ms.as_deref().and_then(read_number);
        let busy_percent = match (self.previous_idle, idle) {
            (Some(previous), Some(idle)) => busy_percent(previous, (idle, now)),
            _ => None,
        };
        self.previous_idle = idle.map(|idle| (idle, now));

        let frequency = |path: &Option<PathBuf>| {
            path.as_deref()
                .and_then(read_number)
                .and_then(|mhz| u32::try_from(mhz).ok())
        };
        let throttle = files
            .throttle_status
            .as_deref()
            .and_then(read_number)
            .map(|status| GpuThrottle {
                active: status != 0,
                reasons: files
                    .throttle_reasons
                    .iter()
                    .filter(|(_, path)| read_number(path).is_some_and(|flag| flag != 0))
                    .map(|(reason, _)| *reason)
                    .collect(),
            });
        let temperature = files
            .temperature
            .as_deref()
            .and_then(read_trimmed)
            .and_then(|text| text.parse::<i64>().ok())
            .map(|millidegrees| GpuTemperature {
                celsius: millidegrees as f32 / 1000.0,
                source: GpuTemperatureSource::Gpu,
            });

        GpuSnapshot {
            vendor: GpuVendor::Intel,
            driver: self.driver.name().to_string(),
            card: Some(self.card.clone()),
            pci_slot: self.pci_slot.clone(),
            integrated: self.integrated,
            busy_percent,
            graphics_mhz: frequency(&files.actual_frequency),
            requested_mhz: frequency(&files.requested_frequency),
            graphics_max_mhz: frequency(&files.max_frequency),
            throttle,
            temperature,
            ..GpuSnapshot::default()
        }
    }
}

/// Give integrated GPUs without a temperature the CPU package's, from
/// the `coretemp` sensor `Package id 0`.
pub(in crate::collector) fn add_package_temperature(
    gpus: &mut [GpuSnapshot],
    sensors: &[SensorSnapshot],
) {
    let Some(package) = sensors.iter().find(|sensor| sensor.label == "Package id 0") else {
        return;
    };
    for gpu in gpus
        .iter_mut()
        .filter(|gpu| gpu.integrated && gpu.temperature.is_none())
    {
        gpu.temperature = Some(GpuTemperature {
            celsius: package.temperature_celsius,
            source: GpuTemperatureSource::CpuPackage,
        });
    }
}

/// The share of the time between two idle readings `(ms idle, when)` the
/// GPU was awake, `None` if the counter went backwards or no time passed.
fn busy_percent(previous: (u64, Instant), current: (u64, Instant)) -> Option<f32> {
    let idle_ms = current.0.checked_sub(previous.0)? as f64;
    let elapsed_ms = current.1.checked_duration_since(previous.1)?.as_secs_f64() * 1000.0;
    if elapsed_ms <= 0.0 {
        return None;
    }
    Some(((1.0 - idle_ms / elapsed_ms) * 100.0).clamp(0.0, 100.0) as f32)
}

/// The Intel GPUs among the DRM cards under `drm_root`, by card number.
fn list_cards(drm_root: &Path) -> Vec<GpuCard> {
    let Ok(entries) = std::fs::read_dir(drm_root) else {
        return Vec::new();
    };
    let mut cards: Vec<(u32, GpuCard)> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            // `card1`, not the connectors `card1-eDP-1` or `renderD128`.
            let number: u32 = name.strip_prefix("card")?.parse().ok()?;
            let dir = entry.path();
            let driver = match driver_name(&dir)?.as_str() {
                "i915" => IntelDriver::I915,
                "xe" => IntelDriver::Xe,
                _ => return None,
            };
            let pci_slot = std::fs::canonicalize(dir.join("device"))
                .ok()
                .and_then(|device| Some(device.file_name()?.to_str()?.to_string()))
                .map(|slot| sanitize_display(&slot).into_owned());
            let integrated = pci_slot
                .as_deref()
                .is_some_and(|slot| slot.ends_with(INTEGRATED_PCI_SLOT));
            let files = match driver {
                IntelDriver::I915 => i915_files(&dir),
                IntelDriver::Xe => xe_files(&dir),
            };
            Some((
                number,
                GpuCard {
                    card: sanitize_display(name).into_owned(),
                    driver,
                    pci_slot,
                    integrated,
                    files,
                    previous_idle: None,
                },
            ))
        })
        .collect();
    cards.sort_by_key(|(number, _)| *number);
    cards.into_iter().map(|(_, card)| card).collect()
}

/// The name of the driver bound to a card's device.
fn driver_name(card_dir: &Path) -> Option<String> {
    let driver = std::fs::read_link(card_dir.join("device/driver")).ok()?;
    Some(driver.file_name()?.to_str()?.to_string())
}

/// The files of an `i915` card. Newer kernels have one directory per GT
/// (`gt/gt0`); older ones only the card-level files.
fn i915_files(card_dir: &Path) -> GpuFiles {
    let gt = card_dir.join("gt/gt0");
    GpuFiles {
        idle_residency_ms: first_existing(&[
            gt.join("rc6_residency_ms"),
            card_dir.join("power/rc6_residency_ms"),
        ]),
        actual_frequency: first_existing(&[
            gt.join("rps_act_freq_mhz"),
            card_dir.join("gt_act_freq_mhz"),
        ]),
        requested_frequency: first_existing(&[
            gt.join("rps_cur_freq_mhz"),
            card_dir.join("gt_cur_freq_mhz"),
        ]),
        max_frequency: first_existing(&[
            gt.join("rps_RP0_freq_mhz"),
            card_dir.join("gt_RP0_freq_mhz"),
        ]),
        throttle_status: first_existing(&[gt.join("throttle_reason_status")]),
        throttle_reasons: existing_reasons(|suffix| gt.join(format!("throttle_reason_{suffix}"))),
        temperature: hwmon_temperature(card_dir),
    }
}

/// The files of an `xe` card, from its first tile's primary (render) GT.
fn xe_files(card_dir: &Path) -> GpuFiles {
    let gt = card_dir.join("device/tile0/gt0");
    let freq = gt.join("freq0");
    GpuFiles {
        idle_residency_ms: first_existing(&[gt.join("gtidle/idle_residency_ms")]),
        actual_frequency: first_existing(&[freq.join("act_freq")]),
        requested_frequency: first_existing(&[freq.join("cur_freq")]),
        max_frequency: first_existing(&[freq.join("rp0_freq")]),
        throttle_status: first_existing(&[freq.join("throttle/status")]),
        throttle_reasons: existing_reasons(|suffix| freq.join(format!("throttle/reason_{suffix}"))),
        temperature: hwmon_temperature(card_dir),
    }
}

/// The throttle reasons whose file exists, at the paths `path_of` gives.
fn existing_reasons(path_of: impl Fn(&str) -> PathBuf) -> Vec<(GpuThrottleReason, PathBuf)> {
    GpuThrottleReason::INTEL
        .iter()
        .filter_map(|reason| Some((*reason, path_of(reason.intel_sysfs_suffix()?))))
        .filter(|(_, path)| path.exists())
        .collect()
}

/// The temperature input of the card's own hwmon device (discrete cards
/// have one): the one labelled `pkg` if there is one, else the first.
fn hwmon_temperature(card_dir: &Path) -> Option<PathBuf> {
    let devices = std::fs::read_dir(card_dir.join("device/hwmon")).ok()?;
    let mut inputs: Vec<(u32, PathBuf)> = devices
        .flatten()
        .filter_map(|device| std::fs::read_dir(device.path()).ok())
        .flat_map(|files| files.flatten())
        .filter_map(|file| {
            let name = file.file_name();
            let number = name
                .to_str()?
                .strip_prefix("temp")?
                .strip_suffix("_input")?
                .parse()
                .ok()?;
            Some((number, file.path()))
        })
        .collect();
    inputs.sort();
    let label_of = |input: &Path| {
        let name = input.file_name()?.to_str()?.replace("_input", "_label");
        read_trimmed(&input.with_file_name(name))
    };
    inputs
        .iter()
        .find(|(_, input)| label_of(input).as_deref() == Some("pkg"))
        .or_else(|| inputs.first())
        .map(|(_, input)| input.clone())
}

/// The first of `candidates` that exists.
fn first_existing(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates.iter().find(|path| path.exists()).cloned()
}

/// A file's trimmed contents, `None` if it cannot be read or is empty.
fn read_trimmed(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// A file holding a single unsigned number.
fn read_number(path: &Path) -> Option<u64> {
    read_trimmed(path)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::models::GpuVendor;

    /// Write `contents` to `root/relative`, creating its directories.
    fn write(root: &Path, relative: &str, contents: &str) {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, format!("{contents}\n")).expect("write");
    }

    /// A DRM card `card` whose device is the PCI device `slot` bound to
    /// `driver`, laid out like sysfs: `cardN/device` and
    /// `device/driver` are symlinks.
    fn card(root: &Path, card: &str, slot: &str, driver: &str) -> PathBuf {
        let devices = root.join("devices");
        let drivers = root.join("drivers");
        std::fs::create_dir_all(devices.join(slot)).expect("mkdir");
        std::fs::create_dir_all(drivers.join(driver)).expect("mkdir");
        let drm = root.join("drm");
        let dir = drm.join(card);
        std::fs::create_dir_all(&dir).expect("mkdir");
        std::os::unix::fs::symlink(devices.join(slot), dir.join("device")).expect("symlink");
        std::os::unix::fs::symlink(drivers.join(driver), devices.join(slot).join("driver"))
            .expect("symlink");
        dir
    }

    /// An `i915` integrated GPU as on Alder Lake.
    fn alder_lake(root: &Path) -> PathBuf {
        let dir = card(root, "card1", "0000:00:02.0", "i915");
        write(&dir, "gt/gt0/rc6_residency_ms", "1000");
        write(&dir, "gt/gt0/rps_act_freq_mhz", "450");
        write(&dir, "gt/gt0/rps_cur_freq_mhz", "500");
        write(&dir, "gt/gt0/rps_RP0_freq_mhz", "1300");
        write(&dir, "gt/gt0/throttle_reason_status", "0");
        for reason in GpuThrottleReason::INTEL {
            let suffix = reason.intel_sysfs_suffix().expect("intel reason");
            write(&dir, &format!("gt/gt0/throttle_reason_{suffix}"), "0");
        }
        // A connector of the card and a render node: not cards.
        std::fs::create_dir_all(root.join("drm/card1-eDP-1")).expect("mkdir");
        std::fs::create_dir_all(root.join("drm/renderD128")).expect("mkdir");
        dir
    }

    #[test]
    fn test_i915_integrated_gpu_is_found_with_its_clocks() {
        let root = tempfile::tempdir().expect("tempdir");
        alder_lake(root.path());

        let gpus = GpuTracker::default().collect(&root.path().join("drm"), Instant::now());

        assert_eq!(gpus.len(), 1);
        let gpu = &gpus[0];
        assert_eq!(gpu.card.as_deref(), Some("card1"));
        assert_eq!(gpu.driver, "i915");
        assert!(gpu.integrated);
        assert_eq!(gpu.graphics_mhz, Some(450));
        assert_eq!(gpu.requested_mhz, Some(500));
        assert_eq!(gpu.graphics_max_mhz, Some(1300));
        assert_eq!(gpu.throttle, Some(GpuThrottle::default()));
        assert_eq!(
            gpu.busy_percent, None,
            "no busy figure on the first refresh"
        );
    }

    #[test]
    fn test_intel_gpu_reports_vendor_driver_and_pci_slot() {
        let root = tempfile::tempdir().expect("tempdir");
        alder_lake(root.path());

        let gpus = GpuTracker::default().collect(&root.path().join("drm"), Instant::now());

        let gpu = &gpus[0];
        assert_eq!(gpu.vendor, GpuVendor::Intel);
        assert_eq!(gpu.driver, "i915");
        assert_eq!(gpu.card.as_deref(), Some("card1"));
        assert_eq!(gpu.pci_slot.as_deref(), Some("0000:00:02.0"));
    }

    #[test]
    fn test_gpu_busy_is_the_share_of_time_not_spent_idle() {
        let root = tempfile::tempdir().expect("tempdir");
        let dir = alder_lake(root.path());
        let drm = root.path().join("drm");
        let mut tracker = GpuTracker::default();
        let start = Instant::now();

        tracker.collect(&drm, start);
        // 250 ms idle out of 1000 ms.
        write(&dir, "gt/gt0/rc6_residency_ms", "1250");
        let gpus = tracker.collect(&drm, start + Duration::from_secs(1));

        let busy = gpus[0].busy_percent.expect("busy");
        assert!((busy - 75.0).abs() < 0.01, "busy = {busy}");
    }

    #[test]
    fn test_gpu_busy_is_unknown_when_the_idle_counter_goes_backwards() {
        let root = tempfile::tempdir().expect("tempdir");
        let dir = alder_lake(root.path());
        let drm = root.path().join("drm");
        let mut tracker = GpuTracker::default();
        let start = Instant::now();

        tracker.collect(&drm, start);
        write(&dir, "gt/gt0/rc6_residency_ms", "10");
        let gpus = tracker.collect(&drm, start + Duration::from_secs(1));

        assert_eq!(gpus[0].busy_percent, None);
    }

    #[test]
    fn test_gpu_throttle_lists_the_active_reasons() {
        let root = tempfile::tempdir().expect("tempdir");
        let dir = alder_lake(root.path());
        write(&dir, "gt/gt0/throttle_reason_status", "1");
        write(&dir, "gt/gt0/throttle_reason_thermal", "1");
        write(&dir, "gt/gt0/throttle_reason_pl1", "1");

        let gpus = GpuTracker::default().collect(&root.path().join("drm"), Instant::now());

        assert!(gpus[0].is_throttled());
        assert_eq!(
            gpus[0].throttle.as_ref().map(|t| t.reasons.clone()),
            Some(vec![GpuThrottleReason::Pl1, GpuThrottleReason::Thermal])
        );
    }

    #[test]
    fn test_older_i915_falls_back_to_card_level_files() {
        let root = tempfile::tempdir().expect("tempdir");
        let dir = card(root.path(), "card0", "0000:00:02.0", "i915");
        write(&dir, "power/rc6_residency_ms", "5");
        write(&dir, "gt_act_freq_mhz", "300");
        write(&dir, "gt_RP0_freq_mhz", "1100");

        let gpus = GpuTracker::default().collect(&root.path().join("drm"), Instant::now());

        assert_eq!(gpus[0].graphics_mhz, Some(300));
        assert_eq!(gpus[0].graphics_max_mhz, Some(1100));
        assert_eq!(
            gpus[0].throttle, None,
            "no throttle files, no throttle reading"
        );
    }

    #[test]
    fn test_xe_discrete_gpu_reads_its_tile_and_hwmon() {
        let root = tempfile::tempdir().expect("tempdir");
        let dir = card(root.path(), "card0", "0000:03:00.0", "xe");
        let gt = "device/tile0/gt0";
        write(&dir, &format!("{gt}/gtidle/idle_residency_ms"), "0");
        write(&dir, &format!("{gt}/freq0/act_freq"), "2400");
        write(&dir, &format!("{gt}/freq0/cur_freq"), "2850");
        write(&dir, &format!("{gt}/freq0/rp0_freq"), "2850");
        write(&dir, &format!("{gt}/freq0/throttle/status"), "1");
        write(&dir, &format!("{gt}/freq0/throttle/reason_pl2"), "1");
        write(&dir, &format!("{gt}/freq0/throttle/reason_thermal"), "0");
        write(&dir, "device/hwmon/hwmon9/temp1_input", "40000");
        write(&dir, "device/hwmon/hwmon9/temp1_label", "mctrl");
        write(&dir, "device/hwmon/hwmon9/temp2_input", "61500");
        write(&dir, "device/hwmon/hwmon9/temp2_label", "pkg");

        let gpus = GpuTracker::default().collect(&root.path().join("drm"), Instant::now());

        let gpu = &gpus[0];
        assert_eq!(gpu.driver, "xe");
        assert!(!gpu.integrated);
        assert_eq!(gpu.graphics_mhz, Some(2400));
        assert_eq!(gpu.graphics_max_mhz, Some(2850));
        assert_eq!(
            gpu.throttle,
            Some(GpuThrottle {
                active: true,
                reasons: vec![GpuThrottleReason::Pl2],
            })
        );
        assert_eq!(
            gpu.temperature,
            Some(GpuTemperature {
                celsius: 61.5,
                source: GpuTemperatureSource::Gpu,
            })
        );
    }

    #[test]
    fn test_cards_of_other_drivers_are_left_out() {
        let root = tempfile::tempdir().expect("tempdir");
        card(root.path(), "card0", "0000:01:00.0", "amdgpu");
        card(root.path(), "card1", "0000:02:00.0", "nvidia");

        let gpus = GpuTracker::default().collect(&root.path().join("drm"), Instant::now());

        assert!(gpus.is_empty());
    }

    #[test]
    fn test_missing_drm_directory_means_no_gpus() {
        let root = tempfile::tempdir().expect("tempdir");
        let gpus = GpuTracker::default().collect(&root.path().join("nope"), Instant::now());
        assert!(gpus.is_empty());
    }

    #[test]
    fn test_integrated_gpu_gets_the_cpu_package_temperature() {
        let mut gpus = vec![
            GpuSnapshot {
                integrated: true,
                ..GpuSnapshot::default()
            },
            GpuSnapshot::default(),
        ];
        let sensors = [
            SensorSnapshot {
                label: "Core 0".into(),
                temperature_celsius: 70.0,
                ..SensorSnapshot::default()
            },
            SensorSnapshot {
                label: "Package id 0".into(),
                temperature_celsius: 82.0,
                ..SensorSnapshot::default()
            },
        ];

        add_package_temperature(&mut gpus, &sensors);

        assert_eq!(
            gpus[0].temperature,
            Some(GpuTemperature {
                celsius: 82.0,
                source: GpuTemperatureSource::CpuPackage,
            })
        );
        assert_eq!(
            gpus[1].temperature, None,
            "a discrete card is not on the CPU die"
        );
    }
}
