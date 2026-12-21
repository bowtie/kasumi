//! Kasumi's settings window, drawn with GPUI. It runs in its own process, started by `Kasumi.exe`
//! with `--settings` (or directly with `Kasumi.exe --settings`).
//!
//! Layout: a stage on the left shows the overlay panel with sample data where it will sit on the
//! game's monitor; the inspector on the right holds the settings. Changes are written to the shared
//! config file as soon as they are made, and the running overlay applies them live.

use gpui::{
    Animation, AnimationExt as _, ease_out_quint,
    App, AppContext as _, Bounds, ClickEvent, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Context, Div, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, PathBuilder, QuitMode, Render, Rgba, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Subscription, TaskExt as _, TitlebarOptions, Window,
    WindowBounds, WindowControlArea, WindowOptions, canvas, div, point, prelude::FluentBuilder as _, px,
    rgb, size,
};
use gpui_component::{
    Root, Theme, ThemeMode, h_flex,
    v_flex,
};
use gpui_platform::application;
use std::time::Duration;
use crate::config::{
    BAR_HEIGHT, BAR_PAD, BAR_RADIUS, BAR_SEP, BarGroup, Config, HotkeyAction, LATENCY_SIZE, PACING_SIZE, PANEL_RADIUS,
    PANEL_WIDTH, PanelStyle,
};

/// The colours of the current theme (see `kasumi::theme`).
fn th() -> &'static crate::theme::Colors {
    crate::theme::colors()
}

const CLOSE_HOVER: u32 = 0xe81123;
const WHITE: u32 = 0xffffff;

const OPACITY_RANGE: (f32, f32) = (crate::config::TRANSPARENT, 1.0);
const PREVIEW_W: f32 = PANEL_WIDTH;
const TITLEBAR_H: f32 = 38.0;
/// Width of the settings column (tabs on top, the open page below).
const INSPECTOR_W: f32 = 340.0;
/// Gap between the mock game screen and the stage edges.
const STAGE_MARGIN: f32 = 12.0;
/// The preview's top bar, level with the tabs beside it: it holds the overlay switch.
const STAGE_BAR_H: f32 = 50.0;
/// A theme tile's height and the gap between tiles in the theme picker.
const TILE_H: f32 = 46.0;
const TILE_GAP: f32 = 6.0;
/// The theme picker's margin from the window's edges and its own padding.
const MODAL_MARGIN: f32 = 16.0;
const MODAL_PAD: f32 = 14.0;
/// The picker's header row (icon, title, close button) and the gap under it.
const MODAL_HEAD_H: f32 = 28.0;
const MODAL_HEAD_GAP: f32 = 12.0;
/// How long a picker takes to fade out when it closes.
const MODAL_OUT: Duration = Duration::from_millis(160);
/// Corner radius of the cards and rows in the column.
const RADIUS: f32 = 8.0;
/// The mock game screen on the stage stands for a monitor this many 96-dpi units across, so the
/// widgets keep their real size relative to the screen.
const SCREEN: (f32, f32) = (1600.0, 900.0);
/// The full layout's width (it is fixed: the window can't be resized) and its first height.
const WINDOW_SIZE: (f32, f32) = (1280.0, 780.0);
/// The full layout is at least as tall as it takes to show the preview's 16:9 screen at its width.
const FULL_MIN_H: f32 = TITLEBAR_H + 1.0 + STAGE_BAR_H + STAGE_MARGIN + (WINDOW_SIZE.0 - COMPACT_W - 2.0 * STAGE_MARGIN) * SCREEN.1 / SCREEN.0;
const WINDOW_MIN_SIZE: (f32, f32) = (COMPACT_W, TITLEBAR_H + 120.0);
/// Window width without the preview stage.
const COMPACT_W: f32 = INSPECTOR_W + 1.0;

