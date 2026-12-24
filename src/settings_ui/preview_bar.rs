//! The Bar as the preview shows it (see `src/overlay/bar_parts.rs` for the overlay's own drawing).

use super::*;
use crate::design::*;
use crate::slides::beneath;

/// A chip: its name, and its value if it has one; lit up by `limit` (0 to 1) where the frame rate is limited.
fn stat_chip(cfg: &Config, group: BarGroup, limit: f32) -> Div {
    let (name, value, unit_text) = sample(group, cfg);
    let color = group_color(group);
    // In the sample the CPU limits the frame rate.
    let lit = if group == BarGroup::Cpu { limit } else { 0.0 };
    let text = |t: &'static str, size: f32, weight: FontWeight, c: u32| div().flex_none().whitespace_nowrap().text_size(sp(size)).font_weight(weight).text_color(rgb(c)).child(t);
    // Text comes out up to a pixel wider here than its letters add up to: the chip keeps its width, and the value stays in
    // the middle of what the name leaves.
    let value = h_flex()
        .flex_1()
        .min_w(px(0.0))
        .justify_center()
        .items_baseline()
        .map(|d| {
            let number = |t| text(t, NUM_PX, FontWeight::SEMIBOLD, if lit > 0.5 { on_chip() } else { bright() });
            match value.split_once(" / ").filter(|_| cfg.bar_tags) {
                Some((a, b)) => d.child(number(a)).child(text("/", NUM_PX, FontWeight::SEMIBOLD, unit()).mx(sp(SLASH_PAD))).child(number(b)),
                None => d.child(number(value)),
            }
        })
        .when(!unit_text.is_empty(), |d| d.child(text(unit_text, TINY_PX, FontWeight::MEDIUM, if lit > 0.5 { on_chip() } else { unit() }).ml(sp(UNIT_GAP))));
    if cfg.bar_tags {
        let api = matches!(group, BarGroup::Api);
        let tag = h_flex().h(sp(TAG.0)).flex_none().items_center().justify_center().px(sp(TAG_PAD)).rounded(sp(TAG.1)).bg(rgb(color)).child(text(name, TAG_PX, FontWeight::SEMIBOLD, on_chip()));
        let fill = div().absolute().left_0().right(sp(-LIT_END)).top(sp((CHIP.0 - TAG.0) / 2.0)).h(sp(TAG.0)).rounded(sp(TAG.1)).bg(rgb(color).opacity(lit));
        return h_flex()
            .relative()
            .w_full()
            .h(sp(CHIP.0))
            .items_center()
            // Behind the tag and the number.
            .when(lit > 0.0, |d| d.child(fill))
            .child(tag.relative().when(api, |d| d.w_full()))
            .when(!api, |d| d.child(value.relative().pl(sp(TAG_SPACE))));
    }
    h_flex()
        .relative()
        .w_full()
        .h(sp(CHIP.0))
        .items_center()
        .rounded(sp(CHIP.1))
        .bg(rgb(color).opacity(CHIP_FILL.1 + (1.0 - CHIP_FILL.1) * lit))
        // Its corners are its own: the chip doesn't cut them.
        .child(h_flex().h_full().flex_none().items_center().px(sp(CHIP_PAD)).rounded_l(sp(CHIP.1)).when(matches!(group, BarGroup::Api), |d| d.w_full().justify_center().rounded_r(sp(CHIP.1))).bg(rgb(color).opacity(CHIP_FILL.0)).child(text(name, TAG_PX, FontWeight::SEMIBOLD, on_chip())))
        .when(!matches!(group, BarGroup::Api), |d| d.child(value))
}

/// Where the Bar's groups start in the preview (96-dpi units), after its padding, and how wide the whole Bar is. One on its
/// way in or out takes as much of its room as it shows.
pub(super) fn bar_places(cfg: &Config, shown: &Shown) -> (Vec<(BarGroup, f32)>, f32) {
    let mut x = 0.0;
    let mut places: Vec<(BarGroup, f32)> = Vec::new();
    for g in cfg.bar_order() {
        let room = shown.room(cfg, g);
        if room == 0.0 {
            continue;
        }
        // The space to the one before it, which is partly the one before that while that one goes.
        let mut left = room;
        for (before, _) in places.iter().rev() {
            let there = shown.room(cfg, *before);
            x += left * there * gap(*before, g, cfg);
            left *= 1.0 - there;
        }
        places.push((g, x));
        x += group_width(g, cfg) * room;
    }
    x += places.last().map_or(0.0, |(g, _)| lit_room(*g, cfg) * shown.room(cfg, *g));
    (places, x + 2.0 * sizes(cfg.bar_notch).pad)
}

/// The Bar as drawn in game (see `draw_bar` in src/overlay/bar.rs), with sample data. `slides`: its groups on their way
/// to new places, `shown`: those on their way in and out.
pub(super) fn preview_bar(cfg: &Config, slides: &Slides<BarGroup>, shown: &Shown) -> Div {
    let sizes = sizes(cfg.bar_notch);
    let (places, wide) = bar_places(cfg, shown);
    let limit = shown.seen(cfg, BarGroup::Limit);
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
    // The lines between families, in the middle of the space before the first of each.
    let lines: Vec<Div> = places
        .windows(2)
        .filter(|w| cfg.bar_tags && family(w[0].0) != family(w[1].0))
        .map(|w| {
            let (group, x) = w[1];
            let filled = if w[0].0 == BarGroup::Cpu { LIT_END * limit } else { 0.0 };
            let x = sizes.pad + x + slides.offset(group) - (gap(w[0].0, group, cfg) - filled) / 2.0;
            let line = div().absolute().left(sp(x)).top(sp(top + (CHIP.0 - DIVIDER.0) / 2.0)).w(px(1.0)).h(sp(DIVIDER.0));
            line.bg(rgb(th().text).opacity(DIVIDER.1 * shown.seen(cfg, group)))
        })
        .collect();
    let chips = places.into_iter().map(|(group, x)| {
        let seen = lead.filter(|l| *l != group).and_then(span).zip(span(group)).map_or(1.0, |(l, own)| beneath(l, own));
        let chip = div().absolute().left(sp(sizes.pad + x + slides.offset(group))).top(sp(top)).h(sp(CHIP.0));
        let (wide, room) = (group_width(group, cfg), shown.room(cfg, group));
        let chip = chip.w(sp(wide * room)).when(room < 1.0, |d| d.overflow_hidden());
        chip.opacity(seen * shown.seen(cfg, group)).child(div().w(sp(wide)).child(stat_chip(cfg, group, limit)))
    });
    shell.children(lines).children(chips)
}

/// Rounds the corners of `shape` that are away from the screen's edges it is `attached` to (see `Config::attached`).
pub(super) fn round_free_corners(shape: Div, [left, top, right, bottom]: [bool; 4], radius: gpui::Pixels) -> Div {
    shape
        .when(!left && !top, |d| d.rounded_tl(radius))
        .when(!right && !top, |d| d.rounded_tr(radius))
        .when(!right && !bottom, |d| d.rounded_br(radius))
        .when(!left && !bottom, |d| d.rounded_bl(radius))
}
