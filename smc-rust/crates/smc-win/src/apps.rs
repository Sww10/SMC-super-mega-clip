//! Which programs are on screen, to find out what is being played.

use windows::core::{BOOL, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT, WAIT_TIMEOUT};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetForegroundWindow, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId,
    IsIconic, IsWindowVisible,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppWindow {
    /// File name only: "game.exe".
    pub exe: String,
    pub pid: u32,
    pub title: String,
    pub class: String,
    /// Covers its whole monitor.
    pub fullscreen: bool,
    /// Its middle, to know on which monitor it is.
    pub place: (i32, i32),
}

impl AppWindow {
    fn read(hwnd: HWND) -> Option<AppWindow> {
        let mut pid = 0;
        let (mut title, mut class) = ([0u16; 256], [0u16; 128]);
        // SAFETY: plain calls into buffers that outlive them; a window that is gone gives empty text.
        let (t, c) = unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            (GetWindowTextW(hwnd, &mut title), GetClassNameW(hwnd, &mut class))
        };
        let text = |b: &[u16], n: i32| String::from_utf16_lossy(&b[..n.max(0) as usize]);
        let r = rect(hwnd);
        Some(AppWindow {
            exe: exe_name(pid)?,
            pid,
            title: text(&title, t),
            class: text(&class, c),
            fullscreen: fills_monitor(hwnd),
            place: ((r.left + r.right) / 2, (r.top + r.bottom) / 2),
        })
    }
}

/// The window the user is in.
pub fn foreground() -> Option<AppWindow> {
    // SAFETY: plain call.
    AppWindow::read(unsafe { GetForegroundWindow() })
}

/// Every visible window big enough to be a game, front to back.
pub fn visible() -> Vec<AppWindow> {
    unsafe extern "system" fn each(hwnd: HWND, lp: LPARAM) -> BOOL {
        // SAFETY: `lp` is the list below, alive and unshared during EnumWindows.
        let list = &mut *(lp.0 as *mut Vec<HWND>);
        let r = rect(hwnd);
        if IsWindowVisible(hwnd).as_bool()
            && !IsIconic(hwnd).as_bool()
            && r.right - r.left >= 640
            && r.bottom - r.top >= 420
        {
            list.push(hwnd);
        }
        true.into()
    }
    let mut found: Vec<HWND> = vec![];
    // SAFETY: the callback only uses the list during the call.
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&mut found as *mut _ as isize)) };
    found.into_iter().filter_map(AppWindow::read).collect()
}

pub fn is_running(pid: u32) -> bool {
    // SAFETY: the handle is closed right after its only use.
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) else {
            // Not allowed to look (a game running as administrator) still means it exists.
            return exe_name(pid).is_some();
        };
        let running = WaitForSingleObject(h, 0) == WAIT_TIMEOUT;
        let _ = CloseHandle(h);
        running
    }
}

fn exe_name(pid: u32) -> Option<String> {
    let mut path = [0u16; 1024];
    let mut len = path.len() as u32;
    // SAFETY: `len` is the real size of the buffer; the handle is closed right after its only use.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut len);
        let _ = CloseHandle(h);
        ok.ok()?;
    }
    let path = String::from_utf16_lossy(&path[..len as usize]);
    path.rsplit('\\').next().map(str::to_string)
}

fn rect(hwnd: HWND) -> RECT {
    let mut r = RECT::default();
    // SAFETY: `r` outlives the call; on failure it stays empty.
    let _ = unsafe { GetWindowRect(hwnd, &mut r) };
    r
}

fn fills_monitor(hwnd: HWND) -> bool {
    let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: `m` carries its own size and outlives the call.
    if !unsafe { GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut m) }.as_bool() {
        return false;
    }
    let (w, s) = (rect(hwnd), m.rcMonitor);
    w.left <= s.left && w.top <= s.top && w.right >= s.right && w.bottom >= s.bottom
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_its_own_process() {
        let me = std::process::id();
        assert!(exe_name(me).unwrap().starts_with("smc_win"));
        assert!(is_running(me));
        assert!(!is_running(0xFFFF_FFF0));
        for w in visible() {
            assert!(!w.exe.is_empty() && !w.exe.contains('\\'), "{w:?}");
        }
    }
}
