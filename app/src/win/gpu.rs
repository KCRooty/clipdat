//! Captura de pantalla y paso a NV12, todo dentro de la gráfica: ningún fotograma pasa por la RAM.
use std::mem::ManuallyDrop;
use windows::core::{Interface, Result, BOOL};
use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{HMODULE, LPARAM, RECT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;

pub struct Gpu {
    pub dev: ID3D11Device,
    pub ctx: ID3D11DeviceContext,
}

impl Gpu {
    pub fn new() -> Result<Gpu> {
        let (mut dev, mut ctx) = (None, None);
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut dev),
                None,
                Some(&mut ctx),
            )?;
        }
        let (dev, ctx) = (dev.unwrap(), ctx.unwrap());
        // el codificador usa el mismo dispositivo desde sus propios hilos
        unsafe {
            let _ = ctx.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
        }
        Ok(Gpu { dev, ctx })
    }

    fn texture(&self, w: u32, h: u32, format: DXGI_FORMAT, bind: D3D11_BIND_FLAG) -> Result<ID3D11Texture2D> {
        let d = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: bind.0 as u32,
            ..Default::default()
        };
        let mut t = None;
        unsafe { self.dev.CreateTexture2D(&d, None, Some(&mut t))? };
        Ok(t.unwrap())
    }
}

/// De dónde salen los fotogramas. `poll` deja el último en `texture` y devuelve su hora, o None si no hay uno nuevo.
pub enum Source {
    Screen(Screen),
    Pattern(Pattern),
}

impl Source {
    pub fn poll(&mut self, gpu: &Gpu) -> Result<Option<i64>> {
        match self {
            Source::Screen(s) => s.poll(gpu),
            Source::Pattern(p) => p.poll(gpu),
        }
    }

    pub fn texture(&self) -> &ID3D11Texture2D {
        match self {
            Source::Screen(s) => &s.last,
            Source::Pattern(p) => &p.tex,
        }
    }

    /// El monitor elegido ya no es el que se está capturando (se ha apagado, enchufado otro...).
    pub fn moved(&self, monitor: u32) -> bool {
        match self {
            Source::Screen(s) => pick(monitor) != Some(s.monitor),
            Source::Pattern(_) => false,
        }
    }

    pub fn size(&self) -> (u32, u32) {
        match self {
            Source::Screen(s) => (s.size.Width as u32, s.size.Height as u32),
            Source::Pattern(_) => (1920, 1080),
        }
    }
}

pub struct Screen {
    monitor: HMONITOR,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    device: IDirect3DDevice,
    size: SizeInt32,
    last: ID3D11Texture2D,
}

unsafe extern "system" fn each_monitor(m: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> BOOL {
    (*(out.0 as *mut Vec<HMONITOR>)).push(m);
    true.into()
}

pub fn monitors() -> Vec<HMONITOR> {
    let mut v: Vec<HMONITOR> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(each_monitor), LPARAM(&mut v as *mut _ as isize));
    }
    // la principal, primero
    v.sort_by_key(|m| {
        let mut i = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        unsafe {
            let _ = GetMonitorInfoW(*m, &mut i);
        }
        i.dwFlags & 1 == 0
    });
    v
}

fn pick(n: u32) -> Option<HMONITOR> {
    let all = monitors();
    all.get(n as usize).or(all.first()).copied()
}

