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

## ✨ Features

- 🔥 **Real-time monitoring** — CPU, memory, swap, disks, network, processes, and temperatures
- 🎨 **7 stunning themes** — Cyberpunk, Dracula, Nord, Gruvbox, Tokyo Night, Catppuccin Mocha, Matrix
- 📊 **Time-series graphs** — CPU and memory history sparklines and charts with configurable depth
- 📋 **Interactive process table** — Sort by CPU/memory/PID/name, filter with regex, scroll and navigate
- 🚨 **Alert engine** — Automatic threshold-based alerts for CPU, memory, and swap usage
- ⚡ **Adjustable refresh rate** — From 200ms to 10s, changeable on the fly with `+`/`-`
- 🖥️ **7 views** — Dashboard overview + dedicated detail views for each subsystem
- 🏗️ **Clean architecture** — Strict separation between data layer and UI for future frontend extensibility
- ⏸️ **Pause & resume** — Freeze the display to inspect a snapshot without data updating

## 📦 Installation

### From source

```bash
git clone https://github.com/raptop/raptop.git
cd raptop
cargo build --release
```

The binary will be at `target/release/raptop`.

### With cargo install

```bash
cargo install --path .
```

## 🚀 Usage

```bash
# Launch with default settings (Cyberpunk theme, 1s refresh)
raptop

# Choose a theme
raptop --theme dracula
raptop --theme nord
raptop --theme matrix

# Set refresh interval (in milliseconds)
raptop --refresh 500

# Enable debug logging (writes to /tmp/raptop.log)
raptop --debug

# Combine options
raptop --theme tokyo-night --refresh 2000 --debug
```

### CLI Options

| Flag | Short | Description | Default |
|------|-------|-------------|---------|
| `--theme <name>` | `-t` | Color theme | `cyberpunk` |
| `--refresh <ms>` | `-r` | Refresh interval in milliseconds | `1000` |
| `--debug` | `-d` | Enable debug logging to `/tmp/raptop.log` | `false` |

## ⌨️ Keybindings

### General

| Key | Action |
|-----|--------|
| `q` / `Q` / `Esc` | Quit (Esc closes help overlay first) |
| `Ctrl+C` | Force quit |
| `?` / `F1` | Toggle help overlay |
| `Space` | Pause / resume auto-refresh |
| `+` / `=` | Increase refresh rate (faster, min 200ms) |
| `-` | Decrease refresh rate (slower, max 10s) |

### Navigation

| Key | Action |
|-----|--------|
| `1` | Dashboard (all panels) |
| `2` | CPU detail view |
| `3` | Memory detail view |
| `4` | Disk detail view |
| `5` | Network detail view |
| `6` | Process detail view |
| `7` | Sensor / temperature view |
| `Tab` | Cycle to next view |

### Themes

| Key | Action |
|-----|--------|
| `t` | Next theme |
| `T` | Previous theme |

### Process Table

| Key | Action |
|-----|--------|
| `j` / `Down` | Select next process |
| `k` / `Up` | Select previous process |
| `g` / `Home` | Jump to first process |
| `G` / `End` | Jump to last process |
| `<` / `,` | Previous sort column |
| `>` / `.` | Next sort column |
| `r` | Reverse sort direction |
| `/` | Enter filter mode (type to search, Enter/Esc to exit) |

## 🎨 Themes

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

## 🏗️ Architecture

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
    │       │               # process, sensor, system info data structs
    │       ├── collector.rs  # SystemCollector wrapping sysinfo with
    │       │                 # ring-buffer history for time-series
    │       └── alert.rs      # AlertEngine with 4-tier severity levels
    └── raptop-tui/         # Terminal UI — depends only on raptop-core
        └── src/
            ├── lib.rs
            ├── app.rs      # App struct, event loop, keyboard handling
            ├── theme.rs    # 7 themes + color utilities
            └── widgets/    # 8 widget modules (header, cpu, memory,
                            # disk, network, process, sensor, help)
```

### Why this architecture?

The `raptop-core` crate has **zero UI dependencies**. It only depends on `sysinfo`,
`serde`, `chrono`, and `thiserror`. This means you can build alternative frontends —
OpenGL, Qt, Web (via WASM), Egui, or a REST API — that consume the same
`SystemSnapshot` data model and `SystemCollector` without pulling in any TUI code.

### Key abstractions

- **`SystemSnapshot`** — A point-in-time capture of all system metrics (CPU, memory,
  disks, networks, processes, sensors, system info, load average)
- **`SystemCollector`** — Wraps `sysinfo` and maintains ring-buffer history
  (`VecDeque`) for CPU/memory/network time-series with configurable depth
- **`AlertEngine`** — Evaluates snapshots against configurable threshold rules,
  producing 4-tier alerts: Ok, Careful, Warning, Critical

## 🧪 Testing

```bash
# Run all workspace tests (unit + doc tests)
cargo test --workspace

# Run with nextest for better output and parallelism
cargo nextest run --workspace

# Run clippy (treat warnings as errors)
cargo clippy -- -D warnings
```

Current test coverage: **83 unit tests + 12 doc tests = 95 tests** across both crates.

## 🔧 Dependencies

| Crate | Version | Purpose |
|-------|---------|---------|
| `sysinfo` | 0.34 | Cross-platform system information |
| `ratatui` | 0.29 | Terminal UI framework |
| `crossterm` | 0.28 | Terminal backend (events, raw mode) |
| `clap` | 4 | CLI argument parsing with derive |
| `serde` | 1 | Serialization for snapshots and config |
| `chrono` | 0.4 | Timestamp handling |
| `thiserror` | 2 | Library error types |
| `anyhow` | 1 | Application error handling |
| `tracing` | 0.1 | Structured logging |
| `tracing-subscriber` | 0.3 | Log output with env-filter |

## 📄 License

MIT — see [LICENSE](LICENSE) for details.

---

*Built with 🦀 Rust and a lot of love for terminal aesthetics.*
