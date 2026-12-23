//! The tray icon, what its menu does (see `tray_menu` for how it looks), and the window procedure behind them.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use kasumi::config::HotkeyAction;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{DefWindowProcW, HTTRANSPARENT, PostQuitMessage, WM_DESTROY, WM_NCHITTEST};

// Tray icon.
pub const TRAY_UID: u32 = 1;

pub const WM_TRAY: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 1;

/// What the tray icon's menu offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Settings,
    /// Switches the overlay (`Toggle`) or one widget on or off; the menu stays open.
    Switch(HotkeyAction),
    Quit,
}

/// The icon was right-clicked: the overlay's loop opens the menu.
pub static TRAY_MENU: AtomicBool = AtomicBool::new(false);
pub static TRAY_SETTINGS: AtomicBool = AtomicBool::new(false);
pub static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

pub struct TrayIcon {
    hwnd: HWND,
}

impl TrayIcon {
    pub unsafe fn add(hwnd: HWND) -> Option<Self> {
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

pub fn tray_data(hwnd: HWND) -> windows::Win32::UI::Shell::NOTIFYICONDATAW {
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
pub fn app_icon() -> Option<windows::Win32::UI::WindowsAndMessaging::HICON> {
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
pub unsafe fn refresh_tray_icon(hwnd: HWND) {
    use windows::Win32::UI::Shell::{Shell_NotifyIconW, NIM_MODIFY};
    let _ = Shell_NotifyIconW(NIM_MODIFY, &tray_data(hwnd));
}

pub unsafe fn add_tray_icon(hwnd: HWND) -> bool {
    use windows::Win32::UI::Shell::{Shell_NotifyIconW, NIM_ADD};
    Shell_NotifyIconW(NIM_ADD, &tray_data(hwnd)).as_bool()
}

pub unsafe fn remove_tray_icon(hwnd: HWND) {
    use windows::Win32::UI::Shell::{Shell_NotifyIconW, NIM_DELETE, NOTIFYICONDATAW};
    let nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_UID,
        ..Default::default()
    };
    let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
}

pub unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    use windows::Win32::UI::WindowsAndMessaging::{WM_CONTEXTMENU, WM_LBUTTONUP, WM_RBUTTONUP};
    match msg {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_TRAY => {
            match (lparam.0 & 0xFFFF) as u32 {
                WM_LBUTTONUP => TRAY_SETTINGS.store(true, Ordering::Relaxed),
                WM_RBUTTONUP | WM_CONTEXTMENU => TRAY_MENU.store(true, Ordering::Relaxed),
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
