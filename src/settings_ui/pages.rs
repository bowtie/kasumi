//! The settings column: the tabs, the widget cards and the general settings.

use super::*;

/// The width of an open widget card's options.
pub(super) const OPTIONS_W: f32 = INSPECTOR_W - 16.0 - PAGE_PAD_RIGHT - 24.0;

/// The height of a row in the list of figures, and from one to the next.
const ROW_H: f32 = 32.0;
const ROW_PITCH: f32 = ROW_H + 4.0;

/// How far the pointer moves before a press on a row drags it.
const DRAG_FROM: f32 = 4.0;

/// How far past the middle between two places (parts of a row) a dragged row goes before it takes the next one: a pointer
/// that rests there doesn't have the two swap back and forth.
const ROW_HOLD: f32 = 0.1;

/// A row of the panel's figures under the pressed pointer.
#[derive(Clone, Copy)]
pub(super) struct RowDrag {
    group: BarGroup,
    /// Where the pointer pressed, on the page however far that is scrolled, and where the row was then.
    pressed: f32,
    from: f32,
    /// Where the row is, once it moves.
    at: Option<f32>,
}

/// Padding on the right of the settings page, the same as on its left: the scrollbar floats over it.
pub(super) const PAGE_PAD_RIGHT: f32 = 16.0;

/// How long the page slide between the tabs takes.
pub(super) const PAGE_SLIDE_MS: u64 = 300;

/// The colour that marks a figure of the stats panel, in its list and in the preview.
pub(super) fn group_color(g: BarGroup) -> u32 {
    match g {
        BarGroup::Api | BarGroup::Mode => th().api(),
        BarGroup::Fps => th().fps(),
        BarGroup::Frame => th().frame(),
        BarGroup::Graph => th().graph(),
        BarGroup::Lows => th().lows(),
        BarGroup::Latency => th().latency(),
        BarGroup::Spike => th().spike(),
        BarGroup::Gpu => th().gpu(),
        BarGroup::Cpu => th().cpu(),
        BarGroup::Vram => th().vram(),
        BarGroup::Ram => th().ram(),
        BarGroup::Limit => th().limit(),
    }
}

/// The figures only the Card has, each with the one it shares a line with, so that both lists are as long.
const BESIDE: [(BarGroup, BarGroup); 3] = [(BarGroup::Api, BarGroup::Mode), (BarGroup::Frame, BarGroup::Spike), (BarGroup::Lows, BarGroup::Graph)];

/// The figures that have a line of their own in the list, in its order.
fn lines(c: &Config) -> Vec<BarGroup> {
    c.group_list().into_iter().filter(|g| BESIDE.iter().all(|b| b.1 != *g)).collect()
}

/// Where a row stands in the list: its left and top edge, and its width.
#[derive(Clone, Copy)]
struct Spot {
    x: f32,
    y: f32,
    w: f32,
}

impl Spot {
    fn toward(self, to: Spot, t: f32) -> Spot {
        let mix = |a: f32, b: f32| a + (b - a) * t;
        Spot { x: mix(self.x, to.x), y: mix(self.y, to.y), w: mix(self.w, to.w) }
    }
}

/// Where each row of the list stands in one shape. Some of the Card's figures share a line.
fn spots(c: &Config) -> Vec<(BarGroup, Spot)> {
    let card = c.style == PanelStyle::Card;
    let half = (OPTIONS_W - 4.0) / 2.0;
    let (mut spots, mut y) = (Vec::new(), 0.0);
    for g in lines(c) {
        match BESIDE.iter().find(|b| b.0 == g).filter(|_| card) {
            Some(&(_, beside)) => spots.extend([(g, Spot { x: 0.0, y, w: half }), (beside, Spot { x: half + 4.0, y, w: half })]),
            None => spots.push((g, Spot { x: 0.0, y, w: OPTIONS_W })),
        }
        y += ROW_PITCH;
    }
    spots
}

