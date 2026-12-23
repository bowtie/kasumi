//! What the preview's screen shows behind the widgets: the game Kasumi follows, or the desktop's wallpaper.

use super::*;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The picture's size on the preview's 16:9 screen: enough for that at twice the scale.
const SIZE: (i32, i32) = (1600, 900);

/// How much of it shows through the dark screen.
const SHOWN: f32 = 0.28;

/// How often the followed game and the window are looked at, how long a picture of the game lasts while the window is in
/// front, and when the next is tried for after a useless one.
const LOOK: Duration = Duration::from_secs(1);
const LASTS: Duration = Duration::from_secs(10);
const AGAIN: Duration = Duration::from_secs(3);

/// How long one picture takes to fade into the next.
const FADE: Duration = Duration::from_millis(400);

/// How often a changed wallpaper is looked for.
const EVERY: Duration = Duration::from_secs(5);

/// Which picture the wallpaper is, and when it was written: another one can take the same name.
type Key = (PathBuf, Option<std::time::SystemTime>);

/// The wallpaper's file; None with a plain colour.
fn current() -> Option<Key> {
    use windows::Win32::UI::WindowsAndMessaging::{SPI_GETDESKWALLPAPER, SystemParametersInfoW};
    let mut path = [0u16; 1024];
    unsafe { SystemParametersInfoW(SPI_GETDESKWALLPAPER, path.len() as u32, Some(path.as_mut_ptr().cast()), Default::default()).ok()? };
    let end = path.iter().position(|&c| c == 0)?;
    let path = PathBuf::from(String::from_utf16_lossy(&path[..end]));
    let written = std::fs::metadata(&path).ok()?.modified().ok();
    Some((path, written))
}

/// The middle of a `w` x `h` picture in the shape of `to`: left, top, width and height.
fn middle((w, h): (i32, i32), to: (i32, i32)) -> (i32, i32, i32, i32) {
    let k = (w as f32 / to.0 as f32).min(h as f32 / to.1 as f32);
    let (cw, ch) = (((to.0 as f32 * k).round() as i32).clamp(1, w), ((to.1 as f32 * k).round() as i32).clamp(1, h));
    ((w - cw) / 2, (h - ch) / 2, cw, ch)
}

/// The picture at `path`, filling `SIZE`, as a PNG. Windows reads it, so it takes whatever a wallpaper can be.
fn load(path: &Path) -> Option<Vec<u8>> {
    use windows::Win32::Foundation::SIZE as Size;
    use windows::Win32::Graphics::Gdi::DeleteObject;
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize, IBindCtx};
    use windows::Win32::UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK, SIIGBF_THUMBNAILONLY};
    unsafe {
        let com = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let picture = (|| {
            let item: IShellItemImageFactory = SHCreateItemFromParsingName(&windows::core::HSTRING::from(path), None::<&IBindCtx>).ok()?;
            // A box its shorter side fills too, for any picture up to 16:9 turned on its side.
            item.GetImage(Size { cx: SIZE.0 * 3 / 2, cy: SIZE.0 * 3 / 2 }, SIIGBF_BIGGERSIZEOK | SIIGBF_THUMBNAILONLY).ok()
        })();
        if com {
            CoUninitialize();
        }
        let picture = picture?;
        let png = filling(picture);
        let _ = DeleteObject(picture.into());
        png
    }
}

