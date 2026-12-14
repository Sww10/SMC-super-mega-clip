//! Taking a screenshot: the whole screen, or a part that the user chooses and may draw on. The same window also
//! opens a picture that was saved before, to draw on that one.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use slint::winit_030::WinitWindowAccessor;
use slint::{ComponentHandle, Image, Model, PhysicalPosition, PhysicalSize, Rgba8Pixel, SharedPixelBuffer, SharedString, Timer, VecModel};
use smc_draw::{frame, sample, Back, Change, Dot, Mark, Pen, Rgb, Sheet, Words, PENS};
use smc_media::shots::{place, Shot};
use smc_win::capture::{take, Picture};
use smc_win::monitor::{self, Monitor};
use smc_win::{apps, files, screen, words};

use crate::draft::shown;
use crate::studio::{equip, hex, rgb};
use crate::{model, on_ui, paint, with_app, App, Kind, Patch, PickWindow};

/// How much light is left beside the part that is chosen, of 256.
const DARK: u32 = 135;
/// A hand that rests so long wants a perfect shape.
const REST: Duration = Duration::from_millis(850);
/// Smaller ones are letters, whatever they look like.
const LEAST: f32 = 56.0;
const PEN_NAMES: [&str; 7] = ["Pen", "Brush", "Marker", "Neon", "Rainbow", "Sticker", "Dots"];
/// Until the user chooses others.
const COLORS: [Rgb; 10] = [
    [255, 255, 255], [255, 59, 48], [255, 149, 0], [255, 214, 10], [52, 199, 89], [50, 213, 255], [10, 132, 255],
    [175, 82, 222], [255, 79, 163], [17, 17, 17],
];
/// So many fit into the bar.
const MOST_COLORS: usize = 16;
/// Room around a saved picture, for the buttons.
const ROOM: (u32, u32) = (80, 260);

/// What the user had chosen last time.
#[derive(Clone, Copy)]
struct Taste {
    pen: i32,
    color: i32,
    own: slint::Color,
    pen_size: f32,
    word_size: f32,
    back: i32,
    shaped: bool,
}

#[derive(Default)]
pub(crate) struct Pick {
    now: RefCell<Option<Picking>>,
    /// The part chosen last: on which monitor, and where.
    last: RefCell<Option<(String, [u32; 4])>>,
    taste: RefCell<Option<Taste>>,
}

/// The user is choosing a part of the screen, or drawing.
struct Picking {
    window: PickWindow,
    picture: Picture,
    sheet: RefCell<Sheet>,
    patches: Rc<VecModel<Patch>>,
    /// Where the mouse went down.
    from: RefCell<Dot>,
    /// What is selected, and the frame around it when the mouse went down.
    selected: RefCell<Vec<Rc<Mark>>>,
    frame: Cell<[f32; 4]>,
    /// How far the words that are written again were turned.
    turned: Cell<f32>,
    rest: Timer,
    on: Monitor,
    game: String,
    /// The windows that were on screen, to choose one with a click.
    places: Vec<[i32; 4]>,
    /// The window the user was in.
    before: isize,
}

pub(crate) fn image(p: &Picture, light: u32) -> Image {
    let mut b = SharedPixelBuffer::<Rgba8Pixel>::new(p.width, p.height);
    let l = |v: u8| (u32::from(v) * light / 256) as u8;
    for (to, from) in b.make_mut_slice().iter_mut().zip(p.data.as_chunks::<4>().0) {
        *to = Rgba8Pixel::new(l(from[2]), l(from[1]), l(from[0]), 255);
    }
    Image::from_rgba8(b)
}

fn points(data: &[u8], wide: usize, high: usize) -> Image {
    Image::from_rgba8(SharedPixelBuffer::clone_from_slice(data, wide as u32, high as u32))
}

/// "Cuphead - 2026-12-13 04-05-06"
fn title(game: &str, at: SystemTime) -> String {
    let t = screen::local(at);
    format!("{game} - {:04}-{:02}-{:02} {:02}-{:02}-{:02}", t.year, t.month, t.day, t.hour, t.minute, t.second)
}

