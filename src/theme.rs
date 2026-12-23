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
    pub cyan: u32,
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
    /// The fill of the chosen tab, style and switches, with `on_primary` for what is drawn on it.
    pub primary: u32,
    pub on_primary: u32,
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
    cyan: 0x7dcfff,
    bg_deep: 0x16161e,
    bg: 0x1a1b26,
    surface: 0x24283b,
    line: 0x3b4261,
    line_soft: 0x1f2335,
    text: 0xc0caf5,
    text_2: 0xa9b1d6,
    muted: 0x828bb8,
    faint: 0x737aa2,
    accent: 0x7aa2f7,
    primary: 0x7aa2f7,
    on_primary: 0x16161e,
    danger: 0xf7768e,
};

/// What each colour stands for, the same in the Card, the Bar, the widgets and the settings.
impl Colors {
    pub fn api(&self) -> u32 { self.blue }
    pub fn fps(&self) -> u32 { self.green }
    pub fn frame(&self) -> u32 { self.yellow }
    pub fn graph(&self) -> u32 { self.cyan }
    pub fn pacing_graph(&self) -> u32 { self.blue }
    pub fn lows(&self) -> u32 { self.yellow }
    pub fn latency(&self) -> u32 { self.accent }
    pub fn spike(&self) -> u32 { self.red }
    pub fn gpu(&self) -> u32 { self.teal }
    pub fn cpu(&self) -> u32 { self.orange }
    pub fn vram(&self) -> u32 { self.blue }
    pub fn ram(&self) -> u32 { self.magenta }
    pub fn limit(&self) -> u32 { self.orange }
    // The stages of a frame, in the latency widget.
    pub fn simulation(&self) -> u32 { self.blue }
    pub fn submit(&self) -> u32 { self.yellow }
    pub fn present(&self) -> u32 { self.green }
    pub fn gpu_latency(&self) -> u32 { mix(self.teal, self.blue, 0.5) }
    pub fn to_screen(&self) -> u32 { self.magenta }
    // The three overlays, in the settings and the tray.
    pub fn stats_panel(&self) -> u32 { self.blue }
    pub fn latency_widget(&self) -> u32 { self.orange }
    pub fn pacing_widget(&self) -> u32 { self.teal }
}

/// Colour `a` mixed with `b`: `t` = 0 is `a`, 1 is `b`.
pub fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |shift: u32| {
        let (x, y) = (((a >> shift) & 0xff) as f32, ((b >> shift) & 0xff) as f32);
        (x + (y - x) * t).round().clamp(0.0, 255.0) as u32
    };
    (ch(16) << 16) | (ch(8) << 8) | ch(0)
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

/// Open Color, shades 0 (lightest) to 9 (deepest), for each hue.
const OPEN_COLOR: [(&str, [u32; 10]); 12] = [
    ("red", [0xfff5f5, 0xffe3e3, 0xffc9c9, 0xffa8a8, 0xff8787, 0xff6b6b, 0xfa5252, 0xf03e3e, 0xe03131, 0xc92a2a]),
    ("pink", [0xfff0f6, 0xffdeeb, 0xfcc2d7, 0xfaa2c1, 0xf783ac, 0xf06595, 0xe64980, 0xd6336c, 0xc2255c, 0xa61e4d]),
    ("grape", [0xf8f0fc, 0xf3d9fa, 0xeebefa, 0xe599f7, 0xda77f2, 0xcc5de8, 0xbe4bdb, 0xae3ec9, 0x9c36b5, 0x862e9c]),
    ("violet", [0xf3f0ff, 0xe5dbff, 0xd0bfff, 0xb197fc, 0x9775fa, 0x845ef7, 0x7950f2, 0x7048e8, 0x6741d9, 0x5f3dc4]),
    ("indigo", [0xedf2ff, 0xdbe4ff, 0xbac8ff, 0x91a7ff, 0x748ffc, 0x5c7cfa, 0x4c6ef5, 0x4263eb, 0x3b5bdb, 0x364fc7]),
    ("blue", [0xe7f5ff, 0xd0ebff, 0xa5d8ff, 0x74c0fc, 0x4dabf7, 0x339af0, 0x228be6, 0x1c7ed6, 0x1971c2, 0x1864ab]),
    ("cyan", [0xe3fafc, 0xc5f6fa, 0x99e9f2, 0x66d9e8, 0x3bc9db, 0x22b8cf, 0x15aabf, 0x1098ad, 0x0c8599, 0x0b7285]),
    ("teal", [0xe6fcf5, 0xc3fae8, 0x96f2d7, 0x63e6be, 0x38d9a9, 0x20c997, 0x12b886, 0x0ca678, 0x099268, 0x087f5b]),
    ("green", [0xebfbee, 0xd3f9d8, 0xb2f2bb, 0x8ce99a, 0x69db7c, 0x51cf66, 0x40c057, 0x37b24d, 0x2f9e44, 0x2b8a3e]),
    ("lime", [0xf4fce3, 0xe9fac8, 0xd8f5a2, 0xc0eb75, 0xa9e34b, 0x94d82d, 0x82c91e, 0x74b816, 0x66a80f, 0x5c940d]),
    ("yellow", [0xfff9db, 0xfff3bf, 0xffec99, 0xffe066, 0xffd43b, 0xfcc419, 0xfab005, 0xf59f00, 0xf08c00, 0xe67700]),
    ("orange", [0xfff4e6, 0xffe8cc, 0xffd8a8, 0xffc078, 0xffa94d, 0xff922b, 0xfd7e14, 0xf76707, 0xe8590c, 0xd9480f]),
];

