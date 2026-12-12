//! What SMC does with OBS's replay buffer.
//!
//! The hard-won rule (Python v2.1.7): OBS reads the replay length from its **in-memory** profile,
//! not from `basic.ini` while running. Writing the file does nothing until restart; so we push the
//! values over the websocket, restart the buffer, and READ THEM BACK before believing it.

use std::time::{Duration, Instant};

use smc_core::replay::{buffer_megabytes, Pump, SaveQueue};
use smc_json::Value;

use crate::client::{Event, ObsClient, ObsError};
use crate::protocol::STATUS_OUTPUT_RUNNING;

/// OBS keeps the buffer settings in two places depending on the output mode.
const CATEGORIES: [&str; 2] = ["SimpleOutput", "AdvOut"];

fn obj(pairs: &[(&str, Value)]) -> Value {
    Value::Obj(pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect())
}

#[derive(Debug, PartialEq, Eq)]
pub enum Ensured {
    /// Already the right length; nothing touched (so no recording was interrupted).
    Unchanged,
    /// Length changed and verified.
    Applied,
}

impl ObsClient {
    pub fn get_profile_parameter(&mut self, category: &str, name: &str) -> Result<Option<String>, ObsError> {
        let r = self.request(
            "GetProfileParameter",
            Some(obj(&[("parameterCategory", category.into()), ("parameterName", name.into())])),
        )?;
        Ok(r.get("parameterValue").and_then(Value::as_str).map(str::to_string))
    }

    pub fn set_profile_parameter(&mut self, category: &str, name: &str, value: &str) -> Result<(), ObsError> {
        self.request(
            "SetProfileParameter",
            Some(obj(&[
                ("parameterCategory", category.into()),
                ("parameterName", name.into()),
                ("parameterValue", value.into()),
            ])),
        )?;
        Ok(())
    }

    pub fn replay_active(&mut self) -> Result<bool, ObsError> {
        let r = self.request("GetReplayBufferStatus", None)?;
        Ok(r.get("outputActive").and_then(Value::as_bool).unwrap_or(false))
    }

    pub fn start_replay(&mut self) -> Result<(), ObsError> {
        self.request("StartReplayBuffer", None).map(|_| ())
    }

    pub fn stop_replay(&mut self) -> Result<(), ObsError> {
        self.request("StopReplayBuffer", None).map(|_| ())
    }

    pub fn save_replay(&mut self) -> Result<(), ObsError> {
        self.request("SaveReplayBuffer", None).map(|_| ())
    }

    pub fn record_active(&mut self) -> Result<bool, ObsError> {
        let r = self.request("GetRecordStatus", None)?;
        Ok(r.get("outputActive").and_then(Value::as_bool).unwrap_or(false))
    }

    pub fn start_record(&mut self) -> Result<(), ObsError> {
        self.request("StartRecord", None).map(|_| ())
    }

    pub fn set_input_mute(&mut self, input: &str, muted: bool) -> Result<(), ObsError> {
        self.request("SetInputMute", Some(obj(&[("inputName", input.into()), ("inputMuted", Value::Bool(muted))])))
            .map(|_| ())
    }

    pub fn set_input_volume(&mut self, input: &str, percent: u32) -> Result<(), ObsError> {
        let volume = Value::Float(percent.min(100) as f64 / 100.0);
        self.request("SetInputVolume", Some(obj(&[("inputName", input.into()), ("inputVolumeMul", volume)]))).map(|_| ())
    }

    pub fn stop_record(&mut self) -> Result<(), ObsError> {
        self.request("StopRecord", None).map(|_| ())
    }

    fn replay_becomes(&mut self, active: bool, timeout: Duration) -> Result<bool, ObsError> {
        let end = Instant::now() + timeout;
        loop {
            if self.replay_active()? == active {
                return Ok(true);
            }
            if Instant::now() >= end {
                return Ok(false);
            }
            std::thread::sleep(Duration::from_millis(40));
        }
    }

