//! Busqueda de actualizaciones en los releases de GitHub.
//!
//! Al iniciar (si `check_updates`) se consulta el ultimo release en segundo plano y, si hay una
//! version nueva y Clipper se instalo con el instalador, se actualiza solo: se descarga el
//! Setup, se verifica su SHA-256 contra el SHA256SUMS.txt del release y se ejecuta en modo
//! silencioso (cierra Clipper, instala y lo vuelve a abrir). Se hace solo al iniciar, cuando el
//! buffer casi no tiene nada. "Buscar ahora" (configuracion o bandeja) pregunta antes de
//! instalar. Version portable: avisa y ofrece abrir la pagina del release.
//!
//! Solo se hace un GET a api.github.com (y la descarga del release); no se envia ningun dato.

use crate::i18n::tr;
use crate::{log, ui};
use serde::Deserialize;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};

const REPO: &str = "Ayastian/clipper";
const API_HOST: &str = "api.github.com";
/// AppId del instalador (installer/clipper.iss) + "_is1": clave de desinstalacion de Inno.
const UNINSTALL_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{693A5BDF-0198-4686-98C7-436CC6FEDC3F}_is1");

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug)]
pub struct Update {
    pub version: String,
    pub page: String,
    setup_url: Option<String>,
    sums_url: Option<String>,
    setup_name: String,
}

static AVAILABLE: Mutex<Option<Update>> = Mutex::new(None);
static BUSY: Mutex<bool> = Mutex::new(false);

/// Version nueva encontrada (para el menu de la bandeja).
pub fn available() -> Option<Update> {
    AVAILABLE.lock().unwrap().clone()
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

fn parse_version(v: &str) -> Option<(u32, u32, u32)> {
    let v = v.trim().trim_start_matches(['v', 'V']);
    let v = v.split(['-', '+']).next()?;
    let mut it = v.split('.').map(|p| p.parse::<u32>().ok());
    Some((it.next()??, it.next().flatten().unwrap_or(0), it.next().flatten().unwrap_or(0)))
}

fn is_newer(remote: &str, local: &str) -> bool {
    matches!((parse_version(remote), parse_version(local)), (Some(r), Some(l)) if r > l)
}

/// Busca actualizaciones en un hilo. `manual`: pedido desde la bandeja (avisa tambien si no
/// hay version nueva o si falla); al iniciar se espera un poco y se reintenta sin avisar errores.
pub fn spawn_check(manual: bool) {
    let _ = std::thread::Builder::new().name("update".into()).spawn(move || {
        let attempts = if manual { 1 } else { 4 };
        if !manual {
            std::thread::sleep(Duration::from_secs(8));
        }
        for i in 0..attempts {
            match check() {
                Ok(Some(u)) => {
                    log!("actualizacion disponible: {} (actual {CURRENT})", u.version);
                    *AVAILABLE.lock().unwrap() = Some(u.clone());
                    if manual {
                        // Pedido a mano: se pregunta (en el hilo de UI).
                        ui::request_update_prompt();
                    } else if can_install(&u) {
                        // Automatico al iniciar: el buffer casi no tiene nada todavia, asi que
                        // reiniciar ahora no hace perder ningun clip.
                        install(&u);
                    } else {
                        let detail = format!("{} → {}", tr("Bandeja", "Tray menu"), tr("Actualizar", "Update"));
                        ui::notify(&format!("{} v{}", tr("Nueva versión:", "New version:"), u.version), &detail, true);
                    }
                    return;
                }
                Ok(None) => {
                    log!("sin actualizaciones (version {CURRENT})");
                    if manual {
                        ui::notify(tr("Clipper está al día", "Clipper is up to date"), &format!("v{CURRENT}"), true);
                    }
                    return;
                }
                Err(e) => {
                    log!("no se pudo buscar actualizaciones: {e}");
                    if manual {
                        ui::notify(tr("No se pudo buscar actualizaciones", "Could not check for updates"), &e, false);
                        return;
                    }
                    // Al iniciar con Windows la red puede tardar en estar lista.
                    if i + 1 < attempts {
                        std::thread::sleep(Duration::from_secs(30 << i));
                    }
                }
            }
        }
    });
}

fn check() -> Result<Option<Update>, String> {
    let body = http_get(&format!("https://{API_HOST}/repos/{REPO}/releases/latest"))?;
    let rel: Release = serde_json::from_slice(&body).map_err(|e| format!("JSON: {e}"))?;
    if rel.draft || rel.prerelease || !is_newer(&rel.tag_name, CURRENT) {
        return Ok(None);
    }
    let version = rel.tag_name.trim_start_matches(['v', 'V']).to_string();
    let setup = rel.assets.iter().find(|a| a.name.starts_with("Clipper-Setup-") && a.name.ends_with(".exe"));
    let sums = rel.assets.iter().find(|a| a.name == "SHA256SUMS.txt");
    Ok(Some(Update {
        version,
        page: rel.html_url,
        setup_url: setup.map(|a| a.browser_download_url.clone()),
        sums_url: sums.map(|a| a.browser_download_url.clone()),
        setup_name: setup.map_or_else(String::new, |a| a.name.clone()),
    }))
}

/// Carpeta de instalacion si Clipper se instalo con el instalador y es este exe.
fn installed_here() -> bool {
    let mut buf = [0u16; 520];
    let mut size = (buf.len() * 2) as u32;
    let ok = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, UNINSTALL_KEY, w!("InstallLocation"), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut size))
    }
    .is_ok();
    if !ok {
        return false;
    }
    let loc = PathBuf::from(String::from_utf16_lossy(&buf[..(size as usize / 2).saturating_sub(1)]));
    let exe_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(|p| p.to_path_buf()));
    match (std::fs::canonicalize(&loc), exe_dir.and_then(|d| std::fs::canonicalize(d).ok())) {
        (Ok(a), Some(b)) => a == b,
        _ => false,
    }
}

