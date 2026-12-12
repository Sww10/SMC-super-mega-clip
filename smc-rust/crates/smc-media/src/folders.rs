//! Find folders on this PC that already hold clips. Only looks, and gives up after a while.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const SKIP: &[&str] = &[
    "windows", "program files", "program files (x86)", "programdata", "$recycle.bin", "system volume information",
    "appdata", "node_modules", "__pycache__", "_engine", "recovery", "perflogs",
];
/// Smaller videos are sounds, jokes and pictures of programs, not clips.
const MIN_BYTES: u64 = 5 * 1024 * 1024;
const TIME: Duration = Duration::from_secs(40);
const MOST: usize = 40;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub path: PathBuf,
    pub clips: usize,
    pub bytes: u64,
}

/// `home`: the user's folder. `known`: folders that are in the gallery already, left out with
/// everything inside. The biggest comes first.
pub fn find(home: &Path, known: &[PathBuf]) -> Vec<Found> {
    let mut starts: Vec<(PathBuf, u32)> =
        ["Videos", "Desktop", "Downloads", "Documents", "Pictures"].iter().map(|n| (home.join(n), 4)).collect();
    starts.extend((b'C'..=b'Z').map(|d| (PathBuf::from(format!("{}:\\", d as char)), 3)));
    let mut s = Search { end: Instant::now() + TIME, seen: known.iter().map(|p| key(p)).collect(), found: vec![] };
    for (dir, depth) in starts {
        s.look(&dir, depth);
    }
    s.found.sort_by_key(|f| std::cmp::Reverse(f.bytes));
    s.found.truncate(MOST);
    s.found
}

fn key(p: &Path) -> String {
    p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

struct Search {
    end: Instant,
    seen: HashSet<String>,
    found: Vec<Found>,
}

impl Search {
    fn look(&mut self, dir: &Path, depth: u32) {
        if Instant::now() > self.end || !self.seen.insert(key(dir)) {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        let (mut here, mut inside) = (Found { path: dir.into(), clips: 0, bytes: 0 }, vec![]);
        for e in entries.flatten() {
            let (Ok(kind), name) = (e.file_type(), e.file_name().to_string_lossy().to_lowercase()) else { continue };
            if kind.is_dir() && !name.starts_with('.') && !SKIP.contains(&name.as_str()) {
                inside.push(e.path());
            } else if kind.is_file() && crate::library::is_clip(&e.path()) {
                let bytes = e.metadata().map_or(0, |m| m.len());
                if bytes >= MIN_BYTES {
                    here.clips += 1;
                    here.bytes += bytes;
                }
            }
        }
        if here.clips > 0 {
            self.found.push(here);
        }
        if depth > 0 {
            inside.iter().for_each(|d| self.look(d, depth - 1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_big_videos_but_not_in_known_folders() {
        let root = std::env::temp_dir().join(format!("smc-folders-{}", std::process::id()));
        for (dir, len) in [("a/games", MIN_BYTES), ("a/small", 10), ("known/sub", MIN_BYTES), ("windows", MIN_BYTES)] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
            std::fs::File::create(root.join(dir).join("x.mp4")).unwrap().set_len(len).unwrap();
        }
        let mut s = Search { end: Instant::now() + TIME, seen: [key(&root.join("known"))].into(), found: vec![] };
        s.look(&root, 4);
        assert_eq!(s.found, [Found { path: root.join("a").join("games"), clips: 1, bytes: MIN_BYTES }]);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
