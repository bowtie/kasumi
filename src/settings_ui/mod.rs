//! Kasumi's settings window, drawn with GPUI. It runs in its own process, started by `Kasumi.exe`
//! with `--settings` (or directly with `Kasumi.exe --settings`).
//!
//! Layout: a stage on the left shows the overlay panel with sample data where it will sit on the
//! game's monitor; the inspector on the right holds the settings. Changes are written to the shared
//! config file as soon as they are made, and the running overlay applies them live.

mod controls;
mod games;
mod pages;
mod preview;
mod preview_bar;
mod stage;
mod styles;
mod themes;
mod updates;
mod window;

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
    BarGroup, Config, FpsShown, HotkeyAction, LATENCY_SIZE, PACING_SIZE, PANEL_RADIUS,
    PANEL_WIDTH, PanelStyle,
};
use crate::slides::Slides;
use controls::*;
use pages::*;
use preview::*;
use preview_bar::*;
use stage::*;
use themes::*;
use updates::*;
use window::*;
pub use window::{RECORDING_EVENT, SHOW_EVENT, TAB_EVENT};

/// The colours of the current theme (see `kasumi::theme`).
fn th() -> &'static crate::theme::Colors {
    crate::theme::colors()
}

const OPACITY_RANGE: (f32, f32) = (crate::config::TRANSPARENT, 1.0);
const PREVIEW_W: f32 = PANEL_WIDTH;
const TITLEBAR_H: f32 = 38.0;

/// Width of the settings column (tabs on top, the open page below).
const INSPECTOR_W: f32 = 340.0;

/// Gap between the mock game screen and the stage edges.
const STAGE_MARGIN: f32 = 12.0;

/// The preview's top bar, level with the tabs beside it: it holds the overlay switch.
const STAGE_BAR_H: f32 = 50.0;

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

/// The full layout's width (it is fixed: the window can't be resized) and its first height.
const WINDOW_SIZE: (f32, f32) = (1280.0, 780.0);

/// The full layout is at least as tall as it takes to show the preview's 16:9 screen at its width.
const FULL_MIN_H: f32 = TITLEBAR_H + 1.0 + STAGE_BAR_H + STAGE_MARGIN + (WINDOW_SIZE.0 - COMPACT_W - 2.0 * STAGE_MARGIN) * SCREEN.1 / SCREEN.0;

