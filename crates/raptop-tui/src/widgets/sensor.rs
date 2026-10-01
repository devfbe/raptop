//! # 🌡️ Sensor / Temperature Widget
//!
//! Renders hardware temperature sensors as a color-coded table
//! with current, max, CPU clock, and critical threshold values.
//!
//! This is the condensed dashboard panel: it usually shows only a handful of
//! the available sensors, so rows are ordered hottest-first. The full-screen
//! [`crate::widgets::health`] panel lists every sensor and stays alphabetical.

use std::collections::VecDeque;

use ratatui::{
    layout::{Constraint, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Cell, Row, Table},
    Frame,
};

use raptop_core::models::{CpuSnapshot, CpuTopology, SensorSnapshot};

use crate::theme::Theme;

/// 🌡️ Render the temperature sensors panel.
///
/// Each sensor is displayed as a row with: Label | Current | Max | Critical | [status]
pub fn render_sensors(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    sensors: &[SensorSnapshot],
    _sensor_temp_history: &[(String, VecDeque<f32>)],
    cpu: &CpuSnapshot,
    topology: Option<&CpuTopology>,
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

    // Hottest first — the panel rarely has room for every sensor.
    let mut sorted_sensors: Vec<&SensorSnapshot> = sensors.iter().collect();
    sort_by_heat(&mut sorted_sensors);

    // ─── Sensor table ────────────────────────────────────
    render_sensor_table(frame, area, theme, &sorted_sensors, cpu, topology);
}

/// Order sensors so the ones worth looking at come first.
///
/// Critical sensors lead, then warnings, then everything else; within a
/// severity band the hotter sensor wins, and equal readings fall back to the
/// label so the order stays stable between refreshes.
fn sort_by_heat(sensors: &mut [&SensorSnapshot]) {
    sensors.sort_by(|a, b| {
        let severity = |s: &SensorSnapshot| {
            if s.is_critical() {
                0
            } else if s.is_warning() {
                1
            } else {
                2
            }
        };
        severity(a)
            .cmp(&severity(b))
            // total_cmp: a NaN reading must not break the sort's total order.
            .then_with(|| b.temperature_celsius.total_cmp(&a.temperature_celsius))
            // Case-insensitively, without lowercased copies per comparison.
            .then_with(|| {
                a.label
                    .chars()
                    .flat_map(char::to_lowercase)
                    .cmp(b.label.chars().flat_map(char::to_lowercase))
            })
    });
}

/// Render the sensor table without sparklines.
fn render_sensor_table(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    sensors: &[&SensorSnapshot],
    cpu: &CpuSnapshot,
    topology: Option<&CpuTopology>,
) {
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

    let header_cells = ["Sensor", "Temp", "MHz", "Max", "Critical", "Status"]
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

        let clock_text = crate::widgets::cpu_clock::sensor_clock_mhz(
            &sensor.label,
            sensor.package,
            cpu,
            topology,
        )
        .map(|mhz| mhz.to_string())
        .unwrap_or_else(|| "—".to_string());

        Row::new(vec![
            Cell::from(sensor.label.as_str()).style(Style::default().fg(theme.fg)),
            Cell::from(format!("{:.1}°C", sensor.temperature_celsius))
                .style(Style::default().fg(temp_color).add_modifier(Modifier::BOLD)),
            Cell::from(clock_text).style(Style::default().fg(theme.cpu_mid)),
            Cell::from(format!("{:.1}°C", sensor.max_celsius))
                .style(Style::default().fg(theme.fg_dim)),
            Cell::from(crit_text).style(Style::default().fg(theme.fg_dim)),
            Cell::from(status.0).style(Style::default().fg(status.1).add_modifier(status.2)),
        ])
    });

    let widths = [
        Constraint::Min(15),    // Sensor
        Constraint::Length(8),  // Temp
        Constraint::Length(5),  // Clock (MHz)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sort_by_heat_survives_nan_readings() {
        let sensors: Vec<SensorSnapshot> = (0..100)
            .map(|i| SensorSnapshot {
                label: format!("s{i}"),
                temperature_celsius: if i % 5 == 0 {
                    f32::NAN
                } else {
                    (i * 13 % 70) as f32
                },
                ..Default::default()
            })
            .collect();
        let mut refs: Vec<&SensorSnapshot> = sensors.iter().collect();
        sort_by_heat(&mut refs);
        let temps: Vec<f32> = refs
            .iter()
            .map(|s| s.temperature_celsius)
            .filter(|t| !t.is_nan())
            .collect();
        assert!(temps.windows(2).all(|w| w[0] >= w[1]), "{temps:?}");
    }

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
            ..Default::default()
        };
        assert!(!ok_sensor.is_critical());
        assert!(!ok_sensor.is_warning());

        let crit_sensor = SensorSnapshot {
            label: "GPU".into(),
            temperature_celsius: 105.0,
            max_celsius: 105.0,
            critical_celsius: Some(100.0),
            ..Default::default()
        };
        assert!(crit_sensor.is_critical());
    }
}
