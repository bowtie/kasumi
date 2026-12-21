//! One overlay window: its size, place and z-order, and the layer its moving graph is on.

use std::time::{Duration, Instant};
use crate::overlay::MARGIN;
use crate::overlay::gfx::{create_graphics, create_layer, Gfx, Shared};
use windows::Win32::Foundation::{COLORREF, HMODULE, HWND};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, HWND_TOPMOST, LWA_ALPHA, SetLayeredWindowAttributes, SetWindowPos, ShowWindow, SW_HIDE,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOZORDER, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{PCWSTR, Result, w};

/// One click-through overlay window with its own swap chain: the main panel, or a widget.
pub struct Surface {
    /// The z-order insert last asked for and when, while the window has not been seen in its place
    /// since (see `place`).
    z_asked: Option<(HWND, Instant)>,
    pub hwnd: HWND,
    pub gfx: Gfx,
    /// The scrolling graph, composed above the static layer.
    pub graph: Option<Layer>,
    /// Whether the window is on screen; a shown surface is revealed only after its layers are drawn.
    revealed: bool,
    /// Physical pixel size.
    pub w: u32,
    pub h: u32,
    pub shown: bool,
    pub last_pos: Option<(i32, i32)>,
    /// Whether the static layer must be drawn again: new numbers, a new size or place, or an animation.
    pub dirty: bool,
}

/// A child DirectComposition visual with its own small swap chain, for the part that moves every
/// refresh. The static layer underneath is left alone while only this is redrawn.
pub struct Layer {
    pub gfx: Gfx,
    pub w: u32,
    pub h: u32,
    shown: bool,
}

impl Layer {
    /// The size in 96-dpi units.
    pub fn size(&self, scale: f32) -> (f32, f32) {
        (self.w as f32 / scale, self.h as f32 / scale)
    }
}

