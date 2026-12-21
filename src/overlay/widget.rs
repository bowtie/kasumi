//! Pieces more than one widget draws: the frame, the frame-time graph, labelled figures.

use std::collections::VecDeque;
use crate::overlay::history::{GRAPH_SPAN, GRAPH_STEP, History, now_ticks, Record, slice_maxima};
use crate::overlay::painter::Painter;
use crate::overlay::style::{pt, rect, th};
use kasumi::config::{Config, PANEL_RADIUS};
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::core::Result;
use windows_numerics::Vector2;

pub const PAD: f32 = 14.0;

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
    // The view trails the clock by the data lag, and never moves backwards: if the lag estimate rises
    // (data arrived later than expected), the view pauses instead of jumping back, so it cannot rubber-band.
    let view_end = (now_ticks() as f64 - hist.lag).max(hist.view_end);
    hist.view_end = view_end;
    let view_start = view_end - GRAPH_SPAN;
    let mut scratch = p.gfx.scratch.borrow_mut();
    let s = &mut *scratch;
    slice_maxima(
        hist.frames.iter().copied().filter(|&(t, _)| (t as f64) > view_start - 2.0 * slice),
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
    let pts = std::mem::take(&mut s.points);
    let marks = std::mem::take(&mut s.slice_max);
    drop(scratch);
    // Points just outside the view keep the curve continuous at the edges; the clip hides them.
    p.gfx.dc.PushAxisAlignedClip(&r, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
    let mut result = p.curve(r, &pts, th().blue);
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
    p.gfx.dc.PopAxisAlignedClip();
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

/// The verdict with the GPU's limit after it.
pub fn with_limit(verdict: &str, limit: Option<&str>) -> String {
    limit.map_or(verdict.to_string(), |l| format!("{verdict} · {l}"))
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

/// Shown in place of the presentation mode while Windows drops tracing events: the figures are then
/// missing frames.
pub fn lost_notice(rec: &Record) -> Option<&'static str> {
    (rec.s("lost") == Some("1")).then_some("Windows lost data")
}

/// The background and title row shared by the widgets. Returns false when there is no game data to
/// draw (the waiting text is drawn instead).
pub unsafe fn widget_frame(p: &Painter, rec: &Record, title: &str, right: Option<(&str, u32)>, w: f32, h: f32, cfg: &Config) -> Result<bool> {
    let g = p.gfx;
    p.rounded(rect(0.0, 0.0, w, h), PANEL_RADIUS, th().panel, cfg.opacity)?;
    if !title.is_empty() {
        p.text(title, &g.f_head, PAD, 22.0, th().blue)?;
    }
    if let Some((s, color)) = right {
        p.text_right(s, &g.f_unit, w - PAD, 22.0, color)?;
    }
    p.divider(PAD, w - PAD, 40.0)?;
    if let Some(status) = rec.s("status") {
        p.text(status, &g.f_small, PAD, 40.0 + (h - 40.0) / 2.0, th().dim)?;
        return Ok(false);
    }
    Ok(true)
}

/// The area between a line and `bottom`, filled with a colour.
pub unsafe fn fill_under(p: &Painter, pts: &[Vector2], bottom: f32, hex: u32, alpha: f32) -> Result<()> {
    if pts.len() < 2 {
        return Ok(());
    }
    let geo = p.gfx.factory.CreatePathGeometry()?;
    let sink = geo.Open()?;
    sink.BeginFigure(pt(pts[0].X, bottom), D2D1_FIGURE_BEGIN_FILLED);
    sink.AddLines(pts);
    sink.AddLine(pt(pts[pts.len() - 1].X, bottom));
    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
    sink.Close()?;
    let top = pts.iter().map(|v| v.Y).fold(bottom, f32::min);
    p.gfx.dc.FillGeometry(&geo, &p.fade(hex, top, bottom, alpha)?, None);
    Ok(())
}

/// A horizontal gridline across `x0..x1` at `y`.
pub unsafe fn gridline(p: &Painter, x0: f32, x1: f32, y: f32, alpha: f32) -> Result<()> {
    p.gfx.dc.DrawLine(pt(x0, y), pt(x1, y), &p.brush(th().divider, alpha)?, 1.0, None);
    Ok(())
}

/// A caption and its value, `value` in `color`, with a unit after it. Returns the right edge.
pub unsafe fn labelled(p: &Painter, x: f32, cy: f32, label: &str, value: &str, unit: &str, color: u32) -> Result<f32> {
    let g = p.gfx;
    let x = p.text(label, &g.f_text, x, cy, th().dim)?;
    let x = p.text(value, &g.f_text, x + 8.0, cy, color)?;
    if unit.is_empty() { Ok(x) } else { p.text(unit, &g.f_unit, x + 4.0, cy + 0.5, th().dim) }
}

/// Like `labelled`, but ending at `right`. Returns the left edge.
pub unsafe fn labelled_right(p: &Painter, right: f32, cy: f32, label: &str, value: &str, unit: &str, color: u32) -> Result<f32> {
    let g = p.gfx;
    let x = if unit.is_empty() { right } else { p.text_right(unit, &g.f_unit, right, cy + 0.5, th().dim)? - 4.0 };
    let x = p.text_right(value, &g.f_text, x, cy, color)?;
    p.text_right(label, &g.f_text, x - 8.0, cy, th().dim)
}

/// A name on the left of a column cell and its value on the right, `cw` wide, with a unit.
pub unsafe fn cell(p: &Painter, x0: f32, cw: f32, cy: f32, name: &str, name_color: u32, value: &str, unit: &str, color: u32) -> Result<()> {
    let g = p.gfx;
    p.text(name, &g.f_text, x0, cy, name_color)?;
    let x = p.text_right(unit, &g.f_unit, x0 + cw - 10.0, cy + 0.5, th().dim)?;
    p.text_right(value, &g.f_text, x - 4.0, cy, color)?;
    Ok(())
}

/// One point per frame, as RTSS draws its graphs: the newest `GRAPH_STEP`-px-apart frames that have
/// already reached `edge` (100 ns units), the newest at the right edge of `plot`. Frames come in about
/// 30 times a second in batches; revealing each one when the clock passes its time, and scrolling by
/// whole frames, moves the line one step per frame instead of a batch at a time. X is in pixels, Y is
/// still the value.
pub fn frame_points(points: &VecDeque<(i64, f32)>, edge: i64, plot: D2D_RECT_F, out: &mut Vec<Vector2>) {
    out.clear();
    let n = (((plot.right - plot.left) / GRAPH_STEP) as usize + 1).max(2);
    let shown = points.iter().rposition(|p| p.0 <= edge).map_or(0, |i| i + 1);
    let first = shown.saturating_sub(n);
    for (k, p) in points.range(first..shown).enumerate() {
        out.push(pt(plot.right - (shown - first - 1 - k) as f32 * GRAPH_STEP, p.1));
    }
}
