//! Made-up frame data, for looking at the overlay without a game.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Duration;
use crate::overlay::history::{now_ticks, TICKS_PER_MS};
use kasumi::collector_loop::Frames;

/// `--demo`: writes made-up records for a game in front at about 142 fps, 30 a second, in the
/// collector's format (see src/collector_loop.rs), with a stutter every few seconds.
pub fn run_demo(text: &Mutex<(u64, String, Frames)>) {
    let mut frames: VecDeque<(i64, f32)> = VecDeque::new();
    let mut end = now_ticks();
    let mut index = 0u64;
    loop {
        let now = now_ticks();
        while end < now {
            index += 1;
            let i = index as f32;
            let spike = if index.is_multiple_of(700) { 14.0 } else if index.is_multiple_of(233) { 4.0 } else { 0.0 };
            let ms = 7.0 + 0.25 * (i * 0.37).sin() + 0.15 * (i * 1.9).sin() + spike;
            end += (ms as f64 * TICKS_PER_MS) as i64;
            frames.push_back((end, ms));
        }
        while frames.front().is_some_and(|f| f.0 < now - 30_000_000) {
            frames.pop_front();
        }
        let times: Vec<f32> = frames.iter().map(|f| f.1).collect();
        let n = times.len().max(1) as f32;
        let avg = times.iter().sum::<f32>() / n;
        // Frame generation on for 10 s, off for 10 s, so the overlay shows both.
        let fg: f32 = if (now / 100_000_000) % 2 == 0 { 2.0 } else { 1.0 };
        let wobble = |base: f32, amp: f32, phase: f32| base + amp * ((now as f64 / 1.0e7) as f32 * 0.9 + phase).sin();
        let graph = Frames { fp: frames.iter().copied().collect(), ..Default::default() };
        let fields = [
            ("name", "demo".to_string()),
            ("api", "Direct3D 12".into()),
            ("mode", "Independent flip".into()),
            ("mode_ok", "1".into()),
            ("fps", format!("{:.0}", 1000.0 / avg)),
            ("real", format!("{:.0}", 1000.0 / avg / fg)),
            ("ratio", format!("{fg:.2}")),
            ("fg_kind", "DLSS".into()),
            ("ms", format!("{avg:.3}")),
            ("gpu_ms", format!("{:.2}", wobble(3.1, 0.4, 0.0))),
            ("cpu_ms", format!("{:.2}", wobble(6.6, 0.3, 1.0))),
            ("verdict", "CPU bound".into()),
            ("lat", format!("{:.1}", wobble(8.7, 0.6, 2.0))),
            ("gpu_lat", format!("{:.2}", wobble(1.7, 0.2, 3.5))),
            ("t_sim", format!("{:.2}", wobble(1.6, 0.2, 3.0))),
            ("t_submit", format!("{:.2}", wobble(0.9, 0.1, 4.0))),
            ("t_present", "0.40".into()),
            ("to_screen", format!("{:.1}", wobble(4.8, 0.3, 5.0))),
            ("gpu_util", format!("{:.0}", wobble(44.0, 6.0, 0.5))),
            ("gpu_temp", "61".into()),
            ("gpu_power", "142".into()),
            ("vram_used", "6.2".into()),
            ("vram_total", "12.0".into()),
            ("cpu_pct", format!("{:.0}", wobble(38.0, 5.0, 1.5))),
            ("cpu_game", "24".into()),
            ("cpu_core", format!("{:.0}", wobble(86.0, 6.0, 2.5))),
            ("gpu_limit", "power limit".into()),
            ("vrr", "VRR".into()),
            ("ram_used", "14.1".into()),
            ("ram_total", "32.0".into()),
            ("fg", "1".into()),
        ];
        let line = fields.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("\u{1f}");
        let mut slot = text.lock().unwrap_or_else(|e| e.into_inner());
        slot.0 += 1;
        slot.1 = line;
        slot.2.extend(graph);
        std::thread::sleep(Duration::from_millis(33));
    }
}
