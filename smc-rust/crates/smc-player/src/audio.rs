//! All sound tracks of a clip, mixed live. Also keeps the clock, with or without a sound card.

use std::collections::VecDeque;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use windows::core::Result;
use windows::Win32::Media::Audio::{
    eConsole, eRender, IAudioClient, IAudioRenderClient, IMMDeviceEnumerator, MMDeviceEnumerator,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, WAVEFORMATEX,
};
use windows::Win32::Media::MediaFoundation::{
    IMFSourceReader, MFAudioFormat_Float, MFCreateMediaType, MFMediaType_Audio, MF_MT_AUDIO_NUM_CHANNELS,
    MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_SOURCE_READER_ALL_STREAMS,
    MFCreateSourceReaderFromByteStream, MFCreateTempFile, MF_ACCESSMODE_READWRITE, MF_FILEFLAGS_NONE,
    MF_OPENMODE_DELETE_IF_EXIST,
};
use windows::Win32::Media::Multimedia::WAVE_FORMAT_IEEE_FLOAT;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

use smc_core::sound::Heard;

use crate::reader::{self, Session};
use crate::stretch::Stretch;
use crate::Shared;

const RATE: f64 = 48_000.0;
/// Short, so a moved volume slider is heard at once. 80 ms.
const BUFFER: i64 = 800_000;

/// How long a moment is heard while the user moves through a paused clip: at least, and at most.
const TASTE: (Duration, Duration) = (Duration::from_millis(110), Duration::from_millis(280));
/// So little waits in the speaker then, so the next moment comes soon. 25 ms.
const TASTE_AHEAD: u32 = 1200;

struct Track {
    stream: u32,
    rate: f64,
    channels: usize,
    ready: VecDeque<[f32; 2]>,
    /// The first piece after a jump still has to be lined up.
    fresh: bool,
    over: bool,
    /// Of the last sample; none right after a jump, where nothing has to fade.
    gain: Option<f32>,
    /// For other rates than 48 kHz: the place between two original samples, and the last one.
    between: f64,
    last: [f32; 2],
}

impl Track {
    fn new(stream: u32, rate: f64, channels: usize) -> Track {
        Track {
            stream,
            rate,
            channels: channels.max(1),
            ready: VecDeque::new(),
            fresh: true,
            over: false,
            gain: None,
            between: 0.0,
            last: [0.0; 2],
        }
    }

    /// Append decoded sound as 48 kHz stereo. `late` is how long after the next wanted moment it starts.
    fn take(&mut self, data: &[f32], late: f64) {
        const MAX_LATE_SECS: f64 = 10.0;
        let mut skip = 0;
        if self.fresh {
            if late > 0.0 {
                self.ready.resize((late.min(MAX_LATE_SECS) * RATE).round() as usize, [0.0; 2]);
            } else {
                skip = (-late * self.rate).round() as usize;
                if skip >= data.len() / self.channels {
                    return; // all of it is before the wanted moment
                }
            }
            self.fresh = false;
        }
        let pairs = data.chunks_exact(self.channels).skip(skip).map(|c| match c {
            [one] => [*one; 2],
            [l, r] => [*l, *r],
            // left, right, centre, bass, back left, back right
            [l, r, centre, rest @ ..] => {
                let back = |k: usize| rest.get(k).copied().unwrap_or(0.0);
                [l + 0.7 * (centre + back(1)), r + 0.7 * (centre + back(2))]
            }
            [] => [0.0; 2],
        });
        if self.rate == RATE {
            return self.ready.extend(pairs);
        }
        let step = self.rate / RATE;
        for p in pairs {
            while self.between < 1.0 {
                let k = self.between as f32;
                self.ready.push_back([0, 1].map(|c| self.last[c] * (1.0 - k) + p[c] * k));
                self.between += step;
            }
            self.between -= 1.0;
            self.last = p;
        }
    }
}

/// Whether Windows lists the sound tracks of an mp4 back to front (Windows 11 does). Nothing in its
/// answers says which track is which, so it is asked about a tiny file: one channel first, then two.
fn ask_backwards() -> Result<bool> {
    // SAFETY: plain calls on objects that live as long as they are used.
    unsafe {
        let file = MFCreateTempFile(MF_ACCESSMODE_READWRITE, MF_OPENMODE_DELETE_IF_EXIST, MF_FILEFLAGS_NONE)?;
        file.Write(include_bytes!("order.mp4"))?;
        file.SetCurrentPosition(0)?;
        let reader = MFCreateSourceReaderFromByteStream(&file, None)?;
        Ok(reader.GetNativeMediaType(0, 0)?.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)? == 2)
    }
}

