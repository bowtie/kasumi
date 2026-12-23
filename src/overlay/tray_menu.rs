//! The tray icon's menu: the overlay and its widgets as rows in their colours, like the figures' list in the settings
//! window, over Settings and Quit. It runs along with the overlay's loop, which a menu of Windows' own holds up.

use std::cell::RefCell;
use std::time::{Duration, Instant};
use crate::overlay::gfx::{create_graphics, Gfx, Shared};
use crate::overlay::painter::Painter;
use crate::overlay::style::{mix_rgb, rect, rgb, th};
use crate::overlay::tray::Command;
use kasumi::config::{Config, HotkeyAction};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D_SIZE_F};
use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext5;
use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;
use windows::Win32::Graphics::Dxgi::DXGI_PRESENT;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_DOWN, VK_ESCAPE, VK_LBUTTON, VK_LEFT, VK_RBUTTON, VK_RETURN, VK_RIGHT, VK_SPACE, VK_UP};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Interface, PCWSTR, Result, w};

const CLASS: PCWSTR = w!("KasumiMenu");

/// Its measures (96-dpi units): its width, the space around the rows, a row, the space between two that belong together,
/// the line above the last ones, the round corners.
const WIDTH: f32 = 200.0;
const PAD: f32 = 5.0;
const ROW: f32 = 30.0;
const BETWEEN: f32 = 3.0;
const LINE: f32 = 11.0;
const RADIUS: f32 = 8.0;
/// The space in a row's ends, and where a row's name starts after its icon or tick.
const ENDS: f32 = 9.0;
const NAME_X: f32 = ENDS + ICON + 9.0;
const ICON: f32 = 15.0;
/// A tick's box and the tick in it.
const TICK: (f32, f32) = (14.0, 10.0);
/// A switch: its track, its knob and the space around that.
const SWITCH: (f32, f32) = (26.0, 16.0);
const KNOB: f32 = 10.0;
const INSET: f32 = 3.0;

/// How long a switch takes to flip.
const FLIP: Duration = Duration::from_millis(200);

/// How long it takes to fade in, and a row to light up.
const FADE: Duration = Duration::from_millis(150);

/// One choice.
struct Row {
    command: Command,
    name: &'static str,
    /// Its icon; a widget has a tick instead.
    icon: Option<&'static str>,
    color: u32,
    /// Whether it is on, if it can be, and how far it has changed to that (0 to 1).
    on: Option<bool>,
    turned: f32,
    /// How far it is lit under the pointer (0 to 1).
    lit: f32,
}

fn switched(command: Command, cfg: &Config) -> Option<bool> {
    let Command::Switch(what) = command else { return None };
    Some(match what {
        HotkeyAction::Toggle => cfg.enabled,
        HotkeyAction::Panel => cfg.show_panel,
        HotkeyAction::Pacing => cfg.pacing.shown,
        HotkeyAction::Latency => cfg.latency.shown,
    })
}

/// The overlay and its widgets, in the colours they have in the settings window, then `FOOT` buttons side by side.
fn rows(cfg: &Config) -> Vec<Row> {
    let row = |command, name, icon, color| {
        let on = switched(command, cfg);
        Row { command, name, icon, color, on, turned: if on == Some(true) { 1.0 } else { 0.0 }, lit: 0.0 }
    };
    vec![
        row(Command::Switch(HotkeyAction::Toggle), "Overlay", Some(include_str!("../../assets/icons/power.svg")), th().green),
        row(Command::Switch(HotkeyAction::Panel), "Stats panel", None, th().stats_panel()),
        row(Command::Switch(HotkeyAction::Latency), "Latency", None, th().latency_widget()),
        row(Command::Switch(HotkeyAction::Pacing), "Frame pacing", None, th().pacing_widget()),
        row(Command::Settings, "Settings", Some(include_str!("../../assets/icons/sliders-horizontal.svg")), th().accent),
        row(Command::Quit, "Quit", Some(include_str!("../../assets/icons/x.svg")), th().red),
    ]
}

/// How many of the last rows are buttons side by side, under the line.
const FOOT: usize = 2;

