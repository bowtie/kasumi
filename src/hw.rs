//! Hardware readouts for the overlay. GPU usage, temperature, power and memory: what Windows itself knows of any
//! card is in `gpu`, and what the card's maker knows is in `Nvml` here for NVIDIA (nvml.dll, installed with the
//! driver, loaded at run time), in `amd` and `intel` for the others; `vendors` picks the one with the game's card.
//! CPU usage, RAM and the render API of a process come through ordinary Windows calls. Nothing here touches the
//! game's memory or code: the API is read from the list of modules the game has loaded.

use std::collections::HashMap;
use std::time::Instant;
use windows::core::{s, w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, HMODULE};
use windows::Win32::Foundation::FreeLibrary;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows::Win32::System::ProcessStatus::{
    EnumProcessModulesEx, GetModuleBaseNameW, GetModuleInformation, MODULEINFO, GetProcessMemoryInfo, LIST_MODULES_ALL, PROCESS_MEMORY_COUNTERS,
};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::{
    GetProcessTimes, GetSystemTimes, OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_VM_READ,
};

pub const GB: f64 = 1024.0 * 1024.0 * 1024.0;

#[derive(Default, Clone, PartialEq, Debug)]
pub struct GpuReadout {
    pub usage_pct: Option<u32>,
    pub temp_c: Option<u32>,
    pub power_w: Option<f64>,
    pub vram_used_gb: Option<f64>,
    pub vram_total_gb: Option<f64>,
    /// The game's own VRAM; NVML often cannot report it under Windows' driver model.
    pub vram_game_gb: Option<f64>,
    /// What holds the GPU's clocks back, by the bits below, which every maker's library sets the same way
    /// (see `slowdown_name`).
    pub slowdown: u64,
    /// The card the game runs on, where there are several and that is known.
    pub card: Option<PciPlace>,
    /// The name of the card the game runs on, where that is known.
    pub card_name: Option<String>,
}

impl GpuReadout {
    /// Takes from `windows` what it leaves unsaid: usage and memory, which the libraries of AMD and Intel don't
    /// give. What both say stays the library's.
    pub fn fill_from(&mut self, windows: GpuReadout) {
        let GpuReadout { usage_pct, temp_c, power_w, vram_used_gb, vram_total_gb, vram_game_gb, slowdown: _, card: _, card_name: _ } = windows;
        if self.usage_pct.is_none() {
            self.usage_pct = usage_pct;
        }
        if self.temp_c.is_none() {
            self.temp_c = temp_c;
        }
        if self.power_w.is_none() {
            self.power_w = power_w;
        }
        if self.vram_used_gb.is_none() {
            self.vram_used_gb = vram_used_gb;
        }
        if self.vram_total_gb.is_none() {
            self.vram_total_gb = vram_total_gb;
        }
        if self.vram_game_gb.is_none() {
            self.vram_game_gb = vram_game_gb;
        }
    }
}

/// Where a card is on the PCI bus, by which Windows and its maker's library can tell that they mean the same
/// one: bus and device.
pub type PciPlace = (u32, u32);

// NVML's reasons for lower clocks (nvmlClocksEventReason*). They stand for every maker's: NVML's readings need
// no mapping, and the other libraries set the same bits for the same reasons (`LIMIT_*`).
const SW_POWER_CAP: u64 = 0x4;
const HW_SLOWDOWN: u64 = 0x8;
const SW_THERMAL: u64 = 0x20;
const HW_THERMAL: u64 = 0x40;
const HW_POWER_BRAKE: u64 = 0x80;
const BOARD_LIMIT: u64 = 0x200;
const RELIABILITY: u64 = 0x400;

/// For a library that says why in its own words. The card draws more power than it may.
pub const LIMIT_POWER: u64 = SW_POWER_CAP | BOARD_LIMIT;
/// Too hot.
pub const LIMIT_HEAT: u64 = SW_THERMAL;
/// More current than its power supply can give, which counts as a power limit here. NVML has no bit for it.
pub const LIMIT_CURRENT: u64 = 0x800;
/// At its voltage limit. Any card at full boost sits there and there is nothing to do about it, so the overlay
/// never says it (see `widget::gpu_limit`); it is kept apart from the power limits so that it doesn't colour the watts.
pub const LIMIT_VOLTAGE: u64 = RELIABILITY;

/// The reason worth naming, most serious first. Idle and clocks set by the user are no slowdown.
pub fn slowdown_name(reasons: u64) -> Option<&'static str> {
    let any = |bits: u64| reasons & bits != 0;
    if any(SW_THERMAL | HW_THERMAL) {
        Some("heat limit")
    } else if any(HW_POWER_BRAKE) {
        Some("PSU limit")
    } else if any(SW_POWER_CAP | BOARD_LIMIT | LIMIT_CURRENT) {
        Some("power limit")
    } else if any(HW_SLOWDOWN) {
        Some("hardware limit")
    } else if any(RELIABILITY) {
        Some("voltage limit")
    } else {
        None
    }
}

