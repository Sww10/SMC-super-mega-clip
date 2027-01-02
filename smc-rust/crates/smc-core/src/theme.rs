//! Theme palettes. Every theme is generated from a tint and two accents, so the ramp, the contrast and the
//! waveform colours stay consistent: `neon` and `night` are dark, `day` is light. No theme is hand-patched.

/// 8-bit RGB colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub fn parse(hex: &str) -> Option<Rgb> {
        let h = hex.strip_prefix('#')?;
        if !h.is_ascii() || h.len() != 6 {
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
    pub id: String,
    pub name: String,
    /// Who made it, if it is not one of ours.
    pub by: String,
    pub light: bool,
    /// Two to five colours that run into each other behind the pages; empty: only `bg_base`.
    pub backdrop: Vec<Rgb>,
    /// Which way they run, 0 to 359.
    pub angle: u16,
    /// The same for the sidebar; empty: only `bg_sidebar`.
    pub side: Vec<Rgb>,
    pub side_angle: u16,
    pub bg_base: Rgb,
    pub bg_sidebar: Rgb,
    pub bg_surface: Rgb,
    /// The cards of the clips.
    pub card: Rgb,
    pub bg_elevated: Rgb,
    pub button: Rgb,
    pub bg_hover: Rgb,
    pub border: Rgb,
    pub accent: Rgb,
    pub accent_hover: Rgb,
    pub accent_secondary: Rgb,
    pub accent_soft: Rgb,
    /// The words on `accent_soft`, like "Open" below a clip.
    pub soft_text: Rgb,
    pub accent_text: Rgb,
    pub text_primary: Rgb,
    pub text_secondary: Rgb,
    pub danger: Rgb,
    /// Something to look at, but not a fault: amber.
    pub warn: Rgb,
    pub good: Rgb,
    pub timeline_bg: Rgb,
    pub wave_played: Rgb,
    pub wave_unplayed: Rgb,
    pub wave_inactive: Rgb,
}

const WHITE: Rgb = Rgb(255, 255, 255);
const BLACK: Rgb = Rgb(0, 0, 0);

/// Generate a dark neon theme from a night tint (`hue`, `sat`) and two accents.
pub fn neon(id: &str, name: &str, hue: f64, sat: f64, accent: Rgb, secondary: Rgb) -> Palette {
    let surface = hls(hue, 0.104, sat);
    let base = hls(hue, 0.060, sat);
    let text2 = hls(hue, 0.70, (sat * 0.8).min(0.30));
    let ink = hls(hue, 0.05, sat.min(0.6));
    // text on an accent fill: whichever of dark ink / white reads better
    let accent_text = if accent.contrast(ink) >= accent.contrast(WHITE) { ink } else { WHITE };
    let hover = hls(hue, 0.190, sat);
    Palette {
        id: id.into(),
        name: name.into(),
        by: String::new(),
        light: false,
        backdrop: vec![],
        angle: 0,
        side: vec![],
        side_angle: 0,
        bg_base: base,
        bg_sidebar: hls(hue, 0.082, sat),
        bg_surface: surface,
        card: surface,
        bg_elevated: hls(hue, 0.145, sat),
        button: hls(hue, 0.145, sat),
        bg_hover: hover,
        border: hls(hue, 0.215, sat * 0.9),
        accent,
        accent_hover: accent.mix(WHITE, 0.18), // neon: hover gets brighter, never darker
        accent_secondary: secondary,
        accent_soft: surface.mix(accent, 0.24),
        soft_text: accent,
        accent_text,
        text_primary: hls(hue, 0.965, sat.min(0.45)),
        text_secondary: text2,
        danger: Rgb(0xFF, 0x4D, 0x6A),
        warn: Rgb(0xFB, 0xBF, 0x24),
        good: Rgb(0xA3, 0xE6, 0x35),
        timeline_bg: hls(hue, 0.078, sat),
        wave_played: accent.mix(WHITE, 0.20),
        wave_unplayed: accent.mix(base, 0.55),
        wave_inactive: hover.mix(text2, 0.18),
    }
}

