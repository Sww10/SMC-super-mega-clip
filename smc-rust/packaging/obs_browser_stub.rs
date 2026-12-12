//! An empty stand-in for OBS's web browser module.
//!
//! OBS 33 does not start without a module called obs-browser, but the real one brings 300 MB of
//! Chromium that SMC never uses. This one loads and offers nothing. release.py builds it.

use std::ffi::c_void;

/// Made for OBS 30 or newer: major, minor, patch.
const VERSION: u32 = 30 << 24;

#[no_mangle]
pub extern "C" fn obs_module_set_pointer(_module: *mut c_void) {}

#[no_mangle]
pub extern "C" fn obs_module_ver() -> u32 {
    VERSION
}

#[no_mangle]
pub extern "C" fn obs_module_load() -> bool {
    true
}
