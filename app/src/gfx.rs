//! Drawing: Direct2D into premultiplied swap chains shown through DirectComposition (so the
//! glass behind each window shows where nothing is drawn), DirectWrite text in Figtree, WIC
//! image decoding on a worker thread (decoded at the size drawn, kept under a memory budget),
//! and Lucide icons built from their SVG paths. Taken from Sofa's renderer.

use std::collections::HashMap;
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::*;
use windows_numerics::{Matrix3x2, Vector2};

pub const WM_IMAGE: u32 = 0x8000 + 1; // WM_APP + 1: a decoded image is ready

pub use crate::draw::{Align, Color, Fit, Rect};
use crate::draw::{PathSink, Pt, icon_path_data, walk_path};

/// Direct2D's form of a rectangle.
trait D2dRect {
    fn d2d(&self) -> D2D_RECT_F;
}

impl D2dRect for Rect {
    fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.x, top: self.y, right: self.x + self.w, bottom: self.y + self.h }
    }
}

/// Direct2D's form of a colour.
trait D2dColor {
    fn d2d(self) -> D2D1_COLOR_F;
}

impl D2dColor for Color {
    fn d2d(self) -> D2D1_COLOR_F {
        D2D1_COLOR_F { r: self.0, g: self.1, b: self.2, a: self.3 }
    }
}

// ---------- Images ----------

#[derive(Clone, PartialEq, Eq, Hash)]
struct ImageKey {
    path: PathBuf,
    w: u32,
    h: u32,
    cover: bool,
}

struct Decoded {
    key: ImageKey,
    pixels: Option<(u32, u32, Vec<u8>)>,
}

enum Slot {
    Loading,
    Ready { bmp: ID2D1Bitmap1, w: u32, h: u32, ready_at: f64, used: u64 },
    Failed,
}

/// Decodes images with WIC at the size they are drawn, off the UI thread.
fn decoder_thread(rx: Receiver<ImageKey>, tx: Sender<Decoded>, hwnd: isize) {
    // SAFETY: COM initialised once for this thread, before any WIC call.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    // SAFETY: plain COM object creation.
    let wic: Option<IWICImagingFactory> = unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }.ok();
    for key in rx {
        let pixels = wic.as_ref().and_then(|wic| decode(wic, &key).ok());
        if tx.send(Decoded { key, pixels }).is_err() {
            break;
        }
        // SAFETY: posting to our own window; a closed window just drops the message.
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_IMAGE, WPARAM(0), LPARAM(0));
        }
    }
    // Quitting: WIC goes before COM does on this thread.
    drop(wic);
    // SAFETY: pairs the CoInitializeEx above; nothing of COM's is used after it here.
    unsafe { CoUninitialize() };
}

