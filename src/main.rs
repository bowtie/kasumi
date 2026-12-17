//! Overlay prototype: a transparent, click-through, always-on-top window that shows the frame
//! statistics of the window in front. Nothing is injected into games: the data comes from Windows
//! event tracing (see `kasumi::collector`) and the window is an ordinary desktop window drawn with
//! Direct3D 11 + DirectComposition + Direct2D/DirectWrite.
//!
//! Hotkeys (set in the settings window; see `kasumi::config::Hotkeys`): by default Ctrl+Shift+F11
//! shows/hides the overlay, Ctrl+Shift+F8 / F9 / F10 show/hide the stats panel, frame pacing and
//! latency, and Ctrl+Shift+F12 quits. They are let go while the settings window is in front, so it
//! can record new ones. The overlay is only shown while the game
//! is the window in front; alt-tabbing away hides it and returning brings it back.
//! Event tracing runs in a background thread of this process (see src/collector_loop.rs). The settings
//! window runs as a child process of this same exe (`kasumi.exe --settings`), tied to this process's
//! lifetime by a job object. A tray icon offers Settings, Show/hide and Quit.
//! Needs administrator rights for event tracing; it asks for them (UAC) when started without.
//! `kasumi.exe --settings` opens only the settings window; `kasumi.exe --frametest` runs the frame
//! statistics diagnostic (add `--load-gfx` to test with the graphics stack loaded).

#![allow(unsafe_op_in_unsafe_fn)]
// A windowed program, so starting it never opens a console window. `--frametest` attaches to the
// terminal it was started from instead (see `attach_parent_console`).
#![windows_subsystem = "windows"]

use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use kasumi::config::{Config, GLASS_RADIUS, GLASS_TINT, LATENCY_SIZE, PACING_SIZE, PANEL_RADIUS};

/// Frosted glass (a DWM acrylic window behind the panel) is parked: Windows cannot blur a game that
/// flips straight to the display, so over games it was only a flat tint. A real blur would need a
/// capture of the game image.
const FROSTED_GLASS: bool = false;
use windows::core::{w, Interface, Result, PCWSTR};
use windows_numerics::Vector2;
use windows::Win32::Foundation::{COLORREF, HMODULE, HWND, LPARAM, LRESULT, WPARAM};
use std::collections::{BTreeMap, HashMap, VecDeque};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, IDXGIDevice, IDXGIFactory2, IDXGISurface, IDXGISwapChain1,
    DXGI_CREATE_FACTORY_FLAGS, DXGI_PRESENT, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::UI::HiDpi::{GetDpiForSystem, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_NOREPEAT};
use kasumi::config::{BarGroup, HotkeyAction, Hotkeys, PanelStyle, BAR_HEIGHT, BAR_PAD, BAR_SEP, BAR_TRACE_W};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, PeekMessageW, PostQuitMessage, RegisterClassW,
    RegisterWindowMessageW, SendMessageW, SetLayeredWindowAttributes, SetWindowPos, ShowWindow, TranslateMessage,
    HTTRANSPARENT, HWND_TOPMOST, LWA_ALPHA, MSG, PM_REMOVE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SW_HIDE, SW_SHOWNOACTIVATE, WM_DESTROY, WM_ERASEBKGND, WM_HOTKEY, WM_NCCALCSIZE, WM_NCACTIVATE,
    WM_NCHITTEST, WM_QUIT, WNDCLASSW, WS_CAPTION, WS_DISABLED, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

// The panel window fits the widest style (a bar with every section); a smaller panel is drawn at its
// top left and the rest of the window stays transparent and click-through.
const WIDTH: f32 = kasumi::config::PANEL_WINDOW_WIDTH; // in 96-dpi units
/// The full panel height with every section enabled. Shorter panels leave transparent, click-through space.
const HEIGHT: f32 = 356.0;
const MARGIN: f32 = 20.0;
const REFRESH: Duration = Duration::from_millis(16);

// Tray icon.
const TRAY_UID: u32 = 1;
const WM_TRAY: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 1;
const CMD_SETTINGS: usize = 1;
const CMD_TOGGLE: usize = 2;
const CMD_QUIT: usize = 3;
static TRAY_SETTINGS: AtomicBool = AtomicBool::new(false);
static TRAY_TOGGLE: AtomicBool = AtomicBool::new(false);
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--quit") {
        // Closes running copies, admin ones too (see src/quit.rs).
        std::process::exit(if kasumi::quit::ask_all() { 0 } else { 1 });
    }
    if args.iter().any(|a| a == "--settings") {
        kasumi::settings_ui::run();
        return;
    }
    if args.iter().any(|a| a == "--demo") {
        // The overlay and widgets with made-up game data: no tracing, no service, no admin rights.
        let text = Arc::new(Mutex::new(String::from("name=Kasumi\u{1f}status=starting the demo…")));
        let demo_text = text.clone();
        std::thread::spawn(move || run_demo(&demo_text));
        let mut settings = None;
        if let Err(e) = unsafe { run(&text, &mut settings) } {
            error_box(&format!("Overlay failed: {e}"));
        }
        return;
    }
    let frametest = args.iter().any(|a| a == "--frametest");
    let load_gfx = args.iter().any(|a| a == "--load-gfx");
    if frametest {
        attach_parent_console();
    }
    kasumi::collector::startup_log("overlay", "process started");
    if args.iter().any(|a| a == "--service") {
        // Started by the service control manager (see kasumi::service).
        let _ = kasumi::service::run_as_service();
        return;
    }
    for (flag, action, what) in [
        ("--install-service", kasumi::service::install as fn() -> std::result::Result<(), String>, "install"),
        ("--uninstall-service", kasumi::service::uninstall, "remove"),
    ] {
        if args.iter().any(|a| a == flag) {
            // Run elevated by an installer (or by hand); reports by exit code.
            let result = action();
            if let Err(e) = &result {
                error_box(&format!("Couldn't {what} the background service: {e}"));
            }
            std::process::exit(if result.is_ok() { 0 } else { 1 });
        }
    }
    // Without admin rights the overlay reads frame data from the background service, if installed.
    let mut use_service = false;
    if !is_elevated() {
        let params = if frametest {
            if load_gfx { "--frametest --load-gfx" } else { "--frametest" }
        } else {
            ""
        };
        // An installed copy has the service (installed by its installer): use it, starting it if it
        // is not running. A portable or development copy, or a service from another build, runs as
        // admin instead. The frame test always runs as admin.
        use_service = !frametest
            && match kasumi::service::readiness() {
                kasumi::service::Readiness::Ready => true,
                kasumi::service::Readiness::Stopped => kasumi::service::start_on_demand(),
                _ => false,
            };
        if !use_service {
            match relaunch_elevated(params) {
                Ok(()) => return,
                Err(e) => {
                    error_box(&format!(
                        "Kasumi needs administrator rights to read frame data, and the request failed: {e}"
                    ));
                    std::process::exit(1);
                }
            }
        }
    }
    if frametest {
        kasumi::frame_test::run(load_gfx);
        return;
    }
    kasumi::collector::stop_session_on_console_exit("Kasumi");
    // The settings window runs as a child process of this program (same exe with --settings), so it
    // can be closed without stopping the overlay, and closing the overlay closes it too.
    let mut settings = start_settings();
    // Event tracing runs in this process on a background thread, so the overlay can draw at once.
    let text = Arc::new(Mutex::new(String::from("name=Kasumi\u{1f}status=starting the collector…")));
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (collector_text, collector_stop) = (text.clone(), stop.clone());
    std::thread::spawn(move || {
        while !collector_stop.load(Ordering::Relaxed) {
            kasumi::collector::startup_log("overlay", "starting in-process collector");
            let mut on_line = |line: &str| {
                *collector_text.lock().unwrap() = line.to_string();
                true
            };
            match kasumi::collector_loop::run(&collector_stop, use_service, &mut on_line) {
                Ok(()) => {}
                Err(e) => {
                    eprintln!("Collector failed: {e}");
                    *collector_text.lock().unwrap() =
                        format!("name=Kasumi\u{1f}status=collector failed: {e}");
                }
            }
            if collector_stop.load(Ordering::Relaxed) {
                break;
            }
            kasumi::collector::startup_log("overlay", "collector stopped, restarting");
            *collector_text.lock().unwrap() =
                String::from("name=Kasumi\u{1f}status=collector stopped - restarting…");
            std::thread::sleep(Duration::from_secs(2));
        }
    });

    let result = unsafe { run(&text, &mut settings) };
    stop.store(true, Ordering::Relaxed);
    // A stopped collector cannot stop its own tracing session.
    kasumi::collector::stop_session("Kasumi");
    if let Some(mut s) = settings.take() {
        s.stop();
    }
    if let Err(e) = result {
        error_box(&format!("Overlay failed: {e}"));
        std::process::exit(1);
    }
}

/// `--demo`: writes made-up records for a game in front at about 142 fps, 30 a second, in the
/// collector's format (see src/collector_loop.rs), with a stutter every few seconds.
fn run_demo(text: &Mutex<String>) {
    let mut frames: VecDeque<(i64, f32)> = VecDeque::new();
    let mut end = now_ticks();
    let mut index = 0u64;
    loop {
        let now = now_ticks();
        while end < now {
            index += 1;
            let i = index as f32;
            let spike = if index % 700 == 0 { 14.0 } else if index % 233 == 0 { 4.0 } else { 0.0 };
            let ms = 7.0 + 0.25 * (i * 0.37).sin() + 0.15 * (i * 1.9).sin() + spike;
            end += (ms as f64 * TICKS_PER_MS) as i64;
            frames.push_back((end, ms));
        }
        while frames.front().is_some_and(|f| f.0 < now - 30_000_000) {
            frames.pop_front();
        }
        let times: Vec<f32> = frames.iter().map(|f| f.1).collect();
        let n = times.len().max(1) as f32;
        let avg = times.iter().sum::<f32>() / n;
        let sd = (times.iter().map(|t| (t - avg).powi(2)).sum::<f32>() / n).sqrt();
        // Frame generation on for 10 s, off for 10 s, so the overlay shows both.
        let fg: f32 = if (now / 100_000_000) % 2 == 0 { 2.0 } else { 1.0 };
        let wobble = |base: f32, amp: f32, phase: f32| base + amp * ((now as f64 / 1.0e7) as f32 * 0.9 + phase).sin();
        let t0 = frames.front().map_or(now, |f| f.0 - (f.1 as f64 * TICKS_PER_MS) as i64);
        let ft: Vec<String> = times.iter().map(|t| format!("{t:.3}")).collect();
        let fields = [
            ("name", "demo".to_string()),
            ("api", "Direct3D 12".into()),
            ("mode", "Independent flip".into()),
            ("mode_ok", "1".into()),
            ("fps", format!("{:.0}", 1000.0 / avg)),
            ("shown", format!("{:.0}", 1000.0 / avg)),
            ("real", format!("{:.0}", 1000.0 / avg / fg)),
            ("ratio", format!("{fg:.2}")),
            ("fg_kind", "DLSS".into()),
            ("ms", format!("{avg:.3}")),
            ("low1", "128.40".into()),
            ("low01", "61.25".into()),
            ("gpu_ms", format!("{:.2}", wobble(3.1, 0.4, 0.0))),
            ("cpu_ms", format!("{:.2}", wobble(6.6, 0.3, 1.0))),
            ("verdict", "CPU bound".into()),
            ("lat", format!("{:.1}", wobble(8.7, 0.6, 2.0))),
            ("t_sim", format!("{:.2}", wobble(1.6, 0.2, 3.0))),
            ("t_submit", format!("{:.2}", wobble(0.9, 0.1, 4.0))),
            ("t_present", "0.40".into()),
            ("to_screen", format!("{:.1}", wobble(4.8, 0.3, 5.0))),
            ("ft_sd", format!("{sd:.3}")),
            ("ft", ft.join(",")),
            ("ft_t0", t0.to_string()),
            ("gpu_util", format!("{:.0}", wobble(44.0, 6.0, 0.5))),
            ("gpu_temp", "61".into()),
            ("gpu_power", "142".into()),
            ("vram_used", "6.2".into()),
            ("vram_total", "12.0".into()),
            ("cpu_pct", format!("{:.0}", wobble(38.0, 5.0, 1.5))),
            ("ram_used", "14.1".into()),
            ("ram_total", "32.0".into()),
            ("fg", "1".into()),
        ];
        *text.lock().unwrap() = fields.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("\u{1f}");
        std::thread::sleep(Duration::from_millis(33));
    }
}

/// The settings window process, tied to this process by a job object: Windows closes the job
/// handle when this process ends (normal exit, Ctrl+C, or a crash) and then kills the window.
struct SettingsProcess {
    child: std::process::Child,
    job: Option<windows::Win32::Foundation::HANDLE>,
}

