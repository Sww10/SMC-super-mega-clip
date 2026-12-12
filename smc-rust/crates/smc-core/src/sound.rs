//! How one sound track of a clip is heard: its loudness, and the stretches that are silent.

#[derive(Clone, Debug, PartialEq)]
pub struct Heard {
    /// 1 is as recorded.
    pub gain: f32,
    /// Seconds in the clip, in order and never touching.
    mutes: Vec<(f64, f64)>,
}

impl Default for Heard {
    fn default() -> Heard {
        Heard { gain: 1.0, mutes: vec![] }
    }
}

impl Heard {
    pub fn at(gain: f32) -> Heard {
        Heard { gain, ..Heard::default() }
    }

    /// Nothing was changed: it sounds as recorded.
    pub fn is_plain(&self) -> bool {
        self.mutes.is_empty() && (self.gain - 1.0).abs() < 0.005
    }

    pub fn mutes(&self) -> &[(f64, f64)] {
        &self.mutes
    }

    /// Silence a stretch; it grows together with those it touches.
    pub fn mute(&mut self, a: f64, b: f64) {
        let (mut from, mut to) = (a.min(b).max(0.0), a.max(b));
        if to <= from {
            return;
        }
        self.mutes.retain(|m| {
            let apart = m.1 < from || m.0 > to;
            if !apart {
                (from, to) = (from.min(m.0), to.max(m.1));
            }
            apart
        });
        self.mutes.push((from, to));
        self.mutes.sort_by(|a, b| a.0.total_cmp(&b.0));
    }

    /// Bring the silent stretch at this moment back. False: there is none.
    pub fn unmute(&mut self, t: f64) -> bool {
        let before = self.mutes.len();
        self.mutes.retain(|m| !(m.0..=m.1).contains(&t));
        self.mutes.len() != before
    }

    pub fn is_muted(&self, t: f64) -> bool {
        self.mutes.iter().any(|m| (m.0..m.1).contains(&t))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stretches_grow_together_and_go_again() {
        let mut h = Heard::default();
        assert!(h.is_plain() && !Heard::at(0.0).is_plain());
        h.mute(8.0, 6.0); // dragged from right to left
        h.mute(1.0, 2.0);
        h.mute(3.0, 3.0);
        assert_eq!(h.mutes(), [(1.0, 2.0), (6.0, 8.0)]);
        h.mute(1.5, 4.0);
        assert_eq!(h.mutes(), [(1.0, 4.0), (6.0, 8.0)]);
        assert!(h.is_muted(3.9) && !h.is_muted(4.0) && !h.unmute(5.0) && h.unmute(7.0));
        assert_eq!(h.mutes(), [(1.0, 4.0)]);
    }
}
