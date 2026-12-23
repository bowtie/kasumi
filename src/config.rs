//! Shared configuration for the overlay and its settings window.
//!
//! Stored as JSON in `%APPDATA%\\Kasumi\\config.json` (copied once from `%APPDATA%\\Overlay`, the
//! folder used before the rename). The overlay reloads it while running, so saving from the settings
//! window applies immediately. Unknown fields in an older file (offsets, monitor, frosted glass) are
//! ignored.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// A number from a config file: `default` when it is NaN or infinite, which `clamp` would pass through.
fn finite(v: f32, default: f32) -> f32 {
    if v.is_finite() { v } else { default }
}

fn default_opacity() -> f32 { TRANSPARENT }
/// The overlay's two looks: see-through, the game showing behind it while the chips stay readable
/// over bright scenes, or solid.
pub const TRANSPARENT: f32 = 0.88;
pub const OPAQUE: f32 = 1.0;
/// The config keys of some Bar groups.
fn keys(groups: &[BarGroup]) -> Vec<String> {
    groups.iter().map(|g| g.key().to_string()).collect()
}

/// The groups of `own` in the order of `keys`; one that isn't there comes after what is before it in `own`.
fn arranged(keys: &[String], own: &[BarGroup]) -> Vec<BarGroup> {
    let mut order: Vec<BarGroup> = Vec::new();
    for key in keys {
        if let Some(g) = BarGroup::from_key(key).filter(|g| own.contains(g) && !order.contains(g)) {
            order.push(g);
        }
    }
    for (i, &g) in own.iter().enumerate() {
        if !order.contains(&g) {
            let before = i.checked_sub(1).and_then(|b| order.iter().position(|o| *o == own[b]));
            order.insert(before.map_or(0, |b| b + 1), g);
        }
    }
    order
}

fn t() -> bool { true }

/// Panel geometry shared by the overlay and its preview (96-dpi units).
pub const PANEL_WIDTH: f32 = 420.0;
pub const PANEL_RADIUS: f32 = 14.0;
/// Gap between the panel and the edges of the game's monitor (96-dpi units).
pub const PANEL_MARGIN: f32 = 20.0;
/// Size of the frame pacing widget (96-dpi units).
pub const PACING_SIZE: (f32, f32) = (560.0, 324.0);
/// Size of the latency widget (96-dpi units).
pub const LATENCY_SIZE: (f32, f32) = (780.0, 366.0);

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
        self.pos_x = finite(self.pos_x, 0.0).clamp(0.0, 1.0);
        self.pos_y = finite(self.pos_y, 0.0).clamp(0.0, 1.0);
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
    pub fn name(self) -> &'static str {
        match self {
            PanelStyle::Bar => "Bar",
            PanelStyle::Card => "Card",
        }
    }
}

/// How often the numbers on the overlay update, in milliseconds, as PresentMon's overlay does. They average the last
/// second, so ten small steps in it glide; two, as other overlays have, leap back and forth.
pub const READOUT_MS: u64 = 100;

/// Width of the overlay's panel window: the widest style, a bar with every section.
pub const PANEL_WINDOW_WIDTH: f32 = 1200.0;
/// Which frame rate the FPS figure is while a game generates frames; without that they are the same.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FpsShown {
    /// Every frame on the screen, under the name of what generates them.
    Screen,
    /// The frames the game renders itself.
    Real,
    /// Both, the one on the screen first.
    #[default]
    #[serde(other)]
    Both,
}

impl FpsShown {
    /// The next one to pick.
    pub fn next(self) -> FpsShown {
        match self {
            FpsShown::Both => FpsShown::Screen,
            FpsShown::Screen => FpsShown::Real,
            FpsShown::Real => FpsShown::Both,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            FpsShown::Both => "Both",
            FpsShown::Screen => "Screen",
            FpsShown::Real => "Real",
        }
    }
}

/// What the stats panel can show: all of it on the Card, `design::GROUPS` in the Bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarGroup {
    /// The fps: always shown.
    Fps,
    /// Frame time.
    Frame,
    /// 1% and 0.1% lows, labelled. Off by default (the Card has them).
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
    /// The render API as a badge ("DX12", "Vulkan").
    Api,
    /// How the frames get on the screen ("Independent flip"), at the Card's top right.
    Mode,
    /// The frame graph, on the Card.
    Graph,
    /// What limits the frame rate: words on the Card, a light on the GPU's and the CPU's figure in the Bar.
    Limit,
    /// The slowest frame of the last 2 seconds, on the Card.
    Spike,
}

impl BarGroup {
    /// Every group, in the default order.
    pub const ALL: [BarGroup; 13] = [
        BarGroup::Api,
        BarGroup::Fps,
        BarGroup::Frame,
        BarGroup::Lows,
        BarGroup::Gpu,
        BarGroup::Cpu,
        BarGroup::Vram,
        BarGroup::Ram,
        BarGroup::Latency,
        BarGroup::Graph,
        BarGroup::Limit,
        BarGroup::Spike,
        BarGroup::Mode,
    ];

