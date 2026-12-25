//! The SMC window. All rules live in the other crates; this one shows them and passes clicks on.

mod answers;
mod bar;
mod bring;
mod cloud;
mod community;
mod deleted;
mod dock;
pub mod draft;
mod feedback;
mod gallery;
mod lists;
mod phone;
mod pick;
mod places;
mod player;
mod preview;
mod python;
mod prefs;
mod recording;
mod share;
mod shots;
mod start;
mod studio;
mod system;
mod update;
mod report;
mod usage;

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use slint::{Color, ComponentHandle, Model, ModelRc, SharedString, VecModel};
use smc_audio::mic::{self, MicInfo, MicSource};
use smc_core::config::{MicMode, PRESETS};
use smc_core::replay::label;
use smc_core::theme::{after, Palette, Rgb};
use smc_recorder::Recorder;
use smc_store::Settings;
use smc_win::pc::{self, PcInfo};
use smc_win::notice::Notices;
use smc_win::record::ShortcutRecorder;
use smc_win::Tray;

use draft::{check_folder, length_name, not_the_drive, shown, Draft};

pub use recording::{quit_from_anywhere, show_from_anywhere};
pub use python::replace_python;
pub use system::{note_crashes, remove_from_windows, want_video};

slint::include_modules!();

const TOAST_TIME: Duration = Duration::from_millis(3500);
/// With a button to press.
const LONG_TOAST: Duration = Duration::from_millis(7000);
const TOAST_FADE: Duration = Duration::from_millis(200);
const LOW_DISK_GB: f64 = 20.0;
const MAX_TOASTS: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Info = 0,
    Done = 1,
    Problem = 2,
    Recording = 3,
    Saving = 4,
    Mic = 5,
}

/// The button of a message.
pub(crate) enum Press {
    Open(PathBuf),
    /// Bring deleted clips back.
    Undo(Vec<PathBuf>),
}

pub struct App {
    pub ui: AppWindow,
    path: PathBuf,
    settings: RefCell<Settings>,
    pc: PcInfo,
    draft: RefCell<Draft>,
    mics: RefCell<Vec<MicInfo>>,
    recorder: RefCell<Option<ShortcutRecorder>>,
    toasts: Rc<VecModel<ToastData>>,
    next_toast: Cell<i32>,
    /// What the buttons of the messages do.
    presses: RefCell<HashMap<i32, Press>>,
    /// The clip of the last message over a game, and when that came.
    notice_clip: RefCell<Option<(PathBuf, Instant)>>,
    /// Games that were told their keys, and when they were seen last.
    greeted: RefCell<HashMap<String, Instant>>,
    /// The folder of the settings file; the recorder keeps its own files there too.
    data: PathBuf,
    capture: RefCell<Option<Recorder>>,
    notices: RefCell<Option<Notices>>,
    /// Once the icon is there, closing the window only hides it.
    tray: RefCell<Option<Tray>>,
    recording_since: Cell<Option<Instant>>,
    clock: slint::Timer,
    gallery: gallery::Gallery,
    viewer: player::Viewer,
    bar: bar::Bar,
    preview: preview::Preview,
    places: RefCell<places::Places>,
    dock: dock::Dock,
    prefs: prefs::Page,
    usage: usage::Tracker,
    share: share::Page,
    shots: shots::Page,
    pick: pick::Pick,
    updates: update::Updates,
    deleted: deleted::Page,
    bring: bring::Bring,
    talk: feedback::Talk,
    answers: answers::Answers,
    studio: studio::Studio,
    community: community::Community,
    phone: phone::Phone,
    /// Changes whenever waiting for a shortcut begins or ends.
    listening: Cell<u32>,
}

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

/// Run something on the window's thread, from any thread.
fn on_ui(f: impl FnOnce(&App) + Send + 'static) {
    // An error means the window is already gone; then nobody needs the result.
    let _ = slint::invoke_from_event_loop(move || with_app(f));
}

fn with_app(f: impl FnOnce(&App)) {
    let app = APP.with_borrow(|a| a.clone());
    if let Some(app) = app {
        f(&app);
    }
}

