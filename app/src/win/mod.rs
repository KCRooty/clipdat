mod audio;
mod encoder;
mod gpu;
pub mod player;
pub mod shell;
mod tray;

use clipdat_core::config::{Config, Hotkey, Key};
use clipdat_core::mp4::{Track, VideoCodec, Writer};
use clipdat_core::ring::{Clip, Ring};
use clipdat_core::{Packet, SECOND};
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::core::{w, Result, PWSTR};
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, FILETIME, SYSTEMTIME};
use windows::Win32::Media::MediaFoundation::{MFShutdown, MFStartup, MFSTARTUP_LITE, MF_VERSION};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

/// Reloj común de vídeo y sonido, en unidades de 100 ns.
pub fn now() -> i64 {
    let (mut c, mut f) = (0, 0);
    unsafe {
        let _ = QueryPerformanceCounter(&mut c);
        let _ = QueryPerformanceFrequency(&mut f);
    }
    (c as i128 * SECOND as i128 / f as i128) as i64
}

enum Rec {
    Packet(usize, Packet),
    End(i64),
}

/// Lo que comparten el hilo de vídeo, el de sonido y la bandeja.
pub struct Shared {
    pub stop: AtomicBool,
    /// al empezar a grabar: que el siguiente fotograma sea clave, para no perder el principio
    want_key: AtomicBool,
    ring: Mutex<Ring>,
    tracks: Mutex<Vec<Track>>,
    rec: Mutex<Option<Sender<Rec>>>,
    pub frames: AtomicU64,
    pub dropped: AtomicU64,
    /// f32 en bits, [PC, micro]: volumen y pico desde la última vez que se miró
    gains: [AtomicU32; 2],
    peaks: [AtomicU32; 2],
    info: Mutex<String>,
    error: Mutex<Option<String>>,
}

impl Shared {
    fn new(c: &Config) -> Shared {
        let names = audio::tracks(&c.audio);
        // un margen por el grupo de fotogramas en el que cae el corte
        let ring = Ring::new((c.clip_seconds as i64 + 3) * SECOND, names.len());
        let tracks = names
            .into_iter()
            .map(|name| Track::Aac { rate: encoder::RATE, channels: 2, bitrate: c.audio.bitrate_kbps * 1000, asc: encoder::ASC.to_vec(), name })
            .collect();
        Shared {
            stop: AtomicBool::new(false),
            want_key: AtomicBool::new(false),
            ring: Mutex::new(ring),
            tracks: Mutex::new(tracks),
            rec: Mutex::new(None),
            frames: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            gains: c.audio.gains().map(|g| AtomicU32::new(g.to_bits())),
            peaks: Default::default(),
            info: Mutex::new(String::new()),
            error: Mutex::new(None),
        }
    }

    pub fn set_gains(&self, g: [f32; 2]) {
        for (a, g) in self.gains.iter().zip(g) {
            a.store(g.to_bits(), Relaxed);
        }
    }

    pub fn set_gain(&self, which: usize, g: f32) {
        self.gains[which].store(g.to_bits(), Relaxed);
    }

    pub fn gain(&self, which: usize) -> f32 {
        f32::from_bits(self.gains[which].load(Relaxed))
    }

    pub fn peak(&self, which: usize, v: f32) {
        // sin signo, los bits de un f32 van en el mismo orden que su valor
        self.peaks[which].fetch_max(v.to_bits(), Relaxed);
    }

    pub fn take_peak(&self, which: usize) -> f32 {
        f32::from_bits(self.peaks[which].swap(0, Relaxed))
    }

    /// (milisegundos guardados, bytes)
    pub fn held(&self) -> (i64, usize) {
        let r = self.ring.lock().unwrap();
        (r.span() * 1000 / SECOND, r.bytes())
    }

    fn record(&self, track: usize, p: &Packet) {
        if let Some(r) = &*self.rec.lock().unwrap() {
            let _ = r.send(Rec::Packet(track, p.clone()));
        }
    }

