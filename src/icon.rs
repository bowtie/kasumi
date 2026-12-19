//! Kasumi's icon ("K in mist", drawn like assets/make-icon.ps1) in the colours of the current theme:
//! the tile is the accent and the K is the background. It is drawn here at any size, as pixels for
//! the tray and the taskbar and as SVG for the title bar.

use crate::theme;

/// The two colours: the tile and the ink.
pub fn colors() -> (u32, u32) {
    let c = theme::colors();
    (c.primary, c.on_primary)
}

/// The icon as an SVG on the 128 unit grid.
pub fn svg() -> String {
    let (tile, ink) = colors();
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 128 128\"><rect width=\"128\" height=\"128\" rx=\"28\" fill=\"#{tile:06x}\"/>\
<g fill=\"#{ink:06x}\"><rect x=\"30\" y=\"26\" width=\"17\" height=\"76\" rx=\"4\"/>\
<polygon points=\"47,62 80,26 102,26 60,72 47,72\"/><rect x=\"58\" y=\"78\" width=\"46\" height=\"13\" rx=\"6.5\"/>\
<rect x=\"72\" y=\"96\" width=\"32\" height=\"12\" rx=\"6\" fill-opacity=\"0.55\"/></g></svg>"
    )
}

fn in_round_rect(x: f32, y: f32, (rx, ry, w, h, r): (f32, f32, f32, f32, f32)) -> bool {
    if x < rx || y < ry || x > rx + w || y > ry + h {
        return false;
    }
    let cx = x.clamp(rx + r, rx + w - r);
    let cy = y.clamp(ry + r, ry + h - r);
    (x - cx).powi(2) + (y - cy).powi(2) <= r * r
}

fn in_leg(x: f32, y: f32) -> bool {
    let p = [(47.0, 62.0), (80.0, 26.0), (102.0, 26.0), (60.0, 72.0), (47.0, 72.0)];
    let mut inside = false;
    let mut j = p.len() - 1;
    for i in 0..p.len() {
        let ((xi, yi), (xj, yj)) = (p[i], p[j]);
        if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// The icon as `px` by `px` pixels, BGRA with straight alpha, top row first.
pub fn pixels(px: usize) -> Vec<u8> {
    let (tile, ink) = colors();
    let mut out = Vec::with_capacity(px * px * 4);
    const N: usize = 4;
    for py in 0..px {
        for pxl in 0..px {
            let (mut a, mut r, mut g, mut b) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
            for sy in 0..N {
                for sx in 0..N {
                    let x = (pxl as f32 + (sx as f32 + 0.5) / N as f32) * 128.0 / px as f32;
                    let y = (py as f32 + (sy as f32 + 0.5) / N as f32) * 128.0 / px as f32;
                    if !in_round_rect(x, y, (0.0, 0.0, 128.0, 128.0, 28.0)) {
                        continue;
                    }
                    // The tile, then the ink over it, the mist at 55 per cent.
                    let (mut c, mut cover) = (tile, 1.0f32);
                    if in_round_rect(x, y, (30.0, 26.0, 17.0, 76.0, 4.0)) || in_leg(x, y) || in_round_rect(x, y, (58.0, 78.0, 46.0, 13.0, 6.5)) {
                        c = ink;
                    } else if in_round_rect(x, y, (72.0, 96.0, 32.0, 12.0, 6.0)) {
                        let mix = |s: u32, t: u32, sh: u32| (((s >> sh) & 255) as f32 * 0.45 + ((t >> sh) & 255) as f32 * 0.55) as u32;
                        c = (mix(tile, ink, 16) << 16) | (mix(tile, ink, 8) << 8) | mix(tile, ink, 0);
                    }
                    cover = cover.max(0.0);
                    a += cover;
                    r += ((c >> 16) & 255) as f32 * cover;
                    g += ((c >> 8) & 255) as f32 * cover;
                    b += (c & 255) as f32 * cover;
                }
            }
            let n = (N * N) as f32;
            if a > 0.0 {
                out.extend([(b / a) as u8, (g / a) as u8, (r / a) as u8, (a / n * 255.0) as u8]);
            } else {
                out.extend([0, 0, 0, 0]);
            }
        }
    }
    out
}

/// An icon handle of `px` pixels in the current theme's colours. The caller owns it.
pub fn hicon(px: i32) -> Option<windows::Win32::UI::WindowsAndMessaging::HICON> {
    use windows::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
    use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, ICONINFO};
    let data = pixels(px as usize);
    let mask = vec![0u8; (px as usize).div_ceil(16) * 2 * px as usize];
    unsafe {
        let color = CreateBitmap(px, px, 1, 32, Some(data.as_ptr() as *const _));
        let monochrome = CreateBitmap(px, px, 1, 1, Some(mask.as_ptr() as *const _));
        let info = ICONINFO { fIcon: true.into(), xHotspot: 0, yHotspot: 0, hbmMask: monochrome, hbmColor: color };
        let icon = CreateIconIndirect(&info).ok();
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(monochrome.into());
        icon
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tile_is_the_accent_and_the_corners_are_clear() {
        theme::set("");
        let p = pixels(32);
        // The corner is transparent, the pixel at the tile's top right is the accent.
        assert_eq!(p[3], 0);
        let i = (3 * 32 + 28) * 4;
        let (tile, _) = colors();
        assert_eq!(&p[i..i + 4], &[(tile & 255) as u8, (tile >> 8 & 255) as u8, (tile >> 16 & 255) as u8, 255]);
    }
}
