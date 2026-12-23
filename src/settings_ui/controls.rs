//! The settings window's controls: switches, rows, icons, the title bar and hover fades.

use super::*;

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

/// The title bar: the name is the drag area, caption buttons on the right. The drag area never
/// overlaps the buttons, because GPUI uses the first control area hit.
pub(super) fn title_bar(extra: impl IntoElement) -> Div {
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
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .overflow_hidden()
                .px(px(16.0))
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
                .child(div().debug_selector(|| "title-name".to_string()).flex_none().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(th().text)).child("Kasumi"))
                .child(
                    div()
                        .debug_selector(|| "title-version".to_string())
                        .flex_none()
                        .text_size(px(12.0))
                        .text_color(rgb(th().faint))
                        .child(concat!(env!("CARGO_PKG_VERSION_MAJOR"), ".", env!("CARGO_PKG_VERSION_MINOR"), " alpha")),
            ),
        )
        .child(extra)
        .child(caption_button("caption-min", "minimize", WindowControlArea::Min, false, cap_w))
        .child(caption_button("caption-close", "close", WindowControlArea::Close, true, cap_w))
}

/// How long the stage takes to slide in or out.
pub(super) const SLIDE: Duration = Duration::from_millis(260);

/// A pill switch in `color`. Flipped, the knob slides across and the track's colour fades in or
/// out. The overlay's own switch (`id` "enabled") is red while off and carries a check while on.
/// A click passes through to the row around it, which toggles the setting; `id` and `n` tell the
/// switches apart.
pub(super) fn switch_in(id: &'static str, n: usize, on: bool, color: u32, moving: bool) -> Div {
    const TRACK_W: f32 = 34.0;
    const KNOB: f32 = 14.0;
    const INSET: f32 = 3.0;
    let travel = TRACK_W - KNOB - 2.0 * INSET;
    let power = id == "enabled";
    let off_track = if power { rgb(th().red).opacity(0.3) } else { rgb(th().divider).opacity(1.0) };
    let off_knob = if power { th().red } else { th().muted };
    let key = |part: &str| gpui::ElementId::Name(format!("{id}-{n}-{part}-{on}").into());
    div()
        .relative()
        .flex_none()
        .w(px(TRACK_W))
        .h(px(20.0))
        .rounded_full()
        .bg(off_track)
        // The on colour, fading in or out over the off track.
        .child(div().absolute().inset_0().rounded_full().bg(rgb(color)).with_animation(
            key("track"),
            Animation::new(Duration::from_millis(if moving { 180 } else { 1 })).with_easing(ease_out_quint()),
            move |d, t| d.opacity(if !moving || t >= 1.0 { if on { 1.0 } else { 0.0 } } else if on { t } else { 1.0 - t }),
        ))
        .child(
            div()
                .absolute()
                .top(px(INSET))
                .size(px(KNOB))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(if on { th().bg_deep } else { off_knob }))
                .when(on && power, |d| d.child(icon("check", 10.0, color)))
                .with_animation(key("knob"), Animation::new(Duration::from_millis(if moving { 220 } else { 1 })).with_easing(ease_out_quint()), move |d, t| {
                    let k = if !moving || t >= 1.0 { if on { 1.0 } else { 0.0 } } else if on { t } else { 1.0 - t };
                    d.left(px(INSET + k * travel))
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
    "keyboard", "monitor", "rotate-ccw", "panel-right-open", "panel-right-close", "power", "chevron-up",
    "chevron-down", "chevron-right", "check", "minus", "x", "grip-vertical", "gamepad-2", "pin", "square", "server", "package", "package-plus", "package-x", "package-open", "package-question-mark", "refresh-cw",
    // Kasumi's own, drawn like the others.
    "shape-card", "shape-bar",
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
        "desktop_windows" => "icons/monitor.svg",
        "restart_alt" | "reset" => "icons/rotate-ccw.svg",
        "right_panel_open" => "icons/panel-right-open.svg",
        "right_panel_close" => "icons/panel-right-close.svg",
        "power" => "icons/power.svg",
        "chevron_up" => "icons/chevron-up.svg",
        "chevron_down" => "icons/chevron-down.svg",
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
        "grip" => "icons/grip-vertical.svg",
        "game" => "icons/gamepad-2.svg",
        "pin" => "icons/pin.svg",
        "server" => "icons/server.svg",
        "shape-card" => "icons/shape-card.svg",
        "shape-bar" => "icons/shape-bar.svg",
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

/// One figure of a list as a row in its colour: its tick (`on`: None for one that can't be switched off) and its name, in
/// the Bar after a grip to drag it by. Quiet while it doesn't show. `level` is how far it is drawn ticked and `grip` how
/// far its grip is out (0 to 1), in between while the shape changes. The caller makes the click flip it.
pub(super) fn tick_row(id: impl Into<gpui::ElementId>, name: &'static str, hex: u32, on: Option<bool>, level: f32, grip: f32) -> gpui::Stateful<Div> {
    let shown = on.unwrap_or(true);
    h_flex()
        .id(id)
        .h(px(32.0))
        .pl(px(10.0))
        .pr(px(6.0))
        .gap(px(9.0))
        .items_center()
        .rounded(px(6.0))
        .cursor_pointer()
        .bg(mix(rgb(th().bg_deep).opacity(0.6), rgb(hex).opacity(0.12), level))
        .hover(move |s| s.bg(if shown { rgb(hex).opacity(0.2) } else { rgb(th().bg_deep) }))
        .when(grip > 0.0, |d| d.child(div().flex_none().overflow_hidden().w(px(14.0 * grip)).mr(px(-9.0 * (1.0 - grip))).opacity(grip).child(icon("grip", 14.0, th().faint))))
        .child(
            div()
                .flex_none()
                .size(px(14.0))
                .rounded(px(4.0))
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(hex).opacity(level))
                .when(level > 0.0, |d| d.child(icon("check", 10.0, th().bg_deep).opacity(level)))
                .when(level == 0.0, |d| d.border_1().border_color(rgb(th().faint))),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(12.5))
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis()
                .font_weight(if shown { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                .text_color(mix(rgb(th().muted), rgb(th().text), level))
                .child(name),
        )
}

/// The ticks and small boxes just clicked: what each showed before, and since when it shows something else.
#[derive(Default)]
pub(super) struct Flips(std::collections::HashMap<&'static str, (&'static str, std::time::Instant)>);

/// How long a tick or a small box takes to change.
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

/// What a figure counts, in a small box on its row: a click takes the next one, which rolls in from below as the last one
/// leaves. `id` names it.
pub(super) fn value_box(id: &'static str, value: &'static str, hex: u32, flip: fn(&mut Config), flips: &Flips, cx: &mut Context<Settings>) -> gpui::Stateful<Div> {
    const H: f32 = 22.0;
    let line = |text: &'static str, down: f32, seen: f32| div().absolute().left_0().right_0().top(px(down * H * 0.7)).h(px(H)).flex().items_center().justify_center().opacity(seen).child(text);
    let turning = flips.of(id);
    let t = turning.map_or(1.0, |(_, t)| t);
    div()
        .id(id)
        .debug_selector(move || id.to_string())
        .flex_none()
        .relative()
        .overflow_hidden()
        .w(px(62.0))
        .h(px(H))
        .rounded(px(5.0))
        .bg(rgb(th().bg_deep))
        .hover(|s| s.bg(rgb(th().line)))
        .text_size(px(11.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(hex))
        .children(turning.map(|(before, t)| line(before, -t, 1.0 - t)))
        .child(line(value, 1.0 - t, t))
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

/// A picker over the window (see `Settings::dialog`).
pub(super) struct Dialog {
    pub(super) id: &'static str,
    pub(super) close_id: &'static str,
    pub(super) symbol: &'static str,
    pub(super) title: &'static str,
    /// The most it takes of the window.
    pub(super) size: (f32, f32),
    /// How many times it has opened or closed, and whether it is closing.
    pub(super) anim: usize,
    pub(super) closing: bool,
    pub(super) close: fn(&mut Settings, &mut Context<Settings>),
}

impl Settings {
    /// A panel over the whole window but the title bar, centred, with its icon, title and close button over
    /// `body`. The window behind is dimmed; a click there closes it.
    pub(super) fn dialog(&self, d: Dialog, body: impl IntoElement, cx: &mut Context<Self>) -> Div {
        let Dialog { id, close_id, symbol, title, size: (max_w, max_h), anim, closing, close } = d;
        let part = |name: &str| gpui::ElementId::Name(format!("{id}-{name}").into());
        let time = || Animation::new(if closing { MODAL_OUT } else { Duration::from_millis(220) });
        let panel = v_flex()
            .id(id)
            .debug_selector(move || id.to_string())
            .occlude()
            .w_full()
            .max_w(px(max_w))
            .max_h(px(max_h))
            .p(px(MODAL_PAD))
            .gap(px(MODAL_HEAD_GAP))
            .rounded(px(RADIUS + 2.0))
            // Darker than the window behind it, so it reads as sunk in front of the dimmed page.
            .bg(rgb(th().bg_deep))
            .shadow_lg()
            .child(
                h_flex()
                    .flex_none()
                    .h(px(MODAL_HEAD_H))
                    .gap(px(10.0))
                    .items_center()
                    .child(chip(symbol, th().blue))
                    .child(div().flex_1().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(th().text)).child(title))
                    .child(self.x_button(close_id, 28.0, 16.0, rgb(th().line), cx, close)),
            )
            .child(body);
        div()
            .absolute()
            .top(px(TITLEBAR_H))
            .left_0()
            .right_0()
            .bottom_0()
            .child(
                div()
                    .id(part("backdrop"))
                    .occlude()
                    .absolute()
                    .inset_0()
                    .bg(rgb(0x000000).opacity(0.62))
                    .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| close(this, cx)))
                    .with_animation(part(&format!("backdrop-in-{anim}")), time(), move |d, t| d.opacity(if closing { 1.0 - t } else { t })),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .p(px(MODAL_MARGIN))
                    .flex()
                    .justify_center()
                    .items_center()
                    .child(v_flex().w_full().max_w(px(max_w)).child(panel))
                    .with_animation(part(&format!("in-{anim}")), time().with_easing(ease_out_quint()), move |d, t| {
                        let k = if closing { 1.0 - t } else { t };
                        d.opacity(k).mt(px((1.0 - k) * 12.0))
                    }),
            )
    }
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

impl Settings {
    /// A close button: a faint square that fills in and brightens its cross while the pointer is over it.
    pub(super) fn x_button(&self, id: &'static str, size: f32, glyph: f32, hot: Rgba, cx: &mut Context<Self>, click: fn(&mut Settings, &mut Context<Settings>)) -> gpui::AnyElement {
        let state = self.hovers.get(id).copied();
        let cross = hover_fade(icon("close", glyph, th().muted), state, rgb(th().muted), rgb(th().text), |s, c| s.text_color(c));
        let button = h_flex()
            .id(id)
            .debug_selector(move || id.to_string())
            .flex_none()
            .size(px(size))
            .justify_center()
            .items_center()
            .rounded(px(6.0))
            .cursor_pointer()
            .active(|s| s.bg(rgb(th().line_soft)))
            .child(cross)
            .on_hover(cx.listener(move |this: &mut Settings, over: &bool, _, cx| {
                this.hovers.insert(id, Hover::turned(this.hovers.get(id).copied(), *over));
                cx.notify();
            }))
            .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| click(this, cx)));
        hover_fade(button, state, hot.opacity(0.45), hot, |e, c| e.bg(c))
    }
}