    fn video(&self, p: Packet) {
        self.frames.fetch_add(1, Relaxed);
        self.record(0, &p);
        self.ring.lock().unwrap().push_video(p);
    }

    pub fn audio(&self, track: usize, p: Packet) {
        self.record(track + 1, &p);
        self.ring.lock().unwrap().push_audio(track, p);
    }

    /// Con otro codificador, lo anterior ya no se puede pegar a lo nuevo.
    fn restart(&self) {
        if let Some(r) = self.rec.lock().unwrap().take() {
            let _ = r.send(Rec::End(now()));
        }
        let mut t = self.tracks.lock().unwrap();
        if matches!(t.first(), Some(Track::Video { .. })) {
            t.remove(0);
        }
        self.ring.lock().unwrap().clear();
    }

    fn all_tracks(&self) -> Option<Vec<Track>> {
        let t = self.tracks.lock().unwrap().clone();
        matches!(t.first(), Some(Track::Video { .. })).then_some(t)
    }
}

/// Tamaño del vídeo: el de la pantalla, reducido si su lado corto pasa de lo pedido (así "1080" vale también en vertical). Siempre par.
fn out_size(src: (u32, u32), max: u32) -> (u32, u32) {
    let short = src.0.min(src.1);
    let to = short.min(max);
    let f = |x: u32| (x * to + short / 2) / short & !1;
    (f(src.0), f(src.1))
}

/// Repite la captura mientras la app esté abierta: un monitor que se apaga o un reinicio del controlador no la paran.
fn video_thread(s: &Shared, c: &Config, pattern: bool) -> Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let mut fails = 0;
    while !s.stop.load(Relaxed) {
        let began = now();
        let r = video_loop(s, c, pattern);
        s.restart();
        match r {
            Ok(()) => fails = 0,
            Err(e) => {
                fails = if now() - began > 30 * SECOND { 1 } else { fails + 1 };
                if fails == 5 {
                    *s.error.lock().unwrap() = Some(e.to_string());
                }
                for _ in 0..20 {
                    if !s.stop.load(Relaxed) {
                        std::thread::sleep(Duration::from_millis(100));
                    }
                }
            }
        }
    }
    Ok(())
}

/// Ok = hay que volver a empezar (o salir).
fn video_loop(s: &Shared, c: &Config, pattern: bool) -> Result<()> {
    let v = &c.video;
    let gpu = gpu::Gpu::new()?;
    let mut src = if pattern { gpu::Source::Pattern(gpu::Pattern::new(&gpu)?) } else { gpu::Source::Screen(gpu::Screen::new(&gpu, v.monitor, v.cursor)?) };
    let codec = c.codec().unwrap_or(VideoCodec::H264);
    let size = out_size(src.size(), v.height);
    let mut conv = gpu::Converter::new(&gpu, src.size(), size, v.fps)?;
    let mut enc = encoder::Video::new(
        &gpu,
        &encoder::VideoParams { codec, width: size.0, height: size.1, fps: v.fps, bitrate: (v.bitrate_mbps * 1e6) as u32 },
    )?;
    *s.info.lock().unwrap() = format!("{} · {}x{} · {} fps · {:.0} Mbps", enc.name, size.0, size.1, v.fps, v.bitrate_mbps);
    let step = SECOND / v.fps as i64;
    let mut tick = now();
    let mut last = 0i64;
    let mut seen = false;
    let mut told = false;
    let mut check = now();
    while !s.stop.load(Relaxed) {
        tick += step;
        let wait = tick - now();
        if wait > 0 {
            std::thread::sleep(Duration::from_nanos(wait as u64 * 100));
        } else if wait < -SECOND / 4 {
            tick = now(); // el PC estuvo suspendido o parado: no recuperar los atrasados de golpe
        }
        enc.poll(|p| s.video(p))?;
        if !told && !enc.headers.is_empty() {
            s.tracks.lock().unwrap().insert(0, Track::Video { codec, width: size.0, height: size.1, headers: enc.headers.clone() });
            told = true;
            *s.error.lock().unwrap() = None;
        }
        if now() - check > SECOND {
            check = now();
            let (a, b) = (src.size(), size);
            if src.moved(v.monitor) || (a.0 > a.1) != (b.0 > b.1) {
                return Ok(());
            }
        }
        let fresh = src.poll(&gpu)?;
        seen |= fresh.is_some();
        if !seen {
            continue;
        }
        // con la pantalla quieta basta con dos fotogramas por segundo
        let t = match fresh {
            Some(t) if v.variable_fps => t,
            None if v.variable_fps && now() - last < SECOND / 2 && !s.want_key.load(Relaxed) => continue,
            _ => now(),
        };
        if t <= last {
            continue;
        }
        if !enc.ready() {
            s.dropped.fetch_add(1, Relaxed);
            continue;
        }
        if conv.from != src.size() {
            conv = gpu::Converter::new(&gpu, src.size(), size, v.fps)?;
        }
        if s.want_key.swap(false, Relaxed) {
            enc.force_key();
        }
        enc.send(&conv.convert(src.texture())?, t, step)?;
        last = t;
    }
    Ok(())
}

