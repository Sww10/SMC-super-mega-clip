//! The Settings page and the Capture page. Every change is saved and given to the recorder at once.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use slint::{ComponentHandle, Model, SharedString, VecModel};
use smc_audio::mic;
use smc_core::config::{preset, Config, Custom, Encoder, MicMode, AUDIO_KBPS, CUSTOM, FPS, HEIGHTS, PRESETS};
use smc_core::hotkey::find_clash;
use smc_core::replay::{buffer_seconds, label, BUFFER_LIMIT, parse_length, Slot, MAX_SLOTS};
use smc_core::theme::themes;
use smc_media::folders::{find, Found};
use smc_media::library::size_text;
use smc_recorder::options::MIC_TRACK;
use smc_store::Settings;

use crate::draft::{check_folder, shown, CAPTURES};
use crate::system::{in_explorer_menu, starts_with_windows};
use crate::{model, on_ui, with_app, App, FolderRow, KeyGroup, KeyRow, Kind, Player, Prefs, Preset, ReplayButton, Volume};

const CAPTURE_PAGE: i32 = 1;
const SETTINGS_PAGE: i32 = 4;
const QUICK: [u32; 8] = [15, 30, 60, 90, 120, 180, 300, 600];
/// In the order of `Settings::audio_levels`.
const TRACKS: [&str; 4] = ["Game", "Discord", "Microphone", "Other apps"];
/// In the order the page shows them.
const TRACK_ORDER: [usize; 4] = [MIC_TRACK, 0, 1, 3];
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

fn edit(s: &mut Settings, f: impl FnOnce(&mut Config)) {
    let mut c = s.core_config();
    f(&mut c);
    s.apply_core_config(&c.sanitize());
}

/// "1:00", always with minutes, as it is typed.
fn clock(secs: u32) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

