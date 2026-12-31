//! Lo que la ventana necesita de Windows: hablar con el motor, miniaturas, papelera, fechas.
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, SIZE, SYSTEMTIME, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LWIN, VK_RWIN};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const WM_RELOAD: u32 = WM_APP + 3;
/// wParam 1: soltar los atajos mientras se elige otro; 0: recuperarlos
pub const WM_HOLD_KEYS: u32 = WM_APP + 4;
/// wParam: QUERY_*
pub const WM_QUERY: u32 = WM_APP + 5;
/// wParam: CLIP o RECORD
pub const WM_DO: u32 = WM_APP + 6;
/// wParam: 0 PC, 1 micro; lParam: volumen * PEAK_ONE. Mientras se mueve el mando; al soltarlo se guarda
pub const WM_GAIN: u32 = WM_APP + 7;
pub const CLIP: usize = 1;
pub const RECORD: usize = 2;
pub const PEAK_ONE: f32 = 10_000.0;
pub const QUERY_MS: usize = 0;
pub const QUERY_FLAGS: usize = 1;
pub const QUERY_KB: usize = 2;
pub const QUERY_FRAMES: usize = 3;
pub const QUERY_DROPPED: usize = 4;
pub const QUERY_CPU: usize = 5;
pub const QUERY_RECORDED: usize = 6;
pub const QUERY_PEAK_PC: usize = 7;
pub const QUERY_PEAK_MIC: usize = 8;
pub const FLAG_RECORDING: isize = 1;
pub const FLAG_ERROR: isize = 2;
pub const FLAG_CLIP_TAKEN: isize = 4;
pub const FLAG_RECORD_TAKEN: isize = 8;

fn motor() -> Option<HWND> {
    unsafe { FindWindowW(w!("ClipdatTray"), None).ok() }
}

#[derive(Clone, Default, PartialEq)]
pub struct Motor {
    pub running: bool,
    pub recording: bool,
    pub error: bool,
    /// la tecla ya es de otro programa
    pub clip_taken: bool,
    pub record_taken: bool,
    pub seconds: f32,
    pub mb: f32,
    pub frames: u64,
    pub dropped: u64,
    pub cpu_ms: u64,
    pub recorded: f32,
    /// codificador y formato, o el fallo
    pub text: String,
}

fn ask(h: HWND, q: usize) -> isize {
    let mut r = 0usize;
    unsafe {
        SendMessageTimeoutW(h, WM_QUERY, WPARAM(q), LPARAM(0), SMTO_ABORTIFHUNG, 200, Some(&mut r));
    }
    r as isize
}

/// Picos de [PC, micro] desde la última vez, de 0 a 1.
pub fn peaks() -> [f32; 2] {
    motor().map_or([0.0; 2], |h| [QUERY_PEAK_PC, QUERY_PEAK_MIC].map(|q| ask(h, q) as f32 / PEAK_ONE))
}

pub fn status() -> Motor {
    let Some(h) = motor() else { return Motor::default() };
    let ask = |q| ask(h, q);
    let flags = ask(QUERY_FLAGS);
    let mut b = [0u16; 512];
    let n = unsafe { GetWindowTextW(h, &mut b) } as usize;
    Motor {
        running: true,
        recording: flags & FLAG_RECORDING != 0,
        error: flags & FLAG_ERROR != 0,
        clip_taken: flags & FLAG_CLIP_TAKEN != 0,
        record_taken: flags & FLAG_RECORD_TAKEN != 0,
        seconds: ask(QUERY_MS) as f32 / 1000.0,
        mb: ask(QUERY_KB) as f32 / 1024.0,
        frames: ask(QUERY_FRAMES) as u64,
        dropped: ask(QUERY_DROPPED) as u64,
        cpu_ms: ask(QUERY_CPU) as u64,
        recorded: ask(QUERY_RECORDED) as f32 / 1000.0,
        text: String::from_utf16_lossy(&b[..n]),
    }
}

pub fn set_gain(which: usize, gain: f32) {
    if let Some(h) = motor() {
        unsafe {
            let _ = PostMessageW(Some(h), WM_GAIN, WPARAM(which), LPARAM((gain * PEAK_ONE) as isize));
        }
    }
}

pub fn tell(msg: u32, w: usize) {
    if let Some(h) = motor() {
        unsafe {
            let _ = PostMessageW(Some(h), msg, WPARAM(w), LPARAM(0));
        }
    }
}

