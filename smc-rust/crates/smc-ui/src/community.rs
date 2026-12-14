//! Themes people made for everybody: look at them, take one with a click, give it a score. They come from the server
//! of SMC, or, without one, from a text file of the project (`themes.txt`), then without scores.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::time::{Duration, Instant};

use slint::{ComponentHandle, TimerMode};
use smc_core::theme::{shared, Palette, MINE as OWN, SHARED};
use smc_json::{parse, to_string_pretty, Value};
use smc_win::http;

use crate::studio::{random, tile};
use crate::{cloud, model, on_ui, with_app, App, Community as Ui, Kind, LookCard, OwnLook, Setup, Studio};

/// The page of the window.
pub(crate) const PAGE: i32 = 7;
/// What came the last time, so that the page is never empty. One for each way they come.
const FILES: [&str; 2] = ["themes.txt", "community.json"];
const MINE: &str = "ratings.json";
const LIST: &str = "https://raw.githubusercontent.com/Sww10/SMC-super-mega-clip/main/themes.txt";
/// Until there was a connection for the first time.
const FIRST: &str = include_str!("../../../../themes.txt");
const FIRST_LOOK: Duration = Duration::from_secs(20);
const NEXT_LOOK: Duration = Duration::from_secs(12 * 3600);
/// Whoever opens the page wants to see what is new, but not with every click.
const FRESH: Duration = Duration::from_secs(60);
/// So many taken ones stay among the user's themes.
const KEEP: usize = 8;
/// So many of one person are out there at once. The server counts too.
const MOST_OUT: usize = 5;

#[derive(Clone, Debug, PartialEq)]
struct Look {
    /// What the server calls it; empty without one.
    id: String,
    theme: Palette,
    at: i64,
    sum: i64,
    votes: i64,
}

#[derive(Default)]
pub(crate) struct Community {
    all: RefCell<Vec<Look>>,
    /// The scores the user gave.
    mine: RefCell<HashMap<String, i64>>,
    asked: Cell<Option<Instant>>,
    timer: slint::Timer,
}

/// What a server or a file says.
fn read(text: &str) -> Vec<Look> {
    let plain = |theme| Look { id: String::new(), theme, at: 0, sum: 0, votes: 0 };
    let Ok(v) = parse(text) else {
        // The newest stand at the end of the file.
        return shared(text).into_iter().rev().map(plain).collect();
    };
    let number = |t: &Value, k| t.get(k).and_then(Value::as_i64).unwrap_or(0).max(0);
    let one = |t: &Value| {
        let theme = shared(t.get("code")?.as_str()?).pop()?;
        let id = t.get("id")?.as_str()?;
        // It becomes part of an address.
        let fine = id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
        fine.then(|| Look { id: id.into(), theme, at: number(t, "at"), sum: number(t, "sum"), votes: number(t, "votes") })
    };
    v.get("themes").and_then(Value::as_arr).unwrap_or_default().iter().filter_map(one).collect()
}

/// One 10 from a friend is not better than a 9 from fifty people.
fn weight(l: &Look) -> f64 {
    (l.sum as f64 + 4.0 * 6.5) / (l.votes as f64 + 4.0)
}

fn score(l: &Look) -> String {
    if l.votes == 0 { String::new() } else { format!("{:.1}", l.sum as f64 / l.votes as f64) }
}

impl App {
    fn looks_file(&self) -> std::path::PathBuf {
        self.data.join(FILES[cloud::there() as usize])
    }

    pub(crate) fn start_community(&self) {
        let mine = std::fs::read_to_string(self.data.join(MINE)).ok().and_then(|t| parse(&t).ok());
        let list = mine.as_ref().and_then(Value::as_obj).unwrap_or_default();
        self.community.mine.replace(list.iter().filter_map(|(k, v)| Some((k.clone(), v.as_i64()?))).collect());
        let old = std::fs::read_to_string(self.looks_file()).map(|t| read(&t)).unwrap_or_default();
        self.community.all.replace(if old.is_empty() { read(FIRST) } else { old });
        self.show_community();
        self.community.timer.start(TimerMode::SingleShot, FIRST_LOOK, || {
            with_app(|a| {
                a.fetch_community();
                a.community.timer.start(TimerMode::Repeated, NEXT_LOOK, || with_app(App::fetch_community));
            })
        });
    }

