//! # 🧠 CPU Widget
//!
//! Renders a multi-core line chart for CPU history alongside a bar chart
//! showing current per-core usage. Handles terminal resize gracefully by
//! limiting data points to the available chart width.

use std::collections::VecDeque;

use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    symbols,
    text::{Line, Span},
    widgets::{
        Axis, Bar, BarChart, BarGroup, Block, BorderType, Borders, Chart, Dataset, GraphType,
    },
    Frame,
};

use raptop_core::models::CpuSnapshot;

use crate::theme::Theme;

/// 🎨 Rotating palette of distinct colors for per-core line chart datasets.
/// Chosen to be visually distinguishable on dark backgrounds across themes.
const CORE_COLORS: &[ratatui::style::Color] = &[
    ratatui::style::Color::Rgb(0, 255, 200),   // Cyan-green
    ratatui::style::Color::Rgb(255, 80, 200),  // Pink
    ratatui::style::Color::Rgb(80, 180, 255),  // Sky blue
    ratatui::style::Color::Rgb(255, 200, 50),  // Gold
    ratatui::style::Color::Rgb(190, 50, 255),  // Purple
    ratatui::style::Color::Rgb(255, 130, 50),  // Orange
    ratatui::style::Color::Rgb(100, 255, 100), // Lime
    ratatui::style::Color::Rgb(255, 100, 100), // Coral
    ratatui::style::Color::Rgb(100, 220, 255), // Light cyan
    ratatui::style::Color::Rgb(255, 180, 220), // Light pink
    ratatui::style::Color::Rgb(180, 255, 180), // Mint
    ratatui::style::Color::Rgb(255, 255, 130), // Yellow
    ratatui::style::Color::Rgb(180, 130, 255), // Lavender
    ratatui::style::Color::Rgb(255, 160, 130), // Salmon
    ratatui::style::Color::Rgb(130, 255, 220), // Aquamarine
    ratatui::style::Color::Rgb(220, 220, 255), // Periwinkle
];

/// 🧠 Render the CPU panel.
///
/// Layout (horizontal split):
/// - **Left ~70%**: Multi-line chart showing history for every core.
///   Each core gets its own colored dataset. The x-axis is dynamically
///   limited to the available chart width (in columns) to prevent render
///   artifacts when the terminal is resized.
/// - **Right ~30%**: Vertical bar chart showing current per-core usage
///   as a quick at-a-glance summary.
pub fn render_cpu(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    cpu: &CpuSnapshot,
    global_history: &VecDeque<f32>,
    core_histories: &[VecDeque<f32>],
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

    // Split: left = line chart (history), right = bar chart (current)
    let bar_width = compute_bar_area_width(&cpu.cores);
    let chunks = Layout::horizontal([
        Constraint::Min(20),           // Line chart gets remaining space
        Constraint::Length(bar_width), // Bar chart width adapts to core count
    ])
    .split(inner);

    // ─── Per-core history line chart ──────────────────────────────
    render_core_line_chart(frame, chunks[0], theme, cpu, global_history, core_histories);

    // ─── Per-core bar chart (current usage) ──────────────────────
    if chunks[1].width >= 3 {
        render_core_bar_chart(frame, chunks[1], theme, cpu);
    }
}

/// Compute how wide the bar chart panel should be based on core count.
///
/// Each bar is 2 chars wide with 1 char gap, plus 2 for borders.
/// Clamp to a reasonable range.
fn compute_bar_area_width(cores: &[raptop_core::models::CpuCoreSnapshot]) -> u16 {
    let n = cores.len() as u16;
    if n == 0 {
        return 0;
    }
    // bar_width=2, bar_gap=1  ->  n*2 + (n-1)*1 + 2(border padding) + 1(extra)
    let needed = n * 3 + 2;
    needed.clamp(10, 60)
}

