//! The replay, on the disk: short files one after the other, the oldest deleted. Nothing but a small list
//! stays in memory, however long the replay is.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use crate::lock;

/// How often a recording takes what is new.
const FOLLOW_EVERY: Duration = Duration::from_millis(100);
/// So long it waits for its end, which may never come.
const END_WITHIN: Duration = Duration::from_secs(2);
static RINGS: AtomicU64 = AtomicU64::new(0);

/// One kind of data (the pictures, or the sound), which is counted in pieces: pictures, or samples.
/// Its files go when it does.
pub struct Ring {
    dir: PathBuf,
    name: String,
    parts: VecDeque<Part>,
    file: Option<BufWriter<File>>,
    /// Number of the next piece, and of the next file.
    pieces: u64,
    next: u64,
    /// Everything ever written.
    bytes: u64,
    /// Pieces in one file, and how many are kept at least.
    per_file: u64,
    keep: u64,
    /// Those who still need what lies from this byte on.
    held: Vec<Weak<AtomicU64>>,
}

struct Part {
    path: PathBuf,
    /// The first byte, counted from the beginning of everything.
    at: u64,
    bytes: u64,
    /// Where reading can begin: number of the piece, and its place in the file.
    starts: Vec<(u64, u64)>,
}

/// Some files, from a place in the first one on. They stay as long as this and the ring live.
#[derive(Debug)]
pub struct Cut {
    /// Bytes of the first file before it.
    pub skip: u64,
    /// With the bytes they have by now; the last one still grows.
    pub files: Vec<(PathBuf, u64)>,
    _held: Arc<AtomicU64>,
}

