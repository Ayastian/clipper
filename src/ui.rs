//! Icono en la bandeja, atajo global (configurable, Alt+F10 por defecto) y aviso flotante tipo "OBS notifier".
//! La ventana de configuracion (settings.rs) usa este mismo bucle de mensajes.

use crate::hotkey::Hotkey;
use crate::i18n::tr;
use crate::pipeline::Request;
use std::sync::mpsc::Sender;
use std::sync::{Mutex, OnceLock};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, VK_CONTROL,
    VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::Controls::{LoadIconMetric, LIM_LARGE, LIM_SMALL};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const WM_TRAY: u32 = WM_APP + 1;
pub const WM_NOTIFY_RESULT: u32 = WM_APP + 2;
pub const WM_TOOLTIP: u32 = WM_APP + 3;
const HOTKEY_ID: i32 = 1;
const TIMER_HIDE: usize = 1;
const CMD_SAVE: usize = 100;
const CMD_OPEN: usize = 101;
const CMD_CONFIG: usize = 102;
const CMD_EXIT: usize = 103;
const CMD_UPDATE: usize = 104;
const CMD_CHECK: usize = 105;
const OVERLAY_W: i32 = 360;
const OVERLAY_H: i32 = 64;

struct UiState {
    tx: Sender<Request>,
    overlay: HWND,
}
unsafe impl Send for UiState {}

static STATE: OnceLock<Mutex<UiState>> = OnceLock::new();
/// Texto actual del aviso: (titulo, detalle, exito).
static MESSAGE: Mutex<(String, String, bool)> = Mutex::new((String::new(), String::new(), true));
static MAIN_HWND: OnceLock<isize> = OnceLock::new();
static TOOLTIP: Mutex<String> = Mutex::new(String::new());
/// Atajo registrado (texto de la config); vacio si no se pudo registrar.
static HOTKEY: Mutex<String> = Mutex::new(String::new());

fn main_hwnd() -> HWND {
    HWND(MAIN_HWND.get().copied().unwrap_or(0) as *mut _)
}

// Low-level keyboard hook as a fallback for RegisterHotKey. Some games (League of Legends,
// for one) read the keyboard with raw input and RIDEV_NOHOTKEYS, so WM_HOTKEY never arrives
// while they're in the foreground. The hook sees the key anyway.
/// Shortcut the hook watches: (mods << 16) | vk, or 0 when disabled.
static HOOK_KEY: AtomicU32 = AtomicU32::new(0);
/// The shortcut key is held down (ignore auto-repeat until it's released).
static HOOK_DOWN: AtomicBool = AtomicBool::new(false);
/// Last time a save was triggered by the shortcut (ms), so hook + WM_HOTKEY save only once.
static LAST_TRIGGER: AtomicU64 = AtomicU64::new(0);

fn set_hook_key(h: Option<Hotkey>) {
    HOOK_KEY.store(h.map_or(0, |h| (h.mods.0 << 16) | (h.vk & 0xffff)), Ordering::Relaxed);
}

/// Shortcut pressed (from the hook or WM_HOTKEY): saves unless it was just triggered.
fn shortcut_pressed() {
    let now = unsafe { windows::Win32::System::SystemInformation::GetTickCount64() };
    let last = LAST_TRIGGER.load(Ordering::Relaxed);
    if now.saturating_sub(last) < 500 {
        return;
    }
    LAST_TRIGGER.store(now, Ordering::Relaxed);
    unsafe {
        let _ = PostMessageW(main_hwnd(), WM_COMMAND, WPARAM(CMD_SAVE), LPARAM(0));
    }
}

unsafe extern "system" fn keyboard_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let key = HOOK_KEY.load(Ordering::Relaxed);
    if code == HC_ACTION as i32 && key != 0 {
        let kb = &*(lp.0 as *const KBDLLHOOKSTRUCT);
        if kb.vkCode == key & 0xffff {
            let msg = wp.0 as u32;
            if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
                if !HOOK_DOWN.swap(true, Ordering::Relaxed) {
                    let down = |vk: u16| GetAsyncKeyState(vk as i32) < 0;
                    let mut held = 0;
                    if down(VK_CONTROL.0) {
                        held |= MOD_CONTROL.0;
                    }
                    if down(VK_MENU.0) {
                        held |= MOD_ALT.0;
                    }
                    if down(VK_SHIFT.0) {
                        held |= MOD_SHIFT.0;
                    }
                    if down(VK_LWIN.0) || down(VK_RWIN.0) {
                        held |= MOD_WIN.0;
                    }
                    if held == key >> 16 {
                        shortcut_pressed();
                    }
                }
            } else {
                HOOK_DOWN.store(false, Ordering::Relaxed);
            }
        }
    }
    CallNextHookEx(None, code, wp, lp)
}

