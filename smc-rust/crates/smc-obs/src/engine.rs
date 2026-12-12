//! The bundled OBS process: start it without a window, connect, stop it politely.
//!
//! * A fresh random websocket password per start. OBS listens on every network interface and can
//!   not be told otherwise, so without a password anyone on the same network (or any web page in
//!   the user's browser) could control the recorder.
//! * OBS is tied to this process: if SMC dies, Windows closes OBS too. An invisible recorder must
//!   never be left running.

use std::cell::Cell;
use std::ffi::c_void;
use std::hash::{BuildHasher, RandomState};
use std::mem::size_of;
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use smc_json::{to_string_pretty, Value};
use windows::core::{BOOL, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WAIT_OBJECT_0, WPARAM};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows::Win32::System::Threading::{
    CreateProcessW, GetExitCodeProcess, ResumeThread, TerminateProcess, WaitForSingleObject, CREATE_SUSPENDED,
    PROCESS_INFORMATION, STARTF_USESHOWWINDOW, STARTUPINFOW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT, INPUT_MOUSE};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
    PostMessageW, SetForegroundWindow, ShowWindow, SW_HIDE,
    WM_CLOSE,
};

use crate::client::{ObsClient, ObsError};

/// The port SMC's own OBS uses (a user's normal OBS defaults to 4455).
pub const DEFAULT_PORT: u16 = 4456;

const POLL: Duration = Duration::from_millis(50);

#[derive(Debug)]
pub enum EngineError {
    /// No obs64.exe at this path.
    Missing(PathBuf),
    /// The profile or scene collection SMC uses is not there.
    NotConfigured(PathBuf),
    /// Something already listens on our port: another SMC, or an OBS left over.
    PortInUse(u16),
    /// OBS closed before it was ready (exit code).
    Exited(u32),
    Io(std::io::Error),
    Windows(windows::core::Error),
    Obs(ObsError),
}

impl std::fmt::Display for EngineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EngineError::Missing(p) => write!(f, "the recorder is missing: {}", p.display()),
            EngineError::NotConfigured(p) => write!(f, "the recorder is not set up: {} is missing", p.display()),
            EngineError::PortInUse(p) => write!(f, "port {p} is taken; is another SMC running?"),
            EngineError::Exited(c) => write!(f, "the recorder closed while starting (code {c:#x})"),
            EngineError::Io(e) => write!(f, "could not prepare the recorder: {e}"),
            EngineError::Windows(e) => write!(f, "could not start the recorder: {e}"),
            EngineError::Obs(e) => write!(f, "{e}"),
        }
    }
}
impl std::error::Error for EngineError {}
impl From<std::io::Error> for EngineError {
    fn from(e: std::io::Error) -> Self {
        EngineError::Io(e)
    }
}
impl From<windows::core::Error> for EngineError {
    fn from(e: windows::core::Error) -> Self {
        EngineError::Windows(e)
    }
}
impl From<ObsError> for EngineError {
    fn from(e: ObsError) -> Self {
        EngineError::Obs(e)
    }
}

#[derive(Clone, Debug)]
pub struct EngineConfig {
    /// The portable OBS folder (holds `bin`, `config`, ...).
    pub root: PathBuf,
    pub port: u16,
    /// Name of both the OBS profile and the scene collection.
    pub profile: String,
}

impl EngineConfig {
    pub fn new(root: impl Into<PathBuf>) -> EngineConfig {
        // the name the Python app created, so its recorder settings carry over
        EngineConfig { root: root.into(), port: DEFAULT_PORT, profile: "ClipVault".into() }
    }

    fn exe(&self) -> PathBuf {
        self.root.join("bin").join("64bit").join("obs64.exe")
    }

    pub fn config_dir(&self) -> PathBuf {
        self.root.join("config").join("obs-studio")
    }

    /// Check the files and write what must be right before OBS starts.
    fn prepare(&self, password: &str) -> Result<(), EngineError> {
        let exe = self.exe();
        if !exe.is_file() {
            return Err(EngineError::Missing(exe));
        }
        let cfg = self.config_dir();
        let profile = cfg.join("basic").join("profiles").join(&self.profile).join("basic.ini");
        let scenes = cfg.join("basic").join("scenes").join(format!("{}.json", self.profile));
        for p in [profile, scenes] {
            if !p.is_file() {
                return Err(EngineError::NotConfigured(p));
            }
        }
        let marker = self.root.join("portable_mode");
        if !marker.exists() {
            std::fs::write(marker, "")?;
        }
        // Leftovers of a crash make OBS ask "start in safe mode?", in a window nobody can see.
        if let Ok(dir) = std::fs::read_dir(cfg.join(".sentinel")) {
            for f in dir.flatten() {
                let _ = std::fs::remove_file(f.path());
            }
        }
        let ws = cfg.join("plugin_config").join("obs-websocket");
        std::fs::create_dir_all(&ws)?;
        std::fs::write(ws.join("config.json"), websocket_config(self.port, password))?;
        Ok(())
    }
}

