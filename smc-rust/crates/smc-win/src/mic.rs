//! Real microphones from WASAPI (active capture endpoints only).

use smc_audio::mic::{MicInfo, MicSource};
use windows::core::PWSTR;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::{
    eCapture, eConsole, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ,
};

/// COM for the current thread, undone on drop.
struct Com {
    ours: bool,
}

impl Com {
    fn init() -> Com {
        // SAFETY: balanced by CoUninitialize in Drop, on the same thread (`Com` stays on the stack).
        // It fails if the thread already uses COM in another mode; then COM is usable as it is.
        Com { ours: unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok() }
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.ours {
            // SAFETY: pairs with the successful CoInitializeEx above.
            unsafe { CoUninitialize() };
        }
    }
}

/// Copy a COM-allocated string and free it.
///
/// # Safety
/// `p` must be null or a NUL-terminated string from the COM allocator, not used afterwards.
unsafe fn take(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    let s = String::from_utf16_lossy(p.as_wide());
    CoTaskMemFree(Some(p.0 as *const _));
    s
}

fn enumerator() -> crate::Result<IMMDeviceEnumerator> {
    // SAFETY: COM is initialised by every caller.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

fn friendly_name(dev: &IMMDevice) -> crate::Result<String> {
    // SAFETY: the returned text is copied and freed by `take`.
    unsafe {
        let mut v = dev.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?;
        let text = PropVariantToStringAlloc(&v).map(|p| take(p));
        let _ = PropVariantClear(&mut v);
        text
    }
}

/// The microphones Windows reports right now. Never cached: devices come and go.
#[derive(Clone, Copy, Debug, Default)]
pub struct WasapiMics;

impl WasapiMics {
    /// Like `MicSource::list`, but tells "no microphone" and "Windows Audio failed" apart.
    pub fn try_list(&self) -> crate::Result<Vec<MicInfo>> {
        let _com = Com::init();
        let mut out = vec![];
        // SAFETY: COM calls on live interfaces; every returned string goes through `take`.
        unsafe {
            let all = enumerator()?.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
            for i in 0..all.GetCount()? {
                // A device unplugged in the middle of this is skipped, not an error.
                let Ok(dev) = all.Item(i) else { continue };
                let Ok(id) = dev.GetId() else { continue };
                let id = take(id);
                let name = friendly_name(&dev).unwrap_or_default();
                let name = if name.is_empty() { format!("Microphone {}", i + 1) } else { name };
                out.push(MicInfo { id, name });
            }
        }
        Ok(out)
    }

    /// The endpoint id behind "System default", if there is any microphone.
    pub fn default_id(&self) -> Option<String> {
        let _com = Com::init();
        // SAFETY: as above.
        unsafe { Some(take(enumerator().ok()?.GetDefaultAudioEndpoint(eCapture, eConsole).ok()?.GetId().ok()?)) }
    }
}

impl MicSource for WasapiMics {
    fn list(&self) -> Vec<MicInfo> {
        self.try_list().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_real_capture_devices() {
        // A machine without a microphone is fine; wrong data is not.
        let mics = WasapiMics.try_list().expect("Windows Audio service");
        for m in &mics {
            assert!(m.id.starts_with("{0.0.1."), "not a capture endpoint id: {}", m.id);
            assert!(!m.name.trim().is_empty());
        }
        let mut ids: Vec<_> = mics.iter().map(|m| &m.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), mics.len(), "ids must be unique");
        if let Some(d) = WasapiMics.default_id() {
            assert!(mics.iter().any(|m| m.id == d), "the default device must be in the list");
        }
    }

    #[test]
    fn works_on_a_thread_that_already_uses_com_differently() {
        use windows::Win32::System::Com::COINIT_APARTMENTTHREADED;
        std::thread::spawn(|| {
            // SAFETY: balanced below.
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.unwrap();
            assert!(WasapiMics.try_list().is_ok());
            assert!(WasapiMics.try_list().is_ok(), "COM must still be alive after the first call");
            // SAFETY: pairs with the call above.
            unsafe { CoUninitialize() };
        })
        .join()
        .unwrap();
    }
}
