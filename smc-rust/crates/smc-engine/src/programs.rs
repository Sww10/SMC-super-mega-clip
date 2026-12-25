//! Which programs are heard on which track. Only decides; `sound` listens to them.
//!
//! Windows gives the sound of a program together with everything that program started, so two trees that
//! overlap would be heard twice. A program whose tree holds the game, a custom app track, or SMC is left out
//! of Other apps.

use std::collections::{BTreeSet, HashMap, HashSet};

use smc_audio::ControlConfig;
use smc_core::config::TrackKind;

/// So many programs of their own on the Other apps track.
const MOST_OTHERS: usize = 16;
/// The same for a game that runs several times.
const MOST_GAMES: usize = 3;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Process {
    pub parent: u32,
    /// In small letters.
    pub exe: String,
}

/// Every running process by its number.
pub type Processes = HashMap<u32, Process>;

#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    /// For each track in `config.tracks`, the processes whose trees are heard. That of the microphone stays empty.
    pub tracks: Vec<BTreeSet<u32>>,
    /// The game, custom app tracks, SMC and what contains them: these may never be on Other apps.
    pub not_other: HashSet<u32>,
}

struct Trees<'a> {
    all: &'a Processes,
    children: HashMap<u32, Vec<u32>>,
}

impl Trees<'_> {
    /// The process that started this one. Windows gives numbers again, so it may be none of its family.
    fn parent(&self, pid: u32) -> Option<u32> {
        let p = self.all.get(&pid)?.parent;
        (p != 0 && p != pid && self.all.contains_key(&p)).then_some(p)
    }

    fn above(&self, pid: u32) -> impl Iterator<Item = u32> + '_ {
        // Numbers given again can even make a circle.
        std::iter::successors(self.parent(pid), |p| self.parent(*p)).take(64)
    }

    /// The topmost of a program that runs as many processes (browsers, Discord), as long as `ok`.
    fn root(&self, pid: u32, ok: impl Fn(u32) -> bool) -> u32 {
        let exe = self.all.get(&pid).map(|p| &p.exe);
        self.above(pid).take_while(|p| self.all.get(p).map(|x| &x.exe) == exe && ok(*p)).last().unwrap_or(pid)
    }

    fn add_below(&self, pid: u32, to: &mut HashSet<u32>) {
        let mut next = vec![pid];
        while let Some(p) = next.pop() {
            if to.insert(p) {
                next.extend(self.children.get(&p).into_iter().flatten());
            }
        }
    }

    fn named(&self, names: &[&str]) -> BTreeSet<u32> {
        self.all.iter().filter(|(_, p)| names.contains(&p.exe.as_str())).map(|(pid, _)| self.root(*pid, |_| true)).collect()
    }
}

