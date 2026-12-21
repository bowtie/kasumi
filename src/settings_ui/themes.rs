//! The theme picker.

use super::*;

/// A theme tile's height and the gap between tiles in the theme picker.
pub(super) const TILE_H: f32 = 46.0;

pub(super) const TILE_GAP: f32 = 6.0;

/// A theme in the picker, as a tile in its own colours: its panel, its name in its text colour,
/// and a strip of its five accents. A click switches to it (the overlay picks it up from the config
/// file).
pub(super) fn theme_tile(i: usize, id: &'static str, name: &'static str, c: crate::theme::Colors, active: bool, cx: &mut Context<Settings>) -> gpui::Stateful<Div> {
    v_flex()
        .id(("theme", i))
        .debug_selector(move || format!("theme-row-{i}"))
        .flex_1()
        .min_w(px(0.0))
        .h(px(TILE_H))
        .px(px(9.0))
        .py(px(7.0))
        .justify_between()
        .rounded(px(6.0))
        .cursor_pointer()
        .bg(rgb(c.panel))
        .border_2()
        .border_color(if active { rgb(th().accent) } else { rgb(c.panel) })
        .child(
            div()
                .text_size(px(12.0))
                .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                .text_color(rgb(c.fg))
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis()
                .child(name),
        )
        .child(h_flex().h(px(4.0)).gap(px(2.0)).children([c.surface, c.line, c.faint, c.text_2, c.accent].map(|x| div().flex_1().h_full().rounded(px(2.0)).bg(rgb(x)))))
        .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, window, cx| {
            this.cfg.theme = id.to_string();
            window.focus(&this.focus, cx);
            crate::theme::set(id);
            apply_window_icon();
            style_scrollbar(cx);
            this.save();
            cx.notify();
        }))
}

/// The theme picker's natural height with `cols` tiles to a row: its padding, header and grid.
pub(super) fn theme_modal_h(cols: usize) -> f32 {
    let rows = crate::theme::list().len().div_ceil(cols.max(1)) as f32;
    2.0 * MODAL_PAD + MODAL_HEAD_H + MODAL_HEAD_GAP + rows * TILE_H + (rows - 1.0) * TILE_GAP + 2.0
}

