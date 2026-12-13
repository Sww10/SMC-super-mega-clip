//! A clip playing inside a window.
//!
//! Two threads per clip: one decodes and draws the picture, one mixes the sound tracks. The sound
//! card sets the pace and the picture follows it. Dropping the `Player` stops both and releases the
//! file, so it can be renamed or deleted right after.

mod audio;
mod pipe;
mod place;
mod reader;
mod stretch;
mod video;

use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use smc_core::sound::Heard;
use smc_media::Tools;
use place::Place;

/// Which part of the picture is visible. `zoom` 1 is all of it; `x` and `y` (0 to 1) move the view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub zoom: f64,
    pub x: f64,
    pub y: f64,
}

impl Default for View {
    fn default() -> View {
        View { zoom: 1.0, x: 0.5, y: 0.5 }
    }
}

/// What both threads agree on.
struct State {
    quit: bool,
    playing: bool,
    speed: f64,
    /// Counts the jumps; `target` belongs to the newest.
    jump: u64,
    target: f64,
    /// The newest jump whose picture is on screen. The sound waits for it.
    jump_shown: u64,
    /// The clock: the position at a moment, and whether it runs.
    at: (Instant, f64),
    running: bool,
    ended: bool,
    volume: f32,
    /// A jump in a paused clip is heard for a moment.
    taste: bool,
    tracks: Vec<Heard>,
    /// What is drawn; the window can be lower and then hides the bottom of it.
    size: (u32, u32),
    view: View,
    duration: f64,
    frame: f64,
    shown: f64,
    picture: (u32, u32),
    problem: Option<String>,
}

impl State {
    fn position(&self) -> f64 {
        let run = if self.running { self.at.0.elapsed().as_secs_f64() * self.speed } else { 0.0 };
        let p = self.at.1 + run;
        if self.duration > 0.0 {
            p.min(self.duration)
        } else {
            p
        }
    }

    fn set_clock(&mut self, at: f64, running: bool) {
        self.at = (Instant::now(), at);
        self.running = running;
    }
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn change<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        let r = f(&mut self.lock());
        self.changed.notify_all();
        r
    }

    /// Wait until something changes, at most `time`.
    fn wait(&self, s: MutexGuard<'_, State>, time: Duration) {
        drop(self.changed.wait_timeout(s, time));
    }
}

pub struct Player {
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
    place: Place,
}

impl Player {
    /// Open `file` inside the window `parent`, paused at `start`. Call on the thread of that window.
    /// `tools` decode what Windows can not.
    /// Whether the file can be played is known a moment later: see `problem` and `ready`.
    pub fn open(parent: isize, file: &Path, start: f64, tools: Option<Tools>) -> windows::core::Result<Player> {
        let place = Place::new(parent)?;
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                quit: false,
                playing: false,
                speed: 1.0,
                jump: 1,
                target: start.max(0.0),
                jump_shown: 0,
                at: (Instant::now(), start.max(0.0)),
                running: false,
                ended: false,
                volume: 1.0,
                taste: false,
                tracks: vec![],
                size: (0, 0),
                view: View::default(),
                duration: 0.0,
                frame: 1.0 / 60.0,
                shown: 0.0,
                picture: (0, 0),
                problem: None,
            }),
            changed: Condvar::new(),
        });
        let window = place.id();
        let (s, f) = (shared.clone(), file.to_path_buf());
        let picture = std::thread::spawn(move || {
            if let Err(e) = video::run(&s, &f, window, tools) {
                s.change(|s| {
                    s.problem = Some(e.message());
                    s.playing = false;
                });
            }
        });
        let (s, f) = (shared.clone(), file.to_path_buf());
        let sound = std::thread::spawn(move || audio::run(&s, &f));
        Ok(Player { shared, threads: vec![picture, sound], place })
    }

    /// Where the picture goes, in real pixels inside the parent window. `free`: so much of its
    /// bottom is left to the parent window, without the picture moving or being drawn again.
    pub fn place(&self, x: i32, y: i32, width: u32, height: u32, free: u32) {
        if self.shared.lock().size != (width, height) {
            self.shared.change(|s| s.size = (width, height));
        }
        self.place.put(x, y, width, height.saturating_sub(free).max(1));
    }

    /// The picture covers everything the parent window draws in its place.
    pub fn show(&self, on: bool) {
        self.place.show(on);
    }

    pub fn play(&self, on: bool) {
        self.shared.change(|s| {
            if on && s.ended {
                s.target = 0.0;
                s.jump += 1;
                s.ended = false;
            }
            s.playing = on && s.problem.is_none();
        });
    }

    pub fn playing(&self) -> bool {
        self.shared.lock().playing
    }

    /// Jump to a moment, exact to the frame.
    pub fn seek(&self, to: f64) {
        self.shared.change(|s| {
            s.target = if s.duration > 0.0 { to.clamp(0.0, s.duration) } else { to.max(0.0) };
            s.jump += 1;
            s.ended = false;
            let t = s.target;
            s.set_clock(t, false);
        });
    }

    /// One picture forward (1) or back (-1); pauses.
    pub fn step(&self, by: i32) {
        let to = {
            let mut s = self.shared.lock();
            s.playing = false;
            s.shown + (f64::from(by) + 0.5) * s.frame
        };
        self.seek(to);
    }

    /// 0.5 to 2; voices keep their pitch.
    pub fn set_speed(&self, speed: f64) {
        self.shared.change(|s| {
            let p = s.position();
            s.at = (Instant::now(), p);
            s.speed = speed.clamp(0.25, 4.0);
        });
    }

    /// 0 to 1.
    pub fn set_volume(&self, v: f32) {
        self.shared.change(|s| s.volume = v.clamp(0.0, 1.0));
    }

    /// Whether jumping in a paused clip lets a moment of it be heard.
    pub fn set_taste(&self, on: bool) {
        self.shared.change(|s| s.taste = on);
    }

    /// How each sound track is heard; the others stay as recorded.
    pub fn set_tracks(&self, tracks: Vec<Heard>) {
        self.shared.change(|s| s.tracks = tracks);
    }

    pub fn set_view(&self, v: View) {
        self.shared.change(|s| s.view = v);
    }

    pub fn position(&self) -> f64 {
        self.shared.lock().position()
    }

    /// Seconds; 0 until it is known.
    pub fn duration(&self) -> f64 {
        self.shared.lock().duration
    }

    /// Size of the picture; zero until it is known.
    pub fn picture(&self) -> (u32, u32) {
        self.shared.lock().picture
    }

    /// The moment of the picture that is on screen.
    pub fn shown(&self) -> f64 {
        self.shared.lock().shown
    }

    /// The picture of the last jump is on screen.
    pub fn ready(&self) -> bool {
        let s = self.shared.lock();
        s.jump_shown == s.jump
    }

    /// Why the clip can not be played.
    pub fn problem(&self) -> Option<String> {
        self.shared.lock().problem.clone()
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.shared.change(|s| s.quit = true);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}
