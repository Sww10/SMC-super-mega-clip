//! What users tell the developer: a small question after the first day, and the page for problems
//! and ideas. Nothing is sent without a click, and the page shows everything that goes with it.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

use slint::ComponentHandle;
use smc_json::{to_string_pretty, Value};
use smc_share::links::now;
use smc_win::{files, monitor, pc, screen};

use crate::{on_ui, with_app, App, Feedback, Kind};

const SUPPORT: &str = "https://creators.sa/engosama";
const NEW_ISSUE: &str = "https://github.com/Sww10/SMC-super-mega-clip/issues/new";
/// The page of the window.
pub(crate) const PAGE: i32 = 5;
/// The question comes after a day, so there is something to judge.
const A_DAY: u64 = 24 * 3600;
const BETWEEN: Duration = Duration::from_secs(30);
const MOST_TEXT: usize = 1800;
const MOST_CRASH: usize = 900;
const PROBLEMS: usize = 5;
const KINDS: [(&str, i64); 3] = [("🔴 Problem", 0xEF4444), ("💡 Idea", 0xFBBF24), ("💬 Message", 0x38BDF8)];
const RATINGS: [(&str, i64); 3] = [("👎 Bad", 0xEF4444), ("😐 It is OK", 0xFBBF24), ("👍 Good", 0x22C55E)];

#[derive(Default)]
pub(crate) struct Talk {
    /// The last problems SMC told the user about, for the report.
    problems: RefCell<VecDeque<String>>,
    sent: Cell<Option<Instant>>,
}

struct Report {
    id: String,
    kind: usize,
    text: String,
    contact: String,
    details: Vec<(&'static str, String)>,
}

/// The address reports go to (a Discord webhook), put in by packaging/release.py. It is not in the
/// source, and scrambled so that programs looking for such addresses do not find it.
fn address() -> Option<String> {
    let text = option_env!("SMC_REPORTS")?;
    let bytes: Option<Vec<u8>> = (0..text.len() / 2).map(|i| u8::from_str_radix(text.get(i * 2..i * 2 + 2)?, 16).ok()).collect();
    let plain = bytes?.iter().zip(b"super mega clip".iter().cycle()).map(|(a, b)| a ^ b).collect();
    String::from_utf8(plain).ok().filter(|a| smc_share::is_webhook(a))
}

fn cut(text: &str, most: usize) -> String {
    if text.chars().count() <= most { text.into() } else { text.chars().take(most).chain(['…']).collect() }
}

/// The name of the Windows user is in many paths.
fn without_name(text: &str) -> String {
    match std::env::var("USERPROFILE") {
        Ok(home) if home.len() > 3 => text.replace(&home, "~"),
        _ => text.into(),
    }
}

/// One message for a Discord channel: a coloured card that is easy to read.
fn card(title: &str, color: i64, text: &str, fields: &[(&str, String)], foot: &str) -> String {
    let field = |(name, value): &(&str, String)| {
        let long = value.chars().count() > 40;
        Value::Obj(vec![
            ("name".into(), (*name).into()),
            ("value".into(), cut(value, 1000).into()),
            ("inline".into(), (!long).into()),
        ])
    };
    let embed = vec![
        ("title".into(), title.into()),
        ("color".into(), color.into()),
        ("description".into(), text.into()),
        ("fields".into(), Value::Arr(fields.iter().filter(|f| !f.1.is_empty()).map(field).collect())),
        ("footer".into(), Value::Obj(vec![("text".into(), foot.into())])),
    ];
    to_string_pretty(&Value::Obj(vec![
        ("username".into(), "SMC".into()),
        // Nobody can call everyone in the channel with a report.
        ("allowed_mentions".into(), Value::Obj(vec![("parse".into(), Value::Arr(vec![]))])),
        ("embeds".into(), Value::Arr(vec![Value::Obj(embed)])),
    ]))
}

impl Report {
    fn for_discord(&self) -> String {
        let (title, color) = KINDS[self.kind];
        let mut fields = self.details.clone();
        fields.insert(0, ("Answer to", self.contact.clone()));
        card(&format!("{title} #{}", self.id), color, &self.text, &fields, &format!("SMC {}", crate::update::VERSION))
    }

