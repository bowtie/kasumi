//! Kasumi's settings window, drawn with GPUI. It runs in its own process, started by `kasumi.exe`
//! with `--settings` (or directly with `kasumi.exe --settings`).
//!
//! Layout: a stage on the left shows the overlay panel with sample data where it will sit on the
//! game's monitor; the inspector on the right holds the settings. Changes are written to the shared
//! config file as soon as they are made, and the running overlay applies them live.

use gpui::{
    App, AppContext as _, Bounds, ClickEvent, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Context, Div, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, PathBuilder, QuitMode, Render, Rgba, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, TaskExt as _, TitlebarOptions, Window,
    WindowBounds, WindowControlArea, WindowOptions, canvas, div, point, prelude::FluentBuilder as _, px,
    rgb, size,
};
use gpui_component::{
    Root, Theme, ThemeMode, h_flex,
    slider::{Slider, SliderEvent, SliderState},
    v_flex,
};
use gpui_platform::application;
use crate::config::{Config, HotkeyAction, LATENCY_SIZE, PACING_SIZE, PANEL_RADIUS, PANEL_WIDTH, Preset};

// Window chrome: Tokyo Night.
const BG_DEEP: u32 = 0x16161e;
const BG: u32 = 0x1a1b26;
const SURFACE: u32 = 0x24283b;
const LINE: u32 = 0x292e42;
const LINE_SOFT: u32 = 0x1f2335;
const TEXT: u32 = 0xc0caf5;
const TEXT_2: u32 = 0xa9b1d6;
const MUTED: u32 = 0x737aa2;
const FAINT: u32 = 0x565f89;
const ACCENT: u32 = 0x7aa2f7;
const DANGER: u32 = 0xf7768e;
const CLOSE_HOVER: u32 = 0xe81123;
const WHITE: u32 = 0xffffff;

// Colours from the overlay panel (src/main.rs).
const PANEL_BG: u32 = 0x24283b;
const PANEL_BORDER: u32 = 0x3b4261;
const PANEL_TEXT: u32 = 0xc0caf5;
const PANEL_DIM: u32 = 0x9aa5ce;
const PANEL_MUTED: u32 = 0x737aa2;
const PANEL_ACCENT: u32 = 0x7aa2f7;
const PANEL_OK: u32 = 0x9ece6a;
const PANEL_SECTION: u32 = 0x2f334d;
const PANEL_TEAL: u32 = 0x73daca;
const PANEL_YELLOW: u32 = 0xe0af68;
const PANEL_ORANGE: u32 = 0xff9e64;
const PANEL_RED: u32 = 0xf7768e;
const PANEL_MAGENTA: u32 = 0xbb9af7;

const OPACITY_RANGE: (f32, f32) = (0.3, 1.0);
const PREVIEW_W: f32 = PANEL_WIDTH;
const TITLEBAR_H: f32 = 38.0;
const INSPECTOR_W: f32 = 300.0;
/// Gap between the mock game screen and the stage edges.
const STAGE_MARGIN: f32 = 28.0;
/// Room under the stage for the hotkey line.
const STAGE_FOOTER_H: f32 = 40.0;
/// The mock game screen on the stage stands for a monitor this many 96-dpi units across, so the
/// widgets keep their real size relative to the screen.
const SCREEN: (f32, f32) = (1600.0, 900.0);
const WINDOW_SIZE: (f32, f32) = (1280.0, 780.0);
const WINDOW_MIN_SIZE: (f32, f32) = (COMPACT_W, 600.0);
/// Window width without the preview stage.
const COMPACT_W: f32 = 340.0;

/// The overlay's parts that can be placed: the main panel and the two widgets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Panel,
    Pacing,
    Latency,
}

impl Part {
    const ALL: [Part; 3] = [Part::Panel, Part::Pacing, Part::Latency];

    fn name(self) -> &'static str {
        match self {
            Part::Panel => "Stats panel",
            Part::Pacing => "Frame pacing",
            Part::Latency => "Latency",
        }
    }

    fn about(self) -> &'static str {
        match self {
            Part::Panel => "fps, frame graph, GPU, CPU, memory",
            Part::Pacing => "session average, lows, variation",
            Part::Latency => "where frame time goes, CPU vs GPU",
        }
    }

    fn color(self) -> u32 {
        match self {
            Part::Panel => PANEL_OK,
            Part::Pacing => PANEL_ACCENT,
            Part::Latency => PANEL_TEAL,
        }
    }

    fn shown(self, cfg: &Config) -> bool {
        match self {
            Part::Panel => cfg.show_panel,
            Part::Pacing => cfg.pacing.shown,
            Part::Latency => cfg.latency.shown,
        }
    }

    fn toggle(self, cfg: &mut Config) {
        match self {
            Part::Panel => cfg.show_panel = !cfg.show_panel,
            Part::Pacing => cfg.pacing.shown = !cfg.pacing.shown,
            Part::Latency => cfg.latency.shown = !cfg.latency.shown,
        }
    }

    fn spot(self, cfg: &Config) -> (f32, f32) {
        match self {
            Part::Panel => (cfg.pos_x, cfg.pos_y),
            Part::Pacing => (cfg.pacing.pos_x, cfg.pacing.pos_y),
            Part::Latency => (cfg.latency.pos_x, cfg.latency.pos_y),
        }
    }

    fn set_spot(self, cfg: &mut Config, (x, y): (f32, f32)) {
        match self {
            Part::Panel => (cfg.pos_x, cfg.pos_y) = (x, y),
            Part::Pacing => (cfg.pacing.pos_x, cfg.pacing.pos_y) = (x, y),
            Part::Latency => (cfg.latency.pos_x, cfg.latency.pos_y) = (x, y),
        }
    }

    /// Size in 96-dpi units, as drawn in game.
    fn size(self, cfg: &Config) -> (f32, f32) {
        match self {
            Part::Panel => (PANEL_WIDTH, cfg.panel_height()),
            Part::Pacing => PACING_SIZE,
            Part::Latency => LATENCY_SIZE,
        }
    }
}

thread_local! {
    /// How much the previews are scaled down to fit the mock screen. Set by the stage while it builds
    /// the previews; every size in the preview code goes through `sp`.
    static PREVIEW_SCALE: std::cell::Cell<f32> = const { std::cell::Cell::new(1.0) };
}

fn preview_k() -> f32 {
    PREVIEW_SCALE.with(|k| k.get())
}

/// A preview size in pixels at the current preview scale.
fn sp(v: f32) -> gpui::Pixels {
    px(v * preview_k())
}

/// Builds previews at scale `k`.
fn with_preview_scale<R>(k: f32, f: impl FnOnce() -> R) -> R {
    let old = PREVIEW_SCALE.with(|c| c.replace(k));
    let r = f();
    PREVIEW_SCALE.with(|c| c.set(old));
    r
}

/// The nine panel positions, in reading order: (pos_x, pos_y, name).
const POSITIONS: [(f32, f32, &str); 9] = [
    (0.0, 0.0, "Top left"),
    (0.5, 0.0, "Top"),
    (1.0, 0.0, "Top right"),
    (0.0, 0.5, "Left"),
    (0.5, 0.5, "Center"),
    (1.0, 0.5, "Right"),
    (0.0, 1.0, "Bottom left"),
    (0.5, 1.0, "Bottom"),
    (1.0, 1.0, "Bottom right"),
];

fn position_name(x: f32, y: f32) -> &'static str {
    POSITIONS
        .iter()
        .min_by(|a, b| {
            let da = (a.0 - x).abs() + (a.1 - y).abs();
            let db = (b.0 - x).abs() + (b.1 - y).abs();
            da.total_cmp(&db)
        })
        .map_or("Top left", |p| p.2)
}

/// A widget being dragged on the stage: which, and where the pointer holds it (window pixels from
/// the widget's top-left).
struct Drag {
    part: Part,
    grab: (f32, f32),
    /// The pointer now, in window pixels.
    at: (f32, f32),
}

/// Where the mock game screen sits in the window, and its scale (window pixels per 96-dpi unit).
#[derive(Clone, Copy, Default)]
struct ScreenRect {
    left: f32,
    top: f32,
    k: f32,
}

impl ScreenRect {
    /// Top-left of `part` on the screen, in window pixels.
    fn part_origin(self, part: Part, cfg: &Config) -> (f32, f32) {
        let (w, h) = part.size(cfg);
        let (fx, fy) = part.spot(cfg);
        let (x, y) = crate::config::place(fx, fy, (0, 0, SCREEN.0 as i32, SCREEN.1 as i32), w as i32, h as i32, 1.0);
        (self.left + x as f32 * self.k, self.top + y as f32 * self.k)
    }

