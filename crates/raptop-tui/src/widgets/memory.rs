//! # 🧮 Memory Widget — Multi-Segment RAM & Swap Bar
//!
//! ## What it does
//!
//! Renders a **htop-style multi-segment memory bar** for both RAM and swap:
//!
//! ```text
//! ╭─ 🧮 Memory ──────────────────────────────────────────────────╮
//! │ RAM  12.3 GiB / 32.0 GiB  (38.4%)                           │
//! │ ██████████████░░░░░░▒▒▒░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░ │
//! │ ■ used 12.3G  ■ cached 8.1G  ■ buffers 1.2G  ■ free 10.4G   │
//! │ Swap 2.0 GiB / 8.0 GiB  (25.0%)                             │
//! │ ████████████░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░ │
//! ╰──────────────────────────────────────────────────────────────╯
//! ```
//!
//! The RAM bar is split into **five color-coded segments**:
//! - **used** (`theme.mem_used`) — Active memory consumed by applications
//! - **zram** (`theme.zram_used`) — Physical RAM consumed by zram compression
//! - **cached** (`theme.mem_cached`) — Page-cache (reclaimable by kernel)
//! - **buffers** (`theme.mem_buffers`) — Kernel buffer memory
//! - **free** (`theme.mem_free`) — Truly unallocated memory (dim `░`)
//!
//! The swap bar is simpler: **used** | **free**.
//!
//! A **legend line** below the RAM bar shows the absolute size of each
//! segment with color-coded `■` squares, giving at-a-glance insight into
//! memory composition.
//!
//! ## Data source
//!
//! Consumes [`MemorySnapshot`] from `raptop-core`. The breakdown fields
//! (`cached_bytes`, `buffers_bytes`) are parsed from `/proc/meminfo`;
//! the headline figures come from `sysinfo`.
//!
//! ## Interactions
//!
//! This widget is **read-only** — no selection, scrolling, or key
//! bindings. It refreshes automatically on each tick.
//!
//! ## Where it's used
//!
//! - **Overview** view — left column, below the CPU panel
//! - **System Detail** view — top-right memory summary

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph},
};

use raptop_core::models::MemorySnapshot;

use crate::theme::{Theme, format_bytes};
use crate::widgets::bar::split_cells;

/// Total panel height (including the 2-row border) needed to render every
/// section of [`render_memory`] for the given snapshot without clipping.
///
/// The panel grows with the machine's configuration: a host with both a swap
/// partition and a zram device needs more rows than one with neither. Callers
/// should size the memory panel with this value so that swap and zram are never
/// squeezed out by a fixed height.
///
/// Rows: RAM label + bar (2), legend (1), spacer (1), swap label + bar (2 if
/// present), zram label + bar (2 if present), plus the 2 border rows.
pub fn panel_height(memory: &MemorySnapshot) -> u16 {
    let swap_rows: u16 = if memory.swap_total_bytes > 0 { 2 } else { 0 };
    let zram_rows: u16 = if memory.zram_total_bytes > 0 { 2 } else { 0 };
    let data_rows = 2 + swap_rows + zram_rows;
    data_rows + 2 /* legend + spacer */ + 2 /* border */
}

