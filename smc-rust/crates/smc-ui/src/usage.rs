//! Counts the time spent on this PC, tells the user what they asked to be told, and fills the page "Screen time": a day
//! with its story, a week, a month, and the report of every Sunday.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer, SharedString};
use smc_core::games::identify;
use smc_core::stats::{app_name, date, day_no, duration, scale, sunday, Day, DayNo, Moment, Stats, Summary};
use smc_media::library::Clip;
use smc_store::stats;
use smc_win::{apps, files, pc, screen};

use crate::gallery::MONTHS;
use crate::report::{bars, brief, clock, compare, facts, hour, month_of, short, weekday_name};
use crate::{model, on_ui, with_app, App, DayCell, Kind, StoryClip, StoryRow, Usage, UseBar, UseRow};

const STEP: u64 = 5;
/// Not touched for this long: away from the PC.
const AWAY: Duration = Duration::from_secs(300);
const SAVE_EVERY: u32 = 6; // steps
/// The page of the window.
const PAGE: i32 = 3;
/// The signs of programs, each as its points.
const SIGNS: &str = "signs";
/// Minutes: what can be chosen for a program, and for a break.
const LIMITS: [i64; 6] = [0, 30, 60, 120, 180, 240];
const RESTS: [i64; 5] = [0, 45, 60, 90, 120];
/// Shorter parts of a day are left out of its story.
const WORTH: u16 = 3;
const MOST_LINES: usize = 40;
const CLIPS_IN_LINE: usize = 4;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum View {
    Day,
    Week,
    Month,
}

pub(crate) struct Tracker {
    shared: Arc<Shared>,
    view: Cell<View>,
    /// The day that is looked at, or one in the week or month; nothing: today.
    day: Cell<Option<DayNo>>,
    /// The program that is open.
    app: RefCell<String>,
    /// The Sunday the open report begins with.
    week: Cell<DayNo>,
    signs: RefCell<HashMap<String, Image>>,
    /// The clips of the story, as they are numbered there.
    clips: RefCell<Vec<Clip>>,
}

struct Shared {
    file: PathBuf,
    signs: PathBuf,
    stats: Mutex<Stats>,
    on: AtomicBool,
    recording: AtomicBool,
    /// Programs and how many seconds of them are enough for a day.
    limits: Mutex<Vec<(String, u64)>>,
    /// Minutes until a break is due; 0: never.
    rest: AtomicI64,
    /// What was said already. Breaks: how many were due.
    told: Mutex<(HashSet<(DayNo, String)>, i64)>,
    looked: Mutex<HashSet<String>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Where the sign of a program lies.
fn sign_file(dir: &Path, name: &str) -> PathBuf {
    let plain: String = name.chars().map(|c| if c.is_alphanumeric() || " -_".contains(c) { c } else { '_' }).take(80).collect();
    dir.join(plain + ".sign")
}

impl Shared {
    fn stats(&self) -> MutexGuard<'_, Stats> {
        lock(&self.stats)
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
        let now = now();
        let (used, sitting) = {
            let mut s = self.stats();
            s.add(now, STEP, &name, is_game, recording);
            let d = &s.days[&now.day];
            (d.games.get(&name).or(d.apps.get(&name)).copied().unwrap_or(0), s.sitting(now))
        };
        if let Some(w) = window.filter(|_| lock(&self.looked).insert(name.clone())) {
            let to = sign_file(&self.signs, &name);
            if !to.is_file() {
                if let Some((_, data)) = apps::icon(&w.path) {
                    let _ = std::fs::create_dir_all(&self.signs).and_then(|()| std::fs::write(&to, data));
                }
            }
        }
        self.remind(now, &name, used, sitting);
    }

    /// Only what the user asked for, and each thing once.
    fn remind(&self, now: Moment, name: &str, used: u64, sitting: i64) {
        let enough = lock(&self.limits).iter().find(|l| l.0 == name).map(|l| l.1);
        let mut told = lock(&self.told);
        if enough.is_some_and(|e| used >= e) && told.0.insert((now.day, name.into())) {
            let title = format!("{} of {name} today", duration(used));
            on_ui(move |a| a.tell(Kind::Info, &title, "That is as much as you wanted for a day"));
        }
        let rest = self.rest.load(Ordering::Relaxed);
        let due = if rest > 0 { sitting / rest } else { 0 };
        if due > told.1 {
            let title = format!("{} without a break", brief(sitting as u64 * 60));
            on_ui(move |a| a.tell(Kind::Info, &title, "Stand up, drink something, look out of the window"));
        }
        told.1 = due;
    }