/// The Card / Bar / Notch pill row: full card width, split into three equal pills.
const STYLE_H: f32 = 36.0;
const STYLE_PAD: f32 = 4.0;
const STYLE_GAP: f32 = 4.0;
const STYLE_TRACK_W: f32 = INSPECTOR_W - 1.0 - 16.0 - PAGE_PAD_RIGHT - 24.0;
const STYLE_SEG_W: f32 = (STYLE_TRACK_W - 2.0 * STYLE_PAD - 2.0 * STYLE_GAP) / 3.0;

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
            Page::General => "Settings",
        }
    }

    /// Its icon.
    fn icon(self) -> &'static str {
        match self {
            Page::Widgets => "dashboard",
            Page::General => "tune",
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
    const ALL: [Part; 3] = [Part::Panel, Part::Latency, Part::Pacing];

    fn name(self) -> &'static str {
        match self {
            Part::Panel => "Stats panel",
            Part::Pacing => "Frame pacing",
            Part::Latency => "Latency",
        }
    }

    /// Its icon.
    fn icon(self) -> &'static str {
        match self {
            Part::Panel => "monitoring",
            Part::Pacing => "show_chart",
            Part::Latency => "timer",
        }
    }

    fn color(self) -> u32 {
        match self {
            Part::Panel => th().blue,
            Part::Pacing => th().green,
            Part::Latency => th().orange,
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
            Part::Panel => cfg.panel_spot(),
            Part::Pacing => (cfg.pacing.pos_x, cfg.pacing.pos_y),
            Part::Latency => (cfg.latency.pos_x, cfg.latency.pos_y),
        }
    }

    fn set_spot(self, cfg: &mut Config, (x, y): (f32, f32)) {
        match self {
            Part::Panel => cfg.set_panel_spot((x, y)),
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

/// Which Card / Bar / Notch pill is chosen: 0 Card, 1 Bar, 2 Notch.
fn style_option(cfg: &Config) -> usize {
    match cfg.style {
        PanelStyle::Card => 0,
        PanelStyle::Bar if cfg.bar_notch => 2,
        PanelStyle::Bar => 1,
    }
}

/// A widget being dragged on the stage: which, and where the pointer holds it (window pixels from
/// the widget's top-left).
struct Drag {
    part: Part,
    grab: (f32, f32),
    /// The pointer now, in window pixels.
    at: (f32, f32),
}

/// Where the mock game screen sits in the window, its scale (window pixels per 96-dpi unit), and
/// its size in those units.
#[derive(Clone, Copy, Default)]
struct ScreenRect {
    left: f32,
    top: f32,
    k: f32,
    w: f32,
    h: f32,
}

impl ScreenRect {
    /// Top-left of `part` on the screen, in window pixels.
    fn part_origin(self, part: Part, cfg: &Config) -> (f32, f32) {
        let (w, h) = part.size(cfg);
        let (fx, fy) = part.spot(cfg);
        let work = (0, 0, self.w as i32, self.h as i32);
        let (x, y) = if part == Part::Panel {
            cfg.panel_position(work, w as i32, h as i32, 1.0)
        } else {
            crate::config::place(fx, fy, work, w as i32, h as i32, 1.0)
        };
        (self.left + x as f32 * self.k, self.top + y as f32 * self.k)
    }

    /// The spot nearest to a widget whose top-left is at `origin` (window pixels).
    fn nearest_spot(self, part: Part, cfg: &Config, origin: (f32, f32)) -> (f32, f32) {
        let (w, h) = part.size(cfg);
        let m = crate::config::PANEL_MARGIN;
        let travel = |screen: f32, size: f32| (screen - size - 2.0 * m).max(1.0);
        let fx = ((origin.0 - self.left) / self.k - m) / travel(self.w, w);
        let fy = ((origin.1 - self.top) / self.k - m) / travel(self.h, h);
        let snap = |f: f32| (f.clamp(0.0, 1.0) * 2.0).round() / 2.0;
        (snap(fx), snap(fy))
    }
}

struct Settings {
    cfg: Config,
    path: std::path::PathBuf,
    /// The part whose spot and sections the inspector shows.
    selected: Part,
    /// The widget card that is open, if any.
    open: Option<Part>,
    /// For each widget card, how many times it has opened or closed (0: never, so no slide).
    card_anim: [usize; 3],
    /// Each widget card's options as last laid out: how far they slide.
    body_h: [std::rc::Rc<std::cell::Cell<f32>>; 3],
    /// The style option the Card/Bar/Notch indicator slides from when the style changes.
    style_slide_from: usize,
    /// Which two-way switches have been flipped since the window opened (the look, VRAM, RAM, close,
    /// launch): only those slide, so none plays its slide on opening.
    switch_moved: [bool; 7],
    /// The settings page shown beside the sidebar.
    page: Page,
    drag: Option<Drag>,
    /// The mock screen as last drawn, for turning pointer positions into spots.
    screen: ScreenRect,
    /// The last save error, shown until a save works again.
    error: Option<String>,
    /// The hotkey being recorded: the next key combination pressed becomes its key.
    recording: Option<HotkeyAction>,
    /// Whether the theme picker is open.
    theme_open: bool,
    /// How many times the theme list has opened or closed (0: never, so it doesn't slide).
    theme_anim: usize,
    /// The pickers are fading out: still drawn (and open) until the exit animation ends.
    theme_closing: bool,
    game_closing: bool,
    /// What the overlay follows now and lately (see `crate::status`), read twice a second.
    live: crate::status::Live,
    /// Programs' icons by executable path, loaded once each; None when there is none.
    exe_icons: std::collections::HashMap<String, Option<std::sync::Arc<gpui::Image>>>,
    /// The game picker, over the window like the theme picker.
    game_open: bool,
    /// Executables of the processes running now, refreshed while the game picker is open.
    running_exes: Vec<String>,
    game_anim: usize,
    /// Whether the Reset card is asking to confirm.
    confirm_reset: bool,
    /// The page the window came from while it slides to the current one, when it changed, and how
    /// many times it has changed (the id of the slide).
    prev_page: Option<Page>,
    /// Each switch's last state and when it changed: a switch animates only for a moment after it
    /// flips, not when the window or a page first draws it.
    /// The window opens hidden and shows once it is the height its page needs, so it never opens at
    /// one size and jumps to another.
    revealed: bool,
    switch_seen: std::cell::RefCell<std::collections::HashMap<(&'static str, usize), (bool, std::time::Instant)>>,
    page_changed: std::time::Instant,
    page_turn: usize,
    /// Scroll position of the theme list, kept so the arrow keys can bring the chosen row into view.
    theme_scroll: gpui::ScrollHandle,
    /// Scroll position of the open page.
    page_scroll: gpui::ScrollHandle,
    focus: FocusHandle,
    /// Stage width while the preview shows, kept so it slides back in at the same size.
    stage_w: f32,
    /// True while the window slides between compact and full.
    sliding: bool,
    /// Whether the window's size rules are hooked in yet (see `install_size_rules`).
    size_rules: bool,
    /// Where the page area starts down the window, and the height of what is in it, as last laid
    /// out: compact, the window takes the height its page needs. The page's top doesn't move with
    /// the window's height, so the height aimed for doesn't chase the window's own resizes.
    page_top: std::rc::Rc<std::cell::Cell<f32>>,
    page_content_h: std::rc::Rc<std::cell::Cell<f32>>,
    /// Each page's content height when last shown.
    page_heights: [f32; 2],
    /// The page the measured content height belongs to: the height read at a render was laid out in
    /// the one before, so it counts for the page shown then.
    measured_page: usize,
    /// The compact height last asked of the window, so it is asked once.
    fit_h: f32,
    _slide: Option<gpui::Task<()>>,
    /// The window easing to a new height.
    _fit: Option<gpui::Task<()>>,
    /// Tiles to a row in the theme picker, as last drawn: 2 compact, 4 with the preview.
    theme_cols: usize,
    _subs: Vec<Subscription>,
    _poll: gpui::Task<()>,
    _update_check: gpui::Task<()>,
    /// A newer release than this build, once the check found one.
    update: Option<crate::update::Release>,
    /// The notice about it is showing; closing it leaves the title bar icon.
    update_toast: bool,
    update_state: UpdateState,
    /// How full the update bar is drawn (0 to 1): it eases toward the real progress instead of jumping.
    bar_shown: f32,
    /// Set when the download has finished: the bar runs to full and holds a moment before "ready" shows.
    bar_full: bool,
    /// Whether the pointer is over each element that fades on hover (see `hover_fade`), once it has touched it.
    hovers: std::collections::HashMap<&'static str, Hover>,
}

/// `a` mixed with `b`: all of `a` at 0, all of `b` at 1.
fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba {
    Rgba { r: a.r + (b.r - a.r) * t, g: a.g + (b.g - a.g) * t, b: a.b + (b.b - a.b) * t, a: a.a + (b.a - a.a) * t }
}

/// How long a hover takes to fade in or out.
const HOVER_MS: u64 = 150;

/// An element the pointer has touched: which way it is fading, where from, and since when. A fade that
/// is turned round part way starts from where it had got to, so the colour never jumps.
#[derive(Clone, Copy)]
struct Hover {
    on: bool,
    from: f32,
    since: std::time::Instant,
}

fn smooth(t: f32) -> f32 {
    // Ease-out: most of the change comes at once, then it settles. An ease-in-out starts slowly and reads as lag.
    let t = 1.0 - t.clamp(0.0, 1.0);
    1.0 - t * t * t
}

impl Hover {
    /// How far into the hot colour it is now, 0 to 1.
    fn level(&self) -> f32 {
        let t = self.since.elapsed().as_secs_f32() / (HOVER_MS as f32 / 1000.0);
        self.from + (self.on as u8 as f32 - self.from) * smooth(t)
    }

    /// The state after the pointer enters (`on`) or leaves, given the one before.
    fn turned(prev: Option<Hover>, on: bool) -> Hover {
        Hover { on, from: prev.map_or(0.0, |p| p.level()), since: std::time::Instant::now() }
    }
}

/// A colour that fades between `rest` and `hot` as the pointer enters and leaves `el`, `apply` setting it
/// (its background, an icon's colour). `hover` is what `Settings::hovers` holds for the element: None until
/// the pointer has first touched it, so nothing animates when the window opens. The colour is worked out
/// from the clock on every draw (see `Settings::render`, which keeps drawing while a fade runs): an
/// animation element keyed per hover would restart the element's state, and with it the click, each time.
fn hover_fade<E: IntoElement + 'static>(el: E, hover: Option<Hover>, rest: Rgba, hot: Rgba, apply: impl Fn(E, Rgba) -> E) -> gpui::AnyElement {
    let level = hover.map_or(0.0, |h| h.level());
    apply(el, mix(rest, hot, level)).into_any_element()
}

/// Where the update card stands.
#[derive(Clone, Debug, PartialEq)]
enum UpdateState {
    Idle,
    Checking,
    UpToDate,
    Installing,
    Ready,
    Restarting,
    Failed(String),
}

/// One setting: its icon tile, name and a line under it, with its control at the right.
fn setting_row(symbol: &'static str, color: u32, title: &'static str, control: impl IntoElement) -> Div {
    h_flex()
        .py(px(8.0))
        .gap(px(10.0))
        .items_center()
        .child(chip(symbol, color))
        .child(
            v_flex()
                .flex_1()
                .min_w(px(0.0))
                .child(div().text_size(px(13.0)).font_weight(FontWeight::MEDIUM).text_color(rgb(th().text)).child(title))
        )
        .child(control)
}

/// Colours the scrollbar from the theme and keeps it visible instead of hiding it when idle.
fn style_scrollbar(cx: &mut App) {
    Theme::update(cx, |theme| {
        theme.scrollbar_mode = gpui_component::scroll::ScrollbarMode::Always;
        theme.scrollbar = rgb(th().line_soft).opacity(0.4).into();
        theme.scrollbar_thumb = rgb(th().muted).opacity(0.75).into();
        theme.scrollbar_thumb_hover = rgb(th().accent).into();
    });
}

impl Settings {
    fn new(cx: &mut Context<Self>) -> Self {
        let cfg = Config::load();
        crate::theme::set(&cfg.theme);
        style_scrollbar(cx);
        // The hotkeys and the tray menu switch the overlay and its parts on or off in the config
        // file: pick that up.
        let poll = cx.spawn(async move |this, cx| loop {
            // Hidden in the tray, nobody is looking: check a quarter as often.
            let hidden = settings_hwnd().is_some_and(|h| !unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(h).as_bool() });
            cx.background_executor().timer(std::time::Duration::from_millis(if hidden { 2000 } else { 500 })).await;
            // Read the files off the window's thread: a slow disk must not stall the window.
            let (file, live) = cx.background_executor().spawn(async { (Config::load(), crate::status::Live::load()) }).await;
            let alive = this.update(cx, |this: &mut Settings, cx| {
                let c = &mut this.cfg;
                let before = (c.enabled, c.show_panel, c.pacing.shown, c.latency.shown);
                let now = (file.enabled, file.show_panel, file.pacing.shown, file.latency.shown);
                if before != now {
                    (c.enabled, c.show_panel, c.pacing.shown, c.latency.shown) = now;
                    cx.notify();
                }
                if live != this.live {
                    this.live = live;
                    cx.notify();
                }
                // Cached by path: only a new game's icon is read.
                this.load_exe_icons();
                save_window_position();
            });
            if alive.is_err() {
                break;
            }
        });
        // Asks GitHub for a newer release at startup and then once a day, while the setting is on. Off, it
        // looks again every half minute so switching it on does not wait a day.
        let update_check = cx.spawn(async move |this, cx| loop {
            let on = match this.update(cx, |t: &mut Settings, _| t.cfg.check_updates) {
                Ok(on) => on,
                Err(_) => break,
            };
            if !on {
                cx.background_executor().timer(std::time::Duration::from_secs(30)).await;
                continue;
            }
            let found = cx
                .background_executor()
                .spawn(async { crate::update::check().ok().flatten().filter(|r| crate::update::is_newer(&r.version, env!("CARGO_PKG_VERSION"))) })
                .await;
            let alive = this.update(cx, |t: &mut Settings, cx| {
                if let Some(r) = found {
                    if t.update.as_ref() != Some(&r) {
                        t.update_toast = true;
                        t.update = Some(r);
                        cx.notify();
                    }
                }
            });
            if alive.is_err() {
                break;
            }
            cx.background_executor().timer(std::time::Duration::from_secs(24 * 3600)).await;
        });
        let style_slide_from = style_option(&cfg);
        let settings = Settings {
            cfg,
            path: Config::path(),
            selected: Part::Panel,
            open: Some(Part::Panel),
            card_anim: [0; 3],
            body_h: Default::default(),
            style_slide_from,
            switch_moved: [false; 7],
            page: Page::Widgets,
            drag: None,
            screen: ScreenRect::default(),
            error: None,
            recording: None,
            // KASUMI_OPEN=themes or games opens that picker at launch (development builds only).
            theme_open: cfg!(debug_assertions) && std::env::var("KASUMI_OPEN").is_ok_and(|v| v == "themes"),
            theme_anim: 0,
            theme_closing: false,
            game_closing: false,
            live: crate::status::Live::load(),
            exe_icons: Default::default(),
            game_open: cfg!(debug_assertions) && std::env::var("KASUMI_OPEN").is_ok_and(|v| v == "games"),
            running_exes: Vec::new(),
            game_anim: 0,
            confirm_reset: false,
            prev_page: None,
            revealed: false,
            switch_seen: Default::default(),
            page_changed: std::time::Instant::now(),
            page_turn: 0,
            theme_scroll: gpui::ScrollHandle::new(),
            page_scroll: gpui::ScrollHandle::new(),
            focus: cx.focus_handle(),
            stage_w: WINDOW_SIZE.0 - INSPECTOR_W - 1.0,
            sliding: false,
            size_rules: false,
            page_top: Default::default(),
            page_content_h: Default::default(),
            page_heights: [0.0; 2],
            measured_page: 0,
            fit_h: 0.0,
            _slide: None,
            _fit: None,
            theme_cols: 2,
            _subs: Vec::new(),
            _poll: poll,
            _update_check: update_check,
            update: None,
            update_toast: false,
            update_state: UpdateState::Idle,
            bar_shown: 0.0,
            bar_full: false,
            hovers: Default::default(),
        };
        settings
    }


    /// Goes to a page: the old one slides out as the new one slides in.
    /// Whether the switch `id`/`n` flipped to `on` a moment ago, so it should still be moving.
    fn switch_moving(&self, id: &'static str, n: usize, on: bool) -> bool {
        let now = std::time::Instant::now();
        let mut seen = self.switch_seen.borrow_mut();
        let long_ago = now.checked_sub(Duration::from_secs(5)).unwrap_or(now);
        let entry = seen.entry((id, n)).or_insert((on, long_ago));
        if entry.0 != on {
            *entry = (on, now);
        }
        now.duration_since(entry.1) < Duration::from_millis(300)
    }

    /// The "Check now" button: asks GitHub and shows the answer on the update card.
    fn check_now(&mut self, cx: &mut Context<Self>) {
        if matches!(self.update_state, UpdateState::Checking | UpdateState::Installing | UpdateState::Restarting) {
            return;
        }
        crate::collector::startup_log("settings", "check now: started");
        self.update_state = UpdateState::Checking;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let started = std::time::Instant::now();
            let found = cx.background_executor().spawn(async { crate::update::check() }).await;
            crate::collector::startup_log("settings", &format!("check now: answer {:?}", found.as_ref().map(|r| r.as_ref().map(|r| r.version.clone()))));
            if let Some(rest) = std::time::Duration::from_millis(600).checked_sub(started.elapsed()) {
                cx.background_executor().timer(rest).await;
            }
            let _ = this.update(cx, |t: &mut Settings, cx| {
                match found {
                    Ok(Some(r)) if crate::update::is_newer(&r.version, env!("CARGO_PKG_VERSION")) => {
                        t.update = Some(r);
                        t.update_state = UpdateState::Idle;
                    }
                    Ok(_) => {
                        t.update = None;
                        t.update_state = UpdateState::UpToDate;
                    }
                    Err(e) => t.update_state = UpdateState::Failed(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The "Update" button: downloads the release and checks it, then waits for the person to restart.
    fn download_update(&mut self, cx: &mut Context<Self>) {
        let Some(release) = self.update.clone() else { return };
        if release.exe_url.is_none() {
            crate::update::open(&release.url);
            return;
        }
        if matches!(self.update_state, UpdateState::Checking | UpdateState::Installing | UpdateState::Restarting) {
            return;
        }
        self.update_state = UpdateState::Installing;
        self.update_toast = false;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let done = cx.background_executor().spawn(async move { crate::update::download_update(&release) }).await;
            if done.is_ok() {
                // Run the bar to full and let it rest a beat, then show the result.
                let _ = this.update(cx, |t: &mut Settings, cx| {
                    t.bar_full = true;
                    cx.notify();
                });
                cx.background_executor().timer(Duration::from_millis(650)).await;
            }
            let _ = this.update(cx, |t: &mut Settings, cx| {
                t.bar_full = false;
                t.update_state = match done {
                    Ok(()) => UpdateState::Ready,
                    Err(e) => UpdateState::Failed(e),
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// The "Restart" button, once the update is downloaded: swaps the program in and starts it.
    fn restart_update(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.update_state, UpdateState::Ready) {
            return;
        }
        self.update_state = UpdateState::Restarting;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let done = cx.background_executor().spawn(async { crate::update::restart_update() }).await;
            let _ = this.update(cx, |t: &mut Settings, cx| {
                match done {
                    // The new copy waits for this one to end, so ask every copy to quit.
                    Ok(()) => {
                        crate::quit::ask_all();
                    }
                    Err(e) => t.update_state = UpdateState::Failed(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn set_page(&mut self, page: Page) {
        if page == self.page {
            return;
        }
        self.prev_page = Some(self.page);
        self.page_changed = std::time::Instant::now();
        self.page_turn += 1;
        self.page_scroll.set_offset(gpui::point(px(0.0), px(0.0)));
        self.page = page;
    }

    fn save(&mut self) {
        self.error =self.cfg.save_to(&self.path).err().map(|e| format!("Couldn't save settings: {e}"));
    }

    fn reset(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let compact = self.cfg.compact;
        self.cfg = Config::default();
        self.cfg.compact = compact;
        self.style_slide_from = style_option(&self.cfg);
        crate::theme::set("");
        style_scrollbar(cx);
        self.save();
        cx.notify();
    }

    /// Slides the preview stage out (compact: only the settings column) or back in. The window
    /// narrows or widens at its right edge; the settings column on the left stays still.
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
        // A real resize at the window's right edge; the settings column on the left stays put. Windows
        // keeps its rounded corners, shadow and border the whole way. Each step resizes the window and
        // is drawn at its new size before Windows shows it (see `fit_window`); the stage keeps its full
        // width pinned against the column, and the right edge uncovers or covers it. (With the column
        // on the right the window's left edge would have to move every step, and Windows shows a moved
        // window with its previous frame for a moment: the column twitched.)
        let full = WINDOW_SIZE.0;
        let (from, to) = if compact { (full, COMPACT_W) } else { (COMPACT_W, full) };
        let scale = window.scale_factor();
        // Both layouts are as tall as the page needs; the full one at least as tall as its preview
        // needs, so widening grows to that first.
        let now_h = window.viewport_size().height.as_f32();
        let restore = (!compact && now_h < FULL_MIN_H).then(|| (FULL_MIN_H * scale).round() as i32);
        self.fit_h = 0.0;
        self.sliding = true;
        cx.notify();
        // The window calls below run outside cx.update: the window procedure runs inside them and
        // needs the app free.
        self._slide = Some(cx.spawn_in(window, async move |this, cx| {
            if let Some(h) = restore {
                fit_height(h);
            }
            if to > from {
                make_room((to * scale).round() as i32);
            }
            let began = std::time::Instant::now();
            let mut last = i32::MIN;
            loop {
                // About 4 ms a step: each step resizes and repaints the window, so a 1 ms timer only spun.
                cx.background_executor().timer(std::time::Duration::from_millis(4)).await;
                let (w, over) = slide_at(began, from, to);
                let px = (w * scale).round() as i32;
                if px != last {
                    last = px;
                    fit_window(px);
                }
                if over {
                    break;
                }
            }
            let _ = cx.update(|_, app| {
                let _ = this.update(app, |this, cx| {
                    this.sliding = false;
                    cx.notify();
                });
            });
        }));
    }

    /// The arrow keys move through the open theme picker's grid: left and right within a row, up
    /// and down a row. Esc or Enter closes it.
    fn theme_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let themes = crate::theme::list();
        let (n, cols) = (themes.len(), self.theme_cols.max(1));
        let now = themes.iter().position(|t| t.0 == self.cfg.theme).unwrap_or(0);
        let next = match key {
            "left" if now % cols > 0 => now - 1,
            "right" if now % cols < cols - 1 && now + 1 < n => now + 1,
            "left" | "right" => now,
            "down" if now + cols < n => now + cols,
            // From the row above a short last row, down goes to its last tile.
            "down" if now / cols < (n - 1) / cols => n - 1,
            "up" if now >= cols => now - cols,
            "down" | "up" => now,
            "escape" | "enter" => {
                self.close_themes(cx);
                return true;
            }
            _ => return false,
        };
        if next != now {
            self.cfg.theme = themes[next].0.to_string();
            crate::theme::set(themes[next].0);
            apply_window_icon();
            style_scrollbar(cx);
            self.save();
        }
        self.scroll_theme_into_view();
        cx.notify();
        true
    }

    fn scroll_theme_into_view(&self) {
        if let Some(i) = crate::theme::list().iter().position(|t| t.0 == self.cfg.theme) {
            self.theme_scroll.scroll_to_item(i / self.theme_cols.max(1));
        }
    }

    fn open_themes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.theme_open = true;
        self.theme_closing = false;
        self.theme_anim += 1;
        window.focus(&self.focus, cx);
        self.scroll_theme_into_view();
        cx.notify();
    }

    fn close_themes(&mut self, cx: &mut Context<Self>) {
        if !self.theme_open || self.theme_closing {
            return;
        }
        self.theme_closing = true;
        self.theme_anim += 1;
        let stamp = self.theme_anim;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(MODAL_OUT).await;
            let _ = this.update(cx, |this: &mut Settings, cx| {
                if this.theme_anim == stamp {
                    this.theme_open = false;
                    this.theme_closing = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// A close button: a faint square that fills in and brightens its cross while the pointer is over it.
    fn x_button(&self, id: &'static str, size: f32, glyph: f32, hot: Rgba, cx: &mut Context<Self>, click: fn(&mut Settings, &mut Context<Settings>)) -> gpui::AnyElement {
        let state = self.hovers.get(id).copied();
        let cross = hover_fade(icon("close", glyph, th().muted), state, rgb(th().muted), rgb(th().text), |s, c| s.text_color(c));
        let button = h_flex()
            .id(id)
            .debug_selector(move || id.to_string())
            .flex_none()
            .size(px(size))
            .justify_center()
            .items_center()
            .rounded(px(6.0))
            .cursor_pointer()
            .active(|s| s.bg(rgb(th().line_soft)))
            .child(cross)
            .on_hover(cx.listener(move |this: &mut Settings, over: &bool, _, cx| {
                this.hovers.insert(id, Hover::turned(this.hovers.get(id).copied(), *over));
                cx.notify();
            }))
            .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| click(this, cx)));
        hover_fade(button, state, hot.opacity(0.45), hot, |e, c| e.bg(c))
    }

    /// The theme picker: a panel over the whole window, every theme as a tile in its own colours,
    /// `cols` to a row. It sits near the top; the window grows to show all of it (see `render`).
    fn theme_modal(&self, cols: usize, max_w: f32, max_h: f32, cx: &mut Context<Self>) -> Div {
        let current = self.cfg.theme.clone();
        // What the grid may take of the panel's height before it scrolls.
        let grid_max_h = (max_h - 2.0 * MODAL_PAD - MODAL_HEAD_H - MODAL_HEAD_GAP - 2.0).max(TILE_H);
        let themes = crate::theme::list();
        let (scrolled, room) = (-self.theme_scroll.offset().y.as_f32(), self.theme_scroll.max_offset().y.as_f32());
        let (fade_top, fade_bottom) = (scrolled > 1.0, room - scrolled > 1.0);
        // Darker than the window behind it, so the dialog reads as sunk in front of the dimmed page.
        let panel_bg = th().bg_deep;
        let fade = |angle: f32| {
            div().absolute().left_0().right_0().h(px(18.0)).bg(gpui::linear_gradient(
                angle,
                gpui::linear_color_stop(rgb(panel_bg), 0.0),
                gpui::linear_color_stop(rgb(panel_bg).opacity(0.0), 1.0),
            ))
        };
        let grid = div()
            .id("themes")
            .debug_selector(|| "theme-list".to_string())
            .relative()
            .max_h(px(grid_max_h))
            .child(
                v_flex()
                    .id("themes-scroll")
                    .debug_selector(|| "theme-scroll".to_string())
                    .w_full()
                    .max_h(px(grid_max_h))
                    .overflow_y_scroll()
                    .track_scroll(&self.theme_scroll)
                    .gap(px(TILE_GAP))
                    .children(themes.chunks(cols).enumerate().map(|(r, row)| {
                        h_flex()
                            .flex_none()
                            .gap(px(TILE_GAP))
                            .children(row.iter().enumerate().map(|(k, &(id, name, c))| theme_tile(r * cols + k, id, name, c, current == id, cx).into_any_element()))
                            // A short last row keeps its tiles the width of the others.
                            .children((row.len()..cols).map(|_| div().flex_1()))
                    })),
            )
            .when(fade_top, |d| d.child(fade(180.0).top_0()))
            .when(fade_bottom, |d| d.child(fade(0.0).bottom_0()))
            .child(scrollbar_overlay("theme-scrollbar", &self.theme_scroll));
        let close = self.x_button("theme-close", 28.0, 16.0, rgb(th().line), cx, |this, cx| this.close_themes(cx));
        let panel = v_flex()
            .id("theme-modal")
            .debug_selector(|| "theme-modal".to_string())
            .occlude()
            .w_full()
            .max_w(px(max_w))
            .max_h(px(max_h))
            .p(px(MODAL_PAD))
            .gap(px(MODAL_HEAD_GAP))
            .rounded(px(RADIUS + 2.0))
            .bg(rgb(panel_bg))
            .shadow_lg()
            .child(
                h_flex()
                    .flex_none()
                    .h(px(MODAL_HEAD_H))
                    .gap(px(10.0))
                    .items_center()
                    .child(chip("palette", th().blue))
                    .child(div().flex_1().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(th().text)).child("Theme"))
                    .child(close),
            )
            .child(grid);
        let theme_anim = self.theme_anim;
        let closing = self.theme_closing;
        div()
            .absolute()
            .top(px(TITLEBAR_H))
            .left_0()
            .right_0()
            .bottom_0()
            // The dimmed window behind; a click on it closes the picker.
            .child(
                div()
                    .id("theme-backdrop")
                    .occlude()
                    .absolute()
                    .inset_0()
                    .bg(rgb(0x000000).opacity(0.62))
                    .on_click(cx.listener(|this: &mut Settings, _: &ClickEvent, _, cx| this.close_themes(cx)))
                    .with_animation(("theme-backdrop-in", theme_anim), Animation::new(if closing { MODAL_OUT } else { Duration::from_millis(220) }), move |d, t| {
                        d.opacity(if closing { 1.0 - t } else { t })
                    }),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .p(px(MODAL_MARGIN))
                    .flex()
                    .justify_center()
                    .items_center()
                    .child(panel)
                    .with_animation(
                        ("theme-modal-in", theme_anim),
                        Animation::new(if closing { MODAL_OUT } else { Duration::from_millis(220) }).with_easing(ease_out_quint()),
                        move |d, t| {
                            let k = if closing { 1.0 - t } else { t };
                            d.opacity(k).mt(px((1.0 - k) * 12.0))
                        },
                    ),
            )
    }

    /// Takes a key press: the open theme picker's keys, or while a hotkey is being recorded, Esc
    /// cancels, Backspace or Delete clears the key, a combination that can be a hotkey becomes it.
    fn record_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        if self.game_open && ev.keystroke.key == "escape" {
            self.close_games(cx);
            cx.stop_propagation();
            return;
        }
        if self.recording.is_none() && self.theme_open {
            let k = &ev.keystroke;
            if !(k.modifiers.control || k.modifiers.alt || k.modifiers.platform) && self.theme_key(k.key.as_str(), cx) {
                cx.stop_propagation();
                return;
            }
        }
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
    lines_canvas(left, top, w, h, vec![(values, hex, 1.0)], top_value, 0.5)
}

/// Line graphs over the same span, scaled to `top_value`, in the overlay's livelier graph colours.
/// Each series is (values oldest first, colour, line opacity; 0 draws no line). `fill` is the opacity
/// at the top of a fill under each line that fades towards the bottom, as in the overlay (0 for none).
/// Sizes are in preview units: the scale is taken now, because the paint closure runs after the stage
/// has reset it.
fn lines_canvas(
    left: f32,
    top: f32,
    w: f32,
    h: f32,
    series: Vec<(Vec<f32>, u32, f32)>,
    top_value: f32,
    fill: f32,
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
                if fill > 0.0 {
                    let mut f = PathBuilder::fill();
                    f.move_to(point(px(ox), px(oy + ph)));
                    for &(x, y) in &pts {
                        f.line_to(point(px(ox + x), px(oy + y)));
                    }
                    f.line_to(point(px(ox + pw), px(oy + ph)));
                    f.close();
                    if let Ok(path) = f.build() {
                        let fade = gpui::linear_gradient(
                            180.0,
                            gpui::linear_color_stop(color.opacity(fill), 0.0),
                            gpui::linear_color_stop(color.opacity(fill * 0.06), 1.0),
                        );
                        window.paint_path(path, fade);
                    }
                }
                if alpha <= 0.0 {
                    continue;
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
        abs_right_text(PREVIEW_W - 14.0, 24.0, "Independent flip", 17.0, semibold, rgb(th().green), 24.0)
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
            .bg(rgb(th().section).opacity(0.9 * opacity))
            .into_any_element(),
    );
    // The numbers sit centred in the part above the graph (see `draw` in src/main.rs).
    let mid = sec_top + if cfg.show_graph { 33.0 } else { sec_h / 2.0 };
    let ms_row = h_flex()
        .h(sp(20.0))
        .items_center()
        .gap(sp(4.0))
        .child(div().text_size(sp(17.0)).font_weight(semibold).text_color(rgb(th().fg)).child("7.0"))
        .child(div().text_size(sp(12.0)).font_weight(medium).text_color(rgb(th().dim)).mt(sp(2.0)).child("ms"));
    el.push(
        h_flex()
            .absolute()
            .left(sp(26.0))
            .top(sp(mid - 29.0))
            .h(sp(58.0))
            .items_center()
            .gap(sp(16.0))
            .child(div().text_size(sp(46.0)).font_weight(FontWeight::BOLD).text_color(rgb(th().green)).child("142"))
            // The real frame rate only shows while frame generation is on.
            .child(
                v_flex()
                    .gap(sp(2.0))
                    .child(ms_row)
                    .when(cfg.show_framegen, |d| {
                        d.child(
                            div()
                                .h(sp(20.0))
                                .flex()
                                .items_center()
                                .text_size(sp(12.0))
                                .font_weight(medium)
                                .text_color(rgb(th().green))
                                .gap(sp(10.0))
                                .child("DLSS")
                                .child(h_flex().gap(sp(4.0)).child(div().text_color(rgb(th().fg)).child("71")).child(div().text_color(rgb(th().dim)).child("real fps"))),
                        )
                    }),
            )
            .into_any_element(),
    );
    // The lows: labels in one column, values lined up under each other.
    if cfg.show_lows {
        for (label, value, cy) in [("1%", "98", mid - 11.0), ("0.1%", "61", mid + 11.0)] {
            el.push(
                h_flex()
                    .absolute()
                    .right(sp(26.0))
                    .top(sp(cy - 10.0))
                    .h(sp(20.0))
                    .items_center()
                    .gap(sp(8.0))
                    .child(
                        div()
                            .w(sp(30.0))
                            .text_size(sp(12.0))
                            .font_weight(medium)
                            .text_color(rgb(th().dim))
                            .mt(sp(2.0))
                            .child(label),
                    )
                    .child(
                        div()
                            .w(sp(22.0))
                            .flex()
                            .justify_end()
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

/// The theme's good-to-bad colour (the overlay's `heat`).
fn heat(t: f32) -> u32 {
    crate::theme::heat(th(), t)
}

/// The frame pacing widget as drawn in game (see `draw_pacing` in src/main.rs), with sample data.
fn preview_pacing(cfg: &Config) -> Div {
    let (w, h) = PACING_SIZE;
    let medium = FontWeight::MEDIUM;
    let s = |t: &str, size: f32, c: u32| (t.to_string(), size, c);
    let mut el: Vec<gpui::AnyElement> = Vec::new();
    // How long the numbers cover and the lows, then the averages and latency, as in Special K.
    el.push(abs_text(14.0, 64.0, "47 seconds", 13.0, medium, rgb(th().fg), 20.0).into_any_element());
    el.push(text_run(14.0, 92.0, 8.0, vec![s("Average FPS:", 13.0, th().dim), s("141.8", 13.0, th().fg)]));
    for (label, value, ratio, cy) in [("1% Low FPS", "128.40", 0.905f32, 64.0f32), ("0.1% Low FPS", "97.12", 0.685, 92.0)] {
        let (l, bw) = (184.0, w - 14.0 - 184.0);
        el.push(abs_box(l, cy - 11.0, bw, 22.0, 5.0, rgb(th().divider).opacity(0.8)).into_any_element());
        el.push(abs_box(l, cy - 11.0, bw * ratio, 22.0, 5.0, rgb(heat(1.0 - ratio)).opacity(0.75)).into_any_element());
        el.push(abs_text(l + 9.0, cy, label, 13.0, medium, rgb(th().fg), 20.0).into_any_element());
        el.push(abs_right(23.0, cy, value, 13.0, medium, rgb(th().fg), 20.0).into_any_element());
    }
    el.push(text_run(14.0, 122.0, 8.0, vec![
        s("Average frame time:", 13.0, th().dim),
        s("7.052", 13.0, th().fg),
        s("ms", 12.0, th().dim),
        s("target 6.944", 12.0, th().comment),
    ]));
    el.push(text_run(14.0, 144.0, 8.0, vec![
        s("Render latency:", 13.0, th().dim),
        s("13.5", 13.0, th().fg),
        s("ms", 12.0, th().dim),
    ]));
    // The last 120 frames against twice the target, in a panel with the scale marked on the left.
    let panel = (14.0, 168.0, w - 14.0 - 88.0 - 8.0 - 14.0, 114.0); // left, top, width, height
    el.push(abs_box(panel.0, panel.1, panel.2, panel.3, 6.0, rgb(th().section).opacity(0.7 * cfg.opacity)).into_any_element());
    let plot = (panel.0 + 44.0, panel.1 + 10.0, panel.2 - 44.0 - 10.0, panel.3 - 20.0); // left, top, width, height
    let target = 6.944;
    let top = 2.0 * target;
    let y = |v: f32| plot.1 + plot.3 - (v / top).clamp(0.0, 1.0) * plot.3;
    for (v, label) in [(0.0f32, "0".to_string()), (target, format!("{target:.1}")), (top, format!("{top:.1}"))] {
        el.push(abs_box(plot.0, y(v), plot.2, 1.0, 0.0, rgb(th().divider).opacity(if v == target { 0.9 } else { 0.5 })).into_any_element());
        el.push(abs_right(w - (plot.0 - 8.0), y(v), label, 12.0, medium, rgb(if v == target { th().dim } else { th().comment }), 18.0).into_any_element());
    }
    let mut frames = vec![7.05f32; 120];
    frames[40] = 7.3;
    frames[92] = 6.8;
    let line = heat(0.04);
    el.push(lines_canvas(plot.0, plot.1, plot.2, plot.3, vec![(frames, line, 1.0)], top, 0.45));
    for (i, (label, load)) in [("GPU", 41.0f32), ("CPU", 16.0)].into_iter().enumerate() {
        let cx = panel.0 + panel.2 + 8.0 + 22.0 + i as f32 * 44.0;
        let (top_y, bar_h) = (panel.1 + 24.0, panel.3 - 48.0);
        el.push(abs_box(cx - 7.0, top_y, 14.0, bar_h, 4.0, rgb(th().divider).opacity(0.8)).into_any_element());
        let fill = bar_h * load / 100.0;
        el.push(abs_box(cx - 7.0, top_y + bar_h - fill, 14.0, fill, 4.0, rgb(heat(load / 100.0))).into_any_element());
        for (text, cy, c) in [(format!("{load:.0}%"), panel.1 + 11.0, th().fg), (label.to_string(), panel.1 + panel.3 - 11.0, th().dim)] {
            el.push(
                div()
                    .absolute()
                    .left(sp(cx - 22.0))
                    .top(sp(cy - 10.0))
                    .w(sp(44.0))
                    .h(sp(20.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(sp(13.0))
                    .font_weight(medium)
                    .text_color(rgb(c))
                    .child(text)
                    .into_any_element(),
            );
        }
    }
    el.push(text_run(14.0, 304.0, 8.0, vec![s("Variation:", 13.0, th().dim), s("0.210", 13.0, heat(0.02)), s("ms", 12.0, th().dim)]));
    el.push(text_run_right(14.0, 144.0, vec![s("Anim error:", 13.0, th().dim), s("0.31", 13.0, th().fg), s("ms", 12.0, th().dim)]));
    el.push(text_run_right(14.0, 304.0, vec![s("141.8", 13.0, th().fg), s("FPS", 12.0, th().dim), s("± 0.0 frames", 12.0, th().comment)]));
    // Title row, right to left: the present latency, how frames reach the screen and the API, spaced apart.
    el.push(
        h_flex()
            .absolute()
            .right(sp(14.0))
            .top(sp(10.0))
            .h(sp(24.0))
            .items_center()
            .gap(sp(16.0))
            .text_size(sp(13.0))
            .font_weight(FontWeight::MEDIUM)
            .child(div().text_color(rgb(th().fg)).child("Direct3D 12"))
            .child(div().text_color(rgb(th().dim)).child("Independent flip"))
            .child(
                h_flex()
                    .gap(sp(4.0))
                    .items_center()
                    .child(div().text_color(rgb(th().dim)).child("Present"))
                    .child(div().pl(sp(4.0)).text_color(rgb(th().fg)).child("4.80"))
                    .child(div().text_size(sp(12.0)).text_color(rgb(th().dim)).child("ms")),
            )
            .into_any_element(),
    );
    widget_shell(cfg, (w, h), "Frame pacing", None, el)
}

/// A name and a value in a coloured chip, as in the latency widget's header.
fn preview_chip(name: &'static str, value: &'static str, color: u32) -> Div {
    h_flex()
        .h(sp(22.0))
        .rounded(sp(6.0))
        .bg(rgb(color).opacity(0.22))
        .text_size(sp(13.0))
        .font_weight(FontWeight::MEDIUM)
        .child(div().px(sp(8.0)).flex().items_center().text_color(rgb(color)).child(name))
        .child(div().h_full().flex().items_center().px(sp(8.0)).rounded(sp(6.0)).bg(rgb(color).opacity(0.55)).child(value))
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
            .top(sp(11.0))
            .gap(sp(10.0))
            .child(preview_chip("RTX 4070 SUPER", "568.2", th().teal))
            .child(preview_chip("AMD Ryzen 7 3700X", "1666.7", th().orange))
            .into_any_element(),
    );
    let plot = (78.0, 54.0, w - 14.0 - 72.0, 238.0); // left, top, right, bottom
    let pw = plot.2 - plot.0;
    let ph = plot.3 - plot.1;
    let top = 3.0;
    el.push(abs_box(plot.0, plot.1, pw, ph, 6.0, rgb(th().section).opacity(0.5 * cfg.opacity)).into_any_element());
    let y = |v: f32| plot.3 - v / top * ph;
    for frac in [0.25f32, 0.5, 0.75, 1.0] {
        let v = top * frac;
        el.push(abs_box(plot.0, y(v), pw, 1.0, 0.0, rgb(th().divider).opacity(0.45)).into_any_element());
        el.push(abs_right(w - (plot.0 - 8.0), y(v), format!("{v:.1} ms"), 12.0, medium, rgb(th().comment), 18.0).into_any_element());
        el.push(abs_text(plot.2 + 8.0, y(v), format!("{:.0} fps", 1000.0 / v), 12.0, medium, rgb(th().comment), 18.0).into_any_element());
    }
    // The GPU busy time is shaded; the GPU and CPU one-second levels are bold (their fps is in the chips).
    // Colours as in game: GPU teal and CPU orange as in the stats panel, the stages blue, magenta, green
    // and yellow.
    let busy = [(wave(100, 1.76, 0.2, 4.0), th().teal)];
    el.push(lines_canvas(plot.0, plot.1, pw, ph, vec![(busy[0].0.clone(), busy[0].1, 0.0)], top, 0.28));
    let series = vec![
        (wave(100, 0.25, 0.03, 1.0), th().blue, 0.9),
        (wave(100, 0.24, 0.03, 2.0), th().magenta, 0.9),
        (wave(100, 1.39, 0.15, 5.0), th().yellow, 0.9),
        (wave(100, 1.76, 0.2, 4.0), th().teal, 0.95),
        (wave(100, 0.6, 0.05, 3.0), th().orange, 0.95),
    ];
    el.push(lines_canvas(plot.0, plot.1, pw, ph, series, top, 0.0));
    for (v, color) in [(1.76f32, th().teal), (0.6, th().orange)] {
        el.push(abs_box(plot.0, y(v) - 1.5, pw, 3.0, 1.5, rgb(color).opacity(0.95)).into_any_element());
    }
    // The verdict on the right of the header row.
    el.push(
        div()
            .absolute()
            .right(sp(14.0))
            .top(sp(11.0))
            .h(sp(22.0))
            .px(sp(8.0))
            .flex()
            .items_center()
            .rounded(sp(6.0))
            .bg(rgb(th().teal).opacity(0.3))
            .text_size(sp(13.0))
            .font_weight(medium)
            .text_color(rgb(th().teal))
            .child("GPU bound")
            .into_any_element(),
    );
    // The numbers under the graph, in the colours of the lines.
    el.push(abs_box(14.0, 252.0, w - 28.0, 1.0, 0.0, rgb(th().divider)).into_any_element());
    let cw = (w - 28.0) / 3.0;
    let cells = [
        ("Simulation", th().blue, "0.25"),
        ("Render submit", th().magenta, "0.24"),
        ("Present", th().green, "0.11"),
        ("Scanout", th().yellow, "1.39"),
        ("GPU busy", th().teal, "1.76"),
        ("CPU busy", th().orange, "0.60"),
        ("Total frame", th().fg, "1.91"),
        ("Input age", th().fg, "1.70"),
        ("Frame interval", th().fg, "7.268"),
    ];
    for (i, (name, color, v)) in cells.into_iter().enumerate() {
        let (x0, cy) = (14.0 + (i % 3) as f32 * cw, 272.0 + (i / 3) as f32 * 24.0);
        el.push(abs_text(x0, cy, name, 13.0, medium, rgb(color), 20.0).into_any_element());
        el.push(text_run_right(w - (x0 + cw - 10.0), cy, vec![(v.to_string(), 13.0, th().fg), ("ms".to_string(), 12.0, th().dim)]));
    }
    // The latency's parts as plain segments, as in game.
    let parts = [("Simulation", th().blue, 0.25f32), ("Render submit", th().magenta, 0.24), ("Present", th().green, 0.11), ("Scanout", th().yellow, 1.39)];
    let sum: f32 = parts.iter().map(|p| p.2).sum();
    let room = w - 28.0 - 2.0 * (parts.len() as f32 - 1.0);
    let mut bx = 14.0;
    for (_, color, v) in parts {
        let bw = v / sum * room;
        el.push(abs_box(bx, 332.0, bw, 26.0, 4.0, rgb(color)).into_any_element());
        bx += bw + 2.0;
    }
    widget_shell(cfg, (w, h), "", None, el)
}

/// Like `text_run`, but ending `right` from the widget's right edge.
fn text_run_right(right: f32, cy: f32, pieces: Vec<(String, f32, u32)>) -> gpui::AnyElement {
    h_flex()
        .absolute()
        .right(sp(right))
        .top(sp(cy - 12.0))
        .h(sp(24.0))
        .items_center()
        .gap(sp(4.0))
        .children(pieces.into_iter().map(|(s, size, c)| {
            div().text_size(sp(size)).font_weight(FontWeight::MEDIUM).text_color(rgb(c)).child(s)
        }))
        .into_any_element()
}

/// The Bar style as drawn in game (see `draw_bar` in src/main.rs), with sample data.
/// `notch`: None for the floating Bar, else whether the notch is on the bottom edge.
fn preview_bar(cfg: &Config, notch: Option<bool>) -> Div {
    let opacity = cfg.opacity.clamp(OPACITY_RANGE.0, OPACITY_RANGE.1);
    // A label|value chip as the Bar draws it (`BarKind::Split` in src/main.rs): the label on a
    // tinted half, the value on a quieter one; `strength` deepens both (a limit).
    let chip = |label: &'static str, value: &'static str, c: u32, vc: u32, strength: f32| {
        let half = |t: &'static str, color: u32, size: f32, a: f32| {
            div().h_full().flex().items_center().px(sp(6.0)).text_size(sp(size)).font_weight(FontWeight::MEDIUM).text_color(rgb(color)).bg(rgb(c).opacity(a)).child(t)
        };
        h_flex()
            .flex_none()
            .h(sp(22.0))
            .rounded(sp(4.0))
            .overflow_hidden()
            .whitespace_nowrap()
            // A limit fills the value half to the label half's tint: one block, nothing else changes.
            .child(half(label, c, 14.0, 0.32))
            .child({
                // The unit a step quieter than its number, a little apart (as `split_unit` in main.rs).
                let (n, u, gap) = match value.strip_suffix('%') {
                    Some(n) => (n, "%", 1.0),
                    None => value.rsplit_once(' ').map_or((value, "", 0.0), |(n, u)| (n, u, 3.0)),
                };
                half(n, vc, 14.0, 0.16 + 0.16 * strength).child(div().ml(sp(gap)).text_color(rgb(vc).opacity(0.75)).child(u))
            })
            .into_any_element()
    };
    let badge = |t: &'static str, c: u32| {
        div().flex_none().h(sp(22.0)).flex().items_center().px(sp(6.0)).rounded(sp(4.0)).text_size(sp(14.0)).font_weight(FontWeight::MEDIUM).text_color(rgb(c)).bg(rgb(c).opacity(0.22)).child(t).into_any_element()
    };
    let limit = if cfg.show_verdict { 1.0 } else { 0.0 };
    let mut row = h_flex().h(sp(BAR_HEIGHT)).px(sp(BAR_PAD)).gap(sp(BAR_SEP)).items_center();
    for group in cfg.bar_groups() {
        row = match group {
            BarGroup::Api => row.child(badge("DX12", th().blue)),
            BarGroup::FrameGen => row.child(chip("DLSS", "142", th().green, th().fg, 0.0)),
            BarGroup::Fps => row.child(chip("FPS", "71", th().green, th().fg, 0.0)),
            BarGroup::Frame => row.child(chip("FT", "7.0 ms", th().yellow, th().fg, 0.0)),
            BarGroup::Lows => row.child(chip("LOW", "98 / 61", th().yellow, th().fg, 0.0)),
            BarGroup::Gpu => row.child(chip("GPU", "87%", th().teal, th().fg, 0.0)),
            BarGroup::Cpu => row.child(chip("CPU", "64%", th().orange, th().fg, limit)),
            BarGroup::Vram => row.child(chip("VRAM", if cfg.bar_vram_system { "7.9 GB" } else { "4.1 GB" }, th().blue, th().fg, 0.0)),
            BarGroup::Ram => row.child(chip("RAM", if cfg.bar_ram_system { "14.2 GB" } else { "9.8 GB" }, th().magenta, th().fg, 0.0)),
            BarGroup::Latency => row.child(chip("LAT", "12 ms", th().accent, th().fg, 0.0)),
        };
    }
    // A notch is stuck to its edge: only the other two corners are round.
    let row = match notch {
        Some(false) => row.rounded_b(sp(BAR_RADIUS)).pb(sp(2.0)),
        Some(true) => row.rounded_t(sp(BAR_RADIUS)).pt(sp(2.0)),
        None => row.rounded(sp(BAR_RADIUS)),
    };
    row.bg(rgb(th().panel).opacity(opacity))
        .shadow_lg()
        .font_family("Maple Mono NF")
}

/// Kasumi's icon in the current theme's colours, drawn as SVG.
fn app_icon() -> std::sync::Arc<gpui::Image> {
    static ICON: std::sync::Mutex<Option<((u32, u32), std::sync::Arc<gpui::Image>)>> = std::sync::Mutex::new(None);
    let key = crate::icon::colors();
    let mut slot = ICON.lock().unwrap();
    match &*slot {
        Some((k, image)) if *k == key => image.clone(),
        _ => {
            let image = std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Svg, crate::icon::svg().into_bytes()));
            *slot = Some((key, image.clone()));
            image
        }
    }
}

/// Tells the shell what to call this window's app: "Kasumi", not the file name, in the taskbar's menu.
/// Windows reads it from these window properties, and from a string in the exe (resource 101).
fn name_window_for_shell(hwnd: windows::Win32::Foundation::HWND) {
    use windows::core::GUID;
    use windows::Win32::Foundation::PROPERTYKEY;
    use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
    use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
    const APP_USER_MODEL: GUID = GUID::from_u128(0x9F4C2855_9F79_4B39_A8D0_E1D42DE1D5F3);
    let key = |pid: u32| PROPERTYKEY { fmtid: APP_USER_MODEL, pid };
    let Ok(exe) = std::env::current_exe() else { return };
    let exe = exe.display().to_string();
    unsafe {
        let Ok(store) = SHGetPropertyStoreForWindow::<IPropertyStore>(hwnd) else { return };
        for (pid, value) in [
            (2, format!("\"{exe}\" --settings")),
            (3, format!("{exe},0")),
            (4, format!("@{exe},-101")),
            (5, "Kasumi.Settings".to_string()),
        ] {
            let _ = store.SetValue(&key(pid), &PROPVARIANT::from(value.as_str()));
        }
        let _ = store.Commit();
    }
}

/// Gives the settings window (title bar and taskbar) the icon in the current theme's colours.
fn apply_window_icon() {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        DestroyIcon, GetSystemMetrics, SendMessageW, ICON_BIG, ICON_SMALL, SM_CXICON, SM_CXSMICON, WM_SETICON,
    };
    let Some(hwnd) = settings_hwnd() else { return };
    static NAMED: std::sync::Once = std::sync::Once::new();
    NAMED.call_once(|| name_window_for_shell(hwnd));
    unsafe {
        for (kind, metric) in [(ICON_SMALL, SM_CXSMICON), (ICON_BIG, SM_CXICON)] {
            if let Some(icon) = crate::icon::hicon(GetSystemMetrics(metric)) {
                let old = SendMessageW(hwnd, WM_SETICON, Some(WPARAM(kind as usize)), Some(LPARAM(icon.0 as isize)));
                if old.0 != 0 {
                    let _ = DestroyIcon(windows::Win32::UI::WindowsAndMessaging::HICON(old.0 as _));
                }
            }
        }
    }
}

/// One caption button. Windows runs the click itself through the control area.
fn caption_button(id: &'static str, name: &'static str, area: WindowControlArea, close: bool, width: f32) -> impl IntoElement {
    let glyph = 16.0;
    div()
        .id(id)
        .debug_selector(move || id.to_string())
        .group(id)
        .flex_none()
        .w(px(width))
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .window_control_area(area)
        .when(close, |d| d.hover(|s| s.bg(rgb(CLOSE_HOVER))))
        .when(!close, |d| d.hover(|s| s.bg(rgb(th().surface))))
        .child(icon(name, glyph, th().muted).group_hover(id, move |s| s.text_color(rgb(if close { WHITE } else { th().text }))))
}

/// The title bar: the name is the drag area, caption buttons on the right. The drag area never
/// overlaps the buttons, because GPUI uses the first control area hit.
fn title_bar(extra: impl IntoElement) -> Div {
    let cap_w = 46.0;
    let logo_px = 20.0;
    h_flex()
        .debug_selector(|| "titlebar".to_string())
        .flex_none()
        .w_full()
        .h(px(TITLEBAR_H))
        .bg(rgb(th().bg_deep))
        .border_b_1()
        .border_color(rgb(th().line_soft))
        .child(
            h_flex()
                .id("title-drag")
                .debug_selector(|| "title-drag".to_string())
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .overflow_hidden()
                .px(px(16.0))
                .items_center()
                .window_control_area(WindowControlArea::Drag)
                .gap(px(10.0))
                .child(
                    div()
                        .debug_selector(|| "title-logo".to_string())
                        .flex_none()
                        .size(px(logo_px))
                        .rounded(px(4.0))
                        .overflow_hidden()
                        .child(
                            gpui::img(app_icon())
                                .flex_none()
                                .size(px(logo_px))
                                .object_fit(gpui::ObjectFit::Contain),
                        ),
                )
                .child(div().debug_selector(|| "title-name".to_string()).flex_none().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(th().text)).child("Kasumi"))
                .child(
                    div()
                        .debug_selector(|| "title-version".to_string())
                        .flex_none()
                        .text_size(px(12.0))
                        .text_color(rgb(th().faint))
                        .child(concat!(env!("CARGO_PKG_VERSION_MAJOR"), ".", env!("CARGO_PKG_VERSION_MINOR"), " alpha")),
            ),
        )
        .child(extra)
        .child(caption_button("caption-min", "minimize", WindowControlArea::Min, false, cap_w))
        .child(caption_button("caption-close", "close", WindowControlArea::Close, true, cap_w))
}

impl Settings {
    /// The stage: a mock game screen with every shown part at its spot, drawn with sample data. Drag a
    /// part to move it; it snaps to the nearest of the nine spots when dropped.
    fn stage(&mut self, stage_w: f32, stage_h: f32, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let cfg = self.cfg.clone();
        // A 16:9 screen as large as fits under the top bar, centred in the rest.
        let avail_w = (stage_w - 2.0 * STAGE_MARGIN).max(100.0);
        let avail_h = (stage_h - STAGE_BAR_H - STAGE_MARGIN).max(100.0);
        let k = (avail_w / SCREEN.0).min(avail_h / SCREEN.1);
        let (sw, sh) = (SCREEN.0 * k, SCREEN.1 * k);
        // Stage coordinates; the stage starts under the title bar in the window.
        let (sl, st) = ((stage_w - sw) / 2.0, STAGE_BAR_H + (avail_h - sh) / 2.0);
        self.screen = ScreenRect { left: sl, top: TITLEBAR_H + st, k, w: SCREEN.0, h: SCREEN.1 };
        let screen = self.screen;

        // The selected part last, so it is drawn on top.
        let mut order: Vec<Part> = Part::ALL.into_iter().filter(|&p| p != self.selected).collect();
        order.push(self.selected);
        let mut parts: Vec<gpui::AnyElement> = Vec::new();
        let make_preview = |part: Part| {
            with_preview_scale(k, || match part {
                Part::Panel => match cfg.style {
                    PanelStyle::Card => preview_panel(&cfg),
                    PanelStyle::Bar => preview_bar(&cfg, cfg.notched().then_some(cfg.notch_bottom)),
                },
                Part::Pacing => preview_pacing(&cfg),
                Part::Latency => preview_latency(&cfg),
            })
        };
        // The frame that follows a widget's shape: a notch is flush with its edge of the screen, so
        // its frame has no edge there and only the other two corners are round.
        let frame_for = |part: Part, color: gpui::Hsla| {
            let notch = part == Part::Panel && cfg.notched();
            let frame = div().absolute().left(px(-3.0)).right(px(-3.0)).border_color(color);
            if notch && cfg.notch_bottom {
                frame.top(px(-3.0)).bottom_0().rounded_t(px(BAR_RADIUS * k + 3.0)).border_l_2().border_r_2().border_t_2()
            } else if notch {
                frame.top_0().bottom(px(-3.0)).rounded_b(px(BAR_RADIUS * k + 3.0)).border_l_2().border_r_2().border_b_2()
            } else {
                frame.top(px(-3.0)).bottom(px(-3.0)).rounded(px(BAR_RADIUS * k + 3.0)).border_2()
            }
        };
        // Switched-off widgets stay on the stage, faded, so they can still be clicked and placed.
        for part in order {
            let dragged = self.drag.as_ref().filter(|d| d.part == part);
            if let Some(d) = dragged {
                // Where it will land.
                let origin = (d.at.0 - d.grab.0, d.at.1 - d.grab.1);
                let mut landing = cfg.clone();
                part.set_spot(&mut landing, screen.nearest_spot(part, &cfg, origin));
                let (lx, ly) = screen.part_origin(part, &landing);
                // The widget itself, drawn again, so the outline is exactly as big as it is.
                parts.push(
                    div()
                        .absolute()
                        .left(px(lx))
                        .top(px(ly - TITLEBAR_H))
                        .child(div().opacity(0.3).child(make_preview(part)))
                        .child(frame_for(part, rgb(th().accent).opacity(0.7).into()))
                        .into_any_element(),
                );
            }
            let (ox, oy) = match dragged {
                Some(d) => (d.at.0 - d.grab.0, d.at.1 - d.grab.1),
                None => screen.part_origin(part, &cfg),
            };
            let preview = make_preview(part);
            let selected = self.page == Page::Widgets && self.selected == part;
            let frame = frame_for(part, if selected { rgb(th().accent).into() } else { rgb(th().accent).opacity(0.0).into() });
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
                    .child(frame)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this: &mut Settings, ev: &MouseDownEvent, _, cx| {
                            let o = this.screen.part_origin(part, &this.cfg);
                            let at = (ev.position.x.as_f32(), ev.position.y.as_f32());
                            this.selected = part;
                            this.set_page(Page::Widgets);
                            if part == Part::Panel && this.open != Some(part) {
                                this.toggle_card(part);
                            }
                            this.drag = Some(Drag { part, grab: (at.0 - o.0, at.1 - o.1), at });
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .into_any_element(),
            );
        }

        // The game screen: a dark rounded outline on a faint dot grid.
        let backdrop = div()
            .absolute()
            .left(px(sl))
            .top(px(st))
            .w(px(sw))
            .h(px(sh))
            .rounded(px(10.0))
            .bg(rgb(th().bg_deep));

        let pill = self.overlay_pill(false, cx);
        let game = self.game_button(cx);
        let status = self.status_chips();
        div()
            .id("stage")
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .relative()
            .overflow_hidden()
            .bg(rgb(th().bg))
            .child(dot_grid())
            .child(backdrop)
            .children(parts)
            .on_mouse_move(cx.listener(|this: &mut Settings, ev: &MouseMoveEvent, _, cx| {
                if let Some(d) = &mut this.drag {
                    d.at = (ev.position.x.as_f32(), ev.position.y.as_f32());
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this: &mut Settings, _: &MouseUpEvent, _, cx| this.drop_drag(cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this: &mut Settings, _: &MouseUpEvent, _, cx| this.drop_drag(cx)))
            // The top bar: the overlay switch on the right, over the screen's right edge and level
            // with the tabs in the column.
            .child(
                h_flex()
                    .absolute()
                    .top_0()
                    .left(px(sl))
                    .right(px(sl))
                    .h(px(STAGE_BAR_H))
                    .pt(px(12.0))
                    .pb(px(4.0))
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(game)
                    .child(status)
                    .child(div().flex_1())
                    .child(pill),
            )
    }

    /// The overlay's on/off switch, the same as the show/hide hotkey: green while the overlay
    /// shows, red while it is off. It sits in the preview's footer, or at the top of
    /// the column when the preview is closed (`wide` then stretches it across).
    fn overlay_pill(&self, wide: bool, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let enabled = self.cfg.enabled;
        // Green while the overlay shows, red while it is off.
        let tone = if enabled { th().green } else { th().red };
        let label = if enabled { "Overlay on" } else { "Overlay off" };
        let base = h_flex()
            .id("overlay-power")
            .debug_selector(|| "overlay-power".to_string())
            .flex_none()
            .items_center()
            .rounded(px(RADIUS))
            .cursor_pointer()
            .on_click(cx.listener(|this: &mut Settings, _: &ClickEvent, _, cx| {
                this.cfg.enabled = !this.cfg.enabled;
                this.save();
                cx.notify();
            }));
        if wide {
            // Compact, at the top of the column: a card like the widget rows.
            base.w_full()
                .px(px(12.0))
                .py(px(8.0))
                .gap(px(10.0))
                .bg(rgb(tone).opacity(0.08))
                .hover(move |s| s.bg(rgb(tone).opacity(0.14)))
                .child(chip("power", tone))
                .child(div().flex_1().min_w(px(0.0)).text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(th().text)).child(label))
                .child(switch_in("enabled", 0, enabled, th().green, self.switch_moving("enabled", 0, enabled)))
        } else {
            // In the preview's top bar: a slim pill.
            base.h(px(28.0))
                .pl(px(10.0))
                .pr(px(4.0))
                .gap(px(7.0))
                .bg(rgb(tone).opacity(0.13))
                .hover(move |s| s.bg(rgb(tone).opacity(0.2)))
                .child(icon("power", 14.0, tone))
                .child(div().text_size(px(12.0)).font_weight(FontWeight::MEDIUM).text_color(rgb(tone)).child(label))
                .child(switch_in("enabled", 0, enabled, th().green, self.switch_moving("enabled", 0, enabled)))
        }
    }

    /// Opens a widget card, or closes it if it is open; the one open before closes.
    fn toggle_card(&mut self, part: Part) {
        let next = if self.open == Some(part) { None } else { Some(part) };
        for (i, p) in Part::ALL.into_iter().enumerate() {
            if (self.open == Some(p)) != (next == Some(p)) {
                self.card_anim[i] += 1;
            }
        }
        self.open = next;
        // The style pill sits on the current style when the card reopens, rather than replaying its last slide.
        self.style_slide_from = style_option(&self.cfg);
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

/// The settings window's handle. It is the active window when the user is using it; otherwise it is
/// found among this thread's windows by its title.
fn settings_hwnd() -> Option<windows::Win32::Foundation::HWND> {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
    use windows::Win32::UI::WindowsAndMessaging::{EnumThreadWindows, GetWindowTextW};
    unsafe {
        let active = GetActiveWindow();
        if !active.0.is_null() {
            return Some(active);
        }
        unsafe extern "system" fn each(hwnd: HWND, found: LPARAM) -> BOOL {
            let mut title = [0u16; 16];
            let n = unsafe { GetWindowTextW(hwnd, &mut title) } as usize;
            if String::from_utf16_lossy(&title[..n]) == "Kasumi" {
                unsafe { *(found.0 as *mut isize) = hwnd.0 as isize };
                return BOOL(0);
            }
            BOOL(1)
        }
        let mut found: isize = 0;
        let _ = EnumThreadWindows(GetCurrentThreadId(), Some(each), LPARAM(&mut found as *mut isize as isize));
        (found != 0).then(|| HWND(found as *mut _))
    }
}

/// Where a window size sliding from `from` to `to` (logical pixels) since `began` is now, and
/// whether the slide is over. Eases in and out.
fn slide_at(began: std::time::Instant, from: f32, to: f32) -> (f32, bool) {
    let t = (began.elapsed().as_secs_f32() / SLIDE.as_secs_f32()).min(1.0);
    let eased = if t < 0.5 { 4.0 * t * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(3) / 2.0 };
    (from + (to - from) * eased, t >= 1.0)
}

/// Where the settings window was last left (its top-left, physical pixels), next to the config.
fn position_path() -> std::path::PathBuf {
    Config::path().with_file_name("window.pos")
}

/// Writes the window's position when it changed, so the next start opens where it was left.
fn save_window_position() {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsIconic, IsWindowVisible};
    static LAST: std::sync::Mutex<Option<(i32, i32)>> = std::sync::Mutex::new(None);
    unsafe {
        let Some(hwnd) = settings_hwnd() else { return };
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return;
        }
        let mut r = RECT::default();
        if GetWindowRect(hwnd, &mut r).is_err() {
            return;
        }
        let at = (r.left, r.top);
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if *last != Some(at) {
            *last = Some(at);
            let _ = std::fs::write(position_path(), format!("{},{}", at.0, at.1));
        }
    }
}

/// Moves the window to where it was left, if that is still on a screen. Keeps its size.
fn restore_window_position() {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTONULL};
    use windows::Win32::UI::WindowsAndMessaging::{SetWindowPos, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER};
    let Ok(text) = std::fs::read_to_string(position_path()) else { return };
    let Some((x, y)) = text.split_once(',').and_then(|(x, y)| Some((x.trim().parse::<i32>().ok()?, y.trim().parse::<i32>().ok()?))) else {
        return;
    };
    unsafe {
        let Some(hwnd) = settings_hwnd() else { return };
        // The title bar must land on a screen, or the window could not be grabbed.
        if MonitorFromPoint(POINT { x: x + 200, y: y + 20 }, MONITOR_DEFAULTTONULL).is_invalid() {
            return;
        }
        resizing(|| {
            let _ = SetWindowPos(hwnd, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        });
    }
}

/// The name of the event that is set while the settings window waits for a new hotkey, so the overlay
/// doesn't act on the keys being recorded (see `set_recording_hotkey`).
pub const RECORDING_EVENT: windows::core::PCWSTR = windows::core::w!("Local\\Kasumi.Hotkey.Recording");

/// Tells the overlay whether a hotkey is being recorded. Elsewhere in the settings window the hotkeys keep working.
fn set_recording_hotkey(on: bool) {
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows::Win32::System::Threading::{CreateEventW, ResetEvent, SetEvent};
    static LAST: AtomicBool = AtomicBool::new(false);
    static EVENT: std::sync::OnceLock<isize> = std::sync::OnceLock::new();
    if LAST.swap(on, Ordering::Relaxed) == on {
        return;
    }
    let handle = *EVENT.get_or_init(|| unsafe { CreateEventW(None, true, false, RECORDING_EVENT).map_or(0, |h| h.0 as isize) });
    if handle == 0 {
        return;
    }
    let h = windows::Win32::Foundation::HANDLE(handle as *mut core::ffi::c_void);
    unsafe {
        let _ = if on { SetEvent(h) } else { ResetEvent(h) };
    }
}

/// Hides the settings window instead of closing it: the process stays, so opening it again from the
/// tray is instant and it comes back where it was.
fn hide_window() {
    use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
    save_window_position();
    if let Some(hwnd) = settings_hwnd() {
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

/// Resizes the settings window so its client area is `width` physical pixels wide, keeping its left
/// edge (where the settings column sits) in place.
fn fit_window(width: i32) {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{RedrawWindow, RDW_INVALIDATE, RDW_UPDATENOW};
    use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, GetWindowRect, SetWindowPos, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER};
    unsafe {
        let Some(hwnd) = settings_hwnd() else { return };
        let (mut win, mut client) = (RECT::default(), RECT::default());
        if GetWindowRect(hwnd, &mut win).is_err() || GetClientRect(hwnd, &mut client).is_err() {
            return;
        }
        if windows::Win32::UI::WindowsAndMessaging::IsIconic(hwnd).as_bool() {
            return;
        }
        // The window rectangle includes invisible borders around the client area.
        let outer = (win.right - win.left) - client.right + width;
        resizing(|| {
            let _ = SetWindowPos(hwnd, None, 0, 0, outer, win.bottom - win.top, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
        });
        // Draw the new size now: GPUI paints inside WM_PAINT, so Windows gets a frame at the new size
        // before it shows the window at it, instead of stretching the last one for a frame.
        let _ = RedrawWindow(Some(hwnd), None, None, RDW_INVALIDATE | RDW_UPDATENOW);
    }
}


/// Before the window widens to `width` client pixels: moves it left, once, if its right edge would
/// end up past the screen's work area. Moving it at every step of the slide would twitch the column.
fn make_room(width: i32) {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
    use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, GetWindowRect, IsIconic, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos};
    unsafe {
        let Some(hwnd) = settings_hwnd() else { return };
        let (mut win, mut client) = (RECT::default(), RECT::default());
        if IsIconic(hwnd).as_bool() || GetWindowRect(hwnd, &mut win).is_err() || GetClientRect(hwnd, &mut client).is_err() {
            return;
        }
        let outer = (win.right - win.left) - client.right + width;
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info).as_bool() {
            return;
        }
        let left = win.left.min(info.rcWork.right - outer).max(info.rcWork.left);
        if left != win.left {
            let _ = SetWindowPos(hwnd, None, left, win.top, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
}

/// Set while Kasumi itself resizes the settings window: any other change of its size (a snap, a
/// maximise, Windows' own resize handling) is refused, since the window's size follows its content.
static RESIZING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Runs `f`, which resizes the settings window, with the size rules letting it through.
fn resizing(f: impl FnOnce()) {
    RESIZING.store(true, std::sync::atomic::Ordering::Relaxed);
    f();
    RESIZING.store(false, std::sync::atomic::Ordering::Relaxed);
}

/// Hooks the settings window's messages for its size rules (see `size_rules`) and takes away its
/// maximise box. True once done.
fn install_size_rules() -> bool {
    use windows::Win32::UI::Shell::SetWindowSubclass;
    use windows::Win32::UI::WindowsAndMessaging::{GWL_STYLE, GetWindowLongPtrW, SetWindowLongPtrW, WS_MAXIMIZEBOX};
    let Some(hwnd) = settings_hwnd() else { return false };
    unsafe {
        // Without it, double-clicking the title bar, Win+Up and dragging to the top don't maximise.
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        SetWindowLongPtrW(hwnd, GWL_STYLE, style & !(WS_MAXIMIZEBOX.0 as isize));
        SetWindowSubclass(hwnd, Some(size_rules), 1, 0).as_bool()
    }
}

/// The settings window's size rules, on top of GPUI's own handling: its size is Kasumi's to set.
/// Its edges and corners are not resize handles, it never maximises, and a size change from
/// anywhere else (snapping it to a side of the screen, say) is refused; moving it still works.
unsafe extern "system" fn size_rules(
    hwnd: windows::Win32::Foundation::HWND,
    msg: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
    _id: usize,
    _data: usize,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::Foundation::{LRESULT, RECT};
    use windows::Win32::UI::Shell::DefSubclassProc;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowRect, HTBORDER, HTBOTTOMRIGHT, HTLEFT, IsIconic, SC_MAXIMIZE, SET_WINDOW_POS_FLAGS, SWP_NOSIZE, WINDOWPOS,
        WM_NCHITTEST, WM_SYSCHAR, WM_SYSCOMMAND, WM_WINDOWPOSCHANGING,
    };
    // Set by Windows while the window is minimised, maximised or restored.
    const SWP_STATECHANGED: SET_WINDOW_POS_FLAGS = SET_WINDOW_POS_FLAGS(0x8000);
    match msg {
        WM_SYSCOMMAND if (wparam.0 & 0xfff0) as u32 == SC_MAXIMIZE => return LRESULT(0),
        // Alt plus a letter would make Windows beep: the window has no menu for it to open. Alt+Space still opens the window menu.
        WM_SYSCHAR if wparam.0 != 0x20 => return LRESULT(0),
        WM_WINDOWPOSCHANGING if lparam.0 != 0 && !RESIZING.load(std::sync::atomic::Ordering::Relaxed) => {
            let pos = unsafe { &mut *(lparam.0 as *mut WINDOWPOS) };
            // Minimising and restoring change the size on their own terms.
            let mut now = RECT::default();
            if !pos.flags.contains(SWP_NOSIZE)
                && !pos.flags.contains(SWP_STATECHANGED)
                && !unsafe { IsIconic(hwnd) }.as_bool()
                && unsafe { GetWindowRect(hwnd, &mut now) }.is_ok()
                && (pos.cx != now.right - now.left || pos.cy != now.bottom - now.top)
            {
                pos.flags |= SWP_NOSIZE;
            }
        }
        _ => {}
    }
    let result = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
    match msg {
        WM_NCHITTEST if (HTLEFT as isize..=HTBOTTOMRIGHT as isize).contains(&result.0) => LRESULT(HTBORDER as isize),
        _ => result,
    }
}

/// Resizes the settings window so its client area is `height` physical pixels tall, keeping its top
/// edge in place and never reaching past the bottom of the screen's work area.
fn fit_height(height: i32) {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, RDW_INVALIDATE, RDW_UPDATENOW, RedrawWindow};
    use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, GetWindowRect, IsIconic, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SetWindowPos};
    unsafe {
        let Some(hwnd) = settings_hwnd() else { return };
        let (mut win, mut client) = (RECT::default(), RECT::default());
        if GetWindowRect(hwnd, &mut win).is_err() || GetClientRect(hwnd, &mut client).is_err() {
            return;
        }
        if IsIconic(hwnd).as_bool() {
            return;
        }
        let mut outer = (win.bottom - win.top) - client.bottom + height;
        let mut top = win.top;
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info).as_bool() {
            // Never taller than the work area; near its bottom edge the window moves up to make room
            // instead of being squashed (or ending up with no height at all).
            outer = outer.min(info.rcWork.bottom - info.rcWork.top);
            top = top.min(info.rcWork.bottom - outer).max(info.rcWork.top);
        }
        let moved = if top == win.top { SWP_NOMOVE } else { Default::default() };
        resizing(|| {
            let _ = SetWindowPos(hwnd, None, win.left, top, win.right - win.left, outer, moved | SWP_NOZORDER | SWP_NOACTIVATE);
        });
        let _ = RedrawWindow(Some(hwnd), None, None, RDW_INVALIDATE | RDW_UPDATENOW);
    }
}
/// How long the stage takes to slide in or out.
const SLIDE: Duration = Duration::from_millis(260);

/// A pill switch in `color`. Flipped, the knob slides across and the track's colour fades in or
/// out. The overlay's own switch (`id` "enabled") is red while off and carries a check while on.
/// A click passes through to the row around it, which toggles the setting; `id` and `n` tell the
/// switches apart.
fn switch_in(id: &'static str, n: usize, on: bool, color: u32, moving: bool) -> Div {
    const TRACK_W: f32 = 34.0;
    const KNOB: f32 = 14.0;
    const INSET: f32 = 3.0;
    let travel = TRACK_W - KNOB - 2.0 * INSET;
    let power = id == "enabled";
    let off_track = if power { rgb(th().red).opacity(0.3) } else { rgb(th().divider).opacity(1.0) };
    let off_knob = if power { th().red } else { th().muted };
    let key = |part: &str| gpui::ElementId::Name(format!("{id}-{n}-{part}-{on}").into());
    div()
        .relative()
        .flex_none()
        .w(px(TRACK_W))
        .h(px(20.0))
        .rounded_full()
        .bg(off_track)
        // The on colour, fading in or out over the off track.
        .child(div().absolute().inset_0().rounded_full().bg(rgb(color)).with_animation(
            key("track"),
            Animation::new(Duration::from_millis(if moving { 180 } else { 1 })).with_easing(ease_out_quint()),
            move |d, t| d.opacity(if !moving || t >= 1.0 { if on { 1.0 } else { 0.0 } } else if on { t } else { 1.0 - t }),
        ))
        .child(
            div()
                .absolute()
                .top(px(INSET))
                .size(px(KNOB))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(if on { th().bg_deep } else { off_knob }))
                .when(on && power, |d| d.child(icon("check", 10.0, color)))
                .with_animation(key("knob"), Animation::new(Duration::from_millis(if moving { 220 } else { 1 })).with_easing(ease_out_quint()), move |d, t| {
                    let k = if !moving || t >= 1.0 { if on { 1.0 } else { 0.0 } } else if on { t } else { 1.0 - t };
                    d.left(px(INSET + k * travel))
                }),
        )
}

/// Kasumi's icons: Lucide outline icons (ISC licence, assets/icons/LICENSE-LUCIDE.txt), built into
/// the program and served to GPUI as `icons/<name>.svg`.
struct Icons;

macro_rules! lucide {
    ($($name:literal),+ $(,)?) => {
        &[$((concat!("icons/", $name, ".svg"), include_bytes!(concat!("../assets/icons/", $name, ".svg")))),+]
    };
}

const ICON_FILES: &[(&str, &[u8])] = lucide![
    "layout-dashboard", "sliders-horizontal", "chart-line", "activity", "timer", "droplet", "palette",
    "keyboard", "monitor", "rotate-ccw", "panel-right-open", "panel-right-close", "power", "chevron-up",
    "chevron-down", "chevron-right", "check", "minus", "x", "grip-vertical", "gamepad-2", "pin", "square", "server", "package", "package-plus", "package-x", "package-open", "package-question-mark", "refresh-cw",
];

impl gpui::AssetSource for Icons {
    fn load(&self, path: &str) -> gpui::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        Ok(ICON_FILES.iter().find(|(p, _)| *p == path).map(|(_, bytes)| std::borrow::Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(ICON_FILES.iter().filter(|(p, _)| p.starts_with(path)).map(|(p, _)| SharedString::from(*p)).collect())
    }
}

/// The Lucide file for one of the window's icon names.
fn icon_path(name: &'static str) -> &'static str {
    match name {
        "dashboard" => "icons/layout-dashboard.svg",
        "tune" => "icons/sliders-horizontal.svg",
        "monitoring" => "icons/chart-line.svg",
        "show_chart" => "icons/activity.svg",
        "timer" => "icons/timer.svg",
        "opacity" => "icons/droplet.svg",
        "palette" => "icons/palette.svg",
        "keyboard" => "icons/keyboard.svg",
        "desktop_windows" => "icons/monitor.svg",
        "restart_alt" | "reset" => "icons/rotate-ccw.svg",
        "right_panel_open" => "icons/panel-right-open.svg",
        "right_panel_close" => "icons/panel-right-close.svg",
        "power" => "icons/power.svg",
        "chevron_up" => "icons/chevron-up.svg",
        "chevron_down" => "icons/chevron-down.svg",
        "chevron_right" => "icons/chevron-right.svg",
        "square" => "icons/square.svg",
        "check" => "icons/check.svg",
        "package" => "icons/package.svg",
        "package-plus" => "icons/package-plus.svg",
        "package-x" => "icons/package-x.svg",
        "package-open" => "icons/package-open.svg",
        "package-question" => "icons/package-question-mark.svg",
        "refresh" => "icons/refresh-cw.svg",
        "minimize" => "icons/minus.svg",
        "close" => "icons/x.svg",
        "grip" => "icons/grip-vertical.svg",
        "game" => "icons/gamepad-2.svg",
        "pin" => "icons/pin.svg",
        "server" => "icons/server.svg",
        _ => "icons/chart-line.svg",
    }
}

/// An outline icon, `size` px, in a theme colour.
fn icon(name: &'static str, size: f32, color: u32) -> gpui::Svg {
    gpui::svg().path(icon_path(name)).flex_none().size(px(size)).text_color(rgb(color))
}

/// A vertical scrollbar laid over its parent (which must be relative), bound to `handle`, shown only
/// while the pointer is over it, so it takes no room.
fn scrollbar_overlay(id: &'static str, handle: &gpui::ScrollHandle) -> Div {
    div().absolute().inset_0().child(
        gpui_component::scroll::Scrollbar::vertical(handle)
            .id(id)
            .viewport_from_layout()
            .mode(gpui_component::scroll::ScrollbarMode::Hover),
    )
}

/// A group of settings on the Settings page: a card with the group's icon and name over its rows.
fn group(title: &'static str, content: impl IntoElement) -> Div {
    let (symbol, color) = match title {
        "General" => ("tune", th().magenta),
        "Hotkeys" => ("keyboard", th().teal),
        _ => ("desktop_windows", th().blue),
    };
    v_flex()
        .px(px(12.0))
        .pt(px(10.0))
        .pb(px(8.0))
        .gap(px(8.0))
        .rounded(px(RADIUS))
        .bg(rgb(th().line_soft))
        .child(
            h_flex()
                .gap(px(10.0))
                .items_center()
                .child(chip(symbol, color))
                .child(div().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(th().text)).child(title)),
        )
        .child(content)
}

/// What dragging a Bar item in the order list carries.
#[derive(Clone)]
struct DragGroup(BarGroup);

/// What follows the pointer while an item is dragged.
struct DragChip(&'static str);

impl Render for DragChip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().px(px(12.0)).py(px(6.0)).rounded(px(6.0)).bg(rgb(th().primary)).text_color(rgb(th().on_primary)).text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).child(self.0)
    }
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        set_recording_hotkey(self.recording.is_some());
        // The update bar follows the download, which runs on another thread.
        if matches!(self.update_state, UpdateState::Installing | UpdateState::Restarting) {
            window.request_animation_frame();
        }
        // Keep drawing while a hover fade runs, one draw past its end so it settles on the final colour.
        if self.hovers.values().any(|h| h.since.elapsed() < Duration::from_millis(HOVER_MS + 40)) {
            window.request_animation_frame();
        }
        let viewport = window.viewport_size();
        // Compact: only the settings column, on the left, shows (the window is its width). A maximised window always
        // shows everything.
        if !self.size_rules {
            self.size_rules = install_size_rules();
        }
        let compact_view = self.cfg.compact && !self.sliding && !window.is_maximized();
        let show_stage = !compact_view;
        // The theme picker's tiles to a row: 2 in the column alone, 4 with the preview beside it.
        self.theme_cols = if compact_view { 2 } else { 4 };
        // The window is as tall as its page needs (up to the screen's work area): it ends where the
        // page's content does, plus its padding. With the preview it is at least as tall as the
        // preview needs, and with the theme picker open, as tall as the picker.
        if !self.sliding && !window.is_maximized() {
            let (top, content_h) = (self.page_top.get(), self.page_content_h.get());
            // The height read now was laid out in the last frame. Right after a tab switch that is
            // the old page's: keep it for that page and wait a frame, or the window would size to
            // the wrong page and jump back.
            let switched = self.measured_page != self.page as usize;
            if content_h > 0.0 {
                self.page_heights[self.measured_page] = content_h;
            }
            self.measured_page = self.page as usize;
            if top > 0.0 && content_h > 0.0 && !switched {
                let now = viewport.height.as_f32();
                // The page's 16 px padding above and below its content.
                // With the preview the window keeps the tallest page's height, so it stays put between
                // tabs; alone, the column fits each page.
                let tallest = if compact_view { content_h } else { self.page_heights.iter().copied().fold(content_h, f32::max) };
                let mut want = top + tallest + 32.0;
                if !compact_view {
                    want = want.max(FULL_MIN_H);
                }
                if self.theme_open {
                    want = want.max(TITLEBAR_H + 2.0 * MODAL_MARGIN + theme_modal_h(self.theme_cols));
                }
                let want = want.round();
                if (want - now).abs() > 1.0 && (want - self.fit_h).abs() > 0.5 {
                    self.fit_h = want;
                    let scale = window.scale_factor();
                    // A small change follows what drives it (a card sliding open) frame by frame; a
                    // jump (the picker opening, another tab) eases there. Outside the render: the
                    // window procedure runs inside the resize and needs the app free.
                    let jump = self.revealed && (want - now).abs() > 40.0;
                    let first = !self.revealed;
                    if first { crate::collector::startup_log("settings", "first render, revealing"); }
                    self.revealed = true;
                    apply_window_icon();
                    let first_w = (if compact_view { COMPACT_W } else { WINDOW_SIZE.0 } * scale).round() as i32;
                    self._fit = Some(cx.spawn_in(window, async move |_, cx| {
                        // A window that opened hidden has its saved width to take first.
                        if first {
                            restore_window_position();
                            fit_window(first_w);
                        }
                        if jump {
                            let began = std::time::Instant::now();
                            let mut last = i32::MIN;
                            loop {
                                cx.background_executor().timer(Duration::from_millis(4)).await;
                                let (h, over) = slide_at(began, now, want);
                                let px = (h * scale).round() as i32;
                                if px != last {
                                    last = px;
                                    fit_height(px);
                                }
                                if over {
                                    break;
                                }
                            }
                        } else {
                            fit_height((want * scale).round() as i32);
                        }
                        if first {
                            let _ = cx.update(|window, _| window.activate_window());
                        }
                    }));
                } else if !self.revealed {
                    self.revealed = true;
                    apply_window_icon();
                    let first_w = (if compact_view { COMPACT_W } else { WINDOW_SIZE.0 } * window.scale_factor()).round() as i32;
                    self._fit = Some(cx.spawn_in(window, async move |_, cx| {
                        restore_window_position();
                        fit_window(first_w);
                        let _ = cx.update(|window, _| window.activate_window());
                    }));
                }
            }
        } else if !self.revealed {
            // Maximised, or mid-slide: there is no height to fit, show it as it is.
            self.revealed = true;
            apply_window_icon();
            window.activate_window();
        }
        // At rest the stage fills the rest of the window; while sliding it keeps its full width,
        // pinned against the settings column, and the window's right edge cuts it off, so nothing in
        // it moves.
        let fill_w = (viewport.width.as_f32() - COMPACT_W).max(0.0);
        if show_stage && !self.sliding {
            self.stage_w = fill_w;
        }
        let stage_h = viewport.height.as_f32() - TITLEBAR_H - 1.0;
        let stage = show_stage.then(|| {
            let stage_w = if self.sliding { self.stage_w.max(fill_w) } else { fill_w };
            div()
                .relative()
                .flex_none()
                .w(px(fill_w))
                .bg(rgb(th().bg))
                .h_full()
                .overflow_hidden()
                .child(self.stage(stage_w, stage_h, cx).absolute().top_0().left_0().w(px(stage_w)))
        });
        let cfg = self.cfg.clone();

        // What closing the window does: quit Kasumi, or keep the overlay running from the tray.
        let quits = cfg.quits_on_close();
        let forced = false;

        // Presets: Card, Bar or Notch, in a dark sunken track. A raised accent pill slides to the
        // chosen one.
        let target = style_option(&cfg);
        let from = if self.style_slide_from == target { target } else { self.style_slide_from };
        let seg_x = |i: usize| STYLE_PAD + i as f32 * (STYLE_SEG_W + STYLE_GAP);
        let (from_x, to_x) = (seg_x(from), seg_x(target));
        let indicator = div()
            .absolute()
            .top(px(STYLE_PAD))
            .h(px(STYLE_H - 2.0 * STYLE_PAD))
            .w(px(STYLE_SEG_W))
            .rounded(px(6.0))
            .bg(rgb(th().primary))
            .shadow_sm()
            .with_animation(
                ("style-indicator", target),
                Animation::new(Duration::from_millis(220)).with_easing(ease_out_quint()),
                move |d, t| d.left(px(from_x + (to_x - from_x) * t)),
            );
        let style_pill = |i: usize, label: &'static str, symbol: &'static str, active: bool, style: PanelStyle, notch: bool| {
            div()
                .id(("style", i))
                .flex_1()
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .rounded(px(6.0))
                .cursor_pointer()
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)

                .text_color(rgb(if active { th().on_primary } else { th().text_2 }))
                .when(!active, |d| d.hover(|s| s.text_color(rgb(th().text))))
                .child(style_glyph(symbol, if active { th().on_primary } else { th().muted }))
                .child(label)
                .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                    this.style_slide_from = style_option(&this.cfg);
                    this.cfg.style = style;
                    this.cfg.bar_notch = notch;
                    this.selected = Part::Panel;
                    this.save();
                    cx.notify();
                }))
        };
        let presets = div()
            .relative()
            .w_full()
            .h(px(STYLE_H))
            .rounded(px(RADIUS))
            .bg(rgb(th().bg_deep))
            .child(indicator)
            .child(
                h_flex()
                    .relative()
                    .size_full()
                    .p(px(STYLE_PAD))
                    .gap(px(STYLE_GAP))
                    .child(style_pill(0, "Card", "card", target == 0, PanelStyle::Card, cfg.bar_notch))
                    .child(style_pill(1, "Bar", "bar", target == 1, PanelStyle::Bar, false))
                    .child(style_pill(2, "Notch", "notch", target == 2, PanelStyle::Bar, true)),
            );

        // Look: see-through or solid, shared by every widget.
        let solid = cfg.opacity >= (crate::config::TRANSPARENT + crate::config::OPAQUE) / 2.0;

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
                            .font_features(tabular())
                            .text_size(px(11.0))
                            .when(active, |d| d.border_color(rgb(th().accent)).bg(rgb(th().accent).opacity(0.15)).text_color(rgb(th().accent)))
                            .when(!active, |d| {
                                d.border_color(rgb(th().bg_deep))
                                    .bg(rgb(th().bg_deep))
                                    .text_color(rgb(if key.is_empty() { th().faint } else { th().text_2 }))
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
            }));

        // Slides the preview stage out or back in.
        let compact = !show_stage;
        let preview_toggle = div()
            .id("preview-toggle")
            .debug_selector(|| "preview-toggle".to_string())
            .flex_none()
            .w(px(40.0))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.bg(rgb(th().surface)).text_color(rgb(th().text)))
            // The preview stage is on the right of the column: open or close it.
            .child(icon(if compact { "right_panel_close" } else { "right_panel_open" }, 16.0, th().muted))
            .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, window, cx| {
                this.set_compact(!compact, window, cx);
            }));

        // A newer release exists: a download icon beside the preview toggle opens its page.
        let update_button = self.update.clone().map(|r| {
            div()
                .id("update-button")
                .debug_selector(|| "update-button".to_string())
                .flex_none()
                .w(px(40.0))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|s| s.bg(rgb(th().surface)))
                .child(icon("package-plus", 16.0, th().accent))
                .on_click(move |_, _, _| crate::update::open(&r.url))
        });
        // Tabs across the top: a dark pill with the chosen page filled in the accent.
        let page = self.page;
        let slide = self.prev_page.filter(|_| self.page_changed.elapsed() < Duration::from_millis(PAGE_SLIDE_MS + 60));
        if slide.is_none() {
            self.prev_page = None;
        }
        let turn = self.page_turn;
        let tab_index = |p: Page| Page::ALL.iter().position(|q| *q == p).unwrap_or(0) as f32;
        let tab_w = 1.0 / Page::ALL.len() as f32;
        let (tab_from, tab_to) = (slide.map_or(tab_index(page), tab_index) * tab_w, tab_index(page) * tab_w);
        let tab_mark = div().absolute().top_0().bottom_0().w(gpui::relative(tab_w)).rounded(px(6.0)).bg(rgb(th().primary));
        let tab_mark = if slide.is_some() {
            tab_mark
                .with_animation(
                    ("tab-mark", turn),
                    Animation::new(Duration::from_millis(PAGE_SLIDE_MS)).with_easing(ease_out_quint()),
                    move |d, t| d.left(gpui::relative(tab_from + (tab_to - tab_from) * t)),
                )
                .into_any_element()
        } else {
            tab_mark.left(gpui::relative(tab_to)).into_any_element()
        };
        let nav = div().flex_none().px(px(12.0)).pt(px(12.0)).pb(px(4.0)).child(
            div()
                .w_full()
                .h(px(34.0))
                .p(px(3.0))
                .rounded(px(RADIUS))
                .bg(rgb(th().bg_deep))
                .child(div().relative().size_full().child(tab_mark).child(h_flex().relative().size_full().children(Page::ALL.into_iter().enumerate().map(|(i, p)| {
                    let active = page == p;
                    h_flex()
                        .id(("tab", i))
                        .flex_1()
                        .h_full()
                        .gap(px(6.0))
                        .items_center()
                        .justify_center()
                        .rounded(px(6.0))
                        .cursor_pointer()
                        .text_size(px(13.0))
                        .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                        .when(active, |d| d.text_color(rgb(th().on_primary)))
                        .when(!active, |d| d.text_color(rgb(th().text_2)).hover(|s| s.text_color(rgb(th().text))))
                        .child(icon(p.icon(), 15.0, if active { th().on_primary } else { th().muted }))
                        .child(p.tab())
                        .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                            this.set_page(p);
                            this.recording = None;
                            this.style_slide_from = style_option(&this.cfg);
                            cx.notify();
                        }))
                })))),
        );

        // The widgets as cards: a header with the switch, and the selected one opened up with its
        // options (style, spot, sections). Click a header, or the widget on the stage, to open it.
        let mut presets_opt = Some(presets);
        let mut cards: Vec<gpui::AnyElement> = Vec::new();
        for (i, part) in Part::ALL.into_iter().enumerate() {
            let on = part.shown(&cfg);
            // Widgets are placed by dragging them on the preview, so only the stats panel has options
            // to open. Frame pacing and Latency have nothing to set but on/off: a slim row whose click
            // flips the switch, never opened or highlighted.
            let can_open = part == Part::Panel;
            let open = can_open && self.open == Some(part);
            let simple = !can_open;
            let header = h_flex()
                .id(("part-row", i))
                .px(px(12.0))
                .py(px(if simple { 8.0 } else { 10.0 }))
                .gap(px(10.0))
                .items_center()
                .cursor_pointer()
                .when(simple, |d| d.rounded(px(RADIUS)).hover(|s| s.bg(rgb(th().surface))))
                // Its icon in a chip tinted with its colour.
                .child(
                    div()
                        .flex_none()
                        .size(px(if simple { 24.0 } else { 28.0 }))
                        .rounded(px(6.0))
                        .bg(rgb(part.color()).opacity(if on { 0.13 } else { 0.06 }))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(part.icon(), if simple { 14.0 } else { 16.0 }, if on { part.color() } else { th().muted })),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(div().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(if on { th().text } else { th().muted })).child(part.name())),
                )
                .child(
                    div()
                        .id(("part-switch", i))
                        .child(switch_in("part", i, on, part.color(), self.switch_moving("part", i, on)))
                        .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                            part.toggle(&mut this.cfg);
                            this.selected = part;
                            this.save();
                            cx.stop_propagation();
                            cx.notify();
                        })),
                )
                .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                    if simple {
                        part.toggle(&mut this.cfg);
                        this.save();
                    } else {
                        this.selected = part;
                        this.toggle_card(part);
                    }
                    cx.notify();
                }));
            // Cards a step above the column; the open one lifts to the lighter surface.
            let mut card = v_flex()
                .rounded(px(RADIUS))
                .bg(rgb(if open { th().surface } else { th().line_soft }))
                .child(header);
            // The options slide down when the card opens and back up when it closes: the body's
            // height, measured as it lays out, is the length of the slide.
            let turns = self.card_anim[i];
            if can_open && (open || turns > 0) {
                let mut body = v_flex().flex_none().px(px(12.0)).pt(px(2.0)).pb(px(12.0)).gap(px(10.0));
                if part == Part::Panel {
                    if let Some(p) = presets_opt.take() {
                        body = body.child(p);
                    }
                    body = body.child(section_toggles(&cfg, self.switch_moved, cx));
                }
                let measured = self.body_h[i].clone();
                let body = body.relative().child(
                    canvas(move |b, _, _| measured.set(b.size.height.as_f32()), |_, _, _, _| {}).absolute().top_0().left_0().size_full(),
                );
                let full = match self.body_h[i].get() {
                    h if h > 0.0 => h,
                    _ => 600.0,
                };
                let slot = v_flex().overflow_hidden().child(body);
                if turns == 0 {
                    card = card.child(slot);
                } else {
                    card = card.child(slot.with_animation(
                        ("card-body", i * 100_000 + turns),
                        Animation::new(Duration::from_millis(240)).with_easing(ease_out_quint()),
                        move |d, t| {
                            let k = if open { t } else { 1.0 - t };
                            d.max_h(px(k * full)).opacity(k)
                        },
                    ));
                }
            }
            cards.push(card.into_any_element());
        }

        // Reset, in a card of its own. The first click asks; Reset again does it, Cancel backs out.
        let confirming = self.confirm_reset;
        let red_button = |id: &'static str, label: &'static str, strong: bool| {
            h_flex()
                .id(id)
                .flex_none()
                .px(px(12.0))
                .h(px(30.0))
                .gap(px(6.0))
                .items_center()
                .rounded(px(6.0))
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .when(strong, |d| {
                    d.bg(rgb(th().red)).text_color(rgb(th().bg_deep)).hover(|s| s.opacity(0.9)).active(|s| s.opacity(0.8))
                })
                .when(!strong, |d| {
                    d.bg(rgb(th().red).opacity(0.14))
                        .text_color(rgb(th().red))
                        .hover(|s| s.bg(rgb(th().red).opacity(0.24)))
                        .active(|s| s.bg(rgb(th().red).opacity(0.34)))
                        .child(icon("reset", 13.0, th().red))
                })
                .child(label)
        };
        // A red card of its own: the icon and name, the button on the right.
        let reset_row = h_flex()
            .px(px(12.0))
            .py(px(10.0))
            .gap(px(10.0))
            .items_center()
            .rounded(px(RADIUS))
            .bg(rgb(th().red).opacity(0.08))
            .child(chip("restart_alt", th().red))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(th().text))
                    .whitespace_nowrap()
                    .child(if confirming { "Are you sure?" } else { "Reset settings" }),
            )
            .when(!confirming, |d| {
                d.child(red_button("reset", "Reset", false).on_click(cx.listener(|this: &mut Settings, _: &ClickEvent, _, cx| {
                    this.confirm_reset = true;
                    cx.notify();
                })))
            })
            .when(confirming, |d| {
                d.child(
                    h_flex()
                        .id("reset-cancel")
                        .flex_none()
                        .px(px(12.0))
                        .h(px(30.0))
                        .items_center()
                        .rounded(px(6.0))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .bg(rgb(th().red).opacity(0.14))
                        .text_color(rgb(th().red))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(th().red).opacity(0.24)))
                        .active(|s| s.bg(rgb(th().red).opacity(0.34)))
                        .child("Cancel")
                        .on_click(cx.listener(|this: &mut Settings, _: &ClickEvent, _, cx| {
                            this.confirm_reset = false;
                            cx.notify();
                        })),
                )
                .child(red_button("reset-yes", "Reset", true).on_click(cx.listener(|this: &mut Settings, _: &ClickEvent, window, cx| {
                    this.confirm_reset = false;
                    this.reset(window, cx);
                })))
            })
            .with_animation(
                ("reset-row", confirming as usize),
                Animation::new(Duration::from_millis(200)).with_easing(ease_out_quint()),
                |d, t| d.opacity(0.4 + 0.6 * t),
            );
        // The General card: the theme as its header (its name and colours, opening the picker), then
        // the look and what closing does, as two sliding switches.
        let theme_open = self.theme_open;
        let cur_name = crate::theme::list().iter().find(|t| t.0 == cfg.theme).map_or("Kasumi", |t| t.1);
        let theme_header = v_flex()
            .id("theme-button")
            .debug_selector(|| "theme-button".to_string())
            .px(px(12.0))
            .pt(px(12.0))
            .pb(px(12.0))
            .gap(px(12.0))
            .cursor_pointer()
            .rounded_t(px(RADIUS))
            .bg(rgb(th().line).opacity(if theme_open { 0.9 } else { 0.5 }))
            .hover(|s| s.bg(rgb(th().line).opacity(0.8)))
            .child(
                h_flex()
                    .gap(px(10.0))
                    .items_center()
                    .child(chip("palette", th().magenta))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.0))
                            .child(div().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(th().text)).whitespace_nowrap().overflow_hidden().text_ellipsis().child(cur_name))
                            .child(div().text_size(px(11.0)).text_color(rgb(th().muted)).child("Theme")),
                    )
                    .child(h_flex().flex_none().gap(px(2.0)).items_center().text_size(px(11.5)).text_color(rgb(th().muted)).child("Change").child(icon("chevron_right", 13.0, th().muted))),
            )
            .child(h_flex().h(px(6.0)).gap(px(4.0)).children([th().red, th().orange, th().yellow, th().green, th().teal, th().blue, th().magenta].map(|c| div().flex_1().h_full().rounded(px(3.0)).bg(rgb(c)))))
            .on_click(cx.listener(|this: &mut Settings, _: &ClickEvent, window, cx| this.open_themes(window, cx)));
        let seg = |control: gpui::AnyElement| div().w(px(140.0)).flex_none().child(control);
        let settings_card = v_flex()
            .rounded(px(RADIUS))
            .bg(rgb(th().line_soft))
            .overflow_hidden()
            .child(theme_header)
            .child(
                v_flex()
                    .px(px(12.0))
                    .py(px(4.0))
                    .child(setting_row(
                        "opacity",
                        th().blue,
                        "Transparency",
                        seg(slide_switch(
                            0,
                            ["Clear", "Opaque"],
                            solid as usize,
                            self.switch_moved[0],
                            26.0,
                            rgb(th().line),
                            th().text,
                            |this, i| this.cfg.opacity = if i == 1 { crate::config::OPAQUE } else { crate::config::TRANSPARENT },
                            cx,
                            None,
                            None,
                        )),
                    ))
                    .child(setting_row(
                        "power",
                        th().orange,
                        "On close",
                        seg(slide_switch(
                            3,
                            ["Quit", "Tray"],
                            (!quits) as usize,
                            self.switch_moved[3],
                            26.0,
                            rgb(th().line),
                            th().text,
                            |this, i| this.cfg.close_quits = i == 0,
                            cx,
                            None,
                            forced.then_some(1),
                        )),
                    ))
                    .child(setting_row(
                        "power",
                        th().teal,
                        "On launch",
                        seg(slide_switch(
                            6,
                            ["Window", "Tray"],
                            self.cfg.start_in_tray as usize,
                            self.switch_moved[6],
                            26.0,
                            rgb(th().line),
                            th().text,
                            |this, i| this.cfg.start_in_tray = i == 1,
                            cx,
                            None,
                            None,
                        )),
                    )),
            );
        let general = settings_card;
        // The update card: the running version, whether a newer one exists, and the button for the step
        // that comes next (check, or download and install).
        let running = env!("CARGO_PKG_VERSION");
        // What an install is doing, short enough for one line, and how far along it is (0 to 1) for the bar.
        let (install_text, install_fraction) = {
            use std::sync::atomic::Ordering::Relaxed;
            let (done, total) = (crate::update::DONE.load(Relaxed), crate::update::TOTAL.load(Relaxed));
            match crate::update::stage() {
                Some(crate::update::Stage::Downloading) if total > 0 => {
                    let f = (done as f32 / total as f32).clamp(0.0, 1.0);
                    (String::from("Downloading…"), f * 0.9)
                }
                Some(crate::update::Stage::Downloading) | None => (String::from("Downloading…"), 0.0),
                Some(crate::update::Stage::Checking) => (String::from("Checking…"), 0.92),
                Some(crate::update::Stage::Saving) => (String::from("Saving…"), 0.96),
                Some(crate::update::Stage::Restarting) => (String::from("Restarting…"), 1.0),
            }
        };
        // Ease the drawn bar toward the real progress; one animation frame at a time (see the request below).
        if matches!(self.update_state, UpdateState::Installing | UpdateState::Restarting) {
            let target = if self.bar_full { 1.0 } else { install_fraction };
            let gap = target - self.bar_shown;
            self.bar_shown = if gap.abs() < 0.002 { target } else { self.bar_shown + gap * 0.16 };
        } else {
            self.bar_shown = 0.0;
        }
        let install_fraction = self.bar_shown;
        let busy = matches!(self.update_state, UpdateState::Checking | UpdateState::Installing | UpdateState::Restarting);
        let (u_symbol, u_color, u_title, u_sub, u_sub_color) = match (&self.update, &self.update_state) {
            (_, UpdateState::Installing) => ("package-plus", th().accent, "Updating".to_string(), install_text.clone(), th().muted),
            (_, UpdateState::Restarting) => ("package-open", th().yellow, "Updating".to_string(), "Restarting…".to_string(), th().muted),
            (r, UpdateState::Ready) => ("package-open", th().yellow, r.as_ref().map_or_else(|| String::from("Update ready"), |r| format!("Kasumi {} ready", r.version)), "Restart to finish".to_string(), th().muted),
            (_, UpdateState::Checking) => ("refresh", th().accent, format!("Kasumi {running}"), "Checking…".to_string(), th().muted),
            (_, UpdateState::Failed(e)) => ("close", th().danger, format!("Kasumi {running}"), e.clone(), th().danger),
            (Some(r), _) => ("package-plus", th().accent, format!("Kasumi {} available", r.version), format!("You have {running}"), th().muted),
            (None, UpdateState::UpToDate) => ("package-x", th().muted, format!("Kasumi {running}"), "You're up to date".to_string(), th().muted),
            (None, UpdateState::Idle) => ("package-question", th().muted, format!("Kasumi {running}"), "Not checked yet".to_string(), th().muted),
        };
        // The button stays put while it works, greyed out and saying what is going on, so the row doesn't change shape.
        let btn_key = match &self.update_state {
            UpdateState::Idle | UpdateState::UpToDate => 0,
            UpdateState::Checking => 1,
            UpdateState::Installing => 2,
            UpdateState::Ready => 3,
            UpdateState::Restarting => 4,
            UpdateState::Failed(_) => 5,
        } + self.update.is_some() as usize * 10;
        let btn_inner = {
            let (label, primary) = match (&self.update, &self.update_state) {
                (_, UpdateState::Checking) => ("Checking…", false),
                (_, UpdateState::Installing) => ("Updating…", false),
                (_, UpdateState::Restarting) => ("Restarting…", false),
                (_, UpdateState::Ready) => ("Restart", true),
                (Some(r), UpdateState::Idle | UpdateState::UpToDate) => (if r.exe_url.is_some() { "Update" } else { "Open page" }, true),
                (_, UpdateState::Failed(_)) => ("Try again", false),
                _ => ("Check now", false),
            };
            let progress = matches!(self.update_state, UpdateState::Installing);
            // While an update downloads, the button is its bar: the fill grows across it and the label says how far.
            let label = label.to_string();
            let button = div()
                .id("update-action")
                .debug_selector(|| "update-action".to_string())
                .flex_none()
                .relative()
                .overflow_hidden()
                .min_w(px(84.0))
                .px(px(10.0))
                .h(px(if progress { 8.0 } else { 28.0 }))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(if progress { 4.0 } else { 6.0 }))
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(if progress { if install_fraction > 0.5 { th().on_primary } else { th().text } } else if busy { th().muted } else if primary { th().on_primary } else { th().text }))
                .bg(if progress { rgb(th().line) } else if busy { rgb(th().line).opacity(0.5) } else if primary { rgb(th().primary) } else { rgb(th().line) })
                .when(progress, |d| {
                    d.child(
                        div()
                            .absolute()
                            .left_0()
                            .top_0()
                            .bottom_0()
                            .w(gpui::relative(install_fraction))
                            .rounded(px(4.0))
                            .bg(rgb(th().green)),
                    )
                })
                .when(!progress, |d| d.child(label));
            if busy {
                button.into_any_element()
            } else {
                let rest = if primary { rgb(th().primary) } else { rgb(th().line) };
                let button = button
                    .cursor_pointer()
                    .active(|s| s.opacity(0.7))
                    .on_hover(cx.listener(|this: &mut Settings, over: &bool, _, cx| {
                        this.hovers.insert("update-action", Hover::turned(this.hovers.get("update-action").copied(), *over));
                        cx.notify();
                    }))
                    .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                        crate::collector::startup_log("settings", "update button clicked");
                            match (&this.update_state, this.update.is_some()) {
                                (UpdateState::Ready, _) => this.restart_update(cx),
                                (UpdateState::Failed(_), _) => this.check_now(cx),
                                (_, true) => this.download_update(cx),
                                _ => this.check_now(cx),
                            }
                    }));
                hover_fade(button, self.hovers.get("update-action").copied(), rest, mix(rest, rgb(th().text), 0.14), |e, c| e.bg(c)).into_any_element()
            }
        };
        let update_action = Some(div().flex_none().child(btn_inner).with_animation(
            ("update-btn", btn_key),
            Animation::new(Duration::from_millis(240)).with_easing(ease_out_quint()),
            |d, t| d.opacity(0.25 + 0.75 * t),
        ));
        let spinning = matches!(self.update_state, UpdateState::Checking);
        let state_key = match &self.update_state {
            UpdateState::Idle => 0,
            UpdateState::Checking => 1,
            UpdateState::UpToDate => 2,
            UpdateState::Installing => 3,
            UpdateState::Failed(_) => 4,
            UpdateState::Ready => 5,
            UpdateState::Restarting => 6,
        } + self.update.is_some() as usize * 10;
        let u_icon = if spinning {
            icon(u_symbol, 16.0, u_color)
                .with_animation(
                    "update-spin",
                    Animation::new(Duration::from_millis(900)).repeat(),
                    |s, t| s.with_transformation(gpui::Transformation::rotate(gpui::percentage(t))),
                )
                .into_any_element()
        } else {
            icon(u_symbol, 16.0, u_color).into_any_element()
        };
        let u_chip = div().flex_none().size(px(28.0)).rounded(px(6.0)).bg(rgb(u_color).opacity(0.13)).flex().items_center().justify_center().child(u_icon);
        let version_row = h_flex()
            .py(px(8.0))
            .gap(px(10.0))
            .items_center()
            .child(u_chip)
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(0.0))
                    .child(div().text_size(px(13.0)).font_weight(FontWeight::MEDIUM).text_color(rgb(th().text)).whitespace_nowrap().overflow_hidden().text_ellipsis().child(u_title))
                    .child(div().text_size(px(11.0)).text_color(rgb(u_sub_color)).child(u_sub)),
            )
            .children(update_action)
            .with_animation(
                ("update-state", state_key),
                Animation::new(Duration::from_millis(260)).with_easing(ease_out_quint()),
                |d, t| d.opacity(0.3 + 0.7 * t),
            );
        let update_card = v_flex()
            .rounded(px(RADIUS))
            .bg(rgb(th().line_soft))
            .px(px(12.0))
            .py(px(4.0))
            .child(setting_row(
                "refresh",
                th().green,
                "Check for updates",
                div().w(px(100.0)).flex_none().child(slide_switch(
                    4,
                    ["On", "Off"],
                    (!self.cfg.check_updates) as usize,
                    self.switch_moved[4],
                    26.0,
                    rgb(th().line),
                    th().text,
                    |this, i| {
                        this.cfg.check_updates = i == 0;
                        if i == 1 {
                            this.update = None;
                            this.update_toast = false;
                        }
                    },
                    cx,
                    None,
                    None,
                )),
            ))
            .child(div().h(px(1.0)).bg(rgb(th().line)).opacity(0.6))
            .child(version_row);
        // Both pages are built (each from its own pieces) so the old one can slide out while the new
        // one slides in.
        let mut widgets_body = Some(v_flex().gap(px(10.0)).children(cards));
        let mut general_body = Some(
            v_flex().gap(px(10.0)).child(general).child(group("Hotkeys", hotkey_rows)).child(update_card).child(reset_row),
        );
        let mut take = |p: Page| match p {
            Page::Widgets => widgets_body.take().unwrap_or_else(v_flex),
            Page::General => general_body.take().unwrap_or_else(v_flex),
        };
        let body = take(page);
        let old_body = slide.map(&mut take);
        // Later tabs enter from the right and the earlier page leaves to the left, and the other way back.
        let dir = match slide {
            Some(old) if tab_index(old) > tab_index(page) => -1.0,
            _ => 1.0,
        };
        let travel = INSPECTOR_W;
        // With the preview closed, the overlay switch leaves its footer for the top of the column.
        let top_pill = compact_view.then(|| div().flex_none().px(px(12.0)).pt(px(12.0)).child(self.overlay_pill(true, cx)));
        let page_view = v_flex()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .children(top_pill)
            .child(nav)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h(px(0.0))
                    .child(measure_top(self.page_top.clone()))
                    .child(
                        v_flex().id("page").size_full().overflow_y_scroll().track_scroll(&self.page_scroll).pl(px(16.0)).pr(px(PAGE_PAD_RIGHT)).py(px(16.0)).child(
                            // A page slides in from the side of its tab: the later tab from the right, the
                            // earlier from the left, so moving between tabs reads as moving along them.
                            div()
                                .w_full()
                                .flex_none()
                                .relative()
                                .overflow_hidden()
                                .child(measure(self.page_content_h.clone()))
                                .children(old_body.map(|old| {
                                    div().absolute().top_0().left_0().w_full().child(old).with_animation(
                                        ("page-out", turn),
                                        Animation::new(Duration::from_millis(PAGE_SLIDE_MS)).with_easing(ease_out_quint()),
                                        move |d, t| d.left(px(-dir * t * travel)).opacity((1.0 - t * 1.6).max(0.0)),
                                    )
                                }))
                                .child(div().w_full().relative().child(body).with_animation(
                                    ("page-body", turn),
                                    Animation::new(Duration::from_millis(PAGE_SLIDE_MS)).with_easing(ease_out_quint()),
                                    move |d, t| {
                                        if slide.is_none() {
                                            return d;
                                        }
                                        d.left(px(dir * (1.0 - t) * travel)).opacity((t * 1.6).min(1.0))
                                    },
                                )),
                        ),
                    )
                    .child(scrollbar_overlay("page-scrollbar", &self.page_scroll)),
            )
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
            // The same in both modes (the 1 px border is part of COMPACT_W), so the column never changes size.
            .w(px(INSPECTOR_W))
            .flex_none()
            .border_r_1()
            // Compact, the window's own border is the column's edge: the line would double it.
            .border_color(if compact_view { rgb(th().line_soft).opacity(0.0) } else { rgb(th().line_soft).opacity(1.0) })
            .h_full()
            .bg(rgb(th().bg))
            .child(page_view);

        let content = v_flex()
            .size_full()
            .bg(rgb(th().bg_deep))
            .text_color(rgb(th().text))
            .text_size(px(13.0))
            .font_family("Inter Variable Text")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this: &mut Settings, ev: &KeyDownEvent, _, cx| this.record_key(ev, cx)))
            .child(title_bar(h_flex().h_full().flex_none().children(update_button).child(preview_toggle)))
            .child(h_flex().flex_1().min_h(px(0.0)).w_full().overflow_hidden().child(inspector).children(stage))
