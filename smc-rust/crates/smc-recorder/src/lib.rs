//! The recorder: one worker thread that owns OBS (or our own engine, see `own`) and the shortcuts, and one that finishes clips.
//! The app sends commands and receives `Event`s; it never waits for OBS.

pub mod clip;
pub mod options;
mod own;
pub mod playing;
mod screens;

use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use smc_audio::ControlChannel;
use smc_core::config::{CaptureMode, Encoder};
use smc_json::Value;
use smc_media::Tools;
use smc_obs::engine::{EngineConfig, EngineError};
use smc_obs::replay::ReplayService;
use smc_obs::supervisor::{Change, Supervisor};
use smc_obs::{Event as ObsEvent, ObsClient, ObsError};
use smc_win::keys::PushToTalk;
use smc_win::pc::PcInfo;
use smc_win::snip::Snip;
use smc_win::HotkeyManager;

use clip::Job;
pub use options::Options;
use options::{
    INPUTS, KEY_COPY_CLIP, KEY_FOLLOW, KEY_LAST_CLIP, KEY_MARK, KEY_MIC_MODE, KEY_MIC_MUTE, KEY_OPEN, KEY_RECORD,
    KEY_DRAW_SHOT, KEY_LAST_SHOT, KEY_REPLAY_SWITCH, KEY_SECOND_SAVE, KEY_SECOND_TOGGLE, KEY_SHOT, KEY_SHOT_AREA, KEY_TO_PHONE, MIC_TRACK,
};
use playing::Playing;
use screens::Screens;

/// Name of SMC's own OBS profile and scene collection.
const PROFILE: &str = "SMC";
const TICK: Duration = Duration::from_millis(50);
const LOOK_EVERY: Duration = Duration::from_secs(2);
const OBS_LOADS_WITHIN: Duration = Duration::from_secs(40);
const SAVE_WITHIN: Duration = Duration::from_secs(15);
/// In SMC's own folder: where our engine keeps the replay.
const REPLAY_DIR: &str = "replay";
/// So many marked moments are kept for the next clips.
const MOMENTS: usize = 500;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    Starting,
    Ready,
    /// Stopped for good; `Recorder::retry` starts over.
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct State {
    pub phase: Phase,
    /// Since when a normal recording runs.
    pub recording: Option<Instant>,
    /// The instant-replay buffer runs.
    pub replay: bool,
    /// The game being played, if there is one.
    pub game: Option<String>,
    /// The push-to-talk key is held.
    pub talking: bool,
    /// SMC's own engine records, not OBS.
    pub own: bool,
    /// Why not, although the user wishes for it.
    pub why_not_own: Option<String>,
    /// What our engine makes: "H.264 · NVIDIA NVENC · 1920×1080 · 60 fps · 18 Mbit/s".
    pub how: String,
}

/// What the finisher gets.
struct Work {
    /// With our engine the file must be written first.
    make: Option<own::Make>,
    job: Job,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    State(State),
    /// A replay button was pressed and OBS is writing the file.
    Saving { secs: u32 },
    /// The second-monitor replay shortcut was pressed.
    SavingSecond { secs: u32 },
    RecordingStarted,
    /// `marks`: the moments in each clip that were marked while it was recorded.
    Saved { clips: Vec<PathBuf>, game: String, replay_secs: Option<u32>, marks: Vec<(PathBuf, Vec<f64>)> },
    Problem(String),
    /// The "open SMC" shortcut.
    Open,
    /// The shortcut that switches between "always" and push-to-talk. The settings decide.
    SwitchMic,
    /// The shortcut that marks a moment; false: nothing is being recorded.
    Marked(bool),
    /// More shortcuts for what the app does itself.
    OpenLast,
    CopyLast,
    MuteMic,
    SwitchFollow,
    SwitchSecondMonitor,
    OpenLastShot,
    DrawOnLastShot,
    /// The newest clip or picture.
    LastToPhone,
    /// A shortcut for a screenshot: a part of the screen, or all of it. `game`: what is being played.
    Shoot { area: bool, game: String },
}

enum Cmd {
    Save,
    SaveLast(u32),
    SaveSecond,
    Record,
    Configure(Box<Options>),
    /// Release the shortcuts while the user records a new one.
    PauseKeys(bool),
    Retry,
    Quit,
}

