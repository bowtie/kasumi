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

    /// Takes a key press: the theme page's keys, or while a hotkey is being recorded, Esc
    /// cancels, Backspace or Delete clears the key, a combination that can be a hotkey becomes it.
    fn record_key(&mut self, ev: &KeyDownEvent, window: &Window, cx: &mut Context<Self>) {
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
    use super::dock::tests::preview_window;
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
        let (settings, cx) = open_settings(cx, SIZE, Page::General);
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
    fn the_icon_beside_the_version_leads_to_the_update(cx: &mut TestAppContext) {
        let _one_at_a_time = serial();
        let (settings, cx) = open_settings(cx, SIZE, Page::Widgets);
        assert!(cx.debug_bounds("update-button").is_none(), "nothing to update to yet");
        settings.update(cx, |s, cx| {
            s.update = Some(crate::update::Release { version: "9.9".into(), url: String::new(), exe_url: None, sha_url: None });
            cx.notify();
        });
        draw(cx);
        let at = |cx: &mut VisualTestContext, name: &'static str| cx.debug_bounds(name).expect(name);
        let (version, button, preview) = (at(cx, "title-version"), at(cx, "update-button"), at(cx, "preview-toggle"));
        assert!(version.right() <= button.left() && button.right() <= preview.left(), "{version:?} {button:?} {preview:?}");
        click(cx, button);
        assert_eq!(settings.read_with(cx, |s, _| s.page), Page::General);
        // The notice drops out from under the title bar, and closing it takes it away.
        settings.update(cx, |s, cx| {
            s.update_toast = true;
            cx.notify();
        });
        draw(cx);
        std::thread::sleep(Duration::from_millis(1150));
        draw(cx);
        let (bar, notice) = (at(cx, "titlebar"), at(cx, "update-notice"));
        assert_eq!(notice.top(), bar.bottom() + px(12.0));
        settings.update(cx, |s, cx| {
            s.update_toast = false;
            cx.notify();
        });
        draw(cx);
        std::thread::sleep(Duration::from_millis(700));
        draw(cx);
        assert!(cx.debug_bounds("update-notice").is_none(), "it stays after it was closed");
    }

    #[gpui::test]
    fn the_theme_page_is_as_tall_as_the_tabs_and_goes_back(cx: &mut TestAppContext) {
        let _one_at_a_time = serial();
        let (settings, cx) = open_settings(cx, SIZE, Page::General);
        let at = cx.debug_bounds("theme-button").expect("the theme row");
        click(cx, at);
        std::thread::sleep(Duration::from_millis(400));
        draw(cx);
        assert_eq!(settings.read_with(cx, |s, _| (s.page, s.page_content_h.get())), (Page::Themes, GENERAL_H));
        let page = cx.debug_bounds("theme-page").expect("the themes");
        let n = crate::theme::list().len();
        let last = tile(cx, &format!("theme-row-{}", n - 1));
        assert!(last.bottom() <= page.bottom() - px(11.0) && page.bottom() <= px(WINDOW_H), "the last theme is cut off: {last:?} in {page:?}");
        let [a, b, c] = [0, 1, 2].map(|i| tile(cx, &format!("theme-row-{i}")));
        assert!(a.top() == b.top() && c.top() > a.top(), "not two to a row");
        // Picking one leaves it open; the way back and Esc don't.
        click(cx, b);
        assert_eq!(settings.read_with(cx, |s, _| (s.page, s.cfg.theme.clone())), (Page::Themes, crate::theme::list()[1].0.to_string()));
        cx.simulate_keystrokes("escape");
        assert_eq!(settings.read_with(cx, |s, _| s.page), Page::General);
        settings.update(cx, |s, cx| {
            s.set_page(Page::Themes);
            cx.notify();
        });
        draw(cx);
        // Once it has slid in.
        cx.executor().advance_clock(Duration::from_millis(400));
        std::thread::sleep(Duration::from_millis(400));
        draw(cx);
        let back = cx.debug_bounds("theme-back").expect("the way back");
        click(cx, back);
        assert_eq!(settings.read_with(cx, |s, _| s.page), Page::General);
        crate::theme::set("");
    }

    #[gpui::test]
    fn the_theme_page_scrolls_when_the_window_is_short(cx: &mut TestAppContext) {
        let _one_at_a_time = serial();
        let (settings, cx) = open_settings(cx, (INSPECTOR_W, 420.0), Page::Themes);
        let first = tile(cx, "theme-row-0");
        scroll_at(cx, first.center(), -40.0);
        assert!(tile(cx, "theme-row-0").top() < first.top(), "the themes did not scroll");
        // The arrow keys keep the picked one in sight.
        cx.update(|window, cx| settings.update(cx, |s, cx| window.focus(&s.focus, cx)));
        for _ in 0..8 {
            cx.simulate_keystrokes("down");
            draw(cx);
        }
        let at = tile(cx, "theme-row-16");
        assert!(at.top() >= px(0.0) && at.bottom() <= px(420.0), "{at:?}");
        crate::theme::set("");
    }

    #[gpui::test]
    fn the_game_picker_opens_under_the_card_and_closes_on_a_click_elsewhere(cx: &mut TestAppContext) {
        let _one_at_a_time = serial();
        let (settings, cx) = open_settings(cx, SIZE, Page::Widgets);
        let (card, tall) = (cx.debug_bounds("game-button").expect("the game's card"), settings.read_with(cx, |s, _| s.page_content_h.get()));
        click(cx, card);
        // It folds out by the real clock.
        std::thread::sleep(Duration::from_millis(420));
        draw(cx);
        let picker = cx.debug_bounds("game-picker").expect("the picker");
        assert!(picker.origin == card.origin && picker.size.width == card.size.width && picker.bottom() > card.bottom(), "{picker:?} at {card:?}");
        assert_eq!(settings.read_with(cx, |s, _| s.page_content_h.get()), tall, "it lies over the cards");
        cx.simulate_click(point(card.center().x, px(WINDOW_H - 4.0)), gpui::Modifiers::none());
        cx.executor().advance_clock(Duration::from_millis(400));
        draw(cx);
        assert!(!settings.read_with(cx, |s, _| s.game_open), "a click elsewhere left it open");
        // A click on something behind it only closes it.
        click(cx, card);
        let (switch, on) = (cx.debug_bounds("overlay-power").expect("the overlay's switch"), settings.read_with(cx, |s, _| s.cfg.enabled));
        click(cx, switch);
        assert!(settings.read_with(cx, |s, _| s.game_closing && s.cfg.enabled == on));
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
        let (settings, cx) = open_settings(cx, SIZE, Page::Widgets);
        let mut beside = preview_window(&settings, 900.0, cx);
        let tiles = |cx: &mut VisualTestContext| ["shape-card", "shape-bar"].map(|name| tile(cx, name));
        let first = tiles(cx);
        assert!(first[0].right() <= first[1].left() && first[0].top() == first[1].top(), "{first:?}");
        for (at, style) in [(first[1], PanelStyle::Bar), (first[0], PanelStyle::Card)] {
            click(cx, at);
            // The change runs by the real clock.
            std::thread::sleep(Duration::from_millis(340));
            draw(cx);
            draw(&mut beside);
            let (cfg, k) = settings.read_with(cx, |s, _| (s.cfg.clone(), s.screen.k));
            assert_eq!(cfg.style, style);
            assert_eq!(tiles(cx), first, "the tiles stay put");
            let shown = beside.debug_bounds("preview-panel").expect("the preview").size;
            let (w, h) = cfg.panel_size();
            assert!((shown.height.as_f32() - h * k).abs() < 1.5 && (shown.width.as_f32() - w * k).abs() < 1.5, "{style:?}: {shown:?}, {w} x {h} at {k}");
        }
    }

    #[gpui::test]
    fn a_dragged_row_moves_in_the_list_and_the_others_make_way(cx: &mut TestAppContext) {
        let _serial = serial();
        let (settings, cx) = open_settings(cx, SIZE, Page::Widgets);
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
            let (sc, (ox, oy), (w, h)) = (s.screen, s.stage_at, s.cfg.panel_size());
            let (x, y) = sc.origin(Part::Panel, &s.cfg);
            let at = |x: f32, y: f32| point(px(ox + sc.left + x * sc.k), px(oy + sc.top + y * sc.k));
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
        let (settings, cx) = open_settings(cx, SIZE, Page::Widgets);
        let mut beside = preview_window(&settings, 900.0, cx);
        let cx = &mut beside;
        draw(cx);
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
        let (sc, (ox, oy)) = settings.read_with(cx, |s, _| (s.screen, s.stage_at));
        assert!((shown.right().as_f32() - (ox + sc.left + sc.w * sc.k)).abs() < 1.5 && (shown.bottom().as_f32() - (oy + sc.top + sc.h * sc.k)).abs() < 1.5, "{shown:?} is not in the corner");
        let off = drag_panel(&settings, cx, 0.5, (800.0, 450.0));
        assert_eq!((off.notched(), off.panel_spot()), (false, (0.5, 0.5)));
        assert_eq!((off.notch_x, off.notch_bottom), (1.0, true), "the Notch keeps its own spot");
    }

    #[gpui::test]
    fn widgets_swap_places_or_make_room_when_one_is_dropped_on_them(cx: &mut TestAppContext) {
        let _one_at_a_time = serial();
        let (settings, cx) = open_settings(cx, SIZE, Page::Widgets);
        let mut beside = preview_window(&settings, 900.0, cx);
        let cx = &mut beside;
        draw(cx);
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
        // Pressed, with the pointer not quite still, it is no drag yet; let go, its card says so.
        cx.simulate_mouse_down(at.center(), MouseButton::Left, gpui::Modifiers::none());
        cx.simulate_mouse_move(at.center() + point(px(1.0), px(1.0)), MouseButton::Left, gpui::Modifiers::none());
        assert!(settings.read_with(cx, |s, _| s.drag.as_ref().is_some_and(|d| !d.moved)));
        cx.simulate_mouse_up(at.center(), MouseButton::Left, gpui::Modifiers::none());
        assert_eq!(settings.read_with(cx, |s, _| s.cfg.clone()), before);
        assert_eq!(settings.read_with(cx, |s, _| s.part_flash.map(|(p, _)| p)), Some(Part::Panel));
    }

    #[gpui::test]
    fn the_list_of_figures_stays_put_as_the_shape_changes(cx: &mut TestAppContext) {
        let _one_at_a_time = serial();
        let (settings, cx) = open_settings(cx, SIZE, Page::Widgets);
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
        let (settings, cx) = open_settings(cx, SIZE, Page::Widgets);
        for style in [PanelStyle::Bar, PanelStyle::Card] {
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
        let (settings, cx) = open_settings(cx, SIZE, Page::Widgets);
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
        let (settings, cx) = open_settings(cx, SIZE, Page::Widgets);
        let mut beside = preview_window(&settings, 900.0, cx);
        let cx = &mut beside;
        draw(cx);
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
        let (settings, cx) = open_settings(cx, SIZE, Page::Widgets);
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
        // On the way to the Card they fade; there they are gone.
        let boxes = ["frame-kind", "vram-kind", "ram-kind"];
        settings.update(cx, |s, cx| {
            s.cfg.style = PanelStyle::Card;
            s.shape_since = Some(std::time::Instant::now());
            cx.notify();
        });
        draw(cx);
        for name in boxes {
            assert!(cx.debug_bounds(name).is_some(), "{name} vanished at once");
        }
        settings.update(cx, |s, cx| {
            s.shape_since = None;
            cx.notify();
        });
        draw(cx);
        for name in boxes {
            assert!(cx.debug_bounds(name).is_none(), "the Card still has {name}");
        }
        settings.update(cx, |s, cx| {
            s.cfg.style = PanelStyle::Bar;
            s.cfg.toggle_bar_group(BarGroup::Vram);
            cx.notify();
        });
        draw(cx);
        assert!(cx.debug_bounds("vram-kind").is_none(), "a figure that is off still has its box");
    }

    #[gpui::test]
    fn the_title_bar_fits_the_window_without_overlap(cx: &mut TestAppContext) {
        let _one_at_a_time = serial();
        let (_settings, cx) = open_settings(cx, SIZE, Page::Widgets);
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
        // The version and full-size buttons all fit.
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
        // The overlay's switch sits right under the bar.
        let power = cx.debug_bounds("overlay-power").expect("the overlay switch");
        assert!(power.top() >= bar.bottom() && power.right() <= px(341.0), "the overlay switch is not in the column: {power:?}");
    }

    #[gpui::test]
    fn the_window_opens_as_tall_as_the_settings_tab_needs(cx: &mut TestAppContext) {
        let _one_at_a_time = serial();
        let (settings, cx) = open_settings(cx, SIZE, Page::General);
        draw(cx);
        assert_eq!(settings.read_with(cx, |s, _| s.page_content_h.get()), GENERAL_H);
    }

    #[gpui::test]
    fn both_tabs_are_as_tall(cx: &mut TestAppContext) {
        let _one_at_a_time = serial();
        let (settings, cx) = open_settings(cx, SIZE, Page::Widgets);
        draw(cx);
        assert_eq!(settings.read_with(cx, |s, _| s.page_content_h.get()), GENERAL_H, "Widgets against Settings");
    }

    #[gpui::test]
    fn the_corner_drags_the_preview_to_another_size(cx: &mut TestAppContext) {
        let _one_at_a_time = serial();
        let (settings, cx) = open_settings(cx, SIZE, Page::Widgets);
        let mut beside = preview_window(&settings, 1400.0, cx);
        let cx = &mut beside;
        draw(cx);
        let from = cx.debug_bounds("preview-corner").expect("the corner").center();
        cx.simulate_mouse_down(from, MouseButton::Left, gpui::Modifiers::none());
        for (dx, want) in [(100.0, 812.0), (250.0, 962.0), (-600.0, 420.0), (88.0, 800.0)] {
            cx.simulate_mouse_move(from + point(px(dx), px(-300.0)), MouseButton::Left, gpui::Modifiers::none());
            draw(cx);
            assert_eq!(settings.read_with(cx, |s, _| s.cfg.preview_w), want);
        }
        cx.simulate_mouse_up(from, MouseButton::Left, gpui::Modifiers::none());
        assert_eq!(Config::load().preview_w, 800.0);
        // Let go, it stays as it is.
        cx.simulate_mouse_move(from, None, gpui::Modifiers::none());
        assert_eq!(settings.read_with(cx, |s, _| s.cfg.preview_w), 800.0);
        // Reset brings back the size it comes with, and leaves the preview open or closed.
        settings.update_in(cx, |s, window, cx| s.reset(window, cx));
        let cfg = Config::load();
        assert_eq!((cfg.preview_w, cfg.compact), (Config::default().preview_w, false));
    }

    #[gpui::test]
    fn the_switch_at_the_top_switches_the_overlay(cx: &mut TestAppContext) {
        let _one_at_a_time = serial();
        let (settings, cx) = open_settings(cx, SIZE, Page::Widgets);
        for want in [false, true] {
            let at = cx.debug_bounds("overlay-power").expect("the overlay's switch");
            click(cx, at);
            assert_eq!(settings.read_with(cx, |s, _| s.cfg.enabled), want);
        }
    }
}