;
        // The theme picker opens over everything but the title bar, centred: half the window wide
        // with the preview, the column's width without it.
        let modal_max_h = viewport.height.as_f32() - TITLEBAR_H - 2.0 * MODAL_MARGIN;
        let modal_max_w = (viewport.width.as_f32() / 2.0).max(COMPACT_W - 2.0 * MODAL_MARGIN);
        let modal = self.theme_open.then(|| self.theme_modal(self.theme_cols, modal_max_w, modal_max_h, cx));
        let games = self.game_open.then(|| self.game_modal(modal_max_w, modal_max_h, cx));
        // The notice about a newer release, over the bottom of the settings column.
        let toast = self.update.clone().filter(|_| self.update_toast).map(|r| {
            let url = r.url.clone();
            h_flex()
                .absolute()
                .left(px(12.0))
                .bottom(px(12.0))
                .w(px(INSPECTOR_W - 2.0 * 12.0))
                .gap(px(10.0))
                .items_center()
                .px(px(12.0))
                .py(px(10.0))
                .rounded(px(RADIUS))
                .bg(rgb(th().bg_deep))
                .shadow_md()
                .child(chip("package-plus", th().accent))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(div().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(th().text)).child(format!("Kasumi {} is out", r.version)))
                        .child(div().text_size(px(11.0)).text_color(rgb(th().muted)).child("Update now, or find it under General")),
                )
                .child(hover_fade(
                    div()
                        .id("update-download")
                        .flex_none()
                        .px(px(12.0))
                        .h(px(30.0))
                        .flex()
                        .items_center()
                        .rounded(px(6.0))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(th().on_primary))
                        .bg(rgb(th().primary))
                        .cursor_pointer()
                        .active(|s| s.opacity(0.7))
                        .child("Update")
                        .on_hover(cx.listener(|this: &mut Settings, over: &bool, _, cx| {
                            this.hovers.insert("update-download", Hover::turned(this.hovers.get("update-download").copied(), *over));
                            cx.notify();
                        }))
                        .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                            if this.update.as_ref().is_some_and(|r| r.exe_url.is_some()) { this.download_update(cx); } else { crate::update::open(&url); }
                            this.update_toast = false;
                            cx.notify();
                        })),
                    self.hovers.get("update-download").copied(),
                    rgb(th().primary),
                    mix(rgb(th().primary), rgb(th().text), 0.14),
                    |e, c| e.bg(c),
                ))
                .child(self.x_button("update-dismiss", 26.0, 14.0, rgb(th().surface), cx, |this, cx| {
                    this.update_toast = false;
                    cx.notify();
                }))
        });
        div().relative().size_full().bg(rgb(th().bg)).child(content).children(modal).children(games).children(toast)
    }
}

