//! The stats panel as a bar or a notch.

use std::time::{Duration, Instant};
use crate::overlay::WIDTH;
use crate::overlay::gfx::Gfx;
use crate::overlay::history::{History, LOW_CUTOFFS, Record};
use crate::overlay::painter::Painter;
use crate::overlay::style::{lows_color, mix_rgb, rect, rgb, th};
use crate::overlay::widget::{frame_gen_color, frame_gen_label};
use kasumi::config::{BAR_HEIGHT, BAR_PAD, BAR_RADIUS, BAR_SEP, BarGroup, Config};
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dxgi::DXGI_PRESENT;
use windows::core::Result;

/// Room on each side of the text inside a Bar badge.
pub const BADGE_PAD: f32 = 6.0;

/// The Bar's badge for the render API: Direct3D as DX and its version, the others by name.
pub fn api_short(api: &str) -> &str {
    match api {
        "Direct3D 12" => "DX12",
        "Direct3D 11" => "DX11",
        "Direct3D 10" => "DX10",
        "Direct3D 9" => "DX9",
        "Vulkan" => "Vulkan",
        "OpenGL" => "OpenGL",
        other => other,
    }
}

/// How a piece of a Bar group is drawn.
#[derive(Clone)]
pub enum BarKind {
    Text,
    /// Text in a tinted pill whose padding counts in its width: the API and frame generation.
    Badge,
    /// A label|value chip: the label (the piece's text) on a tinted half, the value on a quieter
    /// half, centred in at least `tail_min` px. `strength` (0 to 1) deepens both, for a limit or
    /// a hitch, so the chip says it without changing shape.
    Split { tail: String, tail_color: u32, strength: f32, tail_min: f32 },
}

#[derive(Clone)]
pub struct BarPiece {
    text: String,
    kind: BarKind,
    color: u32,
}

/// Height of a Bar chip.
pub const CHIP_H: f32 = 22.0;

/// A chip value split into its number and its unit ("6.4 ms" → "6.4", "ms"; "62%" → "62", "%"),
/// and the room between them: the unit is drawn dimmer, a little apart, rather than a full space.
pub fn split_unit(value: &str) -> (&str, &str, f32) {
    if let Some(n) = value.strip_suffix('%') {
        return (n, "%", 1.0);
    }
    match value.rsplit_once(' ') {
        Some((n, u)) if !u.is_empty() && u.chars().all(|c| c.is_ascii_alphabetic()) => (n, u, 3.0),
        _ => (value, "", 0.0),
    }
}

/// How long a chip takes to fade to its warning colour and back.
pub const BAR_WARN_FADE: Duration = Duration::from_millis(300);

/// How long a limit highlight takes to fade in or out.
pub const BAR_LIMIT_FADE: Duration = Duration::from_millis(220);

/// How long a Bar group's text stays narrower before the group narrows to it (a settings change
/// narrows it at once).
pub const BAR_SHRINK_AFTER: Duration = Duration::from_millis(1500);

/// How long a Bar group takes to grow in or shrink out.
pub const BAR_ANIM: Duration = Duration::from_millis(280);

/// How much of the Bar's surface is on the screen (96-dpi units): all of it, unless the work area is
/// narrower, as at a high scale on a small display.
pub fn bar_view_width(work: (i32, i32, i32, i32), scale: f32) -> f32 {
    let room = (work.2 - work.0) as f32 / scale - 2.0 * kasumi::config::PANEL_MARGIN;
    WIDTH.min(room).max(200.0)
}

/// A label|value chip (see `BarKind::Split`). `strength`: how far a limit has lit it up.
fn chip(label: &str, value: String, color: u32, value_color: u32, strength: f32) -> BarPiece {
    BarPiece { text: label.into(), kind: BarKind::Split { tail: value, tail_color: value_color, strength, tail_min: 0.0 }, color }
}

