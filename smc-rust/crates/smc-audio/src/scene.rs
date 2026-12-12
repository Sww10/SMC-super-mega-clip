//! Convert an OBS scene collection between the native `smc_audio_track` sources and the legacy
//! OBS audio sources (used when the plugin DLL is missing, so OBS never holds unknown sources).

use smc_json::Value;

pub const SOURCE_ID: &str = "smc_audio_track";
pub const LEGACY_SOURCE_ID: &str = "wasapi_process_output_capture";
pub const LEGACY_MIC_ID: &str = "wasapi_input_capture";

/// OBS source name -> track number. Names are kept so the mixer UI keeps working.
pub const TRACK_SOURCES: [(&str, i64); 4] =
    [("Game Audio", 1), ("Discord Audio", 2), ("Mic/Aux", 3), ("Other Apps Audio", 4)];

fn track_of(name: &str) -> Option<i64> {
    TRACK_SOURCES.iter().find(|(n, _)| *n == name).map(|(_, t)| *t)
}

fn set(o: &mut Vec<(String, Value)>, key: &str, v: Value) {
    match o.iter_mut().find(|(k, _)| k == key) {
        Some(slot) => slot.1 = v,
        None => o.push((key.to_string(), v)),
    }
}

fn get<'a>(o: &'a [(String, Value)], key: &str) -> Option<&'a Value> {
    o.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

/// Visit every audio source entry of a scene collection.
type Entry = Vec<(String, Value)>;

fn each_audio_entry(doc: &mut Value, f: &mut dyn FnMut(&mut Entry)) {
    let Value::Obj(root) = doc else { return };
    for (k, v) in root.iter_mut() {
        match (k.as_str(), v) {
            ("DesktopAudioDevice1" | "DesktopAudioDevice2" | "AuxAudioDevice1" | "AuxAudioDevice2", Value::Obj(o)) => f(o),
            ("sources", Value::Arr(a)) => {
                for s in a {
                    if let Value::Obj(o) = s {
                        f(o);
                    }
                }
            }
            _ => {}
        }
    }
}

/// Turn Game / Discord / Mic / Other audio sources into `smc_audio_track` sources.
/// Mixer bitmasks (1, 2, 4, 8) and filters (noise suppression) are kept. Returns whether anything changed.
pub fn convert_to_native(doc: &mut Value, control_dir: &str) -> bool {
    let mut changed = false;
    each_audio_entry(doc, &mut |o| {
        let Some(track) = get(o, "name").and_then(Value::as_str).and_then(track_of) else { return };
        let want = Value::Obj(vec![
            ("track".into(), Value::Int(track)),
            ("control_dir".into(), Value::from(control_dir)),
        ]);
        if get(o, "id").and_then(Value::as_str) != Some(SOURCE_ID) || get(o, "settings") != Some(&want) {
            set(o, "id", Value::from(SOURCE_ID));
            set(o, "versioned_id", Value::from(SOURCE_ID));
            set(o, "settings", want);
            set(o, "mixers", Value::Int(1 << (track - 1)));
            changed = true;
        }
    });
    changed
}

pub fn is_native(doc: &mut Value) -> bool {
    let mut any = false;
    each_audio_entry(doc, &mut |o| any |= get(o, "id").and_then(Value::as_str) == Some(SOURCE_ID));
    any
}

