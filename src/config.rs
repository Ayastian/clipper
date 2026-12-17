use serde::{Deserialize, Serialize};
use crate::i18n::Lang;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Codec {
    H264,
    Hevc,
    /// Solo se ofrece si hay un encoder AV1 de hardware registrado en Media Foundation.
    Av1,
}

impl Codec {
    pub fn label(self) -> &'static str {
        match self {
            Codec::Hevc => "HEVC",
            Codec::H264 => "H.264",
            Codec::Av1 => "AV1",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Monitor,
    Window,
}

/// Presets de calidad de la ventana de configuracion: (nombre es, nombre en, kbps).
pub const QUALITY_PRESETS: [(&str, &str, u32); 4] =
    [("Baja", "Low", 6000), ("Media", "Medium", 10000), ("Alta", "High", 15000), ("Muy alta", "Ultra", 25000)];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Segundos hacia atras que se guardan al clipear.
    pub buffer_seconds: u32,
    /// 30 o 60.
    pub fps: u32,
    /// "hevc", "h264" o "av1".
    pub codec: Codec,
    /// Bitrate medio de video en kbps (VBR, pico 2x). Define la calidad y la RAM usada.
    pub bitrate_kbps: u32,
    /// "monitor" o "window".
    pub source: Source,
    /// 0 = monitor principal; 1, 2, ... = monitor N en orden de enumeracion.
    pub monitor: u32,
    /// Ventana a capturar (source = "window"): se busca por ejecutable y, si hay varias, por titulo.
    pub window_exe: String,
    pub window_title: String,
    /// Alto de salida (ej. 1080). 0 = resolucion nativa.
    pub output_height: u32,
    pub capture_cursor: bool,
    /// Captura el audio del sistema (lo que suena por la salida por defecto).
    pub audio: bool,
    /// Captura el microfono por defecto y lo mezcla con el audio del sistema (misma pista).
    pub microphone: bool,
    /// Supresion de ruido RNNoise sobre el microfono (clics, teclado, ventilador).
    pub mic_noise_suppression: bool,
    /// Volumen del microfono en la mezcla (1.0 = sin cambios).
    pub mic_gain: f32,
    pub audio_bitrate_kbps: u32,
    pub output_dir: PathBuf,
    /// Tope de RAM del buffer en MB. Si un juego muy movido lo supera, se acorta la ventana.
    pub max_buffer_mb: u32,
    /// Atajo global para guardar el clip (ej. "Alt+F10", "Ctrl+Shift+F9").
    pub hotkey: String,
    /// Idioma de la interfaz: "auto", "en" o "es".
    pub language: Lang,
    /// Buscar una version nueva en GitHub al iniciar.
    pub check_updates: bool,
    /// Record apps that aren't in `audio_apps` (apps you haven't chosen for yet).
    pub audio_new_apps: bool,
    /// Per-app choices for the system audio, remembered by executable even while the app is
    /// closed. Must stay the last field: TOML writes arrays of tables after plain values.
    pub audio_apps: Vec<AudioApp>,
}

/// One app in the audio mixer window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioApp {
    /// Lowercase file name, e.g. "spotify.exe".
    pub exe: String,
    /// Name shown in the window (the executable's description).
    #[serde(default)]
    pub name: String,
    /// Full path, to show its icon while the app is closed.
    #[serde(default)]
    pub path: PathBuf,
    /// Whether its audio is recorded.
    pub record: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            buffer_seconds: 30,
            fps: 60,
            codec: Codec::Hevc,
            bitrate_kbps: 15000,
            source: Source::Monitor,
            monitor: 0,
            window_exe: String::new(),
            window_title: String::new(),
            output_height: 0,
            capture_cursor: true,
            audio: true,
            microphone: false,
            mic_noise_suppression: true,
            mic_gain: 1.0,
            audio_bitrate_kbps: 192,
            output_dir: default_output_dir(),
            max_buffer_mb: 1024,
            hotkey: crate::hotkey::DEFAULT.to_string(),
            language: Lang::Auto,
            check_updates: true,
            audio_new_apps: true,
            audio_apps: Vec::new(),
        }
    }
}

