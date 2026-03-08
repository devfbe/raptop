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
//! The RAM bar is split into **four color-coded segments**:
//! - **used** (`theme.mem_used`) — Active memory consumed by applications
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
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph},
    Frame,
};

use raptop_core::models::MemorySnapshot;

use crate::theme::{format_bytes, Theme};

/// 🧮 Render the memory and swap panel with multi-segment bars.
///
/// Layout (6 rows inside the border):
/// 1. RAM headline label — total, used, percentage
/// 2. RAM multi-segment bar — used│cached│buffers│free
/// 3. RAM legend — colored squares with segment sizes
/// 4. *(spacer)*
/// 5. Swap headline label
/// 6. Swap bar — used│free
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

    // Adaptive layout: show legend + spacer only if we have enough height
    let show_legend = inner.height >= 6;
    let show_spacer = inner.height >= 5;

    let constraints: Vec<Constraint> = if show_legend {
        vec![
            Constraint::Length(1), // RAM label
            Constraint::Length(1), // RAM bar
            Constraint::Length(1), // RAM legend
            Constraint::Length(1), // spacer
            Constraint::Length(1), // Swap label
            Constraint::Length(1), // Swap bar
        ]
    } else if show_spacer {
        vec![
            Constraint::Length(1), // RAM label
            Constraint::Length(1), // RAM bar
            Constraint::Length(1), // spacer
            Constraint::Length(1), // Swap label
            Constraint::Length(1), // Swap bar
        ]
    } else {
        vec![
            Constraint::Length(1), // RAM label
            Constraint::Length(1), // RAM bar
            Constraint::Length(1), // Swap label
            Constraint::Length(1), // Swap bar
        ]
    };

    let chunks = Layout::vertical(constraints).split(inner);

    // ─── RAM ──────────────────────────────────────────────────────
    let ram_percent = memory.used_percent();
    let ram_color = ram_alert_color(ram_percent, theme);

    let ram_label = build_ram_label(memory, ram_percent, ram_color, theme);
    frame.render_widget(Paragraph::new(ram_label), chunks[0]);

    let ram_bar = build_multi_segment_bar(memory, inner.width, theme);
    frame.render_widget(Paragraph::new(ram_bar), chunks[1]);

    // Determine swap row indices based on layout mode
    let (swap_label_idx, swap_bar_idx) = if show_legend {
        // chunks: 0=label, 1=bar, 2=legend, 3=spacer, 4=swap_label, 5=swap_bar
        let legend = build_ram_legend(memory, theme);
        frame.render_widget(Paragraph::new(legend), chunks[2]);
        (4, 5)
    } else if show_spacer {
        // chunks: 0=label, 1=bar, 2=spacer, 3=swap_label, 4=swap_bar
        (3, 4)
    } else {
        // chunks: 0=label, 1=bar, 2=swap_label, 3=swap_bar
        (2, 3)
    };

    // ─── Swap ─────────────────────────────────────────────────────
    let swap_percent = memory.swap_used_percent();
    let swap_color = swap_alert_color(swap_percent, theme);

    let swap_label = build_swap_label(memory, swap_percent, swap_color, theme);
    frame.render_widget(Paragraph::new(swap_label), chunks[swap_label_idx]);

    let swap_bar = build_swap_bar(memory, inner.width, swap_color, theme);
    frame.render_widget(Paragraph::new(swap_bar), chunks[swap_bar_idx]);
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
/// 2. **cached** — `█` in `theme.mem_cached`
/// 3. **buffers** — `█` in `theme.mem_buffers`
/// 4. **free** — `░` in `theme.mem_free`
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

    let used_frac = pure_used as f64 / total;
    let cached_frac = memory.cached_bytes as f64 / total;
    let buffers_frac = memory.buffers_bytes as f64 / total;

    // Convert fractions to character widths (rounding down, assign
    // remainders to "free" so total always sums to bar_width).
    let used_blocks = (used_frac * w as f64).round() as usize;
    let cached_blocks = (cached_frac * w as f64).round() as usize;
    let buffers_blocks = (buffers_frac * w as f64).round() as usize;
    let filled = (used_blocks + cached_blocks + buffers_blocks).min(w);
    let free_blocks = w.saturating_sub(filled);

    Line::from(vec![
        Span::styled("█".repeat(used_blocks), Style::default().fg(theme.mem_used)),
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

/// Build the legend: `■ used 12.3G  ■ cached 8.1G  ■ buffers 1.2G  ■ free 10.4G`
fn build_ram_legend<'a>(memory: &MemorySnapshot, theme: &Theme) -> Line<'a> {
    // htop-style: used = total − free − cached − buffers
    let pure_used = memory
        .total_bytes
        .saturating_sub(memory.free_bytes)
        .saturating_sub(memory.cached_bytes)
        .saturating_sub(memory.buffers_bytes);
    let free = memory.free_bytes;

    Line::from(vec![
        Span::styled("■", Style::default().fg(theme.mem_used)),
        Span::styled(
            format!(" used {}  ", format_bytes(pure_used)),
            Style::default().fg(theme.fg_dim),
        ),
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
    ])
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
        // Should have exactly 4 spans: used, cached, buffers, free
        assert_eq!(line.spans.len(), 4);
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
