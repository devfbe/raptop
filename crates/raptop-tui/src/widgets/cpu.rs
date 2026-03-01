//! # 🧠 CPU Widget — usr/sys/idle/iowait/steal Breakdown
//!
//! ## What it does
//!
//! Renders a **comprehensive CPU breakdown** with two visualization layers:
//!
//! - **Top**: Up to **five** side-by-side line charts showing global time
//!   series histories for user-space, system/kernel, idle, I/O-wait, and
//!   steal (hypervisor-stolen) CPU time. When terminal width is limited,
//!   iowait and steal charts are hidden gracefully.
//! - **Bottom**: **Braille-dot bar chart** showing per-core usage with
//!   color-segmented Braille characters (`⣿⣠⠀`) for a filigree,
//!   minimalist look. Sub-character precision via 4-level fractional
//!   edges. Percentages always visible at the end of each row.
//!
//! ## Color legend
//!
//! | Metric  | Color              | Meaning                        |
//! |---------|--------------------|--------------------------------|
//! | **usr** | cyan-green `#00DCB4` | User-space / application work |
//! | **sys** | amber `#FFA032`      | Kernel / system overhead      |
//! | **idle**| dim grey `#646478`   | Nothing happening             |
//! | **iowait**| rose `#FF6B9D`    | Blocked waiting for disk I/O  |
//! | **steal** | purple `#B48EFF`   | Stolen by hypervisor (VMs)    |
//!
//! ## Data source
//!
//! Consumes [`CpuSnapshot`] (from `raptop-core`) which has per-core and
//! global `usr_percent`, `sys_percent`, `idle_percent`, `iowait_percent`,
//! and `steal_percent` fields computed from `/proc/stat` deltas.
//!
//! History `VecDeque<f32>`s are maintained by `SystemCollector`.
//!
//! ## Interactions
//!
//! This widget is **read-only** — no selection or key bindings.
//! It refreshes automatically on each tick.
//!
//! ## Where it's used
//!
//! - **Overview** view — top-left, main CPU panel
//! - **System Detail** view — top section

use std::collections::VecDeque;

use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    symbols,
    text::{Line, Span},
    widgets::{Axis, Block, BorderType, Borders, Chart, Dataset, GraphType, Paragraph},
    Frame,
};

use raptop_core::models::CpuSnapshot;

use crate::theme::Theme;

/// 🎨 Semantic colors for the 5-way CPU breakdown.
///
/// These are fixed RGB values chosen for clarity across all themes:
/// - **Usr** (user-space): bright cyan-green — normal workload
/// - **Sys** (kernel): warm amber/orange — kernel overhead
/// - **Idle**: dim grey — nothing happening
/// - **Iowait**: rose/pink — blocked on disk I/O
/// - **Steal**: soft purple — hypervisor stealing cycles
const USR_COLOR: ratatui::style::Color = ratatui::style::Color::Rgb(0, 220, 180);
const SYS_COLOR: ratatui::style::Color = ratatui::style::Color::Rgb(255, 160, 50);
const IDLE_COLOR: ratatui::style::Color = ratatui::style::Color::Rgb(100, 100, 120);
const IOWAIT_COLOR: ratatui::style::Color = ratatui::style::Color::Rgb(255, 107, 157);
const STEAL_COLOR: ratatui::style::Color = ratatui::style::Color::Rgb(180, 142, 255);

