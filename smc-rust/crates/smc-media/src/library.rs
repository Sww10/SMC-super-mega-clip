//! The user's clips: find them, remember their length and thumbnail, filter and sort them.
//! Files are only read here, never moved or changed.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use smc_core::games::{listed_under, pretty, DESKTOP};
use smc_json::{parse, to_string_pretty, Value};

use crate::programs::{entries, is_program, may_hold_clips, names};
use crate::ready::is_unlocked;
use crate::{MediaError, Tools};

const VIDEOS: [&str; 7] = ["mp4", "mkv", "mov", "avi", "flv", "ts", "webm"];
/// Smaller than this is an unfinished or broken file.
const MIN_BYTES: u64 = 8192;
const THUMB_WIDTH: u32 = 320;

#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    pub path: PathBuf,
    /// File name without the extension.
    pub name: String,
    pub game: String,
    /// What its folder is called; `game` follows from it.
    pub folder: String,
    pub bytes: u64,
    pub modified: SystemTime,
    /// Seconds; 0 while unknown.
    pub duration: f64,
    pub thumb: Option<PathBuf>,
}

impl Clip {
    pub(crate) fn new(path: PathBuf, folder: &str, bytes: u64, modified: SystemTime) -> Clip {
        let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        Clip { path, name, game: String::new(), folder: pretty(folder), bytes, modified, duration: 0.0, thumb: None }
    }

    /// How it was made, if it is not a plain recording.
    pub fn badge(&self) -> &'static str {
        let low = self.name.to_lowercase();
        let has = |t: &str| low.contains(t);
        if has("_edit") {
            "EDIT"
        } else if has("_mix") {
            "MIX"
        } else if has("_merged") || has("montage") {
            "MERGED"
        } else if has("_cut_") || has("_trim") {
            "CUT"
        } else {
            ""
        }
    }
}

/// Where to look.
#[derive(Clone, Debug, Default)]
pub struct Places {
    pub clips_dir: PathBuf,
    pub more_folders: Vec<PathBuf>,
    pub files: Vec<PathBuf>,
    /// What the user said about names SMC got wrong.
    pub not_games: Vec<String>,
    pub games: Vec<String>,
}

/// Lengths and thumbnails of clips seen before, so that a start does not open every video again.
pub struct Cache {
    file: PathBuf,
    thumbs: PathBuf,
    known: HashMap<PathBuf, Known>,
}

#[derive(Clone, Debug)]
struct Known {
    modified: u64,
    bytes: u64,
    duration: f64,
    thumb: String,
}