    /// The Card's hardware rows, in the usual order.
    pub const HARDWARE: [BarGroup; 4] = [BarGroup::Gpu, BarGroup::Cpu, BarGroup::Vram, BarGroup::Ram];

    /// The name the config file and the settings list use.
    pub fn key(self) -> &'static str {
        match self {
            BarGroup::Api => "api",
            BarGroup::Mode => "mode",
            BarGroup::Fps => "fps",
            BarGroup::Frame => "frame",
            BarGroup::Lows => "lows",
            BarGroup::Gpu => "gpu",
            BarGroup::Cpu => "cpu",
            BarGroup::Vram => "vram",
            BarGroup::Ram => "ram",
            BarGroup::Latency => "latency",
            BarGroup::Graph => "graph",
            BarGroup::Limit => "limit",
            BarGroup::Spike => "spike",
        }
    }

    /// What the settings list calls it, the same for the Card and the Bar.
    pub fn name(self) -> &'static str {
        match self {
            BarGroup::Api => "Graphics API",
            BarGroup::Mode => "Display mode",
            BarGroup::Fps => "FPS",
            BarGroup::Frame => "Frame time",
            BarGroup::Lows => "Lows",
            BarGroup::Gpu => "GPU",
            BarGroup::Cpu => "CPU",
            BarGroup::Vram => "VRAM",
            BarGroup::Ram => "RAM",
            BarGroup::Latency => "Latency",
            BarGroup::Graph => "Graph",
            BarGroup::Limit => "Bottleneck",
            BarGroup::Spike => "Spike",
        }
    }

    pub fn from_key(key: &str) -> Option<BarGroup> {
        BarGroup::ALL.into_iter().find(|g| g.key() == key)
    }
}

/// The overlay's global hotkeys, as text such as "Alt+K" (see `parse_hotkey`). An empty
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
}

impl Default for Hotkeys {
    fn default() -> Self {
        Hotkeys {
            toggle: "Alt+K".into(),
            panel: "Alt+1".into(),
            pacing: "Alt+3".into(),
            latency: "Alt+2".into(),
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
}

impl HotkeyAction {
    pub const ALL: [HotkeyAction; 4] =
        [HotkeyAction::Toggle, HotkeyAction::Panel, HotkeyAction::Latency, HotkeyAction::Pacing];

    pub fn name(self) -> &'static str {
        match self {
            HotkeyAction::Toggle => "Show or hide the overlay",
            HotkeyAction::Panel => "Stats panel",
            HotkeyAction::Pacing => "Frame pacing",
            HotkeyAction::Latency => "Latency",
        }
    }
}

impl Hotkeys {
    /// Moves the first versions' defaults (Ctrl+Shift+F8 to F11, and F12 to quit) to today's. Keys the
    /// user chose themselves are left as they are.
    fn migrate(&mut self) {
        let old = ["Ctrl+Shift+F11", "Ctrl+Shift+F8", "Ctrl+Shift+F9", "Ctrl+Shift+F10"];
        if [&self.toggle, &self.panel, &self.pacing, &self.latency].into_iter().zip(old).all(|(k, o)| k == o) {
            *self = Hotkeys::default();
        }
    }

