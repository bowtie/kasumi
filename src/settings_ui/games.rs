//! The game picker, and what is known of the game being followed.

use super::*;

/// How tall the game's card is: with it the Widgets tab ends where the Settings tab does.
const GAME_CARD_H: f32 = 57.0;

/// A game's row in the picker, the gap between two, and the room around them.
const PICK_H: f32 = 46.0;
const PICK_GAP: f32 = 2.0;
/// The line that stands in for the games while there are none.
const NO_GAMES_H: f32 = 34.0;
const PICK_PAD: f32 = 6.0;

/// How long the picker takes to fold out, and back in.
const FOLD: (Duration, Duration) = (Duration::from_millis(380), Duration::from_millis(300));

/// How far the picker is folded out (0 to 1). Turned round part way, it goes back from there.
#[derive(Clone, Copy)]
pub(super) struct Fold {
    from: f32,
    to: f32,
    began: Option<std::time::Instant>,
}

impl Fold {
    pub(super) fn new(open: bool) -> Self {
        let at = open as u8 as f32;
        Self { from: at, to: at, began: None }
    }

    fn takes(&self) -> Duration {
        if self.to > 0.5 { FOLD.0 } else { FOLD.1 }
    }

    pub(super) fn moving(&self) -> bool {
        // One draw past its end, so it settles there.
        self.began.is_some_and(|b| b.elapsed() < self.takes() + Duration::from_millis(40))
    }

    pub(super) fn now(&self) -> f32 {
        let t = self.began.map_or(1.0, |b| b.elapsed().as_secs_f32() / self.takes().as_secs_f32());
        self.from + (self.to - self.from) * smooth(t)
    }

