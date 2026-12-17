//! App audio window: one column per app (icon, name, checkbox) to choose which apps the
//! system audio records. Opened from the settings window; "Accept" hands the choices back to
//! it, and they're applied with the rest of the settings on Save.
//!
//! Apps are remembered by executable, so an app you turned off stays off the next time it
//! opens. The first column decides what happens with apps you haven't chosen for yet.

use crate::app_audio;
use crate::config::AudioApp;
use crate::i18n::tr;
use crate::settings::{
    allow_dark_menus, col, colorref, contains, mix, rect, text_format, Painter, CENTER, C_ACCENT, C_ACCENT_HOVER, C_BG, C_BORDER, C_CARD,
    C_DIM, C_FAINT, C_FIELD, C_FIELD_HOVER, C_ON_ACCENT, C_TEXT,
};
use crate::ui::wide;
use std::cell::RefCell;
use std::path::PathBuf;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_ESCAPE, VK_RETURN};
use windows::Win32::UI::Shell::SHDefExtractIconW;
use windows::Win32::UI::WindowsAndMessaging::*;

const PAD: f32 = 22.0;
const TOP: f32 = 84.0;
const COL_W: f32 = 100.0;
const COL_H: f32 = 196.0;
const COL_GAP: f32 = 10.0;
const ICON: f32 = 40.0;
/// Columns visible without scrolling (the window grows up to this many).
const MAX_COLS: usize = 7;
const WIN_H: f32 = TOP + COL_H + 26.0 + 36.0 + PAD;
const TIMER_REFRESH: usize = 1;
const WM_MOUSELEAVE_: u32 = 0x02A3;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    NewApps,
    App(usize),
    /// The × of a closed app: forget it (it goes back to following "New apps").
    Forget(usize),
    Accept,
    Cancel,
}

struct App {
    exe: String,
    name: String,
    path: PathBuf,
    running: bool,
    /// None = never chosen: follows "New apps".
    record: Option<bool>,
    icon: Option<IWICBitmapSource>,
    icon_tried: bool,
    bitmap: Option<ID2D1Bitmap>,
}

struct Fonts {
    title: IDWriteTextFormat,
    body: IDWriteTextFormat,
    body_sb: IDWriteTextFormat,
    small: IDWriteTextFormat,
    name: IDWriteTextFormat,
}

