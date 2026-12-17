//! Ventana de configuracion dibujada con Direct2D + DirectWrite (sin controles estandar):
//! tarjetas, controles segmentados con selector deslizante, switches animados, steppers y un
//! medidor de RAM. Todo (fabricas, render target, fuentes) se crea al abrir y se libera al
//! cerrar, asi que cerrada no cuesta nada. Al guardar manda la config al hilo de control,
//! que reinicia el pipeline en caliente y escribe el TOML.
//!
//! Es "modo inmediato": cada WM_PAINT dibuja todo y registra las zonas clicables (`hits`);
//! el mouse se resuelve contra las zonas del ultimo frame.

use crate::capture::{self, MonitorInfo};
use crate::config::{Codec, Config, Source, QUALITY_PRESETS};
use crate::hotkey::{self, Hotkey};
use crate::i18n::{self, tr, Lang};
use crate::pipeline::{self, Request};
use crate::ui::{self, wide};
use std::cell::RefCell;
use std::path::PathBuf;
use windows::core::{w, PCSTR, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_CONTROL, VK_ESCAPE, VK_LWIN, VK_MENU,
    VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

// ---------------------------------------------------------------------------------------
// Paleta (0xRRGGBB). Fondo y acento verde iguales al aviso flotante.

pub(crate) const C_BG: u32 = 0x141418;
pub(crate) const C_CARD: u32 = 0x1d1d23;
pub(crate) const C_BORDER: u32 = 0x2a2a33;
pub(crate) const C_FIELD: u32 = 0x27272f;
pub(crate) const C_FIELD_HOVER: u32 = 0x31313b;
pub(crate) const C_THUMB: u32 = 0x40404d;
pub(crate) const C_TEXT: u32 = 0xf0f0f4;
pub(crate) const C_DIM: u32 = 0x9d9daa;
pub(crate) const C_FAINT: u32 = 0x62626e;
pub(crate) const C_ACCENT: u32 = 0x78c850;
pub(crate) const C_ACCENT_HOVER: u32 = 0x8ad664;
pub(crate) const C_ON_ACCENT: u32 = 0x0f1d09;
pub(crate) const C_WARN: u32 = 0xe8b04a;
pub(crate) const C_KNOB_OFF: u32 = 0xb4b4c0;
pub(crate) const C_KNOB_ON: u32 = 0xffffff;

// Medidas en DIP (px a 96 dpi).
const WIN_W: f32 = 884.0;
const WIN_H: f32 = 692.0;
const MARGIN: f32 = 24.0;
const LEFT_W: f32 = 430.0;
const GAP: f32 = 16.0;
const RIGHT_X: f32 = MARGIN + LEFT_W + GAP;
const RIGHT_W: f32 = WIN_W - RIGHT_X - MARGIN;
const COLS_Y: f32 = 88.0;
const ROW_H: f32 = 44.0;
const AUDIO_ROW_H: f32 = 56.0;
const LABEL_W: f32 = 130.0;

const SECONDS: [u32; 4] = [15, 30, 60, 120];
/// Bitrates tipicos en kbps (incluyen los de los presets de calidad).
const BITRATES: [u32; 7] = [6000, 10000, 15000, 20000, 25000, 35000, 50000];
const HEIGHTS: [u32; 3] = [0, 1080, 720];
const LANGS: [Lang; 3] = [Lang::Auto, Lang::En, Lang::Es];

const TIMER_ANIM: usize = 1;
const TIMER_REPEAT: usize = 2;
const ID_OK: usize = 1; // IDOK: Enter (via IsDialogMessage)
const ID_CANCEL: usize = 2; // IDCANCEL: Esc
const MENU_BASE: u32 = 1000;
const WM_MOUSELEAVE_: u32 = 0x02A3;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Group {
    Res = 0,
    Fps = 1,
    Codec = 2,
    Quality = 3,
    Secs = 4,
    Bitrate = 5,
    Lang = 6,
}

const GROUPS: [Group; 7] = [Group::Res, Group::Fps, Group::Codec, Group::Quality, Group::Secs, Group::Bitrate, Group::Lang];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tog {
    Audio = 0,
    Mic = 1,
    Denoise = 2,
    Updates = 3,
    Startup = 4,
}

const TOGGLES: [Tog; 5] = [Tog::Audio, Tog::Mic, Tog::Denoise, Tog::Updates, Tog::Startup];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Step {
    Secs,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Source,
    Seg(Group, usize),
    Toggle(Tog),
    /// Boton - / + de un stepper.
    Step(Step, i32),
    /// Zona del valor del stepper (para la rueda del mouse).
    StepValue(Step),
    /// Campo del atajo: al hacer clic espera la combinacion de teclas.
    Hotkey,
    Folder,
    /// Boton "Buscar ahora" (actualizaciones).
    CheckUpdates,
    /// Equalizer button: opens the app audio window.
    AppAudio,
    Save,
    Cancel,
}

#[derive(Clone)]
struct Fonts {
    title: IDWriteTextFormat,
    big: IDWriteTextFormat,
    body: IDWriteTextFormat,
    body_sb: IDWriteTextFormat,
    small: IDWriteTextFormat,
    caption: IDWriteTextFormat,
    glyph: IDWriteTextFormat,
}

struct State {
    hwnd: HWND,
    dpi: f32,
    d2d: ID2D1Factory,
    fonts: Fonts,
    rt: Option<ID2D1HwndRenderTarget>,
    brush: Option<ID2D1SolidColorBrush>,
    /// Config en edicion (se parte de la activa; las claves que no se muestran se conservan).
    cfg: Config,
    live: Config,
    codecs: Vec<Codec>,
    heights: Vec<u32>,
    bitrates: Vec<u32>,
    monitors: Vec<MonitorInfo>,
    hits: Vec<(D2D_RECT_F, Hit)>,
    hover: Option<Hit>,
    pressed: Option<Hit>,
    tracking: bool,
    /// Posicion animada del selector de cada grupo (indice como float; <0 = sin seleccion).
    seg_pos: [f32; 7],
    tog_pos: [f32; 5],
    animating: bool,
    /// Esperando la combinacion del atajo (el atajo global queda suspendido).
    capturing: bool,
    /// Tras capturar con Alt, se tragan los key-up para que soltar Alt/F10 no abra el menu
    /// de sistema.
    swallow_keyup: bool,
    /// Error del atajo (combinacion invalida u ocupada por otra app).
    hotkey_error: Option<String>,
    /// Se cerro con Guardar (si no, al cerrar se vuelve al idioma activo).
    saved: bool,
    /// Iniciar con Windows: en edicion y el actual (vive en el registro, no en el TOML).
    startup: bool,
    startup_live: bool,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

/// HWND de la ventana si esta abierta (para IsDialogMessage: Enter / Esc).
pub fn hwnd() -> Option<HWND> {
    STATE.with(|s| s.try_borrow().ok().and_then(|g| g.as_ref().map(|s| s.hwnd)))
}

/// Capturando un atajo: el bucle de mensajes no pasa las teclas por IsDialogMessage.
pub fn capturing() -> bool {
    STATE.with(|s| s.try_borrow().ok().and_then(|g| g.as_ref().map(|s| s.capturing)).unwrap_or(false))
}

/// Choices from the app audio window ("Accept"). They're applied with Save, like the rest.
pub fn set_audio_apps(new_apps: bool, apps: Vec<crate::config::AudioApp>) {
    let hwnd = with(|st| {
        st.cfg.audio_new_apps = new_apps;
        st.cfg.audio_apps = apps;
        st.hwnd
    });
    if let Some(h) = hwnd {
        unsafe {
            let _ = InvalidateRect(h, None, false);
        }
    }
}

/// Subtitle of "System audio": what it records.
fn system_audio_summary(c: &Config) -> String {
    if !c.per_app_audio() {
        return tr("Lo que suena en la PC (salida predeterminada)", "Everything playing on the PC (default output)").to_string();
    }
    let names = |record: bool| -> Vec<String> {
        c.audio_apps.iter().filter(|a| a.record == record).map(|a| if a.name.is_empty() { a.exe.clone() } else { a.name.clone() }).collect()
    };
    if c.audio_new_apps {
        format!("{} {}", tr("Todo menos:", "Everything except:"), names(false).join(", "))
    } else {
        let on = names(true);
        if on.is_empty() {
            tr("Ninguna app (solo micrófono)", "No apps (microphone only)").to_string()
        } else {
            format!("{} {}", tr("Solo:", "Only:"), on.join(", "))
        }
    }
}

/// Equalizer glyph: three sliders.
unsafe fn equalizer_icon(p: &Painter, r: D2D_RECT_F, c: u32) {
    let cx = (r.left + r.right) / 2.0;
    let cy = (r.top + r.bottom) / 2.0;
    for (dx, knob) in [(-5.5f32, 2.5f32), (0.0, -3.0), (5.5, 1.0)] {
        let x = cx + dx;
        p.line(x, cy - 6.5, x, cy + 6.5, 1.5, c, 0.9);
        p.fill(rect(x - 2.5, cy + knob - 1.5, 5.0, 3.0), 1.5, c, 1.0);
    }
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
// Helpers

pub(crate) fn col(rgb: u32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((rgb >> 16) & 0xff) as f32 / 255.0,
        g: ((rgb >> 8) & 0xff) as f32 / 255.0,
        b: (rgb & 0xff) as f32 / 255.0,
        a,
    }
}

pub(crate) fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |s: u32| -> u32 {
        let x = ((a >> s) & 0xff) as f32;
        let y = ((b >> s) & 0xff) as f32;
        ((x + (y - x) * t).round() as u32).min(255) << s
    };
    ch(16) | ch(8) | ch(0)
}

pub(crate) fn colorref(rgb: u32) -> u32 {
    ((rgb & 0xff) << 16) | (rgb & 0xff00) | ((rgb >> 16) & 0xff)
}

pub(crate) fn rect(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }
}

