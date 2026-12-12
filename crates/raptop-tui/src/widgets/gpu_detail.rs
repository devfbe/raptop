//! # 🎮 GPU View — every reading of every GPU, with charts
//!
//! ## What it does
//!
//! One bordered panel per GPU — side by side when the terminal is wide
//! enough, else stacked. Each panel has braille charts of the GPU's recent
//! readings at the top, then its readings in groups, and the processes
//! using it where the driver reports them:
//!
//! ```text
//! ╭ 🎮 NVIDIA GeForce RTX 2080 SUPER  card0 · nvidia ─────────────╮
//! │┌ Load 87% ─────┐┌ VRAM 37% ─────┐┌ Temp 71°C ───┐┌ Power 212 W┐│
//! ││     ⡠⠤⠒⠒⠒⠒⠒⠒⠒││⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀││   ⣀⡠⠤⠤⠔⠒⠒⠒⠒││ ⢀⡠⠤⠒⠒⠒⠒⠒││
//! │└───────────────┘└───────────────┘└──────────────┘└────────────┘│
//! │Load                                                            │
//! │  GPU                87.0%                                      │
//! │…                                                               │
//! ```
//!
//! Charts: Load, VRAM, Temp, Power, Clock — those the GPU reports now or
//! did within the history. Groups: Load, Memory, Clocks, Power & thermal,
//! PCIe, Throttle, Driver. A value the GPU does not report shows `—`. A GPU
//! powered down by runtime PM keeps its panel, titled `💤 asleep`; its
//! charts show a gap for the time it slept.
//!
//! ## Data source
//!
//! Consumes [`GpuSnapshot`] from `raptop-core` and each GPU's samples from
//! [`History::gpu`]. The PCIe throughput is only collected while this view
//! is open.
//!
//! ## Interactions
//!
//! `↑`/`↓` (`k`/`j`) scroll the readings of every panel, `Home` / `End`
//! (`G`) jump to the top or the end; the charts stay in place. Read-only
//! otherwise.

use std::collections::VecDeque;

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    symbols,
    text::{Line, Span},
    widgets::{Axis, Block, BorderType, Borders, Chart, Dataset, GraphType, Paragraph},
};

use raptop_core::history::{GpuSample, History};
use raptop_core::models::{GpuProcessKind, GpuSnapshot, GpuTemperatureSource, GpuThrottle};

use crate::theme::{Theme, format_bytes, format_bytes_rate};

/// Width of the value labels (`Memory controller  `).
const LABEL_WIDTH: usize = 19;

/// Shown for a value the GPU does not report.
const MISSING: &str = "—";

/// Narrowest a GPU's panel gets before the panels stack.
const MIN_PANEL_WIDTH: u16 = 60;

/// Height of the chart row, borders included.
const CHART_HEIGHT: u16 = 6;

/// Narrowest a chart gets; charts that do not fit are left out.
const MIN_CHART_WIDTH: u16 = 16;

/// Text rows a panel keeps below its charts before it drops them.
const MIN_TEXT_ROWS: u16 = 4;

/// One chart of a GPU's panel.
#[derive(Debug, Clone)]
struct ChartSpec {
    /// `Load`, `VRAM`, …
    label: &'static str,
    /// Line colour.
    color: Color,
    /// The plotted reading of a sample.
    value: fn(&GpuSample) -> Option<f32>,
    /// Top of the y axis.
    max: f64,
    /// The current value for the title (`87%`).
    current: Option<String>,
}

/// How many panel columns `count` GPUs get in `width` columns.
fn columns(count: usize, width: u16) -> usize {
    let fit = usize::from(width / MIN_PANEL_WIDTH).max(1);
    count.clamp(1, fit)
}

