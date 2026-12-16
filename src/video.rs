//! Conversion BGRA -> NV12 (y escalado) en la GPU con el Video Processor de D3D11,
//! y encoding con el MFT de hardware (AMF en AMD) en modo asincrono.

use crate::buffer::{Packet, SharedRing};
use crate::capture::{Capture, Gpu};
use crate::config::{Codec, Config};
use crate::mf::*;
use crate::util::{now_hns, SendPtr};
use std::mem::ManuallyDrop;
use std::time::{Duration, Instant};
use windows::core::{Interface, Result, VARIANT};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Media::MediaFoundation::*;

const POOL: usize = 8;

struct Converter {
    vctx: ID3D11VideoContext,
    vp: ID3D11VideoProcessor,
    input: ID3D11VideoProcessorInputView,
    outputs: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
    next: usize,
}

impl Converter {
    fn new(gpu: &Gpu, cap: &Capture, out_w: u32, out_h: u32, fps: u32) -> Result<Self> {
        unsafe {
            let vdev: ID3D11VideoDevice = gpu.device.cast()?;
            let vctx: ID3D11VideoContext = gpu.context.cast()?;
            let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: DXGI_RATIONAL { Numerator: fps, Denominator: 1 },
                InputWidth: cap.width,
                InputHeight: cap.height,
                OutputFrameRate: DXGI_RATIONAL { Numerator: fps, Denominator: 1 },
                OutputWidth: out_w,
                OutputHeight: out_h,
                Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
            };
            let en = vdev.CreateVideoProcessorEnumerator(&desc)?;
            let vp = vdev.CreateVideoProcessor(&en, 0)?;

            let in_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                FourCC: 0,
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: 0 },
                },
            };
            let mut input = None;
            vdev.CreateVideoProcessorInputView(&cap.latest, &en, &in_desc, Some(&mut input))?;

            let tex_desc = D3D11_TEXTURE2D_DESC {
                Width: out_w,
                Height: out_h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_NV12,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let out_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
                },
            };
            let mut outputs = Vec::new();
            for _ in 0..POOL {
                let mut t = None;
                gpu.device.CreateTexture2D(&tex_desc, None, Some(&mut t))?;
                let t = t.unwrap();
                let mut v = None;
                vdev.CreateVideoProcessorOutputView(&t, &en, &out_desc, Some(&mut v))?;
                outputs.push((t, v.unwrap()));
            }

            // Espacios de color: entrada RGB full range, salida BT.709 rango limitado.
            if let Ok(vctx1) = vctx.cast::<ID3D11VideoContext1>() {
                vctx1.VideoProcessorSetStreamColorSpace1(&vp, 0, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709);
                vctx1.VideoProcessorSetOutputColorSpace1(&vp, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709);
            }
            vctx.VideoProcessorSetStreamAutoProcessingMode(&vp, 0, false);
            vctx.VideoProcessorSetStreamFrameFormat(&vp, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);

            Ok(Self { vctx, vp, input: input.unwrap(), outputs, next: 0 })
        }
    }

    /// Convierte el ultimo frame capturado a una textura NV12 del pool.
    fn convert(&mut self) -> Result<ID3D11Texture2D> {
        unsafe {
            let (tex, view) = &self.outputs[self.next];
            self.next = (self.next + 1) % self.outputs.len();
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(Some(self.input.clone())),
                ..Default::default()
            };
            let r = self.vctx.VideoProcessorBlt(&self.vp, view, 0, std::slice::from_ref(&stream));
            ManuallyDrop::drop(&mut stream.pInputSurface);
            r?;
            Ok(tex.clone())
        }
    }
}

pub struct VideoSetup {
    pub out_w: u32,
    pub out_h: u32,
    pub encoder_name: String,
}

fn set_u32_codec(api: &ICodecAPI, key: &windows::core::GUID, v: u32) {
    unsafe {
        let var = VARIANT::from(v);
        let _ = api.SetValue(key, &var);
    }
}

fn set_bool_codec(api: &ICodecAPI, key: &windows::core::GUID, v: bool) {
    unsafe {
        let var = VARIANT::from(v);
        let _ = api.SetValue(key, &var);
    }
}

