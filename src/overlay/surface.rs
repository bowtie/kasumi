//! One overlay window: its size, place and z-order, and the layer its moving graph is on.

use std::time::{Duration, Instant};
use crate::overlay::MARGIN;
use crate::overlay::gfx::{create_graphics, create_layer, Gfx, Shared};
use windows::Win32::Foundation::{COLORREF, HMODULE, HWND};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::DirectComposition::{IDCompositionEffect, IDCompositionEffectGroup};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, HWND_NOTOPMOST, HWND_TOPMOST, LWA_ALPHA, SetLayeredWindowAttributes, SetWindowPos, ShowWindow, SW_HIDE,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, WS_EX_LAYERED, WS_EX_NOACTIVATE,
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
    /// How much of all of it shows (0 to 1), and what sets that while it is part way.
    opacity: f32,
    fade: Option<IDCompositionEffectGroup>,
}

/// A child DirectComposition visual with its own small swap chain, for the part that moves every
/// refresh. The static layer underneath is left alone while only this is redrawn.
pub struct Layer {
    pub gfx: Gfx,
    /// Where it is on the surface: left, top, right, bottom (physical pixels).
    place: [i32; 4],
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
        Ok(Surface { hwnd, gfx, graph: None, w, h, shown: false, revealed: false, last_pos: None, dirty: true, z_asked: None, opacity: 1.0, fade: None })
    }

    /// Creates the graph layer over `r` (96-dpi units inside the surface).
    pub unsafe fn add_graph(&mut self, sh: &Shared, r: D2D_RECT_F, scale: f32) -> Result<()> {
        let (gw, gh) = (((r.right - r.left) * scale).round() as u32, ((r.bottom - r.top) * scale).round() as u32);
        let gfx = create_layer(sh, &self.gfx._visual, gw, gh, scale)?;
        gfx._visual.SetOffsetX2(r.left * scale)?;
        gfx._visual.SetOffsetY2(r.top * scale)?;
        gfx._visual.SetContent(None::<&windows::core::IUnknown>)?;
        gfx._dcomp.Commit()?;
        self.graph = Some(Layer { gfx, place: [0; 4], w: gw, h: gh, shown: false });
        Ok(())
    }

    /// Puts the graph layer over `r` (96-dpi units inside the surface): each style has its graph elsewhere.
    pub unsafe fn place_graph(&mut self, r: D2D_RECT_F, scale: f32) -> Result<()> {
        let Some(layer) = &mut self.graph else { return Ok(()) };
        let place = [r.left, r.top, r.right, r.bottom].map(|v| (v * scale).round() as i32);
        if layer.place == place {
            return Ok(());
        }
        layer.place = place;
        let (w, h) = ((place[2] - place[0]) as u32, (place[3] - place[1]) as u32);
        if (w, h) != (layer.w, layer.h) {
            layer.gfx.resize(w, h, scale)?;
            (layer.w, layer.h) = (w, h);
        }
        layer.gfx._visual.SetOffsetX2(place[0] as f32)?;
        layer.gfx._visual.SetOffsetY2(place[1] as f32)?;
        layer.gfx._dcomp.Commit()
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

    /// Fades all of it, the graph too. In full it has no effect on it at all.
    pub unsafe fn set_opacity(&mut self, opacity: f32) -> Result<()> {
        if self.opacity == opacity {
            return Ok(());
        }
        self.opacity = opacity;
        if opacity >= 1.0 {
            self.fade = None;
            self.gfx._visual.SetEffect(None::<&IDCompositionEffect>)?;
        } else {
            if self.fade.is_none() {
                let fade = self.gfx._dcomp.CreateEffectGroup()?;
                self.gfx._visual.SetEffect(&fade)?;
                self.fade = Some(fade);
            }
            if let Some(fade) = &self.fade {
                fade.SetOpacity2(opacity)?;
            }
        }
        self.gfx._dcomp.Commit()
    }

    /// Shows a surface marked shown, once its layers are drawn.
    pub unsafe fn reveal(&mut self) {
        if self.shown && !self.revealed {
            self.revealed = true;
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
    }

    /// Shows this one, drawn and in place, and hides `other` in the same step.
    pub unsafe fn take_over(&mut self, other: &mut Surface) {
        use windows::Win32::UI::WindowsAndMessaging::{BeginDeferWindowPos, DeferWindowPos, EndDeferWindowPos, SWP_HIDEWINDOW, SWP_SHOWWINDOW};
        if other.revealed && !self.revealed {
            let swap = |flag| SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | flag;
            let _ = BeginDeferWindowPos(2)
                .and_then(|d| DeferWindowPos(d, self.hwnd, None, 0, 0, 0, 0, swap(SWP_SHOWWINDOW)))
                .and_then(|d| DeferWindowPos(d, other.hwnd, None, 0, 0, 0, 0, swap(SWP_HIDEWINDOW)))
                .and_then(|d| EndDeferWindowPos(d));
        }
        // Whatever that left to do.
        self.reveal();
        other.set_shown(false);
    }

    /// Moves the window to `pos` and into its place in the z-order (see `above_game`), which is checked
    /// on every pass, as other windows move without the overlay hearing of it.
    pub unsafe fn place(&mut self, pos: (i32, i32), game: Option<HWND>) {
        let moved = self.last_pos != Some(pos);
        let area = (pos.0, pos.1, pos.0 + self.w as i32, pos.1 + self.h as i32);
        let mut wanted = above_game(self.hwnd, game, area);
        // Leaving the topmost windows puts it over all the others: on to its place next to the game at once, before it can
        // be seen there.
        if wanted == Some(HWND_NOTOPMOST) && self.z_asked.is_none_or(|(asked, at)| asked != HWND_NOTOPMOST || at.elapsed() >= Z_RETRY) {
            let _ = SetWindowPos(self.hwnd, wanted, 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE);
            wanted = above_game(self.hwnd, game, area);
        }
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

/// Keeps Windows from giving this thread an input method window. Call before the first window is made. That
/// hidden window belongs to the thread's first window (the panel). With another window over the game,
/// Windows can make it topmost by itself, and then ignores, without an error, every request to make its
/// owner topmost: the panel stayed below the game. The overlay takes no typing.
pub unsafe fn without_input_method() {
    let _ = windows::Win32::UI::Input::Ime::ImmDisableIME(0);
}

/// How soon an insert into the z-order that did not take is tried again.
pub const Z_RETRY: Duration = Duration::from_millis(100);

/// Whether a window the user can see lies between the game and the topmost windows, over `area` (left,
/// top, right, bottom).
unsafe fn covered(game: HWND, area: (i32, i32, i32, i32)) -> bool {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    use windows::Win32::UI::WindowsAndMessaging::{GW_HWNDPREV, GWL_EXSTYLE, GetClassNameW, GetWindow, GetWindowLongPtrW, GetWindowRect, IsIconic, IsWindowVisible};
    let mut above = GetWindow(game, GW_HWNDPREV).ok();
    while let Some(w) = above {
        if GetWindowLongPtrW(w, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0 {
            return false;
        }
        let mut r = RECT::default();
        if IsWindowVisible(w).as_bool()
            && !IsIconic(w).as_bool()
            && GetWindowRect(w, &mut r).is_ok()
            && r.left < area.2 && r.right > area.0 && r.top < area.3 && r.bottom > area.1
        {
            let mut class = [0u16; 32];
            let n = GetClassNameW(w, &mut class).max(0) as usize;
            // Suspended apps and other desktops' windows stay in the list, visible but cloaked.
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(w, DWMWA_CLOAKED, (&mut cloaked as *mut u32).cast(), 4);
            if cloaked == 0 && String::from_utf16_lossy(&class[..n.min(32)]) != "KasumiWindow" {
                return true;
            }
        }
        above = GetWindow(w, GW_HWNDPREV).ok();
    }
    false
}

/// Where to insert `hwnd`, which is to lie over `area`; `None` if it is in its place. Topmost, so a click
/// on the game, which raises the game over every ordinary window, never lifts it over the overlay (it
/// blinked behind the game until the next pass). Only while another window covers that spot, directly
/// above the game instead, ignoring our own windows, so that window covers the overlay too.
pub unsafe fn above_game(hwnd: HWND, game: Option<HWND>, area: (i32, i32, i32, i32)) -> Option<HWND> {
    use windows::Win32::UI::WindowsAndMessaging::{GW_HWNDPREV, GWL_EXSTYLE, GetClassNameW, GetWindow, GetWindowLongPtrW, HWND_TOP, IsWindow};
    let topmost = |w: HWND| GetWindowLongPtrW(w, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0;
    let Some(game) = game.filter(|g| IsWindow(Some(*g)).as_bool()) else {
        return (!topmost(hwnd)).then_some(HWND_TOPMOST);
    };
    let game_topmost = topmost(game);
    if !game_topmost && !covered(game, area) {
        return (!topmost(hwnd)).then_some(HWND_TOPMOST);
    }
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
    fn the_overlay_is_topmost_until_a_window_covers_it() {
        use crate::overlay::tray::wndproc;
        use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, GWL_EXSTYLE, GetWindowLongPtrW, HWND_TOP, RegisterClassW, WNDCLASSW};
        unsafe {
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(wndproc), lpszClassName: w!("KasumiWindow"), ..Default::default() });
            let window = |class: PCWSTR| {
                CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, class, w!("z-order test"), WS_POPUP, -3000, -3000, 4, 4, None, None, None, None).unwrap()
            };
            let (game, cover, overlay) = (window(w!("STATIC")), window(w!("STATIC")), window(w!("KasumiWindow")));
            let area = (-3000, -3000, -2996, -2996);
            let insert = |w: HWND, after: HWND| SetWindowPos(w, Some(after), 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE);
            let topmost = || GetWindowLongPtrW(overlay, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0;
            // Without a game, and over one that nothing covers: topmost, once.
            assert_eq!(above_game(overlay, None, area), Some(HWND_TOPMOST));
            assert_eq!(above_game(overlay, Some(game), area), Some(HWND_TOPMOST));
            insert(overlay, HWND_TOPMOST).unwrap();
            assert_eq!(above_game(overlay, None, area), None);
            assert_eq!(above_game(overlay, Some(game), area), None);
            // Activating the game raises it: the overlay needs no repair.
            insert(game, HWND_TOP).unwrap();
            assert_eq!(above_game(overlay, Some(game), area), None);
            // A window over that spot: out of the topmost band. One elsewhere changes nothing.
            insert(cover, HWND_TOP).unwrap();
            let _ = ShowWindow(cover, SW_SHOWNOACTIVATE);
            assert_eq!(above_game(overlay, Some(game), (-2000, -3000, -1996, -2996)), None);
            // A few inserts settle it (other programs' windows may move meanwhile). Windows refuses a place
            // next to an administrator's window, unless the test runs as administrator like Kasumi.
            let (mut settled, mut refused) = (false, false);
            for _ in 0..10 {
                match above_game(overlay, Some(game), area) {
                    Some(after) => refused |= insert(overlay, after).is_err(),
                    None => {
                        settled = true;
                        break;
                    }
                }
            }
            let left = !topmost();
            // Uncovered again: back to topmost.
            let _ = ShowWindow(cover, SW_HIDE);
            let back = above_game(overlay, Some(game), area);
            for w in [overlay, cover, game] {
                let _ = DestroyWindow(w);
            }
            assert!(left, "the overlay must leave the topmost band");
            assert!(settled || refused, "the overlay must end up directly above the game");
            assert_eq!(back, Some(HWND_TOPMOST));
        }
    }

    /// A widget that moved behind a window showed over it until the next pass.
    #[test]
    fn a_surface_that_moves_behind_a_window_is_there_at_once() {
        use crate::overlay::tray::wndproc;
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, GW_HWNDPREV, GetWindow, RegisterClassW, WNDCLASSW};
        unsafe {
            without_input_method();
            let instance = GetModuleHandleW(None).unwrap();
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: instance.into(), lpszClassName: w!("KasumiWindow"), ..Default::default() });
            let Ok(shared) = crate::overlay::gfx::create_shared() else { return };
            let mut surface = Surface::create(&shared, instance, w!("panel"), (100.0, 100.0), 1.0).unwrap();
            let window = |x: i32, w: i32| {
                let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, w!("STATIC"), w!("z-order test"), WS_POPUP, x, -9000, w, 400, None, None, None, None).unwrap();
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                hwnd
            };
            // The cover is over the right half of the game.
            let (game, cover) = (window(-9000, 800), window(-8600, 400));
            surface.set_shown(true);
            surface.place((-8900, -8900), Some(game));
            surface.reveal();
            surface.place((-8500, -8900), Some(game));
            let mut above = GetWindow(cover, GW_HWNDPREV).ok();
            let mut over = false;
            while let Some(w) = above {
                over |= w == surface.hwnd;
                above = GetWindow(w, GW_HWNDPREV).ok();
            }
            for hwnd in [surface.hwnd, cover, game] {
                let _ = DestroyWindow(hwnd);
            }
            assert!(!over, "the surface shows over the window that covers it");
        }
    }

    /// The panel, the thread's first window, once stayed below a game that had been covered for a while.
    #[test]
    fn every_surface_is_topmost_over_a_game_that_was_covered() {
        use crate::overlay::tray::wndproc;
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, GWL_EXSTYLE, GetWindowLongPtrW, HWND_TOP, RegisterClassW, WNDCLASSW};
        unsafe {
            without_input_method();
            let instance = GetModuleHandleW(None).unwrap();
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: instance.into(), lpszClassName: w!("KasumiWindow"), ..Default::default() });
            // A machine without a graphics device has no overlay either.
            let Ok(shared) = crate::overlay::gfx::create_shared() else { return };
            let mut surfaces = [w!("panel"), w!("pacing"), w!("latency")].map(|t| Surface::create(&shared, instance, t, (400.0, 300.0), 1.0).unwrap());
            let window = || {
                let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, w!("STATIC"), w!("z-order test"), WS_POPUP, -6000, -6000, 900, 900, None, None, None, None).unwrap();
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                hwnd
            };
            let (game, cover) = (window(), window());
            std::thread::sleep(Duration::from_millis(1200));
            // The game comes to the front.
            let _ = SetWindowPos(game, Some(HWND_TOP), 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE);
            for _ in 0..3 {
                for s in &mut surfaces {
                    s.set_shown(true);
                    s.place((-5900, -5900), Some(game));
                    s.reveal();
                }
                std::thread::sleep(Z_RETRY);
            }
            let topmost = surfaces.each_ref().map(|s| GetWindowLongPtrW(s.hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0);
            for hwnd in surfaces.iter().map(|s| s.hwnd).chain([game, cover]) {
                let _ = DestroyWindow(hwnd);
            }
            assert_eq!(topmost, [true; 3]);
        }
    }
}
