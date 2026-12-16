//! Ventana de configuracion: Win32 puro con controles estandar en modo oscuro. Solo existe
//! mientras esta abierta (se crea al abrirla y se destruye al cerrarla, con sus fuentes y
//! pinceles), asi que cerrada no cuesta nada. Al guardar manda la config nueva al hilo de
//! control, que reinicia el pipeline en caliente y escribe el TOML.

use crate::capture;
use crate::config::{Codec, Config, Source, QUALITY_PRESETS};
use crate::pipeline::{self, Request};
use crate::ui::{self, wide};
use std::cell::RefCell;
use std::path::PathBuf;
use windows::core::{w, PCSTR, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::UI::Controls::{SetWindowTheme, BST_CHECKED};
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

// Colores (COLORREF es 0x00BBGGRR). Mismo fondo que el aviso flotante.
const BG: COLORREF = COLORREF(0x00201c1c);
const FIELD_BG: COLORREF = COLORREF(0x002e2a2a);
const TEXT: COLORREF = COLORREF(0x00ececec);
const TEXT_DIM: COLORREF = COLORREF(0x00a8a8a8);
const ACCENT: COLORREF = COLORREF(0x0050c878);

const ID_OK: i32 = 1; // IDOK: Enter
const ID_CANCEL: i32 = 2; // IDCANCEL: Esc
const ID_SOURCE: i32 = 10;
const ID_REFRESH: i32 = 11;
const ID_RES: i32 = 12;
const ID_FPS: i32 = 13;
const ID_CODEC: i32 = 14;
const ID_QUALITY: i32 = 15;
const ID_KBPS: i32 = 16;
const ID_SECS: i32 = 17;
const ID_SECS_EDIT: i32 = 18;
const ID_AUDIO: i32 = 19;
const ID_AUDIO_LBL: i32 = 20;
const ID_DIR: i32 = 21;
const ID_BROWSE: i32 = 22;
const ID_RAM: i32 = 23;
const ID_LABEL: i32 = 50; // etiquetas de la columna izquierda (50..)
const ID_UNIT: i32 = 70; // "kbps", "s"

const SS_NOTIFY: u32 = 0x0100;
const SECONDS: [u32; 4] = [15, 30, 60, 120];
const HEIGHTS: [(u32, &str); 3] = [(0, "Nativa"), (1080, "1080p"), (720, "720p")];

/// Ancho del cliente en px a 96 dpi.
const CLIENT_W: i32 = 470;
const CLIENT_H: i32 = 418;

#[derive(Clone)]
enum SrcItem {
    Monitor(u32),
    Window { exe: String, title: String },
}

struct State {
    hwnd: HWND,
    sources: Vec<SrcItem>,
    codecs: Vec<Codec>,
    heights: Vec<u32>,
    font: HFONT,
    bg: HBRUSH,
    field_bg: HBRUSH,
    output_dir: PathBuf,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

/// HWND de la ventana si esta abierta (para IsDialogMessage en el bucle de mensajes).
pub fn hwnd() -> Option<HWND> {
    STATE.with(|s| s.borrow().as_ref().map(|s| s.hwnd))
}

/// Abre la ventana (o la trae al frente si ya esta abierta). Solo desde el hilo de UI.
pub fn open() {
    if let Some(h) = hwnd() {
        unsafe {
            let _ = ShowWindow(h, SW_RESTORE);
            let _ = SetForegroundWindow(h);
        }
        return;
    }
    unsafe {
        if let Err(e) = create() {
            crate::log!("no se pudo abrir la configuracion: {e}");
        }
    }
}

// ---------------------------------------------------------------------------------------
// Modo oscuro (API no documentada de uxtheme, la misma que usan Explorer y Notepad++).

unsafe fn enable_dark_menus_and_scrollbars() {
    type SetPreferredAppMode = unsafe extern "system" fn(i32) -> i32;
    type FlushMenuThemes = unsafe extern "system" fn();
    let Ok(ux) = LoadLibraryW(w!("uxtheme.dll")) else { return };
    // 135 = SetPreferredAppMode(ForceDark = 2), 136 = FlushMenuThemes
    if let Some(f) = GetProcAddress(ux, PCSTR(135 as *const u8)) {
        let f: SetPreferredAppMode = std::mem::transmute(f);
        f(2);
    }
    if let Some(f) = GetProcAddress(ux, PCSTR(136 as *const u8)) {
        let f: FlushMenuThemes = std::mem::transmute(f);
        f();
    }
}

unsafe fn allow_dark_for_window(hwnd: HWND) {
    type AllowDarkModeForWindow = unsafe extern "system" fn(HWND, BOOL) -> BOOL;
    if let Ok(ux) = LoadLibraryW(w!("uxtheme.dll")) {
        // 133 = AllowDarkModeForWindow
        if let Some(f) = GetProcAddress(ux, PCSTR(133 as *const u8)) {
            let f: AllowDarkModeForWindow = std::mem::transmute(f);
            let _ = f(hwnd, true.into());
        }
    }
}

// ---------------------------------------------------------------------------------------
// Creacion

unsafe fn create() -> windows::core::Result<()> {
    let hinst: HINSTANCE = GetModuleHandleW(None)?.into();
    let wc = WNDCLASSW {
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinst,
        lpszClassName: w!("ClipperSettings"),
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        hIcon: ui::load_app_icon(hinst),
        ..Default::default()
    };
    RegisterClassW(&wc); // falla sin consecuencias si ya estaba registrada
    enable_dark_menus_and_scrollbars();

    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
    let hwnd = CreateWindowExW(
        WS_EX_CONTROLPARENT,
        w!("ClipperSettings"),
        w!("Clipper - Configuración"),
        style,
        CW_USEDEFAULT,
        CW_USEDEFAULT,
        CLIENT_W,
        CLIENT_H,
        None,
        None,
        hinst,
        None,
    )?;
    let on: BOOL = true.into();
    let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &on as *const _ as *const _, 4);
    allow_dark_for_window(hwnd);

    let cfg = pipeline::current_config();
    STATE.with(|s| {
        *s.borrow_mut() = Some(State {
            hwnd,
            sources: Vec::new(),
            codecs: Vec::new(),
            heights: Vec::new(),
            font: HFONT::default(),
            bg: CreateSolidBrush(BG),
            field_bg: CreateSolidBrush(FIELD_BG),
            output_dir: cfg.output_dir.clone(),
        })
    });

    build_controls(hwnd, hinst);
    fill(hwnd, &cfg);
    layout(hwnd);

    // Centrada en el area de trabajo del monitor donde esta el cursor.
    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTOPRIMARY);
    let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = GetMonitorInfoW(mon, &mut mi);
    let mut wr = RECT::default();
    let _ = GetWindowRect(hwnd, &mut wr);
    let (ww, wh) = (wr.right - wr.left, wr.bottom - wr.top);
    let wa = mi.rcWork;
    let _ = SetWindowPos(
        hwnd,
        None,
        wa.left + (wa.right - wa.left - ww) / 2,
        wa.top + (wa.bottom - wa.top - wh) / 2,
        0,
        0,
        SWP_NOSIZE | SWP_NOZORDER,
    );
    // Al mover de monitor puede cambiar el dpi (WM_DPICHANGED ya re-hizo el layout).
    let _ = ShowWindow(hwnd, SW_SHOW);
    let _ = SetForegroundWindow(hwnd);
    if let Ok(c) = GetDlgItem(hwnd, ID_SOURCE) {
        let _ = SetFocus(c);
    }
    Ok(())
}

