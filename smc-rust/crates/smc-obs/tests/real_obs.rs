//! The same flows as `src/fake.rs`, against the real bundled OBS. Opt-in, about 40 seconds:
//!
//!     cargo test -p smc-obs --test real_obs -- --ignored --nocapture
//!
//! Works on a copy of `_engine/obs` (or `SMC_TEST_OBS`) in the temp folder, with the microphone off
//! and its own clips folder, all deleted afterwards. It does record the screen meanwhile.
//! SMC must be closed (port 4456).
#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use smc_json::Value;
use smc_media::tools::Tools;
use smc_obs::engine::{Engine, EngineConfig, EngineError, DEFAULT_PORT};
use smc_obs::replay::{Ensured, ReplayService, SavedReplay};
use smc_obs::supervisor::{Change, Supervisor};
use smc_obs::{ObsClient, ObsError};

const START: Duration = Duration::from_secs(40);

struct Lab {
    dir: PathBuf,
    cfg: EngineConfig,
}

impl Lab {
    fn new() -> Lab {
        let src = std::env::var_os("SMC_TEST_OBS")
            .map(PathBuf::from)
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../_engine/obs"));
        assert!(src.join("bin/64bit/obs64.exe").is_file(), "no OBS in {}", src.display());
        // Arabic on purpose: that is what real install paths look like
        let dir = std::env::temp_dir().join(format!("smc تجربة {}", std::process::id()));
        let root = dir.join("obs");
        copy_dir(&src, &root);
        let clips = dir.join("مقاطع");
        std::fs::create_dir_all(&clips).unwrap();

        let conf = root.join("config/obs-studio");
        let clips = clips.to_string_lossy().replace('\\', "/");
        set_ini(
            &conf.join("basic/profiles/ClipVault/basic.ini"),
            &[("FilePath", &clips), ("RecFilePath", &clips), ("RecRBTime", "45")],
        );
        set_ini(&conf.join("smc_audio/config.ini"), &[("mic", "off")]);
        // The scene stores the full path of that folder. Without this the copy would keep using
        // the original's settings, microphone included.
        let scene = conf.join("basic/scenes/ClipVault.json");
        let mut v = smc_json::parse(&std::fs::read_to_string(&scene).unwrap()).unwrap();
        let control = conf.join("smc_audio").to_string_lossy().into_owned();
        assert!(set_everywhere(&mut v, "control_dir", &control) > 0);
        std::fs::write(&scene, smc_json::to_string_pretty(&v)).unwrap();
        Lab { cfg: EngineConfig::new(root), dir }
    }
}

impl Lab {
    /// The folder is deleted afterwards, so show what OBS itself said.
    fn print_logs(&self) {
        for f in std::fs::read_dir(self.cfg.root.join("config/obs-studio/logs")).into_iter().flatten().flatten() {
            let text = std::fs::read(f.path()).unwrap_or_default();
            eprintln!("===== {}\n{}", f.path().display(), String::from_utf8_lossy(&text));
        }
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.print_logs();
        }
        for _ in 0..20 {
            if std::fs::remove_dir_all(&self.dir).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        eprintln!("could not delete {}", self.dir.display());
    }
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let target = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            if e.file_name() != "logs" {
                copy_dir(&e.path(), &target);
            }
        } else {
            std::fs::copy(e.path(), target).unwrap();
        }
    }
}

/// Set every `key` at any depth; returns how many there were.
fn set_everywhere(v: &mut Value, key: &str, to: &str) -> usize {
    match v {
        Value::Obj(pairs) => pairs
            .iter_mut()
            .map(|(k, v)| {
                if k == key {
                    *v = Value::from(to);
                    1
                } else {
                    set_everywhere(v, key, to)
                }
            })
            .sum(),
        Value::Arr(items) => items.iter_mut().map(|v| set_everywhere(v, key, to)).sum(),
        _ => 0,
    }
}

/// Replace `key=...` wherever it occurs.
fn set_ini(path: &Path, values: &[(&str, &str)]) {
    let text = std::fs::read_to_string(path).unwrap();
    let lines: Vec<String> = text
        .lines()
        .map(|l| match values.iter().find(|(k, _)| l.split_once('=').is_some_and(|(key, _)| key == *k)) {
            Some((k, v)) => format!("{k}={v}"),
            None => l.to_string(),
        })
        .collect();
    std::fs::write(path, lines.join("\n")).unwrap();
}

/// Run the button logic until a clip arrives.
fn save(svc: &mut ReplayService, obs: &mut ObsClient, clock: Instant) -> SavedReplay {
    let end = Instant::now() + Duration::from_secs(20);
    while Instant::now() < end {
        svc.tick(obs, clock.elapsed().as_millis() as u64).unwrap();
        if let Some(e) = obs.next_event(Duration::from_millis(50)).unwrap() {
            if let Some(s) = svc.on_event(&e) {
                return s;
            }
        }
    }
    panic!("OBS never reported the saved replay");
}

