//! What the developer answers to a report. The answers lie on the server of SMC, each under the number of its report,
//! which nobody can guess. Without a server they stand in a text file of the project (`replies.txt`), in the same way.
//! SMC looks there only while it waits for an answer.

use std::cell::RefCell;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::time::{Duration, UNIX_EPOCH};

use slint::{ComponentHandle, TimerMode};
use smc_json::{parse, to_string_pretty, Value};
use smc_share::links::now;
use smc_win::http;

use crate::gallery::when;
use crate::{cloud, model, on_ui, with_app, App, Feedback, Kind, Letter};

const FILE: &str = "reports.json";
const ANSWERS: &str = "https://raw.githubusercontent.com/Sww10/SMC-super-mega-clip/main/replies.txt";
/// Where the developer writes one; goes along with every report.
pub(crate) const WRITE: &str = "https://github.com/Sww10/SMC-super-mega-clip/edit/main/replies.txt";
const FIRST_LOOK: Duration = Duration::from_secs(25);
const NEXT_LOOK: Duration = Duration::from_secs(2 * 3600);
/// Nobody answers after so long.
const WAIT: u64 = 60 * 24 * 3600;
const KEEP: usize = 20;
/// Without those that look alike.
const LETTERS: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

#[derive(Clone, Debug, Default, PartialEq)]
struct Sent {
    id: String,
    text: String,
    at: u64,
    answer: String,
    seen: bool,
}

#[derive(Default)]
pub(crate) struct Answers {
    all: RefCell<Vec<Sent>>,
    timer: slint::Timer,
}

/// A number that nobody can guess: "K7QM-2XWD".
pub(crate) fn new_id() -> String {
    let mut h = RandomState::new().build_hasher();
    h.write_u64(now());
    let n = h.finish();
    let c = |i: u32| LETTERS[(n >> (i * 5)) as usize % 32] as char;
    (0..4).map(c).chain(['-']).chain((4..8).map(c)).collect()
}

/// Letters only, as people may write it in another way.
fn plain(id: &str) -> String {
    id.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_uppercase()
}

/// The number on a line that begins an answer: "#K7QM-2XWD", and nothing else on that line.
fn heading(line: &str) -> Option<String> {
    let id = plain(line.trim().trim_start_matches('\u{feff}').strip_prefix('#')?);
    (id.len() == 8 && !line.trim().contains("  ")).then_some(id)
}

/// The answer to this report. If there are several, they follow each other.
fn find(file: &str, id: &str) -> String {
    let (mut mine, mut out) = (false, String::new());
    for line in file.lines() {
        match heading(line) {
            Some(of) => {
                mine = of == plain(id);
                if mine && !out.trim().is_empty() {
                    out.push('\n');
                }
            }
            None if mine => {
                out.push_str(line.trim_end());
                out.push('\n');
            }
            None => {}
        }
    }
    out.trim().to_string()
}

fn read(text: &str) -> Vec<Sent> {
    let Ok(Value::Arr(all)) = parse(text) else { return vec![] };
    let one = |v: &Value| {
        let text = |k| v.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
        let at = v.get("at").and_then(Value::as_i64).unwrap_or(0).max(0) as u64;
        Sent { id: text("id"), text: text("text"), at, answer: text("answer"), seen: v.get("seen") == Some(&Value::Bool(true)) }
    };
    all.iter().map(one).filter(|s| !s.id.is_empty()).collect()
}

fn write(all: &[Sent]) -> String {
    let one = |s: &Sent| {
        Value::Obj(vec![
            ("id".into(), s.id.as_str().into()),
            ("text".into(), s.text.as_str().into()),
            ("at".into(), (s.at as i64).into()),
            ("answer".into(), s.answer.as_str().into()),
            ("seen".into(), Value::Bool(s.seen)),
        ])
    };
    to_string_pretty(&Value::Arr(all.iter().map(one).collect()))
}

/// The file with the answers, or one on this PC for trying things out.
fn fetch() -> Option<String> {
    if let Ok(file) = std::env::var("SMC_ANSWERS") {
        return std::fs::read_to_string(file).ok();
    }
    let a = http::send("GET", ANSWERS, &[], http::Body::default(), |_, _| true).ok()?;
    (a.status == 200).then_some(a.text)
}

/// The answers on the server, written down the way they stand in the file.
fn ask(ids: &[String]) -> Option<String> {
    let v = cloud::call(&format!("/v1/answers?ids={}", ids.join(",")), None).ok()?;
    let all = v.get("answers")?.as_obj()?;
    Some(all.iter().map(|(id, a)| format!("#{id}\n{}\n", a.as_str().unwrap_or_default())).collect())
}