unsafe fn child(parent: HWND, hinst: HINSTANCE, class: PCWSTR, text: &str, style: u32, id: i32) -> HWND {
    let t = wide(text);
    CreateWindowExW(
        WINDOW_EX_STYLE(0),
        class,
        PCWSTR(t.as_ptr()),
        WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | style),
        0,
        0,
        10,
        10,
        parent,
        HMENU(id as isize as *mut _),
        hinst,
        None,
    )
    .unwrap_or_default()
}

const LABELS: [&str; 8] = ["Fuente", "Resolución", "FPS", "Codec", "Calidad", "Segundos atrás", "Audio", "Carpeta"];

unsafe fn build_controls(hwnd: HWND, hinst: HINSTANCE) {
    let combo = (CBS_DROPDOWNLIST as u32) | WS_TABSTOP.0 | WS_VSCROLL.0;
    let edit = (ES_AUTOHSCROLL as u32) | WS_TABSTOP.0;
    let num = edit | ES_NUMBER as u32;
    for (i, l) in LABELS.iter().enumerate() {
        child(hwnd, hinst, w!("STATIC"), l, 0, ID_LABEL + i as i32);
    }
    let cb = |id| child(hwnd, hinst, w!("COMBOBOX"), "", combo, id);
    let source = cb(ID_SOURCE);
    child(hwnd, hinst, w!("BUTTON"), "↻", WS_TABSTOP.0 | BS_PUSHBUTTON as u32, ID_REFRESH);
    cb(ID_RES);
    cb(ID_FPS);
    cb(ID_CODEC);
    cb(ID_QUALITY);
    child(hwnd, hinst, w!("EDIT"), "", num, ID_KBPS);
    child(hwnd, hinst, w!("STATIC"), "kbps", 0, ID_UNIT);
    cb(ID_SECS);
    child(hwnd, hinst, w!("EDIT"), "", num, ID_SECS_EDIT);
    child(hwnd, hinst, w!("STATIC"), "s", 0, ID_UNIT + 1);
    child(hwnd, hinst, w!("BUTTON"), "", WS_TABSTOP.0 | BS_AUTOCHECKBOX as u32, ID_AUDIO);
    // El texto del checkbox va aparte: con tema oscuro el control ignora el color de texto.
    child(hwnd, hinst, w!("STATIC"), "Grabar el audio del sistema", SS_NOTIFY, ID_AUDIO_LBL);
    child(hwnd, hinst, w!("EDIT"), "", edit | ES_READONLY as u32, ID_DIR);
    child(hwnd, hinst, w!("BUTTON"), "…", WS_TABSTOP.0 | BS_PUSHBUTTON as u32, ID_BROWSE);
    child(hwnd, hinst, w!("STATIC"), "", 0, ID_RAM);
    child(hwnd, hinst, w!("BUTTON"), "Guardar", WS_TABSTOP.0 | BS_DEFPUSHBUTTON as u32, ID_OK);
    child(hwnd, hinst, w!("BUTTON"), "Cancelar", WS_TABSTOP.0 | BS_PUSHBUTTON as u32, ID_CANCEL);

    // Temas oscuros de los controles comunes (Windows 10 1809+).
    for id in [ID_SOURCE, ID_RES, ID_FPS, ID_CODEC, ID_QUALITY, ID_SECS, ID_KBPS, ID_SECS_EDIT, ID_DIR] {
        if let Ok(c) = GetDlgItem(hwnd, id) {
            let _ = SetWindowTheme(c, w!("DarkMode_CFD"), None);
        }
    }
    for id in [ID_REFRESH, ID_AUDIO, ID_BROWSE, ID_OK, ID_CANCEL] {
        if let Ok(c) = GetDlgItem(hwnd, id) {
            allow_dark_for_window(c);
            let _ = SetWindowTheme(c, w!("DarkMode_Explorer"), None);
        }
    }
    let _ = source;
}

