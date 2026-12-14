//! Find folders on this PC that already hold clips. Only looks, and gives up after a while.

use std::collections::HashSet;
use std::sync::{Mutex, PoisonError};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::programs::{entries, is_program, may_hold_clips, names};

pub(crate) const SKIP: &[&str] = &[
    "windows", "program files", "program files (x86)", "programdata", "$recycle.bin", "system volume information",
    "appdata", "node_modules", "windows.old", "$winreagent", "msocache", "__pycache__", "_engine", "recovery", "perflogs",
];
/// Smaller videos are sounds, jokes and pictures of programs, not clips.
const MIN_BYTES: u64 = 5 * 1024 * 1024;
/// For each drive. They are searched side by side, so a full one does not use up the time of the others.
const TIME: Duration = Duration::from_secs(45);
/// Folders within folders.
const DEPTH: u32 = 7;
const MOST: usize = 40;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub path: PathBuf,
    pub clips: usize,
    pub bytes: u64,
}

/// `usual`: where people keep videos. `drives`: what is searched after that. `known`: folders that are
/// in the gallery already, left out with everything inside. The biggest comes first.
pub fn find(usual: &[PathBuf], drives: &[PathBuf], known: &[PathBuf]) -> Vec<Found> {
    let s = Search {
        end: Instant::now() + TIME,
        seen: Mutex::new(known.iter().map(|p| key(p)).collect()),
        found: Mutex::default(),
    };
    s.look(usual);
    std::thread::scope(|t| {
        for d in drives {
            t.spawn(|| s.look(std::slice::from_ref(d)));
        }
    });
    let mut found = s.found.into_inner().unwrap_or_else(PoisonError::into_inner);
    found.sort_by_key(|f| std::cmp::Reverse(f.bytes));
    found.truncate(MOST);
    found
}

pub(crate) fn key(p: &Path) -> String {
    p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

struct Search {
    end: Instant,
    seen: Mutex<HashSet<String>>,
    found: Mutex<Vec<Found>>,
}

impl Search {
    /// Folders near the top first: clips are rarely deep inside, and the time is limited.
    fn look(&self, starts: &[PathBuf]) {
        let mut level = starts.to_vec();
        for _ in 0..=DEPTH {
            let mut next = vec![];
            for dir in level {
                if Instant::now() > self.end {
                    return;
                }
                self.look_into(&dir, &mut next);
            }
            level = next;
        }
    }

    fn look_into(&self, dir: &Path, inside: &mut Vec<PathBuf>) {
        if !self.seen.lock().unwrap_or_else(PoisonError::into_inner).insert(key(dir)) {
            return;
        }
        let entries = entries(dir);
        let names = names(&entries);
        if is_program(dir, &names) {
            // The videos of a game itself are nobody's clips.
            inside.extend(names.iter().zip(&entries).filter(|(n, _)| n.1 && may_hold_clips(&n.0)).map(|(_, e)| e.path()));
            return;
        }
        let mut here = Found { path: dir.into(), clips: 0, bytes: 0 };
        for e in entries {
            // A link to a folder is neither; the folder itself is found on its own drive.
            let (Ok(kind), name) = (e.file_type(), e.file_name().to_string_lossy().to_lowercase()) else { continue };
            if kind.is_dir() && !name.starts_with('.') && !SKIP.contains(&name.as_str()) {
                inside.push(e.path());
            } else if kind.is_file() && crate::library::is_clip_name(&e.path()) {
                let bytes = e.metadata().map_or(0, |m| m.len());
                if bytes >= MIN_BYTES && crate::library::is_clip(&e.path()) {
                    here.clips += 1;
                    here.bytes += bytes;
                }
            }
        }
        if here.clips > 0 {
            self.found.lock().unwrap_or_else(PoisonError::into_inner).push(here);
        }
    }
}

/// Programs that keep clips, and what a folder of theirs is called somewhere on the way.
const RECORDERS: &[(&str, &str)] = &[
    ("medal", "Medal"), ("shadowplay", "NVIDIA ShadowPlay"), ("geforce", "NVIDIA ShadowPlay"), ("nvidia", "NVIDIA ShadowPlay"),
    ("outplayed", "Outplayed"), ("overwolf", "Overwolf"), ("radeon", "AMD Radeon"), ("relive", "AMD Radeon"), ("captures", "Xbox Game Bar"),
    ("gamerecordings", "Steam"), ("obs", "OBS Studio"), ("obs recordings", "OBS Studio"), ("obs-studio", "OBS Studio"), ("bandicam", "Bandicam"),
    ("fraps", "Fraps"), ("action!", "Action!"), ("allstar", "Allstar"), ("insights", "Insights Capture"), ("plays.tv", "Plays.tv"),
    ("lunarclient", "Lunar Client"), ("smc", "SMC"),
];
/// Folders that hold everything, so what is inside does not belong together.
const MIXED: &[&str] = &["users", "videos", "documents", "desktop", "downloads", "onedrive", "pictures"];

/// Found folders that belong together: what to call them, and whether a recorder made them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub name: String,
    pub path: PathBuf,
    pub recorder: bool,
    pub folders: Vec<PathBuf>,
}

