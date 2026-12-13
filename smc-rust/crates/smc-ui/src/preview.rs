//! A clip in the Gallery plays in its card while the mouse rests on it.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::time::Duration;

use slint::{ComponentHandle, TimerMode};
use smc_media::library::time_text;
use smc_player::Player as Engine;

use crate::{tools, with_app, App, Ask, Library, Player};

/// The newest clip in the sidebar; the others are counted from 0.
const LATEST: i32 = -2;
const NONE: i32 = -1;
/// So long the mouse has to rest.
const REST: Duration = Duration::from_millis(450);
/// From one part of a card to another the mouse is nowhere for a moment.
const GRACE: Duration = Duration::from_millis(90);
/// The line with the time under the picture.
const STRIP: f32 = 24.0;

#[derive(Default)]
pub(crate) struct Preview {
    engine: RefCell<Option<Engine>>,
    clip: RefCell<PathBuf>,
    /// The one the mouse rests on, or rested on a moment ago.
    over: Cell<i32>,
    wait: slint::Timer,
    gone: slint::Timer,
    tick: slint::Timer,
    sound: Cell<bool>,
    held: Cell<bool>,
}

impl App {
    fn hovered(&self, id: i32, on: bool) {
        let (p, l) = (&self.preview, self.ui.global::<Library>());
        if on {
            p.gone.stop();
            if l.get_preview_of() == id || (p.wait.running() && p.over.get() == id) {
                return;
            }
            self.end_preview();
            p.over.set(id);
            if self.settings.borrow().hover_preview && !l.get_selecting() {
                p.wait.start(TimerMode::SingleShot, REST, move || with_app(|a| a.start_preview(id)));
            }
        } else if p.over.get() == id {
            p.gone.start(TimerMode::SingleShot, GRACE, || with_app(App::end_preview));
        }
    }

    fn start_preview(&self, id: i32) {
        let quiet = !self.ui.global::<Ask>().get_open()
            && self.ui.get_menu_for() < 0
            && !self.ui.global::<Player>().get_open();
        let clip = if id == LATEST { self.latest_clip() } else { self.clip(id) };
        let (Some(clip), Some(window), true) = (clip, self.window_id(), quiet) else { return };
        let Ok(e) = Engine::open(window, &clip.path, self.places.borrow().of(&clip.path), tools()) else { return };
        self.preview.clip.replace(clip.path);
        e.set_volume(0.0);
        e.play(true);
        self.preview.engine.replace(Some(e));
        let l = self.ui.global::<Library>();
        l.set_preview_sound(self.preview.sound.get());
        l.set_preview_ready(false);
        l.set_preview_part(0.0);
        l.set_preview_left("".into());
        l.set_preview_of(id);
        self.preview_volume();
        self.preview.tick.start(TimerMode::Repeated, Duration::from_millis(40), || with_app(App::show_preview));
    }

    /// Nothing plays in the Gallery any more.
    pub(crate) fn end_preview(&self) {
        let p = &self.preview;
        p.over.set(NONE);
        p.wait.stop();
        p.gone.stop();
        p.tick.stop();
        p.held.set(false);
        self.ui.global::<Library>().set_preview_of(NONE);
        let engine = p.engine.take(); // not dropped while it is borrowed
        if let Some(e) = engine {
            self.places.borrow_mut().keep(&p.clip.borrow(), e.position(), e.duration());
        }
    }

    fn show_preview(&self) {
        let l = self.ui.global::<Library>();
        if self.ui.get_menu_for() >= 0 || self.ui.global::<Ask>().get_open() {
            return self.end_preview();
        }
        let mut broken = false;
        if let Some(e) = &*self.preview.engine.borrow() {
            broken = e.problem().is_some();
            let (at, long) = (e.position(), e.duration());
            if e.picture().0 > 0 && long > 0.0 && (e.ready() || l.get_preview_ready()) {
                l.set_preview_ready(true);
                l.set_preview_part((at / long) as f32);
                l.set_preview_left(time_text((long - at).max(0.0)).into());
                if !e.playing() && !self.preview.held.get() {
                    e.play(true); // from the beginning again
                }
            }
        }
        if broken {
            self.end_preview();
        }
    }

    /// `top` and `bottom` are the edges of what can be seen of the list.
    fn place_preview(&self, [x, y, w, h]: [f32; 4], top: f32, bottom: f32) {
        let hidden = (y + h - bottom).max(0.0);
        if y < top - 1.0 || h - hidden < 50.0 {
            return self.end_preview(); // scrolled away
        }
        let k = self.ui.window().scale_factor();
        let px = |v: f32| (v * k).round();
        if let Some(e) = &*self.preview.engine.borrow() {
            e.place(px(x) as i32, px(y) as i32, px(w) as u32, px(h) as u32, px(STRIP.max(hidden)) as u32);
            e.show(self.ui.global::<Library>().get_preview_ready());
        }
    }

    fn preview_volume(&self) {
        let volume = if self.preview.sound.get() { self.ui.global::<Player>().get_volume() } else { 0.0 };
        if let Some(e) = &*self.preview.engine.borrow() {
            e.set_volume(volume);
        }
    }

    pub(crate) fn connect_preview(&self) {
        let l = self.ui.global::<Library>();
        l.on_hovered(|id, on| with_app(|a| a.hovered(id, on)));
        l.on_preview_placed(|x, y, w, h, top, bottom| with_app(|a| a.place_preview([x, y, w, h], top, bottom)));
        l.on_preview_mute(|| {
            with_app(|a| {
                a.preview.sound.set(!a.preview.sound.get());
                a.ui.global::<Library>().set_preview_sound(a.preview.sound.get());
                a.preview_volume();
            })
        });
        l.on_preview_seek(|part, held| {
            with_app(|a| {
                a.preview.held.set(held);
                if let Some(e) = &*a.preview.engine.borrow() {
                    e.play(!held);
                    if held {
                        e.seek(f64::from(part) * e.duration());
                    }
                }
            })
        });
    }
}
