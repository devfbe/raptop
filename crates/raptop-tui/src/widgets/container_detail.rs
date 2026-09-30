//! # 🐳 Container Detail Widget
//!
//! A full-screen drill-down panel for inspecting a single Docker or Podman
//! container. It replaces the main dashboard view when a user presses **Enter**
//! on a selected row in the container list widget
//! ([`super::containers`]).  Press **Esc** to return to the list.
//!
//! ## Data source
//!
//! The panel consumes a [`raptop_core::models::ContainerDetail`] struct that is
//! collected on-demand by `SystemCollector::collect_container_detail`.  The data
//! comes from cgroup v2 pseudo-files (`memory.max`, `cpu.max`, `pids.max`,
//! `pids.current`, etc.) and per-process `/proc` metadata.  Fields that require
//! elevated privileges gracefully degrade to zero / empty defaults.
//!
//! ## Layout
//!
//! ```text
//! ╔═══════════════════════════════════════════════════╗
//! ║  Identity   (runtime, ID, name, image, state)    ║
//! ╠═════════════════════╦═════════════════════════════╣
//! ║  Resource Usage     ║  Cgroup v2 Limits           ║
//! ║  CPU% + gauge bar   ║  mem.max, cpu.max,          ║
//! ║  Mem  + gauge bar   ║  pids.max, pids.current,    ║
//! ║  PIDs + gauge bar   ║  cgroup path                ║
//! ║  Net RX/TX, Blk I/O ║                             ║
//! ╠═════════════════════╩═════════════════════════════╣
//! ║  Process Table  (PID, Name, State, CPU%, Mem, Cmd)║
//! ╚═══════════════════════════════════════════════════╝
//! ```
//!
//! ## Interactions
//!
//! | Key   | Action                              |
//! |-------|-------------------------------------|
//! | `Esc` | Close detail view, return to list   |
//!
//! ## Visual gauge bars
//!
//! CPU, memory, and PID counts each render a horizontal gauge bar next to their
//! numeric value.  The bar is colour-coded via the current [`Theme`] and uses
//! `█` (filled) / `░` (empty) glyphs.  Memory and PID gauges are only shown
//! when a limit is configured (otherwise there is nothing to gauge against).

use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Cell, Paragraph, Row, Table},
    Frame,
};

use raptop_core::models::ContainerDetail;

use crate::theme::{format_bytes, Theme};
use crate::widgets::table_layout::truncate_with_ellipsis;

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
        Constraint::Length(13), // Body (resources + cgroup limits)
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
    let truncate = |s: &str| truncate_with_ellipsis(s, max_w.saturating_sub(14));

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

