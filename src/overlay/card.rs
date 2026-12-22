//! The stats panel as a card.

use crate::overlay::gfx::Gfx;
use crate::overlay::history::{History, LOW_CUTOFFS, Record};
use crate::overlay::painter::Painter;
use crate::overlay::style::{load_color, lows_color, rect, rgb, temp_color, th};
use crate::overlay::widget::{bottleneck, frame_gen_color, frame_gen_label, frame_graph, gpu_limit, labelled, lost_notice, mode_text, PAD, spike};
use kasumi::design::{bright, soft};
use kasumi::config::{Config, PANEL_RADIUS, FpsShown};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Dxgi::DXGI_PRESENT;
use windows::core::Result;

// Right edges of the four value columns in the rows, and the row graph area. The third holds the
// GPU's temperature or the game's share (CPU, VRAM, RAM), captioned "game" past it; the fourth the
// GPU's power.
pub const COLS: [f32; 4] = [118.0, 202.0, 266.0, 330.0];

pub const SPARK: (f32, f32) = (342.0, 406.0);

/// The space after a figure in the footer.
const FIGURE_GAP: f32 = 12.0;

/// The corners of the box with the frame rate and its graph.
const SECTION_RADIUS: f32 = 10.0;

/// The Card's frame graph in panel coordinates: the lower part of its box, edge to edge.
pub fn graph_plot() -> D2D_RECT_F {
    rect(PAD, 122.0, kasumi::config::PANEL_WIDTH - PAD, 182.0)
}

/// Where the Card has its frame graph, if it shows one.
pub fn card_graph_plot(cfg: &Config) -> Option<D2D_RECT_F> {
    cfg.show_graph.then(graph_plot)
}

/// The Card frame graph alone, in its own composition layer.
pub unsafe fn draw_card_graph(gfx: &Gfx, hist: &mut History, cfg: &Config, plot: D2D_RECT_F) -> Result<()> {
    let p = Painter::new(gfx, cfg.opacity);
    let (w, h) = (plot.right - plot.left, plot.bottom - plot.top);
    gfx.dc.BeginDraw();
    gfx.dc.Clear(Some(&rgb(0, 0.0)));
    draw_graph(&p, hist, w, h)?;
    gfx.dc.EndDraw(None, None)?;
    gfx.swapchain.Present(0, DXGI_PRESENT(0)).ok()?;
    Ok(())
}

/// The frame graph itself, `w` x `h` at the origin.
pub unsafe fn draw_graph(p: &Painter, hist: &mut History, w: f32, h: f32) -> Result<()> {
    // The box's bottom corners; its top ones are above the graph.
    p.clipped(rect(0.0, -2.0 * SECTION_RADIUS, w, h), SECTION_RADIUS, || frame_graph(p, rect(0.0, 0.0, w, h), hist, 2.2, 0.5))
}

/// The GPU's temperature and its power, each in its colour: a warning when that is what holds its clocks back.
pub fn gpu_temp(rec: &Record) -> Option<(&str, u32)> {
    let t = rec.s("gpu_temp")?;
    Some((t, if gpu_limit(rec) == Some("heat limit") { th().yellow } else { t.parse().map_or(bright(), temp_color) }))
}

pub fn gpu_power(rec: &Record) -> Option<(&str, u32)> {
    let limited = matches!(gpu_limit(rec), Some("power limit" | "PSU limit"));
    Some((rec.s("gpu_power")?, if limited { th().yellow } else { bright() }))
}

/// Draws the Card. Returns whether it is still animating.
pub unsafe fn draw(gfx: &Gfx, rec: &Record, hist: &mut History, w: f32, cfg: &Config) -> Result<bool> {
    gfx.dc.BeginDraw();
    gfx.dc.Clear(Some(&rgb(0, 0.0)));
    Painter::new(gfx, cfg.opacity).rounded(rect(0.0, 0.0, w, cfg.panel_height()), PANEL_RADIUS, th().panel, cfg.opacity)?;
    let fading = draw_figures(gfx, rec, hist, w, cfg)?;
    gfx.dc.EndDraw(None, None)?;
    gfx.swapchain.Present(0, DXGI_PRESENT(0)).ok()?;
    Ok(fading)
}

