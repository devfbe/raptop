//! # 🧠 CPU Widget
//!
//! Renders a **usr / sys / idle breakdown** view of CPU usage:
//!
//! - **Top**: Three side-by-side line charts showing global user-space,
//!   system/kernel, and idle time series histories.
//! - **Bottom**: **Horizontal** bar chart showing per-core usage with
//!   color-segmented bars — the usr portion in one color and the sys
//!   portion in another, with both percentages **always visible**.

use std::collections::VecDeque;

use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    symbols,
    text::{Line, Span},
    widgets::{Axis, Block, BorderType, Borders, Chart, Dataset, GraphType, Paragraph},
    Frame,
};

use raptop_core::models::CpuSnapshot;

use crate::theme::Theme;

/// 🎨 Semantic colors for usr/sys/idle breakdown.
///
/// These are fixed RGB values chosen for clarity across all themes:
/// - **Usr** (user-space): bright cyan-green — normal workload
/// - **Sys** (kernel): warm amber/orange — kernel overhead
/// - **Idle**: dim grey — nothing happening
const USR_COLOR: ratatui::style::Color = ratatui::style::Color::Rgb(0, 220, 180);
const SYS_COLOR: ratatui::style::Color = ratatui::style::Color::Rgb(255, 160, 50);
const IDLE_COLOR: ratatui::style::Color = ratatui::style::Color::Rgb(100, 100, 120);

/// 🧠 Render the CPU panel with usr/sys/idle breakdown.
///
/// Layout (vertical split):
/// - **Top**: Three side-by-side line charts — usr, sys, idle — each showing
///   the global time series from `/proc/stat` delta computation.
/// - **Bottom**: **Horizontal** bar chart showing current per-core usage.
///   Each bar is color-segmented: usr portion (cyan-green) + sys portion
///   (amber), with both percentages **always visible** as text labels.
pub fn render_cpu(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    cpu: &CpuSnapshot,
    usr_history: &VecDeque<f32>,
    sys_history: &VecDeque<f32>,
    idle_history: &VecDeque<f32>,
) {
    let block = Block::default()
        .title(Line::from(vec![
            Span::styled(
                " 🧠 CPU ",
                Style::default()
                    .fg(theme.title)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{:.1}% ", cpu.global_usage_percent),
                Style::default()
                    .fg(theme.cpu_color_for_percent(cpu.global_usage_percent))
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(
                    "(usr:{:.0}% sys:{:.0}% idle:{:.0}%) ",
                    cpu.global_usr_percent, cpu.global_sys_percent, cpu.global_idle_percent
                ),
                Style::default().fg(theme.fg_dim),
            ),
            Span::styled(
                format!("{}MHz ", cpu.avg_frequency_mhz),
                Style::default().fg(theme.fg_dim),
            ),
            Span::styled(
                format!("({} cores) ", cpu.cores.len()),
                Style::default().fg(theme.fg_dim),
            ),
        ]))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style());

    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.width < 4 || inner.height < 3 {
        return; // Too small to render anything meaningful
    }

    // Compute how tall the horizontal bar chart needs to be.
    let bar_area_height = compute_bar_area_height(&cpu.cores, inner.height);

    // Split: top = line charts (history), bottom = horizontal bar chart (current)
    let chunks = Layout::vertical([
        Constraint::Min(5),                  // Line charts get remaining space
        Constraint::Length(bar_area_height), // Bar chart height adapts to core count
    ])
    .split(inner);

    // ─── Three side-by-side usr/sys/idle charts ──────────────
    render_breakdown_charts(
        frame,
        chunks[0],
        theme,
        usr_history,
        sys_history,
        idle_history,
    );

    // ─── Per-core horizontal segmented bar chart ─────────────
    if chunks[1].height >= 2 && chunks[1].width >= 8 {
        render_segmented_bar_chart(frame, chunks[1], theme, cpu);
    }
}

/// Compute how tall the horizontal bar chart panel should be.
///
/// Each core takes 1 row (`bar_width=1`) with 0 gap between them,
/// plus 1 row for the top border divider. We cap the height to avoid
/// the bar chart consuming the entire panel when core counts are very high.
fn compute_bar_area_height(
    cores: &[raptop_core::models::CpuCoreSnapshot],
    available_height: u16,
) -> u16 {
    let n = cores.len() as u16;
    if n == 0 {
        return 0;
    }
    // 1 row per core + 1 for the border/title line
    let needed = n + 1;
    // Never take more than 60% of the total available height
    let max_height = (available_height * 3) / 5;
    needed.clamp(3, max_height.max(3))
}

