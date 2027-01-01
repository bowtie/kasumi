//! The stats panel as a bar or a notch.

use std::time::{Duration, Instant};
use crate::overlay::WIDTH;
use crate::overlay::bar_parts::{badge, BarKind, BarPiece, chip, Pair, Parts, plain};
use crate::overlay::figures::{Figures, lost_short};
use crate::overlay::gfx::Gfx;
use crate::overlay::history::{History, Record};
use crate::overlay::painter::Painter;
use crate::overlay::style::{mix_rgb, rect, rgb, th};
use kasumi::design::{bright, family, gap, label, lift, lit_room, sizes, DIVIDER, LIT_END};
use kasumi::config::{BarGroup, Config};
use kasumi::slides::{beneath, Slides};
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Dxgi::DXGI_PRESENT;
use windows::core::Result;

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

/// How long a chip takes to fade to its warning colour and back.
pub const BAR_WARN_FADE: Duration = Duration::from_millis(300);

/// How long a limit highlight takes to fade in or out.
pub const BAR_LIMIT_FADE: Duration = Duration::from_millis(220);

/// How long a group takes to make room for a longer text, which shows only once it fits: quick, so no figure lags.
const BAR_GROW: Duration = Duration::from_millis(120);

/// How long the real frame rate takes to come in beside the other one, or to go, as frame generation starts or stops.
const PAIR_ANIM: Duration = Duration::from_millis(350);

/// How long a group takes to glide back to a shorter text's width.
const BAR_GLIDE: Duration = Duration::from_millis(500);

/// How long a group keeps the room of a longer text, so a figure that goes back and forth (99%, 100%) moves nothing.
const BAR_HOLD: Duration = Duration::from_secs(2);

/// How long a Bar group takes to grow in or shrink out.
pub const BAR_ANIM: Duration = Duration::from_millis(400);

/// How much of the Bar's surface is on the screen (96-dpi units): all of it, unless the work area is
/// narrower, as at a high scale on a small display.
pub fn bar_view_width(work: (i32, i32, i32, i32), scale: f32) -> f32 {
    let room = (work.2 - work.0) as f32 / scale - 2.0 * kasumi::config::PANEL_MARGIN;
    WIDTH.min(room).max(200.0)
}