fn listed_backwards() -> bool {
    static ANSWER: OnceLock<bool> = OnceLock::new();
    *ANSWER.get_or_init(|| ask_backwards().unwrap_or(true))
}

fn is_mp4(file: &Path) -> bool {
    let mut start = [0; 8];
    File::open(file).and_then(|mut f| f.read_exact(&mut start)).is_ok() && &start[4..] == b"ftyp"
}

struct Tracks {
    reader: IMFSourceReader,
    all: Vec<Track>,
    /// Position of the next pair that `mix` returns.
    at: f64,
}

impl Tracks {
    fn open(file: &Path) -> Result<Tracks> {
        let reader = reader::open(file, None)?;
        let mut all = vec![];
        // SAFETY: plain calls; asking for a stream that does not exist is an error, which ends the loop.
        unsafe {
            reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            for stream in 0.. {
                let Ok(kind) = reader.GetNativeMediaType(stream, 0) else { break };
                if kind.GetMajorType()? != MFMediaType_Audio {
                    continue;
                }
                let want = MFCreateMediaType()?;
                want.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                want.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
                // A track Windows can not decode keeps its place in the list but stays silent.
                let got = reader
                    .SetCurrentMediaType(stream, None, &want)
                    .and_then(|()| reader.SetStreamSelection(stream, true))
                    .and_then(|()| reader.GetCurrentMediaType(stream));
                let number = |id| got.as_ref().ok().and_then(|t| t.GetUINT32(id).ok()).filter(|n| *n > 0);
                let rate = number(&MF_MT_AUDIO_SAMPLES_PER_SECOND).map_or(RATE, f64::from);
                all.push(Track::new(stream, rate, number(&MF_MT_AUDIO_NUM_CHANNELS).unwrap_or(2) as usize));
            }
        }
        // Everything else in SMC counts the tracks as the file does.
        if is_mp4(file) && listed_backwards() {
            all.reverse();
        }
        Ok(Tracks { reader, all, at: 0.0 })
    }

    fn jump(&mut self, to: f64) {
        let ok = reader::jump(&self.reader, to).is_ok();
        for t in &mut self.all {
            t.ready.clear();
            (t.fresh, t.over, t.between, t.last, t.gain) = (true, !ok, 0.0, [0.0; 2], None);
        }
        self.at = to;
    }

    /// The next `n` pairs of everything together; silence where nothing is left.
    fn mix(&mut self, n: usize, tracks: &[Heard], volume: f32) -> Vec<[f32; 2]> {
        let mut out = vec![[0f32; 2]; n];
        for (i, t) in self.all.iter_mut().enumerate() {
            while t.ready.len() < n && !t.over {
                let Ok(Some((sample, time, changed))) = reader::read_sample(&self.reader, t.stream) else {
                    t.over = true;
                    break;
                };
                if changed {
                    // SAFETY: plain media type query on an active stream.
                    if let Ok(mt) = unsafe { self.reader.GetCurrentMediaType(t.stream) } {
                        let number = |id| unsafe { mt.GetUINT32(id).ok() }.filter(|n| *n > 0);
                        if let Some(rate) = number(&MF_MT_AUDIO_SAMPLES_PER_SECOND) {
                            t.rate = f64::from(rate);
                        }
                        if let Some(ch) = number(&MF_MT_AUDIO_NUM_CHANNELS) {
                            t.channels = ch as usize;
                        }
                    }
                }
                // SAFETY: the buffer is only read while locked; its length comes from Windows.
                let taken = unsafe {
                    sample.ConvertToContiguousBuffer().and_then(|b| {
                        let (mut data, mut len) = (std::ptr::null_mut(), 0);
                        b.Lock(&mut data, None, Some(&mut len))?;
                        t.take(std::slice::from_raw_parts(data.cast::<f32>(), len as usize / 4), time - self.at);
                        b.Unlock()
                    })
                };
                t.over = taken.is_err();
            }
            // Louder or quieter within 10 ms, so it does not crackle.
            let usual = Heard::default();
            let heard = tracks.get(i).unwrap_or(&usual);
            let loud = heard.gain.clamp(0.0, 4.0) * volume;
            let count = t.ready.len().min(n);
            for (k, (o, v)) in out.iter_mut().zip(t.ready.drain(..count)).enumerate() {
                let muted = !heard.mutes().is_empty() && heard.is_muted(self.at + k as f64 / RATE);
                let want = if muted { 0.0 } else { loud };
                let now = t.gain.unwrap_or(want);
                let gain = now + (want - now).clamp(-1.0 / 480.0, 1.0 / 480.0);
                o[0] += v[0] * gain;
                o[1] += v[1] * gain;
                t.gain = Some(gain);
            }
        }
        for o in &mut out {
            *o = o.map(|v| v.clamp(-1.0, 1.0));
        }
        self.at += n as f64 / RATE;
        out
    }
}

