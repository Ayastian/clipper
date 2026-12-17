//! Per-app audio: which processes are playing audio on the default output, and capturing a
//! single process tree with the process loopback API (Windows 10 2004+). This is what makes
//! "record everything except Spotify" possible without virtual audio cables.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc;
use windows::core::{implement, Interface, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};

/// A process with an audio session on the default output device.
#[derive(Clone, Debug)]
pub struct SessionProcess {
    pub pid: u32,
    /// Lowercase file name ("spotify.exe").
    pub exe: String,
    /// The app it belongs to, which is the key used in the config and the row shown in the
    /// app audio window. Usually the process itself; for a helper without a window of its
    /// own (e.g. a player's audio engine), the app that started it.
    pub app_exe: String,
    pub app_path: PathBuf,
}

/// Processes that never own a helper: the shell and system hosts.
const NOT_AN_APP: [&str; 6] = ["explorer.exe", "svchost.exe", "services.exe", "wininit.exe", "sihost.exe", "runtimebroker.exe"];

/// Processes that currently have a (non-expired) audio session on the default output, each
/// tagged with the app it belongs to. Skips the system sounds session and Clipper itself.
pub fn session_processes() -> Vec<SessionProcess> {
    let mut out = raw_session_processes();
    if out.is_empty() {
        return out;
    }
    let parents = parent_map();
    let windowed = windowed_pids();
    let with_session: Vec<u32> = out.iter().map(|p| p.pid).collect();
    for p in out.iter_mut() {
        if windowed.contains(&p.pid) {
            continue;
        }
        // Windowless helper: it belongs to the closest ancestor with audio, stopping at the
        // first ancestor with a window (a game started by Steam has its own window, so it's
        // never folded into Steam; only its windowless helpers are).
        let mut cur = p.pid;
        for _ in 0..16 {
            let Some(&parent) = parents.get(&cur) else { break };
            if parent == 0 || parent == cur {
                break;
            }
            let Some(path) = process_path(parent) else { break };
            let exe = exe_key(&path);
            if NOT_AN_APP.contains(&exe.as_str()) {
                break;
            }
            if with_session.contains(&parent) {
                p.app_exe = exe;
                p.app_path = path;
            }
            if windowed.contains(&parent) {
                break;
            }
            cur = parent;
        }
    }
    out
}

/// Pids that own a visible top-level window (not tool or owned windows).
fn windowed_pids() -> std::collections::HashSet<u32> {
    use windows::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindow, GetWindowThreadProcessId, IsWindowVisible, GW_OWNER};
    unsafe extern "system" fn add(hwnd: HWND, lp: LPARAM) -> BOOL {
        let set = &mut *(lp.0 as *mut std::collections::HashSet<u32>);
        if IsWindowVisible(hwnd).as_bool() && GetWindow(hwnd, GW_OWNER).map_or(true, |o| o.is_invalid()) {
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            set.insert(pid);
        }
        true.into()
    }
    let mut set = std::collections::HashSet::new();
    unsafe {
        let _ = EnumWindows(Some(add), LPARAM(&mut set as *mut _ as isize));
    }
    set
}

fn raw_session_processes() -> Vec<SessionProcess> {
    let mut out: Vec<SessionProcess> = Vec::new();
    let me = std::process::id();
    unsafe {
        let Ok(enumerator) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else {
            return out;
        };
        let Ok(device) = enumerator.GetDefaultAudioEndpoint(eRender, eConsole) else { return out };
        let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { return out };
        let Ok(sessions) = manager.GetSessionEnumerator() else { return out };
        let count = sessions.GetCount().unwrap_or(0);
        for i in 0..count {
            let Ok(control) = sessions.GetSession(i) else { continue };
            if control.GetState().map_or(true, |s| s == AudioSessionStateExpired) {
                continue;
            }
            let Ok(c2) = control.cast::<IAudioSessionControl2>() else { continue };
            if c2.IsSystemSoundsSession() == windows::Win32::Foundation::S_OK {
                continue;
            }
            let Ok(pid) = c2.GetProcessId() else { continue };
            if pid == 0 || pid == me || out.iter().any(|p| p.pid == pid) {
                continue;
            }
            if let Some(path) = process_path(pid) {
                let exe = exe_key(&path);
                // Other Clipper instances (e.g. the installed one next to a dev build).
                if exe == "clipper.exe" {
                    continue;
                }
                out.push(SessionProcess { pid, app_exe: exe.clone(), app_path: path, exe });
            }
        }
    }
    out
}

/// Config key for an executable path: lowercase file name.
pub fn exe_key(path: &std::path::Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default()
}

fn process_path(pid: u32) -> Option<PathBuf> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let r = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(h);
        r.ok()?;
        Some(PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
    }
}

