//! Which programs are on screen, to find out what is being played.

use std::collections::HashMap;

use windows::core::{Interface, BOOL, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT, WAIT_TIMEOUT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetDC, GetDIBits, ReleaseDC, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, ClientToScreen, GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::Media::Audio::{
    eRender, AudioSessionStateExpired, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator,
    MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetClientRect, GetForegroundWindow, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId,
    DestroyIcon, GetIconInfo, PrivateExtractIconsW, HICON, ICONINFO, GetWindowLongPtrW, IsIconic, IsWindowVisible, GWL_EXSTYLE, WS_EX_TRANSPARENT,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppWindow {
    /// File name only: "game.exe".
    pub exe: String,
    /// The whole of it.
    pub path: String,
    pub pid: u32,
    pub title: String,
    pub class: String,
    /// Covers its whole monitor.
    pub fullscreen: bool,
    /// Its middle, to know on which monitor it is.
    pub place: (i32, i32),
    /// What is inside its frame: left, top, width and height.
    pub inside: [i32; 4],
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
        let path = exe_path(pid)?;
        Some(AppWindow {
            exe: path.rsplit('\\').next()?.into(),
            path,
            pid,
            title: text(&title, t),
            class: text(&class, c),
            fullscreen: fills_monitor(hwnd),
            inside: inside(hwnd),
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
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4);
        if IsWindowVisible(hwnd).as_bool()
            && !IsIconic(hwnd).as_bool()
            && cloaked == 0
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

/// Where the windows on screen are, front to back, as they look (without their shadow): left, top, width, height.
pub fn places() -> Vec<[i32; 4]> {
    unsafe extern "system" fn each(hwnd: HWND, lp: LPARAM) -> BOOL {
        // SAFETY: `lp` is the list below, alive and unshared during EnumWindows.
        let list = &mut *(lp.0 as *mut Vec<[i32; 4]>);
        let (mut r, mut cloaked) = (RECT::default(), 0u32);
        // Store apps that are not open count as visible, but are "cloaked".
        let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4);
        let through = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT.0 != 0;
        if IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() && cloaked == 0 && !through {
            if DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, (&raw mut r).cast(), size_of::<RECT>() as u32).is_err() {
                r = rect(hwnd);
            }
            list.push([r.left, r.top, r.right - r.left, r.bottom - r.top]);
        }
        true.into()
    }
    let mut found: Vec<[i32; 4]> = vec![];
    // SAFETY: the callback only uses the list during the call.
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&mut found as *mut _ as isize)) };
    found.retain(|[_, _, w, h]| *w > 40 && *h > 40);
    found
}

/// Has this program a window that the user could go to, on screen or minimized?
pub fn has_window(pid: u32) -> bool {
    struct Search {
        pid: u32,
        found: bool,
    }
    unsafe extern "system" fn each(hwnd: HWND, lp: LPARAM) -> BOOL {
        // SAFETY: `lp` is the search below, alive and unshared during EnumWindows.
        let s = &mut *(lp.0 as *mut Search);
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        // Invisible helpers and little bars do not count. A minimized window is small, too.
        let r = rect(hwnd);
        let big = IsIconic(hwnd).as_bool() || (r.right - r.left >= 200 && r.bottom - r.top >= 150);
        s.found |= pid == s.pid && IsWindowVisible(hwnd).as_bool() && big;
        (!s.found).into()
    }
    let mut s = Search { pid, found: false };
    // SAFETY: the callback only uses the search during the call; stopping early counts as a failure and is none.
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&mut s as *mut _ as isize)) };
    s.found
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
    exe_path(pid)?.rsplit('\\').next().map(str::to_string)
}

fn exe_path(pid: u32) -> Option<String> {
    let mut path = [0u16; 1024];
    let mut len = path.len() as u32;
    // SAFETY: `len` is the real size of the buffer; the handle is closed right after its only use.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut len);
        let _ = CloseHandle(h);
        ok.ok()?;
    }
    Some(String::from_utf16_lossy(&path[..len as usize]))
}

fn rect(hwnd: HWND) -> RECT {
    let mut r = RECT::default();
    // SAFETY: `r` outlives the call; on failure it stays empty.
    let _ = unsafe { GetWindowRect(hwnd, &mut r) };
    r
}

