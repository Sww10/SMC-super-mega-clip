use std::path::Path;

use smc_json::{parse, Value};

use crate::tools::{s, MediaError, Tools};

#[derive(Clone, Debug, PartialEq, Default)]
pub struct AudioTrack {
    pub index: usize,
    pub codec: String,
    pub channels: u32,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct MediaInfo {
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub video_codec: String,
    pub size_bytes: u64,
    pub audio: Vec<AudioTrack>,
}

fn rational(r: &str) -> f64 {
    match r.split_once('/') {
        Some((a, b)) => match (a.parse::<f64>(), b.parse::<f64>()) {
            (Ok(a), Ok(b)) if b != 0.0 => a / b,
            _ => 0.0,
        },
        None => r.parse().unwrap_or(0.0),
    }
}

/// Parse `ffprobe -print_format json -show_format -show_streams` output.
pub fn parse_probe(json: &str) -> Result<MediaInfo, MediaError> {
    let v = parse(json).map_err(|_| MediaError::BadOutput("ffprobe json"))?;
    let mut info = MediaInfo::default();
    let num = |x: Option<&Value>| x.and_then(|x| x.as_str().and_then(|t| t.parse::<f64>().ok()).or_else(|| x.as_f64()));
    if let Some(f) = v.get("format") {
        info.duration = num(f.get("duration")).unwrap_or(0.0);
        info.size_bytes = num(f.get("size")).unwrap_or(0.0) as u64;
    }
    let mut audio_i = 0;
    for st in v.get("streams").and_then(Value::as_arr).unwrap_or(&[]) {
        match st.get("codec_type").and_then(Value::as_str) {
            Some("video") if info.video_codec.is_empty() => {
                // cover art / thumbnails appear as 1-frame video streams: skip attached pictures
                if st.get("disposition").and_then(|d| d.get("attached_pic")).and_then(Value::as_i64) == Some(1) {
                    continue;
                }
                info.video_codec = st.get("codec_name").and_then(Value::as_str).unwrap_or("").to_string();
                info.width = st.get("width").and_then(Value::as_i64).unwrap_or(0) as u32;
                info.height = st.get("height").and_then(Value::as_i64).unwrap_or(0) as u32;
                info.fps = rational(st.get("avg_frame_rate").and_then(Value::as_str).unwrap_or("0/1"));
                if info.duration <= 0.0 {
                    info.duration = num(st.get("duration")).unwrap_or(0.0);
                }
            }
            Some("audio") => {
                info.audio.push(AudioTrack {
                    index: audio_i,
                    codec: st.get("codec_name").and_then(Value::as_str).unwrap_or("").to_string(),
                    channels: st.get("channels").and_then(Value::as_i64).unwrap_or(0) as u32,
                    // mp4 calls it "name"
                    title: st.get("tags").and_then(|t| t.get("title").or(t.get("name"))).and_then(Value::as_str).unwrap_or("").to_string(),
                });
                audio_i += 1;
            }
            _ => {}
        }
    }
    Ok(info)
}

/// Parse `ffprobe ... -skip_frame nokey -show_entries frame=pts_time -of csv=p=0` output.
pub fn parse_keyframes(text: &str) -> Vec<f64> {
    let mut v: Vec<f64> = text
        .lines()
        .filter_map(|l| l.split(',').next())
        .filter_map(|t| t.trim().parse::<f64>().ok())
        .filter(|t| t.is_finite() && *t >= 0.0)
        .collect();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    v
}

impl Tools {
    pub fn probe(&self, path: &Path) -> Result<MediaInfo, MediaError> {
        let out = self.run(
            "ffprobe",
            &["-v", "error", "-print_format", "json", "-show_format", "-show_streams", &s(path)].map(String::from),
        )?;
        parse_probe(&String::from_utf8_lossy(&out.stdout))
    }

    /// Keyframe times of the first video stream, ascending. Reads only key frames, so it is quick.
    pub fn keyframes(&self, path: &Path) -> Result<Vec<f64>, MediaError> {
        self.keyframes_in(path, "0%")
    }

    /// The last one that is not after `t`. Reads only that part of the file.
    pub fn keyframe_before(&self, path: &Path, t: f64) -> Option<f64> {
        let near = format!("{:.3}%{:.3}", (t - 10.0).max(0.0), t + 0.1);
        self.keyframes_in(path, &near).ok()?.into_iter().rfind(|k| *k <= t + 0.002)
    }

    fn keyframes_in(&self, path: &Path, part: &str) -> Result<Vec<f64>, MediaError> {
        let args = [
            "-v", "error", "-select_streams", "v:0", "-skip_frame", "nokey", "-read_intervals",
            part, "-show_entries", "frame=pts_time", "-of", "csv=p=0", &s(path),
        ]
        .map(String::from);
        // ffprobe 9.1 gives an empty answer about once in 200 times, without an error.
        for _ in 0..3 {
            let out = self.run("ffprobe", &args)?;
            let keys = parse_keyframes(&String::from_utf8_lossy(&out.stdout));
            if !keys.is_empty() {
                return Ok(keys);
            }
        }
        Ok(vec![])
    }

    /// One JPEG frame at `at` seconds, `width` px wide.
    pub fn thumbnail(&self, src: &Path, dst: &Path, at: f64, width: u32) -> Result<(), MediaError> {
        self.run(
            "ffmpeg",
            &[
                "-y", "-v", "error", "-ss", &format!("{at:.3}"), "-i", &s(src), "-frames:v", "1", "-vf",
                &format!("scale={width}:-2"), "-q:v", "3", &s(dst),
            ]
            .map(String::from),
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_probe_json() {
        let j = r#"{"streams":[
          {"codec_type":"video","codec_name":"h264","width":1920,"height":1080,"avg_frame_rate":"60/1"},
          {"codec_type":"audio","codec_name":"aac","channels":2,"tags":{"title":"Game"}},
          {"codec_type":"audio","codec_name":"aac","channels":2},
          {"codec_type":"video","codec_name":"mjpeg","width":10,"height":10,"disposition":{"attached_pic":1}}],
          "format":{"duration":"61.250000","size":"123456"}}"#;
        let m = parse_probe(j).unwrap();
        assert_eq!((m.width, m.height, m.fps), (1920, 1080, 60.0));
        assert_eq!(m.duration, 61.25);
        assert_eq!(m.size_bytes, 123456);
        assert_eq!(m.audio.len(), 2);
        assert_eq!(m.audio[0].title, "Game");
        assert_eq!(m.video_codec, "h264");
    }

    #[test]
    fn duration_falls_back_to_the_stream() {
        let j = r#"{"streams":[{"codec_type":"video","codec_name":"h264","width":2,"height":2,"avg_frame_rate":"30000/1001","duration":"5.5"}],"format":{}}"#;
        let m = parse_probe(j).unwrap();
        assert_eq!(m.duration, 5.5);
        assert!((m.fps - 29.97).abs() < 0.01);
    }

    #[test]
    fn garbage_is_an_error() {
        assert!(parse_probe("not json").is_err());
    }

    #[test]
    fn keyframe_lines() {
        assert_eq!(parse_keyframes("0.000000,\n2.000000,\n\n4.100000\nbad\n2.000000\n"), vec![0.0, 2.0, 4.1]);
    }
}