struct Speaker {
    client: IAudioClient,
    render: IAudioRenderClient,
    size: u32,
    running: bool,
}

impl Speaker {
    fn open() -> Result<Speaker> {
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_IEEE_FLOAT as u16,
            nChannels: 2,
            nSamplesPerSec: RATE as u32,
            nAvgBytesPerSec: RATE as u32 * 8,
            nBlockAlign: 8,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        // SAFETY: plain COM calls; `format` outlives them.
        unsafe {
            let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let client: IAudioClient = all.GetDefaultAudioEndpoint(eRender, eConsole)?.Activate(CLSCTX_ALL, None)?;
            let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, BUFFER, 0, &format, None)?;
            Ok(Speaker { render: client.GetService()?, size: client.GetBufferSize()?, client, running: false })
        }
    }

    fn waiting(&self) -> Result<u32> {
        // SAFETY: plain query.
        unsafe { self.client.GetCurrentPadding() }
    }

    fn write(&self, data: &[[f32; 2]]) -> Result<()> {
        // SAFETY: GetBuffer gives room for exactly this many pairs.
        unsafe {
            let to = self.render.GetBuffer(data.len() as u32)?;
            std::ptr::copy_nonoverlapping(data.as_ptr().cast::<u8>(), to, size_of_val(data));
            self.render.ReleaseBuffer(data.len() as u32, 0)
        }
    }

    fn run(&mut self, on: bool) -> Result<()> {
        if self.running != on {
            // SAFETY: plain calls.
            unsafe {
                if on {
                    self.client.Start()?;
                } else {
                    self.client.Stop()?;
                }
            }
            self.running = on;
        }
        Ok(())
    }

    /// Forget what has not been heard yet.
    fn empty(&mut self) -> Result<()> {
        self.run(false)?;
        // SAFETY: allowed while stopped.
        unsafe { self.client.Reset() }
    }
}

/// Keep the speaker filled; returns the position that is heard now.
fn feed(
    t: &mut Tracks, out: &mut Speaker, stretch: &mut Stretch, played: &mut f64, speed: f64, tracks: &[Heard],
    volume: f32,
) -> Result<f64> {
    let free = out.size.saturating_sub(out.waiting()?) as usize;
    if free > 0 {
        let data = if speed == 1.0 {
            let d = t.mix(free, tracks, volume);
            *played = t.at;
            d
        } else {
            // Keep `t.at` strictly tracking the decoded media timeline so mute regions stay aligned
            // even while WSOLA stretches and reads ahead; `played` tracks the speaker timeline.
            let mut data = vec![[0f32; 2]; free];
            stretch.fill(&mut data, speed, |n| t.mix(n, tracks, volume));
            *played += free as f64 / RATE * speed;
            data
        };
        out.write(&data)?;
    }
    out.run(true)?;
    Ok(*played - f64::from(out.waiting()?) / RATE * speed)
}

/// Let the moment `t` is at be heard, with soft edges. Ends early once there is a newer one.
fn taste(shared: &Shared, t: &mut Tracks, out: &mut Speaker, jump: u64, tracks: &[Heard], volume: f32) -> Result<()> {
    t.all.iter_mut().for_each(|t| t.gain = Some(0.0));
    let start = Instant::now();
    loop {
        let s = shared.lock();
        let (newer, stop) = (s.jump != jump, s.quit || s.playing);
        drop(s);
        let time = start.elapsed();
        if stop || time > TASTE.1 || (newer && time > TASTE.0) {
            break;
        }
        let room = TASTE_AHEAD.min(out.size).saturating_sub(out.waiting()?);
        if room > 0 {
            out.write(&t.mix(room as usize, tracks, volume))?;
            out.run(true)?;
        }
        std::thread::sleep(Duration::from_millis(4));
    }
    let room = out.size.saturating_sub(out.waiting()?).min(720);
    if room > 0 {
        out.write(&t.mix(room as usize, tracks, 0.0))?; // fades within 10 ms
    }
    while out.waiting()? > 0 && start.elapsed() < TASTE.1 * 2 {
        std::thread::sleep(Duration::from_millis(3));
    }
    Ok(())
}