    pub fn get(&self, action: HotkeyAction) -> &str {
        match action {
            HotkeyAction::Toggle => &self.toggle,
            HotkeyAction::Panel => &self.panel,
            HotkeyAction::Pacing => &self.pacing,
            HotkeyAction::Latency => &self.latency,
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
    /// Whether the overlay shows in game. Alt+K, the tray menu and the settings window
    /// all flip this one flag.
    pub enabled: bool,
    /// Panel background opacity, `TRANSPARENT` .. 1.0.
    pub opacity: f32,
    /// Panel position on the game's monitor: 0 = left/top edge, 0.5 = center, 1 = right/bottom edge.
    pub pos_x: f32,
    pub pos_y: f32,
    /// Where the Bar sits (same meaning as `pos_x` / `pos_y`, which are the Card's spot): each style
    /// keeps its own. New installs start the Bar at the top centre and the Card at the top left.
    pub bar_x: f32,
    pub bar_y: f32,
    /// The Bar attached to the top or bottom edge of the screen (a notch) instead of floating at its spot. Only the
    /// corners away from the screen's edges are round.
    pub bar_notch: bool,
    /// Where along its edge the notch is: 0 = in the left corner, 0.5 = centred, 1 = in the right corner.
    pub notch_x: f32,
    /// The notch on the bottom edge of the screen instead of the top.
    pub notch_bottom: bool,
    /// The groups the Bar shows, floating or as a notch (keys, see `BarGroup::key`; the fps always shows).
    pub bar_shown: Vec<String>,
    /// VRAM in the Bar: what the whole system uses instead of the game alone.
    pub bar_vram_system: bool,
    /// RAM in the Bar, the same way.
    pub bar_ram_system: bool,
    /// Whether the Bar lights up the GPU or the CPU while it limits the frame rate.
    pub bar_limit: bool,
    /// Frame time in the Bar: a recent hitch shows in red (true), or only the current frame time (the default).
    pub bar_frame_hitch: bool,
    /// The Bar's groups in the order the user arranged them (keys, see `BarGroup::key`). Groups missing from the list
    /// go where they usually are.
    pub bar_order: Vec<String>,
    /// The Card's hardware rows in the order the user arranged them, the same way.
    pub card_order: Vec<String>,
    /// Which frame rate the FPS is with frame generation, in the Card and the Bar.
    pub fps_shown: FpsShown,
    /// What the Card shows besides the fps.
    pub show_api: bool,
    /// The display mode at the top right.
    pub show_mode: bool,
    pub show_graph: bool,
    pub show_frame: bool,
    pub show_lows: bool,
    pub show_gpu: bool,
    pub show_cpu: bool,
    pub show_vram: bool,
    pub show_ram: bool,
    pub show_latency: bool,
    /// The slowest frame of the last 2 seconds, in the Card's last row.
    pub show_spike: bool,
    pub show_verdict: bool,
    /// The main stats panel (its spot is pos_x / pos_y).
    pub show_panel: bool,
    /// Frame pacing: session average, lows against the average, steadiness, CPU and GPU load.
    pub pacing: Widget,
    /// How the stats panel looks (the presets).
    pub style: PanelStyle,
    /// Latency: a graph of where each frame's time goes, and input-to-screen latency.
    pub latency: Widget,
    /// Global hotkeys.
    pub hotkeys: Hotkeys,
    /// The settings window without the preview beside it.
    pub compact: bool,
    /// How wide the preview beside the settings window is (96-dpi units).
    pub preview_w: f32,
    /// Whether closing the settings window quits Kasumi (the overlay too) instead of leaving it in
    /// the tray.
    pub close_quits: bool,
    /// Whether Kasumi asks GitHub once a day if a newer release exists. It only shows a notice.
    pub check_updates: bool,
    /// Whether Kasumi starts in the tray without opening the settings window.
    #[serde(default = "t")]
    pub start_in_tray: bool,
    /// The game the overlay follows, by file name ("Client-Win64-Shipping.exe"), or "" to follow
    /// whichever game is in front.
    pub pinned_game: String,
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
            bar_x: 0.5,
            bar_y: 0.0,
            bar_notch: false,
            notch_x: 0.5,
            notch_bottom: false,
            bar_shown: keys(&[BarGroup::Api, BarGroup::Frame, BarGroup::Gpu, BarGroup::Cpu, BarGroup::Vram, BarGroup::Ram, BarGroup::Latency]),
            bar_vram_system: false,
            bar_ram_system: false,
            bar_limit: t(),
            bar_frame_hitch: false,
            bar_order: Vec::new(),
            show_api: t(),
            show_mode: t(),
            card_order: Vec::new(),
            show_graph: t(),
            show_frame: t(),
            show_lows: t(),
            fps_shown: FpsShown::Both,
            show_gpu: t(),
            show_cpu: t(),
            show_vram: t(),
            show_ram: t(),
            show_latency: t(),
            show_spike: t(),
            show_verdict: t(),
            show_panel: t(),
            pacing: Widget { shown: false, pos_x: 1.0, pos_y: 1.0 },
            latency: Widget { shown: false, pos_x: 0.0, pos_y: 1.0 },
            style: PanelStyle::Card,
            hotkeys: Hotkeys::default(),
            compact: false,
            preview_w: 712.0,
            close_quits: false,
            check_updates: false,
            start_in_tray: true,
            theme: String::new(),
            pinned_game: String::new(),
        }
    }
}

/// What older files have besides: the Notch as a shape of its own, with its own figures, orders for each look, and frame
/// generation as a figure apart from the FPS.
#[derive(Default, Deserialize)]
#[serde(default)]
struct OldFile {
    notch_shown: Option<Vec<String>>,
    notch_limit: Option<bool>,
    notch_order: Vec<String>,
    design_orders: HashMap<String, Vec<String>>,
    show_framegen: Option<bool>,
}

impl OldFile {
    fn merge(self, c: &mut Config) {
        let card = self.show_framegen;
        self.merge_notch(c);
        if let Some(card) = card {
            let bar = c.bar_shown.iter().any(|k| k == "framegen");
            // Without the figure, the FPS was the one on the screen.
            c.fps_shown = if if c.style == PanelStyle::Card { card } else { bar } { FpsShown::Both } else { FpsShown::Screen };
            c.bar_shown.retain(|k| k != "framegen");
            c.bar_order.retain(|k| k != "framegen");
        }
    }