pub(crate) fn contains(r: &D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

pub(crate) fn u16s(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// "15", o "12,5" si no es entero (en Mbps).
fn fmt_mbps(k: u32) -> String {
    if k % 1000 == 0 {
        (k / 1000).to_string()
    } else {
        format!("{},{}", k / 1000, (k % 1000) / 100)
    }
}

fn source_label(cfg: &Config, monitors: &[MonitorInfo]) -> String {
    match cfg.source {
        Source::Monitor => {
            let idx = if cfg.monitor == 0 {
                monitors.iter().position(|m| m.primary)
            } else {
                Some(cfg.monitor as usize - 1).filter(|&i| i < monitors.len())
            };
            match idx {
                Some(i) => {
                    let m = &monitors[i];
                    let primary = if m.primary { tr(" · principal", " · primary") } else { "" };
                    format!("{} {} · {}×{}{primary}", tr("Pantalla", "Display"), i + 1, m.width, m.height)
                }
                None => tr("Pantalla principal", "Primary display").to_string(),
            }
        }
        Source::Window => {
            if cfg.window_title.is_empty() {
                format!("{} · {}", tr("Ventana", "Window"), cfg.window_exe)
            } else {
                format!("{} — {}", cfg.window_title, cfg.window_exe)
            }
        }
    }
}

/// Indice seleccionado de cada grupo segmentado (None = ningun preset coincide).
fn selected(st: &State, g: Group) -> Option<usize> {
    let c = &st.cfg;
    match g {
        Group::Res => st.heights.iter().position(|&h| h == c.output_height),
        Group::Fps => Some(if c.fps == 30 { 0 } else { 1 }),
        Group::Codec => st.codecs.iter().position(|&x| x == c.codec),
        Group::Quality => QUALITY_PRESETS.iter().position(|p| p.2 == c.bitrate_kbps),
        Group::Secs => SECONDS.iter().position(|&s| s == c.buffer_seconds),
        Group::Bitrate => st.bitrates.iter().position(|&b| b == c.bitrate_kbps),
        Group::Lang => LANGS.iter().position(|&l| l == c.language),
    }
}

fn window_title() -> Vec<u16> {
    wide(tr("Clipper · Configuración", "Clipper · Settings"))
}

fn toggle_on(st: &State, t: Tog) -> bool {
    let c = &st.cfg;
    match t {
        Tog::Audio => c.audio,
        Tog::Mic => c.microphone,
        Tog::Denoise => c.mic_noise_suppression,
        Tog::Updates => c.check_updates,
        Tog::Startup => st.startup,
    }
}

// ---------------------------------------------------------------------------------------
// Creacion

pub(crate) unsafe fn allow_dark_menus() {
    // uxtheme #135 SetPreferredAppMode(ForceDark) y #136 FlushMenuThemes: el menu de fuentes
    // (y el de la bandeja) salen oscuros.
    type SetPreferredAppMode = unsafe extern "system" fn(i32) -> i32;
    type FlushMenuThemes = unsafe extern "system" fn();
    let Ok(ux) = LoadLibraryW(w!("uxtheme.dll")) else { return };
    if let Some(f) = GetProcAddress(ux, PCSTR(135 as *const u8)) {
        let f: SetPreferredAppMode = std::mem::transmute(f);
        f(2);
    }
    if let Some(f) = GetProcAddress(ux, PCSTR(136 as *const u8)) {
        let f: FlushMenuThemes = std::mem::transmute(f);
        f();
    }
}

pub(crate) unsafe fn text_format(dw: &IDWriteFactory, size: f32, weight: DWRITE_FONT_WEIGHT) -> windows::core::Result<IDWriteTextFormat> {
    let f = dw.CreateTextFormat(w!("Segoe UI"), None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("es-es"))?;
    f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
    f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
    let sign = dw.CreateEllipsisTrimmingSign(&f)?;
    let trim = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
    f.SetTrimming(&trim, &sign)?;
    Ok(f)
}

unsafe fn create() -> windows::core::Result<()> {
    let hinst: HINSTANCE = GetModuleHandleW(None)?.into();
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinst,
        lpszClassName: w!("ClipperSettings"),
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        // Grande: barra de tareas y Alt+Tab; chico: barra de titulo.
        hIcon: ui::app_icon(hinst, false),
        hIconSm: ui::app_icon(hinst, true),
        ..Default::default()
    };
    RegisterClassExW(&wc); // falla sin consecuencias si ya estaba registrada
    allow_dark_menus();

    let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
    let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
    let fonts = Fonts {
        title: text_format(&dw, 22.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
        big: text_format(&dw, 19.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
        body: text_format(&dw, 13.5, DWRITE_FONT_WEIGHT_NORMAL)?,
        body_sb: text_format(&dw, 13.5, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
        small: text_format(&dw, 12.0, DWRITE_FONT_WEIGHT_NORMAL)?,
        caption: text_format(&dw, 11.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
        glyph: text_format(&dw, 17.0, DWRITE_FONT_WEIGHT_NORMAL)?,
    };

    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
    let title = window_title();
    let hwnd = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        w!("ClipperSettings"),
        PCWSTR(title.as_ptr()),
        style,
        CW_USEDEFAULT,
        CW_USEDEFAULT,
        WIN_W as i32,
        WIN_H as i32,
        None,
        None,
        hinst,
        None,
    )?;
    // Barra de titulo oscura y del mismo color que el fondo: la ventana se ve de una pieza.
    let on: BOOL = true.into();
    let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &on as *const _ as *const _, 4);
    let caption = colorref(C_BG);
    let _ = DwmSetWindowAttribute(hwnd, DWMWA_CAPTION_COLOR, &caption as *const _ as *const _, 4);
    let border = colorref(C_BORDER);
    let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &border as *const _ as *const _, 4);

    let live = pipeline::current_config();
    let mut codecs = vec![Codec::Hevc, Codec::H264];
    if live.codec == Codec::Av1 || crate::video::hardware_encoder_available(Codec::Av1) {
        codecs.push(Codec::Av1);
    }
    // Un bitrate fuera de la lista (puesto a mano en el TOML) se ofrece como opcion mas.
    let mut bitrates = BITRATES.to_vec();
    if !bitrates.contains(&live.bitrate_kbps) {
        bitrates.push(live.bitrate_kbps);
        bitrates.sort_unstable();
    }
    let mut heights: Vec<u32> = HEIGHTS.to_vec();
    if !heights.contains(&live.output_height) {
        heights.push(live.output_height);
    }
    let mut st = State {
        hwnd,
        dpi: GetDpiForWindow(hwnd).max(96) as f32,
        d2d,
        fonts,
        rt: None,
        brush: None,
        cfg: live.clone(),
        live,
        codecs,
        heights,
        bitrates,
        monitors: capture::list_monitors(),
        hits: Vec::new(),
        hover: None,
        pressed: None,
        tracking: false,
        seg_pos: [-1.0; 7],
        tog_pos: [0.0; 5],
        animating: false,
        capturing: false,
        swallow_keyup: false,
        hotkey_error: None,
        saved: false,
        startup: crate::autostart::is_enabled(),
        startup_live: crate::autostart::is_enabled(),
    };
    // Arranca sin animacion: todo en su lugar.
    for g in GROUPS {
        st.seg_pos[g as usize] = selected(&st, g).map_or(-1.0, |i| i as f32);
    }
    for t in TOGGLES {
        st.tog_pos[t as usize] = if toggle_on(&st, t) { 1.0 } else { 0.0 };
    }
    let dpi = st.dpi;
    STATE.with(|s| *s.borrow_mut() = Some(st));

    // Tamaño para que el cliente mida WIN_W x WIN_H DIP, centrada en el monitor del cursor.
    let mut rc = RECT { left: 0, top: 0, right: (WIN_W * dpi / 96.0) as i32, bottom: (WIN_H * dpi / 96.0) as i32 };
    let _ = AdjustWindowRectExForDpi(&mut rc, style, false, WINDOW_EX_STYLE(0), dpi as u32);
    let (ww, wh) = (rc.right - rc.left, rc.bottom - rc.top);
    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = GetMonitorInfoW(MonitorFromPoint(pt, MONITOR_DEFAULTTOPRIMARY), &mut mi);
    let wa = mi.rcWork;
    let _ = SetWindowPos(
        hwnd,
        None,
        wa.left + (wa.right - wa.left - ww) / 2,
        wa.top + (wa.bottom - wa.top - wh) / 2,
        ww,
        wh,
        SWP_NOZORDER,
    );
    let _ = ShowWindow(hwnd, SW_SHOW);
    let _ = SetForegroundWindow(hwnd);
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Dibujo

pub(crate) struct Painter<'a> {
    pub rt: &'a ID2D1HwndRenderTarget,
    pub brush: &'a ID2D1SolidColorBrush,
}

impl Painter<'_> {
    pub unsafe fn fill(&self, r: D2D_RECT_F, radius: f32, c: u32, a: f32) {
        self.brush.SetColor(&col(c, a));
        if radius > 0.0 {
            self.rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius }, self.brush);
        } else {
            self.rt.FillRectangle(&r, self.brush);
        }
    }

    pub unsafe fn stroke(&self, r: D2D_RECT_F, radius: f32, c: u32, a: f32) {
        self.brush.SetColor(&col(c, a));
        let r = D2D_RECT_F { left: r.left + 0.5, top: r.top + 0.5, right: r.right - 0.5, bottom: r.bottom - 0.5 };
        self.rt.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius }, self.brush, 1.0, None);
    }

    pub unsafe fn circle(&self, x: f32, y: f32, r: f32, c: u32, a: f32) {
        self.brush.SetColor(&col(c, a));
        self.rt.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x, y }, radiusX: r, radiusY: r }, self.brush);
    }

    pub unsafe fn line(&self, x0: f32, y0: f32, x1: f32, y1: f32, w: f32, c: u32, a: f32) {
        self.brush.SetColor(&col(c, a));
        self.rt.DrawLine(D2D_POINT_2F { x: x0, y: y0 }, D2D_POINT_2F { x: x1, y: y1 }, self.brush, w, None);
    }

    pub unsafe fn text(&self, s: &str, r: D2D_RECT_F, f: &IDWriteTextFormat, c: u32, a: f32, align: DWRITE_TEXT_ALIGNMENT) {
        let _ = f.SetTextAlignment(align);
        self.brush.SetColor(&col(c, a));
        self.rt.DrawText(&u16s(s), f, &r, self.brush, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
    }
}