// ---------------------------------------------------------------------------------------
// Helpers de controles

unsafe fn item(hwnd: HWND, id: i32) -> HWND {
    GetDlgItem(hwnd, id).unwrap_or_default()
}

unsafe fn cb_reset(hwnd: HWND, id: i32) {
    SendMessageW(item(hwnd, id), CB_RESETCONTENT, WPARAM(0), LPARAM(0));
}

unsafe fn cb_add(hwnd: HWND, id: i32, text: &str) {
    let t = wide(text);
    SendMessageW(item(hwnd, id), CB_ADDSTRING, WPARAM(0), LPARAM(t.as_ptr() as isize));
}

unsafe fn cb_set(hwnd: HWND, id: i32, idx: usize) {
    SendMessageW(item(hwnd, id), CB_SETCURSEL, WPARAM(idx), LPARAM(0));
}

unsafe fn cb_get(hwnd: HWND, id: i32) -> usize {
    let r = SendMessageW(item(hwnd, id), CB_GETCURSEL, WPARAM(0), LPARAM(0)).0;
    if r < 0 {
        0
    } else {
        r as usize
    }
}

unsafe fn set_text(hwnd: HWND, id: i32, text: &str) {
    let t = wide(text);
    let _ = SetWindowTextW(item(hwnd, id), PCWSTR(t.as_ptr()));
}

unsafe fn get_text(hwnd: HWND, id: i32) -> String {
    let mut buf = [0u16; 1024];
    let n = GetWindowTextW(item(hwnd, id), &mut buf);
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

unsafe fn enable(hwnd: HWND, id: i32, on: bool) {
    let _ = EnableWindow(item(hwnd, id), on);
}

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.borrow_mut().as_mut().map(f))
}

