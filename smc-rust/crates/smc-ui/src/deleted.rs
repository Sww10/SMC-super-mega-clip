//! "Deleted clips": the clips in the Recycle Bin of Windows, and bringing them back.

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use slint::{ComponentHandle, Image, Model, VecModel};
use smc_media::library::{is_clip, is_clip_name, size_text, Places};
use smc_win::bin::{self, Deleted as Gone};

use crate::gallery::{file_name, when, Question};
use crate::{model, on_ui, tools, with_app, App, Ask, Deleted, GoneRow, Kind};

/// Folder for their pictures.
const PICTURES: &str = "deleted";
const PICTURE_WIDTH: u32 = 192;

#[derive(Default)]
pub(crate) struct Page {
    list: RefCell<Vec<Gone>>,
    chosen: RefCell<HashSet<usize>>,
}

/// Clips of the folders SMC shows; what else the user deleted is not our business.
fn ours(places: &Places, was: &Path) -> bool {
    let within = |d: &PathBuf| !d.as_os_str().is_empty() && was.starts_with(d);
    is_clip_name(was) && (within(&places.clips_dir) || places.more_folders.iter().any(within) || places.files.iter().any(|f| f == was))
}

fn picture_of(dir: &Path, g: &Gone) -> PathBuf {
    dir.join(file_name(&g.file).trim_start_matches('$')).with_extension("jpg")
}

/// Bring clips back; returns how many did not come.
fn restore(list: &[Gone]) -> usize {
    list.iter().filter(|g| g.restore().is_err()).count()
}

impl App {
    /// Look into the Recycle Bin in the background. Their pictures follow.
    fn find_deleted(&self) {
        let ui = self.ui.global::<Deleted>();
        ui.set_looking(true);
        let (places, dir) = (self.places_to_look(), self.data.join(PICTURES));
        std::thread::spawn(move || {
            let mut list = bin::deleted(|was| ours(&places, was));
            list.retain(|g| is_clip(&g.file)); // program code can be called ".ts" too
            let (all, pictures) = (list.clone(), dir.clone());
            on_ui(move |a| a.show_deleted(all, &pictures));
            let keep: HashSet<PathBuf> = list.iter().map(|g| picture_of(&dir, g)).collect();
            for old in dir.read_dir().into_iter().flatten().flatten().map(|f| f.path()).filter(|f| !keep.contains(f)) {
                let _ = std::fs::remove_file(old);
            }
            let Some(t) = tools() else { return };
            let _ = std::fs::create_dir_all(&dir);
            for g in list {
                let to = picture_of(&dir, &g);
                if to.is_file() || t.thumbnail(&g.file, &to, 1.0, PICTURE_WIDTH).is_err() || !to.is_file() {
                    continue;
                }
                on_ui(move |a| {
                    let at = a.deleted.list.borrow().iter().position(|x| *x == g);
                    let rows = a.ui.global::<Deleted>().get_rows();
                    if let Some((i, row)) = at.and_then(|i| Some((i, rows.row_data(i)?))) {
                        rows.set_row_data(i, GoneRow { has_thumb: true, ..row });
                    }
                });
            }
        });
    }

    fn show_deleted(&self, list: Vec<Gone>, pictures: &Path) {
        let ui = self.ui.global::<Deleted>();
        ui.set_looking(false);
        let bytes = size_text(list.iter().map(|g| g.bytes).sum());
        ui.set_about(match list.len() {
            0 => "Clips you delete wait here".into(),
            1 => format!("1 clip waits here and takes up {bytes}").into(),
            n => format!("{n} clips wait here and take up {bytes}").into(),
        });
        self.deleted.chosen.borrow_mut().clear();
        ui.set_chosen(0);
        ui.set_rows(model(list.iter().map(|g| GoneRow {
            chosen: false,
            name: g.was.file_stem().unwrap_or_default().to_string_lossy().as_ref().into(),
            sub: format!(
                "{}  ·  {}  ·  {}",
                size_text(g.bytes),
                g.was.parent().map(file_name).unwrap_or_default(),
                when(g.when)
            )
            .into(),
            has_thumb: picture_of(pictures, g).is_file(),
        })));
        self.deleted.list.replace(list);
    }

    pub(crate) fn open_deleted(&self, open: bool) {
        self.end_preview();
        self.ui.global::<Deleted>().set_open(open);
        self.ui.global::<Deleted>().set_selecting(false);
        if open {
            self.find_deleted();
        } else {
            self.ui.global::<Deleted>().set_rows(model(Vec::<GoneRow>::new()));
        }
    }

    fn bring_back(&self, list: Vec<Gone>) {
        std::thread::spawn(move || {
            let failed = restore(&list);
            on_ui(move |a| {
                match (list.len(), failed) {
                    (1, 0) => a.toast(Kind::Done, "Restored", &file_name(&list[0].was)),
                    (n, 0) => a.toast(Kind::Done, &format!("{n} files restored"), "They are back where they were"),
                    (_, n) => a.toast(Kind::Problem, &format!("{n} not restored"), "Is there enough room on the drive?"),
                }
                a.find_clips();
                a.find_shots();
                if a.ui.global::<Deleted>().get_open() {
                    a.find_deleted();
                }
            });
        });
    }

