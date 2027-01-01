//! Pieces more than one widget draws: the frame, the frame-time graph, labelled figures.

use std::collections::VecDeque;
use crate::overlay::history::{GRAPH_HOLD, GRAPH_SPAN, History, late, now_ticks, Record, slice_maxima, TICKS_PER_MS};
use crate::overlay::painter::Painter;
use crate::overlay::style::{cpu_color, gpu_color, pt, rect, th};
use kasumi::design::{bright, soft};
use kasumi::config::{Config, PANEL_RADIUS};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;
use windows::core::Result;
use windows_numerics::Vector2;

pub const PAD: f32 = 14.0;

/// The centre of a widget's title row.
pub const HEAD_CY: f32 = 24.0;

/// What frame generation is running, as its maker's name ("DLSS", "FSR", "AFMF", "XeSS", or "FG" when the
/// game loads no known library, as with untagged driver-level generation), or None while no generated frames
/// show up.
pub fn frame_gen_label(rec: &Record) -> Option<String> {
    rec.f("ratio").filter(|r| *r > 1.05)?;
    rec.s("real")?;
    Some(rec.s("fg_kind").unwrap_or("FG").to_string())
}

/// The colour of the frame generation label, after its maker: DLSS in NVIDIA green, FSR in AMD red,
/// XeSS in Intel blue, and magenta when the kind is unknown.
pub fn frame_gen_color(rec: &Record) -> u32 {
    match rec.s("fg_kind") {
        Some("DLSS") => th().green,
        Some("FSR" | "AFMF") => th().red,
        Some("XeSS") => th().blue,
        _ => th().magenta,
    }
}

/// The last 2 s of displayed frames as a smooth area graph that scrolls with the clock.
///
/// Time is cut into fixed slices a few pixels wide, anchored to the clock rather than to the window, so a
/// frame stays in its slice from one redraw to the next and the line moves left at constant speed instead
/// of being re-cut each update. Each slice plots its longest frame, so slow frames stay visible and frame
/// generation's alternating short/long gaps read as one line. The view trails the clock by the data lag.
/// The scale goes up to `room` times the usual frame, whatever else is in view: a long frame rises less than to
/// scale (see `rise`) rather than pressing all the others to the bottom.
pub unsafe fn frame_graph(p: &Painter, r: D2D_RECT_F, hist: &mut History, room: f32, fill: f32) -> Result<()> {
    let width = (r.right - r.left) as f64;
    let slices = (width / 4.0).max(8.0);
    let slice = GRAPH_SPAN / slices;
    let view_end = view_end(&mut hist.view_end, hist.frames.back().map(|f| f.0), hist.lag);
    let view_start = view_end - GRAPH_SPAN;
    let mut scratch = p.gfx.scratch.borrow_mut();
    let s = &mut *scratch;
    // From the last frame before the view on, so the line of a slow game reaches the left edge too.
    let first = hist.frames.partition_point(|f| (f.0 as f64) <= view_start - 2.0 * slice).saturating_sub(1);
    slice_maxima(
        hist.frames.range(first..).copied(),
        slice,
        &mut s.slice_max,
    );
    if s.slice_max.len() < 2 {
        return Ok(());
    }
    s.visible.clear();
    for idx in 0..s.slice_max.len() {
        let (i, v) = s.slice_max[idx];
        let center = (i as f64 + 0.5) * slice;
        if center >= view_start && center <= view_end {
            s.visible.push(v);
        }
    }
    s.sorted.clear();
    s.sorted.extend_from_slice(&s.visible);
    s.sorted.sort_by(f32::total_cmp);
    let usual = s.sorted.get(s.sorted.len() / 2).copied().unwrap_or(0.0);
    let top = hist.graph_scale.ease((usual * room).max(4.0));
    let y = |v: f32| r.bottom - rise(v / top) * (r.bottom - r.top);
    s.points.clear();
    for idx in 0..s.slice_max.len() {
        let (i, v) = s.slice_max[idx];
        s.points.push(pt(r.left + (((i as f64 + 0.5) * slice - view_start) / GRAPH_SPAN * width) as f32, y(v)));
    }
    // The newest slice's middle, or late data, can fall short of the edge: the line runs on to it.
    if let Some(last) = s.points.last().copied().filter(|p| p.X < r.right) {
        s.points.push(pt(r.right, last.Y));
    }
    let pts = std::mem::take(&mut s.points);
    drop(scratch);
    // Points just outside the view keep the curve continuous at the edges; the caller's clip hides them.
    let result = p.curve(r, &pts, th().graph(), fill);
    p.gfx.scratch.borrow_mut().points = pts;
    result
}

