//! What the overlay remembers between records: frame times, lows, and the eased numbers.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};
use crate::overlay::bar::BarState;
use kasumi::collector_loop::{Frames, Source};

/// The fields of one collector record (see `kasumi::collector_loop`).
pub struct Record(HashMap<String, String>);

impl Record {
    pub fn parse(line: &str) -> Self {
        Record(line.split('\u{1f}').filter_map(|f| f.split_once('=')).map(|(k, v)| (k.to_string(), v.to_string())).collect())
    }
    pub fn s(&self, k: &str) -> Option<&str> {
        self.0.get(k).map(String::as_str).filter(|v| !v.is_empty())
    }
    pub fn f(&self, k: &str) -> Option<f32> {
        self.s(k)?.parse().ok()
    }
}

/// State the overlay keeps between records: usage history for the row graphs, the timeline of displayed
/// frames for the frame graph, and how far the data trails the clock.
#[derive(Default)]
pub struct History {
    pub gpu: VecDeque<f32>,
    pub cpu: VecDeque<f32>,
    last_push: Option<Instant>,
    graph_top: f32,
    graph_top_at: Option<Instant>,
    /// What the Bar's fades and widths have reached.
    pub bar: BarState,
    /// (end time in 100 ns system-clock units, frame time ms), oldest first.
    pub frames: VecDeque<(i64, f32)>,
    /// How far behind the clock the newest frame data arrives, eased (100 ns units).
    pub lag: f64,
    game: String,
    /// Right edge of the frame graph last drawn (100 ns units); the view only moves forward.
    pub view_end: f64,
    /// The same for the pacing and the latency graph.
    pub pacing_end: f64,
    pub lat_end: f64,
    /// How far the latency series trail the clock, eased: a frame's figures are complete only once it is shown.
    pub lat_lag: f64,
    /// The last minute's frame times (end time in 100 ns units, ms), for the lows, the average and the
    /// hitches.
    window: VecDeque<(i64, f32)>,
    /// What the window's times are: from present to present, or from screen to screen.
    window_source: Source,
    /// The game is in the background: the window waits for it as it is.
    paused: bool,
    /// The newest present-to-present times, for the pacing widget's graph and variation.
    pub pframes: VecDeque<(i64, f32)>,
    /// Where frame time goes, one point per frame over the last second, for the latency widget: (time,
    /// ms) of simulation, render submit, scanout, CPU busy and GPU busy (see `LAT_*`).
    pub lat: [VecDeque<(i64, f32)>; 5],
    /// The latency graph's scale, eased, and when it was last eased.
    pub spans_top: f32,
    pub spans_top_at: Option<Instant>,
    /// Hitches seen in the last minute: (frame end, frame time ms), oldest first, for the Bar.
    hitches: VecDeque<(i64, f32)>,
    /// End time of the newest frame already checked for a hitch.
    hitch_seen: i64,
    /// The window's figures for the frames and cutoffs they were last worked out for.
    lows_cache: std::cell::Cell<Option<(usize, i64, [f32; 2], RingStats)>>,
}

/// The time the lows and the average cover. A fixed number of frames (Special K's 1000) is 17 seconds at 60
/// fps and only 3 at 360, so the same stutter weighed differently from game to game.
pub const LOWS_SPAN: i64 = 60 * 10_000_000;

/// A low is shown once it is the mean of at least this many frames: of one frame alone, it is only the
/// slowest frame. The 0.1% low then needs 1500 frames, 25 seconds at 60 fps.
pub const LOW_MIN_FRAMES: usize = 2;

/// A frame this many times the average is a stutter (CapFrameX's default).
pub const STUTTER_FACTOR: f64 = 2.5;

/// The two lows: the mean of the slowest 1% and 0.1% of the frames, as Special K works them out.
pub const LOW_CUTOFFS: [f32; 2] = [1.0, 0.1];

