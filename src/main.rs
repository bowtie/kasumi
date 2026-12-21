//! Overlay prototype: a transparent, click-through, always-on-top window that shows the frame
//! statistics of the window in front. Nothing is injected into games: the data comes from Windows
//! event tracing (see `kasumi::collector`) and the window is an ordinary desktop window drawn with
//! Direct3D 11 + DirectComposition + Direct2D/DirectWrite.
//!
//! Hotkeys (set in the settings window; see `kasumi::config::Hotkeys`): by default Alt+K
//! shows/hides the overlay and Alt+1 / 2 / 3 show/hide the stats panel, frame pacing and
//! latency. Quit is in the tray menu. They are let go while the settings window is in front, so it
//! can record new ones. The overlay is only shown while the game
//! is the window in front; alt-tabbing away hides it and returning brings it back.
//! Event tracing runs in a background thread of this process (see src/collector_loop.rs). The settings
//! window runs as a child process of this same exe (`Kasumi.exe --settings`), tied to this process's
//! lifetime by a job object. A tray icon offers Settings, Show/hide and Quit.
//! Needs administrator rights for event tracing; it asks for them (UAC) when started without.
//! `Kasumi.exe --settings` opens only the settings window; `Kasumi.exe --frametest` runs the frame
//! statistics diagnostic (add `--load-gfx` to test with the graphics stack loaded).

#![allow(unsafe_op_in_unsafe_fn)]
// A windowed program, so starting it never opens a console window. `--frametest` attaches to the
// terminal it was started from instead (see `attach_parent_console`).
#![windows_subsystem = "windows"]

use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use kasumi::config::{Config, LATENCY_SIZE, PACING_SIZE, PANEL_RADIUS};
use kasumi::collector_loop::Frames;
use windows::core::{w, Interface, Result, PCWSTR};
use windows_numerics::Vector2;
use windows::Win32::Foundation::{COLORREF, HMODULE, HWND, LPARAM, LRESULT, WPARAM};
use std::collections::{HashMap, VecDeque};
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
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_UNKNOWN, 
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, IDXGIDevice, IDXGIFactory2, IDXGISurface, IDXGISwapChain1,
    DXGI_CREATE_FACTORY_FLAGS, DXGI_PRESENT, DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForSystem, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};

use kasumi::config::{BarGroup, HotkeyAction, Hotkeys, PanelStyle, BAR_HEIGHT, BAR_PAD, BAR_RADIUS, BAR_SEP};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, PeekMessageW, PostQuitMessage, RegisterClassW,
    RegisterWindowMessageW, SetLayeredWindowAttributes, SetWindowPos, ShowWindow, TranslateMessage,
    HTTRANSPARENT, HWND_TOPMOST, LWA_ALPHA, MSG, PM_REMOVE, SWP_NOACTIVATE,
    SWP_NOZORDER, SW_HIDE, SW_SHOWNOACTIVATE, WM_DESTROY,
    WM_NCHITTEST, WM_QUIT, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

