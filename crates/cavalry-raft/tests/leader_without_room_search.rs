//! A search for a cluster that loses a committed entry, or stays without a leader,
//! when a leader's log directory has no room (`spec/cluster.md`, "The commit
//! position"; ADR 0201; CLAUDE.md, invariants 1 and 3). Three members in memory under
//! a delivery seed of loss and delay. At moments the seed draws, the leader's disk is
//! filled for up to 60 s, one member at a time, sometimes with its sender held first,
//! so that its log is longer than the others'; and members are halted, parted, stalled
//! while their drivers run, and started again on the log directory they kept.
//!
//! The check of every step is `elected_cluster`'s, and one more: at or past the
//! position where a leader's recording stopped, that leader commits nothing. At the
//! end every fault but the full disk ends, and the cluster commits an entry within
//! [`SETTLE_MS`] while that disk is still full.
//!
//! Each run of `just test` searches the seeds of [`SEEDS`] and [`WIDE_SEEDS`]. A wider search names its
//! own: `NO_ROOM_SEARCH_FROM`, `NO_ROOM_SEARCH_COUNT` and `NO_ROOM_SEARCH_MS`.

mod elected_cluster;

use std::hash::{DefaultHasher, Hash, Hasher};

use cavalry_raft::memory::Cluster;
use cavalry_raft::{ElectionState, Role};
use elected_cluster::Safety;

/// The members.
const IDS: [i32; 5] = [0, 1, 2, 3, 4];

/// The seeds `just test` runs. At 103 and 140 the search, with a leader that gives
/// up whoever can vote, ends with a cluster that elects nobody, two of its members
/// holding a vote floor; 137, 150, 160 and 223 of the first 300 seeds do so too. At 184
/// it ends with a leader that cannot write and never gives up, when that leader takes a
/// follower's report that came late for a floor the follower still holds. At 614 it ends
/// with nobody elected again, when that leader counts a voter that has not said that it
/// holds a floor: it took the leader, failed to join its log, and canvassed.
const SEEDS: [u64; 4] = [103, 140, 184, 614];

/// The seeds `just test` runs of the wide form, which adds to the draws: five voters at
/// the odd seeds, a log directory replaced now and then, and on half the full disks a
/// recording that cannot even start.
const WIDE_SEEDS: [u64; 2] = [1, 2];

/// How long `cavalry doctor`'s finding has to stay before an operator does what it says.
const OPERATOR_MS: u64 = 20_000;

/// How long the cluster may take to commit once the other faults have ended: the
/// startup canvass of a member started again last, 60 s, and the times a member with
/// the longest log may stand aside by then, each with an election after it.
const SETTLE_MS: u64 = 240_000;

/// A xorshift generator: the search is the seed's alone.
struct Draw(u64);

impl Draw {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    /// A value below `bound`.
    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }

    /// One of `items`.
    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        let len = u64::try_from(items.len()).expect("a short list");
        let index = usize::try_from(self.below(len)).expect("an index of the list");
        items[index]
    }
}