    fn for_github(&self) -> String {
        let lines: Vec<String> = self.details.iter().map(|(n, v)| format!("{n}: {v}")).collect();
        let body = format!("{}\n\n---\n```\n{}\n```", self.text, cut(&lines.join("\n"), 1500));
        let first = cut(self.text.lines().next().unwrap_or_default(), 60);
        format!("{NEW_ISSUE}?title={}&body={}", smc_share::percent(&first), smc_share::percent(&body))
    }
}

impl App {
    /// Remember a problem the user was told about.
    pub(crate) fn note_problem(&self, title: &str, text: &str) {
        let l = screen::local(SystemTime::now());
        let mut all = self.talk.problems.borrow_mut();
        if all.len() >= PROBLEMS {
            all.pop_front();
        }
        all.push_back(without_name(&format!("{:02}:{:02} {title}: {text}", l.hour, l.minute)));
    }

    fn details(&self) -> Vec<(&'static str, String)> {
        let c = self.settings.borrow().core_config();
        let q = c.picture();
        let screens: Vec<String> = monitor::all().iter().map(|m| format!("{}×{}", m.width, m.height)).collect();
        let gpu = if self.pc.gpu.is_empty() { "no graphics card found" } else { &self.pc.gpu };
        let recorder = match self.ui.get_rec_phase() {
            0 | 1 => "starting".to_string(),
            2 => if self.recording_since.get().is_some() { "recording" } else if self.ui.get_replay_on() { "replay on" } else { "replay off" }.into(),
            _ => format!("failed: {}", self.ui.get_rec_text()),
        };
        let mut all = vec![
            ("SMC", crate::update::VERSION.to_string()),
            ("Windows", pc::windows()),
            ("PC", format!("{gpu}, {:.0} GB RAM", self.pc.ram_gb)),
            ("Screens", screens.join(", ")),
            ("Quality", format!("{}p {} fps {} kbps {:?}", q.height, q.fps, q.bitrate_kbps, q.encoder)),
            ("Records", format!("{:?}{}", c.capture, if self.settings.borrow().follow_mouse_monitor { ", follows the mouse" } else { "" })),
            ("Recorder", without_name(&recorder)),
            ("Free space", self.ui.get_st_disk().into()),
            ("Last problems", self.talk.problems.borrow().iter().cloned().collect::<Vec<_>>().join("\n")),
        ];
        let crash = self.crash_note().and_then(|f| std::fs::read_to_string(f).ok());
        all.push(("Last crash", crash.map(|t| cut(&without_name(t.trim()), MOST_CRASH)).unwrap_or_default()));
        all.retain(|d| !d.1.is_empty());
        all
    }

    pub(crate) fn open_report(&self, kind: i32) {
        let ui = self.ui.global::<Feedback>();
        ui.set_kind(kind);
        ui.set_problem("".into());
        ui.set_thanks("".into());
        ui.set_details(self.details().iter().map(|(n, v)| format!("{n}: {v}")).collect::<Vec<_>>().join("\n").into());
        self.open_page(PAGE);
    }

    fn send_report(&self) {
        let ui = self.ui.global::<Feedback>();
        let text = ui.get_text().trim().to_string();
        if text.chars().count() < 5 {
            return ui.set_problem("Write a few words first.".into());
        }
        if text.chars().count() > MOST_TEXT {
            return ui.set_problem(format!("This is too long: {} of {MOST_TEXT} letters.", text.chars().count()).into());
        }
        let report = Report {
            id: format!("{:04X}", now() % 0x1_0000),
            kind: ui.get_kind().clamp(0, 2) as usize,
            text,
            contact: cut(ui.get_contact().trim(), 100),
            details: if ui.get_with_details() { self.details() } else { vec![] },
        };
        let Some(to) = address() else {
            if files::open(Path::new(&report.for_github())) {
                self.hide_window();
            } else {
                ui.set_problem("The browser did not open.".into());
            }
            return;
        };
        if self.talk.sent.get().is_some_and(|t| t.elapsed() < BETWEEN) {
            return ui.set_problem("One moment, please: you sent one just now.".into());
        }
        ui.set_busy(true);
        ui.set_problem("".into());
        std::thread::spawn(move || {
            let result = smc_share::post(&to, &report.for_discord());
            on_ui(move |a| {
                let ui = a.ui.global::<Feedback>();
                ui.set_busy(false);
                match result {
                    Ok(()) => {
                        a.talk.sent.set(Some(Instant::now()));
                        ui.set_text("".into());
                        ui.set_thanks(format!("Its number is #{}", report.id).into());
                    }
                    Err(e) => ui.set_problem(format!("Not sent: {e}. Your text is still here.").into()),
                }
            });
        });
    }