fn badge(text: &str, color: u32) -> BarPiece {
    BarPiece { text: text.into(), kind: BarKind::Badge, color }
}

/// A number, or a dash while it is not known.
fn num(v: Option<f32>, digits: usize) -> String {
    v.map_or(String::from("–"), |v| format!("{v:.digits$}"))
}

/// Frame times of 100 ms and more lose their decimal, so they fit the frame time's room.
fn ms_text(ms: f32) -> String {
    if ms >= 99.95 { format!("{ms:.0}") } else { format!("{ms:.1}") }
}

/// Hardware values are muted unless they need attention.
fn load(pct: f32) -> u32 {
    if pct >= 95.0 { th().red } else { th().dim }
}

fn smoothstep(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// Width of a chip's value, its unit set a little apart (see `split_unit`).
unsafe fn value_width(p: &Painter, value: &str) -> Result<f32> {
    let font = &p.gfx.f_bar;
    let (n, u, gap) = split_unit(value);
    Ok(p.width(n, font)? + if u.is_empty() { 0.0 } else { gap + p.width(u, font)? })
}

impl BarPiece {
    unsafe fn width(&self, p: &Painter) -> Result<f32> {
        let text = p.width(&self.text, &p.gfx.f_bar)?;
        Ok(match &self.kind {
            BarKind::Text => text,
            BarKind::Badge => text + 2.0 * BADGE_PAD,
            BarKind::Split { tail, tail_min, .. } => text + value_width(p, tail)?.max(*tail_min) + 4.0 * BADGE_PAD,
        })
    }

    /// Draws the piece with its left edge at `x`, centred on `cy`. Returns its right edge.
    unsafe fn draw(&self, p: &Painter, x: f32, cy: f32) -> Result<f32> {
        let font = &p.gfx.f_bar;
        let (top, bottom) = (cy - CHIP_H / 2.0, cy + CHIP_H / 2.0);
        match &self.kind {
            BarKind::Text => p.text(&self.text, font, x, cy, self.color),
            BarKind::Badge => {
                let lw = p.width(&self.text, font)?;
                p.rounded(rect(x, top, x + lw + 2.0 * BADGE_PAD, bottom), 4.0, self.color, 0.22)?;
                Ok(p.text(&self.text, font, x + BADGE_PAD, cy, self.color)? + BADGE_PAD)
            }
            &BarKind::Split { ref tail, tail_color, strength, tail_min } => {
                let lw = p.width(&self.text, font)? + 2.0 * BADGE_PAD;
                let text_w = value_width(p, tail)?;
                let tw = text_w.max(tail_min) + 2.0 * BADGE_PAD;
                let pill = rect(x, top, x + lw + tw, bottom);
                // The value half, then the label half on top of it to its stronger tint.
                // A limit fills the value half to the label half's tint: one block, nothing else changes.
                let (label_a, value_a) = (0.32, 0.16 + 0.16 * strength);
                p.rounded(pill, 4.0, self.color, value_a)?;
                p.gfx.dc.PushAxisAlignedClip(&rect(x, top, x + lw, bottom), D2D1_ANTIALIAS_MODE_ALIASED);
                p.rounded(pill, 4.0, self.color, 1.0 - (1.0 - label_a) / (1.0 - value_a))?;
                p.gfx.dc.PopAxisAlignedClip();
                p.text(&self.text, font, x + BADGE_PAD, cy, self.color)?;
                // Centred in its half, which can be wider than it (the frame time keeps room for "00.0 ms").
                let (n, u, gap) = split_unit(tail);
                let vx = x + lw + (tw - text_w) / 2.0;
                p.text(n, font, vx, cy, tail_color)?;
                if !u.is_empty() {
                    // The unit a step quieter than its number, in the number's colour.
                    p.text(u, font, vx + p.width(n, font)? + gap, cy, mix_rgb(tail_color, th().panel, 0.25))?;
                }
                Ok(x + lw + tw)
            }
        }
    }
}

/// The room a group has: the width it heads for, the width drawn, and since when its text has been
/// narrower than that.
struct Fit {
    group: BarGroup,
    target: f32,
    width: f32,
    narrower: Option<Instant>,
}

/// How far a chip (a group's piece) has faded to its warning colour, and that colour.
struct Warning {
    group: BarGroup,
    piece: usize,
    faded: f32,
    color: u32,
}

/// A group on its way in or out: how far it has grown in (0 to 1) and its last text.
struct Growing {
    group: BarGroup,
    progress: f32,
    pieces: Vec<BarPiece>,
}

/// A group as drawn this time.
struct Shown {
    progress: f32,
    pieces: Vec<BarPiece>,
    width: f32,
}

/// What the Bar remembers between draws, so its parts fade, grow and shrink instead of jumping.
#[derive(Default)]
pub struct BarState {
    drawn_at: Option<Instant>,
    /// The game the widths and groups below are from.
    game: String,
    fits: Vec<Fit>,
    /// The settings that shape the Bar's text, as last drawn: a change narrows groups at once.
    setup: (Vec<BarGroup>, bool, bool, bool),
    groups: Vec<Growing>,
    /// How far the GPU and CPU limit highlights have faded in (0 to 1).
    limit: [f32; 2],
    warnings: Vec<Warning>,
}

impl BarState {
    pub fn clear_warnings(&mut self) {
        self.warnings.clear();
    }

    /// Fades the limit highlights on the GPU and CPU chips, nothing moving. Returns whether they still fade.
    fn step_limits(&mut self, verdict: Option<&str>, dt: f32) -> bool {
        let step = dt / BAR_LIMIT_FADE.as_secs_f32();
        let mut fading = false;
        for (t, which) in self.limit.iter_mut().zip(["GPU bound", "CPU bound"]) {
            let target = if verdict == Some(which) { 1.0 } else { 0.0 };
            *t = if target > *t { (*t + step).min(1.0) } else { (*t - step).max(0.0) };
            fading |= *t != target;
        }
        fading
    }

    /// Values are white. A warning (a hitch, 95% load, memory nearly full, lows far under the average)
    /// is the value colour the group asked for: the number fades to it and back. The chip keeps its
    /// colours, which only a limit lights up. Returns whether any still fades.
    fn fade_warnings(&mut self, groups: &mut [(BarGroup, Vec<BarPiece>)], dt: f32) -> bool {
        let step = dt / BAR_WARN_FADE.as_secs_f32();
        let mut fading = false;
        for (group, pieces) in groups {
            for (i, piece) in pieces.iter_mut().enumerate() {
                let BarKind::Split { tail_color, .. } = &mut piece.kind else { continue };
                let warn = [th().red, th().yellow].contains(tail_color).then_some(*tail_color);
                let k = self.warnings.iter().position(|w| w.group == *group && w.piece == i).unwrap_or_else(|| {
                    self.warnings.push(Warning { group: *group, piece: i, faded: 0.0, color: th().red });
                    self.warnings.len() - 1
                });
                let w = &mut self.warnings[k];
                if let Some(color) = warn {
                    w.color = color;
                    w.faded = (w.faded + step).min(1.0);
                    fading |= w.faded != 1.0;
                } else {
                    w.faded = (w.faded - step).max(0.0);
                    fading |= w.faded != 0.0;
                }
                *tail_color = mix_rgb(th().fg, w.color, smoothstep(w.faded));
            }
        }
        fading
    }

    /// Starts over for another game, whose groups are simply there. Returns whether the settings that
    /// shape the text changed.
    fn follow(&mut self, game: &str, cfg: &Config) -> bool {
        if self.game != game {
            self.game = game.to_string();
            self.fits.clear();
            self.groups.clear();
        }
        let setup = (cfg.bar_groups(), cfg.bar_vram_system, cfg.bar_ram_system, cfg.bar_frame_hitch);
        let resettled = self.setup != setup;
        self.setup = setup;
        resettled
    }

    /// Groups that come and go (frame generation, say) grow in and shrink out. While a game runs the
    /// groups it shows from the start are simply there; the ones gone keep their last text to shrink
    /// away with.
    fn step_groups(&mut self, mut now_shown: Vec<(BarGroup, Vec<BarPiece>)>, cfg: &Config, dt: f32) {
        let step = dt / BAR_ANIM.as_secs_f32();
        let fresh = self.groups.is_empty();
        let mut next = Vec::new();
        for group in cfg.bar_order() {
            let before = self.groups.iter().position(|g| g.group == group).map(|i| self.groups.swap_remove(i));
            if let Some(i) = now_shown.iter().position(|(g, _)| *g == group) {
                let (_, pieces) = now_shown.remove(i);
                let progress = if fresh { 1.0 } else { before.map_or(0.0, |b| b.progress) + step };
                next.push(Growing { group, progress: progress.min(1.0), pieces });
            } else if let Some(before) = before && before.progress - step > 0.0 {
                next.push(Growing { progress: before.progress - step, ..before });
            }
        }
        self.groups = next;
    }

    /// Each group fits its text (`text_w` wide), easing to it both ways: it heads wider at once, and
    /// narrower once its text has stayed narrower a moment, so the gaps stay even without the Bar
    /// wobbling as digits come and go. Widening is quick, so text never sits over the gap for long;
    /// narrowing is gentle. Returns the group's width and whether it still eases.
    fn fit(&mut self, group: BarGroup, text_w: f32, resettled: bool, now: Instant, dt: f32) -> (f32, bool) {
        let Some(f) = self.fits.iter_mut().find(|f| f.group == group) else {
            self.fits.push(Fit { group, target: text_w, width: text_w, narrower: None });
            return (text_w, false);
        };
        if text_w >= f.target - 0.5 || resettled || f.narrower.get_or_insert(now).elapsed() >= BAR_SHRINK_AFTER {
            f.target = text_w;
            f.narrower = None;
        }
        let rate = if f.target > f.width { 20.0 } else { 8.0 };
        f.width += (f.target - f.width) * (dt * rate).min(1.0);
        let easing = (f.target - f.width).abs() >= 0.25;
        if !easing {
            f.width = f.target;
        }
        (f.width, easing)
    }
}

/// The groups to show and what each says. `limit`: how far the GPU and CPU highlights are lit;
/// `frame_min`: the room the frame time's value keeps.
fn game_groups(rec: &Record, hist: &History, cfg: &Config, limit: [f32; 2], frame_min: f32) -> Vec<(BarGroup, Vec<BarPiece>)> {
    // Memory: what the game uses, or the whole system by choice; red when the whole system is
    // nearly full.
    let mem = |label: &str, color: u32, used_key: &str, total_key: &str, game_key: &str, system: bool| {
        let (used, total) = (rec.f(used_key), rec.f(total_key));
        let game = rec.f(game_key).or(used);
        let pct = used.zip(total).filter(|&(_, t)| t > 0.0).map(|(u, t)| u / t * 100.0);
        let shown = if system { used } else { game };
        chip(label, format!("{} GB", num(shown, 1)), color, pct.map_or(th().dim, load), 0.0)
    };
    let usage = |label: &str, color: u32, key: &str, limit: f32| {
        let u = rec.f(key);
        chip(label, format!("{}%", num(u, 0)), color, u.map_or(th().comment, load), limit)
    };
    let ring = hist.lows(LOW_CUTOFFS);
    let frame_gen = frame_gen_label(rec);
    // What the lows are judged against. Under frame generation the presents come in pairs, a
    // generated frame right after each real one, so the slowest gaps are about one real frame
    // apart: judged against the generated rate they would always look bad.
    let fps_avg = match (&frame_gen, rec.f("real")) {
        (Some(_), Some(real)) => real,
        _ => ring.avg_fps.or(rec.f("fps")).unwrap_or(0.0),
    };
    let groups = cfg.bar_groups();
    let mut out = Vec::new();
    for &group in &groups {
        let piece = match group {
            BarGroup::FrameGen => match &frame_gen {
                Some(label) => match rec.f("real") {
                    Some(_) => chip(label, rec.s("fps").unwrap_or("0").into(), frame_gen_color(rec), th().dim, 0.0),
                    None => badge(label, frame_gen_color(rec)),
                },
                None => continue,
            },
            BarGroup::Fps => {
                // With the frame generation chip showing, the FPS is the frames the game renders (the
                // real ones) and the chip has the displayed rate. Without it, the FPS is what is on screen.
                let real = rec.f("real").filter(|_| groups.contains(&BarGroup::FrameGen));
                let fps = match (&frame_gen, real) {
                    (Some(_), Some(real)) => format!("{real:.0}"),
                    _ => rec.s("fps").unwrap_or("0").into(),
                };
                chip("FPS", fps, th().green, th().fg, 0.0)
            }
            BarGroup::Api => match rec.s("api") {
                Some(api) => badge(api_short(api), th().blue),
                None => continue,
            },
            BarGroup::Frame => {
                let (text, color) = match hist.fresh_hitch().filter(|_| cfg.bar_frame_hitch) {
                    Some(ms) => (ms_text(ms), th().red),
                    None => (rec.f("pms").or(rec.f("ms")).map_or("–".into(), ms_text), th().fg),
                };
                let mut c = chip("FT", format!("{text} ms"), th().yellow, color, 0.0);
                if let BarKind::Split { tail_min, .. } = &mut c.kind {
                    *tail_min = frame_min;
                }
                c
            }
            BarGroup::Lows => {
                let [one, tenth] = ring.lows;
                // Tinted by the slower of the two, which says more about stutter.
                let color = tenth.map_or(th().fg, |l| lows_color(l, fps_avg, false));
                chip("LOW", format!("{} / {}", num(one, 0), num(tenth, 0)), th().yellow, color, 0.0)
            }
            // The part that limits the frame rate: its chip deepens.
            BarGroup::Gpu => usage("GPU", th().teal, "gpu_util", limit[0]),
            BarGroup::Cpu => usage("CPU", th().orange, "cpu_pct", limit[1]),
            BarGroup::Vram => mem("VRAM", th().blue, "vram_used", "vram_total", "vram_game", cfg.bar_vram_system),
            BarGroup::Ram => mem("RAM", th().magenta, "ram_used", "ram_total", "ram_game", cfg.bar_ram_system),
            BarGroup::Latency => {
                let total = match (rec.f("lat"), rec.f("to_screen")) {
                    (Some(l), ts) => Some(l + ts.unwrap_or(0.0)),
                    (None, ts) => ts,
                };
                chip("LAT", format!("{} ms", num(total, 0)), th().accent, th().dim, 0.0)
            }
        };
        out.push((group, vec![piece]));
    }
    out
}

/// The Bar style: one slim strip of label|value chips set apart by spacing. Values are white and the
/// hardware's muted, so a warning colour stands out. Frame generation has its own chip only while it
/// runs. A hitch shows its frame time in red for a few seconds, and the chip of the part that limits
/// the frame rate deepens.
/// Draws the Bar into the panel's surface, `anchor` (0 left, 1 right) of the way along its first `view_w` (96-dpi units).
/// Returns whether it is still animating.
pub unsafe fn draw_bar(gfx: &Gfx, rec: &Record, hist: &mut History, cfg: &Config, anchor: f32, view_w: f32) -> Result<bool> {
    let p = Painter::new(gfx, cfg.opacity);
    hist.note_hitches();
    let now = Instant::now();
    let dt = hist.bar.drawn_at.replace(now).map_or(1.0, |t| now.duration_since(t).as_secs_f32());
    let mut animating = hist.bar.step_limits(rec.s("verdict").filter(|_| cfg.show_verdict), dt);

    let mut shown: Vec<Shown> = Vec::new();
    if let Some(status) = rec.s("status") {
        hist.bar.follow("", cfg);
        for piece in [
            chip("FPS", "–".into(), th().comment, th().comment, 0.0),
            BarPiece { text: status.into(), kind: BarKind::Text, color: th().comment },
        ] {
            shown.push(Shown { progress: 1.0, width: piece.width(&p)?, pieces: vec![piece] });
        }
    } else {
        // The frame time's value is as wide as "00.0 ms", so a hitch shows in it without the chip
        // changing size.
        let frame_min = p.width("00.0 ms", &gfx.f_bar)?;
        let mut groups = game_groups(rec, hist, cfg, hist.bar.limit.map(smoothstep), frame_min);
        let bar = &mut hist.bar;
        animating |= bar.fade_warnings(&mut groups, dt);
        let resettled = bar.follow(rec.s("name").unwrap_or(""), cfg);
        bar.step_groups(groups, cfg, dt);
        for i in 0..bar.groups.len() {
            let Growing { group, progress, ref pieces } = bar.groups[i];
            let pieces = pieces.clone();
            let mut text_w = 0.0;
            for piece in &pieces {
                text_w += piece.width(&p)?;
            }
            let (width, easing) = bar.fit(group, text_w, resettled, now, dt);
            animating |= easing || progress < 1.0;
            shown.push(Shown { progress, pieces, width });
        }
    }

    let ease = |t: f32| 1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3);
    // Whole pixels, so the right edge and its rounded corners are as crisp as the left ones.
    let inner: f32 = shown.iter().map(|s| ease(s.progress) * (s.width + BAR_SEP)).sum::<f32>() - BAR_SEP;
    let w = (inner.max(0.0) + 2.0 * BAR_PAD).round();
    // The surface is the widest Bar's width and never moves: the Bar sits in it where its spot puts
    // it, so its width can change every frame without moving the window.
    let left = (anchor.clamp(0.0, 1.0) * (view_w - w).max(0.0)).round();
    // A notch is stuck to its edge: the corners there are pushed off the surface, so only the other two
    // show as round. It has no visible edge against the screen, so its content sits a pixel away from it
    // to look centred.
    let h = BAR_HEIGHT;
    let (top, bottom, nudge) = match (cfg.notched(), cfg.notch_bottom) {
        (true, false) => (-BAR_RADIUS, h, -1.0),
        (true, true) => (0.0, h + BAR_RADIUS, 1.0),
        _ => (0.0, h, 0.0),
    };
    let cy = h / 2.0 + nudge;

    gfx.dc.BeginDraw();
    gfx.dc.Clear(Some(&rgb(0, 0.0)));
    // Corners that run parallel to the chips inside.
    p.rounded(rect(left, top, left + w, bottom), BAR_RADIUS, th().panel, cfg.opacity)?;
    let mut x = left + BAR_PAD;
    for s in &shown {
        let k = ease(s.progress);
        // Growing in: the group fades and scales up from the middle of the room it has so far.
        let growing = k < 0.999;
        let middle = x + k * s.width / 2.0;
        if growing {
            push_growth(gfx, middle, cy, k);
        }
        // Whole pixels: text that slides by fractions of a pixel shimmers as it moves.
        let mut px = (if growing { middle - s.width / 2.0 } else { x }).round();
        for piece in &s.pieces {
            px = piece.draw(&p, px, cy)?;
        }
        if growing {
            gfx.dc.PopLayer();
            gfx.dc.SetTransform(&windows_numerics::Matrix3x2::identity());
        }
        x += k * (s.width + BAR_SEP);
    }
    gfx.dc.EndDraw(None, None)?;
    gfx.swapchain.Present(0, DXGI_PRESENT(0)).ok()?;
    Ok(animating)
}