/// Where the row at `i` of `count` is.
fn row_rect(i: usize, count: usize) -> D2D_RECT_F {
    let list = count - FOOT;
    let (left, right) = (PAD, WIDTH - PAD);
    if i < list {
        let top = PAD + i as f32 * (ROW + BETWEEN);
        return rect(left, top, right, top + ROW);
    }
    let top = PAD + list as f32 * (ROW + BETWEEN) - BETWEEN + LINE;
    let wide = (right - left - (FOOT - 1) as f32 * BETWEEN) / FOOT as f32;
    let left = left + (i - list) as f32 * (wide + BETWEEN);
    rect(left, top, left + wide, top + ROW)
}

fn row_at((x, y): (f32, f32), count: usize) -> Option<usize> {
    (0..count).find(|&i| {
        let r = row_rect(i, count);
        (r.left..r.right).contains(&x) && (r.top..r.bottom).contains(&y)
    })
}

fn menu_size(count: usize) -> (f32, f32) {
    (WIDTH, row_rect(count - 1, count).bottom + PAD)
}

/// Where a menu of `size` goes for a click at `at`: above it, in the middle, all of it in the screen's free part `work`.
fn menu_place(at: (i32, i32), size: (i32, i32), work: (i32, i32, i32, i32), margin: i32) -> (i32, i32) {
    let fit = |v: i32, low: i32, high: i32| v.min(high).max(low);
    (
        fit(at.0 - size.0 / 2, work.0 + margin, work.2 - size.0 - margin),
        fit(at.1 - size.1, work.1 + margin, work.3 - size.1 - margin),
    )
}

/// What happened to the menu's window since the last pass.
#[derive(Clone, Copy)]
enum Event {
    Click,
    Key(u16),
    /// Another window came to the front.
    Left,
}

/// What a key does.
enum Pressed {
    Close,
    Choose(usize),
    Other,
}

thread_local! {
    static EVENTS: RefCell<Vec<Event>> = const { RefCell::new(Vec::new()) };
}

unsafe extern "system" fn menu_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let event = match msg {
        WM_LBUTTONUP | WM_RBUTTONUP => Event::Click,
        WM_KEYDOWN => Event::Key(wparam.0 as u16),
        WM_ACTIVATE if wparam.0 & 0xFFFF == WA_INACTIVE as usize => Event::Left,
        _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
    };
    EVENTS.with_borrow_mut(|e| e.push(event));
    // Its coming to the front goes to Windows above, which then gives it the keys.
    LRESULT(0)
}

/// The open menu.
pub struct TrayMenu {
    hwnd: HWND,
    gfx: Gfx,
    font: IDWriteTextFormat,
    scale: f32,
    size: (f32, f32),
    rows: Vec<Row>,
    /// The row under the pointer or picked with the keys, and where the pointer was last.
    on: Option<usize>,
    pointer: (i32, i32),
    opened: Instant,
    drawn: Option<Instant>,
}

