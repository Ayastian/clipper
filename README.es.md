<p align="center">
  <img src="assets/logo.png" width="112" alt="Logo de Clipper">
</p>

<h1 align="center">Clipper</h1>

<p align="center">
  <b>Buffer de repetición liviano para Windows.</b><br>
  Siempre está grabando los últimos segundos. Un atajo los guarda como MP4.
</p>

<p align="center">
  <a href="https://github.com/Ayastian/clipper/releases/latest"><img src="https://img.shields.io/github/v/release/Ayastian/clipper?color=78c850&label=descargar" alt="Última versión"></a>
  <img src="https://img.shields.io/badge/plataforma-Windows%2010%20%7C%2011-1d1d23" alt="Windows 10 | 11">
  <a href="LICENSE"><img src="https://img.shields.io/badge/licencia-MIT-1d1d23" alt="Licencia MIT"></a>
  <img src="https://img.shields.io/badge/hecho%20con-asistencia%20de%20IA-1d1d23" alt="Hecho con asistencia de IA">
</p>

<p align="center">
  <a href="README.md">English</a> · Español
</p>

<p align="center">
  <img src="docs/settings-es.png" width="760" alt="Ventana de configuración de Clipper">
</p>

Clipper guarda en memoria los últimos N segundos de la pantalla (un monitor o una ventana),
junto con el audio del sistema y el micrófono. Al apretar **Alt+F10** (o el atajo que elijas)
esos segundos se escriben como MP4 en unos 100 ms. Está pensado para clipear juegos sin tener
una suite de grabación completa corriendo de fondo.

## Características

- **Video solo por GPU.** Windows.Graphics.Capture → D3D11 → encoder de hardware (AMD AMF,
  NVIDIA NVENC, Intel Quick Sync) vía Media Foundation. Los frames nunca pasan por la CPU.
- **HEVC, H.264 o AV1** (AV1 aparece solo si tu GPU lo codifica), 30/60 fps y salida nativa,
  1080p o 720p.
- **Captura de monitor o de ventana.** La ventana se puede redimensionar (se agregan bandas
  negras) o cerrar: Clipper conserva el buffer y la retoma cuando vuelve a abrirse.
- **Audio del sistema + micrófono** mezclados en una pista AAC, cada uno con su switch.
- **Audio por app.** Elige qué apps se graban (por ejemplo el juego y Discord, pero no tu
  música) en una ventana tipo mezclador. Cada app se recuerda, aunque esté cerrada.
- **Supresión de ruido RNNoise** en el micrófono: saca clics, tecleo y ventilador por
  alrededor del 2 % de un núcleo.
- **Liviano.** Un solo exe de ~1,8 MB sin dependencias. El buffer guarda paquetes ya
  comprimidos: 30 s a 15 Mbps ocupan unos 60 MB de RAM.
- **Configuración en caliente.** Los cambios se aplican en ~300 ms sin reiniciar la app, y la
  ventana de configuración solo existe mientras está abierta.
- **Atajo configurable** e interfaz en **español / inglés**.
- **Actualizaciones automáticas** (opcionales): busca en GitHub al iniciar, verifica el
  SHA-256 del instalador y se actualiza solo.

## Instalación

