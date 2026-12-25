//! The phone in the same Wi-Fi: clips, texts and files in both directions, and the library to look through. The server and its page are in `smc-phone`.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer};
use smc_media::library::{size_text, time_text, Clip};
use smc_phone::{app, code, for_gallery, Event, Item, Offer, Server, State, What, MOST_TEXT, PORTS};
use smc_win::{files, folder, network};

use crate::{model, on_ui, with_app, App, Kind, Link, LinkItem, Phone as Ui, PhoneRow};

/// Copies made for the phone.
const FOLDER: &str = "phone";
/// Where things from the phone go, inside the folder of the clips.
const INBOX: &str = "From my phone";
/// So many of the newest clips can be seen on the phone.
const LIBRARY: usize = 4000;
/// So many copies stay ready, in case the user looks at them again or keeps them.
const COPIES: usize = 6;
/// Looking whether something was copied costs nothing: it is one number.
const CLIPBOARD: Duration = Duration::from_millis(500);
/// The page of the window where both sides write.
pub(crate) const PAGE: i32 = 8;
/// So long the phone can go on after the window was closed.
const REST: Duration = Duration::from_secs(10 * 60);
/// Something sent again comes to the front; the oldest leave.
const MOST: usize = 60;
/// Points for each square of the code.
const SQUARE: usize = 6;
/// The name of a shortcut on iPhones that puts a clip into Photos in one tap. Empty: there is none yet.
const SHORTCUT: &str = "";
/// One clip after the other is made ready, so that a game beside it does not notice.
static ONE: Mutex<()> = Mutex::new(());
/// The clip the phone wants to see now does not wait for those that were sent to it.
static WATCHED: Mutex<()> = Mutex::new(());
static LATEST: AtomicU32 = AtomicU32::new(0);
/// Grows when the app on the phone does not have to be looked for any longer.
static LOOKING: AtomicU32 = AtomicU32::new(0);
/// Monotonic counter so clipboard image pastes within the same second never collide.
static PASTE_SEQ: AtomicU64 = AtomicU64::new(1);
/// So often SMC knocks while the app is not open yet.
const AGAIN: Duration = Duration::from_millis(1500);
/// The ways to the phone, as the window numbers them.
const APP: i32 = 0;
const CAMERA: i32 = 1;

/// Something on its way into an app.
struct Job {
    offer: Offer,
    /// 0 getting ready, 2 on its way, 3 arrived, 4 failed, 5 waits for the app
    state: i32,
    part: f32,
}

#[derive(Default)]
pub(crate) struct Phone {
    server: RefCell<Option<Server>>,
    /// Waits for the permission of the user.
    waiting: RefCell<Vec<Offer>>,
    sent: RefCell<HashMap<u32, f32>>,
    jobs: RefCell<Vec<Job>>,
    next: Cell<u32>,
    /// Which address of this PC is in the code.
    which: Cell<usize>,
    rest: slint::Timer,
    watch: slint::Timer,
    library: slint::Timer,
    clipboard: slint::Timer,
    copied: Cell<u32>,
    /// Where those in the feed come from.
    from: RefCell<HashMap<u32, PathBuf>>,
    pictures: RefCell<HashMap<u32, Image>>,
    /// Feed item IDs whose thumbnail is currently decoding off the UI thread.
    loading_thumbs: RefCell<HashSet<u32>>,
    /// The copies of clips the phone looked at, oldest first.
    copies: RefCell<VecDeque<(u32, PathBuf)>>,
}

pub(crate) fn seconds(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Something a browser may open.
fn is_link(text: &str) -> bool {
    let t = text.trim();
    (t.starts_with("https://") || t.starts_with("http://")) && t.len() > 10 && !t.contains(char::is_whitespace)
}

/// The beginning of a text in one line.
fn beginning(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() > 80 { format!("{}…", line.chars().take(80).collect::<String>()) } else { line }
}

/// For trials: only this PC can reach it, so Windows has nothing to ask.
fn trial() -> bool {
    cfg!(debug_assertions) && std::env::var_os("SMC_PHONE_LOCAL").is_some()
}

fn addresses() -> Vec<Ipv4Addr> {
    if trial() { vec![Ipv4Addr::LOCALHOST] } else { network::addresses() }
}

/// Black on white, with the white edge that cameras want.
fn picture(text: &str) -> Image {
    let (n, dark) = code(text);
    let side = (n + 4) * SQUARE;
    let mut p = SharedPixelBuffer::<Rgba8Pixel>::new(side as u32, side as u32);
    for (i, to) in p.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = ((i % side / SQUARE).wrapping_sub(2), (i / side / SQUARE).wrapping_sub(2));
        let v = if x < n && y < n && dark[y * n + x] { 0 } else { 255 };
        *to = Rgba8Pixel::new(v, v, v, 255);
    }
    Image::from_rgba8(p)
}

