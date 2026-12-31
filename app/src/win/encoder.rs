//! Codificadores de Windows (Media Foundation): vídeo por el chip de la gráfica (NVIDIA, AMD o Intel) y sonido en AAC.
use clipdat_core::mp4::{headers, VideoCodec};
use clipdat_core::{Packet, SECOND};
use std::mem::ManuallyDrop;
use windows::core::{Interface, Result};
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Variant::VARIANT;

/// Cada cuánto se puede empezar un clip.
const KEY_EVERY: i64 = 2 * SECOND;

fn pair(a: u32, b: u32) -> u64 {
    (a as u64) << 32 | b as u64
}

pub struct Video {
    mft: IMFTransform,
    events: IMFMediaEventGenerator,
    api: Option<ICodecAPI>,
    _manager: IMFDXGIDeviceManager,
    codec: VideoCodec,
    need: u32,
    last_key: i64,
    pub name: String,
    /// SPS/PPS(/VPS), en cuanto se conocen
    pub headers: Vec<u8>,
    pub dropped: u64,
}

pub struct VideoParams {
    pub codec: VideoCodec,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate: u32,
}

impl Video {
    pub fn new(gpu: &super::gpu::Gpu, p: &VideoParams) -> Result<Video> {
        unsafe {
            let mut token = 0;
            let mut manager = None;
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.unwrap();
            manager.ResetDevice(&gpu.dev, token)?;

            let input = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_NV12 };
            let output = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: subtype(p.codec) };
            let (mut list, mut n) = (std::ptr::null_mut(), 0);
            MFTEnumEx(MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER, Some(&input), Some(&output), &mut list, &mut n)?;
            let found: Vec<Option<IMFActivate>> = (0..n as usize).map(|i| list.add(i).read()).collect();
            CoTaskMemFree(Some(list as _));
            // con dos gráficas, solo sirve el codificador de la que captura: los demás fallan al configurarse
            let mut why = windows::core::Error::new(E_FAIL, "no hay codificador de vídeo por hardware");
            for a in found.into_iter().flatten() {
                match Video::open(&a, &manager, p) {
                    Ok(v) => return Ok(v),
                    Err(e) => why = e,
                }
            }
            Err(why)
        }
    }

    unsafe fn open(a: &IMFActivate, manager: &IMFDXGIDeviceManager, p: &VideoParams) -> Result<Video> {
        let mft: IMFTransform = a.ActivateObject()?;
        let mut name = [0u16; 128];
        let mut len = 0;
        let _ = a.GetString(&MFT_FRIENDLY_NAME_Attribute, &mut name, Some(&mut len));
        mft.GetAttributes()?.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
        mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;

        let common = |sub| -> Result<IMFMediaType> {
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, &sub)?;
            t.SetUINT64(&MF_MT_FRAME_SIZE, pair(p.width, p.height))?;
            t.SetUINT64(&MF_MT_FRAME_RATE, pair(p.fps, 1))?;
            t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
            t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
            t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
            t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
            t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
            Ok(t)
        };
        let api: Option<ICodecAPI> = mft.cast().ok();
        if let Some(api) = &api {
            // lo que un fabricante no admita se queda con su valor de fábrica
            let set = |k, v: u32| {
                let _ = api.SetValue(k, &VARIANT::from(v));
            };
            set(&CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_PeakConstrainedVBR.0 as u32);
            set(&CODECAPI_AVEncCommonMeanBitRate, p.bitrate);
            set(&CODECAPI_AVEncCommonMaxBitRate, p.bitrate + p.bitrate / 2);
            set(&CODECAPI_AVEncMPVGOPSize, p.fps); // uno por segundo: es donde el editor puede empezar un corte
            set(&CODECAPI_AVEncMPVDefaultBPictureCount, 0);
        }
        let out = common(subtype(p.codec))?;
        out.SetUINT32(&MF_MT_AVG_BITRATE, p.bitrate)?;
        if p.codec == VideoCodec::H264 {
            out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
        }
        mft.SetOutputType(0, &out, 0)?;
        mft.SetInputType(0, &common(MFVideoFormat_NV12)?, 0)?;
        mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
        Ok(Video {
            events: mft.cast()?,
            api,
            mft,
            _manager: manager.clone(),
            codec: p.codec,
            need: 0,
            last_key: i64::MIN / 2,
            name: String::from_utf16_lossy(&name[..len as usize]),
            headers: Vec::new(),
            dropped: 0,
        })
    }

    /// Recoge lo que haya listo. No espera.
    pub fn poll(&mut self, mut each: impl FnMut(Packet)) -> Result<()> {
        loop {
            let e = match unsafe { self.events.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                Ok(e) => e,
                Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => return Ok(()),
                Err(e) => return Err(e),
            };
            let kind = unsafe { e.GetType()? };
            if kind == METransformNeedInput.0 as u32 {
                self.need += 1;
            } else if kind == METransformHaveOutput.0 as u32 {
                if let Some(p) = self.take()? {
                    each(p);
                }
            } else if kind == MEError.0 as u32 {
                unsafe { e.GetStatus()?.ok()? };
            }
        }
    }

    pub fn force_key(&mut self) {
        self.last_key = i64::MIN / 2;
    }

    pub fn ready(&self) -> bool {
        self.need > 0
    }

    pub fn send(&mut self, tex: &ID3D11Texture2D, pts: i64, dur: i64) -> Result<()> {
        if self.need == 0 {
            self.dropped += 1; // la gráfica no da abasto: mejor perder un fotograma que frenar el juego
            return Ok(());
        }
        unsafe {
            // por tiempo y no por número de fotogramas: con la pantalla quieta llegan muy pocos
            if pts - self.last_key >= KEY_EVERY {
                if let Some(a) = &self.api {
                    let _ = a.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &VARIANT::from(1u32));
                }
                self.last_key = pts;
            }
            let b = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, tex, 0, false)?;
            b.SetCurrentLength(b.cast::<IMF2DBuffer>()?.GetContiguousLength()?)?;
            let s = MFCreateSample()?;
            s.AddBuffer(&b)?;
            s.SetSampleTime(pts)?;
            s.SetSampleDuration(dur)?;
            self.mft.ProcessInput(0, &s, 0)?;
        }
        self.need -= 1;
        Ok(())
    }

    fn take(&mut self) -> Result<Option<Packet>> {
        let mut o = [MFT_OUTPUT_DATA_BUFFER::default()];
        let mut status = 0;
        let r = unsafe { self.mft.ProcessOutput(0, &mut o, &mut status) };
        let s = ManuallyDrop::into_inner(std::mem::take(&mut o[0].pSample));
        drop(ManuallyDrop::into_inner(std::mem::take(&mut o[0].pEvents)));
        if let Err(e) = r {
            if e.code() == MF_E_TRANSFORM_STREAM_CHANGE {
                unsafe { self.mft.SetOutputType(0, &self.mft.GetOutputAvailableType(0, 0)?, 0)? };
                return Ok(None);
            }
            return Err(e);
        }
        let Some(s) = s else { return Ok(None) };
        let data = bytes(&s)?;
        let key = unsafe { s.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) } != 0;
        if key && self.headers.is_empty() {
            self.headers = headers(self.codec, &data);
            if self.headers.is_empty() {
                // algunos no las repiten en el vídeo y las dan aparte
                unsafe {
                    let t = self.mft.GetOutputCurrentType(0)?;
                    let mut b = vec![0u8; t.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER)? as usize];
                    t.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut b, None)?;
                    self.headers = headers(self.codec, &b);
                }
            }
        }
        Ok(Some(Packet { data: data.into(), pts: unsafe { s.GetSampleTime()? }, key }))
    }
}

