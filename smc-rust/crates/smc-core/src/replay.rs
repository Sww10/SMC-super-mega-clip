//! Instant Replay rules, learned the hard way in the Python version:
//!
//! * up to 5 buttons ("slots"), exactly one is the *primary* one;
//! * OBS keeps one rolling buffer sized to the longest enabled slot (+1 s margin);
//! * pressing buttons must never restart the recorder, and two presses in the same second must
//!   both produce their clip -> the presses are queued and answered with **one** save request;
//! * a clip must be exactly as long as asked: cut at the first keyframe at or after the point, so
//!   it is never longer than requested (stream copy, no re-encode, no extra load).

pub const MAX_SLOTS: usize = 5;
pub const MIN_SECS: u32 = 5;
pub const MAX_SECS: u32 = 3600;
/// OBS needs a moment between two SaveReplayBuffer requests.
pub const MIN_SAVE_GAP_MS: u64 = 1100;
/// Give up waiting for OBS to report a save after this long.
pub const INFLIGHT_TIMEOUT_MS: u64 = 15_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    pub seconds: u32,
    pub hotkey: String,
    pub enabled: bool,
    pub primary: bool,
}

impl Slot {
    pub fn new(seconds: u32, hotkey: &str) -> Slot {
        Slot { seconds, hotkey: hotkey.to_string(), enabled: true, primary: false }
    }
}

/// What everybody begins with: five buttons, from the quick laugh to the whole round.
pub fn usual() -> Vec<Slot> {
    let all = [(30, "alt+1"), (60, "alt+2"), (120, "alt+3"), (300, "alt+4"), (600, "alt+5")];
    let mut v: Vec<Slot> = all.map(|(s, k)| Slot::new(s, k)).into();
    v[2].primary = true;
    v
}

/// Clean user input: 1..=5 slots, seconds clamped, duplicate hotkeys blanked, exactly one primary
/// and it is an enabled one (the first enabled slot if none was chosen).
pub fn normalize(slots: Vec<Slot>) -> Vec<Slot> {
    let mut seen: Vec<String> = Vec::new();
    let mut out: Vec<Slot> = Vec::new();
    for s in slots.into_iter().take(MAX_SLOTS) {
        let mut hk = s.hotkey.trim().to_lowercase();
        if !hk.is_empty() {
            if seen.contains(&hk) {
                hk.clear();
            } else {
                seen.push(hk.clone());
            }
        }
        out.push(Slot { seconds: s.seconds.clamp(MIN_SECS, MAX_SECS), hotkey: hk, enabled: s.enabled, primary: s.primary });
    }
    if out.is_empty() {
        out.push(Slot { seconds: 60, hotkey: "alt+s".into(), enabled: true, primary: true });
    }
    let any_enabled = out.iter().any(|s| s.enabled);
    let keep = out
        .iter()
        .position(|s| s.primary && (s.enabled || !any_enabled))
        .or_else(|| out.iter().position(|s| s.enabled))
        .unwrap_or(0);
    for (i, s) in out.iter_mut().enumerate() {
        s.primary = i == keep;
    }
    out
}

/// Seconds the OBS rolling buffer must hold: the longest enabled slot plus a 1 s margin.
pub fn buffer_seconds(slots: &[Slot]) -> u32 {
    slots.iter().filter(|s| s.enabled).map(|s| s.seconds).max().unwrap_or(60) + 1
}

/// The most RAM the OBS buffer may ever take (MB).
pub const BUFFER_LIMIT: u32 = 6144;

/// Room for the OBS buffer (MB) at `kbps`, with some to spare.
pub fn buffer_megabytes(seconds: u32, kbps: u32) -> u32 {
    let minute = (f64::from(kbps) * 60.0 / 8.0 / 1000.0 * 1.25).max(320.0);
    ((f64::from(seconds) / 60.0 * minute) as u32).clamp(512, BUFFER_LIMIT)
}

/// What the user typed as a length: "1:30", or plain seconds.
pub fn parse_length(text: &str) -> Option<u32> {
    let t = text.trim();
    let secs = match t.split_once(':') {
        Some((m, s)) if s.trim().len() <= 2 => {
            let s: u32 = s.trim().parse().ok().filter(|s| *s < 60)?;
            m.trim().parse::<u32>().ok()?.checked_mul(60)?.checked_add(s)?
        }
        Some(_) => return None,
        None => t.parse().ok()?,
    };
    (MIN_SECS..=MAX_SECS).contains(&secs).then_some(secs)
}

