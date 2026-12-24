//! Kasumi's settings window, drawn with GPUI. It runs in its own process, started by `Kasumi.exe`
//! with `--settings` (or directly with `Kasumi.exe --settings`).
//!
//! The window holds the settings. Beside it, in a window of its own that moves with it (see `dock`), a preview shows the
//! overlay with sample data where it will sit on the game's monitor. Changes are written to the shared config file as soon
//! as they are made, and the running overlay applies them live.

mod backdrop;
mod controls;
mod dock;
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
use backdrop::Behind;
use controls::*;
use dock::*;
use pages::*;
use preview::*;
use preview_bar::*;
use crate::shown::{Fade, Shown};
use stage::*;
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

/// The settings window's width.
const INSPECTOR_W: f32 = 340.0;


/// Corner radius of the cards and rows in the column.
const RADIUS: f32 = 8.0;

/// The window's first height.
const WINDOW_H: f32 = TITLEBAR_H + 107.0 + GENERAL_H + 32.0;

/// How tall the Settings tab's content is, the taller of the two (a test holds it to that).
const GENERAL_H: f32 = 633.0;

/// The settings column's pages, picked with the tabs on top.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    /// Show in game and the widgets, the selected one opened up with its options.
    Widgets,
    /// Opacity, hotkeys and app behaviour.
    General,
    /// The colour themes, opened from General: it has no tab of its own.
    Themes,
}

impl Page {
    /// Those with a tab.
    const TABS: [Page; 2] = [Page::Widgets, Page::General];

    /// The tab that is lit while it shows.
    fn of_tab(self) -> Page {
        if self == Page::Themes { Page::General } else { self }
    }

