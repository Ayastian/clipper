//! "Iniciar con Windows": valor "Clipper" en HKCU\Software\Microsoft\Windows\CurrentVersion\Run
//! (el mismo que crea la tarea del instalador, asi la app y el instalador coinciden). No se
//! guarda en el TOML: el registro es la unica fuente de verdad.

use crate::ui::wide;
use windows::core::{w, PCWSTR};
use windows::Win32::System::Registry::{RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ};

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const VALUE: PCWSTR = w!("Clipper");

/// Esta activado (existe el valor en Run)?
pub fn is_enabled() -> bool {
    let mut size = 0u32;
    unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, VALUE, RRF_RT_REG_SZ, None, None, Some(&mut size)) }.is_ok()
}

/// Activa (apuntando a este exe) o desactiva el inicio con Windows.
pub fn set(enabled: bool) -> Result<(), String> {
    let r = unsafe {
        if enabled {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let data = wide(&format!("\"{}\"", exe.display()));
            RegSetKeyValueW(HKEY_CURRENT_USER, RUN_KEY, VALUE, REG_SZ.0, Some(data.as_ptr() as *const _), (data.len() * 2) as u32)
        } else {
            match RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, VALUE) {
                // Ya no estaba.
                e if e.0 == 2 => return Ok(()),
                e => e,
            }
        }
    };
    r.ok().map_err(|e| e.to_string())
}
