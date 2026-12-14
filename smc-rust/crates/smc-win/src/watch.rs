//! Says when a file came into some folders, left them or got another name.

use std::path::PathBuf;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::core::HSTRING;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Storage::FileSystem::{
    FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification, FILE_NOTIFY_CHANGE_FILE_NAME,
};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects, INFINITE};

/// Windows waits for 64 things at once.
const MOST: usize = 60;
/// Files often come in groups, and are written after they appeared.
const QUIET: Duration = Duration::from_millis(900);
/// But while a big archive is unpacked nobody waits for its end.
const LONGEST: Duration = Duration::from_secs(8);

/// Ends when it is dropped.
pub struct Watch {
    stop: isize,
    thread: Option<JoinHandle<()>>,
}

impl Watch {
    /// `changed` runs on a thread of its own.
    pub fn start(dirs: Vec<PathBuf>, changed: impl Fn() + Send + 'static) -> std::io::Result<Watch> {
        // SAFETY: plain call; the handle is closed in `drop`, after the thread that uses it has ended.
        let stop = unsafe { CreateEventW(None, true, false, None) }.map_err(std::io::Error::other)?.0 as isize;
        let thread = std::thread::Builder::new().name("smc-watch".into()).spawn(move || {
            // SAFETY: the handles live on this thread; the event lives longer than it.
            unsafe { run(HANDLE(stop as *mut _), &dirs, &changed) }
        })?;
        Ok(Watch { stop, thread: Some(thread) })
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let event = HANDLE(self.stop as *mut _);
        // SAFETY: the event was made in `start` and is closed only here.
        unsafe {
            let _ = SetEvent(event);
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
            let _ = CloseHandle(event);
        }
    }
}

unsafe fn run(stop: HANDLE, dirs: &[PathBuf], changed: &dyn Fn()) {
    let mut all = vec![stop];
    for d in dirs.iter().take(MOST) {
        if let Ok(h) = FindFirstChangeNotificationW(&HSTRING::from(d.as_os_str()), true, FILE_NOTIFY_CHANGE_FILE_NAME) {
            all.push(h);
        }
    }
    let mut first: Option<Instant> = None;
    loop {
        let wait = if first.is_some() { QUIET.as_millis() as u32 } else { INFINITE };
        let what = WaitForMultipleObjects(&all, false, wait);
        let late = first.is_some_and(|f| f.elapsed() > LONGEST);
        if what == WAIT_TIMEOUT || late {
            first = None;
            changed();
        }
        if what == WAIT_TIMEOUT {
            continue;
        }
        let which = what.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
        if which == 0 || which >= all.len() {
            break;
        }
        first.get_or_insert_with(Instant::now);
        // Its folder is gone, or the drive.
        if FindNextChangeNotification(all[which]).is_err() {
            let _ = FindCloseChangeNotification(all.remove(which));
        }
    }
    all.into_iter().skip(1).for_each(|h| drop(FindCloseChangeNotification(h)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_file_is_seen_soon() {
        let d = std::env::temp_dir().join(format!("smc-watch-{}", std::process::id()));
        std::fs::create_dir_all(d.join("inside")).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let w = Watch::start(vec![d.clone(), d.join("not there")], move || tx.send(()).unwrap()).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        std::fs::write(d.join("inside/a.png"), "x").unwrap();
        std::fs::write(d.join("inside/b.png"), "x").unwrap();
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(1500)).is_err(), "said once");
        drop(w);
        std::fs::remove_dir_all(d).unwrap();
    }
}
