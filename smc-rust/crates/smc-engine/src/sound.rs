//! Listens to programs and the microphone, each on a thread of its own, and keeps up with who is there.

use std::collections::{HashMap, VecDeque};
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use smc_audio::ControlConfig;
use nnnoiseless::DenoiseState;
use smc_core::config::{MicDevice, TrackKind};
use windows::core::{implement, Interface, Ref, Result, HSTRING, PWSTR};
use windows::Win32::Foundation::{CloseHandle, E_FAIL, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, BLOB, CLSCTX_ALL, COINIT_MULTITHREADED,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{AvSetMmThreadCharacteristicsW, CreateEventW, WaitForSingleObject};
use windows::Win32::System::Variant::VT_BLOB;

use crate::mix::{Mix, Place, LATE, RATE};
use crate::programs::{plan, Process, Processes};
use crate::{clock, lock};

/// How often SMC looks who is there.
const LOOK: Duration = Duration::from_millis(500);
/// While one is being opened, so that a program is not on two tracks for long.
const LOOK_SOON: Duration = Duration::from_millis(40);
/// How often what was heard is written.
const WRITE: Duration = Duration::from_millis(20);
/// A program that went quiet is still listened to for a while: it may go on at once.
const GRACE: Duration = Duration::from_secs(5);
const RETRY: Duration = Duration::from_secs(3);

/// How one track is doing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Health {
    /// Programs or microphones that are heard.
    pub heard: usize,
    /// Why one of them is not.
    pub problem: Option<String>,
}

/// What a source listens to.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum From {
    Program(u32),
    Mic(String),
}

const STARTING: u8 = 0;
const HEARD: u8 = 1;
const FAILED: u8 = 2;

struct Source {
    stop: Arc<AtomicBool>,
    state: Arc<AtomicU8>,
    why: Arc<Mutex<Option<String>>>,
    thread: Option<JoinHandle<()>>,
    began: Instant,
    wanted: Instant,
}

impl Source {
    fn start(track: usize, from: From, clean: bool, zero: i64, mix: Arc<Mutex<Mix>>) -> Source {
        let (stop, state) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU8::new(STARTING)));
        let why = Arc::new(Mutex::new(None));
        let (s, t, w) = (stop.clone(), state.clone(), why.clone());
        let thread = std::thread::spawn(move || {
            // SAFETY: COM is used by this thread alone, which ends right after.
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                if let Err(e) = listen(track, &from, clean, zero, &mix, &s, &t) {
                    *lock(&w) = Some(e.message());
                    t.store(FAILED, Ordering::Relaxed);
                }
            }
        });
        Source { stop, state, why, thread: Some(thread), began: Instant::now(), wanted: Instant::now() }
    }

    fn state(&self) -> u8 {
        self.state.load(Ordering::Relaxed)
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Runs until `stop`. `zero`: the moment that is sample 0. `write` gets all `track_count` tracks in order.
pub fn run(
    zero: i64,
    track_count: usize,
    config: Arc<Mutex<ControlConfig>>,
    clean: bool,
    stop: &AtomicBool,
    health: Arc<Mutex<Vec<Health>>>,
    mut write: impl FnMut(&[u8]),
) {
    let mix = Arc::new(Mutex::new(Mix::new(track_count)));
    let (done, wait) = channel::<()>();
    let keeper = {
        let (mix, config) = (mix.clone(), config.clone());
        std::thread::spawn(move || {
            // SAFETY: as in `Source::start`.
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let mut sources = Sources::new(track_count, clean);
            while wait.recv_timeout(if sources.starting() { LOOK_SOON } else { LOOK }) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                let config = lock(&config).clone();
                sources.keep_up(&config, zero, &mix);
                *lock(&health) = sources.health();
            }
        })
    };
    // What is written now was heard LATE ago. The louder one of then and now counts, so that push-to-talk
    // does not swallow the end of a word.
    let mut lately: VecDeque<(Instant, Vec<f32>)> = VecDeque::new();
    let late = Duration::from_micros(LATE * 1_000_000 / RATE);
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(WRITE);
        lately.push_back((Instant::now(), gains(&lock(&config), track_count)));
        while lately.front().is_some_and(|(t, _)| t.elapsed() > late) {
            lately.pop_front();
        }
        let gains: Vec<f32> = (0..track_count)
            .map(|t| lately.iter().map(|(_, g)| g[t]).fold(0.0, f32::max))
            .collect();
        let bytes = {
            let mut m = lock(&mix);
            m.set_gains(&gains);
            m.take(clock::samples_since(zero).saturating_sub(LATE))
        };
        write(&bytes);
    }
    drop(done);
    let _ = keeper.join();
}

