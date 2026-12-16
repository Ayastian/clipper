# Clipper

Buffer de repetición liviano para Windows. Graba continuamente los últimos N segundos
de un monitor (video + audio del sistema) en memoria y, al apretar **Alt+F10**, los guarda
como MP4 y muestra un aviso en la esquina.

Todo el video se procesa en la GPU, sin pasar los frames por la CPU:

```
Windows.Graphics.Capture ──► textura BGRA ──► D3D11 Video Processor (BGRA→NV12, escala)
        ──► encoder de hardware vía Media Foundation (AMF en AMD) ──► buffer circular en RAM
WASAPI loopback ──► PCM 48 kHz ──► AAC (MFT de Windows) ──► buffer circular en RAM
Alt+F10 ──► snapshot del buffer ──► MP4 (Sink Writer de MF, sin recodificar)
```

El buffer guarda paquetes **ya comprimidos**, así que la RAM es ≈ `bitrate × segundos`
(30 s a 15 Mbps ≈ 60 MB). El video va en VBR con pico 2×: en escenas muy movidas usa más
bits (y más RAM, hasta ~120 MB por 30 s) para no perder calidad; `max_buffer_mb` pone el
tope absoluto. Guardar un clip tarda ~100 ms porque no se recodifica nada.

## Uso

- `cargo build --release` → `target\release\clipper.exe` (~0,5 MB, sin dependencias externas).
- Al iniciar aparece un ícono en la bandeja:
  - **Alt+F10** o *Guardar clip*: guarda los últimos N segundos.
  - Doble clic: abre la carpeta de clips.
  - *Editar configuración*: abre `config.toml` (reiniciar para aplicar).
- Log: `%APPDATA%\Clipper\clipper.log`.

## Configuración (`%APPDATA%\Clipper\config.toml`)

| Clave | Default | Descripción |
|---|---|---|
| `buffer_seconds` | 30 | Segundos hacia atrás (5–600) |
| `fps` | 60 | 30 o 60 |
| `codec` | `"hevc"` | `"hevc"` o `"h264"` |
| `bitrate_kbps` | 15000 | Bitrate medio del video (VBR, pico 2×) |
| `monitor` | 0 | 0 = principal; 1, 2… = monitor N |
| `output_height` | 0 | 0 = nativa; ej. 1080 para escalar |
| `capture_cursor` | true | |
| `audio` | true | Audio del sistema (salida por defecto) |
| `audio_bitrate_kbps` | 192 | 96/128/160/192 |
| `output_dir` | `V:\Videos` | |
| `max_buffer_mb` | 1024 | Tope de RAM del buffer; si se supera se acorta la ventana |

## Pendiente

- Selector de ventana además de monitor y UI de configuración (egui).
- AV1 (la RX 9070 XT lo soporta).
- Micrófono, hotkey configurable, autoarranque.
