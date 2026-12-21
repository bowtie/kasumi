//! The stats panel as a card.

use crate::overlay::gfx::Gfx;
use crate::overlay::history::{History, LOW_CUTOFFS, Record};
use crate::overlay::painter::Painter;
use crate::overlay::style::{load_color, lows_color, rect, rgb, temp_color, th};
use crate::overlay::widget::{bottleneck, frame_gen_color, frame_graph, gpu_limit, labelled, lost_notice, mode_text, PAD};
use kasumi::config::{Config, PANEL_RADIUS};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Dxgi::DXGI_PRESENT;
use windows::core::Result;

// Right edges of the four value columns in the rows, and the row graph area. The third holds the
// GPU's temperature or the game's share (CPU, VRAM, RAM), captioned "game" past it; the fourth the
// GPU's power.
pub const COLS: [f32; 4] = [118.0, 202.0, 266.0, 330.0];

pub const SPARK: (f32, f32) = (342.0, 406.0);

/// The corners of the box with the frame rate and its graph.
const SECTION_RADIUS: f32 = 10.0;

/// The Card frame graph's rect in panel coordinates: the lower part of its box, edge to edge.
pub fn card_graph_plot() -> D2D_RECT_F {
    rect(PAD, 122.0, kasumi::config::PANEL_WIDTH - PAD, 182.0)
}

/// The Card frame graph alone, in its own composition layer.
pub unsafe fn draw_card_graph(gfx: &Gfx, hist: &mut History, w: f32, h: f32, cfg: &Config) -> Result<()> {
    let p = Painter::new(gfx, cfg.opacity);
    let plot = rect(0.0, 0.0, w, h);
    gfx.dc.BeginDraw();
    gfx.dc.Clear(Some(&rgb(0, 0.0)));
    // The box's bottom corners; its top ones are above the graph.
    p.clipped(rect(0.0, -2.0 * SECTION_RADIUS, w, h), SECTION_RADIUS, || frame_graph(&p, plot, hist))?;
    gfx.dc.EndDraw(None, None)?;
    gfx.swapchain.Present(0, DXGI_PRESENT(0)).ok()?;
    Ok(())
}

