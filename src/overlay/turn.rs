//! The overlay's changes of place: the stats panel turning between a Card and a Bar or moving to another spot, and the
//! widgets gliding to theirs.
//!
//! The panel does it in a window of its own that covers both places. Moving or resizing the window it is drawn in shows
//! the old picture in the new place for a frame.

use std::time::{Duration, Instant};
use crate::overlay::bar::{self, bar_view_width, lay_out};
use crate::overlay::card::{self, card_graph_plot};
use crate::overlay::gfx::Gfx;
use crate::overlay::history::{History, Record};
use crate::overlay::painter::Painter;
use crate::overlay::style::{rect, rgb, th};
use kasumi::config::{Config, PANEL_RADIUS, PANEL_WIDTH, PanelStyle};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED;
use windows::Win32::Graphics::Dxgi::DXGI_PRESENT;
use windows::core::Result;

/// How long a change takes, and the part of that the old figures take to fade out when the shape changes.
const TURN: Duration = Duration::from_millis(320);
const OUT: f32 = 0.35;

/// How far along its way something is at `clock`, both 0 to 1: quick at first, then settling.
fn ease(clock: f32) -> f32 {
    1.0 - (1.0 - clock).powi(3)
}

/// What decides where the stats panel is and what shape it has.
fn placed_as(c: &Config) -> (PanelStyle, bool, (f32, f32)) {
    (c.style, c.notched(), c.panel_spot())
}

/// The settings the panel was last drawn with, and those it is changing from, since when. Kept while the overlay is
/// hidden, so a change made in the settings window shows on the way back to the game.
#[derive(Default)]
pub struct Turn {
    drawn: Option<Config>,
    from: Option<(Start, Instant)>,
    /// Where the panel's box was last drawn on its way: its top-left in physical pixels.
    pub at: (i32, i32),
}

/// What the panel changes from.
#[derive(Clone)]
pub struct Start {
    cfg: Config,
    /// Where its box is if it was on its way already, in the shape it keeps: it goes on from there.
    at: Option<(i32, i32)>,
}

impl Turn {
    /// What the panel is changing from and how far it has come (0 to 1), or None when it isn't.
    pub fn step(&mut self, cfg: &Config, now: Instant) -> Option<(&Start, f32)> {
        if self.drawn.as_ref() != Some(cfg) {
            let before = self.drawn.replace(cfg.clone());
            if let Some(old) = before.filter(|old| placed_as(old) != placed_as(cfg)) {
                let on_its_way = self.from.as_ref().is_some_and(|(start, _)| start.cfg.style == cfg.style);
                self.from = Some((Start { cfg: old, at: on_its_way.then_some(self.at) }, now));
            }
        }
        let clock = now.duration_since(self.from.as_ref()?.1).as_secs_f32() / TURN.as_secs_f32();
        if clock >= 1.0 {
            self.from = None;
        }
        self.from.as_ref().map(|(old, _)| (old, clock))
    }
}

/// A widget's window on its way to another spot (physical pixels). Kept while hidden, like `Turn`.
#[derive(Default)]
pub struct Slide {
    /// The spot it heads for, on which screen.
    heading: Option<((f32, f32), (i32, i32, i32, i32))>,
    from: Option<((i32, i32), Instant)>,
    at: (i32, i32),
}

impl Slide {
    /// Where the window goes now, on its way to `to`: the place of `spot` on the screen `work`. On another screen it is
    /// simply there.
    pub fn step(&mut self, spot: (f32, f32), work: (i32, i32, i32, i32), to: (i32, i32), now: Instant) -> (i32, i32) {
        if let Some(old) = self.heading.replace((spot, work)).filter(|old| *old != (spot, work)) {
            self.from = (old.1 == work).then_some((self.at, now));
        }
        let clock = self.from.map_or(1.0, |(_, since)| now.duration_since(since).as_secs_f32() / TURN.as_secs_f32());
        self.at = match self.from {
            Some((from, _)) if clock < 1.0 => {
                let way = |a: i32, b: i32| mix(a as f32, b as f32, ease(clock)).round() as i32;
                (way(from.0, to.0), way(from.1, to.1))
            }
            _ => to,
        };
        if clock >= 1.0 {
            self.from = None;
        }
        self.at
    }
}

