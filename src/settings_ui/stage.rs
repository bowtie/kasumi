//! The preview stage: the mock screen the widgets are dragged around on.

use super::*;

/// The mock game screen on the stage stands for a monitor this many 96-dpi units across, so the
/// widgets keep their real size relative to the screen.
pub(super) const SCREEN: (f32, f32) = (1600.0, 900.0);

/// How long a widget takes to glide to another spot.
const GLIDE_MS: u64 = 260;

/// How near the screen's top or bottom edge a dragged Bar jumps onto it and becomes a Notch, and how far a Notch is
/// pulled away before it comes off (96-dpi units).
const MAGNET: (f32, f32) = (10.0, 26.0);

/// How near a spot a dragged widget jumps onto it, and how far it is pulled away before it comes loose (96-dpi units).
const SPOT_MAGNET: (f32, f32) = (45.0, 70.0);

/// A widget being dragged on the stage.
pub(super) struct Drag {
    pub(super) part: Part,
    /// Where the pointer holds it, as parts of its width and height: a Bar changes size as it becomes a Notch.
    hold: (f32, f32),
    /// The pointer now, in 96-dpi units on the mock screen.
    at: (f32, f32),
    /// Whether the stats panel, as a Bar, is attached to an edge: a Notch.
    attached: bool,
    /// Whether a spot holds it.
    pub(super) on_spot: bool,
    /// What the overlay was last told, before the widget is dropped.
    sent: Option<Config>,
}

impl Drag {
    /// The widget's top-left under the pointer, in units.
    fn origin(&self, cfg: &Config) -> (f32, f32) {
        let (w, h) = self.part.size(cfg);
        (self.at.0 - self.hold.0 * w, self.at.1 - self.hold.1 * h)
    }
}

/// Where the mock game screen sits, its left from the stage's and its top from the window's, its scale (window pixels
/// per 96-dpi unit), and its size in those units.
#[derive(Clone, Copy, Default)]
pub(super) struct ScreenRect {
    pub(super) left: f32,
    pub(super) top: f32,
    pub(super) k: f32,
    pub(super) w: f32,
    pub(super) h: f32,
}

impl ScreenRect {
    /// A point of the window in units on the screen. The stage is beside the settings column.
    fn units(self, at: gpui::Point<gpui::Pixels>) -> (f32, f32) {
        ((at.x.as_f32() - COMPACT_W - self.left) / self.k, (at.y.as_f32() - self.top) / self.k)
    }

    /// Top-left of `part` on the screen, in units.
    pub(super) fn origin(self, part: Part, cfg: &Config) -> (f32, f32) {
        let (w, h) = part.size(cfg);
        let (fx, fy) = part.spot(cfg);
        let work = (0, 0, self.w as i32, self.h as i32);
        let (x, y) = if part == Part::Panel {
            cfg.panel_position(work, w as i32, h as i32, 1.0)
        } else {
            crate::config::place(fx, fy, work, w as i32, h as i32, 1.0)
        };
        (x as f32, y as f32)
    }

    /// The middle of `part` on the screen, in units.
    fn middle(self, part: Part, cfg: &Config) -> (f32, f32) {
        let ((x, y), (w, h)) = (self.origin(part, cfg), part.size(cfg));
        (x + w / 2.0, y + h / 2.0)
    }

    /// The spot nearest to a widget whose top-left is at `origin` (units).
    fn nearest_spot(self, part: Part, cfg: &Config, origin: (f32, f32)) -> (f32, f32) {
        let (w, h) = part.size(cfg);
        let m = crate::config::PANEL_MARGIN;
        let travel = |screen: f32, size: f32| (screen - size - 2.0 * m).max(1.0);
        let snap = |f: f32| (f.clamp(0.0, 1.0) * 2.0).round() / 2.0;
        (snap((origin.0 - m) / travel(self.w, w)), snap((origin.1 - m) / travel(self.h, h)))
    }

