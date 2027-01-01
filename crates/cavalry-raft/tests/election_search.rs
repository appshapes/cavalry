//! A search for a cluster that loses a committed entry, or that stays without a leader
//! that commits (`spec/cluster.md`, "Roles and the election"; ADRs 0213 and 0214;
//! CLAUDE.md, invariants 1 and 3). Three members in memory at the even seeds and five at
//! the odd ones, under a delivery seed of loss and delay. At moments the seed draws, a
//! leader's sender stands still, and members are halted, parted from each other, stalled
//! while their drivers run, started again on the log directory they kept, and started
//! again with that directory lost or with the last recordings of their log deleted.
//!
//! The check of every step is `elected_cluster`'s. It takes a leader's commit position for
//! committed in every state the member leads in, its election closed or not, so a position
//! told in an election that then fails counts (ADR 0214). And at every step each leader holds
//! whatever a service beside any member has applied, in any state. A leader's append is refused
//! while no other member has joined its log, as a real publication refuses it. And once the
//! faults have ended, every member follows one leader, commits an entry and holds no floor
//! within [`SETTLE_MS`].
//!
//! With five voters the seed then draws [`EPISODES`] episodes around a leader that a later
//! term deposes and that has not noticed yet ([`behind_a_deposed_leader`]): the draws above
//! would hardly ever bring a member that loses its recordings to such a leader in time.
//!
//! One member at a time loses its directory or recordings: the last one has closed an
//! election and cleared its vote floor before the next is drawn, since what two members
//! lose together can be all there was.
//!
//! Each run of `just test` searches [`SEEDS`], which have three voters: **it runs no episode**,
//! and only a range that somebody names does. The range to run is seeds 1 to 100, one process
//! for each seed, since a run ends at its first red one; the odd seeds have five voters. A
//! wider search names its own:
//! `ELECTION_SEARCH_FROM`, `ELECTION_SEARCH_COUNT` and `ELECTION_SEARCH_MS`. It does not
//! fail where its seeds drew no fault of a kind: read the counts it prints for that.

mod elected_cluster;

use cavalry_raft::memory::Cluster;
use cavalry_raft::{ElectionState, Role};
use elected_cluster::{Safety, settled};

/// The members.
const IDS: [i32; 5] = [0, 1, 2, 3, 4];

/// The seeds `just test` runs, of three voters each, since a seed of five takes many times as
/// long. Each stands still without ADR 0214's change, and the last loses a committed entry
/// without ADR 0213's floor. What takes five voters, `deleted_recordings.rs` holds.
const SEEDS: [u64; 3] = [9172, 9176, 9188];

/// How long the cluster may take to commit once the faults have ended: the startup canvass
/// of a member started again last, 60 s, and the elections after it.
const SETTLE_MS: u64 = 240_000;

/// How many episodes around a deposed leader a seed with five voters draws.
const EPISODES: u32 = 6;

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

/// What one seed's run drew and saw.
#[derive(Default)]
struct Seen {
    /// The seed, for the line a red one prints.
    seed: Option<u64>,
    entries: u32,
    directories_lost: u64,
    recordings_deleted: u64,
    /// Steps at which a leader's commit position rose before its election had closed, in the
    /// first part of a seed: the episodes are not counted.
    told_in_an_election: u64,
    /// Episodes after such a start in which a quorum then ran and none of it held all that a
    /// service had applied, when it began to run and when its time was over: the ones in which
    /// a loss was possible.
    loss_possible: u64,
    /// The most steps one leader of one term stayed in leader ready.
    longest_ready: u64,
    /// Starts after a deletion whose record had lost a term the member followed and had
    /// stored no vote of.
    terms_lost: u64,
    /// Members that had lost recordings and cleared the floor they held for it.
    floors_cleared: u64,
    /// The members seen to hold a floor right after a deletion, whose floor has not been
    /// seen gone yet.
    holding: Vec<i32>,

    /// Episodes in which a member started with a term lost that it stored no vote of, while
    /// the only leader that reached it was one that the term had deposed.
    met_deposed: u64,
    settled_ms: u64,
}

