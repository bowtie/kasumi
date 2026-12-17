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
use crate::config::{
    BAR_HEIGHT, BAR_PAD, BAR_SEP, BAR_TRACE_W, BarGroup, Config, HotkeyAction, LATENCY_SIZE, PACING_SIZE, PANEL_RADIUS,
    PANEL_WIDTH, PanelStyle,
};

/// The colours of the current theme (see `kasumi::theme`).
fn th() -> &'static crate::theme::Colors {
    crate::theme::colors()
}

const CLOSE_HOVER: u32 = 0xe81123;
const WHITE: u32 = 0xffffff;


const OPACITY_RANGE: (f32, f32) = (0.3, 1.0);
const PREVIEW_W: f32 = PANEL_WIDTH;
const TITLEBAR_H: f32 = 38.0;
/// Width of the settings column (tabs on top, the open page below).
const INSPECTOR_W: f32 = 340.0;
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
const COMPACT_W: f32 = INSPECTOR_W + 1.0;

/// The settings column's pages, picked with the tabs on top.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    /// Show in game and the widgets, the selected one opened up with its options.
    Widgets,
    /// Opacity, hotkeys and app behaviour.
    General,
}

impl Page {
    const ALL: [Page; 2] = [Page::Widgets, Page::General];

    fn tab(self) -> &'static str {
        match self {
            Page::Widgets => "Widgets",
            Page::General => "General",
        }
    }
}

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
            Part::Panel => "fps, lows, GPU, CPU, memory",
            Part::Pacing => "session average, lows, variation",
            Part::Latency => "CPU and GPU time per frame",
        }
    }

    fn color(self) -> u32 {
        match self {
            Part::Panel => th().green,
            Part::Pacing => th().blue,
            Part::Latency => th().teal,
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
            Part::Panel => cfg.panel_size(),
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

/// The nine spots, in reading order: (pos_x, pos_y).
const POSITIONS: [(f32, f32); 9] = [(0.0, 0.0), (0.5, 0.0), (1.0, 0.0), (0.0, 0.5), (0.5, 0.5), (1.0, 0.5), (0.0, 1.0), (0.5, 1.0), (1.0, 1.0)];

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
    /// The settings page shown beside the sidebar.
    page: Page,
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
        crate::theme::set(&cfg.theme);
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
            page: Page::Widgets,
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
        self.error = self.cfg.save_to(&self.path).err().map(|e| format!("Couldn't save settings: {e}"));
    }

    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let compact = self.cfg.compact;
        self.cfg = Config::default();
        self.cfg.compact = compact;
        crate::theme::set("");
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
        th().red
    } else if pct >= 80.0 {
        th().yellow
    } else {
        th().green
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
                .text_color(rgb(th().dim))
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
        abs_text(14.0, 24.0, "Direct3D 12", 17.0, semibold, rgb(th().blue), 24.0).into_any_element(),
    );
    el.push(
        abs_right_text(PREVIEW_W - 14.0, 24.0, "Borderless", 17.0, semibold, rgb(th().green), 24.0)
            .into_any_element(),
    );
    el.push(
        div()
            .absolute()
            .left(sp(14.0))
            .right(sp(14.0))
            .top(sp(44.0))
            .h(sp(1.0))
            .bg(rgb(th().divider))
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
            .bg(rgb(th().section).opacity(0.9))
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
                    .text_color(rgb(th().green))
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
                            .text_color(rgb(th().fg))
                            .child("7.0"),
                    )
                    .child(
                        div()
                            .text_size(sp(12.0))
                            .font_weight(medium)
                            .text_color(rgb(th().dim))
                            .mt(sp(2.0))
                            .child("ms"),
                    ),
            )
            .into_any_element(),
    );
    if cfg.show_framegen {
        el.push(
            abs_text(126.0, sec_top + 54.0, "real 71 · FG 2.0×", 12.0, medium, rgb(th().magenta), 20.0)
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
                            .text_color(rgb(th().dim))
                            .mt(sp(2.0))
                            .child(label),
                    )
                    .child(
                        div()
                            .text_size(sp(17.0))
                            .font_weight(semibold)
                            .text_color(rgb(th().fg))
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
            th().blue,
        ));
    }

    if row_count > 0 || footer_shown {
        el.push(
            div()
                .absolute()
                .left(sp(14.0))
                .right(sp(14.0))
                .top(sp(divider_y))
                .h(sp(1.0))
                .bg(rgb(th().divider))
                .into_any_element(),
        );
    }

    // Hardware rows.
    let verdict = "CPU bound";
    let mut cy = first_cy;
    if cfg.show_gpu {
        el.push(row_label("GPU", th().teal, cy, false).into_any_element());
        el.push(value_unit(146.0, cy, "87", "%", rgb(load_color(87.0))).into_any_element());
        el.push(value_unit(214.0, cy, "5.8", "ms", rgb(th().fg)).into_any_element());
        el.push(value_unit(274.0, cy, "67", "°C", rgb(th().fg)).into_any_element());
        el.push(value_unit(330.0, cy, "248", "W", rgb(th().fg)).into_any_element());
        el.push(area_canvas(
            342.0,
            cy - 11.0,
            64.0,
            22.0,
            fake_usage(87.0, 5.0, 0.3),
            100.0,
            th().teal,
        ));
        cy += 32.0;
    }
    if cfg.show_cpu {
        el.push(row_label("CPU", th().orange, cy, verdict == "CPU bound").into_any_element());
        el.push(value_unit(146.0, cy, "64", "%", rgb(load_color(64.0))).into_any_element());
        el.push(value_unit(214.0, cy, "6.1", "ms", rgb(th().fg)).into_any_element());
        el.push(value_unit(330.0, cy, "31", "% game", rgb(th().dim)).into_any_element());
        el.push(area_canvas(
            342.0,
            cy - 11.0,
            64.0,
            22.0,
            fake_usage(64.0, 8.0, 1.7),
            100.0,
            th().orange,
        ));
        cy += 32.0;
    }
    for (show, label, hex, value, game, frac) in [
        (cfg.show_vram, "VRAM", th().blue, "8.6 / 12.0", "5.1", 8.6 / 12.0f32),
        (cfg.show_ram, "RAM", th().magenta, "14.2 / 32.0", "8.4", 14.2 / 32.0f32),
    ] {
        if !show {
            continue;
        }
        el.push(row_label(label, hex, cy, false).into_any_element());
        el.push(value_unit(234.0, cy, value, "GB", rgb(th().fg)).into_any_element());
        el.push(value_unit(330.0, cy, game, "GB game", rgb(th().dim)).into_any_element());
        el.push(
            div()
                .absolute()
                .left(sp(342.0))
                .top(sp(cy - 3.0))
                .w(sp(64.0))
                .h(sp(6.0))
                .rounded(sp(2.0))
                .bg(rgb(th().divider))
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
                abs_text(14.0, footer_cy, "latency 12.3 ms", 12.0, medium, rgb(th().comment), 20.0)
                    .into_any_element(),
            );
        }
        if cfg.show_verdict {
            el.push(
                abs_right_text(PREVIEW_W - 14.0, footer_cy, verdict, 12.0, medium, rgb(th().orange), 20.0)
                    .into_any_element(),
            );
        }
    }


    div()
        .relative()
        .w(sp(PREVIEW_W))
        .h(sp(panel_h))
        .rounded(sp(PANEL_RADIUS))
        .bg(rgb(th().panel).opacity(opacity))
        .shadow_lg()
        .text_color(rgb(th().fg))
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
        .bg(rgb(th().panel).opacity(opacity))
        .shadow_lg()
        .text_color(rgb(th().fg))
        .font_family("Maple Mono NF")
        .when(!title.is_empty(), |d| d.child(abs_text(14.0, 22.0, title, 17.0, FontWeight::SEMIBOLD, rgb(th().blue), 24.0)))
        .when_some(right, |d, (s, c)| d.child(abs_right(14.0, 22.0, s, 12.0, medium, rgb(c), 20.0)))
        .child(abs_box(14.0, 40.0, w - 28.0, 1.0, 0.0, rgb(th().divider)))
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
    el.push(text_run(14.0, 62.0, 6.0, vec![s("47.3", 17.0, th().fg), s("seconds", 12.0, th().dim)]));
    el.push(text_run(14.0, 90.0, 6.0, vec![s("141.8", 17.0, th().green), s("avg fps", 12.0, th().dim)]));
    for (label, value, frac, color, cy) in [("1% low", "128.40", 0.905, th().green, 62.0), ("0.1% low", "97.12", 0.685, th().red, 90.0)] {
        let bw = w - 14.0 - bar_l;
        el.push(abs_box(bar_l, cy - 11.0, bw, 22.0, 5.0, rgb(th().divider).opacity(0.8)).into_any_element());
        el.push(abs_box(bar_l, cy - 11.0, bw * frac, 22.0, 5.0, rgb(color).opacity(0.55)).into_any_element());
        el.push(abs_text(bar_l + 8.0, cy, label, 12.0, medium, rgb(th().fg), 20.0).into_any_element());
        el.push(
            h_flex()
                .absolute()
                .right(sp(22.0))
                .top(sp(cy - 10.0))
                .h(sp(20.0))
                .items_center()
                .gap(sp(5.0))
                .child(div().text_size(sp(12.0)).font_weight(medium).child(value))
                .child(div().text_size(sp(12.0)).font_weight(medium).text_color(rgb(th().dim)).child("fps"))
                .into_any_element(),
        );
    }
    el.push(text_run(14.0, 120.0, 6.0, vec![
        s("avg frame", 12.0, th().dim),
        s("7.052", 12.0, th().fg),
        s("ms", 12.0, th().dim),
        s(" target 6.944 · cap 144", 12.0, th().comment),
    ]));
    el.push(text_run(14.0, 140.0, 6.0, vec![
        s("render latency", 12.0, th().dim),
        s("13.5", 12.0, th().fg),
        s("ms", 12.0, th().dim),
        s(" 8.7 CPU + 4.8 to screen", 12.0, th().comment),
    ]));
    let gw = col_l - 14.0 - 14.0;
    el.push(abs_box(10.0, 151.0, gw + 8.0, 34.0, 5.0, rgb(th().section).opacity(0.7)).into_any_element());
    let mut frames = wave(150, 7.05, 0.12, 0.7);
    frames[40] = 10.9;
    frames[112] = 9.2;
    el.push(lines_canvas(14.0, 154.0, gw, 28.0, vec![(frames, th().green, 1.0)], 14.1, false));
    el.push(text_run(14.0, 198.0, 6.0, vec![
        s("variation", 12.0, th().dim),
        s("±0.214", 12.0, th().green),
        s("ms", 12.0, th().dim),
        s(" 3.0% of a frame", 12.0, th().comment),
    ]));
    for (i, (label, value, frac, color, bound)) in
        [("GPU", "41.1", 0.411, th().teal, false), ("CPU", "93.4", 0.934, th().orange, true)].into_iter().enumerate()
    {
        let cx = col_l + 22.0 + i as f32 * 42.0;
        el.push(abs_box(cx - 10.0, 128.0, 20.0, 56.0, 4.0, rgb(th().divider).opacity(0.8)).into_any_element());
        el.push(abs_box(cx - 10.0, 184.0 - 56.0 * frac, 20.0, 56.0 * frac, 4.0, rgb(color).opacity(if bound { 1.0 } else { 0.6 })).into_any_element());
        for (text, cy, c) in [(value, 116.0, th().fg), (label, 198.0, if bound { color } else { th().dim })] {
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
    widget_shell(cfg, (w, h), "Frame pacing", Some(("Direct3D 12 · Independent flip", th().dim)), el)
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
            .child(preview_chip("RTX 4070 SUPER", "322.6", th().teal))
            .child(preview_chip("AMD Ryzen 7 3700X", "151.5", th().orange))
            .into_any_element(),
    );
    let plot = (72.0, 56.0, w - 72.0, 204.0); // left, top, right, bottom
    let top = 8.0;
    el.push(abs_box(plot.0, plot.1, plot.2 - plot.0, plot.3 - plot.1, 4.0, rgb(th().orange).opacity(0.12)).into_any_element());
    let y = |v: f32| plot.3 - v / top * (plot.3 - plot.1);
    for frac in [0.25f32, 0.5, 0.75, 1.0] {
        let v = top * frac;
        el.push(abs_box(plot.0, y(v), plot.2 - plot.0, 1.0, 0.0, rgb(th().divider).opacity(0.6)).into_any_element());
        if frac != 0.75 {
            el.push(abs_right(w - plot.0 + 8.0, y(v), format!("{v:.1} ms"), 12.0, medium, rgb(th().comment), 20.0).into_any_element());
        }
        el.push(abs_text(plot.2 + 8.0, y(v), format!("{:.0} fps", 1000.0 / v), 12.0, medium, rgb(th().comment), 20.0).into_any_element());
    }
    // Bold GPU and CPU busy levels, then the parts.
    for (v, color) in [(3.1, th().teal), (6.6, th().orange)] {
        el.push(abs_box(plot.0, y(v) - 1.5, plot.2 - plot.0, 3.0, 1.5, rgb(color).opacity(0.85)).into_any_element());
    }
    let series = vec![
        (wave(100, 1.6, 0.15, 1.0), th().blue, 0.9),
        (wave(100, 0.9, 0.1, 2.0), th().yellow, 0.9),
        (wave(100, 4.8, 0.2, 5.0), th().green, 0.9),
        (wave(100, 3.1, 0.35, 4.0), th().teal, 0.9),
        (wave(100, 6.6, 0.3, 3.0), th().orange, 0.9),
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
            .bg(rgb(th().panel))
            .child(div().absolute().inset_0().rounded(sp(4.0)).bg(rgb(th().orange).opacity(0.3)))
            .text_size(sp(12.0))
            .font_weight(medium)
            .text_color(rgb(th().orange))
            .child("CPU bound")
            .into_any_element(),
    );
    let legend = [
        ("Simulation", th().blue),
        ("Render submit", th().yellow),
        ("To screen", th().green),
        ("GPU busy", th().teal),
        ("CPU busy", th().orange),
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
                    .child(div().text_size(sp(12.0)).font_weight(medium).text_color(rgb(th().dim)).child(name))
            }))
            .into_any_element(),
    );
    el.push(abs_box(14.0, 230.0, w - 28.0, 1.0, 0.0, rgb(th().divider)).into_any_element());
    let s = |t: &str, c: u32| (t.to_string(), 12.0, c);
    el.push(text_run(14.0, 246.0, 6.0, vec![s("sim to screen", th().dim), s("13.50", th().fg), s("ms", th().dim)]));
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
            .child(div().text_color(rgb(th().dim)).child("frame interval"))
            .child(div().child("7.052"))
            .child(div().text_color(rgb(th().dim)).child("ms"))
            .into_any_element(),
    );
    let parts = [("Sim", th().blue, 1.6), ("Submit", th().yellow, 0.9), ("Other CPU", th().magenta, 6.2), ("To screen", th().green, 4.8)];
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

