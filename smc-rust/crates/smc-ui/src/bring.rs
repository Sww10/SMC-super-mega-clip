//! "Bring in clips": what other recorders and the user left on this PC, sorted by where it comes from. Nothing is
//! moved or copied; the Gallery only shows it.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use slint::{ComponentHandle, Image, Model};
use smc_media::folders::{clips_in, find, sources, Found};
use smc_media::library::{size_text, time_text, Cache, Clip};
use smc_win::pc::drives;

use crate::gallery::when;
use crate::{model, on_ui, tools, with_app, App, Bring as Ui, BringRow, BringTile, Kind};

/// Pictures and lengths of what was found; not those of the Gallery, as most of it may never get there.
const FOLDER: &str = "bring";
/// The same numbers as in bring.slint.
const HEAD: f32 = 66.0;
const TILE: f32 = 146.0;
const ACROSS: usize = 5;
/// The newest search; older ones give up.
static SEARCH: AtomicU64 = AtomicU64::new(0);

struct Place {
    name: String,
    path: PathBuf,
    recorder: bool,
    folders: Vec<PathBuf>,
    /// Numbers of its clips.
    clips: std::ops::Range<usize>,
    open: bool,
}

#[derive(Default)]
pub(crate) struct Bring {
    places: RefCell<Vec<Place>>,
    clips: RefCell<Vec<Clip>>,
    chosen: RefCell<HashSet<usize>>,
    /// The last answer is still good when the page opens again.
    done: Cell<bool>,
}

impl App {
    pub(crate) fn open_bring(&self, open: bool) {
        self.end_preview();
        self.ui.global::<Ui>().set_open(open);
        if open && !self.bring.done.get() {
            self.look_for_more(None);
        } else if !open {
            SEARCH.fetch_add(1, Relaxed); // nobody looks at the pictures any more
        }
    }

    /// Search the PC, or only one folder the user pointed at.
    fn look_for_more(&self, only: Option<PathBuf>) {
        let ui = self.ui.global::<Ui>();
        ui.set_looking(true);
        ui.set_about("Looking through your drives…".into());
        if only.is_none() {
            self.bring.places.take();
            self.bring.clips.take();
            self.bring.chosen.take();
            self.show_bring();
        }
        let mine = SEARCH.fetch_add(1, Relaxed) + 1;
        let known: Vec<PathBuf> = {
            let s = self.settings.borrow();
            std::iter::once(&s.clips_dir).chain(&s.library_folders).filter(|d| !d.is_empty()).map(PathBuf::from).collect()
        };
        let here: HashSet<PathBuf> = self.all_clips().into_iter().map(|c| c.path).collect();
        let data = self.data.join(FOLDER);
        std::thread::spawn(move || {
            let found: Vec<Found> = match &only {
                Some(dir) => find(std::slice::from_ref(dir), &[], &known),
                None => find(&smc_win::folder::usual(), &drives().into_iter().map(|d| d.root).collect::<Vec<_>>(), &known),
            };
            let (mut places, mut clips) = (vec![], vec![]);
            for s in sources(&found) {
                let from = clips.len();
                clips.extend(s.folders.iter().flat_map(|f| clips_in(f)).filter(|c| !here.contains(&c.path)));
                if clips.len() > from {
                    places.push(Place { name: s.name, path: s.path, recorder: s.recorder, folders: s.folders, clips: from..clips.len(), open: false });
                }
            }
            let mut cache = Cache::open(&data);
            for c in &mut clips {
                cache.fill(c);
            }
            let all = clips.clone();
            on_ui(move |a| a.more_found(places, clips, only.is_some()));
            let Some(t) = tools() else { return };
            let mut changed = false;
            for c in all.into_iter().filter(|c| c.thumb.is_none()) {
                if SEARCH.load(Relaxed) != mine {
                    break;
                }
                let mut c = c;
                if cache.look(&t, &mut c).is_ok() {
                    changed = true;
                    on_ui(move |a| a.more_seen(c));
                }
            }
            if changed {
                let _ = cache.save(); // at worst they are looked at again
            }
        });
    }

