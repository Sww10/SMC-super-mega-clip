//! `settings.json`, byte-compatible with the Python app: every key it knows is read and written
//! under the same name, and keys this version does not know are carried through untouched, so
//! the two apps can share one file while the rewrite is in progress.

use std::fs;
use std::path::{Path, PathBuf};

use smc_core::config::{
    default_audio_tracks, normalize_audio_tracks, AudioTrack, CaptureMode, Config, Custom, Encoder, Level, MicDevice,
    MicMode, TrackKind,
};
use smc_core::hotkey::find_clash;
use smc_core::replay::{self, Slot};
use smc_json::{parse, to_string_pretty, Value};

pub const SETTINGS_VERSION: i64 = 2;
pub const DEFAULT_UPDATE_URL: &str =
    "https://raw.githubusercontent.com/Sww10/SMC-super-mega-clip/main/version.json";

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub clips_dir: String,
    pub mpc_path: String,
    pub obs_path: String,
    pub obs_mode: String,
    pub obs_embedded_ws_port: i64,
    pub obs_ws_host: String,
    pub obs_ws_port: i64,
    pub obs_ws_password: String,
    pub setup_completed: bool,
    pub capture_mode: String,
    pub quality_preset: String,
    /// The numbers behind the quality "custom". New in this version.
    pub quality_custom: Custom,
    pub replay_seconds: i64,
    pub settings_version: i64,
    pub replay_slots: Vec<Slot>,
    pub mic_mode: String,
    pub hotkey_mic_ptt: String,
    pub hotkey_mic_mode: String,
    pub library_folders: Vec<String>,
    pub library_scan_on_start: bool,
    pub open_files_with_smc: bool,
    pub hotkey_overlay: String,
    pub hotkey_replay: String,
    pub hotkey_record: String,
    pub hotkey_replay_toggle: String,
    pub hotkey_marker: String,
    // New in this version.
    pub hotkey_last_clip: String,
    pub hotkey_copy_clip: String,
    pub hotkey_mic_mute: String,
    pub hotkey_follow_mouse: String,
    /// Dedicated second-monitor replay buffer toggle and save shortcut.
    pub second_monitor_replay: bool,
    pub second_monitor_seconds: i64,
    pub hotkey_second_monitor_save: String,
    pub hotkey_second_monitor_toggle: String,
    /// Screenshots: the whole screen, and a part the user chooses.
    pub hotkey_shot: String,
    pub hotkey_shot_area: String,
    pub hotkey_last_shot: String,
    pub hotkey_draw_shot: String,
    pub hotkey_to_phone: String,
    /// The most important keys are shown when a game starts.
    pub game_hello: bool,
    /// A new screenshot is also copied, ready to be sent.
    pub copy_shots: bool,
    /// What Print Screen and Win + Shift + S do, one of `WINDOWS_KEYS`.
    pub print_key: String,
    pub snip_key: String,
    /// Pictures of any kind on this PC belong to the page too.
    pub find_pictures: bool,
    /// Names in the Gallery the user moved to Desktop, and those SMC took for programs.
    pub not_games: Vec<String>,
    pub are_games: Vec<String>,
    pub auto_sort_by_game: bool,
    pub toast_notifications: bool,
    pub quiet_sound: bool,
    pub ui_sounds: bool,
    /// Clips play in the Gallery while the mouse rests on them. New in this version, like the next one.
    pub hover_preview: bool,
    /// Moving through a paused clip is heard.
    pub scrub_sound: bool,
    pub mpc_fullscreen: bool,
    pub follow_mouse_monitor: bool,
    pub track_pc_time: bool,
    pub clips_import_mode: String,
    pub imported_clips: Vec<String>,
    /// Pictures the user added, and folders of pictures. They stay where they are.
    pub added_pictures: Vec<String>,
    pub picture_folders: Vec<String>,
    pub gdrive_folder_name: String,
    pub gdrive_auto_upload: bool,
    pub gdrive_delete_after_upload: bool,
    pub gdrive_local_sync_dir: String,
    pub update_manifest_url: String,
    pub run_on_startup: bool,
    /// Start elevated so global shortcuts work inside games that run as administrator.
    pub run_as_admin: bool,
    /// 0: all on one page.
    pub clips_per_page: i64,
    pub favorites: Vec<String>,
    pub auto_cleanup_gb: f64,
    pub track_labels: Vec<(String, String)>,
    pub theme_id: String,
    pub mic_noise_suppression: bool,
    pub audio_mode: String,
    pub audio_mic_device: String,
    pub audio_game_exe: String,
    pub audio_exclude_exes: Vec<String>,
    /// Of the four legacy tracks: game, Discord, microphone, other programs.
    pub audio_levels: [Level; 4],
    /// Ordered recording audio tracks (built-in Mic/Game/Other + user-added app tracks).
    pub audio_tracks: Vec<AudioTrack>,
    /// Where "Share" sends clips. New in this version, like the next one.
    pub share_service: String,
    /// Address of the user's own Discord channel. Whoever has it can post there.
    pub discord_webhook: String,
    /// When SMC was first used, in seconds since 1970, and whether the user was asked how they like
    /// it. New in this version.
    pub first_use: i64,
    pub rated: bool,
    /// The folders of games that older versions had put in the Gallery are taken out.
    pub games_sorted_out: bool,
    /// Record with SMC's own engine; off: with OBS.
    pub own_engine: bool,
    /// How big the pictures on the Screenshots page are, 0 to 3.
    pub shot_size: i64,
    /// The user's own themes, each as its code.
    pub own_themes: Vec<String>,
    /// Colours for drawing, as "#RRGGBB".
    pub draw_colors: Vec<String>,
    /// The user's lists of clips: what each is called, and what is in it.
    pub lists: Vec<(String, Vec<String>)>,
    /// Those that stand in the menu of every clip.
    pub pinned_lists: Vec<String>,
    /// Deleted clips do not go to the Recycle Bin first.
    pub delete_forever: bool,
    /// Themes of other people the user took, each as "id|code".
    pub taken_themes: Vec<String>,
    /// The user's own themes everybody can see, each as "own id|id on the server".
    pub shared_themes: Vec<String>,
    /// How long a program may be used in a day: "name|minutes".
    pub app_limits: Vec<String>,
    /// Minutes at the PC after which SMC says it is time for a break; 0: never.
    pub rest_after: i64,
    /// The Sunday whose report was shown, as the number of the day.
    pub last_report: i64,
    /// Tells two votes for a theme apart; says nothing about who it is.
    pub voter: String,
    /// The receiving app on the phone, "192.168.1.5:5050"; clips go straight there.
    pub phone_app: String,
    /// Clips go there, and not to the page of SMC on the phone.
    pub phone_other: bool,
    /// What the address for the phone ends with, so that nobody else in the network finds it.
    pub phone_key: String,
    /// The phone may come in even when nothing is being sent; and Windows lets it through.
    pub phone_stays: bool,
    pub phone_allowed: bool,
    /// What is copied on this PC can be seen on the phone.
    pub phone_clip: bool,
    /// Keys this version does not know (kept so nothing is lost on save).
    pub extra: Vec<(String, Value)>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            clips_dir: String::new(),
            mpc_path: String::new(),
            obs_path: String::new(),
            obs_mode: "embedded".into(),
            obs_embedded_ws_port: 4456,
            obs_ws_host: "127.0.0.1".into(),
            obs_ws_port: 4455,
            obs_ws_password: String::new(),
            setup_completed: false,
            capture_mode: "auto".into(),
            quality_preset: "balanced".into(),
            quality_custom: Custom::default(),
            replay_seconds: 601,
            settings_version: SETTINGS_VERSION,
            replay_slots: replay::usual(),
            mic_mode: "always".into(),
            hotkey_mic_ptt: String::new(),
            hotkey_mic_mode: String::new(),
            library_folders: vec![],
            library_scan_on_start: true,
            open_files_with_smc: false,
            hotkey_overlay: "alt+z".into(),
            hotkey_replay: "alt+s".into(),
            hotkey_record: "alt+r".into(),
            hotkey_replay_toggle: String::new(),
            hotkey_marker: "alt+m".into(),
            hotkey_last_clip: String::new(),
            hotkey_copy_clip: String::new(),
            hotkey_mic_mute: String::new(),
            hotkey_follow_mouse: String::new(),
            second_monitor_replay: false,
            second_monitor_seconds: 60,
            hotkey_second_monitor_save: String::new(),
            hotkey_second_monitor_toggle: String::new(),
            hotkey_shot: "alt+x".into(),
            hotkey_shot_area: "alt+c".into(),
            hotkey_last_shot: String::new(),
            hotkey_draw_shot: String::new(),
            hotkey_to_phone: String::new(),
            game_hello: true,
            copy_shots: true,
            print_key: "area".into(),
            snip_key: "screen".into(),
            find_pictures: false,
            not_games: vec![],
            are_games: vec![],
            auto_sort_by_game: true,
            toast_notifications: true,
            quiet_sound: false,
            ui_sounds: true,
            hover_preview: true,
            scrub_sound: true,
            mpc_fullscreen: false,
            follow_mouse_monitor: false,
            track_pc_time: true,
            clips_import_mode: String::new(),
            imported_clips: vec![],
            added_pictures: vec![],
            picture_folders: vec![],
            gdrive_folder_name: "SMC".into(),
            gdrive_auto_upload: false,
            gdrive_delete_after_upload: false,
            gdrive_local_sync_dir: String::new(),
            update_manifest_url: DEFAULT_UPDATE_URL.into(),
            run_on_startup: false,
            run_as_admin: false,
            clips_per_page: 18,
            favorites: vec![],
            auto_cleanup_gb: 0.0,
            track_labels: vec![
                ("0".into(), "Game".into()),
                ("1".into(), "Discord".into()),
                ("2".into(), "Mic".into()),
                ("3".into(), "Other Apps".into()),
            ],
            theme_id: "cyber_neon".into(),
            mic_noise_suppression: false,
            audio_mode: "auto".into(),
            audio_mic_device: "default".into(),
            audio_game_exe: String::new(),
            audio_exclude_exes: vec![],
            audio_levels: [Level::default(); 4],
            audio_tracks: default_audio_tracks(&[Level::default(); 4]),
            share_service: "gofile".into(),
            discord_webhook: String::new(),
            first_use: 0,
            rated: false,
            games_sorted_out: false,
            own_engine: true,
            shot_size: 1,
            own_themes: vec![],
            draw_colors: vec![],
            lists: vec![],
            pinned_lists: vec![],
            shared_themes: vec![],
            app_limits: vec![],
            rest_after: 0,
            last_report: 0,
            phone_other: false,
            delete_forever: false,
            taken_themes: vec![],
            voter: String::new(),
            phone_app: String::new(),
            phone_key: String::new(),
            phone_stays: false,
            phone_allowed: false,
            phone_clip: false,
            extra: vec![],
        }
    }
}

