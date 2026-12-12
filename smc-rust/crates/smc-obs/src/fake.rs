//! A stand-in OBS for tests: real TCP, real WebSocket framing (server side), the real v5 message
//! flow including authentication, and a tiny model of the replay buffer + profile.
//!
//! Answers, codes and ordering follow traffic recorded from OBS 33.0.1 (obs-websocket 5.7.6);
//! `tests/real_obs.rs` checks the same things against the real one.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use smc_json::{parse, Value};

use crate::client::{ObsClient, ObsError};
use crate::hash::base64_encode;
use crate::protocol::auth_string;
use crate::replay::{Ensured, ReplayService};
use crate::ws::accept_key;

const SALT: &str = "lM1GncleQOaCu9lT1yeUZhFYnqhsLLP1G5lAGo3ixaI=";
const CHALLENGE: &str = "+IxH4CnCiqpX1rM9scsNynZzbOe4KhDeYcTNS3PDaeY=";

#[derive(Default)]
pub struct State {
    pub params: HashMap<String, String>,
    pub replay_active: bool,
    /// The length the running buffer really has: OBS reads the profile only when it starts.
    pub running_seconds: Option<String>,
    /// A save is being written; more save requests are accepted but give no second file.
    saving: bool,
    /// Just stopped: the real one answers OK to the next start, but ignores it.
    still_stopping: bool,
    /// Refuse this many requests with "not ready", like an OBS that is still loading.
    pub not_ready: u32,
    pub log: Vec<String>,
    pub saves: u32,
    /// How many status polls still say "active" after a stop (a slow OBS).
    pub slow_stop_polls: u32,
    /// Behave like the old bug: accept SetProfileParameter but do not keep it.
    pub forget_params: bool,
}

const SAVE_TIME: Duration = Duration::from_millis(80);

pub struct FakeObs {
    pub addr: String,
    pub state: Arc<Mutex<State>>,
}

fn read_exact(s: &mut TcpStream, n: usize) -> std::io::Result<Vec<u8>> {
    let mut b = vec![0u8; n];
    s.read_exact(&mut b)?;
    Ok(b)
}

fn read_client_text(s: &mut TcpStream) -> Option<String> {
    let h = read_exact(s, 2).ok()?;
    if h[0] & 0x0F == 0x8 {
        return None;
    }
    assert!(h[1] & 0x80 != 0, "client frames must be masked");
    let len = match h[1] & 0x7F {
        126 => u16::from_be_bytes(read_exact(s, 2).ok()?.try_into().ok()?) as usize,
        127 => u64::from_be_bytes(read_exact(s, 8).ok()?.try_into().ok()?) as usize,
        n => n as usize,
    };
    let mask = read_exact(s, 4).ok()?;
    let mut p = read_exact(s, len).ok()?;
    p.iter_mut().enumerate().for_each(|(i, b)| *b ^= mask[i % 4]);
    String::from_utf8(p).ok()
}

fn send_text(s: &mut TcpStream, text: &str) {
    let b = text.as_bytes();
    let mut f = vec![0x81];
    match b.len() {
        n if n < 126 => f.push(n as u8),
        n if n <= 0xFFFF => {
            f.push(126);
            f.extend_from_slice(&(n as u16).to_be_bytes());
        }
        n => {
            f.push(127);
            f.extend_from_slice(&(n as u64).to_be_bytes());
        }
    }
    f.extend_from_slice(b);
    let _ = s.write_all(&f);
}

fn send_close(s: &mut TcpStream, code: u16) {
    let mut f = vec![0x88, 2];
    f.extend_from_slice(&code.to_be_bytes());
    let _ = s.write_all(&f);
}