Descarga desde la [última versión](https://github.com/Ayastian/clipper/releases/latest):

| Archivo | Qué es |
|---|---|
| `Clipper-Setup-x.y.z.exe` | Instalador (no pide administrador). Permite elegir el idioma, iniciar con Windows y crear un acceso directo en el escritorio. |
| `Clipper-x.y.z-portable.zip` | Solo el exe: descomprímelo donde quieras y ejecútalo. |

> [!NOTE]
> Los ejecutables todavía no están firmados, así que Windows SmartScreen puede avisar de una
> "aplicación no reconocida". Haz clic en **Más información → Ejecutar de todas formas**.
> Puedes comparar la descarga con `SHA256SUMS.txt` del release, o compilarlo tú mismo (ver
> más abajo).

### Requisitos

- Windows 10 versión 2004 (build 19041) o posterior, o Windows 11, de 64 bits.
- Una GPU con encoder de video por hardware que su driver exponga a Media Foundation: AMD
  Radeon (VCN), NVIDIA GeForce serie GTX 900 o posterior (NVENC), o Intel HD/UHD/Arc (Quick Sync).
  - HEVC requiere una GPU que lo codifique (más o menos de 2016 en adelante). Si la tuya no
    puede, usa H.264.
  - AV1 requiere una GPU reciente: Radeon RX 7000+, GeForce RTX 40+ o Intel Arc.
- Se desarrolló y probó en una AMD Radeon RX 9070 XT. NVIDIA e Intel usan el mismo camino
  de Media Foundation pero todavía no se probaron. Se agradecen los reportes.

## Uso

Clipper vive en la bandeja del sistema.

- **Alt+F10** (o *Guardar clip* en el menú de la bandeja) guarda los últimos N segundos en la
  carpeta de clips (por defecto `Videos\Clipper`). Un aviso chico lo confirma.
- **Doble clic** en el icono, o *Configuración…*, para cambiar fuente, calidad, segundos,
  carpeta, audio, atajo, idioma, **iniciar con Windows** y actualizaciones. **Enter** guarda
  y **Esc** cierra.
- **Audio de apps:** el botón de ecualizador al lado de *Audio del sistema* abre una ventana
  con una columna por app. Desmarca las que no quieres en tus clips. Las apps que todavía no
  elegiste siguen la columna *Apps nuevas*, y una app desmarcada sigue sin grabarse cuando
  vuelves a abrirla. Los cambios se aplican sin reiniciar la captura.
- **Atajo:** haz clic en el campo y presiona la combinación. Puedes usar Ctrl, Alt o Win con
  cualquier tecla; F1–F24, Pausa y Bloq Despl también funcionan solas. Si otra app ya usa
  esa combinación, Clipper te avisa y mantiene la anterior.
- Log: `%APPDATA%\Clipper\clipper.log`.

### Actualizaciones

Con las **actualizaciones automáticas** activadas (vienen así por defecto, en Configuración →
General), Clipper consulta el último release de GitHub unos segundos después de iniciar. Si
hay una versión nueva, descarga el instalador, lo compara con el `SHA256SUMS.txt` del release,
lo instala en silencio y se vuelve a abrir. Lo hace solo al iniciar, cuando el buffer casi no
tiene nada, así que nunca te hace perder un clip. **Buscar ahora** (en Configuración o en la
bandeja) pregunta antes de instalar. La versión portable no se puede actualizar sola, así que
ofrece abrir la página de descarga. Clipper solo se conecta a `api.github.com` y a las
descargas del release, y no envía ningún dato tuyo.

## Configuración

Todo lo de la ventana se guarda en `%APPDATA%\Clipper\config.toml`, que también se puede
editar a mano (y después reiniciar Clipper).

| Clave | Default | Descripción |
|---|---|---|
| `buffer_seconds` | 30 | Segundos en memoria (5–600) |
| `fps` | 60 | 30 o 60 |
| `codec` | `"hevc"` | `"hevc"`, `"h264"` o `"av1"` |
| `bitrate_kbps` | 15000 | Bitrate medio del video (VBR, pico 2×) |
| `source` | `"monitor"` | `"monitor"` o `"window"` |
| `monitor` | 0 | 0 = principal; 1, 2… = monitor N |
| `window_exe` / `window_title` | `""` | Ventana a capturar, por ejecutable y después por título |
| `output_height` | 0 | 0 = nativa; ej. 1080 para escalar |
| `capture_cursor` | true | |
| `audio` | true | Audio del sistema (salida predeterminada) |
| `microphone` | false | Micrófono predeterminado, en la misma pista |
| `mic_noise_suppression` | true | RNNoise sobre el micrófono |
| `mic_gain` | 1.0 | Volumen del micrófono en la mezcla (0–4) |
| `audio_bitrate_kbps` | 192 | 96 / 128 / 160 / 192 |
| `output_dir` | `Videos\Clipper` | Dónde se guardan los clips |
| `max_buffer_mb` | 1024 | Tope de RAM del buffer. Si se alcanza, el clip guardado se acorta |
| `hotkey` | `"Alt+F10"` | ej. `"Ctrl+Shift+F9"`, `"F8"` |
| `language` | `"auto"` | `"auto"` (lo elegido al instalar y si no el idioma de Windows), `"en"` o `"es"` |
| `check_updates` | true | Buscar actualizaciones e instalarlas solas al iniciar |
| `audio_new_apps` | true | Grabar las apps que no están en `audio_apps` |
| `audio_apps` | (ninguna) | Lo elegido por app, lo escribe la ventana Audio de apps: `exe`, `name`, `path`, `record` |

## Cómo funciona

```
Windows.Graphics.Capture ─► textura BGRA ─► D3D11 Video Processor (BGRA→NV12, escala)
      ─► encoder de hardware vía Media Foundation ─► buffer circular en RAM (paquetes comprimidos)
WASAPI loopback ──────────────────────────┐
WASAPI micrófono ─► RNNoise (opcional) ───┴► mezcla 48 kHz ─► AAC (MFT de Windows) ─► buffer
Atajo ─► copia del buffer desde un keyframe ─► MP4 (Sink Writer de MF, sin recodificar)
```

Hilos: `ui` (bandeja, atajo, aviso y ventana de configuración en un solo bucle de mensajes),
`control` (dueño del pipeline: guarda clips y lo reinicia al cambiar la config), `video` y
`audio`. El video va en VBR con pico 2×, así que las escenas muy movidas reciben más bits;
`max_buffer_mb` es el tope absoluto. La ventana de configuración se dibuja con
Direct2D/DirectWrite y libera todo lo que crea al cerrarse.

Con todas las apps marcadas, el audio del sistema es un solo loopback de toda la salida. Si
dejas alguna afuera, Clipper pasa a la API de loopback por aplicación de Windows: una captura
por cada app que se graba, revisada cada segundo para sumar o quitar las apps que se abren o
cierran. Si vuelves a marcar todas, regresa al loopback único.

## Compilar

Requisitos: Rust (stable, toolchain MSVC) y el Windows SDK que viene con Visual Studio Build
Tools.

```powershell
cargo build --release            # -> target\release\clipper.exe
```

Instalador (requiere [Inno Setup 6](https://jrsoftware.org/isinfo.php)):

```powershell
iscc /DAppVersion=0.1.0 installer\clipper.iss   # -> dist\Clipper-Setup-0.1.0.exe
```

Los releases los arma GitHub Actions al subir un tag `v*` (`.github/workflows/release.yml`).
El icono lo genera `assets/make_icon.py` (solo biblioteca estándar) y `build.rs` lo embebe
junto con el manifest de Common Controls v6.

## Hecho con asistencia de IA

Clipper es un proyecto asistido por IA. La mayor parte del código la escribió Claude, de
Anthropic (con Claude Code), bajo mi dirección: yo decidí qué construir, guié el diseño,
probé cada cambio en hardware real (los clips se verifican con `ffprobe`, sin errores de
decodificación ni saltos de timestamps) y revisé los resultados. Los commits hechos así
llevan la línea `Co-Authored-By: Claude`.

Esa es parte de la razón para que sea open source: puedes leer exactamente qué hace. Igual
es un proyecto joven, así que si algo falla [abre un issue](https://github.com/Ayastian/clipper/issues).

## Licencia

[MIT](LICENSE). Clipper incluye [nnnoiseless](https://github.com/jneem/nnnoiseless) (port a
Rust de RNNoise, BSD-3-Clause) y crates de Rust con licencia MIT/Apache-2.0. Sus avisos están
en [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md). Clipper no trae codecs propios: usa los
encoders que ya proveen Windows y el driver de la GPU.

El derecho de autor sobre código generado por IA todavía no está resuelto, y en algunos
países partes de ese código podrían no ser protegibles. La licencia MIT cubre todo lo que sí
lo es y, en cualquier caso, puedes usar, modificar y redistribuir el código libremente.
