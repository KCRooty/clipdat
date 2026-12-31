//! Sonido del PC y del micro (WASAPI), puestos en la misma línea de tiempo que el vídeo.
use super::encoder::{Aac, RATE};
use super::{now, Shared};
use clipdat_core::config::Audio as Settings;
use clipdat_core::SECOND;
use std::collections::VecDeque;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;
use windows::core::Result;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED};

const BLOCK: usize = 1024;
/// Margen para que lleguen los datos antes de mezclar.
const LATENCY: i64 = SECOND / 12;
/// A partir de aquí un desfase es un hueco de verdad y no temblor del reloj.
const TOLERANCE: i64 = RATE as i64 * 3 / 100;

/// Muestras de una fuente, numeradas desde el arranque. Los huecos se rellenan con silencio.
#[derive(Default)]
struct Line {
    start: i64,
    data: VecDeque<[f32; 2]>,
}

impl Line {
    fn push(&mut self, at: i64, s: impl ExactSizeIterator<Item = [f32; 2]>) {
        let end = self.start + self.data.len() as i64;
        let mut skip = 0;
        if at > end + TOLERANCE {
            self.data.extend(std::iter::repeat_n([0.0; 2], (at - end) as usize));
        } else if at < end - TOLERANCE {
            skip = (end - at) as usize;
        }
        self.data.extend(s.skip(skip));
    }

    /// Suma el bloque que empieza en `at`. Devuelve el pico.
    fn mix(&mut self, at: i64, out: &mut [[f32; 2]], gain: f32) -> f32 {
        let mut peak = 0f32;
        while self.start < at && self.data.pop_front().is_some() {
            self.start += 1;
        }
        for (i, o) in out.iter_mut().enumerate() {
            if self.start == at + i as i64 {
                if let Some(s) = self.data.pop_front() {
                    self.start += 1;
                    o[0] += s[0] * gain;
                    o[1] += s[1] * gain;
                    peak = peak.max((s[0] * gain).abs()).max((s[1] * gain).abs());
                }
            }
        }
        if self.data.is_empty() {
            self.start = self.start.max(at + out.len() as i64);
        }
        peak
    }
}

struct Device {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    id: String,
}

struct Input {
    loopback: bool,
    /// 0 PC, 1 micro
    which: usize,
    mono: bool,
    device: Option<Device>,
    retry: i64,
    line: Line,
}

impl Input {
    unsafe fn default_device(&self) -> Result<(IMMDevice, String)> {
        let e: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let d = e.GetDefaultAudioEndpoint(if self.loopback { eRender } else { eCapture }, eConsole)?;
        let id = d.GetId()?;
        let s = id.to_string().unwrap_or_default();
        windows::Win32::System::Com::CoTaskMemFree(Some(id.0 as _));
        Ok((d, s))
    }

    fn open(&self) -> Result<Device> {
        unsafe {
            let (d, id) = self.default_device()?;
            let client: IAudioClient = d.Activate(CLSCTX_ALL, None)?;
            let f = WAVEFORMATEX { wFormatTag: 3, nChannels: 2, nSamplesPerSec: RATE, nAvgBytesPerSec: RATE * 8, nBlockAlign: 8, wBitsPerSample: 32, cbSize: 0 };
            let mut flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            if self.loopback {
                flags |= AUDCLNT_STREAMFLAGS_LOOPBACK;
            }
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, SECOND / 5, 0, &f, None)?;
            let capture = client.GetService()?;
            client.Start()?;
            Ok(Device { client, capture, id })
        }
    }

    fn read(&mut self, t0: i64) -> Result<()> {
        let Some(d) = &self.device else { return Ok(()) };
        unsafe {
            while d.capture.GetNextPacketSize()? > 0 {
                let (mut p, mut n, mut flags, mut qpc) = (std::ptr::null_mut(), 0, 0, 0u64);
                d.capture.GetBuffer(&mut p, &mut n, &mut flags, None, Some(&mut qpc))?;
                let at = (qpc as i64 - t0) as i128 * RATE as i128 / SECOND as i128;
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 == 0 && at >= 0 {
                    let s = std::slice::from_raw_parts(p as *const [f32; 2], n as usize);
                    let mono = self.mono;
                    self.line.push(at as i64, s.iter().map(|x| if mono { [x[0] + x[1]; 2] } else { *x }));
                }
                d.capture.ReleaseBuffer(n)?;
            }
        }
        Ok(())
    }

    /// Lee lo que haya. Si se desenchufa o cambia el dispositivo de Windows, vuelve a abrir.
    fn pump(&mut self, t0: i64, t: i64) {
        if self.read(t0).is_err() {
            self.device = None;
        }
        if t >= self.retry {
            self.retry = t + 2 * SECOND;
            let current = unsafe { self.default_device().map(|x| x.1).unwrap_or_default() };
            if self.device.as_ref().is_none_or(|d| d.id != current) {
                if let Some(d) = self.device.take() {
                    unsafe {
                        let _ = d.client.Stop();
                    }
                }
                self.device = self.open().ok();
            }
        }
    }
}