/// Put the legacy OBS sources back (plugin missing or disabled).
pub fn revert_to_legacy(doc: &mut Value) -> bool {
    let mut changed = false;
    each_audio_entry(doc, &mut |o| {
        if get(o, "id").and_then(Value::as_str) != Some(SOURCE_ID) {
            return;
        }
        let track = get(o, "settings")
            .and_then(|s| s.get("track"))
            .and_then(Value::as_i64)
            .or_else(|| get(o, "name").and_then(Value::as_str).and_then(track_of))
            .unwrap_or(0);
        if track == 3 {
            set(o, "id", Value::from(LEGACY_MIC_ID));
            set(o, "versioned_id", Value::from(LEGACY_MIC_ID));
            set(o, "settings", Value::Obj(vec![("device_id".into(), Value::from("default"))]));
        } else {
            let window = match track {
                1 => "FiveM:grcWindow:FiveM_GTAProcess.exe",
                2 => "Discord:Chrome_WidgetWin_1:Discord.exe",
                _ => "Chrome:Chrome_WidgetWin_1:chrome.exe",
            };
            set(o, "id", Value::from(LEGACY_SOURCE_ID));
            set(o, "versioned_id", Value::from(LEGACY_SOURCE_ID));
            set(
                o,
                "settings",
                Value::Obj(vec![("window".into(), Value::from(window)), ("priority".into(), Value::Int(2))]),
            );
        }
        changed = true;
    });
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use smc_json::parse;

    const SCENE: &str = r#"{
      "DesktopAudioDevice1": {"name": "Desktop Audio", "id": "wasapi_output_capture", "settings": {}},
      "AuxAudioDevice1": {"name": "Mic/Aux", "id": "wasapi_input_capture", "settings": {"device_id": "default"}, "mixers": 4, "filters": [{"name": "Noise"}]},
      "sources": [
        {"name": "Game Audio", "id": "wasapi_process_output_capture", "settings": {"window": "x"}, "mixers": 1},
        {"name": "Discord Audio", "id": "wasapi_process_output_capture", "settings": {}},
        {"name": "Other Apps Audio", "id": "wasapi_process_output_capture", "settings": {}},
        {"name": "Scene", "id": "scene"}
      ]
    }"#;

    fn src<'a>(d: &'a Value, name: &str) -> &'a Value {
        let all: Vec<&Value> = d.get("sources").unwrap().as_arr().unwrap().iter().collect();
        all.into_iter().find(|s| s.get("name").and_then(Value::as_str) == Some(name)).unwrap()
    }

    #[test]
    fn converts_the_four_tracks_and_leaves_the_rest() {
        let mut d = parse(SCENE).unwrap();
        assert!(convert_to_native(&mut d, "C:\\ctl"));
        assert!(is_native(&mut d));
        let g = src(&d, "Game Audio");
        assert_eq!(g.get("id").unwrap().as_str(), Some(SOURCE_ID));
        assert_eq!(g.get("settings").unwrap().get("track").unwrap().as_i64(), Some(1));
        assert_eq!(g.get("mixers").unwrap().as_i64(), Some(1));
        assert_eq!(src(&d, "Other Apps Audio").get("mixers").unwrap().as_i64(), Some(8));
        let mic = d.get("AuxAudioDevice1").unwrap();
        assert_eq!(mic.get("id").unwrap().as_str(), Some(SOURCE_ID));
        assert_eq!(mic.get("mixers").unwrap().as_i64(), Some(4));
        assert!(mic.get("filters").is_some(), "filters must survive");
        assert_eq!(d.get("DesktopAudioDevice1").unwrap().get("id").unwrap().as_str(), Some("wasapi_output_capture"));
        assert_eq!(src(&d, "Scene").get("id").unwrap().as_str(), Some("scene"));
    }

    #[test]
    fn conversion_is_idempotent() {
        let mut d = parse(SCENE).unwrap();
        assert!(convert_to_native(&mut d, "C:\\ctl"));
        assert!(!convert_to_native(&mut d, "C:\\ctl"));
        assert!(convert_to_native(&mut d, "D:\\other"), "a moved control folder must be rewritten");
    }

    #[test]
    fn revert_restores_legacy_sources() {
        let mut d = parse(SCENE).unwrap();
        convert_to_native(&mut d, "C:\\ctl");
        assert!(revert_to_legacy(&mut d));
        assert!(!is_native(&mut d));
        let mic = d.get("AuxAudioDevice1").unwrap();
        assert_eq!(mic.get("id").unwrap().as_str(), Some(LEGACY_MIC_ID));
        assert_eq!(mic.get("settings").unwrap().get("device_id").unwrap().as_str(), Some("default"));
        let disc = src(&d, "Discord Audio");
        assert_eq!(disc.get("id").unwrap().as_str(), Some(LEGACY_SOURCE_ID));
        assert!(disc.get("settings").unwrap().get("window").unwrap().as_str().unwrap().contains("Discord.exe"));
        assert!(!revert_to_legacy(&mut d));
    }

    #[test]
    fn a_document_without_audio_is_untouched() {
        let mut d = parse(r#"{"sources":[{"name":"Scene","id":"scene"}]}"#).unwrap();
        assert!(!convert_to_native(&mut d, "x"));
        assert!(!is_native(&mut d));
        let mut not_obj = Value::Null;
        assert!(!convert_to_native(&mut not_obj, "x"));
    }
}