// ---------------------------------------------------------------------------------------
// Valores

unsafe fn fill_sources(hwnd: HWND, cfg: &Config) {
    cb_reset(hwnd, ID_SOURCE);
    let mut sources = Vec::new();
    let mut sel = 0;
    for (i, m) in capture::list_monitors().iter().enumerate() {
        // El principal se guarda como 0 para que no dependa del orden de enumeracion.
        let idx = if m.primary { 0 } else { i as u32 + 1 };
        let label = format!(
            "Pantalla {}: {}×{}{}",
            i + 1,
            m.width,
            m.height,
            if m.primary { " (principal)" } else { "" }
        );
        if cfg.source == Source::Monitor && (cfg.monitor == idx || cfg.monitor == i as u32 + 1) {
            sel = sources.len();
        }
        cb_add(hwnd, ID_SOURCE, &label);
        sources.push(SrcItem::Monitor(idx));
    }
    let windows = capture::list_windows();
    // Ventana configurada: la del mismo ejecutable y titulo; si no, la primera del ejecutable.
    let (mut win_sel, mut exact) = (None, false);
    for wi in &windows {
        let title: String = if wi.title.chars().count() > 70 { wi.title.chars().take(70).collect::<String>() + "…" } else { wi.title.clone() };
        cb_add(hwnd, ID_SOURCE, &format!("Ventana: {} [{}]", title, wi.exe));
        if cfg.source == Source::Window && wi.exe.eq_ignore_ascii_case(&cfg.window_exe) && !exact {
            exact = wi.title == cfg.window_title;
            if exact || win_sel.is_none() {
                win_sel = Some(sources.len());
            }
        }
        sources.push(SrcItem::Window { exe: wi.exe.clone(), title: wi.title.clone() });
    }
    if let Some(i) = win_sel {
        sel = i;
    }
    if cfg.source == Source::Window && !windows.iter().any(|w| w.exe.eq_ignore_ascii_case(&cfg.window_exe)) {
        // La ventana configurada no esta abierta: se ofrece igual para no perder la eleccion.
        cb_add(hwnd, ID_SOURCE, &format!("Ventana: {} [{}] (no abierta)", cfg.window_title, cfg.window_exe));
        sel = sources.len();
        sources.push(SrcItem::Window { exe: cfg.window_exe.clone(), title: cfg.window_title.clone() });
    }
    cb_set(hwnd, ID_SOURCE, sel);
    let dpi = GetDpiForWindow(hwnd).max(96);
    SendMessageW(item(hwnd, ID_SOURCE), CB_SETDROPPEDWIDTH, WPARAM((560 * dpi / 96) as usize), LPARAM(0));
    with_state(|s| s.sources = sources);
}

unsafe fn fill(hwnd: HWND, cfg: &Config) {
    fill_sources(hwnd, cfg);

    let mut heights: Vec<u32> = HEIGHTS.iter().map(|h| h.0).collect();
    for (_, l) in HEIGHTS {
        cb_add(hwnd, ID_RES, l);
    }
    if !heights.contains(&cfg.output_height) {
        cb_add(hwnd, ID_RES, &format!("{}p", cfg.output_height));
        heights.push(cfg.output_height);
    }
    cb_set(hwnd, ID_RES, heights.iter().position(|&h| h == cfg.output_height).unwrap_or(0));
    with_state(|s| s.heights = heights);

    cb_add(hwnd, ID_FPS, "30");
    cb_add(hwnd, ID_FPS, "60");
    cb_set(hwnd, ID_FPS, if cfg.fps == 30 { 0 } else { 1 });

    let mut codecs = vec![Codec::Hevc, Codec::H264];
    if cfg.codec == Codec::Av1 || crate::video::hardware_encoder_available(Codec::Av1) {
        codecs.push(Codec::Av1);
    }
    for c in &codecs {
        cb_add(hwnd, ID_CODEC, c.label());
    }
    cb_set(hwnd, ID_CODEC, codecs.iter().position(|&c| c == cfg.codec).unwrap_or(0));
    with_state(|s| s.codecs = codecs);

    for (name, kbps) in QUALITY_PRESETS {
        cb_add(hwnd, ID_QUALITY, &format!("{name} ({} Mbps)", kbps / 1000));
    }
    cb_add(hwnd, ID_QUALITY, "Personalizado (avanzado)");
    let q = QUALITY_PRESETS.iter().position(|p| p.1 == cfg.bitrate_kbps).unwrap_or(QUALITY_PRESETS.len());
    cb_set(hwnd, ID_QUALITY, q);
    set_text(hwnd, ID_KBPS, &cfg.bitrate_kbps.to_string());

    for s in SECONDS {
        cb_add(hwnd, ID_SECS, &format!("{s} s"));
    }
    cb_add(hwnd, ID_SECS, "Personalizado");
    cb_set(hwnd, ID_SECS, SECONDS.iter().position(|&s| s == cfg.buffer_seconds).unwrap_or(SECONDS.len()));
    set_text(hwnd, ID_SECS_EDIT, &cfg.buffer_seconds.to_string());

    SendMessageW(item(hwnd, ID_AUDIO), BM_SETCHECK, WPARAM(if cfg.audio { BST_CHECKED.0 as usize } else { 0 }), LPARAM(0));
    set_text(hwnd, ID_DIR, &cfg.output_dir.to_string_lossy());
    sync(hwnd);
}

