//! Lo que Clipdat comparte entre Windows y Linux. Aquí no entra ninguna API del sistema.
pub mod config;
pub mod mp4;
pub mod palette;
pub mod ring;
pub mod trim;

use std::sync::Arc;

/// Unidad de tiempo de todo el programa: 100 ns (la del reloj de Windows). En Linux se convierte al entrar.
pub const SECOND: i64 = 10_000_000;

/// Un fotograma o bloque de sonido ya comprimido. Clonarlo no copia los datos.
#[derive(Clone, Debug)]
pub struct Packet {
    pub data: Arc<[u8]>,
    pub pts: i64,
    pub key: bool,
}