/// Nombres de las pistas, en el orden en que irán en el archivo.
pub fn tracks(a: &Settings) -> Vec<String> {
    match (a.pc, a.mic, a.separate_tracks) {
        (true, true, true) => vec!["PC".into(), "Mic".into()],
        (false, false, _) => vec![],
        (true, false, _) => vec!["PC".into()],
        (false, true, _) => vec!["Mic".into()],
        _ => vec!["PC + Mic".into()],
    }
}

pub fn run(shared: &Shared, a: &Settings) -> Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    shared.set_gains(a.gains());
    let input = |loopback, which, mono| Input { loopback, which, mono, device: None, retry: 0, line: Line::default() };
    let mut inputs = Vec::new();
    if a.pc {
        inputs.push(input(true, 0, false));
    }
    if a.mic {
        inputs.push(input(false, 1, a.mic_mono));
    }
    let n = tracks(a).len();
    let mut encoders = (0..n).map(|_| Aac::new(a.bitrate_kbps)).collect::<Result<Vec<_>>>()?;
    let t0 = now();
    let mut block = 0i64;
    while !shared.stop.load(Relaxed) {
        std::thread::sleep(Duration::from_millis(20));
        let t = now();
        for i in &mut inputs {
            i.pump(t0, t);
        }
        loop {
            let at = block * BLOCK as i64;
            let pts = t0 + (at as i128 * SECOND as i128 / RATE as i128) as i64;
            if pts + BLOCK as i64 * SECOND / RATE as i64 > t - LATENCY {
                break;
            }
            for (k, e) in encoders.iter_mut().enumerate() {
                let mut m = [[0f32; 2]; BLOCK];
                for (j, i) in inputs.iter_mut().enumerate() {
                    if n == 1 || j == k {
                        let peak = i.line.mix(at, &mut m, shared.gain(i.which));
                        shared.peak(i.which, peak);
                    }
                }
                let pcm: Vec<i16> = m.iter().flatten().map(|s| (s.clamp(-1.0, 1.0) * 32767.0) as i16).collect();
                e.encode(&pcm, pts, |p| shared.audio(k, p))?;
            }
            block += 1;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(n: usize, v: f32) -> std::vec::IntoIter<[f32; 2]> {
        vec![[v; 2]; n].into_iter()
    }

    #[test]
    fn gaps_become_silence_and_jitter_is_ignored() {
        let mut l = Line::default();
        l.push(0, s(1000, 1.0));
        l.push(1010, s(1000, 1.0)); // temblor: pegado al anterior
        assert_eq!(l.data.len(), 2000);
        l.push(10_000, s(100, 0.5)); // hueco de verdad
        assert_eq!(l.data.len(), 10_100);
        assert_eq!(l.data[5000], [0.0; 2]);
        assert_eq!(l.data[10_050], [0.5; 2]);
    }

    #[test]
    fn stays_in_place_after_silence() {
        let mut l = Line::default();
        let mut o = [[0.0; 2]; 1024];
        l.mix(0, &mut o, 1.0);
        l.mix(1024, &mut o, 1.0);
        assert_eq!(l.start, 2048);
        l.push(5000, s(10, 1.0));
        let mut o = [[0.0; 2]; 1024];
        l.mix(4096, &mut o, 0.5);
        assert_eq!(o[903], [0.0; 2]);
        assert_eq!(o[904], [0.5; 2]);
        assert_eq!(o[914], [0.0; 2]);
    }

    #[test]
    fn late_data_is_dropped_not_shifted() {
        let mut l = Line { start: 5000, ..Default::default() };
        l.push(1000, s(6000, 1.0));
        assert_eq!(l.data.len(), 2000);
    }
}