/// The part of a monitor that a window covers: left, top, width, height.
fn within(m: &Monitor, [x, y, w, h]: [i32; 4]) -> Option<[u32; 4]> {
    let (left, top) = ((x - m.x).max(0), (y - m.y).max(0));
    let (right, bottom) = ((x + w - m.x).min(m.width as i32), (y + h - m.y).min(m.height as i32));
    (right > left && bottom > top).then(|| [left, top, right - left, bottom - top].map(|v| v as u32))
}

/// A picture in the middle of an empty monitor, a little higher because of the buttons. Also says where it is.
fn framed(p: &Picture, m: &Monitor) -> (Picture, [u32; 4]) {
    let (w, h) = (p.width.min(m.width), p.height.min(m.height));
    let (x, y) = ((m.width - w) / 2, (m.height - h) / 3);
    let mut data = [26u8, 24, 24, 255].repeat((m.width * m.height) as usize);
    for row in 0..h {
        let to = (((y + row) * m.width + x) * 4) as usize;
        let from = (row * p.width * 4) as usize;
        data[to..to + (w * 4) as usize].copy_from_slice(&p.data[from..from + (w * 4) as usize]);
    }
    (Picture { width: m.width, height: m.height, data }, [x, y, w, h])
}

/// Copy a picture first, because the user may be waiting to paste it, then save it. Not for the window's thread.
/// `edited`: made from another one, so it is shown afterwards. `copy`: what the settings say.
fn keep(p: &Picture, game: &str, clips_dir: &Path, edited: bool, copy: bool) {
    let copied = copy && files::copy_picture(&p.bmp()).is_ok();
    let to = place(clips_dir, game, &title(game, SystemTime::now()));
    let saved = to.parent().map_or(Ok(()), std::fs::create_dir_all).map_err(|e| e.to_string());
    let saved = saved.and_then(|()| p.save(&to).map_err(|e| e.message()));
    let game = game.to_string();
    on_ui(move |a| match saved {
        Ok(()) if edited => {
            a.toast(Kind::Done, "Saved as a new picture", if copied { "Press Ctrl+V to send it" } else { "" });
            a.open_shot(&to);
            a.find_shots();
        }
        Ok(()) => a.shot_saved(&to, &game, copied),
        Err(e) if copied => a.tell(Kind::Problem, "Only copied, not saved", &e),
        Err(e) => a.tell(Kind::Problem, "The screenshot was not saved", &e),
    });
}

impl App {
    /// A shortcut for screenshots was pressed. `game`: what is being played.
    pub(crate) fn shoot(&self, area: bool, game: String) {
        if self.pick.now.borrow().is_some() {
            return self.picked(); // the shortcut again takes what is chosen
        }
        let here = self.ui.window().is_visible() && screen::in_front() == Some(true);
        let watched = self.watched_game().filter(|_| here);
        if !area && watched.is_some() {
            return self.photo(); // the clip itself, without the buttons over it
        }
        let game = watched.unwrap_or(game);
        let (dir, copy) = (PathBuf::from(&self.settings.borrow().clips_dir), self.settings.borrow().copy_shots);
        let before = screen::front();
        std::thread::spawn(move || {
            let all = monitor::all();
            // The whole screen is the one with the game; a part is chosen where the mouse is.
            let at = if area { None } else { apps::foreground().map(|w| w.place) };
            let on = at.or_else(monitor::mouse).and_then(|p| monitor::at(&all, p)).or(all.first()).cloned();
            let Some(on) = on else { return };
            let places = if area { apps::places() } else { vec![] };
            match take(&on) {
                Err(e) => on_ui(move |a| a.tell(Kind::Problem, "No screenshot", &e.message())),
                Ok(p) if area => on_ui(move |a| a.choose_part(p, on, game, places, before, None)),
                Ok(p) => keep(&p, &game, &dir, false, copy),
            }
        });
    }

