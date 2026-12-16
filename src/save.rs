//! Guarda un snapshot del buffer a MP4 sin recodificar (el Sink Writer de MF solo
//! empaqueta los paquetes ya comprimidos).

use crate::buffer::{Snapshot, SharedRing};
use crate::config::{Codec, Config};
use crate::mf::*;
use std::path::PathBuf;
use windows::core::{Result, HSTRING};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::SystemInformation::GetLocalTime;

pub fn save_clip(cfg: &Config, ring: &SharedRing) -> std::result::Result<PathBuf, String> {
    let window = cfg.buffer_seconds as i64 * 10_000_000;
    let snap = ring
        .lock()
        .unwrap()
        .snapshot(window)
        .ok_or_else(|| crate::i18n::tr("el buffer todavía está vacío", "the buffer is still empty").to_string())?;
    std::fs::create_dir_all(&cfg.output_dir).map_err(|e| format!("{} {}: {e}", crate::i18n::tr("no se pudo crear", "could not create"), cfg.output_dir.display()))?;
    let t = unsafe { GetLocalTime() };
    let name = format!(
        "Clip_{:04}-{:02}-{:02}_{:02}-{:02}-{:02}.mp4",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    );
    let path = cfg.output_dir.join(name);
    write_mp4(&path, &snap, cfg.codec).map_err(|e| format!("{e}"))?;
    Ok(path)
}

/// Extrae los NAL de parametros (VPS/SPS/PPS) de un keyframe en formato Annex B.
fn parameter_sets(data: &[u8], codec: Codec) -> Vec<u8> {
    let mut out = Vec::new();
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    for (k, &s) in starts.iter().enumerate() {
        let mut end = starts.get(k + 1).map(|&n| n - 3).unwrap_or(data.len());
        while end > s && data[end - 1] == 0 {
            end -= 1; // quita el cero extra de un start code de 4 bytes
        }
        if s >= data.len() {
            continue;
        }
        let is_param = match codec {
            Codec::Hevc => matches!((data[s] >> 1) & 0x3f, 32..=34),
            Codec::H264 => matches!(data[s] & 0x1f, 7 | 8),
            Codec::Av1 => false, // AV1 no usa Annex B; el sequence header lo pone el encoder
        };
        if is_param {
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(&data[s..end]);
        }
    }
    out
}

fn write_mp4(path: &PathBuf, snap: &Snapshot, codec: Codec) -> Result<()> {
    unsafe {
        let vtype = type_from_blob(&snap.video_type)?;
        if vtype.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER).is_err() {
            let ps = parameter_sets(&snap.video[0].data, codec);
            if !ps.is_empty() {
                vtype.SetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &ps)?;
            }
        }

        let attrs = {
            let mut a = None;
            MFCreateAttributes(&mut a, 2)?;
            a.unwrap()
        };
        attrs.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
        attrs.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;

        let writer = MFCreateSinkWriterFromURL(&HSTRING::from(path.as_os_str()), None, &attrs)?;
        let vi = writer.AddStream(&vtype)?;
        writer.SetInputMediaType(vi, &vtype, None)?;
        let ai = match (&snap.audio_type, snap.audio.is_empty()) {
            (Some(b), false) => {
                let at = type_from_blob(b)?;
                let i = writer.AddStream(&at)?;
                writer.SetInputMediaType(i, &at, None)?;
                Some(i)
            }
            _ => None,
        };
        writer.BeginWriting()?;

        let t0 = snap.video[0].pts;
        // Intercala audio y video por tiempo.
        let (mut v, mut a) = (0usize, 0usize);
        while v < snap.video.len() || (ai.is_some() && a < snap.audio.len()) {
            let take_video = match (snap.video.get(v), ai.and(snap.audio.get(a))) {
                (Some(pv), Some(pa)) => pv.pts <= pa.pts,
                (Some(_), None) => true,
                _ => false,
            };
            if take_video {
                let p = &snap.video[v];
                let s = sample_from_bytes(&p.data, p.pts - t0, p.duration)?;
                if p.keyframe {
                    s.SetUINT32(&MFSampleExtension_CleanPoint, 1)?;
                }
                writer.WriteSample(vi, &s)?;
                v += 1;
            } else {
                let p = &snap.audio[a];
                let s = sample_from_bytes(&p.data, p.pts - t0, p.duration)?;
                s.SetUINT32(&MFSampleExtension_CleanPoint, 1)?;
                writer.WriteSample(ai.unwrap(), &s)?;
                a += 1;
            }
        }
        writer.Finalize()?;
        Ok(())
    }
}
