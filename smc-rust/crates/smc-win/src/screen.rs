//! Where the window sits, whether the user clicked next to it, and local dates.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_NCRENDERING_POLICY, DWMWA_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::Foundation::{COLORREF, FILETIME, HWND, POINT, RECT, SYSTEMTIME};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, GetSystemMetrics, GetWindowLongPtrW, GetWindowThreadProcessId, SetLayeredWindowAttributes,
    SetWindowLongPtrW, SetWindowPos, ShowWindow,
    SystemParametersInfoW, GWLP_HWNDPARENT, GWL_EXSTYLE, GWL_STYLE, WS_CAPTION, WS_POPUP, WS_THICKFRAME, HWND_NOTOPMOST, HWND_TOPMOST, SM_CXSCREEN, SM_CYSCREEN, SPI_GETWORKAREA,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, WS_EX_TOPMOST,
    LWA_ALPHA, LWA_COLORKEY, SW_HIDE, SW_SHOWNA, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
};

/// Real pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// The main monitor without the taskbar.
pub fn work_area() -> Option<Area> {
    let mut r = RECT::default();
    // SAFETY: SPI_GETWORKAREA fills exactly one RECT.
    unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA, 0, Some((&raw mut r).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .ok()?;
    Some(Area { x: r.left, y: r.top, width: r.right - r.left, height: r.bottom - r.top })
}

/// The main monitor, with the taskbar.
pub fn whole() -> Area {
    // SAFETY: plain queries.
    let (width, height) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    Area { x: 0, y: 0, width, height }
}

/// Where the mouse is.
pub fn mouse() -> Option<(i32, i32)> {
    let mut p = POINT::default();
    // SAFETY: plain query.
    unsafe { GetCursorPos(&mut p) }.ok().map(|()| (p.x, p.y))
}

/// Whether the user is in a window of this program; None while Windows is switching.
pub fn in_front() -> Option<bool> {
    let mut pid = 0;
    // SAFETY: plain queries.
    unsafe {
        let front = GetForegroundWindow();
        (!front.is_invalid() && GetWindowThreadProcessId(front, Some(&mut pid)) != 0).then(|| pid == std::process::id())
    }
}

/// Keep our window over all others, or put it behind the one the user is in.
pub fn stay_on_top(window: isize, on: bool) {
    let how = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE;
    // SAFETY: plain calls; windows that are gone make them fail, which changes nothing.
    unsafe {
        let front = GetForegroundWindow();
        let above_all = GetWindowLongPtrW(front, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0;
        let after = if on { HWND_TOPMOST } else { HWND_NOTOPMOST };
        let _ = SetWindowPos(HWND(window as _), Some(after), 0, 0, 0, 0, how);
        if !on && !front.is_invalid() && !above_all {
            let _ = SetWindowPos(HWND(window as _), Some(front), 0, 0, 0, 0, how);
        }
    }
}

/// The colour (red, green, blue) that is a hole, also for the mouse, in windows made by `float`.
const HOLE: [u8; 4] = [1, 2, 3, 0];

/// Make `window` float over `owner`, see-through and never taking the keyboard. It begins invisible.
pub fn float(window: isize, owner: isize) {
    let w = HWND(window as _);
    // SAFETY: plain calls on our own windows.
    unsafe {
        let style = GetWindowLongPtrW(w, GWL_EXSTYLE) | (WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW).0 as isize;
        SetWindowLongPtrW(w, GWL_EXSTYLE, style);
        // Windows 11 would give it a border, round corners and a shadow.
        for (what, value) in [(DWMWA_NCRENDERING_POLICY, 1), (DWMWA_WINDOW_CORNER_PREFERENCE, 1), (DWMWA_BORDER_COLOR, 0xFFFF_FFFEu32)] {
            let _ = DwmSetWindowAttribute(w, what, (&raw const value).cast(), 4);
        }
        let style = GetWindowLongPtrW(w, GWL_STYLE) & !((WS_CAPTION | WS_THICKFRAME).0 as isize);
        SetWindowLongPtrW(w, GWL_STYLE, style | WS_POPUP.0 as isize);
        SetWindowLongPtrW(w, GWLP_HWNDPARENT, owner);
    }
    fade(window, 0);
}

/// How solid a floating window is, 0 to 255. At 0 it is not there at all, also for the mouse.
pub fn fade(window: isize, solid: u8) {
    let w = HWND(window as _);
    // SAFETY: plain calls on our own window.
    unsafe {
        let _ = SetLayeredWindowAttributes(w, COLORREF(u32::from_le_bytes(HOLE)), solid, LWA_ALPHA | LWA_COLORKEY);
        let _ = ShowWindow(w, if solid == 0 { SW_HIDE } else { SW_SHOWNA });
    }
}

/// Notices the moment a mouse button goes down outside an area, also over other programs.
#[derive(Default)]
pub struct ClickOutside {
    was_down: bool,
}

impl ClickOutside {
    /// Call regularly while the window is visible.
    pub fn check(&mut self, a: Area) -> bool {
        // SAFETY: plain state queries.
        let (down, p) = unsafe {
            let down = [VK_LBUTTON, VK_RBUTTON].iter().any(|k| GetAsyncKeyState(k.0.into()) < 0);
            let mut p = POINT::default();
            let known = GetCursorPos(&mut p).is_ok();
            (down && known, p)
        };
        let pressed = down && !self.was_down;
        self.was_down = down;
        pressed && !((a.x..a.x + a.width).contains(&p.x) && (a.y..a.y + a.height).contains(&p.y))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Local {
    pub year: u16,
    /// 1 to 12.
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
}

/// The date and time on the user's clock.
pub fn local(t: SystemTime) -> Local {
    const TO_1601: Duration = Duration::from_secs(11_644_473_600);
    let ticks = (t.duration_since(UNIX_EPOCH).unwrap_or_default() + TO_1601).as_nanos() as u64 / 100;
    let f = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let (mut utc, mut here) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    // SAFETY: plain conversions between structs on the stack.
    let done = unsafe {
        FileTimeToSystemTime(&f, &mut utc).and_then(|()| SystemTimeToTzSpecificLocalTime(None, &utc, &mut here))
    };
    let s = if done.is_ok() { here } else { utc };
    Local { year: s.wYear, month: s.wMonth.clamp(1, 12), day: s.wDay, hour: s.wHour, minute: s.wMinute }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_right_to_the_day() {
        // 2026-12-12 12:00 UTC; no time zone is more than 14 hours away.
        let l = local(UNIX_EPOCH + Duration::from_secs(1_797_076_800));
        assert!(l.year == 2026 && l.month == 12 && (12..=13).contains(&l.day), "{l:?}");
    }

    #[test]
    fn a_work_area_has_a_size() {
        assert!(work_area().is_none_or(|a| a.width > 0 && a.height > 0));
    }
}
