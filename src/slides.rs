//! Things in a row or a list that slide to their new places when their order changes: the Bar's figures, in the overlay
//! and the preview, and the rows of their list.

use std::time::{Duration, Instant};

/// How long one takes to get to its new place.
const TIME: Duration = Duration::from_millis(260);

/// One of them: where it belongs, where it was drawn last, how far off it was when it set off, and when that was.
#[derive(Clone, Copy)]
struct Item<K> {
    key: K,
    to: f32,
    shown: f32,
    off: f32,
    since: Option<Instant>,
}

impl<K> Item<K> {
    /// One draw past its end, so it settles.
    fn moving(&self) -> bool {
        self.since.is_some()
    }
}

#[derive(Clone)]
pub struct Slides<K>(Vec<Item<K>>);

impl<K> Default for Slides<K> {
    fn default() -> Self {
        Slides(Vec::new())
    }
}

impl<K: Copy + PartialEq> Slides<K> {
    /// What comes next is simply in its place.
    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// Takes in where each belongs, in order. Only a new order has them slide; otherwise they follow at once.
    pub fn step(&mut self, places: &[(K, f32)], now: Instant) {
        let old = std::mem::take(&mut self.0);
        let before = old.iter().map(|i| i.key).filter(|k| places.iter().any(|p| p.0 == *k));
        let after = places.iter().map(|p| p.0).filter(|k| old.iter().any(|i| i.key == *k));
        let reordered = !before.eq(after);
        self.0 = places
            .iter()
            .map(|&(key, to)| {
                let Some(mut i) = old.iter().find(|i| i.key == key).copied() else {
                    return Item { key, to, shown: to, off: 0.0, since: None };
                };
                if reordered && i.to != to {
                    (i.off, i.since) = (i.shown - to, Some(now));
                }
                let left = i.since.map_or(0.0, |t| 1.0 - (now.saturating_duration_since(t).as_secs_f32() / TIME.as_secs_f32()).min(1.0));
                if left == 0.0 {
                    i.since = None;
                }
                Item { to, shown: to + i.off * left.powi(3), ..i }
            })
            .collect();
    }

    /// Lets go of `key` at `at`: it slides from there to its place.
    pub fn release(&mut self, key: K, at: f32, now: Instant) {
        if let Some(i) = self.0.iter_mut().find(|i| i.key == key) {
            (i.shown, i.off, i.since) = (at, at - i.to, Some(now));
        }
    }

    /// Where `key` is now.
    pub fn at(&self, key: K) -> Option<f32> {
        self.0.iter().find(|i| i.key == key).map(|i| i.shown)
    }

    /// How far `key` is from where it belongs.
    pub fn offset(&self, key: K) -> f32 {
        self.0.iter().find(|i| i.key == key).map_or(0.0, |i| i.shown - i.to)
    }

    pub fn moves(&self, key: K) -> bool {
        self.0.iter().any(|i| i.key == key && i.moving())
    }

    pub fn moving(&self) -> bool {
        self.0.iter().any(Item::moving)
    }

    /// The one with the longest way, which passes over the others.
    pub fn lead(&self) -> Option<K> {
        self.0.iter().filter(|i| i.moving() && i.off != 0.0).max_by(|a, b| a.off.abs().total_cmp(&b.off.abs())).map(|i| i.key)
    }
}

/// How much shows (1 to 0) of something at `(start, length)` while `lead` passes over it: they are see-through, and both at
/// once would be a tangle.
pub fn beneath(lead: (f32, f32), (start, length): (f32, f32)) -> f32 {
    let both = (lead.0 + lead.1).min(start + length) - lead.0.max(start);
    1.0 - (both / lead.1.min(length).max(1.0)).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_order_has_them_slide_from_where_they_are() {
        let (mut s, t) = (Slides::default(), Instant::now());
        s.step(&[('a', 0.0), ('b', 10.0), ('c', 30.0)], t);
        assert!(!s.moving());
        // Wider, or one more: at once.
        s.step(&[('a', 0.0), ('b', 12.0), ('x', 20.0), ('c', 40.0)], t);
        assert_eq!((s.moving(), s.at('c')), (false, Some(40.0)));
        s.step(&[('b', 0.0), ('a', 20.0), ('x', 28.0), ('c', 40.0)], t);
        assert_eq!((s.at('a'), s.at('b'), s.moves('c'), s.lead()), (Some(0.0), Some(12.0), false, Some('a')));
        s.step(&[('b', 0.0), ('a', 20.0), ('x', 28.0), ('c', 40.0)], t + TIME / 4);
        let half = s.at('a').unwrap();
        assert!(half > 5.0 && half < 19.0, "{half}");
        // Back again on its way: from there, no jump.
        s.step(&[('a', 0.0), ('b', 12.0), ('x', 28.0), ('c', 40.0)], t + TIME / 4);
        assert!((s.at('a').unwrap() - half).abs() < 0.01);
        s.step(&[('a', 0.0), ('b', 12.0), ('x', 28.0), ('c', 40.0)], t + TIME * 2);
        assert_eq!((s.at('a'), s.at('b'), s.moving()), (Some(0.0), Some(12.0), false));
    }

    #[test]
    fn what_is_passed_over_goes_and_comes_back() {
        assert_eq!(beneath((0.0, 10.0), (10.0, 20.0)), 1.0);
        assert_eq!(beneath((5.0, 10.0), (10.0, 20.0)), 0.5);
        assert_eq!(beneath((15.0, 10.0), (10.0, 20.0)), 0.0);
    }
}