fn decode(wic: &IWICImagingFactory, key: &ImageKey) -> Result<(u32, u32, Vec<u8>)> {
    // SAFETY: WIC calls on objects this function owns; buffers sized from the reported sizes.
    unsafe {
        let path = HSTRING::from(key.path.as_os_str());
        let decoder = wic.CreateDecoderFromFilename(&path, None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        let frame = decoder.GetFrame(0)?;
        let (mut sw, mut sh) = (0u32, 0u32);
        frame.GetSize(&mut sw, &mut sh)?;
        if sw == 0 || sh == 0 {
            return Err(Error::from(E_FAIL));
        }
        // Never upscale: draw-time scaling handles small sources.
        let s = if key.cover { (key.w as f32 / sw as f32).max(key.h as f32 / sh as f32) } else { (key.w as f32 / sw as f32).min(key.h as f32 / sh as f32) };
        let s = s.min(1.0);
        let (w, h) = (((sw as f32 * s).round() as u32).max(1), ((sh as f32 * s).round() as u32).max(1));
        let scaler = wic.CreateBitmapScaler()?;
        scaler.Initialize(&frame, w, h, WICBitmapInterpolationModeFant)?;
        let conv = wic.CreateFormatConverter()?;
        conv.Initialize(&scaler, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeMedianCut)?;
        let stride = w * 4;
        let mut buf = vec![0u8; (stride * h) as usize];
        conv.CopyPixels(std::ptr::null(), stride, &mut buf)?;
        Ok((w, h, buf))
    }
}

// ---------- Icons: SVG path data to Direct2D geometry ----------

struct PathBuilder {
    sink: ID2D1GeometrySink,
    open: bool,
    filled: bool,
}

fn v(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

impl PathSink for PathBuilder {
    fn begin(&mut self, p: Pt) {
        self.end(false);
        // SAFETY: the sink is open until `close`.
        unsafe { self.sink.BeginFigure(v(p.0, p.1), if self.filled { D2D1_FIGURE_BEGIN_FILLED } else { D2D1_FIGURE_BEGIN_HOLLOW }) };
        self.open = true;
    }
    fn end(&mut self, closed: bool) {
        if self.open {
            // SAFETY: a figure is open.
            unsafe { self.sink.EndFigure(if closed { D2D1_FIGURE_END_CLOSED } else { D2D1_FIGURE_END_OPEN }) };
            self.open = false;
        }
    }
    fn line(&mut self, p: Pt) {
        // SAFETY: the sink is open until `close`.
        unsafe { self.sink.AddLine(v(p.0, p.1)) };
    }
    fn cubic(&mut self, c1: Pt, c2: Pt, p: Pt) {
        // SAFETY: the sink is open until `close`.
        unsafe { self.sink.AddBezier(&D2D1_BEZIER_SEGMENT { point1: v(c1.0, c1.1), point2: v(c2.0, c2.1), point3: v(p.0, p.1) }) };
    }
    fn quad(&mut self, c1: Pt, p: Pt) {
        // SAFETY: the sink is open until `close`.
        unsafe { self.sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT { point1: v(c1.0, c1.1), point2: v(p.0, p.1) }) };
    }
    fn arc(&mut self, _from: Pt, to: Pt, rx: f32, ry: f32, rotation: f32, large: bool, sweep: bool) {
        // SAFETY: the sink is open until `close`.
        unsafe {
            self.sink.AddArc(&D2D1_ARC_SEGMENT {
                point: v(to.0, to.1),
                size: D2D_SIZE_F { width: rx, height: ry },
                rotationAngle: rotation,
                sweepDirection: if sweep { D2D1_SWEEP_DIRECTION_CLOCKWISE } else { D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE },
                arcSize: if large { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
            })
        };
    }
}

// ---------- Renderer ----------

/// Text, size x10, weight, width, line count, alignment (+8 with letter spacing).
type LayoutKey = (String, u32, u32, u32, u32, u8);

/// One window Glassbar draws into: a premultiplied-alpha swap chain shown through
/// DirectComposition, so what is left transparent shows the window's blur behind it.
pub struct Surface {
    swapchain: IDXGISwapChain1,
    _target: IDCompositionTarget,
    _visual: IDCompositionVisual,
    bitmap: Option<ID2D1Bitmap1>,
    pub width: u32,
    pub height: u32,
}

pub struct Gfx {
    factory: ID2D1Factory1,
    dwrite: IDWriteFactory5,
    fonts: Option<IDWriteFontCollection>,
    family: HSTRING,
    d3d: ID3D11Device,
    device: ID2D1Device,
    d3d_context: ID3D11DeviceContext,
    dxgi: IDXGIDevice3,
    dcomp: IDCompositionDevice,
    dc: ID2D1DeviceContext,
    brush: ID2D1SolidColorBrush,
    round: ID2D1StrokeStyle1,
    formats: HashMap<(u32, u32), IDWriteTextFormat>,
    layouts: HashMap<LayoutKey, (IDWriteTextLayout, u64)>,
    icons: HashMap<(&'static str, bool), ID2D1PathGeometry1>,
    images: HashMap<ImageKey, Slot>,
    /// Pictures handed over as pixels (tray icons, window icons), by key.
    raw: HashMap<String, ID2D1Bitmap1>,
    image_bytes: u64,
    requests: Sender<ImageKey>,
    decoded: Receiver<Decoded>,
    /// The `images` thread, joined when Glassbar quits.
    decoder: Option<std::thread::JoinHandle<()>>,
    frame: u64,
    pub now: f64,
    /// The liquid glass effects, made on first use.
    fx: Option<Effects>,
}

/// How a window's glass looks.
#[derive(Clone, Copy, Debug)]
pub struct Look {
    /// Blur (standard deviation, pixels).
    pub blur: f32,
    pub saturation: f32,
    /// How much of the colour is kept (the rest goes to dark), and a lift toward white.
    pub keep: f32,
    pub lift: f32,
    /// The displacement map's scale (pixels per full step), and how differently red and blue
    /// bend from green (0.1 = 10 %).
    pub scale: f32,
    pub fringe: f32,
}

/// The glass thickened under the pointer: where (window pixels), how wide, how much larger
/// it shows what is behind, and how far it is shown (0..1).
#[derive(Clone, Copy, Debug)]
pub struct Warp {
    pub x: f32,
    pub y: f32,
    pub rx: f32,
    pub ry: f32,
    pub mag: f32,
    pub on: f32,
}

/// The effect graph: shift the band to the window, blur, tone, then bend each colour on its own
/// and add them back up.
struct Effects {
    shift: ID2D1Effect,
    blur: ID2D1Effect,
    color: ID2D1Effect,
    bend: [ID2D1Effect; 3],
    only: [ID2D1Effect; 3],
    mix: ID2D1Effect,
}

impl Effects {
    fn new(dc: &ID2D1DeviceContext) -> Result<Effects> {
        // SAFETY: effects created on our own device context.
        unsafe {
            let make = |id: &GUID| dc.CreateEffect(id);
            let blur = make(&CLSID_D2D1GaussianBlur)?;
            set_u32(&blur, D2D1_GAUSSIANBLUR_PROP_BORDER_MODE.0 as u32, D2D1_BORDER_MODE_HARD.0 as u32)?;
            let color = make(&CLSID_D2D1ColorMatrix)?;
            set_u32(&color, D2D1_COLORMATRIX_PROP_ALPHA_MODE.0 as u32, D2D1_COLORMATRIX_ALPHA_MODE_STRAIGHT.0 as u32)?;
            let bend = [make(&CLSID_D2D1DisplacementMap)?, make(&CLSID_D2D1DisplacementMap)?, make(&CLSID_D2D1DisplacementMap)?];
            for b in &bend {
                set_u32(b, D2D1_DISPLACEMENTMAP_PROP_X_CHANNEL_SELECT.0 as u32, D2D1_CHANNEL_SELECTOR_R.0 as u32)?;
                set_u32(b, D2D1_DISPLACEMENTMAP_PROP_Y_CHANNEL_SELECT.0 as u32, D2D1_CHANNEL_SELECTOR_G.0 as u32)?;
            }
            let only = [make(&CLSID_D2D1ColorMatrix)?, make(&CLSID_D2D1ColorMatrix)?, make(&CLSID_D2D1ColorMatrix)?];
            for (k, o) in only.iter().enumerate() {
                // Keeps one channel (red, green or blue) and full alpha.
                let mut m = [0f32; 20];
                m[k * 4 + k] = 1.0;
                m[19] = 1.0;
                set_u32(o, D2D1_COLORMATRIX_PROP_ALPHA_MODE.0 as u32, D2D1_COLORMATRIX_ALPHA_MODE_STRAIGHT.0 as u32)?;
                set_bytes(o, D2D1_COLORMATRIX_PROP_COLOR_MATRIX.0 as u32, D2D1_PROPERTY_TYPE_MATRIX_5X4, &m)?;
            }
            let mix = make(&CLSID_D2D1Composite)?;
            mix.SetInputCount(3)?;
            set_u32(&mix, D2D1_COMPOSITE_PROP_MODE.0 as u32, D2D1_COMPOSITE_MODE_PLUS.0 as u32)?;
            Ok(Effects { shift: make(&CLSID_D2D12DAffineTransform)?, blur, color, bend, only, mix })
        }
    }
}

/// A colour matrix: saturation, then toned down (`keep`) and lifted, alpha made opaque (the
/// desktop's alpha is often 0).
fn tone(sat: f32, keep: f32, lift: f32) -> [f32; 20] {
    let wts = [0.2126f32, 0.7152, 0.0722];
    let mut m = [0f32; 20];
    for col in 0..3 {
        for row in 0..3 {
            m[row * 4 + col] = keep * ((1.0 - sat) * wts[row] + if row == col { sat } else { 0.0 });
        }
        m[16 + col] = lift;
    }
    m[19] = 1.0;
    m
}

/// Live copy of a strip of one screen (desktop duplication), for the glass.
pub struct Behind {
    dup: IDXGIOutputDuplication,
    /// The screen's top-left corner on the desktop.
    origin: (i32, i32),
    /// The strip kept, in screen pixels.
    pub band: RECT,
    tex: ID3D11Texture2D,
    bitmap: ID2D1Bitmap1,
    /// A frame has been copied (the first after opening always is), and the whole band is from
    /// one (not only the part kept from the band before).
    pub has_frame: bool,
    pub fresh: bool,
}

/// Whether a duplicated frame changed anything inside `band` (screen-relative pixels).
fn frame_touches(dup: &IDXGIOutputDuplication, info: &DXGI_OUTDUPL_FRAME_INFO, band: &RECT) -> bool {
    let n = info.TotalMetadataBufferSize;
    if n == 0 {
        return true;
    }
    let hit = |r: &RECT| r.left < band.right && r.right > band.left && r.top < band.bottom && r.bottom > band.top;
    let mut rects = vec![RECT::default(); (n as usize / std::mem::size_of::<RECT>()) + 1];
    let mut used = 0u32;
    // SAFETY: buffers sized from the frame's metadata size.
    unsafe {
        if dup.GetFrameDirtyRects(n, rects.as_mut_ptr(), &mut used).is_err() {
            return true;
        }
        if rects[..used as usize / std::mem::size_of::<RECT>()].iter().any(hit) {
            return true;
        }
        let mut moves = vec![DXGI_OUTDUPL_MOVE_RECT::default(); (n as usize / std::mem::size_of::<DXGI_OUTDUPL_MOVE_RECT>()) + 1];
        if dup.GetFrameMoveRects(n, moves.as_mut_ptr(), &mut used).is_err() {
            return true;
        }
        moves[..used as usize / std::mem::size_of::<DXGI_OUTDUPL_MOVE_RECT>()].iter().any(|m| hit(&m.DestinationRect))
    }
}

/// Sets an effect property from plain values.
fn set_bytes<T: Copy>(fx: &ID2D1Effect, index: u32, kind: D2D1_PROPERTY_TYPE, v: &[T]) -> Result<()> {
    // SAFETY: the slice is viewed as the bytes it is made of, for the length of the call.
    unsafe {
        let bytes = std::slice::from_raw_parts(v.as_ptr().cast::<u8>(), std::mem::size_of_val(v));
        fx.SetValue(index, kind, bytes)
    }
}

fn set_u32(fx: &ID2D1Effect, index: u32, v: u32) -> Result<()> {
    set_bytes(fx, index, D2D1_PROPERTY_TYPE_ENUM, &[v])
}

/// Decoded pixels kept as bitmaps: icons are small, 32 MB is plenty.
fn image_budget() -> u64 {
    32 * 1024 * 1024
}

impl Gfx {
    /// Quitting: the `images` thread ends after the picture it is decoding. Returns the thread
    /// to wait for.
    pub fn stop_decoder(&mut self) -> Option<std::thread::JoinHandle<()>> {
        // A sender whose receiver is already gone stands in; the real one is dropped here.
        self.requests = channel::<ImageKey>().0;
        self.decoder.take()
    }

    /// The renderer. `notify` is the window told (WM_IMAGE) when a picture is decoded.
    pub fn new(notify: HWND, font_woff2: &[u8]) -> Result<Gfx> {
        // SAFETY: Direct2D/DirectWrite/D3D11/DXGI/DirectComposition creation with valid
        // arguments; every interface returned is owned by the struct.
        unsafe {
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, Some(&D2D1_FACTORY_OPTIONS::default()))?;
            let dwrite: IDWriteFactory5 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let mut d3d: Option<ID3D11Device> = None;
            let levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_10_0];
            let mut created = Err(Error::from(E_FAIL));
            for driver in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
                // Only the UI thread uses the device: single-threaded skips Direct3D's locking.
                created = D3D11CreateDevice(None, driver, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_SINGLETHREADED, Some(&levels), D3D11_SDK_VERSION, Some(&mut d3d), None, None);
                if created.is_ok() {
                    break;
                }
            }
            created?;
            let d3d = d3d.ok_or_else(|| Error::from(E_FAIL))?;
            let dxgi: IDXGIDevice3 = d3d.cast()?;
            let d3d_context = d3d.GetImmediateContext()?;
            let device = factory.CreateDevice(&dxgi)?;
            let dc = device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            let dcomp: IDCompositionDevice = DCompositionCreateDevice(&dxgi)?;
            dc.SetUnitMode(D2D1_UNIT_MODE_PIXELS);
            dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = dc.CreateSolidColorBrush(&Color::hex(0xffffff).d2d(), None)?;
            let round = factory.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES1 {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    dashCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    miterLimit: 10.0,
                    dashStyle: D2D1_DASH_STYLE_SOLID,
                    dashOffset: 0.0,
                    transformType: D2D1_STROKE_TRANSFORM_TYPE_NORMAL,
                },
                None,
            )?;
            let fonts = load_font(&dwrite, font_woff2).ok();
            let family = HSTRING::from(if fonts.is_some() { "Figtree" } else { "Segoe UI" });
            let (requests, rx) = channel::<ImageKey>();
            let (tx, decoded) = channel::<Decoded>();
            let h = notify.0 as isize;
            let decoder = Some(std::thread::Builder::new().name("images".into()).spawn(move || decoder_thread(rx, tx, h)).map_err(|_| Error::from(E_FAIL))?);
            Ok(Gfx {
                factory,
                dwrite,
                fonts,
                family,
                d3d,
                device,
                d3d_context,
                dxgi,
                dcomp,
                dc,
                brush,
                round,
                formats: HashMap::new(),
                layouts: HashMap::new(),
                icons: HashMap::new(),
                images: HashMap::new(),
                raw: HashMap::new(),
                image_bytes: 0,
                requests,
                decoded,
                decoder,
                frame: 0,
                now: 0.0,
                fx: None,
            })
        }
    }

    /// A surface for `hwnd` (a window created with WS_EX_NOREDIRECTIONBITMAP).
    pub fn surface(&self, hwnd: HWND, width: u32, height: u32) -> Result<Surface> {
        let (width, height) = (width.max(1), height.max(1));
        // SAFETY: DXGI and DirectComposition objects created here and owned by the surface.
        unsafe {
            let adapter = self.dxgi.GetAdapter()?;
            let dxgi_factory: IDXGIFactory2 = adapter.GetParent()?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: width,
                Height: height,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                Stereo: false.into(),
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                Flags: 0,
            };
            let swapchain = dxgi_factory.CreateSwapChainForComposition(&self.d3d, &desc, None)?;
            let target = self.dcomp.CreateTargetForHwnd(hwnd, true)?;
            let visual = self.dcomp.CreateVisual()?;
            visual.SetContent(&swapchain)?;
            target.SetRoot(&visual)?;
            self.dcomp.Commit()?;
            Ok(Surface { swapchain, _target: target, _visual: visual, bitmap: None, width, height })
        }
    }

    /// Starts a frame on `s`, resized to `width` x `height` first when it changed. Cleared to
    /// transparent.
    pub fn begin(&mut self, s: &mut Surface, width: u32, height: u32, now: f64) -> Result<()> {
        let (width, height) = (width.max(1), height.max(1));
        // SAFETY: the target is released before the buffers are resized; the bitmap wraps our
        // own back buffer; BeginDraw is matched by `end`.
        unsafe {
            if (width, height) != (s.width, s.height) {
                self.dc.SetTarget(None);
                s.bitmap = None;
                s.swapchain.ResizeBuffers(0, width, height, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
                s.width = width;
                s.height = height;
            }
            // A flip-model buffer is only valid until the next Present: wrap it each frame.
            let surface: IDXGISurface = s.swapchain.GetBuffer(0)?;
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                colorContext: ManuallyDrop::new(None),
            };
            let target = self.dc.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
            self.dc.SetTarget(&target);
            s.bitmap = Some(target);
            self.now = now;
            self.frame += 1;
            self.dc.BeginDraw();
            self.dc.SetTransform(&Matrix3x2::identity());
            self.dc.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
        }
        Ok(())
    }

    pub fn end(&mut self, s: &mut Surface) -> Result<()> {
        // SAFETY: matched with `begin`; the target is let go before Present.
        unsafe {
            let r = self.dc.EndDraw(None, None);
            self.dc.SetTarget(None);
            s.bitmap = None;
            r?;
            s.swapchain.Present(1, DXGI_PRESENT(0)).ok()?;
        }
        // Text layouts not drawn for a while are dropped.
        let frame = self.frame;
        if frame.is_multiple_of(300) {
            self.layouts.retain(|_, (_, used)| frame - *used < 600);
        }
        Ok(())
    }

    // ---------- What is behind a window ----------

    /// Starts duplicating the screen whose desktop rectangle is `area`, keeping the strip
    /// `band` (screen pixels) of it. None when Windows' desktop duplication is not available
    /// (another graphics adapter, a remote session): the caller falls back to the wallpaper.
    pub fn behind_open(&self, area: RECT, band: RECT) -> Option<Behind> {
        // SAFETY: DXGI/D3D objects created here and owned by the result.
        unsafe {
            let adapter = self.dxgi.GetAdapter().ok()?;
            let mut i = 0;
            while let Ok(out) = adapter.EnumOutputs(i) {
                i += 1;
                let Ok(d) = out.GetDesc() else { continue };
                if d.DesktopCoordinates != area {
                    continue;
                }
                let o1: IDXGIOutput1 = out.cast().ok()?;
                let dup = o1.DuplicateOutput(&self.d3d).ok()?;
                let (tex, bitmap) = self.band_texture(band)?;
                return Some(Behind { dup, origin: (area.left, area.top), band, tex, bitmap, has_frame: false, fresh: false });
            }
            None
        }
    }

    /// A texture for a band of the screen and the Direct2D bitmap that reads it.
    fn band_texture(&self, band: RECT) -> Option<(ID3D11Texture2D, ID2D1Bitmap1)> {
        let (w, h) = ((band.right - band.left).max(1) as u32, (band.bottom - band.top).max(1) as u32);
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        // SAFETY: a texture and a bitmap over it, owned by the result.
        unsafe {
            let mut tex: Option<ID3D11Texture2D> = None;
            self.d3d.CreateTexture2D(&desc, None, Some(&mut tex)).ok()?;
            let tex = tex?;
            let surface: IDXGISurface = tex.cast().ok()?;
            let props = D2D1_BITMAP_PROPERTIES1 {
                // The desktop's alpha means nothing: drawn as opaque.
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                colorContext: ManuallyDrop::new(None),
            };
            let bitmap = self.dc.CreateBitmapFromDxgiSurface(&surface, Some(&props)).ok()?;
            Some((tex, bitmap))
        }
    }

    /// Keeps another band of the screen (the launcher or a panel opened, or closed). What the
    /// old band and the new one share is kept; the rest comes with the screen's next frame
    /// (`fresh` until then is false).
    pub fn behind_reband(&self, b: &mut Behind, band: RECT) -> bool {
        if b.band == band {
            return true;
        }
        let Some((tex, bitmap)) = self.band_texture(band) else { return false };
        let common = RECT { left: band.left.max(b.band.left), top: band.top.max(b.band.top), right: band.right.min(b.band.right), bottom: band.bottom.min(b.band.bottom) };
        if b.has_frame && common.right > common.left && common.bottom > common.top {
            let bx = D3D11_BOX { left: (common.left - b.band.left) as u32, top: (common.top - b.band.top) as u32, front: 0, right: (common.right - b.band.left) as u32, bottom: (common.bottom - b.band.top) as u32, back: 1 };
            // SAFETY: both textures are ours, the box lies inside both.
            unsafe { self.d3d_context.CopySubresourceRegion(&tex, 0, (common.left - band.left) as u32, (common.top - band.top) as u32, 0, &b.tex, 0, Some(&bx)) };
        } else {
            b.has_frame = false;
        }
        b.tex = tex;
        b.bitmap = bitmap;
        b.band = band;
        b.fresh = false;
        true
    }

    /// A picture of the band right away, from the screen through GDI (which leaves out windows
    /// kept from captures, as the duplication does): the duplication delivers a picture only once
    /// something on the screen changes, so on a still desktop the glass would wait for nothing.
    pub fn behind_seed(&self, b: &mut Behind) {
        let (w, h) = (b.band.right - b.band.left, b.band.bottom - b.band.top);
        if w <= 0 || h <= 0 {
            return;
        }
        // (Without CAPTUREBLT: it hides and redraws the pointer for the copy, which shows as a
        // flicker or a stall. Other programs' layered windows are missing from this first picture
        // until the duplication's next frame.)
        use windows::Win32::Graphics::Gdi::*;
        // SAFETY: GDI objects created and released here; the bits are read while the section lives,
        // and the copy goes into our own texture with the section's row pitch.
        unsafe {
            let screen = GetDC(None);
            let mem = CreateCompatibleDC(Some(screen));
            let info = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() }, ..Default::default() };
            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            if let Ok(dib) = CreateDIBSection(Some(mem), &info, DIB_RGB_COLORS, &mut bits, None, 0)
                && !bits.is_null()
            {
                let old = SelectObject(mem, dib.into());
                let ok = BitBlt(mem, 0, 0, w, h, Some(screen), b.band.left, b.band.top, SRCCOPY).is_ok();
                if ok {
                    self.d3d_context.UpdateSubresource(&b.tex, 0, None, bits, (w * 4) as u32, 0);
                    b.has_frame = true;
                    b.fresh = true;
                }
                SelectObject(mem, old);
                let _ = DeleteObject(dib.into());
            }
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
        }
    }

    /// Takes the screen's newest frame, if any, and copies the band out of it when something in
    /// the band changed. Ok(true) when the copy changed; Err when the duplication was lost (a
    /// display change, the secure desktop): open it again.
    pub fn behind_poll(&mut self, b: &mut Behind) -> Result<bool> {
        // SAFETY: the frame is released before returning; the copy stays inside both textures.
        unsafe {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut res: Option<IDXGIResource> = None;
            if let Err(e) = b.dup.AcquireNextFrame(0, &mut info, &mut res) {
                return if e.code() == DXGI_ERROR_WAIT_TIMEOUT { Ok(false) } else { Err(e) };
            }
            let band = RECT { left: b.band.left - b.origin.0, top: b.band.top - b.origin.1, right: b.band.right - b.origin.0, bottom: b.band.bottom - b.origin.1 };
            let mut changed = false;
            // Only the pointer moved (or the duplication's empty first frame): nothing new.
            if info.LastPresentTime != 0 {
                let touches = !b.fresh || frame_touches(&b.dup, &info, &band);
                if touches && let Some(src) = res.as_ref().and_then(|r| r.cast::<ID3D11Texture2D>().ok()) {
                    let bx = D3D11_BOX { left: band.left.max(0) as u32, top: band.top.max(0) as u32, front: 0, right: band.right.max(0) as u32, bottom: band.bottom.max(0) as u32, back: 1 };
                    self.d3d_context.CopySubresourceRegion(&b.tex, 0, 0, 0, 0, &src, 0, Some(&bx));
                    b.has_frame = true;
                    b.fresh = true;
                    changed = true;
                }
            }
            drop(res);
            let _ = b.dup.ReleaseFrame();
            Ok(changed)
        }
    }

    /// Draws what is behind a window as liquid glass, cut to `outline` (window pixels):
    /// - lightly blurred (`look.blur`), richer in colour and toned (`look.keep`) so text stays
    ///   readable;
    /// - bent at its curved edges by the map `map_key` (see `liquid::glass_maps`), red, green
    ///   and blue each by a slightly different amount, so the edges split light into colours;
    /// - thickened under the pointer (`warp`): magnified there, fading out smoothly, no rim;
    /// - lit by `light_key` (rim, glow, sheen).
    ///
    /// (`x`, `y`): the window's corner in the band.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_glass(&mut self, b: &Behind, x: f32, y: f32, outline: &[(f32, f32)], look: &Look, map_key: &str, light_key: &str, warp: Option<Warp>) -> Result<()> {
        let (Some(map), Some(light)) = (self.raw.get(map_key).cloned(), self.raw.get(light_key).cloned()) else { return Ok(()) };
        if outline.len() < 3 {
            return Ok(());
        }
        // SAFETY: inside BeginDraw/EndDraw; effects, geometry and brushes belong to our device
        // context; layers are popped, masks released and the transform reset before returning.
        unsafe {
            if self.fx.is_none() {
                self.fx = Some(Effects::new(&self.dc)?);
            }
            let Some(fx) = &self.fx else { return Ok(()) };
            set_bytes(&fx.blur, D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32, D2D1_PROPERTY_TYPE_FLOAT, &[look.blur])?;
            set_bytes(&fx.color, D2D1_COLORMATRIX_PROP_COLOR_MATRIX.0 as u32, D2D1_PROPERTY_TYPE_MATRIX_5X4, &tone(look.saturation, look.keep, look.lift))?;
            for (k, bend) in fx.bend.iter().enumerate() {
                // Red bends most, blue least: the edge splits light like a prism.
                let spread = [1.0 + look.fringe, 1.0, 1.0 - look.fringe][k];
                set_bytes(bend, D2D1_DISPLACEMENTMAP_PROP_SCALE.0 as u32, D2D1_PROPERTY_TYPE_FLOAT, &[look.scale * spread])?;
            }
            // The band moved so the window's corner is at (0, 0): the map lines up with it.
            set_bytes(&fx.shift, D2D1_2DAFFINETRANSFORM_PROP_TRANSFORM_MATRIX.0 as u32, D2D1_PROPERTY_TYPE_MATRIX_3X2, &[1.0f32, 0.0, 0.0, 1.0, -x, -y])?;
            let src: ID2D1Image = b.bitmap.cast()?;
            fx.shift.SetInput(0, Some(&src), true);
            fx.blur.SetInput(0, Some(&fx.shift.GetOutput()?), true);
            fx.color.SetInput(0, Some(&fx.blur.GetOutput()?), true);
            let toned = fx.color.GetOutput()?;
            let map_img: ID2D1Image = map.cast()?;
            for k in 0..3 {
                fx.bend[k].SetInput(0, Some(&toned), true);
                fx.bend[k].SetInput(1, Some(&map_img), true);
                fx.only[k].SetInput(0, Some(&fx.bend[k].GetOutput()?), true);
                fx.mix.SetInput(k as u32, Some(&fx.only[k].GetOutput()?), true);
            }
            let glass = fx.mix.GetOutput()?;
            let shape = self.path(outline)?;
            let layer = |g: &ID2D1Geometry, brush: Option<ID2D1Brush>| D2D1_LAYER_PARAMETERS1 {
                contentBounds: D2D_RECT_F { left: -1e6, top: -1e6, right: 1e6, bottom: 1e6 },
                geometricMask: ManuallyDrop::new(Some(g.clone())),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                maskTransform: Matrix3x2::identity(),
                opacity: 1.0,
                opacityBrush: ManuallyDrop::new(brush),
                layerOptions: D2D1_LAYER_OPTIONS1_NONE,
            };
            let outer = layer(&shape, None);
            self.dc.PushLayer(&outer, None);
            self.dc.DrawImage(&glass, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
            if let Some(wp) = warp.filter(|w| w.on > 0.01) {
                // Under the pointer the liquid is thicker: what is behind shows larger there,
                // fading smoothly into the rest (a soft mask, no edge of its own).
                let stops = [
                    D2D1_GRADIENT_STOP { position: 0.0, color: Color(1.0, 1.0, 1.0, wp.on).d2d() },
                    D2D1_GRADIENT_STOP { position: 0.55, color: Color(1.0, 1.0, 1.0, 0.6 * wp.on).d2d() },
                    D2D1_GRADIENT_STOP { position: 1.0, color: Color(1.0, 1.0, 1.0, 0.0).d2d() },
                ];
                let coll = self.dc.CreateGradientStopCollection(&stops, D2D1_COLOR_SPACE_SRGB, D2D1_COLOR_SPACE_SRGB, D2D1_BUFFER_PRECISION_8BPC_UNORM, D2D1_EXTEND_MODE_CLAMP, D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT)?;
                let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES { center: v(wp.x, wp.y), gradientOriginOffset: v(0.0, 0.0), radiusX: wp.rx, radiusY: wp.ry };
                let fade: ID2D1Brush = self.dc.CreateRadialGradientBrush(&props, None, &coll)?.cast()?;
                let soft = layer(&shape, Some(fade));
                self.dc.PushLayer(&soft, None);
                let m = wp.mag;
                self.dc.SetTransform(&Matrix3x2 { M11: m, M12: 0.0, M21: 0.0, M22: m, M31: wp.x * (1.0 - m), M32: wp.y * (1.0 - m) });
                self.dc.DrawImage(&glass, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
                self.dc.SetTransform(&Matrix3x2::identity());
                self.dc.PopLayer();
                drop(ManuallyDrop::into_inner(soft.geometricMask));
                drop(ManuallyDrop::into_inner(soft.opacityBrush));
                // A soft highlight just above and left of it, where the swell catches the light.
                let hl = [
                    D2D1_GRADIENT_STOP { position: 0.0, color: Color(1.0, 1.0, 1.0, 0.16 * wp.on).d2d() },
                    D2D1_GRADIENT_STOP { position: 1.0, color: Color(1.0, 1.0, 1.0, 0.0).d2d() },
                ];
                let coll = self.dc.CreateGradientStopCollection(&hl, D2D1_COLOR_SPACE_SRGB, D2D1_COLOR_SPACE_SRGB, D2D1_BUFFER_PRECISION_8BPC_UNORM, D2D1_EXTEND_MODE_CLAMP, D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT)?;
                let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES { center: v(wp.x - wp.rx * 0.3, wp.y - wp.ry * 0.45), gradientOriginOffset: v(0.0, 0.0), radiusX: wp.rx * 0.55, radiusY: wp.ry * 0.35 };
                let shine = self.dc.CreateRadialGradientBrush(&props, None, &coll)?;
                self.dc.FillGeometry(&shape, &shine, None);
            }
            let l: ID2D1Image = light.cast()?;
            self.dc.DrawImage(&l, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
            self.dc.PopLayer();
            drop(ManuallyDrop::into_inner(outer.geometricMask));
        }
        Ok(())
    }

    /// A closed shape through `pts`.
    fn path(&self, pts: &[(f32, f32)]) -> Result<ID2D1Geometry> {
        // SAFETY: a path geometry built and closed here.
        unsafe {
            let p = self.factory.CreatePathGeometry()?;
            let sink = p.Open()?;
            sink.BeginFigure(v(pts[0].0, pts[0].1), D2D1_FIGURE_BEGIN_FILLED);
            let rest: Vec<Vector2> = pts[1..].iter().map(|&(x, y)| v(x, y)).collect();
            sink.AddLines(&rest);
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            p.cast()
        }
    }
    /// A picture given as 32-bit premultiplied BGRA rows, kept under `key` until replaced.
    pub fn put_raw(&mut self, key: &str, w: u32, h: u32, px: &[u8]) {
        if w == 0 || h == 0 || px.len() < (w * h * 4) as usize {
            return;
        }
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
            colorContext: ManuallyDrop::new(None),
        };
        // SAFETY: `px` holds `h` rows of `w * 4` bytes (checked above).
        if let Ok(bmp) = unsafe { self.dc.CreateBitmap(D2D_SIZE_U { width: w, height: h }, Some(px.as_ptr().cast()), w * 4, &props) } {
            self.raw.insert(key.to_owned(), bmp);
        }
    }

    pub fn has_raw(&self, key: &str) -> bool {
        self.raw.contains_key(key)
    }

    /// A raw picture's size in pixels.
    pub fn raw_size(&self, key: &str) -> Option<(u32, u32)> {
        // SAFETY: reads the size of our own bitmap.
        self.raw.get(key).map(|b| unsafe { b.GetPixelSize() }).map(|s| (s.width, s.height))
    }

    pub fn drop_raw(&mut self, key: &str) {
        self.raw.remove(key);
    }

    /// Draws a picture given with `put_raw`, fitted inside `r`. False when there is none.
    pub fn raw(&self, key: &str, r: Rect, opacity: f32) -> bool {
        let Some(bmp) = self.raw.get(key) else { return false };
        // SAFETY: inside BeginDraw/EndDraw; a bitmap of our device context.
        unsafe {
            let size = bmp.GetPixelSize();
            let (bw, bh) = (size.width as f32, size.height as f32);
            let s = (r.w / bw).min(r.h / bh);
            let (dw, dh) = (bw * s, bh * s);
            let dst = Rect::new(r.x + (r.w - dw) / 2.0, r.y + (r.h - dh) / 2.0, dw, dh);
            self.dc.DrawBitmap(bmp, Some(&dst.d2d()), opacity, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None);
        }
        true
    }

    pub fn clear(&self, c: Color) {
        // SAFETY: inside BeginDraw/EndDraw.
        unsafe { self.dc.Clear(Some(&c.d2d())) };
    }

    fn color(&self, c: Color) -> &ID2D1SolidColorBrush {
        // SAFETY: a plain setter on our brush.
        unsafe { self.brush.SetColor(&c.d2d()) };
        &self.brush
    }

    pub fn fill(&self, r: Rect, c: Color, radius: f32) {
        // SAFETY: inside BeginDraw/EndDraw.
        unsafe {
            if radius > 0.0 {
                self.dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius }, self.color(c));
            } else {
                self.dc.FillRectangle(&r.d2d(), self.color(c));
            }
        }
    }

    pub fn clip(&self, r: Rect) {
        // SAFETY: inside BeginDraw/EndDraw; matched by `unclip`.
        unsafe { self.dc.PushAxisAlignedClip(&r.d2d(), D2D1_ANTIALIAS_MODE_ALIASED) };
    }

    pub fn unclip(&self) {
        // SAFETY: matches a `clip`.
        unsafe { self.dc.PopAxisAlignedClip() };
    }


    pub fn stroke(&self, r: Rect, c: Color, radius: f32, width: f32) {
        // SAFETY: inside BeginDraw/EndDraw.
        unsafe { self.dc.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius }, self.color(c), width, None) };
    }

    /// A rounded shape filled (`stroke` None) or outlined with a vertical gradient: the glass's
    /// rim light and sheen. Stops are fractions of the shape's height.
    pub fn glass_gradient(&self, r: Rect, radius: f32, stops: &[(f32, Color)], stroke: Option<f32>) {
        let s: Vec<D2D1_GRADIENT_STOP> = stops.iter().map(|(p, c)| D2D1_GRADIENT_STOP { position: *p, color: c.d2d() }).collect();
        // SAFETY: inside BeginDraw/EndDraw; brush resources live for this call.
        unsafe {
            let Ok(coll) = self.dc.CreateGradientStopCollection(&s, D2D1_COLOR_SPACE_SRGB, D2D1_COLOR_SPACE_SRGB, D2D1_BUFFER_PRECISION_8BPC_UNORM, D2D1_EXTEND_MODE_CLAMP, D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT) else { return };
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: v(r.x, r.y), endPoint: v(r.x, r.bottom()) };
            let Ok(b) = self.dc.CreateLinearGradientBrush(&props, None, &coll) else { return };
            let rr = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius };
            match stroke {
                Some(w) => self.dc.DrawRoundedRectangle(&rr, &b, w, None),
                None => self.dc.FillRoundedRectangle(&rr, &b),
            }
        }
    }

    /// A drawn picture kept with `put_raw`, as an image to draw again (the lens).
    pub fn raw_image(&self, key: &str) -> Option<ID2D1Image> {
        self.raw.get(key).and_then(|b| b.cast().ok())
    }

    /// A linear gradient from `a` to `b` over `r` (vertical when `vertical`), with stops at
    /// fractions: used only as a scrim to keep text readable over art.
    pub fn gradient(&self, r: Rect, stops: &[(f32, Color)], vertical: bool) {
        let s: Vec<D2D1_GRADIENT_STOP> = stops.iter().map(|(p, c)| D2D1_GRADIENT_STOP { position: *p, color: c.d2d() }).collect();
        // SAFETY: inside BeginDraw/EndDraw; brush resources live for this call.
        unsafe {
            let Ok(coll) = self.dc.CreateGradientStopCollection(&s, D2D1_COLOR_SPACE_SRGB, D2D1_COLOR_SPACE_SRGB, D2D1_BUFFER_PRECISION_8BPC_UNORM, D2D1_EXTEND_MODE_CLAMP, D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT) else { return };
            let (p0, p1) = if vertical { (v(r.x, r.y), v(r.x, r.bottom())) } else { (v(r.x, r.y), v(r.right(), r.y)) };
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: p0, endPoint: p1 };
            if let Ok(b) = self.dc.CreateLinearGradientBrush(&props, None, &coll) {
                self.dc.FillRectangle(&r.d2d(), &b);
            }
        }
    }

    // ---------- Text ----------

    fn format(&mut self, size: f32, weight: u32) -> Option<IDWriteTextFormat> {
        let key = ((size * 10.0).round() as u32, weight);
        if let Some(f) = self.formats.get(&key) {
            return Some(f.clone());
        }
        // SAFETY: DirectWrite object creation with valid arguments.
        let f = unsafe {
            self.dwrite.CreateTextFormat(
                &self.family,
                self.fonts.as_ref(),
                DWRITE_FONT_WEIGHT(weight as i32),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!("en-us"),
            )
        }
        .ok()?;
        self.formats.insert(key, f.clone());
        Some(f)
    }

    /// A cached text layout: `lines` 0 means one line, no wrap; otherwise wrap and cut to that
    /// many lines with an ellipsis. `tracking` is letter spacing in ems.
    #[allow(clippy::too_many_arguments)]
    fn layout(&mut self, text: &str, size: f32, weight: u32, width: f32, lines: u32, align: Align, tracking: f32) -> Option<IDWriteTextLayout> {
        let key = (text.to_owned(), (size * 10.0) as u32, weight, width as u32, lines, align as u8 + if tracking != 0.0 { 8 } else { 0 });
        if let Some((l, used)) = self.layouts.get_mut(&key) {
            *used = self.frame;
            return Some(l.clone());
        }
        let format = self.format(size, weight)?;
        let wide: Vec<u16> = text.encode_utf16().collect();
        // Wrapped text gets a fixed line height (1.2 em), so `lines` lines always fit.
        let line_h = size * 1.2;
        let max_h = if lines == 0 { size * 2.0 } else { line_h * lines as f32 + 1.0 };
        // SAFETY: DirectWrite calls on objects created here.
        let layout = unsafe {
            let l = self.dwrite.CreateTextLayout(&wide, &format, width.max(1.0), max_h).ok()?;
            let _ = l.SetWordWrapping(if lines == 0 { DWRITE_WORD_WRAPPING_NO_WRAP } else { DWRITE_WORD_WRAPPING_WRAP });
            if lines > 0 {
                let _ = l.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, line_h, line_h * 0.8);
            }
            let _ = l.SetTextAlignment(match align {
                Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            });
            if let Ok(sign) = self.dwrite.CreateEllipsisTrimmingSign(&format) {
                let trim = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
                let _ = l.SetTrimming(&trim, &sign);
            }
            if tracking != 0.0
                && let Ok(l1) = l.cast::<IDWriteTextLayout1>()
            {
                let _ = l1.SetCharacterSpacing(0.0, tracking * size, 0.0, DWRITE_TEXT_RANGE { startPosition: 0, length: wide.len() as u32 });
            }
            l
        };
        self.layouts.insert(key, (layout.clone(), self.frame));
        Some(layout)
    }

    /// Width and height of a single line of text.
    pub fn measure(&mut self, text: &str, size: f32, weight: u32) -> (f32, f32) {
        let Some(l) = self.layout(text, size, weight, 100_000.0, 0, Align::Left, 0.0) else { return (0.0, size) };
        let mut m = DWRITE_TEXT_METRICS::default();
        // SAFETY: writes into a local struct.
        let _ = unsafe { l.GetMetrics(&mut m) };
        (m.widthIncludingTrailingWhitespace, m.height)
    }

    /// Height of wrapped text.
    pub fn text_height(&mut self, text: &str, size: f32, weight: u32, width: f32, lines: u32) -> f32 {
        let Some(l) = self.layout(text, size, weight, width, lines, Align::Left, 0.0) else { return size };
        let mut m = DWRITE_TEXT_METRICS::default();
        // SAFETY: writes into a local struct.
        let _ = unsafe { l.GetMetrics(&mut m) };
        m.height
    }

    /// Draws text with its top-left at (x, y), within `width`.
    #[allow(clippy::too_many_arguments)]
    pub fn text(&mut self, s: &str, x: f32, y: f32, width: f32, size: f32, weight: u32, c: Color, align: Align, lines: u32, tracking: f32) {
        if s.is_empty() || c.3 <= 0.0 {
            return;
        }
        let Some(l) = self.layout(s, size, weight, width, lines, align, tracking) else { return };
        // SAFETY: inside BeginDraw/EndDraw.
        unsafe { self.dc.DrawTextLayout(v(x, y), &l, self.color(c), D2D1_DRAW_TEXT_OPTIONS_NONE) };
    }

    // ---------- Icons ----------

    fn icon_geometry(&mut self, name: &'static str, svg: &str, filled: bool) -> Option<ID2D1PathGeometry1> {
        if let Some(g) = self.icons.get(&(name, filled)) {
            return Some(g.clone());
        }
        // SAFETY: geometry built and closed here.
        let geom = unsafe {
            let geom = self.factory.CreatePathGeometry().ok()?;
            let sink = geom.Open().ok()?;
            sink.SetFillMode(D2D1_FILL_MODE_WINDING);
            let mut b = PathBuilder { sink, open: false, filled };
            walk_path(&icon_path_data(svg), &mut b);
            b.end(false);
            b.sink.Close().ok()?;
            geom
        };
        self.icons.insert((name, filled), geom.clone());
        Some(geom)
    }

    /// Draws a 24-unit icon into `r`: stroked (Lucide) or filled (brand marks).
    pub fn icon(&mut self, name: &'static str, svg: &str, r: Rect, c: Color, filled: bool, stroke: f32) {
        let Some(g) = self.icon_geometry(name, svg, filled) else { return };
        let s = r.w.min(r.h) / 24.0;
        let m = Matrix3x2 { M11: s, M12: 0.0, M21: 0.0, M22: s, M31: r.x + (r.w - 24.0 * s) / 2.0, M32: r.y + (r.h - 24.0 * s) / 2.0 };
        // SAFETY: inside BeginDraw/EndDraw; the transform is restored after.
        unsafe {
            self.dc.SetTransform(&m);
            if filled {
                self.dc.FillGeometry(&g, self.color(c), None);
                // An outline too (in the icon's 24-unit grid), for the shape's open lines.
                if stroke > 0.0 {
                    self.dc.DrawGeometry(&g, self.color(c), stroke, &self.round);
                }
            } else {
                self.dc.DrawGeometry(&g, self.color(c), stroke, &self.round);
            }
            self.dc.SetTransform(&Matrix3x2::identity());
        }
    }

    // ---------- Images ----------

    /// Takes images the worker finished and turns them into bitmaps. Returns true when any
    /// arrived (the frame should be drawn again).
    pub fn take_decoded(&mut self) -> bool {
        let mut any = false;
        while let Ok(d) = self.decoded.try_recv() {
            any = true;
            let slot = match d.pixels {
                Some((w, h, px)) => {
                    let props = D2D1_BITMAP_PROPERTIES1 {
                        pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                        dpiX: 96.0,
                        dpiY: 96.0,
                        bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                        colorContext: ManuallyDrop::new(None),
                    };
                    // SAFETY: `px` holds `h` rows of `w * 4` bytes.
                    match unsafe { self.dc.CreateBitmap(D2D_SIZE_U { width: w, height: h }, Some(px.as_ptr().cast()), w * 4, &props) } {
                        Ok(bmp) => {
                            self.image_bytes += u64::from(w) * u64::from(h) * 4;
                            Slot::Ready { bmp, w, h, ready_at: self.now, used: self.frame }
                        }
                        Err(_) => Slot::Failed,
                    }
                }
                None => Slot::Failed,
            };
            self.images.insert(d.key, slot);
        }
        if self.image_bytes > image_budget() {
            self.evict();
        }
        any
    }

    fn evict(&mut self) {
        let mut ready: Vec<(u64, ImageKey, u64)> = self
            .images
            .iter()
            .filter_map(|(k, s)| match s {
                Slot::Ready { w, h, used, .. } => Some((*used, k.clone(), u64::from(*w) * u64::from(*h) * 4)),
                _ => None,
            })
            .collect();
        ready.sort_by_key(|(used, ..)| *used);
        for (used, key, bytes) in ready {
            if self.image_bytes <= image_budget() * 3 / 4 || used + 2 >= self.frame {
                break;
            }
            self.images.remove(&key);
            self.image_bytes -= bytes;
        }
    }

    /// Draws an image into `r` (requesting it when not decoded yet). Returns its fade-in
    /// progress (0 while loading, 1 once shown for 250 ms) or None when it cannot be loaded.
    pub fn image(&mut self, path: &Path, r: Rect, fit: Fit, radius: f32, opacity: f32) -> Option<f32> {
        self.image_sized(path, r, (r.w, r.h), fit, radius, opacity)
    }

    /// Like `image`, decoded at `base` size whatever size it is drawn at, so art that zooms
    /// (a focused tile, the hero settling) is decoded once.
    #[allow(clippy::too_many_arguments)]
    pub fn image_sized(&mut self, path: &Path, r: Rect, base: (f32, f32), fit: Fit, radius: f32, opacity: f32) -> Option<f32> {
        if r.w < 1.0 || r.h < 1.0 || base.0 < 1.0 || base.1 < 1.0 {
            return Some(0.0);
        }
        let cover = matches!(fit, Fit::Cover | Fit::CoverAt(_));
        let key = ImageKey { path: path.to_path_buf(), w: base.0.ceil() as u32, h: base.1.ceil() as u32, cover };
        // Close sizes share one decode (focus scaling changes the size by a few percent).
        let key = ImageKey { w: key.w.div_ceil(16) * 16, h: key.h.div_ceil(16) * 16, ..key };
        let frame = self.frame;
        let now = self.now;
        match self.images.get_mut(&key) {
            None => {
                self.images.insert(key.clone(), Slot::Loading);
                let _ = self.requests.send(key);
                Some(0.0)
            }
            Some(Slot::Loading) => Some(0.0),
            Some(Slot::Failed) => None,
            Some(Slot::Ready { bmp, w, h, ready_at, used }) => {
                *used = frame;
                let fade = (((now - *ready_at) / 250.0) as f32).clamp(0.0, 1.0);
                let (bw, bh) = (*w as f32, *h as f32);
                let bmp = bmp.clone();
                // Source rectangle for cover, or destination for contain.
                let (src, dst) = match fit {
                    Fit::Cover | Fit::CoverAt(_) => {
                        let focal = if let Fit::CoverAt(f) = fit { f } else { 0.5 };
                        let s = (r.w / bw).max(r.h / bh);
                        let (sw, sh) = (r.w / s, r.h / s);
                        (Rect::new((bw - sw) / 2.0, (bh - sh) * focal, sw, sh), r)
                    }
                    Fit::Contain | Fit::ContainLeftBottom => {
                        let s = (r.w / bw).min(r.h / bh);
                        let (dw, dh) = (bw * s, bh * s);
                        let at = if fit == Fit::Contain { Rect::new(r.x + (r.w - dw) / 2.0, r.y + (r.h - dh) / 2.0, dw, dh) } else { Rect::new(r.x, r.bottom() - dh, dw, dh) };
                        (Rect::new(0.0, 0.0, bw, bh), at)
                    }
                };
                let alpha = opacity * (0.0 + fade);
                // SAFETY: inside BeginDraw/EndDraw.
                unsafe {
                    if radius > 0.0 {
                        let props = D2D1_BITMAP_BRUSH_PROPERTIES1 {
                            extendModeX: D2D1_EXTEND_MODE_CLAMP,
                            extendModeY: D2D1_EXTEND_MODE_CLAMP,
                            interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR,
                        };
                        if let Ok(brush) = self.dc.CreateBitmapBrush(&bmp, Some(&props), None) {
                            let s = dst.w / src.w;
                            brush.SetTransform(&Matrix3x2 { M11: s, M12: 0.0, M21: 0.0, M22: dst.h / src.h, M31: dst.x - src.x * s, M32: dst.y - src.y * (dst.h / src.h) });
                            brush.SetOpacity(alpha);
                            self.dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: dst.d2d(), radiusX: radius, radiusY: radius }, &brush);
                        }
                    } else {
                        // Cubic when shrinking (icons decoded at their magnified size stay crisp).
                        let mode = if dst.w < src.w * 0.98 { D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC } else { D2D1_INTERPOLATION_MODE_LINEAR };
                        self.dc.DrawBitmap(&bmp, Some(&dst.d2d()), alpha, mode, Some(&src.d2d()), None);
                    }
                }
                Some(fade)
            }
        }
    }

    /// Gives memory back while nothing is shown for a while: decoded pictures and text layouts
    /// go, Direct2D drops its caches and the driver trims (IDXGIDevice3::Trim). Everything is
    /// rebuilt on the next frame.
    pub fn release(&mut self) {
        self.images.clear();
        self.image_bytes = 0;
        self.layouts.clear();
        // SAFETY: plain calls on our own devices, outside BeginDraw/EndDraw.
        unsafe {
            self.device.ClearResources(0);
            self.d3d_context.ClearState();
            self.d3d_context.Flush();
            self.dxgi.Trim();
        }
    }

    /// Gives the glass's graphics memory back while the docks are away: the effects and
    /// Direct2D's caches go and the driver trims. Icons stay (they would blink coming back).
    pub fn release_glass(&mut self) {
        self.fx = None;
        // SAFETY: plain calls on our own devices, outside BeginDraw/EndDraw.
        unsafe {
            self.device.ClearResources(0);
            self.d3d_context.ClearState();
            self.d3d_context.Flush();
            self.dxgi.Trim();
        }
    }

    /// Forgets images that could not be loaded, so files written since are tried again.
    pub fn retry_failed(&mut self) {
        self.images.retain(|_, s| !matches!(s, Slot::Failed));
    }

    /// Whether an image finished loading in the last 250 ms (so frames should keep coming).
    pub fn fading(&self) -> bool {
        self.images.values().any(|s| matches!(s, Slot::Ready { ready_at, .. } if self.now - ready_at < 260.0))
    }
}

