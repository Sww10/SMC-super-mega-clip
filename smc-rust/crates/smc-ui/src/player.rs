//! The player page: one clip, its timeline, cutting and sound. Playing itself is in smc-player,
//! the rules for cuts in smc-core, making files in smc-media.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use slint::winit_030::WinitWindowAccessor;
use slint::{ComponentHandle, Image, Model, Rgba8Pixel, SharedPixelBuffer, SharedString, TimerMode};
use smc_core::cuts::{clock, Cuts, Edge};
use smc_core::sound::Heard;
use smc_json::{parse, to_string_pretty, Value};
use smc_media::edit::free_name;
use smc_media::library::{size_text, Clip};
use smc_media::timeline::{self, Timeline};
use smc_media::{shots, MediaError, Tools};
use smc_player::{Player as Engine, View};
use smc_win::{files, screen};

use crate::bar::{id_of, HEIGHT, LIFT};
use crate::gallery::{mixed_copy, COPIES};
use crate::{model, on_ui, tools, with_app, App, CutMark, Kind, Press, Player, MuteMark, SoundTrack, Stretch};

const SPEEDS: [f64; 4] = [0.5, 1.0, 1.5, 2.0];
/// What the recorder puts on the tracks, for files that do not say it.
const TRACKS: [&str; 4] = ["Game", "Discord", "Mic", "Other apps"];
/// Megabytes of the three limits of Discord, with some room.
const DISCORD: [(f64, &str); 3] = [(9.2, "10mb"), (23.5, "25mb"), (46.0, "50mb")];
const PICTURES: usize = 12;
const SIDE: u32 = 120;
const BARS: usize = 210;
/// A highlight is marked just after it happened.
const BEFORE_MARK: f64 = 1.5;
/// After a change of size the picture stays away until the page has its new layout.
const SETTLE: Duration = Duration::from_millis(130);
/// Within this time a second click makes it a double click; the first one does nothing for a part of it.
const TWICE: Duration = Duration::from_millis(480);
const TAP: Duration = Duration::from_millis(280);
/// How long the buttons in full screen stay after the mouse moved.
const BAR_TIME: Duration = Duration::from_millis(2200);