/// A calm dark theme: everything grows out of one ground colour towards another.
fn night(id: &str, name: &str, ground: Rgb, toward: Rgb, accent: Rgb, secondary: Rgb) -> Palette {
    let at = |t: f64| ground.mix(toward, t);
    let surface = at(0.30);
    let text2 = surface.mix(WHITE, 0.64);
    let ink = ground.mix(BLACK, 0.4);
    Palette {
        bg_base: ground,
        bg_sidebar: at(0.14),
        bg_surface: surface,
        card: surface,
        bg_elevated: at(0.60),
        button: at(0.60),
        bg_hover: at(1.0),
        border: at(1.0).mix(WHITE, 0.06),
        accent_soft: surface.mix(accent, 0.24),
        accent_text: if accent.contrast(ink) >= accent.contrast(WHITE) { ink } else { WHITE },
        // White itself can not get brighter.
        accent_hover: if accent.luminance() > 0.8 { accent.mix(BLACK, 0.14) } else { accent.mix(WHITE, 0.18) },
        text_primary: WHITE.mix(ground, 0.04),
        text_secondary: text2,
        timeline_bg: at(0.12),
        wave_unplayed: accent.mix(ground, 0.60),
        wave_inactive: at(1.0).mix(text2, 0.18),
        ..neon(id, name, 0.0, 0.0, accent, secondary)
    }
}

/// A light theme: white cards on a ground that carries a breath of the tint.
fn day(id: &str, name: &str, tint: Rgb, accent: Rgb, secondary: Rgb) -> Palette {
    let at = |t: f64| WHITE.mix(tint, t);
    let ink = tint.mix(BLACK, 0.80);
    let (hover, text2) = (at(0.19), ink.mix(WHITE, 0.30));
    Palette {
        light: true,
        bg_base: at(0.045),
        bg_sidebar: at(0.07),
        bg_surface: WHITE.mix(tint, 0.012),
        card: WHITE.mix(tint, 0.012),
        bg_elevated: at(0.12),
        button: at(0.12),
        bg_hover: hover,
        border: at(0.24),
        accent_hover: accent.mix(BLACK, 0.16), // on white, hover gets deeper
        accent_soft: WHITE.mix(accent, 0.15),
        accent_text: if accent.contrast(WHITE) >= 4.5 { WHITE } else { ink },
        text_primary: ink,
        text_secondary: text2,
        danger: Rgb(0xC8, 0x1E, 0x3A),
        warn: Rgb(0xA1, 0x52, 0x00),
        good: Rgb(0x3B, 0x7A, 0x0F),
        timeline_bg: at(0.085),
        wave_played: accent,
        wave_unplayed: accent.mix(WHITE, 0.55),
        wave_inactive: hover.mix(text2, 0.18),
        ..neon(id, name, 0.0, 0.0, accent, secondary)
    }
}

pub const DEFAULT_THEME: &str = "cyber_neon";

fn c(h: &str) -> Rgb {
    Rgb::parse(h).expect("valid built-in colour")
}

/// The themes offered to users, in display order: neon, dark, light.
pub fn themes() -> Vec<Palette> {
    vec![
        neon("cyber_neon", "Cyber Neon", 0.645, 0.42, c("#19E6FF"), c("#FF2BD6")),
        neon("matcha", "Matcha", 0.255, 0.20, c("#A8D672"), c("#F2C879")),
        night("midnight", "Midnight", c("#000000"), c("#262626"), c("#FFFFFF"), c("#8E8E93")),
        day("polar_blue", "Polar Blue", c("#2447A0"), c("#17357E"), c("#0E7490")),
        day("silver_oud", "Silver Oud", c("#6A5F60"), c("#6E1F2C"), c("#8A5A34")),
    ]
}

/// Unknown ids fall back to the default theme.
pub fn by_id(id: &str) -> Palette {
    let all = themes();
    all.iter().find(|p| p.id == id).cloned().unwrap_or_else(|| all[0].clone())
}

/// Where somebody lands whose theme SMC no longer brings.
pub fn after(id: &str) -> &str {
    match id {
        "navy_slate" | "royal_forest" | "oud_ivory" => "midnight",
        "snow" | "blossom" | "lavender" => "polar_blue",
        "sage" => "silver_oud",
        _ => id,
    }
}

