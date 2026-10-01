//! # 🔍 Process Detail Panel
//!
//! A comprehensive drill-down widget for a single Linux process, displaying
//! all the rich data gathered from `/proc/<pid>/*` pseudo-files.
//!
//! ## 📊 Data consumed
//!
//! The panel renders a [`ProcessDetail`] struct which includes:
//! - **Identity** 🪪 — PID, cmdline, exe path, cwd, root, UID/GID, login UID
//! - **Memory maps** 🗺️ — Aggregated `smaps_rollup` entries (Rss, Pss, Shared, Private, Swap, …)
//! - **I/O stats** 💾 — Read/write bytes and syscall counts from `/proc/PID/io`
//! - **OOM info** ☠️ — OOM score (0-1000) with visual gauge bar and adjustment value
//! - **File descriptors** 📂 — Open FD count vs. limit, with visual gauge bar
//! - **Threading** 🧵 — Thread count, voluntary/involuntary context switches
//! - **Cgroups** 📦 — Hierarchy IDs, controllers, and paths from `/proc/PID/cgroup`
//! - **Namespaces** 🏷️ — Type, inode, and raw symlink value from `/proc/PID/ns/*`
//! - **Environment** 🌍 — Preview of environment variables from `/proc/PID/environ`
//!
//! ## ⌨️ Interactions
//!
//! - **Enter** on a process row in the main table opens this panel
//! - **Esc** returns to the view it was opened from
//! - **Shift+Tab** moves the focus between the memory maps, memory regions,
//!   shared libraries, cgroups, namespaces and environment panels;
//!   **j/k/Home/End** scroll the focused one
//! - Environment values are hidden; **Enter** reveals the selected one
//!
//! ## 🧩 Where it's used
//!
//! Rendered by the app for its process detail view.
//! The outer frame draws a double-bordered box with the PID in the title bar.

use std::borrow::Cow;
use std::collections::HashSet;

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Cell, Paragraph, Row, Table, TableState},
};

use raptop_core::models::ProcessDetail;

use crate::theme::{Theme, format_bytes};
use crate::widgets::table_layout::truncate_with_ellipsis;

/// Focusable panel within the Process Detail view.
///
/// `Shift+Tab` cycles focus between these panels. The focused panel
/// receives keyboard navigation (j/k/Home/End) and is rendered with
/// a highlighted border.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum DetailPanel {
    /// Memory Maps (smaps_rollup) table.
    #[default]
    MemoryMaps,
    /// Aggregated memory regions from `/proc/PID/maps`.
    MemoryRegions,
    /// Shared libraries loaded by the process.
    SharedLibraries,
    /// Cgroup membership table.
    Cgroups,
    /// Namespace inode table.
    Namespaces,
    /// Scrollable environment variable list.
    Environment,
}

impl DetailPanel {
    /// All panels in cycle order.
    pub(crate) const ALL: &'static [DetailPanel] = &[
        DetailPanel::MemoryMaps,
        DetailPanel::MemoryRegions,
        DetailPanel::SharedLibraries,
        DetailPanel::Cgroups,
        DetailPanel::Namespaces,
        DetailPanel::Environment,
    ];

    /// Cycle to the next panel.
    pub(crate) fn next(self) -> Self {
        match self {
            Self::MemoryMaps => Self::MemoryRegions,
            Self::MemoryRegions => Self::SharedLibraries,
            Self::SharedLibraries => Self::Cgroups,
            Self::Cgroups => Self::Namespaces,
            Self::Namespaces => Self::Environment,
            Self::Environment => Self::MemoryMaps,
        }
    }

    /// Short display label for the tab bar indicator.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::MemoryMaps => "Maps",
            Self::MemoryRegions => "Rgns",
            Self::SharedLibraries => "Libs",
            Self::Cgroups => "Cgrp",
            Self::Namespaces => "NS",
            Self::Environment => "Env",
        }
    }
}

/// Scroll state for a single panel (selected row + scroll offset).
#[derive(Debug, Default)]
pub(crate) struct PanelScroll {
    /// Currently selected row index.
    pub(crate) selected: usize,
    /// Scroll offset (first visible row).
    pub(crate) offset: usize,
}

impl PanelScroll {
    /// Move selection up by one.
    pub(crate) fn up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    /// Move selection down by one, clamped to `count - 1`.
    pub(crate) fn down(&mut self, count: usize) {
        if count > 0 {
            self.selected = (self.selected + 1).min(count - 1);
        }
    }

    /// Jump to the first row.
    pub(crate) fn first(&mut self) {
        self.selected = 0;
        self.offset = 0;
    }

    /// Jump to the last row.
    pub(crate) fn last(&mut self, count: usize) {
        if count > 0 {
            self.selected = count - 1;
        }
    }

    /// Clamp selected index and adjust scroll offset so the selected
    /// row is visible within `visible_rows` lines.
    pub(crate) fn adjust_scroll(&mut self, count: usize, visible_rows: usize) {
        if count == 0 {
            self.selected = 0;
            self.offset = 0;
            return;
        }
        if self.selected >= count {
            self.selected = count - 1;
        }
        if self.selected < self.offset {
            self.offset = self.selected;
        } else if self.selected >= self.offset + visible_rows {
            self.offset = self.selected + 1 - visible_rows;
        }
    }
}

/// Interactive state for the process detail view.
///
/// Tracks the focused panel and per-panel scroll/selection state.
#[derive(Debug, Default)]
pub struct ProcessDetailState {
    /// Currently focused panel.
    pub(crate) focused_panel: DetailPanel,

    /// Scroll state for Memory Maps panel.
    pub(crate) maps_scroll: PanelScroll,
    /// Scroll state for Memory Regions panel.
    pub(crate) regions_scroll: PanelScroll,
    /// Scroll state for Shared Libraries panel.
    pub(crate) libs_scroll: PanelScroll,
    /// Scroll state for Cgroups panel.
    pub(crate) cgroups_scroll: PanelScroll,
    /// Scroll state for Namespaces panel.
    pub(crate) ns_scroll: PanelScroll,

    /// Currently selected environment variable index.
    pub(crate) env_selected: usize,
    /// Scroll offset for the environment variable list.
    pub(crate) env_scroll: usize,
    /// Set of env var indices whose values have been revealed.
    pub(crate) env_revealed: HashSet<usize>,
}

