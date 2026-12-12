//! The monitors, the way OBS names them.

use windows::core::PCWSTR;
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::{
    EnumDisplayDevicesW, EnumDisplaySettingsW, DEVMODEW, DISPLAY_DEVICEW, DISPLAY_DEVICE_ATTACHED_TO_DESKTOP,
    DISPLAY_DEVICE_PRIMARY_DEVICE, ENUM_CURRENT_SETTINGS,
};
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, EDD_GET_DEVICE_INTERFACE_NAME};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Monitor {
    /// `\\?\DISPLAY#...`: what OBS stores as `monitor_id`.
    pub id: String,
    /// Where it lies beside the others.
    pub x: i32,
    pub y: i32,
    /// Real pixels, whatever the scaling.
    pub width: u32,
    pub height: u32,
}

impl Monitor {
    /// How far a place is from this monitor; 0 on it. Squared.
    fn away(&self, (x, y): (i32, i32)) -> i64 {
        let gap = |at: i32, from: i32, len: u32| i64::from((from - at).max(at - (from + len as i32 - 1)).max(0));
        let (dx, dy) = (gap(x, self.x, self.width), gap(y, self.y, self.height));
        dx * dx + dy * dy
    }
}

/// The monitor at a place, or the one next to it.
pub fn at(all: &[Monitor], place: (i32, i32)) -> Option<&Monitor> {
    all.iter().min_by_key(|m| m.away(place))
}

/// Where the mouse is. `None` while Windows shows its own screen (locked, asking for permission).
pub fn mouse() -> Option<(i32, i32)> {
    let mut p = POINT::default();
    // SAFETY: `p` outlives the call.
    unsafe { GetCursorPos(&mut p) }.ok().map(|()| (p.x, p.y))
}

pub fn primary() -> Option<Monitor> {
    all().into_iter().next()
}

/// Every monitor in use, the main one first.
pub fn all() -> Vec<Monitor> {
    let size = size_of::<DISPLAY_DEVICEW>() as u32;
    let new = || DISPLAY_DEVICEW { cb: size, ..Default::default() };
    let mut found = vec![];
    // SAFETY: every struct carries its size and outlives the call; names are NUL-terminated by Windows.
    unsafe {
        for i in 0..32 {
            let mut card = new();
            if !EnumDisplayDevicesW(PCWSTR::null(), i, &mut card, 0).as_bool() {
                break;
            }
            if !card.StateFlags.contains(DISPLAY_DEVICE_ATTACHED_TO_DESKTOP) {
                continue;
            }
            let name = PCWSTR(card.DeviceName.as_ptr());
            let mut mode = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
            if !EnumDisplaySettingsW(name, ENUM_CURRENT_SETTINGS, &mut mode).as_bool() {
                continue;
            }
            let mut screen = new();
            let named = EnumDisplayDevicesW(name, 0, &mut screen, EDD_GET_DEVICE_INTERFACE_NAME).as_bool();
            let end = screen.DeviceID.iter().position(|c| *c == 0).unwrap_or(screen.DeviceID.len());
            let id = if named { String::from_utf16_lossy(&screen.DeviceID[..end]) } else { String::new() };
            let place = mode.Anonymous1.Anonymous2.dmPosition;
            let m = Monitor { id, x: place.x, y: place.y, width: mode.dmPelsWidth, height: mode.dmPelsHeight };
            if card.StateFlags.contains(DISPLAY_DEVICE_PRIMARY_DEVICE) { found.insert(0, m) } else { found.push(m) }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_monitors() {
        // none on a server without a screen
        for m in all() {
            assert!(m.width >= 640 && m.height >= 480, "{m:?}");
            assert!(m.id.is_empty() || m.id.starts_with(r"\\?\"), "{m:?}");
        }
        assert!(primary().is_none_or(|m| (m.x, m.y) == (0, 0)), "the main one is the origin");
    }

    #[test]
    fn a_place_belongs_to_the_nearest_monitor() {
        let m = |id: &str, x, y, width, height| Monitor { id: id.into(), x, y, width, height };
        let all = [m("main", 0, 0, 2560, 1440), m("left", -1366, 672, 1366, 768)];
        let id = |x, y| at(&all, (x, y)).unwrap().id.as_str();
        assert_eq!((id(0, 0), id(2559, 1439), id(-1, 700)), ("main", "main", "left"));
        assert_eq!(id(-900, 100), "left", "a corner without a monitor");
        assert!(at(&[], (0, 0)).is_none());
    }
}
