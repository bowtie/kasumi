//! The graphics devices, swap chains and text formats the widgets draw with.

use std::collections::HashMap;
use crate::overlay::names::{GPU_NAME, short_gpu_name};
use crate::overlay::style::rgb;
use kasumi::design::{NUM_PX, TAG_PX, TINY_PX};
use windows::Win32::Foundation::{HMODULE, HWND};
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG,
    DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice, IDXGIFactory2,
    IDXGISurface, IDXGISwapChain1,
};
use windows::core::{Interface, Result, w};
use windows_numerics::Vector2;

/// Reusable per-surface drawing buffers, cleared and refilled instead of allocated per draw.
/// A `scratch.borrow_mut()` guard must never live across a call to another `Painter` method or
/// helper: take the needed buffer out with `std::mem::take`, drop the guard, draw, and put it back
/// (see `Painter::area`).
#[derive(Default)]
pub struct Scratch {
    pub points: Vec<Vector2>,
    pub h: Vec<f32>,
    pub d: Vec<f32>,
    pub m: Vec<f32>,
    pub segments: Vec<D2D1_BEZIER_SEGMENT>,
    pub slice_max: Vec<(i64, f32)>,
    pub visible: Vec<f32>,
    pub sorted: Vec<f32>,
    pub lines: [Vec<Vector2>; 5],
}

/// Shaped text: its layout, its width, and how far down the layout its baseline is.
#[derive(Clone)]
pub struct Shaped {
    pub layout: IDWriteTextLayout,
    pub width: f32,
    pub base: f32,
}

/// The Bar's fonts (see `kasumi::design` for their sizes).
#[derive(Clone)]
pub struct BarFonts {
    pub num: IDWriteTextFormat,
    /// A chip's name.
    pub tag: IDWriteTextFormat,
    /// Units.
    pub tiny: IDWriteTextFormat,
}

pub struct Gfx {
    pub swapchain: IDXGISwapChain1,
    pub dc: ID2D1DeviceContext,
    pub factory: ID2D1Factory,
    pub dw: IDWriteFactory,
    /// Brushes made once and recoloured per draw call, instead of a new COM object each time.
    pub brush: ID2D1SolidColorBrush,
    pub shadow: ID2D1SolidColorBrush,
    /// Text layouts by format and string: shaped once, drawn for every shadow pass and every frame.
    pub layouts: std::cell::RefCell<HashMap<usize, HashMap<String, Shaped>>>,
    pub layout_count: std::cell::Cell<usize>,
    /// Gradient brushes for the fills under graph lines, by (colour, top, bottom, alpha).
    pub fades: std::cell::RefCell<HashMap<(u32, u32, u32, u32), ID2D1Brush>>,
    /// Buffers reused for the graph curves and points.
    pub scratch: std::cell::RefCell<Scratch>,
    pub f_head: IDWriteTextFormat,
    pub f_big: IDWriteTextFormat,
    /// A widget's one leading figure.
    pub f_mid: IDWriteTextFormat,
    pub f_val: IDWriteTextFormat,
    /// The Card's and the widgets' text besides the large figures: names, units and small values.
    pub f_text: IDWriteTextFormat,
    /// The words in a pill, and the names of a graph's gridlines.
    pub f_note: IDWriteTextFormat,
    pub bar: BarFonts,
    // Kept alive: the composition tree shows the swap chain on the window.
    pub _dcomp: IDCompositionDevice,
    _target: Option<IDCompositionTarget>,
    pub _visual: IDCompositionVisual,
}

impl Gfx {
    /// Lets go of the window, which can be drawn to from one place at a time. The device may be gone: errors don't matter.
    pub unsafe fn release_window(&mut self) {
        if let Some(target) = self._target.take() {
            let _ = target.SetRoot(None::<&IDCompositionVisual>);
            drop(target);
            let _ = self._dcomp.Commit();
        }
    }