// ------------------------------------------------------------------------- tolerant readers
// A wrong type in the file never aborts loading: that one field just keeps its default.

/// What Print Screen and Win + Shift + S can do: a part of the screen, all of it, or what Windows does with them.
pub const WINDOWS_KEYS: [&str; 3] = ["area", "screen", "windows"];

fn rd_str(o: &Value, k: &str, d: &mut String) {
    if let Some(s) = o.get(k).and_then(Value::as_str) {
        *d = s.to_string();
    }
}
fn rd_bool(o: &Value, k: &str, d: &mut bool) {
    if let Some(b) = o.get(k).and_then(Value::as_bool) {
        *d = b;
    }
}
fn rd_i64(o: &Value, k: &str, d: &mut i64) {
    if let Some(n) = o.get(k).and_then(Value::as_i64) {
        *d = n;
    }
}
fn rd_f64(o: &Value, k: &str, d: &mut f64) {
    if let Some(n) = o.get(k).and_then(Value::as_f64) {
        *d = n;
    }
}
fn rd_strs(o: &Value, k: &str, d: &mut Vec<String>) {
    if let Some(a) = o.get(k).and_then(Value::as_arr) {
        *d = a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect();
    }
}

fn strs(v: &[String]) -> Value {
    Value::Arr(v.iter().map(|s| Value::from(s.as_str())).collect())
}

const ENCODERS: [(&str, Encoder); 4] =
    [("h264", Encoder::Nvenc), ("hevc", Encoder::Hevc), ("av1", Encoder::Av1), ("processor", Encoder::X264)];

