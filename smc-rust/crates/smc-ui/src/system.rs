//! SMC as a part of Windows: starting with it, the menu of videos in Explorer, files opened with
//! SMC, what is kept after a crash, and removing SMC.

use std::cell::Cell;
use std::path::{Path, PathBuf};

use slint::ComponentHandle;
use smc_win::admin;
use smc_win::autostart::{self, Autostart, State};
use smc_win::explorer::ExplorerMenu;

use crate::gallery::Question;
use crate::{App, Ask, Kind};

const CRASH: &str = "crash.log";
const LAST_CRASH: &str = "last-crash.log";
/// The name of the video a second copy of SMC was started with.
const WANTED: &str = "open.txt";

thread_local! {
    static LEAVING: Cell<bool> = const { Cell::new(false) };
}

fn uninstaller() -> Option<PathBuf> {
    Some(Path::new(&this_exe()).with_file_name("unins000.exe")).filter(|u| u.is_file())
}

/// A build that is only tried out leaves Windows alone: otherwise it takes the place of the SMC that is in use.
const FOR_TRYING: bool = cfg!(debug_assertions);

fn this_exe() -> String {
    std::env::current_exe().unwrap_or_default().to_string_lossy().into_owned()
}

/// Windows decides, not the settings file: the user can also switch it off in Task Manager.
pub(crate) fn starts_with_windows() -> bool {
    let exe = this_exe();
    let a = Autostart::default();
    let reg = a.state() == State::On && a.command() == Some(autostart::command_for(&exe));
    reg || admin::has_elevated_autostart(&exe)
}

pub(crate) fn in_explorer_menu() -> bool {
    ExplorerMenu::default().is_registered_for(&this_exe())
}

fn sync_autostart(on: bool, as_admin: bool) -> Result<(), String> {
    if FOR_TRYING {
        return Ok(());
    }
    let exe = this_exe();
    let a = Autostart::default();
    if on {
        if as_admin && admin::is_elevated() {
            admin::enable_elevated_autostart(&exe).map_err(|e| e.to_string())?;
            let _ = a.disable();
        } else {
            a.enable(&exe).map_err(|e| e.message())?;
            if admin::is_elevated() {
                let _ = admin::disable_elevated_autostart();
            }
        }
    } else {
        let reg_err = a.disable().err().map(|e| e.message());
        let task_err = admin::disable_elevated_autostart().err().map(|e| e.to_string());
        if let Some(err) = task_err.or(reg_err) {
            return Err(err);
        }
    }
    Ok(())
}

/// For the uninstaller. Entries of another copy of SMC stay.
pub fn remove_from_windows() {
    let exe = this_exe();
    if Autostart::default().command() == Some(autostart::command_for(&exe)) {
        let _ = Autostart::default().disable();
    }
    if admin::has_elevated_autostart(&exe) {
        let _ = admin::disable_elevated_autostart();
    }
    if in_explorer_menu() {
        let _ = ExplorerMenu::default().unregister();
    }
    if ExplorerMenu::default().is_offered_for(&exe) {
        let _ = ExplorerMenu::default().withdraw(&exe);
    }
}

/// From now on a crash leaves a note in the data folder. It is never sent anywhere.
pub fn note_crashes(data: &Path) {
    let data = data.to_path_buf();
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let now = smc_win::screen::local(std::time::SystemTime::now());
        let thread = std::thread::current().name().unwrap_or("unnamed").to_string();
        let text = format!(
            "SMC {} · {:04}-{:02}-{:02} {:02}:{:02} · thread {thread}\n{info}\n",
            crate::update::VERSION, now.year, now.month, now.day, now.hour, now.minute
        );
        let _ = std::fs::create_dir_all(&data);
        let _ = std::fs::write(data.join(CRASH), text);
        before(info);
    }));
}