/// 🧮 Render the memory and swap panel with multi-segment bars.
///
/// Layout inside the border, in render order (cosmetic legend/spacer dropped
/// first when height is constrained; sized via [`panel_height`]):
/// 1. RAM headline label — total, used, percentage
/// 2. RAM multi-segment bar — used│cached│buffers│free
/// 3. RAM legend — colored squares with segment sizes
/// 4. *(spacer)*
/// 5. Swap headline label + bar — *(only when a non-zram swap device exists)*
/// 6. Zram headline label + bar — *(only when a zram device exists)*
pub fn render_memory(frame: &mut Frame, area: Rect, theme: &Theme, memory: &MemorySnapshot) {
    let block = Block::default()
        .title(Line::from(vec![Span::styled(
            " 🧮 Memory ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        )]))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style());

    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.width < 10 || inner.height < 2 {
        return; // Too small to render anything meaningful
    }

    let has_zram = memory.zram_total_bytes > 0;
    let has_swap = memory.swap_total_bytes > 0;

    // Mandatory data rows that must never be clipped: RAM bar (2) plus swap and
    // zram sections when present. The legend and spacer are cosmetic and are
    // dropped first when the available height is below the ideal (see
    // [`panel_height`], which sizes the panel so both always fit).
    let swap_rows: u16 = if has_swap { 2 } else { 0 };
    let zram_rows: u16 = if has_zram { 2 } else { 0 };
    let data_rows = 2 + swap_rows + zram_rows;
    let show_legend = inner.height > data_rows; // ≥ 1 spare row beyond data
    let show_spacer = inner.height > data_rows + 1; // ≥ 2 spare rows (legend + spacer)

    let mut constraints: Vec<Constraint> = vec![
        Constraint::Length(1), // RAM label
        Constraint::Length(1), // RAM bar
    ];
    if show_legend {
        constraints.push(Constraint::Length(1)); // RAM legend
    }
    if show_spacer {
        constraints.push(Constraint::Length(1)); // spacer
    }
    if has_swap {
        constraints.push(Constraint::Length(1)); // Swap label
        constraints.push(Constraint::Length(1)); // Swap bar
    }
    if has_zram {
        constraints.push(Constraint::Length(1)); // Zram label
        constraints.push(Constraint::Length(1)); // Zram bar
    }

    let chunks = Layout::vertical(constraints).split(inner);

    // ─── RAM ──────────────────────────────────────────────────────
    let ram_percent = memory.used_percent();
    let ram_color = ram_alert_color(ram_percent, theme);

    let ram_label = build_ram_label(memory, ram_percent, ram_color, theme);
    frame.render_widget(Paragraph::new(ram_label), chunks[0]);

    let ram_bar = build_multi_segment_bar(memory, inner.width, theme);
    frame.render_widget(Paragraph::new(ram_bar), chunks[1]);

    let mut idx = 2;
    if show_legend {
        let legend = build_ram_legend(memory, theme);
        frame.render_widget(Paragraph::new(legend), chunks[idx]);
        idx += 1;
    }
    if show_spacer {
        idx += 1; // skip spacer
    }

    // ─── Swap (non-zram) ──────────────────────────────────────────
    if has_swap {
        let swap_percent = memory.swap_used_percent();
        let swap_color = swap_alert_color(swap_percent, theme);

        let swap_label = build_swap_label(memory, swap_percent, swap_color, theme);
        frame.render_widget(Paragraph::new(swap_label), chunks[idx]);

        let swap_bar = build_swap_bar(memory, inner.width, swap_color, theme);
        frame.render_widget(Paragraph::new(swap_bar), chunks[idx + 1]);
        idx += 2;
    }

    // ─── Zram ─────────────────────────────────────────────────────
    if has_zram {
        let zram_percent = memory.zram_used_percent();
        let zram_color = zram_alert_color(zram_percent, theme);

        let zram_label = build_zram_label(memory, zram_percent, zram_color, theme);
        frame.render_widget(Paragraph::new(zram_label), chunks[idx]);

        let zram_bar = build_zram_bar(memory, inner.width, zram_color, theme);
        frame.render_widget(Paragraph::new(zram_bar), chunks[idx + 1]);
    }
}

// ─── Helper: RAM headline label ──────────────────────────────────

/// Build the "RAM  12.3 GiB / 32.0 GiB  (38.4%)" headline line.
fn build_ram_label<'a>(
    memory: &MemorySnapshot,
    ram_percent: f32,
    ram_color: ratatui::style::Color,
    theme: &Theme,
) -> Line<'a> {
    Line::from(vec![
        Span::styled("RAM  ", Style::default().fg(theme.fg_dim)),
        Span::styled(
            format!(
                "{} / {}",
                format_bytes(memory.used_bytes),
                format_bytes(memory.total_bytes)
            ),
            Style::default().fg(theme.fg),
        ),
        Span::styled(
            format!("  ({:.1}%)", ram_percent),
            Style::default().fg(ram_color).add_modifier(Modifier::BOLD),
        ),
    ])
}

// ─── Helper: multi-segment RAM bar ───────────────────────────────

/// Build the multi-segment RAM bar: `████░░░░▒▒░░░░░░░░░░░░░░░░░░░░`
///
/// Segments (left to right):
/// 1. **used** — `█` in `theme.mem_used`
/// 2. **zram** — `█` in `theme.zram_used` (physical RAM consumed by zram compression)
/// 3. **cached** — `█` in `theme.mem_cached`
/// 4. **buffers** — `█` in `theme.mem_buffers`
/// 5. **free** — `░` in `theme.mem_free`
fn build_multi_segment_bar<'a>(memory: &MemorySnapshot, bar_width: u16, theme: &Theme) -> Line<'a> {
    let w = bar_width as usize;
    if w == 0 || memory.total_bytes == 0 {
        return Line::default();
    }

    let total = memory.total_bytes as f64;

    // htop-style breakdown:  used = total − free − cached − buffers
    // where `free_bytes` is raw `MemFree` from /proc/meminfo.
    let pure_used = memory
        .total_bytes
        .saturating_sub(memory.free_bytes)
        .saturating_sub(memory.cached_bytes)
        .saturating_sub(memory.buffers_bytes);

    // zram_mem_bytes is already included in `pure_used` (the kernel counts it
    // as allocated memory).  We carve it out so it gets its own color segment.
    let app_used = pure_used.saturating_sub(memory.zram_mem_bytes);

    let used_frac = app_used as f64 / total;
    let zram_frac = memory.zram_mem_bytes as f64 / total;
    let cached_frac = memory.cached_bytes as f64 / total;
    let buffers_frac = memory.buffers_bytes as f64 / total;

    // Hand out whole cells so the segments never add up to more than the
    // bar (rounding each one on its own could overshoot by two); whatever
    // is left over is free.
    let cells = split_cells(&[used_frac, zram_frac, cached_frac, buffers_frac], w);
    let (used_blocks, zram_blocks, cached_blocks, buffers_blocks) =
        (cells[0], cells[1], cells[2], cells[3]);
    let free_blocks = w.saturating_sub(cells.iter().sum());

    Line::from(vec![
        Span::styled("█".repeat(used_blocks), Style::default().fg(theme.mem_used)),
        Span::styled(
            "█".repeat(zram_blocks),
            Style::default().fg(theme.zram_used),
        ),
        Span::styled(
            "█".repeat(cached_blocks),
            Style::default().fg(theme.mem_cached),
        ),
        Span::styled(
            "█".repeat(buffers_blocks),
            Style::default().fg(theme.mem_buffers),
        ),
        Span::styled("░".repeat(free_blocks), Style::default().fg(theme.mem_free)),
    ])
}

// ─── Helper: RAM legend line ─────────────────────────────────────

/// Build the legend: `■ used 12.3G  ■ zram 0.5G  ■ cached 8.1G  ■ buffers 1.2G  ■ free 10.4G`
fn build_ram_legend<'a>(memory: &MemorySnapshot, theme: &Theme) -> Line<'a> {
    // htop-style: used = total − free − cached − buffers
    let pure_used = memory
        .total_bytes
        .saturating_sub(memory.free_bytes)
        .saturating_sub(memory.cached_bytes)
        .saturating_sub(memory.buffers_bytes);
    // Carve out zram's physical footprint from "used"
    let app_used = pure_used.saturating_sub(memory.zram_mem_bytes);
    let free = memory.free_bytes;

    let mut spans = vec![
        Span::styled("■", Style::default().fg(theme.mem_used)),
        Span::styled(
            format!(" used {}  ", format_bytes(app_used)),
            Style::default().fg(theme.fg_dim),
        ),
    ];

    // Only show zram legend entry when zram is actually in use
    if memory.zram_mem_bytes > 0 {
        spans.push(Span::styled("■", Style::default().fg(theme.zram_used)));
        spans.push(Span::styled(
            format!(" zram {}  ", format_bytes(memory.zram_mem_bytes)),
            Style::default().fg(theme.fg_dim),
        ));
    }

    spans.extend([
        Span::styled("■", Style::default().fg(theme.mem_cached)),
        Span::styled(
            format!(" cached {}  ", format_bytes(memory.cached_bytes)),
            Style::default().fg(theme.fg_dim),
        ),
        Span::styled("■", Style::default().fg(theme.mem_buffers)),
        Span::styled(
            format!(" buffers {}  ", format_bytes(memory.buffers_bytes)),
            Style::default().fg(theme.fg_dim),
        ),
        Span::styled("■", Style::default().fg(theme.mem_free)),
        Span::styled(
            format!(" free {}", format_bytes(free)),
            Style::default().fg(theme.fg_dim),
        ),
    ]);

    Line::from(spans)
}

// ─── Helper: Swap label + bar ────────────────────────────────────

/// Build the "Swap 2.0 GiB / 8.0 GiB  (25.0%)" headline.
fn build_swap_label<'a>(
    memory: &MemorySnapshot,
    swap_percent: f32,
    swap_color: ratatui::style::Color,
    theme: &Theme,
) -> Line<'a> {
    Line::from(vec![
        Span::styled("Swap ", Style::default().fg(theme.fg_dim)),
        Span::styled(
            format!(
                "{} / {}",
                format_bytes(memory.swap_used_bytes),
                format_bytes(memory.swap_total_bytes)
            ),
            Style::default().fg(theme.fg),
        ),
        Span::styled(
            format!("  ({:.1}%)", swap_percent),
            Style::default().fg(swap_color).add_modifier(Modifier::BOLD),
        ),
    ])
}