/// ffmpeg, next to the program or where Windows looks for programs.
fn tools() -> Option<smc_media::Tools> {
    let here = std::env::current_exe().ok().and_then(|p| p.parent().map(PathBuf::from)).unwrap_or_default();
    smc_media::Tools::locate(&here)
}

fn color(Rgb(r, g, b): Rgb) -> Color {
    Color::from_rgb_u8(r, g, b)
}

fn model<T: Clone + 'static>(items: impl IntoIterator<Item = T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from_iter(items))
}

/// Give a window the colours of a theme.
pub(crate) fn paint(t: &Theme, p: &Palette) {
    t.set_bg_base(color(p.bg_base));
    t.set_bg_sidebar(color(p.bg_sidebar));
    t.set_bg_surface(color(p.bg_surface));
    t.set_bg_elevated(color(p.bg_elevated));
    t.set_bg_hover(color(p.bg_hover));
    t.set_border(color(p.border));
    t.set_accent(color(p.accent));
    t.set_accent_hover(color(p.accent_hover));
    t.set_accent_secondary(color(p.accent_secondary));
    t.set_accent_soft(color(p.accent_soft));
    // Words never vanish in what they stand on, whatever colours somebody chose.
    let l = p.legible();
    t.set_text_primary(color(l.text));
    t.set_text_secondary(color(l.quiet));
    t.set_accent_ink(color(l.accent));
    t.set_soft_ink(color(l.on_soft));
    t.set_second_ink(color(l.on_second));
    t.set_soft_panel(color(l.panel));
    t.set_panel_ink(color(l.on_panel));
    t.set_accent_text(color(l.on_accent));
    t.set_danger(color(l.danger));
    t.set_warn(color(l.warn));
    t.set_good(color(l.good));
    t.set_light(p.light);
    t.set_wave_played(color(p.wave_played));
    t.set_wave_unplayed(color(p.wave_unplayed));
    t.set_timeline_bg(color(p.timeline_bg));
    t.set_card(color(p.card));
    t.set_button(color(p.button));
    t.set_stops(model(studio::page_colors(p)));
    t.set_angle(f32::from(p.angle));
    t.set_side_stops(model(studio::side_colors(p)));
    t.set_side_angle(f32::from(p.side_angle));
}

impl App {
    /// Build the window from the settings file. Shows Welcome Setup if it was never finished.
    pub fn new(path: PathBuf) -> Result<Rc<App>, slint::PlatformError> {
        let loaded = Settings::load(&path);
        let ui = AppWindow::new()?;
        let pc = PcInfo::detect();
        let toasts = Rc::new(VecModel::default());
        ui.set_toasts(toasts.clone().into());
        let app = Rc::new(App {
            draft: RefCell::new(Draft::new(&loaded.settings, pc.recommended_preset())),
            settings: RefCell::new(loaded.settings),
            ui,
            data: path.parent().unwrap_or(Path::new("")).to_path_buf(),
            capture: RefCell::default(),
            notices: RefCell::default(),
            tray: RefCell::default(),
            recording_since: Cell::default(),
            clock: slint::Timer::default(),
            gallery: gallery::Gallery::new(path.parent().unwrap_or(Path::new(""))),
            viewer: player::Viewer::new(path.parent().unwrap_or(Path::new(""))),
            bar: bar::Bar::default(),
            preview: preview::Preview::default(),
            places: RefCell::default(),
            dock: dock::Dock::default(),
            prefs: prefs::Page::default(),
            usage: usage::Tracker::new(path.parent().unwrap_or(Path::new(""))),
            share: share::Page::new(path.parent().unwrap_or(Path::new(""))),
            shots: shots::Page::default(),
            pick: pick::Pick::default(),
            updates: update::Updates::default(),
            deleted: deleted::Page::default(),
            bring: bring::Bring::default(),
            talk: feedback::Talk::default(),
            answers: answers::Answers::default(),
            studio: studio::Studio::default(),
            community: Default::default(),
            phone: phone::Phone::default(),
            listening: Cell::default(),
            pc,
            mics: RefCell::default(),
            recorder: RefCell::default(),
            toasts,
            next_toast: Cell::new(0),
            presses: RefCell::default(),
            notice_clip: RefCell::default(),
            greeted: RefCell::default(),
            path,
        });
        APP.set(Some(app.clone()));
        app.connect();
        app.connect_preview();
        app.ui.on_toast_action(|id| {
            with_app(|a| {
                let press = a.presses.borrow_mut().remove(&id);
                if let Some((row, _)) = a.find_toast(id) {
                    a.toasts.remove(row);
                }
                match press {
                    Some(Press::Open(c)) => a.open_made(&c),
                    Some(Press::Undo(list)) => a.undo_delete(list),
                    None => {}
                }
            })
        });

        app.gather_looks();
        app.show_theme(app.saved_theme());
        app.refresh_status();
        app.show_prefs();
        app.show_usage();
        app.show_sharing();
        app.show_shots();
        app.find_clouds();
        app.sort_out_games();
        if loaded.recovered {
            app.toast(Kind::Problem, "Your settings file was damaged", "A copy was kept");
        }
        if app.settings.borrow().setup_completed {
            app.find_mics();
        } else {
            app.open_setup();
        }
        Ok(app)
    }

