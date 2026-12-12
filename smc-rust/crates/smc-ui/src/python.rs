//! SMC 2 was written in Python. This version takes its place: where the clips are and which ones are
//! favorites is kept, everything else of the old one goes. Clips are never touched.

use std::path::{Path, PathBuf};

use smc_store::Settings;
use smc_win::autostart::Autostart;
use smc_win::explorer::{forget_default_app, ExplorerMenu};

/// What the Python version had beside its program. Only these are deleted, never a whole folder,
/// because the user may have put clips there.
const PARTS: [&str; 11] = [
    "_internal", "_engine", "native_payload", "obs_scripts", "data", ".cache", "notification_sound.wav",
    "notification_sound_silent.wav", "unins000.exe", "unins000.dat", "unins000.msg",
];
const PROGRAMS: [&str; 2] = ["SMC.exe", "ClipVault.exe"];
/// In the folder of this version, those that are not ours.
const BESIDE_US: [&str; 6] =
    ["_internal", "native_payload", "data", ".cache", "notification_sound.wav", "notification_sound_silent.wav"];

/// A folder made by PyInstaller with our engine.
fn is_python(dir: &Path) -> bool {
    dir.join("_internal").is_dir() && PROGRAMS.iter().any(|p| dir.join(p).is_file())
}

/// "\"C:\x\SMC.exe\" --minimized" -> C:\x
fn folder_of(command: &str) -> Option<PathBuf> {
    let exe = command.strip_prefix('"')?.split('"').next()?;
    Path::new(exe).parent().filter(|d| d.is_absolute()).map(Path::to_path_buf)
}

fn remove(path: &Path) {
    if path.is_dir() {
        let _ = std::fs::remove_dir_all(path);
    } else {
        let _ = std::fs::remove_file(path);
    }
}

/// Windows does not let anybody write to a program that runs.
fn is_running(exe: &Path) -> bool {
    exe.is_file() && std::fs::OpenOptions::new().write(true).open(exe).is_err()
}

fn runs(dir: &Path) -> bool {
    PROGRAMS.iter().any(|p| is_running(&dir.join(p)))
}

fn remove_copy(dir: &Path) {
    PARTS.iter().chain(&PROGRAMS).for_each(|p| remove(&dir.join(p)));
    let _ = std::fs::remove_dir(dir); // only if nothing else is in it
}

/// A new file of settings that knows only where the clips are.
fn begin(old: &Path, data: &Path) {
    let old = Settings::load(old).settings;
    let new = Settings {
        clips_dir: if Path::new(&old.clips_dir).is_dir() { old.clips_dir } else { String::new() },
        library_folders: old.library_folders,
        imported_clips: old.imported_clips,
        favorites: old.favorites,
        ..Settings::default()
    };
    let _ = std::fs::create_dir_all(data);
    let _ = new.save(&data.join("settings.json"));
}

/// Before anything else of SMC starts.
pub fn replace_python(data: &Path) {
    let exe = std::env::current_exe().unwrap_or_default();
    let Some(here) = exe.parent().map(Path::to_path_buf) else { return };
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_default();
    let (start, old_start) = (Autostart::default(), Autostart::old());
    let menu = ExplorerMenu::default();
    let commands = [start.command(), old_start.command(), menu.command()];
    let mut copies: Vec<PathBuf> = commands.iter().flatten().filter_map(|c| folder_of(c)).collect();
    copies.extend(["SMC", "ClipVault"].map(|n| local.join("Programs").join(n)));
    copies.retain(|d| *d != here && is_python(d));
    copies.sort();
    copies.dedup();

    if !data.join("settings.json").exists() {
        let places = std::iter::once(&here).chain(&copies).map(|d| d.join("data")).chain([local.join("SMC").join("data")]);
        if let Some(old) = places.map(|d| d.join("settings.json")).find(|f| f.is_file()) {
            begin(&old, data);
        }
    }
    // A beta lives beside the old version.
    if crate::update::VERSION.contains('-') {
        return;
    }
    let left = BESIDE_US.iter().any(|p| here.join(p).exists());
    copies.retain(|d| !runs(d)); // another time
    if !left && copies.is_empty() {
        return;
    }
    // The user chooses these anew in Welcome Setup.
    if !Settings::load(&data.join("settings.json")).settings.setup_completed {
        let _ = start.disable();
        let _ = menu.unregister(&exe.to_string_lossy());
    }
    let _ = old_start.disable();
    forget_default_app();
    std::thread::spawn(move || {
        BESIDE_US.iter().for_each(|p| remove(&here.join(p)));
        copies.iter().for_each(|d| remove_copy(d));
        // Where it kept its files if it could not write beside its program. "Clips" is there, too.
        for p in ["data", ".cache"] {
            remove(&local.join("SMC").join(p));
        }
        let temp = std::env::temp_dir();
        remove(&temp.join("clipvault_events.jsonl"));
        for f in temp.read_dir().into_iter().flatten().flatten() {
            if f.file_name().to_string_lossy().starts_with("smc_upd_") {
                remove(&f.path());
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_old_one_goes_but_clips_stay() {
        let root = std::env::temp_dir().join(format!("smc python {}", std::process::id()));
        let (old, data) = (root.join("old"), root.join("new"));
        for d in ["_internal", "data", "_engine/obs", "Clips/Cuphead"] {
            std::fs::create_dir_all(old.join(d)).unwrap();
        }
        assert!(!is_python(&old), "no program in it");
        std::fs::write(old.join("SMC.exe"), "x").unwrap();
        let clip = old.join("Clips/Cuphead/a.mp4");
        std::fs::write(&clip, "x").unwrap();
        let text = |p: &Path| p.to_string_lossy().replace('\\', "/");
        let json = format!(
            r#"{{"setup_completed":true,"theme_id":"x","clips_dir":"{}","library_folders":["D:/More"],"favorites":["{}"]}}"#,
            text(&old.join("Clips")), text(&clip)
        );
        std::fs::write(old.join("data/settings.json"), json).unwrap();

        begin(&old.join("data/settings.json"), &data);
        let s = Settings::load(&data.join("settings.json")).settings;
        assert!(!s.setup_completed && s.theme_id == Settings::default().theme_id);
        assert_eq!((s.clips_dir, s.library_folders.len(), s.favorites.len()), (text(&old.join("Clips")), 1, 1));

        assert!(is_python(&old) && !runs(&old));
        remove_copy(&old);
        assert!(clip.is_file());
        assert_eq!(std::fs::read_dir(&old).unwrap().count(), 1);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_running_program_is_seen() {
        assert!(is_running(&std::env::current_exe().unwrap()), "this test runs");
        assert!(!is_running(Path::new(r"C:\smc-does-not-exist.exe")));
    }

    #[test]
    fn reads_the_folder_of_a_command() {
        assert_eq!(folder_of(r#""C:\a b\SMC.exe" --minimized"#), Some(r"C:\a b".into()));
        assert_eq!(folder_of(r"SMC.exe"), None);
        assert_eq!(folder_of(r#""SMC.exe" "%1""#), None);
    }
}