/// Every key written by `to_value`, in the order the Python app writes them.
const KNOWN: &[&str] = &[
    "clips_dir", "mpc_path", "obs_path", "obs_mode", "obs_embedded_ws_port", "obs_ws_host",
    "obs_ws_port", "obs_ws_password", "setup_completed", "capture_mode", "quality_preset", "quality_custom",
    "replay_seconds", "settings_version", "replay_slots", "mic_mode", "hotkey_mic_ptt",
    "hotkey_mic_mode", "library_folders", "library_scan_on_start", "open_files_with_smc",
    "hotkey_overlay", "hotkey_replay", "hotkey_record", "hotkey_replay_toggle", "hotkey_marker",
    "hotkey_last_clip", "hotkey_copy_clip", "hotkey_mic_mute", "hotkey_follow_mouse",
    "second_monitor_replay", "second_monitor_seconds", "hotkey_second_monitor_save", "hotkey_second_monitor_toggle",
    "hotkey_shot", "hotkey_shot_area",
    "hotkey_last_shot", "hotkey_draw_shot", "hotkey_to_phone", "game_hello", "copy_shots", "print_key", "snip_key", "find_pictures", "not_games", "are_games",
    "auto_sort_by_game", "toast_notifications", "quiet_sound", "ui_sounds", "hover_preview", "scrub_sound", "mpc_fullscreen",
    "follow_mouse_monitor", "track_pc_time", "clips_import_mode", "imported_clips", "added_pictures", "picture_folders",
    "gdrive_folder_name", "gdrive_auto_upload", "gdrive_delete_after_upload",
    "gdrive_local_sync_dir", "update_manifest_url", "run_on_startup", "run_as_admin", "clips_per_page",
    "favorites", "auto_cleanup_gb", "track_labels", "theme_id", "mic_noise_suppression",
    "audio_mode", "audio_mic_device", "audio_game_exe", "audio_exclude_exes",
    "audio_levels", "audio_tracks", "share_service", "discord_webhook", "first_use", "rated", "games_sorted_out", "own_engine", "shot_size",
    "own_themes", "draw_colors", "lists", "delete_forever", "taken_themes", "voter", "phone_app", "phone_key", "phone_stays", "phone_allowed",
    "pinned_lists", "shared_themes", "app_limits", "rest_after", "last_report", "phone_other", "phone_clip",
];

