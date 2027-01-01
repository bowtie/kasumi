//! The overlay: a transparent, click-through, always-on-top window that shows the frame
//! statistics of the window in front. Nothing is injected into games: the data comes from Windows
//! event tracing (see `kasumi::collector`) and the window is an ordinary desktop window drawn with
//! Direct3D 11 + DirectComposition + Direct2D/DirectWrite.
//!
//! Hotkeys (set in the settings window; see `kasumi::config::Hotkeys`): by default Alt+K
//! shows/hides the overlay and Alt+1 / 2 / 3 show/hide the stats panel, frame pacing and
//! latency. Quit is in the tray menu. They are let go while the settings window is in front, so it
//! can record new ones. The overlay is only shown while the game
//! is the window in front; alt-tabbing away hides it and returning brings it back.
//! Event tracing runs in a background thread of this process (see src/collector_loop.rs). The settings
//! window runs as a child process of this same exe (`Kasumi.exe --settings`), tied to this process's
//! lifetime by a job object. A tray icon offers Settings, Show/hide and Quit.
//! Needs administrator rights for event tracing; it asks for them (UAC) when started without.
//! `Kasumi.exe --settings` opens only the settings window; `Kasumi.exe --frametest` runs the frame
//! statistics diagnostic (add `--load-gfx` to test with the graphics stack loaded); `Kasumi.exe --gputest`
//! says what every GPU maker's library reads off this computer's cards, and exits.

#![allow(unsafe_op_in_unsafe_fn)]
// A windowed program, so starting it never opens a console window. `--frametest` attaches to the
// terminal it was started from instead (see `attach_parent_console`).
#![windows_subsystem = "windows"]