/// Registra el atajo global (solo desde el hilo de UI). Si falla (otra app lo usa) se
/// vuelve a registrar el anterior y devuelve false.
pub fn register_hotkey(text: &str) -> bool {
    let Some(h) = Hotkey::parse(text) else { return false };
    let mut cur = HOTKEY.lock().unwrap();
    if *cur == text {
        return true;
    }
    unsafe {
        let _ = UnregisterHotKey(main_hwnd(), HOTKEY_ID);
        if RegisterHotKey(main_hwnd(), HOTKEY_ID, h.mods | MOD_NOREPEAT, h.vk).is_ok() {
            *cur = text.to_string();
            set_hook_key(Some(h));
            return true;
        }
        crate::log!("no se pudo registrar el atajo {text}");
        if let Some(old) = Hotkey::parse(&cur) {
            if RegisterHotKey(main_hwnd(), HOTKEY_ID, old.mods | MOD_NOREPEAT, old.vk).is_err() {
                cur.clear();
            }
        }
        set_hook_key(Hotkey::parse(&cur));
    }
    false
}

/// Suspende el atajo global mientras se captura uno nuevo en la configuracion (si no,
/// presionar el actual guardaria un clip en vez de llegar a la ventana).
pub fn suspend_hotkey(suspend: bool) {
    let cur = HOTKEY.lock().unwrap();
    let Some(h) = Hotkey::parse(&cur) else { return };
    unsafe {
        if suspend {
            let _ = UnregisterHotKey(main_hwnd(), HOTKEY_ID);
            set_hook_key(None);
        } else {
            let _ = RegisterHotKey(main_hwnd(), HOTKEY_ID, h.mods | MOD_NOREPEAT, h.vk);
            set_hook_key(Some(h));
        }
    }
}

/// Atajo actual para mostrar ("Alt + F10").
pub fn hotkey_label() -> String {
    crate::hotkey::display_str(&crate::pipeline::current_config().hotkey)
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Muestra el aviso desde cualquier hilo.
pub fn notify(title: &str, detail: &str, ok: bool) {
    *MESSAGE.lock().unwrap() = (title.to_string(), detail.to_string(), ok);
    if let Some(&h) = MAIN_HWND.get() {
        unsafe {
            let _ = PostMessageW(HWND(h as *mut _), WM_NOTIFY_RESULT, WPARAM(0), LPARAM(0));
        }
    }
}

/// Cambia el tooltip del icono de la bandeja (desde cualquier hilo).
pub fn set_tooltip(text: &str) {
    *TOOLTIP.lock().unwrap() = text.to_string();
    if let Some(&h) = MAIN_HWND.get() {
        unsafe {
            let _ = PostMessageW(HWND(h as *mut _), WM_TOOLTIP, WPARAM(0), LPARAM(0));
        }
    }
}

/// Envia un pedido al hilo de control (guardar, aplicar config).
pub fn send(req: Request) {
    if let Some(s) = STATE.get() {
        let _ = s.lock().unwrap().tx.send(req);
    }
}

pub fn error_box(text: &str) {
    let t = wide(text);
    unsafe {
        MessageBoxW(None, PCWSTR(t.as_ptr()), w!("Clipper"), MB_ICONERROR | MB_OK);
    }
}

/// Crea las ventanas, registra la hotkey y corre el bucle de mensajes (no retorna).
pub fn run(tx: Sender<Request>) -> ! {
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap().into();

        let wc = WNDCLASSW {
            lpfnWndProc: Some(main_proc),
            hInstance: hinst,
            lpszClassName: w!("ClipperMain"),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let ow = WNDCLASSW {
            lpfnWndProc: Some(overlay_proc),
            hInstance: hinst,
            lpszClassName: w!("ClipperOverlay"),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&ow);

        let main = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("ClipperMain"),
            w!("Clipper"),
            WINDOW_STYLE(0),
            0, 0, 0, 0,
            None, // ventana oculta normal (no message-only) para que el menu de la bandeja se cierre bien
            None,
            hinst,
            None,
        )
        .expect("ventana principal");
        let _ = MAIN_HWND.set(main.0 as isize);

        let overlay = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE,
            w!("ClipperOverlay"),
            w!(""),
            WS_POPUP,
            0, 0, OVERLAY_W, OVERLAY_H,
            None,
            None,
            hinst,
            None,
        )
        .expect("ventana overlay");
        let _ = SetLayeredWindowAttributes(overlay, COLORREF(0), 235, LWA_ALPHA);

        let _ = STATE.set(Mutex::new(UiState { tx, overlay }));
        // Aviso pendiente de antes de que existiera la ventana (ej. "Clipper activo").
        if !MESSAGE.lock().unwrap().0.is_empty() {
            show_overlay();
        }

        // Tray
        let nid = tray_data(main, hinst);
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);

        // Installed on this thread, so it needs this message loop to keep running.
        if SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook), hinst, 0).is_err() {
            crate::log!("could not install the keyboard hook; using RegisterHotKey only");
        }
        let hk = crate::pipeline::current_config().hotkey;
        if !register_hotkey(&hk) {
            let label = crate::hotkey::display_str(&hk);
            notify(
                &format!("{label} {}", tr("ocupado", "is taken")),
                tr("Otra app usa el atajo. Cámbialo en Configuración.", "Another app uses this shortcut. Change it in Settings."),
                false,
            );
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            // Tab / Enter / Esc en la ventana de configuracion (salvo capturando un atajo:
            // ahi todas las teclas van a la ventana).
            if let Some(dlg) = crate::settings::hwnd().filter(|_| !crate::settings::capturing()) {
                if IsDialogMessageW(dlg, &msg).as_bool() {
                    continue;
                }
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        std::process::exit(0);
    }
}