pub(crate) const LEFT: DWRITE_TEXT_ALIGNMENT = DWRITE_TEXT_ALIGNMENT_LEADING;
pub(crate) const CENTER: DWRITE_TEXT_ALIGNMENT = DWRITE_TEXT_ALIGNMENT_CENTER;

unsafe fn paint(st: &mut State) {
    if st.rt.is_none() {
        let mut rc = RECT::default();
        let _ = GetClientRect(st.hwnd, &mut rc);
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 0.0,
            dpiY: 0.0,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        let hp = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd: st.hwnd,
            pixelSize: D2D_SIZE_U { width: rc.right as u32, height: rc.bottom as u32 },
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };
        let Ok(rt) = st.d2d.CreateHwndRenderTarget(&props, &hp) else { return };
        rt.SetDpi(st.dpi, st.dpi);
        rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE);
        let Ok(brush) = rt.CreateSolidColorBrush(&col(C_TEXT, 1.0), None) else { return };
        st.rt = Some(rt);
        st.brush = Some(brush);
    }
    let rt = st.rt.clone().unwrap();
    let brush = st.brush.clone().unwrap();
    let p = Painter { rt: &rt, brush: &brush };
    rt.BeginDraw();
    rt.Clear(Some(&col(C_BG, 1.0)));
    st.hits.clear();
    draw(st, &p);
    if let Err(e) = rt.EndDraw(None, None) {
        if e.code() == D2DERR_RECREATE_TARGET {
            st.rt = None;
            st.brush = None;
        }
    }
}

