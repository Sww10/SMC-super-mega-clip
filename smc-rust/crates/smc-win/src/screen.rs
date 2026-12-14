//! Where the window sits, whether the user clicked next to it, and local dates.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CLOAK, DWMWA_NCRENDERING_POLICY, DWMWA_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::Foundation::{COLORREF, FILETIME, HWND, LPARAM, LRESULT, POINT, RECT, SYSTEMTIME, WPARAM};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, SetForegroundWindow, GetSystemMetrics, GetWindowLongPtrW, GetWindowThreadProcessId, SetLayeredWindowAttributes,
    SetWindowLongPtrW, SetWindowPos, ShowWindow,
    SystemParametersInfoW, GWLP_HWNDPARENT, GWL_EXSTYLE, GWL_STYLE, WS_CAPTION, WS_POPUP, WS_THICKFRAME, HWND_NOTOPMOST, HWND_TOPMOST, SM_CXSCREEN, SM_CYSCREEN, SPI_GETCLIENTAREAANIMATION, SPI_GETWORKAREA,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, WS_EX_TOPMOST,
    STYLESTRUCT, SWP_FRAMECHANGED, SWP_NOZORDER, WM_NCACTIVATE, WM_NCPAINT, WM_STYLECHANGING, WS_SYSMENU, LWA_ALPHA, LWA_COLORKEY, SW_HIDE, SW_SHOWNA, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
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

/// The window the user is in, to give it back later with `to_front`.
pub fn front() -> isize {
    // SAFETY: plain query.
    unsafe { GetForegroundWindow() }.0 as isize
}

pub fn to_front(window: isize) {
    // SAFETY: plain call; it does nothing if the window is gone.
    let _ = unsafe { SetForegroundWindow(HWND(window as _)) };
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

/// How much of our window can be seen, 0 to 1.
pub fn fade_to(window: isize, part: f32) {
    let w = HWND(window as _);
    // SAFETY: plain calls; windows that are gone make them fail, which changes nothing.
    unsafe {
        let style = GetWindowLongPtrW(w, GWL_EXSTYLE);
        if style as u32 & WS_EX_LAYERED.0 == 0 {
            if part >= 1.0 {
                return;
            }
            SetWindowLongPtrW(w, GWL_EXSTYLE, style | WS_EX_LAYERED.0 as isize);
        }
        let _ = SetLayeredWindowAttributes(w, COLORREF(0), (part.clamp(0.0, 1.0) * 255.0) as u8, LWA_ALPHA);
    }
}

/// Windows treats the window as shown, but nobody sees it. For the moment in which it is made ready.
pub fn cloak(window: isize, on: bool) {
    let on = i32::from(on);
    // SAFETY: the value is a BOOL that lives as long as the call.
    let _ = unsafe { DwmSetWindowAttribute(HWND(window as _), DWMWA_CLOAK, (&raw const on).cast(), 4) };
}

/// Some people switch moving things off in Windows.
pub fn likes_motion() -> bool {
    let mut on = 1i32;
    // SAFETY: the call writes one BOOL.
    let _ = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some((&raw mut on).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)) };
    on != 0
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

/// The window library gives every window a title bar and only covers it, also again later. Without the frame of Windows 11
/// (see `float`) the old one was then painted over the picture on some PCs: a white bar with a name and a cross.
unsafe extern "system" fn bare(w: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _: usize, _: usize) -> LRESULT {
    /// Two messages without a name: paint the title bar, paint the frame.
    const WM_NCUAHDRAWCAPTION: u32 = 0xAE;
    const WM_NCUAHDRAWFRAME: u32 = 0xAF;
    match msg {
        WM_STYLECHANGING if wp.0 as i32 == GWL_STYLE.0 => {
            // SAFETY: with this message `lp` points to the two styles, and the new one may be changed.
            let s = &mut *(lp.0 as *mut STYLESTRUCT);
            s.styleNew = s.styleNew & !(WS_CAPTION | WS_THICKFRAME | WS_SYSMENU).0 | WS_POPUP.0;
            LRESULT(0)
        }
        WM_NCPAINT | WM_NCUAHDRAWCAPTION | WM_NCUAHDRAWFRAME => LRESULT(0),
        WM_NCACTIVATE => LRESULT(1),
        _ => DefSubclassProc(w, msg, wp, lp),
    }
}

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
        let _ = SetWindowSubclass(w, Some(bare), 1, 0);
        SetWindowLongPtrW(w, GWL_STYLE, GetWindowLongPtrW(w, GWL_STYLE)); // `bare` takes the frame away
        let _ = SetWindowPos(w, None, 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED);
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
    pub second: u16,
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
    Local { year: s.wYear, month: s.wMonth.clamp(1, 12), day: s.wDay, hour: s.wHour, minute: s.wMinute, second: s.wSecond }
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
