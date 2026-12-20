//! Per-thread CPU accounting, to see which of Kasumi's threads costs what.
//!
//! Every long-lived thread calls [`name_current`]; the name also shows up in profilers (WPA,
//! Superluminal) through `SetThreadDescription`. With the environment variable
//! `KASUMI_THREAD_CPU=1` set (or a file `kasumi-thread-cpu.on` in the temp folder), [`start_logger`] appends one line per thread every 10 s to
//! `kasumi-thread-cpu.log` in the temp folder: the thread's CPU use as a percentage of one core
//! over that interval, split into user and kernel time. Off by default, and costs nothing then
//! beyond the one `SetThreadDescription` call per thread.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, FILETIME};
use windows::Win32::System::Threading::{
    GetCurrentThread, GetCurrentThreadId, GetThreadTimes, OpenThread, SetThreadDescription,
    THREAD_QUERY_LIMITED_INFORMATION,
};
use windows::core::HSTRING;

const INTERVAL: Duration = Duration::from_secs(10);

static THREADS: Mutex<Vec<(u32, &'static str)>> = Mutex::new(Vec::new());

/// Names the calling thread, for profilers and for the CPU log.
pub fn name_current(name: &'static str) {
    unsafe {
        let _ = SetThreadDescription(GetCurrentThread(), &HSTRING::from(name));
        let tid = GetCurrentThreadId();
        let mut t = THREADS.lock().unwrap_or_else(|e| e.into_inner());
        t.retain(|&(id, _)| id != tid);
        t.push((tid, name));
    }
}

fn ticks(ft: FILETIME) -> u64 {
    (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)
}

/// (user, kernel) time in 100 ns units, or None once the thread has ended.
fn times(tid: u32) -> Option<(u64, u64)> {
    unsafe {
        let h = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, tid).ok()?;
        let (mut c, mut e, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        let ok = GetThreadTimes(h, &mut c, &mut e, &mut k, &mut u).is_ok();
        let _ = CloseHandle(h);
        ok.then(|| (ticks(u), ticks(k)))
    }
}

/// Starts the logger if `KASUMI_THREAD_CPU` is set to something other than empty or 0.
pub fn start_logger() {
    // The program relaunches itself elevated, which drops the environment; a marker file survives.
    let marker = std::env::temp_dir().join("kasumi-thread-cpu.on").exists();
    if marker || std::env::var("KASUMI_THREAD_CPU").is_ok_and(|v| !v.is_empty() && v != "0") {
        name_current("render");
        std::thread::spawn(|| {
            name_current("thread-cpu log");
            run();
        });
    }
}

fn run() {
    use std::io::Write as _;
    let path = std::env::temp_dir().join("kasumi-thread-cpu.log");
    let mut last: Vec<(u32, u64, u64)> = Vec::new();
    let mut at = Instant::now();
    loop {
        std::thread::sleep(INTERVAL);
        let wall = at.elapsed().as_secs_f64() * 1e7; // in 100 ns units
        at = Instant::now();
        let threads = THREADS.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let mut total = 0.0;
        let mut lines = String::new();
        let mut now = Vec::new();
        for (tid, name) in threads {
            let Some((u, k)) = times(tid) else { continue };
            let (pu, pk) = last.iter().find(|l| l.0 == tid).map_or((u, k), |l| (l.1, l.2));
            let (du, dk) = (u.saturating_sub(pu) as f64 / wall * 100.0, k.saturating_sub(pk) as f64 / wall * 100.0);
            total += du + dk;
            lines.push_str(&format!("  {name:<16} {:5.2}% (user {du:5.2}, kernel {dk:5.2})\n", du + dk));
            now.push((tid, u, k));
        }
        last = now;
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() % 86_400);
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            let _ = write!(f, "[{:02}:{:02}:{:02} UTC] named threads {total:.2}% of one core\n{lines}", stamp / 3600, stamp / 60 % 60, stamp % 60);
        }
    }
}
