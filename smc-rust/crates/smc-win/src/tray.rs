//! The icon next to the clock. It lives on its own thread with a hidden window; picking a menu
//! item (or left-clicking the icon, which picks the default item) sends that item's id.

use std::cell::Cell;
use std::ffi::c_void;
use std::mem::size_of;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetMessageW, GetSystemMetrics, GetWindowLongPtrW, KillTimer, LoadIconW,
    LoadImageW, PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SetForegroundWindow,
    SetMenuDefaultItem, SetTimer, SetWindowLongPtrW, TrackPopupMenu, GWLP_USERDATA, HICON, IDI_APPLICATION,
    IMAGE_ICON, LR_LOADFROMFILE, MF_SEPARATOR, MF_STRING, MSG, SM_CXSMICON, SM_CYSMICON, TPM_BOTTOMALIGN,
    TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, WINDOW_STYLE, WM_APP, WM_CLOSE, WM_DESTROY, WM_LBUTTONDBLCLK,
    WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WM_TIMER, WNDCLASSW, WS_EX_TOOLWINDOW,
};

use crate::wide;

const CLASS: PCWSTR = w!("SmcTrayWindow");
const WM_ICON: u32 = WM_APP + 1;
const WM_REFRESH: u32 = WM_APP + 2;
const RETRY_TIMER: usize = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuItem {
    /// `id` must not be 0.
    Action { id: u32, label: String },
    /// Bold, and what a left click on the icon does.
    Default { id: u32, label: String },
    Separator,
}

impl MenuItem {
    pub fn action(id: u32, label: &str) -> MenuItem {
        MenuItem::Action { id, label: label.into() }
    }

    pub fn default(id: u32, label: &str) -> MenuItem {
        MenuItem::Default { id, label: label.into() }
    }
}

struct Content {
    tooltip: String,
    menu: Vec<MenuItem>,
}

type Shared = Arc<Mutex<Content>>;

fn lock(s: &Shared) -> MutexGuard<'_, Content> {
    s.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Tray {
    shared: Shared,
    hwnd: isize,
    thread: Option<JoinHandle<()>>,
}

impl Tray {
    /// Show the icon (`icon`: an .ico file; a plain default if it can not be loaded).
    pub fn start(
        icon: Option<PathBuf>,
        tooltip: &str,
        menu: Vec<MenuItem>,
        picked: Sender<u32>,
    ) -> std::io::Result<Tray> {
        let shared = Arc::new(Mutex::new(Content { tooltip: tooltip.into(), menu }));
        let for_thread = shared.clone();
        let (tx, rx) = channel();
        let thread = std::thread::Builder::new().name("smc-tray".into()).spawn(move || {
            // SAFETY: `run` keeps the window and its state on this thread.
            unsafe { run(icon, for_thread, picked, &tx) }
        })?;
        let hwnd = rx.recv().map_err(std::io::Error::other)?.map_err(std::io::Error::other)?;
        Ok(Tray { shared, hwnd, thread: Some(thread) })
    }

    /// Text shown when the mouse rests on the icon (Windows shows at most 127 characters).
    pub fn set_tooltip(&self, text: &str) {
        lock(&self.shared).tooltip = text.into();
        self.post(WM_REFRESH);
    }

    /// Used the next time the menu opens.
    pub fn set_menu(&self, menu: Vec<MenuItem>) {
        lock(&self.shared).menu = menu;
    }

    fn post(&self, msg: u32) {
        // SAFETY: posting to a window from another thread is allowed.
        let _ = unsafe { PostMessageW(Some(HWND(self.hwnd as *mut c_void)), msg, WPARAM(0), LPARAM(0)) };
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.post(WM_CLOSE);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct Window {
    shared: Shared,
    picked: Sender<u32>,
    icon: HICON,
    /// Explorer broadcasts this when the taskbar (re)appears, e.g. after a crash.
    taskbar_created: u32,
    skip_next_up: Cell<bool>,
    menu_open: Cell<bool>,
}

unsafe fn run(
    icon: Option<PathBuf>,
    shared: Shared,
    picked: Sender<u32>,
    ready: &Sender<windows::core::Result<isize>>,
) {
    let (icon, owned) = load_icon(icon);
    let state = Window {
        shared,
        picked,
        icon,
        taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
        skip_next_up: Cell::new(false),
        menu_open: Cell::new(false),
    };
    match create_window() {
        Ok(hwnd) => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, &state as *const Window as isize);
            add_icon(hwnd, &state);
            let _ = ready.send(Ok(hwnd.0 as isize));
            let mut msg = MSG::default();
            // > 0: neither WM_QUIT (0) nor an error (-1)
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                DispatchMessageW(&msg);
            }
        }
        Err(e) => {
            let _ = ready.send(Err(e));
        }
    }
    if owned {
        let _ = DestroyIcon(state.icon);
    }
}

