# Design: a general GPU panel (Intel, NVIDIA, AMD)

## Intent

raptop shows an Intel-only GPU panel today (`d006483`). The user has an
Intel iGPU plus an NVIDIA RTX 2080 SUPER (eGPU, proprietary driver 595.x)
and wants every value a normal user can read about a GPU in raptop. Since a
machine always has *some* GPU, the panel becomes vendor-neutral: one panel
per GPU — Intel, NVIDIA or AMD — showing whatever its driver offers.

## Goals

- One data model for all GPUs; every reading optional.
- Intel: keep everything collected today (sysfs `i915`/`xe`).
- NVIDIA: everything NVML returns without root (list below).
- AMD: everything `amdgpu` offers under sysfs/hwmon without root.
- Dashboard (and Dashboard2): one compact panel per GPU, as the Intel panel
  is now.
- A new full-screen **GPU view** with all values per GPU and the processes
  using each GPU.

## Non-goals

- Anything needing root or writing to the GPU (clock/power setting, resets).
- Nouveau, other vendors (Raspberry Pi, ARM Mali …).
- Per-process GPU utilisation for Intel/AMD via DRM fdinfo (possible later).
- History graphs/sparklines.

## Anti-goals

- raptop must not fail, slow down or log errors every refresh on machines
  without NVIDIA: a missing `libnvidia-ml.so.1` means "no NVIDIA GPUs",
  logged once at debug level.
- No `nvidia-smi` subprocesses.
- A reading the driver doesn't support (the user's card: fan speed
  "Unknown Error", power draw N/A) shows as absent/"—", never as 0 and never
  as an error that hides the rest of the panel.

## Constraints

- MSRV 1.88; `nvml-wrapper` 0.13 (MSRV 1.60, loads NVML at runtime via
  `libloading`, so no link-time dependency on the NVIDIA driver).
- NixOS: NVML lives in `/run/opengl-driver/lib`, not on the default loader
  path. Try `libnvidia-ml.so.1` first, then
  `/run/opengl-driver/lib/libnvidia-ml.so.1`.
- NVML is initialised lazily on the collector thread while an NVIDIA GPU
  is awake (see "Sleeping GPUs"); if loading fails, don't retry every refresh (retry at the existing rescan cadence,
  `RESCAN_EVERY = 30`, so a hot-plugged eGPU appears).
- Strings from drivers (GPU names, process names) go through
  `raptop_core::sanitize`.
- Tests must not need a GPU: Intel/AMD readers take a sysfs root (tempfile
  fixtures); NVIDIA reading sits behind a small trait so a fake can stand in.

## Approaches (decided)

| | Source for NVIDIA | Trade-off |
|---|---|---|
| **A — NVML via `nvml-wrapper` (picked)** | `libnvidia-ml.so.1`, runtime-loaded | All values incl. per-process VRAM, µs per call, typed `NotSupported` errors. One new dependency. |
| B — `nvidia-smi` CSV | subprocess each refresh | No crate, but ~25 ms spawn per second, free-text `[N/A]`/`[Unknown Error]`, column names change between driver versions (`clocks_throttle_reasons` → `clocks_event_reasons`). |

sysfs alone is no option for NVIDIA: the proprietary driver only exposes PCIe
link data there. The user picked A, and asked for AMD too.

## Data model (`raptop-core/src/models/gpu.rs`)

`GpuSnapshot` generalised (breaking for the model, fine — no stable API):

- identity: `vendor: GpuVendor { Intel, Nvidia, Amd }`, `driver: String`
  (`i915`, `xe`, `nvidia`, `amdgpu`), `name: Option<String>` (marketing name
  from NVML / PCI id lookup where available, else none), `card:
  Option<String>` (DRM card), `pci_slot: Option<String>`, `integrated: bool`,
  `driver_version: Option<String>`, `cuda_version` folded into a generic
  `extra_versions`? → **builder's call**, keep it simple.
- utilisation (%): `busy_percent`, `memory_controller_percent`,
  `encoder_percent`, `decoder_percent`.
- memory: `vram_used_bytes`, `vram_total_bytes` (AMD also GTT used/total if
  cheap; optional).
