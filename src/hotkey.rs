//! Atajo global configurable: texto en la config ("Ctrl+Shift+F9") <-> modificadores + tecla
//! virtual para RegisterHotKey.

use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, MapVirtualKeyW, HOT_KEY_MODIFIERS, MAPVK_VK_TO_CHAR, MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN, VK_CONTROL, VK_LWIN, VK_MENU,
    VK_RWIN, VK_SHIFT,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hotkey {
    pub mods: HOT_KEY_MODIFIERS,
    pub vk: u32,
}

pub const DEFAULT: &str = "Alt+F10";

/// Nombres de las teclas que no son letras, numeros ni F1-F24.
const NAMES: &[(u32, &str)] = &[
    (0x20, "Space"),
    (0x21, "PageUp"),
    (0x22, "PageDown"),
    (0x23, "End"),
    (0x24, "Home"),
    (0x25, "Left"),
    (0x26, "Up"),
    (0x27, "Right"),
    (0x28, "Down"),
    (0x2C, "PrintScreen"),
    (0x2D, "Insert"),
    (0x2E, "Delete"),
    (0x13, "Pause"),
    (0x91, "ScrollLock"),
    (0x6A, "NumMultiply"),
    (0x6B, "NumAdd"),
    (0x6D, "NumSubtract"),
    (0x6E, "NumDecimal"),
    (0x6F, "NumDivide"),
];

fn key_name(vk: u32) -> String {
    match vk {
        0x70..=0x87 => format!("F{}", vk - 0x70 + 1),
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(vk).unwrap().to_string(),
        0x60..=0x69 => format!("Num{}", vk - 0x60),
        _ => match NAMES.iter().find(|n| n.0 == vk) {
            Some(n) => n.1.to_string(),
            // Teclas de puntuacion (dependen de la distribucion del teclado): se guardan en
            // hex y se muestran con su caracter.
            None => format!("0x{vk:02X}"),
        },
    }
}

fn key_from_name(s: &str) -> Option<u32> {
    let up = s.to_ascii_uppercase();
    if let Some(n) = up.strip_prefix('F').and_then(|n| n.parse::<u32>().ok()) {
        return (1..=24).contains(&n).then_some(0x70 + n - 1);
    }
    if up.len() == 1 {
        let c = up.as_bytes()[0];
        return (c.is_ascii_uppercase() || c.is_ascii_digit()).then_some(c as u32);
    }
    if let Some(n) = up.strip_prefix("NUM").and_then(|n| n.parse::<u32>().ok()) {
        return (n <= 9).then_some(0x60 + n);
    }
    if let Some(h) = up.strip_prefix("0X") {
        return u32::from_str_radix(h, 16).ok().filter(|v| *v > 0 && *v < 0xFF);
    }
    NAMES.iter().find(|n| n.1.eq_ignore_ascii_case(s)).map(|n| n.0)
}

impl Hotkey {
    pub fn parse(s: &str) -> Option<Hotkey> {
        let mut mods = HOT_KEY_MODIFIERS(0);
        let mut vk = None;
        for part in s.split('+').map(str::trim).filter(|p| !p.is_empty()) {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => mods |= MOD_CONTROL,
                "alt" => mods |= MOD_ALT,
                "shift" => mods |= MOD_SHIFT,
                "win" => mods |= MOD_WIN,
                _ => vk = Some(key_from_name(part)?),
            }
        }
        let h = Hotkey { mods, vk: vk? };
        h.is_valid().then_some(h)
    }

    /// Texto para la config ("Ctrl+Alt+F9").
    pub fn to_config(self) -> String {
        let mut parts: Vec<String> = Vec::new();
        for (m, n) in [(MOD_CONTROL, "Ctrl"), (MOD_ALT, "Alt"), (MOD_SHIFT, "Shift"), (MOD_WIN, "Win")] {
            if self.mods.0 & m.0 != 0 {
                parts.push(n.to_string());
            }
        }
        parts.push(key_name(self.vk));
        parts.join("+")
    }

    /// Texto para mostrar ("Ctrl + Alt + F9"; la puntuacion con su caracter).
    pub fn display(self) -> String {
        let s = self.to_config();
        let key = key_name(self.vk);
        let shown = if key.starts_with("0x") {
            let c = unsafe { MapVirtualKeyW(self.vk, MAPVK_VK_TO_CHAR) } & 0xffff;
            char::from_u32(c).filter(|c| !c.is_control()).map_or(key.clone(), |c| c.to_string())
        } else {
            key.clone()
        };
        s[..s.len() - key.len()].replace('+', " + ") + &shown
    }

    /// Sin Ctrl/Alt/Win solo se aceptan F1-F24, Pause y ScrollLock: una letra sola dejaria
    /// de poder escribirse en el resto de las apps.
    pub fn is_valid(self) -> bool {
        let strong = self.mods.0 & (MOD_CONTROL.0 | MOD_ALT.0 | MOD_WIN.0) != 0;
        let standalone = matches!(self.vk, 0x70..=0x87 | 0x13 | 0x91);
        !is_modifier(self.vk) && (strong || standalone)
    }

    /// Combinacion de una tecla presionada con los modificadores que estan apretados ahora.
    pub fn from_keydown(vk: u32) -> Hotkey {
        let down = |k: u16| unsafe { GetKeyState(k as i32) } < 0;
        let mut mods = HOT_KEY_MODIFIERS(0);
        if down(VK_CONTROL.0) {
            mods |= MOD_CONTROL;
        }
        if down(VK_MENU.0) {
            mods |= MOD_ALT;
        }
        if down(VK_SHIFT.0) {
            mods |= MOD_SHIFT;
        }
        if down(VK_LWIN.0) || down(VK_RWIN.0) {
            mods |= MOD_WIN;
        }
        Hotkey { mods, vk }
    }
}

pub fn is_modifier(vk: u32) -> bool {
    matches!(vk, 0x10 | 0x11 | 0x12 | 0x5B | 0x5C | 0xA0..=0xA5)
}

/// Texto del atajo de la config para mostrar (o el original si no se entiende).
pub fn display_str(s: &str) -> String {
    Hotkey::parse(s).map_or(s.to_string(), |h| h.display())
}
