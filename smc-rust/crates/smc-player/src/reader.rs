//! Small helpers around the Windows file reader (Media Foundation).

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows::core::{Result, GUID, PCWSTR};
use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFSample, IMFSourceReader, MFCreateSourceReaderFromURL, MFShutdown, MFStartup, MFSTARTUP_FULL,
    MF_PD_DURATION, MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READER_MEDIASOURCE, MF_VERSION,
};
use windows::Win32::System::Com::StructuredStorage::{PropVariantToInt64, PROPVARIANT};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

/// One second in the unit of Media Foundation.
pub const TICKS: f64 = 10_000_000.0;

/// COM and Media Foundation for one thread. Make it first, so it goes last.
pub struct Session(());

impl Session {
    pub fn start() -> Result<Session> {
        // SAFETY: balanced in `drop`.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            MFStartup(MF_VERSION, MFSTARTUP_FULL).inspect_err(|_| CoUninitialize())?;
        }
        Ok(Session(()))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: see `start`.
        unsafe {
            let _ = MFShutdown();
            CoUninitialize();
        }
    }
}

pub fn open(file: &Path, attributes: Option<&IMFAttributes>) -> Result<IMFSourceReader> {
    let name: Vec<u16> = file.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: the name outlives the call.
    unsafe { MFCreateSourceReaderFromURL(PCWSTR(name.as_ptr()), attributes) }
}

pub fn duration(r: &IMFSourceReader) -> f64 {
    // SAFETY: plain query.
    unsafe {
        r.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
            .and_then(|v| PropVariantToInt64(&v))
            .map_or(0.0, |t| t as f64 / TICKS)
    }
}

/// Go to the last key frame before `to`.
pub fn jump(r: &IMFSourceReader, to: f64) -> Result<()> {
    // SAFETY: an all-zero GUID means "time in 100 ns"; the value outlives the call.
    unsafe { r.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from((to.max(0.0) * TICKS) as i64)) }
}

/// The next piece of a stream and its time; None at the end.
pub fn read(r: &IMFSourceReader, stream: u32) -> Result<Option<(IMFSample, f64)>> {
    loop {
        let (mut flags, mut time, mut sample) = (0, 0, None);
        // SAFETY: all targets live on the stack for the whole call.
        unsafe { r.ReadSample(stream, 0, None, Some(&mut flags), Some(&mut time), Some(&mut sample))? };
        if let Some(s) = sample {
            return Ok(Some((s, time as f64 / TICKS)));
        }
        if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
            return Ok(None);
        }
    }
}