    fn more_found(&self, mut places: Vec<Place>, clips: Vec<Clip>, added: bool) {
        let b = &self.bring;
        let before = if added { b.clips.borrow().len() } else { 0 };
        let mut chosen = b.chosen.borrow_mut();
        for (i, p) in places.iter_mut().enumerate() {
            p.clips = p.clips.start + before..p.clips.end + before;
            // What a recorder made is surely a clip; the rest the user has to look at.
            if p.recorder || added {
                chosen.extend(p.clips.clone());
            }
            p.open = i == 0;
        }
        drop(chosen);
        let none = places.is_empty();
        if added {
            b.clips.borrow_mut().extend(clips);
            let mut all = b.places.borrow_mut();
            places.append(&mut all);
            *all = places;
        } else {
            b.clips.replace(clips);
            b.places.replace(places);
            b.done.set(true);
        }
        self.ui.global::<Ui>().set_looking(false);
        self.show_bring();
        if none && added {
            self.toast(Kind::Info, "Nothing new in that folder", "SMC looks for videos of 5 MB or more");
        }
    }

    /// The picture and the length of one came.
    fn more_seen(&self, c: Clip) {
        let Some(id) = self.bring.clips.borrow().iter().position(|x| x.path == c.path) else { return };
        self.bring.clips.borrow_mut()[id] = c;
        let rows = self.ui.global::<Ui>().get_rows();
        for row in rows.iter().filter(|r| !r.head) {
            if let Some(i) = row.tiles.iter().position(|t| t.id == id as i32) {
                return row.tiles.set_row_data(i, self.bring_tile(id));
            }
        }
    }

    fn bring_tile(&self, id: usize) -> BringTile {
        let c = &self.bring.clips.borrow()[id];
        BringTile {
            id: id as i32,
            name: c.name.as_str().into(),
            sub: format!("{} · {}", when(c.modified), size_text(c.bytes)).into(),
            time: if c.duration > 0.0 { time_text(c.duration).into() } else { "".into() },
            has_thumb: c.thumb.is_some(),
            chosen: self.bring.chosen.borrow().contains(&id),
        }
    }

    fn show_bring(&self) {
        let (ui, b) = (self.ui.global::<Ui>(), &self.bring);
        let (places, clips, chosen) = (b.places.borrow(), b.clips.borrow(), b.chosen.borrow());
        let (mut rows, mut y) = (vec![], 0.0);
        let bytes = |r: std::ops::Range<usize>| size_text(clips[r].iter().map(|c| c.bytes).sum());
        for (g, p) in places.iter().enumerate() {
            let n = p.clips.clone().filter(|i| chosen.contains(i)).count();
            rows.push(BringRow {
                y,
                head: true,
                group: g as i32,
                name: p.name.as_str().into(),
                sub: format!("{} clip{} · {}", p.clips.len(), if p.clips.len() == 1 { "" } else { "s" }, bytes(p.clips.clone())).into(),
                path: p.path.to_string_lossy().as_ref().into(),
                recorder: p.recorder,
                open: p.open,
                some: n > 0,
                all: n == p.clips.len(),
                tiles: model([]),
            });
            y += HEAD;
            if p.open {
                for row in p.clips.clone().collect::<Vec<_>>().chunks(ACROSS) {
                    let tiles = model(row.iter().map(|i| self.bring_tile(*i)).collect::<Vec<_>>());
                    rows.push(BringRow { y, group: g as i32, tiles, ..BringRow::default() });
                    y += TILE;
                }
            }
        }
        ui.set_height(y);
        ui.set_rows(model(rows));
        ui.set_count(clips.len() as i32);
        ui.set_chosen(chosen.len() as i32);
        ui.set_chosen_size(size_text(chosen.iter().filter_map(|i| clips.get(*i)).map(|c| c.bytes).sum()).into());
        if !ui.get_looking() {
            ui.set_about(match places.len() {
                0 => "SMC looked through all your drives".into(),
                n => format!("{} clips in {n} place{}, {}", clips.len(), if n == 1 { "" } else { "s" }, bytes(0..clips.len())).into(),
            });
        }
    }

