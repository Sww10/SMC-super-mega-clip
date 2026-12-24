//! How long the PC, games and programs were used, per day, and what the Statistics page says about it.

use std::collections::BTreeMap;

/// Days are numbered from 1970-01-01, on the user's calendar.
pub type DayNo = i64;

/// Older days are forgotten.
const KEEP_DAYS: i64 = 400;
const KEEP_STORY: i64 = 60;
const MOST_SPANS: usize = 300;
/// Away for more minutes than this is a break.
const BREAK: i64 = 5;
/// Programs that belong to Windows, or are us.
pub const SYSTEM: [&str; 8] = [
    "Desktop", "File Explorer", "Lock screen", "SMC", "Start menu", "Windows Search", "Windows Shell", "Windows app",
];

const NAMES: &[(&str, &str)] = &[
    ("discord", "Discord"), ("discordptb", "Discord"), ("discordcanary", "Discord"), ("discorddevelopment", "Discord"),
    ("spotify", "Spotify"), ("telegram", "Telegram"), ("slack", "Slack"), ("teams", "Microsoft Teams"),
    ("ms-teams", "Microsoft Teams"), ("zoom", "Zoom"), ("ts3client_win64", "TeamSpeak"), ("itunes", "iTunes"),
    ("applemusic", "Apple Music"), ("tidal", "TIDAL"), ("foobar2000", "foobar2000"), ("musicbee", "MusicBee"),
    ("potplayermini64", "PotPlayer"), ("mpv", "mpv"), ("vivaldi", "Vivaldi"), ("zen", "Zen Browser"), ("arc", "Arc"),
    ("chrome", "Google Chrome"), ("msedge", "Microsoft Edge"), ("firefox", "Firefox"), ("brave", "Brave"), ("opera", "Opera"),
    ("robloxstudiobeta", "Roblox Studio"), ("steam", "Steam"), ("steamwebhelper", "Steam"),
    ("epicgameslauncher", "Epic Games"), ("explorer", "File Explorer"), ("lockapp", "Lock screen"),
    ("searchhost", "Windows Search"), ("searchapp", "Windows Search"), ("startmenuexperiencehost", "Start menu"),
    ("shellexperiencehost", "Windows Shell"), ("textinputhost", "Windows Shell"),
    ("applicationframehost", "Windows app"), ("smc", "SMC"), ("clipvault", "SMC"), ("code", "VS Code"),
    ("obs64", "OBS"), ("parsecd", "Parsec"), ("vlc", "VLC"), ("mpc-hc64", "Media player"), ("winword", "Word"),
    ("excel", "Excel"), ("powerpnt", "PowerPoint"), ("whatsapp", "WhatsApp"), ("snippingtool", "Snipping Tool"),
    ("wallpaper64", "Wallpaper Engine"), ("nvidia app", "NVIDIA App"), ("nvidia overlay", "NVIDIA App"),
    ("ultimatecrosshairpro", "Crosshair overlay"), ("windowsterminal", "Terminal"), ("pwsh", "PowerShell"),
];

/// "chrome.exe" -> "Google Chrome"; unknown programs keep their file name.
pub fn app_name(exe: &str) -> String {
    let low = exe.trim().to_lowercase();
    let stem = low.strip_suffix(".exe").unwrap_or(&low);
    match NAMES.iter().find(|(n, _)| *n == stem) {
        Some((_, name)) => name.to_string(),
        None if stem.is_empty() => "Desktop".into(),
        None => crate::games::pretty(exe),
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Day {
    pub pc: u64,
    pub recording: u64,
    pub games: BTreeMap<String, u64>,
    pub apps: BTreeMap<String, u64>,
    /// Seconds in games and in other programs, for each hour. All 0 for days of older versions.
    pub hours: [[u64; 2]; 24],
    /// What followed what. Forgotten earlier than the rest.
    pub story: Vec<Span>,
    /// The longest time without a break, in minutes, and how many breaks there were.
    pub longest: u64,
    pub breaks: u64,
}

/// One program for a while, from and to a minute of the day.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub from: u16,
    pub to: u16,
    pub game: bool,
    pub name: String,
}

/// A day and the minute in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Moment {
    pub day: DayNo,
    pub minute: u16,
}

