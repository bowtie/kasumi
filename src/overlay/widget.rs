//! Pieces more than one widget draws: the frame, the frame-time graph, labelled figures.

use std::collections::VecDeque;
use crate::overlay::history::{GRAPH_HOLD, GRAPH_SPAN, History, now_ticks, Record, slice_maxima, TICKS_PER_MS};
use crate::overlay::painter::Painter;
use crate::overlay::style::{cpu_color, gpu_color, pt, rect, th};
use kasumi::config::{Config, PANEL_RADIUS};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;
use windows::core::Result;
use windows_numerics::Vector2;

pub const PAD: f32 = 14.0;

/// The centre of a widget's title row.
pub const HEAD_CY: f32 = 24.0;

/// What frame generation is running, as its maker's name ("DLSS", "FSR", "XeSS", or "FG" when the
/// game loads no known library, as with driver-level generation), or None while no generated frames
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
        Some("FSR") => th().red,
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
pub unsafe fn frame_graph(p: &Painter, r: D2D_RECT_F, hist: &mut History) -> Result<()> {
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
    let avg = if s.visible.is_empty() { 0.0 } else { s.visible.iter().sum::<f32>() / s.visible.len() as f32 };
    // Scale from the typical (median) frame time only, so a spike does not squash the rest of the graph;
    // spikes taller than the scale run into the top edge, as in RTSS. The lows show how bad they were.
    s.sorted.clear();
    s.sorted.extend_from_slice(&s.visible);
    s.sorted.sort_by(|a, b| a.total_cmp(b));
    let median = s.sorted.get(s.sorted.len() / 2).copied().unwrap_or(avg);
    let top = hist.ease_top((median * 2.2).max(4.0));
    let y = |v: f32| r.bottom - (v / top).clamp(0.0, 1.0) * (r.bottom - r.top);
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
    let marks = std::mem::take(&mut s.slice_max);
    drop(scratch);
    // Points just outside the view keep the curve continuous at the edges; the caller's clip hides them.
    let mut result = p.curve(r, &pts, th().blue, 0.5);
    // Hitches: a frame over twice the typical time gets a red mark where it peaks (at the top edge
    // when it runs past the scale).
    if result.is_ok() {
        for (pt, (_, v)) in pts.iter().zip(&marks) {
            if *v > median * 2.0 {
                let cy = pt.Y.max(r.top + 3.0);
                result = p.rounded(rect(pt.X - 2.5, cy - 2.5, pt.X + 2.5, cy + 2.5), 2.5, th().red, 1.0);
                if result.is_err() {
                    break;
                }
            }
        }
    }
    if result.is_ok() {
        let spikes: Vec<(f32, f32)> = pts.iter().zip(&marks).filter(|(pt, m)| pt.X >= r.left && m.1 > median * 2.0).map(|(pt, m)| (pt.X, m.1)).collect();
        result = spike_label(p, r, &spikes, th().fg);
    }
    let mut scratch = p.gfx.scratch.borrow_mut();
    scratch.points = pts;
    scratch.slice_max = marks;
    result
}

/// What holds the GPU's clocks back, when it is worth saying. Any card at full boost sits at its voltage
/// limit, so that one only matters while the GPU sets the frame rate.
pub fn gpu_limit(rec: &Record) -> Option<&str> {
    rec.s("gpu_limit").filter(|l| *l != "voltage limit" || rec.s("verdict") == Some("GPU bound"))
}

/// A few words in a chip lightly tinted in their colour, ending at `right`. Returns its left edge.
pub unsafe fn pill(p: &Painter, right: f32, cy: f32, text: &str, format: &IDWriteTextFormat, color: u32) -> Result<f32> {
    let left = right - p.width(text, format)? - 16.0;
    p.rounded(rect(left, cy - 11.0, right, cy + 11.0), 6.0, color, 0.16)?;
    p.text(text, format, left + 8.0, cy, color)?;
    Ok(left)
}

/// What sets the frame rate and, before the right edge, what holds the GPU back: a pill each, the same in every
/// widget, the GPU's and the CPU's in their own colours and a limit in the warning's.
pub unsafe fn bottleneck(p: &Painter, rec: &Record, mut right: f32, cy: f32) -> Result<()> {
    let Some(verdict) = rec.s("verdict") else { return Ok(()) };
    let format = &p.gfx.f_small;
    if let Some(limit) = gpu_limit(rec) {
        right = pill(p, right, cy, &capitalised(limit), format, th().yellow)? - 6.0;
    }
    let cap = rec.s("cap").map(|c| format!("{c} fps cap"));
    let (label, color) = match verdict {
        "frame cap" => (cap.as_deref().unwrap_or("Frame cap"), th().dim),
        "vsync" => ("VSync", th().dim),
        "GPU bound" => (verdict, gpu_color()),
        "CPU bound" => (verdict, cpu_color()),
        _ => ("Balanced", th().dim),
    };
    pill(p, right, cy, label, format, color)?;
    Ok(())
}

fn capitalised(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or(String::new(), |c| c.to_uppercase().chain(chars).collect())
}