impl Surface {
    /// `size` is the logical (96-dpi) size.
    pub unsafe fn create(sh: &Shared, instance: HMODULE, title: PCWSTR, size: (f32, f32), scale: f32) -> Result<Self> {
        let (w, h) = ((size.0 * scale).round() as u32, (size.1 * scale).round() as u32);
        // Layered + transparent: mouse clicks go through to the game. No-activate + tool window: never takes
        // focus and stays off the taskbar. No redirection bitmap: DirectComposition supplies the content.
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP,
            w!("KasumiWindow"),
            title,
            WS_POPUP,
            (MARGIN * scale) as i32,
            (MARGIN * scale) as i32,
            w as i32,
            h as i32,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA)?;
        let gfx = create_graphics(sh, hwnd, w, h, scale)?;
        Ok(Surface { hwnd, gfx, graph: None, w, h, shown: false, revealed: false, last_pos: None, dirty: true, z_asked: None })
    }

    /// Creates the graph layer over `r` (96-dpi units inside the surface).
    pub unsafe fn add_graph(&mut self, sh: &Shared, r: D2D_RECT_F, scale: f32) -> Result<()> {
        let (gw, gh) = (((r.right - r.left) * scale).round() as u32, ((r.bottom - r.top) * scale).round() as u32);
        let gfx = create_layer(sh, &self.gfx._visual, gw, gh, scale)?;
        gfx._visual.SetOffsetX2(r.left * scale)?;
        gfx._visual.SetOffsetY2(r.top * scale)?;
        gfx._visual.SetContent(None::<&windows::core::IUnknown>)?;
        gfx._dcomp.Commit()?;
        self.graph = Some(Layer { gfx, w: gw, h: gh, shown: false });
        Ok(())
    }

    /// Shows or hides the graph layer without touching the window (the Card's graph can switch off
    /// while the window stays).
    pub unsafe fn set_graph_shown(&mut self, shown: bool) {
        let Some(layer) = &mut self.graph else { return };
        if layer.shown == shown {
            return;
        }
        layer.shown = shown;
        let result = if shown {
            layer.gfx._visual.SetContent(&layer.gfx.swapchain)
        } else {
            layer.gfx._visual.SetContent(None::<&windows::core::IUnknown>)
        };
        if result.is_ok() {
            let _ = layer.gfx._dcomp.Commit();
        }
    }

    /// Gives the window and its swap chain a new size (physical pixels). A window as big as the widest
    /// panel was cleared, drawn and composed in full every refresh even for a small Bar.
    pub unsafe fn resize(&mut self, w: u32, h: u32, scale: f32) -> Result<()> {
        if (w, h) == (self.w, self.h) {
            return Ok(());
        }
        self.gfx.resize(w, h, scale)?;
        (self.w, self.h) = (w, h);
        // The window follows at the next placement.
        self.last_pos = None;
        self.dirty = true;
        Ok(())
    }

    /// Marks the surface shown or hidden. Hiding happens at once; showing waits for `reveal`, so the
    /// window appears with the frame drawn this pass, not the one left over from before it was hidden
    /// (which made the panel appear first and its text and graph follow a frame or two later).
    pub unsafe fn set_shown(&mut self, shown: bool) {
        if shown != self.shown {
            self.shown = shown;
            if shown {
                self.dirty = true;
            } else {
                self.revealed = false;
                let _ = ShowWindow(self.hwnd, SW_HIDE);
                self.set_graph_shown(false);
            }
        }
    }

    /// Shows a surface marked shown, once its layers are drawn.
    pub unsafe fn reveal(&mut self) {
        if self.shown && !self.revealed {
            self.revealed = true;
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
    }

    /// Moves the window to `pos` and puts it directly above the game window, so other windows over the
    /// game cover it too (without a game window it is topmost). The z-order is checked on every pass,
    /// not only when the spot or a record changes: activating the game raises it above the overlay,
    /// and waiting for the next record to put the overlay back blinks it behind the game.
    pub unsafe fn place(&mut self, pos: (i32, i32), game: Option<HWND>) {
        let moved = self.last_pos != Some(pos);
        let wanted = above_game(self.hwnd, game);
        if wanted.is_none() {
            self.z_asked = None;
        }
        // An insert that did not take (the game raised itself again) is retried, but not on every pass:
        // each one costs a DWM composite, and a burst of them blinks the overlay.
        let insert = wanted.filter(|w| self.z_asked.is_none_or(|(asked, at)| asked != *w || at.elapsed() >= Z_RETRY));
        if moved || insert.is_some() {
            let flags = if insert.is_some() { SWP_NOACTIVATE } else { SWP_NOACTIVATE | SWP_NOZORDER };
            let _ = SetWindowPos(self.hwnd, insert, pos.0, pos.1, self.w as i32, self.h as i32, flags);
            self.last_pos = Some(pos);
            self.dirty |= moved;
        }
        if let Some(asked) = insert {
            self.z_asked = Some((asked, Instant::now()));
        }
    }
}

/// How soon an insert into the z-order that did not take is tried again.
pub const Z_RETRY: Duration = Duration::from_millis(100);