/// Render three side-by-side line charts: **usr**, **sys**, **idle**.
///
/// Each chart is a self-contained `Chart` widget with its own y-axis
/// (0–100%) and colored dataset. The layout splits the area into 3
/// equal horizontal columns.
fn render_breakdown_charts(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    usr_history: &VecDeque<f32>,
    sys_history: &VecDeque<f32>,
    idle_history: &VecDeque<f32>,
) {
    if area.width < 12 || area.height < 3 {
        return;
    }

    let cols = Layout::horizontal([
        Constraint::Ratio(1, 3),
        Constraint::Ratio(1, 3),
        Constraint::Ratio(1, 3),
    ])
    .split(area);

    render_single_chart(frame, cols[0], theme, "usr", USR_COLOR, usr_history);
    render_single_chart(frame, cols[1], theme, "sys", SYS_COLOR, sys_history);
    render_single_chart(frame, cols[2], theme, "idle", IDLE_COLOR, idle_history);
}

/// Render a single line chart for one metric (usr, sys, or idle).
///
/// Handles resize resilience by limiting data points to the available
/// chart width (braille resolution: `width * 2`).
fn render_single_chart(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    label: &str,
    color: ratatui::style::Color,
    history: &VecDeque<f32>,
) {
    if area.width < 4 || area.height < 3 {
        return;
    }

    // Usable chart width (reserve ~5 cols for y-axis labels).
    let usable_width = (area.width.saturating_sub(5)) as usize;
    let max_points = (usable_width * 2).max(2);

    let data = tail_as_points(history, max_points);

    if data.is_empty() {
        // Show placeholder when no data yet
        let block = Block::default()
            .title(Span::styled(
                format!(" {label} "),
                Style::default().fg(color).add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Plain)
            .border_style(Style::default().fg(theme.border));
        frame.render_widget(block, area);
        return;
    }

    let x_max = data.last().map(|p| p.0).unwrap_or(1.0).max(1.0);

    // Current value for the title
    let current = history.back().copied().unwrap_or(0.0);

    let title_line = Line::from(vec![
        Span::styled(
            format!(" {label} "),
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!("{current:.0}% "), Style::default().fg(color)),
    ]);

    let datasets = vec![Dataset::default()
        .name(label)
        .marker(symbols::Marker::Braille)
        .graph_type(GraphType::Line)
        .style(Style::default().fg(color))
        .data(&data)];

    let chart = Chart::new(datasets)
        .block(
            Block::default()
                .title(title_line)
                .borders(Borders::ALL)
                .border_type(BorderType::Plain)
                .border_style(Style::default().fg(theme.border)),
        )
        .x_axis(
            Axis::default()
                .bounds([0.0, x_max])
                .style(Style::default().fg(theme.fg_dim)),
        )
        .y_axis(
            Axis::default()
                .bounds([0.0, 100.0])
                .labels(["0", "50", "100"])
                .style(Style::default().fg(theme.fg_dim)),
        );

    frame.render_widget(chart, area);
}

/// Render a **color-segmented horizontal bar chart** for per-core CPU usage.
///
/// Each core gets one row. The bar is split into two segments:
/// - **Usr** (cyan-green): user-space CPU time
/// - **Sys** (amber): kernel/system CPU time
///
/// Both percentages are always printed as text, ensuring visibility
/// regardless of bar length. Uses manual `Paragraph` rendering for
/// full control over segment coloring — ratatui's `BarChart` doesn't
/// support multi-color segments within a single bar.
fn render_segmented_bar_chart(frame: &mut Frame, area: Rect, theme: &Theme, cpu: &CpuSnapshot) {
    if cpu.cores.is_empty() {
        return;
    }

    let block = Block::default()
        .title(Span::styled(
            " Cores (usr/sys) ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::TOP)
        .border_style(theme.border_style());

    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.width < 10 || inner.height < 1 {
        return;
    }

    // How many cores can we show in the available rows?
    let visible_cores = (inner.height as usize).min(cpu.cores.len());

    for (i, core) in cpu.cores.iter().take(visible_cores).enumerate() {
        let row_area = Rect {
            x: inner.x,
            y: inner.y + i as u16,
            width: inner.width,
            height: 1,
        };

        let line = build_segmented_bar_line(core, row_area.width, cpu.cores.len(), theme);
        let paragraph = Paragraph::new(line);
        frame.render_widget(paragraph, row_area);
    }
}

/// Build a single-line `Line` for one core's segmented bar.
///
/// Layout of the line:
/// ```text
/// C00 ████████████░░░░░░░░░░░░░░ usr:30% sys:12%
/// ```
/// - Label (core name, 3-4 chars)
/// - Usr segment (filled blocks, USR_COLOR)
/// - Sys segment (filled blocks, SYS_COLOR)
/// - Remaining space (empty/dim)
/// - Percentage text (always appended at the end)
fn build_segmented_bar_line(
    core: &raptop_core::models::CpuCoreSnapshot,
    total_width: u16,
    core_count: usize,
    theme: &Theme,
) -> Line<'static> {
    let w = total_width as usize;

    // Core label: "C00" for >16 cores, "cpu0" trimmed otherwise
    let label = if core_count > 16 {
        let num: String = core.name.chars().filter(|c| c.is_ascii_digit()).collect();
        format!("{num:>2} ")
    } else {
        let short = core.name.replace("cpu", "");
        format!("{short:>3} ")
    };
    let label_len = label.len();

    // Percentage suffix: " usr:XX% sys:XX%"
    let pct_text = format!(" {:.0}/{:.0}%", core.usr_percent, core.sys_percent);
    let pct_len = pct_text.len();

    // Bar width = total - label - pct suffix
    let bar_width = w.saturating_sub(label_len + pct_len);
    if bar_width == 0 {
        // Not enough room for a bar; just show label + percentages
        return Line::from(vec![
            Span::styled(label, Style::default().fg(theme.fg_dim)),
            Span::styled(pct_text, Style::default().fg(theme.fg)),
        ]);
    }

    // Compute segment widths (proportional to percentage, out of 100%)
    let usr_blocks = ((core.usr_percent as f64 / 100.0) * bar_width as f64).round() as usize;
    let sys_blocks = ((core.sys_percent as f64 / 100.0) * bar_width as f64).round() as usize;
    let empty_blocks = bar_width.saturating_sub(usr_blocks + sys_blocks);

    let usr_str: String = "█".repeat(usr_blocks);
    let sys_str: String = "█".repeat(sys_blocks);
    let empty_str: String = "░".repeat(empty_blocks);

    Line::from(vec![
        Span::styled(label, Style::default().fg(theme.fg_dim)),
        Span::styled(usr_str, Style::default().fg(USR_COLOR)),
        Span::styled(sys_str, Style::default().fg(SYS_COLOR)),
        Span::styled(empty_str, Style::default().fg(IDLE_COLOR)),
        Span::styled(
            pct_text,
            Style::default().fg(theme.fg).add_modifier(Modifier::BOLD),
        ),
    ])
}

/// Extract the most recent `max_points` from a VecDeque as `(f64, f64)` pairs
/// suitable for ratatui's `Chart`. The x-axis is 0-based from the oldest
/// visible point.
///
/// This is the key to resize resilience — we never feed more data points
/// than the chart can meaningfully display.
fn tail_as_points(history: &VecDeque<f32>, max_points: usize) -> Vec<(f64, f64)> {
    let len = history.len();
    let skip = len.saturating_sub(max_points);
    history
        .iter()
        .skip(skip)
        .enumerate()
        .map(|(i, &v)| (i as f64, v as f64))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use raptop_core::models::CpuCoreSnapshot;

    #[test]
    fn test_tail_as_points_limits_to_max() {
        let mut history = VecDeque::new();
        for i in 0..100 {
            history.push_back(i as f32);
        }
        let points = tail_as_points(&history, 10);
        assert_eq!(points.len(), 10);
        // Should contain the last 10 values (90..100)
        assert_eq!(points[0].1, 90.0);
        assert_eq!(points[9].1, 99.0);
        // x-axis should be re-indexed from 0
        assert_eq!(points[0].0, 0.0);
        assert_eq!(points[9].0, 9.0);
    }

    #[test]
    fn test_tail_as_points_fewer_than_max() {
        let mut history = VecDeque::new();
        for i in 0..5 {
            history.push_back(i as f32);
        }
        let points = tail_as_points(&history, 100);
        assert_eq!(points.len(), 5);
        assert_eq!(points[0], (0.0, 0.0));
        assert_eq!(points[4], (4.0, 4.0));
    }

    #[test]
    fn test_tail_as_points_empty() {
        let history: VecDeque<f32> = VecDeque::new();
        let points = tail_as_points(&history, 50);
        assert!(points.is_empty());
    }

    #[test]
    fn test_compute_bar_area_height_various_cores() {
        let make_cores = |n: usize| -> Vec<CpuCoreSnapshot> {
            (0..n)
                .map(|i| CpuCoreSnapshot {
                    name: format!("cpu{i}"),
                    usage_percent: 0.0,
                    usr_percent: 0.0,
                    sys_percent: 0.0,
                    idle_percent: 100.0,
                    iowait_percent: 0.0,
                    steal_percent: 0.0,
                    frequency_mhz: 0,
                })
                .collect()
        };

        // 0 cores -> 0 height
        assert_eq!(compute_bar_area_height(&make_cores(0), 40), 0);

        // 4 cores: 4+1 = 5, clamped to min 3
        assert_eq!(compute_bar_area_height(&make_cores(4), 40), 5);

        // 8 cores: 8+1 = 9
        assert_eq!(compute_bar_area_height(&make_cores(8), 40), 9);

        // 1 core: 1+1 = 2, clamped up to 3
        assert_eq!(compute_bar_area_height(&make_cores(1), 40), 3);

        // 30 cores with only 40 rows available: 31 needed, but capped at 60% of 40 = 24
        assert_eq!(compute_bar_area_height(&make_cores(30), 40), 24);
    }

    #[test]
    fn test_cpu_color_gradient_matches_theme() {
        let theme = Theme::cyberpunk();
        assert_eq!(theme.cpu_color_for_percent(10.0), theme.cpu_low);
        assert_eq!(theme.cpu_color_for_percent(50.0), theme.cpu_mid);
        assert_eq!(theme.cpu_color_for_percent(90.0), theme.cpu_high);
    }

    #[test]
    fn test_build_segmented_bar_line_basic() {
        let core = CpuCoreSnapshot {
            name: "cpu0".to_string(),
            usage_percent: 42.0,
            usr_percent: 30.0,
            sys_percent: 12.0,
            idle_percent: 58.0,
            iowait_percent: 0.0,
            steal_percent: 0.0,
            frequency_mhz: 3600,
        };
        let theme = Theme::cyberpunk();
        let line = build_segmented_bar_line(&core, 50, 4, &theme);
        // Line should have 5 spans: label, usr, sys, empty, pct
        assert_eq!(line.spans.len(), 5);
    }

    #[test]
    fn test_build_segmented_bar_line_narrow() {
        let core = CpuCoreSnapshot {
            name: "cpu0".to_string(),
            usage_percent: 80.0,
            usr_percent: 60.0,
            sys_percent: 20.0,
            idle_percent: 20.0,
            iowait_percent: 0.0,
            steal_percent: 0.0,
            frequency_mhz: 3600,
        };
        let theme = Theme::cyberpunk();
        // Very narrow — should still produce a valid line (label + pct only)
        let line = build_segmented_bar_line(&core, 10, 4, &theme);
        assert!(!line.spans.is_empty());
    }

    #[test]
    fn test_build_segmented_bar_line_many_cores() {
        let core = CpuCoreSnapshot {
            name: "cpu15".to_string(),
            usage_percent: 50.0,
            usr_percent: 35.0,
            sys_percent: 15.0,
            idle_percent: 50.0,
            iowait_percent: 0.0,
            steal_percent: 0.0,
            frequency_mhz: 2800,
        };
        let theme = Theme::cyberpunk();
        // When core_count > 16, label uses numeric-only format
        let line = build_segmented_bar_line(&core, 60, 32, &theme);
        assert_eq!(line.spans.len(), 5);
        // Label should be "15 " (numeric only)
        assert!(line.spans[0].content.contains("15"));
    }
}
