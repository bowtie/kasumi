//! Text and shapes, drawn the way every widget needs them.

use crate::overlay::gfx::Gfx;
use crate::overlay::style::{mix_rgb, pt, rect, rgb, shadow_alpha, th};
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::core::{Interface, Result};
use windows_numerics::Vector2;

pub struct Painter<'a> {
    pub gfx: &'a Gfx,
    shadow: ID2D1SolidColorBrush,
}

impl<'a> Painter<'a> {
    pub fn new(gfx: &'a Gfx, opacity: f32) -> Self {
        unsafe { gfx.shadow.SetColor(&rgb(0x000000, shadow_alpha(opacity))) };
        Painter { gfx, shadow: gfx.shadow.clone() }
    }
    pub unsafe fn brush(&self, hex: u32, a: f32) -> Result<ID2D1SolidColorBrush> {
        // One brush per window, recoloured: used and finished with before the next call.
        self.gfx.brush.SetColor(&rgb(hex, a));
        Ok(self.gfx.brush.clone())
    }
    /// The shaped text and its width, from the cache when this string was drawn before. The layout is
    /// 40 px high so the text centres on the same line as drawing into a 40 px rectangle did.
    unsafe fn layout(&self, s: &str, format: &IDWriteTextFormat) -> Result<(IDWriteTextLayout, f32)> {
        let g = self.gfx;
        let key = format.as_raw() as usize;
        if let Some(hit) = g.layouts.borrow().get(&key).and_then(|m| m.get(s)) {
            return Ok(hit.clone());
        }
        let s16: Vec<u16> = s.encode_utf16().collect();
        let layout = g.dw.CreateTextLayout(&s16, format, 2000.0, 40.0)?;
        let mut m = DWRITE_TEXT_METRICS::default();
        layout.GetMetrics(&mut m)?;
        let made = (layout, m.widthIncludingTrailingWhitespace);
        // Numbers change all the time: start over rather than grow without end.
        if g.layout_count.get() >= 1500 {
            g.layouts.borrow_mut().clear();
            g.layout_count.set(0);
        }
        g.layouts.borrow_mut().entry(key).or_default().insert(s.to_string(), made.clone());
        g.layout_count.set(g.layout_count.get() + 1);
        Ok(made)
    }
    /// Text with a dark outline, left edge at `x`, vertically centred on `cy`. Returns the right edge.
    pub unsafe fn text(&self, s: &str, format: &IDWriteTextFormat, x: f32, cy: f32, hex: u32) -> Result<f32> {
        let (layout, w) = self.layout(s, format)?;
        let dc = &self.gfx.dc;
        for (dx, dy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0), (0.0, 1.5)] {
            dc.DrawTextLayout(pt(x + dx, cy - 20.0 + dy), &layout, &self.shadow, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        dc.DrawTextLayout(pt(x, cy - 20.0), &layout, &self.brush(hex, 1.0)?, D2D1_DRAW_TEXT_OPTIONS_NONE);
        Ok(x + w)
    }
    pub unsafe fn width(&self, s: &str, format: &IDWriteTextFormat) -> Result<f32> {
        Ok(self.layout(s, format)?.1)
    }
    /// A value in the value font followed by a smaller unit, ending at `right`.
    pub unsafe fn value_unit(&self, value: &str, unit: &str, right: f32, cy: f32, hex: u32) -> Result<()> {
        let g = self.gfx;
        // One rule with the Bar: the unit is the value's size, a step dimmer in its colour, a little
        // apart ("98%" all but touching).
        let uw = self.width(unit, &g.f_val)?;
        let vw = self.width(value, &g.f_val)?;
        let gap = if unit.starts_with('%') { 1.0 } else { 3.0 };
        let x = right - uw - gap - vw;
        self.text(value, &g.f_val, x, cy, hex)?;
        self.text(unit, &g.f_val, x + vw + gap, cy, mix_rgb(hex, th().panel, 0.25))?;
        Ok(())
    }
    pub unsafe fn rounded(&self, r: D2D_RECT_F, radius: f32, hex: u32, a: f32) -> Result<()> {
        self.gfx.dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius }, &self.brush(hex, a)?);
        Ok(())
    }
    pub unsafe fn divider(&self, x0: f32, x1: f32, y: f32) -> Result<()> {
        self.gfx.dc.DrawLine(pt(x0, y), pt(x1, y), &self.brush(th().divider, 1.0)?, 1.0, None);
        Ok(())
    }
    /// An area graph of `values` (oldest first, evenly spaced) in `r`, scaled to `top`.
    pub unsafe fn area(&self, r: D2D_RECT_F, values: (&[f32], &[f32]), top: f32, hex: u32) -> Result<()> {
        let count = values.0.len() + values.1.len();
        if count < 2 {
            return Ok(());
        }
        let n = count as f32 - 1.0;
        let mut scratch = self.gfx.scratch.borrow_mut();
        let s = &mut *scratch;
        s.points.clear();
        for (i, v) in values.0.iter().chain(values.1.iter()).enumerate() {
            s.points.push(pt(r.left + i as f32 / n * (r.right - r.left), r.bottom - (v / top).clamp(0.0, 1.0) * (r.bottom - r.top)));
        }
        let pts = std::mem::take(&mut s.points);
        drop(scratch);
        let result = self.curve(r, &pts, hex);
        self.gfx.scratch.borrow_mut().points = pts;
        result
    }

    /// A smooth curve through `pts` (left to right, increasing x) with a soft fill down to the bottom of `r`.
    /// Monotone cubic interpolation (Fritsch-Carlson) drawn as Bézier segments: the curve bends smoothly
    /// but never rises above or dips below its neighbouring points, so spikes stay clean peaks without
    /// the bulges a Catmull-Rom spline puts around them.
    pub unsafe fn curve(&self, r: D2D_RECT_F, pts: &[Vector2], hex: u32) -> Result<()> {
        if pts.len() < 2 {
            return Ok(());
        }
        let n = pts.len();
        let segments = {
            let mut scratch = self.gfx.scratch.borrow_mut();
            let s = &mut *scratch;
            s.h.clear();
            for i in 0..n - 1 {
                s.h.push((pts[i + 1].X - pts[i].X).max(1e-3));
            }
            s.d.clear();
            for i in 0..n - 1 {
                let h = s.h[i];
                s.d.push((pts[i + 1].Y - pts[i].Y) / h);
            }
            s.m.clear();
            s.m.resize(n, 0.0);
            s.m[0] = s.d[0];
            s.m[n - 1] = s.d[n - 2];
            for k in 1..n - 1 {
                let d = (s.d[k - 1], s.d[k]);
                if d.0 * d.1 > 0.0 {
                    let h = (s.h[k - 1], s.h[k]);
                    let (w1, w2) = (2.0 * h.1 + h.0, h.1 + 2.0 * h.0);
                    s.m[k] = (w1 + w2) / (w1 / d.0 + w2 / d.1);
                }
                // Opposite slopes (a peak or a dip) or a flat side: a flat tangent, so no overshoot.
            }
            s.segments.clear();
            for k in 0..n - 1 {
                let third = s.h[k] / 3.0;
                let (m, m_next) = (s.m[k], s.m[k + 1]);
                s.segments.push(D2D1_BEZIER_SEGMENT {
                    point1: pt(pts[k].X + third, pts[k].Y + m * third),
                    point2: pt(pts[k + 1].X - third, pts[k + 1].Y - m_next * third),
                    point3: pts[k + 1],
                });
            }
            std::mem::take(&mut s.segments)
        };
        let result = (|| -> Result<()> {
            let f = &self.gfx.factory;
            let fill = f.CreatePathGeometry()?;
            let sink = fill.Open()?;
            sink.BeginFigure(pt(pts[0].X, r.bottom), D2D1_FIGURE_BEGIN_FILLED);
            sink.AddLine(pts[0]);
            sink.AddBeziers(&segments);
            sink.AddLine(pt(pts[pts.len() - 1].X, r.bottom));
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            self.gfx.dc.FillGeometry(&fill, &self.fade(hex, r.top, r.bottom, 0.5)?, None);
            let line = f.CreatePathGeometry()?;
            let sink = line.Open()?;
            sink.BeginFigure(pts[0], D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddBeziers(&segments);
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            sink.Close()?;
            self.gfx.dc.DrawGeometry(&line, &self.brush(hex, 1.0)?, 1.75, None);
            Ok(())
        })();
        self.gfx.scratch.borrow_mut().segments = segments;
        result
    }
    /// A vertical gradient of `hex`: `alpha` at `top`, fading to almost nothing at `bottom`, for the
    /// fills under graph lines.
    pub unsafe fn fade(&self, hex: u32, top: f32, bottom: f32, alpha: f32) -> Result<ID2D1Brush> {
        let key = (hex, top.to_bits(), bottom.to_bits(), alpha.to_bits());
        if let Some(b) = self.gfx.fades.borrow().get(&key) {
            return Ok(b.clone());
        }
        let stops = [
            D2D1_GRADIENT_STOP { position: 0.0, color: rgb(hex, alpha) },
            D2D1_GRADIENT_STOP { position: 1.0, color: rgb(hex, alpha * 0.06) },
        ];
        let coll = self.gfx.dc.CreateGradientStopCollection(
            &stops,
            D2D1_COLOR_SPACE_SRGB,
            D2D1_COLOR_SPACE_SRGB,
            D2D1_BUFFER_PRECISION_8BPC_UNORM,
            D2D1_EXTEND_MODE_CLAMP,
            D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT,
        )?;
        let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: pt(0.0, top), endPoint: pt(0.0, bottom) };
        let brush: ID2D1Brush = self.gfx.dc.CreateLinearGradientBrush(&props, None, &coll)?.cast()?;
        let mut fades = self.gfx.fades.borrow_mut();
        if fades.len() >= 64 {
            fades.clear();
        }
        fades.insert(key, brush.clone());
        Ok(brush)
    }
    /// Straight segments through `pts`, no fill.
    pub unsafe fn polyline(&self, pts: &[Vector2], hex: u32, alpha: f32, width: f32) -> Result<()> {
        if pts.len() < 2 {
            return Ok(());
        }
        let line = self.gfx.factory.CreatePathGeometry()?;
        let sink = line.Open()?;
        sink.BeginFigure(pts[0], D2D1_FIGURE_BEGIN_HOLLOW);
        sink.AddLines(&pts[1..]);
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        sink.Close()?;
        self.gfx.dc.DrawGeometry(&line, &self.brush(hex, alpha)?, width, None);
        Ok(())
    }
    /// Text whose right edge is at `right`.
    pub unsafe fn text_right(&self, s: &str, format: &IDWriteTextFormat, right: f32, cy: f32, hex: u32) -> Result<f32> {
        let x = right - self.width(s, format)?;
        self.text(s, format, x, cy, hex)?;
        Ok(x)
    }
    /// Text on a filled bar, snapped to whole pixels so it renders as crisply as the rest. It keeps a
    /// dark outline so it reads on any fill, but a hard one: one pixel each way, all on whole pixels
    /// (the half-pixel drop of `text`'s shadow is what made bar labels look soft).
    pub unsafe fn label(&self, s: &str, format: &IDWriteTextFormat, x: f32, cy: f32, hex: u32) -> Result<f32> {
        let (layout, w) = self.layout(s, format)?;
        let (x, cy) = (x.round(), cy.round());
        let dc = &self.gfx.dc;
        let outline = &self.gfx.outline;
        outline.SetColor(&rgb(0x000000, 0.55));
        for (dx, dy) in [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0)] {
            dc.DrawTextLayout(pt(x + dx, cy - 20.0 + dy), &layout, outline, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        dc.DrawTextLayout(pt(x, cy - 20.0), &layout, &self.brush(hex, 1.0)?, D2D1_DRAW_TEXT_OPTIONS_NONE);
        Ok(x + w)
    }
    pub unsafe fn label_right(&self, s: &str, format: &IDWriteTextFormat, right: f32, cy: f32, hex: u32) -> Result<f32> {
        let x = right - self.width(s, format)?;
        self.label(s, format, x, cy, hex)?;
        Ok(x)
    }
    /// A horizontal fill bar for used / total.
    pub unsafe fn bar(&self, r: D2D_RECT_F, frac: f32, hex: u32) -> Result<()> {
        self.rounded(r, 2.0, th().divider, 1.0)?;
        let fill = rect(r.left, r.top, r.left + frac.clamp(0.0, 1.0) * (r.right - r.left), r.bottom);
        self.rounded(fill, 2.0, hex, 1.0)
    }
}
