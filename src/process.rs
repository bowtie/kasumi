//! Processes and their windows: which one is in front, where a game's window is, what a process is called.

use windows::Win32::Foundation::{HWND, RECT};

pub fn foreground_pid() -> u32 {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let mut pid = 0u32;
    unsafe {
        let hwnd = GetForegroundWindow();
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    pid
}

/// The largest visible, non-minimized top-level window of a process.
pub fn main_window(pid: u32) -> Option<(HWND, RECT)> {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
    };
    struct Ctx {
        pid: u32,
        best: Option<(HWND, RECT, i64)>,
    }
    unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
        unsafe {
            let ctx = &mut *(lparam.0 as *mut Ctx);
            let mut wpid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut wpid));
            if wpid != ctx.pid || !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                return BOOL(1);
            }
            let mut r = RECT::default();
            if GetWindowRect(hwnd, &mut r).is_err() {
                return BOOL(1);
            }
            let area = (r.right - r.left).max(0) as i64 * (r.bottom - r.top).max(0) as i64;
            if area > 0 && ctx.best.is_none_or(|(_, _, a)| area > a) {
                ctx.best = Some((hwnd, r, area));
            }
        }
        BOOL(1)
    }
    let mut ctx = Ctx { pid, best: None };
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut ctx as *mut Ctx as isize));
    }
    ctx.best.map(|(h, r, _)| (h, r))
}

/// The cached main window handle, if it is still a visible, non-minimized top-level window of `pid`.
fn valid_main_window(pid: u32, hwnd: HWND) -> Option<(HWND, RECT)> {
    use RECT;
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible};
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() || !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return None;
        }
        let mut wpid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut wpid));
        if wpid != pid {
            return None;
        }
        let mut r = RECT::default();
        if GetWindowRect(hwnd, &mut r).is_err() {
            return None;
        }
        let area = (r.right - r.left).max(0) as i64 * (r.bottom - r.top).max(0) as i64;
        (area > 0).then_some((hwnd, r))
    }
}

/// The processes that have a visible, non-minimized top-level window, each once.
pub fn visible_window_pids() -> Vec<u32> {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, IsIconic, IsWindowVisible};
    unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
        unsafe {
            let pids = &mut *(lparam.0 as *mut Vec<u32>);
            if IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() {
                let mut pid = 0u32;
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
                if pid != 0 && !pids.contains(&pid) {
                    pids.push(pid);
                }
            }
        }
        BOOL(1)
    }
    let mut pids = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut pids as *mut Vec<u32> as isize));
    }
    pids
}

/// The in-front check samples the game window at GRID x GRID points; the game counts as in front
/// while at least MIN_SHOWING of them (1/16 of the window) show it.
const GRID: i32 = 8;
const MIN_SHOWING: i32 = 4;

/// Whether the process has a visible, non-minimized top-level window that is in focus or still
/// showing: at least 1/16 of it not covered by other windows. Focus elsewhere (another monitor, or a
/// window over part of the game, such as the settings window) leaves the game visible, so this
/// stays true; a window covering (nearly) the whole game makes it false.
pub fn window_in_front(pid: u32) -> bool {
    window_in_front_of(pid, None)
}

/// `window_in_front` with the process's main window already looked up (`None`: look it up).
fn window_in_front_of(pid: u32, main: Option<(HWND, RECT)>) -> bool {
    use windows::Win32::Foundation::{POINT};
    use windows::Win32::UI::WindowsAndMessaging::{
        GA_ROOT, GetAncestor, GetClassNameW, GetForegroundWindow, GetWindowThreadProcessId,
        WindowFromPoint,
    };
    unsafe fn pid_of(hwnd: HWND) -> u32 {
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        pid
    }
    unsafe {
        let fg = GetForegroundWindow();
        if !fg.0.is_null() && pid_of(fg) == pid {
            return true;
        }
        let Some((_, r)) = main.or_else(|| main_window(pid)) else { return false };
        // What is on top at a grid of points across the game window right now? The game counts as
        // in front while enough of it still shows, so a window over part of it (the settings window,
        // a chat) does not hide the overlay; one covering (nearly) all of it does.
        let shows_game = |p: POINT| -> bool {
            let hit = WindowFromPoint(p);
            if hit.0.is_null() {
                return false;
            }
            let root = GetAncestor(hit, GA_ROOT);
            let at = if !root.0.is_null() { root } else { hit };
            if pid_of(at) == pid {
                return true;
            }
            // The overlay itself is click-through and must not count as covering the game.
            let mut class = [0u16; 64];
            let n = GetClassNameW(at, &mut class).max(0) as usize;
            String::from_utf16_lossy(&class[..n.min(class.len())]) == "KasumiWindow"
        };
        let (w, h) = ((r.right - r.left) as i64, (r.bottom - r.top) as i64);
        let mut showing = 0;
        for row in 0..GRID {
            for col in 0..GRID {
                let p = POINT {
                    x: r.left + ((2 * col + 1) as i64 * w / (2 * GRID) as i64) as i32,
                    y: r.top + ((2 * row + 1) as i64 * h / (2 * GRID) as i64) as i32,
                };
                if shows_game(p) {
                    showing += 1;
                    if showing >= MIN_SHOWING {
                        return true;
                    }
                }
            }
        }
        false
    }
}

