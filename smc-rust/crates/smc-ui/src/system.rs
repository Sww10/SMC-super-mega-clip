//! SMC as a part of Windows: starting with it, the menu of videos in Explorer, files opened with
//! SMC, what is kept after a crash, and removing SMC.

use std::cell::Cell;
use std::path::{Path, PathBuf};

use slint::ComponentHandle;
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

fn this_exe() -> String {
    std::env::current_exe().unwrap_or_default().to_string_lossy().into_owned()
}

/// Windows decides, not the settings file: the user can also switch it off in Task Manager.
pub(crate) fn starts_with_windows() -> bool {
    let a = Autostart::default();
    a.state() == State::On && a.command() == Some(autostart::command_for(&this_exe()))
}

pub(crate) fn in_explorer_menu() -> bool {
    ExplorerMenu::default().is_registered_for(&this_exe())
}

/// For the uninstaller. Entries of another copy of SMC stay.
pub fn remove_from_windows() {
    if Autostart::default().command() == Some(autostart::command_for(&this_exe())) {
        let _ = Autostart::default().disable();
    }
    if in_explorer_menu() {
        let _ = ExplorerMenu::default().unregister(&this_exe());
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
        if !self.watch_file(Path::new(&name)) {
            self.toast(Kind::Problem, "This video can not be opened", &name);
        }
    }

    pub(crate) fn start_with_windows(&self, on: bool) {
        let a = Autostart::default();
        if on == starts_with_windows() {
            return;
        }
        if let Err(e) = if on { a.enable(&this_exe()) } else { a.disable() } {
            self.toast(Kind::Problem, "Windows did not accept it", &e.message());
        }
    }

    pub(crate) fn show_in_explorer_menu(&self, on: bool) {
        let m = ExplorerMenu::default();
        if on == in_explorer_menu() {
            return;
        }
        if let Err(e) = if on { m.register(&this_exe()) } else { m.unregister(&this_exe()) } {
            self.toast(Kind::Problem, "Windows did not accept it", &e.message());
        }
    }
}
