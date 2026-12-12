//! DPI awareness: must be set before the first window exists.

use windows::Win32::UI::HiDpi::{
    AreDpiAwarenessContextsEqual, GetDpiForSystem, GetThreadDpiAwarenessContext, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};

/// Ask for real pixels on every monitor (no blurry stretching). Returns whether it is in effect;
/// it can be `false` if a window was already created or the exe's manifest says otherwise.
pub fn enable() -> bool {
    // SAFETY: plain call with a predefined constant.
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    is_enabled()
}

pub fn is_enabled() -> bool {
    let want = DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2;
    // SAFETY: plain calls.
    unsafe { AreDpiAwarenessContextsEqual(GetThreadDpiAwarenessContext(), want).as_bool() }
}

/// Scale of the main monitor: 1.0 = 100 %, 1.5 = 150 %.
pub fn system_scale() -> f32 {
    // SAFETY: plain call.
    unsafe { GetDpiForSystem() as f32 / 96.0 }
}

#[cfg(test)]
mod tests {
    #[test]
    fn per_monitor_awareness_sticks() {
        assert!(super::enable());
        assert!(super::enable(), "asking twice is harmless");
        assert!((1.0..=5.0).contains(&super::system_scale()));
    }
}