/// The charts of `gpu`'s panel: a reading it reports now or did within
/// `samples`.
fn charts(gpu: &GpuSnapshot, samples: &VecDeque<GpuSample>) -> Vec<ChartSpec> {
    let now = GpuSample::of(gpu);
    let seen = |value: fn(&GpuSample) -> Option<f32>| {
        value(&now).is_some() || samples.iter().any(|sample| value(sample).is_some())
    };
    let peak = |value: fn(&GpuSample) -> Option<f32>| {
        samples
            .iter()
            .chain(std::iter::once(&now))
            .filter_map(value)
            .fold(0.0_f64, |peak, reading| peak.max(f64::from(reading)))
    };
    let percent = |value: Option<f32>| value.map(|value| format!("{value:.0}%"));

    let mut specs = Vec::with_capacity(5);
    let mut add = |label, color, value: fn(&GpuSample) -> Option<f32>, max, current| {
        if seen(value) {
            specs.push(ChartSpec {
                label,
                color,
                value,
                max,
                current,
            });
        }
    };
    add(
        "Load",
        Color::Rgb(0, 255, 170),
        |sample| sample.busy,
        100.0,
        percent(now.busy),
    );
    add(
        "VRAM",
        Color::Rgb(120, 170, 255),
        |sample| sample.vram_percent,
        100.0,
        percent(now.vram_percent),
    );
    add(
        "Temp",
        Color::Rgb(255, 170, 60),
        |sample| sample.temperature,
        peak(|sample| sample.temperature).max(100.0),
        now.temperature.map(|celsius| format!("{celsius:.0}°C")),
    );
    add(
        "Power",
        Color::Rgb(255, 90, 140),
        |sample| sample.power_watts,
        gpu.power_limit_watts
            .map(f64::from)
            .unwrap_or(0.0)
            .max(peak(|sample| sample.power_watts))
            .max(1.0),
        now.power_watts.map(|watts| format!("{watts:.0} W")),
    );
    add(
        "Clock",
        Color::Rgb(190, 130, 255),
        |sample| sample.graphics_mhz,
        gpu.graphics_max_mhz
            .map(f64::from)
            .unwrap_or(0.0)
            .max(peak(|sample| sample.graphics_mhz))
            .max(1.0),
        now.graphics_mhz.map(|mhz| format!("{mhz:.0} MHz")),
    );
    specs
}

/// The newest `max_points` samples' `value` as chart points on an x axis
/// of `0..max_points`, the newest at the right edge, split into runs at
/// gaps (a sleeping GPU), so no line is drawn across them.
fn runs(
    samples: &VecDeque<GpuSample>,
    value: fn(&GpuSample) -> Option<f32>,
    max_points: usize,
) -> Vec<Vec<(f64, f64)>> {
    let skip = samples.len().saturating_sub(max_points);
    let offset = max_points.saturating_sub(samples.len());
    let mut runs = Vec::new();
    let mut run = Vec::new();
    for (index, sample) in samples.iter().skip(skip).enumerate() {
        match value(sample) {
            Some(reading) => run.push(((offset + index) as f64, f64::from(reading))),
            None if !run.is_empty() => runs.push(std::mem::take(&mut run)),
            None => {}
        }
    }
    if !run.is_empty() {
        runs.push(run);
    }
    runs
}

/// A GPU's panel, laid out.
struct PanelLayout {
    /// The whole panel, borders included.
    area: Rect,
    /// The chart row, if there is room for it.
    charts: Option<Rect>,
    /// The readings below the charts.
    text: Rect,
}

/// Lay out one panel per GPU in `area`.
fn layout(area: Rect, gpus: &[GpuSnapshot], has_charts: &[bool]) -> Vec<PanelLayout> {
    let columns = columns(gpus.len(), area.width);
    let rows = gpus.len().div_ceil(columns);
    let row_areas = Layout::vertical(vec![Constraint::Ratio(1, rows as u32); rows]).split(area);
    let mut panels = Vec::with_capacity(gpus.len());
    for (row, row_area) in row_areas.iter().enumerate() {
        let in_row = (gpus.len() - row * columns).min(columns);
        let cells = Layout::horizontal(vec![Constraint::Ratio(1, columns as u32); columns])
            .split(*row_area);
        for (column, cell) in cells.iter().take(in_row).enumerate() {
            let inner = Block::default().borders(Borders::ALL).inner(*cell);
            let with_charts = has_charts[row * columns + column]
                && inner.height >= CHART_HEIGHT + MIN_TEXT_ROWS
                && inner.width >= MIN_CHART_WIDTH;
            let (charts, text) = if with_charts {
                let [charts, text] =
                    Layout::vertical([Constraint::Length(CHART_HEIGHT), Constraint::Min(0)])
                        .areas(inner);
                (Some(charts), text)
            } else {
                (None, inner)
            };
            panels.push(PanelLayout {
                area: *cell,
                charts,
                text,
            });
        }
    }
    panels
}