impl App {
    fn offer(&self, file: PathBuf, title: String, sub: String, thumb: Option<PathBuf>, what: What) -> Offer {
        let id = self.phone.next.get() + 1;
        self.phone.next.set(id);
        let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let state = if what == What::Video { State::Wait(0.0) } else { State::Ready };
        self.phone.from.borrow_mut().insert(id, file.clone());
        Offer { id, what, mine: false, at: seconds(SystemTime::now()), title, sub, name, text: String::new(), file, thumb, state }
    }

    /// Files of any kind, as they lie on the disk.
    fn offer_file(&self, file: &Path, mine: bool) -> Offer {
        let name = crate::gallery::file_name(file);
        let bytes = file.metadata().map_or(0, |m| m.len());
        let sub = if bytes < 1 << 20 { format!("{} KB", bytes.div_ceil(1024)) } else { size_text(bytes) };
        let picture = smc_media::shots::is_picture(file);
        let what = if picture { What::Picture } else if for_gallery(&name) && !mine { What::Video } else { What::File };
        Offer { mine, ..self.offer(file.to_path_buf(), name, sub, picture.then(|| file.to_path_buf()), what) }
    }

    fn offer_text(&self, text: &str, mine: bool) -> Offer {
        Offer { mine, text: text.into(), ..self.offer(PathBuf::new(), String::new(), String::new(), None, What::Text) }
    }

    pub(crate) fn clips_to_phone(&self, clips: &[Clip]) {
        let list = clips
            .iter()
            .map(|c| {
                let sub = format!("{} · {} · {}", c.name, time_text(c.duration), size_text(c.bytes));
                self.offer(c.path.clone(), c.game.clone(), sub, c.thumb.clone(), What::Video)
            })
            .collect();
        self.to_phone(list);
    }

    pub(crate) fn pictures_to_phone(&self, list: Vec<(PathBuf, String, String, PathBuf)>) {
        let list = list.into_iter().map(|(file, title, sub, thumb)| self.offer(file, title, sub, Some(thumb), What::Picture)).collect();
        self.to_phone(list);
    }

    /// The way the user took the last time.
    fn to_phone(&self, list: Vec<Offer>) {
        let other = self.settings.borrow().phone_other;
        self.ui.global::<Ui>().set_app_address(self.settings.borrow().phone_app.as_str().into());
        if other { self.to_app(list) } else { self.to_camera(list) }
    }

    // ---------------------------------------------------------------------- into an app

    /// Nothing opens if the app is there: the clip just goes.
    fn to_app(&self, list: Vec<Offer>) {
        let ui = self.ui.global::<Ui>();
        ui.set_way(APP);
        ui.set_asks(false);
        ui.set_problem("".into());
        {
            let mut jobs = self.phone.jobs.borrow_mut();
            jobs.retain(|j| !list.iter().any(|n| n.sub == j.offer.sub && n.title == j.offer.title && j.state != 2));
            jobs.splice(0..0, list.into_iter().map(|offer| Job { offer, state: 5, part: 0.0 }));
            jobs.truncate(MOST);
        }
        if self.phone.jobs.borrow().iter().any(|j| j.state == 5) {
            self.find_app(false);
        } else {
            ui.set_open(true); // only to look at it
        }
        self.show_phone_rows();
    }

    /// Knock where the app was, then everywhere, until it opens. `all`: do not trust the old address.
    fn find_app(&self, all: bool) {
        let ui = self.ui.global::<Ui>();
        let mine = LOOKING.fetch_add(1, Relaxed) + 1;
        let known = app::read_address(&ui.get_app_address()).filter(|_| !all);
        ui.set_searching(true);
        std::thread::spawn(move || {
            let mut shown = false;
            while LOOKING.load(Relaxed) == mine {
                if let Some(r) = known.and_then(app::knock).or_else(|| app::search(&addresses())) {
                    return on_ui(move |a| a.app_found(r, mine));
                }
                if !shown {
                    shown = true;
                    on_ui(move |a| {
                        if LOOKING.load(Relaxed) == mine {
                            a.ui.global::<Ui>().set_open(true); // the user has to open the app
                        }
                    });
                }
                std::thread::sleep(AGAIN);
            }
        });
    }

    fn app_found(&self, r: app::Receiver, mine: u32) {
        if LOOKING.load(Relaxed) != mine {
            return;
        }
        LOOKING.fetch_add(1, Relaxed);
        let ui = self.ui.global::<Ui>();
        let at = r.at.to_string();
        ui.set_searching(false);
        ui.set_app_name(r.name.as_str().into());
        ui.set_app_address(at.as_str().into());
        ui.set_problem("".into());
        if self.settings.borrow().phone_app != at {
            self.settings.borrow_mut().phone_app = at;
            self.save();
        }
        let list: Vec<Offer> = {
            let mut jobs = self.phone.jobs.borrow_mut();
            jobs.iter_mut().filter(|j| j.state == 5).map(|j| { j.state = 0; j.offer.clone() }).collect()
        };
        self.show_phone_rows();
        if list.is_empty() {
            return;
        }
        if !ui.get_open() {
            self.toast(Kind::Info, "On its way to your phone", &format!("Into {}", r.name));
        }
        let dir = self.data.join(FOLDER);
        std::thread::spawn(move || {
            let count = list.len();
            let mut bad = None;
            for o in list {
                let id = o.id;
                if let Err(e) = push(&o, r.at, &dir) {
                    on_ui(move |a| a.job(id, 4, 0.0));
                    bad = Some(e);
                }
            }
            on_ui(move |a| a.app_done(count, &r.name, bad));
        });
    }