/// Every colour a person can choose, in the order of the code of a theme. New ones go to the end.
pub const ROLES: [&str; 22] = [
    "Page", "Sidebar", "Panels", "Clip cards", "Menus and fields", "Under the mouse", "Lines", "Buttons", "Main color",
    "Main color, hovered", "Text on the main color", "Chosen things", "Second color", "Text", "Quiet text", "Red: delete, recording",
    "Amber: warnings", "Green: all good", "Timeline", "Sound, played", "Sound, ahead", "Text on chosen things",
];
/// The same in the order people look for them.
pub const ROLE_ORDER: [usize; 22] = [0, 1, 2, 3, 4, 5, 6, 7, 13, 14, 8, 9, 10, 11, 21, 12, 15, 16, 17, 18, 19, 20];

/// Own themes and those of other people are told apart from ours by how their id begins.
pub const MINE: &str = "my-";
pub const SHARED: &str = "net-";
const CODE: &str = "SMC1";
const MOST_NAME: usize = 24;
pub const MOST_MIXED: usize = 5;

impl Palette {
    fn slot(&mut self, role: usize) -> Option<&mut Rgb> {
        Some(match role {
            0 => &mut self.bg_base,
            1 => &mut self.bg_sidebar,
            2 => &mut self.bg_surface,
            3 => &mut self.card,
            4 => &mut self.bg_elevated,
            5 => &mut self.bg_hover,
            6 => &mut self.border,
            7 => &mut self.button,
            8 => &mut self.accent,
            9 => &mut self.accent_hover,
            10 => &mut self.accent_text,
            11 => &mut self.accent_soft,
            12 => &mut self.accent_secondary,
            13 => &mut self.text_primary,
            14 => &mut self.text_secondary,
            15 => &mut self.danger,
            16 => &mut self.warn,
            17 => &mut self.good,
            18 => &mut self.timeline_bg,
            19 => &mut self.wave_played,
            20 => &mut self.wave_unplayed,
            21 => &mut self.soft_text,
            _ => return None,
        })
    }

    pub fn role(&self, role: usize) -> Rgb {
        self.clone().slot(role).map_or(BLACK, |c| *c)
    }

    pub fn set_role(&mut self, role: usize, to: Rgb) {
        if let Some(c) = self.slot(role) {
            *c = to;
        }
        self.settle();
    }

    /// The colours that run into each other in a role, and which way: the page and the sidebar have that.
    pub fn run(&mut self, role: usize) -> Option<(&mut Vec<Rgb>, &mut u16)> {
        match role {
            0 => Some((&mut self.backdrop, &mut self.angle)),
            1 => Some((&mut self.side, &mut self.side_angle)),
            _ => None,
        }
    }

    /// What follows from the other colours.
    pub fn settle(&mut self) {
        for v in [&mut self.backdrop, &mut self.side] {
            v.truncate(MOST_MIXED);
            if v.len() == 1 {
                v.clear();
            }
        }
        if !self.side.is_empty() {
            self.bg_sidebar = blend(&self.side);
        }
        if !self.backdrop.is_empty() {
            self.bg_base = blend(&self.backdrop);
        }
        self.light = self.bg_base.luminance() > 0.35;
        self.wave_inactive = self.bg_hover.mix(self.text_secondary, 0.18);
    }

    /// A whole theme out of its ground and its main colour.
    pub fn grown(ground: Rgb, accent: Rgb, second: Rgb) -> Palette {
        if ground.luminance() > 0.35 {
            let mut p = day("", "", ground, accent, second);
            // The ground itself, not only a breath of it.
            let ink = p.text_primary;
            p.bg_base = ground;
            p.bg_sidebar = ground.mix(ink, 0.03);
            p.bg_surface = ground.mix(WHITE, 0.6);
            p.card = p.bg_surface;
            p.bg_elevated = ground.mix(ink, 0.08);
            p.button = p.bg_elevated;
            p.bg_hover = ground.mix(ink, 0.14);
            p.border = ground.mix(ink, 0.18);
            p.timeline_bg = ground.mix(ink, 0.05);
            p.accent_soft = p.bg_surface.mix(accent, 0.15);
            p.soft_text = nearest(p.soft_text, &[p.accent_soft], 3.0);
            p.settle();
            return p;
        }
        let mut p = night("", "", ground, ground.mix(accent, 0.10).mix(WHITE, 0.15), accent, second);
        p.settle();
        p
    }