struct State {
    hwnd: HWND,
    owner: HWND,
    dpi: f32,
    d2d: ID2D1Factory,
    wic: Option<IWICImagingFactory>,
    fonts: Fonts,
    rt: Option<ID2D1HwndRenderTarget>,
    brush: Option<ID2D1SolidColorBrush>,
    apps: Vec<App>,
    new_apps: bool,
    hits: Vec<(D2D_RECT_F, Hit)>,
    hover: Option<Hit>,
    pressed: Option<Hit>,
    tracking: bool,
    /// Horizontal scroll of the app columns (DIP).
    scroll: f32,
    width: f32,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

fn window_title() -> Vec<u16> {
    wide(tr("Clipper · Audio de apps", "Clipper · App audio"))
}

/// Opens the window over the settings window (which is disabled meanwhile, like a dialog).
pub fn open(owner: HWND, new_apps: bool, remembered: Vec<AudioApp>) {
    if let Some(h) = STATE.with(|s| s.try_borrow().ok().and_then(|g| g.as_ref().map(|s| s.hwnd))) {
        unsafe {
            let _ = SetForegroundWindow(h);
        }
        return;
    }
    unsafe {
        if let Err(e) = create(owner, new_apps, remembered) {
            crate::log!("could not open the app audio window: {e}");
            let _ = EnableWindow(owner, true);
        }
    }
}

/// Apps with audio right now, plus the remembered ones (closed ones last).
fn build_list(remembered: &[AudioApp]) -> Vec<App> {
    let mut apps: Vec<App> = Vec::new();
    let procs = app_audio::session_processes();
    for p in &procs {
        if apps.iter().any(|a| a.exe == p.app_exe) {
            continue;
        }
        let mem = remembered.iter().find(|a| a.exe == p.app_exe);
        apps.push(App {
            name: app_audio::display_name(&p.app_path),
            exe: p.app_exe.clone(),
            path: p.app_path.clone(),
            running: true,
            record: mem.map(|m| m.record),
            icon: None,
            icon_tried: false,
            bitmap: None,
        });
    }
    apps.sort_by_key(|a| a.name.to_lowercase());
    // Helpers folded into their app (e.g. a player's audio engine) aren't shown, and an older
    // choice made for one is dropped on Accept: they follow their app now.
    let helpers: Vec<&str> = procs.iter().filter(|p| p.exe != p.app_exe).map(|p| p.exe.as_str()).collect();
    let mut closed: Vec<App> = remembered
        .iter()
        .filter(|m| !apps.iter().any(|a| a.exe == m.exe) && !helpers.contains(&m.exe.as_str()))
        .map(|m| App {
            exe: m.exe.clone(),
            name: if m.name.is_empty() { m.exe.clone() } else { m.name.clone() },
            path: m.path.clone(),
            running: false,
            record: Some(m.record),
            icon: None,
            icon_tried: false,
            bitmap: None,
        })
        .collect();
    // Remembered apps without audio right now: open ones first, then the closed ones.
    let exes = app_audio::running_exes();
    for a in closed.iter_mut() {
        a.running = exes.contains(&a.exe);
    }
    closed.sort_by_key(|a| (!a.running, a.name.to_lowercase()));
    apps.extend(closed);
    apps
}

fn width_for(n_apps: usize) -> f32 {
    let cols = (n_apps.max(3) + 1).min(MAX_COLS + 1) as f32;
    (2.0 * PAD + cols * COL_W + (cols - 1.0) * COL_GAP).max(520.0)
}

unsafe fn create(owner: HWND, new_apps: bool, remembered: Vec<AudioApp>) -> windows::core::Result<()> {
    let hinst: HINSTANCE = GetModuleHandleW(None)?.into();
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinst,
        lpszClassName: w!("ClipperAppAudio"),
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        hIcon: crate::ui::app_icon(hinst, false),
        hIconSm: crate::ui::app_icon(hinst, true),
        ..Default::default()
    };
    RegisterClassExW(&wc);
    allow_dark_menus();

    let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
    let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
    let name = text_format(&dw, 12.0, DWRITE_FONT_WEIGHT_NORMAL)?;
    name.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
    name.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
    let fonts = Fonts {
        title: text_format(&dw, 19.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
        body: text_format(&dw, 13.5, DWRITE_FONT_WEIGHT_NORMAL)?,
        body_sb: text_format(&dw, 13.5, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
        small: text_format(&dw, 12.0, DWRITE_FONT_WEIGHT_NORMAL)?,
        name,
    };
    let apps = build_list(&remembered);
    let width = width_for(apps.len());

    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU;
    let title = window_title();
    let hwnd = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        w!("ClipperAppAudio"),
        PCWSTR(title.as_ptr()),
        style,
        CW_USEDEFAULT,
        CW_USEDEFAULT,
        width as i32,
        WIN_H as i32,
        owner,
        None,
        hinst,
        None,
    )?;
    let on: BOOL = true.into();
    let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &on as *const _ as *const _, 4);
    let caption = colorref(C_BG);
    let _ = DwmSetWindowAttribute(hwnd, DWMWA_CAPTION_COLOR, &caption as *const _ as *const _, 4);
    let border = colorref(C_BORDER);
    let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &border as *const _ as *const _, 4);

    let dpi = GetDpiForWindow(hwnd).max(96) as f32;
    let st = State {
        hwnd,
        owner,
        dpi,
        d2d,
        wic: CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok(),
        fonts,
        rt: None,
        brush: None,
        apps,
        new_apps,
        hits: Vec::new(),
        hover: None,
        pressed: None,
        tracking: false,
        scroll: 0.0,
        width,
    };
    STATE.with(|s| *s.borrow_mut() = Some(st));

    // Centered over the settings window.
    let mut rc = RECT { left: 0, top: 0, right: (width * dpi / 96.0) as i32, bottom: (WIN_H * dpi / 96.0) as i32 };
    let _ = AdjustWindowRectExForDpi(&mut rc, style, false, WINDOW_EX_STYLE(0), dpi as u32);
    let (ww, wh) = (rc.right - rc.left, rc.bottom - rc.top);
    let mut orc = RECT::default();
    let _ = GetWindowRect(owner, &mut orc);
    let x = orc.left + (orc.right - orc.left - ww) / 2;
    let y = orc.top + (orc.bottom - orc.top - wh) / 2;
    let _ = SetWindowPos(hwnd, None, x, y, ww, wh, SWP_NOZORDER);
    let _ = EnableWindow(owner, false);
    let _ = ShowWindow(hwnd, SW_SHOW);
    let _ = SetForegroundWindow(hwnd);
    // New apps that start playing while the window is open show up too.
    SetTimer(hwnd, TIMER_REFRESH, 2000, None);
    Ok(())
}

