//! Hotkeys: keyboard keys AND mouse buttons (middle, side 1, side 2), with optional modifiers.
//! Strings look like `alt+r`, `ctrl+shift+f10`, `mouse4`, `alt+mouse5`.

use std::fmt;

pub const ALT: u8 = 1;
pub const CTRL: u8 = 2;
pub const SHIFT: u8 = 4;
pub const WIN: u8 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// Windows virtual-key code of a keyboard key.
    Vk(u16),
    /// Middle button (VK 0x04).
    Mouse3,
    /// Side "back" button (VK 0x05).
    Mouse4,
    /// Side "forward" button (VK 0x06).
    Mouse5,
}

impl Key {
    pub fn is_mouse(self) -> bool {
        !matches!(self, Key::Vk(_))
    }

    /// Windows virtual-key code (mouse buttons have one too, readable with GetAsyncKeyState,
    /// but they cannot be registered with RegisterHotKey -> they must be polled).
    pub fn vk(self) -> u16 {
        match self {
            Key::Vk(v) => v,
            Key::Mouse3 => 0x04,
            Key::Mouse4 => 0x05,
            Key::Mouse5 => 0x06,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hotkey {
    pub mods: u8,
    pub key: Key,
}

const SPECIAL: &[(&str, u16)] = &[
    ("backspace", 0x08), ("tab", 0x09), ("enter", 0x0D), ("return", 0x0D), ("pause", 0x13),
    ("capslock", 0x14), ("esc", 0x1B), ("escape", 0x1B), ("space", 0x20), ("page up", 0x21),
    ("page down", 0x22), ("end", 0x23), ("home", 0x24), ("left", 0x25), ("up", 0x26),
    ("right", 0x27), ("down", 0x28), ("printscreen", 0x2C), ("insert", 0x2D), ("delete", 0x2E),
    ("scrolllock", 0x91), (";", 0xBA), ("=", 0xBB), (",", 0xBC), ("-", 0xBD), (".", 0xBE),
    ("/", 0xBF), ("`", 0xC0), ("[", 0xDB), ("\\", 0xDC), ("]", 0xDD), ("'", 0xDE),
    ("num*", 0x6A), ("num+", 0x6B), ("num-", 0x6D), ("num.", 0x6E), ("num/", 0x6F),
];

fn key_from_name(p: &str) -> Option<Key> {
    match p {
        "mouse3" | "middle" => return Some(Key::Mouse3),
        "mouse4" => return Some(Key::Mouse4),
        "mouse5" => return Some(Key::Mouse5),
        _ => {}
    }
    if let Some((_, vk)) = SPECIAL.iter().find(|(n, _)| *n == p) {
        return Some(Key::Vk(*vk));
    }
    if p.len() == 1 {
        let c = p.chars().next()?;
        if c.is_ascii_alphanumeric() {
            return Some(Key::Vk(c.to_ascii_uppercase() as u16));
        }
    }
    if let Some(n) = p.strip_prefix('f').and_then(|n| n.parse::<u16>().ok()) {
        if (1..=24).contains(&n) {
            return Some(Key::Vk(0x6F + n));
        }
    }
    if let Some(n) = p.strip_prefix("num").and_then(|n| n.parse::<u16>().ok()) {
        if n <= 9 {
            return Some(Key::Vk(0x60 + n));
        }
    }
    None
}

impl Hotkey {
    /// `None` for empty, unknown or modifier-only strings.
    pub fn parse(s: &str) -> Option<Hotkey> {
        let mut mods = 0u8;
        let mut key = None;
        for part in s.split('+').map(|p| p.trim().to_lowercase()).filter(|p| !p.is_empty()) {
            match part.as_str() {
                "alt" | "menu" => mods |= ALT,
                "ctrl" | "control" => mods |= CTRL,
                "shift" => mods |= SHIFT,
                "win" | "windows" | "super" => mods |= WIN,
                other => key = Some(key_from_name(other)?),
            }
        }
        key.map(|key| Hotkey { mods, key })
    }

    /// The text kept in `settings.json` ("ctrl+alt+r"); `parse` reads it back. `None` for a key
    /// that has no name there.
    pub fn to_setting(&self) -> Option<String> {
        let key = match self.key {
            Key::Mouse3 => "mouse3".to_string(),
            Key::Mouse4 => "mouse4".to_string(),
            Key::Mouse5 => "mouse5".to_string(),
            Key::Vk(v @ (0x30..=0x39 | 0x41..=0x5A)) => (v as u8 as char).to_ascii_lowercase().to_string(),
            Key::Vk(v @ 0x60..=0x69) => format!("num{}", v - 0x60),
            Key::Vk(v @ 0x70..=0x87) => format!("f{}", v - 0x6F),
            Key::Vk(v) => SPECIAL.iter().find(|(_, c)| *c == v)?.0.to_string(),
        };
        // "num+" can not be read back, because "+" separates the parts
        let text = [(CTRL, "ctrl+"), (ALT, "alt+"), (SHIFT, "shift+"), (WIN, "win+")]
            .iter()
            .filter(|(bit, _)| self.mods & bit != 0)
            .map(|(_, name)| *name)
            .collect::<String>()
            + &key;
        (Hotkey::parse(&text) == Some(*self)).then_some(text)
    }

    /// True when this combination can use the OS RegisterHotKey fast path.
    pub fn is_registrable(&self) -> bool {
        !self.key.is_mouse()
    }
}

impl fmt::Display for Hotkey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (bit, name) in [(CTRL, "CTRL"), (ALT, "ALT"), (SHIFT, "SHIFT"), (WIN, "WIN")] {
            if self.mods & bit != 0 {
                write!(f, "{name} + ")?;
            }
        }
        match self.key {
            Key::Mouse3 => write!(f, "MIDDLE BUTTON"),
            Key::Mouse4 => write!(f, "SIDE BUTTON 1"),
            Key::Mouse5 => write!(f, "SIDE BUTTON 2"),
            Key::Vk(v) if (0x30..=0x5A).contains(&v) => write!(f, "{}", (v as u8 as char).to_ascii_uppercase()),
            Key::Vk(v) if (0x60..=0x69).contains(&v) => write!(f, "NUM {}", v - 0x60),
            Key::Vk(v) if (0x70..=0x87).contains(&v) => write!(f, "F{}", v - 0x6F),
            Key::Vk(v) => match SPECIAL.iter().find(|(_, c)| *c == v) {
                Some(("printscreen", _)) => write!(f, "PRINT SCREEN"),
                Some((n, _)) => write!(f, "{}", n.to_uppercase()),
                None => write!(f, "KEY {v:#04X}"),
            },
        }
    }
}

/// Which named action already owns this combination? (`taken` = (action name, hotkey string)).
pub fn find_clash<'a>(taken: &[(&'a str, &str)], candidate: &str) -> Option<&'a str> {
    let want = Hotkey::parse(candidate)?;
    taken.iter().find(|(_, hk)| Hotkey::parse(hk) == Some(want)).map(|(name, _)| *name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_keyboard_and_mouse() {
        assert_eq!(Hotkey::parse("alt+r"), Some(Hotkey { mods: ALT, key: Key::Vk(b'R' as u16) }));
        assert_eq!(Hotkey::parse("Ctrl+Shift+F10"), Some(Hotkey { mods: CTRL | SHIFT, key: Key::Vk(0x79) }));
        assert_eq!(Hotkey::parse("mouse4").unwrap().key, Key::Mouse4);
        assert_eq!(Hotkey::parse("alt+mouse5").unwrap(), Hotkey { mods: ALT, key: Key::Mouse5 });
        assert_eq!(Hotkey::parse("num5").unwrap().key, Key::Vk(0x65));
    }

    #[test]
    fn rejects_junk() {
        assert!(Hotkey::parse("").is_none());
        assert!(Hotkey::parse("alt+").is_none()); // modifier only
        assert!(Hotkey::parse("alt+banana").is_none());
        assert!(Hotkey::parse("f25").is_none());
    }

    #[test]
    fn mouse_keys_are_polled_not_registered() {
        assert!(Hotkey::parse("alt+r").unwrap().is_registrable());
        assert!(!Hotkey::parse("mouse4").unwrap().is_registrable());
        assert_eq!(Key::Mouse4.vk(), 0x05);
    }

    #[test]
    fn display_is_human() {
        assert_eq!(Hotkey::parse("alt+r").unwrap().to_string(), "ALT + R");
        assert_eq!(Hotkey::parse("ctrl+mouse4").unwrap().to_string(), "CTRL + SIDE BUTTON 1");
        assert_eq!(Hotkey::parse("f9").unwrap().to_string(), "F9");
    }

    #[test]
    fn setting_text_round_trips() {
        for t in ["alt+r", "ctrl+shift+f10", "mouse4", "alt+mouse5", "num5", "ctrl+alt+page up", "win+;", "0"] {
            assert_eq!(Hotkey::parse(t).unwrap().to_setting().as_deref(), Some(t));
        }
        assert_eq!(Hotkey { mods: 0, key: Key::Vk(0xAD) }.to_setting(), None); // volume mute
        assert_eq!(Hotkey { mods: 0, key: Key::Vk(0x6B) }.to_setting(), None); // num+
        assert_eq!(Hotkey::parse("num5").unwrap().to_string(), "NUM 5");
    }

    #[test]
    fn clash_detection_ignores_case_and_order() {
        let taken = [("recording", "alt+r"), ("replay", "ctrl+alt+s")];
        assert_eq!(find_clash(&taken, "ALT+R"), Some("recording"));
        assert_eq!(find_clash(&taken, "alt+ctrl+s"), Some("replay"));
        assert_eq!(find_clash(&taken, "alt+x"), None);
    }
}