unsafe fn tray_data(main: HWND, hinst: HINSTANCE) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: main,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: app_icon(hinst, true),
        ..Default::default()
    };
    let tip = wide(&TOOLTIP.lock().unwrap());
    let n = tip.len().min(nid.szTip.len() - 1);
    nid.szTip[..n].copy_from_slice(&tip[..n]);
    nid
}

/// Icono de la app (recurso 1, assets/clipper.ico) al tamaño del sistema para el dpi actual:
/// chico (bandeja, barra de titulo) o grande (barra de tareas, Alt+Tab). Se carga una vez.
pub unsafe fn app_icon(hinst: HINSTANCE, small: bool) -> HICON {
    static SMALL: OnceLock<isize> = OnceLock::new();
    static LARGE: OnceLock<isize> = OnceLock::new();
    let cell = if small { &SMALL } else { &LARGE };
    let h = *cell.get_or_init(|| {
        let lim = if small { LIM_SMALL } else { LIM_LARGE };
        LoadIconMetric(hinst, PCWSTR(1 as *const u16), lim)
            .or_else(|_| LoadIconW(None, IDI_APPLICATION))
            .map_or(0, |h| h.0 as isize)
    });
    HICON(h as *mut _)
}

fn request_save() {
    send(Request::Save);
}

fn open_output_dir() {
    open_path(&crate::pipeline::current_config().output_dir);
}

fn open_path(p: &std::path::Path) {
    open_url(&p.to_string_lossy());
}

/// Abre una carpeta o una URL con la app predeterminada.
pub fn open_url(target: &str) {
    let w = wide(target);
    unsafe {
        ShellExecuteW(None, w!("open"), PCWSTR(w.as_ptr()), None, None, SW_SHOWNORMAL);
    }
}

/// Pregunta si instalar la actualizacion encontrada (desde cualquier hilo).
pub fn request_update_prompt() {
    unsafe {
        let _ = PostMessageW(main_hwnd(), WM_COMMAND, WPARAM(CMD_UPDATE), LPARAM(0));
    }
}

/// Cierra la app (desde cualquier hilo).
pub fn quit() {
    unsafe {
        let _ = PostMessageW(main_hwnd(), WM_COMMAND, WPARAM(CMD_EXIT), LPARAM(0));
    }
}