    fn save(&self) {
        let now = self.stats().clone();
        let _ = stats::save(&self.file, &now); // tried again half a minute later
    }
}

fn now() -> Moment {
    moment(SystemTime::now())
}

fn moment(t: SystemTime) -> Moment {
    let l = screen::local(t);
    Moment { day: day_no(l.year.into(), l.month.into(), l.day.into()), minute: l.hour * 60 + l.minute }
}

fn today() -> DayNo {
    now().day
}

impl Tracker {
    pub fn new(data: &Path) -> Tracker {
        let file = data.join("stats.json");
        let shared = Shared {
            stats: Mutex::new(stats::load(&file)),
            file,
            signs: data.join(SIGNS),
            on: AtomicBool::new(false),
            recording: AtomicBool::new(false),
            limits: Mutex::default(),
            rest: AtomicI64::new(0),
            told: Mutex::default(),
            looked: Mutex::default(),
        };
        Tracker {
            shared: Arc::new(shared),
            view: Cell::new(View::Day),
            day: Cell::default(),
            app: RefCell::default(),
            week: Cell::default(),
            signs: RefCell::default(),
            clips: RefCell::default(),
        }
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
                        a.maybe_report();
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

    fn sign(&self, name: &str) -> Option<Image> {
        if let Some(known) = self.signs.borrow().get(name) {
            return Some(known.clone());
        }
        let data = std::fs::read(sign_file(&self.shared.signs, name)).ok()?;
        let side = (data.len() / 4).isqrt();
        if side == 0 || side * side * 4 != data.len() {
            return None;
        }
        let mut p = SharedPixelBuffer::<Rgba8Pixel>::new(side as u32, side as u32);
        p.make_mut_bytes().copy_from_slice(&data);
        let i = Image::from_rgba8(p);
        self.signs.borrow_mut().insert(name.into(), i.clone());
        Some(i)
    }
}

/// Beside a line of the chart.
fn line(secs: u64) -> SharedString {
    match secs {
        0 => "0".into(),
        t if t % 3600 == 0 => format!("{}h", t / 3600).into(),
        t if t < 3600 => format!("{}m", t / 60).into(),
        t => format!("{}h {}m", t / 3600, t / 60 % 60).into(),
    }
}

impl App {
    pub(crate) fn use_row(&self, name: &str, secs: u64, most: u64, game: bool) -> UseRow {
        let sign = self.usage.sign(name);
        UseRow {
            name: name.into(),
            time: brief(secs).into(),
            sub: "".into(),
            part: secs as f32 / most.max(1) as f32,
            game,
            has_sign: sign.is_some(),
            sign: sign.unwrap_or_default(),
            over: false,
        }
    }

    /// In minutes; 0: none.
    fn limit_of(&self, name: &str) -> i64 {
        let s = self.settings.borrow();
        let of = s.app_limits.iter().filter_map(|l| l.rsplit_once('|')).find(|l| l.0 == name);
        of.and_then(|l| l.1.parse().ok()).unwrap_or(0)
    }

    /// What the counting has to know about the settings.
    fn pass_limits(&self) {
        let s = self.settings.borrow();
        let all = s.app_limits.iter().filter_map(|l| l.rsplit_once('|'));
        *lock(&self.usage.shared.limits) = all.filter_map(|(n, m)| Some((n.to_string(), m.parse::<u64>().ok()? * 60))).collect();
        self.usage.shared.rest.store(s.rest_after, Ordering::Relaxed);
        self.ui.global::<Usage>().set_rest(RESTS.iter().position(|r| *r == s.rest_after).unwrap_or(0) as i32);
    }

