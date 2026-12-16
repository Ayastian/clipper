//! Helpers de Media Foundation compartidos por audio, video y el guardado.

use windows::core::{Result, GUID, PWSTR};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;

pub fn blob_of(t: &IMFMediaType) -> Result<Vec<u8>> {
    unsafe {
        let size = MFGetAttributesAsBlobSize(t)?;
        let mut buf = vec![0u8; size as usize];
        MFGetAttributesAsBlob(t, &mut buf)?;
        Ok(buf)
    }
}

pub fn type_from_blob(blob: &[u8]) -> Result<IMFMediaType> {
    unsafe {
        let t = MFCreateMediaType()?;
        MFInitAttributesFromBlob(&t, blob)?;
        Ok(t)
    }
}

pub fn pack(hi: u32, lo: u32) -> u64 {
    ((hi as u64) << 32) | lo as u64
}

/// Enumera MFTs y devuelve sus activadores, con el vendor id (ej. "VEN_1002" = AMD).
pub fn enum_mfts(category: GUID, flags: MFT_ENUM_FLAG, input: Option<MFT_REGISTER_TYPE_INFO>, output: Option<MFT_REGISTER_TYPE_INFO>) -> Result<Vec<(IMFActivate, String, String)>> {
    unsafe {
        let mut ptr: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count = 0u32;
        MFTEnumEx(
            category,
            flags,
            input.as_ref().map(|i| i as *const _),
            output.as_ref().map(|o| o as *const _),
            &mut ptr,
            &mut count,
        )?;
        let mut out = Vec::new();
        for i in 0..count as usize {
            if let Some(a) = std::ptr::read(ptr.add(i)) {
                let vendor = get_string(&a, &MFT_ENUM_HARDWARE_VENDOR_ID_Attribute).unwrap_or_default();
                let name = get_string(&a, &MFT_FRIENDLY_NAME_Attribute).unwrap_or_default();
                out.push((a, vendor, name));
            }
        }
        if !ptr.is_null() {
            CoTaskMemFree(Some(ptr as *const _));
        }
        Ok(out)
    }
}

pub fn get_string(a: &IMFActivate, key: &GUID) -> Option<String> {
    unsafe {
        let mut p = PWSTR::null();
        let mut len = 0u32;
        a.GetAllocatedString(key, &mut p, &mut len).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

/// Copia el contenido de una muestra MF a un Vec.
pub fn sample_bytes(sample: &IMFSample) -> Result<Vec<u8>> {
    unsafe {
        let buf = sample.ConvertToContiguousBuffer()?;
        let mut p = std::ptr::null_mut();
        let mut len = 0u32;
        buf.Lock(&mut p, None, Some(&mut len))?;
        let v = std::slice::from_raw_parts(p, len as usize).to_vec();
        buf.Unlock()?;
        Ok(v)
    }
}

pub fn sample_from_bytes(data: &[u8], pts: i64, dur: i64) -> Result<IMFSample> {
    unsafe {
        let buf = MFCreateMemoryBuffer(data.len().max(1) as u32)?;
        let mut p = std::ptr::null_mut();
        buf.Lock(&mut p, None, None)?;
        std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
        buf.Unlock()?;
        buf.SetCurrentLength(data.len() as u32)?;
        let s = MFCreateSample()?;
        s.AddBuffer(&buf)?;
        s.SetSampleTime(pts)?;
        s.SetSampleDuration(dur)?;
        Ok(s)
    }
}
