//! The preview's window. It is a window of its own beside the settings window, and the two behave as one piece: it moves,
//! hides and comes to the front with the settings window.
//!
//! The window is see-through and as big as the preview can get. The preview is drawn in it, at whatever size it
//! is: dragging its corner is only drawing. When its window itself was resized for that, Windows showed black where nothing
//! was drawn yet. To hide, the window moves towards the settings window and fades: Windows does both without a new picture.

use super::*;
use std::cell::{Cell, RefCell};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;

/// The gap between the two windows, and the room around the preview's screen.
const GAP: f32 = 8.0;
pub(super) const PAD: f32 = 12.0;

/// The room around it for its shadow.
const MARGIN: f32 = 16.0;

/// The least width it can be dragged to, and how much of its outer corner takes the drag.
const LEAST: f32 = 420.0;
const CORNER: f32 = 22.0;

/// How long the preview takes to vanish or appear, and how far it moves meanwhile: a part of its width, but at most this much
/// (96-dpi units), so it stays behind the settings window.
const VANISH: Duration = Duration::from_millis(200);
const WAY: (f32, f32) = (0.25, 300.0);

/// How long the preview button's icon takes to turn: a little longer than the preview itself, so it is seen.
const TURN: Duration = Duration::from_millis(280);

/// The most the time moves on between two steps of that: after a hitch it goes on from where it was instead of jumping.
const STEP: Duration = Duration::from_millis(16);

/// The preview window's title: it is how it is found (see `find`), and shows nowhere.
const TITLE: &str = "Kasumi preview";

/// How tall the preview is at a width: its screen is 16:9.
pub(super) fn height_for(w: f32, pad: f32) -> f32 {
    2.0 * pad + (w - 2.0 * pad) * 9.0 / 16.0
}

/// How wide it is at a height.
pub(super) fn width_for(h: f32, pad: f32) -> f32 {
    2.0 * pad + (h - 2.0 * pad) * 16.0 / 9.0
}

/// The side of the settings window the preview is on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Side {
    #[default]
    Right,
    Left,
}

/// Where the preview goes and how wide it is there: it stays on `now`'s side while it fits there, else it takes the other
/// if it fits there, else the one with more room, as wide as that is. A little more room is not
/// worth changing sides for, or it would jump back and forth in the middle. `room` is what is free on the left and the right.
fn pick(now: Side, (left, right): (i32, i32), want: i32, least: i32) -> (Side, i32) {
    let on = |side: Side| if side == Side::Right { right } else { left };
    let other = if now == Side::Right { Side::Left } else { Side::Right };
    let side = if on(now) >= want {
        now
    } else if on(other) >= want {
        other
    } else if on(other) > on(now) + least / 5 {
        other
    } else {
        now
    };
    (side, want.min(on(side)).max(least))
}

/// The preview's place, and its width in physical pixels.
#[derive(Clone, Copy)]
pub(super) struct Dock {
    pub(super) side: Side,
    pub(super) width: i32,
    open: bool,
    /// How far it is on its way into the settings window, and how clearly it is seen.
    gone: f32,
    seen: f32,
    /// It is where it belongs: only there do clicks beside it go to what is behind its window.
    still: bool,
}

/// Where the preview button's icon is on its way: how far open (0 to 1), and how far on the left side.
#[derive(Clone, Copy)]
pub(super) struct PanelTurn {
    from: (f32, f32),
    to: (f32, f32),
    began: Option<std::time::Instant>,
}

impl PanelTurn {
    pub(super) fn new(open: bool) -> Self {
        let at = (open as u8 as f32, 0.0);
        Self { from: at, to: at, began: None }
    }

    pub(super) fn moving(&self) -> bool {
        // One draw past its end, so it settles there.
        self.began.is_some_and(|b| b.elapsed() < TURN + Duration::from_millis(40))
    }

    pub(super) fn now(&self) -> (f32, f32) {
        let t = self.began.map_or(1.0, |b| (b.elapsed().as_secs_f32() / TURN.as_secs_f32()).min(1.0));
        let part = 1.0 - (1.0 - t).powi(3);
        (self.from.0 + (self.to.0 - self.from.0) * part, self.from.1 + (self.to.1 - self.from.1) * part)
    }