/// The reasons that last. The driver reports some for a moment whenever the clocks change, and trades one for
/// another several times a second at full load: a reason counts once half of the last ten readings (five
/// seconds) had it, and until at most one of them has.
#[derive(Default)]
pub struct Slowdowns {
    last: std::collections::VecDeque<u64>,
    held: u64,
}

const SLOWDOWN_READINGS: usize = 10;

impl Slowdowns {
    pub fn add(&mut self, reasons: u64) -> u64 {
        self.last.push_back(reasons);
        if self.last.len() > SLOWDOWN_READINGS {
            self.last.pop_front();
        }
        self.held = (0..64)
            .map(|b| 1u64 << b)
            .filter(|bit| {
                let seen = self.last.iter().filter(|r| *r & bit != 0).count();
                seen >= if self.held & bit != 0 { 2 } else { SLOWDOWN_READINGS / 2 }
            })
            .sum();
        self.held
    }
}

#[derive(Default, Clone)]
pub struct SystemReadout {
    pub cpu_pct: Option<f64>,
    /// The busiest logical core.
    pub core_pct: Option<f64>,
    pub cpu_game_pct: Option<f64>,
    pub ram_used_gb: f64,
    pub ram_total_gb: f64,
    pub ram_game_gb: Option<f64>,
}

// ---- NVML ----

#[repr(C)]
#[derive(Default)]
struct NvmlUtilization {
    gpu: u32,
    memory: u32,
}

#[repr(C)]
#[allow(dead_code)] // fields mirror the C layout; not all are read
#[derive(Default)]
struct NvmlMemoryV2 {
    version: u32,
    total: u64,
    reserved: u64,
    free: u64,
    used: u64,
}

/// NVML_STRUCT_VERSION(Memory, 2): the struct size with the version in the top byte.
const NVML_MEMORY_V2: u32 = std::mem::size_of::<NvmlMemoryV2>() as u32 | (2 << 24);

#[repr(C)]
#[derive(Default)]
#[allow(dead_code)] // fields mirror the C layout; not all are read
struct NvmlMemory {
    total: u64,
    free: u64,
    used: u64,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct NvmlProcessInfo {
    pid: u32,
    used_gpu_memory: u64,
    gpu_instance_id: u32,
    compute_instance_id: u32,
}

/// nvmlPciInfo_t
#[repr(C)]
#[derive(Default)]
#[allow(dead_code)] // fields mirror the C layout; not all are read
struct NvmlPciInfo {
    id_legacy: [u8; 16],
    domain: u32,
    bus: u32,
    device: u32,
    pci_device: u32,
    pci_subsystem: u32,
    id: [u8; 32],
}

type Device = *mut core::ffi::c_void;
const NVML_SUCCESS: i32 = 0;
const NVML_TEMPERATURE_GPU: u32 = 0;
const NVML_VALUE_NOT_AVAILABLE: u64 = u64::MAX;

struct NvmlFns {
    utilization: unsafe extern "C" fn(Device, *mut NvmlUtilization) -> i32,
    temperature: unsafe extern "C" fn(Device, u32, *mut u32) -> i32,
    power: unsafe extern "C" fn(Device, *mut u32) -> i32,
    memory: unsafe extern "C" fn(Device, *mut NvmlMemory) -> i32,
    memory_v2: Option<unsafe extern "C" fn(Device, *mut NvmlMemoryV2) -> i32>,
    reasons: Option<unsafe extern "C" fn(Device, *mut u64) -> i32>,
    processes: Option<unsafe extern "C" fn(Device, *mut u32, *mut NvmlProcessInfo) -> i32>,
}

/// nvml.dll from where the driver puts it, and nowhere else: Kasumi runs as administrator, and a search by name starts in
/// the program's own folder, where anyone may put one.
unsafe fn load_nvml() -> Option<HMODULE> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    unsafe {
        if let Ok(lib) = LoadLibraryExW(w!("nvml.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) {
            return Some(lib);
        }
        // Drivers before the DCH ones (2018) have it here.
        let folder = SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None).ok()?;
        let path = folder.to_string();
        CoTaskMemFree(Some(folder.0 as *const _));
        let path = HSTRING::from(format!("{}\\NVIDIA Corporation\\NVSMI\\nvml.dll", path.ok()?));
        LoadLibraryExW(PCWSTR(path.as_ptr()), None, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32).ok()
    }
}

/// Why a maker's library has no figures.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum NoFigures {
    /// The game runs on another maker's card.
    OtherCard,
    /// The driver answers nothing any more: it restarted or was updated, and the library must be opened again.
    DriverGone,
}