unsafe fn draw(st: &mut State, p: &Painter) {
    let fonts = st.fonts.clone();
    let f = &fonts;
    let es = i18n::is_es();

    // Encabezado: nombre y estado del pipeline en vivo.
    p.text("Clipper", rect(MARGIN, 16.0, 300.0, 32.0), &f.title, C_TEXT, 1.0, LEFT);
    let live = &st.live;
    let res = if live.output_height == 0 { tr("nativa", "native").to_string() } else { format!("{}p", live.output_height) };
    let status = format!(
        "{}  ·  {}  ·  {} {} {} fps  ·  {} {} s",
        tr("Grabando", "Recording"),
        source_label(live, &st.monitors),
        live.codec.label(),
        res,
        live.fps,
        tr("últimos", "last"),
        live.buffer_seconds
    );
    p.circle(MARGIN + 4.0, 59.0, 4.0, C_ACCENT, 1.0);
    p.circle(MARGIN + 4.0, 59.0, 7.0, C_ACCENT, 0.18);
    p.text(&status, rect(MARGIN + 16.0, 50.0, WIN_W - 2.0 * MARGIN - 16.0, 18.0), &f.small, C_DIM, 1.0, LEFT);

    // --- Columna izquierda: Video + General
    let x = MARGIN;
    let rows = [tr("Fuente", "Source"), tr("Resolución", "Resolution"), "FPS", "Codec", tr("Calidad", "Quality"), "Bitrate (Mbps)"];
    let (card, cx, cw) = list_card(p, f, "VIDEO", x, COLS_Y, LEFT_W, &rows);
    let row = |i: usize| card.top + 6.0 + i as f32 * ROW_H + 7.0;

    // Fuente (desplegable)
    let r = rect(cx, row(0), cw, 30.0);
    let hov = st.hover == Some(Hit::Source);
    p.fill(r, 8.0, if hov { C_FIELD_HOVER } else { C_FIELD }, 1.0);
    let label = source_label(&st.cfg, &st.monitors);
    p.text(&label, rect(r.left + 12.0, r.top, r.right - r.left - 40.0, 30.0), &f.body, C_TEXT, 1.0, LEFT);
    chevron(p, r.right - 18.0, r.top + 15.0);
    st.hits.push((r, Hit::Source));

    let res_labels: Vec<String> =
        st.heights.iter().map(|&h| if h == 0 { tr("Nativa", "Native").to_string() } else { format!("{h}p") }).collect();
    segmented(st, p, Group::Res, &res_labels, rect(cx, row(1), cw, 30.0));
    segmented(st, p, Group::Fps, &["30".to_string(), "60".to_string()], rect(cx, row(2), 140.0, 30.0));
    let codec_labels: Vec<String> = st.codecs.iter().map(|c| c.label().to_string()).collect();
    segmented(st, p, Group::Codec, &codec_labels, rect(cx, row(3), cw, 30.0));
    let q_labels: Vec<String> = QUALITY_PRESETS.iter().map(|q| if es { q.0 } else { q.1 }.to_string()).collect();
    segmented(st, p, Group::Quality, &q_labels, rect(cx, row(4), cw, 30.0));
    let b_labels: Vec<String> = st.bitrates.iter().map(|&b| fmt_mbps(b)).collect();
    segmented(st, p, Group::Bitrate, &b_labels, rect(cx, row(5), cw, 30.0));

    let rows = [tr("Idioma", "Language"), tr("Atajo", "Shortcut"), tr("Inicio", "Startup"), tr("Actualizaciones", "Updates")];
    let (card, cx, cw) = list_card(p, f, "GENERAL", x, card.bottom + 18.0, LEFT_W, &rows);
    let row = |i: usize| card.top + 6.0 + i as f32 * ROW_H + 7.0;
    let lang_labels = ["Auto".to_string(), "English".to_string(), "Español".to_string()];
    segmented(st, p, Group::Lang, &lang_labels, rect(cx, row(0), cw, 30.0));

    // Atajo: campo que al hacer clic espera la combinacion.
    let r = rect(cx, row(1), 168.0, 30.0);
    let hov = st.hover == Some(Hit::Hotkey);
    p.fill(r, 8.0, if hov && !st.capturing { C_FIELD_HOVER } else { C_FIELD }, 1.0);
    let (text, color) = if st.capturing {
        let held = held_modifiers();
        if held.is_empty() {
            (tr("Presiona las teclas…", "Press the keys…").to_string(), C_DIM)
        } else {
            (held + " + …", C_TEXT)
        }
    } else {
        (hotkey::display_str(&st.cfg.hotkey), C_TEXT)
    };
    p.text(&text, rect(r.left + 12.0, r.top, r.right - r.left - 20.0, 30.0), if st.capturing { &f.body } else { &f.body_sb }, color, 1.0, LEFT);
    if st.capturing {
        p.stroke(r, 8.0, C_ACCENT, 1.0);
    }
    st.hits.push((r, Hit::Hotkey));
    let hint = if st.capturing { tr("Esc cancela", "Esc cancels") } else { tr("clic para cambiar", "click to change") };
    p.text(hint, rect(r.right + 12.0, r.top, cw - (r.right - r.left) - 12.0, 30.0), &f.small, C_FAINT, 1.0, LEFT);

    // Iniciar con Windows.
    toggle(st, p, Tog::Startup, cx, row(2) + 3.0, true);
    p.text(
        tr("Abrir Clipper al iniciar Windows", "Open Clipper when Windows starts"),
        rect(cx + 56.0, row(2), cw - 56.0, 30.0),
        &f.small,
        C_DIM,
        1.0,
        LEFT,
    );

    // Actualizaciones: automaticas (switch) + buscar ahora.
    toggle(st, p, Tog::Updates, cx, row(3) + 3.0, true);
    let auto = if st.cfg.check_updates { tr("Automáticas", "Automatic") } else { tr("Manuales", "Manual") };
    p.text(&format!("{auto} · v{}", crate::update::CURRENT), rect(cx + 56.0, row(3), cw - 56.0 - 112.0, 30.0), &f.small, C_DIM, 1.0, LEFT);
    let ub = rect(card.right - 16.0 - 104.0, row(3), 104.0, 30.0);
    let hov = st.hover == Some(Hit::CheckUpdates);
    p.fill(ub, 8.0, if hov { C_FIELD_HOVER } else { C_FIELD }, 1.0);
    p.text(tr("Buscar ahora", "Check now"), ub, &f.body, C_TEXT, 1.0, CENTER);
    st.hits.push((ub, Hit::CheckUpdates));

    // --- Columna derecha: Buffer + Audio + Memoria
    let x = RIGHT_X;
    let rows = [tr("Segundos atrás", "Seconds back"), tr("Exacto", "Exact"), tr("Carpeta", "Folder")];
    let (card, cx, cw) = list_card(p, f, "BUFFER", x, COLS_Y, RIGHT_W, &rows);
    let row = |i: usize| card.top + 6.0 + i as f32 * ROW_H + 7.0;
    let s_labels: Vec<String> = SECONDS.iter().map(|s| format!("{s} s")).collect();
    segmented(st, p, Group::Secs, &s_labels, rect(cx, row(0), cw, 30.0));
    stepper(st, p, Step::Secs, &format!("{} s", st.cfg.buffer_seconds), rect(cx, row(1), 130.0, 30.0));
    p.text(tr("de 5 a 600 s", "5 to 600 s"), rect(cx + 142.0, row(1), cw - 142.0, 30.0), &f.small, C_DIM, 1.0, LEFT);
    let br = rect(card.right - 16.0 - 84.0, row(2), 84.0, 30.0);
    p.text(&st.cfg.output_dir.to_string_lossy(), rect(cx, row(2), cw - 96.0, 30.0), &f.body, C_TEXT, 0.92, LEFT);
    let hov = st.hover == Some(Hit::Folder);
    p.fill(br, 8.0, if hov { C_FIELD_HOVER } else { C_FIELD }, 1.0);
    p.text(tr("Cambiar…", "Change…"), br, &f.body, C_TEXT, 1.0, CENTER);
    st.hits.push((br, Hit::Folder));

    let card = section(p, f, "AUDIO", x, card.bottom + 18.0, RIGHT_W, 3.0 * AUDIO_ROW_H + 12.0);
    let system_sub = system_audio_summary(&st.cfg);
    let items = [
        (Tog::Audio, tr("Audio del sistema", "System audio"), system_sub.as_str()),
        (Tog::Mic, tr("Micrófono", "Microphone"), tr("Entrada predeterminada, en la misma pista", "Default input, mixed into the same track")),
        (
            Tog::Denoise,
            tr("Supresión de ruido", "Noise suppression"),
            tr("RNNoise: clics, teclado y ventilador (~2 % de un núcleo)", "RNNoise: clicks, typing and fans (~2% of one core)"),
        ),
    ];
    for (i, (t, title, sub)) in items.iter().enumerate() {
        let ry = card.top + 6.0 + i as f32 * AUDIO_ROW_H;
        if i > 0 {
            p.line(card.left + 18.0, ry, card.right - 18.0, ry, 1.0, C_BORDER, 0.7);
        }
        let enabled = *t != Tog::Denoise || st.cfg.microphone;
        let a = if enabled { 1.0 } else { 0.4 };
        let tx = card.left + 18.0;
        // System audio also has the app audio button, left of its switch.
        let extra = if *t == Tog::Audio { 44.0 } else { 0.0 };
        let tw = card.right - card.left - 18.0 - 76.0 - extra;
        p.text(title, rect(tx, ry + 9.0, tw, 20.0), &f.body, C_TEXT, a, LEFT);
        p.text(sub, rect(tx, ry + 29.0, tw, 17.0), &f.small, C_DIM, a, LEFT);
        toggle(st, p, *t, card.right - 18.0 - 44.0, ry + (AUDIO_ROW_H - 24.0) / 2.0, enabled);
        if *t == Tog::Audio {
            let br = rect(card.right - 18.0 - 44.0 - 12.0 - 32.0, ry + (AUDIO_ROW_H - 32.0) / 2.0, 32.0, 32.0);
            let on = st.cfg.audio;
            let hov = on && st.hover == Some(Hit::AppAudio);
            p.fill(br, 8.0, if hov { C_FIELD_HOVER } else { C_FIELD }, if on { 1.0 } else { 0.4 });
            if st.cfg.per_app_audio() && on {
                p.stroke(br, 8.0, C_ACCENT, 0.8);
            }
            equalizer_icon(p, br, if on { C_TEXT } else { C_DIM });
            if on {
                st.hits.push((br, Hit::AppAudio));
            }
        }
    }

    // Memoria estimada
    let card = section(p, f, tr("MEMORIA", "MEMORY"), x, card.bottom + 18.0, RIGHT_W, 78.0);
    let (mean, peak) = st.cfg.estimated_ram_mb();
    let cap = st.cfg.max_buffer_mb;
    let over = peak > cap;
    p.text(&format!("~{mean} MB"), rect(card.left + 18.0, card.top + 10.0, 110.0, 30.0), &f.big, C_TEXT, 1.0, LEFT);
    let detail = match (over, es) {
        (true, true) => format!("pico ~{peak} MB > tope {cap} MB: puede acortarse"),
        (true, false) => format!("peak ~{peak} MB > cap {cap} MB: clips may be cut"),
        (false, true) => format!("pico ~{peak} MB (VBR 2×) · tope {cap} MB"),
        (false, false) => format!("peak ~{peak} MB (VBR 2×) · cap {cap} MB"),
    };
    p.text(&detail, rect(card.left + 124.0, card.top + 10.0, card.right - card.left - 142.0, 30.0), &f.small, if over { C_WARN } else { C_DIM }, 1.0, LEFT);
    let bar = rect(card.left + 18.0, card.top + 50.0, card.right - card.left - 36.0, 8.0);
    p.fill(bar, 4.0, C_FIELD, 1.0);
    let bw = bar.right - bar.left;
    let frac = |mb: u32| (mb as f32 / cap as f32).clamp(0.0, 1.0) * bw;
    let accent = if over { C_WARN } else { C_ACCENT };
    p.fill(rect(bar.left, bar.top, frac(peak).max(8.0), 8.0), 4.0, accent, 0.28);
    p.fill(rect(bar.left, bar.top, frac(mean).max(8.0), 8.0), 4.0, accent, 1.0);

    // --- Pie: estado de los cambios y botones
    let fy = WIN_H - MARGIN - 36.0;
    let dirty = st.cfg != st.live || st.startup != st.startup_live;
    if let Some(err) = &st.hotkey_error {
        p.circle(MARGIN + 4.0, fy + 18.0, 3.5, C_WARN, 1.0);
        p.text(err, rect(MARGIN + 14.0, fy, 560.0, 36.0), &f.small, C_WARN, 1.0, LEFT);
    } else if dirty {
        p.circle(MARGIN + 4.0, fy + 18.0, 3.5, C_WARN, 1.0);
        let t = tr("Cambios sin aplicar · se aplican al instante, sin reiniciar", "Unsaved changes · applied instantly, no restart needed");
        p.text(t, rect(MARGIN + 14.0, fy, 560.0, 36.0), &f.small, C_DIM, 1.0, LEFT);
    } else {
        p.text(tr("Enter guarda · Esc cierra", "Enter saves · Esc closes"), rect(MARGIN, fy, 560.0, 36.0), &f.small, C_FAINT, 1.0, LEFT);
    }
    let save = rect(WIN_W - MARGIN - 124.0, fy, 124.0, 36.0);
    let cancel = rect(save.left - 12.0 - 112.0, fy, 112.0, 36.0);
    let pressed_save = st.pressed == Some(Hit::Save) && st.hover == Some(Hit::Save);
    let c_save = if pressed_save {
        mix(C_ACCENT, 0x000000, 0.15)
    } else if st.hover == Some(Hit::Save) {
        C_ACCENT_HOVER
    } else {
        C_ACCENT
    };
    p.fill(save, 9.0, c_save, 1.0);
    p.text(tr("Guardar", "Save"), save, &f.body_sb, C_ON_ACCENT, 1.0, CENTER);
    if st.hover == Some(Hit::Cancel) {
        p.fill(cancel, 9.0, C_FIELD, 1.0);
    }
    p.stroke(cancel, 9.0, C_BORDER, 1.0);
    p.text(tr("Cancelar", "Cancel"), cancel, &f.body, C_TEXT, 1.0, CENTER);
    st.hits.push((save, Hit::Save));
    st.hits.push((cancel, Hit::Cancel));
}

