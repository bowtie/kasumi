//! Overlay prototype: a transparent, click-through, always-on-top window that shows the frame
//! statistics of the window in front. Nothing is injected into games: the data comes from Windows
//! event tracing (see `overlay::collector`) and the window is an ordinary desktop window drawn with
//! Direct3D 11 + DirectComposition + Direct2D/DirectWrite.
//!
//! Hotkeys: Ctrl+Shift+F11 shows/hides the overlay, Ctrl+Shift+F12 quits.
//! Event tracing runs in a child process, collector.exe (see src/bin/collector.rs).
//! Needs administrator rights for event tracing; it asks for them (UAC) when started without.

#![allow(unsafe_op_in_unsafe_fn)]

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::{w, Interface, Result, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HMODULE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1DeviceContext, ID2D1Factory1, D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
    D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1, D2D1_DEVICE_CONTEXT_OPTIONS_NONE,
    D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_FACTORY_OPTIONS, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL,
};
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

const WIDTH: f32 = 460.0; // in 96-dpi units
const HEIGHT: f32 = 118.0;
const MARGIN: f32 = 20.0;
const REFRESH: Duration = Duration::from_millis(250);
const HOTKEY_TOGGLE: i32 = 1;
const HOTKEY_QUIT: i32 = 2;

fn main() {
    if !is_elevated() {
        match relaunch_elevated() {
            Ok(()) => return,
            Err(e) => {
                eprintln!("Event tracing needs administrator rights, and the request for them failed: {e}");
                std::process::exit(1);
            }
        }
    }
    // Event tracing runs in collector.exe (next to this program): ETW events stop arriving in a process
    // that has Direct3D/DirectComposition loaded. It inherits our administrator rights.
    let collector_exe = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("collector.exe")));
    let mut child = match collector_exe.map(|exe| Command::new(exe).stdout(Stdio::piped()).spawn()) {
        Some(Ok(c)) => c,
        other => {
            eprintln!("Could not start collector.exe (it must be next to overlay.exe): {other:?}");
            std::process::exit(1);
        }
    };
    let text = Arc::new(Mutex::new(String::from("starting...")));
    let reader_text = text.clone();
    let stdout = child.stdout.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            *reader_text.lock().unwrap() = line.replace('\u{1f}', "\n");
        }
        *reader_text.lock().unwrap() = "collector stopped\n(see the console for its error)".to_string();
    });

    let result = unsafe { run(&text) };
    let _ = child.kill();
    // A terminated collector cannot stop its own tracing session.
    overlay::collector::stop_session("FrameOverlay");
    if let Err(e) = result {
        eprintln!("Overlay failed: {e}");
        std::process::exit(1);
    }
}

struct Gfx {
    swapchain: IDXGISwapChain1,
    dc: ID2D1DeviceContext,
    text: IDWriteTextFormat,
    // Kept alive: the composition tree shows the swap chain on the window.
    _dcomp: IDCompositionDevice,
    _target: IDCompositionTarget,
    _visual: IDCompositionVisual,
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

    let gfx = create_graphics(hwnd, w, h, scale)?;
    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    RegisterHotKey(None, HOTKEY_TOGGLE, MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT, VK_F11.0 as u32)?;
    RegisterHotKey(None, HOTKEY_QUIT, MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT, VK_F12.0 as u32)?;
    println!("Overlay running. Ctrl+Shift+F11 shows/hides it, Ctrl+Shift+F12 quits.");

    let mut visible = true;
    let mut last = Instant::now() - REFRESH;
    let mut msg = MSG::default();
    loop {
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            match msg.message {
                WM_QUIT => return Ok(()),
                WM_HOTKEY if msg.wParam.0 as i32 == HOTKEY_QUIT => return Ok(()),
                WM_HOTKEY if msg.wParam.0 as i32 == HOTKEY_TOGGLE => {
                    visible = !visible;
                    let _ = ShowWindow(hwnd, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
                }
                _ => {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
        if last.elapsed() >= REFRESH {
            last = Instant::now();
            if visible {
                // Borderless games can push other topmost windows down; claim the top again.
                let _ = SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                let lines = text.lock().unwrap().clone();
                draw(&gfx, &lines, w as f32 / scale, h as f32 / scale)?;
            }
        }
        std::thread::sleep(Duration::from_millis(10));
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
    let dxgi_device: IDXGIDevice = device.unwrap().cast()?;

    let factory: IDXGIFactory2 = CreateDXGIFactory2(0)?;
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
    let swapchain = factory.CreateSwapChainForComposition(&dxgi_device, &desc, None)?;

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

    let dcomp: IDCompositionDevice = DCompositionCreateDevice(&dxgi_device)?;
    let target = dcomp.CreateTargetForHwnd(hwnd, true)?;
    let visual = dcomp.CreateVisual()?;
    visual.SetContent(&swapchain)?;
    target.SetRoot(&visual)?;
    dcomp.Commit()?;

    let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
    let text = dw.CreateTextFormat(
        w!("Consolas"),
        None,
        DWRITE_FONT_WEIGHT_SEMI_BOLD,
        DWRITE_FONT_STYLE_NORMAL,
        DWRITE_FONT_STRETCH_NORMAL,
        15.0,
        w!("en-us"),
    )?;
    Ok(Gfx { swapchain, dc, text, _dcomp: dcomp, _target: target, _visual: visual })
}

fn color(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

unsafe fn draw(gfx: &Gfx, lines: &str, w: f32, h: f32) -> Result<()> {
    let dc = &gfx.dc;
    dc.BeginDraw();
    dc.Clear(Some(&color(0.0, 0.0, 0.0, 0.0)));
    let bg = dc.CreateSolidColorBrush(&color(0.05, 0.05, 0.08, 0.72), None)?;
    let fg = dc.CreateSolidColorBrush(&color(0.92, 0.95, 1.0, 1.0), None)?;
    let rect = D2D_RECT_F { left: 0.0, top: 0.0, right: w, bottom: h };
    dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect, radiusX: 8.0, radiusY: 8.0 }, &bg);
    let text: Vec<u16> = lines.encode_utf16().collect();
    let layout = D2D_RECT_F { left: 12.0, top: 9.0, right: w - 12.0, bottom: h - 9.0 };
    dc.DrawText(&text, &gfx.text, &layout, &fg, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
    dc.EndDraw(None, None)?;
    gfx.swapchain.Present(1, 0).ok()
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
