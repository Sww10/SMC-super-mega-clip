//! HTTPS requests with Windows' own client (WinHTTP): its certificates, its proxy settings.

use std::ffi::c_void;
use std::io::{Read, Write};
use std::path::Path;

use windows::core::{w, PCWSTR};
use windows::Win32::Networking::WinHttp::{
    WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
    WinHttpWriteData, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_FLAG_SECURE,
    WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};

use crate::wide;

const HTTPS: u16 = 443;
const CHUNK: usize = 256 * 1024;
/// Answers are short texts; anything longer is cut off.
const MOST_ANSWER: usize = 1024 * 1024;

#[derive(Debug)]
pub enum HttpError {
    BadAddress,
    /// No connection, or it broke.
    Connection(windows::core::Error),
    /// The file to send could not be read.
    File(std::io::Error),
    /// The caller did not want to go on.
    Stopped,
}

impl From<windows::core::Error> for HttpError {
    fn from(e: windows::core::Error) -> Self {
        HttpError::Connection(e)
    }
}

impl From<std::io::Error> for HttpError {
    fn from(e: std::io::Error) -> Self {
        HttpError::File(e)
    }
}

#[derive(Debug)]
pub struct Answer {
    pub status: u32,
    pub text: String,
}

/// What is sent: some bytes, a file, more bytes.
#[derive(Default)]
pub struct Body<'a> {
    pub before: &'a [u8],
    pub file: Option<&'a Path>,
    pub after: &'a [u8],
}

struct Handle(*mut c_void);

