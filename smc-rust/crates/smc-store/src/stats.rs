//! The statistics file: one record per day, under its date. Same field names as the Python app.

use std::collections::BTreeMap;
use std::path::Path;

use smc_core::stats::{date, day_no, Day, Span, Stats};
use smc_json::{parse, to_string_pretty, Value};

fn map(v: Option<&Value>) -> BTreeMap<String, u64> {
    let all = v.and_then(Value::as_obj).unwrap_or_default().iter();
    all.filter_map(|(k, n)| Some((k.clone(), n.as_i64()?.max(0) as u64))).collect()
}

/// "12 30,0 5" and so on for 24 hours.
fn hours(v: &Value) -> [[u64; 2]; 24] {
    let mut all = [[0; 2]; 24];
    let text = v.get("hours").and_then(Value::as_str).unwrap_or_default();
    for (to, one) in all.iter_mut().zip(text.split(',')) {
        for (to, n) in to.iter_mut().zip(one.split(' ')) {
            *to = n.parse().unwrap_or(0);
        }
    }
    all
}

/// "600-699 g Cuphead"
fn span(line: &str) -> Option<Span> {
    let mut p = line.splitn(3, ' ');
    let (from, to) = p.next()?.split_once('-')?;
    let (from, to) = (from.parse().ok()?, to.parse().ok()?);
    Some(Span { from, to, game: p.next()? == "g", name: p.next()?.into() }).filter(|s| s.from <= s.to && s.to < 1440)
}

/// A missing or damaged file is an empty history.
pub fn load(path: &Path) -> Stats {
    let root = std::fs::read_to_string(path).ok().and_then(|t| parse(&t).ok());
    let days = root.as_ref().and_then(Value::as_obj).unwrap_or_default().iter().filter_map(|(key, v)| {
        let mut p = key.splitn(3, '-').map(str::parse::<i64>);
        let (y, m, d) = (p.next()?.ok()?, p.next()?.ok()?, p.next()?.ok()?);
        let n = |k| v.get(k).and_then(Value::as_i64).unwrap_or(0).max(0) as u64;
        let day = Day {
            pc: n("total_pc_seconds"),
            recording: n("recording_seconds"),
            games: map(v.get("games")),
            apps: map(v.get("apps")),
            hours: hours(v),
            story: v.get("story").and_then(Value::as_arr).unwrap_or_default().iter().filter_map(|s| span(s.as_str()?)).collect(),
            longest: n("longest_minutes"),
            breaks: n("breaks"),
        };
        Some((day_no(y, m, d), day))
    });
    Stats { days: days.collect(), run: None }
}

pub fn save(path: &Path, stats: &Stats) -> std::io::Result<()> {
    let int = |n: u64| Value::Int(n as i64);
    let map = |m: &BTreeMap<String, u64>| Value::Obj(m.iter().map(|(k, n)| (k.clone(), int(*n))).collect());
    let days = stats.days.iter().map(|(no, d)| {
        let (y, m, day) = date(*no);
        let mut v = vec![
            ("total_pc_seconds".into(), int(d.pc)),
            ("recording_seconds".into(), int(d.recording)),
            ("games".into(), map(&d.games)),
            ("apps".into(), map(&d.apps)),
        ];
        if d.awake().is_some() {
            let hours: Vec<String> = d.hours.iter().map(|[g, a]| format!("{g} {a}")).collect();
            let story = d.story.iter().map(|s| format!("{}-{} {} {}", s.from, s.to, if s.game { "g" } else { "a" }, s.name).as_str().into());
            v.push(("hours".into(), hours.join(",").as_str().into()));
            v.push(("story".into(), Value::Arr(story.collect())));
            v.push(("longest_minutes".into(), int(d.longest)));
            v.push(("breaks".into(), int(d.breaks)));
        }
        (format!("{y:04}-{m:02}-{day:02}"), Value::Obj(v))
    });
    crate::write_whole(path, &to_string_pretty(&Value::Obj(days.collect())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_a_round_trip_and_damage() {
        let file = std::env::temp_dir().join(format!("smc-stats-{}.json", std::process::id()));
        let mut s = Stats::default();
        let at = |day, minute| smc_core::stats::Moment { day, minute };
        s.add(at(20_000, 700), 5, "Cuphead 2 - The end", true, true);
        s.add(at(20_001, 5), 5, "Discord", false, false);
        save(&file, &s).unwrap();
        s.run = None;
        assert_eq!(load(&file), s);
        std::fs::write(&file, "{broken").unwrap();
        assert_eq!(load(&file), Stats::default());
        std::fs::remove_file(&file).unwrap();
    }
}