/// The hues of the stat colours, in the order of `Colors`: blue, teal, green, yellow, orange, red, grape.
const STAT_HUES: [&str; 7] = ["blue", "teal", "green", "yellow", "orange", "red", "grape"];

fn open_color(hue: &str, shade: usize) -> u32 {
    OPEN_COLOR.iter().find(|(n, _)| *n == hue).map_or(0, |(_, s)| s[shade.min(9)])
}

/// A 0xRRGGBB colour's OKLab lightness, chroma and hue (degrees).
fn lch(rgb: u32) -> (f32, f32, f32) {
    let lin = |s: u32| {
        let v = (s & 255) as f32 / 255.0;
        if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    let (r, g, b) = (lin(rgb >> 16), lin(rgb >> 8), lin(rgb));
    let l = (0.412_221_47 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    let (ll, a, bb) = (
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    );
    (ll, a.hypot(bb), bb.atan2(a).to_degrees().rem_euclid(360.0))
}

/// Where a colour sits on Open Color's scale: the shade (0 to 9) of the Open Color colour nearest to
/// it in OKLab, hue and weight together.
fn open_color_shade(rgb: u32) -> usize {
    let (l, c, h) = lch(rgb);
    let (a, b) = (c * h.to_radians().cos(), c * h.to_radians().sin());
    let mut best = (f32::MAX, 4);
    for (_, shades) in &OPEN_COLOR {
        for (i, &s) in shades.iter().enumerate() {
            let (sl, sc, sh) = lch(s);
            let (sa, sb) = (sc * sh.to_radians().cos(), sc * sh.to_radians().sin());
            let d = (l - sl).powi(2) + (a - sa).powi(2) + (b - sb).powi(2);
            if d < best.0 {
                best = (d, i);
            }
        }
    }
    best.1
}

/// An OKLCH colour (lightness 0 to 1, chroma, hue in degrees) as 0xRRGGBB, its chroma lowered until
/// it fits what a screen can show.
pub fn oklch(l: f32, c: f32, h: f32) -> u32 {
    let (sin, cos) = h.to_radians().sin_cos();
    let rgb = |c: f32| {
        let (a, b) = (c * cos, c * sin);
        let (l_, m_, s_) = ((l + 0.396_337_78 * a + 0.215_803_76 * b).powi(3), (l - 0.105_561_346 * a - 0.063_854_17 * b).powi(3), (l - 0.089_484_18 * a - 1.291_485_5 * b).powi(3));
        [
            4.076_741_7 * l_ - 3.307_711_6 * m_ + 0.230_969_93 * s_,
            -1.268_438 * l_ + 2.609_757_4 * m_ - 0.341_319_4 * s_,
            -0.004_196_086 * l_ - 0.703_418_6 * m_ + 1.707_614_7 * s_,
        ]
    };
    let mut c = c;
    let mut lin = rgb(c);
    for _ in 0..40 {
        if lin.iter().all(|v| (-0.002..=1.002).contains(v)) {
            break;
        }
        c *= 0.95;
        lin = rgb(c);
    }
    let enc = |v: f32| {
        let v = v.clamp(0.0, 1.0);
        let v = if v <= 0.003_130_8 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
        (v * 255.0).round() as u32
    };
    (enc(lin[0]) << 16) | (enc(lin[1]) << 8) | enc(lin[2])
}

/// A theme made the way shadcn's are: a base (its background, text, card and muted shades, as
/// OKLCH) and a primary colour for the controls. The border is white at 10 per cent over the
/// background, as in shadcn's dark mode. The colours that stand for data are Open Color's in every
/// theme, so a stat reads the same whatever the surfaces are; Kasumi's own theme keeps Tokyo
/// Night's. The primary is shadcn's own, with a lighter
/// stat colours leaning a little towards it.
pub fn derive(base: &crate::themes_data::Base, primary: (f32, f32, f32)) -> Colors {
    let o = |(l, c, h): (f32, f32, f32)| oklch(l, c, h);
    // shadcn's dark surfaces start near black (0.145). In an overlay's settings that reads as holes, so
    // the surfaces are lifted: the same steps, from a charcoal instead of black.
    let lift = |(l, c, h): (f32, f32, f32)| oklch(l * 0.75 + 0.11, c, h);
    let (bg, fg, card, muted, muted_fg) = (lift(base.background), o(base.foreground), lift(base.card), lift(base.muted), o(base.muted_foreground));
    let (pl, pc, ph) = primary;
    // The accent is the primary's own hue, lifted to read on the dark surfaces, with dark text on it.
    // Only the stat colours come from Open Color, at the shade that matches the primary's weight.
    let fill = if pc < 0.03 { oklch(pl, pc, ph) } else { oklch(pl.max(0.75), pc, ph) };
    let accent = fill;
    let on_primary = 0x16161e;
    // The accent as it is shown sits somewhere on Open Color's 0 to 9 scale; the stat colours take that
    // shade of their own hues, so they weigh the same as the buttons. One too deep to read is eased lighter.
    // A grey primary (Vercel, Caffeine) has no hue to place, only a near-white weight that would wash the
    // stat colours out: those take the even middle shade.
    let mut shade = if pc < 0.03 { 4 } else { open_color_shade(accent) };
    while shade > 0 && STAT_HUES.iter().any(|h| contrast(open_color(h, shade), bg) < 3.0) {
        shade -= 1;
    }
    let data = STAT_HUES.map(|h| open_color(h, shade));
    let text_2 = mix(fg, muted_fg, 0.4);
    Colors {
        panel: card,
        section: muted,
        divider: mix(bg, 0xffffff, 0.15),
        fg,
        dim: text_2,
        comment: muted_fg,
        blue: data[0],
        teal: data[1],
        green: data[2],
        yellow: data[3],
        orange: data[4],
        red: data[5],
        magenta: data[6],
        cyan: open_color("cyan", shade),
        bg_deep: oklch(base.background.0 * 0.75 + 0.08, base.background.1, base.background.2),
        bg,
        surface: card,
        line: mix(bg, 0xffffff, 0.10),
        line_soft: mix(bg, card, 0.5),
        text: fg,
        text_2,
        muted: muted_fg,
        faint: mix(muted_fg, bg, 0.45),
        accent,
        primary: fill,
        on_primary,
        danger: oklch(0.704, 0.191, 22.216),
    }
}

/// All the themes: Kasumi's own first (id ""), then the rest by name.
/// A theme written out by hand, for a brand with a palette of its own: the surfaces, the text, the
/// accent and the stat colours as the brand gives them.
#[allow(clippy::too_many_arguments)]
fn own(bg_deep: u32, bg: u32, card: u32, muted: u32, line: u32, text: u32, text_2: u32, dim: u32, faint: u32, accent: u32, on_primary: u32, stats: [u32; 8], danger: u32) -> Colors {
    Colors {
        panel: card,
        section: muted,
        divider: line,
        fg: text,
        dim: text_2,
        comment: dim,
        blue: stats[0],
        teal: stats[1],
        green: stats[2],
        yellow: stats[3],
        orange: stats[4],
        red: stats[5],
        magenta: stats[6],
        cyan: stats[7],
        bg_deep,
        bg,
        surface: card,
        line,
        line_soft: muted,
        text,
        text_2,
        muted: dim,
        faint,
        accent,
        primary: accent,
        on_primary,
        danger,
    }
}

/// Catppuccin Mocha, with its published values only (catppuccin.com/palette) and the layering of its
/// style guide: the window on crust, the cards on mantle, base for what sits in a card, surface0 for
/// borders, subtext and overlay tones for the text, blue for the
/// accent and its own accents for the stats.
fn catppuccin() -> Colors {
    own(0x11111b, 0x11111b, 0x181825, 0x1e1e2e, 0x313244, 0xcdd6f4, 0xbac2de, 0x9399b2, 0x6c7086, 0x89b4fa, 0x11111b,
        [0x89b4fa, 0x94e2d5, 0xa6e3a1, 0xf9e2af, 0xfab387, 0xf38ba8, 0xcba6f7, 0x89dceb], 0xf38ba8)
}

fn all() -> &'static [(&'static str, &'static str, Colors)] {
    static ALL: OnceLock<Vec<(&'static str, &'static str, Colors)>> = OnceLock::new();
    ALL.get_or_init(|| {
        let mut v = vec![("", "Kasumi", DEFAULT)];
        v.extend(THEMES.iter().map(|&(id, name, base, primary)| {
            let colors = match id {
                "catppuccin" => catppuccin(),
                _ => derive(base, primary),
            };
            (id, name, colors)
        }));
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
        assert!(exists("cosmic-night") && exists("") && !exists("nope"));
        set("nope");
        assert_eq!(*colors(), DEFAULT);
    }

    #[test]
    fn oklch_matches_tailwind() {
        // Tailwind 4's neutral-950 and neutral-50, and its blue-500 (about #3080ff).
        assert_eq!(oklch(0.145, 0.0, 0.0), 0x0a0a0a);
        assert_eq!(oklch(0.985, 0.0, 0.0), 0xfafafa);
        let blue = oklch(0.623, 0.214, 259.815);
        assert!((blue >> 16 & 255).abs_diff(0x30) < 6 && (blue >> 8 & 255).abs_diff(0x80) < 6 && blue & 255 > 0xf0, "{blue:06x}");
    }

    #[test]
    fn mix_ends_are_the_inputs() {
        assert_eq!(mix(0x102030, 0xf0e0d0, 0.0), 0x102030);
        assert_eq!(mix(0x102030, 0xf0e0d0, 1.0), 0xf0e0d0);
    }
}