fn inside(hwnd: HWND) -> [i32; 4] {
    let (mut r, mut p) = (RECT::default(), POINT::default());
    // SAFETY: both outlive the calls; on failure they stay empty.
    unsafe {
        let _ = GetClientRect(hwnd, &mut r);
        let _ = ClientToScreen(hwnd, &mut p);
    }
    [p.x, p.y, r.right, r.bottom]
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioApp {
    /// Lowercase executable file name, e.g. `"spotify.exe"`.
    pub exe: String,
    /// Clean human-readable display name, e.g. `"Spotify"`.
    pub name: String,
    /// Full executable path for extracting the app icon.
    pub path: String,
}

/// Every running app with an active (non-expired) WASAPI playback session, grouped by lowercase `.exe`.
pub fn active_audio_apps(exclude: &[String]) -> Vec<AudioApp> {
    let mut by_exe: HashMap<String, String> = HashMap::new();
    let me = std::process::id();
    // SAFETY: plain COM/WASAPI enumeration; COM initialized and balanced on this thread if newly initialized.
    unsafe {
        let init = CoInitializeEx(None, COINIT_MULTITHREADED);
        let uninit = init.is_ok();
        let _ = (|| -> windows::core::Result<()> {
            let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let speakers = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
            for d in 0..speakers.GetCount()? {
                let Ok(manager) = speakers.Item(d).and_then(|d| d.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)) else {
                    continue;
                };
                let Ok(list) = manager.GetSessionEnumerator() else { continue };
                for i in 0..list.GetCount()? {
                    let Ok(one) = list.GetSession(i).and_then(|s| s.cast::<IAudioSessionControl2>()) else { continue };
                    if one.GetState().is_ok_and(|s| s == AudioSessionStateExpired) {
                        continue;
                    }
                    let Ok(pid) = one.GetProcessId() else { continue };
                    if pid == 0 || pid == me {
                        continue;
                    }
                    let Some(path) = exe_path(pid) else { continue };
                    let Some(file) = path.rsplit('\\').next() else { continue };
                    let exe = file.to_lowercase();
                    if exe.is_empty() || exe == "smc.exe" || exclude.iter().any(|e| e.eq_ignore_ascii_case(&exe)) {
                        continue;
                    }
                    by_exe.entry(exe).or_insert(path);
                }
            }
            Ok(())
        })();
        if uninit {
            CoUninitialize();
        }
    }
    let mut apps: Vec<AudioApp> = by_exe
        .into_iter()
        .map(|(exe, path)| {
            let name = smc_core::stats::app_name(&exe);
            AudioApp { exe, name, path }
        })
        .collect();
    apps.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.exe.cmp(&b.exe)));
    apps
}

const ICON: i32 = 64;

/// The sign of a program, as a picture with see-through parts: side in points, then red, green, blue and how solid.
pub fn icon(path: &str) -> Option<(u32, Vec<u8>)> {
    let mut name = [0u16; 260];
    let text: Vec<u16> = path.encode_utf16().collect();
    name.get_mut(..text.len()).filter(|_| text.len() < 259)?.copy_from_slice(&text);
    let mut icons = [HICON::default()];
    let mut data = vec![0u8; (ICON * ICON * 4) as usize];
    // SAFETY: the buffers are as big as said and outlive the calls; the icon, its two pictures and the DC are given back.
    unsafe {
        if PrivateExtractIconsW(&name, 0, ICON, ICON, Some(&mut icons), None, 0) == 0 || icons[0].is_invalid() {
            return None;
        }
        let mut parts = ICONINFO::default();
        let read = GetIconInfo(icons[0], &mut parts).is_ok() && {
            let mut how = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: ICON, biHeight: -ICON, biPlanes: 1, biBitCount: 32, ..Default::default()
                },
                ..Default::default()
            };
            let dc = GetDC(None);
            let lines = GetDIBits(dc, parts.hbmColor, 0, ICON as u32, Some(data.as_mut_ptr().cast()), &mut how, DIB_RGB_COLORS);
            ReleaseDC(None, dc);
            let _ = DeleteObject(parts.hbmColor.into());
            let _ = DeleteObject(parts.hbmMask.into());
            lines == ICON
        };
        let _ = DestroyIcon(icons[0]);
        if !read {
            return None;
        }
    }
    data.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
    // Very old ones have no see-through parts of their own.
    data.chunks_exact(4).any(|p| p[3] > 0).then_some((ICON as u32, data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_have_a_sign() {
        let (side, data) = icon(r"C:\Windows\explorer.exe").unwrap();
        assert_eq!(data.len() as u32, side * side * 4);
        assert!(icon(r"C:\nothing.exe").is_none());
    }

    #[test]
    fn knows_its_own_process() {
        let me = std::process::id();
        assert!(exe_name(me).unwrap().starts_with("smc_win"));
        assert!(is_running(me));
        assert!(!is_running(0xFFFF_FFF0));
        assert!(!has_window(0xFFFF_FFF0));
        for w in visible() {
            assert!(has_window(w.pid) && !w.exe.is_empty() && !w.exe.contains('\\'), "{w:?}");
        }
    }
}
