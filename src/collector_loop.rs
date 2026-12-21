//! Collector loop for the overlay. It runs the event tracing (see `crate::collector`) and gives the
//! statistics of the current game to a callback, 30 times a second, one record per line (the game is the
//! last window in front that looked like a game; see `is_game`). A record is `key=value` fields joined
//! with U+001F; the overlay draws the fields.
//!
//! Fields: name, pid, status (only when there is nothing to show), mode, mode_ok (1 if the game is not
//! composed by DWM), fps, real, ratio, shown, p99, gpu_pct, gpu_ms, cpu_ms, limiter, verdict, lat,
//! fg (1 while the game is in focus or still showing: at least 1/16
//! of its window not covered by other windows), mon (where the overlay goes on the game window's
//! monitor, l,t,r,b: the whole monitor for a fullscreen or borderless game, else its work area),
//! api, ms (average displayed frame time), low1 / low01 (1% / 0.1% low fps), ft_sd (standard
//! deviation of the displayed frame times, ms: frame pacing), t_sim / t_submit / t_present (CPU
//! simulation, render submit and present spans of a frame, ms; Reflex games only), to_screen (present
//! start to on screen, ms), cap (the fps a limiter holds the game to, when known), and hardware fields
//! gpu_util, gpu_temp, gpu_power, vram_used, vram_total, vram_game, cpu_pct, cpu_game, ram_used,
//! ram_total, ram_game (GB, %, degrees C, W; sent even while waiting for a game). The frame times,
//! present gaps and latency series travel beside the line as typed [`Frames`] samples.
//!
//! Tracing runs in the overlay process on a background thread; it runs as administrator.

use crate::collector::{foreground_pid, process_name, Collector, Stats};
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SEP: char = '\u{1f}';
const TICKS_PER_MS: f64 = 10_000.0;

/// Frame samples for the overlay's graphs, sent beside each record: absolute timestamps (100 ns
/// system-clock units) and the value at that time.
#[derive(Default, Clone)]
pub struct Frames {
    pub ft: Vec<(i64, f32)>,        // displayed (or present) frame end time, frame time ms
    pub fp: Vec<(i64, f32)>,        // present end time, present-to-present ms
    pub fl: [Vec<(i64, f32)>; 5],   // latency series: sim, submit, scan, cpu, gpu (absolute time, ms)
    pub reset: bool,                // game changed or status line: drop history
}

impl Frames {
    /// Adds another tick's samples; a reset drops samples accumulated before it.
    pub fn extend(&mut self, other: Frames) {
        if other.reset {
            self.ft.clear();
            self.fp.clear();
            self.fl.iter_mut().for_each(Vec::clear);
            self.reset = true;
        }
        self.ft.extend(other.ft);
        self.fp.extend(other.fp);
        for (a, b) in self.fl.iter_mut().zip(other.fl) {
            a.extend(b);
        }
    }
}

/// The newest timestamp sent of each frame series; only samples newer than these go out.
struct FrameCursors {
    game: String,
    ft: i64,
    fp: i64,
    fl: [i64; 5],
}

impl Default for FrameCursors {
    fn default() -> Self {
        FrameCursors { game: String::new(), ft: i64::MIN, fp: i64::MIN, fl: [i64::MIN; 5] }
    }
}

impl FrameCursors {
    fn reset(&mut self) {
        self.ft = i64::MIN;
        self.fp = i64::MIN;
        self.fl = [i64::MIN; 5];
    }
}

/// Where frame statistics come from: event tracing in this process.
struct Source(Collector);

impl Source {
    fn stats(&mut self, pid: u32, detail: bool) -> Result<Option<Stats>, String> {
        Ok(self.0.stats(pid, detail))
    }
}

/// The hardware readers, moved to their own thread: they hold raw handles that are only ever used from
/// that one thread after the move.
struct HwWorker {
    nvml: Option<crate::hw::Nvml>,
    gpu_mem: Option<crate::hw::GpuProcessMemory>,
    system: crate::hw::System,
}
unsafe impl Send for HwWorker {}

