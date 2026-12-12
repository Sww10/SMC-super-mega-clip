//! Theme palettes. A dark neon theme is generated from one tint + one accent so the ramp, the
//! contrast and the waveform colours stay consistent. No theme is hand-patched.

/// 8-bit RGB colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub fn parse(hex: &str) -> Option<Rgb> {
        let h = hex.strip_prefix('#')?;
        if h.len() != 6 {
            return None;
        }
        let p = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
        Some(Rgb(p(0)?, p(2)?, p(4)?))
    }

    pub fn hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.0, self.1, self.2)
    }

    /// Blend `self` toward `other` by `t` (0..=1).
    pub fn mix(self, other: Rgb, t: f64) -> Rgb {
        let m = |a: u8, b: u8| (a as f64 + (b as f64 - a as f64) * t).round().clamp(0.0, 255.0) as u8;
        Rgb(m(self.0, other.0), m(self.1, other.1), m(self.2, other.2))
    }

    /// WCAG relative luminance.
    pub fn luminance(self) -> f64 {
        let lin = |v: u8| {
            let v = v as f64 / 255.0;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * lin(self.0) + 0.7152 * lin(self.1) + 0.0722 * lin(self.2)
    }

    /// WCAG contrast ratio, 1..=21.
    pub fn contrast(self, other: Rgb) -> f64 {
        let (a, b) = (self.luminance(), other.luminance());
        let (hi, lo) = if a >= b { (a, b) } else { (b, a) };
        (hi + 0.05) / (lo + 0.05)
    }
}

/// HLS -> RGB (hue wraps, lightness/saturation clamp to 0..=1).
pub fn hls(h: f64, l: f64, s: f64) -> Rgb {
    let (h, l, s) = (h.rem_euclid(1.0), l.clamp(0.0, 1.0), s.clamp(0.0, 1.0));
    let to8 = |v: f64| (v * 255.0).round().clamp(0.0, 255.0) as u8;
    if s == 0.0 {
        return Rgb(to8(l), to8(l), to8(l));
    }
    let m2 = if l <= 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let m1 = 2.0 * l - m2;
    let v = |mut hue: f64| {
        hue = hue.rem_euclid(1.0);
        if hue < 1.0 / 6.0 {
            m1 + (m2 - m1) * hue * 6.0
        } else if hue < 0.5 {
            m2
        } else if hue < 2.0 / 3.0 {
            m1 + (m2 - m1) * (2.0 / 3.0 - hue) * 6.0
        } else {
            m1
        }
    };
    Rgb(to8(v(h + 1.0 / 3.0)), to8(v(h)), to8(v(h - 1.0 / 3.0)))
}

/// Every colour role the interface uses. The UI never uses a raw hex: it asks for a role.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Palette {
    pub id: &'static str,
    pub name: &'static str,
    pub bg_base: Rgb,
    pub bg_sidebar: Rgb,
    pub bg_surface: Rgb,
    pub bg_elevated: Rgb,
    pub bg_hover: Rgb,
    pub border: Rgb,
    pub accent: Rgb,
    pub accent_hover: Rgb,
    pub accent_secondary: Rgb,
    pub accent_soft: Rgb,
    pub accent_text: Rgb,
    pub text_primary: Rgb,
    pub text_secondary: Rgb,
    pub danger: Rgb,
    pub timeline_bg: Rgb,
    pub wave_played: Rgb,
    pub wave_unplayed: Rgb,
    pub wave_inactive: Rgb,
}

const WHITE: Rgb = Rgb(255, 255, 255);

