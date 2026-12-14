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
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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

pub struct Engine {
    video: Video,
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    pictures: Arc<Mutex<Ring>>,
    sound: Arc<Mutex<Ring>>,
    dir: PathBuf,
    hears: Arc<Mutex<ControlConfig>>,
    health: Arc<Mutex<[sound::Health; mix::TRACKS]>>,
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
        let pictures = Arc::new(Mutex::new(Ring::new(dir, "video", fps * 10, fps * keep)?));
        let sound = Arc::new(Mutex::new(Ring::new(dir, "sound", rate * 30, rate * keep)?));
        let mut e = Engine {
            video: video.clone(),
            stop: Arc::default(),
            threads: vec![],
            pictures: pictures.clone(),
            sound: sound.clone(),
            dir: dir.into(),
            hears: Arc::new(Mutex::new(hears)),
            health: Arc::default(),
            figures: Arc::default(),
            problem: Arc::default(),
            found: Found { codec: video.codec, by: String::new(), on_card: false },
            switch: Arc::default(),
            view: Arc::default(),
        };
        let from = clock::now();
        let (stop, figures, problem, switch) = (e.stop.clone(), e.figures.clone(), e.problem.clone(), e.switch.clone());
        let (view, clean) = (e.view.clone(), video.clean_mic);
        let ((tell, found), ffmpeg) = (channel(), ffmpeg.to_path_buf());
        e.threads.push(std::thread::spawn(move || {
            if let Err(e) = film(&monitor, &video, from, &stop, &pictures, &figures, &switch, &view, &ffmpeg, &tell) {
                lock(&problem).replace(e);
            }
        }));
        e.found = match found.recv_timeout(OPENS_WITHIN) {
            Ok(f) => f,
            Err(_) => return Err(e.problem().unwrap_or(Error::Driver("no encoder answers".into()))),
        };
        e.video.codec = e.found.codec;
        let (stop, hears, health) = (e.stop.clone(), e.hears.clone(), e.health.clone());
        e.threads.push(std::thread::spawn(move || {
            sound::run(from, hears, clean, &stop, health, |b| {
                let _ = lock(&sound).add(b, (b.len() / mix::FRAME) as u64, true);
            });
        }));
        Ok(e)
    }

    /// Another game, microphone or loudness, at once. Muting the third track is how push-to-talk works.
    pub fn hear(&self, what: ControlConfig) {
        *lock(&self.hears) = what;
    }

    /// How the four tracks of sound are doing.
    pub fn health(&self) -> [sound::Health; mix::TRACKS] {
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
        let keep = u64::from(seconds) + 5;
        lock(&self.pictures).set_keep(keep * u64::from(self.video.fps));
        lock(&self.sound).set_keep(keep * mix::RATE);
    }

    pub fn bytes_on_disk(&self) -> u64 {
        lock(&self.pictures).bytes() + lock(&self.sound).bytes()
    }

    /// Take the last seconds, to be written later. Never longer than asked: it begins at the first key picture.
    pub fn take(&self, seconds: u32) -> Result<Taken, Error> {
        let fps = u64::from(self.video.fps);
        let mut p = lock(&self.pictures);
        let end = p.pieces();
        let nothing = || Error::Driver("nothing is recorded yet".into());
        let (first, pictures) = p.cut(end.saturating_sub(u64::from(seconds) * fps))?.ok_or_else(nothing)?;
        Ok(Taken {
            length: (end - first) as f64 / fps as f64,
            first,
            pictures,
            video: self.video.clone(),
            dir: self.dir.clone(),
            sound: self.sound.clone(),
            _ring: self.pictures.clone(),
        })
    }

    /// Write everything from now on into a file, until `Recording::end`.
    pub fn record(&self, ffmpeg: &Path, to: &Path) -> Result<Recording, Error> {
        Recording::start(ffmpeg, to, &self.video, &self.pictures, &self.sound)
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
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
) -> Result<(), Error> {
    let mut screen = screen::Screen::open(m, v, PLACES, v.pointer)?;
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