impl Drop for TrayMenu {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

impl TrayMenu {
    /// Opens it at the pointer.
    pub unsafe fn open(shared: &Shared, cfg: &Config) -> Result<TrayMenu> {
        use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint};
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
        let instance = GetModuleHandleW(None)?;
        // Again for every menu after the first: that does nothing.
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(menu_proc), hInstance: instance.into(), lpszClassName: CLASS, hCursor: LoadCursorW(None, IDC_ARROW)?, ..Default::default() });
        let mut at = POINT::default();
        GetCursorPos(&mut at)?;
        let monitor = MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        GetMonitorInfoW(monitor, &mut info).ok()?;
        let (mut dpi, mut dpi_y) = (96, 96);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
        let scale = dpi as f32 / 96.0;

        let rows = rows(cfg);
        let size = menu_size(rows.len());
        let (pw, ph) = ((size.0 * scale).round() as i32, (size.1 * scale).round() as i32);
        let RECT { left, top, right, bottom } = info.rcWork;
        let (x, y) = menu_place((at.x, at.y), (pw, ph), (left, top, right, bottom), (8.0 * scale).round() as i32);
        let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOREDIRECTIONBITMAP, CLASS, w!("Kasumi menu"), WS_POPUP, x, y, pw, ph, None, None, Some(instance.into()), None)?;
        let gfx = match create_graphics(shared, hwnd, pw as u32, ph as u32, scale) {
            Ok(gfx) => gfx,
            Err(e) => {
                let _ = DestroyWindow(hwnd);
                return Err(e);
            }
        };
        let mut menu = TrayMenu { hwnd, gfx, font: shared.menu_font()?, scale, size, rows, on: None, pointer: (at.x, at.y), opened: Instant::now(), drawn: None };
        // Clicks elsewhere from before it opened are not its own.
        GetAsyncKeyState(VK_LBUTTON.0 as i32);
        GetAsyncKeyState(VK_RBUTTON.0 as i32);
        menu.draw()?;
        let _ = ShowWindow(hwnd, SW_SHOW);
        // In front, for the keys, and so that a click elsewhere closes it.
        let _ = SetForegroundWindow(hwnd);
        EVENTS.with_borrow_mut(Vec::clear);
        Ok(menu)
    }

    /// One pass of the overlay's loop. Returns whether it stays open, and what was chosen.
    pub unsafe fn step(&mut self, cfg: &Config) -> (bool, Option<Command>) {
        // A click here, a hotkey or the settings window may have flipped them.
        for row in &mut self.rows {
            row.on = switched(row.command, cfg);
        }
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        let mut window = RECT::default();
        let _ = GetWindowRect(self.hwnd, &mut window);
        let inside = at.x >= window.left && at.x < window.right && at.y >= window.top && at.y < window.bottom;
        let under = row_at(((at.x - window.left) as f32 / self.scale, (at.y - window.top) as f32 / self.scale), self.rows.len());
        // The keys' choice stays until the pointer moves.
        if (at.x, at.y) != self.pointer {
            self.pointer = (at.x, at.y);
            self.on = under;
        }
        for event in EVENTS.with_borrow_mut(std::mem::take) {
            match event {
                Event::Click => {
                    if let Some(i) = under {
                        return self.choose(i);
                    }
                }
                Event::Key(key) => match self.key(key) {
                    Pressed::Close => return (false, None),
                    Pressed::Choose(i) => return self.choose(i),
                    Pressed::Other => continue,
                },
                Event::Left => return (false, None),
            }
        }
        // Windows may not let it come to the front; then it hears nothing of a click elsewhere.
        let clicked = [VK_LBUTTON, VK_RBUTTON].map(|b| GetAsyncKeyState(b.0 as i32) as u16 & 0x8001 != 0);
        if !inside && clicked != [false; 2] {
            return (false, None);
        }
        (self.draw().is_ok(), None)
    }

    /// Whether the menu stays open after the row at `i` is chosen, and what that does. Several widgets can be switched in
    /// one go.
    fn choose(&self, i: usize) -> (bool, Option<Command>) {
        let row = &self.rows[i];
        (row.on.is_some(), Some(row.command))
    }

    fn key(&mut self, key: u16) -> Pressed {
        let count = self.rows.len();
        if key == VK_ESCAPE.0 {
            return Pressed::Close;
        }
        if key == VK_RETURN.0 || key == VK_SPACE.0 {
            return self.on.map_or(Pressed::Other, Pressed::Choose);
        }
        if key == VK_DOWN.0 || key == VK_RIGHT.0 {
            self.on = Some(self.on.map_or(0, |i| (i + 1) % count));
        } else if key == VK_UP.0 || key == VK_LEFT.0 {
            self.on = Some(self.on.map_or(count - 1, |i| (i + count - 1) % count));
        }
        Pressed::Other
    }

    /// Draws it, if anything on it has changed or still moves.
    unsafe fn draw(&mut self) -> Result<()> {
        let now = Instant::now();
        let dt = self.drawn.map_or(0.0, |t| now.duration_since(t).as_secs_f32());
        let towards = |v: f32, target: f32, time: Duration| {
            let step = dt / time.as_secs_f32();
            if target > v { (v + step).min(target) } else { (v - step).max(target) }
        };
        let mut moving = self.drawn.is_none_or(|t| t.duration_since(self.opened) < FADE);
        for (i, row) in self.rows.iter_mut().enumerate() {
            let lit = if self.on == Some(i) { 1.0 } else { 0.0 };
            let turned = if row.on == Some(true) { 1.0 } else { 0.0 };
            moving |= (row.lit, row.turned) != (lit, turned);
            row.lit = towards(row.lit, lit, FADE);
            row.turned = towards(row.turned, turned, FLIP);
        }
        self.drawn = Some(now);
        if !moving {
            return Ok(());
        }
        let seen = (now.duration_since(self.opened).as_secs_f32() / FADE.as_secs_f32()).min(1.0);
        paint(&self.gfx, &self.font, &self.rows, self.size, 1.0 - (1.0 - seen).powi(3))?;
        self.gfx.swapchain.Present(0, DXGI_PRESENT(0)).ok()
    }
}

