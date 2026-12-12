//! Global hotkeys. Keyboard combinations use `RegisterHotKey` (no hook, zero cost while idle).
//! Mouse buttons can not be registered, so they are polled, and only while one is configured.
//! A keyboard combination another program already owns is polled too, so it still works.
//!
//! One thread owns all of it. It sends the id of the pressed hotkey over a channel.

use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread::JoinHandle;

use smc_core::hotkey::Hotkey;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::{GetCurrentThreadId, INFINITE};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_NOREPEAT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    MsgWaitForMultipleObjects, PeekMessageW, PostThreadMessageW, MSG, PM_NOREMOVE, PM_REMOVE, QS_ALLINPUT, WM_APP,
    WM_HOTKEY,
};

use crate::keys::{is_down, mods_down, POLL};

/// How a hotkey ended up being watched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Binding {
    /// Registered with Windows.
    Registered,
    /// A mouse button, polled.
    Polled,
    /// Another program owns this combination. We poll it: it works, but both programs react.
    Shared,
    /// The same combination appears earlier in the list; this one is not watched.
    Duplicate,
    /// Stored, not active until `resume`.
    Paused,
}

enum Cmd {
    Set(Vec<(u32, Hotkey)>, Sender<Vec<Binding>>),
    Pause(Sender<Vec<Binding>>),
    Resume(Sender<Vec<Binding>>),
    Quit,
}

pub struct HotkeyManager {
    tx: Sender<Cmd>,
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
}

impl HotkeyManager {
    /// Start the worker. `pressed` receives the id of each hotkey as it is pressed.
    pub fn start(pressed: Sender<u32>) -> std::io::Result<HotkeyManager> {
        let (tx, rx) = channel();
        let (ready_tx, ready_rx) = channel();
        let thread = std::thread::Builder::new().name("smc-hotkeys".into()).spawn(move || {
            // Make Windows create this thread's message queue before anyone posts to it.
            let mut msg = MSG::default();
            // SAFETY: `msg` outlives the call.
            let id = unsafe {
                let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
                GetCurrentThreadId()
            };
            if ready_tx.send(id).is_ok() {
                Worker { pressed, wanted: vec![], active: vec![], paused: false, next_id: 1 }.run(&rx);
            }
        })?;
        let thread_id = ready_rx.recv().map_err(std::io::Error::other)?;
        Ok(HotkeyManager { tx, thread_id, thread: Some(thread) })
    }

    /// Replace all hotkeys. Answers how each one is watched, in the same order.
    pub fn set(&self, hotkeys: Vec<(u32, Hotkey)>) -> Vec<Binding> {
        self.ask(|reply| Cmd::Set(hotkeys, reply))
    }

    /// Release everything, e.g. while the user records a new shortcut.
    pub fn pause(&self) {
        self.ask(Cmd::Pause);
    }

    /// Undo `pause`. Keys still held from recording do not fire until pressed again.
    pub fn resume(&self) -> Vec<Binding> {
        self.ask(Cmd::Resume)
    }

    fn ask(&self, cmd: impl FnOnce(Sender<Vec<Binding>>) -> Cmd) -> Vec<Binding> {
        let (tx, rx) = channel();
        self.send(cmd(tx));
        rx.recv().unwrap_or_default()
    }

    fn send(&self, cmd: Cmd) {
        if self.tx.send(cmd).is_ok() {
            // SAFETY: plain call; the queue exists (see `start`).
            let _ = unsafe { PostThreadMessageW(self.thread_id, WM_APP, WPARAM(0), LPARAM(0)) };
        }
    }
}

