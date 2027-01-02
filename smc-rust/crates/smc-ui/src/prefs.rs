//! The Settings page and the Capture page. Every change is saved and given to the recorder at once.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use slint::{ComponentHandle, Image, Model, Rgba8Pixel, SharedPixelBuffer, SharedString, VecModel};
use smc_audio::control::merged_excludes;
use smc_audio::mic;
use smc_core::config::{
    normalize_exe, preset, AudioTrack, Config, Custom, Encoder, MicMode, TrackKind, AUDIO_KBPS, CUSTOM, FPS,
    HEIGHTS, MAX_AUDIO_TRACKS, PRESETS,
};
use smc_core::hotkey::find_clash;
use smc_core::replay::{self, buffer_seconds, label, BUFFER_LIMIT, parse_length, Slot, MAX_SLOTS};
use smc_media::folders::{find, Found};
use smc_media::library::{self, size_text};
use smc_media::programs::belongs_to_program;
use smc_store::{Settings, WINDOWS_KEYS};
use smc_win::apps::{self, AudioApp};
use smc_win::pc::Card;
use smc_win::pc::{drives, Drive};

use crate::draft::{check_folder, default_clips_dir, not_the_drive, shown, CAPTURES};
use crate::system::{in_explorer_menu, starts_with_windows};
use crate::{model, on_ui, with_app, App, AudioAppRow, DriveRow, FolderRow, KeyGroup, KeyRow, Kind, Player, Prefs, Preset, ReplayButton, Volume};

const CAPTURE_PAGE: i32 = 1;
const SETTINGS_PAGE: i32 = 4;
pub(crate) const QUICK: [u32; 11] = [15, 30, 60, 90, 120, 180, 300, 420, 600, 900, 1200];
/// In the order of `PRESETS`.
const ABOUT: [&str; 4] = [
    "720p 30fps. Smallest files, lowest load. For older PCs.",
    "1080p 60fps. Sharp and smooth with small files. Best for most people.",
    "1080p 60fps at a higher bitrate for fast games and editing.",
    "1440p 60fps master quality. Needs a strong GPU. Large files.",
];

// Which shortcut; replay button `i` is SLOT + i.
const OPEN: i32 = 0;
const RECORD: i32 = 1;
const REPLAY_SWITCH: i32 = 2;
const TALK: i32 = 3;
const MIC_MODE: i32 = 4;
const MARK: i32 = 5;
const LAST_CLIP: i32 = 6;
const COPY_CLIP: i32 = 7;
const MIC_MUTE: i32 = 8;
const FOLLOW: i32 = 9;
const SLOT: i32 = 10;
const SHOT: i32 = 20;
const SHOT_AREA: i32 = 21;
const LAST_SHOT: i32 = 22;
const DRAW_SHOT: i32 = 23;
const TO_PHONE: i32 = 24;
const SECOND_SAVE: i32 = 25;
const SECOND_TOGGLE: i32 = 26;

/// Every shortcut: which one, what it does (for "already used for ..."), its keys.
fn shortcuts(s: &Settings) -> Vec<(i32, String, String)> {
    let mut all: Vec<(i32, String, String)> = [
        (OPEN, "opening SMC", &s.hotkey_overlay),
        (RECORD, "recording", &s.hotkey_record),
        (REPLAY_SWITCH, "replay on / off", &s.hotkey_replay_toggle),
        (TALK, "push-to-talk", &s.hotkey_mic_ptt),
        (MIC_MODE, "the microphone switch", &s.hotkey_mic_mode),
        (MARK, "marking a moment", &s.hotkey_marker),
        (LAST_CLIP, "opening the last clip", &s.hotkey_last_clip),
        (COPY_CLIP, "copying the last clip", &s.hotkey_copy_clip),
        (MIC_MUTE, "muting the microphone", &s.hotkey_mic_mute),
        (FOLLOW, "following the mouse", &s.hotkey_follow_mouse),
        (SHOT, "screenshots", &s.hotkey_shot),
        (SHOT_AREA, "screenshots of a part", &s.hotkey_shot_area),
        (LAST_SHOT, "opening the last picture", &s.hotkey_last_shot),
        (DRAW_SHOT, "drawing on the last picture", &s.hotkey_draw_shot),
        (TO_PHONE, "sending to the phone", &s.hotkey_to_phone),
        (SECOND_SAVE, "saving the second screen replay", &s.hotkey_second_monitor_save),
        (SECOND_TOGGLE, "second screen replay on / off", &s.hotkey_second_monitor_toggle),
    ]
    .map(|(id, what, keys)| (id, what.to_string(), keys.clone()))
    .into();
    for (i, x) in s.core_config().slots.iter().enumerate() {
        all.push((SLOT + i as i32, format!("the {} replay", label(x.seconds)), x.hotkey.clone()));
    }
    all
}

/// Change one shortcut, or remove it with empty keys. An error says what already uses them.
fn set_shortcut(s: &mut Settings, id: i32, keys: &str) -> Result<(), String> {
    // Without this one there would be no way to open SMC in a game.
    let keys = if id == OPEN && keys.is_empty() { "alt+z" } else { keys };
    let all = shortcuts(s);
    let others: Vec<(&str, &str)> =
        all.iter().filter(|(i, ..)| *i != id).map(|(_, what, k)| (what.as_str(), k.as_str())).collect();
    if let Some(what) = find_clash(&others, keys) {
        return Err(format!("{} is already used for {what}", shown(keys)));
    }
    let keys = keys.to_string();
    match id {
        OPEN => s.hotkey_overlay = keys,
        REPLAY_SWITCH => s.hotkey_replay_toggle = keys,
        MIC_MODE => s.hotkey_mic_mode = keys,
        RECORD => s.hotkey_record = keys,
        MARK => s.hotkey_marker = keys,
        LAST_CLIP => s.hotkey_last_clip = keys,
        COPY_CLIP => s.hotkey_copy_clip = keys,
        MIC_MUTE => s.hotkey_mic_mute = keys,
        FOLLOW => s.hotkey_follow_mouse = keys,
        SHOT => s.hotkey_shot = keys,
        SHOT_AREA => s.hotkey_shot_area = keys,
        LAST_SHOT => s.hotkey_last_shot = keys,
        DRAW_SHOT => s.hotkey_draw_shot = keys,
        TO_PHONE => s.hotkey_to_phone = keys,
        SECOND_SAVE => s.hotkey_second_monitor_save = keys,
        SECOND_TOGGLE => s.hotkey_second_monitor_toggle = keys,
        TALK => edit(s, |c| {
            if keys.is_empty() {
                c.mic_mode = MicMode::Always;
            }
            c.hotkey_mic_ptt = keys;
        }),
        _ => edit(s, |c| {
            if let Some(x) = c.slots.get_mut((id - SLOT) as usize) {
                x.hotkey = keys;
            }
        }),
    }
    Ok(())
}

