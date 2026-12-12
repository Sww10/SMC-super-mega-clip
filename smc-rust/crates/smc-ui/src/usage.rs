//! Counts the time spent on this PC and shows it on the Statistics page.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use slint::{Color, ComponentHandle, SharedString};
use smc_core::games::identify;
use smc_core::stats::{app_name, day_no, duration, scale, DayNo, Stats};
use smc_media::library::{size_text, Clip};
use smc_store::stats;
use smc_win::{apps, pc, screen};

use crate::{model, on_ui, with_app, App, DayBar, Figure, Share, Usage, UseRow};

const STEP: u64 = 5;
/// Not touched for this long: away from the PC.
const AWAY: Duration = Duration::from_secs(300);
const SAVE_EVERY: u32 = 6; // steps
const OLDER: [u64; 5] = [7, 14, 30, 60, 90];
const MOST_APPS: usize = 8;
const COLORS: [u32; 7] = [0x76B900, 0x38BDF8, 0xF59E0B, 0xEC4899, 0xA855F7, 0x14B8A6, 0x6B7280];

pub(crate) struct Tracker {
    shared: Arc<Shared>,
    month: Cell<bool>,
    older: Cell<usize>,
}

struct Shared {
    file: PathBuf,
    stats: Mutex<Stats>,
    on: AtomicBool,
    recording: AtomicBool,
}

impl Shared {
    fn stats(&self) -> MutexGuard<'_, Stats> {
        self.stats.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn count(&self) {
        let recording = self.recording.load(Ordering::Relaxed);
        if !self.on.load(Ordering::Relaxed) || pc::idle() > AWAY {
            return;
        }
        let window = apps::foreground();
        let game = window.as_ref().and_then(|w| identify(&w.exe, &w.class, &w.title, w.fullscreen));
        let is_game = game.is_some();
        let name = game.unwrap_or_else(|| app_name(window.as_ref().map_or("", |w| &w.exe)));
        self.stats().add(today(), STEP, &name, is_game, recording);
    }

    fn save(&self) {
        let now = self.stats().clone();
        let _ = stats::save(&self.file, &now); // tried again half a minute later
    }
}

fn today() -> DayNo {
    let l = screen::local(SystemTime::now());
    day_no(l.year.into(), l.month.into(), l.day.into())
}

impl Tracker {
    pub fn new(data: &Path) -> Tracker {
        let file = data.join("stats.json");
        let stats = Mutex::new(stats::load(&file));
        let shared = Shared { file, stats, on: AtomicBool::new(false), recording: AtomicBool::new(false) };
        Tracker { shared: Arc::new(shared), month: Cell::new(false), older: Cell::new(2) }
    }

    /// Count from now on, until the program ends.
    pub fn start(&self) {
        let s = self.shared.clone();
        std::thread::spawn(move || {
            let mut steps = 0;
            loop {
                std::thread::sleep(Duration::from_secs(STEP));
                s.count();
                steps += 1;
                if steps % SAVE_EVERY == 0 && s.on.load(Ordering::Relaxed) {
                    s.save();
                    on_ui(|a| {
                        if a.ui.window().is_visible() {
                            a.show_usage();
                        }
                    });
                }
            }
        });
    }

    pub fn set_recording(&self, on: bool) {
        self.shared.recording.store(on, Ordering::Relaxed);
    }

    /// What was counted since the last save. Nothing is written if nothing was ever counted.
    pub fn stop(&self) {
        if !self.shared.stats().days.is_empty() {
            self.shared.save();
        }
    }
}

fn clips_text(n: usize) -> String {
    format!("{n} clip{}", if n == 1 { "" } else { "s" })
}

fn rows(list: &[(String, u64)], sub: impl Fn(&str) -> String) -> Vec<UseRow> {
    let most = list.first().map_or(1, |x| x.1).max(1) as f32;
    let row = |(name, secs): &(String, u64)| {
        let sub = sub(name);
        UseRow {
            name: name.as_str().into(),
            time: duration(*secs).into(),
            clips: !sub.is_empty(),
            sub: sub.into(),
            part: *secs as f32 / most,
        }
    };
    list.iter().map(row).collect()
}