fn millis(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

impl Cache {
    /// A damaged file only means looking at the clips again.
    pub fn open(dir: &Path) -> Cache {
        let file = dir.join("clips.json");
        let root = std::fs::read_to_string(&file).ok().and_then(|t| parse(&t).ok());
        let known = root.as_ref().and_then(Value::as_obj).unwrap_or_default().iter().filter_map(|(path, v)| {
            let k = Known {
                modified: v.get("modified")?.as_i64()? as u64,
                bytes: v.get("bytes")?.as_i64()? as u64,
                duration: v.get("duration")?.as_f64()?,
                thumb: v.get("thumb")?.as_str()?.to_string(),
            };
            Some((PathBuf::from(path), k))
        });
        Cache { known: known.collect(), thumbs: dir.join("thumbs"), file }
    }

    /// Fill in what is known. False if the clip has to be looked at.
    pub fn fill(&self, c: &mut Clip) -> bool {
        let Some(k) = self.known.get(&c.path) else { return false };
        if (k.modified, k.bytes) != (millis(c.modified), c.bytes) {
            return false;
        }
        let thumb = self.thumbs.join(&k.thumb);
        c.duration = k.duration;
        if thumb.is_file() {
            c.thumb = Some(thumb);
        }
        c.thumb.is_some()
    }

    /// Ask ffmpeg for the length and one picture. Slow: not for the window's thread.
    pub fn look(&mut self, tools: &Tools, c: &mut Clip) -> Result<(), MediaError> {
        c.duration = tools.probe(&c.path)?.duration;
        let mut h = DefaultHasher::new();
        (&c.path, millis(c.modified)).hash(&mut h);
        let name = format!("{:016x}.jpg", h.finish());
        let _ = std::fs::create_dir_all(&self.thumbs);
        let to = self.thumbs.join(&name);
        tools.thumbnail(&c.path, &to, c.duration * 0.15, THUMB_WIDTH)?;
        c.thumb = Some(to);
        let k = Known { modified: millis(c.modified), bytes: c.bytes, duration: c.duration, thumb: name };
        self.known.insert(c.path.clone(), k);
        Ok(())
    }

    /// Forget clips that are gone, with their pictures. A clip on an unplugged drive is only looked
    /// at again later.
    fn prune(&mut self) {
        let thumbs = &self.thumbs;
        self.known.retain(|path, k| {
            let there = path.exists();
            if !there {
                let _ = std::fs::remove_file(thumbs.join(&k.thumb));
            }
            there
        });
    }

    pub fn save(&self) -> std::io::Result<()> {
        let one = |k: &Known| {
            Value::Obj(vec![
                ("modified".into(), Value::Int(k.modified as i64)),
                ("bytes".into(), Value::Int(k.bytes as i64)),
                ("duration".into(), Value::Float(k.duration)),
                ("thumb".into(), k.thumb.as_str().into()),
            ])
        };
        let all = self.known.iter().map(|(p, k)| (p.to_string_lossy().into_owned(), one(k))).collect();
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = self.file.with_extension("tmp");
        std::fs::write(&tmp, to_string_pretty(&Value::Obj(all)))?;
        std::fs::rename(tmp, &self.file)
    }
}

/// Every finished clip, newest first. Clips whose length is not known yet have duration 0.
pub fn scan(places: &Places, cache: &mut Cache) -> Vec<Clip> {
    cache.prune();
    let mut found = vec![];
    walk(&places.clips_dir, &places.clips_dir, DESKTOP, &mut found);
    for dir in &places.more_folders {
        let own = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
        walk(dir, dir, &own, &mut found);
    }
    for f in &places.files {
        if let Ok(m) = f.metadata() {
            let folder = f.parent().and_then(Path::file_name).unwrap_or_default().to_string_lossy().into_owned();
            found.push(Clip::new(f.clone(), &folder, m.len(), m.modified().unwrap_or(UNIX_EPOCH)));
        }
    }
    let mut seen = HashSet::new();
    found.retain(|c| seen.insert(c.path.to_string_lossy().to_lowercase().replace('/', "\\")));
    // A clip that is still being written would show up half finished.
    found.retain_mut(|c| cache.fill(c) || is_unlocked(&c.path));
    for c in &mut found {
        c.game = listed_under(&c.folder, &places.not_games, &places.games);
    }
    sort(&mut found, Sort::Newest);
    found
}

/// Windows' own folders at the top of every drive.
const NOT_CLIPS: [&str; 2] = ["$recycle.bin", "system volume information"];

/// How many clips a folder has, with everything inside. An error if Windows does not let SMC look.
pub fn count(dir: &Path) -> std::io::Result<usize> {
    std::fs::read_dir(dir)?;
    let mut all = vec![];
    walk(dir, dir, "", &mut all);
    Ok(all.len())
}

/// A folder that is really somewhere else, often on another drive. Not if it leads back to where the
/// search is already, which would never end.
fn leads_elsewhere(root: &Path, dir: &Path, link: &Path) -> bool {
    let real = |p: &Path| std::fs::canonicalize(p);
    let (Ok(root), Ok(dir), Ok(to)) = (real(root), real(dir), real(link)) else { return false };
    // Links inside of links are not followed.
    to.is_dir() && dir.starts_with(&root) && !root.starts_with(&to) && !to.starts_with(&root)
}

fn walk(root: &Path, dir: &Path, root_name: &str, out: &mut Vec<Clip>) {
    let entries = entries(dir);
    // Someone may add a whole drive, with their games on it.
    let program = dir != root && is_program(dir, &names(&entries));
    for e in entries {
        let name = e.file_name().to_string_lossy().into_owned();
        let (Ok(kind), path) = (e.file_type(), e.path()) else { continue };
        if program && !(kind.is_dir() && may_hold_clips(&name)) {
            continue;
        }
        if name.starts_with('.') || NOT_CLIPS.contains(&name.to_lowercase().as_str()) {
            continue;
        }
        if kind.is_dir() || kind.is_symlink() && leads_elsewhere(root, dir, &path) {
            walk(root, &path, root_name, out);
        } else if kind.is_file() && is_clip(&path) {
            let Ok(m) = e.metadata() else { continue };
            if m.len() < MIN_BYTES {
                continue;
            }
            // Clips lie in a folder named after their game.
            let first = path.strip_prefix(root).ok().and_then(|p| p.parent()?.iter().next());
            let folder = first.map(|f| f.to_string_lossy().into_owned());
            let folder = folder.as_deref().unwrap_or(root_name);
            out.push(Clip::new(path.clone(), folder, m.len(), m.modified().unwrap_or(UNIX_EPOCH)));
        }
    }
}

/// ".ts" is also the ending of program code (TypeScript). A video has this mark every 188 bytes.
fn is_code(p: &Path) -> bool {
    let mut start = [0u8; 189];
    let read = std::fs::File::open(p).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut start));
    read.is_err() || start[0] != 0x47 || start[188] != 0x47
}

