# Clipper

Buffer de repetición liviano para Windows. Graba continuamente los últimos N segundos
de un monitor o de una ventana (video + audio del sistema y/o micrófono) en memoria y, al apretar **Alt+F10**, los guarda
como MP4 y muestra un aviso en la esquina.

Todo el video se procesa en la GPU, sin pasar los frames por la CPU:

```
Windows.Graphics.Capture ──► textura BGRA ──► D3D11 Video Processor (BGRA→NV12, escala)
        ──► encoder de hardware vía Media Foundation (AMF en AMD) ──► buffer circular en RAM
WASAPI loopback ─────────────────────────┐
WASAPI micrófono ──► RNNoise (opcional) ──┴► mezcla 48 kHz ──► AAC (MFT de Windows) ──► buffer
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

- `cargo build --release` → `target\release\clipper.exe` (~1,7 MB, sin DLLs externas; el grueso son los pesos
  del modelo RNNoise). `build.rs` embebe un manifest con Common Controls v6 y el icono.
- Icono: `assets/clipper.ico` (16–256 px), generado por `python -I assets/make_icon.py` (solo
  biblioteca estándar). `build.rs` lo convierte a un `.res` y lo pasa al linker, sin `rc.exe`.
- Al iniciar aparece un ícono en la bandeja:
  - **Alt+F10** o *Guardar clip*: guarda los últimos N segundos.
  - Doble clic o *Configuración…*: abre la ventana de configuración.
  - *Abrir carpeta de clips*.
- Log: `%APPDATA%\Clipper\clipper.log`.

## Ventana de configuración

Dibujada con Direct2D + DirectWrite (sin controles estándar): tarjetas, controles
segmentados con selector deslizante, switches animados, steppers y medidor de RAM, en oscuro
y con la barra de título del mismo color que el fondo. Fábricas, render target y fuentes se
crean al abrirla y se liberan al cerrarla, así que cerrada no consume nada (las DLL de
D2D/DWrite quedan mapeadas, sin CPU). Permite elegir:

- **Fuente:** monitores y ventanas abiertas (menú desplegable, se actualiza al abrirlo).
- **Resolución** (nativa / 1080p / 720p), **FPS** (30/60) y **codec** (HEVC / H.264 / AV1;
  AV1 aparece solo si hay un encoder AV1 de hardware).
- **Calidad:** Baja 6 / Media 10 / Alta 15 / Muy alta 25 Mbps, y **bitrate** con los valores
  típicos 6 / 10 / 15 / 20 / 25 / 35 / 50 Mbps (las dos filas se marcan juntas; un valor puesto
  a mano en el TOML aparece como opción extra).
- **Segundos atrás** (15/30/60/120 o exacto con el stepper: ± 5 s, Shift = ×5, rueda del
  mouse, se repite manteniendo apretado) y **carpeta** de salida.
- **Audio:** sistema, micrófono y supresión de ruido, cada uno con su switch.
- Muestra la **RAM estimada** del buffer (bitrate medio y pico VBR contra `max_buffer_mb`).
- Enter guarda, Esc cierra.

## Audio y micrófono

El audio del sistema (loopback) y el micrófono predeterminado se capturan con WASAPI, se
pasan a estéreo 48 kHz y se **mezclan en una sola pista AAC** (se reproduce en cualquier
lado). La mezcla avanza al ritmo del reloj, 50 ms detrás: una entrada que no entrega nada
aporta silencio y, si una acumula de más por deriva de relojes, se descarta lo viejo.

**Supresión de ruido:** RNNoise (crate `nnnoiseless`, Rust puro, mismo modelo que el filtro
de OBS) sobre el micrófono, en frames de 10 ms. Quita ventilador, clics y tecleo. Cuesta
~2,5 % de un núcleo; en una prueba sin hablar, el ruido de fondo pasó de −31,7 dB a −69,4 dB.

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
| `microphone` | false | Micrófono predeterminado, mezclado en la misma pista |
| `mic_noise_suppression` | true | RNNoise sobre el micrófono |
| `mic_gain` | 1.0 | Volumen del micrófono en la mezcla (0–4) |
| `audio_bitrate_kbps` | 192 | 96/128/160/192 |
| `output_dir` | `V:\Videos` | |
| `max_buffer_mb` | 1024 | Tope de RAM del buffer; si se supera se acorta la ventana |

## Pendiente

- Elegir dispositivo de micrófono (hoy usa el predeterminado), hotkey configurable, autoarranque.
- Opción de capturar solo el área cliente de la ventana (hoy incluye la barra de título).
