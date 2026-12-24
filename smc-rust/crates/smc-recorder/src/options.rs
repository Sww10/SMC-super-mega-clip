//! What the recorder needs to know, taken from the settings file.

use std::path::{Path, PathBuf};

use smc_audio::control::{merged_excludes, ControlConfig};
use smc_audio::scene;
use smc_core::config::{AudioTrack, CaptureMode, Encoder, Level, MicDevice, MicMode, QualityPreset, TrackKind};
use smc_core::hotkey::Hotkey;
use smc_core::replay::{buffer_seconds, Slot};
use smc_json::Value;
use smc_obs::setup::RecorderSetup;
use smc_store::Settings;

use crate::playing::Game;

/// Ids of the shortcuts; replay button `i` is `KEY_SLOT + i`.
pub const KEY_RECORD: u32 = 1;
pub const KEY_OPEN: u32 = 2;
pub const KEY_REPLAY_SWITCH: u32 = 3;
pub const KEY_MIC_MODE: u32 = 4;
pub const KEY_MARK: u32 = 5;
pub const KEY_LAST_CLIP: u32 = 6;
pub const KEY_COPY_CLIP: u32 = 7;
pub const KEY_MIC_MUTE: u32 = 8;
pub const KEY_FOLLOW: u32 = 9;
pub const KEY_SLOT: u32 = 10;
pub const KEY_SHOT: u32 = 20;
pub const KEY_SHOT_AREA: u32 = 21;
pub const KEY_LAST_SHOT: u32 = 22;
pub const KEY_DRAW_SHOT: u32 = 23;
pub const KEY_TO_PHONE: u32 = 24;
pub const KEY_SECOND_SAVE: u32 = 25;
pub const KEY_SECOND_TOGGLE: u32 = 26;

/// OBS's names of the four sound tracks, in the order of `Settings::audio_levels`.
pub const INPUTS: [&str; 4] = ["Game Audio", "Discord Audio", smc_obs::setup::MIC_INPUT, "Other Apps Audio"];
pub const MIC_TRACK: usize = 2;

/// Changing one of these needs a restart of OBS; everything else is applied while it runs.
#[derive(Clone, Debug, PartialEq)]
pub struct Fixed {
    /// The portable OBS folder.
    pub engine: PathBuf,
    /// Where the audio plugin reads its instructions.
    pub audio_dir: PathBuf,
    pub clips_dir: PathBuf,
    pub quality: QualityPreset,
    pub capture: CaptureMode,
    pub mic_noise_filter: bool,
    /// The user wishes for SMC's own engine in the place of OBS.
    pub own_engine: bool,
    /// Ordered track kinds/names for SMC's own engine (volume/mute changes apply live without restart).
    pub track_layout: Vec<TrackKind>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    pub fixed: Fixed,
    pub slots: Vec<Slot>,
    pub sort_by_game: bool,
    /// Record the monitor the mouse is on, not always the main one.
    pub follow_mouse: bool,
    /// Keep a dedicated replay buffer for the second monitor.
    pub second_monitor: bool,
    pub second_monitor_secs: u32,
    pub mic: MicDevice,
    /// Record the microphone only while this is held.
    pub push_to_talk: Option<Hotkey>,
    pub game_exe: String,
    pub exclude_exes: Vec<String>,
    /// Legacy 4-track levels for OBS compatibility.
    pub levels: [Level; 4],
    /// Ordered dynamic audio tracks for SMC's own engine.
    pub tracks: Vec<AudioTrack>,
    pub keys: Vec<(u32, Hotkey)>,
    /// What Print Screen and Win + Shift + S do; `None`: what Windows does with them.
    pub snip: [Option<u32>; 2],
}