/// The panel's figures as a list of tick rows, the Card and the Bar each with ticks of their own. They stand in the
/// order they show; the Bar's and the Card's hardware rows are reordered by dragging. `turn`: how far the list has changed to the shape in use (0 to 1).
pub(super) fn section_toggles(settings: &Settings, cfg: &Config, cx: &mut Context<Settings>) -> Div {
    let (turn, flips) = (settings.shape_turn(), &settings.flips);
    let [card, bar] = [PanelStyle::Card, PanelStyle::Bar].map(|style| Config { style, ..cfg.clone() });
    let in_bar = cfg.style == PanelStyle::Bar;
    // How far it is the Bar's.
    let barred = if in_bar { turn } else { 1.0 - turn };
    let movable = cfg.movable();
    let mut row = |g: BarGroup| {
        let ticked = |c: &Config| if c.group_on(g).unwrap_or(true) { 1.0 } else { 0.0 };
        let only_card = BESIDE.iter().any(|b| b.1 == g);
        let level = if only_card { ticked(&card) } else { ticked(&card) + (ticked(&bar) - ticked(&card)) * barred };
        // In one shape: on its way after a click.
        let level = if turn < 1.0 { level } else { settings.shown.tick(cfg, g) };
        let boxed = if turn < 1.0 { ticked(&bar) } else { level };
        let grip = if BarGroup::HARDWARE.contains(&g) { 1.0 } else if g == BarGroup::Limit || only_card { 0.0 } else { barred };
        let movable = movable.contains(&g);
        tick_row(g.key(), g.name(), group_color(g), level, grip)
            .debug_selector(move || format!("figure-{}", g.key()))
            .when(movable, |row| {
                row.cursor_grab()
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this: &mut Settings, ev: &MouseDownEvent, _, cx| {
                        this.press_row(g, ev.position.y.as_f32());
                        cx.notify();
                    }))
            })
            .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                if std::mem::take(&mut this.row_dropped) {
                    return;
                }
                this.cfg.toggle_group(g);
                this.save();
                cx.notify();
            }))
            // Which frame rate it is while the game generates frames.
            .when(g == BarGroup::Fps, |row| row.child(value_box("fps-kind", cfg.fps_shown.name(), th().fps(), |c| c.fps_shown = c.fps_shown.next(), flips, cx)))
            // What it counts, picked on the row itself while the figure shows. The Card has room for both: there the box fades
            // out as the list changes, and in again on the way back.
            .when(barred > 0.0 && boxed > 0.0, |row| match g {
                // Whether a recent hitch turns it red, or it only shows the current frame time.
                BarGroup::Frame => {
                    let kind = value_box("frame-kind", if cfg.bar_frame_hitch { "Hitch" } else { "Live" }, th().frame(), |c| c.bar_frame_hitch = !c.bar_frame_hitch, flips, cx);
                    // This row gets narrower for the one beside it: the box closes too, and leaves the name its room.
                    row.child(div().flex_none().overflow_hidden().w(px(VALUE_W * barred)).ml(px(-9.0 * (1.0 - barred))).opacity(barred * boxed).child(kind))
                }
                BarGroup::Vram => row.child(value_box("vram-kind", if cfg.bar_vram_system { "System" } else { "Game" }, th().vram(), |c| c.bar_vram_system = !c.bar_vram_system, flips, cx).opacity(barred * boxed)),
                BarGroup::Ram => row.child(value_box("ram-kind", if cfg.bar_ram_system { "System" } else { "Game" }, th().ram(), |c| c.bar_ram_system = !c.bar_ram_system, flips, cx).opacity(barred * boxed)),
                _ => row,
            })
    };
    // Each row on its way from its spot in the Card's list to the one in the Bar's: it slides and widens or narrows there.
    // One only the Card has stays where it is and fades, under whatever comes to take its room.
    let [in_card, in_bar] = [&card, &bar].map(spots);
    let spot = |list: &[(BarGroup, Spot)], g: BarGroup| list.iter().find(|s| s.0 == g).map(|s| s.1);
    let mut all: Vec<BarGroup> = in_card.iter().map(|s| s.0).filter(|g| spot(&in_bar, *g).is_none() && barred < 1.0).collect();
    all.extend(in_bar.iter().map(|s| s.0));
    // Those going farthest are drawn last, so they are seen on their way past the others.
    let travel = |g: &BarGroup| spot(&in_card, *g).zip(spot(&in_bar, *g)).map_or(0.0, |(a, b)| (a.y - b.y).abs());
    all.sort_by(|a, b| travel(a).total_cmp(&travel(b)));
    // Both lists are this high, so nothing under them moves.
    let mut list = div().relative().h(px(in_bar.len() as f32 * ROW_PITCH - (ROW_PITCH - ROW_H)));
    let mut lifted = None;
    for g in all {
        let (from, to) = (spot(&in_card, g), spot(&in_bar, g));
        let Some((from, to)) = from.zip(to.or(from)) else { continue };
        let at = from.toward(to, barred);
        // Gone before the row that takes its room covers half its name.
        let seen = if spot(&in_bar, g).is_none() { (1.0 - barred / 0.4).max(0.0) } else { 1.0 };
        // The one dragged, or on its way down after that, is drawn over the others and leaves its room free.
        if let Some(y) = settings.lifted_row(g) {
            let held = settings.row_drag.is_some();
            let row = row(g).when(held, |d| d.cursor_grabbing());
            lifted = Some(div().absolute().left(px(at.x)).w(px(at.w)).top(px(y)).rounded(px(6.0)).bg(rgb(th().line)).shadow_md().child(row));
            continue;
        }
        let top = at.y + settings.row_slides.offset(g);
        // Solid under its tint: rows pass over each other.
        let place = div().absolute().left(px(at.x)).top(px(top)).w(px(at.w)).rounded(px(6.0)).bg(rgb(th().line_soft));
        list = list.child(place.opacity(seen).child(row(g)));
    }
    list.children(lifted).when(settings.row_drag.is_some(), |d| d.child(follow_row(cx)))
}