    pub(crate) fn show_usage(&self) {
        let ui = self.ui.global::<Usage>();
        let on = self.settings.borrow().track_pc_time;
        self.usage.shared.on.store(on, Ordering::Relaxed);
        ui.set_tracking(on);
        let used = self.usage.shared.stats().days.get(&today()).map_or(0, |d| d.pc);
        ui.set_today(match (on, ui.get_report_ready()) {
            (_, true) => "★ Your week is ready".into(),
            (true, _) => format!("Today: {} on PC", duration(used)).into(),
            _ => "How you spend your time".into(),
        });
        // The rest is work nobody would see.
        if self.ui.get_page() != PAGE {
            return;
        }
        let stats = self.usage.shared.stats().clone();
        let (now, view) = (today(), self.usage.view.get());
        let day = self.usage.day.get().unwrap_or(now).min(now);
        let (from, to) = match view {
            View::Day => (day, day),
            View::Week => (sunday(day), sunday(day) + 6),
            View::Month => month_of(day),
        };
        let s = stats.summary(to, to - from + 1);
        let clips = self.all_clips();
        let made = clips.iter().filter(|c| (from..=to).contains(&moment(c.modified).day)).count();
        ui.set_view(view as i32);
        ui.set_now(to >= now);
        let title = match view {
            View::Day if day == now => format!("Today, {}", short(day)),
            View::Day if day == now - 1 => format!("Yesterday, {}", short(day)),
            View::Day => format!("{}, {}", weekday_name(day), short(day)),
            View::Week if to >= now => "This week".into(),
            View::Week => format!("{} to {}", short(from), short(to)),
            View::Month => {
                let (y, m, _) = date(day);
                format!("{} {y}", MONTHS[m as usize - 1])
            }
        };
        ui.set_title(title.into());
        let games: u64 = s.games.iter().map(|g| g.1).sum();
        ui.set_total(duration(s.pc).into());
        ui.set_games_time(line(games / 60 * 60));
        ui.set_apps_time(line((s.pc - games.min(s.pc)) / 60 * 60));
        ui.set_games_part(games as f32 / s.pc.max(1) as f32);
        let (text, more) = compare(&stats, view, from, to, now, s.pc);
        ui.set_versus(text.into());
        ui.set_more(more);
        ui.set_facts(model(facts(&stats, view, from, to, &s, made)));
        self.show_bars(&stats, view, day, now, &s);
        self.show_story(stats.days.get(&day).filter(|_| view == View::Day), &clips, day);

        let mut all: Vec<(&str, u64, bool)> = s.games.iter().map(|g| (g.0.as_str(), g.1, true)).collect();
        all.extend(s.apps.iter().map(|a| (a.0.as_str(), a.1, false)));
        all.retain(|a| a.1 >= 60);
        all.sort_by_key(|a| std::cmp::Reverse(a.1));
        let most = all.first().map_or(1, |a| a.1);
        ui.set_programs(model(all.into_iter().map(|(name, secs, game)| {
            let (mut r, limit) = (self.use_row(name, secs, most, game), self.limit_of(name) as u64 * 60);
            if view == View::Day && limit > 0 {
                r.over = secs >= limit;
                r.sub = format!("of {}", line(limit)).into();
            }
            r
        })));
        let system: u64 = s.system.iter().map(|x| x.1).sum();
        let text = if system < 60 { String::new() } else { format!("And {} in Windows itself and in SMC", brief(system)) };
        ui.set_system(text.into());
        ui.set_has_report(stats.report(sunday(now) - 7).is_some());
        if ui.get_app_open() {
            self.show_app();
        }
    }

    fn show_bars(&self, stats: &Stats, view: View, day: DayNo, now: DayNo, s: &Summary) {
        let ui = self.ui.global::<Usage>();
        let most = |s: &Summary| s.bars.iter().map(|b| b.pc).max().unwrap_or(0);
        ui.set_bars_note("".into());
        match view {
            View::Week => {
                let (step, top) = scale(most(s));
                ui.set_lines(model((0..=top / step).rev().map(|i| line(i * step))));
                ui.set_bars(model(bars(s, top, now, None)));
                ui.set_bars_note("Click a day to look inside".into());
            }
            View::Day => {
                let week = stats.summary(sunday(day) + 6, 7);
                ui.set_week(model(bars(&week, most(&week).max(3600), now, Some(day))));
                let Some(d) = stats.days.get(&day).filter(|d| d.awake().is_some()) else {
                    return ui.set_bars(model(Vec::<UseBar>::new()));
                };
                let this = if day == now { screen::local(SystemTime::now()).hour as usize } else { 99 };
                let part = |secs: u64| (secs as f32 / 3600.0).min(1.0);
                ui.set_lines(model(["1h", "30m", "0"].map(SharedString::from)));
                ui.set_bars(model(d.hours.iter().enumerate().map(|(h, [g, a])| UseBar {
                    day: 0,
                    label: if h % 3 == 0 { hour(h).into() } else { "".into() },
                    value: brief(g + a).into(),
                    games: part(*g),
                    apps: part(*a).min(1.0 - part(*g)),
                    chosen: false,
                    today: h == this,
                })));
                let busy = (0..24).max_by_key(|h| d.hours[*h][0] + d.hours[*h][1]).unwrap_or(0);
                ui.set_bars_note(format!("Busiest from {} to {}", hour(busy), hour(busy + 1)).into());
            }
            View::Month => {
                let (from, _) = month_of(day);
                let most = most(s).max(3600) as f32;
                ui.set_first_cell((from - sunday(from)) as i32);
                ui.set_cells(model(s.bars.iter().map(|b| DayCell {
                    day: b.day as i32,
                    number: date(b.day).2.to_string().into(),
                    value: brief(b.pc).into(),
                    part: b.pc as f32 / most,
                    today: b.day == now,
                    ahead: b.day > now,
                })));
            }
        }
    }

