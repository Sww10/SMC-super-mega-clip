//! cargo run --release -- [folder with .jpg thumbnails] [--bench out.ppm]
//! SLINT_BACKEND=winit-software switches from the GPU (OpenGL) to the CPU renderer.
#![windows_subsystem = "windows"]

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use slint::winit_030::WinitWindowAccessor;
use slint::{Color, ComponentHandle, Image, Model, ModelNotify, ModelRc, ModelTracker, SharedString, VecModel};
use smc_core::theme::{themes, Rgb};

slint::include_modules!();

/// Rows of cards; a thumbnail is only read from disk when its row scrolls into view.
struct Rows {
    thumbs: Vec<PathBuf>,
    count: usize,
    columns: Cell<usize>,
    notify: ModelNotify,
}

impl Rows {
    fn clip(&self, i: usize) -> Clip {
        const TITLES: [(&str, &str); 4] =
            [("Ace on the last round", "VALORANT"), ("هدف في الدقيقة الأخيرة", "EA FC 26"), ("Clutch 1v4 مع الشباب", "Counter-Strike 2"), ("Boss down, finally", "Elden Ring")];
        let (title, game) = TITLES[i % TITLES.len()];
        let thumb = self.thumbs.get(i % self.thumbs.len().max(1)).and_then(|p| Image::load_from_path(p).ok());
        Clip {
            title: title.into(),
            game: game.into(),
            duration: format!("{}:{:02}", i % 10, i * 7 % 60).into(),
            age: format!("{} h ago", i + 1).into(),
            thumb: thumb.unwrap_or_default(),
        }
    }
}

impl Model for Rows {
    type Data = ModelRc<Clip>;
    fn row_count(&self) -> usize {
        self.count.div_ceil(self.columns.get())
    }
    fn row_data(&self, row: usize) -> Option<Self::Data> {
        let c = self.columns.get();
        let range = row * c..((row + 1) * c).min(self.count);
        (!range.is_empty()).then(|| ModelRc::new(VecModel::from_iter(range.map(|i| self.clip(i)))))
    }
    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
}

fn apply_theme(ui: &Gallery, index: usize) {
    let all = themes();
    let p = &all[index % all.len()];
    let c = |Rgb(r, g, b): Rgb| Color::from_rgb_u8(r, g, b);
    let t = ui.global::<Theme>();
    t.set_bg_base(c(p.bg_base));
    t.set_bg_sidebar(c(p.bg_sidebar));
    t.set_bg_surface(c(p.bg_surface));
    t.set_bg_elevated(c(p.bg_elevated));
    t.set_bg_hover(c(p.bg_hover));
    t.set_border(c(p.border));
    t.set_accent(c(p.accent));
    t.set_accent_secondary(c(p.accent_secondary));
    t.set_accent_text(c(p.accent_text));
    t.set_text_primary(c(p.text_primary));
    t.set_text_secondary(c(p.text_secondary));
    t.set_danger(c(p.danger));
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let start = Instant::now();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let bench = args.iter().position(|a| a == "--bench").and_then(|i| args.get(i + 1)).cloned();
    let mut thumbs: Vec<PathBuf> = args
        .first()
        .and_then(|d| std::fs::read_dir(d).ok())
        .map(|d| d.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "jpg")).collect())
        .unwrap_or_default();
    thumbs.sort();

    let ui = Gallery::new()?;
    let rows = Rc::new(Rows { thumbs, count: 1000, columns: Cell::new(3), notify: ModelNotify::default() });
    ui.set_rows(rows.clone().into());
    ui.set_clip_count(rows.count as i32);
    ui.set_theme_names(ModelRc::new(VecModel::from_iter(themes().iter().map(|t| SharedString::from(t.name)))));
    apply_theme(&ui, 0);

    let weak = ui.as_weak();
    ui.on_columns_changed(move || {
        let columns = weak.unwrap().get_columns().max(1) as usize;
        if rows.columns.replace(columns) != columns {
            rows.notify.reset();
        }
    });
    let weak = ui.as_weak();
    ui.on_pick_theme(move |i| apply_theme(&weak.unwrap(), i as usize));
    let weak = ui.as_weak();
    ui.on_drag(move || {
        weak.unwrap().window().with_winit_window(|w| w.drag_window());
    });
    let weak = ui.as_weak();
    ui.on_minimize(move || weak.unwrap().window().set_minimized(true));
    let weak = ui.as_weak();
    ui.on_maximize(move || {
        let ui = weak.unwrap();
        ui.window().set_maximized(!ui.window().is_maximized());
    });
    ui.on_close_window(|| drop(slint::quit_event_loop()));

    let timers = RefCell::new(vec![]);
    if let Some(out) = bench {
        run_bench(&ui, start, out, &timers);
    }
    ui.run()?;
    Ok(())
}

