//! The first minute with SMC: the app out of focus behind Welcome Setup, the opening with its name, and the tour.

use std::time::Duration;

use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer};

use crate::draft::{shot_keys, shown};
use crate::{model, with_app, App, Kind, Setup, Stop, Tour};

/// Every so many points become one before blurring; nobody can tell afterwards.
const SMALLER: usize = 4;
const SOFT: usize = 3;

/// Three passes of a plain average look like a real blur.
fn blur(data: &[[u16; 3]], wide: usize, high: usize) -> Vec<[u16; 3]> {
    let mut now = data.to_vec();
    for _ in 0..3 {
        // Once along the lines; turning the picture each time makes the second pass go down the columns.
        for (w, h) in [(wide, high), (high, wide)] {
            let mut turned = vec![[0u16; 3]; now.len()];
            for y in 0..h {
                let row = &now[y * w..][..w];
                let at = |x: isize| row[x.clamp(0, w as isize - 1) as usize];
                let soft = SOFT as isize;
                let mut sum = [0u32; 3];
                (-soft..=soft).for_each(|x| (0..3).for_each(|c| sum[c] += u32::from(at(x)[c])));
                for x in 0..w as isize {
                    turned[x as usize * h + y] = sum.map(|s| (s / (2 * SOFT as u32 + 1)) as u16);
                    (0..3).for_each(|c| sum[c] = sum[c] + u32::from(at(x + soft + 1)[c]) - u32::from(at(x - soft)[c]));
                }
            }
            now = turned;
        }
    }
    now
}

/// The same picture out of focus.
fn soft(p: &SharedPixelBuffer<Rgba8Pixel>) -> Image {
    let (w, h) = (p.width() as usize, p.height() as usize);
    let (sw, sh) = (w.div_ceil(SMALLER), h.div_ceil(SMALLER));
    let from = p.as_slice();
    let small: Vec<[u16; 3]> = (0..sh)
        .flat_map(|y| (0..sw).map(move |x| (x * SMALLER, y * SMALLER)))
        .map(|(x, y)| {
            // 64 times as fine as usual, so that soft colours do not turn into steps.
            let c = from[y * w + x];
            let d = from[(y + SMALLER / 2).min(h - 1) * w + (x + SMALLER / 2).min(w - 1)];
            [(c.r, d.r), (c.g, d.g), (c.b, d.b)].map(|(a, b)| (u16::from(a) + u16::from(b)) * 32)
        })
        .collect();
    let small = blur(&small, sw, sh);
    let mut out = SharedPixelBuffer::<Rgba8Pixel>::new(w as u32, h as u32);
    for (y, row) in out.make_mut_slice().chunks_exact_mut(w).enumerate() {
        let (y0, fy) = (y / SMALLER, (y % SMALLER) as u32);
        let (a, b) = (&small[y0 * sw..][..sw], &small[(y0 + 1).min(sh - 1) * sw..][..sw]);
        for (x, to) in row.iter_mut().enumerate() {
            let (x0, fx) = (x / SMALLER, (x % SMALLER) as u32);
            let x1 = (x0 + 1).min(sw - 1);
            let n = SMALLER as u32;
            let mix = |c: usize| {
                let top = u32::from(a[x0][c]) * (n - fx) + u32::from(a[x1][c]) * fx;
                let low = u32::from(b[x0][c]) * (n - fx) + u32::from(b[x1][c]) * fx;
                ((top * (n - fy) + low * fy) / (n * n) / 64) as u8
            };
            *to = Rgba8Pixel::new(mix(0), mix(1), mix(2), 255);
        }
    }
    Image::from_rgba8(out)
}

impl App {
    /// The app itself stands behind Welcome Setup, out of focus. Needs a window that is really there.
    pub(crate) fn blur_behind(&self) {
        let setup = self.ui.global::<Setup>();
        if !setup.get_open() || !self.ui.window().is_visible() {
            return;
        }
        setup.set_aside(true);
        let picture = self.ui.window().take_snapshot();
        setup.set_aside(false);
        if let Ok(p) = picture {
            if p.width() > 0 && p.height() > 0 {
                setup.set_behind(soft(&p));
                setup.set_has_behind(true);
            }
        }
    }

    /// As soon as the window has its size.
    pub(crate) fn blur_soon(&self) {
        for ms in [40, 400] {
            slint::Timer::single_shot(Duration::from_millis(ms), || with_app(App::blur_behind));
        }
    }

    /// The name of the app, then the app. `first`: the tour follows.
    pub(crate) fn play_intro(&self, first: bool) {
        let setup = self.ui.global::<Setup>();
        setup.set_intro(true);
        setup.on_intro_done(move || {
            with_app(|a| {
                a.ui.global::<Setup>().set_intro(false);
                if first {
                    a.start_tour();
                } else {
                    a.toast(Kind::Done, "You're all set", "SMC is ready to record");
                }
            })
        });
    }

