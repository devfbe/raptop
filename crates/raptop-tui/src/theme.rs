//! # 🎨 Theming System
//!
//! A rich theming engine with multiple built-in color themes.
//! Each theme defines colors for every widget category, enabling
//! full visual customization of the dashboard.
//!
//! ## 🌈 Built-in Themes
//!
//! - **Cyberpunk** 🟣 — Neon purple/pink/cyan on dark. The default.
//! - **Dracula** 🧛 — Classic dark theme with pastel accents.
//! - **Nord** 🧊 — Arctic, blue-tinted minimalism.
//! - **Gruvbox** 🍂 — Retro warm tones.
//! - **Tokyo Night** 🌃 — Modern dark blue with vibrant highlights.
//! - **Catppuccin Mocha** 🐱 — Soothing pastel dark theme.
//! - **Matrix** 🟢 — Green on black. For the true hacker.

use ratatui::style::{Color, Modifier, Style};
use serde::{Deserialize, Serialize};

/// 🎨 Complete color theme for the raptop dashboard.
///
/// Every visual element in the TUI references this theme. Frontends
/// that use a different rendering engine can ignore this entirely and
/// define their own color system based on the same data models.
#[derive(Debug, Clone)]
pub struct Theme {
    /// Human-readable theme name.
    pub name: &'static str,

    // ─── Base colors ──────────────────────────────────────────────
    /// Default foreground color for text.
    pub fg: Color,
    /// Default background color.
    pub bg: Color,
    /// Dimmed / secondary text.
    pub fg_dim: Color,
    /// Highlighted / selected item foreground.
    pub fg_highlight: Color,
    /// Highlighted / selected item background.
    pub bg_highlight: Color,

    // ─── Widget borders ───────────────────────────────────────────
    /// Border color for panels.
    pub border: Color,
    /// Border color for the currently focused panel.
    pub border_focused: Color,
    /// Title color on panels.
    pub title: Color,

    // ─── CPU colors (gradient: low → mid → high) ─────────────────
    /// Low usage (CPU below 40 %, and the low end of other gauges).
    pub cpu_low: Color,
    /// Medium usage (CPU from 40 %).
    pub cpu_mid: Color,
    /// High usage (CPU from 80 %).
    pub cpu_high: Color,

    // ─── Memory colors ────────────────────────────────────────────
    /// Used memory.
    pub mem_used: Color,
    /// Page cache.
    pub mem_cached: Color,
    /// Kernel buffers.
    pub mem_buffers: Color,
    /// Free memory.
    pub mem_free: Color,
    /// Used swap.
    pub swap_used: Color,
    /// Memory held by zram.
    pub zram_used: Color,

    // ─── Network colors ───────────────────────────────────────────
    /// Received traffic.
    pub net_rx: Color,
    /// Transmitted traffic.
    pub net_tx: Color,

    // ─── Disk colors ──────────────────────────────────────────────
    /// Disk reads.
    pub disk_read: Color,
    /// Disk writes.
    pub disk_write: Color,
    /// Disk usage bars.
    pub disk_bar: Color,

    // ─── Process table ────────────────────────────────────────────
    /// Table header text.
    pub proc_header: Color,
    /// Selected row background.
    pub proc_selected_bg: Color,
    /// Selected row foreground.
    pub proc_selected_fg: Color,

    // ─── Sensor / temperature ─────────────────────────────────────
    /// Temperature well below the limit.
    pub temp_ok: Color,
    /// Temperature getting close to the limit.
    pub temp_warm: Color,
    /// Temperature near the limit.
    pub temp_hot: Color,
    /// Temperature at or above the critical limit.
    pub temp_critical: Color,

    // ─── Alert levels (matching core AlertLevel) ──────────────────
    /// [`AlertLevel::Ok`](raptop_core::alert::AlertLevel::Ok).
    pub alert_ok: Color,
    /// [`AlertLevel::Careful`](raptop_core::alert::AlertLevel::Careful).
    pub alert_careful: Color,
    /// [`AlertLevel::Warning`](raptop_core::alert::AlertLevel::Warning).
    pub alert_warning: Color,
    /// [`AlertLevel::Critical`](raptop_core::alert::AlertLevel::Critical).
    pub alert_critical: Color,

