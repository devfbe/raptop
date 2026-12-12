//! # 🎮 GPU Widget — every GPU at a glance
//!
//! ## What it does
//!
//! One compact panel per GPU — Intel (`i915` / `xe`), AMD (`amdgpu`) and
//! NVIDIA:
//!
//! ```text
//! ╭ 🎮 NVIDIA GeForce RTX 2080 SUPER card0 · nvidia ╮
//! │Busy  ████████████████████████████░░░░     87.0%│
//! │      ▁▁▂▂▃▅▆▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇│
//! │VRAM  ███████████░░░░░░░░░░░░░░░░░░░░  3.0/8.0 GiB│
//! │Clock ███████████████████████████░░░ 1995/2130 MHz│
//! │Temp  71°C · 212/250 W · Fan 64%                │
//! │✓ not throttled                                 │
//! ╰────────────────────────────────────────────────╯
//! ```
//!
//! - **Busy** — how busy the GPU is (Intel: the share of the last interval
//!   it was awake)
//! - below it, how busy the GPU was over the last refreshes, newest at the
//!   right; a gap while it slept
//! - **VRAM** — video memory in use against the total
//! - **Clock** — the graphics clock against the hardware maximum; for
//!   Intel the clock it runs at while awake: the actual clock, or the
//!   requested one when the reading caught the GPU asleep (RC6)
//! - **Temp** — the GPU's own sensor, or for Intel integrated graphics the
//!   CPU package's (they share the die), then power draw/limit and fan
//! - **Throttle** — whether the clock is held back and by which limits;
//!   a throttled GPU also gets a warning badge in its title
//!
//! Rows a GPU has no data for are left out (Intel keeps its five rows). A
//! GPU powered down by runtime PM shows `💤 asleep`; an NVIDIA GPU whose
//! management library is missing shows that, with its PCIe link.
//!
//! When the area is too short for every GPU's full panel, each shrinks to
//! two rows (busy, then memory or clock and temperature), and below that
//! to its title line alone.
//!
//! ## Data source
//!
//! Consumes [`GpuSnapshot`] from `raptop-core`, and the load history from
//! [`History::gpu`]. Machines without a GPU
//! driver raptop knows have none, and the panel takes no space
//! ([`panel_height`] is 0).
//!
//! ## Interactions
//!
//! Read-only — the GPU view (`g`) has every reading.

use std::collections::VecDeque;

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph, Sparkline},
};

use raptop_core::history::{GpuSample, History};
use raptop_core::models::{GpuSnapshot, GpuTemperatureSource, GpuVendor};

use crate::theme::Theme;

/// Width of the row labels (`Busy  `, `Clock `, `Temp  `).
const LABEL_WIDTH: usize = 6;

/// Width of the value right of a bar (`  36.6%`, ` 600/1300 MHz`).
const VALUE_WIDTH: usize = 14;

/// Rows inside the border of a GPU's compact panel.
const COMPACT_ROWS: u16 = 2;

/// Bar heights of the one-row load sparkline (`▁` … `█`).
const LOAD_LEVELS: u64 = 8;

/// Bytes in a GiB.
const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

/// How much of each GPU's panel fits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PanelForm {
    /// Every row with data.
    Full,
    /// Two rows.
    Compact,
    /// The title line alone, without borders.
    Title,
}

/// One row of a GPU's full panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    Busy,
    LoadHistory,
    Vram,
    Clock,
    Thermal,
    Throttle,
    Asleep,
    NvmlUnavailable,
    Pcie,
    NoReadings,
}