impl std::fmt::Display for Seen {
    fn fmt(&self, to: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            to,
            "{} entries, {} directories lost, {} recordings deleted, {} steps told in an \
             election, {} met a deposed leader, {} loss possible, {} terms lost, {} floors \
             cleared, {} ms in leader ready at most, committed {} ms after the faults at most",
            self.entries,
            self.directories_lost,
            self.recordings_deleted,
            self.told_in_an_election,
            self.met_deposed,
            self.loss_possible,
            self.terms_lost,
            self.floors_cleared,
            self.longest_ready,
            self.settled_ms
        )
    }
}

/// A red seed prints what it had drawn until then.
impl Drop for Seen {
    fn drop(&mut self) {
        if let Some(seed) = self.seed
            && std::thread::panicking()
        {
            println!("seed {seed}, red: {self}");
        }
    }
}

impl Seen {
    /// Counts the floors that were held and are gone.
    fn see_floors_gone(&mut self, cluster: &Cluster) {
        let before = self.holding.len();
        self.holding
            .retain(|&id| cluster.member(id).expect("a member").vote_floor() >= 0);
        self.floors_cleared += u64::try_from(before - self.holding.len()).expect("a few");
    }
}

/// Runs `seed` for `length_ms` and then until the cluster commits.
fn search(seed: u64, length_ms: u64) -> Seen {
    let voters = if seed % 2 == 1 { 5 } else { 3 };
    let ids = &IDS[..voters];
    let count = i32::try_from(voters).expect("a few voters");
    let mut safety = Safety::with_services(ids);
    let mut cluster = Cluster::with_election(ids, seed).expect("the members");
    let mut draw = Draw(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let delay = draw.pick(&[0, 0, 20, 200]);
    let loss = draw.pick(&[0, 0, 200, 30]);
    cluster.set_delivery(loss, delay);
    let mut seen = Seen::default();
    seen.seed = Some(seed);
    let mut held: Option<(i32, u64)> = None;
    let mut halted: Option<(i32, u64)> = None;
    let mut stalled: Option<(i32, u64)> = None;
    let mut parted: Option<(i32, i32, u64)> = None;
    let mut lost: Option<i32> = None;
    let mut entry: u32 = 0;
    let mut told: Option<(i32, i64, i64)> = None;
    for ms in 0..length_ms {
        if draw.below(10) == 0 && cluster.offer(&entry.to_le_bytes()).is_ok() {
            entry += 1;
        }
        if let Some((member, until)) = held
            && ms >= until
        {
            cluster.hold_sender(member, None);
            held = None;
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
            // What the leader appends meanwhile is in its own log alone.
            0..=7 if held.is_none() => {
                if let Some(leader) = cluster.leader() {
                    cluster.hold_sender(leader, cluster.append_position(leader));
                    held = Some((leader, ms + 1 + draw.below(100)));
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
                    // What follows is in a recording of its own.
                    cluster.end_recording(member);
                    safety.restart(&mut cluster, member);
                }
            }
            13..=16 if stalled.is_none() => {
                let member = cluster.leader().unwrap_or_else(|| draw.pick(ids));
                if !is_halted(member) {
                    cluster.stall(member);
                    stalled = Some((member, ms + 1 + draw.below(5_000)));
                }
            }
            kind @ 17..=22 => {
                let member = draw.pick(ids);
                let whole = lost.is_none_or(|last| {
                    let last = cluster.member(last).expect("a member");
                    last.election_state() == ElectionState::Closed && last.vote_floor() < 0
                });
                if whole && !is_halted(member) && !is_stalled(member) {
                    if kind < 20 {
                        safety.wipe(&mut cluster, member);
                        seen.directories_lost += 1;
                    } else {
                        // All of them half the time, else the ones that begin above a
                        // position drawn from its log.
                        let end = cluster.append_position(member).unwrap_or(0);
                        let bound = u64::try_from(end).expect("a position") + 1;
                        let from = draw.below(2) * draw.below(bound);
                        let from = i64::try_from(from).expect("a position");
                        delete(&mut cluster, &mut safety, member, from, &mut seen);
                    }
                    lost = Some(member);
                }
            }
            _ => {}
        }
        safety.run(&mut cluster, 1);
        let now = cluster.leader().map(|leader| {
            let member = cluster.member(leader).expect("a member");
            (
                leader,
                member.leadership_term_id(),
                member.commit_position(),
            )
        });
        if let (Some((leader, term, commit)), Some((of, in_term, before))) = (now, told) {
            seen.told_in_an_election += u64::from(
                leader == of
                    && term == in_term
                    && commit > before
                    && cluster.election_state(leader) != Some(ElectionState::Closed),
            );
        }
        told = now;
    }
    for &id in ids {
        cluster.resume(id);
        cluster.unstall(id);
        cluster.hold_sender(id, None);
    }
    if let Some((a, b, _)) = parted {
        cluster.heal_between(a, b);
    }
    seen.entries = entry;
    seen.longest_ready = safety.longest_ready();
    seen.settled_ms = settle(seed, ids, &mut cluster, &mut safety);
    seen.see_floors_gone(&cluster);
    if voters == 5 {
        for _ in 0..EPISODES {
            behind_a_deposed_leader(ids, &mut cluster, &mut safety, &mut draw, &mut seen);
            let settled_ms = settle(seed, ids, &mut cluster, &mut safety);
            seen.settled_ms = seen.settled_ms.max(settled_ms);
            seen.see_floors_gone(&cluster);
        }
    }
    seen.longest_ready = safety.longest_ready();
    seen
}

/// Deletes `member`'s recordings that begin at or above `from` and starts it again; whether
/// it lost any.
fn delete(
    cluster: &mut Cluster,
    safety: &mut Safety,
    member: i32,
    from: i64,
    seen: &mut Seen,
) -> bool {
    let end = cluster.append_position(member);
    let last = |cluster: &Cluster| {
        let (terms, _) = cluster.record_of_terms(member).expect("a member");
        terms.last().map_or(-1, |&(term, _)| term)
    };
    let (_, candidate) = cluster.record_of_terms(member).expect("a member");
    let held = last(cluster);
    safety.delete_recordings(cluster, member, from);
    let shorter = cluster.append_position(member) < end;
    seen.recordings_deleted += u64::from(shorter);
    seen.terms_lost += u64::from(held > candidate && last(cluster) < held);
    // The member reads its floor in its first duty cycle.
    safety.run(cluster, 2);
    if shorter && cluster.member(member).expect("a member").vote_floor() >= 0 {
        seen.holding.push(member);
    }
    shorter
}

/// Whether every member may lose something now: none holds a floor, and all follow one
/// leader.
fn all_whole(ids: &[i32], cluster: &Cluster) -> bool {
    settled(cluster, ids)
        && ids
            .iter()
            .all(|&id| cluster.member(id).expect("a member").vote_floor() < 0)
}

/// One episode. A leader stops being heard and hears the others still, so that it leads on
/// while a later term is won without it, by itself for at most the leader heartbeat timeout
/// from there. In that time the seed draws who is away, who comes back, who stops, who
/// loses which recordings, and which member then meets the deposed leader and nobody else.
/// Last, those two and a drawn few of the others run without the rest, and then all.
fn behind_a_deposed_leader(
    ids: &[i32],
    cluster: &mut Cluster,
    safety: &mut Safety,
    draw: &mut Draw,
    seen: &mut Seen,
) {
    for _ in 0..60_000 {
        if all_whole(ids, cluster) {
            break;
        }
        safety.run(cluster, 1);
    }
    let Some(deposed) = cluster.leader().filter(|_| all_whole(ids, cluster)) else {
        return;
    };
    let others: Vec<i32> = ids.iter().copied().filter(|&id| id != deposed).collect();
    let term_of = |cluster: &Cluster, id: i32| {
        let member = cluster.member(id).expect("a member");
        (member.role() == Role::Leader).then(|| member.leadership_term_id())
    };
    let run = |cluster: &mut Cluster, safety: &mut Safety, draw: &mut Draw, ms: u64| {
        for _ in 0..ms {
            if draw.below(20) == 0 {
                let _ = cluster.offer(b"in an episode");
            }
            safety.run(cluster, 1);
        }
    };
    // Entries in a few recordings of each.
    for _ in 0..3 {
        run(cluster, safety, draw, 200);
        cluster.end_recording(draw.pick(&others));
    }
    let mut away = vec![draw.pick(&others)];
    cluster.halt(away[0]);
    for &id in &others {
        cluster.cut_one_way(deposed, id);
    }
    for _ in 0..30_000 {
        if others
            .iter()
            .any(|&id| cluster.election_state(id) == Some(ElectionState::Nominate))
        {
            break;
        }
        safety.run(cluster, 1);
    }
    for &id in &others {
        cluster.cut_between(deposed, id);
    }
    let mut short: Option<i32> = None;
    let mut meets: Option<i32> = None;
    let met_before = seen.met_deposed;
    while let Some(old_term) = term_of(cluster, deposed) {
        let wait = 1 + draw.below(600);
        run(cluster, safety, draw, wait);
        let next = others
            .iter()
            .copied()
            .find(|&id| term_of(cluster, id).is_some_and(|term| term > old_term));
        let Some(next) = next else {
            continue;
        };
        if term_of(cluster, deposed).is_none() {
            break;
        }
        match draw.below(4) {
            0 => {
                if !away.is_empty() {
                    let id = draw.pick(&away);
                    away.retain(|&other| other != id);
                    safety.restart(cluster, id);
                }
            }
            1 if away.len() < 2 => {
                // Not the member without a vote of the newest term, once it is back.
                let id = draw.pick(&others);
                let (terms, candidate) = cluster.record_of_terms(id).expect("a member");
                let voted = terms.last().is_none_or(|&(term, _)| term <= candidate);
                if id != next && voted && !away.contains(&id) {
                    cluster.halt(id);
                    away.push(id);
                }
            }
            2 if short.is_none() => {
                // One that follows the newest term and stored no vote of it, if any does.
                let without_a_vote = others.iter().copied().find(|&id| {
                    let (terms, candidate) = cluster.record_of_terms(id).expect("a member");
                    !away.contains(&id)
                        && terms.last().is_some_and(|&(term, _)| {
                            term > candidate && Some(term) == term_of(cluster, next)
                        })
                });
                // While there is none, a deletion is mostly left for a later draw: it would take
                // the one deletion of the episode from the member that can show the fault.
                if without_a_vote.is_none() && draw.below(16) != 0 {
                    continue;
                }
                // And while nobody is away, mostly too: every other voter then holds what the
                // newest term committed.
                if away.is_empty() && draw.below(4) != 0 {
                    continue;
                }
                let id = without_a_vote.unwrap_or_else(|| draw.pick(&others));
                if id != next && !away.contains(&id) {
                    let end = cluster.append_position(id).unwrap_or(0);
                    let bound = u64::try_from(end).expect("a position") + 1;
                    let from = i64::try_from(draw.below(bound)).expect("a position");
                    // Mostly it is alone with the deposed leader before it starts, so that no
                    // later term reaches it first. Else it may follow the newest term again.
                    let alone = draw.below(4) != 0;
                    if alone {
                        for &other in others.iter().filter(|&&other| other != id) {
                            cluster.halt(other);
                        }
                        cluster.heal_between(deposed, id);
                    }
                    let lost_before = seen.terms_lost;
                    if delete(cluster, safety, id, from, seen) {
                        short = Some(id);
                    }
                    if alone {
                        meets = Some(id);
                        seen.met_deposed += u64::from(seen.terms_lost > lost_before);
                        break;
                    }
                }
            }
            3 => {
                if let Some(id) = short {
                    for &other in others.iter().filter(|&&other| other != id) {
                        cluster.halt(other);
                    }
                    cluster.heal_between(deposed, id);
                    meets = Some(id);
                    break;
                }
            }
            _ => {}
        }
    }
    if let Some(id) = meets {
        let wait = 500 + draw.below(8_000);
        run(cluster, safety, draw, wait);
        // One of the others, or two: mostly first the one furthest behind the longest log, by
        // its term or by its length, if any is: with it no member that runs may hold what the
        // newest term committed.
        let log_of = |cluster: &Cluster, id: i32| {
            let (terms, _) = cluster.record_of_terms(id).expect("a member");
            let term = terms.last().map_or(-1, |&(term, _)| term);
            (term, cluster.append_position(id).unwrap_or(0))
        };
        let longest = others.iter().map(|&other| log_of(cluster, other)).max();
        let lacks = others
            .iter()
            .copied()
            .filter(|&other| other != id && Some(log_of(cluster, other)) < longest)
            .min_by_key(|&other| log_of(cluster, other));
        // And with that one, mostly, nobody else.
        let mut backs = vec![draw.pick(&others), draw.pick(&others)];
        if let Some(other) = lacks
            && draw.below(4) != 0
        {
            backs[0] = other;
            if draw.below(4) != 0 {
                backs.truncate(1);
            }
        }
        for &back in &backs {
            cluster.heal_between(deposed, back);
            // Mostly started again: what the lost leader had sent reaches a member that only
            // goes on, and it then holds what it lacked.
            if back != id {
                if draw.below(4) == 0 {
                    cluster.resume(back);
                } else {
                    safety.restart(cluster, back);
                }
            }
        }
        backs.extend([deposed, id]);
        backs.sort_unstable();
        backs.dedup();
        let nobody_holds_all = |cluster: &Cluster, safety: &Safety| {
            backs
                .iter()
                .all(|&running| !safety.holds_all_applied(cluster, running))
        };
        let possible =
            seen.met_deposed > met_before && backs.len() >= 3 && nobody_holds_all(cluster, safety);
        // Past the startup canvass timeout, 60 s: until then a member started again stands only
        // once it has heard every voter.
        run(cluster, safety, draw, 80_000);
        // Asked again: what was under way to one of them can have reached it meanwhile.
        seen.loss_possible += u64::from(possible && nobody_holds_all(cluster, safety));
    }
    for &id in &others {
        cluster.heal_between(deposed, id);
        cluster.resume(id);
    }
}

/// Steps until every member follows one leader, holds an entry offered from here as
/// committed and holds no floor, and returns how long it took.
fn settle(seed: u64, ids: &[i32], cluster: &mut Cluster, safety: &mut Safety) -> u64 {
    let mut offered = None;
    for ms in 0..SETTLE_MS {
        if let Some(leader) = cluster.leader() {
            // An entry a leader lost with its leadership is offered again to the next.
            if offered.is_none_or(|(of, _)| of != leader) {
                offered = cluster.offer(b"settled").ok().map(|end| (leader, end));
            }
            if let Some((of, end)) = offered
                && of == leader
                && all_whole(ids, cluster)
                && ids
                    .iter()
                    .all(|&id| cluster.commit_position(id) >= Some(end))
            {
                return ms;
            }
        }
        safety.run(cluster, 1);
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
                cluster.commit_position(id),
                member.vote_floor(),
            )
        })
        .collect();
    panic!(
        "seed {seed}: no commit by all within {SETTLE_MS} ms of the faults' end; \
         id, role, state, append, commit, floor: {members:?}"
    );
}

