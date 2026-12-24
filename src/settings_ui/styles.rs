//! The stats panel's shape: a tile for the Card and one for the Bar. A Bar becomes a Notch by dragging it to an edge of the
//! preview's screen (see `stage.rs`).

use super::*;

/// How long the change from one shape to the other takes: the tiles, the list and the panel in the preview.
const TURN_MS: u64 = 280;

/// The space between the tiles, and a tile's width.
const GAP: f32 = 6.0;
const TILE_W: f32 = (OPTIONS_W - GAP) / 2.0;

impl Settings {
    /// How far the change to the shape in use has come by the clock (0 to 1).
    pub(super) fn shape_clock(&self) -> f32 {
        self.shape_since.map_or(1.0, |t| (t.elapsed().as_secs_f32() * 1000.0 / TURN_MS as f32).min(1.0))
    }

    /// The same for a change of the Bar's style.
    pub(super) fn look_clock(&self) -> f32 {
        self.look_since.map_or(1.0, |t| (t.elapsed().as_secs_f32() * 1000.0 / TURN_MS as f32).min(1.0))
    }

    /// The same, eased.
    pub(super) fn shape_turn(&self) -> f32 {
        smooth(self.shape_clock())
    }

    /// Whether the change needs another draw: one past its end, so it settles.
    pub(super) fn shape_turning(&self) -> bool {
        [self.shape_since, self.look_since].into_iter().flatten().any(|t| t.elapsed() < Duration::from_millis(TURN_MS + 40))
    }

    /// The two shapes, at the top of the stats panel's options. Each fades its own colour in and out.
    pub(super) fn shape_picker(&self, cfg: &Config, cx: &mut Context<Self>) -> Div {
        let shapes = [(PanelStyle::Card, "shape-card", th().blue), (PanelStyle::Bar, "shape-bar", th().green)];
        let turn = self.shape_turn();
        // How far it is at the Bar's tile.
        let at = if cfg.style == PanelStyle::Bar { turn } else { 1.0 - turn };
        let tiles = shapes.map(|(style, name, color)| {
            let level = if style == PanelStyle::Bar { at } else { 1.0 - at };
            h_flex()
                .id(name)
                .debug_selector(|| name.to_string())
                .flex_none()
                .w(px(TILE_W))
                .h(px(38.0))
                .justify_center()
                .rounded(px(RADIUS))
                .bg(mix(rgb(th().bg_deep), rgb(color).opacity(0.18), level))
                .gap(px(8.0))
                .text_size(px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(mix(rgb(th().muted), rgb(th().text), level))
                .cursor_pointer()
                .hover(|s| s.text_color(rgb(th().text)))
                .child(icon(name, 18.0, color).opacity(0.75 + 0.25 * level))
                .child(style.name())
                .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                    if this.cfg.style != style {
                        this.shape_since = Some(std::time::Instant::now());
                        this.cfg.style = style;
                        this.style_open = false;
                    }
                    this.selected = Part::Panel;
                    this.save();
                    cx.notify();
                }))
        });
        h_flex().gap(px(GAP)).children(tiles)
    }
}