fn websocket_config(port: u16, password: &str) -> String {
    let pairs = [
        ("alerts_enabled", Value::Bool(false)),
        ("auth_required", Value::Bool(true)),
        ("first_load", Value::Bool(false)),
        ("server_enabled", Value::Bool(true)),
        ("server_password", Value::from(password)),
        ("server_port", Value::Int(i64::from(port))),
    ];
    to_string_pretty(&Value::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect()))
}

/// 128 bits; `RandomState` is seeded by the operating system's random generator.
fn new_password() -> String {
    (0..2u8).map(|i| format!("{:016x}", RandomState::new().hash_one(i))).collect()
}

/// A Windows handle we own.
struct Owned(HANDLE);
// SAFETY: process and job handles may be used and closed from any thread.
unsafe impl Send for Owned {}
impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: we own it, and it is closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// A running OBS. Dropping it stops OBS.
pub struct Engine {
    process: Owned,
    pid: u32,
    /// Closing this (also when SMC crashes) makes Windows end OBS.
    _job: Owned,
    port: u16,
    password: String,
    /// The window the user was in last (a handle, as a number).
    front: Cell<isize>,
}

impl Engine {
    /// Start OBS hidden. Returns at once; `connect` waits until it is usable.
    pub fn start(cfg: &EngineConfig) -> Result<Engine, EngineError> {
        // Otherwise we would talk to somebody else's OBS. (Binding the port is no proof on Windows:
        // 127.0.0.1 can be bound while another program holds 0.0.0.0.)
        let addr = SocketAddr::from(([127, 0, 0, 1], cfg.port));
        if TcpStream::connect_timeout(&addr, Duration::from_millis(300)).is_ok() {
            return Err(EngineError::PortInUse(cfg.port));
        }
        let password = new_password();
        cfg.prepare(&password)?;
        let exe = cfg.exe();
        let command = format!(
            "\"{}\" --portable --multi --minimize-to-tray --disable-missing-files-check --disable-updater \
             --profile \"{1}\" --collection \"{1}\"",
            exe.display(),
            cfg.profile
        );
        let job = kill_on_close_job()?;
        let (process, pid) = spawn_hidden(&exe, &command, &job)?;
        Ok(Engine { process, pid, _job: job, port: cfg.port, password, front: Cell::new(0) })
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Wait until OBS accepts requests.
    pub fn connect(&self, timeout: Duration) -> Result<ObsClient, EngineError> {
        let end = Instant::now() + timeout;
        let addr = format!("127.0.0.1:{}", self.port);
        let mut client = loop {
            if let Some(code) = self.exit_code() {
                return Err(EngineError::Exited(code));
            }
            self.hide_windows();
            match ObsClient::connect(&addr, &self.password, Duration::from_secs(2)) {
                Ok(c) => break c,
                // not listening yet, or still opening
                Err(ObsError::Connect(_) | ObsError::Closed | ObsError::Timeout) if Instant::now() < end => {
                    std::thread::sleep(POLL);
                }
                Err(e) => return Err(e.into()),
            }
        };
        // The websocket opens well before OBS has loaded its scenes.
        loop {
            self.hide_windows();
            if client.is_ready()? {
                return Ok(client);
            }
            if Instant::now() >= end {
                return Err(ObsError::Timeout.into());
            }
            std::thread::sleep(POLL);
        }
    }

    /// `None` while OBS runs.
    pub fn exit_code(&self) -> Option<u32> {
        if !self.wait(Duration::ZERO) {
            return None;
        }
        let mut code = 0;
        // SAFETY: the handle is open and `code` outlives the call.
        let _ = unsafe { GetExitCodeProcess(self.process.0, &mut code) };
        Some(code)
    }

    /// True if OBS has ended within `timeout`.
    fn wait(&self, timeout: Duration) -> bool {
        // SAFETY: the handle is open.
        unsafe { WaitForSingleObject(self.process.0, timeout.as_millis() as u32) == WAIT_OBJECT_0 }
    }

    /// Hide anything OBS put on screen. Returns how many windows that were.
    pub fn hide_windows(&self) -> usize {
        let shown: Vec<_> = windows_of(self.pid).into_iter().filter(|w| w.visible).collect();
        for w in &shown {
            // SAFETY: plain call; a window that is gone by now is simply an error.
            let _ = unsafe { ShowWindow(w.hwnd, SW_HIDE) };
        }
        self.give_back_keyboard();
        shown.len()
    }

    /// OBS brings its main window to the front while it starts, even though it is hidden. The
    /// keyboard would be dead for the user, so their window gets it back. To be called often.
    pub fn give_back_keyboard(&self) {
        let mut owner = 0;
        // SAFETY: plain calls; a window that is gone by now is simply an error.
        unsafe {
            let now = GetForegroundWindow();
            GetWindowThreadProcessId(now, Some(&mut owner));
            if owner != self.pid {
                self.front.set(now.0 as isize);
            } else if self.front.get() != 0 {
                // Windows only lets a program choose the window in front if it got the last input.
                // A mouse "movement" by nothing is enough and changes nothing for the user.
                let nothing = INPUT { r#type: INPUT_MOUSE, ..Default::default() };
                SendInput(&[nothing], size_of::<INPUT>() as i32);
                let _ = SetForegroundWindow(HWND(self.front.get() as *mut _));
            }
        }
    }

    /// Let OBS close by itself so it can finish files and save its settings. If it does not within
    /// `patience`, end it. Returns true if it closed by itself.
    ///
    /// Takes the app's connection, because OBS can not quit while an idle client stays connected.
    pub fn stop(&self, client: Option<ObsClient>, patience: Duration) -> bool {
        let end = Instant::now() + patience;
        // While recording, OBS would ask "really quit?" in a window nobody can see.
        // If this fails (OBS hangs or is still loading) the loop below still ends it.
        let _ = self.finish_recording(client, end);
        loop {
            for w in windows_of(self.pid).iter().filter(|w| w.title.starts_with("OBS ")) {
                // SAFETY: posting a message is allowed across processes.
                let _ = unsafe { PostMessageW(Some(w.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
            }
            // Ask again now and then: while starting, the main window may not exist yet.
            if self.wait(Duration::from_millis(500)) {
                return true;
            }
            if Instant::now() >= end {
                self.kill();
                return false;
            }
        }
    }

    fn finish_recording(&self, client: Option<ObsClient>, end: Instant) -> Result<(), ObsError> {
        let addr = format!("127.0.0.1:{}", self.port);
        let mut obs = match client {
            Some(c) => c,
            None => ObsClient::connect(&addr, &self.password, Duration::from_secs(1))?,
        };
        obs.request_timeout = Duration::from_secs(2);
        while obs.record_active()? && Instant::now() < end {
            // Refused while it is already stopping; asking again is harmless.
            let _ = obs.stop_record();
            std::thread::sleep(POLL);
        }
        obs.close();
        Ok(())
    }

    /// End OBS right now. A recording in progress may be damaged; prefer `stop`.
    pub fn kill(&self) {
        // SAFETY: the handle is open.
        let _ = unsafe { TerminateProcess(self.process.0, 1) };
        self.wait(Duration::from_secs(5));
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        if self.exit_code().is_none() {
            self.stop(None, Duration::from_secs(5));
        }
    }
}

fn kill_on_close_job() -> windows::core::Result<Owned> {
    // SAFETY: `info` is a complete struct of the stated size and outlives the call.
    unsafe {
        let job = Owned(CreateJobObjectW(None, PCWSTR::null())?);
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(
            job.0,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const c_void,
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )?;
        Ok(job)
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// `std::process::Command` can not ask for a hidden first window, so this calls Windows directly.
fn spawn_hidden(exe: &Path, command: &str, job: &Owned) -> windows::core::Result<(Owned, u32)> {
    let app = wide(&exe.to_string_lossy());
    let mut command = wide(command);
    // OBS finds its data folder relative to the working directory.
    let dir = wide(&exe.parent().unwrap_or(exe).to_string_lossy());
    let si = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        dwFlags: STARTF_USESHOWWINDOW,
        wShowWindow: SW_HIDE.0 as u16,
        ..Default::default()
    };
    let mut pi = PROCESS_INFORMATION::default();
    // SAFETY: every string is NUL-terminated and outlives the call; `command` is writable as
    // required. Both returned handles are owned (closed) below.
    unsafe {
        CreateProcessW(
            PCWSTR(app.as_ptr()),
            Some(PWSTR(command.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_SUSPENDED, // so it is in the job before it runs
            None,
            PCWSTR(dir.as_ptr()),
            &si,
            &mut pi,
        )?;
        let (process, thread) = (Owned(pi.hProcess), Owned(pi.hThread));
        if let Err(e) = AssignProcessToJobObject(job.0, process.0) {
            let _ = TerminateProcess(process.0, 1);
            return Err(e);
        }
        ResumeThread(thread.0);
        Ok((process, pi.dwProcessId))
    }
}

struct Win {
    hwnd: HWND,
    title: String,
    visible: bool,
}

fn windows_of(pid: u32) -> Vec<Win> {
    struct Search {
        pid: u32,
        found: Vec<Win>,
    }
    unsafe extern "system" fn each(hwnd: HWND, lp: LPARAM) -> BOOL {
        // SAFETY: `lp` is the `Search` below, alive and unshared during EnumWindows.
        let s = &mut *(lp.0 as *mut Search);
        let mut owner = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut owner));
        if owner == s.pid {
            let mut t = [0u16; 128];
            let n = GetWindowTextW(hwnd, &mut t).max(0) as usize;
            let title = String::from_utf16_lossy(&t[..n]);
            s.found.push(Win { hwnd, title, visible: IsWindowVisible(hwnd).as_bool() });
        }
        true.into()
    }
    let mut s = Search { pid, found: vec![] };
    // SAFETY: see `each`.
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&mut s as *mut Search as isize)) };
    s.found
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// A folder that looks like the engine, without OBS in it.
    fn skeleton(name: &str) -> EngineConfig {
        let root = std::env::temp_dir().join(format!("smc محرك {name} {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let cfg = EngineConfig::new(&root);
        for f in [
            cfg.exe(),
            cfg.config_dir().join("basic/profiles/ClipVault/basic.ini"),
            cfg.config_dir().join("basic/scenes/ClipVault.json"),
            cfg.config_dir().join(".sentinel/run_1"),
        ] {
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, "").unwrap();
        }
        cfg
    }

    #[test]
    fn prepare_writes_the_websocket_settings_and_clears_crash_marks() {
        let cfg = skeleton("prepare");
        cfg.prepare("s3cret").unwrap();
        let text =
            std::fs::read_to_string(cfg.config_dir().join("plugin_config/obs-websocket/config.json")).unwrap();
        let v = smc_json::parse(&text).unwrap();
        assert_eq!(v.get("server_port").unwrap().as_i64(), Some(4456));
        assert_eq!(v.get("server_password").unwrap().as_str(), Some("s3cret"));
        assert_eq!(v.get("auth_required").unwrap().as_bool(), Some(true));
        assert!(cfg.root.join("portable_mode").is_file());
        assert_eq!(std::fs::read_dir(cfg.config_dir().join(".sentinel")).unwrap().count(), 0);
        std::fs::remove_dir_all(cfg.root).unwrap();
    }

    #[test]
    fn missing_parts_are_named() {
        let cfg = skeleton("missing");
        std::fs::remove_file(cfg.config_dir().join("basic/scenes/ClipVault.json")).unwrap();
        assert!(matches!(cfg.prepare("x"), Err(EngineError::NotConfigured(p)) if p.ends_with("ClipVault.json")));
        std::fs::remove_file(cfg.exe()).unwrap();
        assert!(matches!(cfg.prepare("x"), Err(EngineError::Missing(p)) if p.ends_with("obs64.exe")));
        std::fs::remove_dir_all(cfg.root).unwrap();
    }

    #[test]
    fn a_taken_port_is_refused_before_anything_is_changed() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut cfg = skeleton("port");
        cfg.port = l.local_addr().unwrap().port();
        assert!(matches!(Engine::start(&cfg), Err(EngineError::PortInUse(p)) if p == cfg.port));
        assert!(!cfg.root.join("portable_mode").exists());
        std::fs::remove_dir_all(cfg.root).unwrap();
    }

    #[test]
    fn passwords_are_long_and_never_repeat() {
        let (a, b) = (new_password(), new_password());
        assert_eq!(a.len(), 32);
        assert_ne!(a, b);
    }
}