/// The seeds of this run lose nothing that was committed and commit again, and they make
/// the faults on the way: a search that made none would show nothing.
#[test]
fn a_cluster_keeps_what_it_committed_and_commits_again() {
    let length_ms = setting("ELECTION_SEARCH_MS", 120_000);
    let named = std::env::var_os("ELECTION_SEARCH_FROM").is_some();
    let seeds: Vec<u64> = if named {
        let from = setting("ELECTION_SEARCH_FROM", 1);
        (from..from + setting("ELECTION_SEARCH_COUNT", 1)).collect()
    } else {
        SEEDS.to_vec()
    };
    let mut all = Seen::default();
    for &seed in &seeds {
        let seen = search(seed, length_ms);
        println!("seed {seed}: {seen}");
        all.entries += seen.entries;
        all.directories_lost += seen.directories_lost;
        all.recordings_deleted += seen.recordings_deleted;
        all.told_in_an_election += seen.told_in_an_election;
        all.met_deposed += seen.met_deposed;
        all.loss_possible += seen.loss_possible;
        all.terms_lost += seen.terms_lost;
        all.floors_cleared += seen.floors_cleared;
        all.longest_ready = all.longest_ready.max(seen.longest_ready);
        all.settled_ms = all.settled_ms.max(seen.settled_ms);
    }
    println!("{} seeds: {all}", seeds.len());
    // A range that somebody names is judged by these counts where it is run. The meetings
    // with a deposed leader are left out: `deleted_recordings.rs` has that path as a test of
    // its own, and a few seeds may draw none.
    assert!(
        named
            || (all.directories_lost > 0
                && all.recordings_deleted > 0
                && all.told_in_an_election > 0
                && all.terms_lost > 0
                && all.floors_cleared > 0),
        "the seeds {seeds:?} did not make every fault"
    );
}