    fn app_done(&self, count: usize, name: &str, bad: Option<String>) {
        let ui = self.ui.global::<Ui>();
        match bad {
            Some(e) if ui.get_open() => ui.set_problem(format!("{e}. Keep the WiFi Transfer page open on your phone until it is there.").into()),
            Some(e) => self.toast(Kind::Problem, "Not on your phone", &format!("{e}. Keep its WiFi Transfer page open")),
            None => {
                let what = if count == 1 { "It is on your phone".to_string() } else { format!("{count} are on your phone") };
                self.toast(Kind::Done, &what, &format!("In {name}"));
            }
        }
    }

    fn job(&self, id: u32, state: i32, part: f32) {
        if let Some(j) = self.phone.jobs.borrow_mut().iter_mut().find(|j| j.offer.id == id) {
            (j.state, j.part) = (state, part);
        }
        self.show_phone_rows();
    }

    fn pick_way(&self, way: i32) {
        let ui = self.ui.global::<Ui>();
        ui.set_problem("".into());
        if way == ui.get_way() {
            return;
        }
        LOOKING.fetch_add(1, Relaxed);
        ui.set_searching(false);
        if way == CAMERA {
            // What still waits goes the other way.
            let list = {
                let mut jobs = self.phone.jobs.borrow_mut();
                let (wait, rest): (Vec<Job>, Vec<Job>) = std::mem::take(&mut *jobs).into_iter().partition(|j| j.state == 5 || j.state == 4);
                *jobs = rest;
                wait.into_iter().map(|j| j.offer).collect()
            };
            self.settings.borrow_mut().phone_other = false;
            self.save();
            return self.to_camera(list);
        }
        self.settings.borrow_mut().phone_other = true;
        self.save();
        let mut list = self.phone.waiting.take();
        if let Some(s) = &*self.phone.server.borrow() {
            let sent = self.phone.sent.borrow();
            s.change(|all| {
                let (done, rest) = std::mem::take(all).into_iter().partition(|o| sent.get(&o.id).is_some_and(|p| *p >= 1.0));
                *all = done;
                list.extend(rest);
            });
        }
        self.to_app(list);
        if ui.get_app_address().is_empty() || !ui.get_searching() {
            self.find_app(true);
        }
    }

    // ---------------------------------------------------------------------- with the camera

    /// Offer them, and show the code.
    fn to_camera(&self, mut list: Vec<Offer>) {
        let ui = self.ui.global::<Ui>();
        ui.set_way(CAMERA);
        self.phone.rest.stop();
        ui.set_problem("".into());
        // The page is open on the phone: the clip just goes, and nothing has to open here.
        let here = !list.is_empty() && self.phone.server.borrow().as_ref().is_some_and(Server::here);
        if here && !ui.get_open() {
            let what = if list.len() == 1 { list[0].title.clone() } else { format!("{} clips", list.len()) };
            self.toast(Kind::Info, "On its way to your phone", &what);
        } else {
            ui.set_open(true);
            self.watch_phone();
        }
        if !self.settings.borrow().phone_allowed && !trial() {
            self.phone.waiting.borrow_mut().append(&mut list);
            return ui.set_asks(true);
        }
        ui.set_asks(false);
        if !self.start_phone() {
            return;
        }
        self.offer_now(list);
    }

    /// Put them on the page; the phone takes them by itself.
    fn offer_now(&self, list: Vec<Offer>) {
        let videos: Vec<Offer> = list.iter().filter(|o| o.what == What::Video).cloned().collect();
        if let Some(s) = &*self.phone.server.borrow() {
            s.change(|all| {
                // The same one again: only once on the page.
                all.retain(|o| o.what == What::Text || !list.iter().any(|n| n.sub == o.sub && n.title == o.title));
                all.splice(0..0, list);
                all.truncate(MOST);
            });
        }
        self.show_phone();
        if !videos.is_empty() {
            let dir = self.data.join(FOLDER);
            std::thread::spawn(move || videos.into_iter().for_each(|v| prepare(v, &dir)));
        }
    }

    /// Something in the gallery changed; the phone hears of it once, not for every little step.
    pub(crate) fn library_soon(&self) {
        if self.phone.server.borrow().is_some() {
            self.phone.library.start(slint::TimerMode::SingleShot, Duration::from_millis(250), || with_app(App::show_library));
        }
    }

