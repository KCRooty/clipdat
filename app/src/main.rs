#![cfg_attr(windows, windows_subsystem = "windows")]
//! Clipdat: guarda los últimos segundos de lo que estabas jugando.
//! Sin argumentos: se queda en la bandeja. `clipdat --test 10 [--pattern]`: graba 10 s, guarda el clip y dice cuánto ha gastado.

#[cfg(windows)]
mod ui;
#[cfg(windows)]
mod win;

#[cfg(windows)]
fn main() {
    std::process::exit(win::main());
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Clipdat: la captura en Linux (PipeWire + VAAPI/NVENC) aún no está hecha.");
    std::process::exit(1);
}