/// Padding on the right of the settings page, the same as on its left: the scrollbar floats over it.
const PAGE_PAD_RIGHT: f32 = 16.0;
/// How long the page slide between the tabs takes.
const PAGE_SLIDE_MS: u64 = 300;

/// The colour that marks a Bar item in the order list.
fn bar_group_color(g: BarGroup) -> u32 {
    match g {
        BarGroup::Api | BarGroup::Vram => th().blue,
        BarGroup::FrameGen | BarGroup::Ram => th().magenta,
        BarGroup::Fps => th().green,
        BarGroup::Frame => th().yellow,
        BarGroup::Lows => th().yellow,
        BarGroup::Gpu => th().teal,
        BarGroup::Cpu => th().orange,
        BarGroup::Latency => th().accent,
    }
}

/// The panel's sections as one list of tick rows: the Card's in its fixed order, the Bar's in the
/// order they show, reordered by dragging.
fn section_toggles(cfg: &Config, switch_moved: [bool; 7], cx: &mut Context<Settings>) -> Div {
    type Toggle = fn(&mut Config);
    if cfg.style != PanelStyle::Bar {
        // The Card's sections, in the order the panel shows them.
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
        return v_flex().gap(px(4.0)).children(sections.into_iter().enumerate().map(|(i, (name, hex, on, toggle))| {
            tick_row(("section", i), name, hex, Some(on), false).on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                toggle(&mut this.cfg);
                this.save();
                cx.notify();
            }))
        }));
    }

    // The Bar's items, in the order they show; drag a row onto another to move it.
    v_flex().gap(px(4.0)).children(cfg.bar_order().into_iter().enumerate().map(|(i, g)| {
        tick_row(("order", i), g.name(), bar_group_color(g), cfg.bar_group_on(g), true)
            .cursor_grab()
            .drag_over::<DragGroup>(|s, _, _, _| s.bg(rgb(th().accent).opacity(0.18)))
            .on_drag(DragGroup(g), |d, _, _, cx| {
                let name = d.0.name();
                cx.new(|_| DragChip(name))
            })
            .on_drop(cx.listener(move |this: &mut Settings, d: &DragGroup, _, cx| {
                this.cfg.move_bar_group(d.0, g);
                this.save();
                cx.notify();
            }))
            .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                this.cfg.toggle_bar_group(g);
                this.save();
                cx.notify();
            }))
            // Frame time: whether a recent hitch turns it red, or it only shows the current frame time.
            .when(g == BarGroup::Frame, |row| {
                row.child(div().w(px(108.0)).flex_none().child(slide_switch(
                    5,
                    ["Live", "Hitch"],
                    cfg.bar_frame_hitch as usize,
                    switch_moved[5],
                    22.0,
                    rgb(bar_group_color(g)).opacity(0.3),
                    th().text,
                    |this, i| this.cfg.bar_frame_hitch = i == 1,
                    cx,
                    None,
                    None,
                )))
            })
            // VRAM and RAM: whose use they count, picked on the row itself.
            .when(matches!(g, BarGroup::Vram | BarGroup::Ram), |row| {
                let system = if g == BarGroup::Vram { cfg.bar_vram_system } else { cfg.bar_ram_system };
                let (k, moved) = if g == BarGroup::Vram { (1, switch_moved[1]) } else { (2, switch_moved[2]) };
                let pick: fn(&mut Settings, usize) = if g == BarGroup::Vram { |this, i| this.cfg.bar_vram_system = i == 1 } else { |this, i| this.cfg.bar_ram_system = i == 1 };
                row.child(div().w(px(108.0)).flex_none().child(slide_switch(k, ["Game", "System"], system as usize, moved, 22.0, rgb(bar_group_color(g)).opacity(0.3), th().text, pick, cx, None, None)))
            })
    }))
}