    // ─── Sparkline / graph accent colors ──────────────────────────
    /// Main graph and sparkline color.
    pub sparkline_primary: Color,
    /// Second series in graphs.
    pub sparkline_secondary: Color,

    // ─── Header / branding ────────────────────────────────────────
    /// The logo in the header.
    pub logo_color: Color,
    /// Header text.
    pub header_fg: Color,
}

/// 🏷️ Named theme variants for CLI selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemeName {
    /// Neon cyan and magenta on black (the default).
    #[default]
    Cyberpunk,
    /// The [Dracula](https://draculatheme.com) palette.
    Dracula,
    /// The [Nord](https://www.nordtheme.com) palette.
    Nord,
    /// The [Gruvbox](https://github.com/morhetz/gruvbox) dark palette.
    Gruvbox,
    /// The [Tokyo Night](https://github.com/folke/tokyonight.nvim) palette.
    TokyoNight,
    /// The [Catppuccin](https://catppuccin.com) Mocha palette.
    CatppuccinMocha,
    /// Green on black.
    Matrix,
}

impl ThemeName {
    /// All available theme names.
    pub const ALL: &'static [ThemeName] = &[
        ThemeName::Cyberpunk,
        ThemeName::Dracula,
        ThemeName::Nord,
        ThemeName::Gruvbox,
        ThemeName::TokyoNight,
        ThemeName::CatppuccinMocha,
        ThemeName::Matrix,
    ];

    /// Resolve this name to a full [`Theme`].
    pub fn to_theme(self) -> Theme {
        match self {
            ThemeName::Cyberpunk => Theme::cyberpunk(),
            ThemeName::Dracula => Theme::dracula(),
            ThemeName::Nord => Theme::nord(),
            ThemeName::Gruvbox => Theme::gruvbox(),
            ThemeName::TokyoNight => Theme::tokyo_night(),
            ThemeName::CatppuccinMocha => Theme::catppuccin_mocha(),
            ThemeName::Matrix => Theme::matrix(),
        }
    }
}

impl std::fmt::Display for ThemeName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ThemeName::Cyberpunk => write!(f, "cyberpunk"),
            ThemeName::Dracula => write!(f, "dracula"),
            ThemeName::Nord => write!(f, "nord"),
            ThemeName::Gruvbox => write!(f, "gruvbox"),
            ThemeName::TokyoNight => write!(f, "tokyo-night"),
            ThemeName::CatppuccinMocha => write!(f, "catppuccin-mocha"),
            ThemeName::Matrix => write!(f, "matrix"),
        }
    }
}