/// Habilita los campos "personalizado" y recalcula la RAM estimada.
unsafe fn sync(hwnd: HWND) {
    let custom_q = cb_get(hwnd, ID_QUALITY) >= QUALITY_PRESETS.len();
    if !custom_q {
        let kbps = QUALITY_PRESETS[cb_get(hwnd, ID_QUALITY)].1.to_string();
        if get_text(hwnd, ID_KBPS) != kbps {
            set_text(hwnd, ID_KBPS, &kbps);
        }
    }
    enable(hwnd, ID_KBPS, custom_q);
    let custom_s = cb_get(hwnd, ID_SECS) >= SECONDS.len();
    if !custom_s {
        let secs = SECONDS[cb_get(hwnd, ID_SECS)].to_string();
        if get_text(hwnd, ID_SECS_EDIT) != secs {
            set_text(hwnd, ID_SECS_EDIT, &secs);
        }
    }
    enable(hwnd, ID_SECS_EDIT, custom_s);

    let text = match read(hwnd) {
        Ok(cfg) => {
            let (mean, peak) = cfg.estimated_ram_mb();
            let mut t = format!("RAM estimada: ~{mean} MB (hasta ~{peak} MB en escenas con mucho movimiento)");
            if peak > cfg.max_buffer_mb {
                t += &format!("\nTope max_buffer_mb = {} MB: si se llega, el clip sale más corto.", cfg.max_buffer_mb);
            }
            t
        }
        Err(e) => e,
    };
    set_text(hwnd, ID_RAM, &text);
}

/// Arma la config a partir de los controles (sobre la config activa, para conservar las
/// claves que la ventana no muestra).
unsafe fn read(hwnd: HWND) -> Result<Config, String> {
    let mut cfg = pipeline::current_config();
    let (sources, codecs, heights, dir) =
        with_state(|s| (s.sources.clone(), s.codecs.clone(), s.heights.clone(), s.output_dir.clone())).ok_or("sin estado")?;
    match sources.get(cb_get(hwnd, ID_SOURCE)) {
        Some(SrcItem::Monitor(i)) => {
            cfg.source = Source::Monitor;
            cfg.monitor = *i;
        }
        Some(SrcItem::Window { exe, title }) => {
            cfg.source = Source::Window;
            cfg.window_exe = exe.clone();
            cfg.window_title = title.clone();
        }
        None => {}
    }
    cfg.output_height = heights.get(cb_get(hwnd, ID_RES)).copied().unwrap_or(0);
    cfg.fps = if cb_get(hwnd, ID_FPS) == 0 { 30 } else { 60 };
    cfg.codec = codecs.get(cb_get(hwnd, ID_CODEC)).copied().unwrap_or(Codec::Hevc);
    let kbps: u32 = get_text(hwnd, ID_KBPS).trim().parse().map_err(|_| "Bitrate inválido".to_string())?;
    if !(1000..=150_000).contains(&kbps) {
        return Err("El bitrate tiene que estar entre 1000 y 150000 kbps".into());
    }
    cfg.bitrate_kbps = kbps;
    let secs: u32 = get_text(hwnd, ID_SECS_EDIT).trim().parse().map_err(|_| "Segundos inválidos".to_string())?;
    if !(5..=600).contains(&secs) {
        return Err("Los segundos tienen que estar entre 5 y 600".into());
    }
    cfg.buffer_seconds = secs;
    cfg.audio = SendMessageW(item(hwnd, ID_AUDIO), BM_GETCHECK, WPARAM(0), LPARAM(0)).0 == BST_CHECKED.0 as isize;
    cfg.output_dir = dir;
    Ok(cfg)
}