    /// Whether two widgets cover each other.
    pub(super) fn overlap(self, a: Part, b: Part, cfg: &Config) -> bool {
        let ((ax, ay), (aw, ah)) = (self.origin(a, cfg), a.size(cfg));
        let ((bx, by), (bw, bh)) = (self.origin(b, cfg), b.size(cfg));
        ax < bx + bw && bx < ax + aw && ay < by + bh && by < ay + ah
    }

    /// Moves the widgets that show and that `moved` now covers out of its way: to the spot it came from (`old`) if they
    /// fit there, else to the nearest free one. Without a free one they stay.
    fn make_room(self, moved: Part, old: (f32, f32), cfg: &mut Config) {
        if !moved.shown(cfg) {
            return;
        }
        for other in Part::ALL {
            if other == moved || !other.shown(cfg) || !self.overlap(moved, other, cfg) {
                continue;
            }
            let from = self.middle(other, cfg);
            let mut spots: Vec<(f32, Config)> = SPOTS
                .iter()
                .map(|&spot| {
                    let mut there = cfg.clone();
                    other.set_spot(&mut there, spot);
                    let to = self.middle(other, &there);
                    (if spot == old { -1.0 } else { (to.0 - from.0).hypot(to.1 - from.1) }, there)
                })
                .collect();
            spots.sort_by(|a, b| a.0.total_cmp(&b.0));
            let free = |c: &Config| Part::ALL.into_iter().all(|p| p == other || !p.shown(c) || !self.overlap(p, other, c));
            if let Some((_, there)) = spots.into_iter().find(|(_, c)| free(c)) {
                *cfg = there;
            }
        }
    }
}

/// The nine spots a widget can be at.
const SPOTS: [(f32, f32); 9] = [(0.0, 0.0), (0.5, 0.0), (1.0, 0.0), (0.0, 0.5), (0.5, 0.5), (1.0, 0.5), (0.0, 1.0), (0.5, 1.0), (1.0, 1.0)];

/// Where a widget heads for: when this changes, it glides there; when only the place does (a figure less makes the Bar
/// narrower), it is simply there.
#[derive(Clone, Copy, PartialEq)]
struct Heading {
    style: PanelStyle,
    attached: bool,
    /// None while it follows the pointer.
    spot: Option<(f32, f32)>,
}

/// A widget's way from one place to the next, by its middle (units).
#[derive(Clone, Copy)]
pub(super) struct Glide {
    heading: Heading,
    /// How far from where it belongs it was when it set off, and when that was.
    off: (f32, f32),
    since: std::time::Instant,
    shown: (f32, f32),
}

impl Glide {
    /// Where the widget is now on its way to `to`. One seen for the first time, or in another shape, is there at once.
    fn step(slot: &mut Option<Glide>, heading: Heading, to: (f32, f32)) -> (f32, f32) {
        let now = std::time::Instant::now();
        let mut g = slot.filter(|g| g.heading.style == heading.style).unwrap_or(Glide { heading, off: (0.0, 0.0), since: now, shown: to });
        if g.heading != heading {
            g = Glide { heading, off: (g.shown.0 - to.0, g.shown.1 - to.1), since: now, ..g };
        }
        let left = 1.0 - smooth(now.duration_since(g.since).as_secs_f32() * 1000.0 / GLIDE_MS as f32);
        g.shown = (to.0 + g.off.0 * left, to.1 + g.off.1 * left);
        *slot = Some(g);
        g.shown
    }

    /// Whether it needs another draw: one past its end, so it settles in its place.
    pub(super) fn moving(&self) -> bool {
        self.off != (0.0, 0.0) && self.since.elapsed() < Duration::from_millis(GLIDE_MS + 40)
    }
}

