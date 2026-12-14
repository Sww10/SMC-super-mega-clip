//! Explorer integration for video files: "Play Fullscreen in SMC" in the right-click menu and SMC
//! in "Open with". Per user (HKCU), no admin rights. Same keys as the Python app, so registering
//! replaces its entries instead of adding a second menu item.

use windows::Win32::UI::Shell::{SHChangeNotify, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};
use windows_registry::{Type, CURRENT_USER};

use crate::Result;

pub const VIDEO_EXTS: [&str; 7] = [".mp4", ".mkv", ".mov", ".avi", ".flv", ".ts", ".webm"];
pub const MENU_LABEL: &str = "▶ Play Fullscreen in SMC";

pub const PICTURE_EXTS: [&str; 6] = [".png", ".jpg", ".jpeg", ".jfif", ".webp", ".bmp"];
const PICTURE: &str = "SMC.Picture";
/// The list of programs that can be chosen in Windows Settings, Default apps.
const PROGRAMS: &str = r"Software\RegisteredApplications";
const PROGID: &str = "SMC.VideoFile";
const VERB: &str = "SMCPlay";
/// Left behind by versions from before the rename.
const OLD_PROGID: &str = "ClipVault.VideoFile";
const OLD_VERB: &str = "ClipVaultPlay";
const REG_NONE: Type = Type::Other(0);

pub struct ExplorerMenu {
    classes: String,
}

impl Default for ExplorerMenu {
    fn default() -> Self {
        ExplorerMenu { classes: r"Software\Classes".into() }
    }
}

impl ExplorerMenu {
    /// Put SMC into the list of "Open with", for every video. That changes no default and adds nothing
    /// to the menu itself, so every installed SMC does it.
    pub fn offer(&self, exe: &str) -> Result<()> {
        let command = command_for(exe);
        let icon = format!("{exe},0");

        self.set(PROGID, "", "SMC Video Clip")?;
        self.set(PROGID, "FriendlyTypeName", "SMC Video")?;
        self.set(&format!(r"{PROGID}\DefaultIcon"), "", &icon)?;
        self.set(&format!(r"{PROGID}\shell\open"), "", MENU_LABEL)?;
        self.set(&format!(r"{PROGID}\shell\open\command"), "", &command)?;

        let app = format!(r"Applications\{}", file_name(exe));
        self.set(&app, "FriendlyAppName", "SMC")?;
        self.set(&format!(r"{app}\shell\open\command"), "", &command)?;
        for ext in VIDEO_EXTS {
            self.set(&format!(r"{app}\SupportedTypes"), ext, "")?;
            CURRENT_USER.create(self.path(&progids_key(ext)))?.set_bytes(PROGID, REG_NONE, &[])?;
        }
        refresh_explorer();
        Ok(())
    }

    /// Let the user choose SMC for pictures. Windows alone decides which program opens them, so this only puts SMC into
    /// the lists.
    pub fn offer_pictures(&self, exe: &str) -> Result<()> {
        let command = command_for(exe);
        self.set(PICTURE, "", "Picture")?;
        self.set(PICTURE, "FriendlyTypeName", "Picture")?;
        self.set(&format!(r"{PICTURE}\DefaultIcon"), "", &format!("{exe},0"))?;
        self.set(&format!(r"{PICTURE}\shell\open\command"), "", &command)?;
        let about = format!(r"{PICTURE}\Capabilities");
        self.set(&about, "ApplicationName", "SMC")?;
        self.set(&about, "ApplicationDescription", "Your clips and pictures")?;
        self.set(&about, "ApplicationIcon", &format!("{exe},0"))?;
        let app = format!(r"Applications\{}", file_name(exe));
        self.set(&app, "FriendlyAppName", "SMC")?;
        self.set(&format!(r"{app}\shell\open\command"), "", &command)?;
        for ext in PICTURE_EXTS {
            self.set(&format!(r"{about}\FileAssociations"), ext, PICTURE)?;
            self.set(&format!(r"{app}\SupportedTypes"), ext, "")?;
            CURRENT_USER.create(self.path(&progids_key(ext)))?.set_bytes(PICTURE, REG_NONE, &[])?;
        }
        refresh_explorer();
        Ok(())
    }

    pub fn offers_pictures_for(&self, exe: &str) -> bool {
        let now = CURRENT_USER.open(self.path(&format!(r"{PICTURE}\shell\open\command"))).and_then(|k| k.get_string(""));
        now.is_ok_and(|c| c.eq_ignore_ascii_case(&command_for(exe)))
    }