impl Settings {
    /// Build settings from parsed JSON; unknown / mistyped fields are tolerated. Applies the same
    /// one-time migration the Python app did for files older than version 2.
    pub fn from_value(root: &Value) -> Settings {
        let mut s = Settings::default();
        if root.as_obj().is_none() {
            return s;
        }
        let was_ver = root.get("settings_version").and_then(Value::as_i64).unwrap_or(0);

        rd_str(root, "clips_dir", &mut s.clips_dir);
        rd_str(root, "mpc_path", &mut s.mpc_path);
        rd_str(root, "obs_path", &mut s.obs_path);
        rd_str(root, "obs_mode", &mut s.obs_mode);
        rd_i64(root, "obs_embedded_ws_port", &mut s.obs_embedded_ws_port);
        rd_str(root, "obs_ws_host", &mut s.obs_ws_host);
        rd_i64(root, "obs_ws_port", &mut s.obs_ws_port);
        rd_str(root, "obs_ws_password", &mut s.obs_ws_password);
        rd_bool(root, "setup_completed", &mut s.setup_completed);
        rd_str(root, "capture_mode", &mut s.capture_mode);
        rd_str(root, "quality_preset", &mut s.quality_preset);
        rd_i64(root, "replay_seconds", &mut s.replay_seconds);
        rd_str(root, "mic_mode", &mut s.mic_mode);
        rd_str(root, "hotkey_mic_ptt", &mut s.hotkey_mic_ptt);
        rd_str(root, "hotkey_mic_mode", &mut s.hotkey_mic_mode);
        rd_strs(root, "library_folders", &mut s.library_folders);
        rd_bool(root, "library_scan_on_start", &mut s.library_scan_on_start);
        rd_bool(root, "open_files_with_smc", &mut s.open_files_with_smc);
        rd_str(root, "hotkey_overlay", &mut s.hotkey_overlay);
        rd_str(root, "hotkey_replay", &mut s.hotkey_replay);
        rd_str(root, "hotkey_record", &mut s.hotkey_record);
        rd_str(root, "hotkey_replay_toggle", &mut s.hotkey_replay_toggle);
        rd_str(root, "hotkey_marker", &mut s.hotkey_marker);
        rd_str(root, "hotkey_last_clip", &mut s.hotkey_last_clip);
        rd_str(root, "hotkey_copy_clip", &mut s.hotkey_copy_clip);
        rd_str(root, "hotkey_mic_mute", &mut s.hotkey_mic_mute);
        rd_str(root, "hotkey_follow_mouse", &mut s.hotkey_follow_mouse);
        rd_bool(root, "second_monitor_replay", &mut s.second_monitor_replay);
        rd_i64(root, "second_monitor_seconds", &mut s.second_monitor_seconds);
        s.second_monitor_seconds = s.second_monitor_seconds.clamp(5, 3600);
        rd_str(root, "hotkey_second_monitor_save", &mut s.hotkey_second_monitor_save);
        rd_str(root, "hotkey_second_monitor_toggle", &mut s.hotkey_second_monitor_toggle);
        rd_str(root, "hotkey_shot", &mut s.hotkey_shot);
        rd_str(root, "hotkey_shot_area", &mut s.hotkey_shot_area);
        rd_str(root, "hotkey_last_shot", &mut s.hotkey_last_shot);
        rd_str(root, "hotkey_draw_shot", &mut s.hotkey_draw_shot);
        rd_str(root, "hotkey_to_phone", &mut s.hotkey_to_phone);
        rd_bool(root, "game_hello", &mut s.game_hello);
        rd_bool(root, "copy_shots", &mut s.copy_shots);
        for (key, to) in [("print_key", &mut s.print_key), ("snip_key", &mut s.snip_key)] {
            let mut read = to.clone();
            rd_str(root, key, &mut read);
            if WINDOWS_KEYS.contains(&read.as_str()) {
                *to = read;
            }
        }
        rd_bool(root, "find_pictures", &mut s.find_pictures);
        rd_strs(root, "not_games", &mut s.not_games);
        rd_strs(root, "are_games", &mut s.are_games);
        rd_bool(root, "auto_sort_by_game", &mut s.auto_sort_by_game);
        rd_bool(root, "toast_notifications", &mut s.toast_notifications);
        rd_bool(root, "quiet_sound", &mut s.quiet_sound);
        rd_bool(root, "ui_sounds", &mut s.ui_sounds);
        rd_bool(root, "hover_preview", &mut s.hover_preview);
        rd_bool(root, "scrub_sound", &mut s.scrub_sound);
        rd_bool(root, "mpc_fullscreen", &mut s.mpc_fullscreen);
        rd_bool(root, "follow_mouse_monitor", &mut s.follow_mouse_monitor);
        rd_bool(root, "track_pc_time", &mut s.track_pc_time);
        rd_str(root, "clips_import_mode", &mut s.clips_import_mode);
        rd_strs(root, "imported_clips", &mut s.imported_clips);
        rd_strs(root, "added_pictures", &mut s.added_pictures);
        rd_strs(root, "picture_folders", &mut s.picture_folders);
        rd_str(root, "gdrive_folder_name", &mut s.gdrive_folder_name);
        rd_bool(root, "gdrive_auto_upload", &mut s.gdrive_auto_upload);
        rd_bool(root, "gdrive_delete_after_upload", &mut s.gdrive_delete_after_upload);
        rd_str(root, "gdrive_local_sync_dir", &mut s.gdrive_local_sync_dir);
        rd_str(root, "update_manifest_url", &mut s.update_manifest_url);
        rd_bool(root, "run_on_startup", &mut s.run_on_startup);
        rd_bool(root, "run_as_admin", &mut s.run_as_admin);
        rd_i64(root, "clips_per_page", &mut s.clips_per_page);
        rd_strs(root, "favorites", &mut s.favorites);
        rd_f64(root, "auto_cleanup_gb", &mut s.auto_cleanup_gb);
        rd_str(root, "theme_id", &mut s.theme_id);
        rd_bool(root, "mic_noise_suppression", &mut s.mic_noise_suppression);
        rd_str(root, "audio_mode", &mut s.audio_mode);
        rd_str(root, "audio_mic_device", &mut s.audio_mic_device);
        rd_str(root, "audio_game_exe", &mut s.audio_game_exe);
        rd_strs(root, "audio_exclude_exes", &mut s.audio_exclude_exes);
        rd_str(root, "share_service", &mut s.share_service);
        rd_str(root, "discord_webhook", &mut s.discord_webhook);
        rd_i64(root, "first_use", &mut s.first_use);
        rd_bool(root, "games_sorted_out", &mut s.games_sorted_out);
        rd_bool(root, "own_engine", &mut s.own_engine);
        rd_i64(root, "shot_size", &mut s.shot_size);
        rd_strs(root, "own_themes", &mut s.own_themes);
        rd_strs(root, "draw_colors", &mut s.draw_colors);
        rd_bool(root, "delete_forever", &mut s.delete_forever);
        rd_strs(root, "taken_themes", &mut s.taken_themes);
        rd_str(root, "voter", &mut s.voter);
        rd_str(root, "phone_app", &mut s.phone_app);
        for l in root.get("lists").and_then(Value::as_arr).unwrap_or_default() {
            let mut one = (String::new(), vec![]);
            rd_str(l, "name", &mut one.0);
            rd_strs(l, "clips", &mut one.1);
            if !one.0.trim().is_empty() {
                s.lists.push(one);
            }
        }
        rd_strs(root, "pinned_lists", &mut s.pinned_lists);
        rd_strs(root, "shared_themes", &mut s.shared_themes);
        rd_strs(root, "app_limits", &mut s.app_limits);
        rd_i64(root, "rest_after", &mut s.rest_after);
        rd_i64(root, "last_report", &mut s.last_report);
        rd_bool(root, "phone_other", &mut s.phone_other);
        rd_str(root, "phone_key", &mut s.phone_key);
        rd_bool(root, "phone_stays", &mut s.phone_stays);
        rd_bool(root, "phone_allowed", &mut s.phone_allowed);
        rd_bool(root, "phone_clip", &mut s.phone_clip);
        rd_bool(root, "rated", &mut s.rated);
        if let Some(v) = root.get("quality_custom") {
            let n = |k: &str, usual: u32| v.get(k).and_then(Value::as_i64).and_then(|n| n.try_into().ok()).unwrap_or(usual);
            let c = Custom::default();
            // Beta 6 only knew "nvidia" or not.
            let usual = if v.get("nvidia").and_then(Value::as_bool) == Some(false) { Encoder::X264 } else { c.encoder };
            let name = v.get("encoder").and_then(Value::as_str).unwrap_or_default();
            s.quality_custom = Custom {
                height: n("height", c.height),
                fps: n("fps", c.fps),
                encoder: ENCODERS.iter().find(|e| e.0 == name).map_or(usual, |e| e.1),
                bitrate_kbps: n("bitrate_kbps", c.bitrate_kbps),
                audio_kbps: n("audio_kbps", c.audio_kbps),
                mkv: v.get("mkv").and_then(Value::as_bool).unwrap_or(false),
            }
            .sanitize();
        }
        let levels = root.get("audio_levels").and_then(Value::as_arr).unwrap_or_default();
        for (to, v) in s.audio_levels.iter_mut().zip(levels) {
            let percent = v.get("percent").and_then(Value::as_i64).unwrap_or(100).clamp(0, 100) as u32;
            *to = Level { percent, muted: v.get("muted").and_then(Value::as_bool).unwrap_or(false) };
        }
        s.audio_tracks = match root.get("audio_tracks").and_then(Value::as_arr) {
            Some(arr) => {
                let parsed: Vec<AudioTrack> = arr
                    .iter()
                    .filter_map(|v| {
                        let kind = match v.get("kind").and_then(Value::as_str)? {
                            "game" => TrackKind::Game,
                            "mic" => TrackKind::Mic,
                            "other" => TrackKind::Other,
                            "app" => TrackKind::App {
                                exe: v.get("exe").and_then(Value::as_str).unwrap_or("").to_string(),
                                name: v.get("name").and_then(Value::as_str).unwrap_or("").to_string(),
                                path: v.get("path").and_then(Value::as_str).unwrap_or("").to_string(),
                            },
                            _ => return None,
                        };
                        let percent = v.get("percent").and_then(Value::as_i64).unwrap_or(100).clamp(0, 100) as u32;
                        let muted = v.get("muted").and_then(Value::as_bool).unwrap_or(false);
                        Some(AudioTrack { kind, percent, muted })
                    })
                    .collect();
                normalize_audio_tracks(parsed, &s.audio_levels)
            }
            None => default_audio_tracks(&s.audio_levels),
        };

        if let Some(o) = root.get("track_labels").and_then(Value::as_obj) {
            s.track_labels = o
                .iter()
                .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string())))
                .collect();
        }
        if let Some(a) = root.get("replay_slots").and_then(Value::as_arr) {
            s.replay_slots = a
                .iter()
                .filter(|x| x.as_obj().is_some())
                .map(|x| Slot {
                    seconds: x.get("seconds").and_then(Value::as_i64).unwrap_or(60).clamp(0, u32::MAX as i64) as u32,
                    hotkey: x.get("hotkey").and_then(Value::as_str).unwrap_or("").to_string(),
                    enabled: x.get("enabled").and_then(Value::as_bool).unwrap_or(true),
                    primary: x.get("primary").and_then(Value::as_bool).unwrap_or(false),
                })
                .collect();
        }
        s.settings_version = was_ver;

        // one-time migration to v2 defaults (identical to the Python app)
        if was_ver < 2 {
            s.mic_noise_suppression = false;
            s.quality_preset = "balanced".into();
            let hk = if s.hotkey_replay.trim().is_empty() { "alt+s".to_string() } else { s.hotkey_replay.trim().to_lowercase() };
            let secs = if s.replay_seconds > 0 { s.replay_seconds } else { 60 };
            s.replay_slots = vec![Slot { seconds: secs.max(10) as u32, hotkey: hk, enabled: true, primary: true }];
            s.settings_version = SETTINGS_VERSION;
        }
        s.replay_slots = replay::normalize(std::mem::take(&mut s.replay_slots));
        // A file from before screenshots: their usual keys must not take over what the user chose.
        let taken: Vec<String> = [
            &s.hotkey_overlay, &s.hotkey_record, &s.hotkey_replay_toggle, &s.hotkey_marker, &s.hotkey_last_clip,
            &s.hotkey_copy_clip, &s.hotkey_mic_mute, &s.hotkey_follow_mouse, &s.hotkey_mic_ptt, &s.hotkey_mic_mode,
        ].into_iter().chain(s.replay_slots.iter().map(|x| &x.hotkey)).cloned().collect();
        let others: Vec<(&str, &str)> = taken.iter().map(|k| ("", k.as_str())).collect();
        for (key, keys) in [("hotkey_shot", &mut s.hotkey_shot), ("hotkey_shot_area", &mut s.hotkey_shot_area)] {
            if root.get(key).is_none() && find_clash(&others, keys).is_some() {
                keys.clear();
            }
        }
        if s.mic_mode != "always" && s.mic_mode != "ptt" {
            s.mic_mode = "always".into();
        }
        if !matches!(s.capture_mode.as_str(), "auto" | "screen" | "game") {
            s.capture_mode = "auto".into();
        }
        if s.update_manifest_url.trim().is_empty() {
            s.update_manifest_url = DEFAULT_UPDATE_URL.into();
        }
        if s.obs_embedded_ws_port == 0 {
            s.obs_embedded_ws_port = 4456;
        }
        if s.clips_per_page != 0 {
            s.clips_per_page = s.clips_per_page.clamp(6, 200);
        }

        if let Some(o) = root.as_obj() {
            s.extra = o.iter().filter(|(k, _)| !KNOWN.contains(&k.as_str())).cloned().collect();
        }
        s
    }

    pub fn to_value(&self) -> Value {
        let slots = Value::Arr(
            self.replay_slots
                .iter()
                .map(|x| {
                    Value::Obj(vec![
                        ("seconds".into(), Value::Int(x.seconds as i64)),
                        ("hotkey".into(), Value::from(x.hotkey.as_str())),
                        ("enabled".into(), Value::Bool(x.enabled)),
                        ("primary".into(), Value::Bool(x.primary)),
                    ])
                })
                .collect(),
        );
        let st = |s: &str| Value::from(s);
        let mut o: Vec<(String, Value)> = vec![
            ("clips_dir".into(), st(&self.clips_dir)),
            ("mpc_path".into(), st(&self.mpc_path)),
            ("obs_path".into(), st(&self.obs_path)),
            ("obs_mode".into(), st(&self.obs_mode)),
            ("obs_embedded_ws_port".into(), Value::Int(self.obs_embedded_ws_port)),
            ("obs_ws_host".into(), st(&self.obs_ws_host)),
            ("obs_ws_port".into(), Value::Int(self.obs_ws_port)),
            ("obs_ws_password".into(), st(&self.obs_ws_password)),
            ("setup_completed".into(), Value::Bool(self.setup_completed)),
            ("capture_mode".into(), st(&self.capture_mode)),
            ("quality_preset".into(), st(&self.quality_preset)),
            (
                "quality_custom".into(),
                Value::Obj(vec![
                    ("height".into(), Value::Int(self.quality_custom.height.into())),
                    ("fps".into(), Value::Int(self.quality_custom.fps.into())),
                    (
                        "encoder".into(),
                        st(ENCODERS.iter().find(|e| e.1 == self.quality_custom.encoder).map_or("", |e| e.0)),
                    ),
                    ("mkv".into(), Value::Bool(self.quality_custom.mkv)),
                    ("bitrate_kbps".into(), Value::Int(self.quality_custom.bitrate_kbps.into())),
                    ("audio_kbps".into(), Value::Int(self.quality_custom.audio_kbps.into())),
                ]),
            ),
            ("replay_seconds".into(), Value::Int(self.replay_seconds)),
            ("settings_version".into(), Value::Int(self.settings_version)),
            ("replay_slots".into(), slots),
            ("mic_mode".into(), st(&self.mic_mode)),
            ("hotkey_mic_ptt".into(), st(&self.hotkey_mic_ptt)),
            ("hotkey_mic_mode".into(), st(&self.hotkey_mic_mode)),
            ("library_folders".into(), strs(&self.library_folders)),
            ("library_scan_on_start".into(), Value::Bool(self.library_scan_on_start)),
            ("open_files_with_smc".into(), Value::Bool(self.open_files_with_smc)),
            ("hotkey_overlay".into(), st(&self.hotkey_overlay)),
            ("hotkey_replay".into(), st(&self.hotkey_replay)),
            ("hotkey_record".into(), st(&self.hotkey_record)),
            ("hotkey_replay_toggle".into(), st(&self.hotkey_replay_toggle)),
            ("hotkey_marker".into(), st(&self.hotkey_marker)),
            ("hotkey_last_clip".into(), st(&self.hotkey_last_clip)),
            ("hotkey_copy_clip".into(), st(&self.hotkey_copy_clip)),
            ("hotkey_mic_mute".into(), st(&self.hotkey_mic_mute)),
            ("hotkey_follow_mouse".into(), st(&self.hotkey_follow_mouse)),
            ("second_monitor_replay".into(), Value::Bool(self.second_monitor_replay)),
            ("second_monitor_seconds".into(), Value::Int(self.second_monitor_seconds)),
            ("hotkey_second_monitor_save".into(), st(&self.hotkey_second_monitor_save)),
            ("hotkey_second_monitor_toggle".into(), st(&self.hotkey_second_monitor_toggle)),
            ("hotkey_shot".into(), st(&self.hotkey_shot)),
            ("hotkey_shot_area".into(), st(&self.hotkey_shot_area)),
            ("hotkey_last_shot".into(), st(&self.hotkey_last_shot)),
            ("hotkey_draw_shot".into(), st(&self.hotkey_draw_shot)),
            ("hotkey_to_phone".into(), st(&self.hotkey_to_phone)),
            ("game_hello".into(), Value::Bool(self.game_hello)),
            ("copy_shots".into(), Value::Bool(self.copy_shots)),
            ("print_key".into(), st(&self.print_key)),
            ("snip_key".into(), st(&self.snip_key)),
            ("find_pictures".into(), Value::Bool(self.find_pictures)),
            ("not_games".into(), strs(&self.not_games)),
            ("are_games".into(), strs(&self.are_games)),
            ("auto_sort_by_game".into(), Value::Bool(self.auto_sort_by_game)),
            ("toast_notifications".into(), Value::Bool(self.toast_notifications)),
            ("quiet_sound".into(), Value::Bool(self.quiet_sound)),
            ("ui_sounds".into(), Value::Bool(self.ui_sounds)),
            ("hover_preview".into(), Value::Bool(self.hover_preview)),
            ("scrub_sound".into(), Value::Bool(self.scrub_sound)),
            ("mpc_fullscreen".into(), Value::Bool(self.mpc_fullscreen)),
            ("follow_mouse_monitor".into(), Value::Bool(self.follow_mouse_monitor)),
            ("track_pc_time".into(), Value::Bool(self.track_pc_time)),
            ("clips_import_mode".into(), st(&self.clips_import_mode)),
            ("imported_clips".into(), strs(&self.imported_clips)),
            ("added_pictures".into(), strs(&self.added_pictures)),
            ("picture_folders".into(), strs(&self.picture_folders)),
            ("gdrive_folder_name".into(), st(&self.gdrive_folder_name)),
            ("gdrive_auto_upload".into(), Value::Bool(self.gdrive_auto_upload)),
            ("gdrive_delete_after_upload".into(), Value::Bool(self.gdrive_delete_after_upload)),
            ("gdrive_local_sync_dir".into(), st(&self.gdrive_local_sync_dir)),
            ("update_manifest_url".into(), st(&self.update_manifest_url)),
            ("run_on_startup".into(), Value::Bool(self.run_on_startup)),
            ("run_as_admin".into(), Value::Bool(self.run_as_admin)),
            ("clips_per_page".into(), Value::Int(self.clips_per_page)),
            ("favorites".into(), strs(&self.favorites)),
            ("auto_cleanup_gb".into(), Value::Float(self.auto_cleanup_gb)),
            (
                "track_labels".into(),
                Value::Obj(self.track_labels.iter().map(|(k, v)| (k.clone(), st(v))).collect()),
            ),
            ("theme_id".into(), st(&self.theme_id)),
            ("mic_noise_suppression".into(), Value::Bool(self.mic_noise_suppression)),
            ("audio_mode".into(), st(&self.audio_mode)),
            ("audio_mic_device".into(), st(&self.audio_mic_device)),
            ("audio_game_exe".into(), st(&self.audio_game_exe)),
            ("audio_exclude_exes".into(), strs(&self.audio_exclude_exes)),
            ("share_service".into(), st(&self.share_service)),
            ("discord_webhook".into(), st(&self.discord_webhook)),
            ("first_use".into(), Value::Int(self.first_use)),
            ("games_sorted_out".into(), Value::Bool(self.games_sorted_out)),
            ("own_engine".into(), Value::Bool(self.own_engine)),
            ("shot_size".into(), Value::Int(self.shot_size)),
            ("own_themes".into(), strs(&self.own_themes)),
            ("draw_colors".into(), strs(&self.draw_colors)),
            (
                "lists".into(),
                Value::Arr(self.lists.iter().map(|(n, c)| Value::Obj(vec![("name".into(), st(n)), ("clips".into(), strs(c))])).collect()),
            ),
            ("delete_forever".into(), Value::Bool(self.delete_forever)),
            ("taken_themes".into(), strs(&self.taken_themes)),
            ("voter".into(), st(&self.voter)),
            ("phone_app".into(), st(&self.phone_app)),
            ("pinned_lists".into(), strs(&self.pinned_lists)),
            ("shared_themes".into(), strs(&self.shared_themes)),
            ("app_limits".into(), strs(&self.app_limits)),
            ("rest_after".into(), Value::Int(self.rest_after)),
            ("last_report".into(), Value::Int(self.last_report)),
            ("phone_other".into(), Value::Bool(self.phone_other)),
            ("phone_key".into(), st(&self.phone_key)),
            ("phone_stays".into(), Value::Bool(self.phone_stays)),
            ("phone_allowed".into(), Value::Bool(self.phone_allowed)),
            ("phone_clip".into(), Value::Bool(self.phone_clip)),
            ("rated".into(), Value::Bool(self.rated)),
            (
                "audio_levels".into(),
                Value::Arr(self.legacy_audio_levels().iter().map(|l| {
                    Value::Obj(vec![
                        ("percent".into(), Value::Int(l.percent.into())),
                        ("muted".into(), Value::Bool(l.muted)),
                    ])
                }).collect()),
            ),
            (
                "audio_tracks".into(),
                Value::Arr(self.audio_tracks.iter().map(|t| {
                    let mut fields = match &t.kind {
                        TrackKind::Game => vec![("kind".into(), st("game"))],
                        TrackKind::Mic => vec![("kind".into(), st("mic"))],
                        TrackKind::Other => vec![("kind".into(), st("other"))],
                        TrackKind::App { exe, name, path } => vec![
                            ("kind".into(), st("app")),
                            ("exe".into(), st(exe)),
                            ("name".into(), st(name)),
                            ("path".into(), st(path)),
                        ],
                    };
                    fields.push(("percent".into(), Value::Int(t.percent.min(100).into())));
                    fields.push(("muted".into(), Value::Bool(t.muted)));
                    Value::Obj(fields)
                }).collect()),
            ),
        ];
        o.extend(self.extra.iter().cloned());
        Value::Obj(o)
    }

    /// Current built-in levels mapped to the legacy 4-slot layout `[Game, Discord, Mic, Other]` for OBS/migration compatibility.
    pub fn legacy_audio_levels(&self) -> [Level; 4] {
        let mut out = self.audio_levels;
        for t in &self.audio_tracks {
            match t.kind {
                TrackKind::Game => out[0] = t.level(),
                TrackKind::Mic => out[2] = t.level(),
                TrackKind::Other => out[3] = t.level(),
                TrackKind::App { .. } => {}
            }
        }
        out
    }

    pub fn mic_track(&self) -> Option<&AudioTrack> {
        self.audio_tracks.iter().find(|t| t.kind == TrackKind::Mic)
    }

    pub fn mic_track_mut(&mut self) -> Option<&mut AudioTrack> {
        self.audio_tracks.iter_mut().find(|t| t.kind == TrackKind::Mic)
    }

    /// The slice of settings the pure rules in `smc-core` care about.
    pub fn core_config(&self) -> Config {
        Config {
            theme_id: self.theme_id.clone(),
            quality: self.quality_preset.clone(),
            custom: self.quality_custom,
            capture: match self.capture_mode.as_str() {
                "screen" => CaptureMode::Screen,
                "game" => CaptureMode::Game,
                _ => CaptureMode::Auto,
            },
            follow_mouse_monitor: self.follow_mouse_monitor,
            mic_mode: if self.mic_mode == "ptt" { MicMode::PushToTalk } else { MicMode::Always },
            mic_device: MicDevice::from_control(&self.audio_mic_device),
            hotkey_record: self.hotkey_record.clone(),
            hotkey_mic_ptt: self.hotkey_mic_ptt.clone(),
            slots: self.replay_slots.clone(),
            auto_sort_by_game: self.auto_sort_by_game,
            ui_sounds: self.ui_sounds,
            run_on_startup: self.run_on_startup,
            setup_completed: self.setup_completed,
        }
        .sanitize()
    }

    /// Write edited core values back.
    pub fn apply_core_config(&mut self, c: &Config) {
        self.theme_id = c.theme_id.clone();
        self.quality_preset = c.quality.clone();
        self.quality_custom = c.custom;
        self.capture_mode = match c.capture {
            CaptureMode::Auto => "auto",
            CaptureMode::Screen => "screen",
            CaptureMode::Game => "game",
        }
        .into();
        self.follow_mouse_monitor = c.follow_mouse_monitor;
        self.mic_mode = if c.mic_mode == MicMode::PushToTalk { "ptt" } else { "always" }.into();
        self.audio_mic_device = c.mic_device.to_control();
        self.hotkey_record = c.hotkey_record.clone();
        self.hotkey_mic_ptt = c.hotkey_mic_ptt.clone();
        self.replay_slots = replay::normalize(c.slots.clone());
        self.replay_seconds = replay::buffer_seconds(&self.replay_slots) as i64;
        self.auto_sort_by_game = c.auto_sort_by_game;
        self.ui_sounds = c.ui_sounds;
        self.run_on_startup = c.run_on_startup;
        self.setup_completed = c.setup_completed;
    }
}

