//! The overlay's window loop: takes the collector's records, decides what shows and draws the widgets.

pub mod bar;
pub mod bar_parts;
pub mod card;
pub mod demo;
pub mod figures;
pub mod gfx;
pub mod history;
pub mod hotkeys;
pub mod latency;
pub mod names;
pub mod pacing;
pub mod painter;
pub mod settings_process;
pub mod startup;
pub mod style;
pub mod surface;
pub mod tray;
pub mod tray_menu;
pub mod turn;
pub mod widget;

use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use crate::overlay::bar::{bar_view_width, draw_bar};
use crate::overlay::card::{card_graph_plot, graph_plot, draw, draw_card_graph, draw_moving};
use kasumi::shown::{Fade, Shown};
use kasumi::slides::Slides;
use crate::overlay::gfx::{create_shared, Shared};
use crate::overlay::history::{History, Record};
use crate::overlay::hotkeys::{hotkey_being_recorded, HotkeySet, or_none, toggle_part, toggle_shown};
use crate::overlay::latency::{draw_latency, draw_latency_graph, latency_graph_rect};
use crate::overlay::pacing::{draw_pacing, draw_pacing_graph, pacing_plot};
use crate::overlay::settings_process::{ask_for_settings_tab, open_or_focus_settings, preload_settings, SettingsProcess};
use crate::overlay::surface::Surface;
use kasumi::process::refresh_hz;
use crate::overlay::tray::{refresh_tray_icon, Command, TASKBAR_CREATED, TRAY_MENU, TRAY_SETTINGS, TRAY_UPDATE, notify_update, screen_taken, TrayIcon, wndproc};
use crate::overlay::tray_menu::TrayMenu;
use crate::overlay::turn::{draw_turn, Slide, Stage, Turn};
use crate::overlay::widget::frame_gen_label;
use kasumi::collector_loop::Frames;
use kasumi::config::{BarGroup, CardLayout, Config, HotkeyAction, LATENCY_SIZE, PACING_SIZE, PANEL_WIDTH, PanelStyle};
use windows::Win32::Foundation::{HMODULE, HWND};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetForegroundWindow, MSG, PeekMessageW, PM_REMOVE, RegisterClassW,
    RegisterWindowMessageW, TranslateMessage, WM_QUIT, WNDCLASSW,
};
use windows::core::{Result, w};

// The panel window fits the widest style (a bar with every section); a smaller panel is drawn at its
// top left and the rest of the window stays transparent and click-through.
pub const WIDTH: f32 = kasumi::config::PANEL_WINDOW_WIDTH; // in 96-dpi units

/// The full panel height with every section enabled. Shorter panels leave transparent, click-through space.
pub const HEIGHT: f32 = 356.0;

pub const MARGIN: f32 = 20.0;

/// How long after the start the settings window is made ready, once no game is in front: the overlay comes first.
const PRELOAD_AFTER: Duration = Duration::from_secs(2);

/// How soon drawing is tried again after it failed (the driver restarts or is being updated), how long it must work after
/// that to count as mended, and how long it may go on failing before Kasumi gives up.
const REMAKE_AFTER: Duration = Duration::from_secs(1);
const MENDED_AFTER: Duration = Duration::from_secs(10);
const GIVE_UP_AFTER: Duration = Duration::from_secs(300);

/// Drawing that failed.
struct Trouble {
    since: Instant,
    /// When it last failed.
    last: Instant,
    /// Whether everything has been made again since then.
    remade: bool,
}

/// The size of the window for the panel's changes of place while there is none.
const TURN_AT_REST: (f32, f32) = (16.0, 16.0);