    /// Draw on a picture that was saved before. What comes out is a new one.
    pub(crate) fn draw_on(&self, s: Shot) {
        let (p, before) = (self.ui.window().position(), screen::front());
        std::thread::spawn(move || {
            let all = monitor::all();
            let Some(on) = monitor::at(&all, (p.x + 8, p.y + 8)).or(all.first()).cloned() else { return };
            // Bigger than the monitor: made smaller, so that all of it can be seen.
            let most = (on.width.saturating_sub(ROOM.0).max(200), on.height.saturating_sub(ROOM.1).max(200));
            match Picture::open(&s.path, most) {
                Err(_) => on_ui(move |a| a.toast(Kind::Problem, "This picture can not be opened", &s.name)),
                Ok(p) => {
                    let (picture, part) = framed(&p, &on);
                    on_ui(move |a| a.choose_part(picture, on, s.game, vec![], before, Some(part)));
                }
            }
        });
    }

    /// `part`: of a saved picture, which is drawn on at once.
    fn choose_part(&self, picture: Picture, on: Monitor, game: String, places: Vec<[i32; 4]>, before: isize, part: Option<[u32; 4]>) {
        if self.pick.now.borrow().is_some() {
            return;
        }
        let Ok(w) = PickWindow::new() else { return };
        paint(&w.global(), &self.look());
        equip(&w.global());
        w.set_dark(image(&picture, DARK));
        w.set_has_last(self.pick.last.borrow().as_ref().is_some_and(|l| l.0 == on.id));
        w.set_pen_names(model(PEN_NAMES.map(SharedString::from)));
        if let Some(t) = *self.pick.taste.borrow() {
            w.set_pen(t.pen);
            w.set_ink(t.color);
            w.set_own(t.own);
            w.set_pen_size(t.pen_size);
            w.set_word_size(t.word_size);
            w.set_back(t.back);
            w.set_shaped(t.shaped);
        }
        self.show_colors(&w);
        match part {
            Some(_) => w.set_saved_one(true),
            None => w.set_again(shown(&self.settings.borrow().hotkey_shot_area).into()),
        }
        fn with(f: impl FnOnce(&Picking)) {
            with_app(|a| {
                if let Some(p) = &*a.pick.now.borrow() {
                    f(p);
                }
            });
        }
        w.on_done(|| with_app(App::picked));
        w.on_cancel(|| with_app(|a| drop(a.end_picking())));
        w.on_last(|| {
            with_app(|a| {
                if let (Some((_, part)), Some(p)) = (&*a.pick.last.borrow(), &*a.pick.now.borrow()) {
                    p.choose(*part);
                }
            })
        });
        w.on_window_at(|x, y| with(|p| p.choose_window(x, y)));
        w.on_down(|x, y| with(|p| p.down(x, y)));
        w.on_drag(|x, y| with(|p| p.drag(x, y)));
        w.on_up(|| with(Picking::up));
        w.on_undo(|| with(|p| p.step(Sheet::undo)));
        w.on_redo(|| with(|p| p.step(Sheet::redo)));
        w.on_recolor(|| with(Picking::recolor));
        w.on_tool_taken(|| with(|p| p.select(vec![])));
        w.on_select_all(|| with(|p| p.select_all()));
        w.on_remove_selected(|| with(Picking::remove_selected));
        w.on_twice(|| with(Picking::twice));
        w.on_add_color(|c| with_app(|a| a.change_colors(|v| v.push(hex(c)))));
        w.on_remove_color(|i| with_app(|a| a.change_colors(|v| if v.len() > 1 { drop(v.remove(i as usize)) })));
        w.on_usual_colors(|| with_app(|a| a.change_colors(Vec::clear)));
        w.on_write_at(|x, y| with(|p| p.write_at(x, y)));
        w.on_wrote(|| with(Picking::wrote));
        let fit = || {
            w.window().set_position(PhysicalPosition::new(on.x, on.y));
            w.window().set_size(PhysicalSize::new(on.width, on.height));
        };
        self.dialog_open(true); // clicks on it are not clicks beside SMC
        fit();
        if w.show().is_err() {
            return self.dialog_open(false);
        }
        fit(); // the scaling of that monitor is known only now
        let scale = w.window().scale_factor();
        w.set_scale(scale);
        let sheet = Sheet::new(picture.width as usize, picture.height as usize, &picture.data);
        let patches = Rc::new(VecModel::default());
        for i in 0..sheet.count() {
            let [x, y, w, h] = sheet.place(i).map(|v| v as f32 / scale);
            patches.push(Patch { x, y, w, h, picture: Image::default() });
        }
        w.set_patches(patches.clone().into());
        let p = Picking {
            window: w, picture, sheet: sheet.into(), patches, from: Dot::new(0.0, 0.0).into(), selected: RefCell::default(),
            frame: Cell::default(), turned: Cell::default(), rest: Timer::default(), on, game, places, before,
        };
        p.show();
        p.show_pens();
        if let Some(part) = part {
            p.choose(part);
            p.window.set_tool(1);
        }
        p.window.window().with_winit_window(|w| w.focus_window());
        self.pick.now.replace(Some(p));
    }