    /// The spot nearest to a widget whose top-left is at `origin` (window pixels).
    fn nearest_spot(self, part: Part, cfg: &Config, origin: (f32, f32)) -> (f32, f32) {
        let (w, h) = part.size(cfg);
        let m = crate::config::PANEL_MARGIN;
        let travel = |screen: f32, size: f32| (screen - size - 2.0 * m).max(1.0);
        let fx = ((origin.0 - self.left) / self.k - m) / travel(SCREEN.0, w);
        let fy = ((origin.1 - self.top) / self.k - m) / travel(SCREEN.1, h);
        let snap = |f: f32| (f.clamp(0.0, 1.0) * 2.0).round() / 2.0;
        (snap(fx), snap(fy))
    }
}

struct Settings {
    cfg: Config,
    path: std::path::PathBuf,
    /// The part whose spot and sections the inspector shows.
    selected: Part,
    drag: Option<Drag>,
    /// The mock screen as last drawn, for turning pointer positions into spots.
    screen: ScreenRect,
    /// The last save error, shown until a save works again.
    error: Option<String>,
    opacity: Entity<SliderState>,
    /// The hotkey being recorded: the next key combination pressed becomes its key.
    recording: Option<HotkeyAction>,
    focus: FocusHandle,
    /// Stage width while the preview shows, kept so it slides back in at the same size.
    stage_w: f32,
    /// True while the window slides between compact and full.
    sliding: bool,
    _slide: Option<gpui::Task<()>>,
    _subs: Vec<Subscription>,
    _poll: gpui::Task<()>,
}

impl Settings {
    fn new(cx: &mut Context<Self>) -> Self {
        let cfg = Config::load();
        let opacity = cx.new(|_| {
            SliderState::new()
                .min(OPACITY_RANGE.0)
                .max(OPACITY_RANGE.1)
                .step(0.01)
                .default_value(cfg.opacity)
        });
        let sub = cx.subscribe(&opacity, |this: &mut Settings, _, event: &SliderEvent, cx| {
            let v = match event {
                SliderEvent::Change(v) | SliderEvent::Release(v) => v.start(),
            };
            this.cfg.opacity = v.clamp(OPACITY_RANGE.0, OPACITY_RANGE.1);
            if matches!(event, SliderEvent::Release(_)) {
                this.save();
            }
            cx.notify();
        });
        // The hotkeys and the tray menu switch the overlay and its parts on or off in the config
        // file: pick that up.
        let poll = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_millis(500)).await;
            let file = Config::load();
            let alive = this.update(cx, |this: &mut Settings, cx| {
                let c = &mut this.cfg;
                let before = (c.enabled, c.show_panel, c.pacing.shown, c.latency.shown);
                let now = (file.enabled, file.show_panel, file.pacing.shown, file.latency.shown);
                if before != now {
                    (c.enabled, c.show_panel, c.pacing.shown, c.latency.shown) = now;
                    cx.notify();
                }
            });
            if alive.is_err() {
                break;
            }
        });
        Settings {
            cfg,
            path: Config::path(),
            selected: Part::Panel,
            drag: None,
            screen: ScreenRect::default(),
            error: None,
            opacity,
            recording: None,
            focus: cx.focus_handle(),
            stage_w: WINDOW_SIZE.0 - INSPECTOR_W - 1.0,
            sliding: false,
            _slide: None,
            _subs: vec![sub],
            _poll: poll,
        }
    }

    fn save(&mut self) {
        self.error = self.cfg.save_to(&self.path).err().map(|e| format!("Could not save settings: {e}"));
    }

    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let compact = self.cfg.compact;
        self.cfg = Config::default();
        self.cfg.compact = compact;
        let o = self.cfg.opacity;
        self.opacity.update(cx, |s, cx| s.set_value(o, window, cx));
        self.save();
        cx.notify();
    }

    /// Slides the preview stage out (compact: only the settings column) or back in. The window
    /// narrows or widens from its right edge while the stage slides under the settings column.
    fn set_compact(&mut self, compact: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.cfg.compact == compact || self.sliding {
            return;
        }
        self.cfg.compact = compact;
        self.save();
        if window.is_maximized() {
            cx.notify();
            return;
        }
        let viewport = window.viewport_size();
        let from = viewport.width.as_f32();
        let to = if compact { COMPACT_W } else { INSPECTOR_W + 1.0 + self.stage_w };
        let height = viewport.height;
        self.sliding = true;
        cx.notify();
        self._slide = Some(cx.spawn_in(window, async move |this, cx| {
            const STEPS: u32 = 16;
            for i in 1..=STEPS {
                cx.background_executor().timer(std::time::Duration::from_millis(14)).await;
                let t = i as f32 / STEPS as f32;
                let eased = 1.0 - (1.0 - t).powi(3);
                let w = from + (to - from) * eased;
                let last = i == STEPS;
                let alive = cx.update(|window, app| {
                    window.resize(size(px(w), height));
                    this.update(app, |this, cx| {
                        if last {
                            this.sliding = false;
                        }
                        cx.notify();
                    })
                });
                if !matches!(alive, Ok(Ok(()))) {
                    break;
                }
            }
        }));
    }

    /// Takes a key press while a hotkey is being recorded: Esc cancels, Backspace or Delete clears
    /// the key, a combination that can be a hotkey becomes it.
    fn record_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(action) = self.recording else { return };
        let k = &ev.keystroke;
        let m = &k.modifiers;
        let plain = !(m.control || m.alt || m.shift || m.platform);
        match k.key.as_str() {
            "escape" if plain => self.recording = None,
            "backspace" | "delete" if plain => {
                self.cfg.hotkeys.set(action, String::new());
                self.recording = None;
                self.save();
            }
            key => {
                if let Some(text) = crate::config::hotkey_text(m.control, m.alt, m.shift, m.platform, key) {
                    self.cfg.hotkeys.set(action, text);
                    self.recording = None;
                    self.save();
                }
            }
        }
        cx.stop_propagation();
        cx.notify();
    }
}

/// Green when relaxed, yellow when busy, red when maxed out (same rule as the overlay).
fn load_color(pct: f32) -> u32 {
    if pct >= 95.0 {
        PANEL_RED
    } else if pct >= 80.0 {
        PANEL_YELLOW
    } else {
        PANEL_OK
    }
}

fn fake_frame_times() -> Vec<f32> {
    let mut v: Vec<f32> = (0..110)
        .map(|i| {
            let t = i as f32;
            7.0 + 0.55 * (t * 0.33).sin() + 0.35 * (t * 0.9 + 1.0).sin() + 0.2 * (t * 2.3).sin()
        })
        .collect();
    for (i, spike) in [(28usize, 15.5f32), (64, 11.0), (92, 18.0)] {
        v[i] = spike;
        if i > 0 {
            v[i - 1] = v[i - 1].max(spike * 0.55);
        }
    }
    v
}

fn fake_usage(base: f32, amp: f32, phase: f32) -> Vec<f32> {
    (0..60)
        .map(|i| {
            let t = i as f32;
            (base + amp * (t * 0.30 + phase).sin() + amp * 0.35 * (t * 0.83 + phase * 1.7).sin())
                .clamp(0.0, 100.0)
        })
        .collect()
}

/// Text whose left edge is at `left` (in preview pixels), vertically centred on `cy`.
fn abs_text(
    left: f32,
    cy: f32,
    text: impl Into<SharedString>,
    size: f32,
    weight: FontWeight,
    color: Rgba,
    h: f32,
) -> Div {
    let text: SharedString = text.into();
    div()
        .absolute()
        .left(sp(left))
        .top(sp(cy - h / 2.0))
        .h(sp(h))
        .flex()
        .items_center()
        .text_size(sp(size))
        .font_weight(weight)
        .text_color(color)
        .child(text)
}

/// Text whose right edge is at `right_edge` (in preview pixels), vertically centred on `cy`.
fn abs_right_text(
    right_edge: f32,
    cy: f32,
    text: impl Into<SharedString>,
    size: f32,
    weight: FontWeight,
    color: Rgba,
    h: f32,
) -> Div {
    let text: SharedString = text.into();
    div()
        .absolute()
        .right(sp(PREVIEW_W - right_edge))
        .top(sp(cy - h / 2.0))
        .h(sp(h))
        .flex()
        .items_center()
        .text_size(sp(size))
        .font_weight(weight)
        .text_color(color)
        .child(text)
}

