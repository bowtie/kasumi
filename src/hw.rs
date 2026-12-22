//! Hardware readouts for the overlay: GPU usage, temperature, power and memory through NVIDIA's NVML
//! (nvml.dll, installed with the driver, loaded at run time), and CPU usage, RAM and the render API of a
//! process through ordinary Windows calls. Nothing here touches the game's memory or code: the API is
//! read from the list of modules the game has loaded.

use std::collections::HashMap;
use std::time::Instant;
use windows::core::{s, w};
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, HMODULE};
use windows::Win32::Foundation::FreeLibrary;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::ProcessStatus::{
    EnumProcessModulesEx, GetModuleBaseNameW, GetModuleInformation, MODULEINFO, GetProcessMemoryInfo, LIST_MODULES_ALL, PROCESS_MEMORY_COUNTERS,
};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::{
    GetProcessTimes, GetSystemTimes, OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_VM_READ,
};

const GB: f64 = 1024.0 * 1024.0 * 1024.0;

#[derive(Default, Clone)]
pub struct GpuReadout {
    pub usage_pct: Option<u32>,
    pub temp_c: Option<u32>,
    pub power_w: Option<f64>,
    pub vram_used_gb: Option<f64>,
    pub vram_total_gb: Option<f64>,
    /// The game's own VRAM; NVML often cannot report it under Windows' driver model.
    pub vram_game_gb: Option<f64>,
    /// What holds the GPU's clocks back, by NVML's bits (see `slowdown_name`).
    pub slowdown: u64,
}

// NVML's reasons for lower clocks (nvmlClocksEventReason*).
const SW_POWER_CAP: u64 = 0x4;
const HW_SLOWDOWN: u64 = 0x8;
const SW_THERMAL: u64 = 0x20;
const HW_THERMAL: u64 = 0x40;
const HW_POWER_BRAKE: u64 = 0x80;
const BOARD_LIMIT: u64 = 0x200;
const RELIABILITY: u64 = 0x400;

