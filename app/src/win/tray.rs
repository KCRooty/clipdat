//! Icono de la bandeja, menú, avisos y atajos de teclado.
use super::shell::{self, *};
use super::{front_app, key_codes, t, Engine};
use clipdat_core::config::Config;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use windows::core::{w, Result, HSTRING};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::Diagnostics::Debug::MessageBeep;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_TRAY: u32 = WM_APP + 1;
/// lParam: Box<Note>
const WM_NOTE: u32 = WM_APP + 2;
const FOLDER: usize = 3;
const SETTINGS: usize = 4;
const QUIT: usize = 5;
const WINDOW: usize = 6;

struct Note {
    title: String,
    text: String,
    sound: bool,
}

struct State {
    engine: Arc<Engine>,
    config: Config,
    path: PathBuf,
    told_error: bool,
    /// cuándo empezó la grabación en marcha
    since: Option<std::time::Instant>,
    /// FLAG_*_TAKEN
    taken: isize,
    /// hay ajustes de captura por aplicar
    restart: bool,
}

thread_local!(static STATE: RefCell<Option<State>> = const { RefCell::new(None) });

pub fn alert(s: &str) {
    unsafe {
        MessageBoxW(None, &HSTRING::from(s), w!("Clipdat"), MB_ICONWARNING | MB_SETFOREGROUND);
    }
}

fn icon(h: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: h, uID: 1, ..Default::default() }
}

fn put(dst: &mut [u16], s: &str) {
    let n = dst.len() - 1;
    for (d, c) in dst[..n].iter_mut().zip(s.encode_utf16().chain(std::iter::once(0))) {
        *d = c;
    }
}

fn add_icon(h: HWND) {
    let mut d = icon(h);
    d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    d.uCallbackMessage = WM_TRAY;
    // el icono propio está por decidir
    d.hIcon = unsafe { LoadIconW(None, IDI_APPLICATION).unwrap_or_default() };
    put(&mut d.szTip, "Clipdat");
    unsafe {
        let _ = Shell_NotifyIconW(NIM_ADD, &d);
    }
}

fn show(h: HWND, n: &Note) {
    let mut d = icon(h);
    d.uFlags = NIF_INFO;
    d.dwInfoFlags = NIIF_NONE | NIIF_NOSOUND | NIIF_RESPECT_QUIET_TIME;
    put(&mut d.szInfoTitle, &n.title);
    put(&mut d.szInfo, &n.text);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
        if n.sound {
            let _ = MessageBeep(MB_OK);
        }
    }
}

/// Desde cualquier hilo.
fn post(h: isize, title: &str, text: String, sound: bool) {
    let b = Box::into_raw(Box::new(Note { title: title.into(), text, sound }));
    unsafe {
        if PostMessageW(Some(HWND(h as _)), WM_NOTE, WPARAM(0), LPARAM(b as isize)).is_err() {
            drop(Box::from_raw(b));
        }
    }
}

fn name(p: &Path) -> String {
    p.file_name().map_or(String::new(), |s| s.to_string_lossy().into_owned())
}

fn act(h: HWND, s: &mut State, what: usize) {
    let hw = h.0 as isize;
    let sound = s.config.sound_on_save;
    match what {
        CLIP => {
            let (e, c, app) = (s.engine.clone(), s.config.clone(), front_app());
            std::thread::spawn(move || match e.save(&c, &app) {
                Ok(p) => post(hw, t("Clip guardado", "Clip saved"), name(&p), sound),
                Err(x) => post(hw, t("No se ha guardado el clip", "The clip was not saved"), x, true),
            });
        }
        RECORD if s.engine.recording() => s.engine.stop_recording(),
        RECORD => {
            let r = s.engine.record(&s.config, &front_app(), move |r| match r {
                Ok(p) => post(hw, t("Grabación guardada", "Recording saved"), name(&p), sound),
                Err(x) => post(hw, t("La grabación ha fallado", "Recording failed"), x, true),
            });
            match r {
                Ok(()) if { s.since = Some(std::time::Instant::now()); s.config.hotkeys.record.is_empty() } => post(hw, t("Grabando", "Recording"), t("Para parar, usa el menú del icono", "To stop, use the icon menu").into(), sound),
                Ok(()) => post(hw, t("Grabando", "Recording"), format!("{} {}", s.config.hotkeys.record, t("para parar", "to stop")), sound),
                Err(x) => post(hw, t("No se puede grabar", "Cannot record"), x, true),
            }
        }
        FOLDER => {
            let _ = std::fs::create_dir_all(&s.config.folder);
            shell::open(&s.config.folder);
        }
        QUIT => unsafe {
            let _ = DestroyWindow(h);
        },
        _ => {}
    }
}