/// Stops the hardware thread when the collector loop ends, by whatever way.
struct HwStop(Arc<AtomicBool>);
impl Drop for HwStop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Starts event tracing and calls `on_line` with one record per tick until `stop` is set or `on_line`
/// returns false. Returns an error when tracing cannot start.
pub fn run(stop: &AtomicBool, on_line: &mut dyn FnMut(&str, Frames) -> bool) -> Result<(), String> {
    crate::collector::startup_log("collector", "process started");
    let mut source = {
        let (c, warning) = Collector::start("Kasumi")?;
        if let Some(w) = warning {
            eprintln!("[collector] {w}");
        }
        Source(c)
    };
    // The game being shown and when it last made frames. The overlay sticks to it while other windows
    // (Snipping Tool, a browser, the terminal) are in front, and only switches to another game.
    let mut game: Option<(u32, Instant)> = None;
    crate::collector::startup_log("collector", "opening NVML");
    let nvml = crate::hw::Nvml::open();
    crate::collector::startup_log("collector", "NVML ready");
    if nvml.is_none() {
        eprintln!("[collector] NVML (nvml.dll) not available: no GPU usage, temperature, power or VRAM");
    }
    let gpu_mem = crate::hw::GpuProcessMemory::open();
    crate::collector::startup_log("collector", "GPU memory counters ready");
    let mut first_record = true;
    let system = crate::hw::System::default();
    let mut apis = crate::hw::ApiDetector::default();
    // Hardware is read on its own thread twice a second (the GPU counters and NVML can take tens of
    // ms): this loop only picks up the latest fields and says which game to look at.
    let hw_fields = Arc::new(Mutex::new(String::new()));
    let hw_pid = Arc::new(AtomicU32::new(0));
    let hw_stop = HwStop(Arc::new(AtomicBool::new(false)));
    {
        let (fields, pid_cell, stop_flag) = (hw_fields.clone(), hw_pid.clone(), hw_stop.0.clone());
        let worker = HwWorker { nvml, gpu_mem, system };
        std::thread::spawn(move || {
            crate::thread_cpu::name_current("hardware");
            let mut worker = worker; // the whole struct moves, not its fields one by one
            while !stop_flag.load(Ordering::Relaxed) {
                let game_pid = Some(pid_cell.load(Ordering::Relaxed)).filter(|&p| p != 0);
                // The game's own VRAM comes from Windows' GPU counters; NVML's per-process list is
                // only asked when they have nothing.
                let game_vram = game_pid.zip(worker.gpu_mem.as_ref()).and_then(|(pid, pm)| pm.read(pid));
                let mut gpu = worker.nvml.as_ref().map(|n| n.read(if game_vram.is_some() { None } else { game_pid }));
                if let (Some(g), Some(v)) = (gpu.as_mut(), game_vram) {
                    g.vram_game_gb = Some(v);
                }
                let text = hw_record(gpu, worker.system.read(game_pid));
                *fields.lock().unwrap_or_else(|e| e.into_inner()) = text;
                std::thread::sleep(HW_INTERVAL);
            }
        });
    }
    // The game picked in the settings window, if any: then only it is followed. Read once a second.
    let mut pinned = String::new();
    let mut pinned_at: Option<Instant> = None;
    let mut pinned_stamp: Option<(std::time::SystemTime, u64)> = None;
    let mut scanned_at: Option<Instant> = None;
    // The foreground process last probed for being a game: its pid, when, and the result.
    let mut probed: Option<(u32, Instant, bool)> = None;
    // When detailed stats (stacks, threads, API detection) were last asked for and for which pid.
    let mut detail_at: Option<(u32, Instant)> = None;
    // API and frame generation as last detected for a pid.
    let mut detected: Option<Detected> = None;
    let mut cursors = FrameCursors::default();
    // The game's window (handle, area, whether it is in front), looked up a few times a second: each
    // lookup walks every window on the desktop.
    let mut win_info: Option<(Instant, u32, WindowInfo)> = None;
    // The last game window handle and the last time we walked every window for it.
    let mut win_hint: Option<(u32, Option<isize>, Instant)> = None;
    loop {
        std::thread::sleep(Duration::from_millis(33));
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        if pinned_at.is_none_or(|t| t.elapsed() >= SCAN_INTERVAL) {
            pinned_at = Some(Instant::now());
            if let Some(cfg) = crate::config::Config::load_if_changed(&mut pinned_stamp) {
                pinned = cfg.pinned_game;
            }
        }
        let allowed = |pid: u32| pinned.is_empty() || process_name(pid).is_some_and(|n| n.eq_ignore_ascii_case(&pinned));
        if game.is_some_and(|(pid, _)| !allowed(pid)) {
            game = None;
            detail_at = None;
        }
        let fg = foreground_pid();
        let fg_is_game = if fg != game.map_or(0, |(pid, _)| pid) && allowed(fg) {
            let stale = probed.as_ref().is_none_or(|(p, t, _)| *p != fg || t.elapsed() >= SCAN_INTERVAL);
            if stale {
                let result = is_game(fg, source.stats(fg, false)?.as_ref());
                probed = Some((fg, Instant::now(), result));
                result
            } else {
                probed.as_ref().is_some_and(|(_, _, result)| *result)
            }
        } else {
            false
        };
        if fg_is_game {
            game = Some((fg, Instant::now()));
            detail_at = None;
        }
        // No game yet: also look for one that is on screen without focus (on another monitor, or
        // running when the overlay started), once a second.
        if game.is_none() && scanned_at.is_none_or(|t| t.elapsed() >= SCAN_INTERVAL) {
            scanned_at = Some(Instant::now());
            for pid in crate::collector::visible_window_pids() {
                if pid != fg && allowed(pid) && crate::collector::window_in_front(pid) && is_unfocused_game(pid, source.stats(pid, false)?.as_ref()) {
                    game = Some((pid, Instant::now()));
                    detail_at = None;
                    break;
                }
            }
        }
        let mut frames = Frames::default();
        let mut line = match game {
            Some((pid, last_frames)) => {
                let detail = detail_at.is_none_or(|(p, t)| p != pid || t.elapsed() >= SCAN_INTERVAL);
                let stats = source.stats(pid, detail)?;
                if detail && stats.as_ref().is_some_and(|s| s.presented_fps > 0) {
                    detail_at = Some((pid, Instant::now()));
                }
                if stats.as_ref().is_some_and(|s| s.presented_fps > 0) {
                    game = Some((pid, Instant::now()));
                    record(pid, pid == fg, stats, &mut apis, &mut detected, detail, &mut cursors, &mut frames)
                } else if last_frames.elapsed() > GAME_TIMEOUT {
                    game = None;
                    detail_at = None;
                    cursors.reset();
                    frames.reset = true;
                    waiting()
                } else {
                    record(pid, pid == fg, stats, &mut apis, &mut detected, detail, &mut cursors, &mut frames)
                }
            }
            None => {
                cursors.reset();
                frames.reset = true;
                waiting()
            }
        };
        let window = game.map(|(pid, _)| {
            if win_info.as_ref().is_none_or(|(at, p, _)| *p != pid || at.elapsed() >= WINDOW_INTERVAL) {
                let now = Instant::now();
                let (hint, walk) = match win_hint {
                    Some((p, handle, at)) if p == pid && now.duration_since(at) < Duration::from_secs(2) => {
                        (handle.map(|h| windows::Win32::Foundation::HWND(h as *mut core::ffi::c_void)), false)
                    }
                    _ => (None, true),
                };
                let (handle, area, in_front) = crate::collector::game_window_info_for(pid, hint);
                if walk || hint.is_none() || win_hint.is_none_or(|(p, h, _)| p != pid || h != handle) {
                    win_hint = Some((pid, handle, now));
                }
                let info = WindowInfo { handle, area, in_front };
                win_info = Some((now, pid, info));
            }
            win_info.as_ref().map(|w| w.2).unwrap_or_default()
        });
        if let Some((l, t, r, b)) = window.and_then(|w| w.area) {
            line += &format!("{SEP}mon={l},{t},{r},{b}");
        }
        hw_pid.store(game.map_or(0, |(pid, _)| pid), Ordering::Relaxed);
        crate::thread_cpu::FOLLOWED_PID.store(game.map_or(0, |(pid, _)| pid), Ordering::Relaxed);
        line += &hw_fields.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(win) = window.and_then(|w| w.handle) {
            line.push(SEP);
            line += &format!("gwin={win}");
        }
        if game.is_some_and(|(pid, _)| pid == fg) || window.is_some_and(|w| w.in_front) {
            line.push(SEP);
            line += "fg=1";
        }
        if first_record {
            first_record = false;
            crate::collector::startup_log("collector", "first record sent");
        }
        if !on_line(&line, frames) {
            return Ok(());
        }
    }
}

