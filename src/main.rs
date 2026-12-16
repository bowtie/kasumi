//! Overlay prototype: a transparent, click-through, always-on-top window that shows the frame
//! statistics of the window in front. Nothing is injected into games: the data comes from Windows
//! event tracing (see `overlay::collector`) and the window is an ordinary desktop window drawn with
//! Direct3D 11 + DirectComposition + Direct2D/DirectWrite.
//!
//! Hotkeys: Ctrl+Shift+F11 shows/hides the overlay, Ctrl+Shift+F12 quits. It is only shown while the game
//! is the window in front; alt-tabbing away hides it and returning brings it back.
//! Event tracing runs in a child process, collector.exe (see src/bin/collector.rs).
//! Needs administrator rights for event tracing; it asks for them (UAC) when started without.

#![allow(unsafe_op_in_unsafe_fn)]

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::{w, Interface, Result, PCWSTR};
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
use windows::Win32::Graphics::Dxgi::Common::{DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, IDXGIDevice, IDXGIFactory2, IDXGISurface, IDXGISwapChain1,
    DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForSystem, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, VK_F11, VK_F12};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, PeekMessageW, PostQuitMessage, RegisterClassW,
    SetLayeredWindowAttributes, SetWindowPos, ShowWindow, TranslateMessage, HTTRANSPARENT, HWND_TOPMOST, LWA_ALPHA, MSG,
    PM_REMOVE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE, WM_DESTROY, WM_HOTKEY, WM_NCHITTEST,
    WM_QUIT, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

const WIDTH: f32 = 420.0; // in 96-dpi units
const HEIGHT: f32 = 356.0;
const MARGIN: f32 = 20.0;
const REFRESH: Duration = Duration::from_millis(16);
const HOTKEY_TOGGLE: i32 = 1;
const HOTKEY_QUIT: i32 = 2;

fn main() {
    overlay::collector::startup_log("overlay", "process started");
    if !is_elevated() {
        match relaunch_elevated() {
            Ok(()) => return,
            Err(e) => {
                eprintln!("Event tracing needs administrator rights, and the request for them failed: {e}");
                std::process::exit(1);
            }
        }
    }
    // Event tracing runs in collector.exe (next to this program), so this process only draws. It inherits
    // our administrator rights. It is started on a background thread: launching it was measured at up to
    // 9 s (the system checks a new process before it runs), and the window should not wait for that.
    let text = Arc::new(Mutex::new(String::from("name=Frame overlay\u{1f}status=starting the collector…")));
    let child: Arc<Mutex<Option<std::process::Child>>> = Arc::new(Mutex::new(None));
    let (reader_text, reader_child) = (text.clone(), child.clone());
    std::thread::spawn(move || {
        overlay::collector::startup_log("overlay", "starting collector.exe");
        let exe = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("collector.exe")));
        let mut c = match exe.map(|exe| Command::new(exe).stdout(Stdio::piped()).spawn()) {
            Some(Ok(c)) => c,
            other => {
                eprintln!("Could not start collector.exe (it must be next to overlay.exe): {other:?}");
                *reader_text.lock().unwrap() = "name=Frame overlay\u{1f}status=could not start collector.exe".into();
                return;
            }
        };
        overlay::collector::startup_log("overlay", "collector.exe launched");
        let stdout = c.stdout.take().unwrap();
        *reader_child.lock().unwrap() = Some(c);
        let mut first = true;
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if first {
                first = false;
                overlay::collector::startup_log("overlay", "first record received");
            }
            *reader_text.lock().unwrap() = line;
        }
        *reader_text.lock().unwrap() = "name=Frame overlay\u{1f}status=collector stopped - see the console".to_string();
    });

    let result = unsafe { run(&text) };
    if let Some(mut c) = child.lock().unwrap().take() {
        let _ = c.kill();
    }
    // A terminated collector cannot stop its own tracing session.
    overlay::collector::stop_session("FrameOverlay");
    if let Err(e) = result {
        eprintln!("Overlay failed: {e}");
        std::process::exit(1);
    }
}

