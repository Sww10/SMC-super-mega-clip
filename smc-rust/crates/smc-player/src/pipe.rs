//! Pictures from FFmpeg, for clips Windows has no decoder for: HEVC and AV1 need extras from its
//! store, and other recorders use them. FFmpeg comes with SMC and hands the pictures over one by one.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};

use smc_media::Tools;

/// More would be too much to hand over 60 times per second.
const MOST_LINES: u32 = 1440;
const MOST_FPS: f64 = 60.0;

pub struct Pipe {
    tools: Tools,
    file: PathBuf,
    pub size: (u32, u32),
    pub fps: f64,
    pub duration: f64,
    /// The graphics card helps with decoding, until it turns out that it can not.
    card: bool,
    child: Option<Child>,
    start: f64,
    count: u64,
    first: Option<Vec<u8>>,
}

/// Even, as the colours are stored for two by two points, and not too large.
fn size(w: u32, h: u32) -> (u32, u32) {
    let (w, h) = if h > MOST_LINES { (w * MOST_LINES / h, MOST_LINES) } else { (w, h) };
    (w.max(2) & !1, h.max(2) & !1)
}

impl Pipe {
    pub fn open(tools: &Tools, file: &Path) -> Option<Pipe> {
        let info = tools.probe(file).ok().filter(|i| i.width > 0 && i.height > 0 && i.duration > 0.0)?;
        // Recorders leave pictures out now and then, so the average is a bit below the real rate.
        let fps = if info.fps < 1.0 { MOST_FPS } else { info.fps.ceil().min(MOST_FPS) };
        Some(Pipe {
            tools: tools.clone(),
            file: file.to_path_buf(),
            size: size(info.width, info.height),
            fps,
            duration: info.duration,
            card: true,
            child: None,
            start: 0.0,
            count: 0,
            first: None,
        })
    }

    fn stop(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        self.first = None;
    }

    /// Whether there is a picture at or after `at`.
    fn begin(&mut self, at: f64) -> bool {
        self.stop();
        let n = (at.max(0.0) * self.fps + 0.03).floor();
        (self.start, self.count) = (n / self.fps, 0);
        let mut args: Vec<String> = ["-v", "error", "-nostdin"].map(String::from).into();
        if self.card {
            args.extend(["-hwaccel", "d3d11va"].map(String::from));
        }
        if n > 0.0 {
            // A little early, so the picture of exactly this moment is not lost to rounding.
            args.extend(["-ss".into(), format!("{:.6}", self.start - 0.25 / self.fps)]);
        }
        args.extend(["-i".into(), self.file.to_string_lossy().into_owned()]);
        args.extend(["-map", "0:V:0", "-an", "-sn", "-dn", "-vf"].map(String::from));
        let (w, h) = self.size;
        args.push(format!("fps={}:start_time=0,scale={w}:{h}:out_range=tv,format=nv12", self.fps));
        args.extend(["-f", "rawvideo", "pipe:1"].map(String::from));
        self.child = self.tools.command("ffmpeg", &args).stderr(Stdio::null()).spawn().ok();
        self.first = self.take();
        self.first.is_some()
    }

    fn take(&mut self) -> Option<Vec<u8>> {
        let mut data = vec![0; self.size.0 as usize * self.size.1 as usize * 3 / 2];
        self.child.as_mut()?.stdout.as_mut()?.read_exact(&mut data).ok()?;
        Some(data)
    }

    /// False if the clip has no picture that can be read at all.
    pub fn jump(&mut self, to: f64) -> bool {
        if self.begin(to) {
            return true;
        }
        if self.card && to < self.duration - 1.0 {
            self.card = false;
            if self.begin(to) {
                return true;
            }
        }
        // The last picture can be a good while before the end of the sound.
        [1.0, 5.0, f64::INFINITY].into_iter().any(|back| self.begin(to - back))
    }

    pub fn read(&mut self) -> Option<(Vec<u8>, f64)> {
        let data = self.first.take().or_else(|| self.take())?;
        let at = self.start + self.count as f64 / self.fps;
        self.count += 1;
        Some((data, at))
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_even_and_not_too_large() {
        assert_eq!(size(1920, 1080), (1920, 1080));
        assert_eq!(size(3840, 2160), (2560, 1440));
        assert_eq!(size(1367, 769), (1366, 768));
    }

    #[test]
    fn jumps_give_the_picture_of_that_moment() {
        let Some(tools) = Tools::locate(Path::new(".")) else { return eprintln!("skipped: no ffmpeg") };
        let file = std::env::temp_dir().join(format!("smc-pipe-{}.mp4", std::process::id()));
        // Every picture is as bright as its number; the sound goes on for longer.
        let made = std::process::Command::new(&tools.ffmpeg)
            .args(["-y", "-v", "error", "-f", "lavfi", "-i", "color=black:s=320x180:r=30:d=4,format=yuv420p,geq=lum='16+N':cb=128:cr=128"])
            .args(["-f", "lavfi", "-i", "anullsrc=r=48000:d=6", "-c:v", "libx265", "-x265-params", "log-level=none", "-crf", "5", "-c:a", "aac"])
            .arg(&file)
            .status();
        assert!(made.unwrap().success());
        let mut p = Pipe::open(&tools, &file).unwrap();
        assert_eq!((p.size, p.fps), ((320, 180), 30.0));
        let number = |d: &[u8]| i32::from(d[320 * 90 + 160]) - 16;
        for n in [0, 1, 45, 100, 7] {
            assert!(p.jump(f64::from(n) / 30.0));
            for k in n..n + 3 {
                let (d, at) = p.read().unwrap();
                assert!((number(&d) - k).abs() <= 1 && (at - f64::from(k) / 30.0).abs() < 0.001, "{n} {k} {at} {}", number(&d));
            }
        }
        // Behind the last picture: that one is found on the way to the end.
        assert!(p.jump(5.9));
        let last = std::iter::from_fn(|| p.read()).last().unwrap();
        assert!((number(&last.0) - 119).abs() <= 1, "{}", last.1);
        drop(p);
        std::fs::remove_file(file).unwrap();
    }
}