/// Where to insert `hwnd` so it sits directly above the game window, ignoring our own windows:
/// inside the game's z-order band. `None` if it already sits there. Without a game window: topmost.
pub unsafe fn above_game(hwnd: HWND, game: Option<HWND>) -> Option<HWND> {
    use windows::Win32::UI::WindowsAndMessaging::{GW_HWNDPREV, GWL_EXSTYLE, GetClassNameW, GetWindow, GetWindowLongPtrW, HWND_NOTOPMOST, HWND_TOP, IsWindow};
    let topmost = |w: HWND| GetWindowLongPtrW(w, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0;
    let Some(game) = game.filter(|g| IsWindow(Some(*g)).as_bool()) else {
        return (!topmost(hwnd)).then_some(HWND_TOPMOST);
    };
    let game_topmost = topmost(game);
    // Left topmost from when there was no game: HWND_TOP alone would keep it in the topmost band, over
    // every other window and never next to the game.
    if !game_topmost && topmost(hwnd) {
        return Some(HWND_NOTOPMOST);
    }
    let mut above = GetWindow(game, GW_HWNDPREV).ok();
    while let Some(w) = above {
        if w == hwnd {
            return None;
        }
        let mut class = [0u16; 32];
        let n = GetClassNameW(w, &mut class).max(0) as usize;
        if String::from_utf16_lossy(&class[..n.min(32)]) != "KasumiWindow" {
            // A (non-topmost) window inserted after a topmost one becomes topmost itself.
            // A non-topmost game's band ends below the topmost windows, so put the overlay
            // at the top of its own band instead of following a topmost window.
            if !game_topmost && topmost(w) {
                return Some(HWND_TOP);
            }
            return Some(w);
        }
        above = GetWindow(w, GW_HWNDPREV).ok();
    }
    Some(if game_topmost { HWND_TOPMOST } else { HWND_TOP })
}

/// The refresh rate of the display the game is on (`area` is the game's window rectangle, as the
/// collector reports it), or the primary display when that isn't known. Read at most every 2 s.
pub fn refresh_hz(area: Option<(i32, i32, i32, i32)>) -> f32 {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{
        EnumDisplaySettingsW, GetMonitorInfoW, MonitorFromPoint, DEVMODEW, ENUM_CURRENT_SETTINGS, MONITORINFO, MONITORINFOEXW,
        MONITOR_DEFAULTTOPRIMARY,
    };
    type Cached = Option<(Instant, Option<(i32, i32, i32, i32)>, f32)>;
    thread_local! {
        static CACHE: std::cell::Cell<Cached> = const { std::cell::Cell::new(None) };
    }
    CACHE.with(|c| {
        if let Some((_, _, hz)) = c.get().filter(|(t, a, _)| t.elapsed() < Duration::from_secs(2) && *a == area) {
            return hz;
        }
        let hz = unsafe {
            // The device name of the monitor under the middle of the game's window.
            let device = area.and_then(|(l, t, r, b)| {
                let mut info = MONITORINFOEXW::default();
                info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
                let monitor = MonitorFromPoint(POINT { x: (l + r) / 2, y: (t + b) / 2 }, MONITOR_DEFAULTTOPRIMARY);
                GetMonitorInfoW(monitor, &mut info as *mut MONITORINFOEXW as *mut MONITORINFO).as_bool().then_some(info.szDevice)
            });
            let name = device.as_ref().map_or(windows::core::PCWSTR::null(), |d| windows::core::PCWSTR(d.as_ptr()));
            let mut dm = DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, ..Default::default() };
            if EnumDisplaySettingsW(name, ENUM_CURRENT_SETTINGS, &mut dm).as_bool() && dm.dmDisplayFrequency > 1 {
                dm.dmDisplayFrequency as f32
            } else {
                60.0
            }
        };
        c.set(Some((Instant::now(), area, hz)));
        hz
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_overlay_leaves_the_topmost_band_for_an_ordinary_game() {
        use crate::overlay::tray::wndproc;
        use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, RegisterClassW, SWP_NOMOVE, SWP_NOSIZE, WNDCLASSW};
        unsafe {
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(wndproc), lpszClassName: w!("KasumiWindow"), ..Default::default() });
            let window = |class: PCWSTR| {
                CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, class, w!("z-order test"), WS_POPUP, -3000, -3000, 4, 4, None, None, None, None).unwrap()
            };
            let (game, overlay) = (window(w!("STATIC")), window(w!("KasumiWindow")));
            // Without a game: topmost, once.
            let insert = |after: HWND| SetWindowPos(overlay, Some(after), 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE).unwrap();
            assert_eq!(above_game(overlay, None), Some(HWND_TOPMOST));
            insert(HWND_TOPMOST);
            assert_eq!(above_game(overlay, None), None);
            // With one: a few inserts settle it (other programs' windows may move meanwhile).
            let mut settled = false;
            for _ in 0..10 {
                match above_game(overlay, Some(game)) {
                    Some(after) => insert(after),
                    None => {
                        settled = true;
                        break;
                    }
                }
            }
            let _ = DestroyWindow(overlay);
            let _ = DestroyWindow(game);
            assert!(settled, "the overlay must end up directly above the game");
        }
    }
}
