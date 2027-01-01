//! What the Bar is made of (see `kasumi::design` for its sizes and colours).

use crate::overlay::painter::Painter;
use crate::overlay::style::{mix_rgb, rect};
use kasumi::design::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;
use windows::core::Result;

/// What a piece of a Bar group says.
#[derive(Clone)]
pub enum BarKind {
    Text,
    /// A name alone: the API, frame generation without a rate, what limits the frame rate.
    Badge,
    /// A name (the piece's text) and its value. `strength` (0 to 1) lights the piece up, for a limit, so it says
    /// it without changing shape.
    Split { tail: String, tail_color: u32, strength: f32, warned: f32 },
}

/// The real frame rate beside the one on screen, and the generator's name on the tag, on their way in or out.
#[derive(Clone)]
pub struct Pair {
    pub name: String,
    pub color: u32,
    pub real: String,
    /// How far it is in (0 to 1): its room, its size and how much of it shows go together.
    pub open: f32,
    /// The room it has once it is in, and how much of that is beyond its text.
    pub room: f32,
    pub spare: f32,
    /// How much wider its name is than the piece's own.
    pub wider: f32,
}

impl Pair {
    pub fn new(name: &str, color: u32, real: &str) -> Pair {
        Pair { name: name.into(), color, real: real.into(), open: 1.0, room: 0.0, spare: 0.0, wider: 0.0 }
    }

    /// How much wider the piece is for it now.
    pub fn taken(&self) -> f32 {
        self.open * (self.wider + self.room)
    }
}

#[derive(Clone)]
pub struct BarPiece {
    pub text: String,
    pub kind: BarKind,
    pub color: u32,
    /// The room its value keeps to stand in the middle of, beyond its own; without it, all that the piece is given.
    pub spare: Option<f32>,
    pub pair: Option<Pair>,
}

/// A name and its value (see `BarKind::Split`). `strength`: how far a limit has lit it up.
pub fn chip(name: &str, value: String, color: u32, value_color: u32, strength: f32) -> BarPiece {
    BarPiece { kind: BarKind::Split { tail: value, tail_color: value_color, strength, warned: 0.0 }, ..badge(name, color) }
}

pub fn badge(text: &str, color: u32) -> BarPiece {
    BarPiece { text: text.into(), kind: BarKind::Badge, color, spare: None, pair: None }
}

pub fn plain(text: &str, color: u32) -> BarPiece {
    BarPiece { kind: BarKind::Text, ..badge(text, color) }
}

/// A chip value split into its number and its unit ("6.4 ms" → "6.4", "ms"; "62%" → "62", "%"): the unit is drawn
/// dimmer, a little apart, rather than a full space.
pub fn split_unit(value: &str) -> (&str, &str) {
    if let Some(n) = value.strip_suffix('%') {
        return (n, "%");
    }
    match value.rsplit_once(' ') {
        Some((n, u)) if !u.is_empty() && u.chars().all(|c| c.is_ascii_alphabetic() || c == '°') => (n, u),
        _ => (value, ""),
    }
}

/// The Bar's pieces, drawn with one painter.
pub struct Parts<'a> {
    pub p: &'a Painter<'a>,
    /// The newer look (`Config::bar_tags`).
    pub tags: bool,
}

