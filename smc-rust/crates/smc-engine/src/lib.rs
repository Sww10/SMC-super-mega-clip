//! SMC's own recorder, to take the place of OBS one day: one monitor with the mouse, the four tracks of
//! sound (game, Discord, microphone, everything else), NVIDIA cards, and a replay that lies on the disk
//! instead of in memory.
//!
//! Not there yet: HDR. The encoders of AMD and Intel are written by the book, but were tried only with an
//! NVIDIA card, which offers the same ways.
#![cfg(windows)]

pub mod clock;
mod encode;
pub mod mix;
mod nv;
pub mod nvenc;
pub mod pointer;
pub mod programs;
pub mod ring;
pub mod screen;
mod soft;
pub mod sound;
mod windows_way;
mod write;

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::sync::mpsc::{channel, Sender};
use std::thread::JoinHandle;
use std::time::Duration;

use smc_audio::ControlConfig;
use smc_win::monitor::Monitor;

use ring::Ring;
pub use encode::{Codec, Found, Through};
pub use screen::View;
pub use write::{Recording, Taken};

/// So many pictures are on their way through the card at once.
const PLACES: usize = 10;
/// An encoder that has not opened by then never will.
const OPENS_WITHIN: Duration = Duration::from_secs(20);
/// After a pause longer than this many pictures (the PC slept) it has to begin again.
const MOST_MISSED: i64 = 600;
#[derive(Debug)]
pub enum Error {
    /// No NVIDIA card, or no driver.
    NoCard,
    Driver(String),
    /// The PC slept, or was busy for seconds. A new engine can begin at once.
    Paused,
    Windows(windows::core::Error),
    File(io::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Error::NoCard => f.write_str("no NVIDIA card"),
            Error::Driver(e) => f.write_str(e),
            Error::Paused => f.write_str("the PC was asleep"),
            Error::Windows(e) => e.fmt(f),
            Error::File(e) => e.fmt(f),
        }
    }
}

