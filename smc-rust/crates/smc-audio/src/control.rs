use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use smc_core::config::{default_audio_tracks, AudioTrack, Level, MicDevice, TrackKind};
use smc_json::{parse, Value};

/// Audio routers / mixers re-play the mic (and everything else) through their own sessions;
/// capturing them in "Other apps" would duplicate other tracks. Never capture these.
pub const DEFAULT_EXCLUDE_EXES: &[&str] = &[
    "steelseriessonar.exe", "steelseriesgg.exe", "steelseriesengine3core.exe",
    "steelseriesggclient.exe", "voicemeeter.exe", "voicemeeterpro.exe", "voicemeeter8x64.exe",
    "nahimic3.exe", "nahimicservice.exe", "audiodg.exe", "obs64.exe", "obs-browser-page.exe",
];

/// User exclusions + the built-in ones: trimmed, lower-cased, unique, sorted.
pub fn merged_excludes(user: &[String]) -> Vec<String> {
    let mut v: Vec<String> = user
        .iter()
        .map(|s| s.trim().to_lowercase())
        .chain(DEFAULT_EXCLUDE_EXES.iter().map(|s| s.to_string()))
        .filter(|s| !s.is_empty())
        .collect();
    v.sort();
    v.dedup();
    v
}

#[derive(Clone, Debug, PartialEq)]
pub struct ControlConfig {
    /// Executable name of the game ("" = none).
    pub game_exe: String,
    pub game_pid: u32,
    pub smc_pid: u32,
    pub mic: MicDevice,
    pub other_enabled: bool,
    pub exclude_exes: Vec<String>,
    pub discord_exes: Vec<String>,
    /// Track 1..=4 gains, 0..=4 (legacy OBS plugin format).
    pub gains: [f32; 4],
    pub mutes: [bool; 4],
    /// Ordered dynamic audio tracks used by SMC's own engine.
    pub tracks: Vec<AudioTrack>,
    /// True while Push-to-Talk is enabled and the key is not held.
    pub mic_ptt_muted: bool,
}

impl Default for ControlConfig {
    fn default() -> Self {
        ControlConfig {
            game_exe: String::new(),
            game_pid: 0,
            smc_pid: std::process::id(),
            mic: MicDevice::Default,
            other_enabled: true,
            exclude_exes: vec![],
            discord_exes: vec![],
            gains: [1.0; 4],
            mutes: [false; 4],
            tracks: default_audio_tracks(&[Level::default(); 4]),
            mic_ptt_muted: false,
        }
    }
}

impl ControlConfig {
    /// Effective linear gain (0.0..=1.0) for dynamic track `i`.
    pub fn track_gain(&self, i: usize) -> f32 {
        let Some(t) = self.tracks.get(i) else { return 0.0 };
        if t.muted || (t.kind == TrackKind::Mic && self.mic_ptt_muted) {
            0.0
        } else {
            t.percent.min(100) as f32 / 100.0
        }
    }

    /// Track metadata titles in recording order.
    pub fn track_titles(&self) -> Vec<String> {
        self.tracks.iter().map(|t| t.kind.file_title().to_string()).collect()
    }
}

fn file_name_only(p: &str) -> &str {
    p.rsplit(['\\', '/']).next().unwrap_or(p)
}

fn join(v: &[String]) -> String {
    v.iter().map(|x| x.trim().to_lowercase()).filter(|x| !x.is_empty()).collect::<Vec<_>>().join("|")
}

impl ControlConfig {
    /// The plugin's `key=value` file, UTF-8, one pair per line.
    pub fn render(&self) -> String {
        let mut l = vec![
            format!("game_exe={}", file_name_only(&self.game_exe)),
            format!("game_pid={}", self.game_pid),
            format!("smc_pid={}", self.smc_pid),
            format!("mic={}", self.mic.to_control()),
            format!("other_enabled={}", u8::from(self.other_enabled)),
        ];
        let ex = join(&self.exclude_exes);
        if !ex.is_empty() {
            l.push(format!("exclude_exes={ex}"));
        }
        let di = join(&self.discord_exes);
        if !di.is_empty() {
            l.push(format!("discord_exes={di}"));
        }
        for t in 0..4 {
            l.push(format!("gain{}={:.3}", t + 1, self.gains[t].clamp(0.0, 4.0)));
            l.push(format!("mute{}={}", t + 1, u8::from(self.mutes[t])));
        }
        l.join("\n") + "\n"
    }
}

