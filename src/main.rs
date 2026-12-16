#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod buffer;
mod capture;
mod config;
mod mf;
mod pipeline;
mod save;
mod settings;
mod ui;
mod util;
mod video;

use windows::core::w;
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
use windows::Win32::Media::MediaFoundation::{MFStartup, MFSTARTUP_FULL, MF_VERSION};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE};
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
        // Hilo de UI en STA (lo pide el selector de carpetas); captura y encoders van en MTA.
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
            ui::error_box(&format!("No se pudo iniciar Media Foundation: {e}"));
            return;
        }
    }

    let cfg = config::Config::load();
    log!("config: {cfg:?}");
    let buffer_seconds = cfg.buffer_seconds;
    // El pipeline vive en su propio hilo (MTA) para poder reiniciarlo en caliente.
    let tx = match pipeline::spawn(cfg) {
        Ok(tx) => tx,
        Err(e) => {
            log!("error iniciando video: {e}");
            ui::error_box(&format!("No se pudo iniciar la captura/encoder de video:
{e}

Revisa {}", config::app_dir().join("clipper.log").display()));
            return;
        }
    };
    log!("listo");
    ui::notify("Clipper activo", &format!("Últimos {buffer_seconds} s - Alt+F10 para guardar"), true);
    ui::run(tx);
}