unsafe fn paint(gfx: &Gfx, font: &IDWriteTextFormat, rows: &[Row], (w, h): (f32, f32), seen: f32) -> Result<()> {
    let p = Painter::new(gfx, 1.0);
    gfx.dc.BeginDraw();
    gfx.dc.Clear(Some(&rgb(0, 0.0)));
    p.moved(1.0, (0.0, 6.0 * (1.0 - seen)), seen, || {
        p.rounded(rect(0.0, 0.0, w, h), RADIUS, th().bg, 1.0)?;
        // It opens over the taskbar and other dark windows: a line tells it apart.
        p.edge(rect(0.0, 0.0, w, h), RADIUS, th().line, 1.0)?;
        for (i, row) in rows.iter().enumerate() {
            let r = row_rect(i, rows.len());
            let cy = (r.top + r.bottom) / 2.0;
            if i + FOOT >= rows.len() {
                if i + FOOT == rows.len() {
                    let y = (r.top - LINE / 2.0).floor();
                    p.rounded(rect(PAD + ENDS, y, w - PAD - ENDS, y + 1.0), 0.0, th().line, 1.0)?;
                }
                if row.lit > 0.0 {
                    p.rounded(r, RADIUS - 3.0, th().surface, row.lit)?;
                }
                // The icon and the name together in the middle.
                let x = ((r.left + r.right - ICON - 7.0 - p.width(row.name, font)?) / 2.0).round();
                icon(&p, row.icon.unwrap_or_default(), row.color, ICON, x, cy - ICON / 2.0)?;
                p.crisp(row.name, font, x + ICON + 7.0, p.baseline(font, cy)?, th().text)?;
                continue;
            }
            // Dark while off, in its colour while on, each a little brighter under the pointer.
            let on = row.turned * row.turned * (3.0 - 2.0 * row.turned);
            let (off_bg, on_bg) = (mix_rgb(th().bg_deep, th().surface, row.lit), mix_rgb(th().bg, row.color, 0.14 + 0.08 * row.lit));
            p.rounded(r, RADIUS - 3.0, mix_rgb(off_bg, on_bg, on), 1.0)?;
            let x = r.left + ENDS;
            if let Some(svg) = row.icon {
                icon(&p, svg, mix_rgb(th().muted, row.color, on), ICON, x, cy - ICON / 2.0)?;
                let (track, top) = (r.right - ENDS - SWITCH.0, cy - SWITCH.1 / 2.0);
                p.rounded(rect(track, top, track + SWITCH.0, top + SWITCH.1), SWITCH.1 / 2.0, mix_rgb(th().divider, row.color, on), 1.0)?;
                let x = track + INSET + on * (SWITCH.0 - KNOB - 2.0 * INSET);
                p.rounded(rect(x, top + INSET, x + KNOB, top + INSET + KNOB), KNOB / 2.0, mix_rgb(th().muted, th().bg_deep, on), 1.0)?;
            } else {
                let tick = rect(x, cy - TICK.0 / 2.0, x + TICK.0, cy + TICK.0 / 2.0);
                p.edge(tick, 4.0, th().faint, 1.0 - on)?;
                if on > 0.0 {
                    p.rounded(tick, 4.0, row.color, on)?;
                    let inset = (TICK.0 - TICK.1) / 2.0;
                    p.moved(1.0, (0.0, 0.0), on, || icon(&p, include_str!("../../assets/icons/check.svg"), th().bg_deep, TICK.1, tick.left + inset, tick.top + inset))?;
                }
            }
            p.crisp(row.name, font, r.left + NAME_X, p.baseline(font, cy)?, mix_rgb(th().muted, th().text, on))?;
        }
        Ok(())
    })?;
    gfx.dc.EndDraw(None, None)
}

