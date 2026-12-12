use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

#[derive(Debug)]
pub enum MediaError {
    /// ffmpeg / ffprobe could not be started.
    ToolMissing(String),
    /// The tool ran and failed; carries the tail of its error output.
    ToolFailed { tool: &'static str, status: Option<i32>, stderr: String },
    /// The tool's output could not be understood.
    BadOutput(&'static str),
    Io(std::io::Error),
}

impl std::fmt::Display for MediaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MediaError::ToolMissing(t) => write!(f, "{t} not found"),
            MediaError::ToolFailed { tool, status, stderr } => write!(f, "{tool} failed ({status:?}): {stderr}"),
            MediaError::BadOutput(w) => write!(f, "unreadable tool output: {w}"),
            MediaError::Io(e) => write!(f, "{e}"),
        }
    }
}
impl std::error::Error for MediaError {}
impl From<std::io::Error> for MediaError {
    fn from(e: std::io::Error) -> Self {
        MediaError::Io(e)
    }
}

/// Where ffmpeg and ffprobe live.
#[derive(Clone, Debug)]
pub struct Tools {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
}

impl Tools {
    /// Use the given binaries.
    pub fn new(ffmpeg: impl Into<PathBuf>, ffprobe: impl Into<PathBuf>) -> Tools {
        Tools { ffmpeg: ffmpeg.into(), ffprobe: ffprobe.into() }
    }

    /// Look next to the app first (bundled), then on PATH.
    pub fn locate(app_dir: &Path) -> Option<Tools> {
        let exe = |n: &str| if cfg!(windows) { format!("{n}.exe") } else { n.to_string() };
        let pick = |name: &str| -> Option<PathBuf> {
            for dir in [app_dir.join("ffmpeg"), app_dir.join("bin"), app_dir.to_path_buf()] {
                let p = dir.join(exe(name));
                if p.is_file() {
                    return Some(p);
                }
            }
            let path = std::env::var_os("PATH")?;
            std::env::split_paths(&path).map(|d| d.join(exe(name))).find(|p| p.is_file())
        };
        Some(Tools { ffmpeg: pick("ffmpeg")?, ffprobe: pick("ffprobe")? })
    }

    /// Ready to start, with all output piped.
    pub(crate) fn command(&self, tool: &str, args: &[String]) -> Command {
        let mut cmd = Command::new(if tool == "ffprobe" { &self.ffprobe } else { &self.ffmpeg });
        cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: never flash a console
        }
        cmd
    }

    /// `run` for ffmpeg, behind everything else: several of these work at once, maybe next to a game.
    pub(crate) fn run_quietly(&self, args: &[String]) -> Option<Vec<u8>> {
        let mut cmd = self.command("ffmpeg", args);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000 | 0x4000); // CREATE_NO_WINDOW, BELOW_NORMAL_PRIORITY_CLASS
        }
        cmd.output().ok().filter(|o| o.status.success()).map(|o| o.stdout)
    }

    pub(crate) fn run(&self, tool: &'static str, args: &[String]) -> Result<Output, MediaError> {
        let mut cmd = self.command(tool, args);
        let out = cmd.output().map_err(|_| MediaError::ToolMissing(cmd.get_program().to_string_lossy().into_owned()))?;
        if out.status.success() {
            Ok(out)
        } else {
            let err = String::from_utf8_lossy(&out.stderr);
            let tail: String = err.lines().rev().take(6).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
            Err(MediaError::ToolFailed { tool, status: out.status.code(), stderr: tail })
        }
    }
}

pub(crate) fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}