    /// Everything of the gallery, with the user's lists and stars.
    fn show_library(&self) {
        let Some(server) = &*self.phone.server.borrow() else { return };
        let (clips, s) = (self.all_clips(), self.settings.borrow());
        let stars: HashSet<&Path> = s.favorites.iter().map(Path::new).collect();
        let lists: Vec<HashSet<&Path>> = s.lists.iter().map(|l| l.1.iter().map(Path::new).collect()).collect();
        let mut all: Vec<Item> = clips.iter().take(LIBRARY).map(|c| Item {
            game: c.game.clone(),
            name: c.name.clone(),
            at: seconds(c.modified),
            seconds: c.duration,
            bytes: c.bytes,
            star: stars.contains(&*c.path),
            edited: c.badge() == "EDIT",
            lists: lists.iter().enumerate().filter(|(_, l)| l.contains(&*c.path)).map(|(i, _)| i).collect(),
            file: c.path.clone(),
            thumb: c.thumb.clone(),
            picture: false,
        }).collect();
        all.extend(self.shots_for_phone(LIBRARY));
        server.set_library(&s.lists.iter().map(|l| l.0.clone()).collect::<Vec<_>>(), all);
        // A clip that was sent right after it was made had no picture yet.
        let from = self.phone.from.borrow();
        if server.offers().iter().any(|o| o.thumb.is_none() && o.what == What::Video) {
            server.change(|feed| {
                for o in feed.iter_mut().filter(|o| o.thumb.is_none()) {
                    o.thumb = from.get(&o.id).and_then(|f| clips.iter().find(|c| c.path == *f)).and_then(|c| c.thumb.clone());
                }
            });
        }
    }

    /// A copy of this clip that a phone can play. Most take a second, whatever their length.
    fn make_for_phone(&self, id: u32, clip: PathBuf) {
        LATEST.store(id, Relaxed);
        if self.phone.copies.borrow().iter().any(|c| c.0 == id) {
            return;
        }
        let dir = self.data.join(FOLDER);
        let say = move |r: Option<(State, PathBuf)>| {
            on_ui(move |a| {
                if let Some(s) = &*a.phone.server.borrow() {
                    s.prepared(id, r);
                }
            })
        };
        say(Some((State::Wait(0.0), PathBuf::new())));
        std::thread::spawn(move || {
            let _one = WATCHED.lock().unwrap_or_else(|e| e.into_inner());
            if LATEST.load(Relaxed) != id {
                return say(None); // the user went on to another one meanwhile
            }
            let Some(tools) = crate::tools() else { return say(Some((State::Ready, clip))) };
            let _ = std::fs::create_dir_all(&dir);
            let (to, mut told) = (dir.join(format!("{id}.mp4")), 0);
            let made = tools.for_phone(&clip, &to, |p| {
                let now = (p * 20.0) as i32;
                if std::mem::replace(&mut told, now) != now {
                    say(Some((State::Wait(p as f32), PathBuf::new())));
                }
            });
            match made {
                Ok(false) => say(Some((State::Ready, clip))),
                Err(_) => say(Some((State::Bad, PathBuf::new()))),
                Ok(true) => {
                    say(Some((State::Ready, to.clone())));
                    on_ui(move |a| a.copy_made(id, to));
                }
            }
        });
    }

    fn copy_made(&self, id: u32, file: PathBuf) {
        let mut all = self.phone.copies.borrow_mut();
        all.push_back((id, file));
        while all.len() > COPIES {
            let Some((id, file)) = all.pop_front() else { return };
            if let Some(s) = &*self.phone.server.borrow() {
                s.prepared(id, None);
            }
            let _ = std::fs::remove_file(file); // who reads it right now can finish
        }
    }

    pub(crate) fn phone_recording(&self, on: bool) {
        if let Some(s) = &*self.phone.server.borrow() {
            s.set_recording(on);
        }
    }

    /// What is copied here can be taken on the phone, if the user wants that.
    fn look_at_clipboard(&self) {
        let Some(s) = &*self.phone.server.borrow() else { return self.phone.clipboard.stop() };
        if !self.settings.borrow().phone_clip {
            self.phone.copied.set(0);
            return s.set_copied(None);
        }
        let no = files::copied_no();
        if self.phone.copied.replace(no) != no {
            let text = Some(()).filter(|()| !files::copied_is_secret()).and_then(|()| files::paste_text());
            s.set_copied(Some(text.filter(|t| t.len() as u64 <= MOST_TEXT).unwrap_or_default()));
        }
    }

    /// Is the phone there?
    fn watch_phone(&self) {
        self.phone.watch.start(slint::TimerMode::Repeated, Duration::from_millis(700), || {
            with_app(|a| {
                let ui = a.ui.global::<Ui>();
                let here = a.phone.server.borrow().as_ref().map(Server::here);
                ui.set_here(here == Some(true));
                if here.is_none() && !ui.get_open() {
                    a.phone.watch.stop();
                }
            })
        });
    }

