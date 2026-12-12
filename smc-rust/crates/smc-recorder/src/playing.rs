//! Remembers which game is being played.

use std::time::{Duration, Instant};

use smc_core::games::{identify, DESKTOP};
use smc_win::apps::{self, AppWindow};

/// A clip made this long after leaving the game still belongs to it.
const REMEMBER: Duration = Duration::from_secs(180);

#[derive(Clone, Debug, PartialEq)]
pub struct Game {
    pub name: String,
    pub exe: String,
    pub pid: u32,
}

#[derive(Default)]
pub struct Playing {
    last: Option<(Game, Instant)>,
    /// Where its window is; `None` while it is minimized.
    pub place: Option<(i32, i32)>,
}

fn game(w: AppWindow) -> Option<(Game, (i32, i32))> {
    let name = identify(&w.exe, &w.class, &w.title, w.fullscreen)?;
    Some((Game { name, exe: w.exe, pid: w.pid }, w.place))
}

impl Playing {
    /// Look at the screen now.
    pub fn look(&mut self) {
        let seen = apps::foreground().and_then(game).or_else(|| apps::visible().into_iter().find_map(game));
        let (seen, place) = seen.unzip();
        self.place = place;
        self.update(seen, Instant::now(), &apps::is_running);
    }

    fn update(&mut self, seen: Option<Game>, now: Instant, running: &dyn Fn(u32) -> bool) {
        match seen {
            Some(g) => self.last = Some((g, now)),
            None => {
                // Keep a minimized game, for its sound; forget a closed one after a while, so that
                // "save what just happened" right after quitting is still filed correctly.
                let gone = |(g, t): &(Game, Instant)| !running(g.pid) && now.duration_since(*t) > REMEMBER;
                if self.last.as_ref().is_some_and(gone) {
                    self.last = None;
                }
            }
        }
    }

    /// Whose sound belongs on the game track.
    pub fn game(&self) -> Option<&Game> {
        self.last.as_ref().map(|(g, _)| g)
    }

    /// The name a clip made now is filed under.
    pub fn clip_name(&self) -> String {
        let recent = self.last.as_ref().filter(|(_, t)| t.elapsed() <= REMEMBER);
        recent.map_or(DESKTOP.to_string(), |(g, _)| g.name.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_game_is_remembered_while_it_runs_and_shortly_after() {
        let g = Game { name: "FiveM".into(), exe: "FiveM.exe".into(), pid: 7 };
        let t = Instant::now();
        let mut p = Playing::default();
        assert_eq!(p.clip_name(), DESKTOP);
        p.update(Some(g.clone()), t, &|_| true);
        assert_eq!(p.clip_name(), "FiveM");
        p.update(None, t + Duration::from_secs(9999), &|_| true);
        assert_eq!(p.game(), Some(&g), "minimized");
        p.update(None, t + Duration::from_secs(60), &|_| false);
        assert!(p.game().is_some(), "just closed");
        p.update(None, t + Duration::from_secs(200), &|_| false);
        assert!(p.game().is_none());
    }
}
