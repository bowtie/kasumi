//! Shared configuration for the overlay and its settings window.
//!
//! Stored as JSON in `%APPDATA%\\Kasumi\\config.json` (copied once from `%APPDATA%\\Overlay`, the
//! folder used before the rename). The overlay reloads it while running, so saving from the settings
//! window applies immediately. Unknown fields in an older file (offsets, monitor, frosted glass) are
//! ignored.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

fn default_opacity() -> f32 { 0.94 }
fn t() -> bool { true }

/// Panel geometry shared by the overlay, its preview and the blur host window (96-dpi units).
pub const PANEL_WIDTH: f32 = 420.0;
pub const PANEL_RADIUS: f32 = 14.0;
pub const GLASS_RADIUS: f32 = 8.0;
/// The tint drawn over the blurred backdrop, as a fraction of the opacity setting.
pub const GLASS_TINT: f32 = 0.6;
/// Gap between the panel and the edges of the game's monitor (96-dpi units).
pub const PANEL_MARGIN: f32 = 20.0;
/// Size of the frame pacing widget (96-dpi units).
pub const PACING_SIZE: (f32, f32) = (440.0, 212.0);
/// Size of the latency widget (96-dpi units).
pub const LATENCY_SIZE: (f32, f32) = (520.0, 288.0);

/// A floating widget next to the main panel: whether it shows, and its spot on the game's monitor
/// (0 = left/top edge, 0.5 = center, 1 = right/bottom edge, like the panel).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Widget {
    pub shown: bool,
    pub pos_x: f32,
    pub pos_y: f32,
}

impl Default for Widget {
    fn default() -> Self {
        Widget { shown: false, pos_x: 0.0, pos_y: 1.0 }
    }
}

impl Widget {
    fn sanitize(&mut self) {
        self.pos_x = self.pos_x.clamp(0.0, 1.0);
        self.pos_y = self.pos_y.clamp(0.0, 1.0);
    }
}

/// How the stats panel looks, picked in the settings window. The style only changes the panel's
/// look: the section switches still choose what it shows, and the other widgets are not affected.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PanelStyle {
    /// One thin horizontal strip: fps, then the shown sections side by side.
    Bar,
    /// The full card: fps and frame graph on top, hardware rows below. Styles this version does not
    /// know (the old "minimal") load as the card.
    #[default]
    #[serde(other)]
    Card,
}

impl PanelStyle {
    pub const ALL: [PanelStyle; 2] = [PanelStyle::Bar, PanelStyle::Card];

    pub fn name(self) -> &'static str {
        match self {
            PanelStyle::Bar => "Bar",
            PanelStyle::Card => "Card",
        }
    }
}

/// Width of the overlay's panel window: the widest style, a bar with every section.
pub const PANEL_WINDOW_WIDTH: f32 = 1200.0;
/// Height of the Bar strip and its padding at each end (96-dpi units).
pub const BAR_HEIGHT: f32 = 34.0;
pub const BAR_PAD: f32 = 14.0;
/// Space between two Bar groups; spacing alone sets them apart.
pub const BAR_SEP: f32 = 18.0;
/// Width of the Bar's frame-time trace.
pub const BAR_TRACE_W: f32 = 48.0;
/// Advance of one character of the Bar's monospace fonts (Maple Mono, 0.6 em): the big fps
/// number (17 px) and everything else (12 px). Used to size the Bar before it is drawn.
pub const BAR_CH_BIG: f32 = 10.2;
pub const BAR_CH: f32 = 7.2;

/// The Bar's groups, in order. Each takes the room of its widest usual text (`template`), so the
/// Bar keeps one width while the numbers change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarGroup {
    /// The frame generation running ("DLSS"), left of the fps; only while it runs.
    FrameGen,
    /// The fps: always shown.
    Fps,
    /// Frame time, and the frame-time trace when the graph section is on: always shown.
    Frame,
    /// 1% and 0.1% lows.
    Lows,
    /// GPU load and temperature.
    Gpu,
    /// CPU load.
    Cpu,
    /// VRAM in use.
    Vram,
    /// RAM in use.
    Ram,
    /// Latency (sim to screen).
    Latency,
}

