//! The worker with SMC's own engine in the place of OBS. Everything the app sees stays the same. Whatever
//! the engine can not do yet, or a PC where it does not work, is left to OBS.

use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use smc_audio::ControlConfig;
use smc_core::config::{CaptureMode, Encoder, CUSTOM};
use smc_engine::{Codec, Engine, Error, Recording, Through, Video, View};
use smc_media::Tools;
use smc_win::apps;
use smc_win::monitor::{self, Monitor};

use crate::clip::free_name;
use crate::options::MIC_TRACK;
use crate::screens::Screens;
use crate::{sentence, Event, Options, Phase, State, Work, Worker, TICK};

/// Two buttons pressed this close together make one save.
const TOGETHER: Duration = Duration::from_millis(200);
/// An engine that ran for so long and then stopped may simply begin again.
const WORKED: Duration = Duration::from_secs(60);
/// No picture after this long means that it does not work here.
const BEGINS_WITHIN: Duration = Duration::from_secs(10);

/// How often it is looked whether the game is in front.
const LOOK_EVERY: Duration = Duration::from_millis(200);
/// H.264 has no wider pictures.
const WIDEST: u32 = 4096;

/// What the finisher has to write before it can cut and file it.
pub enum Make {
    Replay(smc_engine::Taken),
    Recording(Recording),
}

impl Make {
    pub fn write(self, tools: Option<&Tools>, to: &std::path::Path) -> Result<(), Error> {
        match self {
            Make::Replay(t) => t.write(&tools.map_or_else(|| "ffmpeg".into(), |t| t.ffmpeg.clone()), to),
            Make::Recording(r) => r.finish(),
        }
    }
}

pub struct Own {
    engine: Engine,
    began: Instant,
    /// What it was told to listen to.
    hears: ControlConfig,
    recording: Option<(Recording, PathBuf)>,
    /// Lengths asked for, and since when.
    pressed: Option<(Vec<u32>, Instant)>,
    /// Debounce timer for second-screen replay saves.
    second_pressed: Option<Instant>,
    /// When to automatically retry starting the second-screen buffer after a disconnect/sleep error.
    second_retry: Option<Instant>,
    screens: Screens,
    on: Monitor,
    looked: Instant,
    how: String,
}

fn video(o: &Options, m: &Monitor) -> Video {
    let q = o.fixed.quality;
    let codec = match q.encoder {
        Encoder::Hevc => Codec::Hevc,
        Encoder::Av1 => Codec::Av1,
        Encoder::Nvenc | Encoder::X264 => Codec::H264,
    };
    let (mut width, mut height) = o.setup(m, &[]).video_size();
    if codec == Codec::H264 && width > WIDEST {
        (width, height) = (WIDEST, (height * WIDEST / width) & !1);
    }
    Video {
        width,
        height,
        fps: q.fps,
        bits: q.bitrate_kbps * 1000,
        key_every: q.fps / 2, // a replay may be so much shorter than asked
        pointer: true,
        sound_bits: q.audio_kbps * 1000,
        codec,
        // "Light" names the processor because of OBS. Only who chose it by hand means it.
        through: if q.encoder == Encoder::X264 && q.key == CUSTOM { Through::Processor } else { Through::Best },
        clean_mic: o.fixed.mic_noise_filter,
    }
}

/// For the settings page: what is made, and by whom.
fn how(v: &Video, found: &smc_engine::Found) -> String {
    let by = if found.on_card { found.by.trim_end_matches(" MFT").to_string() } else { "your processor".into() };
    let instead = if found.codec == v.codec { String::new() } else { format!(" (this PC can not make {})", v.codec.name()) };
    let mbit = f64::from(v.bits) / 1e6;
    format!("{}{instead}  ·  {by}  ·  {}×{}  ·  {} fps  ·  {mbit:.0} Mbit/s", found.codec.name(), v.width, v.height, v.fps)
}

/// What is seen with Game Only: the game while it is in front, else nothing.
fn only_game(game: Option<u32>, on: &Monitor) -> View {
    let Some(w) = apps::foreground().filter(|w| Some(w.pid) == game) else { return View::Nothing };
    if w.fullscreen {
        return View::All;
    }
    let [x, y, width, height] = w.inside;
    View::Part([x - on.x, y - on.y, width, height])
}

