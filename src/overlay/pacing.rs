//! The frame pacing widget.

use crate::overlay::gfx::Gfx;
use crate::overlay::history::{History, LOW_CUTOFFS, now_ticks, Record};
use crate::overlay::painter::Painter;
use crate::overlay::style::{heat, rect, rgb, th};
use crate::overlay::surface::refresh_hz;
use crate::overlay::widget::{fill_under, frame_points, gridline, labelled, labelled_right, lost_notice, mode_text, PAD, widget_frame};
use kasumi::config::Config;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Dxgi::DXGI_PRESENT;
use windows::core::Result;

/// The pacing graph's panel in widget coordinates.
pub fn pacing_panel(w: f32) -> D2D_RECT_F {
    rect(PAD, 168.0, w - PAD - 88.0 - 8.0, 282.0)
}

/// The pacing graph's plot rect in widget coordinates.
pub fn pacing_plot(w: f32) -> D2D_RECT_F {
    let panel = pacing_panel(w);
    rect(panel.left + 44.0, panel.top + 10.0, panel.right - 10.0, panel.bottom - 10.0)
}

/// The frame time (ms) pacing is held against: the frame cap's when there is one, else the display's.
pub fn pacing_target(rec: &Record, game_mon: Option<(i32, i32, i32, i32)>) -> f32 {
    1000.0 / rec.f("cap").filter(|c| *c > 0.0).unwrap_or_else(|| refresh_hz(game_mon))
}

/// The pacing widget's scrolling plot alone, in its own composition layer (transparent elsewhere).
pub unsafe fn draw_pacing_graph(gfx: &Gfx, rec: &Record, hist: &mut History, w: f32, h: f32, cfg: &Config, game_mon: Option<(i32, i32, i32, i32)>) -> Result<()> {
    let p = Painter::new(gfx, cfg.opacity);
    let plot = rect(0.0, 0.0, w, h);
    gfx.dc.BeginDraw();
    gfx.dc.Clear(Some(&rgb(0, 0.0)));
    let count = hist.pframes.len().min(120);
    if count >= 2 {
        let start = hist.pframes.len() - count;
        let (mut lo, mut hi) = (f32::MAX, 0.0f32);
        for &(_, v) in hist.pframes.range(start..) {
            lo = lo.min(v);
            hi = hi.max(v);
        }
        let top = 2.0 * pacing_target(rec, game_mon);
        let edge = now_ticks() - hist.lag as i64;
        let color = heat((hi - lo) / top);
        let pts = {
            let mut scratch = gfx.scratch.borrow_mut();
            let pts = &mut scratch.points;
            frame_points(&hist.pframes, edge, plot, pts);
            for point in pts.iter_mut() {
                point.Y = plot.bottom - (point.Y / top).clamp(0.0, 1.0) * (plot.bottom - plot.top);
            }
            std::mem::take(pts)
        };
        let drawn = fill_under(&p, &pts, plot.bottom, color, 0.45).and_then(|_| p.polyline(&pts, color, 1.0, 2.0));
        gfx.scratch.borrow_mut().points = pts;
        drawn?;
    }
    gfx.dc.EndDraw(None, None)?;
    gfx.swapchain.Present(0, DXGI_PRESENT(0)).ok()?;
    Ok(())
}

