# 🦖 raptop

**A blazing-fast, unified system monitor combining the best of btop, htop, and glances — written in Rust.**

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-stable-orange.svg)](https://www.rust-lang.org/)
[![Made with Ratatui](https://img.shields.io/badge/TUI-Ratatui%200.29-purple.svg)](https://ratatui.rs/)

---

```
   ___  ___   ___  _____  ___  ___
  / _ \/ _ | / _ \/_  __/ / _ \/ _ \
 / , _/ __ |/ ___/ / /   / // / ___/
/_/|_/_/ |_/_/    /_/    /____/_/

        System Monitor v0.1.0
```

## Features

- **Real-time monitoring** — CPU (per-core usr/sys/idle breakdown), memory, swap, disks, network, processes, and temperatures
- **7 stunning themes** — Cyberpunk, Dracula, Nord, Gruvbox, Tokyo Night, Catppuccin Mocha, Matrix
- **13 dedicated views** — Two dashboard layouts + 11 detail views for every subsystem
- **Process tree** — `F5` shows the parent-child hierarchy with expand/collapse
- **Interactive process table** — Sort by 9 fields, regex filter, click-to-select, tracked selection across refreshes, threads folded into their process (`H` to unfold)
- **Process & container drill-down** — Enter any process or Docker/Podman container for detailed /proc info
- **Signal dialog** — Send any Unix signal to the selected process, or to every tagged one at once (F9)
- **Docker & Podman** — Container grouping via cgroup detection with runtime identification
- **Container detail** — Cgroup v2 resource limits, process list, namespace info
- **Network connections** — ss/netstat-style view with listen-only filter
- **Battery monitoring** — Charge level, state, health, and time-to-empty/full
- **Cgroup explorer** — Navigate the cgroup v2 hierarchy with memory/CPU stats
- **Sensor temperatures** — Per-component readings with color-coded severity
- **System info panel** — Neofetch-style overview (hostname, kernel, uptime, CPU model, GPU)
- **Alert engine** — 4-tier threshold alerts (Ok, Careful, Warning, Critical) for CPU, memory, and swap
- **Time-series charts** — CPU history (braille chart), disk I/O and network sparklines
- **Adjustable refresh rate** — 100ms to 30s, changeable on the fly with `+`/`-`
- **Mouse support** — Scroll wheel, click-to-select rows, click status bar to change theme
- **Pause & resume** — Freeze the display to inspect a snapshot
- **JSON / CSV export** — Export the current snapshot (JSON) or process table (CSV) to a private file (`E`)
- **Persistent config** — `~/.config/raptop/config.toml` with CLI overrides
- **Clean architecture** — Strict backend/frontend separation for future frontend extensibility

## Installation

### From source

```bash
git clone https://codeberg.org/devfbe/raptop.git
cd raptop
cargo build --release
```

The binary will be at `target/release/raptop`.

### Static binary (musl)

If you have a Nix flake environment:

```bash
nix develop --command bash -c \
  'CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=x86_64-unknown-linux-musl-gcc \
   cargo build --release --target x86_64-unknown-linux-musl'
```

Produces a fully static ~2.8 MB binary.

### With cargo install

```bash
cargo install --path .
```

## Usage

```bash
# Launch with default settings (Cyberpunk theme, 1s refresh)
raptop

# Choose a theme
raptop --theme dracula
raptop --theme nord
raptop --theme matrix

# Set refresh interval (in milliseconds)
raptop --refresh 500

# Enable debug logging (writes to ~/.local/state/raptop/raptop.log)
raptop --debug

# Combine options
raptop --theme tokyo-night --refresh 2000 --debug
```

### CLI Options

| Flag | Short | Description | Default |
|------|-------|-------------|---------|
| `--theme <name>` | `-t` | Color theme | `cyberpunk` |
| `--refresh <ms>` | `-r` | Refresh interval in milliseconds (100–30000) | `1000` |
| `--debug` | `-d` | Enable debug logging to `$XDG_STATE_HOME/raptop/raptop.log` (`~/.local/state/…`) | `false` |

CLI arguments override values from `~/.config/raptop/config.toml`.

## Keybindings

### General

| Key | Action |
|-----|--------|
| `q` / `Q` | Quit |
| `Ctrl+C` | Force quit (also from inside dialogs and text fields) |
| `Ctrl+Z` | Suspend to the shell (`fg` resumes) |
| `Esc` | Close overlay / clear the filter / exit detail view / quit |
| `?` / `F1` | Toggle help overlay |
| `F2` | Open settings overlay |
| `F3` | Cycle theme forward |
| `Space` | Pause / resume auto-refresh |
| `+` / `=` | Increase refresh rate (faster, min 200ms) |
| `-` | Decrease refresh rate (slower, max 10s) |
| `E` | Export current snapshot (JSON, or the process table as CSV — see `export_format`) |

### View Switching

| Key | View |
|-----|------|
| `1` | Dashboard (all panels) |
| `!` | Dashboard 2 (alternative layout) |
| `2` | CPU detail |
| `3` | Memory detail |
| `4` | Disk detail |
| `5` | Network detail |
| `6` | Process table |
| `7` / `B` | Hardware health (sensors, battery, fans, PSI) |
| `8` | System info (neofetch-style) |
| `9` | Cgroup explorer |
| `0` | Network connections |
| `D` | Docker / containers |
| `Tab` | Cycle to next view |
| `⇧Tab` | Cycle panel focus within the dashboard |
| `Enter` | Drill into selected process or container |

### Process Table

| Key | Action |
|-----|--------|
| `j` / `Down` | Select next process |
| `k` / `Up` | Select previous process |
| `g` / `Home` | Jump to first |
| `G` / `End` | Jump to last |
| `/` | Filter by name, command, user or PID (Enter keeps it, Esc clears it) |
| `H` | Show/hide threads (a process's own tasks) |
| `I` | CPU% per core ↔ as a share of all cores |
| `F5` | Switch the process view between table and tree |
| `r` | Toggle sort direction |
| `p` | Sort by PID |
| `n` | Sort by Name |
| `u` | Sort by User |
| `s` | Sort by State |
| `c` | Sort by CPU% |
| `m` | Sort by Memory |
| `d` | Sort by Disk Read |
| `w` | Sort by Disk Write |
| `i` | Sort by CPU Time |
| `S` | Sort by Swap |
| `<` / `>` | Previous / next sort field |
| `v` | Tag / untag the selected process |
| `V` | Clear all tags |
| `F9` / `x` | Open signal dialog (targets all tagged processes, if any) |

### Process Tree & Cgroup Explorer

| Key | Action |
|-----|--------|
| `Space` | Toggle expand/collapse selected node |
| `e` | Expand all nodes |
| `c` | Collapse all nodes |

### Connections View

| Key | Action |
|-----|--------|
| `l` / `L` | Toggle listen-only filter |
| `/` | Filter by address, port or process name |

### Themes

| Key | Action |
|-----|--------|
| `t` | Next theme |
| `T` | Previous theme |

### Mouse

| Action | Effect |
|--------|--------|
| Scroll wheel | Navigate items up/down |
| Left click (column header) | Sort by that column; click again to reverse |
| Left click (table row) | Select that row |
| Left click (a tab in the bottom bar) | Switch to that view |
| Left click (rest of the bottom bar) | Next theme |
| Right click (bottom bar) | Previous theme |

## Themes

raptop ships with 7 carefully crafted color themes:

| Theme | Description |
|-------|-------------|
| **Cyberpunk** | Neon pink and cyan on dark purple — the default |
| **Dracula** | Classic dark theme with soft purples and greens |
| **Nord** | Cool arctic blues and frost tones |
| **Gruvbox** | Warm retro palette with orange and yellow accents |
| **Tokyo Night** | Modern dark blue with vibrant highlights |
| **Catppuccin Mocha** | Soothing pastels on a warm dark base |
| **Matrix** | Green-on-black hacker aesthetic |

Cycle through themes live with `t` / `T`, or set your preferred default with `--theme`.

## Architecture

raptop uses a **workspace** with three crates, enforcing a strict separation between
data collection and presentation:

```
raptop/
├── Cargo.toml              # Workspace root + binary crate
├── src/
│   └── main.rs             # CLI entry point (clap + terminal init)
└── crates/
    ├── raptop-core/        # Pure data layer — no UI dependencies
    │   └── src/
    │       ├── lib.rs
    │       ├── models/     # SystemSnapshot, CPU, memory, disk, network,
    │       │               # process, process_detail, sensor, system,
    │       │               # connection, battery, container, container_detail,
    │       │               # signal, config
    │       ├── collector.rs  # SystemCollector wrapping sysinfo with
    │       │                 # ring-buffer history for time-series
    │       └── alert.rs      # AlertEngine with 4-tier severity levels
    └── raptop-tui/         # Terminal UI — depends only on raptop-core
        └── src/
            ├── lib.rs
            ├── app.rs      # App struct, event loop, keyboard + mouse handling
            ├── theme.rs    # 7 themes with 35 color fields + helpers
            └── widgets/    # 19 widget modules
                ├── header          # System info bar with alerts
                ├── cpu             # Per-core segmented bars + history chart
                ├── memory          # RAM/swap usage bars
                ├── disk            # Disk usage + I/O sparklines
                ├── network         # Interface table + RX/TX sparklines
                ├── process         # Interactive sortable/filterable table
                ├── process_detail  # /proc deep-dive (cgroups, namespaces, maps, fds)
                ├── sensor          # Temperature readings with severity colors
                ├── cpu_clock       # Maps sensor labels to the matching CPU clock
                ├── help            # Keybinding reference popup
                ├── system_detail   # Neofetch-style system overview
                ├── connections     # TCP/UDP connections (ss/netstat style)
                ├── battery         # Charge, health, and power state
                ├── docker          # Container list (Docker + Podman)
                ├── container_detail # Container deep-dive with resource limits
                ├── signal_dialog   # Signal selection popup (SIGTERM, SIGKILL, etc.)
                └── cgroup_explorer # Cgroup v2 hierarchy browser
```

### Why this architecture?

The `raptop-core` crate has **zero UI dependencies**. It only depends on `sysinfo`,
`serde`, `chrono`, `libc`, and `thiserror`. This means you can build alternative frontends —
OpenGL, Qt, Web (via WASM), Egui, or a REST API — that consume the same
`SystemSnapshot` data model and `SystemCollector` without pulling in any TUI code.

### Key abstractions

- **`SystemSnapshot`** — A point-in-time capture of all system metrics (CPU with
  per-core usr/sys/idle, memory, disks, networks, processes, sensors, batteries,
  containers, system info, load average)
- **`SystemCollector`** — Wraps `sysinfo` and `/proc` parsing, maintains ring-buffer
  history (`VecDeque`) for CPU/memory/network/disk time-series with configurable depth
- **`AlertEngine`** — Evaluates snapshots against configurable threshold rules,
  producing 4-tier alerts: Ok, Careful, Warning, Critical

## Configuration

raptop reads `$XDG_CONFIG_HOME/raptop/config.toml` (usually `~/.config/raptop/config.toml`)
on startup; missing keys, or a missing file, fall back to the defaults below. The settings
overlay (`F2`, then `Ctrl+S`) writes the file. A config at the old location
`~/.config/raptop.toml` is still read and moves to the new path on the next save. If the
file cannot be parsed, raptop says so and starts with the defaults; saving from the
settings overlay then keeps the broken file as `config.toml.bak` instead of overwriting it.
CLI arguments override config values.

```toml
theme = "cyberpunk"
refresh_ms = 1000
default_view = 1                    # 1=Dashboard … 9=Cgroup, 10=Connections, 11=Docker
show_kernel_threads = false
show_threads = false                 # list threads as rows of their own (H)
show_cpu_idle = true                 # idle line in the CPU breakdown graphs
mouse_enabled = true
show_header = true
process_sort_field = "cpu"
sort_direction = "desc"
export_format = "json"               # "json" (whole snapshot) or "csv" (process table)
# export_dir = "/home/you/exports"  # default: $XDG_STATE_HOME/raptop/exports (~/.local/state/…)
docker_socket = "/var/run/docker.sock"
docker_grouping = false              # keep each container's processes together in the process list
hidden_interfaces = ["lo", "veth*"]  # exact names, or a prefix ending in *
hidden_mounts = ["/snap", "/boot/efi"] # these mount points and everything below
```

## Testing

```bash
# Run all workspace tests with nextest (recommended)
cargo nextest run --workspace

# Run clippy (treat warnings as errors)
cargo clippy --workspace -- -D warnings
```

Current test coverage: **292 tests** across both crates — 132 TUI unit tests, 38 widget
snapshot tests (via [insta](https://insta.rs)), 97 core unit tests, and 25 doc tests.
All 17 widget modules have 100% snapshot test coverage.

## Dependencies

| Crate | Version | Purpose |
|-------|---------|---------|
| `sysinfo` | 0.34 | Cross-platform system information |
| `ratatui` | 0.29 | Terminal UI framework |
| `crossterm` | 0.28 | Terminal backend (events, raw mode, mouse) |
| `clap` | 4 | CLI argument parsing with derive |
| `serde` | 1 | Serialization for snapshots and config |
| `serde_json` | 1 | JSON export |
| `toml` | 0.8 | Config file parsing |
| `chrono` | 0.4 | Timestamp handling |
| `libc` | 0.2 | /proc filesystem and signal support |
| `thiserror` | 2 | Library error types |
| `anyhow` | 1 | Application error handling |
| `tracing` | 0.1 | Structured logging |
| `tracing-subscriber` | 0.3 | Log output with env-filter |
| `insta` | 1 | Snapshot testing (dev) |

## License

MIT — see [LICENSE](LICENSE) for details.

---

*Built with Rust and a lot of love for terminal aesthetics.*