pub struct Engine {
    pub shared: Arc<Shared>,
    threads: Vec<std::thread::JoinHandle<()>>,
    /// quien escribe la grabación: al salir hay que esperarle o el archivo queda sin cerrar
    writer: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Engine {
    pub fn start(c: &Config, pattern: bool) -> Engine {
        let shared = Arc::new(Shared::new(c));
        let mut threads = Vec::new();
        let run = |name: &str, f: Box<dyn Fn(&Shared) -> Result<()> + Send>| {
            let s = shared.clone();
            std::thread::Builder::new()
                .name(name.into())
                .stack_size(512 * 1024)
                .spawn(move || {
                    if let Err(e) = f(&s) {
                        s.error.lock().unwrap().get_or_insert(format!("{}: {e}", std::thread::current().name().unwrap_or("")));
                    }
                })
                .expect("crear un hilo")
        };
        let cv = c.clone();
        threads.push(run("video", Box::new(move |s| video_thread(s, &cv, pattern))));
        if c.audio.pc || c.audio.mic {
            let ca = c.audio.clone();
            threads.push(run("audio", Box::new(move |s| audio::run(s, &ca))));
        }
        Engine { shared, threads, writer: Mutex::new(None) }
    }

    pub fn error(&self) -> Option<String> {
        self.shared.error.lock().unwrap().clone()
    }

    pub fn info(&self) -> String {
        self.shared.info.lock().unwrap().clone()
    }

    /// Guarda los últimos segundos. Copia solo punteros: el juego no lo nota.
    pub fn save(&self, c: &Config, app: &str) -> std::result::Result<PathBuf, String> {
        let end = now();
        let none = || t("aún no hay vídeo que guardar", "there is no video to save yet").to_string();
        let tracks = self.shared.all_tracks().ok_or_else(none)?;
        let clip = self.shared.ring.lock().unwrap().clip(end, c.clip_seconds as i64 * SECOND).ok_or_else(none)?;
        let path = new_file(c, app).map_err(|e| e.to_string())?;
        write_clip(&path, tracks, &clip, end).map_err(|e| e.to_string())?;
        Ok(path)
    }

    pub fn recording(&self) -> bool {
        self.shared.rec.lock().unwrap().is_some()
    }

    /// Empieza a grabar en disco; `done` recibe la ruta al terminar.
    pub fn record(&self, c: &Config, app: &str, done: impl FnOnce(std::result::Result<PathBuf, String>) + Send + 'static) -> std::result::Result<(), String> {
        let tracks = self.shared.all_tracks().ok_or(t("aún no hay vídeo que grabar", "there is no video to record yet"))?;
        let path = new_file(c, app).map_err(|e| e.to_string())?;
        let part = path.with_extension("part");
        let mut w = Writer::new(BufWriter::with_capacity(1 << 20, File::create(&part).map_err(|e| e.to_string())?), tracks).map_err(|e| e.to_string())?;
        let (tx, rx) = channel();
        let h = std::thread::spawn(move || {
            let go = move || -> std::io::Result<()> {
                let mut t0 = None;
                let mut early: Vec<(usize, Packet)> = Vec::new();
                let mut end = now();
                for m in rx {
                    match m {
                        Rec::End(e) => {
                            end = e;
                            break;
                        }
                        // hasta el primer fotograma clave no se puede empezar
                        Rec::Packet(k, p) if t0.is_none() => {
                            if k > 0 {
                                early.push((k, p));
                            } else if p.key {
                                t0 = Some(p.pts);
                                w.write(0, &p)?;
                                for (k, a) in early.drain(..).filter(|x| x.1.pts >= p.pts) {
                                    w.write(k, &a)?;
                                }
                            }
                        }
                        Rec::Packet(k, p) => {
                            if p.pts >= t0.unwrap_or(0) {
                                w.write(k, &p)?;
                            }
                        }
                    }
                }
                w.finish(end).map(|_| ())
            };
            let r = go().and_then(|_| std::fs::rename(&part, &path));
            done(r.map(|_| path).map_err(|e| e.to_string()));
        });
        *self.shared.rec.lock().unwrap() = Some(tx);
        self.shared.want_key.store(true, Relaxed);
        *self.writer.lock().unwrap() = Some(h);
        Ok(())
    }

    pub fn stop_recording(&self) {
        if let Some(r) = self.shared.rec.lock().unwrap().take() {
            let _ = r.send(Rec::End(now()));
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.stop_recording();
        self.shared.stop.store(true, Relaxed);
        let w = self.writer.lock().unwrap().take();
        for t in self.threads.drain(..).chain(w) {
            let _ = t.join();
        }
    }
}

fn write_clip(path: &Path, tracks: Vec<Track>, c: &Clip, end: i64) -> std::io::Result<()> {
    let part = path.with_extension("part");
    let mut w = Writer::new(BufWriter::with_capacity(1 << 20, File::create(&part)?), tracks)?;
    let mut all: Vec<(usize, &Packet)> = c.video.iter().map(|p| (0, p)).collect();
    for (i, a) in c.audio.iter().enumerate() {
        all.extend(a.iter().map(|p| (i + 1, p)));
    }
    all.sort_by_key(|x| x.1.pts);
    for (k, p) in all {
        w.write(k, p)?;
    }
    w.finish(end)?;
    std::fs::rename(&part, path)
}

static LAST_APP: Mutex<String> = Mutex::new(String::new());

/// Programa que está delante, para el nombre del archivo. Si es la propia ventana de Clipdat, el que había antes.
pub fn front_app() -> String {
    let now = window_app();
    let me = std::env::current_exe().ok().and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned())).unwrap_or_default();
    let mut last = LAST_APP.lock().unwrap();
    if !now.eq_ignore_ascii_case(&me) {
        *last = now;
    }
    if last.is_empty() { "Clipdat".into() } else { last.clone() }
}