/// One piece of a Bar group's template: its text, whether it uses the big font, and the space
/// before it.
pub type BarToken = (&'static str, bool, f32);


impl BarGroup {
    /// The group's widest usual text, piece by piece.
    /// The frame group depends on the graph.
    pub fn template(self, cfg: &Config) -> &'static [BarToken] {
        match self {
            BarGroup::FrameGen => &[("DLSS 4×", false, 0.0)],
            BarGroup::Fps => &[("000", true, 0.0), ("fps", false, 3.0)],
            BarGroup::Frame if cfg.show_graph => &[("00.0", false, 0.0), ("ms", false, 2.0), ("", false, 8.0 + BAR_TRACE_W)],
            BarGroup::Frame => &[("00.0", false, 0.0), ("ms", false, 2.0)],
            BarGroup::Lows => &[("low", false, 0.0), ("000", false, 5.0), ("/", false, 2.0), ("000", false, 2.0)],
            BarGroup::Gpu => &[("GPU", false, 0.0), ("00", false, 6.0), ("%", false, 1.0), ("00", false, 6.0), ("°", false, 1.0)],
            BarGroup::Cpu => &[("CPU", false, 0.0), ("00", false, 6.0), ("%", false, 1.0)],
            BarGroup::Vram => &[("VRAM", false, 0.0), ("00.0", false, 5.0), ("G", false, 1.0)],
            BarGroup::Ram => &[("RAM", false, 0.0), ("00.0", false, 5.0), ("G", false, 1.0)],
            BarGroup::Latency => &[("LAT", false, 0.0), ("00", false, 5.0), ("ms", false, 2.0)],
        }
    }

    /// Estimated width of the template, from the font advances.
    pub fn estimate(self, cfg: &Config) -> f32 {
        self.template(cfg)
            .iter()
            .map(|(t, big, gap)| gap + t.chars().count() as f32 * if *big { BAR_CH_BIG } else { BAR_CH })
            .sum()
    }
}

/// The overlay's global hotkeys, as text such as "Ctrl+Shift+F11" (see `parse_hotkey`). An empty
/// one is switched off. They can be changed in the settings window.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Hotkeys {
    /// Shows or hides the whole overlay (the same switch as the tray menu and the settings window).
    pub toggle: String,
    /// Shows or hides one part each.
    pub panel: String,
    pub pacing: String,
    pub latency: String,
    /// Closes the overlay.
    pub quit: String,
}

impl Default for Hotkeys {
    fn default() -> Self {
        Hotkeys {
            toggle: "Ctrl+Shift+F11".into(),
            panel: "Ctrl+Shift+F8".into(),
            pacing: "Ctrl+Shift+F9".into(),
            latency: "Ctrl+Shift+F10".into(),
            quit: "Ctrl+Shift+F12".into(),
        }
    }
}

/// What a hotkey does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotkeyAction {
    Toggle,
    Panel,
    Pacing,
    Latency,
    Quit,
}

impl HotkeyAction {
    pub const ALL: [HotkeyAction; 5] =
        [HotkeyAction::Toggle, HotkeyAction::Panel, HotkeyAction::Pacing, HotkeyAction::Latency, HotkeyAction::Quit];

    pub fn name(self) -> &'static str {
        match self {
            HotkeyAction::Toggle => "Show or hide the overlay",
            HotkeyAction::Panel => "Stats panel",
            HotkeyAction::Pacing => "Frame pacing",
            HotkeyAction::Latency => "Latency",
            HotkeyAction::Quit => "Quit Kasumi",
        }
    }
}

impl Hotkeys {
    pub fn get(&self, action: HotkeyAction) -> &str {
        match action {
            HotkeyAction::Toggle => &self.toggle,
            HotkeyAction::Panel => &self.panel,
            HotkeyAction::Pacing => &self.pacing,
            HotkeyAction::Latency => &self.latency,
            HotkeyAction::Quit => &self.quit,
        }
    }

    /// Sets `action`'s key. Another action that had the same key loses it.
    pub fn set(&mut self, action: HotkeyAction, key: String) {
        if !key.is_empty() {
            for other in HotkeyAction::ALL {
                if other != action && self.get(other) == key {
                    *self.slot(other) = String::new();
                }
            }
        }
        *self.slot(action) = key;
    }

    fn slot(&mut self, action: HotkeyAction) -> &mut String {
        match action {
            HotkeyAction::Toggle => &mut self.toggle,
            HotkeyAction::Panel => &mut self.panel,
            HotkeyAction::Pacing => &mut self.pacing,
            HotkeyAction::Latency => &mut self.latency,
            HotkeyAction::Quit => &mut self.quit,
        }
    }
}