pub struct Recorder {
    tx: Sender<Cmd>,
    thread: Option<JoinHandle<()>>,
}

type Emit = Arc<dyn Fn(Event) + Send + Sync>;

impl Recorder {
    /// `emit` is called from the recorder's threads and must not block.
    pub fn start(options: Options, emit: impl Fn(Event) + Send + Sync + 'static) -> std::io::Result<Recorder> {
        let (tx, rx) = channel();
        let emit: Emit = Arc::new(emit);
        let (jobs, finisher) = start_finisher(emit.clone())?;
        let thread = std::thread::Builder::new().name("smc-recorder".into()).spawn(move || {
            Worker::new(options, emit, jobs).run(&rx);
            let _ = finisher.join(); // the worker dropped `jobs`: the last clips get finished
        })?;
        Ok(Recorder { tx, thread: Some(thread) })
    }

    fn send(&self, c: Cmd) {
        let _ = self.tx.send(c); // an error means it is shutting down
    }

    /// Save the replay length of the main button.
    pub fn save(&self) {
        self.send(Cmd::Save);
    }
    pub fn save_last(&self, secs: u32) {
        self.send(Cmd::SaveLast(secs));
    }
    /// Save the replay of the second monitor.
    pub fn save_second(&self) {
        self.send(Cmd::SaveSecond);
    }
    /// Start or stop a normal recording.
    pub fn toggle_record(&self) {
        self.send(Cmd::Record);
    }
    pub fn configure(&self, o: Options) {
        self.send(Cmd::Configure(Box::new(o)));
    }
    pub fn pause_keys(&self, pause: bool) {
        self.send(Cmd::PauseKeys(pause));
    }
    pub fn retry(&self) {
        self.send(Cmd::Retry);
    }
    /// Finish the running recording and every clip, then close OBS. Blocks until done.
    pub fn stop(mut self) {
        self.shut_down();
    }

    fn shut_down(&mut self) {
        self.send(Cmd::Quit);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.shut_down();
    }
}

fn start_finisher(emit: Emit) -> std::io::Result<(Sender<Work>, JoinHandle<()>)> {
    let (tx, rx) = channel::<Work>();
    let thread = std::thread::Builder::new().name("smc-clips".into()).spawn(move || {
        for Work { make, job } in rx {
            let tools = find_tools();
            if let Some(Err(e)) = make.map(|m| m.write(tools.as_ref(), &job.raw)) {
                emit(Event::Problem(sentence(&e.to_string())));
                if std::fs::metadata(&job.raw).map_or(0, |f| f.len()) == 0 {
                    let _ = std::fs::remove_file(&job.raw);
                    continue;
                }
            }
            let done = clip::finish(tools.as_ref(), &job);
            if !done.clips.is_empty() {
                let replay_secs = job.lengths.first().copied();
                let marks = tools.filter(|_| !job.marks.is_empty()).map(|t| marked(&t, &done.clips, &job.marks));
                emit(Event::Saved { clips: done.clips, game: job.game, replay_secs, marks: marks.unwrap_or_default() });
            }
            if let Some(p) = done.problem {
                emit(Event::Problem(p));
            }
        }
    })?;
    Ok((tx, thread))
}

fn find_tools() -> Option<Tools> {
    let here = std::env::current_exe().ok().and_then(|p| p.parent().map(PathBuf::from)).unwrap_or_default();
    Tools::locate(&here)
}

/// Where the marked moments are in each clip.
fn marked(t: &Tools, clips: &[PathBuf], before_end: &[f64]) -> Vec<(PathBuf, Vec<f64>)> {
    let length = |c: &PathBuf| t.probe(c).map_or(0.0, |i| i.duration);
    let in_clip = |long: f64| before_end.iter().map(|b| long - b).filter(|at| *at >= 0.0).collect::<Vec<_>>();
    clips.iter().map(|c| (c.clone(), in_clip(length(c)))).filter(|(_, m)| !m.is_empty()).collect()
}

