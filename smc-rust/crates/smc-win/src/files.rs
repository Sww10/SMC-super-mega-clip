//! Clips as files: copy for pasting into a chat, recycle, show in Explorer, open in a player.

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HWND};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::{CF_DIB, CF_HDROP, CF_UNICODETEXT};
use windows::Win32::UI::Shell::{
    SHFileOperationW, ShellExecuteW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
    FOF_WANTNUKEWARNING, FO_DELETE, SHFILEOPSTRUCTW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// Paths the way the old shell calls want them: each ends with NUL, the list with one more.
fn list(paths: &[&Path]) -> Vec<u16> {
    paths.iter().flat_map(|p| p.as_os_str().encode_wide().chain([0])).chain([0]).collect()
}

/// Ctrl+V in Discord, Explorer and so on then pastes the files.
pub fn copy(paths: &[&Path]) -> crate::Result<()> {
    // A DROPFILES header: 20 bytes, the first number is where the names begin, the last one says "wide".
    let mut data = [20u32, 0, 0, 0, 1].map(u32::to_le_bytes).concat();
    data.extend(list(paths).into_iter().flat_map(u16::to_le_bytes));
    put(CF_HDROP.0.into(), &data)
}

/// Ctrl+V then pastes this text.
pub fn copy_text(text: &str) -> crate::Result<()> {
    put(CF_UNICODETEXT.0.into(), &crate::wide(text).into_iter().flat_map(u16::to_le_bytes).collect::<Vec<_>>())
}

/// Ctrl+V then pastes the picture of this .bmp file.
pub fn copy_picture(bmp: &[u8]) -> crate::Result<()> {
    put(CF_DIB.0.into(), bmp.get(14..).unwrap_or_default()) // the clipboard wants it without the file header
}

fn put(kind: u32, data: &[u8]) -> crate::Result<()> {
    // SAFETY: the block is as big as the data; the clipboard owns it after SetClipboardData
    // succeeds, and it is freed here otherwise.
    unsafe {
        let mem = GlobalAlloc(GMEM_MOVEABLE, data.len())?;
        std::ptr::copy_nonoverlapping(data.as_ptr(), GlobalLock(mem).cast::<u8>(), data.len());
        let _ = GlobalUnlock(mem);
        // Another program may be using the clipboard for a moment.
        let mut opened = OpenClipboard(None);
        for _ in 0..10 {
            if opened.is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
            opened = OpenClipboard(None);
        }
        let done = opened.and_then(|()| {
            let r = EmptyClipboard().and_then(|()| SetClipboardData(kind, Some(HANDLE(mem.0))));
            let _ = CloseClipboard();
            r
        });
        if let Err(e) = done {
            let _ = GlobalFree(Some(mem));
            return Err(e);
        }
        Ok(())
    }
}

/// To the Recycle Bin. Windows asks first if a file can only be deleted for good.
pub fn recycle(paths: &[&Path]) -> std::io::Result<()> {
    let names = list(paths);
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(names.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI | FOF_WANTNUKEWARNING).0 as u16,
        ..Default::default()
    };
    // SAFETY: `names` is a double-NUL-terminated list that outlives the call.
    let code = unsafe { SHFileOperationW(&mut op) };
    if code != 0 || op.fAnyOperationsAborted.as_bool() || paths.iter().any(|p| p.exists()) {
        return Err(std::io::Error::other("the file is in use or could not be moved to the Recycle Bin"));
    }
    Ok(())
}

/// Open with the program the user has chosen for this kind of file.
pub fn open(path: &Path) -> bool {
    let file = list(&[path]);
    // SAFETY: NUL-terminated strings that outlive the call. Above 32 means success.
    let r = unsafe {
        ShellExecuteW(Some(HWND::default()), w!("open"), PCWSTR(file.as_ptr()), None, None, SW_SHOWNORMAL)
    };
    r.0 as isize > 32
}

pub fn show_in_explorer(path: &Path) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    // Explorer reads its own command line: the quotes belong around the path only.
    std::process::Command::new("explorer").raw_arg(format!("/select,\"{}\"", path.display())).spawn().map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_ends_twice() {
        let l = list(&[Path::new("a"), Path::new("ب")]);
        assert_eq!(l, [97, 0, 0x628, 0, 0]);
    }

    #[test]
    fn recycling_nothing_fails() {
        assert!(recycle(&[Path::new(r"C:\smc-does-not-exist\x.mp4")]).is_err());
    }
}
