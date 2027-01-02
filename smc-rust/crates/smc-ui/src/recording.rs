//! The recorder as seen from the window: start it, show its state, pass buttons on, tell the user.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use slint::{ComponentHandle, TimerMode};
use smc_core::theme::Rgb;
use smc_recorder::{Event, Options, Phase, Recorder, State};
use smc_win::notice::{Message, Notices};
use smc_win::{MenuItem, Tray};

use crate::draft::{length_name, shot_keys, shown};
use crate::{on_ui, with_app, App, Kind, Press};

const ICON: &[u8] = include_bytes!("../../../../assets/smc.ico");

const MENU_OPEN: u32 = 1;
const MENU_SAVE: u32 = 2;
const MENU_RECORD: u32 = 3;
const MENU_QUIT: u32 = 4;

/// Bring the window to the front; callable from any thread.
pub fn show_from_anywhere() {
    on_ui(|a| {
        a.show_window();
        a.open_wanted();
    });
}

/// End SMC as if "Quit" was chosen; callable from any thread.
pub fn quit_from_anywhere() {
    let _ = slint::quit_event_loop();
}

/// Where OBS is: next to the program when installed, in the repository while developing.
fn find_engine() -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    let places = [
        std::env::var_os("SMC_ENGINE").map(PathBuf::from),
        exe.parent().map(|d| d.join("_engine").join("obs")),
        // While developing, see .cargo/config.toml. Empty in a release.
        option_env!("SMC_DEV_ENGINE").filter(|d| !d.is_empty()).map(PathBuf::from),
    ];
    let found = places.iter().flatten().find(|p| p.join("bin/64bit/obs64.exe").is_file());
    let dir = found.cloned().unwrap_or_else(|| exe.with_file_name("_engine").join("obs"));
    std::path::absolute(&dir).unwrap_or(dir) // also removes the ".."
}

fn menu(recording: bool) -> Vec<MenuItem> {
    vec![
        MenuItem::default(MENU_OPEN, "Open SMC"),
        MenuItem::action(MENU_SAVE, "Save instant replay"),
        MenuItem::action(MENU_RECORD, if recording { "Stop recording" } else { "Start recording" }),
        MenuItem::Separator,
        MenuItem::action(MENU_QUIT, "Quit"),
    ]
}

/// How long a message with a button stays, in ms, and how long the shortcut goes to its clip.
const CLIP_NOTICE: u32 = 6500;
/// How long after its start a game is told about, how long that stays, in ms, and after how long a game that was left
/// counts as started again.
const GREET_AFTER: Duration = Duration::from_secs(3);
const GREETING: u32 = 9000;
const AGAIN: Duration = Duration::from_secs(10);
const FRESH: Duration = Duration::from_millis(7200);

impl App {
    /// Tray icon, messages over games, and the recorder (once Welcome Setup is done).
    pub fn start_services(&self) {
        match Notices::start(false, || on_ui(App::open_from_notice)) {
            Ok(n) => drop(self.notices.replace(Some(n))),
            Err(e) => self.toast(Kind::Problem, "Messages over games do not work", &e.to_string()),
        }
        let icon = self.data.join("smc.ico");
        // Also when an update brought another one.
        if !std::fs::read(&icon).is_ok_and(|old| old == ICON) {
            let _ = std::fs::create_dir_all(&self.data).and_then(|()| std::fs::write(&icon, ICON));
        }
        let (tx, rx) = std::sync::mpsc::channel();
        match Tray::start(Some(icon), "SMC", menu(false), tx) {
            Ok(t) => {
                self.tray.replace(Some(t));
                std::thread::spawn(move || {
                    for id in rx {
                        on_ui(move |a| a.menu_picked(id));
                    }
                });
            }
            Err(e) => self.toast(Kind::Problem, "No tray icon", &e.to_string()),
        }
        self.offer_for_videos();
        self.sync_admin_autostart();
        self.show_usage();
        self.usage.start();
        self.tell_about_crash();
        self.start_updates();
        self.start_answers();
        self.start_community();
        self.wait_for_phone();
        self.count_days();
        self.show_prefs();
        if self.settings.borrow().setup_completed {
            self.apply_to_recorder();
        }
    }

    /// Not only looking at the window (examples/shots.rs).
    pub(crate) fn is_real(&self) -> bool {
        self.tray.borrow().is_some() || self.notices.borrow().is_some()
    }

    fn menu_picked(&self, id: u32) {
        match id {
            MENU_OPEN => self.show_window(),
            MENU_SAVE => self.with_recorder(Recorder::save),
            MENU_RECORD => self.with_recorder(Recorder::toggle_record),
            _ => {
                if self.has_unsaved_edits() {
                    self.show_window();
                    self.try_leave(crate::player::LeaveAction::Quit);
                } else {
                    let _ = slint::quit_event_loop();
                }
            }
        }
    }