struct Worker {
    options: Options,
    emit: Emit,
    jobs: Sender<Work>,
    /// Our own engine, if it is the one that records. `None` too while nothing is to be recorded.
    own: Option<own::Own>,
    /// What went wrong with it on this PC.
    own_failed: Option<String>,
    tools: Option<Tools>,
    /// `None` after giving up because OBS can not even be prepared.
    obs: Option<Supervisor>,
    client: Option<ObsClient>,
    /// OBS is loading; give up on it at this time.
    loading_until: Option<Instant>,
    replays: ReplayService,
    /// A save was sent: what it is filed under, and when.
    saving: Option<(String, Instant)>,
    /// The user wants the instant-replay buffer.
    replay_wanted: bool,
    /// What this PC can not encode with.
    failed: Vec<Encoder>,
    state: State,
    playing: Playing,
    screens: Screens,
    /// When the user marked something.
    moments: Vec<Instant>,
    /// The running recording was told to end.
    ending: Option<Instant>,
    looked: Option<Instant>,
    audio: ControlChannel,
    keys: Option<HotkeyManager>,
    key_rx: Receiver<u32>,
    key_tx: Sender<u32>,
    /// Takes Print Screen and Win + Shift + S from Windows.
    snip: Option<Snip>,
    talk: Option<PushToTalk>,
    talk_tx: Sender<bool>,
    talk_rx: Receiver<bool>,
    talking: bool,
    clock: Instant,
}

impl Worker {
    fn new(options: Options, emit: Emit, jobs: Sender<Work>) -> Worker {
        let (key_tx, key_rx) = channel();
        let (talk_tx, talk_rx) = channel();
        let keys = HotkeyManager::start(key_tx.clone());
        if let Err(e) = &keys {
            emit(Event::Problem(format!("shortcuts do not work: {e}")));
        }
        let nvidia = PcInfo::detect().nvidia;
        smc_engine::ring::clear(&options.fixed.audio_dir.with_file_name(REPLAY_DIR));
        let mut w = Worker {
            own: None,
            own_failed: None,
            tools: find_tools(),
            audio: ControlChannel::new(&options.fixed.audio_dir),
            options,
            emit,
            jobs,
            obs: None,
            client: None,
            loading_until: None,
            replays: ReplayService::new(),
            saving: None,
            replay_wanted: true,
            failed: if nvidia { vec![] } else { vec![Encoder::Nvenc, Encoder::Hevc, Encoder::Av1] },
            state: State {
                phase: Phase::Starting, recording: None, replay: false, game: None, talking: false, own: false, why_not_own: None, how: String::new(),
            },
            playing: Playing::default(),
            screens: Screens::default(),
            moments: vec![],
            ending: None,
            looked: None,
            keys: keys.ok(),
            key_rx,
            key_tx,
            snip: None,
            talk: None,
            talk_tx,
            talk_rx,
            talking: false,
            clock: Instant::now(),
        };
        w.listen();
        w.begin();
        w
    }

    fn run(mut self, rx: &Receiver<Cmd>) {
        loop {
            for c in rx.try_iter().collect::<Vec<_>>() {
                match c {
                    Cmd::Save => self.save(self.options.main_secs()),
                    Cmd::SaveLast(secs) => self.save(secs),
                    Cmd::SaveSecond => self.save_second(),
                    Cmd::Record => self.toggle_record(),
                    Cmd::Configure(o) => self.configure(*o),
                    Cmd::PauseKeys(p) => {
                        if let Some(k) = &self.keys {
                            if p { k.pause() } else { drop(k.resume()) }
                        }
                        if p { self.snip = None } else { self.take_windows_keys() }
                    }
                    Cmd::Retry => self.retry(),
                    Cmd::Quit => {
                        self.close();
                        return;
                    }
                }
            }
            for id in self.key_rx.try_iter().collect::<Vec<_>>() {
                match id {
                    KEY_RECORD => self.toggle_record(),
                    KEY_OPEN => (self.emit)(Event::Open),
                    KEY_REPLAY_SWITCH => self.switch_replay(),
                    KEY_MIC_MODE => (self.emit)(Event::SwitchMic),
                    KEY_MARK => self.mark(),
                    KEY_LAST_CLIP => (self.emit)(Event::OpenLast),
                    KEY_COPY_CLIP => (self.emit)(Event::CopyLast),
                    KEY_MIC_MUTE => (self.emit)(Event::MuteMic),
                    KEY_FOLLOW => (self.emit)(Event::SwitchFollow),
                    KEY_SECOND_SAVE => self.save_second(),
                    KEY_SECOND_TOGGLE => (self.emit)(Event::SwitchSecondMonitor),
                    KEY_LAST_SHOT => (self.emit)(Event::OpenLastShot),
                    KEY_DRAW_SHOT => (self.emit)(Event::DrawOnLastShot),
                    KEY_TO_PHONE => (self.emit)(Event::LastToPhone),
                    KEY_SHOT | KEY_SHOT_AREA => {
                        self.playing.look();
                        (self.emit)(Event::Shoot { area: id == KEY_SHOT_AREA, game: self.playing.clip_name() });
                    }
                    _ => {
                        if let Some(secs) = self.options.slot_secs(id) {
                            self.save(secs);
                        }
                    }
                }
            }
            self.look();
            if self.state.own {
                self.serve_own();
                continue;
            }
            self.watch_obs();
            if let Some(e) = self.obs.as_ref().and_then(Supervisor::engine) {
                e.give_back_keyboard();
            }
            if self.client.is_some() {
                if let Err(e) = self.serve() {
                    self.obs_error(e);
                }
            } else {
                std::thread::sleep(TICK);
            }
        }
    }

