//! What this PC can do: graphics card, memory, free disk space.

use std::path::Path;
use std::time::Duration;

use windows::core::HSTRING;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE};
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::SystemInformation::{GetTickCount, GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};

const NVIDIA: u32 = 0x10DE;
const GB: f64 = 1024.0 * 1024.0 * 1024.0;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PcInfo {
    /// Empty when no real graphics card was found.
    pub gpu: String,
    pub vram_gb: f32,
    /// An NVIDIA card; very old or cut-down ones may still lack the encoder.
    pub nvidia: bool,
    pub ram_gb: f32,
}

impl PcInfo {
    pub fn detect() -> PcInfo {
        let mut pc = best_gpu().unwrap_or_default();
        let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        // SAFETY: the struct is ours and carries its own size.
        if unsafe { GlobalMemoryStatusEx(&mut m) }.is_ok() {
            pc.ram_gb = (m.ullTotalPhys as f64 / GB) as f32;
        }
        pc
    }

    pub fn recommended_preset(&self) -> &'static str {
        // Windows reports a little less than what is installed: 7.9 GB for 8 GB
        smc_core::config::recommend(self.nvidia, self.vram_gb.round(), self.ram_gb.round())
    }
}

/// NVIDIA first (it does the encoding), then the card with the most memory of its own.
fn best_gpu() -> Option<PcInfo> {
    // SAFETY: plain COM calls; every object is released by its wrapper.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        (0..)
            .map_while(|i| factory.EnumAdapters1(i).ok())
            .filter_map(|a| a.GetDesc1().ok())
            .filter(|d| d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0)
            .max_by_key(|d| (d.VendorId == NVIDIA, d.DedicatedVideoMemory))
            .map(|d| PcInfo {
                gpu: String::from_utf16_lossy(&d.Description).trim_end_matches('\0').trim().to_string(),
                vram_gb: (d.DedicatedVideoMemory as f64 / GB) as f32,
                nvidia: d.VendorId == NVIDIA,
                ram_gb: 0.0,
            })
    }
}

/// "11 24H2 (26100)"
pub fn windows() -> String {
    let key = windows_registry::LOCAL_MACHINE.open(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
    let get = |name: &str| key.as_ref().ok().and_then(|k| k.get_string(name).ok()).unwrap_or_default();
    let build = get("CurrentBuildNumber");
    // Windows 11 still calls itself 10 there.
    let name = if build.parse::<u32>().is_ok_and(|b| b >= 22000) { "11" } else { "10" };
    format!("{name} {} ({build})", get("DisplayVersion"))
}

/// How long nobody touched the mouse or the keyboard.
pub fn idle() -> Duration {
    let mut l = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // SAFETY: the struct is ours and carries its own size.
    let millis = unsafe { if GetLastInputInfo(&mut l).as_bool() { GetTickCount().wrapping_sub(l.dwTime) } else { 0 } };
    Duration::from_millis(millis.into())
}

/// Free space for this user on the drive holding `path` (the folder need not exist yet).
pub fn free_gb(path: &Path) -> Option<f64> {
    let dir = path.ancestors().find(|p| p.is_dir())?;
    let mut free = 0u64;
    // SAFETY: the string and the number outlive the call.
    unsafe { GetDiskFreeSpaceExW(&HSTRING::from(dir), Some(&mut free), None, None) }.ok()?;
    Some(free as f64 / GB)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_pc_has_memory_and_disk() {
        let pc = PcInfo::detect();
        assert!(pc.ram_gb > 1.0, "{pc:?}");
        assert!(windows().starts_with('1') && !windows().ends_with("()"), "{}", windows());
        let tmp = std::env::temp_dir();
        assert!(free_gb(&tmp).is_some_and(|g| g > 0.0));
        assert!(free_gb(&tmp.join("not/there/yet")).is_some());
        assert!(free_gb(Path::new("")).is_none());
    }
}