/// The presentation mode with the variable refresh in brackets. `off` says so too while the display could
/// but doesn't.
pub fn mode_text(rec: &Record, mode: &str, off: bool) -> String {
    match rec.s("vrr") {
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
        p.text(title, &g.f_head, PAD, HEAD_CY, th().fg)?;
    }
    if let Some((s, color)) = right {
        p.text_right(s, &g.f_unit, w - PAD, HEAD_CY, color)?;
    }
    if let Some(status) = rec.s("status") {
        p.text(status, &g.f_small, PAD, 40.0 + (h - 40.0) / 2.0, th().dim)?;
        return Ok(false);
    }
    Ok(true)
}

/// The corners of a graph's box.
pub const PLOT_RADIUS: f32 = 10.0;

/// A round distance (ms) between gridlines of a graph `height` px tall that goes up to `top`: the smallest
/// that leaves room for their names.
fn grid_step(top: f32, height: f32) -> f32 {
    let unit = 10.0f32.powf(top.log10().floor() - 1.0);
    [1.0, 2.0, 3.0, 5.0, 10.0, 20.0, 30.0, 50.0].into_iter().map(|m| m * unit).find(|s| s / top * height >= 22.0).unwrap_or(top)
}

/// Writes the time of the tallest of `spikes` (x, ms) beside where it runs out of the top of the graph, on the
/// side where no other one is in the way.
pub unsafe fn spike_label(p: &Painter, plot: D2D_RECT_F, spikes: &[(f32, f32)], color: u32) -> Result<()> {
    let Some(&(x, ms)) = spikes.iter().max_by(|a, b| a.1.total_cmp(&b.1)) else { return Ok(()) };
    let text = if ms < 100.0 { format!("{ms:.1} ms") } else { format!("{ms:.0} ms") };
    let g = p.gfx;
    let reach = p.width(&text, &g.f_unit)? + 12.0;
    let taken = |from: f32, to: f32| from < plot.left || to > plot.right || spikes.iter().any(|s| s.0 != x && s.0 > from && s.0 < to);
    let left = if taken(x, x + reach) && !taken(x - reach, x) { x - reach + 4.0 } else { (x + 8.0).min(plot.right - reach) };
    // On a backing of its own, so no gridline runs through it.
    p.rounded(rect(left - 4.0, plot.top + 2.0, left + reach - 8.0, plot.top + 18.0), 5.0, th().section, 0.9)?;
    p.text(&text, &g.f_unit, left, plot.top + 10.0, color)?;
    Ok(())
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
        let name = if step < 1.0 { format!("{v:.1} ms") } else { format!("{v:.0} ms") };
        p.text(&name, &p.gfx.f_unit, plot.left + 12.0, y, th().dim)?;
    }
    Ok(())
}

/// A name and its value on one line, `value` in `color`, with a unit after it. Returns the right edge.
pub unsafe fn labelled(p: &Painter, x: f32, cy: f32, label: &str, value: &str, unit: &str, color: u32) -> Result<f32> {
    let g = p.gfx;
    let x = p.text(label, &g.f_small, x, cy, th().dim)?;
    let x = p.text(value, &g.f_text, x + 8.0, cy, color)?;
    p.text(unit, &g.f_unit, x + 4.0, cy + 0.5, th().comment)
}

/// Like `labelled`, but ending at `right`. Returns the left edge.
pub unsafe fn labelled_right(p: &Painter, right: f32, cy: f32, label: &str, value: &str, unit: &str, color: u32) -> Result<f32> {
    let g = p.gfx;
    let x = p.text_right(unit, &g.f_unit, right, cy + 0.5, th().comment)? - 4.0;
    let x = p.text_right(value, &g.f_text, x, cy, color)?;
    p.text_right(label, &g.f_small, x - 8.0, cy, th().dim)
}

/// A figure under its name, for a row of them: the name small, the value larger below.
pub unsafe fn stat(p: &Painter, x: f32, top_cy: f32, name: &str, value: Option<String>, unit: &str, color: u32) -> Result<()> {
    let g = p.gfx;
    p.text(name, &g.f_small, x, top_cy, th().dim)?;
    match value {
        Some(v) => {
            let x = p.text(&v, &g.f_head, x, top_cy + 20.0, color)?;
            p.text(unit, &g.f_unit, x + 4.0, top_cy + 21.0, th().comment)?;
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
    p.text(name, &g.f_text, x, cy, th().dim)?;
    let right = x0 + cw;
    match value {
        Some(v) => {
            let x = p.text_right("ms", &g.f_unit, right, cy + 0.5, th().comment)?;
            p.text_right(&format!("{v:.2}"), &g.f_text, x - 4.0, cy, th().fg)?;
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
    let per_px = 1000.0 * TICKS_PER_MS / SCROLL;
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

    #[test]
    fn gridlines_fall_on_round_times() {
        for (top, height, step) in [(1.0, 192.0, 0.2), (13.9, 114.0, 3.0), (13.9, 192.0, 2.0), (33.3, 114.0, 10.0), (444.0, 114.0, 100.0)] {
            assert!((grid_step(top, height) - step).abs() < 1e-3 * step, "{top}: {}", grid_step(top, height));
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