impl Drop for Video {
    fn drop(&mut self) {
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            if let Ok(s) = self.mft.cast::<IMFShutdown>() {
                let _ = s.Shutdown();
            }
        }
    }
}

fn subtype(c: VideoCodec) -> windows::core::GUID {
    match c {
        VideoCodec::H264 => MFVideoFormat_H264,
        VideoCodec::Hevc => MFVideoFormat_HEVC,
    }
}

fn bytes(s: &IMFSample) -> Result<Vec<u8>> {
    unsafe {
        let b = s.ConvertToContiguousBuffer()?;
        let (mut p, mut n) = (std::ptr::null_mut(), 0);
        b.Lock(&mut p, None, Some(&mut n))?;
        let v = std::slice::from_raw_parts(p, n as usize).to_vec();
        b.Unlock()?;
        Ok(v)
    }
}

pub const RATE: u32 = 48_000;
/// AAC-LC, 48 kHz, estéreo
pub const ASC: [u8; 2] = [0x11, 0x90];

pub struct Aac {
    mft: IMFTransform,
}

impl Aac {
    pub fn new(kbps: u32) -> Result<Aac> {
        unsafe {
            let mft: IMFTransform = CoCreateInstance(&AACMFTEncoder, None, CLSCTX_INPROC_SERVER)?;
            let common = |sub| -> Result<IMFMediaType> {
                let t = MFCreateMediaType()?;
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                t.SetGUID(&MF_MT_SUBTYPE, &sub)?;
                t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE)?;
                t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
                t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
                Ok(t)
            };
            let i = common(MFAudioFormat_PCM)?;
            i.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
            i.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, RATE * 4)?;
            let o = common(MFAudioFormat_AAC)?;
            o.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, kbps * 1000 / 8)?;
            mft.SetInputType(0, &i, 0)?;
            mft.SetOutputType(0, &o, 0)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            Ok(Aac { mft })
        }
    }

    /// Un bloque de 1024 muestras estéreo.
    pub fn encode(&mut self, pcm: &[i16], pts: i64, mut each: impl FnMut(Packet)) -> Result<()> {
        unsafe {
            let n = size_of_val(pcm);
            let b = MFCreateMemoryBuffer(n as u32)?;
            let mut p = std::ptr::null_mut();
            b.Lock(&mut p, None, None)?;
            std::ptr::copy_nonoverlapping(pcm.as_ptr() as *const u8, p, n);
            b.Unlock()?;
            b.SetCurrentLength(n as u32)?;
            let s = MFCreateSample()?;
            s.AddBuffer(&b)?;
            s.SetSampleTime(pts)?;
            s.SetSampleDuration(pcm.len() as i64 / 2 * SECOND / RATE as i64)?;
            self.mft.ProcessInput(0, &s, 0)?;
            loop {
                let out = MFCreateSample()?;
                out.AddBuffer(&MFCreateMemoryBuffer(8192)?)?;
                let mut o = [MFT_OUTPUT_DATA_BUFFER { pSample: ManuallyDrop::new(Some(out)), ..Default::default() }];
                let mut status = 0;
                let r = self.mft.ProcessOutput(0, &mut o, &mut status);
                let s = ManuallyDrop::into_inner(std::mem::take(&mut o[0].pSample));
                match r {
                    Ok(()) => {
                        let s = s.unwrap();
                        each(Packet { data: bytes(&s)?.into(), pts: s.GetSampleTime()?, key: true });
                    }
                    Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                    Err(e) => return Err(e),
                }
            }
        }
    }
}