/// The rows of `gpu`'s full panel.
fn full_rows(gpu: &GpuSnapshot) -> Vec<Row> {
    if gpu.is_asleep() {
        return vec![Row::Asleep];
    }
    if gpu.nvml_unavailable {
        return vec![Row::NvmlUnavailable, Row::Pcie];
    }
    if gpu.vendor == GpuVendor::Intel {
        return vec![
            Row::Busy,
            Row::LoadHistory,
            Row::Clock,
            Row::Thermal,
            Row::Throttle,
        ];
    }
    let mut rows = Vec::with_capacity(6);
    if gpu.busy_percent.is_some() {
        rows.push(Row::Busy);
        rows.push(Row::LoadHistory);
    }
    if gpu.vram_total_bytes.is_some() {
        rows.push(Row::Vram);
    }
    if gpu.graphics_mhz.is_some() || gpu.graphics_max_mhz.is_some() {
        rows.push(Row::Clock);
    }
    if gpu.temperature.is_some()
        || gpu.power_watts.is_some()
        || gpu.fan_percent.is_some()
        || gpu.fan_rpm.is_some()
    {
        rows.push(Row::Thermal);
    }
    if gpu.throttle.is_some() {
        rows.push(Row::Throttle);
    }
    if rows.is_empty() {
        rows.push(Row::NoReadings);
    }
    rows
}

/// Height of one GPU's full panel, borders included.
fn full_height(gpu: &GpuSnapshot) -> u16 {
    u16::try_from(full_rows(gpu).len())
        .unwrap_or(u16::MAX)
        .saturating_add(2)
}

/// Height of the GPU panel(s) for `gpus` at full size, borders included:
/// 0 without a GPU, so callers can leave the panel out.
pub fn panel_height(gpus: &[GpuSnapshot]) -> u16 {
    gpus.iter()
        .map(full_height)
        .fold(0, |total: u16, height| total.saturating_add(height))
}

/// The largest form in which every GPU fits into `height` rows.
fn pick_form(gpus: &[GpuSnapshot], height: u16) -> PanelForm {
    let count = u16::try_from(gpus.len()).unwrap_or(u16::MAX);
    if panel_height(gpus) <= height {
        PanelForm::Full
    } else if count.saturating_mul(COMPACT_ROWS + 2) <= height {
        PanelForm::Compact
    } else {
        PanelForm::Title
    }
}

/// 🎮 Render one panel per GPU, stacked in `area`, as large as they fit,
/// with each GPU's load history from `history`.
pub fn render_gpus(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    gpus: &[GpuSnapshot],
    history: &History,
) {
    if gpus.is_empty() || area.height == 0 {
        return;
    }
    let form = pick_form(gpus, area.height);
    let constraints: Vec<Constraint> = gpus
        .iter()
        .map(|gpu| {
            Constraint::Length(match form {
                PanelForm::Full => full_height(gpu),
                PanelForm::Compact => COMPACT_ROWS + 2,
                PanelForm::Title => 1,
            })
        })
        .collect();
    let areas = Layout::vertical(constraints).split(area);
    for (gpu, gpu_area) in gpus.iter().zip(areas.iter()) {
        if form == PanelForm::Title {
            frame.render_widget(Paragraph::new(title(theme, gpu)), *gpu_area);
        } else {
            let samples = history.gpu(gpu.history_key());
            render_gpu(frame, *gpu_area, theme, gpu, samples, form);
        }
    }
}