/// A sound track the way the user set it; `off` keeps the volume for later.
#[derive(Clone, Default)]
struct Track {
    heard: Heard,
    off: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Drag {
    Nothing,
    /// Moving through the clip; whether it was playing before.
    Time(bool),
    Edge(usize, Edge),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Say {
    Plain,
    Good,
    Problem,
    Working,
}

pub(crate) struct Viewer {
    clip: RefCell<Option<Clip>>,
    engine: RefCell<Option<Engine>>,
    /// Counts opened clips; pictures and waves of an earlier one are dropped.
    number: Cell<u64>,
    /// Where the clip was when the window was closed.
    resume: Cell<f64>,
    tick: slint::Timer,
    place: Cell<[f32; 4]>,
    view: Cell<View>,
    speed: Cell<usize>,
    cuts: RefCell<Cuts>,
    drag: Cell<Drag>,
    tracks: RefCell<Vec<Track>>,
    /// Full screen: where the mouse was, when it moved, and whether the buttons are shown.
    mouse: Cell<(i32, i32)>,
    moved: Cell<Option<Instant>>,
    bar: Cell<bool>,
    resized: Cell<Option<Instant>>,
    /// Waits whether a click on the picture becomes a double click.
    tap: slint::Timer,
    /// When the first click was.
    tapped: Cell<Option<Instant>>,
    said: Cell<u64>,
    marks: RefCell<Marks>,
}

impl Viewer {
    pub fn new(data: &Path) -> Viewer {
        Viewer {
            clip: RefCell::default(),
            engine: RefCell::default(),
            number: Cell::default(),
            resume: Cell::default(),
            tick: slint::Timer::default(),
            place: Cell::default(),
            view: Cell::default(),
            speed: Cell::new(1),
            cuts: RefCell::default(),
            drag: Cell::new(Drag::Nothing),
            tracks: RefCell::default(),
            mouse: Cell::default(),
            moved: Cell::default(),
            bar: Cell::new(true),
            resized: Cell::default(),
            tap: slint::Timer::default(),
            tapped: Cell::default(),
            said: Cell::default(),
            marks: RefCell::new(Marks::open(data.join("marks.json"))),
        }
    }
}

/// The highlights of all clips.
struct Marks {
    file: PathBuf,
    all: HashMap<String, Vec<f64>>,
}

impl Marks {
    fn open(file: PathBuf) -> Marks {
        let root = std::fs::read_to_string(&file).ok().and_then(|t| parse(&t).ok());
        let all = root.as_ref().and_then(Value::as_obj).unwrap_or_default().iter();
        let times = |v: &Value| v.as_arr().unwrap_or_default().iter().filter_map(Value::as_f64).collect();
        Marks { all: all.map(|(p, v)| (p.clone(), times(v))).collect(), file }
    }

    fn of(&self, clip: &Path) -> Vec<f64> {
        self.all.get(&*clip.to_string_lossy()).cloned().unwrap_or_default()
    }

    fn set(&mut self, clip: &Path, mut times: Vec<f64>) -> std::io::Result<()> {
        times.sort_by(f64::total_cmp);
        times.dedup_by(|a, b| (*a - *b).abs() < 0.2);
        let name = clip.to_string_lossy().into_owned();
        if times.is_empty() {
            self.all.remove(&name);
        } else {
            self.all.insert(name, times);
        }
        self.save()
    }

    fn save(&self) -> std::io::Result<()> {
        let list = |t: &Vec<f64>| Value::Arr(t.iter().map(|t| Value::Float(*t)).collect());
        let all = self.all.iter().map(|(p, t)| (p.clone(), list(t))).collect();
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = self.file.with_extension("tmp");
        std::fs::write(&tmp, to_string_pretty(&Value::Obj(all)))?;
        std::fs::rename(tmp, &self.file)
    }
}

/// "00:07"
fn time(t: f64) -> String {
    let c = clock(t);
    if c.len() == 4 { format!("0{c}") } else { c }
}

fn name(p: &Path) -> String {
    p.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// Another zoom, with the point under the mouse staying where it is (parts of the picture's size).
fn zoom_at(v: View, closer: bool, x: f64, y: f64) -> View {
    let zoom = (v.zoom * if closer { 1.2 } else { 1.0 / 1.2 }).clamp(1.0, 5.0);
    if zoom < 1.06 {
        return View::default();
    }
    let axis = |old: f64, at: f64| {
        let point = old * (1.0 - 1.0 / v.zoom) + at / v.zoom;
        ((point - at / zoom) / (1.0 - 1.0 / zoom)).clamp(0.0, 1.0)
    };
    View { zoom, x: axis(v.x, x), y: axis(v.y, y) }
}

impl App {
    pub(crate) fn p(&self) -> Player<'_> {
        self.ui.global::<Player>()
    }

    /// Play a video that may be anywhere on this PC, in full screen. False: there is none.
    pub(crate) fn watch_file(&self, path: &Path) -> bool {
        self.open_file(path, true)
    }

    fn open_file(&self, path: &Path, full: bool) -> bool {
        let Ok(about) = path.metadata().and_then(|m| if m.is_file() { Ok(m) } else { Err(std::io::ErrorKind::NotFound.into()) })
        else {
            return false;
        };
        let text = |s: Option<&std::ffi::OsStr>| s.unwrap_or_default().to_string_lossy().into_owned();
        let mut clip = Clip {
            name: text(path.file_stem()),
            game: text(path.parent().and_then(Path::file_name)),
            folder: String::new(),
            bytes: about.len(),
            modified: about.modified().unwrap_or(std::time::UNIX_EPOCH),
            duration: 0.0,
            thumb: None,
            path: path.to_path_buf(),
        };
        std::thread::spawn(move || {
            clip.duration = tools().and_then(|t| t.probe(&clip.path).ok()).map_or(0.0, |i| i.duration);
            on_ui(move |a| {
                a.watch(clip);
                if full {
                    a.set_mode(1);
                }
            });
        });
        true
    }

    /// Go to a clip that was just made, wherever the user is now.
    pub(crate) fn open_made(&self, path: &Path) {
        if shots::is_picture(path) {
            return self.open_shot(path);
        }
        if !path.is_file() {
            return self.toast(Kind::Problem, "The clip is gone", &name(path));
        }
        if !self.ui.window().is_visible() {
            self.show_window();
        }
        let known = self.all_clips().into_iter().find(|c| c.path == path);
        let Some(clip) = known else {
            self.open_file(path, false);
            return;
        };
        self.watch(clip);
    }

    /// The game of the clip that is open.
    pub(crate) fn watched_game(&self) -> Option<String> {
        self.viewer.clip.borrow().as_ref().filter(|_| self.p().get_open()).map(|c| c.game.clone())
    }

    pub(crate) fn watched_clip(&self) -> Option<PathBuf> {
        self.viewer.clip.borrow().as_ref().filter(|_| self.p().get_open()).map(|c| c.path.clone())
    }

    /// Show a clip in the player page and start it.
    pub(crate) fn watch(&self, clip: Clip) {
        self.end_preview();
        self.remember_last(&clip.path);
        let v = &self.viewer;
        self.stop_engine();
        let number = v.number.get() + 1;
        v.number.set(number);
        let at = self.places.borrow().of(&clip.path); // where the user was, also in the Gallery
        v.resume.set(at);
        v.cuts.borrow_mut().clear();
        v.tracks.borrow_mut().clear();
        v.view.set(View::default());
        v.speed.set(1);
        let p = self.p();
        p.set_title(format!("{} • {} ({})", clip.game, clip.name, size_text(clip.bytes)).into());
        p.set_position(at as f32);
        p.set_duration(clip.duration.max(0.1) as f32);
        p.set_time(format!("{} / {}", time(at), time(clip.duration)).into());
        p.set_speed("1.0x".into());
        p.set_zoom("100%".into());
        p.set_zoomed(false);
        p.set_film(model(vec![Image::default(); PICTURES]));
        p.set_wave(model(vec![0.0; BARS]));
        p.set_tracks(model([]));
        p.set_mutes(model([]));
        p.set_status("".into());
        p.set_replace(false);
        p.set_discord(false);
        p.set_sharing(false);
        let path = clip.path.clone();
        v.clip.replace(Some(clip));
        self.show_cuts();
        p.set_open(true);
        if self.ui.get_page() != 0 {
            self.go(0);
        }
        self.start_engine(true);
        let data = self.data.clone();
        std::thread::spawn(move || look_into(&path, number, &data));
    }

    /// Back to the gallery.
    pub(crate) fn stop_watching(&self) {
        self.stop_engine();
        self.viewer.number.set(self.viewer.number.get() + 1);
        self.viewer.clip.take();
        self.p().set_open(false);
        self.p().set_film(model([]));
        self.set_mode(0);
    }

    /// The window goes away: nothing plays on, and the graphics card is free for the game.
    pub(crate) fn rest_player(&self) {
        if let Some(e) = &*self.viewer.engine.borrow() {
            self.viewer.resume.set(e.position());
        }
        self.stop_engine();
        self.p().set_mode(0);
        self.close_bar();
        self.show_bar(true);
    }

    /// The window is back: the clip is where it was, paused.
    pub(crate) fn wake_player(&self) {
        if self.p().get_open() && self.viewer.engine.borrow().is_none() {
            self.start_engine(false);
        }
    }

    fn stop_engine(&self) {
        self.viewer.tick.stop();
        let engine = self.viewer.engine.take();
        if let (Some(e), Some(c)) = (engine, &*self.viewer.clip.borrow()) {
            self.places.borrow_mut().keep(&c.path, e.position(), e.duration());
        }
        self.p().set_playing(false);
    }

    /// Our window, as Windows knows it.
    pub(crate) fn window_id(&self) -> Option<isize> {
        id_of(self.ui.window())
    }

    fn start_engine(&self, play: bool) {
        let v = &self.viewer;
        let Some(path) = v.clip.borrow().as_ref().map(|c| c.path.clone()) else { return };
        let Some(window) = self.window_id() else {
            // Right after the window was shown Windows may still be making it.
            return slint::Timer::single_shot(Duration::from_millis(20), move || {
                with_app(|a| {
                    if a.ui.window().is_visible() && a.p().get_open() && a.viewer.engine.borrow().is_none() {
                        a.start_engine(play);
                    }
                })
            });
        };
        self.p().set_problem("".into());
        match Engine::open(window, &path, v.resume.get(), tools()) {
            Ok(e) => {
                e.set_speed(SPEEDS[v.speed.get()]);
                e.set_view(v.view.get());
                e.play(play);
                v.engine.replace(Some(e));
                self.set_sound();
                self.place_picture();
                v.tick.start(TimerMode::Repeated, Duration::from_millis(33), || with_app(App::show_playing));
            }
            Err(e) => self.p().set_problem(e.message().into()),
        }
    }

    fn with_engine(&self, f: impl FnOnce(&Engine)) {
        if let Some(e) = &*self.viewer.engine.borrow() {
            f(e);
        }
    }

    fn now(&self) -> f64 {
        self.viewer.engine.borrow().as_ref().map_or(self.viewer.resume.get(), Engine::position)
    }

    fn place_picture(&self) {
        let scale = self.ui.window().scale_factor();
        let [x, y, w, h] = self.viewer.place.get().map(|v| (v * scale).round());
        if w >= 1.0 && h >= 1.0 {
            self.with_engine(|e| e.place(x as i32, y as i32, w as u32, h as u32, 0));
        }
    }

    /// In full screen the buttons, and the mouse, are there only while the mouse is used.
    fn mind_bar(&self) {
        let v = &self.viewer;
        let (w, scale) = (self.ui.window(), self.ui.window().scale_factor());
        let (p, s) = (w.position(), w.size());
        let at = screen::mouse().unwrap_or_default();
        let inside = (p.x..p.x + s.width as i32).contains(&at.0) && (p.y..p.y + s.height as i32).contains(&at.1);
        if v.mouse.replace(at) != at && inside {
            v.moved.set(Some(Instant::now()));
        }
        let on_bar = inside && at.1 >= p.y + s.height as i32 - ((HEIGHT + LIFT) * scale) as i32;
        let moved = v.moved.get().is_some_and(|t| t.elapsed() < BAR_TIME);
        self.show_bar(moved || (on_bar && v.moved.get().is_some()) || v.drag.get() != Drag::Nothing);
    }

    fn show_bar(&self, on: bool) {
        self.want_bar(on && self.p().get_mode() == 1 && !self.gave_way());
        if self.viewer.bar.replace(on) != on {
            self.ui.window().with_winit_window(|w| w.set_cursor_visible(on));
        }
    }

    fn show_playing(&self) {
        let p = self.p();
        if p.get_mode() == 1 {
            self.mind_bar();
            self.mind_bar_window();
        }
        self.with_engine(|e| {
            let (at, long) = (e.position(), e.duration());
            p.set_position(at as f32);
            p.set_playing(e.playing());
            if long > 0.0 {
                p.set_duration(long as f32);
                p.set_time(format!("{} / {}", time(at), time(long)).into());
            }
            let (w, h) = e.picture();
            if w > 0 && h > 0 {
                p.set_shape(w as f32 / h as f32);
            }
            let problem = e.problem();
            let covered = self.covered();
            let settled = self.viewer.resized.get().is_none_or(|t| t.elapsed() > SETTLE);
            e.show(problem.is_none() && w > 0 && settled && !covered && self.ui.get_page() == 0);
            p.set_problem(problem.unwrap_or_default().into());
        });
    }

    fn set_sound(&self) {
        let p = self.p();
        self.with_engine(|e| {
            e.set_volume(if p.get_muted() { 0.0 } else { p.get_volume() });
            e.set_tracks(self.heard());
            e.set_taste(p.get_taste() && p.get_show_tracks());
        });
    }

    /// A click on the picture. One plays or stops, two in a row make it large or small again.
    /// Counted here, as the toolkit misses some double clicks. The first one waits a moment,
    /// so a double click does not stop the clip.
    fn tap(&self) {
        let v = &self.viewer;
        if v.tapped.take().is_some_and(|t| t.elapsed() < TWICE) {
            if v.tap.running() {
                v.tap.stop();
            } else {
                self.with_engine(|e| e.play(!e.playing())); // a slow one: take back what the first click did
            }
            let mode = self.p().get_mode();
            return self.set_mode(if mode == 0 { 1 } else { 0 });
        }
        v.tapped.set(Some(Instant::now()));
        v.tap.start(TimerMode::SingleShot, TAP, || with_app(|a| a.with_engine(|e| e.play(!e.playing()))));
    }

    fn heard(&self) -> Vec<Heard> {
        let tracks = self.viewer.tracks.borrow();
        tracks.iter().map(|t| if t.off { Heard::at(0.0) } else { t.heard.clone() }).collect()
    }

    fn set_mode(&self, mode: i32) {
        if self.p().get_mode() != mode {
            self.with_engine(|e| e.show(false));
            self.viewer.resized.set(Some(Instant::now()));
            self.p().set_mode(mode);
            if mode == 1 {
                self.open_bar();
            } else {
                self.close_bar();
            }
            self.viewer.moved.set(Some(Instant::now()));
            self.show_bar(true);
            self.fit();
            self.place_picture();
        }
    }

    /// A short word in the tool strip.
    fn say(&self, kind: Say, text: &str) {
        let n = self.viewer.said.get() + 1;
        self.viewer.said.set(n);
        self.p().set_status(text.into());
        self.p().set_status_kind(kind as i32);
        if kind != Say::Working {
            slint::Timer::single_shot(Duration::from_secs(5), move || {
                with_app(|a| {
                    if a.viewer.said.get() == n {
                        a.p().set_status("".into());
                    }
                })
            });
        }
    }

    fn say_result(&self, r: Result<String, String>) {
        match r {
            Ok(t) => self.say(Say::Plain, &t),
            Err(t) => self.say(Say::Problem, &t),
        }
        self.show_cuts();
    }

    fn show_cuts(&self) {
        let (p, c) = (self.p(), self.viewer.cuts.borrow());
        p.set_cuts(model(c.parts().iter().enumerate().map(|(i, (a, b))| CutMark {
            from: *a as f32,
            to: *b as f32,
            text: format!("#{}  {} → {}  ({})", i + 1, time(*a), time(*b), time(b - a)).into(),
            selected: c.selected() == Some(i),
        })));
        p.set_cutting(c.open().is_some());
        p.set_cut_from(c.open().unwrap_or_default() as f32);
        p.set_cut_from_text(time(c.open().unwrap_or_default()).into());
        let n = c.parts().len();
        p.set_save_text(if n == 0 { "Save cuts".into() } else { format!("Save cuts ({n})").into() });
        let clip = self.viewer.clip.borrow();
        let marks = clip.as_ref().map(|c| self.viewer.marks.borrow().of(&c.path)).unwrap_or_default();
        p.set_mark_names(model(marks.iter().map(|m| SharedString::from(time(*m)))));
        p.set_marks(model(marks.into_iter().map(|m| m as f32)));
    }

    fn change_marks(&self, f: impl FnOnce(&mut Vec<f64>)) {
        if let Some(c) = &*self.viewer.clip.borrow() {
            let mut marks = self.viewer.marks.borrow_mut();
            let mut times = marks.of(&c.path);
            f(&mut times);
            if let Err(e) = marks.set(&c.path, times) {
                self.say(Say::Problem, &format!("Not saved: {e}"));
            }
        }
        self.show_cuts();
    }

    /// Highlights that were marked while the clips were recorded.
    pub(crate) fn add_marks(&self, marks: &[(PathBuf, Vec<f64>)]) {
        let mut all = self.viewer.marks.borrow_mut();
        for (clip, times) in marks {
            let both = all.of(clip).into_iter().chain(times.iter().copied()).collect();
            let _ = all.set(clip, both);
        }
    }

    /// The highlights follow a clip to its new name.
    pub(crate) fn move_marks(&self, from: &Path, to: &Path) {
        let mut marks = self.viewer.marks.borrow_mut();
        let times = marks.of(from);
        if !times.is_empty() && from != to {
            let _ = marks.set(to, times).and_then(|()| marks.set(from, vec![]));
        }
    }

    /// The clip before or after this one in the list.
    fn neighbour(&self, by: i32) {
        let clips = self.all_clips();
        let at = self.viewer.clip.borrow().as_ref().and_then(|c| clips.iter().position(|x| x.path == c.path));
        let next = at.and_then(|i| i.checked_add_signed(by as isize)).and_then(|i| clips.get(i).cloned());
        match next {
            Some(c) => self.watch(c),
            None => self.say(Say::Plain, if by < 0 { "This is the newest clip" } else { "This is the oldest clip" }),
        }
    }

    // ---------------------------------------------------------------------- timeline

    fn press(&self, t: f64, finger: f64, ruler: bool) {
        if ruler {
            let marks = self.p().get_marks();
            if let Some(m) = marks.iter().map(f64::from).find(|m| (m - t).abs() <= finger * 1.3) {
                return self.with_engine(|e| e.seek(m - BEFORE_MARK));
            }
        }
        let edge = {
            let cuts = self.viewer.cuts.borrow();
            let edges = cuts.parts().iter().enumerate().flat_map(|(i, p)| [(i, Edge::Start, p.0), (i, Edge::End, p.1)]);
            edges
                .map(|(i, e, at)| (i, e, (at - t).abs()))
                .filter(|x| x.2 <= finger)
                .min_by(|a, b| a.2.total_cmp(&b.2))
        };
        if let Some((i, edge, _)) = edge {
            self.viewer.drag.set(Drag::Edge(i, edge));
            self.viewer.cuts.borrow_mut().select(i);
            return self.show_cuts();
        }
        self.with_engine(|e| {
            self.viewer.drag.set(Drag::Time(e.playing()));
            e.play(false);
            e.seek(t);
        });
    }

    fn drag_to(&self, t: f64) {
        match self.viewer.drag.get() {
            Drag::Nothing => {}
            Drag::Time(_) => self.with_engine(|e| e.seek(t)),
            Drag::Edge(i, edge) => {
                let (now, long) = (self.now(), f64::from(self.p().get_duration()));
                let t = if (now - t).abs() <= (long * 0.01).max(0.2) { now } else { t };
                self.viewer.cuts.borrow_mut().drag(i, edge, t, long);
                self.show_cuts();
            }
        }
    }

    fn release(&self) {
        if self.viewer.drag.replace(Drag::Nothing) == Drag::Time(true) {
            self.with_engine(|e| e.play(true));
        }
    }

    // ---------------------------------------------------------------------- making files

    /// Do something slow with the clip; one at a time.
    fn work<R: Send + 'static>(
        &self, doing: &str, work: impl FnOnce(&Tools, &Clip) -> Result<R, MediaError> + Send + 'static,
        done: impl FnOnce(&App, &Clip, R) + Send + 'static,
    ) {
        let Some(clip) = self.viewer.clip.borrow().clone() else { return };
        if self.p().get_busy() {
            return self.say(Say::Working, "One moment, still busy");
        }
        self.p().set_busy(true);
        self.say(Say::Working, doing);
        std::thread::spawn(move || {
            let result = tools().ok_or(MediaError::ToolMissing("ffmpeg".into())).and_then(|t| work(&t, &clip));
            on_ui(move |a| {
                a.p().set_busy(false);
                match result {
                    Ok(r) => {
                        a.say(Say::Good, "Done ✓");
                        done(a, &clip, r);
                    }
                    Err(e) => {
                        a.say(Say::Problem, "That did not work");
                        a.toast(Kind::Problem, "That did not work", &e.to_string());
                    }
                }
            });
        });
    }

    fn save_cuts(&self) {
        let parts = self.viewer.cuts.borrow().parts().to_vec();
        if parts.is_empty() {
            return self.say(Say::Problem, "Press Start cut, then End cut");
        }
        let replace = self.p().get_replace();
        if replace && parts.len() > 1 {
            return self.say(Say::Problem, "Replace works with one cut only");
        }
        let n = parts.len();
        let tracks = self.heard();
        self.work(
            &format!("Saving {n} cut{}…", if n == 1 { "" } else { "s" }),
            move |t, c| {
                let mut made = vec![];
                for (i, part) in parts.into_iter().enumerate() {
                    let to = free_name(&c.path, &format!("cut_{}", i + 1), "mp4");
                    if tracks.iter().all(Heard::is_plain) {
                        t.save_part(&c.path, &to, part)?;
                    } else {
                        t.save_edit(&c.path, &to, &[part], &tracks)?;
                    }
                    made.push(to);
                }
                Ok(made)
            },
            move |a, c, made| {
                if replace {
                    return a.replace_clip(c, &made[0]);
                }
                let title = if made.len() == 1 { "Cut saved".into() } else { format!("{} cuts saved", made.len()) };
                a.toast_with(Kind::Done, &title, &name(&made[0]), Some(Press::Open(made[0].clone())));
                a.find_clips();
            },
        );
    }

    /// The cut takes the place of the clip, which goes to the Recycle Bin.
    fn replace_clip(&self, old: &Clip, cut: &Path) {
        let shown = self.viewer.clip.borrow().as_ref().is_some_and(|c| c.path == old.path);
        if shown {
            self.stop_engine(); // the file must be free
        }
        self.places.borrow_mut().forget(&old.path); // the times are others now
        let to = old.path.with_extension("mp4");
        let mut now = old.clone();
        let done = files::recycle(&[&old.path]).map_err(|e| e.to_string()).and_then(|()| {
            now.path = cut.to_path_buf(); // from here on only the cut is left
            if to.exists() {
                return Err("a clip with that name exists".to_string());
            }
            std::fs::rename(cut, &to).map_err(|e| e.to_string())?;
            now.path.clone_from(&to);
            Ok(())
        });
        match &done {
            Ok(()) => {
                let _ = self.viewer.marks.borrow_mut().set(&old.path, vec![]); // the times are others now
                self.toast(Kind::Done, "Clip replaced", "The old one is in the Recycle Bin");
            }
            Err(e) => self.toast(Kind::Problem, &format!("Saved as {}", name(cut)), &format!("Not replaced: {e}")),
        }
        if shown {
            now.name = now.path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            now.bytes = std::fs::metadata(&now.path).map_or(0, |m| m.len());
            self.watch(now);
            self.with_engine(|e| e.play(false));
        }
        self.find_clips();
    }

    /// The cuts, or the whole clip if there are none.
    fn parts(&self) -> Vec<(f64, f64)> {
        let parts = self.viewer.cuts.borrow().parts().to_vec();
        if parts.is_empty() { vec![(0.0, f64::from(self.p().get_duration()))] } else { parts }
    }

    /// One clip of the cuts and the sound as it is heard now; every track stays for itself.
    fn save_joined(&self, merge: bool) {
        let (parts, tracks) = (self.parts(), self.heard());
        self.work(
            if merge { "Merging…" } else { "Saving your edit…" },
            move |t, c| {
                let to = free_name(&c.path, if merge { "merged" } else { "edit" }, "mp4");
                t.save_edit(&c.path, &to, &parts, &tracks)?;
                Ok(to)
            },
            move |a, _, to| {
                a.toast_with(Kind::Done, if merge { "Cuts merged" } else { "Edit saved, tracks kept apart" }, &name(&to), Some(Press::Open(to.clone())));
                a.find_clips();
            },
        );
    }

    /// To the clipboard: what is heard and cut now, with one sound track, which every player plays.
    fn copy(&self) {
        let cuts = self.viewer.cuts.borrow().parts().to_vec();
        let (tracks, dir) = (self.heard(), self.data.join(COPIES));
        let text = match cuts.len() {
            0 => "All sounds are in it. Press Ctrl+V anywhere".to_string(),
            1 => "Your cut with all sounds. Press Ctrl+V anywhere".to_string(),
            n => format!("Your {n} cuts in one clip with all sounds. Press Ctrl+V anywhere"),
        };
        self.work(
            "Mixing the sound for the copy…",
            move |t, c| mixed_copy(t, &c.path, &dir, &cuts, &tracks),
            move |a, _, to| a.copy_file(&to, &text),
        );
    }

    fn shrink(&self, which: usize) {
        let (megabytes, tag) = DISCORD[which];
        let tracks = self.heard();
        let dir = self.data.join("discord");
        self.work(
            "Shrinking for Discord…",
            move |t, c| {
                std::fs::create_dir_all(&dir)?;
                let stem = c.path.file_stem().unwrap_or_default().to_string_lossy();
                let to = dir.join(format!("{stem}_{tag}.mp4"));
                let mut told = 0;
                t.shrink(&c.path, &to, megabytes, &tracks, |part| {
                    let percent = (part * 100.0) as i32;
                    if percent > told {
                        told = percent;
                        on_ui(move |a| a.say(Say::Working, &format!("Shrinking for Discord… {percent}%")));
                    }
                })?;
                Ok(to)
            },
            |a, _, to| match files::copy(&[&to]) {
                Ok(()) => {
                    let size = std::fs::metadata(&to).map_or(0, |m| m.len());
                    a.p().set_discord(false);
                    a.toast(Kind::Done, "Ready for Discord", &format!("Press Ctrl+V to send it ({})", size_text(size)));
                }
                Err(e) => a.toast(Kind::Problem, "Not copied", &e.message()),
            },
        );
    }

    pub(crate) fn photo(&self) {
        let at = self.viewer.engine.borrow().as_ref().map_or(0.0, Engine::shown);
        let dir = PathBuf::from(&self.settings.borrow().clips_dir);
        self.work(
            "Saving the picture…",
            move |t, c| {
                let to = shots::place(&dir, &c.game, &format!("{} at {}", c.name, clock(at).replace(':', "-")));
                std::fs::create_dir_all(to.parent().unwrap_or(&dir))?;
                t.photo(&c.path, &to, at)?;
                let bmp = to.with_extension("bmp");
                let pixels = t.photo(&c.path, &bmp, at).and_then(|()| Ok(std::fs::read(&bmp)?));
                let _ = std::fs::remove_file(&bmp);
                Ok((to, pixels?))
            },
            |a, c, (to, pixels)| a.shot_saved(&to, &c.game, files::copy_picture(&pixels).is_ok()),
        );
    }

    // ---------------------------------------------------------------------- keys and buttons

    fn key(&self, k: &str) -> bool {
        let p = self.p();
        // The same keys while the keyboard is set to Arabic.
        let k = match k {
            "ب" => "f",
            "ن" => "k",
            "ة" => "m",
            "ه" => "i",
            "خ" => "o",
            "ا" => "h",
            "ج" => "[",
            "د" => "]",
            k => k,
        };
        match k {
            " " | "k" => self.with_engine(|e| e.play(!e.playing())),
            "left" => self.skip(-5.0),
            "right" => self.skip(5.0),
            "[" => self.with_engine(|e| e.step(-1)),
            "]" => self.with_engine(|e| e.step(1)),
            "i" => self.start_cut(),
            "o" => self.end_cut(),
            "m" => self.mark(),
            "f" => self.set_mode(if p.get_mode() == 1 { 0 } else { 1 }),
            "h" if p.get_mode() == 1 => {
                let on = !self.viewer.bar.get();
                self.viewer.moved.set(on.then(Instant::now));
                self.show_bar(on);
            }
            "delete" => self.delete_cut(),
            "previous" => self.neighbour(-1),
            "next" => self.neighbour(1),
            "esc" if p.get_mode() != 0 => self.set_mode(0),
            _ => return false,
        }
        true
    }

    fn skip(&self, by: f64) {
        self.with_engine(|e| e.seek(e.position() + by));
    }

    fn start_cut(&self) {
        let r = self.viewer.cuts.borrow_mut().start(self.now());
        self.say_result(r);
    }

    fn end_cut(&self) {
        let r = self.viewer.cuts.borrow_mut().end(self.now());
        self.say_result(r);
    }

    fn delete_cut(&self) {
        let selected = self.viewer.cuts.borrow().selected();
        match selected {
            Some(i) => {
                self.viewer.cuts.borrow_mut().remove(i);
                self.show_cuts();
            }
            None => self.say(Say::Plain, "Click a cut below the timeline first"),
        }
    }

    fn mark(&self) {
        let now = self.now();
        self.say(Say::Plain, &format!("★ Marked {}", time(now)));
        self.change_marks(|m| m.push(now));
    }

    fn set_view(&self, v: View) {
        self.viewer.view.set(v);
        self.p().set_zoom(format!("{:.0}%", v.zoom * 100.0).into());
        self.p().set_zoomed(v.zoom > 1.0);
        self.with_engine(|e| e.set_view(v));
    }

    fn change_tracks(&self, f: impl FnOnce(&mut Vec<Track>)) {
        let mut tracks = self.viewer.tracks.borrow_mut();
        f(&mut tracks);
        let (list, on) = (self.p().get_tracks(), tracks.iter().filter(|t| !t.off).count());
        for (i, t) in tracks.iter().enumerate() {
            if let Some(row) = list.row_data(i) {
                let mutes = t.heard.mutes().iter().map(|m| Stretch { from: m.0 as f32, to: m.1 as f32 });
                let alone = !t.off && on == 1 && tracks.len() > 1;
                let row = SoundTrack { volume: t.heard.gain, muted: t.off, alone, mutes: model(mutes), ..row };
                list.set_row_data(i, row);
            }
        }
        let mutes = tracks.iter().enumerate().flat_map(|(i, t)| t.heard.mutes().iter().map(move |m| (i, *m)));
        self.p().set_mutes(model(mutes.map(|(i, (from, to))| MuteMark {
            track: i as i32,
            from: from as f32,
            middle: ((from + to) / 2.0) as f32,
            text: format!(
                "{}  {} → {}  ({})", list.row_data(i).unwrap_or_default().name, time(from), time(to), time(to - from)
            )
            .into(),
        })));
        drop(tracks);
        self.set_sound();
    }

    fn change_track(&self, i: usize, f: impl FnOnce(&mut Track)) {
        self.change_tracks(|all| {
            if let Some(t) = all.get_mut(i) {
                f(t);
            }
        });
    }

    fn show_picture(&self, i: usize, pixels: &[u8]) {
        let picture = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(pixels, SIDE, SIDE);
        self.p().get_film().set_row_data(i, Image::from_rgba8(picture));
    }

    /// One line per track, and the last one for all together.
    fn show_waves(&self, mut waves: Vec<Vec<f32>>) {
        self.p().set_wave(model(waves.pop().unwrap_or_default()));
        let list = self.p().get_tracks();
        for (i, w) in waves.into_iter().enumerate() {
            if let Some(row) = list.row_data(i) {
                list.set_row_data(i, SoundTrack { wave: model(w), ..row });
            }
        }
    }

    /// Hear nothing but this track; once more, and all are back.
    fn play_only(&self, i: usize) {
        let alone = self.p().get_tracks().row_data(i).is_some_and(|t| t.alone);
        self.change_tracks(|all| all.iter_mut().enumerate().for_each(|(k, t)| t.off = !alone && k != i));
        if !alone {
            self.with_engine(|e| e.play(true));
        }
    }

    pub(crate) fn connect_player(&self) {
        let p = self.p();
        p.on_back(|| with_app(App::stop_watching));
        p.on_neighbour(|by| with_app(|a| a.neighbour(by)));
        p.on_switch_play(|| with_app(|a| a.with_engine(|e| e.play(!e.playing()))));
        p.on_skip(|by| with_app(|a| a.skip(f64::from(by))));
        p.on_next_speed(|| {
            with_app(|a| {
                let i = (a.viewer.speed.get() + 1) % SPEEDS.len();
                a.viewer.speed.set(i);
                a.p().set_speed(format!("{:.1}x", SPEEDS[i]).into());
                a.with_engine(|e| e.set_speed(SPEEDS[i]));
            })
        });
        p.on_reset_zoom(|| with_app(|a| a.set_view(View::default())));
        p.on_set_volume(|v| {
            with_app(|a| {
                a.p().set_volume(v);
                a.p().set_muted(false);
                a.set_sound();
            })
        });
        p.on_switch_mute(|| {
            with_app(|a| {
                a.p().set_muted(!a.p().get_muted());
                a.set_sound();
            })
        });
        p.on_switch_full(|| with_app(|a| a.set_mode(if a.p().get_mode() == 1 { 0 } else { 1 })));
        p.on_switch_small(|| with_app(|a| a.set_mode(if a.p().get_mode() == 2 { 0 } else { 2 })));
        p.on_key(|k| {
            let mut used = false;
            with_app(|a| used = a.key(&k));
            used
        });
        p.on_tap(|| with_app(App::tap));
        p.set_taste(self.settings.borrow().scrub_sound);
        p.on_taste_changed(|| {
            with_app(|a| {
                let on = a.p().get_taste();
                if a.settings.borrow().scrub_sound != on {
                    a.settings.borrow_mut().scrub_sound = on;
                    a.save();
                }
                a.set_sound();
            })
        });
        p.on_outside(|| {
            with_app(|a| {
                let path = a.viewer.clip.borrow().as_ref().map(|c| c.path.clone());
                if path.is_some_and(|p| files::open(&p)) {
                    a.hide_window(); // SMC is in front of everything and would cover the other player
                }
            })
        });
        p.on_copy(|| with_app(App::copy));
        p.on_photo(|| with_app(App::photo));
        p.on_share(|service| {
            with_app(|a| {
                let Some(clip) = a.viewer.clip.borrow().clone() else { return };
                a.p().set_sharing(false);
                a.share_clip(&clip, service, a.heard());
            })
        });
        p.on_to_phone(|| {
            with_app(|a| {
                let Some(clip) = a.viewer.clip.borrow().clone() else { return };
                a.with_engine(|e| e.play(false));
                a.clips_to_phone(&[clip]);
            })
        });
        p.on_delete_clip(|| {
            with_app(|a| {
                let Some(clip) = a.viewer.clip.borrow().clone() else { return };
                a.with_engine(|e| e.play(false));
                a.ask_delete(vec![clip.path]);
            })
        });
        p.on_to_cloud(|| {
            with_app(|a| {
                let Some(clip) = a.viewer.clip.borrow().clone() else { return };
                a.p().set_sharing(false);
                a.copy_clip_to_cloud(&clip);
            })
        });
        p.on_shrink(|i| with_app(|a| a.shrink(i as usize)));
        p.on_placed(|x, y, w, h| {
            with_app(|a| {
                a.viewer.place.set([x, y, w, h]);
                a.place_picture();
            })
        });
        p.on_wheel(|closer, x, y| with_app(|a| a.set_view(zoom_at(a.viewer.view.get(), closer, x.into(), y.into()))));
        p.on_pan(|dx, dy| {
            with_app(|a| {
                let v = a.viewer.view.get();
                if v.zoom > 1.0 {
                    let axis = |old: f64, by: f32| (old - f64::from(by) / (v.zoom - 1.0)).clamp(0.0, 1.0);
                    a.set_view(View { x: axis(v.x, dx), y: axis(v.y, dy), ..v });
                }
            })
        });
        p.on_switch_cut(|| {
            with_app(|a| {
                let cutting = a.p().get_cutting();
                if cutting { a.end_cut() } else { a.start_cut() }
            })
        });
        p.on_delete_cut(|| with_app(App::delete_cut));
        p.on_clear_cuts(|| {
            with_app(|a| {
                a.viewer.cuts.borrow_mut().clear();
                a.show_cuts();
            })
        });
        p.on_mark(|| with_app(App::mark));
        p.on_save(|| with_app(App::save_cuts));
        p.on_merge(|| with_app(|a| a.save_joined(true)));
        p.on_save_edit(|| with_app(|a| a.save_joined(false)));
        p.on_pick_cut(|i| {
            with_app(|a| {
                a.viewer.cuts.borrow_mut().select(i as usize);
                let from = a.viewer.cuts.borrow().parts().get(i as usize).map(|p| p.0);
                a.with_engine(|e| e.seek(from.unwrap_or_default()));
                a.show_cuts();
            })
        });
        p.on_remove_cut(|i| {
            with_app(|a| {
                a.viewer.cuts.borrow_mut().remove(i as usize);
                a.show_cuts();
            })
        });
        p.on_pick_mark(|i| {
            with_app(|a| {
                let at = a.p().get_marks().row_data(i as usize).unwrap_or_default();
                a.with_engine(|e| e.seek(f64::from(at) - BEFORE_MARK));
            })
        });
        p.on_remove_mark(|i| with_app(|a| a.change_marks(|m| {
                m.remove(i as usize);
            })));
        p.on_press(|t, finger, ruler| with_app(|a| a.press(t.into(), finger.into(), ruler)));
        p.on_drag(|t, _| with_app(|a| a.drag_to(t.into())));
        p.on_release(|| with_app(App::release));
        p.on_track_volume(|i, v| with_app(|a| a.change_track(i as usize, |t| (t.heard.gain, t.off) = (v, false))));
        p.on_track_mute(|i| with_app(|a| a.change_track(i as usize, |t| t.off = !t.off)));
        p.on_track_only(|i| with_app(|a| a.play_only(i as usize)));
        p.on_silence(|i, from, to| with_app(|a| a.change_track(i as usize, |t| t.heard.mute(from.into(), to.into()))));
        p.on_unsilence(|i, at| {
            with_app(|a| {
                a.change_track(i as usize, |t| {
                    t.heard.unmute(at.into());
                })
            })
        });
        p.on_clear_mutes(|| with_app(|a| a.change_tracks(|all| all.iter_mut().for_each(|t| t.heard = Heard::at(t.heard.gain)))));
        p.on_jump(|t| with_app(|a| a.with_engine(|e| e.seek(t.into()))));
        p.on_reset_mix(|| with_app(|a| a.change_tracks(|all| all.fill(Track::default()))));
    }
}

/// Pictures, waves and names of the tracks, in the background.
fn look_into(path: &Path, number: u64, data: &Path) {
    let show = |f: Box<dyn FnOnce(&App) + Send>| {
        on_ui(move |a| {
            if a.viewer.number.get() == number {
                f(a);
            }
        })
    };
    let Some(t) = tools() else {
        return show(Box::new(|a| a.say(Say::Problem, "ffmpeg is missing: clips play but can not be cut")));
    };
    let Ok(info) = t.probe(path) else { return };
    let tracks = info.audio.len();
    let names: Vec<SharedString> = info.audio.iter().enumerate().map(|(i, a)| match a.title.trim() {
        "" if tracks == 1 => "Sound".into(),
        "" => TRACKS.get(i).map_or_else(|| format!("Track {}", i + 1).into(), |n| (*n).into()),
        t => t.into(),
    }).collect();
    show(Box::new(move |a| {
        a.viewer.tracks.replace(vec![Track::default(); tracks]);
        a.p().set_tracks(model(
            names.into_iter().map(|name| SoundTrack { name, volume: 1.0, wave: model(vec![0.0; BARS]), mutes: model([]), ..SoundTrack::default() }),
        ));
    }));
    let dir = data.join("timeline");
    if let Some(known) = timeline::load(&dir, path) {
        known.film.into_iter().enumerate().for_each(|(i, p)| show(Box::new(move |a| a.show_picture(i, &p))));
        return show(Box::new(move |a| a.show_waves(known.waves)));
    }
    let mut made = Timeline { film: vec![vec![]; PICTURES], waves: vec![] };
    let film = &mut made.film;
    let waves = &mut made.waves;
    let good = std::thread::scope(|s| {
        let sound = s.spawn(|| {
            let all = t.waves(path, tracks, info.duration, BARS, |w| {
                waves.clone_from(&w);
                show(Box::new(move |a| a.show_waves(w)));
            });
            all.is_ok()
        });
        let pictures = t.film(path, info.duration, PICTURES as u32, SIDE, |i, p| {
            film[i].clone_from(&p);
            show(Box::new(move |a| a.show_picture(i, &p)));
        });
        sound.join().unwrap_or(false) && pictures.is_ok()
    });
    if good && made.film.iter().all(|p| !p.is_empty()) {
        timeline::save(&dir, path, &made);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_keeps_the_point_under_the_mouse() {
        let point = |v: View, at: f64| v.x * (1.0 - 1.0 / v.zoom) + at / v.zoom;
        let a = zoom_at(View::default(), true, 0.25, 0.5);
        let b = zoom_at(a, true, 0.25, 0.5);
        assert!((point(a, 0.25) - 0.25).abs() < 1e-9 && (point(b, 0.25) - 0.25).abs() < 1e-9);
        assert_eq!(zoom_at(a, false, 0.9, 0.9), View::default());
    }

    #[test]
    fn marks_are_kept() {
        let file = std::env::temp_dir().join(format!("smc-marks-{}.json", std::process::id()));
        let (a, b) = (Path::new(r"C:\هدف.mp4"), Path::new(r"C:\b.mp4"));
        let mut m = Marks::open(file.clone());
        m.set(a, vec![7.5, 2.0, 7.6]).unwrap();
        m.set(b, vec![1.0]).unwrap();
        m.set(b, vec![]).unwrap();
        let m = Marks::open(file.clone());
        assert_eq!((m.of(a), m.of(b), m.all.len()), (vec![2.0, 7.5], vec![], 1));
        let _ = std::fs::remove_file(file);
    }

    #[test]
    fn times() {
        assert_eq!((time(7.2), time(754.0), time(3723.0)), ("00:07".into(), "12:34".into(), "1:02:03".into()));
    }
}
