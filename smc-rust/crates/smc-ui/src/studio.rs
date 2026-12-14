//! Themes: ours, those the user made, those taken from the community (community.rs), and the page where one is made.

use std::cell::{Cell, RefCell};
use std::hash::{BuildHasher, RandomState};

use slint::{Color, ComponentHandle, Image, Model, Rgba8Pixel, SharedPixelBuffer};
use smc_core::theme::{blend, by_id, clean, hls, nearest, themes, Palette, Rgb, MINE, MOST_MIXED, ROLES, ROLE_ORDER};
use smc_win::capture::Picture;
use smc_win::files;

use crate::{color, model, paint, with_app, App, Colors, Kind, RoleRow, Setup, Studio as Ui, ThemeTile};

const MOST_OWN: usize = 30;
const PAST: usize = 60;
const DISC: u32 = 432;
/// The place of the main colour in `ROLES`.
const ACCENT: usize = 8;
/// Chosen things, and the words on them.
const SOFT: usize = 11;

#[derive(Default)]
pub(crate) struct Studio {
    /// All there are, in the order they are shown.
    all: RefCell<Vec<Palette>>,
    /// The one that is being made. It stays when the user goes elsewhere.
    draft: RefCell<Option<Palette>>,
    past: RefCell<Vec<Palette>>,
    /// As it was before the hand began to move.
    before: RefCell<Option<Palette>>,
    role: Cell<usize>,
    stop: Cell<usize>,
    wells: RefCell<Vec<Rgb>>,
}

pub(crate) fn rgb(c: Color) -> Rgb {
    Rgb(c.red(), c.green(), c.blue())
}

pub(crate) fn hex(c: Color) -> String {
    rgb(c).hex()
}

fn typed(t: &str) -> Option<Rgb> {
    let t = t.trim().trim_start_matches('#');
    if !t.is_ascii() {
        return None;
    }
    // "F0A" is "FF00AA"
    let t: String = if t.len() == 3 { t.chars().flat_map(|c| [c, c]).collect() } else { t.into() };
    Rgb::parse(&format!("#{t}"))
}

/// Every colour in a circle: around it the hue, outwards stronger.
fn disc() -> Image {
    thread_local! { static DONE: RefCell<Option<Image>> = const { RefCell::new(None) }; }
    if let Some(i) = DONE.with_borrow(Clone::clone) {
        return i;
    }
    let mut p = SharedPixelBuffer::<Rgba8Pixel>::new(DISC, DISC);
    let half = DISC as f32 / 2.0;
    for (i, to) in p.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = ((i as u32 % DISC) as f32 + 0.5 - half, (i as u32 / DISC) as f32 + 0.5 - half);
        let far = x.hypot(y);
        let c = Color::from_hsva(y.atan2(x).to_degrees().rem_euclid(360.0), (far / half).min(1.0), 1.0, 1.0);
        *to = Rgba8Pixel::new(c.red(), c.green(), c.blue(), ((half - far).clamp(0.0, 1.0) * 255.0) as u8);
    }
    let i = Image::from_rgba8(p);
    DONE.set(Some(i.clone()));
    i
}

/// What a window with a colour wheel needs.
pub(crate) fn equip(c: &Colors) {
    c.set_disc(disc());
    c.on_hex(|c| hex(c).into());
    c.on_is_color(|t| typed(&t).is_some());
    c.on_read(|t| typed(&t).map(color).unwrap_or_default());
}

fn run_colors(list: &[Rgb], one: Rgb) -> Vec<Color> {
    if list.len() < 2 { vec![color(one)] } else { list.iter().copied().map(color).collect() }
}

/// The page of a theme: one colour, or several that run into each other.
pub(crate) fn page_colors(p: &Palette) -> Vec<Color> {
    run_colors(&p.backdrop, p.bg_base)
}

pub(crate) fn side_colors(p: &Palette) -> Vec<Color> {
    run_colors(&p.side, p.bg_sidebar)
}