impl Options {
    /// `data`: SMC's own folder.
    pub fn new(s: &Settings, engine: &Path, data: &Path) -> Options {
        let c = s.core_config();
        let named = [
            (KEY_RECORD, s.hotkey_record.as_str()),
            (KEY_OPEN, &s.hotkey_overlay),
            (KEY_REPLAY_SWITCH, &s.hotkey_replay_toggle),
            (KEY_MIC_MODE, &s.hotkey_mic_mode),
            (KEY_MARK, &s.hotkey_marker),
            (KEY_LAST_CLIP, &s.hotkey_last_clip),
            (KEY_COPY_CLIP, &s.hotkey_copy_clip),
            (KEY_MIC_MUTE, &s.hotkey_mic_mute),
            (KEY_FOLLOW, &s.hotkey_follow_mouse),
            (KEY_SHOT, &s.hotkey_shot),
            (KEY_SHOT_AREA, &s.hotkey_shot_area),
            (KEY_LAST_SHOT, &s.hotkey_last_shot),
            (KEY_DRAW_SHOT, &s.hotkey_draw_shot),
            (KEY_TO_PHONE, &s.hotkey_to_phone),
            (KEY_SECOND_SAVE, &s.hotkey_second_monitor_save),
            (KEY_SECOND_TOGGLE, &s.hotkey_second_monitor_toggle),
        ];
        let quality = c.picture();
        let slots = c.slots.iter().enumerate().filter(|(_, x)| x.enabled);
        let keys = named.into_iter().chain(slots.map(|(i, x)| (KEY_SLOT + i as u32, x.hotkey.as_str())));
        let keys: Vec<(u32, Hotkey)> = keys.filter_map(|(id, k)| Some((id, Hotkey::parse(k)?))).collect();
        let snip = [("printscreen", &s.print_key), ("win+shift+s", &s.snip_key)].map(|(k, does)| {
            // A shortcut of the user with the same keys comes first.
            let used = keys.iter().find(|(_, used)| Some(*used) == Hotkey::parse(k));
            used.map(|u| u.0).or(match does.as_str() {
                "area" => Some(KEY_SHOT_AREA),
                "screen" => Some(KEY_SHOT),
                _ => None,
            })
        });
        Options {
            keys,
            snip,
            push_to_talk: Hotkey::parse(&c.hotkey_mic_ptt).filter(|_| c.mic_mode == MicMode::PushToTalk),
            sort_by_game: c.auto_sort_by_game,
            follow_mouse: s.follow_mouse_monitor && c.capture != CaptureMode::Game,
            second_monitor: s.second_monitor_replay,
            second_monitor_secs: s.second_monitor_seconds.clamp(5, 3600) as u32,
            mic: c.mic_device,
            slots: c.slots,
            game_exe: s.audio_game_exe.trim().to_string(),
            exclude_exes: merged_excludes(&s.audio_exclude_exes),
            levels: s.legacy_audio_levels(),
            tracks: s.audio_tracks.clone(),
            fixed: Fixed {
                engine: engine.into(),
                audio_dir: data.join("audio"),
                clips_dir: s.clips_dir.clone().into(),
                quality,
                capture: c.capture,
                mic_noise_filter: s.mic_noise_suppression,
                own_engine: s.own_engine,
                track_layout: s.audio_tracks.iter().map(|t| t.kind.clone()).collect(),
            },
        }
    }

    pub fn buffer_secs(&self) -> u32 {
        buffer_seconds(&self.slots)
    }

    /// The replay length of the main button.
    pub fn main_secs(&self) -> u32 {
        self.slots.iter().find(|s| s.primary).map_or(60, |s| s.seconds)
    }

    pub fn slot_secs(&self, key: u32) -> Option<u32> {
        self.slots.get(key.checked_sub(KEY_SLOT)? as usize).map(|s| s.seconds)
    }

    /// What encodes: the wish, or the best that is not known to fail on this PC.
    pub fn encoder(&self, failed: &[Encoder]) -> Encoder {
        let wish = self.fixed.quality.encoder;
        let next = if wish == Encoder::X264 { wish } else { Encoder::Nvenc };
        [wish, next].into_iter().find(|e| !failed.contains(e)).unwrap_or(Encoder::X264)
    }

    /// OBS's profile and scenes.
    pub fn setup(&self, screen: &smc_win::monitor::Monitor, failed: &[Encoder]) -> RecorderSetup {
        let q = self.fixed.quality;
        RecorderSetup {
            output: self.fixed.clips_dir.clone(),
            screen: (screen.width, screen.height),
            monitor_id: screen.id.clone(),
            height: q.height,
            fps: q.fps,
            encoder: self.encoder(failed),
            mkv: q.mkv,
            bitrate_kbps: q.bitrate_kbps,
            audio_kbps: q.audio_kbps,
            buffer_secs: self.buffer_secs(),
            show_display: self.fixed.capture != CaptureMode::Game,
            show_game: self.fixed.capture != CaptureMode::Screen,
            mic_noise_filter: self.fixed.mic_noise_filter,
        }
    }

