//! Colours and small geometry helpers.

use windows::Win32::Graphics::Direct2D::Common::*;
use windows_numerics::Vector2;

/// The colours of the current theme (see `kasumi::theme`).
pub fn th() -> &'static kasumi::theme::Colors {
    kasumi::theme::colors()
}

/// Strength of the shadow under text: the more see-through the panel, the more the text needs it to stand out. On a
/// solid panel there is hardly any.
pub fn shadow_alpha(opacity: f32) -> f32 {
    (0.15 + (1.0 - opacity.clamp(0.0, 1.0)) * 1.5).min(0.7)
}

pub fn rgb(hex: u32, a: f32) -> D2D1_COLOR_F {
    let c = |shift: u32| ((hex >> shift) & 0xff) as f32 / 255.0;
    D2D1_COLOR_F { r: c(16), g: c(8), b: c(0), a }
}

pub fn rect(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F { left, top, right, bottom }
}

pub fn pt(x: f32, y: f32) -> Vector2 {
    Vector2::new(x, y)
}

/// Plain while relaxed, yellow when busy, red when maxed out: colour is kept for what needs a look.
pub fn load_color(pct: f32) -> u32 {
    if pct >= 95.0 {
        th().red
    } else if pct >= 80.0 {
        th().yellow
    } else {
        kasumi::design::bright()
    }
}

/// Red at 85 °C and up, yellow from 75 °C, else the plain text colour.
pub fn temp_color(c: f32) -> u32 {
    if c >= 85.0 {
        th().red
    } else if c >= 75.0 {
        th().yellow
    } else {
        kasumi::design::bright()
    }
}

/// Colour for a low (1% when `strict`, else 0.1%) against the average fps: plain while it is a normal
/// dip, yellow, then red when frames stall hard enough to feel as a stutter.
pub fn lows_color(low: f32, avg: f32, strict: bool) -> u32 {
    let frac = if avg > 0.0 { low / avg } else { 1.0 };
    let (ok, warn) = if strict { (0.75, 0.5) } else { (0.5, 0.3) };
    if frac >= ok {
        kasumi::design::bright()
    } else if frac >= warn {
        th().yellow
    } else {
        th().red
    }
}

/// `a` part way to `b` (0 to 1), channel by channel.
pub fn mix_rgb(a: u32, b: u32, t: f32) -> u32 {
    let ch = |c: u32, s: u32| ((c >> s) & 0xff) as f32;
    let m = |s: u32| ((ch(a, s) + (ch(b, s) - ch(a, s)) * t).round() as u32) << s;
    m(16) | m(8) | m(0)
}

/// The GPU's and the CPU's colours, the same in every widget (the stats panel's GPU and CPU rows).
pub fn gpu_color() -> u32 {
    th().gpu()
}

pub fn cpu_color() -> u32 {
    th().cpu()
}
