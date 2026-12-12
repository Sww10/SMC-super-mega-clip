//! How long the PC, games and programs were used, per day, and what the Statistics page says about it.

use std::collections::BTreeMap;

/// Days are numbered from 1970-01-01, on the user's calendar.
pub type DayNo = i64;

/// Older days are forgotten.
const KEEP_DAYS: i64 = 400;
/// Programs that belong to Windows, or are us.
pub const SYSTEM: [&str; 8] = [
    "Desktop", "File Explorer", "Lock screen", "SMC", "Start menu", "Windows Search", "Windows Shell", "Windows app",
];

const NAMES: &[(&str, &str)] = &[
    ("discord", "Discord"), ("discordptb", "Discord"), ("discordcanary", "Discord"), ("chrome", "Google Chrome"),
    ("msedge", "Microsoft Edge"), ("firefox", "Firefox"), ("brave", "Brave"), ("opera", "Opera"),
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
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub days: BTreeMap<DayNo, Day>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bar {
    pub day: DayNo,
    pub label: String,
    pub pc: u64,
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
    pub fn add(&mut self, today: DayNo, secs: u64, name: &str, is_game: bool, recording: bool) {
        self.days.retain(|d, _| *d > today - KEEP_DAYS);
        let day = self.days.entry(today).or_default();
        day.pc += secs;
        day.recording += if recording { secs } else { 0 };
        *if is_game { &mut day.games } else { &mut day.apps }.entry(name.to_string()).or_default() += secs;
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
            s.bars.push(Bar { day, label, pc: d.pc });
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

fn weekday(day: DayNo) -> &'static str {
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
        s.add(today - 13, 100, "Discord", false, false);
        s.add(today - 1, 50, "Cuphead", true, true);
        s.add(today, 70, &app_name("chrome.exe"), false, false);
        s.add(today, 30, &app_name("explorer.exe"), false, false);
        let w = s.summary(today, 7);
        assert_eq!((w.pc, w.recording, w.before, w.bars.len()), (150, 50, 100, 7));
        assert_eq!((w.bars[6].label.as_str(), w.bars[5].label.as_str(), w.bars[5].pc), ("Today", "Fri", 50));
        assert_eq!(w.games, [("Cuphead".to_string(), 50)]);
        assert_eq!(w.apps, [("Google Chrome".to_string(), 70)]);
        assert_eq!(w.system, [("File Explorer".to_string(), 30)]);
        assert_eq!(w.change(), "+50% vs the 7 days before");
        assert_eq!(s.summary(today, 30).change(), "");
        s.add(today + 500, 1, "x", false, false);
        assert_eq!(s.days.len(), 1);
    }

    #[test]
    fn texts_and_scale() {
        assert_eq!([3, 303, 3900].map(duration), ["3s", "5m 3s", "1h 5m"]);
        assert_eq!((scale(0), scale(2400), scale(2401), scale(9 * 3600)), ((600, 1200), (600, 2400), (1800, 3600), (10800, 32400)));
        assert_eq!(app_name("some_tool.exe"), "Some Tool");
    }
}