impl App {
    pub(crate) fn show_usage(&self) {
        let ui = self.ui.global::<Usage>();
        let on = self.settings.borrow().track_pc_time;
        self.usage.shared.on.store(on, Ordering::Relaxed);
        ui.set_tracking(on);

        let month = self.usage.month.get();
        let days = if month { 30 } else { 7 };
        let (s, now) = {
            let stats = self.usage.shared.stats();
            (stats.summary(today(), days), stats.days.get(&today()).map_or(0, |d| d.pc))
        };
        ui.set_today(if on { format!("Today: {} on PC", duration(now)) } else { "Screen time & storage".into() }.into());
        ui.set_range(month as i32);

        let clips = self.all_clips();
        let from = SystemTime::now() - Duration::from_secs(days as u64 * 86400);
        let figure = |title: &str, value: String, sub: String| Figure { title: title.into(), value: value.into(), sub: sub.into() };
        let games = s.games.len();
        ui.set_figures(model([
            figure("On the PC", duration(s.pc), format!("last {days} days")),
            figure("In games", duration(s.games.iter().map(|g| g.1).sum()), format!("{games} game{}", if games == 1 { "" } else { "s" })),
            figure("Recording", duration(s.recording), "time recorded".into()),
            figure("New clips", clips.iter().filter(|c| c.modified >= from).count().to_string(), format!("{} in total", clips.len())),
        ]));

        let (step, top) = scale(s.bars.iter().map(|b| b.pc).max().unwrap_or(0));
        let line = |i: u64| SharedString::from(match i * step {
            0 => "0".into(),
            t if t % 3600 == 0 => format!("{}h", t / 3600),
            t if t < 3600 => format!("{}m", t / 60),
            t => format!("{}h {}m", t / 3600, t / 60 % 60),
        });
        ui.set_lines(model((0..=top / step).rev().map(line)));
        let last = s.bars.len() - 1;
        ui.set_bars(model(s.bars.iter().enumerate().map(|(i, b)| DayBar {
            label: b.label.as_str().into(),
            value: duration(b.pc).into(),
            part: b.pc as f32 / top as f32,
            today: i == last,
        })));
        ui.set_change(s.change().into());

        let mut per_game: BTreeMap<&str, (u64, usize)> = BTreeMap::new();
        for c in &clips {
            let g = per_game.entry(&c.game).or_default();
            *g = (g.0 + c.bytes, g.1 + 1);
        }
        ui.set_games(model(rows(&s.games, |name| match per_game.get(name) {
            Some((bytes, n)) => format!("{} · {} · click to open them", clips_text(*n), size_text(*bytes)),
            None => String::new(),
        })));
        ui.set_apps(model(rows(&s.apps[..s.apps.len().min(MOST_APPS)], |_| String::new())));
        ui.set_system(model(rows(&s.system, |_| String::new())));
        let system = duration(s.system.iter().map(|x| x.1).sum());
        ui.set_system_total(format!("{system} (Lock screen, Explorer, SMC…)").into());

        let all: u64 = clips.iter().map(|c| c.bytes).sum();
        ui.set_storage(format!("{} in {}", size_text(all), clips_text(clips.len())).into());
        let mut per_game: Vec<_> = per_game.into_iter().collect();
        per_game.sort_by_key(|(_, (bytes, _))| std::cmp::Reverse(*bytes));
        if per_game.len() > COLORS.len() {
            let rest = per_game.split_off(COLORS.len() - 1);
            per_game.push(("Everything else", rest.iter().fold((0, 0), |sum, (_, x)| (sum.0 + x.0, sum.1 + x.1))));
        }
        let mut before = 0;
        ui.set_shares(model(per_game.into_iter().zip(COLORS).map(|((name, (bytes, n)), ink)| {
            let from = before as f32 / all.max(1) as f32;
            before += bytes;
            Share {
                name: name.into(),
                size: format!("{}  ·  {}", size_text(bytes), clips_text(n)).into(),
                from,
                part: bytes as f32 / all.max(1) as f32,
                ink: Color::from_argb_encoded(0xFF00_0000 | ink),
            }
        })));
        self.show_cleaning();
    }

    /// Clips nobody seems to need: old, not a favorite, not edited, and made by SMC.
    fn old_clips(&self) -> Vec<Clip> {
        let s = self.settings.borrow();
        let limit = SystemTime::now() - Duration::from_secs(OLDER[self.usage.older.get()] * 86400);
        let mut all = self.all_clips();
        all.retain(|c| {
            c.modified < limit
                && c.badge().is_empty()
                && c.path.starts_with(&s.clips_dir)
                && !s.favorites.iter().any(|f| Path::new(f) == c.path)
        });
        all
    }

    fn show_cleaning(&self) {
        let ui = self.ui.global::<Usage>();
        let old = self.old_clips();
        ui.set_older(self.usage.older.get() as i32);
        ui.set_can_clean(!old.is_empty());
        ui.set_clean_text(
            if old.is_empty() {
                "Nothing to delete with this choice".into()
            } else {
                format!("{} · {}", clips_text(old.len()), size_text(old.iter().map(|c| c.bytes).sum()))
            }
            .into(),
        );
    }

    pub(crate) fn connect_usage(&self) {
        let u = self.ui.global::<Usage>();
        u.on_close(|| with_app(|a| a.go(-1)));
        u.on_pick_range(|i| {
            with_app(|a| {
                a.usage.month.set(i == 1);
                a.show_usage();
            })
        });
        u.on_open_game(|game| with_app(|a| a.show_game(&game)));
        u.on_pick_older(|i| {
            with_app(|a| {
                a.usage.older.set(i as usize);
                a.show_cleaning();
            })
        });
        u.on_clean(|| {
            with_app(|a| {
                let old = a.old_clips().into_iter().map(|c| c.path).collect();
                a.ui.global::<Usage>().set_cleaning(false);
                a.ask_delete(old); // moves nothing before the answer
            })
        });
    }
}
