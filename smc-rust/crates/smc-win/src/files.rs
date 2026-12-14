//! Clips as files: copy for pasting into a chat, recycle, show in Explorer, open in a player.

use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::{CF_DIB, CF_HDROP, CF_UNICODETEXT};
use windows::Win32::UI::Shell::{
    DragQueryFileW, SHFileOperationW, ShellExecuteW, HDROP, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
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

/// The text that Ctrl+V would paste.
pub fn paste_text() -> Option<String> {
    // SAFETY: the block belongs to the clipboard and stays until it is closed; nothing is read past its end.
    unsafe {
        OpenClipboard(None).ok()?;
        let text = GetClipboardData(CF_UNICODETEXT.0.into()).ok().and_then(|h| {
            let mem = HGLOBAL(h.0);
            let at = GlobalLock(mem).cast::<u16>();
            if at.is_null() {
                return None;
            }
            let all = std::slice::from_raw_parts(at, GlobalSize(mem) / 2);
            let text = String::from_utf16_lossy(all.split(|c| *c == 0).next().unwrap_or_default());
            let _ = GlobalUnlock(mem);
            Some(text)
        });
        let _ = CloseClipboard();
        text
    }
}

/// The files that Ctrl+V would paste.
pub fn paste_files() -> Vec<PathBuf> {
    // SAFETY: the list belongs to the clipboard and stays until it is closed; every name is asked for with its length.
    unsafe {
        if OpenClipboard(None).is_err() {
            return vec![];
        }
        let names = GetClipboardData(CF_HDROP.0.into()).map(|h| {
            let drop = HDROP(h.0);
            (0..DragQueryFileW(drop, u32::MAX, None)).map(|i| {
                let mut name = vec![0; DragQueryFileW(drop, i, None) as usize + 1];
                let n = DragQueryFileW(drop, i, Some(&mut name)) as usize;
                PathBuf::from(String::from_utf16_lossy(&name[..n]))
            }).collect()
        });
        let _ = CloseClipboard();
        names.unwrap_or_default()
    }
}

/// The picture that Ctrl+V would paste, as a file, and what kind of file it is.
pub fn paste_picture() -> Option<(Vec<u8>, &'static str)> {
    // SAFETY: fixed text with its end; the block belongs to the clipboard and is only read while that is open.
    unsafe {
        let png = RegisterClipboardFormatW(w!("PNG"));
        OpenClipboard(None).ok()?;
        let read = |kind: u32| {
            let mem = HGLOBAL(GetClipboardData(kind).ok()?.0);
            let at = GlobalLock(mem).cast::<u8>();
            if at.is_null() {
                return None;
            }
            let data = std::slice::from_raw_parts(at, GlobalSize(mem)).to_vec();
            let _ = GlobalUnlock(mem);
            Some(data)
        };
        let found = read(png).filter(|d| d.starts_with(b"\x89PNG")).map(|d| (d, "png"));
        let found = found.or_else(|| Some((with_head(&read(CF_DIB.0.into())?)?, "bmp")));
        let _ = CloseClipboard();
        found
    }
}

/// The clipboard keeps a .bmp without the beginning of the file, which says where the points are.
fn with_head(dib: &[u8]) -> Option<Vec<u8>> {
    let four = |i: usize| Some(u32::from_le_bytes(dib.get(i..i + 4)?.try_into().ok()?));
    let (head, bits, packed, used) = (four(0)?, four(12)? >> 16, four(16)?, four(32)?);
    let colors = if used > 0 { used } else if bits <= 8 { 1 << bits } else { 0 };
    let masks = if head == 40 && packed == 3 { 12 } else { 0 };
    let at = 14u32.checked_add(head)?.checked_add(masks)?.checked_add(colors.checked_mul(4)?)?;
    let size = u32::try_from(dib.len() + 14).ok().filter(|s| *s > at)?;
    Some([&b"BM"[..], &size.to_le_bytes(), &[0; 4], &at.to_le_bytes(), dib].concat())
}

/// Another number every time something is copied, in any program.
pub fn copied_no() -> u32 {
    // SAFETY: plain call.
    unsafe { GetClipboardSequenceNumber() }
}

/// Programs for passwords mark what they copy, so that nobody keeps it or passes it on.
pub fn copied_is_secret() -> bool {
    let has = |name: PCWSTR| unsafe {
        // SAFETY: a fixed text with its end; both calls only look.
        let kind = RegisterClipboardFormatW(name);
        kind != 0 && IsClipboardFormatAvailable(kind).is_ok()
    };
    has(w!("ExcludeClipboardContentFromMonitorProcessing")) || has(w!("Clipboard Viewer Ignore"))
}

/// Ctrl+V then pastes the picture of this .bmp file.
pub fn copy_picture(bmp: &[u8]) -> crate::Result<()> {
    put(CF_DIB.0.into(), bmp.get(14..).unwrap_or_default()) // the clipboard wants it without the file header
}

fn put(kind: u32, data: &[u8]) -> crate::Result<()> {
    // For trials on a PC somebody is using.
    if cfg!(debug_assertions) && std::env::var_os("SMC_KEEP_CLIPBOARD").is_some() {
        return Ok(());
    }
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
    fn a_copied_picture_is_a_bmp_again() {
        let p = crate::capture::Picture { width: 2, height: 1, data: vec![1, 2, 3, 255, 4, 5, 6, 255] };
        let bmp = p.bmp();
        assert_eq!(with_head(&bmp[14..]).unwrap()[10..14], bmp[10..14]);
        assert_eq!(with_head(&bmp[14..]).unwrap()[14..], bmp[14..]);
        assert_eq!(with_head(&bmp[14..30]), None);
    }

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