    /// `false`: it can not be, and the window says why.
    fn start_phone(&self) -> bool {
        if self.phone.server.borrow().is_some() {
            return true;
        }
        let _ = std::fs::remove_dir_all(self.data.join(FOLDER)); // from the last time
        let key = {
            let s = self.settings.borrow();
            if s.phone_stays && !s.phone_key.is_empty() { s.phone_key.clone() } else { smc_phone::key(crate::studio::random()) }
        };
        if self.settings.borrow().phone_stays && self.settings.borrow().phone_key != key {
            self.settings.borrow_mut().phone_key.clone_from(&key);
            self.save();
        }
        let host = std::env::var("COMPUTERNAME").unwrap_or_default().to_lowercase();
        let p = self.look();
        let setup = smc_phone::Setup {
            key,
            shortcut: SHORTCUT.into(),
            host: if host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') { host } else { String::new() },
            colors: format!(
                "--bg:{};--card:{};--up:{};--ink:{};--dim:{};--go:{};--on:{};",
                p.bg_base.hex(), p.card.hex(), p.bg_elevated.hex(), p.text_primary.hex(), p.text_secondary.hex(), p.accent.hex(), p.accent_text.hex()
            ),
            inbox: PathBuf::from(&self.settings.borrow().clips_dir).join(INBOX),
            pictures: PathBuf::from(&self.settings.borrow().clips_dir).join(smc_media::shots::FOLDER).join(INBOX),
            files: folder::downloads().unwrap_or_else(|| self.data.clone()).join(INBOX),
        };
        let on = if trial() { Ipv4Addr::LOCALHOST } else { Ipv4Addr::UNSPECIFIED };
        let started = Server::start(on, setup, |e| on_ui(move |a| a.phone_says(e)));
        match started {
            Ok(s) => {
                self.phone.server.replace(Some(s));
                self.phone.copies.borrow_mut().clear();
                self.show_library();
                self.phone_recording(self.ui.get_recording());
                self.phone.copied.set(0);
                self.phone.clipboard.start(slint::TimerMode::Repeated, CLIPBOARD, || with_app(App::look_at_clipboard));
                self.watch_phone();
                self.ui.global::<Ui>().set_here(false);
                self.phone.sent.borrow_mut().clear();
                true
            }
            Err(e) => {
                self.ui.global::<Ui>().set_problem(format!("This can not start: {e}").into());
                false
            }
        }
    }

    fn phone_says(&self, e: Event) {
        match e {
            Event::Here => self.ui.global::<Ui>().set_here(true),
            Event::Want(id, clip) => return self.make_for_phone(id, clip),
            Event::Star(file) => return self.star_from_phone(&file),
            Event::List(file, i) => return self.list_from_phone(&file, i),
            Event::Delete(file) => return self.bin_from_phone(&file),
            Event::Do(what) => return self.do_for_phone(&what),
            Event::Open(link) => {
                if is_link(&link) && files::open(Path::new(link.trim())) {
                    self.hide_window(); // it would cover the browser
                }
                return;
            }
            Event::Text(text) => {
                let copied = files::copy_text(&text).is_ok();
                self.phone.copied.set(files::copied_no());
                self.offer_now(vec![self.offer_text(&text, true)]);
                let what = beginning(&text);
                return self.tell(Kind::Done, if copied { "From your phone · press Ctrl+V" } else { "From your phone" }, &what);
            }
            Event::Brought(file, pasted) => {
                let name = crate::gallery::file_name(&file);
                let ready = pasted && files::copy(&[&file]).is_ok();
                if ready {
                    self.phone.copied.set(files::copied_no());
                }
                self.offer_now(vec![self.offer_file(&file, true)]);
                self.tell(Kind::Done, if ready { "From your phone · press Ctrl+V" } else { "From your phone" }, &name);
                if for_gallery(&name) {
                    self.find_clips();
                    self.find_shots();
                }
            }
            Event::Sent(id, part) => {
                let old = self.phone.sent.borrow_mut().insert(id, part);
                // Nobody looks at this window while the phone is in the hand.
                let looks = self.ui.global::<Ui>().get_open() || self.ui.get_page() == PAGE;
                if part >= 1.0 && old != Some(1.0) && !looks {
                    self.toast(Kind::Done, "On your phone", "");
                }
            }
        }
        self.show_phone_rows();
    }

    fn show_phone(&self) {
        let ui = self.ui.global::<Ui>();
        ui.set_stays(self.settings.borrow().phone_stays);
        let all = addresses();
        ui.set_more(all.len() > 1);
        let ip = all.get(self.phone.which.get() % all.len().max(1));
        match (&*self.phone.server.borrow(), ip) {
            (Some(s), Some(ip)) => {
                let at = s.address(*ip);
                if ui.get_address() != at.as_str() {
                    ui.set_qr(picture(&at));
                    ui.set_address(at.into());
                }
            }
            (_, None) => ui.set_problem("This PC is in no network. Connect it to the same router as your phone.".into()),
            _ => {}
        }
        self.show_phone_rows();
    }

