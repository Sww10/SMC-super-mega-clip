//! Straight into an app on the phone. File managers like ES File Explorer have "WiFi Transfer": while that page is open
//! on the phone, it is the phone that takes files, and the clip is simply there. Most of them on iPhones are built on
//! the same part (GCDWebUploader), so one way of sending serves them all.

use std::fs::File;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

/// Where such apps wait.
const DOORS: [u16; 3] = [5050, 80, 8080];
const KNOCK: Duration = Duration::from_millis(450);
const PIECE: usize = 256 * 1024;
const MOST_ANSWER: u64 = 256 * 1024;

/// An app that takes files right now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Receiver {
    pub at: SocketAddrV4,
    /// What it calls itself.
    pub name: String,
}

/// What the phone shows, as people type it: "http://192.168.1.5:5050/", "192.168.1.5".
pub fn read_address(text: &str) -> Option<SocketAddrV4> {
    let t = text.trim().trim_start_matches("http://").split('/').next()?;
    let (ip, port) = t.split_once(':').unwrap_or((t, "80"));
    let ip: Ipv4Addr = ip.trim().parse().ok()?;
    // Never out of the house.
    let at_home = ip.is_private() || ip.is_loopback() || ip.is_link_local();
    at_home.then_some(SocketAddrV4::new(ip, port.trim().parse().ok()?))
}

fn open(at: SocketAddrV4, wait: Duration) -> io::Result<TcpStream> {
    let s = TcpStream::connect_timeout(&SocketAddr::V4(at), wait)?;
    s.set_read_timeout(Some(Duration::from_secs(20)))?;
    s.set_write_timeout(Some(Duration::from_secs(30)))?;
    Ok(s)
}

/// Status and text of an answer.
fn answer(s: &mut TcpStream) -> io::Result<(u16, String)> {
    let mut all = vec![];
    let mut part = [0u8; 8192];
    // Some keep the line open after a short answer, so the length decides when it is over.
    loop {
        let n = s.read(&mut part)?;
        all.extend_from_slice(&part[..n]);
        if n == 0 || all.len() as u64 > MOST_ANSWER || is_whole(&all) {
            break;
        }
    }
    let text = String::from_utf8_lossy(&all).into_owned();
    let status = text.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    Ok((status, text.split_once("\r\n\r\n").map(|t| t.1.to_string()).unwrap_or_default()))
}

fn is_whole(all: &[u8]) -> bool {
    let Some(head) = all.windows(4).position(|w| w == b"\r\n\r\n") else { return false };
    let text = String::from_utf8_lossy(&all[..head]).to_lowercase();
    let long = text.lines().find_map(|l| l.strip_prefix("content-length:")?.trim().parse::<usize>().ok());
    long.is_some_and(|n| all.len() >= head + 4 + n)
}

/// Whether an app that takes files is there.
pub fn knock(at: SocketAddrV4) -> Option<Receiver> {
    let mut s = open(at, KNOCK).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    write!(s, "GET / HTTP/1.1\r\nHost: {at}\r\nAccept: text/html\r\nConnection: close\r\n\r\n").ok()?;
    let (status, page) = answer(&mut s).ok()?;
    // Its page brings the script that sends files; routers and printers have none.
    (status == 200 && page.contains("fileupload")).then(|| {
        let title = page.split_once("<title>").and_then(|t| t.1.split_once("</title>")).map(|t| t.0.trim()).unwrap_or_default();
        let fine = !title.is_empty() && title.len() < 40 && !title.contains(['<', '&', '%']);
        Receiver { at, name: if fine { title.into() } else { "the app on your phone".into() } }
    })
}

/// Knock at every door in the networks of these addresses. Takes a few seconds at most.
pub fn search(mine: &[Ipv4Addr]) -> Option<Receiver> {
    let mut doors: Vec<SocketAddrV4> = vec![];
    for port in DOORS {
        for me in mine.iter().filter(|a| a.is_private()) {
            let [a, b, c, own] = me.octets();
            doors.extend((1..255).filter(|d| *d != own).map(|d| SocketAddrV4::new(Ipv4Addr::new(a, b, c, d), port)));
        }
    }
    let (next, found) = (AtomicUsize::new(0), Mutex::new(None));
    std::thread::scope(|t| {
        for _ in 0..96 {
            t.spawn(|| loop {
                let Some(at) = doors.get(next.fetch_add(1, Ordering::Relaxed)) else { return };
                if crate::lock(&found).is_some() {
                    return;
                }
                if let Some(r) = knock(*at) {
                    crate::lock(&found).get_or_insert(r);
                }
            });
        }
    });
    found.into_inner().unwrap_or_else(|e| e.into_inner())
}