    /// Start the buffer and make sure it runs. Right after a stop OBS already reports "inactive"
    /// but is still busy stopping: it then answers OK to a start and silently ignores it.
    fn start_replay_for_sure(&mut self) -> Result<(), ObsError> {
        for _ in 0..20 {
            match self.start_replay() {
                Ok(()) | Err(ObsError::Request { code: STATUS_OUTPUT_RUNNING, .. }) => {}
                Err(e) => return Err(e),
            }
            if self.replay_becomes(true, Duration::from_millis(400))? {
                return Ok(());
            }
        }
        Err(ObsError::VerifyFailed("the replay buffer did not start".into()))
    }

    /// Make the replay buffer exactly `seconds` long. Only touches OBS if it is not already.
    pub fn ensure_replay_length(&mut self, seconds: u32, kbps: u32) -> Result<Ensured, ObsError> {
        let want = seconds.to_string();
        let mut same = true;
        for cat in CATEGORIES {
            if self.get_profile_parameter(cat, "RecRBTime")?.as_deref() != Some(want.as_str()) {
                same = false;
            }
        }
        let was_active = self.replay_active()?;
        if same && was_active {
            return Ok(Ensured::Unchanged);
        }
        if was_active {
            self.stop_replay()?;
            if !self.replay_becomes(false, Duration::from_secs(8))? {
                return Err(ObsError::VerifyFailed("the replay buffer did not stop".into()));
            }
        }
        let mb = buffer_megabytes(seconds, kbps).to_string();
        for cat in CATEGORIES {
            self.set_profile_parameter(cat, "RecRB", "true")?;
            self.set_profile_parameter(cat, "RecRBTime", &want)?;
            self.set_profile_parameter(cat, "RecRBSize", &mb)?;
        }
        self.start_replay_for_sure()?;
        for cat in CATEGORIES {
            let got = self.get_profile_parameter(cat, "RecRBTime")?;
            if got.as_deref() != Some(want.as_str()) {
                return Err(ObsError::VerifyFailed(format!("{cat}/RecRBTime is {got:?}, wanted {want}")));
            }
        }
        Ok(Ensured::Applied)
    }
}

/// A replay file OBS finished, and which clip lengths it answers (longest first).
#[derive(Debug, PartialEq, Eq)]
pub struct SavedReplay {
    pub path: String,
    pub lengths: Vec<u32>,
}

/// Drives the save queue against OBS: button presses in, finished files out.
pub struct ReplayService {
    queue: SaveQueue,
}

impl Default for ReplayService {
    fn default() -> Self {
        Self::new()
    }
}

impl ReplayService {
    pub fn new() -> Self {
        ReplayService { queue: SaveQueue::new() }
    }

    /// A replay button was pressed.
    pub fn press(&mut self, seconds: u32) {
        self.queue.press(seconds);
    }

    /// Call often (e.g. every 50 ms). Returns how long until it wants to be called again, if work is waiting.
    /// After an error the presses are dropped: saving them later would capture the wrong moment.
    pub fn tick(&mut self, obs: &mut ObsClient, now_ms: u64) -> Result<Option<u64>, ObsError> {
        match self.queue.pump(now_ms) {
            Pump::Idle => Ok(None),
            Pump::Wait(ms) => Ok(Some(ms)),
            Pump::Send(_) => {
                if let Err(e) = obs.save_replay() {
                    self.queue.on_failed();
                    return Err(e);
                }
                Ok(Some(0))
            }
        }
    }

    /// Feed every OBS event through here.
    pub fn on_event(&mut self, e: &Event) -> Option<SavedReplay> {
        if e.kind != "ReplayBufferSaved" {
            return None;
        }
        let path = e.data.get("savedReplayPath")?.as_str()?.to_string();
        Some(SavedReplay { path, lengths: self.queue.on_saved() })
    }
}
