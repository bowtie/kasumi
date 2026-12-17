//! Hardware readouts for the overlay: GPU usage, temperature, power and memory through NVIDIA's NVML
//! (nvml.dll, installed with the driver, loaded at run time), and CPU usage, RAM and the render API of a
//! process through ordinary Windows calls. Nothing here touches the game's memory or code: the API is
//! read from the list of modules the game has loaded.

use std::collections::HashMap;
use std::time::Instant;
use windows::core::{s, w};
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, HMODULE};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::ProcessStatus::{
    EnumProcessModulesEx, GetModuleBaseNameW, GetProcessMemoryInfo, LIST_MODULES_ALL, PROCESS_MEMORY_COUNTERS,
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
}

#[derive(Default, Clone)]
pub struct SystemReadout {
    pub cpu_pct: Option<f64>,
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
            // Newer drivers report the memory the driver and firmware reserve; usable = total - reserved,
            // and "used" then counts only allocations. Older drivers: total and used as reported.
            let mut m2 = NvmlMemoryV2 { version: NVML_MEMORY_V2, ..Default::default() };
            let mut m = NvmlMemory::default();
            if f.memory_v2.is_some_and(|v2| v2(self.device, &mut m2) == NVML_SUCCESS) {
                r.vram_used_gb = Some(m2.used as f64 / GB);
                r.vram_total_gb = Some((m2.total - m2.reserved) as f64 / GB);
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

/// CPU usage (system and one process) and memory. Usage is measured between calls.
pub struct System {
    last_sys: Option<(u64, u64)>, // (idle, kernel + user) in 100 ns
    game: Option<GameHandle>,
    cpus: f64,
}

impl Default for System {
    fn default() -> Self {
        System { last_sys: None, game: None, cpus: std::thread::available_parallelism().map_or(1, |n| n.get()) as f64 }
    }
}

impl System {
    pub fn read(&mut self, game_pid: Option<u32>) -> SystemReadout {
        let mut r = SystemReadout::default();
        unsafe {
            let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
            if GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).is_ok() {
                let (idle, total) = (ft(idle), ft(kernel) + ft(user)); // kernel time includes idle time
                if let Some((pi, pt)) = self.last_sys {
                    if total > pt {
                        r.cpu_pct = Some(100.0 * (1.0 - (idle - pi) as f64 / (total - pt) as f64));
                    }
                }
                self.last_sys = Some((idle, total));
            }

            let mut mem = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
            if GlobalMemoryStatusEx(&mut mem).is_ok() {
                r.ram_total_gb = mem.ullTotalPhys as f64 / GB;
                r.ram_used_gb = (mem.ullTotalPhys - mem.ullAvailPhys) as f64 / GB;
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
                            r.cpu_game_pct = Some(100.0 * (used - u0) as f64 / (elapsed * self.cpus));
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
    cache: HashMap<u32, (Instant, Vec<String>)>,
}

impl ApiDetector {
    /// The render API from the process's loaded modules, given how its frames reach Windows:
    /// `runtime` is "DXGI", "D3D9" or "kernel" (flips with no DirectX runtime event: Vulkan or OpenGL).
    pub fn api(&mut self, pid: u32, runtime: &str) -> String {
        let fresh = self.cache.get(&pid).is_some_and(|(t, _)| t.elapsed().as_secs() < 5);
        if !fresh {
            let mods = loaded_modules(pid).unwrap_or_default();
            self.cache.insert(pid, (Instant::now(), mods));
            self.cache.retain(|_, (t, _)| t.elapsed().as_secs() < 60);
        }
        api_from_modules(&self.cache[&pid].1, runtime).into()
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

#[cfg(test)]
mod tests {
    use super::api_from_modules;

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

/// Lower-case names of a process's loaded modules (reads only the module list).
fn loaded_modules(pid: u32) -> Option<Vec<String>> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, false, pid).ok()?;
        let mut mods = vec![HMODULE::default(); 1024];
        let mut needed = 0u32;
        let ok = EnumProcessModulesEx(
            h,
            mods.as_mut_ptr(),
            (mods.len() * std::mem::size_of::<HMODULE>()) as u32,
            &mut needed,
            LIST_MODULES_ALL,
        )
        .is_ok();
        let mut names = Vec::new();
        if ok {
            let n = (needed as usize / std::mem::size_of::<HMODULE>()).min(mods.len());
            let mut buf = [0u16; 260];
            for &m in &mods[..n] {
                let len = GetModuleBaseNameW(h, Some(m), &mut buf) as usize;
                if len > 0 {
                    names.push(String::from_utf16_lossy(&buf[..len]).to_lowercase());
                }
            }
        }
        let _ = CloseHandle(h);
        ok.then_some(names)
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
