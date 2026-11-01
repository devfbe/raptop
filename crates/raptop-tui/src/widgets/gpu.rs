//! # 🎮 GPU Widget — Intel graphics at a glance
//!
//! ## What it does
//!
//! One compact panel per Intel GPU (`i915` / `xe`):
//!
//! ```text
//! ╭ 🎮 Intel iGPU  card1 · i915 ──────────────╮
//! │ Busy  ██████████░░░░░░░░░░░░░░░    36.6% │
//! │ Clock ██████░░░░░░░░░░░░░░░░░ 600/1300 MHz│
//! │ Temp  98°C  CPU package                   │
//! │ ✓ not throttled                           │
//! ╰───────────────────────────────────────────╯
//! ```
//!
//! - **Busy** — the share of the last interval the GPU was awake
//! - **Clock** — the clock the GPU runs at while awake, against the
//!   hardware maximum (RP0): the actual clock, or the requested one when
//!   the reading caught the GPU asleep (RC6) between frames
//! - **Temp** — the GPU's own sensor, or for integrated graphics the CPU
//!   package's (they share the die)
//! - **Throttle** — whether the clock is held below the requested one,
//!   and which limits (PL1, thermal, …) are in effect; a throttled GPU
//!   also gets a warning badge in its title
//!
//! ## Data source
//!
//! Consumes [`GpuSnapshot`] from `raptop-core`. Machines without an Intel
//! GPU have none, and the panel takes no space ([`panel_height`] is 0).
//!
//! ## Interactions
//!
//! Read-only — no selection or key bindings.

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph},
};

use raptop_core::models::{GpuSnapshot, GpuTemperatureSource};

use crate::theme::Theme;

/// Rows inside the border of one GPU's panel.
const ROWS_PER_GPU: u16 = 4;

/// Width of the row labels (`Busy  `, `Clock `, `Temp  `).
const LABEL_WIDTH: usize = 6;

/// Width of the value right of a bar (`  36.6%`, ` 600/1300 MHz`).
const VALUE_WIDTH: usize = 14;

/// Height of the GPU panel(s) for `gpus`, borders included: 0 without a
/// GPU, so callers can leave the panel out.
pub fn panel_height(gpus: &[GpuSnapshot]) -> u16 {
    (ROWS_PER_GPU + 2).saturating_mul(u16::try_from(gpus.len()).unwrap_or(u16::MAX))
}

/// 🎮 Render one panel per GPU, stacked in `area`.
pub fn render_gpus(frame: &mut Frame, area: Rect, theme: &Theme, gpus: &[GpuSnapshot]) {
    if gpus.is_empty() || area.height == 0 {
        return;
    }
    let constraints: Vec<Constraint> = gpus
        .iter()
        .map(|_| Constraint::Length(ROWS_PER_GPU + 2))
        .collect();
    let areas = Layout::vertical(constraints).split(area);
    for (gpu, gpu_area) in gpus.iter().zip(areas.iter()) {
        render_gpu(frame, *gpu_area, theme, gpu);
    }
}

/// Render a single GPU's panel.
fn render_gpu(frame: &mut Frame, area: Rect, theme: &Theme, gpu: &GpuSnapshot) {
    let kind = if gpu.integrated { "iGPU" } else { "dGPU" };
    let mut title = vec![
        Span::styled(
            format!(" 🎮 Intel {kind} "),
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("{} · {} ", gpu.card, gpu.driver.name()),
            Style::default().fg(theme.fg_dim),
        ),
    ];
    if gpu.is_throttled() {
        title.push(Span::styled(
            " ⚠ THROTTLED ",
            Style::default()
                .fg(theme.alert_warning)
                .add_modifier(Modifier::BOLD),
        ));
    }
    let block = Block::default()
        .title(Line::from(title))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let width = usize::from(inner.width);
    let lines = vec![
        busy_line(theme, gpu, width),
        clock_line(theme, gpu, width),
        temperature_line(theme, gpu),
        throttle_line(theme, gpu),
    ];
    frame.render_widget(Paragraph::new(lines), inner);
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
    let clock = match gpu.frequency_mhz {
        Some(0) => gpu.requested_frequency_mhz.or(Some(0)),
        actual => actual,
    };
    let max = gpu.max_frequency_mhz.filter(|max| *max > 0);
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

/// `Temp  98°C  CPU package`
fn temperature_line<'a>(theme: &Theme, gpu: &GpuSnapshot) -> Line<'a> {
    let label = Span::styled(
        format!("{:<LABEL_WIDTH$}", "Temp"),
        Style::default().fg(theme.fg_dim),
    );
    let Some(temperature) = gpu.temperature else {
        return Line::from(vec![
            label,
            Span::styled("–", Style::default().fg(theme.fg_dim)),
        ]);
    };
    let source = match temperature.source {
        GpuTemperatureSource::Gpu => "",
        GpuTemperatureSource::CpuPackage => "  CPU package",
    };
    Line::from(vec![
        label,
        Span::styled(
            format!("{:.0}°C", temperature.celsius),
            Style::default()
                .fg(theme.temp_color(temperature.celsius, None))
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(source, Style::default().fg(theme.fg_dim)),
    ])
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

    #[test]
    fn test_panel_height_is_zero_without_a_gpu() {
        assert_eq!(panel_height(&[]), 0);
        assert_eq!(panel_height(&[GpuSnapshot::default()]), 6);
        assert_eq!(
            panel_height(&[GpuSnapshot::default(), GpuSnapshot::default()]),
            12
        );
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
            frequency_mhz: Some(0),
            requested_frequency_mhz: Some(350),
            max_frequency_mhz: Some(1300),
            ..GpuSnapshot::default()
        };
        let line = text(&clock_line(&Theme::cyberpunk(), &gpu, 60));
        assert!(line.contains("350/1300 MHz"), "{line}");
    }

    #[test]
    fn test_clock_of_an_awake_gpu_shows_actual_against_max() {
        let gpu = GpuSnapshot {
            frequency_mhz: Some(600),
            requested_frequency_mhz: Some(350),
            max_frequency_mhz: Some(1300),
            ..GpuSnapshot::default()
        };
        let line = text(&clock_line(&Theme::cyberpunk(), &gpu, 60));
        assert!(line.contains("600/1300 MHz"), "{line}");
    }

    #[test]
    fn test_render_gpus_survives_any_area() {
        let gpus = [GpuSnapshot::default()];
        for (width, height) in [(0, 0), (1, 1), (5, 3), (12, 6), (200, 2)] {
            let backend = ratatui::backend::TestBackend::new(width, height);
            let mut terminal = ratatui::Terminal::new(backend).expect("terminal");
            terminal
                .draw(|frame| render_gpus(frame, frame.area(), &Theme::cyberpunk(), &gpus))
                .expect("draw");
        }
    }
}