/// `🎮 NVIDIA GeForce RTX 2080 SUPER card0 · nvidia ⚠ THROTTLED`
fn title<'a>(theme: &Theme, gpu: &GpuSnapshot) -> Line<'a> {
    let kind = if gpu.integrated { "iGPU" } else { "dGPU" };
    let name = match &gpu.name {
        Some(name) => name.clone(),
        None => format!("{} {kind}", gpu.vendor.name()),
    };
    let mut spans = vec![
        Span::styled(
            format!(" 🎮 {name} "),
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
        spans.push(Span::styled(" 💤 ", Style::default().fg(theme.fg_dim)));
    }
    Line::from(spans)
}

/// Render a single GPU's bordered panel in `form`, its load history from
/// `samples`.
fn render_gpu(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    gpu: &GpuSnapshot,
    samples: Option<&VecDeque<GpuSample>>,
    form: PanelForm,
) {
    let block = Block::default()
        .title(title(theme, gpu))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let width = usize::from(inner.width);
    if form == PanelForm::Compact {
        frame.render_widget(Paragraph::new(compact_lines(theme, gpu, width)), inner);
        return;
    }
    let rows = full_rows(gpu);
    let lines: Vec<Line> = rows
        .iter()
        .map(|&row| row_line(theme, gpu, row, width))
        .collect();
    frame.render_widget(Paragraph::new(lines), inner);

    // The load history is a sparkline drawn over its (empty) row.
    let label_width = u16::try_from(LABEL_WIDTH).unwrap_or(u16::MAX);
    let Some(index) = rows.iter().position(|&row| row == Row::LoadHistory) else {
        return;
    };
    let Ok(offset) = u16::try_from(index) else {
        return;
    };
    if offset >= inner.height || inner.width <= label_width {
        return;
    }
    let spark_area = Rect {
        x: inner.x + label_width,
        y: inner.y + offset,
        width: inner.width - label_width,
        height: 1,
    };
    let empty = VecDeque::new();
    let points = load_points(samples.unwrap_or(&empty), usize::from(spark_area.width));
    frame.render_widget(
        Sparkline::default().data(points).max(LOAD_LEVELS).style(
            Style::default().fg(theme.cpu_color_for_percent(gpu.busy_percent.unwrap_or(0.0))),
        ),
        spark_area,
    );
}

/// The load of the newest `width` samples as sparkline bars of
/// `1..=LOAD_LEVELS`, newest at the right: an idle GPU shows the lowest
/// bar, so the row is never blank while it is awake. `None` for a gap
/// (asleep) and for the columns before the history starts.
fn load_points(samples: &VecDeque<GpuSample>, width: usize) -> Vec<Option<u64>> {
    let skip = samples.len().saturating_sub(width);
    let mut points = vec![None; width.saturating_sub(samples.len())];
    points.extend(samples.iter().skip(skip).map(|sample| {
        sample.busy.map(|busy| {
            let above_baseline =
                (busy.clamp(0.0, 100.0) / 100.0 * (LOAD_LEVELS - 1) as f32).round();
            1 + above_baseline as u64
        })
    }));
    points
}

/// The line of one full-panel row.
fn row_line<'a>(theme: &Theme, gpu: &GpuSnapshot, row: Row, width: usize) -> Line<'a> {
    match row {
        Row::Busy => busy_line(theme, gpu, width),
        Row::LoadHistory => Line::default(),
        Row::Vram => vram_line(theme, gpu, width),
        Row::Clock => clock_line(theme, gpu, width),
        Row::Thermal => temperature_line(theme, gpu),
        Row::Throttle => throttle_line(theme, gpu),
        Row::Asleep => dim_line(theme, "💤 asleep — powered down, not read"),
        Row::NvmlUnavailable => Line::from(Span::styled(
            "NVML not available — no readings",
            Style::default().fg(theme.alert_warning),
        )),
        Row::Pcie => pcie_line(theme, gpu),
        Row::NoReadings => dim_line(theme, "no readings"),
    }
}

/// The two rows of a compact panel: busy, then memory or clock with the
/// temperature.
fn compact_lines<'a>(theme: &Theme, gpu: &GpuSnapshot, width: usize) -> Vec<Line<'a>> {
    if gpu.is_asleep() {
        return vec![dim_line(theme, "💤 asleep")];
    }
    if gpu.nvml_unavailable {
        return vec![row_line(theme, gpu, Row::NvmlUnavailable, width)];
    }
    let mut parts = Vec::with_capacity(2);
    if let (Some(used), Some(total)) = (gpu.vram_used_bytes, gpu.vram_total_bytes) {
        parts.push(format!("VRAM {}", gib_pair(used, total)));
    } else if let Some(clock) = gpu.awake_mhz() {
        parts.push(format!("Clock {clock} MHz"));
    }
    if let Some(temperature) = gpu.temperature {
        parts.push(format!("{:.0}°C", temperature.celsius));
    }
    vec![
        busy_line(theme, gpu, width),
        Line::from(Span::styled(
            parts.join(" · "),
            Style::default().fg(theme.fg),
        )),
    ]
}

/// A line of dimmed text.
fn dim_line<'a>(theme: &Theme, text: &'a str) -> Line<'a> {
    Line::from(Span::styled(text, Style::default().fg(theme.fg_dim)))
}

/// `2.0/8.0 GiB`
fn gib_pair(used: u64, total: u64) -> String {
    format!("{:.1}/{:.1} GiB", used as f64 / GIB, total as f64 / GIB)
}