impl Moment {
    fn total(self) -> i64 {
        self.day * 1440 + i64::from(self.minute)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub days: BTreeMap<DayNo, Day>,
    /// Since when the user sits here without a break, and when they were last seen.
    pub run: Option<(i64, i64)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bar {
    pub day: DayNo,
    pub label: String,
    pub pc: u64,
    pub games: u64,
}

/// Everything about the last so many days. Lists: most used first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub bars: Vec<Bar>,
    pub pc: u64,
    pub recording: u64,
    /// The same number of days before; 0 if they were not all counted.
    pub before: u64,
    pub games: Vec<(String, u64)>,
    pub apps: Vec<(String, u64)>,
    pub system: Vec<(String, u64)>,
}

impl Stats {
    /// `secs` more in front of `name`.
    pub fn add(&mut self, now: Moment, secs: u64, name: &str, is_game: bool, recording: bool) {
        self.days.retain(|d, _| *d > now.day - KEEP_DAYS);
        self.days.range_mut(..=now.day - KEEP_STORY).for_each(|(_, d)| d.story.clear());
        let t = now.total();
        let rested = self.run.is_none_or(|(_, last)| t - last > BREAK || t < last);
        let from = if rested { t } else { self.run.map_or(t, |r| r.0) };
        self.run = Some((from, t));
        let day = self.days.entry(now.day).or_default();
        day.breaks += u64::from(rested && day.pc > 0);
        day.longest = day.longest.max((t - from) as u64);
        day.hours[usize::from(now.minute / 60).min(23)][usize::from(!is_game)] += secs;
        if !SYSTEM.contains(&name) {
            day.tell(now.minute, name, is_game);
        }
        day.pc += secs;
        day.recording += if recording { secs } else { 0 };
        *if is_game { &mut day.games } else { &mut day.apps }.entry(name.to_string()).or_default() += secs;
    }

    /// Minutes at the PC without a break until now.
    pub fn sitting(&self, now: Moment) -> i64 {
        self.run.filter(|(_, last)| now.total() - last <= BREAK).map_or(0, |(from, last)| last - from)
    }

    /// How long one program was used on each of the last days, the newest at the end.
    pub fn history(&self, name: &str, today: DayNo, days: i64) -> Vec<(DayNo, u64)> {
        let on = |d: &Day| d.games.get(name).or(d.apps.get(name)).copied().unwrap_or(0);
        (today - days + 1..=today).map(|d| (d, self.days.get(&d).map_or(0, on))).collect()
    }

    /// The week that began on this Sunday, if there is something to say about it.
    pub fn report(&self, sunday: DayNo) -> Option<Report> {
        let s = self.summary(sunday + 6, 7);
        if s.pc < 600 {
            return None;
        }
        let mut hours = [0u64; 24];
        let (mut longest, mut used, mut weekend) = (0, 0, 0);
        for (no, d) in self.days.range(sunday..sunday + 7) {
            d.hours.iter().zip(&mut hours).for_each(|(h, sum)| *sum += h[0] + h[1]);
            longest = longest.max(d.longest);
            used += usize::from(d.pc > 0);
            weekend += if matches!(weekday(*no), "Fri" | "Sat") { d.pc } else { 0 };
        }
        let counted = hours.iter().sum::<u64>().max(1);
        let part = |of: &[usize]| of.iter().map(|h| hours[*h]).sum::<u64>() as f64 / counted as f64;
        let peak = (0..24).filter(|h| hours[*h] > 0).max_by_key(|h| hours[*h]);
        let games: u64 = s.games.iter().map(|g| g.1).sum();
        let title = if games * 10 > s.pc * 6 {
            ("The Player", "Most of your week was play")
        } else if part(&[22, 23, 0, 1, 2, 3]) > 0.38 {
            ("The Night Owl", "Your PC is busiest when others sleep")
        } else if part(&[5, 6, 7, 8, 9, 10]) > 0.38 {
            ("The Early Bird", "You get things done before noon")
        } else if longest >= 240 {
            ("The Marathon Runner", "Once you sit down, you stay")
        } else if weekend * 2 > s.pc {
            ("The Weekend Hero", "Friday and Saturday are yours")
        } else if s.apps.len() >= 14 {
            ("The Explorer", "A little of everything, every day")
        } else {
            ("The All-Rounder", "Work, play and breaks, well mixed")
        };
        let best = s.bars.iter().max_by_key(|b| b.pc).map(|b| (b.day, b.pc))?;
        let mut top: Vec<(String, u64, bool)> = s.games.iter().map(|(n, t)| (n.clone(), *t, true)).collect();
        top.extend(s.apps.iter().map(|(n, t)| (n.clone(), *t, false)));
        top.sort_by_key(|t| std::cmp::Reverse(t.1));
        Some(Report { title, games, best, longest, used, peak, top, week: s })
    }