// RegisterHotKey's modifier flags.
pub const MOD_ALT: u32 = 0x1;
pub const MOD_CONTROL: u32 = 0x2;
pub const MOD_SHIFT: u32 = 0x4;
pub const MOD_WIN: u32 = 0x8;

/// Keys a hotkey can use: name as written in the config, virtual-key code, and GPUI's name for it.
const KEYS: &[(&str, u32, &str)] = &[
    ("Space", 0x20, "space"),
    ("PageUp", 0x21, "pageup"),
    ("PageDown", 0x22, "pagedown"),
    ("End", 0x23, "end"),
    ("Home", 0x24, "home"),
    ("Left", 0x25, "left"),
    ("Up", 0x26, "up"),
    ("Right", 0x27, "right"),
    ("Down", 0x28, "down"),
    ("Insert", 0x2D, "insert"),
    ("Delete", 0x2E, "delete"),
];

/// The virtual-key code of a key name ("F11", "K", "7", "Home"), case ignored.
fn key_code(name: &str) -> Option<u32> {
    let upper = name.to_ascii_uppercase();
    if let Some(n) = upper.strip_prefix('F').and_then(|n| n.parse::<u32>().ok()) {
        return (1..=24).contains(&n).then_some(0x70 + n - 1);
    }
    if upper.len() == 1 {
        let c = upper.as_bytes()[0];
        if c.is_ascii_uppercase() || c.is_ascii_digit() {
            return Some(c as u32);
        }
    }
    KEYS.iter().find(|k| k.0.eq_ignore_ascii_case(name)).map(|k| k.1)
}

/// A hotkey's RegisterHotKey modifiers and virtual-key code, or None when the text is not a hotkey.
/// A hotkey needs Ctrl, Alt or Win, except the function keys, which can stand alone or with Shift.
pub fn parse_hotkey(text: &str) -> Option<(u32, u32)> {
    let mut mods = 0;
    let mut key = None;
    for part in text.split('+').map(str::trim) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => mods |= MOD_CONTROL,
            "alt" => mods |= MOD_ALT,
            "shift" => mods |= MOD_SHIFT,
            "win" => mods |= MOD_WIN,
            _ if key.is_none() => key = Some(key_code(part)?),
            _ => return None,
        }
    }
    let key = key?;
    let function_key = (0x70..=0x87).contains(&key);
    (function_key || mods & (MOD_CONTROL | MOD_ALT | MOD_WIN) != 0).then_some((mods, key))
}

/// The hotkey text for a key pressed in the settings window (GPUI's key name and modifiers), or
/// None when the key cannot be a hotkey (a modifier on its own, or a letter without Ctrl, Alt or Win).
pub fn hotkey_text(ctrl: bool, alt: bool, shift: bool, win: bool, key: &str) -> Option<String> {
    let name = if let Some(k) = KEYS.iter().find(|k| k.2 == key) {
        k.0.to_string()
    } else if key.len() == 1 && key.as_bytes()[0].is_ascii_alphanumeric() {
        key.to_ascii_uppercase()
    } else if key.len() >= 2 && key.starts_with('f') && key[1..].parse::<u32>().is_ok() {
        key.to_ascii_uppercase()
    } else {
        return None;
    };
    let mut text = String::new();
    for (on, m) in [(ctrl, "Ctrl"), (alt, "Alt"), (shift, "Shift"), (win, "Win")] {
        if on {
            text.push_str(m);
            text.push('+');
        }
    }
    text.push_str(&name);
    parse_hotkey(&text).map(|_| text)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Whether the overlay shows in game. Ctrl+Shift+F11, the tray menu and the settings window
    /// all flip this one flag.
    pub enabled: bool,
    /// Panel background opacity, 0.3 .. 1.0.
    pub opacity: f32,
    /// Panel position on the game's monitor: 0 = left/top edge, 0.5 = center, 1 = right/bottom edge.
    pub pos_x: f32,
    pub pos_y: f32,
    pub show_graph: bool,
    pub show_lows: bool,
    pub show_framegen: bool,
    pub show_gpu: bool,
    pub show_cpu: bool,
    pub show_vram: bool,
    pub show_ram: bool,
    pub show_latency: bool,
    pub show_verdict: bool,
    /// The main stats panel (its spot is pos_x / pos_y).
    pub show_panel: bool,
    /// Frame pacing: session average, lows against the average, steadiness, CPU and GPU load.
    pub pacing: Widget,
    /// Latency: a graph of where each frame's time goes, and input-to-screen latency.
    /// How the stats panel looks (the presets).
    pub style: PanelStyle,
    pub latency: Widget,
    /// Global hotkeys.
    pub hotkeys: Hotkeys,
    /// The settings window without the preview stage (only the settings column).
    pub compact: bool,
    /// Whether closing the settings window quits Kasumi (the overlay too) instead of leaving it in
    /// the tray. Debug builds always quit; see `quits_on_close`.
    pub close_quits: bool,
    /// The colour theme: the id of an opencode theme (see `kasumi::theme`), or "" for Kasumi's own.
    pub theme: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            enabled: t(),
            opacity: default_opacity(),
            pos_x: 0.0,
            pos_y: 0.0,
            show_graph: t(),
            show_lows: t(),
            show_framegen: t(),
            show_gpu: t(),
            show_cpu: t(),
            show_vram: t(),
            show_ram: t(),
            show_latency: t(),
            show_verdict: t(),
            show_panel: t(),
            pacing: Widget { shown: false, pos_x: 1.0, pos_y: 1.0 },
            latency: Widget { shown: false, pos_x: 0.0, pos_y: 1.0 },
            style: PanelStyle::Card,
            hotkeys: Hotkeys::default(),
            compact: false,
            close_quits: false,
            theme: String::new(),
        }
    }
}