    fn with_recorder(&self, f: impl FnOnce(&Recorder)) {
        match &*self.capture.borrow() {
            Some(r) => f(r),
            None => self.tell(Kind::Problem, "The recorder is off", "Finish Welcome Setup first"),
        }
    }

    /// A button on the phone.
    pub(crate) fn do_for_phone(&self, what: &str) {
        match what {
            "replay" => self.with_recorder(Recorder::save),
            "record" => self.with_recorder(Recorder::toggle_record),
            _ => self.shoot(false, self.ui.get_st_game().into()),
        }
    }

    pub(crate) fn pause_keys(&self, pause: bool) {
        if let Some(r) = &*self.capture.borrow() {
            r.pause_keys(pause);
        }
    }

    /// Start the recorder with the current settings, or give it the changed ones.
    pub(crate) fn apply_to_recorder(&self) {
        if !self.is_real() {
            return;
        }
        let o = Options::new(&self.settings.borrow(), &find_engine(), &self.data);
        let mut capture = self.capture.borrow_mut();
        if let Some(r) = &*capture {
            return r.configure(o);
        }
        self.ui.set_rec_phase(1);
        match Recorder::start(o, |e| on_ui(move |a| a.recorder_says(e))) {
            Ok(r) => *capture = Some(r),
            Err(e) => {
                self.ui.set_rec_phase(3);
                self.ui.set_rec_text(format!("It could not be started: {e}").into());
            }
        }
    }

    pub(crate) fn connect_recording(&self) {
        self.ui.on_save_replay(|| with_app(|a| a.with_recorder(Recorder::save)));
        self.ui.on_toggle_record(|| with_app(|a| a.with_recorder(Recorder::toggle_record)));
        self.ui.on_retry(|| with_app(|a| a.with_recorder(Recorder::retry)));
    }

    fn recorder_says(&self, e: Event) {
        match e {
            Event::State(s) => self.show_recorder(&s),
            Event::Saving { secs } => self.tell(Kind::Saving, "Saving replay", &format!("Last {}", length_name(secs))),
            Event::SavingSecond { secs } => self.tell(Kind::Saving, "Saving Screen 2 replay", &format!("Last {}", length_name(secs))),
            Event::RecordingStarted => {
                let keys = shown(&self.settings.borrow().hotkey_record);
                let how = if keys.is_empty() { "Stop it in SMC".into() } else { format!("{keys} stops it") };
                self.tell(Kind::Recording, "Recording", &how);
            }
            Event::Saved { clips, game, replay_secs, marks } => {
                self.add_marks(&marks);
                if self.settings.borrow().ui_sounds {
                    smc_win::sound::saved();
                }
                self.copy_new_clips(&clips, &game);
                let what = match (replay_secs, clips.len()) {
                    (Some(_), n) if n > 1 => format!("{game} · {n} clips"),
                    (Some(s), _) => format!("{game} · last {}", length_name(s)),
                    (None, _) => game,
                };
                let title = if replay_secs.is_some() { "Clip saved" } else { "Recording saved" };
                self.tell_about(Kind::Done, title, &what, clips.first().map(PathBuf::as_path));
                self.refresh_status();
                self.find_clips();
            }
            Event::Marked(true) => self.tell(Kind::Done, "★ Marked", "You will find this moment in the clip"),
            Event::Marked(false) => self.tell(Kind::Info, "Nothing to mark", "Replay is off and nothing is being recorded"),
            Event::OpenLast => match self.newest_clip() {
                Some(c) => self.open_made(&c.path),
                None => self.tell(Kind::Info, "No clips yet", ""),
            },
            Event::CopyLast => match self.newest_clip() {
                Some(c) => self.copy_whole(c),
                None => self.tell(Kind::Info, "No clips yet", ""),
            },
            Event::MuteMic => {
                self.change(|s| {
                    if let Some(m) = s.mic_track_mut() {
                        m.muted = !m.muted;
                    }
                });
                let muted = self.settings.borrow().mic_track().is_some_and(|m| m.muted);
                self.tell(Kind::Mic, if muted { "Microphone muted" } else { "Microphone on" }, if muted { "It is not recorded" } else { "It is recorded again" });
            }
            Event::SwitchFollow => {
                self.change(|s| s.follow_mouse_monitor = !s.follow_mouse_monitor);
                let on = self.settings.borrow().follow_mouse_monitor;
                self.tell(Kind::Info, if on { "Following the mouse" } else { "Main screen only" }, if on { "The screen the mouse is on is recorded" } else { "The mouse is not followed" });
            }
            Event::SwitchSecondMonitor => {
                if !self.settings.borrow().own_engine || !self.prefs.own.borrow().0 {
                    self.tell(Kind::Problem, "Second screen replay", "SMC's own engine must be running in Settings → Recording");
                    return;
                }
                let turning_on = !self.settings.borrow().second_monitor_replay;
                if turning_on && smc_win::monitor::all().len() < 2 {
                    self.tell(Kind::Problem, "Second screen replay", "No second screen found");
                    return;
                }
                self.change(|s| s.second_monitor_replay = turning_on);
                self.tell(
                    Kind::Info,
                    if turning_on { "Second screen replay on" } else { "Second screen replay off" },
                    if turning_on { "Your second monitor is now buffered in the background" } else { "Second monitor buffer stopped" },
                );
            }
            Event::Shoot { area, game } => self.shoot(area, game),
            Event::OpenLastShot => self.with_last_shot(|a, s| a.open_shot(&s.path)),
            Event::DrawOnLastShot => self.with_last_shot(App::draw_on),
            Event::LastToPhone => self.last_to_phone(),
            Event::Problem(p) => self.tell(Kind::Problem, "SMC", &p),
            // Right after "Clip saved" the shortcut goes to that clip.
            Event::Open if !self.ui.window().is_visible() && self.fresh_notice() => self.open_from_notice(),
            Event::Open => self.switch_window(),
            Event::SwitchMic => {
                let before = self.settings.borrow().mic_mode.clone();
                self.switch_mic();
                let now = self.settings.borrow().mic_mode.clone();
                if now != before {
                    self.tell(Kind::Mic, "Microphone", if now == "ptt" { "Only while you hold its key" } else { "Always recorded" });
                }
            }
        }
    }

