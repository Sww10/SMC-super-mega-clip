//! New versions. SMC looks for them by itself, but installs one only when the user says so.
//!
//! The manifest (version.json) is the one the Python app reads, with one more line: the SHA-256 of
//! the installer. Without it, or if the file does not match, nothing is started.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use slint::{ComponentHandle, TimerMode};
use smc_core::version::is_newer;
use smc_json::{parse, Value};
use smc_win::{files, hash, http};

use crate::{on_ui, with_app, App, Kind, Prefs};

pub(crate) const VERSION: &str = env!("CARGO_PKG_VERSION");
const DOWNLOADS: &str = "https://github.com/Sww10/SMC-super-mega-clip/releases/latest";
const FIRST_LOOK: Duration = Duration::from_secs(20);
const NEXT_LOOK: Duration = Duration::from_secs(12 * 3600);

#[derive(Clone, Debug, PartialEq, Eq)]
struct Release {
    version: String,
    installer: String,
    sha256: String,
}

#[derive(Default)]
pub(crate) struct Updates {
    timer: slint::Timer,
    found: RefCell<Option<Release>>,
    busy: Cell<bool>,
    /// The user was told about this version already.
    told: RefCell<String>,
    /// Started when everything else has ended.
    ready: RefCell<Option<PathBuf>>,
}

/// Only an installed copy can be replaced by the installer.
fn installed_in() -> Option<PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    dir.join("_engine").join("obs").is_dir().then_some(dir)
}

fn read(manifest: &str) -> Option<Release> {
    let v = parse(manifest).ok()?;
    let text = |k| v.get(k).and_then(Value::as_str).unwrap_or_default().trim().to_string();
    let sha256 = text("installer_sha256").to_lowercase();
    let good = sha256.len() == 64 && sha256.bytes().all(|b| b.is_ascii_hexdigit());
    Some(Release {
        version: Some(text("version")).filter(|v| !v.is_empty())?,
        installer: text("installer_url"),
        sha256: if good { sha256 } else { String::new() },
    })
}

/// A web address, or a file on this PC for trying things out.
fn look(from: &str) -> Result<Release, String> {
    let text = if from.starts_with("https://") {
        let a = http::send("GET", from, &[], http::Body::default(), |_, _| true).map_err(|_| "No connection".to_string())?;
        if a.status != 200 {
            return Err(format!("The server answered {}", a.status));
        }
        a.text
    } else {
        std::fs::read_to_string(from).map_err(|e| e.to_string())?
    };
    read(&text).ok_or_else(|| "The answer makes no sense".into())
}

