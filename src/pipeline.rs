//! Hilo de control: es dueño del pipeline (captura + encoder de video + audio) y de la
//! config activa. Guarda los clips y aplica configuraciones nuevas en caliente: detiene
//! los hilos, vacia el buffer y vuelve a arrancar todo sin cerrar la app.

use crate::buffer::{Ring, SharedRing};
use crate::capture::{self, Target};
use crate::config::{Config, Source};
use crate::i18n::tr;
use crate::{audio, hotkey, log, save, ui, video};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::UI::WindowsAndMessaging::IsWindow;

pub enum Request {
    Save,
    /// Config nueva desde la ventana de configuracion (ya validada).
    Apply(Config),
    /// La ventana capturada se cerro (o el monitor se desconecto). Lleva la generacion
    /// del pipeline para ignorar avisos de una captura que ya se reemplazo.
    SourceLost(u64),
}

static CURRENT: Mutex<Option<Config>> = Mutex::new(None);

/// Config activa (la que esta usando el pipeline).
pub fn current_config() -> Config {
    CURRENT.lock().unwrap().clone().unwrap_or_default()
}

/// "Últimos 30 s - Alt + F10 para guardar".
pub fn ready_detail(seconds: u32, hotkey: &str) -> String {
    if crate::i18n::is_es() {
        format!("Últimos {seconds} s - {hotkey} para guardar")
    } else {
        format!("Last {seconds} s - {hotkey} to save")
    }
}

struct Running {
    video: video::VideoHandle,
    audio: Option<audio::AudioHandle>,
}

impl Running {
    fn stop(self) {
        self.video.stop();
        if let Some(a) = self.audio {
            a.stop();
        }
    }
}

struct Worker {
    cfg: Config,
    ring: SharedRing,
    tx: Sender<Request>,
    running: Option<Running>,
    gen: u64,
    /// La ventana configurada no esta (cerrada o todavia no abierta): se la busca cada 2 s.
    waiting_window: bool,
    /// Ventana que se esta capturando (se verifica cada 2 s que siga existiendo: el evento
    /// Closed de WGC no siempre llega sin un DispatcherQueue).
    window: Option<HWND>,
    /// Alto de salida del encoder (para el tooltip).
    out_h: u32,
}

/// Arranca el hilo de control con la config inicial. Devuelve error si el primer
/// arranque falla (la app muestra el error y se cierra, como antes).
pub fn spawn(cfg: Config) -> Result<Sender<Request>, String> {
    let (tx, rx) = mpsc::channel::<Request>();
    let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
    let tx2 = tx.clone();
    std::thread::Builder::new()
        .name("control".into())
        .spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            let ring: SharedRing = Arc::new(Mutex::new(Ring::default()));
            let mut w = Worker { cfg, ring, tx: tx2, running: None, gen: 0, waiting_window: false, window: None, out_h: 0 };
            match w.start() {
                Ok(()) => {
                    let _ = ready_tx.send(Ok(()));
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                    return;
                }
            }
            w.run(rx);
        })
        .map_err(|e| e.to_string())?;
    ready_rx.recv().map_err(|e| e.to_string())??;
    Ok(tx)
}

