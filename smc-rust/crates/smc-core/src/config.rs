//! Settings model and quality presets (storage format comes later, in the app crate).

use crate::replay::{self, Slot};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoder {
    /// H.264 on an NVIDIA card: plays everywhere.
    Nvenc,
    /// The newer ones, also on the card: smaller files, but not every player knows them.
    Hevc,
    Av1,
    /// H.264 on the processor.
    X264,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QualityPreset {
    pub key: &'static str,
    pub label: &'static str,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub encoder: Encoder,
    pub cqp: u32,
    pub bitrate_kbps: u32,
    /// Of each of the four sound tracks.
    pub audio_kbps: u32,
    pub mkv: bool,
}

impl QualityPreset {
    /// Approximate disk use: the video and the four audio tracks, ~0.7 Mbps at 192 kbps each.
    pub fn mb_per_minute(&self) -> f64 {
        (self.bitrate_kbps as f64 + 700.0 * self.audio_kbps as f64 / 192.0) * 60.0 / 8.0 / 1000.0
    }
}

pub const PRESETS: [QualityPreset; 4] = [
    QualityPreset { key: "low", label: "Light", width: 1280, height: 720, fps: 30, encoder: Encoder::X264, cqp: 25, bitrate_kbps: 4500, audio_kbps: 192, mkv: false },
    QualityPreset { key: "balanced", label: "Balanced", width: 1920, height: 1080, fps: 60, encoder: Encoder::Nvenc, cqp: 22, bitrate_kbps: 10000, audio_kbps: 192, mkv: false },
    QualityPreset { key: "high", label: "Sharp", width: 1920, height: 1080, fps: 60, encoder: Encoder::Nvenc, cqp: 19, bitrate_kbps: 18000, audio_kbps: 192, mkv: false },
    QualityPreset { key: "ultra", label: "Ultra", width: 2560, height: 1440, fps: 60, encoder: Encoder::Nvenc, cqp: 17, bitrate_kbps: 30000, audio_kbps: 192, mkv: false },
];

pub fn preset(key: &str) -> &'static QualityPreset {
    PRESETS.iter().find(|p| p.key == key).unwrap_or(&PRESETS[1])
}

/// `Config::quality` when the user chose the numbers.
pub const CUSTOM: &str = "custom";
pub const HEIGHTS: [u32; 4] = [720, 1080, 1440, 2160];
pub const FPS: [u32; 3] = [30, 60, 120];
pub const AUDIO_KBPS: [u32; 5] = [128, 160, 192, 256, 320];

/// The user's own quality ("More options").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Custom {
    pub height: u32,
    pub fps: u32,
    pub encoder: Encoder,
    pub bitrate_kbps: u32,
    pub audio_kbps: u32,
    pub mkv: bool,
}

impl Default for Custom {
    fn default() -> Custom {
        PRESETS[1].into()
    }
}

impl From<QualityPreset> for Custom {
    fn from(q: QualityPreset) -> Custom {
        Custom { height: q.height, fps: q.fps, encoder: q.encoder, bitrate_kbps: q.bitrate_kbps, audio_kbps: q.audio_kbps, mkv: q.mkv }
    }
}

impl Custom {
    /// Only what can be recorded.
    pub fn sanitize(mut self) -> Custom {
        let usual = Custom::default();
        if !HEIGHTS.contains(&self.height) {
            self.height = usual.height;
        }
        if !FPS.contains(&self.fps) {
            self.fps = usual.fps;
        }
        if !AUDIO_KBPS.contains(&self.audio_kbps) {
            self.audio_kbps = usual.audio_kbps;
        }
        self.bitrate_kbps = self.bitrate_kbps.clamp(1500, 100_000);
        self
    }

    pub fn preset(self) -> QualityPreset {
        let Custom { height, fps, encoder, bitrate_kbps, audio_kbps, mkv } = self;
        QualityPreset { key: CUSTOM, label: "Custom", width: height * 16 / 9, height, fps, encoder, cqp: 20, bitrate_kbps, audio_kbps, mkv }
    }
}

/// Pick a preset from what the PC can do.
/// `encodes`: the graphics card brings an encoder.
pub fn recommend(encodes: bool, vram_gb: f32, ram_gb: f32) -> &'static str {
    if !encodes || ram_gb < 8.0 {
        "low"
    } else if vram_gb >= 10.0 && ram_gb >= 16.0 {
        "high"
    } else {
        "balanced"
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureMode {
    Auto,
    Screen,
    Game,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MicMode {
    Always,
    PushToTalk,
}

/// Microphone choice: follow the system default, none, or one specific endpoint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MicDevice {
    Default,
    Off,
    Endpoint(String),
}

impl MicDevice {
    /// The text the audio engine reads from its control file.
    pub fn to_control(&self) -> String {
        match self {
            MicDevice::Default => "default".into(),
            MicDevice::Off => "off".into(),
            MicDevice::Endpoint(id) => id.clone(),
        }
    }

    pub fn from_control(s: &str) -> MicDevice {
        match s.trim() {
            "" | "default" => MicDevice::Default,
            "off" => MicDevice::Off,
            id => MicDevice::Endpoint(id.to_string()),
        }
    }
}

/// How loud a sound track is recorded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Level {
    pub percent: u32,
    pub muted: bool,
}