- clocks (MHz): `graphics_mhz`, `graphics_max_mhz`, `requested_mhz` (Intel),
  `memory_mhz`, `memory_max_mhz`, `sm_mhz` (NVIDIA).
- power: `power_watts`, `power_limit_watts`, `performance_state:
  Option<String>` (NVIDIA `P0`–`P15`, AMD `power_dpm_force_performance_level`
  or current DPM state).
- thermal/cooling: `temperature` (existing type), `fan_percent`, `fan_rpm`.
- PCIe: `pcie_link: Option<{gen, width, max_gen, max_width}>`,
  `pcie_rx/tx_bytes_per_sec` (NVIDIA).
- throttle: existing `GpuThrottle` with the reason enum extended by NVIDIA
  clock-event reasons (`GpuIdle`, `ApplicationsClocks`, `SwPowerCap`,
  `HwSlowdown`, `SyncBoost`, `SwThermal`, `HwThermal`, `HwPowerBrake`,
  `DisplayClocks`). NVIDIA's "GPU idle" bit is **not** throttling: `active`
  is false when only idle/sync-boost/app-clock bits are set.
- `processes: Vec<GpuProcess { pid, name, kind: Compute|Graphics,
  vram_bytes: Option<u64> }>` (NVIDIA only for now; name looked up from the
  process list already in `SystemSnapshot`, sanitised).

Intel collector maps into the new fields unchanged in behaviour
(`frequency_mhz` → `graphics_mhz`, etc.). Existing snapshots/tests are
updated to the new names.

## Collection (`raptop-core/src/collector/gpu.rs` → split)

