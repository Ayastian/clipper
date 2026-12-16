//! Captura de monitor con Windows.Graphics.Capture. El frame se queda en la GPU:
//! cada frame nuevo se copia (CopyResource) a una textura "ultimo frame" que el
//! hilo de video lee a ritmo constante.

use crate::util::SendPtr;
use windows::core::{Interface, Result, IInspectable};
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::{BOOL, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, MonitorFromPoint, HDC, HMONITOR, MONITOR_DEFAULTTOPRIMARY};
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;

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

pub fn pick_monitor(index: u32) -> HMONITOR {
    unsafe {
        if index == 0 {
            return MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        }
        unsafe extern "system" fn cb(m: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
            let v = &mut *(data.0 as *mut Vec<HMONITOR>);
            v.push(m);
            true.into()
        }
        let mut list: Vec<HMONITOR> = Vec::new();
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut list as *mut _ as isize));
        list.get(index as usize - 1)
            .copied()
            .unwrap_or_else(|| MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY))
    }
}

pub struct Capture {
    pub width: u32,
    pub height: u32,
    /// Textura BGRA con el ultimo frame recibido.
    pub latest: ID3D11Texture2D,
    _pool: Direct3D11CaptureFramePool,
    _session: GraphicsCaptureSession,
}

pub fn start_monitor_capture(gpu: &Gpu, monitor: HMONITOR, cursor: bool) -> Result<Capture> {
    unsafe {
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        let item: GraphicsCaptureItem = interop.CreateForMonitor(monitor)?;
        let size = item.Size()?;
        let (width, height) = (size.Width as u32, size.Height as u32);

        let dxgi: IDXGIDevice = gpu.device.cast()?;
        let inspectable: IInspectable = CreateDirect3D11DeviceFromDXGIDevice(&dxgi)?;
        let d3d_device: IDirect3DDevice = inspectable.cast()?;

        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut latest = None;
        gpu.device.CreateTexture2D(&desc, None, Some(&mut latest))?;
        let latest = latest.unwrap();

        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &d3d_device,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            2,
            size,
        )?;

        let ctx = SendPtr((gpu.context.clone(), latest.clone()));
        pool.FrameArrived(&TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(
            move |pool, _| {
                let Some(pool) = pool.as_ref() else { return Ok(()) };
                let frame = pool.TryGetNextFrame()?;
                let surface = frame.Surface()?;
                let access: IDirect3DDxgiInterfaceAccess = surface.cast()?;
                let tex: ID3D11Texture2D = access.GetInterface()?;
                let mut d = D3D11_TEXTURE2D_DESC::default();
                tex.GetDesc(&mut d);
                let (context, latest) = &ctx.0;
                if d.Width == width && d.Height == height {
                    context.CopyResource(latest, &tex);
                } else {
                    // Cambio de resolucion: copia la region que entra.
                    let b = D3D11_BOX {
                        left: 0,
                        top: 0,
                        front: 0,
                        right: d.Width.min(width),
                        bottom: d.Height.min(height),
                        back: 1,
                    };
                    context.CopySubresourceRegion(latest, 0, 0, 0, 0, &tex, 0, Some(&b));
                }
                Ok(())
            },
        ))?;

        let session = pool.CreateCaptureSession(&item)?;
        // Ambas propiedades requieren Windows 10 2004+/11; si fallan, se ignora.
        let _ = session.SetIsBorderRequired(false);
        let _ = session.SetIsCursorCaptureEnabled(cursor);
        session.StartCapture()?;

        Ok(Capture { width, height, latest, _pool: pool, _session: session })
    }
}
