//! The settings window's controls: switches, rows, icons, the title bar and hover fades.

use super::*;
use crate::shown::smoothstep;

pub(super) const CLOSE_HOVER: u32 = 0xe81123;
pub(super) const WHITE: u32 = 0xffffff;

/// `a` mixed with `b`: all of `a` at 0, all of `b` at 1.
pub(super) fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba {
    Rgba { r: a.r + (b.r - a.r) * t, g: a.g + (b.g - a.g) * t, b: a.b + (b.b - a.b) * t, a: a.a + (b.a - a.a) * t }
}

/// How long a hover takes to fade in or out.
pub(super) const HOVER_MS: u64 = 150;

/// An element the pointer has touched: which way it is fading, where from, and since when. A fade that
/// is turned round part way starts from where it had got to, so the colour never jumps.
#[derive(Clone, Copy)]
pub(super) struct Hover {
    pub(super) on: bool,
    pub(super) from: f32,
    pub(super) since: std::time::Instant,
}

pub(super) fn smooth(t: f32) -> f32 {
    // Ease-out: most of the change comes at once, then it settles. An ease-in-out starts slowly and reads as lag.
    let t = 1.0 - t.clamp(0.0, 1.0);
    1.0 - t * t * t
}

impl Hover {
    /// How far into the hot colour it is now, 0 to 1.
    pub(super) fn level(&self) -> f32 {
        let t = self.since.elapsed().as_secs_f32() / (HOVER_MS as f32 / 1000.0);
        self.from + (self.on as u8 as f32 - self.from) * smooth(t)
    }

    /// The state after the pointer enters (`on`) or leaves, given the one before.
    pub(super) fn turned(prev: Option<Hover>, on: bool) -> Hover {
        Hover { on, from: prev.map_or(0.0, |p| p.level()), since: std::time::Instant::now() }
    }
}

/// A colour that fades between `rest` and `hot` as the pointer enters and leaves `el`, `apply` setting it
/// (its background, an icon's colour). `hover` is what `Settings::hovers` holds for the element: None until
/// the pointer has first touched it, so nothing animates when the window opens. The colour is worked out
/// from the clock on every draw (see `Settings::render`, which keeps drawing while a fade runs): an
/// animation element keyed per hover would restart the element's state, and with it the click, each time.
pub(super) fn hover_fade<E: IntoElement + 'static>(el: E, hover: Option<Hover>, rest: Rgba, hot: Rgba, apply: impl Fn(E, Rgba) -> E) -> gpui::AnyElement {
    let level = hover.map_or(0.0, |h| h.level());
    apply(el, mix(rest, hot, level)).into_any_element()
}

/// One setting: its icon tile in its colour and its name, with its control at the right.
pub(super) fn setting_row(symbol: &'static str, color: u32, title: &'static str, control: impl IntoElement) -> Div {
    h_flex()
        .py(px(8.0))
        .gap(px(10.0))
        .items_center()
        .child(chip(symbol, color))
        .child(
            v_flex()
                .flex_1()
                .min_w(px(0.0))
                .child(div().text_size(px(13.0)).font_weight(FontWeight::MEDIUM).text_color(rgb(th().text)).child(title))
        )
        .child(control)
}

/// Colours the scrollbar from the theme and keeps it visible instead of hiding it when idle.
pub(super) fn style_scrollbar(cx: &mut App) {
    Theme::update(cx, |theme| {
        theme.scrollbar_mode = gpui_component::scroll::ScrollbarMode::Always;
        theme.scrollbar = rgb(th().line_soft).opacity(0.4).into();
        theme.scrollbar_thumb = rgb(th().muted).opacity(0.75).into();
        theme.scrollbar_thumb_hover = rgb(th().accent).into();
    });
}

