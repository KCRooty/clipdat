//! Icono de la bandeja, menú, avisos y atajos de teclado.
use super::{front_app, key_codes, t, Engine};
use clipdat_core::config::{Config, Hotkey, Key};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Diagnostics::Debug::MessageBeep;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_TRAY: u32 = WM_APP + 1;
/// lParam: Box<Note>
const WM_NOTE: u32 = WM_APP + 2;
const CLIP: usize = 1;
const RECORD: usize = 2;
const FOLDER: usize = 3;
const SETTINGS: usize = 4;
const QUIT: usize = 5;
const CHOOSE_CLIP: usize = 6;
const CHOOSE_RECORD: usize = 7;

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
}

thread_local!(static STATE: RefCell<Option<State>> = const { RefCell::new(None) });
// Ventana de elegir atajo: (ventana, qué atajo, aviso)
thread_local!(static CHOOSING: RefCell<Option<(HWND, usize, String)>> = const { RefCell::new(None) });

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

fn open(p: &Path) {
    unsafe {
        ShellExecuteW(None, w!("open"), &HSTRING::from(p.as_os_str()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
    }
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
                Ok(()) if s.config.hotkeys.record.is_empty() => post(hw, t("Grabando", "Recording"), t("Para parar, usa el menú del icono", "To stop, use the icon menu").into(), sound),
                Ok(()) => post(hw, t("Grabando", "Recording"), format!("{} {}", s.config.hotkeys.record, t("para parar", "to stop")), sound),
                Err(x) => post(hw, t("No se puede grabar", "Cannot record"), x, true),
            }
        }
        FOLDER => {
            let _ = std::fs::create_dir_all(&s.config.folder);
            open(&s.config.folder);
        }
        SETTINGS => open(&s.path),
        QUIT => unsafe {
            let _ = DestroyWindow(h);
        },
        _ => {}
    }
}

fn menu(h: HWND) -> usize {
    let (rec, info, hk) = STATE.with_borrow(|s| {
        let s = s.as_ref().unwrap();
        (s.engine.recording(), s.engine.error().unwrap_or_else(|| s.engine.info()), s.config.hotkeys.clone())
    });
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
        add(CHOOSE_CLIP, t("Elegir atajo para guardar clip…", "Choose the save clip hotkey…").into(), MF_STRING);
        add(CHOOSE_RECORD, t("Elegir atajo para grabar…", "Choose the record hotkey…").into(), MF_STRING);
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
        add(FOLDER, t("Abrir carpeta de clips", "Open clips folder").into(), MF_STRING);
        add(SETTINGS, t("Ajustes (al guardar, reinicia Clipdat)", "Settings (restart Clipdat after saving)").into(), MF_STRING);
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
    if what == CHOOSE_CLIP || what == CHOOSE_RECORD {
        return choose(h, if what == CHOOSE_CLIP { CLIP } else { RECORD });
    }
    STATE.with_borrow_mut(|s| {
        if let Some(s) = s {
            act(h, s, what);
        }
    });
}

unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        WM_HOTKEY => with(h, w.0),
        WM_TRAY if matches!(l.0 as u32, WM_RBUTTONUP | WM_LBUTTONUP) => {
            let r = menu(h);
            if r > 0 {
                with(h, r);
            }
        }
        WM_NOTE => show(h, &Box::from_raw(l.0 as *mut Note)),
        WM_TIMER => {
            let e = STATE.with_borrow_mut(|s| {
                let s = s.as_mut()?;
                let e = s.engine.error()?;
                (!std::mem::replace(&mut s.told_error, true)).then_some(e)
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
    let Some(hk) = STATE.with_borrow(|s| s.as_ref().map(|s| s.config.hotkeys.clone())) else { return };
    let mut taken = Vec::new();
    for (id, k) in [(CLIP, hk.clip), (RECORD, hk.record)] {
        unsafe {
            let _ = UnregisterHotKey(Some(h), id as i32);
            if let Some((m, v)) = key_codes(&k) {
                if RegisterHotKey(Some(h), id as i32, HOT_KEY_MODIFIERS(m), v).is_err() {
                    taken.push(k);
                }
            }
        }
    }
    if !taken.is_empty() {
        let text = format!("{}: {}", taken.join(", "), t("ya lo usa otro programa. Elige otro en el menú del icono.", "already in use by another program. Choose another one from the icon menu."));
        show(h, &Note { title: t("Atajo ocupado", "Hotkey taken").into(), text, sound: false });
    }
}

fn choose(h: HWND, which: usize) {
    if CHOOSING.with_borrow(|c| c.is_some()) {
        return;
    }
    unsafe {
        // mientras se elige, los atajos actuales no deben dispararse
        for id in [CLIP, RECORD] {
            let _ = UnregisterHotKey(Some(h), id as i32);
        }
        let dpi = windows::Win32::UI::HiDpi::GetDpiForSystem() as i32;
        let (w, hh) = (460 * dpi / 96, 190 * dpi / 96);
        let (x, y) = ((GetSystemMetrics(SM_CXSCREEN) - w) / 2, (GetSystemMetrics(SM_CYSCREEN) - hh) / 2);
        let r = CreateWindowExW(WS_EX_TOPMOST | WS_EX_DLGMODALFRAME, w!("ClipdatKeys"), w!("Clipdat"), WS_POPUP | WS_CAPTION | WS_SYSMENU, x, y, w, hh, Some(h), None, None, None);
        match r {
            Ok(k) => {
                CHOOSING.set(Some((k, which, String::new())));
                let _ = ShowWindow(k, SW_SHOW);
                let _ = SetForegroundWindow(k);
            }
            Err(_) => register(h),
        }
    }
}

fn down(k: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(k.0 as i32) < 0 }
}

/// Guarda el atajo elegido (None = sin atajo) sin pisar lo que se haya cambiado a mano en el archivo.
fn chosen(which: usize, k: Option<Hotkey>) -> std::result::Result<(), String> {
    let text = k.map(|k| k.to_string()).unwrap_or_default();
    STATE.with_borrow_mut(|s| {
        let s = s.as_mut().ok_or("")?;
        let mut file = Config::load(&s.path)?;
        for c in [&mut file, &mut s.config] {
            let (this, other) = if which == CLIP { (&mut c.hotkeys.clip, &mut c.hotkeys.record) } else { (&mut c.hotkeys.record, &mut c.hotkeys.clip) };
            if *other == text {
                other.clear(); // la misma tecla no puede hacer las dos cosas
            }
            *this = text.clone();
        }
        std::fs::write(&s.path, file.to_text()).map_err(|e| e.to_string())
    })
}

unsafe extern "system" fn keys_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let v = w.0 as u16;
            let which = CHOOSING.with_borrow(|c| c.as_ref().map_or(CLIP, |c| c.1));
            let key = match v {
                0x30..=0x39 | 0x41..=0x5a => Some(Key::Char(v as u8 as char)),
                0x70..=0x87 => Some(Key::F((v - 0x6f) as u8)),
                _ => None,
            };
            let result = if v == VK_ESCAPE.0 {
                Ok(())
            } else if v == VK_DELETE.0 {
                chosen(which, None)
            } else if let Some(key) = key {
                let k = Hotkey { ctrl: down(VK_CONTROL), alt: down(VK_MENU), shift: down(VK_SHIFT), win: down(VK_LWIN) || down(VK_RWIN), key };
                if k.steals_typing() {
                    Err(t("Añade Ctrl, Alt o Win: si no, no podrías escribir esa letra.", "Add Ctrl, Alt or Win, or you could not type that letter.").into())
                } else {
                    chosen(which, Some(k))
                }
            } else {
                return LRESULT(0); // aún está pulsando Ctrl, Alt...
            };
            match result {
                Ok(()) => {
                    let _ = DestroyWindow(h);
                }
                Err(e) => {
                    CHOOSING.with_borrow_mut(|c| {
                        if let Some(c) = c {
                            c.2 = e;
                        }
                    });
                    let _ = InvalidateRect(Some(h), None, true);
                }
            }
        }
        // sin esto, Alt+letra pita y abre el menú de la ventana
        WM_SYSCHAR => {}
        WM_SYSCOMMAND if w.0 & 0xfff0 == SC_KEYMENU as usize => {}
        WM_PAINT => {
            let mut p = PAINTSTRUCT::default();
            let dc = BeginPaint(h, &mut p);
            let (which, warn) = CHOOSING.with_borrow(|c| c.as_ref().map_or((CLIP, String::new()), |c| (c.1, c.2.clone())));
            let what = if which == CLIP { t("guardar un clip", "save a clip") } else { t("empezar y parar de grabar", "start and stop recording") };
            let text = format!(
                "{} {what}.\n\n{}\n\n{warn}",
                t("Pulsa las teclas que quieras para", "Press the keys you want to use to"),
                t("Supr: sin atajo     Esc: dejarlo como está", "Del: no hotkey     Esc: leave it as it is")
            );
            let mut r = RECT::default();
            let _ = GetClientRect(h, &mut r);
            let _ = InflateRect(&mut r, -r.right / 20, -r.bottom / 10);
            let mut n = NONCLIENTMETRICSW { cbSize: size_of::<NONCLIENTMETRICSW>() as u32, ..Default::default() };
            let _ = SystemParametersInfoW(SPI_GETNONCLIENTMETRICS, n.cbSize, Some(&mut n as *mut _ as _), Default::default());
            let font = CreateFontIndirectW(&n.lfMessageFont);
            let old = SelectObject(dc, font.into());
            SetBkMode(dc, TRANSPARENT);
            DrawTextW(dc, &mut text.encode_utf16().collect::<Vec<_>>(), &mut r, DT_WORDBREAK);
            SelectObject(dc, old);
            let _ = DeleteObject(font.into());
            let _ = EndPaint(h, &p);
        }
        WM_DESTROY => {
            CHOOSING.set(None);
            if let Ok(owner) = GetWindow(h, GW_OWNER) {
                register(owner);
            }
        }
        _ => return DefWindowProcW(h, m, w, l),
    }
    LRESULT(0)
}

pub fn run(c: &Config, path: &Path, first_run: bool) -> Result<()> {
    unsafe {
        let inst = GetModuleHandleW(None)?;
        let class = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst.into(), lpszClassName: w!("ClipdatTray"), ..Default::default() };
        RegisterClassW(&class);
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(keys_proc),
            hInstance: inst.into(),
            lpszClassName: w!("ClipdatKeys"),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hbrBackground: GetSysColorBrush(COLOR_WINDOW),
            ..Default::default()
        });
        let h = CreateWindowExW(Default::default(), class.lpszClassName, w!("Clipdat"), WS_OVERLAPPED, 0, 0, 0, 0, None, None, Some(inst.into()), None)?;
        let engine = Arc::new(Engine::start(c, false));
        STATE.set(Some(State { engine, config: c.clone(), path: path.into(), told_error: false }));
        add_icon(h);
        register(h);
        if first_run {
            choose(h, CLIP);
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
