//! "Start with Windows": a value under HKCU\...\Run, plus the switch Task Manager keeps elsewhere.

use windows_registry::CURRENT_USER;

use crate::Result;

/// Same value name as the Python app and its installer, so an upgrade replaces the old entry.
pub const VALUE_NAME: &str = "SMCOverlay";

/// Before the rename.
const OLD_NAME: &str = "ClipVaultOverlay";

const BASE: &str = r"Software\Microsoft\Windows\CurrentVersion";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Off,
    On,
    /// The entry exists, but the user turned it off in Task Manager or Windows Settings.
    BlockedByUser,
}

pub struct Autostart {
    run: String,
    approved: String,
    name: String,
}

impl Default for Autostart {
    fn default() -> Self {
        Autostart::at(BASE, VALUE_NAME)
    }
}

impl Autostart {
    pub fn old() -> Self {
        Autostart::at(BASE, OLD_NAME)
    }

    fn at(base: &str, name: &str) -> Autostart {
        Autostart {
            run: format!(r"{base}\Run"),
            approved: format!(r"{base}\Explorer\StartupApproved\Run"),
            name: name.into(),
        }
    }

    /// Start `exe` quietly (`--minimized`) at sign-in. Clears a block from Task Manager, so call
    /// it only when the user asked for it.
    pub fn enable(&self, exe: &str) -> Result<()> {
        CURRENT_USER.create(&self.run)?.set_string(&self.name, command_for(exe))?;
        self.clear_block()
    }

    pub fn disable(&self) -> Result<()> {
        if self.command().is_some() {
            CURRENT_USER.create(&self.run)?.remove_value(&self.name)?;
        }
        self.clear_block()
    }

    pub fn state(&self) -> State {
        if self.command().is_none() {
            return State::Off;
        }
        match CURRENT_USER.open(&self.approved).and_then(|k| k.get_value(&self.name)) {
            // first byte: even = allowed, odd = turned off (the rest says when)
            Ok(v) if v.first().is_some_and(|b| b % 2 == 1) => State::BlockedByUser,
            _ => State::On,
        }
    }

    /// The registered command line, e.g. to notice it points at an old install.
    pub fn command(&self) -> Option<String> {
        CURRENT_USER.open(&self.run).ok()?.get_string(&self.name).ok()
    }

    fn clear_block(&self) -> Result<()> {
        // usually not there, which is fine
        if CURRENT_USER.open(&self.approved).and_then(|k| k.get_type(&self.name)).is_ok() {
            CURRENT_USER.create(&self.approved)?.remove_value(&self.name)?;
        }
        Ok(())
    }
}

pub fn command_for(exe: &str) -> String {
    format!("\"{exe}\" --minimized")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testreg::Scratch;
    use windows_registry::Type;

    #[test]
    fn on_and_off_again() {
        let s = Scratch::new("autostart");
        let a = Autostart::at(&s.0, VALUE_NAME);
        assert_eq!(a.state(), State::Off);
        a.disable().unwrap(); // nothing to remove is not an error
        a.enable(r"C:\برنامج تصوير\SMC.exe").unwrap();
        assert_eq!(a.state(), State::On);
        assert_eq!(a.command().unwrap(), "\"C:\\برنامج تصوير\\SMC.exe\" --minimized");
        a.disable().unwrap();
        assert_eq!(a.state(), State::Off);
    }

    #[test]
    fn task_manager_switch_is_seen_and_cleared_on_request() {
        let s = Scratch::new("approved");
        let a = Autostart::at(&s.0, VALUE_NAME);
        a.enable(r"C:\SMC.exe").unwrap();
        let k = CURRENT_USER.create(&a.approved).unwrap();
        // values as Windows 11 writes them
        k.set_bytes(VALUE_NAME, Type::Bytes, &[3, 0, 0, 0, 0xAF, 0x61, 0xDD, 1, 0, 0, 0, 0]).unwrap();
        assert_eq!(a.state(), State::BlockedByUser);
        k.set_bytes(VALUE_NAME, Type::Bytes, &[2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]).unwrap();
        assert_eq!(a.state(), State::On);
        k.set_bytes(VALUE_NAME, Type::Bytes, &[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]).unwrap();
        a.enable(r"C:\SMC.exe").unwrap();
        assert_eq!(a.state(), State::On);
    }

    #[test]
    fn default_uses_the_real_windows_location() {
        let a = Autostart::default();
        assert_eq!(a.run, r"Software\Microsoft\Windows\CurrentVersion\Run");
        assert_eq!(a.approved, r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run");
    }
}
