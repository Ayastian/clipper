//! Captura de monitor o ventana con Windows.Graphics.Capture. El frame se queda en la GPU:
//! cada frame nuevo se copia a una textura "ultimo frame" que el hilo de video lee a ritmo
//! constante. Si la fuente cambia de tamaño (ventana redimensionada, cambio de resolucion)
//! se recrea el frame pool y la textura; el hilo de video escala al tamaño fijo del encoder.

use crate::util::SendPtr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use windows::core::{IInspectable, Interface, Result, PWSTR};
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, MonitorFromPoint, HDC, HMONITOR, MONITORINFO, MONITOR_DEFAULTTOPRIMARY};
use windows::Win32::System::Threading::{GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::*;

pub struct Gpu {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    pub adapter_name: String,
}

/// Crea el dispositivo D3D11 en la GPU con mas VRAM dedicada (la Radeon, no la iGPU).
pub fn create_gpu() -> Result<Gpu> {
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        let mut best: Option<(IDXGIAdapter1, DXGI_ADAPTER_DESC1)> = None;
        let mut i = 0;
        while let Ok(a) = factory.EnumAdapters1(i) {
            i += 1;
            let d = a.GetDesc1()?;
            if (d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 {
                continue;
            }
            if best.as_ref().map_or(true, |(_, b)| d.DedicatedVideoMemory > b.DedicatedVideoMemory) {
                best = Some((a, d));
            }
        }
        let (adapter, desc) = best.ok_or_else(|| windows::core::Error::from_hresult(windows::Win32::Foundation::E_FAIL))?;
        let name = String::from_utf16_lossy(&desc.Description).trim_end_matches('\0').to_string();

        let mut device = None;
        let mut context = None;
        D3D11CreateDevice(
            &adapter.cast::<IDXGIAdapter>()?,
            D3D_DRIVER_TYPE_UNKNOWN,
            None,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
        let device = device.unwrap();
        let context = context.unwrap();
        // El contexto inmediato lo usan el callback de captura, el hilo de video y el encoder.
        let mt: ID3D11Multithread = device.cast()?;
        let _ = mt.SetMultithreadProtected(true);
        Ok(Gpu { device, context, adapter_name: name })
    }
}

// ---------------------------------------------------------------------------------------
// Enumeracion de fuentes

pub struct MonitorInfo {
    pub handle: HMONITOR,
    pub width: u32,
    pub height: u32,
    pub primary: bool,
}

/// Monitores en orden de enumeracion (el indice + 1 es el valor de `monitor` en la config).
pub fn list_monitors() -> Vec<MonitorInfo> {
    unsafe extern "system" fn cb(m: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        let v = &mut *(data.0 as *mut Vec<MonitorInfo>);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(m, &mut mi);
        let r = mi.rcMonitor;
        v.push(MonitorInfo {
            handle: m,
            width: (r.right - r.left) as u32,
            height: (r.bottom - r.top) as u32,
            primary: mi.dwFlags & 1 != 0, // MONITORINFOF_PRIMARY
        });
        true.into()
    }
    let mut list: Vec<MonitorInfo> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut list as *mut _ as isize));
    }
    list
}

pub fn primary_monitor() -> HMONITOR {
    unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) }
}

/// 0 = principal; N = monitor N en orden de enumeracion (si no existe, el principal).
pub fn pick_monitor(index: u32) -> HMONITOR {
    if index == 0 {
        return primary_monitor();
    }
    list_monitors()
        .get(index as usize - 1)
        .map(|m| m.handle)
        .unwrap_or_else(primary_monitor)
}

#[derive(Clone)]
pub struct WindowInfo {
    pub hwnd: HWND,
    pub title: String,
    /// Nombre del ejecutable (ej. "game.exe").
    pub exe: String,
}

