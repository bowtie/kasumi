//! Collector loop for the overlay. It runs the event tracing (see `crate::collector`) and gives the
//! statistics of the current game to a callback, 30 times a second, one record per line (the game is the
//! last window in front that looked like a game; see `is_game`). A record is `key=value` fields joined
//! with U+001F; the overlay draws the fields.
//!
//! Fields: name, pid, status (only when there is nothing to show), mode, mode_ok (1 if the game is not
//! composed by DWM), fps, real, ratio, fg_kind (whose frame generation), gpu_ms, cpu_ms, verdict,
//! lost (1 while Windows drops tracing events, so the frame figures are incomplete), lat, fg (1 while the game is in focus or still showing: at least 1/16 of its window not
//! covered by other windows), gwin (its window handle), mon (where the overlay goes on the game window's
//! monitor, l,t,r,b: the whole monitor for a fullscreen or borderless game, else its work area),
//! api, ms (average displayed frame time), pms (average time between presents), anim (animation
//! error, ms), dropped (frames a second), pc_lat (input to screen), t_sim / t_submit / t_present (CPU
//! simulation, render submit and present spans of a frame, ms; Reflex games only), gpu_lat (Present()
//! call to GPU work complete, ms; not for kernel-only presents), to_screen (present start to on
//! screen, ms), cap (the fps a limiter holds the game to, when known), and hardware fields
//! gpu_name (the card the game runs on), gpu_util, gpu_temp, gpu_power, vram_used, vram_total, vram_game, gpu_limit (what holds
//! the GPU's clocks back), cpu_pct, cpu_core (the busiest core), cpu_game, vrr (its name, or off, where the display can), ram_used,
//! ram_total, ram_game (GB, %, degrees C, W; sent even while waiting for a game). The frame times,
//! present gaps and latency series travel beside the line as typed [`Frames`] samples.
//!
//! Tracing runs in the overlay process on a background thread; it runs as administrator.

use crate::collector::{Collector, Stats};
use crate::process::{foreground_pid, process_name};
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SEP: char = '\u{1f}';

/// Frame samples for the overlay's graphs, sent beside each record: absolute timestamps (100 ns
/// system-clock units) and the value at that time.
#[derive(Default, Clone)]
pub struct Frames {
    pub ft: Vec<(i64, f32)>,        // displayed (or present) frame end time, frame time ms
    pub fp: Vec<(i64, f32)>,        // frame end time, ms since the one before (see `Source`)
    pub source: Source,             // what the times in `fp` are
    pub since: Option<i64>,         // when frame generation last went on or off, as far as noticed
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
        // One kind of times at a time.
        if other.source != self.source {
            self.fp.clear();
            self.source = other.source;
        }
        self.since = other.since;
        self.ft.extend(other.ft);
        self.fp.extend(other.fp);
        for (a, b) in self.fl.iter_mut().zip(other.fl) {
            a.extend(b);
        }
    }
}

/// What the frame times are measured between.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub enum Source {
    /// Present calls, as Special K and RTSS do.
    #[default]
    Present,
    /// Frames reaching the screen, while frame generation runs: it presents in pairs, a generated frame
    /// right after a real one, and spaces them out only on the way to the screen.
    Screen,
    /// Times to draw but not to judge by: events were lost, or frame generation runs and the screen times
    /// are incomplete.
    Unsteady,
    /// The same while the game is in the background, or has only just come back: the statistics wait for it.
    Away,
}

/// How long after the game gets focus, or events were lost, the frame times are unsteady: the statistics
/// look a second back.
const SETTLE: Duration = Duration::from_millis(1200);

/// Which frame times to send: `frame_gen` with screen times known for enough frames (`shown`) wants those.
/// `settled`: focused, and nothing lost, for a while.
fn source_of(frame_gen: bool, shown: bool, focused: bool, settled: bool, lost: bool) -> Source {
    match (frame_gen, shown && focused && settled) {
        (true, _) if !focused => Source::Away,
        _ if lost => Source::Unsteady,
        (false, _) => Source::Present,
        (true, true) => Source::Screen,
        (true, false) if !settled => Source::Away,
        (true, false) => Source::Unsteady,
    }
}