    /// A short message in the corner; it leaves by itself.
    pub fn toast(&self, kind: Kind, title: &str, text: &str) {
        self.toast_with(kind, title, text, None);
    }

    pub(crate) fn toast_with(&self, kind: Kind, title: &str, text: &str, press: Option<Press>) {
        if kind == Kind::Problem {
            self.note_problem(title, text);
        }
        let id = self.next_toast.get();
        self.next_toast.set(id + 1);
        // The picture of the player would cover the second one.
        let most = if self.ui.global::<Player>().get_open() { 1 } else { MAX_TOASTS };
        while self.toasts.row_count() >= most {
            self.toasts.remove(0);
        }
        let word = match press {
            Some(Press::Open(_)) => "Open",
            Some(Press::Undo(_)) => "Undo",
            None => "",
        };
        self.toasts.push(ToastData { id, kind: kind as i32, title: title.into(), text: text.into(), action: word.into(), leaving: false });
        let long = press.is_some();
        if let Some(p) = press {
            self.presses.borrow_mut().insert(id, p);
        }
        slint::Timer::single_shot(if long { LONG_TOAST } else { TOAST_TIME }, move || {
            with_app(|a| {
                if let Some((row, t)) = a.find_toast(id) {
                    a.toasts.set_row_data(row, ToastData { leaving: true, ..t });
                }
            });
            slint::Timer::single_shot(TOAST_FADE, move || {
                with_app(|a| {
                    a.presses.borrow_mut().remove(&id);
                    if let Some((row, _)) = a.find_toast(id) {
                        a.toasts.remove(row);
                    }
                })
            });
        });
    }

    /// Something lies over the page. Moving pictures are windows of their own and would stand in front of it.
    pub(crate) fn covered(&self) -> bool {
        self.ui.global::<Ask>().get_open()
            || self.ui.global::<Setup>().get_open()
            || self.ui.global::<Phone>().get_open()
            || self.ui.global::<Studio>().get_open()
            || self.ui.get_menu_for() >= 0
    }

    fn find_toast(&self, id: i32) -> Option<(usize, ToastData)> {
        self.toasts.iter().enumerate().find(|(_, t)| t.id == id)
    }

    fn save(&self) -> bool {
        let result = self.settings.borrow().save(&self.path);
        if let Err(e) = &result {
            self.toast(Kind::Problem, "Settings were not saved", &e.to_string());
        }
        result.is_ok()
    }

    fn saved_theme(&self) -> usize {
        self.find_look(after(&self.settings.borrow().theme_id)).unwrap_or(0)
    }

    fn show_theme(&self, index: usize) {
        paint(&self.ui.global(), &self.look_at(index));
        self.ui.global::<Setup>().set_theme(index as i32);
    }