mod overlay;

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use crate::overlay::demo::run_demo;
use crate::overlay::run;
use crate::overlay::settings_process::start_settings;
use crate::overlay::startup::{
    already_running, attach_parent_console, error_box, is_elevated, relaunch_elevated, remove_old_service,
    single_instance,
};
use kasumi::collector_loop::Frames;
use kasumi::config::Config;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version") {
        // Does nothing else: an update runs the downloaded program once this way, so the first-run
        // virus scan happens while it downloads instead of when it restarts.
        println!("Kasumi {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if args.iter().any(|a| a == "--quit") {
        // Closes running copies, admin ones too (see src/quit.rs).
        std::process::exit(if kasumi::quit::ask_all() { 0 } else { 1 });
    }
    if cfg!(debug_assertions) && args.iter().any(|a| a == "--update-test") {
        // Development builds: the update check, download, checksum and swap against the real latest release,
        // from a copy of the program (see `update::selftest`). The report goes next to it in update-test.log.
        attach_parent_console();
        let log_path = std::env::current_exe().ok().map(|p| p.with_file_name("update-test.log"));
        let mut report = String::new();
        kasumi::update::selftest(&mut |line| {
            println!("{line}");
            report.push_str(line);
            report.push('\n');
        });
        if let Some(p) = log_path {
            let _ = std::fs::write(p, report);
        }
        return;
    }
    if args.iter().any(|a| a == "--gputest") {
        // What the GPU library of every maker reads off this computer's cards (see `vendors::diagnose`), for
        // someone with an AMD or Intel card to send back: printed, and in gputest.log beside crash.log.
        // Needs no administrator rights, and nothing else is started.
        attach_parent_console();
        kasumi::logs::note_panics("gpu diagnostic");
        let mut said = format!("{} Kasumi {} gputest\n", kasumi::logs::stamp(), env!("CARGO_PKG_VERSION"));
        kasumi::vendors::diagnose(&mut |line| {
            println!("{line}");
            said.push_str(line);
            said.push('\n');
        });
        println!("\nWritten to {}", kasumi::logs::folder().join("gputest.log").display());
        kasumi::logs::append("gputest", said.trim_end());
        return;
    }
    let settings_window = args.iter().any(|a| a == "--settings");
    kasumi::logs::note_panics(if settings_window { "settings" } else { "overlay" });
    if settings_window {
        kasumi::settings_ui::run(args.iter().any(|a| a == "--hidden"));
        return;
    }
    if args.iter().any(|a| a == "--demo") {
        // The overlay and widgets with made-up game data: no tracing, no service, no admin rights.
        let text = Arc::new(Mutex::new((0u64, String::from("name=Kasumi\u{1f}status=starting the demo…"), Frames::default())));
        let demo_text = text.clone();
        std::thread::spawn(move || run_demo(&demo_text));
        kasumi::thread_cpu::start_logger();
        let mut settings = None;
        if let Err(e) = unsafe { run(&text, &mut settings) } {
            error_box(&format!("Overlay failed: {e}"));
        }
        return;
    }
    // Started by an update (--restart): the copy that installed it is still ending. Wait for it to
    // let go of the single-instance lock, then remove the old program file it left behind.
    let updated = args.iter().any(|a| a == "--restart");
    if updated {
        kasumi::collector::startup_log("restart", "new copy waiting for the old one");
        for _ in 0..500 {
            if !already_running() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        kasumi::collector::startup_log("restart", "old copy gone");
        if let Ok(exe) = std::env::current_exe() {
            let _ = std::fs::remove_file(exe.with_file_name(format!("{}.old", exe.file_name().unwrap_or_default().to_string_lossy())));
        }
    }
    // The frame timing diagnostic is for development builds only.
    let frametest = cfg!(debug_assertions) && args.iter().any(|a| a == "--frametest");
    let load_gfx = args.iter().any(|a| a == "--load-gfx");
    // Reading frame data needs administrator rights, so Kasumi always runs as administrator, like
    // RivaTuner: started without, it asks for them (one prompt) and runs again elevated. A copy already
    // running is just brought to the front instead.
    if !is_elevated() {
        if !frametest && already_running() {
            return;
        }
        let params = if frametest {
            if load_gfx { "--frametest --load-gfx" } else { "--frametest" }
        } else if updated {
            "--restart"
        } else {
            ""
        };
        match relaunch_elevated(params) {
            Ok(()) => return,
            Err(e) => {
                error_box(&format!("Kasumi needs administrator rights to read frame data, and the request failed: {e}"));
                std::process::exit(1);
            }
        }
    }
    // Only one overlay at a time: a second launch just exits. The mutex handle is never closed, so the
    // system holds it until this process ends.
    let _single = if frametest {
        None
    } else {
        match single_instance() {
            Some(true) => return,
            held => held,
        }
    };
    if frametest {
        attach_parent_console();
    }
    kasumi::collector::startup_log("overlay", "process started");
    std::thread::spawn(remove_old_service);
    std::thread::spawn(kasumi::update::clean_up);
    if frametest {
        kasumi::frame_test::run(load_gfx);
        return;
    }
    kasumi::collector::stop_session_on_console_exit("Kasumi");
    // The settings window runs as a child process of this program (same exe with --settings), so it
    // can be closed without stopping the overlay, and closing the overlay closes it too.
    // The very first start always opens it: a tray icon alone looks as if nothing happened. So does the start after an
    // update, which was asked for in that window.
    let config = Config::load();
    let first_start = !Config::path().exists();
    if first_start {
        let _ = config.save();
    }
    let mut settings = if config.start_in_tray && !first_start && !updated { None } else { start_settings() };
    // Event tracing runs in this process on a background thread, so the overlay can draw at once.
    let text = Arc::new(Mutex::new((0u64, String::from("name=Kasumi\u{1f}status=starting the collector…"), Frames::default())));
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (collector_text, collector_stop) = (text.clone(), stop.clone());
    kasumi::thread_cpu::start_logger();
    std::thread::spawn(move || {
        kasumi::thread_cpu::name_current("collector loop");
        while !collector_stop.load(Ordering::Relaxed) {
            kasumi::collector::startup_log("overlay", "starting in-process collector");
            let mut on_line = |line: &str, frames: Frames| {
                let mut slot = collector_text.lock().unwrap_or_else(|e| e.into_inner());
                slot.0 += 1;
                slot.1 = line.to_string();
                slot.2.extend(frames);
                true
            };
            match kasumi::collector_loop::run(&collector_stop, &mut on_line) {
                Ok(()) => {}
                Err(e) => {
                    eprintln!("Collector failed: {e}");
                    let mut slot = collector_text.lock().unwrap_or_else(|e| e.into_inner());
                    slot.0 += 1;
                    slot.1 = format!("name=Kasumi\u{1f}status=collector failed: {e}");
                    slot.2 = Frames::default();
                }
            }
            if collector_stop.load(Ordering::Relaxed) {
                break;
            }
            kasumi::collector::startup_log("overlay", "collector stopped, restarting");
            let mut slot = collector_text.lock().unwrap_or_else(|e| e.into_inner());
            slot.0 += 1;
            slot.1 = String::from("name=Kasumi\u{1f}status=collector stopped - restarting…");
            slot.2 = Frames::default();
            std::thread::sleep(Duration::from_secs(2));
        }
    });

    let result = unsafe { run(&text, &mut settings) };
    stop.store(true, Ordering::Relaxed);
    // A stopped collector cannot stop its own tracing session.
    kasumi::collector::stop_session("Kasumi");
    if let Some(mut s) = settings.take() {
        s.stop();
    }
    if let Err(e) = result {
        kasumi::logs::crash("overlay", &format!("drawing failed: {e}"));
        error_box(&format!("Overlay failed: {e}"));
        std::process::exit(1);
    }
}