// The panel window fits the widest style (a bar with every section); a smaller panel is drawn at its
// top left and the rest of the window stays transparent and click-through.
const WIDTH: f32 = kasumi::config::PANEL_WINDOW_WIDTH; // in 96-dpi units
/// The full panel height with every section enabled. Shorter panels leave transparent, click-through space.
const HEIGHT: f32 = 356.0;
const MARGIN: f32 = 20.0;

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
    if args.iter().any(|a| a == "--version") {
        // Does nothing else: an update runs the downloaded program once this way, so the first-run
        // virus scan happens while it downloads instead of when it restarts.
        println!("Kasumi {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if args.iter().any(|a| a == "--quit") {
        // Closes running copies, admin ones too (see src/quit.rs).
        std::process::exit(if kasumi::quit::ask_all() { 0 } else { 1 });
    }
    if cfg!(debug_assertions) && args.iter().any(|a| a == "--update-test") {
        // Development builds: the update check, download, checksum and swap against the real latest release,
        // from a copy of the program (see `update::selftest`). The report goes next to it in update-test.log.
        attach_parent_console();
        let log_path = std::env::current_exe().ok().map(|p| p.with_file_name("update-test.log"));
        let mut report = String::new();
        kasumi::update::selftest(&mut |line| {
            println!("{line}");
            report.push_str(line);
            report.push('\n');
        });
        if let Some(p) = log_path {
            let _ = std::fs::write(p, report);
        }
        return;
    }
    if args.iter().any(|a| a == "--settings") {
        kasumi::settings_ui::run();
        return;
    }
    if args.iter().any(|a| a == "--demo") {
        // The overlay and widgets with made-up game data: no tracing, no service, no admin rights.
        let text = Arc::new(Mutex::new((0u64, String::from("name=Kasumi\u{1f}status=starting the demo…"), Frames::default())));
        let demo_text = text.clone();
        std::thread::spawn(move || run_demo(&demo_text));
        kasumi::thread_cpu::start_logger();
        let mut settings = None;
        if let Err(e) = unsafe { run(&text, &mut settings) } {
            error_box(&format!("Overlay failed: {e}"));
        }
        return;
    }
    // Started by an update (--restart): the copy that installed it is still ending. Wait for it to
    // let go of the single-instance lock, then remove the old program file it left behind.
    if args.iter().any(|a| a == "--restart") {
        kasumi::collector::startup_log("restart", "new copy waiting for the old one");
        for _ in 0..500 {
            if !already_running() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        kasumi::collector::startup_log("restart", "old copy gone");
        if let Ok(exe) = std::env::current_exe() {
            let _ = std::fs::remove_file(exe.with_file_name(format!("{}.old", exe.file_name().unwrap_or_default().to_string_lossy())));
        }
    }
    // The frame timing diagnostic is for development builds only.
    let frametest = cfg!(debug_assertions) && args.iter().any(|a| a == "--frametest");
    let load_gfx = args.iter().any(|a| a == "--load-gfx");
    // Reading frame data needs administrator rights, so Kasumi always runs as administrator, like
    // RivaTuner: started without, it asks for them (one prompt) and runs again elevated. A copy already
    // running is just brought to the front instead.
    if !is_elevated() {
        if !frametest && already_running() {
            return;
        }
        let params = if frametest {
            if load_gfx { "--frametest --load-gfx" } else { "--frametest" }
        } else {
            ""
        };
        match relaunch_elevated(params) {
            Ok(()) => return,
            Err(e) => {
                error_box(&format!("Kasumi needs administrator rights to read frame data, and the request failed: {e}"));
                std::process::exit(1);
            }
        }
    }
    // Only one overlay at a time: a second launch just exits. The mutex handle is never closed, so the
    // system holds it until this process ends.
    let _single = if frametest {
        None
    } else {
        match single_instance() {
            Some(true) => return,
            held => held,
        }
    };
    if frametest {
        attach_parent_console();
    }
    kasumi::collector::startup_log("overlay", "process started");
    std::thread::spawn(remove_old_service);
    std::thread::spawn(kasumi::update::clean_up);
    if frametest {
        kasumi::frame_test::run(load_gfx);
        return;
    }
    kasumi::collector::stop_session_on_console_exit("Kasumi");
    // The settings window runs as a child process of this program (same exe with --settings), so it
    // can be closed without stopping the overlay, and closing the overlay closes it too.
    let mut settings = if Config::load().start_in_tray { None } else { start_settings() };
    // Event tracing runs in this process on a background thread, so the overlay can draw at once.
    let text = Arc::new(Mutex::new((0u64, String::from("name=Kasumi\u{1f}status=starting the collector…"), Frames::default())));
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (collector_text, collector_stop) = (text.clone(), stop.clone());
    kasumi::thread_cpu::start_logger();
    std::thread::spawn(move || {
        kasumi::thread_cpu::name_current("collector loop");
        while !collector_stop.load(Ordering::Relaxed) {
            kasumi::collector::startup_log("overlay", "starting in-process collector");
            let mut on_line = |line: &str, frames: Frames| {
                let mut slot = collector_text.lock().unwrap_or_else(|e| e.into_inner());
                slot.0 += 1;
                slot.1 = line.to_string();
                slot.2.extend(frames);
                true
            };
            match kasumi::collector_loop::run(&collector_stop, &mut on_line) {
                Ok(()) => {}
                Err(e) => {
                    eprintln!("Collector failed: {e}");
                    let mut slot = collector_text.lock().unwrap_or_else(|e| e.into_inner());
                    slot.0 += 1;
                    slot.1 = format!("name=Kasumi\u{1f}status=collector failed: {e}");
                    slot.2 = Frames::default();
                }
            }
            if collector_stop.load(Ordering::Relaxed) {
                break;
            }
            kasumi::collector::startup_log("overlay", "collector stopped, restarting");
            let mut slot = collector_text.lock().unwrap_or_else(|e| e.into_inner());
            slot.0 += 1;
            slot.1 = String::from("name=Kasumi\u{1f}status=collector stopped - restarting…");
            slot.2 = Frames::default();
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
fn run_demo(text: &Mutex<(u64, String, Frames)>) {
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
        let mut graph = Frames::default();
        let mut at = t0 as f64;
        for ms in &times {
            let ms = ((*ms as f64 * 1000.0).round() / 1000.0) as f32;
            at += ms as f64 * TICKS_PER_MS;
            graph.fp.push((at as i64, ms));
        }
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
        let line = fields.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("\u{1f}");
        let mut slot = text.lock().unwrap_or_else(|e| e.into_inner());
        slot.0 += 1;
        slot.1 = line;
        slot.2.extend(graph);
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
        JOB_OBJECT_LIMIT_BREAKAWAY_OK, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE};

    let job: HANDLE = CreateJobObjectW(None, None).map_err(|e| format!("CreateJobObjectW: {e}"))?;
    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK;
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
    /// The scrolling graph, composed above the static layer.
    graph: Option<Layer>,
    /// Physical pixel size.
    w: u32,
    h: u32,
    shown: bool,
    last_pos: Option<(i32, i32)>,
}

/// A child DirectComposition visual with its own small swap chain, for the part that moves every
/// refresh. The static layer underneath is left alone while only this is redrawn.
struct Layer {
    gfx: Gfx,
    w: u32,
    h: u32,
    shown: bool,
}

impl Surface {
    /// `size` is the logical (96-dpi) size.
    unsafe fn create(sh: &Shared, instance: HMODULE, title: PCWSTR, size: (f32, f32), scale: f32) -> Result<Self> {
        let (w, h) = ((size.0 * scale).round() as u32, (size.1 * scale).round() as u32);
        // Layered + transparent: mouse clicks go through to the game. No-activate + tool window: never takes
        // focus and stays off the taskbar. No redirection bitmap: DirectComposition supplies the content.
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP,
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
        let gfx = create_graphics(sh, hwnd, w, h, scale)?;
        Ok(Surface { hwnd, gfx, graph: None, w, h, shown: false, last_pos: None })
    }

    /// Creates the graph layer at `(x, y)` logical inside the surface, `w` x `h` logical.
    unsafe fn add_graph(&mut self, sh: &Shared, x: f32, y: f32, w: f32, h: f32, scale: f32) -> Result<()> {
        if self.graph.is_some() {
            return Ok(());
        }
        let (gw, gh) = ((w * scale).round() as u32, (h * scale).round() as u32);
        let gfx = create_layer(sh, &self.gfx._visual, gw, gh, scale)?;
        gfx._visual.SetOffsetX2(x * scale)?;
        gfx._visual.SetOffsetY2(y * scale)?;
        gfx._visual.SetContent(None::<&windows::core::IUnknown>)?;
        gfx._dcomp.Commit()?;
        self.graph = Some(Layer { gfx, w: gw, h: gh, shown: false });
        Ok(())
    }

    /// Shows or hides the graph layer without touching the window (the Card's graph can switch off
    /// while the window stays).
    unsafe fn set_graph_shown(&mut self, shown: bool) {
        let Some(layer) = &mut self.graph else { return };
        if layer.shown == shown {
            return;
        }
        layer.shown = shown;
        let result = if shown {
            layer.gfx._visual.SetContent(&layer.gfx.swapchain)
        } else {
            layer.gfx._visual.SetContent(None::<&windows::core::IUnknown>)
        };
        if result.is_ok() {
            let _ = layer.gfx._dcomp.Commit();
        }
    }

    /// Gives the window and its swap chain a new size (physical pixels). A window as big as the widest
    /// panel was cleared, drawn and composed in full every refresh even for a small Bar.
    unsafe fn resize(&mut self, w: u32, h: u32, scale: f32) -> Result<()> {
        if (w, h) == (self.w, self.h) {
            return Ok(());
        }
        self.gfx.resize(w, h, scale)?;
        if let Some(layer) = &self.graph {
            layer.gfx.resize(layer.w, layer.h, scale)?;
        }
        (self.w, self.h) = (w, h);
        // The window follows at the next placement.
        self.last_pos = None;
        Ok(())
    }

    unsafe fn set_shown(&mut self, shown: bool) {
        if shown != self.shown {
            self.shown = shown;
            let _ = ShowWindow(self.hwnd, if shown { SW_SHOWNOACTIVATE } else { SW_HIDE });
            if !shown {
                self.set_graph_shown(false);
            }
        }
    }

    /// Where to insert this window so it sits directly above the game window: topmost if the game is,
    /// else after the window just above the game (not counting our own windows); `None` if it already
    /// sits there. Without a game window: topmost.
    unsafe fn above_game(&self, game: Option<HWND>) -> Option<HWND> {
        use windows::Win32::UI::WindowsAndMessaging::{GW_HWNDPREV, GWL_EXSTYLE, GetClassNameW, GetWindow, GetWindowLongPtrW, HWND_TOP, IsWindow};
        let Some(game) = game.filter(|g| IsWindow(Some(*g)).as_bool()) else { return Some(HWND_TOPMOST) };
        if GetWindowLongPtrW(game, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0 {
            return Some(HWND_TOPMOST);
        }
        let mut above = GetWindow(game, GW_HWNDPREV).ok();
        while let Some(w) = above {
            if w == self.hwnd {
                return None;
            }
            let mut class = [0u16; 32];
            let n = GetClassNameW(w, &mut class).max(0) as usize;
            if String::from_utf16_lossy(&class[..n.min(32)]) != "KasumiWindow" {
                break;
            }
            above = GetWindow(w, GW_HWNDPREV).ok();
        }
        Some(above.unwrap_or(HWND_TOP))
    }

    /// Moves the window to `pos` and puts it directly above the game window, so other windows over the
    /// game cover it too (without a game window it is topmost). This runs on every new record, not only
    /// when the spot changes. Returns whether the window moved.
    unsafe fn place(&mut self, pos: (i32, i32), claim_top: bool, game: Option<HWND>) -> bool {
        let moved = self.last_pos != Some(pos);
        if moved || claim_top {
            // Already directly above the game: move without touching the z-order.
            let (after, flags) = match self.above_game(game) {
                Some(after) => (Some(after), SWP_NOACTIVATE),
                None => (None, SWP_NOACTIVATE | SWP_NOZORDER),
            };
            // Neither moved nor in need of a new z-order spot: nothing to tell the window manager.
            if moved || after.is_some() {
                let _ = SetWindowPos(self.hwnd, after, pos.0, pos.1, self.w as i32, self.h as i32, flags);
            }
            self.last_pos = Some(pos);
        }
        moved
    }
}

unsafe fn run(text: &Mutex<(u64, String, Frames)>, settings: &mut Option<SettingsProcess>) -> Result<()> {
    let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    let scale = GetDpiForSystem() as f32 / 96.0;

    let instance = GetModuleHandleW(None)?;
    RegisterClassW(&WNDCLASSW {
        lpfnWndProc: Some(wndproc),
        hInstance: instance.into(),
        lpszClassName: w!("KasumiWindow"),
        ..Default::default()
    });
    let shared = create_shared()?;
    let mut panel = Surface::create(&shared, instance, w!("Kasumi"), (WIDTH, HEIGHT), scale)?;
    let hwnd = panel.hwnd;
    kasumi::collector::startup_log("overlay", "panel ready");
    let mut pacing = Surface::create(&shared, instance, w!("Kasumi frame pacing"), PACING_SIZE, scale)?;
    let mut latency = Surface::create(&shared, instance, w!("Kasumi latency"), LATENCY_SIZE, scale)?;
    let pacing_plot = pacing_plot(PACING_SIZE.0);
    pacing.add_graph(&shared, pacing_plot.left, pacing_plot.top, pacing_plot.right - pacing_plot.left, pacing_plot.bottom - pacing_plot.top, scale)?;
    let card_graph_rect = card_graph_plot();
    panel.add_graph(&shared, card_graph_rect.left, card_graph_rect.top, card_graph_rect.right - card_graph_rect.left, card_graph_rect.bottom - card_graph_rect.top, scale)?;
    kasumi::collector::startup_log("overlay", "widgets ready");

    let mut cfg = Config::load();
    // The config as saved; `cfg` is the same but for an opacity that eases to the saved one, so a
    // switch between transparent and opaque fades.
    let mut cfg_file = cfg.clone();
    let mut cfg_stamp: Option<(std::time::SystemTime, u64)> = None;
    let mut opacity_at = Instant::now();
    kasumi::theme::set(&cfg.theme);
    let mut hotkeys = HotkeySet::default();
    hotkeys.apply(&cfg.hotkeys, hotkey_being_recorded());
    TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::Relaxed);
    let _tray = TrayIcon::add(hwnd);
    if _tray.is_none() {
        eprintln!("Could not add the tray icon");
    }
    println!("Overlay running. {} shows/hides it.", or_none(&cfg.hotkeys.toggle));

    // The overlay is shown only while the game is the window in front, and only when it is switched on
    // (cfg.enabled: the hotkey, the tray menu and the settings window share it).
    // Set when the show/hide hotkey is pressed while no game is in front: shows the waiting/error panel even
    // though the game is not in front yet.
    let mut forced = false;
    let mut game_in_front = false;
    let mut cfg_checked = Instant::now();
    let mut game_mon: Option<(i32, i32, i32, i32)> = None;
    let mut game_win: Option<HWND> = None;
    let mut hist = History::default();
    let mut last_drawn = String::new();
    let mut last_seq = 0u64;
    let mut rec_cache = Record::parse("");
    // What the settings window's preview shows: the game followed now and the recent ones. A game
    // left over from the last run is gone.
    let mut live = kasumi::status::Live::load();
    if live.game.take().is_some() {
        live.save();
    }
    let mut live_at: Option<Instant> = None;
    let mut exe_cache: (u32, String) = (0, String::new());
    let mut drawn_once = false;
    let quit = kasumi::quit::QuitSignal::listen();
    let mut msg = MSG::default();
    // Nothing on screen last round: wait for a short while instead of one display refresh at a time.
    let mut idle = false;
    let mut refresh_count = 0u32;
    let mut claim_top = false;
    let mut panel_dirty = true;
    let mut pacing_dirty = true;
    let mut latency_dirty = true;
    loop {
        if quit.as_ref().is_some_and(|q| q.requested()) {
            kasumi::collector::startup_log("overlay", "quit requested, stopping");
            return Ok(());
        }
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            match msg.message {
                WM_QUIT => return Ok(()),
                _ => {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
        if TRAY_SETTINGS.swap(false, Ordering::Relaxed) {
            open_or_focus_settings(settings);
        }
        if cfg_checked.elapsed() >= Duration::from_millis(250) {
            cfg_checked = Instant::now();
            // Let the hotkeys go while the settings window records a new one.
            hotkeys.apply(&cfg.hotkeys, hotkey_being_recorded());
            if let Some(fresh) = Config::load_if_changed(&mut cfg_stamp) {
                if fresh != cfg_file {
                    cfg_file = fresh.clone();
                    let shown = cfg.opacity;
                    cfg = fresh;
                    cfg.opacity = shown;
                    kasumi::theme::set(&cfg.theme);
                    unsafe { refresh_tray_icon(hwnd) };
                    hotkeys.apply(&cfg.hotkeys, hotkey_being_recorded());
                    for s in [&mut panel, &mut pacing, &mut latency] {
                        s.last_pos = None;
                    }
                    panel_dirty = true;
                    pacing_dirty = true;
                    latency_dirty = true;
                }
            }
        }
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
            // rates, without drawing more than about 72 times a second.
            let every = (12.0 * refresh_hz(game_mon) / 1000.0).ceil().max(1.0) as u32;
            draw_due = refresh_count % every == 0;
        }
        let opacity_before = cfg.opacity;
        let dt = opacity_at.elapsed().as_secs_f32();
        opacity_at = Instant::now();
        cfg.opacity += (cfg_file.opacity - cfg.opacity) * (dt * 10.0).min(1.0);
        if (cfg_file.opacity - cfg.opacity).abs() < 0.002 {
            cfg.opacity = cfg_file.opacity;
        }
        if cfg.opacity != opacity_before {
            panel_dirty = true;
            pacing_dirty = true;
            latency_dirty = true;
        }
        if !draw_due {
            continue;
        }
        // The hotkeys and tray save the config: never with an opacity part way through a fade. Polling
        // rides the draw/idle passes, so a pass that only waits on DWM never touches the keyboard.
        let fading = cfg.opacity;
        cfg.opacity = cfg_file.opacity;
        let mut saved_here = false;
        for action in hotkeys.pressed() {
            match action {
                HotkeyAction::Toggle => toggle_shown(&mut cfg, game_in_front, &mut forced),
                part => toggle_part(&mut cfg, part),
            }
            saved_here = true;
        }
        if TRAY_TOGGLE.swap(false, Ordering::Relaxed) {
            toggle_shown(&mut cfg, game_in_front, &mut forced);
            saved_here = true;
        }
        if saved_here {
            // What this process just wrote is the file's content now: reading it back would re-apply
            // it and reset the widgets' positions.
            cfg_file = cfg.clone();
            panel_dirty = true;
            pacing_dirty = true;
            latency_dirty = true;
        }
        cfg.opacity = fading;
        // Copy the record out only when it changed (about 30 times a second, not once per refresh).
        let mut new_record = false;
        let mut frames = Frames::default();
        {
            let mut current = text.lock().unwrap_or_else(|e| e.into_inner());
            if current.0 != last_seq {
                last_seq = current.0;
                last_drawn.clone_from(&current.1);
                frames = std::mem::take(&mut current.2);
                new_record = true;
            }
        }
        if new_record {
            // A new record: take in its frames and usage once, and parse it once for all the drawing.
            rec_cache = Record::parse(&last_drawn);
            let rec = &rec_cache;
            hist.ingest(rec, frames);
            game_in_front = rec.s("fg") == Some("1");
            game_win = rec.s("gwin").and_then(|v| v.parse::<isize>().ok()).map(|h| HWND(h as *mut core::ffi::c_void));
            game_mon = rec.s("mon").and_then(|v| {
                let p: Vec<i32> = v.split(',').filter_map(|n| n.parse().ok()).collect();
                (p.len() == 4).then(|| (p[0], p[1], p[2], p[3]))
            });
            if live_at.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) {
                live_at = Some(Instant::now());
                note_live(rec, game_win, &mut live, &mut exe_cache);
            }
            panel_dirty = true;
            pacing_dirty = true;
            latency_dirty = true;
        }
        let visible = forced || (cfg.enabled && game_in_front);
        idle = !visible;
        let work = game_mon.unwrap_or_else(primary_work_area);
        // Remember a new record that arrives between draws for the next draw.
        claim_top |= new_record;
        let new_record = std::mem::take(&mut claim_top);

        // The main panel.
        let was_shown = panel.shown;
        panel.set_shown(visible && cfg.show_panel);
        if panel.shown && !was_shown {
            panel_dirty = true;
        }
        if panel.shown {
            let (mut pw, ph) = cfg.panel_size();
            if cfg.style == PanelStyle::Bar {
                // The surface is placed as for the widest Bar; the Bar itself is drawn where its spot
                // puts it inside (see `draw_bar`), so it can change width without moving the window.
                // On a screen narrower than that (a high scale on a small display) only what fits shows.
                pw = bar_view_width(work, scale);
            }
            // The window is just the panel plus a margin for the text shadows at its edges.
            let old_size = (panel.w, panel.h);
            panel.resize(((pw + 8.0) * scale).round() as u32, ((ph + 8.0) * scale).round() as u32, scale)?;
            let pos = cfg.panel_position(work, (pw * scale).round() as i32, (ph * scale).round() as i32, scale);
            let moved = panel.place(pos, new_record, game_win);
            if moved || (panel.w, panel.h) != old_size {
                panel_dirty = true;
            }
            let card_graph = cfg.style == PanelStyle::Card && cfg.show_graph && rec_cache.s("status").is_none() && panel.graph.is_some();
            panel.set_graph_shown(card_graph);
            if panel_dirty {
                panel_dirty = match cfg.style {
                    PanelStyle::Card => draw(&panel.gfx, &rec_cache, &mut hist, pw, ph, &cfg)?,
                    PanelStyle::Bar => {
                        let anchor = if cfg.bar_notch { 0.5 } else { cfg.bar_x };
                        draw_bar(&panel.gfx, &rec_cache, &mut hist, &cfg, anchor, pw)?
                    }
                };
            }
            if card_graph {
                if let Some(layer) = &panel.graph {
                    let (gw, gh) = (layer.w as f32 / scale, layer.h as f32 / scale);
                    draw_card_graph(&layer.gfx, &mut hist, gw, gh, &cfg)?;
                }
            }
        }

        // The widgets: frame pacing and latency.
        for (surface, widget, kind, dirty) in [
            (&mut pacing, cfg.pacing, WidgetKind::Pacing, &mut pacing_dirty),
            (&mut latency, cfg.latency, WidgetKind::Latency, &mut latency_dirty),
        ] {
            let was_shown = surface.shown;
            surface.set_shown(visible && widget.shown);
            if surface.shown && !was_shown {
                *dirty = true;
            }
            if !surface.shown {
                continue;
            }
            let pos = kasumi::config::place(widget.pos_x, widget.pos_y, work, surface.w as i32, surface.h as i32, scale);
            if surface.place(pos, new_record, game_win) {
                *dirty = true;
            }
            let (w, h) = (surface.w as f32 / scale, surface.h as f32 / scale);
            let graph = matches!(kind, WidgetKind::Pacing) && rec_cache.s("status").is_none() && surface.graph.is_some();
            surface.set_graph_shown(graph);
            if *dirty {
                *dirty = match kind {
                    WidgetKind::Pacing => draw_pacing(&surface.gfx, &rec_cache, &mut hist, w, h, &cfg, game_mon)?,
                    WidgetKind::Latency => draw_latency(&surface.gfx, &rec_cache, &mut hist, w, h, &cfg)?,
                };
            }
            if graph {
                if let Some(layer) = &surface.graph {
                    let (gw, gh) = (layer.w as f32 / scale, layer.h as f32 / scale);
                    draw_pacing_graph(&layer.gfx, &rec_cache, &mut hist, gw, gh, &cfg, game_mon)?;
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
/// The global hotkeys. They are watched by polling the keyboard state, not registered with Windows, so
/// the keys still reach the game: a registered hotkey is swallowed, and a game that uses Alt+1 itself
/// would never see it.
#[derive(Default)]
struct HotkeySet {
    /// What is watched now: the keys, and whether they are let go for the settings window.
    applied: Option<(Hotkeys, bool)>,
    /// Each watched hotkey: its action, modifiers and key, and whether it was down at the last look.
    watched: Vec<(HotkeyAction, u32, u32, bool)>,
}

impl HotkeySet {
    /// Watches `keys`, or lets them all go while `paused`. Does nothing when that is already so.
    fn apply(&mut self, keys: &Hotkeys, paused: bool) {
        if self.applied.as_ref().is_some_and(|(k, p)| k == keys && *p == paused) {
            return;
        }
        self.watched.clear();
        if !paused {
            for &action in HotkeyAction::ALL.iter() {
                if let Some((mods, vk)) = kasumi::config::parse_hotkey(keys.get(action)) {
                    // Held already (typing the combination for something else): it fires on the next press.
                    self.watched.push((action, mods, vk, true));
                }
            }
        }
        self.applied = Some((keys.clone(), paused));
    }

    /// The hotkeys pressed since the last call: the key just went down with exactly the modifiers asked for.
    fn pressed(&mut self) -> Vec<HotkeyAction> {
        use kasumi::config::{MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN};
        use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
        let down = |vk: u32| unsafe { (GetAsyncKeyState(vk as i32) as u16) & 0x8000 != 0 };
        let have = [(MOD_ALT, 0x12), (MOD_CONTROL, 0x11), (MOD_SHIFT, 0x10), (MOD_WIN, 0x5B)]
            .iter()
            .fold(0u32, |m, &(flag, vk)| m | if down(vk) || (vk == 0x5B && down(0x5C)) { flag } else { 0 });
        let mut out = Vec::new();
        for (action, mods, vk, was) in self.watched.iter_mut() {
            let now = have == *mods && down(*vk);
            if now && !*was {
                out.push(*action);
            }
            *was = now;
        }
        out
    }
}

/// Whether the settings window is waiting for a new hotkey (see `settings_ui::RECORDING_EVENT`).
fn hotkey_being_recorded() -> bool {
    use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{OpenEventW, WaitForSingleObject, SYNCHRONIZATION_SYNCHRONIZE};
    unsafe {
        match OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, false, kasumi::settings_ui::RECORDING_EVENT) {
            Ok(h) => {
                let set = WaitForSingleObject(h, 0) == WAIT_OBJECT_0;
                let _ = CloseHandle(h);
                set
            }
            Err(_) => false,
        }
    }
}

/// Shows or hides one part (from its hotkey) and saves it, so the settings window shows it too.
fn toggle_part(cfg: &mut Config, part: HotkeyAction) {
    match part {
        HotkeyAction::Panel => cfg.show_panel = !cfg.show_panel,
        HotkeyAction::Pacing => cfg.pacing.shown = !cfg.pacing.shown,
        HotkeyAction::Latency => cfg.latency.shown = !cfg.latency.shown,
        HotkeyAction::Toggle => return,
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

/// Reusable per-surface drawing buffers, cleared and refilled instead of allocated per draw.
/// A `scratch.borrow_mut()` guard must never live across a call to another `Painter` method or
/// helper: take the needed buffer out with `std::mem::take`, drop the guard, draw, and put it back
/// (see `Painter::area`).
#[derive(Default)]
struct Scratch {
    points: Vec<Vector2>,
    h: Vec<f32>,
    d: Vec<f32>,
    m: Vec<f32>,
    segments: Vec<D2D1_BEZIER_SEGMENT>,
    slice_max: Vec<(i64, f32)>,
    visible: Vec<f32>,
    sorted: Vec<f32>,
    lines: [Vec<Vector2>; 5],
}

struct Gfx {
    swapchain: IDXGISwapChain1,
    dc: ID2D1DeviceContext,
    factory: ID2D1Factory,
    dw: IDWriteFactory,
    /// Brushes made once and recoloured per draw call, instead of a new COM object each time.
    brush: ID2D1SolidColorBrush,
    shadow: ID2D1SolidColorBrush,
    outline: ID2D1SolidColorBrush,
    /// Text layouts by format and string: shaped once, drawn for every shadow pass and every frame.
    layouts: std::cell::RefCell<HashMap<usize, HashMap<String, (IDWriteTextLayout, f32)>>>,
    layout_count: std::cell::Cell<usize>,
    /// Gradient brushes for the fills under graph lines, by (colour, top, bottom, alpha).
    fades: std::cell::RefCell<HashMap<(u32, u32, u32, u32), ID2D1Brush>>,
    /// Buffers reused for the graph curves and points.
    scratch: std::cell::RefCell<Scratch>,
    f_head: IDWriteTextFormat,
    f_big: IDWriteTextFormat,
    f_val: IDWriteTextFormat,
    f_unit: IDWriteTextFormat,
    /// The widgets' body text.
    f_text: IDWriteTextFormat,
    /// The Bar's fonts: the big fps number and everything else (see `BAR_CH_BIG`, `BAR_CH`).
    f_bar_big: IDWriteTextFormat,
    f_bar: IDWriteTextFormat,
    f_small: IDWriteTextFormat,
    // Kept alive: the composition tree shows the swap chain on the window.
    _dcomp: IDCompositionDevice,
    _target: Option<IDCompositionTarget>,
    _visual: IDCompositionVisual,
}

impl Gfx {
    /// Gives the swap chain a new physical size.
    unsafe fn resize(&self, w: u32, h: u32, scale: f32) -> Result<()> {
        let g = self;
        // The swap chain's buffer can't be resized while the device context still draws to it.
        g.dc.SetTarget(None::<&ID2D1Image>);
        g.swapchain.ResizeBuffers(0, w, h, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
        let surface: IDXGISurface = g.swapchain.GetBuffer(0)?;
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0 * scale,
            dpiY: 96.0 * scale,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
            ..Default::default()
        };
        let bitmap = g.dc.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
        g.dc.SetTarget(&bitmap);
        Ok(())
    }
}


/// What the overlay's windows share: one Direct3D / Direct2D / DirectComposition / DirectWrite stack and
/// one set of text formats, so the bundled font is parsed once and not once per window.
struct Shared {
    dxgi_device: IDXGIDevice,
    dxgi_factory: IDXGIFactory2,
    d2d_device: ID2D1Device,
    dcomp: IDCompositionDevice,
    dw: IDWriteFactory,
    /// Head, big, val, unit, small, text, bar_big, bar.
    formats: [IDWriteTextFormat; 8],
}

unsafe fn create_shared() -> Result<Shared> {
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
    let d2d: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, Some(&D2D1_FACTORY_OPTIONS::default()))?;
    let d2d_device = d2d.CreateDevice(&dxgi_device)?;
    let dcomp: IDCompositionDevice = DCompositionCreateDevice(&dxgi_device)?;
    let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
    // Maple Mono NF comes with the program; the system font of that name is the fallback.
    let maple = kasumi::fonts::maple_mono_collection(&dw);
    let format = |size: f32, weight: DWRITE_FONT_WEIGHT| -> Result<IDWriteTextFormat> {
        let f = dw.CreateTextFormat(w!("Maple Mono NF"), maple.as_ref(), weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("en-us"))?;
        f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?;
        f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        Ok(f)
    };
    let formats = [
        format(17.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
        format(46.0, DWRITE_FONT_WEIGHT_BOLD)?,
        format(17.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
        format(12.0, DWRITE_FONT_WEIGHT_MEDIUM)?,
        format(12.0, DWRITE_FONT_WEIGHT_MEDIUM)?,
        format(13.0, DWRITE_FONT_WEIGHT_MEDIUM)?,
        format(20.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
        format(14.0, DWRITE_FONT_WEIGHT_MEDIUM)?,
    ];
    Ok(Shared { dxgi_device, dxgi_factory, d2d_device, dcomp, dw, formats })
}

unsafe fn create_swapchain_dc(sh: &Shared, w: u32, h: u32, scale: f32) -> Result<(IDXGISwapChain1, ID2D1DeviceContext)> {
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
    let swapchain = sh.dxgi_factory.CreateSwapChainForComposition(&sh.dxgi_device, &desc, None)?;
    let dc = sh.d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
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
    Ok((swapchain, dc))
}

unsafe fn create_gfx(sh: &Shared, swapchain: IDXGISwapChain1, dc: ID2D1DeviceContext, target: Option<IDCompositionTarget>, visual: IDCompositionVisual) -> Result<Gfx> {
    let solid = || dc.CreateSolidColorBrush(&rgb(0, 1.0), None);
    let f = &sh.formats;
    Ok(Gfx {
        swapchain,
        factory: dc.GetFactory()?,
        brush: solid()?,
        shadow: solid()?,
        outline: solid()?,
        layouts: Default::default(),
        layout_count: Default::default(),
        fades: Default::default(),
        scratch: Default::default(),
        dc,
        f_head: f[0].clone(),
        f_big: f[1].clone(),
        f_val: f[2].clone(),
        f_unit: f[3].clone(),
        f_small: f[4].clone(),
        f_text: f[5].clone(),
        f_bar_big: f[6].clone(),
        f_bar: f[7].clone(),
        dw: sh.dw.clone(),
        _dcomp: sh.dcomp.clone(),
        _target: target,
        _visual: visual,
    })
}

unsafe fn create_graphics(sh: &Shared, hwnd: HWND, w: u32, h: u32, scale: f32) -> Result<Gfx> {
    let (swapchain, dc) = create_swapchain_dc(sh, w, h, scale)?;
    let target = sh.dcomp.CreateTargetForHwnd(hwnd, true)?;
    let visual = sh.dcomp.CreateVisual()?;
    visual.SetContent(&swapchain)?;
    target.SetRoot(&visual)?;
    sh.dcomp.Commit()?;
    kasumi::collector::startup_log("overlay", "  surface ready");
    create_gfx(sh, swapchain, dc, Some(target), visual)
}

unsafe fn create_layer(sh: &Shared, parent: &IDCompositionVisual, w: u32, h: u32, scale: f32) -> Result<Gfx> {
    let (swapchain, dc) = create_swapchain_dc(sh, w, h, scale)?;
    let visual = sh.dcomp.CreateVisual()?;
    visual.SetContent(&swapchain)?;
    parent.AddVisual(&visual, true, None::<&IDCompositionVisual>)?;
    sh.dcomp.Commit()?;
    create_gfx(sh, swapchain, dc, None, visual)
}

/// The colours of the current theme (see `kasumi::theme`).
fn th() -> &'static kasumi::theme::Colors {
    kasumi::theme::colors()
}

/// Strength of the text shadow: the more see-through the panel, the more the text needs it to stay readable.
fn shadow_alpha(opacity: f32) -> f32 {
    0.55 + (1.0 - opacity.clamp(0.0, 1.0)) * 0.35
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
struct Record(HashMap<String, String>);

impl Record {
    fn parse(line: &str) -> Self {
        Record(line.split('\u{1f}').filter_map(|f| f.split_once('=')).map(|(k, v)| (k.to_string(), v.to_string())).collect())
    }
    fn s(&self, k: &str) -> Option<&str> {
        self.0.get(k).map(String::as_str).filter(|v| !v.is_empty())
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
    graph_top_at: Option<Instant>,
    /// (end time in 100 ns system-clock units, frame time ms), oldest first.
    /// The Bar's game and, per group, the width it heads for, the width drawn, and since when its
    /// text has been narrower than that (see `draw_bar`).
    bar_fit: (String, Vec<(BarGroup, f32, f32, Option<Instant>)>),
    /// The settings that shape the Bar's text, as last drawn: a change narrows groups at once.
    bar_setup: (Vec<BarGroup>, bool, bool, bool),
    /// The Bar's groups on screen with how far each has grown in (0 to 1) and its last text, and
    /// when that was last stepped: groups grow in and shrink out.
    bar_anim: Vec<(BarGroup, f32, Vec<BarPiece>)>,
    bar_anim_at: Option<Instant>,
    /// How far the GPU and CPU limit highlights have faded in (0 to 1), and when that was stepped.
    bar_limit: [f32; 2],
    bar_limit_at: Option<Instant>,
    /// Per chip (group, its piece): how far it has faded to its warning colour, and that colour.
    bar_warn: Vec<(BarGroup, usize, f32, u32)>,
    frames: VecDeque<(i64, f32)>,
    /// How far behind the clock the newest frame data arrives, eased (100 ns units).
    lag: f64,
    game: String,
    /// Right edge of the frame graph last drawn (100 ns units); the view only moves forward.
    view_end: f64,
    /// The last 1000 frame times (end time in 100 ns units, ms): Special K's ring for the lows and the
    /// average.
    window: VecDeque<(i64, f32)>,
    /// The newest present-to-present times, for the pacing widget's graph and variation.
    pframes: VecDeque<(i64, f32)>,
    /// Where frame time goes, one point per frame over the last second, for the latency widget: (time,
    /// ms) of simulation, render submit, scanout, CPU busy and GPU busy (see `LAT_*`).
    lat: [VecDeque<(i64, f32)>; 5],
    /// The latency graph's scale, eased, and when it was last eased.
    spans_top: f32,
    spans_top_at: Option<Instant>,
    /// Hitches seen in the last minute: (frame end, frame time ms), oldest first, for the Bar.
    hitches: VecDeque<(i64, f32)>,
    /// End time of the newest frame already checked for a hitch.
    hitch_seen: i64,
    /// The ring's figures for the frames and cutoffs they were last worked out for.
    lows_cache: std::cell::Cell<Option<(usize, i64, [f32; 2], RingStats)>>,
}

/// The frames Special K's statistics cover: a ring of the last 1000.
const RING_FRAMES: usize = 1000;
/// Special K's two lows: the mean of the slowest 1% and 0.1% of the ring.
const LOW_CUTOFFS: [f32; 2] = [1.0, 0.1];

/// Special K's figures over the ring: the average fps (of the mean frame time), the two lows (the mean
/// of the slowest p% of the frames, as fps) and how many seconds the frames cover.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct RingStats {
    avg_fps: Option<f32>,
    lows: [Option<f32>; 2],
    span_secs: f32,
}

fn ring_stats(frames: &VecDeque<(i64, f32)>, pct: [f32; 2]) -> RingStats {
    let n = frames.len();
    if n < 2 {
        return RingStats::default();
    }
    let mean = frames.iter().map(|f| f.1 as f64).sum::<f64>() / n as f64;
    let mut ms: Vec<f32> = frames.iter().map(|f| f.1).collect();
    ms.sort_by(|a, b| b.total_cmp(a)); // slowest first
    let low = |p: f32| {
        let end = ((n as f64 * p as f64 / 100.0).round() as usize).min(n);
        let slow = if end > 0 { ms[..end].iter().map(|v| *v as f64).sum::<f64>() / end as f64 } else { 0.0 };
        (slow > 0.0).then(|| (1000.0 / slow) as f32)
    };
    RingStats {
        avg_fps: (mean > 0.0).then(|| (1000.0 / mean) as f32),
        lows: [low(pct[0]), low(pct[1])],
        span_secs: (frames[n - 1].0 - frames[0].0) as f32 / 10_000_000.0,
    }
}

/// The latency graph's series, in `History::lat` order.
const LAT_SIM: usize = 0;
const LAT_SUBMIT: usize = 1;
const LAT_SCAN: usize = 2;
const LAT_CPU: usize = 3;
const LAT_GPU: usize = 4;
/// Space between two frames in the frame pacing and latency graphs (px): RTSS-style, one point per
/// frame, so the graphs scroll by frames.
const GRAPH_STEP: f32 = 2.0;
/// Frames each graph series keeps: more than the widest graph shows.
const GRAPH_KEEP: usize = 1000;

const HISTORY_LEN: usize = 60; // 6 s, one sample per 100 ms
const TICKS_PER_MS: f64 = 10_000.0;
const GRAPH_SPAN: f64 = 2_000.0 * TICKS_PER_MS; // the frame graph shows 2 s
const MIN_LAG: f64 = 40.0 * TICKS_PER_MS;
const MAX_LAG: f64 = 1_000.0 * TICKS_PER_MS;

/// Redraws per second the easing rates were tuned for (the old 12 ms draw cap), so easing keeps
/// the same speed in time rather than in redraws.
const EASE_HZ: f32 = 72.0;

/// The part of an exponential ease to apply after `dt` seconds, for a rate tuned per redraw at
/// `EASE_HZ`; long pauses are clamped so the value does not snap to its target.
fn ease_rate(rate: f32, dt: f32) -> f32 {
    1.0 - (1.0 - rate).powf(dt.clamp(0.0, 0.25) * EASE_HZ)
}

/// The system clock in 100 ns units since 1601: the clock event tracing timestamps use.
fn now_ticks() -> i64 {
    use windows::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;
    let ft = unsafe { GetSystemTimePreciseAsFileTime() };
    (((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64) as i64
}

impl History {
    /// The ring's figures for the given cutoffs (percent of frames).
    fn lows(&self, pct: [f32; 2]) -> RingStats {
        let key = (self.window.len(), self.window.back().map_or(0, |f| f.0));
        if let Some((n, t, p, stats)) = self.lows_cache.get() {
            if (n, t) == key && p == pct {
                return stats;
            }
        }
        let stats = ring_stats(&self.window, pct);
        self.lows_cache.set(Some((key.0, key.1, pct, stats)));
        stats
    }

    /// Takes in a new record: frame timeline, data lag, and (every 100 ms) the usage samples.
    fn ingest(&mut self, rec: &Record, frames: Frames) {
        let now = now_ticks();
        let game = rec.s("name").unwrap_or("");
        if game != self.game || rec.s("status").is_some() || frames.reset {
            self.game = game.to_string();
            self.frames.clear();
            self.graph_top = 0.0;
            self.view_end = 0.0;
            self.window.clear();
            self.pframes.clear();
            self.lat.iter_mut().for_each(VecDeque::clear);
            self.spans_top = 0.0;
            // A hitch of the last game must not flash red on the next one.
            self.hitches.clear();
            self.hitch_seen = 0;
            self.bar_warn.clear();
        }
        // The frame graph plots present-to-present times, as Special K and RTSS do: when frames reach the
        // screen also carries the scanout's own jitter, so a steady game drew a wobbling line. The
        // on-screen times are the fallback for a record without presents.
        let timeline = if !frames.fp.is_empty() { &frames.fp } else { &frames.ft };
        let newest_known = self.frames.back().map_or(i64::MIN, |f| f.0);
        let mut added = false;
        for &(t, ms) in timeline {
            // Records overlap; keep only frames newer than what we have.
            if t > newest_known {
                self.frames.push_back((t, ms));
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
        // Present-to-present times for the pacing widget (what Special K measures).
        let newest_known = self.pframes.back().map_or(i64::MIN, |f| f.0);
        for &(t, ms) in &frames.fp {
            if t > newest_known {
                self.pframes.push_back((t, ms));
                self.window.push_back((t, ms));
                if self.window.len() > RING_FRAMES {
                    self.window.pop_front();
                }
            }
        }
        while self.pframes.len() > GRAPH_KEEP {
            self.pframes.pop_front();
        }
        while self.window.len() > RING_FRAMES {
            self.window.pop_front();
        }
        while self.frames.front().is_some_and(|f| (f.0 as f64) < now as f64 - GRAPH_SPAN - MAX_LAG - 1.0e7) {
            self.frames.pop_front();
        }

        // The latency graph's points: one per frame, absolute timestamps and the value.
        if rec.s("status").is_none() {
            for i in 0..self.lat.len() {
                let newest = self.lat[i].back().map_or(i64::MIN, |p| p.0);
                for &(t, ms) in &frames.fl[i] {
                    if t > newest {
                        self.lat[i].push_back((t, ms));
                    }
                }
                while self.lat[i].len() > GRAPH_KEEP {
                    self.lat[i].pop_front();
                }
            }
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
    }

    /// Eases the frame graph's scale toward `target` (about half a second at 60 redraws a second).
    fn ease_top(&mut self, target: f32) -> f32 {
        let rate = 0.03;
        let now = Instant::now();
        let dt = self.graph_top_at.map_or(0.0, |t| now.duration_since(t).as_secs_f32());
        self.graph_top_at = Some(now);
        let k = ease_rate(rate, dt);
        self.graph_top = if self.graph_top <= 0.0 { target } else { self.graph_top + (target - self.graph_top) * k };
        self.graph_top
    }
}

struct Painter<'a> {
    gfx: &'a Gfx,
    shadow: ID2D1SolidColorBrush,
}

impl<'a> Painter<'a> {
    fn new(gfx: &'a Gfx, opacity: f32) -> Self {
        unsafe { gfx.shadow.SetColor(&rgb(0x000000, shadow_alpha(opacity))) };
        Painter { gfx, shadow: gfx.shadow.clone() }
    }
    unsafe fn brush(&self, hex: u32, a: f32) -> Result<ID2D1SolidColorBrush> {
        // One brush per window, recoloured: used and finished with before the next call.
        self.gfx.brush.SetColor(&rgb(hex, a));
        Ok(self.gfx.brush.clone())
    }
    /// The shaped text and its width, from the cache when this string was drawn before. The layout is
    /// 40 px high so the text centres on the same line as drawing into a 40 px rectangle did.
    unsafe fn layout(&self, s: &str, format: &IDWriteTextFormat) -> Result<(IDWriteTextLayout, f32)> {
        let g = self.gfx;
        let key = format.as_raw() as usize;
        if let Some(hit) = g.layouts.borrow().get(&key).and_then(|m| m.get(s)) {
            return Ok(hit.clone());
        }
        let s16: Vec<u16> = s.encode_utf16().collect();
        let layout = g.dw.CreateTextLayout(&s16, format, 2000.0, 40.0)?;
        let mut m = DWRITE_TEXT_METRICS::default();
        layout.GetMetrics(&mut m)?;
        let made = (layout, m.widthIncludingTrailingWhitespace);
        // Numbers change all the time: start over rather than grow without end.
        if g.layout_count.get() >= 1500 {
            g.layouts.borrow_mut().clear();
            g.layout_count.set(0);
        }
        g.layouts.borrow_mut().entry(key).or_default().insert(s.to_string(), made.clone());
        g.layout_count.set(g.layout_count.get() + 1);
        Ok(made)
    }
    /// Text with a dark outline, left edge at `x`, vertically centred on `cy`. Returns the right edge.
    unsafe fn text(&self, s: &str, format: &IDWriteTextFormat, x: f32, cy: f32, hex: u32) -> Result<f32> {
        let (layout, w) = self.layout(s, format)?;
        let dc = &self.gfx.dc;
        for (dx, dy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0), (0.0, 1.5)] {
            dc.DrawTextLayout(pt(x + dx, cy - 20.0 + dy), &layout, &self.shadow, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        dc.DrawTextLayout(pt(x, cy - 20.0), &layout, &self.brush(hex, 1.0)?, D2D1_DRAW_TEXT_OPTIONS_NONE);
        Ok(x + w)
    }
    unsafe fn width(&self, s: &str, format: &IDWriteTextFormat) -> Result<f32> {
        Ok(self.layout(s, format)?.1)
    }
    /// A value in the value font followed by a smaller unit, ending at `right`.
    unsafe fn value_unit(&self, value: &str, unit: &str, right: f32, cy: f32, hex: u32) -> Result<()> {
        let g = self.gfx;
        // One rule with the Bar: the unit is the value's size, a step dimmer in its colour, a little
        // apart ("98%" all but touching).
        let uw = self.width(unit, &g.f_val)?;
        let vw = self.width(value, &g.f_val)?;
        let gap = if unit.starts_with('%') { 1.0 } else { 3.0 };
        let x = right - uw - gap - vw;
        self.text(value, &g.f_val, x, cy, hex)?;
        self.text(unit, &g.f_val, x + vw + gap, cy, mix_rgb(hex, th().panel, 0.25))?;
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
    unsafe fn area(&self, r: D2D_RECT_F, values: (&[f32], &[f32]), top: f32, hex: u32) -> Result<()> {
        let count = values.0.len() + values.1.len();
        if count < 2 {
            return Ok(());
        }
        let n = count as f32 - 1.0;
        let mut scratch = self.gfx.scratch.borrow_mut();
        let s = &mut *scratch;
        s.points.clear();
        for (i, v) in values.0.iter().chain(values.1.iter()).enumerate() {
            s.points.push(pt(r.left + i as f32 / n * (r.right - r.left), r.bottom - (v / top).clamp(0.0, 1.0) * (r.bottom - r.top)));
        }
        let pts = std::mem::take(&mut s.points);
        drop(scratch);
        let result = self.curve(r, &pts, hex);
        self.gfx.scratch.borrow_mut().points = pts;
        result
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
        let segments = {
            let mut scratch = self.gfx.scratch.borrow_mut();
            let s = &mut *scratch;
            s.h.clear();
            for i in 0..n - 1 {
                s.h.push((pts[i + 1].X - pts[i].X).max(1e-3));
            }
            s.d.clear();
            for i in 0..n - 1 {
                let h = s.h[i];
                s.d.push((pts[i + 1].Y - pts[i].Y) / h);
            }
            s.m.clear();
            s.m.resize(n, 0.0);
            s.m[0] = s.d[0];
            s.m[n - 1] = s.d[n - 2];
            for k in 1..n - 1 {
                let d = (s.d[k - 1], s.d[k]);
                if d.0 * d.1 > 0.0 {
                    let h = (s.h[k - 1], s.h[k]);
                    let (w1, w2) = (2.0 * h.1 + h.0, h.1 + 2.0 * h.0);
                    s.m[k] = (w1 + w2) / (w1 / d.0 + w2 / d.1);
                }
                // Opposite slopes (a peak or a dip) or a flat side: a flat tangent, so no overshoot.
            }
            s.segments.clear();
            for k in 0..n - 1 {
                let third = s.h[k] / 3.0;
                let (m, m_next) = (s.m[k], s.m[k + 1]);
                s.segments.push(D2D1_BEZIER_SEGMENT {
                    point1: pt(pts[k].X + third, pts[k].Y + m * third),
                    point2: pt(pts[k + 1].X - third, pts[k + 1].Y - m_next * third),
                    point3: pts[k + 1],
                });
            }
            std::mem::take(&mut s.segments)
        };
        let result = (|| -> Result<()> {
            let f = &self.gfx.factory;
            let fill = f.CreatePathGeometry()?;
            let sink = fill.Open()?;
            sink.BeginFigure(pt(pts[0].X, r.bottom), D2D1_FIGURE_BEGIN_FILLED);
            sink.AddLine(pts[0]);
            sink.AddBeziers(&segments);
            sink.AddLine(pt(pts[pts.len() - 1].X, r.bottom));
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            self.gfx.dc.FillGeometry(&fill, &self.fade(hex, r.top, r.bottom, 0.5)?, None);
            let line = f.CreatePathGeometry()?;
            let sink = line.Open()?;
            sink.BeginFigure(pts[0], D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddBeziers(&segments);
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            sink.Close()?;
            self.gfx.dc.DrawGeometry(&line, &self.brush(hex, 1.0)?, 1.75, None);
            Ok(())
        })();
        self.gfx.scratch.borrow_mut().segments = segments;
        result
    }
    /// A vertical gradient of `hex`: `alpha` at `top`, fading to almost nothing at `bottom`, for the
    /// fills under graph lines.
    unsafe fn fade(&self, hex: u32, top: f32, bottom: f32, alpha: f32) -> Result<ID2D1Brush> {
        let key = (hex, top.to_bits(), bottom.to_bits(), alpha.to_bits());
        if let Some(b) = self.gfx.fades.borrow().get(&key) {
            return Ok(b.clone());
        }
        let stops = [
            D2D1_GRADIENT_STOP { position: 0.0, color: rgb(hex, alpha) },
            D2D1_GRADIENT_STOP { position: 1.0, color: rgb(hex, alpha * 0.06) },
        ];
        let coll = self.gfx.dc.CreateGradientStopCollection(
            &stops,
            D2D1_COLOR_SPACE_SRGB,
            D2D1_COLOR_SPACE_SRGB,
            D2D1_BUFFER_PRECISION_8BPC_UNORM,
            D2D1_EXTEND_MODE_CLAMP,
            D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT,
        )?;
        let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: pt(0.0, top), endPoint: pt(0.0, bottom) };
        let brush: ID2D1Brush = self.gfx.dc.CreateLinearGradientBrush(&props, None, &coll)?.cast()?;
        let mut fades = self.gfx.fades.borrow_mut();
        if fades.len() >= 64 {
            fades.clear();
        }
        fades.insert(key, brush.clone());
        Ok(brush)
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
    /// Text on a filled bar, snapped to whole pixels so it renders as crisply as the rest. It keeps a
    /// dark outline so it reads on any fill, but a hard one: one pixel each way, all on whole pixels
    /// (the half-pixel drop of `text`'s shadow is what made bar labels look soft).
    unsafe fn label(&self, s: &str, format: &IDWriteTextFormat, x: f32, cy: f32, hex: u32) -> Result<f32> {
        let (layout, w) = self.layout(s, format)?;
        let (x, cy) = (x.round(), cy.round());
        let dc = &self.gfx.dc;
        let outline = &self.gfx.outline;
        outline.SetColor(&rgb(0x000000, 0.55));
        for (dx, dy) in [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0)] {
            dc.DrawTextLayout(pt(x + dx, cy - 20.0 + dy), &layout, outline, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        dc.DrawTextLayout(pt(x, cy - 20.0), &layout, &self.brush(hex, 1.0)?, D2D1_DRAW_TEXT_OPTIONS_NONE);
        Ok(x + w)
    }
    unsafe fn label_right(&self, s: &str, format: &IDWriteTextFormat, right: f32, cy: f32, hex: u32) -> Result<f32> {
        let x = right - self.width(s, format)?;
        self.label(s, format, x, cy, hex)?;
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
// Right edges of the four value columns in the rows, and the row graph area. The third holds the
// GPU's temperature or the game's share (CPU, VRAM, RAM), captioned "game" past it; the fourth the
// GPU's power.
const COLS: [f32; 4] = [118.0, 202.0, 266.0, 330.0];
const SPARK: (f32, f32) = (342.0, 406.0);

/// The Card frame graph's rect in panel coordinates.
fn card_graph_plot() -> D2D_RECT_F {
    rect(PAD + 10.0, 124.0, kasumi::config::PANEL_WIDTH - PAD - 10.0, 174.0)
}

/// The Card frame graph alone, in its own composition layer.
unsafe fn draw_card_graph(gfx: &Gfx, hist: &mut History, w: f32, h: f32, cfg: &Config) -> Result<()> {
    let p = Painter::new(gfx, cfg.opacity);
    let plot = rect(0.0, 0.0, w, h);
    gfx.dc.BeginDraw();
    gfx.dc.Clear(Some(&rgb(0, 0.0)));
    frame_graph(&p, plot, hist)?;
    gfx.dc.EndDraw(None, None)?;
    gfx.swapchain.Present(0, DXGI_PRESENT(0)).ok()?;
    Ok(())
}

unsafe fn draw(gfx: &Gfx, rec: &Record, hist: &mut History, w: f32, _h: f32, cfg: &Config) -> Result<bool> {
    let p = Painter::new(gfx, cfg.opacity);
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
    p.rounded(rect(0.0, 0.0, w, panel_h), PANEL_RADIUS, th().panel, cfg.opacity)?;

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
    p.rounded(sec, 10.0, th().section, 0.9 * cfg.opacity)?;
    match rec.s("status") {
        Some(status) => {
            p.text(status, &g.f_val, sec.left + 14.0, sec_top + sec_h / 2.0, th().dim)?;
        }
        None => {
            let fps = rec.s("fps").unwrap_or("0");
            // The numbers sit centred in the part above the graph.
            let mid = sec_top + if cfg.show_graph { 33.0 } else { sec_h / 2.0 };
            let right = p.text(fps, &g.f_big, sec.left + 12.0, mid, th().green)?;
            // Frame generation and the real frames, only while it runs, under the frame time.
            let fg_line = match (cfg.show_framegen, rec.s("real"), rec.f("ratio")) {
                (true, Some(real), Some(r)) if r > 1.05 => {
                    let kind = rec.s("fg_kind").unwrap_or("FG");
                    Some((kind.to_string(), real, frame_gen_color(&rec)))
                }
                _ => None,
            };
            if let Some(ms) = rec.f("pms").or(rec.f("ms")).map(|v| format!("{v:.1}")) {
                let ms = ms.as_str();
                let vw = p.width(ms, &g.f_val)?;
                let cy = if fg_line.is_some() { mid - 11.0 } else { mid };
                p.value_unit(ms, "ms", right + 16.0 + vw + 3.0 + p.width("ms", &g.f_val)?, cy, th().fg)?;
            }
            // The frame generation kind in the vendor's colour, then the real frame rate.
            if let Some((kind, real, color)) = fg_line {
                let x = p.text(&kind, &g.f_small, right + 16.0, mid + 11.0, color)?;
                let x = p.text(real, &g.f_small, x + 10.0, mid + 11.0, th().fg)?;
                p.text("real fps", &g.f_small, x + 4.0, mid + 11.0, th().dim)?;
            }
            // 1% and 0.1% lows on the right: the labels line up in one column and the values under
            // each other, so the two rows read as a table.
            if cfg.show_lows {
                // Special K's lows, the same figures as the frame pacing widget's.
                let ring = hist.lows(LOW_CUTOFFS);
                let avg = ring.avg_fps.or(rec.f("fps")).unwrap_or(0.0);
                let rows: Vec<(&str, String, f32, bool, f32)> = [("1%", ring.lows[0], mid - 11.0, true), ("0.1%", ring.lows[1], mid + 11.0, false)]
                    .into_iter()
                    .filter_map(|(label, low, cy, strict)| low.map(|low| (label, format!("{low:.0}"), low, strict, cy)))
                    .collect();
                let mut value_w = 0.0f32;
                let mut label_w = 0.0f32;
                for (label, v, ..) in &rows {
                    value_w = value_w.max(p.width(v, &g.f_val)?);
                    label_w = label_w.max(p.width(label, &g.f_unit)?);
                }
                for (label, v, low, strict, cy) in &rows {
                    let vw = p.width(v, &g.f_val)?;
                    p.text(v, &g.f_val, sec.right - 12.0 - vw, *cy, lows_color(*low, avg, *strict))?;
                    p.text(label, &g.f_unit, sec.right - 12.0 - value_w - 8.0 - label_w, *cy + 2.5, th().dim)?;
                }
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
        p.area(spark(cy), hist.gpu.as_slices(), 100.0, th().teal)?;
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
            p.value_unit(gp, "%", COLS[2], cy, th().dim)?;
            p.text("game", &g.f_small, COLS[2] + 6.0, cy + 2.0, th().comment)?;
        }
        p.area(spark(cy), hist.cpu.as_slices(), 100.0, th().orange)?;
        cy += 32.0;
    }

    // VRAM and RAM: used / total, the game's share where known, fill bar.
    for (show, label, color, used_key, total_key, game_key) in [
        (cfg.show_vram, "VRAM", th().blue, "vram_used", "vram_total", "vram_game"),
        (cfg.show_ram, "RAM", th().magenta, "ram_used", "ram_total", "ram_game"),
    ] {
        if !show {
            continue;
        }
        row(label, color, cy, false)?;
        let (used, total) = (rec.f(used_key), rec.f(total_key));
        if let (Some(used), Some(total)) = (used, total) {
            p.value_unit(&format!("{used:.1} / {total:.1}"), "GB", COLS[1], cy, th().fg)?;
            p.bar(rect(SPARK.0, cy - 3.0, SPARK.1, cy + 3.0), if total > 0.0 { used / total } else { 0.0 }, color)?;
        }
        if let Some(game) = rec.s(game_key) {
            p.value_unit(game, "GB", COLS[2] + 8.0, cy, th().dim)?;
            p.text("game", &g.f_small, COLS[2] + 14.0, cy + 2.0, th().comment)?;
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
                let color = if matches!(v, "balanced" | "frame cap" | "vsync") { th().green } else { th().orange };
                p.text(v, &g.f_small, w - PAD - vw, footer_cy, color)?;
            }
        }
    }

    dc.EndDraw(None, None)?;
    gfx.swapchain.Present(0, DXGI_PRESENT(0)).ok()?;
    Ok(false)
}

/// How long the Bar shows a hitch's frame time in red after it happens.
const HITCH_SHOW: f64 = 3_000.0 * TICKS_PER_MS;

impl History {
    /// Records frames newer than the last check that took over twice the typical frame time, and
    /// forgets hitches older than a minute.
    fn note_hitches(&mut self) {
        // Nothing new since the last look: the answer would be the same.
        if self.frames.back().is_none_or(|f| f.0 <= self.hitch_seen) {
            return;
        }
        let recent: Vec<f32> = self.frames.iter().rev().take(240).map(|f| f.1).collect();
        if recent.len() < 30 {
            return;
        }
        let median = typical_frame(&recent);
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

/// The typical frame time of `frames` (in either order): the median of each frame or its neighbour,
/// whichever is longer. Frame generation shows frames in short and long pairs; against a plain median
/// every long one of a pair would count as a hitch, and the overlay would flash red all the time.
fn typical_frame(frames: &[f32]) -> f32 {
    let mut pairs: Vec<f32> = frames.windows(2).map(|w| w[0].max(w[1])).collect();
    if pairs.is_empty() {
        return frames.first().copied().unwrap_or(0.0);
    }
    pairs.sort_by(f32::total_cmp);
    pairs[pairs.len() / 2]
}

/// Room on each side of the text inside a Bar badge.
const BADGE_PAD: f32 = 6.0;

/// The Bar's badge for the render API: Direct3D as DX and its version, the others by name.
fn api_short(api: &str) -> &str {
    match api {
        "Direct3D 12" => "DX12",
        "Direct3D 11" => "DX11",
        "Direct3D 10" => "DX10",
        "Direct3D 9" => "DX9",
        "Vulkan" => "Vulkan",
        "OpenGL" => "OpenGL",
        other => other,
    }
}

/// What frame generation is running, as its maker's name ("DLSS", "FSR", "XeSS", or "FG" when the
/// game loads no known library, as with driver-level generation), or None while no generated frames
/// show up.
fn frame_gen_label(rec: &Record) -> Option<String> {
    rec.f("ratio").filter(|r| *r > 1.05)?;
    rec.s("real")?;
    Some(rec.s("fg_kind").unwrap_or("FG").to_string())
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

/// A piece of a Bar group: text in the big or small font (with a tint behind it), or a badge.
#[derive(Clone)]
enum BarKind {
    /// `tint`: how strongly a tint shows behind it, 0 (none) to 1, so it can fade in and out.
    Text { big: bool, tint: f32 },
    /// Text in a tinted pill whose padding counts in its width: the API and frame generation.
    Badge,
    /// A label|value chip: the label (the piece's text) on a tinted half, the value on a quieter
    /// half, centred in at least `tail_min` px. `strength` (0 to 1) deepens both, for a limit or
    /// a hitch, so the chip says it without changing shape.
    Split { tail: String, tail_color: u32, strength: f32, tail_min: f32 },
}
#[derive(Clone)]
struct BarPiece {
    text: String,
    kind: BarKind,
    color: u32,
    gap: f32,
}

/// Height of a Bar chip.
const CHIP_H: f32 = 22.0;

/// A chip value split into its number and its unit ("6.4 ms" → "6.4", "ms"; "62%" → "62", "%"),
/// and the room between them: the unit is drawn dimmer, a little apart, rather than a full space.
fn split_unit(value: &str) -> (&str, &str, f32) {
    if let Some(n) = value.strip_suffix('%') {
        return (n, "%", 1.0);
    }
    match value.rsplit_once(' ') {
        Some((n, u)) if !u.is_empty() && u.chars().all(|c| c.is_ascii_alphabetic()) => (n, u, 3.0),
        _ => (value, "", 0.0),
    }
}

/// How long a chip takes to fade to its warning colour and back.
const BAR_WARN_FADE: Duration = Duration::from_millis(300);

/// `a` part way to `b` (0 to 1), channel by channel.
fn mix_rgb(a: u32, b: u32, t: f32) -> u32 {
    let ch = |c: u32, s: u32| ((c >> s) & 0xff) as f32;
    let m = |s: u32| ((ch(a, s) + (ch(b, s) - ch(a, s)) * t).round() as u32) << s;
    m(16) | m(8) | m(0)
}

/// How long a limit highlight takes to fade in or out.
const BAR_LIMIT_FADE: Duration = Duration::from_millis(220);

/// How long a Bar group's text stays narrower before the group narrows to it (a settings change
/// narrows it at once).
const BAR_SHRINK_AFTER: Duration = Duration::from_millis(1500);

/// How long a Bar group takes to grow in or shrink out.
const BAR_ANIM: Duration = Duration::from_millis(280);

/// How much of the Bar's surface is on the screen (96-dpi units): all of it, unless the work area is
/// narrower, as at a high scale on a small display.
fn bar_view_width(work: (i32, i32, i32, i32), scale: f32) -> f32 {
    let room = (work.2 - work.0) as f32 / scale - 2.0 * kasumi::config::PANEL_MARGIN;
    WIDTH.min(room).max(200.0)
}

/// The Bar style: one slim strip, its groups set apart by spacing. The fps is big; frame time is
/// bright; the GPU, CPU and memory are muted, so a warning colour stands out on them. Frame generation
/// shows left of the fps only while it runs, with the real fps in the same badge. A hitch shows its
/// frame time in red for a few seconds, and the part that limits the frame rate gets a tint on its
/// label.
/// Draws the Bar into the panel's surface, `anchor` (0 left, 1 right) of the way along its first `view_w` (96-dpi units).
/// Returns whether it is still animating.
unsafe fn draw_bar(gfx: &Gfx, rec: &Record, hist: &mut History, cfg: &Config, anchor: f32, view_w: f32) -> Result<bool> {
    let p = Painter::new(gfx, cfg.opacity);
    let g = gfx;
    let h = BAR_HEIGHT;
    // A notch has no visible edge against the screen, so its content sits a pixel away from it to
    // look centred.
    let cy = h / 2.0 + match (cfg.notched(), cfg.notch_bottom) {
        (true, false) => -1.0,
        (true, true) => 1.0,
        _ => 0.0,
    };
    let waiting = rec.s("status");
    let verdict = if cfg.show_verdict { rec.s("verdict") } else { None };
    hist.note_hitches();
    // The limit chips on GPU and CPU deepen and fade back, nothing moving.
    let now = Instant::now();
    let limit_dt = hist.bar_limit_at.map_or(1.0, |t| now.duration_since(t).as_secs_f32());
    hist.bar_limit_at = Some(now);
    let mut limit_anim = false;
    for (i, which) in ["GPU bound", "CPU bound"].into_iter().enumerate() {
        let target = if verdict == Some(which) { 1.0 } else { 0.0 };
        let step = limit_dt / BAR_LIMIT_FADE.as_secs_f32();
        let t = &mut hist.bar_limit[i];
        *t = if target > *t { (*t + step).min(1.0) } else { (*t - step).max(0.0) };
        limit_anim |= *t != target;
    }
    let limit = |i: usize| { let t = hist.bar_limit[i]; t * t * (3.0 - 2.0 * t) };
    // Frame times of 100 ms and more lose their decimal, so they fit the frame time's room.
    let ms_text = |ms: f32| if ms >= 99.95 { format!("{ms:.0}") } else { format!("{ms:.1}") };

    use crate::{BarKind as Kind, BarPiece as Piece};
    let piece = |text: &str, color: u32, gap: f32| Piece { text: text.into(), kind: Kind::Text { big: false, tint: 0.0 }, color, gap };
    let badge = |text: &str, color: u32| Piece { text: text.into(), kind: Kind::Badge, color, gap: 0.0 };
    let num = |v: Option<f32>, digits: usize| v.map_or(String::from("–"), |v| format!("{v:.digits$}"));
    let font = |big: bool| if big { &g.f_bar_big } else { &g.f_bar };
    // Hardware values are muted unless they need attention.
    let load = |pct: f32| if pct >= 95.0 { th().red } else { th().dim };
    // Every group is a label|value chip (see `BarKind::Split`), the frame time's value as wide as
    // "00.0 ms" so a hitch shows in it without the chip changing size.
    let frame_min = p.width("00.0 ms", font(false))?;
    let chip = |label: &str, value: String, color: u32, value_color: u32, strength: f32| Piece {
        text: label.into(),
        kind: Kind::Split { tail: value, tail_color: value_color, strength, tail_min: 0.0 },
        color,
        gap: 0.0,
    };
    // Memory: what the game uses, or the whole system by choice; red when the whole system is
    // nearly full.
    let mem = |label: &str, color: u32, used_key: &str, total_key: &str, game_key: &str, system: bool| {
        let (used, total) = (rec.f(used_key), rec.f(total_key));
        let game = rec.f(game_key).or(used);
        let pct = used.zip(total).filter(|&(_, t)| t > 0.0).map(|(u, t)| u / t * 100.0);
        let shown = if system { used } else { game };
        let text = format!("{} GB", num(shown, 1));
        vec![chip(label, text, color, pct.map_or(th().dim, load), 0.0)]
    };
    let mut groups: Vec<(Option<BarGroup>, Vec<Piece>)> = Vec::new();
    if let Some(status) = waiting {
        groups.push((None, vec![chip("FPS", "–".into(), th().comment, th().comment, 0.0)]));
        groups.push((None, vec![piece(status, th().comment, 0.0)]));
    } else {
        let ring = hist.lows(LOW_CUTOFFS);
        // What the lows are judged against. Under frame generation the presents come in pairs, a
        // generated frame right after each real one, so the slowest gaps are about one real frame
        // apart: judged against the generated rate they would always look bad.
        let fps_avg = match (frame_gen_label(&rec), rec.f("real")) {
            (Some(_), Some(real)) => real,
            _ => ring.avg_fps.or(rec.f("fps")).unwrap_or(0.0),
        };
        for group in cfg.bar_groups() {
            let pieces = match group {
                BarGroup::FrameGen => match frame_gen_label(&rec) {
                    Some(label) => match rec.f("real") {
                        Some(_) => vec![chip(&label, rec.s("fps").unwrap_or("0").into(), frame_gen_color(&rec), th().dim, 0.0)],
                        None => vec![badge(&label, frame_gen_color(&rec))],
                    },
                    None => continue,
                },
                BarGroup::Fps => {
                    // With the frame generation chip showing, the FPS is the frames the game renders (the
                    // real ones) and the chip has the displayed rate. Without it, the FPS is what is on screen.
                    let real = cfg.bar_groups().contains(&BarGroup::FrameGen).then(|| rec.f("real")).flatten();
                    let fps = match (frame_gen_label(&rec), real) {
                        (Some(_), Some(real)) => format!("{real:.0}"),
                        _ => rec.s("fps").unwrap_or("0").into(),
                    };
                    vec![chip("FPS", fps, th().green, th().fg, 0.0)]
                }
                BarGroup::Api => match rec.s("api") {
                    Some(api) => vec![badge(api_short(api), th().blue)],
                    None => continue,
                },
                BarGroup::Frame => {
                    let mut c = match hist.fresh_hitch().filter(|_| cfg.bar_frame_hitch) {
                        Some(ms) => chip("FT", format!("{} ms", ms_text(ms)), th().yellow, th().red, 0.0),
                        None => chip("FT", format!("{} ms", rec.f("pms").or(rec.f("ms")).map_or("–".into(), ms_text)), th().yellow, th().fg, 0.0),
                    };
                    if let Kind::Split { tail_min, .. } = &mut c.kind {
                        *tail_min = frame_min;
                    }
                    vec![c]
                }
                BarGroup::Lows => {
                    let (one, tenth) = (ring.lows[0], ring.lows[1]);
                    // Tinted by the slower of the two, which says more about stutter.
                    let color = tenth.map_or(th().fg, |l| lows_color(l, fps_avg, false));
                    vec![chip("LOW", format!("{} / {}", num(one, 0), num(tenth, 0)), th().yellow, color, 0.0)]
                }
                // The part that limits the frame rate: its chip deepens.
                BarGroup::Gpu => {
                    let u = rec.f("gpu_util");
                    vec![chip("GPU", format!("{}%", num(u, 0)), th().teal, u.map_or(th().comment, load), limit(0))]
                }
                BarGroup::Cpu => {
                    let u = rec.f("cpu_pct");
                    vec![chip("CPU", format!("{}%", num(u, 0)), th().orange, u.map_or(th().comment, load), limit(1))]
                }
                BarGroup::Vram => mem("VRAM", th().blue, "vram_used", "vram_total", "vram_game", cfg.bar_vram_system),
                BarGroup::Ram => mem("RAM", th().magenta, "ram_used", "ram_total", "ram_game", cfg.bar_ram_system),
                BarGroup::Latency => {
                    let total = match (rec.f("lat"), rec.f("to_screen")) {
                        (Some(l), ts) => Some(l + ts.unwrap_or(0.0)),
                        (None, ts) => ts,
                    };
                    vec![chip("LAT", format!("{} ms", num(total, 0)), th().accent, th().dim, 0.0)]
                }
            };
            groups.push((Some(group), pieces));
        }
    }

    // Values are white. A warning (a hitch, 95% load, memory nearly full, lows far under the
    // average) is the value colour asked for above: the number fades to it and back. The chip
    // keeps its colours, which only a limit lights up.
    let warn_step = limit_dt / BAR_WARN_FADE.as_secs_f32();
    let mut warn_anim = false;
    for (group, pieces) in groups.iter_mut() {
        let Some(group) = *group else { continue };
        for (i, pc) in pieces.iter_mut().enumerate() {
            let Kind::Split { tail_color, .. } = &mut pc.kind else { continue };
            let warn = [th().red, th().yellow].contains(tail_color).then_some(*tail_color);
            *tail_color = th().fg;
            let k = match hist.bar_warn.iter().position(|e| e.0 == group && e.1 == i) {
                Some(k) => k,
                None => {
                    hist.bar_warn.push((group, i, 0.0, th().red));
                    hist.bar_warn.len() - 1
                }
            };
            let e = &mut hist.bar_warn[k];
            if let Some(c) = warn {
                e.3 = c;
            }
            e.2 = if warn.is_some() { (e.2 + warn_step).min(1.0) } else { (e.2 - warn_step).max(0.0) };
            warn_anim |= e.2 != if warn.is_some() { 1.0 } else { 0.0 };
            let t = e.2 * e.2 * (3.0 - 2.0 * e.2);
            *tail_color = mix_rgb(th().fg, e.3, t);
        }
    }

    // Measure each piece.
    let value_w = |v: &str| -> Result<f32> {
        let (n, u, gap) = split_unit(v);
        Ok(p.width(n, font(false))? + if u.is_empty() { 0.0 } else { gap + p.width(u, font(false))? })
    };
    let piece_w = |pc: &Piece| -> Result<f32> {
        Ok(match pc.kind {
            Kind::Text { big, .. } => p.width(&pc.text, font(big))?,
            Kind::Badge => p.width(&pc.text, font(false))? + 2.0 * BADGE_PAD,
            Kind::Split { ref tail, tail_min, .. } => p.width(&pc.text, font(false))? + value_w(tail)?.max(tail_min) + 4.0 * BADGE_PAD,
        })
    };
    let game = if waiting.is_some() { String::new() } else { rec.s("name").unwrap_or("").to_string() };
    if hist.bar_fit.0 != game {
        hist.bar_fit = (game, Vec::new());
        hist.bar_anim.clear();
    }
    let setup = (cfg.bar_groups(), cfg.bar_vram_system, cfg.bar_ram_system, cfg.bar_frame_hitch);
    let resettled = hist.bar_setup != setup;
    hist.bar_setup = setup;
    let dt = hist.bar_anim_at.map_or(1.0, |t| now.duration_since(t).as_secs_f32());
    hist.bar_anim_at = Some(now);
    // Each group fits its text, easing to it both ways: it heads wider at once, and narrower once
    // its text has stayed narrower a moment, so the gaps stay even without the Bar wobbling as
    // digits come and go. Returns (its text's width, the group's width).
    // Widening is quick, so text never sits over the gap for long; narrowing is gentle.
    let (grow_k, shrink_k) = ((dt * 20.0).min(1.0), (dt * 8.0).min(1.0));
    let mut fit_anim = false;
    let mut fit = |group: Option<BarGroup>, pieces: &[Piece]| -> Result<(f32, f32)> {
        let mut w = 0.0;
        for pc in pieces {
            w += pc.gap + piece_w(pc)?;
        }
        let text = w;
        if let Some(group) = group {
            match hist.bar_fit.1.iter_mut().find(|f| f.0 == group) {
                Some((_, target, width, narrower)) => {
                    if w >= *target - 0.5 {
                        *target = w;
                        *narrower = None;
                    } else if resettled || narrower.get_or_insert(now).elapsed() >= BAR_SHRINK_AFTER {
                        *target = w;
                        *narrower = None;
                    }
                    let k = if *target > *width { grow_k } else { shrink_k };
                    *width += (*target - *width) * k;
                    if (*target - *width).abs() < 0.25 {
                        *width = *target;
                    } else {
                        fit_anim = true;
                    }
                    w = *width;
                }
                None => hist.bar_fit.1.push((group, w, w, None)),
            }
        }
        Ok((text, w))
    };

    // Groups that come and go (frame generation, say) grow in and shrink out: each has a progress
    // from 0 (gone) to 1 (fully in). While a game runs the groups it shows from the start are simply
    // there; the ones gone keep their last text to shrink away with.
    let step = dt / BAR_ANIM.as_secs_f32();
    // (progress, pieces, width, where the text starts in it)
    let mut shown: Vec<(f32, Vec<Piece>, f32, f32)> = Vec::new();
    if waiting.is_some() {
        for (group, pieces) in groups {
            let (_, w) = fit(group, &pieces)?;
            shown.push((1.0, pieces, w, 0.0));
        }
    } else {
        let fresh = hist.bar_anim.is_empty();
        let mut next: Vec<(BarGroup, f32, Vec<Piece>)> = Vec::new();
        let mut groups = groups;
        for g in cfg.bar_order() {
            let before = hist.bar_anim.iter().position(|(a, _, _)| *a == g).map(|i| hist.bar_anim.swap_remove(i));
            if let Some(i) = groups.iter().position(|(a, _)| *a == Some(g)) {
                let (_, pieces) = groups.remove(i);
                let progress = if fresh { 1.0 } else { before.map_or(0.0, |b| b.1) + step };
                next.push((g, progress.min(1.0), pieces));
            } else if let Some((_, progress, pieces)) = before {
                if progress - step > 0.0 {
                    next.push((g, progress - step, pieces));
                }
            }
        }
        for (g, progress, pieces) in &next {
            let (_, w) = fit(Some(*g), pieces)?;
            let indent = 0.0;
            shown.push((*progress, pieces.clone(), w, indent));
        }
        hist.bar_anim = next;
    }
    let groups_anim = hist.bar_anim.iter().any(|(_, progress, _)| *progress < 1.0);
    let ease = |t: f32| 1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3);
    // Whole pixels, so the right edge and its rounded corners are as crisp as the left ones.
    let inner: f32 = shown.iter().map(|(t, _, w, _)| ease(*t) * (w + BAR_SEP)).sum::<f32>() - BAR_SEP;
    let w = (inner.max(0.0) + 2.0 * BAR_PAD).round();
    // The surface is the widest Bar's width and never moves: the Bar sits in it where its spot puts
    // it, so its width can change every frame without moving the window.
    let left = (anchor.clamp(0.0, 1.0) * (view_w - w).max(0.0)).round();

    gfx.dc.BeginDraw();
    gfx.dc.Clear(Some(&rgb(0, 0.0)));
    // A notch is stuck to its edge: the corners there are pushed off the surface, so only the
    // other two show as round.
    let (top, bottom) = match (cfg.notched(), cfg.notch_bottom) {
        (true, false) => (-BAR_RADIUS, h),
        (true, true) => (0.0, h + BAR_RADIUS),
        _ => (0.0, h),
    };
    // Corners that run parallel to the chips inside.
    p.rounded(rect(left, top, left + w, bottom), BAR_RADIUS, th().panel, cfg.opacity)?;
    let mut x = left + BAR_PAD;
    for (t, pieces, gw, indent) in &shown {
        let k = ease(*t);
        let room = k * gw;
        // Growing in: the group fades and scales up from the middle of the room it has so far.
        let animating = k < 0.999;
        if animating {
            let s = 0.55 + 0.45 * k;
            let (mx, my) = (x + room / 2.0, cy);
            gfx.dc.SetTransform(&windows_numerics::Matrix3x2 { M11: s, M12: 0.0, M21: 0.0, M22: s, M31: mx * (1.0 - s), M32: my * (1.0 - s) });
            gfx.dc.PushLayer(
                &D2D1_LAYER_PARAMETERS1 {
                    contentBounds: rect(-1e6, -1e6, 1e6, 1e6),
                    maskTransform: windows_numerics::Matrix3x2::identity(),
                    opacity: k,
                    layerOptions: D2D1_LAYER_OPTIONS1_NONE,
                    ..Default::default()
                },
                None,
            );
        }
        // Whole pixels: text that slides by fractions of a pixel shimmers as it moves.
        let mut px = (if animating { x + room / 2.0 - gw / 2.0 } else { x } + indent).round();
        for pc in pieces {
            px += pc.gap;
            match pc.kind {
                Kind::Text { big, tint } => {
                    if tint > 0.01 {
                        let lw = p.width(&pc.text, font(big))?;
                        p.rounded(rect(px - 4.0, cy - 9.0, px + lw + 4.0, cy + 9.0), 4.0, pc.color, 0.22 * tint)?;
                    }
                    // Maple Mono's digits are centred on the line, so every size shares the bar's middle.
                    px = p.text(&pc.text, font(big), px, cy, pc.color)?;
                }
                Kind::Badge => {
                    let lw = p.width(&pc.text, font(false))?;
                    p.rounded(rect(px, cy - CHIP_H / 2.0, px + lw + 2.0 * BADGE_PAD, cy + CHIP_H / 2.0), 4.0, pc.color, 0.22)?;
                    px = p.text(&pc.text, font(false), px + BADGE_PAD, cy, pc.color)? + BADGE_PAD;
                }
                Kind::Split { ref tail, tail_color, strength, tail_min } => {
                    let lw = p.width(&pc.text, font(false))? + 2.0 * BADGE_PAD;
                    let text_w = value_w(tail)?;
                    let tw = text_w.max(tail_min) + 2.0 * BADGE_PAD;
                    let pill = rect(px, cy - CHIP_H / 2.0, px + lw + tw, cy + CHIP_H / 2.0);
                    // The value half, then the label half on top of it to its stronger tint.
                    // A limit fills the value half to the label half's tint: one block, nothing else changes.
                    let (label_a, value_a) = (0.32, 0.16 + 0.16 * strength);
                    p.rounded(pill, 4.0, pc.color, value_a)?;
                    gfx.dc.PushAxisAlignedClip(&rect(px, pill.top, px + lw, pill.bottom), D2D1_ANTIALIAS_MODE_ALIASED);
                    p.rounded(pill, 4.0, pc.color, 1.0 - (1.0 - label_a) / (1.0 - value_a))?;
                    gfx.dc.PopAxisAlignedClip();
                    p.text(&pc.text, font(false), px + BADGE_PAD, cy, pc.color)?;
                    // Centred in its half, which can be wider than it (the frame time keeps room for "00.0 ms").
                    let (n, u, gap) = split_unit(tail);
                    let vx = px + lw + (tw - text_w) / 2.0;
                    p.text(n, font(false), vx, cy, tail_color)?;
                    if !u.is_empty() {
                        // The unit a step quieter than its number, in the number's colour.
                        p.text(u, font(false), vx + p.width(n, font(false))? + gap, cy, mix_rgb(tail_color, th().panel, 0.25))?;
                    }
                    px += lw + tw;
                }
            }
        }
        if animating {
            gfx.dc.PopLayer();
            gfx.dc.SetTransform(&windows_numerics::Matrix3x2::identity());
        }
        x += k * (gw + BAR_SEP);
    }
    gfx.dc.EndDraw(None, None)?;
    gfx.swapchain.Present(0, DXGI_PRESENT(0)).ok()?;
    Ok(limit_anim || warn_anim || fit_anim || groups_anim)
}

/// Groups frames into fixed time slices (by `slice`) and keeps each slice's longest frame, in time order.
fn slice_maxima(frames: impl Iterator<Item = (i64, f32)>, slice: f64, out: &mut Vec<(i64, f32)>) {
    out.clear();
    for (t, ms) in frames {
        let key = (t as f64 / slice).floor() as i64;
        match out.last_mut() {
            Some((k, max)) if *k == key => *max = max.max(ms),
            _ => out.push((key, ms)),
        }
    }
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
    let mut scratch = p.gfx.scratch.borrow_mut();
    let s = &mut *scratch;
    slice_maxima(
        hist.frames.iter().copied().filter(|&(t, _)| (t as f64) > view_start - 2.0 * slice),
        slice,
        &mut s.slice_max,
    );
    if s.slice_max.len() < 2 {
        return Ok(());
    }
    s.visible.clear();
    for idx in 0..s.slice_max.len() {
        let (i, v) = s.slice_max[idx];
        let center = (i as f64 + 0.5) * slice;
        if center >= view_start && center <= view_end {
            s.visible.push(v);
        }
    }
    let avg = if s.visible.is_empty() { 0.0 } else { s.visible.iter().sum::<f32>() / s.visible.len() as f32 };
    // Scale from the typical (median) frame time only, so a spike does not squash the rest of the graph;
    // spikes taller than the scale run into the top edge, as in RTSS. The lows show how bad they were.
    s.sorted.clear();
    s.sorted.extend_from_slice(&s.visible);
    s.sorted.sort_by(|a, b| a.total_cmp(b));
    let median = s.sorted.get(s.sorted.len() / 2).copied().unwrap_or(avg);
    let top = hist.ease_top((median * 2.2).max(4.0));
    let y = |v: f32| r.bottom - (v / top).clamp(0.0, 1.0) * (r.bottom - r.top);
    s.points.clear();
    for idx in 0..s.slice_max.len() {
        let (i, v) = s.slice_max[idx];
        s.points.push(pt(r.left + (((i as f64 + 0.5) * slice - view_start) / GRAPH_SPAN * width) as f32, y(v)));
    }
    let pts = std::mem::take(&mut s.points);
    let marks = std::mem::take(&mut s.slice_max);
    drop(scratch);
    // Points just outside the view keep the curve continuous at the edges; the clip hides them.
    p.gfx.dc.PushAxisAlignedClip(&r, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
    let mut result = p.curve(r, &pts, th().blue);
    // Hitches: a frame over twice the typical time gets a red mark where it peaks (at the top edge
    // when it runs past the scale).
    if result.is_ok() {
        for (pt, (_, v)) in pts.iter().zip(&marks) {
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
    let mut scratch = p.gfx.scratch.borrow_mut();
    scratch.points = pts;
    scratch.slice_max = marks;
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

/// A colour on the theme's scale from good (green) to bad (red), 0 to 1.
fn heat(t: f32) -> u32 {
    kasumi::theme::heat(th(), t)
}

/// The refresh rate of the display the game is on (`area` is the game's window rectangle, as the
/// collector reports it), or the primary display when that isn't known. Read at most every 2 s.
fn refresh_hz(area: Option<(i32, i32, i32, i32)>) -> f32 {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{
        EnumDisplaySettingsW, GetMonitorInfoW, MonitorFromPoint, DEVMODEW, ENUM_CURRENT_SETTINGS, MONITORINFO, MONITORINFOEXW,
        MONITOR_DEFAULTTOPRIMARY,
    };
    type Cached = Option<(Instant, Option<(i32, i32, i32, i32)>, f32)>;
    thread_local! {
        static CACHE: std::cell::Cell<Cached> = const { std::cell::Cell::new(None) };
    }
    CACHE.with(|c| {
        if let Some((_, _, hz)) = c.get().filter(|(t, a, _)| t.elapsed() < Duration::from_secs(2) && *a == area) {
            return hz;
        }
        let hz = unsafe {
            // The device name of the monitor under the middle of the game's window.
            let device = area.and_then(|(l, t, r, b)| {
                let mut info = MONITORINFOEXW::default();
                info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
                let monitor = MonitorFromPoint(POINT { x: (l + r) / 2, y: (t + b) / 2 }, MONITOR_DEFAULTTOPRIMARY);
                GetMonitorInfoW(monitor, &mut info as *mut MONITORINFOEXW as *mut MONITORINFO).as_bool().then_some(info.szDevice)
            });
            let name = device.as_ref().map_or(windows::core::PCWSTR::null(), |d| windows::core::PCWSTR(d.as_ptr()));
            let mut dm = DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, ..Default::default() };
            if EnumDisplaySettingsW(name, ENUM_CURRENT_SETTINGS, &mut dm).as_bool() && dm.dmDisplayFrequency > 1 {
                dm.dmDisplayFrequency as f32
            } else {
                60.0
            }
        };
        c.set(Some((Instant::now(), area, hz)));
        hz
    })
}

/// The area between a line and `bottom`, filled with a colour.
unsafe fn fill_under(p: &Painter, pts: &[Vector2], bottom: f32, hex: u32, alpha: f32) -> Result<()> {
    if pts.len() < 2 {
        return Ok(());
    }
    let geo = p.gfx.factory.CreatePathGeometry()?;
    let sink = geo.Open()?;
    sink.BeginFigure(pt(pts[0].X, bottom), D2D1_FIGURE_BEGIN_FILLED);
    sink.AddLines(pts);
    sink.AddLine(pt(pts[pts.len() - 1].X, bottom));
    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
    sink.Close()?;
    let top = pts.iter().map(|v| v.Y).fold(bottom, f32::min);
    p.gfx.dc.FillGeometry(&geo, &p.fade(hex, top, bottom, alpha)?, None);
    Ok(())
}


/// A horizontal gridline across `x0..x1` at `y`.
unsafe fn gridline(p: &Painter, x0: f32, x1: f32, y: f32, alpha: f32) -> Result<()> {
    p.gfx.dc.DrawLine(pt(x0, y), pt(x1, y), &p.brush(th().divider, alpha)?, 1.0, None);
    Ok(())
}

/// A caption and its value, `value` in `color`, with a unit after it. Returns the right edge.
unsafe fn labelled(p: &Painter, x: f32, cy: f32, label: &str, value: &str, unit: &str, color: u32) -> Result<f32> {
    let g = p.gfx;
    let x = p.text(label, &g.f_text, x, cy, th().dim)?;
    let x = p.text(value, &g.f_text, x + 8.0, cy, color)?;
    if unit.is_empty() { Ok(x) } else { p.text(unit, &g.f_unit, x + 4.0, cy + 0.5, th().dim) }
}

/// Like `labelled`, but ending at `right`. Returns the left edge.
unsafe fn labelled_right(p: &Painter, right: f32, cy: f32, label: &str, value: &str, unit: &str, color: u32) -> Result<f32> {
    let g = p.gfx;
    let x = if unit.is_empty() { right } else { p.text_right(unit, &g.f_unit, right, cy + 0.5, th().dim)? - 4.0 };
    let x = p.text_right(value, &g.f_text, x, cy, color)?;
    p.text_right(label, &g.f_text, x - 8.0, cy, th().dim)
}

/// A name on the left of a column cell and its value on the right, `cw` wide, with a unit.
unsafe fn cell(p: &Painter, x0: f32, cw: f32, cy: f32, name: &str, name_color: u32, value: &str, unit: &str, color: u32) -> Result<()> {
    let g = p.gfx;
    p.text(name, &g.f_text, x0, cy, name_color)?;
    let x = p.text_right(unit, &g.f_unit, x0 + cw - 10.0, cy + 0.5, th().dim)?;
    p.text_right(value, &g.f_text, x - 4.0, cy, color)?;
    Ok(())
}

/// Frame pacing, laid out like Special K's widget and measured the same way: the last 120 frames as a
/// line against a scale of twice the target frame time (green when steady, red when the spread
/// reaches twice the target), GPU and CPU gauges, the average frame time against its target, the
/// variation (largest minus smallest frame time, and in frames), the lows as bars against the
/// average, and the presentation figures.
/// The pacing graph's panel in widget coordinates.
fn pacing_panel(w: f32) -> D2D_RECT_F {
    rect(PAD, 168.0, w - PAD - 88.0 - 8.0, 282.0)
}

/// The pacing graph's plot rect in widget coordinates.
fn pacing_plot(w: f32) -> D2D_RECT_F {
    let panel = pacing_panel(w);
    rect(panel.left + 44.0, panel.top + 10.0, panel.right - 10.0, panel.bottom - 10.0)
}

/// The pacing graph's vertical scale: twice the target frame time.
fn pacing_top(rec: &Record, game_mon: Option<(i32, i32, i32, i32)>) -> f32 {
    let target = match rec.f("cap").filter(|c| *c > 0.0) {
        Some(cap) => 1000.0 / cap,
        None => 1000.0 / refresh_hz(game_mon),
    };
    2.0 * target
}

/// The pacing widget's scrolling plot alone, in its own composition layer (transparent elsewhere).
unsafe fn draw_pacing_graph(gfx: &Gfx, rec: &Record, hist: &mut History, w: f32, h: f32, cfg: &Config, game_mon: Option<(i32, i32, i32, i32)>) -> Result<()> {
    let p = Painter::new(gfx, cfg.opacity);
    let plot = rect(0.0, 0.0, w, h);
    gfx.dc.BeginDraw();
    gfx.dc.Clear(Some(&rgb(0, 0.0)));
    let count = hist.pframes.len().min(120);
    if count >= 2 {
        let start = hist.pframes.len() - count;
        let (mut lo, mut hi) = (f32::MAX, 0.0f32);
        for &(_, v) in hist.pframes.range(start..) {
            lo = lo.min(v);
            hi = hi.max(v);
        }
        let top = pacing_top(rec, game_mon);
        let edge = now_ticks() - hist.lag as i64;
        let color = heat((hi - lo) / top);
        let pts = {
            let mut scratch = gfx.scratch.borrow_mut();
            let pts = &mut scratch.points;
            frame_points(&hist.pframes, edge, plot, pts);
            for point in pts.iter_mut() {
                point.Y = plot.bottom - (point.Y / top).clamp(0.0, 1.0) * (plot.bottom - plot.top);
            }
            std::mem::take(pts)
        };
        let drawn = fill_under(&p, &pts, plot.bottom, color, 0.45).and_then(|_| p.polyline(&pts, color, 1.0, 2.0));
        gfx.scratch.borrow_mut().points = pts;
        drawn?;
    }
    gfx.dc.EndDraw(None, None)?;
    gfx.swapchain.Present(0, DXGI_PRESENT(0)).ok()?;
    Ok(())
}

unsafe fn draw_pacing(gfx: &Gfx, rec: &Record, hist: &mut History, w: f32, h: f32, cfg: &Config, game_mon: Option<(i32, i32, i32, i32)>) -> Result<bool> {
    let p = Painter::new(gfx, cfg.opacity);
    let g = gfx;
    gfx.dc.BeginDraw();
    gfx.dc.Clear(Some(&rgb(0, 0.0)));
    let shown = widget_frame(&p, &rec, "Frame pacing", None, w, h, cfg)?;
    // Title row, right to left as Special K's status line: the present latency (present call to on
    // screen), how frames reach the screen (orange when DWM composes them) and the API, spaced apart.
    if shown && let Some(mode) = rec.s("mode") {
        let mut x = w - PAD;
        if let Some(t) = rec.f("to_screen") {
            x = labelled_right(&p, x, 22.0, "Present", &format!("{t:.2}"), "ms", th().fg)? - 16.0;
        }
        x = p.text_right(mode, &g.f_text, x, 22.0, if rec.s("mode_ok") == Some("1") { th().dim } else { th().orange })? - 16.0;
        if let Some(api) = rec.s("api") {
            p.text_right(api, &g.f_text, x, 22.0, th().fg)?;
        }
    }
    if shown {
        // The last 120 frames: their average, spread and the target they are held against.
        let count = hist.pframes.len().min(120);
        let start = hist.pframes.len() - count;
        let (mut sum, mut lo, mut hi) = (0.0f32, f32::MAX, 0.0f32);
        for &(_, v) in hist.pframes.range(start..) {
            sum += v;
            lo = lo.min(v);
            hi = hi.max(v);
        }
        let avg_ms = if count == 0 { 0.0 } else { sum / count as f32 };
        let target = match rec.f("cap").filter(|c| *c > 0.0) {
            Some(cap) => 1000.0 / cap,
            None => 1000.0 / refresh_hz(game_mon),
        };
        let spread = if count == 0 { 0.0 } else { hi - lo };
        let top = pacing_top(rec, game_mon);

        // Special K's order: how long the numbers cover and the lows, the averages and latency, then
        // the graph with the gauges, and the variation under it.
        let pct = LOW_CUTOFFS;
        let ring = hist.lows(pct);
        let avg = ring.avg_fps.or(rec.f("fps")).unwrap_or(0.0);
        let secs = ring.span_secs;
        let span = if secs > 3600.0 {
            format!("{:.3} hours", secs / 3600.0)
        } else if secs > 60.0 {
            format!("{:.2} minutes", secs / 60.0)
        } else {
            format!("{secs:.1} seconds")
        };
        p.text(&span, &g.f_text, PAD, 64.0, th().fg)?;
        labelled(&p, PAD, 92.0, "Average FPS:", &format!("{avg:.1}"), "", th().fg)?;
        for (i, cy) in [64.0f32, 92.0].into_iter().enumerate() {
            let label = format!("{}% Low FPS", pct[i]);
            // The bars start clear of the longest text on their left ("Average FPS: 143.0").
            let r = rect(PAD + 170.0, cy - 11.0, w - PAD, cy + 11.0);
            p.rounded(r, 5.0, th().divider, 0.8)?;
            if let Some(low) = ring.lows[i] {
                let ratio = if avg > 0.0 { (low / avg).clamp(0.0, 1.0) } else { 0.0 };
                p.rounded(rect(r.left, r.top, r.left + ratio * (r.right - r.left), r.bottom), 5.0, heat(1.0 - ratio), 0.75)?;
                p.label(&label, &g.f_text, r.left + 9.0, cy, th().fg)?;
                p.label_right(&format!("{low:.2}"), &g.f_text, r.right - 9.0, cy, th().fg)?;
            } else {
                p.label(&label, &g.f_text, r.left + 9.0, cy, th().dim)?;
            }
        }

        // Average frame time against its target, then the render latency and presentation figures.
        let rel = if top > 0.0 { spread / top } else { 0.0 };
        let frames = if avg_ms > 0.0 { spread / avg_ms } else { 0.0 };
        let fps = if avg_ms > 0.0 { 1000.0 / avg_ms } else { 0.0 };
        let x = labelled(&p, PAD, 122.0, "Average frame time:", &format!("{avg_ms:.3}"), "ms", th().fg)?;
        p.text(&format!("target {target:.3}"), &g.f_unit, x + 12.0, 122.5, th().comment)?;
        let to_screen = rec.f("to_screen");
        if let Some(total) = match (rec.f("lat"), to_screen) {
            (Some(lat), ts) => Some(lat + ts.unwrap_or(0.0)),
            (None, ts) => ts,
        } {
            labelled(&p, PAD, 144.0, "Render latency:", &format!("{total:.1}"), "ms", th().fg)?;
        }
        // Dropped frames and the animation error on the right of the same row, which is otherwise
        // empty, so they never run into the figures on the row under the graph.
        let mut right = w - PAD;
        if let Some(d) = rec.f("dropped").filter(|d| *d > 0.0) {
            right = labelled_right(&p, right, 144.0, "Dropped:", &format!("{d:.0}"), "/s", th().orange)? - 16.0;
        }
        if let Some(a) = rec.f("anim") {
            labelled_right(&p, right, 144.0, "Anim error:", &format!("{a:.2}"), "ms", th().fg)?;
        }

        // Frame-time graph in its own panel, the target and twice the target marked on the left.
        let panel = pacing_panel(w);
        let plot = pacing_plot(w);
        p.rounded(panel, 6.0, th().section, 0.7 * cfg.opacity)?;
        let y = |v: f32| plot.bottom - (v / top).clamp(0.0, 1.0) * (plot.bottom - plot.top);
        for (v, label) in [(0.0, "0".to_string()), (target, format!("{target:.1}")), (top, format!("{top:.1}"))] {
            gridline(&p, plot.left, plot.right, y(v), if v == target { 0.9 } else { 0.5 })?;
            p.text_right(&label, &g.f_unit, plot.left - 8.0, y(v), if v == target { th().dim } else { th().comment })?;
        }
        // GPU and CPU load: bars that fill from the bottom, the value above and the name below. The GPU
        // bar is hidden while its load reads 0, as Special K's is.
        for (i, (label, key)) in [("GPU", "gpu_util"), ("CPU", "cpu_pct")].into_iter().enumerate() {
            let load = rec.f(key);
            if key == "gpu_util" && load.is_none_or(|l| l <= 0.0) {
                continue;
            }
            let cx = panel.right + 8.0 + 22.0 + i as f32 * 44.0;
            let col = rect(cx - 7.0, panel.top + 24.0, cx + 7.0, panel.bottom - 24.0);
            let s = load.map_or("-".to_string(), |l| format!("{l:.0}%"));
            let sw = p.width(&s, &g.f_text)?;
            p.text(&s, &g.f_text, cx - sw / 2.0, panel.top + 11.0, th().fg)?;
            p.rounded(col, 4.0, th().divider, 0.8)?;
            if let Some(load) = load {
                let frac = (load / 100.0).clamp(0.0, 1.0);
                p.rounded(rect(col.left, col.bottom - frac * (col.bottom - col.top), col.right, col.bottom), 4.0, heat(load / 100.0), 1.0)?;
            }
            let lw = p.width(label, &g.f_text)?;
            p.text(label, &g.f_text, cx - lw / 2.0, panel.bottom - 11.0, th().dim)?;
        }
        // The variation under the graph, with the fps and the spread in frames.
        labelled(&p, PAD, 304.0, "Variation:", &format!("{spread:.3}"), "ms", heat(rel))?;
        let r = p.text_right(&format!("± {frames:.1} frames"), &g.f_unit, w - PAD, 304.5, th().comment)?;
        let r = p.text_right("FPS", &g.f_unit, r - 10.0, 304.5, th().dim)?;
        p.text_right(&format!("{fps:.1}"), &g.f_text, r - 5.0, 304.0, th().fg)?;
    }
    gfx.dc.EndDraw(None, None)?;
    gfx.swapchain.Present(0, DXGI_PRESENT(0)).ok()?;
    Ok(false)
}

/// The GPU's and the CPU's colours, the same in every widget (the stats panel's GPU and CPU rows).
fn gpu_color() -> u32 {
    th().teal
}
fn cpu_color() -> u32 {
    th().orange
}

/// The stages of a frame, each in its own colour of the theme: (label, colour). Present has no line
/// in the graph (it is a short span), only its number and its part of the latency bar.
fn stage_colors() -> [(&'static str, u32); 4] {
    [("Simulation", th().blue), ("Render submit", th().magenta), ("Present", th().green), ("Scanout", th().yellow)]
}

/// The parts of a frame in the latency graph: label, colour, series, line opacity.
fn span_series() -> [(&'static str, u32, usize, f32); 5] {
    let s = stage_colors();
    [
        (s[0].0, s[0].1, LAT_SIM, 0.9),
        (s[1].0, s[1].1, LAT_SUBMIT, 0.9),
        (s[3].0, s[3].1, LAT_SCAN, 0.9),
        ("GPU busy", gpu_color(), LAT_GPU, 0.95),
        ("CPU busy", cpu_color(), LAT_CPU, 0.95),
    ]
}

/// One point per frame, as RTSS draws its graphs: the newest `GRAPH_STEP`-px-apart frames that have
/// already reached `edge` (100 ns units), the newest at the right edge of `plot`. Frames come in about
/// 30 times a second in batches; revealing each one when the clock passes its time, and scrolling by
/// whole frames, moves the line one step per frame instead of a batch at a time. X is in pixels, Y is
/// still the value.
fn frame_points(points: &VecDeque<(i64, f32)>, edge: i64, plot: D2D_RECT_F, out: &mut Vec<Vector2>) {
    out.clear();
    let n = (((plot.right - plot.left) / GRAPH_STEP) as usize + 1).max(2);
    let shown = points.iter().rposition(|p| p.0 <= edge).map_or(0, |i| i + 1);
    let first = shown.saturating_sub(n);
    for (k, p) in points.range(first..shown).enumerate() {
        out.push(pt(plot.right - (shown - first - 1 - k) as f32 * GRAPH_STEP, p.1));
    }
}

/// A name and a value in a coloured chip, for the latency widget's header. Returns its right edge.
unsafe fn chip(p: &Painter, x: f32, cy: f32, name: &str, value: Option<String>, color: u32) -> Result<f32> {
    let g = p.gfx;
    let nw = p.width(name, &g.f_text)?;
    let vw = match &value {
        Some(v) => p.width(v, &g.f_text)? + 16.0,
        None => 0.0,
    };
    let right = x + nw + 16.0 + vw;
    p.rounded(rect(x, cy - 11.0, right, cy + 11.0), 6.0, color, 0.22)?;
    p.text(name, &g.f_text, x + 8.0, cy, color)?;
    if let Some(v) = value {
        p.rounded(rect(x + nw + 16.0, cy - 11.0, right, cy + 11.0), 6.0, color, 0.55)?;
        p.text(&v, &g.f_text, x + nw + 24.0, cy, th().fg)?;
    }
    Ok(right)
}

/// Latency, laid out like Special K's: the GPU and CPU with the frame rate each could reach on its
/// own; 10 s of where a frame's time goes (simulation and render submit with Reflex, the whole frame
/// to the screen, GPU and CPU busy) across the full width on a scale in ms and fps, with the GPU and
/// CPU busy levels as bold lines and the verdict on top; under it the stage times in the colours of
/// the lines, the frame total, input age and frame interval, and a bar of the latency's parts.
unsafe fn draw_latency(gfx: &Gfx, rec: &Record, hist: &mut History, w: f32, h: f32, cfg: &Config) -> Result<bool> {
    let p = Painter::new(gfx, cfg.opacity);
    let g = gfx;
    gfx.dc.BeginDraw();
    gfx.dc.Clear(Some(&rgb(0, 0.0)));
    let gpu_ms = rec.f("gpu_ms").filter(|v| *v > 0.0);
    let cpu_ms = rec.f("cpu_ms").filter(|v| *v > 0.0);
    if widget_frame(&p, &rec, "", None, w, h, cfg)? {
        // Header: the GPU and CPU, each with the fps it could reach on its own (1000 / busy ms).
        let x = chip(&p, PAD, 22.0, gpu_name(), gpu_ms.filter(|ms| *ms > 0.0).map(|ms| format!("{:.1}", 1000.0 / ms)), gpu_color())?;
        chip(&p, x + 10.0, 22.0, cpu_name(), cpu_ms.filter(|ms| *ms > 0.0).map(|ms| format!("{:.1}", 1000.0 / ms)), cpu_color())?;

        let verdict = rec.s("bound");
        let plot = rect(PAD + 64.0, 54.0, w - PAD - 72.0, 238.0);
        p.rounded(plot, 6.0, th().section, 0.5 * cfg.opacity)?;

        // One point per frame, the newest at the right edge, as RTSS draws (see `frame_points`). The
        // newest data trails the clock by the delivery lag; redrawn every refresh.
        let edge = now_ticks() - hist.lag as i64;
        let (mut lines, top) = {
            let mut scratch = gfx.scratch.borrow_mut();
            let s = &mut *scratch;
            for i in 0..5 {
                frame_points(&hist.lat[i], edge, plot, &mut s.lines[i]);
            }
            // Scale: the largest value in view with 12.5% headroom, eased so the graph does not jump.
            let max = s.lines.iter().flatten().map(|p| p.Y).fold(0.0f32, f32::max);
            let target = (max * 1.125).max(1.0);
            let now = Instant::now();
            let ease_dt = hist.spans_top_at.map_or(0.0, |t| now.duration_since(t).as_secs_f32());
            hist.spans_top_at = Some(now);
            let k = ease_rate(0.05, ease_dt);
            hist.spans_top = if hist.spans_top <= 0.0 { target } else { hist.spans_top + (target - hist.spans_top) * k };
            (std::mem::take(&mut s.lines), hist.spans_top)
        };
        let y = |v: f32| plot.bottom - (v / top).clamp(0.0, 1.0) * (plot.bottom - plot.top);
        // GPU and CPU busy over the last second, for the bold levels.
        let recent = |i: usize| -> Option<f32> {
            let (mut sum, mut count) = (0.0f32, 0usize);
            for p in hist.lat[i].iter().filter(|p| (edge - p.0) as f64 <= 1.0e7) {
                sum += p.1;
                count += 1;
            }
            (count > 0).then(|| sum / count as f32)
        };
        let levels = [recent(LAT_GPU), recent(LAT_CPU)];

        // Gridlines: ms on the left, the matching fps on the right.
        for frac in [0.25f32, 0.5, 0.75, 1.0] {
            let v = top * frac;
            gridline(&p, plot.left, plot.right, y(v), 0.45)?;
            p.text_right(&format!("{v:.1} ms"), &g.f_unit, plot.left - 8.0, y(v), th().comment)?;
            p.text(&format!("{:.0} fps", 1000.0 / v), &g.f_unit, plot.right + 8.0, y(v), th().comment)?;
        }

        // Everything in the graph stays inside its box.
        for line in lines.iter_mut() {
            for point in line.iter_mut() {
                point.Y = y(point.Y);
            }
        }
        p.gfx.dc.PushAxisAlignedClip(&plot, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        // The GPU busy time is shaded down to the axis.
        let drawn = (|| -> Result<()> {
            fill_under(&p, &lines[LAT_GPU], plot.bottom, gpu_color(), 0.28)?;
            for (_, color, i, alpha) in span_series() {
                p.polyline(&lines[i], color, alpha, 1.5)?;
            }
            // The one-second GPU and CPU busy levels as bold lines (their fps is in the header chips).
            for (level, color) in [(levels[0], gpu_color()), (levels[1], cpu_color())] {
                if let Some(lv) = level.filter(|v| *v > 0.0) {
                    let ly = y(lv);
                    p.gfx.dc.DrawLine(pt(plot.left, ly), pt(plot.right, ly), &p.brush(color, 0.95)?, 3.0, None);
                }
            }
            Ok(())
        })();
        p.gfx.dc.PopAxisAlignedClip();
        gfx.scratch.borrow_mut().lines = lines;
        drawn?;
        // The verdict on the right of the header row: a chip in the colour of the one that limits.
        if let Some(v) = verdict {
            let (label, color) = match v {
                "GPU bound" => ("GPU bound", gpu_color()),
                "CPU bound" => ("CPU bound", cpu_color()),
                _ => ("Balanced", th().green),
            };
            let lw = p.width(label, &g.f_text)?;
            p.rounded(rect(w - PAD - lw - 16.0, 11.0, w - PAD, 33.0), 6.0, color, 0.3)?;
            p.text(label, &g.f_text, w - PAD - lw - 8.0, 22.0, color)?;
        }

        // The numbers under the graph, in the colours of the lines: the stages of a frame, then the
        // whole frame, how old the input is and the frame interval.
        p.divider(PAD, w - PAD, 252.0)?;
        let cw = (w - 2.0 * PAD) / 3.0;
        let ms = |k: &str| rec.f(k).filter(|v| *v > 0.0);
        let total = match (rec.f("lat"), rec.f("to_screen")) {
            (Some(l), ts) => Some(l + ts.unwrap_or(0.0)),
            (None, ts) => ts,
        };
        // Simulation, render submit, present and input age come from NVIDIA Reflex markers: a game
        // without Reflex never reports them, so their cells are left out rather than shown as dashes.
        let reflex = ms("t_sim").is_some() || ms("t_submit").is_some() || ms("t_present").is_some();
        let s = stage_colors();
        let cells: Vec<(&str, u32, Option<f32>)> = [
            (s[0].0, s[0].1, ms("t_sim"), true),
            (s[1].0, s[1].1, ms("t_submit"), true),
            (s[2].0, s[2].1, ms("t_present"), true),
            ("Render", s[0].1, ms("lat"), false),
            (s[3].0, s[3].1, ms("to_screen"), false),
            ("GPU busy", gpu_color(), gpu_ms, false),
            ("CPU busy", cpu_color(), cpu_ms, false),
            ("Total frame", th().fg, total, false),
            ("Input age", th().fg, ms("input_age"), true),
            ("Frame interval", th().fg, ms("pms").or(ms("ms")), false),
        ]
        .into_iter()
        // Render (the frame up to present) stands in for the three Reflex stages when they are missing.
        .filter(|c| if reflex { c.0 != "Render" } else { !c.3 })
        // Scanout is not known while the game is out of focus: left out then.
        .filter(|c| c.0 != "Scanout" || c.2.is_some())
        .map(|(n, c, v, _)| (n, c, v))
        .collect();
        for (i, (name, color, value)) in cells.iter().copied().enumerate() {
            let (digits, unit) = match value {
                Some(v) if name == "Frame interval" => (format!("{v:.3}"), "ms"),
                Some(v) => (format!("{v:.2}"), "ms"),
                None => ("--".to_string(), ""),
            };
            cell(&p, PAD + (i % 3) as f32 * cw, cw, 272.0 + (i / 3) as f32 * 24.0, name, color, &digits, unit, th().fg)?;
        }
        if !reflex {
            p.text("Simulation, render submit, present and input age need a game with NVIDIA Reflex.", &g.f_unit, PAD, 320.0, th().comment)?;
        }
        // A bar of the latency's parts across the bottom, in the same colours, each as its share of
        // their sum, with no text (the cells above name and time them): the stages with Reflex; without it, the frame up
        // to present (render) and scanout.
        let bar = rect(PAD, 332.0, w - PAD, 358.0);
        let parts: Vec<(&str, u32, Option<f32>)> = if reflex {
            vec![(s[0].0, s[0].1, ms("t_sim")), (s[1].0, s[1].1, ms("t_submit")), (s[2].0, s[2].1, ms("t_present")), (s[3].0, s[3].1, ms("to_screen"))]
        } else {
            vec![("Render", s[0].1, ms("lat")), (s[3].0, s[3].1, ms("to_screen"))]
        };
        let shown: Vec<(&str, u32, f32)> = parts.into_iter().filter_map(|(n, c, v)| v.map(|v| (n, c, v))).collect();
        let sum: f32 = shown.iter().map(|p| p.2).sum();
        if sum > 0.0 {
            let gap = 2.0;
            let room = bar.right - bar.left - gap * (shown.len() as f32 - 1.0);
            let mut x = bar.left;
            for (_, color, v) in shown {
                let bw = v / sum * room;
                p.rounded(rect(x, bar.top, x + bw, bar.bottom), 4.0, color, 1.0)?;
                x += bw + gap;
            }
        } else {
            p.rounded(bar, 4.0, th().divider, 0.8)?;
        }
    }
    gfx.dc.EndDraw(None, None)?;
    gfx.swapchain.Present(0, DXGI_PRESENT(0)).ok()?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn ring_lows_are_the_mean_of_the_slowest_frames() {
        // 990 frames at 10 ms, 9 at 20 ms and one at 40 ms, one every 10 ms.
        let mut frames: VecDeque<(i64, f32)> = VecDeque::new();
        let mut t = 0i64;
        for ms in std::iter::repeat(10.0f32).take(990).chain(std::iter::repeat(20.0).take(9)).chain([40.0]) {
            t += (ms as f64 * TICKS_PER_MS) as i64;
            frames.push_back((t, ms));
        }
        let r = ring_stats(&frames, [1.0, 0.1]);
        // Average 10.12 ms.
        assert!((r.avg_fps.unwrap() - 1000.0 / 10.12).abs() < 0.01);
        // The slowest 1% is 10 frames: nine at 20 ms and the 40 ms one, mean 22 ms. The 0.1% is the one at 40 ms.
        assert!((r.lows[0].unwrap() - 1000.0 / 22.0).abs() < 0.01, "{:?}", r.lows);
        assert!((r.lows[1].unwrap() - 25.0).abs() < 0.01);
        // Too few frames for a 0.1% low: no figure, as Special K shows none.
        let few: VecDeque<(i64, f32)> = (0..100).map(|i| (i as i64 * 100_000, 10.0)).collect();
        assert_eq!(ring_stats(&few, [1.0, 0.1]).lows[1], None);
    }

    #[test]
    fn slice_maxima_match_the_btree_merge() {
        let frames = [(0i64, 1.0f32), (100, 2.0), (150, 3.0), (900, 0.5), (1100, 4.0), (5000, 5.0)];
        let slice = 1000.0;
        let mut got = Vec::new();
        slice_maxima(frames.into_iter(), slice, &mut got);
        let mut old: BTreeMap<i64, f32> = BTreeMap::new();
        for (t, ms) in frames {
            let m = old.entry((t as f64 / slice).floor() as i64).or_insert(0.0);
            *m = m.max(ms);
        }
        assert_eq!(got, old.into_iter().collect::<Vec<_>>());
    }

    #[test]
    fn easing_toward_a_target_is_the_same_however_often_it_steps() {
        let target = 100.0f32;
        let value_at = |hz: f32| {
            let mut v = 0.0f32;
            for _ in 0..hz as usize {
                v += (target - v) * ease_rate(0.03, 1.0 / hz);
            }
            v
        };
        let base = value_at(EASE_HZ);
        for hz in [EASE_HZ / 2.0, EASE_HZ, EASE_HZ * 2.0] {
            let v = value_at(hz);
            assert!((v - base).abs() <= base * 0.01, "{hz} Hz: {v} vs {base}");
        }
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

/// The Kasumi icon in the current theme's colours at the tray's size, or the exe's own icon
/// (resource 1, embedded by build.rs) when it cannot be drawn. The one made before is freed.
fn app_icon() -> Option<windows::Win32::UI::WindowsAndMessaging::HICON> {
    use windows::Win32::UI::WindowsAndMessaging::{
        DestroyIcon, GetSystemMetrics, HICON, IDI_APPLICATION, IMAGE_ICON, LR_SHARED, LoadIconW, LoadImageW, SM_CXSMICON,
        SM_CYSMICON,
    };
    static MADE: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
    unsafe {
        let (w, h) = (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON));
        if let Some(icon) = kasumi::icon::hicon(w.max(h)) {
            let old = MADE.swap(icon.0 as isize, Ordering::Relaxed);
            if old != 0 {
                let _ = DestroyIcon(HICON(old as _));
            }
            return Some(icon);
        }
        let module = GetModuleHandleW(None).ok()?;
        match LoadImageW(Some(module.into()), windows::core::PCWSTR(1 as _), IMAGE_ICON, w, h, LR_SHARED) {
            Ok(handle) => Some(HICON(handle.0)),
            Err(_) => LoadIconW(None, IDI_APPLICATION).ok(),
        }
    }
}

/// Draws the tray icon again, after the theme changed.
unsafe fn refresh_tray_icon(hwnd: HWND) {
    use windows::Win32::UI::Shell::{Shell_NotifyIconW, NIM_MODIFY};
    let _ = Shell_NotifyIconW(NIM_MODIFY, &tray_data(hwnd));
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
    let quit: Vec<u16> = "Quit".encode_utf16().chain([0]).collect();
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
        EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible, SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW,
    };
    struct Ctx {
        pid: u32,
        found: Option<HWND>,
    }
    // The settings window, shown or hidden (closing it only hides it): the process's window titled
    // "Kasumi".
    unsafe extern "system" fn find(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut Ctx);
        let mut wpid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut wpid));
        if wpid == ctx.pid {
            let mut title = [0u16; 16];
            let n = GetWindowTextW(hwnd, &mut title).max(0) as usize;
            if String::from_utf16_lossy(&title[..n.min(16)]) == "Kasumi" {
                ctx.found = Some(hwnd);
                return BOOL(0);
            }
        }
        BOOL(1)
    }
    let mut ctx = Ctx { pid, found: None };
    unsafe {
        let _ = EnumWindows(Some(find), LPARAM(&mut ctx as *mut Ctx as isize));
        if let Some(hwnd) = ctx.found {
            if !IsWindowVisible(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_SHOW);
            }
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
        WM_COMMAND, WM_CONTEXTMENU, WM_LBUTTONUP, WM_RBUTTONUP,
    };
    match msg {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_TRAY => {
            match (lparam.0 & 0xFFFF) as u32 {
                WM_LBUTTONUP => TRAY_SETTINGS.store(true, Ordering::Relaxed),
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

/// Takes the one-overlay-at-a-time mutex, which lives as long as the process. `Some(true)` when
/// another copy has it, `Some(false)` when this one now does, `None` when that can't be told. The
/// mutex lets users signed in at the PC open it, so a normal copy can see an elevated one's (with the
/// default access it would be refused, and the second copy would start anyway).
fn single_instance() -> Option<bool> {
    use windows::core::w;
    use windows::Win32::Foundation::{GetLastError, LocalFree, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, HLOCAL};
    use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
    use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
    use windows::Win32::System::Threading::CreateMutexW;
    unsafe {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        // Full access for SYSTEM, administrators and signed-in users.
        let have_sd = ConvertStringSecurityDescriptorToSecurityDescriptorW(
            w!("D:(A;;0x1F0001;;;SY)(A;;0x1F0001;;;BA)(A;;0x1F0001;;;IU)"),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
        .is_ok();
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: false.into(),
        };
        let made = CreateMutexW(have_sd.then_some(&sa as *const _), true, w!("Local\\Kasumi.Overlay.Single"));
        let last = GetLastError();
        if have_sd {
            let _ = LocalFree(Some(HLOCAL(sd.0)));
        }
        match made {
            Ok(_) if last == ERROR_ALREADY_EXISTS => Some(true),
            Ok(_) => Some(false),
            Err(_) if last == ERROR_ACCESS_DENIED => Some(true),
            Err(_) => None,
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

/// Whether another Kasumi already holds the single-instance mutex (see `single_instance`), without
/// taking it: a copy started without administrator rights checks this before it asks for them.
fn already_running() -> bool {
    use windows::core::w;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
    unsafe {
        match OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, w!("Local\\Kasumi.Overlay.Single")) {
            Ok(h) => {
                let _ = CloseHandle(h);
                true
            }
            Err(_) => false,
        }
    }
}

/// Kasumi 0.1 could install a background service, which is gone: Kasumi runs as administrator itself.
/// Removes one left behind (and its copy in Program Files), once, if it is there.
fn old_service_exists() -> bool {
    use windows::Win32::System::Services::{CloseServiceHandle, OpenSCManagerW, OpenServiceW, SC_MANAGER_CONNECT, SERVICE_QUERY_STATUS};
    unsafe {
        let Ok(manager) = OpenSCManagerW(None, None, SC_MANAGER_CONNECT) else { return false };
        let found = match OpenServiceW(manager, w!("Kasumi"), SERVICE_QUERY_STATUS) {
            Ok(service) => {
                let _ = CloseServiceHandle(service);
                true
            }
            Err(_) => false,
        };
        let _ = CloseServiceHandle(manager);
        found
    }
}

fn remove_old_service() {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let sc = |args: &[&str]| Command::new("sc.exe").args(args).creation_flags(CREATE_NO_WINDOW).output().ok();
    // Asked of the service manager directly: no process is started on a launch with nothing to remove.
    if !old_service_exists() {
        return;
    }
    let _ = sc(&["stop", "Kasumi"]);
    let _ = sc(&["delete", "Kasumi"]);
    // Program Files comes from the known folder, not the environment, which any program running as
    // the user can change.
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    let dir = unsafe {
        let Ok(path) = SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None) else { return };
        let dir = path.to_string();
        CoTaskMemFree(Some(path.0 as *const _));
        let Ok(dir) = dir else { return };
        dir
    };
    // The service stops a moment after the stop request; the copy is locked until then.
    for _ in 0..20 {
        if std::fs::remove_file(std::path::Path::new(&dir).join("Kasumi").join("kasumi-service.exe")).is_ok() {
            let _ = std::fs::remove_dir(std::path::Path::new(&dir).join("Kasumi"));
            return;
        }
        std::thread::sleep(Duration::from_millis(250));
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

/// Writes what the overlay follows for the settings window's preview (see `kasumi::status`), when it
/// changed. `exe_cache` keeps the last game's pid and executable path.
unsafe fn note_live(rec: &Record, game_win: Option<HWND>, live: &mut kasumi::status::Live, exe_cache: &mut (u32, String)) {
    use kasumi::status::{LiveGame, RecentGame};
    let game = match (rec.s("status"), rec.s("pid").and_then(|p| p.parse::<u32>().ok())) {
        (None, Some(pid)) => {
            if exe_cache.0 != pid {
                *exe_cache = (pid, kasumi::collector::process_path(pid).unwrap_or_default());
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
