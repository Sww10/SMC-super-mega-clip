//! The screenshots in the gallery. How one is taken is in `pick`.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::{Duration, Instant, SystemTime};

use slint::{ComponentHandle, Image, Model, SharedString};
use smc_media::library::size_text;
use smc_media::shots::{beside, is_own, one, scan, Places, Shot};
use smc_win::capture::Picture;
use smc_win::{files, screen, watch::Watch};

use crate::draft::{shot_keys, shown};
use crate::gallery::{when, MONTHS};
use crate::pick::image;
use crate::{model, on_ui, with_app, App, Kind, Press, ShotAlbum, ShotRow, ShotTile, Shots};

/// The page of the window.
pub(crate) const PAGE: i32 = 6;
/// Folder for the small pictures of the page.
const THUMBS: &str = "shots";
const THUMB: (u32, u32) = (480, 480);
/// So many of them stay in memory.
const KEEP: usize = 200;
/// How high a row of pictures is at each size, the room between them, and the title of a day.
const SIZES: [f32; 4] = [96.0, 150.0, 220.0, 330.0];
const GAP: f32 = 4.0;
const HEAD: f32 = 40.0;
/// So many are beside the one that is open, on each side.
const STRIP: usize = 12;
const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
/// So many pictures stay ready in their full size, for going left and right.
const READY: usize = 7;
/// Grows whenever another one is looked at, so that reading for the old one ends.
static LOOK: AtomicU32 = AtomicU32::new(0);
/// Number of the newest search; older ones end.
static SEARCH: AtomicU32 = AtomicU32::new(0);
/// While small pictures are made the page shows the new ones this often.
const SHOW_NEW: Duration = Duration::from_millis(900);

#[derive(Default)]
pub(crate) struct Page {
    all: RefCell<Vec<Shot>>,
    /// Those of the chosen game, newest first.
    shown: RefCell<Vec<Shot>>,
    game: RefCell<String>,
    /// Opened from outside: the pictures of that folder, until the picture is closed.
    guests: RefCell<Vec<Shot>>,
    chosen: RefCell<HashSet<PathBuf>>,
    /// How wide the page is.
    width: Cell<f32>,
    thumbs: RefCell<HashMap<PathBuf, Image>>,
    /// The small pictures that are there.
    made: RefCell<HashSet<PathBuf>>,
    /// Looks at these folders for new pictures.
    watch: RefCell<Option<(Vec<PathBuf>, Watch)>>,
    /// The one of which every point was read.
    whole: RefCell<PathBuf>,
    /// The one that is open and those beside it, as big as they are seen.
    ready: RefCell<Vec<(PathBuf, Image)>>,
    /// For the picture that is seen in full.
    room: Cell<(f32, f32)>,
    /// 0 newest, 1 oldest, 2 largest first.
    sort: Cell<i32>,
}

fn thumb_of(data: &Path, s: &Shot) -> PathBuf {
    let mut h = DefaultHasher::new();
    (&s.path, s.modified, s.bytes).hash(&mut h);
    data.join(THUMBS).join(format!("{:016x}.jpg", h.finish()))
}

/// With the number of their pictures, the one with the most first.
fn games(all: &[Shot]) -> Vec<(String, usize)> {
    let mut count: HashMap<&str, usize> = HashMap::new();
    all.iter().for_each(|s| *count.entry(&s.game).or_default() += 1);
    let mut v: Vec<_> = count.into_iter().map(|(g, n)| (g.to_string(), n)).collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    v
}

/// The games of some pictures: "Cuphead, Desktop, Roblox +2".
fn games_of(list: &[Shot]) -> String {
    let all: Vec<String> = games(list).into_iter().map(|g| g.0).collect();
    let more = if all.len() > 3 { format!(" +{}", all.len() - 3) } else { String::new() };
    all.iter().take(3).map(String::as_str).collect::<Vec<_>>().join(", ") + &more
}

/// Pictures next to each other, all of one height, that fill the width together. The last row of a day
/// may stay shorter. Gives for each row its height and the width of every picture.
fn fill(shapes: &[f32], width: f32, high: f32) -> Vec<(f32, Vec<f32>)> {
    let (mut rows, mut row, mut sum) = (vec![], vec![], 0.0);
    for s in shapes {
        row.push(*s);
        sum += s;
        let room = width - GAP * (row.len() - 1) as f32;
        if sum * high >= room {
            let h = room / sum;
            rows.push((h, std::mem::take(&mut row).into_iter().map(|s: f32| s * h).collect()));
            sum = 0.0;
        }
    }
    if !row.is_empty() {
        rows.push((high, row.into_iter().map(|s| s * high).collect()));
    }
    rows
}

