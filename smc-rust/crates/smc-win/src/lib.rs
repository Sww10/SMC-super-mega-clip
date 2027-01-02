//! Everything that is specific to Windows, kept thin. Decisions (which key, which microphone)
//! live in `smc-core` / `smc-audio`; this crate only asks Windows and reports back.
//!
//! Workers never call back into the app: they send plain messages over a channel, so a slow
//! handler can not delay the next key press and the UI thread is never blocked.
//!
//! On other systems the crate is empty, so the rest of the workspace still builds there.
#![cfg(windows)]

pub mod admin;
pub mod apps;
pub mod autostart;
pub mod bin;
pub mod capture;
pub mod dpi;
pub mod explorer;
pub mod files;
pub mod folder;
pub mod hash;
pub mod hotkeys;
pub mod http;
pub mod keys;
pub mod mic;
pub mod monitor;
pub mod network;
pub mod notice;
pub mod pc;
pub mod record;
pub mod screen;
pub mod single;
pub mod snip;
pub mod sound;
pub mod tray;
pub mod watch;
pub mod words;

pub use hotkeys::{Binding, HotkeyManager};
pub use mic::WasapiMics;
pub use tray::{MenuItem, Tray};
pub use windows::core::{Error, Result};

/// NUL-terminated UTF-16, for Win32 calls.
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

#[cfg(test)]
mod testreg {
    use windows_registry::CURRENT_USER;

    /// A private registry key for one test, removed at the end. The user's real entries (an
    /// installed SMC!) are never touched.
    pub struct Scratch(pub String);

    impl Scratch {
        pub fn new(name: &str) -> Scratch {
            let path = format!(r"Software\SMC_unit_test_{}_{name}", std::process::id());
            CURRENT_USER.create(&path).unwrap();
            Scratch(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = CURRENT_USER.remove_tree(&self.0);
        }
    }
}
