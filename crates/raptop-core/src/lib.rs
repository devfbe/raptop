//! # 🦖 raptop-core
//!
//! The **frontend-agnostic** core library for the raptop system monitor.
//!
//! This crate provides:
//! - **Data models** (`models`) — Pure data structures representing system state snapshots
//! - **Collectors** (`collector`) — System data collection powered by `sysinfo`
//! - **Alerts** (`alert`) — Threshold-based alert system inspired by glances
//! - **Provider trait** (`DataProvider`) — The contract any frontend implements against
//!
//! ## 🏗️ Architecture
//!
//! ```text
//! ┌─────────────────────────────────────────┐
//! │           Any Frontend (TUI/Qt/GL/Web)   │
//! │                                         │
//! │  impl DataProvider ◄── SystemSnapshot   │
//! └──────────────┬──────────────────────────┘
//!                │  borrows / polls
//! ┌──────────────▼──────────────────────────┐
//! │           raptop-core                    │
//! │                                         │
//! │  SystemCollector ──► SystemSnapshot      │
//! │  AlertEngine     ──► Vec<Alert>          │
//! └─────────────────────────────────────────┘
//! ```
//!
//! Frontends only depend on this crate. They call [`collector::SystemCollector::refresh`]
//! to obtain a [`models::SystemSnapshot`] and render it however they like.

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
