//! What Intel's own library says about an Arc or a graphics core inside a processor: its power, what holds its clocks
//! back, and its temperature, through the Intel Graphics Control Library (ControlLib.dll, which the driver puts in
//! System32; loaded at run time, from there and nowhere else). Every function and structure is as its header lays them
//! out (igcl_api.h), and is read the way PresentMon and LibreHardwareMonitor read it.
//!
//! Not yet tried on a real Intel GPU. A file keeps it from loading, should it go wrong (see `vendors::others_enabled`).

use crate::gpu;
use crate::hw::{GpuReadout, NoFigures, PciPlace, LIMIT_CURRENT, LIMIT_HEAT, LIMIT_POWER, LIMIT_VOLTAGE};
use crate::vrr::{Display, together};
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
/// CTL_DISPLAY_CONFIG_FLAG_DISPLAY_ACTIVE and CTL_DISPLAY_CONFIG_FLAG_DISPLAY_ATTACHED
const OUTPUT_ON: u32 = 1 | 2;
/// CTL_INTEL_ARC_SYNC_PROFILE_INVALID and CTL_INTEL_ARC_SYNC_PROFILE_OFF: every other profile refreshes at the game's pace.
const PROFILE_INVALID: i32 = 0;
const PROFILE_OFF: i32 = 5;
/// The most outputs a GPU could have.
const MOST_OUTPUTS: u32 = 64;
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

/// ctl_display_timing_t
#[repr(C)]
#[allow(dead_code)] // fields mirror the C layout; not read
struct Timing {
    size: u32,
    version: u8,
    pixel_clock: u64,
    lines: [u32; 8],
    refresh_rate: f32,
    standard: i32,
    vic: u8,
}

/// ctl_display_properties_t
#[repr(C)]
#[allow(dead_code)] // fields mirror the C layout; not all are read
struct OutputProperties {
    size: u32,
    version: u8,
    /// ctl_os_display_encoder_identifier_t, a union as large as a pointer and a size: its first half is Windows' number
    /// of the monitor, the target id of its display paths.
    target: u64,
    other_systems: u64,
    kind: i32,
    mux: i32,
    converter_output: i32,
    spec: [u8; 3],
    depths: u32,
    converter: u32,
    config: u32,
    features: [u32; 4],
    timing: Timing,
    reserved: [u32; 16],
}

/// ctl_intel_arc_sync_monitor_params_t
#[repr(C)]
#[allow(dead_code)] // fields mirror the C layout; not all are read
struct SyncMonitor {
    size: u32,
    version: u8,
    supported: bool,
    least: f32,
    most: f32,
    increase: u32,
    decrease: u32,
}

/// ctl_intel_arc_sync_profile_params_t
#[repr(C)]
#[allow(dead_code)] // fields mirror the C layout; not all are read
struct SyncProfile {
    size: u32,
    version: u8,
    profile: i32,
    most: f32,
    least: f32,
    increase: u32,
    decrease: u32,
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
    assert!(std::mem::size_of::<OutputProperties>() == 200);
    assert!(std::mem::offset_of!(OutputProperties, target) == 8);
    assert!(std::mem::offset_of!(OutputProperties, config) == 48);
    assert!(std::mem::size_of::<SyncMonitor>() == 24);
    assert!(std::mem::offset_of!(SyncMonitor, supported) == 5);
    assert!(std::mem::size_of::<SyncProfile>() == 28);
    assert!(std::mem::offset_of!(SyncProfile, profile) == 8);
};

/// The functions read, by name.
#[derive(Clone, Copy)]
struct IgclFns {
    close: unsafe extern "C" fn(Handle) -> i32,
    devices: unsafe extern "C" fn(Handle, *mut u32, *mut Handle) -> i32,
    properties: unsafe extern "C" fn(Handle, *mut Properties) -> i32,
    telemetry: unsafe extern "C" fn(Handle, *mut Telemetry) -> i32,
    outputs: Option<OutputFns>,
}