impl std::str::FromStr for ThemeName {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "cyberpunk" => Ok(ThemeName::Cyberpunk),
            "dracula" => Ok(ThemeName::Dracula),
            "nord" => Ok(ThemeName::Nord),
            "gruvbox" => Ok(ThemeName::Gruvbox),
            "tokyo-night" | "tokyonight" => Ok(ThemeName::TokyoNight),
            "catppuccin-mocha" | "catppuccin" | "mocha" => Ok(ThemeName::CatppuccinMocha),
            "matrix" => Ok(ThemeName::Matrix),
            _ => Err(format!(
                "Unknown theme '{}'. Available: {}",
                s,
                ThemeName::ALL
                    .iter()
                    .map(|t| t.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }
}

impl Theme {
    // ─── Helper: build a Style from this theme ────────────────────

    /// Base style (fg on bg).
    pub(crate) fn base_style(&self) -> Style {
        Style::default().fg(self.fg).bg(self.bg)
    }

    /// Style for widget borders.
    pub(crate) fn border_style(&self) -> Style {
        Style::default().fg(self.border)
    }

    /// Style for focused widget borders.
    pub(crate) fn border_focused_style(&self) -> Style {
        Style::default()
            .fg(self.border_focused)
            .add_modifier(Modifier::BOLD)
    }

    /// Style for the selected row in a table.
    pub(crate) fn selection_style(&self) -> Style {
        Style::default()
            .fg(self.proc_selected_fg)
            .bg(self.proc_selected_bg)
            .add_modifier(Modifier::BOLD)
    }

    /// Map a percentage (0-100) to a CPU color gradient.
    pub(crate) fn cpu_color_for_percent(&self, percent: f32) -> Color {
        if percent >= 80.0 {
            self.cpu_high
        } else if percent >= 40.0 {
            self.cpu_mid
        } else {
            self.cpu_low
        }
    }

    /// Map a memory usage percentage to a color.
    ///
    /// Uses higher thresholds than CPU because 60-70% memory usage
    /// is perfectly normal (page cache, buffers).
    pub(crate) fn mem_color_for_percent(&self, percent: f32) -> Color {
        if percent >= 90.0 {
            self.cpu_high
        } else if percent >= 70.0 {
            self.cpu_mid
        } else {
            self.cpu_low
        }
    }

    /// Map a temperature to a color based on thresholds.
    pub(crate) fn temp_color(&self, celsius: f32, critical: Option<f32>) -> Color {
        let crit = critical.unwrap_or(100.0);
        if celsius >= crit {
            self.temp_critical
        } else if celsius >= crit * 0.8 {
            self.temp_hot
        } else if celsius >= crit * 0.6 {
            self.temp_warm
        } else {
            self.temp_ok
        }
    }

    // ─── Built-in themes ──────────────────────────────────────────

    /// 🟣 **Cyberpunk** — Neon purple/pink/cyan on deep dark.
    pub fn cyberpunk() -> Self {
        Self {
            name: "Cyberpunk",
            fg: Color::Rgb(224, 224, 255),
            bg: Color::Rgb(13, 2, 33),
            fg_dim: Color::Rgb(120, 110, 150),
            fg_highlight: Color::Rgb(255, 255, 255),
            bg_highlight: Color::Rgb(80, 20, 120),
            border: Color::Rgb(100, 60, 180),
            border_focused: Color::Rgb(190, 50, 255),
            title: Color::Rgb(255, 80, 200),
            cpu_low: Color::Rgb(0, 255, 200),
            cpu_mid: Color::Rgb(255, 200, 50),
            cpu_high: Color::Rgb(255, 50, 80),
            mem_used: Color::Rgb(190, 50, 255),
            mem_cached: Color::Rgb(80, 180, 255),
            mem_buffers: Color::Rgb(50, 220, 180),
            mem_free: Color::Rgb(60, 60, 100),
            swap_used: Color::Rgb(255, 100, 150),
            zram_used: Color::Rgb(160, 110, 50),
            net_rx: Color::Rgb(0, 255, 200),
            net_tx: Color::Rgb(255, 80, 200),
            disk_read: Color::Rgb(0, 200, 255),
            disk_write: Color::Rgb(255, 150, 50),
            disk_bar: Color::Rgb(140, 80, 220),
            proc_header: Color::Rgb(255, 80, 200),
            proc_selected_bg: Color::Rgb(80, 20, 120),
            proc_selected_fg: Color::Rgb(255, 255, 255),
            temp_ok: Color::Rgb(0, 255, 200),
            temp_warm: Color::Rgb(255, 200, 50),
            temp_hot: Color::Rgb(255, 130, 50),
            temp_critical: Color::Rgb(255, 50, 50),
            alert_ok: Color::Rgb(0, 255, 200),
            alert_careful: Color::Rgb(80, 180, 255),
            alert_warning: Color::Rgb(255, 200, 50),
            alert_critical: Color::Rgb(255, 50, 50),
            sparkline_primary: Color::Rgb(190, 50, 255),
            sparkline_secondary: Color::Rgb(0, 255, 200),
            logo_color: Color::Rgb(255, 50, 200),
            header_fg: Color::Rgb(200, 200, 255),
        }
    }

    /// 🧛 **Dracula** — Dark theme with pastel accents.
    pub fn dracula() -> Self {
        Self {
            name: "Dracula",
            fg: Color::Rgb(248, 248, 242),
            bg: Color::Rgb(40, 42, 54),
            fg_dim: Color::Rgb(98, 114, 164),
            fg_highlight: Color::Rgb(255, 255, 255),
            bg_highlight: Color::Rgb(68, 71, 90),
            border: Color::Rgb(98, 114, 164),
            border_focused: Color::Rgb(189, 147, 249),
            title: Color::Rgb(255, 121, 198),
            cpu_low: Color::Rgb(80, 250, 123),
            cpu_mid: Color::Rgb(241, 250, 140),
            cpu_high: Color::Rgb(255, 85, 85),
            mem_used: Color::Rgb(189, 147, 249),
            mem_cached: Color::Rgb(139, 233, 253),
            mem_buffers: Color::Rgb(80, 250, 123),
            mem_free: Color::Rgb(68, 71, 90),
            swap_used: Color::Rgb(255, 121, 198),
            zram_used: Color::Rgb(170, 120, 60),
            net_rx: Color::Rgb(80, 250, 123),
            net_tx: Color::Rgb(255, 121, 198),
            disk_read: Color::Rgb(139, 233, 253),
            disk_write: Color::Rgb(241, 250, 140),
            disk_bar: Color::Rgb(189, 147, 249),
            proc_header: Color::Rgb(255, 121, 198),
            proc_selected_bg: Color::Rgb(68, 71, 90),
            proc_selected_fg: Color::Rgb(248, 248, 242),
            temp_ok: Color::Rgb(80, 250, 123),
            temp_warm: Color::Rgb(241, 250, 140),
            temp_hot: Color::Rgb(255, 184, 108),
            temp_critical: Color::Rgb(255, 85, 85),
            alert_ok: Color::Rgb(80, 250, 123),
            alert_careful: Color::Rgb(139, 233, 253),
            alert_warning: Color::Rgb(241, 250, 140),
            alert_critical: Color::Rgb(255, 85, 85),
            sparkline_primary: Color::Rgb(189, 147, 249),
            sparkline_secondary: Color::Rgb(80, 250, 123),
            logo_color: Color::Rgb(255, 121, 198),
            header_fg: Color::Rgb(248, 248, 242),
        }
    }

    /// 🧊 **Nord** — Arctic, blue-tinted minimalism.
    pub fn nord() -> Self {
        Self {
            name: "Nord",
            fg: Color::Rgb(216, 222, 233),
            bg: Color::Rgb(46, 52, 64),
            fg_dim: Color::Rgb(76, 86, 106),
            fg_highlight: Color::Rgb(236, 239, 244),
            bg_highlight: Color::Rgb(67, 76, 94),
            border: Color::Rgb(76, 86, 106),
            border_focused: Color::Rgb(136, 192, 208),
            title: Color::Rgb(129, 161, 193),
            cpu_low: Color::Rgb(163, 190, 140),
            cpu_mid: Color::Rgb(235, 203, 139),
            cpu_high: Color::Rgb(191, 97, 106),
            mem_used: Color::Rgb(129, 161, 193),
            mem_cached: Color::Rgb(136, 192, 208),
            mem_buffers: Color::Rgb(163, 190, 140),
            mem_free: Color::Rgb(67, 76, 94),
            swap_used: Color::Rgb(180, 142, 173),
            zram_used: Color::Rgb(150, 100, 80),
            net_rx: Color::Rgb(163, 190, 140),
            net_tx: Color::Rgb(208, 135, 112),
            disk_read: Color::Rgb(136, 192, 208),
            disk_write: Color::Rgb(235, 203, 139),
            disk_bar: Color::Rgb(129, 161, 193),
            proc_header: Color::Rgb(136, 192, 208),
            proc_selected_bg: Color::Rgb(67, 76, 94),
            proc_selected_fg: Color::Rgb(236, 239, 244),
            temp_ok: Color::Rgb(163, 190, 140),
            temp_warm: Color::Rgb(235, 203, 139),
            temp_hot: Color::Rgb(208, 135, 112),
            temp_critical: Color::Rgb(191, 97, 106),
            alert_ok: Color::Rgb(163, 190, 140),
            alert_careful: Color::Rgb(136, 192, 208),
            alert_warning: Color::Rgb(235, 203, 139),
            alert_critical: Color::Rgb(191, 97, 106),
            sparkline_primary: Color::Rgb(136, 192, 208),
            sparkline_secondary: Color::Rgb(163, 190, 140),
            logo_color: Color::Rgb(136, 192, 208),
            header_fg: Color::Rgb(216, 222, 233),
        }
    }

    /// 🍂 **Gruvbox** — Retro warm tones.
    pub fn gruvbox() -> Self {
        Self {
            name: "Gruvbox",
            fg: Color::Rgb(235, 219, 178),
            bg: Color::Rgb(40, 40, 40),
            fg_dim: Color::Rgb(146, 131, 116),
            fg_highlight: Color::Rgb(254, 228, 208),
            bg_highlight: Color::Rgb(80, 73, 69),
            border: Color::Rgb(146, 131, 116),
            border_focused: Color::Rgb(250, 189, 47),
            title: Color::Rgb(250, 189, 47),
            cpu_low: Color::Rgb(184, 187, 38),
            cpu_mid: Color::Rgb(250, 189, 47),
            cpu_high: Color::Rgb(204, 36, 29),
            mem_used: Color::Rgb(211, 134, 155),
            mem_cached: Color::Rgb(131, 165, 152),
            mem_buffers: Color::Rgb(184, 187, 38),
            mem_free: Color::Rgb(80, 73, 69),
            swap_used: Color::Rgb(254, 128, 25),
            zram_used: Color::Rgb(165, 100, 30),
            net_rx: Color::Rgb(184, 187, 38),
            net_tx: Color::Rgb(254, 128, 25),
            disk_read: Color::Rgb(131, 165, 152),
            disk_write: Color::Rgb(250, 189, 47),
            disk_bar: Color::Rgb(211, 134, 155),
            proc_header: Color::Rgb(250, 189, 47),
            proc_selected_bg: Color::Rgb(80, 73, 69),
            proc_selected_fg: Color::Rgb(254, 228, 208),
            temp_ok: Color::Rgb(184, 187, 38),
            temp_warm: Color::Rgb(250, 189, 47),
            temp_hot: Color::Rgb(254, 128, 25),
            temp_critical: Color::Rgb(204, 36, 29),
            alert_ok: Color::Rgb(184, 187, 38),
            alert_careful: Color::Rgb(131, 165, 152),
            alert_warning: Color::Rgb(250, 189, 47),
            alert_critical: Color::Rgb(204, 36, 29),
            sparkline_primary: Color::Rgb(250, 189, 47),
            sparkline_secondary: Color::Rgb(184, 187, 38),
            logo_color: Color::Rgb(250, 189, 47),
            header_fg: Color::Rgb(235, 219, 178),
        }
    }

    /// 🌃 **Tokyo Night** — Modern dark blue with vibrant highlights.
    pub fn tokyo_night() -> Self {
        Self {
            name: "Tokyo Night",
            fg: Color::Rgb(169, 177, 214),
            bg: Color::Rgb(26, 27, 38),
            fg_dim: Color::Rgb(86, 95, 137),
            fg_highlight: Color::Rgb(195, 232, 255),
            bg_highlight: Color::Rgb(41, 46, 66),
            border: Color::Rgb(86, 95, 137),
            border_focused: Color::Rgb(122, 162, 247),
            title: Color::Rgb(187, 154, 247),
            cpu_low: Color::Rgb(158, 206, 106),
            cpu_mid: Color::Rgb(224, 175, 104),
            cpu_high: Color::Rgb(247, 118, 142),
            mem_used: Color::Rgb(122, 162, 247),
            mem_cached: Color::Rgb(125, 207, 255),
            mem_buffers: Color::Rgb(158, 206, 106),
            mem_free: Color::Rgb(41, 46, 66),
            swap_used: Color::Rgb(187, 154, 247),
            zram_used: Color::Rgb(160, 110, 70),
            net_rx: Color::Rgb(115, 218, 202),
            net_tx: Color::Rgb(247, 118, 142),
            disk_read: Color::Rgb(125, 207, 255),
            disk_write: Color::Rgb(224, 175, 104),
            disk_bar: Color::Rgb(122, 162, 247),
            proc_header: Color::Rgb(187, 154, 247),
            proc_selected_bg: Color::Rgb(41, 46, 66),
            proc_selected_fg: Color::Rgb(195, 232, 255),
            temp_ok: Color::Rgb(158, 206, 106),
            temp_warm: Color::Rgb(224, 175, 104),
            temp_hot: Color::Rgb(255, 158, 100),
            temp_critical: Color::Rgb(247, 118, 142),
            alert_ok: Color::Rgb(158, 206, 106),
            alert_careful: Color::Rgb(125, 207, 255),
            alert_warning: Color::Rgb(224, 175, 104),
            alert_critical: Color::Rgb(247, 118, 142),
            sparkline_primary: Color::Rgb(122, 162, 247),
            sparkline_secondary: Color::Rgb(115, 218, 202),
            logo_color: Color::Rgb(187, 154, 247),
            header_fg: Color::Rgb(169, 177, 214),
        }
    }

    /// 🐱 **Catppuccin Mocha** — Soothing pastel dark theme.
    pub fn catppuccin_mocha() -> Self {
        Self {
            name: "Catppuccin Mocha",
            fg: Color::Rgb(205, 214, 244),
            bg: Color::Rgb(30, 30, 46),
            fg_dim: Color::Rgb(108, 112, 134),
            fg_highlight: Color::Rgb(245, 224, 220),
            bg_highlight: Color::Rgb(49, 50, 68),
            border: Color::Rgb(108, 112, 134),
            border_focused: Color::Rgb(137, 180, 250),
            title: Color::Rgb(203, 166, 247),
            cpu_low: Color::Rgb(166, 227, 161),
            cpu_mid: Color::Rgb(249, 226, 175),
            cpu_high: Color::Rgb(243, 139, 168),
            mem_used: Color::Rgb(137, 180, 250),
            mem_cached: Color::Rgb(148, 226, 213),
            mem_buffers: Color::Rgb(166, 227, 161),
            mem_free: Color::Rgb(49, 50, 68),
            swap_used: Color::Rgb(245, 194, 231),
            zram_used: Color::Rgb(170, 125, 95),
            net_rx: Color::Rgb(166, 227, 161),
            net_tx: Color::Rgb(245, 194, 231),
            disk_read: Color::Rgb(137, 220, 235),
            disk_write: Color::Rgb(250, 179, 135),
            disk_bar: Color::Rgb(203, 166, 247),
            proc_header: Color::Rgb(203, 166, 247),
            proc_selected_bg: Color::Rgb(49, 50, 68),
            proc_selected_fg: Color::Rgb(245, 224, 220),
            temp_ok: Color::Rgb(166, 227, 161),
            temp_warm: Color::Rgb(249, 226, 175),
            temp_hot: Color::Rgb(250, 179, 135),
            temp_critical: Color::Rgb(243, 139, 168),
            alert_ok: Color::Rgb(166, 227, 161),
            alert_careful: Color::Rgb(148, 226, 213),
            alert_warning: Color::Rgb(249, 226, 175),
            alert_critical: Color::Rgb(243, 139, 168),
            sparkline_primary: Color::Rgb(203, 166, 247),
            sparkline_secondary: Color::Rgb(166, 227, 161),
            logo_color: Color::Rgb(203, 166, 247),
            header_fg: Color::Rgb(205, 214, 244),
        }
    }

    /// 🟢 **Matrix** — Green on black. For the true hacker.
    pub fn matrix() -> Self {
        Self {
            name: "Matrix",
            fg: Color::Rgb(0, 220, 0),
            bg: Color::Rgb(0, 0, 0),
            fg_dim: Color::Rgb(0, 100, 0),
            fg_highlight: Color::Rgb(180, 255, 180),
            bg_highlight: Color::Rgb(0, 40, 0),
            border: Color::Rgb(0, 130, 0),
            border_focused: Color::Rgb(0, 255, 0),
            title: Color::Rgb(0, 255, 0),
            cpu_low: Color::Rgb(0, 180, 0),
            cpu_mid: Color::Rgb(0, 255, 0),
            cpu_high: Color::Rgb(255, 50, 50),
            mem_used: Color::Rgb(0, 220, 0),
            mem_cached: Color::Rgb(0, 160, 80),
            mem_buffers: Color::Rgb(0, 200, 120),
            mem_free: Color::Rgb(0, 40, 0),
            swap_used: Color::Rgb(0, 180, 0),
            zram_used: Color::Rgb(120, 110, 0),
            net_rx: Color::Rgb(0, 255, 0),
            net_tx: Color::Rgb(0, 180, 100),
            disk_read: Color::Rgb(0, 200, 0),
            disk_write: Color::Rgb(0, 255, 100),
            disk_bar: Color::Rgb(0, 180, 0),
            proc_header: Color::Rgb(0, 255, 0),
            proc_selected_bg: Color::Rgb(0, 60, 0),
            proc_selected_fg: Color::Rgb(180, 255, 180),
            temp_ok: Color::Rgb(0, 220, 0),
            temp_warm: Color::Rgb(100, 255, 0),
            temp_hot: Color::Rgb(200, 200, 0),
            temp_critical: Color::Rgb(255, 50, 50),
            alert_ok: Color::Rgb(0, 220, 0),
            alert_careful: Color::Rgb(0, 180, 100),
            alert_warning: Color::Rgb(200, 200, 0),
            alert_critical: Color::Rgb(255, 50, 50),
            sparkline_primary: Color::Rgb(0, 255, 0),
            sparkline_secondary: Color::Rgb(0, 180, 0),
            logo_color: Color::Rgb(0, 255, 0),
            header_fg: Color::Rgb(0, 220, 0),
        }
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::cyberpunk()
    }
}

/// 🧰 Utility: format bytes into human-readable strings (`1.0 KiB`).
pub(crate) fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    const TIB: f64 = GIB * 1024.0;

    let b = bytes as f64;
    if b >= TIB {
        format!("{:.1} TiB", b / TIB)
    } else if b >= GIB {
        format!("{:.1} GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.1} MiB", b / MIB)
    } else if b >= KIB {
        format!("{:.1} KiB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

/// 🧰 Utility: compact byte formatting using short suffixes (K/M/G/T).
///
/// Saves horizontal space compared to [`format_bytes`] — useful in
/// tight table columns.
pub(crate) fn format_bytes_short(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    const TIB: f64 = GIB * 1024.0;

    let b = bytes as f64;
    if b >= TIB {
        format!("{:.1}T", b / TIB)
    } else if b >= GIB {
        format!("{:.1}G", b / GIB)
    } else if b >= MIB {
        format!("{:.1}M", b / MIB)
    } else if b >= KIB {
        format!("{:.0}K", b / KIB)
    } else {
        format!("{bytes}B")
    }
}

/// 🧰 Utility: format bytes per second into human-readable rate strings.
pub(crate) fn format_bytes_rate(bytes_per_sec: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;

    let b = bytes_per_sec as f64;
    if b >= GIB {
        format!("{:.1} GiB/s", b / GIB)
    } else if b >= MIB {
        format!("{:.1} MiB/s", b / MIB)
    } else if b >= KIB {
        format!("{:.1} KiB/s", b / KIB)
    } else {
        format!("{bytes_per_sec} B/s")
    }
}

/// 🧰 Utility: format seconds into "Xd Xh Xm Xs" uptime string.
pub(crate) fn format_uptime(secs: u64) -> String {
    let days = secs / 86400;
    let hours = (secs % 86400) / 3600;
    let minutes = (secs % 3600) / 60;
    let seconds = secs % 60;

    if days > 0 {
        format!("{days}d {hours}h {minutes}m")
    } else if hours > 0 {
        format!("{hours}h {minutes}m {seconds}s")
    } else if minutes > 0 {
        format!("{minutes}m {seconds}s")
    } else {
        format!("{seconds}s")
    }
}

/// 🧰 Utility: format CPU time in seconds to "HH:MM:SS".
pub(crate) fn format_cpu_time(secs: u64) -> String {
    let hours = secs / 3600;
    let minutes = (secs % 3600) / 60;
    let seconds = secs % 60;
    format!("{hours:02}:{minutes:02}:{seconds:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_bytes_picks_binary_units() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(1023), "1023 B");
        assert_eq!(format_bytes(1024), "1.0 KiB");
        assert_eq!(format_bytes(1_048_576), "1.0 MiB");
        assert_eq!(format_bytes(1_073_741_824), "1.0 GiB");
    }

    #[test]
    fn test_all_themes_construct() {
        for name in ThemeName::ALL {
            let theme = name.to_theme();
            assert!(!theme.name.is_empty());
        }
    }

    #[test]
    fn test_theme_name_roundtrip() {
        for name in ThemeName::ALL {
            let s = name.to_string();
            let parsed: ThemeName = s.parse().unwrap();
            assert_eq!(*name, parsed);
        }
    }

    #[test]
    fn test_theme_name_from_str_error() {
        let result: Result<ThemeName, _> = "nonexistent".parse();
        assert!(result.is_err());
    }

    #[test]
    fn test_cpu_color_gradient() {
        let theme = Theme::cyberpunk();
        assert_eq!(theme.cpu_color_for_percent(10.0), theme.cpu_low);
        assert_eq!(theme.cpu_color_for_percent(50.0), theme.cpu_mid);
        assert_eq!(theme.cpu_color_for_percent(90.0), theme.cpu_high);
    }

    #[test]
    fn test_temp_color() {
        let theme = Theme::cyberpunk();
        assert_eq!(theme.temp_color(30.0, Some(100.0)), theme.temp_ok);
        assert_eq!(theme.temp_color(65.0, Some(100.0)), theme.temp_warm);
        assert_eq!(theme.temp_color(85.0, Some(100.0)), theme.temp_hot);
        assert_eq!(theme.temp_color(100.0, Some(100.0)), theme.temp_critical);
    }

    #[test]
    fn test_format_bytes() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1024), "1.0 KiB");
        assert_eq!(format_bytes(1_048_576), "1.0 MiB");
        assert_eq!(format_bytes(1_073_741_824), "1.0 GiB");
        assert_eq!(format_bytes(1_099_511_627_776), "1.0 TiB");
    }

    #[test]
    fn test_format_uptime() {
        assert_eq!(format_uptime(45), "45s");
        assert_eq!(format_uptime(125), "2m 5s");
        assert_eq!(format_uptime(3661), "1h 1m 1s");
        assert_eq!(format_uptime(90061), "1d 1h 1m");
    }

    #[test]
    fn test_format_cpu_time() {
        assert_eq!(format_cpu_time(0), "00:00:00");
        assert_eq!(format_cpu_time(3661), "01:01:01");
        assert_eq!(format_cpu_time(86400), "24:00:00");
    }

    #[test]
    fn test_format_bytes_rate() {
        assert_eq!(format_bytes_rate(500), "500 B/s");
        assert_eq!(format_bytes_rate(1024), "1.0 KiB/s");
        assert_eq!(format_bytes_rate(1_048_576), "1.0 MiB/s");
    }
}