impl SettingsProcess {
    fn stop(&mut self) {
        if let Some(job) = self.job.take() {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(job);
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for SettingsProcess {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Starts the settings window in its own process (this exe with `--settings`).
fn start_settings() -> Option<SettingsProcess> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let exe = std::env::current_exe().ok()?;
    let mut cmd = Command::new(exe);
    cmd.arg("--settings").creation_flags(CREATE_NO_WINDOW);
    match spawn_tied(&mut cmd) {
        Ok(p) => Some(p),
        Err(e) => {
            eprintln!("Could not start the settings window: {e}");
            None
        }
    }
}

/// Spawns `cmd` and puts the child in a job object that kills it when the job handle closes.
/// Returns an error (and kills the child) if the job cannot be set up.
fn spawn_tied(cmd: &mut Command) -> std::result::Result<SettingsProcess, String> {
    let mut child = cmd.spawn().map_err(|e| format!("spawn: {e}"))?;
    match unsafe { attach_job(&child) } {
        Ok(job) => Ok(SettingsProcess { child, job: Some(job) }),
        Err(e) => {
            let _ = child.kill();
            let _ = child.wait();
            Err(e)
        }
    }
}

unsafe fn attach_job(
    child: &std::process::Child,
) -> std::result::Result<windows::Win32::Foundation::HANDLE, String> {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE};

    let job: HANDLE = CreateJobObjectW(None, None).map_err(|e| format!("CreateJobObjectW: {e}"))?;
    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    if let Err(e) = SetInformationJobObject(
        job,
        JobObjectExtendedLimitInformation,
        &info as *const _ as *const core::ffi::c_void,
        std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
    ) {
        let _ = CloseHandle(job);
        return Err(format!("SetInformationJobObject: {e}"));
    }
    let process = match OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, false, child.id()) {
        Ok(p) => p,
        Err(e) => {
            let _ = CloseHandle(job);
            return Err(format!("OpenProcess: {e}"));
        }
    };
    let assigned = AssignProcessToJobObject(job, process);
    let _ = CloseHandle(process);
    if let Err(e) = assigned {
        let _ = CloseHandle(job);
        return Err(format!("AssignProcessToJobObject: {e}"));
    }
    Ok(job)
}

/// One click-through overlay window with its own swap chain: the main panel, or a widget.
struct Surface {
    hwnd: HWND,
    gfx: Gfx,
    /// Physical pixel size.
    w: u32,
    h: u32,
    shown: bool,
    last_pos: Option<(i32, i32)>,
}

impl Surface {
    /// `size` is the logical (96-dpi) size.
    unsafe fn create(instance: HMODULE, title: PCWSTR, size: (f32, f32), scale: f32) -> Result<Self> {
        let (w, h) = ((size.0 * scale).round() as u32, (size.1 * scale).round() as u32);
        // Layered + transparent: mouse clicks go through to the game. No-activate + tool window: never takes
        // focus and stays off the taskbar. No redirection bitmap: DirectComposition supplies the content.
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP,
            w!("KasumiWindow"),
            title,
            WS_POPUP,
            (MARGIN * scale) as i32,
            (MARGIN * scale) as i32,
            w as i32,
            h as i32,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA)?;
        let gfx = create_graphics(hwnd, w, h, scale)?;
        Ok(Surface { hwnd, gfx, w, h, shown: false, last_pos: None })
    }

    unsafe fn set_shown(&mut self, shown: bool) {
        if shown != self.shown {
            self.shown = shown;
            let _ = ShowWindow(self.hwnd, if shown { SW_SHOWNOACTIVATE } else { SW_HIDE });
        }
    }

    /// Moves the window to `pos` and claims the top of the z-order: borderless games can push other
    /// topmost windows down, so this runs on every new record, not only when the spot changes.
    /// Returns whether the window moved.
    unsafe fn place(&mut self, pos: (i32, i32), claim_top: bool) -> bool {
        let moved = self.last_pos != Some(pos);
        if moved || claim_top {
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), pos.0, pos.1, self.w as i32, self.h as i32, SWP_NOACTIVATE);
            self.last_pos = Some(pos);
        }
        moved
    }
}

unsafe fn run(text: &Mutex<String>, settings: &mut Option<SettingsProcess>) -> Result<()> {
    let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    let scale = GetDpiForSystem() as f32 / 96.0;

    let instance = GetModuleHandleW(None)?;
    RegisterClassW(&WNDCLASSW {
        lpfnWndProc: Some(wndproc),
        hInstance: instance.into(),
        lpszClassName: w!("KasumiWindow"),
        ..Default::default()
    });
    let mut panel = Surface::create(instance, w!("Kasumi"), (WIDTH, HEIGHT), scale)?;
    let hwnd = panel.hwnd;
    kasumi::collector::startup_log("overlay", "panel ready");
    let mut pacing = Surface::create(instance, w!("Kasumi frame pacing"), PACING_SIZE, scale)?;
    let mut latency = Surface::create(instance, w!("Kasumi latency"), LATENCY_SIZE, scale)?;
    kasumi::collector::startup_log("overlay", "widgets ready");

    let mut cfg = Config::load();
    kasumi::theme::set(&cfg.theme);
    let glass = if FROSTED_GLASS && glass_supported() { GlassHost::create() } else { None };
    if FROSTED_GLASS && glass.is_none() {
        kasumi::collector::startup_log("overlay", "frosted glass unavailable, using the translucent panel");
    }
    let mut hotkeys = HotkeySet::default();
    hotkeys.apply(&cfg.hotkeys, settings_in_front());
    TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::Relaxed);
    let _tray = TrayIcon::add(hwnd);
    if _tray.is_none() {
        eprintln!("Could not add the tray icon");
    }
    println!(
        "Overlay running. {} shows/hides it, {} quits.",
        or_none(&cfg.hotkeys.toggle),
        or_none(&cfg.hotkeys.quit)
    );

    // The overlay is shown only while the game is the window in front, and only when it is switched on
    // (cfg.enabled: the hotkey, the tray menu and the settings window share it).
    // Set when the show/hide hotkey is pressed while no game is in front: shows the waiting/error panel even
    // though the game is not in front yet.
    let mut forced = false;
    let mut game_in_front = false;
    let mut glass_shown = false;
    let mut cfg_checked = Instant::now();
    let mut game_mon: Option<(i32, i32, i32, i32)> = None;
    let mut hist = History::default();
    // The Bar's width as last drawn (it depends on the text); 0 until it has been drawn.
    let mut bar_w = 0.0f32;
    let mut last_drawn = String::new();
    let mut drawn_once = false;
    let mut last = Instant::now() - REFRESH;
    let quit = kasumi::quit::QuitSignal::listen();
    let mut msg = MSG::default();
    loop {
        if quit.as_ref().is_some_and(|q| q.requested()) {
            return Ok(());
        }
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            match msg.message {
                WM_QUIT => return Ok(()),
                WM_HOTKEY => match HotkeySet::action(msg.wParam.0) {
                    Some(HotkeyAction::Quit) => return Ok(()),
                    Some(HotkeyAction::Toggle) => toggle_shown(&mut cfg, game_in_front, &mut forced),
                    Some(part) => toggle_part(&mut cfg, part),
                    None => {}
                },
                _ => {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
        if TRAY_TOGGLE.swap(false, Ordering::Relaxed) {
            toggle_shown(&mut cfg, game_in_front, &mut forced);
        }
        if TRAY_SETTINGS.swap(false, Ordering::Relaxed) {
            open_or_focus_settings(settings);
        }
        if cfg_checked.elapsed() >= Duration::from_millis(250) {
            cfg_checked = Instant::now();
            // Let the hotkeys go while the settings window is in front, so it can record new ones.
            hotkeys.apply(&cfg.hotkeys, settings_in_front());
            let fresh = Config::load();
            if fresh != cfg {
                cfg = fresh;
                kasumi::theme::set(&cfg.theme);
                hotkeys.apply(&cfg.hotkeys, settings_in_front());
                for s in [&mut panel, &mut pacing, &mut latency] {
                    s.last_pos = None;
                }
            }
        }
        if last.elapsed() < REFRESH {
            std::thread::sleep(Duration::from_millis(4));
            continue;
        }
        last = Instant::now();
        let lines = text.lock().unwrap().clone();
        let mut new_record = false;
        if lines != last_drawn {
            // A new record (about 30 a second): take in its frames and usage once.
            new_record = true;
            let rec = Record::parse(&lines);
            hist.ingest(&rec);
            game_in_front = rec.s("fg") == Some("1");
            game_mon = rec.s("mon").and_then(|v| {
                let p: Vec<i32> = v.split(',').filter_map(|n| n.parse().ok()).collect();
                (p.len() == 4).then(|| (p[0], p[1], p[2], p[3]))
            });
            last_drawn = lines.clone();
        }
        let visible = forced || (cfg.enabled && game_in_front);
        let work = game_mon.unwrap_or_else(primary_work_area);

        // The main panel.
        panel.set_shown(visible && cfg.show_panel);
        if !panel.shown && glass_shown {
            if let Some(host) = &glass {
                host.hide();
            }
            glass_shown = false;
        }
        let glass_on = FROSTED_GLASS && glass.is_some();
        if panel.shown {
            let (mut pw, ph) = cfg.panel_size();
            if cfg.style == PanelStyle::Bar && bar_w > 0.0 {
                pw = bar_w; // the width the bar was last drawn at
            }
            let (glass_w, glass_h) = ((pw * scale).round() as u32, (ph * scale).round() as u32);
            let pos = cfg.panel_position(work, glass_w as i32, glass_h as i32, scale);
            let moved = panel.place(pos, new_record);
            if let Some(host) = &glass {
                if glass_on {
                    if !glass_shown {
                        host.show(hwnd, pos.0, pos.1, glass_w, glass_h);
                        glass_shown = true;
                    } else if moved || new_record {
                        host.place(hwnd, pos.0, pos.1, glass_w, glass_h);
                    }
                } else if glass_shown {
                    host.hide();
                    glass_shown = false;
                }
            }
            // Redraw every tick, not only on new records, so the frame graph scrolls with the clock.
            match cfg.style {
                PanelStyle::Card => draw(&panel.gfx, &lines, &mut hist, pw, ph, &cfg, glass_on)?,
                PanelStyle::Bar => bar_w = draw_bar(&panel.gfx, &lines, &mut hist, &cfg)?,
            }
        }

        // The widgets: frame pacing and latency change with each record only.
        for (surface, widget, kind) in [(&mut pacing, cfg.pacing, WidgetKind::Pacing), (&mut latency, cfg.latency, WidgetKind::Latency)] {
            let was_shown = surface.shown;
            surface.set_shown(visible && widget.shown);
            if !surface.shown {
                continue;
            }
            let pos = kasumi::config::place(widget.pos_x, widget.pos_y, work, surface.w as i32, surface.h as i32, scale);
            surface.place(pos, new_record);
            if new_record || !was_shown {
                let (w, h) = (surface.w as f32 / scale, surface.h as f32 / scale);
                match kind {
                    WidgetKind::Pacing => draw_pacing(&surface.gfx, &lines, &mut hist, w, h, &cfg)?,
                    WidgetKind::Latency => draw_latency(&surface.gfx, &lines, &mut hist, w, h, &cfg)?,
                }
            }
        }
        if visible && !drawn_once {
            drawn_once = true;
            kasumi::collector::startup_log("overlay", "first frame drawn");
        }
    }
}

#[derive(Clone, Copy)]
enum WidgetKind {
    Pacing,
    Latency,
}

/// The show/hide hotkey or the tray menu. With a game in front it switches the overlay on or off and saves
/// that, so the settings window shows it too. Without one it shows the waiting panel until pressed
/// again, so the panel can be checked outside a game.
/// The registered global hotkeys. Ids are 1 + the action's place in `HotkeyAction::ALL`.
#[derive(Default)]
struct HotkeySet {
    /// What is registered now: the keys, and whether they are let go for the settings window.
    applied: Option<(Hotkeys, bool)>,
}

impl HotkeySet {
    /// Registers `keys`, or lets them all go while `paused`. Does nothing when that is already so.
    fn apply(&mut self, keys: &Hotkeys, paused: bool) {
        if self.applied.as_ref().is_some_and(|(k, p)| k == keys && *p == paused) {
            return;
        }
        unsafe {
            for (i, _) in HotkeyAction::ALL.iter().enumerate() {
                let _ = UnregisterHotKey(None, i as i32 + 1);
            }
            if !paused {
                for (i, &action) in HotkeyAction::ALL.iter().enumerate() {
                    let text = keys.get(action);
                    let Some((mods, vk)) = kasumi::config::parse_hotkey(text) else { continue };
                    if RegisterHotKey(None, i as i32 + 1, HOT_KEY_MODIFIERS(mods) | MOD_NOREPEAT, vk).is_err() {
                        eprintln!("Hotkey {text} ({}) is taken by another program", action.name());
                    }
                }
            }
        }
        self.applied = Some((keys.clone(), paused));
    }

    fn action(id: usize) -> Option<HotkeyAction> {
        HotkeyAction::ALL.get(id.checked_sub(1)?).copied()
    }
}

/// Whether the window in front is Kasumi's settings window (another kasumi.exe process).
fn settings_in_front() -> bool {
    let pid = kasumi::collector::foreground_pid();
    if pid == 0 || pid == std::process::id() {
        return false;
    }
    let own = std::env::current_exe().ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
    match (kasumi::collector::process_name(pid), own) {
        (Some(name), Some(own)) => name.to_lowercase() == own,
        _ => false,
    }
}

/// Shows or hides one part (from its hotkey) and saves it, so the settings window shows it too.
fn toggle_part(cfg: &mut Config, part: HotkeyAction) {
    match part {
        HotkeyAction::Panel => cfg.show_panel = !cfg.show_panel,
        HotkeyAction::Pacing => cfg.pacing.shown = !cfg.pacing.shown,
        HotkeyAction::Latency => cfg.latency.shown = !cfg.latency.shown,
        HotkeyAction::Toggle | HotkeyAction::Quit => return,
    }
    let _ = cfg.save();
}

fn or_none(key: &str) -> &str {
    if key.is_empty() { "(no key)" } else { key }
}

fn toggle_shown(cfg: &mut Config, game_in_front: bool, forced: &mut bool) {
    if game_in_front {
        cfg.enabled = !cfg.enabled;
        let _ = cfg.save();
        *forced = false;
    } else {
        *forced = !*forced;
    }
}

const NO_MONITOR: (i32, i32, i32, i32) = (0, 0, 0, 0);

fn primary_work_area() -> (i32, i32, i32, i32) {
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

struct Gfx {
    swapchain: IDXGISwapChain1,
    dc: ID2D1DeviceContext,
    factory: ID2D1Factory,
    dw: IDWriteFactory,
    f_head: IDWriteTextFormat,
    f_big: IDWriteTextFormat,
    f_val: IDWriteTextFormat,
    f_unit: IDWriteTextFormat,
    f_small: IDWriteTextFormat,
    // Kept alive: the composition tree shows the swap chain on the window.
    _dcomp: IDCompositionDevice,
    _target: IDCompositionTarget,
    _visual: IDCompositionVisual,
}

/// Windows 11 22H2+ can draw a desktop-acrylic blur behind a window, but only when the user's
/// transparency effects are on. On older Windows or with transparency off, the panel stays translucent.
fn glass_supported() -> bool {
    windows_build() >= 22621 && transparency_enabled()
}

fn windows_build() -> u32 {
    #[repr(C)]
    struct OsVersionInfoW {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform: u32,
        csd_version: [u16; 128],
    }
    unsafe {
        let Ok(nt) = GetModuleHandleW(w!("ntdll.dll")) else { return 0 };
        let Some(proc) = GetProcAddress(nt, windows::core::s!("RtlGetVersion")) else { return 0 };
        let rtl: unsafe extern "system" fn(*mut OsVersionInfoW) -> i32 = std::mem::transmute(proc);
        let mut info = OsVersionInfoW {
            size: std::mem::size_of::<OsVersionInfoW>() as u32,
            major: 0,
            minor: 0,
            build: 0,
            platform: 0,
            csd_version: [0; 128],
        };
        if rtl(&mut info) == 0 { info.build } else { 0 }
    }
}

fn transparency_enabled() -> bool {
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
    let mut value = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("EnableTransparency"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut core::ffi::c_void),
            Some(&mut size),
        )
    };
    // A missing value means Windows' default: transparency on.
    status != ERROR_SUCCESS || value != 0
}