/// "1:30", "10:00", "45 sec" -> what the sidebar shows.
pub fn label(seconds: u32) -> String {
    if seconds < 60 { format!("{seconds} sec") } else { format!("{}:{:02}", seconds / 60, seconds % 60) }
}

// ------------------------------------------------------------------------------------ save queue

/// What the caller should do next.
#[derive(Debug, PartialEq, Eq)]
pub enum Pump {
    /// Nothing queued, or a save is still in flight.
    Idle,
    /// Something is queued; ask again after this many milliseconds.
    Wait(u64),
    /// Send ONE SaveReplayBuffer now. The list is every clip length wanted, longest first.
    Send(Vec<u32>),
}

#[derive(Default, Debug)]
pub struct SaveQueue {
    queued: Vec<u32>,
    inflight: Option<(Vec<u32>, u64)>,
    last_sent: Option<u64>,
}

impl SaveQueue {
    pub fn new() -> Self {
        Self::default()
    }

    /// A replay button was pressed.
    pub fn press(&mut self, seconds: u32) {
        self.queued.push(seconds);
    }

    pub fn pump(&mut self, now_ms: u64) -> Pump {
        if let Some((_, t)) = &self.inflight {
            if now_ms.saturating_sub(*t) > INFLIGHT_TIMEOUT_MS {
                self.inflight = None; // OBS never answered: stop waiting, keep working
            } else {
                return Pump::Idle;
            }
        }
        if self.queued.is_empty() {
            return Pump::Idle;
        }
        if let Some(last) = self.last_sent {
            let since = now_ms.saturating_sub(last);
            if since < MIN_SAVE_GAP_MS {
                return Pump::Wait(MIN_SAVE_GAP_MS - since);
            }
        }
        let mut wanted = std::mem::take(&mut self.queued);
        wanted.sort_unstable_by(|a, b| b.cmp(a));
        wanted.dedup();
        self.inflight = Some((wanted.clone(), now_ms));
        self.last_sent = Some(now_ms);
        Pump::Send(wanted)
    }

    /// OBS reported a saved replay file: which clip lengths does it answer? (longest first)
    pub fn on_saved(&mut self) -> Vec<u32> {
        self.inflight.take().map(|(v, _)| v).unwrap_or_default()
    }

    /// OBS refused the save. Forget it, so the next press is not held up or mixed with it.
    pub fn on_failed(&mut self) {
        self.inflight = None;
    }
}

// ------------------------------------------------------------------------------------- cut plan

/// Where to cut a saved buffer so the clip is *at most* `want` seconds long.
#[derive(Debug, PartialEq)]
pub struct CutPlan {
    pub start: f64,
    pub length: f64,
    /// true when no cut is needed (the file is not longer than asked)
    pub whole: bool,
}

/// `keyframes` must be sorted ascending (seconds). The clip starts at the first keyframe at or
/// after `duration - want`, so it is never longer than asked (up to one GOP shorter). With no
/// keyframe information it falls back to the exact point.
pub fn plan_cut(duration: f64, want: f64, keyframes: &[f64]) -> CutPlan {
    if want >= duration - 0.05 {
        return CutPlan { start: 0.0, length: duration, whole: true };
    }
    let point = duration - want;
    let start = keyframes.iter().copied().find(|k| *k >= point - 1e-3).filter(|k| *k < duration).unwrap_or(point);
    CutPlan { start, length: duration - start, whole: false }
}