    /// Gives the swap chain a new physical size.
    pub unsafe fn resize(&self, w: u32, h: u32, scale: f32) -> Result<()> {
        let g = self;
        // The swap chain's buffer can't be resized while the device context still draws to it.
        g.dc.SetTarget(None::<&ID2D1Image>);
        g.swapchain.ResizeBuffers(0, w, h, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
        let surface: IDXGISurface = g.swapchain.GetBuffer(0)?;
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0 * scale,
            dpiY: 96.0 * scale,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
            ..Default::default()
        };
        let bitmap = g.dc.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
        g.dc.SetTarget(&bitmap);
        Ok(())
    }
}

/// What the overlay's windows share: one Direct3D / Direct2D / DirectComposition / DirectWrite stack and
/// one set of text formats, so the bundled font is parsed once and not once per window.
pub struct Shared {
    dxgi_device: IDXGIDevice,
    dxgi_factory: IDXGIFactory2,
    d2d_device: ID2D1Device,
    dcomp: IDCompositionDevice,
    dw: IDWriteFactory,
    /// Head, big, val, text, bar, mid, note.
    formats: [IDWriteTextFormat; 6],
    bar: BarFonts,
    menu: std::cell::OnceCell<[IDWriteTextFormat; 2]>,
}

impl Shared {
    /// The tray menu's text and its heavier one for the first row, in the settings window's font: made for the first menu
    /// and kept.
    pub unsafe fn menu_fonts(&self) -> Result<[IDWriteTextFormat; 2]> {
        if let Some(font) = self.menu.get() {
            return Ok(font.clone());
        }
        let inter = kasumi::fonts::collection(&self.dw, &[kasumi::fonts::INTER]);
        let family = windows::core::HSTRING::from(kasumi::fonts::INTER_FAMILY);
        let format = |weight| text_format(&self.dw, &family, inter.as_ref(), 12.5, weight);
        let fonts = [format(DWRITE_FONT_WEIGHT_MEDIUM)?, format(DWRITE_FONT_WEIGHT_SEMI_BOLD)?];
        Ok(self.menu.get_or_init(|| fonts).clone())
    }
}

/// One line of text, from its left and centred on its height.
unsafe fn text_format(dw: &IDWriteFactory, family: &windows::core::HSTRING, fonts: Option<&IDWriteFontCollection>, size: f32, weight: DWRITE_FONT_WEIGHT) -> Result<IDWriteTextFormat> {
    let f = dw.CreateTextFormat(family, fonts, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("en-us"))?;
    f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?;
    f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
    f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
    Ok(f)
}

