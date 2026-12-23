//! The frame pacing widget.

use crate::overlay::gfx::Gfx;
use std::collections::VecDeque;
use crate::overlay::history::{History, LOW_CUTOFFS, Record, TICKS_PER_MS};
use crate::overlay::painter::Painter;
use crate::overlay::style::{cpu_color, gpu_color, load_color, lows_color, rect, rgb, th};
use crate::overlay::surface::refresh_hz;
use crate::overlay::widget::{HEAD_CY, labelled, labelled_right, lost_notice, mode_text, PAD, PLOT_RADIUS, SCALE_FADE, scroll_points, stat, tallest, time_scale, view_end, widget_frame};
use kasumi::design::{bright, soft};
use kasumi::config::Config;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Dxgi::DXGI_PRESENT;
use windows::core::Result;

/// How far back the figures under the graph go: about what it shows.
const FIGURES_SECS: i64 = 2;

/// Where the frames of the last `secs` seconds start, counted from the newest one, so a halted game keeps its figures.
fn last_seconds(frames: &VecDeque<(i64, f32)>, secs: i64) -> usize {
    let from = frames.back().map_or(0, |f| f.0) - secs * 1000 * TICKS_PER_MS as i64;
    frames.partition_point(|f| f.0 <= from)
}

/// The pacing graph's rect in widget coordinates: it fills its box edge to edge.
pub fn pacing_plot(w: f32) -> D2D_RECT_F {
    rect(PAD, 168.0, w - PAD - 88.0 - 8.0, 282.0)
}

/// The frame time (ms) pacing is held against: the frame cap's when there is one, else the display's.
pub fn pacing_target(rec: &Record, game_mon: Option<(i32, i32, i32, i32)>) -> f32 {
    1000.0 / rec.f("cap").filter(|c| *c > 0.0).unwrap_or_else(|| refresh_hz(game_mon))
}

/// What the pacing graph shows at least (ms), and what its variation is held against: twice the target, doubled
/// for as long as the usual frame of a slower game would run into it.
fn pacing_span(rec: &Record, hist: &History, game_mon: Option<(i32, i32, i32, i32)>) -> f32 {
    let mut last = [0.0f32; 120];
    let n = hist.pframes.len().min(last.len());
    for (slot, f) in last.iter_mut().zip(hist.pframes.iter().rev()) {
        *slot = f.1;
    }
    let usual = if n > 0 { *last[..n].select_nth_unstable_by(n / 2, f32::total_cmp).1 } else { 0.0 };
    fit_top(2.0 * pacing_target(rec, game_mon), usual)
}

fn fit_top(mut top: f32, usual: f32) -> f32 {
    while top > 0.0 && usual.is_finite() && usual * 1.25 > top {
        top *= 2.0;
    }
    top
}

/// The pacing widget's scrolling plot and its scale, in its own composition layer (transparent elsewhere).
pub unsafe fn draw_pacing_graph(gfx: &Gfx, rec: &Record, hist: &mut History, w: f32, h: f32, cfg: &Config, game_mon: Option<(i32, i32, i32, i32)>) -> Result<()> {
    let p = Painter::new(gfx, cfg.opacity);
    let plot = rect(0.0, 0.0, w, h);
    gfx.dc.BeginDraw();
    gfx.dc.Clear(Some(&rgb(0, 0.0)));
    let count = hist.pframes.len().min(120);
    if count >= 2 {
        let end = view_end(&mut hist.pacing_end, hist.pframes.back().map(|f| f.0), hist.lag);
        let mut pts = {
            let mut scratch = gfx.scratch.borrow_mut();
            let scratch = &mut *scratch;
            scroll_points(&hist.pframes, end, plot, &mut scratch.slice_max, &mut scratch.points);
            std::mem::take(&mut scratch.points)
        };
        // What is still in sight, so the scale goes back down once a spike has faded out.
        let longest = pts.iter().filter(|p| p.X > SCALE_FADE.0).map(|p| p.Y).fold(0.0, f32::max);
        let top = hist.pacing_scale.fit(pacing_span(rec, hist, game_mon).max(tallest(&[longest])), h);
        for point in pts.iter_mut() {
            point.Y = plot.bottom - (point.Y / top).clamp(0.0, 1.0) * (plot.bottom - plot.top);
        }
        time_scale(&p, plot, top)?;
        let drawn = p.clipped_fade_in(plot, PLOT_RADIUS, SCALE_FADE.0, SCALE_FADE.1, || p.curve(plot, &pts, th().pacing_graph(), 0.5));
        gfx.scratch.borrow_mut().points = pts;
        drawn?;
    }
    gfx.dc.EndDraw(None, None)?;
    gfx.swapchain.Present(0, DXGI_PRESENT(0)).ok()?;
    Ok(())
}