    /// Under "Default apps" in Windows Settings.
    pub fn announce(&self) -> Result<()> {
        CURRENT_USER.create(PROGRAMS)?.set_string("SMC", self.path(&format!(r"{PICTURE}\Capabilities")))
    }

    fn withdraw_pictures(&self) -> Result<()> {
        self.remove(PICTURE)?;
        for ext in PICTURE_EXTS {
            let key = self.path(&progids_key(ext));
            if CURRENT_USER.open(&key).and_then(|k| k.get_type(PICTURE)).is_ok() {
                CURRENT_USER.create(&key)?.remove_value(PICTURE)?;
            }
        }
        let ours = self.path(&format!(r"{PICTURE}\Capabilities"));
        if CURRENT_USER.open(PROGRAMS).and_then(|k| k.get_string("SMC")).is_ok_and(|v| v == ours) {
            CURRENT_USER.create(PROGRAMS)?.remove_value("SMC")?;
        }
        Ok(())
    }

    /// In "Open with", and as this very exe.
    pub fn is_offered_for(&self, exe: &str) -> bool {
        let key = self.path(&format!(r"{PROGID}\shell\open\command"));
        let now = CURRENT_USER.open(key).and_then(|k| k.get_string(""));
        now.is_ok_and(|c| c.eq_ignore_ascii_case(&command_for(exe)))
    }

    /// Point the menu at `exe` (full path). Also repairs entries that point at an old location.
    pub fn register(&self, exe: &str) -> Result<()> {
        let (command, icon) = (command_for(exe), format!("{exe},0"));
        for ext in VIDEO_EXTS {
            let verb = verb_key(ext, VERB);
            self.set(&verb, "", MENU_LABEL)?;
            self.set(&verb, "Icon", &icon)?;
            self.set(&format!(r"{verb}\command"), "", &command)?;
        }
        refresh_explorer();
        Ok(())
    }

    /// Remove what `register` added (and the old ClipVault entries).
    pub fn unregister(&self) -> Result<()> {
        for ext in VIDEO_EXTS {
            for verb in [VERB, OLD_VERB] {
                self.remove(&verb_key(ext, verb))?;
            }
        }
        refresh_explorer();
        Ok(())
    }

    /// Remove what `offer` added. Other programs' entries for the same file types stay.
    pub fn withdraw(&self, exe: &str) -> Result<()> {
        self.withdraw_pictures()?;
        for progid in [PROGID, OLD_PROGID] {
            self.remove(progid)?;
        }
        self.remove(&format!(r"Applications\{}", file_name(exe)))?;
        for ext in VIDEO_EXTS {
            let key = self.path(&progids_key(ext));
            for progid in [PROGID, OLD_PROGID] {
                if CURRENT_USER.open(&key).and_then(|k| k.get_type(progid)).is_ok() {
                    CURRENT_USER.create(&key)?.remove_value(progid)?;
                }
            }
        }
        refresh_explorer();
        Ok(())
    }

    /// The command the menu runs now, if registered.
    pub fn command(&self) -> Option<String> {
        let key = format!(r"{}\command", verb_key(VIDEO_EXTS[0], VERB));
        CURRENT_USER.open(self.path(&key)).ok()?.get_string("").ok()
    }

    /// Registered, and for this very exe (not an older install).
    pub fn is_registered_for(&self, exe: &str) -> bool {
        self.command().is_some_and(|c| c.eq_ignore_ascii_case(&command_for(exe)))
    }

    fn path(&self, sub: &str) -> String {
        format!(r"{}\{sub}", self.classes)
    }

    fn set(&self, sub: &str, name: &str, value: &str) -> Result<()> {
        CURRENT_USER.create(self.path(sub))?.set_string(name, value)
    }

    fn remove(&self, sub: &str) -> Result<()> {
        let path = self.path(sub);
        match CURRENT_USER.open(&path) {
            Ok(_) => CURRENT_USER.remove_tree(&path),
            Err(_) => Ok(()),
        }
    }
}