    fn tab(self) -> &'static str {
        match self {
            Page::Widgets => "Widgets",
            Page::General | Page::Themes => "Settings",
        }
    }

    /// Its icon.
    fn icon(self) -> &'static str {
        match self {
            Page::Widgets => "dashboard",
            Page::General | Page::Themes => "tune",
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
            Part::Panel => th().stats_panel(),
            // Not green: that is the overlay's own switch.
            Part::Pacing => th().pacing_widget(),
            Part::Latency => th().latency_widget(),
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
    /// The stats panel's figures on their way in and out.
    shown: Shown,
    /// Whole widgets on their way in and out, in the preview.
    part_fades: [Fade; 3],
    /// The panel's figures changing places, in the preview and in their list, and the row being dragged there.
    panel_slides: Slides<BarGroup>,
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
    /// The game picker is folding up: still drawn (and open) until it has.
    game_closing: bool,
    /// What the overlay follows now and lately (see `crate::status`), read twice a second.
    live: crate::status::Live,
    /// Programs' icons by executable path, loaded once each; None when there is none.
    exe_icons: std::collections::HashMap<String, Option<std::sync::Arc<gpui::Image>>>,
    /// Whether the game picker is open, under the game's card.
    game_open: bool,
    /// The menu of the Bar's styles (from a right click on the Bar): where it is on the preview's stage, whether it is
    /// open, and how far it shows.
    style_menu: (f32, f32),
    style_open: bool,
    style_fade: crate::shown::Fade,
    /// When the Bar last changed its style, for the old one to fade into the new.
    look_since: Option<std::time::Instant>,
    /// Executables of the processes running now, refreshed while the game picker is open.
    running_exes: Vec<String>,
    game_anim: usize,
    game_fold: games::Fold,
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
    /// Each switch on its way after a click. One drawn for the first time is simply there.
    switches: std::cell::RefCell<std::collections::HashMap<(&'static str, usize), Fade>>,
    /// Scroll position of the open page.
    page_scroll: gpui::ScrollHandle,
    focus: FocusHandle,
    /// The side the preview is on, or would come out on.
    side: Side,
    /// True while the preview comes out or vanishes.
    sliding: bool,
    /// The preview button's icon on its way.
    panel_turn: std::cell::Cell<PanelTurn>,
    /// Its corner being dragged.
    pull: Option<Pull>,
    /// Where the preview was last drawn in its window.
    stage_at: (f32, f32),
    /// Whether the preview's window is hooked to this one yet (see `hook_preview`).
    hooked: bool,
    /// Whether the window's size rules are hooked in yet (see `install_size_rules`).
    size_rules: bool,
    /// Where the page area starts down the window, and the height of what is in it, as last laid
    /// out: the window takes the height its tallest page needs. The page's top doesn't move with
    /// the window's height, so the height aimed for doesn't chase the window's own resizes.
    page_top: std::rc::Rc<std::cell::Cell<f32>>,
    page_content_h: std::rc::Rc<std::cell::Cell<f32>>,
    /// Each page's content height when last shown.
    page_heights: [f32; 3],
    /// The page the measured content height belongs to: the height read at a render was laid out in
    /// the one before, so it counts for the page shown then.
    measured_page: usize,
    /// The height last asked of the window, so it is asked once.
    fit_h: f32,
    _slide: Option<gpui::Task<()>>,
    /// The window easing to a new height.
    _fit: Option<gpui::Task<()>>,
    _subs: Vec<Subscription>,
    _poll: gpui::Task<()>,
    _update_check: gpui::Task<()>,
    _update_pulse: gpui::Task<()>,
    _follow_wallpaper: gpui::Task<()>,
    _follow_game: gpui::Task<()>,
    /// The desktop's wallpaper, on the preview's screen; None leaves that plain and dark.
    wallpaper: Option<std::sync::Arc<gpui::Image>>,
    /// A picture of the followed game, there instead, and its process.
    game_picture: Option<(u32, std::sync::Arc<gpui::Image>)>,
    /// The one that shows, and the one it fades in over.
    behind: Behind,
    /// A newer release than this build, once the check found one.
    update: Option<crate::update::Release>,
    /// The notice about it is showing; closing it leaves the title bar icon.
    update_toast: bool,
    /// Whether it was showing when last drawn, and when that changed.
    toast_turn: (bool, Option<std::time::Instant>),
    /// When a click led to the update card, which lights up for it.
    card_flash: Option<std::time::Instant>,
    /// When the title bar's update icon last pulsed, and whether the pointer was on it.
    update_pulse: Option<(std::time::Instant, bool)>,
    /// The widget clicked in the preview, and when: its card's icon does the same.
    part_flash: Option<(Part, std::time::Instant)>,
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
        // The update icon pulses now and then, and all the while the pointer is on it.
        let update_pulse = cx.spawn(async move |this, cx| {
            while this.update(cx, |t: &mut Settings, cx| t.pulse_update_icon(cx)).is_ok() {
                cx.background_executor().timer(updates::PULSE_EVERY).await;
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
                    if !window_seen() {
                        crate::update::announce(&r.version);
                    }
                    t.update_toast = true;
                    t.update = Some(r);
                    cx.notify();
                    // The toast rolls out once the window is seen; showing it does not draw it again by itself.
                    cx.spawn(async move |this, cx| {
                        while !window_seen() {
                            cx.background_executor().timer(Duration::from_millis(300)).await;
                        }
                        let _ = this.update(cx, |_: &mut Settings, cx| cx.notify());
                    })
                    .detach();
                }
            });
            if alive.is_err() {
                break;
            }
            cx.background_executor().timer(std::time::Duration::from_secs(24 * 3600)).await;
        });
        Settings {
            cfg,
            _follow_wallpaper: Self::follow_wallpaper(cx),
            _follow_game: Self::follow_game(cx),
            wallpaper: None,
            game_picture: None,
            behind: Behind::default(),
            path: Config::path(),
            selected: Part::Panel,
            switch_moved: [false; 4],
            // KASUMI_OPEN=themes or games opens that picker at launch (development builds only).
            page: if cfg!(debug_assertions) && std::env::var("KASUMI_OPEN").is_ok_and(|v| v == "themes") { Page::Themes } else { Page::Widgets },
            drag: None,
            glides: [None; 3],
            landing_glide: None,
            shape_since: None,
            flips: Flips::default(),
            shown: Shown::default(),
            part_fades: Default::default(),
            panel_slides: Slides::default(),
            row_slides: Slides::default(),
            row_drag: None,
            row_lifted: None,
            row_dropped: false,
            screen: ScreenRect::default(),
            error: None,
            recording: None,
            game_closing: false,
            live: crate::status::Live::load(),
            exe_icons: Default::default(),
            style_menu: (0.0, 0.0),
            style_open: false,
            style_fade: crate::shown::Fade::hidden(),
            look_since: None,
            game_open: cfg!(debug_assertions) && std::env::var("KASUMI_OPEN").is_ok_and(|v| v == "games"),
            running_exes: Vec::new(),
            game_anim: 0,
            game_fold: games::Fold::new(cfg!(debug_assertions) && std::env::var("KASUMI_OPEN").is_ok_and(|v| v == "games")),
            confirm_reset: false,
            prev_page: None,
            revealed: false,
            switches: Default::default(),
            page_changed: std::time::Instant::now(),
            page_turn: 0,
            page_scroll: gpui::ScrollHandle::new(),
            focus: cx.focus_handle(),
            side: Side::Right,
            sliding: false,
            panel_turn: std::cell::Cell::new(PanelTurn::new(!Config::load().compact)),
            pull: None,
            stage_at: (0.0, 0.0),
            hooked: false,
            size_rules: false,
            page_top: Default::default(),
            page_content_h: Default::default(),
            // The window opens as tall as its tallest tab needs, rather than growing the first time that is looked at.
            page_heights: [0.0, GENERAL_H, 0.0],
            measured_page: 0,
            fit_h: 0.0,
            _slide: None,
            _fit: None,
            _subs: Vec::new(),
            _poll: poll,
            _update_check: update_check,
            _update_pulse: update_pulse,
            update: None,
            update_toast: false,
            toast_turn: (false, None),
            card_flash: None,
            update_pulse: None,
            part_flash: None,
            update_state: UpdateState::Idle,
            bar_shown: 0.0,
            bar_full: false,
            hovers: Default::default(),
        }
    }

    /// How far a switch has come to `on`, 0 (off) to 1 (on) at an even pace.
    fn switch_at(&self, id: &'static str, n: usize, on: bool) -> f32 {
        self.switches.borrow_mut().entry((id, n)).or_default().way(on, std::time::Instant::now())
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

    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cfg = Config { compact: self.cfg.compact, ..Config::default() };
        crate::theme::set("");
        style_scrollbar(cx);
        self.save();
        self.settle_preview(window, cx);
        cx.notify();
    }

    /// Takes a key press: Esc closes an open menu; the theme page's keys; or while a hotkey is being recorded, Esc
    /// cancels, Backspace or Delete clears the key, a combination that can be a hotkey becomes it.
    fn record_key(&mut self, ev: &KeyDownEvent, window: &Window, cx: &mut Context<Self>) {
        if self.style_open && ev.keystroke.key == "escape" {
            self.style_open = false;
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.game_open && ev.keystroke.key == "escape" {
            self.close_games(cx);
            cx.stop_propagation();
            return;
        }
        if self.recording.is_none() && self.page == Page::Themes {
            let k = &ev.keystroke;
            let plain = !(k.modifiers.control || k.modifiers.alt || k.modifiers.platform);
            if plain && self.theme_key(k.key.as_str(), window, cx) {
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
        edge();
        let turn = self.panel_turn.get().towards(!self.cfg.compact, self.side);
        self.panel_turn.set(turn);
        if turn.moving() || self.card_lit() || self.game_fold.moving() {
            window.request_animation_frame();
        }
        // The update bar follows the download, which runs on another thread.
        if matches!(self.update_state, UpdateState::Installing | UpdateState::Restarting) {
            window.request_animation_frame();
        }
        // Keep drawing while a hover fade runs, one draw past its end so it settles on the final colour.
        if self.hovers.values().any(|h| h.since.elapsed() < Duration::from_millis(HOVER_MS + 40)) {
            window.request_animation_frame();
        }
        let viewport = window.viewport_size();
        if !self.size_rules {
            self.size_rules = install_size_rules();
        }
        self.hook_preview(window, cx);
        self.fit_to_page(viewport, window, cx);
        self.step_slides();
        if self.shape_turning() || self.flips.moving() || self.shown.moving() || self.row_slides.moving() {
            window.request_animation_frame();
        }
        let content = v_flex()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this: &mut Settings, ev: &KeyDownEvent, window, cx| this.record_key(ev, window, cx)))
            .child(title_bar(self.update_icon(cx), self.preview_toggle(cx)))
            .child(div().flex_1().min_h(px(0.0)).w_full().overflow_hidden().child(self.page_view(cx)));
        // Drawing the page is what starts a switch, so only now is it known whether one is moving.
        if self.switches.borrow().values().any(Fade::moving) || self.update_pulse.is_some_and(|(b, _)| b.elapsed() < updates::PULSE + Duration::from_millis(40)) {
            window.request_animation_frame();
        }
        let notice = self.update_notice(window, cx);
        // The font is the notice's too.
        div()
            .relative()
            .size_full()
            .bg(rgb(th().bg))
            .text_color(rgb(th().text))
            .text_size(px(13.0))
            .font_family(crate::fonts::INTER_FAMILY)
            .child(content)
            .children(notice)
    }
}

