//! Vista previa del editor: Windows descomprime con la gráfica y pone el sonido; aquí solo se recogen los fotogramas.
use super::gpu::Gpu;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use windows::core::{implement, IUnknown, Interface, Result, BSTR, HSTRING};
use windows::Win32::Foundation::{RECT, S_OK};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};

#[implement(IMFMediaEngineNotify)]
struct Notify {
    failed: Arc<AtomicBool>,
    wake: Box<dyn Fn() + Send + Sync>,
}

impl IMFMediaEngineNotify_Impl for Notify_Impl {
    fn EventNotify(&self, event: u32, _: usize, _: u32) -> Result<()> {
        if event == MF_MEDIA_ENGINE_EVENT_ERROR.0 as u32 {
            self.failed.store(true, Relaxed);
        }
        (self.wake)();
        Ok(())
    }
}

struct Target {
    w: u32,
    h: u32,
    draw: ID3D11Texture2D,
    read: ID3D11Texture2D,
}

pub struct Player {
    engine: IMFMediaEngineEx,
    file: IMFByteStream,
    gpu: Gpu,
    failed: Arc<AtomicBool>,
    target: Option<Target>,
}

/// Lado mayor de la vista previa: a más, solo se gasta en copiar píxeles que no se ven.
const LONGEST: f32 = 1280.0;

impl Player {
    /// `wake` se llama desde otro hilo cuando hay algo nuevo que pintar.
    pub fn open(p: &Path, wake: impl Fn() + Send + Sync + 'static) -> Result<Player> {
        unsafe {
            let gpu = Gpu::new()?;
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.unwrap();
            manager.ResetDevice(&gpu.dev, token)?;
            let failed = Arc::new(AtomicBool::new(false));
            let notify: IMFMediaEngineNotify = Notify { failed: failed.clone(), wake: Box::new(wake) }.into();
            let mut a = None;
            MFCreateAttributes(&mut a, 4)?;
            let a = a.unwrap();
            a.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &notify)?;
            a.SetUnknown(&MF_MEDIA_ENGINE_DXGI_MANAGER, &manager)?;
            a.SetUINT32(&MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32)?;
            a.SetUINT32(&MF_MEDIA_ENGINE_SYNCHRONOUS_CLOSE, 1)?;
            let factory: IMFMediaEngineClassFactory = CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None::<&IUnknown>, CLSCTX_INPROC_SERVER)?;
            let engine: IMFMediaEngineEx = factory.CreateInstance(0, &a)?.cast()?;
            let file = MFCreateFile(MF_ACCESSMODE_READ, MF_OPENMODE_FAIL_IF_NOT_EXIST, MF_FILEFLAGS_NONE, &HSTRING::from(p.as_os_str()))?;
            let player = Player { engine, file, gpu, failed, target: None };
            player.engine.SetSourceFromByteStream(&player.file, &BSTR::from("clip.mp4"))?;
            Ok(player)
        }
    }

    /// Windows no sabe reproducirlo (en H.265 suele faltar su extensión de vídeo).
    pub fn failed(&self) -> bool {
        self.failed.load(Relaxed)
    }

    pub fn play(&self, on: bool) {
        let _ = unsafe { if on { self.engine.Play() } else { self.engine.Pause() } };
    }

    pub fn playing(&self) -> bool {
        unsafe { !self.engine.IsPaused().as_bool() && !self.engine.IsEnded().as_bool() }
    }

    pub fn ended(&self) -> bool {
        unsafe { self.engine.IsEnded().as_bool() }
    }

    pub fn time(&self) -> f64 {
        unsafe { self.engine.GetCurrentTime() }
    }

    /// false: aún está con el salto anterior o abriendo el archivo; hay que volver a pedirlo.
    pub fn seek(&self, t: f64) -> bool {
        unsafe { self.engine.GetReadyState() >= MF_MEDIA_ENGINE_READY_HAVE_METADATA.0 as u16 && !self.engine.IsSeeking().as_bool() && self.engine.SetCurrentTime(t).is_ok() }
    }

    fn target(&mut self) -> Result<Option<&Target>> {
        let (mut w, mut h) = (0, 0);
        unsafe { self.engine.GetNativeVideoSize(Some(&mut w), Some(&mut h))? };
        if w == 0 || h == 0 {
            return Ok(None);
        }
        let k = (LONGEST / w.max(h) as f32).min(1.0);
        let (w, h) = (((w as f32 * k) as u32).max(1), ((h as f32 * k) as u32).max(1));
        if self.target.as_ref().is_none_or(|t| (t.w, t.h) != (w, h)) {
            let mut d = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                ..Default::default()
            };
            let (mut draw, mut read) = (None, None);
            unsafe {
                self.gpu.dev.CreateTexture2D(&d, None, Some(&mut draw))?;
                (d.Usage, d.BindFlags, d.CPUAccessFlags) = (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32);
                self.gpu.dev.CreateTexture2D(&d, None, Some(&mut read))?;
            }
            self.target = Some(Target { w, h, draw: draw.unwrap(), read: read.unwrap() });
        }
        Ok(self.target.as_ref())
    }

    /// El fotograma que toca ahora, en RGBA. None si no ha cambiado.
    pub fn frame(&mut self) -> Option<(usize, usize, Vec<u8>)> {
        unsafe {
            // S_FALSE = nada nuevo; la función de la biblioteca no lo distingue de S_OK
            let mut pts = 0i64;
            if (Interface::vtable(&self.engine).base__.OnVideoStreamTick)(self.engine.as_raw(), &mut pts) != S_OK {
                return None;
            }
            let (engine, ctx) = (self.engine.clone(), self.gpu.ctx.clone());
            let t = self.target().ok()??;
            let all = RECT { left: 0, top: 0, right: t.w as i32, bottom: t.h as i32 };
            engine.TransferVideoFrame(&t.draw, None, &all, None).ok()?;
            ctx.CopyResource(&t.read, &t.draw);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            ctx.Map(&t.read, 0, D3D11_MAP_READ, 0, Some(&mut m)).ok()?;
            let row = t.w as usize * 4;
            let mut px = Vec::with_capacity(row * t.h as usize);
            for y in 0..t.h as usize {
                px.extend_from_slice(std::slice::from_raw_parts((m.pData as *const u8).add(y * m.RowPitch as usize), row));
            }
            ctx.Unmap(&t.read, 0);
            for c in px.chunks_exact_mut(4) {
                c.swap(0, 2);
                c[3] = 255;
            }
            Some((t.w as usize, t.h as usize, px))
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        // suelta el archivo ya: puede que se vaya a sustituir
        unsafe {
            let _ = self.engine.Shutdown();
            let _ = self.file.Close();
        }
    }
}
