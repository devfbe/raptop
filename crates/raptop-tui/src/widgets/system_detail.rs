//! # 🖥️ System Detail Widget (Neofetch-style)
//!
//! Renders a neofetch/fastfetch-inspired OS information panel with a stylized
//! ASCII dinosaur logo on the left and key-value system details on the right.
//!
//! ## Data source
//!
//! Consumes [`SystemInfo`](raptop_core::models::SystemInfo) from `raptop-core`,
//! which aggregates hostname, distro, kernel, CPU brand, RAM, GPU, shell,
//! terminal, desktop environment, locale, and uptime into a single struct.
//!
//! ## Interaction
//!
//! This panel is **read-only** — no scrolling, sorting, or selection state.
//! It is accessed via key `8` on the dashboard or by switching to
//! [`View::System`](crate::app::View::System).
//!
//! ## Layout
//!
//! ```text
//! ╔═══════════════════════════════════════════════════════╗
//! ║  ASCII logo (14 cols)  │  hostname@distro            ║
//! ║                        │  ──────────────              ║
//! ║                        │   Host │ ...                 ║
//! ║                        │ Distro │ ...                 ║
//! ║                        │    ... │ ...                 ║
//! ║                        │  ███ palette bar             ║
//! ╚═══════════════════════════════════════════════════════╝
//! ```
//!
//! ## Where it's used
//!
//! Rendered by [`App::draw`](crate::app::App) when the active view is
//! `View::System`. The entry point is [`render_system_detail`].

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph},
};

use raptop_core::models::SystemInfo;

use crate::{
    theme::{Theme, format_bytes},
    widgets::table_layout::display_width,
};

/// 🦖 ASCII art logo for the system detail panel.
const RAPTOP_LOGO: &[&str] = &[
    r"         __",
    r"        / _)",
    r"  _.---'/ /",
    r" /  ___/ /",
    r"/ /  __/ /",
    r"\ \_/ / /",
    r" \___/_/",
    r"  {o,o}",
    r"  |)__)",
    r"  -'--'-",
    r"  RAPTOP",
];

