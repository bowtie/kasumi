//! The overlay's widgets as the preview shows them, with sample data. They are drawn with GPUI, apart
//! from the overlay's own drawing (`src/overlay`), so a change to how a widget looks goes in both.

use super::*;
use crate::slides::beneath;
use crate::design::{bright, soft};

thread_local! {
    /// How much the previews are scaled down to fit the mock screen. Set by the stage while it builds
    /// the previews; every size in the preview code goes through `sp`.
    pub(super) static PREVIEW_SCALE: std::cell::Cell<f32> = const { std::cell::Cell::new(1.0) };
}

pub(super) fn preview_k() -> f32 {
    PREVIEW_SCALE.with(|k| k.get())
}

/// A preview size in pixels at the current preview scale.
pub(super) fn sp(v: f32) -> gpui::Pixels {
    px(v * preview_k())
}

/// Builds previews at scale `k`.
pub(super) fn with_preview_scale<R>(k: f32, f: impl FnOnce() -> R) -> R {
    let old = PREVIEW_SCALE.with(|c| c.replace(k));
    let r = f();
    PREVIEW_SCALE.with(|c| c.set(old));
    r
}

/// Plain while relaxed, yellow when busy, red when maxed out (same rule as the overlay).
pub(super) fn load_color(pct: f32) -> u32 {
    if pct >= 95.0 {
        th().red
    } else if pct >= 80.0 {
        th().yellow
    } else {
        bright()
    }
}

pub(super) fn fake_frame_times() -> Vec<f32> {
    let mut v: Vec<f32> = (0..110)
        .map(|i| {
            let t = i as f32;
            7.0 + 0.55 * (t * 0.33).sin() + 0.35 * (t * 0.9 + 1.0).sin() + 0.2 * (t * 2.3).sin()
        })
        .collect();
    for (i, spike) in [(28usize, 15.5f32), (64, 11.0), (92, 18.0)] {
        v[i] = spike;
        if i > 0 {
            v[i - 1] = v[i - 1].max(spike * 0.55);
        }
    }
    v
}

pub(super) fn fake_usage(base: f32, amp: f32, phase: f32) -> Vec<f32> {
    (0..60)
        .map(|i| {
            let t = i as f32;
            (base + amp * (t * 0.30 + phase).sin() + amp * 0.35 * (t * 0.83 + phase * 1.7).sin())
                .clamp(0.0, 100.0)
        })
        .collect()
}

/// Text whose left edge is at `left` (in preview pixels), vertically centred on `cy`.
pub(super) fn abs_text(
    left: f32,
    cy: f32,
    text: impl Into<SharedString>,
    size: f32,
    weight: FontWeight,
    color: Rgba,
    h: f32,
) -> Div {
    let text: SharedString = text.into();
    div()
        .absolute()
        .left(sp(left))
        .top(sp(cy - h / 2.0))
        .h(sp(h))
        .flex()
        .items_center()
        .text_size(sp(size))
        .font_weight(weight)
        .text_color(color)
        .child(text)
}

/// Text whose right edge is at `right_edge` (in preview pixels), vertically centred on `cy`.
pub(super) fn abs_right_text(
    right_edge: f32,
    cy: f32,
    text: impl Into<SharedString>,
    size: f32,
    weight: FontWeight,
    color: Rgba,
    h: f32,
) -> Div {
    let text: SharedString = text.into();
    div()
        .absolute()
        .right(sp(PREVIEW_W - right_edge))
        .top(sp(cy - h / 2.0))
        .h(sp(h))
        .flex()
        .items_center()
        .text_size(sp(size))
        .font_weight(weight)
        .text_color(color)
        .child(text)
}