/// What the collector knows about the game's window, refreshed every `WINDOW_INTERVAL`.
#[derive(Clone, Copy, Default)]
struct WindowInfo {
    handle: Option<isize>,
    area: Option<(i32, i32, i32, i32)>,
    in_front: bool,
}

/// How often the game's window is looked up again.
const WINDOW_INTERVAL: Duration = Duration::from_millis(150);

/// A game stops being shown after this long without frames (closed, or stuck on a loading screen).
const GAME_TIMEOUT: Duration = Duration::from_secs(5);

/// How often to look for a game that is on screen but not focused, while none is shown.
const SCAN_INTERVAL: Duration = Duration::from_secs(1);

/// Processes that render with the GPU but are not games.
const NOT_GAMES: &[&str] = &[
    "chrome", "msedge", "firefox", "opera", "brave", "vivaldi", "explorer", "dwm", "snippingtool",
    "screenclippinghost", "shellexperiencehost", "startmenuexperiencehost", "searchhost", "textinputhost",
    "applicationframehost", "windowsterminal", "code", "discord", "steamwebhelper", "obs64", "overlay", "kasumi",
    "collector", "frametest",
];

/// Whether a process looks like a game: it sends Reflex markers, or it presents at least 30 fps
/// through a direct flip mode (desktop apps are almost always composed by DWM), and it is not a
/// known non-game.
fn is_game(pid: u32, stats: Option<&Stats>) -> bool {
    let Some(st) = stats else { return false };
    let name = process_name(pid).unwrap_or_default().to_lowercase();
    let name = strip_exe(&name);
    if NOT_GAMES.contains(&name) {
        return false;
    }
    let direct_flip = st
        .modes
        .first()
        .is_some_and(|(m, _)| matches!(m.as_str(), "independent flip" | "MPO flip" | "fullscreen flip"));
    st.real_fps.is_some() || (direct_flip && st.presented_fps >= 30)
}