/// Tarjeta con filas "etiqueta | control" separadas por lineas. Devuelve la tarjeta y la
/// columna de los controles (x, ancho).
unsafe fn list_card(p: &Painter, f: &Fonts, title: &str, x: f32, y: f32, w: f32, rows: &[&str]) -> (D2D_RECT_F, f32, f32) {
    let card = section(p, f, title, x, y, w, rows.len() as f32 * ROW_H + 12.0);
    for (i, label) in rows.iter().enumerate() {
        let ry = card.top + 6.0 + i as f32 * ROW_H;
        if i > 0 {
            p.line(card.left + 18.0, ry, card.right - 18.0, ry, 1.0, C_BORDER, 0.7);
        }
        p.text(label, rect(card.left + 18.0, ry, LABEL_W - 18.0, ROW_H), &f.body, C_TEXT, 0.92, LEFT);
    }
    let cx = card.left + LABEL_W;
    (card, cx, card.right - 16.0 - cx)
}

unsafe fn chevron(p: &Painter, x: f32, y: f32) {
    p.line(x - 4.5, y - 2.0, x, y + 2.5, 1.5, C_DIM, 1.0);
    p.line(x, y + 2.5, x + 4.5, y - 2.0, 1.5, C_DIM, 1.0);
}

/// Modificadores apretados ahora ("Ctrl + Alt"), para mostrarlos mientras se captura.
fn held_modifiers() -> String {
    let down = |k: u16| unsafe { GetKeyState(k as i32) } < 0;
    let mut v = Vec::new();
    if down(VK_CONTROL.0) {
        v.push("Ctrl");
    }
    if down(VK_MENU.0) {
        v.push("Alt");
    }
    if down(VK_SHIFT.0) {
        v.push("Shift");
    }
    if down(VK_LWIN.0) || down(VK_RWIN.0) {
        v.push("Win");
    }
    v.join(" + ")
}

