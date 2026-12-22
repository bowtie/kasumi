//! What the overlay remembers between records: frame times, lows, and the eased numbers.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};
use crate::overlay::bar::BarState;
use crate::overlay::widget::fit_scale;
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
    /// The scales of the stats, the pacing and the latency graph.
    pub graph_scale: Scale,
    pub pacing_scale: Scale,
    pub lat_scale: Scale,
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
    /// The last minute without frame generation (present to present) and with it (screen to screen), for the lows,
    /// the average and the hitches. Their frame times can't be mixed, and games switch it off for menus: each
    /// waits while the other is in use.
    windows: [Window; 2],
    /// Which one the frames go to now and since when, and which one the figures are from.
    kind: usize,
    kind_from: i64,
    shown: usize,
    /// The game is in the background: the windows wait for it as they are.
    paused: bool,
    /// The newest present-to-present times, for the pacing widget's graph and variation.
    pub pframes: VecDeque<(i64, f32)>,
    /// Where frame time goes, one point per frame over the last second, for the latency widget: (time,
    /// ms) of simulation, render submit, scanout, CPU busy and GPU busy (see `LAT_*`).
    pub lat: [VecDeque<(i64, f32)>; 5],
    /// Hitches seen in the last minute: (frame end, frame time ms), oldest first, for the Bar.
    hitches: VecDeque<Hitch>,
    /// Frames on screen for each real one: 1 without frame generation.
    pub ratio: f32,
}

/// The time the lows and the average cover. A fixed number of frames (Special K's 1000) is 17 seconds at 60
/// fps and only 3 at 360, so the same stutter weighed differently from game to game.
pub const LOWS_SPAN: i64 = 60 * 10_000_000;

/// When frame generation goes on or off, the figures change over once there are this many seconds of the new
/// frames, and it has lasted a few.
const CHANGE_OVER: f64 = 10.0;
const CHANGE_AFTER: f64 = 3.0;

/// A low is shown once it is the mean of at least this many frames: of one frame alone, it is only the
/// slowest frame. The 0.1% low then needs 1500 frames, 25 seconds at 60 fps.
pub const LOW_MIN_FRAMES: usize = 2;

/// A frame this many times the average is a stutter (CapFrameX's default).
pub const STUTTER_FACTOR: f64 = 2.5;

/// How long a frame may take before it is `factor` times the usual, where `typical` is the usual time and `ratio`
/// the frames on screen for each real one. A real frame that comes late holds up a single one of the short times
/// between generated frames, which then looks far worse than the delay is: what counts is the delay against the time
/// of a real frame.
pub fn late(typical: f32, ratio: f32, factor: f32) -> f32 {
    typical * (1.0 + (factor - 1.0) * ratio.max(1.0))
}

/// A frame that took over twice the usual time.
pub struct Hitch {
    end: i64,
    ms: f32,
}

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
    /// The last minute's figures for the given cutoffs (percent of frames).
    pub fn lows(&self, pct: [f32; 2]) -> RingStats {
        self.windows[self.shown].figures(pct)
    }

    /// Takes in a new record: frame timeline, data lag, and (every 100 ms) the usage samples.
    pub fn ingest(&mut self, rec: &Record, frames: Frames) {
        let now = now_ticks();
        let game = rec.s("name").unwrap_or("");
        if game != self.game || rec.s("status").is_some() || frames.reset {
            self.game = game.to_string();
            self.frames.clear();
            (self.graph_scale, self.pacing_scale, self.lat_scale) = Default::default();
            self.view_end = 0.0;
            self.pacing_end = 0.0;
            self.lat_end = 0.0;
            self.windows = Default::default();
            (self.kind, self.kind_from, self.shown) = (0, 0, 0);
            self.paused = false;
            self.pframes.clear();
            self.lat.iter_mut().for_each(VecDeque::clear);
            // A hitch of the last game must not flash red on the next one.
            self.hitches.clear();
            self.bar.clear_warnings();
        }
        let steady = matches!(frames.source, Source::Present | Source::Screen);
        self.ratio = rec.f("ratio").unwrap_or(1.0);
        if frames.source == Source::Away && !frames.fp.is_empty() {
            self.paused = true;
        } else if let Some(&(end, ms)) = frames.fp.first() {
            let start = end - (ms as f64 * TICKS_PER_MS) as i64;
            let kind = if steady { (frames.source == Source::Screen) as usize } else { self.kind };
            let changed = kind != self.kind;
            if changed {
                // It took a moment to notice: the last frames were of the new kind already.
                let old = &mut self.windows[self.kind].frames;
                while old.back().is_some_and(|f| frames.since.is_some_and(|since| f.0 > since)) {
                    old.pop_back();
                }
                (self.kind, self.kind_from) = (kind, start);
            }
            if std::mem::take(&mut self.paused) || changed {
                self.windows[kind].resume(start);
            }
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
                    self.windows[self.kind].frames.push_back((t, ms));
                }
            }
        }
        while self.pframes.len() > GRAPH_KEEP {
            self.pframes.pop_front();
        }
        // By the newest frame of any kind, so old figures don't stay while the times are unsteady.
        let newest = self.pframes.back().map_or(0, |f| f.0);
        let window = &mut self.windows[self.kind].frames;
        while !self.paused && window.front().is_some_and(|f| f.0 < newest - LOWS_SPAN) {
            window.pop_front();
        }
        // The figures change over once the new kind has enough of its own: a short menu leaves them as they are.
        let need = self.windows[self.shown].secs().min(CHANGE_OVER);
        if self.windows[self.kind].secs() >= need && (newest - self.kind_from) as f64 / 1.0e7 >= need.min(CHANGE_AFTER) {
            self.shown = self.kind;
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

}