/// The functions that say how a monitor refreshes, by name; a driver without them still has the figures.
#[derive(Clone, Copy)]
struct OutputFns {
    list: unsafe extern "C" fn(Handle, *mut u32, *mut Handle) -> i32,
    properties: unsafe extern "C" fn(Handle, *mut OutputProperties) -> i32,
    monitor: unsafe extern "C" fn(Handle, *mut SyncMonitor) -> i32,
    profile: unsafe extern "C" fn(Handle, *mut SyncProfile) -> i32,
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
            let outputs = || {
                Some(OutputFns {
                    list: sym!(s!("ctlEnumerateDisplayOutputs"))?,
                    properties: sym!(s!("ctlGetDisplayProperties"))?,
                    monitor: sym!(s!("ctlGetIntelArcSyncInfoForMonitor"))?,
                    profile: sym!(s!("ctlGetIntelArcSyncProfile"))?,
                })
            };
            let fns = IgclFns {
                close: sym!(s!("ctlClose"))?,
                devices: sym!(s!("ctlEnumerateDevices"))?,
                properties: sym!(s!("ctlGetDeviceProperties"))?,
                telemetry: sym!(s!("ctlPowerTelemetryGet"))?,
                outputs: outputs(),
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

    /// Whether variable refresh (Intel's word is Arc Sync) is switched on for `display`; `None` if its monitor can't, or
    /// hangs on another maker's card.
    pub fn vrr(&self, display: &Display) -> Option<bool> {
        let fns = self.fns.as_ref()?.outputs?;
        together(self.devices.iter().flat_map(|(device, place, _)| {
            // Windows counts the monitors of each card on its own.
            let ours = display.targets.iter().filter(|(card, _)| place.is_none() || card.is_none() || card == place);
            arc_sync(&fns, *device, &ours.map(|t| t.1).collect::<Vec<_>>())
        }))
    }
}

/// Whether variable refresh is switched on for each of the GPU's monitors among `targets` that can.
fn arc_sync(fns: &OutputFns, device: Handle, targets: &[u32]) -> Vec<bool> {
    let mut said = Vec::new();
    if targets.is_empty() {
        return said;
    }
    // SAFETY: the functions are called as the header declares them, on this thread only; zeros are a value of every field.
    unsafe {
        let mut n = 0;
        if (fns.list)(device, &mut n, std::ptr::null_mut()) != SUCCESS || !(1..=MOST_OUTPUTS).contains(&n) {
            return said;
        }
        let mut outputs: Vec<Handle> = vec![std::ptr::null_mut(); n as usize];
        if (fns.list)(device, &mut n, outputs.as_mut_ptr()) != SUCCESS {
            return said;
        }
        for output in outputs.into_iter().filter(|o| !o.is_null()) {
            let mut props: OutputProperties = std::mem::zeroed();
            props.size = std::mem::size_of::<OutputProperties>() as u32;
            let known = (fns.properties)(output, &mut props) == SUCCESS;
            if !known || props.config & OUTPUT_ON != OUTPUT_ON || !targets.contains(&(props.target as u32)) {
                continue;
            }
            let mut monitor: SyncMonitor = std::mem::zeroed();
            monitor.size = std::mem::size_of::<SyncMonitor>() as u32;
            if (fns.monitor)(output, &mut monitor) != SUCCESS || !monitor.supported {
                continue;
            }
            let mut profile: SyncProfile = std::mem::zeroed();
            profile.size = std::mem::size_of::<SyncProfile>() as u32;
            if (fns.profile)(output, &mut profile) == SUCCESS && profile.profile != PROFILE_INVALID {
                said.push(profile.profile != PROFILE_OFF);
            }
        }
    }
    said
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

    unsafe extern "C" fn close(_: Handle) -> i32 {
        SUCCESS
    }
    unsafe extern "C" fn no_devices(_: Handle, _: *mut u32, _: *mut Handle) -> i32 {
        -1
    }
    unsafe extern "C" fn no_properties(_: Handle, _: *mut Properties) -> i32 {
        -1
    }

    /// A made-up GPU, which a handle points to: its figures at the moment, or none.
    struct Gpu {
        answers: Cell<bool>,
        energy: Cell<f64>,
        time: Cell<f64>,
        degrees: f64,
    }
    unsafe extern "C" fn telemetry(handle: Handle, t: *mut Telemetry) -> i32 {
        // SAFETY: the handle points to a `Gpu`, and the caller hands in a whole Telemetry.
        unsafe {
            let gpu = &*(handle as *const Gpu);
            if (*t).size != 1024 || (*t).version != 1 || !gpu.answers.get() {
                return -1;
            }
            (*t).time = item(DOUBLE, Value { datadouble: gpu.time.get() });
            (*t).gpu_energy = item(DOUBLE, Value { datadouble: gpu.energy.get() });
            (*t).gpu_temp = item(DOUBLE, Value { datadouble: gpu.degrees });
            SUCCESS
        }
    }

    // What `listed` and `described` say there is: each device's LUID, and whether it is a graphics one. Handles count from 1.
    thread_local! {
        static DEVICES: std::cell::RefCell<Vec<(u64, bool)>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    unsafe extern "C" fn listed(_: Handle, n: *mut u32, handles: *mut Handle) -> i32 {
        let count = DEVICES.with_borrow(Vec::len);
        // SAFETY: asked once for the count, once for as many handles.
        unsafe {
            *n = count as u32;
            if !handles.is_null() {
                (0..count).for_each(|i| *handles.add(i) = (i + 1) as Handle);
            }
        }
        SUCCESS
    }
    unsafe extern "C" fn described(handle: Handle, props: *mut Properties) -> i32 {
        let (luid, graphics) = DEVICES.with_borrow(|d| d[handle as usize - 1]);
        // SAFETY: the caller hands in a whole Properties, with room for a LUID where it says.
        unsafe {
            let p = &mut *props;
            if p.size != 320 || p.device_id_size as usize != LUID_BYTES || p.device_id.is_null() {
                return -1;
            }
            p.device_type = if graphics { GRAPHICS } else { 2 };
            p.device_id.cast::<[u8; LUID_BYTES]>().write_unaligned(luid.to_le_bytes());
        }
        SUCCESS
    }

    /// A made-up monitor: the GPU it hangs on, Windows' number for it, whether it is on and can, and its profile.
    #[derive(Clone, Copy, Debug)]
    struct Monitor {
        gpu: usize,
        target: u32,
        on: bool,
        able: bool,
        profile: i32,
    }
    // Handles of monitors count from 1, as those of the GPUs do.
    thread_local! {
        static MONITORS: std::cell::RefCell<Vec<Monitor>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    fn monitor_of(output: Handle) -> Monitor {
        MONITORS.with_borrow(|m| m[output as usize - 1])
    }
    unsafe extern "C" fn outputs(gpu: Handle, n: *mut u32, handles: *mut Handle) -> i32 {
        let own: Vec<usize> = MONITORS.with_borrow(|m| (0..m.len()).filter(|&i| m[i].gpu + 1 == gpu as usize).collect());
        // SAFETY: asked once for the count, once for as many handles.
        unsafe {
            *n = own.len() as u32;
            if !handles.is_null() {
                own.iter().enumerate().for_each(|(at, i)| *handles.add(at) = (i + 1) as Handle);
            }
        }
        SUCCESS
    }
    unsafe extern "C" fn output_properties(output: Handle, p: *mut OutputProperties) -> i32 {
        let m = monitor_of(output);
        // SAFETY: the caller hands in a whole structure, here and below. The rest of the union is not zero.
        unsafe { ((*p).target, (*p).config) = (u64::from(m.target) | 7 << 32, if m.on { OUTPUT_ON } else { 0 }) };
        SUCCESS
    }
    unsafe extern "C" fn sync_monitor(output: Handle, p: *mut SyncMonitor) -> i32 {
        unsafe { (*p).supported = monitor_of(output).able };
        SUCCESS
    }
    unsafe extern "C" fn sync_profile(output: Handle, p: *mut SyncProfile) -> i32 {
        unsafe { (*p).profile = monitor_of(output).profile };
        SUCCESS
    }

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..Default::default() })]