/// Lowercase file names of every running process ("spotify.exe").
pub fn running_exes() -> std::collections::HashSet<String> {
    let mut set = std::collections::HashSet::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return set };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        if Process32FirstW(snap, &mut e).is_ok() {
            loop {
                let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
                set.insert(String::from_utf16_lossy(&e.szExeFile[..len]).to_lowercase());
                if Process32NextW(snap, &mut e).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    set
}

/// pid -> parent pid for every running process.
pub fn parent_map() -> HashMap<u32, u32> {
    let mut map = HashMap::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return map };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        if Process32FirstW(snap, &mut e).is_ok() {
            loop {
                map.insert(e.th32ProcessID, e.th32ParentProcessID);
                if Process32NextW(snap, &mut e).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    map
}

/// Removes the pids that have an ancestor in the list: capturing a process tree already
/// includes its children, so they'd be heard twice.
pub fn tree_roots(pids: &[u32], parents: &HashMap<u32, u32>) -> Vec<u32> {
    pids.iter()
        .copied()
        .filter(|&pid| {
            let mut cur = pid;
            // Bounded walk: pids get reused, so a parent chain can loop.
            for _ in 0..64 {
                match parents.get(&cur) {
                    Some(&p) if p != 0 && p != cur => {
                        if pids.contains(&p) {
                            return false;
                        }
                        cur = p;
                    }
                    _ => break,
                }
            }
            true
        })
        .collect()
}

#[implement(IActivateAudioInterfaceCompletionHandler, IAgileObject)]
struct Activated(mpsc::Sender<()>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Activated_Impl {
    fn ActivateCompleted(&self, _op: Option<&IActivateAudioInterfaceAsyncOperation>) -> Result<()> {
        let _ = self.0.send(());
        Ok(())
    }
}

impl IAgileObject_Impl for Activated_Impl {}

/// PROPVARIANT holding a VT_BLOB (x64 layout), to pass AUDIOCLIENT_ACTIVATION_PARAMS.
#[repr(C)]
struct BlobVariant {
    vt: u16,
    reserved: [u16; 3],
    size: u32,
    data: *const u8,
}

/// IAudioClient that captures the audio of `pid` and all its child processes. It still has
/// to be initialized (with an explicit format: the process loopback has no mix format).
pub unsafe fn activate_process_loopback(pid: u32) -> Result<IAudioClient> {
    let params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
            },
        },
    };
    let blob = BlobVariant {
        vt: windows::Win32::System::Variant::VT_BLOB.0,
        reserved: [0; 3],
        size: std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
        data: &params as *const _ as *const u8,
    };
    let (tx, rx) = mpsc::channel();
    let handler: IActivateAudioInterfaceCompletionHandler = Activated(tx).into();
    let op = ActivateAudioInterfaceAsync(
        VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
        &IAudioClient::IID,
        Some(&blob as *const _ as *const windows::core::PROPVARIANT),
        &handler,
    )?;
    rx.recv_timeout(std::time::Duration::from_secs(5))
        .map_err(|_| windows::core::Error::new(windows::Win32::Foundation::E_FAIL, "process loopback activation timed out"))?;
    let mut hr = windows::core::HRESULT(0);
    let mut unk = None;
    op.GetActivateResult(&mut hr, &mut unk)?;
    hr.ok()?;
    unk.ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_NOINTERFACE))?.cast()
}

/// "Spotify" from the executable's version info (FileDescription), or the file name.
pub fn display_name(path: &std::path::Path) -> String {
    use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
    let fallback = || path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    unsafe {
        let p = HSTRING::from(path.as_os_str());
        let size = GetFileVersionInfoSizeW(&p, None);
        if size == 0 {
            return fallback();
        }
        let mut data = vec![0u8; size as usize];
        if GetFileVersionInfoW(&p, 0, size, data.as_mut_ptr() as *mut _).is_err() {
            return fallback();
        }
        // First language/codepage pair.
        let mut ptr = std::ptr::null_mut();
        let mut len = 0u32;
        let mut lang = (0x0409u16, 0x04b0u16);
        if VerQueryValueW(data.as_ptr() as *const _, windows::core::w!("\\VarFileInfo\\Translation"), &mut ptr, &mut len).as_bool() && len >= 4 {
            let t = ptr as *const u16;
            lang = (*t, *t.add(1));
        }
        let key = HSTRING::from(format!("\\StringFileInfo\\{:04x}{:04x}\\FileDescription", lang.0, lang.1));
        if VerQueryValueW(data.as_ptr() as *const _, PCWSTR(key.as_ptr()), &mut ptr, &mut len).as_bool() && len > 1 {
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(ptr as *const u16, len as usize - 1));
            let s = s.trim().to_string();
            if !s.is_empty() {
                return s;
            }
        }
        fallback()
    }
}