    fn fetch_community(&self) {
        self.community.asked.set(Some(Instant::now()));
        self.ui.global::<Ui>().set_loading(true);
        std::thread::spawn(|| {
            let got = if cloud::there() {
                cloud::call("/v1/themes", None).map(|v| to_string_pretty(&v)).ok()
            } else if let Ok(f) = std::env::var("SMC_THEMES") {
                std::fs::read_to_string(f).ok()
            } else {
                let a = http::send("GET", LIST, &[], http::Body::default(), |_, _| true).ok();
                a.filter(|a| a.status == 200).map(|a| a.text)
            };
            on_ui(move |a| {
                let ui = a.ui.global::<Ui>();
                ui.set_loading(false);
                // The old ones are still there to choose from.
                ui.set_offline(got.is_none() && cloud::there());
                if let Some(text) = got {
                    let _ = std::fs::write(a.looks_file(), &text);
                    a.community.all.replace(read(&text));
                    a.show_community();
                }
            });
        });
    }

    pub(crate) fn show_community(&self) {
        let ui = self.ui.global::<Ui>();
        let (all, mine) = (self.community.all.borrow(), self.community.mine.borrow());
        let used = self.look().id;
        let mut order: Vec<usize> = (0..all.len()).collect();
        if ui.get_sort() == 0 {
            order.sort_by(|a, b| weight(&all[*b]).total_cmp(&weight(&all[*a])).then(all[*b].at.cmp(&all[*a].at)));
        } else {
            order.sort_by_key(|i| std::cmp::Reverse(all[*i].at));
        }
        let ours: Vec<String> = self.settings.borrow().shared_themes.iter().filter_map(|l| Some(l.split_once('|')?.1.into())).collect();
        let out = all.iter().filter(|l| ours.contains(&l.id)).count();
        ui.set_out(if out == 0 { String::new() } else { format!("{out} of {MOST_OUT} in Community") }.into());
        ui.set_ready(cloud::there());
        ui.set_rated(all.iter().any(|l| !l.id.is_empty()));
        let setup = self.ui.global::<Setup>();
        setup.set_looks(model(order.iter().map(|i| {
            let (l, mut t) = (&all[*i], tile(&all[*i].theme));
            if l.votes > 0 {
                t.by = format!("{}  ★ {}", t.by, score(l)).into();
            }
            t
        })));
        setup.set_look_ids(model(order.iter().map(|i| *i as i32)));
        ui.set_own(model(self.own_looks().into_iter().map(|(at, p)| {
            let out = self.shared_as(&p.id);
            let there = out.as_ref().and_then(|id| all.iter().find(|l| l.id == *id));
            OwnLook {
                at: at as i32,
                look: tile(&p),
                state: match (&out, there) {
                    // It is the same as one that is there already.
                    (None, _) if all.iter().any(|l| l.theme.code() == p.code()) => 3,
                    (None, _) => 0,
                    (_, Some(l)) if l.theme.code() != p.code() => 2,
                    _ => 1,
                },
                score: there.map(score).unwrap_or_default().into(),
            }
        })));
        ui.set_cards(model(order.into_iter().map(|i| {
            let l = &all[i];
            LookCard {
                id: i as i32,
                look: tile(&l.theme),
                score: score(l).into(),
                votes: l.votes as i32,
                mine: mine.get(&l.id).copied().unwrap_or(0) as i32,
                used: l.theme.id == used,
                can_rate: !l.id.is_empty(),
                yours: ours.contains(&l.id),
            }
        })));
    }

    pub(crate) fn open_community(&self) {
        if self.community.asked.get().is_none_or(|t| t.elapsed() > FRESH) {
            self.fetch_community();
        }
        self.show_community();
        self.open_page(PAGE);
    }

    /// The user's own themes, and where they stand among all.
    fn own_looks(&self) -> Vec<(usize, Palette)> {
        (0..).map(|i| (i, self.look_at(i))).take(self.looks_count()).filter(|l| l.1.id.starts_with(OWN)).collect()
    }

    /// What the server calls one of the user's own, if everybody has it.
    pub(crate) fn shared_as(&self, own: &str) -> Option<String> {
        let s = self.settings.borrow();
        s.shared_themes.iter().filter_map(|l| l.split_once('|')).find(|l| l.0 == own).map(|l| l.1.to_string())
    }

    /// Whether one more may go out. Says why not.
    pub(crate) fn may_publish(&self, own: &str) -> bool {
        if !cloud::there() || self.shared_as(own).is_some() {
            return true;
        }
        let all = self.community.all.borrow();
        let out = self.settings.borrow().shared_themes.iter().filter(|l| all.iter().any(|a| l.ends_with(&format!("|{}", a.id)))).count();
        if out >= MOST_OUT {
            self.toast(Kind::Info, &format!("You have {MOST_OUT} themes in Community already"), "Remove one of them there, then publish this one");
        }
        out < MOST_OUT
    }

    /// Straight from the page, without opening it.
    fn publish_own(&self, at: usize) {
        let p = self.look_at(at);
        if let Some(why) = p.faint() {
            self.toast(Kind::Info, why, "Open it, press \"Fix it for me\", then publish it");
            return self.open_studio(at as i32);
        }
        if !self.may_publish(&p.id) {
            return;
        }
        if self.ui.global::<Ui>().get_busy() < 0 && self.suggest_theme(&p, None) {
            self.ui.global::<Ui>().set_busy(at as i32);
        }
    }

