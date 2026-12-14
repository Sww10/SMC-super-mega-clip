//! From the file OBS wrote to finished clips: wait, file under the game, cut to length.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use smc_core::replay::derived_name;
use smc_media::ready::wait_ready;
use smc_media::{MediaError, Tools};

/// How long to keep trying while something else (an antivirus, a preview) holds the file.
const PATIENCE: Duration = Duration::from_secs(15);
const PAUSE: Duration = Duration::from_millis(300);
/// Not worth a cut.
const CLOSE_ENOUGH: f64 = 0.25;

#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    /// What OBS wrote.
    pub raw: PathBuf,
    pub game: String,
    /// Put it in a folder named after the game, with the game in its name.
    pub sort_into: Option<PathBuf>,
    /// Replay lengths asked for, longest first. Empty for a normal recording.
    pub lengths: Vec<u32>,
    /// Moments the user marked, in seconds before the end.
    pub marks: Vec<f64>,
}

#[derive(Debug, Default, PartialEq)]
pub struct Finished {
    pub clips: Vec<PathBuf>,
    /// Something went wrong, but the footage is safe.
    pub problem: Option<String>,
}

/// Blocks until the clips are complete.
pub fn finish(tools: Option<&Tools>, job: &Job) -> Finished {
    if !wait_ready(&job.raw, Duration::from_secs(60), Duration::from_millis(150)) {
        return Finished { clips: vec![], problem: Some(format!("{} is missing or still in use", name(&job.raw))) };
    }
    let mut problem = None;
    let path = match &job.sort_into {
        None => job.raw.clone(),
        Some(dir) => match file_under(&job.raw, dir, &job.game) {
            Ok(p) => p,
            Err(e) => {
                problem = Some(format!("the clip could not be moved: {e}"));
                job.raw.clone()
            }
        },
    };
    let mut done = Finished { clips: vec![path.clone()], problem };
    let Some((longest, others)) = job.lengths.split_first() else { return done };
    let Some(tools) = tools else {
        done.problem = Some("ffmpeg is missing, so the clip was not cut to length".into());
        return done;
    };
    // The short ones first, from the untouched file.
    for secs in others {
        match with_patience(|| cut(tools, &path, *secs)) {
            Ok(Some(tmp)) => {
                let (stem, ext) = parts(&path);
                let to = free_name(&path.with_file_name(derived_name(&stem, *secs, &ext)));
                match std::fs::rename(&tmp, &to) {
                    Ok(()) => done.clips.push(to),
                    Err(e) => done.problem = Some(format!("the {secs} s clip was not saved: {e}")),
                }
            }
            Ok(None) => {} // the buffer was not longer than this: it would be the same clip again
            Err(e) => done.problem = Some(format!("the {secs} s clip was not made: {e}")),
        }
    }
    let cut_to_longest = with_patience(|| cut(tools, &path, *longest)).map_err(|e| e.to_string()).and_then(|tmp| {
        let Some(tmp) = tmp else { return Ok(()) };
        with_patience(|| std::fs::rename(&tmp, &path)).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            e.to_string()
        })
    });
    if let Err(e) = cut_to_longest {
        done.problem = Some(format!("the clip kept its full length: {e}"));
    }
    done
}