impl From<windows::core::Error> for Error {
    fn from(e: windows::core::Error) -> Error {
        Error::Windows(e)
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Error {
        Error::File(e)
    }
}

#[derive(Clone, Debug)]
pub struct Video {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// Bits a second.
    pub bits: u32,
    /// A clip can begin at every so many pictures.
    pub key_every: u32,
    /// Whether the mouse is seen.
    pub pointer: bool,
    /// Bits a second for every track of sound.
    pub sound_bits: u32,
    /// Wished for; `Engine::found` is what it became.
    pub codec: Codec,
    pub through: Through,
    /// Less noise in the microphone.
    pub clean_mic: bool,
}

/// What happened so far.
#[derive(Debug, Default)]
pub struct Figures {
    pub pictures: AtomicU64,
    /// Those that showed something new.
    pub new: AtomicU64,
    /// Those that came too late and show the same as the one before.
    pub late: AtomicU64,
}

struct Second {
    monitor: Monitor,
    video: Video,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    pictures: Arc<Mutex<Ring>>,
    problem: Arc<Mutex<Option<Error>>>,
    seconds: u32,
}

impl Second {
    fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Second {
    fn drop(&mut self) {
        self.stop();
    }
}

pub struct Engine {
    video: Video,
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    pictures: Arc<Mutex<Ring>>,
    sound: Arc<Mutex<Ring>>,
    dir: PathBuf,
    ffmpeg: PathBuf,
    from: i64,
    primary_secs: AtomicU32,
    second: Mutex<Option<Second>>,
    second_share: screen::ShareSlot,
    hears: Arc<Mutex<ControlConfig>>,
    track_names: Vec<String>,
    health: Arc<Mutex<Vec<sound::Health>>>,
    pub figures: Arc<Figures>,
    problem: Arc<Mutex<Option<Error>>>,
    found: Found,
    /// The monitor to go on with.
    switch: Arc<Mutex<Option<Monitor>>>,
    view: Arc<Mutex<View>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Windows puts what it made into a place that was empty before.
fn made_one<T>(place: Option<T>) -> windows::core::Result<T> {
    place.ok_or_else(|| windows::Win32::Foundation::E_POINTER.into())
}

impl Engine {
    /// `hears`: which programs and microphone. `dir`: where the replay lies. `seconds`: how long it is.
    /// `ffmpeg` encodes if the card can not. Blocks until an encoder is found.
    pub fn start(
        monitor: Monitor, video: Video, hears: ControlConfig, dir: &Path, seconds: u32, ffmpeg: &Path,
    ) -> Result<Engine, Error> {
        let (fps, rate, keep) = (u64::from(video.fps), mix::RATE, u64::from(seconds) + 5);
        let track_names = {
            let t = hears.track_titles();
            if t.is_empty() { vec!["Apps".into()] } else { t }
        };
        let track_count = track_names.len();
        let pictures = Arc::new(Mutex::new(Ring::new(dir, "video", fps * 10, fps * keep)?));
        let sound = Arc::new(Mutex::new(Ring::new(dir, "sound", rate * 30, rate * keep)?));
        let from = clock::now();
        let mut e = Engine {
            video: video.clone(),
            stop: Arc::default(),
            threads: vec![],
            pictures: pictures.clone(),
            sound: sound.clone(),
            dir: dir.into(),
            ffmpeg: ffmpeg.to_path_buf(),
            from,
            primary_secs: AtomicU32::new(seconds),
            second: Mutex::new(None),
            second_share: Arc::new(Mutex::new(None)),
            hears: Arc::new(Mutex::new(hears)),
            track_names,
            health: Arc::new(Mutex::new(vec![sound::Health::default(); track_count])),
            figures: Arc::default(),
            problem: Arc::default(),
            found: Found { codec: video.codec, by: String::new(), on_card: false },
            switch: Arc::default(),
            view: Arc::default(),
        };
        let (stop, figures, problem, switch) = (e.stop.clone(), e.figures.clone(), e.problem.clone(), e.switch.clone());
        let (view, clean, share_in) = (e.view.clone(), video.clean_mic, e.second_share.clone());
        let ((tell, found), ffmpeg) = (channel(), ffmpeg.to_path_buf());
        e.threads.push(std::thread::spawn(move || {
            if let Err(e) = film(&monitor, &video, from, &stop, &pictures, &figures, &switch, &view, &ffmpeg, &tell, None, Some(share_in)) {
                lock(&problem).replace(e);
            }
        }));
        e.found = match found.recv_timeout(OPENS_WITHIN) {
            Ok(f) => f,
            Err(_) => return Err(e.problem().unwrap_or(Error::Driver("no encoder answers".into()))),
        };
        e.video.codec = e.found.codec;
        let (stop, hears, health) = (e.stop.clone(), e.hears.clone(), e.health.clone());
        let frame = mix::frame_bytes(track_count);
        e.threads.push(std::thread::spawn(move || {
            sound::run(from, track_count, hears, clean, &stop, health, |b| {
                let _ = lock(&sound).add(b, (b.len() / frame) as u64, true);
            });
        }));
        Ok(e)
    }

    /// Another game, microphone or loudness, at once.
    pub fn hear(&self, what: ControlConfig) {
        *lock(&self.hears) = what;
    }

    /// How each track of sound is doing.
    pub fn health(&self) -> Vec<sound::Health> {
        lock(&self.health).clone()
    }

    /// What encodes the pictures.
    pub fn found(&self) -> &Found {
        &self.found
    }

    /// Why it stopped by itself. Says it once.
    pub fn problem(&self) -> Option<Error> {
        lock(&self.problem).take()
    }

    /// Pictures are coming.
    pub fn runs(&self) -> bool {
        lock(&self.pictures).written() > 0
    }

    /// Go on with another monitor. The replay stays; nothing changes if it hangs on another graphics card.
    pub fn look_at(&self, m: Monitor) {
        *lock(&self.switch) = Some(m);
    }

    /// Another part of the monitor.
    pub fn show(&self, v: View) {
        *lock(&self.view) = v;
    }

    /// Another length for the replay.
    pub fn keep(&self, seconds: u32) {
        self.primary_secs.store(seconds, Ordering::Relaxed);
        let keep = u64::from(seconds) + 5;
        lock(&self.pictures).set_keep(keep * u64::from(self.video.fps));
        self.sync_sound_keep();
    }

