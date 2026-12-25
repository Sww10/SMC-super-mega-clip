//! What users tell the developer: a small question after the first day, and the page for problems
//! and ideas. Nothing is sent without a click, and the page shows everything that goes with it.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

use slint::ComponentHandle;
use smc_json::{to_string_pretty, Value};
use smc_share::links::now;
use smc_core::theme::{Palette, Rgb};
use smc_win::capture::Picture;
use smc_win::{files, monitor, pc, screen};

use crate::{cloud, on_ui, with_app, App, Feedback, Kind};

const SUPPORT: &str = "https://creators.sa/engosama";
const NEW_ISSUE: &str = "https://github.com/Sww10/SMC-super-mega-clip/issues/new";
/// Where the developer puts a theme that everybody shall get, if there is no server.
const THEMES: &str = "https://github.com/Sww10/SMC-super-mega-clip/edit/main/themes.txt";
/// The page of the window.
pub(crate) const PAGE: i32 = 5;
/// The question comes after a day, so there is something to judge.
const A_DAY: u64 = 24 * 3600;
const BETWEEN: Duration = Duration::from_secs(30);
const MOST_TEXT: usize = 1800;
const MOST_CRASH: usize = 900;
const PROBLEMS: usize = 5;
const KINDS: [(&str, i64); 3] = [("🔴  مشكلة", 0xEF4444), ("💡  فكرة", 0xFBBF24), ("💬  رسالة", 0x38BDF8)];
const RATINGS: [(&str, i64); 3] = [("👎  ما أعجبه", 0xEF4444), ("😐  عادي", 0xFBBF24), ("👍  أعجبه", 0x22C55E)];

pub(crate) struct Talk {
    /// The last problems SMC told the user about, for the report.
    problems: RefCell<VecDeque<String>>,
    sent: Cell<Option<Instant>>,
    /// Since when SMC is running.
    since: Instant,
}

impl Default for Talk {
    fn default() -> Talk {
        Talk { problems: RefCell::default(), sent: Cell::default(), since: Instant::now() }
    }
}

