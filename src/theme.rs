//! Colour themes for the overlay panel and the settings window. Kasumi's own look (Tokyo Night) is
//! the default; the others are the opencode desktop themes, whose eight-colour palettes
//! (`themes_data.rs`) are turned into the colours both programs draw with. The choice is kept in the
//! config (`Config::theme`, the theme's id) and picked up by each program with `set`.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::themes_data::THEMES;

/// Every colour the overlay panel and the settings window use, as 0xRRGGBB.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Colors {
    // The overlay panel (and the preview of it).
    pub panel: u32,
    pub section: u32,
    pub divider: u32,
    pub fg: u32,
    pub dim: u32,
    pub comment: u32,
    pub blue: u32,
    pub teal: u32,
    pub green: u32,
    pub yellow: u32,
    pub orange: u32,
    pub red: u32,
    pub magenta: u32,
    // The settings window.
    pub bg_deep: u32,
    pub bg: u32,
    pub surface: u32,
    pub line: u32,
    pub line_soft: u32,
    pub text: u32,
    pub text_2: u32,
    pub muted: u32,
    pub faint: u32,
    pub accent: u32,
    pub danger: u32,
}

/// Kasumi's own colours: Tokyo Night, the look before themes existed.
const DEFAULT: Colors = Colors {
    // Tokyo Night's own background (not Storm's 0x24283b); its highlight for the graph boxes inside,
    // a step lighter (they are drawn half see-through); its gutter for dividers and bar tracks.
    panel: 0x1a1b26,
    section: 0x292e42,
    divider: 0x3b4261,
    fg: 0xc0caf5,
    dim: 0x9aa5ce,
    comment: 0x737aa2,
    blue: 0x7aa2f7,
    teal: 0x73daca,
    green: 0x9ece6a,
    yellow: 0xe0af68,
    orange: 0xff9e64,
    red: 0xf7768e,
    magenta: 0xbb9af7,
    bg_deep: 0x16161e,
    bg: 0x1a1b26,
    surface: 0x24283b,
    line: 0x292e42,
    line_soft: 0x1f2335,
    text: 0xc0caf5,
    text_2: 0xa9b1d6,
    muted: 0x737aa2,
    faint: 0x565f89,
    accent: 0x7aa2f7,
    danger: 0xf7768e,
};

/// Colour `a` mixed with `b`: `t` = 0 is `a`, 1 is `b`.
fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |shift: u32| {
        let (x, y) = (((a >> shift) & 0xff) as f32, ((b >> shift) & 0xff) as f32);
        (x + (y - x) * t).round().clamp(0.0, 255.0) as u32
    };
    (ch(16) << 16) | (ch(8) << 8) | ch(0)
}

/// `c` darkened towards black: `t` = 0 keeps it, 1 is black.
pub fn darken(c: u32, t: f32) -> u32 {
    mix(c, 0x000000, t)
}