impl Settings {
    /// The arrow keys move through the open theme picker's grid: left and right within a row, up
    /// and down a row. Esc or Enter closes it.
    pub(super) fn theme_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let themes = crate::theme::list();
        let (n, cols) = (themes.len(), self.theme_cols.max(1));
        let now = themes.iter().position(|t| t.0 == self.cfg.theme).unwrap_or(0);
        let next = match key {
            "left" if now % cols > 0 => now - 1,
            "right" if now % cols < cols - 1 && now + 1 < n => now + 1,
            "left" | "right" => now,
            "down" if now + cols < n => now + cols,
            // From the row above a short last row, down goes to its last tile.
            "down" if now / cols < (n - 1) / cols => n - 1,
            "up" if now >= cols => now - cols,
            "down" | "up" => now,
            "escape" | "enter" => {
                self.close_themes(cx);
                return true;
            }
            _ => return false,
        };
        if next != now {
            self.cfg.theme = themes[next].0.to_string();
            crate::theme::set(themes[next].0);
            apply_window_icon();
            style_scrollbar(cx);
            self.save();
        }
        self.scroll_theme_into_view();
        cx.notify();
        true
    }

    pub(super) fn scroll_theme_into_view(&self) {
        if let Some(i) = crate::theme::list().iter().position(|t| t.0 == self.cfg.theme) {
            self.theme_scroll.scroll_to_item(i / self.theme_cols.max(1));
        }
    }

    pub(super) fn open_themes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.theme_open = true;
        self.theme_closing = false;
        self.theme_anim += 1;
        window.focus(&self.focus, cx);
        self.scroll_theme_into_view();
        cx.notify();
    }

    pub(super) fn close_themes(&mut self, cx: &mut Context<Self>) {
        if !self.theme_open || self.theme_closing {
            return;
        }
        self.theme_closing = true;
        self.theme_anim += 1;
        let stamp = self.theme_anim;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(MODAL_OUT).await;
            let _ = this.update(cx, |this: &mut Settings, cx| {
                if this.theme_anim == stamp {
                    this.theme_open = false;
                    this.theme_closing = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The theme picker: a panel over the whole window, every theme as a tile in its own colours,
    /// `cols` to a row. It sits near the top; the window grows to show all of it (see `render`).
    pub(super) fn theme_modal(&self, cols: usize, max_w: f32, max_h: f32, cx: &mut Context<Self>) -> Div {
        let current = self.cfg.theme.clone();
        // What the grid may take of the panel's height before it scrolls.
        let grid_max_h = (max_h - 2.0 * MODAL_PAD - MODAL_HEAD_H - MODAL_HEAD_GAP - 2.0).max(TILE_H);
        let themes = crate::theme::list();
        let (scrolled, room) = (-self.theme_scroll.offset().y.as_f32(), self.theme_scroll.max_offset().y.as_f32());
        let (fade_top, fade_bottom) = (scrolled > 1.0, room - scrolled > 1.0);
        // Darker than the window behind it, so the dialog reads as sunk in front of the dimmed page.
        let panel_bg = th().bg_deep;
        let fade = |angle: f32| {
            div().absolute().left_0().right_0().h(px(18.0)).bg(gpui::linear_gradient(
                angle,
                gpui::linear_color_stop(rgb(panel_bg), 0.0),
                gpui::linear_color_stop(rgb(panel_bg).opacity(0.0), 1.0),
            ))
        };
        let grid = div()
            .id("themes")
            .debug_selector(|| "theme-list".to_string())
            .relative()
            .max_h(px(grid_max_h))
            .child(
                v_flex()
                    .id("themes-scroll")
                    .debug_selector(|| "theme-scroll".to_string())
                    .w_full()
                    .max_h(px(grid_max_h))
                    .overflow_y_scroll()
                    .track_scroll(&self.theme_scroll)
                    .gap(px(TILE_GAP))
                    .children(themes.chunks(cols).enumerate().map(|(r, row)| {
                        h_flex()
                            .flex_none()
                            .gap(px(TILE_GAP))
                            .children(row.iter().enumerate().map(|(k, &(id, name, c))| theme_tile(r * cols + k, id, name, c, current == id, cx).into_any_element()))
                            // A short last row keeps its tiles the width of the others.
                            .children((row.len()..cols).map(|_| div().flex_1()))
                    })),
            )
            .when(fade_top, |d| d.child(fade(180.0).top_0()))
            .when(fade_bottom, |d| d.child(fade(0.0).bottom_0()))
            .child(scrollbar_overlay("theme-scrollbar", &self.theme_scroll));
        let close = self.x_button("theme-close", 28.0, 16.0, rgb(th().line), cx, |this, cx| this.close_themes(cx));
        let panel = v_flex()
            .id("theme-modal")
            .debug_selector(|| "theme-modal".to_string())
            .occlude()
            .w_full()
            .max_w(px(max_w))
            .max_h(px(max_h))
            .p(px(MODAL_PAD))
            .gap(px(MODAL_HEAD_GAP))
            .rounded(px(RADIUS + 2.0))
            .bg(rgb(panel_bg))
            .shadow_lg()
            .child(
                h_flex()
                    .flex_none()
                    .h(px(MODAL_HEAD_H))
                    .gap(px(10.0))
                    .items_center()
                    .child(chip("palette", th().blue))
                    .child(div().flex_1().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(th().text)).child("Theme"))
                    .child(close),
            )
            .child(grid);
        let theme_anim = self.theme_anim;
        let closing = self.theme_closing;
        div()
            .absolute()
            .top(px(TITLEBAR_H))
            .left_0()
            .right_0()
            .bottom_0()
            // The dimmed window behind; a click on it closes the picker.
            .child(
                div()
                    .id("theme-backdrop")
                    .occlude()
                    .absolute()
                    .inset_0()
                    .bg(rgb(0x000000).opacity(0.62))
                    .on_click(cx.listener(|this: &mut Settings, _: &ClickEvent, _, cx| this.close_themes(cx)))
                    .with_animation(("theme-backdrop-in", theme_anim), Animation::new(if closing { MODAL_OUT } else { Duration::from_millis(220) }), move |d, t| {
                        d.opacity(if closing { 1.0 - t } else { t })
                    }),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .p(px(MODAL_MARGIN))
                    .flex()
                    .justify_center()
                    .items_center()
                    .child(panel)
                    .with_animation(
                        ("theme-modal-in", theme_anim),
                        Animation::new(if closing { MODAL_OUT } else { Duration::from_millis(220) }).with_easing(ease_out_quint()),
                        move |d, t| {
                            let k = if closing { 1.0 - t } else { t };
                            d.opacity(k).mt(px((1.0 - k) * 12.0))
                        },
                    ),
            )
    }
}