pub fn start_motor(config: &Path) -> std::io::Result<()> {
    std::process::Command::new(std::env::current_exe()?).arg("--config").arg(config).spawn().map(|_| ())
}

/// Si la ventana ya está abierta, la trae delante.
pub fn show_open_window() -> bool {
    unsafe {
        let Ok(h) = FindWindowW(w!("Window Class"), w!("Clipdat")) else { return false };
        if IsIconic(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        }
        let _ = SetForegroundWindow(h);
        true
    }
}

pub fn win_key() -> bool {
    unsafe { GetAsyncKeyState(VK_LWIN.0 as i32) < 0 || GetAsyncKeyState(VK_RWIN.0 as i32) < 0 }
}

pub fn open(p: &Path) {
    unsafe {
        ShellExecuteW(None, w!("open"), &HSTRING::from(p.as_os_str()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
    }
}

pub fn reveal(p: &Path) {
    use std::os::windows::process::CommandExt;
    let _ = std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{}\"", p.display())).spawn();
}

/// A la papelera, nunca borrado directo: si el disco no tiene papelera, Windows pregunta.
pub fn trash(p: &Path) -> Result<(), String> {
    let mut from: Vec<u16> = p.as_os_str().to_string_lossy().encode_utf16().collect();
    from.extend([0, 0]);
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI | FOF_WANTNUKEWARNING).0 as u16,
        ..Default::default()
    };
    let r = unsafe { SHFileOperationW(&mut op) };
    if r == 0 && !op.fAnyOperationsAborted.as_bool() && !p.exists() {
        Ok(())
    } else {
        Err(super::t("Windows no ha dejado borrarlo. ¿Está abierto en otro programa?", "Windows would not delete it. Is it open in another program?").into())
    }
}

/// Miniatura de Windows en RGBA. None si no sabe hacerla.
pub fn thumbnail(p: &Path, w: i32, h: i32) -> Option<(usize, usize, Vec<u8>)> {
    unsafe {
        let f: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(p.as_os_str()), None).ok()?;
        let bmp = f.GetImage(SIZE { cx: w, cy: h }, SIIGBF_THUMBNAILONLY).ok()?;
        let mut b = BITMAP::default();
        GetObjectW(bmp.into(), size_of::<BITMAP>() as i32, Some(&mut b as *mut _ as _));
        let (w, h) = (b.bmWidth, b.bmHeight);
        let mut px = vec![0u8; (w * h * 4).max(0) as usize];
        let mut i = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() },
            ..Default::default()
        };
        let dc = CreateCompatibleDC(None);
        let n = GetDIBits(dc, bmp, 0, h as u32, Some(px.as_mut_ptr() as _), &mut i, DIB_RGB_COLORS);
        let _ = DeleteDC(dc);
        let _ = DeleteObject(bmp.into());
        if n == 0 {
            return None;
        }
        for c in px.chunks_exact_mut(4) {
            c.swap(0, 2);
            c[3] = 255;
        }
        Some((w as usize, h as usize, px))
    }
}

/// (año, mes, día, hora, minuto) en la hora del PC
pub fn local(t: SystemTime) -> (u16, u16, u16, u16, u16) {
    let n = t.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_nanos() / 100) as u64 + 116_444_736_000_000_000;
    let f = windows::Win32::Foundation::FILETIME { dwLowDateTime: n as u32, dwHighDateTime: (n >> 32) as u32 };
    let (mut u, mut l) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        let _ = FileTimeToSystemTime(&f, &mut u);
        let _ = SystemTimeToTzSpecificLocalTime(None, &u, &mut l);
    }
    (l.wYear, l.wMonth, l.wDay, l.wHour, l.wMinute)
}

/// Pantallas en el mismo orden que usa el motor.
pub fn screens() -> Vec<String> {
    super::gpu::monitors()
        .into_iter()
        .enumerate()
        .map(|(i, m)| {
            let mut x = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            unsafe {
                let _ = GetMonitorInfoW(m, &mut x);
            }
            let r = x.rcMonitor;
            let main = if x.dwFlags & 1 != 0 { super::t(" (principal)", " (main)") } else { "" };
            format!("{}: {}x{}{main}", i + 1, r.right - r.left, r.bottom - r.top)
        })
        .collect()
}

pub fn fonts() -> PathBuf {
    PathBuf::from(std::env::var_os("WINDIR").unwrap_or("C:\\Windows".into())).join("Fonts")
}
