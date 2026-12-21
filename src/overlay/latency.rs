//! The latency widget.

use std::time::Instant;
use crate::overlay::gfx::Gfx;
use crate::overlay::history::{ease_rate, History, LAT_CPU, LAT_GPU, LAT_SCAN, LAT_SIM, LAT_SUBMIT, now_ticks, Record};
use crate::overlay::names::{cpu_name, gpu_name};
use crate::overlay::painter::Painter;
use crate::overlay::style::{cpu_color, gpu_color, pt, rect, rgb, th};
use crate::overlay::widget::{cell, fill_under, frame_points, gpu_limit, gridline, lost_notice, PAD, widget_frame, with_limit};
use kasumi::config::Config;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Dxgi::DXGI_PRESENT;
use windows::core::Result;

/// The stages of a frame, each in its own colour of the theme: (label, colour). Present has no line
/// in the graph (it is a short span), only its number and its part of the latency bar.
pub fn stage_colors() -> [(&'static str, u32); 4] {
    [("Simulation", th().blue), ("Render submit", th().magenta), ("Present", th().green), ("To screen", th().yellow)]
}

/// The parts of a frame in the latency graph: label, colour, series, line opacity.
pub fn span_series() -> [(&'static str, u32, usize, f32); 5] {
    let s = stage_colors();
    [
        (s[0].0, s[0].1, LAT_SIM, 0.9),
        (s[1].0, s[1].1, LAT_SUBMIT, 0.9),
        (s[3].0, s[3].1, LAT_SCAN, 0.9),
        ("GPU busy", gpu_color(), LAT_GPU, 0.95),
        ("CPU busy", cpu_color(), LAT_CPU, 0.95),
    ]
}

/// A name and a value in a coloured chip, for the latency widget's header. Returns its right edge.
pub unsafe fn chip(p: &Painter, x: f32, cy: f32, name: &str, value: Option<String>, color: u32) -> Result<f32> {
    let g = p.gfx;
    let nw = p.width(name, &g.f_text)?;
    let vw = match &value {
        Some(v) => p.width(v, &g.f_text)? + 16.0,
        None => 0.0,
    };
    let right = x + nw + 16.0 + vw;
    p.rounded(rect(x, cy - 11.0, right, cy + 11.0), 6.0, color, 0.22)?;
    p.text(name, &g.f_text, x + 8.0, cy, color)?;
    if let Some(v) = value {
        p.rounded(rect(x + nw + 16.0, cy - 11.0, right, cy + 11.0), 6.0, color, 0.55)?;
        p.text(&v, &g.f_text, x + nw + 24.0, cy, th().fg)?;
    }
    Ok(right)
}

/// The latency graph layer's rect in widget coordinates: the full content width at the graph's
/// height, so the axis labels on either side of the plot fit inside the layer.
pub fn latency_graph_rect(w: f32) -> D2D_RECT_F {
    rect(PAD, 54.0, w - PAD, 238.0)
}

/// The latency widget's scrolling plot alone, in its own composition layer. The plot sits inside
/// the layer with 64 px of room for the ms labels on the left and 72 px for the fps labels on the
/// right (see `latency_graph_rect`).
pub unsafe fn draw_latency_graph(gfx: &Gfx, hist: &mut History, w: f32, h: f32, cfg: &Config) -> Result<()> {
    let p = Painter::new(gfx, cfg.opacity);
    let g = gfx;
    gfx.dc.BeginDraw();
    gfx.dc.Clear(Some(&rgb(0, 0.0)));
    let plot = rect(64.0, 0.0, w - 72.0, h);
    p.rounded(plot, 6.0, th().section, 0.5 * cfg.opacity)?;

    // One point per frame, the newest at the right edge, as RTSS draws (see `frame_points`). The
    // newest data trails the clock by the delivery lag; redrawn every refresh.
    let edge = now_ticks() - hist.lag as i64;
    let (mut lines, top) = {
        let mut scratch = gfx.scratch.borrow_mut();
        let s = &mut *scratch;
        for i in 0..5 {
            frame_points(&hist.lat[i], edge, plot, &mut s.lines[i]);
        }
        // Scale: the largest value in view with 12.5% headroom, eased so the graph does not jump.
        let max = s.lines.iter().flatten().map(|p| p.Y).fold(0.0f32, f32::max);
        let target = (max * 1.125).max(1.0);
        let now = Instant::now();
        let ease_dt = hist.spans_top_at.map_or(0.0, |t| now.duration_since(t).as_secs_f32());
        hist.spans_top_at = Some(now);
        let k = ease_rate(0.05, ease_dt);
        hist.spans_top = if hist.spans_top <= 0.0 { target } else { hist.spans_top + (target - hist.spans_top) * k };
        (std::mem::take(&mut s.lines), hist.spans_top)
    };
    let y = |v: f32| plot.bottom - (v / top).clamp(0.0, 1.0) * (plot.bottom - plot.top);
    // GPU and CPU busy over the last second, for the bold levels.
    let recent = |i: usize| -> Option<f32> {
        let (mut sum, mut count) = (0.0f32, 0usize);
        for p in hist.lat[i].iter().filter(|p| (edge - p.0) as f64 <= 1.0e7) {
            sum += p.1;
            count += 1;
        }
        (count > 0).then(|| sum / count as f32)
    };
    let levels = [recent(LAT_GPU), recent(LAT_CPU)];

    // Gridlines: ms on the left, the matching fps on the right.
    for frac in [0.25f32, 0.5, 0.75, 1.0] {
        let v = top * frac;
        gridline(&p, plot.left, plot.right, y(v), 0.45)?;
        p.text_right(&format!("{v:.1} ms"), &g.f_unit, plot.left - 8.0, y(v), th().comment)?;
        p.text(&format!("{:.0} fps", 1000.0 / v), &g.f_unit, plot.right + 8.0, y(v), th().comment)?;
    }

    // Everything in the graph stays inside its box.
    for line in lines.iter_mut() {
        for point in line.iter_mut() {
            point.Y = y(point.Y);
        }
    }
    p.gfx.dc.PushAxisAlignedClip(&plot, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
    // The GPU busy time is shaded down to the axis.
    let drawn = (|| -> Result<()> {
        fill_under(&p, &lines[LAT_GPU], plot.bottom, gpu_color(), 0.28)?;
        for (_, color, i, alpha) in span_series() {
            p.polyline(&lines[i], color, alpha, 1.5)?;
        }
        // The one-second GPU and CPU busy levels as bold lines (their fps is in the header chips).
        for (level, color) in [(levels[0], gpu_color()), (levels[1], cpu_color())] {
            if let Some(lv) = level.filter(|v| *v > 0.0) {
                let ly = y(lv);
                p.gfx.dc.DrawLine(pt(plot.left, ly), pt(plot.right, ly), &p.brush(color, 0.95)?, 3.0, None);
            }
        }
        Ok(())
    })();
    p.gfx.dc.PopAxisAlignedClip();
    gfx.scratch.borrow_mut().lines = lines;
    drawn?;
    gfx.dc.EndDraw(None, None)?;
    gfx.swapchain.Present(0, DXGI_PRESENT(0)).ok()?;
    Ok(())
}

/// Latency, laid out like Special K's: the GPU and CPU with the frame rate each could reach on its
/// own; the graph of where a frame's time goes in its own layer above (see `draw_latency_graph`);
/// under it the stage times in the colours of the lines, GPU latency, the frame total and PC latency,
/// and a bar of the latency's parts.
pub unsafe fn draw_latency(gfx: &Gfx, rec: &Record, w: f32, h: f32, cfg: &Config) -> Result<bool> {
    let p = Painter::new(gfx, cfg.opacity);
    let g = gfx;
    gfx.dc.BeginDraw();
    gfx.dc.Clear(Some(&rgb(0, 0.0)));
    let gpu_ms = rec.f("gpu_ms").filter(|v| *v > 0.0);
    let cpu_ms = rec.f("cpu_ms").filter(|v| *v > 0.0);
    if widget_frame(&p, rec, "", None, w, h, cfg)? {
        // Header: the GPU and CPU, each with the fps it could reach on its own (1000 / busy ms).
        let x = chip(&p, PAD, 22.0, gpu_name(), gpu_ms.map(|ms| format!("{:.1}", 1000.0 / ms)), gpu_color())?;
        chip(&p, x + 10.0, 22.0, cpu_name(), cpu_ms.map(|ms| format!("{:.1}", 1000.0 / ms)), cpu_color())?;

        // The verdict on the right of the header row: a chip in the colour of the one that limits.
        let lost = lost_notice(rec);
        if let Some(v) = lost.or(rec.s("verdict")) {
            let cap = rec.s("cap").map(|c| format!("{c} fps cap"));
            let (label, color) = match v {
                notice if lost.is_some() => (notice, th().orange),
                "frame cap" => (cap.as_deref().unwrap_or("Frame cap"), th().green),
                "vsync" => ("VSync", th().green),
                "GPU bound" => ("GPU bound", gpu_color()),
                "CPU bound" => ("CPU bound", cpu_color()),
                _ => ("Balanced", th().green),
            };
            let label = &with_limit(label, gpu_limit(rec).filter(|_| lost.is_none()));
            let lw = p.width(label, &g.f_text)?;
            p.rounded(rect(w - PAD - lw - 16.0, 11.0, w - PAD, 33.0), 6.0, color, 0.3)?;
            p.text(label, &g.f_text, w - PAD - lw - 8.0, 22.0, color)?;
        }

        // The numbers under the graph, in the colours of the lines: the stages of a frame, how long
        // the GPU takes after Present, the whole frame and how old the input is.
        p.divider(PAD, w - PAD, 252.0)?;
        let cw = (w - 2.0 * PAD) / 3.0;
        let ms = |k: &str| rec.f(k).filter(|v| *v > 0.0);
        let total = match (rec.f("lat"), rec.f("to_screen")) {
            (Some(l), ts) => Some(l + ts.unwrap_or(0.0)),
            (None, ts) => ts,
        };
        // Simulation, render submit, present and input age come from NVIDIA Reflex markers: a game
        // without Reflex never reports them, so their cells are left out rather than shown as dashes.
        let reflex = ms("t_sim").is_some() || ms("t_submit").is_some() || ms("t_present").is_some();
        let s = stage_colors();
        let cells: Vec<(&str, u32, Option<f32>)> = [
            (s[0].0, s[0].1, ms("t_sim"), true),
            (s[1].0, s[1].1, ms("t_submit"), true),
            (s[2].0, s[2].1, ms("t_present"), true),
            ("Render", s[0].1, ms("lat"), false),
            ("GPU latency", gpu_color(), ms("gpu_lat"), false),
            (s[3].0, s[3].1, ms("to_screen"), false),
            ("GPU busy", gpu_color(), gpu_ms, false),
            ("CPU busy", cpu_color(), cpu_ms, false),
            ("Total frame", th().fg, total, false),
            ("PC latency", th().fg, ms("pc_lat"), true),
        ]
        .into_iter()
        // Render (the frame up to present) stands in for the three Reflex stages when they are missing.
        .filter(|c| if reflex { c.0 != "Render" } else { !c.3 })
        // Time to screen is not known for every way of presenting: left out then.
        .filter(|c| c.0 != "To screen" || c.2.is_some())
        .map(|(n, c, v, _)| (n, c, v))
        .collect();
        for (i, (name, color, value)) in cells.iter().copied().enumerate() {
            let (digits, unit) = match value {
                Some(v) => (format!("{v:.2}"), "ms"),
                None => ("--".to_string(), ""),
            };
            cell(&p, PAD + (i % 3) as f32 * cw, cw, 272.0 + (i / 3) as f32 * 24.0, name, color, &digits, unit, th().fg)?;
        }
        if !reflex {
            p.text("Simulation, render submit, present and PC latency need a game with NVIDIA Reflex.", &g.f_unit, PAD, 320.0, th().comment)?;
        }
        // A bar of the latency's parts across the bottom, in the same colours, each as its share of
        // their sum, with no text (the cells above name and time them): the stages with Reflex; without it, the frame up
        // to present (render) and time to screen.
        let bar = rect(PAD, 332.0, w - PAD, 358.0);
        let parts: Vec<(&str, u32, Option<f32>)> = if reflex {
            vec![(s[0].0, s[0].1, ms("t_sim")), (s[1].0, s[1].1, ms("t_submit")), (s[2].0, s[2].1, ms("t_present")), (s[3].0, s[3].1, ms("to_screen"))]
        } else {
            vec![("Render", s[0].1, ms("lat")), (s[3].0, s[3].1, ms("to_screen"))]
        };
        let shown: Vec<(&str, u32, f32)> = parts.into_iter().filter_map(|(n, c, v)| v.map(|v| (n, c, v))).collect();
        let sum: f32 = shown.iter().map(|p| p.2).sum();
        if sum > 0.0 {
            let gap = 2.0;
            let room = bar.right - bar.left - gap * (shown.len() as f32 - 1.0);
            let mut x = bar.left;
            for (_, color, v) in shown {
                let bw = v / sum * room;
                p.rounded(rect(x, bar.top, x + bw, bar.bottom), 4.0, color, 1.0)?;
                x += bw + gap;
            }
        } else {
            p.rounded(bar, 4.0, th().divider, 0.8)?;
        }
    }
    gfx.dc.EndDraw(None, None)?;
    gfx.swapchain.Present(0, DXGI_PRESENT(0)).ok()?;
    Ok(false)
}