    /// The page with everything both sides sent.
    pub(crate) fn show_link(&self) {
        let ui = self.ui.global::<Link>();
        ui.set_copies(self.settings.borrow().phone_clip);
        let server = self.phone.server.borrow();
        ui.set_ready(server.is_some() && self.settings.borrow().phone_stays);
        let feed = server.as_ref().map(Server::offers).unwrap_or_default();
        let sent = self.phone.sent.borrow();
        let mut pictures = self.phone.pictures.borrow_mut();
        pictures.retain(|id, _| feed.iter().any(|o| o.id == *id));
        let mut loading = self.phone.loading_thumbs.borrow_mut();
        loading.retain(|id| feed.iter().any(|o| o.id == *id));
        let mut to_decode: Vec<(u32, PathBuf)> = vec![];
        ui.set_feed(model(feed.into_iter().map(|o| {
            if let Some(t) = o.thumb.as_ref().filter(|_| !pictures.contains_key(&o.id) && loading.insert(o.id)) {
                to_decode.push((o.id, t.clone()));
            }
            let picture = pictures.get(&o.id).cloned().unwrap_or_default();
            let part = sent.get(&o.id).copied().unwrap_or(0.0);
            let state = match o.state {
                _ if o.mine || o.what == What::Text => 0,
                State::Wait(_) => 1,
                State::Bad => 4,
                State::Ready if part >= 1.0 => 3,
                State::Ready if part > 0.0 => 2,
                State::Ready => 0,
            };
            LinkItem {
                id: o.id as i32,
                kind: o.what as i32,
                mine: o.mine,
                link: is_link(&o.text),
                title: if o.what == What::Text { o.text.chars().take(600).collect::<String>().into() } else { o.title.into() },
                sub: o.sub.into(),
                time: crate::gallery::when(UNIX_EPOCH + Duration::from_secs(o.at)).into(),
                state,
                part: if let State::Wait(p) = o.state { p } else { part },
                has_picture: picture.size().width > 0,
                picture,
            }
        })));
        drop(loading);
        drop(pictures);
        if !to_decode.is_empty() {
            std::thread::spawn(move || {
                for (id, path) in to_decode {
                    let decoded = smc_win::capture::Picture::open(&path, (240, 240)).ok();
                    on_ui(move |a| {
                        a.phone.loading_thumbs.borrow_mut().remove(&id);
                        let img = decoded.map(|p| crate::pick::image(&p, 256)).unwrap_or_default();
                        a.phone.pictures.borrow_mut().insert(id, img);
                        a.show_link();
                    });
                }
            });
        }
    }

    fn feed_item(&self, id: i32) -> Option<Offer> {
        self.phone.server.borrow().as_ref()?.offers().into_iter().find(|o| o.id as i32 == id)
    }

    /// To the page on the phone, without any window in between.
    fn send_files(&self, list: &[PathBuf]) {
        let files: Vec<Offer> = list.iter().filter(|f| f.is_file()).map(|f| self.offer_file(f, false)).collect();
        if files.is_empty() && !list.is_empty() {
            return self.toast(Kind::Problem, "Not sent", "Folders can not go as they are. Choose the files in them");
        }
        self.offer_now(files);
    }