/// The figures over the window: the average fps (of the mean frame time), the two lows (the mean
/// of the slowest p% of the frames, as fps) and how many seconds the frames cover.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct RingStats {
    pub avg_fps: Option<f32>,
    pub lows: [Option<f32>; 2],
    /// The share of the time (percent) spent in frames that took over 2.5 times the average, as
    /// CapFrameX's overlay gives it.
    pub stutter: Option<f32>,
    pub span_secs: f32,
}

pub fn ring_stats(frames: &VecDeque<(i64, f32)>, pct: [f32; 2]) -> RingStats {
    let n = frames.len();
    if n < 2 {
        return RingStats::default();
    }
    let mean = frames.iter().map(|f| f.1 as f64).sum::<f64>() / n as f64;
    let (total, slow) = frames.iter().fold((0.0f64, 0.0f64), |(total, slow), f| {
        let ms = f.1 as f64;
        (total + ms, if ms > STUTTER_FACTOR * mean { slow + ms } else { slow })
    });
    let mut ms: Vec<f32> = frames.iter().map(|f| f.1).collect();
    let mut low = |p: f32| {
        let end = ((n as f64 * p as f64 / 100.0).round() as usize).min(n);
        if end < LOW_MIN_FRAMES {
            return None;
        }
        // The slowest `end` frames to the front, in any order: a minute can hold 30,000 frames.
        ms.select_nth_unstable_by(end - 1, |a, b| b.total_cmp(a));
        let slow = ms[..end].iter().map(|v| *v as f64).sum::<f64>() / end as f64;
        (slow > 0.0).then(|| (1000.0 / slow) as f32)
    };
    RingStats {
        avg_fps: (mean > 0.0).then(|| (1000.0 / mean) as f32),
        lows: [low(pct[0]), low(pct[1])],
        stutter: (total > 0.0).then(|| (100.0 * slow / total) as f32),
        span_secs: (frames[n - 1].0 - frames[0].0) as f32 / 10_000_000.0,
    }
}

/// Series of `History::lat` the latency graph draws; 0 and 1 are simulation and render submit.
pub const LAT_SCAN: usize = 2;
pub const LAT_CPU: usize = 3;
pub const LAT_GPU: usize = 4;

/// Frames each graph series keeps: more than the widest graph shows.
pub const GRAPH_KEEP: usize = 4000;

pub const HISTORY_LEN: usize = 60; // 6 s, one sample per 100 ms
pub const TICKS_PER_MS: f64 = 10_000.0;
pub const GRAPH_SPAN: f64 = 2_000.0 * TICKS_PER_MS; // the frame graph shows 2 s
/// How far the frame graph scrolls past the newest frame.
pub const GRAPH_HOLD: f64 = 500.0 * TICKS_PER_MS;
pub const MIN_LAG: f64 = 40.0 * TICKS_PER_MS;
pub const MAX_LAG: f64 = 1_000.0 * TICKS_PER_MS;

/// Redraws per second the easing rates are given for, so easing keeps the same speed in time
/// however often it is drawn.
pub const EASE_HZ: f32 = 72.0;

/// The part of an exponential ease to apply after `dt` seconds, for a rate tuned per redraw at
/// `EASE_HZ`; long pauses are clamped so the value does not snap to its target.
pub fn ease_rate(rate: f32, dt: f32) -> f32 {
    1.0 - (1.0 - rate).powf(dt.clamp(0.0, 0.25) * EASE_HZ)
}

/// Takes in how late the newest data came. The lag rises quickly when that is later than expected and settles
/// slowly, so the view does not jerk back and forth; new frames then slide in at the right edge.
fn ease_lag(lag: &mut f64, late: i64) {
    let measured = late as f64 + 15.0 * TICKS_PER_MS;
    let rate = if measured > *lag { 0.3 } else { 0.02 };
    *lag = (*lag + (measured - *lag) * rate).clamp(MIN_LAG, MAX_LAG);
}