    /// Goes on to there from wherever it is.
    pub(super) fn towards(self, open: bool, side: Side) -> Self {
        let to = (open as u8 as f32, (side == Side::Left) as u8 as f32);
        if to == self.to { self } else { Self { from: self.now(), to, began: Some(std::time::Instant::now()) } }
    }
}

/// Has Windows draw the line around the settings window in the theme's colour, the same as the preview's.
pub(super) fn edge() {
    use windows::Win32::Graphics::Dwm::{DWMWA_BORDER_COLOR, DwmSetWindowAttribute};
    thread_local!(static DRAWN: Cell<Option<u32>> = const { Cell::new(None) });
    let color = th().divider;
    let Some(main) = settings_hwnd().filter(|_| DRAWN.get() != Some(color)) else { return };
    DRAWN.set(Some(color));
    // Windows has red in the lowest byte.
    let bgr = color.swap_bytes() >> 8;
    unsafe {
        let _ = DwmSetWindowAttribute(main, DWMWA_BORDER_COLOR, (&raw const bgr).cast(), 4);
    }
}

/// How far the preview is on its way into the settings window (0 to 1), and how clearly it is seen, after part `t` of the time
/// it takes to vanish there. It moves off at once and is gone before it gets far.
fn vanishing(t: f32) -> (f32, f32) {
    let t = t.clamp(0.0, 1.0);
    (1.0 - (1.0 - t) * (1.0 - t), 1.0 - t)
}

// Only the thread of the windows touches these: their messages come in the middle of a call that moves them.
thread_local! {
    static DOCK: Cell<Dock> = const { Cell::new(Dock { side: Side::Right, width: 0, open: false, still: true, gone: 0.0, seen: 1.0 }) };
    /// Called when the settings window is in another place.
    static TELL: RefCell<Option<std::rc::Rc<dyn Fn()>>> = const { RefCell::new(None) };
    /// Whether the user is dragging the settings window, and where its left edge was last.
    static DRAGGED: Cell<bool> = const { Cell::new(false) };
    static LEFT: Cell<i32> = const { Cell::new(i32::MIN) };
    /// The part of its window the preview takes clicks in: all of it while it is on its way.
    static SHAPE: Cell<Option<[i32; 4]>> = const { Cell::new(None) };
    static WINDOW: Cell<isize> = const { Cell::new(0) };
}

pub(super) fn dock() -> Dock {
    DOCK.get()
}

fn set(change: impl FnOnce(&mut Dock)) {
    let mut d = DOCK.get();
    change(&mut d);
    DOCK.set(d);
}

fn tell_moved() {
    if let Some(tell) = TELL.with_borrow(|t| t.clone()) {
        tell();
    }
}

/// The preview's window, once it is made.
fn preview_hwnd() -> Option<HWND> {
    if WINDOW.get() == 0 {
        WINDOW.set(find(TITLE).map_or(0, |h| h.0 as isize));
    }
    (WINDOW.get() != 0).then(|| HWND(WINDOW.get() as *mut _))
}

fn scale_of(hwnd: HWND) -> f32 {
    unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd) }.max(96) as f32 / 96.0
}

/// What the window shows, on the screen: the window's own rectangle has invisible borders around that.
fn inside(hwnd: HWND) -> Option<RECT> {
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    let (mut size, mut at) = (RECT::default(), POINT::default());
    unsafe {
        GetClientRect(hwnd, &mut size).ok()?;
        ClientToScreen(hwnd, &mut at).as_bool().then_some(RECT { left: at.x, top: at.y, right: at.x + size.right, bottom: at.y + size.bottom })
    }
}

/// The room for the preview left and right of the settings window on its screen, and the most its height allows.
fn room() -> Option<((i32, i32), i32)> {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
    let main = settings_hwnd()?;
    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe { GetMonitorInfoW(MonitorFromWindow(main, MONITOR_DEFAULTTONEAREST), &mut info) }.ok().ok()?;
    let (at, scale) = (inside(main)?, scale_of(main));
    let gaps = (2.0 * GAP * scale).round() as i32;
    let most = width_for((at.bottom - at.top) as f32, PAD * scale) as i32;
    Some(((at.left - info.rcWork.left - gaps, info.rcWork.right - at.right - gaps), most))
}