pub fn run(shared: &Shared, file: &Path) {
    let session = Session::start();
    let mut tracks = session.as_ref().ok().and_then(|_| Tracks::open(file).ok()).filter(|t| !t.all.is_empty());
    let mut speaker: Option<Speaker> = None;
    let mut retry = Instant::now();
    let mut stretch = Stretch::default();
    let mut played = 0.0;
    let (mut jump, mut speed) = (0, 1.0);
    loop {
        let s = shared.lock();
        if s.quit {
            break;
        }
        if s.jump != jump || s.speed != speed {
            let to = if s.jump != jump { s.target } else { s.position() };
            // Not for the first one: that is the clip being opened.
            let hear = (s.taste && !s.playing && jump != 0 && s.jump != jump).then(|| (s.tracks.clone(), s.volume));
            (jump, speed) = (s.jump, s.speed);
            drop(s);
            if let Some(t) = &mut tracks {
                t.jump(to);
            }
            played = to;
            stretch = Stretch::default();
            if speaker.as_mut().is_some_and(|s| s.empty().is_err()) {
                speaker = None;
            }
            shared.change(|s| {
                if s.jump == jump {
                    s.set_clock(to, false);
                }
            });
            if let (Some((heard_as, volume)), Some(t)) = (hear, &mut tracks) {
                if speaker.is_none() && retry <= Instant::now() {
                    retry = Instant::now() + Duration::from_secs(2);
                    speaker = Speaker::open().ok();
                }
                if let Some(out) = &mut speaker {
                    let good = taste(shared, t, out, jump, &heard_as, volume).and_then(|()| out.empty());
                    t.jump(to); // playing begins at the picture that is shown
                    played = to;
                    if good.is_err() {
                        speaker = None;
                    }
                }
            }
            continue;
        }
        if !s.playing || s.jump_shown != s.jump || s.duration <= 0.0 {
            if s.running || speaker.as_ref().is_some_and(|s| s.running) {
                drop(s);
                if speaker.as_mut().is_some_and(|s| s.run(false).is_err()) {
                    speaker = None;
                }
                shared.change(|s| {
                    let p = s.position();
                    s.set_clock(p, false);
                });
                continue;
            }
            shared.wait(s, Duration::from_millis(500));
            continue;
        }
        let (heard_as, volume, duration) = (s.tracks.clone(), s.volume, s.duration);
        let (now, running) = (s.position(), s.running);
        drop(s);

        // No sound card, or none any more: look again now and then; the picture goes on alone.
        if speaker.is_none() && tracks.is_some() && retry <= Instant::now() {
            retry = Instant::now() + Duration::from_secs(2);
            speaker = Speaker::open().ok();
            if let (Some(_), Some(t)) = (&speaker, &mut tracks) {
                t.jump(now);
                played = now;
                stretch = Stretch::default();
            }
        }
        let mut heard = now;
        if let (Some(t), Some(out)) = (&mut tracks, &mut speaker) {
            match feed(t, out, &mut stretch, &mut played, speed, &heard_as, volume) {
                Ok(at) => {
                    heard = at;
                    shared.change(|s| {
                        if s.jump == jump && s.speed == speed {
                            s.set_clock(at, true);
                        }
                    });
                }
                Err(_) => {
                    speaker = None;
                    shared.change(|s| s.set_clock(now, true));
                }
            }
        } else if !running {
            shared.change(|s| s.set_clock(now, true));
        }
        if heard >= duration {
            if let Some(s) = &mut speaker {
                let _ = s.empty();
            }
            shared.change(|s| {
                if s.jump == jump {
                    s.set_clock(duration, false);
                    (s.playing, s.ended) = (false, true);
                }
            });
            continue;
        }
        let s = shared.lock();
        if s.jump == jump && s.playing && !s.quit {
            shared.wait(s, Duration::from_millis(15));
        }
    }
    drop((tracks, speaker)); // before COM goes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sound_is_lined_up_and_converted() {
        // starts too early: the part before the wanted moment is dropped
        let mut t = Track::new(1, RATE, 1);
        t.take(&[0.5; 480], -0.02);
        assert!(t.fresh && t.ready.is_empty());
        t.take(&[0.1, 0.2, 0.3, 0.4], -2.0 / RATE);
        assert_eq!(t.ready, [[0.3; 2], [0.4; 2]]);
        // starts late: silence first; later pieces simply follow
        let mut t = Track::new(1, RATE, 2);
        t.take(&[0.1, 0.2], 2.0 / RATE);
        t.take(&[0.3, 0.4], 9.0);
        assert_eq!(t.ready, [[0.0; 2], [0.0; 2], [0.1, 0.2], [0.3, 0.4]]);
        // another rate keeps its length
        let mut t = Track::new(1, 44_100.0, 1);
        (0..10).for_each(|_| t.take(&[0.5; 4_410], 0.0));
        assert!((47_990..=48_010).contains(&t.ready.len()), "{}", t.ready.len());
        // corrupted huge late PTS is clamped instead of OOM-allocating
        let mut t = Track::new(1, RATE, 2);
        t.take(&[0.1, 0.2], 100_000.0);
        assert_eq!(t.ready.len(), (10.0 * RATE) as usize + 1);
    }

    #[test]
    fn tracks_come_in_the_order_of_the_file() {
        for kind in ["mp4", "mkv"] {
            let file = std::env::temp_dir().join(format!("smc-order-{}.{kind}", std::process::id()));
            // The second track is the only one with sound.
            let made = std::process::Command::new("ffmpeg")
                .args(["-y", "-v", "error", "-f", "lavfi", "-i", "testsrc2=s=320x180:r=30:d=2"])
                .args(["-f", "lavfi", "-i", "anullsrc=r=48000:d=2", "-f", "lavfi", "-i", "sine=r=48000:d=2"])
                .args(["-map", "0", "-map", "1", "-map", "2", "-map", "1", "-map", "1", "-t", "2", "-c:a", "aac"])
                .arg(&file)
                .status();
            let Ok(made) = made else { return eprintln!("skipped: no ffmpeg") };
            assert!(made.success());
            let _session = Session::start().unwrap();
            assert!(ask_backwards().is_ok());
            let loud: Vec<bool> = (0..4)
                .map(|i| {
                    let only: Vec<Heard> = (0..4).map(|k| Heard::at(if k == i { 1.0 } else { 0.0 })).collect();
                    Tracks::open(&file).unwrap().mix(24_000, &only, 1.0).iter().any(|v| v[0].abs() > 0.05)
                })
                .collect();
            assert_eq!(loud, [false, true, false, false]);
            let _ = std::fs::remove_file(file);
        }
    }

    #[test]
    fn mute_regions_do_not_drift_at_non_1x_speed() {
        // Simulate feeding a 2-second clip muted on [0.6, 1.2] through Stretch at 0.5x, 1.5x, and 2.0x.
        let file = std::env::temp_dir().join(format!("smc-stretch-mute-{}.mp4", std::process::id()));
        let made = std::process::Command::new("ffmpeg")
            .args(["-y", "-v", "error", "-f", "lavfi", "-i", "testsrc2=s=160x90:r=30:d=2"])
            .args(["-f", "lavfi", "-i", "sine=f=440:r=48000:d=2"])
            .args(["-map", "0", "-map", "1", "-t", "2", "-c:a", "aac"])
            .arg(&file)
            .status();
        let Ok(made) = made else { return eprintln!("skipped: no ffmpeg") };
        assert!(made.success());
        let _session = Session::start().unwrap();
        let mut h = Heard::at(1.0);
        h.mute(0.6, 1.2);
        let tracks_cfg = [h];
        for speed in [0.5, 1.5, 2.0] {
            let mut t = Tracks::open(&file).unwrap();
            let mut stretch = Stretch::default();
            let mut played = 0.0;
            let mut out = Vec::new();
            let mut buf = vec![[0.0; 2]; 480];
            while played < 1.8 {
                stretch.fill(&mut buf, speed, |n| t.mix(n, &tracks_cfg, 1.0));
                played += buf.len() as f64 / RATE * speed;
                out.extend_from_slice(&buf);
            }
            // Output index corresponding to media time `m` is `m / speed * RATE`.
            let peak_at = |media_t: f64| -> f32 {
                let center = (media_t / speed * RATE) as usize;
                let lo = center.saturating_sub(480);
                let hi = (center + 480).min(out.len());
                out[lo..hi].iter().fold(0f32, |m, p| m.max(p[0].abs()))
            };
            assert!(peak_at(0.3) > 0.05, "audible before mute at {speed}x: {}", peak_at(0.3));
            assert!(peak_at(0.9) < 0.01, "silent in middle of mute at {speed}x: {}", peak_at(0.9));
            assert!(peak_at(1.5) > 0.05, "audible after mute at {speed}x: {}", peak_at(1.5));
        }
        let _ = std::fs::remove_file(file);
    }
}
