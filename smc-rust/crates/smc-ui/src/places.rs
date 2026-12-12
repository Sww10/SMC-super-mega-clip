//! Where the user stopped watching the last few clips, in the Gallery or in the player.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

const MOST: usize = 8;
/// This close to the beginning or the end a clip starts over.
const EDGE: f64 = 0.6;

/// The one watched last is at the back; the oldest makes room.
#[derive(Default)]
pub(crate) struct Places(VecDeque<(PathBuf, f64)>);

impl Places {
    pub fn keep(&mut self, clip: &Path, at: f64, duration: f64) {
        self.forget(clip);
        if at < EDGE || at > duration - EDGE {
            return;
        }
        if self.0.len() >= MOST {
            self.0.pop_front();
        }
        self.0.push_back((clip.to_path_buf(), at));
    }

    /// 0 if it is not known.
    pub fn of(&self, clip: &Path) -> f64 {
        self.0.iter().find(|p| p.0 == clip).map_or(0.0, |p| p.1)
    }

    pub fn forget(&mut self, clip: &Path) {
        self.0.retain(|p| p.0 != clip);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_eight_are_known() {
        let mut p = Places::default();
        let name = |i: i32| PathBuf::from(format!("{i}.mp4"));
        (0..8).for_each(|i| p.keep(&name(i), 2.0 + f64::from(i), 60.0));
        p.keep(&name(0), 30.0, 60.0); // watched again: now the newest
        p.keep(&name(8), 5.0, 60.0);
        assert_eq!((p.of(&name(0)), p.of(&name(1)), p.of(&name(2)), p.of(&name(8))), (30.0, 0.0, 4.0, 5.0));
        p.keep(&name(2), 59.9, 60.0);
        assert_eq!(p.of(&name(2)), 0.0, "watched to the end");
        assert_eq!(p.0.len(), 7);
    }
}
