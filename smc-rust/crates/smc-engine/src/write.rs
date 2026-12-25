//! From the raw files of the replay to a video with four named tracks of sound. ffmpeg does the writing;
//! the pictures are copied as they are.

use std::fs::File;
use std::io::{self, Read};
use std::os::windows::io::FromRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::core::{Owned, HSTRING};
use windows::Win32::Foundation::{GetLastError, ERROR_PIPE_CONNECTED, HANDLE};
use windows::Win32::Storage::FileSystem::PIPE_ACCESS_OUTBOUND;
use windows::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT};

use crate::ring::{Cut, Follow, Ring};
use crate::{lock, mix, Error, Video};

/// So long a clip waits at most for the sound of its last moment.
const SOUND_WAIT: Duration = Duration::from_millis(500);
/// So that no console window flashes over the game.
pub(crate) const NO_WINDOW: u32 = 0x0800_0000;
static PIPES: AtomicU64 = AtomicU64::new(0);

/// How long ffmpeg may be silent after it has everything.
const END_WITHIN: Duration = Duration::from_secs(60);

/// `live`: the pictures come while they are made.
fn ffmpeg(tool: &Path, v: &Video, live: bool, track_count: usize) -> Command {
    let mut c = Command::new(tool);
    c.creation_flags(NO_WINDOW).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped());
    // Without the two about probing it would think about the first five seconds before it writes anything.
    c.args(["-v", "error", "-y", "-probesize", "65536", "-analyzeduration", "0"]);
    if live {
        // ffmpeg lets the sound wait until the end if the pictures come without a time. `tracks` gives the right one.
        c.args(["-use_wallclock_as_timestamps", "1"]);
    }
    c.args(["-f", v.codec.raw(), "-framerate", &v.fps.to_string(), "-i", "pipe:0"]);
    c.args(["-f", "s16le", "-ar", "48000", "-ac", &(track_count * 2).to_string()]);
    c
}

/// The named tracks out of the second input.
fn tracks(c: &mut Command, v: &Video, track_names: &[String]) {
    let parts: Vec<_> = (0..track_names.len()).map(|t| format!("[1:a]pan=stereo|c0=c{}|c1=c{}[t{t}]", t * 2, t * 2 + 1)).collect();
    c.args(["-filter_complex", &parts.join(";"), "-map", "0:v"]);
    for (t, name) in track_names.iter().enumerate() {
        let clean = name.replace(['\r', '\n'], " ");
        c.args(["-map", &format!("[t{t}]"), &format!("-metadata:s:a:{t}"), &format!("title={clean}")]);
    }
    // Raw pictures carry no time.
    c.args(["-bsf:v", &format!("setts=pts=N/{0}/TB:dts=N/{0}/TB", v.fps)]);
    c.args(["-c:v", "copy", "-c:a", "aac", "-b:a", &v.sound_bits.to_string()]);
}

fn result(done: &std::process::Output) -> Result<(), Error> {
    if done.status.success() {
        return Ok(());
    }
    let why = String::from_utf8_lossy(&done.stderr).lines().last().unwrap_or_default().to_string();
    Err(Error::Driver(format!("the video could not be written: {why}")))
}

