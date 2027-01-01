//! What AMD's own library says about a Radeon: its power, what holds its clocks back, and its temperature, through ADL
//! (atiadlxx.dll, which the driver puts in System32; loaded at run time, from there and nowhere else). Every function and
//! structure is as AMD's display-library SDK lays them out (include/adl_structures.h, adl_defines.h), and is read the
//! way PresentMon and LibreHardwareMonitor read it.
//!
//! Not yet tried on a real Radeon. A file keeps it from loading, should it go wrong (see `vendors::others_enabled`).

use crate::hw::{GpuReadout, NoFigures, PciPlace, LIMIT_CURRENT, LIMIT_HEAT, LIMIT_POWER};
use crate::vrr::{Display, together};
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

/// ADL_DISPLAY_DISPLAYINFO_DISPLAYCONNECTED and ADL_DISPLAY_DISPLAYINFO_DISPLAYMAPPED: the monitor is there and shows
/// something.
const DISPLAY_ON: i32 = 1 | 2;
/// The most monitors an adapter could have.
const MOST_DISPLAYS: i32 = 64;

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

/// ADLDisplayInfo, with the ADLDisplayID it starts with.
#[repr(C)]
#[allow(dead_code)] // fields mirror the C layout; not all are read
struct DisplayInfo {
    logical: i32,
    physical: i32,
    logical_adapter: i32,
    physical_adapter: i32,
    controller: i32,
    name: [u8; PATH],
    manufacturer: [u8; PATH],
    kind: i32,
    output: i32,
    connector: i32,
    mask: i32,
    value: i32,
}

const _: () = {
    assert!(std::mem::size_of::<DisplayInfo>() == 552);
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
    /// ADL2_Display_DisplayInfo_Get: the adapter, how many monitors, the monitors (in memory `allocate` gave), and
    /// whether to look for new ones.
    displays: Option<unsafe extern "C" fn(Context, i32, *mut i32, *mut *mut DisplayInfo, i32) -> i32>,
    /// ADL2_Display_FreeSyncState_Get: the adapter and the monitor, then what FreeSync is switched on for now and by
    /// default, and the least and the most it refreshes at. Not in the headers, but in AMD's own sample
    /// (AMDDisplayTool/Adl.h), which takes any use it is switched on for as on.
    freesync: Option<unsafe extern "C" fn(Context, i32, i32, *mut i32, *mut i32, *mut i32, *mut i32) -> i32>,
}

unsafe extern "C" {
    fn malloc(size: usize) -> *mut core::ffi::c_void;
    fn free(memory: *mut core::ffi::c_void);
}

/// The C library's allocator, as PresentMon's is. What ADL hands over in it is for the caller to free.
unsafe extern "C" fn allocate(size: i32) -> *mut core::ffi::c_void {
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
                displays: sym!(s!("ADL2_Display_DisplayInfo_Get")),
                freesync: sym!(s!("ADL2_Display_FreeSyncState_Get")),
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

    /// Whether FreeSync is switched on for `display`; `None` if its monitor can't, or hangs on another maker's card.
    pub fn vrr(&self, display: &Display) -> Option<bool> {
        freesync(self.fns.as_ref()?, self.context, &display.name)
    }
}

/// Every adapter handle ADL has. `None` if it says nothing or there is none.
fn handles(fns: &AdlFns, context: Context) -> Option<Vec<AdapterInfo>> {
    // SAFETY: the functions are called as ADL declares them, on this thread only.
    unsafe {
        let mut n = 0;
        if (fns.count)(context, &mut n) != ADL_OK || !(1..=MOST_ADAPTERS).contains(&n) {
            return None;
        }
        let mut infos: Vec<AdapterInfo> = (0..n).map(|_| AdapterInfo::blank()).collect();
        let size = n as usize * std::mem::size_of::<AdapterInfo>();
        ((fns.adapters)(context, infos.as_mut_ptr(), size as i32) == ADL_OK).then_some(infos)
    }
}