/// A two-way switch whose highlight slides to the picked side, like the Card / Bar / Notch one.
/// `k` names it in `Settings::switch_moved`; `moved` lets it slide (not on opening). Its clicks stay
/// off whatever row holds it.
#[allow(clippy::too_many_arguments)]
fn slide_switch(
    k: usize,
    labels: [&'static str; 2],
    on: usize,
    moved: bool,
    h: f32,
    highlight: gpui::Rgba,
    on_text: u32,
    pick: fn(&mut Settings, usize),
    cx: &mut Context<Settings>,
    icons: Option<[&'static str; 2]>,
    locked: Option<usize>,
) -> gpui::AnyElement {
    let to = on as f32 * 0.5;
    let from = 0.5 - to;
    let mark = div().absolute().top_0().bottom_0().w(gpui::relative(0.5)).rounded(px(5.0)).bg(highlight).shadow_sm();
    let mark = if moved {
        mark.with_animation(
            ("switch-mark", k * 2 + on),
            Animation::new(Duration::from_millis(220)).with_easing(ease_out_quint()),
            move |d, t| d.left(gpui::relative(from + (to - from) * t)),
        )
        .into_any_element()
    } else {
        mark.left(gpui::relative(to)).into_any_element()
    };
    let option = |i: usize, label: &'static str| {
        let active = i == on;
        let shut = locked == Some(i);
        let color = if active { on_text } else { th().muted };
        h_flex()
            .id(("switch", k * 2 + i))
            .flex_1()
            .h_full()
            .gap(px(6.0))
            .items_center()
            .justify_center()
            .when(shut, |d| d.opacity(0.4))
            .children(icons.map(|s| icon(s[i], 13.0, color)))
            .text_size(px(if h < 26.0 { 11.0 } else { 12.0 }))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(if active { on_text } else { th().muted }))
            .when(!active && !shut, |d| d.cursor_pointer().hover(|s| s.text_color(rgb(th().text))))
            .child(label)
            .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                if i != on && !shut {
                    this.switch_moved[k] = true;
                    pick(this, i);
                    this.save();
                }
                cx.notify();
            }))
    };
    div()
        .h(px(h))
        .p(px(if h < 26.0 { 2.0 } else { 3.0 }))
        .rounded(px(if h < 26.0 { 6.0 } else { 8.0 }))
        .bg(rgb(th().bg_deep))
        .child(
            div()
                .relative()
                .size_full()
                .child(mark)
                .child(h_flex().relative().size_full().child(option(0, labels[0])).child(option(1, labels[1]))),
        )
        .into_any_element()
}

