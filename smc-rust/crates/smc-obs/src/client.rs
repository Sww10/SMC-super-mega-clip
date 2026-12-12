use std::collections::VecDeque;
use std::time::{Duration, Instant};

use smc_json::Value;

use crate::protocol::{self, Incoming};
use crate::ws::{WebSocket, WsError};

#[derive(Debug)]
pub enum ObsError {
    /// Could not reach OBS (not running yet, wrong port...).
    Connect(WsError),
    /// OBS rejected the password.
    AuthFailed,
    /// OBS needs a password and none was given.
    PasswordRequired,
    /// OBS answered "no" to a request.
    Request { kind: String, code: i64, comment: String },
    Timeout,
    Closed,
    Protocol(&'static str),
    /// A setting was written but OBS did not keep it.
    VerifyFailed(String),
}

impl std::fmt::Display for ObsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ObsError::Connect(e) => write!(f, "cannot reach OBS: {e}"),
            ObsError::AuthFailed => write!(f, "OBS rejected the websocket password"),
            ObsError::PasswordRequired => write!(f, "OBS needs a websocket password"),
            ObsError::Request { kind, code, comment } => {
                write!(f, "OBS refused {kind} ({code})")?;
                // often there is no comment
                if comment.is_empty() { Ok(()) } else { write!(f, ": {comment}") }
            },
            ObsError::Timeout => write!(f, "OBS did not answer in time"),
            ObsError::Closed => write!(f, "OBS closed the connection"),
            ObsError::Protocol(s) => write!(f, "unexpected OBS message: {s}"),
            ObsError::VerifyFailed(s) => write!(f, "OBS did not keep the setting: {s}"),
        }
    }
}
impl std::error::Error for ObsError {}

impl From<WsError> for ObsError {
    fn from(e: WsError) -> Self {
        match e {
            WsError::Timeout => ObsError::Timeout,
            WsError::Closed => ObsError::Closed,
            WsError::Protocol(s) => ObsError::Protocol(s),
            other => ObsError::Connect(other),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub kind: String,
    pub data: Value,
}

pub struct ObsClient {
    ws: WebSocket,
    next_id: u64,
    events: VecDeque<Event>,
    pub request_timeout: Duration,
}

impl ObsClient {
    /// Connect and authenticate. `addr` is `host:port`.
    pub fn connect(addr: &str, password: &str, timeout: Duration) -> Result<ObsClient, ObsError> {
        let mut ws = WebSocket::connect(addr, "/", timeout).map_err(ObsError::Connect)?;
        let hello = ws.recv_text()?;
        let auth = match protocol::decode(&hello) {
            Some(Incoming::Hello { auth }) => auth,
            _ => return Err(ObsError::Protocol("expected Hello")),
        };
        let auth_str = match auth {
            Some(_) if password.is_empty() => return Err(ObsError::PasswordRequired),
            Some((challenge, salt)) => Some(protocol::auth_string(password, &salt, &challenge)),
            None => None,
        };
        ws.send_text(&protocol::identify(auth_str))?;
        match ws.recv_text() {
            Ok(t) => match protocol::decode(&t) {
                Some(Incoming::Identified) => {}
                _ => return Err(ObsError::Protocol("expected Identified")),
            },
            Err(WsError::Closed) if ws.close_code == Some(protocol::CLOSE_AUTH_FAILED) => {
                return Err(ObsError::AuthFailed)
            }
            Err(e) => return Err(e.into()),
        }
        Ok(ObsClient { ws, next_id: 1, events: VecDeque::new(), request_timeout: Duration::from_secs(10) })
    }

    /// Send a request and wait for ITS answer (events that arrive meanwhile are queued).
    pub fn request(&mut self, kind: &str, data: Option<Value>) -> Result<Value, ObsError> {
        let id = self.next_id.to_string();
        self.next_id += 1;
        self.ws.send_text(&protocol::request(kind, &id, data))?;
        let deadline = Instant::now() + self.request_timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(ObsError::Timeout);
            }
            self.ws.set_timeout(left.max(Duration::from_millis(10))).map_err(|_| ObsError::Closed)?;
            let text = self.ws.recv_text()?;
            match protocol::decode(&text) {
                Some(Incoming::Response { id: rid, ok, code, comment, data }) if rid == id => {
                    return if ok { Ok(data) } else { Err(ObsError::Request { kind: kind.into(), code, comment }) };
                }
                Some(Incoming::Event { kind, data }) => self.events.push_back(Event { kind, data }),
                _ => {}
            }
        }
    }

    /// False while OBS is still loading: it already answers then, but refuses every request.
    pub fn is_ready(&mut self) -> Result<bool, ObsError> {
        match self.request("GetReplayBufferStatus", None) {
            Ok(_) => Ok(true),
            Err(ObsError::Request { code: protocol::STATUS_NOT_READY, .. }) => Ok(false),
            // Any other "no" still proves that OBS is up.
            Err(ObsError::Request { .. }) => Ok(true),
            Err(e) => Err(e),
        }
    }

    /// Next event, waiting up to `wait`. `Ok(None)` = nothing happened.
    pub fn next_event(&mut self, wait: Duration) -> Result<Option<Event>, ObsError> {
        if let Some(e) = self.events.pop_front() {
            return Ok(Some(e));
        }
        self.ws.set_timeout(wait.max(Duration::from_millis(1))).map_err(|_| ObsError::Closed)?;
        match self.ws.recv_text() {
            Ok(t) => Ok(match protocol::decode(&t) {
                Some(Incoming::Event { kind, data }) => Some(Event { kind, data }),
                _ => None,
            }),
            Err(WsError::Timeout) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub fn close(&mut self) {
        self.ws.close();
    }
}