fn gains(c: &ControlConfig, count: usize) -> Vec<f32> {
    (0..count).map(|t| c.track_gain(t).clamp(0.0, 4.0)).collect()
}

/// Takes the noise out of a voice, a hundredth of a second at a time.
struct Quiet {
    state: Box<DenoiseState<'static>>,
    /// Heard, but not enough for a round yet; and when its first one was.
    waits: Vec<f32>,
    at: u64,
}

impl Default for Quiet {
    fn default() -> Quiet {
        Quiet { state: DenoiseState::new(), waits: vec![], at: 0 }
    }
}

impl Quiet {
    const ROUND: usize = DenoiseState::FRAME_SIZE;

    fn hear(&mut self, at: u64, samples: &[f32], mut then: impl FnMut(u64, &[f32])) {
        if at != self.at + self.waits.len() as u64 {
            self.waits.clear(); // there was a gap
            self.at = at;
        }
        // A microphone has one voice, also if it comes twice. The numbers are those of 16 bits.
        self.waits.extend(samples.chunks_exact(2).map(|s| (s[0] + s[1]) * 0.5 * 32768.0));
        while self.waits.len() >= Quiet::ROUND {
            let mut out = [0.0; Quiet::ROUND];
            self.state.process_frame(&mut out, &self.waits[..Quiet::ROUND]);
            self.waits.drain(..Quiet::ROUND);
            let both: Vec<f32> = out.iter().flat_map(|v| [v / 32768.0; 2]).collect();
            // What comes out was heard one round earlier.
            then(self.at.saturating_sub(Quiet::ROUND as u64), &both);
            self.at += Quiet::ROUND as u64;
        }
    }
}

/// Those of each track.
struct Sources {
    of: Vec<HashMap<From, Source>>,
    /// Less noise in the microphone.
    clean: bool,
}

impl Sources {
    fn new(track_count: usize, clean: bool) -> Sources {
        Sources { of: (0..track_count).map(|_| HashMap::new()).collect(), clean }
    }

    fn starting(&self) -> bool {
        self.of.iter().flat_map(HashMap::values).any(|s| s.state() == STARTING)
    }

    fn health(&self) -> Vec<Health> {
        self.of
            .iter()
            .map(|m| Health {
                heard: m.values().filter(|s| s.state() == HEARD).count(),
                problem: m.values().find_map(|s| lock(&s.why).clone()),
            })
            .collect()
    }

    fn keep_up(&mut self, config: &ControlConfig, zero: i64, mix: &Arc<Mutex<Mix>>) {
        let all = processes();
        let plan = plan(config, &all, &playing().unwrap_or_default());
        let mic = mic(&config.mic);
        let n = self.of.len().min(config.tracks.len());
        // Once every track's newly-started sources are heard, old duplicate sources stop immediately.
        let moved = (0..n).all(|idx| self.of[idx].values().all(|s| s.state() != STARTING));
        for t in 0..n {
            let kind = &config.tracks[t].kind;
            let wanted: Vec<From> = if *kind == TrackKind::Mic {
                mic.iter().cloned().map(From::Mic).collect()
            } else {
                plan.tracks.get(t).into_iter().flatten().map(|p| From::Program(*p)).collect()
            };
            let is_other = *kind == TrackKind::Other;
            self.of[t].retain(|from, s| {
                if wanted.contains(from) {
                    s.wanted = Instant::now();
                    return s.state() != FAILED || s.began.elapsed() < RETRY;
                }
                match from {
                    From::Mic(_) => false,
                    From::Program(p) if moved && ((is_other && plan.not_other.contains(p)) || plan.tracks.iter().enumerate().any(|(ot, set)| ot != t && set.contains(p))) => false,
                    From::Program(p) => all.contains_key(p) && s.wanted.elapsed() < GRACE,
                }
            });
            for from in wanted {
                let new = || Source::start(t, from.clone(), self.clean, zero, mix.clone());
                self.of[t].entry(from.clone()).or_insert_with(new);
            }
        }
    }
}

