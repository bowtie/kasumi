//! The Bar as the preview shows it (see `src/overlay/bar_parts.rs` for the overlay's own drawing).

use super::*;
use crate::design::*;
use crate::slides::beneath;

/// A chip: its name, and its value if it has one; lit up where the frame rate is limited.
fn stat_chip(cfg: &Config, group: BarGroup) -> Div {
    let (name, value, unit_text) = sample(group, cfg);
    let color = group_color(group);
    // In the sample the CPU limits the frame rate.
    let lit = group == BarGroup::Cpu && cfg.marks_limit();
    let text = |t: &'static str, size: f32, weight: FontWeight, c: u32| div().flex_none().whitespace_nowrap().text_size(sp(size)).font_weight(weight).text_color(rgb(c)).child(t);
    // Text comes out up to a pixel wider here than its letters add up to: the chip keeps its width, and the value stays in
    // the middle of what the name leaves.
    let value = h_flex()
        .flex_1()
        .min_w(px(0.0))
        .justify_center()
        .items_baseline()
        .child(text(value, NUM_PX, FontWeight::SEMIBOLD, bright()))
        .when(!unit_text.is_empty(), |d| d.child(text(unit_text, TINY_PX, FontWeight::MEDIUM, unit()).ml(sp(UNIT_GAP))));
    h_flex()
        .relative()
        .w_full()
        .h(sp(CHIP.0))
        .items_center()
        .rounded(sp(CHIP.1))
        .bg(rgb(color).opacity(if lit { CHIP_FILL.2 } else { CHIP_FILL.1 }))
        // Its corners are its own: the chip doesn't cut them.
        .child(h_flex().h_full().flex_none().items_center().px(sp(CHIP_PAD)).rounded_l(sp(CHIP.1)).when(matches!(group, BarGroup::Api), |d| d.w_full().justify_center().rounded_r(sp(CHIP.1))).bg(rgb(color).opacity(CHIP_FILL.0)).child(text(name, TAG_PX, FontWeight::SEMIBOLD, on_chip())))
        .when(!matches!(group, BarGroup::Api), |d| d.child(value))
        .when(lit, |d| d.child(div().absolute().left_0().top_0().size_full().rounded(sp(CHIP.1)).border_1().border_color(rgb(color))))
}

/// Where the Bar's groups start in the preview (96-dpi units), after its padding.
pub(super) fn bar_places(cfg: &Config) -> Vec<(BarGroup, f32)> {
    let (mut x, mut before) = (0.0, None);
    let place = |g| {
        x += before.map_or(0.0, |b| gap(b, g));
        before = Some(g);
        let at = x;
        x += group_width(g, cfg);
        (g, at)
    };
    cfg.bar_groups().into_iter().map(place).collect()
}

/// The Bar as drawn in game (see `draw_bar` in src/overlay/bar.rs), with sample data. `slides`: its groups on their way
/// to new places.
pub(super) fn preview_bar(cfg: &Config, slides: &Slides<BarGroup>) -> Div {
    let (groups, sizes) = (cfg.bar_groups(), sizes(cfg.bar_notch));
    let wide = width(&groups, cfg.bar_notch, cfg);
    let shell = div()
        .relative()
        .w(sp(wide))
        .h(sp(sizes.height))
        .shadow_lg()
        .font_family("Maple Mono NF")
        .bg(rgb(th().panel).opacity(cfg.opacity.clamp(OPACITY_RANGE.0, OPACITY_RANGE.1)));
    let shell = round_free_corners(shell, cfg.attached(), sp(sizes.radius));
    let top = lift(cfg.notch_edge()) + (sizes.height - CHIP.0) / 2.0;
    let lead = slides.lead();
    let span = |g: BarGroup| slides.at(g).map(|x| (x, group_width(g, cfg)));
    // Each at its own place: side by side, what rounding each to whole pixels takes or adds would build up.
    let chips = bar_places(cfg).into_iter().map(|(group, x)| {
        let seen = lead.filter(|l| *l != group).and_then(span).zip(span(group)).map_or(1.0, |(l, own)| beneath(l, own));
        let chip = div().absolute().left(sp(sizes.pad + x + slides.offset(group))).top(sp(top)).w(sp(group_width(group, cfg)));
        chip.opacity(seen).child(stat_chip(cfg, group))
    });
    shell.children(chips)
}

/// Rounds the corners of `shape` that are away from the screen's edges it is `attached` to (see `Config::attached`).
pub(super) fn round_free_corners(shape: Div, [left, top, right, bottom]: [bool; 4], radius: gpui::Pixels) -> Div {
    shape
        .when(!left && !top, |d| d.rounded_tl(radius))
        .when(!right && !top, |d| d.rounded_tr(radius))
        .when(!right && !bottom, |d| d.rounded_br(radius))
        .when(!left && !bottom, |d| d.rounded_bl(radius))
}