/// Kasumi's icon in the current theme's colours, drawn as SVG.
pub(super) fn app_icon() -> std::sync::Arc<gpui::Image> {
    static ICON: std::sync::Mutex<Option<((u32, u32), std::sync::Arc<gpui::Image>)>> = std::sync::Mutex::new(None);
    let key = crate::icon::colors();
    let mut slot = ICON.lock().unwrap();
    match &*slot {
        Some((k, image)) if *k == key => image.clone(),
        _ => {
            let image = std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Svg, crate::icon::svg().into_bytes()));
            *slot = Some((key, image.clone()));
            image
        }
    }
}

/// One caption button. Windows runs the click itself through the control area.
pub(super) fn caption_button(id: &'static str, name: &'static str, area: WindowControlArea, close: bool, width: f32) -> impl IntoElement {
    let glyph = 16.0;
    div()
        .id(id)
        .debug_selector(move || id.to_string())
        .group(id)
        .flex_none()
        .w(px(width))
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .window_control_area(area)
        .when(close, |d| d.hover(|s| s.bg(rgb(CLOSE_HOVER))))
        .when(!close, |d| d.hover(|s| s.bg(rgb(th().surface))))
        .child(icon(name, glyph, th().muted).group_hover(id, move |s| s.text_color(rgb(if close { WHITE } else { th().text }))))
}

/// The title bar: the name with its version and the space after it are the drag area. `update` comes behind the version while
/// there is an update, and `preview` before the caption buttons. The drag area never overlaps a button, because GPUI uses the
/// first control area hit.
pub(super) fn title_bar(update: Option<impl IntoElement>, preview: impl IntoElement) -> Div {
    let cap_w = 46.0;
    let logo_px = 20.0;
    h_flex()
        .debug_selector(|| "titlebar".to_string())
        .flex_none()
        .w_full()
        .h(px(TITLEBAR_H))
        .bg(rgb(th().bg_deep))
        .border_b_1()
        .border_color(rgb(th().line_soft))
        .child(
            h_flex()
                .id("title-drag")
                .debug_selector(|| "title-drag".to_string())
                .flex_none()
                .h_full()
                .pl(px(16.0))
                .pr(px(2.0))
                .items_center()
                .window_control_area(WindowControlArea::Drag)
                .gap(px(10.0))
                .child(
                    div()
                        .debug_selector(|| "title-logo".to_string())
                        .flex_none()
                        .size(px(logo_px))
                        .rounded(px(4.0))
                        .overflow_hidden()
                        .child(
                            gpui::img(app_icon())
                                .flex_none()
                                .size(px(logo_px))
                                .object_fit(gpui::ObjectFit::Contain),
                        ),
                )
                .child(
                    h_flex()
                        .gap(px(6.0))
                        .items_center()
                        // One size for both, so they stand on one baseline.
                        .text_size(px(13.0))
                        .line_height(px(20.0))
                        .child(div().debug_selector(|| "title-name".to_string()).flex_none().font_weight(FontWeight::SEMIBOLD).text_color(rgb(th().text)).child("Kasumi"))
                        .child(
                            div()
                                .debug_selector(|| "title-version".to_string())
                                .flex_none()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(th().faint))
                                .child(super::updates::short_version(env!("CARGO_PKG_VERSION"))),
                        ),
                ),
        )
        .children(update)
        .child(div().id("title-drag-rest").flex_1().min_w(px(0.0)).h_full().window_control_area(WindowControlArea::Drag))
        .child(preview)
        .child(caption_button("caption-min", "minimize", WindowControlArea::Min, false, cap_w))
        .child(caption_button("caption-close", "close", WindowControlArea::Close, true, cap_w))
}

/// How long the preview takes to slide in or out.
pub(super) const SLIDE: Duration = Duration::from_millis(260);

