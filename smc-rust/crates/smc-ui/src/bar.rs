//! The buttons in full screen: a see-through window of its own that floats over the picture.

use std::cell::{Cell, RefCell};

use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::winit_030::WinitWindowAccessor;
use slint::{ComponentHandle, PhysicalPosition, PhysicalSize};
use smc_win::screen;

use crate::{paint, with_app, App, BarWindow, Player};

/// With the room for the time above it.
pub(crate) const HEIGHT: f32 = 118.0;
/// From the bottom of the screen.
pub(crate) const LIFT: f32 = 26.0;
/// As solid as it gets, of 255.
const SOLID: f32 = 218.0;

#[derive(Default)]
pub(crate) struct Bar {
    window: RefCell<Option<BarWindow>>,
    id: Cell<Option<isize>>,
    wanted: Cell<bool>,
    solid: Cell<f32>,
}

/// The window, as Windows knows it.
pub(crate) fn id_of(w: &slint::Window) -> Option<isize> {
    let id = w.with_winit_window(|w| match w.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
        _ => 0,
    });
    id.filter(|w| *w != 0)
}

impl App {
    /// Make the window of the buttons the first time it is needed.
    pub(crate) fn open_bar(&self) {
        if self.bar.window.borrow().is_some() {
            return;
        }
        let Ok(w) = BarWindow::new() else { return };
        let p = w.global::<Player>();
        p.on_switch_play(|| with_app(|a| a.p().invoke_switch_play()));
        p.on_skip(|by| with_app(|a| a.p().invoke_skip(by)));
        p.on_next_speed(|| with_app(|a| a.p().invoke_next_speed()));
        p.on_reset_zoom(|| with_app(|a| a.p().invoke_reset_zoom()));
        p.on_set_volume(|v| with_app(|a| a.p().invoke_set_volume(v)));
        p.on_switch_mute(|| with_app(|a| a.p().invoke_switch_mute()));
        p.on_switch_full(|| with_app(|a| a.p().invoke_switch_full()));
        p.on_press(|t, f, r| with_app(|a| a.p().invoke_press(t, f, r)));
        p.on_drag(|t, f| with_app(|a| a.p().invoke_drag(t, f)));
        p.on_release(|| with_app(|a| a.p().invoke_release()));
        // Out of sight until it is see-through.
        w.window().set_position(PhysicalPosition::new(0, -9000));
        if w.show().is_ok() {
            self.bar.window.replace(Some(w));
        }
    }

    pub(crate) fn want_bar(&self, on: bool) {
        self.bar.wanted.set(on);
    }

    /// At once, without fading.
    pub(crate) fn close_bar(&self) {
        self.bar.wanted.set(false);
        self.bar.solid.set(0.0);
        if let Some(id) = self.bar.id.get() {
            screen::fade(id, 0);
        }
    }

    /// Called regularly in full screen: fade, and show what the player does.
    pub(crate) fn mind_bar_window(&self) {
        let bar = &self.bar;
        let window = bar.window.borrow();
        let Some(w) = &*window else { return };
        if bar.id.get().is_none() {
            let (Some(id), Some(owner)) = (id_of(w.window()), self.window_id()) else { return };
            screen::float(id, owner);
            bar.id.set(Some(id));
            self.ui.window().with_winit_window(|w| w.focus_window()); // the keys stay with the player
        }
        let Some(id) = bar.id.get() else { return };
        let (was, on) = (bar.solid.get(), bar.wanted.get());
        let now = (was + if on { 60.0 } else { -36.0 }).clamp(0.0, SOLID);
        if on && was == 0.0 {
            let (p, s, scale) = (self.ui.window().position(), self.ui.window().size(), self.ui.window().scale_factor());
            let (height, lift) = ((HEIGHT * scale).round() as u32, (LIFT * scale).round() as i32);
            w.window().set_size(PhysicalSize::new(s.width, height));
            w.window().set_position(PhysicalPosition::new(p.x, p.y + s.height as i32 - height as i32 - lift));
            paint(&w.global(), self.saved_theme());
        }
        if now != was {
            bar.solid.set(now);
            screen::fade(id, now as u8);
        }
        if now > 0.0 {
            let (from, to) = (self.p(), w.global::<Player>());
            to.set_position(from.get_position());
            to.set_duration(from.get_duration());
            to.set_time(from.get_time());
            to.set_playing(from.get_playing());
            to.set_volume(from.get_volume());
            to.set_muted(from.get_muted());
            to.set_speed(from.get_speed());
            to.set_zoom(from.get_zoom());
            to.set_zoomed(from.get_zoomed());
        }
    }
}