/// The five usual buttons, without the keys that do something else here.
fn usual_for(s: &Settings) -> Vec<Slot> {
    let all = shortcuts(s);
    let slot_ids = SLOT..SLOT + MAX_SLOTS as i32;
    let taken: Vec<(&str, &str)> =
        all.iter().filter(|k| !slot_ids.contains(&k.0)).map(|(_, what, k)| (what.as_str(), k.as_str())).collect();
    let mut v = replay::usual();
    v.iter_mut().filter(|x| find_clash(&taken, &x.hotkey).is_some()).for_each(|x| x.hotkey.clear());
    v
}

fn edit(s: &mut Settings, f: impl FnOnce(&mut Config)) {
    let mut c = s.core_config();
    f(&mut c);
    s.apply_core_config(&c.sanitize());
}

/// "1:00", always with minutes, as it is typed.
pub(crate) fn clock(secs: u32) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

#[derive(Default)]
pub(crate) struct Page {
    drives: RefCell<Vec<Drive>>,
    /// Rows are changed in place, so that a slider is not replaced while it is dragged.
    volumes: Rc<VecModel<Volume>>,
    /// Active audio-producing apps shown in the "+ Add app track" picker.
    audio_apps: RefCell<Vec<AudioApp>>,
    /// Cached Slint images extracted from executable icons (keyed by exe path).
    app_icons: RefCell<HashMap<String, Option<Image>>>,
    /// What the search found, and whether the user ticked it.
    found: RefCell<Vec<(Found, bool)>>,
    /// Push-to-talk was chosen before it had a key.
    wants_talk: Cell<bool>,
    pub talking: Cell<bool>,
    /// Whether our own engine records, and what it makes; or why not although the user wishes for it.
    pub own: RefCell<(bool, String)>,
}

fn load_icon(path: &str) -> Option<Image> {
    if path.is_empty() {
        return None;
    }
    let (side, data) = apps::icon(path)?;
    let mut p = SharedPixelBuffer::<Rgba8Pixel>::new(side, side);
    if p.make_mut_bytes().len() != data.len() {
        return None;
    }
    p.make_mut_bytes().copy_from_slice(&data);
    Some(Image::from_rgba8(p))
}

fn track_glyph(kind: &TrackKind) -> &'static str {
    match kind {
        TrackKind::Mic => "\u{E720}",
        TrackKind::Game => "\u{E7FC}",
        TrackKind::Other => "\u{E767}",
        TrackKind::App { .. } => "\u{E74C}",
    }
}