    /// Files, or a picture that has no file yet. False if something else was copied.
    fn send_pasted(&self) -> bool {
        let list = files::paste_files();
        if !list.is_empty() {
            self.send_files(&list);
            return true;
        }
        let Some((data, kind)) = files::paste_picture() else { return false };
        let dir = self.data.join(FOLDER);
        let now = smc_win::screen::local(SystemTime::now());
        let seq = PASTE_SEQ.fetch_add(1, Relaxed);
        let name = format!("Picture {:02}-{:02}-{:02}-{seq}", now.hour, now.minute, now.second);
        std::thread::spawn(move || {
            let (raw, png) = (dir.join(format!("{name}.{kind}")), dir.join(format!("{name}.png")));
            let done = std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&raw, data)).is_ok()
                && (raw == png || smc_win::capture::Picture::open(&raw, (u32::MAX, u32::MAX)).and_then(|p| p.save(&png)).is_ok());
            if raw != png {
                let _ = std::fs::remove_file(raw);
            }
            on_ui(move |a| if done { a.send_files(&[png]) } else { a.toast(Kind::Problem, "Not sent", "This picture can not be read") });
        });
        true
    }

    fn send_copied(&self) {
        if self.send_pasted() {
            return;
        }
        match files::paste_text().filter(|t| !t.trim().is_empty()) {
            Some(t) if t.len() as u64 <= MOST_TEXT => self.offer_now(vec![self.offer_text(&t, false)]),
            Some(_) => self.toast(Kind::Problem, "Not sent", "This text is too long"),
            None => self.toast(Kind::Info, "Nothing is copied", "Copy a text, a picture or files, then press this again"),
        }
    }

    fn connect_link(&self) {
        let ui = self.ui.global::<Link>();
        ui.on_send(|t| {
            with_app(|a| {
                if !t.trim().is_empty() && t.len() as u64 <= MOST_TEXT {
                    a.offer_now(vec![a.offer_text(&t, false)]);
                }
            })
        });
        ui.on_send_copied(|| with_app(App::send_copied));
        ui.on_paste(|| {
            let mut did = false;
            with_app(|a| did = a.send_pasted());
            did
        });
        ui.on_pick_files(|| {
            with_app(|a| {
                a.dialog_open(true);
                let opened = folder::pick_files(|list| {
                    on_ui(move |a| {
                        a.dialog_open(false);
                        a.send_files(&list);
                    })
                });
                if opened.is_err() {
                    a.dialog_open(false);
                }
            })
        });
        ui.on_copy(|id| {
            with_app(|a| {
                let Some(o) = a.feed_item(id) else { return };
                let done = if o.what == What::Text { files::copy_text(&o.text) } else { files::copy(&[&o.file]) };
                match done {
                    Ok(()) => a.toast(Kind::Done, "Copied", "Press Ctrl+V anywhere"),
                    Err(e) => a.toast(Kind::Problem, "Not copied", &e.message()),
                }
            })
        });
        ui.on_open(|id| {
            with_app(|a| {
                let Some(o) = a.feed_item(id) else { return };
                if o.what == What::Text {
                    if is_link(&o.text) && files::open(Path::new(o.text.trim())) {
                        a.hide_window();
                    }
                } else if files::show_in_explorer(a.phone.from.borrow().get(&o.id).unwrap_or(&o.file)).is_ok() {
                    a.hide_window(); // a file from outside is shown, never started
                }
            })
        });
        ui.on_remove(|id| {
            with_app(|a| {
                if let Some(s) = &*a.phone.server.borrow() {
                    s.change(|all| all.retain(|o| o.id as i32 != id));
                }
                a.show_phone_rows();
            })
        });
        ui.on_switch_copies(|| {
            with_app(|a| {
                {
                    let s = &mut *a.settings.borrow_mut();
                    s.phone_clip = !s.phone_clip;
                }
                a.save();
                a.look_at_clipboard();
                a.show_link();
            })
        });
    }

    fn show_phone_rows(&self) {
        self.show_link();
        if self.ui.global::<Ui>().get_way() == APP {
            return self.ui.global::<Ui>().set_rows(model(self.phone.jobs.borrow().iter().map(|j| PhoneRow {
                id: j.offer.id as i32,
                name: j.offer.title.as_str().into(),
                sub: j.offer.sub.as_str().into(),
                state: j.state,
                part: j.part,
            })));
        }
        let sent = self.phone.sent.borrow();
        let all = self.phone.server.borrow().as_ref().map(Server::offers).unwrap_or_default();
        self.ui.global::<Ui>().set_rows(model(all.into_iter().filter(|o| !o.mine && o.what != What::Text).map(|o| {
            let (state, part) = match (&o.state, sent.get(&o.id)) {
                (State::Wait(p), _) => (0, *p),
                (State::Bad, _) => (4, 0.0),
                (_, Some(p)) if *p >= 1.0 => (3, 1.0),
                (_, Some(p)) => (2, *p),
                _ => (1, 0.0),
            };
            PhoneRow { id: o.id as i32, name: o.title.into(), sub: o.sub.into(), state, part }
        })));
    }

    /// The copy for the phone is there, or a part of it.
    fn phone_ready(&self, id: u32, state: State, file: Option<PathBuf>) {
        if let Some(s) = &*self.phone.server.borrow() {
            s.change(|all| {
                if let Some(o) = all.iter_mut().find(|o| o.id == id) {
                    o.state = state;
                    if let Some(f) = file {
                        o.name = PathBuf::from(&o.name).with_extension("mp4").to_string_lossy().into_owned();
                        o.file = f;
                    }
                }
            });
        }
        self.show_phone_rows();
    }

    fn end_phone(&self) {
        self.phone.server.take();
        self.phone.copies.borrow_mut().clear();
        self.show_link();
        let _ = std::fs::remove_dir_all(self.data.join(FOLDER));
    }

    /// With SMC, if the user wants the phone to come in at any time.
    pub(crate) fn wait_for_phone(&self) {
        let wanted = { let s = self.settings.borrow(); s.phone_stays && s.phone_allowed };
        if wanted {
            self.start_phone();
        }
        self.show_link();
    }

    fn close_phone(&self) {
        let ui = self.ui.global::<Ui>();
        ui.set_open(false);
        if ui.get_searching() {
            // The app never opened: nothing goes out later, when nobody expects it.
            LOOKING.fetch_add(1, Relaxed);
            ui.set_searching(false);
            self.phone.jobs.borrow_mut().retain(|j| j.state != 5);
        }
        self.phone.waiting.borrow_mut().clear();
        if !self.settings.borrow().phone_stays {
            // The phone may still be in the middle of it.
            self.phone.rest.start(slint::TimerMode::SingleShot, REST, || with_app(App::end_phone));
        }
    }

    /// Who connects a phone to send things both ways wants it there tomorrow as well, under the same address.
    fn keep_phone(&self) {
        if self.settings.borrow().phone_stays {
            return;
        }
        if self.phone.server.borrow().is_some() {
            let at = self.ui.global::<Ui>().get_address();
            self.settings.borrow_mut().phone_key = at.trim_end_matches('/').rsplit('/').next().unwrap_or_default().into();
        }
        self.settings.borrow_mut().phone_stays = true;
        self.save();
    }

    fn let_phone_in(&self) {
        self.ui.global::<Ui>().set_asking(true);
        std::thread::spawn(|| {
            let ports = format!("{}-{}", PORTS.start(), PORTS.end());
            let done = std::env::current_exe().is_ok_and(|me| network::let_in(&me, &ports));
            on_ui(move |a| {
                let ui = a.ui.global::<Ui>();
                ui.set_asking(false);
                if !done {
                    return ui.set_problem("Windows did not allow it. Press the button again, then Yes.".into());
                }
                // From now on it is like an app: always there, under the same address.
                a.settings.borrow_mut().phone_allowed = true;
                a.settings.borrow_mut().phone_stays = true;
                a.save();
                let list = a.phone.waiting.take();
                a.to_camera(list);
            });
        });
    }

    pub(crate) fn connect_phone(&self) {
        self.connect_link();
        let ui = self.ui.global::<Ui>();
        ui.on_show(|| {
            with_app(|a| {
                a.keep_phone();
                a.to_camera(vec![]);
            })
        });
        ui.on_allow(|| with_app(App::let_phone_in));
        ui.on_pick_way(|w| with_app(|a| a.pick_way(w)));
        ui.on_find_app(|| with_app(|a| a.find_app(true)));
        ui.on_app_typed(|t| {
            with_app(|a| {
                let ui = a.ui.global::<Ui>();
                match app::read_address(&t) {
                    Some(at) => {
                        ui.set_problem("".into());
                        ui.set_app_address(at.to_string().into());
                        a.find_app(false);
                    }
                    None => ui.set_problem("That is not an address. It looks like 192.168.1.5:5050, and stands on your phone.".into()),
                }
            })
        });
        ui.on_close(|| with_app(App::close_phone));
        ui.on_keep(|| {
            with_app(|a| {
                let key = a.ui.global::<Ui>().get_address().trim_end_matches('/').rsplit('/').next().unwrap_or_default().to_string();
                {
                    let s = &mut *a.settings.borrow_mut();
                    s.phone_stays = !s.phone_stays;
                    s.phone_key = if s.phone_stays { key } else { String::new() };
                }
                a.save();
                a.show_phone();
                a.show_link();
            })
        });
        ui.on_other(|| {
            with_app(|a| {
                a.phone.which.set(a.phone.which.get() + 1);
                a.show_phone();
            })
        });
        ui.on_copy(|| {
            with_app(|a| match files::copy_text(&a.ui.global::<Ui>().get_address()) {
                Ok(()) => a.toast(Kind::Done, "Address copied", ""),
                Err(e) => a.toast(Kind::Problem, "Not copied", &e.message()),
            })
        });
        ui.on_remove(|id| {
            with_app(|a| {
                if let Some(s) = &*a.phone.server.borrow() {
                    s.change(|all| all.retain(|o| o.id as i32 != id));
                }
                a.phone.jobs.borrow_mut().retain(|j| j.offer.id as i32 != id);
                a.show_phone_rows();
            })
        });
    }
}