impl Worker {
    fn run(&mut self, rx: mpsc::Receiver<Request>) {
        loop {
            let req = if self.waiting_window || self.window.is_some() {
                match rx.recv_timeout(Duration::from_secs(2)) {
                    Ok(r) => r,
                    Err(RecvTimeoutError::Timeout) => {
                        if let Some(h) = self.window {
                            if !unsafe { IsWindow(h) }.as_bool() {
                                self.source_lost();
                            }
                            continue;
                        }
                        if let Some(wi) = capture::find_window(&self.cfg.window_exe, &self.cfg.window_title) {
                            log!("ventana encontrada de nuevo: {} ({})", wi.title, wi.exe);
                            self.restart_or_report();
                            if !self.waiting_window {
                                ui::notify(tr("Ventana encontrada", "Window found"), &wi.title, true);
                            }
                        }
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            } else {
                match rx.recv() {
                    Ok(r) => r,
                    Err(_) => return,
                }
            };
            match req {
                Request::Save => self.save(),
                Request::Apply(new) => self.apply(new),
                Request::SourceLost(gen) if gen == self.gen => self.source_lost(),
                Request::SourceLost(_) => {}
            }
        }
    }

    fn source_lost(&mut self) {
        if self.cfg.source == Source::Window {
            if self.waiting_window {
                return;
            }
            // Se sigue grabando el ultimo frame: lo que ya esta en el buffer se puede
            // guardar (ej. el juego se colgo). Cuando la ventana vuelva, se reinicia.
            log!("la ventana capturada se cerro; esperando a que vuelva");
            self.window = None;
            self.waiting_window = true;
            ui::notify(
                tr("Ventana cerrada", "Window closed"),
                tr("Se conserva el buffer; se retoma al reabrirla", "The buffer is kept; capture resumes when it reopens"),
                false,
            );
        } else {
            log!("el monitor capturado ya no esta; reiniciando con el principal");
            self.restart_or_report();
        }
    }

    fn save(&self) {
        let t = std::time::Instant::now();
        match save::save_clip(&self.cfg, &self.ring) {
            Ok(p) => {
                let name = p.file_name().unwrap_or_default().to_string_lossy().to_string();
                log!("clip guardado: {} ({} ms)", p.display(), t.elapsed().as_millis());
                ui::notify(tr("Repetición guardada", "Replay saved"), &name, true);
            }
            Err(e) => {
                log!("error guardando clip: {e}");
                ui::notify(tr("Error al guardar", "Could not save"), &e, false);
            }
        }
    }

    fn apply(&mut self, new: Config) {
        if new == self.cfg {
            return;
        }
        log!("aplicando config nueva: {new:?}");
        // Idioma y atajo ya los aplico el hilo de UI: no hace falta reiniciar la captura.
        let restart = !new.same_pipeline(&self.cfg);
        let old = std::mem::replace(&mut self.cfg, new);
        let result = if restart { self.restart() } else { Ok(()) };
        match result {
            Ok(()) => {
                *CURRENT.lock().unwrap() = Some(self.cfg.clone());
                self.update_tooltip();
                if let Err(e) = self.cfg.save() {
                    log!("no se pudo escribir la config: {e}");
                    ui::notify(tr("Aplicada, pero no se pudo guardar", "Applied, but could not be saved"), &e.to_string(), false);
                } else if !self.waiting_window {
                    ui::notify(
                        tr("Configuración aplicada", "Settings applied"),
                        &ready_detail(self.cfg.buffer_seconds, &hotkey::display_str(&self.cfg.hotkey)),
                        true,
                    );
                }
            }
            Err(e) => {
                log!("la config nueva fallo ({e}); vuelvo a la anterior");
                ui::notify(tr("No se pudo aplicar", "Could not apply"), &e, false);
                // El idioma y el atajo nuevos se mantienen (ya estan activos en la UI).
                self.cfg = Config { hotkey: self.cfg.hotkey.clone(), language: self.cfg.language, ..old };
                self.restart_or_report();
                let _ = self.cfg.save();
            }
        }
    }

    fn update_tooltip(&self) {
        let cfg = &self.cfg;
        ui::set_tooltip(&format!(
            "Clipper - {}s, {}p{} {}{} ({})",
            cfg.buffer_seconds,
            self.out_h,
            cfg.fps,
            cfg.codec.label(),
            if cfg.microphone { " + mic" } else { "" },
            hotkey::display_str(&cfg.hotkey)
        ));
    }

    fn restart_or_report(&mut self) {
        if let Err(e) = self.restart() {
            log!("error reiniciando el pipeline: {e}");
            ui::notify(tr("Error de captura", "Capture error"), &e, false);
        }
    }

    fn restart(&mut self) -> Result<(), String> {
        if let Some(r) = self.running.take() {
            r.stop();
        }
        self.start()
    }

    fn start(&mut self) -> Result<(), String> {
        let cfg = self.cfg.clone();
        self.gen += 1;
        self.waiting_window = false;
        self.window = None;
        self.ring.lock().unwrap().reset(cfg.max_buffer_mb as usize * 1024 * 1024);

        let gpu = capture::create_gpu().map_err(|e| format!("GPU: {e}"))?;
        let adapter = gpu.adapter_name.clone();
        let (target, source_name) = match cfg.source {
            Source::Monitor => (Target::Monitor(capture::pick_monitor(cfg.monitor)), format!("monitor {}", cfg.monitor)),
            Source::Window => match capture::find_window(&cfg.window_exe, &cfg.window_title) {
                Some(w) => {
                    self.window = Some(w.hwnd);
                    (Target::Window(w.hwnd), format!("ventana \"{}\" ({})", w.title, w.exe))
                }
                None => {
                    // Mientras no exista la ventana se graba el monitor principal.
                    self.waiting_window = true;
                    log!("no se encontro la ventana {} / {:?}; capturando el monitor principal", cfg.window_exe, cfg.window_title);
                    let name = if cfg.window_exe.is_empty() { &cfg.window_title } else { &cfg.window_exe };
                    ui::notify(
                        tr("Ventana no encontrada", "Window not found"),
                        &format!("{} {name}", tr("Grabando el monitor principal hasta que abra", "Recording the main monitor until it opens:")),
                        false,
                    );
                    (Target::Monitor(capture::primary_monitor()), "monitor principal (provisorio)".to_string())
                }
            },
        };
        let tx = self.tx.clone();
        let gen = self.gen;
        let cap = capture::start_capture(&gpu, target, cfg.capture_cursor, move || {
            let _ = tx.send(Request::SourceLost(gen));
        })
        .map_err(|e| format!("captura: {e}"))?;
        log!("captura {}: {}x{} en {}", source_name, cap.width, cap.height, adapter);
        let (vs, vh) = video::start(&cfg, gpu, cap, self.ring.clone()).map_err(|e| format!("encoder {}: {e}", cfg.codec.label()))?;
        log!("encoder: {} -> {}x{} @ {} fps, {} kbps", vs.encoder_name, vs.out_w, vs.out_h, cfg.fps, cfg.bitrate_kbps);
        let audio = cfg.has_audio().then(|| audio::start(&cfg, self.ring.clone()));
        self.running = Some(Running { video: vh, audio });

        self.out_h = vs.out_h;
        *CURRENT.lock().unwrap() = Some(cfg);
        self.update_tooltip();
        Ok(())
    }
}