/// A value in the value font followed by a smaller dim unit, ending at `right_edge`.
pub(super) fn value_unit(right_edge: f32, cy: f32, value: impl Into<SharedString>, unit: &'static str, color: Rgba) -> Div {
    let value: SharedString = value.into();
    let gap = if unit.starts_with('%') { 2.0 } else { 4.0 };
    h_flex()
        .absolute()
        .right(sp(PREVIEW_W - right_edge))
        .top(sp(cy - 12.0))
        .h(sp(24.0))
        .items_center()
        .gap(sp(gap))
        .child(
            div()
                .text_size(sp(17.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color)
                .child(value),
        )
        .child(
            div()
                .text_size(sp(14.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(soft()))
                .mt(sp(2.0))
                .child(unit),
        )
}

pub(super) fn row_label(label: &'static str, hex: u32, cy: f32, limit: f32) -> Div {
    let inset = 6.0;
    div()
        .absolute()
        .left(sp(14.0 - inset))
        .top(sp(cy - 11.0))
        .h(sp(22.0))
        .px(sp(inset))
        .rounded(sp(6.0))
        .when(limit > 0.0, |d| d.bg(rgb(hex).opacity(0.2 * limit)))
        .flex()
        .items_center()
        .text_size(sp(15.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(hex))
        .child(label)
}

/// A slim bar filled to `frac`, as the overlay's.
pub(super) fn slim_bar(left: f32, cy: f32, w: f32, h: f32, frac: f32, hex: u32) -> Div {
    abs_box(left, cy - h / 2.0, w, h, h / 2.0, rgb(th().divider).opacity(0.7)).child(abs_box(0.0, 0.0, w * frac, h, h / 2.0, rgb(hex)))
}

/// The small square in a graph line's colour, ahead of its name.
pub(super) fn swatch(left: f32, cy: f32, hex: u32) -> Div {
    abs_box(left, cy - 4.0, 8.0, 8.0, 2.5, rgb(hex))
}

/// An area graph with a soft fill and a line, scaled to `top_value`. Sizes are in preview units.
pub(super) fn area_canvas(left: f32, top: f32, w: f32, h: f32, values: Vec<f32>, top_value: f32, hex: u32) -> gpui::AnyElement {
    lines_canvas(left, top, w, h, vec![(values, hex, 0.5)], top_value, 0.0, false)
}

/// Line graphs over the same span, scaled to `top_value`, in the overlay's livelier graph colours.
/// Each series is (values oldest first, colour, opacity at the top of the fill under its line, which fades
/// towards the bottom, 0 for none). `corner` rounds the bottom of the fills, for a graph that fills its box;
/// `scale` lets it fade in after the names of a scale, as the overlay's `SCALE_FADE`.
/// Sizes are in preview units: the scale is taken now, because the paint closure runs after the stage
/// has reset it.
pub(super) fn lines_canvas(
    left: f32,
    top: f32,
    w: f32,
    h: f32,
    series: Vec<(Vec<f32>, u32, f32)>,
    top_value: f32,
    corner: f32,
    scale: bool,
) -> gpui::AnyElement {
    let k = preview_k();
    let (pw, ph) = (w * k, h * k);
    let stroke_w = (1.75 * k).max(1.0);
    let corner = corner * k;
    canvas(
        move |_, _, _| series,
        move |bounds, series, window, _| {
            let ox = bounds.origin.x.as_f32();
            let oy = bounds.origin.y.as_f32();
            for (values, hex, fill) in series {
                if values.len() < 2 {
                    continue;
                }
                let color = rgb(hex);
                let n = (values.len() - 1) as f32;
                let pts: Vec<(f32, f32)> = values
                    .iter()
                    .enumerate()
                    .map(|(i, v)| (i as f32 / n * pw, ph - (v / top_value).clamp(0.0, 1.0) * ph))
                    .collect();
                // The line's height at any x, for the strips it fades in with, on whole pixels so that no seam
                // shows between them.
                let at = |x: f32| {
                    let i = (x / pw * n).clamp(0.0, n - 0.001);
                    let (a, b) = (pts[i as usize].1, pts[i as usize + 1].1);
                    a + (b - a) * i.fract()
                };
                let mut start = 0.0;
                if scale {
                    let strip = 4.0;
                    let strips = (68.0 * k / strip).round().max(1.0);
                    start = (ox + 120.0 * k).round() - ox;
                    for i in 0..strips as usize {
                        let alpha = (i as f32 + 0.5) / strips;
                        let (l, r) = (start - (strips - i as f32) * strip, start - (strips - 1.0 - i as f32) * strip);
                        let (from, to) = (point(px(ox + l), px(oy + at(l))), point(px(ox + r), px(oy + at(r))));
                        if fill > 0.0 {
                            let mut f = PathBuilder::fill();
                            f.move_to(point(px(ox + l), px(oy + ph)));
                            f.line_to(from);
                            f.line_to(to);
                            f.line_to(point(px(ox + r), px(oy + ph)));
                            f.close();
                            if let Ok(path) = f.build() {
                                let fade = gpui::linear_gradient(
                                    180.0,
                                    gpui::linear_color_stop(color.opacity(fill * alpha), 0.0),
                                    gpui::linear_color_stop(color.opacity(fill * alpha * 0.06), 1.0),
                                );
                                window.paint_path(path, fade);
                            }
                        }
                        let mut stroke = PathBuilder::stroke(px(stroke_w));
                        stroke.move_to(from);
                        stroke.line_to(to);
                        if let Ok(path) = stroke.build() {
                            window.paint_path(path, color.opacity(alpha));
                        }
                    }
                }
                let pts: Vec<(f32, f32)> = if scale {
                    std::iter::once((start, at(start))).chain(pts.iter().copied().filter(|p| p.0 > start)).collect()
                } else {
                    pts
                };
                if fill > 0.0 {
                    let mut f = PathBuilder::fill();
                    if scale {
                        f.move_to(point(px(ox + start), px(oy + ph)));
                    } else {
                        f.move_to(point(px(ox + corner), px(oy + ph)));
                        f.curve_to(point(px(ox), px(oy + ph - corner)), point(px(ox), px(oy + ph)));
                    }
                    for &(x, y) in &pts {
                        f.line_to(point(px(ox + x), px(oy + y)));
                    }
                    f.line_to(point(px(ox + pw), px(oy + ph - corner)));
                    f.curve_to(point(px(ox + pw - corner), px(oy + ph)), point(px(ox + pw), px(oy + ph)));
                    f.close();
                    if let Ok(path) = f.build() {
                        let fade = gpui::linear_gradient(
                            180.0,
                            gpui::linear_color_stop(color.opacity(fill), 0.0),
                            gpui::linear_color_stop(color.opacity(fill * 0.06), 1.0),
                        );
                        window.paint_path(path, fade);
                    }
                }
                let mut stroke = PathBuilder::stroke(px(stroke_w));
                stroke.move_to(point(px(ox + pts[0].0), px(oy + pts[0].1)));
                for &(x, y) in &pts[1..] {
                    stroke.line_to(point(px(ox + x), px(oy + y)));
                }
                if let Ok(path) = stroke.build() {
                    window.paint_path(path, color);
                }
            }
        },
    )
    .absolute()
    .left(sp(left))
    .top(sp(top))
    .w(sp(w))
    .h(sp(h))
    .into_any_element()
}

/// What sets the frame rate, as the overlay's `bottleneck` draws it.
fn preview_pill(cy: f32, text: &'static str, color: u32) -> Div {
    div()
        .absolute()
        .right(sp(14.0))
        .top(sp(cy - 11.0))
        .h(sp(22.0))
        .px(sp(8.0))
        .flex()
        .items_center()
        .rounded(sp(6.0))
        .bg(rgb(color).opacity(0.16))
        .text_size(sp(13.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(color))
        .child(text)
}

/// The Card as it is drawn in game, with fake data and the current config. `slides`: its rows on their way to new places,
/// `shown`: its figures on their way in and out.
pub(super) fn preview_panel(cfg: &Config, slides: &Slides<BarGroup>, shown: &Shown) -> Div {
    let opacity = cfg.opacity.clamp(OPACITY_RANGE.0, OPACITY_RANGE.1);
    let (room, seen) = (|g: BarGroup| shown.room(cfg, g), |g: BarGroup| shown.seen(cfg, g));
    let layout = shown.card(cfg);
    let (sec_top, sec_h) = (layout.section_top, layout.section);

    let mut el: Vec<gpui::AnyElement> = Vec::new();
    let semibold = FontWeight::SEMIBOLD;
    let medium = FontWeight::MEDIUM;

    // Header: render API and display mode.
    if seen(BarGroup::Api) > 0.0 {
        el.push(abs_text(14.0, 27.0, "Direct3D 12", 15.0, semibold, rgb(bright()), 24.0).opacity(seen(BarGroup::Api)).into_any_element());
    }
    if seen(BarGroup::Mode) > 0.0 {
        let mode = abs_right_text(PREVIEW_W - 14.0, 27.5, "Independent flip (VRR)", 14.0, medium, rgb(soft()), 24.0);
        el.push(mode.opacity(seen(BarGroup::Mode)).into_any_element());
    }

    // Frame section.
    el.push(
        div()
            .absolute()
            .left(sp(14.0))
            .top(sp(sec_top))
            .w(sp(PREVIEW_W - 28.0))
            .h(sp(sec_h))
            .rounded(sp(10.0))
            .bg(rgb(th().section).opacity(0.6 * opacity))
            .into_any_element(),
    );
    // The numbers sit centred in the part above the graph (see `draw` in src/main.rs).
    let graph = room(BarGroup::Graph);
    let mid = sec_top + 41.0 - 8.0 * graph;
    let frame = room(BarGroup::Frame);
    let spiked = room(BarGroup::Spike);
    let top_line = frame.max(spiked);
    let ms_row = || {
        let text = |t: &'static str, color: u32| div().text_size(sp(14.0)).font_weight(medium).text_color(rgb(color)).child(t);
        let time = h_flex()
            .opacity(seen(BarGroup::Frame))
            .items_center()
            .gap(sp(4.0))
            .mr(sp(14.0 * spiked))
            .child(div().text_size(sp(17.0)).font_weight(semibold).text_color(rgb(bright())).child("7.0"))
            .child(text("ms", soft()).mt(sp(2.0)));
        // The chip a hitch raises, so it is known by sight.
        let slowest = div()
            .opacity(seen(BarGroup::Spike))
            .px(sp(8.0))
            .rounded(sp(6.0))
            .bg(rgb(th().spike()).opacity(0.16))
            .child(text("18.0 ms", th().spike()));
        h_flex()
            .h(sp(20.0 * top_line))
            .overflow_hidden()
            .whitespace_nowrap()
            .items_center()
            .when(frame > 0.0, |d| d.child(time))
            .when(spiked > 0.0, |d| d.child(slowest))
    };
    el.push(
        h_flex()
            .absolute()
            .left(sp(26.0))
            .top(sp(mid - 29.0))
            .h(sp(58.0))
            .items_center()
            .gap(sp(16.0))
            .child(div().text_size(sp(46.0)).font_weight(FontWeight::BOLD).text_color(rgb(bright())).child(if cfg.fps_shown == FpsShown::Real { "71" } else { "142" }))
            // The sample game generates frames.
            .child(
                v_flex()
                    .when(top_line > 0.0, |d| d.child(ms_row()))
                    .when(cfg.fps_shown != FpsShown::Real, |d| {
                        d.child(
                            div()
                                .mt(sp(2.0 * top_line))
                                .h(sp(20.0))
                                .flex()
                                .items_center()
                                .text_size(sp(14.0))
                                .font_weight(medium)
                                .text_color(rgb(th().green))
                                .gap(sp(10.0))
                                .child("DLSS")
                                .when(cfg.fps_shown == FpsShown::Both, |d| d.child(h_flex().gap(sp(4.0)).child(div().text_color(rgb(bright())).child("71")).child(div().text_color(rgb(soft())).child("real fps")))),
                        )
                    }),
            )
            .into_any_element(),
    );
    // The lows: labels in one column, values lined up under each other.
    let lows = seen(BarGroup::Lows);
    if lows > 0.0 {
        for (label, value, cy) in [("1%", "98", mid - 11.0), ("0.1%", "61", mid + 11.0)] {
            el.push(
                h_flex()
                    .absolute()
                    .opacity(lows)
                    .right(sp(26.0))
                    .top(sp(cy - 10.0))
                    .h(sp(20.0))
                    .items_center()
                    .gap(sp(8.0))
                    .child(
                        div()
                            .w(sp(30.0))
                            .whitespace_nowrap()
                            .text_size(sp(14.0))
                            .font_weight(medium)
                            .text_color(rgb(soft()))
                            .mt(sp(2.0))
                            .child(label),
                    )
                    .child(
                        div()
                            .w(sp(22.0))
                            .flex()
                            .justify_end()
                            .text_size(sp(17.0))
                            .font_weight(semibold)
                            .text_color(rgb(bright()))
                            .child(value),
                    )
                    .into_any_element(),
            );
        }
    }
    if graph > 0.0 {
        let line = lines_canvas(14.0, sec_top + 68.0, 392.0, 14.0 + 46.0 * graph, vec![(fake_frame_times(), th().graph(), 0.5)], 20.2, 10.0, false);
        el.push(div().absolute().inset_0().opacity(seen(BarGroup::Graph)).child(line).into_any_element());
    }

    // Hardware rows.
    let verdict = "CPU bound";
    // Each in a strip of its own, which opens and closes with it. One that passes over the others has them make way.
    let cy = 16.0;
    let places = shown.card_places(cfg);
    let row = crate::config::CardLayout::ROW;
    let lead = slides.lead().and_then(|l| Some((l, slides.at(l)?)));
    let mut panel = el;
    for (group, to) in places {
        let mut el: Vec<gpui::AnyElement> = Vec::new();
        match group {
            BarGroup::Gpu => {
        el.push(row_label("GPU", th().gpu(), cy, 0.0).into_any_element());
        el.push(value_unit(118.0, cy, "87", "%", rgb(bright())).into_any_element());
        el.push(value_unit(202.0, cy, "5.8", "ms", rgb(bright())).into_any_element());
        el.push(value_unit(266.0, cy, "67", "°C", rgb(bright())).into_any_element());
        el.push(value_unit(330.0, cy, "248", "W", rgb(bright())).into_any_element());
        el.push(area_canvas(
            342.0,
            cy - 11.0,
            64.0,
            22.0,
            fake_usage(87.0, 5.0, 0.3),
            100.0,
            th().gpu(),
        ));
            }
            BarGroup::Cpu => {
        el.push(row_label("CPU", th().cpu(), cy, seen(BarGroup::Limit)).into_any_element());
        el.push(value_unit(118.0, cy, "64", "%", rgb(load_color(64.0))).into_any_element());
        el.push(value_unit(202.0, cy, "6.1", "ms", rgb(bright())).into_any_element());
        for (value, name, dy, color) in [("31%", "game", -7.0, bright()), ("86%", "top core", 7.0, load_color(86.0))] {
            el.push(abs_right_text(266.0, cy + dy, value, 13.0, medium, rgb(color), 20.0).into_any_element());
            el.push(abs_text(272.0, cy + dy, name, 13.0, medium, rgb(soft()), 20.0).into_any_element());
        }
        el.push(area_canvas(
            342.0,
            cy - 11.0,
            64.0,
            22.0,
            fake_usage(64.0, 8.0, 1.7),
            100.0,
            th().cpu(),
        ));
            }
            _ => {
                let (label, hex, value, total, game, frac) = if group == BarGroup::Vram {
                    ("VRAM", th().vram(), "8.6", "/ 12 GB", "5.1 GB", 8.6 / 12.0f32)
                } else {
                    ("RAM", th().ram(), "14.2", "/ 32 GB", "8.4 GB", 14.2 / 32.0f32)
                };
        el.push(row_label(label, hex, cy, 0.0).into_any_element());
        el.push(abs_right_text(118.0, cy, value, 17.0, semibold, rgb(bright()), 24.0).into_any_element());
        el.push(abs_text(124.0, cy + 1.4, total, 14.0, medium, rgb(soft()), 20.0).into_any_element());
        el.push(abs_right_text(266.0, cy, game, 14.0, medium, rgb(bright()), 20.0).into_any_element());
        el.push(abs_text(272.0, cy, "game", 14.0, medium, rgb(soft()), 20.0).into_any_element());
        el.push(slim_bar(342.0, cy, 64.0, 4.0, frac, hex).into_any_element());
            }
        }
        let (open, at) = (room(group), to + slides.offset(group));
        let under = lead.filter(|l| l.0 != group).map_or(1.0, |l| beneath((l.1, row), (at, row)));
        let strip = div().absolute().left_0().top(sp(layout.first_row - 16.0 + at)).w_full().h(sp(row * open)).opacity(seen(group) * under);
        panel.push(strip.when(open < 1.0, |d| d.overflow_hidden()).children(el).into_any_element());
    }
    let mut el = panel;

    // Footer.
    let [latency, limit] = [BarGroup::Latency, BarGroup::Limit].map(|g| (room(g), seen(g)));
    if latency.0.max(limit.0) > 0.0 {
        let footer_cy = layout.footer;
        let figure = |label: &'static str, value: &'static str, color: u32, (open, seen): (f32, f32)| {
            let text = |t: &'static str, size: f32, color: u32| div().text_size(sp(size)).font_weight(medium).text_color(rgb(color)).child(t);
            // As wide as its letters (0.6 em each) and spaces while it opens and closes, and as it is after that.
            let wide = (label.len() + value.len() + 2) as f32 * 14.0 * 0.6 + 12.0;
            h_flex()
                .flex_none()
                .whitespace_nowrap()
                .items_center()
                .gap(sp(8.0))
                .mr(sp(12.0 * open))
                .opacity(seen)
                .when(open < 1.0, |d| d.w(sp(wide * open)).overflow_hidden())
                .child(text(label, 14.0, soft()))
                .child(h_flex().items_center().gap(sp(4.0)).child(text(value, 14.0, color)).child(text("ms", 14.0, soft())))
        };
        el.push(
            h_flex()
                .absolute()
                .left(sp(14.0))
                .top(sp(footer_cy - 12.0))
                .h(sp(24.0))
                .items_center()
                .when(latency.0 > 0.0, |d| d.child(figure("Latency", "12.3", bright(), latency)))
                .into_any_element(),
        );
        if limit.1 > 0.0 {
            el.push(
                preview_pill(footer_cy, verdict, th().cpu()).opacity(limit.1).into_any_element(),
            );
        }
    }

    div()
        .relative()
        .w(sp(PREVIEW_W))
        .h(sp(layout.height))
        .overflow_hidden()
        .rounded(sp(PANEL_RADIUS))
        .bg(rgb(th().panel).opacity(opacity))
        .shadow_lg()
        .text_color(rgb(bright()))
        .font_family("Maple Mono NF")
        .children(el)
}

/// Text whose right edge is `right` preview pixels from the right edge of its widget.
pub(super) fn abs_right(right: f32, cy: f32, text: impl Into<SharedString>, size: f32, weight: FontWeight, color: Rgba, h: f32) -> Div {
    let text: SharedString = text.into();
    div()
        .absolute()
        .right(sp(right))
        .top(sp(cy - h / 2.0))
        .h(sp(h))
        .flex()
        .items_center()
        .text_size(sp(size))
        .font_weight(weight)
        .text_color(color)
        .child(text)
}

/// A filled box in preview units.
pub(super) fn abs_box(left: f32, top: f32, w: f32, h: f32, radius: f32, color: Rgba) -> Div {
    div().absolute().left(sp(left)).top(sp(top)).w(sp(w)).h(sp(h)).rounded(sp(radius)).bg(color)
}

/// A wobbly sample series around `base`, `n` points long.
pub(super) fn wave(n: usize, base: f32, amp: f32, seed: f32) -> Vec<f32> {
    (0..n)
        .map(|i| {
            let t = i as f32;
            (base + amp * (t * 0.21 + seed).sin() + amp * 0.5 * (t * 0.77 + seed * 2.3).sin()).max(0.0)
        })
        .collect()
}

/// The background and title row the widgets share. An empty title leaves the row to the
/// caller (the latency widget puts the GPU and CPU there).
pub(super) fn widget_shell(cfg: &Config, (w, h): (f32, f32), title: &'static str, right: Option<(&'static str, u32)>, el: Vec<gpui::AnyElement>) -> Div {
    let opacity = cfg.opacity.clamp(OPACITY_RANGE.0, OPACITY_RANGE.1);
    let medium = FontWeight::MEDIUM;
    div()
        .relative()
        .w(sp(w))
        .h(sp(h))
        .rounded(sp(PANEL_RADIUS))
        .bg(rgb(th().panel).opacity(opacity))
        .shadow_lg()
        .text_color(rgb(bright()))
        .font_family("Maple Mono NF")
        .when(!title.is_empty(), |d| d.child(abs_text(14.0, 24.0, title, 15.0, FontWeight::SEMIBOLD, rgb(bright()), 24.0)))
        .when_some(right, |d, (s, c)| d.child(abs_right(14.0, 24.0, s, 14.0, medium, rgb(c), 20.0)))
        .children(el)
}

/// A run of text pieces (text, size, colour) starting at `left`, centred on `cy`, `gap` apart.
pub(super) fn text_run(left: f32, cy: f32, gap: f32, pieces: Vec<(String, f32, u32)>) -> gpui::AnyElement {
    h_flex()
        .absolute()
        .left(sp(left))
        .top(sp(cy - 12.0))
        .h(sp(24.0))
        .items_center()
        .gap(sp(gap))
        .children(pieces.into_iter().map(|(s, size, c)| {
            div()
                .text_size(sp(size))
                .font_weight(if size > 14.0 { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                .text_color(rgb(c))
                .child(s)
        }))
        .into_any_element()
}

/// The frame pacing widget as drawn in game (see `draw_pacing` in src/main.rs), with sample data.
pub(super) fn preview_pacing(cfg: &Config) -> Div {
    let (w, h) = PACING_SIZE;
    let medium = FontWeight::MEDIUM;
    let s = |t: &str, size: f32, c: u32| (t.to_string(), size, c);
    let mut el: Vec<gpui::AnyElement> = Vec::new();
    // The average and how long it covers, the lows beside it, then the row of figures.
    el.push(text_run(14.0, 68.0, 8.0, vec![s("141.8", 26.0, bright())]));
    el.push(abs_text(100.0, 72.0, "avg fps", 14.0, medium, rgb(soft()), 20.0).into_any_element());
    el.push(abs_text(14.0, 93.0, "last 47 seconds", 14.0, medium, rgb(soft()), 20.0).into_any_element());
    for (label, value, ratio, cy) in [("1% low", "128.4", 0.905f32, 66.0f32), ("0.1% low", "97.1", 0.685, 92.0)] {
        el.push(abs_text(204.0, cy, label, 14.0, medium, rgb(soft()), 20.0).into_any_element());
        el.push(slim_bar(282.0, cy, w - 14.0 - 64.0 - 282.0, 5.0, ratio, th().pacing_graph()).into_any_element());
        el.push(abs_right(14.0, cy, value, 15.0, FontWeight::SEMIBOLD, rgb(bright()), 20.0).into_any_element());
    }
    let stats = [("Frame time", "7.05", "ms"), ("Latency", "13.5", "ms"), ("Stutter", "0.2", "%"), ("Anim error", "0.3", "ms"), ("Dropped", "0", "/s")];
    for (i, (name, value, unit)) in stats.into_iter().enumerate() {
        let x = 14.0 + i as f32 * (w - 28.0) / 5.0;
        el.push(abs_text(x, 124.0, name, 14.0, medium, rgb(soft()), 20.0).into_any_element());
        el.push(text_run(x, 144.0, 4.0, vec![s(value, 15.0, bright()), s(unit, 14.0, soft())]));
    }
    // The last 2 seconds on a scale of at least twice the target, filling
    // their box, with round times inside it.
    let panel = (14.0, 168.0, w - 14.0 - 88.0 - 8.0 - 14.0, 114.0); // left, top, width, height
    el.push(abs_box(panel.0, panel.1, panel.2, panel.3, 10.0, rgb(th().section).opacity(0.6 * cfg.opacity)).into_any_element());
    let top = 16.5;
    for v in [3.0f32, 6.0, 9.0, 12.0, 15.0] {
        let cy = panel.1 + panel.3 * (1.0 - v / top);
        el.push(abs_box(panel.0 + 60.0, cy, panel.2 - 60.0, 1.0, 0.0, rgb(th().divider).opacity(0.6)).into_any_element());
        el.push(abs_text(panel.0 + 12.0, cy, format!("{v:.0} ms"), 13.0, medium, rgb(soft()), 18.0).into_any_element());
    }
    let mut frames = vec![7.05f32; 120];
    frames[40] = 7.3;
    frames[92] = 6.8;
    el.push(lines_canvas(panel.0, panel.1, panel.2, panel.3, vec![(frames, th().pacing_graph(), 0.5)], top, 10.0, true));
    for (i, (label, load, hex)) in [("GPU", 41.0f32, th().gpu()), ("CPU", 16.0, th().cpu())].into_iter().enumerate() {
        let cx = panel.0 + panel.2 + 8.0 + 22.0 + i as f32 * 44.0;
        let (top_y, bar_h) = (panel.1 + 24.0, panel.3 - 48.0);
        el.push(abs_box(cx - 4.0, top_y, 8.0, bar_h, 4.0, rgb(th().divider).opacity(0.7)).into_any_element());
        let fill = bar_h * load / 100.0;
        el.push(abs_box(cx - 4.0, top_y + bar_h - fill, 8.0, fill, 4.0, rgb(hex)).into_any_element());
        for (text, cy, size, c) in [(format!("{load:.0}%"), panel.1 + 9.0, 14.0, bright()), (label.to_string(), panel.1 + panel.3 - 9.0, 14.0, soft())] {
            el.push(
                div()
                    .absolute()
                    .left(sp(cx - 22.0))
                    .top(sp(cy - 10.0))
                    .w(sp(44.0))
                    .h(sp(20.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(sp(size))
                    .font_weight(medium)
                    .text_color(rgb(c))
                    .child(text)
                    .into_any_element(),
            );
        }
    }
    el.push(text_run(14.0, 304.0, 6.0, vec![s("Variation", 14.0, soft()), s("0.2", 14.0, bright()), s("ms", 14.0, soft()), s("± 0.0 frames", 14.0, soft())]));
    el.push(text_run_right(14.0, 304.0, vec![s("Last 2 seconds", 14.0, soft()), s("141.8", 14.0, bright()), s("fps", 14.0, soft())]));
    // Title row: the API, how frames reach the screen and the present latency, spaced apart.
    el.push(
        h_flex()
            .absolute()
            .right(sp(14.0))
            .top(sp(12.0))
            .h(sp(24.0))
            .items_center()
            .gap(sp(16.0))
            .text_size(sp(14.0))
            .font_weight(medium)
            .text_color(rgb(soft()))
            .children(["Direct3D 12", "Independent flip (VRR)"])
            .into_any_element(),
    );
    widget_shell(cfg, (w, h), "Frame pacing", None, el)
}

/// The GPU or CPU with the frame rate it could reach, as in the latency widget's header.
pub(super) fn preview_part(name: &'static str, fps: &'static str, color: u32) -> Div {
    h_flex()
        .h(sp(22.0))
        .items_center()
        .font_weight(FontWeight::MEDIUM)
        .child(div().size(sp(8.0)).rounded(sp(2.5)).bg(rgb(color)))
        .child(div().ml(sp(8.0)).text_size(sp(14.0)).text_color(rgb(soft())).child(name))
        .child(div().ml(sp(10.0)).text_size(sp(15.0)).font_weight(FontWeight::SEMIBOLD).child(fps))
        .child(div().ml(sp(4.0)).mt(sp(1.0)).text_size(sp(14.0)).text_color(rgb(soft())).child("fps"))
}

/// The latency widget as drawn in game (see `draw_latency` in src/main.rs), with sample data.
pub(super) fn preview_latency(cfg: &Config) -> Div {
    let (w, h) = LATENCY_SIZE;
    let medium = FontWeight::MEDIUM;
    let mut el: Vec<gpui::AnyElement> = Vec::new();
    el.push(
        h_flex()
            .absolute()
            .left(sp(14.0))
            .top(sp(13.0))
            .gap(sp(24.0))
            .child(preview_part("RTX 4070 SUPER", "538", th().gpu()))
            .child(preview_part("AMD Ryzen 7 3700X", "1667", th().cpu()))
            .into_any_element(),
    );
    let plot = (14.0, 46.0, w - 14.0, 238.0); // left, top, right, bottom
    let (pw, ph, top) = (plot.2 - plot.0, plot.3 - plot.1, 3.25);
    el.push(abs_box(plot.0, plot.1, pw, ph, 10.0, rgb(th().section).opacity(0.6 * cfg.opacity)).into_any_element());
    let y = |v: f32| plot.3 - v / top * ph;
    for v in [0.5f32, 1.0, 1.5, 2.0, 2.5, 3.0] {
        el.push(abs_box(plot.0 + 60.0, y(v), pw - 60.0, 1.0, 0.0, rgb(th().divider).opacity(0.6)).into_any_element());
    }
    // Where the time goes: to the screen, the CPU and the GPU, in their colours from the figures.
    let series = vec![
        (wave(188, 1.39, 0.08, 5.0), th().to_screen(), 0.0),
        (wave(188, 0.6, 0.04, 3.0), th().cpu(), 0.22),
        (wave(188, 1.86, 0.08, 4.0), th().gpu(), 0.3),
    ];
    el.push(lines_canvas(plot.0, plot.1, pw, ph, series, top, 10.0, true));
    for v in [0.5f32, 1.0, 1.5, 2.0, 2.5, 3.0] {
        el.push(abs_text(plot.0 + 12.0, y(v), format!("{v:.1} ms"), 13.0, medium, rgb(soft()), 18.0).into_any_element());
    }
    // The verdict on the right of the header row.
    el.push(
        preview_pill(24.0, "GPU bound", th().gpu()).into_any_element(),
    );
    // The numbers under the graph, each after its line's colour.
    let gutter = 36.0;
    let cw = (w - 28.0 - 2.0 * gutter) / 3.0;
    let cells = [
        ("Simulation", th().simulation(), "0.25"),
        ("Render submit", th().submit(), "0.24"),
        ("Present", th().present(), "0.11"),
        ("To screen", th().to_screen(), "1.39"),
        ("GPU busy", th().gpu(), "1.86"),
        ("CPU busy", th().cpu(), "0.60"),
        ("GPU latency", th().gpu_latency(), "0.62"),
        ("Total latency", bright(), "1.91"),
        ("PC latency", th().comment, "24.70"),
    ];
    for (i, (name, color, v)) in cells.into_iter().enumerate() {
        let (x0, cy) = (14.0 + (i % 3) as f32 * (cw + gutter), 268.0 + (i / 3) as f32 * 24.0);
        el.push(swatch(x0, cy, color).into_any_element());
        el.push(abs_text(x0 + 16.0, cy, name, 14.0, medium, rgb(soft()), 20.0).into_any_element());
        el.push(text_run_right(w - (x0 + cw), cy, vec![(v.to_string(), 14.0, bright()), ("ms".to_string(), 14.0, soft())]));
    }
    // The latency's parts as one bar, as in game: its ends round, no gaps.
    let parts = [("Simulation", th().simulation(), 0.25f32), ("Render submit", th().submit(), 0.24), ("Present", th().present(), 0.11), ("To screen", th().to_screen(), 1.39)];
    let sum: f32 = parts.iter().map(|p| p.2).sum();
    let last = parts.len() - 1;
    let mut bx = 14.0;
    for (i, (_, color, v)) in parts.into_iter().enumerate() {
        let bw = v / sum * (w - 28.0);
        let segment = abs_box(bx, 340.0, bw, 8.0, 0.0, rgb(color))
            .when(i == 0, |d| d.rounded_l(sp(4.0)))
            .when(i == last, |d| d.rounded_r(sp(4.0)));
        el.push(segment.into_any_element());
        bx += bw;
    }
    widget_shell(cfg, (w, h), "", None, el)
}

/// Like `text_run`, but ending `right` from the widget's right edge.
pub(super) fn text_run_right(right: f32, cy: f32, pieces: Vec<(String, f32, u32)>) -> gpui::AnyElement {
    h_flex()
        .absolute()
        .right(sp(right))
        .top(sp(cy - 12.0))
        .h(sp(24.0))
        .items_center()
        .gap(sp(4.0))
        .children(pieces.into_iter().map(|(s, size, c)| {
            div().text_size(sp(size)).font_weight(FontWeight::MEDIUM).text_color(rgb(c)).child(s)
        }))
        .into_any_element()
}