fn create_encoder(cfg: &Config, gpu: &Gpu, w: u32, h: u32) -> Result<(IMFTransform, String)> {
    unsafe {
        let subtype = match cfg.codec {
            Codec::Hevc => MFVideoFormat_HEVC,
            Codec::H264 => MFVideoFormat_H264,
        };
        let out_info = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: subtype };
        let list = enum_mfts(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
            None,
            Some(out_info),
        )?;
        if list.is_empty() {
            crate::log!("no hay encoder de hardware para {:?}", cfg.codec);
            return Err(windows::core::Error::from_hresult(MF_E_TOPO_CODEC_NOT_FOUND));
        }
        for (_, vendor, name) in &list {
            crate::log!("encoder disponible: {name} ({vendor})");
        }
        // Preferimos AMD (VEN_1002); si no, el primero.
        let idx = list.iter().position(|(_, v, _)| v.contains("1002")).unwrap_or(0);
        let (activate, _, name) = &list[idx];
        let mft: IMFTransform = activate.ActivateObject()?;

        let attrs = mft.GetAttributes()?;
        attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;

        let (_, manager) = {
            let mut token = 0u32;
            let mut manager = None;
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.unwrap();
            manager.ResetDevice(&gpu.device, token)?;
            (token, manager)
        };
        mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;

        let fps = cfg.fps;
        let bitrate = cfg.bitrate_kbps * 1000;
        if let Ok(api) = mft.cast::<ICodecAPI>() {
            // VBR con pico 2x y buffer de 1 s: en escenas movidas el encoder puede gastar mas bits. Con CBR + baja latencia el buffer era de
            // ~1 frame: cada keyframe se comia los bits y el frame siguiente salia borroso
            // (parpadeo cada segundo) y con una franja donde se acababan los bits.
            set_u32_codec(&api, &CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_PeakConstrainedVBR.0 as u32);
            set_u32_codec(&api, &CODECAPI_AVEncCommonMeanBitRate, bitrate);
            set_u32_codec(&api, &CODECAPI_AVEncCommonMaxBitRate, bitrate.saturating_mul(2));
            set_u32_codec(&api, &CODECAPI_AVEncCommonBufferSize, bitrate);
            // Keyframe cada 2 s: el clip puede empezar hasta 2 s antes de lo pedido.
            set_u32_codec(&api, &CODECAPI_AVEncMPVGOPSize, fps * 2);
            set_u32_codec(&api, &CODECAPI_AVEncMPVDefaultBPictureCount, 0);
            set_bool_codec(&api, &CODECAPI_AVLowLatencyMode, false);
            // 0 = velocidad ... 100 = calidad (AMD: preset "quality" por sobre 66).
            set_u32_codec(&api, &CODECAPI_AVEncCommonQualityVsSpeed, 100);
        }

        let out = MFCreateMediaType()?;
        out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        out.SetGUID(&MF_MT_SUBTYPE, &subtype)?;
        out.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)?;
        out.SetUINT64(&MF_MT_FRAME_SIZE, pack(w, h))?;
        out.SetUINT64(&MF_MT_FRAME_RATE, pack(fps, 1))?;
        out.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
        out.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        let profile = match cfg.codec {
            Codec::Hevc => eAVEncH265VProfile_Main_420_8.0 as u32,
            Codec::H264 => eAVEncH264VProfile_High.0 as u32,
        };
        out.SetUINT32(&MF_MT_MPEG2_PROFILE, profile)?;
        let _ = out.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32);
        let _ = out.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32);
        let _ = out.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32);
        let _ = out.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32);
        mft.SetOutputType(0, &out, 0)?;

        let inp = MFCreateMediaType()?;
        inp.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        inp.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
        inp.SetUINT64(&MF_MT_FRAME_SIZE, pack(w, h))?;
        inp.SetUINT64(&MF_MT_FRAME_RATE, pack(fps, 1))?;
        inp.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
        inp.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        mft.SetInputType(0, &inp, 0)?;

        // El manager tiene que vivir mientras viva el encoder.
        std::mem::forget(manager);
        Ok((mft, name.clone()))
    }
}

