//! # 🧠 CPU Widget — usr/sys/idle/iowait/steal Breakdown
//!
//! ## What it does
//!
//! Renders a **comprehensive CPU breakdown** with two visualization layers:
//!
//! - **Top**: Up to **five** side-by-side line charts showing global time
//!   series histories for user-space, system/kernel, idle, I/O-wait, and
//!   steal (hypervisor-stolen) CPU time. A series that has never left zero is
//!   left out — `steal` on bare metal plots an empty chart forever — and when
//!   terminal width is limited the remaining series share one combined chart.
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
    style::{Color, Modifier, Style},
    symbols,
    text::{Line, Span},
    widgets::{Axis, Block, BorderType, Borders, Chart, Dataset, GraphType, Paragraph},
    Frame,
};

use raptop_core::models::{CoreTopology, CoreType, CpuSnapshot, CpuTopology};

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

/// Soft teal tint for E-core labels to visually distinguish them from P-cores.
const ECORE_LABEL_COLOR: ratatui::style::Color = ratatui::style::Color::Rgb(100, 200, 210);

/// 🧠 Render the CPU panel with usr/sys/idle/iowait/steal breakdown.
///
/// Layout (vertical split):
/// - **Top**: Line charts — usr, sys and idle, plus iowait and steal once
///   those have shown any activity; side by side when the panel is wide
///   enough for ~20 columns each, otherwise combined into one chart.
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
    topology: Option<&CpuTopology>,
    show_idle: bool,
) {
    // Build topology-aware core/cache info for the title.
    let topo_info = match topology {
        Some(t) if t.is_hybrid => {
            let l3 = format_cache_size(t.total_l3_kb);
            format!("({}P+{}E, L3:{l3}) ", t.p_core_count, t.e_core_count)
        }
        Some(t) if t.total_l3_kb > 0 => {
            let threads = cpu.cores.len();
            let phys = t.p_core_count + t.e_core_count;
            let l3 = format_cache_size(t.total_l3_kb);
            if threads != phys {
                format!("({phys}C/{threads}T, L3:{l3}) ")
            } else {
                format!("({phys}C, L3:{l3}) ")
            }
        }
        _ => {
            format!("({} cores) ", cpu.cores.len())
        }
    };

    let block = Block::default()
        .title(Line::from({
            let mut spans = vec![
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
                Span::styled(topo_info, Style::default().fg(theme.fg_dim)),
            ];

            // Throttle indicator
            if cpu.throttle.available {
                if cpu.throttle.is_active {
                    spans.push(Span::styled(
                        "🔥 THROTTLED ",
                        Style::default()
                            .fg(ratatui::style::Color::Rgb(247, 118, 142))
                            .add_modifier(Modifier::BOLD),
                    ));
                } else if cpu.throttle.package_throttle_count > 0 {
                    spans.push(Span::styled(
                        format!(
                            "⚡ {}ev/{}",
                            cpu.throttle.package_throttle_count,
                            format_throttle_time(cpu.throttle.package_throttle_total_time_ms),
                        ),
                        Style::default().fg(ratatui::style::Color::Rgb(224, 175, 104)),
                    ));
                    spans.push(Span::raw(" "));
                }
            }

            spans
        }))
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
        show_idle,
    );

    // ─── Per-core horizontal segmented bar chart ─────────────
    if chunks[1].height >= 2 && chunks[1].width >= 8 {
        render_segmented_bar_chart(frame, chunks[1], theme, cpu, topology);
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

/// Render breakdown line charts: **usr**, **sys**, optionally **idle**, **iowait**, and **steal**
/// as separate side-by-side charts when the panel is wide enough.
/// Otherwise, renders a single combined chart with all datasets overlaid as
/// colored lines.
///
/// Render only the per-core CPU bar chart in a bordered panel.
///
/// This is the bar chart portion of [`render_cpu`] without the line charts,
/// useful for layouts that render bars and charts in separate areas.
pub fn render_cpu_bars(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    cpu: &CpuSnapshot,
    topology: Option<&CpuTopology>,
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
        ]))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style());

    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.width < 8 || inner.height < 2 {
        return;
    }

    render_segmented_bar_chart(frame, inner, theme, cpu, topology);
}

/// Render per-core CPU bar chart without a border.
///
/// Use this when embedding inside a shared container block.
pub fn render_cpu_bars_borderless(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    cpu: &CpuSnapshot,
    topology: Option<&CpuTopology>,
) {
    if area.width < 8 || area.height < 2 {
        return;
    }
    render_segmented_bar_chart_inner(frame, area, theme, cpu, topology, false);
}