/// The Bar style as drawn in game (see `draw_bar` in src/main.rs), with sample data.
fn preview_bar(cfg: &Config) -> Div {
    let opacity = cfg.opacity.clamp(OPACITY_RANGE.0, OPACITY_RANGE.1);
    // (text, colour, big, space before, tinted); an empty text is the frame-time trace.
    type P = (&'static str, u32, bool, f32, bool);
    let piece = |t: &'static str, c: u32, gap: f32| -> P { (t, c, false, gap, false) };
    let mut row = h_flex().h(sp(BAR_HEIGHT)).px(sp(BAR_PAD)).gap(sp(BAR_SEP)).items_center();
    for group in cfg.bar_groups() {
        let mut pieces: Vec<P> = match group {
            BarGroup::FrameGen => vec![("DLSS FG", th().green, false, 0.0, true)],
            BarGroup::Fps => vec![("142", th().green, true, 0.0, false), piece("fps", th().comment, 3.0)],
            BarGroup::Frame => vec![piece("7.0", th().fg, 0.0), piece("ms", th().comment, 2.0)],
            BarGroup::Lows => vec![piece("low", th().comment, 0.0), piece("98", th().fg, 5.0), piece("/", th().comment, 2.0), piece("61", th().yellow, 2.0)],
            BarGroup::Gpu => vec![piece("GPU", th().teal, 0.0), piece("87", th().dim, 6.0), piece("%", th().comment, 1.0), piece("67", th().dim, 6.0), piece("°", th().comment, 1.0)],
            BarGroup::Cpu => vec![("CPU", th().orange, false, 0.0, cfg.show_verdict), piece("64", th().dim, 6.0), piece("%", th().comment, 1.0)],
            BarGroup::Vram => vec![piece("VRAM", th().blue, 0.0), piece("8.6", th().dim, 5.0), piece("G", th().comment, 1.0)],
            BarGroup::Ram => vec![piece("RAM", th().magenta, 0.0), piece("14.2", th().dim, 5.0), piece("G", th().comment, 1.0)],
            BarGroup::Latency => vec![piece("LAT", th().comment, 0.0), piece("12", th().dim, 5.0), piece("ms", th().comment, 2.0)],
        };
        if group == BarGroup::Frame && cfg.show_graph {
            pieces.push(("", th().blue, false, 8.0, false));
        }
        let mut g = h_flex().w(sp(group.estimate(cfg))).flex_none().whitespace_nowrap().items_center();
        for (t, c, big, gap, tint) in pieces {
            if t.is_empty() {
                g = g.child(preview_trace().ml(sp(gap)));
                continue;
            }
            let text = div()
                .ml(sp(gap))
                .text_size(sp(if big { 17.0 } else { 12.0 }))
                .font_weight(if big { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                .text_color(rgb(c))
                .child(t);
            g = g.child(if tint { text.px(sp(3.0)).rounded(sp(4.0)).bg(rgb(c).opacity(0.22)) } else { text });
        }
        row = row.child(g);
    }
    row.rounded(sp(8.0)).bg(rgb(th().panel).opacity(opacity)).shadow_lg().font_family("Maple Mono NF")
}

/// A still stand-in for the Bar's frame-time trace: thin columns of a fixed wiggle with one hitch.
fn preview_trace() -> Div {
    let mut d = h_flex().w(sp(BAR_TRACE_W)).h(sp(14.0)).items_end();
    for i in 0..BAR_TRACE_W as usize {
        let hitch = i == 38;
        let h = if hitch { 13.0 } else { 5.0 + 1.5 * ((i as f32) * 0.9).sin() + ((i as f32) * 2.3).sin() };
        d = d.child(div().w(sp(1.0)).h(sp(h)).border_t(sp(1.5)).border_color(rgb(if hitch { th().red } else { th().blue })));
    }
    d
}

/// A faint dot grid for the stage background.
fn dot_grid() -> gpui::AnyElement {
    canvas(
        |_, _, _| (),
        |bounds, _, window, _| {
            const STEP: f32 = 22.0;
            let color = rgb(th().line);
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
        .text_color(rgb(th().muted))
        .window_control_area(area)
        .when(close, |d| d.hover(|s| s.bg(rgb(CLOSE_HOVER)).text_color(rgb(WHITE))))
        .when(!close, |d| d.hover(|s| s.bg(rgb(th().surface)).text_color(rgb(th().text))))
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
        .bg(rgb(th().bg_deep))
        .border_b_1()
        .border_color(rgb(th().line_soft))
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
                        .text_color(rgb(th().text_2))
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
        // Switched-off widgets stay on the stage, faded, so they can still be clicked and placed.
        for part in order {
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
                        .border_color(rgb(th().accent).opacity(0.7))
                        .bg(rgb(th().accent).opacity(0.12))
                        .into_any_element(),
                );
            }
            let (ox, oy) = match dragged {
                Some(d) => (d.at.0 - d.grab.0, d.at.1 - d.grab.1),
                None => screen.part_origin(part, &cfg),
            };
            let preview = with_preview_scale(k, || match part {
                Part::Panel => match cfg.style {
                    PanelStyle::Card => preview_panel(&cfg),
                    PanelStyle::Bar => preview_bar(&cfg),
                },
                Part::Pacing => preview_pacing(&cfg),
                Part::Latency => preview_latency(&cfg),
            });
            let selected = self.page == Page::Widgets && self.selected == part;
            parts.push(
                div()
                    .id(("part", part as usize))
                    .absolute()
                    .left(px(ox))
                    .top(px(oy - TITLEBAR_H))
                    .cursor_grab()
                    // Off (the overlay or this widget): it stays where it would be, faded.
                    .opacity(if cfg.enabled && part.shown(&cfg) { 1.0 } else { 0.3 })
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
                            .border_color(if selected { rgb(th().accent) } else { rgb(th().accent).opacity(0.0) }),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this: &mut Settings, ev: &MouseDownEvent, _, cx| {
                            let o = this.screen.part_origin(part, &this.cfg);
                            let at = (ev.position.x.as_f32(), ev.position.y.as_f32());
                            this.selected = part;
                            this.page = Page::Widgets;
                            this.drag = Some(Drag { part, grab: (at.0 - o.0, at.1 - o.1), at });
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .into_any_element(),
            );
        }

        div()
            .id("stage")
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .relative()
            .overflow_hidden()
            .bg(rgb(th().bg))
            .child(dot_grid())
            .child(
                div()
                    .absolute()
                    .left(px(sl))
                    .top(px(st))
                    .w(px(sw))
                    .h(px(sh))
                    .rounded(px(10.0))
                    .bg(rgb(th().bg_deep))
                    .border_1()
                    .border_color(rgb(th().line)),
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
                    .text_color(rgb(th().muted))
                    .child("Click a widget to edit it, drag to move it")
                    .child(div().flex_1())
                    .child(
                        div()
                            .px(px(6.0))
                            .py(px(1.0))
                            .rounded(px(4.0))
                            .border_1()
                            .border_color(rgb(th().line))
                            .font_family("Maple Mono NF")
                            .text_size(px(11.0))
                            .text_color(rgb(th().text_2))
                            .child(if cfg.hotkeys.toggle.is_empty() { "no key".to_string() } else { cfg.hotkeys.toggle.clone() }),
                    )
                    .child("shows or hides the overlay"),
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
        .bg(rgb(if on { th().accent } else { th().line }))
        .flex()
        .when(on, |d| d.justify_end())
        .child(div().w(px(14.0)).h(px(14.0)).rounded(px(7.0)).bg(rgb(if on { th().bg_deep } else { th().muted })))
}

/// A group of settings with a plain heading.
fn group(title: &'static str, content: impl IntoElement) -> Div {
    v_flex()
        .gap(px(8.0))
        .child(
            div()
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(th().muted))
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
        let shown_row = card_row(
            "enabled",
            "Show in game",
            if enabled { "Shows while a game is on screen" } else { "The overlay stays hidden" },
            switch(enabled),
        )
            .on_click(cx.listener(|this: &mut Settings, _: &ClickEvent, _, cx| {
                this.cfg.enabled = !this.cfg.enabled;
                this.save();
                cx.notify();
            }));

        // What the close button does: quit Kasumi, or leave the overlay running in the tray.
        let quits = cfg.quits_on_close();
        let forced = cfg!(debug_assertions);
        let close_row = card_row(
            "close-quits",
            "Quit on close",
            if forced {
                "Closing this window also quits the overlay. Always on in debug builds."
            } else if quits {
                "Closing this window also quits the overlay"
            } else {
                "The overlay keeps running in the tray"
            },
            switch(quits).when(forced, |d| d.opacity(0.5)),
        )
        .when(forced, |d| d.cursor_default())
            .when(!forced, |d| {
                d.on_click(cx.listener(|this: &mut Settings, _: &ClickEvent, _, cx| {
                    this.cfg.close_quits = !this.cfg.close_quits;
                    this.save();
                    cx.notify();
                }))
            });

        // Presets: how the stats panel looks. The widgets and the section switches stay as they are.
        let current = cfg.style;
        let preset_buttons = h_flex().gap(px(6.0)).children(PanelStyle::ALL.into_iter().enumerate().map(|(i, style)| {
            let active = current == style;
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
                .when(active, |d| d.bg(rgb(th().accent)).text_color(rgb(th().bg_deep)).font_weight(FontWeight::SEMIBOLD))
                .when(!active, |d| d.bg(rgb(th().surface)).text_color(rgb(th().text_2)).hover(|s| s.bg(rgb(th().line))))
                .child(style.name())
                .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                    this.cfg.style = style;
                    this.selected = Part::Panel;
                    this.save();
                    cx.notify();
                }))
        }));
        let preset_note = match current {
            PanelStyle::Bar => "One line with fps and your chosen sections",
            PanelStyle::Card => "The full panel with the frame graph",
        };
        let presets = v_flex()
            .gap(px(6.0))
            .child(preset_buttons)
            .child(div().text_size(px(12.0)).text_color(rgb(th().muted)).child(preset_note));

        // Look: opacity, shared by every widget.
        let opacity_row = h_flex()
            .h(px(32.0))
            .items_center()
            .gap(px(10.0))
            .child(div().w(px(64.0)).flex_none().text_color(rgb(th().text_2)).child("Opacity"))
            .child(
                div().flex_1().min_w(px(0.0)).child(
                    Slider::new(&self.opacity).bg(rgb(th().accent)).text_color(rgb(th().text)).accessibility_label("Opacity"),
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
        for (i, &(x, y)) in POSITIONS.iter().enumerate() {
            let here = (spot_x - x).abs() < 0.01 && (spot_y - y).abs() < 0.01;
            cells.push(
                div()
                    .id(("position", i))
                    .w(px(14.0))
                    .h(px(14.0))
                    .rounded(px(3.0))
                    .cursor_pointer()
                    .bg(rgb(if here { th().accent } else { th().line }))
                    .when(!here, |d| d.hover(|s| s.bg(rgb(th().faint))))
                    .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                        this.selected.set_spot(&mut this.cfg, (x, y));
                        this.save();
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        let mut cells = cells.into_iter();
        // The nine spots as small squares on a screen outline the width of the card: in its corners,
        // along its edges and in the middle, where the widget would sit.
        let position_row = v_flex()
            .w_full()
            .h(px(84.0))
            .p(px(5.0))
            .justify_between()
            .rounded(px(6.0))
            .bg(rgb(th().bg_deep))
            .border_1()
            .border_color(rgb(th().line))
            .children((0..3).map(|_| h_flex().w_full().justify_between().children(cells.by_ref().take(3))));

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
                    .child(div().flex_1().min_w(px(0.0)).text_color(rgb(th().text_2)).child(action.name()))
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
                            .when(active, |d| d.border_color(rgb(th().accent)).bg(rgb(th().accent).opacity(0.15)).text_color(rgb(th().accent)))
                            .when(!active, |d| {
                                d.border_color(rgb(th().line))
                                    .bg(rgb(th().bg_deep))
                                    .text_color(rgb(if key.is_empty() { th().faint } else { th().text_2 }))
                                    .hover(|s| s.border_color(rgb(th().faint)))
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
            .child(div().pt(px(4.0)).text_size(px(12.0)).text_color(rgb(th().muted)).child(if recording.is_some() {
                "Esc cancels, Backspace clears the key"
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
            .text_color(rgb(th().muted))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(th().surface)).text_color(rgb(th().text)))
            // OpenPane / ClosePane
            .child(if compact { "\u{E8A0}" } else { "\u{E89F}" })
            .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, window, cx| {
                this.set_compact(!compact, window, cx);
            }));

        // Tabs across the top, underlined when open.
        let page = self.page;
        let nav = h_flex()
            .flex_none()
            .h(px(40.0))
            .px(px(12.0))
            .gap(px(18.0))
            .border_b_1()
            .border_color(rgb(th().line_soft))
            .children(Page::ALL.into_iter().enumerate().map(|(i, p)| {
                let active = p == page;
                div()
                    .id(("tab", i))
                    .h_full()
                    .px(px(4.0))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .border_b_2()
                    .border_color(if active { rgb(th().accent) } else { rgb(th().accent).opacity(0.0) })
                    .text_size(px(13.0))
                    .when(active, |d| d.text_color(rgb(th().text)).font_weight(FontWeight::SEMIBOLD))
                    .when(!active, |d| d.text_color(rgb(th().muted)).hover(|s| s.text_color(rgb(th().text_2))))
                    .child(p.tab())
                    .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                        this.page = p;
                        this.recording = None;
                        cx.notify();
                    }))
            }));

        // The widgets as cards: a header with the switch, and the selected one opened up with its
        // options (style, spot, sections). Click a header, or the widget on the stage, to open it.
        let mut options = Some((presets, position_row));
        let mut cards: Vec<gpui::AnyElement> = Vec::new();
        for (i, part) in Part::ALL.into_iter().enumerate() {
            let on = part.shown(&cfg);
            // With the preview showing, widgets are placed by dragging them on the stage, so only the
            // stats panel has options to open; without it the spot picker is there too.
            let open = selected == part && (part == Part::Panel || !show_stage);
            let header = h_flex()
                .id(("part-row", i))
                .px(px(12.0))
                .py(px(10.0))
                .gap(px(12.0))
                .items_center()
                .cursor_pointer()
                .child(div().w(px(3.0)).h(px(28.0)).rounded(px(2.0)).bg(rgb(if on { part.color() } else { th().line })))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(div().font_weight(FontWeight::MEDIUM).text_color(rgb(if on { th().text } else { th().muted })).child(part.name()))
                        .child(div().text_size(px(12.0)).text_color(rgb(th().muted)).child(part.about())),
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
                }));
            let mut card = v_flex()
                .rounded(px(8.0))
                .bg(rgb(th().surface).opacity(if open { 0.9 } else { 0.5 }))
                .when(open, |d| d.border_1().border_color(rgb(th().line)))
                .child(header);
            if open {
                let (presets, position_row) = options.take().expect("one card is open");
                let mut body = v_flex().px(px(12.0)).pt(px(4.0)).pb(px(12.0)).gap(px(14.0)).border_t_1().border_color(rgb(th().line_soft));
                if part == Part::Panel {
                    body = body.child(group("Style", presets));
                }
                if !show_stage {
                    body = body.child(group("Spot", position_row));
                }
                if part == Part::Panel {
                    body = body.child(group("Sections", section_toggles(&cfg, cx)));
                }
                card = card.child(body.mt(px(4.0)).pt(px(12.0)));
            }
            cards.push(card.into_any_element());
        }

        let reset_row = h_flex()
            .gap(px(12.0))
            .items_center()
            .child(div().flex_1().min_w(px(0.0)).text_size(px(12.0)).text_color(rgb(th().muted)).child("Restore every setting and hotkey to its default"))
            .child(
                div()
                    .id("reset")
                    .flex_none()
                    .px(px(12.0))
                    .h(px(28.0))
                    .flex()
                    .items_center()
                    .rounded(px(6.0))
                    .bg(rgb(th().surface))
                    .text_size(px(12.5))
                    .text_color(rgb(th().text_2))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(th().line)).text_color(rgb(th().text)))
                    .child("Reset")
                    .on_click(cx.listener(|this: &mut Settings, _: &ClickEvent, window, cx| this.reset(window, cx))),
            );
        // Theme: Kasumi's own colours, then the opencode themes. Each row shows the theme's panel
        // colours as a swatch; click to switch (the overlay picks it up from the config file).
        let current_theme = cfg.theme.clone();
        let theme_list = v_flex()
            .id("themes")
            .max_h(px(236.0))
            .overflow_y_scroll()
            .gap(px(2.0))
            .children(crate::theme::list().iter().enumerate().map(|(i, &(id, name, c))| {
                let active = current_theme == id;
                h_flex()
                    .id(("theme", i))
                    .h(px(30.0))
                    .px(px(8.0))
                    .gap(px(10.0))
                    .flex_none()
                    .items_center()
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .border_1()
                    .when(active, |d| d.border_color(rgb(th().accent)).bg(rgb(th().accent).opacity(0.12)))
                    .when(!active, |d| d.border_color(rgb(th().accent).opacity(0.0)).hover(|s| s.bg(rgb(th().surface))))
                    .child(
                        h_flex()
                            .flex_none()
                            .w(px(62.0))
                            .h(px(18.0))
                            .px(px(5.0))
                            .gap(px(4.0))
                            .items_center()
                            .rounded(px(4.0))
                            .bg(rgb(c.panel))
                            .border_1()
                            .border_color(rgb(c.divider))
                            .children([c.blue, c.green, c.yellow, c.red, c.magenta].map(|dot| div().size(px(7.0)).rounded_full().bg(rgb(dot)))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .text_color(rgb(if active { th().text } else { th().text_2 }))
                            .when(active, |d| d.font_weight(FontWeight::SEMIBOLD))
                            .child(name),
                    )
                    .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                        this.cfg.theme = id.to_string();
                        crate::theme::set(id);
                        this.save();
                        cx.notify();
                    }))
            }));

        let body = match page {
            Page::Widgets => v_flex().gap(px(8.0)).child(shown_row).children(cards),
            Page::General => v_flex()
                .gap(px(22.0))
                .child(group("Look", opacity_row))
                .child(group("Theme", theme_list))
                .child(group("Hotkeys", hotkey_rows))
                .child(group("App", close_row))
                .child(group("Reset", reset_row)),
        };
        let page_view = v_flex()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .child(nav)
            .child(v_flex().id("page").flex_1().min_h(px(0.0)).overflow_y_scroll().px(px(16.0)).py(px(16.0)).child(body))
            .children(self.error.clone().map(|e| {
                div()
                    .flex_none()
                    .px(px(18.0))
                    .py(px(8.0))
                    .border_t_1()
                    .border_color(rgb(th().line_soft))
                    .text_size(px(12.0))
                    .text_color(rgb(th().danger))
                    .child(e)
            }));

        let inspector = v_flex()
            .when(show_stage, |d| d.w(px(INSPECTOR_W)).flex_none().border_l_1().border_color(rgb(th().line_soft)))
            .when(!show_stage, |d| d.flex_1().min_w(px(0.0)))
            .h_full()
            .bg(rgb(th().bg))
            .child(page_view);

        v_flex()
            .size_full()
            .bg(rgb(th().bg_deep))
            .text_color(rgb(th().text))
            .text_size(px(13.0))
            .font_family("Segoe UI")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this: &mut Settings, ev: &KeyDownEvent, _, cx| this.record_key(ev, cx)))
            .child(title_bar(window.is_maximized(), preview_toggle))
            .child(h_flex().flex_1().min_h(px(0.0)).w_full().children(stage).child(inspector))
    }
}

