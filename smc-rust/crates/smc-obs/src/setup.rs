//! Writes the OBS profile and scene collection SMC records with.
//!
//! Both are written completely before every start, so a fresh install, a moved folder, a changed
//! setting and a damaged file are all the same case. They have their own name: profiles made by
//! the Python app or by the user are never touched.

use std::path::Path;

use smc_core::config::Encoder;
use smc_core::replay::buffer_megabytes;
use smc_json::{to_string_pretty, Value};

/// OBS 33.0.1; OBS uses it to decide which old settings need converting.
const OBS_VERSION: i64 = 553_648_129;
/// The scene's name. The collection and profile use `EngineConfig::profile`.
pub const SCENE: &str = "SMC";
pub const DISPLAY: &str = "Display Capture";
/// The number of the game's picture in the scene; it lies over the display.
pub const GAME_ITEM: i64 = 2;
pub const MIC_INPUT: &str = "Mic/Aux";

#[derive(Clone, Debug, PartialEq)]
pub struct RecorderSetup {
    /// Where OBS writes. Must exist.
    pub output: std::path::PathBuf,
    /// Real size of the recorded monitor.
    pub screen: (u32, u32),
    /// OBS's name for that monitor; empty lets OBS pick.
    pub monitor_id: String,
    /// Video height wanted; the width follows the shape of the screen.
    pub height: u32,
    pub fps: u32,
    pub encoder: Encoder,
    pub mkv: bool,
    pub bitrate_kbps: u32,
    pub audio_kbps: u32,
    pub buffer_secs: u32,
    pub show_display: bool,
    pub show_game: bool,
    pub mic_noise_filter: bool,
}

impl RecorderSetup {
    /// Never larger than the screen, never stretched (ultrawide), always even.
    pub fn video_size(&self) -> (u32, u32) {
        let (sw, sh) = (self.screen.0.max(2), self.screen.1.max(2));
        let h = self.height.min(sh);
        ((h * sw / sh) & !1, h & !1)
    }

    pub fn write(&self, config_dir: &Path, name: &str, scenes: &Value) -> std::io::Result<()> {
        let basic = config_dir.join("basic");
        let profile = basic.join("profiles").join(name);
        std::fs::create_dir_all(&profile)?;
        std::fs::create_dir_all(basic.join("scenes"))?;
        std::fs::write(profile.join("basic.ini"), self.profile_ini(name))?;
        std::fs::write(profile.join("recordEncoder.json"), to_string_pretty(&self.encoder()))?;
        std::fs::write(basic.join("scenes").join(format!("{name}.json")), to_string_pretty(scenes))?;
        // Only for a fresh install: without these OBS opens its first-run wizard.
        for (file, text) in [("global.ini", GLOBAL_INI), ("user.ini", USER_INI)] {
            let p = config_dir.join(file);
            if !p.exists() {
                std::fs::write(p, text)?;
            }
        }
        Ok(())
    }

    fn profile_ini(&self, name: &str) -> String {
        let out = self.output.to_string_lossy().replace('\\', "/");
        let (w, h) = self.video_size();
        let (sw, sh) = self.screen;
        let secs = self.buffer_secs;
        let mb = buffer_megabytes(secs, self.bitrate_kbps);
        // OBS knows only a few usual rates by name and silently takes 30 for any other.
        let fps = if self.fps <= 60 { format!("FPSType=0\nFPSCommon={}", self.fps) } else { format!("FPSType=1\nFPSInt={}", self.fps) };
        let sound = self.audio_kbps;
        let encoder = match self.encoder {
            Encoder::Nvenc => "obs_nvenc_h264_tex",
            Encoder::Hevc => "obs_nvenc_hevc_tex",
            Encoder::Av1 => "obs_nvenc_av1_tex",
            Encoder::X264 => "obs_x264",
        };
        let kind = if self.mkv { "mkv" } else { "hybrid_mp4" };
        let buffer = format!("RecRB=true\nRecRBTime={secs}\nRecRBSize={mb}\nRecRBPrefix=Replay\n");
        let tracks: String = ["Game", "Discord", "Mic", "Other Apps"]
            .iter()
            .enumerate()
            .map(|(i, n)| format!("Track{0}Bitrate={sound}\nTrack{0}Name={n}\n", i + 1))
            .collect();
        format!(
            "[General]\nName={name}\n\n\
             [Output]\nMode=Advanced\nFilenameFormatting=%CCYY-%MM-%DD %hh-%mm-%ss\n\n\
             [SimpleOutput]\nFilePath={out}\nRecFormat2={kind}\nRecTracks=15\n{buffer}\n\
             [AdvOut]\nRecType=Standard\nRecFilePath={out}\nRecFormat2={kind}\nRecTracks=15\n\
             RecEncoder={encoder}\nRecAudioEncoder=ffmpeg_aac\n{buffer}{tracks}\n\
             [Video]\nBaseCX={sw}\nBaseCY={sh}\nOutputCX={w}\nOutputCY={h}\n{fps}\n\
             ScaleType=bicubic\nColorFormat=NV12\nColorSpace=709\nColorRange=Partial\n\n\
             [Audio]\nSampleRate=48000\nChannelSetup=Stereo\n",
        )
    }