/// A minute of one kind of frame times.
#[derive(Default)]
struct Window {
    /// (end time in 100 ns units, ms), oldest first.
    frames: VecDeque<(i64, f32)>,
    /// End time of the newest frame already checked for a hitch.
    hitch_seen: i64,
    /// The figures for the frames and cutoffs they were last worked out for.
    cache: std::cell::Cell<Option<(usize, i64, [f32; 2], RingStats)>>,
}

impl Window {
    fn figures(&self, pct: [f32; 2]) -> RingStats {
        let key = (self.frames.len(), self.frames.back().map_or(0, |f| f.0));
        if let Some((n, t, p, stats)) = self.cache.get() && (n, t) == key && p == pct {
            return stats;
        }
        let stats = ring_stats(&self.frames, pct);
        self.cache.set(Some((key.0, key.1, pct, stats)));
        stats
    }

    /// How long its frames cover.
    fn secs(&self) -> f64 {
        self.frames.back().zip(self.frames.front()).map_or(0.0, |(b, f)| (b.0 - f.0) as f64 / 1.0e7)
    }

    /// Moves it up to `start`, where the first frame after a pause began, so the time away neither ages it nor
    /// counts in what it covers.
    fn resume(&mut self, start: i64) {
        let Some(last) = self.frames.back().map(|f| f.0) else { return };
        let gap = (start - last).max(0);
        self.frames.iter_mut().for_each(|f| f.0 += gap);
        // The hitches in it were already counted.
        self.hitch_seen = self.hitch_seen.min(last) + gap;
    }
}

/// The top of a graph's scale (ms), eased toward what its frames need: up fast, so a spike is whole soon after it
/// comes in, and back down slowly.
#[derive(Default)]
pub struct Scale {
    top: f32,
    target: f32,
    at: Option<Instant>,
}

impl Scale {
    pub fn ease(&mut self, target: f32) -> f32 {
        let now = Instant::now();
        let dt = self.at.map_or(0.0, |t| now.duration_since(t).as_secs_f32());
        self.at = Some(now);
        self.target = target;
        let k = ease_rate(if target > self.top { 0.25 } else { 0.05 }, dt);
        self.top = if self.top <= 0.0 { target } else { self.top + (target - self.top) * k };
        self.top
    }

    /// The same for a graph `height` px tall with round times beside it (see `fit_scale`).
    pub fn fit(&mut self, need: f32, height: f32) -> f32 {
        self.ease(self.next(need, height))
    }

    /// Goes down only once there is room to spare, so the times do not flip back and forth.
    fn next(&self, need: f32, height: f32) -> f32 {
        let fitted = fit_scale(need, height);
        if fitted < self.target && fit_scale(need * 1.15, height) >= self.target { self.target } else { fitted }
    }
}

/// How long the Bar shows a hitch's frame time in red after it happens.
pub const HITCH_SHOW: f64 = 3_000.0 * TICKS_PER_MS;

impl History {
    /// Records frames newer than the last check that took over twice the typical frame time, and
    /// forgets hitches older than a minute.
    pub fn note_hitches(&mut self) {
        let window = &mut self.windows[self.kind];
        // Nothing new since the last look: the answer would be the same.
        let Some(newest) = window.frames.back().map(|f| f.0).filter(|t| *t > window.hitch_seen) else { return };
        let recent: Vec<f32> = window.frames.iter().rev().take(240).map(|f| f.1).collect();
        if recent.len() < 30 {
            return;
        }
        let typical = typical_frame(&recent);
        let hitch = late(typical, self.ratio, 2.0);
        let first = window.frames.partition_point(|f| f.0 <= window.hitch_seen);
        self.hitches.extend(window.frames.range(first..).filter(|f| f.1 > hitch).map(|&(end, ms)| Hitch { end, ms }));
        window.hitch_seen = newest;
        let cut = newest - (60_000.0 * TICKS_PER_MS) as i64;
        while self.hitches.front().is_some_and(|h| h.end < cut) {
            self.hitches.pop_front();
        }
    }

    /// The frame time of a hitch that happened in the last few seconds, if any.
    pub fn fresh_hitch(&self) -> Option<f32> {
        self.hitches_within(HITCH_SHOW).next().map(|h| h.ms)
    }

