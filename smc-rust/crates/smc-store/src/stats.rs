//! The statistics file: one record per day, under its date. Same field names as the Python app.

use std::collections::BTreeMap;
use std::path::Path;

use smc_core::stats::{date, day_no, Day, Stats};
use smc_json::{parse, to_string_pretty, Value};

fn map(v: Option<&Value>) -> BTreeMap<String, u64> {
    let all = v.and_then(Value::as_obj).unwrap_or_default().iter();
    all.filter_map(|(k, n)| Some((k.clone(), n.as_i64()?.max(0) as u64))).collect()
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
        };
        Some((day_no(y, m, d), day))
    });
    Stats { days: days.collect() }
}

pub fn save(path: &Path, stats: &Stats) -> std::io::Result<()> {
    let int = |n: u64| Value::Int(n as i64);
    let map = |m: &BTreeMap<String, u64>| Value::Obj(m.iter().map(|(k, n)| (k.clone(), int(*n))).collect());
    let days = stats.days.iter().map(|(no, d)| {
        let (y, m, day) = date(*no);
        let v = Value::Obj(vec![
            ("total_pc_seconds".into(), int(d.pc)),
            ("recording_seconds".into(), int(d.recording)),
            ("games".into(), map(&d.games)),
            ("apps".into(), map(&d.apps)),
        ]);
        (format!("{y:04}-{m:02}-{day:02}"), v)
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
        s.add(20_000, 5, "Cuphead", true, true);
        s.add(20_001, 5, "Discord", false, false);
        save(&file, &s).unwrap();
        assert_eq!(load(&file), s);
        std::fs::write(&file, "{broken").unwrap();
        assert_eq!(load(&file), Stats::default());
        std::fs::remove_file(&file).unwrap();
    }
}