/// The NVIDIA cards through NVML; closed when dropped.
pub struct Nvml {
    /// None only for the tests' made-up driver.
    lib: Option<HMODULE>,
    shutdown: Option<unsafe extern "C" fn() -> i32>,
    fns: NvmlFns,
    /// At least one, and where each is if the driver says.
    devices: Vec<(Device, Option<PciPlace>)>,
}

// The device handles are only used from the thread that owns the Nvml value.
unsafe impl Send for Nvml {}

impl Drop for Nvml {
    fn drop(&mut self) {
        unsafe {
            if let Some(f) = self.shutdown {
                f();
            }
            // An updated driver brings its own nvml.dll, which only loads once the old one is let go.
            if let Some(lib) = self.lib {
                let _ = FreeLibrary(lib);
            }
        }
    }
}

impl Nvml {
    /// None without an NVIDIA driver.
    pub fn open() -> Option<Nvml> {
        unsafe {
            let lib = load_nvml()?;
            let loaded = Self::load(lib);
            if loaded.is_none() {
                // Not usable (no NVIDIA driver, or it fails to start): don't keep the library mapped.
                let _ = FreeLibrary(lib);
            }
            loaded
        }
    }

    unsafe fn load(lib: HMODULE) -> Option<Nvml> {
        unsafe {
            macro_rules! sym {
                ($name:expr) => {
                    GetProcAddress(lib, $name).map(|f| std::mem::transmute(f))
                };
            }
            let init: unsafe extern "C" fn() -> i32 = sym!(s!("nvmlInit_v2"))?;
            let by_index: unsafe extern "C" fn(u32, *mut Device) -> i32 = sym!(s!("nvmlDeviceGetHandleByIndex_v2"))?;
            let fns = NvmlFns {
                utilization: sym!(s!("nvmlDeviceGetUtilizationRates"))?,
                temperature: sym!(s!("nvmlDeviceGetTemperature"))?,
                power: sym!(s!("nvmlDeviceGetPowerUsage"))?,
                memory: sym!(s!("nvmlDeviceGetMemoryInfo"))?,
                memory_v2: sym!(s!("nvmlDeviceGetMemoryInfo_v2")),
                // The newer of the two names (NVML 12) isn't in older drivers; both give the same.
                reasons: sym!(s!("nvmlDeviceGetCurrentClocksThrottleReasons")),
                processes: sym!(s!("nvmlDeviceGetGraphicsRunningProcesses_v3")),
            };
            let shutdown: Option<unsafe extern "C" fn() -> i32> = sym!(s!("nvmlShutdown"));
            if init() != NVML_SUCCESS {
                return None;
            }
            let count: Option<unsafe extern "C" fn(*mut u32) -> i32> = sym!(s!("nvmlDeviceGetCount_v2"));
            let place: Option<unsafe extern "C" fn(Device, *mut NvmlPciInfo) -> i32> = sym!(s!("nvmlDeviceGetPciInfo_v3"));
            let mut n = 0u32;
            if !count.is_some_and(|f| f(&mut n) == NVML_SUCCESS) {
                n = 1;
            }
            let devices: Vec<_> = (0..n)
                .filter_map(|i| {
                    let mut device: Device = std::ptr::null_mut();
                    (by_index(i, &mut device) == NVML_SUCCESS).then(|| {
                        let mut at = NvmlPciInfo::default();
                        (device, place.is_some_and(|f| f(device, &mut at) == NVML_SUCCESS).then_some((at.bus, at.device)))
                    })
                })
                .collect();
            if devices.is_empty() {
                if let Some(f) = shutdown {
                    f();
                }
                return None;
            }
            Some(Nvml { lib: Some(lib), shutdown, fns, devices })
        }
    }

    /// Where its cards are, for the diagnostic (see `vendors::diagnose`).
    pub fn places(&self) -> Vec<Option<PciPlace>> {
        self.devices.iter().map(|d| d.1).collect()
    }