unsafe fn window_text(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = GetWindowTextW(hwnd, &mut buf);
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

unsafe fn window_exe(hwnd: HWND) -> String {
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return String::new() };
    let mut buf = [0u16; 520];
    let mut len = buf.len() as u32;
    let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
    let _ = windows::Win32::Foundation::CloseHandle(h);
    if !ok {
        return String::new();
    }
    let full = String::from_utf16_lossy(&buf[..len as usize]);
    full.rsplit('\\').next().unwrap_or(&full).to_string()
}

/// Ventanas de nivel superior visibles que tiene sentido capturar (como la lista de OBS).
pub fn list_windows() -> Vec<WindowInfo> {
    unsafe extern "system" fn cb(hwnd: HWND, data: LPARAM) -> BOOL {
        let v = &mut *(data.0 as *mut Vec<HWND>);
        v.push(hwnd);
        true.into()
    }
    let mut hwnds: Vec<HWND> = Vec::new();
    let mut out = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut hwnds as *mut _ as isize));
        let me = GetCurrentProcessId();
        for hwnd in hwnds {
            if !IsWindowVisible(hwnd).as_bool() {
                continue;
            }
            if GetWindow(hwnd, GW_OWNER).map_or(false, |o| !o.is_invalid()) {
                continue;
            }
            let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            if ex & WS_EX_TOOLWINDOW.0 != 0 {
                continue;
            }
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut _, 4);
            if cloaked != 0 {
                continue;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == me {
                continue;
            }
            let title = window_text(hwnd);
            if title.trim().is_empty() {
                continue;
            }
            let mut class = [0u16; 64];
            let n = GetClassNameW(hwnd, &mut class);
            let class = String::from_utf16_lossy(&class[..n.max(0) as usize]);
            if matches!(class.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") {
                continue;
            }
            out.push(WindowInfo { hwnd, title, exe: window_exe(hwnd) });
        }
    }
    out
}

/// Busca la ventana guardada en la config: mismo ejecutable (y mismo titulo si hay varias);
/// si el ejecutable esta vacio, solo por titulo.
pub fn find_window(exe: &str, title: &str) -> Option<WindowInfo> {
    let list = list_windows();
    if !exe.is_empty() {
        let same_exe: Vec<&WindowInfo> = list.iter().filter(|w| w.exe.eq_ignore_ascii_case(exe)).collect();
        return same_exe
            .iter()
            .find(|w| w.title == title)
            .or_else(|| same_exe.first())
            .map(|w| (*w).clone());
    }
    list.into_iter().find(|w| w.title == title)
}

// ---------------------------------------------------------------------------------------
// Captura

#[derive(Clone, Copy)]
pub enum Target {
    Monitor(HMONITOR),
    Window(HWND),
}

/// Ultimo frame capturado. La textura puede ser mas grande que el contenido (w x h).
pub struct Frame {
    pub tex: ID3D11Texture2D,
    pub tex_w: u32,
    pub tex_h: u32,
    pub w: u32,
    pub h: u32,
    /// Cambia cada vez que se recrea `tex` (el hilo de video recrea su vista de entrada).
    pub gen: u64,
}

pub type SharedFrame = Arc<Mutex<SendPtr<Frame>>>;

pub struct Capture {
    /// Tamaño inicial de la fuente (define el tamaño del encoder).
    pub width: u32,
    pub height: u32,
    pub frame: SharedFrame,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    _item: GraphicsCaptureItem,
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

fn pack_size(s: SizeInt32) -> u64 {
    ((s.Width as u32 as u64) << 32) | s.Height as u32 as u64
}

unsafe fn create_frame_tex(device: &ID3D11Device, w: u32, h: u32) -> Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut t = None;
    device.CreateTexture2D(&desc, None, Some(&mut t))?;
    Ok(t.unwrap())
}