/// Icon of an executable as a WIC bitmap (premultiplied BGRA), at `px` pixels.
unsafe fn load_icon(wic: &IWICImagingFactory, path: &std::path::Path, px: u32) -> Option<IWICBitmapSource> {
    if path.as_os_str().is_empty() {
        return None;
    }
    let p = wide(&path.to_string_lossy());
    let mut icon = HICON::default();
    SHDefExtractIconW(PCWSTR(p.as_ptr()), 0, 0, Some(&mut icon), None, px).ok().ok()?;
    if icon.is_invalid() {
        return None;
    }
    let bmp = wic.CreateBitmapFromHICON(icon);
    let _ = DestroyIcon(icon);
    let conv = wic.CreateFormatConverter().ok()?;
    conv.Initialize(&bmp.ok()?, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeMedianCut).ok()?;
    windows::core::Interface::cast(&conv).ok()
}

// ---------------------------------------------------------------------------------------
// Drawing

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
        // Bitmaps belong to the old render target.
        for a in st.apps.iter_mut() {
            a.bitmap = None;
        }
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

fn content_width(n_apps: usize) -> f32 {
    let cols = n_apps as f32;
    (cols * COL_W + (cols - 1.0) * COL_GAP).max(0.0)
}

unsafe fn draw(st: &mut State, p: &Painter) {
    let w = st.width;
    p.text(tr("Audio de apps", "App audio"), rect(PAD, 16.0, w - 2.0 * PAD, 28.0), &st.fonts.title, C_TEXT, 1.0, crate::settings::LEFT);
    p.text(
        tr(
            "Marca las apps que se graban. Se recuerdan aunque estén cerradas.",
            "Check the apps that get recorded. They're remembered even while closed.",
        ),
        rect(PAD, 46.0, w - 2.0 * PAD, 20.0),
        &st.fonts.small,
        C_DIM,
        1.0,
        crate::settings::LEFT,
    );

    // "New apps" stays pinned on the left; the app columns scroll next to it.
    let pinned = rect(PAD, TOP - 4.0, COL_W, COL_H + 8.0);
    column(st, p, PAD, Hit::NewApps, &pinned);
    let view = rect(PAD + COL_W + COL_GAP, TOP - 4.0, w - 2.0 * PAD - COL_W - COL_GAP, COL_H + 8.0);
    let max_scroll = (content_width(st.apps.len()) - (view.right - view.left)).max(0.0);
    st.scroll = st.scroll.clamp(0.0, max_scroll);
    p.rt.PushAxisAlignedClip(&view, D2D1_ANTIALIAS_MODE_ALIASED);

    let x0 = view.left - st.scroll;
    let px = (ICON * st.dpi / 96.0).round() as u32;
    for i in 0..st.apps.len() {
        let x = x0 + i as f32 * (COL_W + COL_GAP);
        if x > view.right || x + COL_W < view.left {
            continue;
        }
        // Icons are loaded the first time a column is visible.
        let a = &mut st.apps[i];
        if !a.icon_tried {
            a.icon_tried = true;
            if let Some(wic) = &st.wic {
                a.icon = load_icon(wic, &a.path, px);
            }
        }
        if a.bitmap.is_none() {
            if let Some(src) = &a.icon {
                a.bitmap = p.rt.CreateBitmapFromWicBitmap(src, None).ok();
            }
        }
        column(st, p, x, Hit::App(i), &view);
    }
    p.rt.PopAxisAlignedClip();

    // Scroll bar when the apps don't fit.
    if max_scroll > 0.0 {
        let track = rect(view.left, TOP + COL_H + 10.0, view.right - view.left, 4.0);
        p.fill(track, 2.0, C_FIELD, 1.0);
        let tw = track.right - track.left;
        let thumb_w = (tw * tw / (tw + max_scroll)).max(30.0);
        let tx = track.left + (tw - thumb_w) * st.scroll / max_scroll;
        p.fill(rect(tx, track.top, thumb_w, 4.0), 2.0, C_DIM, 0.8);
    }

    // Footer
    let fy = WIN_H - PAD - 36.0;
    let accept = rect(w - PAD - 124.0, fy, 124.0, 36.0);
    let cancel = rect(accept.left - 12.0 - 112.0, fy, 112.0, 36.0);
    p.fill(accept, 9.0, if st.hover == Some(Hit::Accept) { C_ACCENT_HOVER } else { C_ACCENT }, 1.0);
    p.text(tr("Aceptar", "Accept"), accept, &st.fonts.body_sb, C_ON_ACCENT, 1.0, CENTER);
    if st.hover == Some(Hit::Cancel) {
        p.fill(cancel, 9.0, C_FIELD, 1.0);
    }
    p.stroke(cancel, 9.0, C_BORDER, 1.0);
    p.text(tr("Cancelar", "Cancel"), cancel, &st.fonts.body, C_TEXT, 1.0, CENTER);
    st.hits.push((accept, Hit::Accept));
    st.hits.push((cancel, Hit::Cancel));
    let hint = tr("Se aplica al guardar la configuración", "Applied when you save the settings");
    p.text(hint, rect(PAD, fy, cancel.left - PAD - 12.0, 36.0), &st.fonts.small, C_FAINT, 1.0, crate::settings::LEFT);
}