/// Plugin health as published in `status.json`.
#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    /// The plugin has not refreshed the file recently (OBS closed or the plugin is stuck).
    pub stale: bool,
    pub raw: Value,
}

pub struct ControlChannel {
    dir: PathBuf,
    last_text: String,
}

impl ControlChannel {
    pub fn new(dir: impl Into<PathBuf>) -> ControlChannel {
        ControlChannel { dir: dir.into(), last_text: String::new() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Write `config.ini` only when its content changed. Atomic, so the plugin never reads half a file.
    /// Returns whether a write happened.
    pub fn write(&mut self, cfg: &ControlConfig) -> std::io::Result<bool> {
        let text = cfg.render();
        if text == self.last_text {
            return Ok(false);
        }
        fs::create_dir_all(&self.dir)?;
        let tmp = self.dir.join("config.ini.tmp");
        {
            let mut f = fs::File::create(&tmp)?;
            f.write_all(text.as_bytes())?;
            f.sync_all()?;
        }
        fs::rename(&tmp, self.dir.join("config.ini"))?;
        self.last_text = text;
        Ok(true)
    }

    pub fn read_status(&self, max_age_secs: u64) -> Option<Status> {
        let p = self.dir.join("status.json");
        let raw = parse(&fs::read_to_string(&p).ok()?).ok()?;
        let age = SystemTime::now().duration_since(fs::metadata(&p).ok()?.modified().ok()?).map(|d| d.as_secs()).unwrap_or(0);
        Some(Status { stale: age > max_age_secs, raw })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(n: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("smc_audio_{n}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn renders_the_format_the_plugin_reads() {
        let c = ControlConfig {
            game_exe: r"C:\Games\FiveM\FiveM_GTAProcess.exe".into(),
            game_pid: 42,
            smc_pid: 7,
            mic: MicDevice::Endpoint("{0.0.1.00000000}.{abc}".into()),
            exclude_exes: vec![" OBS64.exe ".into(), "".into()],
            gains: [1.0, 0.5, 9.0, 1.0],
            mutes: [false, true, false, false],
            ..ControlConfig::default()
        };
        assert_eq!(
            c.render(),
            "game_exe=FiveM_GTAProcess.exe\ngame_pid=42\nsmc_pid=7\nmic={0.0.1.00000000}.{abc}\nother_enabled=1\nexclude_exes=obs64.exe\n\
             gain1=1.000\nmute1=0\ngain2=0.500\nmute2=1\ngain3=4.000\nmute3=0\ngain4=1.000\nmute4=0\n"
        );
    }

    #[test]
    fn mic_choices_render() {
        let mut c = ControlConfig::default();
        assert!(c.render().contains("mic=default\n"));
        c.mic = MicDevice::Off;
        assert!(c.render().contains("mic=off\n"));
    }

    #[test]
    fn excludes_are_merged_unique_and_sorted() {
        let m = merged_excludes(&["  Foo.EXE".into(), "obs64.exe".into(), "".into()]);
        assert!(m.contains(&"foo.exe".to_string()));
        assert_eq!(m.iter().filter(|x| *x == "obs64.exe").count(), 1);
        let mut s = m.clone();
        s.sort();
        assert_eq!(m, s);
    }

    #[test]
    fn writes_only_when_something_changed() {
        let d = tmp("write");
        let mut ch = ControlChannel::new(&d);
        let mut c = ControlConfig::default();
        assert!(ch.write(&c).unwrap());
        assert!(!ch.write(&c).unwrap(), "identical content must not rewrite the file");
        c.gains[2] = 0.7;
        assert!(ch.write(&c).unwrap());
        assert!(fs::read_to_string(d.join("config.ini")).unwrap().contains("gain3=0.700"));
        assert!(!d.join("config.ini.tmp").exists());
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn reads_status_and_flags_stale() {
        let d = tmp("status");
        fs::create_dir_all(&d).unwrap();
        let ch = ControlChannel::new(&d);
        assert!(ch.read_status(5).is_none());
        fs::write(d.join("status.json"), r#"{"tracks":[{"level":0.2}]}"#).unwrap();
        let s = ch.read_status(5).unwrap();
        assert!(!s.stale);
        assert!(s.raw.get("tracks").is_some());
        assert!(ch.read_status(0).is_some());
        fs::write(d.join("status.json"), "{broken").unwrap();
        assert!(ch.read_status(5).is_none());
        let _ = fs::remove_dir_all(d);
    }
}
