//! The phone and this PC, joined over the user's own Wi-Fi. The phone reads a code with its camera, its browser opens
//! a page that this PC serves, and everything goes straight between the two: no app, no account, nothing on the internet.
//!
//! The page shows the library, plays clips, and has the feed: what one side sent to the other. Only who knows the key
//! in the address gets in.

pub mod app;

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use smc_json::{to_string_pretty, Value};

/// The first free one of these; the firewall rule names all of them.
pub const PORTS: std::ops::RangeInclusive<u16> = 47010..=47013;
const PAGE: &str = include_str!("page.html");
const ICON: &[u8] = include_bytes!("icon.png");
const MOST_GUESTS: usize = 64;
/// A longer request is nobody's browser.
const MOST_ASKED: u64 = 16 * 1024;
const PIECE: usize = 1024 * 1024;
/// A question for news waits here until there are some, so that the phone knows at once.
const LONG: Duration = Duration::from_secs(8);
/// A film waits so long for its copy before the page has to ask again.
const PATIENCE: Duration = Duration::from_secs(50);
/// The longest text that goes from one side to the other.
pub const MOST_TEXT: u64 = 256 * 1024;
/// Numbers from here on are clips and pictures of the library, those below are in the feed.
const LIBRARY: u32 = 1 << 31;
const STILL_HERE: Duration = Duration::from_secs(4);
/// What goes into the gallery: six kinds of video, then pictures. Everything else is a file.
const WELCOME: [&str; 12] = ["mp4", "mov", "m4v", "mkv", "webm", "avi", "jpg", "jpeg", "png", "heic", "gif", "webp"];
const MOST_BROUGHT: u64 = 20 << 30;

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    /// Being made ready for the phone, 0 to 1.
    Wait(f32),
    Ready,
    Bad,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum What {
    Video,
    Picture,
    File,
    Text,
}

/// One line of the feed: something one side sent to the other.
#[derive(Clone, Debug)]
pub struct Offer {
    pub id: u32,
    pub what: What,
    /// It came from the phone.
    pub mine: bool,
    /// Seconds since 1970.
    pub at: u64,
    pub title: String,
    pub sub: String,
    /// What it is called on the phone.
    pub name: String,
    pub text: String,
    pub file: PathBuf,
    pub thumb: Option<PathBuf>,
    pub state: State,
}

/// A clip or a screenshot of the library.
#[derive(Clone, Debug, Default)]
pub struct Item {
    pub game: String,
    pub name: String,
    /// Seconds since 1970.
    pub at: u64,
    pub seconds: f64,
    pub bytes: u64,
    pub star: bool,
    pub edited: bool,
    /// Which of the user's lists it is in.
    pub lists: Vec<usize>,
    pub file: PathBuf,
    pub thumb: Option<PathBuf>,
    pub picture: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The page was opened.
    Here,
    /// So much of it is on the phone, 0 to 1.
    Sent(u32, f32),
    /// Make this clip ready for the phone.
    Want(u32, PathBuf),
    /// The phone brought a file.
    /// True: it was pasted there, so it shall be ready to paste here.
    Brought(PathBuf, bool),
    /// The phone sent a text.
    Text(String),
    /// This link shall be opened on the PC.
    Open(String),
    Star(PathBuf),
    /// Into the list with this number, or out of it.
    List(PathBuf, usize),
    Delete(PathBuf),
    /// "replay", "record" or "shot".
    Do(String),
}

impl Offer {
    fn bytes(&self) -> u64 {
        if self.state == State::Ready && self.what != What::Text { self.file.metadata().map_or(0, |m| m.len()) } else { 0 }
    }
}

type Say = Box<dyn Fn(Event) + Send + Sync>;

/// What the page says and where things go.
#[derive(Clone, Debug, Default)]
pub struct Setup {
    pub key: String,
    /// Where an iPhone gets the shortcut that saves into Photos; empty: the page explains how to make it.
    pub shortcut: String,
    /// The name of this PC in the network, if phones can read it.
    pub host: String,
    /// Colours of the page: "--bg:#000000;" and so on.
    pub colors: String,
    /// Where videos from the phone go, and where pictures go.
    pub inbox: PathBuf,
    pub pictures: PathBuf,
    pub files: PathBuf,
}

struct Shared {
    key: String,
    setup: Setup,
    port: u16,
    /// Another one each time the server starts: the numbers of the offers begin anew.
    boot: String,
    offers: Mutex<Vec<Offer>>,
    sent: Mutex<HashMap<u32, f32>>,
    /// All clips and pictures, and the same as text for the page.
    library: Mutex<HashMap<u32, Item>>,
    library_text: Mutex<Arc<String>>,
    /// Grows with every other library.
    library_no: AtomicUsize,
    /// Copies of clips that a phone can play.
    ready: Mutex<HashMap<u32, (State, PathBuf)>>,
    /// What the PC copied last, if the user shares it.
    copied: Mutex<Option<String>>,
    recording: AtomicBool,
    seen: Mutex<Option<Instant>>,
    /// So many pages wait for news right now.
    waiting: AtomicUsize,
    news: Mutex<u64>,
    bell: Condvar,
    stop: AtomicBool,
    guests: AtomicUsize,
    say: Say,
}

