//! The theme page: every colour theme, opened from the Settings tab.

use super::*;

/// How many themes to a row, a tile's height and the gap between two. With the page's header they fill the card.
const COLS: usize = 2;
const TILE_H: f32 = 42.0;
const TILE_GAP: f32 = 6.0;

/// The card's header row, and what is around and under it.
const HEAD_H: f32 = 28.0;
const CARD_PAD: f32 = 12.0;
const HEAD_GAP: f32 = 10.0;

/// A theme as a tile in its own colours: its panel, its name in its text colour, and bars in its accent. A click switches
/// to it.
fn theme_tile(i: usize, id: &'static str, name: &'static str, c: crate::theme::Colors, active: bool, cx: &mut Context<Settings>) -> gpui::Stateful<Div> {
    h_flex()
        .id(("theme", i))
        .debug_selector(move || format!("theme-row-{i}"))
        .flex_1()
        .min_w(px(0.0))
        .h(px(TILE_H))
        .px(px(8.0))
        .gap(px(6.0))
        .items_center()
        .rounded(px(6.0))
        .cursor_pointer()
        .bg(rgb(c.panel))
        .border_2()
        .border_color(if active { rgb(th().accent) } else { rgb(c.panel) })
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(12.0))
                .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                .text_color(rgb(c.fg))
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis()
                .child(name),
        )
        .child(h_flex().flex_none().items_end().gap(px(2.0)).children([8.0, 12.0, 16.0].map(|h| div().w(px(4.0)).h(px(h)).rounded(px(1.0)).bg(rgb(c.accent)))))
        .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, window, cx| {
            window.focus(&this.focus, cx);
            this.set_theme(id, cx);
        }))
}

impl Settings {
    /// Switches to a theme; the overlay picks it up from the config file.
    fn set_theme(&mut self, id: &'static str, cx: &mut Context<Self>) {
        self.cfg.theme = id.to_string();
        crate::theme::set(id);
        apply_window_icon();
        style_scrollbar(cx);
        self.save();
        cx.notify();
    }

    /// The arrow keys move through the themes: left and right within a row, up and down a row. Esc or Enter goes back.
    pub(super) fn theme_key(&mut self, key: &str, window: &Window, cx: &mut Context<Self>) -> bool {
        let themes = crate::theme::list();
        let n = themes.len();
        let now = themes.iter().position(|t| t.0 == self.cfg.theme).unwrap_or(0);
        let next = match key {
            "left" if now % COLS > 0 => now - 1,
            "right" if now % COLS < COLS - 1 && now + 1 < n => now + 1,
            "down" if now + COLS < n => now + COLS,
            // From the row above a short last row, down goes to its last tile.
            "down" if now / COLS < (n - 1) / COLS => n - 1,
            "up" if now >= COLS => now - COLS,
            "left" | "right" | "down" | "up" => now,
            "escape" | "enter" => {
                self.set_page(Page::General);
                cx.notify();
                return true;
            }
            _ => return false,
        };
        if next != now {
            self.set_theme(themes[next].0, cx);
        }
        self.scroll_theme_into_view(next, window);
        true
    }

    /// On a screen too low for all of them, scrolls the page to theme `i`.
    fn scroll_theme_into_view(&self, i: usize, window: &Window) {
        let top = 16.0 + CARD_PAD + HEAD_H + HEAD_GAP + (i / COLS) as f32 * (TILE_H + TILE_GAP);
        let shown = window.viewport_size().height.as_f32() - self.page_top.get();
        let y = -self.page_scroll.offset().y.as_f32();
        let to = y.min(top - TILE_GAP).max(top + TILE_H + TILE_GAP - shown);
        if to != y {
            self.page_scroll.set_offset(point(px(0.0), px(-to)));
        }
    }

    pub(super) fn open_themes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_page(Page::Themes);
        window.focus(&self.focus, cx);
        let now = crate::theme::list().iter().position(|t| t.0 == self.cfg.theme).unwrap_or(0);
        self.scroll_theme_into_view(now, window);
        cx.notify();
    }

    /// Every theme in a card like the others, two to a row, with the way back where the way in was.
    pub(super) fn theme_page(&self, cx: &mut Context<Self>) -> Div {
        let current = self.cfg.theme.as_str();
        let back = h_flex()
            .id("theme-back")
            .debug_selector(|| "theme-back".to_string())
            .flex_none()
            .h(px(HEAD_H))
            .pl(px(6.0))
            .pr(px(10.0))
            .gap(px(2.0))
            .items_center()
            .rounded(px(6.0))
            .cursor_pointer()
            .text_size(px(11.5))
            .text_color(rgb(th().muted))
            .hover(|s| s.bg(rgb(th().line)))
            .child(icon("chevron_left", 13.0, th().muted))
            .child("Back")
            .on_click(cx.listener(|this: &mut Settings, _: &ClickEvent, _, cx| {
                this.set_page(Page::General);
                cx.notify();
            }));
        let rows = crate::theme::list().chunks(COLS).enumerate().map(|(r, row)| {
            h_flex()
                .flex_none()
                .gap(px(TILE_GAP))
                .children(row.iter().enumerate().map(|(k, &(id, name, c))| theme_tile(r * COLS + k, id, name, c, current == id, cx).into_any_element()))
                // A short last row keeps its tiles the width of the others.
                .children((row.len()..COLS).map(|_| div().flex_1()))
        });
        v_flex()
            .debug_selector(|| "theme-page".to_string())
            .min_h(px(GENERAL_H))
            .p(px(CARD_PAD))
            .gap(px(HEAD_GAP))
            .rounded(px(RADIUS))
            .bg(rgb(th().line_soft))
            .child(
                h_flex()
                    .flex_none()
                    .h(px(HEAD_H))
                    .gap(px(10.0))
                    .items_center()
                    .child(chip("palette", th().magenta))
                    .child(div().flex_1().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(th().text)).child("Theme"))
                    .child(back),
            )
            .child(v_flex().gap(px(TILE_GAP)).children(rows))
    }
}