/// Clic en "Actualizar" (hilo de UI): confirma y descarga/instala en otro hilo.
pub fn prompt(owner: windows::Win32::Foundation::HWND) {
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, IDYES, MB_ICONINFORMATION, MB_SETFOREGROUND, MB_YESNO};
    let Some(u) = available() else { return };
    if *BUSY.lock().unwrap() {
        return;
    }
    let installed = can_install(&u);
    let text = if crate::i18n::is_es() {
        if installed {
            format!("Hay una versión nueva de Clipper: v{} (tienes v{CURRENT}).\n\n¿Descargarla e instalarla ahora? Clipper se cerrará y volverá a abrirse solo.", u.version)
        } else {
            format!("Hay una versión nueva de Clipper: v{} (tienes v{CURRENT}).\n\n¿Abrir la página de descarga?", u.version)
        }
    } else if installed {
        format!("A new version of Clipper is available: v{} (you have v{CURRENT}).\n\nDownload and install it now? Clipper will close and reopen by itself.", u.version)
    } else {
        format!("A new version of Clipper is available: v{} (you have v{CURRENT}).\n\nOpen the download page?", u.version)
    };
    let t = HSTRING::from(text);
    let r = unsafe { MessageBoxW(owner, &t, w!("Clipper"), MB_YESNO | MB_ICONINFORMATION | MB_SETFOREGROUND) };
    if r != IDYES {
        return;
    }
    if !installed {
        ui::open_url(&u.page);
        return;
    }
    let _ = std::thread::Builder::new().name("update".into()).spawn(move || install(&u));
}

/// Se puede actualizar solo: instalado con el instalador y el release trae Setup + checksums.
fn can_install(u: &Update) -> bool {
    u.setup_url.is_some() && u.sums_url.is_some() && installed_here()
}

/// Descarga, verifica y ejecuta el instalador (bloquea el hilo que llama).
fn install(u: &Update) {
    {
        let mut busy = BUSY.lock().unwrap();
        if *busy {
            return;
        }
        *busy = true;
    }
    if let Err(e) = download_and_run(u) {
        log!("actualizacion fallida: {e}");
        ui::notify(tr("No se pudo actualizar", "Update failed"), &e, false);
        *BUSY.lock().unwrap() = false;
    }
}

