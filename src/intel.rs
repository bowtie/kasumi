//! What Intel's own library says about an Arc or a graphics core inside a processor: its power, what holds its clocks
//! back, and its temperature, through the Intel Graphics Control Library (ControlLib.dll, which the driver puts in
//! System32; loaded at run time, from there and nowhere else). Every function and structure is as its header lays them
//! out (igcl_api.h), and is read the way PresentMon and LibreHardwareMonitor read it.
//!
//! Not yet tried on a real Intel GPU. It only loads when `vendors::others_enabled` says so, until someone has.

use crate::gpu;
use crate::hw::{GpuReadout, NoFigures, PciPlace, LIMIT_CURRENT, LIMIT_HEAT, LIMIT_POWER, LIMIT_VOLTAGE};
use std::cell::Cell;
use windows::core::{s, w};
use windows::Win32::Foundation::{FreeLibrary, HMODULE, LUID};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

/// ctl_api_handle_t and ctl_device_adapter_handle_t
type Handle = *mut core::ffi::c_void;

const SUCCESS: i32 = 0;
/// CTL_IMPL_MAJOR_VERSION and CTL_IMPL_MINOR_VERSION: the version of the library this was written against.
const APP_VERSION: u32 = (1 << 16) | 1;
/// CTL_INIT_FLAG_USE_LEVEL_ZERO, which telemetry needs, as PresentMon asks.
const USE_LEVEL_ZERO: u32 = 1;
/// CTL_DEVICE_TYPE_GRAPHICS
const GRAPHICS: i32 = 1;
/// CTL_MAX_DEVICE_NAME_LEN, CTL_MAX_RESERVED_SIZE, CTL_PSU_COUNT, CTL_FAN_COUNT
const NAME: usize = 100;
const RESERVED: usize = 108;
const PSUS: usize = 5;
const FANS: usize = 5;
/// A LUID, as many bytes as Windows writes it in.
const LUID_BYTES: usize = 8;

/// The most devices there could be, and the most watts and degrees a GPU could have and still be read right: beyond,
/// the figures are not believed.
const MOST_DEVICES: u32 = 64;
const MOST_POWER: f64 = 1000.0;
const MOST_DEGREES: f64 = 200.0;

// ctl_data_type_t
const INT8: i32 = 0;
const UINT8: i32 = 1;
const INT16: i32 = 2;
const UINT16: i32 = 3;
const INT32: i32 = 4;
const UINT32: i32 = 5;
const INT64: i32 = 6;
const UINT64: i32 = 7;
const FLOAT: i32 = 8;
const DOUBLE: i32 = 9;

/// ctl_data_value_t
#[repr(C)]
#[derive(Clone, Copy)]
union Value {
    data8: i8,
    datau8: u8,
    data16: i16,
    datau16: u16,
    data32: i32,
    datau32: u32,
    data64: i64,
    datau64: u64,
    datafloat: f32,
    datadouble: f64,
}

/// ctl_oc_telemetry_item_t: one figure, with whether there is one and what type it came in.
#[repr(C)]
#[derive(Clone, Copy)]
struct Item {
    supported: bool,
    #[allow(dead_code)] // mirrors the C layout; the type says enough
    units: i32,
    kind: i32,
    value: Value,
}

impl Item {
    /// The figure as a number, if the library says there is one, whatever type it came in.
    fn get(&self) -> Option<f64> {
        if !self.supported {
            return None;
        }
        // SAFETY: every member is a plain number, and the type says which one it is.
        Some(unsafe {
            match self.kind {
                INT8 => self.value.data8 as f64,
                UINT8 => self.value.datau8 as f64,
                INT16 => self.value.data16 as f64,
                UINT16 => self.value.datau16 as f64,
                INT32 => self.value.data32 as f64,
                UINT32 => self.value.datau32 as f64,
                INT64 => self.value.data64 as f64,
                UINT64 => self.value.datau64 as f64,
                FLOAT => self.value.datafloat as f64,
                DOUBLE => self.value.datadouble,
                _ => return None,
            }
        })
    }
}

