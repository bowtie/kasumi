//! The settings column: the tabs, the widget cards and the general settings.

use super::*;

/// The Card / Bar / Notch pill row: full card width, split into three equal pills.
pub(super) const STYLE_H: f32 = 36.0;

pub(super) const STYLE_PAD: f32 = 4.0;
pub(super) const STYLE_GAP: f32 = 4.0;
pub(super) const STYLE_TRACK_W: f32 = INSPECTOR_W - 1.0 - 16.0 - PAGE_PAD_RIGHT - 24.0;
pub(super) const STYLE_SEG_W: f32 = (STYLE_TRACK_W - 2.0 * STYLE_PAD - 2.0 * STYLE_GAP) / 3.0;

/// Which Card / Bar / Notch pill is chosen: 0 Card, 1 Bar, 2 Notch.
pub(super) fn style_option(cfg: &Config) -> usize {
    match cfg.style {
        PanelStyle::Card => 0,
        PanelStyle::Bar if cfg.bar_notch => 2,
        PanelStyle::Bar => 1,
    }
}

/// Which readout-rate pill is chosen: 0 is 0.5 s, 1 is 1 s, 2 is 2 s.
pub(super) fn rate_option(cfg: &Config) -> usize {
    OsdRate::ALL.iter().position(|r| *r == cfg.osd_rate).unwrap_or(0)
}

/// What dragging a Bar item in the order list carries.
#[derive(Clone)]
pub(super) struct DragGroup(pub(super) BarGroup);

/// What follows the pointer while an item is dragged.
pub(super) struct DragChip(pub(super) &'static str);

impl Render for DragChip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().px(px(12.0)).py(px(6.0)).rounded(px(6.0)).bg(rgb(th().primary)).text_color(rgb(th().on_primary)).text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).child(self.0)
    }
}

/// Padding on the right of the settings page, the same as on its left: the scrollbar floats over it.
pub(super) const PAGE_PAD_RIGHT: f32 = 16.0;

/// How long the page slide between the tabs takes.
pub(super) const PAGE_SLIDE_MS: u64 = 300;

/// The colour that marks a Bar item in the order list.
pub(super) fn bar_group_color(g: BarGroup) -> u32 {
    match g {
        BarGroup::Api | BarGroup::Vram => th().blue,
        BarGroup::FrameGen | BarGroup::Ram => th().magenta,
        BarGroup::Fps => th().green,
        BarGroup::Frame => th().yellow,
        BarGroup::Lows => th().yellow,
        BarGroup::Gpu => th().teal,
        BarGroup::Cpu => th().orange,
        BarGroup::Latency => th().accent,
    }
}