unsafe fn run(text: &Mutex<String>) -> Result<()> {
    let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    let scale = GetDpiForSystem() as f32 / 96.0;
    let (w, h) = ((WIDTH * scale).round() as u32, (HEIGHT * scale).round() as u32);

    let instance = GetModuleHandleW(None)?;
    let class = w!("FrameOverlayWindow");
    RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: instance.into(), lpszClassName: class, ..Default::default() });
    // Layered + transparent: mouse clicks go through to the game. No-activate + tool window: never takes
    // focus and stays off the taskbar. No redirection bitmap: DirectComposition supplies the content.
    let hwnd = CreateWindowExW(
        WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP,
        class,
        w!("Frame overlay"),
        WS_POPUP,
        (MARGIN * scale) as i32,
        (MARGIN * scale) as i32,
        w as i32,
        h as i32,
        None,
        None,
        instance,
        None,
    );
    if hwnd.0 == 0 {
        return Err(windows::core::Error::from_win32());
    }
    SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA)?;

    overlay::collector::startup_log("overlay", "window created, creating graphics");
    let gfx = create_graphics(hwnd, w, h, scale)?;
    overlay::collector::startup_log("overlay", "graphics ready");
    RegisterHotKey(None, HOTKEY_TOGGLE, MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT, VK_F11.0 as u32)?;
    RegisterHotKey(None, HOTKEY_QUIT, MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT, VK_F12.0 as u32)?;
    println!("Overlay running. Ctrl+Shift+F11 shows/hides it, Ctrl+Shift+F12 quits.");

    // The overlay is shown only while the game is the window in front, and only when not hidden with the hotkey.
    let mut enabled = true;
    let mut game_in_front = false;
    let mut on_screen = false;
    let mut hist = History::default();
    let mut last_drawn = String::new();
    let mut drawn_once = false;
    let mut last = Instant::now() - REFRESH;
    let mut msg = MSG::default();
    loop {
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            match msg.message {
                WM_QUIT => return Ok(()),
                WM_HOTKEY if msg.wParam.0 as i32 == HOTKEY_QUIT => return Ok(()),
                WM_HOTKEY if msg.wParam.0 as i32 == HOTKEY_TOGGLE => enabled = !enabled,
                _ => {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
        if last.elapsed() >= REFRESH {
            last = Instant::now();
            let lines = text.lock().unwrap().clone();
            if lines != last_drawn {
                // A new record (about 30 a second): take in its frames and usage once.
                let rec = Record::parse(&lines);
                hist.ingest(&rec);
                game_in_front = rec.s("fg") == Some("1");
                // Borderless games can push other topmost windows down, so claim the top again while shown.
                if enabled && game_in_front {
                    let _ = SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                }
                last_drawn = lines.clone();
            }
            let visible = enabled && game_in_front;
            if visible != on_screen {
                on_screen = visible;
                let _ = ShowWindow(hwnd, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
            }
            // Redraw every tick, not only on new records, so the frame graph scrolls with the clock.
            if visible {
                draw(&gfx, &lines, &mut hist, w as f32 / scale, h as f32 / scale)?;
                if !drawn_once {
                    drawn_once = true;
                    overlay::collector::startup_log("overlay", "first frame drawn");
                }
            }
        }
        std::thread::sleep(Duration::from_millis(4));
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
    overlay::collector::startup_log("overlay", "  Direct3D device created");
    let dxgi_device: IDXGIDevice = device.unwrap().cast()?;

    let dxgi_factory: IDXGIFactory2 = CreateDXGIFactory2(0)?;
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

    overlay::collector::startup_log("overlay", "  swap chain created");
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

    overlay::collector::startup_log("overlay", "  Direct2D ready");
    let dcomp: IDCompositionDevice = DCompositionCreateDevice(&dxgi_device)?;
    let target = dcomp.CreateTargetForHwnd(hwnd, true)?;
    let visual = dcomp.CreateVisual()?;
    visual.SetContent(&swapchain)?;
    target.SetRoot(&visual)?;
    dcomp.Commit()?;

    overlay::collector::startup_log("overlay", "  composition ready");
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

// Tokyo Night (Storm) colours, as in the user's Kasumi overlay.
const PANEL: u32 = 0x24283b;
const SECTION: u32 = 0x2f334d;
const DIVIDER: u32 = 0x3b4261;
const FG: u32 = 0xc0caf5;
const DIM: u32 = 0x9aa5ce;
const COMMENT: u32 = 0x737aa2;
const BLUE: u32 = 0x7aa2f7;
const TEAL: u32 = 0x73daca;
const GREEN: u32 = 0x9ece6a;
const YELLOW: u32 = 0xe0af68;
const ORANGE: u32 = 0xff9e64;
const RED: u32 = 0xf7768e;
const MAGENTA: u32 = 0xbb9af7;

fn rgb(hex: u32, a: f32) -> D2D1_COLOR_F {
    let c = |shift: u32| ((hex >> shift) & 0xff) as f32 / 255.0;
    D2D1_COLOR_F { r: c(16), g: c(8), b: c(0), a }
}

fn rect(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F { left, top, right, bottom }
}

fn pt(x: f32, y: f32) -> D2D_POINT_2F {
    D2D_POINT_2F { x, y }
}

/// Green when relaxed, yellow when busy, red when maxed out.
fn load_color(pct: f32) -> u32 {
    if pct >= 95.0 {
        RED
    } else if pct >= 80.0 {
        YELLOW
    } else {
        GREEN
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
}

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
        self.text(unit, &g.f_unit, x + vw + gap, cy + 2.5, DIM)?;
        Ok(())
    }
    unsafe fn rounded(&self, r: D2D_RECT_F, radius: f32, hex: u32, a: f32) -> Result<()> {
        self.gfx.dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius }, &self.brush(hex, a)?);
        Ok(())
    }
    unsafe fn divider(&self, x0: f32, x1: f32, y: f32) -> Result<()> {
        self.gfx.dc.DrawLine(pt(x0, y), pt(x1, y), &self.brush(DIVIDER, 1.0)?, 1.0, None);
        Ok(())
    }
    /// An area graph of `values` (oldest first, evenly spaced) in `r`, scaled to `top`.
    unsafe fn area(&self, r: D2D_RECT_F, values: &[f32], top: f32, hex: u32) -> Result<()> {
        if values.len() < 2 {
            return Ok(());
        }
        let n = values.len() as f32 - 1.0;
        let pts: Vec<D2D_POINT_2F> = values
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
    unsafe fn curve(&self, r: D2D_RECT_F, pts: &[D2D_POINT_2F], hex: u32) -> Result<()> {
        if pts.len() < 2 {
            return Ok(());
        }
        let n = pts.len();
        let h: Vec<f32> = (0..n - 1).map(|i| (pts[i + 1].x - pts[i].x).max(1e-3)).collect();
        let d: Vec<f32> = (0..n - 1).map(|i| (pts[i + 1].y - pts[i].y) / h[i]).collect();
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
                    point1: pt(pts[k].x + third, pts[k].y + m[k] * third),
                    point2: pt(pts[k + 1].x - third, pts[k + 1].y - m[k + 1] * third),
                    point3: pts[k + 1],
                }
            })
            .collect();
        let f = &self.gfx.factory;
        let fill = f.CreatePathGeometry()?;
        let sink = fill.Open()?;
        sink.BeginFigure(pt(pts[0].x, r.bottom), D2D1_FIGURE_BEGIN_FILLED);
        sink.AddLine(pts[0]);
        sink.AddBeziers(&segments);
        sink.AddLine(pt(pts[pts.len() - 1].x, r.bottom));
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
    /// A horizontal fill bar for used / total.
    unsafe fn bar(&self, r: D2D_RECT_F, frac: f32, hex: u32) -> Result<()> {
        self.rounded(r, 2.0, DIVIDER, 1.0)?;
        let fill = rect(r.left, r.top, r.left + frac.clamp(0.0, 1.0) * (r.right - r.left), r.bottom);
        self.rounded(fill, 2.0, hex, 1.0)
    }
}

