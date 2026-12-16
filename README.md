# Clipper

Buffer de repeticiÃ³n liviano para Windows. Graba continuamente los Ãºltimos N segundos
de un monitor (video + audio del sistema) en memoria y, al apretar **Alt+F10**, los guarda
como MP4 y muestra un aviso en la esquina.

Todo el video se procesa en la GPU, sin pasar los frames por la CPU:

```
Windows.Graphics.Capture â”€â”€â–º textura BGRA â”€â”€â–º D3D11 Video Processor (BGRAâ†’NV12, escala)
        â”€â”€â–º encoder de hardware vÃ­a Media Foundation (AMF en AMD) â”€â”€â–º buffer circular en RAM
WASAPI loopback â”€â”€â–º PCM 48 kHz â”€â”€â–º AAC (MFT de Windows) â”€â”€â–º buffer circular en RAM
Alt+F10 â”€â”€â–º snapshot del buffer â”€â”€â–º MP4 (Sink Writer de MF, sin recodificar)
```

El buffer guarda paquetes **ya comprimidos**, asÃ­ que la RAM es â‰ˆ `bitrate Ã— segundos`
(30 s a 15 Mbps â‰ˆ 60 MB). Guardar un clip tarda ~100 ms porque no se recodifica nada.

## Uso

- `cargo build --release` â†’ `target\release\clipper.exe` (~0,5 MB, sin dependencias externas).
- Al iniciar aparece un Ã­cono en la bandeja:
  - **Alt+F10** o *Guardar clip*: guarda los Ãºltimos N segundos.
  - Doble clic: abre la carpeta de clips.
  - *Editar configuraciÃ³n*: abre `config.toml` (reiniciar para aplicar).
- Log: `%APPDATA%\Clipper\clipper.log`.

## ConfiguraciÃ³n (`%APPDATA%\Clipper\config.toml`)

| Clave | Default | DescripciÃ³n |
|---|---|---|
| `buffer_seconds` | 30 | Segundos hacia atrÃ¡s (5â€“600) |
| `fps` | 60 | 30 o 60 |
| `codec` | `"hevc"` | `"hevc"` o `"h264"` |
| `bitrate_kbps` | 15000 | Bitrate CBR del video |
| `monitor` | 0 | 0 = principal; 1, 2â€¦ = monitor N |
| `output_height` | 0 | 0 = nativa; ej. 1080 para escalar |
| `capture_cursor` | true | |
| `audio` | true | Audio del sistema (salida por defecto) |
| `audio_bitrate_kbps` | 192 | 96/128/160/192 |
| `output_dir` | `V:\Videos` | |
| `max_buffer_mb` | 1024 | Tope de RAM del buffer; si se supera se acorta la ventana |

## Pendiente

- Selector de ventana ademÃ¡s de monitor y UI de configuraciÃ³n (egui).
- AV1 (la RX 9070 XT lo soporta).
- MicrÃ³fono, hotkey configurable, autoarranque.
