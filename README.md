# Clipdat

Guarda los últimos segundos de lo que estabas jugando. Sin cuenta, sin telemetría, sin red social y sin marca de agua: el programa no se conecta a internet.

Estado: versión de prueba (0.2.0). Funciona en Windows. En Linux solo está la parte común; falta la captura.

## Qué hace ya (Windows)

- Mantiene en RAM los últimos segundos (60 de fábrica) y los guarda en MP4 al pulsar tu atajo.
- Graba partidas largas directamente en disco.
- Comprime con el chip de vídeo de la gráfica (NVIDIA, AMD o Intel), en H.264 o H.265 (HEVC).
- Sonido del PC y del micro, juntos o en pistas separadas.
- Ventana con la distribución de OBS Studio: clips con miniatura, juegos, mezclador de audio en vivo, controles y barra de estado.
- Editor: corta el inicio y el final viendo el vídeo, y guarda el corte como clip nuevo o en lugar del original, que va a la papelera. No recomprime, así que no pierde calidad.
- Colores a tu gusto: nueve paletas de serie y cada color editable. Las tuyas se guardan y se comparten como texto.
- Icono en la bandeja, avisos, español e inglés.
- Sigue grabando si se apaga un monitor, cambia la resolución o cambias de auriculares.

No viene con ningún atajo puesto: la primera vez se abren los ajustes para que elijas el que quieras.

La ventana es un proceso aparte: al cerrarla deja de gastar y Clipdat sigue guardando en segundo plano.

## Instalar

Descarga el zip de [Releases](https://github.com/KCRooty/clipdat/releases), descomprímelo donde quieras y abre `clipdat.exe`. No instala nada. Hace falta Windows 10 2004 o posterior y una gráfica con codificador de vídeo.

El exe no está firmado: Windows puede avisar la primera vez que lo abras.

## Cortar un clip

Elige el clip y pulsa Editar. Arrastra los extremos de la línea de tiempo, o usa el teclado:

| Tecla | Qué hace |
|---|---|
| Espacio | Reproducir y parar |
| Flechas, con Mayús | Un fotograma, un segundo |
| I / O | Empezar aquí / acabar aquí |
| Inicio / Fin | Ir al principio / al final del corte |
| Esc | Volver sin guardar |

El final es exacto. El inicio cae en el punto de corte más cercano, las rayas de la línea: hay uno por segundo (cada dos en los clips hechos con la 0.1.0).

Para ver clips en H.265 dentro del editor, Windows necesita su extensión de vídeo HEVC. Sin ella se pueden cortar igual, pero a ciegas.

## Ajustes

Botón Ajustes de la ventana o del icono. También se pueden cambiar a mano: es un archivo de texto, `%APPDATA%\Clipdat\clipdat.toml`. Si pones un `clipdat.toml` al lado del exe, usa ese.

## Compilar

    cargo build --release
    cargo test

`publicar.ps1` hace el zip de las versiones.

Para probar cambios sin esperar a la optimización final: `cargo build --profile rapido`.

`clipdat --test 10` captura 10 segundos, guarda el clip y dice cuánta RAM y CPU ha gastado. Con `--pattern` usa una imagen de prueba en lugar de la pantalla y con `--record` prueba también la grabación larga.

## Cómo está hecho

- `core`: búfer, escritor de MP4, recorte y ajustes. No usa nada del sistema operativo.
- `app/src/ui`: la ventana (egui). Las reglas de diseño están en `DESIGN.md`.
- `app/src/win`: captura (Windows.Graphics.Capture), conversión y codificación (Direct3D 11 y Media Foundation), sonido (WASAPI) y bandeja.

Los fotogramas no salen de la gráfica hasta que están comprimidos.

## Paletas

En Ajustes > Apariencia, «Copiar paleta» la deja en el portapapeles así, lista para pasársela a alguien:

    name = "Static Forge"

    [colors]
    window = "#15131C"
    panel = "#1F1C2A"
    accent = "#5E45D6"

Los colores que falten salen de Yami. Si una combinación cuesta de leer, los ajustes lo avisan.

## Licencia

GPL-3.0-or-later. Static Forge.

Algunas paletas siguen los colores de OBS Studio y de Soundpad. Clipdat no tiene relación con ninguno de los dos.