unsafe fn create_window() -> windows::core::Result<HWND> {
    let instance = HINSTANCE(GetModuleHandleW(None)?.0);
    let class =
        WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: instance, lpszClassName: CLASS, ..Default::default() };
    // Fails if an earlier Tray registered it: the class is then simply reused.
    RegisterClassW(&class);
    // A normal (never shown) window: message-only windows do not get the TaskbarCreated broadcast.
    let style = WINDOW_STYLE(0);
    CreateWindowExW(WS_EX_TOOLWINDOW, CLASS, w!("SMC"), style, 0, 0, 0, 0, None, None, Some(instance), None)
}

/// The icon, and whether we must destroy it.
unsafe fn load_icon(path: Option<PathBuf>) -> (HICON, bool) {
    if let Some(p) = path {
        let file = wide(&p.to_string_lossy());
        let (cx, cy) = (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON));
        if let Ok(h) = LoadImageW(None, PCWSTR(file.as_ptr()), IMAGE_ICON, cx, cy, LR_LOADFROMFILE) {
            return (HICON(h.0), true);
        }
    }
    (LoadIconW(None, IDI_APPLICATION).unwrap_or_default(), false)
}

fn icon_data(hwnd: HWND, state: &Window) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_ICON,
        hIcon: state.icon,
        szTip: tip(&lock(&state.shared).tooltip),
        ..Default::default()
    }
}

/// Cut to what Windows accepts, never in the middle of a character.
fn tip(text: &str) -> [u16; 128] {
    let mut out = [0u16; 128];
    let mut n = 0;
    for c in text.chars() {
        let len = c.len_utf16();
        if n + len > 127 {
            break;
        }
        c.encode_utf16(&mut out[n..]);
        n += len;
    }
    out
}