struct Report {
    id: String,
    kind: usize,
    text: String,
    contact: String,
    /// The report this one goes on from.
    after: String,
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

/// Name, text, and whether it may stand beside the next one.
type Field = (&'static str, String, bool);

/// When it happened, in the time zone of whoever reads it.
fn right_now() -> Field {
    ("🕐 متى", format!("<t:{0}:F>\n<t:{0}:R>", now()), true)
}

fn block(text: &str) -> String {
    if text.is_empty() { String::new() } else { format!("```\n{}\n```", cut(&text.replace("```", "'''"), 900)) }
}

/// Discord shows buttons from a webhook only when it is asked to.
fn with_buttons(to: &str) -> String {
    format!("{to}{}with_components=true", if to.contains('?') { '&' } else { '?' })
}

/// One message for a Discord channel: a coloured card that is easy to read. The developer reads Arabic.
fn card(above: &str, title: &str, color: i64, text: &str, fields: &[Field], foot: &str, buttons: &[(&str, &str)]) -> String {
    let field = |f: &Field| {
        Value::Obj(vec![("name".into(), f.0.into()), ("value".into(), cut(&f.1, 1000).into()), ("inline".into(), f.2.into())])
    };
    let button = |(label, url): &(&str, &str)| {
        Value::Obj(vec![("type".into(), 2.into()), ("style".into(), 5.into()), ("label".into(), (*label).into()), ("url".into(), (*url).into())])
    };
    let embed = vec![
        ("author".into(), Value::Obj(vec![("name".into(), above.into())])),
        ("title".into(), title.into()),
        ("color".into(), color.into()),
        ("description".into(), text.into()),
        ("fields".into(), Value::Arr(fields.iter().filter(|f| !f.1.is_empty()).map(field).collect())),
        ("footer".into(), Value::Obj(vec![("text".into(), foot.into())])),
    ];
    let row = Value::Obj(vec![("type".into(), 1.into()), ("components".into(), Value::Arr(buttons.iter().map(button).collect()))]);
    to_string_pretty(&Value::Obj(vec![
        ("username".into(), "SMC".into()),
        ("components".into(), Value::Arr(if buttons.is_empty() { vec![] } else { vec![row] })),
        // Nobody can call everyone in the channel with a report.
        ("allowed_mentions".into(), Value::Obj(vec![("parse".into(), Value::Arr(vec![]))])),
        ("embeds".into(), Value::Arr(vec![Value::Obj(embed)])),
    ]))
}

impl Report {
    fn for_discord(&self) -> String {
        let (title, color) = KINDS[self.kind];
        let of = |name: &str| self.details.iter().find(|d| d.0 == name).map(|d| d.1.as_str()).unwrap_or_default();
        let list = |rows: &[(&str, &str)]| {
            let full = rows.iter().filter(|r| !of(r.1).is_empty());
            full.map(|(label, key)| format!("**{label}:** {}", of(key))).collect::<Vec<_>>().join("\n")
        };
        // What they wrote stands alone and big on top; everything about the PC is sorted below it.
        let fields = [
            right_now(),
            ("🎮 وقتها كان", list(&[("يلعب", "Playing"), ("المسجّل", "Recorder"), ("SMC شغال من", "Open for")]), true),
            ("👤 للتواصل", self.contact.clone(), true),
            ("↩️ تكملة للرسالة", self.after.clone(), true),
            (
                "🖥️ جهازه",
                list(&[
                    ("ويندوز", "Windows"), ("كرت الشاشة", "Graphics card"), ("المعالج", "Processor"), ("الذاكرة", "Memory"),
                    ("الشاشات", "Screens"), ("المساحة", "Free space"),
                ]),
                false,
            ),
            ("🎬 إعدادات التسجيل", list(&[("الجودة", "Quality"), ("يصوّر", "Records"), ("المحرّك", "Engine")]), false),
            ("⚠️ آخر الأخطاء", block(of("Last problems")), false),
            ("💥 آخر انهيار", block(of("Last crash")), false),
        ];
        let (text, foot) = (format!("### رسالته\n>>> {}", self.text), format!("SMC {}  •  {}", crate::update::VERSION, self.id));
        card("وصلتك رسالة من داخل البرنامج", title, color, &text, &fields, &foot, &[("✍️ رد عليه", crate::answers::WRITE)])
    }

    fn for_cloud(&self) -> Value {
        let details = self.details.iter().map(|(n, v)| Value::Arr(vec![(*n).into(), v.as_str().into()])).collect();
        Value::Obj(vec![
            ("id".into(), self.id.as_str().into()),
            ("kind".into(), (self.kind as i64).into()),
            ("text".into(), self.text.as_str().into()),
            ("contact".into(), self.contact.as_str().into()),
            ("after".into(), self.after.as_str().into()),
            ("details".into(), Value::Arr(details)),
            ("version".into(), crate::update::VERSION.into()),
        ])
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
            ("Graphics card", format!("{gpu}, {:.0} GB", self.pc.vram_gb)),
            ("Processor", self.pc.cpu.clone()),
            ("Memory", format!("{:.0} GB", self.pc.ram_gb)),
            ("Screens", screens.join(", ")),
            ("Quality", format!("{}p {} fps {} kbps {:?}", q.height, q.fps, q.bitrate_kbps, q.encoder)),
            ("Records", format!("{:?}{}", c.capture, if self.settings.borrow().follow_mouse_monitor { ", follows the mouse" } else { "" })),
            ("Recorder", without_name(&recorder)),
            ("Playing", self.ui.get_st_game().into()),
            ("Open for", smc_core::stats::duration(self.talk.since.elapsed().as_secs())),
            ("Engine", self.engine_name()),
            ("Free space", self.ui.get_st_disk().into()),
            ("Last problems", self.talk.problems.borrow().iter().cloned().collect::<Vec<_>>().join("\n")),
        ];
        let crash = self.crash_note().and_then(|f| std::fs::read_to_string(f).ok());
        all.push(("Last crash", crash.map(|t| cut(&without_name(t.trim()), MOST_CRASH)).unwrap_or_default()));
        all.retain(|d| !d.1.is_empty());
        all
    }

    fn engine_name(&self) -> String {
        match &*self.prefs.own.borrow() {
            (true, how) => format!("SMC: {how}"),
            (_, why) if !why.is_empty() => format!("OBS, because {}", without_name(why)),
            _ => "OBS".into(),
        }
    }

    pub(crate) fn open_report(&self, kind: i32) {
        let ui = self.ui.global::<Feedback>();
        ui.set_kind(kind);
        ui.set_problem("".into());
        ui.set_thanks("".into());
        self.show_answers(); // new ones are still marked as new
        self.answers_read();
        self.look_for_answers();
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
            id: crate::answers::new_id(),
            kind: ui.get_kind().clamp(0, 2) as usize,
            text,
            contact: cut(ui.get_contact().trim(), 100),
            after: ui.get_after().into(),
            details: if ui.get_with_details() { self.details() } else { vec![] },
        };
        let to = address();
        if to.is_none() && !cloud::there() {
            if files::open(Path::new(&report.for_github())) {
                self.hide_window();
            } else {
                ui.set_problem("The browser did not open.".into());
            }
            return;
        }
        if self.talk.sent.get().is_some_and(|t| t.elapsed() < BETWEEN) {
            return ui.set_problem("One moment, please: you sent one just now.".into());
        }
        ui.set_busy(true);
        ui.set_problem("".into());
        std::thread::spawn(move || {
            let result = match to {
                Some(to) if !cloud::there() => smc_share::post(&with_buttons(&to), &report.for_discord()).map_err(|e| e.to_string()),
                _ => cloud::call("/v1/letters", Some(report.for_cloud())).map(drop),
            };
            on_ui(move |a| {
                let ui = a.ui.global::<Feedback>();
                ui.set_busy(false);
                match result {
                    Ok(()) => {
                        a.talk.sent.set(Some(Instant::now()));
                        ui.set_text("".into());
                        ui.set_after("".into());
                        a.wait_for_answer(&report.id, &report.text);
                        ui.set_thanks("If the developer answers, SMC tells you, and you read it on this page.".into());
                    }
                    Err(e) => ui.set_problem(format!("Not sent: {e}. Your text is still here.").into()),
                }
            });
        });
    }

