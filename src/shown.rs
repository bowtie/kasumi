//! What comes and goes in the overlay and in the preview of it, so both do it alike: each of the stats panel's figures, and
//! whole widgets.

use crate::config::{BarGroup, CardLayout, Config, PanelStyle};
use std::time::{Duration, Instant};

/// How long a figure takes to come or go, and the tick on its row in the settings.
const FIGURE: Duration = Duration::from_millis(420);
const TICK: Duration = Duration::from_millis(260);

/// How long a whole widget takes to fade in or out.
const WIDGET: Duration = Duration::from_millis(320);

/// How much longer something counts as moving than it does: one more draw, so it settles.
const SETTLE: Duration = Duration::from_millis(40);

pub fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Something that is on or off, on its way between the two at an even pace.
#[derive(Clone, Copy, Default)]
struct Way {
    on: bool,
    from: f32,
    since: Option<Instant>,
}

impl Way {
    fn at_rest(on: bool) -> Way {
        Way { on, from: 0.0, since: None }
    }

    /// Heads for `on` from where it is, if that is new.
    fn turn(&mut self, on: bool, time: Duration, now: Instant) {
        if self.on != on {
            *self = Way { on, from: self.at(time, now), since: Some(now) };
        }
    }

    /// How far on it is, 0 to 1. The whole way takes `time`, the rest of one that turned back less.
    fn at(&self, time: Duration, now: Instant) -> f32 {
        let end = if self.on { 1.0 } else { 0.0 };
        let gone = self.since.map_or(1.0, |t| now.saturating_duration_since(t).as_secs_f32() / time.as_secs_f32());
        if gone >= (end - self.from).abs() { end } else { self.from + (end - self.from).signum() * gone }
    }

    fn moving(&self, time: Duration, now: Instant) -> bool {
        self.since.is_some_and(|t| now.saturating_duration_since(t) < time + SETTLE)
    }
}

/// A widget that fades in and out, and the switch for it.
#[derive(Default)]
pub struct Fade(Option<Way>);

impl Fade {
    /// Out of sight: the next time it is on it fades in. One that is new is simply there.
    pub fn hidden() -> Fade {
        Fade(Some(Way::at_rest(false)))
    }

    /// How much of it shows now (0 to 1), when it is to be `on`.
    pub fn step(&mut self, on: bool, now: Instant) -> f32 {
        smoothstep(self.way(on, now))
    }

    /// The same at an even pace, for several things to follow each in its own way.
    pub fn way(&mut self, on: bool, now: Instant) -> f32 {
        let way = self.0.get_or_insert(Way::at_rest(on));
        way.turn(on, WIDGET, now);
        way.at(WIDGET, now)
    }

    pub fn moving(&self) -> bool {
        self.0.is_some_and(|w| w.moving(WIDGET, Instant::now()))
    }
}

/// How far each of the stats panel's figures shows, on its way in or out after it was switched. An empty one has them all as
/// the settings say.
#[derive(Clone, Default)]
pub struct Shown {
    style: PanelStyle,
    figures: Vec<(BarGroup, Way)>,
}

impl Shown {
    /// Takes in what is on now. A figure switched since the last time sets off from where it is; another shape simply has
    /// its own figures, as that change has an animation of its own. Returns whether it is still the same shape.
    pub fn step(&mut self, cfg: &Config, now: Instant) -> bool {
        let same = self.style == cfg.style;
        let old = if same { std::mem::take(&mut self.figures) } else { Vec::new() };
        self.style = cfg.style;
        let figure = |group| {
            let on = cfg.group_on(group).unwrap_or(true);
            let mut way = old.iter().find(|f| f.0 == group).map_or(Way::at_rest(on), |f| f.1);
            way.turn(on, FIGURE, now);
            (group, way)
        };
        self.figures = cfg.group_list().into_iter().map(figure).collect();
        same
    }

    fn way(&self, cfg: &Config, group: BarGroup) -> Way {
        let own = self.figures.iter().find(|f| f.0 == group && self.style == cfg.style);
        own.map_or_else(|| Way::at_rest(cfg.group_on(group).unwrap_or(true)), |f| f.1)
    }

    /// How much of its room `group` has (0 to 1) in the shape `cfg` has. It opens before the figure fades in, and closes
    /// after it has faded out.
    pub fn room(&self, cfg: &Config, group: BarGroup) -> f32 {
        smoothstep(self.way(cfg, group).at(FIGURE, Instant::now()) / 0.75)
    }

    /// How much of `group` itself shows (0 to 1).
    pub fn seen(&self, cfg: &Config, group: BarGroup) -> f32 {
        smoothstep((self.way(cfg, group).at(FIGURE, Instant::now()) - 0.25) / 0.75)
    }

    /// How far the tick on its row is drawn (0 to 1): quick at first, as an answer to the click.
    pub fn tick(&self, cfg: &Config, group: BarGroup) -> f32 {
        let way = self.way(cfg, group);
        let end = if way.on { 1.0 } else { 0.0 };
        let left = 1.0 - way.since.map_or(1.0, |t| (t.elapsed().as_secs_f32() / TICK.as_secs_f32()).min(1.0));
        end + (way.from - end) * left.powi(3)
    }

    pub fn moving(&self) -> bool {
        let now = Instant::now();
        self.figures.iter().any(|f| f.1.moving(FIGURE, now))
    }

    /// Where the Card's parts are now.
    pub fn card(&self, cfg: &Config) -> CardLayout {
        let of = |g| self.room(cfg, g);
        let most = |of: &[f32]| of.iter().copied().fold(0.0, f32::max);
        let header = most(&[BarGroup::Api, BarGroup::Mode].map(of));
        let rows = BarGroup::HARDWARE.map(of).iter().sum();
        let footer = most(&[BarGroup::Latency, BarGroup::Spike, BarGroup::Limit].map(of));
        CardLayout::new(header, of(BarGroup::Graph), rows, footer)
    }

    /// Where the Card's hardware rows start (96-dpi units), from the first one's place.
    pub fn card_places(&self, cfg: &Config) -> Vec<(BarGroup, f32)> {
        let mut top = 0.0;
        let place = |g| {
            let (at, room) = (top, self.room(cfg, g));
            top += CardLayout::ROW * room;
            (room > 0.0).then_some((g, at))
        };
        cfg.card_rows().into_iter().filter_map(place).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig { failure_persistence: None, ..Default::default() })]

        /// Switched back and forth at any moment, it goes on from where it is without a jump, says it is moving until it
        /// is there, and ends where the switch is.
        #[test]
        fn a_fade_never_jumps_or_stops_short(steps in proptest::collection::vec((proptest::bool::ANY, 0u64..400), 1..30)) {
            let mut now = Instant::now();
            let mut fade = Fade::default();
            let mut last = fade.way(steps[0].0, now);
            assert_eq!(last, steps[0].0 as u8 as f32, "a new one is simply there");
            for (on, ms) in steps {
                assert!((fade.way(on, now) - last).abs() < 0.001, "a jump as it is switched");
                now += Duration::from_millis(ms);
                let at = fade.way(on, now);
                assert!((at - last).abs() <= ms as f32 / WIDGET.as_millis() as f32 + 0.001, "{last} to {at} in {ms} ms");
                let there = at == on as u8 as f32;
                assert!(there || fade.0.unwrap().moving(WIDGET, now), "stopped at {at}");
                assert!(there || ms < WIDGET.as_millis() as u64, "not there after {ms} ms");
                last = at;
            }
        }
    }
}