    // ------------------------------------------------------------------------------ OBS itself

    fn set_state(&mut self, change: impl FnOnce(&mut State)) {
        let mut s = self.state.clone();
        change(&mut s);
        if s != self.state {
            self.state = s.clone();
            (self.emit)(Event::State(s));
        }
    }

    fn problem(&self, text: impl Into<String>) {
        (self.emit)(Event::Problem(text.into()));
    }

    /// Start our engine, or write OBS's files; the supervisor starts it with the next tick.
    fn begin(&mut self) {
        let wish = self.options.fixed.own_engine.then(|| self.begin_own());
        if matches!(wish, Some(Ok(()))) {
            return;
        }
        let why_not_own = wish.and_then(Result::err);
        let config = EngineConfig { profile: PROFILE.into(), ..EngineConfig::new(&self.options.fixed.engine) };
        let written = self.prepare(&config);
        self.set_state(|s| {
            let phase = match &written {
                Ok(()) => Phase::Starting,
                Err(e) => Phase::Failed(e.clone()),
            };
            *s = State { phase, recording: None, replay: false, game: s.game.take(), talking: s.talking, own: false, why_not_own, how: String::new() };
        });
        self.obs = written.is_ok().then(|| Supervisor::new(config));
    }

    fn prepare(&mut self, config: &EngineConfig) -> Result<(), String> {
        let o = &self.options;
        if !config.root.join("bin/64bit/obs64.exe").is_file() {
            return Err("The recorder files are missing".into());
        }
        std::fs::create_dir_all(&o.fixed.clips_dir).map_err(|e| format!("The clips folder can not be used: {e}"))?;
        let screen = smc_win::monitor::primary().ok_or("No monitor found")?;
        let setup = o.setup(&screen, &self.failed);
        let mut scenes = setup.scenes(PROFILE);
        o.wire_audio(&mut scenes);
        setup.write(&config.config_dir(), PROFILE, &scenes).map_err(|e| format!("The recorder can not be set up: {e}"))?;
        // The plugin must find its instructions (above all "microphone off") when it starts. A game that
        // runs already must be among them, or its sound begins on the track of the other programs.
        self.playing.look();
        self.audio = ControlChannel::new(&o.fixed.audio_dir);
        self.audio
            .write(&o.audio(self.playing.game()))
            .map_err(|e| format!("The audio settings can not be written: {e}"))?;
        Ok(())
    }

    fn watch_obs(&mut self) {
        let Some(obs) = &mut self.obs else { return };
        match obs.tick() {
            Some(Change::Started) => self.loading_until = Some(Instant::now() + OBS_LOADS_WITHIN),
            Some(Change::Died { code, retry_in }) => {
                let was_recording = self.state.recording.is_some();
                self.lost_obs();
                if was_recording {
                    self.problem("The recorder crashed. The recording so far is in your clips folder.");
                }
                self.after_failure(format!("The recorder keeps closing (code {code:#x})"), retry_in.is_some());
            }
            Some(Change::StartFailed { error, retry_in }) => {
                self.lost_obs();
                // Waiting does not free a port another SMC is using, but it may be closing right now.
                self.after_failure(sentence(&error.to_string()), retry_in.is_some());
            }
            None => {}
        }
        if self.client.is_none() && self.loading_until.is_some() {
            self.try_connect();
        }
    }