/// Arranca la captura. `on_closed` se llama (desde otro hilo) si la ventana se cierra.
pub fn start_capture(gpu: &Gpu, target: Target, cursor: bool, on_closed: impl Fn() + Send + 'static) -> Result<Capture> {
    unsafe {
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        let item: GraphicsCaptureItem = match target {
            Target::Monitor(m) => interop.CreateForMonitor(m)?,
            Target::Window(h) => interop.CreateForWindow(h)?,
        };
        let size = item.Size()?;
        let (width, height) = (size.Width.max(2) as u32, size.Height.max(2) as u32);

        let dxgi: IDXGIDevice = gpu.device.cast()?;
        let inspectable: IInspectable = CreateDirect3D11DeviceFromDXGIDevice(&dxgi)?;
        let d3d_device: IDirect3DDevice = inspectable.cast()?;

        let tex = create_frame_tex(&gpu.device, width, height)?;
        let frame: SharedFrame = Arc::new(Mutex::new(SendPtr(Frame { tex, tex_w: width, tex_h: height, w: width, h: height, gen: 0 })));

        let fmt = DirectXPixelFormat::B8G8R8A8UIntNormalized;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&d3d_device, fmt, 2, size)?;

        let pool_size = AtomicU64::new(pack_size(size));
        let shared = frame.clone();
        let gpu_objs = SendPtr((gpu.device.clone(), gpu.context.clone(), d3d_device.clone()));
        pool.FrameArrived(&TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(move |pool, _| {
            let Some(pool) = pool.as_ref() else { return Ok(()) };
            let objs = &gpu_objs; // captura el SendPtr entero, no sus campos
            let (device, context, d3d_device) = &objs.0;
            let Ok(frame) = pool.TryGetNextFrame() else { return Ok(()) };
            let content = frame.ContentSize()?;
            let surface = frame.Surface()?;
            let access: IDirect3DDxgiInterfaceAccess = surface.cast()?;
            let src: ID3D11Texture2D = access.GetInterface()?;
            let mut d = D3D11_TEXTURE2D_DESC::default();
            src.GetDesc(&mut d);
            {
                let mut g = shared.lock().unwrap();
                let f = &mut g.0;
                if d.Width != f.tex_w || d.Height != f.tex_h {
                    f.tex = create_frame_tex(device, d.Width, d.Height)?;
                    f.tex_w = d.Width;
                    f.tex_h = d.Height;
                    f.gen += 1;
                }
                // El contenido puede ser mas chico que la superficie (o mas grande, un frame,
                // mientras se recrea el pool).
                let cw = (content.Width.max(2) as u32).min(d.Width);
                let ch = (content.Height.max(2) as u32).min(d.Height);
                let b = D3D11_BOX { left: 0, top: 0, front: 0, right: cw, bottom: ch, back: 1 };
                context.CopySubresourceRegion(&f.tex, 0, 0, 0, 0, &src, 0, Some(&b));
                f.w = cw & !1;
                f.h = ch & !1;
            }
            drop(frame);
            if content.Width > 0 && content.Height > 0 && pack_size(content) != pool_size.load(Ordering::Relaxed) {
                pool_size.store(pack_size(content), Ordering::Relaxed);
                pool.Recreate(d3d_device, fmt, 2, content)?;
            }
            Ok(())
        }))?;

        let closed = Arc::new(AtomicBool::new(false));
        {
            let closed = closed.clone();
            item.Closed(&TypedEventHandler::<GraphicsCaptureItem, IInspectable>::new(move |_, _| {
                if !closed.swap(true, Ordering::SeqCst) {
                    on_closed();
                }
                Ok(())
            }))?;
        }

        let session = pool.CreateCaptureSession(&item)?;
        // Ambas propiedades requieren Windows 10 2004+/11; si fallan, se ignora.
        let _ = session.SetIsBorderRequired(false);
        let _ = session.SetIsCursorCaptureEnabled(cursor);
        session.StartCapture()?;

        Ok(Capture { width, height, frame, pool, session, _item: item })
    }
}