pub unsafe fn draw(gfx: &Gfx, rec: &Record, hist: &mut History, w: f32, cfg: &Config) -> Result<bool> {
    let p = Painter::new(gfx, cfg.opacity);
    let g = gfx;
    let dc = &gfx.dc;

    // Layout depends on which parts are enabled in the config. The window is larger than the panel
    // (it is fully click-through and transparent), so a shorter panel just leaves empty space.
    let sec_top = 54.0;
    let sec_h = if cfg.show_graph { 128.0 } else { 82.0 };
    let divider_y = sec_top + sec_h + 12.0;
    let first_cy = divider_y + 20.0;
    let rows = [cfg.show_gpu, cfg.show_cpu, cfg.show_vram, cfg.show_ram];
    let row_count = rows.iter().filter(|&&b| b).count();
    let footer_shown = cfg.show_latency || cfg.show_verdict;
    let panel_h = cfg.panel_height();
    let footer_cy = if row_count > 0 {
        first_cy + (row_count as f32 - 1.0) * 32.0 + 28.0
    } else {
        divider_y + 28.0
    };

    dc.BeginDraw();
    dc.Clear(Some(&rgb(0, 0.0)));
    p.rounded(rect(0.0, 0.0, w, panel_h), PANEL_RADIUS, th().panel, cfg.opacity)?;

    // Header: render API and display mode.
    let api = rec.s("api").unwrap_or("Kasumi");
    p.text(api, &g.f_head, PAD, 27.0, th().fg)?;
    let lost = lost_notice(rec);
    let mode = rec.s("mode").map(|m| mode_text(rec, m, false));
    if let Some(mode) = lost.or(mode.as_deref()) {
        let ok = lost.is_none() && rec.s("mode_ok") == Some("1");
        p.text_right(mode, &g.f_small, w - PAD, 27.5, if ok { th().dim } else { th().orange })?;
    }

    // Frame section: displayed fps, frame time, lows, real fps / frame generation, frame-time graph.
    let sec = rect(PAD, sec_top, w - PAD, sec_top + sec_h);
    p.rounded(sec, SECTION_RADIUS, th().section, 0.6 * cfg.opacity)?;
    match rec.s("status") {
        Some(status) => {
            p.text(status, &g.f_val, sec.left + 14.0, sec_top + sec_h / 2.0, th().dim)?;
        }
        None => {
            let fps = rec.s("fps").unwrap_or("0");
            // The numbers sit centred in the part above the graph.
            let mid = sec_top + if cfg.show_graph { 33.0 } else { sec_h / 2.0 };
            let right = p.text(fps, &g.f_big, sec.left + 12.0, mid, th().fg)?;
            // Frame generation and the real frames, only while it runs, under the frame time.
            let fg_line = match (cfg.show_framegen, rec.s("real"), rec.f("ratio")) {
                (true, Some(real), Some(r)) if r > 1.05 => {
                    let kind = rec.s("fg_kind").unwrap_or("FG");
                    Some((kind.to_string(), real, frame_gen_color(rec)))
                }
                _ => None,
            };
            if let Some(secs) = rec.s("halt") {
                let x = p.text(secs, &g.f_val, right + 16.0, mid, th().fg)?;
                p.text("s without a frame", &g.f_small, x + 5.0, mid + 1.0, th().dim)?;
            }
            if let Some(ms) = rec.f("pms").or(rec.f("ms")).map(|v| format!("{v:.1}")) {
                let ms = ms.as_str();
                let vw = p.width(ms, &g.f_val)?;
                let cy = if fg_line.is_some() { mid - 11.0 } else { mid };
                p.value_unit(ms, "ms", right + 16.0 + vw + 4.0 + p.width("ms", &g.f_unit)?, cy, th().fg)?;
            }
            // The frame generation kind in the vendor's colour, then the real frame rate.
            if let Some((kind, real, color)) = fg_line {
                let x = p.text(&kind, &g.f_small, right + 16.0, mid + 11.0, color)?;
                let x = p.text(real, &g.f_small, x + 10.0, mid + 11.0, th().fg)?;
                p.text("real fps", &g.f_small, x + 4.0, mid + 11.0, th().dim)?;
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
                    label_w = label_w.max(p.width(label, &g.f_unit)?);
                }
                for (label, v, low, strict, cy) in &rows {
                    let vw = p.width(v, &g.f_val)?;
                    p.text(v, &g.f_val, sec.right - 12.0 - vw, *cy, lows_color(*low, avg, *strict))?;
                    p.text(label, &g.f_unit, sec.right - 12.0 - value_w - 8.0 - label_w, *cy + 2.5, th().dim)?;
                }
            }
        }
    }
    // Hardware rows. The limit chip marks the CPU or GPU when it sets the frame rate.
    let verdict = rec.s("verdict");
    let limit = gpu_limit(rec);
    let row = |label: &str, color: u32, cy: f32, limit: bool| -> Result<()> {
        if limit {
            let lw = p.width(label, &g.f_head)?;
            p.rounded(rect(PAD - 6.0, cy - 11.0, PAD + lw + 6.0, cy + 11.0), 6.0, color, 0.2)?;
        }
        p.text(label, &g.f_head, PAD, cy, color)?;
        Ok(())
    };
    let spark = |cy: f32| rect(SPARK.0, cy - 11.0, SPARK.1, cy + 11.0);
    let mut cy = first_cy;

    // GPU: usage, busy time per frame, temperature, power, usage graph.
    if cfg.show_gpu {
        row("GPU", th().teal, cy, verdict == Some("GPU bound"))?;
        if let Some(u) = rec.f("gpu_util") {
            // Never a warning: a game that uses the whole GPU is as it should be.
            p.value_unit(&format!("{u:.0}"), "%", COLS[0], cy, th().fg)?;
        }
        if let Some(ms) = rec.f("gpu_ms").filter(|&v| v > 0.0) {
            p.value_unit(&format!("{ms:.1}"), "ms", COLS[1], cy, th().fg)?;
        }
        if let Some(t) = rec.s("gpu_temp") {
            let color = if limit == Some("heat limit") { th().yellow } else { t.parse().map_or(th().fg, temp_color) };
            p.value_unit(t, "°C", COLS[2], cy, color)?;
        }
        if let Some(pw) = rec.s("gpu_power") {
            let limited = matches!(limit, Some("power limit" | "PSU limit"));
            p.value_unit(pw, "W", COLS[3], cy, if limited { th().yellow } else { th().fg })?;
        }
        p.area(spark(cy), hist.gpu.as_slices(), 100.0, th().teal)?;
        cy += 32.0;
    }

    // CPU: usage, busy time per frame (Reflex), the game's share, usage graph.
    if cfg.show_cpu {
        row("CPU", th().orange, cy, verdict == Some("CPU bound"))?;
        if let Some(u) = rec.f("cpu_pct") {
            p.value_unit(&format!("{u:.0}"), "%", COLS[0], cy, load_color(u))?;
        }
        if let Some(ms) = rec.f("cpu_ms") {
            p.value_unit(&format!("{ms:.1}"), "ms", COLS[1], cy, th().fg)?;
        }
        // The game's share, and the busiest core: a game held up by one thread shows there, not in the
        // whole CPU's load.
        for (value, name, dy) in [(rec.f("cpu_game"), "game", -7.0), (rec.f("cpu_core"), "top core", 7.0)] {
            if let Some(v) = value {
                let color = if name == "game" || v < 80.0 { th().dim } else { load_color(v) };
                p.text_right(&format!("{v:.0}%"), &g.f_small, COLS[2], cy + dy, color)?;
                p.text(name, &g.f_small, COLS[2] + 6.0, cy + dy, th().comment)?;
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
        row(label, color, cy, false)?;
        let (used, total) = (rec.f(used_key), rec.f(total_key));
        if let (Some(used), Some(total)) = (used, total) {
            // The used part lines up with the loads above, what it is out of beside it.
            p.text_right(&format!("{used:.1}"), &g.f_val, COLS[0], cy, th().fg)?;
            p.text(&format!("/ {total:.0} GB"), &g.f_unit, COLS[0] + 6.0, cy + 2.0, th().comment)?;
            p.bar(rect(SPARK.0, cy - 2.0, SPARK.1, cy + 2.0), if total > 0.0 { used / total } else { 0.0 }, color)?;
        }
        if let Some(game) = rec.s(game_key) {
            p.text_right(&format!("{game} GB"), &g.f_small, COLS[2], cy, th().dim)?;
            p.text("game", &g.f_small, COLS[2] + 6.0, cy, th().comment)?;
        }
        cy += 32.0;
    }

    // Footer: latency and the verdict.
    if footer_shown {
        if cfg.show_latency {
            // Frame start -> on screen: the CPU part, then present -> scanout when it is known.
            if let Some(lat) = rec.f("lat") {
                let total = lat + rec.f("to_screen").unwrap_or(0.0);
                labelled(&p, PAD, footer_cy, "Latency", &format!("{total:.1}"), "ms", th().fg)?;
            }
        }
        if cfg.show_verdict {
            bottleneck(&p, rec, w - PAD, footer_cy)?;
        }
    }

    dc.EndDraw(None, None)?;
    gfx.swapchain.Present(0, DXGI_PRESENT(0)).ok()?;
    Ok(false)
}