/// ctl_psu_info_t
#[repr(C)]
#[derive(Clone, Copy)]
#[allow(dead_code)] // fields mirror the C layout; not read
struct Psu {
    supported: bool,
    kind: i32,
    energy: Item,
    voltage: Item,
}

/// ctl_power_telemetry_t
#[repr(C)]
#[allow(dead_code)] // fields mirror the C layout; not all are read
struct Telemetry {
    size: u32,
    version: u8,
    /// Seconds since 1970.
    time: Item,
    /// Joules, counted up.
    gpu_energy: Item,
    gpu_voltage: Item,
    gpu_clock: Item,
    gpu_temp: Item,
    global_activity: Item,
    render_activity: Item,
    media_activity: Item,
    gpu_power_limited: bool,
    gpu_temperature_limited: bool,
    gpu_current_limited: bool,
    gpu_voltage_limited: bool,
    /// The hardware lowered the clocks for want of work: no slowdown.
    gpu_utilization_limited: bool,
    vram_energy: Item,
    vram_voltage: Item,
    vram_clock: Item,
    vram_effective_clock: Item,
    vram_read_counter: Item,
    vram_write_counter: Item,
    vram_temp: Item,
    vram_power_limited: bool,
    vram_temperature_limited: bool,
    vram_current_limited: bool,
    vram_voltage_limited: bool,
    vram_utilization_limited: bool,
    card_energy: Item,
    psu: [Psu; PSUS],
    fan: [Item; FANS],
    gpu_vr_temp: Item,
    vram_vr_temp: Item,
    sa_vr_temp: Item,
    gpu_effective_clock: Item,
    gpu_over_voltage: Item,
    gpu_power_percent: Item,
    gpu_temperature_percent: Item,
    vram_read_bandwidth: Item,
    vram_write_bandwidth: Item,
}

impl Telemetry {
    /// Ready to be asked: the library wants the size and the version (1) in, and the rest zero.
    fn blank() -> Telemetry {
        // SAFETY: zeros are a value of every field (bool false, ints, floats, and of each member of the union).
        let mut t: Telemetry = unsafe { std::mem::zeroed() };
        t.size = std::mem::size_of::<Telemetry>() as u32;
        t.version = 1;
        t
    }
}

/// ctl_adapter_bdf_t, three bytes.
type Bdf = [u8; 3];

/// ctl_device_adapter_properties_t
#[repr(C)]
#[allow(dead_code)] // fields mirror the C layout; not all are read
struct Properties {
    size: u32,
    version: u8,
    /// Where the library writes the LUID Windows knows the device by, and how much room there is for it.
    device_id: *mut core::ffi::c_void,
    device_id_size: u32,
    device_type: i32,
    supported: u32,
    driver_version: u64,
    /// ctl_firmware_version_t
    firmware: [u64; 3],
    pci_vendor_id: u32,
    pci_device_id: u32,
    rev_id: u32,
    eus_per_sub_slice: u32,
    sub_slices_per_slice: u32,
    slices: u32,
    name: [u8; NAME],
    graphics_properties: u32,
    frequency: u32,
    pci_subsys_id: u16,
    pci_subsys_vendor_id: u16,
    /// "Supported only for Version > 1", so not read: the LUID says where the device is instead.
    adapter_bdf: Bdf,
    xe_cores: u32,
    reserved: [u8; RESERVED],
}

/// ctl_application_id_t, all zeros: the default ID.
type Application = [u8; 16];

/// ctl_init_args_t
#[repr(C)]
struct InitArgs {
    size: u32,
    version: u8,
    app_version: u32,
    flags: u32,
    supported_version: u32,
    application: Application,
}

const _: () = {
    assert!(std::mem::size_of::<Value>() == 8);
    assert!(std::mem::size_of::<Item>() == 24);
    assert!(std::mem::size_of::<Psu>() == 56);
    assert!(std::mem::size_of::<Telemetry>() == 1024);
    assert!(std::mem::offset_of!(Telemetry, gpu_power_limited) == 200);
    assert!(std::mem::size_of::<Properties>() == 320);
    assert!(std::mem::offset_of!(Properties, adapter_bdf) == 200);
    assert!(std::mem::size_of::<InitArgs>() == 36);
};