    fn turn(&mut self, open: bool) {
        *self = Self { from: self.now(), to: open as u8 as f32, began: Some(std::time::Instant::now()) };
    }
}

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

    /// Looks up which games are running, so the picker opens with that known instead of changing on its way.
    fn look_for_running(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let running = cx.background_executor().spawn(async { crate::process::running_exes() }).await;
            let _ = this.update(cx, |t: &mut Settings, _| t.running_exes = running);
        })
        .detach();
    }

    /// The card's colour: lighter under the pointer.
    fn game_card_bg(&self) -> Rgba {
        mix(rgb(th().line_soft), rgb(th().surface), self.hovers.get("game-card").map_or(0.0, |h| h.level()))
    }

    pub(super) fn open_games(&mut self, cx: &mut Context<Self>) {
        let looking = std::mem::replace(&mut self.game_open, true);
        self.game_closing = false;
        self.game_anim += 1;
        self.game_fold.turn(true);
        cx.notify();
        // Opened again while it closed: it still looks for running games.
        if looking {
            return;
        }
        // Which listed games are running, looked up every couple of seconds while the picker is open, and first once it is.
        let known = !self.running_exes.is_empty();
        cx.spawn(async move |this, cx| {
            if known {
                cx.background_executor().timer(FOLD.0).await;
            }
            loop {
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
            }
        })
        .detach();
    }

    pub(super) fn close_games(&mut self, cx: &mut Context<Self>) {
        if !self.game_open || self.game_closing {
            return;
        }
        self.game_closing = true;
        self.game_anim += 1;
        self.game_fold.turn(false);
        let stamp = self.game_anim;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FOLD.1).await;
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

    /// The game the overlay follows, with its icon, and whether Kasumi picks it or it is pinned: a card that opens the game
    /// picker. `open`: the same as the top of that.
    pub(super) fn game_card(&self, open: bool, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let live = self.live.game.as_ref();
        let pinned = self.pinned();
        let known = pinned.and_then(|p| self.live.recent.iter().find(|r| r.exe.eq_ignore_ascii_case(p)));
        let name: String = match (live, pinned) {
            (Some(g), _) => g.name.clone(),
            (None, Some(_)) if known.is_some_and(|r| !r.name.is_empty()) => known.map(|r| r.name.clone()).unwrap_or_default(),
            (None, Some(exe)) => exe.strip_suffix(".exe").or(exe.strip_suffix(".EXE")).unwrap_or(exe).to_string(),
            (None, None) => "No game yet".into(),
        };
        let path = live.map(|g| g.path.clone()).or_else(|| known.map(|r| r.path.clone()));
        let how = match (live, pinned) {
            (_, Some(_)) => h_flex().gap(px(4.0)).items_center().text_color(rgb(th().accent)).child(icon("pin", 11.0, th().accent)).child("Pinned"),
            (Some(_), None) => h_flex().text_color(rgb(th().muted)).child("Picked automatically"),
            (None, None) => h_flex().text_color(rgb(th().muted)).child("Follows the one in front"),
        };
        let line = || div().overflow_hidden().whitespace_nowrap().text_ellipsis();
        h_flex()
            .id(if open { "game-button-open" } else { "game-button" })
            .when(!open, |d| d.debug_selector(|| "game-button".to_string()))
            .flex_none()
            .h(px(GAME_CARD_H))
            .px(px(12.0))
            .gap(px(10.0))
            .items_center()
            .rounded(px(RADIUS))
            .cursor_pointer()
            // Open, the picker is the card: its colour and corners are that one's.
            .when(!open, |d| d.bg(self.game_card_bg()))
            .when(open == self.game_open, |d| {
                d.on_hover(cx.listener(|this: &mut Settings, over: &bool, _, cx| {
                    this.hovers.insert("game-card", Hover::turned(this.hovers.get("game-card").copied(), *over));
                    if *over && !this.game_open {
                        this.look_for_running(cx);
                    }
                    cx.notify();
                }))
            })
            .child(self.game_icon(path.as_deref().unwrap_or_default(), 28.0))
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(0.0))
                    .child(line().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(if live.is_some() { th().text } else { th().muted })).child(name))
                    .child(how.text_size(px(11.5))),
            )
            .child(icon("chevron_down", 14.0, th().muted).with_transformation(gpui::Transformation::rotate(gpui::radians(if open { self.game_fold.now() * std::f32::consts::PI } else { 0.0 }))))
            .on_click(cx.listener(move |this: &mut Settings, _: &ClickEvent, _, cx| {
                if open && !this.game_closing {
                    this.close_games(cx);
                } else {
                    this.open_games(cx);
                }
            }))
    }

    fn picker_bg(&self) -> Rgba {
        mix(self.game_card_bg(), rgb(th().surface), self.game_fold.now())
    }

    /// The game picker, folded out under the game's card: follow whichever game is in front, or pin one of the recent games
    /// so the overlay follows only it. A click anywhere else closes it.
    pub(super) fn game_picker(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pinned = self.pinned().map(str::to_string);
        let running = self.live.game.as_ref().map(|g| g.exe.clone());
        let row = |id: usize, art: gpui::AnyElement, title: String, sub: &'static str, on: bool, pick: Option<String>, faded: bool| {
            let running = pick.is_some() && !faded;
            // A game that is not running is quieter, unless it is the picked one.
            let faded = faded && !on;
            let group = gpui::SharedString::from(format!("game-row-{id}"));
            h_flex()
                .id(("game-row", id))
                .group(group.clone())
                .debug_selector(move || format!("game-row-{id}"))
                .flex_none()
                .w_full()
                .h(px(PICK_H))
                // Its icon stands under the card's own.
                .px(px(12.0 - PICK_PAD))
                .gap(px(10.0))
                .items_center()
                .rounded(px(6.0))
                .cursor_pointer()
                .when(on, |d| d.bg(rgb(th().accent).opacity(0.12)))
                .when(!on, |d| d.hover(|s| s.bg(rgb(th().line))))
                .child(div().flex_none().opacity(if faded { 0.55 } else { 1.0 }).child(art))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(if faded { th().text_2 } else { th().text })).child(title))
                        .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(11.0)).when(running, |d| d.font_weight(FontWeight::MEDIUM)).text_color(rgb(if running { th().green } else { th().muted })).child(sub)),
                )
                // What a click does, under the pointer only.
                .when(!on && pick.is_some(), |d| d.child(div().flex_none().invisible().group_hover(group, |s| s.visible()).child(icon("pin", 14.0, th().text_2))))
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
            "Follows whichever game is in front",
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
        let none = listed.is_empty();
        for (i, g) in listed.into_iter().enumerate() {
            let on = pinned.as_deref().is_some_and(|p| p.eq_ignore_ascii_case(&g.exe));
            let now = is_running(g);
            rows.push(row(i + 1, self.game_icon(&g.path, 28.0), g.name.clone(), if now { "Running now" } else { "Not running" }, on, Some(g.exe.clone()), !now).into_any_element());
        }
        if none {
            rows.push(
                h_flex()
                    .h(px(NO_GAMES_H))
                    .items_center()
                    .px(px(12.0 - PICK_PAD))
                    .text_size(px(12.0))
                    .text_color(rgb(th().muted))
                    .child("Games you play show up here")
                    .into_any_element(),
            );
        }
        let (n, k) = (rows.len() as f32, self.game_fold.now());
        let short = if none { PICK_H - NO_GAMES_H } else { 0.0 };
        let tall = GAME_CARD_H + 2.0 * PICK_PAD + n * PICK_H + (n - 1.0) * PICK_GAP - short;
        // The card itself grows, corners and all. A row shows only once the card has room for all of it, so its edge never
        // cuts through one.
        let (list_h, edge) = (tall - GAME_CARD_H, ((tall - GAME_CARD_H) * k).round());
        let rows = rows.into_iter().enumerate().map(move |(i, row)| {
            let end = PICK_PAD + i as f32 * (PICK_H + PICK_GAP) + PICK_H - if i > 0 { short } else { 0.0 };
            div().flex_none().opacity(((edge - end) / (list_h - end).min(40.0)).clamp(0.0, 1.0)).child(row)
        });
        // It is as light as the open card it grows over, so its shadow is what shows its edge and corners: there from the first
        // few pixels on.
        let dark = (edge / 24.0).min(1.0);
        let shadow = |alpha: f32, y: f32, blur: f32| gpui::BoxShadow { color: gpui::black().opacity(alpha * dark), offset: point(px(0.0), px(y)), blur_radius: px(blur), spread_radius: px(0.0), inset: false };
        div()
            .id("game-picker")
            .debug_selector(|| "game-picker".to_string())
            .occlude()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .overflow_hidden()
            .rounded(px(RADIUS))
            .bg(self.picker_bg())
            .shadow(vec![shadow(0.35, 8.0, 22.0), shadow(0.3, 2.0, 6.0)])
            .h(px(GAME_CARD_H + edge))
            .child(self.game_card(true, cx))
            .child(v_flex().p(px(PICK_PAD)).gap(px(PICK_GAP)).children(rows))
            .on_mouse_down_out(cx.listener(|this: &mut Settings, _: &MouseDownEvent, _, cx| this.close_games(cx)))
    }
}
