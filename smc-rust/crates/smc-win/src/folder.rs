//! The normal Windows dialog to choose a folder or files.

use std::path::{Path, PathBuf};

use windows::core::{GUID, HSTRING};
use windows::Win32::Foundation::ERROR_CANCELLED;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Pictures, FOLDERID_Screenshots, FOLDERID_Videos, FileOpenDialog,
    IFileOpenDialog, IShellItem, SHCreateItemFromParsingName, SHGetKnownFolderPath, KF_FLAG_DEFAULT,
    FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

/// Opens the dialog on its own thread, in front of the window the user is in. `done` gets the
/// folder, or `None` if it was cancelled, and runs on that thread.
pub fn pick(start: &Path, done: impl FnOnce(crate::Result<Option<PathBuf>>) + Send + 'static) -> std::io::Result<()> {
    let start = start.to_path_buf();
    // SAFETY: plain call. A window handle is just a number, so it may cross threads as one.
    let owner = unsafe { GetForegroundWindow() }.0 as isize;
    let ask = move || match show(&start, owner, true) {
        Ok(mut dir) => Ok(dir.pop()),
        Err(e) if e.code() == ERROR_CANCELLED.to_hresult() => Ok(None),
        Err(e) => Err(e),
    };
    std::thread::Builder::new().name("folder dialog".into()).spawn(move || done(ask()))?;
    Ok(())
}

/// The same for files, as many as the user likes. Nothing chosen: an empty list.
pub fn pick_files(done: impl FnOnce(Vec<PathBuf>) + Send + 'static) -> std::io::Result<()> {
    // SAFETY: as above.
    let owner = unsafe { GetForegroundWindow() }.0 as isize;
    let ask = move || done(show(Path::new(""), owner, false).unwrap_or_default());
    std::thread::Builder::new().name("file dialog".into()).spawn(ask)?;
    Ok(())
}

pub fn downloads() -> Option<PathBuf> {
    known(&FOLDERID_Downloads)
}

/// Where Windows keeps the user's videos; they may have moved them to another drive.
pub fn videos() -> Option<PathBuf> {
    known(&FOLDERID_Videos)
}

/// The folders people keep clips in.
pub fn usual() -> Vec<PathBuf> {
    let all = [&FOLDERID_Videos, &FOLDERID_Desktop, &FOLDERID_Downloads, &FOLDERID_Documents, &FOLDERID_Pictures];
    all.into_iter().filter_map(known).collect()
}

/// Where pictures of any kind end up: what was downloaded, the gallery of Windows with its screenshots, the desktop,
/// and what the Game Bar takes. Not the documents: games keep their own pictures there.
pub fn pictures() -> Vec<PathBuf> {
    let all = [&FOLDERID_Pictures, &FOLDERID_Screenshots, &FOLDERID_Downloads, &FOLDERID_Desktop];
    all.into_iter().filter_map(known).chain(videos().map(|v| v.join("Captures"))).filter(|p| p.is_dir()).collect()
}

fn known(id: &GUID) -> Option<PathBuf> {
    // SAFETY: the text is copied before it is freed.
    unsafe {
        let name = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let path = PathBuf::from(name.to_hstring().to_os_string());
        CoTaskMemFree(Some(name.0 as *const _));
        Some(path)
    }
}

fn show(start: &Path, owner: isize, folder: bool) -> crate::Result<Vec<PathBuf>> {
    struct Com;
    impl Drop for Com {
        fn drop(&mut self) {
            // SAFETY: pairs with the successful CoInitializeEx below, on the same thread.
            unsafe { CoUninitialize() }
        }
    }
    // SAFETY: COM is started on this fresh thread and outlives every object (they drop first);
    // the returned path is copied before it is freed.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let _com = Com;
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let kind = if folder { FOS_PICKFOLDERS } else { FOS_ALLOWMULTISELECT | FOS_FILEMUSTEXIST };
        dialog.SetOptions(dialog.GetOptions()? | kind | FOS_FORCEFILESYSTEM)?;
        if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(start), None) {
            let _ = dialog.SetFolder(&item);
        }
        dialog.Show(Some(windows::Win32::Foundation::HWND(owner as *mut _)))?;
        let all = dialog.GetResults()?;
        (0..all.GetCount()?)
            .map(|i| {
                let name = all.GetItemAt(i)?.GetDisplayName(SIGDN_FILESYSPATH)?;
                let path = PathBuf::from(name.to_hstring().to_os_string());
                CoTaskMemFree(Some(name.0 as *const _));
                Ok(path)
            })
            .collect()
    }
}