const PAD: f32 = 14.0;
// Right edges of the four value columns in the rows, and the row graph area.
const COLS: [f32; 4] = [146.0, 214.0, 274.0, 330.0];
const SPARK: (f32, f32) = (342.0, 406.0);

unsafe fn draw(gfx: &Gfx, line: &str, hist: &mut History, w: f32, h: f32) -> Result<()> {
    let rec = Record::parse(line);
    let p = Painter { gfx, shadow: gfx.dc.CreateSolidColorBrush(&rgb(0x000000, 0.55), None)? };
    let g = gfx;
    let dc = &gfx.dc;
    dc.BeginDraw();
    dc.Clear(Some(&rgb(0, 0.0)));
    p.rounded(rect(0.0, 0.0, w, h), 14.0, PANEL, 0.94)?;

    // Header: render API and display mode.
    let api = rec.s("api").unwrap_or("Frame overlay");
    p.text(api, &g.f_head, PAD, 24.0, BLUE)?;
    if let Some(mode) = rec.s("mode") {
        let ok = rec.s("mode_ok") == Some("1");
        let mw = p.width(mode, &g.f_head)?;
        p.text(mode, &g.f_head, w - PAD - mw, 24.0, if ok { GREEN } else { ORANGE })?;
    }
    p.divider(PAD, w - PAD, 44.0)?;

    // Frame section: displayed fps, frame time, lows, real fps / frame generation, frame-time graph.
    let sec = rect(PAD, 54.0, w - PAD, 182.0);
    p.rounded(sec, 10.0, SECTION, 0.9)?;
    match rec.s("status") {
        Some(status) => {
            p.text(status, &g.f_val, sec.left + 14.0, 118.0, DIM)?;
        }
        None => {
            let fps = rec.s("shown").or(rec.s("fps")).unwrap_or("0");
            let right = p.text(fps, &g.f_big, sec.left + 12.0, 84.0, GREEN)?;
            if let Some(ms) = rec.s("ms") {
                let vw = p.width(ms, &g.f_val)?;
                p.value_unit(ms, "ms", right + 16.0 + vw + 4.0 + p.width("ms", &g.f_unit)?, 89.0, FG)?;
            }
            // Real frames and frame generation, under the frame time.
            let fg_line = match (rec.s("real"), rec.f("ratio")) {
                (Some(real), Some(r)) if r > 1.05 => Some((format!("real {real} · FG {r:.1}×"), MAGENTA)),
                (Some(real), Some(_)) => Some((format!("real {real} · no FG"), COMMENT)),
                _ => None,
            };
            if let Some((s, color)) = fg_line {
                p.text(&s, &g.f_small, right + 16.0, 108.0, color)?;
            }
            // 1% and 0.1% lows on the right.
            for (label, key, cy) in [("1%", "low1", 74.0), ("0.1%", "low01", 96.0)] {
                if let Some(v) = rec.s(key) {
                    let vw = p.width(v, &g.f_val)?;
                    p.text(v, &g.f_val, sec.right - 12.0 - vw, cy, FG)?;
                    let lw = p.width(label, &g.f_unit)?;
                    p.text(label, &g.f_unit, sec.right - 12.0 - vw - 6.0 - lw, cy + 2.5, DIM)?;
                }
            }
            frame_graph(&p, rect(sec.left + 10.0, 124.0, sec.right - 10.0, sec.bottom - 8.0), hist)?;
        }
    }
    p.divider(PAD, w - PAD, 194.0)?;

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

    // GPU: usage, busy time per frame, temperature, power, usage graph.
    let cy = 214.0;
    row("GPU", TEAL, cy, verdict == Some("GPU bound"))?;
    if let Some(u) = rec.f("gpu_util") {
        p.value_unit(&format!("{u:.0}"), "%", COLS[0], cy, load_color(u))?;
    }
    if let Some(ms) = rec.f("gpu_ms").filter(|&v| v > 0.0) {
        p.value_unit(&format!("{ms:.1}"), "ms", COLS[1], cy, FG)?;
    }
    if let Some(t) = rec.s("gpu_temp") {
        p.value_unit(t, "°C", COLS[2], cy, FG)?;
    }
    if let Some(pw) = rec.s("gpu_power") {
        p.value_unit(pw, "W", COLS[3], cy, FG)?;
    }
    p.area(spark(cy), &hist.gpu.iter().copied().collect::<Vec<_>>(), 100.0, TEAL)?;

    // CPU: usage, busy time per frame (Reflex), the game's share, usage graph.
    let cy = 246.0;
    row("CPU", ORANGE, cy, verdict == Some("CPU bound"))?;
    if let Some(u) = rec.f("cpu_pct") {
        p.value_unit(&format!("{u:.0}"), "%", COLS[0], cy, load_color(u))?;
    }
    if let Some(ms) = rec.f("cpu_ms") {
        p.value_unit(&format!("{ms:.1}"), "ms", COLS[1], cy, FG)?;
    }
    if let Some(gp) = rec.s("cpu_game") {
        p.value_unit(gp, "% game", COLS[3], cy, DIM)?;
    }
    p.area(spark(cy), &hist.cpu.iter().copied().collect::<Vec<_>>(), 100.0, ORANGE)?;

    // VRAM and RAM: used / total, the game's share where known, fill bar.
    for (label, color, prefix, cy) in [("VRAM", BLUE, "vram", 278.0), ("RAM", MAGENTA, "ram", 310.0)] {
        row(label, color, cy, false)?;
        let (used, total) = (rec.f(&format!("{prefix}_used")), rec.f(&format!("{prefix}_total")));
        if let (Some(used), Some(total)) = (used, total) {
            p.value_unit(&format!("{used:.1} / {total:.1}"), "GB", COLS[1] + 20.0, cy, FG)?;
            p.bar(rect(SPARK.0, cy - 3.0, SPARK.1, cy + 3.0), used / total, color)?;
        }
        if let Some(game) = rec.s(&format!("{prefix}_game")) {
            p.value_unit(game, "GB game", COLS[3], cy, DIM)?;
        }
    }

    // Footer: latency and the verdict.
    if let Some(lat) = rec.f("lat") {
        p.text(&format!("latency {lat:.1} ms"), &g.f_small, PAD, 338.0, COMMENT)?;
    }
    if let Some(v) = verdict {
        let vw = p.width(v, &g.f_small)?;
        p.text(v, &g.f_small, w - PAD - vw, 338.0, if v == "balanced" { GREEN } else { ORANGE })?;
    }

    dc.EndDraw(None, None)?;
    gfx.swapchain.Present(1, 0).ok()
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
    let pts: Vec<D2D_POINT_2F> = slice_max
        .iter()
        .map(|(i, v)| pt(r.left + (((*i as f64 + 0.5) * slice - view_start) / GRAPH_SPAN * width) as f32, y(*v)))
        .collect();
    // Points just outside the view keep the curve continuous at the edges; the clip hides them.
    p.gfx.dc.PushAxisAlignedClip(&r, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
    let result = p.curve(r, &pts, BLUE);
    p.gfx.dc.PopAxisAlignedClip();
    result
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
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

/// Starts this program again with administrator rights (shows the UAC prompt).
fn relaunch_elevated() -> Result<()> {
    use windows::Win32::UI::Shell::{ShellExecuteExW, SHELLEXECUTEINFOW};
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let exe = std::env::current_exe().map_err(|e| windows::core::Error::new(windows::core::HRESULT(-1), e.to_string()))?;
    let exe: Vec<u16> = exe.as_os_str().to_string_lossy().encode_utf16().chain([0]).collect();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info) }
}