    /// It is out there, or not.
    pub(crate) fn published(&self, result: Result<(), String>, own: &str, id: &str, name: &str) {
        self.ui.global::<Ui>().set_busy(-1);
        let studio = self.ui.global::<Studio>();
        studio.set_sending(false);
        if let Err(why) = result {
            return self.toast(Kind::Problem, "Not published", &why);
        }
        {
            let list = &mut self.settings.borrow_mut().shared_themes;
            list.retain(|l| !l.starts_with(&format!("{own}|")));
            list.push(format!("{own}|{id}"));
        }
        self.save();
        // Seen at once; the list of the server follows within a minute.
        let mine = self.own_looks().into_iter().map(|l| l.1).find(|p| p.id == own);
        if let Some(theme) = mine.and_then(|p| shared(&p.code()).pop()) {
            let all = &mut *self.community.all.borrow_mut();
            match all.iter_mut().find(|l| l.id == id) {
                Some(l) => l.theme = theme,
                None => all.insert(0, Look { id: id.into(), theme, at: smc_share::links::now() as i64, sum: 0, votes: 0 }),
            }
        }
        self.toast(Kind::Done, &format!("“{name}” is in Community themes"), "Everybody can use it and rate it now");
        if studio.get_open() && !self.ui.global::<Setup>().get_open() {
            self.close_studio();
            self.open_page(PAGE);
        }
        self.show_community();
    }

    /// One of the user's own, or one on the list that was made here, also if its theme was deleted since.
    fn ask_back(&self, id: Option<String>) {
        let Some(id) = id else { return };
        let name = self.community.all.borrow().iter().find(|l| l.id == id).map(|l| l.theme.name.clone()).unwrap_or_default();
        self.ask_unpublish(id, name);
    }

    pub(crate) fn unpublish(&self, id: String) {
        let at = self.own_looks().into_iter().find(|l| self.shared_as(&l.1.id).as_ref() == Some(&id)).map_or(-1, |l| l.0 as i32);
        let body = Value::Obj(vec![("voter".into(), self.voter().into())]);
        self.ui.global::<Ui>().set_busy(at);
        std::thread::spawn(move || {
            let result = cloud::call(&format!("/v1/themes/{id}/remove"), Some(body));
            on_ui(move |a| {
                a.ui.global::<Ui>().set_busy(-1);
                match result {
                    Ok(_) => {
                        a.settings.borrow_mut().shared_themes.retain(|l| !l.ends_with(&format!("|{id}")));
                        a.save();
                        a.community.all.borrow_mut().retain(|l| l.id != id);
                        a.toast(Kind::Done, "Removed from Community", "It is still yours here");
                    }
                    Err(why) => a.toast(Kind::Problem, "It is still there", &why),
                }
                a.show_community();
            });
        });
    }

    /// In Welcome Setup: it is seen at once, and kept when the setup is finished.
    fn pick_in_setup(&self, i: usize) {
        let Some(theme) = self.keep_taken(i) else { return };
        self.gather_looks();
        self.show_theme(self.find_look(&theme.id).unwrap_or(0));
        self.ui.global::<Setup>().set_look_used(i as i32);
        self.blur_behind();
        self.blur_soon();
    }

    fn keep_taken(&self, i: usize) -> Option<Palette> {
        let theme = self.community.all.borrow().get(i).map(|l| l.theme.clone())?;
        {
            let s = &mut *self.settings.borrow_mut();
            // The one in use must not fall off the end.
            s.taken_themes.retain(|l| !l.starts_with(&format!("{}|", theme.id)));
            s.taken_themes.insert(0, format!("{}|{}", theme.id, theme.code()));
            s.taken_themes.truncate(KEEP);
        }
        self.save();
        Some(theme)
    }

    /// Use one. It stays among the user's themes, also without a connection and after it left the list.
    fn take_look(&self, i: usize) {
        let Some(theme) = self.keep_taken(i) else { return };
        self.settings.borrow_mut().theme_id.clone_from(&theme.id);
        self.save();
        self.gather_looks();
        self.show_theme(self.saved_theme());
        self.show_community();
    }

    /// Tells the votes apart, and which theme is the user's own. A number by chance, nothing about the person.
    pub(crate) fn voter(&self) -> String {
        if self.settings.borrow().voter.is_empty() {
            self.settings.borrow_mut().voter = format!("{:016x}{:016x}", random(), random());
            self.save();
        }
        self.settings.borrow().voter.clone()
    }