/// "my-1|SMC1;..." as it is kept in the settings.
fn kept(line: &str) -> Option<Palette> {
    let (id, code) = line.split_once('|')?;
    id.starts_with(MINE).then(|| Palette::from_code(code, id)).flatten()
}

pub(crate) fn random() -> u64 {
    RandomState::new().hash_one(0)
}

/// A theme nobody has seen, but one that can be read.
fn surprise() -> Palette {
    let n = random();
    let part = |i: u32| f64::from((n >> (i * 8)) as u8) / 255.0;
    let (hue, light) = (part(0), part(1) > 0.72);
    let ground = if light { hls(hue, 0.90 + part(2) * 0.07, 0.5 + part(3) * 0.4) } else { hls(hue, 0.035 + part(2) * 0.07, 0.35 + part(3) * 0.5) };
    let way = hue + [0.5, 0.42, 0.33, 0.08, 0.62][(part(4) * 4.99) as usize];
    let accent = if light { hls(way, 0.36, 0.75) } else { hls(way, 0.66, 0.9) };
    let second = if light { hls(way + 0.15, 0.40, 0.7) } else { hls(way + 0.15, 0.68, 0.85) };
    let mut p = Palette::grown(ground, accent, second);
    if part(5) > 0.45 {
        let other = |by: f64| if light { hls(hue + by, 0.92, 0.7) } else { hls(hue + by, 0.09, 0.6) };
        p.backdrop = vec![ground, other(0.12), other(-0.12)];
        p.backdrop.truncate(2 + (part(6) * 1.99) as usize);
        p.angle = (part(7) * 359.0) as u16;
        if part(6) > 0.6 {
            (p.side, p.side_angle) = (vec![p.bg_sidebar, other(0.12)], 180);
        }
    }
    p.settle();
    p.make_readable();
    p
}

/// A theme as a small window in its own colours.
pub(crate) fn tile(t: &Palette) -> ThemeTile {
    ThemeTile {
        name: t.name.as_str().into(),
        by: t.by.as_str().into(),
        own: t.id.starts_with(MINE),
        base: model(page_colors(t)),
        angle: f32::from(t.angle),
        side: model(side_colors(t)),
        side_angle: f32::from(t.side_angle),
        surface: color(t.bg_elevated),
        card: color(t.card),
        accent: color(t.accent),
        secondary: color(t.accent_secondary),
        ink: color(t.text_primary),
    }
}

impl App {
    /// Ours, then the user's own, then those taken from the community.
    pub(crate) fn gather_looks(&self) {
        let own: Vec<Palette> = self.settings.borrow().own_themes.iter().filter_map(|l| kept(l)).collect();
        let taken: Vec<Palette> = self.settings.borrow().taken_themes.iter().filter_map(|l| crate::community::taken(l)).collect();
        let all: Vec<Palette> = themes().into_iter().chain(own).chain(taken).collect();
        self.ui.global::<Setup>().set_themes(model(all.iter().map(tile)));
        self.studio.all.replace(all);
    }

    /// One of them; the first if there is none like that.
    pub(crate) fn look_at(&self, index: usize) -> Palette {
        self.studio.all.borrow().get(index).cloned().unwrap_or_else(|| by_id(""))
    }

    pub(crate) fn looks_count(&self) -> usize {
        self.studio.all.borrow().len()
    }

    /// The one in use.
    pub(crate) fn look(&self) -> Palette {
        self.look_at(self.saved_theme())
    }

    pub(crate) fn find_look(&self, id: &str) -> Option<usize> {
        self.studio.all.borrow().iter().position(|t| t.id == id)
    }

