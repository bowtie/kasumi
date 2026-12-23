//! The settings window itself: its size, place and icon, and what it tells the overlay.

use super::*;

/// Tells the shell what to call this window's app: "Kasumi", not the file name, in the taskbar's menu.
/// Windows reads it from these window properties, and from a string in the exe (resource 101).
pub(super) fn name_window_for_shell(hwnd: windows::Win32::Foundation::HWND) {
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
pub(super) fn apply_window_icon() {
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

/// The settings window's handle. It is the active window when the user is using it; otherwise it is
/// found among this thread's windows by its title.
pub(super) fn settings_hwnd() -> Option<windows::Win32::Foundation::HWND> {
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
        (found != 0).then_some(HWND(found as *mut _))
    }
}

/// Where a window size sliding from `from` to `to` (logical pixels) since `began` is now, and
/// whether the slide is over. Eases in and out.
pub(super) fn slide_at(began: std::time::Instant, from: f32, to: f32) -> (f32, bool) {
    let t = (began.elapsed().as_secs_f32() / SLIDE.as_secs_f32()).min(1.0);
    let eased = if t < 0.5 { 4.0 * t * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(3) / 2.0 };
    (from + (to - from) * eased, t >= 1.0)
}

/// Where the settings window was last left (its top-left, physical pixels), next to the config.
pub(super) fn position_path() -> std::path::PathBuf {
    Config::path().with_file_name("window.pos")
}

/// Writes the window's position when it changed, so the next start opens where it was left.
pub(super) fn save_window_position() {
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
pub(super) fn restore_window_position() {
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

/// The name of the event that has a settings window started ahead of time (`--hidden`) show itself.
pub const SHOW_EVENT: windows::core::PCWSTR = windows::core::w!("Local\\Kasumi.Settings.Show");

/// The name of the event that has the window turn to its Settings tab: what "Settings" in the tray menu means.
pub const TAB_EVENT: windows::core::PCWSTR = windows::core::w!("Local\\Kasumi.Settings.Tab");

/// Waits until the Settings tab is asked for. Blocks its thread. False when that can't be listened for.
pub(super) fn wait_for_tab() -> bool {
    use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
    unsafe {
        // The overlay's, or made here when this window is on its own.
        let Ok(event) = CreateEventW(None, false, false, TAB_EVENT) else { return false };
        let asked = WaitForSingleObject(event, INFINITE) == WAIT_OBJECT_0;
        let _ = CloseHandle(event);
        asked
    }
}

/// Whether the window stays hidden, ready, until it is asked for.
static HELD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(super) fn hold_window() {
    HELD.store(true, std::sync::atomic::Ordering::Relaxed);
}

pub(super) fn window_held() -> bool {
    HELD.load(std::sync::atomic::Ordering::Relaxed)
}

/// Shows the window for the first time and puts it in front, unless it is held back.
pub(super) fn show_window(window: &mut Window) {
    if !window_held() {
        window.activate_window();
    }
}

/// Waits until a held window is asked for. Blocks its thread.
pub(super) fn wait_until_asked() {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{INFINITE, OpenEventW, SYNCHRONIZATION_SYNCHRONIZE, WaitForSingleObject};
    unsafe {
        // Without the event nobody could ask: show it.
        if let Ok(event) = OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, false, SHOW_EVENT) {
            WaitForSingleObject(event, INFINITE);
            let _ = CloseHandle(event);
        }
    }
    HELD.store(false, std::sync::atomic::Ordering::Relaxed);
}

/// The name of the event that is set while the settings window waits for a new hotkey, so the overlay
/// doesn't act on the keys being recorded (see `set_recording_hotkey`).
pub const RECORDING_EVENT: windows::core::PCWSTR = windows::core::w!("Local\\Kasumi.Hotkey.Recording");

/// Tells the overlay whether a hotkey is being recorded. Elsewhere in the settings window the hotkeys keep working.
pub(super) fn set_recording_hotkey(on: bool) {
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
pub(super) fn hide_window() {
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
pub(super) fn fit_window(width: i32) {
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
pub(super) fn make_room(width: i32) {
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
pub(super) static RESIZING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Runs `f`, which resizes the settings window, with the size rules letting it through.
pub(super) fn resizing(f: impl FnOnce()) {
    RESIZING.store(true, std::sync::atomic::Ordering::Relaxed);
    f();
    RESIZING.store(false, std::sync::atomic::Ordering::Relaxed);
}

/// Hooks the settings window's messages for its size rules (see `size_rules`) and takes away its
/// maximise box. True once done.
pub(super) fn install_size_rules() -> bool {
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
pub(super) unsafe extern "system" fn size_rules(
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
pub(super) fn fit_height(height: i32) {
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

impl Settings {
    /// Slides the preview stage out (compact: only the settings column) or back in. The window
    /// narrows or widens at its right edge; the settings column on the left stays still.
    pub(super) fn set_compact(&mut self, compact: bool, window: &mut Window, cx: &mut Context<Self>) {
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

    /// The window is as tall as its page needs (up to the screen's work area): it ends where the
    /// page's content does, plus its padding. With the preview it is at least as tall as the
    /// preview needs, and with the theme picker open, as tall as the picker.
    pub(super) fn fit_to_page(&mut self, compact_view: bool, viewport: gpui::Size<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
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
                            let _ = cx.update(|window, _| show_window(window));
                        }
                    }));
                } else if !self.revealed {
                    self.revealed = true;
                    apply_window_icon();
                    let first_w = (if compact_view { COMPACT_W } else { WINDOW_SIZE.0 } * window.scale_factor()).round() as i32;
                    self._fit = Some(cx.spawn_in(window, async move |_, cx| {
                        restore_window_position();
                        fit_window(first_w);
                        let _ = cx.update(|window, _| show_window(window));
                    }));
                }
            }
        } else if !self.revealed {
            // Maximised, or mid-slide: there is no height to fit, show it as it is.
            self.revealed = true;
            apply_window_icon();
            show_window(window);
        }
    }
}