/// The system clock in 100 ns units since 1601: the clock event tracing timestamps use.
pub fn now_ticks() -> i64 {
    use windows::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;
    let ft = unsafe { GetSystemTimePreciseAsFileTime() };
    (((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64) as i64
}

impl History {
    /// The window's figures for the given cutoffs (percent of frames).
    pub fn lows(&self, pct: [f32; 2]) -> RingStats {
        let key = (self.window.len(), self.window.back().map_or(0, |f| f.0));
        if let Some((n, t, p, stats)) = self.lows_cache.get() && (n, t) == key && p == pct {
            return stats;
        }
        let stats = ring_stats(&self.window, pct);
        self.lows_cache.set(Some((key.0, key.1, pct, stats)));
        stats
    }

    /// Takes in a new record: frame timeline, data lag, and (every 100 ms) the usage samples.
    pub fn ingest(&mut self, rec: &Record, frames: Frames) {
        let now = now_ticks();
        let game = rec.s("name").unwrap_or("");
        if game != self.game || rec.s("status").is_some() || frames.reset {
            self.game = game.to_string();
            self.frames.clear();
            self.graph_top = 0.0;
            self.view_end = 0.0;
            self.pacing_end = 0.0;
            self.lat_end = 0.0;
            self.window.clear();
            self.paused = false;
            self.pframes.clear();
            self.lat.iter_mut().for_each(VecDeque::clear);
            self.spans_top = 0.0;
            // A hitch of the last game must not flash red on the next one.
            self.hitches.clear();
            self.hitch_seen = 0;
            self.bar.clear_warnings();
        }
        if let Some(&(end, ms)) = frames.fp.first() {
            if frames.source == Source::Away {
                self.paused = true;
            } else if std::mem::take(&mut self.paused) {
                self.close_gap(end - (ms as f64 * TICKS_PER_MS) as i64);
            }
        }
        // Lows of the two kinds of times can't be mixed: start over when frame generation goes on or off.
        let steady = matches!(frames.source, Source::Present | Source::Screen);
        if steady && frames.source != self.window_source && !frames.fp.is_empty() {
            self.window_source = frames.source;
            self.window.clear();
            self.hitch_seen = 0;
        }
        // The frame graph plots present-to-present times, as Special K and RTSS do: when frames reach the
        // screen also carries the scanout's own jitter, so a steady game drew a wobbling line. The
        // on-screen times are the fallback for a record without presents.
        let timeline = if !frames.fp.is_empty() { &frames.fp } else { &frames.ft };
        let newest_known = self.frames.back().map_or(i64::MIN, |f| f.0);
        let mut added = false;
        for &(t, ms) in timeline {
            // Records overlap; keep only frames newer than what we have.
            if t > newest_known {
                self.frames.push_back((t, ms));
                added = true;
            }
        }
        // Measure the delivery lag only when new frames came in: a stutter (no frames for a while) is not
        // a delivery delay, and counting it would push the view back and make the graph rubber-band.
        if let (true, Some(&(newest, _))) = (added, self.frames.back()) {
            ease_lag(&mut self.lag, now - newest);
        }
        // The same times for the pacing widget (what Special K measures).
        let newest_known = self.pframes.back().map_or(i64::MIN, |f| f.0);
        for &(t, ms) in &frames.fp {
            if t > newest_known {
                self.pframes.push_back((t, ms));
                if steady {
                    self.window.push_back((t, ms));
                }
            }
        }
        while self.pframes.len() > GRAPH_KEEP {
            self.pframes.pop_front();
        }
        // By the newest frame of any kind, so old figures don't stay while the times are unsteady.
        let newest = self.pframes.back().map_or(0, |f| f.0);
        while !self.paused && self.window.front().is_some_and(|f| f.0 < newest - LOWS_SPAN) {
            self.window.pop_front();
        }
        let end = self.frames.back().map_or(now, |f| f.0.min(now)) as f64;
        while self.frames.front().is_some_and(|f| (f.0 as f64) < end - GRAPH_SPAN - MAX_LAG - 1.0e7) {
            self.frames.pop_front();
        }

        // The latency graph's points: one per frame, absolute timestamps and the value.
        if rec.s("status").is_none() {
            let had = self.lat.each_ref().map(|q| q.back().map(|p| p.0));
            for i in 0..self.lat.len() {
                let newest = self.lat[i].back().map_or(i64::MIN, |p| p.0);
                for &(t, ms) in &frames.fl[i] {
                    if t > newest {
                        self.lat[i].push_back((t, ms));
                    }
                }
                while self.lat[i].len() > GRAPH_KEEP {
                    self.lat[i].pop_front();
                }
            }
            // By the series that comes in last, of those that did now.
            let came = [LAT_SCAN, LAT_CPU, LAT_GPU].into_iter().filter_map(|i| self.lat[i].back().map(|p| p.0).filter(|t| had[i] != Some(*t)));
            if let Some(newest) = came.min() {
                ease_lag(&mut self.lat_lag, now - newest);
            }
        }

        // Usage changes twice a second; sample it every 100 ms for the row graphs.
        if self.last_push.is_some_and(|t| t.elapsed() < Duration::from_millis(100)) {
            return;
        }
        self.last_push = Some(Instant::now());
        for (q, v) in [(&mut self.gpu, rec.f("gpu_util")), (&mut self.cpu, rec.f("cpu_pct"))] {
            if let Some(v) = v {
                q.push_back(v);
                if q.len() > HISTORY_LEN {
                    q.pop_front();
                }
            }
        }
    }

    /// Moves the window up to `start`, where the first frame after a pause began, so the time away neither ages
    /// it nor counts in what it covers.
    fn close_gap(&mut self, start: i64) {
        let gap = self.window.back().map_or(0, |f| (start - f.0).max(0));
        self.window.iter_mut().for_each(|f| f.0 += gap);
        // The hitches in it were already counted.
        self.hitch_seen += gap;
    }

    /// Eases the frame graph's scale toward `target` (about half a second at 60 redraws a second).
    pub fn ease_top(&mut self, target: f32) -> f32 {
        let rate = 0.03;
        let now = Instant::now();
        let dt = self.graph_top_at.map_or(0.0, |t| now.duration_since(t).as_secs_f32());
        self.graph_top_at = Some(now);
        let k = ease_rate(rate, dt);
        self.graph_top = if self.graph_top <= 0.0 { target } else { self.graph_top + (target - self.graph_top) * k };
        self.graph_top
    }
}

/// How long the Bar shows a hitch's frame time in red after it happens.
pub const HITCH_SHOW: f64 = 3_000.0 * TICKS_PER_MS;

impl History {
    /// Records frames newer than the last check that took over twice the typical frame time, and
    /// forgets hitches older than a minute.
    pub fn note_hitches(&mut self) {
        // Nothing new since the last look: the answer would be the same.
        if self.window.back().is_none_or(|f| f.0 <= self.hitch_seen) {
            return;
        }
        let recent: Vec<f32> = self.window.iter().rev().take(240).map(|f| f.1).collect();
        if recent.len() < 30 {
            return;
        }
        let median = typical_frame(&recent);
        let seen = self.hitch_seen;
        for &(t, ms) in self.window.iter().rev().take_while(|f| f.0 > seen).collect::<Vec<_>>().into_iter().rev() {
            if ms > median * 2.0 {
                self.hitches.push_back((t, ms));
            }
        }
        self.hitch_seen = self.window.back().map_or(seen, |f| f.0);
        let cut = self.hitch_seen - (60_000.0 * TICKS_PER_MS) as i64;
        while self.hitches.front().is_some_and(|h| h.0 < cut) {
            self.hitches.pop_front();
        }
    }

    /// The frame time of a hitch that happened in the last few seconds, if any.
    pub fn fresh_hitch(&self) -> Option<f32> {
        let now = now_ticks() as f64 - self.lag;
        self.hitches.iter().rev().find(|h| now - (h.0 as f64) < HITCH_SHOW).map(|h| h.1)
    }
}

/// The typical frame time of `frames` (in either order): the median of each frame or its neighbour,
/// whichever is longer. Frame generation shows frames in short and long pairs; against a plain median
/// every long one of a pair would count as a hitch, and the overlay would flash red all the time.
pub fn typical_frame(frames: &[f32]) -> f32 {
    let mut pairs: Vec<f32> = frames.windows(2).map(|w| w[0].max(w[1])).collect();
    if pairs.is_empty() {
        return frames.first().copied().unwrap_or(0.0);
    }
    pairs.sort_by(f32::total_cmp);
    pairs[pairs.len() / 2]
}

/// Groups frames into fixed time slices (by `slice`) and keeps each slice's longest frame, in time order.
pub fn slice_maxima(frames: impl Iterator<Item = (i64, f32)>, slice: f64, out: &mut Vec<(i64, f32)>) {
    out.clear();
    for (t, ms) in frames {
        let key = (t as f64 / slice).floor() as i64;
        match out.last_mut() {
            Some((k, max)) if *k == key => *max = max.max(ms),
            _ => out.push((key, ms)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn ring_lows_are_the_mean_of_the_slowest_frames() {
        // 990 frames at 10 ms, 9 at 20 ms and one at 40 ms, one every 10 ms.
        let mut frames: VecDeque<(i64, f32)> = VecDeque::new();
        let mut t = 0i64;
        for ms in std::iter::repeat_n(10.0f32, 990).chain(std::iter::repeat_n(20.0, 9)).chain([40.0]) {
            t += (ms as f64 * TICKS_PER_MS) as i64;
            frames.push_back((t, ms));
        }
        let r = ring_stats(&frames, [1.0, 0.1]);
        // Average 10.12 ms.
        assert!((r.avg_fps.unwrap() - 1000.0 / 10.12).abs() < 0.01);
        // The slowest 1% is 10 frames: nine at 20 ms and the 40 ms one, mean 22 ms. The 0.1% is the one at 40 ms.
        assert!((r.lows[0].unwrap() - 1000.0 / 22.0).abs() < 0.01, "{:?}", r.lows);
        // The 0.1% would be that one frame: no figure.
        assert_eq!(r.lows[1], None);
        // Of 10120 ms, the 40 ms frame is over 2.5 times the average.
        assert!((r.stutter.unwrap() - 100.0 * 40.0 / 10120.0).abs() < 0.001, "{:?}", r.stutter);
        // Twice the frames: the two slowest.
        let twice: VecDeque<(i64, f32)> = frames.iter().chain(&frames).copied().collect();
        assert!((ring_stats(&twice, [1.0, 0.1]).lows[1].unwrap() - 25.0).abs() < 0.01);
    }

    #[test]
    fn the_lows_cover_a_minute_of_one_kind_of_times() {
        let rec = Record::parse("name=game");
        let mut hist = History::default();
        let start = now_ticks() - 100 * 10_000_000;
        let mut t = start;
        // `n` frames of `ms`, sent as `source`.
        let mut send = |hist: &mut History, source: Source, n: usize, ms: f32| {
            let fp = (0..n).map(|_| { t += (ms as f64 * TICKS_PER_MS) as i64; (t, ms) }).collect();
            hist.ingest(&rec, Frames { fp, source, ..Default::default() });
        };
        // 90 s at 200 fps: the last minute is kept.
        send(&mut hist, Source::Present, 18_000, 5.0);
        assert_eq!(hist.lows(LOW_CUTOFFS).span_secs.round(), 60.0);
        // Unsteady times go to the graphs, not to the lows.
        send(&mut hist, Source::Unsteady, 10, 50.0);
        assert_eq!(hist.lows(LOW_CUTOFFS).lows[0].map(f32::round), Some(200.0));
        assert_eq!(hist.pframes.back().unwrap().1, 50.0);
        // Frame generation: a fresh start with the times on screen.
        send(&mut hist, Source::Screen, 300, 4.0);
        assert_eq!(hist.lows(LOW_CUTOFFS).avg_fps.map(f32::round), Some(250.0));
        assert_eq!(hist.lows(LOW_CUTOFFS).lows[0].map(f32::round), Some(250.0));
        assert_eq!(hist.lows(LOW_CUTOFFS).lows[1], None, "300 frames are too few for a 0.1% low");
        hist.note_hitches();
        assert_eq!(hist.fresh_hitch(), None);
        send(&mut hist, Source::Screen, 1, 30.0);
        hist.note_hitches();
        assert_eq!(hist.hitches.len(), 1);
    }

    #[test]
    fn time_in_the_background_pauses_the_window() {
        let rec = Record::parse("name=game");
        let mut hist = History::default();
        let mut t = now_ticks() - 400 * 10_000_000;
        let mut send = |hist: &mut History, source: Source, secs: f32, ms: f32| {
            let fp = (0..(secs * 1000.0 / ms) as usize).map(|_| { t += (ms as f64 * TICKS_PER_MS) as i64; (t, ms) }).collect();
            hist.ingest(&rec, Frames { fp, source, ..Default::default() });
        };
        let span = |hist: &History| hist.lows(LOW_CUTOFFS).span_secs.round();
        send(&mut hist, Source::Screen, 39.9, 5.0);
        send(&mut hist, Source::Screen, 0.1, 20.0);
        hist.note_hitches();
        assert_eq!(hist.hitches.len(), 5);
        let before = hist.lows(LOW_CUTOFFS);
        // Two minutes away at 30 fps, then a halt's record, which has no frames: nothing moves.
        send(&mut hist, Source::Away, 120.0, 33.3);
        send(&mut hist, Source::Present, 0.0, 5.0);
        assert_eq!(hist.lows(LOW_CUTOFFS), before);
        // Back: it goes on from where it was, and still covers a minute at most.
        send(&mut hist, Source::Away, 1.2, 5.0);
        send(&mut hist, Source::Screen, 10.0, 5.0);
        assert_eq!(span(&hist), 50.0);
        hist.note_hitches();
        assert_eq!(hist.hitches.len(), 0, "over a minute old, and not counted again");
        send(&mut hist, Source::Screen, 30.0, 5.0);
        assert_eq!(span(&hist), 60.0);
        // Unsteady times in front of the player still let old figures go.
        send(&mut hist, Source::Unsteady, 70.0, 5.0);
        assert_eq!(hist.window.len(), 0);
    }

    #[test]
    fn slice_maxima_match_the_btree_merge() {
        let frames = [(0i64, 1.0f32), (100, 2.0), (150, 3.0), (900, 0.5), (1100, 4.0), (5000, 5.0)];
        let slice = 1000.0;
        let mut got = Vec::new();
        slice_maxima(frames.into_iter(), slice, &mut got);
        let mut old: BTreeMap<i64, f32> = BTreeMap::new();
        for (t, ms) in frames {
            let m = old.entry((t as f64 / slice).floor() as i64).or_insert(0.0);
            *m = m.max(ms);
        }
        assert_eq!(got, old.into_iter().collect::<Vec<_>>());
    }

    #[test]
    fn easing_toward_a_target_is_the_same_however_often_it_steps() {
        let target = 100.0f32;
        let value_at = |hz: f32| {
            let mut v = 0.0f32;
            for _ in 0..hz as usize {
                v += (target - v) * ease_rate(0.03, 1.0 / hz);
            }
            v
        };
        let base = value_at(EASE_HZ);
        for hz in [EASE_HZ / 2.0, EASE_HZ, EASE_HZ * 2.0] {
            let v = value_at(hz);
            assert!((v - base).abs() <= base * 0.01, "{hz} Hz: {v} vs {base}");
        }
    }
}
