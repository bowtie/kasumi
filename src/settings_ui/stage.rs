//! The preview stage: the mock screen the widgets are dragged around on.

use super::*;

/// The mock game screen on the stage stands for a monitor this many 96-dpi units across, so the
/// widgets keep their real size relative to the screen.
pub(super) const SCREEN: (f32, f32) = (1600.0, 900.0);

/// A widget being dragged on the stage: which, and where the pointer holds it (window pixels from
/// the widget's top-left).
pub(super) struct Drag {
    pub(super) part: Part,
    pub(super) grab: (f32, f32),
    /// The pointer now, in window pixels.
    pub(super) at: (f32, f32),
}

/// Where the mock game screen sits in the window, its scale (window pixels per 96-dpi unit), and
/// its size in those units.
#[derive(Clone, Copy, Default)]
pub(super) struct ScreenRect {
    pub(super) left: f32,
    pub(super) top: f32,
    pub(super) k: f32,
    pub(super) w: f32,
    pub(super) h: f32,
}

impl ScreenRect {
    /// Top-left of `part` on the screen, in window pixels.
    pub(super) fn part_origin(self, part: Part, cfg: &Config) -> (f32, f32) {
        let (w, h) = part.size(cfg);
        let (fx, fy) = part.spot(cfg);
        let work = (0, 0, self.w as i32, self.h as i32);
        let (x, y) = if part == Part::Panel {
            cfg.panel_position(work, w as i32, h as i32, 1.0)
        } else {
            crate::config::place(fx, fy, work, w as i32, h as i32, 1.0)
        };
        (self.left + x as f32 * self.k, self.top + y as f32 * self.k)
    }