/// A separate rounded window behind the overlay that asks DWM for a desktop-acrylic blur.
/// It is click-through and never takes focus. If it cannot be created, the overlay draws its
/// existing translucent panel instead.
struct GlassHost {
    hwnd: HWND,
}

impl GlassHost {
    unsafe fn create() -> Option<Self> {
        use windows::Win32::Graphics::Dwm::{
            DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWA_SYSTEMBACKDROP_TYPE,
            DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
        };
        use windows::Win32::UI::Controls::MARGINS;
        use windows::core::BOOL;

        let instance = GetModuleHandleW(None).ok()?;
        let class = w!("KasumiGlass");
        let _ = RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(glass_wndproc),
            hInstance: instance.into(),
            lpszClassName: class,
            ..Default::default()
        });
        // WS_CAPTION lets DWM apply the system backdrop; glass_wndproc removes the frame itself.
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class,
            w!(""),
            WS_POPUP | WS_CAPTION | WS_DISABLED,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(instance.into()),
            None,
        )
        .ok()?;

        // Fixed dark tint, matching the dark overlay colours on a light Windows theme.
        let dark = BOOL(1);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const _ as *const core::ffi::c_void,
            std::mem::size_of_val(&dark) as u32,
        );
        let margins = MARGINS { cxLeftWidth: -1, cxRightWidth: -1, cyTopHeight: -1, cyBottomHeight: -1 };
        if DwmExtendFrameIntoClientArea(hwnd, &margins).is_err() {
            let _ = DestroyWindow(hwnd);
            return None;
        }
        let backdrop = 3i32; // DWMSBT_TRANSIENTWINDOW (desktop acrylic)
        if DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &backdrop as *const _ as *const core::ffi::c_void,
            std::mem::size_of_val(&backdrop) as u32,
        )
        .is_err()
        {
            let _ = DestroyWindow(hwnd);
            return None;
        }
        let corner = 2i32; // DWMWCP_ROUND (matches GLASS_RADIUS at 96 dpi)
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const core::ffi::c_void,
            std::mem::size_of_val(&corner) as u32,
        );
        // DWM flattens acrylic on inactive windows; tell it to render this no-activate window as active.
        let _ = SendMessageW(hwnd, WM_NCACTIVATE, Some(WPARAM(1)), Some(LPARAM(0)));
        let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
        Some(GlassHost { hwnd })
    }

    /// Places the blur window directly behind the overlay.
    unsafe fn place(&self, overlay: HWND, x: i32, y: i32, w: u32, h: u32) {
        let _ = SetWindowPos(self.hwnd, Some(overlay), x, y, w as i32, h as i32, SWP_NOACTIVATE);
    }

    /// Shows the blur window below the overlay and tells DWM to keep it active-looking.
    unsafe fn show(&self, overlay: HWND, x: i32, y: i32, w: u32, h: u32) {
        let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        // ShowWindow can raise the blur window above the overlay, so place it afterwards.
        self.place(overlay, x, y, w, h);
        let _ = SendMessageW(self.hwnd, WM_NCACTIVATE, Some(WPARAM(1)), Some(LPARAM(0)));
    }

    unsafe fn hide(&self) {
        let _ = ShowWindow(self.hwnd, SW_HIDE);
    }
}

impl Drop for GlassHost {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

unsafe extern "system" fn glass_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        // Collapse the caption and border that were only added for DWM's backdrop.
        WM_NCCALCSIZE => LRESULT(0),
        WM_ERASEBKGND => LRESULT(1),
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn create_graphics(hwnd: HWND, w: u32, h: u32, scale: f32) -> Result<Gfx> {
    let mut device: Option<ID3D11Device> = None;
    D3D11CreateDevice(
        None,
        D3D_DRIVER_TYPE_HARDWARE,
        HMODULE::default(),
        D3D11_CREATE_DEVICE_BGRA_SUPPORT,
        Some(&[D3D_FEATURE_LEVEL_11_0]),
        D3D11_SDK_VERSION,
        Some(&mut device),
        None,
        None,
    )?;
    kasumi::collector::startup_log("overlay", "  Direct3D device created");
    let dxgi_device: IDXGIDevice = device.unwrap().cast()?;
    if GPU_NAME.get().is_none() {
        if let Ok(desc) = dxgi_device.GetAdapter().and_then(|a| a.GetDesc()) {
            let n = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
            let _ = GPU_NAME.set(short_gpu_name(&String::from_utf16_lossy(&desc.Description[..n])));
        }
    }

    let dxgi_factory: IDXGIFactory2 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))?;
    let desc = DXGI_SWAP_CHAIN_DESC1 {
        Width: w,
        Height: h,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: 2,
        SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
        AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
        ..Default::default()
    };
    let swapchain = dxgi_factory.CreateSwapChainForComposition(&dxgi_device, &desc, None)?;

    kasumi::collector::startup_log("overlay", "  swap chain created");
    let d2d: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, Some(&D2D1_FACTORY_OPTIONS::default()))?;
    let dc = d2d.CreateDevice(&dxgi_device)?.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
    let surface: IDXGISurface = swapchain.GetBuffer(0)?;
    let props = D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
        dpiX: 96.0 * scale,
        dpiY: 96.0 * scale,
        bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
        ..Default::default()
    };
    let bitmap = dc.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
    dc.SetTarget(&bitmap);
    dc.SetDpi(96.0 * scale, 96.0 * scale);
    // Grayscale text antialiasing: ClearType needs an opaque background, the panel is translucent.
    dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);

    kasumi::collector::startup_log("overlay", "  Direct2D ready");
    let dcomp: IDCompositionDevice = DCompositionCreateDevice(&dxgi_device)?;
    let target = dcomp.CreateTargetForHwnd(hwnd, true)?;
    let visual = dcomp.CreateVisual()?;
    visual.SetContent(&swapchain)?;
    target.SetRoot(&visual)?;
    dcomp.Commit()?;

    kasumi::collector::startup_log("overlay", "  composition ready");
    let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
    let format = |size: f32, weight: DWRITE_FONT_WEIGHT, align: DWRITE_TEXT_ALIGNMENT| -> Result<IDWriteTextFormat> {
        // Maple Mono NF (the user's font); DirectWrite falls back to another font if it is missing.
        let f = dw.CreateTextFormat(w!("Maple Mono NF"), None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("en-us"))?;
        f.SetTextAlignment(align)?;
        f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        Ok(f)
    };
    let lead = DWRITE_TEXT_ALIGNMENT_LEADING;
    Ok(Gfx {
        swapchain,
        factory: dc.GetFactory()?,
        dc,
        f_head: format(17.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, lead)?,
        f_big: format(46.0, DWRITE_FONT_WEIGHT_BOLD, lead)?,
        f_val: format(17.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, lead)?,
        f_unit: format(12.0, DWRITE_FONT_WEIGHT_MEDIUM, lead)?,
        f_small: format(12.0, DWRITE_FONT_WEIGHT_MEDIUM, lead)?,
        dw,
        _dcomp: dcomp,
        _target: target,
        _visual: visual,
    })
}

/// The colours of the current theme (see `kasumi::theme`).
fn th() -> &'static kasumi::theme::Colors {
    kasumi::theme::colors()
}

fn rgb(hex: u32, a: f32) -> D2D1_COLOR_F {
    let c = |shift: u32| ((hex >> shift) & 0xff) as f32 / 255.0;
    D2D1_COLOR_F { r: c(16), g: c(8), b: c(0), a }
}

fn rect(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F { left, top, right, bottom }
}

fn pt(x: f32, y: f32) -> Vector2 {
    Vector2::new(x, y)
}

/// Green when relaxed, yellow when busy, red when maxed out.
fn load_color(pct: f32) -> u32 {
    if pct >= 95.0 {
        th().red
    } else if pct >= 80.0 {
        th().yellow
    } else {
        th().green
    }
}

/// Red at 85 °C and up, yellow from 75 °C, else the plain text colour.
fn temp_color(c: f32) -> u32 {
    if c >= 85.0 {
        th().red
    } else if c >= 75.0 {
        th().yellow
    } else {
        th().fg
    }
}

/// Colour for a low (1% when `strict`, else 0.1%) against the average fps: plain while it is a normal
/// dip, yellow, then red when frames stall hard enough to feel as a stutter.
fn lows_color(low: f32, avg: f32, strict: bool) -> u32 {
    let frac = if avg > 0.0 { low / avg } else { 1.0 };
    let (ok, warn) = if strict { (0.75, 0.5) } else { (0.5, 0.3) };
    if frac >= ok {
        th().fg
    } else if frac >= warn {
        th().yellow
    } else {
        th().red
    }
}

/// The fields of one collector record (see src/bin/collector.rs).
struct Record<'a>(HashMap<&'a str, &'a str>);

impl<'a> Record<'a> {
    fn parse(line: &'a str) -> Self {
        Record(line.split('\u{1f}').filter_map(|f| f.split_once('=')).collect())
    }
    fn s(&self, k: &str) -> Option<&'a str> {
        self.0.get(k).copied().filter(|v| !v.is_empty())
    }
    fn f(&self, k: &str) -> Option<f32> {
        self.s(k)?.parse().ok()
    }
}

/// State the overlay keeps between records: usage history for the row graphs, the timeline of displayed
/// frames for the frame graph, and how far the data trails the clock.
#[derive(Default)]
struct History {
    gpu: VecDeque<f32>,
    cpu: VecDeque<f32>,
    last_push: Option<Instant>,
    graph_top: f32,
    /// (end time in 100 ns system-clock units, frame time ms), oldest first.
    frames: VecDeque<(i64, f32)>,
    /// How far behind the clock the newest frame data arrives, eased (100 ns units).
    lag: f64,
    game: String,
    /// Right edge of the frame graph last drawn (100 ns units); the view only moves forward.
    view_end: f64,
    /// Every frame since the game appeared, for the pacing widget.
    session: Session,
    /// Where frame time goes, one sample per 100 ms, for the latency widget.
    spans: VecDeque<Spans>,
    /// The latency graph's scale, eased.
    spans_top: f32,
    /// Hitches seen in the last minute: (frame end, frame time ms), oldest first, for the Bar.
    hitches: VecDeque<(i64, f32)>,
    /// End time of the newest frame already checked for a hitch.
    hitch_seen: i64,
}

/// All frames since the game appeared: count, total time and a histogram of frame times, so the
/// session average and lows cover the whole session, not only the last seconds.
struct Session {
    start: Instant,
    frames: u64,
    total_ms: f64,
    /// Frame counts per `SESSION_BUCKET_MS` slice of frame time; the last bucket holds everything longer.
    buckets: Vec<u32>,
}

const SESSION_BUCKET_MS: f32 = 0.005;
const SESSION_BUCKETS: usize = 40_000; // up to 200 ms

impl Default for Session {
    fn default() -> Self {
        Session { start: Instant::now(), frames: 0, total_ms: 0.0, buckets: vec![0; SESSION_BUCKETS] }
    }
}

impl Session {
    fn add(&mut self, ms: f32) {
        self.frames += 1;
        self.total_ms += ms as f64;
        let i = ((ms / SESSION_BUCKET_MS) as usize).min(SESSION_BUCKETS - 1);
        self.buckets[i] += 1;
    }

    fn avg_fps(&self) -> Option<f32> {
        (self.frames >= 2 && self.total_ms > 0.0).then(|| (self.frames as f64 * 1000.0 / self.total_ms) as f32)
    }

