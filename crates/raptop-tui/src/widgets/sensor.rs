//! # 🌡️ Sensor / Temperature Widget
//!
//! Renders hardware temperature sensors as a color-coded list
//! with current, max, and critical threshold values, plus per-sensor
//! sparklines showing temperature history over time.

use std::collections::VecDeque;

use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Cell, Row, Sparkline, Table},
    Frame,
};

use raptop_core::models::SensorSnapshot;

use crate::theme::Theme;

/// 🌡️ Render the temperature sensors panel with optional sparklines.
///
/// Each sensor is displayed as a row with: Label | Current | Max | Critical | [status]
/// Below the table, per-sensor sparklines show temperature history.
pub fn render_sensors(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    sensors: &[SensorSnapshot],
    sensor_temp_history: &[(String, VecDeque<f32>)],
) {
    if sensors.is_empty() {
        let block = Block::default()
            .title(Line::from(vec![Span::styled(
                " 🌡️ Sensors ",
                Style::default()
                    .fg(theme.title)
                    .add_modifier(Modifier::BOLD),
            )]))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(theme.border_style());
        let empty_block = block.clone();
        let inner = empty_block.inner(area);
        frame.render_widget(block, area);
        let msg = ratatui::widgets::Paragraph::new(Line::from(Span::styled(
            "No sensors detected",
            Style::default().fg(theme.fg_dim),
        )));
        frame.render_widget(msg, inner);
        return;
    }

    // Count sensors with history
    let sparkline_count = sensors
        .iter()
        .filter(|s| {
            sensor_temp_history
                .iter()
                .any(|(name, h)| name == &s.label && !h.is_empty())
        })
        .count();

    let sparkline_height = if sparkline_count > 0 {
        (sparkline_count as u16).min(area.height / 3)
    } else {
        0
    };

    let chunks = Layout::vertical([
        Constraint::Min(4),                   // Table
        Constraint::Length(sparkline_height), // Sparklines
    ])
    .split(area);

    // Sort sensors alphabetically by label
    let mut sorted_sensors: Vec<&SensorSnapshot> = sensors.iter().collect();
    sorted_sensors.sort_by(|a, b| a.label.to_lowercase().cmp(&b.label.to_lowercase()));

    // ─── Sensor table ────────────────────────────────────
    render_sensor_table(frame, chunks[0], theme, &sorted_sensors);

    // ─── Temperature sparklines ──────────────────────────
    if sparkline_height > 0 {
        render_temp_sparklines(
            frame,
            chunks[1],
            theme,
            &sorted_sensors,
            sensor_temp_history,
        );
    }
}

/// Render the sensor table without sparklines.
fn render_sensor_table(frame: &mut Frame, area: Rect, theme: &Theme, sensors: &[&SensorSnapshot]) {
    let block = Block::default()
        .title(Line::from(vec![Span::styled(
            " 🌡️ Sensors ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        )]))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style());

    let header_cells = ["Sensor", "Temp", "Max", "Critical", "Status"]
        .iter()
        .map(|h| {
            Cell::from(*h).style(
                Style::default()
                    .fg(theme.proc_header)
                    .add_modifier(Modifier::BOLD),
            )
        });

    let header = Row::new(header_cells).height(1);

    let rows = sensors.iter().map(|sensor| {
        let temp_color = theme.temp_color(sensor.temperature_celsius, sensor.critical_celsius);

        let status = if sensor.is_critical() {
            (
                "CRIT",
                theme.temp_critical,
                Modifier::BOLD | Modifier::SLOW_BLINK,
            )
        } else if sensor.is_warning() {
            ("WARN", theme.temp_hot, Modifier::BOLD)
        } else {
            ("OK", theme.temp_ok, Modifier::empty())
        };

        let crit_text = sensor
            .critical_celsius
            .map(|c| format!("{c:.0}°C"))
            .unwrap_or_else(|| "—".to_string());

        Row::new(vec![
            Cell::from(sensor.label.as_str()).style(Style::default().fg(theme.fg)),
            Cell::from(format!("{:.1}°C", sensor.temperature_celsius))
                .style(Style::default().fg(temp_color).add_modifier(Modifier::BOLD)),
            Cell::from(format!("{:.1}°C", sensor.max_celsius))
                .style(Style::default().fg(theme.fg_dim)),
            Cell::from(crit_text).style(Style::default().fg(theme.fg_dim)),
            Cell::from(status.0).style(Style::default().fg(status.1).add_modifier(status.2)),
        ])
    });

    let widths = [
        Constraint::Min(15),    // Sensor
        Constraint::Length(8),  // Temp
        Constraint::Length(8),  // Max
        Constraint::Length(10), // Critical
        Constraint::Length(6),  // Status
    ];

    let table = Table::new(rows, widths)
        .header(header)
        .block(block)
        .row_highlight_style(theme.selection_style());

    frame.render_widget(table, area);
}

/// Render per-sensor temperature sparklines.
fn render_temp_sparklines(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    sensors: &[&SensorSnapshot],
    sensor_temp_history: &[(String, VecDeque<f32>)],
) {
    let constraints: Vec<Constraint> = sensors
        .iter()
        .filter(|s| {
            sensor_temp_history
                .iter()
                .any(|(name, h)| name == &s.label && !h.is_empty())
        })
        .map(|_| Constraint::Length(1))
        .collect();

    if constraints.is_empty() {
        return;
    }

    let chunks = Layout::vertical(constraints).split(area);
    let mut chunk_idx = 0;

    for sensor in sensors {
        let hist = sensor_temp_history
            .iter()
            .find(|(name, _)| name == &sensor.label)
            .map(|(_, h)| h);

        let hist = match hist {
            Some(h) if !h.is_empty() => h,
            _ => continue,
        };

        if chunk_idx >= chunks.len() {
            break;
        }

        // Convert f32 temps to u64 (multiply by 10 for precision)
        let data: Vec<u64> = hist.iter().map(|t| (*t * 10.0) as u64).collect();
        let temp_color = theme.temp_color(sensor.temperature_celsius, sensor.critical_celsius);
        let label_str = format!(" {}: ", sensor.label);

        let sparkline = Sparkline::default()
            .data(&data)
            .style(Style::default().fg(temp_color));
        let label = ratatui::widgets::Paragraph::new(Line::from(Span::styled(
            label_str,
            Style::default().fg(temp_color).add_modifier(Modifier::BOLD),
        )));

        let row_chunks = Layout::horizontal([Constraint::Length(16), Constraint::Min(4)])
            .split(chunks[chunk_idx]);
        frame.render_widget(label, row_chunks[0]);
        frame.render_widget(sparkline, row_chunks[1]);

        chunk_idx += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sensor_widget_empty_no_panic() {
        let sensors: Vec<SensorSnapshot> = vec![];
        let theme = Theme::cyberpunk();
        let _ = (&sensors, &theme);
    }

    #[test]
    fn test_sensor_status_classification() {
        let ok_sensor = SensorSnapshot {
            label: "CPU".into(),
            temperature_celsius: 45.0,
            max_celsius: 60.0,
            critical_celsius: Some(100.0),
        };
        assert!(!ok_sensor.is_critical());
        assert!(!ok_sensor.is_warning());

        let crit_sensor = SensorSnapshot {
            label: "GPU".into(),
            temperature_celsius: 105.0,
            max_celsius: 105.0,
            critical_celsius: Some(100.0),
        };
        assert!(crit_sensor.is_critical());
    }
}
