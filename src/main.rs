#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod buffer;
mod capture;
mod config;
mod mf;
mod save;
mod ui;
mod util;
mod video;

use buffer::{Ring, SharedRing};
use std::sync::{mpsc, Arc, Mutex};
use windows::core::w;
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
use windows::Win32::Media::MediaFoundation::{MFStartup, MFSTARTUP_FULL, MF_VERSION};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};

fn main() {
    util::init_clock();
    util::init_log();

    unsafe {
        // Una sola instancia.
        let _m = CreateMutexW(None, true, w!("Local\\ClipperSingleInstance"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            ui::error_box("Clipper ya esta corriendo (mira el icono en la bandeja).");
            return;
        }
        std::mem::forget(_m);
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
            ui::error_box(&format!("No se pudo iniciar Media Foundation: {e}"));
            return;
        }
    }

    let cfg = config::Config::load();
    log!("config: {cfg:?}");
    let ring: SharedRing = Arc::new(Mutex::new(Ring { max_bytes: cfg.max_buffer_mb as usize * 1024 * 1024, ..Ring::default() }));

    let setup = (|| -> windows::core::Result<(String, video::VideoSetup)> {
        let gpu = capture::create_gpu()?;
        let adapter = gpu.adapter_name.clone();
        let monitor = capture::pick_monitor(cfg.monitor);
        let cap = capture::start_monitor_capture(&gpu, monitor, cfg.capture_cursor)?;
        log!("captura {}x{} en {}", cap.width, cap.height, adapter);
        let v = video::start(&cfg, gpu, cap, ring.clone())?;
        Ok((adapter, v))
    })();
    let (adapter, vs) = match setup {
        Ok(x) => x,
        Err(e) => {
            log!("error iniciando video: {e}");
            ui::error_box(&format!("No se pudo iniciar la captura/encoder de video:\n{e}\n\nRevisa {}", config::app_dir().join("clipper.log").display()));
            return;
        }
    };
    log!("encoder: {} -> {}x{} @ {} fps, {} kbps", vs.encoder_name, vs.out_w, vs.out_h, cfg.fps, cfg.bitrate_kbps);

    if cfg.audio {
        audio::start(&cfg, ring.clone());
    }

    // Hilo que guarda los clips para no bloquear la UI.
    let (tx, rx) = mpsc::channel::<ui::Request>();
    {
        let cfg = cfg.clone();
        let ring = ring.clone();
        std::thread::Builder::new()
            .name("save".into())
            .spawn(move || {
                unsafe {
                    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                }
                for req in rx {
                    match req {
                        ui::Request::Save => {
                            let t = std::time::Instant::now();
                            match save::save_clip(&cfg, &ring) {
                                Ok(p) => {
                                    let name = p.file_name().unwrap_or_default().to_string_lossy().to_string();
                                    log!("clip guardado: {} ({} ms)", p.display(), t.elapsed().as_millis());
                                    ui::notify("Repeticion guardada", &name, true);
                                }
                                Err(e) => {
                                    log!("error guardando clip: {e}");
                                    ui::notify("Error al guardar", &e, false);
                                }
                            }
                        }
                    }
                }
            })
            .expect("spawn save");
    }

    let codec = match cfg.codec {
        config::Codec::Hevc => "HEVC",
        config::Codec::H264 => "H.264",
    };
    let tooltip = format!("Clipper - {}s, {}p{} {} (Alt+F10)", cfg.buffer_seconds, vs.out_h, cfg.fps, codec);
    log!("listo en {adapter}");
    ui::notify("Clipper activo", &format!("Ultimos {} s - Alt+F10 para guardar", cfg.buffer_seconds), true);
    ui::run(tx, cfg.output_dir.clone(), &tooltip);
}