/// The functions read, by name.
#[derive(Clone, Copy)]
struct IgclFns {
    close: unsafe extern "C" fn(Handle) -> i32,
    devices: unsafe extern "C" fn(Handle, *mut u32, *mut Handle) -> i32,
    properties: unsafe extern "C" fn(Handle, *mut Properties) -> i32,
    telemetry: unsafe extern "C" fn(Handle, *mut Telemetry) -> i32,
}

/// Two snapshots of the energy counter and the time: the power is what lies between them.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Sample {
    energy: f64,
    time: f64,
}

/// The average power in watts between two snapshots: the energy spent over the time passed. `None` without a snapshot
/// before, or if the counter went backwards (the GPU was reset), no time passed, or the figure is no GPU's.
fn power(previous: Option<Sample>, now: Sample) -> Option<f64> {
    let previous = previous?;
    let (energy, time) = (now.energy - previous.energy, now.time - previous.time);
    (energy >= 0.0 && time > 0.0).then(|| energy / time).filter(|w| (0.0..=MOST_POWER).contains(w))
}

/// What a snapshot says, and the one to compare the next with (`None` if it has no energy or time).
fn readout(t: &Telemetry, previous: Option<Sample>) -> (GpuReadout, Option<Sample>) {
    let mut r = GpuReadout::default();
    if let Some(c) = t.gpu_temp.get().filter(|c| (0.0..=MOST_DEGREES).contains(c)) {
        r.temp_c = Some(c.round() as u32);
    }
    let mut limits = 0;
    if t.gpu_power_limited {
        limits |= LIMIT_POWER;
    }
    if t.gpu_temperature_limited {
        limits |= LIMIT_HEAT;
    }
    if t.gpu_current_limited {
        limits |= LIMIT_CURRENT;
    }
    if t.gpu_voltage_limited {
        limits |= LIMIT_VOLTAGE;
    }
    r.slowdown = limits;
    let now = t.gpu_energy.get().zip(t.time.get()).map(|(energy, time)| Sample { energy, time });
    r.power_w = now.and_then(|now| power(previous, now));
    (r, now)
}

/// The LUID as the library wrote it: the low part first, then the high.
fn luid(bytes: [u8; LUID_BYTES]) -> LUID {
    let (low, high) = bytes.split_at(4);
    LUID {
        LowPart: u32::from_le_bytes(low.try_into().expect("four bytes")),
        HighPart: i32::from_le_bytes(high.try_into().expect("four bytes")),
    }
}

/// Intel's GPUs through IGCL; closed when dropped.
pub struct Intel {
    /// None only for the tests' made-up library.
    lib: Option<HMODULE>,
    /// None only for the tests' made-up library.
    api: Option<Handle>,
    fns: Option<IgclFns>,
    /// At least one: its handle, where it is if Windows says, and the snapshot before the last one read.
    devices: Vec<(Handle, Option<PciPlace>, Cell<Option<Sample>>)>,
}

// The handles are only used from the thread that owns the Intel value.
unsafe impl Send for Intel {}

impl Drop for Intel {
    fn drop(&mut self) {
        unsafe {
            if let (Some(fns), Some(api)) = (&self.fns, self.api) {
                (fns.close)(api);
            }
            // An updated driver brings its own ControlLib.dll, which only loads once the old one is let go.
            if let Some(lib) = self.lib {
                let _ = FreeLibrary(lib);
            }
        }
    }
}

