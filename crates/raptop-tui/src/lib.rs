//! # 🦖 raptop-tui
//!
//! Terminal UI frontend for raptop — a blazing-fast system monitor.
//!
//! This crate provides the Ratatui-based TUI that renders system data
//! from `raptop-core`. It is designed as one possible frontend — the
//! same core library could drive a Qt, OpenGL, or web-based frontend.
//!
//! ## 🏗️ Architecture
//!
//! ```text
//! ┌────────────────────────────────────────────────┐
//! │                  raptop-tui                     │
//! │                                                │
//! │  App ──► draws ──► widgets/ (17 modules)       │
//! │   │                 ├── header                  │
//! │   │                 ├── cpu                     │
//! │   │                 ├── memory                  │
//! │   │                 ├── disk                    │
//! │   │                 ├── network                 │
//! │   │                 ├── process                 │
//! │   │                 ├── process_detail          │
//! │   │                 ├── process_tree            │
//! │   │                 ├── sensor                  │
//! │   │                 ├── help                    │
//! │   │                 ├── system_detail           │
//! │   │                 ├── connections             │
//! │   │                 ├── battery                 │
//! │   │                 ├── docker                  │
//! │   │                 ├── container_detail        │
//! │   │                 ├── signal_dialog           │
//! │   │                 └── cgroup_explorer         │
//! │   │                                            │
//! │   └──► theme.rs (7 color themes)               │
//! └────────────────────┬───────────────────────────┘
//!                      │ depends on
//! ┌────────────────────▼───────────────────────────┐
//! │               raptop-core                      │
//! │  SystemCollector → SystemSnapshot              │
//! │  AlertEngine (4-tier threshold alerts)         │
//! └────────────────────────────────────────────────┘
//! ```

pub mod app;
mod collector_thread;
pub mod terminal;
pub mod theme;
pub mod widgets;