impl App {
    /// Put the settings on screen.
    pub(crate) fn show_prefs(&self) {
        let ui = self.ui.global::<Prefs>();
        let s = self.settings.borrow();
        let c = s.core_config();
        let q = c.picture();

        ui.set_capture(CAPTURES.iter().position(|m| *m == c.capture).unwrap_or(0) as i32);
        ui.set_buttons(model(c.slots.iter().enumerate().map(|(i, x)| ReplayButton {
            id: SLOT + i as i32,
            on: x.enabled,
            time: clock(x.seconds).into(),
            keys: shown(&x.hotkey).into(),
            primary: x.primary,
        })));
        ui.set_full(c.slots.len() >= MAX_SLOTS);
        ui.set_usual(c.slots == usual_for(&s));
        let longest = buffer_seconds(&c.slots) - 1;
        let mb = q.mb_per_minute() * f64::from(longest) / 60.0;
        let (own, engine) = self.prefs.own.borrow().clone();
        ui.set_own_engine(s.own_engine);
        ui.set_engine_advice(self.engine_advice().into());
        ui.set_own_engine_note(match () {
            _ if !s.own_engine => "OBS records now. It needs much more memory; use it only if something looks wrong with SMC's engine.".into(),
            _ if engine.is_empty() => "Starting…".into(),
            _ if own => engine.clone().into(),
            _ => format!("OBS records for now: {engine}.").into(),
        });
        ui.set_memory(if own {
            // Each stereo 48 kHz 16-bit PCM track takes ~11.5 MB/min on disk.
            let video_per_min = f64::from(q.bitrate_kbps) * 60.0 / 8000.0;
            let audio_per_min = 11.52 * s.audio_tracks.len().max(1) as f64;
            let mut mb = (video_per_min + audio_per_min) * f64::from(longest) / 60.0;
            let second_note = if s.second_monitor_replay {
                let sec_len = s.second_monitor_seconds.clamp(5, 3600) as u32;
                mb += video_per_min * f64::from(sec_len) / 60.0;
                format!(" + {} on the second screen", clock(sec_len))
            } else {
                String::new()
            };
            format!(
                "SMC keeps only what your longest button needs: the last {}{second_note}, about {:.1} GB on the disk, none of it in memory. Turn that button off, and it keeps less at once.",
                clock(longest),
                mb / 1000.0
            )
        } else if mb < f64::from(BUFFER_LIMIT) {
            format!("SMC keeps only what your longest button needs: the last {}, about {mb:.0} MB of memory. Turn that button off, and it keeps less at once.", clock(longest))
        } else {
            let fits = (f64::from(BUFFER_LIMIT) / q.mb_per_minute() * 60.0) as u32;
            format!("At this quality only the last {} fit in memory. Lower the bitrate for longer replays.", clock(fits))
        }.into());
        let row = |id, title: &str, keys: &str| KeyRow { id, title: title.into(), keys: shown(keys).into() };
        let group = |title: &str, rows: Vec<KeyRow>| KeyGroup { title: title.into(), rows: model(rows) };
        let saves = c.slots.iter().enumerate().map(|(i, x)| {
            let off = if x.enabled { "" } else { "  (off)" };
            row(SLOT + i as i32, &format!("Save the last {}{off}", clock(x.seconds)), &x.hotkey)
        });
        let pictures = || vec![
            row(SHOT, "Screenshot of the whole screen", &s.hotkey_shot),
            row(SHOT_AREA, "Screenshot of a part", &s.hotkey_shot_area),
            row(LAST_SHOT, "Open the last picture", &s.hotkey_last_shot),
            row(DRAW_SHOT, "Draw on the last picture", &s.hotkey_draw_shot),
        ];
        ui.set_picture_keys(model(pictures()));
        ui.set_shortcuts(model([
            group("Instant Replay", saves.chain([
                row(REPLAY_SWITCH, "Replay on / off", &s.hotkey_replay_toggle),
                row(SECOND_SAVE, "Save second screen replay", &s.hotkey_second_monitor_save),
                row(SECOND_TOGGLE, "Second screen replay on / off", &s.hotkey_second_monitor_toggle),
            ]).collect()),
            group("Recording", vec![
                row(RECORD, "Start / stop recording", &s.hotkey_record),
                row(MARK, "Mark this moment with a ★", &s.hotkey_marker),
                row(FOLLOW, "Follow the mouse on / off", &s.hotkey_follow_mouse),
            ]),
            group("Pictures", pictures()),
            group("SMC and your clips", vec![
                row(OPEN, "Open / close SMC", &s.hotkey_overlay),
                row(LAST_CLIP, "Open the last clip", &s.hotkey_last_clip),
                row(COPY_CLIP, "Copy the last clip", &s.hotkey_copy_clip),
                row(TO_PHONE, "Send the newest clip or picture to my phone", &s.hotkey_to_phone),
            ]),
            group("Microphone", vec![
                row(MIC_MUTE, "Mute / unmute", &s.hotkey_mic_mute),
                row(TALK, "Push-to-talk (hold)", &s.hotkey_mic_ptt),
                row(MIC_MODE, "Always on / push-to-talk", &s.hotkey_mic_mode),
            ]),
        ]));
        ui.set_follow(s.follow_mouse_monitor);
        ui.set_second_monitor(s.second_monitor_replay);
        ui.set_second_time(clock(s.second_monitor_seconds.clamp(5, 3600) as u32).into());
        ui.set_second_key(shown(&s.hotkey_second_monitor_save).into());
        ui.set_quality(
            format!("{}  ·  {}p at {} fps  ·  about {:.0} MB per minute", q.label, q.height, q.fps, q.mb_per_minute()).into(),
        );

        let push = c.mic_mode == MicMode::PushToTalk;
        ui.set_talk_mode(push as i32);
        ui.set_mic_keys(model([
            row(TALK, "Push-to-talk key (hold)", &s.hotkey_mic_ptt),
            row(MIC_MODE, "Switch mode with a key", &s.hotkey_mic_mode),
        ]));
        let talking = push && self.prefs.talking.get();
        ui.set_talking(talking);
        let mic_muted = s.mic_track().is_some_and(|t| t.muted);
        ui.set_talk_text(
            match (mic_muted, push, talking) {
                (true, ..) => "Your microphone is muted in Audio tracks.",
                (_, false, _) => "Your microphone is always recorded.",
                (.., true) => "Talking",
                _ => "Silent. Hold the key to be recorded.",
            }
            .into(),
        );

        ui.set_folder(s.clips_dir.as_str().into());
        ui.set_folders(model(s.library_folders.iter().map(|f| FolderRow {
            path: f.as_str().into(),
            sub: if Path::new(f).is_dir() { "" } else { "Not there right now" }.into(),
            picked: false,
        })));
        ui.set_drives(model(self.prefs.drives.borrow().iter().map(|d| DriveRow {
            name: d.root.to_string_lossy().trim_end_matches('\\').into(),
            free: format!("{:.0} GB free of {:.0}", d.free_gb, d.total_gb).into(),
            full: (1.0 - d.free_gb / d.total_gb.max(0.1)) as f32,
            used: Path::new(&s.clips_dir).starts_with(&d.root),
        })));
        ui.set_noise(s.mic_noise_suppression);
        ui.set_sort(s.auto_sort_by_game);
        ui.set_notify(s.toast_notifications);
        ui.set_hello(s.game_hello);
        let does = |k: &str| WINDOWS_KEYS.iter().position(|w| *w == k).unwrap_or(0) as i32;
        ui.set_print_key(does(&s.print_key));
        ui.set_snip_key(does(&s.snip_key));
        ui.set_sound(s.ui_sounds);
        ui.set_preview(s.hover_preview);
        ui.set_track(s.track_pc_time);
        ui.set_startup(starts_with_windows());
        ui.set_run_as_admin(s.run_as_admin);
        ui.set_is_admin(smc_win::admin::is_elevated());
        ui.set_explorer(in_explorer_menu());
        ui.set_crashed(self.crash_note().is_some());

        let best = self.pc.recommended_preset();
        ui.set_presets(model(PRESETS.iter().zip(ABOUT).map(|(p, about)| Preset {
            name: p.label.into(),
            spec: format!("{}p · {} fps", p.height, p.fps).into(),
            size: format!("≈ {:.0} MB per minute", p.mb_per_minute()).into(),
            about: about.into(),
            recommended: p.key == best,
            used: p.key == q.key,
        })));
        ui.set_own_used(c.quality == CUSTOM);
        ui.set_now(
            format!("Now: {}{}p at {} fps  ·  a 3 minute clip is about {:.0} MB", if c.quality == CUSTOM { "your own quality, " } else { "" }, q.height, q.fps, q.mb_per_minute() * 3.0).into(),
        );
        let on = c.slots.iter().filter(|x| x.enabled).map(|x| match shown(&x.hotkey) {
            k if k.is_empty() => clock(x.seconds),
            k => format!("{} ({k})", clock(x.seconds)),
        });
        ui.set_replay(format!("Buttons: {}", on.collect::<Vec<_>>().join("   ·   ")).into());
        ui.set_tracks_full(s.audio_tracks.len() >= MAX_AUDIO_TRACKS);
        let total = s.audio_tracks.len();
        for (row, track) in s.audio_tracks.iter().enumerate() {
            let icon = match &track.kind {
                TrackKind::App { path, .. } => self.app_icon(path),
                _ => None,
            };
            let v = Volume {
                name: track.kind.label().into(),
                percent: track.percent.min(100) as i32,
                muted: track.muted,
                builtin: track.kind.is_builtin(),
                glyph: track_glyph(&track.kind).into(),
                has_icon: icon.is_some(),
                icon: icon.unwrap_or_default(),
                can_up: row > 0,
                can_down: row + 1 < total,
            };
            if row == self.prefs.volumes.row_count() {
                self.prefs.volumes.push(v);
            } else if self.prefs.volumes.row_data(row).as_ref() != Some(&v) {
                self.prefs.volumes.set_row_data(row, v);
            }
        }
        while self.prefs.volumes.row_count() > total {
            self.prefs.volumes.remove(self.prefs.volumes.row_count() - 1);
        }
        drop(s);
        self.show_mics();
        self.show_shot_keys();
    }

    fn app_icon(&self, path: &str) -> Option<Image> {
        if path.is_empty() {
            return None;
        }
        let mut cache = self.prefs.app_icons.borrow_mut();
        if let Some(cached) = cache.get(path) {
            return cached.clone();
        }
        let img = load_icon(path);
        cache.insert(path.to_string(), img.clone());
        img
    }