fn setting(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

/// What one seed's run saw.
#[derive(Default)]
struct Seen {
    entries: u32,
    /// Leaders whose disk was filled.
    filled: u64,
    /// Leaders that gave up leadership with their recording stopped.
    gave_up: u64,
    /// Of them, one that had given up before in the same run of its process.
    again: u64,
    /// The longest a leader led on with its recording stopped.
    longest_wait_ms: u64,
    /// Log directories replaced because the leader named their member.
    replaced: u64,
    /// How long the cluster took to commit once the other faults had ended.
    settled_ms: u64,
    /// Where each member ended: what two builds of one seed are compared by.
    end: String,
}

/// Each member's state, term, positions, vote floor, counts and a hash of its log, and
/// the time of the cluster's clock.
fn where_each_ends(cluster: &Cluster, ids: &[i32]) -> String {
    let mut text = format!("at {} ms", cluster.time_ms());
    for &id in ids {
        let member = cluster.member(id).expect("a member");
        let mut hash = DefaultHasher::new();
        cluster.log(id).hash(&mut hash);
        text.push_str(&format!(
            "; member {id}: {:?} {:?}, term {}, append {}, commit {}, vote floor {}, gave \
             up {}, {:?}, log {:016x}",
            member.role(),
            member.election_state(),
            member.leadership_term_id(),
            member.append_position(),
            member.commit_position(),
            member.vote_floor(),
            member.leader_recordings_stopped(),
            member.counts(),
            hash.finish()
        ));
    }
    text
}

/// Runs `seed` for `length_ms` and then until the cluster commits, and returns what it
/// saw.
fn search(seed: u64, length_ms: u64, wide: bool) -> Seen {
    let voters = if wide && seed % 2 == 1 { 5 } else { 3 };
    let ids = &IDS[..voters];
    let count = i32::try_from(voters).expect("a few voters");
    let mut safety = Safety::new(ids);
    let mut cluster = Cluster::with_election(ids, seed).expect("the members");
    let mut draw = Draw(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let delay = draw.pick(&[0, 0, 20, 200]);
    let loss = draw.pick(&[0, 0, 200, 30]);
    cluster.set_delivery(loss, delay);
    let mut seen = Seen::default();
    let mut full: Option<(i32, u64)> = None;
    let mut fill_at: Option<(i32, u64)> = None;
    let mut halted: Option<(i32, u64)> = None;
    let mut stalled: Option<(i32, u64)> = None;
    let mut parted: Option<(i32, i32, u64)> = None;
    let mut gave_up = [0_u64; 5];
    let mut waited = [0_u64; 5];
    let mut replaced: Option<i32> = None;
    let mut entry: u32 = 0;
    for ms in 0..length_ms {
        if draw.below(10) == 0 && cluster.offer(&entry.to_le_bytes()).is_ok() {
            entry += 1;
        }
        if let Some((member, until)) = full
            && ms >= until
        {
            cluster.free(member);
            cluster.refuse_recordings(member, false);
            full = None;
        }
        if let Some((member, at)) = fill_at
            && ms >= at
        {
            cluster.fill(member);
            if wide && draw.below(2) == 0 {
                cluster.refuse_recordings(member, true);
            }
            full = Some((member, ms + 1 + draw.below(60_000)));
            fill_at = None;
            seen.filled += 1;
        }
        if let Some((member, until)) = halted
            && ms >= until
        {
            cluster.resume(member);
            halted = None;
        }
        if let Some((member, until)) = stalled
            && ms >= until
        {
            cluster.unstall(member);
            stalled = None;
        }
        if let Some((a, b, until)) = parted
            && ms >= until
        {
            cluster.heal_between(a, b);
            parted = None;
        }
        let is_halted = |id: i32| halted.is_some_and(|(member, _)| member == id);
        let is_stalled = |id: i32| stalled.is_some_and(|(member, _)| member == id);
        match draw.below(20_000) {
            0..=7 if full.is_none() && fill_at.is_none() => {
                if let Some(leader) = cluster.leader() {
                    // On half the draws its sender stands still first, so that what it
                    // appends until its disk is full is in its own log alone.
                    let held = draw.below(2) * draw.below(100);
                    if held > 0 {
                        cluster.hold_sender(leader, cluster.append_position(leader));
                    }
                    fill_at = Some((leader, ms + held));
                }
            }
            8..=9 if halted.is_none() => {
                let member = draw.pick(ids);
                if !is_stalled(member) {
                    cluster.halt(member);
                    halted = Some((member, ms + 300 + draw.below(15_000)));
                }
            }
            10..=11 if parted.is_none() => {
                let a = draw.pick(ids);
                let b = draw.pick(&[(a + 1) % count, (a + 2) % count]);
                cluster.cut_between(a, b);
                parted = Some((a, b, ms + 200 + draw.below(15_000)));
            }
            12 => {
                let member = draw.pick(ids);
                if !is_halted(member) && !is_stalled(member) {
                    safety.restart(&mut cluster, member);
                    if let Some(index) = ids.iter().position(|&id| id == member) {
                        gave_up[index] = 0;
                    }
                }
            }
            13..=16 if stalled.is_none() => {
                let member = cluster.leader().unwrap_or_else(|| draw.pick(ids));
                if !is_halted(member) {
                    cluster.stall(member);
                    stalled = Some((member, ms + 1 + draw.below(5_000)));
                }
            }
            // One at a time: the last has its log again before another loses its own.
            17..=19 if wide => {
                let member = draw.pick(ids);
                let whole = replaced.is_none_or(|last| {
                    let last = cluster.member(last).expect("a member");
                    last.election_state() == ElectionState::Closed && last.vote_floor() < 0
                });
                if whole && !is_halted(member) && !is_stalled(member) {
                    safety.wipe(&mut cluster, member);
                    replaced = Some(member);
                    if let Some(index) = ids.iter().position(|&id| id == member) {
                        gave_up[index] = 0;
                    }
                }
            }
            _ => {}
        }
        let mut before = [None; 5];
        for (before, &id) in before.iter_mut().zip(ids) {
            *before = cluster.commit_position(id);
        }
        safety.run(&mut cluster, 1);
        for (index, &id) in ids.iter().enumerate() {
            let member = cluster.member(id).expect("a member");
            let count = member.leader_recordings_stopped();
            if count > gave_up[index] {
                assert_eq!(
                    cluster.commit_position(id),
                    before[index],
                    "seed {seed}, {ms} ms: member {id} raised its commit position in the \
                     cycle that found its recording stopped"
                );
                seen.gave_up += 1;
                seen.again += u64::from(gave_up[index] > 0);
            }
            gave_up[index] = count;
            waited[index] = if member.leader_waits_for_voters() {
                waited[index] + 1
            } else {
                0
            };
            seen.longest_wait_ms = seen.longest_wait_ms.max(waited[index]);
            assert!(
                member.role() != Role::Leader
                    || cluster.commit_position(id) <= cluster.append_position(id),
                "seed {seed}, {ms} ms: leader {id} committed past its own log"
            );
        }
    }
    // Every other fault ends. A disk still full stays full.
    for &id in ids {
        cluster.resume(id);
        cluster.unstall(id);
        cluster.heal(id);
        cluster.hold_sender(id, None);
    }
    if let Some((a, b, _)) = parted {
        cluster.heal_between(a, b);
    }
    let mut offered = None;
    let mut named: Option<(i32, u64)> = None;
    for ms in 0..SETTLE_MS {
        // An operator does what `cavalry doctor` says, and nothing else.
        let waits_on = ids
            .iter()
            .find_map(|&id| cluster.member(id)?.leader_waits_on_member());
        named = match (waits_on, named) {
            (Some(member), Some((last, since))) if member == last => Some((last, since)),
            (Some(member), _) => Some((member, ms)),
            (None, _) => None,
        };
        if let Some((member, since)) = named
            && ms - since >= OPERATOR_MS
        {
            safety.wipe(&mut cluster, member);
            seen.replaced += 1;
            named = None;
        }
        if let Some(leader) = cluster.leader() {
            // An entry a leader lost with its leadership is offered again to the next.
            if offered.is_none_or(|(of, _)| of != leader) {
                offered = cluster.offer(b"settled").ok().map(|end| (leader, end));
            }
            if let Some((of, end)) = offered
                && of == leader
                && cluster.commit_position(leader) >= Some(end)
            {
                seen.settled_ms = ms;
                seen.entries = entry;
                seen.end = where_each_ends(&cluster, ids);
                return seen;
            }
        }
        safety.run(&mut cluster, 1);
    }
    let members: Vec<_> = ids
        .iter()
        .map(|&id| {
            let member = cluster.member(id).expect("a member");
            (
                id,
                member.role(),
                member.election_state(),
                cluster.append_position(id),
                member.vote_floor(),
                member.leader_recordings_stopped(),
            )
        })
        .collect();
    panic!(
        "seed {seed}: no commit within {SETTLE_MS} ms of the other faults' end, disk full \
         on {full:?}: {members:?}"
    );
}

/// The seeds of this run lose nothing that was committed and end with a cluster that
/// commits; and leaders give up on the way, one of them a second time.
#[test]
fn a_cluster_whose_leaders_run_out_of_room_loses_nothing_and_commits_again() {
    run(&SEEDS, false);
}

/// The same with the wide form's draws ([`WIDE_SEEDS`]).
#[test]
fn five_voters_and_replaced_log_directories_lose_nothing_and_commit_again() {
    run(&WIDE_SEEDS, true);
}

fn run(default_seeds: &[u64], wide: bool) {
    let length_ms = setting("NO_ROOM_SEARCH_MS", 120_000);
    let seeds: Vec<u64> = match std::env::var("NO_ROOM_SEARCH_FROM") {
        Ok(_) => {
            let from = setting("NO_ROOM_SEARCH_FROM", 1);
            (from..from + setting("NO_ROOM_SEARCH_COUNT", 1)).collect()
        }
        Err(_) => default_seeds.to_vec(),
    };
    let (mut gave_up, mut again, mut slowest, mut waited, mut replaced) = (0, 0, 0, 0, 0);
    let mut stuck = Vec::new();
    for &seed in &seeds {
        // A wide search goes on past a seed that fails, and names them all.
        match std::panic::catch_unwind(|| search(seed, length_ms, wide)) {
            Ok(seen) => {
                println!(
                    "seed {seed}: {} entries, {} disks filled, {} leaders gave up, {} of \
                     them again, the longest wait for voters {} ms, {} directories \
                     replaced as told, committed {} ms after the faults; ended {}",
                    seen.entries,
                    seen.filled,
                    seen.gave_up,
                    seen.again,
                    seen.longest_wait_ms,
                    seen.replaced,
                    seen.settled_ms,
                    seen.end
                );
                gave_up += seen.gave_up;
                again += seen.again;
                slowest = slowest.max(seen.settled_ms);
                waited = waited.max(seen.longest_wait_ms);
                replaced += seen.replaced;
            }
            Err(_) => stuck.push(seed),
        }
    }
    println!(
        "{gave_up} gave up, {again} again, the longest wait {waited} ms, {replaced} \
         directories replaced as told, the slowest settled in {slowest} ms"
    );
    assert!(stuck.is_empty(), "seeds {stuck:?} failed");
    assert!(gave_up > 0, "seeds {seeds:?} had no leader give up");
    assert!(again > 0, "seeds {seeds:?} had none give up twice");
}