/// Has the dragged row follow the pointer wherever that is, off the list too, until the button is up.
fn follow_row(cx: &mut Context<Settings>) -> impl IntoElement {
    let settings = cx.entity();
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            let this = settings.clone();
            window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                if phase.capture() {
                    this.update(cx, |this, cx| {
                        if ev.pressed_button == Some(MouseButton::Left) { this.drag_row(ev.position.y.as_f32()) } else { this.drop_row() }
                        cx.notify();
                    });
                }
            });
            window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
                if phase.capture() && ev.button == MouseButton::Left {
                    settings.update(cx, |this, cx| {
                        this.drop_row();
                        cx.notify();
                    });
                }
            });
        },
    )
    .absolute()
    .size_0()
}

/// Lies over what is behind the open game picker, so a click there only closes that.
fn shield(id: &'static str) -> gpui::Stateful<Div> {
    div().id(id).absolute().inset_0().occlude()
}

/// Scrolls the page, a step each frame, until what this is in shows.
fn bring_into_view(scroll: gpui::ScrollHandle) -> gpui::Canvas<()> {
    canvas(
        move |at, _, _| {
            let (page, room) = (scroll.bounds(), px(24.0));
            let below = (at.bottom() + room - page.bottom()).max(px(0.0));
            let above = (page.top() + room - at.top()).max(px(0.0));
            if below > px(0.5) || above > px(0.5) {
                let now = scroll.offset();
                scroll.set_offset(point(now.x, (now.y + (above - below) * 0.3).max(-scroll.max_offset().y.abs()).min(px(0.0))));
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

impl Settings {
    /// Where the panel's figures and the rows of their list belong now, for a new order to have them slide there.
    pub(super) fn step_slides(&mut self) {
        let now = std::time::Instant::now();
        if !self.shown.step(&self.cfg, now) {
            self.panel_slides.clear();
            self.row_slides.clear();
            self.row_drag = None;
        }
        let places = if self.cfg.style == PanelStyle::Bar { bar_places(&self.cfg, &self.shown).0 } else { self.shown.card_places(&self.cfg) };
        self.panel_slides.step(&places, now);
        // The list fades to the other order when the shape changes.
        if self.shape_clock() < 1.0 {
            self.row_slides.clear();
        } else {
            let rows: Vec<_> = lines(&self.cfg).into_iter().enumerate().map(|(i, g)| (g, i as f32 * ROW_PITCH)).collect();
            self.row_slides.step(&rows, now);
        }
    }

    /// Where `g`'s row is while it is over the others: dragged, or on its way from there to its place.
    fn lifted_row(&self, g: BarGroup) -> Option<f32> {
        match self.row_drag {
            Some(d) if d.group == g => d.at,
            _ => self.row_slides.at(g).filter(|_| self.row_lifted == Some(g) && self.row_slides.moves(g)),
        }
    }

    fn on_page(&self, y: f32) -> f32 {
        y - self.page_scroll.offset().y.as_f32()
    }

    fn press_row(&mut self, group: BarGroup, y: f32) {
        self.row_dropped = false;
        if let Some(from) = self.row_slides.at(group) {
            self.row_drag = Some(RowDrag { group, pressed: self.on_page(y), from, at: None });
        }
    }

    /// Moves the dragged row up or down with the pointer. Each row it passes makes way at once, in the overlay too.
    fn drag_row(&mut self, y: f32) {
        let y = self.on_page(y);
        let Some(d) = &mut self.row_drag else { return };
        if d.at.is_none() && (y - d.pressed).abs() < DRAG_FROM {
            return;
        }
        // Those that change places stand together in the list.
        let order = self.cfg.movable();
        let first = lines(&self.cfg).iter().position(|g| order.contains(g)).unwrap_or(0) as f32;
        let Some(place) = order.iter().position(|g| *g == d.group) else { return };
        let at = (d.from + y - d.pressed).clamp(first * ROW_PITCH, (first + (order.len() - 1) as f32) * ROW_PITCH);
        d.at = Some(at);
        let group = d.group;
        self.row_lifted = Some(group);
        let over = at / ROW_PITCH - first;
        if (over - place as f32).abs() > 0.5 + ROW_HOLD {
            self.cfg.move_group(group, order[over.round() as usize]);
            self.save();
        }
    }

    fn drop_row(&mut self) {
        if let Some(RowDrag { group, at: Some(at), .. }) = self.row_drag.take() {
            self.row_dropped = true;
            self.row_slides.release(group, at, std::time::Instant::now());
        }
    }

    /// Hotkeys: click a key, then press the new combination.
    pub(super) fn hotkey_rows(&self, cfg: &Config, cx: &mut Context<Self>) -> Div {
        let recording = self.recording;
        v_flex()
            .gap(px(2.0))
            .children(HotkeyAction::ALL.into_iter().enumerate().map(|(i, action)| {
                let key = cfg.hotkeys.get(action).to_string();
                let active = recording == Some(action);
                h_flex()
                    .h(px(30.0))
                    .gap(px(10.0))
                    .items_center()
                    .child(div().flex_1().min_w(px(0.0)).text_color(rgb(th().text_2)).child(action.name()))
                    .child(
                        div()
                            .id(("hotkey", i))
                            .flex_none()
                            .min_w(px(96.0))
                            .h(px(24.0))
                            .px(px(8.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(5.0))
                            .border_1()
                            .cursor_pointer()
                            .font_features(tabular())
                            .text_size(px(11.0))
                            .when(active, |d| d.border_color(rgb(th().accent)).bg(rgb(th().accent).opacity(0.15)).text_color(rgb(th().accent)))
                            .when(!active, |d| {
                                d.border_color(rgb(th().bg_deep))
                                    .bg(rgb(th().bg_deep))
                                    .text_color(rgb(if key.is_empty() { th().faint } else { th().text_2 }))
                            })
                            .child(if active {
                                "Press keys…".to_string()
                            } else if key.is_empty() {
                                "None".to_string()
                            } else {
                                key
                            })
                            .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, window, cx| {
                                this.recording = if this.recording == Some(action) { None } else { Some(action) };
                                window.focus(&this.focus, cx);
                                cx.notify();
                            })),
                    )
            }))
    }

    /// The preview button's icon: the settings and the preview beside them, a drawer that slides out of the line between the
    /// two, with an arrow the way it would go next. It moves along when the preview opens, closes or changes sides.
    fn panel_icon(&self) -> Div {
        let (open, left) = self.panel_turn.get().now();
        // In pixels; the files are drawn on a grid of 24.
        let k = 16.0 / 24.0;
        let part = |name: &'static str, color: gpui::Hsla, x: f32, scale: f32, turn: f32| {
            icon(name, 16.0, 0)
                .absolute()
                .inset_0()
                .text_color(color)
                .with_transformation(gpui::Transformation::translate(point(px(x * k), px(0.0))).with_scaling(size(scale, 1.0)).with_rotation(gpui::radians(turn * std::f32::consts::PI)))
        };
        let across = |right: f32, other: f32| right + (other - right) * left;
        let line: gpui::Hsla = rgb(th().muted).into();
        div()
            .relative()
            .size(px(16.0))
            .when(open > 0.01, |d| d.child(part("panel-drawer", rgb(th().accent).opacity(0.35 * open).into(), across(2.0 * open - 2.0, 2.0 - 8.0 * open), open, 0.0)))
            .child(part("panel-frame", line, 0.0, 1.0, 0.0))
            .child(part("panel-divider", line, across(0.0, 6.0), 1.0, 0.0))
            .child(part("panel-arrow", mix(rgb(th().muted), rgb(th().text), open).into(), across(3.0, -3.0), 1.0, open + left))
    }

    /// Slides the preview out or back in.
    pub(super) fn preview_toggle(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let compact = self.cfg.compact;
        div()
            // Another button once it is clicked, so its tooltip doesn't stay with the old words.
            .id(if compact { "preview-show" } else { "preview-hide" })
            .debug_selector(|| "preview-toggle".to_string())
            .flex_none()
            .w(px(40.0))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.bg(rgb(th().surface)).text_color(rgb(th().text)))
            .child(self.panel_icon())
            .tooltip(move |window, cx| gpui_component::tooltip::Tooltip::new(if compact { "Show preview" } else { "Hide preview" }).build(window, cx))
            .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, window, cx| {
                this.set_compact(!compact, window, cx);
            }))
    }

    /// The page still sliding out, if one is.
    pub(super) fn page_sliding_out(&mut self) -> Option<Page> {
        if self.page_changed.elapsed() >= Duration::from_millis(PAGE_SLIDE_MS + 60) {
            self.prev_page = None;
        }
        self.prev_page
    }

    /// Tabs across the top: a dark pill with the chosen page filled in the accent.
    pub(super) fn tabs(&self, slide: Option<Page>, cx: &mut Context<Self>) -> Div {
        let page = self.page;
        let tab_w = 1.0 / Page::TABS.len() as f32;
        let (tab_from, tab_to) = (slide.unwrap_or(page).of_tab() as u8 as f32 * tab_w, page.of_tab() as u8 as f32 * tab_w);
        let tab_mark = div().absolute().top_0().bottom_0().w(gpui::relative(tab_w)).rounded(px(6.0)).bg(rgb(th().primary));
        let tab_mark = if slide.is_some() {
            tab_mark
                .with_animation(
                    ("tab-mark", self.page_turn),
                    Animation::new(Duration::from_millis(PAGE_SLIDE_MS)).with_easing(ease_out_quint()),
                    move |d, t| d.left(gpui::relative(tab_from + (tab_to - tab_from) * t)),
                )
                .into_any_element()
        } else {
            tab_mark.left(gpui::relative(tab_to)).into_any_element()
        };
        div().flex_none().px(px(12.0)).pt(px(12.0)).pb(px(4.0)).child(
            div()
                .w_full()
                .h(px(34.0))
                .p(px(3.0))
                .rounded(px(RADIUS))
                .bg(rgb(th().bg_deep))
                .child(div().relative().size_full().child(tab_mark).child(h_flex().relative().size_full().children(Page::TABS.into_iter().enumerate().map(|(i, p)| {
                    let active = page.of_tab() == p;
                    h_flex()
                        .id(("tab", i))
                        .debug_selector(move || format!("tab-{i}"))
                        .flex_1()
                        .h_full()
                        .gap(px(6.0))
                        .items_center()
                        .justify_center()
                        .rounded(px(6.0))
                        .cursor_pointer()
                        .text_size(px(13.0))
                        .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                        .when(active, |d| d.text_color(rgb(th().on_primary)))
                        .when(!active, |d| d.text_color(rgb(th().text_2)).hover(|s| s.text_color(rgb(th().text))))
                        .child(icon(p.icon(), 15.0, if active { th().on_primary } else { th().muted }))
                        .child(p.tab())
                        .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                            this.set_page(p);
                            this.recording = None;
                            cx.notify();
                        }))
                })))),
        )
    }

    /// The widgets as cards: a header with the switch, and the selected one opened up with its
    /// options (style, spot, sections). Click a header, or the widget on the stage, to open it.
    pub(super) fn widget_cards(&self, cfg: &Config, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let mut cards: Vec<gpui::AnyElement> = Vec::new();
        for (i, part) in Part::ALL.into_iter().enumerate() {
            let at = self.switch_at("part", i, part.shown(cfg));
            let on = crate::shown::smoothstep(at);
            // Widgets are placed by dragging them on the preview, so only the stats panel has options, always
            // there. Frame pacing and Latency are a slim row. A click on any of the rows flips its switch.
            let simple = part != Part::Panel;
            let pointed = self.part_flash.filter(|(p, _)| *p == part).map(|(_, b)| b);
            let (lit, hop) = updates::hop(pointed);
            let (quiet, tone) = (0.06 + 0.07 * on, mix(rgb(th().muted), rgb(part.color()), on));
            let header = h_flex()
                .id(("part-row", i))
                .px(px(12.0))
                .py(px(if simple { 8.0 } else { 10.0 }))
                .gap(px(10.0))
                .items_center()
                .cursor_pointer()
                .when(simple, |d| d.rounded(px(RADIUS)).bg(rgb(th().surface).opacity(self.hovers.get(part.name()).map_or(0.0, |h| h.level()))))
                .on_hover(cx.listener(move |this: &mut Settings, over: &bool, _, cx| {
                    this.hovers.insert(part.name(), Hover::turned(this.hovers.get(part.name()).copied(), *over));
                    cx.notify();
                }))
                // Its icon in a chip.
                .child(
                    div()
                        .flex_none()
                        .relative()
                        .top(px(-hop))
                        .size(px(if simple { 24.0 } else { 28.0 }))
                        .rounded(px(6.0))
                        .bg(rgb(part.color()).opacity(quiet + (1.0 - quiet) * lit))
                        .when(pointed.is_some_and(|b| b.elapsed() < Duration::from_millis(500)), |d| d.child(bring_into_view(self.page_scroll.clone())))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(part.icon(), if simple { 14.0 } else { 16.0 }, part.color()).text_color(mix(tone, rgb(th().bg_deep), lit))),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(div().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(mix(rgb(th().muted), rgb(th().text), on)).child(part.name())),
                )
                .child(
                    div()
                        .id(("part-switch", i))
                        .child(switch(th().primary, false, at))
                        .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                            part.toggle(&mut this.cfg);
                            this.selected = part;
                            this.save();
                            cx.stop_propagation();
                            cx.notify();
                        })),
                )
                .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                    part.toggle(&mut this.cfg);
                    this.save();
                    cx.notify();
                }));
            // Cards a step above the column, all of the same shade.
            let mut card = v_flex()
                .rounded(px(RADIUS))
                .bg(rgb(th().line_soft))
                .child(header);
            if !simple {
                let options = v_flex().flex_none().px(px(12.0)).pt(px(2.0)).pb(px(12.0)).gap(px(10.0));
                card = card.child(options.child(self.shape_picker(cfg, cx)).child(section_toggles(self, cfg, cx)));
            }
            cards.push(card.into_any_element());
        }
        cards
    }

    /// Reset, in a card of its own. The first click asks; Reset again does it, Cancel backs out.
    pub(super) fn reset_row(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let confirming = self.confirm_reset;
        let red_button = |id: &'static str, label: &'static str, strong: bool| {
            h_flex()
                .id(id)
                .flex_none()
                .px(px(12.0))
                .h(px(30.0))
                .gap(px(6.0))
                .items_center()
                .rounded(px(6.0))
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .when(strong, |d| {
                    d.bg(rgb(th().red)).text_color(rgb(th().bg_deep)).hover(|s| s.opacity(0.9)).active(|s| s.opacity(0.8))
                })
                .when(!strong, |d| {
                    d.bg(rgb(th().red).opacity(0.14))
                        .text_color(rgb(th().red))
                        .hover(|s| s.bg(rgb(th().red).opacity(0.24)))
                        .active(|s| s.bg(rgb(th().red).opacity(0.34)))
                        .child(icon("reset", 13.0, th().red))
                })
                .child(label)
        };
        // A red card of its own: the icon and name, the button on the right.
        h_flex()
            .px(px(12.0))
            .py(px(10.0))
            .gap(px(10.0))
            .items_center()
            .rounded(px(RADIUS))
            .bg(rgb(th().red).opacity(0.08))
            .child(chip("restart_alt", th().red))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(th().text))
                    .whitespace_nowrap()
                    .child(if confirming { "Are you sure?" } else { "Reset settings" }),
            )
            .when(!confirming, |d| {
                d.child(red_button("reset", "Reset", false).on_click(cx.listener(|this: &mut Settings, _: &ClickEvent, _, cx| {
                    this.confirm_reset = true;
                    cx.notify();
                })))
            })
            .when(confirming, |d| {
                d.child(
                    h_flex()
                        .id("reset-cancel")
                        .flex_none()
                        .px(px(12.0))
                        .h(px(30.0))
                        .items_center()
                        .rounded(px(6.0))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .bg(rgb(th().red).opacity(0.14))
                        .text_color(rgb(th().red))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(th().red).opacity(0.24)))
                        .active(|s| s.bg(rgb(th().red).opacity(0.34)))
                        .child("Cancel")
                        .on_click(cx.listener(|this: &mut Settings, _: &ClickEvent, _, cx| {
                            this.confirm_reset = false;
                            cx.notify();
                        })),
                )
                .child(red_button("reset-yes", "Reset", true).on_click(cx.listener(|this: &mut Settings, _: &ClickEvent, window, cx| {
                    this.confirm_reset = false;
                    this.reset(window, cx);
                })))
            })
            .with_animation(
                ("reset-row", confirming as usize),
                Animation::new(Duration::from_millis(200)).with_easing(ease_out_quint()),
                |d, t| d.opacity(0.4 + 0.6 * t),
            )
    }

    /// The General card: the theme as its header (its name and colours, opening the picker), then
    /// the look and what closing does, as two sliding switches.
    /// See-through or solid, shared by every widget.
    pub(super) fn general_card(&self, cfg: &Config, cx: &mut Context<Self>) -> Div {
        let solid = cfg.opacity >= (crate::config::TRANSPARENT + crate::config::OPAQUE) / 2.0;
        let cur_name = crate::theme::list().iter().find(|t| t.0 == cfg.theme).map_or("Tokyo Night", |t| t.1);
        let theme_header = v_flex()
            .id("theme-button")
            .debug_selector(|| "theme-button".to_string())
            .px(px(12.0))
            .pt(px(12.0))
            .pb(px(12.0))
            .gap(px(12.0))
            .cursor_pointer()
            .rounded_t(px(RADIUS))
            .hover(|s| s.bg(rgb(th().surface)))
            .child(
                h_flex()
                    .gap(px(10.0))
                    .items_center()
                    .child(chip("palette", th().magenta))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.0))
                            .child(div().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(th().text)).whitespace_nowrap().overflow_hidden().text_ellipsis().child(cur_name))
                            .child(div().text_size(px(11.0)).text_color(rgb(th().muted)).child("Theme")),
                    )
                    .child(change_link()),
            )
            .child(h_flex().h(px(6.0)).gap(px(4.0)).children([th().red, th().orange, th().yellow, th().green, th().teal, th().cyan, th().blue, th().magenta].map(|c| div().flex_1().h_full().rounded(px(3.0)).bg(rgb(c)))))
            .on_click(cx.listener(|this: &mut Settings, _: &ClickEvent, window, cx| this.open_themes(window, cx)));
        v_flex()
            .rounded(px(RADIUS))
            .bg(rgb(th().line_soft))
            .overflow_hidden()
            .child(theme_header)
            .child(
                v_flex()
                    .px(px(12.0))
                    .py(px(4.0))
                    .child(setting_row(
                        "opacity",
                        th().blue,
                        "Transparency",
                        div().w(px(140.0)).flex_none().child(slide_switch(
                            0,
                            ["Clear", "Opaque"],
                            solid as usize,
                            self.switch_moved[0],
                            |this, i| this.cfg.opacity = if i == 1 { crate::config::OPAQUE } else { crate::config::TRANSPARENT },
                            cx,
                        )),
                    ))
                    // For comparing the two looks of the Bar.
                    .child(setting_row(
                        "bar-look",
                        th().teal,
                        "Bar look",
                        div().w(px(140.0)).flex_none().child(slide_switch(4, ["Original", "New"], cfg.bar_tags as usize, self.switch_moved[4], |this, i| this.cfg.bar_tags = i == 1, cx)),
                    )),
            )
    }

    /// Whether starting Kasumi opens its window, and whether closing the window quits it: both can leave it in
    /// the tray.
    pub(super) fn start_rows(&self, cfg: &Config, cx: &mut Context<Self>) -> Div {
        let row = |name: &'static str, control: gpui::AnyElement| {
            h_flex()
                .h(px(34.0))
                .gap(px(10.0))
                .items_center()
                .child(div().flex_1().min_w(px(0.0)).text_color(rgb(th().text_2)).child(name))
                .child(div().w(px(140.0)).flex_none().child(control))
        };
        v_flex()
            .child(row("On launch", slide_switch(1, ["Window", "Tray"], cfg.start_in_tray as usize, self.switch_moved[1], |this, i| this.cfg.start_in_tray = i == 1, cx)))
            .child(row("On close", slide_switch(2, ["Quit", "Tray"], (!cfg.quits_on_close()) as usize, self.switch_moved[2], |this, i| this.cfg.close_quits = i == 0, cx)))
    }

    /// The settings column: the tabs and the page under them, sliding between pages.
    ///
    /// Both pages are built (each from its own pieces) so the old one can slide out while the new
    /// one slides in.
    fn page_body(&mut self, page: Page, cx: &mut Context<Self>) -> Div {
        let cfg = &self.cfg.clone();
        match page {
            // The game picker lies over the cards. With those closed the page still has to be tall enough for it.
            Page::Widgets => v_flex()
                .relative()
                .min_h(px(GENERAL_H))
                .gap(px(10.0))
                .child(self.game_card(false, cx))
                // They step back while the picker is open: it stands out without a line around it.
                .child(v_flex().gap(px(10.0)).opacity(1.0 - 0.5 * self.game_fold.now()).children(self.widget_cards(cfg, cx)))
                .children(self.game_open.then(|| shield("page-shield")))
                .children(self.game_open.then(|| self.game_picker(cx))),
            Page::General => v_flex()
                .gap(px(10.0))
                .child(self.general_card(cfg, cx))
                .child(group("keyboard", th().teal, "Hotkeys", self.hotkey_rows(cfg, cx)))
                .child(group("power", th().orange, "Start and close", self.start_rows(cfg, cx)))
                .child(self.update_card(cx))
                .child(self.reset_row(cx)),
            Page::Themes => self.theme_page(cx),
        }
    }

    pub(super) fn page_view(&mut self, cx: &mut Context<Self>) -> Div {
        let (page, turn) = (self.page, self.page_turn);
        let slide = self.page_sliding_out();
        let body = self.page_body(page, cx);
        let old_body = slide.map(|p| self.page_body(p, cx));
        // Later pages enter from the right and the earlier page leaves to the left, and the other way back.
        let dir = match slide {
            Some(old) if old as u8 > page as u8 => -1.0,
            _ => 1.0,
        };
        let travel = INSPECTOR_W;
        v_flex()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .child(
                v_flex()
                    .flex_none()
                    .relative()
                    .child(div().flex_none().px(px(12.0)).pt(px(12.0)).child(self.overlay_card(cx)))
                    .child(self.tabs(slide, cx))
                    .children(self.game_open.then(|| shield("top-shield"))),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h(px(0.0))
                    .child(measure_top(self.page_top.clone()))
                    .child(
                        v_flex().id("page").size_full().overflow_y_scroll().track_scroll(&self.page_scroll).pl(px(16.0)).pr(px(PAGE_PAD_RIGHT)).py(px(16.0)).child(
                            // A page slides in from the side of its tab: the later tab from the right, the
                            // earlier from the left, so moving between tabs reads as moving along them.
                            div()
                                .w_full()
                                .flex_none()
                                .relative()
                                .overflow_hidden()
                                .child(measure(self.page_content_h.clone()))
                                .children(old_body.map(|old| {
                                    div().absolute().top_0().left_0().w_full().child(old).with_animation(
                                        ("page-out", turn),
                                        Animation::new(Duration::from_millis(PAGE_SLIDE_MS)).with_easing(ease_out_quint()),
                                        move |d, t| d.left(px(-dir * t * travel)).opacity((1.0 - t * 1.6).max(0.0)),
                                    )
                                }))
                                .child(div().w_full().relative().child(body).with_animation(
                                    ("page-body", turn),
                                    Animation::new(Duration::from_millis(PAGE_SLIDE_MS)).with_easing(ease_out_quint()),
                                    move |d, t| {
                                        if slide.is_none() {
                                            return d;
                                        }
                                        d.left(px(dir * (1.0 - t) * travel)).opacity((t * 1.6).min(1.0))
                                    },
                                )),
                        ),
                    )
                    .child(scrollbar_overlay("page-scrollbar", &self.page_scroll)),
            )
            .children(self.error.clone().map(|e| {
                div()
                    .flex_none()
                    .px(px(18.0))
                    .py(px(8.0))
                    .border_t_1()
                    .border_color(rgb(th().line_soft))
                    .text_size(px(12.0))
                    .text_color(rgb(th().danger))
                    .child(e)
            }))
    }
}