/// The reason worth naming, most serious first. Idle and clocks set by the user are no slowdown.
pub fn slowdown_name(reasons: u64) -> Option<&'static str> {
    let any = |bits: u64| reasons & bits != 0;
    if any(SW_THERMAL | HW_THERMAL) {
        Some("heat limit")
    } else if any(HW_POWER_BRAKE) {
        Some("PSU limit")
    } else if any(SW_POWER_CAP | BOARD_LIMIT) {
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

/// NVIDIA GPU 0 through NVML; None without an NVIDIA driver.
pub struct Nvml {
    fns: NvmlFns,
    device: Device,
}

// The device handle is only used from the thread that owns the Nvml value.
unsafe impl Send for Nvml {}

impl Nvml {
    pub fn open() -> Option<Nvml> {
        unsafe {
            let lib: HMODULE = LoadLibraryW(w!("nvml.dll")).ok()?;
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
            if init() != NVML_SUCCESS {
                return None;
            }
            let mut device: Device = std::ptr::null_mut();
            if by_index(0, &mut device) != NVML_SUCCESS {
                return None;
            }
            Some(Nvml { fns, device })
        }
    }

    pub fn read(&self, game_pid: Option<u32>) -> GpuReadout {
        let f = &self.fns;
        let mut r = GpuReadout::default();
        unsafe {
            let mut u = NvmlUtilization::default();
            if (f.utilization)(self.device, &mut u) == NVML_SUCCESS {
                r.usage_pct = Some(u.gpu);
            }
            let mut t = 0u32;
            if (f.temperature)(self.device, NVML_TEMPERATURE_GPU, &mut t) == NVML_SUCCESS {
                r.temp_c = Some(t);
            }
            let mut mw = 0u32;
            if (f.power)(self.device, &mut mw) == NVML_SUCCESS {
                r.power_w = Some(mw as f64 / 1000.0);
            }
            let mut reasons = 0u64;
            if f.reasons.is_some_and(|f| f(self.device, &mut reasons) == NVML_SUCCESS) {
                r.slowdown = reasons;
            }
            // Newer drivers report the memory the driver and firmware reserve; usable = total - reserved,
            // and "used" then counts only allocations. Older drivers: total and used as reported.
            let mut m2 = NvmlMemoryV2 { version: NVML_MEMORY_V2, ..Default::default() };
            let mut m = NvmlMemory::default();
            if f.memory_v2.is_some_and(|v2| v2(self.device, &mut m2) == NVML_SUCCESS) {
                r.vram_used_gb = Some(m2.used as f64 / GB);
                r.vram_total_gb = Some(m2.total.saturating_sub(m2.reserved) as f64 / GB);
            } else if (f.memory)(self.device, &mut m) == NVML_SUCCESS {
                r.vram_used_gb = Some(m.used as f64 / GB);
                r.vram_total_gb = Some(m.total as f64 / GB);
            }
            if let (Some(list), Some(pid)) = (f.processes, game_pid) {
                let mut infos = [NvmlProcessInfo::default(); 128];
                let mut count = infos.len() as u32;
                if list(self.device, &mut count, infos.as_mut_ptr()) == NVML_SUCCESS {
                    r.vram_game_gb = infos[..count as usize]
                        .iter()
                        .find(|i| i.pid == pid && i.used_gpu_memory != NVML_VALUE_NOT_AVAILABLE)
                        .map(|i| i.used_gpu_memory as f64 / GB);
                }
            }
        }
        r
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

/// A process's dedicated VRAM from Windows' GPU performance counters ("GPU Process Memory", the source
/// Task Manager uses). NVML cannot report per-process memory under Windows' driver model.
pub struct GpuProcessMemory {
    query: windows::Win32::System::Performance::PDH_HQUERY,
    counter: windows::Win32::System::Performance::PDH_HCOUNTER,
}

// The PDH handles are only used from the thread that owns the value.
unsafe impl Send for GpuProcessMemory {}

impl GpuProcessMemory {
    pub fn open() -> Option<GpuProcessMemory> {
        use windows::Win32::System::Performance::{PdhAddEnglishCounterW, PdhCloseQuery, PdhOpenQueryW, PDH_HCOUNTER, PDH_HQUERY};
        unsafe {
            let mut query = PDH_HQUERY::default();
            if PdhOpenQueryW(windows::core::PCWSTR::null(), 0, &mut query) != 0 {
                return None;
            }
            let mut counter = PDH_HCOUNTER::default();
            if PdhAddEnglishCounterW(query, w!("\\GPU Process Memory(*)\\Dedicated Usage"), 0, &mut counter) != 0 {
                PdhCloseQuery(query);
                return None;
            }
            Some(GpuProcessMemory { query, counter })
        }
    }

    /// Dedicated VRAM of `pid` in GB (summed over its adapters), or None if the counter has no data.
    pub fn read(&self, pid: u32) -> Option<f64> {
        use windows::Win32::System::Performance::{
            PdhCollectQueryData, PdhGetFormattedCounterArrayW, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_LARGE, PDH_MORE_DATA,
        };
        unsafe {
            if PdhCollectQueryData(self.query) != 0 {
                return None;
            }
            let (mut size, mut count) = (0u32, 0u32);
            if PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_LARGE, &mut size, &mut count, None) != PDH_MORE_DATA {
                return None;
            }
            // The items are followed by their name strings in the same buffer; keep it 8-byte aligned.
            let mut buf = vec![0u64; (size as usize).div_ceil(8)];
            let items = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
            if PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_LARGE, &mut size, &mut count, Some(items)) != 0 {
                return None;
            }
            // Instance names look like "pid_1234_luid_0x00000000_0x0000D1F3_phys_0".
            let prefix = format!("pid_{pid}_");
            let mut total = 0i64;
            let mut found = false;
            for item in std::slice::from_raw_parts(items, count as usize) {
                let name = item.szName.to_string().unwrap_or_default();
                if name.starts_with(&prefix) && item.FmtValue.CStatus <= 1 {
                    total += item.FmtValue.Anonymous.largeValue;
                    found = true;
                }
            }
            found.then(|| total as f64 / GB)
        }
    }
}

impl Drop for GpuProcessMemory {
    fn drop(&mut self) {
        unsafe {
            windows::Win32::System::Performance::PdhCloseQuery(self.query);
        }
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

    #[test]
    fn slowdowns_that_last_are_named() {
        assert_eq!(slowdown_name(0x1), None, "idle");
        assert_eq!(slowdown_name(0x4), Some("power limit"));
        assert_eq!(slowdown_name(0x4 | 0x20), Some("heat limit"));
        assert_eq!(slowdown_name(0x8 | 0x80), Some("PSU limit"));
        assert_eq!(slowdown_name(0x8), Some("hardware limit"));
        assert_eq!(slowdown_name(0x400), Some("voltage limit"));
        let mut s = Slowdowns::default();
        assert_eq!(s.add(0x8), 0, "seen once: a clock change");
        assert_eq!([0x4; 4].map(|r| s.add(r)), [0; 4]);
        assert_eq!(s.add(0x5), 0x4, "in half of ten readings");
        // The driver trades it for another and back: it stays, and neither comes and goes.
        for i in 0..40 {
            let named = slowdown_name(s.add(if i % 3 == 0 { 0x4 } else { 0x400 }));
            assert_eq!(named, Some("power limit"), "reading {i}");
        }
        assert_eq!([0; 20].map(|r| s.add(r))[10..], [0; 10], "gone once it has not been seen for a while");
    }

    #[test]
    fn the_busiest_core_sets_the_figure() {
        let core = |idle: i64, kernel: i64, user: i64| CoreTimes { idle, kernel, user, ..Default::default() };
        // Kernel time includes idle time: 100 passed on each; idle 90 and 20.
        let (before, now) = ([core(0, 0, 0), core(50, 60, 40)], [core(90, 95, 5), core(70, 100, 100)]);
        assert_eq!(busiest_core(&before, &now).map(f64::round), Some(80.0));
        assert_eq!(busiest_core(&[], &now), None);
        assert_eq!(core_times().len(), std::thread::available_parallelism().unwrap().get().min(64));
    }

    #[test]
    fn the_present_path_beats_loaded_drivers() {
        let loaded = mods(&["dxgi.dll", "d3d12.dll", "opengl32.dll", "vulkan-1.dll", "nvoglv64.dll"]);
        assert_eq!(api_from_stacks(&["game.exe", "dxgi.dll"], &loaded), "Direct3D 12");
        assert_eq!(api_from_stacks(&["game.exe", "opengl32.dll", "nvoglv64.dll", "dxgi.dll"], &loaded), "OpenGL");
        assert_eq!(api_from_stacks(&["game.exe", "vulkan-1.dll", "nvoglv64.dll", "dxgi.dll"], &loaded), "Vulkan");
        // NVIDIA's Vulkan driver presents from its own thread: no vulkan-1.dll in the stack.
        let endfield = mods(&["dxgi.dll", "d3d12.dll", "d3d11.dll", "vulkan-1.dll", "nvoglv64.dll", "sl.interposer.dll"]);
        assert_eq!(api_from_stacks(&["ntdll.dll", "dxgi.dll", "gameoverlayrenderer64.dll", "nvoglv64.dll", "kernel32.dll"], &endfield), "Vulkan");
        let gl = mods(&["dxgi.dll", "opengl32.dll", "nvoglv64.dll"]);
        assert_eq!(api_from_stacks(&["dxgi.dll", "nvoglv64.dll"], &gl), "OpenGL");
    }

    #[test]
    fn frame_gen_is_named_by_its_library() {
        let m = |names: &[&str]| names.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(frame_gen_from_modules(&m(&["d3d12.dll", "nvngx_dlssg.dll", "amd_fidelityfx_dx12.dll"])), None, "two kinds loaded");
        assert_eq!(frame_gen_from_modules(&m(&["nvngx_dlssg.dll", "sl.dlss_g.dll"])), Some("DLSS"));
        assert_eq!(frame_gen_from_modules(&m(&["ffx_fsr3_x64.dll", "ffx_backend_dx12_x64.dll"])), Some("FSR"));
        assert_eq!(frame_gen_from_modules(&m(&["amd_fidelityfx_vk.dll"])), Some("FSR"));
        assert_eq!(frame_gen_from_modules(&m(&["ffx_frameinterpolation_x64.dll"])), Some("FSR"));
        assert_eq!(frame_gen_from_modules(&m(&["libxess_fg.dll", "libxess.dll"])), Some("XeSS"));
        assert_eq!(frame_gen_from_modules(&m(&["libxess.dll", "nvngx_dlss.dll"])), None, "upscalers alone are not frame generation");
    }

    fn mods(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn vulkan_presented_through_dxgi_is_vulkan() {
        // NVIDIA layered present: the game uses Vulkan, frames go out through a DXGI swap chain.
        let m = mods(&["dxgi.dll", "d3d11.dll", "d3d12.dll", "vulkan-1.dll", "nvoglv64.dll"]);
        assert_eq!(api_from_modules(&m, "DXGI"), "Vulkan");
        let amd = mods(&["dxgi.dll", "d3d12.dll", "vulkan-1.dll", "amdvlk64.dll"]);
        assert_eq!(api_from_modules(&amd, "DXGI"), "Vulkan");
    }

    #[test]
    fn direct3d_game_that_only_has_the_vulkan_loader_stays_direct3d() {
        let m = mods(&["dxgi.dll", "d3d11.dll", "vulkan-1.dll", "nvwgf2umx.dll"]);
        assert_eq!(api_from_modules(&m, "DXGI"), "Direct3D 11");
        let m = mods(&["dxgi.dll", "d3d12.dll", "opengl32.dll"]);
        assert_eq!(api_from_modules(&m, "DXGI"), "Direct3D 12");
    }

    #[test]
    fn opengl_and_kernel_paths() {
        let gl = mods(&["dxgi.dll", "d3d11.dll", "opengl32.dll", "nvoglv64.dll"]);
        assert_eq!(api_from_modules(&gl, "DXGI"), "OpenGL");
        assert_eq!(api_from_modules(&mods(&["vulkan-1.dll"]), "kernel"), "Vulkan");
        assert_eq!(api_from_modules(&mods(&["d3d9.dll"]), "D3D9"), "Direct3D 9");
    }
}
