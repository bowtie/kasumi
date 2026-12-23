//! Colour themes for the overlay panel and the settings window. Tokyo Night is the default; the
//! palettes of the others are in `themes_data.rs`. The choice is kept in the config (`Config::theme`, the theme's id) and picked up by each program with `set`.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::themes_data::{Palette, THEMES};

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

/// Tokyo Night, the look before themes existed.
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
    pub fn latency(&self) -> u32 { self.blue }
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
#[cfg(test)]
fn luminance(c: u32) -> f32 {
    let lin = |shift: u32| {
        let v = ((c >> shift) & 0xff) as f32 / 255.0;
        if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * lin(16) + 0.7152 * lin(8) + 0.0722 * lin(0)
}

#[cfg(test)]
fn contrast(a: u32, b: u32) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// The colours of a palette, each where Tokyo Night has its own.
fn colors_of(p: &Palette) -> Colors {
    let [bg_deep, bg, line_soft, surface, line] = p.surfaces;
    let [text, text_2, muted, faint] = p.text;
    let [blue, teal, green, yellow, orange, red, magenta, cyan] = p.figures;
    Colors {
        panel: bg,
        section: mix(surface, line, 0.2),
        divider: line,
        fg: text,
        dim: mix(text_2, muted, 0.3),
        comment: faint,
        blue,
        teal,
        green,
        yellow,
        orange,
        red,
        magenta,
        cyan,
        bg_deep,
        bg,
        surface,
        line,
        line_soft,
        text,
        text_2,
        muted,
        faint,
        accent: p.accent,
        primary: p.accent,
        on_primary: bg_deep,
        danger: red,
    }
}

/// All the themes: Tokyo Night first (id ""), then the rest by name.
fn all() -> &'static [(&'static str, &'static str, Colors)] {
    static ALL: OnceLock<Vec<(&'static str, &'static str, Colors)>> = OnceLock::new();
    ALL.get_or_init(|| {
        let mut v: Vec<_> = THEMES.iter().map(|p| (p.id, p.name, colors_of(p))).collect();
        v.insert(0, ("", "Tokyo Night", DEFAULT));
        v
    })
}

/// The theme a saved id stands for: one that is gone gives the one that looks the same, an unknown one the default.
pub fn known(id: &str) -> &'static str {
    let id = match id {
        "tangerine" | "doom-64" => "claude",
        "caffeine" => "vercel",
        "cosmic-night" => "material-design",
        "spotify" => "northern-lights",
        _ => id,
    };
    all().iter().find(|t| t.0 == id).map_or("", |t| t.0)
}

static CURRENT: AtomicUsize = AtomicUsize::new(0);

/// Makes the theme with this id the one `colors` returns; an unknown id (or "") is Tokyo Night.
pub fn set(id: &str) {
    CURRENT.store(all().iter().position(|t| t.0 == id).unwrap_or(0), Ordering::Relaxed);
}

/// The colours of the current theme.
pub fn colors() -> &'static Colors {
    &all()[CURRENT.load(Ordering::Relaxed).min(all().len() - 1)].2
}

/// Every theme as (id, name, colours), Tokyo Night first.
pub fn list() -> &'static [(&'static str, &'static str, Colors)] {
    all()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_theme_reads_on_its_own_background() {
        for (id, _, c) in all() {
            let figures = [c.blue, c.teal, c.green, c.yellow, c.orange, c.red, c.magenta, c.cyan, c.gpu_latency()];
            // The quietest text on the lightest card, and every figure on the panel and on its own row there.
            let reads = [("text", c.text, 7.0), ("text_2", c.text_2, 5.0), ("dim", c.dim, 4.5), ("muted", c.muted, 3.5), ("faint", c.faint, 2.8), ("accent", c.accent, 3.0)];
            for (name, fg, min) in reads.into_iter().chain(figures.map(|f| ("figure", f, 3.0))) {
                for bg in [c.bg_deep, c.bg, c.panel, c.surface] {
                    assert!(contrast(fg, bg) >= min, "{id}: {name} {fg:06x} on {bg:06x} is {:.1}", contrast(fg, bg));
                }
            }
            assert!(contrast(c.on_primary, c.primary) >= 4.5, "{id}: the chosen tab's name");
        }
    }
}