/// The overlay's windows and everything they are drawn from.
struct Overlay {
    /// Physical pixels per 96-dpi unit on the game's monitor, and when it was read for which area.
    scale: f32,
    scale_at: Option<(Instant, (i32, i32, i32, i32))>,
    panel: Surface,
    turn: Turn,
    /// Where the panel is drawn while it changes place.
    turn_window: Surface,
    slides: [Slide; 2],
    /// The Card's figures on their way in and out, and its rows on theirs to new places.
    figures: Shown,
    rows: Slides<BarGroup>,
    /// The panel and the widgets (see `WidgetKind`) fading in and out.
    fades: [Fade; 3],
    pacing: Surface,
    latency: Surface,
    cfg: Config,
    /// The config as saved; `cfg` is the same but for an opacity that eases to the saved one, so a
    /// switch between transparent and opaque fades.
    cfg_file: Config,
    cfg_stamp: Option<(std::time::SystemTime, u64)>,
    cfg_checked: Instant,
    opacity_at: Instant,
    hotkeys: HotkeySet,
    /// Set when the show/hide hotkey is pressed while no game is in front: shows the waiting/error panel
    /// even though the game is not in front yet.
    forced: bool,
    game_in_front: bool,
    /// When the game stopped being in front with its window still there, for `FRONT_HOLD`.
    lost_front: Option<Instant>,
    game_mon: Option<(i32, i32, i32, i32)>,
    game_win: Option<HWND>,
    hist: History,
    /// The collector's newest record, its number and its text (kept to reuse the allocation).
    rec: Record,
    /// The record the numbers on screen are from: a redraw between two updates (a fade) shows the same ones.
    shown: Record,
    seq: u64,
    text: String,
    /// When the numbers on screen were last redrawn: they update on their own slower clock.
    osd_at: Option<Instant>,
    /// What the settings window's preview shows: the game followed now and the recent ones.
    live: kasumi::status::Live,
    live_at: Option<Instant>,
    exe_cache: (u32, String),
}