/// Frame pacing, laid out like Special K's widget and measured the same way: the last 120 frames as a
/// line (its own layer, see `draw_pacing_graph`) against a scale of twice the target frame time (green
/// when steady, red when the spread reaches twice the target), GPU and CPU gauges, the average frame
/// time against its target, the variation (largest minus smallest frame time, and in frames), the lows
/// as bars against the average, and the presentation figures.
pub unsafe fn draw_pacing(gfx: &Gfx, rec: &Record, hist: &mut History, w: f32, h: f32, cfg: &Config, game_mon: Option<(i32, i32, i32, i32)>) -> Result<bool> {
    let p = Painter::new(gfx, cfg.opacity);
    let g = gfx;
    gfx.dc.BeginDraw();
    gfx.dc.Clear(Some(&rgb(0, 0.0)));
    let shown = widget_frame(&p, rec, "Frame pacing", None, w, h, cfg)?;
    // Title row, right to left as Special K's status line: the present latency (present call to on
    // screen), how frames reach the screen (orange when DWM composes them) and the API, spaced apart.
    let lost = lost_notice(rec);
    if shown && let Some(notice) = lost {
        p.text_right(notice, &g.f_text, w - PAD, 22.0, th().orange)?;
    } else if shown && let Some(mode) = rec.s("mode") {
        let mut x = w - PAD;
        if let Some(t) = rec.f("to_screen") {
            x = labelled_right(&p, x, 22.0, "Present", &format!("{t:.2}"), "ms", th().fg)? - 16.0;
        }
        let mode = mode_text(rec, mode, true);
        x = p.text_right(&mode, &g.f_text, x, 22.0, if rec.s("mode_ok") == Some("1") { th().dim } else { th().orange })? - 16.0;
        if let Some(api) = rec.s("api") {
            // Clear of the title: shortened, or left out (the panel names it too), when there is no room.
            let title_end = PAD + p.width("Frame pacing", &g.f_head)? + 8.0;
            let short = api.replace("Direct3D ", "D3D");
            for name in [api, &short] {
                if p.width(name, &g.f_text)? <= x - title_end {
                    p.text_right(name, &g.f_text, x, 22.0, th().fg)?;
                    break;
                }
            }
        }
    }
    if shown {
        // The last 120 frames: their average, spread and the target they are held against.
        let count = hist.pframes.len().min(120);
        let start = hist.pframes.len() - count;
        let (mut sum, mut lo, mut hi) = (0.0f32, f32::MAX, 0.0f32);
        for &(_, v) in hist.pframes.range(start..) {
            sum += v;
            lo = lo.min(v);
            hi = hi.max(v);
        }
        let avg_ms = if count == 0 { 0.0 } else { sum / count as f32 };
        let target = pacing_target(rec, game_mon);
        let spread = if count == 0 { 0.0 } else { hi - lo };
        let top = 2.0 * target;

        // Special K's order: how long the numbers cover and the lows, the averages and latency, then
        // the graph with the gauges, and the variation under it.
        let pct = LOW_CUTOFFS;
        let ring = hist.lows(pct);
        let avg = ring.avg_fps.or(rec.f("fps")).unwrap_or(0.0);
        let secs = ring.span_secs;
        let span = if secs > 3600.0 {
            format!("{:.3} hours", secs / 3600.0)
        } else if secs > 60.0 {
            format!("{:.2} minutes", secs / 60.0)
        } else {
            format!("{secs:.1} seconds")
        };
        p.text(&span, &g.f_text, PAD, 64.0, th().fg)?;
        labelled(&p, PAD, 92.0, "Average FPS:", &format!("{avg:.1}"), "", th().fg)?;
        for (i, cy) in [64.0f32, 92.0].into_iter().enumerate() {
            let label = format!("{}% Low FPS", pct[i]);
            // The bars start clear of the longest text on their left ("Average FPS: 143.0").
            let r = rect(PAD + 170.0, cy - 11.0, w - PAD, cy + 11.0);
            p.rounded(r, 5.0, th().divider, 0.8)?;
            if let Some(low) = ring.lows[i] {
                let ratio = if avg > 0.0 { (low / avg).clamp(0.0, 1.0) } else { 0.0 };
                p.rounded(rect(r.left, r.top, r.left + ratio * (r.right - r.left), r.bottom), 5.0, heat(1.0 - ratio), 0.75)?;
                p.label(&label, &g.f_text, r.left + 9.0, cy, th().fg)?;
                p.label_right(&format!("{low:.2}"), &g.f_text, r.right - 9.0, cy, th().fg)?;
            } else {
                p.label(&label, &g.f_text, r.left + 9.0, cy, th().dim)?;
            }
        }

        // Average frame time against its target, then the render latency and presentation figures.
        let rel = if top > 0.0 { spread / top } else { 0.0 };
        let frames = if avg_ms > 0.0 { spread / avg_ms } else { 0.0 };
        let fps = if avg_ms > 0.0 { 1000.0 / avg_ms } else { 0.0 };
        let x = labelled(&p, PAD, 122.0, "Average frame time:", &format!("{avg_ms:.3}"), "ms", th().fg)?;
        p.text(&format!("target {target:.3}"), &g.f_unit, x + 12.0, 122.5, th().comment)?;
        if let Some(stutter) = ring.stutter {
            let color = if stutter >= 1.0 { th().orange } else { th().fg };
            labelled_right(&p, w - PAD, 122.0, "Stutter:", &format!("{stutter:.1}"), "% of time", color)?;
        }
        let to_screen = rec.f("to_screen");
        if let Some(total) = match (rec.f("lat"), to_screen) {
            (Some(lat), ts) => Some(lat + ts.unwrap_or(0.0)),
            (None, ts) => ts,
        } {
            labelled(&p, PAD, 144.0, "Render latency:", &format!("{total:.1}"), "ms", th().fg)?;
        }
        // Dropped frames and the animation error on the right of the same row, which is otherwise
        // empty, so they never run into the figures on the row under the graph.
        let mut right = w - PAD;
        if let Some(d) = rec.f("dropped").filter(|d| *d > 0.0) {
            right = labelled_right(&p, right, 144.0, "Dropped:", &format!("{d:.0}"), "/s", th().orange)? - 16.0;
        }
        if let Some(a) = rec.f("anim") {
            labelled_right(&p, right, 144.0, "Anim error:", &format!("{a:.2}"), "ms", th().fg)?;
        }

        // Frame-time graph in its own panel, the target and twice the target marked on the left.
        let panel = pacing_panel(w);
        let plot = pacing_plot(w);
        p.rounded(panel, 6.0, th().section, 0.7 * cfg.opacity)?;
        let y = |v: f32| plot.bottom - (v / top).clamp(0.0, 1.0) * (plot.bottom - plot.top);
        for (v, label) in [(0.0, "0".to_string()), (target, format!("{target:.1}")), (top, format!("{top:.1}"))] {
            gridline(&p, plot.left, plot.right, y(v), if v == target { 0.9 } else { 0.5 })?;
            p.text_right(&label, &g.f_unit, plot.left - 8.0, y(v), if v == target { th().dim } else { th().comment })?;
        }
        // GPU and CPU load: bars that fill from the bottom, the value above and the name below. The GPU
        // bar is hidden while its load reads 0, as Special K's is.
        for (i, (label, key)) in [("GPU", "gpu_util"), ("CPU", "cpu_pct")].into_iter().enumerate() {
            let load = rec.f(key);
            if key == "gpu_util" && load.is_none_or(|l| l <= 0.0) {
                continue;
            }
            let cx = panel.right + 8.0 + 22.0 + i as f32 * 44.0;
            let col = rect(cx - 7.0, panel.top + 24.0, cx + 7.0, panel.bottom - 24.0);
            let s = load.map_or("-".to_string(), |l| format!("{l:.0}%"));
            let sw = p.width(&s, &g.f_text)?;
            p.text(&s, &g.f_text, cx - sw / 2.0, panel.top + 11.0, th().fg)?;
            p.rounded(col, 4.0, th().divider, 0.8)?;
            if let Some(load) = load {
                let frac = (load / 100.0).clamp(0.0, 1.0);
                p.rounded(rect(col.left, col.bottom - frac * (col.bottom - col.top), col.right, col.bottom), 4.0, heat(load / 100.0), 1.0)?;
            }
            let lw = p.width(label, &g.f_text)?;
            p.text(label, &g.f_text, cx - lw / 2.0, panel.bottom - 11.0, th().dim)?;
        }
        // The variation under the graph, with the fps and the spread in frames.
        labelled(&p, PAD, 304.0, "Variation:", &format!("{spread:.3}"), "ms", heat(rel))?;
        let r = p.text_right(&format!("± {frames:.1} frames"), &g.f_unit, w - PAD, 304.5, th().comment)?;
        let r = p.text_right("FPS", &g.f_unit, r - 10.0, 304.5, th().dim)?;
        p.text_right(&format!("{fps:.1}"), &g.f_text, r - 5.0, 304.0, th().fg)?;
    }
    gfx.dc.EndDraw(None, None)?;
    gfx.swapchain.Present(0, DXGI_PRESENT(0)).ok()?;
    Ok(false)
}