impl Worker {
    /// Start our engine if the user wishes for it. The error says why OBS has to do it.
    pub(crate) fn begin_own(&mut self) -> Result<(), String> {
        if let Some(why) = &self.own_failed {
            return Err(why.clone());
        }
        self.own_folder_ready()?;
        self.playing.look();
        if self.replay_wanted {
            self.own = Some(self.own_engine()?);
        }
        let phase = if self.replay_wanted { Phase::Starting } else { Phase::Ready };
        self.set_state(|s| {
            *s = State { phase, recording: None, replay: false, game: s.game.take(), talking: s.talking, own: true, why_not_own: None, how: String::new() };
        });
        Ok(())
    }

    fn own_folder_ready(&self) -> Result<(), String> {
        std::fs::create_dir_all(&self.options.fixed.clips_dir).map_err(|e| format!("the clips folder can not be used: {e}"))?;
        self.tools.as_ref().map(drop).ok_or_else(|| "ffmpeg is missing".into())
    }

    fn own_engine(&self) -> Result<Own, String> {
        let screen = monitor::primary().ok_or("no monitor found")?;
        let (hears, video) = (self.own_hears(), video(&self.options, &screen));
        let dir = self.options.fixed.audio_dir.with_file_name(crate::REPLAY_DIR);
        let ffmpeg = self.tools.as_ref().map(|t| t.ffmpeg.clone()).unwrap_or_default();
        let on = screen.clone();
        let engine = Engine::start(screen, video.clone(), hears.clone(), &dir, self.options.buffer_secs(), &ffmpeg)
            .map_err(|e| e.to_string())?;
        let (how, now) = (how(&video, engine.found()), Instant::now());
        let mut second_retry = None;
        if self.options.second_monitor && self.replay_wanted {
            if let Some(m2) = monitor::all().get(1).cloned() {
                if let Err(e) = engine.start_second(m2.clone(), self::video(&self.options, &m2), self.options.second_monitor_secs) {
                    self.problem(format!("Second screen replay could not start: {e}"));
                    second_retry = Some(Instant::now() + Duration::from_secs(10));
                }
            } else {
                self.problem("No second screen found");
                second_retry = Some(Instant::now() + Duration::from_secs(10));
            }
        }
        Ok(Own {
            engine,
            began: now,
            hears,
            recording: None,
            pressed: None,
            second_pressed: None,
            second_retry,
            screens: Screens::default(),
            on,
            looked: now,
            how,
        })
    }

    fn own_hears(&self) -> ControlConfig {
        let levels = self.options.levels;
        let mut c = self.options.audio(self.playing.game());
        c.gains = levels.map(|l| l.percent.min(100) as f32 / 100.0);
        c.mutes = levels.map(|l| l.muted);
        let ptt_muted = self.options.push_to_talk.is_some() && !self.talking;
        c.mutes[MIC_TRACK] |= ptt_muted;
        c.mic_ptt_muted = ptt_muted;
        c
    }

    /// One round with our engine.
    pub(crate) fn serve_own(&mut self) {
        std::thread::sleep(TICK);
        if let Some(talking) = self.talk_rx.try_iter().last() {
            self.talking = talking;
        }
        let talking = self.talking;
        self.set_state(|s| s.talking = talking);
        let hears = self.own_hears();
        let follow = self.options.follow_mouse;
        let only = self.options.fixed.capture == CaptureMode::Game;
        let place = self.playing.place.filter(|_| only || self.options.fixed.capture == CaptureMode::Auto);
        let game = self.playing.game().map(|g| g.pid);
        let Some(own) = &mut self.own else { return };
        if let Some(e) = own.engine.problem() {
            return self.own_lost(&e);
        }
        if let Some(e) = own.engine.second_problem() {
            own.engine.stop_second();
            own.second_retry = Some(Instant::now() + Duration::from_secs(5));
            (self.emit)(Event::Problem(format!("Second screen replay interrupted ({e}); retrying automatically")));
        }
        if self.options.second_monitor
            && self.replay_wanted
            && !own.engine.second_active()
            && own.second_retry.is_some_and(|t| Instant::now() >= t)
        {
            if let Some(m2) = monitor::all().get(1).cloned() {
                let v2 = video(&self.options, &m2);
                match own.engine.start_second(m2, v2, self.options.second_monitor_secs) {
                    Ok(()) => own.second_retry = None,
                    Err(_) => own.second_retry = Some(Instant::now() + Duration::from_secs(10)),
                }
            } else {
                own.second_retry = Some(Instant::now() + Duration::from_secs(10));
            }
        }
        if !own.engine.runs() {
            if own.began.elapsed() > BEGINS_WITHIN {
                self.own_lost(&Error::Driver("no picture comes".into()));
            }
            return;
        }
        if own.hears != hears {
            own.hears = hears.clone();
            own.engine.hear(hears);
        }
        // A game is recorded where it is. OBS lays its picture over the main monitor instead.
        if let Some(m) = own.screens.wish(follow, place) {
            own.on = m.clone();
            own.engine.look_at(m);
        }
        if only && own.looked.elapsed() >= LOOK_EVERY {
            own.looked = Instant::now();
            own.engine.show(only_game(game, &own.on));
        }
        let due = own.pressed.take_if(|(_, t)| t.elapsed() >= TOGETHER);
        let due_second = own.second_pressed.take_if(|t| t.elapsed() >= TOGETHER).is_some();
        let broke = own.recording.as_mut().is_some_and(|(r, _)| r.broke());
        let (replay, how) = (self.replay_wanted, own.how.clone());
        self.set_state(|s| (s.phase, s.replay, s.how) = (Phase::Ready, replay, how));
        if let Some((lengths, _)) = due {
            self.own_save(lengths);
        }
        if due_second {
            self.own_save_second_now();
        }
        if broke {
            self.own_end_recording();
        }
    }