const WINDOW_MIN_SIZE: (f32, f32) = (COMPACT_W, TITLEBAR_H + 120.0);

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

    /// Where its tab is, from the left.
    fn index(self) -> f32 {
        Page::ALL.iter().position(|q| *q == self).unwrap_or(0) as f32
    }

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

    /// The colour of its icon.
    fn color(self) -> u32 {
        match self {
            Part::Panel => th().blue,
            // Not green: that is the overlay's own switch.
            Part::Pacing => th().teal,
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
    /// Which two-way switches have been flipped since the window opened (transparency, launch, close,
    /// updates): only those slide, so none plays its slide on opening.
    switch_moved: [bool; 4],
    /// The settings page shown beside the sidebar.
    page: Page,
    drag: Option<Drag>,
    /// Where each part is on its way to its spot, and the outline of where the dragged one lands.
    glides: [Option<Glide>; 3],
    landing_glide: Option<Glide>,
    /// When the stats panel last changed shape, for the change to be animated.
    shape_since: Option<std::time::Instant>,
    flips: Flips,
    /// The Bar's figures changing places, in the preview and in their list, and the row being dragged there.
    bar_slides: Slides<BarGroup>,
    row_slides: Slides<BarGroup>,
    row_drag: Option<RowDrag>,
    /// The row last picked up: it stays over the others until it is in its place.
    row_lifted: Option<BarGroup>,
    /// The pointer let go of a dragged row: that is no click on it.
    row_dropped: bool,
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
    page_turn: usize,
    page_changed: std::time::Instant,
    /// The window opens hidden and shows once it is the height its page needs, so it never opens at
    /// one size and jumps to another.
    revealed: bool,
    /// Each switch's last state and when it changed: a switch animates only for a moment after it
    /// flips, not when the window or a page first draws it.
    switch_seen: std::cell::RefCell<std::collections::HashMap<(&'static str, usize), (bool, std::time::Instant)>>,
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
                if let Some(r) = found && t.update.as_ref() != Some(&r) {
                    t.update_toast = true;
                    t.update = Some(r);
                    cx.notify();
                }
            });
            if alive.is_err() {
                break;
            }
            cx.background_executor().timer(std::time::Duration::from_secs(24 * 3600)).await;
        });
        Settings {
            cfg,
            path: Config::path(),
            selected: Part::Panel,
            open: Some(Part::Panel),
            card_anim: [0; 3],
            body_h: Default::default(),
            switch_moved: [false; 4],
            page: Page::Widgets,
            drag: None,
            glides: [None; 3],
            landing_glide: None,
            shape_since: None,
            flips: Flips::default(),
            bar_slides: Slides::default(),
            row_slides: Slides::default(),
            row_drag: None,
            row_lifted: None,
            row_dropped: false,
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
        }
    }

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

    /// Goes to a page: the old one slides out as the new one slides in.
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
        self.error = self.cfg.save_to(&self.path).err().map(|e| format!("Couldn't save settings: {e}"));
    }

    fn reset(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let compact = self.cfg.compact;
        self.cfg = Config::default();
        self.cfg.compact = compact;
        crate::theme::set("");
        style_scrollbar(cx);
        self.save();
        cx.notify();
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
            let plain = !(k.modifiers.control || k.modifiers.alt || k.modifiers.platform);
            if plain && self.theme_key(k.key.as_str(), cx) {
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
        // The theme picker's tiles to a row: 2 in the column alone, 4 with the preview beside it.
        self.theme_cols = if compact_view { 2 } else { 4 };
        self.fit_to_page(compact_view, viewport, window, cx);
        self.step_slides();
        let stage = (!compact_view).then(|| self.stage_column(viewport, cx));
        if self.shape_turning() || self.flips.moving() || self.bar_slides.moving() || self.row_slides.moving() || self.glides.iter().chain([&self.landing_glide]).flatten().any(Glide::moving) {
            window.request_animation_frame();
        }
        let inspector = v_flex()
            // The same in both modes (the 1 px border is part of COMPACT_W), so the column never changes size.
            .w(px(INSPECTOR_W))
            .flex_none()
            .border_r_1()
            // Compact, the window's own border is the column's edge: the line would double it.
            .border_color(if compact_view { rgb(th().line_soft).opacity(0.0) } else { rgb(th().line_soft).opacity(1.0) })
            .h_full()
            .bg(rgb(th().bg))
            .child(self.page_view(compact_view, cx));

        let content = v_flex()
            .size_full()
            .bg(rgb(th().bg_deep))
            .text_color(rgb(th().text))
            .text_size(px(13.0))
            .font_family(crate::fonts::INTER_FAMILY)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this: &mut Settings, ev: &KeyDownEvent, _, cx| this.record_key(ev, cx)))
            .child(title_bar(h_flex().h_full().flex_none().children(self.update_button()).child(self.preview_toggle(compact_view, cx))))
            .child(h_flex().flex_1().min_h(px(0.0)).w_full().overflow_hidden().child(inspector).children(stage));
        // The pickers open over everything but the title bar, centred: half the window wide
        // with the preview, the column's width without it.
        let modal_max_h = viewport.height.as_f32() - TITLEBAR_H - 2.0 * MODAL_MARGIN;
        let modal_max_w = (viewport.width.as_f32() / 2.0).max(COMPACT_W - 2.0 * MODAL_MARGIN);
        let modal = self.theme_open.then(|| self.theme_modal(self.theme_cols, modal_max_w, modal_max_h, cx));
        let games = self.game_open.then(|| self.game_modal(modal_max_w, modal_max_h, cx));
        let notice = self.update_notice(cx);
        div().relative().size_full().bg(rgb(th().bg)).child(content).children(modal).children(games).children(notice)
    }
}