/// A value in the value font followed by a smaller dim unit, ending at `right_edge`.
fn value_unit(right_edge: f32, cy: f32, value: impl Into<SharedString>, unit: &'static str, color: Rgba) -> Div {
    let value: SharedString = value.into();
    let gap = if unit.starts_with('%') { 0.0 } else { 4.0 };
    h_flex()
        .absolute()
        .right(sp(PREVIEW_W - right_edge))
        .top(sp(cy - 12.0))
        .h(sp(24.0))
        .items_center()
        .gap(sp(gap))
        .child(
            div()
                .text_size(sp(17.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color)
                .child(value),
        )
        .child(
            div()
                .text_size(sp(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(PANEL_DIM))
                .mt(sp(2.0))
                .child(unit),
        )
}

fn row_label(label: &'static str, hex: u32, cy: f32, limit: bool) -> Div {
    if limit {
        div()
            .absolute()
            .left(sp(8.0))
            .top(sp(cy - 13.0))
            .h(sp(26.0))
            .px(sp(6.0))
            .rounded(sp(6.0))
            .bg(rgb(hex).opacity(0.28))
            .flex()
            .items_center()
            .text_size(sp(17.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(hex))
            .child(label)
    } else {
        div()
            .absolute()
            .left(sp(14.0))
            .top(sp(cy - 13.0))
            .h(sp(26.0))
            .flex()
            .items_center()
            .text_size(sp(17.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(hex))
            .child(label)
    }
}

/// An area graph with a soft fill and a line, scaled to `top_value`. Sizes are in preview units.
fn area_canvas(left: f32, top: f32, w: f32, h: f32, values: Vec<f32>, top_value: f32, hex: u32) -> gpui::AnyElement {
    lines_canvas(left, top, w, h, vec![(values, hex, 1.0)], top_value, true)
}

/// Line graphs over the same span, scaled to `top_value`; `fill` adds a soft fill under each line.
/// Each series is (values oldest first, colour, line opacity). Sizes are in preview units: the scale
/// is taken now, because the paint closure runs after the stage has reset it.
fn lines_canvas(
    left: f32,
    top: f32,
    w: f32,
    h: f32,
    series: Vec<(Vec<f32>, u32, f32)>,
    top_value: f32,
    fill: bool,
) -> gpui::AnyElement {
    let k = preview_k();
    let (pw, ph) = (w * k, h * k);
    let stroke_w = (1.5 * k).max(1.0);
    canvas(
        move |_, _, _| series,
        move |bounds, series, window, _| {
            let ox = bounds.origin.x.as_f32();
            let oy = bounds.origin.y.as_f32();
            for (values, hex, alpha) in series {
                if values.len() < 2 {
                    continue;
                }
                let color = rgb(hex);
                let n = (values.len() - 1) as f32;
                let pts: Vec<(f32, f32)> = values
                    .iter()
                    .enumerate()
                    .map(|(i, v)| (i as f32 / n * pw, ph - (v / top_value).clamp(0.0, 1.0) * ph))
                    .collect();
                if fill {
                    let mut f = PathBuilder::fill();
                    f.move_to(point(px(ox), px(oy + ph)));
                    for &(x, y) in &pts {
                        f.line_to(point(px(ox + x), px(oy + y)));
                    }
                    f.line_to(point(px(ox + pw), px(oy + ph)));
                    f.close();
                    if let Ok(path) = f.build() {
                        window.paint_path(path, color.opacity(0.28 * alpha));
                    }
                }
                let mut stroke = PathBuilder::stroke(px(stroke_w));
                stroke.move_to(point(px(ox + pts[0].0), px(oy + pts[0].1)));
                for &(x, y) in &pts[1..] {
                    stroke.line_to(point(px(ox + x), px(oy + y)));
                }
                if let Ok(path) = stroke.build() {
                    window.paint_path(path, color.opacity(alpha));
                }
            }
        },
    )
    .absolute()
    .left(sp(left))
    .top(sp(top))
    .w(sp(w))
    .h(sp(h))
    .into_any_element()
}

/// The overlay panel as it is drawn in game, with fake data and the current config.
fn preview_panel(cfg: &Config) -> Div {
    let opacity = cfg.opacity.clamp(OPACITY_RANGE.0, OPACITY_RANGE.1);
    let sec_top = 54.0;
    let sec_h = if cfg.show_graph { 128.0 } else { 82.0 };
    let divider_y = sec_top + sec_h + 12.0;
    let first_cy = divider_y + 20.0;
    let rows = [cfg.show_gpu, cfg.show_cpu, cfg.show_vram, cfg.show_ram];
    let row_count = rows.iter().filter(|&&b| b).count();
    let footer_shown = cfg.show_latency || cfg.show_verdict;
    let panel_h = cfg.panel_height();
    let footer_cy = if row_count > 0 {
        first_cy + (row_count as f32 - 1.0) * 32.0 + 28.0
    } else {
        divider_y + 28.0
    };

    let mut el: Vec<gpui::AnyElement> = Vec::new();
    let semibold = FontWeight::SEMIBOLD;
    let medium = FontWeight::MEDIUM;

    // Header: render API and display mode.
    el.push(
        abs_text(14.0, 24.0, "Direct3D 12", 17.0, semibold, rgb(PANEL_ACCENT), 24.0).into_any_element(),
    );
    el.push(
        abs_right_text(PREVIEW_W - 14.0, 24.0, "Borderless", 17.0, semibold, rgb(PANEL_OK), 24.0)
            .into_any_element(),
    );
    el.push(
        div()
            .absolute()
            .left(sp(14.0))
            .right(sp(14.0))
            .top(sp(44.0))
            .h(sp(1.0))
            .bg(rgb(PANEL_BORDER))
            .into_any_element(),
    );

    // Frame section.
    el.push(
        div()
            .absolute()
            .left(sp(14.0))
            .top(sp(sec_top))
            .w(sp(PREVIEW_W - 28.0))
            .h(sp(sec_h))
            .rounded(sp(10.0))
            .bg(rgb(PANEL_SECTION).opacity(0.9))
            .into_any_element(),
    );
    el.push(
        h_flex()
            .absolute()
            .left(sp(26.0))
            .top(sp(sec_top + 2.0))
            .h(sp(58.0))
            .items_center()
            .gap(sp(16.0))
            .child(
                div()
                    .text_size(sp(46.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(PANEL_OK))
                    .child("142"),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(sp(4.0))
                    .child(
                        div()
                            .text_size(sp(17.0))
                            .font_weight(semibold)
                            .text_color(rgb(PANEL_TEXT))
                            .child("7.0"),
                    )
                    .child(
                        div()
                            .text_size(sp(12.0))
                            .font_weight(medium)
                            .text_color(rgb(PANEL_DIM))
                            .mt(sp(2.0))
                            .child("ms"),
                    ),
            )
            .into_any_element(),
    );
    if cfg.show_framegen {
        el.push(
            abs_text(126.0, sec_top + 54.0, "real 71 · FG 2.0×", 12.0, medium, rgb(PANEL_MAGENTA), 20.0)
                .into_any_element(),
        );
    }
    if cfg.show_lows {
        for (label, value, cy) in [("1%", "98", sec_top + 20.0), ("0.1%", "61", sec_top + 42.0)] {
            el.push(
                h_flex()
                    .absolute()
                    .right(sp(26.0))
                    .top(sp(cy - 10.0))
                    .h(sp(20.0))
                    .items_center()
                    .gap(sp(6.0))
                    .child(
                        div()
                            .text_size(sp(12.0))
                            .font_weight(medium)
                            .text_color(rgb(PANEL_DIM))
                            .mt(sp(2.0))
                            .child(label),
                    )
                    .child(
                        div()
                            .text_size(sp(17.0))
                            .font_weight(semibold)
                            .text_color(rgb(PANEL_TEXT))
                            .child(value),
                    )
                    .into_any_element(),
            );
        }
    }
    if cfg.show_graph {
        el.push(area_canvas(
            24.0,
            sec_top + 70.0,
            372.0,
            50.0,
            fake_frame_times(),
            15.4,
            PANEL_ACCENT,
        ));
    }

    el.push(
        div()
            .absolute()
            .left(sp(14.0))
            .right(sp(14.0))
            .top(sp(divider_y))
            .h(sp(1.0))
            .bg(rgb(PANEL_BORDER))
            .into_any_element(),
    );

    // Hardware rows.
    let verdict = "CPU bound";
    let mut cy = first_cy;
    if cfg.show_gpu {
        el.push(row_label("GPU", PANEL_TEAL, cy, false).into_any_element());
        el.push(value_unit(146.0, cy, "87", "%", rgb(load_color(87.0))).into_any_element());
        el.push(value_unit(214.0, cy, "5.8", "ms", rgb(PANEL_TEXT)).into_any_element());
        el.push(value_unit(274.0, cy, "67", "°C", rgb(PANEL_TEXT)).into_any_element());
        el.push(value_unit(330.0, cy, "248", "W", rgb(PANEL_TEXT)).into_any_element());
        el.push(area_canvas(
            342.0,
            cy - 11.0,
            64.0,
            22.0,
            fake_usage(87.0, 5.0, 0.3),
            100.0,
            PANEL_TEAL,
        ));
        cy += 32.0;
    }
    if cfg.show_cpu {
        el.push(row_label("CPU", PANEL_ORANGE, cy, verdict == "CPU bound").into_any_element());
        el.push(value_unit(146.0, cy, "64", "%", rgb(load_color(64.0))).into_any_element());
        el.push(value_unit(214.0, cy, "6.1", "ms", rgb(PANEL_TEXT)).into_any_element());
        el.push(value_unit(330.0, cy, "31", "% game", rgb(PANEL_DIM)).into_any_element());
        el.push(area_canvas(
            342.0,
            cy - 11.0,
            64.0,
            22.0,
            fake_usage(64.0, 8.0, 1.7),
            100.0,
            PANEL_ORANGE,
        ));
        cy += 32.0;
    }
    for (show, label, hex, value, game, frac) in [
        (cfg.show_vram, "VRAM", PANEL_ACCENT, "8.6 / 12.0", "5.1", 8.6 / 12.0f32),
        (cfg.show_ram, "RAM", PANEL_MAGENTA, "14.2 / 32.0", "8.4", 14.2 / 32.0f32),
    ] {
        if !show {
            continue;
        }
        el.push(row_label(label, hex, cy, false).into_any_element());
        el.push(value_unit(234.0, cy, value, "GB", rgb(PANEL_TEXT)).into_any_element());
        el.push(value_unit(330.0, cy, game, "GB game", rgb(PANEL_DIM)).into_any_element());
        el.push(
            div()
                .absolute()
                .left(sp(342.0))
                .top(sp(cy - 3.0))
                .w(sp(64.0))
                .h(sp(6.0))
                .rounded(sp(2.0))
                .bg(rgb(PANEL_BORDER))
                .child(
                    div()
                        .w(sp(64.0 * frac))
                        .h_full()
                        .rounded(sp(2.0))
                        .bg(rgb(hex)),
                )
                .into_any_element(),
        );
        cy += 32.0;
    }

    // Footer.
    if footer_shown {
        if cfg.show_latency {
            el.push(
                abs_text(14.0, footer_cy, "latency 12.3 ms", 12.0, medium, rgb(PANEL_MUTED), 20.0)
                    .into_any_element(),
            );
        }
        if cfg.show_verdict {
            el.push(
                abs_right_text(PREVIEW_W - 14.0, footer_cy, verdict, 12.0, medium, rgb(PANEL_ORANGE), 20.0)
                    .into_any_element(),
            );
        }
    }


    div()
        .relative()
        .w(sp(PREVIEW_W))
        .h(sp(panel_h))
        .rounded(sp(PANEL_RADIUS))
        .bg(rgb(PANEL_BG).opacity(opacity))
        .shadow_lg()
        .text_color(rgb(PANEL_TEXT))
        .font_family("Maple Mono NF")
        .children(el)
}

/// Text whose right edge is `right` preview pixels from the right edge of its widget.
fn abs_right(right: f32, cy: f32, text: impl Into<SharedString>, size: f32, weight: FontWeight, color: Rgba, h: f32) -> Div {
    let text: SharedString = text.into();
    div()
        .absolute()
        .right(sp(right))
        .top(sp(cy - h / 2.0))
        .h(sp(h))
        .flex()
        .items_center()
        .text_size(sp(size))
        .font_weight(weight)
        .text_color(color)
        .child(text)
}

/// A filled box in preview units.
fn abs_box(left: f32, top: f32, w: f32, h: f32, radius: f32, color: Rgba) -> Div {
    div().absolute().left(sp(left)).top(sp(top)).w(sp(w)).h(sp(h)).rounded(sp(radius)).bg(color)
}

/// A wobbly sample series around `base`, `n` points long.
fn wave(n: usize, base: f32, amp: f32, seed: f32) -> Vec<f32> {
    (0..n)
        .map(|i| {
            let t = i as f32;
            (base + amp * (t * 0.21 + seed).sin() + amp * 0.5 * (t * 0.77 + seed * 2.3).sin()).max(0.0)
        })
        .collect()
}

/// The background, title row and divider the widgets share. An empty title leaves the row to the
/// caller (the latency widget puts the GPU and CPU there).
fn widget_shell(cfg: &Config, (w, h): (f32, f32), title: &'static str, right: Option<(&'static str, u32)>, el: Vec<gpui::AnyElement>) -> Div {
    let opacity = cfg.opacity.clamp(OPACITY_RANGE.0, OPACITY_RANGE.1);
    let medium = FontWeight::MEDIUM;
    div()
        .relative()
        .w(sp(w))
        .h(sp(h))
        .rounded(sp(PANEL_RADIUS))
        .bg(rgb(PANEL_BG).opacity(opacity))
        .shadow_lg()
        .text_color(rgb(PANEL_TEXT))
        .font_family("Maple Mono NF")
        .when(!title.is_empty(), |d| d.child(abs_text(14.0, 22.0, title, 17.0, FontWeight::SEMIBOLD, rgb(PANEL_ACCENT), 24.0)))
        .when_some(right, |d, (s, c)| d.child(abs_right(14.0, 22.0, s, 12.0, medium, rgb(c), 20.0)))
        .child(abs_box(14.0, 40.0, w - 28.0, 1.0, 0.0, rgb(PANEL_BORDER)))
        .children(el)
}

/// A run of text pieces (text, size, colour) starting at `left`, centred on `cy`, `gap` apart.
fn text_run(left: f32, cy: f32, gap: f32, pieces: Vec<(String, f32, u32)>) -> gpui::AnyElement {
    h_flex()
        .absolute()
        .left(sp(left))
        .top(sp(cy - 12.0))
        .h(sp(24.0))
        .items_center()
        .gap(sp(gap))
        .children(pieces.into_iter().map(|(s, size, c)| {
            div()
                .text_size(sp(size))
                .font_weight(if size > 14.0 { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                .text_color(rgb(c))
                .child(s)
        }))
        .into_any_element()
}

/// The frame pacing widget as drawn in game (see `draw_pacing` in src/main.rs), with sample data.
fn preview_pacing(cfg: &Config) -> Div {
    let (w, h) = PACING_SIZE;
    let bar_l = 14.0 + 112.0;
    let col_l = w - 14.0 - 84.0;
    let medium = FontWeight::MEDIUM;
    let s = |t: &str, size: f32, c: u32| (t.to_string(), size, c);
    let mut el: Vec<gpui::AnyElement> = Vec::new();
    el.push(text_run(14.0, 62.0, 6.0, vec![s("47.3", 17.0, PANEL_TEXT), s("seconds", 12.0, PANEL_DIM)]));
    el.push(text_run(14.0, 90.0, 6.0, vec![s("141.8", 17.0, PANEL_OK), s("avg fps", 12.0, PANEL_DIM)]));
    for (label, value, frac, color, cy) in [("1% low", "128.40", 0.905, PANEL_OK, 62.0), ("0.1% low", "97.12", 0.685, PANEL_RED, 90.0)] {
        let bw = w - 14.0 - bar_l;
        el.push(abs_box(bar_l, cy - 11.0, bw, 22.0, 5.0, rgb(PANEL_BORDER).opacity(0.8)).into_any_element());
        el.push(abs_box(bar_l, cy - 11.0, bw * frac, 22.0, 5.0, rgb(color).opacity(0.55)).into_any_element());
        el.push(abs_text(bar_l + 8.0, cy, label, 12.0, medium, rgb(PANEL_TEXT), 20.0).into_any_element());
        el.push(
            h_flex()
                .absolute()
                .right(sp(22.0))
                .top(sp(cy - 10.0))
                .h(sp(20.0))
                .items_center()
                .gap(sp(5.0))
                .child(div().text_size(sp(12.0)).font_weight(medium).child(value))
                .child(div().text_size(sp(12.0)).font_weight(medium).text_color(rgb(PANEL_DIM)).child("fps"))
                .into_any_element(),
        );
    }
    el.push(text_run(14.0, 120.0, 6.0, vec![
        s("avg frame", 12.0, PANEL_DIM),
        s("7.052", 12.0, PANEL_TEXT),
        s("ms", 12.0, PANEL_DIM),
        s(" target 6.944 · cap 144", 12.0, PANEL_MUTED),
    ]));
    el.push(text_run(14.0, 140.0, 6.0, vec![
        s("render latency", 12.0, PANEL_DIM),
        s("13.5", 12.0, PANEL_TEXT),
        s("ms", 12.0, PANEL_DIM),
        s(" 8.7 CPU + 4.8 to screen", 12.0, PANEL_MUTED),
    ]));
    let gw = col_l - 14.0 - 14.0;
    el.push(abs_box(10.0, 151.0, gw + 8.0, 34.0, 5.0, rgb(PANEL_SECTION).opacity(0.7)).into_any_element());
    let mut frames = wave(150, 7.05, 0.12, 0.7);
    frames[40] = 10.9;
    frames[112] = 9.2;
    el.push(lines_canvas(14.0, 154.0, gw, 28.0, vec![(frames, PANEL_OK, 1.0)], 14.1, false));
    el.push(text_run(14.0, 198.0, 6.0, vec![
        s("variation", 12.0, PANEL_DIM),
        s("±0.214", 12.0, PANEL_OK),
        s("ms", 12.0, PANEL_DIM),
        s(" 3.0% of a frame", 12.0, PANEL_MUTED),
    ]));
    for (i, (label, value, frac, color, bound)) in
        [("GPU", "41.1", 0.411, PANEL_TEAL, false), ("CPU", "93.4", 0.934, PANEL_ORANGE, true)].into_iter().enumerate()
    {
        let cx = col_l + 22.0 + i as f32 * 42.0;
        el.push(abs_box(cx - 10.0, 128.0, 20.0, 56.0, 4.0, rgb(PANEL_BORDER).opacity(0.8)).into_any_element());
        el.push(abs_box(cx - 10.0, 184.0 - 56.0 * frac, 20.0, 56.0 * frac, 4.0, rgb(color).opacity(if bound { 1.0 } else { 0.6 })).into_any_element());
        for (text, cy, c) in [(value, 116.0, PANEL_TEXT), (label, 198.0, if bound { color } else { PANEL_DIM })] {
            el.push(
                div()
                    .absolute()
                    .left(sp(cx - 20.0))
                    .top(sp(cy - 10.0))
                    .w(sp(40.0))
                    .h(sp(20.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(sp(12.0))
                    .font_weight(medium)
                    .text_color(rgb(c))
                    .child(text)
                    .into_any_element(),
            );
        }
    }
    widget_shell(cfg, (w, h), "Frame pacing", Some(("Direct3D 12 · Independent flip", PANEL_DIM)), el)
}

/// A name and a value in a coloured chip, as in the latency widget's header.
fn preview_chip(name: &'static str, value: &'static str, color: u32) -> Div {
    h_flex()
        .h(sp(20.0))
        .rounded(sp(5.0))
        .bg(rgb(color).opacity(0.22))
        .text_size(sp(12.0))
        .font_weight(FontWeight::MEDIUM)
        .child(div().px(sp(7.0)).text_color(rgb(color)).child(name))
        .child(div().h_full().flex().items_center().px(sp(7.0)).rounded(sp(5.0)).bg(rgb(color).opacity(0.55)).child(value))
}

/// The latency widget as drawn in game (see `draw_latency` in src/main.rs), with sample data.
fn preview_latency(cfg: &Config) -> Div {
    let (w, h) = LATENCY_SIZE;
    let medium = FontWeight::MEDIUM;
    let mut el: Vec<gpui::AnyElement> = Vec::new();
    el.push(
        h_flex()
            .absolute()
            .left(sp(14.0))
            .top(sp(12.0))
            .gap(sp(10.0))
            .child(preview_chip("RTX 4070 SUPER", "322.6", PANEL_TEAL))
            .child(preview_chip("AMD Ryzen 7 3700X", "151.5", PANEL_ORANGE))
            .into_any_element(),
    );
    let plot = (72.0, 56.0, w - 72.0, 204.0); // left, top, right, bottom
    let top = 8.0;
    el.push(abs_box(plot.0, plot.1, plot.2 - plot.0, plot.3 - plot.1, 4.0, rgb(PANEL_ORANGE).opacity(0.12)).into_any_element());
    let y = |v: f32| plot.3 - v / top * (plot.3 - plot.1);
    for frac in [0.25f32, 0.5, 0.75, 1.0] {
        let v = top * frac;
        el.push(abs_box(plot.0, y(v), plot.2 - plot.0, 1.0, 0.0, rgb(PANEL_BORDER).opacity(0.6)).into_any_element());
        if frac != 0.75 {
            el.push(abs_right(w - plot.0 + 8.0, y(v), format!("{v:.1} ms"), 12.0, medium, rgb(PANEL_MUTED), 20.0).into_any_element());
        }
        el.push(abs_text(plot.2 + 8.0, y(v), format!("{:.0} fps", 1000.0 / v), 12.0, medium, rgb(PANEL_MUTED), 20.0).into_any_element());
    }
    // Bold GPU and CPU busy levels, then the parts.
    for (v, color) in [(3.1, PANEL_TEAL), (6.6, PANEL_ORANGE)] {
        el.push(abs_box(plot.0, y(v) - 1.5, plot.2 - plot.0, 3.0, 1.5, rgb(color).opacity(0.85)).into_any_element());
    }
    let series = vec![
        (wave(100, 1.6, 0.15, 1.0), PANEL_ACCENT, 0.9),
        (wave(100, 0.9, 0.1, 2.0), PANEL_YELLOW, 0.9),
        (wave(100, 4.8, 0.2, 5.0), PANEL_OK, 0.9),
        (wave(100, 3.1, 0.35, 4.0), PANEL_TEAL, 0.9),
        (wave(100, 6.6, 0.3, 3.0), PANEL_ORANGE, 0.9),
    ];
    el.push(lines_canvas(plot.0, plot.1, plot.2 - plot.0, plot.3 - plot.1, series, top, false));
    el.push(
        div()
            .absolute()
            .left(sp(10.0))
            .top(sp(y(6.6) - 9.0))
            .h(sp(18.0))
            .px(sp(4.0))
            .flex()
            .items_center()
            .rounded(sp(4.0))
            .bg(rgb(PANEL_ORANGE).opacity(0.85))
            .text_size(sp(12.0))
            .font_weight(medium)
            .text_color(rgb(PANEL_BG))
            .child("CPU bound")
            .into_any_element(),
    );
    let legend = [
        ("Simulation", PANEL_ACCENT),
        ("Render submit", PANEL_YELLOW),
        ("To screen", PANEL_OK),
        ("GPU busy", PANEL_TEAL),
        ("CPU busy", PANEL_ORANGE),
    ];
    el.push(
        h_flex()
            .absolute()
            .left(sp(14.0))
            .top(sp(208.0))
            .h(sp(20.0))
            .items_center()
            .gap(sp(10.0))
            .children(legend.into_iter().map(|(name, color)| {
                h_flex()
                    .items_center()
                    .gap(sp(4.0))
                    .child(div().w(sp(8.0)).h(sp(8.0)).rounded(sp(2.0)).bg(rgb(color)))
                    .child(div().text_size(sp(12.0)).font_weight(medium).text_color(rgb(PANEL_DIM)).child(name))
            }))
            .into_any_element(),
    );
    el.push(abs_box(14.0, 230.0, w - 28.0, 1.0, 0.0, rgb(PANEL_BORDER)).into_any_element());
    let s = |t: &str, c: u32| (t.to_string(), 12.0, c);
    el.push(text_run(14.0, 246.0, 6.0, vec![s("sim to screen", PANEL_DIM), s("13.50", PANEL_TEXT), s("ms", PANEL_DIM)]));
    el.push(
        h_flex()
            .absolute()
            .right(sp(14.0))
            .top(sp(236.0))
            .h(sp(20.0))
            .items_center()
            .gap(sp(6.0))
            .text_size(sp(12.0))
            .font_weight(medium)
            .child(div().text_color(rgb(PANEL_DIM)).child("frame interval"))
            .child(div().child("7.052"))
            .child(div().text_color(rgb(PANEL_DIM)).child("ms"))
            .into_any_element(),
    );
    let parts = [("Sim", PANEL_ACCENT, 1.6), ("Submit", PANEL_YELLOW, 0.9), ("Other CPU", PANEL_MAGENTA, 6.2), ("To screen", PANEL_OK, 4.8)];
    let sum: f32 = parts.iter().map(|p| p.2).sum();
    let bw = w - 28.0;
    let mut bx = 14.0;
    for (_, color, v) in parts {
        el.push(abs_box(bx, 258.0, v / sum * bw, 6.0, 0.0, rgb(color).opacity(0.9)).into_any_element());
        bx += v / sum * bw;
    }
    el.push(
        h_flex()
            .absolute()
            .left(sp(14.0))
            .top(sp(266.0))
            .h(sp(20.0))
            .items_center()
            .gap(sp(14.0))
            .text_size(sp(12.0))
            .font_weight(medium)
            .children(parts.into_iter().map(|(name, color, v)| {
                h_flex().gap(sp(5.0)).child(div().text_color(rgb(color)).child(name)).child(div().child(format!("{v:.2}")))
            }))
            .into_any_element(),
    );
    widget_shell(cfg, (w, h), "", None, el)
}

/// A faint dot grid for the stage background.
fn dot_grid() -> gpui::AnyElement {
    canvas(
        |_, _, _| (),
        |bounds, _, window, _| {
            const STEP: f32 = 22.0;
            let color = rgb(LINE);
            let (ox, oy) = (bounds.origin.x.as_f32(), bounds.origin.y.as_f32());
            let (w, h) = (bounds.size.width.as_f32(), bounds.size.height.as_f32());
            let mut y = STEP / 2.0;
            while y < h {
                let mut x = STEP / 2.0;
                while x < w {
                    let dot = Bounds::new(point(px(ox + x), px(oy + y)), size(px(1.5), px(1.5)));
                    window.paint_quad(gpui::fill(dot, color));
                    x += STEP;
                }
                y += STEP;
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
    .into_any_element()
}

/// One caption button. Windows runs the click itself through the control area.
fn caption_button(id: &'static str, glyph: &'static str, area: WindowControlArea, close: bool) -> impl IntoElement {
    div()
        .id(id)
        .flex_none()
        .w(px(46.0))
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .font_family("Segoe MDL2 Assets")
        .text_size(px(10.0))
        .text_color(rgb(MUTED))
        .window_control_area(area)
        .when(close, |d| d.hover(|s| s.bg(rgb(CLOSE_HOVER)).text_color(rgb(WHITE))))
        .when(!close, |d| d.hover(|s| s.bg(rgb(SURFACE)).text_color(rgb(TEXT))))
        .child(glyph)
}

/// Kasumi's icon (assets/kasumi.png, drawn by assets/make-icon.ps1), loaded once.
fn app_icon() -> std::sync::Arc<gpui::Image> {
    static ICON: std::sync::OnceLock<std::sync::Arc<gpui::Image>> = std::sync::OnceLock::new();
    ICON.get_or_init(|| {
        std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, include_bytes!("../assets/kasumi.png").to_vec()))
    })
    .clone()
}

/// The title bar: the name is the drag area, caption buttons on the right. The drag area never
/// overlaps the buttons, because GPUI uses the first control area hit.
fn title_bar(maximized: bool, extra: impl IntoElement) -> Div {
    h_flex()
        .flex_none()
        .w_full()
        .h(px(TITLEBAR_H))
        .bg(rgb(BG_DEEP))
        .border_b_1()
        .border_color(rgb(LINE_SOFT))
        .child(
            h_flex()
                .id("title-drag")
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .px(px(14.0))
                .items_center()
                .window_control_area(WindowControlArea::Drag)
                .gap(px(8.0))
                .child(gpui::img(app_icon()).flex_none().w(px(16.0)).h(px(16.0)))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(TEXT_2))
                        .child("Kasumi"),
                ),
        )
        .child(extra)
        .child(caption_button("caption-min", "\u{E921}", WindowControlArea::Min, false))
        .child(caption_button(
            "caption-max",
            if maximized { "\u{E923}" } else { "\u{E922}" },
            WindowControlArea::Max,
            false,
        ))
        .child(caption_button("caption-close", "\u{E8BB}", WindowControlArea::Close, true))
}

impl Settings {
    /// The stage: a mock game screen with every shown part at its spot, drawn with sample data. Drag a
    /// part to move it; it snaps to the nearest of the nine spots when dropped.
    fn stage(&mut self, stage_w: f32, stage_h: f32, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let cfg = self.cfg.clone();
        let avail_w = (stage_w - 2.0 * STAGE_MARGIN).max(100.0);
        let avail_h = (stage_h - STAGE_FOOTER_H - 2.0 * STAGE_MARGIN).max(100.0);
        let k = (avail_w / SCREEN.0).min(avail_h / SCREEN.1);
        let (sw, sh) = (SCREEN.0 * k, SCREEN.1 * k);
        // Stage coordinates; the stage starts under the title bar in the window.
        let (sl, st) = ((stage_w - sw) / 2.0, STAGE_MARGIN + (avail_h - sh) / 2.0);
        self.screen = ScreenRect { left: sl, top: TITLEBAR_H + st, k };
        let screen = self.screen;

        // The selected part last, so it is drawn on top.
        let mut order: Vec<Part> = Part::ALL.into_iter().filter(|&p| p != self.selected).collect();
        order.push(self.selected);
        let mut parts: Vec<gpui::AnyElement> = Vec::new();
        for part in order.into_iter().filter(|p| p.shown(&cfg)) {
            let (w, h) = part.size(&cfg);
            let dragged = self.drag.as_ref().filter(|d| d.part == part);
            if let Some(d) = dragged {
                // Where it will land.
                let origin = (d.at.0 - d.grab.0, d.at.1 - d.grab.1);
                let mut landing = cfg.clone();
                part.set_spot(&mut landing, screen.nearest_spot(part, &cfg, origin));
                let (lx, ly) = screen.part_origin(part, &landing);
                parts.push(
                    div()
                        .absolute()
                        .left(px(lx))
                        .top(px(ly - TITLEBAR_H))
                        .w(px(w * k))
                        .h(px(h * k))
                        .rounded(px(PANEL_RADIUS * k))
                        .border_1()
                        .border_color(rgb(ACCENT).opacity(0.7))
                        .bg(rgb(ACCENT).opacity(0.12))
                        .into_any_element(),
                );
            }
            let (ox, oy) = match dragged {
                Some(d) => (d.at.0 - d.grab.0, d.at.1 - d.grab.1),
                None => screen.part_origin(part, &cfg),
            };
            let preview = with_preview_scale(k, || match part {
                Part::Panel => preview_panel(&cfg),
                Part::Pacing => preview_pacing(&cfg),
                Part::Latency => preview_latency(&cfg),
            });
            let selected = self.selected == part;
            parts.push(
                div()
                    .id(("part", part as usize))
                    .absolute()
                    .left(px(ox))
                    .top(px(oy - TITLEBAR_H))
                    .cursor_grab()
                    // Off: everything stays where it would be, faded.
                    .opacity(if cfg.enabled { 1.0 } else { 0.35 })
                    .child(preview)
                    .child(
                        div()
                            .absolute()
                            .left(px(-3.0))
                            .top(px(-3.0))
                            .w(px(w * k + 6.0))
                            .h(px(h * k + 6.0))
                            .rounded(px(PANEL_RADIUS * k + 3.0))
                            .border_2()
                            .border_color(if selected { rgb(ACCENT) } else { rgb(ACCENT).opacity(0.0) }),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this: &mut Settings, ev: &MouseDownEvent, _, cx| {
                            let o = this.screen.part_origin(part, &this.cfg);
                            let at = (ev.position.x.as_f32(), ev.position.y.as_f32());
                            this.selected = part;
                            this.drag = Some(Drag { part, grab: (at.0 - o.0, at.1 - o.1), at });
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .into_any_element(),
            );
        }
        let empty = parts.is_empty();

        div()
            .id("stage")
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .relative()
            .overflow_hidden()
            .bg(rgb(BG))
            .child(dot_grid())
            .child(
                div()
                    .absolute()
                    .left(px(sl))
                    .top(px(st))
                    .w(px(sw))
                    .h(px(sh))
                    .rounded(px(10.0))
                    .bg(rgb(BG_DEEP))
                    .border_1()
                    .border_color(rgb(LINE))
                    .when(empty, |d| {
                        d.flex()
                            .items_center()
                            .justify_center()
                            .text_color(rgb(MUTED))
                            .child("Nothing is shown: switch on a widget on the right")
                    }),
            )
            .children(parts)
            .on_mouse_move(cx.listener(|this: &mut Settings, ev: &MouseMoveEvent, _, cx| {
                if let Some(d) = &mut this.drag {
                    d.at = (ev.position.x.as_f32(), ev.position.y.as_f32());
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this: &mut Settings, _: &MouseUpEvent, _, cx| this.drop_drag(cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this: &mut Settings, _: &MouseUpEvent, _, cx| this.drop_drag(cx)))
            .child(
                h_flex()
                    .absolute()
                    .left(px(16.0))
                    .right(px(16.0))
                    .bottom(px(0.0))
                    .h(px(STAGE_FOOTER_H))
                    .items_center()
                    .gap(px(8.0))
                    .text_size(px(12.0))
                    .text_color(rgb(MUTED))
                    .child("Drag a widget to move it")
                    .child(div().flex_1())
                    .child(
                        div()
                            .px(px(6.0))
                            .py(px(1.0))
                            .rounded(px(4.0))
                            .border_1()
                            .border_color(rgb(LINE))
                            .font_family("Maple Mono NF")
                            .text_size(px(11.0))
                            .text_color(rgb(TEXT_2))
                            .child(if cfg.hotkeys.toggle.is_empty() { "no key".to_string() } else { cfg.hotkeys.toggle.clone() }),
                    )
                    .child("shows or hides the overlay in game"),
            )
    }

    /// Drops the dragged part on the spot nearest to where it was let go.
    fn drop_drag(&mut self, cx: &mut Context<Self>) {
        if let Some(d) = self.drag.take() {
            let origin = (d.at.0 - d.grab.0, d.at.1 - d.grab.1);
            let spot = self.screen.nearest_spot(d.part, &self.cfg, origin);
            if spot != d.part.spot(&self.cfg) {
                d.part.set_spot(&mut self.cfg, spot);
                self.save();
            }
            cx.notify();
        }
    }
}

/// An on/off switch.
fn switch(on: bool) -> Div {
    div()
        .flex_none()
        .w(px(34.0))
        .h(px(18.0))
        .p(px(2.0))
        .rounded(px(9.0))
        .bg(rgb(if on { ACCENT } else { LINE }))
        .flex()
        .when(on, |d| d.justify_end())
        .child(div().w(px(14.0)).h(px(14.0)).rounded(px(7.0)).bg(rgb(if on { BG_DEEP } else { MUTED })))
}

/// A group of settings with a plain heading.
fn group(title: &'static str, content: impl IntoElement) -> Div {
    v_flex()
        .gap(px(8.0))
        .child(
            div()
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(MUTED))
                .child(title),
        )
        .child(content)
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        // The stage shows unless the window is compact; while sliding it keeps its full width and
        // is clipped, so it slides under the settings column instead of shrinking.
        let show_stage = !self.cfg.compact || self.sliding;
        let visible_w = (viewport.width.as_f32() - INSPECTOR_W - 1.0).max(0.0);
        if !self.cfg.compact && !self.sliding {
            self.stage_w = visible_w;
        }
        let stage_h = viewport.height.as_f32() - TITLEBAR_H - 1.0;
        let stage = show_stage.then(|| {
            let stage_w = self.stage_w.max(visible_w);
            div()
                .relative()
                .flex_none()
                .w(px(visible_w))
                .h_full()
                .overflow_hidden()
                .child(self.stage(stage_w, stage_h, cx).absolute().top_0().right_0().w(px(stage_w)))
        });
        let cfg = self.cfg.clone();
        let selected = self.selected;

        // On / off: the same switch as the show/hide hotkey.
        let enabled = cfg.enabled;
        let shown_row = h_flex()
            .id("enabled")
            .flex_none()
            .px(px(16.0))
            .py(px(12.0))
            .gap(px(12.0))
            .items_center()
            .border_b_1()
            .border_color(rgb(LINE_SOFT))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(SURFACE).opacity(0.5)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(0.0))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Show in game"))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(rgb(MUTED))
                            .child(if enabled { "On while a game is in front" } else { "Off: the overlay stays hidden" }),
                    ),
            )
            .child(switch(enabled))
            .on_click(cx.listener(|this: &mut Settings, _: &ClickEvent, _, cx| {
                this.cfg.enabled = !this.cfg.enabled;
                this.save();
                cx.notify();
            }));

        // Presets: ready-made sets of widgets and sections.
        let current = cfg.preset();
        let preset_buttons = h_flex().gap(px(6.0)).children(Preset::ALL.into_iter().enumerate().map(|(i, preset)| {
            let active = current == Some(preset);
            div()
                .id(("preset", i))
                .flex_1()
                .h(px(30.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .cursor_pointer()
                .text_size(px(12.5))
                .when(active, |d| d.bg(rgb(ACCENT)).text_color(rgb(BG_DEEP)).font_weight(FontWeight::SEMIBOLD))
                .when(!active, |d| d.bg(rgb(SURFACE)).text_color(rgb(TEXT_2)).hover(|s| s.bg(rgb(LINE))))
                .child(preset.name())
                .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                    this.cfg.apply_preset(preset);
                    this.save();
                    cx.notify();
                }))
        }));
        let preset_note = match current {
            Some(Preset::Minimal) => "The panel with fps, frame time and lows",
            Some(Preset::Standard) => "The full stats panel",
            Some(Preset::Full) => "The stats panel, frame pacing and latency",
            None => "Your own mix",
        };
        let presets = v_flex()
            .gap(px(8.0))
            .child(preset_buttons)
            .child(div().text_size(px(12.0)).text_color(rgb(MUTED)).child(preset_note));

        // Widgets: what shows in game. Click one to edit it.
        let widget_rows = v_flex().gap(px(2.0)).children(Part::ALL.into_iter().enumerate().map(|(i, part)| {
            let on = part.shown(&cfg);
            let is_selected = selected == part;
            h_flex()
                .id(("part-row", i))
                .px(px(10.0))
                .py(px(8.0))
                .gap(px(10.0))
                .items_center()
                .rounded(px(8.0))
                .cursor_pointer()
                .when(is_selected, |d| d.bg(rgb(SURFACE)))
                .when(!is_selected, |d| d.hover(|s| s.bg(rgb(SURFACE).opacity(0.5))))
                .child(div().w(px(3.0)).h(px(28.0)).rounded(px(2.0)).bg(rgb(if on { part.color() } else { LINE })))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(
                            div()
                                .text_color(rgb(if on { TEXT } else { MUTED }))
                                .when(is_selected, |d| d.font_weight(FontWeight::SEMIBOLD))
                                .child(part.name()),
                        )
                        .child(div().text_size(px(12.0)).text_color(rgb(MUTED)).child(part.about())),
                )
                .child(
                    div()
                        .id(("part-switch", i))
                        .child(switch(on))
                        .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                            part.toggle(&mut this.cfg);
                            this.selected = part;
                            this.save();
                            cx.stop_propagation();
                            cx.notify();
                        })),
                )
                .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                    this.selected = part;
                    cx.notify();
                }))
        }));

        // Look: opacity, shared by every widget.
        let opacity_row = h_flex()
            .h(px(32.0))
            .items_center()
            .gap(px(10.0))
            .child(div().w(px(64.0)).flex_none().text_color(rgb(TEXT_2)).child("Opacity"))
            .child(
                div().flex_1().min_w(px(0.0)).child(
                    Slider::new(&self.opacity).bg(rgb(ACCENT)).text_color(rgb(TEXT)).accessibility_label("Opacity"),
                ),
            )
            .child(
                div()
                    .w(px(38.0))
                    .flex_none()
                    .flex()
                    .justify_end()
                    .font_family("Maple Mono NF")
                    .text_size(px(12.0))
                    .child(format!("{:.0}%", cfg.opacity * 100.0)),
            );

        // The selected widget: its spot (a 3x3 grid of the nine spots), and for the panel its sections.
        let (spot_x, spot_y) = selected.spot(&cfg);
        let mut cells: Vec<gpui::AnyElement> = Vec::with_capacity(9);
        for (i, &(x, y, _)) in POSITIONS.iter().enumerate() {
            let here = (spot_x - x).abs() < 0.01 && (spot_y - y).abs() < 0.01;
            cells.push(
                div()
                    .id(("position", i))
                    .w(px(22.0))
                    .h(px(14.0))
                    .rounded(px(3.0))
                    .cursor_pointer()
                    .bg(rgb(if here { ACCENT } else { LINE }))
                    .when(!here, |d| d.hover(|s| s.bg(rgb(FAINT))))
                    .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                        this.selected.set_spot(&mut this.cfg, (x, y));
                        this.save();
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        let mut cells = cells.into_iter();
        let grid = v_flex()
            .p(px(4.0))
            .gap(px(3.0))
            .rounded(px(7.0))
            .bg(rgb(BG_DEEP))
            .border_1()
            .border_color(rgb(LINE))
            .children((0..3).map(|_| h_flex().gap(px(3.0)).children(cells.by_ref().take(3))));
        let position_row = h_flex()
            .items_center()
            .gap(px(10.0))
            .child(div().w(px(64.0)).flex_none().text_color(rgb(TEXT_2)).child("Spot"))
            .child(grid)
            .child(div().text_size(px(12.0)).text_color(rgb(MUTED)).child(position_name(spot_x, spot_y)));

        let mut selected_content = v_flex().gap(px(12.0)).child(position_row);
        if selected == Part::Panel {
            selected_content = selected_content.child(section_toggles(&cfg, cx));
        }

        let footer = h_flex()
            .flex_none()
            .px(px(16.0))
            .py(px(10.0))
            .gap(px(10.0))
            .items_center()
            .border_t_1()
            .border_color(rgb(LINE_SOFT))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(12.0))
                    .text_color(rgb(DANGER))
                    .children(self.error.clone()),
            )
            .child(
                div()
                    .id("reset")
                    .text_size(px(12.0))
                    .text_color(rgb(MUTED))
                    .cursor_pointer()
                    .hover(|s| s.text_color(rgb(TEXT)))
                    .child("Reset to defaults")
                    .on_click(cx.listener(|this: &mut Settings, _: &ClickEvent, window, cx| this.reset(window, cx))),
            );

        // Hotkeys: click a key, then press the new combination.
        let recording = self.recording;
        let hotkey_rows = v_flex()
            .gap(px(2.0))
            .children(HotkeyAction::ALL.into_iter().enumerate().map(|(i, action)| {
                let key = cfg.hotkeys.get(action).to_string();
                let active = recording == Some(action);
                h_flex()
                    .h(px(30.0))
                    .gap(px(10.0))
                    .items_center()
                    .child(div().flex_1().min_w(px(0.0)).text_color(rgb(TEXT_2)).child(action.name()))
                    .child(
                        div()
                            .id(("hotkey", i))
                            .flex_none()
                            .min_w(px(96.0))
                            .h(px(24.0))
                            .px(px(8.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(5.0))
                            .border_1()
                            .cursor_pointer()
                            .font_family("Maple Mono NF")
                            .text_size(px(11.0))
                            .when(active, |d| d.border_color(rgb(ACCENT)).bg(rgb(ACCENT).opacity(0.15)).text_color(rgb(ACCENT)))
                            .when(!active, |d| {
                                d.border_color(rgb(LINE))
                                    .bg(rgb(BG_DEEP))
                                    .text_color(rgb(if key.is_empty() { FAINT } else { TEXT_2 }))
                                    .hover(|s| s.border_color(rgb(FAINT)))
                            })
                            .child(if active {
                                "Press keys…".to_string()
                            } else if key.is_empty() {
                                "None".to_string()
                            } else {
                                key
                            })
                            .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, window, cx| {
                                this.recording = if this.recording == Some(action) { None } else { Some(action) };
                                window.focus(&this.focus, cx);
                                cx.notify();
                            })),
                    )
            }))
            .child(div().pt(px(4.0)).text_size(px(12.0)).text_color(rgb(MUTED)).child(if recording.is_some() {
                "Esc cancels, Backspace removes the key"
            } else {
                "Click a key to change it"
            }));

        // Slides the preview stage out or back in.
        let compact = cfg.compact;
        let preview_toggle = div()
            .id("preview-toggle")
            .flex_none()
            .w(px(40.0))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .font_family("Segoe MDL2 Assets")
            .text_size(px(12.0))
            .text_color(rgb(MUTED))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(SURFACE)).text_color(rgb(TEXT)))
            // OpenPane / ClosePane
            .child(if compact { "\u{E8A0}" } else { "\u{E89F}" })
            .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, window, cx| {
                this.set_compact(!compact, window, cx);
            }));

        let inspector = v_flex()
            .when(show_stage, |d| d.w(px(INSPECTOR_W)).flex_none().border_l_1().border_color(rgb(LINE_SOFT)))
            .when(!show_stage, |d| d.flex_1().min_w(px(0.0)))
            .h_full()
            .bg(rgb(BG))
            .child(shown_row)
            .child(
                v_flex()
                    .id("inspector")
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .px(px(16.0))
                    .py(px(16.0))
                    .gap(px(20.0))
                    .child(group("Preset", presets))
                    .child(group("Widgets", widget_rows))
                    .child(group("Look", opacity_row))
                    .child(group("Hotkeys", hotkey_rows))
                    .child(group(selected.name(), selected_content)),
            )
            .child(footer);

        v_flex()
            .size_full()
            .bg(rgb(BG_DEEP))
            .text_color(rgb(TEXT))
            .text_size(px(13.0))
            .font_family("Segoe UI")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this: &mut Settings, ev: &KeyDownEvent, _, cx| this.record_key(ev, cx)))
            .child(title_bar(window.is_maximized(), preview_toggle))
            .child(h_flex().flex_1().min_h(px(0.0)).w_full().children(stage).child(inspector))
    }
}