    pub(crate) fn start_tour(&self) {
        let keys = |k: &str, text: &str, without: &str| if k.is_empty() { without.to_string() } else { text.replace('%', &shown(k)) };
        let s = self.settings.borrow();
        let c = s.core_config();
        let main = c.slots.iter().filter(|x| x.enabled).find(|x| x.primary).or(c.slots.first());
        let (replay, time) = main.map_or((String::new(), 120), |m| (m.hotkey.clone(), m.seconds));
        let time = crate::draft::length_name(time);
        // Their order is the one the spots in the window are numbered in.
        let stops = [
            ("\u{E734}", "Welcome to SMC", "SMC runs quietly beside your games and catches the good moments. Want to see the most important things? It takes a minute.".to_string()),
            ("\u{E777}", "The last moments, saved", keys(&replay, &format!("Something great just happened? Press % and the last {time} are a clip. Even if you were not recording."), "Something great just happened? One click here, and the last moments are a clip.")),
            ("\u{E916}", "Five buttons, five lengths", "From the last 30 seconds to 10 minutes, each with a key of its own. Turn off or remove what you do not need: SMC only keeps what the longest button needs, so it stays light.".into()),
            ("\u{E7C8}", "Record as long as you want", keys(&s.hotkey_record, "% starts a recording, and the same keys stop it. Good for a whole match.", "One click starts a recording, another one stops it. Good for a whole match.")),
            ("\u{E8B9}", "Everything is in the gallery", "Your clips and screenshots live here, sorted by day and by game. Rest the mouse on a clip and it plays. Add the clips you already have on this PC, and make lists, like TikTok or Friends.".into()),
            ("\u{E722}", "Screenshots you can draw on", keys(&shot_keys(&s)[1], "Press % and choose a part of the screen. Draw, write, or hide a name on it. Draw a circle, hold still, and it becomes a perfect one.", "Choose keys for them in Settings, Shortcuts. You can draw on every picture.")),
            ("\u{E9E9}", "Quality, sound and the engine", "How sharp your clips are, your microphone, and what records them. SMC already chose what fits this PC.".into()),
            ("\u{E713}", "Make it yours", "Pick a look, or make your own: every color, several colors that run into each other, and a mixer. It colors the pages, the buttons and the sidebar.".into()),
            ("\u{E8EA}", "Clips on your phone", "Open a clip and press Phone. With WiFi Transfer of ES File Explorer open on your phone, the clip is there at once. Or read a code with the camera, without any app.".into()),
            ("\u{E939}", "Talk to the developer", "Something is broken, or you have an idea? Write it here. The answer comes back to you inside SMC.".into()),
            ("\u{E790}", "Looks made by people", "Themes other people made: one click and it is yours. Give them a score, and share your own.".into()),
            ("\u{E73E}", "That is all!", keys(&s.hotkey_overlay, "% opens and closes SMC, also over a game. Have fun!", "You find SMC next to the clock. Have fun!")),
        ];
        let ui = self.ui.global::<Tour>();
        ui.set_stops(model(stops.map(|(icon, title, text)| Stop { icon: icon.into(), title: title.into(), text: text.into() })));
        drop(s);
        self.go_home();
        self.tour_to(0);
    }

    /// Most of the tour happens in the gallery.
    pub(crate) fn go_home(&self) {
        self.open_page(0);
        self.ui.global::<crate::Deleted>().set_open(false);
    }

    fn tour_to(&self, step: i32) {
        let ui = self.ui.global::<Tour>();
        ui.set_w(0.0); // the spot says where it is; the first and the last have none
        ui.set_step(step);
        // Two of them are in the settings.
        match step {
            2 | 7 => self.ui.global::<crate::Prefs>().invoke_open_tab(if step == 2 { 0 } else { 4 }),
            _ => self.go_home(),
        }
    }

    pub(crate) fn connect_start(&self) {
        let t = self.ui.global::<Tour>();
        t.on_next(|| with_app(|a| a.tour_to(a.ui.global::<Tour>().get_step() + 1)));
        t.on_back(|| with_app(|a| a.tour_to(a.ui.global::<Tour>().get_step() - 1)));
        t.on_done(|| with_app(|a| a.tour_to(-1)));
        self.ui.global::<Setup>().on_tour(|| with_app(App::start_tour));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blurring_keeps_the_light_and_loses_the_edges() {
        let (w, h) = (90, 60);
        let mut p = SharedPixelBuffer::<Rgba8Pixel>::new(w, h);
        for (i, c) in p.make_mut_slice().iter_mut().enumerate() {
            let v = if i as u32 % w < w / 2 { 0 } else { 200 };
            *c = Rgba8Pixel::new(v, 100, v, 255);
        }
        let b = soft(&p).to_rgba8().unwrap();
        let at = |x: u32, y: u32| b.as_slice()[(y * w + x) as usize];
        assert_eq!((b.width(), b.height()), (w, h));
        assert!((95..=100).contains(&at(5, 5).g) && (95..=100).contains(&at(80, 55).g));
        let middle = at(45, 30).r;
        assert!((60..140).contains(&middle) && at(2, 30).r < middle && at(87, 30).r > middle, "{middle}");
    }
}
