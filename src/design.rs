//! The look of the Bar, floating or attached to an edge as a Notch: its chips, their order and its sizes. The overlay
//! (`src/overlay/bar.rs`) and the settings window's preview both draw from these.

use crate::config::{BarGroup, Config, FpsShown};
use crate::theme::{colors, mix};

/// The Bar's sizes (96-dpi units).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BarSizes {
    pub height: f32,
    /// The room at each end.
    pub pad: f32,
    pub radius: f32,
}

/// A chip: its height, its corners, and the room on each side of its name.
pub const CHIP: (f32, f32) = (24.0, 7.0);
pub const CHIP_PAD: f32 = 7.0;
/// The room on each side of a chip's value.
pub const CHIP_VALUE_PAD: f32 = 5.0;
/// The room on each side of the slash between two numbers, in the newer look.
pub const SLASH_PAD: f32 = 4.0;
/// How strong a chip's colour is behind its name and behind its value.
pub const CHIP_FILL: (f32, f32) = (0.9, 0.18);
/// The newer look (`Config::bar_tags`): a name's tag (its height and corners), the room on each side of the name in it,
/// and the space between it and the number.
pub const TAG: (f32, f32) = (18.0, 4.0);
pub const TAG_PAD: f32 = 6.0;
pub const TAG_SPACE: f32 = 5.0;
/// How far past its number the fill behind a limiting chip reaches, into the space after it: nothing moves.
pub const LIT_END: f32 = 5.0;

/// The line between two families of groups: its height and how strong the text colour is in it.
pub const DIVIDER: (f32, f32) = (16.0, 0.24);
/// The space between a number and its unit.
pub const UNIT_GAP: f32 = 3.0;

/// The font sizes: numbers, a chip's name, and units.
pub const NUM_PX: f32 = 14.0;
pub const TAG_PX: f32 = 12.5;
pub const TINY_PX: f32 = 12.5;

/// The colours of numbers, which stand out, and of names and units, which step back but can still be read over a
/// see-through panel. `soft` is for the Card and the widgets, `label` and `unit` for the Bar.
pub fn bright() -> u32 {
    mix(colors().fg, 0xffffff, 0.6)
}

pub fn soft() -> u32 {
    mix(colors().dim, colors().fg, 0.6)
}

pub fn label() -> u32 {
    mix(colors().dim, colors().comment, 0.4)
}

pub fn unit() -> u32 {
    colors().dim
}

/// A chip's name, on its colour.
pub fn on_chip() -> u32 {
    colors().on_primary
}

/// How far the row's middle is from the middle of its room, so it looks centred. `notch`: None for the Bar, else
/// whether the notch is on the bottom edge. A notch shows no edge at the screen's, so its row sits a pixel closer to it.
pub fn lift(notch: Option<bool>) -> f32 {
    notch.map_or(0.0, |bottom| if bottom { 1.0 } else { -1.0 })
}

pub fn sizes(notch: bool) -> BarSizes {
    BarSizes { height: 42.0, pad: 9.0, radius: if notch { 16.0 } else { 14.0 } }
}

/// The groups the Bar can show, in its own order.
pub const GROUPS: [BarGroup; 9] = {
    use BarGroup::*;
    [Api, Fps, Frame, Lows, Latency, Gpu, Cpu, Vram, Ram]
};

/// The space between the groups `a` and `b`, which stand side by side: those that belong together are closer.
pub fn gap(a: BarGroup, b: BarGroup, cfg: &Config) -> f32 {
    let (near, far) = if cfg.bar_tags { (13.0, 19.0) } else { (4.0, 12.0) };
    // Within a family there is room for a limit's fill already.
    if family(a) == family(b) { near } else { far + lit_room(a, cfg) }
}

/// The room after `g` that a limit's fill reaches into, before a line or the Bar's end. It is
/// always there, so nothing moves when the chip lights.
pub fn lit_room(g: BarGroup, cfg: &Config) -> f32 {
    let lights = cfg.bar_tags && cfg.marks_limit() && matches!(g, BarGroup::Gpu | BarGroup::Cpu);
    if lights { LIT_END } else { 0.0 }
}

