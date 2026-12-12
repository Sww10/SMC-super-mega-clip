//! Windows' Recycle Bin: what is in it, and how to get it back.
//!
//! On each drive, `$Recycle.Bin\<user>` has two files for everything deleted: `$R…` is the file
//! itself, `$I…` says where it was, how big it is and when it was deleted.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Seconds from 1601 (Windows) to 1970.
const TO_1970: u64 = 11_644_473_600;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Deleted {
    /// Where it was.
    pub was: PathBuf,
    /// Where it is now.
    pub file: PathBuf,
    note: PathBuf,
    pub bytes: u64,
    pub when: SystemTime,
}

/// Newest first. Only files that `wanted` accepts by the place where they were.
pub fn deleted(wanted: impl Fn(&Path) -> bool) -> Vec<Deleted> {
    let bins = ('A'..='Z').map(|d| PathBuf::from(format!(r"{d}:\$Recycle.Bin")));
    // The folders of other users can not be read, which is right.
    let mine = bins.filter_map(|b| b.read_dir().ok()).flat_map(|users| users.flatten().map(|u| u.path()));
    let mut all: Vec<Deleted> = mine.flat_map(|dir| within(&dir)).filter(|d| wanted(&d.was)).collect();
    all.sort_by_key(|d| std::cmp::Reverse(d.when));
    all
}

fn within(dir: &Path) -> Vec<Deleted> {
    let Ok(files) = dir.read_dir() else { return vec![] };
    files.flatten().filter_map(|f| read(&f.path())).collect()
}

fn read(note: &Path) -> Option<Deleted> {
    let name = note.file_name()?.to_str()?.strip_prefix("$I")?;
    let file = note.with_file_name(format!("$R{name}"));
    if !file.is_file() {
        return None;
    }
    let (was, bytes, when) = understand(&std::fs::read(note).ok()?)?;
    Some(Deleted { was, file, note: note.into(), bytes, when })
}

/// Version, size, time; since Windows 10 the length of the name; the name.
fn understand(note: &[u8]) -> Option<(PathBuf, u64, SystemTime)> {
    let number = |at: usize| Some(u64::from_le_bytes(note.get(at..at + 8)?.try_into().ok()?));
    let name = note.get(match number(0)? { 1 => 24, 2 => 28, _ => return None }..)?;
    let name: Vec<u16> = name.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect();
    let when = UNIX_EPOCH + Duration::from_millis((number(16)? / 10_000).checked_sub(TO_1970 * 1000)?);
    let was = PathBuf::from(String::from_utf16(&name).ok()?);
    was.is_absolute().then_some((was, number(8)?, when))
}

impl Deleted {
    /// Back to where it was. If something else has its name now, it gets a number; returns the path.
    pub fn restore(&self) -> io::Result<PathBuf> {
        if let Some(dir) = self.was.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = |s: Option<&std::ffi::OsStr>| s.unwrap_or_default().to_string_lossy().into_owned();
        let (stem, ext) = (text(self.was.file_stem()), text(self.was.extension()));
        let mut to = self.was.clone();
        for n in 2.. {
            if !to.exists() {
                break;
            }
            to = self.was.with_file_name(format!("{stem} ({n}).{ext}"));
        }
        std::fs::rename(&self.file, &to)?;
        let _ = std::fs::remove_file(&self.note);
        Ok(to)
    }

    /// For good.
    pub fn erase(&self) -> io::Result<()> {
        std::fs::remove_file(&self.file)?;
        let _ = std::fs::remove_file(&self.note);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(version: u64, was: &str, bytes: u64, time: u64) -> Vec<u8> {
        let mut n = [version, bytes, time].map(u64::to_le_bytes).concat();
        let name: Vec<u16> = was.encode_utf16().chain([0]).collect();
        if version == 2 {
            n.extend((name.len() as u32).to_le_bytes());
        }
        n.extend(name.into_iter().flat_map(u16::to_le_bytes));
        n
    }

    #[test]
    fn a_clip_comes_back_without_replacing_another() {
        let d = std::env::temp_dir().join(format!("smc bin {}", std::process::id()));
        let was = d.join("لعبة").join("a.mp4");
        std::fs::create_dir_all(d.join("bin")).unwrap();
        let throw = |id: &str, version, time| {
            std::fs::write(d.join(format!("bin/$R{id}.mp4")), id).unwrap();
            std::fs::write(d.join(format!("bin/$I{id}.mp4")), note(version, &was.to_string_lossy(), 3, time)).unwrap();
        };
        throw("one", 1, 133_000_000_000_000_000);
        throw("two", 2, 133_000_000_010_000_000);
        std::fs::write(d.join("bin/$Ilost.mp4"), note(2, r"C:\x.mp4", 1, 133_000_000_000_000_000)).unwrap();
        std::fs::write(d.join("bin/desktop.ini"), "x").unwrap();
        let mut all = within(&d.join("bin"));
        all.sort_by_key(|x| x.when);
        assert_eq!(all.iter().map(|x| (&x.was, x.bytes)).collect::<Vec<_>>(), [(&was, 3), (&was, 3)]);
        assert_eq!(all[1].when.duration_since(all[0].when).unwrap(), Duration::from_secs(1));
        assert_eq!(all[1].restore().unwrap(), was);
        assert_eq!(all[0].restore().unwrap(), was.with_file_name("a (2).mp4"));
        assert_eq!(std::fs::read(&was).unwrap(), b"two");
        throw("three", 2, 133_000_000_000_000_000);
        within(&d.join("bin"))[0].erase().unwrap();
        assert_eq!(within(&d.join("bin")), []);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A real file through the real Recycle Bin.
    #[test]
    fn finds_what_windows_deleted() {
        let file = std::env::temp_dir().join(format!("smc-recycle-{}.mp4", std::process::id()));
        std::fs::write(&file, "clip").unwrap();
        if crate::files::recycle(&[&file]).is_err() {
            return eprintln!("skipped: no Recycle Bin here");
        }
        let name = file.file_name().unwrap();
        let all = deleted(|p| p.file_name() == Some(name));
        assert_eq!((all.len(), all[0].bytes), (1, 4));
        let back = all[0].restore().unwrap();
        assert_eq!(std::fs::read(&back).unwrap(), b"clip");
        assert!(deleted(|p| p.file_name() == Some(name)).is_empty());
        std::fs::remove_file(back).unwrap();
    }
}
