//! Lists the user makes for clips: "for TikTok", "with the boys". A clip can be in several, and its file stays where
//! it is.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use slint::{ComponentHandle, SharedString};
use smc_media::library::Clip;

use crate::gallery::Question;
use crate::{model, with_app, App, Ask, Kind, Library, ListRow};

const MOST_NAME: usize = 30;
/// So many stand in the menu of a clip; with more it would not be quick any longer.
const MOST_PINNED: usize = 5;
const ALL: &str = "All clips";
const NEW: &str = "+  New list…";

/// "5 clips"
fn clips(n: usize) -> String {
    if n == 1 { "1 clip".into() } else { format!("{n} clips") }
}

impl App {
    /// How many of a list are there. Those in the bin still belong to it, in case they come back.
    fn there(&self, list: &[String], all: &[Clip]) -> usize {
        let here: HashSet<&Path> = all.iter().map(|c| c.path.as_path()).collect();
        list.iter().filter(|p| here.contains(Path::new(p))).count()
    }

    pub(crate) fn show_lists(&self, all: &[Clip]) {
        let (ui, s) = (self.ui.global::<Library>(), self.settings.borrow());
        let names = s.lists.iter().map(|l| l.0.as_str());
        ui.set_lists(model(std::iter::once(ALL).chain(names).chain([NEW]).map(SharedString::from)));
        let counts = s.lists.iter().map(|l| self.there(&l.1, all));
        ui.set_list_counts(model(std::iter::once(all.len()).chain(counts).map(|n| SharedString::from(n.to_string()))));
        let open = self.gallery.list.borrow();
        let at = s.lists.iter().position(|l| l.0 == *open);
        let found = at.map(|i| &s.lists[i]);
        ui.set_list_at(at.map_or(-1, |i| i as i32));
        ui.set_list_pinned(s.pinned_lists.contains(&open));
        ui.set_list(found.map(|l| l.0.as_str().into()).unwrap_or_default());
        ui.set_list_about(found.map(|l| clips(self.there(&l.1, all)).into()).unwrap_or_default());
        self.library_soon();
    }

    /// What is in the list that is open; nothing if none is.
    pub(crate) fn open_list(&self) -> Option<HashSet<PathBuf>> {
        let open = self.gallery.list.borrow();
        let s = self.settings.borrow();
        s.lists.iter().find(|l| l.0 == *open).map(|l| l.1.iter().map(PathBuf::from).collect())
    }

    fn pick_list(&self, i: usize) {
        let name = {
            let s = self.settings.borrow();
            match i {
                0 => String::new(),
                i if i > s.lists.len() => return self.ask_list(vec![], ""),
                i => s.lists[i - 1].0.clone(),
            }
        };
        self.gallery.list.replace(name);
        self.change_filter(|_| ());
    }

    /// Ask for the name of a new list (`old` empty) or another one for a list.
    fn ask_list(&self, with: Vec<PathBuf>, old: &str) {
        let ask = self.ui.global::<Ask>();
        ask.set_title(if old.is_empty() { "New list" } else { "Rename the list" }.into());
        ask.set_text("".into());
        ask.set_detail(match with.len() {
            0 if old.is_empty() => "For TikTok, with friends, the best ones… Right-click a clip to put it in.".into(),
            0 => "".into(),
            n => format!("{} will be in it.", clips(n)).into(),
        });
        ask.set_action(if old.is_empty() { "Make it" } else { "Rename" }.into());
        ask.set_input(old.into());
        self.ask(Question::List(old.into(), with), false);
    }

    /// The name was typed. An error is shown below it.
    pub(crate) fn list_named(&self, old: &str, with: &[PathBuf], name: &str) -> Result<(), String> {
        let name: String = name.trim().chars().filter(|c| !c.is_control()).take(MOST_NAME).collect();
        if name.is_empty() {
            return Err("Type a name first".into());
        }
        {
            let lists = &mut self.settings.borrow_mut().lists;
            if lists.iter().any(|l| l.0 != old && l.0.to_lowercase() == name.to_lowercase()) {
                return Err("There is a list with that name already".into());
            }
            match lists.iter_mut().find(|l| !old.is_empty() && l.0 == old) {
                Some(l) => l.0.clone_from(&name), // its pin follows below
                None => lists.push((name.clone(), with.iter().map(|p| p.to_string_lossy().into_owned()).collect())),
            }
        }
        self.settings.borrow_mut().pinned_lists.iter_mut().filter(|p| *p == old).for_each(|p| p.clone_from(&name));
        self.save();
        if old.is_empty() && !with.is_empty() {
            // The user stays where they are; the clips are put away.
            self.set_selecting(false);
            self.toast(Kind::Done, &format!("Added to “{name}”"), "You find it in Lists, above the clips");
        } else {
            self.gallery.list.replace(name);
            self.change_filter(|_| ());
        }
        Ok(())
    }

    /// The clip with this number, or all that are chosen.
    pub(crate) fn meant_clips(&self, id: i32) -> Vec<Clip> {
        if let Some(c) = self.clip(id) {
            return vec![c];
        }
        let chosen = self.gallery.selected.borrow();
        self.gallery.clips.borrow().iter().filter(|c| chosen.contains(&c.path)).cloned().collect()
    }

