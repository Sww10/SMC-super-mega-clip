//! Small words for lengths of time and parts of the day, the comparison with what is usual, and the card of a week.

use smc_core::stats::{date, day_no, duration, sunday, weekday, DayNo, Report, Stats, Summary};

use crate::gallery::MONTHS;
use crate::usage::View;
use crate::{model, App, Figure, UseBar, WeekReport};

pub(crate) fn weekday_name(d: DayNo) -> &'static str {
    match weekday(d) {
        "Sun" => "Sunday",
        "Mon" => "Monday",
        "Tue" => "Tuesday",
        "Wed" => "Wednesday",
        "Thu" => "Thursday",
        "Fri" => "Friday",
        _ => "Saturday",
    }
}

/// "13 Dec"
pub(crate) fn short(d: DayNo) -> String {
    let (_, m, day) = date(d);
    format!("{day} {}", &MONTHS[m as usize - 1][..3])
}

/// "9:05 PM"
pub(crate) fn clock(minute: u16) -> String {
    let h = minute / 60;
    format!("{}:{:02} {}", (h + 11) % 12 + 1, minute % 60, if h < 12 { "AM" } else { "PM" })
}

/// "9 PM"
pub(crate) fn hour(h: usize) -> String {
    format!("{} {}", (h + 11) % 12 + 1, if h % 24 < 12 { "AM" } else { "PM" })
}

/// For small places: "45m", "10h 57m", nothing for nothing.
pub(crate) fn brief(secs: u64) -> String {
    match secs {
        0 => String::new(),
        1..60 => "<1m".into(),
        60..3600 => format!("{}m", secs / 60),
        _ => duration(secs),
    }
}

pub(crate) fn figure(icon: &str, title: &str, value: String) -> Figure {
    Figure { icon: icon.into(), title: title.into(), value: value.into() }
}

/// First and last day of the month this day is in.
pub(crate) fn month_of(d: DayNo) -> (DayNo, DayNo) {
    let (y, m, _) = date(d);
    let next = if m == 12 { day_no(y + 1, 1, 1) } else { day_no(y, m + 1, 1) };
    (day_no(y, m, 1), next - 1)
}

/// How much more or less than usual. Nothing if there is nothing to compare with.
fn versus(now: u64, usual: u64, what: &str) -> (String, bool) {
    let (more, by) = (now >= usual, now.abs_diff(usual));
    match usual {
        0 => (String::new(), true),
        _ if by < 300 => (format!("about {what}"), more),
        _ => (format!("{} {} than {what}", brief(by), if more { "more" } else { "less" }), more),
    }
}

/// Against a usual day, or the same part of the time before.
pub(crate) fn compare(stats: &Stats, view: View, from: DayNo, to: DayNo, now: DayNo, pc: u64) -> (String, bool) {
    let on = |d: DayNo| stats.days.get(&d).map_or(0, |d| d.pc);
    match view {
        View::Day => {
            let usual = |days: &mut dyn Iterator<Item = DayNo>| {
                let all: Vec<u64> = days.map(on).filter(|s| *s > 0).collect();
                (all.len() >= 2).then(|| all.iter().sum::<u64>() / all.len() as u64)
            };
            if let Some(u) = usual(&mut (1..=8).map(|w| from - 7 * w)) {
                return versus(pc, u, &format!("a usual {}", weekday_name(from)));
            }
            usual(&mut (1..=14).map(|d| from - d)).map_or((String::new(), true), |u| versus(pc, u, "your usual day"))
        }
        // Half a week is not less than a whole one.
        View::Week => {
            let last = to.min(now);
            let before = (from..=last).map(|d| on(d - 7)).sum();
            versus(pc, before, if last < to { "last week until now" } else { "the week before" })
        }
        View::Month => {
            let (first, prev_last) = month_of(from - 1);
            let span = (to.min(now) - from).max(0);
            let prev_end = (first + span).min(prev_last);
            let before = (first..=prev_end).map(on).sum();
            versus(pc, before, if to > now { "last month until now" } else { "the month before" })
        }
    }
}

/// The small boxes below the big number.
pub(crate) fn facts(stats: &Stats, view: View, from: DayNo, to: DayNo, s: &Summary, made: usize) -> Vec<Figure> {
    let clips = figure("\u{E714}", "New clips", made.to_string());
    if view == View::Day {
        let d = stats.days.get(&from).cloned().unwrap_or_default();
        let known = d.awake().is_some();
        let or = |t: String| if known { t } else { "–".into() };
        let seen = d.story.first().zip(d.story.last());
        return vec![
            figure("\u{E823}", "Started", seen.map_or("–".into(), |s| clock(s.0.from))),
            figure("\u{E708}", "Last seen", seen.map_or("–".into(), |s| clock(s.1.to))),
            figure("\u{E916}", "Without a break", or(brief(d.longest.max(1) * 60))),
            figure("\u{EC32}", "Breaks", or(d.breaks.to_string())),
            clips,
        ];
    }
    let used = s.bars.iter().filter(|b| b.pc > 0).count() as u64;
    let best = s.bars.iter().max_by_key(|b| b.pc).filter(|b| b.pc > 0);
    let name = |d: DayNo| if to - from < 7 { weekday(d).to_string() } else { short(d) };
    vec![
        figure("\u{E787}", "On a usual day", brief(s.pc.checked_div(used).unwrap_or(0))),
        figure("\u{E735}", "Longest day", best.map_or("–".into(), |b| format!("{} · {}", name(b.day), brief(b.pc)))),
        figure("\u{E7C8}", "Recorded", if s.recording < 60 { "–".into() } else { brief(s.recording) }),
        clips,
    ]
}

