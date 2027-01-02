//! The window sits at the left edge of the screen: a sidebar that slides open when a page is shown,
//! and goes away with a click next to it.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use slint::winit_030::{winit, WinitWindowAccessor};
use slint::{ComponentHandle, TimerMode};
use smc_win::screen::{cloak, fade_to, in_front, likes_motion, stay_on_top, whole, work_area, Area, ClickOutside};

use crate::{with_app, App, Arrive, Ask, Kind, Library, Player, Setup};

const SIDEBAR: f32 = 365.0;
/// Sidebar and page.
const OPEN: f32 = SIDEBAR + 920.0;
/// With less, the page gets too cramped.
const OPEN_MIN: f32 = SIDEBAR + 780.0;
/// The small player: its width, the room for its buttons and from the corner of the screen.
const SMALL: (f32, f32, f32) = (480.0, 44.0, 16.0);
const SLIDE: Duration = Duration::from_millis(200);
/// The window appears where it stands, and what is in it comes to rest: how long each takes. Nothing travels over the
/// screen, and nothing ever stands left of the edge, because another monitor may be there.
const COME: (f32, f32) = (0.22, 0.46);
const LEAVE: f32 = 0.14;
/// A slow picture must not make the window jump: one step counts no more than this.
const STEP: f32 = 0.022;

#[derive(Default)]
pub(crate) struct Dock {
    slide: slint::Timer,
    watch: slint::Timer,
    motion: slint::Timer,
    leaving: Cell<bool>,
    outside: RefCell<ClickOutside>,
    /// A Windows dialog of ours is open; clicks into it are not clicks elsewhere.
    dialog: Cell<bool>,
    said_goodbye: Cell<bool>,
    /// In full screen: the user was in our window, and went to another program since.
    used: Cell<bool>,
    behind: Cell<bool>,
}

/// Room for a page, never much more than two thirds of the screen unless that is too small.
fn open_width(screen: f32) -> f32 {
    OPEN.min((screen * 0.66).max(OPEN_MIN)).min(screen - 24.0).max(640.0)
}

/// What Slint can not say itself about the window.
pub(crate) fn looks(a: winit::window::WindowAttributes) -> winit::window::WindowAttributes {
    use winit::platform::windows::{CornerPreference, WindowAttributesExtWindows};
    a.with_skip_taskbar(true).with_corner_preference(CornerPreference::Round).with_resizable(false)
}

impl App {
    fn screen(&self) -> (Area, f32) {
        let scale = self.ui.window().scale_factor().max(0.5);
        (work_area().unwrap_or(Area { x: 0, y: 0, width: 1920, height: 1040 }), scale)
    }

    /// Size in the units of the interface; the height is always the whole screen.
    fn set_width(&self, width: f32) {
        let (a, scale) = self.screen();
        self.set_area(Area { width: (width * scale).round() as i32, ..a });
    }

    fn set_area(&self, a: Area) {
        let w = self.ui.window();
        w.set_position(slint::PhysicalPosition::new(a.x, a.y));
        w.set_size(slint::PhysicalSize::new(a.width as u32, a.height as u32));
    }

    /// The right size for what is shown now.
    pub(crate) fn fit(&self) {
        self.dock.slide.stop();
        let (a, scale) = self.screen();
        let player = self.ui.global::<Player>();
        self.ui.window().with_winit_window(|w| {
            use winit::platform::windows::{CornerPreference, WindowExtWindows};
            let full = player.get_mode() == 1;
            w.set_corner_preference(if full { CornerPreference::DoNotRound } else { CornerPreference::Round });
        });
        match player.get_mode() {
            1 => return self.set_area(whole()),
            2 => {
                let width = (SMALL.0 * scale).round() as i32;
                let height = ((SMALL.0 / player.get_shape() + SMALL.1) * scale).round() as i32;
                let gap = (SMALL.2 * scale) as i32;
                let (x, y) = (a.x + a.width - width - gap, a.y + a.height - height - gap);
                return self.set_area(Area { x, y, width, height });
            }
            _ => {}
        }
        let open = open_width(a.width as f32 / scale);
        let page = open - SIDEBAR - 1.0;
        self.ui.set_page_width(page);
        let columns = ((page / 295.0) as i32).clamp(2, 5);
        let l = self.ui.global::<Library>();
        if l.get_columns() != columns {
            l.set_columns(columns);
            self.show_clips();
        }
        self.shots_width(page);
        let wide = self.ui.get_page() >= 0 || self.ui.global::<Setup>().get_open();
        self.set_width(if wide { open } else { SIDEBAR });
    }

