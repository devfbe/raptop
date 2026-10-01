//! # 🦖 raptop-core
//!
//! The **frontend-agnostic** core library for the raptop system monitor.
//!
//! This crate provides:
//! - **Data models** (`models`) — Pure data structures representing system state snapshots
//! - **Collector** (`collector`) — System data collection powered by `sysinfo` and `/proc`/`/sys`
//! - **History** (`history`) — Ring buffers of recent values for graphs, fed with snapshots
//! - **Alerts** (`alert`) — Threshold-based alert system inspired by glances
//!
//! ## 🏗️ Architecture
//!
//! ```text
//! ┌─────────────────────────────────────────┐
//! │         Any Frontend (TUI/Qt/GL/Web)    │
//! │                                         │
//! │  renders SystemSnapshot + History       │
//! └──────────────┬──────────────────────────┘
//!                │  calls refresh(), gets snapshots
//! ┌──────────────▼──────────────────────────┐
//! │           raptop-core                   │
//! │                                         │
//! │  SystemCollector ──► SystemSnapshot     │
//! │  History         ◄── SystemSnapshot     │
//! │  AlertEngine     ──► AlertState         │
//! └─────────────────────────────────────────┘
//! ```
//!
//! Frontends only depend on this crate. They call [`collector::SystemCollector::refresh`]
//! to obtain a [`models::SystemSnapshot`] and render it however they like. A
//! refresh reads a few hundred files and can block on a stuck file system, so
//! interactive frontends run the collector on a thread of its own.
//!
//! ## 🐧 Platform
//!
//! Linux only: the collector reads `/proc`, `/sys` and the cgroup v2
//! hierarchy, and signals use pidfds where the kernel has them. Building for
//! another target
//! fails with a compile error rather than producing a binary that shows
//! nothing.

#![warn(missing_docs)]

#[cfg(not(target_os = "linux"))]
compile_error!("raptop currently supports Linux only");

pub mod alert;
pub mod collector;
pub mod export;
pub mod history;
pub mod models;
pub mod paths;
pub mod sanitize;

/// Re-export commonly used types for convenience.
pub mod prelude {
    pub use crate::alert::{AlertEngine, AlertLevel, AlertRule, AlertState, Metric};
    pub use crate::collector::SystemCollector;
    pub use crate::models::*;
}