    /// A game started: the keys that matter most, for those who do not know them yet. Not again while somebody
    /// only looks at something else for a moment.
    fn greet(&self, game: &str, ready: bool) {
        let old = self.ui.get_st_game();
        if !ready || (game.is_empty() && old.is_empty()) {
            return;
        }
        let mut seen = self.greeted.borrow_mut();
        if old != game && !old.is_empty() {
            seen.insert(old.into(), Instant::now());
        }
        if game.is_empty() || seen.get(game).is_some_and(|t| t.elapsed() < AGAIN) {
            return;
        }
        seen.insert(game.into(), Instant::now());
        let game = game.to_string();
        // The game shows its window first.
        slint::Timer::single_shot(GREET_AFTER, move || {
            with_app(|a| {
                if a.ui.get_st_game() == game.as_str() && a.settings.borrow().game_hello {
                    a.show_game_keys(&game);
                }
            })
        });
    }

    fn show_game_keys(&self, game: &str) {
        let s = self.settings.borrow();
        let c = s.core_config();
        let replay = self.ui.get_replay_on();
        let main = c.slots.iter().find(|x| x.primary && x.enabled).or(c.slots.iter().find(|x| x.enabled));
        let save = main.map(|x| (x.hotkey.as_str(), format!("Save the last {}", length_name(x.seconds)))).filter(|_| replay);
        let shots = shot_keys(&s);
        let all = [
            save.unwrap_or((&s.hotkey_replay_toggle, "Start instant replay".into())),
            (&s.hotkey_record, "Start / stop recording".into()),
            (shots[1].as_str(), "Screenshot".into()),
            (&s.hotkey_overlay, "Open SMC".into()),
        ];
        let keys: Vec<(String, String)> = all.into_iter().map(|(k, what)| (shown(k), what)).filter(|k| !k.0.is_empty()).collect();
        let text = if replay { "SMC is ready  ·  instant replay is on" } else { "SMC is ready  ·  instant replay is off" };
        self.notify(Message { keys, millis: GREETING, ..self.message(Kind::Info, game, text, None) });
        self.notice_clip.take();
    }

    fn show_recorder(&self, s: &State) {
        let (phase, text) = match &s.phase {
            Phase::Starting => (1, "This takes a few seconds"),
            Phase::Ready => (2, ""),
            Phase::Failed(why) => (3, why.as_str()),
        };
        self.ui.set_rec_phase(phase);
        self.ui.set_rec_text(text.into());
        self.ui.set_recording(s.recording.is_some());
        self.ui.set_replay_on(s.replay);
        self.greet(s.game.as_deref().unwrap_or_default(), s.phase == Phase::Ready);
        self.ui.set_st_game(s.game.as_deref().unwrap_or_default().into());
        self.recording_since.set(s.recording);
        self.usage.set_recording(s.recording.is_some());
        self.phone_recording(s.recording.is_some());
        let own = (s.own, s.why_not_own.clone().unwrap_or_else(|| s.how.clone()));
        let other = self.prefs.own.replace(own.clone()) != own;
        if (self.prefs.talking.replace(s.talking) != s.talking || other) && self.ui.window().is_visible() {
            self.show_prefs();
        }
        self.show_time();
        if s.recording.is_some() {
            self.clock.start(TimerMode::Repeated, Duration::from_millis(500), || with_app(App::show_time));
        } else {
            self.clock.stop();
        }
        if let Some(t) = &*self.tray.borrow() {
            t.set_menu(menu(s.recording.is_some()));
            t.set_tooltip(match (&s.phase, s.recording.is_some()) {
                (_, true) => "SMC: recording",
                (Phase::Ready, _) if s.replay => "SMC: instant replay is on",
                (Phase::Ready, _) => "SMC: instant replay is off",
                (Phase::Starting, _) => "SMC: starting",
                (Phase::Failed(_), _) => "SMC: the recorder stopped",
            });
        }
    }