/// A pill switch in `color`, `at` its way from off (0) to on (1): the knob slides across, longer while it is on the move, and the
/// colour goes with it. The overlay's own switch (`power`) is red while off, and a check is drawn on its knob as
/// it comes on. A click passes through to the row around it, which toggles the setting.
pub(super) fn switch(color: u32, power: bool, at: f32) -> Div {
    const TRACK_W: f32 = 34.0;
    const KNOB: f32 = 14.0;
    const INSET: f32 = 3.0;
    let on = smoothstep(at);
    let longer = 24.0 * on * (1.0 - on);
    let left = INSET + on * (TRACK_W - KNOB - 2.0 * INSET - longer);
    let (off_track, off_knob) = if power { (rgb(th().red).opacity(0.3), th().red) } else { (rgb(th().divider), th().muted) };
    div()
        .relative()
        .flex_none()
        .w(px(TRACK_W))
        .h(px(20.0))
        .rounded_full()
        .bg(off_track)
        .when(on > 0.0, |d| d.child(div().absolute().left_0().top_0().h_full().w(px(left + KNOB + longer + INSET)).rounded_full().bg(rgb(color).opacity(on))))
        .child(
            div()
                .absolute()
                .top(px(INSET))
                .left(px(left))
                .w(px(KNOB + longer))
                .h(px(KNOB))
                .rounded_full()
                .bg(mix(rgb(off_knob), rgb(th().bg_deep), on))
                .when(power && at > 0.5, |d| {
                    let drawn = div().absolute().right(px(2.0)).top(px(2.0)).size(px(10.0));
                    d.child(drawn.child(div().h_full().w(px(20.0 * (at - 0.5))).overflow_hidden().child(icon("check", 10.0, color))))
                }),
        )
}

/// Kasumi's icons: Lucide outline icons (ISC licence, assets/icons/LICENSE-LUCIDE.txt), built into
/// the program and served to GPUI as `icons/<name>.svg`.
pub(super) struct Icons;

macro_rules! lucide {
    ($($name:literal),+ $(,)?) => {
        &[$((concat!("icons/", $name, ".svg"), include_bytes!(concat!("../../assets/icons/", $name, ".svg")))),+]
    };
}

pub(super) const ICON_FILES: &[(&str, &[u8])] = lucide![
    "layout-dashboard", "sliders-horizontal", "chart-line", "activity", "timer", "droplet", "palette",
    "keyboard", "rotate-ccw", "power",
    "chevron-down", "chevrons-up-down", "chevron-right", "chevron-left", "check", "minus", "x", "grip-vertical", "gamepad-2", "pin", "square", "server", "package", "package-plus", "package-x", "package-open", "package-question-mark", "refresh-cw",
    // Kasumi's own, drawn like the others.
    "shape-card", "shape-bar", "update-arrow", "resize-right", "resize-left", "panel-frame", "panel-divider", "panel-arrow", "panel-drawer",
];