pub unsafe fn run(text: &Mutex<(u64, String, Frames)>, settings: &mut Option<SettingsProcess>) -> Result<()> {
    let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    surface::without_input_method();
    let instance = GetModuleHandleW(None)?;
    RegisterClassW(&WNDCLASSW {
        lpfnWndProc: Some(wndproc),
        hInstance: instance.into(),
        lpszClassName: w!("KasumiWindow"),
        ..Default::default()
    });
    let mut shared = create_shared()?;
    let mut overlay = Overlay::new(&shared, instance)?;
    TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::Relaxed);
    let _tray = TrayIcon::add(overlay.panel.hwnd);
    if _tray.is_none() {
        eprintln!("Could not add the tray icon");
    }
    println!("Overlay running. {} shows/hides it.", or_none(&overlay.cfg.hotkeys.toggle));

    // The foreground window last seen, so a focus change triggers a placement pass at once.
    let mut foreground = GetForegroundWindow();
    let mut drawn_once = false;
    let quit = kasumi::quit::QuitSignal::listen();
    // Nothing on screen last round: wait for a short while instead of one display refresh at a time.
    let mut idle = false;
    let mut refresh_count = 0u32;
    let mut menu: Option<TrayMenu> = None;
    let (started, mut preload) = (Instant::now(), true);
    let mut news_checked = Instant::now();
    let mut trouble: Option<Trouble> = None;
    loop {
        if quit.as_ref().is_some_and(|q| q.requested()) {
            kasumi::collector::startup_log("overlay", "quit requested, stopping");
            return Ok(());
        }
        if !pump_messages() {
            return Ok(());
        }
        if TRAY_MENU.swap(false, Ordering::Relaxed) {
            // The old window goes first: its leaving is not the new one's.
            drop(menu.take());
            menu = match TrayMenu::open(&shared, &overlay.cfg) {
                Ok(menu) => Some(menu),
                Err(e) => {
                    // With no game in front nothing else is drawn that would notice the device is gone.
                    eprintln!("Could not open the tray menu: {e}");
                    match overlay.remake(&mut shared) {
                        Ok(()) => TrayMenu::open(&shared, &overlay.cfg).ok(),
                        Err(_) => {
                            let now = Instant::now();
                            trouble.get_or_insert(Trouble { since: now, last: now, remade: false }).remade = false;
                            None
                        }
                    }
                }
            };
        }
        if let Some((open, chosen)) = menu.as_mut().map(|m| m.step(&overlay.cfg)) {
            match chosen {
                // While the menu still has the focus: only who has it may hand it on.
                Some(Command::Settings) => {
                    ask_for_settings_tab();
                    open_or_focus_settings(settings);
                }
                Some(Command::Switch(what)) => overlay.change(|o| o.switch(what)),
                Some(Command::Quit) => windows::Win32::UI::WindowsAndMessaging::PostQuitMessage(0),
                None => {}
            }
            if !open {
                menu = None;
            }
        }
        if TRAY_UPDATE.swap(false, Ordering::Relaxed) {
            ask_for_settings_tab();
            open_or_focus_settings(settings);
        }
        // A new version, found by the settings window while it was hidden. It waits until nothing has the screen.
        if news_checked.elapsed() >= Duration::from_secs(2) {
            news_checked = Instant::now();
            if !overlay.game_in_front
                && let Some(version) = kasumi::update::to_announce()
                && !screen_taken()
                && notify_update(overlay.panel.hwnd, &version)
            {
                kasumi::update::told(&version);
            }
        }
        if TRAY_SETTINGS.swap(false, Ordering::Relaxed) {
            open_or_focus_settings(settings);
        }
        if preload && started.elapsed() >= PRELOAD_AFTER && !overlay.game_in_front {
            preload = false;
            if settings.is_none() {
                *settings = preload_settings();
            }
        }
        overlay.reload_config();
        // One redraw per display refresh, timed by DWM itself: it returns once the desktop has been
        // composed, so the graphs move by the same amount every frame (no sleep-timer jitter). The
        // swap chains present without waiting (sync interval 0), so three widgets cost one wait.
        let mut draw_due = true;
        if idle {
            std::thread::sleep(Duration::from_millis(16));
        } else if windows::Win32::Graphics::Dwm::DwmFlush().is_err() {
            std::thread::sleep(Duration::from_millis(8));
        } else {
            refresh_count = refresh_count.wrapping_add(1);
            // Draw on every Nth display refresh so the graphs still move evenly at high refresh
            // rates, without drawing more than about 120 times a second.
            draw_due = refresh_count.is_multiple_of(draw_stride(refresh_hz(overlay.game_mon)));
        }
        // A focus change raises the activated window above the overlay; come back on this refresh
        // instead of waiting for a draw pass, so the z-order repair is not delayed by the stride.
        let fg = GetForegroundWindow();
        if fg != foreground {
            foreground = fg;
            draw_due = true;
        }
        overlay.ease_opacity();
        if !draw_due {
            continue;
        }
        // Polling rides the draw/idle passes, so a pass that only waits on DWM never touches the keyboard.
        overlay.take_input();
        overlay.take_record(text);

        // The overlay is shown only while the game is the window in front, and only when it is switched on
        // (cfg.enabled: the hotkey, the tray menu and the settings window share it).
        let o = &overlay;
        let visible = overlay_visible(o.cfg.enabled, o.forced, o.game_in_front, o.lost_front, Instant::now());
        // Switched off, everything fades out while the game is in front; when that goes, it goes at once.
        let present = overlay_visible(true, o.forced, o.game_in_front, o.lost_front, Instant::now());
        if let Some(t) = &mut trouble {
            if !t.remade {
                if t.last.elapsed() < REMAKE_AFTER {
                    idle = true;
                    continue;
                }
                menu = None;
                t.last = Instant::now();
                match overlay.remake(&mut shared) {
                    Ok(()) => t.remade = true,
                    Err(e) if t.since.elapsed() >= GIVE_UP_AFTER => return Err(e),
                    Err(_) => continue,
                }
            } else if t.last.elapsed() >= MENDED_AFTER {
                trouble = None;
            }
        }
        let drawn = (if present { overlay.follow_scale(&shared) } else { Ok(()) })
            .and_then(|_| overlay.draw_panel(visible, present))
            .and_then(|_| overlay.draw_widget(WidgetKind::Pacing, visible, present))
            .and_then(|_| overlay.draw_widget(WidgetKind::Latency, visible, present));
        if let Err(e) = drawn {
            kasumi::collector::startup_log("overlay", &format!("drawing failed: {e}"));
            let now = Instant::now();
            let since = trouble.as_ref().map_or(now, |t| t.since);
            if now.duration_since(since) >= GIVE_UP_AFTER {
                return Err(e);
            }
            trouble = Some(Trouble { since, last: now, remade: false });
            continue;
        }
        idle = !visible && !overlay.fades.iter().any(Fade::moving);
        if visible && !drawn_once {
            drawn_once = true;
            kasumi::collector::startup_log("overlay", "first frame drawn");
        }
    }
}

/// Handles the messages waiting for this thread's windows. Returns false when asked to quit.
unsafe fn pump_messages() -> bool {
    let mut msg = MSG::default();
    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
        if msg.message == WM_QUIT {
            return false;
        }
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    true
}