/// How high up the frame graph a frame of `share` times the scale's top goes, as a share of its height: to scale up
/// to `KNEE`, above that ever less, so the longest still stands out from a long one and none leaves the box.
fn rise(share: f32) -> f32 {
    const KNEE: f32 = 0.65;
    const ROOM: f32 = 0.92 - KNEE;
    let over = (share - KNEE).max(0.0);
    share.clamp(0.0, KNEE) + ROOM * over / (over + ROOM)
}

/// The longest frame in the stats graph's view, and whether it is a hitch: over twice what the graph usually reaches,
/// with `ratio` frames on screen for each real one (see `late`).
pub fn spike(frames: &VecDeque<(i64, f32)>, ratio: f32) -> Option<(f32, bool)> {
    let start = frames.back()?.0 - GRAPH_SPAN as i64;
    let mut slices = Vec::new();
    slice_maxima(frames.range(frames.partition_point(|f| f.0 <= start)..).copied(), SLICE * TICKS_PER_PX, &mut slices);
    slices.sort_by(|a, b| a.1.total_cmp(&b.1));
    let longest = slices.last()?.1;
    Some((longest, longest > late(slices[slices.len() / 2].1, ratio, 2.0)))
}

/// What a scale needs to show the longest of `sorted` frames whole, with some room above it.
pub fn tallest(sorted: &[f32]) -> f32 {
    sorted.last().map_or(0.0, |ms| ms * 1.12)
}

/// What holds the GPU's clocks back, when it is worth saying. Any card at full boost sits at its voltage
/// limit, and there is nothing to do about it: that one is never said.
pub fn gpu_limit(rec: &Record) -> Option<&str> {
    rec.s("gpu_limit").filter(|l| *l != "voltage limit")
}

/// A few words in a chip lightly tinted in their colour, ending at `right`. Returns its left edge.
pub unsafe fn pill(p: &Painter, right: f32, cy: f32, text: &str, format: &IDWriteTextFormat, color: u32) -> Result<f32> {
    let left = right - p.width(text, format)? - 16.0;
    p.rounded(rect(left, cy - 11.0, right, cy + 11.0), 6.0, color, 0.16)?;
    p.text(text, format, left + 8.0, cy, color)?;
    Ok(left)
}

/// What sets the frame rate, in words and in its colour.
pub fn verdict_text(rec: &Record) -> Option<(String, u32)> {
    let verdict = rec.s("verdict")?;
    Some(match verdict {
        "frame cap" => ("FPS limit".into(), soft()),
        "vsync" => ("VSync".into(), soft()),
        "GPU bound" => (verdict.into(), gpu_color()),
        "CPU bound" => (verdict.into(), cpu_color()),
        _ => ("Balanced".into(), soft()),
    })
}

/// What sets the frame rate and, before the right edge, what holds the GPU back: a pill each, the same in every
/// widget, the GPU's and the CPU's in their own colours and a limit in the warning's. The power limit is where a
/// busy card normally sits, so the yellow watts alone show it. Returns the left edge.
pub unsafe fn bottleneck(p: &Painter, rec: &Record, mut right: f32, cy: f32) -> Result<f32> {
    let Some((label, color)) = verdict_text(rec) else { return Ok(right) };
    let format = &p.gfx.f_note;
    if let Some(limit) = gpu_limit(rec).filter(|l| *l != "power limit") {
        right = pill(p, right, cy, &capitalised(limit), format, th().yellow)? - 6.0;
    }
    pill(p, right, cy, &label, format, color)
}