    fn rate_look(&self, i: usize, stars: i64) {
        let Some(id) = self.community.all.borrow().get(i).map(|l| l.id.clone()).filter(|id| !id.is_empty()) else { return };
        // Seen at once; put back if the server says no.
        let old = self.community.mine.borrow_mut().insert(id.clone(), stars);
        self.show_community();
        let body = Value::Obj(vec![("voter".into(), self.voter().into()), ("score".into(), stars.into())]);
        std::thread::spawn(move || {
            let result = cloud::call(&format!("/v1/themes/{id}/vote"), Some(body));
            on_ui(move |a| {
                match result {
                    Ok(v) => {
                        if let Some(l) = a.community.all.borrow_mut().iter_mut().find(|l| l.id == id) {
                            let n = |k| v.get(k).and_then(Value::as_i64).unwrap_or(0);
                            (l.sum, l.votes) = (n("sum"), n("votes"));
                        }
                        let mine = a.community.mine.borrow().iter().map(|(k, v)| (k.clone(), (*v).into())).collect();
                        let _ = std::fs::write(a.data.join(MINE), to_string_pretty(&Value::Obj(mine)));
                    }
                    Err(why) => {
                        {
                            let mine = &mut *a.community.mine.borrow_mut();
                            match old {
                                Some(o) => mine.insert(id, o),
                                None => mine.remove(&id),
                            };
                        }
                        a.toast(Kind::Info, "Your rating did not count", &why);
                    }
                }
                a.show_community();
            });
        });
    }

    pub(crate) fn connect_community(&self) {
        let ui = self.ui.global::<Ui>();
        ui.on_show(|| with_app(App::open_community));
        ui.on_close(|| with_app(|a| a.go(-1)));
        ui.on_use(|i| with_app(|a| a.take_look(i as usize)));
        ui.on_rate(|i, n| with_app(|a| a.rate_look(i as usize, n.clamp(1, 10).into())));
        ui.on_sorted(|| with_app(App::show_community));
        ui.on_again(|| with_app(App::fetch_community));
        ui.on_edit(|i| with_app(|a| a.open_studio(i)));
        ui.on_publish(|i| with_app(|a| a.publish_own(i as usize)));
        ui.on_take_back(|i| with_app(|a| a.ask_back(a.shared_as(&a.look_at(i as usize).id))));
        ui.on_take_back_card(|i| {
            with_app(|a| {
                let id = a.community.all.borrow().get(i as usize).map(|l| l.id.clone());
                a.ask_back(id);
            })
        });
        ui.on_pick_own(|i| {
            with_app(|a| {
                a.settings.borrow_mut().theme_id = a.look_at(i as usize).id;
                a.save();
                a.show_theme(i as usize);
                a.show_community();
            })
        });
        let setup = self.ui.global::<Setup>();
        setup.on_pick_look(|i| with_app(|a| a.pick_in_setup(i as usize)));
        setup.on_find_looks(|| {
            with_app(|a| {
                if a.community.asked.get().is_none_or(|t| t.elapsed() > FRESH) {
                    a.fetch_community();
                }
            })
        });
    }
}

/// Those the user took, as they stand in the settings.
pub(crate) fn taken(line: &str) -> Option<Palette> {
    let (id, code) = line.split_once('|')?;
    id.starts_with(SHARED).then(|| Palette::from_code(code, id)).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE: &str = "SMC1;super color;eng.osama;363030-2F2E2F-443C3A-2F2E2F-524944-645952-6D635C-473F3B-7B4B33-734D33-EAD4D6-B58B6B-405323-E1A890-BCB9B8-FF4D6A-FBBF24-546924-3C3534-F8B97B-836041;36;0F1219-3E3D3E-423331";

    #[test]
    fn a_list_without_a_server_is_read() {
        assert!(read(FIRST).is_empty(), "its explanation is no theme");
        let all = read(&format!("{FIRST}\n{LINE}\n"));
        assert_eq!((all.len(), all[0].theme.by.as_str()), (1, "eng.osama"));
        let l = &all[0].theme;
        assert_eq!(taken(&format!("{}|{}", l.id, l.code())).unwrap(), *l);
    }

    #[test]
    fn a_good_score_needs_people() {
        let code = read(LINE)[0].theme.code();
        let one = |id: &str, sum, votes| format!("{{\"id\":\"{id}\",\"code\":\"{code}\",\"at\":5,\"sum\":{sum},\"votes\":{votes}}}");
        let text = format!("{{\"themes\":[{},{},{},{{\"id\":\"x\"}}]}}", one("AAAA-BBBB", 10, 1), one("CCCC-DDDD", 450, 50), one("../x", 1, 1));
        let all = read(&text);
        assert_eq!(all.len(), 2, "broken ones are left out");
        assert!(weight(&all[1]) > weight(&all[0]));
        assert_eq!((score(&all[0]), score(&all[1])), ("10.0".into(), "9.0".into()));
        assert_eq!(read("{\"themes\":[]}"), []);
    }
}