    fn show_time(&self) {
        let s = self.recording_since.get().map_or(0, |t| t.elapsed().as_secs());
        let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
        self.ui.set_rec_time(if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }.into());
    }

    /// In the window if the user is looking at it, otherwise over whatever is on screen.
    pub(crate) fn tell(&self, kind: Kind, title: &str, text: &str) {
        self.tell_about(kind, title, text, None);
    }

    fn fresh_notice(&self) -> bool {
        self.notice_clip.borrow().as_ref().is_some_and(|c| c.1.elapsed() < FRESH)
    }

    /// The clip the message over the game told about.
    fn open_from_notice(&self) {
        let clip = self.notice_clip.take();
        if let Some((c, _)) = clip {
            self.open_made(&c);
        }
    }

    /// The picture is made a moment after the clip.
    pub(crate) fn picture_for_notice(&self) {
        if !self.fresh_notice() {
            return;
        }
        let path = self.notice_clip.borrow().as_ref().map(|c| c.0.clone());
        let thumb = self.all_clips().into_iter().find(|c| Some(&c.path) == path.as_ref()).and_then(|c| c.thumb);
        if let (Some(t), Some(n)) = (thumb, &*self.notices.borrow()) {
            n.picture(t);
        }
    }

    pub(crate) fn picture_for_shot(&self, shot: &Path, thumb: PathBuf) {
        let mine = self.notice_clip.borrow().as_ref().is_some_and(|c| c.0 == shot);
        if let (true, Some(n)) = (mine && self.fresh_notice(), &*self.notices.borrow()) {
            n.picture(thumb);
        }
    }

    /// With a button that opens `clip`, or a screenshot.
    pub(crate) fn tell_about(&self, kind: Kind, title: &str, text: &str, clip: Option<&Path>) {
        let here = smc_win::apps::foreground().is_some_and(|w| w.pid == std::process::id());
        // In full screen the clip would cover it.
        if here && self.ui.window().is_visible() && self.p().get_mode() == 0 {
            return self.toast_with(kind, title, text, clip.map(|c| Press::Open(c.to_path_buf())));
        }
        if kind == Kind::Problem {
            self.note_problem(title, text);
        }
        let s = self.settings.borrow();
        // Problems are always told: silence would look like a saved clip.
        if !s.toast_notifications && kind != Kind::Problem {
            return;
        }
        drop(s);
        self.notice_clip.replace(clip.map(|c| (c.to_path_buf(), Instant::now())));
        self.notify(self.message(kind, title, text, clip));
    }

    fn notify(&self, m: Message) {
        if let Some(n) = &*self.notices.borrow() {
            n.show(m);
        }
    }

    /// In the colours of the theme.
    fn message(&self, kind: Kind, title: &str, text: &str, clip: Option<&Path>) -> Message {
        let p = self.look();
        let rgb = |Rgb(r, g, b): Rgb| (r, g, b);
        let keys = shown(&self.settings.borrow().hotkey_overlay);
        Message {
                title: title.into(),
                text: text.into(),
                hint: if clip.is_some() && !keys.is_empty() { format!("{keys} opens it too") } else { String::new() },
                icon: match kind {
                    Kind::Info => '\u{E946}',
                    Kind::Done => '\u{E73E}',
                    Kind::Problem => '\u{E7BA}',
                    Kind::Recording => '\u{E7C8}',
                    Kind::Saving => '\u{E74E}',
                    Kind::Mic => '\u{E720}',
                },
                button: clip.map(|_| "Open".into()),
                ink: rgb(p.accent_text),
                accent: rgb(if matches!(kind, Kind::Problem | Kind::Recording) { p.danger } else { p.accent }),
                background: rgb(p.bg_elevated),
                foreground: rgb(p.text_primary),
                muted: rgb(p.text_secondary),
                millis: if clip.is_some() { CLIP_NOTICE } else if kind == Kind::Problem { 5000 } else { 2600 },
                keys: vec![],
        }
    }
}