/// Scales and fades what is drawn next around `(mx, my)`, `k` (0 to 1) of the way in. Undone by
/// `PopLayer` and an identity transform.
unsafe fn push_growth(gfx: &Gfx, mx: f32, my: f32, k: f32) {
    let s = 0.55 + 0.45 * k;
    gfx.dc.SetTransform(&windows_numerics::Matrix3x2 { M11: s, M12: 0.0, M21: 0.0, M22: s, M31: mx * (1.0 - s), M32: my * (1.0 - s) });
    gfx.dc.PushLayer(
        &D2D1_LAYER_PARAMETERS1 {
            contentBounds: rect(-1e6, -1e6, 1e6, 1e6),
            maskTransform: windows_numerics::Matrix3x2::identity(),
            opacity: k,
            layerOptions: D2D1_LAYER_OPTIONS1_NONE,
            ..Default::default()
        },
        None,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_group_widens_quickly_and_narrows_only_after_a_moment() {
        let (mut bar, now) = (BarState::default(), Instant::now());
        assert_eq!(bar.fit(BarGroup::Gpu, 50.0, false, now, 0.01), (50.0, false));
        let (wider, easing) = bar.fit(BarGroup::Gpu, 60.0, false, now, 0.01);
        assert!(easing && (wider - 52.0).abs() < 0.01, "{wider}");
        assert_eq!(bar.fit(BarGroup::Gpu, 60.0, false, now, 1.0), (60.0, false));
        // Narrower text: the room stays, unless the settings changed.
        assert_eq!(bar.fit(BarGroup::Gpu, 40.0, false, now, 1.0), (60.0, false));
        assert_eq!(bar.fit(BarGroup::Gpu, 40.0, true, now, 1.0), (40.0, false));
    }

    #[test]
    fn groups_start_in_place_then_grow_in_and_shrink_out() {
        let (mut bar, cfg) = (BarState::default(), Config::default());
        let group = |g| (g, vec![badge("x", 0)]);
        let progress = |bar: &BarState, g| bar.groups.iter().find(|b| b.group == g).map(|b| b.progress);
        bar.step_groups(vec![group(BarGroup::Fps)], &cfg, 0.07);
        assert_eq!(progress(&bar, BarGroup::Fps), Some(1.0));
        // Half way in, half way out again, gone.
        bar.step_groups(vec![group(BarGroup::Fps), group(BarGroup::FrameGen)], &cfg, 0.14);
        assert!((progress(&bar, BarGroup::FrameGen).unwrap() - 0.5).abs() < 0.01);
        bar.step_groups(vec![group(BarGroup::Fps)], &cfg, 0.07);
        assert!((progress(&bar, BarGroup::FrameGen).unwrap() - 0.25).abs() < 0.01);
        bar.step_groups(vec![group(BarGroup::Fps)], &cfg, 0.14);
        assert_eq!(progress(&bar, BarGroup::FrameGen), None);
    }

    #[test]
    fn a_warning_fades_in_and_back_to_white() {
        let mut bar = BarState::default();
        let mut step = |color, dt| {
            let mut groups = vec![(BarGroup::Gpu, vec![chip("GPU", "96%".into(), 0, color, 0.0)])];
            let fading = bar.fade_warnings(&mut groups, dt);
            let BarKind::Split { tail_color, .. } = groups[0].1[0].kind else { unreachable!() };
            (tail_color, fading)
        };
        assert_eq!(step(th().dim, 0.1), (th().fg, false));
        assert!(step(th().red, 0.1).1);
        assert_eq!(step(th().red, 1.0), (th().red, false));
        assert_eq!(step(th().dim, 1.0), (th().fg, false));
    }
}
