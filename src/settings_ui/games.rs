//! The game picker, and what is known of the game being followed.

use super::*;

/// A program's icon from its executable, `size` px square, as a PNG; None when it has none.
pub(super) fn exe_icon_png(path: &str, size: u32) -> Option<Vec<u8>> {
    use windows::core::PCWSTR;
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
    };
    use windows::Win32::UI::Shell::SHDefExtractIconW;
    use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};
    unsafe {
        let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
        let mut large = HICON::default();
        SHDefExtractIconW(PCWSTR(wide.as_ptr()), 0, 0, Some(&mut large), None, size).ok().ok()?;
        if large.is_invalid() {
            return None;
        }
        let mut info = ICONINFO::default();
        let got = GetIconInfo(large, &mut info).is_ok();
        let mut pixels = vec![0u8; (size * size * 4) as usize];
        let mut ok = false;
        if got && !info.hbmColor.is_invalid() {
            let dc = CreateCompatibleDC(None);
            let mut bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: size as i32,
                    biHeight: -(size as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            ok = GetDIBits(dc, info.hbmColor, 0, size, Some(pixels.as_mut_ptr().cast()), &mut bmi, DIB_RGB_COLORS) == size as i32;
            let _ = DeleteDC(dc);
        }
        if !info.hbmColor.is_invalid() {
            let _ = DeleteObject(info.hbmColor.into());
        }
        if !info.hbmMask.is_invalid() {
            let _ = DeleteObject(info.hbmMask.into());
        }
        let _ = DestroyIcon(large);
        if !ok {
            return None;
        }
        // BGRA to RGBA; an old icon with no alpha at all is opaque.
        let has_alpha = pixels.chunks(4).any(|p| p[3] != 0);
        for p in pixels.chunks_mut(4) {
            p.swap(0, 2);
            if !has_alpha {
                p[3] = 255;
            }
        }
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, size, size);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut w = enc.write_header().ok()?;
            w.write_image_data(&pixels).ok()?;
        }
        Some(out)
    }
}