/// Top-left in physical pixels of a box `w` x `h` (physical pixels) at spot `(fx, fy)` in a work area
/// `(left, top, right, bottom)`, keeping `PANEL_MARGIN` from each edge. 0 = left/top edge, 0.5 = center,
/// 1 = right/bottom edge.
pub fn place(fx: f32, fy: f32, work: (i32, i32, i32, i32), w: i32, h: i32, scale: f32) -> (i32, i32) {
    let (left, top, right, bottom) = work;
    let margin = PANEL_MARGIN * scale;
    let travel_x = ((right - left) as f32 - w as f32 - 2.0 * margin).max(0.0);
    let travel_y = ((bottom - top) as f32 - h as f32 - 2.0 * margin).max(0.0);
    let x = left as f32 + margin + fx.clamp(0.0, 1.0) * travel_x;
    let y = top as f32 + margin + fy.clamp(0.0, 1.0) * travel_y;
    (x.round() as i32, y.round() as i32)
}

impl Config {
    pub fn path() -> PathBuf {
        if let Some(path) = std::env::var_os("KASUMI_CONFIG") {
            return PathBuf::from(path);
        }
        if let Some(appdata) = std::env::var_os("APPDATA") {
            let path = PathBuf::from(&appdata).join("Kasumi").join("config.json");
            // Settings saved before the rename.
            let old = PathBuf::from(appdata).join("Overlay").join("config.json");
            if !path.exists() && old.exists() {
                if let Some(dir) = path.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let _ = std::fs::copy(&old, &path);
            }
            return path;
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(".config").join("kasumi").join("config.json");
        }
        PathBuf::from("kasumi-config.json")
    }

    pub fn sanitize(&mut self) {
        self.opacity = self.opacity.clamp(0.3, 1.0);
        self.pos_x = self.pos_x.clamp(0.0, 1.0);
        self.pos_y = self.pos_y.clamp(0.0, 1.0);
        self.pacing.sanitize();
        self.latency.sanitize();
        if !crate::theme::exists(&self.theme) {
            self.theme.clear();
        }
    }

    /// Top-left of the panel in physical pixels for a work area `(left, top, right, bottom)`.
    /// `panel_w` and `panel_h` are the panel's physical pixel size; the margin is `PANEL_MARGIN`.
    pub fn panel_position(&self, work: (i32, i32, i32, i32), panel_w: i32, panel_h: i32, scale: f32) -> (i32, i32) {
        place(self.pos_x, self.pos_y, work, panel_w, panel_h, scale)
    }

    /// Whether closing the settings window quits Kasumi: always in debug builds, so a rebuild never
    /// finds a copy left running in the tray.
    pub fn quits_on_close(&self) -> bool {
        cfg!(debug_assertions) || self.close_quits
    }

    /// The Bar's groups for the shown sections, in order. The frame graph does not fit a strip
    /// and is left out; the verdict tints the GPU or CPU label instead of a group of its own.
    pub fn bar_groups(&self) -> Vec<BarGroup> {
        [
            (BarGroup::FrameGen, self.show_framegen),
            (BarGroup::Fps, true),
            (BarGroup::Frame, true),
            (BarGroup::Lows, self.show_lows),
            (BarGroup::Gpu, self.show_gpu),
            (BarGroup::Cpu, self.show_cpu),
            (BarGroup::Vram, self.show_vram),
            (BarGroup::Ram, self.show_ram),
            (BarGroup::Latency, self.show_latency),
        ]
        .into_iter()
        .filter_map(|(g, on)| on.then_some(g))
        .collect()
    }

