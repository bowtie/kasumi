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

impl Settings {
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

    /// A newer release exists: a download icon beside the preview toggle opens its page.
    pub(super) fn update_button(&self) -> Option<gpui::Stateful<Div>> {
        self.update.clone().map(|r| {
            div()
                .id("update-button")
                .debug_selector(|| "update-button".to_string())
                .flex_none()
                .w(px(40.0))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|s| s.bg(rgb(th().surface)))
                .child(icon("package-plus", 16.0, th().accent))
                .on_click(move |_, _, _| crate::update::open(&r.url))
        })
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
                .bg(if progress { rgb(th().line) } else if busy { rgb(th().line).opacity(0.5) } else if primary { rgb(th().primary) } else { rgb(th().line) })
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
                let rest = if primary { rgb(th().primary) } else { rgb(th().line) };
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
                hover_fade(button, self.hovers.get("update-action").copied(), rest, mix(rest, rgb(th().text), 0.14), |e, c| e.bg(c)).into_any_element()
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
            (_, UpdateState::Installing) => ("package-plus", th().accent, "Updating".to_string(), install_text.to_string(), th().muted),
            (_, UpdateState::Restarting) => ("package-open", th().yellow, "Updating".to_string(), "Restarting…".to_string(), th().muted),
            (r, UpdateState::Ready) => ("package-open", th().yellow, r.as_ref().map_or_else(|| String::from("Update ready"), |r| format!("Kasumi {} ready", r.version)), "Restart to finish".to_string(), th().muted),
            (_, UpdateState::Checking) => ("refresh", th().accent, format!("Kasumi {running}"), "Checking…".to_string(), th().muted),
            (_, UpdateState::Failed(e)) => ("close", th().danger, format!("Kasumi {running}"), e.clone(), th().danger),
            (Some(r), _) => ("package-plus", th().accent, format!("Kasumi {} available", r.version), format!("You have {running}"), th().muted),
            (None, UpdateState::UpToDate) => ("package-x", th().muted, format!("Kasumi {running}"), "You're up to date".to_string(), th().muted),
            (None, UpdateState::Idle) => ("package-question", th().muted, format!("Kasumi {running}"), "Not checked yet".to_string(), th().muted),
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
        let u_icon = if spinning {
            icon(u_symbol, 16.0, u_color)
                .with_animation(
                    "update-spin",
                    Animation::new(Duration::from_millis(900)).repeat(),
                    |s, t| s.with_transformation(gpui::Transformation::rotate(gpui::percentage(t))),
                )
                .into_any_element()
        } else {
            icon(u_symbol, 16.0, u_color).into_any_element()
        };
        let u_chip = div().flex_none().size(px(28.0)).rounded(px(6.0)).bg(rgb(u_color).opacity(0.13)).flex().items_center().justify_center().child(u_icon);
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
                    4,
                    ["On", "Off"],
                    (!self.cfg.check_updates) as usize,
                    self.switch_moved[4],
                    26.0,
                    rgb(th().line),
                    th().text,
                    |this, i| {
                        this.cfg.check_updates = i == 0;
                        if i == 1 {
                            this.update = None;
                            this.update_toast = false;
                        }
                    },
                    cx,
                    None,
                    None,
                )),
            ))
            .child(div().h(px(1.0)).bg(rgb(th().line)).opacity(0.6))
            .child(version_row)
    }

    /// The notice about a newer release, over the bottom of the settings column.
    pub(super) fn update_notice(&self, cx: &mut Context<Self>) -> Option<Div> {
        self.update.clone().filter(|_| self.update_toast).map(|r| {
            let url = r.url.clone();
            h_flex()
                .absolute()
                .left(px(12.0))
                .bottom(px(12.0))
                .w(px(INSPECTOR_W - 2.0 * 12.0))
                .gap(px(10.0))
                .items_center()
                .px(px(12.0))
                .py(px(10.0))
                .rounded(px(RADIUS))
                .bg(rgb(th().bg_deep))
                .shadow_md()
                .child(chip("package-plus", th().accent))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(div().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(th().text)).child(format!("Kasumi {} is out", r.version)))
                        .child(div().text_size(px(11.0)).text_color(rgb(th().muted)).child("Update now, or find it under General")),
                )
                .child(hover_fade(
                    div()
                        .id("update-download")
                        .flex_none()
                        .px(px(12.0))
                        .h(px(30.0))
                        .flex()
                        .items_center()
                        .rounded(px(6.0))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(th().on_primary))
                        .bg(rgb(th().primary))
                        .cursor_pointer()
                        .active(|s| s.opacity(0.7))
                        .child("Update")
                        .on_hover(cx.listener(|this: &mut Settings, over: &bool, _, cx| {
                            this.hovers.insert("update-download", Hover::turned(this.hovers.get("update-download").copied(), *over));
                            cx.notify();
                        }))
                        .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                            if this.update.as_ref().is_some_and(|r| r.exe_url.is_some()) { this.download_update(cx); } else { crate::update::open(&url); }
                            this.update_toast = false;
                            cx.notify();
                        })),
                    self.hovers.get("update-download").copied(),
                    rgb(th().primary),
                    mix(rgb(th().primary), rgb(th().text), 0.14),
                    |e, c| e.bg(c),
                ))
                .child(self.x_button("update-dismiss", 26.0, 14.0, rgb(th().surface), cx, |this, cx| {
                    this.update_toast = false;
                    cx.notify();
                }))
        })
    }
}
