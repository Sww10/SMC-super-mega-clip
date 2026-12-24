//! What Welcome Setup edits: a draft of the settings, written back only on Finish.

use std::path::{Path, PathBuf};

use smc_core::config::{CaptureMode, MicDevice, MicMode, CUSTOM, PRESETS};
use smc_core::hotkey::{find_clash, Hotkey};
use smc_core::replay::{label, Slot};
use smc_store::Settings;

pub const CAPTURES: [CaptureMode; 3] = [CaptureMode::Auto, CaptureMode::Screen, CaptureMode::Game];

/// The shortcuts Welcome Setup offers, in display order.
pub const RECORD: usize = 0;
pub const REPLAY: usize = 1;
pub const AREA: usize = 2;
pub const SHOT: usize = 3;
pub const TALK: usize = 4;
const NAMES: [&str; 5] = ["recording", "instant replay", "screenshots of a part", "screenshots", "push-to-talk"];

#[derive(Clone, Debug, PartialEq)]
pub struct Draft {
    pub theme: String,
    pub quality: usize,
    /// The user's own quality is in use; it stays unless another one than this is picked.
    custom: Option<usize>,
    pub capture: usize,
    pub follow: bool,
    /// The replay buttons. The keys of the main one are in `shortcuts`.
    pub slots: Vec<Slot>,
    pub shortcuts: [String; 5],
    /// Shortcuts of actions that are not on this page: (what they do, keys).
    others: Vec<(String, String)>,
    pub push_to_talk: bool,
    pub mic: MicDevice,
    pub folder: PathBuf,
    pub sort: bool,
    pub sound: bool,
    pub explorer: bool,
    pub startup: bool,
}

impl Draft {
    /// `recommended` is only used the first time; later the user's own choice stays.
    pub fn new(s: &Settings, recommended: &str) -> Draft {
        let c = s.core_config();
        let quality = if s.setup_completed { c.quality.as_str() } else { recommended };
        let main = c.slots.iter().position(|x| x.primary).unwrap_or(0);
        let mut others: Vec<(String, String)> = [
            ("opening SMC", &s.hotkey_overlay),
            ("the mic switch", &s.hotkey_mic_mode),
            ("replay on/off", &s.hotkey_replay_toggle),
            ("marking a moment", &s.hotkey_marker),
            ("opening the last clip", &s.hotkey_last_clip),
            ("copying the last clip", &s.hotkey_copy_clip),
            ("muting the microphone", &s.hotkey_mic_mute),
            ("following the mouse", &s.hotkey_follow_mouse),
            ("saving the second screen replay", &s.hotkey_second_monitor_save),
            ("second screen replay on / off", &s.hotkey_second_monitor_toggle),
        ]
        .map(|(what, keys)| (what.to_string(), keys.clone()))
        .into();
        for (_, x) in c.slots.iter().enumerate().filter(|(i, _)| *i != main) {
            others.push((format!("the {} replay", label(x.seconds)), x.hotkey.clone()));
        }
        let picked = PRESETS.iter().position(|p| p.key == quality);
        Draft {
            custom: (quality == CUSTOM).then_some(1),
            theme: c.theme_id.clone(),
            quality: picked.unwrap_or(1),
            capture: CAPTURES.iter().position(|m| *m == c.capture).unwrap_or(0),
            follow: s.follow_mouse_monitor,
            slots: c.slots.clone(),
            shortcuts: [
                c.hotkey_record.clone(), c.slots[main].hotkey.clone(), s.hotkey_shot_area.clone(), s.hotkey_shot.clone(),
                c.hotkey_mic_ptt.clone(),
            ],
            others,
            push_to_talk: c.mic_mode == MicMode::PushToTalk,
            mic: c.mic_device,
            folder: if s.clips_dir.is_empty() { default_clips_dir() } else { s.clips_dir.clone().into() },
            sort: c.auto_sort_by_game,
            sound: c.ui_sounds,
            // On at first: who does not think of SMC has no clip afterwards.
            explorer: s.open_files_with_smc || !s.setup_completed,
            startup: c.run_on_startup || !s.setup_completed,
        }
    }

