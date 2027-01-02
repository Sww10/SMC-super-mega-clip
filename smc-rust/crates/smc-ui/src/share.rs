//! The "Share & Cloud" page: links, the user's Discord channel, and copies for a cloud program.
//! The services themselves are in smc-share. One upload at a time; the others wait.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use slint::{ComponentHandle, SharedString};
use smc_core::sound::Heard;
use smc_media::library::{size_text, Clip};
use smc_media::Tools;
use smc_share::folders::{self, Cloud};
use smc_share::{is_webhook, links, Sent, Service, ShareError, DISCORD_BYTES};
use smc_win::files;

use crate::gallery::when;
use crate::{model, on_ui, tools, with_app, App, CloudRow, Kind, LinkRow, ServiceRow, Sharing};

/// Fits Discord's limit together with the rest of the message.
const DISCORD_MEGABYTES: f64 = 9.2;

struct Job {
    clip: PathBuf,
    name: String,
    service: Service,
    /// Timeline cuts, or empty for the whole clip.
    cuts: Vec<(f64, f64)>,
    /// How each sound track is heard; the others stay as they are.
    tracks: Vec<Heard>,
}

pub(crate) struct Page {
    file: PathBuf,
    sent: RefCell<Vec<Sent>>,
    waiting: RefCell<VecDeque<Job>>,
    /// Set to stop the running upload.
    running: RefCell<Option<Arc<AtomicBool>>>,
    clouds: RefCell<Vec<Cloud>>,
    copied: RefCell<String>,
    /// How many copies are being made.
    copying: Cell<u32>,
}

impl Page {
    pub fn new(data: &Path) -> Page {
        let file = data.join("uploads.json");
        Page {
            sent: RefCell::new(links::load(&file)),
            file,
            waiting: RefCell::default(),
            running: RefCell::default(),
            clouds: RefCell::default(),
            copied: RefCell::default(),
            copying: Cell::default(),
        }
    }
}

/// The chosen folder. The Python version chose Google Drive by itself, so nothing chosen means that.
fn chosen(dir: &str, clouds: &[Cloud]) -> Option<(String, PathBuf)> {
    if dir.is_empty() {
        return clouds.iter().find(|c| c.name == "Google Drive").map(|c| (c.name.into(), c.dir.clone()));
    }
    let dir = PathBuf::from(dir);
    let name = clouds.iter().find(|c| c.dir == dir).map_or("the cloud folder", |c| c.name);
    Some((name.into(), dir))
}