/// Leave the name of a video for the copy of SMC that runs already, or for this one.
pub fn want_video(data: &Path, video: &Path) {
    if let Ok(full) = std::path::absolute(video) {
        let _ = std::fs::create_dir_all(data);
        let _ = std::fs::write(data.join(WANTED), full.to_string_lossy().as_bytes());
    }
}

impl App {
    pub(crate) fn tell_about_crash(&self) {
        let (new, last) = (self.data.join(CRASH), self.data.join(LAST_CRASH));
        if new.is_file() && std::fs::rename(&new, &last).is_ok() {
            self.toast(Kind::Problem, "SMC closed by mistake last time", "Settings, About shows the details");
        }
    }

    pub(crate) fn crash_note(&self) -> Option<PathBuf> {
        Some(self.data.join(LAST_CRASH)).filter(|p| p.is_file())
    }

    /// "Remove SMC from this PC": the question first.
    pub(crate) fn ask_leave(&self) {
        if uninstaller().is_none() {
            return self.toast(Kind::Info, "This copy was not installed", "Delete its folder to remove it");
        }
        if self.recording_since.get().is_some() {
            return self.toast(Kind::Info, "Stop the recording first", "");
        }
        let ask = self.ui.global::<Ask>();
        ask.set_title("Remove SMC completely?".into());
        ask.set_text("The program, its settings, statistics, shortcuts and everything else it keeps on this PC are deleted.".into());
        ask.set_detail(format!("Your clips stay in {}", self.settings.borrow().clips_dir).into());
        ask.set_action("Remove SMC".into());
        self.ask(Question::Leave, true);
    }

    pub(crate) fn leave(&self) {
        LEAVING.set(true);
        let _ = slint::quit_event_loop();
    }

    /// After everything else has ended.
    pub(crate) fn run_uninstaller(&self) {
        if let (true, Some(u)) = (LEAVING.get(), uninstaller()) {
            let _ = std::process::Command::new(u).args(["/SILENT", "/SUPPRESSMSGBOXES", "/CLEAN=1"]).spawn();
        }
    }

    /// Play the video the user opened in Explorer, if there is one.
    pub(crate) fn open_wanted(&self) {
        let file = self.data.join(WANTED);
        let Ok(name) = std::fs::read_to_string(&file) else { return };
        let _ = std::fs::remove_file(&file);
        if !self.settings.borrow().setup_completed {
            return;
        }
        let file = Path::new(&name);
        if smc_media::shots::is_picture(file) {
            return self.view_file(file);
        }
        if !self.watch_file(file) {
            self.toast(Kind::Problem, "This video can not be opened", &name);
        }
    }

    /// SMC is always in the list of "Open with", whatever the user chose for the menu. Only an
    /// installed copy puts itself there: Windows keeps the place of the program.
    pub(crate) fn offer_for_videos(&self) {
        std::thread::spawn(|| {
            let (m, exe) = (ExplorerMenu::default(), this_exe());
            if uninstaller().is_some() && !m.is_offered_for(&exe) {
                let _ = m.offer(&exe); // at worst SMC is missing in that list
            }
            if uninstaller().is_some() && !m.offers_pictures_for(&exe) {
                let _ = m.offer_pictures(&exe).and_then(|()| m.announce());
            }
        });
    }

    /// Windows lets only the user choose; this opens the place, where one click is enough.
    pub(crate) fn be_the_viewer(&self) {
        if FOR_TRYING {
            return self.toast(Kind::Info, "Not in a trial", "");
        }
        let (m, exe) = (ExplorerMenu::default(), this_exe());
        if let Err(e) = m.offer_pictures(&exe).and_then(|()| m.announce()) {
            return self.toast(Kind::Problem, "Windows did not accept it", &e.message());
        }
        if smc_win::files::open(Path::new("ms-settings:defaultapps?registeredAppUser=SMC")) {
            self.hide_window(); // it would cover the settings
            self.tell(Kind::Info, "One more click", "Press “Set default” beside SMC, or choose SMC for .png and .jpg");
        }
    }