    fn refresh_status(&self) {
        let s = self.settings.borrow();
        let c = s.core_config();
        let q = c.picture();
        self.ui.set_st_quality(format!("{} · {}p · {} fps", q.label, q.height, q.fps).into());
        let talk = c.mic_mode == MicMode::PushToTalk;
        self.ui.set_push_to_talk(talk);
        self.ui.set_st_mic(if talk { "Mic · Push-to-talk" } else { "Mic · Always" }.into());
        let free = pc::free_gb(Path::new(&s.clips_dir));
        let low = free.is_some_and(|g| g < LOW_DISK_GB);
        self.ui.set_disk_low(low);
        self.ui.set_st_disk(free.map(|g| format!("{g:.0} GB free")).unwrap_or_default().into());

        let on: Vec<_> = c.slots.iter().filter(|x| x.enabled).collect();
        let Some(main) = on.iter().find(|x| x.primary).or(on.first()) else { return };
        let (time, keys) = (label(main.seconds), shown(&main.hotkey));
        let mut sub = format!("Last {time}");
        if !keys.is_empty() {
            sub += &format!(" · {keys}");
        }
        if on.len() > 1 {
            sub += &format!(" · +{} more", on.len() - 1);
        }
        self.ui.set_replay_sub(sub.into());
        self.ui.set_st_replay(if on.len() > 1 { format!("{} buttons", on.len()) } else { time.clone() }.into());
        self.ui.set_st_save(format!("Save last {time}   {keys}").trim_end().into());
    }

    /// Asking Windows for the microphones can take a moment, so it never blocks the window.
    fn find_mics(&self) {
        std::thread::spawn(|| {
            let found = smc_win::WasapiMics.list();
            on_ui(move |a| {
                *a.mics.borrow_mut() = found;
                a.show_mics();
            });
        });
    }

    // ---------------------------------------------------------------------- Welcome Setup

    pub fn open_setup(&self) {
        let s = self.settings.borrow();
        let best = self.pc.recommended_preset();
        let d = Draft::new(&s, best);
        let gpu = if self.pc.gpu.is_empty() { "No graphics card found" } else { &self.pc.gpu };
        let setup = self.ui.global::<Setup>();
        setup.set_cancellable(s.setup_completed);
        setup.set_pc(format!("{gpu} · {:.0} GB RAM. Better quality means bigger files.", self.pc.ram_gb).into());
        setup.set_qualities(model(PRESETS.iter().map(|p| Choice {
            title: p.label.into(),
            sub: format!("{} × {} · {} fps · about {:.0} MB per minute", p.width, p.height, p.fps, p.mb_per_minute())
                .into(),
            recommended: p.key == best,
        })));
        setup.set_times(model(prefs::QUICK.iter().map(|q| SharedString::from(prefs::clock(*q)))));
        self.show_replays(&d);
        setup.set_quality(d.quality as i32);
        setup.set_capture(d.capture as i32);
        setup.set_follow(d.follow);
        setup.set_push_to_talk(d.push_to_talk);
        setup.set_problem("".into());
        setup.set_sort(d.sort);
        setup.set_sound(d.sound);
        setup.set_explorer(d.explorer);
        setup.set_startup(d.startup);
        setup.set_step(0);
        setup.set_look_tab(0);
        setup.set_look_used(-1);
        self.show_shortcuts(&d);
        let folder = d.folder.clone();
        self.draft.replace(d);
        self.set_clips_folder(folder);
        self.show_mics();
        setup.set_engine(self.engine_advice().into());
        setup.set_has_behind(false);
        setup.set_open(true);
        if self.ui.global::<Player>().get_open() {
            self.stop_watching();
        }
        self.ui.set_page(0); // the app behind it shows its best side
        self.fit();
        self.find_mics();
        self.blur_soon();
    }