        /// Whatever two snapshots say, the power is none or within what a GPU draws.
        #[test]
        fn power_a_gpu_could_draw(before in any::<(f64, f64)>(), after in any::<(f64, f64)>()) {
            let seen = power(Some(Sample { energy: before.0, time: before.1 }), Sample { energy: after.0, time: after.1 });
            prop_assert!(seen.is_none_or(|w| (0.0..=MOST_POWER).contains(&w)));
        }

        /// A temperature is read whatever type it comes in, and left out if no GPU could have it or the type is unknown.
        #[test]
        fn a_temperature_is_read_in_any_type(degrees in -100..120i8, far in 201.0..1e9f64) {
            let read = |kind: i32, value: Value| readout(&Telemetry { gpu_temp: item(kind, value), ..Telemetry::blank() }, None).0.temp_c;
            let want = u32::try_from(degrees).ok();
            let signed = [
                (INT8, Value { data8: degrees }), (INT16, Value { data16: degrees.into() }), (INT32, Value { data32: degrees.into() }),
                (INT64, Value { data64: degrees.into() }), (FLOAT, Value { datafloat: degrees.into() }), (DOUBLE, Value { datadouble: degrees.into() }),
            ];
            for (kind, value) in signed {
                prop_assert_eq!(read(kind, value), want, "type {}", kind);
            }
            if let Some(d) = want {
                let unsigned = [(UINT8, Value { datau8: d as u8 }), (UINT16, Value { datau16: d as u16 }), (UINT32, Value { datau32: d }), (UINT64, Value { datau64: d.into() })];
                for (kind, value) in unsigned {
                    prop_assert_eq!(read(kind, value), want, "type {}", kind);
                }
            }
            prop_assert_eq!(read(DOUBLE, Value { datadouble: far }), None);
            prop_assert_eq!(read(DOUBLE + 1, Value { datau64: 50 }), None);
        }

