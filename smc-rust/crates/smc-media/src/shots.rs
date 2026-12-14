//! Screenshots: where they go, what they are called, and finding them again.

use std::collections::{HashMap, HashSet};
use std::fs::Metadata;
use std::io::Read;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use smc_core::games::DESKTOP;

use crate::folders::{key, SKIP};
use crate::programs::{entries, is_program, names};

/// The folder inside the clips folder.
pub const FOLDER: &str = "Screenshots";
/// Where SMC kept pictures taken in the player before it had screenshots.
const OLD_FOLDER: &str = "Photos";
/// Smaller ones found on this PC are icons and parts of programs, not pictures of somebody.
const LEAST: (u32, u64) = (200, 8 * 1024);
/// Folders within folders, when the PC is looked through.
const DEPTH: u32 = 6;
/// In the cloud, not on this PC: reading one would download it.
const ONLINE_ONLY: u32 = 0x0040_0000 | 0x0004_0000 | 0x1000;

/// Where pictures come from. The first one that has a picture also says what it belongs to.
#[derive(Clone, Debug, Default)]
pub struct Places {
    /// The clips folders, with SMC's own screenshots in them.
    pub clips: Vec<PathBuf>,
    /// What the user added.
    pub folders: Vec<PathBuf>,
    pub files: Vec<PathBuf>,
    /// Looked through for pictures of any kind; those are called "Desktop".
    pub pc: Vec<PathBuf>,
}

