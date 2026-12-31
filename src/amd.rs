//! What AMD's own library says about a Radeon: its power, what holds its clocks back, and its temperature, through ADL
//! (atiadlxx.dll, which the driver puts in System32; loaded at run time, from there and nowhere else). Every function and
//! structure is as AMD's display-library SDK lays them out (include/adl_structures.h, adl_defines.h), and is read the
//! way PresentMon and LibreHardwareMonitor read it.
//!
//! Not yet tried on a real Radeon. It only loads when `vendors::others_enabled` says so, until someone has.

use crate::hw::{GpuReadout, NoFigures, PciPlace, LIMIT_CURRENT, LIMIT_HEAT, LIMIT_POWER};
use windows::core::{s, w};
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

/// ADL_CONTEXT_HANDLE: what every ADL2 function takes first.
type Context = *mut core::ffi::c_void;

const ADL_OK: i32 = 0;
/// ADL_MAX_PATH
const PATH: usize = 256;
/// ADL_PMLOG_MAX_SENSORS
const SENSORS: usize = 256;
/// PMLOG_TEMPERATURE_EDGE, in degrees C.
const TEMPERATURE: usize = 8;
/// PMLOG_ASIC_POWER, in watts.
const POWER: usize = 23;
/// PMLOG_THROTTLER_STATUS: a bit map of what held the clocks back in the last sampling period.
const THROTTLER: usize = 35;
const THROTTLE_POWER: i32 = 1 << 0;
const THROTTLE_THERMAL: i32 = 1 << 1;
const THROTTLE_CURRENT: i32 = 1 << 2;
/// The Overdrive interfaces from which ADL2_Overdrive6_CurrentPower_Get gives the power, in 256ths of a watt.
const OVERDRIVE_POWER: std::ops::RangeInclusive<i32> = 6..=7;
/// Overdrive 8: PMLog, with the power in watts, the limits and the temperature.
const OVERDRIVE_PMLOG: i32 = 8;
/// ODN_GPU_TOTAL_POWER: the power to ask Overdrive 6 for.
const TOTAL_POWER: i32 = 0;

/// The most adapters there could be, and the most watts and degrees a card could have and still be read right: beyond,
/// the figures are not believed.
const MOST_ADAPTERS: i32 = 64;
const MOST_POWER: i32 = 1000;
const MOST_DEGREES: i32 = 200;

/// AdapterInfo as Windows has it.
#[repr(C)]
#[allow(dead_code)] // fields mirror the C layout; not all are read
struct AdapterInfo {
    size: i32,
    index: i32,
    udid: [u8; PATH],
    bus: i32,
    device: i32,
    function: i32,
    vendor: i32,
    name: [u8; PATH],
    display: [u8; PATH],
    present: i32,
    exists: i32,
    driver_path: [u8; PATH],
    driver_path_ext: [u8; PATH],
    pnp: [u8; PATH],
    os_display: i32,
}

impl AdapterInfo {
    /// All zeros but the size, which ADL asks each to carry.
    fn blank() -> AdapterInfo {
        // SAFETY: zeros are a value of every field (bytes, ints).
        let mut info: AdapterInfo = unsafe { std::mem::zeroed() };
        info.size = std::mem::size_of::<AdapterInfo>() as i32;
        info
    }
}

/// ADLSingleSensorData
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Sensor {
    supported: i32,
    value: i32,
}

/// ADLPMLogDataOutput
#[repr(C)]
struct PmLog {
    size: i32,
    sensors: [Sensor; SENSORS],
}

const _: () = {
    assert!(std::mem::size_of::<AdapterInfo>() == 1572);
    assert!(std::mem::size_of::<Sensor>() == 8);
    assert!(std::mem::size_of::<PmLog>() == 2052);
};

/// ADL asks for memory through this one.
type Alloc = unsafe extern "C" fn(i32) -> *mut core::ffi::c_void;

/// The functions read, by name. Each takes the context first.
#[derive(Clone, Copy)]
struct AdlFns {
    destroy: unsafe extern "C" fn(Context) -> i32,
    count: unsafe extern "C" fn(Context, *mut i32) -> i32,
    adapters: unsafe extern "C" fn(Context, *mut AdapterInfo, i32) -> i32,
    caps: unsafe extern "C" fn(Context, i32, *mut i32, *mut i32, *mut i32) -> i32,
    /// ADL2_Overdrive6_CurrentPower_Get
    power: Option<unsafe extern "C" fn(Context, i32, i32, *mut i32) -> i32>,
    /// ADL2_New_QueryPMLogData_Get
    pmlog: Option<unsafe extern "C" fn(Context, i32, *mut PmLog) -> i32>,
}