fn wait_for(sound: &Mutex<Ring>, piece: u64) {
    let began = Instant::now();
    while lock(sound).pieces() < piece && began.elapsed() < SOUND_WAIT {
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The last seconds, taken out of the replay but not written yet. The replay goes on meanwhile, and the
/// engine may even end.
pub struct Taken {
    pub(crate) video: Video,
    pub(crate) dir: PathBuf,
    pub(crate) pictures: Cut,
    /// The picture it begins with.
    pub(crate) first: u64,
    /// Seconds.
    pub(crate) length: f64,
    pub(crate) sound: Arc<Mutex<Ring>>,
    /// Keeps the needed sound ring chunks alive until `write()` reads them.
    pub(crate) _sound_hold: Arc<AtomicU64>,
    pub(crate) track_names: Vec<String>,
    /// Its files stay as long as the ring does.
    pub(crate) _ring: Arc<Mutex<Ring>>,
}

impl Taken {
    /// Blocks until the file is complete. `to` says by its name what kind of file it becomes.
    pub fn write(&self, tool: &Path, to: &Path) -> Result<(), Error> {
        let wanted = self.first * mix::RATE / u64::from(self.video.fps);
        let frame = mix::frame_bytes(self.track_names.len()) as u64;
        // The sound is written a little later than the pictures.
        wait_for(&self.sound, wanted + (self.length * mix::RATE as f64) as u64);
        let sound = lock(&self.sound).cut_from(wanted * frame)?.ok_or_else(|| Error::Driver("no sound is recorded yet".into()))?;
        let names: Vec<_> = sound.files.iter().filter_map(|(p, _)| Some(p.file_name()?.to_str()?.to_string())).collect();
        let to = std::path::absolute(to)?;

        let mut c = ffmpeg(tool, &self.video, false, self.track_names.len());
        c.current_dir(&self.dir); // so that the names are short
        c.args(["-skip_initial_bytes", &sound.skip.to_string()]);
        c.args(["-i", &format!("concat:{}", names.join("|"))]);
        tracks(&mut c, &self.video, &self.track_names);
        c.args(["-t", &format!("{:.6}", self.length)]).arg(to);
        let mut child = c.spawn()?;
        // It ends the line itself once it has enough.
        let fed = child.stdin.take().map_or(Ok(()), |mut line| self.pictures.copy_to(&mut line));
        result(&child.wait_with_output()?)?;
        fed.or_else(|e| if e.kind() == io::ErrorKind::BrokenPipe { Ok(()) } else { Err(e.into()) })
    }
}

/// A recording that is being written. It reads what the replay has on the disk, so a slow moment of
/// ffmpeg or of the disk never holds up the pictures.
pub struct Recording {
    video: Video,
    child: Child,
    feeders: Vec<JoinHandle<io::Result<()>>>,
    pipe: String,
    pictures: Arc<Mutex<Ring>>,
    sound: Arc<Mutex<Ring>>,
    sound_frame: u64,
    /// The picture it begins with.
    first: u64,
    /// The bytes of both where it ends.
    ends: [Arc<AtomicU64>; 2],
    /// What ffmpeg complained about.
    words: Option<JoinHandle<String>>,
}

impl Recording {
    pub(crate) fn start(
        tool: &Path,
        to: &Path,
        video: &Video,
        pictures: &Arc<Mutex<Ring>>,
        sound: &Arc<Mutex<Ring>>,
        track_names: &[String],
    ) -> Result<Recording, Error> {
        let (first, byte) = lock(pictures).newest_start();
        let ends = [0; 2].map(|_| Arc::new(AtomicU64::new(u64::MAX)));
        let sound_frame = mix::frame_bytes(track_names.len()) as u64;
        let from = first * mix::RATE / u64::from(video.fps) * sound_frame;
        let (see, hear) = (Follow::new(pictures, byte, &ends[0]), Follow::new(sound, from, &ends[1]));

        let pipe = format!(r"\\.\pipe\smc-sound-{}-{}", std::process::id(), PIPES.fetch_add(1, Ordering::Relaxed));
        // SAFETY: plain call; the handle is closed by its owner.
        let server = unsafe {
            let kind = PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;
            let h = CreateNamedPipeW(&HSTRING::from(&pipe), PIPE_ACCESS_OUTBOUND, kind, 1, 1 << 18, 0, 0, None);
            if h.is_invalid() {
                return Err(windows::core::Error::from_win32().into());
            }
            Owned::new(h)
        };
        let mut c = ffmpeg(tool, video, true, track_names.len());
        c.args(["-i", &pipe]);
        tracks(&mut c, video, track_names);
        // If the PC loses its power the file can still be played up to there. `delay_moov`: without it the
        // sound is 21 ms late, because the file can not say that its first piece is only a run-up.
        if to.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4")) {
            c.args(["-movflags", "+hybrid_fragmented+delay_moov+frag_keyframe"]);
        }
        c.args(["-flush_packets", "1"]);
        let mut child = c.arg(to).spawn()?;
        let mut line = child.stdin.take();
        let mut said = child.stderr.take();
        let words = std::thread::spawn(move || {
            let mut text = vec![];
            let _ = said.as_mut().map(|s| s.read_to_end(&mut text));
            String::from_utf8_lossy(&text).lines().last().unwrap_or_default().to_string()
        });
        let see = std::thread::spawn(move || line.as_mut().map_or(Ok(()), |l| see.copy_to(l)));
        let server = Server(server);
        let hear = std::thread::spawn(move || hear.copy_to(&mut server.connect()?));
        Ok(Recording {
            video: video.clone(),
            child,
            feeders: vec![see, hear],
            pipe,
            pictures: pictures.clone(),
            sound: sound.clone(),
            sound_frame,
            first,
            ends,
            words: Some(words),
        })
    }

    /// ffmpeg ended although nobody told it to: the disk is full, for example.
    pub fn broke(&mut self) -> bool {
        self.child.try_wait().is_ok_and(|s| s.is_some())
    }

    /// It ends with this moment. Waits a blink for the sound; `finish` does the rest.
    pub fn end(&self) {
        let (pieces, bytes) = {
            let p = lock(&self.pictures);
            (p.pieces(), p.written())
        };
        let sample = |picture: u64| picture * mix::RATE / u64::from(self.video.fps);
        let until = sample(self.first) + sample(pieces.max(self.first) - self.first);
        self.ends[0].store(bytes, Ordering::Relaxed);
        self.ends[1].store(until * self.sound_frame, Ordering::Relaxed);
        wait_for(&self.sound, until);
    }

    /// Blocks until the file is complete.
    pub fn finish(mut self) -> Result<(), Error> {
        if self.ends[0].load(Ordering::Relaxed) == u64::MAX {
            self.end();
        }
        let mut quiet = Instant::now();
        let status = loop {
            if let Some(s) = self.child.try_wait()? {
                break s;
            }
            if self.feeders.iter().any(|f| !f.is_finished()) {
                quiet = Instant::now();
            } else if quiet.elapsed() > END_WITHIN {
                let _ = self.child.kill();
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        // If it never asked for the sound, the one who wanted to bring it still waits at the door.
        drop(File::open(&self.pipe));
        let fed: Vec<_> = self.feeders.drain(..).map(|f| f.join().unwrap_or(Ok(()))).collect();
        let why = self.words.take().and_then(|w| w.join().ok()).unwrap_or_default();
        if !status.success() {
            return Err(Error::Driver(format!("the recording could not be written to its end: {why}")));
        }
        for f in fed {
            f.or_else(|e| if e.kind() == io::ErrorKind::BrokenPipe { Ok(()) } else { Err(e) })?;
        }
        Ok(())
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        if self.feeders.is_empty() && self.words.is_none() {
            return;
        }
        // Stop feeders immediately and ensure the ffmpeg child and named-pipe thread never leak on early drop.
        self.ends[0].store(0, Ordering::Relaxed);
        self.ends[1].store(0, Ordering::Relaxed);
        let _ = self.child.kill();
        let _ = self.child.wait();
        drop(File::open(&self.pipe));
        for f in self.feeders.drain(..) {
            let _ = f.join();
        }
        if let Some(w) = self.words.take() {
            let _ = w.join();
        }
    }
}

/// Our end of the line that carries the sound.
struct Server(Owned<HANDLE>);

// SAFETY: a handle belongs to the process, not to a thread.
unsafe impl Send for Server {}

impl Server {
    /// Waits until ffmpeg opens the other end.
    fn connect(mut self) -> io::Result<File> {
        // SAFETY: the handle is open; afterwards the file owns it, and nobody else.
        unsafe {
            if ConnectNamedPipe(*self.0, None).is_err() && GetLastError() != ERROR_PIPE_CONNECTED {
                return Err(io::Error::last_os_error());
            }
            let h = std::mem::take(&mut *self.0);
            Ok(File::from_raw_handle(h.0))
        }
    }
}