impl Screen {
    pub fn new(gpu: &Gpu, monitor: u32, cursor: bool) -> Result<Screen> {
        let m = pick(monitor).ok_or(windows::core::Error::from_hresult(DXGI_NOT_FOUND))?;
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        let item: GraphicsCaptureItem = unsafe { interop.CreateForMonitor(m)? };
        let size = item.Size()?;
        let device: IDirect3DDevice = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&gpu.dev.cast::<IDXGIDevice>()?)?.cast()? };
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&device, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, size)?;
        let session = pool.CreateCaptureSession(&item)?;
        session.SetIsCursorCaptureEnabled(cursor)?;
        let _ = session.SetIsBorderRequired(false); // el marco amarillo; en Windows 10 no se puede quitar
        session.StartCapture()?;
        let last = Screen::keep(gpu, size)?;
        Ok(Screen { monitor: m, pool, session, device, size, last })
    }

    fn keep(gpu: &Gpu, s: SizeInt32) -> Result<ID3D11Texture2D> {
        gpu.texture(s.Width as u32, s.Height as u32, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE)
    }

    fn poll(&mut self, gpu: &Gpu) -> Result<Option<i64>> {
        let mut newest = None;
        while let Ok(f) = self.pool.TryGetNextFrame() {
            newest = Some(f);
        }
        let Some(f) = newest else { return Ok(None) };
        let size = f.ContentSize()?;
        if size != self.size {
            // cambio de resolución: el siguiente fotograma ya llega con el tamaño nuevo
            self.size = size;
            self.last = Screen::keep(gpu, size)?;
            self.pool.Recreate(&self.device, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, size)?;
            return Ok(None);
        }
        let t: ID3D11Texture2D = unsafe { f.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()? };
        unsafe { gpu.ctx.CopyResource(&self.last, &t) };
        Ok(Some(f.SystemRelativeTime()?.Duration))
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

/// Imagen de prueba que cambia en cada fotograma: comprueba todo lo que va detrás de la captura, también con el PC bloqueado.
pub struct Pattern {
    tex: ID3D11Texture2D,
    view: ID3D11RenderTargetView,
    n: u32,
}

impl Pattern {
    pub fn new(gpu: &Gpu) -> Result<Pattern> {
        let tex = gpu.texture(1920, 1080, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE)?;
        let mut view = None;
        unsafe { gpu.dev.CreateRenderTargetView(&tex, None, Some(&mut view))? };
        Ok(Pattern { tex, view: view.unwrap(), n: 0 })
    }

    fn poll(&mut self, gpu: &Gpu) -> Result<Option<i64>> {
        let c: ID3D11DeviceContext1 = gpu.ctx.cast()?;
        let x = (self.n * 16 % 1920) as i32;
        let r = [RECT { left: x, top: 200, right: (x + 200).min(1920), bottom: 880 }];
        unsafe {
            c.ClearRenderTargetView(&self.view, &[0.0, 0.0, 0.5, 1.0]);
            // detalle que cambia sin parar, para que el vídeo pese como el de un juego movido
            let mut seed = self.n.wrapping_mul(2_654_435_761) | 1;
            for k in 0..6 {
                let many: Vec<RECT> = (0..300)
                    .map(|_| {
                        seed ^= seed << 13;
                        seed ^= seed >> 17;
                        seed ^= seed << 5;
                        let (x, y) = ((seed % 1900) as i32, 900 + (seed / 1900 % 160) as i32);
                        RECT { left: x, top: y, right: x + 20, bottom: y + 20 }
                    })
                    .collect();
                c.ClearView(&self.view, &[k as f32 / 6.0, 1.0 - k as f32 / 6.0, (k % 3) as f32 / 3.0, 1.0], Some(&many));
            }
            c.ClearView(&self.view, &[1.0, 0.0, 0.0, 1.0], Some(&r));
        }
        self.n += 1;
        Ok(Some(super::now()))
    }
}

/// Escala y pasa de BGRA a NV12 (BT.709) con el bloque de vídeo de la gráfica.
pub struct Converter {
    vdev: ID3D11VideoDevice,
    vctx: ID3D11VideoContext,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    out: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
    next: usize,
    pub from: (u32, u32),
}

/// Más de las que el codificador puede tener a la vez en marcha.
const POOL: usize = 8;

impl Converter {
    pub fn new(gpu: &Gpu, from: (u32, u32), to: (u32, u32), fps: u32) -> Result<Converter> {
        unsafe {
            let vdev: ID3D11VideoDevice = gpu.dev.cast()?;
            let vctx: ID3D11VideoContext = gpu.ctx.cast()?;
            let rate = DXGI_RATIONAL { Numerator: fps, Denominator: 1 };
            let enumerator = vdev.CreateVideoProcessorEnumerator(&D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: rate,
                InputWidth: from.0,
                InputHeight: from.1,
                OutputFrameRate: rate,
                OutputWidth: to.0,
                OutputHeight: to.1,
                Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
            })?;
            let processor = vdev.CreateVideoProcessor(&enumerator, 0)?;
            // si cambia la resolución a media partida, se encaja con bandas negras en vez de deformar
            let k = (to.0 as f64 / from.0 as f64).min(to.1 as f64 / from.1 as f64);
            let (w, h) = ((from.0 as f64 * k).round() as i32, (from.1 as f64 * k).round() as i32);
            let (x, y) = ((to.0 as i32 - w) / 2, (to.1 as i32 - h) / 2);
            if x > 1 || y > 1 {
                vctx.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&RECT { left: x, top: y, right: x + w, bottom: y + h }));
            }
            vctx.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            // bits: 1 = RGB de 16-235, 2 = matriz BT.709, 4-5 = rango (1 = 16-235)
            vctx.VideoProcessorSetStreamColorSpace(&processor, 0, &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0 });
            vctx.VideoProcessorSetOutputColorSpace(&processor, &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 1 << 2 | 1 << 4 });
            let mut out = Vec::new();
            for _ in 0..POOL {
                let t = gpu.texture(to.0, to.1, DXGI_FORMAT_NV12, D3D11_BIND_RENDER_TARGET | D3D11_BIND_VIDEO_ENCODER)?;
                let d = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC { ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D, ..Default::default() };
                let mut v = None;
                vdev.CreateVideoProcessorOutputView(&t, &enumerator, &d, Some(&mut v))?;
                out.push((t, v.unwrap()));
            }
            Ok(Converter { vdev, vctx, enumerator, processor, out, next: 0, from })
        }
    }

    pub fn convert(&mut self, src: &ID3D11Texture2D) -> Result<ID3D11Texture2D> {
        self.next = (self.next + 1) % POOL;
        let (tex, view) = &self.out[self.next];
        unsafe {
            let d = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC { ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D, ..Default::default() };
            let mut input = None;
            self.vdev.CreateVideoProcessorInputView(src, &self.enumerator, &d, Some(&mut input))?;
            let mut s = D3D11_VIDEO_PROCESSOR_STREAM { Enable: true.into(), pInputSurface: ManuallyDrop::new(input), ..Default::default() };
            let r = self.vctx.VideoProcessorBlt(&self.processor, view, 0, std::slice::from_ref(&s));
            ManuallyDrop::drop(&mut s.pInputSurface);
            r?;
        }
        Ok(tex.clone())
    }
}

const DXGI_NOT_FOUND: windows::core::HRESULT = windows::Win32::Graphics::Dxgi::DXGI_ERROR_NOT_FOUND;