/// The game window's handle, the overlay area and whether the game is in front, in one lookup. `hint`
/// is the process's main window as last seen: only when it is no longer valid is every window walked.
pub fn game_window_info(pid: u32, hint: Option<HWND>) -> (Option<isize>, Option<(i32, i32, i32, i32)>, bool) {
    let main = hint.and_then(|h| valid_main_window(pid, h)).or_else(|| main_window(pid));
    (main.map(|(h, _)| h.0 as isize), main.and_then(|(h, _)| area_of(h)), window_in_front_of(pid, main))
}

/// The area (left, top, right, bottom) the overlay is placed in, on the monitor the window is on: the
/// whole monitor when the window covers it, else the work area (without the taskbar).
fn area_of(hwnd: HWND) -> Option<(i32, i32, i32, i32)> {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
    use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
    unsafe {
        let mut r = RECT::default();
        if GetWindowRect(hwnd, &mut r).is_err() {
            return None;
        }
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return None;
        }
        // A game covering the whole monitor (fullscreen or borderless) hides the taskbar: use the
        // whole monitor then, so the widgets sit at the real screen edges.
        let m = info.rcMonitor;
        let area = if r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom { m } else { info.rcWork };
        Some((area.left, area.top, area.right, area.bottom))
    }
}

/// Whether the process's main window covers its whole monitor as a game's does (fullscreen or borderless). Not one with a
/// title bar (maximized while the taskbar hides itself), one that lies over others (an overlay or a tool), or a browser's,
/// which is also what many desktop apps are made of.
pub fn covers_monitor(pid: u32) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetWindowLongPtrW, WS_CAPTION, WS_EX_LAYERED, WS_EX_TOOLWINDOW,
    };
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
    let Some((hwnd, r)) = main_window(pid) else { return false };
    unsafe {
        let (style, ex) = (GetWindowLongPtrW(hwnd, GWL_STYLE) as u32, GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32);
        if style & WS_CAPTION.0 == WS_CAPTION.0 || ex & (WS_EX_LAYERED | WS_EX_TOOLWINDOW).0 != 0 {
            return false;
        }
        let mut class = [0u16; 64];
        let n = GetClassNameW(hwnd, &mut class).max(0) as usize;
        let class = String::from_utf16_lossy(&class[..n.min(class.len())]);
        if class.starts_with("Chrome_WidgetWin") || class.starts_with("Mozilla") {
            return false;
        }
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return false;
        }
        let m = info.rcMonitor;
        r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom
    }
}

/// The full path of a process's executable.
pub fn process_path(pid: u32) -> Option<String> {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 260];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_FORMAT(0), PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(h);
        if !ok {
            return None;
        }
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    }
}

/// The file name of a process's executable ("game.exe").
///
/// The collector loop asks for the same few pids 30 times a second, and each lookup is three system
/// calls, so answers are kept for `NAME_TTL`. A pid is not reused by another program within that.
pub fn process_name(pid: u32) -> Option<String> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};
    const NAME_TTL: Duration = Duration::from_secs(2);
    static NAMES: OnceLock<Mutex<HashMap<u32, (Instant, Option<String>)>>> = OnceLock::new();
    let cache = NAMES.get_or_init(Default::default);
    if let Some((at, name)) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(&pid) && at.elapsed() < NAME_TTL {
        return name.clone();
    }
    let name = process_path(pid).and_then(|p| p.rsplit('\\').next().map(str::to_string));
    let mut c = cache.lock().unwrap_or_else(|e| e.into_inner());
    if c.len() > 64 {
        c.retain(|_, (at, _)| at.elapsed() < NAME_TTL);
    }
    c.insert(pid, (Instant::now(), name.clone()));
    name
}

/// The file names (lower case) of every running process's executable, for telling which listed games
/// are running now. Processes Windows won't describe are left out.
pub fn running_exes() -> Vec<String> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };
    // One snapshot holds every process's executable name: no process has to be opened one by one.
    let mut names: Vec<String> = Vec::new();
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return names };
        let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more {
            if entry.th32ProcessID != 0 {
                let n = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
                names.push(String::from_utf16_lossy(&entry.szExeFile[..n]).to_ascii_lowercase());
            }
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    names.sort();
    names.dedup();
    names
}

/// The refresh rate of the display the game is on (`area` is the game's window rectangle, as the
/// collector reports it), or the primary display when that isn't known. Read at most every 2 s.
pub fn refresh_hz(area: Option<(i32, i32, i32, i32)>) -> f32 {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{
        EnumDisplaySettingsW, GetMonitorInfoW, MonitorFromPoint, DEVMODEW, ENUM_CURRENT_SETTINGS, MONITORINFO, MONITORINFOEXW,
        MONITOR_DEFAULTTOPRIMARY,
    };
    use std::time::{Duration, Instant};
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
