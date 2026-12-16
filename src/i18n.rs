//! Idioma de la interfaz: ingles o español. Los textos se escriben en linea con
//! `tr("español", "english")`, sin tablas aparte.
//!
//! `language = "auto"` usa el idioma elegido en el instalador (HKCU\Software\Clipper\Language)
//! y, si no hay, el idioma de la interfaz de Windows.

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use windows::core::w;
use windows::Win32::Globalization::GetUserDefaultUILanguage;
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    #[default]
    Auto,
    En,
    Es,
}

static SPANISH: AtomicBool = AtomicBool::new(false);

/// Aplica el idioma (resuelve "auto"). Se puede llamar en cualquier momento.
pub fn set(lang: Lang) {
    let es = match lang {
        Lang::Es => true,
        Lang::En => false,
        Lang::Auto => match installer_language() {
            Some(l) => l == Lang::Es,
            None => windows_is_spanish(),
        },
    };
    SPANISH.store(es, Ordering::Relaxed);
}

pub fn is_es() -> bool {
    SPANISH.load(Ordering::Relaxed)
}

/// Elige el texto segun el idioma activo.
pub fn tr(es: &'static str, en: &'static str) -> &'static str {
    if is_es() {
        es
    } else {
        en
    }
}

/// Idioma elegido en el wizard de instalacion, si se instalo con el instalador.
fn installer_language() -> Option<Lang> {
    let mut buf = [0u16; 16];
    let mut size = (buf.len() * 2) as u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Clipper"),
            w!("Language"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut size),
        )
    };
    if r.is_err() {
        return None;
    }
    let s = String::from_utf16_lossy(&buf[..(size as usize / 2).saturating_sub(1)]);
    match s.as_str() {
        "es" => Some(Lang::Es),
        "en" => Some(Lang::En),
        _ => None,
    }
}

fn windows_is_spanish() -> bool {
    // LANG_SPANISH = 0x0a en los 10 bits bajos del LANGID.
    (unsafe { GetUserDefaultUILanguage() } & 0x3ff) == 0x0a
}