/// Loads Figtree (a WOFF2 variable font) into a DirectWrite font collection.
fn load_font(dwrite: &IDWriteFactory5, woff2: &[u8]) -> Result<IDWriteFontCollection> {
    // SAFETY: DirectWrite unpacks the WOFF2 bytes into a stream we copy out of; the in-memory
    // loader copies the data (no owner object), so nothing borrowed outlives this call.
    unsafe {
        let stream = dwrite.UnpackFontFile(DWRITE_CONTAINER_TYPE_WOFF2, woff2.as_ptr().cast(), woff2.len() as u32)?;
        let size = stream.GetFileSize()?;
        let mut ptr: *mut std::ffi::c_void = std::ptr::null_mut();
        let mut ctx: *mut std::ffi::c_void = std::ptr::null_mut();
        stream.ReadFileFragment(&mut ptr, 0, size, &mut ctx)?;
        let bytes = std::slice::from_raw_parts(ptr as *const u8, size as usize).to_vec();
        stream.ReleaseFileFragment(ctx);
        let loader = dwrite.CreateInMemoryFontFileLoader()?;
        dwrite.RegisterFontFileLoader(&loader)?;
        let file = loader.CreateInMemoryFontFileReference(dwrite, bytes.as_ptr().cast(), bytes.len() as u32, None)?;
        let builder = dwrite.CreateFontSetBuilder()?;
        builder.AddFontFile(&file)?;
        let set = builder.CreateFontSet()?;
        dwrite.CreateFontCollectionFromFontSet(&set)?.cast()
    }
}