    fn sync_sound_keep(&self) {
        let primary = self.primary_secs.load(Ordering::Relaxed);
        let second = lock(&self.second).as_ref().map_or(0, |s| s.seconds);
        let keep = u64::from(primary.max(second)) + 5;
        lock(&self.sound).set_keep(keep * mix::RATE);
    }

    /// Start a dedicated replay buffer for a second monitor, sharing the existing 4-track audio ring.
    pub fn start_second(&self, monitor: Monitor, mut video: Video, seconds: u32) -> Result<(), Error> {
        self.stop_second();
        let (fps, keep) = (u64::from(video.fps), u64::from(seconds) + 5);
        let pictures = Arc::new(Mutex::new(Ring::new(&self.dir, "video2", fps * 10, fps * keep)?));
        let stop = Arc::new(AtomicBool::new(false));
        let problem = Arc::new(Mutex::new(None));
        let figures = Arc::new(Figures::default());
        let switch = Arc::new(Mutex::new(None));
        let view = Arc::new(Mutex::new(View::All));
        let (tell, found) = channel();
        let (m, v, from, ffmpeg) = (monitor.clone(), video.clone(), self.from, self.ffmpeg.clone());
        let (stop_c, pic_c, prob_c, share_out) = (stop.clone(), pictures.clone(), problem.clone(), self.second_share.clone());
        let thread = std::thread::spawn(move || {
            if let Err(e) = film(&m, &v, from, &stop_c, &pic_c, &figures, &switch, &view, &ffmpeg, &tell, Some(share_out), None) {
                lock(&prob_c).replace(e);
            }
        });
        let found = match found.recv_timeout(OPENS_WITHIN) {
            Ok(f) => f,
            Err(_) => {
                stop.store(true, Ordering::Relaxed);
                let _ = thread.join();
                return Err(lock(&problem).take().unwrap_or(Error::Driver("no encoder answers for second screen".into())));
            }
        };
        video.codec = found.codec;
        *lock(&self.second) = Some(Second {
            monitor,
            video,
            stop,
            thread: Some(thread),
            pictures,
            problem,
            seconds,
        });
        self.sync_sound_keep();
        Ok(())
    }

    /// Stop the second-monitor replay buffer and free its encoder and disk files.
    pub fn stop_second(&self) {
        let old = lock(&self.second).take();
        drop(old);
        self.sync_sound_keep();
    }

    /// Update the retention length of the second-monitor replay buffer.
    pub fn keep_second(&self, seconds: u32) {
        if let Some(s) = lock(&self.second).as_mut() {
            s.seconds = seconds;
            let keep = u64::from(seconds) + 5;
            lock(&s.pictures).set_keep(keep * u64::from(s.video.fps));
        }
        self.sync_sound_keep();
    }

    /// Whether the second-monitor buffer is active.
    pub fn second_active(&self) -> bool {
        lock(&self.second).is_some()
    }

    /// Which monitor the second buffer is currently recording, if active.
    pub fn second_monitor(&self) -> Option<Monitor> {
        lock(&self.second).as_ref().map(|s| s.monitor.clone())
    }

    /// Why the second-monitor stream stopped by itself. Says it once.
    pub fn second_problem(&self) -> Option<Error> {
        lock(&self.second).as_ref().and_then(|s| lock(&s.problem).take())
    }

    /// Take the last `seconds` from the second monitor's replay buffer.
    pub fn take_second(&self, seconds: u32) -> Result<Taken, Error> {
        let (pictures, video) = {
            let guard = lock(&self.second);
            let s = guard.as_ref().ok_or_else(|| Error::Driver("second screen replay is off".into()))?;
            (s.pictures.clone(), s.video.clone())
        };
        let fps = u64::from(video.fps);
        let mut p = lock(&pictures);
        let end = p.pieces();
        let nothing = || Error::Driver("nothing is recorded on the second screen yet".into());
        let (first, cut) = p.cut(end.saturating_sub(u64::from(seconds) * fps))?.ok_or_else(nothing)?;
        let sound_byte = first * mix::RATE / fps * mix::frame_bytes(self.track_names.len()) as u64;
        let sound_hold = lock(&self.sound).hold(sound_byte);
        Ok(Taken {
            length: (end - first) as f64 / fps as f64,
            first,
            pictures: cut,
            video,
            dir: self.dir.clone(),
            sound: self.sound.clone(),
            _sound_hold: sound_hold,
            track_names: self.track_names.clone(),
            _ring: pictures.clone(),
        })
    }