/// Render the multi-core history line chart.
///
/// **Resize fix**: We limit the number of data points to the available
/// chart width (in braille columns, roughly `width * 2`). This prevents
/// ratatui's `Chart` from trying to squeeze hundreds of data points into
/// a tiny area after the terminal shrinks, which caused rendering artifacts.
fn render_core_line_chart(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    cpu: &CpuSnapshot,
    global_history: &VecDeque<f32>,
    core_histories: &[VecDeque<f32>],
) {
    if area.width < 4 || area.height < 3 {
        return;
    }

    // The usable chart width (inside axis labels). Reserve ~5 cols for y-axis labels.
    let usable_width = (area.width.saturating_sub(5)) as usize;
    // Braille markers encode 2 x-points per character column.
    let max_points = (usable_width * 2).max(2);

    // Build per-core datasets — each core gets its own colored line.
    // We store the owned data in a Vec first, then build Dataset refs from it.
    let mut core_data_owned: Vec<Vec<(f64, f64)>> = Vec::with_capacity(core_histories.len());

    for history in core_histories {
        let points = tail_as_points(history, max_points);
        core_data_owned.push(points);
    }

    // Also include the global average as a slightly thicker/different marker.
    let global_data = tail_as_points(global_history, max_points);

    // Determine the x-axis bound (all series use the same x range).
    let x_max = core_data_owned
        .iter()
        .map(|d| d.last().map(|p| p.0).unwrap_or(0.0))
        .chain(std::iter::once(
            global_data.last().map(|p| p.0).unwrap_or(0.0),
        ))
        .fold(0.0_f64, f64::max)
        .max(1.0);

    let mut datasets: Vec<Dataset<'_>> = Vec::with_capacity(core_data_owned.len() + 1);

    for (i, data) in core_data_owned.iter().enumerate() {
        if data.is_empty() {
            continue;
        }
        let color = CORE_COLORS[i % CORE_COLORS.len()];
        let name = cpu.cores.get(i).map(|c| c.name.as_str()).unwrap_or("?");

        datasets.push(
            Dataset::default()
                .name(name)
                .marker(symbols::Marker::Braille)
                .graph_type(GraphType::Line)
                .style(Style::default().fg(color))
                .data(data),
        );
    }

    // Global average as a distinct dotted line.
    if !global_data.is_empty() {
        datasets.push(
            Dataset::default()
                .name("avg")
                .marker(symbols::Marker::Dot)
                .graph_type(GraphType::Line)
                .style(
                    Style::default()
                        .fg(theme.fg_highlight)
                        .add_modifier(Modifier::BOLD),
                )
                .data(&global_data),
        );
    }

    if datasets.is_empty() {
        return;
    }

    let chart = Chart::new(datasets)
        .x_axis(
            Axis::default()
                .bounds([0.0, x_max])
                .style(Style::default().fg(theme.fg_dim)),
        )
        .y_axis(
            Axis::default()
                .bounds([0.0, 100.0])
                .labels(["0%", "50%", "100%"])
                .style(Style::default().fg(theme.fg_dim)),
        )
        .legend_position(Some(ratatui::widgets::LegendPosition::TopLeft))
        .hidden_legend_constraints((Constraint::Min(10), Constraint::Min(5)));

    frame.render_widget(chart, area);
}

/// Render a vertical bar chart showing the current usage of each core.
fn render_core_bar_chart(frame: &mut Frame, area: Rect, theme: &Theme, cpu: &CpuSnapshot) {
    if cpu.cores.is_empty() {
        return;
    }

    let bars: Vec<Bar<'_>> = cpu
        .cores
        .iter()
        .enumerate()
        .map(|(i, core)| {
            let color = theme.cpu_color_for_percent(core.usage_percent);
            let core_label = if cpu.cores.len() > 16 {
                // For many cores, abbreviate
                format!("{i}")
            } else {
                core.name.replace("cpu", "")
            };
            Bar::default()
                .value(core.usage_percent as u64)
                .label(core_label.into())
                .style(Style::default().fg(color))
                .text_value(format!("{}%", core.usage_percent as u64))
                .value_style(
                    Style::default()
                        .fg(theme.fg_highlight)
                        .add_modifier(Modifier::BOLD),
                )
        })
        .collect();

    let group = BarGroup::default().bars(&bars);

    let barchart = BarChart::default()
        .block(
            Block::default()
                .title(Span::styled(
                    " Cores ",
                    Style::default()
                        .fg(theme.title)
                        .add_modifier(Modifier::BOLD),
                ))
                .borders(Borders::LEFT)
                .border_style(theme.border_style()),
        )
        .data(group)
        .bar_width(2)
        .bar_gap(1)
        .max(100)
        .bar_style(Style::default().fg(theme.sparkline_primary))
        .value_style(
            Style::default()
                .fg(theme.fg_highlight)
                .add_modifier(Modifier::BOLD),
        )
        .label_style(Style::default().fg(theme.fg_dim));

    frame.render_widget(barchart, area);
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
    fn test_compute_bar_area_width_various_cores() {
        let make_cores = |n: usize| -> Vec<CpuCoreSnapshot> {
            (0..n)
                .map(|i| CpuCoreSnapshot {
                    name: format!("cpu{i}"),
                    usage_percent: 0.0,
                    frequency_mhz: 0,
                })
                .collect()
        };

        // 0 cores -> 0 width
        assert_eq!(compute_bar_area_width(&make_cores(0)), 0);

        // 4 cores: 4*3+2 = 14
        assert_eq!(compute_bar_area_width(&make_cores(4)), 14);

        // 8 cores: 8*3+2 = 26
        assert_eq!(compute_bar_area_width(&make_cores(8)), 26);

        // 24 cores would be 74, but clamped to 60
        assert_eq!(compute_bar_area_width(&make_cores(24)), 60);

        // 1 core: 1*3+2 = 5, clamped up to 10
        assert_eq!(compute_bar_area_width(&make_cores(1)), 10);
    }

    #[test]
    fn test_cpu_color_gradient_matches_theme() {
        let theme = Theme::cyberpunk();
        assert_eq!(theme.cpu_color_for_percent(10.0), theme.cpu_low);
        assert_eq!(theme.cpu_color_for_percent(50.0), theme.cpu_mid);
        assert_eq!(theme.cpu_color_for_percent(90.0), theme.cpu_high);
    }

    #[test]
    fn test_core_colors_palette_has_enough_entries() {
        // Should have at least 16 colors for common core counts
        assert!(CORE_COLORS.len() >= 16);
    }
}