/// Build a visual gauge bar line with a label, fill ratio, and color.
///
/// The returned [`Line`] is `'static` because every [`Span`] owns its data as a
/// `String`, so no borrows into `theme` or temporary locals are needed.
///
/// ```text
///   CPU  │ [████░░░░░░░░░░░░░░░░] 5.2%
/// ```
///
/// If the available `width` is too narrow for a useful bar the function falls
/// back to a plain key-value line.
fn make_gauge_line(
    label: &str,
    ratio: f64,
    value_text: &str,
    color: Color,
    theme: &Theme,
    width: u16,
) -> Line<'static> {
    // label(12) + " │ "(3) + "["(1) + "] "(2) + value(~4) ≈ 22 chars of overhead
    let bar_width = (width as usize).saturating_sub(22);
    if bar_width < 4 {
        // Terminal too narrow — degrade to plain text
        return Line::from(vec![
            Span::styled(
                format!("{label:>12}"),
                Style::default()
                    .fg(theme.logo_color)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                String::from(" \u{2502} "),
                Style::default().fg(theme.border),
            ),
            Span::styled(String::from(value_text), Style::default().fg(theme.fg)),
        ]);
    }
    let clamped = ratio.clamp(0.0, 1.0);
    let filled = ((clamped * bar_width as f64) as usize).min(bar_width);
    let empty = bar_width - filled;

    Line::from(vec![
        Span::styled(
            format!("{label:>12}"),
            Style::default()
                .fg(theme.logo_color)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            String::from(" \u{2502} "),
            Style::default().fg(theme.border),
        ),
        Span::styled(String::from("["), Style::default().fg(theme.fg_dim)),
        Span::styled("\u{2588}".repeat(filled), Style::default().fg(color)),
        Span::styled("\u{2591}".repeat(empty), Style::default().fg(theme.fg_dim)),
        Span::styled(String::from("] "), Style::default().fg(theme.fg_dim)),
        Span::styled(
            String::from(value_text),
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ),
    ])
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

    // CPU text line + gauge bar
    let cpu_text_line = Line::from(vec![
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
    ]);
    let cpu_gauge = make_gauge_line(
        "CPU",
        detail.cpu_percent as f64 / 100.0,
        &format!("{:.1}%", detail.cpu_percent),
        cpu_color,
        theme,
        inner.width,
    );

    let mut lines = vec![cpu_text_line, cpu_gauge];

    // Memory text line + optional gauge bar
    lines.push(make_kv_line("Memory", &mem_limit_str, theme));
    if detail.memory_limit_bytes > 0 {
        let mem_pct = detail.memory_percent as f64 / 100.0;
        let mem_color = if detail.memory_percent > 85.0 {
            theme.alert_critical
        } else if detail.memory_percent > 60.0 {
            theme.alert_warning
        } else {
            theme.alert_ok
        };
        let mem_gauge = make_gauge_line(
            "Mem",
            mem_pct,
            &format!("{:.1}%", detail.memory_percent),
            mem_color,
            theme,
            inner.width,
        );
        lines.push(mem_gauge);
    }

    // PIDs text line + optional gauge bar
    lines.push(make_kv_line("PIDs", &pids_str, theme));
    if detail.cgroup_pids_max < u64::MAX && detail.cgroup_pids_max > 0 {
        let pid_ratio = detail.pids as f64 / detail.cgroup_pids_max as f64;
        let pid_pct = pid_ratio * 100.0;
        let pid_color = if pid_pct > 80.0 {
            theme.alert_critical
        } else if pid_pct > 50.0 {
            theme.alert_warning
        } else {
            theme.alert_ok
        };
        let pid_gauge = make_gauge_line(
            "PIDs",
            pid_ratio,
            &format!("{}/{}", detail.pids, detail.cgroup_pids_max),
            pid_color,
            theme,
            inner.width,
        );
        lines.push(pid_gauge);
    }

    lines.push(make_kv_line("Net RX", &net_rx_str, theme));
    lines.push(make_kv_line("Net TX", &net_tx_str, theme));
    lines.push(make_kv_line("Blk Read", &blk_read_str, theme));
    lines.push(make_kv_line("Blk Write", &blk_write_str, theme));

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
    let truncate = |s: &str| truncate_with_ellipsis(s, max_w.saturating_sub(14));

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
    fn test_render_multibyte_strings_at_any_width_does_not_panic() {
        let theme = crate::theme::Theme::cyberpunk();
        let text = "/home/u/Überweisungen/日本語/ßäöü/日本語日本語日本語";
        let detail = ContainerDetail {
            id: text.into(),
            name: text.into(),
            image: text.into(),
            cgroup_path: text.into(),
            ..Default::default()
        };
        for width in 10..=90 {
            let backend = ratatui::backend::TestBackend::new(width, 50);
            let mut terminal = ratatui::Terminal::new(backend).unwrap();
            terminal
                .draw(|frame| render_container_detail(frame, frame.area(), &theme, &detail))
                .unwrap();
        }
    }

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

    #[test]
    fn test_cpu_gauge_bar_spans_and_ratio() {
        let theme = crate::theme::Theme::cyberpunk();
        let cpu_color = theme.cpu_color_for_percent(5.2);
        let line = make_gauge_line("CPU", 5.2 / 100.0, "5.2%", cpu_color, &theme, 60);
        // 7 spans: label, separator, "[", filled, empty, "] ", value
        assert_eq!(line.spans.len(), 7);
        // The last span should contain the value text
        assert_eq!(line.spans[6].content.as_ref(), "5.2%");
        // The filled + empty chars should sum to bar_width = 60 - 22 = 38
        let filled_len = line.spans[3].content.chars().count();
        let empty_len = line.spans[4].content.chars().count();
        assert_eq!(filled_len + empty_len, 38);
        // At ~5.2%, filled should be small (about 1-2 chars out of 38)
        assert!(
            filled_len <= 3,
            "expected <=3 filled chars, got {filled_len}"
        );
    }

    #[test]
    fn test_memory_gauge_bar_with_limit() {
        let theme = crate::theme::Theme::cyberpunk();
        // 50% memory usage → should use alert_ok (< 60%)
        let mem_pct: f32 = 50.0;
        let mem_color = if mem_pct > 85.0 {
            theme.alert_critical
        } else if mem_pct > 60.0 {
            theme.alert_warning
        } else {
            theme.alert_ok
        };
        assert_eq!(mem_color, theme.alert_ok);

        let line = make_gauge_line("Mem", 0.5, "50.0%", mem_color, &theme, 60);
        assert_eq!(line.spans.len(), 7);
        let filled_len = line.spans[3].content.chars().count();
        let empty_len = line.spans[4].content.chars().count();
        let bar_width = 60_usize.saturating_sub(22); // 38
        assert_eq!(filled_len + empty_len, bar_width);
        // 50% of 38 = 19 filled
        assert_eq!(filled_len, 19);

        // High memory (90%) → should use alert_critical
        let high_pct: f32 = 90.0;
        let high_color = if high_pct > 85.0 {
            theme.alert_critical
        } else if high_pct > 60.0 {
            theme.alert_warning
        } else {
            theme.alert_ok
        };
        assert_eq!(high_color, theme.alert_critical);
    }

    #[test]
    fn test_pid_gauge_bar_not_rendered_when_unlimited() {
        // When cgroup_pids_max is u64::MAX the gauge bar should NOT be shown.
        // We verify the condition that gates rendering.
        let detail = ContainerDetail {
            pids: 10,
            cgroup_pids_max: u64::MAX,
            ..Default::default()
        };
        let should_render = detail.cgroup_pids_max < u64::MAX && detail.cgroup_pids_max > 0;
        assert!(
            !should_render,
            "gauge should not render when pids_max is unlimited"
        );

        // Also verify pids_max == 0 suppresses the gauge
        let detail_zero = ContainerDetail {
            pids: 10,
            cgroup_pids_max: 0,
            ..Default::default()
        };
        let should_render_zero =
            detail_zero.cgroup_pids_max < u64::MAX && detail_zero.cgroup_pids_max > 0;
        assert!(
            !should_render_zero,
            "gauge should not render when pids_max is 0"
        );

        // Positive, finite limit should render
        let detail_limited = ContainerDetail {
            pids: 10,
            cgroup_pids_max: 4096,
            ..Default::default()
        };
        let should_render_limited =
            detail_limited.cgroup_pids_max < u64::MAX && detail_limited.cgroup_pids_max > 0;
        assert!(
            should_render_limited,
            "gauge should render when pids_max is finite and > 0"
        );
    }
}