    /// Estimated Bar width for the shown sections (the overlay measures the real one).
    pub fn bar_width(&self) -> f32 {
        let groups = self.bar_groups();
        let text: f32 = groups.iter().map(|g| g.estimate(self)).sum();
        text + (groups.len() as f32 - 1.0) * BAR_SEP + 2.0 * BAR_PAD
    }

    /// Size of the stats panel in its style, in 96-dpi units.
    pub fn panel_size(&self) -> (f32, f32) {
        match self.style {
            PanelStyle::Bar => (self.bar_width(), BAR_HEIGHT),
            PanelStyle::Card => (PANEL_WIDTH, self.panel_height()),
        }
    }

    /// Logical height of the overlay panel for the enabled sections, in 96-dpi units.
    pub fn panel_height(&self) -> f32 {
        let sec_top = 54.0;
        let sec_h = if self.show_graph { 128.0 } else { 82.0 };
        let divider_y = sec_top + sec_h + 12.0;
        let first_cy = divider_y + 20.0;
        let rows = [self.show_gpu, self.show_cpu, self.show_vram, self.show_ram];
        let row_count = rows.iter().filter(|&&b| b).count();
        let mut panel_h = if row_count > 0 {
            first_cy + (row_count as f32 - 1.0) * 32.0 + 18.0
        } else {
            // Nothing under the frame section: the panel ends just below it, with no divider.
            sec_top + sec_h + 14.0
        };
        if self.show_latency || self.show_verdict {
            let footer_cy = if row_count > 0 {
                first_cy + (row_count as f32 - 1.0) * 32.0 + 28.0
            } else {
                divider_y + 28.0
            };
            panel_h = panel_h.max(footer_cy + 18.0);
        }
        panel_h
    }

    /// Loads the config, or the defaults when there is none or it cannot be parsed.
    pub fn load() -> Self {
        Self::load_from(&Self::path())
    }

    pub fn load_from(path: &Path) -> Self {
        let mut c: Config = std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        c.sanitize();
        c
    }