    /// Save one among the user's own; it gets an id if it has none.
    fn store_look(&self, p: &mut Palette) {
        if !p.id.starts_with(MINE) {
            p.id = format!("{MINE}{:012x}", random() >> 16);
        }
        let line = format!("{}|{}", p.id, p.code());
        {
            let own = &mut self.settings.borrow_mut().own_themes;
            let head = format!("{}|", p.id);
            match own.iter_mut().find(|l| l.starts_with(&head)) {
                Some(old) => *old = line,
                None => own.push(line),
            }
            if own.len() > MOST_OWN {
                own.remove(0);
            }
        }
        self.gather_looks();
        self.save();
    }

    /// The same, and use it.
    fn keep_look(&self, mut p: Palette) {
        self.store_look(&mut p);
        let at = self.find_look(&p.id).unwrap_or(0);
        // Welcome Setup only keeps it once it is finished.
        if !self.ui.global::<Setup>().get_open() {
            self.settings.borrow_mut().theme_id = p.id;
        }
        self.save();
        self.show_theme(at);
    }

    // ---------------------------------------------------------------------- making one

    /// `index`: one of the user's own, to change it; -1: a new one, beginning with what is in use.
    pub(crate) fn open_studio(&self, index: i32) {
        let setup = self.ui.global::<Setup>();
        let old = usize::try_from(index).ok().map(|i| self.look_at(i)).filter(|p| p.id.starts_with(MINE));
        let wanted = old.as_ref().map(|o| o.id.clone()).unwrap_or_default();
        let left = self.studio.draft.take().filter(|d| d.id == wanted);
        let p = left.or(old).unwrap_or_else(|| {
            let mut p = self.look_at(setup.get_theme() as usize);
            (p.id, p.name, p.by) = Default::default();
            p
        });
        let ui = self.ui.global::<Ui>();
        ui.set_has_old(!p.id.is_empty());
        ui.set_name(p.name.as_str().into());
        ui.set_by(p.by.as_str().into());
        self.studio.past.take();
        self.studio.before.take();
        self.studio.role.set(0);
        self.studio.stop.set(0);
        self.studio.draft.replace(Some(p));
        ui.set_open(true);
        self.show_studio();
    }

    /// Back to the theme that is in use. What was made is still there the next time.
    pub(crate) fn close_studio(&self) {
        let ui = self.ui.global::<Ui>();
        if ui.get_open() {
            self.note_names();
            ui.set_open(false);
            let setup = self.ui.global::<Setup>();
            let at = if setup.get_open() { setup.get_theme() as usize } else { self.saved_theme() };
            self.show_theme(at);
        }
    }

    fn note_names(&self) {
        let ui = self.ui.global::<Ui>();
        if let Some(p) = &mut *self.studio.draft.borrow_mut() {
            p.name = clean(&ui.get_name());
            p.by = clean(&ui.get_by());
        }
    }

    fn show_studio(&self) {
        let (ui, s) = (self.ui.global::<Ui>(), &self.studio);
        let Some(p) = s.draft.borrow().clone() else { return };
        paint(&self.ui.global(), &p);
        let role = s.role.get();
        let row = |i: usize| {
            let id = ROLE_ORDER[i];
            RoleRow { id: id as i32, name: ROLES[id].into(), tint: color(p.role(id)) }
        };
        let rows = ui.get_roles();
        if rows.row_count() == ROLES.len() {
            // In place: otherwise the list would be built anew with every move of the hand.
            (0..ROLES.len()).filter(|i| rows.row_data(*i) != Some(row(*i))).for_each(|i| rows.set_row_data(i, row(i)));
        } else {
            ui.set_roles(model((0..ROLES.len()).map(row)));
        }
        ui.set_role(role as i32);
        ui.set_role_name(ROLES[role].into());
        let (stops, angle) = if role == 1 { (side_colors(&p), p.side_angle) } else { (page_colors(&p), p.angle) };
        s.stop.set(s.stop.get().min(stops.len() - 1));
        ui.set_value(if role <= 1 { stops[s.stop.get()] } else { color(p.role(role)) });
        let old = ui.get_stops();
        if old.row_count() == stops.len() {
            stops.iter().enumerate().for_each(|(i, c)| old.set_row_data(i, *c));
        } else {
            ui.set_stops(model(stops));
        }
        ui.set_stop(s.stop.get() as i32);
        ui.set_angle(f32::from(angle));
        ui.set_problem(p.faint().unwrap_or_default().into());
        ui.set_can_undo(!s.past.borrow().is_empty());
        let wells = s.wells.borrow();
        ui.set_wells(model((0..MOST_MIXED).map(|i| wells.get(i).copied().map(color).unwrap_or_default())));
        ui.set_filled(wells.len() as i32);
        ui.set_mixed(color(blend(&wells)));
    }