// Titulo de seccion + tarjeta. Devuelve el rectangulo de la tarjeta.
unsafe fn section(p: &Painter, f: &Fonts, title: &str, x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    p.text(title, rect(x + 4.0, y, w, 16.0), &f.caption, C_DIM, 0.85, LEFT);
    let r = rect(x, y + 22.0, w, h);
    p.fill(r, 12.0, C_CARD, 1.0);
    p.stroke(r, 12.0, C_BORDER, 1.0);
    r
}

unsafe fn segmented(st: &mut State, p: &Painter, g: Group, labels: &[String], r: D2D_RECT_F) {
    p.fill(r, 8.0, C_FIELD, 1.0);
    let n = labels.len().max(1) as f32;
    let sw = (r.right - r.left - 6.0) / n;
    let pos = st.seg_pos[g as usize];
    if pos >= 0.0 {
        let t = rect(r.left + 3.0 + pos * sw, r.top + 3.0, sw, r.bottom - r.top - 6.0);
        p.fill(t, 6.0, C_THUMB, 1.0);
    }
    let sel = selected(st, g);
    for (i, l) in labels.iter().enumerate() {
        let cell = rect(r.left + 3.0 + i as f32 * sw, r.top, sw, r.bottom - r.top);
        let hit = Hit::Seg(g, i);
        let is_sel = sel == Some(i);
        if !is_sel && st.hover == Some(hit) {
            p.fill(rect(cell.left, r.top + 3.0, sw, r.bottom - r.top - 6.0), 6.0, C_FIELD_HOVER, 1.0);
        }
        let font = if is_sel { &st.fonts.body_sb } else { &st.fonts.body };
        p.text(l, cell, font, if is_sel { C_TEXT } else { C_DIM }, 1.0, CENTER);
        st.hits.push((cell, hit));
    }
}

unsafe fn stepper(st: &mut State, p: &Painter, s: Step, value: &str, r: D2D_RECT_F) {
    p.fill(r, 8.0, C_FIELD, 1.0);
    let minus = rect(r.left + 3.0, r.top + 3.0, 26.0, r.bottom - r.top - 6.0);
    let plus = rect(r.right - 29.0, r.top + 3.0, 26.0, r.bottom - r.top - 6.0);
    for (b, d, g) in [(minus, -1, "−"), (plus, 1, "+")] {
        let hit = Hit::Step(s, d);
        if st.hover == Some(hit) {
            let c = if st.pressed == Some(hit) { C_THUMB } else { C_FIELD_HOVER };
            p.fill(b, 6.0, c, 1.0);
        }
        p.text(g, b, &st.fonts.glyph, C_TEXT, 0.9, CENTER);
        st.hits.push((b, hit));
    }
    let v = rect(minus.right, r.top, plus.left - minus.right, r.bottom - r.top);
    p.text(value, v, &st.fonts.body_sb, C_TEXT, 1.0, CENTER);
    st.hits.push((v, Hit::StepValue(s)));
}

unsafe fn toggle(st: &mut State, p: &Painter, t: Tog, x: f32, y: f32, enabled: bool) {
    let r = rect(x, y, 44.0, 24.0);
    let k = st.tog_pos[t as usize];
    let a = if enabled { 1.0 } else { 0.4 };
    let hov = enabled && st.hover == Some(Hit::Toggle(t));
    let on = if hov { C_ACCENT_HOVER } else { C_ACCENT };
    let off = if hov { 0x4a4a58 } else { C_THUMB };
    p.fill(r, 12.0, mix(off, on, k), a);
    let kx = r.left + 12.0 + k * 20.0;
    p.circle(kx, r.top + 12.0, 8.5, mix(C_KNOB_OFF, C_KNOB_ON, k), a);
    if enabled {
        // Zona clicable un poco mas grande que el switch.
        st.hits.push((rect(x - 6.0, y - 8.0, 56.0, 40.0), Hit::Toggle(t)));
    }
}

// ---------------------------------------------------------------------------------------
// Animacion

/// Arranca el timer de animacion si algun selector/switch no llego a su destino.
unsafe fn kick(st: &mut State) {
    if !st.animating {
        st.animating = true;
        SetTimer(st.hwnd, TIMER_ANIM, 15, None);
    }
}

/// Avanza las animaciones; devuelve false cuando todo llego a destino.
fn step_anim(st: &mut State) -> bool {
    let mut moving = false;
    for g in GROUPS {
        let target = selected(st, g).map_or(-1.0, |i| i as f32);
        let cur = &mut st.seg_pos[g as usize];
        if target < 0.0 || *cur < 0.0 {
            *cur = target; // aparece/desaparece sin deslizar
        } else if (*cur - target).abs() > 0.004 {
            *cur += (target - *cur) * 0.32;
            moving = true;
        } else {
            *cur = target;
        }
    }
    for t in TOGGLES {
        let target = if toggle_on(st, t) { 1.0 } else { 0.0 };
        let cur = &mut st.tog_pos[t as usize];
        if (*cur - target).abs() > 0.004 {
            *cur += (target - *cur) * 0.3;
            moving = true;
        } else {
            *cur = target;
        }
    }
    moving
}

// ---------------------------------------------------------------------------------------
// Acciones

fn apply_step(c: &mut Config, s: Step, dir: i32, fast: bool) {
    let mul = if fast { 5 } else { 1 };
    match s {
        Step::Secs => {
            let v = c.buffer_seconds as i64 + dir as i64 * 5 * mul;
            c.buffer_seconds = v.clamp(5, 600) as u32;
        }
    }
}