/// "Today", "Yesterday", "Saturday, December 12", with the year if it is another one.
fn day_name(at: SystemTime, now: SystemTime) -> String {
    let (t, n, y) = (screen::local(at), screen::local(now), screen::local(now - Duration::from_secs(86400)));
    let is = |d: &screen::Local| (t.year, t.month, t.day) == (d.year, d.month, d.day);
    if is(&n) {
        return "Today".into();
    } else if is(&y) {
        return "Yesterday".into();
    }
    // The day of the week, after Sakamoto.
    let (m, year) = (t.month as usize, t.year as usize - usize::from(t.month < 3));
    let week = (year + year / 4 - year / 100 + year / 400 + [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4][m - 1] + t.day as usize) % 7;
    let year = if t.year == n.year { String::new() } else { format!(" {}", t.year) };
    format!("{}, {} {}{year}", DAYS[week], MONTHS[m - 1], t.day)
}

fn pictures(n: usize) -> String {
    if n == 1 { "1 picture".into() } else { format!("{n} pictures") }
}

impl App {
    /// A new picture is there.
    pub(crate) fn shot_saved(&self, file: &Path, game: &str, copied: bool) {
        if self.settings.borrow().ui_sounds {
            smc_win::sound::saved();
        }
        let how = match (copied, self.settings.borrow().copy_shots) {
            (true, _) => "press Ctrl+V to send it",
            (_, true) => "it could not be copied",
            _ => "it is in Pictures",
        };
        self.tell_about(Kind::Done, "Screenshot saved", &format!("{game} · {how}"), Some(file));
        self.find_shots();
    }

    /// In the clips folder, and in those that were the clips folder before.
    fn shot_dirs(&self) -> Vec<PathBuf> {
        let s = self.settings.borrow();
        std::iter::once(&s.clips_dir).chain(&s.library_folders).map(PathBuf::from).collect()
    }