/// `VRAM  ███░░░░░  3.0/8.0 GiB`
fn vram_line<'a>(theme: &Theme, gpu: &GpuSnapshot, width: usize) -> Line<'a> {
    let (fraction, value) = match (gpu.vram_used_bytes, gpu.vram_total_bytes) {
        (Some(used), Some(total)) if total > 0 => {
            (used as f64 / total as f64, gib_pair(used, total))
        }
        _ => (0.0, "–".to_string()),
    };
    let color = theme.cpu_color_for_percent((fraction * 100.0) as f32);
    bar_line(theme, "VRAM", fraction, color, value, width)
}

/// `PCIe  Gen1 x4`
fn pcie_line<'a>(theme: &Theme, gpu: &GpuSnapshot) -> Line<'a> {
    let link = gpu
        .pcie
        .and_then(|link| Some(format!("Gen{} x{}", link.generation?, link.width?)))
        .unwrap_or_else(|| "–".to_string());
    Line::from(vec![
        Span::styled(
            format!("{:<LABEL_WIDTH$}", "PCIe"),
            Style::default().fg(theme.fg_dim),
        ),
        Span::styled(link, Style::default().fg(theme.fg)),
    ])
}

/// `Busy  ██████░░░░    36.6%`
fn busy_line<'a>(theme: &Theme, gpu: &GpuSnapshot, width: usize) -> Line<'a> {
    let (fraction, value, color) = match gpu.busy_percent {
        Some(percent) => (
            f64::from(percent) / 100.0,
            format!("{percent:.1}%"),
            theme.cpu_color_for_percent(percent),
        ),
        None => (0.0, "–".to_string(), theme.fg_dim),
    };
    bar_line(theme, "Busy", fraction, color, value, width)
}

/// `Clock ███░░░░░ 600/1300 MHz`: the clock the GPU runs at while awake.
///
/// An idle GPU sleeps (RC6) between frames, and its actual clock reads 0
/// whenever the reading falls into such a gap — most of the time on a
/// quiet desktop, though the GPU woke for every frame in between. Awake,
/// it runs at the requested clock unless throttled (which the throttle
/// line shows), so a 0 reading shows the requested clock instead.
fn clock_line<'a>(theme: &Theme, gpu: &GpuSnapshot, width: usize) -> Line<'a> {
    let clock = gpu.awake_mhz();
    let max = gpu.graphics_max_mhz.filter(|max| *max > 0);
    let (fraction, value) = match (clock, max) {
        (Some(clock), Some(max)) => (
            f64::from(clock) / f64::from(max),
            format!("{clock}/{max} MHz"),
        ),
        (Some(clock), None) => (0.0, format!("{clock} MHz")),
        (None, _) => (0.0, "–".to_string()),
    };
    bar_line(
        theme,
        "Clock",
        fraction,
        theme.sparkline_primary,
        value,
        width,
    )
}

/// `Temp  98°C  CPU package` or `Temp  71°C · 212/250 W · Fan 64%`
fn temperature_line<'a>(theme: &Theme, gpu: &GpuSnapshot) -> Line<'a> {
    let mut spans = vec![Span::styled(
        format!("{:<LABEL_WIDTH$}", "Temp"),
        Style::default().fg(theme.fg_dim),
    )];
    match gpu.temperature {
        Some(temperature) => {
            spans.push(Span::styled(
                format!("{:.0}°C", temperature.celsius),
                Style::default()
                    .fg(theme.temp_color(temperature.celsius, None))
                    .add_modifier(Modifier::BOLD),
            ));
            if temperature.source == GpuTemperatureSource::CpuPackage {
                spans.push(Span::styled(
                    "  CPU package",
                    Style::default().fg(theme.fg_dim),
                ));
            }
        }
        None => spans.push(Span::styled("–", Style::default().fg(theme.fg_dim))),
    }
    let power = gpu.power_watts.map(|watts| match gpu.power_limit_watts {
        Some(limit) => format!("{watts:.0}/{limit:.0} W"),
        None => format!("{watts:.0} W"),
    });
    let fan = match (gpu.fan_percent, gpu.fan_rpm) {
        (Some(percent), _) => Some(format!("Fan {percent}%")),
        (None, Some(rpm)) => Some(format!("Fan {rpm} rpm")),
        (None, None) => None,
    };
    for part in [power, fan].into_iter().flatten() {
        spans.push(Span::styled(" · ", Style::default().fg(theme.fg_dim)));
        spans.push(Span::styled(part, Style::default().fg(theme.fg)));
    }
    Line::from(spans)
}

