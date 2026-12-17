<p align="center">
  <img src="assets/logo.png" width="112" alt="Clipper logo">
</p>

<h1 align="center">Clipper</h1>

<p align="center">
  <b>A lightweight replay buffer for Windows.</b><br>
  Always recording the last few seconds. One shortcut saves them as an MP4.
</p>

<p align="center">
  <a href="https://github.com/Ayastian/clipper/releases/latest"><img src="https://img.shields.io/github/v/release/Ayastian/clipper?color=78c850&label=download" alt="Latest release"></a>
  <img src="https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-1d1d23" alt="Windows 10 | 11">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-1d1d23" alt="MIT license"></a>
  <img src="https://img.shields.io/badge/built%20with-AI%20assistance-1d1d23" alt="Built with AI assistance">
</p>

<p align="center">
  English · <a href="README.es.md">Español</a>
</p>

<p align="center">
  <img src="docs/settings-en.png" width="760" alt="Clipper settings window">
</p>

Clipper keeps the last N seconds of your screen (a monitor or a single window), together with
system audio and your microphone, in memory. Press **Alt+F10** (or the shortcut you choose) and
those seconds are written to disk as an MP4 in about 100 ms. It's built for clipping games
without running a full recording suite in the background.

## Features

- **GPU-only video path.** Windows.Graphics.Capture → D3D11 → hardware encoder (AMD AMF,
  NVIDIA NVENC, Intel Quick Sync) through Media Foundation. Frames never touch the CPU.
- **HEVC, H.264 or AV1** (AV1 shows up only when your GPU can encode it), 30/60 fps,
  native / 1080p / 720p output.