/// File name for an extra clip derived from a longer save, e.g. `Game [last 1-00].mkv`.
pub fn derived_name(stem: &str, seconds: u32, ext: &str) -> String {
    format!("{stem} [last {}-{:02}].{}", seconds / 60, seconds % 60, ext.trim_start_matches('.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(secs: u32, hk: &str, en: bool, pr: bool) -> Slot {
        Slot { seconds: secs, hotkey: hk.into(), enabled: en, primary: pr }
    }

    #[test]
    fn typed_lengths() {
        assert_eq!(["1:30", " 90 ", "0:05", "60:00"].map(parse_length), [Some(90), Some(90), Some(5), Some(3600)]);
        for bad in ["", "abc", "1:75", "0:04", "60:01", "1:2:3", "-1:00", "99999999:00"] {
            assert_eq!(parse_length(bad), None, "{bad}");
        }
    }

    #[test]
    fn empty_input_gives_a_default_primary() {
        let n = normalize(vec![]);
        assert_eq!(n.len(), 1);
        assert!(n[0].primary && n[0].enabled && n[0].seconds == 60);
    }

    #[test]
    fn exactly_one_enabled_primary() {
        let n = normalize(vec![s(60, "a", false, true), s(120, "b", true, false), s(300, "c", true, true)]);
        assert_eq!(n.iter().filter(|x| x.primary).count(), 1);
        assert!(n.iter().find(|x| x.primary).unwrap().enabled);
        assert_eq!(n[2].seconds, 300);
        assert!(n[2].primary); // the first enabled slot that asked to be primary
    }

    #[test]
    fn clamps_dedupes_and_limits() {
        let many: Vec<Slot> = (0..9).map(|i| s(if i == 0 { 1 } else { 99_999 }, "ALT+S", true, false)).collect();
        let n = normalize(many);
        assert_eq!(n.len(), MAX_SLOTS);
        assert_eq!(n[0].seconds, MIN_SECS);
        assert_eq!(n[1].seconds, MAX_SECS);
        assert_eq!(n[0].hotkey, "alt+s");
        assert!(n[1..].iter().all(|x| x.hotkey.is_empty()));
    }

    #[test]
    fn buffer_follows_longest_enabled_slot() {
        let v = vec![s(60, "", true, true), s(600, "", false, false), s(120, "", true, false)];
        assert_eq!(buffer_seconds(&v), 121);
        assert_eq!(buffer_megabytes(121, 18_000), 645);
        assert_eq!(buffer_megabytes(10, 10_000), 512);
        assert_eq!(buffer_megabytes(60, 80_000), 750);
    }

    #[test]
    fn labels() {
        assert_eq!(label(45), "45 sec");
        assert_eq!(label(90), "1:30");
        assert_eq!(label(600), "10:00");
    }

    #[test]
    fn two_presses_share_one_save_request() {
        let mut q = SaveQueue::new();
        q.press(60);
        q.press(600);
        q.press(60);
        assert_eq!(q.pump(10_000), Pump::Send(vec![600, 60]));
        assert_eq!(q.pump(10_050), Pump::Idle); // in flight
        assert_eq!(q.on_saved(), vec![600, 60]);
        assert_eq!(q.on_saved(), Vec::<u32>::new());
    }

    #[test]
    fn saves_are_spaced_out() {
        let mut q = SaveQueue::new();
        q.press(60);
        assert_eq!(q.pump(0), Pump::Send(vec![60]));
        q.on_saved();
        q.press(120);
        assert_eq!(q.pump(300), Pump::Wait(800));
        assert_eq!(q.pump(1100), Pump::Send(vec![120]));
    }

    #[test]
    fn a_lost_save_does_not_block_forever() {
        let mut q = SaveQueue::new();
        q.press(60);
        q.pump(0);
        q.press(120);
        assert_eq!(q.pump(14_000), Pump::Idle);
        assert_eq!(q.pump(16_000), Pump::Send(vec![120]));
    }

    #[test]
    fn cut_is_never_longer_than_asked() {
        let kf = [0.0, 2.0, 4.0, 6.0, 8.0];
        let p = plan_cut(10.0, 3.0, &kf); // point = 7.0 -> next keyframe 8.0
        assert_eq!(p, CutPlan { start: 8.0, length: 2.0, whole: false });
        assert!(p.length <= 3.0);
        let p = plan_cut(10.0, 4.0, &kf); // point = 6.0 -> exactly on a keyframe
        assert_eq!((p.start, p.length), (6.0, 4.0));
    }

    #[test]
    fn short_files_are_kept_whole() {
        assert!(plan_cut(30.0, 60.0, &[0.0]).whole);
        assert!(plan_cut(60.0, 60.0, &[]).whole);
    }

    #[test]
    fn no_keyframes_falls_back_to_the_exact_point() {
        let p = plan_cut(100.0, 30.0, &[]);
        assert_eq!((p.start, p.length), (70.0, 30.0));
    }

    #[test]
    fn derived_clip_names() {
        assert_eq!(derived_name("Valorant 2026", 60, "mkv"), "Valorant 2026 [last 1-00].mkv");
        assert_eq!(derived_name("x", 90, ".mp4"), "x [last 1-30].mp4");
    }
}