pub fn capitalised(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or(String::new(), |c| c.to_uppercase().chain(chars).collect())
}

/// The presentation mode with the variable refresh in brackets. `off` says so too while the display could
/// but doesn't. Where the driver only says that it is switched on (AMD's and Intel's), it runs while the game's own
/// frames go to the display, and not while DWM composes them.
pub fn mode_text(rec: &Record, mode: &str, off: bool) -> String {
    let said = match rec.s("vrr") {
        Some("ready") => Some(if mode.ends_with("flip") { "VRR" } else { "off" }),
        said => said,
    };
    match said {
        Some("off") if off => format!("{mode} (VRR off)"),
        None | Some("off") => mode.to_string(),
        Some(name) => format!("{mode} ({name})"),
    }
}

/// Shown in place of the presentation mode while the figures are no measure of the game now: it has halted
/// (they are its last ones), or Windows drops tracing events (they are missing frames).
pub fn lost_notice(rec: &Record) -> Option<&'static str> {
    if rec.s("halt").is_some() {
        return Some("no new frames");
    }
    (rec.s("lost") == Some("1")).then_some("Windows lost data")
}

/// The background and title row shared by the widgets. Returns false when there is no game data to
/// draw (the waiting text is drawn instead).
pub unsafe fn widget_frame(p: &Painter, rec: &Record, title: &str, right: Option<(&str, u32)>, w: f32, h: f32, cfg: &Config) -> Result<bool> {
    let g = p.gfx;
    p.rounded(rect(0.0, 0.0, w, h), PANEL_RADIUS, th().panel, cfg.opacity)?;
    if !title.is_empty() {
        p.text(title, &g.f_head, PAD, HEAD_CY, bright())?;
    }
    if let Some((s, color)) = right {
        p.text_right(s, &g.f_text, w - PAD, HEAD_CY, color)?;
    }
    if let Some(status) = rec.s("status") {
        p.text(status, &g.f_text, PAD, 40.0 + (h - 40.0) / 2.0, soft())?;
        return Ok(false);
    }
    Ok(true)
}

/// The corners of a graph's box.
pub const PLOT_RADIUS: f32 = 10.0;

/// How many gridlines a graph `height` px tall has, and half of one's distance as room for the topmost name.
fn grid_lines(height: f32) -> f32 {
    if height < 150.0 { 5.5 } else { 6.5 }
}

/// A round distance (ms) between the gridlines of a graph `height` px tall that goes up to about `top`.
fn grid_step(top: f32, height: f32) -> f32 {
    let least = top * 0.97 / grid_lines(height);
    let unit = 10.0f32.powf(least.log10().floor());
    [1.0, 1.5, 2.0, 3.0, 4.0, 5.0, 6.0, 8.0].into_iter().map(|m| m * unit).find(|s| *s >= least).unwrap_or(10.0 * unit)
}

/// The top of the scale (ms) that shows `need` ms and always has the same number of gridlines, all at round times.
pub fn fit_scale(need: f32, height: f32) -> f32 {
    grid_step(need.clamp(0.1, 1e6), height) * grid_lines(height)
}

/// Where a graph with a scale fades in, from its left edge: its oldest frames make room for the names of the
/// gridlines.
pub const SCALE_FADE: (f32, f32) = (52.0, 120.0);