/// The panel's sections as one list of tick rows: the Card's in its fixed order, the Bar's in the
/// order they show, reordered by dragging.
pub(super) fn section_toggles(cfg: &Config, switch_moved: [bool; 7], cx: &mut Context<Settings>) -> Div {
    type Toggle = fn(&mut Config);
    if cfg.style != PanelStyle::Bar {
        // The Card's sections, in the order the panel shows them.
        let sections: [(&str, u32, bool, Toggle); 9] = [
            ("Graph", th().blue, cfg.show_graph, |c| c.show_graph = !c.show_graph),
            ("Lows", th().dim, cfg.show_lows, |c| c.show_lows = !c.show_lows),
            ("Frame gen", th().magenta, cfg.show_framegen, |c| c.show_framegen = !c.show_framegen),
            ("GPU", th().teal, cfg.show_gpu, |c| c.show_gpu = !c.show_gpu),
            ("CPU", th().orange, cfg.show_cpu, |c| c.show_cpu = !c.show_cpu),
            ("VRAM", th().blue, cfg.show_vram, |c| c.show_vram = !c.show_vram),
            ("RAM", th().magenta, cfg.show_ram, |c| c.show_ram = !c.show_ram),
            ("Latency", th().comment, cfg.show_latency, |c| c.show_latency = !c.show_latency),
            ("Verdict", th().orange, cfg.show_verdict, |c| c.show_verdict = !c.show_verdict),
        ];
        return v_flex().gap(px(4.0)).children(sections.into_iter().enumerate().map(|(i, (name, hex, on, toggle))| {
            tick_row(("section", i), name, hex, Some(on), false).on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                toggle(&mut this.cfg);
                this.save();
                cx.notify();
            }))
        }));
    }

    // The Bar's items, in the order they show; drag a row onto another to move it.
    v_flex().gap(px(4.0)).children(cfg.bar_order().into_iter().enumerate().map(|(i, g)| {
        tick_row(("order", i), g.name(), bar_group_color(g), cfg.bar_group_on(g), true)
            .cursor_grab()
            .drag_over::<DragGroup>(|s, _, _, _| s.bg(rgb(th().accent).opacity(0.18)))
            .on_drag(DragGroup(g), |d, _, _, cx| {
                let name = d.0.name();
                cx.new(|_| DragChip(name))
            })
            .on_drop(cx.listener(move |this: &mut Settings, d: &DragGroup, _, cx| {
                this.cfg.move_bar_group(d.0, g);
                this.save();
                cx.notify();
            }))
            .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                this.cfg.toggle_bar_group(g);
                this.save();
                cx.notify();
            }))
            // Frame time: whether a recent hitch turns it red, or it only shows the current frame time.
            .when(g == BarGroup::Frame, |row| {
                row.child(div().w(px(108.0)).flex_none().child(slide_switch(
                    5,
                    ["Live", "Hitch"],
                    cfg.bar_frame_hitch as usize,
                    switch_moved[5],
                    22.0,
                    rgb(bar_group_color(g)).opacity(0.3),
                    th().text,
                    |this, i| this.cfg.bar_frame_hitch = i == 1,
                    cx,
                    None,
                    None,
                )))
            })
            // VRAM and RAM: whose use they count, picked on the row itself.
            .when(matches!(g, BarGroup::Vram | BarGroup::Ram), |row| {
                let system = if g == BarGroup::Vram { cfg.bar_vram_system } else { cfg.bar_ram_system };
                let (k, moved) = if g == BarGroup::Vram { (1, switch_moved[1]) } else { (2, switch_moved[2]) };
                let pick: fn(&mut Settings, usize) = if g == BarGroup::Vram { |this, i| this.cfg.bar_vram_system = i == 1 } else { |this, i| this.cfg.bar_ram_system = i == 1 };
                row.child(div().w(px(108.0)).flex_none().child(slide_switch(k, ["Game", "System"], system as usize, moved, 22.0, rgb(bar_group_color(g)).opacity(0.3), th().text, pick, cx, None, None)))
            })
    }))
}

/// The readout rate (0.1 s, 0.5 s, 1 s or 2 s) as four pills in a dark track, the highlight sliding
/// to the picked one like the Card / Bar / Notch row.
pub(super) fn rate_switch(cfg: &Config, from: usize, cx: &mut Context<Settings>) -> gpui::AnyElement {
    let (h, pad, gap, w) = (26.0f32, 2.0f32, 2.0f32, 180.0f32);
    let seg_w = (w - 2.0 * pad - 3.0 * gap) / 4.0;
    let target = rate_option(cfg);
    let seg_x = |i: usize| pad + i as f32 * (seg_w + gap);
    let (from_x, to_x) = (seg_x(from), seg_x(target));
    let indicator = div()
        .absolute()
        .top(px(pad))
        .h(px(h - 2.0 * pad))
        .w(px(seg_w))
        .rounded(px(5.0))
        .bg(rgb(th().line))
        .shadow_sm()
        .with_animation(
            ("rate-indicator", target),
            Animation::new(Duration::from_millis(220)).with_easing(ease_out_quint()),
            move |d, t| d.left(px(from_x + (to_x - from_x) * t)),
        );
    let pill = |i: usize, rate: OsdRate| {
        let active = rate == cfg.osd_rate;
        div()
            .id(("rate", i))
            .flex_1()
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(5.0))
            .cursor_pointer()
            .text_size(px(11.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(if active { th().text } else { th().muted }))
            .when(!active, |d| d.hover(|s| s.text_color(rgb(th().text))))
            .child(rate.name())
            .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                this.rate_from = rate_option(&this.cfg);
                this.cfg.osd_rate = rate;
                this.save();
                cx.notify();
            }))
    };
    div()
        .relative()
        .w(px(w))
        .h(px(h))
        .rounded(px(6.0))
        .bg(rgb(th().bg_deep))
        .child(indicator)
        .child(
            h_flex()
                .relative()
                .size_full()
                .px(px(pad))
                .gap(px(gap))
                .child(pill(0, OsdRate::Fast))
                .child(pill(1, OsdRate::Half))
                .child(pill(2, OsdRate::One))
                .child(pill(3, OsdRate::Two)),
        )
        .into_any_element()
}