/// The panel's sections, two to a row, each with an eye to show or hide it.
fn section_toggles(cfg: &Config, cx: &mut Context<Settings>) -> Div {
    type Toggle = fn(&mut Config);
    let sections: [(&str, u32, bool, Toggle); 9] = [
        ("Graph", PANEL_ACCENT, cfg.show_graph, |c| c.show_graph = !c.show_graph),
        ("Lows", PANEL_DIM, cfg.show_lows, |c| c.show_lows = !c.show_lows),
        ("Frame gen", PANEL_MAGENTA, cfg.show_framegen, |c| c.show_framegen = !c.show_framegen),
        ("GPU", PANEL_TEAL, cfg.show_gpu, |c| c.show_gpu = !c.show_gpu),
        ("CPU", PANEL_ORANGE, cfg.show_cpu, |c| c.show_cpu = !c.show_cpu),
        ("VRAM", PANEL_ACCENT, cfg.show_vram, |c| c.show_vram = !c.show_vram),
        ("RAM", PANEL_MAGENTA, cfg.show_ram, |c| c.show_ram = !c.show_ram),
        ("Latency", PANEL_MUTED, cfg.show_latency, |c| c.show_latency = !c.show_latency),
        ("Verdict", PANEL_ORANGE, cfg.show_verdict, |c| c.show_verdict = !c.show_verdict),
    ];
    let mut items: Vec<gpui::AnyElement> = Vec::with_capacity(sections.len());
    for (i, (name, hex, on, toggle)) in sections.into_iter().enumerate() {
        items.push(
            h_flex()
                .id(("section", i))
                .flex_1()
                .min_w(px(0.0))
                .h(px(30.0))
                .px(px(8.0))
                .gap(px(8.0))
                .items_center()
                .rounded(px(6.0))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(SURFACE)))
                .child(div().w(px(3.0)).h(px(12.0)).rounded(px(2.0)).bg(rgb(if on { hex } else { LINE })))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(12.5))
                        .text_color(rgb(if on { TEXT_2 } else { FAINT }))
                        .child(name),
                )
                .child(
                    div()
                        .font_family("Segoe MDL2 Assets")
                        .text_size(px(12.0))
                        .text_color(rgb(if on { MUTED } else { FAINT }))
                        // View / Hide
                        .child(if on { "\u{E890}" } else { "\u{ED1A}" }),
                )
                .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                    toggle(&mut this.cfg);
                    this.save();
                    cx.notify();
                }))
                .into_any_element(),
        );
    }
    let mut items = items.into_iter();
    let mut rows: Vec<Div> = Vec::new();
    while let Some(first) = items.next() {
        let second = items.next().unwrap_or_else(|| div().flex_1().into_any_element());
        rows.push(h_flex().gap(px(6.0)).child(first).child(second));
    }
    v_flex()
        .gap(px(2.0))
        .child(div().text_size(px(12.0)).text_color(rgb(MUTED)).mb(px(4.0)).child("Sections"))
        .children(rows)
}

pub fn run() {
    application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(|cx: &mut App| {
            gpui_component::init(cx);
            Theme::change(ThemeMode::Dark, None, cx);
            // Opens compact when it was left compact.
            let width = if Config::load().compact { COMPACT_W } else { WINDOW_SIZE.0 };
            let bounds = Bounds::centered(None, size(px(width), px(WINDOW_SIZE.1)), cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(WINDOW_MIN_SIZE.0), px(WINDOW_MIN_SIZE.1))),
                    // The title stays for the taskbar and Alt+Tab; the bar itself is drawn by title_bar().
                    titlebar: Some(TitlebarOptions {
                        title: Some("Kasumi".into()),
                        appears_transparent: true,
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                |window, cx| {
                    let view = cx.new(Settings::new);
                    cx.new(|cx| Root::new(view, window, cx))
                },
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}
