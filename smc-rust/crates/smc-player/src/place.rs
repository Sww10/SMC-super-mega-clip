//! The part of the window that shows the picture: a child window that lets the mouse through.

use std::cell::Cell;
use std::sync::Once;

use windows::core::{w, Result};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetStockObject, BLACK_BRUSH, HBRUSH};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, SetWindowPos, ShowWindow, HTTRANSPARENT, HWND_TOP,
    SWP_NOACTIVATE, SW_HIDE, SW_SHOWNA, WM_NCHITTEST, WNDCLASSW, WS_CHILD, WS_CLIPSIBLINGS, WS_EX_NOPARENTNOTIFY,
};

pub struct Place {
    window: HWND,
    now: Cell<(i32, i32, u32, u32)>,
    shown: Cell<bool>,
}

extern "system" fn answer(w: HWND, msg: u32, a: WPARAM, b: LPARAM) -> LRESULT {
    if msg == WM_NCHITTEST {
        return LRESULT(HTTRANSPARENT as isize); // clicks and the wheel go to the window behind
    }
    // SAFETY: the arguments come straight from Windows.
    unsafe { DefWindowProcW(w, msg, a, b) }
}

impl Place {
    pub fn new(parent: isize) -> Result<Place> {
        static CLASS: Once = Once::new();
        // SAFETY: the class and its procedure live as long as the program; the window is destroyed in `drop`.
        unsafe {
            let here = HINSTANCE(GetModuleHandleW(None)?.0);
            CLASS.call_once(|| {
                RegisterClassW(&WNDCLASSW {
                    lpfnWndProc: Some(answer),
                    hInstance: here,
                    hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
                    lpszClassName: w!("SMC picture"),
                    ..Default::default()
                });
            });
            let window = CreateWindowExW(
                WS_EX_NOPARENTNOTIFY, w!("SMC picture"), None, WS_CHILD | WS_CLIPSIBLINGS, 0, 0, 1, 1,
                Some(HWND(parent as _)), None, Some(here), None,
            )?;
            Ok(Place { window, now: Cell::default(), shown: Cell::default() })
        }
    }

    pub fn id(&self) -> isize {
        self.window.0 as isize
    }

    pub fn put(&self, x: i32, y: i32, width: u32, height: u32) {
        if self.now.replace((x, y, width, height)) != (x, y, width, height) {
            // SAFETY: our own window.
            let _ = unsafe {
                SetWindowPos(self.window, Some(HWND_TOP), x, y, width as i32, height as i32, SWP_NOACTIVATE)
            };
        }
    }

    pub fn show(&self, on: bool) {
        if self.shown.replace(on) != on {
            // SAFETY: our own window.
            let _ = unsafe { ShowWindow(self.window, if on { SW_SHOWNA } else { SW_HIDE }) };
        }
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        // SAFETY: our own window, destroyed once, on the thread that made it (`HWND` is not `Send`).
        let _ = unsafe { DestroyWindow(self.window) };
    }
}
