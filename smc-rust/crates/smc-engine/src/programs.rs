//! Which programs are heard on which track. Only decides; `sources` listens to them.
//!
//! Windows gives the sound of a program together with everything that program started, so two trees that
//! overlap would be heard twice. A program whose tree holds the game, Discord or SMC is left out.

use std::collections::{BTreeSet, HashMap, HashSet};

use smc_audio::ControlConfig;

pub const GAME: usize = 0;
pub const DISCORD: usize = 1;
pub const MIC: usize = 2;
pub const OTHER: usize = 3;

const DISCORDS: [&str; 4] = ["discord.exe", "discordptb.exe", "discordcanary.exe", "discorddevelopment.exe"];
/// So many programs of their own on the last track.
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
    /// For each track the processes whose trees are heard. That of the microphone stays empty.
    pub tracks: [BTreeSet<u32>; 4],
    /// The game, Discord, SMC and what contains them: these may never be on the last track.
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

    let mut tracks: [BTreeSet<u32>; 4] = Default::default();
    let game_exe = config.game_exe.rsplit(['\\', '/']).next().unwrap_or_default().to_lowercase();
    if config.game_pid != 0 && all.contains_key(&config.game_pid) {
        tracks[GAME].insert(config.game_pid);
    } else if !game_exe.is_empty() {
        tracks[GAME] = trees.named(&[&game_exe]).into_iter().take(MOST_GAMES).collect();
    }
    let own: Vec<&str> = config.discord_exes.iter().map(String::as_str).collect();
    tracks[DISCORD] = trees.named(if own.is_empty() { &DISCORDS } else { &own });
    let game = tracks[GAME].clone();
    tracks[DISCORD].retain(|p| !game.contains(p));

    let out: Vec<&str> = config.exclude_exes.iter().map(String::as_str).chain(["smc.exe"]).collect();
    let mut known: HashSet<u32> = HashSet::new();
    let mut above: HashSet<u32> = HashSet::new();
    let excluded = all.iter().filter(|(_, p)| out.contains(&p.exe.as_str())).map(|(pid, _)| *pid);
    let ours = [config.smc_pid, std::process::id()];
    let roots: Vec<u32> = tracks[GAME].iter().chain(&tracks[DISCORD]).copied().chain(excluded).chain(ours).collect();
    for r in roots {
        trees.add_below(r, &mut known);
        above.extend(trees.above(r));
    }

    if config.other_enabled {
        let may = |p: u32| !known.contains(&p) && !above.contains(&p);
        let others: BTreeSet<u32> =
            playing.iter().filter(|p| **p != 0 && all.contains_key(p) && may(**p)).map(|p| trees.root(*p, may)).collect();
        // One that another one started is in that one's tree already.
        let alone = others.iter().filter(|p| !trees.above(**p).any(|a| others.contains(&a)));
        tracks[OTHER] = alone.take(MOST_OTHERS).copied().collect();
    }
    known.extend(above);
    Plan { tracks, not_other: known }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            (20, 1, "discord.exe"), (21, 20, "discord.exe"), (22, 20, "discord.exe"),
            (30, 1, "chrome.exe"), (31, 30, "chrome.exe"),
            (40, 1, "smc.exe"), (41, 40, "ffplay.exe"),
            (50, 1, "nahimic3.exe"),
            (60, 1, "player.exe"), (61, 60, "codec.exe"),
        ]);
        let config = ControlConfig {
            game_exe: r"C:\Games\Game.exe".into(),
            exclude_exes: vec!["nahimic3.exe".into()],
            smc_pid: 40,
            ..Default::default()
        };
        let playing = [10, 11, 12, 22, 31, 41, 50, 60, 61, 999];
        let p = plan(&config, &all, &playing);
        assert_eq!(p.tracks, [set([11]), set([20]), set([]), set([30, 60])]);
        assert!(p.not_other.contains(&1) && p.not_other.contains(&10) && !p.not_other.contains(&30));

        // Nothing is known of the game yet: it is one of the others, with what it started.
        let p = plan(&ControlConfig { smc_pid: 40, ..Default::default() }, &all, &[12, 11, 31]);
        assert_eq!(p.tracks[OTHER], set([11, 30]));
        let p = plan(&ControlConfig { other_enabled: false, ..Default::default() }, &all, &playing);
        assert!(p.tracks[OTHER].is_empty());
    }

    #[test]
    fn a_circle_of_parents_ends() {
        let all = processes(&[(5, 6, "a.exe"), (6, 5, "a.exe")]);
        let p = plan(&ControlConfig::default(), &all, &[5, 6]);
        assert!(p.tracks[OTHER].len() <= 2);
    }
}