/// Click (o tecla) sobre una zona. Las acciones modales (menu, dialogo) se hacen sin
/// tener tomado el estado, porque su bucle de mensajes vuelve a entrar en wnd_proc.
unsafe fn activate(hwnd: HWND, hit: Hit) {
    // Cualquier clic termina una captura de atajo en curso.
    let was_capturing = with(|st| st.capturing).unwrap_or(false);
    if was_capturing {
        stop_capture();
    }
    match hit {
        Hit::Hotkey if !was_capturing => {
            with(|st| {
                st.capturing = true;
                st.hotkey_error = None;
            });
            ui::suspend_hotkey(true);
            let _ = SetFocus(hwnd);
        }
        Hit::Hotkey => {}
        Hit::Source => pick_source(hwnd),
        Hit::Folder => browse(hwnd),
        Hit::CheckUpdates => crate::update::spawn_check(true),
        Hit::AppAudio => {
            if let Some((new_apps, apps)) = with(|st| (st.cfg.audio_new_apps, st.cfg.audio_apps.clone())) {
                crate::mixer::open(hwnd, new_apps, apps);
            }
        }
        Hit::Save => save_and_close(hwnd),
        Hit::Cancel => {
            let _ = DestroyWindow(hwnd);
        }
        Hit::Seg(g, i) => {
            with(|st| {
                let c = &mut st.cfg;
                match g {
                    Group::Res => c.output_height = st.heights.get(i).copied().unwrap_or(0),
                    Group::Fps => c.fps = if i == 0 { 30 } else { 60 },
                    Group::Codec => c.codec = st.codecs.get(i).copied().unwrap_or(Codec::Hevc),
                    Group::Quality => c.bitrate_kbps = QUALITY_PRESETS[i].2,
                    Group::Secs => c.buffer_seconds = SECONDS[i],
                    Group::Bitrate => c.bitrate_kbps = st.bitrates.get(i).copied().unwrap_or(c.bitrate_kbps),
                    Group::Lang => {
                        // Vista previa inmediata del idioma en esta ventana.
                        c.language = LANGS[i];
                        i18n::set(c.language);
                        let t = window_title();
                        let _ = SetWindowTextW(hwnd, PCWSTR(t.as_ptr()));
                    }
                }
                kick(st);
            });
        }
        Hit::Toggle(t) => {
            with(|st| {
                let c = &mut st.cfg;
                match t {
                    Tog::Audio => c.audio = !c.audio,
                    Tog::Mic => c.microphone = !c.microphone,
                    Tog::Denoise => c.mic_noise_suppression = !c.mic_noise_suppression,
                    Tog::Updates => c.check_updates = !c.check_updates,
                    Tog::Startup => st.startup = !st.startup,
                }
                kick(st);
            });
        }
        Hit::Step(..) | Hit::StepValue(_) => {}
    }
    let _ = InvalidateRect(hwnd, None, false);
}

unsafe fn pick_source(hwnd: HWND) {
    let Some((anchor, cfg)) = with(|st| {
        st.monitors = capture::list_monitors();
        let r = st.hits.iter().find(|h| h.1 == Hit::Source).map(|h| h.0);
        (r.map(|r| (r, st.dpi)), st.cfg.clone())
    }) else {
        return;
    };
    let monitors = capture::list_monitors();
    let windows = capture::list_windows();
    let Ok(menu) = CreatePopupMenu() else { return };
    let add = |id: u32, text: &str, flags: MENU_ITEM_FLAGS| {
        let t = wide(text);
        let _ = AppendMenuW(menu, flags, id as usize, PCWSTR(t.as_ptr()));
    };
    // Entradas: monitores (0..) y ventanas (100..).
    add(0, tr("Pantallas", "Displays"), MF_STRING | MF_GRAYED);
    for (i, m) in monitors.iter().enumerate() {
        let idx = if m.primary { 0 } else { i as u32 + 1 };
        let checked = cfg.source == Source::Monitor && (cfg.monitor == idx || cfg.monitor == i as u32 + 1);
        let primary = if m.primary { tr("   (principal)", "   (primary)") } else { "" };
        let label = format!("{} {}   {}×{}{primary}", tr("Pantalla", "Display"), i + 1, m.width, m.height);
        add(MENU_BASE + i as u32, &label, MF_STRING | if checked { MF_CHECKED } else { MF_UNCHECKED });
    }
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    add(0, tr("Ventanas", "Windows"), MF_STRING | MF_GRAYED);
    if windows.is_empty() {
        add(0, tr("(no hay ventanas)", "(no windows)"), MF_STRING | MF_GRAYED);
    }
    for (i, wi) in windows.iter().enumerate() {
        let title: String = if wi.title.chars().count() > 60 { wi.title.chars().take(60).collect::<String>() + "…" } else { wi.title.clone() };
        let checked = cfg.source == Source::Window && wi.exe.eq_ignore_ascii_case(&cfg.window_exe) && wi.title == cfg.window_title;
        add(MENU_BASE + 100 + i as u32, &format!("{title}   ·   {}", wi.exe), MF_STRING | if checked { MF_CHECKED } else { MF_UNCHECKED });
    }
    let mut pt = POINT::default();
    if let Some((r, dpi)) = anchor {
        pt = POINT { x: (r.left * dpi / 96.0) as i32, y: ((r.bottom + 4.0) * dpi / 96.0) as i32 };
        let _ = ClientToScreen(hwnd, &mut pt);
    }
    let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_LEFTALIGN | TPM_TOPALIGN | TPM_NONOTIFY, pt.x, pt.y, 0, hwnd, None).0 as u32;
    let _ = DestroyMenu(menu);
    if cmd < MENU_BASE {
        return;
    }
    let i = (cmd - MENU_BASE) as usize;
    with(|st| {
        if i < 100 {
            if let Some(m) = monitors.get(i) {
                st.cfg.source = Source::Monitor;
                st.cfg.monitor = if m.primary { 0 } else { i as u32 + 1 };
            }
        } else if let Some(wi) = windows.get(i - 100) {
            st.cfg.source = Source::Window;
            st.cfg.window_exe = wi.exe.clone();
            st.cfg.window_title = wi.title.clone();
        }
    });
}

unsafe fn browse(hwnd: HWND) {
    let current = with(|st| st.cfg.output_dir.clone()).unwrap_or_default();
    let r = (|| -> windows::core::Result<Option<String>> {
        let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dlg.SetOptions(dlg.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)?;
        let title = wide(tr("Carpeta donde guardar los clips", "Folder to save clips in"));
        dlg.SetTitle(PCWSTR(title.as_ptr()))?;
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
            with(|st| st.cfg.output_dir = PathBuf::from(path));
        }
        Ok(None) => {}
        Err(e) => crate::log!("selector de carpeta: {e}"),
    }
}

unsafe fn save_and_close(hwnd: HWND) {
    if with(|st| st.capturing) == Some(true) {
        stop_capture();
    }
    let Some(cfg) = with(|st| st.cfg.clone()) else { return };
    let cfg = cfg.sanitized();
    // El atajo se registra aca (hilo de UI): si otra app ya lo tiene, se avisa y no se cierra.
    if !ui::register_hotkey(&cfg.hotkey) {
        with(|st| {
            let label = hotkey::display_str(&st.cfg.hotkey);
            st.hotkey_error = Some(if i18n::is_es() {
                format!("{label} ya lo usa otra app (o Windows). Elige otro atajo.")
            } else {
                format!("{label} is already used by another app (or Windows). Pick another shortcut.")
            });
        });
        let _ = InvalidateRect(hwnd, None, false);
        return;
    }
    // Inicio con Windows: va directo al registro (no pasa por el hilo de control).
    if let Some((want, live)) = with(|st| (st.startup, st.startup_live)) {
        if want != live {
            match crate::autostart::set(want) {
                Ok(()) => crate::log!("iniciar con Windows: {want}"),
                Err(e) => {
                    crate::log!("no se pudo cambiar el inicio con Windows: {e}");
                    ui::notify(tr("No se pudo cambiar el inicio con Windows", "Could not change start with Windows"), &e, false);
                }
            }
        }
    }
    i18n::set(cfg.language);
    with(|st| st.saved = true);
    ui::send(Request::Apply(cfg));
    let _ = DestroyWindow(hwnd);
}

/// Termina la captura del atajo y vuelve a activar el atajo global actual.
fn stop_capture() {
    with(|st| {
        st.capturing = false;
        st.swallow_keyup = true;
    });
    ui::suspend_hotkey(false);
}

