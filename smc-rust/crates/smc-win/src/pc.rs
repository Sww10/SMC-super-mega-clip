//! What this PC can do: graphics card, memory, free disk space.

use std::path::{Path, PathBuf};
use std::time::Duration;

use windows::core::HSTRING;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE};
use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives};
use windows::Win32::System::Diagnostics::Debug::{SetErrorMode, SEM_FAILCRITICALERRORS};
use windows::Win32::System::SystemInformation::{GetTickCount, GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};

const NVIDIA: u32 = 0x10DE;
const AMD: u32 = 0x1002;
const INTEL: u32 = 0x8086;
const GB: f64 = 1024.0 * 1024.0 * 1024.0;

/// Who made the graphics card. Each brings an encoder of its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Card {
    Nvidia,
    Amd,
    Intel,
    /// None, or one that can not encode.
    #[default]
    Other,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PcInfo {
    /// Empty when no real graphics card was found.
    pub gpu: String,
    pub vram_gb: f32,
    /// An NVIDIA card; very old or cut-down ones may still lack the encoder.
    pub nvidia: bool,
    pub card: Card,
    /// "Intel Core i7-12700K, 20 threads"
    pub cpu: String,
    pub ram_gb: f32,
}

impl PcInfo {
    pub fn detect() -> PcInfo {
        let mut pc = best_gpu().unwrap_or_default();
        pc.cpu = processor();
        let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        // SAFETY: the struct is ours and carries its own size.
        if unsafe { GlobalMemoryStatusEx(&mut m) }.is_ok() {
            pc.ram_gb = (m.ullTotalPhys as f64 / GB) as f32;
        }
        pc
    }

    pub fn recommended_preset(&self) -> &'static str {
        // Windows reports a little less than what is installed: 7.9 GB for 8 GB
        smc_core::config::recommend(self.card != Card::Other, self.vram_gb.round(), self.ram_gb.round())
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
                card: match d.VendorId {
                    NVIDIA => Card::Nvidia,
                    AMD => Card::Amd,
                    INTEL => Card::Intel,
                    _ => Card::Other,
                },
                ..PcInfo::default()
            })
    }
}

/// Name and threads, without the signs that only fill the line.
fn processor() -> String {
    let key = windows_registry::LOCAL_MACHINE.open(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0");
    let name = key.and_then(|k| k.get_string("ProcessorNameString")).unwrap_or_default();
    let name = name.replace("(R)", "").replace("(TM)", "").replace(" CPU", "");
    let name = name.split(" @ ").next().unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ");
    let threads = std::thread::available_parallelism().map_or(0, |n| n.get());
    if name.is_empty() { String::new() } else { format!("{name}, {threads} threads") }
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

#[derive(Clone, Debug, PartialEq)]
pub struct Drive {
    /// `D:\`
    pub root: PathBuf,
    pub free_gb: f64,
    pub total_gb: f64,
}

/// Every disk of this PC, also USB ones. Network drives and discs are left out: asking them can take minutes.
pub fn drives() -> Vec<Drive> {
    const REMOVABLE: u32 = 2;
    const FIXED: u32 = 3;
    // SAFETY: plain calls; strings and numbers outlive them. The mode keeps Windows from asking for a
    // card when a card reader is empty.
    let there = unsafe {
        SetErrorMode(SEM_FAILCRITICALERRORS);
        GetLogicalDrives()
    };
    let roots = (0..26u8).filter(|i| there & (1 << i) != 0).map(|i| format!("{}:\\", (b'A' + i) as char));
    roots
        .filter_map(|root| {
            let name = HSTRING::from(&root);
            let (mut free, mut total) = (0u64, 0u64);
            // SAFETY: as above.
            unsafe {
                if !matches!(GetDriveTypeW(&name), FIXED | REMOVABLE) {
                    return None;
                }
                GetDiskFreeSpaceExW(&name, Some(&mut free), Some(&mut total), None).ok()?;
            }
            Some(Drive { root: root.into(), free_gb: free as f64 / GB, total_gb: total as f64 / GB })
        })
        .collect()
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
        let all = drives();
        assert!(all.iter().any(|d| tmp.starts_with(&d.root)), "{all:?}");
        assert!(all.iter().all(|d| d.total_gb >= d.free_gb && d.root.is_absolute()), "{all:?}");
        assert!(free_gb(&tmp).is_some_and(|g| g > 0.0));
        assert!(free_gb(&tmp.join("not/there/yet")).is_some());
        assert!(free_gb(Path::new("")).is_none());
    }
}
