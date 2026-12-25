//! What the player makes out of a clip: cuts, one merged clip, a sound mix, a small copy for
//! Discord, a picture. The source is never touched, and a result that lost something is removed.

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;

use smc_core::sound::Heard;

use crate::tools::{s, MediaError, Tools};

/// `clip_cut_1.mp4`, or `clip_cut_1 (2).mp4` if that exists.
pub fn free_name(src: &Path, tag: &str, ext: &str) -> PathBuf {
    let stem = src.file_stem().unwrap_or_default().to_string_lossy();
    let mut p = src.with_file_name(format!("{stem}_{tag}.{ext}"));
    let mut n = 2;
    while p.exists() {
        p = src.with_file_name(format!("{stem}_{tag} ({n}).{ext}"));
        n += 1;
    }
    p
}

/// What the sound of a new file is made of.
#[derive(Clone, Copy)]
enum Sound<'a> {
    AsRecorded,
    /// Every track for itself, as it is heard.
    Apart(&'a [Heard]),
    /// One track with all of them.
    Mixed(&'a [Heard]),
}

/// Track `i` as it is heard in the stretch that begins at `from`, under the name `a<i>`.
fn track_filter(i: usize, t: &Heard, from: f64) -> String {
    let mutes = t.mutes().iter().filter(|m| m.1 > from);
    let when: Vec<String> =
        mutes.map(|m| format!("between(t,{:.3},{:.3})", (m.0 - from).max(0.0), m.1 - from)).collect();
    let silent = if when.is_empty() { String::new() } else { format!(",volume=0:enable='{}'", when.join("+")) };
    format!("[0:a:{i}]volume={:.2}{silent}[a{i}]", t.gain)
}

/// All tracks into one. None if nothing would be heard.
pub(crate) fn mix_filter(tracks: &[Heard], from: f64) -> Option<String> {
    let on: Vec<(usize, &Heard)> = tracks.iter().enumerate().filter(|t| t.1.gain > 0.01).collect();
    match on.as_slice() {
        [] => None,
        [(i, t)] => Some(format!("{};[a{i}]anull[sound]", track_filter(*i, t, from))),
        _ => {
            let mut f: String = on.iter().map(|(i, t)| track_filter(*i, t, from) + ";").collect();
            on.iter().for_each(|(i, _)| f += &format!("[a{i}]"));
            Some(f + &format!("amix=inputs={}:duration=longest:dropout_transition=0:normalize=0,alimiter=limit=0.98:attack=5:release=50[sound]", on.len()))
        }
    }
}

/// Video and sound bit rates (kbit/s) that bring `duration` seconds under `megabytes`.
fn rates(megabytes: f64, duration: f64) -> (u32, u32) {
    let total = (megabytes * 8192.0 / duration.max(1.0)).max(250.0) as u32;
    let sound = if total > 400 { 96 } else { 64 };
    ((total - sound).max(150), sound)
}

impl Tools {
    /// Run `make`, then check the result; leaves nothing broken behind.
    pub(crate) fn checked(
        &self, dst: &Path, tracks: usize, make: impl FnOnce() -> Result<(), MediaError>,
    ) -> Result<(), MediaError> {
        let good = make().and_then(|()| self.probe(dst)).and_then(|got| match got {
            g if g.video_codec.is_empty() || g.duration <= 0.0 => Err(MediaError::BadOutput("the result has no picture")),
            g if g.audio.len() < tracks => Err(MediaError::BadOutput("a sound track was lost")),
            _ => Ok(()),
        });
        if good.is_err() {
            let _ = std::fs::remove_file(dst);
        }
        good
    }

    /// Save one part as it is, with every sound track. It begins at the key frame before `from`, so
    /// it can start a moment early; nothing that was marked is missing.
    pub fn save_part(&self, src: &Path, dst: &Path, (from, to): (f64, f64)) -> Result<(), MediaError> {
        let info = self.probe(src)?;
        let mp4_ok = matches!(info.video_codec.as_str(), "h264" | "hevc" | "av1" | "mpeg4" | "mpeg2video");
        let dst_mp4 = dst.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4"));
        if !mp4_ok && dst_mp4 {
            return self.save_edit(src, dst, &[(from, to)], &[]);
        }
        self.checked(dst, info.audio.len(), || self.trim_copy(src, dst, from, to - from))
    }

    /// The parts in one clip, with every sound track for itself and as it is heard (`tracks`).
    pub fn save_edit(&self, src: &Path, dst: &Path, parts: &[(f64, f64)], tracks: &[Heard]) -> Result<(), MediaError> {
        let plain = tracks.iter().all(Heard::is_plain);
        self.join(src, dst, parts, if plain { Sound::AsRecorded } else { Sound::Apart(tracks) })
    }

    /// The parts in one clip, its sound mixed into one track. `tracks`: how each one is heard.
    pub fn save_mix(&self, src: &Path, dst: &Path, parts: &[(f64, f64)], tracks: &[Heard]) -> Result<(), MediaError> {
        self.join(src, dst, parts, Sound::Mixed(tracks))
    }

    fn join(&self, src: &Path, dst: &Path, parts: &[(f64, f64)], sound: Sound) -> Result<(), MediaError> {
        let info = self.probe(src)?;
        let audio = info.audio;
        // Pad short or empty track slices so default/unprobed tracks are never silently dropped.
        let padded_mixed: Vec<Heard> = match sound {
            Sound::Mixed(all) => {
                let mut v = all.to_vec();
                v.resize(audio.len(), Heard::default());
                v
            }
            _ => vec![],
        };
        let mixed_silent = match sound {
            Sound::Mixed(_) => audio.is_empty() || mix_filter(&padded_mixed, 0.0).is_none(),
            _ => false,
        };
        let tracks = match sound {
            Sound::Mixed(_) if mixed_silent => 0,
            Sound::Mixed(_) => 1,
            _ => audio.len(),
        };
        let heard = |i: usize, all: &[Heard]| all.get(i).cloned().unwrap_or_default();
        // The picture can only begin at a key frame. Sound that is made anew must begin there too, or the
        // file would start silent.
        let changed = !matches!(sound, Sound::AsRecorded);
        let begin = |from: f64| match from > 0.0 && changed {
            true => self.keyframe_before(src, from).map_or(from, |k| k + 0.002),
            false => from,
        };
        let mp4_ok = matches!(info.video_codec.as_str(), "h264" | "hevc" | "av1" | "mpeg4" | "mpeg2video");
        let dst_mp4 = dst.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4"));
        let part_ext = match sound {
            Sound::AsRecorded => src.extension().and_then(|e| e.to_str()).filter(|e| !e.is_empty()).unwrap_or("mp4"),
            Sound::Apart(_) if mp4_ok || !dst_mp4 => dst.extension().and_then(|e| e.to_str()).filter(|e| !e.is_empty()).unwrap_or("mp4"),
            Sound::Mixed(_) if mp4_ok => "mp4",
            Sound::Apart(_) | Sound::Mixed(_) => "mkv",
        };
        let dir = std::env::temp_dir().join(format!("smc-join-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&dir)?;
        let made = (|| {
            let mut list = String::new();
            let mut files = vec![];
            for (i, (from, to)) in parts.iter().enumerate() {
                let part_name = format!("{i}.{part_ext}");
                let part = dir.join(&part_name);
                let from = &begin(*from);
                if mixed_silent {
                    let (at, time) = (format!("{from:.3}"), format!("{:.3}", to - from));
                    let mut args: Vec<String> = ["-y", "-v", "error", "-ss", &at, "-i", &s(src), "-t", &time, "-map", "0:v:0", "-an", "-c:v", "copy", "-avoid_negative_ts", "make_zero"]
                        .map(String::from)
                        .into();
                    args.extend(self.video_tag(src, &part));
                    args.push(s(&part));
                    self.run("ffmpeg", &args)?;
                } else {
                    let (f, names) = match sound {
                        Sound::AsRecorded => (String::new(), vec![]),
                        Sound::Apart(all) => {
                            let each: Vec<String> = (0..tracks).map(|i| track_filter(i, &heard(i, all), *from)).collect();
                            (each.join(";"), (0..tracks).map(|i| format!("[a{i}]")).collect())
                        }
                        Sound::Mixed(_) => {
                            (mix_filter(&padded_mixed, *from).unwrap_or_default(), vec!["[sound]".to_string()])
                        }
                    };
                    if names.is_empty() {
                        self.trim_copy(src, &part, *from, to - from)?;
                    } else {
                        let (at, time) = (format!("{from:.3}"), format!("{:.3}", to - from));
                        let args = ["-y", "-v", "error", "-ss", &at, "-i", &s(src), "-t", &time, "-filter_complex", &f, "-map", "0:v:0"];
                        let mut args: Vec<String> = args.map(String::from).into();
                        names.into_iter().for_each(|n| args.extend(["-map".into(), n]));
                        // FFmpeg's usual AAC coder never ends when a mono track at 192k comes out of silence.
                        let sound_args = ["-c:a", "aac", "-aac_coder", "fast", "-b:a", "192k", "-ac", "2"];
                        args.extend(["-c:v", "copy"].iter().chain(&sound_args).map(|a| a.to_string()));
                        args.extend(["-avoid_negative_ts", "make_zero"].map(String::from));
                        args.extend(self.video_tag(src, &part));
                        args.push(s(&part));
                        self.run("ffmpeg", &args)?;
                    }
                }
                list += &format!("file '{part_name}'\n");
                files.push(part);
            }
            let names = dir.join("list.txt");
            std::fs::write(&names, list)?;
            self.checked(dst, tracks, || {
                let mut args: Vec<String> =
                    ["-y", "-v", "error", "-f", "concat", "-safe", "0", "-i", &s(&names), "-map", "0"]
                        .map(String::from)
                        .to_vec();
                if !mp4_ok && dst_mp4 {
                    args.extend(["-c:v", "libx264", "-preset", "veryfast", "-crf", "18", "-pix_fmt", "yuv420p"].map(String::from));
                    if matches!(sound, Sound::AsRecorded) {
                        args.extend(["-c:a", "aac", "-aac_coder", "fast", "-b:a", "192k"].map(String::from));
                    } else {
                        args.extend(["-c:a", "copy"].map(String::from));
                    }
                } else {
                    args.extend(["-c", "copy"].map(String::from));
                }
                // Joining forgets what the tracks are called.
                for a in audio.iter().filter(|_| !matches!(sound, Sound::Mixed(_))) {
                    args.extend([format!("-metadata:s:a:{}", a.index), format!("title={}", a.title)]);
                }
                if mp4_ok || !dst_mp4 {
                    args.extend(self.video_tag(src, dst));
                }
                args.extend(["-movflags".into(), "+faststart".into(), s(dst)]);
                self.run("ffmpeg", &args).map(drop)
            })
        })();
        let _ = std::fs::remove_dir_all(&dir);
        made
    }

    /// A copy small enough for Discord. `progress` gets 0 to 1.
    pub fn shrink(
        &self, src: &Path, dst: &Path, megabytes: f64, tracks: &[Heard], progress: impl FnMut(f64),
    ) -> Result<(), MediaError> {
        self.shrink_parts(src, dst, megabytes, &[], tracks, progress)
    }

    /// A copy of `parts` (or the whole clip if empty) small enough for Discord. `progress` gets 0 to 1.
    pub fn shrink_parts(
        &self, src: &Path, dst: &Path, megabytes: f64, parts: &[(f64, f64)], tracks: &[Heard], mut progress: impl FnMut(f64),
    ) -> Result<(), MediaError> {
        let mut temp_dir: Option<PathBuf> = None;
        let (input, shrink_tracks) = if parts.is_empty() {
            (src.to_path_buf(), tracks.to_vec())
        } else {
            let info = self.probe(src)?;
            let mut padded = tracks.to_vec();
            padded.resize(info.audio.len(), Heard::default());
            let dir = std::env::temp_dir().join(format!("smc-shrink-{}-{:?}", std::process::id(), std::thread::current().id()));
            std::fs::create_dir_all(&dir)?;
            let cut = dir.join("cut.mp4");
            let res = self.save_mix(src, &cut, parts, &padded);
            if let Err(e) = res {
                let _ = std::fs::remove_dir_all(&dir);
                return Err(e);
            }
            temp_dir = Some(dir);
            (cut, vec![])
        };
        let done = (|| {
            let info = self.probe(&input)?;
            let (video, sound) = rates(megabytes, info.duration);
            let all = vec![Heard::default(); info.audio.len()];
            let filter = mix_filter(if shrink_tracks.len() == info.audio.len() { &shrink_tracks } else { &all }, 0.0);
            let mut args: Vec<String> =
                ["-y", "-v", "error", "-progress", "pipe:1", "-nostats", "-i", &s(&input)].map(String::from).to_vec();
            if let Some(f) = &filter {
                args.extend(["-filter_complex".into(), f.clone(), "-map".into(), "[sound]".into()]);
            }
            let looks = if megabytes < 30.0 { "scale='min(1280,iw)':-2,fps=30" } else { "scale='min(1280,iw)':-2" };
            args.extend(["-map", "0:v:0", "-vf", looks, "-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p"].map(String::from));
            args.extend(["-b:v".into(), format!("{video}k"), "-maxrate".into(), format!("{}k", video * 5 / 4)]);
            args.extend(["-bufsize".into(), format!("{}k", video * 2)]);
            if filter.is_some() {
                args.extend(["-c:a".into(), "aac".into(), "-b:a".into(), format!("{sound}k"), "-ac".into(), "2".into()]);
            } else {
                args.push("-an".into());
            }
            args.extend(["-movflags".into(), "+faststart".into(), s(dst)]);
            self.checked(dst, usize::from(filter.is_some()), || {
                self.watched(&args, info.duration, &mut progress)
            })
        })();
        if let Some(dir) = temp_dir {
            let _ = std::fs::remove_dir_all(dir);
        }
        done
    }

    /// Run ffmpeg with `-progress pipe:1`; `progress` gets 0 to 1 of `duration`.
    pub(crate) fn watched(&self, args: &[String], duration: f64, progress: &mut dyn FnMut(f64)) -> Result<(), MediaError> {
        let mut job = self.command("ffmpeg", args).spawn().map_err(|_| MediaError::ToolMissing("ffmpeg".into()))?;
        // With "-v error" the few lines of errors fit into the pipe, so reading them last is safe.
        for line in BufReader::new(job.stdout.take().expect("piped")).lines().map_while(Result::ok) {
            if let Some(us) = line.strip_prefix("out_time_us=").and_then(|t| t.parse::<f64>().ok()) {
                progress((us / 1e6 / duration.max(0.1)).clamp(0.0, 0.99));
            }
        }
        let mut stderr = String::new();
        let _ = job.stderr.take().expect("piped").read_to_string(&mut stderr);
        let status = job.wait()?;
        if status.success() {
            Ok(())
        } else {
            Err(MediaError::ToolFailed { tool: "ffmpeg", status: status.code(), stderr })
        }
    }

    /// One picture in full size; the kind of file follows from its name.
    pub fn photo(&self, src: &Path, dst: &Path, at: f64) -> Result<(), MediaError> {
        let args = ["-y", "-v", "error", "-ss", &format!("{:.4}", at.max(0.0)), "-i", &s(src), "-frames:v", "1", &s(dst)];
        self.run("ffmpeg", &args.map(String::from))?;
        // ffmpeg is also content if there was nothing to save.
        if dst.is_file() { Ok(()) } else { Err(MediaError::BadOutput("no picture at that moment")) }
    }

    /// `count` square pictures spread over the clip, as RGBA. `show` gets each one as soon as it is
    /// there, in any order. Each is fetched on its own: reading a long clip from end to end takes
    /// twenty times as long.
    pub fn film(
        &self, src: &Path, duration: f64, count: u32, side: u32, mut show: impl FnMut(usize, Vec<u8>),
    ) -> Result<(), MediaError> {
        let looks = format!("scale={side}:{side}:force_original_aspect_ratio=increase,crop={side}:{side}");
        let picture = |i: usize| {
            let at = format!("{:.3}", (i as f64 + 0.5) * duration / f64::from(count));
            let mut args = vec!["-v", "error", "-threads", "2"];
            if duration > 8.0 * f64::from(count) {
                args.extend(["-skip_frame", "nokey", "-noaccurate_seek"]); // the key frame before it is near enough
            }
            let src = s(src);
            args.extend(["-ss", &at, "-i", &src, "-an", "-vf", &looks, "-frames:v", "1"]);
            args.extend(["-f", "rawvideo", "-pix_fmt", "rgba", "pipe:1"]);
            let args: Vec<String> = args.into_iter().map(String::from).collect();
            self.run_quietly(&args).filter(|p| p.len() == (side * side * 4) as usize)
        };
        let mut good = 0;
        at_once(count as usize, count as usize, picture, |i, p| {
            good += 1;
            show(i, p);
        });
        if good > 0 { Ok(()) } else { Err(MediaError::BadOutput("film strip")) }
    }

    /// How loud each track is over time, `bins` values from 0 to 1 per track; the last line is all
    /// together. The clip is read in several places at once; `show` gets what is known so far.
    pub fn waves(
        &self, src: &Path, tracks: usize, duration: f64, bins: usize, mut show: impl FnMut(Vec<Vec<f32>>),
    ) -> Result<(), MediaError> {
        if tracks == 0 || duration <= 0.0 {
            return Ok(());
        }
        let mut f: String =
            (0..tracks).map(|i| format!("[0:a:{i}]aformat=sample_rates=4000:channel_layouts=mono,apad[a{i}];")).collect();
        (0..tracks).for_each(|i| f += &format!("[a{i}]"));
        f += &match tracks {
            1 => "anull[sound]".into(),
            n => format!("amerge=inputs={n}[sound]"),
        };
        let cores = std::thread::available_parallelism().map_or(2, |n| n.get());
        let parts = ((duration / 15.0) as usize).clamp(1, (cores * 2 / 3).clamp(1, 12));
        let first = |part: usize| part * bins / parts; // a part is a number of whole bins
        let read = |part: usize| {
            let at = |bin: usize| bin as f64 * duration / bins as f64;
            let (from, time) = (at(first(part)), at(first(part + 1)) - at(first(part)));
            let (from, time) = (format!("{from:.4}"), format!("{time:.4}"));
            // `apad` makes the tracks equally long.
            let args = [
                "-v", "error", "-vn", "-ss", &from, "-t", &time, "-i", &s(src), "-filter_complex", &f, "-map", "[sound]",
                "-t", &time, "-f", "s16le", "pipe:1",
            ];
            let raw = self.run_quietly(&args.map(String::from))?;
            Some(loudness(&raw, tracks, first(part + 1) - first(part)))
        };
        let (mut lines, mut good) = (vec![vec![0f32; bins]; tracks + 1], 0);
        at_once(parts, parts, read, |part, loud| {
            good += 1;
            for (line, l) in lines.iter_mut().zip(loud) {
                line[first(part)..first(part + 1)].copy_from_slice(&l);
            }
            show(lines.iter().map(|l| even_out(l)).collect());
        });
        if good == parts { Ok(()) } else { Err(MediaError::BadOutput("the sound can not be read")) }
    }
}

/// Do `count` things on up to `threads` threads; `done` runs here, in the order they get ready.
fn at_once<T: Send>(
    count: usize, threads: usize, work: impl Fn(usize) -> Option<T> + Sync, mut done: impl FnMut(usize, T),
) {
    let (next, (tx, rx)) = (AtomicUsize::new(0), mpsc::channel());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            let (tx, next, work) = (tx.clone(), &next, &work);
            scope.spawn(move || loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= count {
                    break;
                }
                if let Some(r) = work(i) {
                    let _ = tx.send((i, r));
                }
            });
        }
        drop(tx);
        rx.iter().for_each(|(i, r)| done(i, r));
    });
}