/// Whether SMC shows the pictures of a folder already, as its own.
pub fn is_own(dir: &Path, clips: &[PathBuf]) -> bool {
    clips.iter().filter(|c| !c.as_os_str().is_empty()).any(|c| {
        [FOLDER, OLD_FOLDER].iter().any(|f| Path::new(&key(dir)).starts_with(key(&c.join(f))))
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shot {
    pub path: PathBuf,
    pub name: String,
    pub game: String,
    pub bytes: u64,
    pub modified: SystemTime,
    /// Width and height in points.
    pub size: (u32, u32),
}

pub fn is_picture(p: &Path) -> bool {
    p.extension().is_some_and(|e| ["png", "jpg", "jpeg", "jfif", "webp", "bmp"].iter().any(|k| e.eq_ignore_ascii_case(k)))
}

/// A file that does not exist yet: `Screenshots\\Game\\name.png`, or `name (2).png`.
pub fn place(clips_dir: &Path, game: &str, name: &str) -> PathBuf {
    let dir = clips_dir.join(FOLDER).join(tidy(game));
    let name = tidy(name);
    let mut to = dir.join(format!("{name}.png"));
    for n in 2.. {
        if !to.exists() {
            break;
        }
        to = dir.join(format!("{name} ({n}).png"));
    }
    to
}

/// What Windows takes as the name of a file.
fn tidy(name: &str) -> String {
    let ok: String = name.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c }).collect();
    let ok = ok.trim().trim_end_matches(['.', ' ']);
    if ok.is_empty() { DESKTOP.into() } else { ok.into() }
}

/// Every screenshot in these clips folders, and what the user added, newest first.
pub fn scan(p: &Places) -> Vec<Shot> {
    let mut found = vec![];
    // First, so that they keep their game also if one of these folders was added by hand.
    for dir in p.clips.iter().filter(|d| !d.as_os_str().is_empty()) {
        for top in [dir.join(FOLDER), dir.join(OLD_FOLDER)] {
            look(&top, &top, &mut found);
        }
    }
    for dir in p.folders.iter().filter(|d| !d.as_os_str().is_empty()) {
        let from = found.len();
        look(dir, dir, &mut found);
        // A folder the user added keeps its pictures together, whatever folders are in it.
        found[from..].iter_mut().for_each(|s| s.game = named(dir));
    }
    found.extend(p.files.iter().filter_map(|f| one(f)));
    let mut been = HashSet::new();
    p.pc.iter().for_each(|dir| look_through(dir, DEPTH, &mut been, &mut found));
    let mut seen = HashSet::new();
    found.retain(|s| seen.insert(key(&s.path)));
    found.sort_by_key(|s| std::cmp::Reverse(s.modified));
    found
}

fn named(dir: &Path) -> String {
    dir.file_name().unwrap_or(dir.as_os_str()).to_string_lossy().into_owned()
}

/// A picture that lies anywhere; its folder is its group.
pub fn one(path: &Path) -> Option<Shot> {
    let m = path.metadata().ok().filter(|m| m.is_file() && is_picture(path))?;
    Some(Shot {
        name: path.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
        game: path.parent().map(named).unwrap_or_default(),
        bytes: m.len(),
        modified: m.modified().unwrap_or(UNIX_EPOCH),
        size: size_of(path).unwrap_or((16, 9)),
        path: path.to_path_buf(),
    })
}

/// All pictures of one folder, by name, as Explorer shows them.
pub fn beside(file: &Path) -> Vec<Shot> {
    let dir = file.parent().and_then(|d| d.read_dir().ok());
    let mut all: Vec<Shot> = dir.into_iter().flatten().flatten().filter_map(|e| one(&e.path())).collect();
    all.sort_by_cached_key(|s| s.name.to_lowercase());
    all
}

/// Every picture of somebody in a folder of this PC, without what belongs to games and programs.
fn look_through(dir: &Path, deep: u32, been: &mut HashSet<String>, out: &mut Vec<Shot>) {
    if !been.insert(key(dir)) {
        return;
    }
    let all = entries(dir);
    if is_program(dir, &names(&all)) {
        return;
    }
    for e in all {
        // A link to a folder is neither of the two.
        let (Ok(kind), path) = (e.file_type(), e.path()) else { continue };
        let name = e.file_name().to_string_lossy().to_lowercase();
        if kind.is_dir() {
            if deep > 0 && !name.starts_with('.') && !SKIP.contains(&name.as_str()) {
                look_through(&path, deep - 1, been, out);
            }
        } else if let (true, Ok(m)) = (kind.is_file() && is_picture(&path), e.metadata()) {
            if m.len() < LEAST.1 || m.file_attributes() & ONLINE_ONLY != 0 {
                continue;
            }
            let Some(size) = size_once(&path, &m).filter(|s| s.0.min(s.1) >= LEAST.0) else { continue };
            let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            out.push(Shot { path, name, game: DESKTOP.into(), size, bytes: m.len(), modified: m.modified().unwrap_or(UNIX_EPOCH) });
        }
    }
}

/// Files are read once; after that only one that changed.
fn size_once(p: &Path, m: &Metadata) -> Option<(u32, u32)> {
    type Known = HashMap<PathBuf, (u64, u64, Option<(u32, u32)>)>;
    static KNOWN: Mutex<Option<Known>> = Mutex::new(None);
    let now = (m.len(), m.last_write_time());
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((len, at, size)) = known.get_or_insert_with(Known::new).get(p) {
        if (*len, *at) == now {
            return *size;
        }
    }
    drop(known);
    let size = size_of(p);
    known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    known.get_or_insert_with(Known::new).insert(p.into(), (now.0, now.1, size));
    size
}

fn look(top: &Path, dir: &Path, out: &mut Vec<Shot>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let (Ok(kind), path) = (e.file_type(), e.path()) else { continue };
        if kind.is_dir() {
            look(top, &path, out);
        } else if let (true, Ok(m)) = (kind.is_file() && is_picture(&path), e.metadata()) {
            let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            let folder = path.strip_prefix(top).ok().and_then(|p| p.parent()?.iter().next());
            let game = match folder {
                Some(f) => f.to_string_lossy().into_owned(),
                // "Hades II - 2026-12-13 ..."
                None => name.split_once(" - ").map_or(DESKTOP, |n| n.0).to_string(),
            };
            let size = size_once(&path, &m).unwrap_or((16, 9));
            out.push(Shot { path, name, game, size, bytes: m.len(), modified: m.modified().unwrap_or(UNIX_EPOCH) });
        }
    }
}

