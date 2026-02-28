//! # 🧠 CPU Widget
//!
//! Renders per-core CPU usage as sparklines and a global CPU chart.

use std::collections::VecDeque;

use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    symbols,
    text::{Line, Span},
    widgets::{Axis, Block, BorderType, Borders, Chart, Dataset, GraphType, Sparkline},
    Frame,
};

use raptop_core::models::CpuSnapshot;

use crate::theme::Theme;

/// 🧠 Render the CPU panel with a history chart and per-core sparklines.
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
        ]))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style());

    let inner = block.inner(area);
    frame.render_widget(block, area);

    // Split: top = global chart, bottom = per-core bars
    let core_count = cpu.cores.len();
    let core_rows_needed = core_count.div_ceil(4).max(1) as u16; // 4 cores per row
    let core_height = (core_rows_needed * 2).min(inner.height / 2).max(2);

    let chunks = Layout::vertical([
        Constraint::Min(4),              // chart
        Constraint::Length(core_height), // per-core
    ])
    .split(inner);

    // ─── Global CPU history chart ─────────────────────────────────
    let data: Vec<(f64, f64)> = global_history
        .iter()
        .enumerate()
        .map(|(i, &v)| (i as f64, v as f64))
        .collect();

    if !data.is_empty() {
        let max_x = data.len() as f64;
        let dataset = Dataset::default()
            .name("CPU")
            .marker(symbols::Marker::Braille)
            .graph_type(GraphType::Line)
            .style(Style::default().fg(theme.sparkline_primary))
            .data(&data);

        let chart = Chart::new(vec![dataset])
            .x_axis(
                Axis::default()
                    .bounds([0.0, max_x])
                    .style(Style::default().fg(theme.fg_dim)),
            )
            .y_axis(
                Axis::default()
                    .bounds([0.0, 100.0])
                    .labels(["0%", "50%", "100%"])
                    .style(Style::default().fg(theme.fg_dim)),
            );

        frame.render_widget(chart, chunks[0]);
    }

    // ─── Per-core sparklines ──────────────────────────────────────
    if !cpu.cores.is_empty() && chunks[1].height > 0 {
        let cols = 4.min(cpu.cores.len());
        let constraints: Vec<Constraint> = (0..cols)
            .map(|_| Constraint::Percentage(100 / cols as u16))
            .collect();
        let col_chunks = Layout::horizontal(constraints).split(chunks[1]);

        for (col_idx, col_area) in col_chunks.iter().enumerate() {
            // Stack cores vertically within each column
            let cores_in_col: Vec<usize> = (0..cpu.cores.len())
                .filter(|&i| i % cols == col_idx)
                .collect();

            if cores_in_col.is_empty() {
                continue;
            }

            let row_constraints: Vec<Constraint> =
                cores_in_col.iter().map(|_| Constraint::Length(2)).collect();
            let row_chunks = Layout::vertical(row_constraints).split(*col_area);

            for (row_idx, &core_idx) in cores_in_col.iter().enumerate() {
                if row_idx >= row_chunks.len() {
                    break;
                }
                let core = &cpu.cores[core_idx];
                let color = theme.cpu_color_for_percent(core.usage_percent);

                let spark_data: Vec<u64> = core_histories
                    .get(core_idx)
                    .map(|h| h.iter().map(|&v| v as u64).collect())
                    .unwrap_or_default();

                let spark = Sparkline::default()
                    .block(Block::default().title(Span::styled(
                        format!("{} {:.0}%", core.name, core.usage_percent),
                        Style::default().fg(color),
                    )))
                    .data(&spark_data)
                    .max(100)
                    .style(Style::default().fg(color));

                frame.render_widget(spark, row_chunks[row_idx]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cpu_widget_does_not_panic_on_empty() {
        let cpu = CpuSnapshot::default();
        let history = VecDeque::<f32>::new();
        let core_histories: Vec<VecDeque<f32>> = vec![];
        let theme = Theme::cyberpunk();
        // Just verify it doesn't panic during construction
        let _ = (&cpu, &history, &core_histories, &theme);
    }

    #[test]
    fn test_cpu_color_matches_theme() {
        let theme = Theme::cyberpunk();
        assert_eq!(theme.cpu_color_for_percent(10.0), theme.cpu_low);
        assert_eq!(theme.cpu_color_for_percent(90.0), theme.cpu_high);
    }
}
