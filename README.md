# Clipdat

Guarda los últimos segundos de lo que estabas jugando. Sin cuenta, sin telemetría, sin red social y sin marca de agua: el programa no se conecta a internet.

Estado: base (0.0.1). Funciona en Windows. En Linux solo está la parte común; falta la captura.

## Qué hace ya (Windows)

- Mantiene en RAM los últimos segundos (60 de fábrica) y los guarda en MP4 al pulsar tu atajo.
- Graba partidas largas directamente en disco.
- Comprime con el chip de vídeo de la gráfica (NVIDIA, AMD o Intel), en HEVC o H.264.
- Sonido del PC y del micro, juntos o en pistas separadas.
- Icono en la bandeja, avisos, español e inglés.
- Sigue grabando si se apaga un monitor, cambia la resolución o cambias de auriculares.

No viene con ningún atajo puesto: la primera vez te pide que pulses el que quieras. Se cambia en el menú del icono.

## Ajustes

Menú del icono > Ajustes. Es un archivo de texto, `%APPDATA%\Clipdat\clipdat.toml`. Si pones un `clipdat.toml` al lado del exe, usa ese.

## Compilar

    cargo build --release
    cargo test

Para probar cambios sin esperar a la optimización final: `cargo build --profile rapido`.

`clipdat --test 10` captura 10 segundos, guarda el clip y dice cuánta RAM y CPU ha gastado. Con `--pattern` usa una imagen de prueba en lugar de la pantalla y con `--record` prueba también la grabación larga.

## Cómo está hecho

- `core`: búfer, escritor de MP4 y ajustes. No usa nada del sistema operativo.
- `app/src/win`: captura (Windows.Graphics.Capture), conversión y codificación (Direct3D 11 y Media Foundation), sonido (WASAPI) y bandeja.

Los fotogramas no salen de la gráfica hasta que están comprimidos.

## Licencia

GPL-3.0-or-later. Static Forge.
