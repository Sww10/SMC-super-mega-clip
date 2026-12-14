//! Recording follows the mouse from one monitor to the other.

use std::time::{Duration, Instant};

use smc_json::Value;
use smc_obs::setup::{DISPLAY, GAME_ITEM, SCENE};
use smc_obs::{ObsClient, ObsError};
use smc_win::monitor::{self, Monitor};

const EVERY: Duration = Duration::from_millis(200);
/// A monitor may be plugged in or moved at any time.
const COUNT_EVERY: Duration = Duration::from_secs(5);

/// What OBS shows now. It starts with the main monitor and the game.
#[derive(Default)]
pub struct Screens {
    all: Vec<Monitor>,
    counted: Option<Instant>,
    looked: Option<Instant>,
    /// `None` while it is the one OBS started with.
    shown: Option<String>,
    /// The mouse just arrived there; only passing by does not count.
    next: Option<String>,
    game_hidden: bool,
}

#[derive(Debug, PartialEq)]
struct Change {
    monitor: Option<String>,
    hide_game: Option<bool>,
}

impl Screens {
    /// `game`: where the window of the game is, if its picture lies over the monitor's.
    pub fn tick(&mut self, obs: &mut ObsClient, follow: bool, game: Option<(i32, i32)>) -> Result<(), ObsError> {
        let due = |t: Option<Instant>, every| t.is_none_or(|t| t.elapsed() >= every);
        if (!follow && self.shown.is_none() && !self.game_hidden) || !due(self.looked, EVERY) {
            return Ok(());
        }
        self.looked = Some(Instant::now());
        if due(self.counted, COUNT_EVERY) {
            self.counted = Some(Instant::now());
            self.all = monitor::all();
        }
        let change = self.plan(follow.then(monitor::mouse).flatten(), follow, game);
        if let Some(id) = change.monitor {
            let settings = obj(vec![("monitor_id", id.as_str().into())]);
            let data = vec![("inputName", DISPLAY.into()), ("inputSettings", settings), ("overlay", Value::Bool(true))];
            unless_refused(obs.request("SetInputSettings", Some(obj(data))))?;
        }
        if let Some(hide) = change.hide_game {
            let item = ("sceneItemId", Value::Int(GAME_ITEM));
            let data = vec![("sceneName", SCENE.into()), item, ("sceneItemEnabled", Value::Bool(!hide))];
            unless_refused(obs.request("SetSceneItemEnabled", Some(obj(data))))?;
        }
        Ok(())
    }

    /// The monitor to go on with: the one with the mouse, or the one with the game, or the main one.
    pub fn wish(&mut self, follow: bool, game: Option<(i32, i32)>) -> Option<Monitor> {
        let due = |t: Option<Instant>, every| t.is_none_or(|t| t.elapsed() >= every);
        if !due(self.looked, EVERY) {
            return None;
        }
        self.looked = Some(Instant::now());
        if due(self.counted, COUNT_EVERY) {
            self.counted = Some(Instant::now());
            self.all = monitor::all();
        }
        let place = if follow { monitor::mouse() } else { game };
        let id = self.plan(place, follow || game.is_some(), None).monitor?;
        self.all.iter().find(|m| m.id == id).cloned()
    }

    fn plan(&mut self, mouse: Option<(i32, i32)>, follow: bool, game: Option<(i32, i32)>) -> Change {
        let mut change = Change { monitor: None, hide_game: None };
        let Some(main) = self.all.first().map(|m| m.id.clone()) else { return change };
        let now = self.shown.clone().unwrap_or_else(|| main.clone());
        let wish = match mouse {
            Some(at) => monitor::at(&self.all, at).map_or(main.clone(), |m| m.id.clone()),
            None if follow => now.clone(), // Windows hides the mouse for a moment
            None => main.clone(),
        };
        if wish.is_empty() || wish == now {
            self.next = None;
        } else if follow && self.next.as_ref() != Some(&wish) {
            self.next = Some(wish);
        } else {
            self.next = None;
            self.shown = (wish != main).then(|| wish.clone());
            change.monitor = Some(wish);
        }
        // The game would cover the other monitor.
        let now = self.shown.as_ref().unwrap_or(&main);
        let hide = follow && game.and_then(|g| monitor::at(&self.all, g)).is_some_and(|m| m.id != *now);
        if hide != self.game_hidden {
            self.game_hidden = hide;
            change.hide_game = Some(hide);
        }
        change
    }
}

/// OBS saying no to this is no reason to stop recording.
fn unless_refused(r: Result<Value, ObsError>) -> Result<(), ObsError> {
    match r {
        Ok(_) | Err(ObsError::Request { .. }) => Ok(()),
        Err(e) => Err(e),
    }
}

fn obj(pairs: Vec<(&str, Value)>) -> Value {
    Value::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_mouse_and_comes_back() {
        let m = |id: &str, x, y, width, height| Monitor { id: id.into(), x, y, width, height };
        let mut s = Screens { all: vec![m("main", 0, 0, 2560, 1440), m("left", -1366, 672, 1366, 768)], ..Default::default() };
        let game = Some((1280, 720));
        let left = Some((-500, 900));
        let nothing = Change { monitor: None, hide_game: None };
        assert_eq!(s.plan(Some((5, 5)), true, game), nothing);
        assert_eq!(s.plan(left, true, game), nothing, "perhaps only passing by");
        assert_eq!(s.plan(left, true, game), Change { monitor: Some("left".into()), hide_game: Some(true) });
        assert_eq!(s.plan(left, true, game), nothing);
        assert_eq!(s.plan(None, true, game), nothing, "Windows asks for permission");
        assert_eq!(s.plan(None, false, game), Change { monitor: Some("main".into()), hide_game: Some(false) }, "switched off");
    }
}
