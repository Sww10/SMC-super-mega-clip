//! Recording a shortcut: the next key or mouse button the user presses, with its modifiers.
//!
//! Keys are read as key codes, not as letters, so it works the same with an Arabic keyboard layout.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use smc_core::hotkey::{Hotkey, Key};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use crate::keys::{is_down, mods_down, POLL};

const VK_ESCAPE: u16 = 0x1B;

/// Listens until a shortcut is pressed. Dropping it cancels.
pub struct ShortcutRecorder {
    stop: Arc<AtomicBool>,
}

impl ShortcutRecorder {
    /// `done` runs on the recorder's thread: the shortcut, or `None` after Esc or when the user
    /// switched to another program. It is not called after a drop.
    pub fn start(done: impl FnOnce(Option<Hotkey>) + Send + 'static) -> std::io::Result<ShortcutRecorder> {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        std::thread::Builder::new().name("shortcut recorder".into()).spawn(move || {
            let mut scan = Scan::new(&is_down);
            while !stopped.load(Ordering::Relaxed) {
                std::thread::sleep(POLL);
                let result = if in_front() { scan.step(&is_down) } else { Some(None) };
                if let Some(result) = result {
                    if !stopped.load(Ordering::Relaxed) {
                        done(result);
                    }
                    return;
                }
            }
        })?;
        Ok(ShortcutRecorder { stop })
    }
}

impl Drop for ShortcutRecorder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Never read what the user types into another program.
fn in_front() -> bool {
    let mut pid = 0;
    // SAFETY: plain calls; the number outlives the call.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid)) };
    pid == std::process::id()
}

struct Scan {
    /// Every key that can be a shortcut, and whether it was down at the last look.
    keys: Vec<(Key, bool)>,
}

impl Scan {
    fn new(down: &dyn Fn(u16) -> bool) -> Scan {
        let usable = |key: &Key| Hotkey { mods: 0, key: *key }.to_setting().is_some();
        let keys = [Key::Mouse3, Key::Mouse4, Key::Mouse5].into_iter().chain((0x08..=0xFE).map(Key::Vk));
        Scan { keys: keys.filter(usable).map(|k| (k, down(k.vk()))).collect() }
    }

    /// `None`: keep listening. A key that was already held does not count until pressed again.
    fn step(&mut self, down: &dyn Fn(u16) -> bool) -> Option<Option<Hotkey>> {
        let mut pressed = None;
        for (key, was) in &mut self.keys {
            let now = down(key.vk());
            if now && !*was && pressed.is_none() {
                pressed = Some(*key);
            }
            *was = now;
        }
        let key = pressed?;
        let mods = mods_down(down);
        Some((key != Key::Vk(VK_ESCAPE) || mods != 0).then_some(Hotkey { mods, key }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(keys: &'static [u16]) -> impl Fn(u16) -> bool {
        move |vk| keys.contains(&vk)
    }

    #[test]
    fn takes_the_first_new_key_with_its_modifiers() {
        let mut s = Scan::new(&held(&[0x52])); // R still held from before
        assert_eq!(s.step(&held(&[0x52])), None);
        assert_eq!(s.step(&held(&[0x12])), None, "Alt alone is not a shortcut");
        let got = s.step(&held(&[0x12, 0x52])).unwrap().unwrap();
        assert_eq!(got.to_setting().as_deref(), Some("alt+r"));
    }

    #[test]
    fn mouse_side_button_and_escape() {
        let mut s = Scan::new(&held(&[]));
        assert_eq!(s.step(&held(&[0x01])), None, "left click never counts");
        assert_eq!(s.step(&held(&[0x05])).unwrap().unwrap().key, Key::Mouse4);
        assert_eq!(Scan::new(&held(&[])).step(&held(&[VK_ESCAPE])), Some(None));
    }
}