    fn after_failure(&mut self, why: String, trying_again: bool) {
        if !trying_again {
            self.problem(why.clone());
        }
        self.set_state(|s| s.phase = if trying_again { Phase::Starting } else { Phase::Failed(why) });
    }

    fn lost_obs(&mut self) {
        self.client = None;
        self.loading_until = None;
        self.saving = None;
        self.ending = None;
        self.screens = Screens::default(); // OBS begins with the main one again
        self.replays = ReplayService::new();
        self.set_state(|s| {
            (s.phase, s.recording, s.replay) = (Phase::Starting, None, false);
        });
    }

    /// In small steps, so the shortcuts and the window keep working while OBS loads.
    fn try_connect(&mut self) {
        let Some(engine) = self.obs.as_ref().and_then(Supervisor::engine) else { return };
        match engine.connect(Duration::from_millis(250)) {
            Ok(client) => {
                self.client = Some(client);
                self.loading_until = None;
                if let Err(e) = self.connected() {
                    self.obs_error(e);
                }
            }
            Err(EngineError::Exited(_)) => {} // the supervisor reports it
            Err(e) => {
                if self.loading_until.is_some_and(|t| Instant::now() >= t) {
                    self.problem(format!("The recorder does not answer ({e}); restarting it"));
                    engine.kill();
                    self.loading_until = None;
                }
            }
        }
    }

    fn connected(&mut self) -> Result<(), ObsError> {
        let (secs, kbps) = (self.options.buffer_secs(), self.options.fixed.quality.bitrate_kbps);
        let Some(obs) = &mut self.client else { return Ok(()) };
        if self.replay_wanted {
            match obs.ensure_replay_length(secs, kbps) {
                Ok(_) => {}
                // The most likely reason by far: the graphics card's encoder does not work here.
                Err(ObsError::VerifyFailed(_) | ObsError::Request { .. })
                    if self.options.encoder(&self.failed) != Encoder::X264 =>
                {
                    self.failed.push(self.options.encoder(&self.failed));
                    self.problem(if self.options.encoder(&self.failed) == Encoder::X264 {
                        "The graphics card can not record; using the processor instead"
                    } else {
                        "The graphics card can not record in that format; using H.264 instead"
                    });
                    self.close();
                    self.begin();
                    return Ok(());
                }
                Err(e) => return Err(e),
            }
        }
        for (i, (input, level)) in INPUTS.iter().zip(self.options.levels).enumerate() {
            let silent = i == MIC_TRACK && self.options.push_to_talk.is_some() && !self.talking;
            obs.set_input_volume(input, level.percent)?;
            obs.set_input_mute(input, level.muted || silent)?;
        }
        let replay = self.replay_wanted;
        let recording = obs.record_active()?;
        self.set_state(|s| {
            s.phase = Phase::Ready;
            s.replay = replay;
            s.recording = recording.then(|| s.recording.unwrap_or_else(Instant::now));
        });
        Ok(())
    }

    /// One round with a connected OBS; waits for events for one tick.
    fn serve(&mut self) -> Result<(), ObsError> {
        let Some(obs) = &mut self.client else { return Ok(()) };
        if let Some(talking) = self.talk_rx.try_iter().last() {
            self.talking = talking;
            if self.talk.is_some() {
                obs.set_input_mute(INPUTS[MIC_TRACK], !talking || self.options.levels[MIC_TRACK].muted)?;
            }
        }
        // `Some(0)`: a save was sent just now.
        if self.replays.tick(obs, self.clock.elapsed().as_millis() as u64)? == Some(0) {
            self.saving = Some((self.playing.clip_name(), Instant::now()));
        }
        let game = self.playing.place.filter(|_| self.options.fixed.capture == CaptureMode::Auto);
        self.screens.tick(obs, self.options.follow_mouse, game)?;
        if let Some(e) = obs.next_event(TICK)? {
            self.on_event(&e);
        }
        if self.saving.as_ref().is_some_and(|(_, t)| t.elapsed() > SAVE_WITHIN) {
            self.saving = None;
            self.problem("The replay was not saved: the recorder did not answer");
        }
        let talking = self.talking;
        self.set_state(|s| s.talking = talking);
        Ok(())
    }