impl gpui::AssetSource for Icons {
    fn load(&self, path: &str) -> gpui::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        Ok(ICON_FILES.iter().find(|(p, _)| *p == path).map(|(_, bytes)| std::borrow::Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(ICON_FILES.iter().filter(|(p, _)| p.starts_with(path)).map(|(p, _)| SharedString::from(*p)).collect())
    }
}

/// The Lucide file for one of the window's icon names.
pub(super) fn icon_path(name: &'static str) -> &'static str {
    match name {
        "dashboard" => "icons/layout-dashboard.svg",
        "tune" => "icons/sliders-horizontal.svg",
        "monitoring" => "icons/chart-line.svg",
        "show_chart" => "icons/activity.svg",
        "timer" => "icons/timer.svg",
        "opacity" => "icons/droplet.svg",
        "palette" => "icons/palette.svg",
        "keyboard" => "icons/keyboard.svg",
        "restart_alt" | "reset" => "icons/rotate-ccw.svg",
        "panel-frame" => "icons/panel-frame.svg",
        "panel-divider" => "icons/panel-divider.svg",
        "panel-arrow" => "icons/panel-arrow.svg",
        "panel-drawer" => "icons/panel-drawer.svg",
        "power" => "icons/power.svg",
        "chevron_down" => "icons/chevron-down.svg",
        "chevron_left" => "icons/chevron-left.svg",
        "cycle" => "icons/chevrons-up-down.svg",
        "chevron_right" => "icons/chevron-right.svg",
        "square" => "icons/square.svg",
        "check" => "icons/check.svg",
        "package" => "icons/package.svg",
        "package-plus" => "icons/package-plus.svg",
        "package-x" => "icons/package-x.svg",
        "package-open" => "icons/package-open.svg",
        "package-question" => "icons/package-question-mark.svg",
        "refresh" => "icons/refresh-cw.svg",
        "minimize" => "icons/minus.svg",
        "close" => "icons/x.svg",
        "update_arrow" => "icons/update-arrow.svg",
        "grip" => "icons/grip-vertical.svg",
        "game" => "icons/gamepad-2.svg",
        "pin" => "icons/pin.svg",
        "server" => "icons/server.svg",
        "shape-card" => "icons/shape-card.svg",
        "shape-bar" => "icons/shape-bar.svg",
        "resize-right" => "icons/resize-right.svg",
        "resize-left" => "icons/resize-left.svg",
        _ => "icons/chart-line.svg",
    }
}

/// An outline icon, `size` px, in a theme colour.
pub(super) fn icon(name: &'static str, size: f32, color: u32) -> gpui::Svg {
    gpui::svg().path(icon_path(name)).flex_none().size(px(size)).text_color(rgb(color))
}

/// A vertical scrollbar laid over its parent (which must be relative), bound to `handle`, shown only
/// while the pointer is over it, so it takes no room.
pub(super) fn scrollbar_overlay(id: &'static str, handle: &gpui::ScrollHandle) -> Div {
    div().absolute().inset_0().child(
        gpui_component::scroll::Scrollbar::vertical(handle)
            .id(id)
            .viewport_from_layout()
            .mode(gpui_component::scroll::ScrollbarMode::Hover),
    )
}

/// A group of settings on the Settings page: a card with the group's icon and name over its rows.
pub(super) fn group(symbol: &'static str, color: u32, title: &'static str, content: impl IntoElement) -> Div {
    v_flex()
        .px(px(12.0))
        .pt(px(10.0))
        .pb(px(8.0))
        .gap(px(8.0))
        .rounded(px(RADIUS))
        .bg(rgb(th().line_soft))
        .child(
            h_flex()
                .gap(px(10.0))
                .items_center()
                .child(chip(symbol, color))
                .child(div().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(th().text)).child(title)),
        )
        .child(content)
}

/// A two-way switch whose highlight slides to the picked side. `k` names it in `Settings::switch_moved`;
/// `moved` lets it slide (not on opening).
pub(super) fn slide_switch(k: usize, labels: [&'static str; 2], on: usize, moved: bool, pick: fn(&mut Settings, usize), cx: &mut Context<Settings>) -> gpui::AnyElement {
    let to = on as f32 * 0.5;
    let from = 0.5 - to;
    let mark = div().absolute().top_0().bottom_0().w(gpui::relative(0.5)).rounded(px(5.0)).bg(rgb(th().line)).shadow_sm();
    let mark = if moved {
        mark.with_animation(
            ("switch-mark", k * 2 + on),
            Animation::new(Duration::from_millis(220)).with_easing(ease_out_quint()),
            move |d, t| d.left(gpui::relative(from + (to - from) * t)),
        )
        .into_any_element()
    } else {
        mark.left(gpui::relative(to)).into_any_element()
    };
    let option = |i: usize, label: &'static str| {
        let active = i == on;
        h_flex()
            .id(("switch", k * 2 + i))
            .flex_1()
            .h_full()
            .items_center()
            .justify_center()
            .text_size(px(12.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(if active { th().text } else { th().muted }))
            .when(!active, |d| d.cursor_pointer().hover(|s| s.text_color(rgb(th().text))))
            .child(label)
            .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                if i != on {
                    this.switch_moved[k] = true;
                    pick(this, i);
                    this.save();
                }
                cx.notify();
            }))
    };
    div()
        .h(px(26.0))
        .p(px(3.0))
        .rounded(px(8.0))
        .bg(rgb(th().bg_deep))
        .child(
            div()
                .relative()
                .size_full()
                .child(mark)
                .child(h_flex().relative().size_full().child(option(0, labels[0])).child(option(1, labels[1]))),
        )
        .into_any_element()
}