/// The days of a week or of the report as bars; `top` is the whole height.
pub(crate) fn bars(of: &Summary, top: u64, now: DayNo, chosen: Option<DayNo>) -> Vec<UseBar> {
    let part = |secs: u64| secs as f32 / top.max(1) as f32;
    let one = |b: &smc_core::stats::Bar| UseBar {
        day: b.day as i32,
        label: if b.day == now { "Today".into() } else { weekday(b.day).into() },
        value: brief(b.pc).into(),
        games: part(b.games.min(b.pc)),
        apps: part(b.pc.saturating_sub(b.games)),
        chosen: chosen == Some(b.day),
        today: b.day == now,
    };
    of.bars.iter().map(one).collect()
}

impl App {
    pub(crate) fn report_card(&self, r: &Report, week: DayNo, made: usize) -> WeekReport {
        let (text, _) = versus(r.week.pc, r.week.before, "the week before");
        let most = r.top.first().map_or(1, |t| t.1);
        let top = r.week.bars.iter().map(|b| b.pc).max().unwrap_or(1);
        let mut facts = vec![
            figure("\u{E735}", "Longest day", format!("{} · {}", weekday(r.best.0), brief(r.best.1))),
            figure("\u{E7FC}", "In games", if r.games == 0 { "None".into() } else { brief(r.games) }),
            figure("\u{E714}", "New clips", made.to_string()),
        ];
        facts.push(match r.peak {
            Some(h) => figure("\u{E823}", "Busiest hour", hour(h)),
            None => figure("\u{E787}", "Days used", format!("{} of 7", r.used)),
        });
        WeekReport {
            title: r.title.0.into(),
            about: r.title.1.into(),
            days: format!("{} – {}", short(week), short(week + 6)).to_uppercase().into(),
            total: format!("{} at your PC", duration(r.week.pc)).into(),
            change: if text.is_empty() { "The first week that was counted".into() } else { text.into() },
            facts: model(facts),
            top: model(r.top.iter().take(3).map(|(n, secs, game)| self.use_row(n, *secs, most, *game))),
            bars: model(bars(&r.week, top, sunday(week) - 1, None)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smc_core::stats::Moment;

    #[test]
    fn says_it_shortly() {
        assert_eq!([0, 30, 2700, 39_420].map(brief), ["", "<1m", "45m", "10h 57m"]);
        assert_eq!([0, 12, 23, 24].map(hour), ["12 AM", "12 PM", "11 PM", "12 AM"]);
        assert_eq!((clock(545), clock(0)), ("9:05 AM".into(), "12:00 AM".into()));
        assert_eq!(versus(7200, 3600, "x"), ("1h 0m more than x".into(), true));
        assert_eq!(versus(60, 0, "x").0, "");
        assert_eq!(month_of(day_no(2026, 12, 14)), (day_no(2026, 12, 1), day_no(2026, 12, 31)));
    }

    #[test]
    fn half_a_week_is_compared_with_half_a_week() {
        let (mut s, from) = (Stats::default(), sunday(day_no(2026, 12, 14)));
        for d in -7..2 {
            s.add(Moment { day: from + d, minute: 600 }, 3600, "VS Code", false, false);
        }
        assert_eq!(compare(&s, View::Week, from, from + 6, from + 1, 7200).0, "about last week until now");
        assert_eq!(compare(&s, View::Day, from, from, from + 1, 7200).0, "1h 0m more than your usual day");
    }

    #[test]
    fn thirty_one_day_month_does_not_spill_into_itself() {
        let mut s = Stats::default();
        // February 2026 has 28 days; March 2026 has 31 days.
        let feb1 = day_no(2026, 2, 1);
        let mar1 = day_no(2026, 3, 1);
        let mar31 = day_no(2026, 3, 31);
        // 1h on Feb 1 only, and 10h on Mar 1..=3.
        s.add(Moment { day: feb1, minute: 600 }, 3600, "VS Code", false, false);
        for d in 0..3 {
            s.add(Moment { day: mar1 + d, minute: 600 }, 36_000, "VS Code", false, false);
        }
        // Comparing completed March (108,000s) against February (3,600s) must NOT add Mar 1..=3 into February.
        let (text, more) = compare(&s, View::Month, mar1, mar31, mar31, 108_000);
        assert!(more && text == "29h 0m more than the month before", "{text}");
    }
}