/// The C library's allocator, as PresentMon's is. ADL keeps what it asks for.
unsafe extern "C" fn allocate(size: i32) -> *mut core::ffi::c_void {
    unsafe extern "C" {
        fn malloc(size: usize) -> *mut core::ffi::c_void;
    }
    // SAFETY: malloc takes any size.
    unsafe { malloc(size.max(0) as usize) }
}

/// AMD's cards through ADL; closed when dropped.
pub struct Amd {
    /// None only for the tests' made-up driver.
    lib: Option<HMODULE>,
    context: Context,
    fns: Option<AdlFns>,
    /// At least one: its index, where it is if ADL says, and the Overdrive interface it has.
    devices: Vec<(i32, Option<PciPlace>, i32)>,
}

// The context is only used from the thread that owns the Amd value.
unsafe impl Send for Amd {}

impl Drop for Amd {
    fn drop(&mut self) {
        unsafe {
            if let Some(fns) = &self.fns {
                (fns.destroy)(self.context);
            }
            // An updated driver brings its own atiadlxx.dll, which only loads once the old one is let go.
            if let Some(lib) = self.lib {
                let _ = FreeLibrary(lib);
            }
        }
    }
}

impl Amd {
    /// None without an AMD driver, or with one that doesn't answer.
    pub fn open() -> Option<Amd> {
        unsafe {
            let lib = LoadLibraryExW(w!("atiadlxx.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            let loaded = Self::load(lib);
            if loaded.is_none() {
                // Not usable: don't keep the library mapped.
                let _ = FreeLibrary(lib);
            }
            loaded
        }
    }

    unsafe fn load(lib: HMODULE) -> Option<Amd> {
        unsafe {
            macro_rules! sym {
                ($name:expr) => {
                    GetProcAddress(lib, $name).map(|f| std::mem::transmute(f))
                };
            }
            let create: unsafe extern "C" fn(Alloc, i32, *mut Context) -> i32 = sym!(s!("ADL2_Main_Control_Create"))?;
            let fns = AdlFns {
                destroy: sym!(s!("ADL2_Main_Control_Destroy"))?,
                count: sym!(s!("ADL2_Adapter_NumberOfAdapters_Get"))?,
                adapters: sym!(s!("ADL2_Adapter_AdapterInfo_Get"))?,
                caps: sym!(s!("ADL2_Overdrive_Caps"))?,
                power: sym!(s!("ADL2_Overdrive6_CurrentPower_Get")),
                pmlog: sym!(s!("ADL2_New_QueryPMLogData_Get")),
            };
            let mut context: Context = std::ptr::null_mut();
            // 1: the adapters that are present and enabled, as PresentMon asks.
            if create(allocate, 1, &mut context) != ADL_OK || context.is_null() {
                return None;
            }
            match adapters(&fns, context) {
                Some(devices) => Some(Amd { lib: Some(lib), context, fns: Some(fns), devices }),
                None => {
                    (fns.destroy)(context);
                    None
                }
            }
        }
    }

    /// Where its cards are, for the diagnostic (see `vendors::diagnose`).
    pub fn places(&self) -> Vec<Option<PciPlace>> {
        self.devices.iter().map(|d| d.1).collect()
    }

    /// The card at `card`, or the first one where that is not known.
    pub fn read(&self, _game_pid: Option<u32>, card: Option<PciPlace>) -> Result<GpuReadout, NoFigures> {
        let known = card.filter(|_| self.devices.iter().all(|d| d.1.is_some()));
        let Some(&(index, _, overdrive)) = self.devices.iter().find(|d| known.is_none() || d.1 == known) else {
            return Err(NoFigures::OtherCard);
        };
        let Some(fns) = &self.fns else {
            return Err(NoFigures::DriverGone);
        };
        match read_with(fns, self.context, index, overdrive) {
            Some(read) => Ok(read),
            None => Err(NoFigures::DriverGone),
        }
    }
}

/// The adapters with an Overdrive interface that says something, each with where it is and that interface. A GPU has
/// one or two index handles (ADL's word): the first of each place is asked. `None` if ADL says nothing or there is none.
fn adapters(fns: &AdlFns, context: Context) -> Option<Vec<(i32, Option<PciPlace>, i32)>> {
    let mut devices: Vec<(i32, Option<PciPlace>, i32)> = Vec::new();
    // SAFETY: the functions are called as ADL declares them, on this thread only.
    unsafe {
        let mut n = 0;
        if (fns.count)(context, &mut n) != ADL_OK || !(1..=MOST_ADAPTERS).contains(&n) {
            return None;
        }
        let mut infos: Vec<AdapterInfo> = (0..n).map(|_| AdapterInfo::blank()).collect();
        let size = n as usize * std::mem::size_of::<AdapterInfo>();
        if (fns.adapters)(context, infos.as_mut_ptr(), size as i32) != ADL_OK {
            return None;
        }
        for info in &infos {
            let (mut supported, mut enabled, mut overdrive) = (0, 0, 0);
            if (fns.caps)(context, info.index, &mut supported, &mut enabled, &mut overdrive) != ADL_OK || supported == 0 || enabled == 0 {
                continue;
            }
            if !(OVERDRIVE_POWER.contains(&overdrive) || overdrive == OVERDRIVE_PMLOG) {
                continue;
            }
            if !(0..=255).contains(&info.bus) || !(0..=31).contains(&info.device) {
                continue;
            }
            let place = Some((info.bus as u32, info.device as u32));
            if devices.iter().any(|d| d.1 == place) {
                continue;
            }
            devices.push((info.index, place, overdrive));
        }
    }
    (!devices.is_empty()).then_some(devices)
}

/// What the adapter says, or `None` if nothing answered: the driver is gone then.
fn read_with(fns: &AdlFns, context: Context, index: i32, overdrive: i32) -> Option<GpuReadout> {
    let mut r = GpuReadout::default();
    let mut answered = false;
    // SAFETY: the functions are called as ADL declares them, on this thread only.
    unsafe {
        if overdrive == OVERDRIVE_PMLOG && let Some(pmlog) = fns.pmlog {
            let mut log = PmLog { size: std::mem::size_of::<PmLog>() as i32, sensors: [Sensor::default(); SENSORS] };
            if pmlog(context, index, &mut log) == ADL_OK {
                answered = true;
                let sensor = |i: usize| (log.sensors[i].supported != 0).then_some(log.sensors[i].value);
                if let Some(t) = sensor(TEMPERATURE).filter(|t| (0..=MOST_DEGREES).contains(t)) {
                    r.temp_c = Some(t as u32);
                }
                if let Some(w) = sensor(POWER).filter(|w| (0..=MOST_POWER).contains(w)) {
                    r.power_w = Some(w as f64);
                }
                if let Some(bits) = sensor(THROTTLER) {
                    r.slowdown = limits(bits);
                }
            }
        }
        if r.power_w.is_none() && OVERDRIVE_POWER.contains(&overdrive) && let Some(power) = fns.power {
            let mut w = 0;
            if power(context, index, TOTAL_POWER, &mut w) == ADL_OK && (0..=MOST_POWER * 256).contains(&w) {
                answered = true;
                r.power_w = Some(w as f64 / 256.0);
            }
        }
    }
    answered.then_some(r)
}

/// PMLOG_THROTTLER_STATUS as the bits every maker shares.
fn limits(bits: i32) -> u64 {
    let mut limits = 0;
    if bits & THROTTLE_POWER != 0 {
        limits |= LIMIT_POWER;
    }
    if bits & THROTTLE_THERMAL != 0 {
        limits |= LIMIT_HEAT;
    }
    if bits & THROTTLE_CURRENT != 0 {
        limits |= LIMIT_CURRENT;
    }
    limits
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    // A made-up driver, answering by the bits of the context: bit 0 no temperature, bits 1.. the limits,
    // bit 4 nothing at all.
    unsafe extern "C" fn destroy(_: Context) -> i32 {
        ADL_OK
    }
    unsafe extern "C" fn nothing(_: Context, _: *mut i32) -> i32 {
        -1
    }
    unsafe extern "C" fn no_adapters(_: Context, _: *mut AdapterInfo, _: i32) -> i32 {
        -1
    }
    unsafe extern "C" fn no_caps(_: Context, _: i32, _: *mut i32, _: *mut i32, _: *mut i32) -> i32 {
        -1
    }
    unsafe extern "C" fn pmlog(context: Context, _: i32, log: *mut PmLog) -> i32 {
        // SAFETY: the caller hands in a whole PmLog.
        unsafe {
            (*log).sensors[TEMPERATURE] = Sensor { supported: (context as usize & 1 == 0) as i32, value: 74 };
            (*log).sensors[POWER] = Sensor { supported: 1, value: 213 };
            (*log).sensors[THROTTLER] = Sensor { supported: 1, value: (context as usize >> 1) as i32 };
            if context as usize & 16 == 0 { ADL_OK } else { -1 }
        }
    }
    unsafe extern "C" fn power(context: Context, _: i32, kind: i32, out: *mut i32) -> i32 {
        // SAFETY: the caller hands in an int.
        unsafe {
            *out = if kind == TOTAL_POWER { 51200 } else { 0 };
            if context as usize & 16 == 0 { ADL_OK } else { -1 }
        }
    }
    fn fakes() -> AdlFns {
        AdlFns { destroy, count: nothing, adapters: no_adapters, caps: no_caps, power: Some(power), pmlog: Some(pmlog) }
    }
    fn amd(devices: Vec<(i32, Option<PciPlace>, i32)>) -> Amd {
        Amd { lib: None, context: 0usize as Context, fns: Some(fakes()), devices }
    }

    #[test]
    fn power_is_in_watts_whichever_overdrive_says_it() {
        let (overdrive8, overdrive6) = (read_with(&fakes(), 0usize as Context, 0, 8).unwrap(), read_with(&fakes(), 0usize as Context, 0, 6).unwrap());
        assert_eq!(overdrive8.power_w, Some(213.0));
        assert_eq!(overdrive6.power_w, Some(200.0));
        assert_eq!(overdrive6.temp_c, None, "Overdrive 6 has no PMLog to read the temperature from");
    }

    #[test]
    fn what_holds_the_clocks_back_is_named_as_for_every_maker() {
        let read = |bits: usize| read_with(&fakes(), (bits << 1) as Context, 0, 8).unwrap();
        let all = read(0b111);
        assert_eq!(all.slowdown, LIMIT_POWER | LIMIT_HEAT | LIMIT_CURRENT);
        assert_eq!(crate::hw::slowdown_name(all.slowdown), Some("heat limit"), "the most serious first");
        assert_eq!(crate::hw::slowdown_name(read(0b101).slowdown), Some("power limit"), "a current limit is a power limit");
        assert_eq!(crate::hw::slowdown_name(read(0).slowdown), None);
        assert_eq!(read(0).power_w, Some(213.0), "limits off says nothing about the power");
    }

    #[test]
    fn a_driver_that_answers_nothing_is_gone() {
        assert!(read_with(&fakes(), 16usize as Context, 0, 8).is_none());
        assert!(read_with(&fakes(), 16usize as Context, 0, 7).is_none());
        // No temperature is still an answer.
        assert!(read_with(&fakes(), 1usize as Context, 0, 8).is_some());
    }

    #[test]
    fn the_card_asked_for_is_the_card_read() {
        let two = amd(vec![(1, Some((1, 0)), 8), (2, Some((3, 0)), 7)]);
        assert_eq!(two.places(), vec![Some((1, 0)), Some((3, 0))]);
        // The second card, by its place: Overdrive 7, so its power comes in 256ths.
        assert_eq!(two.read(None, Some((3, 0))).unwrap().power_w, Some(200.0));
        assert_eq!(two.read(Some(42), Some((9, 9))).err(), Some(NoFigures::OtherCard));
        // Without a place to go by, the first.
        assert_eq!(two.read(None, None).unwrap().power_w, Some(213.0));
        // A place is only believed when every card says where it is.
        let unsure = amd(vec![(1, None, 8), (2, Some((3, 0)), 7)]);
        assert_eq!(unsure.read(None, Some((3, 0))).unwrap().power_w, Some(213.0));
    }

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..Default::default() })]

        /// Whatever a sensor says, what is shown could be a card's: no watts beyond a thousand, no degrees beyond two hundred.
        #[test]
        fn figures_a_card_could_have(degrees in any::<i32>(), watts in any::<i32>()) {
            unsafe extern "C" fn odd(context: Context, _: i32, log: *mut PmLog) -> i32 {
                // SAFETY: the caller hands in a whole PmLog.
                unsafe {
                    (*log).sensors[TEMPERATURE] = Sensor { supported: 1, value: context as i32 };
                    (*log).sensors[POWER] = Sensor { supported: 1, value: (context as usize >> 32) as i32 };
                    ADL_OK
                }
            }
            let context = (watts as u32 as usize) << 32 | degrees as u32 as usize;
            let fns = AdlFns { pmlog: Some(odd), ..fakes() };
            let read = read_with(&fns, context as Context, 0, 8).unwrap();
            prop_assert!(read.temp_c.is_none_or(|t| t <= MOST_DEGREES as u32));
            prop_assert!(read.power_w.is_none_or(|w| w <= MOST_POWER as f64));
        }
    }
}
