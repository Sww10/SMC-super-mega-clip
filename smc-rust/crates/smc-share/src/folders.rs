//! Cloud programs (Google Drive, OneDrive, Dropbox...) upload whatever lies in their folder. So SMC
//! only copies clips there, and never sees an account or a password.

use std::path::{Path, PathBuf};

use smc_json::{parse, Value};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cloud {
    pub name: &'static str,
    pub dir: PathBuf,
}

/// The cloud programs on this PC whose folder exists.
pub fn find() -> Vec<Cloud> {
    let var = |k: &str| std::env::var_os(k).map(PathBuf::from);
    let home = var("USERPROFILE").unwrap_or_default();
    let mut all: Vec<(&str, PathBuf)> = vec![];
    for letter in b'D'..=b'Z' {
        for name in ["My Drive", "ملفاتي"] {
            all.push(("Google Drive", PathBuf::from(format!("{}:\\{name}", letter as char))));
        }
    }
    all.push(("Google Drive", home.join("Google Drive")));
    all.push(("Google Drive", home.join("My Drive")));
    all.extend(["OneDrive", "OneDriveConsumer", "OneDriveCommercial"].iter().filter_map(|k| Some(("OneDrive", var(k)?))));
    for base in ["APPDATA", "LOCALAPPDATA"] {
        let text = var(base).and_then(|b| std::fs::read_to_string(b.join("Dropbox").join("info.json")).ok());
        all.extend(text.and_then(|t| dropbox(&t)).map(|d| ("Dropbox", d)));
    }
    all.push(("Dropbox", home.join("Dropbox")));
    all.push(("MEGA", home.join("MEGA")));
    all.push(("iCloud Drive", home.join("iCloudDrive")));

    let mut found: Vec<Cloud> = vec![];
    for (name, dir) in all {
        if dir.is_dir() && !found.iter().any(|c| c.name == name) {
            found.push(Cloud { name, dir });
        }
    }
    found
}

fn dropbox(info: &str) -> Option<PathBuf> {
    let root = parse(info).ok()?;
    ["personal", "business"].iter().find_map(|k| Some(root.get(k)?.get("path").and_then(Value::as_str)?.into()))
}

/// A name Windows accepts for a folder.
fn clean(name: &str, instead: &str) -> String {
    let t: String = name.chars().filter(|c| !c.is_control() && !"\\/:*?\"<>|".contains(*c)).collect();
    let t = t.trim().trim_end_matches('.').trim();
    if t.is_empty() { instead.into() } else { t.into() }
}

/// Where clips go: <cloud>/<folder>.
pub fn place(cloud: &Path, folder: &str) -> PathBuf {
    cloud.join(clean(folder, "SMC"))
}

/// Copy a clip to <cloud>/<folder>/<game>/. The copy is complete when this returns. Returns the
/// clip itself if it is in the cloud folder already.
pub fn copy_into(cloud: &Path, folder: &str, game: &str, clip: &Path) -> std::io::Result<PathBuf> {
    // Never make the cloud folder itself: if it is gone, the program is not running.
    if !cloud.is_dir() {
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "the cloud folder is not there"));
    }
    // The clips folder itself may be inside a cloud folder.
    if clip.canonicalize()?.starts_with(cloud.canonicalize()?) {
        return Ok(clip.to_path_buf());
    }
    let dir = place(cloud, folder).join(clean(game, "Desktop"));
    std::fs::create_dir_all(&dir)?;
    let name = clip.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let bytes = clip.metadata()?.len();
    let (stem, end) = name.rsplit_once('.').unwrap_or((&name, "mp4"));
    let mut to = dir.join(&name);
    for n in 2.. {
        match to.metadata() {
            Ok(m) if m.len() == bytes => return Ok(to), // there already
            Ok(_) => to = dir.join(format!("{stem} ({n}).{end}")),
            Err(_) => break,
        }
    }
    // Under another name first, so that half a clip is never taken for a whole one.
    let part = to.with_extension("smcpart");
    let done = std::fs::copy(clip, &part).and_then(|n| {
        if n != bytes {
            return Err(std::io::Error::other("the copy is not complete"));
        }
        std::fs::rename(&part, &to)
    });
    if let Err(e) = done {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    Ok(to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_once_and_keeps_different_clips_apart() {
        let root = std::env::temp_dir().join(format!("smc-cloud-{}", std::process::id()));
        let cloud = root.join("My Drive");
        std::fs::create_dir_all(&cloud).unwrap();
        let clip = root.join("a.mp4");
        std::fs::write(&clip, "one").unwrap();
        let to = copy_into(&cloud, " S:MC ", "Hades: II", &clip).unwrap();
        assert_eq!(to, cloud.join("SMC").join("Hades II").join("a.mp4"));
        assert_eq!(copy_into(&cloud, "SMC", "Hades II", &clip).unwrap(), to);
        std::fs::write(&clip, "another").unwrap();
        assert_eq!(copy_into(&cloud, "SMC", "Hades II", &clip).unwrap().file_name().unwrap(), "a (2).mp4");
        assert_eq!(std::fs::read_to_string(&to).unwrap(), "one");
        assert_eq!(std::fs::read_dir(to.parent().unwrap()).unwrap().count(), 2, "no leftovers");
        assert_eq!(copy_into(&cloud, "Other", "x", &to).unwrap(), to, "already in the cloud");
        assert!(copy_into(&root.join("gone"), "SMC", "x", &clip).is_err());
        assert!(!root.join("gone").exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn reads_where_dropbox_is() {
        assert_eq!(dropbox(r#"{"personal":{"path":"D:\\Dropbox","host":1}}"#), Some("D:\\Dropbox".into()));
        assert_eq!(dropbox("{}"), None);
        assert_eq!((clean("..", "x"), clean(" a. ", "x")), ("x".into(), "a".into()));
    }
}