    fn show_replays(&self, d: &Draft) {
        let setup = self.ui.global::<Setup>();
        let main = d.main();
        setup.set_replays(model(d.slots.iter().enumerate().map(|(i, x)| Replay {
            time: prefs::clock(x.seconds).into(),
            keys: shown(if i == main { &d.shortcuts[draft::REPLAY] } else { &x.hotkey }).into(),
            on: x.enabled,
        })));
        let longest = smc_core::replay::buffer_seconds(&d.slots) - 1;
        setup.set_replay_note(format!(
            "Click a button to turn it on or off. SMC is smart about it: it only keeps what your longest button needs, now the last {}, and nothing else.",
            length_name(longest)
        ).into());
    }

    fn show_shortcuts(&self, d: &Draft) {
        const ROWS: [(&str, &str); 5] = [
            ("Start / stop recording", "Record a full session"),
            ("Save instant replay", "Saves the moment that just happened"),
            ("Screenshot of a part", "Choose a part of the screen, and draw on it"),
            ("Screenshot of the whole screen", "Copied at once, so you can paste it"),
            ("Mic push-to-talk key", "Hold it to be heard in your clips"),
        ];
        let rows = ROWS.iter().zip(&d.shortcuts);
        self.ui.global::<Setup>().set_shortcuts(model(rows.map(|((title, sub), keys)| Shortcut {
            title: (*title).into(),
            sub: (*sub).into(),
            value: shown(keys).into(),
        })));
    }

    fn show_mics(&self) {
        let mics = self.mics.borrow();
        let setup = self.ui.global::<Setup>();
        setup.set_mics(model(mic::labels(&mics).into_iter().map(SharedString::from)));
        setup.set_mic(mic::label_for_choice(&self.draft.borrow().mic, &mics).into());
        let prefs = self.ui.global::<Prefs>();
        prefs.set_mics(setup.get_mics());
        prefs.set_mic(mic::label_for_choice(&self.settings.borrow().core_config().mic_device, &mics).into());
    }

    fn set_shortcut(&self, which: usize, keys: &str) {
        let mut d = self.draft.borrow_mut();
        let setup = self.ui.global::<Setup>();
        d.push_to_talk = setup.get_push_to_talk();
        setup.set_problem(d.set_shortcut(which, keys).err().unwrap_or_default().into());
        setup.set_push_to_talk(d.push_to_talk);
        self.show_shortcuts(&d);
        self.show_replays(&d);
    }

    fn record_shortcut(&self, which: usize) {
        let setup = self.ui.global::<Setup>();
        setup.set_problem("".into());
        match self.hear(move |a, keys| a.set_shortcut(which, keys)) {
            Ok(()) => setup.set_listening(which as i32),
            Err(e) => setup.set_problem(e.into()),
        }
    }

    /// Wait for a key combination; at most one place listens. `heard` is not called if the user
    /// cancels or something else stops it.
    fn hear(&self, heard: impl Fn(&App, &str) + Send + Sync + 'static) -> Result<(), String> {
        self.stop_recording();
        let mine = self.listening.get();
        let heard = std::sync::Arc::new(heard);
        let started = ShortcutRecorder::start(move |got| {
            let heard = heard.clone();
            on_ui(move |a| {
                if a.listening.get() != mine {
                    return; // stopped between the key press and now
                }
                a.stop_recording();
                if let Some(keys) = got.and_then(|h| h.to_setting()) {
                    heard(a, &keys);
                }
            })
        });
        let r = started.map_err(|e| format!("Can not listen for keys: {e}"))?;
        // Otherwise pressing the old shortcut here would also save a clip.
        self.pause_keys(true);
        self.recorder.replace(Some(r));
        Ok(())
    }

    pub(crate) fn stop_recording(&self) {
        self.listening.set(self.listening.get() + 1);
        if self.recorder.take().is_some() {
            self.pause_keys(false);
        }
        self.ui.global::<Setup>().set_listening(-1);
        self.ui.global::<Prefs>().set_listening(-1);
    }

    /// The folder chosen in Welcome Setup; it counts once Finish is pressed.
    pub fn set_clips_folder(&self, dir: PathBuf) {
        let setup = self.ui.global::<Setup>();
        setup.set_folder(dir.to_string_lossy().as_ref().into());
        setup.set_folder_problem("".into());
        self.draft.borrow_mut().folder = dir;
    }