    /// The fps of the frame time that `q` of the frames are faster than (0.99 for the 1% low), as the
    /// collector computes its lows. Needs a few hundred frames to mean something.
    fn low_fps(&self, q: f64) -> Option<f32> {
        if self.frames < 200 {
            return None;
        }
        // The small allowance keeps float error (0.001 x 1000 = 1.0000000000000009) from adding a frame.
        let slower = ((1.0 - q) * self.frames as f64 - 1e-9).ceil().max(1.0) as u64;
        let mut seen = 0u64;
        for (i, &n) in self.buckets.iter().enumerate().rev() {
            seen += n as u64;
            if seen >= slower {
                let ms = (i as f32 + 0.5) * SESSION_BUCKET_MS;
                return Some(1000.0 / ms);
            }
        }
        None
    }

    /// Seconds since the game appeared.
    fn seconds(&self) -> f32 {
        self.start.elapsed().as_secs_f32()
    }

    /// Time since the game appeared, as m:ss or h:mm:ss.
    fn elapsed(&self) -> String {
        let s = self.start.elapsed().as_secs();
        if s >= 3600 {
            format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
        } else {
            format!("{}:{:02}", s / 60, s % 60)
        }
    }
}

/// Where one frame's time goes (ms), averaged over the collector's window. Simulation and render submit
/// come from Reflex markers only.
#[derive(Clone, Copy, Default)]
struct Spans {
    sim: Option<f32>,
    submit: Option<f32>,
    cpu: Option<f32>,
    gpu: Option<f32>,
    screen: Option<f32>,
}

/// The latency graph keeps 10 s.
const SPANS_LEN: usize = 100;

const HISTORY_LEN: usize = 60; // 6 s, one sample per 100 ms
const TICKS_PER_MS: f64 = 10_000.0;
const GRAPH_SPAN: f64 = 2_000.0 * TICKS_PER_MS; // the frame graph shows 2 s
const MIN_LAG: f64 = 40.0 * TICKS_PER_MS;
const MAX_LAG: f64 = 1_000.0 * TICKS_PER_MS;

/// The system clock in 100 ns units since 1601: the clock event tracing timestamps use.
fn now_ticks() -> i64 {
    use windows::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;
    let ft = unsafe { GetSystemTimePreciseAsFileTime() };
    (((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64) as i64
}

impl History {
    /// Takes in a new record: frame timeline, data lag, and (every 100 ms) the usage samples.
    fn ingest(&mut self, rec: &Record) {
        let now = now_ticks();
        let game = rec.s("name").unwrap_or("");
        if game != self.game || rec.s("status").is_some() {
            self.game = game.to_string();
            self.frames.clear();
            self.graph_top = 0.0;
            self.view_end = 0.0;
            self.session = Session::default();
            self.spans.clear();
            self.spans_top = 0.0;
        }
        if let (Some(t0), Some(ft)) = (rec.s("ft_t0").and_then(|v| v.parse::<i64>().ok()), rec.s("ft")) {
            let mut t = t0 as f64;
            let newest_known = self.frames.back().map_or(i64::MIN, |f| f.0);
            let mut added = false;
            for ms in ft.split(',').filter_map(|v| v.parse::<f32>().ok()) {
                t += ms as f64 * TICKS_PER_MS;
                // Records overlap (each carries the last 3 s); keep only frames newer than what we have.
                if t as i64 > newest_known {
                    self.frames.push_back((t as i64, ms));
                    self.session.add(ms);
                    added = true;
                }
            }
            // Measure the delivery lag only when new frames came in: a stutter (no frames for a while) is not
            // a delivery delay, and counting it would push the view back and make the graph rubber-band.
            if let (true, Some(&(newest, _))) = (added, self.frames.back()) {
                // Rise quickly when data comes later than expected, settle slowly, so the view does not
                // jerk back and forth; new frames then slide in at the right edge.
                let measured = (now - newest) as f64 + 15.0 * TICKS_PER_MS;
                let rate = if measured > self.lag { 0.3 } else { 0.02 };
                self.lag = (self.lag + (measured - self.lag) * rate).clamp(MIN_LAG, MAX_LAG);
            }
        }
        while self.frames.front().is_some_and(|f| (f.0 as f64) < now as f64 - GRAPH_SPAN - MAX_LAG - 1.0e7) {
            self.frames.pop_front();
        }

        // Usage changes twice a second; sample it every 100 ms for the row graphs.
        if self.last_push.is_some_and(|t| t.elapsed() < Duration::from_millis(100)) {
            return;
        }
        self.last_push = Some(Instant::now());
        for (q, v) in [(&mut self.gpu, rec.f("gpu_util")), (&mut self.cpu, rec.f("cpu_pct"))] {
            if let Some(v) = v {
                q.push_back(v);
                if q.len() > HISTORY_LEN {
                    q.pop_front();
                }
            }
        }
        if rec.s("status").is_some() {
            return;
        }
        let positive = |k: &str| rec.f(k).filter(|v| *v > 0.0);
        self.spans.push_back(Spans {
            sim: positive("t_sim"),
            submit: positive("t_submit"),
            cpu: positive("cpu_ms"),
            gpu: positive("gpu_ms"),
            screen: positive("to_screen"),
        });
        if self.spans.len() > SPANS_LEN {
            self.spans.pop_front();
        }
    }

    /// Eases the frame graph's scale toward `target` (about half a second at 60 redraws a second).
    fn ease_top(&mut self, target: f32) -> f32 {
        let rate = 0.03;
        self.graph_top = if self.graph_top <= 0.0 { target } else { self.graph_top + (target - self.graph_top) * rate };
        self.graph_top
    }
}

struct Painter<'a> {
    gfx: &'a Gfx,
    shadow: ID2D1SolidColorBrush,
}

impl Painter<'_> {
    unsafe fn brush(&self, hex: u32, a: f32) -> Result<ID2D1SolidColorBrush> {
        self.gfx.dc.CreateSolidColorBrush(&rgb(hex, a), None)
    }
    /// Text with a dark outline, left edge at `x`, vertically centred on `cy`. Returns the right edge.
    unsafe fn text(&self, s: &str, format: &IDWriteTextFormat, x: f32, cy: f32, hex: u32) -> Result<f32> {
        let s16: Vec<u16> = s.encode_utf16().collect();
        let w = self.width(s, format)?;
        let r = |dx: f32, dy: f32| rect(x + dx, cy - 20.0 + dy, x + w + 4.0 + dx, cy + 20.0 + dy);
        let dc = &self.gfx.dc;
        for (dx, dy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0), (0.0, 1.5)] {
            dc.DrawText(&s16, format, &r(dx, dy), &self.shadow, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
        }
        dc.DrawText(&s16, format, &r(0.0, 0.0), &self.brush(hex, 1.0)?, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
        Ok(x + w)
    }
    unsafe fn width(&self, s: &str, format: &IDWriteTextFormat) -> Result<f32> {
        let s: Vec<u16> = s.encode_utf16().collect();
        let layout = self.gfx.dw.CreateTextLayout(&s, format, 2000.0, 100.0)?;
        let mut m = DWRITE_TEXT_METRICS::default();
        layout.GetMetrics(&mut m)?;
        Ok(m.widthIncludingTrailingWhitespace)
    }
    /// A value in the value font followed by a smaller unit, ending at `right`.
    unsafe fn value_unit(&self, value: &str, unit: &str, right: f32, cy: f32, hex: u32) -> Result<()> {
        let g = self.gfx;
        let uw = self.width(unit, &g.f_unit)?;
        let vw = self.width(value, &g.f_val)?;
        // As in Kasumi: "98%" stays tight, other units get a small gap ("71 °C", "8.5 ms").
        let gap = if unit.starts_with('%') { 0.0 } else { 4.0 };
        let x = right - uw - gap - vw;
        self.text(value, &g.f_val, x, cy, hex)?;
        // The unit sits on the value's baseline: nudge it down by the difference in font size.
        self.text(unit, &g.f_unit, x + vw + gap, cy + 2.5, th().dim)?;
        Ok(())
    }
    unsafe fn rounded(&self, r: D2D_RECT_F, radius: f32, hex: u32, a: f32) -> Result<()> {
        self.gfx.dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius }, &self.brush(hex, a)?);
        Ok(())
    }
    unsafe fn divider(&self, x0: f32, x1: f32, y: f32) -> Result<()> {
        self.gfx.dc.DrawLine(pt(x0, y), pt(x1, y), &self.brush(th().divider, 1.0)?, 1.0, None);
        Ok(())
    }
    /// An area graph of `values` (oldest first, evenly spaced) in `r`, scaled to `top`.
    unsafe fn area(&self, r: D2D_RECT_F, values: &[f32], top: f32, hex: u32) -> Result<()> {
        if values.len() < 2 {
            return Ok(());
        }
        let n = values.len() as f32 - 1.0;
        let pts: Vec<Vector2> = values
            .iter()
            .enumerate()
            .map(|(i, v)| pt(r.left + i as f32 / n * (r.right - r.left), r.bottom - (v / top).clamp(0.0, 1.0) * (r.bottom - r.top)))
            .collect();
        self.curve(r, &pts, hex)
    }

    /// A smooth curve through `pts` (left to right, increasing x) with a soft fill down to the bottom of `r`.
    /// Monotone cubic interpolation (Fritsch-Carlson) drawn as Bézier segments: the curve bends smoothly
    /// but never rises above or dips below its neighbouring points, so spikes stay clean peaks without
    /// the bulges a Catmull-Rom spline puts around them.
    unsafe fn curve(&self, r: D2D_RECT_F, pts: &[Vector2], hex: u32) -> Result<()> {
        if pts.len() < 2 {
            return Ok(());
        }
        let n = pts.len();
        let h: Vec<f32> = (0..n - 1).map(|i| (pts[i + 1].X - pts[i].X).max(1e-3)).collect();
        let d: Vec<f32> = (0..n - 1).map(|i| (pts[i + 1].Y - pts[i].Y) / h[i]).collect();
        let mut m = vec![0.0f32; n];
        m[0] = d[0];
        m[n - 1] = d[n - 2];
        for k in 1..n - 1 {
            if d[k - 1] * d[k] > 0.0 {
                let (w1, w2) = (2.0 * h[k] + h[k - 1], h[k] + 2.0 * h[k - 1]);
                m[k] = (w1 + w2) / (w1 / d[k - 1] + w2 / d[k]);
            }
            // Opposite slopes (a peak or a dip) or a flat side: a flat tangent, so no overshoot.
        }
        let segments: Vec<D2D1_BEZIER_SEGMENT> = (0..n - 1)
            .map(|k| {
                let third = h[k] / 3.0;
                D2D1_BEZIER_SEGMENT {
                    point1: pt(pts[k].X + third, pts[k].Y + m[k] * third),
                    point2: pt(pts[k + 1].X - third, pts[k + 1].Y - m[k + 1] * third),
                    point3: pts[k + 1],
                }
            })
            .collect();
        let f = &self.gfx.factory;
        let fill = f.CreatePathGeometry()?;
        let sink = fill.Open()?;
        sink.BeginFigure(pt(pts[0].X, r.bottom), D2D1_FIGURE_BEGIN_FILLED);
        sink.AddLine(pts[0]);
        sink.AddBeziers(&segments);
        sink.AddLine(pt(pts[pts.len() - 1].X, r.bottom));
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;
        self.gfx.dc.FillGeometry(&fill, &self.brush(hex, 0.28)?, None);
        let line = f.CreatePathGeometry()?;
        let sink = line.Open()?;
        sink.BeginFigure(pts[0], D2D1_FIGURE_BEGIN_HOLLOW);
        sink.AddBeziers(&segments);
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        sink.Close()?;
        self.gfx.dc.DrawGeometry(&line, &self.brush(hex, 1.0)?, 1.5, None);
        Ok(())
    }
    /// Straight segments through `pts`, no fill.
    unsafe fn polyline(&self, pts: &[Vector2], hex: u32, alpha: f32, width: f32) -> Result<()> {
        if pts.len() < 2 {
            return Ok(());
        }
        let line = self.gfx.factory.CreatePathGeometry()?;
        let sink = line.Open()?;
        sink.BeginFigure(pts[0], D2D1_FIGURE_BEGIN_HOLLOW);
        sink.AddLines(&pts[1..]);
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        sink.Close()?;
        self.gfx.dc.DrawGeometry(&line, &self.brush(hex, alpha)?, width, None);
        Ok(())
    }
    /// Text whose right edge is at `right`.
    unsafe fn text_right(&self, s: &str, format: &IDWriteTextFormat, right: f32, cy: f32, hex: u32) -> Result<f32> {
        let x = right - self.width(s, format)?;
        self.text(s, format, x, cy, hex)?;
        Ok(x)
    }
    /// A horizontal fill bar for used / total.
    unsafe fn bar(&self, r: D2D_RECT_F, frac: f32, hex: u32) -> Result<()> {
        self.rounded(r, 2.0, th().divider, 1.0)?;
        let fill = rect(r.left, r.top, r.left + frac.clamp(0.0, 1.0) * (r.right - r.left), r.bottom);
        self.rounded(fill, 2.0, hex, 1.0)
    }
}

const PAD: f32 = 14.0;
// Right edges of the four value columns in the rows, and the row graph area.
const COLS: [f32; 4] = [146.0, 214.0, 274.0, 330.0];
const SPARK: (f32, f32) = (342.0, 406.0);