/// Whether FreeSync is switched on for the display Windows calls `name`. Each display has an adapter handle of its own,
/// which goes by that name, and one or more monitors.
fn freesync(fns: &AdlFns, context: Context, name: &str) -> Option<bool> {
    let (displays, state) = (fns.displays?, fns.freesync?);
    let mut said = Vec::new();
    for adapter in handles(fns, context)? {
        if adapter.present == 0 || adapter.display.split(|&c| c == 0).next() != Some(name.as_bytes()) {
            continue;
        }
        let (mut n, mut list) = (0, std::ptr::null_mut());
        // SAFETY: the functions are called as ADL declares them, on this thread only; the list holds as many as ADL says,
        // in memory from `allocate`.
        unsafe {
            if displays(context, adapter.index, &mut n, &mut list, 0) == ADL_OK && !list.is_null() && (1..=MOST_DISPLAYS).contains(&n) {
                for monitor in std::slice::from_raw_parts(list, n as usize) {
                    if monitor.logical_adapter != adapter.index || monitor.value & DISPLAY_ON != DISPLAY_ON {
                        continue;
                    }
                    let (mut now, mut usual, mut least, mut most) = (0, 0, 0, 0);
                    let answered = state(context, adapter.index, monitor.logical, &mut now, &mut usual, &mut least, &mut most) == ADL_OK;
                    // A monitor that can't has no range.
                    if answered && least > 0 && most > least {
                        said.push(now != 0);
                    }
                }
            }
            free(list.cast());
        }
    }
    together(said)
}