    fn on_event(&mut self, e: &ObsEvent) {
        if let Some(saved) = self.replays.on_event(e) {
            let (game, end) = self.saving.take().unwrap_or_else(|| (self.playing.clip_name(), Instant::now()));
            self.finish(saved.path.into(), game, saved.lengths, end);
            return;
        }
        let state = e.data.get("outputState").and_then(Value::as_str).unwrap_or("");
        match e.kind.as_str() {
            "RecordStateChanged" if state.ends_with("_STARTED") => {
                self.set_state(|s| s.recording = Some(Instant::now()));
                (self.emit)(Event::RecordingStarted);
            }
            "RecordStateChanged" if state.ends_with("_STOPPING") => self.ending = Some(Instant::now()),
            "RecordStateChanged" if state.ends_with("_STOPPED") => {
                let end = self.ending.take().unwrap_or_else(Instant::now);
                self.set_state(|s| s.recording = None);
                if let Some(path) = e.data.get("outputPath").and_then(Value::as_str).filter(|p| !p.is_empty()) {
                    self.finish(path.into(), self.playing.clip_name(), vec![], end);
                }
            }
            "ReplayBufferStateChanged" if state.ends_with("_STARTED") => self.set_state(|s| s.replay = true),
            "ReplayBufferStateChanged" if state.ends_with("_STOPPED") => self.set_state(|s| s.replay = false),
            _ => {}
        }
    }

    fn finish(&self, raw: PathBuf, game: String, lengths: Vec<u32>, end: Instant) {
        let _ = self.jobs.send(Work { make: None, job: self.job(raw, game, lengths, end) });
    }

    fn job(&self, raw: PathBuf, game: String, lengths: Vec<u32>, end: Instant) -> Job {
        let marks = self.moments.iter().filter_map(|m| Some(end.checked_duration_since(*m)?.as_secs_f64())).collect();
        let sort_into = self.options.sort_by_game.then(|| self.options.fixed.clips_dir.clone());
        Job { raw, game, sort_into, lengths, marks }
    }

    fn obs_error(&mut self, e: ObsError) {
        match e {
            // OBS said no to one thing; it still works.
            ObsError::Request { .. } | ObsError::VerifyFailed(_) => {
                self.saving = None;
                self.problem(sentence(&e.to_string()));
                // A failure while starting must not leave it "starting" forever.
                self.set_state(|s| s.phase = Phase::Ready);
            }
            // The connection broke. If OBS is gone the supervisor notices; if not, connect again.
            _ => {
                let recording = self.state.recording;
                self.lost_obs();
                self.set_state(|s| s.recording = recording);
                self.loading_until = Some(Instant::now() + OBS_LOADS_WITHIN);
            }
        }
    }

    /// Finish a running recording (and the save in progress), then end OBS or our engine.
    fn close(&mut self) {
        if self.state.own {
            return self.close_own();
        }
        let end = Instant::now() + SAVE_WITHIN;
        if let Some(obs) = &mut self.client {
            if self.state.recording.is_some() {
                let _ = obs.stop_record();
            }
        }
        while (self.state.recording.is_some() || self.saving.is_some()) && Instant::now() < end {
            let Some(obs) = &mut self.client else { break };
            match obs.next_event(TICK) {
                Ok(Some(e)) => self.on_event(&e),
                Ok(None) => {}
                Err(_) => break,
            }
        }
        if let Some(mut obs) = self.obs.take() {
            obs.shut_down(self.client.take(), Duration::from_secs(10));
        }
        self.lost_obs();
    }

    // ------------------------------------------------------------------------------ what users do

    fn save(&mut self, secs: u32) {
        if self.state.phase != Phase::Ready {
            self.problem("Nothing saved: the recorder is not ready yet");
        } else if !self.state.replay {
            self.problem("Nothing saved: instant replay is off");
        } else {
            self.playing.look();
            if self.state.own {
                self.own_press(secs);
            } else {
                self.replays.press(secs);
            }
            (self.emit)(Event::Saving { secs });
        }
    }