/// `game` as a PNG filling `SIZE`.
fn of_game(game: &crate::capture::Picture) -> Option<Vec<u8>> {
    use windows::Win32::Graphics::Gdi::{CreateDIBSection, DIB_RGB_COLORS, DeleteObject};
    unsafe {
        let mut bits = std::ptr::null_mut();
        let picture = CreateDIBSection(None, &header((game.width, game.height)), DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        std::ptr::copy_nonoverlapping(game.pixels.as_ptr(), bits.cast::<u8>(), game.pixels.len());
        let png = filling(picture);
        let _ = DeleteObject(picture.into());
        png
    }
}

/// The header of a picture with four bytes for each pixel, its first row on top.
fn header((w, h): (i32, i32)) -> windows::Win32::Graphics::Gdi::BITMAPINFO {
    use windows::Win32::Graphics::Gdi::{BI_RGB, BITMAPINFO, BITMAPINFOHEADER};
    let size = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    let bmi = BITMAPINFOHEADER { biSize: size, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() };
    BITMAPINFO { bmiHeader: bmi, ..Default::default() }
}

/// The middle of `picture`, filling `SIZE`, as a PNG.
unsafe fn filling(picture: windows::Win32::Graphics::Gdi::HBITMAP) -> Option<Vec<u8>> {
    use windows::Win32::Graphics::Gdi::*;
    unsafe {
        let mut pixels = vec![0u8; (SIZE.0 * SIZE.1 * 4) as usize];
        let mut info = BITMAP::default();
        let known = GetObjectW(picture.into(), std::mem::size_of::<BITMAP>() as i32, Some((&raw mut info).cast())) != 0;
        let (from, to) = (CreateCompatibleDC(None), CreateCompatibleDC(None));
        let mut bits = std::ptr::null_mut();
        let small = CreateDIBSection(None, &header(SIZE), DIB_RGB_COLORS, &mut bits, None, 0);
        let mut done = false;
        if let (true, Ok(small)) = (known && info.bmWidth > 0 && info.bmHeight > 0, &small) {
            let before = (SelectObject(from, picture.into()), SelectObject(to, (*small).into()));
            let (x, y, w, h) = middle((info.bmWidth, info.bmHeight), SIZE);
            SetStretchBltMode(to, HALFTONE);
            done = StretchBlt(to, 0, 0, SIZE.0, SIZE.1, Some(from), x, y, w, h, SRCCOPY).as_bool();
            let _ = GdiFlush();
            if done {
                std::ptr::copy_nonoverlapping(bits.cast::<u8>(), pixels.as_mut_ptr(), pixels.len());
            }
            SelectObject(from, before.0);
            SelectObject(to, before.1);
        }
        if let Ok(small) = small {
            let _ = DeleteObject(small.into());
        }
        let _ = DeleteDC(from);
        let _ = DeleteDC(to);
        if !done {
            return None;
        }
        // BGRX to RGB.
        let rgb: Vec<u8> = pixels.as_chunks::<4>().0.iter().flat_map(|p| [p[2], p[1], p[0]]).collect();
        let mut out = Vec::new();
        let mut png = png::Encoder::new(&mut out, SIZE.0 as u32, SIZE.1 as u32);
        png.set_color(png::ColorType::Rgb);
        png.set_depth(png::BitDepth::Eight);
        png.set_compression(png::Compression::Fast);
        png.write_header().ok()?.write_image_data(&rgb).ok()?;
        Some(out)
    }
}

fn image(png: Vec<u8>) -> Arc<gpui::Image> {
    Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, png))
}

/// What the preview's screen shows, over what it showed before.
#[derive(Default)]
pub(super) struct Behind {
    now: Option<Arc<gpui::Image>>,
    before: Option<Arc<gpui::Image>>,
    /// Counts the changes: each fades in anew.
    turn: usize,
}

