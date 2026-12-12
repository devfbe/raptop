//! # 🧩 Widgets — raptop's panels and views
//!
//! One module per panel or view. Each exposes a `render_*` function that
//! receives the frame, its area, the theme, its slice of data and — for
//! interactive widgets — a `&mut` state (selection, sort, scroll), and
//! draws itself into that area.
//!
//! These modules are public so the snapshot tests in `tests/` can render
//! each widget on its own. They are not meant as a stable API.
//!
//! ## Overview
//!
//! ```text
//!   App (app.rs)
//!     │
//!     ├── Receives snapshots from the collector thread
//!     ├── Stores per-widget state (selection, sort fields, scroll)
//!     └── Calls widget render functions with (Frame, Rect, Theme, Data, State)
//!           │
//!           ├── header::render_header          — 🏠 Top bar (host, CPU, memory, load, uptime)
//!           ├── cpu::render_cpu                — 🔥 CPU panel (per-core bars + history graphs)
//!           ├── memory::render_memory          — 🧠 Memory panel (used | cached | buffers | free)
//!           ├── gpu::render_gpus               — 🎮 GPU panels (Intel, AMD, NVIDIA: busy + history, VRAM, clock, temp, power, throttling)
//!           ├── gpu_detail::render_gpu_detail  — 🎮 GPU view: every reading, GPU processes
//!           ├── disk::render_disks             — 💾 Disk table (sortable)
//!           ├── disk::render_disk_io_chart     — 📈 Per-disk I/O chart (Disk view)
//!           ├── network::render_network        — 🌐 Interface table (sortable) + RX/TX graphs
//!           ├── process::render_processes      — 📊 Process table (sortable, filterable)
//!           ├── process_tree::render_process_tree — 🌳 Process tree
//!           ├── process_detail::render_process_detail — 🔍 Process drill-down
//!           ├── connections::render_connections — 🔗 Network connections (sortable)
//!           ├── docker::render_docker          — 🐳 Container list
//!           ├── container_detail::render_container_detail — 🐳 Container drill-down
//!           ├── health::render_health          — ❤️ Temperatures, batteries, fans
//!           ├── sensor::render_sensors         — 🌡️ Temperature table
//!           ├── system_detail::render_system_detail — 🖥️ Neofetch-style system info
//!           ├── cgroup_explorer::render_cgroup_explorer — 📂 Cgroup v2 browser
//!           ├── help::render_help              — ❓ Scrollable help overlay
//!           └── signal_dialog::render_signal_dialog — ⚡ Signal dialog
//! ```
//!
//! ## Widget contract
//!
//! Every `render_*` function follows the same contract:
//!
//! 1. **Rendering only** — no I/O; the only thing a widget changes is its
//!    own state (e.g. clamping a selection to the rows that exist)
//! 2. **Graceful degradation** — any area size, down to zero, must not panic
//! 3. **Theme-aware** — colors come from the `Theme`
//! 4. **Data borrowed** — widgets receive `&T` references, never owned data
//! 5. **State optional** — interactive widgets take `&mut` state for selection/sort
//!
//! ## Adding a new widget
//!
//! 1. Create `widgets/my_widget.rs` with a `//!` doc header describing the plugin
//! 2. Add `pub mod my_widget;` below
//! 3. Wire the `render_*` function in `app.rs` for the appropriate `View` variant
//! 4. Add keybindings in `App::handle_key()` if the widget is interactive
//! 5. Add snapshot tests in `tests/widget_snapshots.rs`

pub mod bar;
pub mod cgroup_explorer;
pub mod connections;
pub mod container_detail;
pub mod cpu;
pub mod cpu_clock;
pub mod disk;
pub mod docker;
pub mod gpu;
pub mod gpu_detail;
pub mod header;
pub mod health;
pub mod help;
pub mod key_hints;
pub mod memory;
pub mod network;
pub mod process;
pub mod process_detail;
pub mod process_tree;
pub mod sensor;
pub mod settings;
pub mod signal_dialog;
pub mod system_detail;
pub mod table_layout;