impl Overlay {
    unsafe fn new(shared: &Shared, instance: HMODULE) -> Result<Overlay> {
        let scale = scale_of(primary_work_area());
        let mut panel = Surface::create(shared, instance, w!("Kasumi"), (WIDTH, HEIGHT), scale)?;
        kasumi::collector::startup_log("overlay", "panel ready");
        let mut pacing = Surface::create(shared, instance, w!("Kasumi frame pacing"), PACING_SIZE, scale)?;
        let mut latency = Surface::create(shared, instance, w!("Kasumi latency"), LATENCY_SIZE, scale)?;
        let turn_window = Surface::create(shared, instance, w!("Kasumi moving"), TURN_AT_REST, scale)?;
        pacing.add_graph(shared, pacing_plot(PACING_SIZE.0), scale)?;
        latency.add_graph(shared, latency_graph_rect(LATENCY_SIZE.0), scale)?;
        panel.add_graph(shared, graph_plot(&Config::default()), scale)?;
        kasumi::collector::startup_log("overlay", "widgets ready");

        let cfg = Config::load();
        kasumi::theme::set(&cfg.theme);
        let mut hotkeys = HotkeySet::default();
        hotkeys.apply(&cfg.hotkeys, hotkey_being_recorded());
        // A game left over from the last run is gone.
        let mut live = kasumi::status::Live::load();
        if live.game.take().is_some() {
            live.save();
        }
        Ok(Overlay {
            scale,
            scale_at: None,
            panel,
            turn: Turn::default(),
            turn_window,
            slides: Default::default(),
            figures: Shown::default(),
            rows: Slides::default(),
            fades: std::array::from_fn(|_| Fade::hidden()),
            pacing,
            latency,
            cfg_file: cfg.clone(),
            cfg,
            cfg_stamp: None,
            cfg_checked: Instant::now(),
            opacity_at: Instant::now(),
            hotkeys,
            forced: false,
            game_in_front: false,
            lost_front: None,
            game_mon: None,
            game_win: None,
            hist: History::default(),
            rec: Record::parse(""),
            shown: Record::parse(""),
            seq: 0,
            text: String::new(),
            osd_at: None,
            live,
            live_at: None,
            exe_cache: (0, String::new()),
        })
    }

    /// Makes the devices and all that is drawn with them again, after the graphics driver restarted.
    unsafe fn remake(&mut self, shared: &mut Shared) -> Result<()> {
        *shared = create_shared()?;
        self.remake_windows(shared)
    }

    /// Makes what the windows are drawn with again, for the devices and the scale of now.
    unsafe fn remake_windows(&mut self, shared: &Shared) -> Result<()> {
        let scale = self.scale;
        self.panel.remake(shared, (WIDTH, HEIGHT), Some(graph_plot(&Config::default())), scale)?;
        self.pacing.remake(shared, PACING_SIZE, Some(pacing_plot(PACING_SIZE.0)), scale)?;
        self.latency.remake(shared, LATENCY_SIZE, Some(latency_graph_rect(LATENCY_SIZE.0)), scale)?;
        self.turn_window.remake(shared, TURN_AT_REST, None, scale)
    }

    /// Takes on the scale of the game's monitor, looking again when the game moves to another one, and once a second.
    unsafe fn follow_scale(&mut self, shared: &Shared) -> Result<()> {
        let area = self.work_area();
        if self.scale_at.is_some_and(|(at, seen)| seen == area && at.elapsed() < Duration::from_secs(1)) {
            return Ok(());
        }
        self.scale_at = Some((Instant::now(), area));
        let scale = scale_of(area);
        if scale == self.scale {
            return Ok(());
        }
        self.scale = scale;
        self.remake_windows(shared)
    }

    /// Has every window redraw its numbers on the next pass that shows it.
    fn redraw_all(&mut self) {
        for s in [&mut self.panel, &mut self.pacing, &mut self.latency] {
            s.dirty = true;
        }
    }