impl Parts<'_> {
    /// The width of a value: its number in `font`, then its unit.
    pub unsafe fn value_width(&self, value: &str, font: &IDWriteTextFormat) -> Result<f32> {
        if let Some((a, b)) = value.split_once(" / ").filter(|_| self.tags) {
            return Ok(self.p.width(a, font)? + self.p.width("/", font)? + 2.0 * SLASH_PAD + self.p.width(b, font)?);
        }
        let (n, u) = split_unit(value);
        Ok(self.p.width(n, font)? + if u.is_empty() { 0.0 } else { UNIT_GAP + self.p.width(u, &self.p.gfx.bar.tiny)? })
    }

    /// Draws a value centred on `cy`, its unit on the same baseline.
    pub unsafe fn value(&self, value: &str, font: &IDWriteTextFormat, x: f32, cy: f32, color: u32, unit_color: u32) -> Result<()> {
        let (n, u) = split_unit(value);
        let base = self.p.baseline(font, cy)?;
        if let Some((a, b)) = value.split_once(" / ").filter(|_| self.tags) {
            let slash = self.p.crisp(a, font, x, base, color)? + SLASH_PAD;
            let second = self.p.crisp("/", font, slash, base, unit_color)? + SLASH_PAD;
            self.p.crisp(b, font, second, base, color)?;
            return Ok(());
        }
        let right = self.p.crisp(n, font, x, base, color)?;
        if !u.is_empty() {
            self.p.crisp(u, &self.p.gfx.bar.tiny, right + UNIT_GAP, base, unit_color)?;
        }
        Ok(())
    }

    /// Draws a line of text centred on `cy`.
    pub unsafe fn line(&self, text: &str, font: &IDWriteTextFormat, x: f32, cy: f32, color: u32) -> Result<()> {
        self.p.crisp(text, font, x, self.p.baseline(font, cy)?, color)?;
        Ok(())
    }

    /// The background of a chip: its first `head` in its colour, the rest in a tint of it. A limit fills all of it
    /// with the colour, by `strength`.
    pub unsafe fn plate(&self, pill: D2D_RECT_F, head: f32, color: u32, strength: f32, warned: f32) -> Result<()> {
        let (p, (name_a, value_a)) = (self.p, CHIP_FILL);
        // Gone behind a warning, whose red or yellow is hard to read on it.
        let value_a = value_a * (1.0 - warned);
        let pill = p.snapped(pill);
        p.rounded(pill, CHIP.1, color, value_a + (1.0 - value_a) * strength)?;
        // Lit all the way, it is one shape.
        if strength < 1.0 {
            let filled = value_a + (1.0 - value_a) * strength;
            p.gfx.dc.PushAxisAlignedClip(&rect(pill.left, pill.top, pill.left + head, pill.bottom), D2D1_ANTIALIAS_MODE_ALIASED);
            let named = p.rounded(pill, CHIP.1, color, (1.0 - (1.0 - name_a) / (1.0 - filled)).max(0.0));
            p.gfx.dc.PopAxisAlignedClip();
            named?;
        }
        Ok(())
    }

    pub unsafe fn name_width(&self, name: &str) -> Result<f32> {
        self.p.width(name, &self.p.gfx.bar.tag)
    }

    /// The space on each side of the slash in a pair.
    unsafe fn slash_pad(&self) -> Result<f32> {
        if self.tags { Ok(SLASH_PAD) } else { self.p.width("0", &self.p.gfx.bar.num) }
    }

    /// The slash and the second number.
    pub unsafe fn pair_width(&self, pair: &Pair) -> Result<f32> {
        let num = &self.p.gfx.bar.num;
        Ok(2.0 * self.slash_pad()? + self.p.width("/", num)? + self.p.width(&pair.real, num)?)
    }

    /// Draws the slash and the second number from `x`: they grow out of the first number as their room opens, and go back
    /// into it, always as wide as that room.
    unsafe fn draw_pair(&self, pair: &Pair, x: f32, cy: f32, color: u32) -> Result<()> {
        if pair.open <= 0.0 {
            return Ok(());
        }
        let (p, num, pad) = (self.p, &self.p.gfx.bar.num, self.slash_pad()?);
        let (size, base) = (pair.open, p.baseline(num, cy)?);
        p.moved(size, (x * (1.0 - size), cy * (1.0 - size)), size.powf(1.5), || {
            let right = p.crisp("/", num, x + pad, base, if self.tags { unit() } else { color })?;
            p.crisp(&pair.real, num, right + pad + (pair.spare / 2.0).round(), base, color)?;
            Ok(())
        })
    }

    /// The name on the tag and its colour. With a pair it is the generator's, as soon as the tag has room for it.
    fn named(piece: &BarPiece) -> (&str, u32) {
        match &piece.pair {
            Some(pair) => (if pair.wider <= pair.open * pair.wider + 0.01 { &pair.name } else { &piece.text }, mix_rgb(piece.color, pair.color, pair.open)),
            None => (&piece.text, piece.color),
        }
    }

    /// The width of a piece without its pair.
    pub unsafe fn width(&self, piece: &BarPiece) -> Result<f32> {
        let (p, fonts) = (self.p, &self.p.gfx.bar);
        let name = p.width(&piece.text, &fonts.tag)?;
        Ok(match &piece.kind {
            BarKind::Text => name,
            BarKind::Badge if self.tags => name + 2.0 * TAG_PAD,
            BarKind::Split { tail, .. } if self.tags => name + 2.0 * TAG_PAD + TAG_SPACE + self.value_width(tail, &fonts.num)?,
            BarKind::Badge => name + 2.0 * CHIP_PAD,
            BarKind::Split { tail, .. } => name + self.value_width(tail, &fonts.num)? + 2.0 * (CHIP_PAD + CHIP_VALUE_PAD),
        })
    }

    /// How far a value moves along to stand in the middle of the room it has `width` wide, in whole units.
    unsafe fn spare(&self, piece: &BarPiece, width: f32) -> Result<f32> {
        let spare = match piece.spare {
            Some(spare) => spare,
            None => width - piece.pair.as_ref().map_or(0.0, Pair::taken) - self.width(piece)?,
        };
        Ok((spare / 2.0).round())
    }

    /// Draws the piece `width` wide with its left edge at `x`, centred on `cy`.
    pub unsafe fn draw(&self, piece: &BarPiece, x: f32, cy: f32, width: f32) -> Result<()> {
        let (fonts, (name, color)) = (&self.p.gfx.bar, Self::named(piece));
        if matches!(piece.kind, BarKind::Text) {
            return self.line(name, &fonts.tag, x, cy, color);
        }
        if self.tags {
            return self.draw_tagged(piece, x, cy, width);
        }
        let spare = self.spare(piece, width)?;
        let head = self.name_width(&piece.text)? + piece.pair.as_ref().map_or(0.0, |p| p.open * p.wider) + 2.0 * CHIP_PAD;
        let pill = rect(x, cy - CHIP.0 / 2.0, x + width, cy + CHIP.0 / 2.0);
        let (strength, warned) = if let BarKind::Split { strength, warned, .. } = piece.kind { (strength, warned) } else { (0.0, 0.0) };
        self.plate(pill, head, color, strength, warned)?;
        self.line(name, &fonts.tag, x + CHIP_PAD, cy, on_chip())?;
        if let BarKind::Split { tail, tail_color, .. } = &piece.kind {
            // As dark as the name where a limit fills the chip.
            let dark = |from| mix_rgb(from, on_chip(), strength);
            self.value(tail, &fonts.num, x + head + CHIP_VALUE_PAD + spare, cy, dark(*tail_color), dark(unit()))?;
            if let Some(pair) = &piece.pair {
                self.draw_pair(pair, x + width - CHIP_VALUE_PAD - pair.open * pair.room, cy, *tail_color)?;
            }
        }
        Ok(())
    }

    /// The newer look: the name on a tag of its colour, the number straight on the Bar. A limit fills the room behind both
    /// with the colour, as tall as the tag, and the number is as dark as the name.
    unsafe fn draw_tagged(&self, piece: &BarPiece, x: f32, cy: f32, width: f32) -> Result<()> {
        let (p, fonts, (says, color)) = (self.p, &self.p.gfx.bar, Self::named(piece));
        let name = self.name_width(&piece.text)? + piece.pair.as_ref().map_or(0.0, |p| p.open * p.wider) + 2.0 * TAG_PAD;
        let head = if matches!(piece.kind, BarKind::Badge) { width } else { name };
        let strength = if let BarKind::Split { strength, .. } = piece.kind { strength } else { 0.0 };
        let tag = |right: f32| p.snapped(rect(x, cy - TAG.0 / 2.0, right, cy + TAG.0 / 2.0));
        // Lit all the way, it is one shape: the tag over a fill of its own colour would double their edges.
        if strength > 0.0 {
            p.rounded(tag(x + width + LIT_END), TAG.1, color, strength)?;
        }
        if strength < 1.0 {
            p.rounded(tag(x + head), TAG.1, color, 1.0)?;
        }
        self.line(says, &fonts.tag, x + TAG_PAD, cy, on_chip())?;
        if let BarKind::Split { tail, tail_color, .. } = &piece.kind {
            // Also over a warning's red: that can't be read on the fill, which says enough.
            let dark = |from| mix_rgb(from, on_chip(), strength);
            self.value(tail, &fonts.num, x + head + TAG_SPACE + self.spare(piece, width)?, cy, dark(*tail_color), dark(unit()))?;
            if let Some(pair) = &piece.pair {
                self.draw_pair(pair, x + width - pair.open * pair.room, cy, *tail_color)?;
            }
        }
        Ok(())
    }
}