    fn finish_setup(&self) {
        let setup = self.ui.global::<Setup>();
        let mut d = self.draft.borrow_mut();
        if let Err(e) = check_folder(&d.folder) {
            setup.set_folder_problem(format!("SMC can not save here: {e}").into());
            return;
        }
        d.theme = self.look_at(setup.get_theme() as usize).id;
        d.quality = setup.get_quality() as usize;
        d.capture = setup.get_capture() as usize;
        d.follow = setup.get_follow();
        d.push_to_talk = setup.get_push_to_talk();
        d.sort = setup.get_sort();
        d.sound = setup.get_sound();
        d.explorer = setup.get_explorer();
        d.startup = setup.get_startup();
        let first = !self.settings.borrow().setup_completed;
        d.apply(&mut self.settings.borrow_mut());
        let (startup, explorer) = (d.startup, d.explorer);
        if self.save() {
            drop(d);
            if self.is_real() {
                self.start_with_windows(startup);
                self.show_in_explorer_menu(explorer);
            }
            setup.set_open(false);
            self.fit();
            self.refresh_status();
            self.show_prefs();
            self.find_clips();
            self.apply_to_recorder();
            self.play_intro(first);
        }
    }

    // ---------------------------------------------------------------------- wiring

    fn connect(&self) {
        // The callbacks look the app up instead of holding it, so no reference cycle keeps it alive.
        let setup = self.ui.global::<Setup>();
        self.connect_start();
        setup.on_pick_theme(|i| {
            with_app(|a| {
                a.show_theme(i as usize);
                a.ui.global::<Setup>().set_look_used(-1);
                a.blur_behind();
                a.blur_soon(); // some colours need a moment to change
            })
        });
        setup.on_switch_replay(|i| {
            with_app(|a| {
                let mut d = a.draft.borrow_mut();
                if !d.switch_slot(i as usize) {
                    a.toast(Kind::Info, "One button must stay on", "");
                }
                a.show_replays(&d);
            })
        });
        setup.on_replay_time(|i, q| {
            let (Ok(si), Some(&secs)) = (usize::try_from(i), usize::try_from(q).ok().and_then(|q| prefs::QUICK.get(q))) else {
                return;
            };
            with_app(|a| {
                let mut d = a.draft.borrow_mut();
                if let Some(slot) = d.slots.get_mut(si) {
                    slot.seconds = secs;
                    slot.enabled = true;
                }
                a.show_replays(&d);
            })
        });
        setup.on_record(|i| with_app(|a| a.record_shortcut(i as usize)));
        setup.on_clear(|i| with_app(|a| a.set_shortcut(i as usize, "")));
        setup.on_stop_recording(|| with_app(|a| a.stop_recording()));
        setup.on_pick_mic(|i| {
            with_app(|a| {
                let label = a.ui.global::<Setup>().get_mics().row_data(i as usize).unwrap_or_default();
                if let Some(choice) = mic::choice_for_label(&label, &a.mics.borrow()) {
                    a.draft.borrow_mut().mic = choice;
                }
                a.show_mics();
            })
        });
        setup.on_browse(|| {
            with_app(|a| {
                a.dialog_open(true);
                let opened = smc_win::folder::pick(&a.draft.borrow().folder, |picked| {
                    on_ui(move |a| {
                        a.dialog_open(false);
                        match picked {
                            Ok(Some(dir)) => a.set_clips_folder(not_the_drive(dir)),
                            Ok(None) => {}
                            Err(e) => a.toast(Kind::Problem, "This folder can not be used", &e.message()),
                        }
                    });
                });
                if let Err(e) = opened {
                    a.dialog_open(false);
                    a.toast(Kind::Problem, "Can not open the folder window", &e.to_string());
                }
            })
        });
        setup.on_finish(|| with_app(|a| a.finish_setup()));
        setup.on_cancel(|| {
            with_app(|a| {
                a.show_theme(a.saved_theme());
                a.ui.global::<Setup>().set_open(false);
                a.fit();
            })
        });

        self.ui.on_go(|page| {
            with_app(|a| {
                if a.ui.global::<Player>().get_open() {
                    return a.try_leave(player::LeaveAction::Go(page));
                }
                a.navigate_sidebar(page);
            })
        });
        self.ui.on_close_window(|| with_app(|a| a.close_window()));
        self.ui.on_switch_mic(|| with_app(|a| a.switch_mic()));
        self.connect_gallery();
        self.connect_shots();
        self.connect_player();
        self.connect_recording();
        self.connect_prefs();
        self.connect_usage();
        self.connect_sharing();
        self.connect_updates();
        self.connect_deleted();
        self.connect_lists();
        self.connect_bring();
        self.connect_feedback();
        self.connect_studio();
        self.connect_community();
        self.connect_phone();
    }

