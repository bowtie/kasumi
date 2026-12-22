//! The stats panel's shape: a tile for the Card and one for the Bar. A Bar becomes a Notch by dragging it to an edge of the
//! preview's screen (see `stage.rs`).

use super::*;

impl Settings {
    /// The two shapes, at the top of the stats panel's options: the one in use on its colour.
    pub(super) fn shape_picker(&self, cfg: &Config, cx: &mut Context<Self>) -> Div {
        let shapes = [(PanelStyle::Card, "shape-card", th().blue), (PanelStyle::Bar, "shape-bar", th().green)];
        h_flex().gap(px(6.0)).children(shapes.map(|(style, name, color)| {
            let on = style == cfg.style;
            h_flex()
                .id(name)
                .debug_selector(|| name.to_string())
                .flex_1()
                .h(px(38.0))
                .justify_center()
                .gap(px(8.0))
                .rounded(px(RADIUS))
                .bg(if on { rgb(color).opacity(0.18) } else { rgb(th().bg_deep) })
                .text_size(px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(if on { th().text } else { th().muted }))
                .cursor_pointer()
                .when(!on, |d| d.hover(|s| s.bg(rgb(th().line)).text_color(rgb(th().text))))
                .child(icon(name, 18.0, color).when(!on, |i| i.opacity(0.75)))
                .child(style.name())
                .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                    this.cfg.style = style;
                    this.selected = Part::Panel;
                    this.save();
                    cx.notify();
                }))
        }))
    }
}