/// A small drawing of a panel style for the Card/Bar/Notch picker: a card, a wide flat bar, or a
/// bar hanging from the top edge.
pub(super) fn style_glyph(kind: &'static str, color: u32) -> Div {
    let c = rgb(color);
    let frame = v_flex().flex_none().w(px(16.0)).h(px(12.0)).items_center().justify_center();
    match kind {
        "card" => frame.child(div().w(px(12.0)).h(px(10.0)).rounded(px(2.5)).bg(c)),
        "bar" => frame.child(div().w(px(16.0)).h(px(6.0)).rounded(px(2.0)).bg(c)),
        _ => frame
            .justify_start()
            .child(div().w(px(16.0)).h(px(1.5)).rounded(px(1.0)).bg(c))
            .child(div().w(px(12.0)).h(px(5.0)).rounded_b(px(2.0)).bg(c)),
    }
}

impl Settings {
    /// Presets: Card, Bar or Notch, in a dark sunken track. A raised accent pill slides to the
    /// chosen one.
    pub(super) fn style_presets(&self, cfg: &Config, cx: &mut Context<Self>) -> Div {
        let target = style_option(cfg);
        let from = if self.style_slide_from == target { target } else { self.style_slide_from };
        let seg_x = |i: usize| STYLE_PAD + i as f32 * (STYLE_SEG_W + STYLE_GAP);
        let (from_x, to_x) = (seg_x(from), seg_x(target));
        let indicator = div()
            .absolute()
            .top(px(STYLE_PAD))
            .h(px(STYLE_H - 2.0 * STYLE_PAD))
            .w(px(STYLE_SEG_W))
            .rounded(px(6.0))
            .bg(rgb(th().primary))
            .shadow_sm()
            .with_animation(
                ("style-indicator", target),
                Animation::new(Duration::from_millis(220)).with_easing(ease_out_quint()),
                move |d, t| d.left(px(from_x + (to_x - from_x) * t)),
            );
        let style_pill = |i: usize, label: &'static str, symbol: &'static str, active: bool, style: PanelStyle, notch: bool| {
            div()
                .id(("style", i))
                .flex_1()
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .rounded(px(6.0))
                .cursor_pointer()
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)

                .text_color(rgb(if active { th().on_primary } else { th().text_2 }))
                .when(!active, |d| d.hover(|s| s.text_color(rgb(th().text))))
                .child(style_glyph(symbol, if active { th().on_primary } else { th().muted }))
                .child(label)
                .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                    this.style_slide_from = style_option(&this.cfg);
                    this.cfg.style = style;
                    this.cfg.bar_notch = notch;
                    this.selected = Part::Panel;
                    this.save();
                    cx.notify();
                }))
        };
        div()
            .relative()
            .w_full()
            .h(px(STYLE_H))
            .rounded(px(RADIUS))
            .bg(rgb(th().bg_deep))
            .child(indicator)
            .child(
                h_flex()
                    .relative()
                    .size_full()
                    .p(px(STYLE_PAD))
                    .gap(px(STYLE_GAP))
                    .child(style_pill(0, "Card", "card", target == 0, PanelStyle::Card, cfg.bar_notch))
                    .child(style_pill(1, "Bar", "bar", target == 1, PanelStyle::Bar, false))
                    .child(style_pill(2, "Notch", "notch", target == 2, PanelStyle::Bar, true)),
            )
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

    /// Slides the preview stage out or back in.
    pub(super) fn preview_toggle(&self, compact: bool, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        div()
            .id("preview-toggle")
            .debug_selector(|| "preview-toggle".to_string())
            .flex_none()
            .w(px(40.0))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.bg(rgb(th().surface)).text_color(rgb(th().text)))
            // The preview stage is on the right of the column: open or close it.
            .child(icon(if compact { "right_panel_close" } else { "right_panel_open" }, 16.0, th().muted))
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
        let tab_w = 1.0 / Page::ALL.len() as f32;
        let (tab_from, tab_to) = (slide.unwrap_or(page).index() * tab_w, page.index() * tab_w);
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
                .child(div().relative().size_full().child(tab_mark).child(h_flex().relative().size_full().children(Page::ALL.into_iter().enumerate().map(|(i, p)| {
                    let active = page == p;
                    h_flex()
                        .id(("tab", i))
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
                            this.style_slide_from = style_option(&this.cfg);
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
            let on = part.shown(cfg);
            // Widgets are placed by dragging them on the preview, so only the stats panel has options
            // to open. Frame pacing and Latency have nothing to set but on/off: a slim row whose click
            // flips the switch, never opened or highlighted.
            let can_open = part == Part::Panel;
            let open = can_open && self.open == Some(part);
            let simple = !can_open;
            let header = h_flex()
                .id(("part-row", i))
                .px(px(12.0))
                .py(px(if simple { 8.0 } else { 10.0 }))
                .gap(px(10.0))
                .items_center()
                .cursor_pointer()
                .when(simple, |d| d.rounded(px(RADIUS)).hover(|s| s.bg(rgb(th().surface))))
                // Its icon in a chip tinted with its colour.
                .child(
                    div()
                        .flex_none()
                        .size(px(if simple { 24.0 } else { 28.0 }))
                        .rounded(px(6.0))
                        .bg(rgb(part.color()).opacity(if on { 0.13 } else { 0.06 }))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(part.icon(), if simple { 14.0 } else { 16.0 }, if on { part.color() } else { th().muted })),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(div().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(if on { th().text } else { th().muted })).child(part.name())),
                )
                .child(
                    div()
                        .id(("part-switch", i))
                        .child(switch_in("part", i, on, part.color(), self.switch_moving("part", i, on)))
                        .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                            part.toggle(&mut this.cfg);
                            this.selected = part;
                            this.save();
                            cx.stop_propagation();
                            cx.notify();
                        })),
                )
                .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                    if simple {
                        part.toggle(&mut this.cfg);
                        this.save();
                    } else {
                        this.selected = part;
                        this.toggle_card(part);
                    }
                    cx.notify();
                }));
            // Cards a step above the column; the open one lifts to the lighter surface.
            let mut card = v_flex()
                .rounded(px(RADIUS))
                .bg(rgb(if open { th().surface } else { th().line_soft }))
                .child(header);
            // The options slide down when the card opens and back up when it closes: the body's
            // height, measured as it lays out, is the length of the slide.
            let turns = self.card_anim[i];
            if can_open && (open || turns > 0) {
                let mut body = v_flex().flex_none().px(px(12.0)).pt(px(2.0)).pb(px(12.0)).gap(px(10.0));
                if part == Part::Panel {
                    body = body.child(self.style_presets(cfg, cx)).child(section_toggles(cfg, self.switch_moved, cx));
                }
                let measured = self.body_h[i].clone();
                let body = body.relative().child(
                    canvas(move |b, _, _| measured.set(b.size.height.as_f32()), |_, _, _, _| {}).absolute().top_0().left_0().size_full(),
                );
                let full = match self.body_h[i].get() {
                    h if h > 0.0 => h,
                    _ => 600.0,
                };
                let slot = v_flex().overflow_hidden().child(body);
                if turns == 0 {
                    card = card.child(slot);
                } else {
                    card = card.child(slot.with_animation(
                        ("card-body", i * 100_000 + turns),
                        Animation::new(Duration::from_millis(240)).with_easing(ease_out_quint()),
                        move |d, t| {
                            let k = if open { t } else { 1.0 - t };
                            d.max_h(px(k * full)).opacity(k)
                        },
                    ));
                }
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
        // What closing the window does: quit Kasumi, or keep the overlay running from the tray.
        let quits = cfg.quits_on_close();
        let theme_open = self.theme_open;
        let cur_name = crate::theme::list().iter().find(|t| t.0 == cfg.theme).map_or("Kasumi", |t| t.1);
        let theme_header = v_flex()
            .id("theme-button")
            .debug_selector(|| "theme-button".to_string())
            .px(px(12.0))
            .pt(px(12.0))
            .pb(px(12.0))
            .gap(px(12.0))
            .cursor_pointer()
            .rounded_t(px(RADIUS))
            .bg(rgb(th().line).opacity(if theme_open { 0.9 } else { 0.5 }))
            .hover(|s| s.bg(rgb(th().line).opacity(0.8)))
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
                    .child(h_flex().flex_none().gap(px(2.0)).items_center().text_size(px(11.5)).text_color(rgb(th().muted)).child("Change").child(icon("chevron_right", 13.0, th().muted))),
            )
            .child(h_flex().h(px(6.0)).gap(px(4.0)).children([th().red, th().orange, th().yellow, th().green, th().teal, th().blue, th().magenta].map(|c| div().flex_1().h_full().rounded(px(3.0)).bg(rgb(c)))))
            .on_click(cx.listener(|this: &mut Settings, _: &ClickEvent, window, cx| this.open_themes(window, cx)));
        let seg = |control: gpui::AnyElement| div().w(px(140.0)).flex_none().child(control);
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
                        seg(slide_switch(
                            0,
                            ["Clear", "Opaque"],
                            solid as usize,
                            self.switch_moved[0],
                            26.0,
                            rgb(th().line),
                            th().text,
                            |this, i| this.cfg.opacity = if i == 1 { crate::config::OPAQUE } else { crate::config::TRANSPARENT },
                            cx,
                            None,
                            None,
                        )),
                    ))
                    .child(setting_row(
                        "timer",
                        th().green,
                        "Readouts",
                        div().w(px(180.0)).flex_none().child(rate_switch(cfg, self.rate_from, cx)),
                    ))
                    .child(setting_row(
                        "power",
                        th().orange,
                        "On close",
                        seg(slide_switch(
                            3,
                            ["Quit", "Tray"],
                            (!quits) as usize,
                            self.switch_moved[3],
                            26.0,
                            rgb(th().line),
                            th().text,
                            |this, i| this.cfg.close_quits = i == 0,
                            cx,
                            None,
                            None,
                        )),
                    ))
                    .child(setting_row(
                        "power",
                        th().teal,
                        "On launch",
                        seg(slide_switch(
                            6,
                            ["Window", "Tray"],
                            cfg.start_in_tray as usize,
                            self.switch_moved[6],
                            26.0,
                            rgb(th().line),
                            th().text,
                            |this, i| this.cfg.start_in_tray = i == 1,
                            cx,
                            None,
                            None,
                        )),
                    )),
            )
    }

    /// The settings column: the tabs and the page under them, sliding between pages.
    ///
    /// Both pages are built (each from its own pieces) so the old one can slide out while the new
    /// one slides in.
    pub(super) fn page_view(&mut self, compact_view: bool, cx: &mut Context<Self>) -> Div {
        let cfg = &self.cfg.clone();
        let (page, turn) = (self.page, self.page_turn);
        let slide = self.page_sliding_out();
        let mut widgets_body = Some(v_flex().gap(px(10.0)).children(self.widget_cards(cfg, cx)));
        let mut general_body = Some(
            v_flex()
                .gap(px(10.0))
                .child(self.general_card(cfg, cx))
                .child(group("Hotkeys", self.hotkey_rows(cfg, cx)))
                .child(self.update_card(cx))
                .child(self.reset_row(cx)),
        );
        let mut take = |p: Page| match p {
            Page::Widgets => widgets_body.take().unwrap_or_else(v_flex),
            Page::General => general_body.take().unwrap_or_else(v_flex),
        };
        let body = take(page);
        let old_body = slide.map(&mut take);
        // Later tabs enter from the right and the earlier page leaves to the left, and the other way back.
        let dir = match slide {
            Some(old) if old.index() > page.index() => -1.0,
            _ => 1.0,
        };
        let travel = INSPECTOR_W;
        // With the preview closed, the overlay switch leaves its footer for the top of the column.
        let top_pill = compact_view.then(|| div().flex_none().px(px(12.0)).pt(px(12.0)).child(self.overlay_pill(true, cx)));
        v_flex()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .children(top_pill)
            .child(self.tabs(slide, cx))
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