/// Frame pacing, measured as Special K does: the average and the lows, a row of figures, then the last
/// 2 seconds as a line (its own layer, see `draw_pacing_graph`) on a scale of at least twice the target frame
/// time, with GPU and CPU gauges, and the variation (largest minus smallest frame time, and in frames).
pub unsafe fn draw_pacing(gfx: &Gfx, rec: &Record, hist: &mut History, w: f32, h: f32, cfg: &Config, game_mon: Option<(i32, i32, i32, i32)>) -> Result<bool> {
    let p = Painter::new(gfx, cfg.opacity);
    let g = gfx;
    gfx.dc.BeginDraw();
    gfx.dc.Clear(Some(&rgb(0, 0.0)));
    let shown = widget_frame(&p, rec, "Frame pacing", None, w, h, cfg)?;
    // Title row, right to left: how frames reach the screen (orange when DWM composes them) and the API,
    // spaced apart. The time to screen is in the latency widget.
    let lost = lost_notice(rec);
    if shown && let Some(notice) = lost {
        p.text_right(notice, &g.f_text, w - PAD, HEAD_CY, th().orange)?;
    } else if shown && let Some(mode) = rec.s("mode") {
        let mode = mode_text(rec, mode, true);
        let x = p.text_right(&mode, &g.f_text, w - PAD, HEAD_CY, if rec.s("mode_ok") == Some("1") { soft() } else { th().orange })? - 16.0;
        // Left out (the panel names it too) when there is no room beside the title.
        if let Some(api) = rec.s("api") && x - p.width(api, &g.f_text)? >= PAD + p.width("Frame pacing", &g.f_head)? + 12.0 {
            p.text_right(api, &g.f_text, x, HEAD_CY, soft())?;
        }
    }
    if shown {
        // The frames in the graph: their average and their spread.
        let start = last_seconds(&hist.pframes, FIGURES_SECS);
        let count = hist.pframes.len() - start;
        let (mut sum, mut lo, mut hi) = (0.0f32, f32::MAX, 0.0f32);
        for &(_, v) in hist.pframes.range(start..) {
            sum += v;
            lo = lo.min(v);
            hi = hi.max(v);
        }
        let avg_ms = if count == 0 { 0.0 } else { sum / count as f32 };
        let spread = if count == 0 { 0.0 } else { hi - lo };
        let span = pacing_span(rec, hist, game_mon);
        let rel = if span > 0.0 { spread / span } else { 0.0 };
        let frames = if avg_ms > 0.0 { spread / avg_ms } else { 0.0 };
        let fps = if avg_ms > 0.0 { 1000.0 / avg_ms } else { 0.0 };
        // The average leads, with how long it covers under it; the lows beside it as slim bars against it.
        let ring = hist.lows(LOW_CUTOFFS);
        let avg = ring.avg_fps.or(rec.f("fps")).unwrap_or(0.0);
        let x = p.text(&format!("{avg:.1}"), &g.f_mid, PAD, 68.0, bright())?;
        p.text("avg fps", &g.f_text, x + 8.0, 72.0, soft())?;
        p.text(&format!("last {:.0} seconds", ring.span_secs), &g.f_text, PAD, 93.0, soft())?;
        for (i, cy) in [66.0f32, 92.0].into_iter().enumerate() {
            let left = p.text(&format!("{}% low", LOW_CUTOFFS[i]), &g.f_text, PAD + 190.0, cy, soft())?.max(PAD + 260.0);
            let low = ring.lows[i];
            let color = low.map_or(th().comment, |low| lows_color(low, avg, i == 0));
            let frac = low.map_or(0.0, |low| if avg > 0.0 { low / avg } else { 0.0 });
            p.bar(rect(left + 8.0, cy - 2.5, w - PAD - 64.0, cy + 2.5), frac, if color == bright() { th().pacing_graph() } else { color })?;
            p.text_right(&low.map_or("–".to_string(), |low| format!("{low:.1}")), &g.f_head, w - PAD, cy, color)?;
        }

        // The figures that are read one at a time, each under its name and always in the same place.
        let latency = match (rec.f("lat"), rec.f("to_screen")) {
            (Some(lat), ts) => Some(lat + ts.unwrap_or(0.0)),
            (None, ts) => ts,
        };
        let warn = |on: bool| if on { th().yellow } else { bright() };
        let (stutter, dropped) = (ring.stutter, rec.f("dropped"));
        let stats = [
            ("Frame time", (count > 0).then(|| format!("{avg_ms:.2}")), "ms", bright()),
            ("Latency", latency.map(|v| format!("{v:.1}")), "ms", bright()),
            ("Stutter", stutter.map(|v| format!("{v:.1}")), "%", warn(stutter.is_some_and(|v| v >= 1.0))),
            ("Anim error", rec.f("anim").map(|v| format!("{v:.1}")), "ms", bright()),
            ("Dropped", dropped.map(|v| format!("{v:.0}")), "/s", warn(dropped.is_some_and(|v| v > 0.0))),
        ];
        let step = (w - 2.0 * PAD) / stats.len() as f32;
        for (i, (name, value, unit, color)) in stats.into_iter().enumerate() {
            stat(&p, PAD + i as f32 * step, 124.0, name, value, unit, color)?;
        }

        // The graph's box (its own layer draws the line and the scale).
        let panel = pacing_plot(w);
        p.rounded(panel, PLOT_RADIUS, th().section, 0.6 * cfg.opacity)?;
        // GPU and CPU load: bars that fill from the bottom, the value above and the name below. The GPU
        // bar is hidden while its load reads 0, as Special K's is.
        for (i, (label, key)) in [("GPU", "gpu_util"), ("CPU", "cpu_pct")].into_iter().enumerate() {
            let load = rec.f(key);
            if key == "gpu_util" && load.is_none_or(|l| l <= 0.0) {
                continue;
            }
            let cx = panel.right + 8.0 + 22.0 + i as f32 * 44.0;
            let col = rect(cx - 4.0, panel.top + 24.0, cx + 4.0, panel.bottom - 24.0);
            let s = load.map_or("–".to_string(), |l| format!("{l:.0}%"));
            let sw = p.width(&s, &g.f_text)?;
            p.text(&s, &g.f_text, cx - sw / 2.0, panel.top + 9.0, load.map_or(th().comment, |l| if i == 0 { bright() } else { load_color(l) }))?;
            p.rounded(col, 4.0, th().divider, 0.7)?;
            if let Some(load) = load.filter(|l| *l > 0.0) {
                let height = ((load / 100.0).min(1.0) * (col.bottom - col.top)).max(8.0);
                p.rounded(rect(col.left, col.bottom - height, col.right, col.bottom), 4.0, [gpu_color(), cpu_color()][i], 1.0)?;
            }
            let lw = p.width(label, &g.f_text)?;
            p.text(label, &g.f_text, cx - lw / 2.0, panel.bottom - 9.0, soft())?;
        }
        // What the graph shows, in figures: the spread of its frames and their frame rate.
        let color = if rel >= 0.5 { th().red } else if rel >= 0.25 { th().yellow } else { bright() };
        let x = labelled(&p, PAD, 304.0, "Variation", &format!("{spread:.1}"), "ms", color)?;
        p.text(&format!("± {frames:.1} frames"), &g.f_text, x + 12.0, 304.0, soft())?;
        labelled_right(&p, w - PAD, 304.0, &format!("Last {FIGURES_SECS} seconds"), &format!("{fps:.1}"), "fps", bright())?;
    }
    gfx.dc.EndDraw(None, None)?;
    gfx.swapchain.Present(0, DXGI_PRESENT(0)).ok()?;
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_game_fits_the_scale() {
        assert_eq!(fit_top(16.0, 7.0), 16.0);
        assert_eq!(fit_top(16.0, 16.0), 32.0);
        assert_eq!(fit_top(16.0, 300.0), 512.0);
        assert_eq!(fit_top(0.0, 300.0), 0.0);
    }

    #[test]
    fn the_figures_cover_two_seconds_at_any_frame_rate() {
        for (ms, frames) in [(2i64, 1000), (10, 200), (500, 4)] {
            let q: VecDeque<(i64, f32)> = (0..2000).map(|i| (i * ms * 10_000, ms as f32)).collect();
            assert_eq!(q.len() - last_seconds(&q, 2), frames, "{ms} ms");
        }
        assert_eq!(last_seconds(&VecDeque::new(), 2), 0);
    }
}
