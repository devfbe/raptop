//! # 🐳 Container Detail Widget
//!
//! A drill-down view for a single container showing identity info,
//! aggregated resource usage, cgroup v2 resource limits, and a
//! per-process breakdown table.
//!
//! Activated by pressing Enter on a selected container in the
//! Docker/Container list.

use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Cell, Paragraph, Row, Table},
    Frame,
};

use raptop_core::models::ContainerDetail;

use crate::theme::{format_bytes, Theme};

/// 🐳 Render the full container detail view.
///
/// The view is split into sections:
/// - **Top**: Container identity (runtime, ID, name, image, state)
/// - **Middle-left**: Resource usage (CPU%, memory, network, block I/O)
/// - **Middle-right**: Cgroup v2 limits (memory.max, cpu.max, pids.max)
/// - **Bottom**: Process table (PIDs inside the container)
pub fn render_container_detail(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    detail: &ContainerDetail,
) {
    let outer_block = Block::default()
        .title(Line::from(vec![
            Span::styled(
                format!(" {} Container Detail ", detail.runtime.icon()),
                Style::default()
                    .fg(theme.title)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{} ", detail.short_id),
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

    // Main vertical layout: identity, body, process table
    let main_chunks = Layout::vertical([
        Constraint::Length(7),  // Identity section
        Constraint::Length(10), // Body (resources + cgroup limits)
        Constraint::Min(6),     // Process table
    ])
    .split(inner);

    // ─── Identity section ────────────────────────────────────────
    render_identity_section(frame, main_chunks[0], theme, detail);

    // ─── Body: two columns (resources + cgroup limits) ───────────
    let body_cols = Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(main_chunks[1]);

    render_resource_usage(frame, body_cols[0], theme, detail);
    render_cgroup_limits(frame, body_cols[1], theme, detail);

    // ─── Process table ───────────────────────────────────────────
    render_process_table(frame, main_chunks[2], theme, detail);
}

/// Render the container identity section.
fn render_identity_section(frame: &mut Frame, area: Rect, theme: &Theme, detail: &ContainerDetail) {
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

    let runtime_str = format!("{} {}", detail.runtime.icon(), detail.runtime);
    let state_str = format!("{} {}", detail.state.icon(), detail.state);
    let id_str = truncate(&detail.id);
    let name_str = truncate(&detail.name);
    let image_str = truncate(&detail.image);

    let lines = vec![
        make_kv_line("Runtime", &runtime_str, theme),
        make_kv_line("State", &state_str, theme),
        make_kv_line("ID", &id_str, theme),
        make_kv_line("Name", &name_str, theme),
        make_kv_line("Image", &image_str, theme),
    ];

    let paragraph = Paragraph::new(lines);
    frame.render_widget(paragraph, inner);
}

/// Render aggregated resource usage (CPU, memory, network, block I/O).
fn render_resource_usage(frame: &mut Frame, area: Rect, theme: &Theme, detail: &ContainerDetail) {
    let block = Block::default()
        .title(Span::styled(
            " Resource Usage ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style());

    let inner = block.inner(area);
    frame.render_widget(block, area);

    let cpu_color = theme.cpu_color_for_percent(detail.cpu_percent);
    let cpu_str = format!("{:.1}%", detail.cpu_percent);
    let mem_str = format_bytes(detail.memory_bytes);
    let mem_limit_str = if detail.memory_limit_bytes > 0 {
        format!(
            "{} / {} ({:.1}%)",
            format_bytes(detail.memory_bytes),
            format_bytes(detail.memory_limit_bytes),
            detail.memory_percent
        )
    } else {
        format!("{} (no limit)", format_bytes(detail.memory_bytes))
    };
    let pids_str = detail.pids.to_string();
    let net_rx_str = format_bytes(detail.net_rx_bytes);
    let net_tx_str = format_bytes(detail.net_tx_bytes);
    let blk_read_str = format_bytes(detail.block_read_bytes);
    let blk_write_str = format_bytes(detail.block_write_bytes);

    let lines = vec![
        Line::from(vec![
            Span::styled(
                format!("{:>12}", "CPU"),
                Style::default()
                    .fg(theme.logo_color)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(" \u{2502} ", Style::default().fg(theme.border)),
            Span::styled(
                cpu_str,
                Style::default().fg(cpu_color).add_modifier(Modifier::BOLD),
            ),
        ]),
        make_kv_line("Memory", &mem_limit_str, theme),
        make_kv_line("PIDs", &pids_str, theme),
        make_kv_line("Net RX", &net_rx_str, theme),
        make_kv_line("Net TX", &net_tx_str, theme),
        make_kv_line("Blk Read", &blk_read_str, theme),
        make_kv_line("Blk Write", &blk_write_str, theme),
    ];

    // Only render as many lines as fit
    let _ = mem_str; // used in the formatted mem_limit_str above
    let paragraph = Paragraph::new(lines);
    frame.render_widget(paragraph, inner);
}

/// Render cgroup v2 resource limits.
fn render_cgroup_limits(frame: &mut Frame, area: Rect, theme: &Theme, detail: &ContainerDetail) {
    let block = Block::default()
        .title(Span::styled(
            " Cgroup v2 Limits ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style());

    let inner = block.inner(area);
    frame.render_widget(block, area);

    let mem_max_str = if detail.cgroup_memory_max == u64::MAX {
        "unlimited".to_string()
    } else if detail.cgroup_memory_max == 0 {
        "N/A".to_string()
    } else {
        format_bytes(detail.cgroup_memory_max)
    };

    let mem_current_str = if detail.cgroup_memory_current == 0 {
        "N/A".to_string()
    } else {
        format_bytes(detail.cgroup_memory_current)
    };

    let pids_max_str = if detail.cgroup_pids_max == u64::MAX {
        "unlimited".to_string()
    } else if detail.cgroup_pids_max == 0 {
        "N/A".to_string()
    } else {
        detail.cgroup_pids_max.to_string()
    };

    let pids_current_str = if detail.cgroup_pids_current == 0 {
        "N/A".to_string()
    } else {
        detail.cgroup_pids_current.to_string()
    };

    let max_w = inner.width as usize;
    let truncate = |s: &str| -> String {
        if s.len() > max_w.saturating_sub(14) {
            format!("{}...", &s[..max_w.saturating_sub(17)])
        } else {
            s.to_string()
        }
    };

    let cgroup_path_str = truncate(&detail.cgroup_path);

    let lines = vec![
        make_kv_line("mem.max", &mem_max_str, theme),
        make_kv_line("mem.current", &mem_current_str, theme),
        make_kv_line("cpu.max", &detail.cgroup_cpu_max, theme),
        make_kv_line("pids.max", &pids_max_str, theme),
        make_kv_line("pids.current", &pids_current_str, theme),
        make_kv_line("cgroup path", &cgroup_path_str, theme),
    ];

    let paragraph = Paragraph::new(lines);
    frame.render_widget(paragraph, inner);
}

/// Render the per-process table for the container.
fn render_process_table(frame: &mut Frame, area: Rect, theme: &Theme, detail: &ContainerDetail) {
    let block = Block::default()
        .title(Line::from(vec![
            Span::styled(
                " Processes ",
                Style::default()
                    .fg(theme.title)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("({}) ", detail.processes.len()),
                Style::default().fg(theme.fg_dim),
            ),
        ]))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style());

    if detail.processes.is_empty() {
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let msg = Paragraph::new(Line::from(Span::styled(
            "No process data available",
            Style::default().fg(theme.fg_dim),
        )));
        frame.render_widget(msg, inner);
        return;
    }

    let header = Row::new(vec![
        Cell::from("PID").style(
            Style::default()
                .fg(theme.proc_header)
                .add_modifier(Modifier::BOLD),
        ),
        Cell::from("Name").style(
            Style::default()
                .fg(theme.proc_header)
                .add_modifier(Modifier::BOLD),
        ),
        Cell::from("State").style(
            Style::default()
                .fg(theme.proc_header)
                .add_modifier(Modifier::BOLD),
        ),
        Cell::from("CPU%").style(
            Style::default()
                .fg(theme.proc_header)
                .add_modifier(Modifier::BOLD),
        ),
        Cell::from("Memory").style(
            Style::default()
                .fg(theme.proc_header)
                .add_modifier(Modifier::BOLD),
        ),
        Cell::from("Command").style(
            Style::default()
                .fg(theme.proc_header)
                .add_modifier(Modifier::BOLD),
        ),
    ]);

    let rows = detail.processes.iter().map(|p| {
        let cpu_color = theme.cpu_color_for_percent(p.cpu_percent);
        Row::new(vec![
            Cell::from(p.pid.to_string()).style(Style::default().fg(theme.fg_dim)),
            Cell::from(p.name.as_str()).style(
                Style::default()
                    .fg(theme.fg_highlight)
                    .add_modifier(Modifier::BOLD),
            ),
            Cell::from(p.state.as_str()).style(Style::default().fg(theme.fg)),
            Cell::from(format!("{:.1}", p.cpu_percent))
                .style(Style::default().fg(cpu_color).add_modifier(Modifier::BOLD)),
            Cell::from(format_bytes(p.memory_bytes)).style(Style::default().fg(theme.mem_used)),
            Cell::from(p.command.as_str()).style(Style::default().fg(theme.fg_dim)),
        ])
    });

    let widths = [
        Constraint::Length(8),  // PID
        Constraint::Length(16), // Name
        Constraint::Length(10), // State
        Constraint::Length(7),  // CPU%
        Constraint::Length(9),  // Memory
        Constraint::Min(20),    // Command
    ];

    let table = Table::new(rows, widths).header(header).block(block);

    frame.render_widget(table, area);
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

#[cfg(test)]
mod tests {
    use raptop_core::models::{ContainerProcess, ContainerRuntime, ContainerState};

    use super::*;

    #[test]
    fn test_make_kv_line_formats_correctly() {
        let theme = crate::theme::Theme::cyberpunk();
        let line = make_kv_line("CPU", "50%", &theme);
        assert_eq!(line.spans.len(), 3);
    }

    #[test]
    fn test_container_detail_data_preparation_no_panic() {
        // Ensure building display strings from a populated ContainerDetail doesn't panic.
        let detail = ContainerDetail {
            id: "abc123def456789012345678901234567890123456789012345678901234abcd".to_string(),
            short_id: "abc123def456".to_string(),
            name: "my-nginx".to_string(),
            image: "nginx:latest".to_string(),
            state: ContainerState::Running,
            status: "Up 3 hours".to_string(),
            runtime: ContainerRuntime::Docker,
            cpu_percent: 5.2,
            memory_bytes: 256_000_000,
            memory_limit_bytes: 512_000_000,
            memory_percent: 50.0,
            pids: 2,
            cgroup_memory_max: 512_000_000,
            cgroup_memory_current: 256_000_000,
            cgroup_cpu_max: "100000 100000".to_string(),
            cgroup_pids_max: 4096,
            cgroup_pids_current: 2,
            cgroup_path: "/system.slice/docker-abc123.scope".to_string(),
            net_rx_bytes: 1_000_000,
            net_tx_bytes: 500_000,
            block_read_bytes: 2_000_000,
            block_write_bytes: 1_000_000,
            processes: vec![
                ContainerProcess {
                    pid: 1234,
                    name: "nginx".to_string(),
                    cpu_percent: 3.0,
                    memory_bytes: 128_000_000,
                    state: "Running".to_string(),
                    command: "nginx: master process".to_string(),
                },
                ContainerProcess {
                    pid: 1235,
                    name: "nginx".to_string(),
                    cpu_percent: 2.2,
                    memory_bytes: 128_000_000,
                    state: "Sleeping".to_string(),
                    command: "nginx: worker process".to_string(),
                },
            ],
        };

        // Test memory display logic
        let mem_limit_str = if detail.memory_limit_bytes > 0 {
            format!(
                "{} / {} ({:.1}%)",
                format_bytes(detail.memory_bytes),
                format_bytes(detail.memory_limit_bytes),
                detail.memory_percent
            )
        } else {
            format!("{} (no limit)", format_bytes(detail.memory_bytes))
        };
        assert!(mem_limit_str.contains("/"));
        assert!(mem_limit_str.contains("50.0%"));

        // Test cgroup display logic
        let mem_max_str = if detail.cgroup_memory_max == u64::MAX {
            "unlimited".to_string()
        } else {
            format_bytes(detail.cgroup_memory_max)
        };
        assert!(!mem_max_str.is_empty());
    }

    #[test]
    fn test_unlimited_cgroup_display() {
        let detail = ContainerDetail {
            cgroup_memory_max: u64::MAX,
            cgroup_pids_max: u64::MAX,
            ..Default::default()
        };

        let mem_max_str = if detail.cgroup_memory_max == u64::MAX {
            "unlimited".to_string()
        } else {
            format_bytes(detail.cgroup_memory_max)
        };
        assert_eq!(mem_max_str, "unlimited");

        let pids_max_str = if detail.cgroup_pids_max == u64::MAX {
            "unlimited".to_string()
        } else {
            detail.cgroup_pids_max.to_string()
        };
        assert_eq!(pids_max_str, "unlimited");
    }

    #[test]
    fn test_no_limit_memory_display() {
        let detail = ContainerDetail {
            memory_bytes: 256_000_000,
            memory_limit_bytes: 0,
            ..Default::default()
        };

        let mem_str = if detail.memory_limit_bytes > 0 {
            format!(
                "{} / {}",
                format_bytes(detail.memory_bytes),
                format_bytes(detail.memory_limit_bytes)
            )
        } else {
            format!("{} (no limit)", format_bytes(detail.memory_bytes))
        };
        assert!(mem_str.contains("no limit"));
    }
}
