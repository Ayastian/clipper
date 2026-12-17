//! Audio: WASAPI loopback (sistema) y/o microfono -> mezcla estereo 48 kHz -> AAC (MFT de
//! Windows), una sola pista. La mezcla avanza al ritmo del reloj: cuando una entrada no
//! entrega nada (ej. no suena nada) aporta silencio, asi el audio sigue alineado con el video.

use crate::buffer::{Packet, SharedRing};
use crate::config::Config;
use crate::mf::*;
use crate::util::now_hns;
use std::sync::atomic::{AtomicBool, Ordering};
use nnnoiseless::DenoiseState;
use std::collections::VecDeque;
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
const FRAME: usize = DenoiseState::FRAME_SIZE;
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

/// Remuestreo lineal simple a 48 kHz (solo se usa si el dispositivo no esta en 48 kHz).
struct Resampler {
    step: f64,
    pos: f64,
    prev: [f32; 2],
}

impl Resampler {
    fn process(&mut self, input: &[[f32; 2]], out: &mut Vec<[f32; 2]>) {
        for &cur in input {
            while self.pos <= 1.0 {
                let t = self.pos as f32;
                out.push([
                    self.prev[0] + (cur[0] - self.prev[0]) * t,
                    self.prev[1] + (cur[1] - self.prev[1]) * t,
                ]);
                self.pos += self.step;
            }
            self.pos -= 1.0;
            self.prev = cur;
        }
    }
}

/// Supresion de ruido RNNoise (nnnoiseless): mono, 48 kHz, frames de 480 muestras (10 ms)
/// en escala de i16. Agrega ~10 ms de retardo, que entran en el margen de la mezcla.
struct Denoiser {
    state: Box<DenoiseState<'static>>,
    pending: Vec<f32>,
    out: Vec<f32>,
    first: bool,
}

impl Denoiser {
    fn new() -> Self {
        Self { state: DenoiseState::new(), pending: Vec::with_capacity(FRAME * 2), out: vec![0.0; FRAME], first: true }
    }

    fn process(&mut self, input: &[[f32; 2]], queue: &mut VecDeque<[f32; 2]>) {
        self.pending.extend(input.iter().map(|s| (s[0] + s[1]) * 0.5 * 32768.0));
        let mut used = 0;
        while self.pending.len() - used >= FRAME {
            self.state.process_frame(&mut self.out, &self.pending[used..used + FRAME]);
            used += FRAME;
            // El primer frame trae un fundido de entrada del modelo: va como silencio.
            let first = std::mem::replace(&mut self.first, false);
            queue.extend(self.out.iter().map(|&v| {
                let v = if first { 0.0 } else { v / 32768.0 };
                [v, v]
            }));
        }
        self.pending.drain(..used);
    }
}

/// Una entrada WASAPI (loopback del sistema o microfono) convertida a estereo f32 48 kHz.
struct Input {
    name: String,
    client: IAudioClient,
    capture: IAudioCaptureClient,
    fmt: SampleFmt,
    channels: usize,
    resampler: Option<Resampler>,
    queue: VecDeque<[f32; 2]>,
    gain: f32,
    scratch: Vec<[f32; 2]>,
    resampled: Vec<[f32; 2]>,
    denoiser: Option<Denoiser>,
    /// Event handle of a process loopback stream (closed on drop).
    event: Option<windows::Win32::Foundation::HANDLE>,
}