    /// What followed what, with the clips that were made then.
    fn show_story(&self, d: Option<&Day>, clips: &[Clip], day: DayNo) {
        let (mut kept, mut rows): (Vec<Clip>, Vec<StoryRow>) = Default::default();
        let spans = d.map(|d| d.story.as_slice()).unwrap_or_default();
        let made: Vec<(u16, &Clip)> =
            clips.iter().map(|c| (moment(c.modified), c)).filter(|(m, _)| m.day == day).map(|(m, c)| (m.minute, c)).collect();
        for (i, s) in spans.iter().enumerate() {
            // A clip is saved a moment after what it shows.
            let next = spans.get(i + 1).map_or(1440, |n| n.from);
            let until = (s.to + 3).min(next.saturating_sub(1)).max(s.to);
            let here: Vec<&Clip> = made.iter().filter(|(m, _)| (s.from..=until).contains(m)).map(|x| x.1).collect();
            if s.to - s.from < WORTH && here.is_empty() {
                continue;
            }
            let first = kept.len();
            kept.extend(here.iter().filter(|c| c.thumb.is_some()).take(CLIPS_IN_LINE).map(|c| (*c).clone()));
            let shown = kept.len() - first;
            let sign = self.usage.sign(&s.name);
            rows.push(StoryRow {
                time: clock(s.from).into(),
                name: s.name.as_str().into(),
                long: brief(u64::from(s.to - s.from + 1) * 60).into(),
                game: s.game,
                has_sign: sign.is_some(),
                sign: sign.unwrap_or_default(),
                clips: model(kept[first..].iter().enumerate().map(|(n, c)| StoryClip {
                    id: (first + n) as i32,
                    thumb: c.thumb.as_ref().and_then(|t| Image::load_from_path(t).ok()).unwrap_or_default(),
                })),
                more: if shown > 0 && here.len() > shown { format!("+{} more", here.len() - shown).into() } else { "".into() },
            });
        }
        // The newest first: that is what the user remembers.
        rows.reverse();
        rows.truncate(MOST_LINES);
        self.usage.clips.replace(kept);
        self.ui.global::<Usage>().set_story(model(rows));
    }

    // ---------------------------------------------------------------------- one program

    fn show_app(&self) {
        let ui = self.ui.global::<Usage>();
        let name = self.usage.app.borrow().clone();
        let (stats, now) = (self.usage.shared.stats().clone(), today());
        let game = stats.days.values().any(|d| d.games.contains_key(&name));
        let days = stats.history(&name, now, 14);
        let most = days.iter().map(|d| d.1).max().unwrap_or(0).max(600) as f32;
        let (sum, used) = (days.iter().map(|d| d.1).sum::<u64>(), days.iter().filter(|d| d.1 > 0).count() as u64);
        ui.set_app(self.use_row(&name, days.last().map_or(0, |d| d.1), 1, game));
        ui.set_app_total(brief(sum).into());
        ui.set_app_average(match used {
            0 => "Not used in the last two weeks".into(),
            n => format!("{} on a day with it. Used on {n} of 14 days", brief(sum / n)).into(),
        });
        ui.set_app_bars(model(days.iter().map(|(d, secs)| UseBar {
            day: 0,
            label: if *d == now { "Today".into() } else { date(*d).2.to_string().into() },
            value: brief(*secs).into(),
            games: if game { *secs as f32 / most } else { 0.0 },
            apps: if game { 0.0 } else { *secs as f32 / most },
            chosen: false,
            today: *d == now,
        })));
        let limit = self.limit_of(&name);
        ui.set_app_limit(LIMITS.iter().position(|l| *l == limit).unwrap_or(0) as i32);
        let clips = self.all_clips().iter().filter(|c| c.game == name).count();
        let text = match clips {
            0 => String::new(),
            1 => "Show its clip".into(),
            n => format!("Show its {n} clips"),
        };
        ui.set_app_clips(text.into());
    }

    // ---------------------------------------------------------------------- the report