/// Make one ready and put it into the app.
fn push(o: &Offer, to: std::net::SocketAddrV4, dir: &std::path::Path) -> Result<(), String> {
    let id = o.id;
    let tell = |state: i32, part: f32, told: &mut i32| {
        let now = state * 1000 + (part * 50.0) as i32;
        if now != *told {
            *told = now;
            on_ui(move |a| a.job(id, state, part));
        }
    };
    let (mut told, mut file, mut name) = (-1, o.file.clone(), o.name.clone());
    if let Some(tools) = crate::tools().filter(|_| o.what == What::Video) {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let _ = std::fs::create_dir_all(dir);
        let made = dir.join(format!("{id}.mp4"));
        match tools.for_phone(&o.file, &made, |p| tell(0, p as f32, &mut told)) {
            Ok(true) => {
                file = made;
                name = PathBuf::from(&name).with_extension("mp4").to_string_lossy().into_owned();
            }
            Ok(false) => {}
            Err(_) => return Err("This clip could not be prepared".into()),
        }
    }
    tell(2, 0.0, &mut told);
    let sent = app::send(to, &file, &name, |p| {
        tell(2, p, &mut told);
        true
    });
    if file != o.file {
        let _ = std::fs::remove_file(&file);
    }
    sent.map_err(|e| match e.kind() {
        std::io::ErrorKind::Other => format!("{e}"),
        _ => "The way to the phone broke".to_string(),
    })?;
    tell(3, 1.0, &mut told);
    Ok(())
}

/// Phones know one sound track and not every kind of picture.
fn prepare(o: Offer, dir: &std::path::Path) {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let id = o.id;
    let Some(tools) = crate::tools() else {
        return on_ui(move |a| a.phone_ready(id, State::Ready, None)); // better with one track than not at all
    };
    let _ = std::fs::create_dir_all(dir);
    let (to, mut told) = (dir.join(format!("{id}.mp4")), 0);
    let made = tools.for_phone(&o.file, &to, |p| {
        let now = (p * 50.0) as i32;
        if now != told {
            told = now;
            on_ui(move |a| a.phone_ready(id, State::Wait(p as f32), None));
        }
    });
    on_ui(move |a| match made {
        Ok(new) => a.phone_ready(id, State::Ready, new.then_some(to)),
        Err(_) => a.phone_ready(id, State::Bad, None),
    });
}