/// `is_game` for a window without focus. Windows composes an unfocused game through DWM, so no direct
/// flip mode shows; a window covering its monitor at 30 fps or more counts instead.
fn is_unfocused_game(pid: u32, stats: Option<&Stats>) -> bool {
    if is_game(pid, stats) {
        return true;
    }
    if !stats.is_some_and(|s| s.presented_fps >= 30) {
        return false;
    }
    let name = process_name(pid).unwrap_or_default().to_lowercase();
    let name = strip_exe(&name);
    !NOT_GAMES.contains(&name) && crate::collector::covers_monitor(pid)
}

fn waiting() -> String {
    format!("name=Kasumi{SEP}status=waiting for a game")
}

/// Logs how frame generation was named, once per game and answer, so a wrong name can be traced
/// (%ProgramData%\Kasumi\framegen.log).
fn fg_log(game: &str, pid: u32, kind: Option<&str>, how: &str) {
    use std::sync::Mutex;
    static LAST: Mutex<String> = Mutex::new(String::new());
    let line = format!("{game} (pid {pid}): frame generation {} ({how})", kind.unwrap_or("unnamed"));
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if *last != line {
        crate::collector::startup_log("framegen", &line);
        // Also kept in a file: the overlay runs without a console.
        let dir = std::path::PathBuf::from(std::env::var_os("ProgramData").unwrap_or_else(|| "C:\\ProgramData".into())).join("Kasumi");
        let _ = std::fs::create_dir_all(&dir);
        // Past 1 MB the old log is replaced by a fresh one, keeping the last as framegen.old.log.
        if std::fs::metadata(dir.join("framegen.log")).is_ok_and(|m| m.len() > 1_000_000) {
            let _ = std::fs::rename(dir.join("framegen.log"), dir.join("framegen.old.log"));
        }
        if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("framegen.log")) {
            use std::io::Write;
            let _ = writeln!(file, "{line}");
        }
        *last = line;
    }
}

/// API and frame generation as last detected for a game process.
struct Detected {
    pid: u32,
    api: String,
    fg_kind: Option<&'static str>,
    how: String,
}

