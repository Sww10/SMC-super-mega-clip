//! "Save the last N seconds" without re-encoding.

use std::path::Path;

use smc_core::replay::{plan_cut, CutPlan};

use crate::tools::{s, MediaError, Tools};

/// A cut may overshoot the request by this much before we try again (container seek rounding).
const TOLERANCE: f64 = 0.25;
/// On a retry, start this much later, then twice as much and so on.
const RETRY_PAD: f64 = 0.6;
const RETRIES: i32 = 4;

impl Tools {
    /// Stream-copy `[start, start+length)` of `src` into `dst`, keeping EVERY stream (all four audio tracks).
    pub fn trim_copy(&self, src: &Path, dst: &Path, start: f64, length: f64) -> Result<(), MediaError> {
        let mut args: Vec<String> = [
            "-y", "-v", "error", "-ss", &format!("{start:.3}"), "-i", &s(src), "-t", &format!("{length:.3}"), "-map",
            "0", "-c", "copy", "-avoid_negative_ts", "make_zero",
        ]
        .map(String::from)
        .into();
        args.extend(self.video_tag(src, dst));
        args.push(s(dst));
        self.run("ffmpeg", &args).map(drop)
    }

    /// Windows plays HEVC in an mp4 only under this name, which FFmpeg does not give it by itself.
    pub(crate) fn video_tag(&self, src: &Path, dst: &Path) -> Vec<String> {
        let mp4 = dst.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4"));
        let hevc = mp4 && self.probe(src).is_ok_and(|i| i.video_codec == "hevc");
        if hevc { ["-tag:v", "hvc1"].map(String::from).into() } else { vec![] }
    }

    /// Make `dst` the last `want` seconds of `src`, never longer than asked.
    /// Returns the plan that was used and the real length of the result.
    pub fn cut_last(&self, src: &Path, dst: &Path, want: f64) -> Result<(CutPlan, f64), MediaError> {
        let info = self.probe(src)?;
        if info.duration <= 0.0 {
            return Err(MediaError::BadOutput("source has no duration"));
        }
        let keys = self.keyframes(src).unwrap_or_default();
        let mut plan = plan_cut(info.duration, want, &keys);
        if plan.whole {
            std::fs::copy(src, dst)?;
            return Ok((plan, info.duration));
        }
        self.trim_copy(src, dst, plan.start, plan.length)?;
        let mut got = self.probe(dst)?.duration;
        // Without known keyframes it begins at the one BEFORE the point: start later until it fits.
        let first = plan.start;
        for n in 0..RETRIES {
            let start = first + RETRY_PAD * f64::from(1 << n);
            if got <= want + TOLERANCE || start >= info.duration - 1.0 {
                break;
            }
            plan = CutPlan { start, length: info.duration - start, whole: false };
            self.trim_copy(src, dst, plan.start, plan.length)?;
            got = self.probe(dst)?.duration;
        }
        Ok((plan, got))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn tools() -> Option<Tools> {
        let t = Tools::locate(Path::new("."))?;
        Command::new(&t.ffmpeg).arg("-version").output().ok()?;
        Some(t)
    }

    /// 20 s test clip, 30 fps, a keyframe every 2 s, two audio tracks.
    fn make_clip(t: &Tools, name: &str, ext: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("smc_cut_{name}_{}.{ext}", std::process::id()));
        let _ = std::fs::remove_file(&p);
        let st = Command::new(&t.ffmpeg)
            .args([
                "-y", "-v", "error", "-f", "lavfi", "-i", "testsrc=size=320x180:rate=30:duration=20",
                "-f", "lavfi", "-i", "sine=frequency=440:duration=20", "-f", "lavfi", "-i", "sine=frequency=880:duration=20",
                "-map", "0:v", "-map", "1:a", "-map", "2:a", "-c:v", "libx264", "-preset", "ultrafast", "-g", "60",
                "-keyint_min", "60", "-sc_threshold", "0", "-c:a", "aac",
            ])
            .arg(&p)
            .status()
            .unwrap();
        assert!(st.success());
        p
    }

    #[test]
    fn real_cut_is_never_longer_than_asked() {
        let Some(t) = tools() else {
            eprintln!("ffmpeg not available, skipping");
            return;
        };
        for ext in ["mkv", "mp4"] {
            let src = make_clip(&t, "src", ext);
            for want in [3.0, 5.0, 10.0, 7.5] {
                let dst = std::env::temp_dir().join(format!("smc_cut_out_{want}_{}.{ext}", std::process::id()));
                let (_plan, got) = t.cut_last(&src, &dst, want).unwrap();
                assert!(got <= want + TOLERANCE, "{ext}: wanted {want}, got {got}");
                assert!(got >= want - 2.2, "{ext}: wanted {want}, only got {got} (more than one GOP short)");
                let info = t.probe(&dst).unwrap();
                assert_eq!(info.audio.len(), 2, "all audio tracks must survive");
                let _ = std::fs::remove_file(dst);
            }
            let _ = std::fs::remove_file(src);
        }
    }

    #[test]
    fn short_source_is_copied_whole() {
        let Some(t) = tools() else { return };
        let src = make_clip(&t, "short", "mkv");
        let dst = std::env::temp_dir().join(format!("smc_cut_whole_{}.mkv", std::process::id()));
        let (plan, got) = t.cut_last(&src, &dst, 60.0).unwrap();
        assert!(plan.whole);
        assert!((got - 20.0).abs() < 0.5);
        let _ = std::fs::remove_file(src);
        let _ = std::fs::remove_file(dst);
    }

    #[test]
    fn probe_keyframes_and_thumbnail_on_a_real_file() {
        let Some(t) = tools() else { return };
        let src = make_clip(&t, "probe", "mkv");
        let info = t.probe(&src).unwrap();
        assert_eq!((info.width, info.height), (320, 180));
        assert!((info.duration - 20.0).abs() < 0.5);
        let keys = t.keyframes(&src).unwrap();
        assert_eq!(keys.first().copied(), Some(0.0));
        assert!(keys.windows(2).all(|w| (w[1] - w[0] - 2.0).abs() < 0.1), "{keys:?}");
        let jpg = std::env::temp_dir().join(format!("smc_thumb_{}.jpg", std::process::id()));
        t.thumbnail(&src, &jpg, 5.0, 160).unwrap();
        assert!(std::fs::metadata(&jpg).unwrap().len() > 100);
        let _ = std::fs::remove_file(src);
        let _ = std::fs::remove_file(jpg);
    }

    #[test]
    fn missing_tool_is_a_clean_error() {
        let t = Tools::new("/no/such/ffmpeg", "/no/such/ffprobe");
        assert!(matches!(t.probe(Path::new("x.mkv")), Err(MediaError::ToolMissing(_))));
    }
}
