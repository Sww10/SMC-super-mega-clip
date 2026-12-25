//! The parts of a clip the user marks to keep: in order, never overlapping.

/// Shorter parts are not worth a file.
pub const SHORTEST: f64 = 0.25;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cuts {
    parts: Vec<(f64, f64)>,
    /// Sections cut OUT (deleted) from the clip, sorted and merged.
    deleted: Vec<(f64, f64)>,
    selected: Option<usize>,
    /// "Start" was pressed, "End" not yet.
    open: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DeleteOutcome {
    /// Cancelled an open Start cut because the playhead hadn't moved far enough.
    Cancelled,
    /// Deleted `(from, to)` out of the clip.
    Deleted(f64, f64),
    /// Nothing marked to delete.
    Nothing,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Skip {
    Stay,
    Jump(f64),
    Stop(f64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Start,
    End,
}

/// 0:07, 12:34, 1:02:03
pub fn clock(t: f64) -> String {
    let t = t.max(0.0) as u64;
    match t / 3600 {
        0 => format!("{}:{:02}", t / 60, t % 60),
        h => format!("{h}:{:02}:{:02}", t / 60 % 60, t % 60),
    }
}

impl Cuts {
    pub fn parts(&self) -> &[(f64, f64)] {
        &self.parts
    }

    pub fn deleted(&self) -> &[(f64, f64)] {
        &self.deleted
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    pub fn open(&self) -> Option<f64> {
        self.open
    }

    pub fn select(&mut self, i: usize) {
        if i < self.parts.len() {
            self.selected = Some(i);
        }
    }

    /// Select whichever cut contains `t`, if any.
    pub fn select_at(&mut self, t: f64) -> bool {
        if let Some(i) = self.parts.iter().position(|(a, b)| (*a..=*b).contains(&t)) {
            self.selected = Some(i);
            true
        } else {
            false
        }
    }

    /// Begin a new part at `t`, or move the start of the part `t` is in. Returns what to tell the user.
    pub fn start(&mut self, t: f64) -> Result<String, String> {
        let Some(i) = self.parts.iter().position(|(a, b)| (*a..*b).contains(&t)) else {
            (self.open, self.selected) = (Some(t), None);
            return Ok(format!("Start {} → move on and click End cut", clock(t)));
        };
        if self.parts[i].1 - t < SHORTEST {
            return Err(format!("Too close to the end of cut #{}", i + 1));
        }
        self.parts[i].0 = t;
        (self.open, self.selected) = (None, Some(i));
        Ok(format!("Cut #{} now starts at {}", i + 1, clock(t)))
    }

    /// Finish the begun part at `t`, or move the end of the part `t` is in or the selected one.
    pub fn end(&mut self, t: f64) -> Result<String, String> {
        if let Some(a) = self.open {
            if t - a < SHORTEST {
                return Err("End must be after Start".into());
            }
            if let Some(i) = self.parts.iter().position(|p| p.0 < t && p.1 > a) {
                return Err(format!("That overlaps cut #{}", i + 1));
            }
            let i = self.parts.iter().filter(|p| p.0 < a).count();
            self.parts.insert(i, (a, t));
            (self.open, self.selected) = (None, Some(i));
            return Ok(format!("Cut #{}  {} → {}", i + 1, clock(a), clock(t)));
        }
        let inside = self.parts.iter().position(|(a, b)| *a < t && t <= *b);
        let Some(i) = inside.or(self.selected.filter(|i| self.parts[*i].0 < t)) else {
            return Err("Press Start cut first".into());
        };
        if t - self.parts[i].0 < SHORTEST {
            return Err(format!("Too close to the start of cut #{}", i + 1));
        }
        if self.parts.get(i + 1).is_some_and(|next| t > next.0) {
            return Err(format!("That overlaps cut #{}", i + 2));
        }
        self.parts[i].1 = t;
        self.selected = Some(i);
        Ok(format!("Cut #{} now ends at {}", i + 1, clock(t)))
    }

    /// Drag one edge; it stops at its neighbours.
    pub fn drag(&mut self, i: usize, edge: Edge, t: f64, duration: f64) {
        let Some(&(a, b)) = self.parts.get(i) else { return };
        let before = if i > 0 { self.parts[i - 1].1 } else { 0.0 };
        let after = self.parts.get(i + 1).map_or(duration, |n| n.0);
        self.parts[i] = match edge {
            Edge::Start => (t.min(b - SHORTEST).max(before), b),
            Edge::End => (a, t.max(a + SHORTEST).min(after)),
        };
        self.selected = Some(i);
    }

    /// Cancel an unfinished `Start cut`. Returns true if one was open.
    pub fn cancel(&mut self) -> bool {
        self.open.take().is_some()
    }

    pub fn remove(&mut self, i: usize) {
        if i < self.parts.len() {
            self.parts.remove(i);
            self.selected = if self.parts.is_empty() { None } else { Some(i.min(self.parts.len() - 1)) };
        }
    }

    /// Pick which cut Delete should remove: the selected one, the one under `now`, or the last one.
    pub fn target(&self, now: f64) -> Option<usize> {
        self.selected
            .filter(|i| *i < self.parts.len())
            .or_else(|| self.parts.iter().position(|(a, b)| (*a..=*b).contains(&now)))
            .or_else(|| self.parts.len().checked_sub(1))
    }

    /// Cut out (delete) `(a, b)` from the clip, merging overlapping deleted intervals.
    pub fn delete_range(&mut self, a: f64, b: f64) -> Option<(f64, f64)> {
        let (from, to) = (a.min(b).max(0.0), a.max(b));
        if to - from < SHORTEST {
            return None;
        }
        self.deleted.push((from, to));
        self.deleted.sort_by(|x, y| x.0.total_cmp(&y.0));
        let mut merged: Vec<(f64, f64)> = Vec::with_capacity(self.deleted.len());
        for (s, e) in self.deleted.drain(..) {
            if let Some(last) = merged.last_mut().filter(|last| s <= last.1 + 0.05) {
                last.1 = last.1.max(e);
            } else {
                merged.push((s, e));
            }
        }
        self.deleted = merged;
        Some((from, to))
    }

    /// Option B Delete: cut the marked range OUT of the video (either an open Start→now span,
    /// or the selected / playhead / last cut marker). Cancels an open Start cut if `now` is too close.
    pub fn delete_target(&mut self, now: f64) -> DeleteOutcome {
        if let Some(start) = self.open.take() {
            if let Some((a, b)) = self.delete_range(start, now) {
                return DeleteOutcome::Deleted(a, b);
            }
            return DeleteOutcome::Cancelled;
        }
        let Some(i) = self.target(now) else {
            return DeleteOutcome::Nothing;
        };
        let (a, b) = self.parts[i];
        self.remove(i);
        self.delete_range(a, b);
        DeleteOutcome::Deleted(a, b)
    }

    /// Undo a single deleted section by index.
    pub fn restore_deleted(&mut self, i: usize) {
        if i < self.deleted.len() {
            self.deleted.remove(i);
        }
    }

    /// Final kept video segments after applying any keep cuts AND subtracting all deleted sections.
    pub fn effective_parts(&self, duration: f64) -> Vec<(f64, f64)> {
        let base = if self.parts.is_empty() {
            if duration >= SHORTEST { vec![(0.0, duration)] } else { vec![] }
        } else {
            self.parts.clone()
        };
        if self.deleted.is_empty() {
            return base;
        }
        let mut out = base;
        for &(da, db) in &self.deleted {
            let mut next = Vec::with_capacity(out.len() + 1);
            for (pa, pb) in out {
                if db <= pa || da >= pb {
                    next.push((pa, pb));
                } else {
                    if da - pa >= SHORTEST {
                        next.push((pa, da));
                    }
                    if pb - db >= SHORTEST {
                        next.push((db, pb));
                    }
                }
            }
            out = next;
        }
        out
    }

    /// Whether live playback at `at` should jump over a deleted section or stop at a deleted tail.
    pub fn skip_target(&self, at: f64, duration: f64) -> Skip {
        for &(da, db) in &self.deleted {
            if at >= da - 0.04 && at < db - 0.04 {
                if duration > 0.0 && db >= duration - SHORTEST {
                    return Skip::Stop(da.max(0.0));
                }
                return Skip::Jump(db);
            }
        }
        Skip::Stay
    }

    /// First non-deleted timestamp in the clip (skips a deleted intro if present).
    pub fn first_playable(&self, duration: f64) -> f64 {
        self.deleted
            .first()
            .filter(|(da, _)| *da <= 0.05)
            .map_or(0.0, |(_, db)| db.min(duration.max(0.0)))
    }

    pub fn clear(&mut self) {
        *self = Cuts::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marking_keeps_order_and_never_overlaps() {
        let mut c = Cuts::default();
        assert!(c.end(3.0).is_err(), "nothing was started");
        c.start(10.0).unwrap();
        assert!(c.end(10.1).is_err() && c.open() == Some(10.0));
        c.end(15.0).unwrap();
        c.start(2.0).unwrap();
        assert!(c.end(11.0).is_err(), "would overlap");
        c.end(4.0).unwrap();
        assert_eq!((c.parts(), c.selected()), (&[(2.0, 4.0), (10.0, 15.0)][..], Some(0)));
        // inside a part, the same buttons move its edges
        c.start(11.0).unwrap();
        assert!(c.start(14.9).is_err());
        c.end(14.0).unwrap();
        assert_eq!(c.parts()[1], (11.0, 14.0));
        // after the selected part: its end moves there, up to the next one
        c.select(0);
        c.end(6.0).unwrap();
        c.select(0);
        assert!(c.end(20.0).is_err());
        assert_eq!(c.parts()[0], (2.0, 6.0));
        c.remove(0);
        assert_eq!((c.parts().len(), c.selected()), (1, Some(0)));
        assert_eq!(c.target(0.0), Some(0));
        c.start(0.5).unwrap();
        assert!(c.cancel() && c.open().is_none());
        c.remove(0);
        assert_eq!((c.parts().len(), c.selected(), c.target(0.0)), (0, None, None));
    }

    #[test]
    fn dragging_stops_at_the_neighbours() {
        let mut c = Cuts { parts: vec![(1.0, 2.0), (4.0, 6.0)], ..Default::default() };
        c.drag(1, Edge::Start, 0.5, 10.0);
        c.drag(1, Edge::End, 99.0, 10.0);
        c.drag(0, Edge::End, 0.0, 10.0);
        assert_eq!(c.parts(), [(1.0, 1.25), (2.0, 10.0)]);
        c.drag(7, Edge::End, 1.0, 10.0);
    }

    #[test]
    fn clocks() {
        assert_eq!((clock(7.9), clock(754.0), clock(3723.0)), ("0:07".into(), "12:34".into(), "1:02:03".into()));
    }

    #[test]
    fn deleting_sections_cuts_out_and_skips_in_preview() {
        let mut c = Cuts::default();
        // Mark 10..20 and press Delete -> removes 10..20 from 60s clip.
        c.start(10.0).unwrap();
        c.end(20.0).unwrap();
        assert_eq!(c.delete_target(20.0), DeleteOutcome::Deleted(10.0, 20.0));
        assert!(c.parts().is_empty());
        assert_eq!(c.deleted(), [(10.0, 20.0)]);
        assert_eq!(c.effective_parts(60.0), [(0.0, 10.0), (20.0, 60.0)]);
        assert_eq!(c.skip_target(5.0, 60.0), Skip::Stay);
        assert_eq!(c.skip_target(10.0, 60.0), Skip::Jump(20.0));
        assert_eq!(c.skip_target(20.0, 60.0), Skip::Stay);

        // Delete a second section directly from open Start cut -> 35..45.
        c.start(35.0).unwrap();
        assert_eq!(c.delete_target(45.0), DeleteOutcome::Deleted(35.0, 45.0));
        assert_eq!(c.deleted(), [(10.0, 20.0), (35.0, 45.0)]);
        assert_eq!(c.effective_parts(60.0), [(0.0, 10.0), (20.0, 35.0), (45.0, 60.0)]);

        // Overlapping delete merges cleanly, and tail delete triggers Skip::Stop.
        c.delete_range(44.0, 60.0);
        assert_eq!(c.deleted(), [(10.0, 20.0), (35.0, 60.0)]);
        assert_eq!(c.effective_parts(60.0), [(0.0, 10.0), (20.0, 35.0)]);
        assert_eq!(c.skip_target(35.0, 60.0), Skip::Stop(35.0));

        // Restoring a deleted section brings it back.
        c.restore_deleted(0);
        assert_eq!(c.deleted(), [(35.0, 60.0)]);
        assert_eq!(c.effective_parts(60.0), [(0.0, 35.0)]);

        // Intro delete advances first_playable.
        c.delete_range(0.0, 4.0);
        assert_eq!(c.first_playable(60.0), 4.0);

        // Open Start cut without moving cancels cleanly.
        c.start(12.0).unwrap();
        assert_eq!(c.delete_target(12.05), DeleteOutcome::Cancelled);
        assert!(c.open().is_none());
    }
}