        /// Whichever limits the library sets, each is passed on, and being idle is none.
        #[test]
        fn every_limit_is_passed_on(on in any::<[bool; 5]>()) {
            let [power, heat, current, voltage, idle] = on;
            let t = Telemetry { gpu_power_limited: power, gpu_temperature_limited: heat, gpu_current_limited: current, gpu_voltage_limited: voltage, gpu_utilization_limited: idle, ..Telemetry::blank() };
            let want = on.into_iter().zip([LIMIT_POWER, LIMIT_HEAT, LIMIT_CURRENT, LIMIT_VOLTAGE, 0]).filter(|l| l.0).fold(0, |all, l| all | l.1);
            prop_assert_eq!(readout(&t, None).0.slowdown, want);
        }

        /// Whichever GPU is asked for, in any order and with resets and silences between: it is the one read, its power is
        /// what it drew since it was last read itself, and there is none the first time or after a reset.
        #[test]
        fn each_gpu_has_a_power_of_its_own(steps in proptest::collection::vec((0..4usize, 0.0..900.0f64, 0.1..5.0f64, 0..10u8), 1..60)) {
            let gpus: Vec<Gpu> = (0..3).map(|i| Gpu { answers: Cell::new(true), energy: Cell::new(5000.0), time: Cell::new(1.7e9), degrees: 40.0 + i as f64 }).collect();
            let place = |i: usize| (i as u32 + 1, 0);
            let devices = gpus.iter().enumerate().map(|(i, g)| (g as *const Gpu as Handle, Some(place(i)), Cell::new(None))).collect();
            let intel = Intel { lib: None, api: None, fns: Some(IgclFns { close, devices: no_devices, properties: no_properties, telemetry, outputs: None }), devices };
            let mut read = [false; 3];
            for (i, watts, seconds, event) in steps {
                let Some(gpu) = gpus.get(i) else {
                    prop_assert_eq!(intel.read(None, Some(place(i))), Err(NoFigures::OtherCard));
                    continue;
                };
                gpu.answers.set(event != 0);
                if event == 0 {
                    prop_assert_eq!(intel.read(None, Some(place(i))), Err(NoFigures::DriverGone));
                    continue;
                }
                let reset = event == 1;
                gpu.time.set(gpu.time.get() + seconds);
                gpu.energy.set(if reset { gpu.energy.get() - 1000.0 } else { gpu.energy.get() + watts * seconds });
                let seen = intel.read(None, Some(place(i))).unwrap();
                prop_assert_eq!(seen.temp_c, Some(40 + i as u32));
                if read[i] && !reset {
                    prop_assert!(seen.power_w.is_some_and(|w| (w - watts).abs() < 0.01), "{:?} for {}", seen.power_w, watts);
                } else {
                    prop_assert_eq!(seen.power_w, None);
                }
                read[i] = true;
            }
        }