    pub(crate) fn navigate_sidebar(&self, page: i32) {
        self.stop_recording();
        self.close_studio();
        self.show_usage();
        if page == 2 {
            self.find_clouds();
        }
        let watching = self.ui.global::<Player>().get_open();
        if watching {
            self.stop_watching();
        }
        let (bin, bring) = (self.ui.global::<Deleted>().get_open(), self.ui.global::<Bring>().get_open());
        if bin || bring {
            self.open_deleted(false);
            self.open_bring(false);
            if page == 0 {
                return; // back to the clips
            }
        }
        // From the player, "Gallery" leads back to the clips instead of closing the page.
        if !(watching && page == 0 && self.ui.get_page() == 0) {
            self.go(page);
        }
    }

    fn open_in_explorer(&self, dir: &Path) {
        // Without the check Explorer would silently open Documents instead.
        if dir.is_dir() && std::process::Command::new("explorer").arg(dir).spawn().is_ok() {
            self.hide_window();
        } else {
            self.toast(Kind::Problem, "The folder can not be opened", &dir.to_string_lossy());
        }
    }

    /// Always record the microphone, or only while its key is held.
    fn switch_mic(&self) {
        {
            let mut s = self.settings.borrow_mut();
            let mut c = s.core_config();
            c.mic_mode = match c.mic_mode {
                MicMode::PushToTalk => MicMode::Always,
                MicMode::Always if c.hotkey_mic_ptt.is_empty() => {
                    return self.tell(Kind::Info, "Push-to-talk", "Choose its key in Settings, Microphone first");
                }
                MicMode::Always => MicMode::PushToTalk,
            };
            s.apply_core_config(&c.sanitize());
        }
        if self.save() {
            self.refresh_status();
            self.show_prefs();
            self.apply_to_recorder();
        }
    }

    /// `hidden`: start in the tray (only useful after `start_services`).
    pub fn run(&self, hidden: bool) -> Result<(), slint::PlatformError> {
        if !hidden || self.ui.global::<Setup>().get_open() {
            self.show_window();
        }
        self.open_wanted();
        let result = slint::run_event_loop_until_quit();
        self.rest_player();
        self.usage.stop();
        let _ = self.ui.hide();
        self.tray.take();
        if let Some(r) = self.capture.take() {
            r.stop(); // finishes the running recording and the last clips
        }
        self.run_installer();
        self.run_uninstaller();
        APP.take(); // while Slint is still alive
        result
    }
}

/// Draw with the CPU unless `SLINT_BACKEND` says otherwise: measured at 14 MB instead of 150-200 MB
/// with the GPU (ADR-001), and it leaves the graphics card to the game.
pub fn choose_renderer() -> Result<(), slint::PlatformError> {
    let b = slint::BackendSelector::new().backend_name("winit".into()).with_winit_window_attributes_hook(dock::looks);
    match std::env::var_os("SLINT_BACKEND") {
        Some(v) if v.to_string_lossy().contains("femtovg") => b.renderer_name("femtovg".into()),
        _ => b.renderer_name("software".into()),
    }
    .select()
}
