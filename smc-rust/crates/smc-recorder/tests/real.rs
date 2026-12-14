//! The whole recorder with the real OBS. Opt-in, about 60 seconds:
//!
//!     cargo test -p smc-recorder --test real -- --ignored --nocapture
//!
//! Copies `_engine/obs` WITHOUT its config, so it also proves that a fresh install works. The
//! microphone is off and everything is deleted afterwards; it does record the screen meanwhile.
//! SMC must be closed (port 4456).
#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

use smc_core::replay::Slot;
use smc_media::Tools;
use smc_recorder::{Event, Options, Phase, Recorder};
use smc_store::Settings;

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        if std::thread::panicking() {
            for f in std::fs::read_dir(self.0.join("obs/config/obs-studio/logs")).into_iter().flatten().flatten() {
                eprintln!("{}", String::from_utf8_lossy(&std::fs::read(f.path()).unwrap_or_default()));
            }
        }
        for _ in 0..20 {
            if std::fs::remove_dir_all(&self.0).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        eprintln!("could not delete {}", self.0.display());
    }
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().map(Result::unwrap) {
        let target = to.join(e.file_name());
        if !e.file_type().unwrap().is_dir() {
            std::fs::copy(e.path(), target).unwrap();
        } else if e.file_name() != "config" {
            copy_dir(&e.path(), &target);
        }
    }
}

fn wait<T>(rx: &Receiver<Event>, what: &str, mut f: impl FnMut(&Event) -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(45);
    loop {
        let e = rx.recv_timeout(end.saturating_duration_since(Instant::now())).unwrap_or_else(|_| panic!("no {what}"));
        println!("{e:?}");
        if let Event::Problem(p) = &e {
            panic!("waiting for {what}: {p}");
        }
        if let Some(t) = f(&e) {
            return t;
        }
    }
}

fn ready(e: &Event) -> Option<()> {
    matches!(e, Event::State(s) if s.phase == Phase::Ready && s.replay).then_some(())
}

fn saved(e: &Event) -> Option<Vec<PathBuf>> {
    if let Event::Saved { clips, .. } = e { Some(clips.clone()) } else { None }
}

#[test]
#[ignore = "runs the real OBS and records the screen"]
fn records_from_a_fresh_install() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../_engine/obs");
    let temp = Temp(std::env::temp_dir().join(format!("smc مسجل {}", std::process::id())));
    let engine = temp.0.join("obs");
    copy_dir(&src, &engine);
    let tools = Tools::locate(Path::new(".")).expect("ffmpeg on PATH");

    let mut main = Slot::new(12, "");
    main.primary = true;
    let mut settings = Settings {
        clips_dir: temp.0.join("مقاطع").to_string_lossy().into_owned(),
        own_engine: false,
        replay_slots: vec![main, Slot::new(6, "")],
        audio_mic_device: "off".into(),
        hotkey_record: String::new(),
        hotkey_overlay: String::new(),
        hotkey_marker: String::new(),
        quality_preset: "balanced".into(),
        ..Settings::default()
    };
    let (tx, rx) = channel();
    let t = Instant::now();
    let options = |s: &Settings| Options::new(s, &engine, &temp.0.join("data"));
    let r = Recorder::start(options(&settings), move |e| drop(tx.send(e))).unwrap();
    wait(&rx, "start", ready);
    println!("ready after {:.1} s", t.elapsed().as_secs_f32());

    // Two buttons at once: one save, two clips of the right length.
    std::thread::sleep(Duration::from_secs(16));
    r.save_last(12);
    r.save_last(6);
    let clips = wait(&rx, "replay", saved);
    assert_eq!(clips.len(), 2, "{clips:?}");
    for (clip, want) in clips.iter().zip([12.0, 6.0]) {
        let i = tools.probe(clip).unwrap();
        println!("{} {:.2} s {}x{} {} tracks", clip.display(), i.duration, i.width, i.height, i.audio.len());
        assert!((want - 2.0..=want + 0.3).contains(&i.duration), "{}", i.duration);
        assert_eq!(i.audio.len(), 4);
        assert!(i.height <= 1080);
    }

    // A changed quality restarts OBS and finishes the running recording first.
    r.toggle_record();
    wait(&rx, "recording", |e| matches!(e, Event::RecordingStarted).then_some(()));
    std::thread::sleep(Duration::from_secs(4));
    settings.quality_preset = "low".into();
    r.configure(options(&settings));
    let clips = wait(&rx, "recording file", saved);
    assert!(tools.probe(&clips[0]).unwrap().duration > 3.0);
    wait(&rx, "restart", ready);

    // Quitting in the middle of a recording keeps it too.
    r.toggle_record();
    wait(&rx, "recording", |e| matches!(e, Event::RecordingStarted).then_some(()));
    std::thread::sleep(Duration::from_secs(3));
    let t = Instant::now();
    r.stop();
    println!("closed after {:.1} s", t.elapsed().as_secs_f32());
    let i = tools.probe(&wait(&rx, "last file", saved)[0]).unwrap();
    assert!(i.height <= 720 && i.duration > 2.0, "{} {}", i.height, i.duration);
}