    /// Takes in what the settings window saved, looking often enough to follow a widget dragged in its preview.
    unsafe fn reload_config(&mut self) {
        if self.cfg_checked.elapsed() < Duration::from_millis(50) {
            return;
        }
        self.cfg_checked = Instant::now();
        // Let the hotkeys go while the settings window records a new one.
        self.hotkeys.apply(&self.cfg.hotkeys, hotkey_being_recorded());
        let Some(fresh) = Config::load_if_changed(&mut self.cfg_stamp).filter(|fresh| *fresh != self.cfg_file) else { return };
        self.cfg_file = fresh.clone();
        self.cfg = Config { opacity: self.cfg.opacity, ..fresh };
        kasumi::theme::set(&self.cfg.theme);
        refresh_tray_icon(self.panel.hwnd);
        self.hotkeys.apply(&self.cfg.hotkeys, hotkey_being_recorded());
        for s in [&mut self.panel, &mut self.pacing, &mut self.latency] {
            s.last_pos = None;
        }
        self.redraw_all();
        self.osd_at = None;
    }

    /// Moves the opacity on screen toward the one set.
    fn ease_opacity(&mut self) {
        let (before, target) = (self.cfg.opacity, self.cfg_file.opacity);
        let dt = self.opacity_at.elapsed().as_secs_f32();
        self.opacity_at = Instant::now();
        self.cfg.opacity += (target - before) * (dt * 10.0).min(1.0);
        if (target - self.cfg.opacity).abs() < 0.002 {
            self.cfg.opacity = target;
        }
        if self.cfg.opacity != before {
            self.redraw_all();
        }
    }

    /// Acts on the hotkeys.
    fn take_input(&mut self) {
        let pressed = self.hotkeys.pressed();
        if pressed.is_empty() {
            return;
        }
        self.change(|o| {
            for action in pressed {
                match action {
                    HotkeyAction::Toggle => toggle_shown(&mut o.cfg, o.game_in_front, &mut o.forced),
                    part => toggle_part(&mut o.cfg, part),
                }
            }
        });
    }

    /// From the tray menu. The overlay's switch is the settings window's: it stays as set, whether a game is in front or not.
    fn switch(&mut self, what: HotkeyAction) {
        if what == HotkeyAction::Toggle {
            self.cfg.enabled = !self.cfg.enabled;
            self.forced = false;
            let _ = self.cfg.save();
        } else {
            toggle_part(&mut self.cfg, what);
        }
    }

    /// Changes the config with `apply`, which saves it.
    fn change(&mut self, apply: impl FnOnce(&mut Self)) {
        // Never saved with an opacity part way through a fade.
        let fading = std::mem::replace(&mut self.cfg.opacity, self.cfg_file.opacity);
        apply(self);
        // What this process just wrote is the file's content now: reading it back would re-apply it and reset the widgets'
        // positions.
        self.cfg_file = self.cfg.clone();
        self.redraw_all();
        self.cfg.opacity = fading;
    }

    /// Takes in the collector's record when there is a new one (about 30 times a second, not once per
    /// refresh): its frames and usage once, parsed once for all the drawing.
    unsafe fn take_record(&mut self, text: &Mutex<(u64, String, Frames)>) {
        let frames = {
            let mut current = text.lock().unwrap_or_else(|e| e.into_inner());
            if current.0 == self.seq {
                return;
            }
            self.seq = current.0;
            self.text.clone_from(&current.1);
            std::mem::take(&mut current.2)
        };
        let next = Record::parse(&self.text);
        // The readouts update on their own slower clock (`READOUT_MS`), but a changed status,
        // game, window or display repaints at once: the waiting panel and the monitor the
        // overlay sits on must not lag behind.
        let changed = frames.reset
            || ["status", "pid", "name", "gwin", "mon", "mode", "mode_ok", "api"].into_iter().any(|key| self.rec.s(key) != next.s(key));
        self.rec = next;
        self.hist.ingest(&self.rec, frames);
        self.follow_game();
        let now = Instant::now();
        if self.live_at.is_none_or(|t| now.duration_since(t) >= Duration::from_secs(1)) {
            self.live_at = Some(now);
            note_live(&self.rec, self.game_win, &mut self.live, &mut self.exe_cache);
        }
        // The readouts update once per `READOUT_MS`; the graphs keep moving every pass and `hist` took the
        // record above either way.
        let due = self.osd_at.is_none_or(|t| readout_due(now.duration_since(t)));
        if due {
            self.osd_at = Some(now);
        }
        if due || changed {
            self.shown = Record::parse(&self.text);
            self.redraw_all();
        }
    }