    fn refresh_audio_apps(&self) {
        let ui = self.ui.global::<Prefs>();
        ui.set_audio_apps_loading(true);
        let excludes = merged_excludes(&self.settings.borrow().audio_exclude_exes);
        std::thread::spawn(move || {
            let found = apps::active_audio_apps(&excludes);
            on_ui(move |a| {
                a.ui.global::<Prefs>().set_audio_apps_loading(false);
                // Backfill icon paths for any manually typed app tracks that are now running.
                let mut backfilled = false;
                {
                    let mut s = a.settings.borrow_mut();
                    for t in &mut s.audio_tracks {
                        if let TrackKind::App { exe, path, .. } = &mut t.kind {
                            if path.is_empty() {
                                if let Some(seen) = found.iter().find(|x| x.exe == *exe) {
                                    *path = seen.path.clone();
                                    backfilled = true;
                                }
                            }
                        }
                    }
                }
                if backfilled {
                    a.save();
                    a.show_prefs();
                }
                a.prefs.audio_apps.replace(found);
                a.show_audio_apps();
            });
        });
    }

    fn show_audio_apps(&self) {
        let existing: Vec<String> = self
            .settings
            .borrow()
            .audio_tracks
            .iter()
            .filter_map(|t| t.kind.app_exe().map(str::to_string))
            .collect();
        let filtered: Vec<AudioApp> = self
            .prefs
            .audio_apps
            .borrow()
            .iter()
            .filter(|app| !existing.contains(&app.exe))
            .cloned()
            .collect();
        let rows: Vec<AudioAppRow> = filtered
            .iter()
            .map(|app| {
                let icon = self.app_icon(&app.path);
                AudioAppRow {
                    exe: app.exe.as_str().into(),
                    name: app.name.as_str().into(),
                    has_icon: icon.is_some(),
                    icon: icon.unwrap_or_default(),
                }
            })
            .collect();
        self.prefs.audio_apps.replace(filtered);
        self.ui.global::<Prefs>().set_audio_apps(model(rows));
    }

    fn insert_app_track(&self, track: AudioTrack) {
        let Some(exe) = track.kind.app_exe().map(str::to_string) else { return };
        if exe.is_empty() || exe == "smc.exe" {
            return self.toast(Kind::Problem, "Invalid app name", "Type a program name like spotify.exe");
        }
        {
            let s = self.settings.borrow();
            if s.audio_tracks.len() >= MAX_AUDIO_TRACKS {
                return self.toast(Kind::Info, "Maximum tracks reached", "Remove a custom track before adding another");
            }
            if s.audio_tracks.iter().any(|t| t.kind.app_exe() == Some(exe.as_str())) {
                return self.toast(Kind::Info, "Already a track", &format!("{} already has its own track", track.kind.label()));
            }
        }
        if !self.may_restart() {
            return;
        }
        self.change(|s| {
            // Insert before "Other apps" when it's at the end so catch-all stays naturally last.
            let pos = s
                .audio_tracks
                .iter()
                .position(|t| t.kind == TrackKind::Other)
                .unwrap_or(s.audio_tracks.len());
            s.audio_tracks.insert(pos, track);
        });
        self.show_audio_apps();
    }

    fn add_app_track(&self, row: usize) {
        let Some(app) = self.prefs.audio_apps.borrow().get(row).cloned() else { return };
        self.insert_app_track(AudioTrack::app(&app.exe, app.name, app.path));
    }

    fn add_manual_track(&self, raw: &str) {
        let exe = normalize_exe(raw);
        if exe.is_empty() {
            return;
        }
        let known = self.prefs.audio_apps.borrow().iter().find(|a| a.exe == exe).cloned();
        let (name, path) = match known {
            Some(a) => (a.name, a.path),
            None => (smc_core::stats::app_name(&exe), String::new()),
        };
        self.insert_app_track(AudioTrack::app(&exe, name, path));
    }

    fn move_track(&self, row: usize, delta: i32) {
        let len = self.settings.borrow().audio_tracks.len();
        let Some(target) = row.checked_add_signed(delta as isize) else { return };
        if row >= len || target >= len || !self.may_restart() {
            return;
        }
        self.change(|s| s.audio_tracks.swap(row, target));
    }

    fn remove_track(&self, row: usize) {
        {
            let s = self.settings.borrow();
            let Some(t) = s.audio_tracks.get(row) else { return };
            if t.kind.is_builtin() {
                return;
            }
        }
        if !self.may_restart() {
            return;
        }
        self.change(|s| {
            if row < s.audio_tracks.len() && !s.audio_tracks[row].kind.is_builtin() {
                s.audio_tracks.remove(row);
            }
        });
        self.refresh_audio_apps();
    }

    /// Open "More options" with the quality that is in use.
    fn open_own(&self) {
        let ui = self.ui.global::<Prefs>();
        let q = Custom::from(self.settings.borrow().core_config().picture());
        let at = |all: &[u32], v: u32| all.iter().position(|x| *x == v).unwrap_or(1) as i32;
        ui.set_own_height(at(&HEIGHTS, q.height));
        ui.set_own_fps(at(&FPS, q.fps));
        ui.set_own_encoder(self.encoders().iter().position(|e| *e == q.encoder).unwrap_or(0) as i32);
        ui.set_own_file(i32::from(q.mkv));
        ui.set_own_sound(at(&AUDIO_KBPS, q.audio_kbps));
        ui.set_own_bitrate(q.bitrate_kbps.to_string().into());
        self.show_own_size();
    }