    fn end_picking(&self) -> Option<Picking> {
        let p = self.pick.now.take()?;
        let w = &p.window;
        self.pick.taste.replace(Some(Taste {
            pen: w.get_pen(),
            color: w.get_ink(),
            own: w.get_own(),
            pen_size: w.get_pen_size(),
            word_size: w.get_word_size(),
            back: w.get_back(),
            shaped: w.get_shaped(),
        }));
        let _ = w.hide();
        self.dialog_open(false);
        screen::to_front(p.before);
        Some(p)
    }

    /// The bar of colours: the usual ones until the user changes it.
    fn draw_colors(&self) -> Vec<String> {
        let own = self.settings.borrow().draw_colors.clone();
        if own.is_empty() { COLORS.map(|[r, g, b]| smc_core::theme::Rgb(r, g, b).hex()).into() } else { own }
    }

    fn show_colors(&self, w: &PickWindow) {
        let all = self.draw_colors();
        w.set_colors(model(all.iter().filter_map(|c| smc_core::theme::Rgb::parse(c)).map(crate::color)));
    }

    fn change_colors(&self, f: impl FnOnce(&mut Vec<String>)) {
        let mut all = self.draw_colors();
        f(&mut all);
        all.dedup();
        if all.len() > MOST_COLORS {
            all.remove(0);
        }
        self.settings.borrow_mut().draw_colors = all;
        self.save();
        if let Some(p) = &*self.pick.now.borrow() {
            // What is in use stays in use, wherever it stands now.
            let now = p.window.get_paint();
            self.show_colors(&p.window);
            p.use_color(now);
        }
    }

    /// Take the part that is chosen, if there is one.
    fn picked(&self) {
        match &*self.pick.now.borrow() {
            Some(p) if p.window.get_chosen() => {
                if p.window.get_writing() {
                    p.wrote();
                }
            }
            _ => return,
        }
        let Some(p) = self.end_picking() else { return };
        let part @ [x, y, w, h] = p.part();
        let edited = p.window.get_saved_one();
        if !edited {
            self.pick.last.replace(Some((p.on.id, part)));
        }
        let (mut picture, game) = (p.picture, p.game);
        let sheet = p.sheet.into_inner();
        if !sheet.marks().is_empty() {
            picture.data = sheet.finished();
        }
        let dir = PathBuf::from(&self.settings.borrow().clips_dir);
        let copy = self.settings.borrow().copy_shots;
        std::thread::spawn(move || keep(&picture.part(x, y, w, h), &game, &dir, edited, copy));
    }
}

impl Picking {
    fn choose(&self, part: [u32; 4]) {
        let (w, scale) = (&self.window, self.window.get_scale());
        let [x, y, width, height] = part.map(|v| v as f32 / scale);
        w.set_sx(x);
        w.set_sy(y);
        w.set_sw(width);
        w.set_sh(height);
        w.set_chosen(true);
    }

    /// The window under the mouse, or the whole monitor.
    fn choose_window(&self, x: f32, y: f32) {
        let scale = self.window.get_scale();
        let (x, y) = ((x * scale) as i32 + self.on.x, (y * scale) as i32 + self.on.y);
        let hit = |p: &&[i32; 4]| (p[0]..p[0] + p[2]).contains(&x) && (p[1]..p[1] + p[3]).contains(&y);
        let part = self.places.iter().find(hit).and_then(|p| within(&self.on, *p));
        self.choose(part.unwrap_or([0, 0, self.on.width, self.on.height]));
    }