/// Width of one section switch: half the inside of a widget card (column, page and card padding
/// off, and the gap between the two).
const SECTION_W: f32 = (INSPECTOR_W - 2.0 * 16.0 - 2.0 * 12.0 - 6.0) / 2.0;

/// The panel's sections, two to a row, each with the same switch as the widgets.
fn section_toggles(cfg: &Config, cx: &mut Context<Settings>) -> Div {
    type Toggle = fn(&mut Config);
    let sections: [(&str, u32, bool, Toggle); 9] = [
        ("Graph", th().blue, cfg.show_graph, |c| c.show_graph = !c.show_graph),
        ("Lows", th().dim, cfg.show_lows, |c| c.show_lows = !c.show_lows),
        ("Frame gen", th().magenta, cfg.show_framegen, |c| c.show_framegen = !c.show_framegen),
        ("GPU", th().teal, cfg.show_gpu, |c| c.show_gpu = !c.show_gpu),
        ("CPU", th().orange, cfg.show_cpu, |c| c.show_cpu = !c.show_cpu),
        ("VRAM", th().blue, cfg.show_vram, |c| c.show_vram = !c.show_vram),
        ("RAM", th().magenta, cfg.show_ram, |c| c.show_ram = !c.show_ram),
        ("Latency", th().comment, cfg.show_latency, |c| c.show_latency = !c.show_latency),
        ("Verdict", th().orange, cfg.show_verdict, |c| c.show_verdict = !c.show_verdict),
    ];
    let mut items: Vec<gpui::AnyElement> = Vec::new();
    for (i, (name, hex, on, toggle)) in sections.into_iter().enumerate() {
        items.push(
            h_flex()
                .id(("section", i))
                .w(px(SECTION_W))
                .flex_none()
                .h(px(28.0))
                .px(px(8.0))
                .gap(px(8.0))
                .items_center()
                .rounded(px(6.0))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(th().surface)))
                .child(div().w(px(3.0)).h(px(14.0)).rounded(px(2.0)).bg(rgb(if on { hex } else { th().line })))
                .child(div().flex_1().min_w(px(0.0)).text_size(px(12.5)).text_color(rgb(if on { th().text_2 } else { th().faint })).child(name))
                .child(switch(on))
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
        let second = items.next().unwrap_or_else(|| div().w(px(SECTION_W)).into_any_element());
        rows.push(h_flex().w_full().gap(px(6.0)).child(first).child(second));
    }
    v_flex().gap(px(2.0)).children(rows)
}