impl Drop for HotkeyManager {
    fn drop(&mut self) {
        self.send(Cmd::Quit);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Turns "is it down?" samples into single presses.
struct Press {
    was_down: bool,
}

impl Press {
    /// True exactly once per press, and only if the modifiers match at that moment.
    fn update(&mut self, down: bool, mods_match: bool) -> bool {
        let fired = down && !self.was_down && mods_match;
        self.was_down = down;
        fired
    }
}

struct Active {
    id: u32,
    hk: Hotkey,
    binding: Binding,
    /// The id given to RegisterHotKey, for `Binding::Registered`.
    os_id: i32,
    press: Press,
    /// Still held since before it was registered: ignore it until it is released.
    stale: bool,
}

impl Active {
    fn needs_polling(&self) -> bool {
        self.stale || matches!(self.binding, Binding::Polled | Binding::Shared)
    }

    /// Returns true when this hotkey was just pressed (polled hotkeys only).
    fn poll(&mut self, down: &dyn Fn(u16) -> bool) -> bool {
        let key = down(self.hk.key.vk());
        if self.binding == Binding::Registered {
            self.stale &= key;
            return false;
        }
        self.press.update(key, mods_down(down) == self.hk.mods)
    }
}

struct Worker {
    pressed: Sender<u32>,
    wanted: Vec<(u32, Hotkey)>,
    active: Vec<Active>,
    paused: bool,
    next_id: i32,
}

impl Worker {
    fn run(mut self, rx: &Receiver<Cmd>) {
        loop {
            while let Ok(cmd) = rx.try_recv() {
                let reply = match cmd {
                    Cmd::Set(list, reply) => {
                        self.wanted = list;
                        reply
                    }
                    Cmd::Pause(reply) => {
                        self.paused = true;
                        reply
                    }
                    Cmd::Resume(reply) => {
                        self.paused = false;
                        reply
                    }
                    Cmd::Quit => {
                        self.release();
                        return;
                    }
                };
                let _ = reply.send(self.rebind());
            }
            // Sleep until Windows has something for us; only wake up regularly if we must poll.
            let polling = self.active.iter().any(Active::needs_polling);
            let timeout = if polling { POLL.as_millis() as u32 } else { INFINITE };
            let mut msg = MSG::default();
            // SAFETY: `msg` outlives the calls, no handles are passed.
            unsafe {
                MsgWaitForMultipleObjects(None, false, timeout, QS_ALLINPUT);
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_HOTKEY {
                        self.on_hotkey(msg.wParam.0 as i32);
                    }
                }
            }
            for a in self.active.iter_mut().filter(|a| a.needs_polling()) {
                if a.poll(&is_down) {
                    let _ = self.pressed.send(a.id);
                }
            }
        }
    }

    fn on_hotkey(&self, os_id: i32) {
        // `os_id` is not reused soon, so a message left over from an old binding finds nothing.
        let hit = self.active.iter().find(|a| a.binding == Binding::Registered && a.os_id == os_id);
        if let Some(a) = hit.filter(|a| !a.stale) {
            let _ = self.pressed.send(a.id);
        }
    }

    fn release(&mut self) {
        for a in self.active.drain(..).filter(|a| a.binding == Binding::Registered) {
            // SAFETY: plain call, on the thread that registered it.
            let _ = unsafe { UnregisterHotKey(None, a.os_id) };
        }
    }

    fn rebind(&mut self) -> Vec<Binding> {
        self.release();
        if self.paused {
            return vec![Binding::Paused; self.wanted.len()];
        }
        let wanted = self.wanted.clone();
        let mut out = Vec::with_capacity(wanted.len());
        for (i, (id, hk)) in wanted.iter().enumerate() {
            if wanted[..i].iter().any(|(_, earlier)| earlier == hk) {
                out.push(Binding::Duplicate);
                continue;
            }
            let os_id = self.next_id;
            self.next_id = if os_id >= 0xBFFF { 1 } else { os_id + 1 };
            let held = is_down(hk.key.vk());
            let binding = if !hk.is_registrable() {
                Binding::Polled
            } else if register(os_id, hk) {
                Binding::Registered
            } else {
                Binding::Shared
            };
            let stale = held && binding == Binding::Registered;
            self.active.push(Active { id: *id, hk: *hk, binding, os_id, press: Press { was_down: held }, stale });
            out.push(binding);
        }
        out
    }
}

fn register(os_id: i32, hk: &Hotkey) -> bool {
    // smc_core uses the same modifier bits as Windows (MOD_ALT = 1, MOD_CONTROL = 2, ...).
    let mods = HOT_KEY_MODIFIERS(u32::from(hk.mods)) | MOD_NOREPEAT;
    // SAFETY: plain call; no window, so WM_HOTKEY goes to this thread's queue.
    unsafe { RegisterHotKey(None, os_id, mods, u32::from(hk.key.vk())) }.is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use smc_core::hotkey::{ALT, CTRL, SHIFT, WIN};
    use std::time::Duration;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, MOD_ALT,
        MOD_CONTROL, MOD_SHIFT, MOD_WIN, VIRTUAL_KEY,
    };

    fn hk(s: &str) -> Hotkey {
        Hotkey::parse(s).unwrap()
    }

    fn polled(s: &str) -> Active {
        Active { id: 1, hk: hk(s), binding: Binding::Polled, os_id: 1, press: Press { was_down: false }, stale: false }
    }

    const SHIFT_VK: u16 = 0x10;

    #[test]
    fn modifier_bits_match_windows() {
        assert_eq!(u32::from(ALT), MOD_ALT.0);
        assert_eq!(u32::from(CTRL), MOD_CONTROL.0);
        assert_eq!(u32::from(SHIFT), MOD_SHIFT.0);
        assert_eq!(u32::from(WIN), MOD_WIN.0);
    }

    #[test]
    fn a_held_mouse_button_fires_once() {
        for (name, vk) in [("mouse3", 0x04), ("mouse4", 0x05), ("mouse5", 0x06)] {
            let mut a = polled(name);
            assert!(!a.poll(&|_| false));
            assert!(a.poll(&|k| k == vk), "{name}");
            assert!(!a.poll(&|k| k == vk), "{name} still held");
            assert!(!a.poll(&|_| false));
            assert!(a.poll(&|k| k == vk), "{name} pressed again");
        }
    }

