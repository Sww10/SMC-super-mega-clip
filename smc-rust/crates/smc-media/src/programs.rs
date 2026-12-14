//! Tell the folders of games and other programs from folders with clips. Games bring videos of their
//! own (menus, trailers, lessons), which are nobody's clips.

use std::fs::DirEntry;
use std::path::Path;

use crate::library::is_clip_name;

/// Where shops and launchers install games.
const SHOPS: &[&str] = &[
    "steamapps", "riot games", "xboxgames", "epic games", "gog games", "gog galaxy", "ea games", "origin games", "battle.net",
    "ubisoft game launcher", "rockstar games", "windowsapps", "modifiablewindowsapps", "program files", "program files (x86)",
];
/// Only a program has one of these.
const MARKS: &[&str] = &["microsoftgame.config", "appxmanifest.xml", "steam_appid.txt", "unityplayer.dll"];
/// Folders that stand beside the program file of a game.
const PARTS: &[&str] = &["engine", "binaries", "content", "resources", "locales", "gamedata", "streamingassets"];
/// Programs are downloaded to these, and people keep videos there too.
const NEVER: &[&str] = &["downloads", "desktop", "videos", "documents", "clips"];
/// A recorder may keep what it recorded beside itself.
const RECORDED: &[&str] = &["clips", "recordings", "captures", "replays"];

/// The names in a folder, in small letters, and which of them are folders.
pub(crate) type Names = [(String, bool)];

/// How sure it is that a game or a program is installed in a folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    No,
    /// A program file with others beside it: a game, or only a folder where somebody puts everything.
    Likely,
    Sure,
}

fn kind(dir: &Path, inside: &Names) -> Kind {
    let Some(name) = dir.file_name().map(|n| n.to_string_lossy().to_lowercase()) else { return Kind::No }; // a drive
    if inside.iter().any(|(n, folder)| !folder && MARKS.contains(&n.as_str())) {
        return Kind::Sure;
    }
    // Recorders name their folders after what was played, and that may be a launcher. Games keep their videos deeper.
    if NEVER.contains(&name.as_str()) || inside.iter().any(|(n, folder)| !folder && is_clip_name(Path::new(n))) {
        return Kind::No;
    }
    if SHOPS.contains(&name.as_str()) {
        return Kind::Sure;
    }
    let file = |end: &str| inside.iter().any(|(n, folder)| !folder && n.ends_with(end));
    let part = || inside.iter().any(|(n, folder)| *folder && is_part(n));
    if file(".exe") && (file(".dll") || part()) { Kind::Likely } else { Kind::No }
}

fn is_part(name: &str) -> bool {
    PARTS.contains(&name) || name.ends_with("_data")
}

/// Whether a game or a program is installed in this folder.
pub(crate) fn is_program(dir: &Path, inside: &Names) -> bool {
    kind(dir, inside) != Kind::No
}

/// Whether to look into a folder that lies directly in the folder of a program.
pub(crate) fn may_hold_clips(name: &str) -> bool {
    RECORDED.contains(&name.to_lowercase().as_str())
}

/// Nothing if the folder can not be read.
pub(crate) fn entries(dir: &Path) -> Vec<DirEntry> {
    std::fs::read_dir(dir).into_iter().flatten().flatten().collect()
}

pub(crate) fn names(entries: &[DirEntry]) -> Vec<(String, bool)> {
    let one = |e: &DirEntry| (e.file_name().to_string_lossy().to_lowercase(), e.file_type().is_ok_and(|t| t.is_dir()));
    entries.iter().map(one).collect()
}

/// Whether a folder belongs to a game or a program, however deep inside it is. Only if that is certain:
/// a folder the user chose must not be taken for one because of some program file above it.
pub fn belongs_to_program(dir: &Path) -> bool {
    let (mut below, mut in_part): (Option<String>, bool) = (None, false);
    for d in dir.ancestors() {
        if below.as_deref().is_some_and(may_hold_clips) {
            return false;
        }
        match kind(d, &names(&entries(d))) {
            Kind::Sure => return true,
            Kind::Likely if in_part => return true,
            _ => {}
        }
        below = d.file_name().map(|n| n.to_string_lossy().to_lowercase());
        in_part |= below.as_deref().is_some_and(is_part);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn games_are_not_clips() {
        let root = std::env::temp_dir().join(format!("smc-programs-{}", std::process::id()));
        for f in [
            "Shooter/live/SHOOTER.exe", "Shooter/live/Engine/x", "Shooter/live/Game/Content/Movies/Menu/a.mp4",
            "Recorder/rec.exe", "Recorder/rec.dll", "Recorder/Clips/a.mp4", "Recorder/Intro/a.mp4",
            "Downloads/setup.exe", "Downloads/odd.dll", "Downloads/a.mp4",
            "XboxGames/Sea/a.mp4", "my videos/Cuphead/a.mp4", "my videos/tool.exe",
            "Mess/tool.exe", "Mess/tool.dll", "Mess/Cuphead/a.mp4",
        ] {
            std::fs::create_dir_all(root.join(f).parent().unwrap()).unwrap();
            std::fs::write(root.join(f), "x").unwrap();
        }
        let is = |d: &str| belongs_to_program(&root.join(d));
        for d in ["Shooter/live/Game/Content/Movies/Menu", "XboxGames/Sea"] {
            assert!(is(d), "{d}");
        }
        for d in ["Recorder/Clips", "Downloads", "my videos/Cuphead", "my videos", "Shooter", "Mess/Cuphead"] {
            assert!(!is(d), "{d}");
        }
        std::fs::remove_dir_all(&root).unwrap();
    }
}