impl Input {
    unsafe fn open(enumerator: &IMMDeviceEnumerator, name: &'static str, flow: EDataFlow, gain: f32, denoise: bool) -> Result<Input> {
        let device = enumerator.GetDefaultAudioEndpoint(flow, eConsole)?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let mix = client.GetMixFormat()?;
        let wf = *mix;
        let channels = wf.nChannels.max(1) as usize;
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
        crate::log!(
            "audio {name}: {} Hz, {} canales, {} bits{}",
            in_rate,
            channels,
            { wf.wBitsPerSample },
            if denoise { ", supresion de ruido RNNoise" } else { "" }
        );
        let flags = if flow == eRender { AUDCLNT_STREAMFLAGS_LOOPBACK } else { 0 };
        let r = client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, mix, None);
        CoTaskMemFree(Some(mix as *const _));
        r?;
        let capture: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        let resampler = (in_rate != RATE).then(|| Resampler { step: in_rate as f64 / RATE as f64, pos: 0.0, prev: [0.0; 2] });
        Ok(Input {
            name: name.to_string(),
            client,
            capture,
            fmt,
            channels,
            resampler,
            queue: VecDeque::with_capacity(RATE as usize),
            gain,
            scratch: Vec::new(),
            resampled: Vec::new(),
            denoiser: denoise.then(Denoiser::new),
            event: None,
        })
    }

    /// Audio of one process tree (per-app mode). The process loopback has no mix format:
    /// Windows converts to the format we ask for, 48 kHz stereo float.
    unsafe fn open_app(pid: u32, exe: &str) -> Result<Input> {
        use windows::Win32::System::Threading::CreateEventW;
        let client = crate::app_audio::activate_process_loopback(pid)?;
        let wf = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_IEEE_FLOAT as u16,
            nChannels: CH as u16,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * CH * 4,
            nBlockAlign: (CH * 4) as u16,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        let flags = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM;
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, &wf, None)?;
        // This stream type must be event-driven. We still poll; the event just has to exist.
        let event = CreateEventW(None, false, false, None)?;
        let input = Input {
            name: format!("{exe} ({pid})"),
            capture: client.GetService()?,
            client,
            fmt: SampleFmt::F32,
            channels: CH as usize,
            resampler: None,
            queue: VecDeque::with_capacity(RATE as usize),
            gain: 1.0,
            scratch: Vec::new(),
            resampled: Vec::new(),
            denoiser: None,
            event: Some(event),
        };
        input.client.SetEventHandle(event)?;
        input.client.Start()?;
        Ok(input)
    }

    /// Lee todo lo que entrego el dispositivo y lo agrega a la cola (48 kHz estereo).
    unsafe fn drain(&mut self) -> Result<()> {
        loop {
            let n = self.capture.GetNextPacketSize()?;
            if n == 0 {
                return Ok(());
            }
            let mut data = std::ptr::null_mut();
            let mut frames = 0u32;
            let mut flags = 0u32;
            self.capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
            self.scratch.clear();
            let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
            let (fmt, channels, gain) = (self.fmt, self.channels, self.gain);
            for i in 0..frames as usize {
                if silent {
                    self.scratch.push([0.0, 0.0]);
                    continue;
                }
                // Un microfono mono se duplica a los dos canales.
                let get = |c: usize| -> f32 {
                    let idx = i * channels + c.min(channels - 1);
                    match fmt {
                        SampleFmt::F32 => *(data as *const f32).add(idx),
                        SampleFmt::I16 => *(data as *const i16).add(idx) as f32 / 32768.0,
                        SampleFmt::I32 => *(data as *const i32).add(idx) as f32 / 2147483648.0,
                    }
                };
                self.scratch.push([get(0) * gain, get(1) * gain]);
            }
            self.capture.ReleaseBuffer(frames)?;
            let samples = match self.resampler.as_mut() {
                Some(rs) => {
                    self.resampled.clear();
                    rs.process(&self.scratch, &mut self.resampled);
                    &self.resampled
                }
                None => &self.scratch,
            };
            match self.denoiser.as_mut() {
                Some(d) => d.process(samples, &mut self.queue),
                None => self.queue.extend(samples.iter().copied()),
            }
        }
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
            if let Some(e) = self.event.take() {
                let _ = windows::Win32::Foundation::CloseHandle(e);
            }
        }
    }
}

fn run(cfg: &Config, ring: &SharedRing, stop: &AtomicBool) -> Result<()> {
    unsafe {
        let (aac, aac_type) = create_aac(cfg.audio_bitrate_kbps)?;
        ring.lock().unwrap().audio_type = Some(blob_of(&aac_type)?);

        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let mut system = SystemAudio::default();
        if cfg.audio {
            system.sync(&enumerator, cfg)?;
        }
        let mut inputs: Vec<Input> = Vec::new();
        if cfg.microphone {
            match Input::open(&enumerator, "microfono", eCapture, cfg.mic_gain, cfg.mic_noise_suppression) {
                Ok(i) => inputs.push(i),
                // Sin microfono se sigue con el audio del sistema (si no hay nada, se reintenta).
                Err(e) if cfg.audio => crate::log!("audio: no se pudo abrir el microfono: {e}"),
                Err(e) => return Err(e),
            }
        }
        let mut ticks: u32 = 0;

        let keep = cfg.buffer_seconds as i64 * 10_000_000;
        let frame_hns = AAC_FRAME as i64 * 10_000_000 / RATE as i64;
        // La mezcla va 50 ms detras del reloj: margen para el jitter de los dispositivos.
        let delay = RATE as u64 / 20;
        let origin = now_hns();
        let mut produced: u64 = 0; // muestras (por canal) a 48 kHz ya mezcladas
        let mut aac_frames: u64 = 0;
        let mut out_frames: u64 = 0;
        let mut pcm: Vec<i16> = Vec::with_capacity(RATE as usize);
        let mut encoded = Vec::new();

        while !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(10));
            // Every second: follow the per-app choices and the apps that open or close.
            ticks += 1;
            if cfg.audio && ticks % 100 == 0 {
                system.sync(&enumerator, &crate::pipeline::current_config())?;
            }
            system.drain()?;
            for i in inputs.iter_mut() {
                i.drain()?;
            }

            // Mezcla al ritmo del reloj. Si una entrada no entrego nada (ej. loopback sin
            // sonido) aporta silencio; asi audio y video quedan alineados.
            let expected = ((now_hns() - origin) as u64) * RATE as u64 / 10_000_000;
            let target = expected.saturating_sub(delay);
            if target > produced {
                let n = (target - produced) as usize;
                for _ in 0..n {
                    let mut l = 0.0f32;
                    let mut r = 0.0f32;
                    for i in system.inputs_mut().chain(inputs.iter_mut()) {
                        if let Some([a, b]) = i.queue.pop_front() {
                            l += a;
                            r += b;
                        }
                    }
                    pcm.push((l.clamp(-1.0, 1.0) * 32767.0) as i16);
                    pcm.push((r.clamp(-1.0, 1.0) * 32767.0) as i16);
                }
                produced += n as u64;
            }
            // Deriva entre relojes: si una entrada acumula de mas, se descarta lo viejo.
            for i in system.inputs_mut().chain(inputs.iter_mut()) {
                let max = (delay * 4) as usize;
                if i.queue.len() > max {
                    let extra = i.queue.len() - delay as usize;
                    i.queue.drain(..extra);
                    crate::log!("audio {}: descartadas {} muestras por deriva", i.name, extra);
                }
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
        Ok(())
    }
}