- **Monitor or window capture.** A captured window can be resized (it's letterboxed) or
  closed: Clipper keeps the buffer and picks the window up again when it reopens.
- **System audio + microphone** mixed into one AAC track, each with its own toggle.
- **Per-app audio.** Choose which apps get recorded (say the game and Discord, but not your
  music) in a mixer-style window. Choices are remembered per app, even while it's closed.
- **RNNoise noise suppression** on the microphone: removes clicks, typing and fan noise for
  roughly 2 % of one CPU core.
- **Small footprint.** One ~1.8 MB exe with no runtime dependencies. The buffer stores
  already-compressed packets, so 30 s at 15 Mbps is about 60 MB of RAM.
- **Settings applied on the fly**: changes take effect in about 300 ms without restarting the
  app. The settings window only exists while it's open.
- **Configurable shortcut** and an **English / Spanish** interface.
- **Automatic updates** (optional): checks GitHub on startup, verifies the installer's
  SHA-256 and updates itself.

## Install

Download from the [latest release](https://github.com/Ayastian/clipper/releases/latest):

| File | What it is |
|---|---|
| `Clipper-Setup-x.y.z.exe` | Installer (no admin needed). Lets you pick the language, start with Windows and create a desktop shortcut. |
| `Clipper-x.y.z-portable.zip` | Just the exe. Unzip it anywhere and run it. |

> [!NOTE]
> The binaries aren't code-signed yet, so Windows SmartScreen may warn about an
> "unrecognized app". Click **More info → Run anyway**. You can check the download
> against `SHA256SUMS.txt` in the release, or build it yourself (see below).

### Requirements

- Windows 10 version 2004 (build 19041) or later, or Windows 11, 64-bit.
- A GPU with a hardware video encoder whose driver exposes it to Media Foundation: AMD Radeon
  (VCN), NVIDIA GeForce GTX 900 series or newer (NVENC), or Intel HD/UHD/Arc (Quick Sync).
  - HEVC needs a GPU that can encode HEVC (roughly 2016 and newer). If yours can't, choose H.264.
  - AV1 needs a recent GPU: Radeon RX 7000+, GeForce RTX 40+ or Intel Arc.
- Clipper has been developed and tested on an AMD Radeon RX 9070 XT. NVIDIA and Intel go
  through the same Media Foundation path but haven't been tested yet. Reports are welcome.

## Usage

Clipper runs in the system tray.

- **Alt+F10** (or *Save clip* in the tray menu) saves the last N seconds to the clips folder
  (by default `Videos\Clipper`). A small notification confirms it.
- **Double-click** the tray icon, or choose *Settings…*, to change the source, quality,
  seconds, folder, audio, shortcut, language, **start with Windows** and updates. **Enter**
  saves, **Esc** closes.
- **App audio:** the equalizer button next to *System audio* opens a window with one column
  per app. Uncheck the apps you don't want in your clips. Apps you haven't chosen for yet
  follow the *New apps* column, and a closed app you unchecked stays off when it opens again.
  Changes apply without restarting the capture.
- **Shortcut:** click the field and press the combination. Use Ctrl, Alt or Win with any key;
  F1–F24, Pause and Scroll Lock also work on their own. If another app already owns the
  combination, Clipper tells you and keeps the old one.
- Log file: `%APPDATA%\Clipper\clipper.log`.

### Updates

With **automatic updates** on (the default, under Settings → General), Clipper checks the latest
GitHub release a few seconds after starting. If there's a newer version, it downloads the
installer, checks it against the release's `SHA256SUMS.txt`, installs it silently and reopens.
This only happens at startup, while the buffer is still nearly empty, so it never costs you a
clip. **Check now** (in Settings or the tray menu) asks before installing. The portable version
can't update itself, so it offers to open the download page instead. The only request Clipper
makes is to `api.github.com` and the release downloads, and it sends no data about you.

## Configuration

Everything in the settings window is stored in `%APPDATA%\Clipper\config.toml`, which you can
also edit by hand (restart Clipper afterwards).

| Key | Default | Description |
|---|---|---|
| `buffer_seconds` | 30 | Seconds kept in memory (5–600) |
| `fps` | 60 | 30 or 60 |
| `codec` | `"hevc"` | `"hevc"`, `"h264"` or `"av1"` |
| `bitrate_kbps` | 15000 | Average video bitrate (VBR, 2× peak) |
| `source` | `"monitor"` | `"monitor"` or `"window"` |
| `monitor` | 0 | 0 = primary; 1, 2… = monitor N |
| `window_exe` / `window_title` | `""` | Window to capture, matched by executable, then title |
| `output_height` | 0 | 0 = native; e.g. 1080 to scale down |
| `capture_cursor` | true | |
| `audio` | true | System audio (default output device) |
| `microphone` | false | Default microphone, mixed into the same track |
| `mic_noise_suppression` | true | RNNoise on the microphone |
| `mic_gain` | 1.0 | Microphone volume in the mix (0–4) |
| `audio_bitrate_kbps` | 192 | 96 / 128 / 160 / 192 |
| `output_dir` | `Videos\Clipper` | Where clips are saved |
| `max_buffer_mb` | 1024 | RAM cap for the buffer. If it's reached, the saved window gets shorter |
| `hotkey` | `"Alt+F10"` | e.g. `"Ctrl+Shift+F9"`, `"F8"` |
| `language` | `"auto"` | `"auto"` (installer choice, then Windows language), `"en"` or `"es"` |
| `check_updates` | true | Check for updates and install them automatically on startup |
| `audio_new_apps` | true | Record apps that aren't listed in `audio_apps` |
| `audio_apps` | (none) | Per-app choices, written by the App audio window: `exe`, `name`, `path`, `record` |

## How it works

```
Windows.Graphics.Capture ─► BGRA texture ─► D3D11 Video Processor (BGRA→NV12, scaling)
      ─► hardware encoder via Media Foundation ─► ring buffer in RAM (compressed packets)
WASAPI loopback ──────────────────────────┐
WASAPI microphone ─► RNNoise (optional) ──┴► 48 kHz mix ─► AAC (Windows MFT) ─► ring buffer
Shortcut ─► snapshot of the buffer from a keyframe ─► MP4 (MF Sink Writer, no re-encoding)
```

Threads: `ui` (tray, shortcut, notification and settings window on one message loop),
`control` (owns the pipeline, saves clips and restarts it when the config changes),
`video` and `audio`. The video is VBR with a 2× peak, so busy scenes get more bits.
`max_buffer_mb` is the hard cap. The settings UI is drawn with Direct2D/DirectWrite, and
everything it creates is released when the window closes.

With every app checked, the system audio is one loopback of the whole output. Once an app is
left out, Clipper switches to Windows' application loopback API instead: one capture per
recorded app, re-checked every second so apps that open or close are picked up. Checking
every app again goes back to the single loopback.

## Building from source

Requirements: Rust (stable, MSVC toolchain) and the Windows SDK that comes with Visual Studio
Build Tools.

```powershell
cargo build --release            # -> target\release\clipper.exe
```

Installer (needs [Inno Setup 6](https://jrsoftware.org/isinfo.php)):

```powershell
iscc /DAppVersion=0.1.0 installer\clipper.iss   # -> dist\Clipper-Setup-0.1.0.exe
```

Releases are built by GitHub Actions when a `v*` tag is pushed (`.github/workflows/release.yml`).
The icon is generated by `assets/make_icon.py` (standard library only), and `build.rs` embeds
it together with the Common Controls v6 manifest.

## Built with AI assistance

Clipper is an AI-assisted project. Most of the code was written by Anthropic's Claude (through
Claude Code), working under my direction: I decided what to build, steered the design,
tested every change on real hardware (clips are checked with `ffprobe` for decode errors and
timestamp gaps) and reviewed the results. Commits written this way carry a
`Co-Authored-By: Claude` trailer.

That's part of why this is open source: you can read exactly what it does. It's still a young
project, so please [open an issue](https://github.com/Ayastian/clipper/issues) if something
breaks.

## License

[MIT](LICENSE). Clipper bundles [nnnoiseless](https://github.com/jneem/nnnoiseless) (a Rust
port of RNNoise, BSD-3-Clause) and Rust crates under MIT/Apache-2.0. Their notices are in
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md). Clipper ships no codecs of its own: it uses
the encoders already provided by Windows and your GPU driver.

Copyright law for AI-generated code is still unsettled, and in some countries parts of it may
not be copyrightable at all. The MIT license covers everything that is, and either way you're
free to use, modify and redistribute the code.
