// - Embebe un manifest con Common Controls v6.
// - Embebe assets/clipper.ico como recurso de icono (id 1): lo usan Explorer, la barra de
//   tareas y la bandeja. El .res se arma a mano (formato simple) para no depender de rc.exe
//   ni de crates; link.exe acepta el .res como entrada.
use std::io::Write;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/clipper.ico");
    let target = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target != "msvc" {
        return;
    }
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!(
        "cargo:rustc-link-arg-bins=/MANIFESTDEPENDENCY:type='win32' name='Microsoft.Windows.Common-Controls' version='6.0.0.0' processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'"
    );

    let ico = std::fs::read("assets/clipper.ico").expect("falta assets/clipper.ico");
    let res = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("clipper.res");
    std::fs::write(&res, ico_to_res(&ico)).expect("escribir .res");
    println!("cargo:rustc-link-arg-bins={}", res.display());
}

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;

fn u16_at(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}

fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

/// Una entrada de un .res con tipo y nombre numericos (cabecera de 32 bytes).
fn resource(out: &mut Vec<u8>, kind: u16, id: u16, flags: u16, data: &[u8]) {
    let mut h = Vec::with_capacity(32);
    h.write_all(&(data.len() as u32).to_le_bytes()).unwrap(); // DataSize
    h.write_all(&32u32.to_le_bytes()).unwrap(); // HeaderSize
    h.write_all(&[0xff, 0xff]).unwrap();
    h.write_all(&kind.to_le_bytes()).unwrap(); // TYPE
    h.write_all(&[0xff, 0xff]).unwrap();
    h.write_all(&id.to_le_bytes()).unwrap(); // NAME
    h.write_all(&0u32.to_le_bytes()).unwrap(); // DataVersion
    h.write_all(&flags.to_le_bytes()).unwrap(); // MemoryFlags
    h.write_all(&0x0409u16.to_le_bytes()).unwrap(); // LanguageId (en-US, como rc.exe)
    h.write_all(&0u32.to_le_bytes()).unwrap(); // Version
    h.write_all(&0u32.to_le_bytes()).unwrap(); // Characteristics
    out.extend_from_slice(&h);
    out.extend_from_slice(data);
    while out.len() % 4 != 0 {
        out.push(0);
    }
}

fn ico_to_res(ico: &[u8]) -> Vec<u8> {
    assert!(u16_at(ico, 2) == 1, "assets/clipper.ico no es un .ico");
    let count = u16_at(ico, 4) as usize;
    let mut out = Vec::new();
    // Entrada vacia inicial obligatoria del formato .res de 32 bits.
    out.extend_from_slice(&[0, 0, 0, 0, 0x20, 0, 0, 0, 0xff, 0xff, 0, 0, 0xff, 0xff, 0, 0]);
    out.extend_from_slice(&[0u8; 16]);

    // GRPICONDIR: igual que ICONDIR pero cada entrada termina en el id del RT_ICON (14 bytes).
    let mut group = Vec::new();
    group.extend_from_slice(&[0, 0, 1, 0]);
    group.extend_from_slice(&(count as u16).to_le_bytes());
    for i in 0..count {
        let e = 6 + i * 16;
        let size = u32_at(ico, e + 8) as usize;
        let offset = u32_at(ico, e + 12) as usize;
        let id = (i + 1) as u16;
        resource(&mut out, RT_ICON, id, 0x1010, &ico[offset..offset + size]);
        group.extend_from_slice(&ico[e..e + 12]); // ancho, alto, colores, reservado, planos, bits, tamaño
        group.extend_from_slice(&id.to_le_bytes());
    }
    resource(&mut out, RT_GROUP_ICON, 1, 0x1030, &group);
    out
}