    /// In the points of the picture.
    fn part(&self) -> [u32; 4] {
        let (w, scale) = (&self.window, self.window.get_scale());
        [w.get_sx(), w.get_sy(), w.get_sw(), w.get_sh()].map(|v| (v * scale).round().max(0.0) as u32)
    }

    fn pen(&self) -> Pen {
        PENS.get(self.window.get_pen() as usize).copied().unwrap_or_default()
    }

    fn color(&self) -> Rgb {
        let smc_core::theme::Rgb(r, g, b) = rgb(self.window.get_paint());
        [r, g, b]
    }

    fn use_color(&self, c: slint::Color) {
        let at = self.window.get_colors().iter().position(|x| x == c);
        self.window.set_own(c);
        self.window.set_ink(at.map_or(-1, |i| i as i32));
        self.show_pens();
    }

    /// Another colour was chosen; what is selected gets it too.
    fn recolor(&self) {
        self.show_pens();
        let list = self.selected.take();
        if !list.is_empty() {
            let to = self.color();
            self.change(|s| {
                s.lift(list.clone());
                s.hold(list.iter().map(|m| m.painted(to)).collect());
                self.selected.replace(s.keep());
            });
        }
    }

    // ---------------------------------------------------------------------- selecting

    fn select(&self, list: Vec<Rc<Mark>>) {
        self.show_frame(frame(list.iter().map(|m| &**m)));
        self.selected.replace(list);
    }

    fn show_frame(&self, f: Option<[f32; 4]>) {
        let (w, scale) = (&self.window, self.window.get_scale());
        w.set_has_sel(f.is_some());
        if let Some(f) = f {
            let [l, t, r, b] = f.map(|v| v / scale);
            w.set_fx(l);
            w.set_fy(t);
            w.set_fw(r - l);
            w.set_fh(b - t);
        }
    }

    fn select_all(&self) {
        let all = self.sheet.borrow().marks().to_vec();
        self.select(all);
    }

    fn remove_selected(&self) {
        let list = self.selected.take();
        self.change(|s| s.remove(&list));
        self.select(vec![]);
    }

    /// The same once more, a little beside it.
    fn twice(&self) {
        let by = Change::by(22.0 * self.window.get_scale(), 22.0 * self.window.get_scale());
        let new: Vec<Mark> = self.selected.borrow().iter().map(|m| m.changed(&by)).collect();
        let mut made = vec![];
        self.change(|s| {
            s.hold(new);
            made = s.keep();
        });
        self.select(made);
    }

    /// Going back and forth: what was selected may be gone.
    fn step(&self, f: impl FnOnce(&mut Sheet)) {
        self.change(f);
        self.select(vec![]);
    }

    /// What the mouse did since it went down.
    fn wish(&self, at: Dot) -> Change {
        let (from, [l, t, r, b]) = (*self.from.borrow(), self.frame.get());
        let middle = ((l + r) / 2.0, (t + b) / 2.0);
        let still = Change { middle, ..Change::by(0.0, 0.0) };
        let (u, v) = ((from.x - middle.0, from.y - middle.1), (at.x - middle.0, at.y - middle.1));
        match self.window.get_grip() {
            1 => Change { zoom: (v.0.hypot(v.1) / u.0.hypot(u.1).max(1.0)).clamp(0.1, 12.0), ..still },
            2 => {
                let turn = v.1.atan2(v.0) - u.1.atan2(u.0);
                // Nearly upright, level or halfway becomes exactly that.
                let near = (turn.to_degrees() / 45.0).round() * 45.0;
                Change { turn: if (turn.to_degrees() - near).abs() < 4.0 { near.to_radians() } else { turn }, ..still }
            }
            _ => Change::by(at.x - from.x, at.y - from.y),
        }
    }

    fn grab(&self, at: Dot) {
        let w = &self.window;
        let mut list = self.selected.borrow().clone();
        if w.get_grip() == 0 {
            let hit = self.sheet.borrow().find(at.x, at.y);
            let Some(m) = hit else {
                if !w.get_adding() {
                    self.select(vec![]);
                }
                self.band(at);
                return w.set_banding(true);
            };
            match list.iter().position(|o| Rc::ptr_eq(o, &m)) {
                Some(i) if w.get_adding() => drop(list.remove(i)),
                Some(_) => {}
                None if w.get_adding() => list.push(m),
                None => list = vec![m],
            }
            self.select(list.clone());
        }
        self.frame.set(frame(list.iter().map(|m| &**m)).unwrap_or_default());
        self.change(|s| {
            s.lift(list);
            s.pull(&Change::by(0.0, 0.0));
        });
    }