/// Build the swap bar: simple two-segment (used│free).
fn build_swap_bar<'a>(
    memory: &MemorySnapshot,
    bar_width: u16,
    swap_color: ratatui::style::Color,
    theme: &Theme,
) -> Line<'a> {
    let w = bar_width as usize;
    if w == 0 || memory.swap_total_bytes == 0 {
        // No swap configured — show an empty dim bar
        return Line::from(Span::styled(
            "░".repeat(w),
            Style::default().fg(theme.mem_free),
        ));
    }

    let ratio = memory.swap_used_bytes as f64 / memory.swap_total_bytes as f64;
    let used_blocks = (ratio * w as f64).round() as usize;
    let free_blocks = w.saturating_sub(used_blocks);

    Line::from(vec![
        Span::styled("█".repeat(used_blocks), Style::default().fg(swap_color)),
        Span::styled("░".repeat(free_blocks), Style::default().fg(theme.mem_free)),
    ])
}

// ─── Helper: color thresholds ────────────────────────────────────

/// Pick an alert color for RAM usage percentage.
fn ram_alert_color(percent: f32, theme: &Theme) -> ratatui::style::Color {
    if percent >= 90.0 {
        theme.alert_critical
    } else if percent >= 70.0 {
        theme.alert_warning
    } else {
        theme.mem_used
    }
}