fn same(a: &Option<Arc<gpui::Image>>, b: &Option<Arc<gpui::Image>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

impl Settings {
    /// The picture on the preview's screen, faded by the dark in front of it.
    pub(super) fn behind(&self) -> Vec<gpui::AnyElement> {
        let Behind { now, before, turn } = &self.behind;
        let layer = |picture: &Arc<gpui::Image>| div().absolute().size_full().child(gpui::img(picture.clone()).size_full().rounded(px(10.0)));
        let turning = |name: &'static str| ((name, *turn), Animation::new(FADE));
        let mut layers = Vec::new();
        if let Some(before) = before {
            let layer = layer(before);
            // With nothing to follow it, it fades out itself.
            layers.push(if now.is_some() {
                layer.into_any_element()
            } else {
                let (id, time) = turning("behind-out");
                layer.with_animation(id, time, |d, t| d.opacity(1.0 - t)).into_any_element()
            });
        }
        if let Some(now) = now {
            let (id, time) = turning("behind-in");
            layers.push(layer(now).with_animation(id, time, |d, t| d.opacity(t)).into_any_element());
        }
        layers.push(div().absolute().size_full().rounded(px(10.0)).bg(rgb(th().bg_deep).opacity(1.0 - SHOWN)).into_any_element());
        layers
    }

    /// Has the preview's screen show the game, or without a picture of it the wallpaper.
    fn show_behind(&mut self, cx: &mut Context<Self>) {
        let next = self.game_picture.as_ref().map(|(_, picture)| picture).or(self.wallpaper.as_ref()).cloned();
        if same(&next, &self.behind.now) {
            return;
        }
        let gone = std::mem::replace(&mut self.behind.before, std::mem::replace(&mut self.behind.now, next));
        self.behind.turn += 1;
        // Its pixels go with it, unless it is the one coming back.
        if let Some(gone) = gone.filter(|g| !same(&Some(g.clone()), &self.behind.now)) {
            gone.remove_asset(cx);
        }
        cx.notify();
    }

    /// Takes a picture of the followed game as the window comes to the front, and a newer one every now and then while it
    /// stays there: the first may be a loading screen. With the game in front nothing is captured.
    pub(super) fn follow_game(cx: &mut Context<Self>) -> gpui::Task<()> {
        cx.spawn(async move |this, cx| {
            // The game last tried for, and when to try again.
            let mut next: Option<(u32, std::time::Instant)> = None;
            loop {
                cx.background_executor().timer(LOOK).await;
                let front = settings_hwnd().is_some_and(|h| unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() } == h);
                let now = this.update(cx, |s: &mut Settings, cx| {
                    let pid = s.live.game.as_ref().map(|g| g.pid).filter(|p| *p != 0);
                    // The picture goes with its game.
                    if s.game_picture.as_ref().is_some_and(|(of, _)| Some(*of) != pid) {
                        s.game_picture = None;
                        s.show_behind(cx);
                    }
                    pid.filter(|_| front && !s.cfg.compact)
                });
                let Ok(now) = now else { break };
                let Some(pid) = now else {
                    next = None;
                    continue;
                };
                if next.is_some_and(|(of, at)| of == pid && std::time::Instant::now() < at) {
                    continue;
                }
                let picture = cx.background_executor().spawn(async move { crate::capture::window_of(pid).as_ref().and_then(of_game) }).await;
                next = Some((pid, std::time::Instant::now() + if picture.is_some() { LASTS } else { AGAIN }));
                if let Some(png) = picture {
                    let _ = this.update(cx, |s: &mut Settings, cx| {
                        s.game_picture = Some((pid, image(png)));
                        s.show_behind(cx);
                    });
                }
            }
        })
    }

    /// Keeps the wallpaper as Windows has it.
    pub(super) fn follow_wallpaper(cx: &mut Context<Self>) -> gpui::Task<()> {
        cx.spawn(async move |this, cx| {
            let mut shown: Option<Key> = None;
            loop {
                let last = shown.clone();
                // Off the window's thread: a big picture takes a moment.
                let new = cx
                    .background_executor()
                    .spawn(async move {
                        let now = current();
                        (now != last).then(|| (now.as_ref().and_then(|k| load(&k.0)), now))
                    })
                    .await;
                let alive = match new {
                    Some((png, key)) => {
                        shown = key;
                        this.update(cx, |s: &mut Settings, cx| {
                            s.wallpaper = png.map(image);
                            s.show_behind(cx);
                        })
                    }
                    None => this.update(cx, |_, _| ()),
                };
                if alive.is_err() {
                    break;
                }
                cx.background_executor().timer(EVERY).await;
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_middle_of_a_picture_fills_the_screen() {
        assert_eq!(middle((3840, 2160), SIZE), (0, 0, 3840, 2160));
        assert_eq!(middle((3200, 2000), SIZE), (0, 100, 3200, 1800));
        assert_eq!(middle((3440, 1440), SIZE), (440, 0, 2560, 1440));
        assert_eq!(middle((900, 1600), SIZE), (0, 547, 900, 506));
    }

    #[test]
    fn a_file_that_is_no_picture_leaves_the_plain_screen() {
        assert!(load(Path::new(r"C:\no such picture.jpg")).is_none());
        assert!(load(&std::env::current_exe().unwrap()).is_none());
    }
}