impl Default for Level {
    fn default() -> Self {
        Level { percent: 100, muted: false }
    }
}

/// Maximum number of recording audio tracks (3 built-in + up to 9 user-added apps).
pub const MAX_AUDIO_TRACKS: usize = 12;

/// What a single recording audio track captures.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrackKind {
    Game,
    Mic,
    Other,
    /// A user-added application track matched by lowercase `.exe` file name.
    App { exe: String, name: String, path: String },
}

impl TrackKind {
    /// Display name in the UI.
    pub fn label(&self) -> &str {
        match self {
            TrackKind::Game => "Game",
            TrackKind::Mic => "Microphone",
            TrackKind::Other => "Other apps",
            TrackKind::App { name, exe, .. } => if name.is_empty() { exe } else { name },
        }
    }

    /// Track title embedded into recorded MP4/MKV metadata.
    pub fn file_title(&self) -> &str {
        match self {
            TrackKind::Game => "Game",
            TrackKind::Mic => "Mic",
            TrackKind::Other => "Other Apps",
            TrackKind::App { name, exe, .. } => if name.is_empty() { exe } else { name },
        }
    }

    pub fn is_builtin(&self) -> bool {
        !matches!(self, TrackKind::App { .. })
    }

    pub fn app_exe(&self) -> Option<&str> {
        match self {
            TrackKind::App { exe, .. } => Some(exe.as_str()),
            _ => None,
        }
    }
}

/// One recording audio track in the user's chosen order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioTrack {
    pub kind: TrackKind,
    pub percent: u32,
    pub muted: bool,
}

impl AudioTrack {
    pub fn builtin(kind: TrackKind, level: Level) -> AudioTrack {
        AudioTrack { kind, percent: level.percent.min(100), muted: level.muted }
    }

    pub fn app(exe: &str, name: String, path: String) -> AudioTrack {
        let exe = normalize_exe(exe);
        let name = if name.trim().is_empty() { crate::stats::app_name(&exe) } else { name.trim().to_string() };
        AudioTrack { kind: TrackKind::App { exe, name, path }, percent: 100, muted: false }
    }

    pub fn level(&self) -> Level {
        Level { percent: self.percent.min(100), muted: self.muted }
    }
}

/// Normalize an executable name or path to lowercase `name.exe`.
pub fn normalize_exe(s: &str) -> String {
    let base = s.trim().rsplit(['\\', '/']).next().unwrap_or("").trim().to_lowercase();
    if base.is_empty() {
        return String::new();
    }
    if base.ends_with(".exe") { base } else { format!("{base}.exe") }
}

/// Default 3 built-in tracks (Microphone, Game, Other apps) — no hardcoded Discord track.
pub fn default_audio_tracks(levels: &[Level; 4]) -> Vec<AudioTrack> {
    vec![
        AudioTrack::builtin(TrackKind::Mic, levels[2]),
        AudioTrack::builtin(TrackKind::Game, levels[0]),
        AudioTrack::builtin(TrackKind::Other, levels[3]),
    ]
}

/// Guarantee all 3 built-in tracks exist once, deduplicate custom apps, and clamp percent/count.
pub fn normalize_audio_tracks(mut tracks: Vec<AudioTrack>, fallback_levels: &[Level; 4]) -> Vec<AudioTrack> {
    let mut seen = [false; 3]; // [game, mic, other]
    let mut seen_apps: Vec<String> = vec![];
    tracks.retain_mut(|t| {
        t.percent = t.percent.min(100);
        match &mut t.kind {
            TrackKind::Game => {
                if seen[0] { return false; }
                seen[0] = true;
                true
            }
            TrackKind::Mic => {
                if seen[1] { return false; }
                seen[1] = true;
                true
            }
            TrackKind::Other => {
                if seen[2] { return false; }
                seen[2] = true;
                true
            }
            TrackKind::App { exe, name, .. } => {
                *exe = normalize_exe(exe);
                if exe.is_empty() || seen_apps.contains(exe) {
                    return false;
                }
                if name.trim().is_empty() {
                    *name = crate::stats::app_name(exe);
                }
                seen_apps.push(exe.clone());
                true
            }
        }
    });
    if !seen[1] {
        tracks.insert(0, AudioTrack::builtin(TrackKind::Mic, fallback_levels[2]));
    }
    if !seen[0] {
        tracks.push(AudioTrack::builtin(TrackKind::Game, fallback_levels[0]));
    }
    if !seen[2] {
        tracks.push(AudioTrack::builtin(TrackKind::Other, fallback_levels[3]));
    }
    while tracks.len() > MAX_AUDIO_TRACKS {
        if let Some(pos) = tracks.iter().rposition(|t| !t.kind.is_builtin()) {
            tracks.remove(pos);
        } else {
            break;
        }
    }
    tracks
}