/// From 16-bit sound with all tracks interleaved.
fn loudness(raw: &[u8], tracks: usize, bins: usize) -> Vec<Vec<f32>> {
    let frames: Vec<&[u8]> = raw.chunks_exact(tracks * 2).collect();
    let mut out = vec![vec![0f32; bins]; tracks + 1];
    for bin in 0..bins {
        let part = &frames[bin * frames.len() / bins..(bin + 1) * frames.len() / bins];
        if part.is_empty() {
            continue;
        }
        for (t, line) in out.iter_mut().enumerate() {
            let (mut peak, mut power) = (0f32, 0f32);
            for f in part {
                let one = |i: usize| f32::from(i16::from_le_bytes([f[i * 2], f[i * 2 + 1]])) / 32768.0;
                let v = if t < tracks { one(t) } else { (0..tracks).map(one).sum() };
                peak = peak.max(v.abs());
                power += v * v;
            }
            line[bin] = 0.72 * (power / part.len() as f32).sqrt() + 0.28 * peak;
        }
    }
    out
}

/// Make it look right: 0 to 1, whatever the volume.
fn even_out(line: &[f32]) -> Vec<f32> {
    let (mut line, bins) = (line.to_vec(), line.len());
    // One loud moment must not flatten the rest; true silence stays flat.
    let mut sorted = line.clone();
    sorted.sort_by(f32::total_cmp);
    let top = sorted[(bins * 96 / 100).min(bins - 1)].max(sorted[bins - 1] * 0.2);
    if top < 1e-3 {
        line.fill(0.0);
    } else {
        line.iter_mut().for_each(|v| *v = (*v / top).min(1.0).powf(0.75));
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules() {
        let tracks = |g: &[f32]| g.iter().map(|g| Heard::at(*g)).collect::<Vec<_>>();
        assert_eq!(mix_filter(&tracks(&[0.0, 0.0]), 0.0), None);
        assert_eq!(
            mix_filter(&tracks(&[1.0, 0.0, 0.5]), 0.0).unwrap(),
            "[0:a:0]volume=1.00[a0];[0:a:2]volume=0.50[a2];[a0][a2]amix=inputs=2:duration=longest:dropout_transition=0:normalize=0,alimiter=limit=0.98:attack=5:release=50[sound]"
        );
        let mut quiet = tracks(&[1.0]);
        [(1.0, 2.0), (4.0, 6.0), (8.0, 9.0)].iter().for_each(|m| quiet[0].mute(m.0, m.1));
        let f = mix_filter(&quiet, 5.0).unwrap(); // a part of the clip counts its own seconds
        assert!(f.contains(",volume=0:enable='between(t,0.000,1.000)+between(t,3.000,4.000)'[a0];[a0]anull[sound]"), "{f}");
        let (v, a) = rates(9.2, 60.0);
        assert!(f64::from(v + a) * 60.0 / 8192.0 <= 9.2 && a == 96);
        let raw: Vec<u8> = (0..1000).flat_map(|i| [if i < 500 { 0i16 } else { 8000 }, 0]).flat_map(i16::to_le_bytes).collect();
        let w: Vec<_> = loudness(&raw, 2, 10).iter().map(|l| even_out(l)).collect();
        assert!(w[0][0] == 0.0 && w[0][9] == 1.0 && w[1].iter().all(|v| *v == 0.0) && w[2][9] == 1.0, "{w:?}");
    }

    #[test]
    fn makes_everything_from_a_real_clip() {
        let Some(t) = Tools::locate(Path::new("")) else { return eprintln!("skipped: no ffmpeg") };
        let d = std::env::temp_dir().join(format!("smc edit {}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let src = d.join("مقطع a'b.mp4");
        let sine = |hz: u32| format!("sine={hz}:r=48000:d=12");
        let args = [
            "-v", "error", "-f", "lavfi", "-i", "testsrc2=s=640x360:r=30:d=12", "-f", "lavfi", "-i", &sine(300), "-f",
            "lavfi", "-i", &sine(900), "-map", "0", "-map", "1", "-map", "2", "-metadata:s:a:0", "title=Game",
            "-metadata:s:a:1", "title=Mic", "-c:v", "libx264", "-g", "30", "-c:a", "aac", &s(&src),
        ];
        t.run("ffmpeg", &args.map(String::from)).unwrap();

        let cut = free_name(&src, "cut_1", "mp4");
        t.save_part(&src, &cut, (2.5, 5.0)).unwrap();
        let i = t.probe(&cut).unwrap();
        assert!(i.audio.len() == 2 && (2.4..=3.6).contains(&i.duration), "{i:?}");
        assert_ne!(free_name(&src, "cut_1", "mp4"), cut);

        let merged = free_name(&src, "merged", "mp4");
        t.save_edit(&src, &merged, &[(1.0, 3.0), (6.0, 9.0)], &[Heard::default()]).unwrap();
        let i = t.probe(&merged).unwrap();
        assert!(i.audio.len() == 2 && (4.8..=6.2).contains(&i.duration), "{i:?}");

        let mix = free_name(&src, "mix", "mp4");
        let mut heard = vec![Heard::default(), Heard::at(0.0)];
        heard[0].mute(5.0, 7.0);
        t.save_mix(&src, &mix, &[(4.0, 8.0)], &heard).unwrap();
        assert_eq!(t.probe(&mix).unwrap().audio.len(), 1);
        let mut w = vec![];
        t.waves(&mix, 1, 4.0, 40, |l| w = l[0].clone()).unwrap();
        assert!(w[5] > 0.5 && w[12..28].iter().all(|v| *v < 0.05) && w[34] > 0.5, "{w:?}");
        // All tracks muted produces a valid silent video (0 audio tracks) instead of failing.
        let silent = d.join("silent.mp4");
        t.save_mix(&src, &silent, &[(0.0, 4.0)], &[Heard::at(0.0), Heard::at(0.0)]).unwrap();
        assert_eq!(t.probe(&silent).unwrap().audio.len(), 0);
        // Empty tracks slice (e.g. clicking Export before probing finished) pads to default and keeps audio.
        let padded = d.join("padded.mp4");
        t.save_mix(&src, &padded, &[(0.0, 4.0)], &[]).unwrap();
        assert_eq!(t.probe(&padded).unwrap().audio.len(), 1);

        // Between two key frames: the sound begins with the picture.
        let late = d.join("late.mp4");
        t.save_mix(&src, &late, &[(4.6, 8.0)], &vec![Heard::default(); 2]).unwrap();
        let got = t.run("ffprobe", &["-v", "error", "-show_entries", "stream=start_time", "-of", "csv=p=0", &s(&late)].map(String::from));
        let starts: Vec<f64> = String::from_utf8_lossy(&got.unwrap().stdout).lines().filter_map(|l| l.trim().parse().ok()).collect();
        assert!(starts.len() == 2 && starts.iter().all(|t| *t < 0.06), "{starts:?}");

        // Two parts, the second track silent from 6 to 7.5: still two tracks with their names.
        let (edit, mut heard) = (free_name(&src, "edit", "mp4"), vec![Heard::default(); 2]);
        heard[1].mute(6.0, 7.5);
        t.save_edit(&src, &edit, &[(1.0, 3.0), (6.0, 9.0)], &heard).unwrap();
        let i = t.probe(&edit).unwrap();
        assert_eq!(i.audio.iter().map(|a| a.title.as_str()).collect::<Vec<_>>(), ["Game", "Mic"]);
        let mut w = vec![];
        t.waves(&edit, 2, 5.0, 50, |l| w = l.to_vec()).unwrap();
        assert!(w[0][23..32].iter().all(|v| *v > 0.5) && w[1][23..32].iter().all(|v| *v < 0.05), "{w:?}");
        assert!(w[1][5] > 0.5 && w[1][40] > 0.5, "{w:?}");

        let (small, mut last) = (d.join("small.mp4"), 0.0);
        t.shrink(&src, &small, 1.0, &[], |p| last = p).unwrap();
        assert!(std::fs::metadata(&small).unwrap().len() < 1024 * 1024 && last > 0.0);
        // Shrinking with active cuts exports only the cut duration.
        let small_cut = d.join("small_cut.mp4");
        t.shrink_parts(&src, &small_cut, 1.0, &[(2.0, 5.0)], &vec![Heard::default(); 2], |_| ()).unwrap();
        let sc = t.probe(&small_cut).unwrap();
        assert!(sc.audio.len() == 1 && (2.5..=4.2).contains(&sc.duration), "{sc:?}");

        t.photo(&src, &d.join("p.png"), 11.9).unwrap();
        assert!(t.photo(&src, &d.join("q.png"), 99.0).is_err());
        let mut film = vec![0; 12];
        t.film(&src, 12.0, 12, 64, |i, p| film[i] = p.len()).unwrap();
        assert_eq!(film, [64 * 64 * 4; 12]);
        let mut w = vec![];
        t.waves(&src, 2, 12.0, 100, |l| w = l).unwrap();
        assert!(w.len() == 3 && w.iter().all(|l| l.len() == 100 && l[50] > 0.5));
        // Non-MP4 source codec (wmv2/wmav2 in MKV) exports cleanly to MP4 for both save_mix and save_part.
        let mkv_src = d.join("legacy.mkv");
        let mkv_args = [
            "-y", "-v", "error", "-f", "lavfi", "-i", "testsrc2=s=320x180:r=30:d=4", "-f", "lavfi", "-i",
            "sine=440:r=48000:d=4", "-map", "0", "-map", "1", "-c:v", "wmv2", "-c:a", "wmav2", &s(&mkv_src),
        ];
        t.run("ffmpeg", &mkv_args.map(String::from)).unwrap();
        let mkv_mix = d.join("legacy_mix.mp4");
        t.save_mix(&mkv_src, &mkv_mix, &[(0.5, 3.0)], &[]).unwrap();
        assert_eq!(t.probe(&mkv_mix).unwrap().audio.len(), 1);
        let mkv_part = d.join("legacy_part.mp4");
        t.save_part(&mkv_src, &mkv_part, (0.5, 3.0)).unwrap();
        assert_eq!(t.probe(&mkv_part).unwrap().audio.len(), 1);

        let _ = std::fs::remove_dir_all(&d);
    }
}