/// Pick an alert color for swap usage percentage.
fn swap_alert_color(percent: f32, theme: &Theme) -> ratatui::style::Color {
    if percent >= 80.0 {
        theme.alert_critical
    } else if percent >= 50.0 {
        theme.alert_warning
    } else {
        theme.swap_used
    }
}

// ─── Zram label + bar ────────────────────────────────────────────

/// Build the "Zram 1.2 GiB / 4.0 GiB  (30.0%)" headline.
fn build_zram_label<'a>(
    memory: &MemorySnapshot,
    zram_percent: f32,
    zram_color: ratatui::style::Color,
    theme: &Theme,
) -> Line<'a> {
    Line::from(vec![
        Span::styled("Zram ", Style::default().fg(theme.fg_dim)),
        Span::styled(
            format!(
                "{} / {}",
                format_bytes(memory.zram_used_bytes),
                format_bytes(memory.zram_total_bytes)
            ),
            Style::default().fg(theme.fg),
        ),
        Span::styled(
            format!("  ({:.1}%)", zram_percent),
            Style::default().fg(zram_color).add_modifier(Modifier::BOLD),
        ),
    ])
}

/// Build the zram bar: simple two-segment (used|free).
fn build_zram_bar<'a>(
    memory: &MemorySnapshot,
    bar_width: u16,
    zram_color: ratatui::style::Color,
    theme: &Theme,
) -> Line<'a> {
    let w = bar_width as usize;
    if w == 0 || memory.zram_total_bytes == 0 {
        return Line::from(Span::styled(
            "░".repeat(w),
            Style::default().fg(theme.mem_free),
        ));
    }

    let ratio = memory.zram_used_bytes as f64 / memory.zram_total_bytes as f64;
    let used_blocks = (ratio * w as f64).round() as usize;
    let free_blocks = w.saturating_sub(used_blocks);

    Line::from(vec![
        Span::styled("█".repeat(used_blocks), Style::default().fg(zram_color)),
        Span::styled("░".repeat(free_blocks), Style::default().fg(theme.mem_free)),
    ])
}