fn window_app() -> String {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid));
        let mut b = [0u16; 1024];
        let mut n = b.len() as u32;
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return "Clipdat".into() };
        let r = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(b.as_mut_ptr()), &mut n);
        let _ = CloseHandle(h);
        if r.is_err() {
            return "Clipdat".into();
        }
        let p = PathBuf::from(String::from_utf16_lossy(&b[..n as usize]));
        p.file_stem().map_or("Clipdat".into(), |s| s.to_string_lossy().into_owned())
    }
}

fn new_file(c: &Config, app: &str) -> std::io::Result<PathBuf> {
    let dir = if c.folder_per_app { c.folder.join(app) } else { c.folder.clone() };
    std::fs::create_dir_all(&dir)?;
    let s: SYSTEMTIME = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let base = format!("{app} {:04}-{:02}-{:02} {:02}-{:02}-{:02}", s.wYear, s.wMonth, s.wDay, s.wHour, s.wMinute, s.wSecond);
    let mut p = dir.join(format!("{base}.mp4"));
    let mut n = 2;
    while p.exists() || p.with_extension("part").exists() {
        p = dir.join(format!("{base} ({n}).mp4"));
        n += 1;
    }
    Ok(p)
}

static ENGLISH: AtomicBool = AtomicBool::new(false);

