//! One running copy at a time: a second start only brings the first one to the front.

use windows::core::HSTRING;
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{
    CreateEventW, OpenEventW, SetEvent, WaitForSingleObject, EVENT_MODIFY_STATE, INFINITE,
};

/// Proof that this is the only copy. It stays so until the process ends.
#[derive(Debug)]
pub struct SingleInstance(());

impl SingleInstance {
    /// `None`: another copy with this name runs and was told to show itself. Otherwise `opened`
    /// runs (on its own thread) whenever a later copy is started.
    pub fn claim(name: &str, opened: impl Fn() + Send + 'static) -> crate::Result<Option<SingleInstance>> {
        // SAFETY: plain calls. The event is closed only when it is not ours to keep; ours lives
        // until the process ends, because the thread below waits on it.
        unsafe {
            let event = CreateEventW(None, false, false, &HSTRING::from(format!("Local\\{name}")))?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                SetEvent(event)?;
                let _ = CloseHandle(event);
                return Ok(None);
            }
            let event = event.0 as isize;
            std::thread::spawn(move || {
                while WaitForSingleObject(HANDLE(event as *mut _), INFINITE) == WAIT_OBJECT_0 {
                    opened();
                }
            });
            Ok(Some(SingleInstance(())))
        }
    }
}

/// Do what a second start would do, without becoming the only copy. False: none is running.
pub fn ask(name: &str) -> bool {
    open(name, true)
}

pub fn is_running(name: &str) -> bool {
    open(name, false)
}

fn open(name: &str, signal: bool) -> bool {
    // SAFETY: plain calls; the handle is closed right away.
    unsafe {
        let Ok(event) = OpenEventW(EVENT_MODIFY_STATE, false, &HSTRING::from(format!("Local\\{name}"))) else {
            return false;
        };
        let done = !signal || SetEvent(event).is_ok();
        let _ = CloseHandle(event);
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn the_second_copy_wakes_the_first() {
        let name = format!("smc-test-{}", std::process::id());
        let (tx, rx) = std::sync::mpsc::channel();
        let first = SingleInstance::claim(&name, move || tx.send(()).unwrap_or(())).unwrap();
        assert!(first.is_some());
        assert!(rx.recv_timeout(Duration::from_millis(50)).is_err());
        assert!(!ask("smc-nobody") && is_running(&name));
        assert!(SingleInstance::claim(&name, || ()).unwrap().is_none());
        assert!(rx.recv_timeout(Duration::from_secs(5)).is_ok());
        assert!(ask(&name) && rx.recv_timeout(Duration::from_secs(5)).is_ok());
    }
}