    #[test]
    fn modifiers_must_match_when_the_button_goes_down() {
        let mut a = polled("shift+mouse4");
        assert!(!a.poll(&|k| k == 0x05));
        // adding Shift later is not a new press
        assert!(!a.poll(&|k| k == 0x05 || k == SHIFT_VK));
        assert!(!a.poll(&|k| k == SHIFT_VK));
        assert!(a.poll(&|k| k == 0x05 || k == SHIFT_VK));
        // and a plain button does not react to the combination
        assert!(!polled("mouse4").poll(&|k| k == 0x05 || k == SHIFT_VK));
    }

    #[test]
    fn a_button_held_while_binding_does_not_fire() {
        let mut a = polled("mouse4");
        a.press.was_down = true; // what `rebind` records after the user recorded "mouse4"
        assert!(!a.poll(&|k| k == 0x05));
        assert!(!a.poll(&|_| false));
        assert!(a.poll(&|k| k == 0x05));
    }

    // The tests below use F20..F23: real keyboards do not have them.

    #[test]
    fn registers_pauses_resumes_and_releases() {
        let (tx, _rx) = channel();
        let m = HotkeyManager::start(tx).unwrap();
        let combo = hk("ctrl+alt+shift+f20");
        assert_eq!(
            m.set(vec![(1, combo), (2, hk("mouse4")), (3, combo)]),
            [Binding::Registered, Binding::Polled, Binding::Duplicate]
        );
        assert!(!can_register(&combo), "we own it now");
        m.pause();
        assert!(can_register(&combo), "pause must release it");
        assert_eq!(m.set(vec![(1, combo)]), [Binding::Paused], "changing hotkeys does not end a pause");
        assert_eq!(m.resume(), [Binding::Registered]);
        drop(m);
        assert!(can_register(&combo), "dropping must release it");
    }

    #[test]
    fn a_combination_owned_by_someone_else_is_reported_as_shared() {
        let combo = hk("ctrl+alt+shift+f21");
        let (tx, _rx) = channel();
        let (tx2, _rx2) = channel();
        let first = HotkeyManager::start(tx).unwrap();
        let second = HotkeyManager::start(tx2).unwrap();
        assert_eq!(first.set(vec![(1, combo)]), [Binding::Registered]);
        assert_eq!(second.set(vec![(1, combo)]), [Binding::Shared]);
    }

    fn can_register(hk: &Hotkey) -> bool {
        let ok = register(0x7000, hk);
        if ok {
            // SAFETY: plain call, same thread.
            let _ = unsafe { UnregisterHotKey(None, 0x7000) };
        }
        ok
    }

    fn key(vk: u16, up: bool) {
        let flags = if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) };
        let ki = KEYBDINPUT { wVk: VIRTUAL_KEY(vk), dwFlags: flags, ..Default::default() };
        let input = INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki } };
        // SAFETY: one fully initialised INPUT of the stated size.
        let sent = unsafe { SendInput(&[input], std::mem::size_of::<INPUT>() as i32) };
        assert_eq!(sent, 1, "Windows refused the simulated key (locked screen?)");
        std::thread::sleep(Duration::from_millis(60));
    }

    /// End to end through Windows itself, with keys no keyboard has. Needs an unlocked desktop
    /// and nobody holding Ctrl/Alt/Shift: `cargo test -p smc-win -- --ignored`
    #[test]
    #[ignore = "presses real (harmless) keys: F22 and F23"]
    fn real_key_presses_arrive() {
        const F22: u16 = 0x85;
        const F23: u16 = 0x86;
        let wait = Duration::from_millis(500);
        let (tx, rx) = channel();
        let (tx2, rx2) = channel();
        let m = HotkeyManager::start(tx).unwrap();
        let other = HotkeyManager::start(tx2).unwrap();
        assert_eq!(other.set(vec![(9, hk("f23"))]), [Binding::Registered]);
        assert_eq!(m.set(vec![(1, hk("f22")), (2, hk("f23"))]), [Binding::Registered, Binding::Shared]);

        key(F22, false);
        key(F22, false); // auto-repeat
        key(F22, true);
        assert_eq!(rx.recv_timeout(wait), Ok(1), "registered path");
        assert!(rx.recv_timeout(wait).is_err(), "auto-repeat must not fire again");

        key(F23, false);
        assert!(crate::keys::is_held(&hk("f23")), "push-to-talk sees it held");
        key(F23, true);
        assert!(!crate::keys::is_held(&hk("f23")));
        assert_eq!(rx.recv_timeout(wait), Ok(2), "polled path");
        assert_eq!(rx2.recv_timeout(wait), Ok(9), "the owner still gets it");

        m.pause();
        key(F22, false);
        assert_eq!(m.resume()[0], Binding::Registered);
        key(F22, false); // still held from "recording": auto-repeat
        key(F22, true);
        assert!(rx.recv_timeout(wait).is_err(), "a key held across resume must stay silent");
        key(F22, false);
        key(F22, true);
        assert_eq!(rx.recv_timeout(wait), Ok(1), "and work again after release");
    }
}