/// The scale of a graph from 0 to `top` ms that fills the box `plot`: gridlines at round times, each named
/// at its left end inside the box, none up by the rounded corners. The graph fades in after the names (see
/// `SCALE_FADE`).
pub unsafe fn time_scale(p: &Painter, plot: D2D_RECT_F, top: f32) -> Result<()> {
    if !(top > 0.0 && top.is_finite()) {
        return Ok(());
    }
    let step = grid_step(top, plot.bottom - plot.top);
    for v in (1..).map(|k| k as f32 * step) {
        let y = plot.bottom - v / top * (plot.bottom - plot.top);
        if y <= plot.top + 10.0 {
            break;
        }
        p.gfx.dc.DrawLine(pt(plot.left + 60.0, y), pt(plot.right, y), &p.brush(th().divider, 0.6)?, 1.0, None);
        let name = if (step - step.round()).abs() > 0.01 { format!("{v:.1} ms") } else { format!("{v:.0} ms") };
        p.text(&name, &p.gfx.f_note, plot.left + 12.0, y, soft())?;
    }
    Ok(())
}

/// A name and its value on one line, `value` in `color`, with a unit after it. Returns the right edge.
pub unsafe fn labelled(p: &Painter, x: f32, cy: f32, label: &str, value: &str, unit: &str, color: u32) -> Result<f32> {
    let g = p.gfx;
    let x = p.text(label, &g.f_text, x, cy, soft())?;
    let x = p.text(value, &g.f_text, x + 8.0, cy, color)?;
    p.text(unit, &g.f_text, x + 4.0, cy, soft())
}

/// Like `labelled`, but ending at `right`. Returns the left edge.
pub unsafe fn labelled_right(p: &Painter, right: f32, cy: f32, label: &str, value: &str, unit: &str, color: u32) -> Result<f32> {
    let g = p.gfx;
    let x = p.text_right(unit, &g.f_text, right, cy, soft())? - 4.0;
    let x = p.text_right(value, &g.f_text, x, cy, color)?;
    p.text_right(label, &g.f_text, x - 8.0, cy, soft())
}

/// A figure under its name, for a row of them: the name small, the value larger below.
pub unsafe fn stat(p: &Painter, x: f32, top_cy: f32, name: &str, value: Option<String>, unit: &str, color: u32) -> Result<()> {
    let g = p.gfx;
    p.text(name, &g.f_text, x, top_cy, soft())?;
    match value {
        Some(v) => {
            let x = p.text(&v, &g.f_head, x, top_cy + 20.0, color)?;
            p.text(unit, &g.f_text, x + 4.0, top_cy + 20.7, soft())?;
        }
        None => {
            p.text("–", &g.f_head, x, top_cy + 20.0, th().comment)?;
        }
    }
    Ok(())
}

/// A small square in a graph line's colour, ahead of its name. Returns where the name starts.
pub unsafe fn swatch(p: &Painter, x: f32, cy: f32, color: u32) -> Result<f32> {
    p.rounded(rect(x, cy - 4.0, x + 8.0, cy + 4.0), 2.5, color, 1.0)?;
    Ok(x + 16.0)
}

/// A name on the left of a column cell, after the square in its colour, and its value on the right, `cw` wide.
pub unsafe fn cell(p: &Painter, x0: f32, cw: f32, cy: f32, name: &str, color: u32, value: Option<f32>) -> Result<()> {
    let g = p.gfx;
    let x = swatch(p, x0, cy, color)?;
    p.text(name, &g.f_text, x, cy, soft())?;
    let right = x0 + cw;
    match value {
        Some(v) => {
            let x = p.text_right("ms", &g.f_text, right, cy, soft())?;
            p.text_right(&format!("{v:.2}"), &g.f_text, x - 4.0, cy, bright())?;
        }
        None => {
            p.text_right("–", &g.f_text, right, cy, th().comment)?;
        }
    }
    Ok(())
}

/// How far every graph moves in a second (px): the stats panel's 392 px show 2 s.
const SCROLL: f64 = 196.0;

/// The width of a graph's time slices (px).
const SLICE: f64 = 4.0;

/// The time a pixel of a graph covers (100 ns units).
const TICKS_PER_PX: f64 = 1000.0 * TICKS_PER_MS / SCROLL;