    /// Show a page; the one that is open, or -1, closes.
    pub(crate) fn go(&self, page: i32) {
        self.settle();
        let now = self.ui.get_page();
        let to = if page == now { -1 } else { page };
        self.end_preview();
        if now >= 0 && to >= 0 {
            self.ui.set_page(to);
            return self.show_usage();
        }
        self.fit();
        let (a, scale) = self.screen();
        let open = open_width(a.width as f32 / scale);
        let (from, until) = if to >= 0 { (SIDEBAR, open) } else { (open, SIDEBAR) };
        if to >= 0 {
            self.ui.set_page(to);
            self.show_usage();
        }
        let start = Instant::now();
        self.dock.slide.start(TimerMode::Repeated, Duration::from_millis(8), move || {
            with_app(|a| {
                let t = (start.elapsed().as_secs_f32() / SLIDE.as_secs_f32()).min(1.0);
                a.set_width(from + (until - from) * (1.0 - (1.0 - t).powi(4)));
                if t >= 1.0 {
                    if to < 0 {
                        a.ui.set_page(-1); // only now: the page stays visible while it slides away
                    }
                    a.fit();
                }
            })
        });
    }

    pub(crate) fn dialog_open(&self, open: bool) {
        self.dock.dialog.set(open);
    }

    /// The window where it belongs, whole and at rest.
    fn settle(&self) {
        self.dock.leaving.set(false);
        if self.dock.motion.running() {
            self.dock.motion.stop();
            self.seen(1.0);
        }
        self.ui.global::<Arrive>().set_t(1.0);
    }

    fn seen(&self, part: f32) {
        if let Some(w) = self.window_id() {
            fade_to(w, part);
        }
    }

    /// It fades in, and its lines settle softly.
    fn come(&self) {
        self.seen(0.0);
        self.ui.global::<Arrive>().set_t(0.0);
        let (last, gone) = (Cell::new(None::<Instant>), Cell::new(0.0f32));
        self.dock.motion.start(TimerMode::Repeated, Duration::from_millis(8), move || {
            let step = last.replace(Some(Instant::now())).map_or(0.0, |l| l.elapsed().as_secs_f32().min(STEP));
            let before = gone.get();
            gone.set(before + step);
            with_app(|a| {
                if before < COME.0 {
                    let t = (gone.get() / COME.0).min(1.0);
                    a.seen(t * t * (3.0 - 2.0 * t));
                }
                a.ui.global::<Arrive>().set_t((gone.get() / COME.1).min(1.0));
                if gone.get() >= COME.1 {
                    a.dock.motion.stop();
                }
            })
        });
    }

    /// The user closes the window: it fades away.
    fn glide_away(&self) {
        let calm = self.ui.global::<Player>().get_mode() != 0 || self.ui.global::<Setup>().get_open();
        if calm || !self.ui.window().is_visible() || !likes_motion() {
            return self.hide_window();
        }
        self.dock.slide.stop();
        self.fit();
        self.settle();
        self.dock.watch.stop();
        self.dock.leaving.set(true);
        let start = Instant::now();
        self.dock.motion.start(TimerMode::Repeated, Duration::from_millis(8), move || {
            with_app(|a| {
                let t = start.elapsed().as_secs_f32() / LEAVE;
                if t >= 1.0 {
                    return a.hide_window();
                }
                a.seen((1.0 - t) * (1.0 - t) * (1.0 + 2.0 * t));
            })
        });
    }