    pub fn bytes_on_disk(&self) -> u64 {
        let second = lock(&self.second).as_ref().map_or(0, |s| lock(&s.pictures).bytes());
        lock(&self.pictures).bytes() + lock(&self.sound).bytes() + second
    }

    /// Take the last seconds, to be written later. Never longer than asked: it begins at the first key picture.
    pub fn take(&self, seconds: u32) -> Result<Taken, Error> {
        let fps = u64::from(self.video.fps);
        let mut p = lock(&self.pictures);
        let end = p.pieces();
        let nothing = || Error::Driver("nothing is recorded yet".into());
        let (first, pictures) = p.cut(end.saturating_sub(u64::from(seconds) * fps))?.ok_or_else(nothing)?;
        let sound_byte = first * mix::RATE / fps * mix::frame_bytes(self.track_names.len()) as u64;
        let sound_hold = lock(&self.sound).hold(sound_byte);
        Ok(Taken {
            length: (end - first) as f64 / fps as f64,
            first,
            pictures,
            video: self.video.clone(),
            dir: self.dir.clone(),
            sound: self.sound.clone(),
            _sound_hold: sound_hold,
            track_names: self.track_names.clone(),
            _ring: self.pictures.clone(),
        })
    }

    /// Write everything from now on into a file, until `Recording::end`.
    pub fn record(&self, ffmpeg: &Path, to: &Path) -> Result<Recording, Error> {
        Recording::start(ffmpeg, to, &self.video, &self.pictures, &self.sound, &self.track_names)
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.stop_second();
        self.stop.store(true, Ordering::Relaxed);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

/// A picture at every step of the clock, also when nothing on the screen moved, so that the number of a
/// picture is its time.
#[allow(clippy::too_many_arguments)] // a thread and all it needs
fn film(
    m: &Monitor, v: &Video, from: i64, stop: &AtomicBool, ring: &Mutex<Ring>, figures: &Figures, switch: &Mutex<Option<Monitor>>,
    view: &Mutex<View>, ffmpeg: &Path, tell: &Sender<Found>,
    share_out: Option<screen::ShareSlot>, share_in: Option<screen::ShareSlot>,
) -> Result<(), Error> {
    let mut screen = screen::Screen::open_shared(m, v, PLACES, v.pointer, share_out, share_in)?;
    let (mut encoder, found) = encode::open(&screen, v, ffmpeg)?;
    let timer = clock::Timer::new()?;
    clock::hurry();
    // Finding the encoder may have taken a while, and the sound counts from `from`.
    let mut number = (clock::now() - from) * i64::from(v.fps) / clock::SECOND;
    lock(ring).begin_at(number as u64);
    let _ = tell.send(found);
    while !stop.load(Ordering::Relaxed) {
        let due = from + number * clock::SECOND / i64::from(v.fps);
        timer.wait_until(due);
        let missed = (clock::now() - due) * i64::from(v.fps) / clock::SECOND;
        if missed > MOST_MISSED {
            return Err(Error::Paused);
        }
        if let Some(m) = lock(switch).take() {
            screen.switch(&m);
        }
        screen.view = *lock(view);
        let place = number as usize % PLACES;
        // A lost monitor gives the last picture again until it is back.
        if screen.draw(place).unwrap_or(false) {
            figures.new.fetch_add(1, Ordering::Relaxed);
        }
        encoder.send(place, number as u64)?;
        encoder.take(&mut |bytes, key| lock(ring).add(bytes, 1, key))?;
        number += 1;
        figures.pictures.fetch_add(1, Ordering::Relaxed);
        figures.late.fetch_add(u64::from(missed > 0), Ordering::Relaxed);
    }
    Ok(())
}