/// The same with SMC's own engine. Needs no OBS and no closed SMC.
#[test]
#[ignore = "records the screen"]
fn records_with_our_own_engine() {
    let temp = Temp(std::env::temp_dir().join(format!("smc محرك {}", std::process::id())));
    let tools = Tools::locate(Path::new(".")).expect("ffmpeg on PATH");
    let mut main = Slot::new(12, "");
    main.primary = true;
    let mut settings = Settings {
        own_engine: true,
        clips_dir: temp.0.join("مقاطع").to_string_lossy().into_owned(),
        replay_slots: vec![main, Slot::new(6, "")],
        audio_mic_device: "off".into(),
        hotkey_record: String::new(),
        hotkey_overlay: String::new(),
        hotkey_marker: String::new(),
        ..Settings::default()
    };
    let (tx, rx) = channel();
    let options = |s: &Settings| Options::new(s, Path::new("C:/no obs"), &temp.0.join("data"));
    let t = Instant::now();
    let r = Recorder::start(options(&settings), move |e| drop(tx.send(e))).unwrap();
    wait(&rx, "start", |e| matches!(e, Event::State(s) if s.phase == Phase::Ready && s.replay && s.own).then_some(()));
    println!("ready after {:.2} s", t.elapsed().as_secs_f32());
    let check = |clip: &Path, from: f64, to: f64, height: u32| {
        let i = tools.probe(clip).unwrap();
        println!("{} {:.2} s {}x{} {} tracks", clip.display(), i.duration, i.width, i.height, i.audio.len());
        assert!((from..=to).contains(&i.duration), "{}", i.duration);
        assert_eq!((i.audio.len(), i.height), (4, height));
        let all = std::process::Command::new(&tools.ffmpeg).args(["-v", "error", "-i"]).arg(clip).args(["-f", "null", "-"]).output().unwrap();
        assert!(all.stderr.is_empty(), "{}", String::from_utf8_lossy(&all.stderr));
    };

    // Two buttons in the middle of a recording, which ends when the quality changes.
    std::thread::sleep(Duration::from_secs(3));
    r.toggle_record();
    wait(&rx, "recording", |e| matches!(e, Event::RecordingStarted).then_some(()));
    std::thread::sleep(Duration::from_secs(13));
    r.save_last(6);
    r.save_last(12);
    let clips = wait(&rx, "replay", saved);
    assert_eq!(clips.len(), 2, "{clips:?}");
    check(&clips[0], 11.3, 12.3, 1080);
    check(&clips[1], 5.3, 6.3, 1080);
    settings.quality_preset = "low".into();
    r.configure(options(&settings));
    check(&wait(&rx, "recording file", saved)[0], 12.5, 18.0, 1080);
    std::thread::sleep(Duration::from_secs(1)); // it began again before the file was filed

    // Quitting in the middle of a recording keeps it, and the replay leaves nothing behind.
    r.toggle_record();
    wait(&rx, "recording", |e| matches!(e, Event::RecordingStarted).then_some(()));
    std::thread::sleep(Duration::from_secs(4));
    let t = Instant::now();
    r.stop();
    println!("closed after {:.2} s", t.elapsed().as_secs_f32());
    check(&wait(&rx, "last file", saved)[0], 3.5, 5.6, 720);
    assert_eq!(std::fs::read_dir(temp.0.join("data/replay")).unwrap().count(), 0);

    // Game Only without a game is black, and so small that nothing of the screen can be in it.
    settings.capture_mode = "game".into();
    let (tx, rx) = channel();
    let r = Recorder::start(options(&settings), move |e| drop(tx.send(e))).unwrap();
    wait(&rx, "ready again", ready);
    std::thread::sleep(Duration::from_secs(5));
    r.save_last(3);
    let clip = wait(&rx, "black replay", saved).remove(0);
    let size = std::fs::metadata(&clip).unwrap().len();
    r.stop();
    println!("black: {} KB", size / 1024);
}