#[test]
#[ignore = "starts the real OBS and records the screen for a moment"]
fn real_obs_end_to_end() {
    let lab = Lab::new();
    let clock = Instant::now();
    let tools = Tools::locate(Path::new(".")).expect("ffmpeg + ffprobe");

    // ---- start, hidden
    let engine = Engine::start(&lab.cfg).unwrap();
    let mut obs = engine.connect(START).unwrap();
    println!("ready after {:.1} s", clock.elapsed().as_secs_f32());
    assert!(matches!(Engine::start(&lab.cfg), Err(EngineError::PortInUse(DEFAULT_PORT))));

    // ---- password
    let addr = format!("127.0.0.1:{DEFAULT_PORT}");
    let t = Duration::from_secs(3);
    assert!(matches!(ObsClient::connect(&addr, "", t), Err(ObsError::PasswordRequired)));
    assert!(matches!(ObsClient::connect(&addr, "wrong", t), Err(ObsError::AuthFailed)));

    // ---- answers the fake must imitate
    assert!(!obs.replay_active().unwrap());
    assert!(matches!(obs.save_replay(), Err(ObsError::Request { code: 501, .. })));
    assert!(matches!(obs.stop_replay(), Err(ObsError::Request { code: 501, .. })));
    assert!(matches!(obs.request("Nope", None), Err(ObsError::Request { code: 204, .. })));

    // ---- replay length: start, change while running, leave alone
    assert_eq!(obs.ensure_replay_length(40, 10_000).unwrap(), Ensured::Applied);
    assert!(matches!(obs.start_replay(), Err(ObsError::Request { code: 500, .. })));
    assert_eq!(obs.ensure_replay_length(12, 10_000).unwrap(), Ensured::Applied);
    assert_eq!(obs.ensure_replay_length(12, 10_000).unwrap(), Ensured::Unchanged);

    // ---- two buttons, one file, as long as the buffer and no longer
    std::thread::sleep(Duration::from_secs(20));
    let mut svc = ReplayService::new();
    svc.press(5);
    svc.press(12);
    let saved = save(&mut svc, &mut obs, clock);
    assert_eq!(saved.lengths, [12, 5]);
    let file = Path::new(&saved.path);
    assert!(smc_media::ready::wait_ready(file, Duration::from_secs(10), Duration::from_millis(50)));
    let info = tools.probe(file).unwrap();
    println!("{} -> {:.2} s, {}x{}, {} audio tracks", saved.path, info.duration, info.width, info.height, info.audio.len());
    assert!((11.0..=13.5).contains(&info.duration), "asked for 12 s, got {}", info.duration);
    assert_eq!(info.audio.len(), 4);

    // ---- "save the last 5 s" from that file
    let cut = lab.dir.join("cut.mp4");
    let (_, got) = tools.cut_last(file, &cut, 5.0).unwrap();
    println!("cut to {got:.2} s");
    assert!((3.5..=5.25).contains(&got), "{got}");

    // ---- a second press right after still gives a second file
    svc.press(12);
    let second = save(&mut svc, &mut obs, clock);
    assert_ne!(second.path, saved.path);

    assert_eq!(engine.hide_windows(), 0, "OBS must not have shown a window");

    // ---- stop while recording: OBS finishes the file
    obs.request("StartRecord", None).unwrap();
    std::thread::sleep(Duration::from_secs(4));
    let t = Instant::now();
    assert!(engine.stop(Some(obs), Duration::from_secs(10)), "OBS had to be killed");
    println!("stopped in {:.1} s, exit code {:?}", t.elapsed().as_secs_f32(), engine.exit_code());
    assert_eq!(engine.exit_code(), Some(0));
    let newest = std::fs::read_dir(lab.dir.join("مقاطع"))
        .unwrap()
        .flatten()
        .max_by_key(|e| e.metadata().unwrap().modified().unwrap())
        .unwrap();
    let info = tools.probe(&newest.path()).unwrap();
    println!("recording: {:.2} s", info.duration);
    assert!(info.duration > 2.0);
    drop(engine);

    // ---- crash: noticed, restarted, usable again without questions
    let mut sup = Supervisor::new(lab.cfg.clone());
    assert!(matches!(sup.tick(), Some(Change::Started)));
    let mut obs = sup.engine().unwrap().connect(START).unwrap();
    obs.ensure_replay_length(12, 10_000).unwrap();
    assert!(sup.tick().is_none());
    sup.engine().unwrap().kill();
    assert!(matches!(obs.replay_active(), Err(ObsError::Closed)), "a dead OBS is reported as closed");
    let died = sup.tick();
    assert!(matches!(died, Some(Change::Died { code: 1, retry_in: Some(_) })), "{died:?}");
    let t = Instant::now();
    while !matches!(sup.tick(), Some(Change::Started)) {
        assert!(t.elapsed() < Duration::from_secs(10), "no restart");
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut obs = sup.engine().unwrap().connect(START).unwrap();
    obs.ensure_replay_length(12, 10_000).unwrap();
    println!("recording again {:.1} s after the crash", t.elapsed().as_secs_f32());
    assert!(sup.shut_down(Some(obs), Duration::from_secs(10)));
}