pub unsafe fn create_shared() -> Result<Shared> {
    let mut device: Option<ID3D11Device> = None;
    D3D11CreateDevice(
        None,
        D3D_DRIVER_TYPE_HARDWARE,
        HMODULE::default(),
        D3D11_CREATE_DEVICE_BGRA_SUPPORT,
        Some(&[D3D_FEATURE_LEVEL_11_0]),
        D3D11_SDK_VERSION,
        Some(&mut device),
        None,
        None,
    )?;
    kasumi::collector::startup_log("overlay", "  Direct3D device created");
    let dxgi_device: IDXGIDevice = device.unwrap().cast()?;
    if GPU_NAME.get().is_none() && let Ok(desc) = dxgi_device.GetAdapter().and_then(|a| a.GetDesc()) {
        let n = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
        let _ = GPU_NAME.set(short_gpu_name(&String::from_utf16_lossy(&desc.Description[..n])));
    }
    let dxgi_factory: IDXGIFactory2 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))?;
    let d2d: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, Some(&D2D1_FACTORY_OPTIONS::default()))?;
    let d2d_device = d2d.CreateDevice(&dxgi_device)?;
    let dcomp: IDCompositionDevice = DCompositionCreateDevice(&dxgi_device)?;
    let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
    // Maple Mono NF comes with the program; the system font of that name is the fallback.
    let maple = kasumi::fonts::collection(&dw, &kasumi::fonts::MAPLE_MONO);
    let family = windows::core::HSTRING::from("Maple Mono NF");
    let format = |size: f32, weight| text_format(&dw, &family, maple.as_ref(), size, weight);
    let formats = [
        format(15.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
        format(46.0, DWRITE_FONT_WEIGHT_BOLD)?,
        format(17.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
        format(14.0, DWRITE_FONT_WEIGHT_MEDIUM)?,
        format(26.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
        format(13.0, DWRITE_FONT_WEIGHT_MEDIUM)?,
    ];
    let bar = BarFonts {
        num: format(NUM_PX, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
        tag: format(TAG_PX, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
        tiny: format(TINY_PX, DWRITE_FONT_WEIGHT_MEDIUM)?,
    };
    Ok(Shared { dxgi_device, dxgi_factory, d2d_device, dcomp, dw, formats, bar, menu: Default::default() })
}

pub unsafe fn create_swapchain_dc(sh: &Shared, w: u32, h: u32, scale: f32) -> Result<(IDXGISwapChain1, ID2D1DeviceContext)> {
    let desc = DXGI_SWAP_CHAIN_DESC1 {
        Width: w,
        Height: h,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: 2,
        SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
        AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
        ..Default::default()
    };
    let swapchain = sh.dxgi_factory.CreateSwapChainForComposition(&sh.dxgi_device, &desc, None)?;
    let dc = sh.d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
    let surface: IDXGISurface = swapchain.GetBuffer(0)?;
    let props = D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
        dpiX: 96.0 * scale,
        dpiY: 96.0 * scale,
        bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
        ..Default::default()
    };
    let bitmap = dc.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
    dc.SetTarget(&bitmap);
    dc.SetDpi(96.0 * scale, 96.0 * scale);
    // Grayscale text antialiasing: ClearType needs an opaque background, the panel is translucent.
    dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
    Ok((swapchain, dc))
}

pub unsafe fn create_gfx(sh: &Shared, swapchain: IDXGISwapChain1, dc: ID2D1DeviceContext, target: Option<IDCompositionTarget>, visual: IDCompositionVisual) -> Result<Gfx> {
    let solid = || dc.CreateSolidColorBrush(&rgb(0, 1.0), None);
    let f = &sh.formats;
    let factory = dc.GetFactory()?;
    Ok(Gfx {
        swapchain,
        factory,
        brush: solid()?,
        shadow: solid()?,
        layouts: Default::default(),
        layout_count: Default::default(),
        fades: Default::default(),
        scratch: Default::default(),
        dc,
        f_head: f[0].clone(),
        f_big: f[1].clone(),
        f_val: f[2].clone(),
        f_text: f[3].clone(),
        f_mid: f[4].clone(),
        f_note: f[5].clone(),
        bar: sh.bar.clone(),
        dw: sh.dw.clone(),
        _dcomp: sh.dcomp.clone(),
        _target: target,
        _visual: visual,
    })
}

pub unsafe fn create_graphics(sh: &Shared, hwnd: HWND, w: u32, h: u32, scale: f32) -> Result<Gfx> {
    let (swapchain, dc) = create_swapchain_dc(sh, w, h, scale)?;
    let target = sh.dcomp.CreateTargetForHwnd(hwnd, true)?;
    let visual = sh.dcomp.CreateVisual()?;
    visual.SetContent(&swapchain)?;
    target.SetRoot(&visual)?;
    sh.dcomp.Commit()?;
    kasumi::collector::startup_log("overlay", "  surface ready");
    create_gfx(sh, swapchain, dc, Some(target), visual)
}

pub unsafe fn create_layer(sh: &Shared, parent: &IDCompositionVisual, w: u32, h: u32, scale: f32) -> Result<Gfx> {
    let (swapchain, dc) = create_swapchain_dc(sh, w, h, scale)?;
    let visual = sh.dcomp.CreateVisual()?;
    visual.SetContent(&swapchain)?;
    parent.AddVisual(&visual, true, None::<&IDCompositionVisual>)?;
    sh.dcomp.Commit()?;
    create_gfx(sh, swapchain, dc, None, visual)
}