#[derive(Default)]
pub(crate) struct Page {
    /// Rows are changed in place, so that a slider is not replaced while it is dragged.
    volumes: Rc<VecModel<Volume>>,
    /// What the search found, and whether the user ticked it.
    found: RefCell<Vec<(Found, bool)>>,
    /// Push-to-talk was chosen before it had a key.
    wants_talk: Cell<bool>,
    pub talking: Cell<bool>,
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
        let longest = buffer_seconds(&c.slots) - 1;
        let mb = q.mb_per_minute() * f64::from(longest) / 60.0;
        ui.set_memory(if mb < f64::from(BUFFER_LIMIT) {
            format!("SMC keeps the last {} in memory (about {mb:.0} MB of RAM) so every button above is ready.", clock(longest))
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
        ui.set_shortcuts(model([
            group("Instant Replay", saves.chain([row(REPLAY_SWITCH, "Replay on / off", &s.hotkey_replay_toggle)]).collect()),
            group("Recording", vec![
                row(RECORD, "Start / stop recording", &s.hotkey_record),
                row(MARK, "Mark this moment with a ★", &s.hotkey_marker),
                row(FOLLOW, "Follow the mouse on / off", &s.hotkey_follow_mouse),
            ]),
            group("SMC and your clips", vec![
                row(OPEN, "Open / close SMC", &s.hotkey_overlay),
                row(LAST_CLIP, "Open the last clip", &s.hotkey_last_clip),
                row(COPY_CLIP, "Copy the last clip", &s.hotkey_copy_clip),
            ]),
            group("Microphone", vec![
                row(MIC_MUTE, "Mute / unmute", &s.hotkey_mic_mute),
                row(TALK, "Push-to-talk (hold)", &s.hotkey_mic_ptt),
                row(MIC_MODE, "Always on / push-to-talk", &s.hotkey_mic_mode),
            ]),
        ]));
        ui.set_follow(s.follow_mouse_monitor);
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
        ui.set_talk_text(
            match (s.audio_levels[MIC_TRACK].muted, push, talking) {
                (true, ..) => "Your microphone is muted on the Capture page.",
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
        ui.set_noise(s.mic_noise_suppression);
        ui.set_sort(s.auto_sort_by_game);
        ui.set_notify(s.toast_notifications);
        ui.set_sound(s.ui_sounds);
        ui.set_preview(s.hover_preview);
        ui.set_track(s.track_pc_time);
        ui.set_startup(starts_with_windows());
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
        for (row, track) in TRACK_ORDER.into_iter().enumerate() {
            let l = s.audio_levels[track];
            let v = Volume { name: TRACKS[track].into(), percent: l.percent as i32, muted: l.muted };
            if row == self.prefs.volumes.row_count() {
                self.prefs.volumes.push(v);
            } else if self.prefs.volumes.row_data(row).as_ref() != Some(&v) {
                self.prefs.volumes.set_row_data(row, v);
            }
        }
        drop(s);
        self.show_mics();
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
        if self.pc.nvidia { &[Encoder::Nvenc, Encoder::Hevc, Encoder::Av1, Encoder::X264] } else { &[Encoder::X264] }
    }

    /// The choices under "More options". None: the bitrate is not a number.
    fn own(&self) -> Option<Custom> {
        let ui = self.ui.global::<Prefs>();
        let own = Custom {
            height: HEIGHTS[ui.get_own_height() as usize],
            fps: FPS[ui.get_own_fps() as usize],
            encoder: self.encoders()[ui.get_own_encoder() as usize],
            mkv: ui.get_own_file() == 1,
            bitrate_kbps: ui.get_own_bitrate().trim().parse().ok()?,
            audio_kbps: AUDIO_KBPS[ui.get_own_sound() as usize],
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
                    Encoder::X264 => "For PCs without an NVIDIA card",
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
    fn may_restart(&self) -> bool {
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
        if slots[i].enabled && slots.iter().filter(|x| x.enabled).count() == 1 {
            return self.toast(Kind::Info, "One button must stay on", "");
        }
        self.change_slots(|v| v[i].enabled = !v[i].enabled);
    }

    fn type_length(&self, i: usize, text: &str) {
        let slots = self.slots();
        let Some(slot) = slots.get(i) else { return };
        if text == clock(slot.seconds) {
            return;
        }
        match parse_length(text) {
            Some(secs) => self.change_slots(|v| v[i].seconds = secs),
            None => {
                self.toast(Kind::Problem, "That is not a length", "Type minutes:seconds, from 0:05 to 60:00");
                self.show_prefs(); // back to what it was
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
                if let Some(dir) = picked {
                    done(a, dir);
                }
            })
        });
        if let Err(e) = opened {
            self.dialog_open(false);
            self.toast(Kind::Problem, "Can not open the folder window", &e.to_string());
        }
    }

    fn save_clips_in(&self, dir: PathBuf) {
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
        let mut dirs = dirs.to_vec();
        dirs.sort_by_key(|d| d.components().count());
        for d in dirs {
            if !all.iter().any(|a| d.starts_with(a)) {
                all.push(d);
            }
        }
        let new = all.split_off(known);
        if new.is_empty() {
            return self.toast(Kind::Info, "Already in the Gallery", "");
        }
        self.prefs.found.borrow_mut().retain(|f| !new.iter().any(|n| f.0.path.starts_with(n)));
        self.show_found();
        if self.prefs.found.borrow().is_empty() {
            self.ui.global::<Prefs>().set_search_text("".into());
        }
        let text = match &new[..] {
            [one] => one.to_string_lossy().into_owned(),
            more => format!("{} folders", more.len()),
        };
        self.change(|s| s.library_folders.extend(new.iter().map(|d| d.to_string_lossy().into_owned())));
        self.toast(Kind::Done, "Added to the Gallery", &text);
        self.find_clips();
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
        let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
        std::thread::spawn(move || {
            let found = find(&home, &known);
            on_ui(move |a| {
                let ui = a.ui.global::<Prefs>();
                ui.set_searching(false);
                let text = if found.is_empty() { "No other folders with clips were found." } else { "Folders with videos. Tick the ones you want in the Gallery, then press Add." };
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

    pub(crate) fn open_page(&self, page: i32) {
        if self.ui.global::<Player>().get_open() {
            self.stop_watching();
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
                ui.set_tab(i);
                a.open_page(SETTINGS_PAGE);
            })
        });
        p.on_open_capture(|| with_app(|a| a.open_page(CAPTURE_PAGE)));
        p.on_pick_capture(|i| {
            with_app(|a| {
                if a.may_restart() {
                    a.change(|s| edit(s, |c| c.capture = CAPTURES[i as usize]));
                }
            })
        });
        p.on_pick_preset(|i| {
            with_app(|a| {
                if a.may_restart() {
                    a.change(|s| s.quality_preset = PRESETS[i as usize].key.into());
                }
            })
        });
        let encoders: &[&str] = if self.pc.nvidia { &["NVIDIA H.264", "NVIDIA HEVC", "NVIDIA AV1", "Processor"] } else { &["Processor"] };
        p.set_own_encoders(model(encoders.iter().map(|e| SharedString::from(*e))));
        p.on_open_own(|| with_app(App::open_own));
        p.on_own_changed(|| with_app(App::show_own_size));
        p.on_use_own(|| with_app(App::use_own));
        p.on_switch_button(|id| with_app(|a| a.switch_slot((id - SLOT) as usize)));
        p.on_set_time(|id, text| with_app(|a| a.type_length((id - SLOT) as usize, &text)));
        p.on_quick_time(|id, i| with_app(|a| a.change_slots(|v| v[(id - SLOT) as usize].seconds = QUICK[i as usize])));
        p.on_make_primary(|id| {
            with_app(|a| {
                a.change_slots(|v| {
                    for (i, x) in v.iter_mut().enumerate() {
                        x.primary = i == (id - SLOT) as usize;
                        x.enabled |= x.primary;
                    }
                })
            })
        });
        p.on_remove_button(|id| {
            with_app(|a| {
                a.stop_recording();
                a.change_slots(|v| {
                    v.remove((id - SLOT) as usize);
                    if !v.iter().any(|x| x.enabled) {
                        v[0].enabled = true;
                    }
                })
            })
        });
        p.on_add_button(|| with_app(|a| a.change_slots(|v| v.push(Slot::new(120, "")))));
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
        p.on_browse(|| with_app(|a| a.pick_folder(App::save_clips_in)));
        p.on_add_folder(|| with_app(|a| a.pick_folder(|a, dir| a.add_folders(&[dir]))));
        p.on_remove_folder(|i| {
            with_app(|a| {
                a.change(|s| drop(s.library_folders.remove(i as usize)));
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
            with_app(|a| {
                let ui = a.ui.global::<Prefs>();
                let mut found = a.prefs.found.borrow_mut();
                let f = &mut found[i as usize];
                f.1 = !f.1;
                if let Some(row) = ui.get_found().row_data(i as usize) {
                    ui.get_found().set_row_data(i as usize, FolderRow { picked: f.1, ..row });
                }
                ui.set_found_picked(found.iter().filter(|f| f.1).count() as i32);
            })
        });
        p.on_switch(|which| {
            with_app(|a| {
                if which == 0 && !a.may_restart() {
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
                a.settings.borrow_mut().audio_levels[TRACK_ORDER[row as usize]].percent = percent.clamp(0, 100) as u32;
                a.show_prefs();
            })
        });
        p.on_volume_done(|| with_app(|a| a.change(|_| ())));
        p.on_mute(|row| {
            with_app(|a| {
                a.change(|s| {
                    let l = &mut s.audio_levels[TRACK_ORDER[row as usize]];
                    l.muted = !l.muted;
                })
            })
        });
        p.on_leave(|| with_app(App::ask_leave));
        p.on_setup(|| with_app(App::open_setup));
        p.on_open_data(|| with_app(|a| a.open_in_explorer(&a.data)));
        p.on_pick_theme(|i| {
            with_app(|a| {
                a.show_theme(i as usize);
                a.settings.borrow_mut().theme_id = themes()[i as usize].id.into();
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
        assert_eq!(set_shortcut(&mut s, RECORD, "alt+s").unwrap_err(), "ALT + S is already used for the 1:00 replay");
        assert_eq!(set_shortcut(&mut s, SLOT, "alt+z").unwrap_err(), "ALT + Z is already used for opening SMC");
        set_shortcut(&mut s, SLOT, "mouse4").unwrap();
        set_shortcut(&mut s, RECORD, "alt+s").unwrap();
        assert_eq!((s.replay_slots[0].hotkey.as_str(), s.hotkey_record.as_str()), ("mouse4", "alt+s"));
        assert_eq!(set_shortcut(&mut s, LAST_CLIP, "alt+m").unwrap_err(), "ALT + M is already used for marking a moment");
        set_shortcut(&mut s, OPEN, "f9").unwrap();
        set_shortcut(&mut s, OPEN, "").unwrap();
        assert_eq!(s.hotkey_overlay, "alt+z", "SMC must stay reachable");
    }

    #[test]
    fn no_key_no_push_to_talk() {
        let mut s = Settings::default();
        set_shortcut(&mut s, TALK, "v").unwrap();
        s.mic_mode = "ptt".into();
        set_shortcut(&mut s, TALK, "").unwrap();
        assert_eq!((s.mic_mode.as_str(), s.hotkey_mic_ptt.as_str()), ("always", ""));
    }
}