impl Settings {
    /// Loads the icon of every game the live status names that has none yet.
    pub(super) fn load_exe_icons(&mut self) {
        let paths = self.live.game.iter().map(|g| &g.path).chain(self.live.recent.iter().map(|g| &g.path));
        for path in paths.filter(|p| !p.is_empty()).cloned().collect::<Vec<_>>() {
            self.exe_icons
                .entry(path.clone())
                .or_insert_with(|| exe_icon_png(&path, 64).map(|png| std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, png))));
        }
    }

    /// A game's icon at `size`, or the gamepad when its program has none (or can't be read).
    pub(super) fn game_icon(&self, path: &str, size: f32) -> gpui::AnyElement {
        match self.exe_icons.get(path).cloned().flatten() {
            Some(img) => gpui::img(img).flex_none().size(px(size)).into_any_element(),
            None => div()
                .flex_none()
                .size(px(size))
                .rounded(px(size * 0.22))
                .bg(rgb(th().accent).opacity(0.13))
                .flex()
                .items_center()
                .justify_center()
                .child(icon("game", size * 0.6, th().accent))
                .into_any_element(),
        }
    }

    /// The pinned game, if any, as the recent list knows it.
    pub(super) fn pinned(&self) -> Option<&str> {
        (!self.cfg.pinned_game.is_empty()).then_some(self.cfg.pinned_game.as_str())
    }

    pub(super) fn open_games(&mut self, cx: &mut Context<Self>) {
        self.game_open = true;
        self.game_closing = false;
        self.game_anim += 1;
        cx.notify();
        // Which listed games are running, looked up now and every couple of seconds while the picker is open.
        cx.spawn(async move |this, cx| loop {
            let running = cx.background_executor().spawn(async { crate::process::running_exes() }).await;
            let open = this.update(cx, |t: &mut Settings, cx| {
                if t.running_exes != running {
                    t.running_exes = running;
                    cx.notify();
                }
                t.game_open
            });
            if !open.unwrap_or(false) {
                break;
            }
            cx.background_executor().timer(Duration::from_secs(2)).await;
        })
        .detach();
    }

    pub(super) fn close_games(&mut self, cx: &mut Context<Self>) {
        if !self.game_open || self.game_closing {
            return;
        }
        self.game_closing = true;
        self.game_anim += 1;
        let stamp = self.game_anim;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(MODAL_OUT).await;
            let _ = this.update(cx, |this: &mut Settings, cx| {
                if this.game_anim == stamp {
                    this.game_open = false;
                    this.game_closing = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The preview's top-left: the game the overlay follows, with its icon, and whether Kasumi
    /// picks it or it is pinned. Opens the game picker.
    pub(super) fn game_button(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let live = self.live.game.as_ref();
        let pinned = self.pinned();
        let name: String = match (live, pinned) {
            (Some(g), _) => g.name.clone(),
            (None, Some(exe)) => exe.strip_suffix(".exe").or(exe.strip_suffix(".EXE")).unwrap_or(exe).to_string(),
            (None, None) => "No game yet".into(),
        };
        let path = live.map(|g| g.path.clone()).or_else(|| {
            pinned.and_then(|p| self.live.recent.iter().find(|r| r.exe.eq_ignore_ascii_case(p)).map(|r| r.path.clone()))
        });
        let tag = if pinned.is_some() {
            h_flex().gap(px(4.0)).items_center().child(icon("pin", 12.0, th().accent)).child(div().text_color(rgb(th().accent)).child("Pinned"))
        } else {
            h_flex().child(div().text_color(rgb(th().muted)).child("Auto"))
        };
        h_flex()
            .id("game-button")
            .debug_selector(|| "game-button".to_string())
            .flex_none()
            .h(px(32.0))
            .pl(px(5.0))
            .pr(px(8.0))
            .gap(px(8.0))
            .items_center()
            .rounded(px(RADIUS))
            .cursor_pointer()
            .bg(rgb(th().surface))
            .border_1()
            .border_color(rgb(if self.game_open { th().accent } else { th().surface }))
            .child(match &path {
                Some(p) => self.game_icon(p, 22.0),
                None => self.game_icon("", 22.0),
            })
            .child(
                div()
                    .max_w(px(220.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(if live.is_some() { th().text } else { th().muted }))
                    .child(name),
            )
            .child(tag.text_size(px(11.0)).font_weight(FontWeight::MEDIUM))
            .child(icon("chevron_down", 14.0, th().muted))
            .on_click(cx.listener(|this: &mut Settings, _: &ClickEvent, _, cx| {
                if this.game_open {
                    this.close_games(cx);
                } else {
                    this.open_games(cx);
                }
            }))
    }

    /// The game picker: follow whichever game is in front, or pin one of the recent games so the
    /// overlay follows only it.
    pub(super) fn game_modal(&self, max_w: f32, max_h: f32, cx: &mut Context<Self>) -> Div {
        let pinned = self.pinned().map(str::to_string);
        let running = self.live.game.as_ref().map(|g| g.exe.clone());
        let row = |id: usize, art: gpui::AnyElement, title: String, sub: String, on: bool, pick: Option<String>, faded: bool| {
            let running = pick.is_some() && !faded;
            h_flex()
                .id(("game-row", id))
                .debug_selector(move || format!("game-row-{id}"))
                .flex_none()
                .w_full()
                .px(px(10.0))
                .py(px(8.0))
                .gap(px(12.0))
                .items_center()
                .rounded(px(8.0))
                .cursor_pointer()
                // A game that is not running is faded: it is only here to pin.
                .when(faded, |d| d.opacity(0.5))
                .when(on, |d| d.bg(rgb(th().accent).opacity(0.12)))
                .when(!on, |d| d.hover(|s| s.bg(rgb(th().line))))
                .child(art)
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(th().text)).child(title))
                        .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(11.0)).text_color(rgb(th().muted)).child(sub)),
                )
                .when(running, |d| {
                    d.child(
                        div()
                            .flex_none()
                            .px(px(7.0))
                            .py(px(2.0))
                            .rounded(px(6.0))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(th().green))
                            .bg(rgb(th().green).opacity(0.16))
                            .child("Running"),
                    )
                })
                .when(on, |d| d.child(icon("check", 16.0, th().accent)))
                .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                    this.cfg.pinned_game = pick.clone().unwrap_or_default();
                    this.save();
                    this.close_games(cx);
                }))
        };
        let mut rows: Vec<gpui::AnyElement> = vec![row(
            0,
            chip("game", th().accent).into_any_element(),
            "Automatic".into(),
            "Follows whichever game is in front".into(),
            pinned.is_none(),
            None,
            false,
        )
        .into_any_element()];
        // Running games first (each group keeps its recency order); old entries Windows never described are dropped.
        let is_running = |g: &crate::status::RecentGame| {
            running.as_deref().is_some_and(|r| r.eq_ignore_ascii_case(&g.exe)) || self.running_exes.contains(&g.exe.to_ascii_lowercase())
        };
        let mut listed: Vec<&crate::status::RecentGame> = self.live.recent.iter().filter(|g| !g.path.is_empty()).take(crate::status::RECENT_MAX).collect();
        listed.sort_by_key(|g| !is_running(g));
        for (i, g) in listed.into_iter().enumerate() {
            let on = pinned.as_deref().is_some_and(|p| p.eq_ignore_ascii_case(&g.exe));
            let now = running.as_deref().is_some_and(|r| r.eq_ignore_ascii_case(&g.exe)) || self.running_exes.contains(&g.exe.to_ascii_lowercase());
            rows.push(row(i + 1, self.game_icon(&g.path, 28.0), g.name.clone(), g.exe.clone(), on, Some(g.exe.clone()), !now).into_any_element());
        }
        if self.live.recent.is_empty() {
            rows.push(
                div()
                    .px(px(10.0))
                    .py(px(8.0))
                    .text_size(px(12.0))
                    .text_color(rgb(th().muted))
                    .child("Games show up here once Kasumi has followed them.")
                    .into_any_element(),
            );
        }
        let close = self.x_button("game-close", 28.0, 16.0, rgb(th().line), cx, |this, cx| this.close_games(cx));
        let panel = v_flex()
            .id("game-modal")
            .debug_selector(|| "game-modal".to_string())
            .occlude()
            .w_full()
            .max_w(px(max_w.min(440.0)))
            .max_h(px(max_h))
            .p(px(MODAL_PAD))
            .gap(px(MODAL_HEAD_GAP))
            .rounded(px(RADIUS + 2.0))
            .bg(rgb(th().bg_deep))
            .shadow_lg()
            .child(
                h_flex()
                    .flex_none()
                    .h(px(MODAL_HEAD_H))
                    .gap(px(10.0))
                    .items_center()
                    .child(chip("pin", th().blue))
                    .child(div().flex_1().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(th().text)).child("Game"))
                    .child(close),
            )
            .child(v_flex().id("game-rows").flex_1().min_h(px(0.0)).overflow_y_scroll().gap(px(2.0)).children(rows));
        let anim = self.game_anim;
        let closing = self.game_closing;
        div()
            .absolute()
            .top(px(TITLEBAR_H))
            .left_0()
            .right_0()
            .bottom_0()
            .child(
                div()
                    .id("game-backdrop")
                    .occlude()
                    .absolute()
                    .inset_0()
                    .bg(rgb(0x000000).opacity(0.62))
                    .on_click(cx.listener(|this: &mut Settings, _: &ClickEvent, _, cx| this.close_games(cx)))
                    .with_animation(("game-backdrop-in", anim), Animation::new(if closing { MODAL_OUT } else { Duration::from_millis(220) }), move |d, t| {
                        d.opacity(if closing { 1.0 - t } else { t })
                    }),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .p(px(MODAL_MARGIN))
                    .flex()
                    .justify_center()
                    .items_center()
                    .child(panel)
                    .with_animation(
                        ("game-modal-in", anim),
                        Animation::new(if closing { MODAL_OUT } else { Duration::from_millis(220) }).with_easing(ease_out_quint()),
                        move |d, t| {
                            let k = if closing { 1.0 - t } else { t };
                            d.opacity(k).mt(px((1.0 - k) * 12.0))
                        },
                    ),
            )
    }

    /// Beside the game button: what Kasumi detects about the game it follows, as slim chips. A
    /// direct present path and Reflex in green; a composed one in orange. Empty with no game.
    pub(super) fn status_chips(&self) -> Div {
        let mut row = h_flex().flex_none().gap(px(6.0)).items_center();
        let Some(g) = self.live.game.as_ref() else { return row };
        let chip = |text: String, color: u32| {
            div()
                .flex_none()
                .h(px(22.0))
                .flex()
                .items_center()
                .px(px(7.0))
                .rounded(px(6.0))
                .text_size(px(11.0))
                .line_height(px(14.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(color))
                .bg(rgb(color).opacity(0.16))
                .child(text)
        };
        if !g.api.is_empty() {
            row = row.child(chip(g.api.replace("Direct3D ", "DX"), th().blue));
        }
        if let Some((w, h)) = g.size {
            row = row.child(chip(format!("{w}×{h}"), th().teal));
        }
        if !g.mode.is_empty() {
            row = row.child(chip(g.mode.clone(), if g.mode_ok { th().green } else { th().orange }));
        }
        if let Some(fg) = &g.frame_gen {
            row = row.child(chip(fg.clone(), th().magenta));
        }
        if g.reflex {
            row = row.child(chip("Reflex".into(), th().yellow));
        }
        row
    }
}