/// How big a picture is, from the beginning of its file.
fn size_of(p: &Path) -> Option<(u32, u32)> {
    let mut start = vec![];
    std::fs::File::open(p).ok()?.take(128 * 1024).read_to_end(&mut start).ok()?;
    let (w, h) = match &start[..] {
        b if b.starts_with(b"\x89PNG") => png_size(b),
        b if b.starts_with(b"RIFF") => webp_size(b),
        b if b.starts_with(b"BM") => bmp_size(b),
        b => jpg_size(b).map(|(w, h)| if turned(b) { (h, w) } else { (w, h) }),
    }?;
    (w > 0 && h > 0).then_some((w, h))
}

fn bmp_size(b: &[u8]) -> Option<(u32, u32)> {
    let at = |i: usize| Some(i32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?).unsigned_abs());
    Some((at(18)?, at(22)?))
}

fn webp_size(b: &[u8]) -> Option<(u32, u32)> {
    let at = |i: usize| b.get(i).map(|x| u32::from(*x));
    match b.get(12..16)? {
        b"VP8X" => Some((1 + at(24)? + (at(25)? << 8) + (at(26)? << 16), 1 + at(27)? + (at(28)? << 8) + (at(29)? << 16))),
        b"VP8 " => Some((at(26)? + ((at(27)? & 0x3F) << 8), at(28)? + ((at(29)? & 0x3F) << 8))),
        b"VP8L" => {
            let n = at(21)? | at(22)? << 8 | at(23)? << 16 | at(24)? << 24;
            Some((1 + (n & 0x3FFF), 1 + (n >> 14 & 0x3FFF)))
        }
        _ => None,
    }
}

/// Phones keep a picture as the camera was held, and write beside it that it has to be turned by 90 degrees.
fn turned(b: &[u8]) -> bool {
    let find = || {
        let exif = b.windows(6).take(64 * 1024).position(|w| w == b"Exif\0\0")? + 6;
        let t = &b[exif..];
        let small = t.starts_with(b"II");
        let two = |i: usize| t.get(i..i + 2).map(|x| if small { u16::from_le_bytes([x[0], x[1]]) } else { u16::from_be_bytes([x[0], x[1]]) });
        let start = if small { usize::from(two(4)?) } else { usize::from(two(6)?) };
        (0..usize::from(two(start)?)).map(|i| start + 2 + i * 12).find(|i| two(*i) == Some(0x0112)).and_then(|i| two(i + 8))
    };
    find().is_some_and(|how| (5..=8).contains(&how))
}

fn png_size(b: &[u8]) -> Option<(u32, u32)> {
    let at = |i: usize| Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?));
    Some((at(16)?, at(20)?))
}

