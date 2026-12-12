# Changelog

All notable changes to raptop are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.0] - 2026-12-12

GPUs: every GPU in the machine — Intel, AMD and NVIDIA — on the dashboards
and in a view of its own.

### Added

- GPU panel on both dashboards, one per GPU, shown only when a GPU is present:
  Intel (`i915`, `xe`), AMD (`amdgpu`) and NVIDIA (through NVML, loaded at
  runtime). It shows how busy the GPU is, now and as a sparkline of the last
  refreshes, its video memory, clock, temperature, power draw and fan, and
  whether — and why (PL1, PL2, PL4, PROCHOT, power cap, thermal, …) — its clock
  is throttled. When space is short the panels shrink to two rows, then to
  their title.
- GPU view (`g`): one panel per GPU with charts of load, video memory,
  temperature, power and clock, and every reading the driver hands out without
  root (encoder and decoder load, memory clock, performance state, PCIe link
  and throughput, driver and CUDA version, …), plus the processes using the
  GPU with their video memory.
- A GPU powered down by runtime power management is shown as asleep, not woken
  up to be read; an idle one that may power down is read only every 30
  refreshes, so raptop does not keep it awake. Its charts show a gap while it
  slept.
- Release binaries for glibc (`x86_64-unknown-linux-gnu`,
  `aarch64-unknown-linux-gnu`) next to the static musl ones. Only these show
  NVIDIA GPUs: a static binary cannot load NVIDIA's management library.

### Changed

- `g` opens the GPU view; in lists, `Home` jumps to the first row (`G` and
  `End` still jump to the last).

### Fixed

- raptop no longer keeps running at full CPU after its terminal goes away (a
  closed window, a dropped SSH connection, a killed tmux pane), deaf even to
  `SIGTERM`; it quits.
- `serde_json` updated to 1.0.157 (RUSTSEC-2026-0649, RUSTSEC-2026-0650,
  RUSTSEC-2026-0659).

## [0.1.0] - 2026-10-01

The first public release.

### Added

- Dashboard and second dashboard layout, and views for CPU, memory, disks,
  network, processes, hardware health, system information, the cgroup v2 tree,
  network connections and containers, with drill-downs into a process or a
  container.
- CPU usage split into user, system, I/O wait and steal; per-core bars
  labelled by topology (P-/E-cores, SMT siblings); clock speeds and thermal
  throttling.
- Process table sortable by 14 columns (keys or a click on the header),
  case-insensitive filter on name, command line, user and PID, process tree
  (`F5`), threads folded into their process (`H`), per-core or whole-machine
  CPU% (`I`), and the `D` and `t` process states.
- Tagging (`v`/`V`) and a signal dialog (`F9`/`x`) that signals processes by
  identity rather than bare PID — through a pidfd where available — and asks
  twice before signalling PID 1 or raptop's parent.
- Process detail: memory maps and regions, shared libraries, cgroups,
  namespaces, file descriptors, OOM score, I/O counters, and an environment
  whose values stay hidden until revealed.
- Container detection for Docker, Podman, containerd and CRI-O from cgroup
  paths, with names and images from the Docker or Podman API socket (rootful,
  rootless and `$DOCKER_HOST`), and a container detail view with cgroup v2
  limits.
- Disk usage computed like `df`, inodes, and per-disk I/O rates (also on
  btrfs); network file systems are left out so a hung server cannot stall
  collection.
- Network connections view (`ss`/`netstat` style) with listen-only filter and
  text filter. Connections are collected only while the view is open, so
  exports from other views contain none.
- Hardware health: temperatures with the matching core clock, batteries, fans
  and pressure stall information.
- Threshold alerts for CPU, memory and swap usage.
- Seven color themes: Cyberpunk, Dracula, Nord, Gruvbox, Tokyo Night,
  Catppuccin Mocha and Matrix.
- Export of the snapshot as JSON or of the process table as CSV, written with
  mode `0600`.
- Settings overlay (`F2`) that saves `$XDG_CONFIG_HOME/raptop/config.toml`
  atomically and keeps an unreadable config as `.bak` instead of overwriting
  it.
- Mouse support: wheel scrolling, row selection, sorting by header click, view
  tabs and theme switching in the bottom bar.
- `Ctrl+Z` suspends to the shell; the terminal is restored on every exit path,
  including panics and `SIGTERM`/`SIGHUP`/`SIGINT`.
- `--generate-man` and `--generate-completions <shell>` print the man page and
  completion scripts.
- Nix flake (package with man page and completions, dev shell, checks) for
  x86_64 and aarch64 Linux; static musl release binaries for both.

### Fixed

Fixes made while preparing the release:

- A process that `exec`s another program shows its new name, command line
  and executable instead of the ones it started with.
- Strings from the system (process names, command lines, mount points,
  container names, …) are stripped of terminal control characters before they
  are drawn.
- Data is collected on a background thread, so a slow `/proc` or file system
  no longer freezes the screen or `Ctrl+C`.
- Tags and signal targets follow the process, not a PID that may have been
  reused; PIDs that `kill(2)` would treat as process groups are refused.
- Config errors are reported instead of silently replaced by defaults; every
  config option (`default_view`, sort order, `mouse_enabled`, `show_header`,
  `export_format`, `docker_socket`, `docker_grouping`, hidden interfaces and
  mounts) now takes effect; the refresh interval is validated everywhere.
- The debug log and exports no longer go to `/tmp`.
- Keys act only in the views they belong to; `Esc` leaves a filter before it
  leaves a view.
- Mouse clicks go to the panels the current view actually draws.
- Text is measured in terminal cells, so wide characters no longer break
  table alignment; tables pick the columns that fit instead of clipping.
- The process tree keeps every process; many-core machines get a bar per
  core; CPU cores are matched to their topology by CPU number, so an offline
  CPU no longer shifts clocks and labels.
- Container limits, network and block I/O are filled in; container processes
  are counted once, not once per thread.
- Battery readings for charge-based batteries; socket addresses in host byte
  order; first thermal throttle event noticed; non-UTF-8 command lines shown.
- Graph history lives outside the collector and forgets devices that are gone.

### Security

- `anyhow` updated to 1.0.104 (RUSTSEC-2026-0190), and ratatui to 0.30, which
  drops the unsound `lru` 0.12 (RUSTSEC-2026-0002, RUSTSEC-2026-0253) and the
  unmaintained `paste` (RUSTSEC-2024-0436).

[Unreleased]: https://github.com/devfbe/raptop/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/devfbe/raptop/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/devfbe/raptop/releases/tag/v0.1.0