/// Where a preview `width` wide (96-dpi units) belongs, seen from `side`, and how wide it can be there.
fn best(side: Side, width: f32) -> Option<(Side, i32)> {
    let scale = scale_of(settings_hwnd()?);
    let (room, most) = room()?;
    Some(pick(side, room, ((width * scale).round() as i32).min(most), (LEAST * scale) as i32))
}

/// Puts the preview beside the settings window and right under it in the order of windows, or hides it when that one is
/// not there to be beside.
fn place() {
    let (Some(main), Some(preview)) = (settings_hwnd(), preview_hwnd()) else { return };
    let d = DOCK.get();
    unsafe {
        let seen = IsWindowVisible(preview).as_bool();
        if !d.open || !IsWindowVisible(main).as_bool() || IsIconic(main).as_bool() {
            if seen {
                let _ = ShowWindow(preview, SW_HIDE);
            }
            return;
        }
        let Some(at) = inside(main) else { return };
        let scale = scale_of(main);
        let px = |v: f32| (v * scale).round() as i32;
        let (gap, margin, tall) = (px(GAP), px(MARGIN), at.bottom - at.top);
        let (w, h) = (width_for(tall as f32, PAD * scale) as i32 + gap + margin, tall + 2 * margin);
        let right = d.side == Side::Right;
        // Its window is under the settings one, which hides what gets there.
        let way = ((d.width as f32 * WAY.0).min(WAY.1 * scale) * d.gone).round() as i32;
        let x = if right { at.right - way } else { at.left - w + way };
        let _ = SetLayeredWindowAttributes(preview, windows::Win32::Foundation::COLORREF(0), (d.seen * 255.0).round() as u8, LWA_ALPHA);
        let show = if seen { SET_WINDOW_POS_FLAGS(0) } else { SWP_SHOWWINDOW };
        let _ = SetWindowPos(preview, Some(main), x, at.top - margin, w, h, SWP_NOACTIVATE | show);
        let shape = d.still.then(|| {
            let (reach, down) = (gap + d.width + margin, 2 * margin + height_for(d.width as f32, PAD * scale).round() as i32);
            if right { [0, 0, reach, down] } else { [w - reach, 0, w, down] }
        });
        if SHAPE.replace(shape) != shape {
            use windows::Win32::Graphics::Gdi::{CreateRectRgn, SetWindowRgn};
            SetWindowRgn(preview, shape.map(|[l, t, r, b]| CreateRectRgn(l, t, r, b)), true);
        }
    }
}

/// Has Windows move the preview together with the settings window, which is about to go where `pos` says: in one call, so
/// they are not seen apart. One after the other they were, for a moment of many moves.
pub(super) fn move_both(main: HWND, pos: &mut WINDOWPOS) {
    thread_local!(static BUSY: Cell<bool> = const { Cell::new(false) });
    // Windows' own flag for a window being minimised, maximised or restored.
    const STATE: SET_WINDOW_POS_FLAGS = SET_WINDOW_POS_FLAGS(0x8000);
    let other = SWP_NOMOVE | SWP_SHOWWINDOW | SWP_HIDEWINDOW | STATE;
    let Some(preview) = preview_hwnd().filter(|_| DOCK.get().open && !BUSY.get() && (pos.flags & other).0 == 0) else { return };
    let (mut at, mut beside) = (RECT::default(), RECT::default());
    let step = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
    unsafe {
        if IsIconic(main).as_bool() || !IsWindowVisible(preview).as_bool() || GetWindowRect(main, &mut at).is_err() || GetWindowRect(preview, &mut beside).is_err() {
            return;
        }
        let (dx, dy) = (pos.x - at.left, pos.y - at.top);
        if (dx, dy) == (0, 0) {
            return;
        }
        BUSY.set(true);
        let moved = BeginDeferWindowPos(2)
            .and_then(|all| DeferWindowPos(all, main, None, pos.x, pos.y, 0, 0, step))
            .and_then(|all| DeferWindowPos(all, preview, None, beside.left + dx, beside.top + dy, 0, 0, step))
            .and_then(|all| EndDeferWindowPos(all));
        BUSY.set(false);
        if moved.is_ok() {
            pos.flags |= SWP_NOMOVE;
        }
    }
}