unsafe fn draw(gfx: &Gfx, line: &str, hist: &mut History, w: f32, _h: f32, cfg: &Config, glass: bool) -> Result<()> {
    let rec = Record::parse(line);
    let p = Painter { gfx, shadow: gfx.dc.CreateSolidColorBrush(&rgb(0x000000, 0.55), None)? };
    let g = gfx;
    let dc = &gfx.dc;

    // Layout depends on which parts are enabled in the config. The window is larger than the panel
    // (it is fully click-through and transparent), so a shorter panel just leaves empty space.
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

    dc.BeginDraw();
    dc.Clear(Some(&rgb(0, 0.0)));
    let (radius, panel_alpha) = if glass {
        (GLASS_RADIUS, cfg.opacity * GLASS_TINT)
    } else {
        (PANEL_RADIUS, cfg.opacity)
    };
    p.rounded(rect(0.0, 0.0, w, panel_h), radius, th().panel, panel_alpha)?;

    // Header: render API and display mode.
    let api = rec.s("api").unwrap_or("Kasumi");
    p.text(api, &g.f_head, PAD, 24.0, th().blue)?;
    if let Some(mode) = rec.s("mode") {
        let ok = rec.s("mode_ok") == Some("1");
        let mw = p.width(mode, &g.f_head)?;
        p.text(mode, &g.f_head, w - PAD - mw, 24.0, if ok { th().green } else { th().orange })?;
    }
    p.divider(PAD, w - PAD, 44.0)?;

    // Frame section: displayed fps, frame time, lows, real fps / frame generation, frame-time graph.
    let sec = rect(PAD, sec_top, w - PAD, sec_top + sec_h);
    p.rounded(sec, 10.0, th().section, 0.9)?;
    match rec.s("status") {
        Some(status) => {
            p.text(status, &g.f_val, sec.left + 14.0, sec_top + sec_h / 2.0, th().dim)?;
        }
        None => {
            let fps = rec.s("shown").or(rec.s("fps")).unwrap_or("0");
            let right = p.text(fps, &g.f_big, sec.left + 12.0, sec_top + 30.0, th().green)?;
            if let Some(ms) = rec.f("ms").map(|v| format!("{v:.1}")) {
                let ms = ms.as_str();
                let vw = p.width(ms, &g.f_val)?;
                p.value_unit(ms, "ms", right + 16.0 + vw + 4.0 + p.width("ms", &g.f_unit)?, sec_top + 35.0, th().fg)?;
            }
            // Real frames and frame generation, under the frame time.
            if cfg.show_framegen {
                let fg_line = match (rec.s("real"), rec.f("ratio")) {
                    (Some(real), Some(r)) if r > 1.05 => {
                        let kind = rec.s("fg_kind").unwrap_or("FG");
                        Some((format!("real {real} · {kind} {r:.1}×"), frame_gen_color(&rec)))
                    }
                    (Some(real), Some(_)) => Some((format!("real {real} · no FG"), th().comment)),
                    _ => None,
                };
                if let Some((s, color)) = fg_line {
                    p.text(&s, &g.f_small, right + 16.0, sec_top + 54.0, color)?;
                }
            }
            // 1% and 0.1% lows on the right.
            if cfg.show_lows {
                let avg = rec.f("fps").unwrap_or(0.0);
                for (label, key, dy, strict) in [("1%", "low1", 20.0, true), ("0.1%", "low01", 42.0, false)] {
                    if let Some(low) = rec.f(key) {
                        let v = format!("{low:.0}");
                        let v = v.as_str();
                        let vw = p.width(v, &g.f_val)?;
                        p.text(v, &g.f_val, sec.right - 12.0 - vw, sec_top + dy, lows_color(low, avg, strict))?;
                        let lw = p.width(label, &g.f_unit)?;
                        p.text(label, &g.f_unit, sec.right - 12.0 - vw - 6.0 - lw, sec_top + dy + 2.5, th().dim)?;
                    }
                }
            }
            if cfg.show_graph {
                frame_graph(&p, rect(sec.left + 10.0, sec_top + 70.0, sec.right - 10.0, sec.bottom - 8.0), hist)?;
            }
        }
    }
    // The divider only separates the frame section from rows or a footer under it.
    if row_count > 0 || footer_shown {
        p.divider(PAD, w - PAD, divider_y)?;
    }

    // Hardware rows. The limit chip marks the CPU or GPU when it sets the frame rate.
    let verdict = rec.s("verdict");
    let row = |label: &str, color: u32, cy: f32, limit: bool| -> Result<()> {
        if limit {
            let lw = p.width(label, &g.f_head)?;
            p.rounded(rect(PAD - 6.0, cy - 13.0, PAD + lw + 6.0, cy + 13.0), 6.0, color, 0.28)?;
        }
        p.text(label, &g.f_head, PAD, cy, color)?;
        Ok(())
    };
    let spark = |cy: f32| rect(SPARK.0, cy - 11.0, SPARK.1, cy + 11.0);
    let mut cy = first_cy;

    // GPU: usage, busy time per frame, temperature, power, usage graph.
    if cfg.show_gpu {
        row("GPU", th().teal, cy, verdict == Some("GPU bound"))?;
        if let Some(u) = rec.f("gpu_util") {
            p.value_unit(&format!("{u:.0}"), "%", COLS[0], cy, load_color(u))?;
        }
        if let Some(ms) = rec.f("gpu_ms").filter(|&v| v > 0.0) {
            p.value_unit(&format!("{ms:.1}"), "ms", COLS[1], cy, th().fg)?;
        }
        if let Some(t) = rec.s("gpu_temp") {
            p.value_unit(t, "°C", COLS[2], cy, t.parse().map_or(th().fg, temp_color))?;
        }
        if let Some(pw) = rec.s("gpu_power") {
            p.value_unit(pw, "W", COLS[3], cy, th().fg)?;
        }
        p.area(spark(cy), &hist.gpu.iter().copied().collect::<Vec<_>>(), 100.0, th().teal)?;
        cy += 32.0;
    }

    // CPU: usage, busy time per frame (Reflex), the game's share, usage graph.
    if cfg.show_cpu {
        row("CPU", th().orange, cy, verdict == Some("CPU bound"))?;
        if let Some(u) = rec.f("cpu_pct") {
            p.value_unit(&format!("{u:.0}"), "%", COLS[0], cy, load_color(u))?;
        }
        if let Some(ms) = rec.f("cpu_ms") {
            p.value_unit(&format!("{ms:.1}"), "ms", COLS[1], cy, th().fg)?;
        }
        if let Some(gp) = rec.s("cpu_game") {
            p.value_unit(gp, "% game", COLS[3], cy, th().dim)?;
        }
        p.area(spark(cy), &hist.cpu.iter().copied().collect::<Vec<_>>(), 100.0, th().orange)?;
        cy += 32.0;
    }

    // VRAM and RAM: used / total, the game's share where known, fill bar.
    for (show, label, color, prefix) in [
        (cfg.show_vram, "VRAM", th().blue, "vram"),
        (cfg.show_ram, "RAM", th().magenta, "ram"),
    ] {
        if !show {
            continue;
        }
        row(label, color, cy, false)?;
        let (used, total) = (rec.f(&format!("{prefix}_used")), rec.f(&format!("{prefix}_total")));
        if let (Some(used), Some(total)) = (used, total) {
            p.value_unit(&format!("{used:.1} / {total:.1}"), "GB", COLS[1] + 20.0, cy, th().fg)?;
            p.bar(rect(SPARK.0, cy - 3.0, SPARK.1, cy + 3.0), used / total, color)?;
        }
        if let Some(game) = rec.s(&format!("{prefix}_game")) {
            p.value_unit(game, "GB game", COLS[3], cy, th().dim)?;
        }
        cy += 32.0;
    }

    // Footer: latency and the verdict.
    if footer_shown {
        if cfg.show_latency {
            // Frame start -> on screen: the CPU part, then present -> scanout when it is known.
            if let Some(lat) = rec.f("lat") {
                let total = lat + rec.f("to_screen").unwrap_or(0.0);
                p.text(&format!("latency {total:.1} ms"), &g.f_small, PAD, footer_cy, th().comment)?;
            }
        }
        if cfg.show_verdict {
            if let Some(v) = verdict {
                let vw = p.width(v, &g.f_small)?;
                let color = if matches!(v, "balanced" | "frame cap") { th().green } else { th().orange };
                p.text(v, &g.f_small, w - PAD - vw, footer_cy, color)?;
            }
        }
    }

    dc.EndDraw(None, None)?;
    gfx.swapchain.Present(1, DXGI_PRESENT(0)).ok()
}

/// How long the Bar shows a hitch's frame time in red after it happens.
const HITCH_SHOW: f64 = 3_000.0 * TICKS_PER_MS;

impl History {
    /// Records frames newer than the last check that took over twice the typical frame time, and
    /// forgets hitches older than a minute.
    fn note_hitches(&mut self) {
        let mut recent: Vec<f32> = self.frames.iter().rev().take(240).map(|f| f.1).collect();
        if recent.len() < 30 {
            return;
        }
        recent.sort_by(f32::total_cmp);
        let median = recent[recent.len() / 2];
        let seen = self.hitch_seen;
        for &(t, ms) in self.frames.iter().filter(|f| f.0 > seen) {
            if ms > median * 2.0 {
                self.hitches.push_back((t, ms));
            }
        }
        self.hitch_seen = self.frames.back().map_or(seen, |f| f.0);
        let cut = self.hitch_seen - (60_000.0 * TICKS_PER_MS) as i64;
        while self.hitches.front().is_some_and(|h| h.0 < cut) {
            self.hitches.pop_front();
        }
    }

    /// The frame time of a hitch that happened in the last few seconds, if any.
    fn fresh_hitch(&self) -> Option<f32> {
        let now = now_ticks() as f64 - self.lag;
        self.hitches.iter().rev().find(|h| now - (h.0 as f64) < HITCH_SHOW).map(|h| h.1)
    }
}

/// What frame generation is running, as a short label ("DLSS", "DLSS 4×" for multi-frame, "FSR", "XeSS", or
/// "FG" when the game loads no known library, as with driver-level generation), or None while
/// no generated frames show up.
fn frame_gen_label(rec: &Record) -> Option<String> {
    let ratio = rec.f("ratio").filter(|r| *r > 1.05)?;
    rec.s("real")?;
    Some(match rec.s("fg_kind") {
        Some("DLSS") if ratio >= 2.5 => format!("DLSS {:.0}×", ratio.round()),
        Some(kind) => kind.into(),
        None => "FG".into(),
    })
}

/// The colour of the frame generation label, after its maker: DLSS in NVIDIA green, FSR in AMD red,
/// XeSS in Intel blue, and magenta when the kind is unknown.
fn frame_gen_color(rec: &Record) -> u32 {
    match rec.s("fg_kind") {
        Some("DLSS") => th().green,
        Some("FSR") => th().red,
        Some("XeSS") => th().blue,
        _ => th().magenta,
    }
}