    /// Reads the game's window, its monitor and whether it is in front from the record.
    fn follow_game(&mut self) {
        let rec = &self.rec;
        let was_in_front = std::mem::replace(&mut self.game_in_front, rec.s("fg") == Some("1"));
        self.game_win = rec.s("gwin").and_then(|v| v.parse::<isize>().ok()).map(|h| HWND(h as *mut core::ffi::c_void));
        if self.game_in_front || self.game_win.is_none() || rec.s("status").is_some() {
            // In front, or gone (closed or minimised): nothing to hold the overlay up for.
            self.lost_front = None;
        } else if was_in_front {
            self.lost_front = Some(Instant::now());
        }
        self.game_mon = rec.s("mon").and_then(|v| {
            let p: Vec<i32> = v.split(',').filter_map(|n| n.parse().ok()).collect();
            (p.len() == 4).then(|| (p[0], p[1], p[2], p[3]))
        });
    }

    fn work_area(&self) -> (i32, i32, i32, i32) {
        self.game_mon.unwrap_or_else(primary_work_area)
    }

    /// How much of one of `fades` shows now, or None when nothing of it does.
    fn fade(&mut self, which: usize, on: bool, present: bool) -> Option<f32> {
        if !present {
            self.fades[which] = Fade::hidden();
            return None;
        }
        let seen = self.fades[which].step(on, Instant::now());
        (on || seen > 0.0).then_some(seen)
    }

    /// The main panel: the Card or the Bar.
    unsafe fn draw_panel(&mut self, visible: bool, present: bool) -> Result<()> {
        let seen = self.fade(2, visible && self.cfg.show_panel, present);
        let (work, scale, cfg) = (self.work_area(), self.scale, &self.cfg);
        let panel = &mut self.panel;
        let moving = &mut self.turn_window;
        let Some(seen) = seen else {
            panel.set_shown(false);
            moving.set_shown(false);
            return Ok(());
        };
        panel.set_opacity(seen)?;
        moving.set_opacity(seen)?;
        let now = Instant::now();
        if !self.figures.step(cfg, now) {
            self.rows.clear();
        }
        if cfg.style == PanelStyle::Card {
            self.rows.step(&self.figures.card_places(cfg), now);
        }
        if let Some((start, clock)) = self.turn.step(cfg, Instant::now()) {
            let stage = Stage::new(start, cfg, work, scale);
            moving.set_shown(true);
            moving.resize(stage.size.0, stage.size.1, scale)?;
            moving.place(stage.pos, self.game_win);
            self.turn.at = draw_turn(&moving.gfx, &self.shown, &mut self.hist, &stage, clock, scale)?;
            moving.take_over(panel);
            return Ok(());
        }
        if cfg.style == PanelStyle::Card && (self.figures.moving() || self.rows.moving()) {
            // In the other window too, with room for all the Card can show, so it can change height without that moving.
            let size = |h: f32| ((PANEL_WIDTH * scale).round() as i32, (h * scale).round() as i32);
            let spot = |(w, h): (i32, i32)| cfg.panel_position(work, w, h, scale);
            let (full, now) = (size(CardLayout::new(1.0, 1.0, 4.0, 1.0).height), size(self.figures.card(cfg).height));
            moving.set_shown(true);
            moving.resize(full.0 as u32, full.1 as u32, scale)?;
            moving.place(spot(full), self.game_win);
            let top = (spot(now).1 - spot(full).1) as f32 / scale;
            draw_moving(&moving.gfx, &self.shown, &mut self.hist, PANEL_WIDTH, cfg, &self.figures, &self.rows, top)?;
            moving.take_over(panel);
            return Ok(());
        }
        panel.set_shown(true);
        let (mut pw, ph) = cfg.panel_size();
        if cfg.style == PanelStyle::Bar {
            // The surface is placed as for the widest Bar; the Bar itself is drawn where its spot
            // puts it inside (see `draw_bar`), so it can change width without moving the window.
            // On a screen narrower than that (a high scale on a small display) only what fits shows.
            pw = bar_view_width(work, scale);
        }
        // The window is just the panel plus a margin for the text shadows at its edges.
        panel.resize(((pw + 8.0) * scale).round() as u32, ((ph + 8.0) * scale).round() as u32, scale)?;
        let pos = cfg.panel_position(work, (pw * scale).round() as i32, (ph * scale).round() as i32, scale);
        panel.place(pos, self.game_win);
        if panel.dirty {
            panel.dirty = match cfg.style {
                PanelStyle::Card => draw(&panel.gfx, &self.shown, &mut self.hist, pw, cfg)?,
                PanelStyle::Bar => {
                    draw_bar(&panel.gfx, &self.shown, &mut self.hist, cfg, pw)?
                }
            };
        }
        let plot = match cfg.style {
            PanelStyle::Card => card_graph_plot(cfg),
            PanelStyle::Bar => None,
        }
        .filter(|_| self.rec.s("status").is_none());
        if let Some(plot) = plot {
            panel.place_graph(plot, scale)?;
            if let Some(layer) = &panel.graph {
                draw_card_graph(&layer.gfx, &mut self.hist, cfg, plot)?;
            }
        }
        // Both layers hold this pass's frame now: attach the graph, then show the window.
        panel.set_graph_shown(plot.is_some());
        panel.take_over(moving);
        moving.resize(TURN_AT_REST.0 as u32, TURN_AT_REST.1 as u32, scale)?;
        Ok(())
    }