/// The one to listen to. If the chosen one is unplugged the usual one is heard, until it is back.
fn mic(choice: &MicDevice) -> Option<String> {
    match choice {
        MicDevice::Off => None,
        MicDevice::Endpoint(id) if is_there(id) => Some(id.clone()),
        _ => usual_mic().ok(),
    }
}

fn is_there(id: &str) -> bool {
    // SAFETY: plain COM calls.
    devices().is_ok_and(|all| unsafe {
        all.GetDevice(&HSTRING::from(id)).and_then(|d| d.GetState()).is_ok_and(|s| s == DEVICE_STATE_ACTIVE)
    })
}

fn processes() -> Processes {
    let mut found = Processes::new();
    let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    // SAFETY: `e` carries its own size and outlives the calls; the handle is closed at the end.
    unsafe {
        let Ok(list) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return found };
        let mut more = Process32FirstW(list, &mut e);
        while more.is_ok() {
            let len = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
            let exe = String::from_utf16_lossy(&e.szExeFile[..len]).to_lowercase();
            found.insert(e.th32ProcessID, Process { parent: e.th32ParentProcessID, exe });
            more = Process32NextW(list, &mut e);
        }
        let _ = CloseHandle(list);
    }
    found
}

fn devices() -> Result<IMMDeviceEnumerator> {
    // SAFETY: plain COM call; every thread here has COM.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

/// Every process with an open line to any speakers.
fn playing() -> Result<Vec<u32>> {
    let mut found = vec![];
    // SAFETY: plain COM calls.
    unsafe {
        let speakers = devices()?.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        for d in 0..speakers.GetCount()? {
            let Ok(manager) = speakers.Item(d).and_then(|d| d.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)) else { continue };
            let list = manager.GetSessionEnumerator()?;
            for i in 0..list.GetCount()? {
                let Ok(one) = list.GetSession(i).and_then(|s| s.cast::<IAudioSessionControl2>()) else { continue };
                let over = one.GetState().is_ok_and(|s| s == AudioSessionStateExpired);
                if let (Ok(pid), false) = (one.GetProcessId(), over) {
                    found.push(pid);
                }
            }
        }
    }
    Ok(found)
}

fn usual_mic() -> Result<String> {
    // SAFETY: the text is copied, then freed the way Windows asks for.
    unsafe {
        let id: PWSTR = devices()?.GetDefaultAudioEndpoint(eCapture, eConsole)?.GetId()?;
        let text = id.to_string().unwrap_or_default();
        CoTaskMemFree(Some(id.0 as *const _));
        Ok(text)
    }
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Answer(Sender<()>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Answer_Impl {
    fn ActivateCompleted(&self, _: Ref<IActivateAudioInterfaceAsyncOperation>) -> Result<()> {
        let _ = self.0.send(());
        Ok(())
    }
}

/// The sound of one program and of everything it started. Needs Windows 10 of May 2020 or later.
unsafe fn program(pid: u32) -> Result<IAudioClient> {
    let mut what = Box::new(AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
            },
        },
    });
    let blob = BLOB { cbSize: size_of_val(&*what) as u32, pBlobData: (&raw mut *what).cast() };
    // Windows would free the blob, which is ours.
    let how = ManuallyDrop::new(PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 { vt: VT_BLOB, Anonymous: PROPVARIANT_0_0_0 { blob }, ..Default::default() }),
        },
    });
    let (tx, rx) = channel();
    let answer: IActivateAudioInterfaceCompletionHandler = Answer(tx).into();
    let asked = ActivateAudioInterfaceAsync(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, &IAudioClient::IID, Some(&*how), &answer)?;
    if rx.recv_timeout(Duration::from_secs(5)).is_err() {
        // Windows may still read them one day.
        std::mem::forget(what);
        return Err(E_FAIL.into());
    }
    let (mut result, mut client) = (E_FAIL, None);
    asked.GetActivateResult(&mut result, &mut client)?;
    result.ok()?;
    client.ok_or(E_FAIL)?.cast()
}