/// The marks of the nine spots, a corner, a short line or a dot, with the one it will land on lit up.
fn spot_marks(screen: ScreenRect, landing: Option<(f32, f32)>) -> Vec<Div> {
    let m = crate::config::PANEL_MARGIN;
    SPOTS
        .iter()
        .map(|&(fx, fy)| {
            let (x, y) = (screen.left + (m + fx * (screen.w - 2.0 * m)) * screen.k, screen.top - TITLEBAR_H + (m + fy * (screen.h - 2.0 * m)) * screen.k);
            let color: gpui::Hsla = if landing == Some((fx, fy)) { rgb(th().accent).into() } else { rgb(th().muted).opacity(0.55).into() };
            let (across, down) = (fx == 0.5, fy == 0.5);
            let (w, h) = match (across, down) {
                (true, true) => (6.0, 6.0),
                (true, false) => (28.0, 3.0),
                (false, true) => (3.0, 28.0),
                (false, false) => (16.0, 16.0),
            };
            let mark = div().absolute().left(px(x - fx * w)).top(px(y - fy * h)).w(px(w)).h(px(h));
            if across || down {
                return mark.rounded(px(3.0)).bg(color);
            }
            let mark = mark.border_color(color);
            let mark = if fx == 0.0 { mark.border_l(px(3.0)) } else { mark.border_r(px(3.0)) };
            if fy == 0.0 { mark.border_t(px(3.0)) } else { mark.border_b(px(3.0)) }
        })
        .collect()
}

/// The screen's top and bottom edges, which a Bar can be attached to: `on` is the one it is on.
fn magnet_edges(screen: ScreenRect, on: Option<bool>) -> [Div; 2] {
    [false, true].map(|bottom| {
        let y = screen.top - TITLEBAR_H + if bottom { screen.h * screen.k - 3.0 } else { 0.0 };
        // Inside the screen's round corners.
        let edge = div().absolute().left(px(screen.left + 10.0)).w(px(screen.w * screen.k - 20.0)).top(px(y)).h(px(3.0)).rounded(px(1.5));
        edge.bg(rgb(th().accent).opacity(if on == Some(bottom) { 0.9 } else { 0.35 }))
    })
}