/// Which groups belong together.
pub fn family(g: BarGroup) -> u8 {
    use BarGroup::*;
    match g {
        Api => 0,
        Frame | Lows | Latency => 2,
        Gpu | Cpu => 3,
        Vram | Ram => 4,
        _ => 1,
    }
}

/// The name, the number and the unit the preview shows for a group.
pub fn sample(g: BarGroup, cfg: &Config) -> (&'static str, &'static str, &'static str) {
    match g {
        BarGroup::Api => ("DX12", "", ""),
        BarGroup::Fps => match cfg.fps_shown {
            FpsShown::Both => ("DLSS", "142 / 71", ""),
            FpsShown::Screen => ("DLSS", "142", ""),
            FpsShown::Real => ("FPS", "71", ""),
        },
        BarGroup::Frame => ("FT", "7.04", "ms"),
        BarGroup::Lows => ("LOW", "98 / 61", ""),
        BarGroup::Gpu => ("GPU", "87", "%"),
        BarGroup::Cpu => ("CPU", "64", "%"),
        BarGroup::Vram => ("VRAM", if cfg.bar_vram_system { "7.9" } else { "4.1" }, "GB"),
        BarGroup::Ram => ("RAM", if cfg.bar_ram_system { "14.2" } else { "9.8" }, "GB"),
        BarGroup::Latency => ("LAT", "12.4", "ms"),
        BarGroup::Mode | BarGroup::Graph | BarGroup::Spike | BarGroup::Limit => ("", "", ""),
    }
}

/// The width of a group with the preview's figures, from the font's advances (0.6 em for every character).
pub fn group_width(g: BarGroup, cfg: &Config) -> f32 {
    let wide = |s: &str, size: f32| s.chars().count() as f32 * size * 0.6;
    let (name, value, unit) = sample(g, cfg);
    let pad = if cfg.bar_tags { TAG_PAD } else { CHIP_PAD };
    if value.is_empty() {
        return wide(name, TAG_PX) + 2.0 * pad;
    }
    let unit_w = if unit.is_empty() { 0.0 } else { UNIT_GAP + wide(unit, TINY_PX) };
    let number = match value.split_once(" / ").filter(|_| cfg.bar_tags) {
        Some((a, b)) => wide(a, NUM_PX) + wide("/", NUM_PX) + 2.0 * SLASH_PAD + wide(b, NUM_PX),
        None => wide(value, NUM_PX),
    };
    let text = wide(name, TAG_PX) + number + unit_w;
    if !cfg.bar_tags {
        return text + 2.0 * (CHIP_PAD + CHIP_VALUE_PAD);
    }
    text + 2.0 * TAG_PAD + TAG_SPACE
}

/// The width of a whole Bar of `groups` with the preview's figures (the overlay measures its own).
pub fn width(groups: &[BarGroup], notch: bool, cfg: &Config) -> f32 {
    let figures: f32 = groups.iter().map(|g| group_width(*g, cfg)).sum();
    let gaps: f32 = groups.windows(2).map(|w| gap(w[0], w[1], cfg)).sum();
    figures + gaps + groups.last().map_or(0.0, |g| lit_room(*g, cfg)) + 2.0 * sizes(notch).pad
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..Default::default() })]

        /// Any saved order, with figures missing, repeated or unknown: each figure is in it once, the saved ones in the
        /// order they were saved.
        #[test]
        fn any_saved_order_has_every_figure_once(saved in proptest::collection::vec(proptest::option::of(0..GROUPS.len()), 0..14)) {
            let c = Config { bar_order: saved.iter().map(|i| i.map_or("nonsense", |i| GROUPS[i].key()).to_string()).collect(), ..Config::default() };
            let order = c.bar_order();
            prop_assert!(order.len() == GROUPS.len() && GROUPS.iter().all(|g| order.contains(g)), "{:?}", order);
            let mut kept: Vec<BarGroup> = Vec::new();
            for g in saved.into_iter().flatten().map(|i| GROUPS[i]) {
                if !kept.contains(&g) {
                    kept.push(g);
                }
            }
            prop_assert_eq!(order.into_iter().filter(|g| kept.contains(g)).collect::<Vec<_>>(), kept);
        }
    }
}