unsafe fn column(st: &mut State, p: &Painter, x: f32, hit: Hit, view: &D2D_RECT_F) {
    let r = rect(x, TOP, COL_W, COL_H);
    let hov = st.hover == Some(hit);
    let (on, name, sub, running) = match hit {
        Hit::App(i) => {
            let a = &st.apps[i];
            let sub = if a.running { "" } else { tr("cerrada", "closed") };
            (a.record.unwrap_or(st.new_apps), a.name.clone(), sub, a.running)
        }
        _ => (st.new_apps, tr("Apps nuevas", "New apps").to_string(), tr("sin elegir", "not chosen"), true),
    };
    let base = if hit == Hit::NewApps { mix(C_CARD, C_ACCENT, 0.10) } else { C_CARD };
    p.fill(r, 12.0, if hov { mix(base, C_FIELD_HOVER, 0.6) } else { base }, 1.0);
    p.stroke(r, 12.0, if hit == Hit::NewApps { mix(C_BORDER, C_ACCENT, 0.35) } else { C_BORDER }, 1.0);

    // Checkbox
    let cb = rect(x + (COL_W - 22.0) / 2.0, TOP + 16.0, 22.0, 22.0);
    if on {
        p.fill(cb, 6.0, if hov { C_ACCENT_HOVER } else { C_ACCENT }, 1.0);
        p.line(cb.left + 5.5, cb.top + 11.5, cb.left + 9.5, cb.top + 15.5, 2.2, C_ON_ACCENT, 1.0);
        p.line(cb.left + 9.5, cb.top + 15.5, cb.left + 16.5, cb.top + 7.0, 2.2, C_ON_ACCENT, 1.0);
    } else {
        p.fill(cb, 6.0, C_FIELD, 1.0);
        p.stroke(cb, 6.0, C_DIM, 0.9);
    }

    // Icon (dimmed when not recorded)
    let ir = rect(x + (COL_W - ICON) / 2.0, TOP + 58.0, ICON, ICON);
    let alpha = if on { 1.0 } else { 0.35 };
    match hit {
        Hit::App(i) => {
            if let Some(b) = &st.apps[i].bitmap {
                p.rt.DrawBitmap(b, Some(&ir), alpha * if running { 1.0 } else { 0.7 }, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
            } else {
                // No icon: first letter in a tile.
                p.fill(ir, 10.0, C_FIELD_HOVER, alpha);
                let letter: String = name.chars().take(1).collect::<String>().to_uppercase();
                p.text(&letter, ir, &st.fonts.title, C_TEXT, alpha, CENTER);
            }
        }
        _ => {
            p.circle(ir.left + ICON / 2.0, ir.top + ICON / 2.0, ICON / 2.0, C_FIELD_HOVER, alpha);
            p.line(ir.left + ICON / 2.0, ir.top + 11.0, ir.left + ICON / 2.0, ir.bottom - 11.0, 2.4, C_TEXT, alpha);
            p.line(ir.left + 11.0, ir.top + ICON / 2.0, ir.right - 11.0, ir.top + ICON / 2.0, 2.4, C_TEXT, alpha);
        }
    }

    // Name (up to 3 lines) and status
    p.text(&name, rect(x + 8.0, TOP + 110.0, COL_W - 16.0, 50.0), &st.fonts.name, C_TEXT, if on { 1.0 } else { 0.55 }, CENTER);
    if !sub.is_empty() {
        p.text(sub, rect(x + 6.0, TOP + COL_H - 30.0, COL_W - 12.0, 20.0), &st.fonts.small, C_FAINT, 1.0, CENTER);
    }

    let vis = |r: &D2D_RECT_F| D2D_RECT_F {
        left: r.left.max(view.left),
        top: r.top,
        right: r.right.min(view.right),
        bottom: r.bottom,
    };
    st.hits.push((vis(&r), hit));
    // × to forget a closed app (shown on hover).
    if let Hit::App(i) = hit {
        if !running {
            let fr = rect(x + COL_W - 26.0, TOP + 6.0, 20.0, 20.0);
            if hov || st.hover == Some(Hit::Forget(i)) {
                let fh = st.hover == Some(Hit::Forget(i));
                if fh {
                    p.fill(fr, 6.0, C_FIELD, 1.0);
                }
                let c = if fh { C_TEXT } else { C_DIM };
                p.line(fr.left + 6.0, fr.top + 6.0, fr.right - 6.0, fr.bottom - 6.0, 1.5, c, 1.0);
                p.line(fr.right - 6.0, fr.top + 6.0, fr.left + 6.0, fr.bottom - 6.0, 1.5, c, 1.0);
            }
            if fr.left >= view.left && fr.right <= view.right {
                st.hits.push((fr, Hit::Forget(i)));
            }
        }
    }
}

// ---------------------------------------------------------------------------------------
// Actions

unsafe fn close(hwnd: HWND) {
    // Re-enable the settings window first, so it gets the focus back.
    if let Some(owner) = with(|st| st.owner) {
        let _ = EnableWindow(owner, true);
    }
    let _ = DestroyWindow(hwnd);
}

unsafe fn accept(hwnd: HWND) {
    let Some((new_apps, apps)) = with(|st| {
        let apps: Vec<AudioApp> = st
            .apps
            .iter()
            .filter_map(|a| {
                a.record.map(|record| AudioApp { exe: a.exe.clone(), name: a.name.clone(), path: a.path.clone(), record })
            })
            .collect();
        (st.new_apps, apps)
    }) else {
        return;
    };
    crate::settings::set_audio_apps(new_apps, apps);
    close(hwnd);
}

unsafe fn activate(hwnd: HWND, hit: Hit) {
    match hit {
        Hit::Accept => return accept(hwnd),
        Hit::Cancel => return close(hwnd),
        Hit::NewApps => {
            with(|st| st.new_apps = !st.new_apps);
        }
        Hit::App(i) => {
            with(|st| {
                let new_apps = st.new_apps;
                if let Some(a) = st.apps.get_mut(i) {
                    a.record = Some(!a.record.unwrap_or(new_apps));
                }
            });
        }
        Hit::Forget(i) => {
            with(|st| {
                if i < st.apps.len() {
                    st.apps.remove(i);
                }
                st.hover = None;
            });
        }
    }
    let _ = InvalidateRect(hwnd, None, false);
}

/// Adds the apps that started playing since the window opened.
fn refresh(st: &mut State) -> bool {
    let procs = app_audio::session_processes();
    let exes = app_audio::running_exes();
    let mut changed = false;
    for a in st.apps.iter_mut() {
        let running = exes.contains(&a.exe);
        changed |= running != a.running;
        a.running = running;
    }
    // An app nobody chose for that closed goes away; chosen ones stay (remembered).
    let before = st.apps.len();
    st.apps.retain(|a| a.running || a.record.is_some());
    if st.apps.len() != before {
        changed = true;
        st.hover = None;
    }
    for p in procs {
        if st.apps.iter().any(|a| a.exe == p.app_exe) {
            continue;
        }
        st.apps.push(App {
            name: app_audio::display_name(&p.app_path),
            exe: p.app_exe,
            path: p.app_path,
            running: true,
            record: None,
            icon: None,
            icon_tried: false,
            bitmap: None,
        });
        changed = true;
    }
    changed
}

// ---------------------------------------------------------------------------------------
// Messages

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
            let hand = with(|st| st.hover.is_some()).unwrap_or(false);
            let _ = SetCursor(LoadCursorW(None, if hand { IDC_HAND } else { IDC_ARROW }).unwrap_or_default());
            LRESULT(1)
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let hit = with(|st| {
                let (x, y) = mouse_dip(st, lp);
                let h = hit_at(st, x, y);
                st.pressed = h;
                h
            })
            .flatten();
            if hit.is_some() {
                SetCapture(hwnd);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let _ = ReleaseCapture();
            let fire = with(|st| {
                let (x, y) = mouse_dip(st, lp);
                let h = hit_at(st, x, y);
                let pressed = st.pressed.take();
                if h.is_some() && h == pressed {
                    h
                } else {
                    None
                }
            })
            .flatten();
            if let Some(h) = fire {
                activate(hwnd, h);
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            let delta = ((wp.0 >> 16) & 0xffff) as i16 as f32;
            // Vertical wheel scrolls the columns sideways.
            let d = if msg == WM_MOUSEWHEEL { -delta } else { delta };
            with(|st| st.scroll += d / 120.0 * (COL_W + COL_GAP));
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_TIMER => {
            if wp.0 == TIMER_REFRESH && with(refresh) == Some(true) {
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            match wp.0 as u16 {
                k if k == VK_ESCAPE.0 => close(hwnd),
                k if k == VK_RETURN.0 => accept(hwnd),
                _ => {}
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let dpi = (wp.0 & 0xffff) as f32;
            let r = &*(lp.0 as *const RECT);
            with(|st| {
                st.dpi = dpi;
                st.rt = None;
                st.brush = None;
                for a in st.apps.iter_mut() {
                    a.icon = None;
                    a.icon_tried = false;
                    a.bitmap = None;
                }
            });
            let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_CLOSE => {
            close(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = KillTimer(hwnd, TIMER_REFRESH);
            let st = STATE.with(|s| s.try_borrow_mut().ok().and_then(|mut g| g.take()));
            if let Some(st) = st {
                // Closed some other way (e.g. the settings window went away first).
                let _ = EnableWindow(st.owner, true);
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