    /// Text nobody could read: which, and on what.
    pub fn faint(&self) -> Option<&'static str> {
        let all = [
            (self.text_primary, self.bg_surface, 4.5, "The text is hard to read on the panels"),
            (self.text_primary, self.bg_base, 4.5, "The text is hard to read on the page"),
            (self.text_primary, self.bg_sidebar, 4.5, "The text is hard to read on the sidebar"),
            (self.text_primary, self.card, 4.5, "The text is hard to read on the clip cards"),
            (self.text_primary, self.button, 4.0, "The text is hard to read on the buttons"),
            (self.text_secondary, self.bg_surface, 3.0, "The quiet text is hard to read"),
            (self.accent_text, self.accent, 3.0, "The text on the main color is hard to read"),
        ];
        let mix = self.backdrop.iter().chain(&self.side).find(|c| self.text_primary.contrast(**c) < 3.5);
        all.iter().find(|(a, b, least, _)| a.contrast(*b) < *least).map(|x| x.3).or(mix.map(|_| "The text is hard to read on one of the mixed colors"))
    }

    /// The nearest colours with which everything can be read.
    pub fn make_readable(&mut self) {
        let grounds = self.grounds();
        self.text_primary = nearest(self.text_primary, &grounds, 4.6);
        self.text_secondary = nearest(self.text_secondary, &grounds, 3.6);
        self.soft_text = nearest(self.soft_text, &[self.accent_soft], 3.5);
        if self.accent_text.contrast(self.accent) < 3.0 {
            self.accent_text = if self.accent.contrast(WHITE) >= self.accent.contrast(BLACK) { WHITE } else { BLACK };
        }
        self.settle();
    }

    /// Whatever text stands on.
    fn grounds(&self) -> Vec<Rgb> {
        let plain = [self.bg_surface, self.bg_base, self.bg_sidebar, self.card, self.button, self.bg_elevated];
        plain.iter().chain(&self.backdrop).chain(&self.side).copied().collect()
    }

    /// As it is put on screen: whatever somebody chose, no word ever has the colour of what it stands on.
    /// Colours that can be read stay exactly as they were chosen.
    pub fn legible(&self) -> Legible {
        let grounds = self.grounds();
        let on = |c: Rgb, least: f64| nearest(c, &grounds, least);
        let (text, quiet) = (on(self.text_primary, 3.2), on(self.text_secondary, 2.6));
        // Big chosen things carry ordinary text, so they come as close to the chosen colour as that allows.
        let fits = |c: &Rgb| text.contrast(*c) >= 4.5 && quiet.contrast(*c) >= 3.0;
        let panel = (0..=10).map(|i| self.accent_soft.mix(self.bg_surface, f64::from(i) / 10.0)).find(fits);
        let panel = panel.unwrap_or(self.bg_surface);
        Legible {
            text,
            quiet,
            accent: on(self.accent, 3.0),
            on_accent: nearest(self.accent_text, &[self.accent, self.accent_hover], 2.5),
            on_soft: nearest(self.soft_text, &[self.accent_soft], 2.6),
            on_second: nearest(self.text_primary, &[self.accent_secondary], 4.0),
            panel,
            on_panel: nearest(self.accent, &[panel], 3.0),
            danger: on(self.danger, 2.5),
            warn: on(self.warn, 2.5),
            good: on(self.good, 2.5),
        }
    }

    /// One line with everything in it, to keep it or to hand it on.
    pub fn code(&self) -> String {
        let list = |v: &[Rgb]| v.iter().map(|c| c.hex()[1..].to_string()).collect::<Vec<_>>().join("-");
        let all: Vec<Rgb> = (0..ROLES.len()).map(|i| self.role(i)).collect();
        let side = if self.side.is_empty() { String::new() } else { format!(";{};{}", self.side_angle, list(&self.side)) };
        format!("{CODE};{};{};{};{};{}{side}", clean(&self.name), clean(&self.by), list(&all), self.angle, list(&self.backdrop))
    }

    /// `id`: what it is called here. Colours a later version adds are simply left out.
    pub fn from_code(line: &str, id: &str) -> Option<Palette> {
        let part: Vec<&str> = line.trim().split(';').collect();
        let [CODE, name, by, colors, angle, backdrop, ref rest @ ..] = part[..] else { return None };
        let list = |t: &str| -> Option<Vec<Rgb>> { t.split('-').filter(|c| !c.is_empty()).map(|c| Rgb::parse(&format!("#{c}"))).collect() };
        let (colors, name) = (list(colors)?, clean(name));
        if colors.len() < 13 || name.is_empty() {
            return None;
        }
        let mut p = Palette::grown(colors[0], colors[8], colors[12]);
        (p.id, p.name, p.by) = (id.into(), name, clean(by));
        let had = colors.len();
        for (i, c) in colors.into_iter().enumerate() {
            if let Some(to) = p.slot(i) {
                *to = c;
            }
        }
        p.angle = angle.parse::<u16>().ok()? % 360;
        p.backdrop = list(backdrop)?;
        if let [angle, side, ..] = rest {
            p.side_angle = angle.parse::<u16>().ok()? % 360;
            p.side = list(side)?;
        }
        if had <= 21 {
            p.soft_text = nearest(p.accent, &[p.accent_soft], 3.5); // made before this could be chosen
        }
        p.settle();
        Some(p)
    }
}