/// Opens the settings window. `hidden`: only gets it ready, to be shown when `SHOW_EVENT` is set.
pub fn run(hidden: bool) {
    // Kasumi 0.2 set this for its own window, and a copy it starts after an update inherits it. With it the preview's
    // window can't be see-through: it gets a black edge. Nothing else runs yet that could read the environment.
    unsafe { std::env::remove_var("GPUI_DISABLE_DIRECT_COMPOSITION") };
    if hidden {
        hold_window();
    }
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
            // Where it and the preview beside it are in the middle of the screen together.
            let mut bounds = Bounds::centered(None, size(px(INSPECTOR_W + 720.0), px(WINDOW_H)), cx);
            bounds.size.width = px(INSPECTOR_W);
            let view = cx.new(Settings::new);
            crate::collector::startup_log("settings", "view built");
            let settings = view.clone();
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    // Shown once it has its height (see `Settings::revealed`).
                    show: false,
                    // A click in the preview, which then has the focus, moves things here too.
                    inactive_frame_interval: None,
                    window_min_size: Some(size(px(INSPECTOR_W), px(TITLEBAR_H + 120.0))),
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
                    window.on_window_should_close(cx, |_, cx| {
                        if Config::load().quits_on_close() {
                            save_window_position();
                            crate::quit::ask_all();
                            // The preview's window would keep it running.
                            cx.quit();
                            return true;
                        }
                        // Kept running, hidden: opening it again from the tray is then instant.
                        hide_window();
                        false
                    });
                    crate::collector::startup_log("settings", "window opening");
                    // It hears the keys from the start, also when the first click is in the preview, whose keys come here.
                    let focus = view.read(cx).focus.clone();
                    window.focus(&focus, cx);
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
                                // From the notification, or on the way past it: the card is right there, no toast needed.
                                if s.update_toast {
                                    s.update_toast = false;
                                    s.point_at_card();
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
            open_preview(settings, cx);
            if !window_held() {
                cx.activate(true);
            }
        });
}