/// One section of the panel, the same in every style: a tick box in its colour, its name, and for
/// the Bar a grip to drag it by. Tinted in its colour while it shows, dim while it doesn't. `on` is
/// None for an item that always shows. The caller makes the click flip it.
fn tick_row(id: impl Into<gpui::ElementId>, name: &'static str, hex: u32, on: Option<bool>, grip: bool) -> gpui::Stateful<Div> {
    let shown = on.unwrap_or(true);
    h_flex()
        .id(id)
        .h(px(32.0))
        .px(px(10.0))
        .gap(px(9.0))
        .items_center()
        .rounded(px(6.0))
        .cursor_pointer()
        .bg(if shown { rgb(hex).opacity(0.12) } else { rgb(th().bg_deep).opacity(0.6) })
        .hover(move |s| s.bg(if shown { rgb(hex).opacity(0.2) } else { rgb(th().bg_deep).opacity(1.0) }))
        .when(grip, |d| d.child(icon("grip", 14.0, th().faint)))
        .child(
            div()
                .flex_none()
                .size(px(14.0))
                .rounded(px(4.0))
                .flex()
                .items_center()
                .justify_center()
                .when(shown, |d| d.bg(rgb(hex)).child(icon("check", 10.0, th().bg_deep)))
                .when(!shown, |d| d.border_1().border_color(rgb(th().faint))),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(12.5))
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis()
                .font_weight(if shown { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                .text_color(rgb(if shown { th().text } else { th().muted }))
                .child(name),
        )
        .when(on.is_none(), |d| d.child(div().flex_none().text_size(px(11.0)).text_color(rgb(th().muted)).child("Always")))
}

pub fn run() {
    // Draw straight to the window rather than through a composition swap chain: that one stretches
    // its last frame to a new window size until the next is drawn, which made the compact slide
    // jitter; this one leaves it where it was (see `set_compact`). Set before any other thread starts.
    // SAFETY: no other thread exists yet to read the environment.
    unsafe { std::env::set_var("GPUI_DISABLE_DIRECT_COMPOSITION", "1") };
    // `Kasumi.exe --quit` closes the settings window too.
    if let Some(quit) = crate::quit::QuitSignal::listen() {
        std::thread::spawn(move || {
            quit.wait();
            std::process::exit(0);
        });
    }
    crate::collector::startup_log("settings", "run");
    application()
        // The outline icons the window draws.
        .with_assets(Icons)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(|cx: &mut App| {
            crate::collector::startup_log("settings", "app running");
            gpui_component::init(cx);
            crate::collector::startup_log("settings", "components ready");
            // Inter and Maple Mono NF (SIL Open Font License, licences in assets/fonts), bundled: neither is a
            // Windows font.
            let inter: &'static [u8] = include_bytes!("../assets/fonts/InterVariable.ttf");
            let mut fonts = vec![std::borrow::Cow::Borrowed(inter)];
            fonts.extend(crate::fonts::MAPLE_MONO.iter().map(|b| std::borrow::Cow::Borrowed(*b)));
            if let Err(e) = cx.text_system().add_fonts(fonts) {
                eprintln!("could not load the bundled fonts: {e}");
            }
            crate::collector::startup_log("settings", "fonts added");
            Theme::change(ThemeMode::Dark, None, cx);
            // Where the full layout would sit, centred; left compact, just its left part, the
            // settings column, so widening grows to the right into that place.
            let mut bounds = Bounds::centered(None, size(px(WINDOW_SIZE.0), px(WINDOW_SIZE.1)), cx);
            if Config::load().compact {
                bounds.size.width = px(COMPACT_W);
            }
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    // Shown once it has its height (see `Settings::revealed`).
                    show: false,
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
                    // Closing quits the overlay too when the config says so.
                    window.on_window_should_close(cx, |_, _| {
                        if Config::load().quits_on_close() {
                            save_window_position();
                            crate::quit::ask_all();
                            return true;
                        }
                        // Kept running, hidden: opening it again from the tray is then instant.
                        hide_window();
                        false
                    });
                    // Should nothing be measured, show it anyway.
                    window.spawn(cx, async move |cx| {
                        cx.background_executor().timer(Duration::from_millis(900)).await;
                        let _ = cx.update(|window, _| window.activate_window());
                    })
                    .detach();
                    crate::collector::startup_log("settings", "window opening");
                    let view = cx.new(Settings::new);
                    crate::collector::startup_log("settings", "view built");
                    cx.new(|cx| Root::new(view, window, cx))
                },
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}

// The tests read element bounds with debug_bounds, which records nothing without debug_assertions.
#[cfg(all(test, debug_assertions))]
mod tests {
    use super::*;
    use gpui::{ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point, size};

    /// The tests share one environment variable (the config path), so they run one at a time.
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
    fn serial() -> std::sync::MutexGuard<'static, ()> {
        SERIAL.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn draw(cx: &mut VisualTestContext) {
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
    }

    /// Opens the real settings view at `size_px`, with a fresh default config.
    fn open_settings<'a>(
        cx: &'a mut TestAppContext,
        size_px: (f32, f32),
        compact: bool,
        page: Page,
        theme_open: bool,
    ) -> (gpui::Entity<Settings>, &'a mut VisualTestContext) {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("kasumi-test-{}-{n}.json", std::process::id()));
        // SAFETY: the tests hold `serial()`, so no other one reads the config path meanwhile.
        unsafe { std::env::set_var("KASUMI_CONFIG", &path) };
        cx.update(gpui_component::init);
        let view = cx.update(|cx| cx.new(Settings::new));
        view.update(cx, |s: &mut Settings, cx| {
            s.cfg = Config::default();
            s.cfg.compact = compact;
            s.cfg.theme = String::new();
            s.page = page;
            s.theme_open = theme_open;
            s.recording = None;
            cx.notify();
        });
        let made = view.clone();
        let (_root, cx) = cx.add_window_view(move |window, cx| Root::new(made, window, cx));
        cx.simulate_resize(size(px(size_px.0), px(size_px.1)));
        // Draw once to start the animations, then let them finish.
        draw(cx);
        cx.executor().advance_clock(Duration::from_millis(400));
        draw(cx);
        (view, cx)
    }

    fn scroll_at(cx: &mut VisualTestContext, position: gpui::Point<gpui::Pixels>, dy: f32) {
        cx.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.0), px(dy))),
            ..Default::default()
        });
        draw(cx);
    }


    #[gpui::test]
    fn the_check_now_button_starts_a_check(cx: &mut TestAppContext) {
        let _one_at_a_time = serial();
        // A made-up release, so the check does not reach for the network.
        // SAFETY: the test holds `serial()`.
        unsafe { std::env::set_var("KASUMI_FAKE_UPDATE", "9.9.9") };
        let (settings, cx) = open_settings(cx, (1280.0, 780.0), false, Page::General, false);
        let button = cx.debug_bounds("update-action").expect("the update button");
        // The pointer arrives first, which starts the hover fade and redraws the button.
        cx.simulate_mouse_move(button.center(), None, gpui::Modifiers::none());
        draw(cx);
        cx.executor().advance_clock(Duration::from_millis(50));
        draw(cx);
        cx.simulate_click(button.center(), gpui::Modifiers::none());
        draw(cx);
        let state = settings.read_with(cx, |s, _| s.update_state.clone());
        assert_eq!(state, UpdateState::Checking, "clicking Check now did not start a check");
        unsafe { std::env::remove_var("KASUMI_FAKE_UPDATE") };
    }
    #[gpui::test]
    fn theme_picker_shows_every_theme_with_the_preview(cx: &mut TestAppContext) {
        let _one_at_a_time = serial();
        let (_settings, cx) = open_settings(cx, (1280.0, 780.0), false, Page::General, true);
        let modal = cx.debug_bounds("theme-modal").expect("the theme picker");
        assert!(modal.bottom() <= px(780.0), "the picker runs past the window: {modal:?}");
        let n = crate::theme::list().len();
        assert_eq!(n % 4, 0, "the last row of four is not full");
        let last = cx.debug_bounds(Box::leak(format!("theme-row-{}", n - 1).into_boxed_str())).expect("the last theme");
        assert!(last.bottom() <= modal.bottom(), "the last theme is cut off: {last:?} in {modal:?}");
        // Four to a row.
        let (a, b) = (cx.debug_bounds("theme-row-0").unwrap(), cx.debug_bounds("theme-row-4").unwrap());
        assert!(b.top() > a.top() && cx.debug_bounds("theme-row-3").unwrap().top() == a.top(), "not four to a row");
    }

    #[gpui::test]
    fn theme_picker_scrolls_when_the_window_is_short(cx: &mut TestAppContext) {
        let _one_at_a_time = serial();
        let (settings, cx) = open_settings(cx, (341.0, 420.0), true, Page::General, true);
        let modal = cx.debug_bounds("theme-modal").expect("the theme picker");
        assert!(modal.bottom() <= px(420.0), "the picker runs past the window: {modal:?}");
        let first = cx.debug_bounds("theme-row-0").expect("the first theme");
        scroll_at(cx, first.center(), -40.0);
        let first_after = cx.debug_bounds("theme-row-0").expect("the first theme");
        assert!(first_after.top() < first.top(), "the theme grid did not scroll");
        let offset = cx.read(|cx| settings.read(cx).theme_scroll.offset());
        assert!(offset.y < px(0.0), "the theme grid scroll position did not change: {offset:?}");
    }

    #[gpui::test]
    fn compact_title_bar_fits_the_column_without_overlap(cx: &mut TestAppContext) {
        let _one_at_a_time = serial();
        let (_settings, cx) = open_settings(cx, (341.0, 780.0), true, Page::Widgets, false);
        let bar = cx.debug_bounds("titlebar").expect("the title bar");
        let drag = cx.debug_bounds("title-drag").expect("the title drag area");
        let logo = cx.debug_bounds("title-logo").expect("the logo");
        let name = cx.debug_bounds("title-name").expect("the name");
        let preview = cx.debug_bounds("preview-toggle").expect("the preview button");
        let min = cx.debug_bounds("caption-min").expect("minimize");
        let close = cx.debug_bounds("caption-close").expect("close");
        assert_eq!(bar.size.height, px(TITLEBAR_H), "the title bar is not the normal height");
        assert_eq!(TITLEBAR_H, 38.0, "the title bar height is not the standard 38 px");
        assert!(bar.left() >= px(0.0) && bar.right() <= px(341.0), "the title bar is not in the 341 px column");
        // The compact bar keeps the version and full-size buttons; all of it fits the column.
        let version = cx.debug_bounds("title-version").expect("the version");
        assert!(version.right() <= drag.right(), "the version spills past the drag area");
        assert!(logo.size.width <= px(20.0) && logo.size.height <= px(20.0), "the logo is bigger than 20 px: {:?}", logo.size);
        assert!(logo.right() <= drag.right(), "the logo spills past the drag area");
        assert!(name.right() <= drag.right(), "the name spills past the drag area");
        // The pieces sit side by side with no overlap.
        let pieces = [drag, preview, min, close];
        assert!(cx.debug_bounds("caption-max").is_none(), "the window has a maximise button");
        for pair in pieces.windows(2) {
            assert!(pair[0].right() <= pair[1].left(), "{} overlaps {}: {:?} then {:?}", "title bar piece", "the next piece", pair[0], pair[1]);
        }
        assert!(close.right() <= px(341.0), "the close button spills past the 341 px column");
        // With the preview closed, the overlay switch sits at the top of the column, under the bar.
        let power = cx.debug_bounds("overlay-power").expect("the overlay switch");
        assert!(power.top() >= bar.bottom() && power.right() <= px(341.0), "the overlay switch is not in the column: {power:?}");
    }
}
/// Inter's even-width digits, so a number that changes keeps its width.
fn tabular() -> gpui::FontFeatures {
    gpui::FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)]))
}

