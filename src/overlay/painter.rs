//! Text and shapes, drawn the way every widget needs them.

use crate::overlay::gfx::{Gfx, Shaped};
use crate::overlay::style::{pt, rect, rgb, shadow_alpha, th};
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
    /// The shaped text, from the cache when this string was drawn before. The layout is
    /// 40 px high so the text centres on the same line as drawing into a 40 px rectangle did.
    unsafe fn layout(&self, s: &str, format: &IDWriteTextFormat) -> Result<Shaped> {
        let g = self.gfx;
        let key = format.as_raw() as usize;
        if let Some(hit) = g.layouts.borrow().get(&key).and_then(|m| m.get(s)) {
            return Ok(hit.clone());
        }
        let s16: Vec<u16> = s.encode_utf16().collect();
        let layout = g.dw.CreateTextLayout(&s16, format, 2000.0, 40.0)?;
        let mut m = DWRITE_TEXT_METRICS::default();
        layout.GetMetrics(&mut m)?;
        let (mut line, mut lines) = ([DWRITE_LINE_METRICS::default()], 0);
        layout.GetLineMetrics(Some(&mut line), &mut lines)?;
        let made = Shaped { layout, width: m.widthIncludingTrailingWhitespace, base: m.top + line[0].baseline };
        // Numbers change all the time: start over rather than grow without end.
        if g.layout_count.get() >= 1500 {
            g.layouts.borrow_mut().clear();
            g.layout_count.set(0);
        }
        g.layouts.borrow_mut().entry(key).or_default().insert(s.to_string(), made.clone());
        g.layout_count.set(g.layout_count.get() + 1);
        Ok(made)
    }
    /// Text with a shadow a pixel below it, left edge at `x`, vertically centred on `cy`. Returns the right edge. An
    /// outline all round would fill the gaps in small letters.
    pub unsafe fn text(&self, s: &str, format: &IDWriteTextFormat, x: f32, cy: f32, hex: u32) -> Result<f32> {
        let Shaped { layout, width, .. } = self.layout(s, format)?;
        let dc = &self.gfx.dc;
        dc.DrawTextLayout(pt(x, cy - 19.0), &layout, &self.shadow, D2D1_DRAW_TEXT_OPTIONS_NONE);
        dc.DrawTextLayout(pt(x, cy - 20.0), &layout, &self.brush(hex, 1.0)?, D2D1_DRAW_TEXT_OPTIONS_NONE);
        Ok(x + width)
    }
    pub unsafe fn width(&self, s: &str, format: &IDWriteTextFormat) -> Result<f32> {
        Ok(self.layout(s, format)?.width)
    }
    /// The baseline of text in `format` that is centred on `cy`.
    pub unsafe fn baseline(&self, format: &IDWriteTextFormat, cy: f32) -> Result<f32> {
        Ok(cy - 20.0 + self.layout("0", format)?.base)
    }
    /// Text without an outline, its left edge at `x` and its baseline at `base`. Returns the right edge.
    pub unsafe fn crisp(&self, s: &str, format: &IDWriteTextFormat, x: f32, base: f32, hex: u32) -> Result<f32> {
        let text = self.layout(s, format)?;
        self.gfx.dc.DrawTextLayout(pt(x, base - text.base), &text.layout, &self.brush(hex, 1.0)?, D2D1_DRAW_TEXT_OPTIONS_NONE);
        Ok(x + text.width)
    }
    /// `r` with its edges on whole pixels of the screen, at any scale: an edge part way into a pixel shimmers as the
    /// shape changes.
    pub unsafe fn snapped(&self, r: D2D_RECT_F) -> D2D_RECT_F {
        let dc = &self.gfx.dc;
        let (mut dpi, mut dpi_y, mut at) = (96.0, 96.0, windows_numerics::Matrix3x2::identity());
        dc.GetDpi(&mut dpi, &mut dpi_y);
        dc.GetTransform(&mut at);
        let k = dpi / 96.0;
        let on = |v: f32, by: f32| ((v + by) * k).round() / k - by;
        rect(on(r.left, at.M31), on(r.top, at.M32), on(r.right, at.M31), on(r.bottom, at.M32))
    }
    /// A thin line just inside the edge of a rounded rectangle.
    pub unsafe fn edge(&self, r: D2D_RECT_F, radius: f32, hex: u32, a: f32) -> Result<()> {
        let inside = rect(r.left + 0.5, r.top + 0.5, r.right - 0.5, r.bottom - 0.5);
        self.gfx.dc.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: inside, radiusX: radius - 0.5, radiusY: radius - 0.5 }, &self.brush(hex, a)?, 1.0, None);
        Ok(())
    }
    /// A value in the value font followed by a smaller unit, ending at `right`.
    pub unsafe fn value_unit(&self, value: &str, unit: &str, right: f32, cy: f32, hex: u32) -> Result<()> {
        let g = self.gfx;
        // The unit is small and quiet beside its number, on the same baseline.
        let x = self.text_right(unit, &g.f_text, right, cy + 1.4, kasumi::design::soft())?;
        self.text_right(value, &g.f_val, x - if unit.starts_with('%') { 2.0 } else { 4.0 }, cy, hex)?;
        Ok(())
    }
    pub unsafe fn rounded(&self, r: D2D_RECT_F, radius: f32, hex: u32, a: f32) -> Result<()> {
        self.gfx.dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius }, &self.brush(hex, a)?);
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
        let result = self.curve(r, &pts, hex, 0.5);
        self.gfx.scratch.borrow_mut().points = pts;
        result
    }

    /// A smooth curve through `pts` (left to right, increasing x) with a fill, `fill` strong at the top of `r`, fading
    /// down to its bottom.
    /// Monotone cubic interpolation (Fritsch-Carlson) drawn as Bézier segments: the curve bends smoothly
    /// but never rises above or dips below its neighbouring points, so spikes stay clean peaks without
    /// the bulges a Catmull-Rom spline puts around them.
    pub unsafe fn curve(&self, r: D2D_RECT_F, pts: &[Vector2], hex: u32, fill: f32) -> Result<()> {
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
            let area = f.CreatePathGeometry()?;
            let sink = area.Open()?;
            sink.BeginFigure(pt(pts[0].X, r.bottom), D2D1_FIGURE_BEGIN_FILLED);
            sink.AddLine(pts[0]);
            sink.AddBeziers(&segments);
            sink.AddLine(pt(pts[pts.len() - 1].X, r.bottom));
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            self.gfx.dc.FillGeometry(&area, &self.fade(hex, r.top, r.bottom, fill)?, None);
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
    /// Runs `draw` with everything outside `r`, its corners rounded, left out.
    pub unsafe fn clipped(&self, r: D2D_RECT_F, radius: f32, draw: impl FnOnce() -> Result<()>) -> Result<()> {
        self.masked(r, radius, None, draw)
    }
    /// What `draw` draws, scaled by `size`, then moved by `by`, `seen` (0 to 1) opaque. These can be nested.
    pub unsafe fn moved(&self, size: f32, by: (f32, f32), seen: f32, draw: impl FnOnce() -> Result<()>) -> Result<()> {
        use windows_numerics::Matrix3x2;
        let dc = &self.gfx.dc;
        let mut outer = Matrix3x2::identity();
        dc.GetTransform(&mut outer);
        dc.SetTransform(&(Matrix3x2 { M11: size, M12: 0.0, M21: 0.0, M22: size, M31: by.0, M32: by.1 } * outer));
        if seen < 1.0 {
            let layer = D2D1_LAYER_PARAMETERS1 {
                contentBounds: rect(-1e6, -1e6, 1e6, 1e6),
                maskTransform: Matrix3x2::identity(),
                opacity: seen,
                layerOptions: D2D1_LAYER_OPTIONS1_NONE,
                ..Default::default()
            };
            dc.PushLayer(&layer, None::<&ID2D1Layer>);
        }
        let result = draw();
        if seen < 1.0 {
            dc.PopLayer();
        }
        dc.SetTransform(&outer);
        result
    }
    /// `clipped`, and fading in from nothing at `from` to full strength at `to` (x).
    pub unsafe fn clipped_fade_in(&self, r: D2D_RECT_F, radius: f32, from: f32, to: f32, draw: impl FnOnce() -> Result<()>) -> Result<()> {
        // No colour is above 0xFFFFFF, so this can't meet a vertical fade's key.
        let key = (u32::MAX, from.to_bits(), to.to_bits(), 0);
        let cached = self.gfx.fades.borrow().get(&key).cloned();
        let mask = match cached {
            Some(brush) => brush,
            None => self.gradient(key, &[(0.0, rgb(0, 0.0)), (1.0, rgb(0, 1.0))], pt(from, 0.0), pt(to, 0.0))?,
        };
        self.masked(r, radius, Some(mask), draw)
    }
    unsafe fn masked(&self, r: D2D_RECT_F, radius: f32, mask: Option<ID2D1Brush>, draw: impl FnOnce() -> Result<()>) -> Result<()> {
        use std::mem::ManuallyDrop;
        let shape = self.gfx.factory.CreateRoundedRectangleGeometry(&D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius })?;
        let mut layer = D2D1_LAYER_PARAMETERS1 {
            contentBounds: r,
            geometricMask: ManuallyDrop::new(Some(shape.cast()?)),
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            maskTransform: windows_numerics::Matrix3x2::identity(),
            opacity: 1.0,
            opacityBrush: ManuallyDrop::new(mask),
            layerOptions: D2D1_LAYER_OPTIONS1_NONE,
        };
        self.gfx.dc.PushLayer(&layer, None::<&ID2D1Layer>);
        ManuallyDrop::drop(&mut layer.geometricMask);
        ManuallyDrop::drop(&mut layer.opacityBrush);
        let result = draw();
        self.gfx.dc.PopLayer();
        result
    }
    /// A vertical gradient of `hex`: `alpha` at `top`, fading to almost nothing at `bottom`, for the
    /// fills under graph lines.
    pub unsafe fn fade(&self, hex: u32, top: f32, bottom: f32, alpha: f32) -> Result<ID2D1Brush> {
        let key = (hex, top.to_bits(), bottom.to_bits(), alpha.to_bits());
        if let Some(b) = self.gfx.fades.borrow().get(&key) {
            return Ok(b.clone());
        }
        self.gradient(key, &[(0.0, rgb(hex, alpha)), (1.0, rgb(hex, alpha * 0.06))], pt(0.0, top), pt(0.0, bottom))
    }
    /// Makes the gradient through `stops` (position, colour) and keeps it under `key`.
    unsafe fn gradient(&self, key: (u32, u32, u32, u32), stops: &[(f32, D2D1_COLOR_F)], start: Vector2, end: Vector2) -> Result<ID2D1Brush> {
        let stops: Vec<_> = stops.iter().map(|&(position, color)| D2D1_GRADIENT_STOP { position, color }).collect();
        let coll = self.gfx.dc.CreateGradientStopCollection(
            &stops,
            D2D1_COLOR_SPACE_SRGB,
            D2D1_COLOR_SPACE_SRGB,
            D2D1_BUFFER_PRECISION_8BPC_UNORM,
            D2D1_EXTEND_MODE_CLAMP,
            D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT,
        )?;
        let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: start, endPoint: end };
        let brush: ID2D1Brush = self.gfx.dc.CreateLinearGradientBrush(&props, None, &coll)?.cast()?;
        let mut fades = self.gfx.fades.borrow_mut();
        if fades.len() >= 64 {
            fades.clear();
        }
        fades.insert(key, brush.clone());
        Ok(brush)
    }
    /// Text whose right edge is at `right`.
    pub unsafe fn text_right(&self, s: &str, format: &IDWriteTextFormat, right: f32, cy: f32, hex: u32) -> Result<f32> {
        let x = right - self.width(s, format)?;
        self.text(s, format, x, cy, hex)?;
        Ok(x)
    }
    /// A slim bar filled to `frac` (0 to 1), round at both ends.
    pub unsafe fn bar(&self, r: D2D_RECT_F, frac: f32, hex: u32) -> Result<()> {
        let h = r.bottom - r.top;
        self.rounded(r, h / 2.0, th().divider, 0.7)?;
        if frac <= 0.0 {
            return Ok(());
        }
        self.rounded(rect(r.left, r.top, r.left + (frac.min(1.0) * (r.right - r.left)).max(h), r.bottom), h / 2.0, hex, 1.0)
    }
}