    fn encoder(&self) -> Value {
        // A keyframe every second: that is how exactly a clip can be cut.
        let mut v = vec![
            ("rate_control", "CBR".into()),
            ("bitrate", Value::Int(i64::from(self.bitrate_kbps))),
            ("keyint_sec", Value::Int(1)),
        ];
        v.push(if self.encoder != Encoder::X264 { ("preset2", "p5".into()) } else { ("preset", "veryfast".into()) });
        obj(v)
    }

    /// Game over display, plus the four audio sources under the names `smc_audio::scene` knows.
    /// The caller gives those their type.
    pub fn scenes(&self, name: &str) -> Value {
        let audio = |n: &str, id: i64, track: i64| {
            let mut o = source(n, id, "wasapi_process_output_capture", obj(vec![]));
            set(&mut o, "mixers", Value::Int(1 << (track - 1)));
            o
        };
        let mut mic = audio(MIC_INPUT, 1, 3);
        let mut filter = source("SMC RNNoise", 2, "noise_suppress_filter_v2", obj(vec![("method", "rnnoise".into())]));
        set(&mut filter, "enabled", Value::Bool(self.mic_noise_filter));
        set(&mut mic, "filters", Value::Arr(vec![filter]));

        let display = obj(if self.monitor_id.is_empty() {
            vec![]
        } else {
            vec![("monitor_id", self.monitor_id.as_str().into())]
        });
        let game = obj(vec![("capture_mode", "any_fullscreen".into()), ("capture_cursor", Value::Bool(true))]);
        let items = [
            ("Display Capture", 6, self.show_display, true),
            ("Game Capture", 7, self.show_game, true),
            ("Game Audio", 3, true, false),
            ("Discord Audio", 4, true, false),
            ("Other Apps Audio", 5, true, false),
        ];
        let items = items.iter().enumerate().map(|(i, (n, id, on, picture))| self.item(i, n, *id, *on, *picture));
        let scene = obj(vec![("id_counter", Value::Int(10)), ("items", Value::Arr(items.collect()))]);
        obj(vec![
            ("name", name.into()),
            ("AuxAudioDevice1", mic),
            (
                "sources",
                Value::Arr(vec![
                    audio("Game Audio", 3, 1),
                    audio("Discord Audio", 4, 2),
                    audio("Other Apps Audio", 5, 4),
                    source("Display Capture", 6, "monitor_capture", display),
                    source("Game Capture", 7, "game_capture", game),
                    source(SCENE, 8, "scene", scene),
                ]),
            ),
            ("scene_order", Value::Arr(vec![obj(vec![("name", SCENE.into())])])),
            ("current_scene", SCENE.into()),
            ("current_program_scene", SCENE.into()),
            ("current_transition", "Fade".into()),
            ("transition_duration", Value::Int(300)),
            ("resolution", point(self.screen.0.into(), self.screen.1.into())),
            ("version", Value::Int(2)),
        ])
    }

    fn item(&self, index: usize, name: &str, id: i64, visible: bool, picture: bool) -> Value {
        let mut o = vec![
            ("name", name.into()),
            ("source_uuid", Value::from(uuid(id).as_str())),
            ("visible", Value::Bool(visible)),
            ("locked", Value::Bool(false)),
            ("id", Value::Int(index as i64 + 1)),
            ("pos", point(0.0, 0.0)),
            ("scale", point(1.0, 1.0)),
        ];
        if picture {
            o.extend([
                ("align", Value::Int(5)),
                ("bounds_type", Value::Int(2)), // fit inside, keep the shape
                ("bounds_align", Value::Int(0)), // centred
                ("bounds", point(self.screen.0.into(), self.screen.1.into())),
            ]);
        }
        obj(o)
    }
}

const GLOBAL_INI: &str =
    "[General]\nFirstRun=true\nEnableAutoUpdates=false\nLanguage=en-US\nConfirmOnExit=false\n";