#[derive(Clone, Debug)]
pub struct Config {
    pub theme_id: String,
    /// The key of a preset, or `CUSTOM`.
    pub quality: String,
    pub custom: Custom,
    pub capture: CaptureMode,
    pub follow_mouse_monitor: bool,
    pub mic_mode: MicMode,
    pub mic_device: MicDevice,
    pub hotkey_record: String,
    pub hotkey_mic_ptt: String,
    pub slots: Vec<Slot>,
    pub auto_sort_by_game: bool,
    pub ui_sounds: bool,
    pub run_on_startup: bool,
    pub setup_completed: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            theme_id: crate::theme::DEFAULT_THEME.into(),
            quality: "balanced".into(),
            custom: Custom::default(),
            capture: CaptureMode::Auto,
            follow_mouse_monitor: false,
            mic_mode: MicMode::Always,
            mic_device: MicDevice::Default,
            hotkey_record: "alt+r".into(),
            hotkey_mic_ptt: String::new(),
            slots: replay::usual(),
            auto_sort_by_game: true,
            ui_sounds: true,
            run_on_startup: false,
            setup_completed: false,
        }
    }
}

impl Config {
    /// What to record with.
    pub fn picture(&self) -> QualityPreset {
        if self.quality == CUSTOM { self.custom.preset() } else { *preset(&self.quality) }
    }

    /// Make any loaded/edited config safe to use. Idempotent.
    pub fn sanitize(mut self) -> Config {
        // Which own themes there are is not known here.
        let other = [crate::theme::MINE, crate::theme::SHARED].iter().any(|k| self.theme_id.starts_with(k));
        if !other && !crate::theme::themes().iter().any(|p| p.id == self.theme_id) {
            self.theme_id = crate::theme::DEFAULT_THEME.into();
        }
        self.custom = self.custom.sanitize();
        if self.quality != CUSTOM && !PRESETS.iter().any(|p| p.key == self.quality) {
            self.quality = "balanced".into();
        }
        self.slots = replay::normalize(self.slots);
        // push-to-talk without a key would silence the mic forever
        if self.mic_mode == MicMode::PushToTalk && self.hotkey_mic_ptt.trim().is_empty() {
            self.mic_mode = MicMode::Always;
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_valid_and_stable() {
        let c = Config::default();
        let again = c.clone().sanitize();
        assert_eq!(again.slots, c.slots);
        assert_eq!(again.theme_id, "cyber_neon");
    }

    #[test]
    fn sanitize_repairs_bad_values() {
        let c = Config {
            theme_id: "gone".into(),
            quality: "??".into(),
            mic_mode: MicMode::PushToTalk,
            slots: vec![],
            ..Config::default()
        }
        .sanitize();
        assert_eq!(c.theme_id, "cyber_neon");
        assert_eq!(c.quality, "balanced");
        assert_eq!(c.mic_mode, MicMode::Always);
        assert_eq!(c.slots.len(), 1);
    }

    #[test]
    fn mic_device_round_trip() {
        for d in [MicDevice::Default, MicDevice::Off, MicDevice::Endpoint("{0.0.1.00000000}.{abc}".into())] {
            assert_eq!(MicDevice::from_control(&d.to_control()), d);
        }
        assert_eq!(MicDevice::from_control("  "), MicDevice::Default);
    }

    #[test]
    fn presets_and_recommendation() {
        assert_eq!(preset("nope").key, "balanced");
        assert_eq!(recommend(false, 0.0, 16.0), "low");
        assert_eq!(recommend(true, 12.0, 32.0), "high");
        assert_eq!(recommend(true, 6.0, 16.0), "balanced");
        let own = Custom { height: 1440, fps: 77, bitrate_kbps: 9_999_999, audio_kbps: 320, ..Custom::default() };
        let c = Config { quality: CUSTOM.into(), custom: own, ..Config::default() }.sanitize();
        let q = c.picture();
        assert_eq!((c.quality.as_str(), q.height, q.fps, q.bitrate_kbps, q.audio_kbps), (CUSTOM, 1440, 60, 100_000, 320));
        assert_eq!(Custom::from(q), c.custom);
        assert!(preset("ultra").mb_per_minute() > preset("low").mb_per_minute());
    }
}