    /// A widget: frame pacing or latency.
    unsafe fn draw_widget(&mut self, kind: WidgetKind, visible: bool, present: bool) -> Result<()> {
        let on = visible && match kind { WidgetKind::Pacing => self.cfg.pacing.shown, WidgetKind::Latency => self.cfg.latency.shown };
        let seen = self.fade(kind as usize, on, present);
        let (work, scale, cfg) = (self.work_area(), self.scale, &self.cfg);
        let (surface, widget) = match kind {
            WidgetKind::Pacing => (&mut self.pacing, cfg.pacing),
            WidgetKind::Latency => (&mut self.latency, cfg.latency),
        };
        surface.set_shown(seen.is_some());
        let Some(seen) = seen else { return Ok(()) };
        surface.set_opacity(seen)?;
        let pos = kasumi::config::place(widget.pos_x, widget.pos_y, work, surface.w as i32, surface.h as i32, scale);
        let pos = self.slides[kind as usize].step((widget.pos_x, widget.pos_y), work, pos, Instant::now());
        surface.place(pos, self.game_win);
        if surface.dirty {
            let (w, h) = (surface.w as f32 / scale, surface.h as f32 / scale);
            surface.dirty = match kind {
                WidgetKind::Pacing => draw_pacing(&surface.gfx, &self.shown, &mut self.hist, w, h, cfg, self.game_mon)?,
                WidgetKind::Latency => draw_latency(&surface.gfx, &self.shown, w, h, cfg)?,
            };
        }
        let graph = self.rec.s("status").is_none();
        if graph && let Some(layer) = &surface.graph {
            let (gw, gh) = layer.size(scale);
            match kind {
                WidgetKind::Pacing => draw_pacing_graph(&layer.gfx, &self.rec, &mut self.hist, gw, gh, cfg, self.game_mon)?,
                WidgetKind::Latency => draw_latency_graph(&layer.gfx, &mut self.hist, gw, gh, cfg)?,
            }
        }
        surface.set_graph_shown(graph);
        surface.reveal();
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub enum WidgetKind {
    Pacing,
    Latency,
}

/// Whether the numbers are due, `since` their last update. The collector's records come every 33 ms: the third one
/// always counts, also when it is a little early, so the numbers keep an even pace.
fn readout_due(since: Duration) -> bool {
    since + Duration::from_millis(16) >= Duration::from_millis(kasumi::config::READOUT_MS)
}

/// How long the overlay stays up after the game stops being the window in front, so opening the Start
/// menu, switching focus or a window over part of the game does not blink the widgets.
pub const FRONT_HOLD: Duration = Duration::from_millis(600);

/// Whether the overlay shows: switched on and the game is in front, or was until less than `FRONT_HOLD`
/// ago (`lost_front`); or forced by the hotkey when no game is in front.
pub fn overlay_visible(enabled: bool, forced: bool, in_front: bool, lost_front: Option<Instant>, now: Instant) -> bool {
    forced || (enabled && (in_front || lost_front.is_some_and(|since| now.duration_since(since) < FRONT_HOLD)))
}

pub const NO_MONITOR: (i32, i32, i32, i32) = (0, 0, 0, 0);

pub fn primary_work_area() -> (i32, i32, i32, i32) {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint,
    };
    unsafe {
        let m = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(m, &mut info).as_bool() {
            (info.rcWork.left, info.rcWork.top, info.rcWork.right, info.rcWork.bottom)
        } else {
            NO_MONITOR
        }
    }
}

/// The scale (1 = 96 dpi) set for the monitor that has the middle of `area`.
fn scale_of((l, t, r, b): (i32, i32, i32, i32)) -> f32 {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint};
    let (mut dpi, mut dpi_y) = (96, 96);
    unsafe {
        let monitor = MonitorFromPoint(POINT { x: l + (r - l) / 2, y: t + (b - t) / 2 }, MONITOR_DEFAULTTOPRIMARY);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
    }
    dpi as f32 / 96.0
}