/// 🎮 Render the GPU view into `area`: one panel per GPU, with the charts
/// of its samples in `history`, the readings scrolled down by `scroll`
/// lines. `scroll` is clamped so no panel scrolls past its last line.
pub fn render_gpu_detail(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    gpus: &[GpuSnapshot],
    history: &History,
    scroll: &mut u16,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    if gpus.is_empty() {
        let block = Block::default()
            .title(Span::styled(
                " 🎮 GPUs ",
                Style::default()
                    .fg(theme.title)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(theme.border_style());
        let inner = block.inner(area);
        frame.render_widget(block, area);
        frame.render_widget(
            Paragraph::new(dim(
                theme,
                "No GPU found (Intel i915/xe, AMD amdgpu or NVIDIA).",
            )),
            inner,
        );
        return;
    }

    let empty = VecDeque::new();
    let samples: Vec<&VecDeque<GpuSample>> = gpus
        .iter()
        .map(|gpu| history.gpu(gpu.history_key()).unwrap_or(&empty))
        .collect();
    let specs: Vec<Vec<ChartSpec>> = gpus
        .iter()
        .zip(&samples)
        .map(|(gpu, samples)| charts(gpu, samples))
        .collect();
    let has_charts: Vec<bool> = specs.iter().map(|specs| !specs.is_empty()).collect();
    let panels = layout(area, gpus, &has_charts);
    let bodies: Vec<Vec<Line<'static>>> = gpus.iter().map(|gpu| body_lines(theme, gpu)).collect();

    let max_scroll = panels
        .iter()
        .zip(&bodies)
        .map(|(panel, body)| body.len().saturating_sub(usize::from(panel.text.height)))
        .max()
        .unwrap_or(0);
    *scroll = (*scroll).min(u16::try_from(max_scroll).unwrap_or(u16::MAX));

    for (index, panel) in panels.iter().enumerate() {
        let block = Block::default()
            .title(heading(theme, &gpus[index]))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(theme.border_style());
        frame.render_widget(block, panel.area);
        if let Some(chart_area) = panel.charts {
            render_charts(frame, chart_area, theme, &specs[index], samples[index]);
        }
        let own_max = bodies[index]
            .len()
            .saturating_sub(usize::from(panel.text.height));
        let own_scroll = (*scroll).min(u16::try_from(own_max).unwrap_or(u16::MAX));
        frame.render_widget(
            Paragraph::new(bodies[index].clone()).scroll((own_scroll, 0)),
            panel.text,
        );
    }
}

/// Render `specs` side by side into `area`, as many as fit.
fn render_charts(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    specs: &[ChartSpec],
    samples: &VecDeque<GpuSample>,
) {
    let fit = usize::from(area.width / MIN_CHART_WIDTH).max(1);
    let shown = &specs[..specs.len().min(fit)];
    let count = u32::try_from(shown.len()).unwrap_or(1).max(1);
    let cells = Layout::horizontal(vec![Constraint::Ratio(1, count); shown.len()]).split(area);
    for (spec, cell) in shown.iter().zip(cells.iter()) {
        render_chart(frame, *cell, theme, spec, samples);
    }
}

/// One braille line chart of `spec`'s reading.
fn render_chart(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    spec: &ChartSpec,
    samples: &VecDeque<GpuSample>,
) {
    let max_points = usize::from(area.width.saturating_sub(2)) * 2;
    let runs = runs(samples, spec.value, max_points.max(2));
    let mut title = vec![Span::styled(
        format!(" {} ", spec.label),
        Style::default().fg(spec.color).add_modifier(Modifier::BOLD),
    )];
    title.push(Span::styled(
        format!("{} ", spec.current.as_deref().unwrap_or(MISSING)),
        Style::default().fg(spec.color),
    ));
    let datasets = runs
        .iter()
        .map(|run| {
            Dataset::default()
                .marker(symbols::Marker::Braille)
                .graph_type(GraphType::Line)
                .style(Style::default().fg(spec.color))
                .data(run)
        })
        .collect();
    let chart = Chart::new(datasets)
        .block(
            Block::default()
                .title(Line::from(title))
                .borders(Borders::ALL)
                .border_type(BorderType::Plain)
                .border_style(Style::default().fg(theme.border)),
        )
        .x_axis(Axis::default().bounds([0.0, (max_points.max(2) - 1) as f64]))
        .y_axis(Axis::default().bounds([0.0, spec.max]));
    frame.render_widget(chart, area);
}

/// One GPU's readings, below its charts.
fn body_lines(theme: &Theme, gpu: &GpuSnapshot) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    if gpu.is_asleep() {
        lines.push(dim(theme, "💤 asleep — powered down, not read"));
        return lines;
    }
    if gpu.nvml_unavailable {
        lines.push(Line::from(Span::styled(
            "NVML (libnvidia-ml.so.1) could not be loaded — only sysfs readings",
            Style::default().fg(theme.alert_warning),
        )));
    }

    let mut group = |name: &str, rows: Vec<(&str, Option<String>)>| {
        lines.push(Line::from(Span::styled(
            name.to_string(),
            Style::default().fg(theme.title),
        )));
        for (label, value) in rows {
            lines.push(Line::from(vec![
                Span::styled(
                    format!("  {label:<LABEL_WIDTH$}"),
                    Style::default().fg(theme.fg_dim),
                ),
                Span::styled(
                    value.unwrap_or_else(|| MISSING.to_string()),
                    Style::default().fg(theme.fg),
                ),
            ]));
        }
    };
    let percent = |value: Option<f32>| value.map(|value| format!("{value:.1}%"));
    group(
        "Load",
        vec![
            ("GPU", percent(gpu.busy_percent)),
            ("Memory controller", percent(gpu.memory_controller_percent)),
            ("Encoder", percent(gpu.encoder_percent)),
            ("Decoder", percent(gpu.decoder_percent)),
        ],
    );
    group(
        "Memory",
        vec![
            ("VRAM", used_of(gpu.vram_used_bytes, gpu.vram_total_bytes)),
            ("GTT", used_of(gpu.gtt_used_bytes, gpu.gtt_total_bytes)),
        ],
    );
    group(
        "Clocks",
        vec![
            ("Graphics", mhz_of(gpu.graphics_mhz, gpu.graphics_max_mhz)),
            (
                "Requested",
                gpu.requested_mhz.map(|mhz| format!("{mhz} MHz")),
            ),
            ("SM", gpu.sm_mhz.map(|mhz| format!("{mhz} MHz"))),
            ("Memory", mhz_of(gpu.memory_mhz, gpu.memory_max_mhz)),
        ],
    );
    group(
        "Power & thermal",
        vec![
            (
                "Temperature",
                gpu.temperature.map(|temperature| match temperature.source {
                    GpuTemperatureSource::Gpu => format!("{:.0}°C", temperature.celsius),
                    GpuTemperatureSource::CpuPackage => {
                        format!("{:.0}°C (CPU package)", temperature.celsius)
                    }
                }),
            ),
            ("Power", power(gpu.power_watts, gpu.power_limit_watts)),
            ("Fan", fan(gpu.fan_percent, gpu.fan_rpm)),
            ("Performance state", gpu.performance_state.clone()),
        ],
    );
    group(
        "PCIe",
        vec![
            ("Link", pcie_link(gpu)),
            (
                "Throughput RX / TX",
                match (gpu.pcie_rx_bytes_per_sec, gpu.pcie_tx_bytes_per_sec) {
                    (None, None) => None,
                    (rx, tx) => Some(format!(
                        "{} / {}",
                        rx.map_or_else(|| MISSING.to_string(), format_bytes_rate),
                        tx.map_or_else(|| MISSING.to_string(), format_bytes_rate),
                    )),
                },
            ),
        ],
    );
    group(
        "Throttle",
        vec![("State", gpu.throttle.as_ref().map(throttle))],
    );
    group(
        "Driver",
        vec![
            (
                "Driver",
                Some(match &gpu.driver_version {
                    Some(version) => format!("{} {version}", gpu.driver),
                    None => gpu.driver.clone(),
                }),
            ),
            ("CUDA", gpu.cuda_version.clone()),
            ("PCI slot", gpu.pci_slot.clone()),
            ("DRM card", gpu.card.clone()),
        ],
    );

    if !gpu.processes.is_empty() {
        process_lines(theme, gpu, &mut lines);
    }
    lines
}

/// ` 🎮 NVIDIA GeForce RTX 2080 SUPER  card0 · nvidia ` and its badges.
fn heading(theme: &Theme, gpu: &GpuSnapshot) -> Line<'static> {
    let kind = if gpu.integrated { "iGPU" } else { "dGPU" };
    let name = match &gpu.name {
        Some(name) => name.clone(),
        None => format!("{} {kind}", gpu.vendor.name()),
    };
    let mut spans = vec![
        Span::styled(
            format!(" 🎮 {name}  "),
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("{} · {} ", gpu.card.as_deref().unwrap_or("?"), gpu.driver),
            Style::default().fg(theme.fg_dim),
        ),
    ];
    if gpu.is_throttled() {
        spans.push(Span::styled(
            " ⚠ THROTTLED ",
            Style::default()
                .fg(theme.alert_warning)
                .add_modifier(Modifier::BOLD),
        ));
    }
    if gpu.is_asleep() {
        spans.push(Span::styled(
            " 💤 asleep ",
            Style::default().fg(theme.fg_dim),
        ));
    }
    Line::from(spans)
}