/// Tecla durante la captura del atajo. Devuelve true si la tecla se consumio.
unsafe fn capture_key(hwnd: HWND, vk: u32) -> bool {
    if with(|st| st.capturing) != Some(true) {
        return false;
    }
    if vk == VK_ESCAPE.0 as u32 {
        stop_capture();
    } else if !hotkey::is_modifier(vk) {
        let h = Hotkey::from_keydown(vk);
        if h.is_valid() {
            with(|st| {
                st.cfg.hotkey = h.to_config();
                st.hotkey_error = None;
            });
            stop_capture();
        } else {
            with(|st| {
                st.hotkey_error = Some(
                    tr(
                        "Combina la tecla con Ctrl, Alt o Win (solas solo valen F1–F24, Pausa y Bloq Despl).",
                        "Combine the key with Ctrl, Alt or Win (only F1–F24, Pause and Scroll Lock work alone).",
                    )
                    .to_string(),
                )
            });
        }
    }
    let _ = InvalidateRect(hwnd, None, false);
    true
}

// ---------------------------------------------------------------------------------------
// Mensajes

fn mouse_dip(st: &State, lp: LPARAM) -> (f32, f32) {
    let x = (lp.0 & 0xffff) as i16 as f32;
    let y = ((lp.0 >> 16) & 0xffff) as i16 as f32;
    (x * 96.0 / st.dpi, y * 96.0 / st.dpi)
}

fn hit_at(st: &State, x: f32, y: f32) -> Option<Hit> {
    st.hits.iter().rev().find(|(r, _)| contains(r, x, y)).map(|h| h.1)
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(hwnd, &mut ps);
            with(|st| paint(st));
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_SIZE => {
            with(|st| {
                if let Some(rt) = &st.rt {
                    let w = (lp.0 & 0xffff) as u32;
                    let h = ((lp.0 >> 16) & 0xffff) as u32;
                    let _ = rt.Resize(&D2D_SIZE_U { width: w, height: h });
                }
            });
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let changed = with(|st| {
                if !st.tracking {
                    let mut tme = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                    let _ = TrackMouseEvent(&mut tme);
                    st.tracking = true;
                }
                let (x, y) = mouse_dip(st, lp);
                let h = hit_at(st, x, y);
                let changed = h != st.hover;
                st.hover = h;
                changed
            });
            if changed == Some(true) {
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE_ => {
            with(|st| {
                st.tracking = false;
                st.hover = None;
            });
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_SETCURSOR if (lp.0 & 0xffff) as u32 == HTCLIENT => {
            let hand = with(|st| st.hover.is_some_and(|h| !matches!(h, Hit::StepValue(_)))).unwrap_or(false);
            let _ = SetCursor(LoadCursorW(None, if hand { IDC_HAND } else { IDC_ARROW }).unwrap_or_default());
            LRESULT(1)
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let fast = wp.0 & 0x4 != 0; // MK_SHIFT
            let hit = with(|st| {
                let (x, y) = mouse_dip(st, lp);
                let h = hit_at(st, x, y);
                st.pressed = h;
                st.hover = h;
                // Los steppers actuan al apretar y se repiten mientras se mantiene.
                if let Some(Hit::Step(s, d)) = h {
                    apply_step(&mut st.cfg, s, d, fast);
                    kick(st);
                    SetTimer(hwnd, TIMER_REPEAT, 380, None);
                }
                h
            })
            .flatten();
            if hit.is_some() {
                SetCapture(hwnd);
            }
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let _ = KillTimer(hwnd, TIMER_REPEAT);
            let _ = ReleaseCapture();
            let fire = with(|st| {
                let (x, y) = mouse_dip(st, lp);
                let h = hit_at(st, x, y);
                let pressed = st.pressed.take();
                if h.is_some() && h == pressed && !matches!(h, Some(Hit::Step(..))) {
                    h
                } else {
                    None
                }
            })
            .flatten();
            let _ = InvalidateRect(hwnd, None, false);
            if let Some(h) = fire {
                activate(hwnd, h);
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp.0 >> 16) & 0xffff) as i16;
            let fast = wp.0 & 0x4 != 0;
            let mut pt = POINT { x: (lp.0 & 0xffff) as i16 as i32, y: ((lp.0 >> 16) & 0xffff) as i16 as i32 };
            let _ = ScreenToClient(hwnd, &mut pt);
            with(|st| {
                let x = pt.x as f32 * 96.0 / st.dpi;
                let y = pt.y as f32 * 96.0 / st.dpi;
                if let Some(Hit::Step(s, _) | Hit::StepValue(s)) = hit_at(st, x, y) {
                    apply_step(&mut st.cfg, s, if delta > 0 { 1 } else { -1 }, fast);
                    kick(st);
                }
            });
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_TIMER => {
            match wp.0 {
                TIMER_ANIM => {
                    let done = with(|st| {
                        let moving = step_anim(st);
                        if !moving {
                            st.animating = false;
                        }
                        !moving
                    });
                    if done != Some(false) {
                        let _ = KillTimer(hwnd, TIMER_ANIM);
                    }
                }
                TIMER_REPEAT => {
                    with(|st| {
                        if let (Some(Hit::Step(s, d)), true) = (st.pressed, st.pressed == st.hover) {
                            apply_step(&mut st.cfg, s, d, false);
                            kick(st);
                        }
                    });
                    SetTimer(hwnd, TIMER_REPEAT, 55, None);
                }
                _ => {}
            }
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if capture_key(hwnd, wp.0 as u32) {
                return LRESULT(0);
            }
            if msg == WM_KEYDOWN {
                // Mientras se mantienen modificadores se redibuja ("Ctrl + …").
                LRESULT(0)
            } else {
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
        WM_KEYUP | WM_SYSKEYUP | WM_CHAR | WM_SYSCHAR => {
            let swallow = with(|st| {
                if st.capturing {
                    let _ = InvalidateRect(hwnd, None, false);
                    return true;
                }
                if st.swallow_keyup && (msg == WM_KEYUP || msg == WM_SYSKEYUP) {
                    // Soltar Alt/F10 despues de capturar no debe abrir el menu de sistema.
                    if held_modifiers().is_empty() {
                        st.swallow_keyup = false;
                    }
                    return true;
                }
                false
            })
            .unwrap_or(false);
            if swallow {
                LRESULT(0)
            } else {
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
        WM_KILLFOCUS => {
            if with(|st| st.capturing) == Some(true) {
                stop_capture();
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            match wp.0 & 0xffff {
                ID_OK => save_and_close(hwnd),
                ID_CANCEL => {
                    let _ = DestroyWindow(hwnd);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let dpi = (wp.0 & 0xffff) as f32;
            let r = &*(lp.0 as *const RECT);
            with(|st| {
                st.dpi = dpi;
                st.rt = None; // se recrea con el dpi nuevo en el proximo WM_PAINT
                st.brush = None;
            });
            let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = KillTimer(hwnd, TIMER_ANIM);
            let _ = KillTimer(hwnd, TIMER_REPEAT);
            // Libera fabricas, render target y fuentes: cerrada no queda nada vivo.
            let st = STATE.with(|s| s.try_borrow_mut().ok().and_then(|mut g| g.take()));
            if let Some(st) = st {
                if st.capturing {
                    ui::suspend_hotkey(false);
                }
                if !st.saved {
                    // Cancelado: se descarta la vista previa del idioma.
                    i18n::set(st.live.language);
                }
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