    pub fn main(&self) -> usize {
        self.slots.iter().position(|x| x.primary).unwrap_or(0)
    }

    /// `false`: it is the last one that is on.
    pub fn switch_slot(&mut self, i: usize) -> bool {
        let last = self.slots[i].enabled && self.slots.iter().filter(|x| x.enabled).count() == 1;
        self.slots[i].enabled ^= !last;
        !last
    }

    /// Change one shortcut. An error says what already uses the keys; nothing changes then.
    pub fn set_shortcut(&mut self, which: usize, keys: &str) -> Result<(), String> {
        let mine = NAMES.iter().zip(&self.shortcuts).enumerate();
        let taken: Vec<(&str, &str)> = mine
            .filter(|(i, _)| *i != which)
            .map(|(_, (n, k))| (*n, k.as_str()))
            .chain(self.others.iter().map(|(n, k)| (n.as_str(), k.as_str())))
            .collect();
        if let Some(what) = find_clash(&taken, keys) {
            return Err(format!("{} is already used for {what}", shown(keys)));
        }
        self.shortcuts[which] = keys.to_string();
        if self.shortcuts[TALK].is_empty() {
            self.push_to_talk = false;
        }
        Ok(())
    }

    /// Write the choices into the settings. Everything this screen does not show stays as it was.
    pub fn apply(&self, s: &mut Settings) {
        let mut c = s.core_config();
        c.theme_id = self.theme.clone();
        if self.custom != Some(self.quality) {
            c.quality = PRESETS[self.quality].key.into();
        }
        c.capture = CAPTURES[self.capture];
        c.slots = self.slots.clone();
        c.slots[self.main()].hotkey = self.shortcuts[REPLAY].clone();
        c.hotkey_record = self.shortcuts[RECORD].clone();
        c.hotkey_mic_ptt = self.shortcuts[TALK].clone();
        c.mic_mode = if self.push_to_talk { MicMode::PushToTalk } else { MicMode::Always };
        c.mic_device = self.mic.clone();
        c.auto_sort_by_game = self.sort;
        c.ui_sounds = self.sound;
        c.run_on_startup = self.startup;
        c.setup_completed = true;
        s.apply_core_config(&c.sanitize());
        s.hotkey_shot_area = self.shortcuts[AREA].clone();
        s.hotkey_shot = self.shortcuts[SHOT].clone();
        s.open_files_with_smc = self.explorer;
        s.follow_mouse_monitor = self.follow;
        s.clips_dir = self.folder.to_string_lossy().into_owned();
    }
}

/// "alt+r" as people read it; empty stays empty.
pub fn shown(keys: &str) -> String {
    Hotkey::parse(keys).map(|h| h.to_string()).unwrap_or_default()
}

/// The keys that take the whole screen and a part of it, as they stand in the settings: those everybody knows first.
pub fn shot_keys(s: &Settings) -> [String; 2] {
    [("screen", &s.hotkey_shot), ("area", &s.hotkey_shot_area)].map(|(what, own)| {
        let known = [("printscreen", &s.print_key), ("win+shift+s", &s.snip_key)];
        known.iter().find(|k| k.1 == what).map_or(own.clone(), |k| k.0.into())
    })
}

pub fn length_name(seconds: u32) -> String {
    match (seconds / 60, seconds % 60) {
        (0, s) => format!("{s} sec"),
        (m, 0) => format!("{m} min"),
        _ => label(seconds),
    }
}

/// In the user's videos, wherever they have put them.
pub fn default_clips_dir() -> PathBuf {
    let home = || std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default().join("Videos");
    smc_win::folder::videos().unwrap_or_else(home).join("SMC")
}

/// Windows often forbids files right on a drive, and they would lie between everything else there.
pub fn not_the_drive(dir: PathBuf) -> PathBuf {
    if dir.parent().is_none() { dir.join("SMC Clips") } else { dir }
}