fn menu(h: HWND) -> usize {
    let state = STATE.with(|s| {
        let s = s.try_borrow().ok()?;
        let s = s.as_ref()?;
        Some((s.engine.recording(), s.engine.error().unwrap_or_else(|| s.engine.info()), s.config.hotkeys.clone()))
    });
    let Some((rec, info, hk)) = state else { return 0 };
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return 0 };
        let add = |id, s: String, f| {
            let _ = AppendMenuW(m, f, id, &HSTRING::from(s));
        };
        add(0, info, MF_STRING | MF_GRAYED);
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
        add(CLIP, format!("{}\t{}", t("Guardar clip", "Save clip"), hk.clip), MF_STRING);
        add(RECORD, format!("{}\t{}", if rec { t("Parar grabación", "Stop recording") } else { t("Grabar", "Record") }, hk.record), MF_STRING);
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
        add(WINDOW, t("Ver mis clips", "See my clips").into(), MF_STRING);
        add(FOLDER, t("Abrir carpeta de clips", "Open clips folder").into(), MF_STRING);
        add(SETTINGS, t("Ajustes", "Settings").into(), MF_STRING);
        add(QUIT, t("Salir", "Quit").into(), MF_STRING);
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let _ = SetForegroundWindow(h); // si no, el menú no se cierra al pulsar fuera
        let r = TrackPopupMenu(m, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, p.x, p.y, None, h, None);
        let _ = DestroyMenu(m);
        r.0 as usize
    }
}

fn with(h: HWND, what: usize) {
    if what == QUIT {
        // DestroyWindow vuelve a entrar en `proc`: no puede ir con el estado prestado
        unsafe {
            let _ = DestroyWindow(h);
        }
        return;
    }
    if what == WINDOW || what == SETTINGS {
        return window(if what == WINDOW { "clips" } else { "settings" });
    }
    // Windows puede volver a llamar a `proc` en medio de una acción: mejor saltarse una pulsación que caerse
    STATE.with(|s| {
        if let Ok(mut s) = s.try_borrow_mut() {
            if let Some(s) = s.as_mut() {
                act(h, s, what);
            }
        }
    });
}

unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        WM_HOTKEY => with(h, w.0),
        WM_TRAY if l.0 as u32 == WM_LBUTTONUP => window("clips"),
        WM_RELOAD => reload(h),
        WM_DO if matches!(w.0, CLIP | RECORD) => with(h, w.0),
        WM_GAIN => STATE.with(|s| {
            if let Ok(s) = s.try_borrow() {
                if let Some(s) = s.as_ref() {
                    s.engine.shared.set_gain(w.0 & 1, l.0 as f32 / PEAK_ONE);
                }
            }
        }),
        WM_QUERY => return LRESULT(query(w.0)),
        WM_HOLD_KEYS if w.0 == 1 => {
            for id in [CLIP, RECORD] {
                let _ = UnregisterHotKey(Some(h), id as i32);
            }
        }
        WM_HOLD_KEYS => register(h),
        WM_TRAY if l.0 as u32 == WM_RBUTTONUP => {
            let r = menu(h);
            if r > 0 {
                with(h, r);
            }
        }
        WM_NOTE => show(h, &Box::from_raw(l.0 as *mut Note)),
        WM_TIMER => {
            front_app(); // para saber a qué se estaba jugando si luego se guarda desde la ventana
            restart_if_needed();
            let e = STATE.with(|s| {
                let mut s = s.try_borrow_mut().ok()?;
                let s = s.as_mut()?;
                let e = s.engine.error();
                // de aquí lo lee la ventana
                let _ = SetWindowTextW(h, &HSTRING::from(e.clone().unwrap_or_else(|| s.engine.info())));
                (!std::mem::replace(&mut s.told_error, e.is_some())).then_some(e)?
            });
            if let Some(text) = e {
                show(h, &Note { title: t("La captura se ha parado", "Capture has stopped").into(), text, sound: true });
            }
        }
        WM_DESTROY => {
            let _ = Shell_NotifyIconW(NIM_DELETE, &icon(h));
            PostQuitMessage(0);
        }
        // Explorer se ha reiniciado: el icono hay que volver a ponerlo
        _ if m == RegisterWindowMessageW(w!("TaskbarCreated")) => add_icon(h),
        _ => return DefWindowProcW(h, m, w, l),
    }
    LRESULT(0)
}