/// The fastest the graph layers redraw, in Hz: slower displays draw them every refresh, faster
/// ones every second or third refresh, keeping the cadence even.
pub const GRAPH_MAX_HZ: f32 = 120.0;

/// How many display refreshes one graph redraw covers.
pub fn draw_stride(hz: f32) -> u32 {
    (hz / GRAPH_MAX_HZ).ceil().max(1.0) as u32
}

/// Writes what the overlay follows for the settings window's preview (see `kasumi::status`), when it
/// changed. `exe_cache` keeps the last game's pid and executable path.
pub unsafe fn note_live(rec: &Record, game_win: Option<HWND>, live: &mut kasumi::status::Live, exe_cache: &mut (u32, String)) {
    use kasumi::status::{LiveGame, RecentGame};
    let game = match (rec.s("status"), rec.s("pid").and_then(|p| p.parse::<u32>().ok())) {
        (None, Some(pid)) => {
            if exe_cache.0 != pid {
                *exe_cache = (pid, kasumi::process::process_path(pid).unwrap_or_default());
            }
            let process = rec.s("name").unwrap_or("").to_string();
            let path = exe_cache.1.clone();
            let exe = match path.rsplit('\\').next().filter(|e| !e.is_empty()) {
                Some(e) => e.to_string(),
                None => format!("{process}.exe"),
            };
            // The window's title reads better than the product name or process ("Wuthering Waves", not
            // "Client-Win64-Shipping"); the process name when the window has none.
            let title = game_win.map(|w| {
                let mut buf = [0u16; 256];
                let n = windows::Win32::UI::WindowsAndMessaging::GetWindowTextW(w, &mut buf);
                String::from_utf16_lossy(&buf[..n.max(0) as usize]).trim().to_string()
            });
            let name = match title.filter(|t| !t.is_empty()) {
                Some(t) => t,
                None => kasumi::status::display_name(&path, &process),
            };
            let size = game_win.and_then(|w| {
                let mut r = windows::Win32::Foundation::RECT::default();
                windows::Win32::UI::WindowsAndMessaging::GetClientRect(w, &mut r).ok()?;
                Some(((r.right - r.left) as u32, (r.bottom - r.top) as u32))
            });
            Some(LiveGame {
                name,
                exe,
                pid,
                path,
                api: rec.s("api").unwrap_or("").into(),
                mode: rec.s("mode").unwrap_or("").into(),
                mode_ok: rec.s("mode_ok") == Some("1"),
                size: size.filter(|s| s.0 > 0 && s.1 > 0),
                frame_gen: frame_gen_label(rec),
                reflex: rec.s("t_sim").is_some(),
            })
        }
        _ => None,
    };
    let mut next = live.clone();
    if let Some(g) = &game {
        next.note(RecentGame { name: g.name.clone(), exe: g.exe.clone(), path: g.path.clone() });
    }
    next.game = game;
    if next != *live {
        next.save();
        *live = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..Default::default() })]

        /// On any display the graphs are drawn 60 to 120 times a second, or at every refresh of a slower one.
        #[test]
        fn graphs_draw_often_enough_and_not_too_often(hz in 24.0..600.0f32) {
            let drawn = hz / draw_stride(hz) as f32;
            prop_assert!(drawn <= GRAPH_MAX_HZ && drawn >= hz.min(60.0), "{} of {} Hz", drawn, hz);
        }
    }
}
