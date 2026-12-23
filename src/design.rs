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

/// A chip: its height, its corners, and the room on each side of its name and its value.
pub const CHIP: (f32, f32) = (24.0, 7.0);
pub const CHIP_PAD: f32 = 7.0;
/// How strong a chip's colour is behind its name and behind its value, and behind the value where the frame rate is
/// limited.
pub const CHIP_FILL: (f32, f32, f32) = (0.9, 0.18, 0.4);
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
pub fn gap(a: BarGroup, b: BarGroup) -> f32 {
    use BarGroup::*;
    let family = |g| match g {
        Api => 0,
        Frame | Lows | Latency => 2,
        Gpu | Cpu => 3,
        Vram | Ram => 4,
        _ => 1,
    };
    if family(a) == family(b) { 4.0 } else { 12.0 }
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
        BarGroup::Latency => ("LAT", "12", "ms"),
        BarGroup::Mode | BarGroup::Graph | BarGroup::Spike | BarGroup::Limit => ("", "", ""),
    }
}

/// The width of a group with the preview's figures, from the font's advances (0.6 em for every character).
pub fn group_width(g: BarGroup, cfg: &Config) -> f32 {
    let wide = |s: &str, size: f32| s.chars().count() as f32 * size * 0.6;
    let (name, value, unit) = sample(g, cfg);
    if value.is_empty() {
        return wide(name, TAG_PX) + 2.0 * CHIP_PAD;
    }
    let unit_w = if unit.is_empty() { 0.0 } else { UNIT_GAP + wide(unit, TINY_PX) };
    wide(name, TAG_PX) + wide(value, NUM_PX) + unit_w + 4.0 * CHIP_PAD
}

/// The width of a whole Bar of `groups` with the preview's figures (the overlay measures its own).
pub fn width(groups: &[BarGroup], notch: bool, cfg: &Config) -> f32 {
    let figures: f32 = groups.iter().map(|g| group_width(*g, cfg)).sum();
    let gaps: f32 = groups.windows(2).map(|w| gap(w[0], w[1])).sum();
    figures + gaps + 2.0 * sizes(notch).pad
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{PANEL_WINDOW_WIDTH, PanelStyle};

    #[test]
    fn a_notch_row_sits_nearer_its_edge() {
        assert_eq!([None, Some(false), Some(true)].map(lift), [0.0, -1.0, 1.0]);
    }

    #[test]
    fn the_bar_fits_the_window_with_everything_on() {
        for notch in [false, true] {
            let mut c = Config { style: PanelStyle::Bar, bar_notch: notch, ..Config::default() };
            for g in GROUPS {
                if c.bar_group_on(g) == Some(false) {
                    c.toggle_bar_group(g);
                }
            }
            assert_eq!(c.bar_groups(), GROUPS, "its own order until it is changed");
            let (w, h) = c.panel_size();
            assert!(w > 500.0 && w < PANEL_WINDOW_WIDTH, "{w}");
            assert_eq!(h, sizes(notch).height);
        }
    }

    #[test]
    fn a_group_missing_from_a_saved_order_goes_where_it_usually_is() {
        let c = Config { bar_order: ["latency", "fps", "frame", "gpu"].map(String::from).to_vec(), ..Config::default() };
        let order = c.bar_order();
        let at = |g| order.iter().position(|o| *o == g).unwrap();
        assert_eq!(at(BarGroup::Lows), at(BarGroup::Frame) + 1);
        assert_eq!(at(BarGroup::Cpu), at(BarGroup::Gpu) + 1);
        assert_eq!(order.len(), GROUPS.len());
    }
}