/// One record for the overlay (frame data of the game).
/// `focused`: the game is the foreground window.
fn record(pid: u32, focused: bool, stats: Option<Stats>, apis: &mut crate::hw::ApiDetector, detected: &mut Option<Detected>, detail: bool, cursors: &mut FrameCursors, frames: &mut Frames) -> String {
    let name = process_name(pid).unwrap_or_else(|| format!("pid {pid}"));
    let name = strip_exe(&name).replace(SEP, " ");
    if cursors.game != name {
        cursors.reset();
        cursors.game = name.clone();
        frames.reset = true;
    }
    let mut r = format!("name={name}{SEP}pid={pid}");
    let mut field = |k: &str, v: String| {
        let _ = write!(r, "{SEP}{k}={v}");
    };
    let Some(st) = stats.filter(|s| s.presented_fps > 0) else {
        cursors.reset();
        frames.reset = true;
        field("status", "no frames yet".into());
        return r;
    };
    let (mode, ok) = match st.modes.first().map_or("unknown", |(m, _)| m.as_str()) {
        "independent flip" => ("Independent flip", true),
        "MPO flip" => ("MPO flip", true),
        "fullscreen flip" => ("Fullscreen flip", true),
        m if m.starts_with("composed copy") => ("Composed copy", false),
        m if m.starts_with("composed") => ("Composed (DWM)", false),
        _ => ("Unknown", true),
    };
    if detail {
        let api = apis.api(pid, &st.runtime, &st.present_stacks, &st.images);
        let (kind, how) = if st.frame_gen_ratio().is_some() {
            let (kind, how) = apis.frame_gen(pid, &st.present_threads, &st.present_stacks);
            (kind, how)
        } else {
            (None, String::new())
        };
        *detected = Some(Detected { pid, api, fg_kind: kind, how });
    }
    let cached = detected.as_ref().filter(|d| d.pid == pid);
    let api = cached.map(|d| d.api.as_str()).unwrap_or("");
    field("api", api.to_string());
    field("mode", mode.into());
    field("mode_ok", (ok as u8).to_string());
    field("fps", st.presented_fps.to_string());
    if let (Some(real), Some(ratio)) = (st.real_fps, st.frame_gen_ratio()) {
        field("real", real.to_string());
        field("ratio", format!("{ratio:.2}"));
        let kind = cached.and_then(|d| d.fg_kind);
        if let Some(kind) = kind {
            field("fg_kind", kind.into());
        }
        if detail && ratio > 1.05 {
            fg_log(&name, pid, kind, &format!("{}; render API {api}", cached.map(|d| d.how.as_str()).unwrap_or("")));
        }
    }
    // Frames on screen are tracked for direct flips only. A game that DWM composes (windowed, or
    // fullscreen without focus) shows none; its presented frames stand in.
    if st.displayed_fps > 0 {
        field("shown", st.displayed_fps.to_string());
        field("ms", format!("{:.3}", st.display_avg_ms));
        field("p99", format!("{:.1}", st.display_p99_ms));
    } else {
        field("ms", format!("{:.3}", st.present_avg_ms));
        field("p99", format!("{:.1}", st.present_p99_ms));
    }
    if let (Some(l1), Some(l01)) = (st.low1_fps, st.low01_fps) {
        field("low1", format!("{l1:.2}"));
        field("low01", format!("{l01:.2}"));
    }
    field("gpu_pct", format!("{:.0}", st.gpu_busy_pct));
    field("gpu_ms", format!("{:.2}", st.gpu_ms));
    if let Some(c) = &st.cpu {
        field("cpu_ms", format!("{:.2}", c.ms));
        field("limiter", c.limiter.clone());
    }
    if let Some(v) = st.verdict() {
        field("verdict", v.into());
    }
    for (k, v) in [("fs_sim", st.fast.sim), ("fs_submit", st.fast.submit), ("fs_cpu", st.fast.cpu), ("fs_gpu", st.fast.gpu), ("fs_total", st.fast.total)] {
        if let Some(v) = v {
            field(k, format!("{v:.3}"));
        }
    }
    if let Some(b) = st.bound() {
        field("bound", b.into());
    }
    if let Some(cap) = st.cap_fps() {
        field("cap", format!("{cap:.0}"));
    }
    field("pms", format!("{:.3}", st.present_avg_ms));
    if st.displayed_fps > 0 {
        field("dms", format!("{:.3}", st.display_avg_ms));
    }
    // Figures built on when frames reach the screen (animation error, dropped frames, scanout) only
    // while the game has focus: without it Windows handles its frames differently and screen times go
    // missing, so shown frames read as dropped and the other figures are off.
    if let Some(a) = st.anim_error_ms.filter(|_| focused) {
        field("anim", format!("{a:.2}"));
    }
    if focused {
        field("dropped", st.dropped.to_string());
    }
    if let Some(i) = st.idle_ms {
        field("idle", format!("{i:.3}"));
    }
    if let Some(l) = st.latency_ms {
        field("lat", format!("{l:.2}"));
    }
    // Latency breakdown: the CPU spans of a frame (Reflex games only), then present -> on screen.
    if let Some(c) = st.cpu.as_ref().filter(|_| st.real_fps.is_some()) {
        field("t_sim", format!("{:.2}", c.sim));
        field("t_submit", format!("{:.2}", c.submit));
        field("t_present", format!("{:.2}", c.present));
    }
    if let Some(t) = st.to_screen_ms.filter(|_| focused) {
        field("to_screen", format!("{t:.2}"));
    }
    if let Some(a) = st.input_age_ms {
        field("input_age", format!("{a:.2}"));
    }
    field("ft_sd", format!("{:.3}", st.display_stddev_ms));
    // The frame graph plots present-to-present times when there are any, else displayed frame times;
    // send the chosen series with the same rounded arithmetic the old text record went through.
    if st.present_gaps_ms.is_empty() {
        let mut t = st.frame_times_t0 as f64;
        for &raw in &st.frame_times_ms {
            let ms = round3(raw);
            t += ms as f64 * TICKS_PER_MS;
            let end = t as i64;
            if end > cursors.ft {
                cursors.ft = end;
                frames.ft.push((end, ms));
            }
        }
    } else {
        let mut t = st.present_t0 as f64;
        for &raw in &st.present_gaps_ms {
            let ms = round3(raw);
            t += ms as f64 * TICKS_PER_MS;
            let end = t as i64;
            if end > cursors.fp {
                cursors.fp = end;
                frames.fp.push((end, ms));
            }
        }
    }
    // Per-frame stage times for the latency graph: absolute timestamps and the value.
    let t0 = st.frame_pts.sim.iter().chain(&st.frame_pts.submit).chain(&st.frame_pts.scanout).chain(&st.frame_pts.cpu).chain(&st.frame_pts.gpu).map(|p| p.0).min().unwrap_or(0);
    for (i, pts) in [&st.frame_pts.sim, &st.frame_pts.submit, &st.frame_pts.scanout, &st.frame_pts.cpu, &st.frame_pts.gpu].into_iter().enumerate() {
        if i == 2 && !focused {
            continue;
        }
        for &(t, ms) in pts {
            let dt = round1((t - t0) as f64 / TICKS_PER_MS);
            let abs = t0 + (dt * TICKS_PER_MS) as i64;
            let ms = round3(ms);
            if abs > cursors.fl[i] {
                cursors.fl[i] = abs;
                frames.fl[i].push((abs, ms));
            }
        }
    }
    r
}