    /// The box that is drawn around several.
    fn band(&self, at: Dot) -> [f32; 4] {
        let (from, w, scale) = (*self.from.borrow(), &self.window, self.window.get_scale());
        let area = [from.x.min(at.x), from.y.min(at.y), from.x.max(at.x), from.y.max(at.y)];
        w.set_bx(area[0] / scale);
        w.set_by(area[1] / scale);
        w.set_bw((area[2] - area[0]) / scale);
        w.set_bh((area[3] - area[1]) / scale);
        self.frame.set(area);
        area
    }

    fn let_go(&self) {
        if self.window.get_banding() {
            self.window.set_banding(false);
            let mut list = self.sheet.borrow().within(self.frame.get());
            let had = self.selected.borrow().clone();
            list.extend(had.into_iter().filter(|h| !list.iter().any(|m| Rc::ptr_eq(h, m))).collect::<Vec<_>>());
            return self.select(list);
        }
        let mut list = vec![];
        self.change(|s| {
            s.redo_words(|text, size| words::draw(text, size).ok());
            list = s.keep();
        });
        self.select(list);
    }

    /// The pens in the colour that is chosen.
    fn show_pens(&self) {
        let scale = self.window.get_scale();
        let (w, h) = ((42.0 * scale) as usize, (26.0 * scale) as usize);
        let wave = |p: &Pen| points(&sample(*p, self.color(), w, h, if *p == Pen::Marker { 9.0 } else { 5.0 } * scale), w, h);
        self.window.set_pens(model(PENS.iter().map(wave)));
    }

    /// Show what changed on the picture.
    fn show(&self) {
        let mut s = self.sheet.borrow_mut();
        for i in s.take_changed() {
            let [_, _, w, h] = s.place(i);
            if let Some(p) = self.patches.row_data(i) {
                self.patches.set_row_data(i, Patch { picture: points(&s.square(i), w, h), ..p });
            }
        }
        self.window.set_can_undo(s.can_undo());
        self.window.set_can_redo(s.can_redo());
    }

    fn change(&self, f: impl FnOnce(&mut Sheet)) {
        f(&mut self.sheet.borrow_mut());
        self.show();
    }

    fn at(&self, x: f32, y: f32) -> Dot {
        let scale = self.window.get_scale();
        Dot::new(x * scale, y * scale)
    }

    fn wait_for_rest(&self) {
        self.rest.start(slint::TimerMode::SingleShot, REST, || {
            with_app(|a| {
                if let Some(p) = &*a.pick.now.borrow() {
                    let shape = p.sheet.borrow_mut().rest(LEAST * p.window.get_scale());
                    if shape.is_some() {
                        p.window.set_shaped(true);
                        p.show();
                    }
                }
            })
        });
    }

    fn down(&self, x: f32, y: f32) {
        let (at, size) = (self.at(x, y), self.window.get_thick());
        self.from.replace(at);
        match self.window.get_tool() {
            1 => {
                self.change(|s| s.begin(self.pen(), self.color(), size, at.x, at.y));
                self.wait_for_rest();
            }
            5 => self.grab(at),
            6 => self.rub_out(at),
            _ => {}
        }
    }

    fn rub_out(&self, at: Dot) {
        self.change(|s| {
            if let Some(m) = s.find(at.x, at.y) {
                s.remove(&[m]);
            }
        });
    }

