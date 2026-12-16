//! Audio del sistema: WASAPI loopback -> PCM 16 bit 48 kHz estereo -> AAC (MFT de Windows).
//! Cuando no suena nada, Windows no entrega paquetes: rellenamos con silencio para que
//! la linea de tiempo del audio siga alineada con el video.

use crate::buffer::{Packet, SharedRing};
use crate::config::Config;
use crate::mf::*;
use crate::util::now_hns;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use windows::core::{Result, GUID};
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::KernelStreaming::WAVE_FORMAT_EXTENSIBLE;

const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::Media::Multimedia::WAVE_FORMAT_IEEE_FLOAT;
use windows::Win32::System::Com::*;

const RATE: u32 = 48_000;
const CH: u32 = 2;
const AAC_FRAME: usize = 1024; // muestras por canal en cada frame AAC

/// Hilo de audio en marcha; `stop` lo detiene y espera a que termine.
pub struct AudioHandle {
    stop: Arc<AtomicBool>,
    thread: std::thread::JoinHandle<()>,
}

impl AudioHandle {
    pub fn stop(self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.thread.join();
    }
}

pub fn start(cfg: &Config, ring: SharedRing) -> AudioHandle {
    let cfg = cfg.clone();
    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = stop.clone();
    let thread = std::thread::Builder::new()
        .name("audio".into())
        .spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            // Si el dispositivo de salida cambia o se desconecta, reintenta.
            while !stop2.load(Ordering::Relaxed) {
                if let Err(e) = run(&cfg, &ring, &stop2) {
                    crate::log!("audio: {e}; reintentando en 2 s");
                    for _ in 0..20 {
                        if stop2.load(Ordering::Relaxed) {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    }
                }
            }
        })
        .expect("spawn audio");
    AudioHandle { stop, thread }
}

struct Aac {
    mft: IMFTransform,
    out_size: u32,
    provides: bool,
}

fn create_aac(bitrate_kbps: u32) -> Result<(Aac, IMFMediaType)> {
    unsafe {
        let info = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Audio, guidSubtype: MFAudioFormat_AAC };
        let list = enum_mfts(MFT_CATEGORY_AUDIO_ENCODER, MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER, None, Some(info))?;
        let (act, _, _) = list.into_iter().next().ok_or_else(|| windows::core::Error::from_hresult(MF_E_TOPO_CODEC_NOT_FOUND))?;
        let mft: IMFTransform = act.ActivateObject()?;

        let inp = MFCreateMediaType()?;
        inp.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        inp.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
        inp.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        inp.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE)?;
        inp.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, CH)?;
        inp.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, CH * 2)?;
        inp.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, RATE * CH * 2)?;

        let out = MFCreateMediaType()?;
        out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        out.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)?;
        out.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        out.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE)?;
        out.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, CH)?;
        out.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bitrate_kbps * 1000 / 8)?;
        out.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)?;

        // El encoder AAC de Windows pide el tipo de entrada primero.
        if mft.SetInputType(0, &inp, 0).is_ok() {
            mft.SetOutputType(0, &out, 0)?;
        } else {
            mft.SetOutputType(0, &out, 0)?;
            mft.SetInputType(0, &inp, 0)?;
        }
        let si = mft.GetOutputStreamInfo(0)?;
        let provides = si.dwFlags & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0 as u32) != 0;
        mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
        let cur = mft.GetOutputCurrentType(0)?;
        Ok((Aac { mft, out_size: si.cbSize.max(8192), provides }, cur))
    }
}

impl Aac {
    fn encode(&self, pcm: &[i16], pts: i64, out: &mut Vec<Vec<u8>>) -> Result<()> {
        unsafe {
            let bytes = std::slice::from_raw_parts(pcm.as_ptr() as *const u8, pcm.len() * 2);
            let dur = (pcm.len() / CH as usize) as i64 * 10_000_000 / RATE as i64;
            let s = sample_from_bytes(bytes, pts, dur)?;
            self.mft.ProcessInput(0, &s, 0)?;
            loop {
                let sample = if self.provides {
                    None
                } else {
                    let buf = MFCreateMemoryBuffer(self.out_size)?;
                    let s = MFCreateSample()?;
                    s.AddBuffer(&buf)?;
                    Some(s)
                };
                let mut ob = [MFT_OUTPUT_DATA_BUFFER {
                    dwStreamID: 0,
                    pSample: std::mem::ManuallyDrop::new(sample),
                    dwStatus: 0,
                    pEvents: std::mem::ManuallyDrop::new(None),
                }];
                let mut status = 0;
                let r = self.mft.ProcessOutput(0, &mut ob, &mut status);
                let sample = std::mem::ManuallyDrop::take(&mut ob[0].pSample);
                drop(std::mem::ManuallyDrop::take(&mut ob[0].pEvents));
                match r {
                    Ok(()) => {
                        if let Some(s) = sample {
                            let v = sample_bytes(&s)?;
                            if !v.is_empty() {
                                out.push(v);
                            }
                        }
                    }
                    Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => break,
                    Err(e) => return Err(e),
                }
            }
            Ok(())
        }
    }
}

#[derive(Clone, Copy)]
enum SampleFmt {
    F32,
    I16,
    I32,
}

/// Remuestreo lineal simple a 48 kHz (solo se usa si el mezclador no esta en 48 kHz).
struct Resampler {
    step: f64,
    pos: f64,
    prev: [f32; 2],
}