/// One figure of a list as a row in its colour: its tick and its name, and
/// at its end a grip on one that can be dragged. Quiet while it doesn't show. `level` is how far it is drawn ticked and `grip` how
/// far its grip is out (0 to 1), in between after a click and while the shape changes. The caller makes the click flip it.
pub(super) fn tick_row(id: impl Into<gpui::ElementId>, name: &'static str, hex: u32, level: f32, grip: f32) -> gpui::Stateful<Div> {
    h_flex()
        .id(id)
        .h(px(32.0))
        .pl(px(10.0))
        .relative()
        .pr(px(6.0 + 20.0 * grip))
        .gap(px(9.0))
        .items_center()
        .rounded(px(6.0))
        .cursor_pointer()
        .bg(mix(rgb(th().bg_deep).opacity(0.6), rgb(hex).opacity(0.12), level))
        // Changes along with the tick, as the pointer is on the row it clicks.
        .hover(move |s| s.bg(mix(rgb(th().bg_deep), rgb(hex).opacity(0.2), level)))
        .child(
            div()
                .flex_none()
                .size(px(14.0))
                .rounded(px(4.0))
                .relative()
                .border_1()
                .border_color(mix(rgb(th().faint), rgb(hex), level))
                // The colour grows from the middle to the edges, then the check is drawn on it from left to right.
                .when(level > 0.0, |d| {
                    let (fill, drawn) = (14.0 * (0.4 + 0.6 * (level / 0.7).min(1.0)), ((level - 0.35) / 0.65).max(0.0));
                    let inset = (14.0 - fill) / 2.0 - 1.0;
                    d.child(div().absolute().left(px(inset)).top(px(inset)).size(px(fill)).rounded(px(4.0)).bg(rgb(hex).opacity((level / 0.5).min(1.0))))
                        .child(div().absolute().left(px(1.0)).top(px(1.0)).h(px(10.0)).w(px(10.0 * drawn)).overflow_hidden().child(icon("check", 10.0, th().bg_deep)))
                }),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(12.5))
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis()
                .font_weight(FontWeight::MEDIUM)
                .text_color(mix(rgb(th().muted), rgb(th().text), level))
                .child(name),
        )
        // Out of the line of what is in the row, so that the boxes a caller adds stand before it.
        .when(grip > 0.0, |d| d.child(div().absolute().right(px(8.0)).top(px(9.0)).h(px(14.0)).overflow_hidden().w(px(14.0 * grip)).opacity(grip).child(icon("grip", 14.0, th().faint))))
}

/// The small boxes just clicked: what each showed before, and since when it shows something else.
#[derive(Default)]
pub(super) struct Flips(std::collections::HashMap<&'static str, (&'static str, std::time::Instant)>);

/// How long a small box takes to change.
const FLIP: Duration = Duration::from_millis(200);

impl Flips {
    pub(super) fn start(&mut self, id: &'static str, before: &'static str) {
        self.0.insert(id, (before, std::time::Instant::now()));
    }

    /// What `id` showed before and how far it has changed (0 to 1), while it does.
    pub(super) fn of(&self, id: &str) -> Option<(&'static str, f32)> {
        let (before, since) = self.0.get(id)?;
        let t = since.elapsed().as_secs_f32() / FLIP.as_secs_f32();
        (t < 1.0).then(|| (*before, smooth(t)))
    }