/// Has the preview out, `width` wide, as soon as the settings window shows.
pub(super) fn start_open(width: f32) {
    if let Some((side, full)) = best(Side::Right, width) {
        set(|d| *d = Dock { side, width: full, open: true, still: true, gone: 0.0, seen: 1.0 });
    }
}

/// The preview's corner being dragged: how far the pointer is from it, and the widest it may get (96-dpi units).
#[derive(Clone, Copy)]
pub(super) struct Pull {
    off: (f32, f32),
    most: f32,
}

/// Calls `step` with each refresh of the screen, with how much of `VANISH` has passed (up to 1).
async fn over_time(cx: &mut gpui::AsyncWindowContext, mut step: impl FnMut(f32, &mut gpui::AsyncWindowContext)) {
    let (mut last, mut past) = (std::time::Instant::now(), Duration::ZERO);
    while past < VANISH {
        let refresh = async {
            // Returns as the screen shows its next picture.
            if unsafe { windows::Win32::Graphics::Dwm::DwmFlush() }.is_err() {
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        cx.background_executor().spawn(refresh).await;
        past += last.elapsed().min(STEP);
        last = std::time::Instant::now();
        step((past.as_secs_f32() / VANISH.as_secs_f32()).min(1.0), cx);
    }
}

/// Brings the preview to another width.
async fn stretch(to: i32, this: &gpui::WeakEntity<Settings>, cx: &mut gpui::AsyncWindowContext) {
    let from = DOCK.get().width;
    set(|d| d.still = false);
    place();
    over_time(cx, |t, cx| {
        let part = 1.0 - (1.0 - t) * (1.0 - t);
        set(|d| d.width = from + ((to - from) as f32 * part).round() as i32);
        let _ = this.update(cx, |_: &mut Settings, cx| cx.notify());
    })
    .await;
    set(|d| d.still = true);
    place();
}

/// Has the preview vanish into the settings window or come out of it, and waits until it has. Windows moves and fades its
/// window: nothing is drawn again for that.
async fn slide(out: bool, cx: &mut gpui::AsyncWindowContext) {
    let step = |t: f32| {
        let (gone, seen) = vanishing(if out { 1.0 - t } else { t });
        set(|d| (d.open, d.gone, d.seen) = (true, gone, seen));
        place();
    };
    step(0.0);
    if out {
        // Time to be drawn before it is seen.
        cx.background_executor().timer(Duration::from_millis(20)).await;
    }
    over_time(cx, |t, _| step(t)).await;
    if !out {
        set(|d| d.open = false);
        place();
    }
}

/// The settings window's part of it: called for each of its messages, before GPUI handles them.
pub(super) fn follow(msg: u32) {
    match msg {
        WM_WINDOWPOSCHANGED => {
            place();
            let left = settings_hwnd().and_then(inside).map_or(0, |r| r.left);
            if LEFT.replace(left) != left {
                tell_moved();
            }
        }
        WM_ENTERSIZEMOVE => DRAGGED.set(true),
        WM_EXITSIZEMOVE => {
            DRAGGED.set(false);
            tell_moved();
        }
        _ => {}
    }
}

/// The preview window's rules, on top of GPUI's own handling: it is never the active window, and all of it is the preview's to
/// handle.
unsafe extern "system" fn rules(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM, _id: usize, _data: usize) -> LRESULT {
    use windows::Win32::UI::Shell::DefSubclassProc;
    let pass = || unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
    match msg {
        // A click on it is one on the settings window, which has the keyboard.
        WM_MOUSEACTIVATE => {
            if let Some(main) = settings_hwnd() {
                unsafe {
                    let _ = SetForegroundWindow(main);
                }
            }
            LRESULT(MA_NOACTIVATE as isize)
        }
        WM_NCHITTEST => LRESULT(HTCLIENT as isize),
        WM_SYSCOMMAND if matches!((wparam.0 & 0xfff0) as u32, SC_MAXIMIZE | SC_MINIMIZE) => LRESULT(0),
        // GPUI takes the size Windows suggests for the new screen; the settings window's place decides it.
        WM_DPICHANGED => {
            let result = pass();
            place();
            result
        }
        _ => pass(),
    }
}

/// The preview's window, drawn from the same settings as the settings window.
struct Preview {
    settings: gpui::Entity<Settings>,
    _changes: Subscription,
}

impl Render for Preview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let (stage, moving) = self.settings.update(cx, |s, cx| (s.preview(viewport, window.scale_factor(), cx), s.preview_moving()));
        if moving {
            window.request_animation_frame();
        }
        stage
    }
}