        /// Whatever monitors hang on which GPU, two with the same number among them: variable refresh is on for a display if
        /// it is for a monitor of its own that can, off if it is for none of those, and nothing is said without one.
        #[test]
        fn variable_refresh_is_that_of_the_displays_own_monitors(all in proptest::collection::vec((0..2usize, 0..3u32, any::<bool>(), any::<bool>(), 0..8i32), 0..7), shown in proptest::collection::vec((0..3usize, 0..3u32), 0..3)) {
            let all: Vec<Monitor> = all.into_iter().map(|(gpu, target, on, able, profile)| Monitor { gpu, target, on, able, profile }).collect();
            MONITORS.set(all.clone());
            let place = |gpu: usize| Some((gpu as u32 + 1, 0));
            let fns = OutputFns { list: outputs, properties: output_properties, monitor: sync_monitor, profile: sync_profile };
            let fns = IgclFns { close, devices: no_devices, properties: no_properties, telemetry, outputs: Some(fns) };
            let intel = Intel { lib: None, api: None, fns: Some(fns), devices: (0..2).map(|i| ((i + 1) as Handle, place(i), Cell::new(None))).collect() };
            let display = Display { name: String::new(), targets: shown.iter().map(|&(gpu, target)| (place(gpu), target)).collect() };
            let able: Vec<_> = all.iter().filter(|m| shown.contains(&(m.gpu, m.target)) && m.on && m.able && m.profile != PROFILE_INVALID).collect();
            prop_assert_eq!(intel.vrr(&display), (!able.is_empty()).then(|| able.iter().any(|m| m.profile != PROFILE_OFF)));
        }

        /// Whatever devices the library has and cards Windows sees: every graphics device is listed once, with the place of
        /// the card with its LUID, or none where Windows has no such card.
        #[test]
        fn a_gpu_is_found_by_its_luid(there in proptest::collection::btree_map(any::<u64>(), any::<(bool, bool)>(), 0..6)) {
            DEVICES.set(there.iter().map(|(luid, d)| (*luid, d.0)).collect());
            let windows: Vec<_> = there.iter().enumerate().filter(|(_, (_, d))| d.1)
                .map(|(i, (l, _))| (LUID { LowPart: *l as u32, HighPart: (*l >> 32) as i32 }, String::new(), Some((i as u32, 0)))).collect();
            let want: Vec<_> = there.values().enumerate().filter(|(_, d)| d.0).map(|(i, d)| ((i + 1) as Handle, d.1.then_some((i as u32, 0)))).collect();
            let fns = IgclFns { close, devices: listed, properties: described, telemetry, outputs: None };
            prop_assert_eq!(devices(&fns, 1usize as Handle, &windows), (!want.is_empty()).then_some(want));
        }
    }
}
