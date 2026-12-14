//! Remembers which game is being played.

use std::time::{Duration, Instant};

use smc_core::games::{identify, DESKTOP};
use smc_win::apps::{self, AppWindow};

/// A clip made this long after leaving the game still belongs to it.
const REMEMBER: Duration = Duration::from_secs(180);
/// Some games go on without a window after they were closed, and Steam may keep them like that for minutes.
const NO_WINDOW: Duration = Duration::from_secs(6);

#[derive(Clone, Debug, PartialEq)]
pub struct Game {
    pub name: String,
    pub exe: String,
    pub pid: u32,
}

#[derive(Default)]
pub struct Playing {
    /// The last one on screen, and when it was: for the name of a clip made right after leaving it.
    last: Option<(Game, Instant)>,
    /// It is still open.
    open: bool,
    /// Since when it has no window.
    bare: Option<Instant>,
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
        self.update(seen, Instant::now(), &apps::is_running, &apps::has_window);
    }

    fn update(&mut self, seen: Option<Game>, now: Instant, running: &dyn Fn(u32) -> bool, window: &dyn Fn(u32) -> bool) {
        match seen {
            Some(g) => (self.last, self.open, self.bare) = (Some((g, now)), true, None),
            // A minimized game is still played: its sound goes on. A closed one is over at once; only its name
            // stays a while, so that "save what just happened" right after quitting is filed correctly.
            None => {
                let Some((g, _)) = self.last.as_ref().filter(|_| self.open) else { return };
                let bare = if window(g.pid) { None } else { Some(self.bare.unwrap_or(now)) };
                self.bare = bare;
                self.open = running(g.pid) && bare.is_none_or(|t| now.duration_since(t) < NO_WINDOW);
            }
        }
    }

    /// What is open now, on screen or minimized: its sound belongs on the game track.
    pub fn game(&self) -> Option<&Game> {
        self.last.as_ref().filter(|_| self.open).map(|(g, _)| g)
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
        p.update(Some(g.clone()), t, &|_| true, &|_| true);
        assert_eq!(p.clip_name(), "FiveM");
        p.update(None, t + Duration::from_secs(9999), &|_| true, &|_| true);
        assert_eq!(p.game(), Some(&g), "minimized");
        p.update(None, t + Duration::from_secs(10_000), &|_| false, &|_| false);
        assert!(p.game().is_none(), "closed: over at once");
        assert_eq!(p.clip_name(), "FiveM", "but what just happened was in it");
    }

    #[test]
    fn a_game_without_a_window_is_closed() {
        let g = Game { name: "Cuphead".into(), exe: "Cuphead.exe".into(), pid: 7 };
        let t = Instant::now();
        let at = |s| t + Duration::from_secs(s);
        let mut p = Playing::default();
        p.update(Some(g.clone()), t, &|_| true, &|_| true);
        p.update(None, at(2), &|_| true, &|_| false);
        p.update(None, at(4), &|_| true, &|_| true);
        p.update(None, at(7), &|_| true, &|_| false);
        p.update(None, at(11), &|_| true, &|_| false);
        assert!(p.game().is_some(), "it only changes its window");
        p.update(None, at(13), &|_| true, &|_| false);
        assert!(p.game().is_none());
        p.update(None, at(15), &|_| true, &|_| true);
        assert!(p.game().is_none(), "over until it is on screen again");
        p.update(Some(g), at(17), &|_| true, &|_| true);
        assert!(p.game().is_some());
    }
}
