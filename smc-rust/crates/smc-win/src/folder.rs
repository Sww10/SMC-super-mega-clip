//! The normal Windows dialogs to choose a folder or files.

use std::path::{Path, PathBuf};

use windows::core::{w, HSTRING};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::{
    FileOpenDialog, IFileOpenDialog, IShellItem, SHCreateItemFromParsingName, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST,
    FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

/// Opens the dialog on its own thread, in front of the window the user is in. `done` gets the
/// folder, or `None` if it was cancelled, and runs on that thread.
pub fn pick(start: &Path, done: impl FnOnce(Option<PathBuf>) + Send + 'static) -> std::io::Result<()> {
    let start = start.to_path_buf();
    // SAFETY: plain call. A window handle is just a number, so it may cross threads as one.
    let owner = unsafe { GetForegroundWindow() }.0 as isize;
    let ask = move || show(&start, owner, false).ok().and_then(|mut v| v.pop());
    std::thread::Builder::new().name("folder dialog".into()).spawn(move || done(ask()))?;
    Ok(())
}

/// The same for any number of video files; none if it was cancelled.
pub fn pick_videos(start: &Path, done: impl FnOnce(Vec<PathBuf>) + Send + 'static) -> std::io::Result<()> {
    let start = start.to_path_buf();
    // SAFETY: as above.
    let owner = unsafe { GetForegroundWindow() }.0 as isize;
    let ask = move || show(&start, owner, true).unwrap_or_default();
    std::thread::Builder::new().name("file dialog".into()).spawn(move || done(ask()))?;
    Ok(())
}

fn show(start: &Path, owner: isize, videos: bool) -> crate::Result<Vec<PathBuf>> {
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
        let kind = if videos { FOS_ALLOWMULTISELECT | FOS_FILEMUSTEXIST } else { FOS_PICKFOLDERS };
        dialog.SetOptions(dialog.GetOptions()? | kind | FOS_FORCEFILESYSTEM)?;
        if videos {
            dialog.SetFileTypes(&[COMDLG_FILTERSPEC {
                pszName: w!("Videos"),
                pszSpec: w!("*.mp4;*.mkv;*.mov;*.avi;*.flv;*.ts;*.webm"),
            }])?;
        }
        if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(start), None) {
            let _ = dialog.SetFolder(&item);
        }
        dialog.Show(Some(windows::Win32::Foundation::HWND(owner as *mut _)))?;
        let picked = dialog.GetResults()?;
        let mut paths = vec![];
        for i in 0..picked.GetCount()? {
            let name = picked.GetItemAt(i)?.GetDisplayName(SIGDN_FILESYSPATH)?;
            paths.push(PathBuf::from(name.to_hstring().to_os_string()));
            CoTaskMemFree(Some(name.0 as *const _));
        }
        Ok(paths)
    }
}
