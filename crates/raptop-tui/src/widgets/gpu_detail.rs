//! # 🎮 GPU View — every reading of every GPU
//!
//! ## What it does
//!
//! A full-screen, scrollable list: per GPU its title, then its readings in
//! groups, and the processes using it where the driver reports them:
//!
//! ```text
//! 🎮 NVIDIA GeForce RTX 2080 SUPER  card0 · nvidia
//!   Load
//!     GPU                87.0%
//!     Memory controller  12.0%
//!   …
//!   Processes
//!     PID      Name              Type      VRAM
//!     509012   .colmap-wrapped   Compute   446.0 MiB
//! ```
//!
//! Groups: Load, Memory, Clocks, Power & thermal, PCIe, Throttle, Driver.
//! A value the GPU does not report shows `—`. A GPU powered down by runtime
//! PM shows only that it sleeps.
//!
//! ## Data source
//!
//! Consumes [`GpuSnapshot`] from `raptop-core`. The PCIe throughput is only
//! collected while this view is open.
//!
//! ## Interactions
//!
//! `↑`/`↓` (`k`/`j`) scroll, `Home`/`End` (`g`/`G`) jump to the top or the
//! end. Read-only otherwise.

use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph},
};

use raptop_core::models::{GpuProcessKind, GpuSnapshot, GpuTemperatureSource, GpuThrottle};

use crate::theme::{Theme, format_bytes, format_bytes_rate};

/// Width of the value labels (`Memory controller  `).
const LABEL_WIDTH: usize = 19;

/// Shown for a value the GPU does not report.
const MISSING: &str = "—";

/// 🎮 Render the GPU view into `area`, scrolled down by `scroll` lines.
/// `scroll` is clamped so the last line stays at the bottom.
pub fn render_gpu_detail(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    gpus: &[GpuSnapshot],
    scroll: &mut u16,
) {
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
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let lines = lines(theme, gpus);
    let max_scroll = lines.len().saturating_sub(usize::from(inner.height));
    *scroll = (*scroll).min(u16::try_from(max_scroll).unwrap_or(u16::MAX));
    frame.render_widget(Paragraph::new(lines).scroll((*scroll, 0)), inner);
}

/// How many lines the view has for `gpus`.
pub fn line_count(gpus: &[GpuSnapshot]) -> usize {
    lines(&Theme::default(), gpus).len()
}

/// The view's lines for `gpus`.
pub fn lines(theme: &Theme, gpus: &[GpuSnapshot]) -> Vec<Line<'static>> {
    if gpus.is_empty() {
        return vec![Line::from(Span::styled(
            "No GPU found (Intel i915/xe, AMD amdgpu or NVIDIA).",
            Style::default().fg(theme.fg_dim),
        ))];
    }
    let mut lines = Vec::new();
    for (index, gpu) in gpus.iter().enumerate() {
        if index > 0 {
            lines.push(Line::default());
        }
        gpu_lines(theme, gpu, &mut lines);
    }
    lines
}

/// Append one GPU's lines.
fn gpu_lines(theme: &Theme, gpu: &GpuSnapshot, lines: &mut Vec<Line<'static>>) {
    lines.push(heading(theme, gpu));
    if gpu.is_asleep() {
        lines.push(dim(theme, "  💤 asleep — powered down, not read"));
        return;
    }
    if gpu.nvml_unavailable {
        lines.push(Line::from(Span::styled(
            "  NVML (libnvidia-ml.so.1) could not be loaded — only sysfs readings",
            Style::default().fg(theme.alert_warning),
        )));
    }

    let mut group = |name: &str, rows: Vec<(&str, Option<String>)>| {
        lines.push(Line::from(Span::styled(
            format!("  {name}"),
            Style::default().fg(theme.title),
        )));
        for (label, value) in rows {
            lines.push(Line::from(vec![
                Span::styled(
                    format!("    {label:<LABEL_WIDTH$}"),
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
        process_lines(theme, gpu, lines);
    }
}

/// `🎮 NVIDIA GeForce RTX 2080 SUPER  card0 · nvidia`
fn heading(theme: &Theme, gpu: &GpuSnapshot) -> Line<'static> {
    let kind = if gpu.integrated { "iGPU" } else { "dGPU" };
    let name = match &gpu.name {
        Some(name) => name.clone(),
        None => format!("{} {kind}", gpu.vendor.name()),
    };
    let mut spans = vec![
        Span::styled(
            format!("🎮 {name}  "),
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("{} · {}", gpu.card.as_deref().unwrap_or("?"), gpu.driver),
            Style::default().fg(theme.fg_dim),
        ),
    ];
    if gpu.is_throttled() {
        spans.push(Span::styled(
            "  ⚠ THROTTLED",
            Style::default()
                .fg(theme.alert_warning)
                .add_modifier(Modifier::BOLD),
        ));
    }
    Line::from(spans)
}

/// The process table, biggest VRAM user first.
fn process_lines(theme: &Theme, gpu: &GpuSnapshot, lines: &mut Vec<Line<'static>>) {
    lines.push(Line::from(Span::styled(
        "  Processes",
        Style::default().fg(theme.title),
    )));
    lines.push(Line::from(Span::styled(
        format!(
            "    {:<8} {:<20} {:<9} {:>10}",
            "PID", "Name", "Type", "VRAM"
        ),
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
                "    {:<8} {:<20} {:<9} {:>10}",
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
        let text: Vec<String> = lines(&Theme::default(), &[gpu])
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
    fn test_asleep_gpu_shows_only_its_heading_and_that_it_sleeps() {
        let gpu = GpuSnapshot {
            power_state: GpuPowerState::Suspended,
            ..GpuSnapshot::default()
        };
        assert_eq!(line_count(&[gpu]), 2);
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

    #[test]
    fn test_render_survives_any_area() {
        let gpus = [GpuSnapshot::default()];
        for (width, height) in [(0, 0), (1, 1), (5, 3), (200, 2)] {
            let backend = ratatui::backend::TestBackend::new(width, height);
            let mut terminal = ratatui::Terminal::new(backend).expect("terminal");
            let mut scroll = 1000;
            terminal
                .draw(|frame| {
                    render_gpu_detail(frame, frame.area(), &Theme::cyberpunk(), &gpus, &mut scroll);
                })
                .expect("draw");
        }
    }
}
