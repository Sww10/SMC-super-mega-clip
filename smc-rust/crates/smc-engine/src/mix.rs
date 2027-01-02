//! Dynamic N tracks of sound on one clock. Every packet knows when it was heard, and is added at that place;
//! what is old enough is written. So silence, late starts and several programs on a track need no special
//! care, and a track can not drift away from the pictures.

use std::collections::VecDeque;

pub const RATE: u64 = 48_000;
/// Bytes of one moment for `tracks` stereo 16-bit tracks.
pub const fn frame_bytes(tracks: usize) -> usize {
    tracks * 2 * 2
}
/// So long after now a track is written, and packets that come later are lost.
pub const LATE: u64 = RATE * 15 / 100;
/// A packet further ahead than this has a wrong time.
const AHEAD: u64 = RATE * 2;
/// A change of loudness takes so long, else it clicks.
const RAMP: f32 = 480.0;

/// Where the next packet of one source belongs.
#[derive(Debug, Default)]
pub struct Place {
    next: Option<u64>,
}

impl Place {
    /// Times of packets jump around a little. As long as they stay near, one packet follows the other without
    /// a gap; `at` is only believed after a real one.
    pub fn of(&mut self, at: u64, count: u64) -> u64 {
        const LOOSE: u64 = RATE / 50;
        let here = match self.next {
            Some(n) if at.abs_diff(n) <= LOOSE => n,
            _ => at,
        };
        self.next = Some(here + count);
        here
    }
}

#[derive(Debug)]
pub struct Mix {
    /// The moment of the first one in `tracks`.
    from: u64,
    tracks: Vec<VecDeque<[f32; 2]>>,
    wanted: Vec<f32>,
    gain: Vec<f32>,
}

impl Mix {
    pub fn new(track_count: usize) -> Mix {
        let n = track_count.max(1);
        Mix {
            from: 0,
            tracks: vec![VecDeque::new(); n],
            wanted: vec![1.0; n],
            gain: vec![1.0; n],
        }
    }

    pub fn track_count(&self) -> usize {
        self.tracks.len()
    }

    /// 0 is silent, 1 as it is.
    pub fn set_gains(&mut self, to: &[f32]) {
        for (dst, src) in self.wanted.iter_mut().zip(to.iter().copied()) {
            *dst = src;
        }
    }

    /// Left and right in turns, heard from the moment `at` on.
    pub fn add(&mut self, track: usize, at: u64, samples: &[f32]) {
        if track >= self.tracks.len() || at > self.from + AHEAD + LATE {
            return;
        }
        let late = self.from.saturating_sub(at) as usize;
        let start = at.saturating_sub(self.from) as usize;
        let line = &mut self.tracks[track];
        for (i, s) in samples.chunks_exact(2).skip(late).enumerate() {
            match line.get_mut(start + i) {
                Some(have) => *have = [have[0] + s[0], have[1] + s[1]],
                None => {
                    line.resize(start + i, [0.0; 2]);
                    line.push_back([s[0], s[1]]);
                }
            }
        }
    }

    /// Everything before the moment `to`, as it is written into the file.
    pub fn take(&mut self, to: u64) -> Vec<u8> {
        let n = self.tracks.len();
        let frame = frame_bytes(n);
        let count = to.saturating_sub(self.from) as usize;
        let mut out = vec![0; count * frame];
        for t in 0..n {
            let there = self.tracks[t].len().min(count);
            let mut gain = self.gain[t];
            for (i, s) in self.tracks[t].drain(..there).enumerate() {
                gain += (self.wanted[t] - gain).clamp(-1.0 / RAMP, 1.0 / RAMP);
                for (c, v) in s.iter().enumerate() {
                    let v = (soft(v * gain) * 32767.0) as i16;
                    let p = i * frame + t * 4 + c * 2;
                    out[p..p + 2].copy_from_slice(&v.to_le_bytes());
                }
            }
            let rest = (count - there) as f32 / RAMP;
            self.gain[t] = gain + (self.wanted[t] - gain).clamp(-rest, rest);
        }
        self.from = self.from.max(to);
        out
    }
}

/// Several loud programs together are bent instead of cut off.
fn soft(v: f32) -> f32 {
    let a = v.abs();
    if a <= 0.9 { v } else { (0.9 + 0.1 * ((a - 0.9) / 0.1).tanh()).copysign(v) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn left(b: &[u8], tracks: usize, track: usize) -> Vec<i16> {
        let frame = frame_bytes(tracks);
        b.chunks(frame).map(|f| i16::from_le_bytes([f[track * 4], f[track * 4 + 1]])).collect()
    }

    #[test]
    fn sounds_meet_at_their_moment() {
        let mut m = Mix::new(5);
        m.add(0, 3, &[0.5, 0.0, 0.5, 0.0]);
        m.add(0, 4, &[0.25, 0.0, 0.25, 0.0]); // another program at the same time
        m.add(4, 0, &[0.5, 0.5]);
        let b = m.take(8);
        assert_eq!(b.len(), 8 * frame_bytes(5));
        assert_eq!(left(&b, 5, 0), [0, 0, 0, 16383, 24575, 8191, 0, 0]);
        assert_eq!((left(&b, 5, 4)[0], left(&b, 5, 1)), (16383, vec![0; 8]));
        m.add(0, 6, &[0.5, 0.0, 0.5, 0.0, 0.5, 0.0]); // two of them too late
        assert_eq!(left(&m.take(10), 5, 0), [16383, 0]);
        m.add(0, 10 + AHEAD * 9, &[1.0, 1.0]); // a wrong time must not fill the memory
        assert!(m.tracks[0].is_empty());
        assert!(m.take(5).is_empty());
    }

    #[test]
    fn muting_fades_and_loud_is_bent() {
        let mut m = Mix::new(3);
        m.set_gains(&[0.0, 1.0, 1.0]);
        m.add(0, 0, &[0.5; 2000]);
        m.add(1, 0, &[3.0; 2000]);
        let b = m.take(1000);
        let l = left(&b, 3, 0);
        assert!(l[0] > 16000 && l[240] < 8300 && l[240] > 8000 && l[600] == 0, "{l:?}");
        assert!(left(&b, 3, 1).iter().all(|v| *v > 32000));
        // While nothing is heard the loudness changes, too.
        m.set_gains(&[1.0; 3]);
        m.take(2000);
        m.add(0, 2000, &[0.5; 2]);
        assert_eq!(left(&m.take(2001), 3, 0), [16383]);
    }

    #[test]
    fn packets_follow_each_other_unless_there_was_a_gap() {
        let mut p = Place::default();
        assert_eq!((p.of(1000, 480), p.of(1490, 480), p.of(1950, 480)), (1000, 1480, 1960));
        assert_eq!((p.of(9000, 480), p.of(9480, 480)), (9000, 9480));
    }
}
