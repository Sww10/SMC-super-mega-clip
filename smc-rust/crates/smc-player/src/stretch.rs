//! Faster or slower sound with the same pitch: pieces of the sound are laid over each other where
//! they fit best (WSOLA).

/// Pairs (left, right) per piece; about 11 ms at 48 kHz.
const HOP: usize = 512;
/// How far a piece may move to fit better.
const REACH: usize = 240;

#[derive(Default)]
pub struct Stretch {
    input: Vec<[f32; 2]>,
    /// Where the next piece ideally starts in `input`.
    at: f64,
    /// What would follow the last piece; it fades into the next one.
    tail: Vec<[f32; 2]>,
    out: Vec<[f32; 2]>,
}

impl Stretch {
    /// Fill `to`. `more(n)` delivers the next `n` pairs of the original.
    pub fn fill(&mut self, to: &mut [[f32; 2]], speed: f64, mut more: impl FnMut(usize) -> Vec<[f32; 2]>) {
        while self.out.len() < to.len() {
            let need = self.at as usize + REACH + 2 * HOP;
            if self.input.len() < need {
                let new = more(need - self.input.len());
                self.input.extend(new);
                self.input.resize(need, [0.0; 2]);
            }
            let ideal = self.at as usize;
            let start = if self.tail.is_empty() { ideal } else { self.best(ideal) };
            for i in 0..HOP {
                let new = self.input[start + i];
                self.out.push(match self.tail.get(i) {
                    Some(old) => {
                        let k = i as f32 / HOP as f32;
                        [old[0] * (1.0 - k) + new[0] * k, old[1] * (1.0 - k) + new[1] * k]
                    }
                    None => new,
                });
            }
            self.tail.clear();
            self.tail.extend_from_slice(&self.input[start + HOP..start + 2 * HOP]);
            self.at += HOP as f64 * speed;
            let done = (self.at as usize).saturating_sub(REACH).min(self.input.len());
            self.input.drain(..done);
            self.at -= done as f64;
        }
        to.copy_from_slice(&self.out[..to.len()]);
        self.out.drain(..to.len());
    }

    /// The start close to `ideal` that looks most like the natural continuation.
    fn best(&self, ideal: usize) -> usize {
        let score = |start: usize| -> f32 {
            let (mut same, mut power) = (0.0, 1e-6);
            for (old, new) in self.tail.iter().zip(&self.input[start..]).step_by(4) {
                let (a, b) = (old[0] + old[1], new[0] + new[1]);
                same += a * b;
                power += b * b;
            }
            same / power.sqrt()
        };
        let mut best = (score(ideal), ideal);
        for start in (ideal.saturating_sub(REACH)..=ideal + REACH).step_by(4) {
            let s = score(start);
            if s > best.0 + 1e-4 {
                best = (s, start);
            }
        }
        best.1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(speed: f64) -> (Vec<[f32; 2]>, usize) {
        let mut pos = 0usize;
        let mut s = Stretch::default();
        let mut out = vec![[0.0; 2]; 48_000];
        for part in out.chunks_mut(480) {
            s.fill(part, speed, |n| {
                let wave = |i: usize| (i as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 0.5;
                let v = (pos..pos + n).map(|i| [wave(i); 2]).collect();
                pos += n;
                v
            });
        }
        (out, pos)
    }

    #[test]
    fn keeps_the_pitch_and_changes_the_length() {
        for speed in [0.5, 1.0, 1.5, 2.0] {
            let (out, used) = tone(speed);
            let ups = out.windows(2).filter(|w| w[0][0] < 0.0 && w[1][0] >= 0.0).count();
            assert!((432..=448).contains(&ups), "{ups} Hz at {speed}");
            assert!((used as f64 - 48_000.0 * speed).abs() < 2_500.0, "{used} at {speed}");
            let loud = out[2_000..].chunks(480).map(|c| c.iter().fold(0f32, |m, p| m.max(p[0].abs())));
            let quietest = loud.fold(1f32, f32::min);
            assert!(quietest > 0.4, "a hole in the sound at {speed}: {quietest}");
        }
    }
}