// The tests read element bounds with debug_bounds, which records nothing without debug_assertions.
#[cfg(all(test, debug_assertions))]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext, px, size};
    use proptest::prelude::*;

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

    const SIZE: (f32, f32) = (INSPECTOR_W, WINDOW_H);

    /// Opens the real settings view at `size_px`, with a fresh default config.
    fn open_settings(
        cx: &mut TestAppContext,
        size_px: (f32, f32),
        page: Page,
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
            s.cfg.theme = String::new();
            s.page = page;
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


    /// The bounds of a style's tile in the open picker.
    fn tile(cx: &mut VisualTestContext, name: &str) -> gpui::Bounds<gpui::Pixels> {
        cx.debug_bounds(Box::leak(name.to_string().into_boxed_str())).unwrap_or_else(|| panic!("no tile {name}"))
    }

    /// Anything of the page still on its way.
    fn moving(s: &Settings) -> bool {
        s.shape_turning() || s.flips.moving() || s.shown.moving() || s.row_slides.moving() || s.game_fold.moving() || s.switches.borrow().values().any(Fade::moving)
    }

    #[derive(Clone, Debug)]
    enum Step {
        Click(&'static str),
        /// A figure's row dragged onto another's.
        Drag(usize, usize),
        Escape,
        /// Lets it all come to rest first; the other steps follow at once, half way through whatever moves.
        Rest,
    }

    fn step() -> impl Strategy<Value = Step> {
        let click = |names: &[&'static str]| proptest::sample::select(names.to_vec()).prop_map(Step::Click);
        prop_oneof![
            4 => click(&["overlay-power", "shape-card", "shape-bar", "fps-kind", "frame-kind", "vram-kind", "ram-kind"]),
            4 => proptest::sample::select(BarGroup::ALL.to_vec()).prop_map(|g| Step::Click(Box::leak(format!("figure-{}", g.key()).into_boxed_str()))),
            2 => click(&["tab-0", "tab-1", "game-button", "theme-button", "theme-row-1", "theme-row-4", "theme-back"]),
            2 => (0..9usize, 0..9usize).prop_map(|(a, b)| Step::Drag(a, b)),
            1 => Just(Step::Escape),
            2 => Just(Step::Rest),
        ]
    }

    /// Draws only the frames the page asks for, as on the screen, until it asks for none. Then nothing may be on its way:
    /// it would stay there half done.
    fn rest(settings: &gpui::Entity<Settings>, cx: &mut VisualTestContext) {
        cx.executor().advance_clock(Duration::from_millis(400));
        cx.run_until_parked();
        let until = std::time::Instant::now() + Duration::from_secs(3);
        while cx.update(|window, cx| window.simulate_next_frame(cx)) > 0 {
            assert!(std::time::Instant::now() < until, "it never comes to rest");
            std::thread::sleep(Duration::from_millis(15));
            draw(cx);
        }
        assert!(!settings.read_with(cx, |s, _| moving(s)), "it stopped drawing half way through a change");
    }

    #[gpui::property_test(config = ProptestConfig { cases: 12, max_shrink_iters: 60, failure_persistence: None, ..Default::default() })]
    fn any_run_of_clicks_and_drags_does_what_it_says(cx: &mut TestAppContext, #[strategy = proptest::collection::vec(step(), 1..25)] steps: Vec<Step>) {
        let _one_at_a_time = serial();
        let (settings, cx) = open_settings(cx, SIZE, Page::Widgets);
        for step in steps {
            let (before, page, open, still) = settings.read_with(cx, |s, _| (s.cfg.clone(), s.page, s.game_open, !moving(s)));
            let mut want = before.clone();
            match step {
                Step::Click(name) => {
                    let Some(at) = cx.debug_bounds(name).map(|b| b.center()) else { continue };
                    // On the open picker itself: another matter.
                    if cx.debug_bounds("game-picker").is_some_and(|p| p.contains(&at)) {
                        continue;
                    }
                    cx.simulate_click(at, gpui::Modifiers::none());
                    draw(cx);
                    // Under the open picker a click only closes that.
                    let mut want_page = page;
                    if !open {
                        match name {
                            "overlay-power" => want.enabled = !want.enabled,
                            "shape-card" => want.style = PanelStyle::Card,
                            "shape-bar" => want.style = PanelStyle::Bar,
                            "fps-kind" => want.fps_shown = want.fps_shown.next(),
                            "frame-kind" => want.bar_frame_hitch = !want.bar_frame_hitch,
                            "vram-kind" => want.bar_vram_system = !want.bar_vram_system,
                            "ram-kind" => want.bar_ram_system = !want.bar_ram_system,
                            "tab-0" => want_page = Page::TABS[0],
                            "tab-1" => want_page = Page::TABS[1],
                            "theme-button" => want_page = Page::Themes,
                            "theme-back" => want_page = Page::General,
                            "theme-row-1" => want.theme = crate::theme::list()[1].0.to_string(),
                            "theme-row-4" => want.theme = crate::theme::list()[4].0.to_string(),
                            _ => {
                                if let Some(g) = BarGroup::ALL.into_iter().find(|g| name.ends_with(&format!("-{}", g.key()))) {
                                    want.toggle_group(g);
                                }
                            }
                        }
                    }
                    let (cfg, page) = settings.read_with(cx, |s, _| (s.cfg.clone(), s.page));
                    // While the list of figures changes, a row can be half closed, with another in its place.
                    let sure = still || matches!(name, "overlay-power" | "shape-card" | "shape-bar");
                    if sure {
                        assert!(cfg == want && page == want_page, "{name}: {page:?} {cfg:?}");
                    }
                }
                Step::Drag(a, b) => {
                    let rows = before.movable();
                    let (from, to) = (rows[a % rows.len()], rows[b % rows.len()]);
                    if open || !still || from == to || page != Page::Widgets {
                        continue;
                    }
                    let [a, b] = [from, to].map(|g| tile(cx, &format!("figure-{}", g.key())).center());
                    cx.simulate_mouse_down(a, MouseButton::Left, gpui::Modifiers::none());
                    for i in 1..=4 {
                        cx.simulate_mouse_move(a + (b - a) * (i as f32 / 4.0), MouseButton::Left, gpui::Modifiers::none());
                        draw(cx);
                    }
                    cx.simulate_mouse_up(b, MouseButton::Left, gpui::Modifiers::none());
                    draw(cx);
                    want.move_group(from, to);
                    let cfg = settings.read_with(cx, |s, _| s.cfg.clone());
                    assert_eq!(cfg.movable(), want.movable(), "{from:?} onto {to:?}");
                    assert!(cfg.group_list().iter().all(|g| cfg.group_on(*g) == want.group_on(*g)), "letting go is no click");
                }
                Step::Escape => {
                    cx.update(|window, cx| settings.update(cx, |s, cx| window.focus(&s.focus, cx)));
                    cx.simulate_keystrokes("escape");
                    draw(cx);
                    assert!(settings.read_with(cx, |s, _| s.cfg == before && s.page != Page::Themes), "Esc leaves the themes, and changes nothing");
                }
                Step::Rest => rest(&settings, cx),
            }
            // The overlay reads the file: it has to say the same at any moment.
            settings.read_with(cx, |s, _| assert_eq!(Config::load_from(&s.path), s.cfg));
            if settings.read_with(cx, |s, _| s.page) != page {
                settings.update(cx, |s, cx| {
                    s.prev_page = None;
                    cx.notify();
                });
                draw(cx);
            }
        }
        rest(&settings, cx);
        settings.read_with(cx, |s, _| {
            assert_eq!(s.page_content_h.get(), GENERAL_H, "{:?} is as tall as the others", s.page);
            assert_eq!(s.switch_at("enabled", 0, s.cfg.enabled), s.cfg.enabled as u8 as f32, "the switch shows something else");
            assert!(s.cfg.group_list().into_iter().all(|g| s.shown.seen(&s.cfg, g) == s.cfg.group_on(g).unwrap_or(true) as u8 as f32));
        });
        crate::theme::set("");
    }
}