    /// The card at `card`, or the first one where that is not known.
    pub fn read(&self, game_pid: Option<u32>, card: Option<PciPlace>) -> Result<GpuReadout, NoFigures> {
        let known = card.filter(|_| self.devices.iter().all(|d| d.1.is_some()));
        let device = self.devices.iter().find(|d| known.is_none() || d.1 == known).ok_or(NoFigures::OtherCard)?.0;
        let f = &self.fns;
        let mut r = GpuReadout::default();
        unsafe {
            let mut u = NvmlUtilization::default();
            if (f.utilization)(device, &mut u) == NVML_SUCCESS {
                r.usage_pct = Some(u.gpu);
            }
            let mut t = 0u32;
            if (f.temperature)(device, NVML_TEMPERATURE_GPU, &mut t) == NVML_SUCCESS {
                r.temp_c = Some(t);
            }
            let mut mw = 0u32;
            if (f.power)(device, &mut mw) == NVML_SUCCESS {
                r.power_w = Some(mw as f64 / 1000.0);
            }
            let mut reasons = 0u64;
            if f.reasons.is_some_and(|f| f(device, &mut reasons) == NVML_SUCCESS) {
                r.slowdown = reasons;
            }
            // Newer drivers report the memory the driver and firmware reserve; usable = total - reserved,
            // and "used" then counts only allocations. Older drivers: total and used as reported.
            let mut m2 = NvmlMemoryV2 { version: NVML_MEMORY_V2, ..Default::default() };
            let mut m = NvmlMemory::default();
            if f.memory_v2.is_some_and(|v2| v2(device, &mut m2) == NVML_SUCCESS) {
                r.vram_used_gb = Some(m2.used as f64 / GB);
                r.vram_total_gb = Some(m2.total.saturating_sub(m2.reserved) as f64 / GB);
            } else if (f.memory)(device, &mut m) == NVML_SUCCESS {
                r.vram_used_gb = Some(m.used as f64 / GB);
                r.vram_total_gb = Some(m.total as f64 / GB);
            }
            if let (Some(list), Some(pid)) = (f.processes, game_pid) {
                let mut infos = [NvmlProcessInfo::default(); 128];
                let mut count = infos.len() as u32;
                if list(device, &mut count, infos.as_mut_ptr()) == NVML_SUCCESS {
                    r.vram_game_gb = infos[..count as usize]
                        .iter()
                        .find(|i| i.pid == pid && i.used_gpu_memory != NVML_VALUE_NOT_AVAILABLE)
                        .map(|i| i.used_gpu_memory as f64 / GB);
                }
            }
        }
        if r.usage_pct.is_none() && r.temp_c.is_none() && r.power_w.is_none() && r.vram_used_gb.is_none() {
            return Err(NoFigures::DriverGone);
        }
        Ok(r)
    }
}

// ---- CPU, RAM, render API ----

fn ft(t: FILETIME) -> u64 {
    ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64
}

struct GameHandle {
    pid: u32,
    handle: HANDLE,
    last_cpu: Option<(Instant, u64)>,
}

impl Drop for GameHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.handle);
        }
    }
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQuerySystemInformation(class: u32, info: *mut core::ffi::c_void, len: u32, needed: *mut u32) -> i32;
}
const SYSTEM_PROCESSOR_PERFORMANCE: u32 = 8;

/// SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION: one core's times so far, in 100 ns; kernel includes idle.
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct CoreTimes {
    idle: i64,
    kernel: i64,
    user: i64,
    dpc: i64,
    interrupt: i64,
    interrupts: u32,
}

/// Every logical core's times (of the first 64: Windows gives one processor group).
fn core_times() -> Vec<CoreTimes> {
    let mut cores = vec![CoreTimes::default(); 64];
    let mut len = 0u32;
    let size = std::mem::size_of::<CoreTimes>();
    let status = unsafe { NtQuerySystemInformation(SYSTEM_PROCESSOR_PERFORMANCE, cores.as_mut_ptr().cast(), (size * cores.len()) as u32, &mut len) };
    cores.truncate(if status == 0 { len as usize / size } else { 0 });
    cores
}

/// The load of the busiest core between two readings, percent.
fn busiest_core(before: &[CoreTimes], now: &[CoreTimes]) -> Option<f64> {
    if before.len() != now.len() {
        return None;
    }
    let load = |(b, n): (&CoreTimes, &CoreTimes)| {
        let total = (n.kernel + n.user) - (b.kernel + b.user);
        (total > 0).then(|| 100.0 * (1.0 - (n.idle - b.idle) as f64 / total as f64).clamp(0.0, 1.0))
    };
    before.iter().zip(now).filter_map(load).max_by(f64::total_cmp)
}

/// CPU usage (system and one process) and memory. Usage is measured between calls.
pub struct System {
    last_sys: Option<(u64, u64)>, // (idle, kernel + user) in 100 ns
    last_cores: Vec<CoreTimes>,
    game: Option<GameHandle>,
    cpus: f64,
}

impl Default for System {
    fn default() -> Self {
        System { last_sys: None, last_cores: Vec::new(), game: None, cpus: std::thread::available_parallelism().map_or(1, |n| n.get()) as f64 }
    }
}

