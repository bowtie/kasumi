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
        // What was in it is over: a hitch from before the pause is no news after it.
        self.hitch_seen = last + gap;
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
    use proptest::prelude::*;
    use std::collections::BTreeMap;

    #[derive(Clone, Debug)]
    enum Step {
        /// Frames of this kind: how many records of them, how many in each, and their time. Each record holds the last few
        /// of the one before again.
        Play(Source, usize, usize, u32),
        /// A single one of so many ms.
        Slow(u32),
        Halt,
        NewGame,
    }

    fn step() -> impl Strategy<Value = Step> {
        let source = prop_oneof![4 => Just(Source::Present), 4 => Just(Source::Screen), 1 => Just(Source::Away), 1 => Just(Source::Unsteady)];
        prop_oneof![
            10 => (source, 1..20usize, 1..30usize, 4..50u32).prop_map(|(s, n, each, ms)| Step::Play(s, n, each, ms)),
            2 => (50..400u32).prop_map(Step::Slow),
            1 => Just(Step::Halt),
            1 => Just(Step::NewGame),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 100, failure_persistence: None, ..Default::default() })]

        /// Through menus, frame generation going on and off, time in the background and new games: each window holds the
        /// newest frames of its own kind, none twice and none missing, for a minute at most, and the figures are theirs.
        #[test]
        fn the_windows_hold_the_last_minute_of_their_own_frames(steps in proptest::collection::vec(step(), 1..40)) {
            let mut hist = History::default();
            let mut t = now_ticks() - 3600 * 10_000_000;
            let (mut game, mut kind, mut unsteady) = (0, 0, false);
            // Every frame of each kind there was in this game, and the last record.
            let mut all: [Vec<f32>; 2] = Default::default();
            let mut last: Vec<(i64, f32)> = Vec::new();
            for step in steps {
                let (source, records, each, ms) = match step {
                    Step::Play(source, n, each, ms) => (source, n, each, ms),
                    Step::Slow(ms) => ([Source::Present, Source::Screen][kind], 1, 1, ms),
                    Step::Halt => (Source::Present, 0, 0, 0),
                    Step::NewGame => {
                        (game, kind, unsteady, all) = (game + 1, 0, false, Default::default());
                        last.clear();
                        (Source::Present, 0, 0, 0)
                    }
                };
                let rec = Record::parse(&format!("name=game{game}"));
                if records == 0 {
                    hist.ingest(&rec, Frames::default());
                }
                for _ in 0..records {
                    let new: Vec<(i64, f32)> = (0..each).map(|_| { t += ms as i64 * 10_000; (t, ms as f32) }).collect();
                    match source {
                        Source::Present | Source::Screen => {
                            kind = (source == Source::Screen) as usize;
                            all[kind].extend(new.iter().map(|f| f.1));
                        }
                        Source::Unsteady => unsteady = true,
                        _ => {}
                    }
                    // What overlaps is of the same kind: another kind starts a record of its own.
                    let fp = last.iter().copied().chain(new.clone()).collect();
                    hist.ingest(&rec, Frames { fp, source, ..Default::default() });
                    hist.note_hitches();
                    last = new[new.len().saturating_sub(5)..].to_vec();
                }
                last.clear();
                for (window, all) in hist.windows.iter().zip(&all) {
                    let held: Vec<f32> = window.frames.iter().map(|f| f.1).collect();
                    prop_assert!(all.ends_with(&held), "not the newest {} of its {}", held.len(), all.len());
                    prop_assert!(window.frames.iter().zip(window.frames.iter().skip(1)).all(|(a, b)| a.0 < b.0), "out of order");
                    prop_assert!(window.secs() <= 60.0, "{} s", window.secs());
                    // Only times that count for neither kind make it hold less.
                    let sum = |f: &[f32]| f.iter().map(|ms| *ms as f64).sum::<f64>();
                    prop_assert!(unsteady || held.len() == all.len() || sum(&held) >= 60_000.0, "{} of {} ms", sum(&held), sum(all));
                }
                prop_assert!(hist.hitches.iter().zip(hist.hitches.iter().skip(1)).all(|(a, b)| a.end < b.end), "a hitch counted twice");
                // The figures, worked out again the long way.
                let mut ms: Vec<f64> = hist.windows[hist.shown].frames.iter().map(|f| f.1 as f64).collect();
                ms.sort_by(|a, b| b.total_cmp(a));
                let fps = |part: &[f64]| 1000.0 * part.len() as f64 / part.iter().sum::<f64>();
                let got = hist.lows(LOW_CUTOFFS);
                let slowest = |p: f64| Some((ms.len() as f64 * p).round() as usize).filter(|n| *n >= LOW_MIN_FRAMES).map(|n| fps(&ms[..n]));
                let want = [(ms.len() >= 2).then(|| fps(&ms)), slowest(0.01), slowest(0.001)];
                for (got, want) in [got.avg_fps, got.lows[0], got.lows[1]].into_iter().zip(want) {
                    prop_assert_eq!(got.is_some(), want.is_some());
                    prop_assert!(got.zip(want).is_none_or(|(g, w)| (g as f64 - w).abs() < 0.01), "{:?} for {:?}", got, want);
                }
            }
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..Default::default() })]

        /// Menus without frame generation, however many, leave the figures as they are.
        #[test]
        fn a_short_menu_leaves_the_figures_alone(ms in 2..20u32, slower in 2..5u32, menus in proptest::collection::vec((1..50usize, 1..60usize), 1..12)) {
            let rec = Record::parse("name=game");
            let mut hist = History::default();
            let mut t = now_ticks() - 3600 * 10_000_000;
            // So many records of 50 ms.
            let mut play = |hist: &mut History, source: Source, records: usize, ms: u32| {
                for _ in 0..records {
                    let fp = (0..(50 / ms).max(1)).map(|_| { t += ms as i64 * 10_000; (t, ms as f32) }).collect();
                    hist.ingest(&rec, Frames { fp, source, ..Default::default() });
                }
            };
            play(&mut hist, Source::Screen, 400, ms);
            let figures = |hist: &History| { let r = hist.lows(LOW_CUTOFFS); (r.avg_fps, r.lows[0]) };
            let before = figures(&hist);
            for (menu, back) in menus {
                play(&mut hist, Source::Present, menu * 50 / (ms * slower).max(50) as usize, ms * slower);
                prop_assert_eq!(figures(&hist), before);
                play(&mut hist, Source::Screen, back, ms);
                prop_assert_eq!(figures(&hist), before);
            }
        }

        /// A frame is a spike when the delay is longer than a real frame takes, with frame generation and without.
        #[test]
        fn a_spike_is_judged_against_a_real_frame(usual in 2.0..30.0f32, ratio in 1..5u32, delay in 0.0..3.0f32) {
            prop_assume!((delay - 1.0).abs() > 0.02);
            let rec = Record::parse(&format!("name=game\u{1f}ratio={ratio}"));
            let mut hist = History::default();
            let mut t = now_ticks() - 60 * 10_000_000;
            let slow = usual + usual * ratio as f32 * delay;
            let source = if ratio > 1 { Source::Screen } else { Source::Present };
            let fp = (0..200).map(|i| if i == 150 { slow } else { usual }).map(|ms| { t += (ms as f64 * TICKS_PER_MS) as i64; (t, ms) }).collect();
            hist.ingest(&rec, Frames { fp, source, ..Default::default() });
            hist.note_hitches();
            prop_assert_eq!(hist.hitches.iter().map(|h| h.ms).collect::<Vec<_>>(), if delay > 1.0 { vec![slow] } else { vec![] });
        }

        /// The graph's scale does not go back and forth for frames that are about as long.
        #[test]
        fn a_scale_does_not_flip(need in 1.0..400.0f32, wobble in proptest::collection::vec(1.0..1.1f32, 2..40), height in 60.0..300.0f32) {
            let mut scale = Scale::default();
            let mut last = 0.0;
            for w in wobble {
                scale.target = scale.next(need * w, height);
                prop_assert!(scale.target >= last, "{} after {}", scale.target, last);
                last = scale.target;
            }
        }

        /// Drawn in fewer steps, no frame goes missing from the graph: each slice of time has its longest.
        #[test]
        fn a_slice_keeps_its_longest_frame(frames in proptest::collection::vec((1..400_000i64, 0.1..100.0f32), 0..300), slice in 10_000.0..2_000_000.0f64) {
            let mut t = 0;
            let frames: Vec<(i64, f32)> = frames.into_iter().map(|(gap, ms)| { t += gap; (t, ms) }).collect();
            let mut want: BTreeMap<i64, f32> = BTreeMap::new();
            for (t, ms) in &frames {
                let m = want.entry((*t as f64 / slice).floor() as i64).or_insert(0.0);
                *m = m.max(*ms);
            }
            let mut got = Vec::new();
            slice_maxima(frames.into_iter(), slice, &mut got);
            prop_assert_eq!(got, want.into_iter().collect::<Vec<_>>());
        }

        /// Numbers ease at the same speed however often they are drawn.
        #[test]
        fn easing_does_not_depend_on_the_refresh_rate(rate in 0.01..0.3f32, hz in 30..500u32) {
            let after_a_second = |hz: u32| (0..hz).fold(0.0f32, |v, _| v + (100.0 - v) * ease_rate(rate, 1.0 / hz as f32));
            prop_assert!((after_a_second(hz) - after_a_second(72)).abs() < 0.1);
        }
    }
}