impl ProcessDetailState {
    /// Move selection up in the currently focused panel.
    pub(crate) fn focus_up(&mut self) {
        match self.focused_panel {
            DetailPanel::MemoryMaps => self.maps_scroll.up(),
            DetailPanel::MemoryRegions => self.regions_scroll.up(),
            DetailPanel::SharedLibraries => self.libs_scroll.up(),
            DetailPanel::Cgroups => self.cgroups_scroll.up(),
            DetailPanel::Namespaces => self.ns_scroll.up(),
            DetailPanel::Environment => {
                self.env_selected = self.env_selected.saturating_sub(1);
            }
        }
    }

    /// Move selection down in the currently focused panel, given item counts.
    pub(crate) fn focus_down(&mut self, detail: &ProcessDetail) {
        match self.focused_panel {
            DetailPanel::MemoryMaps => self.maps_scroll.down(detail.memory_maps.len()),
            DetailPanel::MemoryRegions => self.regions_scroll.down(detail.memory_regions.len()),
            DetailPanel::SharedLibraries => self.libs_scroll.down(detail.shared_libraries.len()),
            DetailPanel::Cgroups => self.cgroups_scroll.down(detail.cgroups.len()),
            DetailPanel::Namespaces => self.ns_scroll.down(detail.namespaces.len()),
            DetailPanel::Environment => {
                let count = detail.environ.len();
                if count > 0 {
                    self.env_selected = (self.env_selected + 1).min(count - 1);
                }
            }
        }
    }

    /// Jump to the first row in the focused panel.
    pub(crate) fn focus_first(&mut self) {
        match self.focused_panel {
            DetailPanel::MemoryMaps => self.maps_scroll.first(),
            DetailPanel::MemoryRegions => self.regions_scroll.first(),
            DetailPanel::SharedLibraries => self.libs_scroll.first(),
            DetailPanel::Cgroups => self.cgroups_scroll.first(),
            DetailPanel::Namespaces => self.ns_scroll.first(),
            DetailPanel::Environment => {
                self.env_selected = 0;
                self.env_scroll = 0;
            }
        }
    }

    /// Jump to the last row in the focused panel.
    pub(crate) fn focus_last(&mut self, detail: &ProcessDetail) {
        match self.focused_panel {
            DetailPanel::MemoryMaps => self.maps_scroll.last(detail.memory_maps.len()),
            DetailPanel::MemoryRegions => self.regions_scroll.last(detail.memory_regions.len()),
            DetailPanel::SharedLibraries => self.libs_scroll.last(detail.shared_libraries.len()),
            DetailPanel::Cgroups => self.cgroups_scroll.last(detail.cgroups.len()),
            DetailPanel::Namespaces => self.ns_scroll.last(detail.namespaces.len()),
            DetailPanel::Environment => {
                if !detail.environ.is_empty() {
                    self.env_selected = detail.environ.len() - 1;
                }
            }
        }
    }

    /// Toggle reveal of the currently selected env var value.
    pub(crate) fn env_toggle_reveal(&mut self) {
        if self.env_revealed.contains(&self.env_selected) {
            self.env_revealed.remove(&self.env_selected);
        } else {
            self.env_revealed.insert(self.env_selected);
        }
    }

    /// Cycle focus to the next panel.
    pub(crate) fn cycle_panel(&mut self) {
        self.focused_panel = self.focused_panel.next();
    }

    /// Reset state (e.g. when entering a new process detail).
    pub(crate) fn reset(&mut self) {
        self.focused_panel = DetailPanel::default();
        self.maps_scroll = PanelScroll::default();
        self.regions_scroll = PanelScroll::default();
        self.libs_scroll = PanelScroll::default();
        self.cgroups_scroll = PanelScroll::default();
        self.ns_scroll = PanelScroll::default();
        self.env_selected = 0;
        self.env_scroll = 0;
        self.env_revealed.clear();
    }
}