/// The Bar style: one slim strip, its groups set apart by spacing. Three tiers: the fps is big;
/// frame time, its trace and the lows are bright; the GPU, CPU and memory are muted, so a warning colour
/// stands out on them. Frame generation shows left of the fps only while it runs. A hitch shows
/// its frame time in red for a few seconds, and the part that limits the frame rate gets a tint on
/// its label. Each group takes the room of its template (`BarGroup::template`), so the width holds
/// while the numbers change. Returns the drawn width.
unsafe fn draw_bar(gfx: &Gfx, line: &str, hist: &mut History, cfg: &Config) -> Result<f32> {
    let rec = Record::parse(line);
    let p = Painter { gfx, shadow: gfx.dc.CreateSolidColorBrush(&rgb(0x000000, 0.55), None)? };
    let g = gfx;
    let h = BAR_HEIGHT;
    let cy = h / 2.0;
    let waiting = rec.s("status");
    let verdict = if cfg.show_verdict { rec.s("verdict") } else { None };
    hist.note_hitches();

    // A piece of a group: text in the big or small font (with a tint behind it), or the trace.
    enum Kind {
        Text { big: bool, tint: bool },
        Trace,
    }
    struct Piece {
        text: String,
        kind: Kind,
        color: u32,
        gap: f32,
    }
    let piece = |text: &str, color: u32, gap: f32| Piece { text: text.into(), kind: Kind::Text { big: false, tint: false }, color, gap };
    let tinted = |text: &str, color: u32, gap: f32, tint: bool| Piece { text: text.into(), kind: Kind::Text { big: false, tint }, color, gap };
    let num = |v: Option<f32>, digits: usize| v.map_or(String::from("–"), |v| format!("{v:.digits$}"));
    let font = |big: bool| if big { &g.f_head } else { &g.f_small };
    // Hardware values are muted unless they need attention.
    let load = |pct: f32| if pct >= 95.0 { th().red } else { th().dim };
    let temp = |c: f32| match temp_color(c) {
        c if c == th().fg => th().dim,
        c => c,
    };

    let mut groups: Vec<(f32, Vec<Piece>)> = Vec::new();
    if let Some(status) = waiting {
        groups.push((0.0, vec![Piece { text: "–".into(), kind: Kind::Text { big: true, tint: false }, color: th().comment, gap: 0.0 }, piece("fps", th().comment, 3.0)]));
        groups.push((0.0, vec![piece(status, th().comment, 0.0)]));
    } else {
        let fps_avg = rec.f("fps").unwrap_or(0.0);
        for group in cfg.bar_groups() {
            let pieces = match group {
                BarGroup::FrameGen => match frame_gen_label(&rec) {
                    Some(label) => vec![tinted(&label, frame_gen_color(&rec), 0.0, true)],
                    None => continue,
                },
                BarGroup::Fps => {
                    let fps = rec.s("shown").or(rec.s("fps")).unwrap_or("0");
                    vec![Piece { text: fps.into(), kind: Kind::Text { big: true, tint: false }, color: th().green, gap: 0.0 }, piece("fps", th().comment, 3.0)]
                }
                BarGroup::Frame => {
                    let mut v = match hist.fresh_hitch() {
                        Some(ms) => vec![tinted(&format!("{ms:.1}"), th().red, 0.0, true), piece("ms", th().red, 2.0)],
                        None => vec![piece(&num(rec.f("ms"), 1), th().fg, 0.0), piece("ms", th().comment, 2.0)],
                    };
                    if cfg.show_graph {
                        v.push(Piece { text: String::new(), kind: Kind::Trace, color: th().blue, gap: 8.0 });
                    }
                    v
                }
                BarGroup::Lows => vec![
                    piece("low", th().comment, 0.0),
                    piece(&num(rec.f("low1"), 0), rec.f("low1").map_or(th().fg, |l| lows_color(l, fps_avg, true)), 5.0),
                    piece("/", th().comment, 2.0),
                    piece(&num(rec.f("low01"), 0), rec.f("low01").map_or(th().fg, |l| lows_color(l, fps_avg, false)), 2.0),
                ],
                BarGroup::Gpu => {
                    let mut v = vec![tinted("GPU", th().teal, 0.0, verdict == Some("GPU bound"))];
                    let u = rec.f("gpu_util");
                    v.push(piece(&num(u, 0), u.map_or(th().comment, load), 6.0));
                    v.push(piece("%", th().comment, 1.0));
                    if let Some(t) = rec.f("gpu_temp") {
                        v.push(piece(&format!("{t:.0}"), temp(t), 6.0));
                        v.push(piece("°", th().comment, 1.0));
                    }
                    v
                }
                BarGroup::Cpu => {
                    let u = rec.f("cpu_pct");
                    vec![
                        tinted("CPU", th().orange, 0.0, verdict == Some("CPU bound")),
                        piece(&num(u, 0), u.map_or(th().comment, load), 6.0),
                        piece("%", th().comment, 1.0),
                    ]
                }
                BarGroup::Vram => vec![piece("VRAM", th().blue, 0.0), piece(&num(rec.f("vram_used"), 1), th().dim, 5.0), piece("G", th().comment, 1.0)],
                BarGroup::Ram => vec![piece("RAM", th().magenta, 0.0), piece(&num(rec.f("ram_used"), 1), th().dim, 5.0), piece("G", th().comment, 1.0)],
                BarGroup::Latency => {
                    let total = match (rec.f("lat"), rec.f("to_screen")) {
                        (Some(l), ts) => Some(l + ts.unwrap_or(0.0)),
                        (None, ts) => ts,
                    };
                    vec![piece("LAT", th().comment, 0.0), piece(&num(total, 0), th().dim, 5.0), piece("ms", th().comment, 2.0)]
                }
            };
            // Frame generation comes and goes, so it takes only the room it needs.
            let mut template = 0.0;
            if group != BarGroup::FrameGen {
                for (t, big, gap) in group.template(cfg) {
                    template += gap + if t.is_empty() { 0.0 } else { p.width(t, font(*big))? };
                }
            }
            groups.push((template, pieces));
        }
    }

    // Measure: each group is as wide as its text or its template, whichever is wider.
    let piece_w = |pc: &Piece| -> Result<f32> {
        Ok(match pc.kind {
            Kind::Text { big, .. } => p.width(&pc.text, font(big))?,
            Kind::Trace => BAR_TRACE_W,
        })
    };
    let mut widths = Vec::with_capacity(groups.len());
    for (template, pieces) in &groups {
        let mut w = 0.0;
        for pc in pieces {
            w += pc.gap + piece_w(pc)?;
        }
        widths.push(w.max(*template));
    }
    let w = widths.iter().sum::<f32>() + (groups.len() as f32 - 1.0) * BAR_SEP + 2.0 * BAR_PAD;

    gfx.dc.BeginDraw();
    gfx.dc.Clear(Some(&rgb(0, 0.0)));
    p.rounded(rect(0.0, 0.0, w, h), 8.0, th().panel, cfg.opacity)?;
    let mut x = BAR_PAD;
    for ((_, pieces), gw) in groups.iter().zip(&widths) {
        let mut px = x;
        for pc in pieces {
            px += pc.gap;
            match pc.kind {
                Kind::Text { big, tint } => {
                    if tint {
                        let lw = p.width(&pc.text, font(big))?;
                        p.rounded(rect(px - 4.0, cy - 9.0, px + lw + 4.0, cy + 9.0), 4.0, pc.color, 0.22)?;
                    }
                    // The big number sits a touch higher so its baseline lines up with the small text.
                    let y = if big { cy - 1.0 } else { cy };
                    px = p.text(&pc.text, font(big), px, y, pc.color)?;
                }
                Kind::Trace => {
                    bar_trace(&p, rect(px, cy - 7.0, px + BAR_TRACE_W, cy + 7.0), hist)?;
                    px += BAR_TRACE_W;
                }
            }
        }
        x += gw + BAR_SEP;
    }
    gfx.dc.EndDraw(None, None)?;
    gfx.swapchain.Present(1, DXGI_PRESENT(0)).ok()?;
    Ok(w)
}

/// The Bar's frame-time trace: the newest frames, one per pixel, scaled to twice the typical frame
/// time, with a red dot on each hitch.
unsafe fn bar_trace(p: &Painter, r: D2D_RECT_F, hist: &History) -> Result<()> {
    let n = (r.right - r.left) as usize;
    let recent: Vec<f32> = hist.frames.iter().rev().take(n).map(|f| f.1).collect::<Vec<_>>().into_iter().rev().collect();
    if recent.len() < 2 {
        return Ok(());
    }
    let mut sorted = recent.clone();
    sorted.sort_by(f32::total_cmp);
    let median = sorted[sorted.len() / 2].max(0.1);
    let top = median * 2.2;
    let y = |v: f32| r.bottom - (v / top).clamp(0.0, 1.0) * (r.bottom - r.top);
    let x0 = r.right - recent.len() as f32;
    let pts: Vec<Vector2> = recent.iter().enumerate().map(|(i, v)| pt(x0 + i as f32, y(*v))).collect();
    p.polyline(&pts, th().blue, 0.9, 1.2)?;
    for (pt, v) in pts.iter().zip(&recent) {
        if *v > median * 2.0 {
            p.rounded(rect(pt.X - 2.0, pt.Y - 2.0 + 1.0, pt.X + 2.0, pt.Y + 2.0 + 1.0), 2.0, th().red, 1.0)?;
        }
    }
    Ok(())
}

/// The last 2 s of displayed frames as a smooth area graph that scrolls with the clock.
///
/// Time is cut into fixed slices a few pixels wide, anchored to the clock rather than to the window, so a
/// frame stays in its slice from one redraw to the next and the line moves left at constant speed instead
/// of being re-cut each update. Each slice plots its longest frame, so slow frames stay visible and frame
/// generation's alternating short/long gaps read as one line. The view trails the clock by the data lag.
unsafe fn frame_graph(p: &Painter, r: D2D_RECT_F, hist: &mut History) -> Result<()> {
    let width = (r.right - r.left) as f64;
    let slices = (width / 4.0).max(8.0);
    let slice = GRAPH_SPAN / slices;
    // The view trails the clock by the data lag, and never moves backwards: if the lag estimate rises
    // (data arrived later than expected), the view pauses instead of jumping back, so it cannot rubber-band.
    let view_end = (now_ticks() as f64 - hist.lag).max(hist.view_end);
    hist.view_end = view_end;
    let view_start = view_end - GRAPH_SPAN;
    let mut slice_max: BTreeMap<i64, f32> = BTreeMap::new();
    for &(t, ms) in hist.frames.iter().filter(|f| (f.0 as f64) > view_start - 2.0 * slice) {
        let m = slice_max.entry((t as f64 / slice).floor() as i64).or_insert(0.0);
        *m = m.max(ms);
    }
    if slice_max.len() < 2 {
        return Ok(());
    }
    let visible: Vec<f32> = slice_max
        .iter()
        .filter(|(i, _)| (**i as f64 + 0.5) * slice >= view_start && (**i as f64 + 0.5) * slice <= view_end)
        .map(|(_, v)| *v)
        .collect();
    let avg = if visible.is_empty() { 0.0 } else { visible.iter().sum::<f32>() / visible.len() as f32 };
    // Scale from the typical (median) frame time only, so a spike does not squash the rest of the graph;
    // spikes taller than the scale run into the top edge, as in RTSS. The lows show how bad they were.
    let mut sorted = visible.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let median = sorted.get(sorted.len() / 2).copied().unwrap_or(avg);
    let top = hist.ease_top((median * 2.2).max(4.0));
    let y = |v: f32| r.bottom - (v / top).clamp(0.0, 1.0) * (r.bottom - r.top);
    let pts: Vec<Vector2> = slice_max
        .iter()
        .map(|(i, v)| pt(r.left + (((*i as f64 + 0.5) * slice - view_start) / GRAPH_SPAN * width) as f32, y(*v)))
        .collect();
    // Points just outside the view keep the curve continuous at the edges; the clip hides them.
    p.gfx.dc.PushAxisAlignedClip(&r, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
    let mut result = p.curve(r, &pts, th().blue);
    // Hitches: a frame over twice the typical time gets a red mark where it peaks (at the top edge
    // when it runs past the scale).
    if result.is_ok() {
        for (pt, (_, v)) in pts.iter().zip(&slice_max) {
            if *v > median * 2.0 {
                let cy = pt.Y.max(r.top + 3.0);
                result = p.rounded(rect(pt.X - 2.5, cy - 2.5, pt.X + 2.5, cy + 2.5), 2.5, th().red, 1.0);
                if result.is_err() {
                    break;
                }
            }
        }
    }
    p.gfx.dc.PopAxisAlignedClip();
    result
}

/// The GPU's and CPU's names for the latency widget's header, shortened ("RTX 4070 SUPER",
/// "AMD Ryzen 7 3700X"). The GPU is the adapter the overlay draws with.
static GPU_NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
static CPU_NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();

fn short_gpu_name(full: &str) -> String {
    let s = full.replace("(R)", "").replace("(TM)", "").replace("NVIDIA ", "").replace("GeForce ", "");
    clip_name(s.split_whitespace().collect::<Vec<_>>().join(" "))
}

fn short_cpu_name(full: &str) -> String {
    let s = full.replace("(R)", "").replace("(TM)", "");
    let s = s.split(" CPU @").next().unwrap_or(&s).split(" @ ").next().unwrap_or(&s).to_string();
    let words: Vec<&str> = s
        .split_whitespace()
        .filter(|w| *w != "Processor" && *w != "CPU" && !(w.ends_with("-Core") || w.ends_with("-core")))
        .collect();
    clip_name(words.join(" "))
}

fn clip_name(s: String) -> String {
    const MAX: usize = 22;
    if s.chars().count() <= MAX { s } else { s.chars().take(MAX - 1).collect::<String>() + "…" }
}

fn cpu_name() -> &'static str {
    CPU_NAME.get_or_init(|| {
        use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
        let mut buf = [0u16; 128];
        let mut len = (buf.len() * 2) as u32;
        let ok = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                w!("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0"),
                w!("ProcessorNameString"),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut len),
            )
        }
        .is_ok();
        if !ok {
            return "CPU".into();
        }
        let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        short_cpu_name(&String::from_utf16_lossy(&buf[..n]))
    })
}

fn gpu_name() -> &'static str {
    GPU_NAME.get().map_or("GPU", String::as_str)
}

/// The background and title row shared by the widgets. Returns false when there is no game data to
/// draw (the waiting text is drawn instead).
unsafe fn widget_frame(p: &Painter, rec: &Record, title: &str, right: Option<(&str, u32)>, w: f32, h: f32, cfg: &Config) -> Result<bool> {
    let g = p.gfx;
    p.rounded(rect(0.0, 0.0, w, h), PANEL_RADIUS, th().panel, cfg.opacity)?;
    if !title.is_empty() {
        p.text(title, &g.f_head, PAD, 22.0, th().blue)?;
    }
    if let Some((s, color)) = right {
        p.text_right(s, &g.f_unit, w - PAD, 22.0, color)?;
    }
    p.divider(PAD, w - PAD, 40.0)?;
    if let Some(status) = rec.s("status") {
        p.text(status, &g.f_small, PAD, 40.0 + (h - 40.0) / 2.0, th().dim)?;
        return Ok(false);
    }
    Ok(true)
}

/// Green when the slow frames are close to the average, yellow for some dips, red for big ones.
fn low_color(frac: f32) -> u32 {
    if frac >= 0.9 {
        th().green
    } else if frac >= 0.75 {
        th().yellow
    } else {
        th().red
    }
}

/// The time of one real (rendered) frame, ms: with frame generation the GPU and CPU work once per
/// real frame, so their busy times are measured against this, not the displayed frame time.
fn real_frame_ms(rec: &Record) -> Option<f32> {
    rec.f("real").filter(|r| *r > 0.0).map(|r| 1000.0 / r).or(rec.f("ms")).filter(|m| *m > 0.0)
}