fn fetch(r: &Release, from: &str, dir: &Path, mut progress: impl FnMut(u64, u64) -> bool) -> Result<PathBuf, String> {
    if r.sha256.is_empty() {
        return Err("This version can not be checked. Download it from the website".into());
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let to = dir.join("SMC_Setup.exe");
    if r.installer.starts_with("https://") {
        let a = http::download(&r.installer, &to, &mut progress).map_err(|e| match e {
            http::HttpError::File(e) => e.to_string(),
            _ => "The connection broke".into(),
        })?;
        if a != 200 {
            return Err(format!("The server answered {a}"));
        }
    } else if !from.starts_with("https://") {
        std::fs::copy(&r.installer, &to).map_err(|e| e.to_string())?; // the manifest is a file, too
    } else {
        return Err("The address of the new version is not safe".into());
    }
    if hash::sha256(&to).map_err(|e| e.to_string())? != r.sha256 {
        let _ = std::fs::remove_file(&to);
        return Err("The downloaded file is not the right one. Try again later".into());
    }
    Ok(to)
}

impl App {
    fn update_dir(&self) -> PathBuf {
        self.data.join("update")
    }

    pub(crate) fn start_updates(&self) {
        let dir = self.update_dir();
        if dir.is_dir() {
            self.toast(Kind::Done, "SMC was updated", &format!("This is version {VERSION}"));
            std::thread::spawn(move || {
                std::thread::sleep(FIRST_LOOK); // the installer may still be running
                let _ = std::fs::remove_dir_all(dir);
            });
        }
        self.updates.timer.start(TimerMode::SingleShot, FIRST_LOOK, || {
            with_app(|a| {
                a.look_for_update(false);
                a.updates.timer.start(TimerMode::Repeated, NEXT_LOOK, || with_app(|a| a.look_for_update(false)));
            })
        });
    }

    fn show_update(&self, text: &str) {
        let ui = self.ui.global::<Prefs>();
        ui.set_update_text(text.into());
        ui.set_update_busy(self.updates.busy.get());
        ui.set_update_ready(self.updates.found.borrow().as_ref().map_or("", |r| r.version.as_str()).into());
    }

    /// `asked`: the user pressed the button, so they also hear that there is nothing new.
    fn look_for_update(&self, asked: bool) {
        if self.updates.busy.replace(true) {
            return;
        }
        self.show_update("Looking for a new version…");
        let from = self.settings.borrow().update_manifest_url.clone();
        std::thread::spawn(move || {
            let result = look(&from);
            on_ui(move |a| {
                a.updates.busy.set(false);
                match result {
                    Ok(r) if is_newer(&r.version, VERSION) => {
                        let version = r.version.clone();
                        a.updates.found.replace(Some(r));
                        a.show_update(&format!("Version {version} is ready"));
                        if !asked && a.updates.told.replace(version.clone()) != version {
                            a.tell(Kind::Info, &format!("SMC {version} is ready"), "Open SMC to update");
                        }
                    }
                    Ok(_) => {
                        a.updates.found.take();
                        a.show_update("You have the newest version");
                    }
                    Err(e) if asked => a.show_update(&format!("Could not look for updates: {e}")),
                    Err(_) => a.show_update(""),
                }
            });
        });
    }

    fn update_now(&self) {
        let Some(r) = self.updates.found.borrow().clone() else { return };
        if self.updates.busy.get() {
            return;
        }
        if self.recording_since.get().is_some() {
            return self.toast(Kind::Info, "Stop the recording first", "Updating restarts SMC");
        }
        if self.is_sharing() {
            return self.toast(Kind::Info, "One moment", "A clip is still being sent");
        }
        if installed_in().is_none() || r.sha256.is_empty() {
            if files::open(Path::new(DOWNLOADS)) {
                self.hide_window();
            }
            return;
        }
        self.updates.busy.set(true);
        self.show_update("Downloading…");
        let (from, dir) = (self.settings.borrow().update_manifest_url.clone(), self.update_dir());
        std::thread::spawn(move || {
            let mut last = u64::MAX;
            let result = fetch(&r, &from, &dir, |done, total| {
                if let Some(pct) = done.saturating_mul(100).checked_div(total) {
                    let percent = pct.min(100);
                    if percent != last {
                        last = percent;
                        on_ui(move |a| a.show_update(&format!("Downloading… {percent}%")));
                    }
                } else {
                    let tenths_mb = done / 104_858;
                    if tenths_mb != last {
                        last = tenths_mb;
                        let mb = done as f64 / 1_048_576.0;
                        on_ui(move |a| a.show_update(&format!("Downloading… {mb:.1} MB")));
                    }
                }
                true
            });
            if result.is_err() {
                let _ = std::fs::remove_dir_all(&dir); // it would look like a finished update
            }
            on_ui(move |a| {
                a.updates.busy.set(false);
                match result {
                    // The download took a while; a game may be on by now.
                    Ok(_) if a.recording_since.get().is_some() => {
                        let _ = std::fs::remove_dir_all(a.update_dir());
                        a.show_update("Not updated, because a recording is running");
                    }
                    Ok(file) => {
                        a.updates.ready.replace(Some(file));
                        let _ = slint::quit_event_loop();
                    }
                    Err(e) => {
                        a.show_update(&format!("Not updated: {e}"));
                        a.toast(Kind::Problem, "SMC was not updated", &e);
                    }
                }
            });
        });
    }

    /// The very last thing this program does.
    pub(crate) fn run_installer(&self) {
        let (Some(file), Some(dir)) = (self.updates.ready.take(), installed_in()) else { return };
        let mut c = Command::new(file);
        c.args(["/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/RELAUNCH=1"]);
        // A finished version takes the place of the beta, in a folder of its own.
        if !dir.ends_with("SMC Beta") {
            c.arg(format!("/DIR={}", dir.display()));
        }
        if c.spawn().is_err() {
            let _ = std::fs::remove_dir_all(self.update_dir());
        }
    }

    pub(crate) fn connect_updates(&self) {
        let ui = self.ui.global::<Prefs>();
        ui.on_look_for_update(|| with_app(|a| a.look_for_update(true)));
        ui.on_update_now(|| with_app(App::update_now));
        ui.on_whats_new(|| {
            with_app(|a| {
                if files::open(Path::new(DOWNLOADS)) {
                    a.hide_window();
                }
            })
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_manifest_of_the_python_app() {
        let old = r#"{"version":"2.1.8","notes":"x","zip_url":"https://a/z.zip","installer_url":"https://a/s.exe"}"#;
        let r = read(old).unwrap();
        assert_eq!((r.version.as_str(), r.installer.as_str(), r.sha256.as_str()), ("2.1.8", "https://a/s.exe", ""));
        assert_eq!(read("<html>"), None);
        assert_eq!(read("{}"), None);
    }

    #[test]
    fn only_the_right_file_is_accepted() {
        let dir = std::env::temp_dir().join(format!("smc-update-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("new.exe");
        std::fs::write(&file, "abc").unwrap();
        let mut r = Release {
            version: "9.0.0".into(),
            installer: file.to_string_lossy().into_owned(),
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
        };
        let out = dir.join("out");
        let get = |r: &Release, from: &str| fetch(r, from, &out, |_, _| true);
        assert!(get(&r, "version.json").unwrap().is_file());
        assert!(get(&r, "https://x/version.json").is_err(), "a website must not name a file on this PC");
        std::fs::write(&file, "abd").unwrap();
        assert!(get(&r, "version.json").is_err());
        assert!(!out.join("SMC_Setup.exe").exists());
        r.sha256.clear();
        assert!(get(&r, "version.json").is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