pub fn t<'a>(es: &'a str, en: &'a str) -> &'a str {
    if ENGLISH.load(Relaxed) {
        en
    } else {
        es
    }
}

/// Junto al exe si ya hay uno ahí (portátil); si no, en %APPDATA%.
fn config_path() -> PathBuf {
    let here = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("clipdat.toml")));
    match here {
        Some(p) if p.exists() => p,
        _ => PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("Clipdat").join("clipdat.toml"),
    }
}

pub fn prepare(mut c: Config) -> Config {
    if c.folder.as_os_str().is_empty() {
        c.folder = PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join("Videos").join("Clipdat");
    }
    // con barras de las otras, las miniaturas y la papelera de Windows no encuentran el archivo
    c.folder = c.folder.components().collect();
    let lang = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() } & 0x3ff;
    ENGLISH.store(c.language == "en" || (c.language != "es" && lang != 0x0a), Relaxed);
    c
}

/// (modificadores, tecla) para RegisterHotKey
pub fn key_codes(h: &str) -> Option<(u32, u32)> {
    let h = Hotkey::parse(h)?;
    let m = h.alt as u32 | (h.ctrl as u32) << 1 | (h.shift as u32) << 2 | (h.win as u32) << 3 | 0x4000;
    Some((m, match h.key { Key::Char(c) => c as u32, Key::F(n) => 0x6f + n as u32 }))
}

pub fn usage() -> (f64, f64) {
    unsafe {
        let p = GetCurrentProcess();
        let mut m = PROCESS_MEMORY_COUNTERS::default();
        let _ = GetProcessMemoryInfo(p, &mut m, size_of::<PROCESS_MEMORY_COUNTERS>() as u32);
        let (mut a, mut b, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        let _ = GetProcessTimes(p, &mut a, &mut b, &mut k, &mut u);
        let s = |f: FILETIME| ((f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64) as f64 / 1e7;
        (m.WorkingSetSize as f64 / 1048576.0, s(k) + s(u))
    }
}

/// Solo para las fotos de prueba: `--shot foto.ppm [--after segundos]`
fn shot(args: &[String]) -> Option<(PathBuf, Duration)> {
    let after = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1));
    Some((after("--shot")?.into(), Duration::from_secs(after("--after").and_then(|s| s.parse().ok()).unwrap_or(4))))
}

/// Solo para las fotos de prueba: `--page 0..5`
fn first_page(args: &[String]) -> Option<usize> {
    args.iter().position(|a| a == "--page").and_then(|i| args.get(i + 1)?.parse().ok())
}

fn self_test(c: &Config, secs: u64, pattern: bool, record: bool) -> i32 {
    let e = Engine::start(c, pattern);
    std::thread::sleep(Duration::from_secs(1));
    let (_, cpu0) = usage();
    let t0 = now();
    std::thread::sleep(Duration::from_secs(secs));
    let (ram, cpu) = usage();
    let real = (now() - t0) as f64 / 1e7;
    println!("{}", e.info());
    if let Some(x) = e.error() {
        println!("ERROR {x}");
        return 1;
    }
    let s = &e.shared;
    if record {
        let (tx, rx) = channel();
        if let Err(x) = e.record(c, "Prueba larga", move |r| drop(tx.send(r))) {
            println!("ERROR {x}");
            return 1;
        }
        std::thread::sleep(Duration::from_secs(5));
        e.stop_recording();
        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(p)) => println!("{}", p.display()),
            x => {
                println!("ERROR {x:?}");
                return 1;
            }
        }
    }
    println!(
        "{} fotogramas · {} perdidos · búfer {:.1} MB · RAM {ram:.0} MB · CPU {:.2} % de un núcleo",
        s.frames.load(Relaxed),
        s.dropped.load(Relaxed),
        s.ring.lock().unwrap().bytes() as f64 / 1048576.0,
        (cpu - cpu0) / real * 100.0
    );
    if let Some(k) = s.ring.lock().unwrap().clip(now(), c.clip_seconds as i64 * SECOND) {
        println!("inicio del clip: {} (reloj del sistema, en 100 ns)", k.video[0].pts);
    }
    match e.save(c, "Prueba") {
        Ok(p) => {
            println!("{}", p.display());
            0
        }
        Err(x) => {
            println!("ERROR {x}");
            1
        }
    }
}