/// Opens the settings window. `hidden`: only gets it ready, to be shown when `SHOW_EVENT` is set.
pub fn run(hidden: bool) {
    if hidden {
        hold_window();
    }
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
            let mut fonts = vec![std::borrow::Cow::Borrowed(crate::fonts::INTER)];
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
                    crate::collector::startup_log("settings", "window opening");
                    let view = cx.new(Settings::new);
                    crate::collector::startup_log("settings", "view built");
                    let tab = view.downgrade();
                    cx.spawn(async move |cx| {
                        while cx.background_executor().spawn(async { wait_for_tab() }).await {
                            let turned = tab.update(cx, |s: &mut Settings, cx| {
                                if s.page != Page::General {
                                    s.set_page(Page::General);
                                    crate::collector::startup_log("settings", "Settings tab asked for");
                                }
                                // Nobody has seen the other page: nothing to slide from.
                                if !settings_hwnd().is_some_and(|h| unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(h).as_bool() }) {
                                    s.prev_page = None;
                                }
                                cx.notify();
                            });
                            if turned.is_err() {
                                break;
                            }
                        }
                    })
                    .detach();
                    let settings = view.clone();
                    window.spawn(cx, async move |cx| {
                        // A hidden window gets no paint messages, and it stays hidden until its page is
                        // measured: draw it here.
                        for _ in 0..5 {
                            let revealed = cx.update(|window, cx| {
                                window.draw(cx).clear(cx);
                                settings.read(cx).revealed
                            });
                            if revealed.unwrap_or(true) {
                                break;
                            }
                        }
                        if window_held() {
                            crate::collector::startup_log("settings", "ready, hidden");
                            cx.background_executor().spawn(async { wait_until_asked() }).await;
                            crate::collector::startup_log("settings", "asked for");
                        } else {
                            // Should nothing be measured, show it anyway.
                            cx.background_executor().timer(Duration::from_millis(900)).await;
                        }
                        let _ = cx.update(|window, _| show_window(window));
                    })
                    .detach();
                    cx.new(|cx| Root::new(view, window, cx))
                },
            )
            .detach_and_log_err(cx);
            if !window_held() {
                cx.activate(true);
            }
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
    fn open_settings(
        cx: &mut TestAppContext,
        size_px: (f32, f32),
        compact: bool,
        page: Page,
        theme_open: bool,
    ) -> (gpui::Entity<Settings>, &mut VisualTestContext) {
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

    /// The bounds of a style's tile in the open picker.
    fn tile(cx: &mut VisualTestContext, name: &str) -> gpui::Bounds<gpui::Pixels> {
        cx.debug_bounds(Box::leak(name.to_string().into_boxed_str())).unwrap_or_else(|| panic!("no tile {name}"))
    }

    fn click(cx: &mut VisualTestContext, at: gpui::Bounds<gpui::Pixels>) {
        cx.simulate_click(at.center(), gpui::Modifiers::none());
        draw(cx);
        cx.executor().advance_clock(Duration::from_millis(400));
        draw(cx);
    }

    #[gpui::test]
    fn the_shapes_can_be_picked_and_the_preview_is_as_big_as_the_stage_takes_it_to_be(cx: &mut TestAppContext) {
        let _one_at_a_time = serial();
        let (settings, cx) = open_settings(cx, (1280.0, 900.0), false, Page::Widgets, false);
        let tiles = |cx: &mut VisualTestContext| ["shape-card", "shape-bar"].map(|name| tile(cx, name));
        let first = tiles(cx);
        assert!(first[0].right() <= first[1].left() && first[0].top() == first[1].top(), "{first:?}");
        for (at, style) in [(first[1], PanelStyle::Bar), (first[0], PanelStyle::Card)] {
            click(cx, at);
            // The change runs by the real clock.
            std::thread::sleep(Duration::from_millis(340));
            draw(cx);
            let (cfg, k) = settings.read_with(cx, |s, _| (s.cfg.clone(), s.screen.k));
            assert_eq!(cfg.style, style);
            assert_eq!(tiles(cx), first, "the tiles stay put");
            let shown = cx.debug_bounds("preview-panel").expect("the preview").size;
            let (w, h) = cfg.panel_size();
            assert!((shown.height.as_f32() - h * k).abs() < 1.5 && (shown.width.as_f32() - w * k).abs() < 1.5, "{style:?}: {shown:?}, {w} x {h} at {k}");
        }
    }

    #[gpui::test]
    fn a_dragged_row_moves_in_the_list_and_the_others_make_way(cx: &mut TestAppContext) {
        let _serial = serial();
        let (settings, cx) = open_settings(cx, WINDOW_SIZE, false, Page::Widgets, false);
        settings.update(cx, |s: &mut Settings, cx| {
            s.cfg.style = PanelStyle::Bar;
            cx.notify();
        });
        draw(cx);
        let order = settings.read_with(cx, |s, _| s.cfg.bar_order());
        assert_eq!(order[..3], [BarGroup::Api, BarGroup::Fps, BarGroup::Frame]);
        let rows = [cx.debug_bounds("figure-api").unwrap(), cx.debug_bounds("figure-fps").unwrap(), cx.debug_bounds("figure-frame").unwrap()];
        let ticked = settings.read_with(cx, |s, _| s.cfg.group_on(BarGroup::Api));
        let from = point(rows[0].left() + px(60.0), rows[0].center().y);
        cx.simulate_mouse_down(from, MouseButton::Left, gpui::Modifiers::none());
        draw(cx);
        let by = rows[2].top() - rows[0].top();
        // Off the list to the side: it only goes up and down.
        for i in 1..=8 {
            cx.simulate_mouse_move(from + point(px(200.0), by) * (i as f32 / 8.0), MouseButton::Left, gpui::Modifiers::none());
            draw(cx);
        }
        assert_eq!(cx.debug_bounds("figure-api").unwrap().origin, rows[2].origin, "under the pointer");
        std::thread::sleep(Duration::from_millis(320));
        draw(cx);
        assert_eq!(cx.debug_bounds("figure-fps").unwrap().origin, rows[0].origin, "the others have moved up");
        cx.simulate_mouse_up(from + point(px(0.0), by), MouseButton::Left, gpui::Modifiers::none());
        std::thread::sleep(Duration::from_millis(320));
        draw(cx);
        assert_eq!(cx.debug_bounds("figure-api").unwrap().origin, rows[2].origin);
        settings.read_with(cx, |s, _| {
            assert_eq!(s.cfg.bar_order()[..3], [BarGroup::Fps, BarGroup::Frame, BarGroup::Api]);
            assert_eq!(s.cfg.group_on(BarGroup::Api), ticked, "letting go is no click");
            assert_eq!(Config::load().bar_order(), s.cfg.bar_order());
        });
        // A plain click still switches a figure.
        let lows = cx.debug_bounds("figure-lows").unwrap();
        cx.simulate_click(point(lows.left() + px(60.0), lows.center().y), gpui::Modifiers::none());
        settings.read_with(cx, |s, _| assert_eq!(s.cfg.group_on(BarGroup::Lows), Some(true)));
    }

    /// Drags the stats panel from where it is, by the point `hold` of the way along it, to `to` (units on the mock
    /// screen) and drops it there.
    fn drag_panel(settings: &gpui::Entity<Settings>, cx: &mut VisualTestContext, hold: f32, to: (f32, f32)) -> Config {
        let (from, to) = settings.read_with(cx, |s, _| {
            let (sc, (w, h)) = (s.screen, s.cfg.panel_size());
            let (x, y) = sc.origin(Part::Panel, &s.cfg);
            // The stage is beside the settings column.
            let at = |x: f32, y: f32| point(px(COMPACT_W + sc.left + x * sc.k), px(sc.top + y * sc.k));
            (at(x + hold * w, y + h / 2.0), at(to.0, to.1))
        });
        cx.simulate_mouse_down(from, MouseButton::Left, gpui::Modifiers::none());
        for i in 1..=8 {
            cx.simulate_mouse_move(from + (to - from) * (i as f32 / 8.0), MouseButton::Left, gpui::Modifiers::none());
            draw(cx);
        }
        cx.simulate_mouse_up(to, MouseButton::Left, gpui::Modifiers::none());
        // The widgets glide by the real clock.
        std::thread::sleep(Duration::from_millis(320));
        draw(cx);
        settings.read_with(cx, |s, _| s.cfg.clone())
    }

    #[gpui::test]
    fn a_bar_dragged_to_an_edge_becomes_a_notch_and_comes_off_again(cx: &mut TestAppContext) {
        let _one_at_a_time = serial();
        let (settings, cx) = open_settings(cx, (1280.0, 900.0), false, Page::Widgets, false);
        settings.update(cx, |s, cx| {
            (s.cfg.style, s.cfg.bar_y) = (PanelStyle::Bar, 0.5);
            cx.notify();
        });
        draw(cx);
        let near = drag_panel(&settings, cx, 0.5, (800.0, 45.0));
        assert_eq!((near.notched(), near.panel_spot()), (false, (0.5, 0.0)), "near the edge it is still a Bar");
        let top = drag_panel(&settings, cx, 0.5, (800.0, 5.0));
        assert_eq!((top.notched(), top.panel_spot()), (true, (0.5, 0.0)));
        assert_eq!(top.bar_groups(), near.bar_groups());
        // Along the edge, held at its side, to a corner of the bottom one.
        let corner = drag_panel(&settings, cx, 0.9, (1590.0, 890.0));
        assert_eq!((corner.notched(), corner.panel_spot()), (true, (1.0, 1.0)));
        let shown = cx.debug_bounds("preview-panel").expect("the preview");
        let sc = settings.read_with(cx, |s, _| s.screen);
        assert!((shown.right().as_f32() - (COMPACT_W + sc.left + sc.w * sc.k)).abs() < 1.5 && (shown.bottom().as_f32() - (sc.top + sc.h * sc.k)).abs() < 1.5, "{shown:?} is not in the corner");
        let off = drag_panel(&settings, cx, 0.5, (800.0, 450.0));
        assert_eq!((off.notched(), off.panel_spot()), (false, (0.5, 0.5)));
        assert_eq!((off.notch_x, off.notch_bottom), (1.0, true), "the Notch keeps its own spot");
    }

    #[gpui::test]
    fn widgets_swap_places_or_make_room_when_one_is_dropped_on_them(cx: &mut TestAppContext) {
        let _one_at_a_time = serial();
        let (settings, cx) = open_settings(cx, (1280.0, 900.0), false, Page::Widgets, false);
        settings.update(cx, |s, cx| {
            (s.cfg.pacing.shown, s.cfg.latency.shown) = (true, true);
            cx.notify();
        });
        draw(cx);
        let apart = |settings: &gpui::Entity<Settings>, cx: &mut VisualTestContext| {
            settings.read_with(cx, |s, _| {
                for (a, b) in [(Part::Panel, Part::Pacing), (Part::Panel, Part::Latency), (Part::Pacing, Part::Latency)] {
                    assert!(!s.screen.overlap(a, b, &s.cfg), "{a:?} covers {b:?}");
                }
            })
        };
        // From the top left onto frame pacing, at the bottom right: they swap.
        let to = drag_panel(&settings, cx, 0.5, (1500.0, 800.0));
        assert_eq!((to.panel_spot(), (to.pacing.pos_x, to.pacing.pos_y)), ((1.0, 1.0), (0.0, 0.0)));
        assert_eq!((to.latency.pos_x, to.latency.pos_y), (0.0, 1.0), "what is not in the way stays");
        apart(&settings, cx);
        // Onto latency, over where frame pacing is too.
        drag_panel(&settings, cx, 0.5, (200.0, 450.0));
        apart(&settings, cx);
        // A click moves nothing.
        let before = settings.read_with(cx, |s, _| s.cfg.clone());
        let at = cx.debug_bounds("preview-panel").expect("the preview");
        click(cx, at);
        assert_eq!(settings.read_with(cx, |s, _| s.cfg.clone()), before);
    }

    #[gpui::test]
    fn the_list_of_figures_stays_put_as_the_shape_changes(cx: &mut TestAppContext) {
        let _one_at_a_time = serial();
        let (settings, cx) = open_settings(cx, (341.0, 1000.0), true, Page::Widgets, false);
        let mut rows = |style: PanelStyle| {
            let list = settings.update(cx, |s, cx| {
                s.cfg.style = style;
                cx.notify();
                s.cfg.group_list()
            });
            draw(cx);
            list.into_iter().map(|g| tile(cx, &format!("figure-{}", g.key()))).collect::<Vec<_>>()
        };
        let card = rows(PanelStyle::Card);
        let mut lines: Vec<_> = card.iter().map(|r| r.top()).collect();
        lines.sort_by(|a, b| a.as_f32().total_cmp(&b.as_f32()));
        lines.dedup();
        let bar = rows(PanelStyle::Bar);
        assert_eq!(bar.iter().map(|r| r.top()).collect::<Vec<_>>(), lines, "as many lines, in the same places, so the window keeps its height");
        assert!(card.iter().enumerate().all(|(i, a)| card[..i].iter().all(|b| !a.intersects(b))), "{card:?}");
        // The last one, in the Bar alone.
        click(cx, bar[bar.len() - 1]);
        let after = settings.read_with(cx, |s, _| s.cfg.clone());
        assert_eq!((after.bar_limit, after.show_verdict), (false, true));
    }

    #[gpui::test]
    fn the_fps_row_picks_which_frame_rate_shows_in_both_shapes(cx: &mut TestAppContext) {
        let _one_at_a_time = serial();
        let (settings, cx) = open_settings(cx, (341.0, 1000.0), true, Page::Widgets, false);
        for style in PanelStyle::ALL {
            settings.update(cx, |s, cx| {
                s.cfg.style = style;
                cx.notify();
            });
            draw(cx);
            for want in [FpsShown::Screen, FpsShown::Real, FpsShown::Both] {
                let at = cx.debug_bounds("fps-kind").expect("the FPS row's box");
                click(cx, at);
                assert_eq!(settings.read_with(cx, |s, _| s.cfg.fps_shown), want, "{style:?}");
            }
        }
    }

    #[gpui::test]
    fn the_window_keeps_its_height_while_the_shape_changes(cx: &mut TestAppContext) {
        let _one_at_a_time = serial();
        let (settings, cx) = open_settings(cx, (1280.0, 900.0), false, Page::Widgets, false);
        let before = settings.read_with(cx, |s, _| s.page_content_h.get());
        for name in ["shape-bar", "shape-card"] {
            let at = tile(cx, name);
            click(cx, at);
            for _ in 0..8 {
                std::thread::sleep(Duration::from_millis(40));
                draw(cx);
                assert_eq!(settings.read_with(cx, |s, _| s.page_content_h.get()), before, "{name}");
            }
        }
    }

    #[gpui::test]
    fn a_dragged_widget_jumps_onto_a_spot_and_comes_loose_again(cx: &mut TestAppContext) {
        let _one_at_a_time = serial();
        let (settings, cx) = open_settings(cx, (1280.0, 900.0), false, Page::Widgets, false);
        let (screen, cfg) = settings.read_with(cx, |s, _| (s.screen, s.cfg.clone()));
        let there = Config { pos_x: 1.0, pos_y: 0.0, ..cfg };
        let (x, y) = screen.origin(Part::Panel, &there);
        settings.update(cx, |s, _| {
            s.screen = screen;
            let from = screen.origin(Part::Panel, &s.cfg);
            s.pick_up(Part::Panel, from);
            let mut on = |dx: f32| {
                s.drag_to((x - dx, y));
                s.drag.as_ref().expect("the drag").on_spot
            };
            assert_eq!([200.0, 60.0, 30.0, 60.0, 80.0].map(&mut on), [false, false, true, true, false]);
            // The overlay went along, and goes back if the widget is taken back.
            let file = |s: &Settings| { let c = Config::load_from(&s.path); (c.pos_x, c.pos_y) };
            assert_eq!((file(s), s.cfg.pos_x), ((1.0, 0.0), 0.0));
            s.drag_to(from);
            assert_eq!(file(s), (0.0, 0.0));
        });
    }

    #[gpui::test]
    fn a_figures_box_changes_what_it_counts_and_shows_only_while_the_figure_does(cx: &mut TestAppContext) {
        let _one_at_a_time = serial();
        let (settings, cx) = open_settings(cx, (341.0, 800.0), true, Page::Widgets, false);
        settings.update(cx, |s, cx| {
            (s.cfg.style, s.cfg.bar_notch) = (PanelStyle::Bar, false);
            cx.notify();
        });
        draw(cx);
        let at = cx.debug_bounds("vram-kind").expect("the VRAM row's box");
        click(cx, at);
        let cfg = settings.read_with(cx, |s, _| s.cfg.clone());
        assert!(cfg.bar_vram_system, "the box did not change what VRAM counts");
        assert_eq!(cfg.bar_group_on(BarGroup::Vram), Some(true), "the click went through to the row");
        settings.update(cx, |s, cx| {
            s.cfg.toggle_bar_group(BarGroup::Vram);
            cx.notify();
        });
        draw(cx);
        assert!(cx.debug_bounds("vram-kind").is_none(), "a figure that is off still has its box");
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