// ----------------------------------------------------------------------------------- files

#[derive(Debug)]
pub struct LoadOutcome {
    pub settings: Settings,
    /// true when the file existed but was unreadable; it was copied to `settings.json.bad`.
    pub recovered: bool,
}

/// Load settings. Missing file -> defaults. Corrupt file -> defaults, original kept as `.bad`.
pub fn load(path: &Path) -> LoadOutcome {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(_) => {
            let missing = !path.exists();
            if !missing {
                let _ = fs::copy(path, bad_path(path));
            }
            return LoadOutcome { settings: Settings::default(), recovered: !missing };
        }
    };
    match parse(&text) {
        Ok(v) if v.as_obj().is_some() => LoadOutcome { settings: Settings::from_value(&v), recovered: false },
        _ => {
            let _ = fs::copy(path, bad_path(path));
            LoadOutcome { settings: Settings::default(), recovered: true }
        }
    }
}

fn bad_path(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(".bad");
    PathBuf::from(s)
}

pub fn save(path: &Path, settings: &Settings) -> std::io::Result<()> {
    crate::write_whole(path, &to_string_pretty(&settings.to_value()))
}

impl Settings {
    pub fn load(path: &Path) -> LoadOutcome {
        load(path)
    }
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        save(path, self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keys_of_windows_keep_a_choice_that_exists() {
        let read = |t: &str| Settings::from_value(&parse(t).unwrap());
        let s = read(r#"{"print_key": "windows", "snip_key": "nonsense"}"#);
        assert_eq!((s.print_key.as_str(), s.snip_key.as_str()), ("windows", "screen"));
        assert_eq!(Settings::from_value(&s.to_value()).print_key, "windows");
    }

    #[test]
    fn new_shortcuts_do_not_take_keys_the_user_chose() {
        let read = |t: &str| Settings::from_value(&parse(t).unwrap());
        let s = read(r#"{"settings_version": 2, "hotkey_marker": "alt+x"}"#);
        assert_eq!((s.hotkey_marker.as_str(), s.hotkey_shot.as_str(), s.hotkey_shot_area.as_str()), ("alt+x", "", "alt+c"));
        let s = read(r#"{"settings_version": 2, "hotkey_shot": "f9", "hotkey_shot_area": ""}"#);
        assert_eq!((s.hotkey_shot.as_str(), s.hotkey_shot_area.as_str()), ("f9", ""));
    }

    fn tmpdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("smc_store_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    // a settings.json as the Python app (v2.1.7) writes it
    const PY_FILE: &str = r#"{
  "clips_dir": "C:\\Users\\player\\Videos\\SMC",
  "obs_mode": "embedded",
  "setup_completed": true,
  "capture_mode": "game",
  "quality_preset": "high",
  "replay_seconds": 601,
  "settings_version": 2,
  "replay_slots": [
    {"seconds": 60, "hotkey": "alt+s", "enabled": true, "primary": false},
    {"seconds": 600, "hotkey": "alt+d", "enabled": true, "primary": true}
  ],
  "mic_mode": "ptt",
  "hotkey_mic_ptt": "mouse4",
  "favorites": ["a.mkv", "المقطع.mkv"],
  "track_labels": {"0": "Game", "1": "Discord", "2": "Mic", "3": "Other Apps"},
  "theme_id": "matcha",
  "audio_mic_device": "{0.0.1.00000000}.{abc}",
  "some_future_key": {"x": [1, 2]}
}"#;

    #[test]
    fn reads_a_python_file() {
        let s = Settings::from_value(&parse(PY_FILE).unwrap());
        assert_eq!(s.clips_dir, r"C:\Users\player\Videos\SMC");
        assert!(s.setup_completed);
        assert_eq!(s.capture_mode, "game");
        assert_eq!(s.replay_slots.len(), 2);
        assert!(s.replay_slots[1].primary);
        assert_eq!(s.theme_id, "matcha");
        assert_eq!(s.favorites[1], "المقطع.mkv");
        assert_eq!(s.hotkey_mic_ptt, "mouse4");
    }

    #[test]
    fn unknown_keys_survive_a_round_trip() {
        let s = Settings::from_value(&parse(PY_FILE).unwrap());
        assert_eq!(s.extra.len(), 1);
        let again = Settings::from_value(&parse(&to_string_pretty(&s.to_value())).unwrap());
        assert_eq!(again, s);
        assert!(to_string_pretty(&s.to_value()).contains("some_future_key"));
    }

    #[test]
    fn wrong_types_keep_defaults() {
        let s = Settings::from_value(&parse(r#"{"settings_version":2,"clips_per_page":"many","ui_sounds":"yes","theme_id":7}"#).unwrap());
        assert_eq!(s.clips_per_page, 18);
        assert!(s.ui_sounds);
        assert_eq!(s.theme_id, "cyber_neon");
    }

    #[test]
    fn old_files_are_migrated_like_python() {
        let s = Settings::from_value(
            &parse(r#"{"replay_seconds": 5, "hotkey_replay": "ALT+X", "quality_preset": "ultra", "mic_noise_suppression": true}"#).unwrap(),
        );
        assert_eq!(s.settings_version, 2);
        assert_eq!(s.quality_preset, "balanced");
        assert!(!s.mic_noise_suppression);
        assert_eq!(s.replay_slots.len(), 1);
        assert_eq!(s.replay_slots[0].seconds, 10); // max(10, secs)
        assert_eq!(s.replay_slots[0].hotkey, "alt+x");
    }

    #[test]
    fn bad_values_are_repaired() {
        let s = Settings::from_value(&parse(r#"{"settings_version":2,"mic_mode":"x","capture_mode":"y","clips_per_page":1,"update_manifest_url":"  "}"#).unwrap());
        assert_eq!(s.mic_mode, "always");
        assert_eq!(s.capture_mode, "auto");
        assert_eq!(s.clips_per_page, 6);
        assert_eq!(s.update_manifest_url, DEFAULT_UPDATE_URL);
    }

    #[test]
    fn atomic_save_and_load() {
        let d = tmpdir("save");
        let p = d.join("data").join("settings.json");
        let mut s = Settings { clips_dir: "D:\\مقاطع".into(), favorites: vec!["x".into()], ..Settings::default() };
        s.save(&p).unwrap();
        assert!(!d.join("data").join("settings.json.tmp").exists());
        let out = Settings::load(&p);
        assert!(!out.recovered);
        assert_eq!(out.settings, s);
        // saving again replaces the file
        s.theme_id = "inferno".into();
        s.save(&p).unwrap();
        assert_eq!(Settings::load(&p).settings.theme_id, "inferno");
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn corrupt_file_is_kept_and_defaults_used() {
        let d = tmpdir("bad");
        let p = d.join("settings.json");
        fs::write(&p, "{ not json").unwrap();
        let out = Settings::load(&p);
        assert!(out.recovered);
        assert_eq!(out.settings, Settings::default());
        assert_eq!(fs::read_to_string(d.join("settings.json.bad")).unwrap(), "{ not json");
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn missing_file_is_not_an_error() {
        let out = Settings::load(Path::new("/definitely/not/here/settings.json"));
        assert!(!out.recovered);
        assert_eq!(out.settings, Settings::default());
    }

    #[test]
    fn core_config_round_trip() {
        let mut s = Settings::from_value(&parse(PY_FILE).unwrap());
        let mut c = s.core_config();
        assert_eq!(c.capture, CaptureMode::Game);
        assert_eq!(c.mic_mode, MicMode::PushToTalk);
        assert_eq!(c.mic_device, MicDevice::Endpoint("{0.0.1.00000000}.{abc}".into()));
        c.theme_id = "inferno".into();
        c.quality = "custom".into();
        c.custom = Custom { height: 1440, fps: 120, encoder: Encoder::Av1, bitrate_kbps: 25_000, audio_kbps: 256, mkv: true };
        c.capture = CaptureMode::Screen;
        s.apply_core_config(&c);
        let again = Settings::from_value(&parse(&to_string_pretty(&s.to_value())).unwrap()).core_config();
        assert_eq!((again.quality.as_str(), again.custom), ("custom", c.custom));
        assert_eq!(s.theme_id, "inferno");
        assert_eq!(s.capture_mode, "screen");
        assert_eq!(s.replay_seconds, 601); // longest enabled slot (600) + 1
    }

    #[test]
    fn second_monitor_settings_round_trip() {
        let mut s = Settings::default();
        assert!(!s.second_monitor_replay);
        assert_eq!(s.second_monitor_seconds, 60);
        s.second_monitor_replay = true;
        s.second_monitor_seconds = 90;
        s.hotkey_second_monitor_save = "alt+2".into();
        s.hotkey_second_monitor_toggle = "ctrl+alt+2".into();
        let again = Settings::from_value(&parse(&to_string_pretty(&s.to_value())).unwrap());
        assert_eq!(again, s);
        assert!(again.extra.is_empty());
        let clamped = Settings::from_value(&parse(r#"{"settings_version":2,"second_monitor_seconds":1}"#).unwrap());
        assert_eq!(clamped.second_monitor_seconds, 5);
    }

    #[test]
    fn audio_tracks_migrate_and_round_trip() {
        let read = |t: &str| Settings::from_value(&parse(t).unwrap());
        let legacy = read(r#"{"settings_version": 2, "audio_levels": [{"percent": 80, "muted": false}, {"percent": 50, "muted": true}, {"percent": 90, "muted": true}, {"percent": 60, "muted": false}]}"#);
        assert_eq!(legacy.audio_tracks.len(), 3);
        assert_eq!(legacy.audio_tracks[0], AudioTrack::builtin(TrackKind::Mic, Level { percent: 90, muted: true }));
        assert_eq!(legacy.audio_tracks[1], AudioTrack::builtin(TrackKind::Game, Level { percent: 80, muted: false }));
        assert_eq!(legacy.audio_tracks[2], AudioTrack::builtin(TrackKind::Other, Level { percent: 60, muted: false }));

        let mut s = legacy;
        s.audio_tracks.insert(1, AudioTrack::app("Spotify.exe", "Spotify".into(), r"C:\Apps\Spotify.exe".into()));
        let again = Settings::from_value(&s.to_value());
        assert_eq!(again.audio_tracks, s.audio_tracks);
        assert_eq!(again.legacy_audio_levels()[2], Level { percent: 90, muted: true });
    }
}
