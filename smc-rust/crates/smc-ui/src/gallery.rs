//! The clips in the sidebar and on the Gallery page. Finding, filtering and sorting is in smc-media.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use slint::{ComponentHandle, Image, SharedString};
use smc_core::sound::Heard;
use smc_media::edit::free_name;
use smc_media::library::{games, scan, size_text, time_text, Cache, Clip, Filter, Group, Places, Sort};
use smc_core::games::{says_nothing, DESKTOP};
use smc_media::{MediaError, Tools};
use smc_share::Sent;
use smc_win::{files, screen};

use crate::{model, on_ui, tools, with_app, App, Ask, ClipCard, ClipRow, Kind, Library, Press};

/// 0 is all of them.
const PER_PAGE: [i64; 9] = [6, 12, 18, 24, 36, 48, 72, 96, 0];
/// So many pictures stay in memory; the others are read again when they come into view.
const KEEP_PICTURES: usize = 90;
const ALL_DATES: &str = "All dates";
/// How many clips the arrows in the sidebar go through.
const NEWEST: usize = 15;
/// Folder for the copies that "Copy" makes.
pub(crate) const COPIES: &str = "copies";
/// The program the last ones were pasted into may still be reading them.
const KEEP_COPIES: usize = 4;
const ALL_GAMES: &str = "All Games";
pub(crate) const MONTHS: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November",
    "December",
];

/// Most players, Discord too, play only the first sound track. This makes a copy with all of them in
/// one, or gives the clip itself if it needs none. Without `cuts` it is the whole clip.
pub(crate) fn mixed_copy(
    t: &Tools, clip: &Path, dir: &Path, cuts: &[(f64, f64)], tracks: &[Heard],
) -> Result<PathBuf, MediaError> {
    let info = t.probe(clip)?;
    let mut tracks = tracks.to_vec();
    tracks.resize(info.audio.len(), Heard::default());
    if cuts.is_empty() && tracks.len() < 2 && tracks.iter().all(Heard::is_plain) {
        return Ok(clip.to_path_buf());
    }
    std::fs::create_dir_all(dir)?;
    let mut old: Vec<_> = std::fs::read_dir(dir)?.flatten().filter_map(|f| Some((f.metadata().ok()?.modified().ok()?, f.path()))).collect();
    old.sort();
    old.iter().rev().skip(KEEP_COPIES - 1).for_each(|(_, f)| drop(std::fs::remove_file(f)));
    let mut to = dir.join(clip.with_extension("mp4").file_name().unwrap_or_default());
    if to.exists() && std::fs::remove_file(&to).is_err() {
        to = free_name(&to, "copy", "mp4"); // still being read
    }
    let whole = [(0.0, info.duration)];
    let parts = if cuts.is_empty() { &whole } else { cuts };
    if tracks.is_empty() {
        t.save_edit(clip, &to, parts, &[])?;
    } else {
        t.save_mix(clip, &to, parts, &tracks)?;
    }
    Ok(to)
}

pub(crate) struct Gallery {
    pub(crate) clips: RefCell<Vec<Clip>>,
    filter: RefCell<Filter>,
    page: Cell<usize>,
    /// The clips on the page, in the order of their cards.
    shown: RefCell<Vec<Clip>>,
    latest: Cell<usize>,
    /// Only the clips of this year and month.
    month: Cell<Option<(u16, u16)>>,
    pictures: RefCell<HashMap<PathBuf, Image>>,
    selecting: Cell<bool>,
    /// The clip that was watched last.
    last: RefCell<PathBuf>,
    pub(crate) selected: RefCell<HashSet<PathBuf>>,
    /// The list that is open; empty: none.
    pub(crate) list: RefCell<String>,
    question: RefCell<Option<Question>>,
    /// The user knows that ffmpeg is missing.
    no_tools: Cell<bool>,
    /// Number of the newest search; results of older ones are dropped.
    search: Arc<AtomicU64>,
    cache: Arc<Mutex<Cache>>,
}

pub(crate) enum Question {
    Erase(Vec<smc_win::bin::Deleted>),
    /// Remove SMC from this PC.
    Leave,
    Delete(Vec<PathBuf>),
    /// The name of a list: what it is called now (empty: a new one), and what goes into it.
    List(String, Vec<PathBuf>),
    DropList(String),
    Rename(PathBuf),
    TakeBack(Sent),
    /// A theme of the user, by the name the server gave it.
    Unpublish(String),
    /// Leaving a clip in the Player that has unexported edits.
    Unsaved(crate::player::LeaveAction),
}

impl Gallery {
    pub fn new(data: &Path) -> Gallery {
        Gallery {
            clips: RefCell::default(),
            filter: RefCell::default(),
            page: Cell::default(),
            shown: RefCell::default(),
            latest: Cell::default(),
            month: Cell::default(),
            pictures: RefCell::default(),
            selecting: Cell::default(),
            last: RefCell::default(),
            selected: RefCell::default(),
            list: RefCell::default(),
            question: RefCell::default(),
            no_tools: Cell::default(),
            search: Arc::default(),
            cache: Arc::new(Mutex::new(Cache::open(data))),
        }
    }
}