    /// Change the theme. `moving`: the hand has not let go yet, so all of it becomes one step back.
    fn design(&self, moving: bool, f: impl FnOnce(&mut Palette)) {
        {
            let mut draft = self.studio.draft.borrow_mut();
            let Some(p) = &mut *draft else { return };
            self.studio.before.borrow_mut().get_or_insert_with(|| p.clone());
            f(p);
            p.settle();
        }
        if !moving {
            self.step_done();
        }
        self.show_studio();
    }

    fn step_done(&self) {
        let Some(old) = self.studio.before.take() else { return };
        if self.studio.draft.borrow().as_ref() != Some(&old) {
            let mut past = self.studio.past.borrow_mut();
            past.push(old);
            if past.len() > PAST {
                past.remove(0);
            }
            self.ui.global::<Ui>().set_can_undo(true);
        }
    }

    fn set_tint(&self, c: Rgb, moving: bool) {
        let (role, stop) = (self.studio.role.get(), self.studio.stop.get());
        self.design(moving, |p| {
            if let Some(s) = p.run(role).and_then(|(list, _)| list.get_mut(stop)) {
                *s = c;
                return;
            }
            p.set_role(role, c);
            if role == SOFT && p.soft_text.contrast(c) < 2.6 {
                p.soft_text = nearest(p.soft_text, &[c], 3.5);
            }
            if role == ACCENT && p.accent_text.contrast(c) < 3.0 {
                p.accent_text = Palette::grown(p.bg_base, c, c).accent_text; // or its buttons could not be read
            }
        });
    }

    fn save_studio(&self) {
        self.note_names();
        let Some(mut p) = self.studio.draft.take() else { return };
        if p.name.is_empty() {
            let own = self.settings.borrow().own_themes.len();
            p.name = if own == 0 { "My theme".into() } else { format!("My theme {}", own + 1) };
        }
        self.ui.global::<Ui>().set_open(false);
        let name = p.name.clone();
        self.keep_look(p);
        self.toast(Kind::Done, "Your theme is saved", &name);
    }

    fn remove_look(&self) {
        let Some(p) = self.studio.draft.take() else { return };
        self.ui.global::<Ui>().set_open(false);
        self.settings.borrow_mut().own_themes.retain(|l| !l.starts_with(&format!("{}|", p.id)));
        self.gather_looks();
        self.save();
        self.show_theme(self.saved_theme());
        self.toast(Kind::Done, "Deleted", &p.name);
    }

    fn paste_code(&self) {
        let text = files::paste_text().unwrap_or_default();
        let Some(new) = text.lines().find_map(|l| Palette::from_code(l, "")) else {
            return self.toast(Kind::Info, "No theme to paste", "Copy the code of a theme first. It begins with SMC1");
        };
        let ui = self.ui.global::<Ui>();
        ui.set_name(new.name.as_str().into());
        ui.set_by(new.by.as_str().into());
        self.design(false, |p| *p = Palette { id: std::mem::take(&mut p.id), ..new });
    }