/// Put a file into the app. `told`: how much of it is there, 0 to 1; `false` stops.
pub fn send(to: SocketAddrV4, file: &Path, name: &str, mut told: impl FnMut(f32) -> bool) -> io::Result<()> {
    let mut f = File::open(file)?;
    let size = f.metadata()?.len();
    let mark = format!("----smc{:016x}", crate::fresh());
    let name: String = name.chars().filter(|c| !c.is_control() && !"\"\\/:".contains(*c)).collect();
    let kind = crate::kind(&name);
    let before = format!(
        "--{mark}\r\nContent-Disposition: form-data; name=\"path\"\r\n\r\n/\r\n--{mark}\r\nContent-Disposition: form-data; \
         name=\"files[]\"; filename=\"{name}\"\r\nContent-Type: {kind}\r\n\r\n"
    );
    let after = format!("\r\n--{mark}--\r\n");
    let mut s = open(to, Duration::from_secs(5))?;
    let long = before.len() as u64 + size + after.len() as u64;
    write!(
        s,
        "POST /upload HTTP/1.1\r\nHost: {to}\r\nAccept: application/json\r\nContent-Type: multipart/form-data; boundary={mark}\r\n\
         Content-Length: {long}\r\nConnection: close\r\n\r\n{before}"
    )?;
    let (mut part, mut left) = (vec![0; PIECE], size);
    while left > 0 {
        let n = f.read(&mut part[..PIECE.min(left as usize)])?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        s.write_all(&part[..n])?;
        left -= n as u64;
        // The last bit is the app putting it away.
        if !told((size - left) as f32 / size as f32 * 0.99) {
            return Err(io::ErrorKind::Interrupted.into());
        }
    }
    s.write_all(after.as_bytes())?;
    s.flush()?;
    s.set_read_timeout(Some(Duration::from_secs(120)))?;
    match answer(&mut s)?.0 {
        200..=299 => {
            told(1.0);
            Ok(())
        }
        code => Err(io::Error::other(format!("the app said no ({code})"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn addresses_people_type() {
        let a = |t| read_address(t).map(|a| a.to_string());
        assert_eq!(a(" http://192.168.100.73:5050/ ").as_deref(), Some("192.168.100.73:5050"));
        assert_eq!(a("10.0.0.4").as_deref(), Some("10.0.0.4:80"));
        assert!(a("8.8.8.8:5050").is_none() && a("phone").is_none() && a("").is_none());
    }

    /// Takes what the real one takes, and looks at it.
    #[test]
    fn a_clip_arrives_whole() {
        let door = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let at = SocketAddrV4::new(Ipv4Addr::LOCALHOST, door.local_addr().unwrap().port());
        let phone = std::thread::spawn(move || {
            let (mut s, _) = door.accept().unwrap();
            let mut first = [0u8; 2048];
            let n = s.read(&mut first).unwrap();
            assert!(first[..n].starts_with(b"GET / "));
            let page = "<html><title>ES File Explorer</title><script src=\"js/jquery.fileupload.js\"></script>";
            write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{page}", page.len()).unwrap();
            let (mut s, _) = door.accept().unwrap();
            let (mut all, mut part) = (vec![], [0u8; 65536]);
            while !all.ends_with(b"--\r\n") {
                let n = s.read(&mut part).unwrap();
                all.extend_from_slice(&part[..n]);
            }
            s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}").unwrap();
            all
        });
        let r = knock(at).unwrap();
        assert_eq!(r.name, "ES File Explorer");
        let file = std::env::temp_dir().join(format!("smc-app-{}.mp4", std::process::id()));
        let data: Vec<u8> = (0..600_000u32).map(|i| (i % 253) as u8).collect();
        std::fs::write(&file, &data).unwrap();
        let mut last = 0.0;
        send(r.at, &file, "مقطع \"1\".mp4", |p| { last = p; true }).unwrap();
        std::fs::remove_file(&file).unwrap();
        let all = phone.join().unwrap();
        let cut = all.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head = String::from_utf8(all[..cut].to_vec()).unwrap();
        assert!(head.contains(&format!("Content-Length: {}", all.len() - cut - 4)) && head.starts_with("POST /upload "), "{head}");
        let has = |what: &[u8]| all.windows(what.len()).any(|w| w == what);
        assert!(has("name=\"files[]\"; filename=\"مقطع 1.mp4\"".as_bytes()) && has(b"name=\"path\"\r\n\r\n/\r\n") && has(&data));
        assert_eq!(last, 1.0);
        assert!(knock(at).is_none(), "nobody is there any more");
    }
}