`collector/gpu.rs` becomes a small dispatcher with submodules
`gpu/intel.rs` (today's code), `gpu/amd.rs`, `gpu/nvidia.rs`.

- **AMD** (`/sys/class/drm/cardN/device`, driver `amdgpu`):
  `gpu_busy_percent`, `mem_busy_percent`, `mem_info_vram_{used,total}`,
  `mem_info_gtt_{used,total}`, `pp_dpm_sclk` / `pp_dpm_mclk` (line with `*`
  = current, last line = max), `power_dpm_force_performance_level`,
  `current_link_{speed,width}`, `max_link_{speed,width}`, and the hwmon
  under `device/hwmon/hwmonN`: `temp1_input` (edge; `temp2` junction if
  present → prefer junction? **builder's call**, show edge), `power1_average`
  or `power1_input` (µW), `power1_cap` (µW), `fan1_input` (RPM),
  `pwm1`/255 → percent. Integrated = `boot_vga`-independent: APU if
  `mem_info_vram_total` < 1 GiB or the device is on bus 00 → **builder's
  call**, document the heuristic.
- **NVIDIA** via NVML: per device `name`, `utilization_rates`,
  `encoder_utilization`, `decoder_utilization`, `memory_info`,
  `temperature(Gpu)`, `fan_speed(0)`, `power_usage`,
  `enforced_power_limit`, `clock_info` / `max_clock_info` for Graphics,
  SM, Memory, `performance_state`, `current_throttle_reasons`,
  `current/max_pcie_link_gen/width`, `pcie_throughput(Send/Receive)`,
  `running_compute_processes` + `running_graphics_processes`,
  `pci_info().bus_id`; system: `sys_driver_version`,
  `sys_cuda_driver_version`. Each call's `Err(NotSupported | Unknown …)`
  becomes `None`. Device skipped only if the handle itself fails
  (e.g. `GpuIsLost`, eGPU unplugged).
- The `nvidia` DRM card (card0 here) is **not** reported by the sysfs walk
  as a separate GPU; NVIDIA GPUs come only from NVML. If NVML can't load
  but an `nvidia` DRM card exists, report it with identity + PCIe link from
  sysfs only (so the panel still appears, showing "NVML not available").
- Order: integrated first, then by PCI slot.

### Sleeping GPUs (decided by the user)

raptop must not wake a GPU that runtime PM has suspended. Before reading
anything, each NVIDIA and AMD dGPU's
`/sys/bus/pci/devices/<slot>/power/runtime_status` is checked (cheap, does
not wake the device). If it is `suspended` (or `suspending`), the snapshot
carries only identity data and `power_state: GpuPowerState::Suspended`;
no sysfs readings, no NVML calls. NVML is shut down (`Nvml` dropped) while
every NVIDIA GPU sleeps, and initialised again once one is `active`; NVML
devices are matched to PCI slots via `pci_info().bus_id`, and NVML is only
queried for slots that are awake. A missing `runtime_status` file means
"awake". Intel iGPUs are not affected (sysfs reads don't wake them).
The panel shows a one-line `💤 asleep` body; the GPU view shows the identity
and `asleep`. The `NvidiaSource` trait gets an init/shutdown seam so tests
cover the sleep → wake → sleep cycle.

### PCIe throughput (my call)

`nvmlDeviceGetPcieThroughput` samples a counter over ~20 ms per call, so
RX+TX cost ~40 ms per GPU. It is read **only while the GPU view is open**,
through a collector flag like the existing `set_collect_connections`
(`set_collect_gpu_details`). On the dashboards the field is `None`.

### Build (my call)

NVIDIA support is always built in, no cargo feature: `nvml-wrapper` loads
the library at runtime, so a binary without NVIDIA drivers just finds no
NVIDIA GPUs. The gate and CI stay as they are.

## TUI

- **Dashboard / Dashboard2 panel** (`widgets/gpu.rs`): one panel per GPU,
  title `🎮 <name or vendor iGPU/dGPU>  <card> · <driver>`, rows (only rows
  with data, fixed max 5 inner rows):
  `Busy` bar, `VRAM` bar (used/total), `Clock` bar (graphics/max),
  `Temp · Power · Fan` line, throttle line. Intel keeps its current look
  (no VRAM row). Throttle badge in title stays.
- **GPU view** (new `View::Gpu`, new widget module `widgets/gpu_detail.rs`):
  Tab cycle entry after Health; key `a` (free; all digits are taken) —
  **my call, user may change**. One block per GPU with all fields as
  label/value lines grouped (Load, Memory, Clocks, Power & thermal, PCIe,
  Throttle, Driver), followed by a **read-only** process table (PID, name,
  type, VRAM) for GPUs that have process data — no selection, no signals
  (NVML gives no start time for a `ProcessIdentity`) (my call). Scrolls when it doesn't fit (reuse the
  existing scroll pattern of the other detail views). Footer/help entry
  added.
- Missing values: dashboard hides the row; detail view shows `—`.
- **Space on the dashboards (my call):** every GPU gets a panel; a panel's
  height follows the rows that have data (Intel 4 inner rows, NVIDIA/AMD up
  to 5). When the column is too short for all of them at full height, each
  panel drops to a 2-row form (`Busy` + `VRAM`/`Clock`, then
  `Temp · Power`), then to its title line only — the other panels keep
  their current minimums. Snapshots cover full and squeezed forms.

## Testing

- core: fixture sysfs trees for AMD (dGPU with hwmon, APU without fan) and
  the existing Intel ones; NVIDIA mapping tested through a fake behind the
  `NvidiaSource` trait (all values, all `NotSupported`, idle-only throttle
  bits ⇒ not throttled, lost device skipped).
- tui: insta snapshots for the dashboard panel (NVIDIA full, NVIDIA with
  fan/power missing, AMD, Intel unchanged) and the GPU view; App tests for
  the key and Tab cycle.
- Manual: run on the user's machine (Iris Xe + RTX 2080 SUPER).

## Commits (conventional, each passing the gate)

1. `refactor(core): make the GPU model vendor-neutral` (Intel mapped over)
2. `feat(core): collect AMD GPUs from amdgpu sysfs`
3. `feat(core): collect NVIDIA GPUs through NVML`
4. `feat(tui): show NVIDIA and AMD GPUs in the dashboard GPU panel`
5. `feat(tui): add a GPU view with every reading and GPU processes`
6. `docs: describe the GPU panel and view`

## Left to the builder

Exact field names, row layout widths, AMD integrated heuristic, edge vs
junction temperature, whether GTT is shown, how versions are stored.