    fn drag(&self, x: f32, y: f32) {
        let (at, from) = (self.at(x, y), *self.from.borrow());
        match self.window.get_tool() {
            1 => {
                let moved = self.sheet.borrow_mut().go(at.x, at.y);
                self.show();
                if moved {
                    self.wait_for_rest();
                }
            }
            2 => self.change(|s| s.hold_arrow(self.pen(), self.color(), self.window.get_thick(), from, at)),
            4 => {
                let area = [from.x.min(at.x), from.y.min(at.y), from.x.max(at.x), from.y.max(at.y)];
                let grain = (13.0 * self.window.get_scale()).round();
                let big = area[2] - area[0] > 5.0 && area[3] - area[1] > 5.0;
                self.change(|s| s.hold(big.then_some(Mark::Hide { area, grain }).into_iter().collect()));
            }
            5 if self.window.get_banding() => drop(self.band(at)),
            5 => {
                let (by, mut place) = (self.wish(at), None);
                self.change(|s| place = s.pull(&by));
                self.show_frame(place);
            }
            6 => self.rub_out(at),
            _ => {}
        }
    }

    fn up(&self) {
        self.rest.stop();
        match self.window.get_tool() {
            1 => self.change(Sheet::end),
            2 | 4 => self.change(|s| drop(s.keep())),
            5 => self.let_go(),
            _ => {}
        }
    }

    /// New words, or those that are already there.
    fn write_at(&self, x: f32, y: f32) {
        let (at, w, scale) = (self.at(x, y), &self.window, self.window.get_scale());
        let there = self.sheet.borrow().find(at.x, at.y).filter(|m| matches!(**m, Mark::Text { .. }));
        self.turned.set(0.0);
        if let Some(Mark::Text { x, y, color: [r, g, b], back, words, turn, .. }) = there.as_deref() {
            self.turned.set(*turn);
            w.set_words(words.text.as_str().into());
            w.set_wx((x + lead(words.size)) / scale);
            w.set_wy(y / scale);
            self.use_color(slint::Color::from_rgb_u8(*r, *g, *b));
            w.set_back(*back as i32);
            w.set_word_size((((words.size / scale - 15.0) / 95.0).max(0.0)).sqrt().min(1.0));
        } else {
            w.set_words("".into());
            w.set_wx(x);
            w.set_wy((at.y - w.get_letters() * 0.66) / scale);
        }
        self.change(|s| drop(s.lift(there.into_iter().collect())));
        w.set_writing(true);
    }

    /// The user finished writing. No words: nothing is left there.
    fn wrote(&self) {
        let (w, scale, size) = (&self.window, self.window.get_scale(), self.window.get_letters());
        w.set_writing(false);
        let text = w.get_words().trim_end().to_string();
        let made = if text.trim().is_empty() { None } else { words::draw(&text, size).ok() };
        let mark = made.map(|(wide, high, cover)| Mark::Text {
            x: (w.get_wx() * scale - lead(size)).round(),
            y: (w.get_wy() * scale).round(),
            color: self.color(),
            back: [Back::Shadow, Back::Filled, Back::Dark][w.get_back().clamp(0, 2) as usize],
            words: Rc::new(Words { text, size, wide, high, cover }),
            turn: self.turned.get(),
            zoom: 1.0,
        });
        self.change(|s| match mark {
            Some(m) => {
                s.hold(vec![m]);
                s.keep();
            }
            None => {
                let old = s.lift(vec![]);
                s.remove(&old);
            }
        });
    }
}

/// Windows leaves this much room before the first letter.
fn lead(size: f32) -> f32 {
    size / 6.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_is_cut_at_the_edge_of_its_monitor() {
        let m = Monitor { x: -1366, y: 672, width: 1366, height: 768, ..Default::default() };
        assert_eq!(within(&m, [-1400, 700, 500, 300]), Some([0, 28, 466, 300]));
        assert_eq!(within(&m, [-100, 1300, 500, 300]), Some([1266, 628, 100, 140]));
        assert_eq!(within(&m, [10, 10, 500, 300]), None);
    }

    #[test]
    fn a_saved_picture_comes_out_as_it_went_in() {
        let m = Monitor { width: 300, height: 200, ..Default::default() };
        let p = Picture { width: 100, height: 50, data: (0..20_000u32).map(|i| if i % 4 == 3 { 255 } else { i as u8 }).collect() };
        let (all, [x, y, w, h]) = framed(&p, &m);
        assert_eq!((all.width, all.height, [x, y, w, h]), (300, 200, [100, 50, 100, 50]));
        assert_eq!(all.part(x, y, w, h), p);
    }
}