/// Zram uses a fixed color — a full zram is expected and not an alert condition.
fn zram_alert_color(_percent: f32, theme: &Theme) -> ratatui::style::Color {
    theme.zram_used
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_memory() -> MemorySnapshot {
        MemorySnapshot {
            total_bytes: 32_000_000_000,
            used_bytes: 16_000_000_000,
            available_bytes: 16_000_000_000,
            free_bytes: 8_000_000_000,
            cached_bytes: 6_000_000_000,
            buffers_bytes: 2_000_000_000,
            shared_bytes: 500_000_000,
            swap_total_bytes: 8_000_000_000,
            swap_used_bytes: 2_000_000_000,
            zram_total_bytes: 0,
            zram_used_bytes: 0,
            zram_mem_bytes: 0,
        }
    }

    #[test]
    fn test_format_bytes_in_memory_widget() {
        assert_eq!(format_bytes(8_589_934_592), "8.0 GiB");
    }

    #[test]
    fn test_multi_segment_bar_total_width() {
        let mem = sample_memory();
        let theme = Theme::cyberpunk();
        let line = build_multi_segment_bar(&mem, 60, &theme);

        // Total rendered chars should equal bar width
        let _total_chars: usize = line.spans.iter().map(|s| s.content.len()).sum();
        // Each █/░ is 3 bytes in UTF-8, so count graphemes
        let total_graphemes: usize = line.spans.iter().map(|s| s.content.chars().count()).sum();
        assert_eq!(total_graphemes, 60);
        // Should have exactly 5 spans: used, zram, cached, buffers, free
        assert_eq!(line.spans.len(), 5);
    }

    #[test]
    fn test_multi_segment_bar_never_exceeds_its_width() {
        // Four segments of 2.5 cells each used to round to 3 cells apiece.
        let gib = 1024 * 1024 * 1024;
        let mem = MemorySnapshot {
            total_bytes: 8 * gib,
            free_bytes: 0,
            cached_bytes: 2 * gib,
            buffers_bytes: 2 * gib,
            zram_mem_bytes: 2 * gib,
            ..Default::default()
        };
        let theme = Theme::cyberpunk();
        let line = build_multi_segment_bar(&mem, 10, &theme);
        let cells: usize = line.spans.iter().map(|s| s.content.chars().count()).sum();
        assert_eq!(cells, 10, "{line:?}");
    }

    #[test]
    fn test_multi_segment_bar_zero_total() {
        let mem = MemorySnapshot::default();
        let theme = Theme::cyberpunk();
        let line = build_multi_segment_bar(&mem, 40, &theme);
        // Zero total_bytes → empty line
        assert!(line.spans.is_empty());
    }

    #[test]
    fn test_multi_segment_bar_zero_width() {
        let mem = sample_memory();
        let theme = Theme::cyberpunk();
        let line = build_multi_segment_bar(&mem, 0, &theme);
        assert!(line.spans.is_empty());
    }

    #[test]
    fn test_swap_bar_no_swap() {
        let mem = MemorySnapshot {
            swap_total_bytes: 0,
            swap_used_bytes: 0,
            ..sample_memory()
        };
        let theme = Theme::cyberpunk();
        let line = build_swap_bar(&mem, 30, theme.swap_used, &theme);
        // Should be all dim ░
        assert_eq!(line.spans.len(), 1);
        assert_eq!(line.spans[0].content.chars().count(), 30);
    }

    #[test]
    fn test_swap_bar_used_blocks() {
        let mem = MemorySnapshot {
            swap_total_bytes: 8_000_000_000,
            swap_used_bytes: 4_000_000_000, // 50%
            ..sample_memory()
        };
        let theme = Theme::cyberpunk();
        let line = build_swap_bar(&mem, 40, theme.swap_used, &theme);
        // Should have 2 spans: used + free
        assert_eq!(line.spans.len(), 2);
        let used_chars = line.spans[0].content.chars().count();
        let free_chars = line.spans[1].content.chars().count();
        assert_eq!(used_chars + free_chars, 40);
        // 50% of 40 = 20
        assert_eq!(used_chars, 20);
    }

    #[test]
    fn test_ram_alert_colors() {
        let theme = Theme::cyberpunk();
        assert_eq!(ram_alert_color(95.0, &theme), theme.alert_critical);
        assert_eq!(ram_alert_color(80.0, &theme), theme.alert_warning);
        assert_eq!(ram_alert_color(50.0, &theme), theme.mem_used);
    }

    #[test]
    fn test_swap_alert_colors() {
        let theme = Theme::cyberpunk();
        assert_eq!(swap_alert_color(85.0, &theme), theme.alert_critical);
        assert_eq!(swap_alert_color(60.0, &theme), theme.alert_warning);
        assert_eq!(swap_alert_color(30.0, &theme), theme.swap_used);
    }

    #[test]
    fn test_ram_legend_has_all_segments() {
        let mem = sample_memory();
        let theme = Theme::cyberpunk();
        let legend = build_ram_legend(&mem, &theme);
        // Should have 8 spans: 4 × (■ + " label value  ")
        assert_eq!(legend.spans.len(), 8);
        // Check that color squares exist
        assert_eq!(legend.spans[0].content.as_ref(), "■");
        assert_eq!(legend.spans[2].content.as_ref(), "■");
        assert_eq!(legend.spans[4].content.as_ref(), "■");
        assert_eq!(legend.spans[6].content.as_ref(), "■");
    }
}
