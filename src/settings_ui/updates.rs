//! Checking for, downloading and installing a newer release.

use super::*;

/// Where the update card stands.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum UpdateState {
    Idle,
    Checking,
    UpToDate,
    Installing,
    Ready,
    Restarting,
    Failed(String),
}

/// How long a card's icon stays lit after a click that leads to it.
const LIT: Duration = Duration::from_millis(1600);

/// "0.4.0" as people say it: "0.4". A fix keeps its number ("0.4.1").
pub(super) fn short_version(v: &str) -> String {
    match v.strip_suffix(".0") {
        Some(short) if short.contains('.') => short.to_string(),
        _ => v.to_string(),
    }
}

/// How lit an icon is that was pointed at `began` (0 to 1), and how high it is in its two hops.
pub(super) fn hop(began: Option<std::time::Instant>) -> (f32, f32) {
    let t = began.map_or(1.0, |b| (b.elapsed().as_secs_f32() / LIT.as_secs_f32()).min(1.0));
    // Whole for the first half, then fading. The hops are over by then.
    let lit = (t / 0.08).min(1.0) * (1.0 - ((t - 0.5) / 0.5).max(0.0)).powi(2);
    let h = (t / 0.45).min(1.0);
    (lit, (h * std::f32::consts::TAU).sin().abs() * (1.0 - 0.6 * h) * 6.0)
}

impl Settings {
    /// The same for a widget's card, after a click on the widget in the preview.
    pub(super) fn point_at_part(&mut self, part: Part) {
        // Not before its page has slid in.
        let wait = Duration::from_millis(250).saturating_sub(self.page_changed.elapsed());
        self.part_flash = Some((part, std::time::Instant::now() + wait));
    }

    /// Draws the eye to the update card: its icon fills with yellow and hops twice, once the page has slid in.
    pub(super) fn point_at_card(&mut self) {
        self.card_flash = Some(std::time::Instant::now() + Duration::from_millis(250));
    }

    /// Whether a card is still lit, or was a moment ago: one draw past the end, so it settles on its own colour.
    pub(super) fn card_lit(&self) -> bool {
        self.card_flash.into_iter().chain(self.part_flash.map(|(_, b)| b)).any(|b| b.elapsed() < LIT + Duration::from_millis(40))
    }