pub fn run() {
    // `kasumi.exe --quit` closes the settings window too.
    if let Some(quit) = crate::quit::QuitSignal::listen() {
        std::thread::spawn(move || {
            quit.wait();
            std::process::exit(0);
        });
    }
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
                    // Closing quits the overlay too when the config says so (always in debug builds).
                    window.on_window_should_close(cx, |_, _| {
                        if Config::load().quits_on_close() {
                            crate::quit::ask_all();
                        }
                        true
                    });
                    let view = cx.new(Settings::new);
                    cx.new(|cx| Root::new(view, window, cx))
                },
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}

/// A row in a soft card: a title and a note on the left, a control on the right. The whole row
/// is the click target.
fn card_row(id: impl Into<gpui::ElementId>, title: &'static str, note: &'static str, control: impl IntoElement) -> gpui::Stateful<Div> {
    h_flex()
        .id(id)
        .px(px(12.0))
        .py(px(10.0))
        .gap(px(12.0))
        .items_center()
        .rounded(px(8.0))
        .bg(rgb(th().surface).opacity(0.6))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(th().surface)))
        .child(
            v_flex()
                .flex_1()
                .min_w(px(0.0))
                .child(div().font_weight(FontWeight::MEDIUM).child(title))
                .child(div().text_size(px(12.0)).text_color(rgb(th().muted)).child(note)),
        )
        .child(control)
}