fn download_and_run(u: &Update) -> Result<(), String> {
    ui::notify(
        &format!("{} v{}…", tr("Actualizando a", "Updating to"), u.version),
        tr("Se descarga, se verifica y Clipper se reinicia solo", "Downloading and verifying; Clipper restarts by itself"),
        true,
    );
    let setup = http_get(u.setup_url.as_deref().unwrap())?;
    let sums = String::from_utf8_lossy(&http_get(u.sums_url.as_deref().unwrap())?).to_string();
    let expected = sums
        .lines()
        .filter_map(|l| l.split_once(char::is_whitespace))
        .find(|(_, name)| name.trim().trim_start_matches('*') == u.setup_name)
        .map(|(h, _)| h.trim().to_ascii_lowercase())
        .ok_or_else(|| tr("el release no tiene el checksum del instalador", "the release has no checksum for the installer").to_string())?;
    let actual = sha256_hex(&setup)?;
    if actual != expected {
        return Err(tr("el instalador descargado no coincide con su checksum", "the downloaded installer does not match its checksum").to_string());
    }
    let path = std::env::temp_dir().join(&u.setup_name);
    std::fs::write(&path, &setup).map_err(|e| format!("{}: {e}", path.display()))?;
    log!("instalador verificado ({} bytes, sha256 {actual}); ejecutando", setup.len());
    // /UPDATE=1: el instalador vuelve a abrir Clipper al terminar. Se mantiene el idioma.
    let lang = if crate::i18n::is_es() { "/LANG=spanish" } else { "/LANG=english" };
    std::process::Command::new(&path)
        .args(["/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/UPDATE=1", lang])
        .spawn()
        .map_err(|e| e.to_string())?;
    ui::quit();
    Ok(())
}

fn sha256_hex(data: &[u8]) -> Result<String, String> {
    let mut out = [0u8; 32];
    unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut out) }.ok().map_err(|e| e.to_string())?;
    Ok(out.iter().map(|b| format!("{b:02x}")).collect())
}

// ---------------------------------------------------------------------------------------
// HTTP minimo con WinHTTP (usa el proxy del sistema y sigue redirecciones).

struct Handle(*mut core::ffi::c_void);
impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

fn last_error(what: &str) -> String {
    format!("{what}: {}", windows::core::Error::from_win32())
}

fn http_get(url: &str) -> Result<Vec<u8>, String> {
    let rest = url.strip_prefix("https://").ok_or("solo https")?;
    let (host, path) = rest.split_once('/').map_or((rest, "/".to_string()), |(h, p)| (h, format!("/{p}")));
    unsafe {
        let agent = HSTRING::from(format!("Clipper/{CURRENT} (+https://github.com/{REPO})"));
        let session = Handle(WinHttpOpen(&agent, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0));
        if session.0.is_null() {
            return Err(last_error("WinHttpOpen"));
        }
        let _ = WinHttpSetTimeouts(session.0, 10_000, 10_000, 15_000, 30_000);
        let conn = Handle(WinHttpConnect(session.0, &HSTRING::from(host), INTERNET_DEFAULT_HTTPS_PORT, 0));
        if conn.0.is_null() {
            return Err(last_error("WinHttpConnect"));
        }
        let req = Handle(WinHttpOpenRequest(conn.0, w!("GET"), &HSTRING::from(path), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), WINHTTP_FLAG_SECURE));
        if req.0.is_null() {
            return Err(last_error("WinHttpOpenRequest"));
        }
        let headers: Vec<u16> = "Accept: application/vnd.github+json\r\n".encode_utf16().collect();
        WinHttpSendRequest(req.0, Some(&headers), None, 0, 0, 0).map_err(|e| format!("{host}: {e}"))?;
        WinHttpReceiveResponse(req.0, std::ptr::null_mut()).map_err(|e| format!("{host}: {e}"))?;
        let mut status = 0u32;
        let mut len = 4u32;
        let mut index = 0u32;
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as *mut _),
            &mut len,
            &mut index,
        )
        .map_err(|e| e.to_string())?;
        if status != 200 {
            return Err(format!("HTTP {status} ({host})"));
        }
        let mut body = Vec::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let mut read = 0u32;
            WinHttpReadData(req.0, buf.as_mut_ptr() as *mut _, buf.len() as u32, &mut read).map_err(|e| e.to_string())?;
            if read == 0 {
                break;
            }
            body.extend_from_slice(&buf[..read as usize]);
            if body.len() > 64 * 1024 * 1024 {
                return Err("respuesta demasiado grande".into());
            }
        }
        Ok(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(is_newer("v0.2.0", "0.1.0"));
        assert!(is_newer("v0.1.1", "0.1.0"));
        assert!(is_newer("v1.0", "0.9.9"));
        assert!(!is_newer("v0.1.0", "0.1.0"));
        assert!(!is_newer("v0.0.9", "0.1.0"));
        assert!(!is_newer("garbage", "0.1.0"));
        assert_eq!(parse_version("v1.2.3-beta"), Some((1, 2, 3)));
    }
}