unsafe extern "system" fn main_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_HOTKEY if wp.0 as i32 == HOTKEY_ID => {
            shortcut_pressed();
            LRESULT(0)
        }
        WM_TRAY => {
            let ev = (lp.0 & 0xffff) as u32;
            if ev == WM_RBUTTONUP || ev == WM_CONTEXTMENU {
                show_menu(hwnd);
            } else if ev == WM_LBUTTONDBLCLK {
                crate::settings::open();
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            match wp.0 & 0xffff {
                CMD_SAVE => request_save(),
                CMD_OPEN => open_output_dir(),
                CMD_CONFIG => crate::settings::open(),
                CMD_UPDATE => crate::update::prompt(hwnd),
                CMD_CHECK => crate::update::spawn_check(true),
                CMD_EXIT => PostQuitMessage(0),
                _ => {}
            }
            LRESULT(0)
        }
        WM_NOTIFY_RESULT => {
            show_overlay();
            LRESULT(0)
        }
        WM_TOOLTIP => {
            let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
            let nid = tray_data(hwnd, hinst);
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

unsafe fn show_menu(hwnd: HWND) {
    let menu = CreatePopupMenu().unwrap();
    let save = wide(&format!("{}\t{}", tr("Guardar clip", "Save clip"), hotkey_label()));
    let open = wide(tr("Abrir carpeta de clips", "Open clips folder"));
    let config = wide(tr("Configuración…", "Settings…"));
    let exit = wide(tr("Salir", "Exit"));
    let update = crate::update::available();
    if let Some(u) = &update {
        let t = wide(&format!("{} v{}…", tr("Actualizar a", "Update to"), u.version));
        let _ = AppendMenuW(menu, MF_STRING, CMD_UPDATE, PCWSTR(t.as_ptr()));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    }
    let _ = AppendMenuW(menu, MF_STRING, CMD_SAVE, PCWSTR(save.as_ptr()));
    let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN, PCWSTR(open.as_ptr()));
    let _ = AppendMenuW(menu, MF_STRING, CMD_CONFIG, PCWSTR(config.as_ptr()));
    if update.is_none() {
        let t = wide(tr("Buscar actualizaciones", "Check for updates"));
        let _ = AppendMenuW(menu, MF_STRING, CMD_CHECK, PCWSTR(t.as_ptr()));
    }
    let _ = SetMenuDefaultItem(menu, CMD_CONFIG as u32, 0);
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    let _ = AppendMenuW(menu, MF_STRING, CMD_EXIT, PCWSTR(exit.as_ptr()));
    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let _ = SetForegroundWindow(hwnd);
    let _ = TrackPopupMenu(menu, TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, pt.x, pt.y, 0, hwnd, None);
    let _ = DestroyMenu(menu);
}

unsafe fn show_overlay() {
    let Some(s) = STATE.get() else { return };
    let overlay = s.lock().unwrap().overlay;
    // Esquina inferior derecha del area de trabajo del monitor principal.
    let mut wa = RECT::default();
    let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut wa as *mut _ as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    let x = wa.right - OVERLAY_W - 16;
    let y = wa.bottom - OVERLAY_H - 16;
    let _ = SetWindowPos(overlay, HWND_TOPMOST, x, y, OVERLAY_W, OVERLAY_H, SWP_NOACTIVATE | SWP_SHOWWINDOW);
    let _ = InvalidateRect(overlay, None, true);
    let _ = UpdateWindow(overlay);
    SetTimer(overlay, TIMER_HIDE, 2800, None);
}

unsafe extern "system" fn overlay_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => {
            let _ = KillTimer(hwnd, TIMER_HIDE);
            let _ = ShowWindow(hwnd, SW_HIDE);
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let (title, detail, ok) = MESSAGE.lock().unwrap().clone();

            let bg = CreateSolidBrush(COLORREF(0x00201c1c));
            FillRect(hdc, &rc, bg);
            let _ = DeleteObject(bg);
            // Barra de color a la izquierda: verde ok, rojo error.
            let accent = CreateSolidBrush(if ok { COLORREF(0x0050c878) } else { COLORREF(0x004040e0) });
            let bar = RECT { left: 0, top: 0, right: 6, bottom: rc.bottom };
            FillRect(hdc, &bar, accent);
            let _ = DeleteObject(accent);

            SetBkMode(hdc, TRANSPARENT);
            let f1 = CreateFontW(22, 0, 0, 0, FW_SEMIBOLD.0 as i32, 0, 0, 0, DEFAULT_CHARSET.0 as u32, OUT_DEFAULT_PRECIS.0 as u32, CLIP_DEFAULT_PRECIS.0 as u32, CLEARTYPE_QUALITY.0 as u32, 0, w!("Segoe UI"));
            let f2 = CreateFontW(16, 0, 0, 0, FW_NORMAL.0 as i32, 0, 0, 0, DEFAULT_CHARSET.0 as u32, OUT_DEFAULT_PRECIS.0 as u32, CLIP_DEFAULT_PRECIS.0 as u32, CLEARTYPE_QUALITY.0 as u32, 0, w!("Segoe UI"));

            let old = SelectObject(hdc, f1);
            SetTextColor(hdc, COLORREF(0x00ffffff));
            let mut t = wide(&title);
            t.pop();
            let mut r1 = RECT { left: 20, top: 8, right: rc.right - 10, bottom: 34 };
            DrawTextW(hdc, &mut t, &mut r1, DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS);

            SelectObject(hdc, f2);
            SetTextColor(hdc, COLORREF(0x00c8c8c8));
            let mut d = wide(&detail);
            d.pop();
            let mut r2 = RECT { left: 20, top: 36, right: rc.right - 10, bottom: rc.bottom - 6 };
            DrawTextW(hdc, &mut d, &mut r2, DT_LEFT | DT_SINGLELINE | DT_PATH_ELLIPSIS);

            SelectObject(hdc, old);
            let _ = DeleteObject(f1);
            let _ = DeleteObject(f2);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