/// Runs until it is dropped.
pub struct Server {
    shared: Arc<Shared>,
    at: SocketAddr,
}

/// A key nobody can guess; `n` is random.
pub fn key(n: u64) -> String {
    const LETTERS: &[u8; 32] = b"abcdefghjkmnpqrstuvwxyz234567899";
    (0..12).map(|i| LETTERS[(n >> (i * 5)) as usize & 31] as char).collect()
}

impl Server {
    /// `on`: which network card; all of them with 0.0.0.0.
    pub fn start(on: Ipv4Addr, setup: Setup, say: impl Fn(Event) + Send + Sync + 'static) -> io::Result<Server> {
        let mut last = io::Error::other("no free port");
        for port in PORTS {
            match TcpListener::bind((on, port)) {
                Ok(l) => return Server::run(l, setup, Box::new(say)),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    fn run(door: TcpListener, setup: Setup, say: Say) -> io::Result<Server> {
        let at = door.local_addr()?;
        let shared = Arc::new(Shared {
            key: setup.key.clone(),
            setup,
            port: at.port(),
            boot: key(fresh()),
            offers: Mutex::default(),
            sent: Mutex::default(),
            library: Mutex::default(),
            library_text: Mutex::default(),
            library_no: AtomicUsize::new(1),
            ready: Mutex::default(),
            copied: Mutex::default(),
            recording: AtomicBool::new(false),
            seen: Mutex::default(),
            waiting: AtomicUsize::new(0),
            news: Mutex::new(1),
            bell: Condvar::new(),
            stop: AtomicBool::new(false),
            guests: AtomicUsize::new(0),
            say,
        });
        let mine = shared.clone();
        std::thread::Builder::new().name("phone".into()).spawn(move || {
            for guest in door.incoming() {
                if mine.stop.load(Ordering::Relaxed) {
                    return;
                }
                let Ok(guest) = guest else { continue };
                if mine.guests.fetch_add(1, Ordering::Relaxed) >= MOST_GUESTS {
                    mine.guests.fetch_sub(1, Ordering::Relaxed);
                    continue;
                }
                let s = mine.clone();
                let started = std::thread::Builder::new().name("phone guest".into()).spawn(move || {
                    let _ = s.serve(guest); // it went away: nothing to do
                    s.guests.fetch_sub(1, Ordering::Relaxed);
                });
                if started.is_err() {
                    mine.guests.fetch_sub(1, Ordering::Relaxed);
                }
            }
        })?;
        Ok(Server { shared, at })
    }

    pub fn port(&self) -> u16 {
        self.at.port()
    }

    /// What the phone opens.
    pub fn address(&self, ip: Ipv4Addr) -> String {
        format!("http://{ip}:{}/{}/", self.at.port(), self.shared.key)
    }

    pub fn offers(&self) -> Vec<Offer> {
        lock(&self.shared.offers).clone()
    }

    /// Somebody looks at the page right now.
    pub fn here(&self) -> bool {
        self.shared.waiting.load(Ordering::Relaxed) > 0 || lock(&self.shared.seen).is_some_and(|t| t.elapsed() < STILL_HERE)
    }

    /// What the phone can look through: the user's lists, and everything in them and beside them.
    pub fn set_library(&self, lists: &[String], items: Vec<Item>) {
        let s = &self.shared;
        let text = |t: &str| Value::from(t);
        let all: Vec<Value> = items
            .iter()
            .map(|i| {
                let mut v = vec![
                    ("id".to_string(), i64::from(number(&i.file)).into()),
                    ("g".into(), text(&i.game)),
                    ("n".into(), text(&i.name)),
                    ("f".into(), text(&i.file.file_name().unwrap_or_default().to_string_lossy())),
                    ("t".into(), Value::Int(i.at as i64)),
                    ("b".into(), Value::Int(i.bytes as i64)),
                    ("p".into(), i.thumb.is_some().into()),
                ];
                if i.picture {
                    v.push(("pic".into(), true.into()));
                } else {
                    v.push(("s".into(), Value::Int(i.seconds.round() as i64)));
                }
                if i.star {
                    v.push(("star".into(), true.into()));
                }
                if i.edited {
                    v.push(("cut".into(), true.into()));
                }
                if !i.lists.is_empty() {
                    v.push(("l".into(), Value::Arr(i.lists.iter().map(|l| Value::Int(*l as i64)).collect())));
                }
                Value::Obj(v)
            })
            .collect();
        let new = to_string_pretty(&Value::Obj(vec![
            ("lists".into(), Value::Arr(lists.iter().map(|l| text(l)).collect())),
            ("items".into(), Value::Arr(all)),
        ]));
        *lock(&s.library) = items.into_iter().map(|i| (number(&i.file), i)).collect();
        if **lock(&s.library_text) != new {
            *lock(&s.library_text) = Arc::new(new);
            s.library_no.fetch_add(1, Ordering::Relaxed);
            s.ring();
        }
    }

    /// The copy of a clip for the phone, or how far it is; `None`: there is none any longer.
    pub fn prepared(&self, id: u32, to: Option<(State, PathBuf)>) {
        match to {
            Some(r) => lock(&self.shared.ready).insert(id, r),
            None => lock(&self.shared.ready).remove(&id),
        };
        self.shared.ring();
    }

    /// What was copied on the PC; `None`: the user does not share it.
    pub fn set_copied(&self, text: Option<String>) {
        if std::mem::replace(&mut *lock(&self.shared.copied), text.clone()) != text {
            self.shared.ring();
        }
    }

    pub fn set_recording(&self, on: bool) {
        if self.shared.recording.swap(on, Ordering::Relaxed) != on {
            self.shared.ring();
        }
    }

    /// Change what is in the feed.
    pub fn change(&self, f: impl FnOnce(&mut Vec<Offer>)) {
        f(&mut lock(&self.shared.offers));
        self.shared.ring();
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        self.shared.ring();
        // The thread waits for a guest; this one tells it to look.
        let ip = if self.at.ip().is_unspecified() { IpAddr::V4(Ipv4Addr::LOCALHOST) } else { self.at.ip() };
        let _ = TcpStream::connect_timeout(&SocketAddr::new(ip, self.at.port()), Duration::from_millis(300));
    }
}

/// The number of a clip of the library: the same one until its file is somewhere else.
pub fn number(file: &Path) -> u32 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    file.hash(&mut h);
    h.finish() as u32 | LIBRARY
}

/// Another number every time.
fn fresh() -> u64 {
    use std::hash::{BuildHasher, RandomState};
    RandomState::new().hash_one(0)
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// "bytes=100-", "bytes=0-1", "bytes=-500" of a file with `size` bytes. First and last byte.
fn range(text: &str, size: u64) -> Option<(u64, u64)> {
    let (a, b) = text.trim().strip_prefix("bytes=")?.split_once('-')?;
    let last = size.checked_sub(1)?;
    let (from, to) = match (a.trim().parse::<u64>().ok(), b.trim().parse::<u64>().ok()) {
        (Some(a), b) => (a, b.unwrap_or(last).min(last)),
        (None, Some(b)) if b > 0 => (size.saturating_sub(b), last),
        _ => return None,
    };
    (from <= to).then_some((from, to))
}

/// Letters an address may have as they are.
fn percent(text: &str) -> String {
    text.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

fn unpercent(text: &str) -> String {
    let (mut out, b, mut i) = (vec![], text.as_bytes(), 0);
    while i < b.len() {
        let hex = text.get(i + 1..i + 3).filter(|_| b[i] == b'%').and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(hex.unwrap_or(b[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Does it belong into the gallery?
pub fn for_gallery(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, e)| WELCOME.iter().any(|w| e.eq_ignore_ascii_case(w)))
}

/// A name from the phone that can do no harm here.
fn harmless(name: &str) -> String {
    let name = unpercent(name);
    let (stem, ext) = name.rsplit_once('.').unwrap_or((&name, "bin"));
    let ext: String = ext.to_ascii_lowercase().chars().filter(char::is_ascii_alphanumeric).take(10).collect();
    let ext = if ext.is_empty() { "bin".into() } else { ext };
    let stem: String = stem.chars().map(|c| if c.is_alphanumeric() || " -_()".contains(c) { c } else { '_' }).take(100).collect();
    let stem = stem.trim();
    // "CON" and the like belong to Windows.
    let stem = if stem.is_empty() || stem.len() < 5 { format!("phone {stem}").trim().to_string() } else { stem.into() };
    format!("{stem}.{ext}")
}

fn free_place(dir: &Path, name: &str) -> PathBuf {
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, "mp4"));
    (1..).map(|n| dir.join(if n == 1 { name.into() } else { format!("{stem} ({n}).{ext}") })).find(|p| !p.exists()).unwrap_or_default()
}

fn kind(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or_default().to_ascii_lowercase().as_str() {
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "webm" => "video/webm",
        _ => "application/octet-stream",
    }
}

const OK: &str = "200 OK";
const GONE: &str = "404 Not Found";
const JSON: &str = "application/json";
const PLAIN: &str = "text/plain";

/// One connection; the phone asks for many things over it, one after the other.
struct Guest {
    to: TcpStream,
    asked: BufReader<io::Take<TcpStream>>,
    /// Only the head of the answer is wanted.
    head: bool,
    keep: bool,
}

impl Guest {
    fn start(&mut self, code: &str, kind: &str, length: u64, more: &str) -> io::Result<()> {
        let stays = if self.keep { "keep-alive" } else { "close" };
        let cache = if more.contains("Cache-Control") { "" } else { "Cache-Control: no-store\r\n" };
        let head = format!(
            "HTTP/1.1 {code}\r\nContent-Type: {kind}\r\nContent-Length: {length}\r\n{cache}X-Content-Type-Options: nosniff\r\n\
             Referrer-Policy: no-referrer\r\nConnection: {stays}\r\n{more}\r\n"
        );
        self.to.write_all(head.as_bytes())
    }

    fn reply(&mut self, code: &str, kind: &str, more: &str, body: &[u8]) -> io::Result<()> {
        self.start(code, kind, body.len() as u64, more)?;
        if !self.head {
            self.to.write_all(body)?;
        }
        self.to.flush()
    }

    fn word(&mut self, code: &str) -> io::Result<()> {
        self.reply(code, PLAIN, "", b"")
    }

    /// From here on the phone sends so many bytes that belong to what it asked.
    fn expect(&mut self, length: u64) {
        let here = self.asked.buffer().len() as u64;
        self.asked.get_mut().set_limit(length.saturating_sub(here));
    }
}

impl Shared {
    /// Something is new: everybody who waits hears of it.
    fn ring(&self) {
        *lock(&self.news) += 1;
        self.bell.notify_all();
    }

    fn serve(&self, to: TcpStream) -> io::Result<()> {
        to.set_read_timeout(Some(Duration::from_secs(20)))?;
        to.set_write_timeout(Some(Duration::from_secs(60)))?;
        to.set_nodelay(true)?;
        let asked = BufReader::with_capacity(64 * 1024, to.try_clone()?.take(MOST_ASKED));
        let mut g = Guest { to, asked, head: false, keep: true };
        while g.keep && !self.stop.load(Ordering::Relaxed) {
            self.answer(&mut g)?;
        }
        Ok(())
    }

    fn answer(&self, g: &mut Guest) -> io::Result<()> {
        g.asked.get_mut().set_limit(MOST_ASKED);
        let (mut first, mut part, mut length) = (String::new(), None, None);
        if g.asked.read_line(&mut first)? == 0 {
            g.keep = false;
            return Ok(());
        }
        g.keep = first.trim_end().ends_with("HTTP/1.1");
        loop {
            let mut line = String::new();
            if g.asked.read_line(&mut line)? == 0 {
                g.keep = false;
                break;
            }
            if line.trim().is_empty() {
                break;
            }
            if let Some((name, value)) = line.split_once(':') {
                if name.eq_ignore_ascii_case("range") {
                    part = Some(value.trim().to_string());
                } else if name.eq_ignore_ascii_case("content-length") {
                    length = value.trim().parse::<u64>().ok();
                } else if name.eq_ignore_ascii_case("connection") && value.trim().eq_ignore_ascii_case("close") {
                    g.keep = false;
                } else if name.eq_ignore_ascii_case("transfer-encoding") {
                    g.keep = false; // nobody's browser sends this here, and its end would be unclear
                    length = None;
                }
            }
        }
        let mut words = first.split_whitespace();
        let (how, path) = (words.next().unwrap_or_default(), words.next().unwrap_or_default());
        g.head = how == "HEAD";
        let post = how == "POST";
        // What was sent along is read by those who want it; nobody reads it as the next question.
        let length = length.unwrap_or(0);
        if length > 0 {
            g.keep = false;
        }
        if how != "GET" && !g.head && !post {
            return g.word("405 Method Not Allowed");
        }
        let (path, more) = path.split_once('?').unwrap_or((path, ""));
        let inside = path.strip_prefix('/').and_then(|p| p.strip_prefix(self.key.as_str()));
        let Some(inside) = inside.filter(|p| p.is_empty() || p.starts_with('/')) else {
            return g.word(GONE);
        };
        let steps: Vec<&str> = inside.trim_start_matches('/').split('/').collect();
        if post {
            return self.told(g, &steps, length);
        }
        match steps[..] {
            // Without the last "/" the page would ask for everything in the wrong place.
            [""] if inside.is_empty() => g.reply("301 Moved Permanently", PLAIN, &format!("Location: /{}/\r\n", self.key), b""),
            [""] => {
                (self.say)(Event::Here);
                let s = &self.setup;
                let page = PAGE.replace("%SHORTCUT%", &s.shortcut).replace("%HOST%", &s.host).replace("%COLORS%", &s.colors);
                let named = if s.host.is_empty() { String::new() } else { format!(" http://{}.local:{}", s.host, self.port) };
                let only = format!("Content-Security-Policy: default-src 'self' 'unsafe-inline'; img-src 'self' blob: data:; connect-src 'self' blob: data:{named}\r\n");
                g.reply(OK, "text/html; charset=utf-8", &only, page.as_bytes())
            }
            ["news"] => {
                let known = more.split('&').find_map(|p| p.strip_prefix("v=")?.parse().ok()).unwrap_or(0);
                let body = self.wait_for_news(known, more.contains("on=1"));
                g.reply(OK, JSON, "", body.as_bytes())
            }
            ["library"] => {
                let text = lock(&self.library_text).clone();
                g.reply(OK, JSON, "", text.as_bytes())
            }
            ["state", id] => {
                let id = id.parse().unwrap_or(0);
                let (state, part) = lock(&self.ready).get(&id).map_or(("cold", 0.0), |r| words_for(&r.0));
                let sent = lock(&self.sent).get(&id).copied().unwrap_or(0.0);
                g.reply(OK, JSON, "", format!(r#"{{"state":"{state}","part":{part:.3},"sent":{sent:.3}}}"#).as_bytes())
            }
            ["ping"] => g.word(OK),
            ["app.json"] => {
                let text = r#"{"name":"SMC","short_name":"SMC","start_url":"./","display":"browser","icons":[{"src":"icon.png","sizes":"192x192","type":"image/png"}]}"#;
                g.reply(OK, "application/manifest+json", "", text.as_bytes())
            }
            ["icon.png"] => g.reply(OK, "image/png", "Cache-Control: max-age=86400\r\n", ICON),
            ["thumb", id] => {
                let id = id.parse().unwrap_or(0);
                let of = if id >= LIBRARY {
                    lock(&self.library).get(&id).and_then(|i| i.thumb.clone())
                } else {
                    lock(&self.offers).iter().find(|o| o.id == id).and_then(|o| o.thumb.clone())
                };
                match of.and_then(|t| Some((std::fs::read(&t).ok()?, t))) {
                    Some((data, t)) => g.reply(OK, kind(&t.to_string_lossy()), "Cache-Control: private, max-age=86400\r\n", &data),
                    None => g.word(GONE),
                }
            }
            ["view", id] | ["get", id, _] => match id.parse().ok().and_then(|id| Some((id, self.find(id)?))) {
                Some((id, (file, name))) => self.file(g, id, &file, &name, steps[0] == "get", part.as_deref()),
                None => g.word(GONE),
            },
            _ => g.word(GONE),
        }
    }

    /// The phone says something or brings something.
    fn told(&self, g: &mut Guest, steps: &[&str], length: u64) -> io::Result<()> {
        let item = |id: &str| id.parse::<u32>().ok().and_then(|id| Some((id, lock(&self.library).get(&id)?.file.clone())));
        let event = match *steps {
            [how @ ("put" | "paste"), name] => {
                if length == 0 || length > MOST_BROUGHT {
                    return g.word("400 Bad Request");
                }
                g.expect(length);
                return match self.take(&mut g.asked, &harmless(name), length) {
                    Ok(file) => {
                        (self.say)(Event::Brought(file, how == "paste"));
                        g.word(OK)
                    }
                    Err(_) => g.word("500 Internal Server Error"),
                };
            }
            [what @ ("text" | "open")] => {
                if length == 0 || length > MOST_TEXT {
                    return g.word("400 Bad Request");
                }
                g.expect(length);
                let mut data = vec![0; length as usize];
                g.asked.read_exact(&mut data)?;
                let text = String::from_utf8_lossy(&data).replace('\0', "");
                (!text.trim().is_empty()).then(|| if what == "text" { Event::Text(text) } else { Event::Open(text) })
            }
            ["want", id] => item(id).map(|(id, file)| Event::Want(id, file)),
            ["star", id] => item(id).map(|i| Event::Star(i.1)),
            ["list", id, at] => item(id).zip(at.parse().ok()).map(|(i, at)| Event::List(i.1, at)),
            ["delete", id] => item(id).map(|i| Event::Delete(i.1)),
            ["do", what @ ("replay" | "record" | "shot")] => Some(Event::Do(what.into())),
            _ => return g.word("405 Method Not Allowed"),
        };
        let Some(event) = event else { return g.word(GONE) };
        (self.say)(event);
        g.word(OK)
    }

    /// The file behind a number, once it can be played, and its name.
    fn find(&self, id: u32) -> Option<(PathBuf, String)> {
        if id < LIBRARY {
            let all = lock(&self.offers);
            return all.iter().find(|o| o.id == id && o.state == State::Ready && o.what != What::Text).map(|o| (o.file.clone(), o.name.clone()));
        }
        let i = lock(&self.library).get(&id).cloned()?;
        let name = |p: &Path| p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if i.picture {
            return Some((i.file.clone(), name(&i.file)));
        }
        let ends = Instant::now() + PATIENCE;
        let mut no = lock(&self.news);
        loop {
            match lock(&self.ready).get(&id) {
                Some((State::Ready, f)) if *f == i.file => return Some((f.clone(), name(f))),
                Some((State::Ready, f)) => return Some((f.clone(), name(&i.file.with_extension("mp4")))),
                Some((State::Bad, _)) => return None,
                _ => {}
            }
            let left = ends.checked_duration_since(Instant::now()).filter(|_| !self.stop.load(Ordering::Relaxed))?;
            no = self.bell.wait_timeout(no, left).map_or_else(|e| e.into_inner().0, |r| r.0);
        }
    }

    /// Answers when there is something the page does not know yet, or after a while.
    fn wait_for_news(&self, known: u64, looks: bool) -> String {
        if looks {
            *lock(&self.seen) = Some(Instant::now());
            self.waiting.fetch_add(1, Ordering::Relaxed);
        }
        let ends = Instant::now() + LONG;
        let mut no = lock(&self.news);
        while *no == known && !self.stop.load(Ordering::Relaxed) {
            let Some(left) = ends.checked_duration_since(Instant::now()) else { break };
            no = self.bell.wait_timeout(no, left).map_or_else(|e| e.into_inner().0, |r| r.0);
        }
        let now = *no;
        drop(no);
        if looks {
            *lock(&self.seen) = Some(Instant::now());
            self.waiting.fetch_sub(1, Ordering::Relaxed);
        }
        let sent = lock(&self.sent).clone();
        let feed = lock(&self.offers)
            .iter()
            .map(|o| {
                let (state, part) = words_for(&o.state);
                let what = match o.what {
                    What::Video => "video",
                    What::Picture => "picture",
                    What::File => "file",
                    What::Text => "text",
                };
                Value::Obj(vec![
                    ("id".into(), i64::from(o.id).into()),
                    ("kind".into(), what.into()),
                    ("mine".into(), o.mine.into()),
                    ("at".into(), Value::Int(o.at as i64)),
                    ("title".into(), o.title.as_str().into()),
                    ("sub".into(), o.sub.as_str().into()),
                    ("file".into(), o.name.as_str().into()),
                    ("text".into(), o.text.as_str().into()),
                    ("thumb".into(), o.thumb.as_ref().is_some_and(|t| t.is_file()).into()),
                    ("state".into(), state.into()),
                    ("part".into(), Value::Float(f64::from(part))),
                    ("sent".into(), Value::Float(f64::from(sent.get(&o.id).copied().unwrap_or(0.0)))),
                    ("size".into(), Value::Int(o.bytes() as i64)),
                ])
            })
            .collect();
        let copied = lock(&self.copied).clone();
        to_string_pretty(&Value::Obj(vec![
            ("boot".into(), self.boot.as_str().into()),
            ("v".into(), Value::Int(now as i64)),
            ("library".into(), Value::Int(self.library_no.load(Ordering::Relaxed) as i64)),
            ("recording".into(), self.recording.load(Ordering::Relaxed).into()),
            ("shares".into(), copied.is_some().into()),
            ("copied".into(), copied.unwrap_or_default().as_str().into()),
            ("feed".into(), Value::Arr(feed)),
        ]))
    }

    /// Write down what the phone sends. Nobody sees it before it is whole.
    fn take(&self, from: &mut impl Read, name: &str, length: u64) -> io::Result<PathBuf> {
        let film = WELCOME[..6].iter().any(|e| name.ends_with(&format!(".{e}")));
        let dir = if film { &self.setup.inbox } else if for_gallery(name) { &self.setup.pictures } else { &self.setup.files };
        std::fs::create_dir_all(dir)?;
        let half = dir.join(format!("{}.part", key(fresh())));
        let copied = File::create(&half).and_then(|mut f| {
            let (mut left, mut data) = (length, vec![0; PIECE]);
            while left > 0 {
                let most = data.len().min(left as usize);
                let n = from.read(&mut data[..most])?;
                if n == 0 {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                f.write_all(&data[..n])?;
                left -= n as u64;
            }
            Ok(())
        });
        let to = free_place(dir, name);
        copied.and_then(|()| std::fs::rename(&half, &to)).inspect_err(|_| drop(std::fs::remove_file(&half)))?;
        if !for_gallery(name) {
            // Windows then asks before it runs a program from there. Not every disk can keep this.
            let _ = std::fs::write(format!("{}:Zone.Identifier", to.display()), "[ZoneTransfer]\r\nZoneId=3\r\n");
        }
        Ok(to)
    }

    /// `keep`: it shall be saved, not shown.
    fn file(&self, g: &mut Guest, id: u32, file: &Path, name: &str, keep: bool, part: Option<&str>) -> io::Result<()> {
        let Ok(mut f) = File::open(file) else { return g.word(GONE) };
        let size = f.metadata()?.len();
        let wanted = part.map(|p| range(p, size));
        if let Some(None) = wanted {
            return g.reply("416 Range Not Satisfiable", PLAIN, &format!("Content-Range: bytes */{size}\r\n"), b"");
        }
        let (from, last) = wanted.flatten().unwrap_or((0, size.saturating_sub(1)));
        let count = if size == 0 { 0 } else { last - from + 1 };
        let mut more = "Accept-Ranges: bytes\r\n".to_string();
        if part.is_some() {
            more += &format!("Content-Range: bytes {from}-{last}/{size}\r\n");
        }
        if keep {
            more += &format!("Content-Disposition: attachment; filename*=UTF-8''{}\r\n", percent(name));
        }
        // A file from anywhere could be a page that speaks in our name; only films and pictures are shown.
        let kind = if keep || for_gallery(name) { kind(name) } else { "application/octet-stream" };
        g.start(if part.is_some() { "206 Partial Content" } else { OK }, kind, count, &more)?;
        if g.head {
            return Ok(());
        }
        f.seek(SeekFrom::Start(from))?;
        let (mut left, mut data, mut told) = (count, vec![0; PIECE.min(count as usize)], -1);
        while left > 0 {
            let most = data.len().min(left as usize);
            let n = f.read(&mut data[..most])?;
            if n == 0 || self.stop.load(Ordering::Relaxed) {
                g.keep = false;
                return Ok(());
            }
            g.to.write_all(&data[..n])?;
            left -= n as u64;
            let done = (last + 1 - left) as f32 / size as f32;
            if keep && (done * 100.0) as i32 != told {
                told = (done * 100.0) as i32;
                lock(&self.sent).insert(id, done);
                if id < LIBRARY {
                    (self.say)(Event::Sent(id, done));
                }
                self.ring();
            }
        }
        g.to.flush()
    }
}

fn words_for(s: &State) -> (&'static str, f32) {
    match s {
        State::Wait(p) => ("wait", *p),
        State::Ready => ("ready", 1.0),
        State::Bad => ("bad", 0.0),
    }
}

/// The address as a code for the camera: how many squares it has on each side, and which are dark.
pub fn code(text: &str) -> (usize, Vec<bool>) {
    use qrcodegen::{QrCode, QrCodeEcc};
    let Ok(q) = QrCode::encode_text(text, QrCodeEcc::Medium) else { return (0, vec![]) };
    let n = q.size();
    (n as usize, (0..n * n).map(|i| q.get_module(i % n, i / n)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(at: u16, text: &str) -> (String, Vec<u8>) {
        let mut s = TcpStream::connect((Ipv4Addr::LOCALHOST, at)).unwrap();
        s.write_all(format!("{text}\r\nHost: x\r\nConnection: close\r\n\r\n").as_bytes()).unwrap();
        let mut all = vec![];
        s.read_to_end(&mut all).unwrap();
        let cut = all.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        (String::from_utf8(all[..cut].to_vec()).unwrap(), all[cut + 4..].to_vec())
    }

    #[test]
    fn a_phone_gets_what_was_offered_and_nothing_else() {
        let file = std::env::temp_dir().join(format!("smc-phone-{}.mp4", std::process::id()));
        let data: Vec<u8> = (0..700_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&file, &data).unwrap();
        let told = Arc::new(Mutex::new(vec![]));
        let t = told.clone();
        let door = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap(); // never the fixed ones: SMC may be running
        let inbox = std::env::temp_dir().join(format!("smc-inbox-{}", std::process::id()));
        let setup = Setup { key: "k3y".into(), host: "my-pc".into(), inbox: inbox.clone(), files: inbox.join("files"), ..Setup::default() };
        let s = Server::run(door, setup, Box::new(move |e| lock(&t).push(e))).unwrap();
        let mut o = Offer {
            id: 7, title: "لعبة \"1\"".into(), sub: "0:30".into(), name: "مقطع 1.mp4".into(), file: file.clone(), thumb: None,
            what: What::Video, mine: false, at: 5, text: String::new(), state: State::Wait(0.5),
        };
        s.change(|all| all.push(o.clone()));
        s.set_library(&["TikTok".into()], vec![Item { game: "Cuphead".into(), file: file.clone(), lists: vec![0], ..Item::default() }]);
        let clip = number(&file);
        let p = s.port();
        assert_eq!(s.address(Ipv4Addr::new(192, 168, 1, 5)), format!("http://192.168.1.5:{p}/k3y/"));
        assert!(ask(p, "GET /k3y HTTP/1.1").0.contains("Location: /k3y/"));
        assert!(String::from_utf8(ask(p, "GET /k3y/ HTTP/1.1").1).unwrap().contains("<title>SMC"));
        let news = |v: i64, on: i32| smc_json::parse(&String::from_utf8(ask(p, &format!("GET /k3y/news?v={v}&on={on} HTTP/1.1")).1).unwrap()).unwrap();
        let first = news(0, 0);
        assert!(!s.here() && first.get("feed").unwrap().as_arr().unwrap()[0].get("state").unwrap().as_str() == Some("wait"));
        let v = first.get("v").unwrap().as_i64().unwrap();
        // Who knows everything waits until something happens.
        std::thread::scope(|t| {
            let waits = t.spawn(|| (news(v, 1), Instant::now()));
            std::thread::sleep(Duration::from_millis(300));
            assert!(s.here() && !waits.is_finished(), "somebody looks at it");
            let now = Instant::now();
            s.set_copied(Some("from the PC".into()));
            let (n, at) = waits.join().unwrap();
            assert!(n.get("copied").unwrap().as_str() == Some("from the PC") && at - now < Duration::from_millis(500));
        });
        let all = String::from_utf8(ask(p, "GET /k3y/library HTTP/1.1").1).unwrap();
        assert!(smc_json::parse(&all).is_ok() && all.contains("Cuphead") && all.contains(&clip.to_string()) && !all.contains("Temp"), "no folders");
        let told_ok = |what: &str| ask(p, &format!("POST /k3y/{what} HTTP/1.1")).0.contains("200");
        assert!(told_ok(&format!("want/{clip}")) && !told_ok("want/9") && told_ok("do/replay") && !told_ok("do/format"));
        assert!(told_ok(&format!("list/{clip}/0")) && lock(&told).last() == Some(&Event::List(file.clone(), 0)));
        // A film waits for its copy.
        std::thread::scope(|t| {
            let film = t.spawn(|| ask(p, &format!("GET /k3y/view/{clip} HTTP/1.1")));
            std::thread::sleep(Duration::from_millis(200));
            assert!(!film.is_finished());
            s.prepared(clip, Some((State::Ready, file.clone())));
            assert!(film.join().unwrap().1 == data);
        });
        // One connection, several questions, a text, and no question hidden in it.
        let mut one = TcpStream::connect((Ipv4Addr::LOCALHOST, p)).unwrap();
        let hidden = "GET /k3y/ping HTTP/1.1\r\n\r\n";
        one.write_all(format!("GET /k3y/ping HTTP/1.1\r\n\r\nPOST /k3y/text HTTP/1.1\r\nContent-Length: {}\r\n\r\n{hidden}", hidden.len()).as_bytes()).unwrap();
        let mut said = String::new();
        one.read_to_string(&mut said).unwrap();
        assert_eq!(said.matches("200 OK").count(), 2, "{said}");
        assert_eq!(lock(&told).last(), Some(&Event::Text(hidden.into())));
        // The phone brings something: big, with a name that tries to leave the folder.
        let mut up = TcpStream::connect((Ipv4Addr::LOCALHOST, p)).unwrap();
        up.write_all(format!("POST /k3y/put/..%2F..%2F%D9%81%D9%8A%D8%AF%D9%8A%D9%88.MP4 HTTP/1.1\r\nContent-Length: {}\r\n\r\n", data.len()).as_bytes()).unwrap();
        up.write_all(&data).unwrap();
        let mut said = String::new();
        up.read_to_string(&mut said).unwrap();
        assert!(said.starts_with("HTTP/1.1 200"), "{said}");
        let Some(Event::Brought(got, false)) = lock(&told).last().cloned() else { panic!("nothing came") };
        assert!(got.parent() == Some(inbox.as_path()) && std::fs::read(&got).unwrap() == data, "{got:?}");
        assert_eq!((harmless("..%5Csetup.EXE"), harmless("con.mp4"), harmless("x")), ("___setup.exe".into(), "phone con.mp4".into(), "phone x.bin".into()));
        // Files go elsewhere, and Windows knows that they came from outside.
        let mut up = TcpStream::connect((Ipv4Addr::LOCALHOST, p)).unwrap();
        up.write_all(b"POST /k3y/put/paper.html HTTP/1.1\r\nContent-Length: 3\r\n\r\nabc").unwrap();
        up.read_to_string(&mut said).unwrap();
        let paper = inbox.join("files").join("paper.html");
        assert!(std::fs::read(&paper).unwrap() == b"abc" && std::fs::read_to_string(format!("{}:Zone.Identifier", paper.display())).unwrap().contains("ZoneId=3"));
        std::fs::remove_dir_all(&inbox).unwrap();
        assert!(ask(p, "GET /k3y/get/7/a.mp4 HTTP/1.1").0.starts_with("HTTP/1.1 404"), "not ready yet");
        o.state = State::Ready;
        s.change(|all| all[0] = o);
        let (head, body) = ask(p, "GET /k3y/get/7/a.mp4 HTTP/1.1");
        assert!(head.contains("video/mp4") && head.contains("filename*=UTF-8''%D9%85") && body == data);
        assert_eq!(lock(&told).last(), Some(&Event::Sent(7, 1.0)));
        let (head, body) = ask(p, "GET /k3y/view/7 HTTP/1.1\r\nRange: bytes=10-19");
        assert!(head.contains("206") && head.contains("bytes 10-19/700000") && body == data[10..20]);
        let nothing = ["/", "/k3y2/", "/other/list", "/k3y/get/8/a", "/k3y/../Cargo.toml", "/k3y/get/7/a/b", "/k3y/thumb/7", "/k3y/view/3000000000"];
        for bad in nothing {
            assert!(ask(p, &format!("GET {bad} HTTP/1.1")).0.starts_with("HTTP/1.1 404"), "{bad}");
        }
        assert!(ask(p, "POST /k3y/ HTTP/1.1").0.starts_with("HTTP/1.1 405"));
        assert!(ask(p, "POST /other/text HTTP/1.1").0.starts_with("HTTP/1.1 404"));
        drop(s);
        std::thread::sleep(Duration::from_millis(100));
        assert!(TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], p)), Duration::from_millis(400)).is_err());
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn parts_of_a_file() {
        assert_eq!((range("bytes=0-1", 10), range("bytes=4-", 10), range("bytes=-3", 10)), (Some((0, 1)), Some((4, 9)), Some((7, 9))));
        assert_eq!((range("bytes=10-", 10), range("bytes=5-2", 10), range("x", 10), range("bytes=0-", 0)), (None, None, None, None));
    }

    #[test]
    fn keys_and_codes() {
        assert!(key(u64::MAX).len() == 12 && key(1) != key(2));
        let (n, dark) = code("http://192.168.100.100:47010/abcdefghjkmn/");
        assert!((25..=33).contains(&n) && dark.len() == n * n && dark[0]);
    }
}