/// Create the folder if needed and prove that a file can be written there (Windows' ransomware
/// protection blocks Videos for unknown programs, and only a real write shows it).
pub fn check_folder(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let probe = dir.join(format!(".smc-write-test-{}", std::process::id()));
    std::fs::write(&probe, b"")?;
    std::fs::remove_file(&probe)
}

#[cfg(test)]
mod tests {
    use super::*;
    use smc_core::replay::Slot;

    fn settings() -> Settings {
        let mut main = Slot::new(45, "alt+s");
        main.primary = true;
        Settings { replay_slots: vec![Slot::new(300, "alt+d"), main], ..Settings::default() }
    }

    #[test]
    fn a_whole_drive_is_no_clips_folder() {
        assert_eq!(not_the_drive(r"D:\".into()), PathBuf::from(r"D:\SMC Clips"));
        assert_eq!(not_the_drive(r"D:\Clips".into()), PathBuf::from(r"D:\Clips"));
    }

    #[test]
    fn recommendation_only_the_first_time() {
        let mut s = settings();
        assert_eq!(PRESETS[Draft::new(&s, "high").quality].key, "high");
        s.setup_completed = true;
        assert_eq!(PRESETS[Draft::new(&s, "high").quality].key, "balanced");
    }

    #[test]
    fn finishing_unchanged_keeps_every_choice() {
        let mut s = settings();
        s.setup_completed = true;
        s.audio_mic_device = "{unplugged}".into();
        s.quality_preset = "custom".into();
        s.clips_dir = "D:\\Clips".into();
        let d = Draft::new(&s, "low");
        let mut after = s.clone();
        d.apply(&mut after);
        after.replay_seconds = s.replay_seconds; // recomputed from the slots
        assert_eq!(after, s);
    }

    #[test]
    fn changes_reach_the_settings() {
        let mut s = settings();
        let mut d = Draft::new(&s, "balanced");
        assert!(d.explorer && d.startup, "both are on the first time");
        assert!(d.switch_slot(0) && !d.switch_slot(1), "one must stay on");
        d.switch_slot(0);
        d.slots[1].seconds = 600;
        d.set_shortcut(REPLAY, "mouse4").unwrap();
        d.set_shortcut(TALK, "mouse5").unwrap();
        d.push_to_talk = true;
        d.follow = true;
        d.apply(&mut s);
        assert!(s.follow_mouse_monitor);
        assert_eq!((s.replay_slots[1].seconds, s.replay_slots[1].hotkey.as_str()), (600, "mouse4"));
        assert_eq!((s.replay_slots[0].seconds, s.replay_slots[0].hotkey.as_str()), (300, "alt+d"));
        assert_eq!((s.replay_seconds, s.mic_mode.as_str(), s.setup_completed), (601, "ptt", true));
    }

    #[test]
    fn clashes_are_refused_also_with_hidden_shortcuts() {
        let mut d = Draft::new(&settings(), "balanced");
        assert_eq!(d.set_shortcut(RECORD, "alt+s").unwrap_err(), "ALT + S is already used for instant replay");
        assert_eq!(d.set_shortcut(RECORD, "alt+z").unwrap_err(), "ALT + Z is already used for opening SMC");
        assert_eq!(d.set_shortcut(RECORD, "alt+d").unwrap_err(), "ALT + D is already used for the 5:00 replay");
        assert_eq!(d.shortcuts[RECORD], "alt+r");
        d.set_shortcut(RECORD, "alt+r").unwrap(); // its own keys are no clash
        d.push_to_talk = true;
        d.set_shortcut(TALK, "").unwrap();
        assert!(!d.push_to_talk, "no key, no push-to-talk");
    }

    #[test]
    fn folder_check_really_writes() {
        let dir = std::env::temp_dir().join(format!("smc-ui-folder-{}", std::process::id()));
        check_folder(&dir.join("new")).unwrap();
        std::fs::write(dir.join("file"), b"").unwrap();
        assert!(check_folder(&dir.join("file")).is_err());
        assert_eq!(std::fs::read_dir(dir.join("new")).unwrap().count(), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