// ---------------------------------------------------------------------------------------
// Layout (en px a 96 dpi, escalado al dpi del monitor)

unsafe fn layout(hwnd: HWND) {
    let dpi = GetDpiForWindow(hwnd).max(96) as i32;
    let s = |v: i32| v * dpi / 96;

    let font = CreateFontW(
        -(9 * dpi / 72),
        0,
        0,
        0,
        FW_NORMAL.0 as i32,
        0,
        0,
        0,
        DEFAULT_CHARSET.0 as u32,
        OUT_DEFAULT_PRECIS.0 as u32,
        CLIP_DEFAULT_PRECIS.0 as u32,
        CLEARTYPE_QUALITY.0 as u32,
        0,
        w!("Segoe UI"),
    );
    let old = with_state(|st| std::mem::replace(&mut st.font, font)).unwrap_or_default();

    let place = |id: i32, x: i32, y: i32, w: i32, h: i32| {
        let c = item(hwnd, id);
        let _ = SetWindowPos(c, None, s(x), s(y), s(w), s(h), SWP_NOZORDER | SWP_NOACTIVATE);
        SendMessageW(c, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
    };
    let (lx, lw, cx, row, pad) = (18, 110, 132, 38, 18);
    let cw = CLIENT_W - cx - pad; // ancho de la columna de controles
    let label_dy = 4; // centra la etiqueta con un combo de 24 px
    let mut y = 18;
    for i in 0..LABELS.len() as i32 {
        place(ID_LABEL + i, lx, y + row * i + label_dy, lw, 20);
    }
    place(ID_SOURCE, cx, y, cw - 36, 300);
    place(ID_REFRESH, cx + cw - 30, y - 1, 30, 26);
    y += row;
    place(ID_RES, cx, y, 150, 200);
    y += row;
    place(ID_FPS, cx, y, 150, 200);
    y += row;
    place(ID_CODEC, cx, y, 150, 200);
    y += row;
    place(ID_QUALITY, cx, y, 190, 200);
    place(ID_KBPS, cx + 200, y + 1, 76, 22);
    place(ID_UNIT, cx + 282, y + label_dy, 40, 20);
    y += row;
    place(ID_SECS, cx, y, 190, 200);
    place(ID_SECS_EDIT, cx + 200, y + 1, 76, 22);
    place(ID_UNIT + 1, cx + 282, y + label_dy, 20, 20);
    y += row;
    place(ID_AUDIO, cx, y + 3, 18, 18);
    place(ID_AUDIO_LBL, cx + 24, y + label_dy, 240, 20);
    y += row;
    place(ID_DIR, cx, y + 1, cw - 36, 22);
    place(ID_BROWSE, cx + cw - 30, y - 1, 30, 26);
    y += row + 4;
    place(ID_RAM, lx, y, CLIENT_W - lx - pad, 40);
    let by = CLIENT_H - 18 - 30;
    place(ID_CANCEL, CLIENT_W - pad - 100, by, 100, 30);
    place(ID_OK, CLIENT_W - pad - 100 - 10 - 100, by, 100, 30);

    // Tamaño de la ventana para que el cliente mida CLIENT_W x CLIENT_H al dpi actual.
    let mut rc = RECT { left: 0, top: 0, right: s(CLIENT_W), bottom: s(CLIENT_H) };
    let style = WINDOW_STYLE(GetWindowLongW(hwnd, GWL_STYLE) as u32);
    let _ = AdjustWindowRectExForDpi(&mut rc, style, false, WS_EX_CONTROLPARENT, dpi as u32);
    let _ = SetWindowPos(hwnd, None, 0, 0, rc.right - rc.left, rc.bottom - rc.top, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);

    if !old.is_invalid() {
        let _ = DeleteObject(old);
    }
    let _ = InvalidateRect(hwnd, None, true);
}

// ---------------------------------------------------------------------------------------
// Acciones

unsafe fn browse(hwnd: HWND) {
    let r = (|| -> windows::core::Result<Option<String>> {
        let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dlg.SetOptions(dlg.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)?;
        dlg.SetTitle(w!("Carpeta donde guardar los clips"))?;
        let current = with_state(|s| s.output_dir.clone()).unwrap_or_default();
        let cw = wide(&current.to_string_lossy());
        if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(cw.as_ptr()), None) {
            let _ = dlg.SetFolder(&item);
        }
        if dlg.Show(hwnd).is_err() {
            return Ok(None); // cancelado
        }
        let item = dlg.GetResult()?;
        let p = item.GetDisplayName(SIGDN_FILESYSPATH)?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        Ok(s)
    })();
    match r {
        Ok(Some(path)) => {
            set_text(hwnd, ID_DIR, &path);
            with_state(|s| s.output_dir = PathBuf::from(path));
        }
        Ok(None) => {}
        Err(e) => crate::log!("selector de carpeta: {e}"),
    }
}