    /// Whether any needs another draw: one past its end, so it settles.
    pub(super) fn moving(&self) -> bool {
        self.0.values().any(|(_, since)| since.elapsed() < FLIP + Duration::from_millis(40))
    }
}

/// How wide that box is: its longest word and the arrows beside it.
pub(super) const VALUE_W: f32 = 68.0;

/// What a figure counts, in a small box on its row: a click takes the next one, which rolls in from below as the last one
/// leaves. `id` names it.
pub(super) fn value_box(id: &'static str, value: &'static str, hex: u32, flip: fn(&mut Config), flips: &Flips, cx: &mut Context<Settings>) -> gpui::Stateful<Div> {
    const H: f32 = 22.0;
    let line = |text: &'static str, down: f32, seen: f32| div().absolute().left_0().right(px(13.0)).top(px(down * H * 0.7)).h(px(H)).flex().items_center().justify_center().opacity(seen).child(text);
    let turning = flips.of(id);
    let t = turning.map_or(1.0, |(_, t)| t);
    div()
        .id(id)
        .debug_selector(move || id.to_string())
        .flex_none()
        .relative()
        .overflow_hidden()
        .w(px(VALUE_W))
        .h(px(H))
        .rounded(px(5.0))
        .bg(rgb(hex).opacity(0.18))
        .hover(move |s| s.bg(rgb(hex).opacity(0.3)))
        .text_size(px(11.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(hex))
        .children(turning.map(|(before, t)| line(before, -t, 1.0 - t)))
        .child(line(value, 1.0 - t, t))
        // Says that a click takes the next one.
        .child(div().absolute().right(px(5.0)).top(px((H - 11.0) / 2.0)).opacity(0.7).child(icon("cycle", 11.0, hex)))
        // Nor is the row dragged by it.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
            // Not the row's click, which switches the figure off.
            cx.stop_propagation();
            this.flips.start(id, value);
            flip(&mut this.cfg);
            this.save();
            cx.notify();
        }))
}

/// "Change" and an arrow, at the right of what opens a picker.
pub(super) fn change_link() -> Div {
    h_flex().flex_none().gap(px(2.0)).items_center().text_size(px(11.5)).text_color(rgb(th().muted)).child("Change").child(icon("chevron_right", 13.0, th().muted))
}

/// Inter's even-width digits, so a number that changes keeps its width.
pub(super) fn tabular() -> gpui::FontFeatures {
    gpui::FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)]))
}

/// An icon in a small square tinted with its colour: the mark of a widget or a settings card.
pub(super) fn chip(symbol: &'static str, color: u32) -> Div {
    div()
        .flex_none()
        .size(px(28.0))
        .rounded(px(6.0))
        .bg(rgb(color).opacity(0.13))
        .flex()
        .items_center()
        .justify_center()
        .child(icon(symbol, 16.0, color))
}

/// Keeps `cell` at the height its parent (which must be relative) was laid out at, and asks for
/// another frame when it changes, so what reads it sees the new height.
pub(super) fn measure(cell: std::rc::Rc<std::cell::Cell<f32>>) -> gpui::Canvas<()> {
    canvas(
        move |bounds, window, _| {
            let h = bounds.size.height.as_f32();
            if (cell.get() - h).abs() > 0.5 {
                cell.set(h);
                window.refresh();
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// Keeps `cell` at how far down the window its parent (which must be relative) starts, and asks for
/// another frame when that changes.
pub(super) fn measure_top(cell: std::rc::Rc<std::cell::Cell<f32>>) -> gpui::Canvas<()> {
    canvas(
        move |bounds, window, _| {
            let y = bounds.origin.y.as_f32();
            if (cell.get() - y).abs() > 0.5 {
                cell.set(y);
                window.refresh();
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}
