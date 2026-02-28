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
//! ┌───────────────────────────────────────┐
//! │              raptop-tui               │
//! │                                       │
//! │  App ──► draws ──► widgets/           │
//! │   │                 ├── header         │
//! │   │                 ├── cpu            │
//! │   │                 ├── memory         │
//! │   │                 ├── disk           │
//! │   │                 ├── network        │
//! │   │                 ├── process        │
//! │   │                 ├── sensor         │
//! │   │                 └── help           │
//! │   │                                   │
//! │   └──► theme.rs (7 color themes)      │
//! └───────────────┬───────────────────────┘
//!                 │ depends on
//! ┌───────────────▼───────────────────────┐
//! │            raptop-core                │
//! │  SystemCollector → SystemSnapshot     │
//! └───────────────────────────────────────┘
//! ```

pub mod app;
pub mod theme;
pub mod widgets;
