//! What was sent so far, so that a link can be copied again or taken back.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use smc_json::{parse, to_string_pretty, Value};

use crate::Service;

const KEEP: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sent {
    pub service: Service,
    pub name: String,
    /// Empty for a post in a Discord channel.
    pub link: String,
    /// What `remove` needs; empty if the service can not delete it.
    pub remove: String,
    /// Seconds since 1970.
    pub when: u64,
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

/// Newest first. A missing or damaged file is an empty list.
pub fn load(file: &Path) -> Vec<Sent> {
    let root = std::fs::read_to_string(file).ok().and_then(|t| parse(&t).ok());
    let list = root.as_ref().and_then(Value::as_arr).unwrap_or_default();
    list.iter()
        .filter_map(|v| {
            let text = |k| v.get(k).and_then(Value::as_str).map(str::to_string);
            Some(Sent {
                service: Service::from_id(&text("service")?)?,
                name: text("name")?,
                link: text("link").filter(|l| l.is_empty() || l.starts_with("https://"))?,
                remove: text("remove")?,
                when: v.get("when").and_then(Value::as_i64)?.max(0) as u64,
            })
        })
        .collect()
}

pub fn save(file: &Path, list: &mut Vec<Sent>) -> std::io::Result<()> {
    list.truncate(KEEP);
    let one = |s: &Sent| {
        Value::Obj(vec![
            ("service".into(), s.service.id().into()),
            ("name".into(), s.name.as_str().into()),
            ("link".into(), s.link.as_str().into()),
            ("remove".into(), s.remove.as_str().into()),
            ("when".into(), Value::Int(s.when as i64)),
        ])
    };
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = file.with_extension("tmp");
    std::fs::write(&tmp, to_string_pretty(&Value::Arr(list.iter().map(one).collect())))?;
    std::fs::rename(tmp, file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_a_round_trip() {
        let file = std::env::temp_dir().join(format!("smc-links-{}.json", std::process::id()));
        let mut list = vec![Sent {
            service: Service::GoFile,
            name: "لعبة.mp4".into(),
            link: "https://gofile.io/d/x".into(),
            remove: "a b".into(),
            when: 5,
        }];
        save(&file, &mut list).unwrap();
        assert_eq!(load(&file), list);
        std::fs::write(&file, "[{\"service\":\"gofile\"}, 3").unwrap();
        assert_eq!(load(&file), []);
        std::fs::remove_file(&file).unwrap();
    }
}
