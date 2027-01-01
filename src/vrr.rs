//! Whether variable refresh (G-Sync, G-Sync Compatible) runs on a display, from the public interface of the driver
//! of the card it hangs on. Windows itself only knows whether it is allowed. NVIDIA's (NVAPI, nvapi64.dll) says
//! whether it runs right now. AMD's and Intel's only say whether it is switched on for the display, so they are asked
//! through the libraries `vendors` has open, and the overlay goes by how the game presents (`widget::mode_text`).

use crate::hw::PciPlace;
use windows::Win32::Foundation::{HWND, LUID};
use windows::core::{s, w};

/// A display that is on, as the makers' libraries know it.
#[derive(Clone, Debug, PartialEq)]
pub struct Display {
    /// What Windows calls it ("\\\\.\\DISPLAY1"), as AMD's library does too.
    pub name: String,
    /// The number Windows has for each monitor that shows it (more than one when it is duplicated), which Intel's
    /// library goes by, and where the card is that the monitor hangs on, if Windows says.
    pub targets: Vec<(Option<PciPlace>, u32)>,
}

/// What Windows calls the display `window` is on ("\\\\.\\DISPLAY1").
pub fn display_of(window: HWND) -> Option<String> {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MONITORINFOEXW, MonitorFromWindow};
    let mut mi = MONITORINFOEXW::default();
    mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: the structure is whole and says its size.
    unsafe {
        let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONULL);
        GetMonitorInfoW(monitor, &mut mi as *mut MONITORINFOEXW as *mut MONITORINFO).ok().ok()?;
    }
    Some(until_zero(&mi.szDevice))
}

fn until_zero(name: &[u16]) -> String {
    String::from_utf16_lossy(name.split(|&c| c == 0).next().unwrap_or_default())
}

/// The displays that are on.
pub fn displays() -> Vec<Display> {
    use windows::Win32::Devices::Display::{
        DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO,
        DISPLAYCONFIG_SOURCE_DEVICE_NAME, DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
    };
    let cards = crate::gpu::cards_by_luid();
    let place = |luid: LUID| cards.iter().find(|c| c.0.LowPart == luid.LowPart && c.0.HighPart == luid.HighPart).and_then(|c| c.2);
    let (mut paths, mut modes): (Vec<DISPLAYCONFIG_PATH_INFO>, Vec<DISPLAYCONFIG_MODE_INFO>) = Default::default();
    // SAFETY: Windows fills at most as many entries as it is told there is room for.
    unsafe {
        let (mut n, mut m) = (0, 0);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut n, &mut m).is_err() {
            return Vec::new();
        }
        paths.resize(n as usize, Default::default());
        modes.resize(m as usize, Default::default());
        if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut n, paths.as_mut_ptr(), &mut m, modes.as_mut_ptr(), None).is_err() {
            return Vec::new();
        }
        paths.truncate(n as usize);
    }
    let mut displays: Vec<Display> = Vec::new();
    for path in paths {
        let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size: std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                adapterId: path.sourceInfo.adapterId,
                id: path.sourceInfo.id,
            },
            ..Default::default()
        };
        // SAFETY: the structure is whole and its header says what it is and its size.
        if unsafe { DisplayConfigGetDeviceInfo(&mut source.header) } != 0 {
            continue;
        }
        let name = until_zero(&source.viewGdiDeviceName);
        let target = (place(path.targetInfo.adapterId), path.targetInfo.id);
        match displays.iter_mut().find(|d| d.name == name) {
            Some(display) => display.targets.push(target),
            None => displays.push(Display { name, targets: vec![target] }),
        }
    }
    displays
}

/// What several monitors that show one display say together: on if it is on for one, `None` if none can.
pub fn together(said: impl IntoIterator<Item = bool>) -> Option<bool> {
    said.into_iter().reduce(|a, b| a || b)
}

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

/// NVIDIA's driver through NVAPI.
pub struct Nvidia {
    display_id: DisplayIdFn,
    info: InfoFn,
    caps: Option<CapsFn>,
}

impl Nvidia {
    /// `None` without an NVIDIA driver, or with one too old to tell (before 525).
    pub fn open() -> Option<Nvidia> {
        use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
        unsafe {
            let lib = LoadLibraryExW(w!("nvapi64.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            let query: unsafe extern "C" fn(u32) -> Function = std::mem::transmute(GetProcAddress(lib, s!("nvapi_QueryInterface"))?);
            let get = |id: u32| Some(query(id)).filter(|f| !f.is_null());
            let init: unsafe extern "C" fn() -> i32 = std::mem::transmute(get(INITIALIZE)?);
            let nvidia = Nvidia {
                display_id: std::mem::transmute::<Function, DisplayIdFn>(get(DISPLAY_ID_BY_NAME)?),
                info: std::mem::transmute::<Function, InfoFn>(get(GET_VRR_INFO)?),
                caps: get(GET_MONITOR_CAPABILITIES).map(|f| std::mem::transmute::<Function, CapsFn>(f)),
            };
            (init() == 0).then_some(nvidia)
        }
    }

    /// The monitor's generic capability flags.
    unsafe fn capabilities(&self, id: u32) -> Option<u8> {
        let size = std::mem::size_of::<MonitorCaps>() as u16;
        let mut caps = MonitorCaps { version: MONITOR_CAPS_V1, size, info_type: CAPS_GENERIC, connector: 0, valid: 0, data: [0; 49] };
        let ok = unsafe { (self.caps?)(id, &mut caps) } == 0;
        (ok && caps.valid & 1 != 0).then_some(caps.data[0])
    }

    /// How `display` ("\\\\.\\DISPLAY1") refreshes at the game's pace right now ("G-Sync" or "VRR"), or "off"; `None` if
    /// the driver doesn't know it (it hangs on another maker's card).
    pub fn state_of(&self, display: &str) -> Option<&'static str> {
        let name = std::ffi::CString::new(display).ok()?;
        // SAFETY: the name ends in a zero, and each structure says its version and size.
        unsafe {
            let mut id = 0u32;
            if (self.display_id)(name.as_ptr().cast(), &mut id) != 0 {
                return None;
            }
            let mut info = VrrInfo { version: VRR_INFO_V1, ..Default::default() };
            if (self.info)(id, &mut info) != 0 {
                return None;
            }
            Some(if vrr_state(info.flags)? { technology(self.capabilities(id)) } else { "off" })
        }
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