impl Intel {
    /// None without an Intel driver, or with one that doesn't answer.
    pub fn open() -> Option<Intel> {
        unsafe {
            let lib = LoadLibraryExW(w!("ControlLib.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            let loaded = Self::load(lib);
            if loaded.is_none() {
                // Not usable: don't keep the library mapped.
                let _ = FreeLibrary(lib);
            }
            loaded
        }
    }

    unsafe fn load(lib: HMODULE) -> Option<Intel> {
        unsafe {
            macro_rules! sym {
                ($name:expr) => {
                    GetProcAddress(lib, $name).map(|f| std::mem::transmute(f))
                };
            }
            let init: unsafe extern "C" fn(*mut InitArgs, *mut Handle) -> i32 = sym!(s!("ctlInit"))?;
            let fns = IgclFns {
                close: sym!(s!("ctlClose"))?,
                devices: sym!(s!("ctlEnumerateDevices"))?,
                properties: sym!(s!("ctlGetDeviceProperties"))?,
                telemetry: sym!(s!("ctlPowerTelemetryGet"))?,
            };
            // SAFETY: zeros are a value of every field.
            let mut args: InitArgs = std::mem::zeroed();
            args.size = std::mem::size_of::<InitArgs>() as u32;
            args.app_version = APP_VERSION;
            args.flags = USE_LEVEL_ZERO;
            let mut api: Handle = std::ptr::null_mut();
            if init(&mut args, &mut api) != SUCCESS || api.is_null() {
                return None;
            }
            let windows = gpu::cards_by_luid();
            match devices(&fns, api, &windows) {
                Some(devices) => Some(Intel {
                    lib: Some(lib),
                    api: Some(api),
                    fns: Some(fns),
                    devices: devices.into_iter().map(|d| (d.0, d.1, Cell::new(None))).collect(),
                }),
                None => {
                    (fns.close)(api);
                    None
                }
            }
        }
    }

    /// Where its GPUs are, for the diagnostic (see `vendors::diagnose`).
    pub fn places(&self) -> Vec<Option<PciPlace>> {
        self.devices.iter().map(|d| d.1).collect()
    }

    /// The GPU at `card`, or the first one where that is not known. The first reading has no power: that takes two.
    pub fn read(&self, _game_pid: Option<u32>, card: Option<PciPlace>) -> Result<GpuReadout, NoFigures> {
        let known = card.filter(|_| self.devices.iter().all(|d| d.1.is_some()));
        let Some((handle, _, last)) = self.devices.iter().find(|d| known.is_none() || d.1 == known) else {
            return Err(NoFigures::OtherCard);
        };
        let Some(fns) = &self.fns else {
            return Err(NoFigures::DriverGone);
        };
        let mut t = Telemetry::blank();
        // SAFETY: the function is called as the header declares it, on this thread only.
        if unsafe { (fns.telemetry)(*handle, &mut t) } != SUCCESS {
            return Err(NoFigures::DriverGone);
        }
        let (r, now) = readout(&t, last.get());
        last.set(now);
        Ok(r)
    }
}

/// The graphics devices, each with where it is: the LUID the library writes when asked with room for one, looked up
/// among the cards Windows sees (see `gpu::cards_by_luid`). `None` if the library says nothing or there is none.
fn devices(fns: &IgclFns, api: Handle, windows: &[(LUID, String, Option<PciPlace>)]) -> Option<Vec<(Handle, Option<PciPlace>)>> {
    // Asked once for how many, once for them.
    // SAFETY: the functions are called as the header declares them, on this thread only.
    unsafe {
        let mut n = 0;
        if (fns.devices)(api, &mut n, std::ptr::null_mut()) != SUCCESS || !(1..=MOST_DEVICES).contains(&n) {
            return None;
        }
        let mut handles: Vec<Handle> = vec![std::ptr::null_mut(); n as usize];
        if (fns.devices)(api, &mut n, handles.as_mut_ptr()) != SUCCESS {
            return None;
        }
        let mut devices = Vec::new();
        for handle in handles {
            if handle.is_null() {
                continue;
            }
            let mut id = [0u8; LUID_BYTES];
            // SAFETY: zeros are a value of every field (a null pointer too).
            let mut props: Properties = std::mem::zeroed();
            props.size = std::mem::size_of::<Properties>() as u32;
            props.device_id = id.as_mut_ptr().cast();
            props.device_id_size = LUID_BYTES as u32;
            if (fns.properties)(handle, &mut props) != SUCCESS || props.device_type != GRAPHICS {
                continue;
            }
            let found = luid(id);
            devices.push((handle, windows.iter().find(|w| w.0.LowPart == found.LowPart && w.0.HighPart == found.HighPart).and_then(|w| w.2)));
        }
        (!devices.is_empty()).then_some(devices)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn item(kind: i32, value: Value) -> Item {
        Item { supported: true, units: 0, kind, value }
    }

    #[test]
    fn power_is_what_lies_between_two_snapshots() {
        let at = |energy, time| Some(Sample { energy, time });
        assert_eq!(power(at(1000.0, 10.0), Sample { energy: 1125.0, time: 11.0 }), Some(125.0));
        // The first reading has nothing before it.
        assert_eq!(power(None, Sample { energy: 1125.0, time: 11.0 }), None);
        // The counter went backwards: the GPU was reset.
        assert_eq!(power(at(1000.0, 10.0), Sample { energy: 5.0, time: 11.0 }), None);
        // No time passed, or nothing made sense of it.
        assert_eq!(power(at(1000.0, 10.0), Sample { energy: 1100.0, time: 10.0 }), None);
        assert_eq!(power(at(1000.0, 10.0), Sample { energy: 900_000.0, time: 11.0 }), None);
        // No energy spent is no watts, which is a reading.
        assert_eq!(power(at(1000.0, 10.0), Sample { energy: 1000.0, time: 11.0 }), Some(0.0));
    }

    #[test]
    fn the_temperature_is_read_whatever_type_it_comes_in() {
        let read = |kind: i32, value: Value| readout(&Telemetry { gpu_temp: item(kind, value), ..Telemetry::blank() }, None).0.temp_c;
        assert_eq!(read(DOUBLE, Value { datadouble: 67.6 }), Some(68));
        assert_eq!(read(UINT32, Value { datau32: 54 }), Some(54));
        assert_eq!(read(INT16, Value { data16: 61 }), Some(61));
        // Not a GPU's, or none given.
        assert_eq!(read(DOUBLE, Value { datadouble: -5.0 }), None);
        assert_eq!(read(DOUBLE, Value { datadouble: 300.0 }), None);
        assert_eq!(readout(&Telemetry::blank(), None).0.temp_c, None);
    }

    #[test]
    fn what_holds_the_clocks_back_is_named_as_for_every_maker() {
        let limits = |power, heat, current, voltage, idle| {
            readout(&Telemetry { gpu_power_limited: power, gpu_temperature_limited: heat, gpu_current_limited: current, gpu_voltage_limited: voltage, gpu_utilization_limited: idle, ..Telemetry::blank() }, None).0.slowdown
        };
        assert_eq!(limits(true, false, true, false, false), LIMIT_POWER | LIMIT_CURRENT);
        assert_eq!(limits(false, true, false, false, false), LIMIT_HEAT);
        assert_eq!(limits(false, false, false, true, false), LIMIT_VOLTAGE);
        // Idle is no slowdown.
        assert_eq!(limits(false, false, false, false, true), 0);
        assert_eq!(crate::hw::slowdown_name(limits(true, true, true, true, true)), Some("heat limit"), "the most serious first");
    }

    // A made-up library. Each call is a new second with 100 J more spent; the handle is the degrees.
    thread_local! {
        static CALLS: Cell<u32> = const { Cell::new(0) };
    }
    unsafe extern "C" fn close(_: Handle) -> i32 {
        SUCCESS
    }
    unsafe extern "C" fn no_devices(_: Handle, _: *mut u32, _: *mut Handle) -> i32 {
        -1
    }
    unsafe extern "C" fn no_properties(_: Handle, _: *mut Properties) -> i32 {
        -1
    }
    unsafe extern "C" fn telemetry(handle: Handle, t: *mut Telemetry) -> i32 {
        // SAFETY: the caller hands in a whole Telemetry.
        unsafe {
            if (*t).size != 1024 || (*t).version != 1 || handle.is_null() {
                return -1;
            }
            let n = CALLS.with(|c| {
                let n = c.get();
                c.set(n + 1);
                n
            }) as f64;
            (*t).time = item(DOUBLE, Value { datadouble: 1_700_000_000.0 + n });
            (*t).gpu_energy = item(DOUBLE, Value { datadouble: 5000.0 + n * 100.0 });
            (*t).gpu_temp = item(DOUBLE, Value { datadouble: handle as usize as f64 });
            SUCCESS
        }
    }
    fn fakes() -> IgclFns {
        IgclFns { close, devices: no_devices, properties: no_properties, telemetry }
    }
    fn intel(devices: Vec<(Handle, Option<PciPlace>)>) -> Intel {
        Intel { lib: None, api: None, fns: Some(fakes()), devices: devices.into_iter().map(|d| (d.0, d.1, Cell::new(None))).collect() }
    }

    #[test]
    fn the_card_asked_for_is_the_card_read_and_power_takes_two_readings() {
        CALLS.with(|c| c.set(0));
        let two = intel(vec![(41usize as Handle, Some((1, 0))), (62usize as Handle, Some((3, 0)))]);
        assert_eq!(two.places(), vec![Some((1, 0)), Some((3, 0))]);
        let first = two.read(None, Some((3, 0))).unwrap();
        assert_eq!((first.temp_c, first.power_w), (Some(62), None));
        assert_eq!(two.read(None, Some((3, 0))).unwrap().power_w, Some(100.0));
        // The other card has snapshots of its own.
        assert_eq!(two.read(Some(7), Some((1, 0))).unwrap().power_w, None);
        assert_eq!(two.read(Some(7), Some((1, 0))).unwrap().power_w, Some(100.0));
        assert_eq!(two.read(None, Some((9, 9))).err(), Some(NoFigures::OtherCard));
        // Without a place to go by, the first.
        assert_eq!(two.read(None, None).unwrap().temp_c, Some(41));
    }

    #[test]
    fn a_library_that_answers_nothing_is_gone() {
        let gone = intel(vec![(0usize as Handle, Some((1, 0)))]);
        assert_eq!(gone.read(None, Some((1, 0))).err(), Some(NoFigures::DriverGone));
    }

    #[test]
    fn a_gpu_is_found_by_the_luid_the_library_writes() {
        unsafe extern "C" fn two_devices(_: Handle, n: *mut u32, handles: *mut Handle) -> i32 {
            // SAFETY: asked once for the count, once for as many handles.
            unsafe {
                if handles.is_null() {
                    *n = 2;
                } else {
                    *handles = 1usize as Handle;
                    *handles.add(1) = 2usize as Handle;
                }
                SUCCESS
            }
        }
        unsafe extern "C" fn properties(handle: Handle, props: *mut Properties) -> i32 {
            // SAFETY: the caller hands in a whole Properties, with room for a LUID where it says.
            unsafe {
                let p = &mut *props;
                if p.size != 320 || p.device_id_size as usize != LUID_BYTES || p.device_id.is_null() {
                    return -1;
                }
                // The second is not a graphics device.
                p.device_type = if handle as usize == 1 { GRAPHICS } else { 2 };
                let written = LUID { LowPart: 0xd1f3, HighPart: 0 };
                std::ptr::copy_nonoverlapping(&written as *const LUID as *const u8, p.device_id.cast::<u8>(), LUID_BYTES);
                SUCCESS
            }
        }
        let windows = vec![
            (LUID { LowPart: 0x1111, HighPart: 0 }, String::from("NVIDIA GeForce RTX 4070 SUPER"), Some((1, 0))),
            (LUID { LowPart: 0xd1f3, HighPart: 0 }, String::from("Intel(R) Arc(TM) B580 Graphics"), Some((3, 0))),
        ];
        let fns = IgclFns { devices: two_devices, properties, ..fakes() };
        assert_eq!(devices(&fns, 1usize as Handle, &windows).unwrap(), vec![(1usize as Handle, Some((3, 0)))]);
        // Not a card Windows sees: no place, but still read.
        assert_eq!(devices(&fns, 1usize as Handle, &windows[..1]).unwrap(), vec![(1usize as Handle, None)]);
    }

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..Default::default() })]

        /// Whatever two snapshots say, the power is no GPU's or is within what a GPU draws.
        #[test]
        fn power_a_gpu_could_draw(before in any::<(f64, f64)>(), after in any::<(f64, f64)>()) {
            let seen = power(Some(Sample { energy: before.0, time: before.1 }), Sample { energy: after.0, time: after.1 });
            prop_assert!(seen.is_none_or(|w| (0.0..=MOST_POWER).contains(&w)));
        }
    }
}