/// `playing`: the processes that have a line to the speakers.
pub fn plan(config: &ControlConfig, all: &Processes, playing: &[u32]) -> Plan {
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    all.iter().for_each(|(pid, p)| children.entry(p.parent).or_default().push(*pid));
    let trees = Trees { all, children };

    let mut tracks: Vec<BTreeSet<u32>> = vec![BTreeSet::new(); config.tracks.len()];
    let mut claimed: HashSet<u32> = HashSet::new();
    // Ancestors of any already-claimed process must also be excluded from custom tracks,
    // because WASAPI process-tree loopback on a parent (e.g. steam.exe) would re-capture its child (game.exe).
    let mut claimed_above: HashSet<u32> = HashSet::new();

    // Pass 1: Game track (auto-detected or user-pinned game).
    let game_exe = config.game_exe.rsplit(['\\', '/']).next().unwrap_or_default().to_lowercase();
    for (i, t) in config.tracks.iter().enumerate() {
        if t.kind != TrackKind::Game {
            continue;
        }
        if config.game_pid != 0 && all.contains_key(&config.game_pid) {
            tracks[i].insert(config.game_pid);
        } else if !game_exe.is_empty() {
            tracks[i] = trees.named(&[&game_exe]).into_iter().take(MOST_GAMES).collect();
        }
        for &pid in &tracks[i] {
            trees.add_below(pid, &mut claimed);
            claimed_above.extend(trees.above(pid));
        }
    }

    // Pass 2: User-added custom app tracks (never overlapping descendants OR ancestors of claimed trees).
    for (i, t) in config.tracks.iter().enumerate() {
        let TrackKind::App { exe, .. } = &t.kind else { continue };
        let low = exe.to_lowercase();
        if low.is_empty() {
            continue;
        }
        let mut found = trees.named(&[low.as_str()]);
        found.retain(|pid| {
            !claimed.contains(pid)
                && !claimed_above.contains(pid)
                && !trees.above(*pid).any(|a| claimed.contains(&a))
        });
        for &pid in &found {
            trees.add_below(pid, &mut claimed);
            claimed_above.extend(trees.above(pid));
        }
        tracks[i] = found;
    }

    // Everything excluded from Other apps: dedicated tracks, exclude_exes, and SMC itself.
    let out: Vec<&str> = config.exclude_exes.iter().map(String::as_str).chain(["smc.exe"]).collect();
    let mut known: HashSet<u32> = HashSet::new();
    let mut above: HashSet<u32> = HashSet::new();
    let excluded = all.iter().filter(|(_, p)| out.contains(&p.exe.as_str())).map(|(pid, _)| *pid);
    let ours = [config.smc_pid, std::process::id()];
    let dedicated = tracks.iter().flat_map(|s| s.iter().copied());
    let roots: Vec<u32> = dedicated.chain(excluded).chain(ours).collect();
    for r in roots {
        trees.add_below(r, &mut known);
        above.extend(trees.above(r));
    }

    // Pass 3: Other apps catch-all track.
    if config.other_enabled {
        if let Some(other_idx) = config.tracks.iter().position(|t| t.kind == TrackKind::Other) {
            let may = |p: u32| !known.contains(&p) && !above.contains(&p);
            let others: BTreeSet<u32> =
                playing.iter().filter(|p| **p != 0 && all.contains_key(p) && may(**p)).map(|p| trees.root(*p, may)).collect();
            // One that another one started is in that one's tree already.
            let alone = others.iter().filter(|p| !trees.above(**p).any(|a| others.contains(&a)));
            tracks[other_idx] = alone.take(MOST_OTHERS).copied().collect();
        }
    }
    known.extend(above);
    Plan { tracks, not_other: known }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smc_core::config::{AudioTrack, Level};

    fn processes(list: &[(u32, u32, &str)]) -> Processes {
        list.iter().map(|(pid, parent, exe)| (*pid, Process { parent: *parent, exe: (*exe).into() })).collect()
    }

    fn set<const N: usize>(v: [u32; N]) -> BTreeSet<u32> {
        v.into()
    }

    #[test]
    fn every_program_is_on_one_track() {
        let all = processes(&[
            (1, 0, "explorer.exe"),
            (10, 1, "steam.exe"), (11, 10, "game.exe"), (12, 11, "helper.exe"), // steam's tree holds the game
            (20, 1, "spotify.exe"), (21, 20, "spotify.exe"), (22, 20, "spotify.exe"),
            (30, 1, "chrome.exe"), (31, 30, "chrome.exe"),
            (40, 1, "smc.exe"), (41, 40, "ffplay.exe"),
            (50, 1, "nahimic3.exe"),
            (60, 1, "player.exe"), (61, 60, "codec.exe"),
        ]);
        let tracks = vec![
            AudioTrack::builtin(TrackKind::Game, Level::default()),
            AudioTrack::app("spotify.exe", "Spotify".into(), String::new()),
            AudioTrack::builtin(TrackKind::Mic, Level::default()),
            AudioTrack::builtin(TrackKind::Other, Level::default()),
        ];
        let config = ControlConfig {
            game_exe: r"C:\Games\Game.exe".into(),
            exclude_exes: vec!["nahimic3.exe".into()],
            smc_pid: 40,
            tracks,
            ..Default::default()
        };
        let playing = [10, 11, 12, 22, 31, 41, 50, 60, 61, 999];
        let p = plan(&config, &all, &playing);
        assert_eq!(p.tracks, vec![set([11]), set([20]), set([]), set([30, 60])]);
        assert!(p.not_other.contains(&1) && p.not_other.contains(&10) && !p.not_other.contains(&30));

        // Default config has 3 built-in tracks: [Mic, Game, Other] (no hardcoded Discord).
        let p = plan(&ControlConfig { smc_pid: 40, ..Default::default() }, &all, &[12, 11, 22, 31]);
        assert_eq!(p.tracks.len(), 3);
        assert_eq!(p.tracks[2], set([11, 20, 30]));
        let p = plan(&ControlConfig { other_enabled: false, ..Default::default() }, &all, &playing);
        assert!(p.tracks[2].is_empty());
    }

    #[test]
    fn a_circle_of_parents_ends() {
        let all = processes(&[(5, 6, "a.exe"), (6, 5, "a.exe")]);
        let p = plan(&ControlConfig::default(), &all, &[5, 6]);
        assert!(p.tracks[2].len() <= 2);
    }

    #[test]
    fn launcher_custom_track_never_double_captures_child_game() {
        let all = processes(&[
            (1, 0, "explorer.exe"),
            (10, 1, "steam.exe"),
            (11, 10, "game.exe"),
            (20, 1, "discord.exe"),
        ]);
        let config = ControlConfig {
            game_exe: "game.exe".into(),
            game_pid: 11,
            tracks: vec![
                AudioTrack::builtin(TrackKind::Game, Level::default()),
                AudioTrack::app("steam.exe", "Steam".into(), String::new()),
                AudioTrack::app("discord.exe", "Discord".into(), String::new()),
                AudioTrack::builtin(TrackKind::Other, Level::default()),
            ],
            ..Default::default()
        };
        let p = plan(&config, &all, &[10, 11, 20]);
        assert_eq!(p.tracks[0], set([11]));
        assert!(p.tracks[1].is_empty(), "steam.exe is an ancestor of game.exe and must not duplicate it");
        assert_eq!(p.tracks[2], set([20]));
    }
}