    /// After the first day, once, and only when the user has opened SMC anyway.
    pub(crate) fn maybe_ask_rating(&self) {
        let clips = !self.all_clips().is_empty();
        let s = self.settings.borrow();
        let due = s.setup_completed && !s.rated && clips && s.first_use > 0 && now() >= s.first_use as u64 + A_DAY;
        let ui = self.ui.global::<Feedback>();
        if due && ui.get_card() == 0 {
            ui.set_card(1);
        }
    }

    pub(crate) fn count_days(&self) {
        if self.settings.borrow().first_use == 0 {
            self.settings.borrow_mut().first_use = now() as i64;
            self.save();
        }
    }

    fn rate(&self, stars: usize) {
        self.settings.borrow_mut().rated = true;
        self.save();
        if let Some(to) = address() {
            let (title, color) = RATINGS[stars.min(2)];
            let text = card(title, color, "", &[], &format!("SMC {}", crate::update::VERSION));
            std::thread::spawn(move || smc_share::post(&to, &text)); // if it fails, nobody has to know
        }
        self.ui.global::<Feedback>().set_card([0, 3, 2][stars.min(2)]);
        if stars == 0 {
            self.open_report(0);
        }
    }

    pub(crate) fn connect_feedback(&self) {
        let f = self.ui.global::<Feedback>();
        f.set_direct(address().is_some());
        f.on_rate(|i| with_app(|a| a.rate(i as usize)));
        f.on_put_away(|| {
            with_app(|a| {
                a.ui.global::<Feedback>().set_card(0);
                a.settings.borrow_mut().rated = true;
                a.save();
            })
        });
        f.on_support(|| {
            with_app(|a| {
                a.ui.global::<Feedback>().set_card(0);
                if files::open(Path::new(SUPPORT)) {
                    a.hide_window();
                }
            })
        });
        f.on_report(|| {
            with_app(|a| {
                let ui = a.ui.global::<Feedback>();
                let idea = ui.get_card() == 3;
                ui.set_card(0);
                a.open_report(idea as i32);
            })
        });
        f.on_send(|| with_app(App::send_report));
        f.on_again(|| with_app(|a| a.open_report(0)));
        f.on_close(|| with_app(|a| a.go(-1)));
        f.on_copy(|| {
            with_app(|a| match files::copy_text(&a.ui.global::<Feedback>().get_text()) {
                Ok(()) => a.toast(Kind::Done, "Copied", ""),
                Err(e) => a.toast(Kind::Problem, "Not copied", &e.message()),
            })
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smc_json::parse;

    fn report(text: &str) -> Report {
        let details = vec![("SMC", "3".to_string()), ("Last crash", "x".repeat(3000)), ("Empty", String::new())];
        Report { id: "A1B2".into(), kind: 0, text: text.into(), contact: "me".into(), details }
    }

    #[test]
    fn a_report_is_one_clean_card() {
        let v = parse(&report("الصوت \"يقطع\" @everyone").for_discord()).unwrap();
        assert_eq!(v.get("allowed_mentions").unwrap().get("parse").unwrap().as_arr(), Some(&[][..]));
        let e = &v.get("embeds").unwrap().as_arr().unwrap()[0];
        assert_eq!(e.get("title").unwrap().as_str(), Some("🔴 Problem #A1B2"));
        assert_eq!(e.get("description").unwrap().as_str(), Some("الصوت \"يقطع\" @everyone"));
        let fields = e.get("fields").unwrap().as_arr().unwrap();
        assert_eq!(fields.len(), 3);
        // Discord refuses the whole card if one field is longer than 1024.
        assert!(fields.iter().all(|f| f.get("value").unwrap().as_str().unwrap().chars().count() <= 1001));
    }

    #[test]
    fn github_gets_a_clean_address() {
        let url = report("a b & c\nsecond").for_github();
        assert!(url.starts_with("https://github.com/Sww10/SMC-super-mega-clip/issues/new?title=a%20b%20%26%20c&body=a%20b"));
        assert!(url.bytes().all(|b| b.is_ascii_graphic()) && url.len() < 8000);
    }

    #[test]
    fn cuts_by_letters() {
        assert_eq!((cut("لعبة", 4), cut("لعبة", 2)), ("لعبة".into(), "لع…".into()));
    }
}