/// Frame pacing, laid out like Special K's: how long the session has run and its average fps; the 1%
/// and 0.1% lows as bars against that average; the average frame time (and the cap's, when a limiter
/// holds the game); render latency; the last 2 s of frame times and their variation; and how much of
/// each real frame the GPU and CPU are busy.
unsafe fn draw_pacing(gfx: &Gfx, line: &str, hist: &mut History, w: f32, h: f32, cfg: &Config) -> Result<()> {
    let rec = Record::parse(line);
    let p = Painter { gfx, shadow: gfx.dc.CreateSolidColorBrush(&rgb(0x000000, 0.55), None)? };
    let g = gfx;
    gfx.dc.BeginDraw();
    gfx.dc.Clear(Some(&rgb(0, 0.0)));
    // Title row: the API and how frames reach the screen (orange when DWM composes them).
    let mode = rec.s("mode").map(|m| {
        let color = if rec.s("mode_ok") == Some("1") { th().dim } else { th().orange };
        (rec.s("api").map_or(m.to_string(), |api| format!("{api} · {m}")), color)
    });
    if widget_frame(&p, &rec, "Frame pacing", mode.as_ref().map(|(s, c)| (s.as_str(), *c)), w, h, cfg)? {
        let avg = hist.session.avg_fps().or(rec.f("shown")).or(rec.f("fps")).unwrap_or(0.0);
        let bar_l = PAD + 112.0;

        // Session time and average fps on the left, the lows as bars against the average on the right.
        let secs = hist.session.seconds();
        if secs < 60.0 {
            let x = p.text(&format!("{secs:.1}"), &g.f_val, PAD, 62.0, th().fg)?;
            p.text("seconds", &g.f_unit, x + 6.0, 63.0, th().dim)?;
        } else {
            let x = p.text(&hist.session.elapsed(), &g.f_val, PAD, 62.0, th().fg)?;
            p.text("session", &g.f_unit, x + 6.0, 63.0, th().dim)?;
        }
        let x = p.text(&format!("{avg:.1}"), &g.f_val, PAD, 90.0, th().green)?;
        p.text("avg fps", &g.f_unit, x + 6.0, 91.0, th().dim)?;
        for (label, q, key, cy) in [("1% low", 0.99, "low1", 62.0), ("0.1% low", 0.999, "low01", 90.0)] {
            let r = rect(bar_l, cy - 11.0, w - PAD, cy + 11.0);
            p.rounded(r, 5.0, th().divider, 0.8)?;
            if let Some(low) = hist.session.low_fps(q).or(rec.f(key)) {
                let frac = if avg > 0.0 { (low / avg).clamp(0.0, 1.0) } else { 0.0 };
                p.rounded(rect(r.left, r.top, r.left + frac * (r.right - r.left), r.bottom), 5.0, low_color(frac), 0.55)?;
                let x = p.text_right("fps", &g.f_unit, r.right - 8.0, cy + 0.5, th().dim)?;
                p.text_right(&format!("{low:.2}"), &g.f_small, x - 5.0, cy, th().fg)?;
            }
            p.text(label, &g.f_unit, r.left + 8.0, cy + 0.5, th().fg)?;
        }

        // The GPU and CPU bars take the bottom right; the text and the graph the rest.
        let col_l = w - PAD - 84.0;
        let ms_avg = if avg > 0.0 { 1000.0 / avg } else { 0.0 };
        let x = p.text("avg frame", &g.f_unit, PAD, 120.0, th().dim)?;
        let x = p.text(&format!("{ms_avg:.3}"), &g.f_small, x + 8.0, 120.0, th().fg)?;
        let x = p.text("ms", &g.f_unit, x + 3.0, 120.5, th().dim)?;
        if let Some(cap) = rec.f("cap").filter(|c| *c > 0.0) {
            p.text(&format!("target {:.3} · cap {cap:.0}", 1000.0 / cap), &g.f_unit, x + 10.0, 120.5, th().comment)?;
        }
        // Render latency: simulation start to on screen with Reflex, else present to on screen.
        let to_screen = rec.f("to_screen");
        let x = p.text("render latency", &g.f_unit, PAD, 140.0, th().dim)?;
        match (rec.f("lat"), to_screen) {
            (Some(lat), ts) => {
                let x = p.text(&format!("{:.1}", lat + ts.unwrap_or(0.0)), &g.f_small, x + 8.0, 140.0, th().fg)?;
                let x = p.text("ms", &g.f_unit, x + 3.0, 140.5, th().dim)?;
                if let Some(ts) = ts {
                    p.text(&format!("{lat:.1} CPU + {ts:.1} to screen"), &g.f_unit, x + 10.0, 140.5, th().comment)?;
                }
            }
            (None, Some(ts)) => {
                let x = p.text(&format!("{ts:.1}"), &g.f_small, x + 8.0, 140.0, th().fg)?;
                let x = p.text("ms", &g.f_unit, x + 3.0, 140.5, th().dim)?;
                p.text("present to screen", &g.f_unit, x + 10.0, 140.5, th().comment)?;
            }
            (None, None) => {
                p.text("–", &g.f_small, x + 8.0, 140.0, th().comment)?;
            }
        }

        // The last frames, one point each, against twice the typical frame time.
        let graph = rect(PAD, 154.0, col_l - 14.0, 182.0);
        p.rounded(rect(graph.left - 4.0, graph.top - 3.0, graph.right + 4.0, graph.bottom + 3.0), 5.0, th().section, 0.7)?;
        let fit = ((graph.right - graph.left) / 1.5) as usize;
        let recent: Vec<f32> = hist.frames.iter().rev().take(fit).map(|f| f.1).collect::<Vec<_>>().into_iter().rev().collect();
        if recent.len() >= 2 {
            let mut sorted = recent.clone();
            sorted.sort_by(|a, b| a.total_cmp(b));
            let median = sorted[sorted.len() / 2];
            let top = (median * 2.0).max(1.0);
            let y = |v: f32| graph.bottom - (v / top).clamp(0.0, 1.0) * (graph.bottom - graph.top);
            let step = (graph.right - graph.left) / (fit.max(2) - 1) as f32;
            let start = graph.right - (recent.len() - 1) as f32 * step;
            p.gfx.dc.DrawLine(pt(graph.left, y(median)), pt(graph.right, y(median)), &p.brush(th().divider, 0.9)?, 1.0, None);
            let pts: Vec<Vector2> = recent.iter().enumerate().map(|(i, v)| pt(start + i as f32 * step, y(*v))).collect();
            p.polyline(&pts, th().green, 1.0, 1.5)?;
        }
        // Variation: the spread of frame times over the last second.
        if let Some(sd) = rec.f("ft_sd") {
            let rel = if ms_avg > 0.0 { sd / ms_avg } else { 0.0 };
            let color = if rel < 0.05 { th().green } else if rel < 0.15 { th().yellow } else { th().red };
            let x = p.text("variation", &g.f_unit, PAD, 198.0, th().dim)?;
            let x = p.text(&format!("±{sd:.3}"), &g.f_small, x + 8.0, 198.0, color)?;
            let x = p.text("ms", &g.f_unit, x + 3.0, 198.5, th().dim)?;
            p.text(&format!("{:.1}% of a frame", rel * 100.0), &g.f_unit, x + 10.0, 198.5, th().comment)?;
        }

        // GPU and CPU: the share of each real frame they are busy. The one near 100% sets the pace.
        let frame = real_frame_ms(&rec);
        let verdict = rec.s("verdict");
        for (i, (label, key, bound, color)) in [("GPU", "gpu_ms", "GPU bound", th().teal), ("CPU", "cpu_ms", "CPU bound", th().orange)].into_iter().enumerate() {
            let cx = col_l + 22.0 + i as f32 * 42.0;
            let col = rect(cx - 10.0, 128.0, cx + 10.0, 184.0);
            p.rounded(col, 4.0, th().divider, 0.8)?;
            if let (Some(busy), Some(frame)) = (rec.f(key).filter(|v| *v > 0.0), frame) {
                let frac = (busy / frame).clamp(0.0, 1.0);
                let fill = rect(col.left, col.bottom - frac * (col.bottom - col.top), col.right, col.bottom);
                p.rounded(fill, 4.0, color, if verdict == Some(bound) { 1.0 } else { 0.6 })?;
                let s = format!("{:.1}", frac * 100.0);
                let sw = p.width(&s, &g.f_unit)?;
                p.text(&s, &g.f_unit, cx - sw / 2.0, 116.0, th().fg)?;
            }
            let lw = p.width(label, &g.f_unit)?;
            p.text(label, &g.f_unit, cx - lw / 2.0, 198.0, if verdict == Some(bound) { color } else { th().dim })?;
        }
    }
    gfx.dc.EndDraw(None, None)?;
    gfx.swapchain.Present(1, DXGI_PRESENT(0)).ok()
}