/// 🧠 Render the CPU panel with usr/sys/idle/iowait/steal breakdown.
///
/// Layout (vertical split):
/// - **Top**: Line charts — usr, sys, idle (always shown), plus iowait and
///   steal (shown when terminal is wide enough, ≥100 cols inner width).
/// - **Bottom**: **Braille-dot bar chart** showing current per-core usage.
///   Each bar uses Braille characters for a filigree, minimalist look
///   with sub-character precision at segment boundaries.
#[allow(clippy::too_many_arguments)]
pub fn render_cpu(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    cpu: &CpuSnapshot,
    usr_history: &VecDeque<f32>,
    sys_history: &VecDeque<f32>,
    idle_history: &VecDeque<f32>,
    iowait_history: &VecDeque<f32>,
    steal_history: &VecDeque<f32>,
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
                format!(
                    "(usr:{:.0}% sys:{:.0}% idle:{:.0}%) ",
                    cpu.global_usr_percent, cpu.global_sys_percent, cpu.global_idle_percent
                ),
                Style::default().fg(theme.fg_dim),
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

    // Compute how tall the horizontal bar chart needs to be.
    let bar_area_height = compute_bar_area_height(&cpu.cores, inner.height);

    // Split: top = line charts (history), bottom = horizontal bar chart (current)
    let chunks = Layout::vertical([
        Constraint::Min(5),                  // Line charts get remaining space
        Constraint::Length(bar_area_height), // Bar chart height adapts to core count
    ])
    .split(inner);

    // ─── Breakdown line charts ───────────────────────────────
    render_breakdown_charts(
        frame,
        chunks[0],
        theme,
        usr_history,
        sys_history,
        idle_history,
        iowait_history,
        steal_history,
    );

    // ─── Per-core horizontal segmented bar chart ─────────────
    if chunks[1].height >= 2 && chunks[1].width >= 8 {
        render_segmented_bar_chart(frame, chunks[1], theme, cpu);
    }
}

/// Compute how tall the horizontal bar chart panel should be.
///
/// Each core takes 1 row (`bar_width=1`) with 0 gap between them,
/// plus 1 row for the top border divider. We cap the height to avoid
/// the bar chart consuming the entire panel when core counts are very high.
fn compute_bar_area_height(
    cores: &[raptop_core::models::CpuCoreSnapshot],
    available_height: u16,
) -> u16 {
    let n = cores.len() as u16;
    if n == 0 {
        return 0;
    }
    // 1 row per core + 1 for the border/title line
    let needed = n + 1;
    // Never take more than 60% of the total available height
    let max_height = (available_height * 3) / 5;
    needed.clamp(3, max_height.max(3))
}

/// Render breakdown line charts: always **usr**, **sys**, **idle**;
/// plus **iowait** and **steal** if the panel is wide enough (≥100 cols).
///
/// The 5-chart layout uses a 3+2 split: first row of 3, second row of 2
/// would waste vertical space, so instead we use a single row of 5 equal
/// columns (or 3 if narrow).
#[allow(clippy::too_many_arguments)]
fn render_breakdown_charts(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    usr_history: &VecDeque<f32>,
    sys_history: &VecDeque<f32>,
    idle_history: &VecDeque<f32>,
    iowait_history: &VecDeque<f32>,
    steal_history: &VecDeque<f32>,
) {
    if area.width < 12 || area.height < 3 {
        return;
    }

    // Show 5 charts if we have room (≥100 cols), otherwise 3
    let show_extended = area.width >= 100;

    if show_extended {
        let cols = Layout::horizontal([
            Constraint::Ratio(1, 5),
            Constraint::Ratio(1, 5),
            Constraint::Ratio(1, 5),
            Constraint::Ratio(1, 5),
            Constraint::Ratio(1, 5),
        ])
        .split(area);

        render_single_chart(frame, cols[0], theme, "usr", USR_COLOR, usr_history);
        render_single_chart(frame, cols[1], theme, "sys", SYS_COLOR, sys_history);
        render_single_chart(frame, cols[2], theme, "idle", IDLE_COLOR, idle_history);
        render_single_chart(
            frame,
            cols[3],
            theme,
            "iowait",
            IOWAIT_COLOR,
            iowait_history,
        );
        render_single_chart(frame, cols[4], theme, "steal", STEAL_COLOR, steal_history);
    } else {
        let cols = Layout::horizontal([
            Constraint::Ratio(1, 3),
            Constraint::Ratio(1, 3),
            Constraint::Ratio(1, 3),
        ])
        .split(area);

        render_single_chart(frame, cols[0], theme, "usr", USR_COLOR, usr_history);
        render_single_chart(frame, cols[1], theme, "sys", SYS_COLOR, sys_history);
        render_single_chart(frame, cols[2], theme, "idle", IDLE_COLOR, idle_history);
    }
}

