//! The latency widget.

use crate::overlay::gfx::Gfx;
use crate::overlay::history::{History, LAT_CPU, LAT_GPU, LAT_SCAN, Record};
use crate::overlay::names::{cpu_name, gpu_name};
use crate::overlay::painter::Painter;
use crate::overlay::style::{cpu_color, gpu_color, rect, rgb, th};
use crate::overlay::widget::{bottleneck, cell, HEAD_CY, lost_notice, PAD, pill, PLOT_RADIUS, SCALE_FADE, scroll_points, swatch, tallest, time_scale, view_end, widget_frame};
use kasumi::design::{bright, soft};
use kasumi::config::Config;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Dxgi::DXGI_PRESENT;
use windows::core::Result;

/// The stages of a frame, each in its own colour of the theme: (label, colour). Present has no line
/// in the graph (it is a short span), only its number and its part of the latency bar.
pub fn stage_colors() -> [(&'static str, u32); 4] {
    [("Simulation", th().simulation()), ("Render submit", th().submit()), ("Present", th().present()), ("To screen", th().to_screen())]
}

/// The lines of the latency graph: series, colour, strength of the fill. Three that say where the time
/// goes; the shorter stages are in the figures and the bar under it.
pub fn span_series() -> [(usize, u32, f32); 3] {
    [(LAT_SCAN, stage_colors()[3].1, 0.0), (LAT_CPU, cpu_color(), 0.22), (LAT_GPU, gpu_color(), 0.3)]
}

/// The GPU or CPU in the header: its colour, its name and the frame rate it could reach. Returns its right
/// edge.
pub unsafe fn part(p: &Painter, x: f32, name: &str, busy_ms: Option<f32>, color: u32) -> Result<f32> {
    let g = p.gfx;
    let x = p.text(name, &g.f_text, swatch(p, x, HEAD_CY, color)?, HEAD_CY, soft())?;
    let Some(ms) = busy_ms else { return Ok(x) };
    let x = p.text(&format!("{:.0}", 1000.0 / ms), &g.f_head, x + 10.0, HEAD_CY, bright())?;
    p.text("fps", &g.f_text, x + 4.0, HEAD_CY + 0.7, soft())
}

/// The latency graph layer's rect in widget coordinates: the graph's box.
pub fn latency_graph_rect(w: f32) -> D2D_RECT_F {
    rect(PAD, 46.0, w - PAD, 238.0)
}

/// The latency widget's scrolling graph alone, in its own composition layer.
pub unsafe fn draw_latency_graph(gfx: &Gfx, hist: &mut History, w: f32, h: f32, cfg: &Config) -> Result<()> {
    let p = Painter::new(gfx, cfg.opacity);
    gfx.dc.BeginDraw();
    gfx.dc.Clear(Some(&rgb(0, 0.0)));
    // The graph fills its box edge to edge.
    let plot = rect(0.0, 0.0, w, h);
    p.rounded(plot, PLOT_RADIUS, th().section, 0.6 * cfg.opacity)?;

    // The lines scroll with the clock, as in the other graphs.
    let newest = span_series().iter().filter_map(|s| hist.lat[s.0].back()).map(|f| f.0).max();
    let end = view_end(&mut hist.lat_end, newest, hist.lat_lag);
    let (mut lines, top) = {
        let mut scratch = gfx.scratch.borrow_mut();
        let s = &mut *scratch;
        s.sorted.clear();
        for (i, ..) in span_series() {
            scroll_points(&hist.lat[i], end, plot, &mut s.slice_max, &mut s.lines[i]);
            // What is still in sight, so the scale goes back down once a spike has faded out.
            s.sorted.extend(s.lines[i].iter().filter(|p| p.X > SCALE_FADE.0).map(|p| p.Y));
        }
        // Scale: roomy for what nearly every frame stays under, and tall enough for the longest.
        s.sorted.sort_by(f32::total_cmp);
        let usual = s.sorted.get(s.sorted.len() * 9 / 10).copied().unwrap_or(0.0);
        let top = hist.lat_scale.fit((usual * 1.5).max(tallest(&s.sorted)).max(1.0), h);
        (std::mem::take(&mut s.lines), top)
    };
    let y = |v: f32| plot.bottom - (v / top).clamp(0.0, 1.0) * (plot.bottom - plot.top);
    for line in lines.iter_mut() {
        for point in line.iter_mut() {
            point.Y = y(point.Y);
        }
    }
    time_scale(&p, plot, top)?;
    let drawn = p.clipped_fade_in(plot, PLOT_RADIUS, SCALE_FADE.0, SCALE_FADE.1, || {
        for (i, color, fill) in span_series() {
            p.curve(plot, &lines[i], color, fill)?;
        }
        Ok(())
    });
    gfx.scratch.borrow_mut().lines = lines;
    drawn?;
    gfx.dc.EndDraw(None, None)?;
    gfx.swapchain.Present(0, DXGI_PRESENT(0)).ok()?;
    Ok(())
}

/// Latency: the GPU and CPU with the frame rate each could reach on its own; the graph of where a frame's
/// time goes in its own layer (see `draw_latency_graph`); under it the times, each after its line's
/// colour, and a bar of the latency's parts.
pub unsafe fn draw_latency(gfx: &Gfx, rec: &Record, w: f32, h: f32, cfg: &Config) -> Result<bool> {
    let p = Painter::new(gfx, cfg.opacity);
    let g = gfx;
    gfx.dc.BeginDraw();
    gfx.dc.Clear(Some(&rgb(0, 0.0)));
    let gpu_ms = rec.f("gpu_ms").filter(|v| *v > 0.0);
    let cpu_ms = rec.f("cpu_ms").filter(|v| *v > 0.0);
    if widget_frame(&p, rec, "", None, w, h, cfg)? {
        // Header: the GPU and CPU, each with the fps it could reach on its own (1000 / busy ms).
        let x = part(&p, PAD, &gpu_name(rec.s("gpu_name")), gpu_ms, gpu_color())?;
        part(&p, x + 24.0, cpu_name(), cpu_ms, cpu_color())?;

        // What sets the frame rate, on the right of the header row.
        if let Some(notice) = lost_notice(rec) {
            pill(&p, w - PAD, HEAD_CY, notice, &g.f_note, th().orange)?;
        } else {
            bottleneck(&p, rec, w - PAD, HEAD_CY)?;
        }

        // The numbers under the graph, in the colours of the lines: the stages of a frame, how long
        // the GPU takes after Present, the whole frame and how old the input is.
        let gutter = 36.0;
        let cw = (w - 2.0 * PAD - 2.0 * gutter) / 3.0;
        let ms = |k: &str| rec.f(k).filter(|v| *v > 0.0);
        let total = match (rec.f("lat"), rec.f("to_screen")) {
            (Some(l), ts) => Some(l + ts.unwrap_or(0.0)),
            (None, ts) => ts,
        };
        // Simulation, render submit, present and input age come from NVIDIA Reflex markers: a game
        // without Reflex never reports them, so their cells are left out rather than shown as dashes.
        let reflex = ms("t_sim").is_some() || ms("t_submit").is_some() || ms("t_present").is_some();
        let s = stage_colors();
        // The parts of the bar and the lines of the graph first, then what is measured across them.
        let cells: Vec<(&str, u32, Option<f32>)> = [
            (s[0].0, s[0].1, ms("t_sim"), true),
            (s[1].0, s[1].1, ms("t_submit"), true),
            (s[2].0, s[2].1, ms("t_present"), true),
            ("Render", s[0].1, ms("lat"), false),
            (s[3].0, s[3].1, ms("to_screen"), false),
            ("GPU busy", gpu_color(), gpu_ms, false),
            ("CPU busy", cpu_color(), cpu_ms, false),
            ("GPU latency", th().gpu_latency(), ms("gpu_lat"), false),
            ("Total latency", bright(), total, false),
            ("PC latency", th().comment, ms("pc_lat"), false),
            // Without that, an estimate from Windows' own input events: a dash while there is no input, so its place
            // never stands empty.
            ("Input (est.)", th().comment, ms("input_lat"), false),
        ]
        .into_iter()
        // Render (the frame up to present) stands in for the three Reflex stages when they are missing.
        .filter(|c| if reflex { c.0 != "Render" } else { !c.3 })
        // The estimate stands in for PC latency until that is known: one of the two, there is room for nine.
        .filter(|c| c.0 != "PC latency" || c.2.is_some())
        .filter(|c| c.0 != "Input (est.)" || ms("pc_lat").is_none())
        // Time to screen is not known for every way of presenting: left out then.
        .filter(|c| c.0 != "To screen" || c.2.is_some())
        .map(|(n, c, v, _)| (n, c, v))
        .collect();
        for (i, (name, color, value)) in cells.iter().copied().enumerate() {
            cell(&p, PAD + (i % 3) as f32 * (cw + gutter), cw, 268.0 + (i / 3) as f32 * 24.0, name, color, value)?;
        }
        // The note fills what the cells leave of the last line.
        if !reflex {
            let x = PAD + (cells.len() % 3) as f32 * (cw + gutter);
            p.text("Reflex games also show render stages and PC latency.", &g.f_text, x, 316.0, soft())?;
        }
        // A bar of the latency's parts across the bottom, in the same colours, each as its share of
        // their sum, with no text (the cells above name and time them): the stages with Reflex; without it, the frame up
        // to present (render) and time to screen.
        let bar = rect(PAD, 340.0, w - PAD, 348.0);
        let parts: Vec<(&str, u32, Option<f32>)> = if reflex {
            vec![(s[0].0, s[0].1, ms("t_sim")), (s[1].0, s[1].1, ms("t_submit")), (s[2].0, s[2].1, ms("t_present")), (s[3].0, s[3].1, ms("to_screen"))]
        } else {
            vec![("Render", s[0].1, ms("lat")), (s[3].0, s[3].1, ms("to_screen"))]
        };
        let shown: Vec<(&str, u32, f32)> = parts.into_iter().filter_map(|(n, c, v)| v.map(|v| (n, c, v))).collect();
        let sum: f32 = shown.iter().map(|p| p.2).sum();
        if sum > 0.0 {
            p.clipped(bar, 4.0, || {
                let mut x = bar.left;
                for (_, color, v) in shown {
                    let bw = v / sum * (bar.right - bar.left);
                    p.rounded(rect(x, bar.top, x + bw, bar.bottom), 0.0, color, 1.0)?;
                    x += bw;
                }
                Ok(())
            })?;
        } else {
            p.rounded(bar, 4.0, th().divider, 0.7)?;
        }
    }
    gfx.dc.EndDraw(None, None)?;
    gfx.swapchain.Present(0, DXGI_PRESENT(0)).ok()?;
    Ok(false)
}
