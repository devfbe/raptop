//! # 🦖 raptop-tui
//!
//! The terminal frontend of the raptop system monitor, built on
//! [ratatui](https://ratatui.rs). It renders the snapshots that
//! `raptop-core` collects; the same core could drive another frontend.
//!
//! The binary needs three things from this crate: [`terminal::init`] to
//! take over the terminal, [`app::App`] to run the event loop, and
//! [`theme::ThemeName`] to pick a color theme.
//!
//! ## 🏗️ Architecture
//!
//! ```text
//! ┌────────────────────────────────────────────────┐
//! │                  raptop-tui                    │
//! │                                                │
//! │  App ── event loop, key/mouse handling, views  │
//! │   │                                            │
//! │   ├──► collector thread (refreshes off the UI) │
//! │   ├──► widgets/  one render_* module per panel │
//! │   └──► theme     color themes + formatting     │
//! └────────────────────┬───────────────────────────┘
//!                      │ depends on
//! ┌────────────────────▼───────────────────────────┐
//! │               raptop-core                      │
//! │  SystemCollector → SystemSnapshot → History    │
//! │  AlertEngine (threshold alerts)                │
//! └────────────────────────────────────────────────┘
//! ```

#![warn(missing_docs)]

pub mod app;
mod collector_thread;
pub mod terminal;
pub mod theme;
pub mod widgets;