    fn save_second(&mut self) {
        if self.state.phase != Phase::Ready {
            self.problem("Nothing saved: the recorder is not ready yet");
        } else if !self.state.own {
            self.problem("Second screen replay requires SMC's own engine (enable it in Settings → Recording)");
        } else if !self.state.replay {
            self.problem("Nothing saved: instant replay is off");
        } else if !self.options.second_monitor {
            self.problem("Nothing saved: second screen replay is off");
        } else {
            self.own_save_second();
        }
    }

    /// The clips made of this time get a highlight there.
    fn mark(&mut self) {
        let runs = self.state.recording.is_some() || self.state.replay;
        if runs {
            self.moments.push(Instant::now());
            if self.moments.len() > MOMENTS {
                self.moments.remove(0);
            }
        }
        (self.emit)(Event::Marked(runs));
    }

    fn toggle_record(&mut self) {
        if self.state.own && self.state.phase == Phase::Ready {
            self.playing.look();
            return self.own_toggle_record();
        }
        let recording = self.state.recording.is_some();
        let Some(obs) = self.client.as_mut().filter(|_| self.state.phase == Phase::Ready) else {
            return self.problem("The recorder is not ready yet");
        };
        // The state follows from OBS's event, not from this request.
        if let Err(e) = if recording { obs.stop_record() } else { obs.start_record() } {
            self.obs_error(e);
        }
    }

    fn switch_replay(&mut self) {
        self.replay_wanted = !self.replay_wanted;
        if self.state.own {
            return self.own_switch_replay();
        }
        let (on, secs) = (self.replay_wanted, self.options.buffer_secs());
        let kbps = self.options.fixed.quality.bitrate_kbps;
        let Some(obs) = &mut self.client else { return };
        let r = if on { obs.ensure_replay_length(secs, kbps).map(drop) } else { obs.stop_replay() };
        match r {
            Ok(()) => self.set_state(|s| s.replay = on),
            Err(e) => self.obs_error(e),
        }
    }

    fn retry(&mut self) {
        if matches!(self.state.phase, Phase::Failed(_)) {
            self.close();
            self.begin();
        }
    }

    fn configure(&mut self, new: Options) {
        let old = std::mem::replace(&mut self.options, new);
        if old.keys != self.options.keys || old.snip != self.options.snip || old.push_to_talk != self.options.push_to_talk {
            self.listen();
        }
        if old.fixed != self.options.fixed {
            self.own_failed = None;
        }
        if old.fixed != self.options.fixed || (self.obs.is_none() && !self.state.own) {
            self.close();
            self.begin();
            return;
        }
        if self.state.own {
            return self.own_configured();
        }
        self.write_audio();
        if self.client.is_some() {
            // Only touches the buffer if its length changed.
            if let Err(e) = self.connected() {
                self.obs_error(e);
            }
        }
    }

    fn take_windows_keys(&mut self) {
        self.snip = None; // the old one first
        let ids = self.options.snip;
        if ids != [None, None] {
            match Snip::start(ids, self.key_tx.clone()) {
                Ok(s) => self.snip = Some(s),
                Err(e) => self.problem(format!("Print Screen stays with Windows: {e}")),
            }
        }
    }

    fn listen(&mut self) {
        self.take_windows_keys();
        if let Some(k) = &self.keys {
            k.set(self.options.keys.clone());
        }
        self.talk = None; // first end the old one, so its last message comes before the new ones
        self.talking = false;
        while self.talk_rx.try_recv().is_ok() {}
        self.set_state(|s| s.talking = false);
        if let Some(key) = self.options.push_to_talk {
            match PushToTalk::start(key, self.talk_tx.clone()) {
                Ok(t) => self.talk = Some(t),
                Err(e) => self.problem(format!("push-to-talk does not work: {e}")),
            }
        }
    }

    fn look(&mut self) {
        if self.looked.is_none_or(|t| t.elapsed() >= LOOK_EVERY) {
            self.looked = Some(Instant::now());
            self.playing.look();
            let game = self.playing.game().map(|g| g.name.clone());
            self.set_state(|s| s.game = game);
            if !self.state.own {
                self.write_audio();
            }
        }
    }

    /// Only writes when something changed. A failure is tried again two seconds later.
    fn write_audio(&mut self) {
        let _ = self.audio.write(&self.options.audio(self.playing.game()));
    }
}

/// Error texts start in lower case; alone on screen they should not.
fn sentence(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}