    /// Whole folders are taken as such, so that new clips in them come by themselves.
    fn add_brought(&self) {
        let b = &self.bring;
        let (mut dirs, mut files): (Vec<PathBuf>, Vec<String>) = Default::default();
        let count = b.chosen.borrow().len();
        {
            let (clips, chosen) = (b.clips.borrow(), b.chosen.borrow());
            for f in b.places.borrow().iter().flat_map(|p| &p.folders) {
                let inside: Vec<usize> = (0..clips.len()).filter(|i| clips[*i].path.parent() == Some(f)).collect();
                if inside.iter().all(|i| chosen.contains(i)) && !inside.is_empty() && !holds_more(f, &b.places.borrow()) {
                    dirs.push(f.clone());
                } else {
                    files.extend(inside.iter().filter(|i| chosen.contains(i)).map(|i| clips[*i].path.to_string_lossy().into_owned()));
                }
            }
        }
        {
            let s = &mut *self.settings.borrow_mut();
            s.library_folders.extend(dirs.iter().map(|d| d.to_string_lossy().into_owned()));
            s.imported_clips.extend(files);
            dedup_paths_ci(&mut s.library_folders);
            dedup_paths_ci(&mut s.imported_clips);
        }
        self.save();
        b.done.set(false);
        self.open_bring(false);
        self.show_prefs();
        self.find_clips();
        let what = if count == 1 { "1 clip added".to_string() } else { format!("{count} clips added") };
        self.toast(Kind::Done, &what, "Sorted by game, with all your others");
    }

    pub(crate) fn connect_bring(&self) {
        let ui = self.ui.global::<Ui>();
        ui.on_show(|| with_app(|a| a.open_bring(true)));
        ui.on_close(|| with_app(|a| a.open_bring(false)));
        ui.on_again(|| with_app(|a| a.look_for_more(None)));
        ui.on_add_folder(|| with_app(|a| a.pick_folder(|a, dir| a.look_for_more(Some(dir)))));
        ui.on_unfold(|g| {
            with_app(|a| {
                if let Some(p) = a.bring.places.borrow_mut().get_mut(g as usize) {
                    p.open = !p.open;
                }
                a.show_bring();
            })
        });
        ui.on_choose_group(|g| {
            with_app(|a| {
                if let Some(p) = a.bring.places.borrow().get(g as usize) {
                    let c = &mut *a.bring.chosen.borrow_mut();
                    if p.clips.clone().all(|i| c.contains(&i)) {
                        c.retain(|i| !p.clips.contains(i));
                    } else {
                        c.extend(p.clips.clone());
                    }
                }
                a.show_bring();
            })
        });
        ui.on_choose(|id| {
            with_app(|a| {
                {
                    let c = &mut *a.bring.chosen.borrow_mut();
                    if !c.remove(&(id as usize)) {
                        c.insert(id as usize);
                    }
                }
                a.show_bring();
            })
        });
        ui.on_choose_all(|on| {
            with_app(|a| {
                let all = if on { 0..a.bring.clips.borrow().len() } else { 0..0 };
                a.bring.chosen.replace(all.collect());
                a.show_bring();
            })
        });
        ui.on_add(|| with_app(App::add_brought));
        ui.on_picture(|id| {
            let mut image = Image::default();
            with_app(|a| {
                let thumb = a.bring.clips.borrow().get(id as usize).and_then(|c| c.thumb.clone());
                image = thumb.and_then(|t| Image::load_from_path(&t).ok()).unwrap_or_default();
            });
            image
        });
    }
}

/// Whether another found folder lies inside: the Gallery would show that one too.
fn holds_more(dir: &Path, places: &[Place]) -> bool {
    places.iter().flat_map(|p| &p.folders).any(|o| o != dir && o.starts_with(dir))
}

/// Remove duplicate Windows paths case-insensitively while preserving order.
fn dedup_paths_ci(list: &mut Vec<String>) {
    let mut seen = HashSet::new();
    list.retain(|p| seen.insert(p.trim_end_matches(['\\', '/']).to_ascii_lowercase()));
}