    /// A part of the window as a picture: left, top, width and height.
    pub(crate) fn window_part(&self, part: [f32; 4]) -> Option<Picture> {
        let (all, scale) = (self.ui.window().take_snapshot().ok()?, self.ui.window().scale_factor());
        let [x, y, w, h] = part.map(|v| v * scale);
        if w < 10.0 || h < 10.0 || x < 0.0 || y < 0.0 || x + w > all.width() as f32 || y + h > all.height() as f32 {
            return None;
        }
        let [x, y, w, h] = [x, y, w, h].map(|v| v as u32);
        let row = |r: u32| &all.as_slice()[((y + r) * all.width() + x) as usize..][..w as usize];
        let data = (0..h).flat_map(row).flat_map(|p| [p.b, p.g, p.r, 255]).collect();
        Some(Picture { width: w, height: h, data })
    }

    /// The sample as a picture: only made-up things are on it.
    fn sample_picture(&self) -> Option<Picture> {
        let ui = self.ui.global::<Ui>();
        // Not if it is partly scrolled away: then something else is there.
        (ui.get_py() >= 60.0).then(|| self.window_part([ui.get_px(), ui.get_py(), ui.get_pw(), ui.get_ph()])).flatten()
    }

    fn suggest(&self) {
        self.note_names();
        let Some(mut p) = self.studio.draft.borrow().clone() else { return };
        if p.name.is_empty() {
            return self.toast(Kind::Info, "Give it a name first", "At the top of this page");
        }
        if let Some(why) = p.faint() {
            return self.toast(Kind::Info, why, "Press \"Fix it for me\", then publish it");
        }
        if !self.may_publish(&p.id) {
            return;
        }
        if crate::cloud::there() {
            // What everybody has is also kept here, so that it can be changed later.
            self.store_look(&mut p);
            self.studio.draft.replace(Some(p.clone()));
            self.ui.global::<Ui>().set_has_old(true);
        }
        if self.suggest_theme(&p, self.sample_picture()) {
            self.ui.global::<Ui>().set_sending(true);
        } else {
            let done = files::copy_text(&p.code()).is_ok();
            self.toast(Kind::Info, "This SMC can not send it", if done { "Its code is copied: give it to the developer" } else { "" });
        }
    }

    /// The suggestion went out, or not.
    pub(crate) fn suggested(&self, result: Result<(), String>, id: &str, name: &str) {
        self.ui.global::<Ui>().set_sending(false);
        match result {
            Ok(()) => {
                self.wait_for_answer(id, &format!("Theme: {name}"));
                self.toast(Kind::Done, "Sent to the developer", "Press Save too, so that you keep it");
            }
            Err(e) => self.toast(Kind::Problem, "Not sent", &e),
        }
    }

    fn copy_code(&self) {
        self.note_names();
        let Some(mut p) = self.studio.draft.borrow().clone() else { return };
        if p.name.is_empty() {
            p.name = "My theme".into();
        }
        match files::copy_text(&p.code()) {
            Ok(()) => self.toast(Kind::Done, "Code copied", "A friend opens \"Make your own\" and pastes it there"),
            Err(e) => self.toast(Kind::Problem, "Not copied", &e.message()),
        }
    }