pub fn main() -> i32 {
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        // la ventana no captura nada y necesita el otro modo de COM (arrastrar y soltar, elegir carpeta)
        if !std::env::args().any(|a| a == "--window") {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_LITE) {
            tray::alert(&format!("Media Foundation: {e}"));
            return 1;
        }
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let after = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1));
    let path = after("--config").map(PathBuf::from).unwrap_or_else(config_path);
    let loaded = Config::load(&path);
    if let Some(n) = after("--test") {
        let c = match loaded {
            Ok(c) => prepare(c),
            Err(e) => {
                println!("ERROR {}: {e}", path.display());
                return 1;
            }
        };
        return self_test(&c, n.parse().unwrap_or(10), args.iter().any(|a| a == "--pattern"), args.iter().any(|a| a == "--record"));
    }
    if let Some(section) = after("--window") {
        let _one = unsafe { CreateMutexW(None, true, w!("Local\\ClipdatWindow")) };
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS && after("--shot").is_none() {
            shell::show_open_window();
            return 0;
        }
        return match crate::ui::run(path, loaded, section == "settings", first_page(&args), shot(&args), after("--zoom").and_then(|z| z.parse().ok())) {
            Ok(()) => 0,
            Err(e) => {
                tray::alert(&e);
                1
            }
        };
    }
    // uno solo a la vez: abrirlo otra vez enseña la ventana
    let _one = unsafe { CreateMutexW(None, true, w!("Local\\Clipdat")) };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        if !shell::show_open_window() {
            let _ = std::env::current_exe().and_then(|e| std::process::Command::new(e).args(["--window", "clips", "--config"]).arg(&path).spawn());
        }
        return 0;
    }
    let first_run = !path.exists();
    if first_run {
        let first = prepare(Config::default());
        let _ = path.parent().map(std::fs::create_dir_all);
        let _ = std::fs::write(&path, first.to_text());
    }
    let c = match loaded {
        Ok(c) => prepare(c),
        Err(e) => {
            // un ajuste mal escrito no debe dejarte sin clips
            let c = prepare(Config::default());
            tray::alert(&format!("{}\n\n{e}\n\n{}", path.display(), t("Se usan los ajustes de fábrica.", "Using factory settings.")));
            c
        }
    };
    let r = tray::run(&c, &path, first_run);
    unsafe {
        let _ = MFShutdown();
    }
    match r {
        Ok(()) => 0,
        Err(e) => {
            tray::alert(&e.to_string());
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(out_size((1920, 1080), 1080), (1920, 1080));
        assert_eq!(out_size((2560, 1440), 1080), (1920, 1080));
        assert_eq!(out_size((3440, 1440), 1080), (2580, 1080));
        assert_eq!(out_size((1080, 1920), 1080), (1080, 1920));
        assert_eq!(out_size((1440, 2560), 1080), (1080, 1920));
        assert_eq!(out_size((1366, 768), 1080), (1366, 768));
        assert_eq!(out_size((1365, 767), 1080), (1364, 766));
        assert_eq!(out_size((1280, 720), 1080), (1280, 720));
    }

    #[test]
    fn keys() {
        assert_eq!(key_codes("Alt+C"), Some((0x4001, 0x43)));
        assert_eq!(key_codes("Ctrl+Shift+F9"), Some((0x4006, 0x78)));
    }
}