/// The parts of a frame in the latency graph: label, colour, value.
fn span_series() -> [(&'static str, u32, fn(&Spans) -> Option<f32>); 5] {
    [
        ("Simulation", th().blue, |s| s.sim),
        ("Render submit", th().yellow, |s| s.submit),
        ("To screen", th().green, |s| s.screen),
        ("GPU busy", th().teal, |s| s.gpu),
        ("CPU busy", th().orange, |s| s.cpu),
    ]
}

/// A name and a value in a coloured chip, for the latency widget's header. Returns its right edge.
unsafe fn chip(p: &Painter, x: f32, cy: f32, name: &str, value: Option<String>, color: u32) -> Result<f32> {
    let g = p.gfx;
    let nw = p.width(name, &g.f_unit)?;
    let vw = match &value {
        Some(v) => p.width(v, &g.f_unit)? + 14.0,
        None => 0.0,
    };
    let right = x + nw + 14.0 + vw;
    p.rounded(rect(x, cy - 10.0, right, cy + 10.0), 5.0, color, 0.22)?;
    p.text(name, &g.f_unit, x + 7.0, cy, color)?;
    if let Some(v) = value {
        p.rounded(rect(x + nw + 14.0, cy - 10.0, right, cy + 10.0), 5.0, color, 0.55)?;
        p.text(&v, &g.f_unit, x + nw + 21.0, cy, th().fg)?;
    }
    Ok(right)
}

/// Latency, laid out like Special K's: the GPU and CPU with the frame rate each could reach on its
/// own; 10 s of where a frame's time goes (simulation and render submit with Reflex, present to
/// screen, GPU and CPU busy) on a scale in ms and fps, with the GPU and CPU busy levels as bold lines
/// and the verdict on the limiting one; then simulation-to-screen latency, the frame interval, and a
/// bar of the latency's parts.
unsafe fn draw_latency(gfx: &Gfx, line: &str, hist: &mut History, w: f32, h: f32, cfg: &Config) -> Result<()> {
    let rec = Record::parse(line);
    let p = Painter { gfx, shadow: gfx.dc.CreateSolidColorBrush(&rgb(0x000000, 0.55), None)? };
    let g = gfx;
    gfx.dc.BeginDraw();
    gfx.dc.Clear(Some(&rgb(0, 0.0)));
    let gpu_ms = rec.f("gpu_ms").filter(|v| *v > 0.0);
    let cpu_ms = rec.f("cpu_ms").filter(|v| *v > 0.0);
    if widget_frame(&p, &rec, "", None, w, h, cfg)? {
        // Header: the GPU and CPU, each with the fps it could reach on its own (1000 / busy ms).
        let x = chip(&p, PAD, 22.0, gpu_name(), gpu_ms.map(|ms| format!("{:.1}", 1000.0 / ms)), th().teal)?;
        chip(&p, x + 10.0, 22.0, cpu_name(), cpu_ms.map(|ms| format!("{:.1}", 1000.0 / ms)), th().orange)?;

        let verdict = rec.s("verdict");
        let plot = rect(PAD + 58.0, 56.0, w - PAD - 58.0, 204.0);
        let tint = match verdict {
            Some("GPU bound") => Some(th().teal),
            Some("CPU bound") => Some(th().orange),
            _ => None,
        };
        p.rounded(rect(plot.left, plot.top, plot.right, plot.bottom), 4.0, tint.unwrap_or(th().section), if tint.is_some() { 0.12 } else { 0.5 })?;

        // Scale to the 95th percentile of the parts in view, eased so the graph does not jump: a
        // single hitch would otherwise flatten everything for the 10 s it stays in view. Spikes above
        // the top are cut off at it.
        let mut values: Vec<f32> = hist.spans.iter().flat_map(|s| [s.sim, s.submit, s.cpu, s.gpu, s.screen]).flatten().collect();
        values.sort_by(f32::total_cmp);
        let p95 = values.get(values.len().saturating_sub(1) * 95 / 100).copied().unwrap_or(0.0);
        let target = (p95 * 1.3).max(1.0);
        hist.spans_top = if hist.spans_top <= 0.0 { target } else { hist.spans_top + (target - hist.spans_top) * 0.15 };
        let top = hist.spans_top;
        let y = |v: f32| plot.bottom - (v / top).clamp(0.0, 1.0) * (plot.bottom - plot.top);
        // GPU and CPU busy over the last second, where the verdict tag sits.
        let recent = |get: fn(&Spans) -> Option<f32>| -> Option<f32> {
            let v: Vec<f32> = hist.spans.iter().rev().take(10).filter_map(get).collect();
            (!v.is_empty()).then(|| v.iter().sum::<f32>() / v.len() as f32)
        };
        let levels = [(recent(|s| s.gpu), th().teal, "GPU bound"), (recent(|s| s.cpu), th().orange, "CPU bound")];
        // The verdict sits on the left axis at the level of the part that sets the pace.
        let tag = verdict.map(|v| {
            let at = levels.iter().find(|l| l.2 == v).and_then(|l| l.0.map(|lv| (y(lv), l.1)));
            let (cy, color) = at.unwrap_or((plot.top, if matches!(v, "balanced" | "frame cap") { th().green } else { th().orange }));
            let label = match v {
                "GPU bound" => "GPU bound",
                "CPU bound" => "CPU bound",
                "frame cap" => "Frame cap",
                _ => "Balanced",
            };
            (label, cy.clamp(plot.top + 9.0, plot.bottom - 9.0), color)
        });
        // Gridlines with ms on the left and the matching fps on the right; a left label under the
        // verdict tag is left out.
        for frac in [0.25f32, 0.5, 0.75, 1.0] {
            let v = top * frac;
            let gy = y(v);
            p.gfx.dc.DrawLine(pt(plot.left, gy), pt(plot.right, gy), &p.brush(th().divider, 0.6)?, 1.0, None);
            if !tag.is_some_and(|t| (t.1 - gy).abs() < 16.0) {
                p.text_right(&format!("{v:.1} ms"), &g.f_unit, plot.left - 8.0, gy, th().comment)?;
            }
            p.text(&format!("{:.0} fps", 1000.0 / v), &g.f_unit, plot.right + 8.0, gy, th().comment)?;
        }

        // Newest sample at the right edge, 10 s across.
        let step = (plot.right - plot.left) / (SPANS_LEN - 1) as f32;
        let n = hist.spans.len();
        let x = |i: usize| plot.right - (n - 1 - i) as f32 * step;
        let series = |get: fn(&Spans) -> Option<f32>| -> Vec<Vector2> {
            hist.spans.iter().enumerate().filter_map(|(i, s)| get(s).map(|v| pt(x(i), y(v)))).collect()
        };
        let mut legend: Vec<(&str, u32)> = Vec::new();
        for (name, color, get) in span_series() {
            let pts = series(get);
            if pts.len() >= 2 {
                p.polyline(&pts, color, 0.9, 1.5)?;
                legend.push((name, color));
            }
        }
        if let Some((label, cy, color)) = tag {
            let lw = p.width(label, &g.f_unit)?;
            // An opaque chip tinted with the colour, the text in the colour (as in the header chips).
            let chip = rect(PAD - 4.0, cy - 9.0, PAD + lw + 4.0, cy + 9.0);
            p.rounded(chip, 4.0, th().panel, 1.0)?;
            p.rounded(chip, 4.0, color, 0.3)?;
            p.text(label, &g.f_unit, PAD, cy, color)?;
        }

        // Legend: only the parts this game reports (simulation and render submit need Reflex).
        let mut lx = PAD;
        for (name, color) in legend {
            p.rounded(rect(lx, 214.0, lx + 8.0, 222.0), 2.0, color, 1.0)?;
            lx = p.text(name, &g.f_unit, lx + 12.0, 218.0, th().dim)? + 10.0;
        }

        // Footer: simulation to screen, the frame interval, and the parts of that latency.
        p.divider(PAD, w - PAD, 230.0)?;
        let to_screen = rec.f("to_screen");
        let lat = rec.f("lat");
        let total = match (lat, to_screen) {
            (Some(l), ts) => Some((l + ts.unwrap_or(0.0), "sim to screen")),
            (None, Some(ts)) => Some((ts, "present to screen")),
            _ => None,
        };
        if let Some((total, label)) = total {
            let x = p.text(label, &g.f_unit, PAD, 246.0, th().dim)?;
            let x = p.text(&format!("{total:.2}"), &g.f_small, x + 8.0, 246.0, th().fg)?;
            p.text("ms", &g.f_unit, x + 3.0, 246.5, th().dim)?;
        }
        if let Some(ms) = rec.f("ms") {
            let x = p.text_right("ms", &g.f_unit, w - PAD, 246.5, th().dim)?;
            let x = p.text_right(&format!("{ms:.3}"), &g.f_small, x - 3.0, 246.0, th().fg)?;
            p.text_right("frame interval", &g.f_unit, x - 8.0, 246.5, th().dim)?;
        }
        // Simulation, render submit, the rest of the CPU part, then present to screen.
        let mut parts: Vec<(&str, u32, f32)> = Vec::new();
        if let Some(l) = lat {
            let sim = rec.f("t_sim").unwrap_or(0.0);
            let submit = rec.f("t_submit").unwrap_or(0.0);
            if sim > 0.0 {
                parts.push(("Sim", th().blue, sim));
            }
            if submit > 0.0 {
                parts.push(("Submit", th().yellow, submit));
            }
            parts.push(("Other CPU", th().magenta, (l - sim - submit).max(0.0)));
        }
        if let Some(ts) = to_screen {
            parts.push(("To screen", th().green, ts));
        }
        let sum: f32 = parts.iter().map(|q| q.2).sum();
        if sum > 0.0 {
            let bar = rect(PAD, 258.0, w - PAD, 264.0);
            p.rounded(bar, 3.0, th().divider, 0.8)?;
            let mut bx = bar.left;
            for (_, color, v) in &parts {
                let bw = v / sum * (bar.right - bar.left);
                if bw > 0.5 {
                    p.gfx.dc.FillRectangle(&rect(bx, bar.top, bx + bw, bar.bottom), &p.brush(*color, 0.9)?);
                }
                bx += bw;
            }
            let mut lx = PAD;
            for (name, color, v) in parts {
                let x = p.text(name, &g.f_unit, lx, 276.0, color)?;
                lx = p.text(&format!("{v:.2}"), &g.f_unit, x + 5.0, 276.0, th().fg)? + 14.0;
            }
        }
    }
    gfx.dc.EndDraw(None, None)?;
    gfx.swapchain.Present(1, DXGI_PRESENT(0)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_average_and_lows_cover_every_frame() {
        let mut s = Session::default();
        assert_eq!(s.avg_fps(), None);
        // 990 frames at 10 ms, 9 at 20 ms and one at 40 ms.
        for _ in 0..990 {
            s.add(10.0);
        }
        for _ in 0..9 {
            s.add(20.0);
        }
        s.add(40.0);
        let avg = s.avg_fps().unwrap();
        assert!((avg - 1000.0 / 10.12).abs() < 0.01, "avg {avg}");
        // The slowest 1% (10 frames) start at 20 ms; the slowest 0.1% is the 40 ms frame.
        assert!((s.low_fps(0.99).unwrap() - 1000.0 / 20.025).abs() < 0.5);
        assert!((s.low_fps(0.999).unwrap() - 1000.0 / 40.025).abs() < 0.5);
        assert_eq!(s.elapsed(), "0:00");
    }

    #[test]
    fn closing_the_job_handle_kills_the_child() {
        let mut cmd = Command::new("cmd");
        cmd.args(["/C", "ping -n 30 127.0.0.1 > nul"]);
        let mut p = spawn_tied(&mut cmd).expect("spawn child in job");
        let job = p.job.take().unwrap();
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(job);
        }
        let mut exited = false;
        for _ in 0..50 {
            if p.child.try_wait().unwrap().is_some() {
                exited = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(exited, "child must be killed when the job handle closes");
    }
}

struct TrayIcon {
    hwnd: HWND,
}

impl TrayIcon {
    unsafe fn add(hwnd: HWND) -> Option<Self> {
        add_tray_icon(hwnd).then_some(TrayIcon { hwnd })
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        unsafe {
            remove_tray_icon(self.hwnd);
        }
    }
}

fn tray_data(hwnd: HWND) -> windows::Win32::UI::Shell::NOTIFYICONDATAW {
    use windows::Win32::UI::Shell::{NOTIFYICONDATAW, NIF_ICON, NIF_MESSAGE, NIF_TIP};
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_UID,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        ..Default::default()
    };
    if let Some(icon) = app_icon() {
        nid.hIcon = icon;
    }
    for (dst, ch) in nid
        .szTip
        .iter_mut()
        .zip("Kasumi".encode_utf16().chain(std::iter::once(0)))
    {
        *dst = ch;
    }
    nid
}

/// The Kasumi icon (resource 1, embedded by build.rs) at the tray's size, or the
/// stock application icon when the exe was built without it.
fn app_icon() -> Option<windows::Win32::UI::WindowsAndMessaging::HICON> {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, HICON, IDI_APPLICATION, IMAGE_ICON, LR_SHARED, LoadIconW, LoadImageW, SM_CXSMICON,
        SM_CYSMICON,
    };
    unsafe {
        let module = GetModuleHandleW(None).ok()?;
        let (w, h) = (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON));
        match LoadImageW(Some(module.into()), windows::core::PCWSTR(1 as _), IMAGE_ICON, w, h, LR_SHARED) {
            Ok(handle) => Some(HICON(handle.0)),
            Err(_) => LoadIconW(None, IDI_APPLICATION).ok(),
        }
    }
}

unsafe fn add_tray_icon(hwnd: HWND) -> bool {
    use windows::Win32::UI::Shell::{Shell_NotifyIconW, NIM_ADD};
    Shell_NotifyIconW(NIM_ADD, &tray_data(hwnd)).as_bool()
}

unsafe fn remove_tray_icon(hwnd: HWND) {
    use windows::Win32::UI::Shell::{Shell_NotifyIconW, NIM_DELETE, NOTIFYICONDATAW};
    let nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_UID,
        ..Default::default()
    };
    let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
}

unsafe fn show_tray_menu(hwnd: HWND) {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, MF_SEPARATOR, MF_STRING, PostMessageW,
        SetForegroundWindow, TrackPopupMenu, TPM_BOTTOMALIGN, TPM_RIGHTBUTTON, WM_NULL,
    };
    let Ok(menu) = CreatePopupMenu() else { return };
    let _ = AppendMenuW(menu, MF_STRING, CMD_SETTINGS, w!("Settings"));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    // Each item names its hotkey, as set in the settings window.
    let keys = Config::load().hotkeys;
    let label = |name: &str, key: &str| -> Vec<u16> {
        let text = if key.is_empty() { name.to_string() } else { format!("{name} ({key})") };
        text.encode_utf16().chain([0]).collect()
    };
    let toggle = label("Show / hide overlay", &keys.toggle);
    let quit = label("Quit", &keys.quit);
    let _ = AppendMenuW(menu, MF_STRING, CMD_TOGGLE, PCWSTR(toggle.as_ptr()));
    let _ = AppendMenuW(menu, MF_STRING, CMD_QUIT, PCWSTR(quit.as_ptr()));
    let mut pt = POINT::default();
    if GetCursorPos(&mut pt).is_ok() {
        let _ = SetForegroundWindow(hwnd);
        let _ = TrackPopupMenu(
            menu,
            TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
            pt.x,
            pt.y,
            None,
            hwnd,
            None,
        );
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
    }
    let _ = DestroyMenu(menu);
}

fn focus_settings_window(pid: u32) {
    use windows::core::BOOL;
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, IsWindowVisible, SetForegroundWindow, ShowWindow, SW_RESTORE,
    };
    struct Ctx {
        pid: u32,
        found: Option<HWND>,
    }
    unsafe extern "system" fn find(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut Ctx);
        let mut wpid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut wpid));
        if wpid == ctx.pid && IsWindowVisible(hwnd).as_bool() {
            ctx.found = Some(hwnd);
            return BOOL(0);
        }
        BOOL(1)
    }
    let mut ctx = Ctx { pid, found: None };
    unsafe {
        let _ = EnumWindows(Some(find), LPARAM(&mut ctx as *mut Ctx as isize));
        if let Some(hwnd) = ctx.found {
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

/// Shows the settings window, or brings it back to the front when it is already open.
fn open_or_focus_settings(settings: &mut Option<SettingsProcess>) {
    if let Some(s) = settings.as_mut() {
        if s.child.try_wait().ok().flatten().is_none() {
            focus_settings_window(s.child.id());
            return;
        }
    }
    *settings = None;
    *settings = start_settings();
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    use windows::Win32::UI::WindowsAndMessaging::{
        WM_COMMAND, WM_CONTEXTMENU, WM_LBUTTONDBLCLK, WM_RBUTTONUP,
    };
    match msg {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_TRAY => {
            match (lparam.0 & 0xFFFF) as u32 {
                WM_LBUTTONDBLCLK => TRAY_SETTINGS.store(true, Ordering::Relaxed),
                WM_RBUTTONUP | WM_CONTEXTMENU => show_tray_menu(hwnd),
                _ => {}
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            match (wparam.0 & 0xFFFF) as usize {
                CMD_SETTINGS => TRAY_SETTINGS.store(true, Ordering::Relaxed),
                CMD_TOGGLE => TRAY_TOGGLE.store(true, Ordering::Relaxed),
                CMD_QUIT => PostQuitMessage(0),
                _ => {}
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => {
            let created = TASKBAR_CREATED.load(Ordering::Relaxed);
            if created != 0 && msg == created {
                add_tray_icon(hwnd);
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
    }
}

fn is_elevated() -> bool {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut _ as *mut core::ffi::c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elevation.TokenIsElevated != 0
    }
}

/// Gives `--frametest` somewhere to print: the terminal it was started from, or its own console
/// when there is none (for example after the UAC relaunch, which has no parent terminal).
fn attach_parent_console() {
    use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AllocConsole, AttachConsole};
    unsafe {
        if AttachConsole(ATTACH_PARENT_PROCESS).is_err() {
            let _ = AllocConsole();
        }
    }
}

/// Shows an error in a message box: a windowed program has no console to print it to.
fn error_box(text: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    let text: Vec<u16> = text.encode_utf16().chain([0]).collect();
    unsafe {
        MessageBoxW(None, PCWSTR(text.as_ptr()), w!("Kasumi"), MB_OK | MB_ICONERROR);
    }
}

/// Starts this program again with administrator rights (shows the UAC prompt).
fn relaunch_elevated(params: &str) -> Result<()> {
    use windows::Win32::UI::Shell::{ShellExecuteExW, SHELLEXECUTEINFOW};
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let exe = std::env::current_exe().map_err(|e| windows::core::Error::new(windows::core::HRESULT(-1), e.to_string()))?;
    let exe: Vec<u16> = exe.as_os_str().to_string_lossy().encode_utf16().chain([0]).collect();
    let params: Vec<u16> = params.encode_utf16().chain([0]).collect();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe.as_ptr()),
        lpParameters: if params.len() > 1 { PCWSTR(params.as_ptr()) } else { PCWSTR::null() },
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info) }
}