/// Startup time, then 4 s of fast scrolling, then a screenshot; stays open idle for outside measuring.
fn run_bench(ui: &Gallery, start: Instant, out: String, timers: &RefCell<Vec<slint::Timer>>) {
    let report = Rc::new(RefCell::new(String::new()));
    let frames = Rc::new(RefCell::new(Vec::<Instant>::new()));
    let (f, r) = (frames.clone(), report.clone());
    let notifier = ui.window().set_rendering_notifier(move |state, _| {
        if matches!(state, slint::RenderingState::AfterRendering) {
            if f.borrow().is_empty() {
                r.borrow_mut().push_str(&format!("first frame {} ms\n", start.elapsed().as_millis()));
            }
            f.borrow_mut().push(Instant::now());
        }
    });
    if notifier.is_err() {
        report.borrow_mut().push_str("no frame information from this renderer\n");
    }
    let once = |ms, f: Box<dyn FnOnce()>| {
        let t = slint::Timer::default();
        let mut f = Some(f);
        t.start(slint::TimerMode::SingleShot, Duration::from_millis(ms), move || {
            if let Some(f) = f.take() {
                f()
            }
        });
        timers.borrow_mut().push(t);
    };
    let r = report.clone();
    once(0, Box::new(move || r.borrow_mut().push_str(&format!("event loop {} ms\n", start.elapsed().as_millis()))));

    let scroll = Rc::new(slint::Timer::default());
    let (weak, s, f) = (ui.as_weak(), scroll.clone(), frames.clone());
    once(1500, Box::new(move || {
        f.borrow_mut().clear();
        f.borrow_mut().push(Instant::now());
        let t0 = Instant::now();
        s.start(slint::TimerMode::Repeated, Duration::from_millis(4), move || {
            weak.unwrap().set_scroll(-2500.0 * t0.elapsed().as_secs_f32()); // px per second
        });
    }));
    let weak = ui.as_weak();
    once(5500, Box::new(move || {
        scroll.stop();
        let mut gaps: Vec<f64> = frames.borrow().windows(2).map(|w| (w[1] - w[0]).as_secs_f64() * 1e3).collect();
        gaps.sort_by(f64::total_cmp);
        if let (Some(max), false) = (gaps.last(), gaps.is_empty()) {
            let at = |q: f64| gaps[((gaps.len() - 1) as f64 * q) as usize];
            report.borrow_mut().push_str(&format!(
                "scrolling: {:.0} fps, frame gap median {:.1} / 99% {:.1} / worst {max:.1} ms\n",
                gaps.len() as f64 / 4.0, at(0.5), at(0.99)
            ));
        }
        let ui = weak.unwrap();
        ui.set_scroll(0.0);
        let mut text = report.borrow().clone();
        match ui.window().take_snapshot() {
            Ok(b) => {
                let mut ppm = format!("P6\n{} {}\n255\n", b.width(), b.height()).into_bytes();
                b.as_slice().iter().for_each(|p| ppm.extend([p.r, p.g, p.b]));
                let _ = std::fs::write(&out, ppm);
            }
            Err(e) => text.push_str(&format!("no screenshot: {e}\n")),
        }
        let _ = std::fs::write(format!("{out}.txt"), text);
    }));
}
