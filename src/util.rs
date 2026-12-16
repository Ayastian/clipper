use std::io::Write;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

static START: OnceLock<Instant> = OnceLock::new();
static LOG: OnceLock<Mutex<Option<std::fs::File>>> = OnceLock::new();

/// Reloj comun para audio y video, en unidades de 100 ns (las de Media Foundation).
pub fn now_hns() -> i64 {
    let start = START.get_or_init(Instant::now);
    (start.elapsed().as_nanos() / 100) as i64
}

pub fn init_clock() {
    START.get_or_init(Instant::now);
}

pub fn init_log() {
    let path = crate::config::app_dir().join("clipper.log");
    let file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(path)
        .ok();
    let _ = LOG.set(Mutex::new(file));
}

pub fn log_line(msg: &str) {
    eprintln!("{msg}");
    if let Some(m) = LOG.get() {
        if let Ok(mut g) = m.lock() {
            if let Some(f) = g.as_mut() {
                let _ = writeln!(f, "[{:>10.3}] {msg}", now_hns() as f64 / 1e7);
                let _ = f.flush();
            }
        }
    }
}

#[macro_export]
macro_rules! log {
    ($($t:tt)*) => { $crate::util::log_line(&format!($($t)*)) };
}

/// Envoltorio para mover objetos COM entre hilos. Los objetos que usamos
/// (D3D11 con multithread protegido, MFTs) toleran acceso desde otros hilos.
pub struct SendPtr<T>(pub T);
unsafe impl<T> Send for SendPtr<T> {}
unsafe impl<T> Sync for SendPtr<T> {}