/// Rounds like the old text record's `{:.3}` / `{:.1}` formatting, so timestamps stay the same.
fn round3(v: f64) -> f32 {
    ((v * 1000.0).round() / 1000.0) as f32
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

const HW_INTERVAL: Duration = Duration::from_millis(500);

/// Hardware fields, each starting with the separator, to append to a record.
fn hw_record(gpu: Option<crate::hw::GpuReadout>, sys: crate::hw::SystemReadout) -> String {
    let mut r = String::new();
    let mut field = |k: &str, v: String| {
        let _ = write!(r, "{SEP}{k}={v}");
    };
    if let Some(g) = gpu {
        if let Some(v) = g.usage_pct {
            field("gpu_util", v.to_string());
        }
        if let Some(v) = g.temp_c {
            field("gpu_temp", v.to_string());
        }
        if let Some(v) = g.power_w {
            field("gpu_power", format!("{v:.0}"));
        }
        if let (Some(used), Some(total)) = (g.vram_used_gb, g.vram_total_gb) {
            field("vram_used", format!("{used:.1}"));
            field("vram_total", format!("{total:.1}"));
        }
        if let Some(v) = g.vram_game_gb {
            field("vram_game", format!("{v:.1}"));
        }
    }
    if let Some(v) = sys.cpu_pct {
        field("cpu_pct", format!("{v:.0}"));
    }
    if let Some(v) = sys.cpu_game_pct {
        field("cpu_game", format!("{v:.0}"));
    }
    if sys.ram_total_gb > 0.0 {
        field("ram_used", format!("{:.1}", sys.ram_used_gb));
        field("ram_total", format!("{:.1}", sys.ram_total_gb));
    }
    if let Some(v) = sys.ram_game_gb {
        field("ram_game", format!("{v:.1}"));
    }
    r
}

/// The file name without a trailing ".exe", whatever its case.
fn strip_exe(name: &str) -> &str {
    match name.len().checked_sub(4).and_then(|at| name.get(at..)) {
        Some(tail) if tail.eq_ignore_ascii_case(".exe") => &name[..name.len() - 4],
        _ => name,
    }
}