    pub fn summary(&self, today: DayNo, days: i64) -> Summary {
        let mut s = Summary::default();
        let (mut games, mut apps) = (BTreeMap::new(), BTreeMap::new());
        let none = Day::default();
        for day in today - days + 1..=today {
            let d = self.days.get(&day).unwrap_or(&none);
            let label = match (day == today, days <= 7) {
                (true, true) => "Today".into(),
                (_, true) => weekday(day).into(),
                _ => date(day).2.to_string(),
            };
            s.bars.push(Bar { day, label, pc: d.pc, games: d.games.values().sum() });
            s.pc += d.pc;
            s.recording += d.recording;
            for (from, to) in [(&d.games, &mut games), (&d.apps, &mut apps)] {
                for (name, secs) in from {
                    *to.entry(name.clone()).or_insert(0) += secs;
                }
            }
        }
        let start = today - 2 * days + 1;
        if self.days.keys().next().is_some_and(|first| *first <= start) {
            s.before = self.days.range(start..=today - days).map(|(_, d)| d.pc).sum();
        }
        let sorted = |m: BTreeMap<String, u64>| {
            let mut v: Vec<_> = m.into_iter().collect();
            v.sort_by_key(|(_, secs)| std::cmp::Reverse(*secs));
            v
        };
        s.games = sorted(games);
        (s.system, s.apps) = sorted(apps).into_iter().partition(|(n, _)| SYSTEM.contains(&n.as_str()));
        s
    }
}

impl Day {
    /// The user is in this program now.
    fn tell(&mut self, minute: u16, name: &str, game: bool) {
        // A glance at something else does not split the story.
        if self.story.last().is_some_and(|s| s.name != name && s.to == s.from && minute <= s.to + 1) {
            self.story.pop();
        }
        let full = self.story.len() >= MOST_SPANS;
        match self.story.last_mut() {
            Some(s) if s.name == name && minute <= s.to + 5 && minute >= s.from => s.to = s.to.max(minute),
            _ if full => {}
            _ => self.story.push(Span { from: minute, to: minute, game, name: name.into() }),
        }
    }

    /// The first and the last hour something was done in.
    pub fn awake(&self) -> Option<(usize, usize)> {
        let on = |h: &usize| self.hours[*h] != [0, 0];
        Some(((0..24).find(on)?, (0..24).rev().find(on)?))
    }
}

/// What a week was like.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub title: (&'static str, &'static str),
    pub games: u64,
    /// The day with the most, and how long that was.
    pub best: (DayNo, u64),
    /// Minutes without a break.
    pub longest: u64,
    /// Days with the PC on.
    pub used: usize,
    /// The busiest hour; unknown for older weeks.
    pub peak: Option<usize>,
    /// Games and programs, most used first: name, seconds, is a game.
    pub top: Vec<(String, u64, bool)>,
    pub week: Summary,
}

/// The Sunday at or before this day.
pub fn sunday(day: DayNo) -> DayNo {
    day - (day + 4).rem_euclid(7)
}

impl Summary {
    /// "+12% vs the 7 days before"; empty if there is nothing to compare with.
    pub fn change(&self) -> String {
        if self.before == 0 {
            return String::new();
        }
        let p = (self.pc as f64 / self.before as f64 - 1.0) * 100.0;
        format!("{p:+.0}% vs the {} days before", self.bars.len())
    }
}

/// Where the lines of the chart go: their distance and the topmost, in seconds.
pub fn scale(most: u64) -> (u64, u64) {
    const STEPS: [u64; 7] = [600, 1800, 3600, 7200, 10800, 14400, 21600];
    let step = STEPS.into_iter().find(|s| most <= s * 4).unwrap_or(21600);
    (step, step * most.div_ceil(step).max(2))
}

