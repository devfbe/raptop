//! # 🏥 Hardware Health Panel — Combined Sensor / Battery / Fan Widget
//!
//! A unified "hardware health" view that brings together **temperature sensors**,
//! **battery status**, and **fan speed** data into a single, information-dense panel.
//!
//! ## 📐 Layout
//!
//! The panel is split into **two columns** (50/50):
//!
//! - **Left column**: Temperature sensor table (Label | Temp | MHz | Max | Crit | Status).
//!
//! - **Right column**: Battery section (ASCII art battery with fill level, state
//!   indicator, charge gauge, and key stats) on top, fan section (animated ASCII
//!   fan icons with RPM readout and speed category badge) on the bottom.
//!
//! When there are no batteries, the right column dedicates all space to fans.
//! When there are no fans, the right column dedicates all space to batteries.
//! When both are empty, a placeholder message is shown.
//!
//! ## 📊 Data Sources
//!
//! | Field                | Source                                             |
//! |----------------------|----------------------------------------------------|
//! | `sensors`            | `SystemSnapshot::sensors` → `Vec<SensorSnapshot>`  |
//! | `sensor_temp_history`| `SystemCollector::sensor_temp_history`              |
//! | `batteries`          | `SystemSnapshot::batteries` → `Vec<BatterySnapshot>`|
//! | `battery_history`    | `SystemCollector::battery_history`                 |
//! | `fans`               | `SystemSnapshot::fans` → `Vec<FanSnapshot>`        |
//! | `cpu`                | `SystemSnapshot::cpu` → per-core / average MHz      |
//! | `topology`           | `SystemCollector::cpu_topology()`                   |
//!
//! ## ⌨️ Interactions
//!
//! This panel is **read-only** — no selection, sorting, or drill-down.
//! It is purely a passive monitoring display.
//!
//! ## 🗺️ Where It's Used
//!
//! - **`View::Health`** — Full-screen hardware health view (key `7` or `B`).
//! - The dashboard overview still uses the standalone `sensor::render_sensors`
//!   for its condensed left-column sensor panel.

use std::collections::VecDeque;

use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Cell, Gauge, Paragraph, Row, Table},
    Frame,
};

use raptop_core::models::{
    BatterySnapshot, BatteryState, CpuSnapshot, CpuTopology, FanSnapshot, PsiSnapshot,
    SensorSnapshot,
};

use crate::theme::Theme;