    /// On Sunday the week before is ready. Whoever was not there then hears of it the next time.
    fn maybe_report(&self) {
        let this = sunday(today());
        let told = self.settings.borrow().last_report;
        if told >= this || self.recording_since.get().is_some() || apps::foreground().is_some_and(|w| w.fullscreen) {
            return;
        }
        let there = self.usage.shared.stats().report(this - 7).is_some();
        self.settings.borrow_mut().last_report = this;
        self.save();
        if there {
            self.ui.global::<Usage>().set_report_ready(true);
            self.show_usage();
            self.tell(Kind::Info, "Your week is ready", "Open SMC, then Screen time");
        }
    }

    fn show_report(&self, week: DayNo) {
        let ui = self.ui.global::<Usage>();
        let stats = self.usage.shared.stats().clone();
        let Some(r) = stats.report(week) else { return };
        self.usage.week.set(week);
        ui.set_older(stats.report(week - 7).is_some());
        ui.set_newer(week + 13 < today() && stats.report(week + 7).is_some());
        let made = self.all_clips().iter().filter(|c| (week..week + 7).contains(&moment(c.modified).day)).count();
        ui.set_report(self.report_card(&r, week, made));
        ui.set_report_ready(false);
        ui.set_report_open(true);
        self.show_usage();
    }

    pub(crate) fn connect_usage(&self) {
        self.pass_limits();
        let u = self.ui.global::<Usage>();
        u.on_close(|| with_app(|a| a.go(-1)));
        u.on_pick_view(|i| {
            with_app(|a| {
                a.usage.view.set([View::Day, View::Week, View::Month][i.clamp(0, 2) as usize]);
                a.show_usage();
            })
        });
        u.on_move(|by| {
            with_app(|a| {
                let now = today();
                let day = a.usage.day.get().unwrap_or(now);
                let to = match a.usage.view.get() {
                    View::Day => day + i64::from(by),
                    View::Week => day + 7 * i64::from(by),
                    View::Month if by > 0 => month_of(day).1 + 1,
                    View::Month => month_of(day).0 - 1,
                };
                a.usage.day.set(Some(to).filter(|t| *t < now));
                a.show_usage();
            })
        });
        u.on_go_today(|| {
            with_app(|a| {
                a.usage.day.set(None);
                a.show_usage();
            })
        });
        u.on_pick_day(|d| {
            with_app(|a| {
                a.usage.view.set(View::Day);
                a.usage.day.set(Some(i64::from(d)).filter(|d| *d < today()));
                a.show_usage();
            })
        });
        u.on_watch(|i| {
            with_app(|a| {
                let clip = a.usage.clips.borrow().get(i as usize).cloned();
                if let Some(c) = clip {
                    a.watch(c);
                }
            })
        });
        u.on_open_app(|name| {
            with_app(|a| {
                a.usage.app.replace(name.into());
                a.show_app();
                a.ui.global::<Usage>().set_app_open(true);
            })
        });
        u.on_pick_limit(|i| {
            with_app(|a| {
                let (name, minutes) = (a.usage.app.borrow().clone(), LIMITS[i.clamp(0, 5) as usize]);
                {
                    let all = &mut a.settings.borrow_mut().app_limits;
                    all.retain(|l| l.rsplit_once('|').is_some_and(|l| l.0 != name));
                    if minutes > 0 {
                        all.push(format!("{name}|{minutes}"));
                    }
                }
                lock(&a.usage.shared.told).0.retain(|t| t.1 != name);
                a.save();
                a.pass_limits();
                a.show_usage();
            })
        });
        u.on_show_clips(|| {
            with_app(|a| {
                a.ui.global::<Usage>().set_app_open(false);
                let name = a.usage.app.borrow().clone();
                a.show_game(&name);
            })
        });
        u.on_pick_rest(|i| {
            with_app(|a| {
                a.settings.borrow_mut().rest_after = RESTS[i.clamp(0, 4) as usize];
                a.save();
                a.pass_limits();
            })
        });
        u.on_open_report(|| with_app(|a| a.show_report(sunday(today()) - 7)));
        u.on_other_report(|by| with_app(|a| a.show_report(a.usage.week.get() + 7 * i64::from(by))));
        u.on_copy_report(|x, y, w, h| {
            with_app(|a| match a.window_part([x, y, w, h]).is_some_and(|p| files::copy_picture(&p.bmp()).is_ok()) {
                true => a.toast(Kind::Done, "Your week is copied", "Paste it anywhere, like Discord"),
                false => a.toast(Kind::Problem, "Not copied", "Try it once more"),
            })
        });
    }
}