    /// Everything that belongs on the page.
    fn scan_shots(&self) -> impl FnOnce() -> Vec<Shot> + Send + 'static {
        let dirs = self.shot_dirs();
        let s = self.settings.borrow();
        let paths = |l: &[String]| l.iter().map(PathBuf::from).collect::<Vec<_>>();
        let pc = if s.find_pictures { smc_win::folder::pictures() } else { vec![] };
        let places = Places { clips: dirs, folders: paths(&s.picture_folders), files: paths(&s.added_pictures), pc };
        move || scan(&places)
    }

    /// New pictures are seen at once in every folder that belongs to the page.
    fn watch_pictures(&self) {
        let dirs: Vec<PathBuf> = {
            let s = self.settings.borrow();
            let own = PathBuf::from(&s.clips_dir).join(smc_media::shots::FOLDER);
            let pc = if s.find_pictures { smc_win::folder::pictures() } else { vec![] };
            std::iter::once(own).chain(s.picture_folders.iter().map(PathBuf::from)).chain(pc).filter(|d| d.is_dir()).collect()
        };
        if !self.is_real() || self.shots.watch.borrow().as_ref().is_some_and(|w| w.0 == dirs) {
            return;
        }
        let watch = Watch::start(dirs.clone(), || on_ui(App::find_shots)).ok();
        // The old one is waited for, which takes no time, but not while the cell is in use.
        drop(self.shots.watch.replace(watch.map(|w| (dirs, w))));
    }

    /// The switch in the settings and in the menu of the page.
    fn switch_finding(&self) {
        let on = !self.settings.borrow().find_pictures;
        self.change(|s| s.find_pictures = on);
        if on {
            self.toast(Kind::Done, "Looking for your pictures", "Downloads, Pictures, screenshots of Windows and the desktop. New ones appear by themselves");
        }
        self.find_shots();
    }

    /// The newest screenshot or picture.
    pub(crate) fn with_last_shot(&self, f: impl FnOnce(&App, Shot)) {
        let last = self.shots.all.borrow().first().cloned();
        match last {
            Some(s) => f(self, s),
            None => self.tell(Kind::Info, "No pictures yet", ""),
        }
    }

    /// The newest of both kinds goes to the phone.
    pub(crate) fn last_to_phone(&self) {
        let (clip, shot) = (self.newest_clip(), self.shots.all.borrow().first().cloned());
        if clip.is_none() && shot.is_none() {
            return self.tell(Kind::Info, "Nothing to send yet", "");
        }
        if !self.ui.window().is_visible() {
            self.show_window();
        }
        match (clip, shot) {
            (Some(c), s) if s.as_ref().is_none_or(|s| c.modified >= s.modified) => self.clips_to_phone(&[c]),
            (_, Some(s)) => self.shots_to_phone(vec![s]),
            _ => {}
        }
    }

    fn shots_to_phone(&self, list: Vec<Shot>) {
        let list = list.into_iter().map(|s| {
            let sub = format!("{} · {} × {}", when(s.modified), s.size.0, s.size.1);
            (s.path.clone(), s.game.clone(), sub, thumb_of(&self.data, &s))
        });
        self.pictures_to_phone(list.collect());
    }

    /// A picture from anywhere on this PC, with the others of its folder to the left and right.
    pub(crate) fn view_file(&self, file: &Path) {
        if self.shots.all.borrow().iter().any(|s| s.path == file) {
            return self.open_shot(file);
        }
        let Some(one) = one(file) else {
            return self.toast(Kind::Problem, "This picture can not be opened", &file.to_string_lossy());
        };
        if !self.ui.window().is_visible() {
            self.show_window();
        }
        self.ui.global::<Shots>().set_viewing(-1);
        self.open_page(PAGE);
        self.shots.guests.replace(vec![one]);
        self.show_shots();
        self.view_shot(0);
        let (file, data) = (file.to_path_buf(), self.data.clone());
        std::thread::spawn(move || {
            let all = beside(&file);
            let Some(at) = all.iter().position(|s| s.path == file) else { return };
            let near: Vec<Shot> = all[at.saturating_sub(STRIP * 3)..(at + STRIP * 3).min(all.len())].to_vec();
            let still = move |a: &App| a.shots.guests.borrow().iter().any(|s| s.path == file);
            let check = still.clone();
            on_ui(move |a| {
                if check(a) {
                    a.shots.guests.replace(all);
                    a.show_shots();
                    a.view_shot(a.ui.global::<Shots>().get_viewing());
                }
            });
            let _ = std::fs::create_dir_all(data.join(THUMBS));
            for s in near {
                let to = thumb_of(&data, &s);
                if !to.is_file() {
                    let _ = Picture::open(&s.path, THUMB).and_then(|p| p.save(&to));
                }
            }
            on_ui(move |a| if still(a) { a.show_strip() });
        });
    }

    /// Keep what is only looked at now, or what was chosen. Nothing is moved or copied.
    fn add_pictures(&self, list: Vec<PathBuf>) {
        let new: Vec<PathBuf> = {
            let all = self.shots.all.borrow();
            list.into_iter().filter(|p| smc_media::shots::is_picture(p) && !all.iter().any(|s| s.path == *p)).collect()
        };
        if new.is_empty() {
            return self.toast(Kind::Info, "Nothing new", "SMC takes png, jpg, webp and bmp, and these are here already or of another kind");
        }
        self.settings.borrow_mut().added_pictures.extend(new.iter().map(|p| p.to_string_lossy().into_owned()));
        self.save();
        self.ui.global::<Shots>().set_guest(false);
        self.toast(Kind::Done, &format!("{} added", pictures(new.len())), "You find them by the name of their folder");
        self.find_shots();
    }

    fn add_picture_folder(&self, dir: PathBuf) {
        let name = dir.to_string_lossy().into_owned();
        if is_own(&dir, &self.shot_dirs()) {
            return self.toast(Kind::Info, "These are here already", "SMC keeps its own screenshots in this folder");
        }
        if !self.settings.borrow().picture_folders.contains(&name) {
            self.settings.borrow_mut().picture_folders.push(name.clone());
            self.save();
        }
        self.toast(Kind::Done, "Folder added", &name);
        self.show_prefs();
        self.find_shots();
    }

    /// The newest ones, for the phone.
    pub(crate) fn shots_for_phone(&self, most: usize) -> Vec<smc_phone::Item> {
        let stars: HashSet<PathBuf> = self.settings.borrow().favorites.iter().map(PathBuf::from).collect();
        self.shots.all.borrow().iter().take(most).map(|s| smc_phone::Item {
            game: s.game.clone(),
            name: s.name.clone(),
            at: crate::phone::seconds(s.modified),
            bytes: s.bytes,
            star: stars.contains(&s.path),
            thumb: Some(thumb_of(&self.data, s)).filter(|t| t.is_file()),
            file: s.path.clone(),
            picture: true,
            ..Default::default()
        }).collect()
    }

    /// Look for screenshots in the background; their small pictures follow.
    pub(crate) fn find_shots(&self) {
        self.watch_pictures();
        let mine = SEARCH.fetch_add(1, Relaxed) + 1;
        let newest = move || SEARCH.load(Relaxed) == mine;
        let (look, data) = (self.scan_shots(), self.data.clone());
        std::thread::spawn(move || {
            let all = look();
            if !newest() {
                return;
            }
            let dir = data.join(THUMBS);
            let keep: Vec<PathBuf> = all.iter().map(|s| thumb_of(&data, s)).collect();
            let (made, old): (HashSet<PathBuf>, Vec<PathBuf>) = {
                let keep: HashSet<&PathBuf> = keep.iter().collect();
                let there = dir.read_dir().into_iter().flatten().flatten().map(|f| f.path());
                let (a, b): (Vec<PathBuf>, Vec<PathBuf>) = there.partition(|f| keep.contains(f));
                (a.into_iter().collect(), b)
            };
            let new: Vec<(&Shot, &PathBuf)> = all.iter().zip(&keep).filter(|(_, t)| !made.contains(*t)).collect();
            let (list, there) = (all.clone(), made.clone());
            on_ui(move |a| {
                if newest() {
                    a.shots.made.replace(there);
                    // Nothing moves on the page if nothing is new.
                    if *a.shots.all.borrow() != list || a.ui.global::<Shots>().get_count() != list.len() as i32 {
                        a.shots.all.replace(list);
                    }
                    a.show_shots();
                }
            });
            for f in old {
                let _ = std::fs::remove_file(f);
            }
            if new.is_empty() {
                return;
            }
            let mut fresh: Vec<PathBuf> = vec![];
            let mut told = Instant::now();
            let show = |fresh: &mut Vec<PathBuf>| {
                let fresh = std::mem::take(fresh);
                on_ui(move |a| {
                    a.shots.made.borrow_mut().extend(fresh);
                    a.show_shots();
                })
            };
            let _ = std::fs::create_dir_all(&dir);
            for (i, (s, to)) in new.iter().enumerate() {
                if !newest() {
                    break; // the newer one goes on with the rest
                }
                let made = Picture::open(&s.path, THUMB).and_then(|p| p.save(to)).is_ok();
                if i == 0 && made {
                    let (shot, thumb) = (s.path.clone(), to.to_path_buf());
                    on_ui(move |a| a.picture_for_shot(&shot, thumb));
                }
                if made {
                    fresh.push(to.to_path_buf());
                }
                if told.elapsed() > SHOW_NEW {
                    show(&mut fresh);
                    told = Instant::now();
                }
            }
            show(&mut fresh);
        });
    }

    /// The page got another width.
    pub(crate) fn shots_width(&self, width: f32) {
        if self.shots.width.replace(width) != width {
            self.show_shots();
        }
    }

    pub(crate) fn show_shots(&self) {
        self.library_soon();
        let ui = self.ui.global::<Shots>();
        let all = self.shots.all.borrow();
        let sum = size_text(all.iter().map(|s| s.bytes).sum());
        ui.set_summary(if all.is_empty() { "No screenshots yet".into() } else { format!("{} · {sum}", pictures(all.len())).into() });
        let games = games(&all);
        let mut game = self.shots.game.borrow_mut();
        if !games.iter().any(|g| g.0 == *game) {
            game.clear();
        }
        ui.set_game(game.as_str().into());
        let made = self.shots.made.borrow();
        let foreign = !self.shots.guests.borrow().is_empty();
        let has_thumb = |s: &Shot| {
            let t = thumb_of(&self.data, s);
            made.contains(&t) || (foreign && t.is_file())
        };
        ui.set_albums(model(games.iter().filter_map(|(g, n)| {
            let cover = all.iter().position(|s| s.game == *g)?;
            Some(ShotAlbum { name: g.into(), count: pictures(*n).into(), cover: cover as i32, has_cover: has_thumb(&all[cover]) })
        })));
        ui.set_games(model(
            std::iter::once(format!("All Games ({})", all.len())).chain(games.iter().map(|(g, n)| format!("{g} ({n})"))).map(SharedString::from),
        ));
        // The one that is open may have another number afterwards.
        let open = self.shot(ui.get_viewing()).map(|s| s.path);
        let favorites: HashSet<PathBuf> = self.settings.borrow().favorites.iter().map(PathBuf::from).collect();
        let only = ui.get_tab() == 1 && game.is_empty();
        let mut shown: Vec<Shot> =
            all.iter().filter(|s| if only { favorites.contains(&s.path) } else { game.is_empty() || s.game == *game }).cloned().collect();
        let guests = self.shots.guests.borrow();
        if !guests.is_empty() {
            shown.clone_from(&guests);
        }
        match self.shots.sort.get() {
            _ if !guests.is_empty() => {}
            1 => shown.reverse(),
            2 => shown.sort_by_key(|s| std::cmp::Reverse(s.bytes)),
            _ => {}
        }
        ui.set_sort(self.shots.sort.get());
        ui.set_count(all.len() as i32);
        ui.set_about(pictures(shown.len()).into());
        let at = open.and_then(|p| shown.iter().position(|s| s.path == p));
        let mut chosen = self.shots.chosen.borrow_mut();
        chosen.retain(|p| shown.iter().any(|s| s.path == *p));
        ui.set_chosen(chosen.len() as i32);

        let size = self.settings.borrow().shot_size.clamp(0, SIZES.len() as i64 - 1) as usize;
        ui.set_smallest(size == 0);
        ui.set_biggest(size + 1 == SIZES.len());
        let (width, now) = ((self.shots.width.get() - 38.0).max(200.0), SystemTime::now());
        let (mut rows, mut y, mut next) = (vec![], 0.0f32, 0usize);
        let largest = self.shots.sort.get() == 2;
        let name = |s: &Shot| if largest { "Largest first".to_string() } else { day_name(s.modified, now) };
        let days: Vec<String> = shown.iter().map(name).collect();
        for day in days.chunk_by(|a, b| a == b) {
            let of_day = &shown[next..next + day.len()];
            let mut title = day[0].clone();
            let mut about = if game.is_empty() { games_of(of_day) } else { String::new() };
            // A very long or high one would leave no room for the others.
            let shapes: Vec<f32> = of_day.iter().map(|s| (s.size.0 as f32 / s.size.1 as f32).clamp(0.5, 3.0)).collect();
            for (height, widths) in fill(&shapes, width, SIZES[size]) {
                let mut x = 0.0;
                let mut tiles = vec![];
                for w in widths {
                    let s = &shown[next];
                    tiles.push(ShotTile { id: next as i32, x, width: w, has_thumb: has_thumb(s), chosen: chosen.contains(&s.path), favorite: favorites.contains(&s.path) });
                    x += w + GAP;
                    next += 1;
                }
                let head = if title.is_empty() { 0.0 } else { HEAD };
                let (title, about) = (std::mem::take(&mut title).into(), std::mem::take(&mut about).into());
                rows.push(ShotRow { y, height, title, about, tiles: model(tiles) });
                y += head + height + GAP;
            }
            y += 8.0;
        }
        drop(chosen);
        self.shots.shown.replace(shown);
        ui.set_viewing(at.map_or(-1, |i| i as i32));
        self.show_strip();
        ui.set_height(y);
        ui.set_rows(model(rows));
    }

    /// The one that is open, with those beside it.
    fn show_strip(&self) {
        let (ui, count) = (self.ui.global::<Shots>(), self.shots.shown.borrow().len());
        let around = usize::try_from(ui.get_viewing()).map(|at| at.saturating_sub(STRIP)..(at + STRIP + 1).min(count));
        ui.set_strip(model(around.unwrap_or_default().map(|i| i as i32)));
    }

    /// Which keys take one, below the pictures.
    pub(crate) fn show_shot_keys(&self) {
        let s = self.settings.borrow();
        let [whole, part] = shot_keys(&s);
        let text = match (shown(&whole).as_str(), shown(&part).as_str()) {
            ("", "") => "Choose keys for screenshots in Settings, Shortcuts.".to_string(),
            (a, "") => format!("{a} takes the whole screen."),
            ("", b) => format!("{b} takes a part of the screen."),
            (a, b) => format!("{a} takes the whole screen, {b} a part of it. Each one is saved here, and copied so that you can send it at once."),
        };
        let ui = self.ui.global::<Shots>();
        ui.set_keys(text.into());
        ui.set_finding(s.find_pictures);
        ui.set_copies(s.copy_shots);
        ui.set_folders(model(s.picture_folders.iter().map(SharedString::from)));
    }

    fn shot(&self, id: i32) -> Option<Shot> {
        self.shots.shown.borrow().get(usize::try_from(id).ok()?).cloned()
    }

    fn view_shot(&self, id: i32) {
        let Some(s) = self.shot(id) else { return };
        let ui = self.ui.global::<Shots>();
        if ui.get_viewing() != id {
            ui.set_from_w(0.0); // the tile says where it is, if it is in view
        }
        ui.set_viewing(id);
        ui.set_zoom(1.0);
        ui.set_view_shape((s.size.0 as f32 / s.size.1.max(1) as f32).clamp(0.05, 20.0));
        ui.set_view_favorite(self.is_favorite(&s.path));
        ui.set_guest(!self.shots.all.borrow().iter().any(|x| x.path == s.path));
        self.show_strip();
        ui.set_view(self.best(&s)); // until the real one is read
        self.shots.whole.take();
        ui.set_view_title(s.game.as_str().into());
        let count = self.shots.shown.borrow().len();
        ui.set_view_sub(format!("{} · {} × {} · {} of {count}", when(s.modified), s.size.0, s.size.1, id + 1).into());
        self.show_beside();
        self.read_beside(id);
    }

    /// The picture itself if it was read already, otherwise the small one.
    fn best(&self, s: &Shot) -> Image {
        let key = thumb_of(&self.data, s);
        let ready = self.shots.ready.borrow().iter().find(|r| r.0 == key).map(|r| r.1.clone());
        ready.unwrap_or_else(|| self.thumb(s))
    }

    /// Those that come in from the left and the right.
    fn show_beside(&self) {
        let ui = self.ui.global::<Shots>();
        let at = ui.get_viewing();
        let [a, b] = [-1, 1].map(|by| if at < 0 { None } else { self.shot(at + by) });
        let shape = |s: &Option<Shot>| s.as_ref().map_or(1.0, |s| (s.size.0 as f32 / s.size.1.max(1) as f32).clamp(0.05, 20.0));
        let of = |s: &Option<Shot>| s.as_ref().map(|s| self.best(s)).unwrap_or_default();
        ui.set_has_before(a.is_some());
        ui.set_before_shape(shape(&a));
        ui.set_before(of(&a));
        ui.set_has_after(b.is_some());
        ui.set_after_shape(shape(&b));
        ui.set_after(of(&b));
    }

    /// Read the one that is open, then those beside it, so that going on never waits.
    fn read_beside(&self, id: i32) {
        let mine = LOOK.fetch_add(1, Relaxed) + 1;
        let want: Vec<(Shot, PathBuf)> = [0, 1, -1, 2, -2]
            .iter()
            .filter_map(|by| self.shot(id + by))
            .map(|s| (thumb_of(&self.data, &s), s))
            .filter(|(key, _)| !self.shots.ready.borrow().iter().any(|r| r.0 == *key))
            .map(|(key, s)| (s, key))
            .collect();
        std::thread::spawn(move || {
            // Until then the page is there and knows how much room it has.
            let (tx, rx) = std::sync::mpsc::channel();
            on_ui(move |a| {
                let (scale, (w, h)) = (a.ui.window().scale_factor(), a.shots.room.get());
                let _ = tx.send((((w * scale) as u32).max(200), ((h * scale) as u32).max(200)));
            });
            let Ok(room) = rx.recv() else { return };
            for (s, key) in want {
                if LOOK.load(Relaxed) != mine {
                    return;
                }
                let p = Picture::open(&s.path, room);
                on_ui(move |a| a.shot_read(&s, key, p.ok()));
            }
        });
    }

    fn shot_read(&self, s: &Shot, key: PathBuf, p: Option<Picture>) {
        let ui = self.ui.global::<Shots>();
        let Some(open) = self.shot(ui.get_viewing()) else { return };
        let now = open.path == s.path;
        let Some(p) = p else {
            if now {
                self.toast(Kind::Problem, "This picture can not be opened", &s.name);
            }
            return;
        };
        let i = image(&p, 256);
        {
            let mut ready = self.shots.ready.borrow_mut();
            ready.retain(|r| r.0 != key);
            ready.push((key, i.clone()));
            if ready.len() > READY {
                ready.remove(0);
            }
        }
        // Not if the user already looks closer: then a better one is there or on its way.
        if now && self.shots.whole.borrow().as_os_str().is_empty() {
            ui.set_view(i);
        }
        self.show_beside();
    }

    /// The user looks closer: every point of the picture, not only as many as fit on the page.
    fn look_close(&self) {
        let ui = self.ui.global::<Shots>();
        let Some(s) = self.shot(ui.get_viewing()) else { return };
        if self.shots.whole.replace(s.path.clone()) == s.path {
            return;
        }
        std::thread::spawn(move || {
            let p = Picture::open(&s.path, (8192, 8192));
            on_ui(move |a| {
                let ui = a.ui.global::<Shots>();
                if let (true, Ok(p)) = (a.shot(ui.get_viewing()).is_some_and(|now| now.path == s.path), p) {
                    ui.set_view(image(&p, 256));
                }
            });
        });
    }

    fn is_favorite(&self, p: &Path) -> bool {
        self.settings.borrow().favorites.iter().any(|f| Path::new(f) == p)
    }

    /// Give them a star, or take it away if all have one.
    fn star_shots(&self, list: &[Shot]) {
        let all = list.iter().all(|s| self.is_favorite(&s.path));
        {
            let f = &mut self.settings.borrow_mut().favorites;
            f.retain(|f| !list.iter().any(|s| Path::new(f) == s.path));
            if !all {
                f.extend(list.iter().map(|s| s.path.to_string_lossy().into_owned()));
            }
        }
        self.save();
        self.show_shots();
        let ui = self.ui.global::<Shots>();
        ui.set_view_favorite(self.shot(ui.get_viewing()).is_some_and(|s| self.is_favorite(&s.path)));
    }

    fn turn_shot(&self, by: i32) {
        let count = self.shots.shown.borrow().len() as i32;
        if count > 0 {
            self.view_shot((self.ui.global::<Shots>().get_viewing() + by).clamp(0, count - 1));
        }
    }

    /// Go to a screenshot that was just made.
    pub(crate) fn open_shot(&self, file: &Path) {
        if !self.ui.window().is_visible() {
            self.show_window();
        }
        self.open_page(PAGE);
        self.shots.game.borrow_mut().clear();
        self.ui.global::<Shots>().set_tab(0);
        self.shots.guests.take();
        if !self.shots.all.borrow().iter().any(|s| s.path == file) {
            self.shots.all.replace(self.scan_shots()());
        }
        self.show_shots();
        let at = self.shots.shown.borrow().iter().position(|s| s.path == file);
        match at {
            Some(i) => self.view_shot(i as i32),
            None => self.toast(Kind::Problem, "The picture is gone", &file.to_string_lossy()),
        }
    }

    /// The small picture.
    fn thumb(&self, s: &Shot) -> Image {
        let mut kept = self.shots.thumbs.borrow_mut();
        if kept.len() > KEEP {
            kept.clear(); // those on screen live on in their tiles
        }
        let file = thumb_of(&self.data, s);
        if let Some(i) = kept.get(&file) {
            return i.clone();
        }
        // Not made yet: asked for again later.
        let Ok(i) = Image::load_from_path(&file) else { return Image::default() };
        kept.insert(file, i.clone());
        i
    }

    /// What a button or a key is about: the one with the menu, the one that is open, or those that are chosen.
    fn meant(&self) -> Vec<Shot> {
        let ui = self.ui.global::<Shots>();
        let chosen: Vec<Shot> = {
            let c = self.shots.chosen.borrow();
            self.shots.shown.borrow().iter().filter(|s| c.contains(&s.path)).cloned().collect()
        };
        match self.shot(ui.get_menu_for()).or_else(|| self.shot(ui.get_viewing())) {
            Some(s) if !chosen.contains(&s) => vec![s],
            _ => chosen,
        }
    }

    fn copy_shots(&self, list: Vec<Shot>) {
        if list.is_empty() {
            return;
        }
        std::thread::spawn(move || {
            let done = match &list[..] {
                [s] => Picture::open(&s.path, (u32::MAX, u32::MAX)).and_then(|p| files::copy_picture(&p.bmp())),
                all => files::copy(&all.iter().map(|s| s.path.as_path()).collect::<Vec<_>>()),
            };
            let what = if list.len() == 1 { "Copied".into() } else { format!("{} copied", pictures(list.len())) };
            on_ui(move |a| match done {
                Ok(()) => a.toast(Kind::Done, &what, "Press Ctrl+V to send it"),
                Err(e) => a.toast(Kind::Problem, "Not copied", &e.message()),
            });
        });
    }

    fn delete_shots(&self, list: Vec<Shot>) {
        if list.is_empty() {
            return;
        }
        let paths: Vec<PathBuf> = list.iter().map(|s| s.path.clone()).collect();
        if self.settings.borrow().delete_forever {
            return self.ask_delete(paths); // there would be no way back
        }
        if files::recycle(&paths.iter().map(PathBuf::as_path).collect::<Vec<_>>()).is_err() {
            self.find_shots(); // some may be gone
            return self.toast(Kind::Problem, "Not deleted", "The picture is in use or protected");
        }
        self.shots_gone(&paths);
        let text = if list.len() == 1 { list[0].name.clone() } else { pictures(list.len()) };
        self.toast_with(Kind::Done, "Deleted", &text, Some(Press::Undo(paths)));
    }

    /// These files are gone. If one of them is open, the next one takes its place.
    pub(crate) fn shots_gone(&self, paths: &[PathBuf]) {
        let viewing = self.ui.global::<Shots>().get_viewing();
        let open = self.shot(viewing).is_some_and(|s| paths.contains(&s.path));
        let guest = !self.shots.guests.borrow().is_empty();
        self.shots.all.borrow_mut().retain(|x| !paths.contains(&x.path));
        self.shots.guests.borrow_mut().retain(|x| !paths.contains(&x.path));
        // The last one that was opened from outside: there is no next one, and the others were not asked for.
        let last = guest && self.shots.guests.borrow().is_empty();
        self.show_shots();
        let left = self.shots.shown.borrow().len() as i32;
        if open && !last && left > 0 {
            self.view_shot(viewing.min(left - 1));
        } else if open {
            self.close_shot();
        }
    }

    fn close_shot(&self) {
        LOOK.fetch_add(1, Relaxed);
        self.ui.global::<Shots>().set_viewing(-1);
        self.shots.ready.take();
        if !self.shots.guests.take().is_empty() {
            self.show_shots();
        }
        self.show_beside();
    }

    /// Esc, and the arrow beside the name of a game. False if there is nothing to close on the page.
    fn back_in_shots(&self) -> bool {
        let ui = self.ui.global::<Shots>();
        if ui.get_menu_for() >= 0 {
            ui.set_menu_for(-1);
        } else if ui.get_viewing() >= 0 {
            ui.set_wants_close(true); // it goes back to its place first
        } else if ui.get_selecting() {
            self.select_shots(false);
        } else if !self.shots.game.borrow().is_empty() {
            self.shots.game.borrow_mut().clear();
            self.show_shots();
        } else {
            return false;
        }
        true
    }

    fn select_shots(&self, on: bool) {
        self.ui.global::<Shots>().set_selecting(on);
        self.shots.chosen.borrow_mut().clear();
        self.show_shots();
    }

    pub(crate) fn connect_shots(&self) {
        let ui = self.ui.global::<Shots>();
        fn image_of(f: impl FnOnce(&App) -> Option<Shot>) -> Image {
            let mut image = Image::default();
            with_app(|a| image = f(a).map(|s| a.thumb(&s)).unwrap_or_default());
            image
        }
        ui.on_picture(|id| image_of(|a| a.shot(id)));
        ui.on_cover(|i| image_of(|a| a.shots.all.borrow().get(i as usize).cloned()));
        ui.on_keep(|| with_app(|a| a.add_pictures(a.meant().into_iter().map(|s| s.path).collect())));
        ui.on_add_files(|| {
            with_app(|a| {
                a.dialog_open(true);
                let opened = smc_win::folder::pick_files(|list| {
                    on_ui(move |a| {
                        a.dialog_open(false);
                        if !list.is_empty() {
                            a.add_pictures(list);
                        }
                    })
                });
                if opened.is_err() {
                    a.dialog_open(false);
                }
            })
        });
        ui.on_add_folder(|| with_app(|a| a.pick_folder(|a, dir| a.add_picture_folder(dir))));
        ui.on_be_viewer(|| with_app(App::be_the_viewer));
        ui.on_open_game(|g| {
            with_app(|a| {
                a.shots.game.replace(g.into());
                a.show_shots();
            })
        });
        ui.on_pick_game(|i| {
            with_app(|a| {
                let ui = a.ui.global::<Shots>();
                if let Some(g) = usize::try_from(i - 1).ok().and_then(|i| ui.get_albums().row_data(i)) {
                    a.shots.game.replace(g.name.into());
                    a.show_shots();
                }
            })
        });
        ui.on_size(|by| {
            with_app(|a| {
                let to = (a.settings.borrow().shot_size + i64::from(by)).clamp(0, SIZES.len() as i64 - 1);
                a.settings.borrow_mut().shot_size = to;
                a.save();
                a.show_shots();
            })
        });
        ui.on_pick_sort(|i| {
            with_app(|a| {
                a.shots.sort.set(i);
                a.show_shots();
            })
        });
        ui.on_pick_tab(|i| {
            with_app(|a| {
                a.ui.global::<Shots>().set_tab(i);
                a.show_shots();
            })
        });
        ui.on_look_close(|| with_app(App::look_close));
        ui.on_favorite(|| with_app(|a| a.star_shots(&a.meant())));
        ui.on_favorite_one(|id| with_app(|a| a.star_shots(&a.shot(id).into_iter().collect::<Vec<_>>())));
        ui.on_edit(|| {
            with_app(|a| {
                if let Some(s) = a.meant().into_iter().next() {
                    a.draw_on(s);
                }
            })
        });
        ui.on_view_size(|w, h| with_app(|a| a.shots.room.set((w, h))));
        ui.on_open(|id| with_app(|a| a.view_shot(id)));
        ui.on_close_view(|| with_app(App::close_shot));
        ui.on_switch_finding(|| with_app(App::switch_finding));
        ui.on_remove_folder(|i| {
            with_app(|a| {
                a.change(|s| {
                    if (i as usize) < s.picture_folders.len() {
                        s.picture_folders.remove(i as usize);
                    }
                });
                a.find_shots();
            })
        });
        ui.on_turn(|by| with_app(|a| a.turn_shot(by)));
        ui.on_copy_one(|id| with_app(|a| a.copy_shots(a.shot(id).into_iter().collect())));
        ui.on_copy(|| with_app(|a| a.copy_shots(a.meant())));
        ui.on_to_phone(|| {
            with_app(|a| {
                a.shots_to_phone(a.meant());
            })
        });
        ui.on_delete(|| with_app(|a| a.delete_shots(a.meant())));
        ui.on_show(|| {
            with_app(|a| {
                if a.meant().first().is_some_and(|s| files::show_in_explorer(&s.path).is_ok()) {
                    a.hide_window();
                }
            })
        });
        ui.on_back(|| {
            let mut did = false;
            with_app(|a| did = a.back_in_shots());
            did
        });
        ui.on_switch_selecting(|| with_app(|a| a.select_shots(!a.ui.global::<Shots>().get_selecting())));
        ui.on_choose(|id| {
            with_app(|a| {
                let Some(s) = a.shot(id) else { return };
                let had = a.shots.chosen.borrow_mut().remove(&s.path);
                if !had {
                    a.shots.chosen.borrow_mut().insert(s.path);
                }
                a.show_shots();
            })
        });
        ui.on_choose_all(|| {
            with_app(|a| {
                if a.ui.global::<Shots>().get_viewing() < 0 {
                    a.ui.global::<Shots>().set_selecting(true);
                    a.shots.chosen.replace(a.shots.shown.borrow().iter().map(|s| s.path.clone()).collect());
                    a.show_shots();
                }
            })
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_fill_the_width_and_the_last_one_keeps_its_height() {
        let rows = fill(&[1.5, 1.5, 1.5, 1.0], 400.0, 100.0);
        assert_eq!(rows.len(), 2);
        let (h, w) = &rows[0];
        assert!(w.len() == 3 && (w.iter().sum::<f32>() + 2.0 * GAP - 400.0).abs() < 0.1 && *h < 100.0, "{rows:?}");
        assert_eq!(rows[1], (100.0, vec![100.0]));
    }

    #[test]
    fn days_have_names() {
        let at = |days: u64| SystemTime::UNIX_EPOCH + Duration::from_secs(1_797_076_800 - days * 86400); // a Saturday
        assert_eq!((day_name(at(0), at(0)).as_str(), day_name(at(1), at(0)).as_str()), ("Today", "Yesterday"));
        let old = day_name(at(7), at(0));
        assert!(["Friday, December 4", "Saturday, December 5", "Sunday, December 6"].contains(&old.as_str()), "{old}");
        assert!(day_name(at(400), at(0)).ends_with(" 2025"));
    }
}