/// The process table, biggest VRAM user first.
fn process_lines(theme: &Theme, gpu: &GpuSnapshot, lines: &mut Vec<Line<'static>>) {
    lines.push(Line::from(Span::styled(
        "Processes",
        Style::default().fg(theme.title),
    )));
    lines.push(Line::from(Span::styled(
        format!("  {:<8} {:<20} {:<9} {:>10}", "PID", "Name", "Type", "VRAM"),
        Style::default().fg(theme.fg_dim),
    )));
    let mut processes: Vec<_> = gpu.processes.iter().collect();
    processes.sort_by(|a, b| b.vram_bytes.cmp(&a.vram_bytes).then(a.pid.cmp(&b.pid)));
    for process in processes {
        let kind = match process.kind {
            GpuProcessKind::Compute => "Compute",
            GpuProcessKind::Graphics => "Graphics",
        };
        let name: String = if process.name.is_empty() {
            "?".to_string()
        } else {
            process.name.chars().take(20).collect()
        };
        lines.push(Line::from(Span::styled(
            format!(
                "  {:<8} {:<20} {:<9} {:>10}",
                process.pid,
                name,
                kind,
                process
                    .vram_bytes
                    .map_or_else(|| MISSING.to_string(), format_bytes),
            ),
            Style::default().fg(theme.fg),
        )));
    }
}