/// The right edge of a graph's view (100 ns units), kept in `end`. It trails the clock by the data's `lag` and
/// never moves backwards: if the lag estimate rises (data arrived later than expected), the view pauses instead
/// of jumping back, so it cannot rubber-band. Without new frames it stops shortly after the last one (at
/// `newest`): a halted game keeps its graph.
pub fn view_end(end: &mut f64, newest: Option<i64>, lag: f64) -> f64 {
    let last = newest.map_or(f64::MAX, |t| t as f64 + GRAPH_HOLD);
    *end = (now_ticks() as f64 - lag).min(last).max(*end);
    *end
}

/// The points of a graph line over the time `plot` shows, up to `end`, cut into slices as in `frame_graph`.
/// X is in pixels, Y is still the value.
pub fn scroll_points(frames: &VecDeque<(i64, f32)>, end: f64, plot: D2D_RECT_F, slices: &mut Vec<(i64, f32)>, out: &mut Vec<Vector2>) {
    out.clear();
    let per_px = TICKS_PER_PX;
    let slice = SLICE * per_px;
    let start = end - (plot.right - plot.left) as f64 * per_px;
    let first = frames.partition_point(|f| (f.0 as f64) <= start - 2.0 * slice).saturating_sub(1);
    slice_maxima(frames.range(first..).copied(), slice, slices);
    out.extend(slices.iter().map(|&(i, v)| pt(plot.left + (((i as f64 + 0.5) * slice - start) / per_px) as f32, v)));
    // The newest slice's middle, or late data, can fall short of the edge: the line runs on to it.
    if let Some(last) = out.last().copied().filter(|p| p.X < plot.right) {
        out.push(pt(plot.right, last.Y));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..Default::default() })]

        /// A longer frame never sits lower, none leaves the box, and ordinary ones are drawn to scale.
        #[test]
        fn a_long_frame_rises_without_leaving_the_graph(a in 0.0..100.0f32, b in 0.0..100.0f32) {
            let (short, long) = (rise(a.min(b)), rise(a.max(b)));
            prop_assert!(short <= long + 1e-6 && (0.0..0.92).contains(&long));
            prop_assert!(a > 0.65 || rise(a) == a);
        }
    }

    #[test]
    fn a_scale_shows_the_tallest_frame_and_always_as_many_times() {
        for (height, lines) in [(114.0, 5), (192.0, 6)] {
            for need in (0..700).map(|i| 1.5 * 1.01f32.powi(i)) {
                let top = fit_scale(need, height);
                assert!(top >= need * 0.969 && top < need * 1.6, "{need}: {top}");
                let step = grid_step(top, height);
                let shown = (1..40).filter(|k| height - *k as f32 * step / top * height > 10.0).count();
                assert_eq!(shown, lines, "{need}: {top}, {step}");
            }
        }
    }

    #[test]
    fn a_graph_moves_by_time_whatever_the_frame_rate() {
        let plot = D2D_RECT_F { left: 0.0, top: 0.0, right: 400.0, bottom: 100.0 };
        for ms in [2i64, 16, 100] {
            // One tall frame among the others, half a second before the end.
            let frames: VecDeque<(i64, f32)> = (0..4000 / ms).map(|i| (i * ms * 10_000, if (i + 1) * ms > 3500 && i * ms <= 3500 { 50.0 } else { 5.0 })).collect();
            let x_at = |end: f64| {
                let (mut slices, mut out) = (Vec::new(), Vec::new());
                scroll_points(&frames, end, plot, &mut slices, &mut out);
                assert!(out.first().unwrap().X <= 0.0 && out.last().unwrap().X >= 390.0);
                out.iter().find(|p| p.Y == 50.0).unwrap().X
            };
            let (a, b) = (x_at(3.95e7), x_at(4.0e7));
            assert!((a - b - 0.05 * SCROLL as f32).abs() < 0.01, "{ms} ms frames: {a} to {b}");
        }
    }
}