/// Render only the CPU usage line charts (usr/sys/idle/iowait/steal) in a bordered panel.
///
/// This is the chart portion of [`render_cpu`] without the per-core bar chart,
/// useful for layouts that render bars and charts in separate areas.
#[allow(clippy::too_many_arguments)]
pub fn render_cpu_charts(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    usr_history: &VecDeque<f32>,
    sys_history: &VecDeque<f32>,
    idle_history: &VecDeque<f32>,
    iowait_history: &VecDeque<f32>,
    steal_history: &VecDeque<f32>,
    show_idle: bool,
) {
    let block = Block::default()
        .title(Line::from(vec![Span::styled(
            " 📈 CPU Usage ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        )]))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style());

    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.width < 8 || inner.height < 3 {
        return;
    }

    render_breakdown_charts(
        frame,
        inner,
        theme,
        usr_history,
        sys_history,
        idle_history,
        iowait_history,
        steal_history,
        show_idle,
    );
}

/// Render CPU usage line charts without a border.
///
/// Use this when embedding inside a shared container block.
#[allow(clippy::too_many_arguments)]
pub fn render_cpu_charts_borderless(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    usr_history: &VecDeque<f32>,
    sys_history: &VecDeque<f32>,
    idle_history: &VecDeque<f32>,
    iowait_history: &VecDeque<f32>,
    steal_history: &VecDeque<f32>,
    show_idle: bool,
) {
    if area.width < 8 || area.height < 3 {
        return;
    }
    render_breakdown_charts(
        frame,
        area,
        theme,
        usr_history,
        sys_history,
        idle_history,
        iowait_history,
        steal_history,
        show_idle,
    );
}

/// Render the per-core breakdown charts as side-by-side or combined line charts.
///
/// When `show_idle` is `false`, the idle chart is omitted entirely.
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
    show_idle: bool,
) {
    if area.width < 12 || area.height < 3 {
        return;
    }

    let series = visible_series(
        usr_history,
        sys_history,
        idle_history,
        iowait_history,
        steal_history,
        show_idle,
    );

    // Each chart needs about 20 cells before its axis labels crowd the plot.
    let min_wide_width = series.len() as u16 * 20;

    if area.width >= min_wide_width {
        // Wide: separate charts side-by-side
        let panel_count = series.len() as u32;
        let constraints: Vec<Constraint> = (0..panel_count)
            .map(|_| Constraint::Ratio(1, panel_count))
            .collect();
        let cols = Layout::horizontal(constraints).split(area);

        for (i, (label, color, history)) in series.iter().enumerate() {
            render_single_chart(frame, cols[i], theme, label, *color, history);
        }
    } else {
        // Not wide enough for separate panels: single combined chart
        render_combined_chart(
            frame,
            area,
            theme,
            usr_history,
            sys_history,
            idle_history,
            iowait_history,
            steal_history,
            show_idle,
        );
    }
}

/// Pick the breakdown series worth plotting.
///
/// `usr` and `sys` are always shown, and `idle` follows the user's setting.
/// `iowait` and `steal` are dropped while they have never left zero: on a
/// laptop, `steal` is zero forever (there is no hypervisor to steal cycles),
/// and an empty chart occupying a fifth of the panel says nothing while
/// crowding the charts that do. A series reappears as soon as its history
/// holds a non-zero sample, so a spike is never hidden.
fn visible_series<'a>(
    usr_history: &'a VecDeque<f32>,
    sys_history: &'a VecDeque<f32>,
    idle_history: &'a VecDeque<f32>,
    iowait_history: &'a VecDeque<f32>,
    steal_history: &'a VecDeque<f32>,
    show_idle: bool,
) -> Vec<(&'static str, Color, &'a VecDeque<f32>)> {
    let has_activity = |history: &VecDeque<f32>| history.iter().any(|&v| v > 0.0);

    let mut series: Vec<(&'static str, Color, &VecDeque<f32>)> = vec![
        ("usr", USR_COLOR, usr_history),
        ("sys", SYS_COLOR, sys_history),
    ];
    if show_idle {
        series.push(("idle", IDLE_COLOR, idle_history));
    }
    if has_activity(iowait_history) {
        series.push(("iowait", IOWAIT_COLOR, iowait_history));
    }
    if has_activity(steal_history) {
        series.push(("steal", STEAL_COLOR, steal_history));
    }
    series
}

/// Render a single combined chart with CPU metrics overlaid as colored lines.
///
/// Used when the terminal is too narrow for side-by-side charts.
/// The title contains colored labels for each dataset.
/// When `show_idle` is `false`, the idle dataset is omitted.
#[allow(clippy::too_many_arguments)]
fn render_combined_chart(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    usr_history: &VecDeque<f32>,
    sys_history: &VecDeque<f32>,
    idle_history: &VecDeque<f32>,
    iowait_history: &VecDeque<f32>,
    steal_history: &VecDeque<f32>,
    show_idle: bool,
) {
    if area.width < 8 || area.height < 3 {
        return;
    }

    let usable_width = (area.width.saturating_sub(5)) as usize;
    let max_points = (usable_width * 2).max(2);

    let usr_data = tail_as_points(usr_history, max_points);
    let sys_data = tail_as_points(sys_history, max_points);
    let idle_data = if show_idle {
        tail_as_points(idle_history, max_points)
    } else {
        Vec::new()
    };
    let iow_data = tail_as_points(iowait_history, max_points);
    let stl_data = tail_as_points(steal_history, max_points);

    let x_max = usr_data.last().map(|p| p.0).unwrap_or(1.0).max(1.0);

    // Build colored title labels
    let mut title_spans = vec![
        Span::styled(
            " usr",
            Style::default().fg(USR_COLOR).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            " sys",
            Style::default().fg(SYS_COLOR).add_modifier(Modifier::BOLD),
        ),
    ];
    if show_idle {
        title_spans.push(Span::styled(
            " idle",
            Style::default().fg(IDLE_COLOR).add_modifier(Modifier::BOLD),
        ));
    }
    title_spans.push(Span::styled(
        " iow",
        Style::default()
            .fg(IOWAIT_COLOR)
            .add_modifier(Modifier::BOLD),
    ));
    title_spans.push(Span::styled(
        " stl ",
        Style::default()
            .fg(STEAL_COLOR)
            .add_modifier(Modifier::BOLD),
    ));
    let title_line = Line::from(title_spans);

    let mut datasets = Vec::with_capacity(5);

    // Add datasets in back-to-front order so more important ones draw on top.
    // No `.name()` — the colored title labels already serve as the legend.
    if !stl_data.is_empty() {
        datasets.push(
            Dataset::default()
                .marker(symbols::Marker::Braille)
                .graph_type(GraphType::Line)
                .style(Style::default().fg(STEAL_COLOR))
                .data(&stl_data),
        );
    }
    if !iow_data.is_empty() {
        datasets.push(
            Dataset::default()
                .marker(symbols::Marker::Braille)
                .graph_type(GraphType::Line)
                .style(Style::default().fg(IOWAIT_COLOR))
                .data(&iow_data),
        );
    }
    if !idle_data.is_empty() && show_idle {
        datasets.push(
            Dataset::default()
                .marker(symbols::Marker::Braille)
                .graph_type(GraphType::Line)
                .style(Style::default().fg(IDLE_COLOR))
                .data(&idle_data),
        );
    }
    if !sys_data.is_empty() {
        datasets.push(
            Dataset::default()
                .marker(symbols::Marker::Braille)
                .graph_type(GraphType::Line)
                .style(Style::default().fg(SYS_COLOR))
                .data(&sys_data),
        );
    }
    if !usr_data.is_empty() {
        datasets.push(
            Dataset::default()
                .marker(symbols::Marker::Braille)
                .graph_type(GraphType::Line)
                .style(Style::default().fg(USR_COLOR))
                .data(&usr_data),
        );
    }

    if datasets.is_empty() {
        let block = Block::default()
            .title(title_line)
            .borders(Borders::ALL)
            .border_type(BorderType::Plain)
            .border_style(Style::default().fg(theme.border));
        frame.render_widget(block, area);
        return;
    }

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
/// **Adaptive multi-column layout**: When the available height is not
/// sufficient to show all cores in a single column, the bars are spread
/// over as many (narrower) columns as it takes — see [`core_grid`]. If the
/// panel is too small even for that, the last slot reports how many cores
/// were left out.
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
fn render_segmented_bar_chart(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    cpu: &CpuSnapshot,
    topology: Option<&CpuTopology>,
) {
    render_segmented_bar_chart_inner(frame, area, theme, cpu, topology, true);
}

fn render_segmented_bar_chart_inner(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    cpu: &CpuSnapshot,
    topology: Option<&CpuTopology>,
    show_header: bool,
) {
    if cpu.cores.is_empty() {
        return;
    }

    let inner = if show_header {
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
        inner
    } else {
        area
    };

    if inner.width < 10 || inner.height < 1 {
        return;
    }

    let core_count = cpu.cores.len();
    let rows = inner.height as usize;

    // Lay the bars out so every core is visible, or say how many are not.
    let grid = core_grid(core_count, rows, inner.width);
    let num_cols = grid.columns;
    let col_width = inner.width / num_cols as u16;
    let rows_per_col = grid.rows_per_column;
    let slot_area = |slot: usize| {
        let col = slot / rows_per_col;
        let row = slot % rows_per_col;
        Rect {
            x: inner.x + (col as u16 * col_width),
            y: inner.y + row as u16,
            width: if col == num_cols - 1 {
                // Last column gets remaining width to avoid 1-char gaps.
                inner.width - (col as u16 * col_width)
            } else {
                col_width
            },
            height: 1,
        }
    };

    // Build ordered list of core indices: topology-sorted if available, else natural.
    let ordered: Vec<usize> = topology
        .filter(|t| t.sorted_indices.len() == core_count)
        .map(|t| t.sorted_indices.clone())
        .unwrap_or_else(|| (0..core_count).collect());

    // Pre-compute the maximum label width so all bars start at the same column.
    let max_label_width = ordered
        .iter()
        .filter_map(|&lid| {
            let c = cpu.cores.get(lid)?;
            let tc = topology.and_then(|t| t.cores.get(lid));
            let (lbl, _) = build_core_label(c, core_count, theme, topology, tc);
            Some(lbl.len())
        })
        .max()
        .unwrap_or(0);

    for (i, &logical_id) in ordered.iter().take(grid.shown).enumerate() {
        let core = match cpu.cores.get(logical_id) {
            Some(c) => c,
            None => continue,
        };
        let topo_core = topology.and_then(|t| t.cores.get(logical_id));
        let row_area = slot_area(i);

        let line = build_braille_bar_line(
            core,
            row_area.width,
            core_count,
            theme,
            topology,
            topo_core,
            max_label_width,
        );
        let paragraph = Paragraph::new(line);
        frame.render_widget(paragraph, row_area);
    }

    if grid.shown < core_count {
        let note = Paragraph::new(Span::styled(
            format!(" +{} more", core_count - grid.shown),
            Style::default()
                .fg(theme.fg_dim)
                .add_modifier(Modifier::ITALIC),
        ));
        frame.render_widget(note, slot_area(grid.shown));
    }
}

/// Narrowest column a core bar still reads in: label, a few cells of bar,
/// and the percentage.
const MIN_CORE_COLUMN_WIDTH: u16 = 12;

/// How the per-core bars are laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CoreGrid {
    /// Number of side-by-side columns.
    columns: usize,
    /// Bars per column (the last column may hold fewer).
    rows_per_column: usize,
    /// How many cores get a bar. When this is less than the core count,
    /// the slot after the last bar says how many were left out.
    shown: usize,
}

/// Lay out `core_count` bars in `available_rows` × `available_width` cells.
///
/// Uses as few columns as hold every core, letting them get as narrow as
/// [`MIN_CORE_COLUMN_WIDTH`]. If even that is not enough, every slot but the
/// last is filled and the last one is kept for a "+N more" note — cores
/// silently missing from the chart would read as cores that do not exist.
fn core_grid(core_count: usize, available_rows: usize, available_width: u16) -> CoreGrid {
    let rows = available_rows.max(1);
    if core_count <= rows {
        return CoreGrid {
            columns: 1,
            rows_per_column: core_count.max(1),
            shown: core_count,
        };
    }
    let max_columns = usize::from(available_width / MIN_CORE_COLUMN_WIDTH).max(1);
    let needed_columns = core_count.div_ceil(rows);
    if needed_columns <= max_columns {
        return CoreGrid {
            columns: needed_columns,
            rows_per_column: core_count.div_ceil(needed_columns),
            shown: core_count,
        };
    }
    CoreGrid {
        columns: max_columns,
        rows_per_column: rows,
        shown: (max_columns * rows).saturating_sub(1),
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
    topology: Option<&CpuTopology>,
    topo_core: Option<&CoreTopology>,
    max_label_width: usize,
) -> Line<'static> {
    let w = total_width as usize;

    // ─── Core label ──────────────────────────────────────────
    let (raw_label, label_color) = build_core_label(core, core_count, theme, topology, topo_core);

    // Pad with leading spaces so all labels in the column have the same width.
    let label = if max_label_width > raw_label.len() {
        format!("{:>width$}", raw_label, width = max_label_width)
    } else {
        raw_label
    };
    let label_len = label.len();

    // Percentage suffix — just total usage, clean and minimal.
    // iowait/steal are visible as colored bar segments.
    let total_used = core.usr_percent + core.sys_percent + core.iowait_percent + core.steal_percent;
    let pct_parts = format!(" {:3.0}%", total_used);
    let pct_len = pct_parts.len();

    // Bar width in characters
    let bar_width = w.saturating_sub(label_len + pct_len);
    if bar_width == 0 {
        return Line::from(vec![
            Span::styled(label, Style::default().fg(label_color)),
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

    // Clamp total slots so rounding never exceeds the bar width.
    let total_slots = (usr_slots + sys_slots + iow_slots + stl_slots).min(slots);
    let scale = if (usr_slots + sys_slots + iow_slots + stl_slots) > slots {
        total_slots as f64 / (usr_slots + sys_slots + iow_slots + stl_slots) as f64
    } else {
        1.0
    };
    let usr_slots = (usr_slots as f64 * scale).round() as usize;
    let sys_slots = (sys_slots as f64 * scale).round() as usize;
    let iow_slots = (iow_slots as f64 * scale).round() as usize;
    // Give steal whatever remains to avoid further rounding drift.
    let stl_slots = total_slots.saturating_sub(usr_slots + sys_slots + iow_slots);

    // Segments: (slots, color)
    let segments: &[(usize, ratatui::style::Color)] = &[
        (usr_slots, USR_COLOR),
        (sys_slots, SYS_COLOR),
        (iow_slots, IOWAIT_COLOR),
        (stl_slots, STEAL_COLOR),
    ];

    let mut spans = Vec::with_capacity(8);
    spans.push(Span::styled(label, Style::default().fg(label_color)));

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
        // Round up any fractional remainder to a full braille character.
        if remainder > 0 && chars_used < bar_width {
            s.push(BRAILLE_FULL);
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

/// Format a cache size in KiB as a compact human-readable string.
///
/// - `12288` KiB -> `"12M"`
/// - `1536` KiB -> `"1.5M"`
/// - `512` KiB -> `"512K"`
fn format_cache_size(kb: u32) -> String {
    if kb >= 1024 {
        let mb = kb as f64 / 1024.0;
        if (mb - mb.round()).abs() < 0.05 {
            format!("{}M", mb.round() as u32)
        } else {
            format!("{mb:.1}M")
        }
    } else {
        format!("{kb}K")
    }
}

/// Format a throttle duration in milliseconds to a human-readable string.
fn format_throttle_time(ms: u64) -> String {
    let s = ms / 1000;
    if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m{}s", s / 60, s % 60)
    } else if s < 86400 {
        format!("{}h{}m", s / 3600, (s % 3600) / 60)
    } else {
        format!("{}d{}h", s / 86400, (s % 86400) / 3600)
    }
}

/// Build the core label text and color for a single core.
///
/// Adaptive labels based on topology:
/// - **Hybrid**: `P0a P0b P1a P1b ... E0 E1 E2`
/// - **Homogeneous + SMT**: `C0a C0b C1a C1b ...`
/// - **No SMT**: `C0 C1 C2 ...`
/// - **Fallback** (no topology): `"C00"` or short cpu number
///
/// Returns `(label_string, label_color)`. The label includes a trailing space.
fn build_core_label(
    core: &raptop_core::models::CpuCoreSnapshot,
    core_count: usize,
    theme: &Theme,
    topology: Option<&CpuTopology>,
    topo_core: Option<&CoreTopology>,
) -> (String, ratatui::style::Color) {
    match (topology, topo_core) {
        (Some(topo), Some(tc)) if topo.is_hybrid => {
            let prefix = match tc.core_type {
                CoreType::Performance => "P",
                CoreType::Efficiency => "E",
                CoreType::Unknown => "C",
            };
            let group_index = compute_group_index(topo, tc);
            let lbl = if tc.smt_siblings.len() > 1 {
                let suffix = if tc.is_smt_primary { 'a' } else { 'b' };
                format!("{prefix}{group_index}{suffix} ")
            } else {
                format!("{prefix}{group_index} ")
            };
            let color = match tc.core_type {
                CoreType::Efficiency => ECORE_LABEL_COLOR,
                _ => theme.fg_dim,
            };
            (lbl, color)
        }
        (Some(_topo), Some(tc)) if tc.smt_siblings.len() > 1 => {
            let group_index = compute_group_index_homogeneous(tc);
            let suffix = if tc.is_smt_primary { 'a' } else { 'b' };
            (format!("C{group_index}{suffix} "), theme.fg_dim)
        }
        (Some(_topo), Some(tc)) => {
            let group_index = compute_group_index_homogeneous(tc);
            (format!("C{group_index} "), theme.fg_dim)
        }
        _ => {
            let lbl = if core_count > 16 {
                let num: String = core.name.chars().filter(|c| c.is_ascii_digit()).collect();
                format!("{num:>2} ")
            } else {
                let short = core.name.replace("cpu", "");
                format!("{short:>3} ")
            };
            (lbl, theme.fg_dim)
        }
    }
}

/// Compute the 0-based index of a core within its type group (P or E) on a hybrid CPU.
///
/// For example, if P-cores have physical IDs [0,1,4,5] and E-cores have [8,9,10,11],
/// then P-core with physical_core_id=4 gets group_index=2 and E-core with
/// physical_core_id=10 gets group_index=2.
fn compute_group_index(topo: &CpuTopology, tc: &CoreTopology) -> usize {
    // Collect unique physical core IDs for the same core type, sorted.
    let mut phys_ids: Vec<u32> = topo
        .cores
        .iter()
        .filter(|c| c.core_type == tc.core_type && c.is_smt_primary)
        .map(|c| c.physical_core_id)
        .collect();
    phys_ids.sort_unstable();
    phys_ids.dedup();
    phys_ids
        .iter()
        .position(|&id| id == tc.physical_core_id)
        .unwrap_or(0)
}

/// Compute the 0-based index of a core on a homogeneous (non-hybrid) CPU.
///
/// Simply ranks by physical_core_id among all primary threads.
fn compute_group_index_homogeneous(tc: &CoreTopology) -> u32 {
    tc.physical_core_id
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

    fn history(values: &[f32]) -> VecDeque<f32> {
        values.iter().copied().collect()
    }

    #[test]
    fn test_visible_series_drops_series_that_never_moved() {
        let busy = history(&[10.0, 20.0, 5.0]);
        let flat = history(&[0.0, 0.0, 0.0]);
        let series = visible_series(&busy, &busy, &busy, &flat, &flat, true);
        let labels: Vec<&str> = series.iter().map(|(label, _, _)| *label).collect();
        assert_eq!(labels, vec!["usr", "sys", "idle"]);
    }

    #[test]
    fn test_visible_series_keeps_iowait_once_it_spikes() {
        let busy = history(&[10.0, 20.0]);
        let flat = history(&[0.0, 0.0]);
        let spiky = history(&[0.0, 3.2]);
        let series = visible_series(&busy, &busy, &busy, &spiky, &flat, true);
        let labels: Vec<&str> = series.iter().map(|(label, _, _)| *label).collect();
        assert_eq!(labels, vec!["usr", "sys", "idle", "iowait"]);
    }

    #[test]
    fn test_visible_series_honours_the_idle_setting() {
        let busy = history(&[10.0]);
        let flat = history(&[0.0]);
        let series = visible_series(&busy, &busy, &busy, &flat, &flat, false);
        let labels: Vec<&str> = series.iter().map(|(label, _, _)| *label).collect();
        assert_eq!(labels, vec!["usr", "sys"]);
    }

    #[test]
    fn test_visible_series_shows_steal_on_a_vm() {
        let busy = history(&[10.0]);
        let flat = history(&[0.0]);
        let stolen = history(&[1.5]);
        let series = visible_series(&busy, &busy, &busy, &flat, &stolen, true);
        let labels: Vec<&str> = series.iter().map(|(label, _, _)| *label).collect();
        assert_eq!(labels, vec!["usr", "sys", "idle", "steal"]);
    }

    #[test]
    fn test_visible_series_with_no_history_at_all() {
        let empty = VecDeque::new();
        let series = visible_series(&empty, &empty, &empty, &empty, &empty, true);
        assert_eq!(series.len(), 3, "usr, sys and idle are always plotted");
    }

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

    // ─── Multi-column layout tests ───────────────────────────────

    /// Render the borderless per-core bars for `count` cores and return the
    /// screen as text.
    fn render_core_bars(count: usize, width: u16, height: u16) -> String {
        let cpu = CpuSnapshot {
            cores: (0..count)
                .map(|i| CpuCoreSnapshot {
                    name: format!("cpu{i}"),
                    usr_percent: 10.0,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let theme = Theme::cyberpunk();
        let backend = ratatui::backend::TestBackend::new(width, height);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|f| render_cpu_bars_borderless(f, f.area(), &theme, &cpu, None))
            .unwrap();
        let buf = terminal.backend().buffer();
        (0..buf.area.height)
            .flat_map(|y| (0..buf.area.width).map(move |x| (x, y)))
            .map(|pos| buf[pos].symbol().to_string())
            .collect()
    }

    #[test]
    fn test_many_cores_all_get_a_bar_when_narrower_columns_fit() {
        // 128 threads, 23 rows, 80 wide: six narrower columns hold them all.
        let text = render_core_bars(128, 80, 23);
        assert_eq!(text.matches('%').count(), 128, "{text}");
    }

    #[test]
    fn test_cores_that_cannot_fit_are_counted_not_dropped() {
        // 128 threads in 10 rows of 80 cells cannot all be shown.
        let text = render_core_bars(128, 80, 10);
        let shown = text.matches('%').count();
        assert!(shown < 128);
        let more = format!("+{} more", 128 - shown);
        assert!(text.contains(&more), "expected {more:?} in {text}");
    }

    #[test]
    fn test_core_grid_packs_narrower_columns_before_giving_up() {
        let grid = core_grid(128, 23, 80);
        assert_eq!(grid.shown, 128);
        assert!(grid.columns * grid.rows_per_column >= 128);
        assert!(grid.rows_per_column <= 23);
    }

    #[test]
    fn test_core_grid_reserves_a_slot_for_the_overflow_note() {
        let grid = core_grid(128, 10, 80);
        assert_eq!(grid.shown, grid.columns * grid.rows_per_column - 1);
    }

    #[test]
    fn test_core_grid_single_column_when_enough_rows() {
        assert_eq!(core_grid(16, 20, 120).columns, 1);
        assert_eq!(core_grid(16, 16, 120).columns, 1, "exact fit");
    }

    #[test]
    fn test_core_grid_two_columns_when_height_insufficient() {
        let grid = core_grid(16, 10, 120);
        assert_eq!((grid.columns, grid.rows_per_column, grid.shown), (2, 8, 16));
        assert_eq!(core_grid(16, 8, 80).columns, 2);
    }

    #[test]
    fn test_core_grid_narrow_columns_beat_clipping() {
        // 40 cells are too few for two comfortable columns, but two 20-wide
        // ones still show every core.
        let grid = core_grid(16, 10, 40);
        assert_eq!((grid.columns, grid.shown), (2, 16));
    }

    #[test]
    fn test_core_grid_three_for_many_cores() {
        // 2 columns: 16 rows needed > 12; 3 columns: 11 rows fit.
        assert_eq!(core_grid(32, 12, 120).columns, 3);
    }

    #[test]
    fn test_core_grid_too_small_shows_what_fits() {
        // 16 cores, 4 rows, 30 cells: two 15-wide columns of 4 → 7 bars
        // and the "+9 more" note.
        let grid = core_grid(16, 4, 30);
        assert_eq!((grid.columns, grid.rows_per_column, grid.shown), (2, 4, 7));
    }

    #[test]
    fn test_core_grid_zero_cores() {
        assert_eq!(core_grid(0, 20, 120).shown, 0);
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
        let line = build_braille_bar_line(&core, 60, 4, &theme, None, None, 0);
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
        let line = build_braille_bar_line(&core, 60, 4, &theme, None, None, 0);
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
        let line = build_braille_bar_line(&core, 10, 4, &theme, None, None, 0);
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
        // When core_count > 16, label uses numeric-only format (fallback, no topology)
        let line = build_braille_bar_line(&core, 60, 32, &theme, None, None, 0);
        // Label should be "15 " (numeric only)
        assert!(line.spans[0].content.contains("15"));
    }

    #[test]
    fn test_build_braille_bar_pct_shows_total_only() {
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
        let line = build_braille_bar_line(&core, 80, 4, &theme, None, None, 0);
        // Pct text should show only total usage, not iow:/stl: breakdown
        let pct_text = &line.spans.last().unwrap().content;
        assert!(pct_text.contains("40%")); // 20+10+5+5 = 40
        assert!(!pct_text.contains("iow:"));
        assert!(!pct_text.contains("stl:"));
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
        let line = build_braille_bar_line(&core, 40, 4, &theme, None, None, 0);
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
        let line = build_braille_bar_line(&core, 40, 4, &theme, None, None, 0);
        // usr and sys spans should be empty
        assert_eq!(line.spans[1].content.as_ref(), "");
        assert_eq!(line.spans[2].content.as_ref(), "");
    }

    // ─── format_cache_size tests ──────────────────────────────────────

    #[test]
    fn test_format_cache_size_exact_megabytes() {
        // 12288 KiB = exactly 12 MiB → "12M"
        assert_eq!(format_cache_size(12288), "12M");
    }

    #[test]
    fn test_format_cache_size_fractional_megabytes() {
        // 1536 KiB = 1.5 MiB → "1.5M"
        assert_eq!(format_cache_size(1536), "1.5M");
    }

    #[test]
    fn test_format_cache_size_kilobytes() {
        // 512 KiB → "512K"
        assert_eq!(format_cache_size(512), "512K");
    }

    #[test]
    fn test_format_cache_size_one_megabyte() {
        assert_eq!(format_cache_size(1024), "1M");
    }

    #[test]
    fn test_format_cache_size_zero() {
        assert_eq!(format_cache_size(0), "0K");
    }

    #[test]
    fn test_format_cache_size_large() {
        // 32768 KiB = 32 MiB → "32M"
        assert_eq!(format_cache_size(32768), "32M");
    }

    // ─── compute_group_index tests ────────────────────────────────────

    #[test]
    fn test_compute_group_index_p_cores() {
        use raptop_core::models::{CoreTopology, CoreType, CpuTopology};

        // Simulate a hybrid CPU: 2 P-cores (phys 0,1) with HT + 4 E-cores (phys 8,9,10,11)
        let cores = vec![
            CoreTopology {
                logical_id: 0,
                physical_core_id: 0,
                package_id: 0,
                core_type: CoreType::Performance,
                smt_siblings: vec![0, 1],
                is_smt_primary: true,
                l2_size_kb: 1280,
                l3_size_kb: 12288,
            },
            CoreTopology {
                logical_id: 1,
                physical_core_id: 0,
                package_id: 0,
                core_type: CoreType::Performance,
                smt_siblings: vec![0, 1],
                is_smt_primary: false,
                l2_size_kb: 1280,
                l3_size_kb: 12288,
            },
            CoreTopology {
                logical_id: 2,
                physical_core_id: 1,
                package_id: 0,
                core_type: CoreType::Performance,
                smt_siblings: vec![2, 3],
                is_smt_primary: true,
                l2_size_kb: 1280,
                l3_size_kb: 12288,
            },
            CoreTopology {
                logical_id: 3,
                physical_core_id: 1,
                package_id: 0,
                core_type: CoreType::Performance,
                smt_siblings: vec![2, 3],
                is_smt_primary: false,
                l2_size_kb: 1280,
                l3_size_kb: 12288,
            },
            CoreTopology {
                logical_id: 4,
                physical_core_id: 8,
                package_id: 0,
                core_type: CoreType::Efficiency,
                smt_siblings: vec![4],
                is_smt_primary: true,
                l2_size_kb: 512,
                l3_size_kb: 12288,
            },
            CoreTopology {
                logical_id: 5,
                physical_core_id: 9,
                package_id: 0,
                core_type: CoreType::Efficiency,
                smt_siblings: vec![5],
                is_smt_primary: true,
                l2_size_kb: 512,
                l3_size_kb: 12288,
            },
        ];

        let topo = CpuTopology {
            cores,
            is_hybrid: true,
            p_core_count: 2,
            e_core_count: 2,
            total_l3_kb: 12288,
            sorted_indices: vec![0, 1, 2, 3, 4, 5],
        };

        // P-core 0 (phys_id 0) → group 0
        assert_eq!(compute_group_index(&topo, &topo.cores[0]), 0);
        // P-core 0 sibling → also group 0
        assert_eq!(compute_group_index(&topo, &topo.cores[1]), 0);
        // P-core 1 (phys_id 1) → group 1
        assert_eq!(compute_group_index(&topo, &topo.cores[2]), 1);
        // E-core (phys_id 8) → group 0 within E-cores
        assert_eq!(compute_group_index(&topo, &topo.cores[4]), 0);
        // E-core (phys_id 9) → group 1 within E-cores
        assert_eq!(compute_group_index(&topo, &topo.cores[5]), 1);
    }

    // ─── compute_group_index_homogeneous tests ────────────────────────

    #[test]
    fn test_compute_group_index_homogeneous_uses_physical_id() {
        use raptop_core::models::{CoreTopology, CoreType};

        let tc = CoreTopology {
            logical_id: 3,
            physical_core_id: 5,
            package_id: 0,
            core_type: CoreType::Unknown,
            smt_siblings: vec![3, 7],
            is_smt_primary: false,
            l2_size_kb: 512,
            l3_size_kb: 12288,
        };
        assert_eq!(compute_group_index_homogeneous(&tc), 5);
    }

    // ─── build_core_label tests ───────────────────────────────────────

    #[test]
    fn test_build_core_label_hybrid_p_core_primary() {
        use raptop_core::models::{CoreTopology, CoreType, CpuTopology};

        let cores = vec![
            CoreTopology {
                logical_id: 0,
                physical_core_id: 0,
                package_id: 0,
                core_type: CoreType::Performance,
                smt_siblings: vec![0, 1],
                is_smt_primary: true,
                l2_size_kb: 1280,
                l3_size_kb: 12288,
            },
            CoreTopology {
                logical_id: 1,
                physical_core_id: 0,
                package_id: 0,
                core_type: CoreType::Performance,
                smt_siblings: vec![0, 1],
                is_smt_primary: false,
                l2_size_kb: 1280,
                l3_size_kb: 12288,
            },
            CoreTopology {
                logical_id: 2,
                physical_core_id: 8,
                package_id: 0,
                core_type: CoreType::Efficiency,
                smt_siblings: vec![2],
                is_smt_primary: true,
                l2_size_kb: 512,
                l3_size_kb: 12288,
            },
        ];
        let topo = CpuTopology {
            cores,
            is_hybrid: true,
            p_core_count: 1,
            e_core_count: 1,
            total_l3_kb: 12288,
            sorted_indices: vec![0, 1, 2],
        };
        let theme = Theme::cyberpunk();

        let core_snap = CpuCoreSnapshot {
            name: "cpu0".into(),
            usage_percent: 50.0,
            usr_percent: 30.0,
            sys_percent: 20.0,
            idle_percent: 50.0,
            iowait_percent: 0.0,
            steal_percent: 0.0,
            frequency_mhz: 4000,
        };

        // P-core primary thread → "P0a "
        let (label, _color) =
            build_core_label(&core_snap, 3, &theme, Some(&topo), Some(&topo.cores[0]));
        assert_eq!(label, "P0a ");
    }

    #[test]
    fn test_build_core_label_hybrid_p_core_secondary() {
        use raptop_core::models::{CoreTopology, CoreType, CpuTopology};

        let cores = vec![
            CoreTopology {
                logical_id: 0,
                physical_core_id: 0,
                package_id: 0,
                core_type: CoreType::Performance,
                smt_siblings: vec![0, 1],
                is_smt_primary: true,
                l2_size_kb: 1280,
                l3_size_kb: 12288,
            },
            CoreTopology {
                logical_id: 1,
                physical_core_id: 0,
                package_id: 0,
                core_type: CoreType::Performance,
                smt_siblings: vec![0, 1],
                is_smt_primary: false,
                l2_size_kb: 1280,
                l3_size_kb: 12288,
            },
            CoreTopology {
                logical_id: 2,
                physical_core_id: 8,
                package_id: 0,
                core_type: CoreType::Efficiency,
                smt_siblings: vec![2],
                is_smt_primary: true,
                l2_size_kb: 512,
                l3_size_kb: 12288,
            },
        ];
        let topo = CpuTopology {
            cores,
            is_hybrid: true,
            p_core_count: 1,
            e_core_count: 1,
            total_l3_kb: 12288,
            sorted_indices: vec![0, 1, 2],
        };
        let theme = Theme::cyberpunk();
        let core_snap = CpuCoreSnapshot {
            name: "cpu1".into(),
            usage_percent: 0.0,
            usr_percent: 0.0,
            sys_percent: 0.0,
            idle_percent: 100.0,
            iowait_percent: 0.0,
            steal_percent: 0.0,
            frequency_mhz: 4000,
        };

        // P-core secondary thread → "P0b "
        let (label, _color) =
            build_core_label(&core_snap, 3, &theme, Some(&topo), Some(&topo.cores[1]));
        assert_eq!(label, "P0b ");
    }

    #[test]
    fn test_build_core_label_hybrid_e_core() {
        use raptop_core::models::{CoreTopology, CoreType, CpuTopology};

        let cores = vec![
            CoreTopology {
                logical_id: 0,
                physical_core_id: 0,
                package_id: 0,
                core_type: CoreType::Performance,
                smt_siblings: vec![0, 1],
                is_smt_primary: true,
                l2_size_kb: 1280,
                l3_size_kb: 12288,
            },
            CoreTopology {
                logical_id: 1,
                physical_core_id: 0,
                package_id: 0,
                core_type: CoreType::Performance,
                smt_siblings: vec![0, 1],
                is_smt_primary: false,
                l2_size_kb: 1280,
                l3_size_kb: 12288,
            },
            CoreTopology {
                logical_id: 2,
                physical_core_id: 8,
                package_id: 0,
                core_type: CoreType::Efficiency,
                smt_siblings: vec![2],
                is_smt_primary: true,
                l2_size_kb: 512,
                l3_size_kb: 12288,
            },
        ];
        let topo = CpuTopology {
            cores,
            is_hybrid: true,
            p_core_count: 1,
            e_core_count: 1,
            total_l3_kb: 12288,
            sorted_indices: vec![0, 1, 2],
        };
        let theme = Theme::cyberpunk();
        let core_snap = CpuCoreSnapshot {
            name: "cpu2".into(),
            usage_percent: 0.0,
            usr_percent: 0.0,
            sys_percent: 0.0,
            idle_percent: 100.0,
            iowait_percent: 0.0,
            steal_percent: 0.0,
            frequency_mhz: 2000,
        };

        // E-core (no SMT) → "E0 "
        let (label, color) =
            build_core_label(&core_snap, 3, &theme, Some(&topo), Some(&topo.cores[2]));
        assert_eq!(label, "E0 ");
        assert_eq!(color, ECORE_LABEL_COLOR);
    }

    #[test]
    fn test_build_core_label_homogeneous_smt() {
        use raptop_core::models::{CoreTopology, CoreType, CpuTopology};

        let cores = vec![
            CoreTopology {
                logical_id: 0,
                physical_core_id: 0,
                package_id: 0,
                core_type: CoreType::Unknown,
                smt_siblings: vec![0, 2],
                is_smt_primary: true,
                l2_size_kb: 512,
                l3_size_kb: 16384,
            },
            CoreTopology {
                logical_id: 1,
                physical_core_id: 1,
                package_id: 0,
                core_type: CoreType::Unknown,
                smt_siblings: vec![1, 3],
                is_smt_primary: true,
                l2_size_kb: 512,
                l3_size_kb: 16384,
            },
            CoreTopology {
                logical_id: 2,
                physical_core_id: 0,
                package_id: 0,
                core_type: CoreType::Unknown,
                smt_siblings: vec![0, 2],
                is_smt_primary: false,
                l2_size_kb: 512,
                l3_size_kb: 16384,
            },
            CoreTopology {
                logical_id: 3,
                physical_core_id: 1,
                package_id: 0,
                core_type: CoreType::Unknown,
                smt_siblings: vec![1, 3],
                is_smt_primary: false,
                l2_size_kb: 512,
                l3_size_kb: 16384,
            },
        ];
        let topo = CpuTopology {
            cores,
            is_hybrid: false,
            p_core_count: 0,
            e_core_count: 0,
            total_l3_kb: 16384,
            sorted_indices: vec![0, 2, 1, 3],
        };
        let theme = Theme::cyberpunk();
        let core_snap = CpuCoreSnapshot {
            name: "cpu0".into(),
            usage_percent: 0.0,
            usr_percent: 0.0,
            sys_percent: 0.0,
            idle_percent: 100.0,
            iowait_percent: 0.0,
            steal_percent: 0.0,
            frequency_mhz: 3600,
        };

        // Homogeneous + SMT, primary thread → "C0a "
        let (label, _) = build_core_label(&core_snap, 4, &theme, Some(&topo), Some(&topo.cores[0]));
        assert_eq!(label, "C0a ");

        // Homogeneous + SMT, secondary thread → "C0b "
        let (label, _) = build_core_label(&core_snap, 4, &theme, Some(&topo), Some(&topo.cores[2]));
        assert_eq!(label, "C0b ");
    }

    #[test]
    fn test_build_core_label_homogeneous_no_smt() {
        use raptop_core::models::{CoreTopology, CoreType, CpuTopology};

        let cores = vec![
            CoreTopology {
                logical_id: 0,
                physical_core_id: 0,
                package_id: 0,
                core_type: CoreType::Unknown,
                smt_siblings: vec![0],
                is_smt_primary: true,
                l2_size_kb: 512,
                l3_size_kb: 8192,
            },
            CoreTopology {
                logical_id: 1,
                physical_core_id: 1,
                package_id: 0,
                core_type: CoreType::Unknown,
                smt_siblings: vec![1],
                is_smt_primary: true,
                l2_size_kb: 512,
                l3_size_kb: 8192,
            },
        ];
        let topo = CpuTopology {
            cores,
            is_hybrid: false,
            p_core_count: 0,
            e_core_count: 0,
            total_l3_kb: 8192,
            sorted_indices: vec![0, 1],
        };
        let theme = Theme::cyberpunk();
        let core_snap = CpuCoreSnapshot {
            name: "cpu0".into(),
            usage_percent: 0.0,
            usr_percent: 0.0,
            sys_percent: 0.0,
            idle_percent: 100.0,
            iowait_percent: 0.0,
            steal_percent: 0.0,
            frequency_mhz: 3000,
        };

        // No SMT → "C0 "
        let (label, _) = build_core_label(&core_snap, 2, &theme, Some(&topo), Some(&topo.cores[0]));
        assert_eq!(label, "C0 ");
    }

    #[test]
    fn test_build_core_label_fallback_no_topology() {
        let theme = Theme::cyberpunk();
        let core_snap = CpuCoreSnapshot {
            name: "cpu3".into(),
            usage_percent: 0.0,
            usr_percent: 0.0,
            sys_percent: 0.0,
            idle_percent: 100.0,
            iowait_percent: 0.0,
            steal_percent: 0.0,
            frequency_mhz: 2400,
        };

        // No topology → fallback label
        let (label, _) = build_core_label(&core_snap, 4, &theme, None, None);
        assert!(label.contains("3"));
    }
}