/// The last `secs` seconds as a new file next to `src`; `None` if `src` is not longer than that.
fn cut(tools: &Tools, src: &Path, secs: u32) -> Result<Option<PathBuf>, MediaError> {
    let want = f64::from(secs);
    if tools.probe(src)?.duration <= want + CLOSE_ENOUGH {
        return Ok(None);
    }
    let (stem, ext) = parts(src);
    let tmp = src.with_file_name(format!("{stem}~cut{secs}.{ext}"));
    match tools.cut_last(src, &tmp, want) {
        Ok(_) => Ok(Some(tmp)),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

fn with_patience<T, E>(mut f: impl FnMut() -> Result<T, E>) -> Result<T, E> {
    let end = Instant::now() + PATIENCE;
    loop {
        match f() {
            Err(_) if Instant::now() < end => std::thread::sleep(PAUSE),
            r => return r,
        }
    }
}

/// Move to `<dir>/<game>/<game> - <date and time>.mp4`.
fn file_under(raw: &Path, dir: &Path, game: &str) -> std::io::Result<PathBuf> {
    let game = folder_name(game);
    let (stem, ext) = parts(raw);
    let when = stem.strip_prefix("Replay ").unwrap_or(&stem);
    let folder = dir.join(&game);
    std::fs::create_dir_all(&folder)?;
    let to = free_name(&folder.join(format!("{game} - {when}.{ext}")));
    with_patience(|| std::fs::rename(raw, &to))?;
    Ok(to)
}

/// A name Windows accepts for a folder.
fn folder_name(game: &str) -> String {
    let ok: String = game.chars().filter(|c| !c.is_control() && !"\\/:*?\"<>|".contains(*c)).collect();
    let ok = ok.trim().trim_end_matches('.').trim_end();
    if ok.is_empty() { smc_core::games::DESKTOP.into() } else { ok.into() }
}

/// `x.mp4`, or `x (2).mp4` if that exists: never overwrite a clip.
pub(crate) fn free_name(path: &Path) -> PathBuf {
    let (stem, ext) = parts(path);
    let numbered = (2..).map(|n| path.with_file_name(format!("{stem} ({n}).{ext}")));
    std::iter::once(path.to_path_buf()).chain(numbered).find(|p| !p.exists()).unwrap_or_else(|| path.into())
}

fn parts(p: &Path) -> (String, String) {
    let text = |o: Option<&std::ffi::OsStr>| o.unwrap_or_default().to_string_lossy().into_owned();
    (text(p.file_stem()), text(p.extension()))
}

fn name(p: &Path) -> String {
    p.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Dir {
            let d = std::env::temp_dir().join(format!("smc مقطع {name} {}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Dir(d)
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| name(&e.unwrap().path())).collect();
        v.sort();
        v
    }

    #[test]
    fn a_recording_is_filed_under_its_game_and_never_overwrites() {
        let d = Dir::new("file");
        let raw = d.0.join("Replay 2026-12-12 10-00-00.mp4");
        let job = Job { raw: raw.clone(), game: "R.E.P.O.: \"x\"".into(), sort_into: Some(d.0.clone()), lengths: vec![], marks: vec![] };
        for _ in 0..2 {
            std::fs::write(&raw, b"footage").unwrap();
            assert_eq!(finish(None, &job).problem, None);
        }
        let folder = "R.E.P.O. x";
        assert_eq!(
            names(&d.0.join(folder)),
            [format!("{folder} - 2026-12-12 10-00-00 (2).mp4"), format!("{folder} - 2026-12-12 10-00-00.mp4")]
        );
        assert_eq!(folder_name(" .. "), "Desktop");
    }

    #[test]
    fn one_replay_gives_every_length_asked_for() {
        let Some(tools) = Tools::locate(Path::new(".")) else { return eprintln!("skipped: no ffmpeg") };
        let d = Dir::new("cut");
        let raw = d.0.join("Replay t.mp4");
        let made = std::process::Command::new(&tools.ffmpeg)
            .args(["-v", "error", "-f", "lavfi", "-i", "testsrc=s=160x90:r=30:d=20", "-g", "30", "-pix_fmt", "yuv420p"])
            .arg(&raw)
            .status();
        assert!(made.unwrap().success());
        let job = Job { raw, game: "G".into(), sort_into: Some(d.0.clone()), lengths: vec![12, 5], marks: vec![] };
        let done = finish(Some(&tools), &job);
        assert_eq!(done.problem, None);
        let secs: Vec<f64> = done.clips.iter().map(|c| tools.probe(c).unwrap().duration).collect();
        assert!((11.0..=12.3).contains(&secs[0]) && (4.0..=5.3).contains(&secs[1]), "{secs:?}");
        assert_eq!(names(&d.0.join("G")), ["G - t [last 0-05].mp4", "G - t.mp4"], "nothing left over");

        // Both longer than the file: one clip, not the same one twice.
        let job = Job { raw: done.clips[1].clone(), sort_into: None, lengths: vec![60, 30], ..job };
        assert_eq!(finish(Some(&tools), &job).clips.len(), 1);
    }

    #[test]
    fn without_ffmpeg_the_footage_is_kept() {
        let d = Dir::new("keep");
        let raw = d.0.join("a.mp4");
        std::fs::write(&raw, b"footage").unwrap();
        let done = finish(None, &Job { raw: raw.clone(), game: "G".into(), sort_into: None, lengths: vec![30], marks: vec![] });
        assert_eq!(done.clips, std::slice::from_ref(&raw));
        assert!(done.problem.unwrap().contains("ffmpeg") && raw.exists());
    }
}