    /// Keeps the figures and the order of the one that was in use.
    fn merge_notch(mut self, c: &mut Config) {
        if self.notch_shown.is_none() {
            return;
        }
        if c.bar_notch {
            c.bar_shown = self.notch_shown.unwrap_or_default();
            c.bar_limit = self.notch_limit.unwrap_or(c.bar_limit);
            c.bar_order = self.notch_order;
        }
        if let Some(order) = self.design_orders.remove(if c.bar_notch { "notch-chips" } else { "bar-chips" }) {
            c.bar_order = order;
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

/// Where the Card's parts are, in 96-dpi units.
pub struct CardLayout {
    /// Where the frame section starts, under the line with the API and the display mode, and its height.
    pub section_top: f32,
    pub section: f32,
    /// The middle of the first hardware row; the others follow `ROW` apart.
    pub first_row: f32,
    /// The middle of the last line.
    pub footer: f32,
    pub height: f32,
}

impl CardLayout {
    pub const ROW: f32 = 32.0;

    /// With so much of the top line, the graph, the hardware rows (their number) and the last line. In between two whole states, as while
    /// a figure comes or goes in the preview, everything is in between too.
    pub fn new(header: f32, graph: f32, rows: f32, footer: f32) -> CardLayout {
        let section = 82.0 + 46.0 * graph;
        let section_top = 14.0 + 40.0 * header;
        let end = section_top + section;
        // The first row brings the space above it along.
        let (first, more) = (rows.min(1.0), (rows - 1.0).max(0.0) * Self::ROW);
        let line = end + 40.0 + 20.0 * first + more;
        let without = end + 14.0 + 36.0 * first + more;
        CardLayout { section_top, section, first_row: end + 32.0, footer: line, height: without + (line + 18.0 - without) * footer }
    }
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
        self.hotkeys.migrate();
        self.opacity = finite(self.opacity, TRANSPARENT).clamp(TRANSPARENT, 1.0);
        self.pos_x = finite(self.pos_x, 0.0).clamp(0.0, 1.0);
        self.pos_y = finite(self.pos_y, 0.0).clamp(0.0, 1.0);
        self.bar_x = finite(self.bar_x, 0.5).clamp(0.0, 1.0);
        self.bar_y = finite(self.bar_y, 0.0).clamp(0.0, 1.0);
        // A notch is centred or in a corner, never in between.
        self.notch_x = (finite(self.notch_x, 0.5).clamp(0.0, 1.0) * 2.0).round() / 2.0;
        self.preview_w = finite(self.preview_w, 712.0).clamp(420.0, 8000.0);
        self.pacing.sanitize();
        self.latency.sanitize();
        if !crate::theme::exists(&self.theme) {
            self.theme.clear();
        }
    }

    /// Top-left of the panel in physical pixels for a work area `(left, top, right, bottom)`.
    /// `panel_w` and `panel_h` are the panel's physical pixel size; the margin is `PANEL_MARGIN`.
    pub fn panel_position(&self, work: (i32, i32, i32, i32), panel_w: i32, panel_h: i32, scale: f32) -> (i32, i32) {
        match self.style {
            PanelStyle::Card => place(self.pos_x, self.pos_y, work, panel_w, panel_h, scale),
            // Stuck to the edge, no margin.
            PanelStyle::Bar if self.bar_notch => {
                let x = work.0 + (((work.2 - work.0) - panel_w).max(0) as f32 * self.notch_x).round() as i32;
                (x, if self.notch_bottom { work.3 - panel_h } else { work.1 })
            }
            PanelStyle::Bar => place(self.bar_x, self.bar_y, work, panel_w, panel_h, scale),
        }
    }

    /// Whether closing the settings window quits Kasumi (the overlay too) instead of leaving it in the tray.
    pub fn quits_on_close(&self) -> bool {
        self.close_quits
    }

    /// The Bar's groups that show, in order.
    pub fn bar_groups(&self) -> Vec<BarGroup> {
        self.bar_order().into_iter().filter(|&g| self.bar_group_on(g).unwrap_or(true)).collect()
    }

    /// Every group the Bar has, in the order the user chose (shown or not).
    pub fn bar_order(&self) -> Vec<BarGroup> {
        arranged(&self.bar_order, &crate::design::GROUPS)
    }

    /// The Card's hardware rows in the order the user chose (shown or not).
    pub fn card_rows(&self) -> Vec<BarGroup> {
        arranged(&self.card_order, &BarGroup::HARDWARE)
    }

    /// The figures of the stats panel that can change places, in its shape: all of the Bar's, the Card's hardware rows.
    pub fn movable(&self) -> Vec<BarGroup> {
        if self.style == PanelStyle::Card { self.card_rows() } else { self.bar_order() }
    }

    /// Whether a group is switched on in the Bar, or None for one that has no switch there (the fps always
    /// shows; the graph and the spike never do).
    pub fn bar_group_on(&self, g: BarGroup) -> Option<bool> {
        if g == BarGroup::Limit {
            // Not a figure of its own there, but the light on the GPU's and the CPU's.
            return Some(self.marks_limit());
        }
        (!matches!(g, BarGroup::Fps | BarGroup::Graph | BarGroup::Spike | BarGroup::Mode)).then(|| self.bar_shown.iter().any(|k| k == g.key()))
    }

    /// Switches a group on or off in the Bar (one that always shows ignores it).
    pub fn toggle_bar_group(&mut self, g: BarGroup) {
        if self.bar_group_on(g).is_none() {
            return;
        }
        if g == BarGroup::Limit {
            self.bar_limit = !self.bar_limit;
            return;
        }
        let shown = &mut self.bar_shown;
        match shown.iter().position(|k| k == g.key()) {
            Some(i) => {
                shown.remove(i);
            }
            None => shown.push(g.key().to_string()),
        }
    }

    /// Whether the Card shows a group, or None for one that always shows (the fps).
    pub fn card_group_on(&self, g: BarGroup) -> Option<bool> {
        Some(match g {
            BarGroup::Graph => self.show_graph,
            BarGroup::Frame => self.show_frame,
            BarGroup::Lows => self.show_lows,
            BarGroup::Gpu => self.show_gpu,
            BarGroup::Cpu => self.show_cpu,
            BarGroup::Vram => self.show_vram,
            BarGroup::Ram => self.show_ram,
            BarGroup::Latency => self.show_latency,
            BarGroup::Spike => self.show_spike,
            BarGroup::Limit => self.show_verdict,
            BarGroup::Api => self.show_api,
            BarGroup::Mode => self.show_mode,
            BarGroup::Fps => return None,
        })
    }

    /// Switches a group of the Card on or off (one that always shows ignores it).
    pub fn toggle_card_group(&mut self, g: BarGroup) {
        let Some(on) = self.card_group_on(g) else { return };
        let switch = match g {
            BarGroup::Graph => &mut self.show_graph,
            BarGroup::Frame => &mut self.show_frame,
            BarGroup::Lows => &mut self.show_lows,
            BarGroup::Gpu => &mut self.show_gpu,
            BarGroup::Cpu => &mut self.show_cpu,
            BarGroup::Vram => &mut self.show_vram,
            BarGroup::Ram => &mut self.show_ram,
            BarGroup::Latency => &mut self.show_latency,
            BarGroup::Spike => &mut self.show_spike,
            BarGroup::Limit => &mut self.show_verdict,
            BarGroup::Api => &mut self.show_api,
            BarGroup::Mode => &mut self.show_mode,
            BarGroup::Fps => return,
        };
        *switch = !on;
    }

    /// Whether the stats panel lights up what limits the frame rate, in its shape.
    pub fn marks_limit(&self) -> bool {
        match self.style {
            PanelStyle::Card => self.show_verdict,
            PanelStyle::Bar => self.bar_limit,
        }
    }

    /// Whether the stats panel shows a group in its shape, or None for one that always shows.
    pub fn group_on(&self, g: BarGroup) -> Option<bool> {
        if self.style == PanelStyle::Card { self.card_group_on(g) } else { self.bar_group_on(g) }
    }

    /// Switches a group of the stats panel on or off, for the shape it has (one it can't show ignores it).
    pub fn toggle_group(&mut self, g: BarGroup) {
        if !self.group_list().contains(&g) {
            return;
        }
        if self.style == PanelStyle::Card { self.toggle_card_group(g) } else { self.toggle_bar_group(g) }
    }

    /// The settings window's list, what the stats panel can show in its shape: the Card's figures from its top to its
    /// bottom, or the Bar's in the order they show there, then what lights up in them.
    pub fn group_list(&self) -> Vec<BarGroup> {
        match self.style {
            PanelStyle::Card => {
                let top = [BarGroup::Api, BarGroup::Mode, BarGroup::Fps, BarGroup::Frame, BarGroup::Graph, BarGroup::Lows];
                top.into_iter().chain(self.card_rows()).chain([BarGroup::Latency, BarGroup::Spike, BarGroup::Limit]).collect()
            }
            PanelStyle::Bar => self.bar_order().into_iter().chain([BarGroup::Limit]).collect(),
        }
    }

    /// Moves group `from` to where `to` is, among those that can change places.
    pub fn move_group(&mut self, from: BarGroup, to: BarGroup) {
        let mut order = self.movable();
        let (Some(a), Some(b)) = (order.iter().position(|&g| g == from), order.iter().position(|&g| g == to)) else { return };
        let g = order.remove(a);
        order.insert(b, g);
        *(if self.style == PanelStyle::Card { &mut self.card_order } else { &mut self.bar_order }) = keys(&order);
    }

    /// Estimated Bar width for the shown sections (the overlay measures the real one).
    pub fn bar_width(&self) -> f32 {
        crate::design::width(&self.bar_groups(), self.bar_notch, self)
    }

    /// Whether the stats panel is the Bar attached to the top or bottom edge.
    pub fn notched(&self) -> bool {
        self.style == PanelStyle::Bar && self.bar_notch
    }

    /// Which edge the notch is on, whether the bottom one, or None for another shape.
    pub fn notch_edge(&self) -> Option<bool> {
        self.notched().then_some(self.notch_bottom)
    }

    /// Which edges of the screen the stats panel is attached to: left, top, right, bottom.
    pub fn attached(&self) -> [bool; 4] {
        let notch = self.notched();
        [notch && self.notch_x == 0.0, notch && !self.notch_bottom, notch && self.notch_x == 1.0, notch && self.notch_bottom]
    }

    /// The spot of the stats panel in its style (the notch: at the top or bottom).
    pub fn panel_spot(&self) -> (f32, f32) {
        match self.style {
            PanelStyle::Card => (self.pos_x, self.pos_y),
            PanelStyle::Bar if self.bar_notch => (self.notch_x, if self.notch_bottom { 1.0 } else { 0.0 }),
            PanelStyle::Bar => (self.bar_x, self.bar_y),
        }
    }

    /// Moves the stats panel in its style; the notch stays at the top or bottom edge (a spot half way down keeps the
    /// edge it has).
    pub fn set_panel_spot(&mut self, (x, y): (f32, f32)) {
        match self.style {
            PanelStyle::Card => (self.pos_x, self.pos_y) = (x, y),
            PanelStyle::Bar if self.bar_notch => {
                self.notch_x = x;
                if y != 0.5 {
                    self.notch_bottom = y > 0.5;
                }
            }
            PanelStyle::Bar => (self.bar_x, self.bar_y) = (x, y),
        }
    }

    /// Size of the stats panel in its style, in 96-dpi units.
    pub fn panel_size(&self) -> (f32, f32) {
        match self.style {
            PanelStyle::Bar => (self.bar_width(), crate::design::sizes(self.bar_notch).height),
            PanelStyle::Card => (PANEL_WIDTH, self.panel_height()),
        }
    }

    /// Height of the Card for the enabled sections, in 96-dpi units.
    pub fn panel_height(&self) -> f32 {
        self.card_layout().height
    }

    /// Where the Card's parts are for the enabled sections.
    pub fn card_layout(&self) -> CardLayout {
        let part = |on: bool| if on { 1.0 } else { 0.0 };
        let rows = [self.show_gpu, self.show_cpu, self.show_vram, self.show_ram].map(part).iter().sum();
        CardLayout::new(part(self.show_api || self.show_mode), part(self.show_graph), rows, part(self.footer_shown()))
    }

    /// Whether the Card has its last row: latency, spike and bottleneck.
    pub fn footer_shown(&self) -> bool {
        self.show_latency || self.show_spike || self.show_verdict
    }

    /// Loads the config, or the defaults when there is none or it cannot be parsed.
    pub fn load() -> Self {
        Self::load_from(&Self::path())
    }

    /// Loads the config only when the file's modification time or size changed since `stamp`.
    /// A missing file reads as the defaults once, then waits until the file appears.
    pub fn load_if_changed(stamp: &mut Option<(std::time::SystemTime, u64)>) -> Option<Config> {
        const MISSING: Option<(std::time::SystemTime, u64)> = Some((std::time::SystemTime::UNIX_EPOCH, u64::MAX));
        match std::fs::metadata(Self::path()) {
            Ok(m) => {
                let sig = (m.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH), m.len());
                if *stamp == Some(sig) {
                    return None;
                }
                *stamp = Some(sig);
                Some(Self::load())
            }
            Err(_) => {
                if *stamp == MISSING {
                    return None;
                }
                *stamp = MISSING;
                Some(Config::default())
            }
        }
    }

    pub fn load_from(path: &Path) -> Self {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let mut c: Config = serde_json::from_str(&text).unwrap_or_default();
        if let Ok(old) = serde_json::from_str::<OldFile>(&text) {
            old.merge(&mut c);
        }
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
        let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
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
    fn bar_groups_follow_the_chosen_order() {
        let mut c = Config::default();
        assert_eq!(c.bar_order()[0], BarGroup::Api, "the API leads by default");
        c.move_group(BarGroup::Latency, BarGroup::Fps);
        let order = c.bar_order();
        assert_eq!(order.iter().position(|&g| g == BarGroup::Latency), Some(1));
        assert_eq!(order.len(), crate::design::GROUPS.len());
        c.bar_order.push("nonsense".into());
        c.bar_order.push("fps".into());
        assert_eq!(c.bar_order(), order, "unknown and repeated keys are ignored");
        assert_eq!(c.bar_groups()[0], BarGroup::Api);
    }

    #[test]
    fn the_notch_goes_to_the_corners_and_the_middle_of_the_top_and_bottom_edges() {
        let mut c = Config::default();
        c.style = PanelStyle::Bar;
        c.bar_notch = true;
        let work = (0, 0, 1920, 1080);
        assert_eq!(c.panel_position(work, 800, 40, 1.0), (560, 0));
        c.set_panel_spot((0.5, 1.0));
        assert!(c.notch_bottom);
        assert_eq!(c.panel_position(work, 800, 40, 1.0), (560, 1040));
        c.set_panel_spot((1.0, 0.5));
        assert!(c.notch_bottom, "a drop in the middle keeps the edge");
        assert_eq!(c.panel_position(work, 800, 40, 1.0), (1120, 1040));
        assert_eq!(c.attached(), [false, false, true, true]);
        c.set_panel_spot((0.0, 0.0));
        assert_eq!(c.panel_position(work, 800, 40, 1.0), (0, 0));
        assert_eq!(c.attached(), [true, true, false, false]);
        c.bar_notch = false;
        assert_eq!(c.attached(), [false; 4], "the bar floats");
        let mut odd: Config = serde_json::from_str(r#"{"notch_x": 0.8}"#).unwrap();
        odd.sanitize();
        assert_eq!(odd.notch_x, 1.0);
        assert_eq!(serde_json::from_str::<Config>("{}").unwrap().notch_x, 0.5, "older files keep it centred");
    }

    #[test]
    fn the_notch_is_the_bar_with_the_same_figures() {
        let mut c = Config { style: PanelStyle::Bar, ..Config::default() };
        assert!(!c.bar_groups().contains(&BarGroup::Lows), "lows start off: the Card has them");
        assert_eq!(c.bar_group_on(BarGroup::Fps), None, "the fps always shows");
        c.toggle_bar_group(BarGroup::Lows);
        c.move_group(BarGroup::Latency, BarGroup::Api);
        let groups = c.bar_groups();
        assert_eq!(groups[0], BarGroup::Latency);
        c.bar_notch = true;
        assert_eq!(c.bar_groups(), groups);
    }

    #[test]
    fn older_files_keep_the_figures_of_the_notch_if_that_was_in_use() {
        let path = std::env::temp_dir().join(format!("kasumi-config-notch-{}.json", std::process::id()));
        let load = |notch: bool| {
            let text = format!(
                r#"{{"style": "bar", "design": "chips", "bar_notch": {notch}, "bar_shown": ["gpu", "cpu"], "notch_shown": ["vram"], "notch_limit": false, "notch_order": ["gpu"], "design_orders": {{"notch-chips": ["vram", "fps"], "notch-small": ["fps"]}}}}"#
            );
            std::fs::write(&path, text).unwrap();
            Config::load_from(&path)
        };
        let c = load(true);
        assert_eq!((c.bar_groups(), c.bar_limit), (vec![BarGroup::Vram, BarGroup::Fps], false));
        c.save_to(&path).unwrap();
        assert_eq!(Config::load_from(&path), c, "saved, it is no older file any more");
        let c = load(false);
        assert_eq!((c.bar_groups(), c.bar_limit), (vec![BarGroup::Fps, BarGroup::Gpu, BarGroup::Cpu], true));
        for (figures, shown) in [(r#""gpu", "framegen""#, FpsShown::Both), (r#""gpu""#, FpsShown::Screen)] {
            std::fs::write(&path, format!(r#"{{"style": "bar", "show_framegen": true, "bar_shown": [{figures}]}}"#)).unwrap();
            let c = Config::load_from(&path);
            assert_eq!((c.fps_shown, c.bar_shown), (shown, vec![String::from("gpu")]));
        }
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn each_style_has_its_own_spot_and_the_notch_sticks_to_an_edge() {
        let work = (0, 0, 1920, 1080);
        let mut c = Config::default();
        assert_eq!(c.style, PanelStyle::Card);
        assert_eq!(c.panel_spot(), (0.0, 0.0), "the card starts top left");
        c.style = PanelStyle::Bar;
        assert_eq!(c.panel_spot(), (0.5, 0.0), "the bar starts top centre");
        c.set_panel_spot((1.0, 1.0));
        c.style = PanelStyle::Card;
        assert_eq!(c.panel_spot(), (0.0, 0.0), "moving the bar leaves the card alone");
        c.style = PanelStyle::Bar;
        c.bar_notch = true;
        c.set_panel_spot((0.5, 0.5));
        assert_eq!(c.panel_position(work, 600, 34, 1.0), (660, 0), "centred and flush with the top edge");
    }

    #[test]
    fn missing_or_corrupt_config_falls_back_to_defaults_and_round_trips() {
        let dir = std::env::temp_dir().join(format!("kasumi-config-test-{}", std::process::id()));
        let path = dir.join("config.json");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(Config::load_from(&path), Config::default());

        let mut c = Config::default();
        c.enabled = false;
        c.opacity = 0.9;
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
    fn a_file_with_the_old_update_rate_still_loads() {
        let c: Config = serde_json::from_str(r#"{"osd_rate": "2s", "show_ram": false}"#).unwrap();
        assert_eq!(c, Config { show_ram: false, ..Config::default() });
        assert!(!serde_json::to_string(&c).unwrap().contains("osd_rate"));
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
        let gpu = crate::design::group_width(BarGroup::Gpu, &c) + crate::design::gap(BarGroup::Gpu, BarGroup::Cpu);
        c.toggle_bar_group(BarGroup::Gpu);
        assert!((c.panel_size().0 - (all - gpu)).abs() < 0.01, "a switched-off section leaves the bar");
        c.bar_shown = keys(&BarGroup::ALL);
        let every = c.panel_size().0;
        assert!(every < PANEL_WINDOW_WIDTH, "every group at once fits the window: {every}");
        assert_eq!(c.panel_size().1, crate::design::sizes(false).height);
        c.show_graph = false;
        assert!(c.bar_groups().contains(&BarGroup::Fps), "fps always shows");

        // The style is saved by name.
        let text = serde_json::to_string(&c).unwrap();
        assert!(text.contains(r#""style":"bar""#), "{text}");
    }

    #[test]
    fn the_card_and_the_bar_keep_their_own_ticks() {
        for style in [PanelStyle::Bar, PanelStyle::Card] {
            let mut c = Config { style, ..Config::default() };
            for g in c.group_list() {
                let before = c.clone();
                c.toggle_group(g);
                // A switch that is offered does something, and only in this shape.
                assert_eq!(c != before, before.group_on(g).is_some(), "{style:?} {g:?}");
                let style = if style == PanelStyle::Card { PanelStyle::Bar } else { PanelStyle::Card };
                let other = |c: &Config| Config { style, ..c.clone() }.group_on(g);
                assert_eq!(other(&c), other(&before), "{g:?}");
            }
        }
        let bar = Config { style: PanelStyle::Bar, ..Config::default() };
        let mut lists = [Config::default().group_list(), bar.group_list()].map(|l| l.len());
        lists[0] -= 3; // Those that share a line.
        assert_eq!(lists[0], lists[1], "as many lines");
    }

    #[test]
    fn a_card_with_nothing_under_the_frame_section_ends_below_it() {
        let mut c = Config::default();
        for f in [&mut c.show_gpu, &mut c.show_cpu, &mut c.show_vram, &mut c.show_ram, &mut c.show_latency, &mut c.show_spike, &mut c.show_verdict] {
            *f = false;
        }
        assert_eq!(c.panel_height(), 54.0 + 128.0 + 14.0);
        c.show_spike = true;
        assert!(c.panel_height() > 54.0 + 128.0 + 14.0, "the spike alone has its row");
        c.show_api = false;
        assert_eq!(c.card_layout().section_top, 54.0, "the display mode keeps the top line");
        c.show_mode = false;
        assert_eq!(c.card_layout().section_top, 14.0, "nothing above the frame section");
    }

    #[test]
    fn the_cards_rows_change_places_among_themselves() {
        let mut c = Config::default();
        c.move_group(BarGroup::Ram, BarGroup::Gpu);
        assert_eq!(c.card_rows(), [BarGroup::Ram, BarGroup::Gpu, BarGroup::Cpu, BarGroup::Vram]);
        assert_eq!(c.group_list()[6..10], c.card_rows());
        let before = c.clone();
        c.move_group(BarGroup::Lows, BarGroup::Gpu);
        assert_eq!(c, before, "the others stay");
        assert_eq!(c.bar_order(), Config::default().bar_order(), "nor does the Bar change");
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
        assert!(c.show_spike, "files from before the spike show it");
        assert!(c.start_in_tray, "files from before the tray option start in the tray");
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
    fn the_first_defaults_move_to_the_new_ones_but_chosen_keys_stay() {
        let old = Hotkeys { toggle: "Ctrl+Shift+F11".into(), panel: "Ctrl+Shift+F8".into(), pacing: "Ctrl+Shift+F9".into(), latency: "Ctrl+Shift+F10".into() };
        let mut h = old.clone();
        h.migrate();
        assert_eq!(h, Hotkeys::default());
        let mut mine = Hotkeys { toggle: "Ctrl+Shift+F11".into(), panel: "Alt+P".into(), ..old };
        mine.migrate();
        assert_eq!(mine.panel, "Alt+P");
        assert_eq!(mine.toggle, "Ctrl+Shift+F11");
    }

    #[test]
    fn a_key_moves_to_the_last_action_given_it() {
        let mut h = Hotkeys::default();
        h.set(HotkeyAction::Panel, "Alt+K".into());
        assert_eq!(h.panel, "Alt+K");
        assert_eq!(h.toggle, "", "toggle lost its key");
        h.set(HotkeyAction::Pacing, String::new());
        assert_eq!(h.pacing, "");
    }
}