/// Pide a Windows los atajos elegidos y avisa si alguno ya es de otro programa.
fn register(h: HWND) {
    let Some(hk) = STATE.with(|s| s.try_borrow().ok()?.as_ref().map(|s| s.config.hotkeys.clone())) else { return };
    let mut taken = Vec::new();
    let mut flags = 0;
    for (id, k, flag) in [(CLIP, hk.clip, FLAG_CLIP_TAKEN), (RECORD, hk.record, FLAG_RECORD_TAKEN)] {
        unsafe {
            let _ = UnregisterHotKey(Some(h), id as i32);
            if let Some((m, v)) = key_codes(&k) {
                if RegisterHotKey(Some(h), id as i32, HOT_KEY_MODIFIERS(m), v).is_err() {
                    taken.push(k);
                    flags |= flag;
                }
            }
        }
    }
    STATE.with(|s| {
        if let Ok(mut s) = s.try_borrow_mut() {
            if let Some(s) = s.as_mut() {
                s.taken = flags;
            }
        }
    });
    if !taken.is_empty() {
        let text = format!("{}: {}", taken.join(", "), t("ya lo usa otro programa. Elige otro en los ajustes.", "already in use by another program. Choose another one in settings."));
        show(h, &Note { title: t("Atajo ocupado", "Hotkey taken").into(), text, sound: false });
    }
}

/// La ventana ha cambiado los ajustes. Solo se rearranca la captura si hace falta, porque vacía el búfer.
fn reload(h: HWND) {
    let changed = STATE.with(|s| {
        let Ok(mut s) = s.try_borrow_mut() else { return false };
        let Some(s) = s.as_mut() else { return false };
        let Ok(new) = Config::load(&s.path) else { return false };
        let new = super::prepare(new);
        let same = new.same_capture(&s.config);
        s.engine.shared.set_gains(new.audio.gains());
        s.config = new;
        s.restart |= !same;
        true
    });
    if changed {
        register(h);
        restart_if_needed();
    }
}

/// Nunca a media grabación: espera a que termine.
fn restart_if_needed() {
    STATE.with(|s| {
        if let Ok(mut s) = s.try_borrow_mut() {
            if let Some(s) = s.as_mut().filter(|s| s.restart && !s.engine.recording()) {
                s.restart = false;
                s.told_error = false;
                s.engine = Arc::new(Engine::start(&s.config, false));
            }
        }
    });
}

fn query(what: usize) -> isize {
    STATE.with(|s| {
        let Ok(s) = s.try_borrow() else { return 0 };
        let Some(s) = s.as_ref() else { return 0 };
        match what {
            QUERY_MS => s.engine.shared.held().0.min(s.config.clip_seconds as i64 * 1000) as isize,
            QUERY_KB => (s.engine.shared.held().1 / 1024) as isize,
            QUERY_FLAGS => s.taken | (if s.engine.recording() { FLAG_RECORDING } else { 0 }) | (if s.engine.error().is_some() { FLAG_ERROR } else { 0 }),
            QUERY_FRAMES => s.engine.shared.frames.load(Relaxed) as isize,
            QUERY_DROPPED => s.engine.shared.dropped.load(Relaxed) as isize,
            QUERY_CPU => (super::usage().1 * 1000.0) as isize,
            QUERY_RECORDED => s.since.filter(|_| s.engine.recording()).map_or(0, |t| t.elapsed().as_millis() as isize),
            QUERY_PEAK_PC => (s.engine.shared.take_peak(0) * PEAK_ONE) as isize,
            QUERY_PEAK_MIC => (s.engine.shared.take_peak(1) * PEAK_ONE) as isize,
            _ => 0,
        }
    })
}

/// La ventana es otro proceso: cerrada no gasta nada.
fn window(section: &str) {
    if shell::show_open_window() {
        return;
    }
    let path = STATE.with(|s| s.try_borrow().ok().and_then(|s| s.as_ref().map(|s| s.path.clone())));
    if let (Some(path), Ok(exe)) = (path, std::env::current_exe()) {
        if let Ok(c) = std::process::Command::new(exe).arg("--window").arg(section).arg("--config").arg(path).spawn() {
            unsafe {
                let _ = AllowSetForegroundWindow(c.id());
            }
        }
    }
}

pub fn run(c: &Config, path: &Path, first_run: bool) -> Result<()> {
    unsafe {
        let inst = GetModuleHandleW(None)?;
        let class = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst.into(), lpszClassName: w!("ClipdatTray"), ..Default::default() };
        RegisterClassW(&class);
        let h = CreateWindowExW(Default::default(), class.lpszClassName, w!("Clipdat"), WS_OVERLAPPED, 0, 0, 0, 0, None, None, Some(inst.into()), None)?;
        let engine = Arc::new(Engine::start(c, false));
        STATE.set(Some(State { engine, config: c.clone(), path: path.into(), told_error: false, since: None, taken: 0, restart: false }));
        add_icon(h);
        register(h);
        if first_run {
            window("settings"); // no hay atajos de fábrica: lo primero es elegirlos
        }
        SetTimer(Some(h), 1, 2000, None);
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        STATE.set(None); // para la captura y cierra lo que se esté grabando
    }
    Ok(())
}