    /// In the order of the page.
    fn encoders(&self) -> &'static [Encoder] {
        if self.pc.card != Card::Other { &[Encoder::Nvenc, Encoder::Hevc, Encoder::Av1, Encoder::X264] } else { &[Encoder::X264] }
    }

    /// The choices under "More options". None: the bitrate is not a number.
    fn own(&self) -> Option<Custom> {
        let ui = self.ui.global::<Prefs>();
        let own = Custom {
            height: usize::try_from(ui.get_own_height()).ok().and_then(|i| HEIGHTS.get(i).copied())?,
            fps: usize::try_from(ui.get_own_fps()).ok().and_then(|i| FPS.get(i).copied())?,
            encoder: usize::try_from(ui.get_own_encoder()).ok().and_then(|i| self.encoders().get(i).copied())?,
            mkv: ui.get_own_file() == 1,
            bitrate_kbps: ui.get_own_bitrate().trim().parse().ok()?,
            audio_kbps: usize::try_from(ui.get_own_sound()).ok().and_then(|i| AUDIO_KBPS.get(i).copied())?,
        };
        Some(own.sanitize())
    }

    fn show_own_size(&self) {
        let text = match self.own() {
            None => "Type a number, for example 10000".into(),
            Some(o) => {
                let mb = o.preset().mb_per_minute();
                let heavy = o.encoder == Encoder::X264 && (o.height > 1080 || o.fps > 60);
                let note = if heavy { "  ·  heavy for the processor, games may stutter" } else { "" };
                self.ui.global::<Prefs>().set_own_note(match o.encoder {
                    Encoder::Nvenc => "Best choice: plays everywhere",
                    Encoder::Hevc => "Sharper. Discord may not play it",
                    Encoder::Av1 => "Sharpest. RTX 40 card or newer",
                    Encoder::X264 => "For PCs whose graphics card can not do it",
                }.into());
                format!("about {mb:.0} MB per minute, {:.0} MB for a 3 minute clip{note}", mb * 3.0)
            }
        };
        self.ui.global::<Prefs>().set_own_size(text.into());
    }

    fn use_own(&self) {
        let Some(own) = self.own() else {
            return self.toast(Kind::Problem, "Not saved", "The bitrate must be a number, for example 10000");
        };
        if self.may_restart() {
            self.change(|s| edit(s, |c| (c.quality, c.custom) = (CUSTOM.into(), own)));
            self.open_own();
            self.toast(Kind::Done, "Quality saved", "Recordings and replays use it from now on");
        }
    }

    /// Change settings, save them, and let everything know.
    pub(crate) fn change(&self, f: impl FnOnce(&mut Settings)) {
        f(&mut self.settings.borrow_mut());
        self.save();
        self.ui.global::<Prefs>().set_problem("".into());
        self.show_prefs();
        self.refresh_status();
        self.apply_to_recorder();
    }

    /// Some settings restart the recorder, which would end a recording.
    pub(crate) fn may_restart(&self) -> bool {
        let free = self.recording_since.get().is_none();
        if !free {
            self.toast(Kind::Info, "Stop the recording first", "This setting restarts the recorder");
        }
        free
    }

    fn change_slots(&self, f: impl FnOnce(&mut Vec<Slot>)) {
        self.change(|s| edit(s, |c| f(&mut c.slots)));
    }

    fn slots(&self) -> Vec<Slot> {
        self.settings.borrow().core_config().slots
    }

    fn switch_slot(&self, i: usize) {
        let slots = self.slots();
        let Some(slot) = slots.get(i) else { return };
        if slot.enabled && slots.iter().filter(|x| x.enabled).count() == 1 {
            return self.toast(Kind::Info, "One button must stay on", "");
        }
        self.change_slots(|v| {
            if let Some(s) = v.get_mut(i) {
                s.enabled = !s.enabled;
            }
        });
    }

    fn type_length(&self, i: usize, text: &str) {
        let slots = self.slots();
        let Some(slot) = slots.get(i) else { return };
        if text == clock(slot.seconds) {
            return;
        }
        match parse_length(text) {
            Some(secs) => self.change_slots(|v| {
                if let Some(s) = v.get_mut(i) {
                    s.seconds = secs;
                }
            }),
            None => {
                self.toast(Kind::Problem, "That is not a length", "Type minutes:seconds, from 0:05 to 60:00");
                self.show_prefs(); // back to what it was
            }
        }
    }

    fn type_second_length(&self, text: &str) {
        let cur = self.settings.borrow().second_monitor_seconds.clamp(5, 3600) as u32;
        if text == clock(cur) {
            return;
        }
        match parse_length(text) {
            Some(secs) => self.change(|s| s.second_monitor_seconds = i64::from(secs)),
            None => {
                self.toast(Kind::Problem, "That is not a length", "Type minutes:seconds, from 0:05 to 60:00");
                self.show_prefs();
            }
        }
    }

    fn listen(&self, id: i32) {
        let ui = self.ui.global::<Prefs>();
        if ui.get_listening() == id {
            return self.stop_recording();
        }
        ui.set_problem("".into());
        self.prefs.wants_talk.set(false);
        match self.hear(move |a, keys| a.keys_heard(id, keys)) {
            Ok(()) => ui.set_listening(id),
            Err(e) => ui.set_problem(e.into()),
        }
    }

    fn keys_heard(&self, id: i32, keys: &str) {
        let mut s = self.settings.borrow().clone();
        match set_shortcut(&mut s, id, keys) {
            Ok(()) => {
                if id == TALK && self.prefs.wants_talk.take() {
                    edit(&mut s, |c| c.mic_mode = MicMode::PushToTalk);
                }
                self.change(|old| *old = s);
            }
            Err(e) => self.ui.global::<Prefs>().set_problem(e.into()),
        }
    }

    fn pick_talk(&self, push: bool) {
        if push && self.settings.borrow().hotkey_mic_ptt.is_empty() {
            self.listen(TALK);
            self.prefs.wants_talk.set(true);
            return self.toast(Kind::Info, "Press the key you want to hold", "Esc cancels");
        }
        self.change(|s| edit(s, |c| c.mic_mode = if push { MicMode::PushToTalk } else { MicMode::Always }));
    }

    pub(crate) fn pick_folder(&self, done: impl FnOnce(&App, PathBuf) + Send + 'static) {
        self.dialog_open(true);
        let start = PathBuf::from(&self.settings.borrow().clips_dir);
        let opened = smc_win::folder::pick(&start, |picked| {
            on_ui(move |a| {
                a.dialog_open(false);
                match picked {
                    Ok(Some(dir)) => done(a, dir),
                    Ok(None) => {}
                    Err(e) => a.toast(Kind::Problem, "This folder can not be used", &e.message()),
                }
            })
        });
        if let Err(e) = opened {
            self.dialog_open(false);
            self.toast(Kind::Problem, "Can not open the folder window", &e.to_string());
        }
    }

    /// Which drives there are can change while SMC runs. An unplugged or sleeping one is slow to answer.
    fn find_drives(&self) {
        std::thread::spawn(|| {
            let all = drives();
            on_ui(move |a| {
                if a.prefs.drives.replace(all.clone()) != all {
                    a.show_prefs();
                }
            });
        });
    }

    /// New clips go to another drive.
    fn pick_drive(&self, i: usize) {
        let Some(root) = self.prefs.drives.borrow().get(i).map(|d| d.root.clone()) else { return };
        let usual = default_clips_dir();
        if !Path::new(&self.settings.borrow().clips_dir).starts_with(&root) {
            self.save_clips_in(if usual.starts_with(&root) { usual } else { root });
        }
    }

    /// Tell how many clips a folder brought: none at all looks like a fault.
    fn count_clips(&self, dirs: Vec<PathBuf>) {
        std::thread::spawn(move || {
            let count: usize = dirs.iter().filter_map(|d| library::count(d).ok()).sum();
            on_ui(move |a| match count {
                0 => a.toast(Kind::Info, "No videos in it", "SMC looked inside and found none"),
                1 => a.toast(Kind::Done, "Added to the Gallery", "1 clip"),
                n => a.toast(Kind::Done, "Added to the Gallery", &format!("{n} clips")),
            });
        });
    }

    fn save_clips_in(&self, dir: PathBuf) {
        let dir = not_the_drive(dir);
        let old = PathBuf::from(&self.settings.borrow().clips_dir);
        if dir == old || !self.may_restart() {
            return;
        }
        if let Err(e) = check_folder(&dir) {
            return self.ui.global::<Prefs>().set_problem(format!("SMC can not save in {}: {e}", dir.display()).into());
        }
        // The clips made so far must not vanish from the Gallery.
        let keep = old.is_dir() && !old.starts_with(&dir);
        self.change(|s| {
            let (old, new) = (old.to_string_lossy().into_owned(), dir.to_string_lossy().into_owned());
            s.library_folders.retain(|f| *f != new);
            if keep && !s.library_folders.contains(&old) {
                s.library_folders.push(old);
            }
            s.clips_dir = new;
        });
        self.toast(Kind::Done, "New clips go to the new folder", if keep { "The old folder stays in the Gallery" } else { "" });
        self.find_clips();
    }

    /// The Gallery also shows what is inside a folder, so one that lies in another adds nothing.
    fn add_folders(&self, dirs: &[PathBuf]) {
        let mut all: Vec<PathBuf> = {
            let s = self.settings.borrow();
            std::iter::once(&s.clips_dir).chain(&s.library_folders).map(PathBuf::from).collect()
        };
        let known = all.len();
        if let Some((d, e)) = dirs.iter().find_map(|d| Some((d, std::fs::read_dir(d).err()?))) {
            let why = match e.kind() {
                std::io::ErrorKind::PermissionDenied => "Windows does not let SMC look into it".to_string(),
                _ => e.to_string(),
            };
            return self.toast(Kind::Problem, &format!("{} can not be opened", d.display()), &why);
        }
        let mut sorted = dirs.to_vec();
        sorted.sort_by_key(|d| d.components().count());
        for d in sorted {
            if !all.iter().any(|a| d.starts_with(a)) {
                all.push(d);
            }
        }
        let new = all.split_off(known);
        if new.is_empty() {
            let inside = dirs.first().and_then(|d| all.iter().find(|a| d.starts_with(a)));
            let inside = inside.map(|a| format!("Everything in {} is", a.display())).unwrap_or_default();
            self.find_clips();
            return self.toast(Kind::Info, "Already in the Gallery", &inside);
        }
        self.prefs.found.borrow_mut().retain(|f| !new.iter().any(|n| f.0.path.starts_with(n)));
        self.show_found();
        if self.prefs.found.borrow().is_empty() {
            self.ui.global::<Prefs>().set_search_text("".into());
        }
        self.change(|s| s.library_folders.extend(new.iter().map(|d| d.to_string_lossy().into_owned())));
        self.find_clips();
        self.count_clips(new);
    }

    /// Once: before 3.1 the search also offered the folders of games, with their menus and trailers.
    pub(crate) fn sort_out_games(&self) {
        if self.settings.borrow().games_sorted_out {
            return;
        }
        let folders = self.settings.borrow().library_folders.clone();
        std::thread::spawn(move || {
            let bad: Vec<String> = folders.into_iter().filter(|f| belongs_to_program(Path::new(f))).collect();
            on_ui(move |a| {
                a.change(|s| {
                    s.games_sorted_out = true;
                    s.library_folders.retain(|f| !bad.contains(f));
                });
                if !bad.is_empty() {
                    let what = if bad.len() == 1 { "1 folder".into() } else { format!("{} folders", bad.len()) };
                    a.toast(Kind::Info, "The Gallery is tidied up", &format!("{what} of games held no clips of yours"));
                    a.find_clips();
                }
            });
        });
    }

    /// The folders with a tick.
    fn add_found(&self) {
        let dirs: Vec<PathBuf> = self.prefs.found.borrow().iter().filter(|f| f.1).map(|f| f.0.path.clone()).collect();
        if !dirs.is_empty() {
            self.add_folders(&dirs);
        }
    }

    fn find_folders(&self) {
        let ui = self.ui.global::<Prefs>();
        ui.set_searching(true);
        ui.set_search_text("Looking through your drives. This can take up to a minute…".into());
        self.prefs.found.borrow_mut().clear();
        self.show_found();
        let s = self.settings.borrow();
        let known: Vec<PathBuf> = std::iter::once(&s.clips_dir).chain(&s.library_folders).map(PathBuf::from).collect();
        std::thread::spawn(move || {
            let drives: Vec<PathBuf> = drives().into_iter().map(|d| d.root).collect();
            let names: Vec<String> = drives.iter().map(|d| d.to_string_lossy().trim_end_matches('\\').to_string()).collect();
            let found = find(&smc_win::folder::usual(), &drives, &known);
            on_ui(move |a| {
                let ui = a.ui.global::<Prefs>();
                ui.set_searching(false);
                let where_ = names.join(", ");
                let text = if found.is_empty() {
                    format!("Looked through {where_}: no other folders with clips.")
                } else {
                    format!("Folders with videos on {where_}. Tick the ones you want in the Gallery, then press Add.")
                };
                ui.set_search_text(text.into());
                a.prefs.found.replace(found.into_iter().map(|f| (f, false)).collect());
                a.show_found();
            });
        });
    }

    fn show_found(&self) {
        let (ui, found) = (self.ui.global::<Prefs>(), self.prefs.found.borrow());
        ui.set_found(model(found.iter().map(|(f, picked)| FolderRow {
            path: f.path.to_string_lossy().as_ref().into(),
            sub: format!("{} video{} · {}", f.clips, if f.clips == 1 { "" } else { "s" }, size_text(f.bytes)).into(),
            picked: *picked,
        })));
        ui.set_found_picked(found.iter().filter(|f| f.1).count() as i32);
    }

    /// What the card in this PC means for recording.
    pub(crate) fn engine_advice(&self) -> &'static str {
        match self.pc.card {
            Card::Nvidia => "You have an NVIDIA card: SMC's engine uses its encoder directly, so your game hardly notices. Recommended.",
            Card::Amd => "You have an AMD card: SMC's engine uses its encoder, so your game hardly notices. Recommended.",
            Card::Intel => "You have Intel graphics: SMC's engine uses its encoder (Quick Sync). Recommended.",
            Card::Other => "Your graphics card brings no encoder, so your processor does the work. Choose the quality \"Light\".",
        }
    }

    pub(crate) fn open_page(&self, page: i32) {
        if self.ui.global::<Player>().get_open() {
            return self.try_leave(crate::player::LeaveAction::OpenPage(page));
        }
        if self.ui.get_page() != page {
            self.go(page);
        }
    }

    pub(crate) fn connect_prefs(&self) {
        let p = self.ui.global::<Prefs>();
        p.set_volumes(self.prefs.volumes.clone().into());
        p.set_quick(model(QUICK.iter().map(|q| SharedString::from(clock(*q)))));
        p.set_version(format!("SMC {}", crate::update::VERSION).into());
        p.on_open_crash(|| {
            with_app(|a| {
                if a.crash_note().is_some_and(|f| smc_win::files::show_in_explorer(&f).is_ok()) {
                    a.hide_window();
                }
            })
        });
        let pc = &self.pc;
        let gpu = if pc.gpu.is_empty() { "no graphics card found" } else { &pc.gpu };
        p.set_pc(
            format!(
                "Your PC: {gpu} ({:.1} GB video memory), {:.1} GB RAM.  {} fits it best.",
                pc.vram_gb,
                pc.ram_gb,
                preset(pc.recommended_preset()).label
            )
            .into(),
        );

        p.on_close(|| with_app(|a| a.go(-1)));
        p.on_open_tab(|i| {
            with_app(|a| {
                a.stop_recording();
                let ui = a.ui.global::<Prefs>();
                ui.set_problem("".into());
                a.find_drives();
                ui.set_tab(i);
                a.open_page(SETTINGS_PAGE);
            })
        });
        p.on_open_capture(|| with_app(|a| a.open_page(CAPTURE_PAGE)));
        p.on_pick_windows_key(|snip, i| {
            let Some(&key) = usize::try_from(i).ok().and_then(|i| WINDOWS_KEYS.get(i)) else { return };
            with_app(|a| {
                a.change(|s| *(if snip { &mut s.snip_key } else { &mut s.print_key }) = key.into());
                a.show_shot_keys();
            })
        });
        p.on_pick_capture(|i| {
            let Some(&cap) = usize::try_from(i).ok().and_then(|i| CAPTURES.get(i)) else { return };
            with_app(|a| {
                if a.may_restart() {
                    a.change(|s| edit(s, |c| c.capture = cap));
                }
            })
        });
        p.on_pick_preset(|i| {
            let Some(pr) = usize::try_from(i).ok().and_then(|i| PRESETS.get(i)) else { return };
            with_app(|a| {
                if a.may_restart() {
                    a.change(|s| s.quality_preset = pr.key.into());
                }
            })
        });
        let encoders: &[&str] = if self.pc.card != Card::Other { &["H.264", "HEVC", "AV1", "Processor"] } else { &["Processor"] };
        p.set_own_encoders(model(encoders.iter().map(|e| SharedString::from(*e))));
        p.on_open_own(|| with_app(App::open_own));
        p.on_own_changed(|| with_app(App::show_own_size));
        p.on_use_own(|| with_app(App::use_own));
        p.on_switch_button(|id| {
            let Ok(idx) = usize::try_from(id - SLOT) else { return };
            with_app(|a| a.switch_slot(idx));
        });
        p.on_set_time(|id, text| {
            let Ok(idx) = usize::try_from(id - SLOT) else { return };
            with_app(|a| a.type_length(idx, &text));
        });
        p.on_quick_time(|id, i| {
            let (Ok(idx), Some(&secs)) = (usize::try_from(id - SLOT), usize::try_from(i).ok().and_then(|i| QUICK.get(i))) else {
                return;
            };
            with_app(|a| {
                a.change_slots(|v| {
                    if let Some(slot) = v.get_mut(idx) {
                        slot.seconds = secs;
                    }
                })
            })
        });
        p.on_set_second_time(|text| with_app(|a| a.type_second_length(&text)));
        p.on_quick_second_time(|i| {
            let Some(&secs) = usize::try_from(i).ok().and_then(|i| QUICK.get(i)) else { return };
            with_app(|a| a.change(|s| s.second_monitor_seconds = i64::from(secs)));
        });
        p.on_make_primary(|id| {
            let Ok(idx) = usize::try_from(id - SLOT) else { return };
            with_app(|a| {
                a.change_slots(|v| {
                    if idx >= v.len() {
                        return;
                    }
                    for (i, x) in v.iter_mut().enumerate() {
                        x.primary = i == idx;
                        x.enabled |= x.primary;
                    }
                })
            })
        });
        p.on_remove_button(|id| {
            let Ok(idx) = usize::try_from(id - SLOT) else { return };
            with_app(|a| {
                a.stop_recording();
                a.change_slots(|v| {
                    if idx < v.len() && v.len() > 1 {
                        v.remove(idx);
                        if !v.iter().any(|x| x.enabled) {
                            if let Some(first) = v.first_mut() {
                                first.enabled = true;
                            }
                        }
                    }
                })
            })
        });
        p.on_add_button(|| {
            with_app(|a| {
                let (have, all) = (a.slots(), usual_for(&a.settings.borrow()));
                // One of the usual five that is not there yet.
                let new = all.iter().find(|u| !have.iter().any(|h| h.seconds == u.seconds)).or(all.first());
                let key = all.iter().map(|u| &u.hotkey).find(|k| !have.iter().any(|h| h.hotkey == **k)).cloned();
                let new = Slot::new(new.map_or(120, |u| u.seconds), &key.unwrap_or_default());
                a.change_slots(|v| v.push(new));
            })
        });
        p.on_usual_buttons(|| {
            with_app(|a| {
                a.stop_recording();
                let new = usual_for(&a.settings.borrow());
                a.change_slots(|v| *v = new);
            })
        });
        p.on_listen(|id| with_app(|a| a.listen(id)));
        p.on_clear(|id| {
            with_app(|a| {
                a.stop_recording();
                a.keys_heard(id, "");
            })
        });
        p.on_pick_mic(|i| {
            with_app(|a| {
                let label = a.ui.global::<Prefs>().get_mics().row_data(i as usize).unwrap_or_default();
                let choice = mic::choice_for_label(&label, &a.mics.borrow());
                if let Some(choice) = choice {
                    a.change(|s| edit(s, |c| c.mic_device = choice));
                }
            })
        });
        p.on_refresh_mics(|| with_app(App::find_mics));
        p.on_pick_talk(|i| with_app(|a| a.pick_talk(i == 1)));
        p.on_pick_drive(|i| with_app(|a| a.pick_drive(i as usize)));
        p.on_browse(|| with_app(|a| a.pick_folder(App::save_clips_in)));
        p.on_add_folder(|| with_app(|a| a.pick_folder(|a, dir| a.add_folders(&[dir]))));
        p.on_remove_folder(|i| {
            let Ok(idx) = usize::try_from(i) else { return };
            with_app(|a| {
                a.change(|s| {
                    if idx < s.library_folders.len() {
                        s.library_folders.remove(idx);
                    }
                });
                a.find_clips();
            })
        });
        p.on_find_folders(|| with_app(App::find_folders));
        p.on_pick_all(|on| {
            with_app(|a| {
                a.prefs.found.borrow_mut().iter_mut().for_each(|f| f.1 = on);
                a.show_found();
            })
        });
        p.on_close_found(|| {
            with_app(|a| {
                a.prefs.found.borrow_mut().clear();
                a.show_found();
                a.ui.global::<Prefs>().set_search_text("".into());
            })
        });
        p.on_add_picked(|| with_app(App::add_found));
        p.on_pick_found(|i| {
            let Ok(idx) = usize::try_from(i) else { return };
            with_app(|a| {
                let ui = a.ui.global::<Prefs>();
                let mut found = a.prefs.found.borrow_mut();
                let Some(f) = found.get_mut(idx) else { return };
                f.1 = !f.1;
                if let Some(row) = ui.get_found().row_data(idx) {
                    ui.get_found().set_row_data(idx, FolderRow { picked: f.1, ..row });
                }
                ui.set_found_picked(found.iter().filter(|f| f.1).count() as i32);
            })
        });
        p.on_switch(|which| {
            with_app(|a| {
                if which == 13 {
                    let on = !a.settings.borrow().run_as_admin;
                    a.set_run_as_admin(on);
                    return;
                }
                if matches!(which, 0 | 9) && !a.may_restart() {
                    return;
                }
                // Windows keeps these two; the settings only remember the wish.
                match which {
                    5 => a.start_with_windows(!starts_with_windows()),
                    6 => a.show_in_explorer_menu(!in_explorer_menu()),
                    _ => {}
                }
                a.change(|s| {
                    let v = match which {
                        0 => &mut s.mic_noise_suppression,
                        1 => &mut s.auto_sort_by_game,
                        2 => &mut s.toast_notifications,
                        3 => &mut s.ui_sounds,
                        7 => &mut s.hover_preview,
                        8 => &mut s.follow_mouse_monitor,
                        9 => &mut s.own_engine,
                        10 => &mut s.game_hello,
                        11 => &mut s.copy_shots,
                        12 => &mut s.second_monitor_replay,
                        5 => return s.run_on_startup = starts_with_windows(),
                        6 => return s.open_files_with_smc = in_explorer_menu(),
                        _ => &mut s.track_pc_time,
                    };
                    *v = !*v;
                });
                a.show_usage();
            })
        });
        p.on_volume(|row, percent| {
            with_app(|a| {
                let mut s = a.settings.borrow_mut();
                if let Some(t) = s.audio_tracks.get_mut(row as usize) {
                    t.percent = percent.clamp(0, 100) as u32;
                }
                drop(s);
                a.show_prefs();
            })
        });
        p.on_volume_done(|| with_app(|a| a.change(|_| ())));
        p.on_mute(|row| {
            with_app(|a| {
                a.change(|s| {
                    if let Some(t) = s.audio_tracks.get_mut(row as usize) {
                        t.muted = !t.muted;
                    }
                })
            })
        });
        p.on_move_track(|row, delta| with_app(|a| a.move_track(row as usize, delta)));
        p.on_remove_track(|row| with_app(|a| a.remove_track(row as usize)));
        p.on_refresh_audio_apps(|| with_app(App::refresh_audio_apps));
        p.on_add_app_track(|row| with_app(|a| a.add_app_track(row as usize)));
        p.on_add_manual_track(|text| with_app(|a| a.add_manual_track(&text)));
        p.on_leave(|| with_app(App::ask_leave));
        p.on_restart_as_admin(|| with_app(App::restart_as_admin));
        p.on_setup(|| with_app(App::open_setup));
        p.on_open_data(|| with_app(|a| a.open_in_explorer(&a.data)));
        p.on_pick_theme(|i| {
            with_app(|a| {
                a.show_theme(i as usize);
                a.settings.borrow_mut().theme_id = a.look_at(i as usize).id;
                a.save();
            })
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_never_share_keys() {
        let mut s = Settings::default();
        assert_eq!(set_shortcut(&mut s, RECORD, "alt+1").unwrap_err(), "ALT + 1 is already used for the 30 sec replay");
        assert_eq!(set_shortcut(&mut s, SLOT, "alt+z").unwrap_err(), "ALT + Z is already used for opening SMC");
        set_shortcut(&mut s, SLOT, "mouse4").unwrap();
        set_shortcut(&mut s, RECORD, "alt+1").unwrap();
        assert_eq!((s.replay_slots[0].hotkey.as_str(), s.hotkey_record.as_str()), ("mouse4", "alt+1"));
        assert_eq!(set_shortcut(&mut s, LAST_CLIP, "alt+m").unwrap_err(), "ALT + M is already used for marking a moment");
        set_shortcut(&mut s, OPEN, "f9").unwrap();
        set_shortcut(&mut s, OPEN, "").unwrap();
        assert_eq!(s.hotkey_overlay, "alt+z", "SMC must stay reachable");
        set_shortcut(&mut s, SECOND_SAVE, "f8").unwrap();
        assert_eq!(set_shortcut(&mut s, SECOND_TOGGLE, "f8").unwrap_err(), "F8 is already used for saving the second screen replay");
        set_shortcut(&mut s, SECOND_TOGGLE, "ctrl+f8").unwrap();
        assert_eq!((s.hotkey_second_monitor_save.as_str(), s.hotkey_second_monitor_toggle.as_str()), ("f8", "ctrl+f8"));
    }

    #[test]
    fn no_key_no_push_to_talk() {
        let mut s = Settings::default();
        set_shortcut(&mut s, TALK, "v").unwrap();
        s.mic_mode = "ptt".into();
        set_shortcut(&mut s, TALK, "").unwrap();
        assert_eq!((s.mic_mode.as_str(), s.hotkey_mic_ptt.as_str()), ("always", ""));
    }

    #[test]
    fn usual_buttons_respect_high_id_shortcuts() {
        let mut s = Settings::default();
        // Free alt+1 from replay slot 0, assign it to SECOND_SAVE (id = 25 > SLOT).
        set_shortcut(&mut s, SLOT, "").unwrap();
        set_shortcut(&mut s, SECOND_SAVE, "alt+1").unwrap();
        let restored = usual_for(&s);
        assert!(
            restored.iter().all(|slot| !slot.hotkey.eq_ignore_ascii_case("alt+1")),
            "usual_for must not collide with shortcuts whose ID >= SLOT: {restored:?}"
        );
    }
}