/// A faint dot grid for the stage background.
pub(super) fn dot_grid() -> gpui::AnyElement {
    canvas(
        |_, _, _| (),
        |bounds, _, window, _| {
            const STEP: f32 = 22.0;
            let color = rgb(th().line);
            let (ox, oy) = (bounds.origin.x.as_f32(), bounds.origin.y.as_f32());
            let (w, h) = (bounds.size.width.as_f32(), bounds.size.height.as_f32());
            let mut y = STEP / 2.0;
            while y < h {
                let mut x = STEP / 2.0;
                while x < w {
                    let dot = Bounds::new(point(px(ox + x), px(oy + y)), size(px(1.5), px(1.5)));
                    window.paint_quad(gpui::fill(dot, color));
                    x += STEP;
                }
                y += STEP;
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
    .into_any_element()
}

impl Settings {
    /// The stage: a mock game screen with every shown part at its spot, drawn with sample data. Drag a
    /// part to move it; it snaps to the nearest of the nine spots when dropped. A Bar dragged onto the top or bottom edge
    /// is a Notch there, and a Notch pulled off it a Bar.
    pub(super) fn stage(&mut self, stage_w: f32, stage_h: f32, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        // A 16:9 screen as large as fits under the top bar, centred in the rest.
        let avail_w = (stage_w - 2.0 * STAGE_MARGIN).max(100.0);
        let avail_h = (stage_h - STAGE_BAR_H - STAGE_MARGIN).max(100.0);
        let k = (avail_w / SCREEN.0).min(avail_h / SCREEN.1);
        let (sw, sh) = (SCREEN.0 * k, SCREEN.1 * k);
        // Stage coordinates; the stage starts under the title bar in the window.
        let (sl, st) = ((stage_w - sw) / 2.0, STAGE_BAR_H + (avail_h - sh) / 2.0);
        self.screen = ScreenRect { left: sl, top: TITLEBAR_H + st, k, w: SCREEN.0, h: SCREEN.1 };
        let screen = self.screen;
        // While a part is dragged, everything shows as it will be once it is dropped.
        let cfg = self.drag.as_ref().map_or_else(|| self.cfg.clone(), |d| self.landing(d));

        // The selected part last, so it is drawn on top.
        let mut order: Vec<Part> = Part::ALL.into_iter().filter(|&p| p != self.selected).collect();
        order.push(self.selected);
        let mut parts: Vec<gpui::AnyElement> = Vec::new();
        let slides = self.bar_slides.clone();
        let make_panel = |cfg: &Config| {
            with_preview_scale(k, || match cfg.style {
                PanelStyle::Card => preview_panel(cfg),
                PanelStyle::Bar => preview_bar(cfg, &slides),
            })
        };
        let make_preview = |part: Part| match part {
            Part::Panel => make_panel(&cfg).debug_selector(|| "preview-panel".to_string()),
            Part::Pacing => with_preview_scale(k, || preview_pacing(&cfg)),
            Part::Latency => with_preview_scale(k, || preview_latency(&cfg)),
        };
        // While the stats panel changes shape: where its background is on its way from the old one, with the old figures
        // fading out and the new ones in.
        let clock = self.shape_clock();
        let mut turning = (clock < 1.0 && self.drag.is_none()).then(|| {
            let old = Config { style: if cfg.style == PanelStyle::Card { PanelStyle::Bar } else { PanelStyle::Card }, ..cfg.clone() };
            let on_stage = |c: &Config| {
                let ((x, y), (w, h)) = (screen.origin(Part::Panel, c), c.panel_size());
                [screen.left + x * k, screen.top - TITLEBAR_H + y * k, w * k, h * k]
            };
            let (from, to, t) = (on_stage(&old), on_stage(&cfg), smooth(clock));
            let [x, y, w, h]: [f32; 4] = std::array::from_fn(|i| from[i] + (to[i] - from[i]) * t);
            let (gone, come) = ((clock / 0.35).min(1.0), ((clock - 0.35) / 0.65).max(0.0));
            let figures = |c: &Config, at: [f32; 4], seen: f32| div().absolute().left(px(at[0] - x)).top(px(at[1] - y)).opacity(seen).child(make_panel(c));
            let plate = div().size_full().relative().overflow_hidden().child(
                round_free_corners(div(), cfg.attached(), px(PANEL_RADIUS * k)).absolute().size_full().bg(rgb(th().panel).opacity(cfg.opacity * gone * (1.0 - come))),
            );
            let plate = plate.child(if clock < 0.35 { figures(&old, from, 1.0 - gone) } else { figures(&cfg, to, come) });
            (px(x), px(y), px(w), px(h), plate)
        });
        // The frame that follows a widget's shape: a notch is flush with its edges of the screen, so its frame has no line
        // there.
        let frame_for = |part: Part, color: gpui::Hsla| {
            let panel = part == Part::Panel;
            let attached = if panel { cfg.attached() } else { [false; 4] };
            let radius = if panel && cfg.style == PanelStyle::Bar { crate::design::sizes(cfg.bar_notch).radius } else { PANEL_RADIUS };
            let [left, top, right, bottom] = attached.map(|on| px(if on { 0.0 } else { -3.0 }));
            let line = attached.map(|on| px(if on { 0.0 } else { 2.0 }));
            let frame = div().absolute().left(left).top(top).right(right).bottom(bottom).border_color(color);
            round_free_corners(frame, attached, px(radius * k + 3.0)).border_l(line[0]).border_t(line[1]).border_r(line[2]).border_b(line[3])
        };
        // From a widget's middle to its top-left on the stage.
        let place = |part: Part, (x, y): (f32, f32)| {
            let (w, h) = part.size(&cfg);
            (px(screen.left + (x - w / 2.0) * k), px(screen.top - TITLEBAR_H + (y - h / 2.0) * k))
        };
        let heading = |part: Part, held: bool| Heading { style: if part == Part::Panel { cfg.style } else { PanelStyle::Card }, attached: part == Part::Panel && cfg.notched(), spot: (!held).then(|| part.spot(&cfg)) };
        // The part that follows the pointer: not one held by an edge or a spot.
        let held = self.drag.as_ref().filter(|d| !d.attached && !d.on_spot).map(|d| (d.part, d.origin(&cfg)));
        if let Some(d) = &self.drag {
            if d.part == Part::Panel && cfg.style == PanelStyle::Bar {
                parts.extend(magnet_edges(screen, cfg.notch_edge()).map(|e| e.into_any_element()));
            }
            parts.extend(spot_marks(screen, (!d.attached).then(|| d.part.spot(&cfg))).into_iter().map(|m| m.into_any_element()));
        }
        if held.is_none() {
            self.landing_glide = None;
        }
        // Switched-off widgets stay on the stage, faded, so they can still be clicked and placed.
        for part in order {
            let held = held.filter(|h| h.0 == part);
            let mut middle = screen.middle(part, &cfg);
            if let Some((_, (x, y))) = held {
                // Where it will land: the widget itself, drawn again, so the outline is exactly as big as it is.
                let (lx, ly) = place(part, Glide::step(&mut self.landing_glide, heading(part, false), middle));
                parts.push(
                    div()
                        .absolute()
                        .left(lx)
                        .top(ly)
                        .child(div().opacity(0.3).child(make_preview(part)))
                        .child(frame_for(part, rgb(th().accent).opacity(0.7).into()))
                        .into_any_element(),
                );
                let (w, h) = part.size(&cfg);
                middle = (x + w / 2.0, y + h / 2.0);
            }
            let (ox, oy) = place(part, Glide::step(&mut self.glides[part as usize], heading(part, held.is_some()), middle));
            let (ox, oy, preview) = match turning.take_if(|_| part == Part::Panel) {
                Some((x, y, w, h, plate)) => (x, y, div().w(w).h(h).child(plate)),
                _ => (ox, oy, make_preview(part)),
            };
            let selected = self.page == Page::Widgets && self.selected == part;
            let frame = frame_for(part, if selected { rgb(th().accent).into() } else { rgb(th().accent).opacity(0.0).into() });
            parts.push(
                div()
                    .id(("part", part as usize))
                    .absolute()
                    .left(ox)
                    .top(oy)
                    .cursor_grab()
                    // Off (the overlay or this widget): it stays where it would be, faded.
                    .opacity(if cfg.enabled && part.shown(&cfg) { 1.0 } else { 0.3 })
                    .child(preview)
                    .child(frame)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this: &mut Settings, ev: &MouseDownEvent, _, cx| {
                            this.selected = part;
                            this.set_page(Page::Widgets);
                            if part == Part::Panel && this.open != Some(part) {
                                this.toggle_card(part);
                            }
                            this.pick_up(part, this.screen.units(ev.position));
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .into_any_element(),
            );
        }

        // The game screen: a dark rounded outline on a faint dot grid.
        let backdrop = div()
            .absolute()
            .left(px(sl))
            .top(px(st))
            .w(px(sw))
            .h(px(sh))
            .rounded(px(10.0))
            .bg(rgb(th().bg_deep));

        let pill = self.overlay_pill(false, cx);
        let game = self.game_button(cx);
        let status = self.status_chips();
        div()
            .id("stage")
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .relative()
            .overflow_hidden()
            .bg(rgb(th().bg))
            .child(dot_grid())
            .child(backdrop)
            .children(parts)
            .on_mouse_move(cx.listener(|this: &mut Settings, ev: &MouseMoveEvent, _, cx| {
                if this.drag.is_some() {
                    this.drag_to(this.screen.units(ev.position));
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this: &mut Settings, _: &MouseUpEvent, _, cx| this.drop_drag(cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this: &mut Settings, _: &MouseUpEvent, _, cx| this.drop_drag(cx)))
            // The top bar: the overlay switch on the right, over the screen's right edge and level
            // with the tabs in the column.
            .child(
                h_flex()
                    .absolute()
                    .top_0()
                    .left(px(sl))
                    .right(px(sl))
                    .h(px(STAGE_BAR_H))
                    .pt(px(12.0))
                    .pb(px(4.0))
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(game)
                    .child(status)
                    .child(div().flex_1())
                    .child(pill),
            )
    }

    /// The overlay's on/off switch, the same as the show/hide hotkey: green while the overlay
    /// shows, red while it is off. It sits in the preview's footer, or at the top of
    /// the column when the preview is closed (`wide` then stretches it across).
    pub(super) fn overlay_pill(&self, wide: bool, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let enabled = self.cfg.enabled;
        // Green while the overlay shows, red while it is off.
        let tone = if enabled { th().green } else { th().red };
        let label = if enabled { "Overlay on" } else { "Overlay off" };
        let base = h_flex()
            .id("overlay-power")
            .debug_selector(|| "overlay-power".to_string())
            .flex_none()
            .items_center()
            .rounded(px(RADIUS))
            .cursor_pointer()
            .on_click(cx.listener(|this: &mut Settings, _: &ClickEvent, _, cx| {
                this.cfg.enabled = !this.cfg.enabled;
                this.save();
                cx.notify();
            }));
        if wide {
            // Compact, at the top of the column: a card like the widget rows.
            base.w_full()
                .px(px(12.0))
                .py(px(8.0))
                .gap(px(10.0))
                .bg(rgb(tone).opacity(0.08))
                .hover(move |s| s.bg(rgb(tone).opacity(0.14)))
                .child(chip("power", tone))
                .child(div().flex_1().min_w(px(0.0)).text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(th().text)).child(label))
                .child(switch_in("enabled", 0, enabled, th().green, self.switch_moving("enabled", 0, enabled)))
        } else {
            // In the preview's top bar: a slim pill.
            base.h(px(28.0))
                .pl(px(10.0))
                .pr(px(4.0))
                .gap(px(7.0))
                .bg(rgb(tone).opacity(0.13))
                .hover(move |s| s.bg(rgb(tone).opacity(0.2)))
                .child(icon("power", 14.0, tone))
                .child(div().text_size(px(12.0)).font_weight(FontWeight::MEDIUM).text_color(rgb(tone)).child(label))
                .child(switch_in("enabled", 0, enabled, th().green, self.switch_moving("enabled", 0, enabled)))
        }
    }

    /// Opens a widget card, or closes it if it is open; the one open before closes.
    pub(super) fn toggle_card(&mut self, part: Part) {
        let next = if self.open == Some(part) { None } else { Some(part) };
        for (i, p) in Part::ALL.into_iter().enumerate() {
            if (self.open == Some(p)) != (next == Some(p)) {
                self.card_anim[i] += 1;
            }
        }
        self.open = next;
    }

    /// Starts dragging `part` with the pointer at `at` (units on the screen).
    pub(super) fn pick_up(&mut self, part: Part, at: (f32, f32)) {
        // Where it shows, which is not yet its place while it glides there.
        let (x, y) = self.glides[part as usize].map_or_else(|| self.screen.middle(part, &self.cfg), |g| g.shown);
        let (w, h) = part.size(&self.cfg);
        let attached = part == Part::Panel && self.cfg.notched();
        self.drag = Some(Drag { part, hold: ((at.0 - x) / w + 0.5, (at.1 - y) / h + 0.5), at, attached, on_spot: true, sent: None });
    }

    /// Moves the dragged part with the pointer. The spots hold on to it, and the screen's top and bottom edges to a Bar.
    pub(super) fn drag_to(&mut self, at: (f32, f32)) {
        let Some(d) = &mut self.drag else { return };
        d.at = at;
        if d.part == Part::Panel && self.cfg.style == PanelStyle::Bar {
            let cfg = Config { bar_notch: d.attached, ..self.cfg.clone() };
            let (top, h) = (d.origin(&cfg).1, d.part.size(&cfg).1);
            d.attached = top.min(self.screen.h - top - h) < if d.attached { MAGNET.1 } else { MAGNET.0 };
        }
        // How far the pointer has it from the spot it would land on.
        let mut cfg = self.cfg.clone();
        if d.part == Part::Panel && cfg.style == PanelStyle::Bar {
            cfg.bar_notch = d.attached;
        }
        let (x, y) = d.origin(&cfg);
        let spot = self.screen.nearest_spot(d.part, &cfg, (x, y));
        d.part.set_spot(&mut cfg, spot);
        let (sx, sy) = self.screen.origin(d.part, &cfg);
        d.on_spot = (x - sx).hypot(y - sy) < if d.on_spot { SPOT_MAGNET.1 } else { SPOT_MAGNET.0 };
        self.send_drag();
    }

    /// Has the overlay follow to the spot or the edge that holds the dragged part. `cfg` stays as it is until the drop, so
    /// widgets that made room go back when the part moves on.
    fn send_drag(&mut self) {
        let Some(d) = self.drag.as_ref().filter(|d| d.on_spot || d.attached) else { return };
        let landing = self.landing(d);
        if landing == *d.sent.as_ref().unwrap_or(&self.cfg) {
            return;
        }
        self.error = landing.save_to(&self.path).err().map(|e| format!("Couldn't save settings: {e}"));
        if let Some(d) = &mut self.drag {
            d.sent = Some(landing);
        }
    }

    /// The settings once the dragged part is dropped where it is: on the nearest spot, with whatever is there out of its
    /// way.
    fn landing(&self, d: &Drag) -> Config {
        let mut cfg = self.cfg.clone();
        if d.part == Part::Panel && cfg.style == PanelStyle::Bar {
            cfg.bar_notch = d.attached;
        }
        let spot = self.screen.nearest_spot(d.part, &cfg, d.origin(&cfg));
        d.part.set_spot(&mut cfg, spot);
        let old = d.part.spot(&self.cfg);
        // Back where it was, nothing has to move.
        if cfg != self.cfg {
            self.screen.make_room(d.part, old, &mut cfg);
        }
        cfg
    }

    /// Drops the dragged part.
    pub(super) fn drop_drag(&mut self, cx: &mut Context<Self>) {
        if let Some(d) = self.drag.take() {
            let landed = self.landing(&d);
            if landed != self.cfg || d.sent.is_some() {
                self.cfg = landed;
                self.save();
            }
            cx.notify();
        }
    }

    /// At rest the stage fills the rest of the window; while sliding it keeps its full width,
    /// pinned against the settings column, and the window's right edge cuts it off, so nothing in
    /// it moves.
    pub(super) fn stage_column(&mut self, viewport: gpui::Size<gpui::Pixels>, cx: &mut Context<Self>) -> Div {
        let fill_w = (viewport.width.as_f32() - COMPACT_W).max(0.0);
        if !self.sliding {
            self.stage_w = fill_w;
        }
        let stage_h = viewport.height.as_f32() - TITLEBAR_H - 1.0;
        let stage_w = if self.sliding { self.stage_w.max(fill_w) } else { fill_w };
        div()
            .relative()
            .flex_none()
            .w(px(fill_w))
            .bg(rgb(th().bg))
            .h_full()
            .overflow_hidden()
            .child(self.stage(stage_w, stage_h, cx).absolute().top_0().left_0().w(px(stage_w)))
    }
}