impl System {
    pub fn read(&mut self, game_pid: Option<u32>) -> SystemReadout {
        let mut r = SystemReadout::default();
        let cores = core_times();
        r.core_pct = busiest_core(&self.last_cores, &cores);
        self.last_cores = cores;
        unsafe {
            let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
            if GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).is_ok() {
                let (idle, total) = (ft(idle), ft(kernel) + ft(user)); // kernel time includes idle time
                if let Some((pi, pt)) = self.last_sys && total > pt {
                    r.cpu_pct = Some(100.0 * (1.0 - idle.saturating_sub(pi) as f64 / (total - pt) as f64));
                }
                self.last_sys = Some((idle, total));
            }

            let mut mem = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
            if GlobalMemoryStatusEx(&mut mem).is_ok() {
                r.ram_total_gb = mem.ullTotalPhys as f64 / GB;
                r.ram_used_gb = mem.ullTotalPhys.saturating_sub(mem.ullAvailPhys) as f64 / GB;
            }

            if self.game.as_ref().map(|g| g.pid) != game_pid {
                self.game = game_pid.and_then(|pid| {
                    let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
                    Some(GameHandle { pid, handle, last_cpu: None })
                });
            }
            if let Some(g) = &mut self.game {
                let (mut c, mut e, mut k, mut u) = Default::default();
                if GetProcessTimes(g.handle, &mut c, &mut e, &mut k, &mut u).is_ok() {
                    let now = Instant::now();
                    let used = ft(k) + ft(u);
                    if let Some((t0, u0)) = g.last_cpu {
                        let elapsed = now.duration_since(t0).as_nanos() as f64 / 100.0;
                        if elapsed > 0.0 {
                            r.cpu_game_pct = Some(100.0 * used.saturating_sub(u0) as f64 / (elapsed * self.cpus));
                        }
                    }
                    g.last_cpu = Some((now, used));
                }
                let mut pmc = PROCESS_MEMORY_COUNTERS {
                    cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
                    ..Default::default()
                };
                if GetProcessMemoryInfo(g.handle, &mut pmc, pmc.cb).is_ok() {
                    r.ram_game_gb = Some(pmc.WorkingSetSize as f64 / GB);
                }
            }
        }
        r
    }
}

/// Graphics modules a process has loaded, cached per process for a few seconds.
#[derive(Default)]
pub struct ApiDetector {
    /// Per process: when the modules were read, their lower-case names, and each one's address range.
    cache: HashMap<u32, (Instant, Vec<String>, Vec<(usize, usize)>)>,
    /// Per process and thread (ids are reused by later processes): the module its start address lies in.
    threads: HashMap<(u32, u32), Option<String>>,
}

impl ApiDetector {
    /// The render API from the process's loaded modules, given how its frames reach Windows:
    /// `runtime` is "DXGI", "D3D9" or "kernel" (flips with no DirectX runtime event: Vulkan or OpenGL).
    /// With call stacks of DXGI presents, what the presents pass through decides: OpenGL and Vulkan
    /// presented through DXGI go through opengl32.dll or vulkan-1.dll, Direct3D through neither,
    /// however many graphics drivers the game has loaded.
    /// `images` are the process's images from the kernel's load events, used when its modules can't
    /// be listed (anti-cheat blocks that).
    pub fn api(&mut self, pid: u32, runtime: &str, stacks: &[Vec<u64>], images: &[(String, u64, u64)]) -> String {
        let fresh = self.cache.get(&pid).is_some_and(|(t, _, _)| t.elapsed().as_secs() < 5);
        if !fresh {
            let (names, ranges) = loaded_modules(pid)
                .filter(|(names, _)| !names.is_empty())
                .unwrap_or_else(|| images.iter().map(|(n, b, s)| (n.clone(), (*b as usize, *s as usize))).unzip());
            // Sorted by address, so the stacks' addresses are found by search, not by a pass over every module.
            let mut both: Vec<(usize, usize, String)> = ranges.into_iter().zip(names).map(|((b, s), n)| (b, s, n)).collect();
            both.sort_unstable_by_key(|m| m.0);
            let ranges: Vec<(usize, usize)> = both.iter().map(|m| (m.0, m.1)).collect();
            let names: Vec<String> = both.into_iter().map(|m| m.2).collect();
            self.cache.insert(pid, (Instant::now(), names, ranges));
            self.cache.retain(|_, (t, _, _)| t.elapsed().as_secs() < 60);
        }
        let (_, names, ranges) = &self.cache[&pid];
        if runtime == "DXGI" && !stacks.is_empty() {
            let in_stacks: Vec<&str> = stacks
                .iter()
                .flatten()
                .filter_map(|&a| range_at(ranges, a as usize))
                .map(|i| names[i].as_str())
                .collect();
            return api_from_stacks(&in_stacks, names).into();
        }
        api_from_modules(names, runtime).into()
    }