    /// The spot nearest to a widget whose top-left is at `origin` (window pixels).
    pub(super) fn nearest_spot(self, part: Part, cfg: &Config, origin: (f32, f32)) -> (f32, f32) {
        let (w, h) = part.size(cfg);
        let m = crate::config::PANEL_MARGIN;
        let travel = |screen: f32, size: f32| (screen - size - 2.0 * m).max(1.0);
        let fx = ((origin.0 - self.left) / self.k - m) / travel(self.w, w);
        let fy = ((origin.1 - self.top) / self.k - m) / travel(self.h, h);
        let snap = |f: f32| (f.clamp(0.0, 1.0) * 2.0).round() / 2.0;
        (snap(fx), snap(fy))
    }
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
    /// part to move it; it snaps to the nearest of the nine spots when dropped.
    pub(super) fn stage(&mut self, stage_w: f32, stage_h: f32, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let cfg = self.cfg.clone();
        // A 16:9 screen as large as fits under the top bar, centred in the rest.
        let avail_w = (stage_w - 2.0 * STAGE_MARGIN).max(100.0);
        let avail_h = (stage_h - STAGE_BAR_H - STAGE_MARGIN).max(100.0);
        let k = (avail_w / SCREEN.0).min(avail_h / SCREEN.1);
        let (sw, sh) = (SCREEN.0 * k, SCREEN.1 * k);
        // Stage coordinates; the stage starts under the title bar in the window.
        let (sl, st) = ((stage_w - sw) / 2.0, STAGE_BAR_H + (avail_h - sh) / 2.0);
        self.screen = ScreenRect { left: sl, top: TITLEBAR_H + st, k, w: SCREEN.0, h: SCREEN.1 };
        let screen = self.screen;

        // The selected part last, so it is drawn on top.
        let mut order: Vec<Part> = Part::ALL.into_iter().filter(|&p| p != self.selected).collect();
        order.push(self.selected);
        let mut parts: Vec<gpui::AnyElement> = Vec::new();
        let make_preview = |part: Part| {
            with_preview_scale(k, || match part {
                Part::Panel => match cfg.style {
                    PanelStyle::Card => preview_panel(&cfg),
                    PanelStyle::Bar => preview_bar(&cfg, cfg.notched().then_some(cfg.notch_bottom)),
                },
                Part::Pacing => preview_pacing(&cfg),
                Part::Latency => preview_latency(&cfg),
            })
        };
        // The frame that follows a widget's shape: a notch is flush with its edge of the screen, so
        // its frame has no edge there and only the other two corners are round.
        let frame_for = |part: Part, color: gpui::Hsla| {
            let notch = part == Part::Panel && cfg.notched();
            let frame = div().absolute().left(px(-3.0)).right(px(-3.0)).border_color(color);
            if notch && cfg.notch_bottom {
                frame.top(px(-3.0)).bottom_0().rounded_t(px(BAR_RADIUS * k + 3.0)).border_l_2().border_r_2().border_t_2()
            } else if notch {
                frame.top_0().bottom(px(-3.0)).rounded_b(px(BAR_RADIUS * k + 3.0)).border_l_2().border_r_2().border_b_2()
            } else {
                frame.top(px(-3.0)).bottom(px(-3.0)).rounded(px(BAR_RADIUS * k + 3.0)).border_2()
            }
        };
        // Switched-off widgets stay on the stage, faded, so they can still be clicked and placed.
        for part in order {
            let dragged = self.drag.as_ref().filter(|d| d.part == part);
            if let Some(d) = dragged {
                // Where it will land.
                let origin = (d.at.0 - d.grab.0, d.at.1 - d.grab.1);
                let mut landing = cfg.clone();
                part.set_spot(&mut landing, screen.nearest_spot(part, &cfg, origin));
                let (lx, ly) = screen.part_origin(part, &landing);
                // The widget itself, drawn again, so the outline is exactly as big as it is.
                parts.push(
                    div()
                        .absolute()
                        .left(px(lx))
                        .top(px(ly - TITLEBAR_H))
                        .child(div().opacity(0.3).child(make_preview(part)))
                        .child(frame_for(part, rgb(th().accent).opacity(0.7).into()))
                        .into_any_element(),
                );
            }
            let (ox, oy) = match dragged {
                Some(d) => (d.at.0 - d.grab.0, d.at.1 - d.grab.1),
                None => screen.part_origin(part, &cfg),
            };
            let preview = make_preview(part);
            let selected = self.page == Page::Widgets && self.selected == part;
            let frame = frame_for(part, if selected { rgb(th().accent).into() } else { rgb(th().accent).opacity(0.0).into() });
            parts.push(
                div()
                    .id(("part", part as usize))
                    .absolute()
                    .left(px(ox))
                    .top(px(oy - TITLEBAR_H))
                    .cursor_grab()
                    // Off (the overlay or this widget): it stays where it would be, faded.
                    .opacity(if cfg.enabled && part.shown(&cfg) { 1.0 } else { 0.3 })
                    .child(preview)
                    .child(frame)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this: &mut Settings, ev: &MouseDownEvent, _, cx| {
                            let o = this.screen.part_origin(part, &this.cfg);
                            let at = (ev.position.x.as_f32(), ev.position.y.as_f32());
                            this.selected = part;
                            this.set_page(Page::Widgets);
                            if part == Part::Panel && this.open != Some(part) {
                                this.toggle_card(part);
                            }
                            this.drag = Some(Drag { part, grab: (at.0 - o.0, at.1 - o.1), at });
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
                if let Some(d) = &mut this.drag {
                    d.at = (ev.position.x.as_f32(), ev.position.y.as_f32());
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
        // The style pill sits on the current style when the card reopens, rather than replaying its last slide.
        self.style_slide_from = style_option(&self.cfg);
    }

    /// Drops the dragged part on the spot nearest to where it was let go.
    pub(super) fn drop_drag(&mut self, cx: &mut Context<Self>) {
        if let Some(d) = self.drag.take() {
            let origin = (d.at.0 - d.grab.0, d.at.1 - d.grab.1);
            let spot = self.screen.nearest_spot(d.part, &self.cfg, origin);
            if spot != d.part.spot(&self.cfg) {
                d.part.set_spot(&mut self.cfg, spot);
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
