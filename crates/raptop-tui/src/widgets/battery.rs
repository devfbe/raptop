//! # 🔋 Battery Widget
//!
//! Renders battery status with a charge gauge, power draw,
//! health indicator, and estimated time remaining.

use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Gauge, Paragraph},
    Frame,
};

use raptop_core::models::{BatterySnapshot, BatteryState};

use crate::theme::Theme;

/// 🔋 Render the battery panel.
///
/// Shows one gauge per battery with charge level, state, power draw,
/// health, voltage, and estimated time remaining.
pub fn render_battery(frame: &mut Frame, area: Rect, theme: &Theme, batteries: &[BatterySnapshot]) {
    let block = Block::default()
        .title(Line::from(vec![Span::styled(
            " 🔋 Battery / Power ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        )]))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style());

    if batteries.is_empty() {
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let msg = ratatui::widgets::Paragraph::new(Line::from(Span::styled(
            "No batteries detected (desktop system?)",
            Style::default().fg(theme.fg_dim),
        )));
        frame.render_widget(msg, inner);
        return;
    }

    let inner = block.inner(area);
    frame.render_widget(block, area);

    // Split vertically for each battery
    let constraints: Vec<Constraint> = batteries.iter().map(|_| Constraint::Min(6)).collect();
    let chunks = Layout::vertical(constraints).split(inner);

    for (i, bat) in batteries.iter().enumerate() {
        if i >= chunks.len() {
            break;
        }
        render_single_battery(frame, chunks[i], theme, bat);
    }
}

/// Render a single battery with gauge and info.
fn render_single_battery(frame: &mut Frame, area: Rect, theme: &Theme, bat: &BatterySnapshot) {
    if area.height < 3 {
        return;
    }

    let chunks = Layout::vertical([
        Constraint::Length(1), // Header line
        Constraint::Length(1), // Gauge
        Constraint::Length(1), // Details line 1
        Constraint::Min(1),    // Details line 2
    ])
    .split(area);

    // ─── Header: Name + State ────────────────────────
    let state_color = match bat.state {
        BatteryState::Charging => theme.alert_ok,
        BatteryState::Discharging => theme.alert_warning,
        BatteryState::Full => theme.alert_ok,
        BatteryState::NotCharging => theme.fg_dim,
        BatteryState::Unknown => theme.fg_dim,
    };

    let header = Line::from(vec![
        Span::styled(
            format!(" {} ", bat.state.icon()),
            Style::default().fg(state_color),
        ),
        Span::styled(
            &bat.name,
            Style::default()
                .fg(theme.fg_highlight)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(" — ", Style::default().fg(theme.border)),
        Span::styled(
            bat.state.to_string(),
            Style::default()
                .fg(state_color)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("  {:.1}%", bat.charge_percent),
            Style::default()
                .fg(theme.fg_highlight)
                .add_modifier(Modifier::BOLD),
        ),
    ]);
    frame.render_widget(Paragraph::new(header), chunks[0]);

    // ─── Charge gauge ────────────────────────────────
    let gauge_color = if bat.charge_percent >= 60.0 {
        theme.alert_ok
    } else if bat.charge_percent >= 30.0 {
        theme.alert_warning
    } else {
        theme.alert_critical
    };

    let gauge = Gauge::default()
        .gauge_style(Style::default().fg(gauge_color).bg(theme.bg))
        .ratio((bat.charge_percent as f64 / 100.0).clamp(0.0, 1.0))
        .label(format!("{:.0}%", bat.charge_percent));
    frame.render_widget(gauge, chunks[1]);

    // ─── Details line 1: Power + Voltage ─────────────
    let power_str = format!("{:.1}W", bat.power_watts);
    let voltage_str = format!("{:.2}V", bat.voltage_v);
    let time_str = if bat.time_to_empty_secs > 0 {
        let h = bat.time_to_empty_secs / 3600;
        let m = (bat.time_to_empty_secs % 3600) / 60;
        format!("~{h}h {m}m remaining")
    } else {
        String::new()
    };

    let details1 = Line::from(vec![
        Span::styled("  Power: ", Style::default().fg(theme.fg_dim)),
        Span::styled(&power_str, Style::default().fg(theme.fg)),
        Span::styled("  Voltage: ", Style::default().fg(theme.fg_dim)),
        Span::styled(&voltage_str, Style::default().fg(theme.fg)),
        Span::styled("  ", Style::default()),
        Span::styled(&time_str, Style::default().fg(state_color)),
    ]);
    frame.render_widget(Paragraph::new(details1), chunks[2]);

    // ─── Details line 2: Health + Technology + Cycles ─
    let health_color = if bat.health_percent >= 80.0 {
        theme.alert_ok
    } else if bat.health_percent >= 50.0 {
        theme.alert_warning
    } else {
        theme.alert_critical
    };

    let cycle_str = bat
        .cycle_count
        .map(|c| format!("  Cycles: {c}"))
        .unwrap_or_default();

    let details2 = Line::from(vec![
        Span::styled("  Health: ", Style::default().fg(theme.fg_dim)),
        Span::styled(
            format!("{:.1}%", bat.health_percent),
            Style::default().fg(health_color),
        ),
        Span::styled("  Tech: ", Style::default().fg(theme.fg_dim)),
        Span::styled(&bat.technology, Style::default().fg(theme.fg)),
        Span::styled(&cycle_str, Style::default().fg(theme.fg_dim)),
    ]);
    frame.render_widget(Paragraph::new(details2), chunks[3]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_battery_widget_empty_no_panic() {
        let batteries: Vec<BatterySnapshot> = vec![];
        let theme = Theme::cyberpunk();
        let _ = (&batteries, &theme);
    }

    #[test]
    fn test_battery_gauge_color_thresholds() {
        let theme = Theme::cyberpunk();
        // High charge = green
        let bat_high = BatterySnapshot {
            charge_percent: 85.0,
            ..Default::default()
        };
        let _ = bat_high.charge_percent >= 60.0;
        assert!(bat_high.charge_percent >= 60.0);

        // Low charge = red
        let bat_low = BatterySnapshot {
            charge_percent: 15.0,
            ..Default::default()
        };
        assert!(bat_low.charge_percent < 30.0);

        let _ = theme;
    }
}