impl Handle {
    fn new(h: *mut c_void) -> windows::core::Result<Handle> {
        if h.is_null() { Err(windows::core::Error::from_win32()) } else { Ok(Handle(h)) }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: an open handle we own.
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

/// "http://127.0.0.1:8799/x" -> 8799, "/x": a server somebody tries on this very PC, where nobody can listen.
fn on_this_pc(url: &str) -> Option<(u16, &str)> {
    let rest = url.strip_prefix("http://127.0.0.1:")?;
    let (port, path) = rest.split_at(rest.find('/')?);
    path.bytes().all(|b| b.is_ascii_graphic()).then_some((port.parse().ok()?, path))
}

/// "https://host/path" -> host, path
fn split(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("https://")?;
    let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let fine = !host.is_empty() && host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    let clean = path.bytes().all(|b| b.is_ascii_graphic());
    (fine && clean).then_some((host, if path.is_empty() { "/" } else { path }))
}

/// Blocks until the answer is there. `progress` gets how many bytes are sent, of how many; it
/// returns false to stop.
pub fn send(
    method: &str, url: &str, headers: &[(&str, &str)], body: Body<'_>, progress: impl FnMut(u64, u64) -> bool,
) -> Result<Answer, HttpError> {
    let mut text = vec![];
    let status = exchange(method, url, headers, body, progress, |_, _, part| {
        text.extend_from_slice(part);
        Ok(text.len() <= MOST_ANSWER)
    })?;
    Ok(Answer { status, text: String::from_utf8_lossy(&text).into_owned() })
}

/// Save what is at `url` as a file. Returns the status; only with 200 there is a file.
/// `progress` gets how many bytes are here, of how many (0: unknown); it returns false to stop.
pub fn download(url: &str, to: &Path, mut progress: impl FnMut(u64, u64) -> bool) -> Result<u32, HttpError> {
    let mut file = None;
    let mut here = 0u64;
    let status = exchange("GET", url, &[], Body::default(), |_, _| true, |status, total, part| {
        if status != 200 {
            return Ok(false);
        }
        if file.is_none() {
            file = Some(std::fs::File::create(to)?);
        }
        file.as_mut().expect("made above").write_all(part)?;
        here += part.len() as u64;
        if progress(here, total) { Ok(true) } else { Err(HttpError::Stopped) }
    });
    if status.is_err() && file.take().is_some() {
        let _ = std::fs::remove_file(to);
    }
    status
}

/// `got` receives the status, the length of the answer (0: unknown) and each part of it, and says
/// whether it wants more.
fn exchange(
    method: &str, url: &str, headers: &[(&str, &str)], body: Body<'_>, mut progress: impl FnMut(u64, u64) -> bool,
    mut got: impl FnMut(u32, u64, &[u8]) -> Result<bool, HttpError>,
) -> Result<u32, HttpError> {
    let (host, port, path, secure) = match on_this_pc(url) {
        Some((port, path)) => ("127.0.0.1", port, path, Default::default()),
        None => split(url).map(|(h, p)| (h, HTTPS, p, WINHTTP_FLAG_SECURE)).ok_or(HttpError::BadAddress)?,
    };
    let mut file = body.file.map(std::fs::File::open).transpose()?;
    let of_file = file.as_ref().map(|f| f.metadata()).transpose()?.map_or(0, |m| m.len());
    let total = body.before.len() as u64 + of_file + body.after.len() as u64;

    let (host, path, method) = (wide(host), wide(path), wide(method));
    // SAFETY: every string is NUL-terminated and outlives its call; handles are closed in reverse
    // order of creation when they go out of scope.
    unsafe {
        let session = Handle::new(WinHttpOpen(
            w!("SMC"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ))?;
        // The last one is long: some services first store a big file, then answer.
        WinHttpSetTimeouts(session.0, 15_000, 15_000, 60_000, 180_000)?;
        let connection = Handle::new(WinHttpConnect(session.0, PCWSTR(host.as_ptr()), port, 0))?;
        let request = Handle::new(WinHttpOpenRequest(
            connection.0,
            PCWSTR(method.as_ptr()),
            PCWSTR(path.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            secure,
        ))?;
        // As a header, because the number in WinHttpSendRequest ends at 4 GB.
        let mut lines = format!("Content-Length: {total}\r\n");
        for (name, value) in headers {
            if value.contains(['\r', '\n']) {
                return Err(HttpError::BadAddress);
            }
            lines += &format!("{name}: {value}\r\n");
        }
        let lines: Vec<u16> = lines.encode_utf16().collect();
        WinHttpAddRequestHeaders(request.0, &lines, WINHTTP_ADDREQ_FLAG_ADD)?;
        WinHttpSendRequest(request.0, None, None, 0, 0, 0)?;

        let mut sent = 0u64;
        let mut write = |data: &[u8]| -> Result<(), HttpError> {
            let mut rest = data;
            while !rest.is_empty() {
                if !progress(sent, total) {
                    return Err(HttpError::Stopped);
                }
                let mut n = 0;
                WinHttpWriteData(request.0, Some(rest.as_ptr().cast()), rest.len() as u32, &mut n)?;
                sent += u64::from(n);
                rest = &rest[n as usize..];
            }
            Ok(())
        };
        write(body.before)?;
        if let Some(f) = &mut file {
            let mut buffer = vec![0u8; CHUNK];
            let mut left = of_file;
            while left > 0 {
                let want = left.min(CHUNK as u64) as usize;
                // Exactly as much as was promised, even if the file changes meanwhile.
                f.read_exact(&mut buffer[..want])?;
                write(&buffer[..want])?;
                left -= want as u64;
            }
        }
        write(body.after)?;
        if !progress(total, total) {
            return Err(HttpError::Stopped);
        }

        WinHttpReceiveResponse(request.0, std::ptr::null_mut())?;
        let number = |what: u32| -> windows::core::Result<u32> {
            let (mut n, mut size) = (0u32, size_of::<u32>() as u32);
            WinHttpQueryHeaders(
                request.0,
                what | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some((&raw mut n).cast()),
                &mut size,
                std::ptr::null_mut(),
            )?;
            Ok(n)
        };
        let status = number(WINHTTP_QUERY_STATUS_CODE)?;
        let length = number(WINHTTP_QUERY_CONTENT_LENGTH).unwrap_or(0).into();
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            let mut n = 0;
            WinHttpReadData(request.0, buffer.as_mut_ptr().cast(), buffer.len() as u32, &mut n)?;
            if n == 0 || !got(status, length, &buffer[..n as usize])? {
                break;
            }
        }
        Ok(status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// cargo test -p smc-win http -- --ignored   (needs a connection)
    #[test]
    #[ignore]
    fn downloads_through_redirects() {
        let to = std::env::temp_dir().join(format!("smc-http-{}", std::process::id()));
        let base = "https://github.com/BtbN/FFmpeg-Builds/releases/latest/download";
        let mut last = (0, 0);
        assert_eq!(download(&format!("{base}/checksums.sha256"), &to, |a, b| { last = (a, b); true }).unwrap(), 200);
        assert_eq!((last.0, last.0), (last.1, to.metadata().unwrap().len()));
        std::fs::remove_file(&to).unwrap();
        assert_eq!(download(&format!("{base}/nothing"), &to, |_, _| true).unwrap(), 404);
        assert!(!to.exists());
        assert!(matches!(download(&format!("{base}/checksums.sha256"), &to, |_, _| false), Err(HttpError::Stopped)));
        assert!(!to.exists());
    }

    #[test]
    fn only_clean_https_addresses() {
        assert_eq!(split("https://a.b-c.io/x?y=1"), Some(("a.b-c.io", "/x?y=1")));
        assert_eq!(split("https://a.io"), Some(("a.io", "/")));
        assert_eq!(on_this_pc("http://127.0.0.1:80/x"), Some((80, "/x")));
        assert!(on_this_pc("http://127.0.0.1:80@a.io/x").is_none() && on_this_pc("http://127.0.0.1.a.io:80/").is_none());
        for bad in ["http://a.io/", "https://", "https://a b/", "https://u:p@a.io/", "https://a.io/a b", "https://a.io/\r\nX"] {
            assert_eq!(split(bad), None, "{bad}");
        }
    }
}
