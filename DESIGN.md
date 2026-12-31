# Clipdat · Dirección de diseño

> La interfaz se basa en OBS Studio. Colores y medidas, del tema Yami.

Lectura: herramienta de escritorio para quien ya usa OBS. ENERGY 1 / RHYTHM 1 / MOTION 1.

## Distribución

- **Arriba**, donde OBS pone la vista previa: la biblioteca de clips, sobre el fondo más oscuro.
- **Abajo**, paneles con título: Juegos, Clip, Mezclador de audio y Controles.
- **Editor**: ocupa el sitio de la biblioteca y los paneles; vídeo arriba, y un panel Cortar con la línea de tiempo. Las rayas marcan dónde puede empezar un corte.
- **Al pie**, barra de estado: avisos, fotogramas perdidos, REC, CPU y fps.
- **Ajustes**: categorías a la izquierda, grupos a la derecha y Aceptar, Cancelar y Aplicar abajo.

Lo propio de Clipdat es la **regla de tiempo** del panel de Controles: marcas que enseñan cuántos segundos hay guardados en memoria.

## Color

Todos se pueden cambiar (`core/src/palette.rs`). Estos son los de fábrica. El color al pasar, las líneas y el foco se calculan a partir de ellos, y el texto sobre el acento es blanco o negro, lo que mejor se lea. Las paletas de serie tienen que pasar el test de contraste (4,5:1).

| Rol | Valor |
|---|---|
| Ventana / paneles / biblioteca | `#1D1F26` / `#272A33` / `#13141A` |
| Título de panel y borde | `#323540` / `#3C404D` |
| Botones | `#3C404D` |
| Elegido, activo, botón principal | `#284CB8` |
| Texto / secundario | `#FFFFFF` / `#B4B4B4` (OBS usa `#969696`, que no llega al contraste mínimo sobre los títulos) |
| Medidores | verde hasta -20 dB, amarillo hasta -9, rojo desde ahí |

## Forma y letra

Segoe UI. Radio de 4 px. Sin sombras, brillos ni degradados.

## Pendiente

Icono: el cuadrado con marcas es provisional.