/// A video by its name and, where the name says too little, by what is in it.
pub fn is_clip(p: &Path) -> bool {
    if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("ts")) && is_code(p) {
        return false;
    }
    is_clip_name(p)
}

/// The same, only by its name: the file may not be there any more.
pub fn is_clip_name(p: &Path) -> bool {
    let video = p.extension().is_some_and(|e| VIDEOS.iter().any(|v| e.eq_ignore_ascii_case(v)));
    let stem = p.file_stem().unwrap_or_default().to_string_lossy().to_lowercase();
    // Half-done cuts of this version and of the Python app.
    let temporary = stem.contains("~cut") || stem.ends_with("_tmp_trim") || stem.ends_with("_tri");
    video && !temporary
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sort {
    #[default]
    Newest,
    Largest,
    Longest,
}

fn sort(clips: &mut [Clip], by: Sort) {
    match by {
        Sort::Newest => clips.sort_by_key(|c| std::cmp::Reverse(c.modified)),
        Sort::Largest => clips.sort_by_key(|c| std::cmp::Reverse(c.bytes)),
        Sort::Longest => clips.sort_by(|a, b| b.duration.total_cmp(&a.duration)),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Group {
    #[default]
    All,
    Today,
    Favorites,
    Edited,
}

#[derive(Clone, Debug, Default)]
pub struct Filter {
    pub search: String,
    /// Empty: every game.
    pub game: String,
    pub group: Group,
    pub sort: Sort,
}

impl Filter {
    pub fn apply(&self, clips: &[Clip], favorite: impl Fn(&Clip) -> bool, now: SystemTime) -> Vec<Clip> {
        let q = self.search.trim().to_lowercase();
        let wanted = |c: &&Clip| {
            (self.game.is_empty() || c.game == self.game)
                && (q.is_empty() || c.name.to_lowercase().contains(&q) || c.game.to_lowercase().contains(&q))
                && match self.group {
                    Group::All => true,
                    Group::Today => now.duration_since(c.modified).unwrap_or_default() <= Duration::from_secs(86400),
                    Group::Favorites => favorite(c),
                    Group::Edited => !c.badge().is_empty(),
                }
        };
        let mut v: Vec<Clip> = clips.iter().filter(wanted).cloned().collect();
        sort(&mut v, self.sort);
        v
    }
}

/// Every game with its number of clips, the one with the most first.
pub fn games(clips: &[Clip]) -> Vec<(String, usize)> {
    let mut count: HashMap<&str, usize> = HashMap::new();
    clips.iter().for_each(|c| *count.entry(&c.game).or_default() += 1);
    let mut v: Vec<_> = count.into_iter().map(|(g, n)| (g.to_string(), n)).collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    v
}

/// "67.6 MB", "1.25 GB"
pub fn size_text(bytes: u64) -> String {
    let mb = bytes as f64 / 1024.0 / 1024.0;
    if mb >= 1024.0 { format!("{:.2} GB", mb / 1024.0) } else { format!("{mb:.1} MB") }
}

/// "04:43", "01:02:03"
pub fn time_text(seconds: f64) -> String {
    let t = seconds.max(0.0).round() as u64;
    let (h, m, s) = (t / 3600, t / 60 % 60, t % 60);
    if h > 0 { format!("{h:02}:{m:02}:{s:02}") } else { format!("{m:02}:{s:02}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn a_folder_that_lies_on_another_drive_is_followed_once() {
        let d = std::env::temp_dir().join(format!("smc links {}", std::process::id()));
        let (clips, far) = (d.join("clips"), d.join("far"));
        std::fs::create_dir_all(clips.join("$RECYCLE.BIN")).unwrap();
        std::fs::create_dir_all(far.join("inside")).unwrap();
        for f in [clips.join("$RECYCLE.BIN/gone.mp4"), clips.join("a.mp4"), far.join("inside/b.mp4")] {
            std::fs::write(f, vec![0; MIN_BYTES as usize]).unwrap();
        }
        let link = |at: &Path, to: &Path| {
            let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).args([at, to]).output().unwrap();
            assert!(made.status.success(), "{made:?}");
        };
        link(&clips.join("Moved"), &far);
        link(&clips.join("Round"), &d); // leads to itself
        link(&far.join("Back"), &clips);
        assert_eq!(count(&clips).unwrap(), 2);
        let mut all = vec![];
        walk(&clips, &clips, "top", &mut all);
        assert!(all.iter().any(|c| c.folder == "Moved" && c.name == "b"), "{all:?}");
        assert!(count(&d.join("nothing")).is_err());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn program_code_is_not_a_clip() {
        let d = std::env::temp_dir().join(format!("smc ts {}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (code, video) = (d.join("natives.d.ts"), d.join("clip.ts"));
        std::fs::write(&code, "declare const x: number;\n".repeat(900)).unwrap();
        let mut packets = vec![0u8; 188 * 60];
        packets.chunks_mut(188).for_each(|p| p[0] = 0x47);
        std::fs::write(&video, packets).unwrap();
        assert_eq!((is_clip(&code), is_clip(&video)), (false, true));
        std::fs::remove_dir_all(d).unwrap();
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("smc مكتبة {name} {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn finds_finished_clips_under_their_game_and_once() {
        let d = dir("scan");
        let put = |p: &str, n: usize| {
            let p = d.join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, vec![0; n]).unwrap();
            p
        };
        let a = put("Cuphead/a.mp4", 9000);
        put("loose.MKV", 9000);
        put("Cuphead/tiny.mp4", 10);
        put("Cuphead/a~cut60.mp4", 9000);
        put("Cuphead/note.txt", 9000);
        put(".cache/x.mp4", 9000);
        let busy = std::fs::OpenOptions::new().append(true).open(put("Cuphead/busy.mp4", 9000)).unwrap();
        let places = Places { clips_dir: d.clone(), more_folders: vec![d.join("Cuphead")], files: vec![a], ..Default::default() };
        let mut cache = Cache::open(&d.join("data"));
        let found = scan(&places, &mut cache);
        let mut got: Vec<_> = found.iter().map(|c| (c.name.as_str(), c.game.as_str())).collect();
        got.sort();
        assert_eq!(got, [("a", "Cuphead"), ("loose", DESKTOP)]);
        assert_eq!(games(&found).len(), 2);
        drop(busy);
        assert_eq!(scan(&places, &mut cache).len(), 3);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn filters_and_sorts() {
        let now = UNIX_EPOCH + Duration::from_secs(1_000_000);
        let clip = |name: &str, game: &str, bytes, age: u64, duration| Clip {
            path: name.into(),
            name: name.into(),
            game: game.into(),
            folder: game.into(),
            bytes,
            modified: now - Duration::from_secs(age),
            duration,
            thumb: None,
        };
        let all = [clip("هدف", "EA FC", 5, 10, 9.0), clip("b_trim", "Apex", 9, 99_999, 3.0), clip("c", "Apex", 1, 20, 50.0)];
        let names = |f: Filter| f.apply(&all, |c| c.name == "c", now).into_iter().map(|c| c.name).collect::<Vec<_>>();
        assert_eq!(names(Filter::default()), ["هدف", "c", "b_trim"]);
        assert_eq!(names(Filter { sort: Sort::Largest, ..Default::default() }), ["b_trim", "هدف", "c"]);
        assert_eq!(names(Filter { sort: Sort::Longest, game: "Apex".into(), ..Default::default() }), ["c", "b_trim"]);
        assert_eq!(names(Filter { group: Group::Today, ..Default::default() }), ["هدف", "c"]);
        assert_eq!(names(Filter { group: Group::Favorites, ..Default::default() }), ["c"]);
        assert_eq!(names(Filter { group: Group::Edited, ..Default::default() }), ["b_trim"]);
        assert_eq!(names(Filter { search: " APEX ".into(), ..Default::default() }), ["c", "b_trim"]);
        assert_eq!((size_text(70_900_000), size_text(1_342_177_280)), ("67.6 MB".into(), "1.25 GB".into()));
        assert_eq!((time_text(283.4), time_text(3723.0)), ("04:43".into(), "01:02:03".into()));
    }

    #[test]
    fn remembers_length_and_picture() {
        let Some(tools) = Tools::locate(Path::new(".")) else { return eprintln!("skipped: no ffmpeg") };
        let d = dir("cache");
        let file = d.join("G").join("x.mp4");
        std::fs::create_dir_all(d.join("G")).unwrap();
        let made = std::process::Command::new(&tools.ffmpeg)
            .args(["-v", "error", "-f", "lavfi", "-i", "testsrc=s=640x360:r=30:d=4", "-pix_fmt", "yuv420p"])
            .arg(&file)
            .status();
        assert!(made.unwrap().success());
        let places = Places { clips_dir: d.clone(), ..Default::default() };
        let mut cache = Cache::open(&d.join("data"));
        let mut c = scan(&places, &mut cache).remove(0);
        assert_eq!((c.duration, &c.thumb), (0.0, &None));
        cache.look(&tools, &mut c).unwrap();
        cache.save().unwrap();

        let mut cache = Cache::open(&d.join("data"));
        let again = scan(&places, &mut cache).remove(0);
        assert!((again.duration - 4.0).abs() < 0.2 && again.thumb == c.thumb);
        std::fs::remove_file(&file).unwrap();
        assert!(scan(&places, &mut cache).is_empty());
        assert!(!c.thumb.unwrap().exists(), "the picture goes with the clip");
        let _ = std::fs::remove_dir_all(&d);
    }
}
