use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Codec {
    H264,
    Hevc,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Segundos hacia atras que se guardan al clipear.
    pub buffer_seconds: u32,
    /// 30 o 60.
    pub fps: u32,
    /// "hevc" o "h264".
    pub codec: Codec,
    /// Bitrate de video en kbps (CBR). Define la calidad y la RAM usada.
    pub bitrate_kbps: u32,
    /// 0 = monitor principal; 1, 2, ... = monitor N en orden de enumeracion.
    pub monitor: u32,
    /// Alto de salida (ej. 1080). 0 = resolucion nativa del monitor.
    pub output_height: u32,
    pub capture_cursor: bool,
    /// Captura el audio del sistema (lo que suena por la salida por defecto).
    pub audio: bool,
    pub audio_bitrate_kbps: u32,
    pub output_dir: PathBuf,
    /// Tope de RAM del buffer en MB. Si un juego muy movido lo supera, se acorta la ventana.
    pub max_buffer_mb: u32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            buffer_seconds: 30,
            fps: 60,
            codec: Codec::Hevc,
            bitrate_kbps: 15000,
            monitor: 0,
            output_height: 0,
            capture_cursor: true,
            audio: true,
            audio_bitrate_kbps: 192,
            output_dir: PathBuf::from(r"V:\Videos"),
            max_buffer_mb: 1024,
        }
    }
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
                if let Ok(s) = toml::to_string_pretty(&c) {
                    let _ = std::fs::write(&path, s);
                }
                c
            }
        };
        cfg.sanitized()
    }

    fn sanitized(mut self) -> Config {
        self.fps = if self.fps >= 45 { 60 } else { 30 };
        self.buffer_seconds = self.buffer_seconds.clamp(5, 600);
        self.bitrate_kbps = self.bitrate_kbps.clamp(1000, 150_000);
        self.max_buffer_mb = self.max_buffer_mb.clamp(64, 16_384);
        self.audio_bitrate_kbps = match self.audio_bitrate_kbps {
            0..=111 => 96,
            112..=143 => 128,
            144..=175 => 160,
            _ => 192,
        };
        self
    }
}