/// Sort found folders by where they come from; recorders first.
pub fn sources(found: &[Found]) -> Vec<Source> {
    let name = |p: &Path| p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned());
    let low = |p: &Path| name(p).to_lowercase();
    let mut all: Vec<Source> = vec![];
    for f in found {
        // "NVIDIA Corporation", "Medal Clips" and "OBS" all count, "Jobs" does not.
        let made = f.path.ancestors().find_map(|a| {
            let n = low(a);
            RECORDERS.iter().find(|(k, _)| n == *k || (k.len() > 4 && n.contains(k))).map(|(_, r)| (a.to_path_buf(), (*r).to_string()))
        });
        let parent = f.path.parent().filter(|p| p.parent().is_some() && !MIXED.contains(&low(p).as_str()));
        let shared = parent.filter(|p| found.iter().any(|o| o.path != f.path && (o.path.parent() == Some(p) || o.path == *p)));
        let (path, title, recorder) = match (made, shared) {
            (Some((p, r)), _) => (p, r, true),
            (_, Some(p)) => (p.to_path_buf(), name(p), false),
            _ => (f.path.clone(), name(&f.path), false),
        };
        match all.iter_mut().find(|s| if recorder { s.recorder && s.name == title } else { s.path == path }) {
            Some(s) => s.folders.push(f.path.clone()),
            None => all.push(Source { name: title, path, recorder, folders: vec![f.path.clone()] }),
        }
    }
    all.sort_by_key(|s| !s.recorder);
    all
}

/// The clips that lie directly in a folder, newest first. Those inside its folders are found with them.
pub fn clips_in(dir: &Path) -> Vec<crate::library::Clip> {
    let own = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut all: Vec<_> = entries(dir)
        .into_iter()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| Some((e.path(), e.metadata().ok()?)))
        .filter(|(p, m)| m.len() >= MIN_BYTES && crate::library::is_clip(p))
        .map(|(p, m)| crate::library::Clip::new(p, &own, m.len(), m.modified().unwrap_or(std::time::UNIX_EPOCH)))
        .collect();
    all.sort_by_key(|c| std::cmp::Reverse(c.modified));
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_are_sorted_by_who_made_them() {
        let f = |p: &str| Found { path: p.into(), clips: 1, bytes: 1 };
        let found = [
            r"D:\\Jobs", r"C:\\Users\\a\\Videos\\Holiday", r"D:\\Medal\\Clips\\Cuphead", r"D:\\Medal\\Clips\\ROB RUN",
            r"D:\\Old\\one", r"D:\\Old\\two", r"C:\\Users\\a\\Videos\\Captures", r"C:\\Users\\a\\Videos\\Trip",
        ].map(f);
        let got: Vec<(String, usize, bool)> = sources(&found).into_iter().map(|s| (s.name, s.folders.len(), s.recorder)).collect();
        let want = [("Medal", 2, true), ("Xbox Game Bar", 1, true), ("Jobs", 1, false), ("Holiday", 1, false), ("Old", 2, false), ("Trip", 1, false)];
        assert_eq!(got, want.map(|(n, c, r)| (n.to_string(), c, r)));
    }

    #[test]
    fn finds_big_videos_but_not_in_known_folders() {
        let root = std::env::temp_dir().join(format!("smc-folders-{}", std::process::id()));
        for (dir, len) in [("a/games", MIN_BYTES), ("a/small", 10), ("known/sub", MIN_BYTES), ("windows", MIN_BYTES), ("a/XboxGames/Sea", MIN_BYTES)] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
            std::fs::File::create(root.join(dir).join("x.mp4")).unwrap().set_len(len).unwrap();
        }
        // Two "drives", and one of them is also a usual place.
        let (one, two) = (root.join("a"), root.join("b").join("deep/in/side/of/it"));
        std::fs::create_dir_all(&two).unwrap();
        std::fs::File::create(two.join("y.mkv")).unwrap().set_len(MIN_BYTES * 2).unwrap();
        let found = find(std::slice::from_ref(&one), &[one.clone(), root.join("b"), root.clone()], &[root.join("known")]);
        let want = [
            Found { path: two, clips: 1, bytes: MIN_BYTES * 2 },
            Found { path: one.join("games"), clips: 1, bytes: MIN_BYTES },
        ];
        assert_eq!(found, want);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