/// The newest timestamp sent of each frame series; only samples newer than these go out.
struct FrameCursors {
    game: String,
    /// What sets the frame rate, and the cap that goes with it, held steady for the reader.
    verdict: Steady<Option<&'static str>>,
    cap: Steady<Option<f64>>,
    /// When the game last lacked focus or events were lost.
    unsteady: Option<Instant>,
    /// Whether frame generation runs, and since when.
    frame_gen: (bool, Option<i64>),
    /// The last record with frames, its process and when it was made, to hold on to while the game halts.
    last: Option<(u32, String, Instant)>,
    ft: i64,
    fp: i64,
    fl: [i64; 5],
}

impl Default for FrameCursors {
    fn default() -> Self {
        FrameCursors { game: String::new(), verdict: Steady::default(), cap: Steady::default(), unsteady: None, frame_gen: (false, None), last: None, ft: i64::MIN, fp: i64::MIN, fl: [i64::MIN; 5] }
    }
}

impl FrameCursors {
    /// Whether frame generation runs, from what the newest frames say (`seen`, see `Stats::generating`). Games switch
    /// it off in the background and take a moment to start it again, which is no change: it only goes off while
    /// `settled`. With events `lost`, markers may be missing.
    fn frame_gen(&mut self, seen: Option<(bool, i64)>, settled: bool, lost: bool) -> bool {
        if let Some((on, since)) = seen
            && on != self.frame_gen.0
            && if on { !lost } else { settled }
        {
            self.frame_gen = (on, Some(since));
        }
        self.frame_gen.0
    }

    /// What sets the frame rate as shown, and the cap, from what the last second says. The cap follows only while
    /// that second agrees with what is shown.
    fn verdict(&mut self, verdict: Option<&'static str>, cap: Option<f64>, now: Instant) -> (Option<&'static str>, Option<f64>) {
        let before = self.verdict.shown;
        let shown = self.verdict.see(verdict, now);
        // Another limit has its own cap, and a cap shows as soon as its rate is known.
        if before != Some(shown) || self.cap.shown == Some(None) {
            self.cap = Steady::default();
        }
        if verdict == shown {
            self.cap.see(cap, now);
        }
        (shown, self.cap.shown.flatten())
    }

    fn reset(&mut self) {
        self.verdict = Steady::default();
        self.cap = Steady::default();
        self.frame_gen = (false, None);
        self.last = None;
        self.ft = i64::MIN;
        self.fp = i64::MIN;
        self.fl = [i64::MIN; 5];
    }
}

/// How far back `Steady` looks, and the share of that time another answer needs to take over.
const STEADY_SPAN: Duration = Duration::from_secs(5);
const STEADY_SHARE: f32 = 0.8;

/// An answer that is worked out afresh every tick, held steady. A game near the line between two answers gives now
/// one, now the other, which on screen only flickers: another answer shows once it was the one most of the time.
struct Steady<T> {
    shown: Option<T>,
    recent: std::collections::VecDeque<(Instant, T)>,
}

impl<T> Default for Steady<T> {
    fn default() -> Self {
        Steady { shown: None, recent: Default::default() }
    }
}

impl<T: Copy + PartialEq> Steady<T> {
    /// Takes in the answer of this tick and returns the one to show. The first one shows at once.
    fn see(&mut self, answer: T, now: Instant) -> T {
        while self.recent.front().is_some_and(|r| now.duration_since(r.0) > STEADY_SPAN) {
            self.recent.pop_front();
        }
        self.recent.push_back((now, answer));
        let shown = *self.shown.get_or_insert(answer);
        if answer == shown {
            return shown;
        }
        // After a pause there is little to go by yet.
        let known = self.recent.front().is_some_and(|r| now.duration_since(r.0) >= STEADY_SPAN.mul_f32(STEADY_SHARE));
        let share = self.recent.iter().filter(|r| r.1 == answer).count() as f32 / self.recent.len() as f32;
        if known && share >= STEADY_SHARE {
            self.shown = Some(answer);
            return answer;
        }
        shown
    }
}

