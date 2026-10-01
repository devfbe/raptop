//! # 🌡️ Temperature Sensors
//!
//! Reads the temperature inputs of the hwmon devices under
//! `/sys/class/hwmon`. Every input keeps its own identity (device + input
//! number), so two NVMe drives' "Composite" or two sockets' "Core 0" stay
//! apart, and sensors of Intel's `coretemp` learn which package (socket)
//! they belong to from that device's `Package id N` input.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::models::SensorSnapshot;
use crate::sanitize::sanitize_display;

/// How many refreshes the list of sensors is reused before the hwmon
/// devices are listed again (hot-plugged devices show up then).
const RESCAN_EVERY: u32 = 30;

/// One temperature input of an hwmon device, as found when listing them.
#[derive(Debug, Clone, PartialEq)]
struct SensorInput {
    /// Unique key: hwmon device directory name and input, `hwmon6/temp2`.
    id: String,
    /// `tempN_label`, or `<device name> tempN` without one.
    label: String,
    /// The package (socket) of a `coretemp` sensor.
    package: Option<u32>,
    /// `tempN_input`, in millidegrees Celsius.
    input: PathBuf,
    /// `tempN_crit` in °C, if the driver has one.
    critical_celsius: Option<f32>,
}

/// Keeps the sensor list and each sensor's highest reading.
#[derive(Debug, Default)]
pub(super) struct SensorTracker {
    inputs: Vec<SensorInput>,
    /// Highest temperature seen per sensor id since start.
    max_seen: HashMap<String, f32>,
    /// Refreshes left until the devices are listed again.
    until_rescan: u32,
}

impl SensorTracker {
    /// Read every temperature sensor under `hwmon_root`
    /// (`/sys/class/hwmon`).
    pub(super) fn collect(&mut self, hwmon_root: &Path) -> Vec<SensorSnapshot> {
        if self.until_rescan == 0 {
            self.inputs = list_inputs(hwmon_root);
            self.until_rescan = RESCAN_EVERY;
            let ids: std::collections::HashSet<&str> =
                self.inputs.iter().map(|input| input.id.as_str()).collect();
            self.max_seen.retain(|id, _| ids.contains(id.as_str()));
        }
        self.until_rescan -= 1;

        self.inputs
            .iter()
            .filter_map(|input| {
                let temperature = read_millidegrees(&input.input)?;
                let max = self
                    .max_seen
                    .entry(input.id.clone())
                    .and_modify(|max| *max = max.max(temperature))
                    .or_insert(temperature);
                Some(SensorSnapshot {
                    label: input.label.clone(),
                    temperature_celsius: temperature,
                    max_celsius: *max,
                    critical_celsius: input.critical_celsius,
                    id: input.id.clone(),
                    package: input.package,
                })
            })
            .collect()
    }
}

/// List the temperature inputs of all hwmon devices under `hwmon_root`,
/// sorted by device and input number.
fn list_inputs(hwmon_root: &Path) -> Vec<SensorInput> {
    let Ok(devices) = std::fs::read_dir(hwmon_root) else {
        return Vec::new();
    };
    let mut devices: Vec<PathBuf> = devices.flatten().map(|entry| entry.path()).collect();
    devices.sort_by_key(|path| natural_key(path));

    let mut inputs = Vec::new();
    for device in devices {
        let device_name = read_trimmed(&device.join("name")).unwrap_or_default();
        let Ok(files) = std::fs::read_dir(&device) else {
            continue;
        };
        let mut numbers: Vec<u32> = files
            .flatten()
            .filter_map(|file| {
                let name = file.file_name();
                let name = name.to_str()?;
                name.strip_prefix("temp")?
                    .strip_suffix("_input")?
                    .parse()
                    .ok()
            })
            .collect();
        numbers.sort_unstable();

        let labels: Vec<(u32, Option<String>)> = numbers
            .iter()
            .map(|n| (*n, read_trimmed(&device.join(format!("temp{n}_label")))))
            .collect();
        // coretemp has one device per socket, each with a "Package id N".
        let package = (device_name == "coretemp")
            .then(|| {
                labels.iter().find_map(|(_, label)| {
                    label
                        .as_deref()?
                        .strip_prefix("Package id ")?
                        .trim()
                        .parse()
                        .ok()
                })
            })
            .flatten();

        let dir_name = device
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        for (n, label) in labels {
            let label = label.unwrap_or_else(|| format!("{device_name} temp{n}"));
            inputs.push(SensorInput {
                id: format!("{dir_name}/temp{n}"),
                label: sanitize_display(&label).into_owned(),
                package,
                input: device.join(format!("temp{n}_input")),
                critical_celsius: read_millidegrees(&device.join(format!("temp{n}_crit"))),
            });
        }
    }
    inputs
}