unsafe fn save_and_close(hwnd: HWND) {
    match read(hwnd) {
        Ok(cfg) => {
            ui::send(Request::Apply(cfg.sanitized()));
            let _ = DestroyWindow(hwnd);
        }
        Err(e) => {
            let t = wide(&e);
            MessageBoxW(hwnd, PCWSTR(t.as_ptr()), w!("Clipper"), MB_ICONWARNING | MB_OK);
        }
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = (wp.0 & 0xffff) as i32;
            let code = ((wp.0 >> 16) & 0xffff) as u32;
            match id {
                ID_OK => save_and_close(hwnd),
                ID_CANCEL => {
                    let _ = DestroyWindow(hwnd);
                }
                ID_BROWSE => browse(hwnd),
                ID_REFRESH => {
                    if let Ok(cfg) = read(hwnd) {
                        fill_sources(hwnd, &cfg);
                    }
                }
                ID_AUDIO_LBL if code == STN_CLICKED => {
                    let c = item(hwnd, ID_AUDIO);
                    let on = SendMessageW(c, BM_GETCHECK, WPARAM(0), LPARAM(0)).0 == BST_CHECKED.0 as isize;
                    SendMessageW(c, BM_SETCHECK, WPARAM(if on { 0 } else { BST_CHECKED.0 as usize }), LPARAM(0));
                    sync(hwnd);
                }
                ID_AUDIO => sync(hwnd),
                ID_QUALITY | ID_SECS | ID_CODEC | ID_FPS | ID_RES if code == CBN_SELCHANGE => sync(hwnd),
                ID_KBPS | ID_SECS_EDIT if code == EN_CHANGE => {
                    // Solo recalcula la RAM (sync reescribiria lo que se esta tipeando).
                    let text = match read(hwnd) {
                        Ok(cfg) => {
                            let (mean, peak) = cfg.estimated_ram_mb();
                            format!("RAM estimada: ~{mean} MB (hasta ~{peak} MB en escenas con mucho movimiento)")
                        }
                        Err(e) => e,
                    };
                    set_text(hwnd, ID_RAM, &text);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX | WM_CTLCOLORBTN => {
            let hdc = HDC(wp.0 as *mut _);
            let ctl = HWND(lp.0 as *mut _);
            let id = GetDlgCtrlID(ctl);
            let field = msg == WM_CTLCOLOREDIT || msg == WM_CTLCOLORLISTBOX || id == ID_DIR || id == ID_KBPS || id == ID_SECS_EDIT;
            let color = match id {
                ID_RAM => ACCENT,
                ID_UNIT | 71 => TEXT_DIM,
                _ if (ID_LABEL..ID_LABEL + LABELS.len() as i32).contains(&id) => TEXT_DIM,
                _ => TEXT,
            };
            SetTextColor(hdc, color);
            SetBkColor(hdc, if field { FIELD_BG } else { BG });
            let brush = with_state(|s| if field { s.field_bg } else { s.bg }).unwrap_or_default();
            LRESULT(brush.0 as isize)
        }
        WM_ERASEBKGND => {
            let hdc = HDC(wp.0 as *mut _);
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            if let Some(b) = with_state(|s| s.bg) {
                FillRect(hdc, &rc, b);
            }
            LRESULT(1)
        }
        WM_DPICHANGED => {
            let r = &*(lp.0 as *const RECT);
            let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            layout(hwnd);
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            // Libera todo: con la ventana cerrada no queda nada vivo.
            if let Some(st) = STATE.with(|s| s.borrow_mut().take()) {
                let _ = DeleteObject(st.font);
                let _ = DeleteObject(st.bg);
                let _ = DeleteObject(st.field_bg);
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