    /// A theme somebody made, for everybody. `false`: this SMC has no address to send it to.
    pub(crate) fn suggest_theme(&self, p: &Palette, sample: Option<Picture>) -> bool {
        let (name, code, own) = (p.name.clone(), p.code(), p.id.clone());
        let id = self.shared_as(&own).unwrap_or_else(crate::answers::new_id);
        let file = self.data.join("theme.png");
        if cloud::there() {
            let voter = self.voter();
            std::thread::spawn(move || {
                let png = sample.filter(|s| s.save(&file).is_ok()).and_then(|_| std::fs::read(&file).ok()).unwrap_or_default();
                let _ = std::fs::remove_file(&file);
                let body = [("id", id.clone()), ("voter", voter), ("code", code), ("picture", cloud::letters(&png)), ("version", crate::update::VERSION.into())];
                let body = Value::Obj(body.into_iter().map(|(k, v)| (k.to_string(), v.into())).collect());
                let result = cloud::call("/v1/themes", Some(body)).map(drop);
                on_ui(move |a| a.published(result, &own, &id, &name));
            });
            return true;
        }
        let Some(to) = address() else { return false };
        let Rgb(r, g, b) = p.accent;
        let fields = [
            ("👤 من", if p.by.is_empty() { "بدون اسم".into() } else { p.by.clone() }, true),
            right_now(),
            ("✅ عشان يطلع للكل", "انسخ السطر اللي فوق وحطه آخر ملف الثيمات".into(), false),
        ];
        let tint = i64::from(r) << 16 | i64::from(g) << 8 | i64::from(b);
        let foot = format!("SMC {} · {id}", crate::update::VERSION);
        let text = card("ثيم جديد من داخل البرنامج", &format!("🎨  {name}"), tint, &format!("```\n{code}\n```"), &fields, &foot, &[("📄 ملف الثيمات", THEMES)]);
        std::thread::spawn(move || {
            let result = smc_share::post(&with_buttons(&to), &text).map_err(|e| e.to_string());
            // The code is enough; the picture only makes it easier to choose.
            if result.is_ok() && sample.is_some_and(|s| s.save(&file).is_ok()) {
                let png_name = if name.to_ascii_lowercase().ends_with(".png") { name.clone() } else { format!("{name}.png") };
                let _ = smc_share::upload(smc_share::Service::Discord, &to, &file, &png_name, |_| true);
                let _ = std::fs::remove_file(&file);
            }
            on_ui(move |a| a.suggested(result, &id, &name));
        });
        true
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
        if cloud::there() {
            let body = Value::Obj(vec![("stars".into(), (stars.min(2) as i64).into()), ("version".into(), crate::update::VERSION.into())]);
            std::thread::spawn(move || cloud::call("/v1/rating", Some(body)));
        } else if let Some(to) = address() {
            let (title, color) = RATINGS[stars.min(2)];
            let text = card("تقييم من داخل البرنامج", title, color, "", &[right_now()], &format!("SMC {}", crate::update::VERSION), &[]);
            std::thread::spawn(move || smc_share::post(&to, &text)); // if it fails, nobody has to know
        }
        self.ui.global::<Feedback>().set_card([0, 3, 2][stars.min(2)]);
        if stars == 0 {
            self.open_report(0);
        }
    }

    pub(crate) fn connect_feedback(&self) {
        let f = self.ui.global::<Feedback>();
        f.set_direct(cloud::there() || address().is_some());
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
        f.on_forget(|id| with_app(|a| a.forget_letter(&id)));
        f.on_go_on(|id| {
            with_app(|a| {
                let ui = a.ui.global::<Feedback>();
                ui.set_after(id);
                ui.set_kind(2);
            })
        });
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
        Report { id: "A1B2".into(), kind: 0, text: text.into(), contact: "me".into(), after: String::new(), details }
    }

    #[test]
    fn a_report_is_one_clean_card() {
        let v = parse(&report("الصوت \"يقطع\" @everyone").for_discord()).unwrap();
        assert_eq!(v.get("allowed_mentions").unwrap().get("parse").unwrap().as_arr(), Some(&[][..]));
        let e = &v.get("embeds").unwrap().as_arr().unwrap()[0];
        assert_eq!(e.get("title").unwrap().as_str(), Some("🔴  مشكلة"));
        assert_eq!(e.get("description").unwrap().as_str(), Some("### رسالته\n>>> الصوت \"يقطع\" @everyone"));
        let fields = e.get("fields").unwrap().as_arr().unwrap();
        assert_eq!(fields.len(), 3, "what is empty stays away");
        let button = &v.get("components").unwrap().as_arr().unwrap()[0].get("components").unwrap().as_arr().unwrap()[0];
        assert!(button.get("url").unwrap().as_str().unwrap().starts_with("https://"));
        assert_eq!(with_buttons("https://x/y"), "https://x/y?with_components=true");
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
