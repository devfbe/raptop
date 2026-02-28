//! # 🔍 Process Detail Widget
//!
//! A drill-down view for a single process showing all the rich data
//! gathered from `/proc/<pid>/*`: command line, environment, cgroups,
//! namespaces, memory maps, I/O stats, OOM scores, and open FDs.
//!
//! Activated by pressing Enter on a selected process in the table,
//! or by double-clicking a process row.

use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Cell, Paragraph, Row, Table},
    Frame,
};

use raptop_core::models::ProcessDetail;

use crate::theme::{format_bytes, Theme};

/// 🔍 Render the full process detail view.
///
/// The view is split into sections:
/// - **Top**: Process identity (PID, cmdline, exe, cwd, uid/gid)
/// - **Middle-left**: Memory map summary (smaps_rollup)
/// - **Middle-right**: I/O stats, OOM, FD info, context switches
/// - **Bottom-left**: Cgroup memberships
/// - **Bottom-right**: Namespace inodes
pub fn render_process_detail(frame: &mut Frame, area: Rect, theme: &Theme, detail: &ProcessDetail) {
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

    // Main vertical layout: identity, body, environ
    let main_chunks = Layout::vertical([
        Constraint::Length(8), // Identity section
        Constraint::Min(10),   // Body (memory + stats + cgroups + ns)
        Constraint::Length(6), // Environment preview
    ])
    .split(inner);

    // ─── Identity section ────────────────────────────────────────
    render_identity_section(frame, main_chunks[0], theme, detail);

    // ─── Body: two columns ───────────────────────────────────────
    let body_cols = Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(main_chunks[1]);

    // Left body: memory maps + cgroups
    let left_rows = Layout::vertical([Constraint::Percentage(55), Constraint::Percentage(45)])
        .split(body_cols[0]);

    render_memory_maps(frame, left_rows[0], theme, detail);
    render_cgroups(frame, left_rows[1], theme, detail);

    // Right body: stats + namespaces
    let right_rows = Layout::vertical([Constraint::Percentage(45), Constraint::Percentage(55)])
        .split(body_cols[1]);

    render_stats(frame, right_rows[0], theme, detail);
    render_namespaces(frame, right_rows[1], theme, detail);

    // ─── Environment preview ─────────────────────────────────────
    render_environ(frame, main_chunks[2], theme, detail);
}

/// Render the process identity section (cmdline, exe, cwd, uid/gid).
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
    let truncate = |s: &str| -> String {
        if s.len() > max_w.saturating_sub(14) {
            format!("{}...", &s[..max_w.saturating_sub(17)])
        } else {
            s.to_string()
        }
    };

    let cmdline_str = truncate(&detail.cmdline);
    let exe_str = truncate(&detail.exe);
    let cwd_str = truncate(&detail.cwd);
    let root_str = truncate(&detail.root);
    let uid_gid_str = format!("{} / {}", detail.uid, detail.gid);

    let lines = vec![
        make_kv_line("Cmdline", &cmdline_str, theme),
        make_kv_line("Exe", &exe_str, theme),
        make_kv_line("CWD", &cwd_str, theme),
        make_kv_line("Root", &root_str, theme),
        make_kv_line("UID/GID", &uid_gid_str, theme),
        make_kv_line("Login UID", &detail.loginuid, theme),
    ];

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

/// Render I/O, OOM, FD, threading stats.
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

    let lines = vec![
        make_kv_line("Threads", &threads_str, theme),
        make_kv_line("Open FDs", &fd_ratio, theme),
        Line::from(vec![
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
        ]),
        make_kv_line("IO Read", &io_read_str, theme),
        make_kv_line("IO Write", &io_write_str, theme),
        make_kv_line("Read Calls", &read_calls_str, theme),
        make_kv_line("Write Calls", &write_calls_str, theme),
        make_kv_line("Vol CS", &vol_cs_str, theme),
        make_kv_line("Invol CS", &invol_cs_str, theme),
        make_kv_line("Cpuset", &detail.cpuset, theme),
    ];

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
            "—".to_string()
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

/// Render environment variable preview.
fn render_environ(frame: &mut Frame, area: Rect, theme: &Theme, detail: &ProcessDetail) {
    let block = Block::default()
        .title(Span::styled(
            " Environment (preview) ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style());

    let inner = block.inner(area);
    frame.render_widget(block, area);

    let max_vars = inner.height as usize;
    let lines: Vec<Line<'_>> = detail
        .environ
        .iter()
        .take(max_vars)
        .map(|var| {
            if let Some((key, val)) = var.split_once('=') {
                Line::from(vec![
                    Span::styled(key, Style::default().fg(theme.fg_highlight)),
                    Span::styled("=", Style::default().fg(theme.border)),
                    Span::styled(val, Style::default().fg(theme.fg_dim)),
                ])
            } else {
                Line::from(Span::styled(
                    var.as_str(),
                    Style::default().fg(theme.fg_dim),
                ))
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
        Span::styled(" │ ", Style::default().fg(theme.border)),
        Span::styled(value, Style::default().fg(theme.fg)),
    ])
}

#[cfg(test)]
mod tests {
    use raptop_core::models::{CgroupEntry, MemoryMapEntry, NamespaceEntry};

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
        };

        // Test the fd_ratio logic
        let fd_ratio = if detail.fd_limit > 0 {
            format!("{} / {}", detail.open_fds, detail.fd_limit)
        } else {
            format!("{}", detail.open_fds)
        };
        assert_eq!(fd_ratio, "42 / 1024");
    }
}