/// The window during a change, big enough for both places, and where they are in it.
pub struct Stage {
    /// Physical pixels: the window's place and size.
    pub pos: (i32, i32),
    pub size: (u32, u32),
    /// The old place, then the new one.
    shapes: [Placed; 2],
    /// Where the old place's box is, when that is not at its spot (96-dpi units).
    start: Option<(f32, f32)>,
    /// The part of the window on the screen (96-dpi units).
    screen: D2D_RECT_F,
}

/// One place: its settings and its own surface's place on the stage (96-dpi units).
struct Placed {
    cfg: Config,
    at: (f32, f32),
    width: f32,
}

impl Stage {
    /// For the panel going from where `start` has it to where `cfg` does.
    pub fn new(start: &Start, cfg: &Config, work: (i32, i32, i32, i32), scale: f32) -> Stage {
        let old = &start.cfg;
        // The old place with everything else as it is now.
        let old = Config {
            style: old.style,
            pos_x: old.pos_x,
            pos_y: old.pos_y,
            bar_x: old.bar_x,
            bar_y: old.bar_y,
            bar_notch: old.bar_notch,
            notch_x: old.notch_x,
            notch_bottom: old.notch_bottom,
            ..cfg.clone()
        };
        let both = [old, cfg.clone()].map(|cfg| {
            let (mut w, h) = cfg.panel_size();
            if cfg.style == PanelStyle::Bar {
                w = bar_view_width(work, scale);
            }
            let (pw, ph) = ((w * scale).round() as i32, (h * scale).round() as i32);
            let pos = cfg.panel_position(work, pw, ph, scale);
            (cfg, pos, (pos.0 + pw, pos.1 + ph), w)
        });
        let mut pos = (both[0].1.0.min(both[1].1.0), both[0].1.1.min(both[1].1.1));
        let mut end = (both[0].2.0.max(both[1].2.0), both[0].2.1.max(both[1].2.1));
        if let Some((x, y)) = start.at {
            let ((left, top), (right, bottom)) = (both[0].1, both[0].2);
            pos = (pos.0.min(x), pos.1.min(y));
            // The Bar's box is narrower than its surface: no further than the screen goes.
            end = (end.0.max((x + right - left).min(work.2)), end.1.max((y + bottom - top).min(work.3)));
        }
        let units = |x: i32, y: i32| ((x - pos.0) as f32 / scale, (y - pos.1) as f32 / scale);
        let ((left, top), (right, bottom)) = (units(work.0, work.1), units(work.2, work.3));
        Stage {
            pos,
            size: ((end.0 - pos.0).max(1) as u32, (end.1 - pos.1).max(1) as u32),
            shapes: both.map(|(cfg, at, _, width)| Placed { cfg, at: units(at.0, at.1), width }),
            start: start.at.map(|(x, y)| units(x, y)),
            screen: rect(left, top, right, bottom),
        }
    }
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// The background of a panel at `area`: near an edge of the `screen` its corners slide past that edge, so against it they
/// are square, as a Notch's.
fn past_edges(area: [f32; 4], radius: f32, screen: &D2D_RECT_F) -> D2D_RECT_F {
    let past = |space: f32| (radius - space.max(0.0)).max(0.0);
    let [left, top, right, bottom] = area;
    rect(left - past(left - screen.left), top - past(top - screen.top), right + past(screen.right - right), bottom + past(screen.bottom - bottom))
}

/// Draws the panel `clock` (0 to 1) of the way through the change. Returns where its box is (see `Turn::at`).
pub unsafe fn draw_turn(gfx: &Gfx, rec: &Record, hist: &mut History, stage: &Stage, clock: f32, scale: f32) -> Result<(i32, i32)> {
    let (x, y) = paint(gfx, rec, hist, stage, clock, scale)?;
    gfx.swapchain.Present(0, DXGI_PRESENT(0)).ok()?;
    Ok((stage.pos.0 + (x * scale).round() as i32, stage.pos.1 + (y * scale).round() as i32))
}

unsafe fn paint(gfx: &Gfx, rec: &Record, hist: &mut History, stage: &Stage, clock: f32, scale: f32) -> Result<(f32, f32)> {
    let opacity = stage.shapes[0].cfg.opacity;
    let p = Painter::new(gfx, opacity);
    // Both Bars have the same groups.
    let laid = match stage.shapes.iter().rev().find(|s| s.cfg.style == PanelStyle::Bar) {
        Some(bar) => Some(lay_out(gfx, rec, hist, &bar.cfg)?),
        None => None,
    };
    // Each place: the panel's box and the radius of its corners.
    let mut boxes = stage.shapes.each_ref().map(|s| {
        let (x, y) = s.at;
        let (left, size, radius) = match &laid {
            Some(laid) if s.cfg.style == PanelStyle::Bar => {
                let sizes = kasumi::design::sizes(s.cfg.bar_notch);
                let (left, width) = laid.span(&s.cfg, s.width);
                (left, (width, sizes.height), sizes.radius)
            }
            _ => (0.0, s.cfg.panel_size(), PANEL_RADIUS),
        };
        ([x + left, y, x + left + size.0, y + size.1], radius)
    });
    if let Some((x, y)) = stage.start {
        let [left, top, right, bottom] = boxes[0].0;
        boxes[0].0 = [x, y, x + right - left, y + bottom - top];
    }
    let turning = stage.shapes[0].cfg.style != stage.shapes[1].cfg.style;
    let whole = |v: f32| (v * scale).round() / scale;
    let t = ease(clock);
    let between = |a: [f32; 4], b: [f32; 4]| -> [f32; 4] {
        // In the same shape the figures travel along, so all of it moves by the same whole pixels.
        std::array::from_fn(|i| if turning { mix(a[i], b[i], t) } else { a[i] + whole((b[i] - a[i]) * t) })
    };
    let area = between(boxes[0].0, boxes[1].0);
    let radius = mix(boxes[0].1, boxes[1].1, t);
    let plate = past_edges(area, radius, &stage.screen);

    // Of two shapes, each has its figures in its own place: only the background moves over them.
    let (now, seen, at) = match (turning, clock < OUT) {
        (true, true) => (0, 1.0 - clock / OUT, boxes[0].0),
        (true, false) => (1, (clock - OUT) / (1.0 - OUT), boxes[1].0),
        (false, _) => (1, 1.0, area),
    };
    let cfg = &stage.shapes[now].cfg;
    let at = (whole(at[0]), whole(at[1]));

    gfx.dc.BeginDraw();
    gfx.dc.Clear(Some(&rgb(0, 0.0)));
    gfx.dc.PushAxisAlignedClip(&stage.screen, D2D1_ANTIALIAS_MODE_ALIASED);
    p.rounded(plate, radius, th().panel, opacity)?;
    gfx.dc.PushAxisAlignedClip(&rect(area[0], area[1], area[2], area[3]), D2D1_ANTIALIAS_MODE_ALIASED);
    p.moved(1.0, at, seen, || {
        if let Some(laid) = laid.as_ref().filter(|_| cfg.style == PanelStyle::Bar) {
            return bar::draw_figures(gfx, cfg, laid);
        }
        card::draw_figures(gfx, rec, hist, PANEL_WIDTH, cfg, &Default::default(), &Default::default())?;
        // Its moving graph has a layer of its own otherwise.
        match card_graph_plot(cfg).filter(|_| rec.s("status").is_none()) {
            Some(r) => p.moved(1.0, (r.left, r.top), 1.0, || card::draw_graph(&p, hist, r.right - r.left, r.bottom - r.top)),
            None => Ok(()),
        }
    })?;
    gfx.dc.PopAxisAlignedClip();
    gfx.dc.PopAxisAlignedClip();
    gfx.dc.EndDraw(None, None)?;
    Ok((area[0], area[1]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_of_place_runs_once_and_waits_while_the_overlay_is_hidden() {
        let (mut turn, t0) = (Turn::default(), Instant::now());
        let at = |ms| t0 + Duration::from_millis(ms);
        let card = Config { style: PanelStyle::Card, ..Config::default() };
        let mut clock = |cfg: &Config, ms| turn.step(cfg, at(ms)).map(|(start, clock)| (start.cfg.style, clock));
        assert_eq!(clock(&card, 0), None, "the first one is simply there");
        assert_eq!(clock(&Config { show_ram: !card.show_ram, ..card.clone() }, 10), None, "a figure less moves nothing");
        // Hidden for a minute, the shape changed meanwhile.
        let bar = Config { style: PanelStyle::Bar, ..card.clone() };
        assert_eq!(clock(&bar, 60_000), Some((PanelStyle::Card, 0.0)));
        assert!((clock(&bar, 60_160).unwrap().1 - 0.5).abs() < 0.01);
        assert_eq!(clock(&bar, 60_400), None);
        assert_eq!(clock(&bar, 60_500), None);
        // Another spot.
        let moved = Config { bar_x: 1.0, notch_x: 1.0, ..bar.clone() };
        assert_eq!(clock(&moved, 61_000), Some((PanelStyle::Bar, 0.0)));
    }

    #[test]
    fn the_panel_goes_on_from_where_it_is_when_sent_elsewhere_on_its_way() {
        let (mut turn, t0) = (Turn::default(), Instant::now());
        let at = |ms| t0 + Duration::from_millis(ms);
        let work = (0, 0, 1920, 1080);
        let spot = |x, y| Config { style: PanelStyle::Card, pos_x: x, pos_y: y, ..Config::default() };
        assert!(turn.step(&spot(0.0, 0.0), at(0)).is_none());
        assert_eq!(turn.step(&spot(1.0, 0.0), at(10)).unwrap().0.at, None);
        turn.at = (700, 20);
        let (start, clock) = turn.step(&spot(0.0, 0.5), at(110)).unwrap();
        assert_eq!((start.at, clock), (Some((700, 20)), 0.0));
        let stage = Stage::new(start, &spot(0.0, 0.5), work, 1.0);
        let rec = Record::parse("");
        unsafe {
            let Ok(gfx) = crate::overlay::gfx::offscreen(stage.size.0, stage.size.1) else { return };
            assert_eq!(draw_turn(&gfx, &rec, &mut History::default(), &stage, 0.0, 1.0).unwrap(), (700, 20));
        }
    }

    #[test]
    fn a_widget_glides_to_another_spot_but_not_to_another_screen() {
        let (mut slide, t0) = (Slide::default(), Instant::now());
        let at = |ms| t0 + Duration::from_millis(ms);
        let (one, two) = ((0, 0, 1000, 1000), (1000, 0, 2000, 1000));
        assert_eq!(slide.step((0.0, 0.0), one, (10, 10), at(0)), (10, 10));
        assert_eq!(slide.step((1.0, 0.0), one, (810, 10), at(100)), (10, 10));
        let half = slide.step((1.0, 0.0), one, (810, 10), at(260));
        assert!(half.0 > 600 && half.0 < 800 && half.1 == 10, "{half:?}");
        assert_eq!(slide.step((1.0, 0.0), one, (810, 10), at(500)), (810, 10));
        assert_eq!(slide.step((1.0, 0.0), two, (1810, 10), at(600)), (1810, 10));
    }

    #[test]
    fn only_corners_at_an_edge_of_the_screen_are_square() {
        let screen = rect(0.0, 0.0, 1000.0, 500.0);
        assert_eq!(past_edges([16.0, 100.0, 300.0, 140.0], 14.0, &screen), rect(16.0, 100.0, 300.0, 140.0));
        assert_eq!(past_edges([700.0, 0.0, 1000.0, 40.0], 14.0, &screen), rect(700.0, -14.0, 1014.0, 40.0));
    }

    /// Draws whole changes, offscreen. Direct2D reports a drawing mistake (a clip left open, say) at the end of
    /// a frame.
    #[test]
    fn every_step_of_a_change_draws() {
        let line = "name=x|fps=142|real=71|ratio=2.0|fg_kind=DLSS|api=Direct3D 12|ms=7.04|gpu_util=97|cpu_pct=38|lat=24.1|verdict=GPU bound|vram_used=9.1|vram_total=16|ram_used=14|ram_total=32";
        let rec = Record::parse(&line.replace('|', "\u{1f}"));
        let base = Config::default();
        let card = Config { style: PanelStyle::Card, ..base.clone() };
        let far = Config { pos_x: 1.0, pos_y: 1.0, ..card.clone() };
        let bar = Config { style: PanelStyle::Bar, bar_notch: false, bar_x: 0.0, bar_y: 1.0, ..base.clone() };
        let notch = Config { style: PanelStyle::Bar, bar_notch: true, notch_x: 1.0, notch_bottom: false, ..base };
        for (old, cfg) in [(&card, &bar), (&notch, &card), (&bar, &notch), (&card, &far)] {
            let stage = Stage::new(&Start { cfg: old.clone(), at: None }, cfg, (0, 0, 1920, 1080), 1.0);
            let mut hist = History::default();
            unsafe {
                let Ok(gfx) = crate::overlay::gfx::offscreen(stage.size.0, stage.size.1) else { return };
                for clock in [0.0, 0.2, 0.34, 0.5, 0.8, 0.99] {
                    paint(&gfx, &rec, &mut hist, &stage, clock, 1.0).unwrap();
                }
            }
        }
    }
}