/// Colours for text, see `Palette::legible`.
pub struct Legible {
    pub text: Rgb,
    pub quiet: Rgb,
    /// The main colour as text or a sign.
    pub accent: Rgb,
    pub on_accent: Rgb,
    pub on_soft: Rgb,
    pub on_second: Rgb,
    /// Chosen things with ordinary text in them.
    pub panel: Rgb,
    pub on_panel: Rgb,
    pub danger: Rgb,
    pub warn: Rgb,
    pub good: Rgb,
}

/// The colour closest to `ink` that can be read on all of `grounds`.
pub fn nearest(ink: Rgb, grounds: &[Rgb], least: f64) -> Rgb {
    let worst = |c: Rgb| grounds.iter().map(|g| c.contrast(*g)).fold(f64::MAX, f64::min);
    let way = if worst(WHITE) >= worst(BLACK) { WHITE } else { BLACK };
    (0..=20).map(|i| ink.mix(way, f64::from(i) / 20.0)).find(|c| worst(*c) >= least).unwrap_or(way)
}

/// A name without anything that could break the line, or the window.
pub fn clean(name: &str) -> String {
    let fine = |c: &char| !c.is_control() && !matches!(c, ';' | '`' | '\u{200E}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
    name.trim().chars().filter(fine).take(MOST_NAME).collect::<String>().trim().to_string()
}

/// The themes in a file, one on each line; everything else in it is for people.
pub fn shared(file: &str) -> Vec<Palette> {
    let mut all: Vec<Palette> = vec![];
    for line in file.lines().filter(|l| l.trim().starts_with(CODE)) {
        // After its colours, so that it stays the same one wherever it stands.
        let sum = line.trim().bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
        if let Some(p) = Palette::from_code(line, &format!("{SHARED}{sum:016x}")) {
            if !all.iter().any(|o| o.id == p.id) {
                all.push(p);
            }
        }
    }
    all
}

/// Several colours stirred together as light, so that blue and yellow do not turn to mud.
pub fn blend(list: &[Rgb]) -> Rgb {
    let lin = |v: u8| (f64::from(v) / 255.0).powf(2.2);
    let mean = |f: fn(&Rgb) -> u8| {
        let m = list.iter().map(|c| lin(f(c))).sum::<f64>() / list.len().max(1) as f64;
        (m.powf(1.0 / 2.2) * 255.0).round() as u8
    };
    Rgb(mean(|c| c.0), mean(|c| c.1), mean(|c| c.2))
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
        assert!(["sage", "snow", "oud_ivory"].iter().all(|id| by_id(after(id)).id == after(id)));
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
            assert!(p.accent.contrast(p.accent_soft) >= 3.0, "{} accent on its soft fill", p.id);
            for (what, ink) in [("danger", p.danger), ("warn", p.warn), ("good", p.good), ("muted", p.text_secondary)] {
                assert!(ink.contrast(p.bg_elevated) >= 4.0, "{} {what} {:.1}", p.id, ink.contrast(p.bg_elevated));
            }
            assert_eq!(p.light, p.bg_base.luminance() > 0.5, "{}", p.id);
        }
    }

    #[test]
    fn every_theme_has_its_own_name() {
        let all = themes();
        for (i, p) in all.iter().enumerate() {
            assert!(all[..i].iter().all(|q| q.id != p.id && q.name != p.name), "{}", p.id);
        }
    }

    #[test]
    fn own_themes_survive_their_code() {
        for t in themes() {
            let back = Palette::from_code(&t.code(), &t.id).unwrap();
            assert_eq!((back.accent, back.card, back.wave_unplayed, back.light), (t.accent, t.card, t.wave_unplayed, t.light), "{}", t.id);
        }
        let mut p = Palette::grown(c("#101820"), c("#FEE715"), c("#FF4FA3"));
        (p.name, p.by, p.angle) = ("ليل; الرياض\n".into(), "Sam".into(), 135);
        p.backdrop = vec![c("#101820"), c("#402060"), c("#203040")];
        p.set_role(3, c("#123456"));
        (p.side, p.side_angle) = (vec![c("#202020"), c("#402020")], 90);
        p.set_role(21, c("#FFFFFF"));
        let q = Palette::from_code(&p.code(), "my-1").unwrap();
        assert_eq!((&q.side, q.side_angle, q.soft_text, q.bg_sidebar), (&p.side, 90, WHITE, blend(&p.side)));
        assert_eq!((q.name.as_str(), q.by.as_str(), q.angle, q.backdrop.len(), q.card.hex().as_str()), ("ليل الرياض", "Sam", 135, 3, "#123456"));
        assert_eq!(q.bg_base, blend(&p.backdrop));
        assert!(["", "SMC1;a;b;zz;0;", "SMC1;;b;000000;0;", "hello"].iter().all(|t| Palette::from_code(t, "x").is_none()));
        let file = format!("Themes\n\n{}\r\n  {}\nSMC1;broken\n{}", p.code(), themes()[2].code(), p.code());
        assert_eq!(shared(&file).len(), 2);
    }

    #[test]
    fn grown_themes_are_readable_and_bad_ones_are_mended() {
        for (g, a) in [("#000000", "#FF0000"), ("#FFFFFF", "#2040FF"), ("#FFE4EC", "#C02060"), ("#102030", "#30D0A0"), ("#808080", "#FFFFFF")] {
            let p = Palette::grown(c(g), c(a), c(a));
            assert!(g == "#808080" || p.text_primary.contrast(p.bg_surface) > 6.0, "{g}");
            let mut bad = p.clone();
            bad.text_primary = bad.bg_surface;
            bad.accent_text = bad.accent;
            assert!(bad.faint().is_some());
            bad.make_readable();
            assert!(bad.text_primary.contrast(bad.bg_surface) >= 4.5, "{g} {:?}", bad.faint());
        }
    }

    #[test]
    fn no_word_disappears_in_its_button() {
        // A real one: its main colour could not be told from its chosen things.
        let line = "SMC1;super color;eng.osama;363030-2F2E2F-443C3A-2F2E2F-524944-645952-6D635C-473F3B-7B4B33-734D33-EAD4D6-B58B6B-405323-E1A890-BCB9B8-FF4D6A-FBBF24-546924-3C3534-F8B97B-836041;36;0F1219-3E3D3E-423331";
        let p = Palette::from_code(line, "x").unwrap();
        let l = p.legible();
        assert_eq!((l.text, l.quiet), (p.text_primary, p.text_secondary), "what can be read stays");
        assert!(l.on_soft.contrast(p.accent_soft) >= 2.6 && l.accent.contrast(p.bg_sidebar) >= 3.0 && l.good.contrast(p.bg_sidebar) >= 2.5);
        assert!(l.text.contrast(l.panel) >= 4.5 && l.quiet.contrast(l.panel) >= 3.0);
        for t in themes() {
            let l = t.legible();
            assert_eq!((l.text, l.accent, l.on_accent, l.on_soft), (t.text_primary, t.accent, t.accent_text, t.soft_text), "{}", t.id);
        }
    }

    #[test]
    fn hex_round_trip() {
        assert_eq!(Rgb::parse("#19E6FF").unwrap().hex(), "#19E6FF");
        assert!(Rgb::parse("19E6FF").is_none());
        assert!(Rgb::parse("#19E6F").is_none());
        // Multi-byte UTF-8 strings with byte length 6 must return None instead of panicking.
        assert!(Rgb::parse("#a😀b").is_none());
        assert!(Rgb::parse("#لون").is_none());
    }
}