unsafe fn add_icon(hwnd: HWND, state: &Window) {
    // Right after sign-in the taskbar may not be there yet: keep trying once a second.
    if Shell_NotifyIconW(NIM_ADD, &icon_data(hwnd, state)).as_bool() {
        let _ = KillTimer(Some(hwnd), RETRY_TIMER);
    } else {
        SetTimer(Some(hwnd), RETRY_TIMER, 1000, None);
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: null until `run` stores its `Window`, which outlives the message loop. Shared access
    // only (Cell / Mutex), so re-entry while the menu is open is fine.
    let Some(state) = (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Window).as_ref() else {
        return DefWindowProcW(hwnd, msg, wp, lp);
    };
    match msg {
        WM_ICON => match lp.0 as u32 {
            WM_LBUTTONDBLCLK => state.skip_next_up.set(true), // its first click already counted
            WM_LBUTTONUP => {
                if !state.skip_next_up.take() {
                    let id = default_id(&lock(&state.shared).menu);
                    if let Some(id) = id {
                        let _ = state.picked.send(id);
                    }
                }
            }
            WM_RBUTTONUP => open_menu(hwnd, state),
            _ => {}
        },
        WM_REFRESH => {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &icon_data(hwnd, state));
        }
        WM_TIMER => add_icon(hwnd, state),
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
        }
        WM_DESTROY => {
            let _ = Shell_NotifyIconW(NIM_DELETE, &icon_data(hwnd, state));
            PostQuitMessage(0);
        }
        m if m == state.taskbar_created => add_icon(hwnd, state),
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

fn default_id(menu: &[MenuItem]) -> Option<u32> {
    menu.iter().find_map(|m| match m {
        MenuItem::Default { id, .. } => Some(*id),
        _ => None,
    })
}

unsafe fn open_menu(hwnd: HWND, state: &Window) {
    if state.menu_open.replace(true) {
        return; // already open: `show_menu` still runs further up this thread's stack
    }
    if let Some(id) = show_menu(hwnd, state) {
        let _ = state.picked.send(id);
    }
    state.menu_open.set(false);
}

unsafe fn show_menu(hwnd: HWND, state: &Window) -> Option<u32> {
    let items = lock(&state.shared).menu.clone();
    let menu = CreatePopupMenu().ok()?;
    for item in &items {
        let _ = match item {
            MenuItem::Separator => AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()),
            MenuItem::Action { id, label } | MenuItem::Default { id, label } => {
                // "&" would underline the next letter
                let text = wide(&label.replace('&', "&&"));
                AppendMenuW(menu, MF_STRING, *id as usize, PCWSTR(text.as_ptr()))
            }
        };
    }
    if let Some(id) = default_id(&items) {
        let _ = SetMenuDefaultItem(menu, id, 0);
    }
    let mut at = POINT::default();
    let _ = GetCursorPos(&mut at);
    // Both needed so the menu closes when the user clicks elsewhere (documented Windows quirk).
    let _ = SetForegroundWindow(hwnd);
    let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN;
    let id = TrackPopupMenu(menu, flags, at.x, at.y, None, hwnd, None).0;
    let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
    let _ = DestroyMenu(menu);
    u32::try_from(id).ok().filter(|id| *id != 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn long_tooltips_are_cut_between_characters() {
        assert_eq!(tip("SMC")[..4], [b'S' as u16, b'M' as u16, b'C' as u16, 0]);
        let t = tip(&format!("{}😀", "س".repeat(126))); // the emoji needs two units, one is left
        assert_eq!(t[125], 'س' as u16);
        assert_eq!(t[126..], [0, 0]);
    }

    /// Talks to the window the way Explorer does; the icon is visible for a moment.
    #[test]
    fn clicks_pick_the_default_item_and_drop_cleans_up() {
        let menu = vec![MenuItem::action(5, "Save"), MenuItem::Separator, MenuItem::default(7, "Open")];
        let (tx, rx) = channel();
        let tray = Tray::start(Some("no-such-file.ico".into()), "SMC test", menu, tx).unwrap();
        let click = |what: u32| {
            let hwnd = HWND(tray.hwnd as *mut c_void);
            // SAFETY: posting to our own window.
            unsafe { PostMessageW(Some(hwnd), WM_ICON, WPARAM(1), LPARAM(what as isize)) }.unwrap();
        };
        click(WM_LBUTTONUP);
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok(7));
        // a double click is one action: down, up, double, up
        click(WM_LBUTTONUP);
        click(WM_LBUTTONDBLCLK);
        click(WM_LBUTTONUP);
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok(7));
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
        tray.set_tooltip("changed");
        drop(tray);
        assert!(rx.recv().is_err(), "thread must be gone");
        // the window class is reusable
        let (tx, _rx) = channel();
        Tray::start(None, "again", vec![], tx).unwrap();
    }

    /// Asks Explorer itself where the icon is, then opens the menu and picks the second item with
    /// the keyboard. `cargo test -p smc-win -- --ignored`
    #[test]
    #[ignore = "needs a taskbar, and opens a menu on screen for a moment"]
    fn explorer_shows_the_icon_and_the_menu_works() {
        use windows::Win32::UI::Input::KeyboardAndMouse::{VK_DOWN, VK_RETURN};
        use windows::Win32::UI::Shell::{Shell_NotifyIconGetRect, NOTIFYICONIDENTIFIER};
        use windows::Win32::UI::WindowsAndMessaging::WM_KEYDOWN;

        let menu = vec![MenuItem::action(5, "Save & more"), MenuItem::Separator, MenuItem::default(7, "خروج")];
        let (tx, rx) = channel();
        let tray = Tray::start(None, "SMC test", menu, tx).unwrap();
        let hwnd = HWND(tray.hwnd as *mut c_void);
        let where_is_it = NOTIFYICONIDENTIFIER {
            cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
            hWnd: hwnd,
            uID: 1,
            ..Default::default()
        };
        // SAFETY: the struct is complete and outlives the call.
        let rect = unsafe { Shell_NotifyIconGetRect(&where_is_it) }.expect("Explorer knows the icon");
        assert!(rect.right > rect.left, "{rect:?}");

        let post = |msg, w: u16, l: u32| {
            // SAFETY: posting to our own window.
            unsafe { PostMessageW(Some(hwnd), msg, WPARAM(w as usize), LPARAM(l as isize)) }.unwrap();
            std::thread::sleep(Duration::from_millis(300));
        };
        post(WM_ICON, 1, WM_RBUTTONUP);
        post(WM_KEYDOWN, VK_DOWN.0, 0);
        post(WM_KEYDOWN, VK_DOWN.0, 0); // skips the separator
        post(WM_KEYDOWN, VK_RETURN.0, 0);
        assert_eq!(rx.recv_timeout(Duration::from_secs(3)), Ok(7));
        drop(tray);
        // SAFETY: as above.
        assert!(unsafe { Shell_NotifyIconGetRect(&where_is_it) }.is_err(), "the icon must be gone");
    }
}
