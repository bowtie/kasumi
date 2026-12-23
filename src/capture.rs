//! One picture of a window, from Windows' own screen capture (Windows.Graphics.Capture). It asks Windows for what the
//! window shows and never touches its process.

#![allow(unsafe_op_in_unsafe_fn)]

use crate::process::main_window;
use std::time::{Duration, Instant};
use windows::Graphics::Capture::{Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::{HMODULE, HWND, POINT, RECT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows::core::{Interface, Result, factory};

/// How long the first frame may take: a window that shows nothing new still sends one at once.
const WAIT: Duration = Duration::from_millis(700);

/// Pixels in blue, green, red and one unused byte, row by row from the top.
pub struct Picture {
    pub width: i32,
    pub height: i32,
    pub pixels: Vec<u8>,
}

/// What the main window of `pid` shows, without its title bar and frame. None while it is minimized, or when there is next
/// to nothing to see: a loading screen, a fade, or a window that asks Windows not to be captured.
pub fn window_of(pid: u32) -> Option<Picture> {
    let (hwnd, _) = main_window(pid)?;
    let picture = unsafe { capture(hwnd) }.map_err(|e| eprintln!("Could not take a picture of the game: {e}")).ok()??;
    (!empty(&picture)).then_some(picture)
}

/// Whether nearly all of `picture` is one colour, as a logo on black is.
fn empty(picture: &Picture) -> bool {
    let (pixels, _) = picture.pixels.as_chunks::<4>();
    // A few thousand all over it; the step is odd, so they don't line up in columns.
    let step = (pixels.len() / 6000) | 1;
    let mut counts = std::collections::HashMap::<[u8; 3], usize>::new();
    for p in pixels.iter().step_by(step) {
        *counts.entry([p[0] >> 5, p[1] >> 5, p[2] >> 5]).or_default() += 1;
    }
    let all: usize = counts.values().sum();
    counts.values().max().is_none_or(|most| most * 100 > all * 85)
}

unsafe fn capture(hwnd: HWND) -> Result<Option<Picture>> {
    let mut device: Option<ID3D11Device> = None;
    let mut context: Option<ID3D11DeviceContext> = None;
    D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context))?;
    let (Some(device), Some(context)) = (device, context) else { return Ok(None) };
    let for_capture: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&device.cast::<IDXGIDevice>()?)?.cast()?;
    let item: GraphicsCaptureItem = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?.CreateForWindow(hwnd)?;
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&for_capture, DirectXPixelFormat::B8G8R8A8UIntNormalized, 1, item.Size()?)?;
    let session = pool.CreateCaptureSession(&item)?;
    let _ = session.SetIsCursorCaptureEnabled(false);
    // Windows 11 only: no yellow frame around the game for that moment.
    let _ = session.SetIsBorderRequired(false);
    session.StartCapture()?;
    let since = Instant::now();
    let frame = loop {
        match pool.TryGetNextFrame() {
            Ok(frame) => break Some(frame),
            Err(_) if since.elapsed() < WAIT => std::thread::sleep(Duration::from_millis(5)),
            Err(_) => break None,
        }
    };
    let picture = frame.as_ref().map(|f| read(&device, &context, f, hwnd));
    // Closed at once: the capture must not go on while the game runs.
    let _ = session.Close();
    let _ = pool.Close();
    picture.transpose()
}

unsafe fn read(device: &ID3D11Device, context: &ID3D11DeviceContext, frame: &Direct3D11CaptureFrame, hwnd: HWND) -> Result<Picture> {
    let texture: ID3D11Texture2D = frame.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()?;
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    texture.GetDesc(&mut desc);
    let size = frame.ContentSize()?;
    let whole = (size.Width.min(desc.Width as i32), size.Height.min(desc.Height as i32));
    desc.Usage = D3D11_USAGE_STAGING;
    desc.BindFlags = 0;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
    desc.MiscFlags = 0;
    let mut copy = None;
    device.CreateTexture2D(&desc, None, Some(&mut copy))?;
    let Some(copy) = copy else { return Err(windows::Win32::Foundation::E_FAIL.into()) };
    context.CopyResource(&copy, &texture);
    let [x, y, width, height] = inside(whole, client_in_frame(hwnd));
    let mut map = D3D11_MAPPED_SUBRESOURCE::default();
    context.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for row in y..y + height {
        let start = map.pData.cast::<u8>().add(row as usize * map.RowPitch as usize + x as usize * 4);
        pixels.extend_from_slice(std::slice::from_raw_parts(start, width as usize * 4));
    }
    context.Unmap(&copy, 0);
    Ok(Picture { width, height, pixels })
}

/// Where a window's content is in its captured picture: left, top, width and height.
unsafe fn client_in_frame(hwnd: HWND) -> Option<[i32; 4]> {
    let (mut frame, mut client, mut at) = (RECT::default(), RECT::default(), POINT::default());
    DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, (&raw mut frame).cast(), std::mem::size_of::<RECT>() as u32).ok()?;
    GetClientRect(hwnd, &mut client).ok()?;
    ClientToScreen(hwnd, &mut at).as_bool().then_some([at.x - frame.left, at.y - frame.top, client.right, client.bottom])
}

/// `part` of a picture as big as `whole`, or all of it when that is not in there.
fn inside(whole: (i32, i32), part: Option<[i32; 4]>) -> [i32; 4] {
    match part {
        Some([x, y, w, h]) if x >= 0 && y >= 0 && w > 0 && h > 0 && x + w <= whole.0 && y + h <= whole.1 => [x, y, w, h],
        _ => [0, 0, whole.0, whole.1],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_title_bar_is_cut_off_and_an_odd_answer_leaves_the_picture_whole() {
        assert_eq!(inside((1282, 752), Some([1, 31, 1280, 720])), [1, 31, 1280, 720]);
        assert_eq!(inside((1920, 1080), Some([0, 0, 1920, 1080])), [0, 0, 1920, 1080]);
        assert_eq!(inside((1920, 1080), Some([8, 0, 1920, 1080])), [0, 0, 1920, 1080]);
        assert_eq!(inside((1920, 1080), None), [0, 0, 1920, 1080]);
    }

    #[test]
    fn a_logo_on_black_is_no_picture_of_a_game() {
        let (width, height) = (320, 180);
        let draw = |color: fn(i32, i32) -> [u8; 4]| Picture { width, height, pixels: (0..height).flat_map(|y| (0..width).flat_map(move |x| color(x, y))).collect() };
        assert!(empty(&draw(|_, _| [0, 0, 0, 255])));
        assert!(empty(&draw(|x, y| if (130..190).contains(&x) && (70..110).contains(&y) { [255; 4] } else { [4, 4, 4, 255] })));
        assert!(!empty(&draw(|x, y| [(x * 255 / 320) as u8, (y * 255 / 180) as u8, 90, 255])));
    }

    #[test]
    fn a_process_without_a_window_has_no_picture() {
        assert!(window_of(0).is_none());
    }
}