    /// The "Check now" button: asks GitHub and shows the answer on the update card.
    pub(super) fn check_now(&mut self, cx: &mut Context<Self>) {
        if matches!(self.update_state, UpdateState::Checking | UpdateState::Installing | UpdateState::Restarting) {
            return;
        }
        crate::collector::startup_log("settings", "check now: started");
        self.update_state = UpdateState::Checking;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let started = std::time::Instant::now();
            let found = cx.background_executor().spawn(async { crate::update::check() }).await;
            crate::collector::startup_log("settings", &format!("check now: answer {:?}", found.as_ref().map(|r| r.as_ref().map(|r| r.version.clone()))));
            if let Some(rest) = std::time::Duration::from_millis(600).checked_sub(started.elapsed()) {
                cx.background_executor().timer(rest).await;
            }
            let _ = this.update(cx, |t: &mut Settings, cx| {
                match found {
                    Ok(Some(r)) if crate::update::is_newer(&r.version, env!("CARGO_PKG_VERSION")) => {
                        t.update = Some(r);
                        t.update_state = UpdateState::Idle;
                    }
                    Ok(_) => {
                        t.update = None;
                        t.update_state = UpdateState::UpToDate;
                    }
                    Err(e) => t.update_state = UpdateState::Failed(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The "Update" button: downloads the release and checks it, then waits for the person to restart.
    pub(super) fn download_update(&mut self, cx: &mut Context<Self>) {
        let Some(release) = self.update.clone() else { return };
        if release.exe_url.is_none() {
            crate::update::open(&release.url);
            return;
        }
        if matches!(self.update_state, UpdateState::Checking | UpdateState::Installing | UpdateState::Restarting) {
            return;
        }
        self.update_state = UpdateState::Installing;
        self.update_toast = false;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let done = cx.background_executor().spawn(async move { crate::update::download_update(&release) }).await;
            if done.is_ok() {
                // Run the bar to full and let it rest a beat, then show the result.
                let _ = this.update(cx, |t: &mut Settings, cx| {
                    t.bar_full = true;
                    cx.notify();
                });
                cx.background_executor().timer(Duration::from_millis(650)).await;
            }
            let _ = this.update(cx, |t: &mut Settings, cx| {
                t.bar_full = false;
                t.update_state = match done {
                    Ok(()) => UpdateState::Ready,
                    Err(e) => UpdateState::Failed(e),
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// The "Restart" button, once the update is downloaded: swaps the program in and starts it.
    pub(super) fn restart_update(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.update_state, UpdateState::Ready) {
            return;
        }
        self.update_state = UpdateState::Restarting;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let done = cx.background_executor().spawn(async { crate::update::restart_update() }).await;
            let _ = this.update(cx, |t: &mut Settings, cx| {
                match done {
                    // The new copy waits for this one to end, so ask every copy to quit.
                    Ok(()) => {
                        crate::quit::ask_all();
                    }
                    Err(e) => t.update_state = UpdateState::Failed(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Starts the update icon's next pulse if it is time. It rests on the page with the update card, and while an update runs.
    pub(super) fn pulse_update_icon(&mut self, cx: &mut Context<Self>) {
        let pointed = self.hovers.get("update-button").is_some_and(|h| h.on);
        let busy = matches!(self.update_state, UpdateState::Installing | UpdateState::Ready | UpdateState::Restarting);
        let since = self.update_pulse.map_or(Duration::MAX, |(began, _)| began.elapsed());
        let due = if pointed { since >= PULSE } else { since >= PULSE_REST && self.page != Page::General && !busy };
        if self.update.is_some() && due && window_seen() {
            self.update_pulse = Some((std::time::Instant::now(), pointed));
            cx.notify();
        }
    }

    /// A newer release exists: a yellow badge with an arrow down right behind the version, which leads to the update card. It
    /// pulses now and then; under the pointer it pulses on, its arrow dropping through it each time.
    pub(super) fn update_icon(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        self.update.as_ref()?;
        Some(
            update_mark(self.update_pulse.map(|(began, pointed)| (began.elapsed(), pointed)))
                .id("update-button")
                .debug_selector(|| "update-button".to_string())
                .cursor_pointer()
                .on_hover(cx.listener(|this: &mut Settings, over: &bool, _, cx| {
                    this.hovers.insert("update-button", Hover::turned(this.hovers.get("update-button").copied(), *over));
                    if *over {
                        this.pulse_update_icon(cx);
                    }
                    cx.notify();
                }))
                .on_click(cx.listener(|this: &mut Settings, _: &ClickEvent, _, cx| {
                    this.update_toast = false;
                    this.set_page(Page::General);
                    this.point_at_card();
                    cx.notify();
                }))
                .with_animation("update-button-in", Animation::new(Duration::from_millis(300)).with_easing(ease_out_quint()), |d, t| d.opacity(t)),
        )
    }

    /// What an install is doing, short enough for one line, and how far along it is (0 to 1) for the bar.
    pub(super) fn install_progress() -> (&'static str, f32) {
        use std::sync::atomic::Ordering::Relaxed;
        let (done, total) = (crate::update::DONE.load(Relaxed), crate::update::TOTAL.load(Relaxed));
        match crate::update::stage() {
            Some(crate::update::Stage::Downloading) if total > 0 => {
                let f = (done as f32 / total as f32).clamp(0.0, 1.0);
                ("Downloading…", f * 0.9)
            }
            Some(crate::update::Stage::Downloading) | None => ("Downloading…", 0.0),
            Some(crate::update::Stage::Checking) => ("Checking…", 0.92),
            Some(crate::update::Stage::Saving) => ("Saving…", 0.96),
            Some(crate::update::Stage::Restarting) => ("Restarting…", 1.0),
        }
    }

    /// Ease the drawn bar toward the real progress; one animation frame at a time (see `render`).
    pub(super) fn ease_install_bar(&mut self, install_fraction: f32) {
        if matches!(self.update_state, UpdateState::Installing | UpdateState::Restarting) {
            let target = if self.bar_full { 1.0 } else { install_fraction };
            let gap = target - self.bar_shown;
            self.bar_shown = if gap.abs() < 0.002 { target } else { self.bar_shown + gap * 0.16 };
        } else {
            self.bar_shown = 0.0;
        }
    }

    /// The update card's button, for the step that comes next.
    /// The button stays put while it works, greyed out and saying what is going on, so the row doesn't change shape.
    pub(super) fn update_action(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let install_fraction = self.bar_shown;
        let busy = matches!(self.update_state, UpdateState::Checking | UpdateState::Installing | UpdateState::Restarting);
        let btn_key = match &self.update_state {
            UpdateState::Idle | UpdateState::UpToDate => 0,
            UpdateState::Checking => 1,
            UpdateState::Installing => 2,
            UpdateState::Ready => 3,
            UpdateState::Restarting => 4,
            UpdateState::Failed(_) => 5,
        } + self.update.is_some() as usize * 10;
        let btn_inner = {
            let (label, primary) = match (&self.update, &self.update_state) {
                (_, UpdateState::Checking) => ("Checking…", false),
                (_, UpdateState::Installing) => ("Updating…", false),
                (_, UpdateState::Restarting) => ("Restarting…", false),
                (_, UpdateState::Ready) => ("Restart", true),
                (Some(r), UpdateState::Idle | UpdateState::UpToDate) => (if r.exe_url.is_some() { "Update" } else { "Open page" }, true),
                (_, UpdateState::Failed(_)) => ("Try again", false),
                _ => ("Check now", false),
            };
            let progress = matches!(self.update_state, UpdateState::Installing);
            // Filled for the step that finishes an update.
            let rest = if primary { rgb(th().primary) } else { rgb(th().line) };
            let hot = mix(rest, rgb(th().text), 0.14);
            // While an update downloads, the button is its bar: the fill grows across it and the label says how far.
            let label = label.to_string();
            let button = div()
                .id("update-action")
                .debug_selector(|| "update-action".to_string())
                .flex_none()
                .relative()
                .overflow_hidden()
                .min_w(px(84.0))
                .px(px(10.0))
                .h(px(if progress { 8.0 } else { 28.0 }))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(if progress { 4.0 } else { 6.0 }))
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(if progress { if install_fraction > 0.5 { th().on_primary } else { th().text } } else if busy { th().muted } else if primary { th().on_primary } else { th().text }))
                .bg(if progress { rgb(th().line) } else if busy { rgb(th().line).opacity(0.5) } else { rest })
                .when(progress, |d| {
                    d.child(
                        div()
                            .absolute()
                            .left_0()
                            .top_0()
                            .bottom_0()
                            .w(gpui::relative(install_fraction))
                            .rounded(px(4.0))
                            .bg(rgb(th().green)),
                    )
                })
                .when(!progress, |d| d.child(label));
            if busy {
                button.into_any_element()
            } else {
                let button = button
                    .cursor_pointer()
                    .active(|s| s.opacity(0.7))
                    .on_hover(cx.listener(|this: &mut Settings, over: &bool, _, cx| {
                        this.hovers.insert("update-action", Hover::turned(this.hovers.get("update-action").copied(), *over));
                        cx.notify();
                    }))
                    .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                        crate::collector::startup_log("settings", "update button clicked");
                        match (&this.update_state, this.update.is_some()) {
                            (UpdateState::Ready, _) => this.restart_update(cx),
                            (UpdateState::Failed(_), _) => this.check_now(cx),
                            (_, true) => this.download_update(cx),
                            _ => this.check_now(cx),
                        }
                    }));
                hover_fade(button, self.hovers.get("update-action").copied(), rest, hot, |e, c| e.bg(c)).into_any_element()
            }
        };
        div().flex_none().child(btn_inner).with_animation(
            ("update-btn", btn_key),
            Animation::new(Duration::from_millis(240)).with_easing(ease_out_quint()),
            |d, t| d.opacity(0.25 + 0.75 * t),
        )
    }

    /// The update card: the running version, whether a newer one exists, and the button for the step
    /// that comes next (check, or download and install).
    pub(super) fn update_card(&mut self, cx: &mut Context<Self>) -> Div {
        let running = env!("CARGO_PKG_VERSION");
        let (install_text, install_fraction) = Self::install_progress();
        self.ease_install_bar(install_fraction);
        let (u_symbol, u_color, u_title, u_sub, u_sub_color) = match (&self.update, &self.update_state) {
            (_, UpdateState::Installing) => ("package-plus", th().yellow, "Updating".to_string(), install_text.to_string(), th().muted),
            (_, UpdateState::Restarting) => ("package-open", th().yellow, "Updating".to_string(), "Restarting…".to_string(), th().muted),
            (r, UpdateState::Ready) => ("package-open", th().yellow, r.as_ref().map_or_else(|| String::from("Update ready"), |r| format!("Kasumi {} ready", r.version)), "Restart to finish".to_string(), th().muted),
            (_, UpdateState::Checking) => ("refresh", th().yellow, format!("Kasumi {running}"), "Checking…".to_string(), th().muted),
            (_, UpdateState::Failed(e)) => ("close", th().danger, format!("Kasumi {running}"), e.clone(), th().danger),
            (Some(r), _) => ("package-plus", th().yellow, format!("Kasumi {} available", r.version), format!("You have {running}"), th().muted),
            (None, UpdateState::UpToDate) => ("package-x", th().yellow, format!("Kasumi {running}"), "You're up to date".to_string(), th().muted),
            (None, UpdateState::Idle) => ("package-question", th().yellow, format!("Kasumi {running}"), "Not checked yet".to_string(), th().muted),
        };
        let spinning = matches!(self.update_state, UpdateState::Checking);
        let state_key = match &self.update_state {
            UpdateState::Idle => 0,
            UpdateState::Checking => 1,
            UpdateState::UpToDate => 2,
            UpdateState::Installing => 3,
            UpdateState::Failed(_) => 4,
            UpdateState::Ready => 5,
            UpdateState::Restarting => 6,
        } + self.update.is_some() as usize * 10;
        let (lit, hop) = hop(self.card_flash);
        let u_icon = if spinning {
            icon(u_symbol, 16.0, u_color)
                .with_animation(
                    "update-spin",
                    Animation::new(Duration::from_millis(900)).repeat(),
                    |s, t| s.with_transformation(gpui::Transformation::rotate(gpui::percentage(t))),
                )
                .into_any_element()
        } else {
            icon(u_symbol, 16.0, u_color).text_color(mix(rgb(u_color), rgb(th().bg_deep), lit)).into_any_element()
        };
        let u_chip = div().flex_none().relative().top(px(-hop)).size(px(28.0)).rounded(px(6.0)).bg(rgb(u_color).opacity(0.13 + 0.87 * lit)).flex().items_center().justify_center().child(u_icon);
        let version_row = h_flex()
            .py(px(8.0))
            .gap(px(10.0))
            .items_center()
            .child(u_chip)
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(0.0))
                    .child(div().text_size(px(13.0)).font_weight(FontWeight::MEDIUM).text_color(rgb(th().text)).whitespace_nowrap().overflow_hidden().text_ellipsis().child(u_title))
                    .child(div().text_size(px(11.0)).text_color(rgb(u_sub_color)).child(u_sub)),
            )
            .child(self.update_action(cx))
            .with_animation(
                ("update-state", state_key),
                Animation::new(Duration::from_millis(260)).with_easing(ease_out_quint()),
                |d, t| d.opacity(0.3 + 0.7 * t),
            );
        v_flex()
            .rounded(px(RADIUS))
            .bg(rgb(th().line_soft))
            .px(px(12.0))
            .py(px(4.0))
            .child(setting_row(
                "refresh",
                th().green,
                "Check for updates",
                div().w(px(100.0)).flex_none().child(slide_switch(
                    3,
                    ["On", "Off"],
                    (!self.cfg.check_updates) as usize,
                    self.switch_moved[3],
                    |this, i| {
                        this.cfg.check_updates = i == 0;
                        if i == 1 {
                            this.update = None;
                            this.update_toast = false;
                        }
                    },
                    cx,
                )),
            ))
            .child(div().h(px(1.0)).bg(rgb(th().line)).opacity(0.6))
            .child(version_row)
    }

    /// The toast about a newer release: it drops out from under the title bar, and after a few seconds goes back up as
    /// it fades. The icon beside the version stays.
    pub(super) fn update_notice(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        // Down, and back up.
        const DROP: Duration = Duration::from_millis(650);
        const LEAVE: Duration = Duration::from_millis(600);
        const STAYS: Duration = Duration::from_secs(8);
        // The window comes up first, then the toast.
        const AFTER: Duration = Duration::from_millis(400);
        // The check runs while the window is hidden too: the toast waits until it can be seen.
        if self.toast_turn.0 != self.update_toast && (!self.update_toast || window_seen()) {
            let wait = if self.update_toast { AFTER } else { Duration::ZERO };
            self.toast_turn = (self.update_toast, Some(std::time::Instant::now() + wait));
            if self.update_toast {
                if let Some(r) = &self.update {
                    crate::update::told(&r.version);
                }
                self.hovers.remove("update-notice");
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(AFTER + DROP + STAYS).await;
                    // Not from under the pointer.
                    while this.update(cx, |t: &mut Settings, _| t.update_toast && t.hovers.get("update-notice").is_some_and(|h| h.on)).unwrap_or(false) {
                        cx.background_executor().timer(Duration::from_millis(1000)).await;
                    }
                    let _ = this.update(cx, |t: &mut Settings, cx| {
                        t.update_toast = false;
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        let (shown, began) = self.toast_turn;
        let past = began?.elapsed();
        let takes = if shown { DROP } else { LEAVE };
        if past < takes {
            window.request_animation_frame();
        } else if !shown {
            return None;
        }
        let t = (past.as_secs_f32() / takes.as_secs_f32()).min(1.0);
        // It settles into place, and sets off gently.
        let out = if shown { 1.0 - (1.0 - t).powi(3) } else { 1.0 - t * t * (3.0 - 2.0 * t) };
        let (yellow, dark, text) = (rgb(th().yellow), rgb(th().bg_deep), rgb(th().text));
        let tint = mix(rgb(th().bg), yellow, 0.16);
        // The version it comes from, and the arrow: between the words and the tint.
        let quiet = mix(tint, mix(yellow, text, 0.5), 0.62);
        self.update.clone().map(|r| {
            let url = r.url.clone();
            let update = div()
                .id("update-download")
                .flex_none()
                .px(px(12.0))
                .h(px(28.0))
                .flex()
                .items_center()
                .rounded(px(6.0))
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(dark)
                .bg(yellow)
                .cursor_pointer()
                .hover(move |s| s.bg(mix(yellow, text, 0.3)))
                .active(|s| s.opacity(0.8))
                .child("Update")
                .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                    if this.update.as_ref().is_some_and(|r| r.exe_url.is_some()) { this.download_update(cx); } else { crate::update::open(&url); }
                    this.update_toast = false;
                    // The card there shows how far it is.
                    this.set_page(Page::General);
                    this.point_at_card();
                    cx.notify();
                }));
            let toast = h_flex()
                .id("update-notice")
                .debug_selector(|| "update-notice".to_string())
                .occlude()
                .on_hover(cx.listener(|this: &mut Settings, over: &bool, _, _| {
                    this.hovers.insert("update-notice", Hover::turned(this.hovers.get("update-notice").copied(), *over));
                }))
                .absolute()
                .left(px(12.0))
                // Right over the overlay's switch, as big as it is.
                .top(px(12.0 - 68.0 * (1.0 - out)))
                .opacity(out)
                .w(px(INSPECTOR_W - 2.0 * 12.0))
                .h(px(44.0))
                .gap(px(10.0))
                .items_center()
                .px(px(8.0))
                .rounded(px(RADIUS))
                .bg(tint)
                .shadow_md()
                .child(div().flex_none().size(px(28.0)).rounded(px(6.0)).bg(yellow).flex().items_center().justify_center().child(icon("package-plus", 16.0, th().bg_deep)))
                .child(
                    h_flex()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(7.0))
                        .items_center()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(quiet)
                        .child(div().text_color(text).child("Kasumi"))
                        .child(short_version(env!("CARGO_PKG_VERSION")))
                        .child("→")
                        .child(div().text_color(yellow).child(short_version(&r.version))),
                )
                .child(update);
            div().absolute().left_0().right_0().top(px(TITLEBAR_H)).h(px(90.0)).overflow_hidden().child(toast)
        })
    }
}

/// How long a pulse of the update icon takes, how often one may start, and how long it rests when nobody points at it.
pub(super) const PULSE: Duration = Duration::from_millis(900);
pub(super) const PULSE_EVERY: Duration = Duration::from_millis(1100);
const PULSE_REST: Duration = Duration::from_millis(3000);

/// The title bar's update icon. `pulse`: how long ago the last one began,
/// and whether the pointer was on it then, which sends the arrow through.
fn update_mark(pulse: Option<(Duration, bool)>) -> Div {
    const BADGE: f32 = 16.0;
    const ARROW: f32 = 10.0;
    let yellow = rgb(th().yellow);
    let done = |of: f32| pulse.map_or(1.0, |(t, _)| (t.as_secs_f32() / (PULSE.as_secs_f32() * of)).min(1.0));
    let circle = |size: f32| div().absolute().left(px((BADGE - size) / 2.0)).top(px((BADGE - size) / 2.0)).size(px(size)).rounded_full();
    let ring = 1.0 - (1.0 - done(1.0)).powi(2);
    // The arrow leaves at the bottom and comes in again from above.
    let run = if pulse.is_some_and(|(_, pointed)| pointed) { crate::shown::smoothstep(done(0.6)) } else { 1.0 };
    let (off, seen) = if run < 0.5 { (run, 1.0 - 2.0 * run) } else { (run - 1.0, 2.0 * run - 1.0) };
    let arrow = icon("update_arrow", ARROW, 0).absolute().left(px((BADGE - ARROW) / 2.0)).top(px((BADGE - ARROW) / 2.0 + BADGE * off));
    h_flex().flex_none().h_full().pl(px(6.0)).pr(px(8.0)).items_center().child(
        div()
            .relative()
            .size(px(BADGE))
            .when(ring < 1.0, |d| d.child(circle(BADGE + 14.0 * ring).bg(yellow.opacity(0.5 * (1.0 - ring)))))
            .child(circle(BADGE).bg(yellow).overflow_hidden().child(arrow.text_color(rgb(th().bg_deep).opacity(seen)))),
    )
}