    pub(crate) fn show_in_lists(&self, id: i32) {
        let (these, s) = (self.meant_clips(id), self.settings.borrow());
        let has = |l: &[String]| !these.is_empty() && these.iter().all(|c| l.iter().any(|p| Path::new(p) == c.path));
        let all = self.gallery.clips.borrow();
        let rows: Vec<ListRow> = s.lists.iter().enumerate().map(|(i, (n, c))| ListRow {
            id: i as i32,
            name: n.as_str().into(),
            count: self.there(c, &all).to_string().into(),
            on: has(c),
            pinned: s.pinned_lists.contains(n),
        }).collect();
        let ui = self.ui.global::<Library>();
        ui.set_pinned(model(rows.iter().filter(|r| r.pinned).cloned()));
        ui.set_in_lists(model(rows));
    }

    /// Into the menu of every clip, or out of it.
    fn pin_list(&self, i: usize) {
        let full = {
            let s = &mut *self.settings.borrow_mut();
            let Some(name) = s.lists.get(i).map(|l| l.0.clone()) else { return };
            let was = s.pinned_lists.len();
            s.pinned_lists.retain(|p| *p != name);
            let full = was == s.pinned_lists.len() && was >= MOST_PINNED;
            if was == s.pinned_lists.len() && !full {
                s.pinned_lists.push(name);
            }
            full
        };
        if full {
            return self.toast(Kind::Info, &format!("{MOST_PINNED} lists are pinned already"), "Unpin one first");
        }
        self.save();
        let all = self.gallery.clips.borrow().clone();
        self.show_lists(&all);
    }

    /// Into the list; out of it if all of them are in it.
    fn toggle_list(&self, id: i32, i: usize) {
        let these = self.meant_clips(id);
        let (name, put) = {
            let lists = &mut self.settings.borrow_mut().lists;
            let Some((name, l)) = lists.get_mut(i) else { return };
            let all = these.iter().all(|c| l.iter().any(|p| Path::new(p) == c.path));
            l.retain(|p| !these.iter().any(|c| Path::new(p) == c.path));
            if !all {
                l.extend(these.iter().map(|c| c.path.to_string_lossy().into_owned()));
            }
            (name.clone(), !all)
        };
        self.save();
        // From the menu itself nothing else shows that it worked.
        if self.settings.borrow().pinned_lists.contains(&name) {
            self.toast(Kind::Done, &format!("{} “{name}”", if put { "Added to" } else { "Taken out of" }), &clips(these.len()));
        }
        self.show_in_lists(id);
        let all = self.gallery.clips.borrow().clone();
        self.show_lists(&all);
        if !self.gallery.list.borrow().is_empty() {
            self.show_clips();
        }
    }

    /// The phone put one clip into a list, or took it out.
    pub(crate) fn list_from_phone(&self, clip: &Path, i: usize) {
        {
            let lists = &mut self.settings.borrow_mut().lists;
            let Some((_, l)) = lists.get_mut(i) else { return };
            let had = l.len();
            l.retain(|p| Path::new(p) != clip);
            if l.len() == had {
                l.push(clip.to_string_lossy().into_owned());
            }
        }
        self.save();
        self.show_clips();
    }

    /// A file has another name now, or is gone for good (`None`).
    pub(crate) fn move_in_lists(&self, from: &Path, to: Option<&Path>) {
        for (_, l) in &mut self.settings.borrow_mut().lists {
            match to {
                Some(to) => l.iter_mut().filter(|p| Path::new(p) == from).for_each(|p| *p = to.to_string_lossy().into_owned()),
                None => l.retain(|p| Path::new(p) != from),
            }
        }
    }

    pub(crate) fn drop_list(&self, name: &str) {
        self.settings.borrow_mut().lists.retain(|l| l.0 != name);
        self.settings.borrow_mut().pinned_lists.retain(|p| p != name);
        self.save();
        self.gallery.list.borrow_mut().clear();
        self.change_filter(|_| ());
    }

    pub(crate) fn connect_lists(&self) {
        let l = self.ui.global::<Library>();
        l.on_pick_list(|i| with_app(|a| a.pick_list(i.max(0) as usize)));
        l.on_new_list(|id| {
            with_app(|a| {
                let with = if id < 0 { vec![] } else { a.meant_clips(id).into_iter().map(|c| c.path).collect() };
                a.ask_list(with, "");
            })
        });
        l.on_rename_list(|| {
            with_app(|a| {
                let old = a.gallery.list.borrow().clone();
                a.ask_list(vec![], &old);
            })
        });
        l.on_remove_list(|| {
            with_app(|a| {
                let name = a.gallery.list.borrow().clone();
                let ask = a.ui.global::<Ask>();
                ask.set_title("Delete this list?".into());
                ask.set_text(name.as_str().into());
                ask.set_detail("Only the list goes. Its clips stay.".into());
                ask.set_action("Delete the list".into());
                a.ask(Question::DropList(name), true);
            })
        });
        l.on_open_lists(|id| {
            with_app(|a| {
                a.show_in_lists(id);
                if a.clip(id).is_none() {
                    a.ui.invoke_open_menu(id, 0.0, 0.0);
                }
            })
        });
        l.on_pin_list(|i| with_app(|a| a.pin_list(i.max(0) as usize)));
        l.on_toggle_list(|id, i| with_app(|a| a.toggle_list(id, i.max(0) as usize)));
    }
}
