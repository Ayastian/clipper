# Clipper

Buffer de repetición liviano para Windows. Graba continuamente los últimos N segundos
de un monitor o de una ventana (video + audio del sistema) en memoria y, al apretar **Alt+F10**, los guarda
como MP4 y muestra un aviso en la esquina.

Todo el video se procesa en la GPU, sin pasar los frames por la CPU:

```
Windows.Graphics.Capture ──► textura BGRA ──► D3D11 Video Processor (BGRA→NV12, escala)
        ──► encoder de hardware vía Media Foundation (AMF en AMD) ──► buffer circular en RAM
WASAPI loopback ──► PCM 48 kHz ──► AAC (MFT de Windows) ──► buffer circular en RAM
Alt+F10 ──► snapshot del buffer ──► MP4 (Sink Writer de MF, sin recodificar)
```

Hilos: `ui` (bandeja, hotkey, aviso y ventana de configuración, todo en un solo bucle de
mensajes), `control` (dueño del pipeline: guarda clips y lo reinicia al cambiar la config),
`video` y `audio`.

El buffer guarda paquetes **ya comprimidos**, así que la RAM es ≈ `bitrate × segundos`
(30 s a 15 Mbps ≈ 60 MB). El video va en VBR con pico 2×: en escenas muy movidas usa más
bits (y más RAM, hasta ~120 MB por 30 s) para no perder calidad; `max_buffer_mb` pone el
tope absoluto. Guardar un clip tarda ~100 ms porque no se recodifica nada.

## Uso

- `cargo build --release` → `target\release\clipper.exe` (~0,6 MB, sin dependencias externas).
  `build.rs` embebe un manifest con Common Controls v6 (estilos visuales y temas oscuros).
- Al iniciar aparece un ícono en la bandeja:
  - **Alt+F10** o *Guardar clip*: guarda los últimos N segundos.
  - Doble clic o *Configuración…*: abre la ventana de configuración.
  - *Abrir carpeta de clips*.
- Log: `%APPDATA%\Clipper\clipper.log`.

## Ventana de configuración

Win32 nativo (combobox, edit, botones) en modo oscuro, con la misma estética del aviso.
Solo existe mientras está abierta: se crea al abrirla y se destruye al cerrarla, así que
cerrada no consume nada. Permite elegir:

- **Fuente:** monitores y ventanas abiertas (↻ refresca la lista).
- **Resolución** (nativa / 1080p / 720p), **FPS** (30/60) y **codec** (HEVC / H.264 / AV1;
  AV1 aparece solo si hay un encoder AV1 de hardware).
- **Calidad:** Baja 6 / Media 10 / Alta 15 / Muy alta 25 Mbps, o bitrate manual.
- **Segundos atrás** (15/30/60/120 o personalizado), **audio** sí/no y **carpeta** de salida.
- Muestra la **RAM estimada** del buffer (bitrate medio y pico VBR).

Al *Guardar*, la config se aplica **en caliente**: el hilo de control detiene la captura,
el encoder y el audio, vacía el buffer y vuelve a arrancar (~300 ms) sin cerrar la app. Solo
escribe el TOML si arranca bien; si falla (ej. un codec no soportado), vuelve a la config
anterior y lo avisa.

### Captura de ventana

- La ventana se recuerda por ejecutable y título (`window_exe` / `window_title`); al arrancar
  se busca la del mismo ejecutable, preferentemente con el mismo título.
- Si cambia de tamaño, se recrea el frame pool y la imagen se escala al tamaño fijo del
  encoder (el que tenía al empezar) manteniendo la proporción, con bandas negras.
- Si se cierra, se sigue grabando el último frame (lo que ya está en el buffer se puede
  guardar, ej. si el juego se colgó) y cada 2 s se busca de nuevo; al reaparecer se reinicia la
  captura. Si al iniciar no existe, se graba el monitor principal hasta que aparezca.

## Configuración (`%APPDATA%\Clipper\config.toml`)

| Clave | Default | Descripción |
|---|---|---|
| `buffer_seconds` | 30 | Segundos hacia atrás (5–600) |
| `fps` | 60 | 30 o 60 |
| `codec` | `"hevc"` | `"hevc"`, `"h264"` o `"av1"` |
| `bitrate_kbps` | 15000 | Bitrate medio del video (VBR, pico 2×) |
| `source` | `"monitor"` | `"monitor"` o `"window"` |
| `monitor` | 0 | 0 = principal; 1, 2… = monitor N |
| `window_exe` | `""` | Ejecutable de la ventana a capturar (ej. `"game.exe"`) |
| `window_title` | `""` | Título de la ventana (desempata si el ejecutable tiene varias) |
| `output_height` | 0 | 0 = nativa; ej. 1080 para escalar |
| `capture_cursor` | true | |
| `audio` | true | Audio del sistema (salida por defecto) |
| `audio_bitrate_kbps` | 192 | 96/128/160/192 |
| `output_dir` | `V:\Videos` | |
| `max_buffer_mb` | 1024 | Tope de RAM del buffer; si se supera se acorta la ventana |

## Pendiente

- Micrófono, hotkey configurable, autoarranque.
- Opción de capturar solo el área cliente de la ventana (hoy incluye la barra de título).