/// "1h 5m", "5m 3s", "3s"
pub fn duration(secs: u64) -> String {
    match (secs / 3600, secs / 60 % 60, secs % 60) {
        (0, 0, s) => format!("{s}s"),
        (0, m, s) => format!("{m}m {s}s"),
        (h, m, _) => format!("{h}h {m}m"),
    }
}

/// Number of a date (Howard Hinnant's `days_from_civil`).
pub fn day_no(year: i64, month: i64, day: i64) -> DayNo {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

/// Year, month, day.
pub fn date(day: DayNo) -> (i64, i64, i64) {
    let z = day + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, doy - (153 * mp + 2) / 5 + 1)
}

pub fn weekday(day: DayNo) -> &'static str {
    ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"][day.rem_euclid(7) as usize]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!((day_no(1970, 1, 1), date(0)), (0, (1970, 1, 1)));
        let d = day_no(2026, 12, 12);
        assert_eq!((date(d), weekday(d)), ((2026, 12, 12), "Sat"));
        assert_eq!(date(day_no(2028, 2, 28) + 1), (2028, 2, 29));
    }

    #[test]
    fn a_week_in_numbers() {
        let today = day_no(2026, 12, 12);
        let mut s = Stats::default();
        let at = |day, minute| Moment { day, minute };
        s.add(at(today - 13, 5), 100, "Discord", false, false);
        s.add(at(today - 1, 600), 50, "Cuphead", true, true);
        s.add(at(today, 60), 70, &app_name("chrome.exe"), false, false);
        s.add(at(today, 61), 30, &app_name("explorer.exe"), false, false);
        let w = s.summary(today, 7);
        assert_eq!((w.pc, w.recording, w.before, w.bars.len()), (150, 50, 100, 7));
        assert_eq!((w.bars[6].label.as_str(), w.bars[5].label.as_str(), w.bars[5].pc), ("Today", "Fri", 50));
        assert_eq!(w.games, [("Cuphead".to_string(), 50)]);
        assert_eq!(w.apps, [("Google Chrome".to_string(), 70)]);
        assert_eq!(w.system, [("File Explorer".to_string(), 30)]);
        assert_eq!(w.change(), "+50% vs the 7 days before");
        assert_eq!(s.summary(today, 30).change(), "");
        s.add(at(today + 500, 0), 1, "x", false, false);
        assert_eq!(s.days.len(), 1);
    }

    #[test]
    fn a_day_tells_its_story() {
        let day = day_no(2026, 12, 13);
        assert_eq!((weekday(day), sunday(day), sunday(day + 6), sunday(day - 1)), ("Sun", day, day, day - 7));
        let mut s = Stats::default();
        let mut see = |minutes: std::ops::Range<u16>, name: &str, game| {
            minutes.for_each(|minute| s.add(Moment { day, minute }, 60, name, game, false));
        };
        see(600..660, "Cuphead", true);
        see(660..661, "Discord", false); // a glance
        see(661..700, "Cuphead", true);
        see(700..720, "Discord", false);
        see(800..830, "Cuphead", true); // after a break
        let d = &s.days[&day];
        let story: Vec<_> = d.story.iter().map(|x| (x.from, x.to, x.name.as_str())).collect();
        assert_eq!(story, [(600, 699, "Cuphead"), (700, 719, "Discord"), (800, 829, "Cuphead")]);
        assert_eq!((d.longest, d.breaks, d.awake()), (119, 1, Some((10, 13))));
        assert_eq!(d.hours[11], [39 * 60, 21 * 60]);
        assert_eq!((s.sitting(Moment { day, minute: 831 }), s.sitting(Moment { day, minute: 850 })), (29, 0));
        assert_eq!(s.history("Cuphead", day, 2), [(day - 1, 0), (day, 129 * 60)]);
        let r = s.report(day).unwrap();
        assert_eq!((r.title.0, r.best.0, r.peak, r.used, r.top[0].0.as_str()), ("The Player", day, Some(11), 1, "Cuphead"));
        assert_eq!(s.report(day - 7), None);
    }

    #[test]
    fn texts_and_scale() {
        assert_eq!([3, 303, 3900].map(duration), ["3s", "5m 3s", "1h 5m"]);
        assert_eq!((scale(0), scale(2400), scale(2401), scale(9 * 3600)), ((600, 1200), (600, 2400), (1800, 3600), (10800, 32400)));
        assert_eq!(app_name("some_tool.exe"), "Some Tool");
    }
}