/// Relative luminance (WCAG).
fn luminance(c: u32) -> f32 {
    let lin = |shift: u32| {
        let v = ((c >> shift) & 0xff) as f32 / 255.0;
        if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * lin(16) + 0.7152 * lin(8) + 0.0722 * lin(0)
}

fn contrast(a: u32, b: u32) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// `c` moved towards `toward` until it reads against `bg` (a contrast of `min`), so that a theme's
/// dark blue or dim green stays legible on its own background.
fn legible(c: u32, bg: u32, toward: u32, min: f32) -> u32 {
    let mut c = c;
    for _ in 0..10 {
        if contrast(c, bg) >= min {
            break;
        }
        c = mix(c, toward, 0.15);
    }
    c
}

/// The colours for an opencode palette: neutral (background), ink (text), primary, accent, success,
/// warning, error, info.
fn from_palette([neutral, ink, primary, accent, success, warning, error, info]: [u32; 8]) -> Colors {
    let panel = mix(neutral, ink, 0.06);
    let on_panel = |c: u32| legible(c, panel, ink, 3.5);
    Colors {
        panel,
        // The graph boxes sit a step lighter than the panel, as in the default theme.
        section: mix(neutral, ink, 0.16),
        divider: mix(neutral, ink, 0.22),
        fg: ink,
        dim: mix(ink, panel, 0.25),
        comment: legible(mix(ink, panel, 0.45), panel, ink, 3.0),
        blue: on_panel(primary),
        teal: on_panel(info),
        green: on_panel(success),
        yellow: on_panel(warning),
        orange: on_panel(mix(warning, error, 0.4)),
        red: on_panel(error),
        magenta: on_panel(accent),
        bg_deep: mix(neutral, 0x000000, 0.25),
        bg: neutral,
        surface: mix(neutral, ink, 0.07),
        line: mix(neutral, ink, 0.12),
        line_soft: mix(neutral, ink, 0.04),
        text: ink,
        text_2: mix(ink, neutral, 0.2),
        muted: legible(mix(ink, neutral, 0.45), neutral, ink, 3.0),
        faint: mix(ink, neutral, 0.6),
        accent: legible(primary, neutral, ink, 3.5),
        danger: legible(error, neutral, ink, 3.5),
    }
}

/// All the themes: Kasumi's own first (id ""), then the rest by name.
fn all() -> &'static [(&'static str, &'static str, Colors)] {
    static ALL: OnceLock<Vec<(&'static str, &'static str, Colors)>> = OnceLock::new();
    ALL.get_or_init(|| {
        let mut v = vec![("", "Kasumi", DEFAULT)];
        v.extend(THEMES.iter().map(|&(id, name, palette)| (id, name, from_palette(palette))));
        v
    })
}

static CURRENT: AtomicUsize = AtomicUsize::new(0);

/// Makes the theme with this id the one `colors` returns; an unknown id (or "") is Kasumi's own.
pub fn set(id: &str) {
    CURRENT.store(all().iter().position(|t| t.0 == id).unwrap_or(0), Ordering::Relaxed);
}

/// The colours of the current theme.
pub fn colors() -> &'static Colors {
    &all()[CURRENT.load(Ordering::Relaxed).min(all().len() - 1)].2
}

/// Every theme as (id, name, colours), Kasumi's own first.
pub fn list() -> &'static [(&'static str, &'static str, Colors)] {
    all()
}

/// Whether `id` names a theme (the empty id, Kasumi's own, does).
pub fn exists(id: &str) -> bool {
    all().iter().any(|t| t.0 == id)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_theme_list_fills_its_last_row() {
        // The picker shows two tiles to a row.
        assert_eq!(all().len() % 2, 0, "{} themes leave the last one alone in its row", all().len());
    }


    #[test]
    fn every_theme_reads_on_its_own_background() {
        assert_eq!(all().len(), THEMES.len() + 1);
        for (id, _, c) in all() {
            for (name, fg, bg, min) in [
                ("text", c.text, c.bg, 4.5),
                ("fg", c.fg, c.panel, 4.5),
                ("accent", c.accent, c.bg, 3.0),
                ("red", c.red, c.panel, 3.0),
                ("green", c.green, c.panel, 3.0),
            ] {
                assert!(contrast(fg, bg) >= min, "{id}: {name} {fg:06x} on {bg:06x} is {:.1}", contrast(fg, bg));
            }
        }
    }

    #[test]
    fn unknown_ids_fall_back_to_the_default() {
        assert!(exists("nord") && exists("") && !exists("nope"));
        set("nope");
        assert_eq!(*colors(), DEFAULT);
    }

    #[test]
    fn mix_ends_are_the_inputs() {
        assert_eq!(mix(0x102030, 0xf0e0d0, 0.0), 0x102030);
        assert_eq!(mix(0x102030, 0xf0e0d0, 1.0), 0xf0e0d0);
    }
}

/// The theme's own scale for loads and spreads, from good to bad: its green, yellow, orange and red,
/// in steps, so every widget stays in the theme's palette. The widgets use it for the frame-time line,
/// the load gauges, the lows bars and the variation.
pub fn heat(colors: &Colors, t: f32) -> u32 {
    match t {
        t if t < 0.3 => colors.green,
        t if t < 0.55 => colors.yellow,
        t if t < 0.8 => colors.orange,
        _ => colors.red,
    }
}
