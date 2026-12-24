//! The stats panel as a card.

use crate::overlay::gfx::Gfx;
use crate::overlay::history::{History, LOW_CUTOFFS, Record};
use crate::overlay::painter::Painter;
use crate::overlay::style::{load_color, lows_color, rect, rgb, temp_color, th};
use crate::overlay::widget::{bottleneck, frame_gen_color, frame_gen_label, frame_graph, gpu_limit, labelled, lost_notice, mode_text, PAD, pill, spike};
use kasumi::design::{bright, soft};
use kasumi::shown::Shown;
use kasumi::slides::{beneath, Slides};
use kasumi::config::{BarGroup, CardLayout, Config, PANEL_RADIUS, FpsShown};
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

/// How far under the top of its box the graph starts.
const GRAPH_TOP: f32 = 68.0;

/// The corners of the box with the frame rate and its graph.
const SECTION_RADIUS: f32 = 10.0;

/// The Card's frame graph in panel coordinates: the lower part of its box, edge to edge.
pub fn graph_plot(cfg: &Config) -> D2D_RECT_F {
    let top = cfg.card_layout().section_top + GRAPH_TOP;
    rect(PAD, top, kasumi::config::PANEL_WIDTH - PAD, top + 60.0)
}

/// Where the Card has its frame graph, if it shows one.
pub fn card_graph_plot(cfg: &Config) -> Option<D2D_RECT_F> {
    cfg.show_graph.then(|| graph_plot(cfg))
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

/// A time in ms, with its decimal while there is room for it.
fn figure(ms: f32) -> String {
    if ms < 100.0 { format!("{ms:.1}") } else { format!("{ms:.0}") }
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
    let fading = draw_figures(gfx, rec, hist, w, cfg, &Shown::default(), &Slides::default())?;
    gfx.dc.EndDraw(None, None)?;
    gfx.swapchain.Present(0, DXGI_PRESENT(0)).ok()?;
    Ok(fading)
}

/// Draws the Card with its top at `top` while figures come and go (`shown`) or rows change places (`slides`), its graph too.
pub unsafe fn draw_moving(gfx: &Gfx, rec: &Record, hist: &mut History, w: f32, cfg: &Config, shown: &Shown, slides: &Slides<BarGroup>, top: f32) -> Result<()> {
    let p = Painter::new(gfx, cfg.opacity);
    let (layout, graph) = (shown.card(cfg), shown.room(cfg, BarGroup::Graph));
    gfx.dc.BeginDraw();
    gfx.dc.Clear(Some(&rgb(0, 0.0)));
    p.moved(1.0, (0.0, top), 1.0, || {
        let card = rect(0.0, 0.0, w, layout.height);
        p.rounded(card, PANEL_RADIUS, th().panel, cfg.opacity)?;
        p.clipped(card, PANEL_RADIUS, || {
            draw_figures(gfx, rec, hist, w, cfg, shown, slides)?;
            if graph == 0.0 || rec.s("status").is_some() {
                return Ok(());
            }
            p.moved(1.0, (PAD, layout.section_top + GRAPH_TOP), shown.seen(cfg, BarGroup::Graph), || draw_graph(&p, hist, w - 2.0 * PAD, 14.0 + 46.0 * graph))
        })
    })?;
    gfx.dc.EndDraw(None, None)?;
    gfx.swapchain.Present(0, DXGI_PRESENT(0)).ok()
}

/// What stands on the Card, all but its moving graph. `shown`: its figures on their way in and out, `slides`: its rows on
/// their way to new places. Returns whether it is still animating.
pub unsafe fn draw_figures(gfx: &Gfx, rec: &Record, hist: &mut History, w: f32, cfg: &Config, shown: &Shown, slides: &Slides<BarGroup>) -> Result<bool> {
    let p = Painter::new(gfx, cfg.opacity);
    let g = gfx;

    // Layout depends on which parts are enabled in the config. The window is larger than the panel
    // (it is fully click-through and transparent), so a shorter panel just leaves empty space.
    let layout = shown.card(cfg);
    let (room, seen) = (|group: BarGroup| shown.room(cfg, group), |group: BarGroup| shown.seen(cfg, group));
    let (sec_top, sec_h, footer_cy) = (layout.section_top, layout.section, layout.footer);

    // Header: render API and display mode.
    let api = rec.s("api").unwrap_or("Kasumi");
    if seen(BarGroup::Api) > 0.0 {
        p.moved(1.0, (0.0, 0.0), seen(BarGroup::Api), || p.text(api, &g.f_head, PAD, 27.0, bright()).map(drop))?;
    }
    let lost = lost_notice(rec);
    let mode = rec.s("mode").filter(|_| seen(BarGroup::Mode) > 0.0).map(|m| mode_text(rec, m, false));
    // Without that line the notice stands in for the lows, which are off then as well.
    let headed = cfg.show_api || cfg.show_mode;
    if let Some(mode) = lost.or(mode.as_deref()).filter(|_| headed) {
        let ok = lost.is_none() && rec.s("mode_ok") == Some("1");
        let faded = if lost.is_some() { 1.0 } else { seen(BarGroup::Mode) };
        p.moved(1.0, (0.0, 0.0), faded, || p.text_right(mode, &g.f_text, w - PAD, 27.5, if ok { soft() } else { th().orange }).map(drop))?;
    }

    // The limit chip marks the CPU or GPU when it sets the frame rate, the spike chip a hitch in the graph's view; both
    // fade in and out.
    let hitch = (room(BarGroup::Spike) > 0.0 && rec.s("status").is_none() && rec.s("halt").is_none())
        .then(|| spike(&hist.frames, hist.ratio))
        .flatten()
        .and_then(|(ms, hitch)| hitch.then_some(ms));
    let ([gpu_lit, cpu_lit], (chip, chip_ms), fading) = hist.bar.light(rec.s("verdict").filter(|_| cfg.show_verdict), hitch);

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
            let mid = sec_top + 41.0 - 8.0 * room(BarGroup::Graph);
            let frame = room(BarGroup::Frame);
            // A hitch is flagged beside the frame time, or in its place.
            let spiked = room(BarGroup::Spike);
            let top_line = if kind.is_some() { mid - 11.0 } else { mid };
            let mut frame_w = 0.0;
            let right = p.text(fps, &g.f_big, sec.left + 12.0, mid, bright())?;
            if let Some(secs) = rec.s("halt") {
                let x = p.text(secs, &g.f_val, right + 16.0, mid, bright())?;
                p.text("s without a frame", &g.f_text, x + 5.0, mid + 1.0, soft())?;
            }
            if let Some(ms) = rec.f("pms").or(rec.f("ms")).filter(|_| frame > 0.0).map(|v| format!("{v:.1}")) {
                let ms = ms.as_str();
                let vw = p.width(ms, &g.f_val)?;
                frame_w = vw + 4.0 + p.width("ms", &g.f_text)?;
                let end = right + 16.0 + frame_w;
                p.moved(1.0, (0.0, 0.0), seen(BarGroup::Frame), || p.value_unit(ms, "ms", end, top_line, bright()).map(drop))?;
            }
            if chip > 0.0 && spiked > 0.0 {
                let text = format!("{} ms", figure(chip_ms));
                let end = right + 16.0 + (frame_w + 10.0) * frame + p.width(&text, &g.f_note)? + 16.0;
                // It slides in from the left as it appears.
                p.moved(1.0, (6.0 * (chip - 1.0), 0.0), chip * seen(BarGroup::Spike), || {
                    pill(&p, end, top_line, &text, &g.f_note, th().spike()).map(drop)
                })?;
            }
            if let Some(kind) = kind {
                let cy = mid + 11.0 * frame.max(spiked);
                let x = p.text(&kind, &g.f_text, right + 16.0, cy, frame_gen_color(rec))?;
                if let Some(real) = real {
                    let x = p.text(real, &g.f_text, x + 10.0, cy, bright())?;
                    p.text("real fps", &g.f_text, x + 4.0, cy, soft())?;
                }
            }
            // 1% and 0.1% lows on the right: the labels line up in one column and the values under
            // each other, so the two rows read as a table.
            if let Some(notice) = lost.filter(|_| !headed) {
                p.text_right(notice, &g.f_text, sec.right - 12.0, mid, th().orange)?;
            } else if seen(BarGroup::Lows) > 0.0 {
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
                p.moved(1.0, (0.0, 0.0), seen(BarGroup::Lows), || {
                    for (label, v, low, strict, cy) in &rows {
                        let vw = p.width(v, &g.f_val)?;
                        p.text(v, &g.f_val, sec.right - 12.0 - vw, *cy, lows_color(*low, avg, *strict))?;
                        p.text(label, &g.f_text, sec.right - 12.0 - value_w - 8.0 - label_w, *cy + 1.4, soft())?;
                    }
                    Ok(())
                })?;
            }
        }
    }
    // Hardware rows.
    let row = |label: &str, color: u32, cy: f32, lit: f32| -> Result<()> {
        if lit > 0.0 {
            let lw = p.width(label, &g.f_head)?;
            p.rounded(rect(PAD - 6.0, cy - 11.0, PAD + lw + 6.0, cy + 11.0), 6.0, color, 0.2 * lit)?;
        }
        p.text(label, &g.f_head, PAD, cy, color)?;
        Ok(())
    };
    let spark = |cy: f32| rect(SPARK.0, cy - 11.0, SPARK.1, cy + 11.0);
    let gpu = |cy: f32| -> Result<()> {
        // GPU: usage, busy time per frame, temperature, power, usage graph.
        row("GPU", th().gpu(), cy, gpu_lit)?;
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
        p.area(spark(cy), hist.gpu.as_slices(), 100.0, th().gpu())?;
        Ok(())
    };

    // CPU: usage, busy time per frame (Reflex), the game's share, usage graph.
    let cpu = |cy: f32| -> Result<()> {
        row("CPU", th().cpu(), cy, cpu_lit)?;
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
        p.area(spark(cy), hist.cpu.as_slices(), 100.0, th().cpu())?;
        Ok(())
    };

    // VRAM and RAM: used / total, the game's share where known, fill bar.
    let memory = |cy: f32, label: &str, color: u32, [used_key, total_key, game_key]: [&str; 3]| -> Result<()> {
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
        Ok(())
    };
    // One that passes over the others has them make way.
    let lead = slides.lead().and_then(|l| Some((l, slides.at(l)?)));
    for (group, to) in shown.card_places(cfg) {
        let (open, at) = (room(group), to + slides.offset(group));
        let under = lead.filter(|l| l.0 != group).map_or(1.0, |l| beneath((l.1, CardLayout::ROW), (at, CardLayout::ROW)));
        let cy = layout.first_row + at;
        let figures = || match group {
            BarGroup::Gpu => gpu(cy),
            BarGroup::Cpu => cpu(cy),
            BarGroup::Vram => memory(cy, "VRAM", th().vram(), ["vram_used", "vram_total", "vram_game"]),
            _ => memory(cy, "RAM", th().ram(), ["ram_used", "ram_total", "ram_game"]),
        };
        // Its strip opens and closes with it.
        let top = cy - CardLayout::ROW / 2.0;
        let strip = || if open < 1.0 { p.clipped(rect(0.0, top, w, top + CardLayout::ROW * open), 0.0, figures) } else { figures() };
        p.moved(1.0, (0.0, 0.0), seen(group) * under, strip)?;
    }

    // Footer: latency and the bottleneck.
    if [BarGroup::Latency, BarGroup::Limit].into_iter().any(|g| room(g) > 0.0) {
        let mut end = w - PAD;
        if room(BarGroup::Limit) > 0.0 {
            p.moved(1.0, (0.0, 0.0), seen(BarGroup::Limit), || {
                end = bottleneck(&p, rec, w - PAD, footer_cy)?;
                Ok(())
            })?;
        }
        let mut figures = Vec::new();
        // Frame start -> on screen: the CPU part, then present -> scanout when it is known.
        if room(BarGroup::Latency) > 0.0 && let Some(lat) = rec.f("lat") {
            figures.push((BarGroup::Latency, "Latency", figure(lat + rec.f("to_screen").unwrap_or(0.0)), bright()));
        }
        // Beside two pills there is no room for the units, and less for the names.
        let mut need = PAD;
        for (_, label, value, _) in &figures {
            need += p.width(label, &g.f_text)? + 8.0 + p.width(value, &g.f_text)? + 4.0 + p.width("ms", &g.f_text)? + FIGURE_GAP;
        }
        let mut x = PAD;
        for (group, label, value, color) in &figures {
            let mut next = x;
            p.moved(1.0, (0.0, 0.0), seen(*group), || {
                next = FIGURE_GAP
                    + if need <= end {
                        labelled(&p, x, footer_cy, label, value, "ms", *color)?
                    } else {
                        let x = p.text(label, &g.f_note, x, footer_cy + 0.3, soft())?;
                        p.text(value, &g.f_text, x + 5.0, footer_cy, *color)?
                    };
                Ok(())
            })?;
            x += (next - x) * room(*group);
        }
    }

    Ok(fading)
}