/// Arranca el hilo de video. Devuelve cuando el encoder ya esta configurado.
pub fn start(cfg: &Config, gpu: Gpu, cap: Capture, ring: SharedRing) -> Result<VideoSetup> {
    // TamaÃƒÂ±o de salida: par (requisito de NV12) y escalado si se pidio.
    let (mut out_w, mut out_h) = (cap.width, cap.height);
    if cfg.output_height > 0 && cfg.output_height < cap.height {
        out_h = cfg.output_height;
        out_w = (cap.width as u64 * out_h as u64 / cap.height as u64) as u32;
    }
    out_w &= !1;
    out_h &= !1;

    let conv = Converter::new(&gpu, &cap, out_w, out_h, cfg.fps)?;
    let (mft, encoder_name) = create_encoder(cfg, &gpu, out_w, out_h)?;
    let cfg2 = cfg.clone();
    let state = SendPtr((conv, mft, cap, gpu));
    std::thread::Builder::new()
        .name("video".into())
        .spawn(move || {
            let state = state;
            let (conv, mft, cap, gpu) = state.0;
            if let Err(e) = run(&cfg2, conv, &mft, ring) {
                crate::log!("hilo de video termino con error: {e}");
            }
            drop((cap, gpu));
        })
        .expect("spawn video");
    Ok(VideoSetup { out_w, out_h, encoder_name })
}

fn run(cfg: &Config, mut conv: Converter, mft: &IMFTransform, ring: SharedRing) -> Result<()> {
    unsafe {
        windows::Win32::Media::timeBeginPeriod(1);
        mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0)?;
        mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
        let events: IMFMediaEventGenerator = mft.cast()?;

        let interval = Duration::from_nanos(1_000_000_000 / cfg.fps as u64);
        let frame_dur = 10_000_000 / cfg.fps as i64;
        let keep = cfg.buffer_seconds as i64 * 10_000_000 + 2 * 10_000_000;
        let mut next = Instant::now();
        let mut have_type = false;
        let mut frames: u64 = 0;
        let mut last_stats = Instant::now();

        loop {
            let ev = events.GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0))?;
            let kind = ev.GetType()?;
            if kind == METransformNeedInput.0 as u32 {
                // Ritmo constante: si no hubo frame nuevo se repite el ultimo.
                let now = Instant::now();
                if next > now {
                    std::thread::sleep(next - now);
                } else if now - next > interval * 4 {
                    next = now; // nos atrasamos (ej. PC suspendida): resincroniza
                }
                next += interval;
                let pts = now_hns();
                let tex = conv.convert()?;
                let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &tex, 0, false)?;
                if let Ok(b2) = buffer.cast::<IMF2DBuffer>() {
                    if let Ok(len) = b2.GetContiguousLength() {
                        let _ = buffer.SetCurrentLength(len);
                    }
                }
                let sample = MFCreateSample()?;
                sample.AddBuffer(&buffer)?;
                sample.SetSampleTime(pts)?;
                sample.SetSampleDuration(frame_dur)?;
                mft.ProcessInput(0, &sample, 0)?;
            } else if kind == METransformHaveOutput.0 as u32 {
                let mut out = [MFT_OUTPUT_DATA_BUFFER {
                    dwStreamID: 0,
                    pSample: ManuallyDrop::new(None),
                    dwStatus: 0,
                    pEvents: ManuallyDrop::new(None),
                }];
                let mut status = 0u32;
                let r = mft.ProcessOutput(0, &mut out, &mut status);
                let sample = ManuallyDrop::take(&mut out[0].pSample);
                drop(ManuallyDrop::take(&mut out[0].pEvents));
                match r {
                    Ok(()) => {}
                    Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                        let t = mft.GetOutputAvailableType(0, 0)?;
                        mft.SetOutputType(0, &t, 0)?;
                        have_type = false;
                        continue;
                    }
                    Err(e) => return Err(e),
                }
                let Some(sample) = sample else { continue };
                let data = sample_bytes(&sample)?;
                let keyframe = sample.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0;
                let pts = sample.GetSampleTime().unwrap_or_else(|_| now_hns());
                let duration = sample.GetSampleDuration().unwrap_or(frame_dur);
                let mut g = ring.lock().unwrap();
                if !have_type {
                    if let Ok(t) = mft.GetOutputCurrentType(0) {
                        g.video_type = blob_of(&t).ok();
                        have_type = g.video_type.is_some();
                    }
                }
                g.push_video(Packet { data: data.into(), pts, duration, keyframe }, keep);
                frames += 1;
                if last_stats.elapsed() > Duration::from_secs(60) {
                    crate::log!(
                        "stats: {} frames, buffer video {:.1} MB / audio {:.1} MB",
                        frames,
                        g.video_bytes as f64 / 1e6,
                        g.audio_bytes as f64 / 1e6
                    );
                    last_stats = Instant::now();
                }
            }
        }
    }
}