/// The Python version offered itself for videos under "Default apps"; this one only for pictures, in another place.
pub fn forget_default_app() {
    let list = r"Software\RegisteredApplications";
    if CURRENT_USER.open(list).and_then(|k| k.get_string("SMC")).is_ok_and(|v| v == r"Software\SMC\Capabilities") {
        let _ = CURRENT_USER.create(list).and_then(|k| k.remove_value("SMC"));
        let _ = CURRENT_USER.remove_tree(r"Software\SMC\Capabilities");
    }
}

pub fn command_for(exe: &str) -> String {
    format!("\"{exe}\" \"%1\"")
}

fn file_name(exe: &str) -> &str {
    exe.rsplit(['\\', '/']).next().unwrap_or(exe)
}

fn verb_key(ext: &str, verb: &str) -> String {
    format!(r"SystemFileAssociations\{ext}\shell\{verb}")
}

fn progids_key(ext: &str) -> String {
    format!(r"{ext}\OpenWithProgids")
}

fn refresh_explorer() {
    // SAFETY: this event takes no items.
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testreg::Scratch;

    const EXE: &str = r"C:\برنامج تصوير\SMC.exe";

    fn get(m: &ExplorerMenu, sub: &str, name: &str) -> Option<String> {
        CURRENT_USER.open(m.path(sub)).ok()?.get_string(name).ok()
    }

    #[test]
    fn registers_every_video_type() {
        let s = Scratch::new("explorer_add");
        let m = ExplorerMenu { classes: s.0.clone() };
        assert_eq!(m.command(), None);
        m.offer(EXE).unwrap();
        assert!(m.is_offered_for(EXE) && !m.is_offered_for(r"C:\old\SMC.exe"));
        assert_eq!(m.command(), None, "only in the list of Open with");
        m.register(EXE).unwrap();
        assert!(m.is_registered_for(EXE));
        assert!(!m.is_registered_for(r"C:\old\SMC.exe"));
        for ext in VIDEO_EXTS {
            let verb = verb_key(ext, "SMCPlay");
            assert_eq!(get(&m, &verb, "").unwrap(), "▶ Play Fullscreen in SMC");
            assert_eq!(get(&m, &format!(r"{verb}\command"), "").unwrap(), "\"C:\\برنامج تصوير\\SMC.exe\" \"%1\"");
            let k = CURRENT_USER.open(m.path(&progids_key(ext))).unwrap();
            assert_eq!(k.get_type(PROGID).unwrap(), REG_NONE, "{ext}");
        }
        assert_eq!(get(&m, r"Applications\SMC.exe", "FriendlyAppName").unwrap(), "SMC");
    }

    #[test]
    fn unregister_removes_ours_and_old_ones_but_nobody_elses() {
        let s = Scratch::new("explorer_remove");
        let m = ExplorerMenu { classes: s.0.clone() };
        m.unregister().unwrap(); // nothing there is not an error
        m.withdraw(EXE).unwrap();
        m.offer(EXE).unwrap();
        m.offer_pictures(EXE).unwrap();
        assert!(m.offers_pictures_for(EXE) && !m.offers_pictures_for(r"C:\old\SMC.exe"));
        assert_eq!(get(&m, r"SMC.Picture\Capabilities\FileAssociations", ".webp").unwrap(), "SMC.Picture");
        m.register(EXE).unwrap();
        m.set(&verb_key(".mp4", OLD_VERB), "", "old").unwrap();
        m.set(&verb_key(".mp4", "VLCPlay"), "", "vlc").unwrap();
        let mp4 = CURRENT_USER.create(m.path(&progids_key(".mp4"))).unwrap();
        for p in ["VLC.mp4", OLD_PROGID] {
            mp4.set_bytes(p, REG_NONE, &[]).unwrap();
        }
        m.unregister().unwrap();
        assert_eq!(m.command(), None);
        assert!(m.is_offered_for(EXE), "the menu is off, Open with stays");
        m.withdraw(EXE).unwrap();
        assert_eq!(get(&m, &verb_key(".mp4", OLD_VERB), ""), None);
        assert_eq!(get(&m, &verb_key(".mp4", "VLCPlay"), "").unwrap(), "vlc");
        assert!(mp4.get_type("VLC.mp4").is_ok());
        assert!(mp4.get_type(PROGID).is_err() && mp4.get_type(OLD_PROGID).is_err());
        assert!(CURRENT_USER.open(m.path(PROGID)).is_err() && CURRENT_USER.open(m.path(PICTURE)).is_err());
        assert!(CURRENT_USER.open(m.path(r"Applications\SMC.exe")).is_err());
    }
}