    pub fn save(&self) -> std::io::Result<()> {
        self.save_to(&Self::path())
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut c = self.clone();
        c.sanitize();
        let text = serde_json::to_string_pretty(&c).map_err(std::io::Error::other)?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, text)?;
        if std::fs::rename(&tmp, path).is_err() {
            // Windows rename does not always replace an existing file.
            let _ = std::fs::remove_file(path);
            std::fs::rename(&tmp, path)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_or_corrupt_config_falls_back_to_defaults_and_round_trips() {
        let dir = std::env::temp_dir().join(format!("kasumi-config-test-{}", std::process::id()));
        let path = dir.join("config.json");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(Config::load_from(&path), Config::default());

        let mut c = Config::default();
        c.enabled = false;
        c.opacity = 0.5;
        c.pos_x = 0.5;
        c.pos_y = 1.0;
        c.show_graph = false;
        c.show_ram = false;
        c.save_to(&path).unwrap();
        assert_eq!(Config::load_from(&path), c);

        std::fs::write(&path, "{ not json").unwrap();
        assert_eq!(Config::load_from(&path), Config::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_fields_are_ignored_and_values_clamped() {
        let path = std::env::temp_dir().join(format!("kasumi-config-clamp-{}.json", std::process::id()));
        let old = r#"{"opacity": 9.0, "offset_x": 140.0, "monitor": "primary", "frosted_glass": true, "show_ram": false}"#;
        std::fs::write(&path, old).unwrap();
        let c = Config::load_from(&path);
        assert_eq!(c.opacity, 1.0);
        assert!(!c.show_ram);
        assert_eq!(c.pos_x, 0.0);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn panel_sits_on_corners_and_edges_with_the_margin() {
        let mut c = Config::default();
        let work = (0, 0, 1920, 1080);
        for (fx, want_x) in [(0.0, 20), (0.5, 750), (1.0, 1480)] {
            for (fy, want_y) in [(0.0, 20), (0.5, 362), (1.0, 704)] {
                c.pos_x = fx;
                c.pos_y = fy;
                assert_eq!(c.panel_position(work, 420, 356, 1.0), (want_x, want_y));
            }
        }
        // A monitor to the right of the primary, at 150% scale: margin 30 px.
        c.pos_x = 1.0;
        c.pos_y = 0.0;
        assert_eq!(c.panel_position((1920, 0, 4480, 1440), 630, 534, 1.5), (4480 - 30 - 630, 30));
    }

    #[test]
    fn styles_size_the_panel_from_the_shown_sections() {
        let mut c = Config::default();
        assert_eq!(c.style, PanelStyle::Card, "old files and new installs get the card");
        assert_eq!(c.panel_size(), (PANEL_WIDTH, c.panel_height()));

        let old: Config = serde_json::from_str(r#"{"style": "minimal"}"#).unwrap();
        assert_eq!(old.style, PanelStyle::Card, "the removed minimal style loads as the card");

        c.style = PanelStyle::Bar;
        let all = c.panel_size().0;
        assert!(all > 500.0 && all < PANEL_WINDOW_WIDTH, "every section fits the window: {all}");
        let gpu = BarGroup::Gpu.estimate(&c) + BAR_SEP;
        c.show_gpu = false;
        assert!((c.panel_size().0 - (all - gpu)).abs() < 0.01, "a switched-off section leaves the bar");
        assert_eq!(c.panel_size().1, BAR_HEIGHT);
        c.show_graph = false;
        assert!(c.bar_groups().contains(&BarGroup::Fps), "fps always shows");
        assert_eq!(BarGroup::Frame.template(&c).len(), 2, "no trace without the graph");

        // The style is saved by name.
        let text = serde_json::to_string(&c).unwrap();
        assert!(text.contains(r#""style":"bar""#), "{text}");
    }

    #[test]
    fn a_card_with_nothing_under_the_frame_section_ends_below_it() {
        let mut c = Config::default();
        for f in [&mut c.show_gpu, &mut c.show_cpu, &mut c.show_vram, &mut c.show_ram, &mut c.show_latency, &mut c.show_verdict] {
            *f = false;
        }
        assert_eq!(c.panel_height(), 54.0 + 128.0 + 14.0);
    }

    #[test]
    fn widgets_round_trip_and_old_files_get_the_defaults() {
        let path = std::env::temp_dir().join(format!("kasumi-config-widgets-{}.json", std::process::id()));
        std::fs::write(&path, r#"{"opacity": 0.8, "pacing": {"shown": true, "pos_x": 7.0}}"#).unwrap();
        let c = Config::load_from(&path);
        assert!(c.show_panel, "files from before the widgets keep the panel");
        assert!(c.pacing.shown);
        assert_eq!(c.pacing.pos_x, 1.0, "clamped");
        assert!(!c.latency.shown);
        c.save_to(&path).unwrap();
        assert_eq!(Config::load_from(&path), c);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn hotkeys_parse_and_come_from_key_presses() {
        assert_eq!(parse_hotkey("Ctrl+Shift+F11"), Some((MOD_CONTROL | MOD_SHIFT, 0x7A)));
        assert_eq!(parse_hotkey("alt+k"), Some((MOD_ALT, b'K' as u32)));
        assert_eq!(parse_hotkey("F9"), Some((0, 0x78)), "function keys can stand alone");
        assert_eq!(parse_hotkey("Shift+K"), None, "a letter needs Ctrl, Alt or Win");
        assert_eq!(parse_hotkey("Ctrl+"), None);
        assert_eq!(parse_hotkey("Ctrl+K+L"), None);
        assert_eq!(parse_hotkey(""), None);
        assert_eq!(hotkey_text(true, false, true, false, "f8").as_deref(), Some("Ctrl+Shift+F8"));
        assert_eq!(hotkey_text(false, true, false, false, "pageup").as_deref(), Some("Alt+PageUp"));
        assert_eq!(hotkey_text(false, false, false, false, "k"), None);
        assert_eq!(hotkey_text(true, false, false, false, "shift"), None);
        for action in HotkeyAction::ALL {
            assert!(parse_hotkey(Hotkeys::default().get(action)).is_some(), "{action:?} default parses");
        }
    }

    #[test]
    fn a_key_moves_to_the_last_action_given_it() {
        let mut h = Hotkeys::default();
        h.set(HotkeyAction::Panel, "Ctrl+Shift+F11".into());
        assert_eq!(h.panel, "Ctrl+Shift+F11");
        assert_eq!(h.toggle, "", "toggle lost its key");
        h.set(HotkeyAction::Pacing, String::new());
        assert_eq!(h.pacing, "");
    }
}