    /// Which frame generation runs, and how that was decided (for the log). Games often load more
    /// than one kind's library (many load DLSS frame generation even while FSR's runs), so the
    /// threads that present the frames decide first: FSR and XeSS present generated frames from a
    /// thread of their own, started in their library. Failing that, the loaded libraries decide when
    /// they hold only one kind. Call after `api`, which reads the modules.
    pub fn frame_gen(&mut self, pid: u32, present_threads: &[u32], stacks: &[Vec<u64>]) -> (Option<&'static str>, String) {
        let Some((_, names, ranges)) = self.cache.get(&pid) else { return (None, String::new()) };
        let module_at = |a: u64| range_at(ranges, a as usize).map(|i| names[i].as_str());
        // The call stacks of presents: the frame generation library nearest the present call is the
        // one presenting (a library further out only passes the call on). Most stacks decide.
        let mut votes: Vec<(&'static str, &str, usize)> = Vec::new();
        for stack in stacks {
            if let Some((kind, m)) = stack.iter().filter_map(|&a| module_at(a)).find_map(|m| frame_gen_of(m).map(|k| (k, m))) {
                match votes.iter_mut().find(|v| v.0 == kind) {
                    Some(v) => v.2 += 1,
                    None => votes.push((kind, m, 1)),
                }
            }
        }
        if let Some(&(kind, m, _)) = votes.iter().max_by_key(|v| v.2) {
            return (Some(kind), format!("presents pass through {m}"));
        }
        let mut seen = Vec::new();
        for &tid in present_threads {
            let module = self
                .threads
                .entry((pid, tid))
                .or_insert_with(|| {
                    let start = thread_start(tid)?;
                    range_at(ranges, start).map(|i| names[i].clone())
                })
                .clone();
            if let Some(m) = &module && let Some(kind) = frame_gen_of(m) {
                return (Some(kind), format!("presenting thread {tid} in {m}"));
            }
            seen.push(format!("{tid} in {}", module.as_deref().unwrap_or("?")));
        }
        if self.threads.len() > 4096 {
            self.threads.clear();
        }
        // FSR always presents from its own thread in its library, so a loaded FSR library with no
        // presenting thread in it is idle (usually just upscaling) and does not count.
        let loaded: Vec<String> = names.iter().filter(|m| frame_gen_of(m).is_some_and(|k| k != "FSR")).cloned().collect();
        let kind = frame_gen_from_modules(&loaded);
        let libs: Vec<&str> = names.iter().filter(|m| frame_gen_of(m).is_some()).map(String::as_str).collect();
        seen.sort();
        let stack_mods: Vec<&str> = {
            let mut v: Vec<&str> = stacks.first().map_or(Vec::new(), |s| s.iter().filter_map(|&a| module_at(a)).collect());
            v.dedup();
            v
        };
        let how = format!(
            "{}; {} present stacks, first: {}; presenting threads: {}; frame generation libraries: {}",
            if kind.is_some() { "the only active library loaded" } else { "unknown" },
            stacks.len(),
            stack_mods.join(" < "),
            seen.join(", "),
            libs.join(", ")
        );
        (kind, how)
    }
}

/// The frame generation kind a module belongs to, from its lower-case name: NVIDIA's
/// nvngx_dlssg.dll (or Streamline's sl.dlss_g.dll) for DLSS; libxess_fg.dll for XeSS;
/// amd_fidelityfx_*.dll (FSR 3.1 and later) or ffx_*.dll (FSR 3.0) for FSR.
fn frame_gen_of(module: &str) -> Option<&'static str> {
    if module == "nvngx_dlssg.dll" || module.starts_with("sl.dlss_g") {
        Some("DLSS")
    } else if module.starts_with("libxess_fg") {
        Some("XeSS")
    } else if module.starts_with("amd_fidelityfx_") || module.starts_with("ffx_") {
        Some("FSR")
    } else {
        None
    }
}

/// The frame generation kind among loaded modules when they hold exactly one; with none or several
/// (FSR's library also does upscaling only, and games load DLSS's whether it runs or not) it can't
/// be told this way.
fn frame_gen_from_modules(mods: &[String]) -> Option<&'static str> {
    let mut kinds: Vec<&'static str> = mods.iter().filter_map(|m| frame_gen_of(m)).collect();
    kinds.sort();
    kinds.dedup();
    (kinds.len() == 1).then(|| kinds[0])
}

/// A thread's start address (where its code began running), if the thread can be opened.
fn thread_start(tid: u32) -> Option<usize> {
    use windows::Wdk::System::Threading::{NtQueryInformationThread, ThreadQuerySetWin32StartAddress};
    use windows::Win32::System::Threading::{OpenThread, THREAD_QUERY_INFORMATION};
    unsafe {
        let h = OpenThread(THREAD_QUERY_INFORMATION, false, tid).ok()?;
        let mut addr = 0usize;
        let status = NtQueryInformationThread(
            h,
            ThreadQuerySetWin32StartAddress,
            (&mut addr as *mut usize).cast(),
            std::mem::size_of::<usize>() as u32,
            std::ptr::null_mut(),
        );
        let _ = CloseHandle(h);
        (status.is_ok() && addr != 0).then_some(addr)
    }
}