/// Draws one of the settings window's outline icons, in `color` and `size`, with its top-left at `(x, y)`.
unsafe fn icon(p: &Painter, svg: &str, color: u32, size: f32, x: f32, y: f32) -> Result<()> {
    // They are drawn on a square of 24.
    const DRAWN: f32 = 24.0;
    let svg = svg.replace("currentColor", &format!("#{color:06x}"));
    let stream = windows::Win32::UI::Shell::SHCreateMemStream(Some(svg.as_bytes())).ok_or_else(windows::core::Error::from_thread)?;
    let dc: ID2D1DeviceContext5 = p.gfx.dc.cast()?;
    let image = dc.CreateSvgDocument(&stream, D2D_SIZE_F { width: DRAWN, height: DRAWN })?;
    p.moved(size / DRAWN, (x, y), 1.0, || {
        dc.DrawSvgDocument(&image);
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<Row> {
        rows(&Config::default())
    }

    #[test]
    fn it_opens_over_the_click_and_inside_the_screen() {
        let work = (0, 0, 1920, 1040);
        assert_eq!(menu_place((1000, 900), (200, 160), work, 8), (900, 740));
        // On the taskbar, near the corner.
        assert_eq!(menu_place((1890, 1060), (200, 160), work, 8), (1712, 872));
        // A taskbar at the top, or on a screen to the left.
        assert_eq!(menu_place((-1900, 10), (200, 160), (-1920, 40, 0, 1080), 8), (-1912, 48));
    }

    #[test]
    fn every_row_can_be_pointed_at_and_what_is_between_is_none() {
        let n = sample().len();
        for i in 0..n {
            let r = row_rect(i, n);
            assert_eq!(row_at(((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0), n), Some(i));
        }
        let (settings, quit) = (row_rect(n - 2, n), row_rect(n - 1, n));
        assert_eq!(settings.top, quit.top, "side by side");
        assert_eq!(row_at((settings.left + 5.0, settings.top - LINE / 2.0), n), None);
        assert_eq!(row_at((settings.right + BETWEEN / 2.0, settings.top + 5.0), n), None);
    }

    #[test]
    fn what_can_be_switched_stays_open_and_no_two_share_a_colour() {
        let rows = sample();
        let switches: Vec<&Row> = rows.iter().filter(|r| r.on.is_some()).collect();
        assert_eq!(switches.len(), 4);
        for (i, a) in switches.iter().enumerate() {
            assert!(switches[..i].iter().all(|b| b.color != a.color && b.command != a.command), "{}", a.name);
        }
        let off = Config { enabled: false, ..Config::default() };
        assert_eq!(switched(Command::Switch(HotkeyAction::Toggle), &off), Some(false));
    }

    #[test]
    fn it_draws_in_every_state() {
        unsafe {
            let Ok(shared) = crate::overlay::gfx::create_shared() else { return };
            let mut rows = sample();
            let size = menu_size(rows.len());
            for (row, turned) in rows.iter_mut().zip([1.0, 1.0, 1.0, 0.0]) {
                row.turned = turned;
            }
            let gfx = crate::overlay::gfx::offscreen(size.0 as u32, size.1 as u32).unwrap();
            // Its own font: a format goes with any device.
            let font = shared.menu_font().unwrap();
            paint(&gfx, &font, &rows, size, 1.0).unwrap();
            (rows[1].turned, rows[4].lit) = (0.4, 1.0);
            paint(&gfx, &font, &rows, size, 0.5).unwrap();
        }
    }
}