/// The adapters with an Overdrive interface that says something, each with where it is and that interface. A GPU has
/// one or two index handles (ADL's word): the first of each place is asked. `None` if ADL says nothing or there is none.
fn adapters(fns: &AdlFns, context: Context) -> Option<Vec<(i32, Option<PciPlace>, i32)>> {
    let mut devices: Vec<(i32, Option<PciPlace>, i32)> = Vec::new();
    // SAFETY: the function is called as ADL declares it, on this thread only.
    unsafe {
        for info in &handles(fns, context)? {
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
            if power(context, index, TOTAL_POWER, &mut w) == ADL_OK {
                answered = true;
                r.power_w = (0..=MOST_POWER * 256).contains(&w).then_some(w as f64 / 256.0);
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

    /// What a made-up driver says of a card; the context points to one for each index.
    #[derive(Clone, Copy, Debug)]
    struct Said {
        answers: bool,
        /// Temperature, power and limits: whether there is one, and its value.
        sensors: [(bool, i32); 3],
        /// Overdrive 6's power, in 256ths of a watt.
        power: i32,
    }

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
    unsafe extern "C" fn pmlog(context: Context, index: i32, log: *mut PmLog) -> i32 {
        // SAFETY: the context points to a `Said` for every index, and the caller hands in a whole PmLog.
        unsafe {
            let said = &*(context as *const Said).add(index as usize);
            for (i, (supported, value)) in [TEMPERATURE, POWER, THROTTLER].into_iter().zip(said.sensors) {
                (*log).sensors[i] = Sensor { supported: supported as i32, value };
            }
            if said.answers { ADL_OK } else { -1 }
        }
    }
    unsafe extern "C" fn power(context: Context, index: i32, kind: i32, out: *mut i32) -> i32 {
        // SAFETY: the context points to a `Said` for every index, and the caller hands in an int.
        unsafe {
            let said = &*(context as *const Said).add(index as usize);
            *out = if kind == TOTAL_POWER { said.power } else { 0 };
            if said.answers { ADL_OK } else { -1 }
        }
    }

    /// A made-up monitor: the display it shows, whether it is on, and what FreeSync says of it.
    #[derive(Clone, Copy, Debug)]
    struct Monitor {
        display: usize,
        on: bool,
        answers: bool,
        uses: i32,
        range: (i32, i32),
    }

    /// How many displays there are; each has an adapter handle with its number.
    const DISPLAYS: usize = 3;

    unsafe extern "C" fn three(_: Context, n: *mut i32) -> i32 {
        // SAFETY: the caller hands in an int.
        unsafe { *n = DISPLAYS as i32 };
        ADL_OK
    }
    unsafe extern "C" fn named(_: Context, infos: *mut AdapterInfo, _: i32) -> i32 {
        for i in 0..DISPLAYS {
            // SAFETY: the caller has room for as many as `three` says.
            let info = unsafe { &mut *infos.add(i) };
            let name = format!("\\\\.\\DISPLAY{}", i + 1);
            info.display[..name.len()].copy_from_slice(name.as_bytes());
            (info.index, info.present) = (i as i32, 1);
        }
        ADL_OK
    }
    /// Lists every monitor for each adapter, as ADL does with those of the others.
    unsafe extern "C" fn monitors(context: Context, _: i32, n: *mut i32, list: *mut *mut DisplayInfo, _: i32) -> i32 {
        // SAFETY: the context points to the monitors, and the list is from the allocator ADL is given.
        unsafe {
            let all = &*(context as *const Vec<Monitor>);
            let size = all.len() * std::mem::size_of::<DisplayInfo>();
            let out = allocate(size as i32).cast::<DisplayInfo>();
            out.cast::<u8>().write_bytes(0, size);
            for (i, m) in all.iter().enumerate() {
                let info = &mut *out.add(i);
                (info.logical, info.logical_adapter, info.value) = (i as i32, m.display as i32, if m.on { DISPLAY_ON } else { 1 });
            }
            (*n, *list) = (all.len() as i32, out);
        }
        ADL_OK
    }
    unsafe extern "C" fn state(context: Context, _: i32, monitor: i32, now: *mut i32, _: *mut i32, least: *mut i32, most: *mut i32) -> i32 {
        // SAFETY: the context points to the monitors, and the caller hands in ints.
        unsafe {
            let m = (&*(context as *const Vec<Monitor>))[monitor as usize];
            (*now, *least, *most) = (m.uses, m.range.0, m.range.1);
            if m.answers { ADL_OK } else { -1 }
        }
    }

    /// Figures a card could have, and any others.
    fn said() -> impl Strategy<Value = Said> {
        let value = || prop_oneof![-5..1200i32, any::<i32>()];
        let sensor = move || (any::<bool>(), value());
        (any::<bool>(), [sensor(), sensor(), sensor()], prop_oneof![-5..300_000i32, any::<i32>()]).prop_map(|(answers, sensors, power)| Said { answers, sensors, power })
    }

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..Default::default() })]

        /// Whatever the driver says of however many cards: the card asked for is the one read, each figure is what the
        /// driver gave, in watts and degrees, or left out if no card could have it, and only a driver that answers nothing
        /// is gone.
        #[test]
        fn a_card_is_read_as_its_driver_says(cards in proptest::collection::vec((said(), 6..=8i32), 1..4), ask in proptest::option::of(0..5usize), unplaced in proptest::option::of(0..4usize)) {
            let all: Vec<Said> = cards.iter().map(|c| c.0).collect();
            let place = |i: usize| (i as u32 + 1, 0);
            let devices = cards.iter().enumerate().map(|(i, c)| (i as i32, (unplaced != Some(i)).then_some(place(i)), c.1)).collect();
            let fns = AdlFns { destroy, count: nothing, adapters: no_adapters, caps: no_caps, power: Some(power), pmlog: Some(pmlog), displays: None, freesync: None };
            let amd = Amd { lib: None, context: all.as_ptr() as Context, fns: Some(fns), devices };
            let seen = amd.read(None, ask.map(place));
            // A place is only gone by when every card says where it is; without one, the first is read.
            let i = ask.filter(|_| unplaced.is_none_or(|u| u >= cards.len())).unwrap_or(0);
            let Some(&(said, overdrive)) = cards.get(i) else {
                prop_assert_eq!(seen, Err(NoFigures::OtherCard));
                return Ok(());
            };
            let within = |(there, v): (bool, i32), most: i32| (there && (0..=most).contains(&v)).then_some(v);
            let [temperature, watts, limits] = said.sensors;
            let want = if overdrive == OVERDRIVE_PMLOG {
                let bits = if limits.0 { limits.1 } else { 0 };
                let slowdown = [LIMIT_POWER, LIMIT_HEAT, LIMIT_CURRENT].into_iter().enumerate().filter(|(bit, _)| bits >> bit & 1 == 1).fold(0, |all, l| all | l.1);
                GpuReadout { temp_c: within(temperature, MOST_DEGREES).map(|t| t as u32), power_w: within(watts, MOST_POWER).map(f64::from), slowdown, ..Default::default() }
            } else {
                GpuReadout { power_w: within((true, said.power), MOST_POWER * 256).map(|w| f64::from(w) / 256.0), ..Default::default() }
            };
            prop_assert_eq!(seen, if said.answers { Ok(want) } else { Err(NoFigures::DriverGone) });
        }

        /// Whatever monitors hang on which displays: FreeSync is on for a display if it is for a monitor that shows it and
        /// can, off if it is for none of those, and nothing is said of a display without one.
        #[test]
        fn freesync_is_that_of_the_displays_own_monitors(all in proptest::collection::vec((0..DISPLAYS, any::<bool>(), any::<bool>(), 0..8i32, prop_oneof![Just((0, 0)), Just((48_000_000, 144_000_000))]), 0..6), ask in 1..=DISPLAYS + 1) {
            let all: Vec<Monitor> = all.into_iter().map(|(display, on, answers, uses, range)| Monitor { display, on, answers, uses, range }).collect();
            let fns = AdlFns { destroy, count: three, adapters: named, caps: no_caps, power: None, pmlog: None, displays: Some(monitors), freesync: Some(state) };
            let able: Vec<_> = all.iter().filter(|m| m.display + 1 == ask && m.on && m.answers && m.range.1 > 0).collect();
            let seen = freesync(&fns, &all as *const Vec<Monitor> as Context, &format!("\\\\.\\DISPLAY{ask}"));
            prop_assert_eq!(seen, (!able.is_empty()).then(|| able.iter().any(|m| m.uses != 0)));
        }
    }
}