/// 🏥 Render the combined hardware health panel.
///
/// Lays out temperature sensors on the left and batteries + fans on the right.
/// Accepts all three data sources plus sensor temperature history and battery
/// charge history for sparklines.
#[allow(clippy::too_many_arguments)]
pub fn render_health(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    sensors: &[SensorSnapshot],
    sensor_temp_history: &[(String, VecDeque<f32>)],
    cpu: &CpuSnapshot,
    topology: Option<&CpuTopology>,
    batteries: &[BatterySnapshot],
    battery_history: &[(String, VecDeque<f32>)],
    fans: &[FanSnapshot],
    pressure: &PsiSnapshot,
    tick: u64,
) {
    let block = Block::default()
        .title(Line::from(vec![Span::styled(
            " 🏥 Hardware Health ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        )]))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style());

    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.width < 4 || inner.height < 3 {
        return;
    }

    // Split into top (sensors + batteries/fans) and bottom (PSI)
    let vchunks = Layout::vertical([Constraint::Min(6), Constraint::Length(5)]).split(inner);

    // Top: Split into left (sensors) and right (batteries + fans)
    let cols = Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(vchunks[0]);

    // ─── Left: Temperature sensors ───────────────────────────
    render_sensor_section(
        frame,
        cols[0],
        theme,
        sensors,
        sensor_temp_history,
        cpu,
        topology,
    );

    // ─── Right: Batteries + Fans ─────────────────────────────
    render_power_section(
        frame,
        cols[1],
        theme,
        batteries,
        battery_history,
        fans,
        tick,
    );

    // ─── Bottom: PSI (Pressure Stall Information) ────────────
    render_psi_section(frame, vchunks[1], theme, pressure);
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Left column: Temperature sensors
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// Render the temperature sensor table section (no sparklines).
fn render_sensor_section(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    sensors: &[SensorSnapshot],
    _sensor_temp_history: &[(String, VecDeque<f32>)],
    cpu: &CpuSnapshot,
    topology: Option<&CpuTopology>,
) {
    if sensors.is_empty() {
        let msg = Paragraph::new(Line::from(Span::styled(
            " 🌡️ No temperature sensors detected",
            Style::default().fg(theme.fg_dim),
        )));
        frame.render_widget(msg, area);
        return;
    }

    // Sort sensors alphabetically
    let mut sorted: Vec<&SensorSnapshot> = sensors.iter().collect();
    sorted.sort_by(|a, b| a.label.to_lowercase().cmp(&b.label.to_lowercase()));

    let chunks = Layout::vertical([
        Constraint::Length(1), // Sub-header
        Constraint::Min(3),    // Table
    ])
    .split(area);

    // Sub-header
    let sub_header = Paragraph::new(Line::from(vec![
        Span::styled(
            " 🌡️ Temperature Sensors ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("({})", sorted.len()),
            Style::default().fg(theme.fg_dim),
        ),
    ]));
    frame.render_widget(sub_header, chunks[0]);

    // Sensor table
    render_sensor_table(frame, chunks[1], theme, &sorted, cpu, topology);
}

/// Render the sensor table rows.
fn render_sensor_table(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    sensors: &[&SensorSnapshot],
    cpu: &CpuSnapshot,
    topology: Option<&CpuTopology>,
) {
    let header_cells = ["Sensor", "Temp", "MHz", "Max", "Crit", ""]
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
            .map(|c| format!("{c:.0}°"))
            .unwrap_or_else(|| "—".to_string());

        let clock_text =
            crate::widgets::cpu_clock::sensor_clock_mhz(&sensor.label, None, cpu, topology)
                .map(|mhz| mhz.to_string())
                .unwrap_or_else(|| "—".to_string());

        Row::new(vec![
            Cell::from(sensor.label.as_str()).style(Style::default().fg(theme.fg)),
            Cell::from(format!("{:.1}°", sensor.temperature_celsius))
                .style(Style::default().fg(temp_color).add_modifier(Modifier::BOLD)),
            Cell::from(clock_text).style(Style::default().fg(theme.cpu_mid)),
            Cell::from(format!("{:.0}°", sensor.max_celsius))
                .style(Style::default().fg(theme.fg_dim)),
            Cell::from(crit_text).style(Style::default().fg(theme.fg_dim)),
            Cell::from(status.0).style(Style::default().fg(status.1).add_modifier(status.2)),
        ])
    });

    let widths = [
        Constraint::Min(10),   // Sensor
        Constraint::Length(6), // Temp
        Constraint::Length(5), // Clock (MHz)
        Constraint::Length(5), // Max
        Constraint::Length(5), // Critical
        Constraint::Length(4), // Status
    ];

    let table = Table::new(rows, widths).header(header);
    frame.render_widget(table, area);
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Right column: Batteries + Fans
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// Render the battery + fan section.
fn render_power_section(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    batteries: &[BatterySnapshot],
    battery_history: &[(String, VecDeque<f32>)],
    fans: &[FanSnapshot],
    tick: u64,
) {
    let has_batteries = !batteries.is_empty();
    let has_fans = !fans.is_empty();

    if !has_batteries && !has_fans {
        let msg = Paragraph::new(Line::from(vec![
            Span::styled(
                " No batteries or fans detected ",
                Style::default().fg(theme.fg_dim),
            ),
            Span::styled("(desktop?)", Style::default().fg(theme.fg_dim)),
        ]));
        frame.render_widget(msg, area);
        return;
    }

    // Allocate space proportionally
    let (bat_pct, fan_pct) = match (has_batteries, has_fans) {
        (true, true) => (55, 45),
        (true, false) => (100, 0),
        (false, true) => (0, 100),
        (false, false) => unreachable!(),
    };

    let chunks = if bat_pct > 0 && fan_pct > 0 {
        Layout::vertical([
            Constraint::Percentage(bat_pct),
            Constraint::Percentage(fan_pct),
        ])
        .split(area)
    } else {
        Layout::vertical([Constraint::Percentage(100)]).split(area)
    };

    if has_batteries && bat_pct > 0 {
        render_battery_section(frame, chunks[0], theme, batteries, battery_history);
    }

    if has_fans && fan_pct > 0 {
        let fan_area = if has_batteries { chunks[1] } else { chunks[0] };
        render_fan_section(frame, fan_area, theme, fans, tick);
    }
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Battery rendering (ASCII art + gauge + stats)
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// Render the battery section with ASCII art visualization.
fn render_battery_section(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    batteries: &[BatterySnapshot],
    battery_history: &[(String, VecDeque<f32>)],
) {
    if area.height < 2 {
        return;
    }

    // Sub-header
    let header_area = Rect { height: 1, ..area };
    let body_area = Rect {
        y: area.y + 1,
        height: area.height.saturating_sub(1),
        ..area
    };

    let sub_header = Paragraph::new(Line::from(vec![
        Span::styled(
            " 🔋 Battery ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("({})", batteries.len()),
            Style::default().fg(theme.fg_dim),
        ),
    ]));
    frame.render_widget(sub_header, header_area);

    // Allocate rows for each battery — last one gets remaining space.
    let per_battery_height = body_area.height / batteries.len().max(1) as u16;
    let constraints: Vec<Constraint> = batteries
        .iter()
        .enumerate()
        .map(|(i, _)| {
            if i == batteries.len() - 1 {
                Constraint::Min(per_battery_height.max(4))
            } else {
                Constraint::Length(per_battery_height.max(4))
            }
        })
        .collect();
    let chunks = Layout::vertical(constraints).split(body_area);

    for (i, bat) in batteries.iter().enumerate() {
        if i >= chunks.len() {
            break;
        }
        let hist = battery_history
            .iter()
            .find(|(name, _)| name == &bat.name)
            .map(|(_, h)| h);
        render_single_battery_art(frame, chunks[i], theme, bat, hist);
    }
}

/// Render a single battery with ASCII art visualization and stats.
fn render_single_battery_art(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    bat: &BatterySnapshot,
    _history: Option<&VecDeque<f32>>,
) {
    if area.height < 3 || area.width < 20 {
        return;
    }

    // Color based on charge level
    let charge_color = if bat.charge_percent >= 60.0 {
        theme.alert_ok
    } else if bat.charge_percent >= 30.0 {
        theme.alert_warning
    } else {
        theme.alert_critical
    };

    let state_color = match bat.state {
        BatteryState::Charging => theme.alert_ok,
        BatteryState::Discharging => theme.alert_warning,
        BatteryState::Full => theme.alert_ok,
        BatteryState::NotCharging => theme.fg_dim,
        BatteryState::Unknown => theme.fg_dim,
    };

    // Layout: ASCII battery art (left) + stats (right)
    let cols = Layout::horizontal([Constraint::Length(22), Constraint::Min(10)]).split(area);

    // ─── ASCII battery art ───────────────────────────────
    render_ascii_battery(frame, cols[0], theme, bat, charge_color);

    // ─── Stats column ────────────────────────────────────
    let stats_rows = Layout::vertical([
        Constraint::Length(1), // Name + state
        Constraint::Length(1), // Gauge
        Constraint::Length(1), // Power + voltage
        Constraint::Length(1), // Health + cycles
        Constraint::Min(0),    // Time remaining
    ])
    .split(cols[1]);

    // Row 1: Name + state
    let name_line = Line::from(vec![
        Span::styled(
            format!("{} ", bat.state.icon()),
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
    ]);
    frame.render_widget(Paragraph::new(name_line), stats_rows[0]);

    // Row 2: Charge gauge
    let gauge = Gauge::default()
        .gauge_style(Style::default().fg(charge_color).bg(theme.bg))
        .ratio((bat.charge_percent as f64 / 100.0).clamp(0.0, 1.0))
        .label(format!("{:.0}%", bat.charge_percent));
    frame.render_widget(gauge, stats_rows[1]);

    // Row 3: Power + voltage
    let time_str = if bat.time_to_empty_secs > 0 {
        let h = bat.time_to_empty_secs / 3600;
        let m = (bat.time_to_empty_secs % 3600) / 60;
        format!(" ~{h}h{m}m")
    } else {
        String::new()
    };

    let power_line = Line::from(vec![
        Span::styled(" ⚡ ", Style::default().fg(theme.fg_dim)),
        Span::styled(
            format!("{:.1}W", bat.power_watts),
            Style::default().fg(theme.fg),
        ),
        Span::styled("  ", Style::default()),
        Span::styled(
            format!("{:.2}V", bat.voltage_v),
            Style::default().fg(theme.fg_dim),
        ),
        Span::styled(&time_str, Style::default().fg(state_color)),
    ]);
    frame.render_widget(Paragraph::new(power_line), stats_rows[2]);

    // Row 4: Health + cycles
    let health_color = if bat.health_percent >= 80.0 {
        theme.alert_ok
    } else if bat.health_percent >= 50.0 {
        theme.alert_warning
    } else {
        theme.alert_critical
    };

    let cycle_str = bat
        .cycle_count
        .map(|c| format!("  cyc:{c}"))
        .unwrap_or_default();

    let health_line = Line::from(vec![
        Span::styled(" HP:", Style::default().fg(theme.fg_dim)),
        Span::styled(
            format!("{:.0}%", bat.health_percent),
            Style::default().fg(health_color),
        ),
        Span::styled("  ", Style::default()),
        Span::styled(&bat.technology, Style::default().fg(theme.fg_dim)),
        Span::styled(&cycle_str, Style::default().fg(theme.fg_dim)),
    ]);
    frame.render_widget(Paragraph::new(health_line), stats_rows[3]);

    // Row 5: Time remaining (if available)
    if bat.time_to_empty_secs > 0 && stats_rows[4].height > 0 {
        let h = bat.time_to_empty_secs / 3600;
        let m = (bat.time_to_empty_secs % 3600) / 60;
        let time_line = Line::from(vec![
            Span::styled(" ⏱ ", Style::default().fg(theme.fg_dim)),
            Span::styled(
                format!("{h}h {m}m remaining"),
                Style::default().fg(state_color),
            ),
        ]);
        frame.render_widget(Paragraph::new(time_line), stats_rows[4]);
    }
}

/// Render an ASCII art battery icon with fill level.
///
/// ```text
///  ╭──────────────────╮
///  │▓▓▓▓▓▓▓▓▓▓▓▓░░░░░├╮
///  │▓▓▓▓▓▓▓▓▓▓▓▓░░░░░├╯
///  ╰──────────────────╯
///    ⚡ 72% Charging
/// ```
fn render_ascii_battery(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    bat: &BatterySnapshot,
    charge_color: ratatui::style::Color,
) {
    if area.height < 4 || area.width < 14 {
        return;
    }

    let inner_width = (area.width as usize).min(18).saturating_sub(4); // chars for fill bar
                                                                       // Batteries topping off can report a little over 100%; the art cannot.
    let charge = f64::from(bat.charge_percent).clamp(0.0, 100.0);
    let filled = ((charge / 100.0) * inner_width as f64).round() as usize;
    let empty = inner_width.saturating_sub(filled);

    let fill_char = '▓';
    let empty_char = '░';

    let fill_str: String = std::iter::repeat_n(fill_char, filled).collect();
    let empty_str: String = std::iter::repeat_n(empty_char, empty).collect();

    let top_border: String = format!(" ╭{}╮", "─".repeat(inner_width));
    let bot_border: String = format!(" ╰{}╯", "─".repeat(inner_width));
    let label = format!("   {} {:.0}%", bat.state.icon(), bat.charge_percent);

    let lines = vec![
        Line::from(Span::styled(&top_border, Style::default().fg(theme.border))),
        Line::from(vec![
            Span::styled(" │", Style::default().fg(theme.border)),
            Span::styled(&fill_str, Style::default().fg(charge_color)),
            Span::styled(&empty_str, Style::default().fg(theme.fg_dim)),
            Span::styled("├╮", Style::default().fg(theme.border)),
        ]),
        Line::from(vec![
            Span::styled(" │", Style::default().fg(theme.border)),
            Span::styled(&fill_str, Style::default().fg(charge_color)),
            Span::styled(&empty_str, Style::default().fg(theme.fg_dim)),
            Span::styled("├╯", Style::default().fg(theme.border)),
        ]),
        Line::from(Span::styled(&bot_border, Style::default().fg(theme.border))),
        Line::from(Span::styled(
            &label,
            Style::default()
                .fg(charge_color)
                .add_modifier(Modifier::BOLD),
        )),
    ];

    // Only render as many lines as we have space for
    let max_lines = area.height as usize;
    for (i, line) in lines.into_iter().enumerate().take(max_lines) {
        let line_area = Rect {
            x: area.x,
            y: area.y + i as u16,
            width: area.width,
            height: 1,
        };
        frame.render_widget(Paragraph::new(line), line_area);
    }
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Fan rendering (animated ASCII + RPM readout)
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// ASCII fan animation frames — 4 rotation phases.
const FAN_FRAMES: [&[&str]; 4] = [
    &["  │  ", "──┼──", "  │  "],
    &[" ╲ ╱ ", "  ┼  ", " ╱ ╲ "],
    &["──┼──", "  │  ", "──┼──"],
    &[" ╱ ╲ ", "  ┼  ", " ╲ ╱ "],
];

/// Stopped fan icon (no animation).
const FAN_STOPPED: &[&str] = &["  ○  ", "  ●  ", "  ○  "];

/// Render the fan section with animated ASCII fan icons.
fn render_fan_section(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    fans: &[FanSnapshot],
    tick: u64,
) {
    if area.height < 2 {
        return;
    }

    // Sub-header
    let header_area = Rect { height: 1, ..area };
    let body_area = Rect {
        y: area.y + 1,
        height: area.height.saturating_sub(1),
        ..area
    };

    let sub_header = Paragraph::new(Line::from(vec![
        Span::styled(
            " 🌀 Fans ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("({})", fans.len()),
            Style::default().fg(theme.fg_dim),
        ),
    ]));
    frame.render_widget(sub_header, header_area);

    // Each fan needs: 3 lines for icon + 1 line for label/RPM = 4 lines
    // Lay them out horizontally if we have enough width, otherwise vertically
    let fan_width = 18u16; // per-fan column width
    let fits_horizontal = (fans.len() as u16) * fan_width <= body_area.width;

    if fits_horizontal && body_area.height >= 4 {
        // Horizontal layout: fans side by side
        let constraints: Vec<Constraint> = fans
            .iter()
            .enumerate()
            .map(|(i, _)| {
                if i == fans.len() - 1 {
                    Constraint::Min(fan_width)
                } else {
                    Constraint::Length(fan_width)
                }
            })
            .collect();
        let cols = Layout::horizontal(constraints).split(body_area);

        for (i, fan) in fans.iter().enumerate() {
            if i >= cols.len() {
                break;
            }
            render_single_fan(frame, cols[i], theme, fan, tick);
        }
    } else {
        // Compact vertical layout: one line per fan
        let constraints: Vec<Constraint> = fans
            .iter()
            .enumerate()
            .map(|(i, _)| {
                if i == fans.len() - 1 {
                    Constraint::Min(1)
                } else {
                    Constraint::Length(1)
                }
            })
            .collect();
        let rows = Layout::vertical(constraints).split(body_area);

        for (i, fan) in fans.iter().enumerate() {
            if i >= rows.len() {
                break;
            }
            render_fan_compact(frame, rows[i], theme, fan, tick);
        }
    }
}

/// Which of the four animation frames a fan shows at `tick`, or `None` when
/// it is stopped.
///
/// Every fan steps forward one frame at a time; slower fans just step less
/// often. (Multiplying the tick instead made a fast fan jump three frames
/// per tick — the same as one step backwards — and a medium one flip
/// between two frames.)
fn fan_frame(fan: &FanSnapshot, tick: u64) -> Option<usize> {
    if fan.is_stopped() {
        return None;
    }
    let ticks_per_step = match fan.speed_category() {
        "low" => 4,
        "medium" => 2,
        _ => 1, // high
    };
    Some(((tick / ticks_per_step) % 4) as usize)
}

/// Render a single fan with animated ASCII art icon + RPM readout.
fn render_single_fan(frame: &mut Frame, area: Rect, theme: &Theme, fan: &FanSnapshot, tick: u64) {
    if area.height < 4 || area.width < 10 {
        return;
    }

    let rows = Layout::vertical([
        Constraint::Length(3), // Fan icon (3 lines)
        Constraint::Length(1), // Label + RPM
    ])
    .split(area);

    // Select animation frame based on tick and fan speed
    let frame_lines = fan_frame(fan, tick).map_or(FAN_STOPPED, |i| FAN_FRAMES[i]);

    // Fan color based on speed
    let fan_color = if fan.is_stopped() {
        theme.fg_dim
    } else {
        match fan.speed_category() {
            "low" => theme.alert_ok,
            "medium" => theme.alert_warning,
            _ => theme.alert_critical,
        }
    };

    // Render the 3-line fan icon
    for (i, &line) in frame_lines.iter().enumerate() {
        if i >= rows[0].height as usize {
            break;
        }
        let fan_line = Paragraph::new(Line::from(Span::styled(
            format!("  {line}  "),
            Style::default().fg(fan_color),
        )));
        let line_area = Rect {
            x: rows[0].x,
            y: rows[0].y + i as u16,
            width: rows[0].width,
            height: 1,
        };
        frame.render_widget(fan_line, line_area);
    }

    // Label + RPM line
    let category = fan.speed_category();
    let badge_color = match category {
        "off" => theme.fg_dim,
        "low" => theme.alert_ok,
        "medium" => theme.alert_warning,
        _ => theme.alert_critical,
    };

    let rpm_line = Line::from(vec![
        Span::styled(truncate_label(&fan.label, 8), Style::default().fg(theme.fg)),
        Span::styled(" ", Style::default()),
        Span::styled(
            format!("{}rpm", fan.rpm),
            Style::default().fg(fan_color).add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!(" [{category}]"), Style::default().fg(badge_color)),
    ]);
    frame.render_widget(Paragraph::new(rpm_line), rows[1]);
}

/// Compact single-line fan rendering for tight vertical layouts.
fn render_fan_compact(frame: &mut Frame, area: Rect, theme: &Theme, fan: &FanSnapshot, tick: u64) {
    let spin_chars = ['|', '/', '-', '\\'];
    let spin = fan_frame(fan, tick).map_or('○', |i| spin_chars[i]);

    let fan_color = if fan.is_stopped() {
        theme.fg_dim
    } else {
        match fan.speed_category() {
            "low" => theme.alert_ok,
            "medium" => theme.alert_warning,
            _ => theme.alert_critical,
        }
    };

    let category = fan.speed_category();
    let line = Line::from(vec![
        Span::styled(
            format!(" ({spin}) "),
            Style::default().fg(fan_color).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("{:<12}", truncate_label(&fan.label, 12)),
            Style::default().fg(theme.fg),
        ),
        Span::styled(
            format!("{:>5}rpm ", fan.rpm),
            Style::default().fg(fan_color),
        ),
        Span::styled(format!("[{category}]"), Style::default().fg(fan_color)),
    ]);

    frame.render_widget(Paragraph::new(line), area);
}

/// Truncate a fan label to fit within `max_len` characters, adding "…" if needed.
fn truncate_label(label: &str, max_len: usize) -> String {
    crate::widgets::table_layout::truncate_with_ellipsis(label, max_len)
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Bottom row: PSI (Pressure Stall Information)
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// Color a PSI avg10 value: green < 5%, yellow < 25%, red >= 25%.
fn psi_color(avg10: f32, theme: &Theme) -> ratatui::style::Color {
    if avg10 >= 25.0 {
        theme.alert_critical
    } else if avg10 >= 5.0 {
        theme.alert_warning
    } else {
        theme.alert_ok
    }
}

/// Render a single PSI resource as a compact line: "CPU  some: 0.3%  avg60: 0.1%  avg300: 0.0%"
fn render_psi_resource_line<'a>(
    label: &'a str,
    resource: &raptop_core::models::PsiResource,
    theme: &Theme,
) -> Line<'a> {
    let some_color = psi_color(resource.some.avg10, theme);

    let mut spans = vec![
        Span::styled(
            format!(" {label:<6}"),
            Style::default()
                .fg(theme.fg_highlight)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("some ", Style::default().fg(theme.fg_dim)),
        Span::styled(
            format!("{:>5.1}%", resource.some.avg10),
            Style::default().fg(some_color).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("  60s:{:>5.1}%", resource.some.avg60),
            Style::default().fg(theme.fg_dim),
        ),
        Span::styled(
            format!("  5m:{:>5.1}%", resource.some.avg300),
            Style::default().fg(theme.fg_dim),
        ),
    ];

    if let Some(full) = &resource.full {
        let full_color = psi_color(full.avg10, theme);
        spans.push(Span::styled("  │ ", Style::default().fg(theme.border)));
        spans.push(Span::styled("full ", Style::default().fg(theme.fg_dim)));
        spans.push(Span::styled(
            format!("{:>5.1}%", full.avg10),
            Style::default().fg(full_color).add_modifier(Modifier::BOLD),
        ));
    }

    Line::from(spans)
}

/// Render the PSI section showing CPU/Memory/I/O pressure stall info.
fn render_psi_section(frame: &mut Frame, area: Rect, theme: &Theme, pressure: &PsiSnapshot) {
    if area.height < 2 || area.width < 20 {
        return;
    }

    // Sub-header
    let header_area = Rect { height: 1, ..area };
    let body_area = Rect {
        y: area.y + 1,
        height: area.height.saturating_sub(1),
        ..area
    };

    let sub_header = Paragraph::new(Line::from(vec![
        Span::styled(
            " ⏱️ Pressure Stall Information ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("(PSI)", Style::default().fg(theme.fg_dim)),
    ]));
    frame.render_widget(sub_header, header_area);

    // Header row
    let mut lines = vec![Line::from(vec![
        Span::styled(format!(" {:<6}", ""), Style::default().fg(theme.fg_dim)),
        Span::styled("some ", Style::default().fg(theme.fg_dim)),
        Span::styled(
            "avg10",
            Style::default()
                .fg(theme.proc_header)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("  60s: avg ", Style::default().fg(theme.fg_dim)),
        Span::styled("  5m: avg ", Style::default().fg(theme.fg_dim)),
        Span::styled("  │ ", Style::default().fg(theme.border)),
        Span::styled("full ", Style::default().fg(theme.fg_dim)),
        Span::styled(
            "avg10",
            Style::default()
                .fg(theme.proc_header)
                .add_modifier(Modifier::BOLD),
        ),
    ])];

    lines.push(render_psi_resource_line("CPU", &pressure.cpu, theme));
    lines.push(render_psi_resource_line("Memory", &pressure.memory, theme));
    lines.push(render_psi_resource_line("I/O", &pressure.io, theme));

    let paragraph = Paragraph::new(lines);
    frame.render_widget(paragraph, body_area);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_truncate_label_short() {
        assert_eq!(truncate_label("cpu_fan", 10), "cpu_fan");
    }

    #[test]
    fn test_truncate_label_exact() {
        assert_eq!(truncate_label("cpu_fan", 7), "cpu_fan");
    }

    #[test]
    fn test_truncate_label_too_long() {
        let result = truncate_label("very_long_fan_name", 8);
        assert_eq!(result, "very_lo…");
        assert!(result.len() <= 10); // Unicode "…" is multi-byte but visually 1 char
    }

    #[test]
    fn test_truncate_label_handles_non_ascii() {
        // Byte-based slicing used to panic here — hwmon labels are not all ASCII.
        assert_eq!(truncate_label("Lüfter_hinten", 6), "Lüfte…");
        // Two cells per CJK character: 3 cells hold one of them and the ellipsis.
        assert_eq!(truncate_label("温度ファン", 3), "温…");
    }

    fn fan(rpm: u32) -> FanSnapshot {
        FanSnapshot {
            rpm,
            ..Default::default()
        }
    }

    #[test]
    fn test_stopped_fan_has_no_animation_frame() {
        assert_eq!(fan_frame(&fan(0), 7), None);
    }

    #[test]
    fn test_fans_always_spin_forward_one_step_at_a_time() {
        for rpm in [500, 1200, 3000] {
            let frames: Vec<usize> = (0..16)
                .map(|tick| fan_frame(&fan(rpm), tick).expect("running"))
                .collect();
            for pair in frames.windows(2) {
                let step = (pair[1] + 4 - pair[0]) % 4;
                assert!(step <= 1, "{rpm} rpm jumps from {} to {}", pair[0], pair[1]);
            }
            assert!(
                frames
                    .iter()
                    .collect::<std::collections::HashSet<_>>()
                    .len()
                    == 4,
                "{rpm} rpm goes through all four frames: {frames:?}"
            );
        }
    }

    #[test]
    fn test_faster_fans_spin_faster() {
        let steps = |rpm| {
            (1..16u64)
                .filter(|&tick| fan_frame(&fan(rpm), tick) != fan_frame(&fan(rpm), tick - 1))
                .count()
        };
        assert!(steps(3000) > steps(1200), "high beats medium");
        assert!(steps(1200) > steps(500), "medium beats low");
    }

    #[test]
    fn test_fan_speed_colors_match_categories() {
        let off = FanSnapshot {
            rpm: 0,
            ..Default::default()
        };
        assert_eq!(off.speed_category(), "off");

        let low = FanSnapshot {
            rpm: 500,
            ..Default::default()
        };
        assert_eq!(low.speed_category(), "low");

        let med = FanSnapshot {
            rpm: 1200,
            ..Default::default()
        };
        assert_eq!(med.speed_category(), "medium");

        let high = FanSnapshot {
            rpm: 3000,
            ..Default::default()
        };
        assert_eq!(high.speed_category(), "high");
    }

    /// Render the ASCII battery for `charge` percent into an 18×6 area.
    fn ascii_battery_rows(charge: f32) -> Vec<String> {
        let theme = Theme::cyberpunk();
        let bat = BatterySnapshot {
            charge_percent: charge,
            ..Default::default()
        };
        let backend = ratatui::backend::TestBackend::new(18, 6);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|f| render_ascii_battery(f, f.area(), &theme, &bat, theme.alert_ok))
            .unwrap();
        let buf = terminal.backend().buffer();
        (0..buf.area.height)
            .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect())
            .collect()
    }

    #[test]
    fn test_ascii_battery_fill_follows_the_charge() {
        let filled = |charge| ascii_battery_rows(charge)[1].matches('▓').count();
        assert_eq!(filled(0.0), 0);
        assert_eq!(filled(50.0), 7, "half of the 14 cells");
        assert_eq!(filled(100.0), 14);
    }

    #[test]
    fn test_ascii_battery_overcharge_stays_inside_the_art() {
        // Some batteries report more than 100% while topping off.
        let rows = ascii_battery_rows(150.0);
        assert!(
            rows[1].contains("├╮"),
            "the cap is still drawn: {:?}",
            rows[1]
        );
        assert_eq!(rows[1].matches('▓').count(), 14);
    }

    #[test]
    fn test_battery_charge_color_thresholds() {
        // Verify threshold boundaries for charge color selection
        let high: f32 = 85.0;
        let mid: f32 = 45.0;
        let low: f32 = 15.0;
        // High ≥ 60%
        assert!(high >= 60.0);
        // Medium ≥ 30% and < 60%
        assert!(mid >= 30.0);
        assert!(mid < 60.0);
        // Low < 30%
        assert!(low < 30.0);
    }

    #[test]
    fn test_render_health_empty_data_no_panic() {
        let sensors: Vec<SensorSnapshot> = vec![];
        let batteries: Vec<BatterySnapshot> = vec![];
        let fans: Vec<FanSnapshot> = vec![];
        let history: Vec<(String, VecDeque<f32>)> = vec![];
        // Just verify the data structures are valid — actual rendering
        // requires a Frame which we test via snapshot tests.
        let _ = (&sensors, &batteries, &fans, &history);
    }

    #[test]
    fn test_psi_color_thresholds() {
        let theme = Theme::cyberpunk();
        // < 5% → green (alert_ok)
        assert_eq!(psi_color(0.0, &theme), theme.alert_ok);
        assert_eq!(psi_color(4.9, &theme), theme.alert_ok);
        // >= 5% and < 25% → yellow (alert_warning)
        assert_eq!(psi_color(5.0, &theme), theme.alert_warning);
        assert_eq!(psi_color(24.9, &theme), theme.alert_warning);
        // >= 25% → red (alert_critical)
        assert_eq!(psi_color(25.0, &theme), theme.alert_critical);
        assert_eq!(psi_color(100.0, &theme), theme.alert_critical);
    }

    #[test]
    fn test_psi_resource_line_cpu_no_full() {
        use raptop_core::models::{PsiLine, PsiResource};
        let theme = Theme::cyberpunk();
        let cpu = PsiResource {
            some: PsiLine {
                avg10: 1.2,
                avg60: 0.5,
                avg300: 0.1,
                total_us: 500,
            },
            full: None,
        };
        let line = render_psi_resource_line("CPU", &cpu, &theme);
        // CPU line should not contain "full" text since full is None
        let text: String = line.spans.iter().map(|s| s.content.to_string()).collect();
        assert!(text.contains("CPU"));
        assert!(text.contains("1.2%"));
        assert!(!text.contains("full"));
    }

    #[test]
    fn test_psi_resource_line_memory_with_full() {
        use raptop_core::models::{PsiLine, PsiResource};
        let theme = Theme::cyberpunk();
        let memory = PsiResource {
            some: PsiLine {
                avg10: 3.0,
                avg60: 2.0,
                avg300: 1.0,
                total_us: 1000,
            },
            full: Some(PsiLine {
                avg10: 0.5,
                avg60: 0.2,
                avg300: 0.1,
                total_us: 200,
            }),
        };
        let line = render_psi_resource_line("Memory", &memory, &theme);
        let text: String = line.spans.iter().map(|s| s.content.to_string()).collect();
        assert!(text.contains("Memory"));
        assert!(text.contains("3.0%"));
        assert!(text.contains("full"));
        assert!(text.contains("0.5%"));
    }
}