/// The render API from lower-case module names and the present path (see `ApiDetector::api`).
///
/// Vulkan and OpenGL games can present through a DXGI swap chain (NVIDIA's "Vulkan/OpenGL present
/// method: layered on DXGI", AMD and Intel do the same), which also loads Direct3D. So a vendor's
/// Vulkan or OpenGL driver being loaded decides first; a game that only probes for Vulkan usually
/// drops the driver again.
fn api_from_modules(mods: &[String], runtime: &str) -> &'static str {
    let has = |m: &str| mods.iter().any(|x| x == m);
    let any = |f: &dyn Fn(&str) -> bool| mods.iter().any(|x| f(x));
    // NVIDIA's nvoglv*.dll is both its Vulkan and its OpenGL driver.
    let nvidia_gl_vk = has("nvoglv64.dll") || has("nvoglv32.dll");
    let vulkan_driver = nvidia_gl_vk
        || has("amdvlk64.dll")
        || has("amdvlk32.dll")
        || any(&|m| m.starts_with("igvk") && m.ends_with(".dll"));
    let opengl_driver = nvidia_gl_vk
        || has("atio6axx.dll")
        || has("atioglxx.dll")
        || any(&|m| m.starts_with("ig") && m.ends_with("icd64.dll"));
    match runtime {
        "D3D9" => "Direct3D 9",
        _ if has("vulkan-1.dll") && vulkan_driver => "Vulkan",
        _ if has("opengl32.dll") && opengl_driver && !has("vulkan-1.dll") => "OpenGL",
        "DXGI" if has("d3d12.dll") => "Direct3D 12",
        "DXGI" if has("d3d11.dll") => "Direct3D 11",
        "DXGI" if has("d3d10.dll") || has("d3d10_1.dll") => "Direct3D 10",
        "DXGI" => "DirectX",
        _ if has("vulkan-1.dll") => "Vulkan",
        _ if has("opengl32.dll") => "OpenGL",
        _ => "Unknown API",
    }
}

/// The render API of DXGI presents from the modules in their call stacks (`in_stacks`) and the
/// modules loaded (`mods`, for which Direct3D). A present that passes through a Vulkan or OpenGL
/// driver is one of those two, even with neither runtime in the stack: NVIDIA's Vulkan driver
/// presents from a thread of its own, so vulkan-1.dll is never on the way. Which of the two, the
/// loaded runtimes tell; with both, Vulkan (overlays load opengl32.dll into games of any API).
fn api_from_stacks(in_stacks: &[&str], mods: &[String]) -> &'static str {
    let has = |m: &str| mods.iter().any(|x| x == m);
    let gl_vk_driver = in_stacks.iter().any(|m| {
        matches!(*m, "nvoglv64.dll" | "nvoglv32.dll" | "amdvlk64.dll" | "amdvlk32.dll" | "atio6axx.dll" | "atioglxx.dll")
            || (m.starts_with("igvk") && m.ends_with(".dll"))
            || (m.starts_with("ig") && m.ends_with("icd64.dll"))
    });
    if in_stacks.contains(&"opengl32.dll") {
        "OpenGL"
    } else if in_stacks.contains(&"vulkan-1.dll") {
        "Vulkan"
    } else if gl_vk_driver && (has("vulkan-1.dll") || !has("opengl32.dll")) {
        "Vulkan"
    } else if gl_vk_driver {
        "OpenGL"
    } else {
        let d3d: Vec<String> = mods.iter().filter(|m| *m != "opengl32.dll" && *m != "vulkan-1.dll").cloned().collect();
        api_from_modules(&d3d, "DXGI")
    }
}

/// Lower-case names of a process's loaded modules (reads only the module list).
fn loaded_modules(pid: u32) -> Option<(Vec<String>, Vec<(usize, usize)>)> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, false, pid).ok()?;
        // Start with room for 1024 and grow to what the process reports (big games load more).
        let mut mods = vec![HMODULE::default(); 1024];
        let mut needed = 0u32;
        let mut ok = false;
        for _ in 0..3 {
            ok = EnumProcessModulesEx(
                h,
                mods.as_mut_ptr(),
                (mods.len() * std::mem::size_of::<HMODULE>()) as u32,
                &mut needed,
                LIST_MODULES_ALL,
            )
            .is_ok();
            let want = needed as usize / std::mem::size_of::<HMODULE>();
            if !ok || want <= mods.len() {
                break;
            }
            mods.resize(want + 64, HMODULE::default());
        }
        let mut names = Vec::new();
        let mut ranges = Vec::new();
        if ok {
            let n = (needed as usize / std::mem::size_of::<HMODULE>()).min(mods.len());
            let mut buf = [0u16; 260];
            for &m in &mods[..n] {
                let len = GetModuleBaseNameW(h, Some(m), &mut buf) as usize;
                if len > 0 {
                    let mut info = MODULEINFO::default();
                    let _ = GetModuleInformation(h, m, &mut info, std::mem::size_of::<MODULEINFO>() as u32);
                    names.push(String::from_utf16_lossy(&buf[..len]).to_lowercase());
                    ranges.push((info.lpBaseOfDll as usize, info.SizeOfImage as usize));
                }
            }
        }
        let _ = CloseHandle(h);
        ok.then_some((names, ranges))
    }
}