    pub(crate) fn own_press(&mut self, secs: u32) {
        if let Some(own) = &mut self.own {
            own.pressed.get_or_insert_with(|| (vec![], Instant::now())).0.push(secs);
        }
    }

    fn own_save(&mut self, mut lengths: Vec<u32>) {
        lengths.sort_unstable_by(|a, b| b.cmp(a));
        lengths.dedup();
        let Some(taken) = self.own.as_ref().map(|o| o.engine.take(lengths[0])) else { return };
        match taken {
            Ok(t) => self.own_finish(Make::Replay(t), self.own_name("Replay "), lengths),
            Err(e) => self.problem(format!("Nothing saved: {e}")),
        }
    }

    fn own_finish(&self, make: Make, raw: PathBuf, lengths: Vec<u32>) {
        let job = self.job(raw, self.playing.clip_name(), lengths, Instant::now());
        let _ = self.jobs.send(Work { make: Some(make), job });
    }

    pub(crate) fn own_save_second(&mut self) {
        if let Some(own) = &mut self.own {
            // Debounce rapid key presses just like primary replay buttons.
            if own.second_pressed.is_none() {
                own.second_pressed = Some(Instant::now());
            }
        }
    }

    fn own_save_second_now(&mut self) {
        let secs = self.options.second_monitor_secs;
        let Some(taken) = self.own.as_ref().map(|o| o.engine.take_second(secs)) else { return };
        match taken {
            Ok(t) => {
                (self.emit)(Event::SavingSecond { secs });
                let raw = self.own_name("Replay ");
                let job = self.job(raw, "Screen 2".into(), vec![secs], Instant::now());
                let _ = self.jobs.send(Work { make: Some(Make::Replay(t)), job });
            }
            Err(e) => self.problem(format!("Nothing saved: {e}")),
        }
    }

    /// The names OBS gives.
    fn own_name(&self, before: &str) -> PathBuf {
        let t = smc_win::screen::local(SystemTime::now());
        let when = format!("{}-{:02}-{:02} {:02}-{:02}-{:02}", t.year, t.month, t.day, t.hour, t.minute, t.second);
        let kind = if self.options.fixed.quality.mkv { "mkv" } else { "mp4" };
        free_name(&self.options.fixed.clips_dir.join(format!("{before}{when}.{kind}")))
    }

    pub(crate) fn own_toggle_record(&mut self) {
        if self.state.recording.is_some() {
            return self.own_end_recording();
        }
        if let Err(e) = self.own_record() {
            self.problem(format!("Not recording: {e}"));
        }
    }

    fn own_record(&mut self) -> Result<(), String> {
        self.own_folder_ready()?;
        // With instant replay off nothing runs until now.
        if self.own.is_none() {
            self.own = Some(self.own_engine()?);
        }
        let to = self.own_name("");
        let (Some(own), Some(tools)) = (&mut self.own, &self.tools) else { return Ok(()) };
        own.recording = Some((own.engine.record(&tools.ffmpeg, &to).map_err(|e| e.to_string())?, to));
        self.set_state(|s| s.recording = Some(Instant::now()));
        (self.emit)(Event::RecordingStarted);
        Ok(())
    }

