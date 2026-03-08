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
//! - **Esc** returns to the process table
//! - The panel is read-only; future versions may add scrolling for long lists
//!
//! ## 🧩 Where it's used
//!
//! Rendered by the main TUI app when `AppState::mode == ViewMode::ProcessDetail`.
//! The outer frame draws a double-bordered box with the PID in the title bar.

use std::collections::HashSet;

use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Cell, Paragraph, Row, Table},
    Frame,
};

use raptop_core::models::ProcessDetail;

use crate::theme::{format_bytes, Theme};

/// Interactive state for the process detail environment variable section.
///
/// Tracks the selected variable index, scroll offset, and which variables
/// have had their values revealed via Enter.
#[derive(Debug, Default)]
pub struct ProcessDetailState {
    /// Currently selected environment variable index.
    pub(crate) env_selected: usize,
    /// Scroll offset for the environment variable list.
    pub(crate) env_scroll: usize,
    /// Set of env var indices whose values have been revealed.
    pub(crate) env_revealed: HashSet<usize>,
}

impl ProcessDetailState {
    /// Move selection up in the env var list.
    pub(crate) fn env_up(&mut self) {
        self.env_selected = self.env_selected.saturating_sub(1);
    }

    /// Move selection down in the env var list, clamped to `max_idx`.
    pub(crate) fn env_down(&mut self, count: usize) {
        if count > 0 {
            self.env_selected = (self.env_selected + 1).min(count - 1);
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

    /// Reset state (e.g. when entering a new process detail).
    pub(crate) fn reset(&mut self) {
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
    let cmdline_lines = wrapped_line_count(&detail.cmdline, value_width);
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
    render_memory_maps(frame, left_rows[left_idx], theme, detail);
    left_idx += 1;
    if regions_height > 0 {
        render_memory_regions(frame, left_rows[left_idx], theme, detail);
        left_idx += 1;
    }
    if libs_height > 0 {
        render_shared_libraries(frame, left_rows[left_idx], theme, detail);
        left_idx += 1;
    }
    render_cgroups(frame, left_rows[left_idx], theme, detail);

    // Right body: stats (fixed) + namespaces (flexible)
    let right_rows = Layout::vertical([
        Constraint::Length(16), // Stats (14 lines + 2 borders)
        Constraint::Min(6),     // Namespaces (flexible)
    ])
    .split(body_cols[1]);

    render_stats(frame, right_rows[0], theme, detail);
    render_namespaces(frame, right_rows[1], theme, detail);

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

    let truncate = |s: &str| -> String {
        if s.len() > value_width {
            format!("{}...", &s[..value_width.saturating_sub(3)])
        } else {
            s.to_string()
        }
    };

    // Cmdline wraps across multiple lines instead of truncating
    let cmdline = &detail.cmdline;
    let cmdline_chunks = wrap_str(cmdline, value_width);
    let mut lines: Vec<Line<'_>> = Vec::new();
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
fn render_memory_maps(frame: &mut Frame, area: Rect, theme: &Theme, detail: &ProcessDetail) {
    let block = Block::default()
        .title(Span::styled(
            " Memory Maps (smaps) ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style());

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

    frame.render_widget(table, area);
}

/// Render aggregated virtual memory regions from `/proc/PID/maps`.
fn render_memory_regions(frame: &mut Frame, area: Rect, theme: &Theme, detail: &ProcessDetail) {
    let block = Block::default()
        .title(Span::styled(
            " Memory Regions (maps) ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style());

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

    frame.render_widget(table, area);
}

/// Render the list of shared libraries loaded by the process.
fn render_shared_libraries(frame: &mut Frame, area: Rect, theme: &Theme, detail: &ProcessDetail) {
    let block = Block::default()
        .title(Span::styled(
            " Shared Libraries ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style());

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
        let name = lib
            .path
            .rsplit('/')
            .next()
            .unwrap_or(lib.path.as_str());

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

    frame.render_widget(table, area);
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
fn render_cgroups(frame: &mut Frame, area: Rect, theme: &Theme, detail: &ProcessDetail) {
    let block = Block::default()
        .title(Span::styled(
            " Cgroups ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style());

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

    let table = Table::new(rows, widths).header(header).block(block);

    frame.render_widget(table, area);
}

/// Render namespace inode table.
fn render_namespaces(frame: &mut Frame, area: Rect, theme: &Theme, detail: &ProcessDetail) {
    let block = Block::default()
        .title(Span::styled(
            " Namespaces ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style());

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

    let table = Table::new(rows, widths).header(header).block(block);

    frame.render_widget(table, area);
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
    let count = detail.environ.len();
    let hint = if count == 0 {
        String::new()
    } else {
        format!(" {}/{} ↑↓:nav Enter:reveal ", state.env_selected + 1, count)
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
        .border_style(theme.border_style());

    let inner = block.inner(area);
    frame.render_widget(block, area);

    if count == 0 {
        let msg = Paragraph::new("No environment data")
            .style(Style::default().fg(theme.fg_dim));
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

/// Wrap a string into lines of at most `width` characters.
///
/// Splits on character boundaries so multi-byte UTF-8 is never broken.
/// Returns at least one element (empty string for empty input).
fn wrap_str(s: &str, width: usize) -> Vec<String> {
    if s.is_empty() || width == 0 {
        return vec![String::new()];
    }
    let mut result = Vec::new();
    let mut chars = s.chars();
    loop {
        let chunk: String = chars.by_ref().take(width).collect();
        if chunk.is_empty() {
            break;
        }
        result.push(chunk);
    }
    if result.is_empty() {
        result.push(String::new());
    }
    result
}

/// Count how many wrapped lines a string requires at the given width.
fn wrapped_line_count(s: &str, width: usize) -> usize {
    if s.is_empty() || width == 0 {
        return 1;
    }
    let char_count = s.chars().count();
    char_count.div_ceil(width)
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
    use raptop_core::models::{CgroupEntry, MemoryMapEntry, MemoryRegion, NamespaceEntry, SharedLibrary};

    use super::*;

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