fn respond(id: &str, kind: &str, ok: bool, code: i64, data: &str) -> String {
    // Like the real one: no "responseData" at all when there is none, "comment" only sometimes.
    let data = if data.is_empty() { String::new() } else { format!(r#","responseData":{data}"#) };
    let comment = match code {
        204 => r#","comment":"Your request type is not valid.""#,
        207 => r#","comment":"OBS is not ready to perform the request.""#,
        _ => "",
    };
    format!(
        r#"{{"op":7,"d":{{"requestType":"{kind}","requestId":"{id}","requestStatus":{{"result":{ok},"code":{code}{comment}}}{data}}}}}"#
    )
}

fn event(kind: &str, data: &str) -> String {
    format!(r#"{{"op":5,"d":{{"eventType":"{kind}","eventIntent":64,"eventData":{data}}}}}"#)
}

fn state_changed(state: &str, active: bool) -> String {
    let data = format!(r#"{{"outputActive":{active},"outputState":"OBS_WEBSOCKET_OUTPUT_{state}"}}"#);
    event("ReplayBufferStateChanged", &data)
}

impl FakeObs {
    /// `password`: None = no auth required.
    pub fn start(password: Option<&str>) -> FakeObs {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let state = Arc::new(Mutex::new(State { replay_active: true, ..State::default() }));
        let st = state.clone();
        let password = password.map(str::to_string);
        thread::spawn(move || {
            while let Ok((mut s, _)) = listener.accept() {
                let st = st.clone();
                let password = password.clone();
                thread::spawn(move || serve(&mut s, &st, password.as_deref()));
            }
        });
        FakeObs { addr, state }
    }
}

fn serve(s: &mut TcpStream, st: &Arc<Mutex<State>>, password: Option<&str>) {
    // HTTP upgrade
    let mut head = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if s.read(&mut b).unwrap_or(0) == 0 {
            return;
        }
        head.push(b[0]);
    }
    let text = String::from_utf8_lossy(&head).to_string();
    let key = text
        .lines()
        .find_map(|l| l.strip_prefix("Sec-WebSocket-Key: "))
        .expect("client sent a key")
        .trim()
        .to_string();
    let _ = write!(
        s,
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\nSec-WebSocket-Protocol: obswebsocket.json\r\n\r\n",
        accept_key(&key)
    );
    // Hello
    let auth = match password {
        Some(_) => format!(r#","authentication":{{"challenge":"{CHALLENGE}","salt":"{SALT}"}}"#),
        None => String::new(),
    };
    send_text(s, &format!(r#"{{"op":0,"d":{{"obsStudioVersion":"33.0.1","obsWebSocketVersion":"5.7.6","rpcVersion":1{auth}}}}}"#));
    // Identify
    let Some(msg) = read_client_text(s) else { return };
    let v = parse(&msg).unwrap();
    if let Some(pw) = password {
        let got = v.get("d").and_then(|d| d.get("authentication")).and_then(Value::as_str).unwrap_or("");
        if got != auth_string(pw, SALT, CHALLENGE) {
            send_close(s, 4009);
            return;
        }
    }
    send_text(s, r#"{"op":2,"d":{"negotiatedRpcVersion":1}}"#);
    // requests
    while let Some(msg) = read_client_text(s) {
        let v = parse(&msg).unwrap();
        let d = v.get("d").unwrap();
        let kind = d.get("requestType").and_then(Value::as_str).unwrap().to_string();
        let id = d.get("requestId").and_then(Value::as_str).unwrap().to_string();
        let data = d.get("requestData");
        let arg = |k: &str| data.and_then(|x| x.get(k)).and_then(Value::as_str).unwrap_or("").to_string();
        let mut g = st.lock().unwrap();
        g.log.push(kind.clone());
        let mut after: Vec<String> = vec![];
        let reply = match kind.as_str() {
            _ if g.not_ready > 0 => {
                g.not_ready -= 1;
                respond(&id, &kind, false, 207, "")
            }
            "GetProfileParameter" => {
                let k = format!("{}/{}", arg("parameterCategory"), arg("parameterName"));
                let val = g.params.get(&k).map(|x| format!("\"{x}\"")).unwrap_or("null".into());
                respond(&id, &kind, true, 100, &format!(r#"{{"defaultParameterValue":null,"parameterValue":{val}}}"#))
            }
            "SetProfileParameter" => {
                if !g.forget_params {
                    let k = format!("{}/{}", arg("parameterCategory"), arg("parameterName"));
                    g.params.insert(k, arg("parameterValue"));
                }
                respond(&id, &kind, true, 100, "")
            }
            "GetReplayBufferStatus" => {
                if g.slow_stop_polls > 0 {
                    g.slow_stop_polls -= 1;
                    respond(&id, &kind, true, 100, r#"{"outputActive":true}"#)
                } else {
                    respond(&id, &kind, true, 100, &format!(r#"{{"outputActive":{}}}"#, g.replay_active))
                }
            }
            "StopReplayBuffer" => {
                if g.replay_active {
                    // the status keeps saying "active" for a moment (about 0.3 s in the real one)
                    g.replay_active = false;
                    g.still_stopping = true;
                    g.slow_stop_polls = g.slow_stop_polls.max(2);
                    after.push(state_changed("STOPPING", false));
                    after.push(state_changed("STOPPED", false));
                    respond(&id, &kind, true, 100, "")
                } else {
                    respond(&id, &kind, false, 501, "")
                }
            }
            "StartReplayBuffer" => {
                if g.replay_active || g.slow_stop_polls > 0 {
                    respond(&id, &kind, false, 500, "")
                } else if std::mem::take(&mut g.still_stopping) {
                    respond(&id, &kind, true, 100, "")
                } else {
                    g.replay_active = true;
                    g.running_seconds = g.params.get("AdvOut/RecRBTime").cloned();
                    after.push(state_changed("STARTING", false));
                    after.push(state_changed("STARTED", true));
                    respond(&id, &kind, true, 100, "")
                }
            }
            "SaveReplayBuffer" => {
                if g.replay_active {
                    if !g.saving {
                        g.saving = true;
                        g.saves += 1;
                        let done = event("ReplayBufferSaved", &format!(r#"{{"savedReplayPath":"C:/Replay {}.mp4"}}"#, g.saves));
                        // the file is reported a moment after the answer
                        let (st, mut out) = (st.clone(), s.try_clone().unwrap());
                        thread::spawn(move || {
                            thread::sleep(SAVE_TIME);
                            let mut g = st.lock().unwrap(); // also keeps the two writers apart
                            g.saving = false;
                            send_text(&mut out, &done);
                        });
                    }
                    respond(&id, &kind, true, 100, "")
                } else {
                    respond(&id, &kind, false, 501, "")
                }
            }
            _ => respond(&id, &kind, false, 204, ""),
        };
        send_text(s, &reply);
        for e in after {
            send_text(s, &e);
        }
        drop(g);
    }
}

fn connect(f: &FakeObs, pw: &str) -> Result<ObsClient, ObsError> {
    ObsClient::connect(&f.addr, pw, Duration::from_secs(3))
}

#[test]
fn connects_without_a_password() {
    let f = FakeObs::start(None);
    let mut c = connect(&f, "").unwrap();
    assert!(c.replay_active().unwrap());
}

#[test]
fn authenticates_with_the_right_password() {
    let f = FakeObs::start(Some("supersecretpassword"));
    assert!(connect(&f, "supersecretpassword").is_ok());
}

#[test]
fn rejects_the_wrong_password_and_a_missing_one() {
    let f = FakeObs::start(Some("supersecretpassword"));
    assert!(matches!(connect(&f, "wrong"), Err(ObsError::AuthFailed)));
    assert!(matches!(connect(&f, ""), Err(ObsError::PasswordRequired)));
}

#[test]
fn refused_connection_is_a_clean_error() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap().to_string();
    drop(l);
    assert!(matches!(ObsClient::connect(&addr, "", Duration::from_millis(500)), Err(ObsError::Connect(_))));
}

#[test]
fn unknown_request_is_reported() {
    let f = FakeObs::start(None);
    let mut c = connect(&f, "").unwrap();
    let e = c.request("Nope", None).unwrap_err();
    assert!(matches!(e, ObsError::Request { code: 204, .. }));
}

#[test]
fn replay_length_is_pushed_restarted_and_verified() {
    let f = FakeObs::start(None);
    let mut c = connect(&f, "").unwrap();
    assert_eq!(c.ensure_replay_length(600, 10_000).unwrap(), Ensured::Applied);
    {
        let g = f.state.lock().unwrap();
        assert_eq!(g.params["SimpleOutput/RecRBTime"], "600");
        assert_eq!(g.params["AdvOut/RecRBTime"], "600");
        assert_eq!(g.params["SimpleOutput/RecRBSize"], "3200");
        assert!(g.replay_active, "buffer must be running again");
        assert_eq!(g.running_seconds.as_deref(), Some("600"), "restarted AFTER the new length was set");
        let stop = g.log.iter().position(|x| x == "StopReplayBuffer").unwrap();
        let start = g.log.iter().position(|x| x == "StartReplayBuffer").unwrap();
        let first_set = g.log.iter().position(|x| x == "SetProfileParameter").unwrap();
        assert!(stop < first_set && first_set < start, "stop, write, start: {:?}", g.log);
    }
    // asking again changes nothing and does not interrupt the buffer
    let before = f.state.lock().unwrap().log.len();
    assert_eq!(c.ensure_replay_length(600, 10_000).unwrap(), Ensured::Unchanged);
    let g = f.state.lock().unwrap();
    assert!(g.log[before..].iter().all(|x| x == "GetProfileParameter" || x == "GetReplayBufferStatus"), "{:?}", &g.log[before..]);
}

#[test]
fn a_setting_obs_does_not_keep_is_caught() {
    let f = FakeObs::start(None);
    f.state.lock().unwrap().forget_params = true;
    let mut c = connect(&f, "").unwrap();
    assert!(matches!(c.ensure_replay_length(300, 10_000), Err(ObsError::VerifyFailed(_))));
}

#[test]
fn a_slow_stop_is_waited_for() {
    let f = FakeObs::start(None);
    f.state.lock().unwrap().slow_stop_polls = 3;
    let mut c = connect(&f, "").unwrap();
    assert_eq!(c.ensure_replay_length(120, 10_000).unwrap(), Ensured::Applied);
}

#[test]
fn two_presses_make_one_save_and_both_lengths_come_back() {
    let f = FakeObs::start(None);
    let mut c = connect(&f, "").unwrap();
    let mut svc = ReplayService::new();
    svc.press(60);
    svc.press(600);
    assert_eq!(svc.tick(&mut c, 5_000).unwrap(), Some(0)); // sent
    assert_eq!(svc.tick(&mut c, 5_010).unwrap(), None); // in flight: nothing more
    let ev = c.next_event(Duration::from_secs(2)).unwrap().expect("ReplayBufferSaved");
    let saved = svc.on_event(&ev).expect("a saved replay");
    assert_eq!(saved.path, "C:/Replay 1.mp4");
    assert_eq!(saved.lengths, vec![600, 60]);
    assert_eq!(f.state.lock().unwrap().saves, 1, "one request for both buttons");
}

#[test]
fn events_during_a_request_are_not_lost() {
    let f = FakeObs::start(None);
    let mut c = connect(&f, "").unwrap();
    c.save_replay().unwrap();
    thread::sleep(SAVE_TIME * 3);
    c.replay_active().unwrap(); // the event is already waiting in front of this answer
    let ev = c.next_event(Duration::from_millis(500)).unwrap().expect("queued event");
    assert_eq!(ev.kind, "ReplayBufferSaved");
    assert!(c.next_event(Duration::from_millis(50)).unwrap().is_none());
}

#[test]
fn saving_with_the_buffer_off_is_an_error() {
    let f = FakeObs::start(None);
    f.state.lock().unwrap().replay_active = false;
    let mut c = connect(&f, "").unwrap();
    assert!(matches!(c.save_replay(), Err(ObsError::Request { code: 501, .. })));
    // and the failed press does not hold up the next one
    let mut svc = ReplayService::new();
    svc.press(60);
    assert!(svc.tick(&mut c, 5_000).is_err());
    c.start_replay().unwrap();
    svc.press(30);
    assert_eq!(svc.tick(&mut c, 7_000).unwrap(), Some(0));
    let saved = loop {
        let e = c.next_event(Duration::from_secs(2)).unwrap().expect("an event");
        if let Some(s) = svc.on_event(&e) {
            break s;
        }
    };
    assert_eq!(saved.lengths, vec![30]);
}

#[test]
fn a_loading_obs_is_waited_for() {
    let f = FakeObs::start(None);
    f.state.lock().unwrap().not_ready = 2;
    let mut c = connect(&f, "").unwrap();
    assert!(!c.is_ready().unwrap());
    assert!(matches!(c.ensure_replay_length(60, 10_000), Err(ObsError::Request { code: 207, .. })));
    assert!(c.is_ready().unwrap());
}

#[test]
fn back_to_back_saves_give_one_file() {
    let f = FakeObs::start(None);
    let mut c = connect(&f, "").unwrap();
    c.save_replay().unwrap();
    c.save_replay().unwrap();
    assert_eq!(c.next_event(Duration::from_secs(2)).unwrap().unwrap().kind, "ReplayBufferSaved");
    assert!(c.next_event(Duration::from_millis(300)).unwrap().is_none());
}

#[test]
fn big_messages_cross_the_wire() {
    // exercises the 16-bit and 64-bit frame lengths
    let f = FakeObs::start(None);
    let mut c = connect(&f, "").unwrap();
    let long = base64_encode(&vec![7u8; 90_000]);
    c.set_profile_parameter("SimpleOutput", "Big", &long).unwrap();
    assert_eq!(c.get_profile_parameter("SimpleOutput", "Big").unwrap().unwrap(), long);
}
