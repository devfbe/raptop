//! # 🧩 Widget Registry — raptop TUI Dashboard Panels
//!
//! This module re-exports all widget submodules that compose the raptop
//! monitoring dashboard. Each widget is designed as an **autonomous plugin**:
//! a self-contained rendering unit that receives its data slice, theme, and
//! optional interactive state, then draws itself into the given terminal area.
//!
//! ## Architecture
//!
//! ```text
//!   App (app.rs)
//!     │
//!     ├── Collects data via raptop-core SystemCollector
//!     ├── Stores per-widget state (TableState, sort fields, selection)
//!     └── Calls widget render functions with (Frame, Rect, Theme, Data, State)
//!           │
//!           ├── header::render_header          — 🏠 Top status bar (host, CPU%, MEM%, load, uptime)
//!           ├── cpu::render_cpu                — 🔥 CPU panel (per-core bars + history sparklines)
//!           ├── memory::render_memory          — 🧠 Memory panel (segmented used|cached|buffers|free)
//!           ├── disk::render_disks             — 💾 Disk panel (sortable table)
//!           ├── disk::render_disk_io_chart     — 📈 Per-disk I/O line chart (full-screen only)
//!           ├── network::render_network        — 🌐 Network panel (sortable table + RX/TX sparklines)
//!           ├── process::render_processes      — 📊 Process table (sortable, 12 columns incl. MEM%)
//!           ├── process_tree::render_process_tree — 🌳 Process tree (Unicode tree chars + MEM%)
//!           ├── process_detail::render_process_detail — 🔍 Process drill-down (smaps, OOM gauge, FD gauge)
//!           ├── connections::render_connections — 🔗 Network connections table (sortable, 7 fields)
//!           ├── docker::render_docker          — 🐳 Container list (Docker + Podman)
//!           ├── container_detail::render_container_detail — 🐳 Container drill-down (cgroup limits, gauges)
//!           ├── health::render_health          — ❤️ Hardware health (temps + batteries + fans)
//!           ├── sensor::render_sensors         — 🌡️ Temperature sensors (used by dashboard overview)
//!           ├── battery::render_batteries      — 🔋 Battery gauges (legacy, kept for reference)
//!           ├── system_detail::render_system_detail — 🖥️ Neofetch-style system info
//!           ├── cgroup_explorer::render_cgroup_explorer — 📂 Cgroup v2 filesystem browser
//!           ├── help::render_help              — ❓ Scrollable help overlay
//!           └── signal_dialog::render_signal_dialog — ⚡ Signal send dialog
//! ```
//!
//! ## Widget contract
//!
//! Every `render_*` function follows the same contract:
//!
//! 1. **Pure rendering** — no side effects, no data mutation, no I/O
//! 2. **Graceful degradation** — if terminal is too small, show a fallback message
//! 3. **Theme-aware** — all colors come from the `Theme` struct, never hardcoded
//! 4. **Data immutable** — widgets receive `&T` references, never owned data
//! 5. **State optional** — interactive widgets take `&mut WidgetState` for selection/sort
//!
//! ## Adding a new widget
//!
//! 1. Create `widgets/my_widget.rs` with a `//!` doc header describing the plugin
//! 2. Add `pub mod my_widget;` below
//! 3. Wire the `render_*` function in `app.rs` for the appropriate `View` variant
//! 4. Add keybindings in `App::handle_key()` if the widget is interactive
//! 5. Add snapshot tests in `tests/widget_snapshots.rs`

pub mod battery;
pub mod cgroup_explorer;
pub mod connections;
pub mod container_detail;
pub mod cpu;
pub mod disk;
pub mod docker;
pub mod header;
pub mod health;
pub mod help;
pub mod memory;
pub mod network;
pub mod process;
pub mod process_detail;
pub mod process_tree;
pub mod sensor;
pub mod signal_dialog;
pub mod system_detail;