/// A row of parts, each with its length; the one that begins the picture has the size.
fn jpg_size(b: &[u8]) -> Option<(u32, u32)> {
    let two = |i: usize| Some(u32::from(*b.get(i)?) << 8 | u32::from(*b.get(i + 1)?));
    let mut i = 2;
    while *b.get(i)? == 0xFF {
        let kind = *b.get(i + 1)?;
        if matches!(kind, 0xC0..=0xCF) && !matches!(kind, 0xC4 | 0xC8 | 0xCC) {
            return Some((two(i + 7)?, two(i + 5)?));
        }
        i += 2 + two(i + 2)? as usize;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_read_from_the_beginning() {
        let png = [&b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"[..], &2560u32.to_be_bytes(), &1440u32.to_be_bytes()].concat();
        assert_eq!(png_size(&png), Some((2560, 1440)));
        let jpg = [0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 1, 1, 0xFF, 0xC0, 0, 11, 8, 4, 0x38, 7, 0x80, 3];
        assert_eq!(jpg_size(&jpg), Some((1920, 1080)));
        assert_eq!((jpg_size(&jpg[..12]), png_size(&png[..20])), (None, None));
        let exif = |how: u8| [&b"\xFF\xD8\xFF\xE1\0\x22Exif\0\0MM\0\x2A\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0"[..], &[how, 0, 0]].concat();
        assert!(turned(&exif(6)) && !turned(&exif(1)) && !turned(&jpg));
        let webp = [&b"RIFF\0\0\0\0WEBPVP8X\x0A\0\0\0\0\0\0\0"[..], &[0x7F, 7, 0, 0x37, 4, 0]].concat();
        assert_eq!(webp_size(&webp), Some((1920, 1080)));
    }

    #[test]
    fn files_have_their_game_and_never_overwrite() {
        let d = std::env::temp_dir().join(format!("smc shots {}", std::process::id()));
        let first = place(&d, "Half: Life", "Half: Life - 2026-12-13 04-05-06");
        assert!(first.ends_with(r"Screenshots/Half_ Life/Half_ Life - 2026-12-13 04-05-06.png"), "{first:?}");
        std::fs::create_dir_all(first.parent().unwrap()).unwrap();
        std::fs::write(&first, "x").unwrap();
        let second = place(&d, "Half: Life", "Half: Life - 2026-12-13 04-05-06");
        assert!(second.ends_with("Half_ Life - 2026-12-13 04-05-06 (2).png"), "{second:?}");
        assert!(place(&d, "..", "x").starts_with(d.join(FOLDER).join(DESKTOP)), "never outside of the folder");
        std::fs::create_dir_all(d.join(OLD_FOLDER)).unwrap();
        std::fs::write(d.join(OLD_FOLDER).join("Cuphead - 2026_0-15.png"), "x").unwrap();
        std::fs::write(d.join(OLD_FOLDER).join("notes.txt"), "x").unwrap();
        let games = |p: &Places| {
            let mut g: Vec<String> = scan(p).into_iter().map(|s| s.game).collect();
            g.sort();
            g
        };
        let mut p = Places { clips: vec![d.clone(), d.clone(), PathBuf::new()], ..Default::default() };
        assert_eq!(games(&p), ["Cuphead", "Half_ Life"]);
        // SMC's own folder, added by hand: the games stay.
        p.folders = vec![d.join("screenshots")];
        assert_eq!(games(&p), ["Cuphead", "Half_ Life"]);
        assert!(is_own(&d.join("SCREENSHOTS").join("Half_ Life"), &p.clips) && !is_own(&d, &p.clips));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn the_pc_is_looked_through_without_its_programs() {
        let d = std::env::temp_dir().join(format!("smc pc pictures {}", std::process::id()));
        let png = |w: u32, h: u32| [&b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"[..], &w.to_be_bytes(), &h.to_be_bytes(), &[0; 9000]].concat();
        for (file, what) in [
            ("Downloads/cat.png", png(800, 600)), ("Downloads/setup.exe", vec![1]), ("Downloads/icon.png", png(64, 64)),
            ("Downloads/broken.png", vec![7; 9000]), ("Downloads/tiny.png", png(800, 600)[..60].to_vec()),
            ("Downloads/Shooter/shooter.exe", vec![1]), ("Downloads/Shooter/a.dll", vec![1]), ("Downloads/Shooter/wall.png", png(2048, 2048)),
            ("Pictures/Screenshots/one.png", png(2560, 1440)), ("Pictures/.git/x.png", png(900, 900)),
        ] {
            std::fs::create_dir_all(d.join(file).parent().unwrap()).unwrap();
            std::fs::write(d.join(file), what).unwrap();
        }
        let mut p = Places { pc: vec![d.join("Downloads"), d.join("Pictures"), d.join("Pictures/Screenshots")], ..Default::default() };
        let all = scan(&p);
        let mut names: Vec<&str> = all.iter().map(|s| s.name.as_str()).collect();
        names.sort();
        assert_eq!(names, ["cat", "one"]);
        assert!(all.iter().all(|s| s.game == DESKTOP));
        p.files = vec![d.join("Downloads/cat.png")];
        assert!(scan(&p).iter().any(|s| s.game == "Downloads"), "what was added by hand keeps its name");
        std::fs::remove_dir_all(d).unwrap();
    }
}
