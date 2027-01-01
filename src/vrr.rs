//! Whether variable refresh (G-Sync, G-Sync Compatible) runs on a display, from the public interface of the driver
//! of the card it hangs on. Windows itself only knows whether it is allowed. NVIDIA's (NVAPI, nvapi64.dll) is the
//! one probe so far: AMD's and Intel's have yet to be read off their headers, and each goes behind `Probe`.

use windows::Win32::Foundation::HWND;
use windows::core::{s, w};

/// How the displays of one maker's cards refresh, said by its driver.
trait Probe: Send {
    /// How the display `window` is on refreshes at the game's pace right now ("G-Sync" or "VRR"), or "off"; `None`
    /// if this driver doesn't know the display (it hangs on another maker's card).
    fn state_at(&self, window: HWND) -> Option<&'static str>;
}

/// Every maker's driver that can say, asked in turn: the first that knows the display answers.
pub struct Vrr {
    probes: Vec<Box<dyn Probe + Send>>,
}

impl Vrr {
    /// `None` without a driver that can say (an NVIDIA one before 525 can't).
    pub fn open() -> Option<Vrr> {
        let probes: Vec<Box<dyn Probe + Send>> = Nvidia::open().map(|nvidia| vec![Box::new(nvidia) as Box<dyn Probe + Send>]).unwrap_or_default();
        (!probes.is_empty()).then_some(Vrr { probes })
    }

    /// How the display `window` is on refreshes at the game's pace right now ("G-Sync" or "VRR"), or "off"; `None` if no
    /// driver knows it.
    pub fn state_at(&self, window: HWND) -> Option<&'static str> {
        self.probes.iter().find_map(|probe| probe.state_at(window))
    }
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
struct Nvidia {
    display_id: DisplayIdFn,
    info: InfoFn,
    caps: Option<CapsFn>,
}

impl Nvidia {
    /// `None` without an NVIDIA driver, or with one too old to tell (before 525).
    fn open() -> Option<Nvidia> {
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
}

impl Probe for Nvidia {
    fn state_at(&self, window: HWND) -> Option<&'static str> {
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
