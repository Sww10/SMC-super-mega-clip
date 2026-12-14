//! A clip the way a phone can keep it: an MP4 with H.264 or HEVC and one sound track.

use std::path::Path;

use crate::edit::mix_filter;
use crate::tools::s;
use smc_core::sound::Heard;
use crate::{MediaError, Tools};

/// The fastest there is on this PC, the processor last.
const CODERS: [&[&str]; 4] = [
    &["h264_nvenc", "-preset", "p4", "-rc", "vbr", "-cq", "21", "-b:v", "0"],
    &["h264_amf", "-quality", "balanced", "-rc", "cqp", "-qp_i", "20", "-qp_p", "22"],
    &["h264_qsv", "-global_quality", "21"],
    &["libx264", "-preset", "veryfast", "-crf", "20"],
];

impl Tools {
    /// `false`: the clip can go as it is, and `dst` was not made. The picture is only made anew if phones do not
    /// know its kind (AV1, VP9); otherwise it is copied, which takes a moment.
    pub fn for_phone(&self, src: &Path, dst: &Path, mut progress: impl FnMut(f64)) -> Result<bool, MediaError> {
        let info = self.probe(src)?;
        let known = matches!(info.video_codec.as_str(), "h264" | "hevc");
        let mp4 = src.extension().is_some_and(|e| ["mp4", "mov", "m4v"].iter().any(|k| e.eq_ignore_ascii_case(k)));
        // Phones open HEVC only under one of its two names, so that one is always written anew.
        if info.video_codec == "h264" && mp4 && info.audio.len() < 2 {
            return Ok(false);
        }
        let sound = mix_filter(&vec![Heard::default(); info.audio.len()], 0.0);
        let coders = if known { 1 } else { CODERS.len() };
        let mut last = MediaError::BadOutput("nothing for the phone");
        for coder in &CODERS[..coders] {
            let mut args: Vec<String> = ["-y", "-v", "error", "-progress", "pipe:1", "-nostats", "-i", &s(src)].map(String::from).into();
            if let Some(f) = &sound {
                args.extend(["-filter_complex", f, "-map", "[sound]", "-c:a", "aac", "-aac_coder", "fast", "-b:a", "192k"].map(String::from));
            }
            args.extend(["-map", "0:v:0", "-c:v"].map(String::from));
            if known {
                args.push("copy".into());
                args.extend(self.video_tag(src, dst));
            } else {
                args.extend(coder.iter().map(|a| a.to_string()));
                args.extend(["-pix_fmt", "yuv420p"].map(String::from));
            }
            args.extend(["-movflags".into(), "+faststart".into(), s(dst)]);
            match self.checked(dst, usize::from(sound.is_some()), || self.watched(&args, info.duration, &mut progress)) {
                Ok(()) => return Ok(true),
                Err(e) => last = e,
            }
        }
        Err(last)
    }
}