/// Sort key that puts `hwmon2` before `hwmon10`.
fn natural_key(path: &Path) -> (String, u64) {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let digits = name.len() - name.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    let number = name[name.len() - digits..].parse().unwrap_or(0);
    (name[..name.len() - digits].to_string(), number)
}

/// A file's trimmed contents, `None` if it cannot be read or is empty.
fn read_trimmed(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// A sysfs temperature (millidegrees Celsius) in °C.
fn read_millidegrees(path: &Path) -> Option<f32> {
    let millidegrees: i64 = read_trimmed(path)?.parse().ok()?;
    Some(millidegrees as f32 / 1000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(root: &Path, dir: &str, name: &str, inputs: &[(u32, Option<&str>, i64)]) {
        let path = root.join(dir);
        std::fs::create_dir_all(&path).expect("mkdir");
        std::fs::write(path.join("name"), format!("{name}\n")).expect("write");
        for (n, label, millidegrees) in inputs {
            std::fs::write(
                path.join(format!("temp{n}_input")),
                format!("{millidegrees}\n"),
            )
            .expect("write");
            if let Some(label) = label {
                std::fs::write(path.join(format!("temp{n}_label")), format!("{label}\n"))
                    .expect("write");
            }
        }
    }

    #[test]
    fn test_sensors_of_two_sockets_stay_apart_and_know_their_package() {
        let root = tempfile::tempdir().expect("tempdir");
        device(
            root.path(),
            "hwmon2",
            "coretemp",
            &[
                (1, Some("Package id 0"), 50_000),
                (2, Some("Core 0"), 48_000),
            ],
        );
        device(
            root.path(),
            "hwmon3",
            "coretemp",
            &[
                (1, Some("Package id 1"), 70_000),
                (2, Some("Core 0"), 68_000),
            ],
        );
        let sensors = SensorTracker::default().collect(root.path());

        let core0: Vec<(Option<u32>, f32)> = sensors
            .iter()
            .filter(|s| s.label == "Core 0")
            .map(|s| (s.package, s.temperature_celsius))
            .collect();
        assert_eq!(core0, vec![(Some(0), 48.0), (Some(1), 68.0)]);
        let ids: std::collections::HashSet<&str> = sensors.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids.len(), sensors.len(), "every sensor has its own id");
    }

    #[test]
    fn test_sensor_without_label_is_named_after_its_device() {
        let root = tempfile::tempdir().expect("tempdir");
        device(root.path(), "hwmon0", "acpitz", &[(1, None, 27_800)]);
        device(
            root.path(),
            "hwmon1",
            "nvme",
            &[(1, Some("Composite"), 45_850)],
        );
        let sensors = SensorTracker::default().collect(root.path());
        assert_eq!(sensors[0].label, "acpitz temp1");
        assert_eq!(sensors[0].package, None);
        assert!((sensors[1].temperature_celsius - 45.85).abs() < 1e-4);
    }

    #[test]
    fn test_sensor_max_is_the_highest_reading_so_far() {
        let root = tempfile::tempdir().expect("tempdir");
        device(
            root.path(),
            "hwmon0",
            "nvme",
            &[(1, Some("Composite"), 40_000)],
        );
        let mut tracker = SensorTracker::default();
        tracker.collect(root.path());
        std::fs::write(root.path().join("hwmon0/temp1_input"), "60000\n").expect("write");
        tracker.collect(root.path());
        std::fs::write(root.path().join("hwmon0/temp1_input"), "50000\n").expect("write");
        let sensors = tracker.collect(root.path());
        assert_eq!(sensors[0].temperature_celsius, 50.0);
        assert_eq!(sensors[0].max_celsius, 60.0);
    }
}