/// The module whose address range holds `addr`, from ranges sorted by their start.
fn range_at(ranges: &[(usize, usize)], addr: usize) -> Option<usize> {
    let after = ranges.partition_point(|&(base, _)| base <= addr);
    let i = after.checked_sub(1)?;
    (addr < ranges[i].0 + ranges[i].1).then_some(i)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    // A made-up driver: the bits of the device handle say which calls it answers.
    fn status(d: Device, bit: usize) -> i32 {
        if d as usize & bit != 0 { NVML_SUCCESS } else { 15 }
    }
    unsafe extern "C" fn utilization(d: Device, _: *mut NvmlUtilization) -> i32 {
        status(d, 1)
    }
    unsafe extern "C" fn temperature(d: Device, _: u32, _: *mut u32) -> i32 {
        status(d, 2)
    }
    unsafe extern "C" fn power(d: Device, _: *mut u32) -> i32 {
        status(d, 4)
    }
    unsafe extern "C" fn memory(d: Device, _: *mut NvmlMemory) -> i32 {
        status(d, 8)
    }

    prop_compose! {
        fn any_readout()(usage_pct in any::<Option<u32>>(), temp_c in any::<Option<u32>>(), gb in proptest::array::uniform4(proptest::option::of(0.0..999.0f64)), slowdown in any::<u64>(), card in any::<Option<PciPlace>>(), card_name in any::<Option<String>>()) -> GpuReadout {
            let [power_w, vram_used_gb, vram_total_gb, vram_game_gb] = gb;
            GpuReadout { usage_pct, temp_c, power_w, vram_used_gb, vram_total_gb, vram_game_gb, slowdown, card, card_name }
        }
    }

    proptest! {
        /// Whichever calls the driver still answers, it only counts as gone when it answers none, and a card that is
        /// not its own never makes it look gone.
        #[test]
        fn the_driver_is_gone_only_when_nothing_answers(answers in 0usize..16, card in proptest::option::of(0u32..3)) {
            let fns = NvmlFns { utilization, temperature, power, memory, memory_v2: None, reasons: None, processes: None };
            let nvml = Nvml { lib: None, shutdown: None, fns, devices: vec![(answers as Device, Some((1, 0)))] };
            let seen = nvml.read(None, card.map(|bus| (bus, 0)));
            if card.is_some_and(|bus| bus != 1) {
                prop_assert_eq!(seen.err(), Some(NoFigures::OtherCard));
            } else {
                prop_assert_eq!(seen.err(), (answers == 0).then_some(NoFigures::DriverGone));
            }
        }

        /// Whatever a maker's library and Windows say: a figure of the library stays, one it leaves unsaid is Windows', and
        /// the limits and the card are never Windows' to say.
        #[test]
        fn windows_says_only_what_the_library_leaves_unsaid(library in any_readout(), windows in any_readout()) {
            let mut both = library.clone();
            both.fill_from(windows.clone());
            let want = GpuReadout {
                usage_pct: library.usage_pct.or(windows.usage_pct),
                temp_c: library.temp_c.or(windows.temp_c),
                power_w: library.power_w.or(windows.power_w),
                vram_used_gb: library.vram_used_gb.or(windows.vram_used_gb),
                vram_total_gb: library.vram_total_gb.or(windows.vram_total_gb),
                vram_game_gb: library.vram_game_gb.or(windows.vram_game_gb),
                ..library
            };
            prop_assert_eq!(both, want);
        }

        /// Whichever limits a library sets at once, the most serious is named: heat, then power or current, then voltage.
        #[test]
        fn the_most_serious_limit_is_named(heat in any::<bool>(), power in any::<bool>(), current in any::<bool>(), voltage in any::<bool>()) {
            let bits = [(heat, LIMIT_HEAT), (power, LIMIT_POWER), (current, LIMIT_CURRENT), (voltage, LIMIT_VOLTAGE)];
            let set = bits.iter().filter(|b| b.0).fold(0, |all, b| all | b.1);
            let want = if heat { Some("heat limit") } else if power || current { Some("power limit") } else { voltage.then_some("voltage limit") };
            prop_assert_eq!(slowdown_name(set), want);
        }
    }
}