    pub(crate) fn connect_studio(&self) {
        equip(&self.ui.global());
        self.ui.global::<Setup>().on_make_theme(|i| with_app(|a| a.open_studio(i)));
        let ui = self.ui.global::<Ui>();
        ui.on_pick_role(|i| {
            with_app(|a| {
                a.studio.role.set((i.max(0) as usize).min(ROLES.len() - 1));
                a.studio.stop.set(0);
                a.show_studio();
            })
        });
        ui.on_set_color(|c| with_app(|a| a.set_tint(rgb(c), true)));
        ui.on_settled(|| with_app(App::step_done));
        ui.on_pick_stop(|i| {
            with_app(|a| {
                a.studio.stop.set(i as usize);
                a.show_studio();
            })
        });
        ui.on_add_stop(|| {
            with_app(|a| {
                a.design(false, |p| {
                    let role = a.studio.role.get();
                    let (one, accent) = (p.role(role), p.accent);
                    let Some((list, _)) = p.run(role) else { return };
                    if list.is_empty() {
                        list.push(one);
                    }
                    // Close to what is there, so that nothing jumps.
                    let last = list[list.len() - 1];
                    list.push(last.mix(accent, 0.22));
                    a.studio.stop.set(list.len() - 1);
                })
            })
        });
        ui.on_remove_stop(|| {
            with_app(|a| {
                let (at, role) = (a.studio.stop.get(), a.studio.role.get());
                a.design(false, |p| {
                    let Some((list, _)) = p.run(role) else { return };
                    if at < list.len() {
                        list.remove(at);
                    }
                    if let [one] = list[..] {
                        list.clear();
                        p.set_role(role, one);
                    }
                })
            })
        });
        ui.on_turn(|v| {
            with_app(|a| {
                let role = a.studio.role.get();
                a.design(true, |p| {
                    if let Some((_, angle)) = p.run(role) {
                        *angle = v.clamp(0.0, 359.0) as u16;
                    }
                })
            })
        });
        ui.on_pour(|i| {
            with_app(|a| {
                let now = rgb(a.ui.global::<Ui>().get_value());
                {
                    let mut w = a.studio.wells.borrow_mut();
                    match w.get_mut(i as usize) {
                        Some(old) => *old = now,
                        None => w.push(now),
                    }
                }
                a.show_studio();
            })
        });
        ui.on_empty_wells(|| {
            with_app(|a| {
                a.studio.wells.take();
                a.show_studio();
            })
        });
        ui.on_use_mixed(|| {
            with_app(|a| {
                let c = blend(&a.studio.wells.borrow());
                a.set_tint(c, false);
            })
        });
        ui.on_mend(|| with_app(|a| a.design(false, Palette::make_readable)));
        ui.on_undo(|| {
            with_app(|a| {
                let old = a.studio.past.borrow_mut().pop();
                if old.is_some() {
                    a.studio.draft.replace(old);
                }
                a.studio.before.take();
                a.show_studio();
            })
        });
        ui.on_surprise(|| with_app(|a| a.design(false, |p| *p = Palette { id: std::mem::take(&mut p.id), ..surprise() })));
        ui.on_match_rest(|| {
            with_app(|a| {
                a.design(false, |p| {
                    let new = Palette::grown(p.bg_base, p.accent, p.accent_secondary);
                    *p = Palette { id: std::mem::take(&mut p.id), backdrop: std::mem::take(&mut p.backdrop), angle: p.angle,
                        side: std::mem::take(&mut p.side), side_angle: p.side_angle, ..new };
                    p.settle();
                    p.make_readable();
                })
            })
        });
        ui.on_copy_code(|| with_app(App::copy_code));
        ui.on_paste_code(|| with_app(App::paste_code));
        ui.set_can_publish(crate::cloud::there());
        ui.on_suggest(|| with_app(App::suggest));
        ui.on_save(|| with_app(App::save_studio));
        ui.on_cancel(|| with_app(App::close_studio));
        ui.on_remove(|| with_app(App::remove_look));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surprises_can_be_read_and_kept() {
        for _ in 0..300 {
            let p = surprise();
            let fine = p.text_primary.contrast(p.bg_surface) >= 4.5 && p.accent_text.contrast(p.accent) >= 3.0;
            assert!(fine, "{}", Palette { name: "x".into(), ..p }.code());
        }
        let p = Palette { name: "Mine".into(), ..surprise() };
        let back = kept(&format!("my-7|{}", p.code())).unwrap();
        assert_eq!((back.id.as_str(), back.bg_surface, back.backdrop), ("my-7", p.bg_surface, p.backdrop));
        assert!(kept("cyber_neon|SMC1").is_none());
    }

    #[test]
    fn reads_what_people_type() {
        let (a, b) = (Some(Rgb(0x19, 0xE6, 0xFF)), Some(Rgb(255, 0, 0xAA)));
        assert_eq!((typed(" 19e6ff "), typed("#F0a"), typed("red!"), typed("لون")), (a, b, None, None));
    }
}