/// A small drawing of a panel style for the Card/Bar/Notch picker: a card, a wide flat bar, or a
/// bar hanging from the top edge.
fn style_glyph(kind: &'static str, color: u32) -> Div {
    let c = rgb(color);
    let frame = v_flex().flex_none().w(px(16.0)).h(px(12.0)).items_center().justify_center();
    match kind {
        "card" => frame.child(div().w(px(12.0)).h(px(10.0)).rounded(px(2.5)).bg(c)),
        "bar" => frame.child(div().w(px(16.0)).h(px(6.0)).rounded(px(2.0)).bg(c)),
        _ => frame
            .justify_start()
            .child(div().w(px(16.0)).h(px(1.5)).rounded(px(1.0)).bg(c))
            .child(div().w(px(12.0)).h(px(5.0)).rounded_b(px(2.0)).bg(c)),
    }
}

/// An icon in a small square tinted with its colour: the mark of a widget or a settings card.
fn chip(symbol: &'static str, color: u32) -> Div {
    div()
        .flex_none()
        .size(px(28.0))
        .rounded(px(6.0))
        .bg(rgb(color).opacity(0.13))
        .flex()
        .items_center()
        .justify_center()
        .child(icon(symbol, 16.0, color))
}

/// Keeps `cell` at the height its parent (which must be relative) was laid out at, and asks for
/// another frame when it changes, so what reads it sees the new height.
fn measure(cell: std::rc::Rc<std::cell::Cell<f32>>) -> gpui::Canvas<()> {
    canvas(
        move |bounds, window, _| {
            let h = bounds.size.height.as_f32();
            if (cell.get() - h).abs() > 0.5 {
                cell.set(h);
                window.refresh();
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// Keeps `cell` at how far down the window its parent (which must be relative) starts, and asks for
/// another frame when that changes.
fn measure_top(cell: std::rc::Rc<std::cell::Cell<f32>>) -> gpui::Canvas<()> {
    canvas(
        move |bounds, window, _| {
            let y = bounds.origin.y.as_f32();
            if (cell.get() - y).abs() > 0.5 {
                cell.set(y);
                window.refresh();
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// A theme in the picker, as a tile in its own colours: its panel, its name in its text colour,
/// and a strip of its five accents. A click switches to it (the overlay picks it up from the config
/// file).
fn theme_tile(i: usize, id: &'static str, name: &'static str, c: crate::theme::Colors, active: bool, cx: &mut Context<Settings>) -> gpui::Stateful<Div> {
    v_flex()
        .id(("theme", i))
        .debug_selector(move || format!("theme-row-{i}"))
        .flex_1()
        .min_w(px(0.0))
        .h(px(TILE_H))
        .px(px(9.0))
        .py(px(7.0))
        .justify_between()
        .rounded(px(6.0))
        .cursor_pointer()
        .bg(rgb(c.panel))
        .border_2()
        .border_color(if active { rgb(th().accent) } else { rgb(c.panel) })
        .child(
            div()
                .text_size(px(12.0))
                .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                .text_color(rgb(c.fg))
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis()
                .child(name),
        )
        .child(h_flex().h(px(4.0)).gap(px(2.0)).children([c.surface, c.line, c.faint, c.text_2, c.accent].map(|x| div().flex_1().h_full().rounded(px(2.0)).bg(rgb(x)))))
        .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, window, cx| {
            this.cfg.theme = id.to_string();
            window.focus(&this.focus, cx);
            crate::theme::set(id);
            apply_window_icon();
            style_scrollbar(cx);
            this.save();
            cx.notify();
        }))
}

/// The theme picker's natural height with `cols` tiles to a row: its padding, header and grid.
fn theme_modal_h(cols: usize) -> f32 {
    let rows = crate::theme::list().len().div_ceil(cols.max(1)) as f32;
    2.0 * MODAL_PAD + MODAL_HEAD_H + MODAL_HEAD_GAP + rows * TILE_H + (rows - 1.0) * TILE_GAP + 2.0
}


impl Settings {
    /// Loads the icon of every game the live status names that has none yet.
    fn load_exe_icons(&mut self) {
        let paths = self.live.game.iter().map(|g| &g.path).chain(self.live.recent.iter().map(|g| &g.path));
        for path in paths.filter(|p| !p.is_empty()).cloned().collect::<Vec<_>>() {
            self.exe_icons
                .entry(path.clone())
                .or_insert_with(|| exe_icon_png(&path, 64).map(|png| std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, png))));
        }
    }

    /// A game's icon at `size`, or the gamepad when its program has none (or can't be read).
    fn game_icon(&self, path: &str, size: f32) -> gpui::AnyElement {
        match self.exe_icons.get(path).cloned().flatten() {
            Some(img) => gpui::img(img).flex_none().size(px(size)).into_any_element(),
            None => div()
                .flex_none()
                .size(px(size))
                .rounded(px(size * 0.22))
                .bg(rgb(th().accent).opacity(0.13))
                .flex()
                .items_center()
                .justify_center()
                .child(icon("game", size * 0.6, th().accent))
                .into_any_element(),
        }
    }

    /// The pinned game, if any, as the recent list knows it.
    fn pinned(&self) -> Option<&str> {
        (!self.cfg.pinned_game.is_empty()).then_some(self.cfg.pinned_game.as_str())
    }

    fn open_games(&mut self, cx: &mut Context<Self>) {
        self.game_open = true;
        self.game_closing = false;
        self.game_anim += 1;
        cx.notify();
        // Which listed games are running, looked up now and every couple of seconds while the picker is open.
        cx.spawn(async move |this, cx| loop {
            let running = cx.background_executor().spawn(async { crate::collector::running_exes() }).await;
            let open = this.update(cx, |t: &mut Settings, cx| {
                if t.running_exes != running {
                    t.running_exes = running;
                    cx.notify();
                }
                t.game_open
            });
            if !open.unwrap_or(false) {
                break;
            }
            cx.background_executor().timer(Duration::from_secs(2)).await;
        })
        .detach();
    }

    fn close_games(&mut self, cx: &mut Context<Self>) {
        if !self.game_open || self.game_closing {
            return;
        }
        self.game_closing = true;
        self.game_anim += 1;
        let stamp = self.game_anim;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(MODAL_OUT).await;
            let _ = this.update(cx, |this: &mut Settings, cx| {
                if this.game_anim == stamp {
                    this.game_open = false;
                    this.game_closing = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The preview's top-left: the game the overlay follows, with its icon, and whether Kasumi
    /// picks it or it is pinned. Opens the game picker.
    fn game_button(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let live = self.live.game.as_ref();
        let pinned = self.pinned();
        let name: String = match (live, pinned) {
            (Some(g), _) => g.name.clone(),
            (None, Some(exe)) => exe.strip_suffix(".exe").or(exe.strip_suffix(".EXE")).unwrap_or(exe).to_string(),
            (None, None) => "No game yet".into(),
        };
        let path = live.map(|g| g.path.clone()).or_else(|| {
            pinned.and_then(|p| self.live.recent.iter().find(|r| r.exe.eq_ignore_ascii_case(p)).map(|r| r.path.clone()))
        });
        let tag = if pinned.is_some() {
            h_flex().gap(px(4.0)).items_center().child(icon("pin", 12.0, th().accent)).child(div().text_color(rgb(th().accent)).child("Pinned"))
        } else {
            h_flex().child(div().text_color(rgb(th().muted)).child("Auto"))
        };
        h_flex()
            .id("game-button")
            .debug_selector(|| "game-button".to_string())
            .flex_none()
            .h(px(32.0))
            .pl(px(5.0))
            .pr(px(8.0))
            .gap(px(8.0))
            .items_center()
            .rounded(px(RADIUS))
            .cursor_pointer()
            .bg(rgb(th().surface))
            .border_1()
            .border_color(rgb(if self.game_open { th().accent } else { th().surface }))
            .child(match &path {
                Some(p) => self.game_icon(p, 22.0),
                None => self.game_icon("", 22.0),
            })
            .child(
                div()
                    .max_w(px(220.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(if live.is_some() { th().text } else { th().muted }))
                    .child(name),
            )
            .child(tag.text_size(px(11.0)).font_weight(FontWeight::MEDIUM))
            .child(icon("chevron_down", 14.0, th().muted))
            .on_click(cx.listener(|this: &mut Settings, _: &ClickEvent, _, cx| {
                if this.game_open {
                    this.close_games(cx);
                } else {
                    this.open_games(cx);
                }
            }))
    }

    /// The game picker: follow whichever game is in front, or pin one of the recent games so the
    /// overlay follows only it.
    fn game_modal(&self, max_w: f32, max_h: f32, cx: &mut Context<Self>) -> Div {
        let pinned = self.pinned().map(str::to_string);
        let running = self.live.game.as_ref().map(|g| g.exe.clone());
        let row = |id: usize, art: gpui::AnyElement, title: String, sub: String, on: bool, pick: Option<String>, faded: bool| {
            h_flex()
                .id(("game-row", id))
                .debug_selector(move || format!("game-row-{id}"))
                .flex_none()
                .w_full()
                .px(px(10.0))
                .py(px(8.0))
                .gap(px(12.0))
                .items_center()
                .rounded(px(8.0))
                .cursor_pointer()
                // A game that is not running is faded: it is only here to pin.
                .when(faded, |d| d.opacity(0.5))
                .when(on, |d| d.bg(rgb(th().accent).opacity(0.12)))
                .when(!on, |d| d.hover(|s| s.bg(rgb(th().line))))
                .child(art)
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(th().text)).child(title))
                        .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(11.0)).text_color(rgb(th().muted)).child(sub)),
                )
                .when(on, |d| d.child(icon("check", 16.0, th().accent)))
                .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                    this.cfg.pinned_game = pick.clone().unwrap_or_default();
                    this.save();
                    this.close_games(cx);
                }))
        };
        let mut rows: Vec<gpui::AnyElement> = vec![row(
            0,
            chip("game", th().accent).into_any_element(),
            "Automatic".into(),
            "Follows whichever game is in front".into(),
            pinned.is_none(),
            None,
            false,
        )
        .into_any_element()];
        // Running games first (each group keeps its recency order); old entries Windows never described are dropped.
        let is_running = |g: &crate::status::RecentGame| {
            running.as_deref().is_some_and(|r| r.eq_ignore_ascii_case(&g.exe)) || self.running_exes.contains(&g.exe.to_ascii_lowercase())
        };
        let mut listed: Vec<&crate::status::RecentGame> = self.live.recent.iter().filter(|g| !g.path.is_empty()).take(crate::status::RECENT_MAX).collect();
        listed.sort_by_key(|g| !is_running(g));
        for (i, g) in listed.into_iter().enumerate() {
            let on = pinned.as_deref().is_some_and(|p| p.eq_ignore_ascii_case(&g.exe));
            let now = running.as_deref().is_some_and(|r| r.eq_ignore_ascii_case(&g.exe)) || self.running_exes.contains(&g.exe.to_ascii_lowercase());
            let sub = if now { format!("{} · running", g.exe) } else { g.exe.clone() };
            rows.push(row(i + 1, self.game_icon(&g.path, 28.0), g.name.clone(), sub, on, Some(g.exe.clone()), !now).into_any_element());
        }
        if self.live.recent.is_empty() {
            rows.push(
                div()
                    .px(px(10.0))
                    .py(px(8.0))
                    .text_size(px(12.0))
                    .text_color(rgb(th().muted))
                    .child("Games show up here once Kasumi has followed them.")
                    .into_any_element(),
            );
        }
        let close = self.x_button("game-close", 28.0, 16.0, rgb(th().line), cx, |this, cx| this.close_games(cx));
        let panel = v_flex()
            .id("game-modal")
            .debug_selector(|| "game-modal".to_string())
            .occlude()
            .w_full()
            .max_w(px(max_w.min(440.0)))
            .max_h(px(max_h))
            .p(px(MODAL_PAD))
            .gap(px(MODAL_HEAD_GAP))
            .rounded(px(RADIUS + 2.0))
            .bg(rgb(th().bg_deep))
            .shadow_lg()
            .child(
                h_flex()
                    .flex_none()
                    .h(px(MODAL_HEAD_H))
                    .gap(px(10.0))
                    .items_center()
                    .child(chip("pin", th().blue))
                    .child(div().flex_1().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(th().text)).child("Game"))
                    .child(close),
            )
            .child(v_flex().id("game-rows").flex_1().min_h(px(0.0)).overflow_y_scroll().gap(px(2.0)).children(rows));
        let anim = self.game_anim;
        let closing = self.game_closing;
        div()
            .absolute()
            .top(px(TITLEBAR_H))
            .left_0()
            .right_0()
            .bottom_0()
            .child(
                div()
                    .id("game-backdrop")
                    .occlude()
                    .absolute()
                    .inset_0()
                    .bg(rgb(0x000000).opacity(0.62))
                    .on_click(cx.listener(|this: &mut Settings, _: &ClickEvent, _, cx| this.close_games(cx)))
                    .with_animation(("game-backdrop-in", anim), Animation::new(if closing { MODAL_OUT } else { Duration::from_millis(220) }), move |d, t| {
                        d.opacity(if closing { 1.0 - t } else { t })
                    }),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .p(px(MODAL_MARGIN))
                    .flex()
                    .justify_center()
                    .items_center()
                    .child(panel)
                    .with_animation(
                        ("game-modal-in", anim),
                        Animation::new(if closing { MODAL_OUT } else { Duration::from_millis(220) }).with_easing(ease_out_quint()),
                        move |d, t| {
                            let k = if closing { 1.0 - t } else { t };
                            d.opacity(k).mt(px((1.0 - k) * 12.0))
                        },
                    ),
            )
    }

    /// Beside the game button: what Kasumi detects about the game it follows, as slim chips. A
    /// direct present path and Reflex in green; a composed one in orange. Empty with no game.
    fn status_chips(&self) -> Div {
        let mut row = h_flex().flex_none().gap(px(6.0)).items_center();
        let Some(g) = self.live.game.as_ref() else { return row };
        let chip = |text: String, color: u32| {
            div()
                .flex_none()
                .h(px(22.0))
                .flex()
                .items_center()
                .px(px(7.0))
                .rounded(px(6.0))
                .text_size(px(11.0))
                .line_height(px(14.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(color))
                .bg(rgb(color).opacity(0.16))
                .child(text)
        };
        if !g.api.is_empty() {
            row = row.child(chip(g.api.replace("Direct3D ", "DX"), th().blue));
        }
        if let Some((w, h)) = g.size {
            row = row.child(chip(format!("{w}×{h}"), th().teal));
        }
        if !g.mode.is_empty() {
            row = row.child(chip(g.mode.clone(), if g.mode_ok { th().green } else { th().orange }));
        }
        if let Some(fg) = &g.frame_gen {
            row = row.child(chip(fg.clone(), th().magenta));
        }
        if g.reflex {
            row = row.child(chip("Reflex".into(), th().yellow));
        }
        row
    }
}

/// A program's icon from its executable, `size` px square, as a PNG; None when it has none.
fn exe_icon_png(path: &str, size: u32) -> Option<Vec<u8>> {
    use windows::core::PCWSTR;
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
    };
    use windows::Win32::UI::Shell::SHDefExtractIconW;
    use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};
    unsafe {
        let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
        let mut large = HICON::default();
        SHDefExtractIconW(PCWSTR(wide.as_ptr()), 0, 0, Some(&mut large), None, size).ok().ok()?;
        if large.is_invalid() {
            return None;
        }
        let mut info = ICONINFO::default();
        let got = GetIconInfo(large, &mut info).is_ok();
        let mut pixels = vec![0u8; (size * size * 4) as usize];
        let mut ok = false;
        if got && !info.hbmColor.is_invalid() {
            let dc = CreateCompatibleDC(None);
            let mut bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: size as i32,
                    biHeight: -(size as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            ok = GetDIBits(dc, info.hbmColor, 0, size, Some(pixels.as_mut_ptr().cast()), &mut bmi, DIB_RGB_COLORS) == size as i32;
            let _ = DeleteDC(dc);
        }
        if !info.hbmColor.is_invalid() {
            let _ = DeleteObject(info.hbmColor.into());
        }
        if !info.hbmMask.is_invalid() {
            let _ = DeleteObject(info.hbmMask.into());
        }
        let _ = DestroyIcon(large);
        if !ok {
            return None;
        }
        // BGRA to RGBA; an old icon with no alpha at all is opaque.
        let has_alpha = pixels.chunks(4).any(|p| p[3] != 0);
        for p in pixels.chunks_mut(4) {
            p.swap(0, 2);
            if !has_alpha {
                p[3] = 255;
            }
        }
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, size, size);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut w = enc.write_header().ok()?;
            w.write_image_data(&pixels).ok()?;
        }
        Some(out)
    }
}
