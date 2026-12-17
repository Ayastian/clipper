#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app_audio;
mod audio;
mod autostart;
mod buffer;
mod capture;
mod config;
mod hotkey;
mod i18n;
mod mf;
mod mixer;
mod pipeline;
mod save;
mod settings;
mod ui;
mod update;
mod util;
mod video;

use i18n::tr;
use windows::core::w;
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
use windows::Win32::Media::MediaFoundation::{MFStartup, MFSTARTUP_FULL, MF_VERSION};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};

fn main() {
    util::init_clock();

    unsafe {
        // Una sola instancia (el instalador usa el mismo nombre para cerrarla al actualizar).
        let _m = CreateMutexW(None, true, w!("Local\\ClipperSingleInstance"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            i18n::set(config::Config::load().language);
            ui::error_box(tr(
                "Clipper ya está corriendo (mira el icono en la bandeja).",
                "Clipper is already running (look for its icon in the system tray).",
            ));
            return;
        }
        std::mem::forget(_m);
    }
    // Despues del mutex: una segunda instancia no debe vaciar el log de la que corre.
    util::init_log();

    let cfg = config::Config::load();
    i18n::set(cfg.language);
    log!("Clipper {} - config: {cfg:?}", update::CURRENT);

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        // Hilo de UI en STA (lo pide el selector de carpetas); captura y encoders van en MTA.
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
            ui::error_box(&format!("{}: {e}", tr("No se pudo iniciar Media Foundation", "Could not start Media Foundation")));
            return;
        }
    }

    let buffer_seconds = cfg.buffer_seconds;
    let check_updates = cfg.check_updates;
    let hotkey = hotkey::display_str(&cfg.hotkey);
    // El pipeline vive en su propio hilo (MTA) para poder reiniciarlo en caliente.
    let tx = match pipeline::spawn(cfg) {
        Ok(tx) => tx,
        Err(e) => {
            log!("error iniciando video: {e}");
            ui::error_box(&format!(
                "{}:\n{e}\n\n{} {}",
                tr("No se pudo iniciar la captura/encoder de video", "Could not start video capture/encoder"),
                tr("Revisa", "See"),
                config::app_dir().join("clipper.log").display()
            ));
            return;
        }
    };
    log!("listo");
    ui::notify(tr("Clipper activo", "Clipper is running"), &pipeline::ready_detail(buffer_seconds, &hotkey), true);
    if check_updates {
        update::spawn_check(false);
    }
    ui::run(tx);
}