impl Resampler {
    fn process(&mut self, input: &[[f32; 2]], out: &mut Vec<i16>) {
        for &cur in input {
            while self.pos <= 1.0 {
                let t = self.pos as f32;
                for c in 0..2 {
                    let v = self.prev[c] + (cur[c] - self.prev[c]) * t;
                    out.push((v.clamp(-1.0, 1.0) * 32767.0) as i16);
                }
                self.pos += self.step;
            }
            self.pos -= 1.0;
            self.prev = cur;
        }
    }
}

fn run(cfg: &Config, ring: &SharedRing, stop: &AtomicBool) -> Result<()> {
    unsafe {
        let (aac, aac_type) = create_aac(cfg.audio_bitrate_kbps)?;
        ring.lock().unwrap().audio_type = Some(blob_of(&aac_type)?);

        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let mix = client.GetMixFormat()?;
        let wf = *mix;
        let channels = wf.nChannels as usize;
        let in_rate = wf.nSamplesPerSec;
        let fmt = {
            let tag = wf.wFormatTag as u32;
            let sub: Option<GUID> = if tag == WAVE_FORMAT_EXTENSIBLE {
                Some(std::ptr::read_unaligned(std::ptr::addr_of!((*(mix as *const WAVEFORMATEXTENSIBLE)).SubFormat)))
            } else {
                None
            };
            let is_float = tag == WAVE_FORMAT_IEEE_FLOAT || sub == Some(KSDATAFORMAT_SUBTYPE_IEEE_FLOAT);
            match (is_float, wf.wBitsPerSample) {
                (true, 32) => SampleFmt::F32,
                (false, 16) => SampleFmt::I16,
                (false, 32) => SampleFmt::I32,
                _ => SampleFmt::F32,
            }
        };
        crate::log!("audio: mezclador {} Hz, {} canales, {} bits", in_rate, channels, { wf.wBitsPerSample });

        client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, 2_000_000, 0, mix, None)?;
        CoTaskMemFree(Some(mix as *const _));
        let capture: IAudioCaptureClient = client.GetService()?;
        client.Start()?;

        let keep = cfg.buffer_seconds as i64 * 10_000_000;
        let frame_hns = AAC_FRAME as i64 * 10_000_000 / RATE as i64;
        let origin = now_hns();
        let mut produced: u64 = 0; // muestras (por canal) a 48 kHz ya generadas
        let mut aac_frames: u64 = 0;
        let mut out_frames: u64 = 0;
        let mut pcm: Vec<i16> = Vec::with_capacity(RATE as usize);
        let mut stereo: Vec<[f32; 2]> = Vec::new();
        let mut rs = Resampler { step: in_rate as f64 / RATE as f64, pos: 0.0, prev: [0.0; 2] };
        let mut encoded = Vec::new();

        while !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(10));
            loop {
                let n = capture.GetNextPacketSize()?;
                if n == 0 {
                    break;
                }
                let mut data = std::ptr::null_mut();
                let mut frames = 0u32;
                let mut flags = 0u32;
                capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                stereo.clear();
                let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
                for i in 0..frames as usize {
                    if silent {
                        stereo.push([0.0, 0.0]);
                        continue;
                    }
                    let get = |c: usize| -> f32 {
                        let idx = i * channels + c.min(channels - 1);
                        match fmt {
                            SampleFmt::F32 => *(data as *const f32).add(idx),
                            SampleFmt::I16 => *(data as *const i16).add(idx) as f32 / 32768.0,
                            SampleFmt::I32 => *(data as *const i32).add(idx) as f32 / 2147483648.0,
                        }
                    };
                    stereo.push([get(0), get(1)]);
                }
                capture.ReleaseBuffer(frames)?;
                let before = pcm.len();
                if in_rate == RATE {
                    for s in &stereo {
                        pcm.push((s[0].clamp(-1.0, 1.0) * 32767.0) as i16);
                        pcm.push((s[1].clamp(-1.0, 1.0) * 32767.0) as i16);
                    }
                } else {
                    rs.process(&stereo, &mut pcm);
                }
                produced += ((pcm.len() - before) / 2) as u64;
            }

            // Relleno de silencio si el dispositivo no entrego nada (nadie reproduce audio).
            let expected = ((now_hns() - origin) as u64) * RATE as u64 / 10_000_000;
            let lag = RATE as u64 / 10; // tolera 100 ms de jitter
            if expected > produced + lag {
                let missing = expected - produced - lag / 2;
                pcm.extend(std::iter::repeat(0i16).take(missing as usize * 2));
                produced += missing;
            }

            // Codifica en bloques de 1024 muestras por canal.
            let block = AAC_FRAME * 2;
            let full = pcm.len() / block * block;
            if full == 0 {
                continue;
            }
            encoded.clear();
            for chunk in pcm[..full].chunks(block) {
                let pts = origin + (aac_frames as i64 * frame_hns);
                aac.encode(chunk, pts, &mut encoded)?;
                aac_frames += 1;
            }
            pcm.drain(..full);
            if !encoded.is_empty() {
                // El encoder tiene un retardo fijo; numeramos los frames de salida en orden.
                let mut g = ring.lock().unwrap();
                for v in encoded.drain(..) {
                    let pts = origin + out_frames as i64 * frame_hns;
                    out_frames += 1;
                    g.push_audio(Packet { data: v.into(), pts, duration: frame_hns, keyframe: true }, keep);
                }
            }
        }
        let _ = client.Stop();
        Ok(())
    }
}