/// `✓ not throttled` or `⚠ throttled: PL1, thermal`
fn throttle_line<'a>(theme: &Theme, gpu: &GpuSnapshot) -> Line<'a> {
    let Some(throttle) = &gpu.throttle else {
        return Line::from(Span::styled(
            "throttle state not reported",
            Style::default().fg(theme.fg_dim),
        ));
    };
    if !throttle.active {
        return Line::from(Span::styled(
            "✓ not throttled",
            Style::default().fg(theme.alert_ok),
        ));
    }
    let reasons = if throttle.reasons.is_empty() {
        "reason not reported".to_string()
    } else {
        throttle
            .reasons
            .iter()
            .map(|reason| reason.label())
            .collect::<Vec<_>>()
            .join(", ")
    };
    Line::from(vec![
        Span::styled(
            "⚠ throttled: ",
            Style::default()
                .fg(theme.alert_warning)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(reasons, Style::default().fg(theme.alert_warning)),
    ])
}

/// A labelled bar filled to `fraction`, with `value` right-aligned after it.
/// The bar is left out when there is no room for it.
fn bar_line<'a>(
    theme: &Theme,
    label: &str,
    fraction: f64,
    color: Color,
    value: String,
    width: usize,
) -> Line<'a> {
    let label = Span::styled(
        format!("{label:<LABEL_WIDTH$}"),
        Style::default().fg(theme.fg_dim),
    );
    let bar_width = width.saturating_sub(LABEL_WIDTH + VALUE_WIDTH);
    let value = Span::styled(
        format!("{value:>VALUE_WIDTH$}"),
        Style::default().fg(color).add_modifier(Modifier::BOLD),
    );
    if bar_width < 3 {
        return Line::from(vec![label, value]);
    }
    let filled = ((fraction.clamp(0.0, 1.0) * bar_width as f64).round() as usize).min(bar_width);
    Line::from(vec![
        label,
        Span::styled("█".repeat(filled), Style::default().fg(color)),
        Span::styled(
            "░".repeat(bar_width - filled),
            Style::default().fg(theme.mem_free),
        ),
        value,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use raptop_core::models::GpuPowerState;

    #[test]
    fn test_panel_height_is_zero_without_a_gpu() {
        assert_eq!(panel_height(&[]), 0);
        assert_eq!(pick_form(&[], 0), PanelForm::Full);
        assert_eq!(panel_height(&[GpuSnapshot::default()]), 7);
        assert_eq!(
            panel_height(&[GpuSnapshot::default(), GpuSnapshot::default()]),
            14
        );
    }

    #[test]
    fn test_full_panel_has_a_load_history_below_busy() {
        let rows = full_rows(&GpuSnapshot::default());
        assert_eq!(&rows[..2], &[Row::Busy, Row::LoadHistory]);
        let amd = GpuSnapshot {
            vendor: GpuVendor::Amd,
            busy_percent: Some(3.0),
            ..GpuSnapshot::default()
        };
        assert_eq!(full_rows(&amd), [Row::Busy, Row::LoadHistory]);
    }

    #[test]
    fn test_load_points_put_the_newest_right_with_gaps() {
        let samples: VecDeque<GpuSample> = [Some(10.0), None, Some(30.4)]
            .into_iter()
            .map(|busy| GpuSample {
                busy,
                ..GpuSample::default()
            })
            .collect();
        // Eight levels; an awake GPU never drops below the first, so an
        // idle one shows a baseline and only a gap stays empty.
        assert_eq!(
            load_points(&samples, 5),
            [None, None, Some(2), None, Some(3)]
        );
        assert_eq!(load_points(&samples, 2), [None, Some(3)]);
    }

    #[test]
    fn test_load_points_span_the_baseline_to_the_top() {
        let samples: VecDeque<GpuSample> = [0.0, 100.0]
            .into_iter()
            .map(|busy| GpuSample {
                busy: Some(busy),
                ..GpuSample::default()
            })
            .collect();
        assert_eq!(load_points(&samples, 2), [Some(1), Some(LOAD_LEVELS)]);
    }

    /// The text of a line, without its styles.
    fn text(line: &Line<'_>) -> String {
        line.spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect()
    }

    #[test]
    fn test_clock_of_a_gpu_caught_asleep_is_the_requested_clock() {
        let gpu = GpuSnapshot {
            graphics_mhz: Some(0),
            requested_mhz: Some(350),
            graphics_max_mhz: Some(1300),
            ..GpuSnapshot::default()
        };
        let line = text(&clock_line(&Theme::cyberpunk(), &gpu, 60));
        assert!(line.contains("350/1300 MHz"), "{line}");
    }

    #[test]
    fn test_clock_of_an_awake_gpu_shows_actual_against_max() {
        let gpu = GpuSnapshot {
            graphics_mhz: Some(600),
            requested_mhz: Some(350),
            graphics_max_mhz: Some(1300),
            ..GpuSnapshot::default()
        };
        let line = text(&clock_line(&Theme::cyberpunk(), &gpu, 60));
        assert!(line.contains("600/1300 MHz"), "{line}");
    }

    #[test]
    fn test_pick_form_falls_back_to_compact_then_title() {
        let intel = GpuSnapshot {
            driver: "i915".into(),
            ..GpuSnapshot::default()
        };
        let gpus = [intel.clone(), intel];
        assert_eq!(panel_height(&gpus), 14);
        assert_eq!(pick_form(&gpus, 14), PanelForm::Full);
        assert_eq!(pick_form(&gpus, 13), PanelForm::Compact);
        assert_eq!(pick_form(&gpus, 8), PanelForm::Compact);
        assert_eq!(pick_form(&gpus, 7), PanelForm::Title);
        assert_eq!(pick_form(&gpus, 0), PanelForm::Title);
    }

    #[test]
    fn test_panel_height_follows_the_rows_with_data() {
        let empty_nvidia = GpuSnapshot {
            vendor: GpuVendor::Nvidia,
            ..GpuSnapshot::default()
        };
        assert_eq!(
            panel_height(std::slice::from_ref(&empty_nvidia)),
            3,
            "one 'no readings' row"
        );
        let busy_and_vram = GpuSnapshot {
            busy_percent: Some(1.0),
            vram_total_bytes: Some(1),
            ..empty_nvidia.clone()
        };
        assert_eq!(panel_height(&[busy_and_vram]), 5, "busy, its history, VRAM");
        let asleep = GpuSnapshot {
            power_state: GpuPowerState::Suspended,
            ..empty_nvidia
        };
        assert_eq!(panel_height(&[asleep]), 3);
    }

    #[test]
    fn test_render_gpus_survives_any_area() {
        let nvidia = GpuSnapshot {
            vendor: GpuVendor::Nvidia,
            name: Some("NVIDIA GeForce RTX 4090".into()),
            busy_percent: Some(50.0),
            vram_used_bytes: Some(1),
            vram_total_bytes: Some(2),
            power_watts: Some(300.0),
            ..GpuSnapshot::default()
        };
        let amd = GpuSnapshot {
            vendor: GpuVendor::Amd,
            fan_rpm: Some(900),
            ..GpuSnapshot::default()
        };
        let asleep = GpuSnapshot {
            power_state: GpuPowerState::Suspended,
            ..nvidia.clone()
        };
        let gpus = [GpuSnapshot::default(), nvidia, amd, asleep];
        for (width, height) in [(0, 0), (1, 1), (5, 3), (12, 6), (200, 2)] {
            let backend = ratatui::backend::TestBackend::new(width, height);
            let mut terminal = ratatui::Terminal::new(backend).expect("terminal");
            terminal
                .draw(|frame| {
                    render_gpus(
                        frame,
                        frame.area(),
                        &Theme::cyberpunk(),
                        &gpus,
                        &History::new(10),
                    );
                })
                .expect("draw");
        }
    }
}