    /// "Undo" right after deleting.
    pub(crate) fn undo_delete(&self, paths: Vec<PathBuf>) {
        std::thread::spawn(move || {
            let mut left: HashSet<PathBuf> = paths.into_iter().collect();
            // Newest first, so an older clip of the same name stays where it is.
            let mut list = bin::deleted(|was| left.contains(was));
            list.retain(|g| left.remove(&g.was));
            on_ui(move |a| match list.is_empty() {
                true => a.toast(Kind::Problem, "Not restored", "It is not in the Recycle Bin any more"),
                false => a.bring_back(list),
            });
        });
    }

    fn ask_erase(&self, list: Vec<Gone>) {
        if list.is_empty() {
            return;
        }
        let ask = self.ui.global::<Ask>();
        let one = list.len() == 1;
        ask.set_title(if one { "Delete it forever?".into() } else { format!("Delete {} clips forever?", list.len()).into() });
        ask.set_text(if one { file_name(&list[0].was).into() } else { "".into() });
        ask.set_detail(format!("This frees {} and can not be undone.", size_text(list.iter().map(|g| g.bytes).sum())).into());
        ask.set_action("Delete forever".into());
        self.ask(Question::Erase(list), true);
    }

    pub(crate) fn erase(&self, list: Vec<Gone>) {
        std::thread::spawn(move || {
            let failed = list.iter().filter(|g| g.erase().is_err()).count();
            on_ui(move |a| {
                if failed > 0 {
                    a.toast(Kind::Problem, &format!("{failed} not deleted"), "Another program is using it");
                }
                a.refresh_status();
                a.find_deleted();
            });
        });
    }

    /// One of them; -1 those that are chosen, -2 all.
    fn gone(&self, i: i32) -> Vec<Gone> {
        let (list, chosen) = (self.deleted.list.borrow(), self.deleted.chosen.borrow());
        match i {
            -2 => list.clone(),
            -1 => list.iter().enumerate().filter(|(i, _)| chosen.contains(i)).map(|(_, g)| g.clone()).collect(),
            i => list.get(i as usize).cloned().into_iter().collect(),
        }
    }

    fn choose_gone(&self, change: impl FnOnce(&mut HashSet<usize>, usize)) {
        let (ui, list) = (self.ui.global::<Deleted>(), self.deleted.list.borrow());
        let mut chosen = self.deleted.chosen.borrow_mut();
        change(&mut chosen, list.len());
        let rows = ui.get_rows();
        for (i, row) in rows.iter().enumerate() {
            let on = chosen.contains(&i);
            if row.chosen != on {
                rows.set_row_data(i, GoneRow { chosen: on, ..row });
            }
        }
        ui.set_chosen(chosen.len() as i32);
        ui.set_chosen_size(size_text(chosen.iter().filter_map(|i| list.get(*i)).map(|g| g.bytes).sum()).into());
    }

    pub(crate) fn connect_deleted(&self) {
        let d = self.ui.global::<Deleted>();
        d.set_rows(VecModel::from_slice(&[]));
        d.on_show(|| with_app(|a| a.open_deleted(true)));
        d.on_close(|| with_app(|a| a.open_deleted(false)));
        d.on_restore(|i| with_app(|a| a.bring_back(a.gone(i))));
        d.on_choose(|i| {
            with_app(|a| {
                a.choose_gone(|c, _| {
                    if !c.remove(&(i as usize)) {
                        c.insert(i as usize);
                    }
                })
            })
        });
        d.on_choose_all(|on| with_app(|a| a.choose_gone(|c, n| *c = if on { (0..n).collect() } else { HashSet::new() })));
        d.set_forever(self.settings.borrow().delete_forever);
        d.on_switch_forever(|| {
            with_app(|a| {
                let on = !a.settings.borrow().delete_forever;
                a.settings.borrow_mut().delete_forever = on;
                a.save();
                a.ui.global::<Deleted>().set_forever(on);
            })
        });
        d.on_erase(|i| with_app(|a| a.ask_erase(a.gone(i))));
        d.on_picture(|i| {
            let mut image = Image::default();
            with_app(|a| {
                if let Some(g) = a.gone(i).first() {
                    image = Image::load_from_path(&picture_of(&a.data.join(PICTURES), g)).unwrap_or_default();
                }
            });
            image
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_clips_of_our_folders() {
        let p = Places { clips_dir: r"D:\Clips".into(), files: vec![r"E:\one.mkv".into()], ..Places::default() };
        assert!(ours(&p, Path::new(r"D:\Clips\Cuphead\a.mp4")) && ours(&p, Path::new(r"E:\one.mkv")));
        assert!(!ours(&p, Path::new(r"D:\Clips\notes.txt")) && !ours(&p, Path::new(r"E:\two.mkv")));
        assert!(!ours(&p, Path::new(r"D:\Clips2\a.mp4")) && !ours(&Places::default(), Path::new(r"C:\a.mp4")));
    }
}