/// A line of dimmed text.
fn dim(theme: &Theme, text: &'static str) -> Line<'static> {
    Line::from(Span::styled(text, Style::default().fg(theme.fg_dim)))
}

/// `3.0 GiB / 8.0 GiB (37%)`
fn used_of(used: Option<u64>, total: Option<u64>) -> Option<String> {
    match (used, total) {
        (Some(used), Some(total)) if total > 0 => Some(format!(
            "{} / {} ({:.0}%)",
            format_bytes(used),
            format_bytes(total),
            used as f64 * 100.0 / total as f64
        )),
        (Some(used), _) => Some(format_bytes(used)),
        (None, Some(total)) => Some(format!("{MISSING} / {}", format_bytes(total))),
        (None, None) => None,
    }
}

/// `1995 / 2130 MHz`
fn mhz_of(current: Option<u32>, max: Option<u32>) -> Option<String> {
    match (current, max) {
        (Some(current), Some(max)) => Some(format!("{current} / {max} MHz")),
        (Some(current), None) => Some(format!("{current} MHz")),
        (None, Some(max)) => Some(format!("{MISSING} / {max} MHz")),
        (None, None) => None,
    }
}

/// `212 W of 250 W`
fn power(watts: Option<f32>, limit: Option<f32>) -> Option<String> {
    match (watts, limit) {
        (Some(watts), Some(limit)) => Some(format!("{watts:.0} W of {limit:.0} W")),
        (Some(watts), None) => Some(format!("{watts:.0} W")),
        (None, Some(limit)) => Some(format!("{MISSING} (limit {limit:.0} W)")),
        (None, None) => None,
    }
}

/// `64% · 1450 rpm`
fn fan(percent: Option<u8>, rpm: Option<u32>) -> Option<String> {
    match (percent, rpm) {
        (Some(percent), Some(rpm)) => Some(format!("{percent}% · {rpm} rpm")),
        (Some(percent), None) => Some(format!("{percent}%")),
        (None, Some(rpm)) => Some(format!("{rpm} rpm")),
        (None, None) => None,
    }
}

/// `Gen3 x4 (max Gen3 x16)`
fn pcie_link(gpu: &GpuSnapshot) -> Option<String> {
    let link = gpu.pcie?;
    let part = |generation: Option<u8>, width: Option<u8>| {
        format!(
            "Gen{} x{}",
            generation.map_or_else(|| "?".to_string(), |g| g.to_string()),
            width.map_or_else(|| "?".to_string(), |w| w.to_string())
        )
    };
    let current = part(link.generation, link.width);
    if link.max_generation.is_none() && link.max_width.is_none() {
        return Some(current);
    }
    Some(format!(
        "{current} (max {})",
        part(link.max_generation, link.max_width)
    ))
}

/// `✓ not throttled` or `⚠ throttled: power cap, HW thermal`
fn throttle(throttle: &GpuThrottle) -> String {
    if !throttle.active {
        return "✓ not throttled".to_string();
    }
    if throttle.reasons.is_empty() {
        return "⚠ throttled (reason not reported)".to_string();
    }
    let reasons: Vec<_> = throttle
        .reasons
        .iter()
        .map(|reason| reason.label())
        .collect();
    format!("⚠ throttled: {}", reasons.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use raptop_core::models::{GpuPcieLink, GpuPowerState};

    #[test]
    fn test_missing_values_show_a_dash() {
        let gpu = GpuSnapshot::default();
        let text: Vec<String> = body_lines(&Theme::default(), &gpu)
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect()
            })
            .collect();
        let vram = text
            .iter()
            .find(|line| line.contains("VRAM"))
            .expect("VRAM row");
        assert!(vram.ends_with(MISSING), "{vram}");
    }

    #[test]
    fn test_asleep_gpu_reads_only_that_it_sleeps() {
        let gpu = GpuSnapshot {
            power_state: GpuPowerState::Suspended,
            ..GpuSnapshot::default()
        };
        assert_eq!(body_lines(&Theme::default(), &gpu).len(), 1);
    }

    #[test]
    fn test_pcie_link_without_maximum_shows_the_current_link() {
        let gpu = GpuSnapshot {
            pcie: Some(GpuPcieLink {
                generation: Some(1),
                width: Some(4),
                ..GpuPcieLink::default()
            }),
            ..GpuSnapshot::default()
        };
        assert_eq!(pcie_link(&gpu).as_deref(), Some("Gen1 x4"));
    }

    fn busy_samples(values: &[Option<f32>]) -> VecDeque<GpuSample> {
        values
            .iter()
            .map(|&busy| GpuSample {
                busy,
                ..GpuSample::default()
            })
            .collect()
    }

    #[test]
    fn test_runs_split_at_gaps() {
        let samples = busy_samples(&[Some(1.0), Some(2.0), None, Some(4.0)]);
        assert_eq!(
            runs(&samples, |sample| sample.busy, 4),
            vec![vec![(0.0, 1.0), (1.0, 2.0)], vec![(3.0, 4.0)]]
        );
    }

    #[test]
    fn test_runs_put_the_newest_point_at_the_right_edge() {
        let samples = busy_samples(&[Some(1.0), Some(2.0)]);
        assert_eq!(
            runs(&samples, |sample| sample.busy, 4),
            vec![vec![(2.0, 1.0), (3.0, 2.0)]]
        );
    }

    #[test]
    fn test_runs_keep_only_the_newest_points() {
        let samples = busy_samples(&[Some(1.0), Some(2.0), Some(3.0)]);
        assert_eq!(
            runs(&samples, |sample| sample.busy, 2),
            vec![vec![(0.0, 2.0), (1.0, 3.0)]]
        );
    }

    #[test]
    fn test_panels_sit_side_by_side_only_when_wide_enough() {
        assert_eq!(columns(2, 130), 2);
        assert_eq!(columns(2, 100), 1);
        assert_eq!(columns(3, 200), 3);
        assert_eq!(columns(1, 200), 1);
        assert_eq!(columns(0, 200), 1);
    }

    #[test]
    fn test_charts_only_for_readings_the_gpu_reports() {
        let gpu = GpuSnapshot {
            busy_percent: Some(5.0),
            graphics_mhz: Some(300),
            temperature: Some(raptop_core::models::GpuTemperature {
                celsius: 50.0,
                source: GpuTemperatureSource::CpuPackage,
            }),
            ..GpuSnapshot::default()
        };
        let labels: Vec<_> = charts(&gpu, &VecDeque::new())
            .iter()
            .map(|chart| chart.label)
            .collect();
        assert_eq!(labels, ["Load", "Temp", "Clock"]);
    }

    #[test]
    fn test_asleep_gpu_keeps_the_charts_of_its_history() {
        let gpu = GpuSnapshot {
            power_state: GpuPowerState::Suspended,
            ..GpuSnapshot::default()
        };
        let labels: Vec<_> = charts(&gpu, &busy_samples(&[Some(3.0), None]))
            .iter()
            .map(|chart| chart.label)
            .collect();
        assert_eq!(labels, ["Load"]);
    }

    #[test]
    fn test_asleep_panel_says_so_in_its_title() {
        let gpu = GpuSnapshot {
            power_state: GpuPowerState::Suspended,
            ..GpuSnapshot::default()
        };
        let text = render(&[gpu], 60, 6);
        assert!(text[0].contains("asleep"), "{}", text[0]);
    }

    /// Render `gpus` without history into `width`×`height`, one string per
    /// row.
    fn render(gpus: &[GpuSnapshot], width: u16, height: u16) -> Vec<String> {
        let backend = ratatui::backend::TestBackend::new(width, height);
        let mut terminal = ratatui::Terminal::new(backend).expect("terminal");
        let mut scroll = 0;
        terminal
            .draw(|frame| {
                render_gpu_detail(
                    frame,
                    frame.area(),
                    &Theme::cyberpunk(),
                    gpus,
                    &History::new(10),
                    &mut scroll,
                );
            })
            .expect("draw");
        let buffer = terminal.backend().buffer();
        (0..height)
            .map(|y| (0..width).map(|x| buffer[(x, y)].symbol()).collect())
            .collect()
    }

    #[test]
    fn test_render_survives_any_area() {
        let gpus = [GpuSnapshot::default()];
        for (width, height) in [(0, 0), (1, 1), (5, 3), (200, 2)] {
            let backend = ratatui::backend::TestBackend::new(width, height);
            let mut terminal = ratatui::Terminal::new(backend).expect("terminal");
            let mut scroll = 1000;
            terminal
                .draw(|frame| {
                    render_gpu_detail(
                        frame,
                        frame.area(),
                        &Theme::cyberpunk(),
                        &gpus,
                        &History::new(10),
                        &mut scroll,
                    );
                })
                .expect("draw");
        }
    }
}