/// The hardware readers, moved to their own thread: they hold raw handles that are only ever used from
/// that one thread after the move.
struct HwWorker {
    nvml: Option<crate::hw::Nvml>,
    /// When NVML was last found gone or tried again, until it is back.
    nvml_lost: Option<Instant>,
    windows_gpu: Option<crate::gpu::WindowsGpu>,
    system: crate::hw::System,
    slowdowns: crate::hw::Slowdowns,
    vrr: Option<crate::vrr::Vrr>,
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
    let (collector, warning) = Collector::start("Kasumi")?;
    if let Some(w) = warning {
        eprintln!("[collector] {w}");
    }
    // The game being shown and when it last made frames. The overlay sticks to it while other windows
    // (Snipping Tool, a browser, the terminal) are in front, and only switches to another game.
    let mut game: Option<(u32, Instant)> = None;
    crate::collector::startup_log("collector", "opening NVML");
    let nvml = crate::hw::Nvml::open();
    crate::collector::startup_log("collector", "NVML ready");
    if nvml.is_none() {
        eprintln!("[collector] NVML (nvml.dll) not available: the GPU's usage, temperature and VRAM come from Windows, no power");
    }
    let windows_gpu = crate::gpu::WindowsGpu::open(nvml.is_none());
    crate::collector::startup_log("collector", "GPU counters ready");
    let mut first_record = true;
    let system = crate::hw::System::default();
    let mut apis = crate::hw::ApiDetector::default();
    // Hardware is read on its own thread twice a second (the GPU counters and NVML can take tens of
    // ms): this loop only picks up the latest fields and says which game to look at.
    let hw_fields = Arc::new(Mutex::new(String::new()));
    let hw_pid = Arc::new(AtomicU32::new(0));
    let hw_window = Arc::new(AtomicIsize::new(0));
    let hw_stop = HwStop(Arc::new(AtomicBool::new(false)));
    {
        let (fields, pid_cell, stop_flag) = (hw_fields.clone(), hw_pid.clone(), hw_stop.0.clone());
        let worker = HwWorker { nvml, nvml_lost: None, windows_gpu, system, slowdowns: Default::default(), vrr: crate::vrr::Vrr::open() };
        let window_cell = hw_window.clone();
        std::thread::spawn(move || {
            crate::thread_cpu::name_current("hardware");
            let mut worker = worker; // the whole struct moves, not its fields one by one
            while !stop_flag.load(Ordering::Relaxed) {
                let game_pid = Some(pid_cell.load(Ordering::Relaxed)).filter(|&p| p != 0);
                // The driver restarted or was updated: Windows' counters stand in until NVML answers again.
                if worker.nvml_lost.is_some_and(|t| t.elapsed() >= NVML_RETRY) {
                    worker.nvml = crate::hw::Nvml::open().filter(|n| n.read(None, None).is_ok());
                    worker.nvml_lost = worker.nvml.is_none().then(Instant::now);
                    if worker.nvml.is_some() {
                        worker.windows_gpu = crate::gpu::WindowsGpu::open(false);
                    }
                }
                // The game's own VRAM comes from Windows' GPU counters; NVML's per-process list is
                // only asked when they have nothing.
                let from_windows = worker.windows_gpu.as_mut().map(|w| w.read(game_pid));
                let game_vram = from_windows.as_ref().and_then(|g| g.vram_game_gb);
                let card = from_windows.as_ref().and_then(|g| g.card);
                let card_name = from_windows.as_ref().and_then(|g| g.card_name.clone());
                let seen = worker.nvml.as_ref().map(|n| n.read(if game_vram.is_some() { None } else { game_pid }, card));
                if matches!(seen, Some(Err(crate::hw::NoFigures::DriverGone))) {
                    worker.nvml = None;
                    worker.nvml_lost = Some(Instant::now());
                }
                let mut gpu = seen.and_then(Result::ok);
                // The game runs on another maker's card, or NVML is gone.
                if gpu.is_none() && let Some(w) = worker.windows_gpu.as_mut() {
                    w.read_whole_card();
                }
                if let (Some(g), Some(v)) = (gpu.as_mut(), game_vram) {
                    g.vram_game_gb = Some(v);
                }
                let mut gpu = gpu.or(from_windows);
                if let Some(g) = gpu.as_mut() {
                    g.card_name = card_name;
                    g.slowdown = worker.slowdowns.add(g.slowdown);
                }
                let mut text = hw_record(gpu, worker.system.read(game_pid));
                let window = window_cell.load(Ordering::Relaxed);
                if window != 0
                    && let Some(state) = worker.vrr.as_ref().and_then(|v| v.state_at(windows::Win32::Foundation::HWND(window as *mut _)))
                {
                    let _ = write!(text, "{SEP}vrr={state}");
                }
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
    let mut thread_load = crate::thread_load::ThreadLoad::default();
    // Off again after a restart, so it is not left running by mistake.
    #[cfg(debug_assertions)]
    crate::frame_log::turn_off();
    #[cfg(debug_assertions)]
    let mut frame_log = crate::frame_log::FrameLog::default();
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
                let result = is_game(fg, collector.stats(fg, false).as_ref());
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
            for pid in crate::process::visible_window_pids() {
                if pid != fg && allowed(pid) && crate::process::window_in_front(pid) && is_game(pid, collector.stats(pid, false).as_ref()) {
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
                let mut stats = collector.stats(pid, detail);
                if let Some(st) = stats.as_mut().filter(|st| st.real_fps.is_none() || st.generator.is_some())
                    && let Some(share) = thread_load.busiest(pid)
                {
                    st.apply_thread_load(share);
                }
                if let Some(st) = stats.as_mut() {
                    // By where the game's window was last seen: it rarely changes monitors.
                    let area = win_info.as_ref().filter(|w| w.1 == pid).and_then(|w| w.2.area);
                    st.refresh_hz = area.map(|area| f64::from(crate::process::refresh_hz(Some(area))));
                }
                if detail && stats.as_ref().is_some_and(|s| s.presented_fps > 0) {
                    detail_at = Some((pid, Instant::now()));
                }
                if stats.as_ref().is_some_and(|s| s.presented_fps > 0) {
                    game = Some((pid, Instant::now()));
                    record(pid, pid == fg, stats, &mut apis, &mut detected, detail, &mut cursors, &mut frames)
                } else if last_frames.elapsed() > if pid == fg { HALT_TIMEOUT } else { GAME_TIMEOUT } {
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
                let (handle, area, in_front) = crate::process::game_window_info(pid, hint);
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
        #[cfg(debug_assertions)]
        frame_log.tick(&collector, game.map(|(pid, _)| pid), |pid| process_name(pid).unwrap_or_else(|| format!("pid {pid}")));
        hw_pid.store(game.map_or(0, |(pid, _)| pid), Ordering::Relaxed);
        hw_window.store(window.and_then(|w| w.handle).unwrap_or(0), Ordering::Relaxed);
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

/// A game stops being shown after this long halted without focus (most likely closed), and while it has the
/// focus (loading). Both on top of `HALT`.
const GAME_TIMEOUT: Duration = Duration::from_secs(3);
const HALT_TIMEOUT: Duration = Duration::from_secs(60);

/// How often to look for a game that is on screen but not focused, while none is shown.
const SCAN_INTERVAL: Duration = Duration::from_secs(1);

/// Processes that render with the GPU but are not games. Browsers and apps built on them are also told by their windows
/// (see `process::covers_monitor`).
const NOT_GAMES: &[&str] = &[
    "chrome", "msedge", "firefox", "opera", "brave", "vivaldi", "explorer", "dwm", "snippingtool",
    "screenclippinghost", "shellexperiencehost", "startmenuexperiencehost", "searchhost", "textinputhost",
    "applicationframehost", "windowsterminal", "code", "discord", "steamwebhelper", "obs64", "overlay", "kasumi",
    "collector", "frametest", "vlc", "mpv", "mpc-hc64", "mpc-be64", "potplayermini64", "wmplayer", "microsoft.media.player",
    "kodi", "powerpnt", "wallpaper32", "wallpaper64", "nvidia overlay", "nvidia share", "gamebar", "radeonsoftware",
];

/// Kasumi goes by what its file says it is: people run it as "Kasumi (1).exe" or "Kasumi 0.2.exe" too.
fn never_a_game(pid: u32) -> bool {
    let name = process_name(pid).unwrap_or_default().to_lowercase();
    NOT_GAMES.contains(&strip_exe(&name)) || crate::process::process_path(pid).is_some_and(|p| crate::status::is_kasumi(&p))
}

/// Whether a process looks like a game: it sends Reflex markers, or it presents at least 30 fps, either through a
/// direct flip mode (desktop apps are almost always composed by DWM) or in a window of its own that covers its monitor
/// (DWM composes older games, and any without focus), and it is not a known non-game.
fn is_game(pid: u32, stats: Option<&Stats>) -> bool {
    let Some(st) = stats else { return false };
    if never_a_game(pid) {
        return false;
    }
    let direct_flip = st
        .modes
        .first()
        .is_some_and(|(m, _)| matches!(m.as_str(), "independent flip" | "MPO flip" | "fullscreen flip"));
    st.real_fps.is_some() || (st.presented_fps >= 30 && (direct_flip || crate::process::covers_monitor(pid)))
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
        // A game that halts (a loading screen, shaders compiling) keeps its last figures and its history, as
        // in PresentMon, with the frame rate at 0 and how long it has been.
        if let Some((_, last, at)) = cursors.last.as_ref().filter(|(p, ..)| *p == pid) {
            return halted(last, at.elapsed());
        }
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
        // What the frames are tagged with is the answer; the loaded libraries are a guess.
        let kind = st.generator.or_else(|| cached.and_then(|d| d.fg_kind));
        if let Some(kind) = kind {
            field("fg_kind", kind.into());
        }
        if detail && ratio > 1.05 {
            let how = if st.generator.is_some() { "frame tags" } else { cached.map(|d| d.how.as_str()).unwrap_or("") };
            fg_log(&name, pid, kind, &format!("{how}; render API {api}"));
        }
    }
    // Frames on screen are tracked for direct flips only. A game that DWM composes (windowed, or
    // fullscreen without focus) shows none; its presented frames stand in. A single frame has no time.
    let ms = if st.displayed_fps > 0 { st.display_avg_ms } else { st.present_avg_ms };
    if ms > 0.0 {
        field("ms", format!("{ms:.3}"));
    }
    field("gpu_ms", format!("{:.2}", st.gpu_ms));
    if let Some(c) = &st.cpu {
        field("cpu_ms", format!("{:.2}", c.ms));
    }
    let verdict = st.verdict_after(cursors.verdict.shown.flatten());
    let (verdict, cap) = cursors.verdict(verdict, st.cap_fps(verdict), Instant::now());
    if let Some(v) = verdict {
        field("verdict", v.into());
    }
    if let Some(cap) = cap {
        field("cap", format!("{cap:.0}"));
    }
    if st.present_avg_ms > 0.0 {
        field("pms", format!("{:.3}", st.present_avg_ms));
    }
    // Without focus Windows may compose the game's frames and some screen times go missing. The animation
    // error compares two frames that were shown, whatever came between, so it only needs most of them;
    // dropped frames would count every missing one, so they need the focus.
    if let Some(a) = st.anim_error_ms.filter(|_| st.displayed_fps * 2 > st.presented_fps && !st.lost) {
        field("anim", format!("{a:.2}"));
    }
    if focused && !st.lost {
        field("dropped", st.dropped.to_string());
    }
    if st.lost {
        field("lost", "1".into());
    }
    if let Some(l) = st.latency_ms {
        field("lat", format!("{l:.2}"));
    }
    // Latency breakdown: the CPU spans of a frame (Reflex games only), GPU completion, then present ->
    // on screen.
    if let Some(c) = st.cpu.as_ref().filter(|c| c.limiter != "present timing") {
        field("t_sim", format!("{:.2}", c.sim));
        field("t_submit", format!("{:.2}", c.submit));
        field("t_present", format!("{:.2}", c.present));
    }
    if let Some(g) = st.render_present_ms {
        field("gpu_lat", format!("{g:.2}"));
    }
    if let Some(t) = st.to_screen_ms {
        field("to_screen", format!("{t:.2}"));
    }
    if let Some(l) = st.pc_latency_ms {
        field("pc_lat", format!("{l:.2}"));
    } else if let Some(l) = st.input_latency_ms {
        field("input_lat", format!("{l:.2}"));
    }
    // The frame times: between presents, or on screen with frame generation. Without presents, whatever
    // was displayed.
    if !focused || st.lost {
        cursors.unsteady = Some(Instant::now());
    }
    let settled = cursors.unsteady.is_none_or(|t| t.elapsed() >= SETTLE);
    // Too slow to tell: as it was.
    let frame_gen = cursors.frame_gen(st.generating.filter(|_| st.presented_fps >= 10), focused && settled, st.lost);
    frames.since = cursors.frame_gen.1;
    frames.source = source_of(frame_gen, st.displayed_fps * 2 > st.presented_fps, focused, settled, st.lost);
    if st.present_gaps.is_empty() {
        send_new(&st.frame_times, &mut cursors.ft, &mut frames.ft);
    } else if frames.source == Source::Screen {
        send_new(&st.frame_times, &mut cursors.fp, &mut frames.fp);
    } else {
        send_new(&st.present_gaps, &mut cursors.fp, &mut frames.fp);
    }
    // Per-frame stage times for the latency graph.
    let pts = &st.frame_pts;
    for (i, series) in [&pts.sim, &pts.submit, &pts.scanout, &pts.cpu, &pts.gpu].into_iter().enumerate() {
        send_new(series, &mut cursors.fl[i], &mut frames.fl[i]);
    }
    cursors.last = Some((pid, r.clone(), Instant::now()));
    r
}

/// The record of a game that has shown no frame for a while, from its last one: a field given twice counts as
/// given last, an empty one as missing.
fn halted(last: &str, since: Duration) -> String {
    // The last record came as the newest frame left the stats window.
    let secs = (since + crate::collector::HALT).as_secs();
    format!("{last}{SEP}fps=0{SEP}ms={SEP}pms={SEP}real={SEP}ratio={SEP}verdict={SEP}cap={SEP}dropped={SEP}halt={secs}")
}

/// Adds the samples newer than `cursor` to `out` and moves the cursor to the last one. The collector
/// reports a sliding window every tick, so most of `series` went out before.
fn send_new(series: &[(i64, f64)], cursor: &mut i64, out: &mut Vec<(i64, f32)>) {
    for &(t, ms) in series {
        if t > *cursor {
            *cursor = t;
            out.push((t, ms as f32));
        }
    }
}

const HW_INTERVAL: Duration = Duration::from_millis(500);

/// How often NVML is tried again after the driver went.
const NVML_RETRY: Duration = Duration::from_secs(5);

/// Hardware fields, each starting with the separator, to append to a record.
fn hw_record(gpu: Option<crate::hw::GpuReadout>, sys: crate::hw::SystemReadout) -> String {
    let mut r = String::new();
    let mut field = |k: &str, v: String| {
        let _ = write!(r, "{SEP}{k}={v}");
    };
    if let Some(g) = gpu {
        if let Some(v) = g.card_name {
            field("gpu_name", v);
        }
        if let Some(v) = g.usage_pct {
            field("gpu_util", v.to_string());
        }
        if let Some(v) = g.temp_c {
            field("gpu_temp", v.to_string());
        }
        if let Some(v) = g.power_w {
            field("gpu_power", format!("{v:.0}"));
        }
        if let Some(v) = crate::hw::slowdown_name(g.slowdown) {
            field("gpu_limit", v.into());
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
    if let Some(v) = sys.core_pct {
        field("cpu_core", format!("{v:.0}"));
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

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..Default::default() })]

        /// The collector reports the last second over and over: each frame goes out once, in order.
        #[test]
        fn a_frame_in_overlapping_windows_is_sent_once(gaps in proptest::collection::vec(1..500_000i64, 1..400), steps in proptest::collection::vec(1..30usize, 1..200)) {
            let mut t = 0;
            let all: Vec<(i64, f64)> = gaps.iter().map(|g| { t += g; (t, *g as f64) }).collect();
            let (mut cursor, mut sent, mut end) = (i64::MIN, Vec::new(), 0);
            for step in steps {
                end = (end + step).min(all.len());
                send_new(&all[end.saturating_sub(30)..end], &mut cursor, &mut sent);
            }
            prop_assert_eq!(sent, all[..end].iter().map(|f| (f.0, f.1 as f32)).collect::<Vec<_>>());
        }

        /// What limits the frame rate never blinks: another answer shows only once it was the one for most of the last five
        /// seconds, and always when it was the only one.
        #[test]
        fn what_limits_holds_steady(runs in proptest::collection::vec((0..3usize, 1..70usize), 1..30)) {
            const ANSWERS: [&str; 3] = ["GPU bound", "CPU bound", "frame cap"];
            let (mut c, start) = (FrameCursors::default(), Instant::now());
            let mut said: Vec<usize> = Vec::new();
            let mut last = None;
            for (answer, n) in runs {
                for _ in 0..n {
                    let shown = c.verdict(Some(ANSWERS[answer]), None, start + Duration::from_millis(100 * said.len() as u64)).0;
                    said.push(answer);
                    let recent = &said[said.len().saturating_sub(50)..];
                    if last.is_some() && shown != last {
                        let times = recent.iter().filter(|a| Some(ANSWERS[**a]) == shown).count();
                        prop_assert!(recent.len() > 40 && times * 5 >= recent.len() * 4 - 5, "{:?} after only {} of {}", shown, times, recent.len());
                    }
                    if recent.len() == 50 && recent.iter().all(|a| *a == answer) {
                        prop_assert_eq!(shown, Some(ANSWERS[answer]));
                    }
                    last = shown;
                }
            }
        }
    }
}