    fn own_end_recording(&mut self) {
        if let Some((r, to)) = self.own.as_mut().and_then(|o| o.recording.take()) {
            r.end();
            self.own_finish(Make::Recording(r), to, vec![]);
        }
        self.set_state(|s| s.recording = None);
        if !self.replay_wanted {
            self.own = None;
        }
    }

    pub(crate) fn own_switch_replay(&mut self) {
        if !self.replay_wanted {
            if self.state.recording.is_none() {
                self.own_save_what_waits();
                self.own = None;
            } else if let Some(o) = &self.own {
                o.engine.stop_second();
            }
            self.set_state(|s| s.replay = false);
        } else if self.own.is_none() {
            self.set_state(|s| s.phase = Phase::Starting);
            match self.own_engine() {
                Ok(o) => self.own = Some(o),
                Err(e) => self.own_gives_up(e),
            }
        } else {
            self.own_configured();
        }
    }

    pub(crate) fn own_configured(&mut self) {
        if let Some(o) = &mut self.own {
            o.engine.keep(self.options.buffer_secs());
            if self.options.second_monitor && self.replay_wanted {
                let secs = self.options.second_monitor_secs;
                match monitor::all().get(1).cloned() {
                    Some(m2) if o.engine.second_monitor().as_ref() == Some(&m2) => {
                        o.engine.keep_second(secs);
                        o.second_retry = None;
                    }
                    Some(m2) => {
                        let v2 = video(&self.options, &m2);
                        if let Err(e) = o.engine.start_second(m2, v2, secs) {
                            o.second_retry = Some(Instant::now() + Duration::from_secs(10));
                            self.problem(format!("Second screen replay could not start: {e}"));
                        } else {
                            o.second_retry = None;
                        }
                    }
                    None => {
                        o.engine.stop_second();
                        o.second_retry = Some(Instant::now() + Duration::from_secs(10));
                        self.problem("No second screen found");
                    }
                }
            } else {
                o.engine.stop_second();
                o.second_retry = None;
            }
        }
    }

    fn own_save_what_waits(&mut self) {
        if let Some((lengths, _)) = self.own.as_mut().and_then(|o| o.pressed.take()) {
            self.own_save(lengths);
        }
        if self.own.as_mut().and_then(|o| o.second_pressed.take()).is_some() {
            self.own_save_second_now();
        }
    }

    /// Finish everything and stop. The finisher still writes what was taken.
    pub(crate) fn close_own(&mut self) {
        self.own_save_what_waits();
        if self.state.recording.is_some() {
            self.own_end_recording();
        }
        self.own = None;
    }

    /// The engine stopped by itself.
    fn own_lost(&mut self, e: &Error) {
        let worked = self.own.as_ref().is_some_and(|o| o.began.elapsed() > WORKED);
        let recorded = self.state.recording.is_some();
        self.close_own();
        if recorded {
            self.problem(format!("The recording ended early ({e}). What it has so far is kept."));
        }
        if worked || matches!(e, Error::Paused) {
            self.begin();
        } else {
            self.own_gives_up(e.to_string());
        }
    }

    fn own_gives_up(&mut self, why: String) {
        self.problem(sentence(&format!("SMC's own recorder does not work here ({why}). OBS records instead.")));
        self.own_failed = Some(why);
        self.begin();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smc_store::Settings;
    use std::path::Path;

    #[test]
    fn the_engine_gets_what_the_user_chose() {
        let o = |f: &dyn Fn(&mut Settings)| {
            let mut s = Settings::default();
            f(&mut s);
            Options::new(&s, Path::new("C:/none"), Path::new("C:/data"))
        };
        assert!(o(&|_| ()).fixed.own_engine, "the usual way");
        let wide = Monitor { width: 5120, height: 1440, ..Default::default() };
        let v = video(&o(&|s| s.quality_preset = "low".into()), &wide);
        assert_eq!((v.width, v.height, v.fps, v.through), (2560, 720, 30, Through::Best));
        let v = video(&o(&|s| s.quality_preset = "ultra".into()), &wide);
        assert_eq!((v.width, v.height), (4096, 1152));
        let found = smc_engine::Found { codec: Codec::H264, by: "AMD H.264 Encoder MFT".into(), on_card: true };
        let text = how(&Video { codec: Codec::Av1, ..v }, &found);
        assert_eq!(text, "H.264 (this PC can not make AV1)  ·  AMD H.264 Encoder  ·  4096×1152  ·  60 fps  ·  30 Mbit/s");
    }
}