/// Render a single line chart for one metric (usr, sys, idle, iowait, or steal).
///
/// Handles resize resilience by limiting data points to the available
/// chart width (braille resolution: `width * 2`).
fn render_single_chart(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    label: &str,
    color: ratatui::style::Color,
    history: &VecDeque<f32>,
) {
    if area.width < 4 || area.height < 3 {
        return;
    }

    // Usable chart width (reserve ~5 cols for y-axis labels).
    let usable_width = (area.width.saturating_sub(5)) as usize;
    let max_points = (usable_width * 2).max(2);

    let data = tail_as_points(history, max_points);

    if data.is_empty() {
        // Show placeholder when no data yet
        let block = Block::default()
            .title(Span::styled(
                format!(" {label} "),
                Style::default().fg(color).add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Plain)
            .border_style(Style::default().fg(theme.border));
        frame.render_widget(block, area);
        return;
    }

    let x_max = data.last().map(|p| p.0).unwrap_or(1.0).max(1.0);

    // Current value for the title
    let current = history.back().copied().unwrap_or(0.0);

    let title_line = Line::from(vec![
        Span::styled(
            format!(" {label} "),
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!("{current:.0}% "), Style::default().fg(color)),
    ]);

    let datasets = vec![Dataset::default()
        .name(label)
        .marker(symbols::Marker::Braille)
        .graph_type(GraphType::Line)
        .style(Style::default().fg(color))
        .data(&data)];

    let chart = Chart::new(datasets)
        .block(
            Block::default()
                .title(title_line)
                .borders(Borders::ALL)
                .border_type(BorderType::Plain)
                .border_style(Style::default().fg(theme.border)),
        )
        .x_axis(
            Axis::default()
                .bounds([0.0, x_max])
                .style(Style::default().fg(theme.fg_dim)),
        )
        .y_axis(
            Axis::default()
                .bounds([0.0, 100.0])
                .labels(["0", "50", "100"])
                .style(Style::default().fg(theme.fg_dim)),
        );

    frame.render_widget(chart, area);
}

/// Render a **Braille-dot bar chart** for per-core CPU usage.
///
/// Each core gets one row. The bar uses Braille Unicode characters
/// (`⣿`, `⡇`, `⠃`, etc.) for a filigree, minimalist look — much
/// lighter than solid block chars. Each Braille cell is a 2×4 dot
/// grid, giving sub-character resolution for the bar endpoints.
///
/// Segments are color-coded:
/// - **Usr** (cyan-green): user-space CPU time
/// - **Sys** (amber): kernel/system CPU time
/// - **Iowait** (rose): blocked on disk I/O
/// - **Steal** (purple): hypervisor-stolen
/// - **Idle**: empty (no dots)
///
/// Uses manual `Paragraph` rendering for full control over per-segment
/// Braille coloring — ratatui's `BarChart` doesn't support this.
fn render_segmented_bar_chart(frame: &mut Frame, area: Rect, theme: &Theme, cpu: &CpuSnapshot) {
    if cpu.cores.is_empty() {
        return;
    }

    let block = Block::default()
        .title(Span::styled(
            " Cores ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::TOP)
        .border_style(theme.border_style());

    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.width < 10 || inner.height < 1 {
        return;
    }

    // How many cores can we show in the available rows?
    let visible_cores = (inner.height as usize).min(cpu.cores.len());

    for (i, core) in cpu.cores.iter().take(visible_cores).enumerate() {
        let row_area = Rect {
            x: inner.x,
            y: inner.y + i as u16,
            width: inner.width,
            height: 1,
        };

        let line = build_braille_bar_line(core, row_area.width, cpu.cores.len(), theme);
        let paragraph = Paragraph::new(line);
        frame.render_widget(paragraph, row_area);
    }
}

/// Braille characters for horizontal bar rendering.
///
/// We use the left column of a Braille cell (dots 1,2,3 = bits 0,1,2)
/// to create a vertical "fill" within one character cell. The Braille
/// block `0x2800` is the empty cell; adding dots fills it progressively.
///
/// For a horizontal bar, we use full-width Braille: `⣿` (all 8 dots)
/// for a fully filled cell, and partial fills for the fractional edge.
/// The left half of the braille cell (column 1: dots 1,2,3,7) gives
/// 4 levels of vertical fill per character.
///
/// Horizontal braille bars using left-column dots for fractional edges:
/// - 0 dots  = `⠀` (empty braille space, U+2800)
/// - 1 dot   = `⢀` (dot-7, bottom-right, U+2880) — ~25% fill
/// - 2 dots  = `⣀` (dots 7+8, bottom row, U+28C0) — ~50% fill
/// - 3 dots  = `⣠` (dots 6+7+8, U+28E0) — ~75% fill  
/// - 4 dots  = `⣰` (dots 4+6+7+8, U+28F0) — ~87% fill
/// - full    = `⣿` (all dots, U+28FF) — 100% fill
const BRAILLE_FULL: char = '⣿';
const BRAILLE_EMPTY: char = '⠀';

/// Fractional braille characters for sub-cell bar edges.
/// Index 0 = empty, 1..4 = progressively more filled.
const BRAILLE_FRAC: [char; 5] = [
    '⠀', // 0/4
    '⢀', // 1/4
    '⣀', // 2/4
    '⣠', // 3/4
    '⣰', // 4/4 (almost full, use BRAILLE_FULL for truly full)
];

/// Build a single-line `Line` for one core's Braille-dot bar.
///
/// Layout of the line:
/// ```text
/// C00 ⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣿⣠⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀ 40/15%  55%
///     └─ usr ──┘└ sys ┘↑              └ percentages ┘
///                      └ fractional edge
/// ```
///
/// - **Core label** (left, dimmed)
/// - **Usr segment** in Braille dots (USR_COLOR)
/// - **Sys segment** in Braille dots (SYS_COLOR)
/// - **Iowait segment** (if >0.5%) in Braille dots (IOWAIT_COLOR)
/// - **Steal segment** (if >0.5%) in Braille dots (STEAL_COLOR)
/// - **Empty space** as Braille empty `⠀` (IDLE_COLOR)
/// - **Percentage text** (right-aligned)
fn build_braille_bar_line(
    core: &raptop_core::models::CpuCoreSnapshot,
    total_width: u16,
    core_count: usize,
    theme: &Theme,
) -> Line<'static> {
    let w = total_width as usize;

    // Core label: "C00" for >16 cores, "cpu0" trimmed otherwise
    let label = if core_count > 16 {
        let num: String = core.name.chars().filter(|c| c.is_ascii_digit()).collect();
        format!("{num:>2} ")
    } else {
        let short = core.name.replace("cpu", "");
        format!("{short:>3} ")
    };
    let label_len = label.len();

    // Percentage suffix — compact format
    let total_used = core.usr_percent + core.sys_percent + core.iowait_percent + core.steal_percent;
    let mut pct_parts = format!(" {:.0}%", total_used);
    if core.iowait_percent >= 0.5 {
        pct_parts = format!(" iow:{:.0}{pct_parts}", core.iowait_percent);
    }
    if core.steal_percent >= 0.5 {
        pct_parts = format!(" stl:{:.0}{pct_parts}", core.steal_percent);
    }
    let pct_len = pct_parts.len();

    // Bar width in characters
    let bar_width = w.saturating_sub(label_len + pct_len);
    if bar_width == 0 {
        return Line::from(vec![
            Span::styled(label, Style::default().fg(theme.fg_dim)),
            Span::styled(pct_parts, Style::default().fg(theme.fg)),
        ]);
    }

    // Convert percentages to fractional positions within bar_width.
    // We use 4 sub-positions per character for the fractional edge.
    let slots = bar_width * 4; // total sub-slots
    let usr_slots = ((core.usr_percent as f64 / 100.0) * slots as f64).round() as usize;
    let sys_slots = ((core.sys_percent as f64 / 100.0) * slots as f64).round() as usize;
    let iow_slots = ((core.iowait_percent as f64 / 100.0) * slots as f64).round() as usize;
    let stl_slots = ((core.steal_percent as f64 / 100.0) * slots as f64).round() as usize;

    // Segments: (slots, color)
    let segments: &[(usize, ratatui::style::Color)] = &[
        (usr_slots, USR_COLOR),
        (sys_slots, SYS_COLOR),
        (iow_slots, IOWAIT_COLOR),
        (stl_slots, STEAL_COLOR),
    ];

    let mut spans = Vec::with_capacity(8);
    spans.push(Span::styled(label, Style::default().fg(theme.fg_dim)));

    let mut chars_used = 0usize;

    for &(slot_count, color) in segments {
        if slot_count == 0 {
            spans.push(Span::styled(String::new(), Style::default().fg(color)));
            continue;
        }

        let full_chars = slot_count / 4;
        let remainder = slot_count % 4;

        let mut s = String::with_capacity(full_chars + 1);
        for _ in 0..full_chars.min(bar_width.saturating_sub(chars_used)) {
            s.push(BRAILLE_FULL);
            chars_used += 1;
        }
        // Fractional edge character
        if remainder > 0 && chars_used < bar_width {
            s.push(BRAILLE_FRAC[remainder]);
            chars_used += 1;
        }

        spans.push(Span::styled(s, Style::default().fg(color)));
    }

    // Fill remaining with empty braille
    if chars_used < bar_width {
        let empty_count = bar_width - chars_used;
        let empty_str: String = std::iter::repeat_n(BRAILLE_EMPTY, empty_count).collect();
        spans.push(Span::styled(empty_str, Style::default().fg(IDLE_COLOR)));
    }

    spans.push(Span::styled(
        pct_parts,
        Style::default().fg(theme.fg).add_modifier(Modifier::DIM),
    ));

    Line::from(spans)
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
    fn test_compute_bar_area_height_various_cores() {
        let make_cores = |n: usize| -> Vec<CpuCoreSnapshot> {
            (0..n)
                .map(|i| CpuCoreSnapshot {
                    name: format!("cpu{i}"),
                    usage_percent: 0.0,
                    usr_percent: 0.0,
                    sys_percent: 0.0,
                    idle_percent: 100.0,
                    iowait_percent: 0.0,
                    steal_percent: 0.0,
                    frequency_mhz: 0,
                })
                .collect()
        };

        // 0 cores -> 0 height
        assert_eq!(compute_bar_area_height(&make_cores(0), 40), 0);

        // 4 cores: 4+1 = 5, clamped to min 3
        assert_eq!(compute_bar_area_height(&make_cores(4), 40), 5);

        // 8 cores: 8+1 = 9
        assert_eq!(compute_bar_area_height(&make_cores(8), 40), 9);

        // 1 core: 1+1 = 2, clamped up to 3
        assert_eq!(compute_bar_area_height(&make_cores(1), 40), 3);

        // 30 cores with only 40 rows available: 31 needed, but capped at 60% of 40 = 24
        assert_eq!(compute_bar_area_height(&make_cores(30), 40), 24);
    }

    #[test]
    fn test_cpu_color_gradient_matches_theme() {
        let theme = Theme::cyberpunk();
        assert_eq!(theme.cpu_color_for_percent(10.0), theme.cpu_low);
        assert_eq!(theme.cpu_color_for_percent(50.0), theme.cpu_mid);
        assert_eq!(theme.cpu_color_for_percent(90.0), theme.cpu_high);
    }

    #[test]
    fn test_build_braille_bar_line_basic() {
        let core = CpuCoreSnapshot {
            name: "cpu0".to_string(),
            usage_percent: 42.0,
            usr_percent: 30.0,
            sys_percent: 12.0,
            idle_percent: 56.0,
            iowait_percent: 1.0,
            steal_percent: 1.0,
            frequency_mhz: 3600,
        };
        let theme = Theme::cyberpunk();
        let line = build_braille_bar_line(&core, 60, 4, &theme);
        // Should have spans: label, usr, sys, iowait, steal, empty, pct
        assert!(line.spans.len() >= 6);
        // First span is the label
        assert!(line.spans[0].content.contains("0"));
    }

    #[test]
    fn test_build_braille_bar_line_no_iowait_steal() {
        let core = CpuCoreSnapshot {
            name: "cpu0".to_string(),
            usage_percent: 42.0,
            usr_percent: 30.0,
            sys_percent: 12.0,
            idle_percent: 58.0,
            iowait_percent: 0.0,
            steal_percent: 0.0,
            frequency_mhz: 3600,
        };
        let theme = Theme::cyberpunk();
        let line = build_braille_bar_line(&core, 60, 4, &theme);
        // iowait and steal segments should be empty strings
        assert_eq!(line.spans[3].content.as_ref(), "");
        assert_eq!(line.spans[4].content.as_ref(), "");
    }

    #[test]
    fn test_build_braille_bar_line_narrow() {
        let core = CpuCoreSnapshot {
            name: "cpu0".to_string(),
            usage_percent: 80.0,
            usr_percent: 60.0,
            sys_percent: 20.0,
            idle_percent: 20.0,
            iowait_percent: 0.0,
            steal_percent: 0.0,
            frequency_mhz: 3600,
        };
        let theme = Theme::cyberpunk();
        // Very narrow — should still produce a valid line
        let line = build_braille_bar_line(&core, 10, 4, &theme);
        assert!(!line.spans.is_empty());
    }

    #[test]
    fn test_build_braille_bar_line_many_cores() {
        let core = CpuCoreSnapshot {
            name: "cpu15".to_string(),
            usage_percent: 50.0,
            usr_percent: 35.0,
            sys_percent: 15.0,
            idle_percent: 50.0,
            iowait_percent: 0.0,
            steal_percent: 0.0,
            frequency_mhz: 2800,
        };
        let theme = Theme::cyberpunk();
        // When core_count > 16, label uses numeric-only format
        let line = build_braille_bar_line(&core, 60, 32, &theme);
        // Label should be "15 " (numeric only)
        assert!(line.spans[0].content.contains("15"));
    }

    #[test]
    fn test_build_braille_bar_iowait_steal_shown_in_pct() {
        let core = CpuCoreSnapshot {
            name: "cpu0".to_string(),
            usage_percent: 50.0,
            usr_percent: 20.0,
            sys_percent: 10.0,
            idle_percent: 60.0,
            iowait_percent: 5.0,
            steal_percent: 5.0,
            frequency_mhz: 3000,
        };
        let theme = Theme::cyberpunk();
        let line = build_braille_bar_line(&core, 80, 4, &theme);
        // The last span (pct text) should include iow: and stl: labels
        let pct_text = &line.spans.last().unwrap().content;
        assert!(pct_text.contains("iow:"));
        assert!(pct_text.contains("stl:"));
    }

    #[test]
    fn test_braille_full_bar_uses_full_chars() {
        let core = CpuCoreSnapshot {
            name: "cpu0".to_string(),
            usage_percent: 100.0,
            usr_percent: 100.0,
            sys_percent: 0.0,
            idle_percent: 0.0,
            iowait_percent: 0.0,
            steal_percent: 0.0,
            frequency_mhz: 3000,
        };
        let theme = Theme::cyberpunk();
        let line = build_braille_bar_line(&core, 40, 4, &theme);
        // usr segment (span[1]) should be all BRAILLE_FULL chars
        let usr_content = &line.spans[1].content;
        assert!(usr_content.chars().all(|c| c == BRAILLE_FULL));
    }

    #[test]
    fn test_braille_empty_bar() {
        let core = CpuCoreSnapshot {
            name: "cpu0".to_string(),
            usage_percent: 0.0,
            usr_percent: 0.0,
            sys_percent: 0.0,
            idle_percent: 100.0,
            iowait_percent: 0.0,
            steal_percent: 0.0,
            frequency_mhz: 800,
        };
        let theme = Theme::cyberpunk();
        let line = build_braille_bar_line(&core, 40, 4, &theme);
        // usr and sys spans should be empty
        assert_eq!(line.spans[1].content.as_ref(), "");
        assert_eq!(line.spans[2].content.as_ref(), "");
    }
}
