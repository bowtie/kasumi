//! Whether variable refresh (G-Sync, G-Sync Compatible) runs on a display, from the NVIDIA driver's public
//! interface (NVAPI, nvapi64.dll). Windows itself only knows whether it is allowed.

use windows::Win32::Foundation::HWND;
use windows::core::{s, w};

/// Function ids from NVIDIA's nvapi_interface.h.
const INITIALIZE: u32 = 0x0150_e828;
const DISPLAY_ID_BY_NAME: u32 = 0xae45_7190;
const GET_VRR_INFO: u32 = 0xdf8f_da57;
const GET_MONITOR_CAPABILITIES: u32 = 0x3b05_c7e1;

/// NV_GET_VRR_INFO_V1: the version, one word of flags, reserved.
#[repr(C)]
#[derive(Default)]
struct VrrInfo {
    version: u32,
    flags: u32,
    reserved: [u32; 4],
}
/// MAKE_NVAPI_VERSION(NV_GET_VRR_INFO_V1, 1)
const VRR_INFO_V1: u32 = std::mem::size_of::<VrrInfo>() as u32 | (1 << 16);

/// NV_MONITOR_CAPABILITIES_V1; `data` is a union, its first byte the flags for the generic type.
#[repr(C)]
struct MonitorCaps {
    version: u32,
    size: u16,
    info_type: u32,
    connector: u32,
    valid: u8,
    data: [u8; 49],
}
const MONITOR_CAPS_V1: u32 = std::mem::size_of::<MonitorCaps>() as u32 | (1 << 16);
/// NV_MONITOR_CAPS_TYPE_GENERIC
const CAPS_GENERIC: u32 = 0x1002;

type CapsFn = unsafe extern "C" fn(u32, *mut MonitorCaps) -> i32;
type DisplayIdFn = unsafe extern "C" fn(*const u8, *mut u32) -> i32;
type InfoFn = unsafe extern "C" fn(u32, *mut VrrInfo) -> i32;
type Function = *const core::ffi::c_void;

pub struct Vrr {
    display_id: DisplayIdFn,
    info: InfoFn,
    caps: Option<CapsFn>,
}

impl Vrr {
    /// `None` without an NVIDIA driver, or with one too old to tell (before 525).
    pub fn open() -> Option<Vrr> {
        use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
        unsafe {
            let lib = LoadLibraryExW(w!("nvapi64.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            let query: unsafe extern "C" fn(u32) -> Function = std::mem::transmute(GetProcAddress(lib, s!("nvapi_QueryInterface"))?);
            let get = |id: u32| Some(query(id)).filter(|f| !f.is_null());
            let init: unsafe extern "C" fn() -> i32 = std::mem::transmute(get(INITIALIZE)?);
            let vrr = Vrr {
                display_id: std::mem::transmute::<Function, DisplayIdFn>(get(DISPLAY_ID_BY_NAME)?),
                info: std::mem::transmute::<Function, InfoFn>(get(GET_VRR_INFO)?),
                caps: get(GET_MONITOR_CAPABILITIES).map(|f| std::mem::transmute::<Function, CapsFn>(f)),
            };
            (init() == 0).then_some(vrr)
        }
    }

    /// How the display `window` is on refreshes at the game's pace right now ("G-Sync" or "VRR"), or "off"; `None` if the display can't, or the driver
    /// doesn't know it (it hangs on another card).
    pub fn state_at(&self, window: HWND) -> Option<&'static str> {
        use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MONITORINFOEXW, MonitorFromWindow};
        unsafe {
            let mut mi = MONITORINFOEXW::default();
            mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
            let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONULL);
            GetMonitorInfoW(monitor, &mut mi as *mut MONITORINFOEXW as *mut MONITORINFO).ok().ok()?;
            // Device names ("\\.\DISPLAY1") are plain ASCII.
            let mut name: Vec<u8> = mi.szDevice.iter().take_while(|&&c| c != 0).map(|&c| c as u8).collect();
            name.push(0);
            let mut id = 0u32;
            if (self.display_id)(name.as_ptr(), &mut id) != 0 {
                return None;
            }
            let mut info = VrrInfo { version: VRR_INFO_V1, ..Default::default() };
            if (self.info)(id, &mut info) != 0 {
                return None;
            }
            Some(if vrr_state(info.flags)? { technology(self.capabilities(id)) } else { "off" })
        }
    }

    /// The monitor's generic capability flags.
    unsafe fn capabilities(&self, id: u32) -> Option<u8> {
        let size = std::mem::size_of::<MonitorCaps>() as u16;
        let mut caps = MonitorCaps { version: MONITOR_CAPS_V1, size, info_type: CAPS_GENERIC, connector: 0, valid: 0, data: [0; 49] };
        let ok = unsafe { (self.caps?)(id, &mut caps) } == 0;
        (ok && caps.valid & 1 != 0).then_some(caps.data[0])
    }
}

/// Bit 2 is set for a monitor with NVIDIA's own G-Sync hardware, clear for an adaptive sync one. Those are
/// sold as FreeSync, G-Sync Compatible or both, and the driver doesn't say which: just "VRR".
fn technology(caps: Option<u8>) -> &'static str {
    if caps.is_some_and(|c| c & 4 != 0) { "G-Sync" } else { "VRR" }
}

/// From the flags: active (bit 0), possible on this display (1), requested (2), indicator shown (3), the
/// display is in the mode (4).
fn vrr_state(flags: u32) -> Option<bool> {
    let bit = |n: u32| flags & (1 << n) != 0;
    if bit(0) && bit(4) { Some(true) } else { bit(1).then_some(false) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vrr_flags() {
        assert_eq!(std::mem::size_of::<VrrInfo>(), 24);
        assert_eq!((std::mem::size_of::<MonitorCaps>(), std::mem::offset_of!(MonitorCaps, data)), (68, 17));
        assert_eq!(technology(Some(0b10001)), "VRR", "as read from an ASUS VG279");
        assert_eq!(technology(Some(0b10101)), "G-Sync");
        assert_eq!(technology(None), "VRR");
        assert_eq!(vrr_state(0b10111), Some(true), "as read with a game on a G-Sync display");
        assert_eq!(vrr_state(0b00010), Some(false), "could, but isn't");
        assert_eq!(vrr_state(0b10110), Some(false));
        assert_eq!(vrr_state(0), None, "a display without it");
    }
}