/// Generate a dark neon theme from a night tint (`hue`, `sat`) and two accents.
pub fn neon(id: &'static str, name: &'static str, hue: f64, sat: f64, accent: Rgb, secondary: Rgb) -> Palette {
    let surface = hls(hue, 0.104, sat);
    let base = hls(hue, 0.060, sat);
    let text2 = hls(hue, 0.70, (sat * 0.8).min(0.30));
    let ink = hls(hue, 0.05, sat.min(0.6));
    // text on an accent fill: whichever of dark ink / white reads better
    let accent_text = if accent.contrast(ink) >= accent.contrast(WHITE) { ink } else { WHITE };
    let hover = hls(hue, 0.190, sat);
    Palette {
        id,
        name,
        bg_base: base,
        bg_sidebar: hls(hue, 0.082, sat),
        bg_surface: surface,
        bg_elevated: hls(hue, 0.145, sat),
        bg_hover: hover,
        border: hls(hue, 0.215, sat * 0.9),
        accent,
        accent_hover: accent.mix(WHITE, 0.18), // neon: hover gets brighter, never darker
        accent_secondary: secondary,
        accent_soft: surface.mix(accent, 0.24),
        accent_text,
        text_primary: hls(hue, 0.965, sat.min(0.45)),
        text_secondary: text2,
        danger: Rgb(0xFF, 0x4D, 0x6A),
        timeline_bg: hls(hue, 0.078, sat),
        wave_played: accent.mix(WHITE, 0.20),
        wave_unplayed: accent.mix(base, 0.55),
        wave_inactive: hover.mix(text2, 0.18),
    }
}

pub const DEFAULT_THEME: &str = "cyber_neon";

fn c(h: &str) -> Rgb {
    Rgb::parse(h).expect("valid built-in colour")
}

/// The five themes offered to users, in display order.
pub fn themes() -> Vec<Palette> {
    vec![
        neon("cyber_neon", "Cyber Neon", 0.645, 0.42, c("#19E6FF"), c("#FF2BD6")),
        neon("sakura_pink", "Neon Pink", 0.915, 0.40, c("#FF4FA3"), c("#22D3EE")),
        neon("ultraviolet", "Ultraviolet", 0.745, 0.42, c("#A06BFF"), c("#FF5CC8")),
        neon("matcha", "Matcha", 0.255, 0.20, c("#A8D672"), c("#F2C879")),
        neon("inferno", "Inferno", 0.035, 0.38, c("#FF8A3D"), c("#FF3D7F")),
    ]
}

/// Unknown ids fall back to the default theme.
pub fn by_id(id: &str) -> Palette {
    let all = themes();
    all.iter().find(|p| p.id == id).cloned().unwrap_or_else(|| all[0].clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_python_build() {
        // values produced by the Python implementation (ui/themes.py)
        let p = by_id("cyber_neon");
        assert_eq!(p.bg_base.hex(), "#090B16");
        assert_eq!(p.bg_surface.hex(), "#0F1226");
        assert_eq!(p.border.hex(), "#22274C");
        assert_eq!(p.accent_hover.hex(), "#42EBFF");
        assert_eq!(p.accent_soft.hex(), "#11455A");
        assert_eq!(p.accent_text.hex(), "#070912");
        assert_eq!(p.text_primary.hex(), "#F2F3FA");
        assert_eq!(p.text_secondary.hex(), "#9CA2C9");
        assert_eq!(p.wave_unplayed.hex(), "#106E7F");
        assert_eq!(by_id("matcha").bg_base.hex(), "#0F120C");
    }

    #[test]
    fn unknown_theme_falls_back() {
        assert_eq!(by_id("nope").id, DEFAULT_THEME);
    }

    #[test]
    fn every_theme_is_readable() {
        for p in themes() {
            assert!(p.text_primary.contrast(p.bg_surface) >= 7.0, "{} body text", p.id);
            assert!(p.text_secondary.contrast(p.bg_surface) >= 4.5, "{} muted text", p.id);
            assert!(p.accent_text.contrast(p.accent) >= 4.5, "{} text on accent", p.id);
            assert!(p.accent.contrast(p.bg_surface) >= 3.0, "{} accent on surface", p.id);
        }
    }

    #[test]
    fn hex_round_trip() {
        assert_eq!(Rgb::parse("#19E6FF").unwrap().hex(), "#19E6FF");
        assert!(Rgb::parse("19E6FF").is_none());
        assert!(Rgb::parse("#19E6F").is_none());
    }
}