    pub(crate) fn show_window(&self) {
        let new = !self.ui.window().is_visible() || self.dock.leaving.get();
        self.settle();
        let calm = self.ui.global::<Player>().get_mode() != 0 || self.ui.global::<Setup>().get_open();
        let glide = new && !calm && likes_motion();
        let known = self.window_id().filter(|_| glide);
        if let Some(w) = known {
            cloak(w, true);
        }
        self.fit();
        let shown = self.ui.show().is_ok();
        if shown {
            self.fit(); // the scaling of the screen is known for sure only now
            if glide {
                self.come();
            } else if let Some(w) = self.window_id() {
                fade_to(w, 1.0);
            }
        }
        if let Some(w) = known {
            cloak(w, false);
        }
        if !shown {
            return;
        }
        self.ui.window().with_winit_window(|w| w.focus_window());
        if self.ui.global::<Setup>().get_open() {
            self.blur_soon();
        }
        self.refresh_status();
        self.show_usage();
        self.find_clips();
        self.find_shots();
        self.wake_player();
        // Without the icon there would be no way back.
        if self.tray.borrow().is_some() {
            self.dock.outside.take();
            self.dock.watch.start(TimerMode::Repeated, Duration::from_millis(60), || with_app(App::look_outside));
        }
    }

    /// A clip in full screen must not cover the program the user goes to.
    fn give_way(&self, full: bool) {
        let d = &self.dock;
        if full && in_front() == Some(true) {
            d.used.set(true);
        }
        let behind = full && d.used.get() && in_front().map_or(d.behind.get(), |ours| !ours);
        if !full {
            d.used.set(false);
        }
        if d.behind.replace(behind) != behind {
            if let Some(w) = self.window_id() {
                stay_on_top(w, !behind);
            }
        }
    }

    /// The user is in another program while a clip is in full screen.
    pub(crate) fn gave_way(&self) -> bool {
        self.dock.behind.get()
    }

    fn look_outside(&self) {
        let mode = self.ui.global::<Player>().get_mode();
        self.give_way(mode == 1);
        let busy = mode != 0
            || self.dock.dialog.get() || self.ui.global::<Setup>().get_open() || self.ui.global::<Ask>().get_open();
        let (p, s) = (self.ui.window().position(), self.ui.window().size());
        let here = Area { x: p.x, y: p.y, width: s.width as i32, height: s.height as i32 };
        if self.dock.outside.borrow_mut().check(here) && !busy {
            self.glide_away();
        }
    }

    /// At once, for everything that needs the screen free.
    pub(crate) fn hide_window(&self) {
        self.dock.watch.stop();
        self.dock.motion.stop();
        self.dock.leaving.set(false);
        self.give_way(false);
        self.stop_recording();
        self.ui.set_menu_for(-1);
        self.rest_player();
        self.end_preview();
        let _ = self.ui.hide();
    }

    /// The shortcut that opens SMC also closes it.
    pub(crate) fn switch_window(&self) {
        if self.ui.window().is_visible() && !self.dock.leaving.get() {
            self.close_window();
        } else {
            self.show_window();
        }
    }

    pub(crate) fn close_window(&self) {
        // Without an icon there would be no way back. During the first setup nothing records yet.
        if self.tray.borrow().is_none() || !self.settings.borrow().setup_completed {
            if self.has_unsaved_edits() {
                return self.try_leave(crate::player::LeaveAction::Quit);
            }
            let _ = slint::quit_event_loop();
            return;
        }
        self.glide_away();
        if !self.dock.said_goodbye.replace(true) {
            self.tell(Kind::Info, "SMC is still running", "Find it next to the clock");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaves_room_on_small_screens() {
        assert_eq!(open_width(2560.0), 1285.0);
        assert_eq!(open_width(1366.0), 1145.0);
        assert_eq!(open_width(1024.0), 1000.0);
    }
}