/// The system audio: one loopback of the whole output or, when some app is left out, one
/// process loopback per recorded app.
#[derive(Default)]
struct SystemAudio {
    loopback: Option<Input>,
    /// (pid, stream) per recorded process tree.
    apps: Vec<(u32, Input)>,
    /// Pids that failed to open, so the log isn't flooded every second.
    failed: Vec<u32>,
}

impl SystemAudio {
    unsafe fn sync(&mut self, enumerator: &IMMDeviceEnumerator, cfg: &Config) -> Result<()> {
        if !cfg.per_app_audio() {
            if !self.apps.is_empty() {
                crate::log!("audio: every app is recorded, back to the full system loopback");
                self.apps.clear();
            }
            if self.loopback.is_none() {
                self.loopback = Some(Input::open(enumerator, "sistema", eRender, 1.0, false)?);
            }
            return Ok(());
        }
        if self.loopback.take().is_some() {
            crate::log!("audio: recording app by app");
        }
        let procs = crate::app_audio::session_processes();
        let wanted: Vec<u32> = procs.iter().filter(|p| cfg.app_recorded(&p.app_exe)).map(|p| p.pid).collect();
        let roots = crate::app_audio::tree_roots(&wanted, &crate::app_audio::parent_map());
        self.apps.retain(|(pid, i)| {
            let keep = roots.contains(pid);
            if !keep {
                crate::log!("audio: stopped {}", i.name);
            }
            keep
        });
        self.failed.retain(|pid| roots.contains(pid));
        for pid in roots {
            if self.apps.iter().any(|(p, _)| *p == pid) || self.failed.contains(&pid) {
                continue;
            }
            let exe = procs.iter().find(|p| p.pid == pid).map_or("?", |p| p.exe.as_str());
            match Input::open_app(pid, exe) {
                Ok(i) => {
                    crate::log!("audio: recording {}", i.name);
                    self.apps.push((pid, i));
                }
                Err(e) => {
                    crate::log!("audio: could not record {exe} ({pid}): {e}");
                    self.failed.push(pid);
                }
            }
        }
        Ok(())
    }

    unsafe fn drain(&mut self) -> Result<()> {
        if let Some(l) = self.loopback.as_mut() {
            l.drain()?;
        }
        // A per-app stream that fails (its process is gone) is just dropped.
        self.apps.retain_mut(|(_, i)| match i.drain() {
            Ok(()) => true,
            Err(e) => {
                crate::log!("audio: {} ended: {e}", i.name);
                false
            }
        });
        Ok(())
    }

    fn inputs_mut(&mut self) -> impl Iterator<Item = &mut Input> {
        self.loopback.iter_mut().chain(self.apps.iter_mut().map(|(_, i)| i))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs real audio sessions: `cargo test per_app_capture -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn per_app_capture() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let procs = crate::app_audio::session_processes();
            let pids: Vec<u32> = procs.iter().map(|p| p.pid).collect();
            let roots = crate::app_audio::tree_roots(&pids, &crate::app_audio::parent_map());
            let mut inputs = Vec::new();
            for p in &procs {
                let root = roots.contains(&p.pid);
                println!("{} {} app={} root={} name={:?}", p.pid, p.exe, p.app_exe, root, crate::app_audio::display_name(&p.app_path));
                if root {
                    match Input::open_app(p.pid, &p.exe) {
                        Ok(i) => inputs.push(i),
                        Err(e) => println!("  open failed: {e}"),
                    }
                }
            }
            let mut peak = vec![0.0f32; inputs.len()];
            let mut count = vec![0usize; inputs.len()];
            for _ in 0..300 {
                std::thread::sleep(Duration::from_millis(10));
                for (k, i) in inputs.iter_mut().enumerate() {
                    i.drain().unwrap();
                    count[k] += i.queue.len();
                    for [a, b] in i.queue.drain(..) {
                        peak[k] = peak[k].max(a.abs()).max(b.abs());
                    }
                }
            }
            for (k, i) in inputs.iter().enumerate() {
                println!("{}: {} samples in 3 s, peak {:.3}", i.name, count[k], peak[k]);
            }
        }
    }
}
