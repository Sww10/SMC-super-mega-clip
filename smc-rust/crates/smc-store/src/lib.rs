//! Persistent state: settings and statistics.

use std::io::Write;
use std::path::{Path, PathBuf};

pub mod settings;
pub mod stats;

pub use settings::{LoadOutcome, Settings, WINDOWS_KEYS};

/// Write a temp file in the same folder, flush it to disk, then replace the target. A crash or
/// power cut can never leave a half-written file.
fn write_whole(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.write_all(b"\n")?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}