pub(crate) fn file_name(p: &Path) -> String {
    p.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

fn picture(c: &Clip) -> Option<Image> {
    c.thumb.as_ref().and_then(|t| Image::load_from_path(t).ok())
}

fn month_of(c: &Clip) -> (u16, u16) {
    let l = screen::local(c.modified);
    (l.year, l.month)
}

/// "December 2026"
fn month_name((year, month): (u16, u16)) -> String {
    let m = MONTHS.get(month.saturating_sub(1) as usize).copied().unwrap_or("January");
    format!("{m} {year}")
}

/// "Dec 12 · 04:07 AM"
pub(crate) fn when(t: SystemTime) -> String {
    let l = screen::local(t);
    let (half, hour) = (if l.hour < 12 { "AM" } else { "PM" }, (l.hour + 11) % 12 + 1);
    let m = MONTHS.get(l.month.saturating_sub(1) as usize).copied().unwrap_or("Jan");
    format!("{} {:02} · {hour:02}:{:02} {half}", &m[..3], l.day, l.minute)
}

/// Cut a page of clips into rows. `month` is the title above the first clip of a month.
fn rows<T, M: PartialEq>(items: Vec<(M, T)>, columns: usize) -> Vec<(Option<M>, Vec<T>)> {
    let mut out: Vec<(Option<M>, Vec<T>)> = vec![];
    let mut last: Option<usize> = None; // the row that began the current month
    for (m, item) in items {
        let same = last.is_some_and(|i| out[i].0.as_ref() == Some(&m));
        match out.last_mut() {
            Some((_, row)) if same && row.len() < columns => row.push(item),
            _ if same => out.push((None, vec![item])),
            _ => {
                out.push((Some(m), vec![item]));
                last = Some(out.len() - 1);
            }
        }
    }
    out
}

impl App {
    pub(crate) fn places_to_look(&self) -> Places {
        let s = self.settings.borrow();
        let paths = |v: &[String]| v.iter().map(PathBuf::from).collect();
        Places {
            clips_dir: PathBuf::from(&s.clips_dir),
            more_folders: paths(&s.library_folders),
            files: paths(&s.imported_clips),
            not_games: s.not_games.clone(),
            games: s.are_games.clone(),
        }
    }

    /// Look for clips in the background. New ones appear at once, their length and picture follow.
    pub(crate) fn find_clips(&self) {
        let (places, cache) = (self.places_to_look(), self.gallery.cache.clone());
        let newest = self.gallery.search.clone();
        let mine = newest.fetch_add(1, Ordering::Relaxed) + 1;
        std::thread::spawn(move || {
            let old = || newest.load(Ordering::Relaxed) != mine;
            let mut cache = cache.lock().unwrap_or_else(PoisonError::into_inner);
            if old() {
                return;
            }
            let show = |clips: Vec<Clip>| {
                on_ui(move |a| {
                    if a.gallery.search.load(Ordering::Relaxed) == mine {
                        a.gallery.clips.replace(clips);
                        a.show_clips();
                        a.show_usage();
                        a.picture_for_notice();
                        a.maybe_ask_rating();
                    }
                })
            };
            let mut clips = scan(&places, &mut cache);
            show(clips.clone());
            let new: Vec<usize> = (0..clips.len()).filter(|i| clips[*i].thumb.is_none()).collect();
            if new.is_empty() {
                return;
            }
            let Some(tools) = tools() else {
                return on_ui(|a| {
                    if !a.gallery.no_tools.replace(true) {
                        a.toast(Kind::Problem, "Clips have no pictures", "ffmpeg is missing");
                    }
                });
            };
            let mut told = Instant::now();
            for i in new {
                if old() {
                    break;
                }
                // A broken file stays in the list without a picture.
                let _ = cache.look(&tools, &mut clips[i]);
                if told.elapsed() > Duration::from_millis(400) {
                    told = Instant::now();
                    show(clips.clone());
                }
            }
            show(clips);
            let _ = cache.save(); // at worst the clips are looked at again next time
        });
    }

    /// Put the current clips on screen.
    pub(crate) fn show_clips(&self) {
        self.end_preview(); // the cards are made anew
        let ui = self.ui.global::<Library>();
        let (clips, filter) = (self.gallery.clips.borrow(), self.gallery.filter.borrow());
        let s = self.settings.borrow();

        let total = size_text(clips.iter().map(|c| c.bytes).sum());
        let plural = if clips.len() == 1 { "" } else { "s" };
        let all = format!("{} clip{plural} · {total}", clips.len());
        ui.set_all(clips.len() as i32);
        ui.set_summary(if clips.is_empty() { "No clips yet".into() } else { all.as_str().into() });
        self.show_latest(&clips);

        let favorites: HashSet<&str> = s.favorites.iter().map(String::as_str).collect();
        let favorite = |c: &Clip| favorites.contains(&*c.path.to_string_lossy());
        let mut found = filter.apply(&clips, favorite, SystemTime::now());

        let mut dates: BTreeMap<(u16, u16), usize> = BTreeMap::new();
        clips.iter().for_each(|c| *dates.entry(month_of(c)).or_default() += 1);
        if self.gallery.month.get().is_some_and(|m| !dates.contains_key(&m)) {
            self.gallery.month.set(None);
        }
        let names = dates.keys().rev().map(|m| month_name(*m));
        ui.set_dates(model(std::iter::once(ALL_DATES.to_string()).chain(names).map(SharedString::from)));
        let count = |n: usize| SharedString::from(n.to_string());
        ui.set_date_counts(model(std::iter::once(clips.len()).chain(dates.values().rev().copied()).map(count)));
        ui.set_date(self.gallery.month.get().map_or(ALL_DATES.into(), |m| month_name(m).into()));
        self.show_lists(&clips);
        if let Some(inside) = self.open_list() {
            found.retain(|c| inside.contains(&c.path));
        }
        if let Some(m) = self.gallery.month.get() {
            found.retain(|c| month_of(c) == m);
        }
        ui.set_count(if found.len() == clips.len() { all } else { format!("{} of {} clips", found.len(), clips.len()) }.into());
        let empty = match (found.is_empty(), clips.is_empty()) {
            (false, _) => "",
            (_, true) => "Your clips will appear here.",
            _ if !ui.get_list().is_empty() => "Nothing in this list yet. Right-click a clip, then “Add to a list”.",
            _ => "No clips found.",
        };
        ui.set_empty_text(empty.into());
        let per_game = games(&clips);
        ui.set_game_counts(model(std::iter::once(clips.len()).chain(per_game.iter().map(|g| g.1)).map(count)));
        ui.set_games(model(std::iter::once(ALL_GAMES.to_string()).chain(per_game.into_iter().map(|g| g.0)).map(SharedString::from)));
        ui.set_game(if filter.game.is_empty() { ALL_GAMES.into() } else { filter.game.as_str().into() });
        ui.set_group(filter.group as i32);
        ui.set_sort(filter.sort as i32);

        let all_on_one = s.clips_per_page == 0;
        let size = if all_on_one { found.len().max(1) } else { s.clips_per_page.clamp(1, 200) as usize };
        let pages = found.len().div_ceil(size).max(1);
        let page = self.gallery.page.get().min(pages - 1);
        self.gallery.page.set(page);
        ui.set_per_page(if all_on_one { "All".into() } else { size.to_string().into() });
        ui.set_pages(pages as i32);
        ui.set_page(page as i32);

        let months: Vec<(u16, u16)> = found.iter().map(month_of).collect();
        let now = screen::local(SystemTime::now());
        let selected = self.gallery.selected.borrow();
        ui.set_selecting(self.gallery.selecting.get());
        ui.set_selected(selected.len() as i32);
        let first = page * size;
        let shown: Vec<Clip> = found.into_iter().skip(first).take(size).collect();
        let cards = shown.iter().enumerate().map(|(i, c)| {
            let card = ClipCard {
                id: i as i32,
                game: c.game.as_str().into(),
                size: size_text(c.bytes).into(),
                sub: format!("{}  ·  {}", when(c.modified), c.name).into(),
                duration: if c.duration > 0.0 { time_text(c.duration).into() } else { "".into() },
                badge: c.badge().into(),
                has_thumb: c.thumb.is_some(),
                favorite: favorite(c),
                selected: selected.contains(&c.path),
            };
            // Months only make sense in the order of time.
            (if filter.sort == Sort::Newest { months[first + i] } else { (0, 0) }, card)
        });
        let columns = ui.get_columns().max(1) as usize;
        let rows = rows(cards.collect(), columns);
        // Where the next month begins, for the title that stays on top while its clips are in view.
        let starts: Vec<usize> = (0..rows.len()).filter(|i| rows[*i].0.is_some_and(|m| m.0 > 0)).collect();
        let count = rows.len();
        ui.set_headers(starts.len() as i32);
        let mut titles = 0;
        let out: Vec<ClipRow> = rows.into_iter().enumerate().map(|(i, (month, cards))| {
            let header = month.filter(|m| m.0 > 0).map(|m| {
                let this = if m == (now.year, now.month) { " • This Month" } else { "" };
                let n = months.iter().filter(|x| **x == m).count();
                (month_name(m), format!("{n} clip{}{this}", if n == 1 { "" } else { "s" }))
            });
            let before = titles;
            titles += header.is_some() as i32;
            let (header, about) = header.unwrap_or_default();
            let until = starts.iter().find(|s| **s > i).copied().unwrap_or(count);
            ClipRow {
                header: header.into(),
                about: about.into(),
                above: before,
                rows: (until - i) as i32,
                cards: model(cards),
            }
        }).collect();
        ui.set_rows(model(out));
        drop(selected);
        self.gallery.shown.replace(shown);
        self.show_last();
    }

    /// The card of the clip that was watched last looks a little different.
    fn show_last(&self) {
        let last = self.gallery.last.borrow();
        let id = self.gallery.shown.borrow().iter().position(|c| c.path == *last);
        self.ui.global::<Library>().set_last(id.map_or(-1, |i| i as i32));
    }

    pub(crate) fn remember_last(&self, path: &Path) {
        self.gallery.last.replace(path.to_path_buf());
        self.show_last();
    }

    /// The newest clip SMC made; other folders may hold newer downloads.
    pub(crate) fn newest_clip(&self) -> Option<Clip> {
        let clips = self.gallery.clips.borrow();
        let own = PathBuf::from(&self.settings.borrow().clips_dir);
        clips.iter().find(|c| c.path.starts_with(&own)).or(clips.first()).cloned()
    }

    /// What the menu of a clip offers: the name its folder has is a game, or is none.
    fn game_question(c: &Clip) -> String {
        match (c.game == DESKTOP, says_nothing(&c.folder)) {
            (false, _) => format!("“{}” is not a game", c.game),
            (true, false) => format!("“{}” is a game", c.folder),
            _ => String::new(),
        }
    }

    /// The user says that a name is a game, or that it is none.
    fn name_game(&self, id: i32) {
        let Some(c) = self.clip(id) else { return };
        let is_game = c.game == DESKTOP;
        {
            let mut s = self.settings.borrow_mut();
            let s = &mut *s;
            let same = |n: &String| n.to_lowercase() != c.folder.to_lowercase();
            s.not_games.retain(same);
            s.are_games.retain(same);
            if is_game { &mut s.are_games } else { &mut s.not_games }.push(c.folder.clone());
        }
        self.save();
        let mut filter = self.gallery.filter.borrow_mut();
        if filter.game == c.game {
            filter.game.clear(); // the list under that name may be empty now
        }
        drop(filter);
        let under = if is_game { c.folder.as_str() } else { DESKTOP };
        self.toast(Kind::Done, &format!("“{}” is now listed under {under}", c.folder), "The files stay where they are");
        self.find_clips();
    }

    /// The picture of a card that comes into view.
    fn card_picture(&self, id: i32) -> Image {
        let Some(path) = self.clip(id).and_then(|c| c.thumb) else { return Image::default() };
        let mut kept = self.gallery.pictures.borrow_mut();
        if let Some(i) = kept.get(&path) {
            return i.clone();
        }
        let image = Image::load_from_path(&path).unwrap_or_default();
        if kept.len() >= KEEP_PICTURES {
            kept.clear(); // those on screen live on in their cards
        }
        kept.insert(path, image.clone());
        image
    }

    /// The small preview in the sidebar.
    fn show_latest(&self, clips: &[Clip]) {
        let ui = self.ui.global::<Library>();
        let clip = clips.get(self.gallery.latest.get().min(clips.len().saturating_sub(1)));
        let thumb = clip.and_then(picture);
        ui.set_has_latest(clip.is_some());
        ui.set_latest_has_thumb(thumb.is_some());
        ui.set_latest_thumb(thumb.unwrap_or_default());
        ui.set_latest_game(clip.map(|c| c.game.as_str().into()).unwrap_or_default());
        ui.set_latest_name(clip.map(|c| c.name.as_str().into()).unwrap_or_default());
        ui.set_latest_time(clip.filter(|c| c.duration > 0.0).map(|c| time_text(c.duration).into()).unwrap_or_default());
    }

    pub(crate) fn latest_clip(&self) -> Option<Clip> {
        let clips = self.gallery.clips.borrow();
        clips.get(self.gallery.latest.get().min(clips.len().saturating_sub(1))).cloned()
    }

    pub(crate) fn clip(&self, id: i32) -> Option<Clip> {
        self.gallery.shown.borrow().get(id as usize).cloned()
    }

    pub(crate) fn change_filter(&self, f: impl FnOnce(&mut Filter)) {
        f(&mut self.gallery.filter.borrow_mut());
        self.gallery.page.set(0);
        self.show_clips();
    }

    /// Open the Gallery with the clips of one game.
    pub(crate) fn show_game(&self, game: &str) {
        self.gallery.month.set(None);
        self.gallery.list.borrow_mut().clear();
        self.change_filter(|f| *f = Filter { game: game.into(), sort: f.sort, ..Filter::default() });
        self.ui.global::<Library>().set_search("".into());
        self.go(0);
    }

    pub(crate) fn all_clips(&self) -> Vec<Clip> {
        self.gallery.clips.borrow().clone()
    }

    fn open_clip(&self, id: i32) {
        let Some(c) = self.clip(id) else { return };
        if !self.gallery.selecting.get() {
            self.end_preview();
            return self.watch(c);
        }
        let mut selected = self.gallery.selected.borrow_mut();
        if !selected.remove(&c.path) {
            selected.insert(c.path);
        }
        drop(selected);
        self.show_clips();
    }

    fn copy_clip(&self, id: i32) {
        if let Some(c) = self.clip(id) {
            self.copy_whole(c);
        }
    }

    pub(crate) fn copy_whole(&self, c: Clip) {
        let dir = self.data.join(COPIES);
        self.tell(Kind::Info, "Copying…", "Mixing its sounds so that every player plays them all");
        std::thread::spawn(move || {
            let made = tools().and_then(|t| mixed_copy(&t, &c.path, &dir, &[], &[]).ok());
            on_ui(move |a| match made {
                Some(to) => a.copy_file(&to, "All sounds are in it. Press Ctrl+V anywhere"),
                None => a.copy_file(&c.path, "As it is: the sounds could not be mixed. Press Ctrl+V anywhere"),
            });
        });
    }

    pub(crate) fn copy_file(&self, path: &Path, text: &str) {
        match files::copy(&[path]) {
            Ok(()) => self.tell(Kind::Done, "Copied", text),
            Err(e) => self.tell(Kind::Problem, "Not copied", &e.message()),
        }
    }

    fn switch_favorite(&self, id: i32) {
        let Some(c) = self.clip(id) else { return };
        let path = c.path.to_string_lossy().into_owned();
        {
            let list = &mut self.settings.borrow_mut().favorites;
            match list.iter().position(|f| *f == path) {
                Some(i) => drop(list.remove(i)),
                None => list.push(path),
            }
        }
        self.save();
        self.show_clips();
    }

    /// A star from the phone, for a clip or a screenshot.
    pub(crate) fn star_from_phone(&self, file: &Path) {
        {
            let list = &mut self.settings.borrow_mut().favorites;
            let had = list.len();
            list.retain(|f| Path::new(f) != file);
            if list.len() == had {
                list.push(file.to_string_lossy().into_owned());
            }
        }
        self.save();
        self.show_clips();
        self.show_shots();
    }

    /// Only into the bin: whoever holds the phone can not destroy anything.
    pub(crate) fn bin_from_phone(&self, file: &Path) {
        if self.delete_files(&[file.to_path_buf()], false).is_empty() {
            return self.tell(Kind::Problem, "Not deleted", "The file is in use or protected");
        }
        self.tell(Kind::Info, "Your phone put it in the bin", &file_name(file));
        self.find_clips();
        self.find_shots();
    }

    pub(crate) fn set_selecting(&self, on: bool) {
        self.gallery.selecting.set(on);
        self.gallery.selected.borrow_mut().clear();
        self.show_clips();
    }

    /// Show the question whose words are set already.
    pub(crate) fn ask(&self, what: Question, danger: bool) {
        let ask = self.ui.global::<Ask>();
        ask.set_danger(danger);
        ask.set_wants_text(matches!(what, Question::Rename(_) | Question::List(..)));
        if !matches!(what, Question::Delete(_) | Question::Unsaved(_)) {
            ask.set_other("".into());
            ask.set_tick("".into());
        }
        ask.set_problem("".into());
        self.gallery.question.replace(Some(what));
        ask.set_open(true);
    }

    pub(crate) fn ask_unsaved(&self, action: crate::player::LeaveAction) {
        let ask = self.ui.global::<Ask>();
        ask.set_title("Unsaved edits".into());
        ask.set_text("You have unsaved edits on this clip.".into());
        ask.set_detail("Export your video cuts and audio edits into one video, or discard them?".into());
        ask.set_action("Export".into());
        ask.set_other("Discard".into());
        ask.set_tick("".into());
        self.ask(Question::Unsaved(action), false);
    }

    pub(crate) fn ask_delete(&self, paths: Vec<PathBuf>) {
        self.end_preview();
        let forever = self.settings.borrow().delete_forever;
        self.ui.global::<Ask>().set_ticked(forever);
        self.word_delete(&paths, forever);
        self.ask(Question::Delete(paths), forever);
    }

    /// The bin, or for good: the words and the buttons follow the tick.
    fn word_delete(&self, paths: &[PathBuf], forever: bool) {
        let size = size_text(paths.iter().filter_map(|p| p.metadata().ok()).map(|m| m.len()).sum());
        let what = if paths.iter().all(|p| smc_media::shots::is_picture(p)) { "picture" } else { "clip" };
        let ask = self.ui.global::<Ask>();
        let end = if forever { " forever?" } else { "?" };
        ask.set_title(if paths.len() == 1 { format!("Delete this {what}{end}") } else { format!("Delete {} {what}s{end}", paths.len()) }.into());
        ask.set_text(if let [one] = paths { file_name(one).into() } else { "".into() });
        ask.set_detail(match forever {
            true => format!("This frees {size} and can not be undone."),
            false => format!("In the bin you can still bring it back, but its {size} stay in use. Forever frees them now."),
        }.into());
        ask.set_action(if forever { "Delete forever" } else { "Move to the bin" }.into());
        ask.set_other(if forever { "" } else { "Delete forever" }.into());
        ask.set_tick("Always delete forever, without the bin".into());
        ask.set_danger(forever);
    }

    fn switch_tick(&self) {
        let ask = self.ui.global::<Ask>();
        let on = !ask.get_ticked();
        ask.set_ticked(on);
        if let Some(Question::Delete(paths)) = &*self.gallery.question.borrow() {
            self.word_delete(paths, on);
        }
    }

    /// Returns those that are really gone.
    fn delete_files(&self, paths: &[PathBuf], forever: bool) -> Vec<PathBuf> {
        let gone: Vec<PathBuf> = paths
            .iter()
            .filter(|p| {
                for attempt in 0..5 {
                    let ok = if forever { std::fs::remove_file(p).is_ok() } else { files::recycle(&[p]).is_ok() };
                    if ok || !p.exists() {
                        return true;
                    }
                    if attempt < 4 {
                        std::thread::sleep(Duration::from_millis(35));
                    }
                }
                !p.exists()
            })
            .cloned()
            .collect();
        if forever {
            gone.iter().for_each(|p| self.move_in_lists(p, None));
            let s = &mut *self.settings.borrow_mut();
            for list in [&mut s.favorites, &mut s.imported_clips] {
                list.retain(|f| !gone.iter().any(|g| Path::new(f) == g));
            }
        }
        gone
    }

    pub(crate) fn ask_take_back(&self, sent: Sent) {
        let ask = self.ui.global::<Ask>();
        let online = !sent.remove.is_empty();
        ask.set_title(if online { "Delete it online?" } else { "Remove it from this list?" }.into());
        ask.set_text(sent.name.as_str().into());
        ask.set_detail(match online {
            true => format!("Nobody can open it on {} any more. The clip on this PC stays.", sent.service.name()).into(),
            false => format!("{} can not delete it, so the link keeps working.", sent.service.name()).into(),
        });
        ask.set_action(if online { "Delete" } else { "Remove" }.into());
        self.ask(Question::TakeBack(sent), true);
    }

    pub(crate) fn ask_unpublish(&self, id: String, name: String) {
        let ask = self.ui.global::<Ask>();
        ask.set_title("Remove it from Community?".into());
        ask.set_text(name.as_str().into());
        ask.set_detail("Nobody finds it there any more, and its ratings are gone. Your own copy here stays, and so do those of people who use it already.".into());
        ask.set_action("Remove".into());
        self.ask(Question::Unpublish(id), true);
    }

    fn ask_rename(&self, id: i32) {
        let Some(c) = self.clip(id) else { return };
        self.end_preview();
        let ask = self.ui.global::<Ask>();
        ask.set_title("Rename clip".into());
        ask.set_text("".into());
        ask.set_detail("".into());
        ask.set_action("Rename".into());
        ask.set_input(c.name.as_str().into());
        self.ask(Question::Rename(c.path), false);
    }

    /// The button of the question was pressed. `harsh`: the second one, which takes it all the way.
    fn answer(&self, harsh: bool) {
        let ask = self.ui.global::<Ask>();
        let unsaved = match &*self.gallery.question.borrow() {
            Some(Question::Unsaved(action)) => Some(action.clone()),
            _ => None,
        };
        if let Some(action) = unsaved {
            self.gallery.question.replace(None);
            ask.set_open(false);
            if harsh {
                self.perform_leave(action);
            } else {
                self.export(Some(action));
            }
            return;
        }
        match &*self.gallery.question.borrow() {
            Some(Question::Delete(paths)) => {
                let always = ask.get_ticked();
                let forever = harsh || always;
                self.settings.borrow_mut().delete_forever = always;
                self.ui.global::<crate::Deleted>().set_forever(always);
                // The one that is open can not be deleted while it plays.
                if self.watched_clip().is_some_and(|c| paths.contains(&c)) {
                    self.stop_watching();
                }
                let gone = self.delete_files(paths, forever);
                if gone.len() == paths.len() {
                    let title = if let [one] = &gone[..] { file_name(one) } else { format!("{} files", gone.len()) };
                    let (head, press) = if forever { ("Deleted forever", None) } else { ("In the bin", Some(Press::Undo(gone))) };
                    self.toast_with(Kind::Done, head, &title, press);
                } else {
                    let gone = gone.len();
                    let left = paths.len() - gone;
                    let what = if paths.iter().all(|p| smc_media::shots::is_picture(p)) { "picture" } else { "clip" };
                    let head = if left == 1 { format!("The {what} was not deleted") } else { format!("{left} {what}s were not deleted") };
                    self.toast(Kind::Problem, &head, "Another program uses it, or Windows protects it");
                }
                self.shots_gone(&paths.iter().filter(|p| !p.exists()).cloned().collect::<Vec<_>>());
                self.gallery.clips.borrow_mut().retain(|c| c.path.exists());
                self.set_selecting(false);
                self.find_shots();
                self.refresh_status();
            }
            Some(Question::List(old, with)) => {
                let (old, with) = (old.clone(), with.clone());
                if let Err(e) = self.list_named(&old, &with, &ask.get_input()) {
                    return ask.set_problem(e.into());
                }
                return ask.set_open(false);
            }
            Some(Question::DropList(name)) => {
                self.drop_list(name);
                return ask.set_open(false);
            }
            Some(Question::Rename(from)) => match rename(from, &ask.get_input()) {
                Ok(to) => {
                    self.move_marks(from, &to);
                    self.move_in_lists(from, Some(&to));
                    if *self.gallery.last.borrow() == *from {
                        self.gallery.last.replace(to.clone());
                    }
                    let (old, new) = (from.to_string_lossy(), to.to_string_lossy().into_owned());
                    let mut s = self.settings.borrow_mut();
                    let s = &mut *s;
                    for f in s.favorites.iter_mut().chain(&mut s.imported_clips).filter(|f| **f == old) {
                        f.clone_from(&new);
                    }
                }
                Err(e) => return ask.set_problem(e.into()),
            },
            Some(Question::TakeBack(sent)) => {
                self.take_back(sent);
                return ask.set_open(false);
            }
            Some(Question::Unpublish(id)) => {
                self.unpublish(id.clone());
                return ask.set_open(false);
            }
            Some(Question::Erase(list)) => {
                self.erase(list.clone());
                return ask.set_open(false);
            }
            Some(Question::Leave) => {
                ask.set_open(false);
                return self.leave();
            }
            Some(Question::Unsaved(_)) | None => {}
        }
        self.save();
        ask.set_open(false);
        self.find_clips();
    }

    pub(crate) fn connect_gallery(&self) {
        let l = self.ui.global::<Library>();
        l.on_shift(|by| {
            with_app(|a| {
                let n = a.gallery.clips.borrow().len().clamp(1, NEWEST) as i32;
                a.gallery.latest.set((a.gallery.latest.get() as i32 + by).rem_euclid(n) as usize);
                a.show_latest(&a.gallery.clips.borrow());
            })
        });
        l.on_open_latest(|| {
            with_app(|a| {
                let clip = a.gallery.clips.borrow().get(a.gallery.latest.get()).cloned();
                match clip {
                    Some(c) if a.watched_clip().as_deref() == Some(c.path.as_path()) => {}
                    Some(c) => a.try_leave(crate::player::LeaveAction::OpenLatest(c)),
                    None => a.try_leave(crate::player::LeaveAction::Go(0)),
                }
            })
        });
        l.on_search_edited(|| {
            with_app(|a| {
                let text = a.ui.global::<Library>().get_search();
                a.change_filter(|f| f.search = text.into());
            })
        });
        l.on_pick_game(|i| {
            with_app(|a| {
                let game = (i as usize).checked_sub(1).and_then(|i| games(&a.gallery.clips.borrow()).into_iter().nth(i));
                a.change_filter(|f| f.game = game.map(|g| g.0).unwrap_or_default());
            })
        });
        l.on_picture(|id| {
            let mut image = Image::default();
            with_app(|a| image = a.card_picture(id));
            image
        });
        l.on_pick_date(|i| {
            with_app(|a| {
                let mut all: Vec<_> = a.gallery.clips.borrow().iter().map(month_of).collect();
                all.sort_unstable_by(|a, b| b.cmp(a));
                all.dedup();
                a.gallery.month.set((i as usize).checked_sub(1).and_then(|i| all.get(i).copied()));
                a.change_filter(|_| ());
            })
        });
        l.on_pick_group(|i| {
            let Some(&g) = usize::try_from(i)
                .ok()
                .and_then(|i| [Group::All, Group::Today, Group::Favorites, Group::Edited].get(i))
            else {
                return;
            };
            with_app(|a| a.change_filter(|f| f.group = g));
        });
        l.on_pick_sort(|i| {
            let Some(&s) = usize::try_from(i).ok().and_then(|i| [Sort::Newest, Sort::Largest, Sort::Longest].get(i))
            else {
                return;
            };
            with_app(|a| a.change_filter(|f| f.sort = s));
        });
        l.on_turn(|by| {
            with_app(|a| {
                a.gallery.page.set(a.gallery.page.get().saturating_add_signed(by as isize));
                a.show_clips();
            })
        });
        l.on_pick_per_page(|i| {
            let Some(&n) = usize::try_from(i).ok().and_then(|i| PER_PAGE.get(i)) else { return };
            with_app(|a| {
                a.settings.borrow_mut().clips_per_page = n;
                a.save();
                a.change_filter(|_| ());
            })
        });
        l.on_switch_selecting(|| with_app(|a| a.set_selecting(!a.gallery.selecting.get())));
        l.on_select_all(|| {
            with_app(|a| {
                a.gallery.selected.borrow_mut().extend(a.gallery.shown.borrow().iter().map(|c| c.path.clone()));
                a.show_clips();
            })
        });
        l.on_delete_selected(|| {
            with_app(|a| {
                let paths = a.gallery.selected.borrow().iter().cloned().collect();
                a.ask_delete(paths);
            })
        });
        l.on_open(|id| with_app(|a| a.open_clip(id)));
        l.on_copy(|id| with_app(|a| a.copy_clip(id)));
        l.on_share(|id| {
            with_app(|a| {
                if let Some(c) = a.clip(id) {
                    a.share_clip(&c, -1, vec![], vec![]);
                }
            })
        });
        l.on_to_phone(|id| {
            with_app(|a| {
                let list = a.meant_clips(id);
                a.clips_to_phone(&list);
            })
        });
        l.on_to_cloud(|id| {
            with_app(|a| {
                if let Some(c) = a.clip(id) {
                    a.copy_clip_to_cloud(&c);
                }
            })
        });
        l.on_delete(|id| {
            with_app(|a| {
                if let Some(c) = a.clip(id) {
                    a.ask_delete(vec![c.path]);
                }
            })
        });
        l.on_favorite(|id| with_app(|a| a.switch_favorite(id)));
        l.on_show(|id| {
            with_app(|a| {
                if a.clip(id).is_some_and(|c| files::show_in_explorer(&c.path).is_ok()) {
                    a.hide_window();
                }
            })
        });
        l.on_rename(|id| with_app(|a| a.ask_rename(id)));
        l.on_menu(|id, x, y| {
            with_app(|a| {
                a.end_preview();
                let question = a.clip(id).map(|c| App::game_question(&c)).unwrap_or_default();
                a.ui.global::<Library>().set_game_question(question.into());
                a.show_in_lists(id);
                a.ui.invoke_open_menu(id, x, y);
            })
        });
        l.on_name_game(|id| with_app(|a| a.name_game(id)));
        let ask = self.ui.global::<Ask>();
        ask.on_yes(|| with_app(|a| a.answer(false)));
        ask.on_no_less(|| with_app(|a| a.answer(true)));
        ask.on_switch_tick(|| with_app(App::switch_tick));
    }
}

/// Give a clip another name in the same folder.
fn rename(from: &Path, name: &str) -> Result<PathBuf, String> {
    let ok: String = name.trim().chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c }).collect();
    let ok = ok.trim_end_matches(['.', ' ']);
    if ok.is_empty() {
        return Err("Type a name first".into());
    }
    let ext = from.extension().unwrap_or_default().to_string_lossy();
    let to = from.with_file_name(format!("{ok}.{ext}"));
    if to == from {
        return Ok(to);
    }
    // The same file if only upper and lower case changed.
    if to.exists() && to.to_string_lossy().to_lowercase() != from.to_string_lossy().to_lowercase() {
        return Err("A clip with that name already exists".into());
    }
    std::fs::rename(from, &to).map_err(|e| format!("Not renamed: {e}"))?;
    Ok(to)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The whole way of "Copy", but for the clipboard.
    #[test]
    fn a_copy_has_one_track_and_only_the_cuts() {
        let Some(t) = Tools::locate(Path::new("")) else { return eprintln!("skipped: no ffmpeg") };
        let d = std::env::temp_dir().join(format!("smc copy {}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let make = |name: &str, tracks: usize| {
            let clip = d.join(name);
            let mut args = vec!["-v", "error", "-f", "lavfi", "-i", "testsrc2=s=320x180:r=30:d=8"];
            (0..tracks).for_each(|_| args.extend(["-f", "lavfi", "-i", "sine=400:r=48000:d=8"]));
            let maps: Vec<String> = (0..=tracks).map(|i| i.to_string()).collect();
            maps.iter().for_each(|m| args.extend(["-map", m]));
            args.extend(["-c:v", "libx264", "-g", "30", "-c:a", "aac"]);
            let done = std::process::Command::new(&t.ffmpeg).args(args).arg(&clip).status().unwrap();
            assert!(done.success());
            clip
        };
        let (four, one, copies) = (make("a.mp4", 4), make("b.mkv", 1), d.join(COPIES));
        assert_eq!(mixed_copy(&t, &one, &copies, &[], &[]).unwrap(), one, "nothing to mix");
        let whole = mixed_copy(&t, &four, &copies, &[], &[]).unwrap();
        assert_eq!((whole.file_name(), t.probe(&whole).unwrap().audio.len()), (four.file_name(), 1));
        let cut = mixed_copy(&t, &four, &copies, &[(1.0, 2.0), (4.0, 6.0)], &[]).unwrap();
        let i = t.probe(&cut).unwrap();
        assert!(i.audio.len() == 1 && (2.8..3.4).contains(&i.duration), "{i:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_month_starts_a_new_row() {
        let items = "aaaabbc".chars().enumerate().map(|(i, m)| (m, i)).collect();
        let want = [(Some('a'), vec![0, 1, 2]), (None, vec![3]), (Some('b'), vec![4, 5]), (Some('c'), vec![6])];
        assert_eq!(rows(items, 3), want);
    }

    #[test]
    fn renaming_never_overwrites() {
        let d = std::env::temp_dir().join(format!("smc rename {}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (a, b) = (d.join("a.b.mp4"), d.join("b.mp4"));
        std::fs::write(&a, "a").unwrap();
        std::fs::write(&b, "b").unwrap();
        assert!(rename(&a, "b").is_err() && rename(&a, " . ").is_err());
        let to = rename(&a, "هدف: 1/2").unwrap();
        assert_eq!(file_name(&to), "هدف_ 1_2.mp4");
        assert_eq!(std::fs::read(&b).unwrap(), b"b");
        let _ = std::fs::remove_dir_all(&d);
    }
}