impl App {
    pub(crate) fn start_answers(&self) {
        self.answers.all.replace(std::fs::read_to_string(self.data.join(FILE)).map(|t| read(&t)).unwrap_or_default());
        self.show_answers();
        self.answers.timer.start(TimerMode::SingleShot, FIRST_LOOK, || {
            with_app(|a| {
                a.look_for_answers();
                a.answers.timer.start(TimerMode::Repeated, NEXT_LOOK, || with_app(App::look_for_answers));
            })
        });
    }

    fn save_answers(&self) {
        // If it can not be written, only the answers are missed; the report itself was sent.
        let _ = std::fs::write(self.data.join(FILE), write(&self.answers.all.borrow()));
    }

    /// A report went out: from now on there may be an answer.
    pub(crate) fn wait_for_answer(&self, id: &str, text: &str) {
        {
            let all = &mut *self.answers.all.borrow_mut();
            all.insert(0, Sent { id: id.into(), text: text.into(), at: now(), ..Default::default() });
            all.truncate(KEEP);
        }
        self.save_answers();
        self.show_answers();
    }

    pub(crate) fn look_for_answers(&self) {
        // An answer may grow later, so those with one are looked at too.
        if !self.answers.all.borrow().iter().any(|s| now().saturating_sub(s.at) < WAIT) {
            return;
        }
        let ids: Vec<String> = self.answers.all.borrow().iter().map(|s| s.id.clone()).collect();
        std::thread::spawn(move || {
            if let Some(file) = if cloud::there() { ask(&ids) } else { fetch() } {
                on_ui(move |a| a.answers_came(&file));
            }
        });
    }

    fn answers_came(&self, file: &str) {
        let mut new = 0;
        for s in self.answers.all.borrow_mut().iter_mut() {
            let answer = find(file, &s.id);
            if !answer.is_empty() && answer != s.answer {
                s.answer = answer;
                s.seen = false;
                new += 1;
            }
        }
        if new > 0 {
            self.save_answers();
            self.show_answers();
            self.tell(Kind::Info, "The developer answered you", "Open SMC to read it");
        }
    }

    pub(crate) fn show_answers(&self) {
        let (ui, all) = (self.ui.global::<Feedback>(), self.answers.all.borrow());
        ui.set_unread(all.iter().filter(|s| !s.answer.is_empty() && !s.seen).count() as i32);
        ui.set_letters(model(all.iter().map(|s| Letter {
            id: s.id.as_str().into(),
            text: s.text.as_str().into(),
            when: when(UNIX_EPOCH + Duration::from_secs(s.at)).into(),
            answer: s.answer.as_str().into(),
            fresh: !s.answer.is_empty() && !s.seen,
        })));
    }

    /// The page with the answers was open; the marks for new ones stay until it is left.
    pub(crate) fn answers_read(&self) {
        let new = self.answers.all.borrow_mut().iter_mut().filter(|s| !s.answer.is_empty() && !s.seen).map(|s| s.seen = true).count();
        if new > 0 {
            self.save_answers();
        }
        self.ui.global::<Feedback>().set_unread(0);
    }

    pub(crate) fn forget_letter(&self, id: &str) {
        self.answers.all.borrow_mut().retain(|s| s.id != id);
        self.save_answers();
        self.show_answers();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_hard_to_guess() {
        let (a, b) = (new_id(), new_id());
        assert!(a.len() == 9 && a != b && heading(&format!("#{a}")) == Some(plain(&a)), "{a} {b}");
    }

    #[test]
    fn finds_its_own_answer_only() {
        let file = "How to: write below the number.\r\n\r\n#K7QM-2XWD\r\nأهلاً، الفكرة حلوة\r\n\r\nوبتنضاف قريب\r\n\r\n# abcd efgh\nOther\n#1 is not a number of a report\n\n#K7QM2XWD\nDone in 3.2!\n";
        assert_eq!(find(file, "K7QM-2XWD"), "أهلاً، الفكرة حلوة\n\nوبتنضاف قريب\n\n\nDone in 3.2!");
        assert_eq!(find(file, "ABCD-EFGH"), "Other\n#1 is not a number of a report");
        assert_eq!(find(file, "ZZZZ-ZZZZ"), "");
    }

    #[test]
    fn the_file_keeps_everything() {
        let s = Sent { id: "K7QM-2XWD".into(), text: "السلام \"x\"".into(), at: 1_797_000_000, answer: "a\nb".into(), seen: true };
        assert_eq!(read(&write(std::slice::from_ref(&s))), [s]);
        assert_eq!(read("broken"), []);
    }
}