/// A browser plays only the first sound track, so all of them are mixed into one. None: the clip
/// can go as it is.
fn prepare(
    tools: &Tools, job: &Job, dir: &Path, say: &impl Fn(&str, f32), stop: &AtomicBool,
) -> Result<Option<PathBuf>, String> {
    let info = tools.probe(&job.clip).map_err(|e| e.to_string())?;
    let mut tracks = job.tracks.clone();
    tracks.resize(info.audio.len(), Heard::default());
    let bytes = std::fs::metadata(&job.clip).map_err(|e| e.to_string())?.len();
    let small = DISCORD_BYTES as f64 * DISCORD_MEGABYTES / 10.0;
    let cut_secs: f64 = job.cuts.iter().map(|(a, b)| (b - a).max(0.0)).sum();
    let est_bytes = if job.cuts.is_empty() || info.duration <= 0.1 {
        bytes as f64
    } else {
        (bytes as f64) * (cut_secs / info.duration).clamp(0.0, 1.0) * 1.15
    };
    let shrink = job.service == Service::Discord && est_bytes > small;
    if !shrink && job.cuts.is_empty() && tracks.len() < 2 && tracks.iter().all(|t| *t == Heard::default()) {
        return Ok(None);
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let to = dir.join("clip.mp4");
    let whole = [(0.0, info.duration)];
    let parts = if job.cuts.is_empty() { &whole[..] } else { &job.cuts[..] };
    let made = if shrink {
        say("Shrinking for Discord", 0.0);
        tools.shrink_parts(&job.clip, &to, DISCORD_MEGABYTES, &job.cuts, &tracks, |p| say("Shrinking for Discord", p as f32))
    } else {
        say("Mixing the sound", 0.0);
        tools.save_mix(&job.clip, &to, parts, &tracks).and_then(|()| {
            // If a high-bitrate short cut still exceeded Discord's limit, shrink it now.
            let out_bytes = std::fs::metadata(&to).map_or(0, |m| m.len());
            if job.service == Service::Discord && out_bytes > DISCORD_BYTES {
                let shrunk = dir.join("clip_small.mp4");
                say("Shrinking for Discord", 0.0);
                tools.shrink(&to, &shrunk, DISCORD_MEGABYTES, &[], |p| say("Shrinking for Discord", p as f32))?;
                let _ = std::fs::remove_file(&to);
                std::fs::rename(&shrunk, &to)?;
            }
            Ok(())
        })
    };
    made.map_err(|e| e.to_string())?;
    if stop.load(Ordering::Relaxed) {
        return Err(ShareError::Stopped.to_string());
    }
    Ok(Some(to))
}

impl App {
    pub(crate) fn show_sharing(&self) {
        let ui = self.ui.global::<Sharing>();
        let s = self.settings.borrow();
        let page = &self.share;
        let best = self.share_service();
        ui.set_service(best as i32);
        ui.set_service_name(best.name().into());
        ui.set_webhook(s.discord_webhook.as_str().into());
        ui.set_has_webhook(is_webhook(&s.discord_webhook));

        let clouds = page.clouds.borrow();
        let cloud = chosen(&s.gdrive_local_sync_dir, &clouds);
        ui.set_clouds(model(clouds.iter().map(|c| CloudRow {
            name: c.name.into(),
            path: c.dir.to_string_lossy().as_ref().into(),
            used: cloud.as_ref().is_some_and(|(_, d)| *d == c.dir),
        })));
        let there = cloud.as_ref().is_some_and(|(_, d)| d.is_dir());
        ui.set_cloud_state(if there { 2 } else { i32::from(cloud.is_some()) });
        ui.set_cloud_name(cloud.as_ref().map_or("", |(n, _)| n.as_str()).into());
        ui.set_cloud_path(
            cloud.as_ref().map(|(_, d)| folders::place(d, &s.gdrive_folder_name).to_string_lossy().into_owned()).unwrap_or_default().into(),
        );
        ui.set_auto(s.gdrive_auto_upload);
        ui.set_remove_after(s.gdrive_delete_after_upload);
        ui.set_folder(s.gdrive_folder_name.as_str().into());
        ui.set_copied(page.copied.borrow().as_str().into());

        let now = links::now();
        ui.set_links(model(page.sent.borrow().iter().map(|x| {
            // Filebin keeps files for about 6 days.
            let over = x.service == Service::Filebin && now.saturating_sub(x.when) > 7 * 24 * 3600;
            let mut sub = format!("{} · {}", x.service.name(), when(UNIX_EPOCH + Duration::from_secs(x.when)));
            if over {
                sub += " · probably gone by now";
            }
            LinkRow {
                name: x.name.as_str().into(),
                sub: sub.into(),
                link: x.link.as_str().into(),
                can_remove: !x.remove.is_empty(),
            }
        })));
        let waiting = page.waiting.borrow().len();
        ui.set_waiting(waiting as i32);
        ui.set_busy(page.running.borrow().is_some());
        ui.set_summary(match (&cloud, s.gdrive_auto_upload) {
            _ if page.copying.get() > 0 => "Copying to the cloud folder…".into(),
            (Some((name, _)), true) => format!("New clips go to {name}").into(),
            _ => "Links, Discord, cloud folders".into(),
        });
    }

    pub(crate) fn is_sharing(&self) -> bool {
        self.share.running.borrow().is_some() || self.share.copying.get() > 0
    }

    fn share_service(&self) -> Service {
        Service::from_id(&self.settings.borrow().share_service).unwrap_or(Service::GoFile)
    }

    /// Look for cloud programs; a drive that sleeps can take a moment.
    pub(crate) fn find_clouds(&self) {
        std::thread::spawn(|| {
            let found = folders::find();
            on_ui(move |a| {
                a.share.clouds.replace(found);
                a.show_sharing();
            });
        });
    }

    // ---------------------------------------------------------------------- links

    /// `service`: its number, or -1 for the one the user likes best.
    pub(crate) fn share_clip(&self, clip: &Clip, service: i32, cuts: Vec<(f64, f64)>, tracks: Vec<Heard>) {
        let service = Service::ALL.get(service as usize).copied().unwrap_or_else(|| self.share_service());
        if service == Service::Discord && !is_webhook(&self.settings.borrow().discord_webhook) {
            return self.toast(Kind::Info, "Which Discord channel?", "Paste its webhook on the page Share & Cloud");
        }
        let file = clip.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let job = Job { clip: clip.path.clone(), name: file, service, cuts, tracks };
        let text = if self.share.running.borrow().is_some() { "It is next in line" } else { "It goes on when you close this window" };
        self.toast(Kind::Info, &format!("Sending to {}", service.name()), text);
        self.share.waiting.borrow_mut().push_back(job);
        self.next_upload();
    }

    fn next_upload(&self) {
        if self.share.running.borrow().is_some() {
            return self.show_sharing();
        }
        let Some(job) = self.share.waiting.borrow_mut().pop_front() else { return self.show_sharing() };
        let stop = Arc::new(AtomicBool::new(false));
        self.share.running.replace(Some(stop.clone()));
        let webhook = self.settings.borrow().discord_webhook.clone();
        // Only used here, and only by one upload at a time.
        let dir = self.data.join("share");
        self.show_upload(&job.name, "Getting ready", 0.0);
        self.show_sharing();
        std::thread::spawn(move || {
            let name = job.name.clone();
            let last = Cell::new((String::new(), 0));
            let say = |what: &str, part: f32| {
                let now = (what.to_string(), (part * 100.0) as i32);
                if last.replace(now.clone()) != now {
                    let name = name.clone();
                    on_ui(move |a| a.show_upload(&name, &now.0, now.1 as f32 / 100.0));
                }
            };
            let result = (|| {
                // Without ffmpeg the clip still arrives, only with its first sound track.
                let made = match tools() {
                    Some(t) => prepare(&t, &job, &dir, &say, &stop)?,
                    None => None,
                };
                let file = made.as_deref().unwrap_or(&job.clip);
                let upload_name = if made.is_some() {
                    Path::new(&job.name).with_extension("mp4").to_string_lossy().into_owned()
                } else {
                    job.name.clone()
                };
                let bytes = std::fs::metadata(file).map_err(|e| e.to_string())?.len();
                if job.service == Service::Discord && bytes > DISCORD_BYTES {
                    return Err("The clip is too long for Discord. Cut it, or send it to GoFile".into());
                }
                let what = format!("{} · {}", job.service.name(), size_text(bytes));
                // The whole clip is a lot longer on its way than the answer, so it has no own step.
                smc_share::upload(job.service, &webhook, file, &upload_name, |p| {
                    say(&what, p);
                    !stop.load(Ordering::Relaxed)
                })
                .map_err(|e| e.to_string())
            })();
            let _ = std::fs::remove_dir_all(&dir);
            let stopped = stop.load(Ordering::Relaxed);
            on_ui(move |a| a.uploaded(result, stopped));
        });
    }

    fn show_upload(&self, name: &str, what: &str, part: f32) {
        let ui = self.ui.global::<Sharing>();
        ui.set_doing(name.into());
        ui.set_step(what.into());
        ui.set_part(part);
    }

    fn uploaded(&self, result: Result<Sent, String>, stopped: bool) {
        self.share.running.take();
        match result {
            Ok(sent) => {
                if sent.link.is_empty() {
                    self.tell(Kind::Done, "Posted in your Discord channel", &sent.name);
                } else if files::copy_text(&sent.link).is_ok() {
                    self.tell(Kind::Done, "Link copied", &format!("Press Ctrl+V to send it · {}", sent.link));
                } else {
                    self.tell(Kind::Done, "The link is ready", &sent.link);
                }
                self.share.sent.borrow_mut().insert(0, sent);
                self.save_links();
            }
            Err(_) if stopped => self.toast(Kind::Info, "Upload stopped", ""),
            Err(e) => self.tell(Kind::Problem, "The clip was not sent", &e),
        }
        self.next_upload();
    }

    fn save_links(&self) {
        if let Err(e) = links::save(&self.share.file, &mut self.share.sent.borrow_mut()) {
            self.toast(Kind::Problem, "Your list of links was not saved", &e.to_string());
        }
    }

    fn link(&self, i: i32) -> Option<Sent> {
        self.share.sent.borrow().get(i as usize).cloned()
    }

    /// The user agreed: delete it online, then from the list.
    pub(crate) fn take_back(&self, sent: &Sent) {
        if sent.remove.is_empty() {
            return self.forget(sent);
        }
        let sent = sent.clone();
        std::thread::spawn(move || {
            let result = smc_share::remove(&sent);
            on_ui(move |a| match result {
                Ok(()) => {
                    a.forget(&sent);
                    a.toast(Kind::Done, "Deleted", &format!("{} no longer has it", sent.service.name()));
                }
                Err(e) => a.toast(Kind::Problem, "Not deleted", &e.to_string()),
            });
        });
    }

    fn forget(&self, sent: &Sent) {
        self.share.sent.borrow_mut().retain(|x| x != sent);
        self.save_links();
        self.show_sharing();
    }

    // ---------------------------------------------------------------------- cloud folder

    /// After every new clip.
    pub(crate) fn copy_new_clips(&self, clips: &[PathBuf], game: &str) {
        let s = self.settings.borrow();
        if s.gdrive_auto_upload {
            self.copy_to_cloud(clips.to_vec(), game.to_string(), s.gdrive_delete_after_upload, false);
        }
    }

    pub(crate) fn copy_clip_to_cloud(&self, clip: &Clip) {
        self.copy_to_cloud(vec![clip.path.clone()], clip.game.clone(), false, true);
    }

    fn copy_to_cloud(&self, clips: Vec<PathBuf>, game: String, remove: bool, asked: bool) {
        let (dir, folder) = {
            let s = self.settings.borrow();
            (s.gdrive_local_sync_dir.clone(), s.gdrive_folder_name.clone())
        };
        self.share.copying.set(self.share.copying.get() + 1);
        self.ui.global::<Sharing>().set_summary("Copying to the cloud folder…".into());
        std::thread::spawn(move || {
            // Looked up now: the cloud program may have started after SMC.
            let result = match chosen(&dir, &folders::find()) {
                None => Err("Choose a cloud folder on the page Share & Cloud first".to_string()),
                Some((name, dir)) => clips.iter().try_for_each(|clip| {
                    let to = folders::copy_into(&dir, &folder, &game, clip).map_err(|e| format!("{name}: {e}"))?;
                    if remove && to != *clip && files::recycle(&[clip]).is_err() {
                        return Err("The copy is there, but the clip on this PC could not be removed".into());
                    }
                    Ok(())
                }).map(|()| name),
            };
            on_ui(move |a| {
                a.share.copying.set(a.share.copying.get() - 1);
                match result {
                    Ok(name) => {
                        a.share.copied.replace(format!("Last copy: {game} · {}", when(SystemTime::now())));
                        if asked {
                            a.toast(Kind::Done, &format!("Copied to {name}"), "The cloud program uploads it from there");
                        }
                    }
                    Err(e) => a.tell(Kind::Problem, "Not copied to the cloud folder", &e),
                }
                if remove {
                    a.find_clips();
                }
                a.show_sharing();
            });
        });
    }

    fn change_sharing(&self, f: impl FnOnce(&mut smc_store::Settings)) {
        f(&mut self.settings.borrow_mut());
        self.save();
        self.show_sharing();
    }

    fn type_webhook(&self, text: &str) {
        let text = text.trim();
        let ui = self.ui.global::<Sharing>();
        if !text.is_empty() && !is_webhook(text) {
            return ui.set_problem("This is not the address of a Discord webhook. It begins with https://discord.com/api/webhooks/".into());
        }
        ui.set_problem("".into());
        if text != self.settings.borrow().discord_webhook {
            self.change_sharing(|s| s.discord_webhook = text.into());
        }
    }

    pub(crate) fn connect_sharing(&self) {
        let ui = self.ui.global::<Sharing>();
        ui.set_services(model(Service::ALL.map(|s| ServiceRow { name: s.name().into(), about: s.about().into() })));
        ui.on_pick_service(|i| {
            with_app(|a| {
                if let Some(s) = Service::ALL.get(i as usize) {
                    a.change_sharing(|x| x.share_service = s.id().into());
                }
            })
        });
        ui.on_type_webhook(|t: SharedString| with_app(|a| a.type_webhook(&t)));
        ui.on_cancel(|| {
            with_app(|a| {
                if let Some(stop) = &*a.share.running.borrow() {
                    stop.store(true, Ordering::Relaxed);
                    a.ui.global::<Sharing>().set_step("Stopping…".into());
                }
            })
        });
        ui.on_copy_link(|i| {
            with_app(|a| {
                let Some(x) = a.link(i) else { return };
                match files::copy_text(&x.link) {
                    Ok(()) => a.toast(Kind::Done, "Link copied", "Press Ctrl+V to send it"),
                    Err(e) => a.toast(Kind::Problem, "Not copied", &e.message()),
                }
            })
        });
        ui.on_open_link(|i| with_app(|a| {
            if a.link(i).is_some_and(|x| x.link.starts_with("https://") && files::open(Path::new(&x.link))) {
                a.hide_window(); // SMC is in front of everything and would cover the browser
            }
        }));
        ui.on_remove_link(|i| with_app(|a| {
            if let Some(x) = a.link(i) {
                a.ask_take_back(x);
            }
        }));
        ui.on_pick_cloud(|i| {
            with_app(|a| {
                let dir = a.share.clouds.borrow().get(i as usize).map(|c| c.dir.to_string_lossy().into_owned());
                if let Some(dir) = dir {
                    a.change_sharing(|s| s.gdrive_local_sync_dir = dir);
                }
            })
        });
        ui.on_browse_cloud(|| {
            with_app(|a| {
                a.pick_folder(|a, dir| a.change_sharing(|s| s.gdrive_local_sync_dir = dir.to_string_lossy().into_owned()))
            })
        });
        ui.on_check_clouds(|| with_app(App::find_clouds));
        ui.on_open_cloud(|| {
            with_app(|a| {
                let Some((_, dir)) = chosen(&a.settings.borrow().gdrive_local_sync_dir, &a.share.clouds.borrow()) else { return };
                let place = folders::place(&dir, &a.settings.borrow().gdrive_folder_name);
                a.open_in_explorer(if place.is_dir() { &place } else { &dir });
            })
        });
        ui.on_switch_auto(|| {
            with_app(|a| {
                let none = chosen(&a.settings.borrow().gdrive_local_sync_dir, &a.share.clouds.borrow()).is_none();
                if none && !a.settings.borrow().gdrive_auto_upload {
                    return a.toast(Kind::Info, "Choose a cloud folder first", "");
                }
                a.change_sharing(|s| s.gdrive_auto_upload = !s.gdrive_auto_upload);
            })
        });
        ui.on_switch_remove(|| with_app(|a| a.change_sharing(|s| s.gdrive_delete_after_upload = !s.gdrive_delete_after_upload)));
        ui.on_set_folder(|t: SharedString| {
            with_app(|a| {
                let t = if t.trim().is_empty() { "SMC" } else { t.trim() };
                if t != a.settings.borrow().gdrive_folder_name {
                    a.change_sharing(|s| s.gdrive_folder_name = t.into());
                }
            })
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn google_drive_is_chosen_like_in_python() {
        let clouds = [("OneDrive", r"C:\One"), ("Google Drive", r"G:\My Drive")]
            .map(|(name, dir)| Cloud { name, dir: dir.into() });
        assert_eq!(chosen("", &clouds), Some(("Google Drive".into(), r"G:\My Drive".into())));
        assert_eq!(chosen("", &clouds[..1]), None);
        assert_eq!(chosen(r"C:\One", &clouds), Some(("OneDrive".into(), r"C:\One".into())));
        assert_eq!(chosen(r"D:\x", &clouds), Some(("the cloud folder".into(), r"D:\x".into())));
    }
}