/// Makes the preview's window, hidden.
pub(super) fn open_preview(settings: gpui::Entity<Settings>, cx: &mut App) {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(0.0), px(0.0)), size(px(712.0), px(411.0))))),
        show: false,
        focus: false,
        is_movable: false,
        is_resizable: false,
        // It is never the active window, and those are otherwise drawn at most 30 times a second.
        inactive_frame_interval: None,
        window_background: gpui::WindowBackgroundAppearance::Transparent,
        titlebar: Some(TitlebarOptions { title: Some(TITLE.into()), appears_transparent: true, ..Default::default() }),
        ..Default::default()
    };
    cx.open_window(options, |_, cx| preview_view(settings, cx)).detach_and_log_err(cx);
}

fn preview_view(settings: gpui::Entity<Settings>, cx: &mut App) -> gpui::Entity<Preview> {
    cx.new(|cx| Preview { _changes: cx.observe(&settings, |_, _, cx| cx.notify()), settings })
}

/// Sets the preview's window up: nothing of a window is seen of it, it has no button in the taskbar and no place in Alt+Tab.
fn dress(preview: HWND) {
    use windows::Win32::UI::Shell::SetWindowSubclass;
    unsafe {
        let ex = GetWindowLongPtrW(preview, GWL_EXSTYLE) & !(WS_EX_APPWINDOW.0 as isize);
        SetWindowLongPtrW(preview, GWL_EXSTYLE, ex | (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED).0 as isize);
        // Without a frame Windows draws no edge, shadow or round corners around it.
        SetWindowLongPtrW(preview, GWL_STYLE, WS_POPUP.0 as isize);
        let _ = SetWindowSubclass(preview, Some(rules), 1, 0);
        let _ = SetWindowPos(preview, None, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

impl Settings {
    /// Hooks the two windows together, once both are there.
    pub(super) fn hook_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(preview) = preview_hwnd().filter(|_| !self.hooked) else { return };
        self.hooked = true;
        dress(preview);
        let (this, app) = (cx.weak_entity(), window.to_async(cx));
        // Later, outside of the message: the settings may be in use in the middle of one.
        let tell = move || {
            let this = this.clone();
            app.spawn(async move |cx| {
                let _ = this.update_in(cx, |s: &mut Settings, window, cx| s.settle_preview(window, cx));
            })
            .detach();
        };
        TELL.set(Some(std::rc::Rc::new(tell)));
    }

    /// Slides the preview in (compact: only the settings) or out.
    pub(super) fn set_compact(&mut self, compact: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.cfg.compact == compact || self.sliding {
            return;
        }
        self.cfg.compact = compact;
        self.save();
        if !compact && let Some((side, full)) = best(self.side, self.cfg.preview_w) {
            set(|d| *d = Dock { side, width: full, open: false, still: true, gone: 1.0, seen: 0.0 });
            self.side = side;
        }
        self.sliding = true;
        cx.notify();
        // The window calls run outside the update: the windows' messages come in the middle of them and need the app free.
        self._slide = Some(cx.spawn_in(window, async move |this, cx| {
            slide(!compact, cx).await;
            let _ = this.update_in(cx, |this: &mut Settings, window, cx| this.slid(window, cx));
        }));
    }

    fn slid(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sliding = false;
        // The window may have been moved meanwhile.
        self.settle_preview(window, cx);
        cx.notify();
    }

    /// Gives the preview the side and the width it has room for where the settings window is now. To change sides it slides
    /// in, and out again on the other.
    pub(super) fn settle_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sliding || self.pull.is_some() {
            return;
        }
        let want = self.cfg.preview_w;
        let Some((side, full)) = best(self.side, want) else { return };
        if self.cfg.compact {
            self.side = side;
            cx.notify();
            return;
        }
        let turns = side != self.side;
        // While the settings window is dragged the preview only changes sides: its size would never come to rest.
        if !turns && (DRAGGED.get() || full == DOCK.get().width) {
            return;
        }
        self.sliding = true;
        cx.notify();
        self._slide = Some(cx.spawn_in(window, async move |this, cx| {
            if turns {
                slide(false, cx).await;
                // The settings window may have gone on meanwhile.
                let (side, full) = best(side, want).unwrap_or((side, full));
                set(|d| (d.side, d.width) = (side, full));
                let _ = this.update(cx, |this: &mut Settings, cx| {
                    this.side = side;
                    cx.notify();
                });
                slide(true, cx).await;
            } else {
                stretch(full, &this, cx).await;
            }
            let _ = this.update_in(cx, |this: &mut Settings, window, cx| this.slid(window, cx));
        }));
    }

    /// How wide the preview is, in 96-dpi units of a window with that scale.
    fn preview_width(&self, scale: f32) -> f32 {
        match dock().width {
            0 => self.cfg.preview_w,
            w => w as f32 / scale,
        }
    }

    /// The preview in its window, however far out it is.
    fn preview(&mut self, viewport: gpui::Size<gpui::Pixels>, scale: f32, cx: &mut Context<Self>) -> Div {
        let (w, right) = (self.preview_width(scale), self.side == Side::Right);
        let h = height_for(w, PAD);
        let x = if right { GAP } else { viewport.width.as_f32() - GAP - w };
        self.stage_at = (x, MARGIN);
        let grip = div()
            .id("preview-corner")
            .debug_selector(|| "preview-corner".to_string())
            .absolute()
            .bottom_0()
            .size(px(CORNER))
            .flex()
            .items_end()
            .p(px(2.0))
            .child(icon(if right { "resize-right" } else { "resize-left" }, 11.0, th().muted))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this: &mut Settings, ev: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.pull_corner(ev.position, window, cx);
                }),
            );
        let grip = if right { grip.right_0().justify_end().cursor_nwse_resize() } else { grip.left_0().cursor_nesw_resize() };
        let card = div()
            .absolute()
            .left(px(x))
            .top(px(MARGIN))
            .w(px(w))
            .h(px(h))
            .rounded(px(RADIUS))
            .bg(rgb(th().bg))
            .shadow(vec![gpui::BoxShadow { color: gpui::black().opacity(0.35), offset: point(px(0.0), px(3.0)), blur_radius: px(10.0), spread_radius: px(0.0), inset: false }])
            .child(self.stage(w, h, cx).size_full())
            // The same line as around the settings window (see `edge`).
            .child(div().absolute().inset_0().rounded(px(RADIUS)).border_1().border_color(rgb(th().divider)))
            .child(grip);
        let pulling = self.pull.is_some();
        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .text_color(rgb(th().text))
            .text_size(px(13.0))
            .font_family(crate::fonts::INTER_FAMILY)
            .child(card)
            // Over everything while the corner is dragged, so the pointer keeps its look wherever it is.
            .when(pulling, |d| {
                let sheet = div().id("preview-pull").absolute().inset_0().occlude();
                let sheet = if right { sheet.cursor_nwse_resize() } else { sheet.cursor_nesw_resize() };
                // Wherever the pointer goes, outside the window too.
                let moved = cx.listener(|this: &mut Settings, ev: &MouseMoveEvent, window, cx| this.drag_corner(ev.position, window, cx));
                let dropped = cx.listener(|this: &mut Settings, _: &MouseUpEvent, window, cx| this.drop_corner(window, cx));
                let watch = canvas(
                    |_, _, _| (),
                    move |_, _, window, _| {
                        window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                            if phase == gpui::DispatchPhase::Capture {
                                moved(ev, window, cx);
                            }
                        });
                        window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
                            if phase == gpui::DispatchPhase::Capture {
                                dropped(ev, window, cx);
                            }
                        });
                    },
                );
                d.child(sheet.child(watch))
            })
    }

    /// Where the pointer has the preview's corner, as a width.
    fn corner(&self, x: f32, window: &Window) -> f32 {
        if self.side == Side::Right { x - GAP } else { window.viewport_size().width.as_f32() - GAP - x }
    }

    fn pull_corner(&mut self, at: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if self.sliding {
            return;
        }
        let scale = window.scale_factor();
        let most = room().map_or(f32::MAX, |((left, right), most)| most.min(if self.side == Side::Right { right } else { left }) as f32 / scale);
        let w = self.preview_width(scale);
        let off = (w - self.corner(at.x.as_f32(), window), height_for(w, PAD) - at.y.as_f32());
        self.pull = Some(Pull { off, most });
        self.reshape(false, window, cx);
    }

    fn drag_corner(&mut self, at: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Pull { off, most }) = self.pull else { return };
        // Whichever way it is pulled further.
        let w = (self.corner(at.x.as_f32(), window) + off.0).max(width_for(at.y.as_f32() + off.1, PAD));
        let w = w.min(most).max(LEAST);
        self.cfg.preview_w = w;
        set(|d| d.width = (w * window.scale_factor()).round() as i32);
        cx.notify();
    }

    fn drop_corner(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pull.take().is_some() {
            self.save();
            self.reshape(true, window, cx);
            cx.notify();
        }
    }

    /// Has the preview take clicks where it is (`still`), or in all of its window.
    fn reshape(&mut self, still: bool, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |_, _| {
            set(|d| d.still = still);
            place();
        })
        .detach();
    }

    /// Whether something in the preview is on its way somewhere, so it needs another draw.
    fn preview_moving(&self) -> bool {
        self.shape_turning() || self.shown.moving() || self.part_fades.iter().any(Fade::moving) || self.panel_slides.moving() || self.glides.iter().chain([&self.landing_glide]).flatten().any(Glide::moving)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// The preview in a window of its own, over `settings`.
    pub(crate) fn preview_window(settings: &gpui::Entity<Settings>, w: f32, cx: &mut gpui::TestAppContext) -> gpui::VisualTestContext {
        let settings = settings.clone();
        let window = cx.add_window(|_, cx| Preview { _changes: cx.observe(&settings, |_, _, cx| cx.notify()), settings });
        let cx = gpui::VisualTestContext::from_window(window.into(), cx);
        cx.simulate_resize(size(px(w + GAP + MARGIN), px(height_for(w, PAD) + 2.0 * MARGIN)));
        cx
    }

    #[test]
    fn the_preview_goes_where_it_fits() {
        // On a 1920 wide screen, with the settings at the left, the right and in the middle.
        assert_eq!(pick(Side::Right, (200, 1364), 712, 420), (Side::Right, 712));
        assert_eq!(pick(Side::Right, (1300, 264), 712, 420), (Side::Left, 712));
        assert_eq!(pick(Side::Left, (770, 770), 712, 420), (Side::Left, 712), "it stays while it fits");
        // Wider than either side: the roomier one, as wide as that is.
        assert_eq!(pick(Side::Left, (700, 850), 1200, 420), (Side::Right, 850));
        assert_eq!(pick(Side::Right, (200, 90), 712, 420), (Side::Left, 420), "never narrower than the least");
        // About the same room on both sides: no jumping back and forth.
        assert_eq!(pick(Side::Left, (770, 790), 1200, 420), (Side::Left, 770));
        assert_eq!(pick(Side::Right, (790, 770), 1200, 420), (Side::Right, 770));
    }

    #[test]
    fn it_vanishes_into_the_settings() {
        assert_eq!((vanishing(0.0), vanishing(1.0)), ((0.0, 1.0), (1.0, 0.0)));
        let way: Vec<_> = (0..=50).map(|i| vanishing(i as f32 / 50.0)).collect();
        assert!(way.windows(2).all(|w| w[1].0 > w[0].0 && w[1].1 < w[0].1), "{way:?}");
    }

    #[test]
    fn its_screen_stays_16_to_9() {
        for w in [420.0, 712.0, 1400.0] {
            assert!((width_for(height_for(w, PAD), PAD) - w).abs() < 0.01);
        }
        assert_eq!(height_for(664.0, PAD), 384.0);
    }
}