/// Remove what a crash left behind.
pub fn clear(dir: &Path) {
    for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = f.file_name().to_string_lossy().into_owned();
        if name.starts_with("video") || name.starts_with("sound") {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

impl Ring {
    pub fn new(dir: &Path, name: &str, per_file: u64, keep: u64) -> io::Result<Ring> {
        std::fs::create_dir_all(dir)?;
        let name = format!("{name}{}-", RINGS.fetch_add(1, Ordering::Relaxed));
        Ok(Ring { dir: dir.into(), name, parts: VecDeque::new(), file: None, pieces: 0, next: 0, bytes: 0, per_file, keep, held: vec![] })
    }

    /// The number of the first piece, before anything is added.
    pub fn begin_at(&mut self, piece: u64) {
        self.pieces = piece;
    }

    pub fn pieces(&self) -> u64 {
        self.pieces
    }

    /// Everything ever written, also what is deleted by now.
    pub fn written(&self) -> u64 {
        self.bytes
    }

    pub fn bytes(&self) -> u64 {
        self.parts.iter().map(|p| p.bytes).sum()
    }

    pub fn set_keep(&mut self, keep: u64) {
        self.keep = keep;
    }

    /// `start`: reading can begin here. A new file begins only there.
    pub fn add(&mut self, bytes: &[u8], count: u64, start: bool) -> io::Result<()> {
        let begun = self.parts.back().and_then(|p| p.starts.first()).map(|s| s.0);
        if start && begun.is_none_or(|b| self.pieces - b >= self.per_file) {
            if let Some(mut f) = self.file.take() {
                f.flush()?;
            }
            let path = self.dir.join(format!("{}{:06}", self.name, self.next));
            self.next += 1;
            self.file = Some(BufWriter::with_capacity(256 * 1024, File::create(&path)?));
            self.parts.push_back(Part { path, at: self.bytes, bytes: 0, starts: vec![] });
            self.forget();
        }
        let (Some(part), Some(file)) = (self.parts.back_mut(), self.file.as_mut()) else { return Ok(()) };
        if start {
            part.starts.push((self.pieces, part.bytes));
        }
        file.write_all(bytes)?;
        part.bytes += bytes.len() as u64;
        self.bytes += bytes.len() as u64;
        self.pieces += count;
        Ok(())
    }

    /// Delete files that are too old and that nobody needs any more.
    fn forget(&mut self) {
        self.held.retain(|h| h.strong_count() > 0);
        let needed = self.held.iter().filter_map(Weak::upgrade).map(|h| h.load(Ordering::Relaxed)).min().unwrap_or(u64::MAX);
        while self.parts.get(1).is_some_and(|p| p.at <= needed && p.starts.first().is_some_and(|s| s.0 + self.keep < self.pieces)) {
            if let Some(p) = self.parts.pop_front() {
                let _ = std::fs::remove_file(p.path);
            }
        }
    }

    /// Keep everything from this byte on, as long as the result lives.
    pub(crate) fn hold(&mut self, at: u64) -> Arc<AtomicU64> {
        let h = Arc::new(AtomicU64::new(at));
        self.held.push(Arc::downgrade(&h));
        h
    }

    /// Everything from the first place at or after `piece` where reading can begin, and which piece that is.
    pub fn cut(&mut self, piece: u64) -> io::Result<Option<(u64, Cut)>> {
        if let Some(f) = &mut self.file {
            f.flush()?;
        }
        let at = self.parts.iter().enumerate().find_map(|(i, p)| Some((i, p.at, *p.starts.iter().find(|s| s.0 >= piece)?)));
        Ok(at.map(|(i, at, (first, skip))| {
            let files = self.parts.iter().skip(i).map(|p| (p.path.clone(), p.bytes)).collect();
            (first, Cut { skip, _held: self.hold(at + skip), files })
        }))
    }

    /// Everything from exactly this byte on, for data that can be read from anywhere.
    pub fn cut_from(&mut self, byte: u64) -> io::Result<Option<Cut>> {
        if self.at(byte)?.is_none() {
            return Ok(None);
        }
        let Some(i) = self.parts.iter().rposition(|p| p.at <= byte) else { return Ok(None) };
        let files = self.parts.iter().skip(i).map(|p| (p.path.clone(), p.bytes)).collect();
        Ok(Some(Cut { skip: byte - self.parts[i].at, _held: self.hold(byte), files }))
    }

    /// The newest place where reading can begin: its piece and its byte.
    pub fn newest_start(&self) -> (u64, u64) {
        self.parts.iter().rev().find_map(|p| p.starts.last().map(|s| (s.0, p.at + s.1))).unwrap_or((self.pieces, self.bytes))
    }

    /// The file with this byte, where it begins, and how far it goes by now.
    fn at(&mut self, byte: u64) -> io::Result<Option<(PathBuf, u64, u64)>> {
        if let Some(f) = &mut self.file {
            f.flush()?;
        }
        let part = self.parts.iter().find(|p| (p.at..p.at + p.bytes).contains(&byte));
        Ok(part.map(|p| (p.path.clone(), p.at, p.at + p.bytes)))
    }
}

impl Drop for Ring {
    fn drop(&mut self) {
        self.file = None; // an open file can not be removed
        for p in &self.parts {
            let _ = std::fs::remove_file(&p.path);
        }
    }
}

impl Cut {
    pub fn copy_to(&self, to: &mut impl Write) -> io::Result<()> {
        let mut skip = self.skip;
        for (path, bytes) in &self.files {
            let mut f = File::open(path)?;
            f.seek(SeekFrom::Start(skip))?;
            io::copy(&mut f.take(bytes - skip), to)?;
            skip = 0;
        }
        Ok(())
    }
}

/// Reads a ring while it grows. What it has read may be deleted.
pub struct Follow {
    ring: Arc<Mutex<Ring>>,
    at: Arc<AtomicU64>,
    /// The byte where it ends; `u64::MAX` while nobody knows.
    end: Arc<AtomicU64>,
}

impl Follow {
    pub fn new(ring: &Arc<Mutex<Ring>>, from: u64, end: &Arc<AtomicU64>) -> Follow {
        Follow { at: lock(ring).hold(from), ring: ring.clone(), end: end.clone() }
    }

    /// Until the end, or until whoever takes it is gone.
    pub fn copy_to(&self, to: &mut impl Write) -> io::Result<()> {
        let mut open: Option<(u64, File)> = None;
        let mut last = Instant::now();
        loop {
            let (at, end) = (self.at.load(Ordering::Relaxed), self.end.load(Ordering::Relaxed));
            if at >= end {
                return Ok(());
            }
            let Some((path, begin, so_far)) = lock(&self.ring).at(at)? else {
                if end == u64::MAX {
                    last = Instant::now();
                } else if last.elapsed() > END_WITHIN {
                    return Ok(());
                }
                std::thread::sleep(FOLLOW_EVERY);
                continue;
            };
            let file = match &mut open {
                Some((b, f)) if *b == begin => f,
                _ => &mut open.insert((begin, File::open(path)?)).1,
            };
            file.seek(SeekFrom::Start(at - begin))?;
            let got = io::copy(&mut file.take(so_far.min(end) - at), to)?;
            self.at.store(at + got, Ordering::Relaxed);
            last = Instant::now();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_newest_stays_and_a_cut_begins_where_it_can() {
        let dir = std::env::temp_dir().join(format!("smc-ring-{}", std::process::id()));
        let mut r = Ring::new(&dir, "v", 4, 10).unwrap();
        r.add(b"lost", 1, false).unwrap(); // nothing to begin with
        assert_eq!(r.pieces(), 0);
        for i in 0..40u8 {
            r.add(&[i, i], 1, i % 2 == 0).unwrap();
        }
        let files = std::fs::read_dir(&dir).unwrap().count();
        assert!((3..=4).contains(&files), "{files}");
        let (first, cut) = r.cut(33).unwrap().unwrap();
        assert_eq!(first, 34);
        let mut got = vec![];
        for i in 40..60u8 {
            r.add(&[i, i], 1, i % 2 == 0).unwrap(); // its files stay meanwhile
        }
        cut.copy_to(&mut got).unwrap();
        drop(cut);
        for i in 60..70u8 {
            r.add(&[i, i], 1, i % 2 == 0).unwrap();
        }
        assert!(std::fs::read_dir(&dir).unwrap().count() <= 4);
        assert_eq!(got, (34..40u8).flat_map(|i| [i, i]).collect::<Vec<_>>());
        assert_eq!(r.cut(0).unwrap().unwrap().0, r.parts[0].starts[0].0);
        assert!(r.cut(70).unwrap().is_none());
        let (cut, mut got) = (r.cut_from(131).unwrap().unwrap(), vec![]);
        cut.copy_to(&mut got).unwrap();
        assert_eq!(got, [65, 66, 66, 67, 67, 68, 68, 69, 69]);
        drop(cut);
        assert!(r.cut_from(0).unwrap().is_none() && r.cut_from(140).unwrap().is_none());
        assert_eq!(r.newest_start(), (68, 136));
        drop(r);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "nothing stays behind");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_recording_gets_everything_however_long() {
        let dir = std::env::temp_dir().join(format!("smc-follow-{}", std::process::id()));
        let r = Arc::new(Mutex::new(Ring::new(&dir, "v", 4, 10).unwrap()));
        for i in 0..20u8 {
            lock(&r).add(&[i, i], 1, i % 2 == 0).unwrap();
        }
        let end = Arc::new(AtomicU64::new(u64::MAX));
        let from = lock(&r).newest_start().1;
        let follow = Follow::new(&r, from, &end);
        for i in 20..100u8 {
            lock(&r).add(&[i, i], 1, i % 2 == 0).unwrap(); // nothing is read yet, so nothing goes
        }
        let reader = std::thread::spawn(move || {
            let mut got = vec![];
            follow.copy_to(&mut got).map(|()| got)
        });
        std::thread::sleep(Duration::from_millis(250));
        for i in 100..120u8 {
            lock(&r).add(&[i, i], 1, i % 2 == 0).unwrap();
        }
        assert!(std::fs::read_dir(&dir).unwrap().count() <= 10, "what was read may go");
        end.store(110 * 2, Ordering::Relaxed);
        assert_eq!(reader.join().unwrap().unwrap(), (18..110u8).flat_map(|i| [i, i]).collect::<Vec<_>>());
        drop(r);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
