//! Print Screen and Win + Shift + S take a screenshot with SMC, and Windows does not hear of them.
//!
//! Windows keeps Win + Shift + S for itself, so it can not be registered like other shortcuts (`hotkeys.rs`). A
//! keyboard hook sees the keys first. It exists only while the user wants this, looks at nothing but these two
//! combinations, and keeps nothing.

use std::cell::{Cell, RefCell};
use std::sync::mpsc::{channel, Sender};
use std::thread::JoinHandle;

use smc_core::hotkey::{SHIFT, WIN};
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, PeekMessageW, PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx, HC_ACTION,
    KBDLLHOOKSTRUCT, LLKHF_UP, MSG, PM_NOREMOVE, WH_KEYBOARD_LL, WM_QUIT,
};

use crate::keys::{is_down, mods_down};

/// The key and what is held with it.
const COMBOS: [(u32, u8); 2] = [(0x2C, 0), (0x53, WIN | SHIFT)];
/// No keyboard has this one.
const NO_KEY: u16 = 0xE8;

#[derive(Debug, PartialEq)]
enum Act {
    /// Not ours.
    Pass,
    /// Windows shall not hear of it.
    Keep,
    /// Just pressed.
    Fire(usize),
}

/// `ids`: which of the two are wanted. `held`: which are down since we took them.
fn decide(key: u32, up: bool, mods: impl Fn() -> u8, ids: [Option<u32>; 2], held: &mut [bool; 2]) -> Act {
    let Some(i) = COMBOS.iter().position(|c| c.0 == key) else { return Act::Pass };
    if held[i] {
        held[i] = !up; // else it repeats
        return Act::Keep;
    }
    if up || ids[i].is_none() || mods() != COMBOS[i].1 {
        return Act::Pass;
    }
    held[i] = true;
    Act::Fire(i)
}

struct Want {
    ids: [Option<u32>; 2],
    pressed: Sender<u32>,
}

thread_local! {
    static WANT: RefCell<Option<Want>> = const { RefCell::new(None) };
    static HELD: Cell<[bool; 2]> = const { Cell::new([false; 2]) };
}

unsafe extern "system" fn hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: with this code `lp` points to the key that was pressed.
        let k = unsafe { &*(lp.0 as *const KBDLLHOOKSTRUCT) };
        let mut held = HELD.get();
        let ids = WANT.with_borrow(|w| w.as_ref().map_or([None; 2], |w| w.ids));
        let act = decide(k.vkCode, k.flags.contains(LLKHF_UP), || mods_down(&is_down), ids, &mut held);
        HELD.set(held);
        if let Act::Fire(i) = act {
            WANT.with_borrow(|w| w.as_ref().and_then(|w| w.pressed.send(w.ids[i]?).ok()));
            if COMBOS[i].1 & WIN != 0 {
                // Windows saw its own key alone, and would open the Start menu when it is let go.
                nothing();
            }
        }
        if act != Act::Pass {
            return LRESULT(1);
        }
    }
    // SAFETY: handed on as it came.
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

fn nothing() {
    let key = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(NO_KEY), dwFlags: flags, ..Default::default() } },
    };
    // SAFETY: two whole INPUTs of the stated size.
    unsafe { SendInput(&[key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)], size_of::<INPUT>() as i32) };
}

/// As long as it lives, the keys belong to SMC.
pub struct Snip {
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
}

impl Snip {
    /// What `pressed` hears for Print Screen and for Win + Shift + S; `None` leaves that one to Windows.
    pub fn start(ids: [Option<u32>; 2], pressed: Sender<u32>) -> std::io::Result<Snip> {
        let (ready_tx, ready_rx) = channel();
        let thread = std::thread::Builder::new().name("smc-snip".into()).spawn(move || {
            WANT.set(Some(Want { ids, pressed }));
            let mut msg = MSG::default();
            // SAFETY: the hook is called on this thread while it waits for messages, and is gone before the thread is.
            unsafe {
                let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE); // makes the queue for WM_QUIT
                let h = GetModuleHandleW(None).and_then(|m| SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), Some(m.into()), 0));
                let h = match h {
                    Ok(h) => h,
                    Err(e) => return drop(ready_tx.send(Err(e))),
                };
                let _ = ready_tx.send(Ok(GetCurrentThreadId()));
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {}
                let _ = UnhookWindowsHookEx(h);
            }
        })?;
        let thread_id = ready_rx.recv().map_err(std::io::Error::other)?.map_err(std::io::Error::other)?;
        Ok(Snip { thread_id, thread: Some(thread) })
    }
}

impl Drop for Snip {
    fn drop(&mut self) {
        // SAFETY: plain call; the queue exists (see `start`).
        let _ = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smc_core::hotkey::ALT;

    #[test]
    fn only_the_two_are_taken() {
        let (both, mut held) = ([Some(1), Some(2)], [false; 2]);
        let mut go = |key, up, mods, ids| decide(key, up, || mods, ids, &mut held);
        assert_eq!(go(0x41, false, WIN | SHIFT, both), Act::Pass);
        assert_eq!(go(0x53, false, 0, both), Act::Pass, "only a letter");
        assert_eq!(go(0x53, true, 0, both), Act::Pass);
        assert_eq!(go(0x53, false, WIN | SHIFT, both), Act::Fire(1));
        assert_eq!(go(0x53, false, WIN | SHIFT, both), Act::Keep, "it repeats");
        assert_eq!(go(0x53, true, 0, both), Act::Keep, "the others may be let go first");
        assert_eq!(go(0x2C, false, ALT, both), Act::Pass, "one window: Windows' own");
        assert_eq!(go(0x2C, false, 0, [None, Some(2)]), Act::Pass);
        assert_eq!(go(0x2C, false, 0, both), Act::Fire(0));
        assert_eq!(go(0x2C, true, 0, both), Act::Keep);
        assert_eq!(go(0x2C, false, 0, both), Act::Fire(0));
    }

    #[test]
    fn begins_and_ends() {
        let (tx, _rx) = channel();
        drop(Snip::start([None, None], tx).unwrap());
    }
}
