//! "Is this clip finished being written?" A file is ready when nobody else holds it open and its
//! size has stopped changing. Probing a half-written file is what produced clips with no
//! duration or thumbnail in the Python app.

use std::fs::OpenOptions;
use std::path::Path;
use std::time::{Duration, Instant};

/// Open the file exclusively (Windows: share mode 0 fails while OBS still writes it).
pub fn is_unlocked(path: &Path) -> bool {
    let mut o = OpenOptions::new();
    o.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        o.share_mode(0);
    }
    o.open(path).is_ok()
}

/// Wait until the file is unlocked, non-empty and its size is stable for one poll interval.
pub fn wait_ready(path: &Path, timeout: Duration, poll: Duration) -> bool {
    let start = Instant::now();
    let mut last: Option<u64> = None;
    while start.elapsed() < timeout {
        if let Ok(md) = std::fs::metadata(path) {
            let len = md.len();
            if len > 0 && Some(len) == last && is_unlocked(path) {
                return true;
            }
            last = Some(len);
        }
        std::thread::sleep(poll);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn a_finished_file_becomes_ready() {
        let p = std::env::temp_dir().join(format!("smc_ready_{}.bin", std::process::id()));
        std::fs::write(&p, b"hello").unwrap();
        assert!(wait_ready(&p, Duration::from_secs(2), Duration::from_millis(20)));
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn missing_or_empty_files_are_never_ready() {
        let p = std::env::temp_dir().join(format!("smc_ready_none_{}.bin", std::process::id()));
        assert!(!wait_ready(&p, Duration::from_millis(100), Duration::from_millis(20)));
        std::fs::File::create(&p).unwrap().flush().unwrap();
        assert!(!wait_ready(&p, Duration::from_millis(100), Duration::from_millis(20)));
        let _ = std::fs::remove_file(p);
    }

    /// The real Windows case: a recorder still has the file open (sharing it for reading, like OBS).
    #[cfg(windows)]
    #[test]
    fn a_file_still_open_for_writing_is_not_ready_until_closed() {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        const FILE_SHARE_WRITE: u32 = 2;
        let p = std::env::temp_dir().join(format!("smc_ready_open_{}.bin", std::process::id()));
        for share in [0, FILE_SHARE_READ, FILE_SHARE_READ | FILE_SHARE_WRITE] {
            let mut w = OpenOptions::new().write(true).create(true).truncate(true).share_mode(share).open(&p).unwrap();
            w.write_all(b"half a clip").unwrap();
            w.flush().unwrap();
            assert!(!is_unlocked(&p), "share mode {share}");
            assert!(!wait_ready(&p, Duration::from_millis(150), Duration::from_millis(20)), "share mode {share}");
            drop(w);
            assert!(wait_ready(&p, Duration::from_secs(2), Duration::from_millis(20)), "share mode {share}");
        }
        let _ = std::fs::remove_file(p);
    }
}
