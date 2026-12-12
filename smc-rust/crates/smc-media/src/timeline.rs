//! Keeps the pictures and waves of the timeline, so a clip that was open before shows them at once.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

/// About 30 MB.
const MOST: usize = 60;
const KIND: &[u8; 4] = b"SMT1";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Timeline {
    /// RGBA, all of one size.
    pub film: Vec<Vec<u8>>,
    /// Lines of equal length, values from 0 to 1.
    pub waves: Vec<Vec<f32>>,
}

/// The name changes with the file, so a changed clip is read again.
fn place(dir: &Path, clip: &Path) -> Option<PathBuf> {
    let about = clip.metadata().ok()?;
    let mut h = DefaultHasher::new();
    (clip, about.len(), about.modified().ok()).hash(&mut h);
    Some(dir.join(format!("{:016x}.bin", h.finish())))
}

pub fn load(dir: &Path, clip: &Path) -> Option<Timeline> {
    let raw = std::fs::read(place(dir, clip)?).ok()?;
    let (head, body) = raw.split_at_checked(16)?;
    let n = |i: usize| u32::from_le_bytes([head[i], head[i + 1], head[i + 2], 0]) as usize;
    let (pictures, pixels, lines, bins) = (n(4), n(7), n(10), n(13));
    let film = pictures * pixels * 3;
    if &head[..4] != KIND || body.len() != film + lines * bins || pixels == 0 || bins == 0 {
        return None;
    }
    let (film, waves) = body.split_at(film);
    let rgba = |p: &[u8]| p.chunks_exact(3).flat_map(|c| [c[0], c[1], c[2], 255]).collect();
    Some(Timeline {
        film: film.chunks_exact(pixels * 3).map(rgba).collect(),
        waves: waves.chunks_exact(bins).map(|l| l.iter().map(|v| f32::from(*v) / 255.0).collect()).collect(),
    })
}

/// Only a convenience: if it can not be written, the clip is read again next time.
pub fn save(dir: &Path, clip: &Path, t: &Timeline) {
    let (Some(file), Some(first)) = (place(dir, clip), t.film.first()) else { return };
    let bins = t.waves.first().map_or(1, Vec::len);
    let mut raw = KIND.to_vec();
    for n in [t.film.len(), first.len() / 4, t.waves.len(), bins] {
        raw.extend(&(n as u32).to_le_bytes()[..3]);
    }
    raw.extend(t.film.iter().flatten().enumerate().filter(|(i, _)| i % 4 != 3).map(|(_, v)| v));
    raw.extend(t.waves.iter().flatten().map(|v| (v * 255.0).round() as u8));
    let part = file.with_extension("part");
    if std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&part, raw)).and_then(|()| std::fs::rename(&part, &file)).is_err() {
        return;
    }
    let Ok(all) = std::fs::read_dir(dir) else { return };
    let mut all: Vec<_> = all.flatten().filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
    all.sort();
    for (_, old) in all.iter().rev().skip(MOST) {
        let _ = std::fs::remove_file(old);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_timeline_comes_back_until_the_clip_changes() {
        let d = std::env::temp_dir().join(format!("smc-timeline-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (clip, store) = (d.join("مقطع.mp4"), d.join("timeline"));
        std::fs::write(&clip, "one").unwrap();
        let t = Timeline { film: vec![vec![9, 8, 7, 255, 1, 2, 3, 255]; 3], waves: vec![vec![0.0, 1.0, 0.2]; 2] };
        assert_eq!(load(&store, &clip), None);
        save(&store, &clip, &t);
        assert_eq!(load(&store, &clip), Some(t.clone()));
        let silent = Timeline { waves: vec![], ..t };
        save(&store, &clip, &silent);
        assert_eq!(load(&store, &clip), Some(silent));
        std::fs::write(&clip, "another").unwrap();
        assert_eq!(load(&store, &clip), None);
        let _ = std::fs::remove_dir_all(&d);
    }
}
