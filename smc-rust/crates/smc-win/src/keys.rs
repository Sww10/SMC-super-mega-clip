//! Live key / mouse-button state, and push-to-talk on top of it.
//!
//! Windows limit: while the focused window runs as administrator and SMC does not, Windows hides
//! key state from us. `RegisterHotKey` is not affected, polling (mouse buttons, push-to-talk) is.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use smc_core::hotkey::{Hotkey, ALT, CTRL, SHIFT, WIN};
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

/// How often held keys are sampled. A quick click lasts 50 ms or more, so none is missed.
pub const POLL: Duration = Duration::from_millis(10);

const VK_SHIFT: u16 = 0x10;
const VK_CONTROL: u16 = 0x11;
const VK_MENU: u16 = 0x12;
const VK_LWIN: u16 = 0x5B;
const VK_RWIN: u16 = 0x5C;

/// Is this virtual key (or mouse button) physically down right now?
pub fn is_down(vk: u16) -> bool {
    // SAFETY: plain call, no pointers. The top bit (sign) means "down".
    unsafe { GetAsyncKeyState(i32::from(vk)) < 0 }
}

/// The modifiers held right now, as `smc_core::hotkey` bits.
pub(crate) fn mods_down(down: &dyn Fn(u16) -> bool) -> u8 {
    let mut m = 0;
    if down(VK_MENU) {
        m |= ALT;
    }
    if down(VK_CONTROL) {
        m |= CTRL;
    }
    if down(VK_SHIFT) {
        m |= SHIFT;
    }
    if down(VK_LWIN) || down(VK_RWIN) {
        m |= WIN;
    }
    m
}

fn held(hk: &Hotkey, down: &dyn Fn(u16) -> bool) -> bool {
    // Extra modifiers are fine here: talking must not stop because the player holds Shift to run.
    down(hk.key.vk()) && mods_down(down) & hk.mods == hk.mods
}

/// True while the whole combination is held.
pub fn is_held(hk: &Hotkey) -> bool {
    held(hk, &is_down)
}

/// Watches one push-to-talk key and sends `true` / `false` whenever it changes. The first message
/// is the current state, so the receiver can mute right away. Stops when dropped.
pub struct PushToTalk {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl PushToTalk {
    pub fn start(hk: Hotkey, talking: Sender<bool>) -> std::io::Result<PushToTalk> {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let thread = std::thread::Builder::new().name("smc-ptt".into()).spawn(move || {
            let mut last = None;
            while !flag.load(Ordering::Relaxed) {
                let now = is_held(&hk);
                if last != Some(now) {
                    last = Some(now);
                    if talking.send(now).is_err() {
                        return;
                    }
                }
                std::thread::sleep(POLL);
            }
        })?;
        Ok(PushToTalk { stop, thread: Some(thread) })
    }
}

impl Drop for PushToTalk {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hk(s: &str) -> Hotkey {
        Hotkey::parse(s).unwrap()
    }

    #[test]
    fn push_to_talk_needs_the_whole_combination() {
        let only_v = |vk| vk == 0x56;
        let alt_v = |vk| vk == 0x56 || vk == VK_MENU;
        assert!(held(&hk("v"), &only_v));
        assert!(!held(&hk("alt+v"), &only_v));
        assert!(held(&hk("alt+v"), &alt_v));
        assert!(!held(&hk("alt+v"), &|vk| vk == VK_MENU));
    }

    #[test]
    fn push_to_talk_ignores_extra_modifiers() {
        assert!(held(&hk("mouse4"), &|vk| vk == 0x05 || vk == VK_SHIFT));
    }

    #[test]
    fn either_windows_key_counts() {
        assert_eq!(mods_down(&|vk| vk == VK_RWIN), WIN);
        assert_eq!(mods_down(&|vk| vk == VK_LWIN), WIN);
        assert_eq!(mods_down(&|vk| vk == VK_MENU || vk == VK_CONTROL), ALT | CTRL);
    }

    #[test]
    fn watcher_reports_the_initial_state_and_stops() {
        let (tx, rx) = std::sync::mpsc::channel();
        // F24: no keyboard has it, so it is never held
        let ptt = PushToTalk::start(hk("f24"), tx).unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)), Ok(false));
        drop(ptt);
        assert!(rx.recv().is_err(), "thread must be gone");
    }
}