    /// The hitches of the last `span` ticks, newest first.
    fn hitches_within(&self, span: f64) -> impl Iterator<Item = &Hitch> {
        let now = now_ticks() as f64 - self.lag;
        self.hitches.iter().rev().take_while(move |h| now - (h.end as f64) < span)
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
        hist.note_hitches();
        assert_eq!(hist.fresh_hitch(), None);
        send(&mut hist, Source::Present, 1, 30.0);
        hist.note_hitches();
        assert_eq!(hist.hitches.len(), 1);
    }

    #[test]
    fn a_menu_without_frame_generation_leaves_the_figures_alone() {
        let rec = Record::parse("name=game");
        let mut hist = History::default();
        let mut t = now_ticks() - 900 * 10_000_000;
        // Records of 50 ms, as in the game. `late` of them pass before a switch is noticed.
        let mut play = |hist: &mut History, on: bool, secs: f32, ms: f32, late: usize| {
            let since = Some(t);
            for i in 0..(secs * 20.0) as usize {
                let source = if on != (i < late) { Source::Screen } else { Source::Present };
                let fp = (0..(50.0 / ms) as usize).map(|_| { t += (ms as f64 * TICKS_PER_MS) as i64; (t, ms) }).collect();
                hist.ingest(&rec, Frames { fp, source, since, ..Default::default() });
            }
        };
        let figures = |hist: &History| { let r = hist.lows(LOW_CUTOFFS); (r.avg_fps.unwrap().round(), r.lows[0].unwrap().round(), r.span_secs.round()) };
        // The game starts without it for a moment, then runs at 200 fps with it.
        play(&mut hist, false, 0.5, 10.0, 0);
        play(&mut hist, true, 50.0, 5.0, 0);
        assert_eq!(figures(&hist), (200.0, 200.0, 50.0));
        // Menus at 100 fps, noticed a moment late: nothing of them gets into the figures, and nothing is lost.
        for _ in 0..4 {
            let before = hist.lows(LOW_CUTOFFS);
            play(&mut hist, false, 2.0, 10.0, 4);
            assert_eq!(hist.lows(LOW_CUTOFFS), before);
            play(&mut hist, true, 0.5, 5.0, 4);
        }
        assert_eq!(figures(&hist), (200.0, 200.0, 51.0));
        // Off for good: its own figures, once there are ten seconds of them.
        play(&mut hist, false, 30.0, 10.0, 4);
        let (avg, low, secs) = figures(&hist);
        assert_eq!((avg, low), (100.0, 100.0));
        assert!((36.0..=39.0).contains(&secs), "{secs}");
        // Back on: the old ones again, after a few seconds.
        play(&mut hist, true, 2.0, 5.0, 4);
        assert_eq!(figures(&hist).0, 100.0);
        play(&mut hist, true, 2.0, 5.0, 0);
        assert_eq!(figures(&hist), (200.0, 200.0, 55.0));
        hist.note_hitches();
        assert_eq!(hist.hitches.len(), 0);
    }

    #[test]
    fn a_late_real_frame_is_no_spike_with_frame_generation() {
        // The usual time, the slow one and the frames per real one: the hitch, if it is one.
        let seen = |usual: f32, slow: f32, ratio: f32| {
            let rec = Record::parse(&format!("name=game\u{1f}ratio={ratio}"));
            let mut hist = History::default();
            let mut t = now_ticks() - 3 * 10_000_000;
            let source = if ratio > 1.05 { Source::Screen } else { Source::Present };
            let fp = (0..200).map(|i| if i == 150 { slow } else { usual }).map(|ms| { t += (ms as f64 * TICKS_PER_MS) as i64; (t, ms) }).collect();
            hist.ingest(&rec, Frames { fp, source, ..Default::default() });
            hist.lag = 0.0;
            hist.note_hitches();
            hist.fresh_hitch()
        };
        // Measured in Silver Palace: a real frame of 20 instead of 12 ms, all of the delay in one 6 ms gap.
        assert_eq!(seen(6.0, 14.0, 2.0), None);
        assert_eq!(seen(6.0, 14.0, 1.0), Some(14.0), "without frame generation that is over twice the usual");
        // The same delay with three generated frames for each real one.
        assert_eq!(seen(3.0, 11.0, 4.0), None);
        // A real frame that takes over twice its time.
        assert_eq!(seen(6.0, 20.0, 2.0), Some(20.0));
        assert_eq!(seen(16.7, 48.0, 1.0), Some(48.0));
    }

    #[test]
    fn a_scale_does_not_flip_between_two_steps() {
        let from = |target: f32, need: f32| Scale { target, ..Default::default() }.next(need, 114.0);
        assert_eq!(from(16.5, 18.0), 22.0);
        assert_eq!(from(22.0, 16.0), 22.0);
        assert_eq!(from(22.0, 13.9), 16.5);
        assert_eq!(from(110.0, 16.0), 16.5);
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
        assert_eq!(hist.windows[1].frames.len(), 0);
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