unsafe fn microphone(id: &str) -> Result<IAudioClient> {
    devices()?.GetDevice(&HSTRING::from(id))?.Activate(CLSCTX_ALL, None)
}

struct Event(HANDLE);

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: made by its only user, which is done with it.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

unsafe fn listen(
    track: usize, from: &From, clean: bool, zero: i64, mix: &Mutex<Mix>, stop: &AtomicBool, state: &AtomicU8,
) -> Result<()> {
    let (client, loopback) = match from {
        From::Program(pid) => (program(*pid)?, AUDCLNT_STREAMFLAGS_LOOPBACK),
        From::Mic(id) => (microphone(id)?, 0),
    };
    let shape = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_FLOAT,
        nChannels: 2,
        nSamplesPerSec: RATE as u32,
        nAvgBytesPerSec: RATE as u32 * 8,
        nBlockAlign: 8,
        wBitsPerSample: 32,
        cbSize: 0,
    };
    let how = loopback | AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    client.Initialize(AUDCLNT_SHAREMODE_SHARED, how, 500_000, 0, &shape, None)?;
    let event = Event(CreateEventW(None, false, false, None)?);
    client.SetEventHandle(event.0)?;
    let capture: IAudioCaptureClient = client.GetService()?;
    client.Start()?;
    state.store(HEARD, Ordering::Relaxed);
    let mut task = 0;
    // Without this a game that takes the whole processor makes holes in the sound. It ends with the thread.
    let _ = AvSetMmThreadCharacteristicsW(windows::core::w!("Pro Audio"), &mut task);
    let mut place = Place::default();
    let mut quiet = (clean && matches!(from, From::Mic(_))).then(Quiet::default);
    while !stop.load(Ordering::Relaxed) {
        // A program that is quiet gives nothing at all.
        if WaitForSingleObject(event.0, 100) != WAIT_OBJECT_0 {
            continue;
        }
        while capture.GetNextPacketSize()? > 0 {
            let (mut data, mut count, mut flags, mut heard) = (std::ptr::null_mut(), 0u32, 0u32, 0u64);
            capture.GetBuffer(&mut data, &mut count, &mut flags, None, Some(&mut heard))?;
            let wrong = heard == 0 || flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 != 0;
            let time = if wrong { clock::now() - i64::from(count) * clock::SECOND / RATE as i64 } else { heard as i64 };
            let at = place.of(clock::samples(time - zero), count.into());
            if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 == 0 {
                let samples = std::slice::from_raw_parts(data.cast::<f32>(), count as usize * 2);
                match &mut quiet {
                    Some(q) => q.hear(at, samples, |at, s| lock(mix).add(track, at, s)),
                    None => lock(mix).add(track, at, samples),
                }
            }
            capture.ReleaseBuffer(count)?;
        }
    }
    client.Stop()
}

const WAVE_FORMAT_FLOAT: u16 = 3;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noise_goes_and_time_stays() {
        let (mut seed, mut q, mut out) = (1u32, Quiet::default(), vec![]);
        let noise: Vec<f32> = (0..48_000 * 2).map(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 16) as f32 / 65_536.0 * 0.1 - 0.05
        }).collect();
        for (i, part) in noise.chunks(882).enumerate() {
            q.hear(1000 + i as u64 * 441, part, |at, s| out.push((at, s.to_vec())));
        }
        assert!(out.windows(2).all(|w| w[0].0 + 480 == w[1].0) && out[1].0 == 1000);
        let loud = |s: &[f32]| s.iter().map(|v| v * v).sum::<f32>() / s.len() as f32;
        assert!(loud(&out[out.len() - 1].1) < loud(&noise) / 20.0);
    }
}