    /// Give the audio sources their type: our plugin, or OBS's own if the plugin is not there
    /// (OBS would silently drop sources it does not know).
    pub fn wire_audio(&self, scenes: &mut Value) {
        scene::convert_to_native(scenes, &self.fixed.audio_dir.to_string_lossy());
        if !self.fixed.engine.join("obs-plugins/64bit/smc-audio-sources.dll").is_file() {
            scene::revert_to_legacy(scenes);
        }
    }

    pub fn audio(&self, game: Option<&Game>) -> ControlConfig {
        let (game_exe, game_pid) = match game {
            _ if !self.game_exe.is_empty() => (self.game_exe.clone(), 0), // chosen by the user
            Some(g) => (g.exe.clone(), g.pid),
            None => (String::new(), 0),
        };
        ControlConfig {
            game_exe,
            game_pid,
            mic: self.mic.clone(),
            exclude_exes: self.exclude_exes.clone(),
            tracks: self.tracks.clone(),
            ..ControlConfig::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(s: &Settings) -> Options {
        Options::new(s, Path::new("C:/none"), Path::new("C:/data"))
    }

    #[test]
    fn shortcuts_lead_to_their_replay_length() {
        let mut main = Slot::new(600, "alt+1");
        main.primary = true;
        let off = Slot { enabled: false, ..Slot::new(900, "alt+3") };
        let s = Settings { replay_slots: vec![main, off, Slot::new(300, "mouse4")], ..Settings::default() };
        let o = options(&s);
        let ids: Vec<u32> = o.keys.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, [KEY_RECORD, KEY_OPEN, KEY_MARK, KEY_SHOT, KEY_SHOT_AREA, 10, 12]);
        assert_eq!((o.slot_secs(12), o.slot_secs(KEY_RECORD), o.slot_secs(KEY_SHOT)), (Some(300), None, None));
        assert_eq!((o.buffer_secs(), o.main_secs()), (601, 600));
    }

    #[test]
    fn the_keys_of_windows_are_taken_unless_they_are_used() {
        assert_eq!(options(&Settings::default()).snip, [Some(KEY_SHOT_AREA), Some(KEY_SHOT)]);
        assert_eq!(options(&Settings { hotkey_record: "printscreen".into(), ..Settings::default() }).snip, [Some(KEY_RECORD), Some(KEY_SHOT)]);
        assert_eq!(options(&Settings { print_key: "screen".into(), snip_key: "windows".into(), ..Settings::default() }).snip, [Some(KEY_SHOT), None]);
    }

    #[test]
    fn push_to_talk_needs_its_mode_and_its_key() {
        let mut s = Settings { hotkey_mic_ptt: "v".into(), ..Settings::default() };
        assert_eq!(options(&s).push_to_talk, None);
        s.mic_mode = "ptt".into();
        assert!(options(&s).push_to_talk.is_some());
        s.hotkey_mic_ptt.clear();
        assert_eq!(options(&s).push_to_talk, None);
    }

    #[test]
    fn no_nvidia_card_means_the_processor_encodes() {
        let o = options(&Settings::default());
        let card = [Encoder::Nvenc, Encoder::Hevc, Encoder::Av1];
        let m = smc_win::monitor::Monitor { width: 1920, height: 1080, ..Default::default() };
        assert_eq!((o.encoder(&[]), o.encoder(&card)), (Encoder::Nvenc, Encoder::X264));
        let mut new = o.clone();
        new.fixed.quality.encoder = Encoder::Av1;
        assert_eq!((new.encoder(&[]), new.encoder(&card[2..]), new.encoder(&card)), (Encoder::Av1, Encoder::Nvenc, Encoder::X264));
        let mut scenes = o.setup(&m, &[]).scenes("SMC");
        o.wire_audio(&mut scenes);
        assert!(!scene::is_native(&mut scenes), "no plugin in C:/none");
    }
}