/// 🔍 Render the full process detail view.
///
/// The view uses a content-adaptive layout:
/// - **Top**: Process identity (PID, cmdline, exe, cwd, uid/gid) — fixed height
/// - **Middle-left**: Memory map summary (smaps_rollup) — flexible
/// - **Middle-left**: Memory regions (from /proc/PID/maps) — adaptive
/// - **Middle-left**: Shared libraries — adaptive
/// - **Middle-left-bottom**: Cgroup memberships — adaptive to content
/// - **Middle-right-top**: I/O stats, OOM gauge, FD gauge — fixed height
/// - **Middle-right-bottom**: Namespace inodes — flexible
/// - **Bottom**: Environment variables — scrollable, values hidden until revealed
pub fn render_process_detail(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    detail: &ProcessDetail,
    state: &mut ProcessDetailState,
) {
    let outer_block = Block::default()
        .title(Line::from(vec![
            Span::styled(
                " 🔍 Process Detail ",
                Style::default()
                    .fg(theme.title)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("PID {} ", detail.pid),
                Style::default()
                    .fg(theme.fg_highlight)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("[Esc to go back] ", Style::default().fg(theme.fg_dim)),
        ]))
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(Style::default().fg(theme.border_focused));

    let inner = outer_block.inner(area);
    frame.render_widget(outer_block, area);

    if inner.width < 20 || inner.height < 10 {
        let msg = Paragraph::new("Terminal too small for detail view")
            .style(Style::default().fg(theme.fg_dim));
        frame.render_widget(msg, inner);
        return;
    }

    // Adaptive environment height: at least 6, at most 14, sized to content
    let environ_height = (detail.environ.len() + 3).clamp(6, 14) as u16;

    // Adaptive cgroup height: at least 4, sized to content + borders + header
    let cgroup_height = (detail.cgroups.len() + 3).max(4) as u16;

    // Adaptive shared libs height: at least 4, at most 10
    let libs_height = if detail.shared_libraries.is_empty() {
        0u16
    } else {
        (detail.shared_libraries.len().min(6) + 3).max(4) as u16
    };

    // Adaptive memory regions height: at least 4
    let regions_height = if detail.memory_regions.is_empty() {
        0u16
    } else {
        (detail.memory_regions.len() + 3).max(4) as u16
    };

    // Compute identity section height: cmdline wraps, others are 1 line each.
    // 2 for borders, 5 fixed lines (Exe, CWD, Root, UID/GID, Login UID)
    // + however many lines the cmdline wraps to (at least 1).
    let usable_w = inner.width.saturating_sub(2) as usize; // inner minus border chars
    let label_overhead = 15; // "{:>12} │ " = 12 + 3
    let value_width = usable_w.saturating_sub(label_overhead).max(1);
    let cmdline_lines = wrapped_line_count_up_to(&detail.cmdline, value_width, MAX_CMDLINE_LINES);
    let identity_height = (cmdline_lines + 5 + 2) as u16; // +5 other fields, +2 borders

    // Main vertical layout: identity, body, environ
    let main_chunks = Layout::vertical([
        Constraint::Length(identity_height), // Identity section (adaptive for cmdline wrap)
        Constraint::Min(10),                 // Body (memory + stats + cgroups + ns)
        Constraint::Length(environ_height),  // Environment preview (adaptive)
    ])
    .split(inner);

    // ─── Identity section ────────────────────────────────────────
    render_identity_section(frame, main_chunks[0], theme, detail);

    // ─── Body: two columns ───────────────────────────────────────
    let body_cols = Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(main_chunks[1]);

    // Left body: memory maps + regions + shared libs + cgroups
    let mut left_constraints = vec![Constraint::Min(8)]; // Memory maps table (flexible)
    if regions_height > 0 {
        left_constraints.push(Constraint::Length(regions_height));
    }
    if libs_height > 0 {
        left_constraints.push(Constraint::Length(libs_height));
    }
    left_constraints.push(Constraint::Length(cgroup_height));

    let left_rows = Layout::vertical(left_constraints).split(body_cols[0]);

    let mut left_idx = 0;
    render_memory_maps(
        frame,
        left_rows[left_idx],
        theme,
        detail,
        state.focused_panel == DetailPanel::MemoryMaps,
        &mut state.maps_scroll,
    );
    left_idx += 1;
    if regions_height > 0 {
        render_memory_regions(
            frame,
            left_rows[left_idx],
            theme,
            detail,
            state.focused_panel == DetailPanel::MemoryRegions,
            &mut state.regions_scroll,
        );
        left_idx += 1;
    }
    if libs_height > 0 {
        render_shared_libraries(
            frame,
            left_rows[left_idx],
            theme,
            detail,
            state.focused_panel == DetailPanel::SharedLibraries,
            &mut state.libs_scroll,
        );
        left_idx += 1;
    }
    render_cgroups(
        frame,
        left_rows[left_idx],
        theme,
        detail,
        state.focused_panel == DetailPanel::Cgroups,
        &mut state.cgroups_scroll,
    );

    // Right body: stats (fixed) + namespaces (flexible)
    let right_rows = Layout::vertical([
        Constraint::Length(16), // Stats (14 lines + 2 borders)
        Constraint::Min(6),     // Namespaces (flexible)
    ])
    .split(body_cols[1]);

    render_stats(frame, right_rows[0], theme, detail);
    render_namespaces(
        frame,
        right_rows[1],
        theme,
        detail,
        state.focused_panel == DetailPanel::Namespaces,
        &mut state.ns_scroll,
    );

    // ─── Environment variables ─────────────────────────────────
    render_environ(frame, main_chunks[2], theme, detail, state);
}

/// Render the process identity section (cmdline wraps, others truncate).
fn render_identity_section(frame: &mut Frame, area: Rect, theme: &Theme, detail: &ProcessDetail) {
    let block = Block::default()
        .title(Span::styled(
            " Identity ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style());

    let inner = block.inner(area);
    frame.render_widget(block, area);

    let max_w = inner.width as usize;
    let label_overhead = 15; // "{:>12} │ " = 12 + 3
    let value_width = max_w.saturating_sub(label_overhead).max(1);

    let truncate = |s: &str| truncate_with_ellipsis(s, value_width);

    // Cmdline wraps across multiple lines instead of truncating
    let cmdline = &detail.cmdline;
    let cmdline_chunks = cmdline_display_lines(cmdline, value_width);
    let mut lines: Vec<Line<'_>> = Vec::with_capacity(cmdline_chunks.len() + 5);
    if cmdline.is_empty() {
        lines.push(make_kv_line("Cmdline", "", theme));
    } else {
        for (i, chunk) in cmdline_chunks.iter().enumerate() {
            let label = if i == 0 { "Cmdline" } else { "" };
            lines.push(make_kv_line(label, chunk, theme));
        }
    }

    let exe_str = truncate(&detail.exe);
    let cwd_str = truncate(&detail.cwd);
    let root_str = truncate(&detail.root);
    let uid_gid_str = format!("{} / {}", detail.uid, detail.gid);

    lines.push(make_kv_line("Exe", &exe_str, theme));
    lines.push(make_kv_line("CWD", &cwd_str, theme));
    lines.push(make_kv_line("Root", &root_str, theme));
    lines.push(make_kv_line("UID/GID", &uid_gid_str, theme));
    lines.push(make_kv_line("Login UID", &detail.loginuid, theme));

    let paragraph = Paragraph::new(lines);
    frame.render_widget(paragraph, inner);
}

/// Render the smaps_rollup memory map summary table.
fn render_memory_maps(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    detail: &ProcessDetail,
    is_focused: bool,
    scroll: &mut PanelScroll,
) {
    let border_style = if is_focused {
        theme.border_focused_style()
    } else {
        theme.border_style()
    };

    let block = Block::default()
        .title(Span::styled(
            " Memory Maps (smaps) ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(border_style);

    if detail.memory_maps.is_empty() {
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let msg = Paragraph::new(Line::from(Span::styled(
            "No smaps data available",
            Style::default().fg(theme.fg_dim),
        )));
        frame.render_widget(msg, inner);
        return;
    }

    let header = Row::new(vec![
        Cell::from("Field").style(
            Style::default()
                .fg(theme.proc_header)
                .add_modifier(Modifier::BOLD),
        ),
        Cell::from("Value").style(
            Style::default()
                .fg(theme.proc_header)
                .add_modifier(Modifier::BOLD),
        ),
        Cell::from("Description").style(
            Style::default()
                .fg(theme.proc_header)
                .add_modifier(Modifier::BOLD),
        ),
    ]);

    let rows = detail.memory_maps.iter().map(|entry| {
        let color = if entry.key == "Rss" || entry.key == "Pss" {
            theme.mem_used
        } else if entry.key.starts_with("Shared") {
            theme.mem_cached
        } else if entry.key.starts_with("Private") {
            theme.sparkline_primary
        } else if entry.key == "Swap" || entry.key == "SwapPss" {
            theme.swap_used
        } else {
            theme.fg
        };

        Row::new(vec![
            Cell::from(entry.key.as_str()).style(
                Style::default()
                    .fg(theme.fg_highlight)
                    .add_modifier(Modifier::BOLD),
            ),
            Cell::from(format_bytes(entry.value_bytes))
                .style(Style::default().fg(color).add_modifier(Modifier::BOLD)),
            Cell::from(entry.description.as_str()).style(Style::default().fg(theme.fg_dim)),
        ])
    });

    let widths = [
        Constraint::Length(14),
        Constraint::Length(12),
        Constraint::Min(20),
    ];

    let table = Table::new(rows, widths)
        .header(header)
        .block(block)
        .row_highlight_style(theme.selection_style());

    if is_focused {
        let count = detail.memory_maps.len();
        let inner_height = area.height.saturating_sub(3) as usize; // borders + header
        scroll.adjust_scroll(count, inner_height);
        let mut table_state = TableState::default()
            .with_selected(Some(scroll.selected))
            .with_offset(scroll.offset);
        frame.render_stateful_widget(table, area, &mut table_state);
    } else {
        frame.render_widget(table, area);
    }
}

/// Render aggregated virtual memory regions from `/proc/PID/maps`.
fn render_memory_regions(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    detail: &ProcessDetail,
    is_focused: bool,
    scroll: &mut PanelScroll,
) {
    let border_style = if is_focused {
        theme.border_focused_style()
    } else {
        theme.border_style()
    };

    let block = Block::default()
        .title(Span::styled(
            " Memory Regions (maps) ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(border_style);

    if detail.memory_regions.is_empty() {
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let msg = Paragraph::new(Line::from(Span::styled(
            "No maps data available",
            Style::default().fg(theme.fg_dim),
        )));
        frame.render_widget(msg, inner);
        return;
    }

    let header = Row::new(vec![
        Cell::from("Region").style(
            Style::default()
                .fg(theme.proc_header)
                .add_modifier(Modifier::BOLD),
        ),
        Cell::from("Size").style(
            Style::default()
                .fg(theme.proc_header)
                .add_modifier(Modifier::BOLD),
        ),
        Cell::from("VMAs").style(
            Style::default()
                .fg(theme.proc_header)
                .add_modifier(Modifier::BOLD),
        ),
    ]);

    let rows = detail.memory_regions.iter().map(|region| {
        let color = match region.region_type.as_str() {
            "Heap" => theme.mem_used,
            "Stack" => theme.sparkline_primary,
            "Shared Libraries" => theme.mem_cached,
            "Anonymous" => theme.swap_used,
            "Mapped Files" => theme.fg_highlight,
            _ => theme.fg_dim,
        };

        Row::new(vec![
            Cell::from(region.region_type.as_str()).style(
                Style::default()
                    .fg(theme.fg_highlight)
                    .add_modifier(Modifier::BOLD),
            ),
            Cell::from(format_bytes(region.size_bytes))
                .style(Style::default().fg(color).add_modifier(Modifier::BOLD)),
            Cell::from(region.count.to_string()).style(Style::default().fg(theme.fg_dim)),
        ])
    });

    let widths = [
        Constraint::Length(18),
        Constraint::Length(12),
        Constraint::Min(4),
    ];

    let table = Table::new(rows, widths)
        .header(header)
        .block(block)
        .row_highlight_style(theme.selection_style());

    if is_focused {
        let count = detail.memory_regions.len();
        let inner_height = area.height.saturating_sub(3) as usize;
        scroll.adjust_scroll(count, inner_height);
        let mut table_state = TableState::default()
            .with_selected(Some(scroll.selected))
            .with_offset(scroll.offset);
        frame.render_stateful_widget(table, area, &mut table_state);
    } else {
        frame.render_widget(table, area);
    }
}

/// Render the list of shared libraries loaded by the process.
fn render_shared_libraries(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    detail: &ProcessDetail,
    is_focused: bool,
    scroll: &mut PanelScroll,
) {
    let border_style = if is_focused {
        theme.border_focused_style()
    } else {
        theme.border_style()
    };

    let block = Block::default()
        .title(Span::styled(
            " Shared Libraries ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(border_style);

    if detail.shared_libraries.is_empty() {
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let msg = Paragraph::new(Line::from(Span::styled(
            "No shared libraries found",
            Style::default().fg(theme.fg_dim),
        )));
        frame.render_widget(msg, inner);
        return;
    }

    let header = Row::new(vec![
        Cell::from("Library").style(
            Style::default()
                .fg(theme.proc_header)
                .add_modifier(Modifier::BOLD),
        ),
        Cell::from("Size").style(
            Style::default()
                .fg(theme.proc_header)
                .add_modifier(Modifier::BOLD),
        ),
        Cell::from("Seg").style(
            Style::default()
                .fg(theme.proc_header)
                .add_modifier(Modifier::BOLD),
        ),
    ]);

    let rows = detail.shared_libraries.iter().map(|lib| {
        // Show just the filename for brevity, full path on hover/expand later
        let name = lib.path.rsplit('/').next().unwrap_or(lib.path.as_str());

        Row::new(vec![
            Cell::from(name.to_string()).style(
                Style::default()
                    .fg(theme.fg_highlight)
                    .add_modifier(Modifier::BOLD),
            ),
            Cell::from(format_bytes(lib.size_bytes)).style(
                Style::default()
                    .fg(theme.mem_cached)
                    .add_modifier(Modifier::BOLD),
            ),
            Cell::from(lib.segments.to_string()).style(Style::default().fg(theme.fg_dim)),
        ])
    });

    let widths = [
        Constraint::Min(20),
        Constraint::Length(10),
        Constraint::Length(4),
    ];

    let table = Table::new(rows, widths)
        .header(header)
        .block(block)
        .row_highlight_style(theme.selection_style());

    if is_focused {
        let count = detail.shared_libraries.len();
        let inner_height = area.height.saturating_sub(3) as usize;
        scroll.adjust_scroll(count, inner_height);
        let mut table_state = TableState::default()
            .with_selected(Some(scroll.selected))
            .with_offset(scroll.offset);
        frame.render_stateful_widget(table, area, &mut table_state);
    } else {
        frame.render_widget(table, area);
    }
}

/// Render I/O, OOM, FD, threading stats with visual gauge bars.
fn render_stats(frame: &mut Frame, area: Rect, theme: &Theme, detail: &ProcessDetail) {
    let block = Block::default()
        .title(Span::styled(
            " Stats ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style());

    let inner = block.inner(area);
    frame.render_widget(block, area);

    let fd_ratio = if detail.fd_limit > 0 {
        format!("{} / {}", detail.open_fds, detail.fd_limit)
    } else {
        format!("{}", detail.open_fds)
    };

    let oom_color = if detail.oom_score > 500 {
        theme.alert_critical
    } else if detail.oom_score > 200 {
        theme.alert_warning
    } else {
        theme.alert_ok
    };

    let threads_str = detail.threads.to_string();
    let io_read_str = format_bytes(detail.io_read_bytes);
    let io_write_str = format_bytes(detail.io_write_bytes);
    let read_calls_str = detail.io_read_syscalls.to_string();
    let write_calls_str = detail.io_write_syscalls.to_string();
    let vol_cs_str = detail.voluntary_ctxt_switches.to_string();
    let invol_cs_str = detail.nonvoluntary_ctxt_switches.to_string();

    let mut lines = vec![
        make_kv_line("Threads", &threads_str, theme),
        make_kv_line("Open FDs", &fd_ratio, theme),
    ];

    // FD gauge bar (only when limit > 0)
    if let Some(fd_gauge) = make_fd_gauge_line(detail.open_fds, detail.fd_limit, theme, inner.width)
    {
        lines.push(fd_gauge);
    }

    // OOM Score text line
    lines.push(Line::from(vec![
        Span::styled(
            format!("{:>12}", "OOM Score"),
            Style::default()
                .fg(theme.logo_color)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(" │ ", Style::default().fg(theme.border)),
        Span::styled(
            format!("{} (adj: {})", detail.oom_score, detail.oom_score_adj),
            Style::default().fg(oom_color).add_modifier(Modifier::BOLD),
        ),
    ]));

    // OOM gauge bar
    lines.push(make_oom_gauge_line(detail.oom_score, theme, inner.width));

    lines.extend([
        make_kv_line("IO Read", &io_read_str, theme),
        make_kv_line("IO Write", &io_write_str, theme),
        make_kv_line("Read Calls", &read_calls_str, theme),
        make_kv_line("Write Calls", &write_calls_str, theme),
        make_kv_line("Vol CS", &vol_cs_str, theme),
        make_kv_line("Invol CS", &invol_cs_str, theme),
        make_kv_line("Cpuset", &detail.cpuset, theme),
    ]);

    let paragraph = Paragraph::new(lines);
    frame.render_widget(paragraph, inner);
}

/// Render cgroup membership table.
fn render_cgroups(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    detail: &ProcessDetail,
    is_focused: bool,
    scroll: &mut PanelScroll,
) {
    let border_style = if is_focused {
        theme.border_focused_style()
    } else {
        theme.border_style()
    };

    let block = Block::default()
        .title(Span::styled(
            " Cgroups ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(border_style);

    if detail.cgroups.is_empty() {
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let msg = Paragraph::new("No cgroup data").style(Style::default().fg(theme.fg_dim));
        frame.render_widget(msg, inner);
        return;
    }

    let header = Row::new(vec![
        Cell::from("ID").style(
            Style::default()
                .fg(theme.proc_header)
                .add_modifier(Modifier::BOLD),
        ),
        Cell::from("Controllers").style(
            Style::default()
                .fg(theme.proc_header)
                .add_modifier(Modifier::BOLD),
        ),
        Cell::from("Path").style(
            Style::default()
                .fg(theme.proc_header)
                .add_modifier(Modifier::BOLD),
        ),
    ]);

    let rows = detail.cgroups.iter().map(|cg| {
        let ctrl_display = if cg.controllers.is_empty() {
            "(v2 unified)".to_string()
        } else {
            cg.controllers.clone()
        };

        Row::new(vec![
            Cell::from(cg.hierarchy_id.to_string()).style(Style::default().fg(theme.fg_dim)),
            Cell::from(ctrl_display).style(Style::default().fg(theme.fg)),
            Cell::from(cg.path.as_str()).style(Style::default().fg(theme.fg_highlight)),
        ])
    });

    let widths = [
        Constraint::Length(4),
        Constraint::Length(16),
        Constraint::Min(20),
    ];

    let table = Table::new(rows, widths)
        .header(header)
        .block(block)
        .row_highlight_style(theme.selection_style());

    if is_focused {
        let count = detail.cgroups.len();
        let inner_height = area.height.saturating_sub(3) as usize;
        scroll.adjust_scroll(count, inner_height);
        let mut table_state = TableState::default()
            .with_selected(Some(scroll.selected))
            .with_offset(scroll.offset);
        frame.render_stateful_widget(table, area, &mut table_state);
    } else {
        frame.render_widget(table, area);
    }
}

/// Render namespace inode table.
fn render_namespaces(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    detail: &ProcessDetail,
    is_focused: bool,
    scroll: &mut PanelScroll,
) {
    let border_style = if is_focused {
        theme.border_focused_style()
    } else {
        theme.border_style()
    };

    let block = Block::default()
        .title(Span::styled(
            " Namespaces ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(border_style);

    if detail.namespaces.is_empty() {
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let msg = Paragraph::new("No namespace data").style(Style::default().fg(theme.fg_dim));
        frame.render_widget(msg, inner);
        return;
    }

    let header = Row::new(vec![
        Cell::from("Type").style(
            Style::default()
                .fg(theme.proc_header)
                .add_modifier(Modifier::BOLD),
        ),
        Cell::from("Inode").style(
            Style::default()
                .fg(theme.proc_header)
                .add_modifier(Modifier::BOLD),
        ),
        Cell::from("Value").style(
            Style::default()
                .fg(theme.proc_header)
                .add_modifier(Modifier::BOLD),
        ),
    ]);

    let rows = detail.namespaces.iter().map(|ns| {
        let inode_str = if ns.inode == 0 {
            "\u{2014}".to_string()
        } else {
            ns.inode.to_string()
        };

        Row::new(vec![
            Cell::from(ns.ns_type.as_str()).style(
                Style::default()
                    .fg(theme.fg_highlight)
                    .add_modifier(Modifier::BOLD),
            ),
            Cell::from(inode_str).style(Style::default().fg(theme.fg)),
            Cell::from(ns.value.as_str()).style(Style::default().fg(theme.fg_dim)),
        ])
    });

    let widths = [
        Constraint::Length(18),
        Constraint::Length(12),
        Constraint::Min(20),
    ];

    let table = Table::new(rows, widths)
        .header(header)
        .block(block)
        .row_highlight_style(theme.selection_style());

    if is_focused {
        let count = detail.namespaces.len();
        let inner_height = area.height.saturating_sub(3) as usize;
        scroll.adjust_scroll(count, inner_height);
        let mut table_state = TableState::default()
            .with_selected(Some(scroll.selected))
            .with_offset(scroll.offset);
        frame.render_stateful_widget(table, area, &mut table_state);
    } else {
        frame.render_widget(table, area);
    }
}

/// Render scrollable environment variable list with hidden values.
///
/// Variables are listed by key name. Values are hidden by default (shown as
/// `****`). The user navigates with Up/Down and presses Enter to reveal or
/// hide the value of the selected variable. A status hint is shown in the
/// title bar.
fn render_environ(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    detail: &ProcessDetail,
    state: &mut ProcessDetailState,
) {
    let is_focused = state.focused_panel == DetailPanel::Environment;
    let count = detail.environ.len();
    let hint = if count == 0 {
        String::new()
    } else {
        format!(" {}/{} ↑↓:nav Enter:reveal ", state.env_selected + 1, count)
    };

    let border_style = if is_focused {
        theme.border_focused_style()
    } else {
        theme.border_style()
    };

    let block = Block::default()
        .title(Span::styled(
            " Environment ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        ))
        .title_bottom(Line::from(Span::styled(
            hint,
            Style::default().fg(theme.fg_dim),
        )))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(border_style);

    let inner = block.inner(area);
    frame.render_widget(block, area);

    if count == 0 {
        let msg = Paragraph::new("No environment data").style(Style::default().fg(theme.fg_dim));
        frame.render_widget(msg, inner);
        return;
    }

    // Clamp selected index
    if state.env_selected >= count {
        state.env_selected = count.saturating_sub(1);
    }

    // Adjust scroll so the selected item is visible
    let visible = inner.height as usize;
    if state.env_selected < state.env_scroll {
        state.env_scroll = state.env_selected;
    } else if state.env_selected >= state.env_scroll + visible {
        state.env_scroll = state.env_selected + 1 - visible;
    }

    let lines: Vec<Line<'_>> = detail
        .environ
        .iter()
        .enumerate()
        .skip(state.env_scroll)
        .take(visible)
        .map(|(idx, var)| {
            let is_selected = idx == state.env_selected;
            let is_revealed = state.env_revealed.contains(&idx);

            if let Some((key, val)) = var.split_once('=') {
                let value_display = if is_revealed {
                    val.to_string()
                } else {
                    "****".to_string()
                };

                let key_style = if is_selected {
                    Style::default()
                        .fg(theme.fg_highlight)
                        .add_modifier(Modifier::BOLD | Modifier::REVERSED)
                } else {
                    Style::default().fg(theme.fg_highlight)
                };

                let val_style = if is_selected {
                    Style::default()
                        .fg(theme.fg)
                        .add_modifier(Modifier::REVERSED)
                } else if is_revealed {
                    Style::default().fg(theme.fg)
                } else {
                    Style::default().fg(theme.fg_dim)
                };

                Line::from(vec![
                    Span::styled(key, key_style),
                    Span::styled(
                        "=",
                        if is_selected {
                            Style::default()
                                .fg(theme.border)
                                .add_modifier(Modifier::REVERSED)
                        } else {
                            Style::default().fg(theme.border)
                        },
                    ),
                    Span::styled(value_display, val_style),
                ])
            } else {
                let style = if is_selected {
                    Style::default()
                        .fg(theme.fg_dim)
                        .add_modifier(Modifier::REVERSED)
                } else {
                    Style::default().fg(theme.fg_dim)
                };
                Line::from(Span::styled(var.as_str(), style))
            }
        })
        .collect();

    let paragraph = Paragraph::new(lines);
    frame.render_widget(paragraph, inner);
}

/// Helper: create a labeled key-value line.
fn make_kv_line<'a>(label: &'a str, value: &'a str, theme: &'a Theme) -> Line<'a> {
    Line::from(vec![
        Span::styled(
            format!("{label:>12}"),
            Style::default()
                .fg(theme.logo_color)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(" \u{2502} ", Style::default().fg(theme.border)),
        Span::styled(value, Style::default().fg(theme.fg)),
    ])
}

/// Cut `s` into lines at most `width` display cells wide, handing each to
/// `emit` with its byte offset, as a slice of `s` — nothing is copied.
/// Stops early once `emit` returns `false`.
///
/// Splits between characters, never inside one, and measures in terminal
/// cells (a CJK character takes two). A character wider than `width` still
/// gets a line of its own. An empty `s` or zero `width` is one empty line.
fn for_each_wrapped_line<'a>(
    s: &'a str,
    width: usize,
    mut emit: impl FnMut(usize, &'a str) -> bool,
) {
    use unicode_width::UnicodeWidthChar;

    if s.is_empty() || width == 0 {
        emit(0, "");
        return;
    }
    let mut start = 0;
    let mut used = 0;
    for (index, ch) in s.char_indices() {
        let ch_width = ch.width().unwrap_or(0);
        if used + ch_width > width && index > start {
            if !emit(start, &s[start..index]) {
                return;
            }
            start = index;
            used = 0;
        }
        used += ch_width;
    }
    emit(start, &s[start..]);
}

/// Most lines the command line may take in the identity section. A JVM's
/// classpath can run to tens of kilobytes; wrapped in full it would push
/// every other panel off the screen.
const MAX_CMDLINE_LINES: usize = 6;

/// The command line as shown: wrapped to `width` cells, at most
/// [`MAX_CMDLINE_LINES`] lines, the last one ending in `…` when cut short.
/// Only the part that is shown is looked at.
fn cmdline_display_lines(cmdline: &str, width: usize) -> Vec<Cow<'_, str>> {
    let mut lines: Vec<(usize, &str)> = Vec::with_capacity(MAX_CMDLINE_LINES + 1);
    for_each_wrapped_line(cmdline, width, |start, line| {
        lines.push((start, line));
        lines.len() <= MAX_CMDLINE_LINES
    });
    let cut = lines.len() > MAX_CMDLINE_LINES;
    lines.truncate(MAX_CMDLINE_LINES);
    let mut shown: Vec<Cow<'_, str>> = lines.iter().map(|&(_, line)| Cow::Borrowed(line)).collect();
    if cut && let (Some(&(start, _)), Some(last)) = (lines.last(), shown.last_mut()) {
        // The rest no longer fits, so this cuts it with an ellipsis.
        *last = Cow::Owned(truncate_with_ellipsis(&cmdline[start..], width));
    }
    shown
}

/// Count the wrapped lines of `s` at `width`, but stop counting at `max`.
fn wrapped_line_count_up_to(s: &str, width: usize, max: usize) -> usize {
    let mut count = 0;
    for_each_wrapped_line(s, width, |_, _| {
        count += 1;
        count < max
    });
    count
}

/// Build a gauge bar line for OOM score (0-1000).
///
/// Renders a horizontal bar like:
/// ```text
///          OOM │ [████████░░░░░░░░░░░░] 200/1000
/// ```
///
/// Color thresholds:
/// - 0-200: `theme.alert_ok`
/// - 201-500: `theme.alert_warning`
/// - 501-1000: `theme.alert_critical`
fn make_oom_gauge_line(oom_score: i32, theme: &Theme, width: u16) -> Line<'_> {
    let bar_width = (width as usize).saturating_sub(20); // space for label + value
    if bar_width < 4 {
        return Line::from("");
    }

    let ratio = (oom_score.max(0) as f64 / 1000.0).min(1.0);
    let filled = ((ratio * bar_width as f64) as usize).min(bar_width);
    let empty = bar_width - filled;

    let color = if oom_score > 500 {
        theme.alert_critical
    } else if oom_score > 200 {
        theme.alert_warning
    } else {
        theme.alert_ok
    };

    Line::from(vec![
        Span::styled(
            format!("{:>12}", "OOM"),
            Style::default()
                .fg(theme.logo_color)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(" \u{2502} ", Style::default().fg(theme.border)),
        Span::styled("[", Style::default().fg(theme.fg_dim)),
        Span::styled("\u{2588}".repeat(filled), Style::default().fg(color)),
        Span::styled("\u{2591}".repeat(empty), Style::default().fg(theme.fg_dim)),
        Span::styled("] ", Style::default().fg(theme.fg_dim)),
        Span::styled(
            format!("{}/1000", oom_score),
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ),
    ])
}

/// Build a gauge bar line for FD usage.
///
/// Renders a horizontal bar like:
/// ```text
///          FDs │ [██████████░░░░░░░░░░] 42/1024
/// ```
///
/// Returns `None` when `fd_limit` is zero (limit unknown).
///
/// Color thresholds (by percentage of limit used):
/// - < 50%: `theme.alert_ok`
/// - 50-80%: `theme.alert_warning`
/// - > 80%: `theme.alert_critical`
fn make_fd_gauge_line(open_fds: u32, fd_limit: u64, theme: &Theme, width: u16) -> Option<Line<'_>> {
    if fd_limit == 0 {
        return None;
    }

    let bar_width = (width as usize).saturating_sub(24);
    if bar_width < 4 {
        return None;
    }

    let ratio = (open_fds as f64 / fd_limit as f64).min(1.0);
    let filled = ((ratio * bar_width as f64) as usize).min(bar_width);
    let empty = bar_width - filled;
    let percent = ratio * 100.0;

    let color = if percent > 80.0 {
        theme.alert_critical
    } else if percent > 50.0 {
        theme.alert_warning
    } else {
        theme.alert_ok
    };

    Some(Line::from(vec![
        Span::styled(
            format!("{:>12}", "FDs"),
            Style::default()
                .fg(theme.logo_color)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(" \u{2502} ", Style::default().fg(theme.border)),
        Span::styled("[", Style::default().fg(theme.fg_dim)),
        Span::styled("\u{2588}".repeat(filled), Style::default().fg(color)),
        Span::styled("\u{2591}".repeat(empty), Style::default().fg(theme.fg_dim)),
        Span::styled("] ", Style::default().fg(theme.fg_dim)),
        Span::styled(
            format!("{}/{}", open_fds, fd_limit),
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ),
    ]))
}

#[cfg(test)]
mod tests {
    use raptop_core::models::{
        CgroupEntry, MemoryMapEntry, MemoryRegion, NamespaceEntry, SharedLibrary,
    };

    use super::*;

    // ─── Whole-string wrapping, to check for_each_wrapped_line ───

    /// Wrap a string into lines of at most `width` display cells.
    ///
    /// Returns at least one element (empty string for empty input).
    fn wrap_str(s: &str, width: usize) -> Vec<&str> {
        let mut lines = Vec::new();
        for_each_wrapped_line(s, width, |_, line| {
            lines.push(line);
            true
        });
        lines
    }

    /// Count how many wrapped lines a string requires at the given width.
    fn wrapped_line_count(s: &str, width: usize) -> usize {
        let mut count = 0;
        for_each_wrapped_line(s, width, |_, _| {
            count += 1;
            true
        });
        count
    }

    #[test]
    fn test_wrap_str_wraps_by_display_width() {
        let text = "日本語のコマンドライン引数がとても長い";
        for line in wrap_str(text, 10) {
            assert!(
                crate::widgets::table_layout::display_width(line) <= 10,
                "{line:?} is wider than 10 cells"
            );
        }
        assert_eq!(wrap_str(text, 10).concat(), text, "nothing is lost");
        assert_eq!(wrapped_line_count(text, 10), wrap_str(text, 10).len());
    }

    #[test]
    fn test_render_multibyte_paths_at_any_width_does_not_panic() {
        let theme = crate::theme::Theme::cyberpunk();
        let path = "/home/u/Überweisungen/日本語/ßäöü/日本語日本語日本語";
        let detail = ProcessDetail {
            pid: 42,
            exe: path.into(),
            cwd: path.into(),
            root: path.into(),
            ..Default::default()
        };
        for width in 10..=90 {
            let backend = ratatui::backend::TestBackend::new(width, 50);
            let mut terminal = ratatui::Terminal::new(backend).unwrap();
            terminal
                .draw(|frame| {
                    let mut state = ProcessDetailState::default();
                    render_process_detail(frame, frame.area(), &theme, &detail, &mut state);
                })
                .unwrap();
        }
    }

    #[test]
    fn test_huge_cmdline_takes_a_bounded_number_of_lines() {
        // A JVM with a 50 KB classpath.
        let cmdline = format!("java -cp {} Main", "/opt/lib/x.jar:".repeat(3_500));
        let lines = cmdline_display_lines(&cmdline, 40);
        assert_eq!(lines.len(), MAX_CMDLINE_LINES);
        let last = lines.last().expect("lines");
        assert!(last.ends_with('…'), "the cut is marked: {last:?}");
        for line in &lines {
            assert!(crate::widgets::table_layout::display_width(line) <= 40);
        }
    }

    #[test]
    fn test_short_cmdline_is_shown_whole() {
        let lines = cmdline_display_lines("/usr/bin/test --arg1 --arg2", 10);
        assert_eq!(lines.concat(), "/usr/bin/test --arg1 --arg2");
        assert!(lines.len() <= MAX_CMDLINE_LINES);
    }

    #[test]
    fn test_huge_cmdline_leaves_room_for_the_other_panels() {
        let theme = crate::theme::Theme::cyberpunk();
        let detail = ProcessDetail {
            pid: 42,
            cmdline: "x".repeat(200_000),
            ..Default::default()
        };
        let backend = ratatui::backend::TestBackend::new(100, 60);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let mut state = ProcessDetailState::default();
                render_process_detail(frame, frame.area(), &theme, &detail, &mut state);
            })
            .unwrap();
        let buf = terminal.backend().buffer();
        let text: String = (0..buf.area.height)
            .flat_map(|y| (0..buf.area.width).map(move |x| (x, y)))
            .map(|pos| buf[pos].symbol().to_string())
            .collect();
        assert!(
            text.contains("Login UID"),
            "the identity fields are not pushed out"
        );
        assert!(text.contains("Memory Maps"), "the body still gets its rows");
    }

    #[test]
    fn test_make_kv_line_formats_correctly() {
        let theme = crate::theme::Theme::cyberpunk();
        let line = make_kv_line("CPU", "50%", &theme);
        assert_eq!(line.spans.len(), 3);
    }

    #[test]
    fn test_process_detail_data_preparation_no_panic() {
        // Ensure building lines from a populated ProcessDetail doesn't panic.
        let detail = ProcessDetail {
            pid: 42,
            cmdline: "/usr/bin/test --arg1 --arg2".to_string(),
            exe: "/usr/bin/test".to_string(),
            cwd: "/home/user".to_string(),
            root: "/".to_string(),
            environ: vec![
                "PATH=/usr/bin:/bin".to_string(),
                "HOME=/home/user".to_string(),
            ],
            uid: "1000".to_string(),
            gid: "1000".to_string(),
            threads: 4,
            voluntary_ctxt_switches: 1234,
            nonvoluntary_ctxt_switches: 56,
            cgroups: vec![CgroupEntry {
                hierarchy_id: 0,
                controllers: String::new(),
                path: "/user.slice".to_string(),
            }],
            namespaces: vec![NamespaceEntry {
                ns_type: "pid".to_string(),
                inode: 12345,
                value: "pid:[12345]".to_string(),
            }],
            memory_maps: vec![MemoryMapEntry {
                key: "Rss".to_string(),
                value_bytes: 1024 * 1024 * 50,
                description: "Resident Set Size".to_string(),
            }],
            open_fds: 42,
            fd_limit: 1024,
            oom_score: 200,
            oom_score_adj: 0,
            io_read_bytes: 1_000_000,
            io_write_bytes: 500_000,
            io_read_syscalls: 300,
            io_write_syscalls: 150,
            loginuid: "1000".to_string(),
            cpuset: "/".to_string(),
            memory_regions: vec![
                MemoryRegion {
                    region_type: "Shared Libraries".to_string(),
                    size_bytes: 8 * 1024 * 1024,
                    count: 12,
                },
                MemoryRegion {
                    region_type: "Heap".to_string(),
                    size_bytes: 4 * 1024 * 1024,
                    count: 1,
                },
            ],
            shared_libraries: vec![SharedLibrary {
                path: "/usr/lib/libc.so.6".to_string(),
                size_bytes: 2 * 1024 * 1024,
                segments: 4,
            }],
        };

        // Test the fd_ratio logic
        let fd_ratio = if detail.fd_limit > 0 {
            format!("{} / {}", detail.open_fds, detail.fd_limit)
        } else {
            format!("{}", detail.open_fds)
        };
        assert_eq!(fd_ratio, "42 / 1024");
    }

    #[test]
    fn test_oom_gauge_low_score_uses_ok_color() {
        let theme = crate::theme::Theme::cyberpunk();
        let line = make_oom_gauge_line(50, &theme, 60);

        // Should have 7 spans: label, separator, [, filled, empty, ], value
        assert_eq!(line.spans.len(), 7);

        // The filled portion (index 3) should use alert_ok for low scores
        let filled_style = line.spans[3].style;
        assert_eq!(filled_style.fg, Some(theme.alert_ok));

        // The value text (index 6) should also use alert_ok
        let value_style = line.spans[6].style;
        assert_eq!(value_style.fg, Some(theme.alert_ok));

        // Value text should contain the score
        assert!(line.spans[6].content.contains("50/1000"));
    }

    #[test]
    fn test_oom_gauge_high_score_uses_critical_color() {
        let theme = crate::theme::Theme::cyberpunk();
        let line = make_oom_gauge_line(800, &theme, 60);

        assert_eq!(line.spans.len(), 7);

        // The filled portion (index 3) should use alert_critical for high scores
        let filled_style = line.spans[3].style;
        assert_eq!(filled_style.fg, Some(theme.alert_critical));

        // The value text (index 6) should also use alert_critical
        let value_style = line.spans[6].style;
        assert_eq!(value_style.fg, Some(theme.alert_critical));

        assert!(line.spans[6].content.contains("800/1000"));
    }

    #[test]
    fn test_fd_gauge_zero_limit_returns_none() {
        let theme = crate::theme::Theme::cyberpunk();
        let result = make_fd_gauge_line(42, 0, &theme, 60);
        assert!(
            result.is_none(),
            "FD gauge should return None when fd_limit is 0"
        );
    }

    #[test]
    fn test_fd_gauge_high_usage_uses_critical_color() {
        let theme = crate::theme::Theme::cyberpunk();
        // 900/1000 = 90% usage, well above the 80% critical threshold
        let result = make_fd_gauge_line(900, 1000, &theme, 60);
        assert!(result.is_some(), "FD gauge should render when limit > 0");

        let line = result.unwrap();
        assert_eq!(line.spans.len(), 7);

        // The filled portion (index 3) should use alert_critical for >80% usage
        let filled_style = line.spans[3].style;
        assert_eq!(filled_style.fg, Some(theme.alert_critical));

        // The value text (index 6) should also use alert_critical
        let value_style = line.spans[6].style;
        assert_eq!(value_style.fg, Some(theme.alert_critical));

        assert!(line.spans[6].content.contains("900/1000"));
    }

    #[test]
    fn test_wrap_str_short_string_single_chunk() {
        let result = wrap_str("hello", 10);
        assert_eq!(result, vec!["hello"]);
    }

    #[test]
    fn test_wrap_str_exact_width() {
        let result = wrap_str("abcde", 5);
        assert_eq!(result, vec!["abcde"]);
    }

    #[test]
    fn test_wrap_str_wraps_long_string() {
        let result = wrap_str("abcdefghij", 4);
        assert_eq!(result, vec!["abcd", "efgh", "ij"]);
    }

    #[test]
    fn test_wrap_str_empty_string() {
        let result = wrap_str("", 10);
        assert_eq!(result, vec![""]);
    }

    #[test]
    fn test_wrapped_line_count_matches_wrap_str() {
        let s = "/usr/bin/very-long-command --with --many --arguments --that --exceed --width";
        let width = 20;
        assert_eq!(wrapped_line_count(s, width), wrap_str(s, width).len());
    }

    #[test]
    fn test_wrapped_line_count_empty() {
        assert_eq!(wrapped_line_count("", 10), 1);
    }

    #[test]
    fn test_wrapped_line_count_zero_width() {
        assert_eq!(wrapped_line_count("hello", 0), 1);
    }
}