    pub(crate) fn start_with_windows(&self, on: bool) {
        if FOR_TRYING || on == starts_with_windows() {
            return;
        }
        let as_admin = self.settings.borrow().run_as_admin;
        if let Err(msg) = sync_autostart(on, as_admin) {
            self.toast(Kind::Problem, "Windows did not accept it", &msg);
        }
    }

    /// When running elevated with both "Run as administrator" and "Start with Windows" enabled,
    /// ensure the silent Task Scheduler logon entry is installed and the plain Run key is cleared.
    pub(crate) fn sync_admin_autostart(&self) {
        if FOR_TRYING || !admin::is_elevated() {
            return;
        }
        let (as_admin, want_startup) = {
            let s = self.settings.borrow();
            (s.run_as_admin, s.run_on_startup)
        };
        std::thread::spawn(move || {
            let active = want_startup || starts_with_windows();
            if as_admin && active {
                let _ = sync_autostart(true, true);
            } else if !as_admin && admin::has_elevated_autostart(&this_exe()) {
                let _ = sync_autostart(active, false);
            }
        });
    }

    pub(crate) fn set_run_as_admin(&self, on: bool) {
        if on {
            if admin::is_elevated() {
                self.settings.borrow_mut().run_as_admin = true;
                self.save();
                if !FOR_TRYING && starts_with_windows() {
                    if let Err(msg) = sync_autostart(true, true) {
                        self.toast(Kind::Problem, "Windows did not accept it", &msg);
                    }
                }
                self.show_prefs();
                return;
            }
            if !self.may_restart() {
                return;
            }
            self.settings.borrow_mut().run_as_admin = true;
            if !self.save() {
                self.settings.borrow_mut().run_as_admin = false;
                self.show_prefs();
                return;
            }
            if self.launch_elevated_self() {
                let _ = slint::quit_event_loop();
            } else {
                self.settings.borrow_mut().run_as_admin = false;
                self.save();
                self.show_prefs();
                self.toast(Kind::Info, "Administrator permission was not granted", "");
            }
        } else {
            self.settings.borrow_mut().run_as_admin = false;
            self.save();
            if !FOR_TRYING {
                if starts_with_windows() {
                    if let Err(msg) = sync_autostart(true, false) {
                        self.toast(Kind::Problem, "Windows did not accept it", &msg);
                    }
                } else if admin::elevated_autostart_exists() {
                    let _ = admin::disable_elevated_autostart();
                }
            }
            self.show_prefs();
            if admin::is_elevated() {
                self.toast(Kind::Info, "Administrator mode turned off", "Takes effect next time SMC starts");
            }
        }
    }

    pub(crate) fn restart_as_admin(&self) {
        if admin::is_elevated() || !self.may_restart() {
            return;
        }
        if self.launch_elevated_self() {
            let _ = slint::quit_event_loop();
        } else {
            self.toast(Kind::Info, "Administrator permission was not granted", "");
        }
    }

    fn launch_elevated_self(&self) -> bool {
        let mut args = format!("--wait-pid {} --no-elevate", std::process::id());
        let default_data = std::env::var_os("LOCALAPPDATA")
            .map(|d| PathBuf::from(d).join("SMC").join("v3"));
        if default_data.as_deref() != Some(self.data.as_path()) {
            args.push_str(&format!(" --data \"{}\"", self.data.to_string_lossy()));
        }
        admin::relaunch_elevated(&this_exe(), &args)
    }

    pub(crate) fn show_in_explorer_menu(&self, on: bool) {
        let m = ExplorerMenu::default();
        if FOR_TRYING || on == in_explorer_menu() {
            return;
        }
        if let Err(e) = if on { m.register(&this_exe()) } else { m.unregister() } {
            self.toast(Kind::Problem, "Windows did not accept it", &e.message());
        }
    }
}