const USER_INI: &str = "[General]\nFirstRun=true\nConfirmOnExit=false\nHotkeyFocusType=NeverDisableHotkeys\n\
    WarnedAboutHideOBSFromCapture=true\n\n[BasicWindow]\nPreviewEnabled=false\nSysTrayEnabled=false\n\
    SysTrayWhenStarted=false\nSysTrayMinimizeToTray=false\nWarnBeforeStoppingRecord=false\n";

fn obj(pairs: Vec<(&str, Value)>) -> Value {
    Value::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn point(x: f64, y: f64) -> Value {
    obj(vec![("x", Value::Float(x)), ("y", Value::Float(y))])
}

/// Sources only need to be distinct within this one file.
fn uuid(n: i64) -> String {
    format!("5c3c1e00-0000-4000-8000-{n:012x}")
}

fn source(name: &str, id: i64, kind: &str, settings: Value) -> Value {
    obj(vec![
        ("prev_ver", Value::Int(OBS_VERSION)),
        ("name", name.into()),
        ("uuid", uuid(id).as_str().into()),
        ("id", kind.into()),
        ("versioned_id", kind.into()),
        ("settings", settings),
        ("mixers", Value::Int(0)),
        ("volume", Value::Float(1.0)),
        ("enabled", Value::Bool(true)),
        ("muted", Value::Bool(false)),
    ])
}

fn set(v: &mut Value, key: &str, to: Value) {
    if let Value::Obj(o) = v {
        match o.iter_mut().find(|(k, _)| k == key) {
            Some(slot) => slot.1 = to,
            None => o.push((key.to_string(), to)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> RecorderSetup {
        RecorderSetup {
            output: "D:\\vd\\مقاطعي".into(),
            screen: (2560, 1440),
            monitor_id: "\\\\?\\DISPLAY#X".into(),
            height: 1080,
            fps: 60,
            encoder: Encoder::Nvenc,
            mkv: false,
            bitrate_kbps: 18000,
            audio_kbps: 256,
            buffer_secs: 61,
            show_display: true,
            show_game: false,
            mic_noise_filter: false,
        }
    }

    #[test]
    fn video_keeps_the_shape_of_the_screen() {
        let size = |screen, height| RecorderSetup { screen, height, ..setup() }.video_size();
        assert_eq!(size((2560, 1440), 1080), (1920, 1080));
        assert_eq!(size((3440, 1440), 1080), (2580, 1080));
        assert_eq!(size((1920, 1080), 1440), (1920, 1080), "never larger than the screen");
        assert_eq!(size((1366, 768), 720), (1280, 720));
    }

    #[test]
    fn profile_holds_every_choice() {
        let ini = setup().profile_ini("SMC");
        for line in [
            "Name=SMC", "RecFilePath=D:/vd/مقاطعي", "RecRBTime=61", "RecEncoder=obs_nvenc_h264_tex",
            "OutputCX=1920", "BaseCX=2560", "FPSCommon=60", "Track2Bitrate=256", "RecTracks=15", "Track4Name=Other Apps",
        ] {
            assert!(ini.lines().any(|l| l == line), "{line} missing in\n{ini}");
        }
        assert!(RecorderSetup { fps: 120, ..setup() }.profile_ini("SMC").contains("FPSType=1\nFPSInt=120\n"));
        assert!(RecorderSetup { encoder: Encoder::X264, ..setup() }.profile_ini("SMC").contains("RecEncoder=obs_x264\n"));
        let new = RecorderSetup { encoder: Encoder::Av1, mkv: true, ..setup() }.profile_ini("SMC");
        assert!(new.contains("RecEncoder=obs_nvenc_av1_tex\n") && new.matches("RecFormat2=mkv\n").count() == 2);
    }

    #[test]
    fn scene_items_point_at_existing_sources() {
        let doc = setup().scenes("SMC");
        let sources = doc.get("sources").and_then(Value::as_arr).unwrap();
        let field = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap().to_string();
        let items = sources.last().unwrap().get("settings").unwrap().get("items").and_then(Value::as_arr).unwrap();
        assert_eq!(items.len(), 5);
        for i in items {
            let s = sources.iter().find(|s| field(s, "uuid") == field(i, "source_uuid")).unwrap();
            assert_eq!(field(s, "name"), field(i, "name"));
        }
        let visible = |n: &str| items.iter().find(|i| field(i, "name") == n).unwrap().get("visible").unwrap().as_bool();
        assert_eq!((visible("Display Capture"), visible("Game Capture")), (Some(true), Some(false)));
    }
}