fn smoothstep(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// A fade at `now`, a `step` closer to `target`. It stays there once it has arrived.
fn toward(now: f32, target: f32, step: f32) -> f32 {
    now + (target - now).clamp(-step, step)
}

/// What has a room of its own: a group, or (true) the second number of its pair.
type Tenant = (BarGroup, bool);

/// The room a tenant has: the width drawn, and its glide from one width to another.
struct Fit {
    of: Tenant,
    width: f32,
    from: f32,
    to: f32,
    since: Instant,
    /// The widths its text took in the last `BAR_HOLD` that no later one reached, widest first.
    recent: std::collections::VecDeque<(Instant, f32)>,
    /// What its pieces last said that had room (name, its colour, value), and the room there was beyond that.
    said: Vec<(String, u32, Option<String>)>,
    spare: f32,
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
    group: BarGroup,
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
    groups: Vec<Growing>,
    /// How far the real frame rate has come in (0 to 1), and what it last was, to go with.
    pair: (f32, Option<Pair>),
    /// Where each group is, and the Bar's end (None), while a new order has them change places.
    slides: Slides<Option<BarGroup>>,
    /// How far the GPU and CPU limit highlights have faded in (0 to 1).
    limit: [f32; 2],
    /// How far the Card's spike chip has faded in (0 to 1), and the frame time it names.
    chip: (f32, f32),
    warnings: Vec<Warning>,
}

impl BarState {
    /// The seconds since the panel was last drawn, at most a frame or two: at rest it is drawn twice a second, and a
    /// change that starts then would be over in one step.
    fn tick(&mut self, now: Instant) -> f32 {
        self.drawn_at.replace(now).map_or(1.0, |t| now.duration_since(t).as_secs_f32().min(0.034))
    }

    /// Fades the limit highlights towards `verdict` and the spike chip towards `spike` (a hitch's frame time), for the
    /// Card. Returns how far the GPU's and the CPU's are lit, how far the chip shows and with what time (the last one
    /// while it fades out), and whether any still fades.
    pub fn light(&mut self, verdict: Option<&str>, spike: Option<f32>) -> ([f32; 2], (f32, f32), bool) {
        let dt = self.tick(Instant::now());
        let mut fading = self.step_limits(verdict, dt);
        let step = dt / BAR_WARN_FADE.as_secs_f32();
        let (shows, ms) = &mut self.chip;
        *ms = spike.unwrap_or(*ms);
        let target = if spike.is_some() { 1.0 } else { 0.0 };
        *shows = toward(*shows, target, step);
        fading |= *shows != target;
        (self.limit.map(smoothstep), (smoothstep(*shows), *ms), fading)
    }

    pub fn clear_warnings(&mut self) {
        self.warnings.clear();
        self.chip = (0.0, 0.0);
    }

    /// Fades the limit highlights on the GPU and CPU chips, nothing moving. Returns whether they still fade.
    fn step_limits(&mut self, verdict: Option<&str>, dt: f32) -> bool {
        let step = dt / BAR_LIMIT_FADE.as_secs_f32();
        let mut fading = false;
        for (t, which) in self.limit.iter_mut().zip(["GPU bound", "CPU bound"]) {
            let target = if verdict == Some(which) { 1.0 } else { 0.0 };
            *t = toward(*t, target, step);
            fading |= *t != target;
        }
        fading
    }

    /// Values are in the plain colour `base`. A warning (a hitch, 95% load, memory nearly full, lows far under the average)
    /// is the value colour the group asked for: the number fades to it and back. The chip keeps its
    /// colours, which only a limit lights up. Returns whether any still fades.
    fn fade_warnings(&mut self, groups: &mut [(BarGroup, Vec<BarPiece>)], base: u32, dt: f32) -> bool {
        let step = dt / BAR_WARN_FADE.as_secs_f32();
        let mut fading = false;
        for (group, pieces) in groups {
            for (i, piece) in pieces.iter_mut().enumerate() {
                let BarKind::Split { tail_color, warned, .. } = &mut piece.kind else { continue };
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
                *warned = smoothstep(w.faded);
                *tail_color = mix_rgb(base, w.color, *warned);
            }
        }
        fading
    }

    /// Starts over for another game, whose groups are simply there.
    fn follow(&mut self, game: &str) {
        if self.game != game {
            self.game = game.to_string();
            self.fits.clear();
            self.groups.clear();
            self.slides.clear();
        }
    }

    /// The real frame rate comes in beside the other one and goes again with its last figures. Returns whether it is on
    /// its way. A game that generates frames from the start simply has it.
    fn step_pair(&mut self, groups: &mut [(BarGroup, Vec<BarPiece>)], dt: f32) -> bool {
        let fresh = self.groups.is_empty();
        let piece = groups.iter_mut().find(|g| g.0 == BarGroup::Fps).and_then(|g| g.1.first_mut());
        let now = piece.as_ref().and_then(|p| p.pair.clone());
        let target = if now.is_some() { 1.0 } else { 0.0 };
        let (progress, last) = &mut self.pair;
        *progress = if fresh || piece.is_none() { target } else { toward(*progress, target, dt / PAIR_ANIM.as_secs_f32()) };
        *last = now.or(last.take()).filter(|_| *progress > 0.0);
        if last.is_none() {
            self.fits.retain(|f| f.of != (BarGroup::Fps, true));
        }
        if let Some(piece) = piece {
            piece.pair = last.clone().map(|pair| Pair { open: smoothstep(*progress), ..pair });
        }
        *progress != target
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

    /// Each group fits its text (`text_w` wide): it makes room for a longer one, and back once the longer one has not been
    /// needed for `BAR_HOLD`. Returns the group's width and whether it is still on its way.
    fn fit(&mut self, of: Tenant, text_w: f32, now: Instant) -> (f32, bool) {
        let i = self.fits.iter().position(|f| f.of == of).unwrap_or_else(|| {
            self.fits.push(Fit { of, width: text_w, from: text_w, to: text_w, since: now, recent: Default::default(), said: Vec::new(), spare: 0.0 });
            self.fits.len() - 1
        });
        let f = &mut self.fits[i];
        while f.recent.front().is_some_and(|r| now.duration_since(r.0) >= BAR_HOLD) {
            f.recent.pop_front();
        }
        while f.recent.back().is_some_and(|r| r.1 <= text_w) {
            f.recent.pop_back();
        }
        f.recent.push_back((now, text_w));
        let target = f.recent[0].1;
        let time = if f.to > f.from { BAR_GROW } else { BAR_GLIDE };
        let t = (now.duration_since(f.since).as_secs_f32() / time.as_secs_f32()).min(1.0);
        f.width = if t < 1.0 { f.from + (f.to - f.from) * smoothstep(t) } else { f.to };
        if target != f.to {
            (f.from, f.to, f.since) = (f.width, target, now);
        }
        (f.width, f.width != f.to)
    }

    /// While a group (`text_w` wide) has no room yet for what its pieces say, they go on saying what they last did, in the
    /// same place, so a number never runs over the chip or its neighbour and only what is new appears.
    fn wait_for_room(&mut self, of: Tenant, text_w: f32, pieces: &mut [BarPiece]) {
        let Some(f) = self.fits.iter_mut().find(|f| f.of == of) else { return };
        if text_w <= f.width + 0.01 {
            let said = |p: &BarPiece| (p.text.clone(), p.color, if let BarKind::Split { tail, .. } = &p.kind { Some(tail.clone()) } else { None });
            f.said = pieces.iter().map(said).collect();
            f.spare = f.width - text_w;
        } else if f.said.len() == pieces.len() {
            for (piece, (name, color, value)) in pieces.iter_mut().zip(&f.said) {
                piece.text.clone_from(name);
                (piece.color, piece.spare) = (*color, Some(f.spare));
                if let (BarKind::Split { tail, .. }, Some(value)) = (&mut piece.kind, value) {
                    tail.clone_from(value);
                }
            }
        }
    }
}

/// The groups to show and what each says. `limit`: how far the GPU and CPU highlights are lit.
fn game_groups(rec: &Record, hist: &History, cfg: &Config, limit: [f32; 2]) -> Vec<(BarGroup, Vec<BarPiece>)> {
    let groups = cfg.bar_groups();
    let says = Figures { rec, hist, system: [cfg.bar_vram_system, cfg.bar_ram_system], hitch: cfg.bar_frame_hitch, limit };
    let lost = lost_short(rec);
    let mut out = Vec::new();
    for &group in &groups {
        let piece = match group {
            BarGroup::Fps => says.fps(cfg.fps_shown, lost.is_some()),
            BarGroup::Api => match (lost, rec.s("api")) {
                (Some(notice), _) => badge(notice, th().orange),
                (None, Some(api)) => badge(api_short(api), th().api()),
                (None, None) => continue,
            },
            BarGroup::Frame => says.frame(),
            BarGroup::Lows => says.lows(),
            // The part that limits the frame rate lights up.
            BarGroup::Gpu | BarGroup::Cpu | BarGroup::Vram | BarGroup::Ram => says.load(group),
            BarGroup::Latency => says.latency(),
            // Only on the Card.
            BarGroup::Mode | BarGroup::Spike | BarGroup::Graph | BarGroup::Limit => continue,
        };
        out.push((group, vec![piece]));
    }
    out
}

fn ease(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

/// The space before the group at `i`: the one to the group before it, or while that comes or goes, part way to the
/// one before that.
fn gap_before(shown: &[Shown], i: usize, cfg: &Config) -> f32 {
    let (mut space, mut open) = (0.0, 1.0);
    for before in shown[..i].iter().rev() {
        let k = ease(before.progress);
        space += open * k * gap(before.group, shown[i].group, cfg);
        open *= 1.0 - k;
    }
    space
}

/// How much of a line stands before the group at `i` (0 to 1): all of it where the group before is of another family,
/// part of it while that one comes or goes.
fn parted(shown: &[Shown], i: usize) -> f32 {
    let (mut line, mut open) = (0.0, 1.0);
    for before in shown[..i].iter().rev() {
        let k = ease(before.progress);
        if family(before.group) != family(shown[i].group) {
            line += open * k;
        }
        open *= 1.0 - k;
    }
    line
}

/// The Bar's groups as they stand this time.
pub struct Laid {
    shown: Vec<Shown>,
    /// Where each starts, after the Bar's padding, and how much of it shows while another passes over it.
    at: Vec<f32>,
    seen: Vec<f32>,
    /// The one that passes over the others: drawn last.
    lead: Option<usize>,
    /// How wide they are together.
    inner: f32,
    pub animating: bool,
}

impl Laid {
    /// The Bar's left edge on the first `view_w` (96-dpi units) of its surface, and its width.
    pub fn span(&self, cfg: &Config, view_w: f32) -> (f32, f32) {
        // Whole pixels, so the right edge and its rounded corners are as crisp as the left ones.
        let width = (self.inner + 2.0 * sizes(cfg.bar_notch).pad).round();
        // The surface is the widest Bar's width and never moves: the Bar sits in it where its spot puts
        // it, so its width can change every frame without moving the window.
        ((cfg.panel_spot().0.clamp(0.0, 1.0) * (view_w - width).max(0.0)).round(), width)
    }
}

/// Lays out the Bar, floating or as a notch: one slim strip of figures (see `Parts`). Frame generation shows only while
/// it runs. A warning turns its value yellow or red, and what limits the frame rate lights up.
pub unsafe fn lay_out(gfx: &Gfx, rec: &Record, hist: &mut History, cfg: &Config) -> Result<Laid> {
    let p = Painter::new(gfx, cfg.opacity);
    let parts = Parts { p: &p, tags: cfg.bar_tags };
    hist.note_hitches();
    let dt = hist.bar.tick(Instant::now());
    let mut animating = hist.bar.step_limits(rec.s("verdict").filter(|_| cfg.marks_limit()), dt);

    let mut shown: Vec<Shown> = Vec::new();
    let status = rec.s("status");
    if let Some(status) = status {
        hist.bar.follow("");
        let fps = chip("FPS", "–".into(), th().comment, th().comment, 0.0);
        for (group, piece) in [(BarGroup::Fps, fps), (BarGroup::Api, plain(status, label()))] {
            shown.push(Shown { group, progress: 1.0, width: parts.width(&piece)?, pieces: vec![piece] });
        }
    } else {
        let mut groups = game_groups(rec, hist, cfg, hist.bar.limit.map(smoothstep));
        let bar = &mut hist.bar;
        animating |= bar.fade_warnings(&mut groups, bright(), dt);
        bar.follow(rec.s("name").unwrap_or(""));
        animating |= bar.step_pair(&mut groups, dt);
        bar.step_groups(groups, cfg, dt);
        for i in 0..bar.groups.len() {
            let Growing { group, progress, ref pieces } = bar.groups[i];
            let mut pieces = pieces.clone();
            let mut text_w = 0.0;
            for piece in &pieces {
                text_w += parts.width(piece)?;
            }
            let now = Instant::now();
            let (mut width, mut easing) = bar.fit((group, false), text_w, now);
            bar.wait_for_room((group, false), text_w, &mut pieces);
            if let Some(piece) = pieces.first_mut() && let Some(mut pair) = piece.pair.take() {
                // The second number has a room of its own, so neither number moves the other.
                let text_w = parts.pair_width(&pair)?;
                let (room, moving) = bar.fit((group, true), text_w, now);
                let mut real = [plain(&pair.real, 0)];
                bar.wait_for_room((group, true), text_w, &mut real);
                let [real] = real;
                (pair.spare, pair.real, pair.room) = (real.spare.unwrap_or(room - text_w), real.text, room);
                pair.wider = parts.name_width(&pair.name)? - parts.name_width(&piece.text)?;
                width += pair.taken();
                easing |= moving;
                piece.pair = Some(pair);
            }
            animating |= easing || progress < 1.0;
            shown.push(Shown { group, progress, pieces, width });
        }
    }

    let mut places = Vec::new();
    let mut inner = 0.0;
    for (i, s) in shown.iter().enumerate() {
        let k = ease(s.progress);
        inner += k * gap_before(&shown, i, cfg);
        places.push((Some(s.group), inner));
        inner += k * s.width;
    }
    inner += shown.last().map_or(0.0, |s| ease(s.progress) * lit_room(s.group, cfg));
    places.push((None, inner));
    let slides = &mut hist.bar.slides;
    slides.step(&places, Instant::now());
    let at: Vec<f32> = places.iter().filter_map(|p| slides.at(p.0)).collect();
    let lead = slides.lead().and_then(|g| shown.iter().position(|s| Some(s.group) == g));
    let spans: Vec<(f32, f32)> = shown.iter().zip(&at).map(|(s, x)| (*x, ease(s.progress) * s.width)).collect();
    let seen = (0..shown.len()).map(|i| lead.filter(|l| *l != i).map_or(1.0, |l| beneath(spans[l], spans[i]))).collect();
    animating |= slides.moving();
    Ok(Laid { shown, seen, lead, inner: at.last().copied().unwrap_or(inner), at, animating })
}

/// The Bar's background with its left edge at `left`. Where a notch is stuck to an edge of the screen, its corners are
/// pushed past the edge, so only the others show as round.
fn plate(cfg: &Config, left: f32, width: f32) -> D2D_RECT_F {
    let sizes = sizes(cfg.bar_notch);
    let past = cfg.attached().map(|on| if on { sizes.radius } else { 0.0 });
    rect(left - past[0], -past[1], left + width + past[2], sizes.height + past[3])
}

/// Draws the Bar's figures, its left edge at 0.
pub unsafe fn draw_figures(gfx: &Gfx, cfg: &Config, laid: &Laid) -> Result<()> {
    let p = Painter::new(gfx, cfg.opacity);
    let parts = Parts { p: &p, tags: cfg.bar_tags };
    let sizes = sizes(cfg.bar_notch);
    let cy = sizes.height / 2.0 + lift(cfg.notch_edge());
    if cfg.bar_tags {
        for i in 1..laid.shown.len() {
            let s = &laid.shown[i];
            let line = parted(&laid.shown, i);
            if line == 0.0 {
                continue;
            }
            // In the middle of what shows as space before the group: a limit's fill takes some of it.
            let filled = laid.shown[i - 1].pieces.iter().map(|p| if let BarKind::Split { strength, .. } = p.kind { strength * LIT_END } else { 0.0 }).fold(0.0, f32::max);
            let x = (sizes.pad + laid.at[i] - (gap_before(&laid.shown, i, cfg) - filled) / 2.0).round();
            let bounds = rect(x, cy - DIVIDER.0 / 2.0, x + 1.0, cy + DIVIDER.0 / 2.0);
            p.rounded(p.snapped(bounds), 0.0, th().text, DIVIDER.1 * line * ease(s.progress) * laid.seen[i])?;
        }
    }
    let others = (0..laid.shown.len()).filter(|i| laid.lead != Some(*i));
    for i in others.chain(laid.lead) {
        let (s, x, seen) = (&laid.shown[i], sizes.pad + laid.at[i], laid.seen[i]);
        let k = ease(s.progress);
        // Growing in: the group fades and scales up from the middle of the room it has so far.
        let growing = k < 0.999;
        let middle = x + k * s.width / 2.0;
        // Whole pixels: text that slides by fractions of a pixel shimmers as it moves.
        let mut px = (if growing { middle - s.width / 2.0 } else { x }).round();
        let mut draw = || -> Result<()> {
            // The last piece takes the room the group has beyond its text.
            let end = px + s.width;
            for (i, piece) in s.pieces.iter().enumerate() {
                let width = if i + 1 == s.pieces.len() { end - px } else { parts.width(piece)? };
                parts.draw(piece, px, cy, width)?;
                px += width;
            }
            Ok(())
        };
        if growing {
            let size = 0.55 + 0.45 * k;
            // Gone before its neighbours close in on it.
            let faded = ((k - 0.4) / 0.6).max(0.0);
            p.moved(size, (middle * (1.0 - size), cy * (1.0 - size)), faded * seen, draw)?;
        } else if seen < 1.0 {
            p.moved(1.0, (0.0, 0.0), seen, draw)?;
        } else {
            draw()?;
        }
    }
    Ok(())
}

/// Draws the Bar into the first `view_w` (96-dpi units) of the panel's surface. Returns whether it is still animating.
pub unsafe fn draw_bar(gfx: &Gfx, rec: &Record, hist: &mut History, cfg: &Config, view_w: f32) -> Result<bool> {
    let laid = lay_out(gfx, rec, hist, cfg)?;
    let (left, width) = laid.span(cfg, view_w);
    let p = Painter::new(gfx, cfg.opacity);
    let sizes = sizes(cfg.bar_notch);
    gfx.dc.BeginDraw();
    gfx.dc.Clear(Some(&rgb(0, 0.0)));
    // The surface goes on a little past the screen's right and bottom edge, onto a monitor beside this one.
    gfx.dc.PushAxisAlignedClip(&rect(0.0, 0.0, view_w, sizes.height), D2D1_ANTIALIAS_MODE_ALIASED);
    let filled = p.rounded(plate(cfg, left, width), sizes.radius, th().panel, cfg.opacity);
    gfx.dc.PopAxisAlignedClip();
    filled?;
    p.moved(1.0, (left, 0.0), 1.0, || draw_figures(gfx, cfg, &laid))?;
    gfx.dc.EndDraw(None, None)?;
    gfx.swapchain.Present(0, DXGI_PRESENT(0)).ok()?;
    Ok(laid.animating)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..Default::default() })]

        /// Whatever widths a figure's text takes and however far apart the draws are: its room never leaves the widths the
        /// text has had, and once the text has kept one width for long enough, the room is that width.
        #[test]
        fn a_figures_room_stays_among_its_texts_widths_and_settles_on_the_last(draws in proptest::collection::vec((20.0f32..90.0, 1u64..700), 1..80)) {
            let mut bar = BarState::default();
            let mut now = Instant::now();
            let (mut low, mut high) = (f32::MAX, f32::MIN);
            let mut last = 0.0;
            for (text_w, ms) in draws {
                now += Duration::from_millis(ms);
                (low, high, last) = (low.min(text_w), high.max(text_w), text_w);
                let (width, _) = bar.fit((BarGroup::Cpu, false), text_w, now);
                prop_assert!(width >= low - 0.001 && width <= high + 0.001, "{} outside {} to {}", width, low, high);
            }
            // The same text from here on: the hold runs out, then the glide.
            for wait in [BAR_HOLD, BAR_GLIDE] {
                now += wait;
                bar.fit((BarGroup::Cpu, false), last, now);
            }
            let (width, moving) = bar.fit((BarGroup::Cpu, false), last, now);
            prop_assert!((width - last).abs() < 0.001 && !moving, "{} for {}", width, last);
        }

        /// Whatever a figure says and however far apart the draws are: what is drawn always fits its room, and it is the
        /// newest text as soon as there was time to make room for it.
        #[test]
        fn a_figure_never_says_more_than_it_has_room_for(draws in proptest::collection::vec((0u32..100_000, 1u64..700), 1..80)) {
            let mut bar = BarState::default();
            let mut now = Instant::now();
            // Every character ten wide.
            let wide = |p: &BarPiece| if let BarKind::Split { tail, .. } = &p.kind { 10.0 * (p.text.len() + tail.len()) as f32 } else { 0.0 };
            for (value, ms) in draws {
                now += Duration::from_millis(ms);
                let newest = chip("CPU", value.to_string(), 0, 0, 0.0);
                for wait in [Duration::ZERO, BAR_GROW] {
                    now += wait;
                    let mut piece = [newest.clone()];
                    let (width, _) = bar.fit((BarGroup::Cpu, false), wide(&newest), now);
                    bar.wait_for_room((BarGroup::Cpu, false), wide(&newest), &mut piece);
                    prop_assert!(wide(&piece[0]) <= width + 0.01, "{} in {}", wide(&piece[0]), width);
                    prop_assert!(wait.is_zero() || wide(&piece[0]) == wide(&newest), "still waiting");
                }
            }
        }

        /// However often frame generation starts and stops and however far apart the draws are: the real frame rate is
        /// never opened or closed in a jump, and it is whole, or gone with its room, once there was time for it.
        #[test]
        fn the_real_frame_rate_comes_and_goes_smoothly(runs in proptest::collection::vec((any::<bool>(), 0.001f32..0.034, 1usize..60), 1..30)) {
            let mut bar = BarState::default();
            let mut before = None;
            for (on, dt, draws) in runs {
                for draw in 1..=draws {
                    let mut piece = chip("FPS", "140".into(), 0, 0, 0.0);
                    piece.pair = on.then(|| Pair::new("DLSS", 0, "70"));
                    let mut groups = vec![(BarGroup::Fps, vec![piece])];
                    let moving = bar.step_pair(&mut groups, dt);
                    let open = groups[0].1[0].pair.as_ref().map_or(0.0, |p| p.open);
                    bar.step_groups(groups, &Config::default(), dt);
                    // The steepest a smoothstep gets is 1.5.
                    let most = 1.5 * dt / PAIR_ANIM.as_secs_f32() + 0.001;
                    prop_assert!(before.is_none_or(|was: f32| (open - was).abs() <= most), "{:?} to {}", before, open);
                    if draw as f32 * dt > PAIR_ANIM.as_secs_f32() + dt {
                        prop_assert_eq!((moving, open), (false, if on { 1.0 } else { 0.0 }));
                        prop_assert_eq!(bar.pair.1.is_some(), on);
                    }
                    before = Some(open);
                }
            }
        }

        /// Whatever limits come and go and however far apart the draws are: a highlight never moves away from where
        /// the limit wants it, so one that has arrived holds still.
        #[test]
        fn a_limit_highlight_only_moves_towards_its_limit(draws in proptest::collection::vec((0..3usize, 0.001f32..0.05), 1..200)) {
            let mut bar = BarState::default();
            let mut verdict = 0;
            for (turn, dt) in draws {
                // Mostly the same limit as before, so that highlights arrive and stay.
                if dt > 0.045 {
                    verdict = turn;
                }
                let before = bar.limit;
                let fading = bar.step_limits([None, Some("GPU bound"), Some("CPU bound")][verdict], dt);
                for (i, (was, now)) in before.iter().zip(bar.limit).enumerate() {
                    let target = if verdict == i + 1 { 1.0 } else { 0.0 };
                    prop_assert!((target - now).abs() <= (target - was).abs(), "from {} to {} on the way to {}", was, now, target);
                }
                prop_assert_eq!(fading, bar.limit != [verdict == 1, verdict == 2].map(|on| on as u8 as f32));
            }
        }
    }

    #[test]
    fn the_space_between_groups_closes_smoothly_when_one_goes() {
        let shown = |progress: f32| -> Vec<Shown> {
            [(BarGroup::Fps, 1.0), (BarGroup::Frame, progress), (BarGroup::Lows, 1.0), (BarGroup::Gpu, 1.0)].into_iter().map(|(group, progress)| Shown { group, progress, pieces: Vec::new(), width: 0.0 }).collect()
        };
        let widths = |progress| -> f32 {
            let s = shown(progress);
            (0..s.len()).map(|i| ease(s[i].progress) * gap_before(&s, i, &Config { bar_tags: false, ..Config::default() })).sum()
        };
        assert_eq!(widths(1.0), 28.0);
        let mut last = widths(0.0);
        assert_eq!(last, 24.0, "as if it had never been there");
        for step in 1..=50 {
            let now = widths(step as f32 / 50.0);
            assert!((now - last).abs() < 1.0, "jumps from {last} to {now}");
            last = now;
        }
    }
}