/// What stands on the Card, all but its moving graph. Returns whether it is still animating.
pub unsafe fn draw_figures(gfx: &Gfx, rec: &Record, hist: &mut History, w: f32, cfg: &Config) -> Result<bool> {
    let p = Painter::new(gfx, cfg.opacity);
    let g = gfx;

    // Layout depends on which parts are enabled in the config. The window is larger than the panel
    // (it is fully click-through and transparent), so a shorter panel just leaves empty space.
    let sec_top = 54.0;
    let sec_h = if cfg.show_graph { 128.0 } else { 82.0 };
    let divider_y = sec_top + sec_h + 12.0;
    let first_cy = divider_y + 20.0;
    let rows = [cfg.show_gpu, cfg.show_cpu, cfg.show_vram, cfg.show_ram];
    let row_count = rows.iter().filter(|&&b| b).count();
    let footer_shown = cfg.footer_shown();
    let footer_cy = if row_count > 0 {
        first_cy + (row_count as f32 - 1.0) * 32.0 + 28.0
    } else {
        divider_y + 28.0
    };

    // Header: render API and display mode.
    let api = rec.s("api").unwrap_or("Kasumi");
    if cfg.show_api {
        p.text(api, &g.f_head, PAD, 27.0, bright())?;
    }
    let lost = lost_notice(rec);
    let mode = rec.s("mode").map(|m| mode_text(rec, m, false));
    if let Some(mode) = lost.or(mode.as_deref()) {
        let ok = lost.is_none() && rec.s("mode_ok") == Some("1");
        p.text_right(mode, &g.f_text, w - PAD, 27.5, if ok { soft() } else { th().orange })?;
    }

    // Frame section: displayed fps, frame time, lows, real fps / frame generation, frame-time graph.
    let sec = rect(PAD, sec_top, w - PAD, sec_top + sec_h);
    p.rounded(sec, SECTION_RADIUS, th().section, 0.6 * cfg.opacity)?;
    match rec.s("status") {
        Some(status) => {
            p.text(status, &g.f_val, sec.left + 14.0, sec_top + sec_h / 2.0, soft())?;
        }
        None => {
            // While frames are generated: whose they are, in its maker's colour, and the real rate, as picked. That goes
            // under the frame time.
            let screen = rec.s("fps").unwrap_or("0");
            let generated = frame_gen_label(rec).zip(rec.s("real"));
            let (fps, kind, real) = match (generated, cfg.fps_shown) {
                (Some((kind, real)), FpsShown::Both) => (screen, Some(kind), Some(real)),
                (Some((kind, _)), FpsShown::Screen) => (screen, Some(kind), None),
                (Some((_, real)), FpsShown::Real) => (real, None, None),
                (None, _) => (screen, None, None),
            };
            // The numbers sit centred in the part above the graph.
            let mid = sec_top + if cfg.show_graph { 33.0 } else { sec_h / 2.0 };
            let right = p.text(fps, &g.f_big, sec.left + 12.0, mid, bright())?;
            if let Some(secs) = rec.s("halt") {
                let x = p.text(secs, &g.f_val, right + 16.0, mid, bright())?;
                p.text("s without a frame", &g.f_text, x + 5.0, mid + 1.0, soft())?;
            }
            if let Some(ms) = rec.f("pms").or(rec.f("ms")).filter(|_| cfg.show_frame).map(|v| format!("{v:.1}")) {
                let ms = ms.as_str();
                let vw = p.width(ms, &g.f_val)?;
                let cy = if kind.is_some() { mid - 11.0 } else { mid };
                p.value_unit(ms, "ms", right + 16.0 + vw + 4.0 + p.width("ms", &g.f_text)?, cy, bright())?;
            }
            if let Some(kind) = kind {
                let cy = if cfg.show_frame { mid + 11.0 } else { mid };
                let x = p.text(&kind, &g.f_text, right + 16.0, cy, frame_gen_color(rec))?;
                if let Some(real) = real {
                    let x = p.text(real, &g.f_text, x + 10.0, cy, bright())?;
                    p.text("real fps", &g.f_text, x + 4.0, cy, soft())?;
                }
            }
            // 1% and 0.1% lows on the right: the labels line up in one column and the values under
            // each other, so the two rows read as a table.
            if cfg.show_lows {
                // The same figures as the frame pacing widget's.
                let ring = hist.lows(LOW_CUTOFFS);
                let avg = ring.avg_fps.or(rec.f("fps")).unwrap_or(0.0);
                let rows: Vec<(&str, String, f32, bool, f32)> = [("1%", ring.lows[0], mid - 11.0, true), ("0.1%", ring.lows[1], mid + 11.0, false)]
                    .into_iter()
                    .filter_map(|(label, low, cy, strict)| low.map(|low| (label, format!("{low:.0}"), low, strict, cy)))
                    .collect();
                let mut value_w = 0.0f32;
                let mut label_w = 0.0f32;
                for (label, v, ..) in &rows {
                    value_w = value_w.max(p.width(v, &g.f_val)?);
                    label_w = label_w.max(p.width(label, &g.f_text)?);
                }
                for (label, v, low, strict, cy) in &rows {
                    let vw = p.width(v, &g.f_val)?;
                    p.text(v, &g.f_val, sec.right - 12.0 - vw, *cy, lows_color(*low, avg, *strict))?;
                    p.text(label, &g.f_text, sec.right - 12.0 - value_w - 8.0 - label_w, *cy + 1.4, soft())?;
                }
            }
        }
    }
    // Hardware rows. The limit chip marks the CPU or GPU when it sets the frame rate, and fades in and out.
    let ([gpu_lit, cpu_lit], fading) = hist.bar.light(rec.s("verdict").filter(|_| cfg.show_verdict));
    let row = |label: &str, color: u32, cy: f32, lit: f32| -> Result<()> {
        if lit > 0.0 {
            let lw = p.width(label, &g.f_head)?;
            p.rounded(rect(PAD - 6.0, cy - 11.0, PAD + lw + 6.0, cy + 11.0), 6.0, color, 0.2 * lit)?;
        }
        p.text(label, &g.f_head, PAD, cy, color)?;
        Ok(())
    };
    let spark = |cy: f32| rect(SPARK.0, cy - 11.0, SPARK.1, cy + 11.0);
    let mut cy = first_cy;

    // GPU: usage, busy time per frame, temperature, power, usage graph.
    if cfg.show_gpu {
        row("GPU", th().teal, cy, gpu_lit)?;
        if let Some(u) = rec.f("gpu_util") {
            // Never a warning: a game that uses the whole GPU is as it should be.
            p.value_unit(&format!("{u:.0}"), "%", COLS[0], cy, bright())?;
        }
        if let Some(ms) = rec.f("gpu_ms").filter(|&v| v > 0.0) {
            p.value_unit(&format!("{ms:.1}"), "ms", COLS[1], cy, bright())?;
        }
        if let Some((t, color)) = gpu_temp(rec) {
            p.value_unit(t, "°C", COLS[2], cy, color)?;
        }
        if let Some((pw, color)) = gpu_power(rec) {
            p.value_unit(pw, "W", COLS[3], cy, color)?;
        }
        p.area(spark(cy), hist.gpu.as_slices(), 100.0, th().teal)?;
        cy += 32.0;
    }

    // CPU: usage, busy time per frame (Reflex), the game's share, usage graph.
    if cfg.show_cpu {
        row("CPU", th().orange, cy, cpu_lit)?;
        if let Some(u) = rec.f("cpu_pct") {
            p.value_unit(&format!("{u:.0}"), "%", COLS[0], cy, load_color(u))?;
        }
        if let Some(ms) = rec.f("cpu_ms") {
            p.value_unit(&format!("{ms:.1}"), "ms", COLS[1], cy, bright())?;
        }
        // The game's share, and the busiest core: a game held up by one thread shows there, not in the
        // whole CPU's load.
        for (value, name, dy) in [(rec.f("cpu_game"), "game", -7.0), (rec.f("cpu_core"), "top core", 7.0)] {
            if let Some(v) = value {
                let color = if name == "game" || v < 80.0 { bright() } else { load_color(v) };
                p.text_right(&format!("{v:.0}%"), &g.f_note, COLS[2], cy + dy, color)?;
                p.text(name, &g.f_note, COLS[2] + 6.0, cy + dy, soft())?;
            }
        }
        p.area(spark(cy), hist.cpu.as_slices(), 100.0, th().orange)?;
        cy += 32.0;
    }

    // VRAM and RAM: used / total, the game's share where known, fill bar.
    for (show, label, color, used_key, total_key, game_key) in [
        (cfg.show_vram, "VRAM", th().blue, "vram_used", "vram_total", "vram_game"),
        (cfg.show_ram, "RAM", th().magenta, "ram_used", "ram_total", "ram_game"),
    ] {
        if !show {
            continue;
        }
        row(label, color, cy, 0.0)?;
        let (used, total) = (rec.f(used_key), rec.f(total_key));
        if let (Some(used), Some(total)) = (used, total) {
            // The used part lines up with the loads above, what it is out of beside it.
            p.text_right(&format!("{used:.1}"), &g.f_val, COLS[0], cy, bright())?;
            p.text(&format!("/ {total:.0} GB"), &g.f_text, COLS[0] + 6.0, cy + 1.4, soft())?;
            p.bar(rect(SPARK.0, cy - 2.0, SPARK.1, cy + 2.0), if total > 0.0 { used / total } else { 0.0 }, color)?;
        }
        if let Some(game) = rec.s(game_key) {
            p.text_right(&format!("{game} GB"), &g.f_text, COLS[2], cy, bright())?;
            p.text("game", &g.f_text, COLS[2] + 6.0, cy, soft())?;
        }
        cy += 32.0;
    }

    // Footer: latency, the slowest frame of the last 2 seconds and the bottleneck.
    if footer_shown {
        let end = if cfg.show_verdict { bottleneck(&p, rec, w - PAD, footer_cy)? } else { w - PAD };
        let figure = |ms: f32| if ms < 100.0 { format!("{ms:.1}") } else { format!("{ms:.0}") };
        let mut figures = Vec::new();
        // Frame start -> on screen: the CPU part, then present -> scanout when it is known.
        if cfg.show_latency && let Some(lat) = rec.f("lat") {
            figures.push(("Latency", figure(lat + rec.f("to_screen").unwrap_or(0.0)), bright()));
        }
        if cfg.show_spike && rec.s("status").is_none() && let Some((ms, hitch)) = spike(&hist.frames, hist.ratio) {
            figures.push(("Spike", figure(ms), if hitch { th().red } else { bright() }));
        }
        // Beside two pills there is no room for the units, and less for the names.
        let mut need = PAD;
        for (label, value, _) in &figures {
            need += p.width(label, &g.f_text)? + 8.0 + p.width(value, &g.f_text)? + 4.0 + p.width("ms", &g.f_text)? + FIGURE_GAP;
        }
        let mut x = PAD;
        for (label, value, color) in &figures {
            x = FIGURE_GAP
                + if need <= end {
                    labelled(&p, x, footer_cy, label, value, "ms", *color)?
                } else {
                    let x = p.text(label, &g.f_note, x, footer_cy + 0.3, soft())?;
                    p.text(value, &g.f_text, x + 5.0, footer_cy, *color)?
                };
        }
    }

    Ok(fading)
}