/// 🖥️ Render the neofetch-style system detail panel.
///
/// Layout (horizontal split):
/// - **Left ~30%**: ASCII art logo rendered in the theme's logo color.
/// - **Right ~70%**: Key-value system info lines with colored labels.
pub fn render_system_detail(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    info: &SystemInfo,
    uptime_secs: u64,
    entropy_avail: u32,
    entropy_pool_size: u32,
) {
    let block = Block::default()
        .title(Line::from(vec![Span::styled(
            " 🖥️ System Information ",
            Style::default()
                .fg(theme.title)
                .add_modifier(Modifier::BOLD),
        )]))
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(Style::default().fg(theme.border_focused));

    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.width < 10 || inner.height < 5 {
        return;
    }

    // Split: left = ASCII logo, right = info lines
    let chunks = Layout::horizontal([Constraint::Length(14), Constraint::Min(30)]).split(inner);

    // ─── ASCII logo ──────────────────────────────────────────────
    let logo_lines: Vec<Line<'_>> = RAPTOP_LOGO
        .iter()
        .map(|line| {
            Line::from(Span::styled(
                *line,
                Style::default()
                    .fg(theme.logo_color)
                    .add_modifier(Modifier::BOLD),
            ))
        })
        .collect();

    let logo = Paragraph::new(logo_lines);
    frame.render_widget(logo, chunks[0]);

    // ─── System info lines ───────────────────────────────────────
    let uptime_str = crate::theme::format_uptime(uptime_secs);

    let gpu_str = gpu_label(&info.gpus);

    let info_entries: Vec<(&str, String)> = vec![
        ("Host", info.hostname.clone()),
        ("Distro", info.distro.clone()),
        ("Kernel", info.kernel_version.clone()),
        ("OS", format!("{} {}", info.os_name, info.os_version)),
        ("Uptime", uptime_str),
        (
            "CPU",
            format!(
                "{} ({} cores / {} threads)",
                info.cpu_brand, info.physical_core_count, info.logical_cpu_count
            ),
        ),
        ("Arch", info.cpu_arch.clone()),
        ("RAM", format_bytes(info.total_ram_bytes)),
        ("Swap", format_bytes(info.total_swap_bytes)),
        ("GPU", gpu_str),
        ("Shell", info.shell.clone()),
        ("Terminal", info.terminal.clone()),
        ("Desktop", info.desktop_env.clone()),
        ("Locale", info.locale.clone()),
        (
            "Entropy",
            if entropy_pool_size > 0 {
                let pct = entropy_avail as f64 / entropy_pool_size as f64 * 100.0;
                format!("{}/{} bits ({:.0}%)", entropy_avail, entropy_pool_size, pct)
            } else {
                format!("{} bits", entropy_avail)
            },
        ),
    ];

    let mut lines: Vec<Line<'_>> = Vec::with_capacity(info_entries.len() + 4);

    // Title line
    lines.push(Line::from(vec![
        Span::styled(
            &info.hostname,
            Style::default()
                .fg(theme.fg_highlight)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("@", Style::default().fg(theme.fg_dim)),
        Span::styled(
            &info.distro,
            Style::default()
                .fg(theme.fg_highlight)
                .add_modifier(Modifier::BOLD),
        ),
    ]));

    // Separator
    let sep_len = display_width(&info.hostname) + 1 + display_width(&info.distro);
    lines.push(Line::from(Span::styled(
        "─".repeat(sep_len.min(inner.width as usize)),
        Style::default().fg(theme.border),
    )));

    // Info entries
    for (label, value) in &info_entries {
        lines.push(Line::from(vec![
            Span::styled(
                format!("{label:>10}"),
                Style::default()
                    .fg(theme.logo_color)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(" │ ", Style::default().fg(theme.border)),
            Span::styled(value.as_str(), Style::default().fg(theme.fg)),
        ]));
    }

    // Color palette bar (neofetch-style)
    lines.push(Line::from(""));
    let palette_colors = [
        theme.cpu_low,
        theme.cpu_mid,
        theme.cpu_high,
        theme.mem_used,
        theme.net_rx,
        theme.net_tx,
        theme.disk_read,
        theme.logo_color,
    ];
    let palette_spans: Vec<Span<'_>> = palette_colors
        .iter()
        .map(|&color| Span::styled("███", Style::default().fg(color)))
        .collect();
    lines.push(Line::from(palette_spans));

    let info_paragraph = Paragraph::new(lines);
    frame.render_widget(info_paragraph, chunks[1]);
}

/// The GPUs as listed in the info panel: comma-separated, or `N/A` when
/// none were found (the collector reports a lone `unknown` then).
fn gpu_label(gpus: &[String]) -> String {
    match gpus {
        [] => "N/A".to_string(),
        [only] if only == "unknown" => "N/A".to_string(),
        _ => gpus.join(", "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_separator_matches_the_title_width() {
        let info = SystemInfo {
            hostname: "ホスト".into(), // 9 bytes, 6 cells
            distro: "Arch".into(),
            ..Default::default()
        };
        let theme = Theme::cyberpunk();
        let backend = ratatui::backend::TestBackend::new(100, 30);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|f| render_system_detail(f, f.area(), &theme, &info, 0, 0, 0))
            .unwrap();
        let buf = terminal.backend().buffer();
        // The longest run of "─" below the title is the separator.
        let longest_run = (1..buf.area.height - 1)
            .map(|y| {
                let mut best = 0;
                let mut run = 0;
                for x in 1..buf.area.width - 1 {
                    if buf[(x, y)].symbol() == "─" {
                        run += 1;
                        best = best.max(run);
                    } else {
                        run = 0;
                    }
                }
                best
            })
            .max()
            .unwrap_or(0);
        assert_eq!(longest_run, 6 + 1 + 4, "hostname@distro is 11 cells wide");
    }

    #[test]
    fn test_raptop_logo_is_populated() {
        assert!(RAPTOP_LOGO.len() >= 5);
        for line in RAPTOP_LOGO {
            assert!(!line.is_empty());
        }
    }

    #[test]
    fn test_gpu_label() {
        assert_eq!(gpu_label(&[]), "N/A");
        assert_eq!(gpu_label(&["unknown".to_string()]), "N/A");
        assert_eq!(
            gpu_label(&["Intel UHD 620".to_string(), "NVIDIA MX150".to_string()]),
            "Intel UHD 620, NVIDIA MX150"
        );
    }

    #[test]
    fn test_system_detail_with_default_info_shows_no_gpu() {
        let theme = Theme::cyberpunk();
        let backend = ratatui::backend::TestBackend::new(100, 30);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|f| render_system_detail(f, f.area(), &theme, &SystemInfo::default(), 0, 0, 0))
            .unwrap();
        let buf = terminal.backend().buffer();
        let text: String = (0..buf.area.height)
            .flat_map(|y| (0..buf.area.width).map(move |x| (x, y)))
            .map(|pos| buf[pos].symbol().to_string())
            .collect();
        assert!(text.contains("N/A"), "{text}");
    }
}