/// Carpeta de videos del usuario + "Clipper" (ej. C:\Users\x\Videos\Clipper).
fn default_output_dir() -> PathBuf {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_Videos, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    let videos = unsafe {
        SHGetKnownFolderPath(&FOLDERID_Videos, KF_FLAG_DEFAULT, None).ok().map(|p| {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as *const _));
            PathBuf::from(s)
        })
    };
    videos
        .filter(|p| !p.as_os_str().is_empty())
        .or_else(|| std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join("Videos")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Clipper")
}

pub fn app_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    let dir = base.join("Clipper");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn config_path() -> PathBuf {
    app_dir().join("config.toml")
}

impl Config {
    pub fn load() -> Config {
        let path = config_path();
        let cfg = match std::fs::read_to_string(&path) {
            Ok(s) => match toml::from_str::<Config>(&s) {
                Ok(c) => c,
                Err(e) => {
                    crate::log!("config invalida ({e}), usando valores por defecto");
                    Config::default()
                }
            },
            Err(_) => {
                let c = Config::default();
                let _ = c.save();
                c
            }
        };
        cfg.sanitized()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let s = toml::to_string_pretty(self).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        std::fs::write(config_path(), s)
    }

    pub fn sanitized(mut self) -> Config {
        self.fps = if self.fps >= 45 { 60 } else { 30 };
        self.buffer_seconds = self.buffer_seconds.clamp(5, 600);
        self.bitrate_kbps = self.bitrate_kbps.clamp(1000, 150_000);
        self.max_buffer_mb = self.max_buffer_mb.clamp(64, 16_384);
        self.mic_gain = if self.mic_gain.is_finite() { self.mic_gain.clamp(0.0, 4.0) } else { 1.0 };
        self.audio_bitrate_kbps = match self.audio_bitrate_kbps {
            0..=111 => 96,
            112..=143 => 128,
            144..=175 => 160,
            _ => 192,
        };
        if crate::hotkey::Hotkey::parse(&self.hotkey).is_none() {
            self.hotkey = crate::hotkey::DEFAULT.to_string();
        }
        for a in self.audio_apps.iter_mut() {
            a.exe = a.exe.to_lowercase();
        }
        let mut seen = std::collections::HashSet::new();
        self.audio_apps.retain(|a| !a.exe.is_empty() && seen.insert(a.exe.clone()));
        if self.source == Source::Window && self.window_exe.is_empty() && self.window_title.is_empty() {
            self.source = Source::Monitor;
        }
        self
    }

    /// Solo difieren en cosas que no requieren reiniciar la captura (idioma, atajo)?
    pub fn same_pipeline(&self, other: &Config) -> bool {
        let mut a = self.clone();
        a.hotkey = other.hotkey.clone();
        a.language = other.language;
        a.check_updates = other.check_updates;
        // The audio thread follows the per-app choices live.
        a.audio_new_apps = other.audio_new_apps;
        a.audio_apps = other.audio_apps.clone();
        a == *other
    }

    /// Is this app's audio recorded?
    pub fn app_recorded(&self, exe: &str) -> bool {
        self.audio_apps.iter().find(|a| a.exe == exe).map_or(self.audio_new_apps, |a| a.record)
    }

    /// Does the system audio have to be captured app by app (some app is left out)?
    /// Otherwise it's a single loopback of the whole output, which is cheaper.
    pub fn per_app_audio(&self) -> bool {
        !self.audio_new_apps || self.audio_apps.iter().any(|a| !a.record)
    }

    /// Hay alguna fuente de audio (sistema o microfono)?
    pub fn has_audio(&self) -> bool {
        self.audio || self.microphone
    }

    /// RAM estimada del buffer en MB: (bitrate medio, pico VBR 2x). El buffer guarda
    /// ~2 s extra para poder empezar el clip en un keyframe.
    pub fn estimated_ram_mb(&self) -> (u32, u32) {
        let secs = (self.buffer_seconds + 2) as u64;
        let audio = if self.has_audio() { self.audio_bitrate_kbps as u64 } else { 0 };
        let mean = (self.bitrate_kbps as u64 + audio) * secs / 8 / 1000;
        let peak = (self.bitrate_kbps as u64 * 2 + audio) * secs / 8 / 1000;
        (mean as u32, peak as u32)
    }
}
