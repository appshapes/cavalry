//! A search for an entry that a member calls committed and that no quorum of logs ever
//! held, in a cluster whose quorum loses its logs (`spec/cluster.md`, "The commit
//! position"; ADR 0225; work items 896 and 899; CLAUDE.md, invariant 1).
//!
//! The other searches never take the logs of a quorum, since committed entries are then
//! gone by design and their check would fail. Here that is what each round does. Three or
//! five voters run in memory under a delivery seed of loss and delay. Voters that are no
//! quorum are cut off, fall behind, and catch up slowly, and some of them are told a
//! commit position far past the end of their own logs. Then a quorum, all the others,
//! loses its logs in one of three ways:
//! - every one at one moment, as hosts that lose their log directories;
//! - one after another, up to 20 s apart;
//! - as an operator does it by `docs/how-to/run-a-cluster.md`, "When a recording of a
//!   member's log was deleted": one voter is stopped for good, the others have lost
//!   recordings and withhold their votes, and where nobody leads each is started on a
//!   new log directory, one after another.
//!
//! Members are halted, cut from each other and started again on the directories they have
//! meanwhile, and for up to 35 s after the last loss. In one settling of three a member is
//! started again too, and one that stays out of a cluster that has a leader is started
//! again as `docs/how-to/run-a-cluster.md` has it.
//!
//! The check, after every step: what a member calls committed, up to the end of its own
//! log, is what a service beside it is handed. Each entry of it is counted on a quorum:
//! each member counted for an entry holds it, or held those same bytes when it lost its
//! log, at most 13 s ago. A leader counts a report and not a log, so a member that lost
//! its log after its report still counts, and its withheld vote is what keeps the entry
//! (`spec/cluster.md`, "The commit position"; ADR 0227). The 13 s are the leader
//! heartbeat timeout of 10 s, for which a report counts, 2 s that a message is late here
//! at the most, and 1 s over. A member whose log was truncated is not counted so. What
//! that leaves unseen is a leader that counts a lost member within the 13 s without
//! having read such a report.
//!
//! And from one loss to the next, no two members call different entries committed at one
//! position, and no entry that one called committed is gone from the log of another that
//! calls a later one committed.
//!
//! And a term has one leader, and a member gives one vote in it, for as long as any member
//! stores that term or a later one. Once every member that stored it has lost its log, the
//! term can be led again (ADR 0227), and the check forgets it.
//!
//! A round in which not every member has caught up after 3 minutes with no fault, the
//! last two with no message lost or late either, ends the seed and is counted: how long
//! an election takes is not this search's question.
//!
//! It does not reach a log truncated at its end that the next start does not miss, a module
//! that stands still while its driver runs on, a pause of a sync, or a standby.
//!
//! `just test` runs [`SEEDS`]. A wider search names its own, `QUORUM_LOSS_SEARCH_FROM` and
//! `QUORUM_LOSS_SEARCH_COUNT`.

mod elected_cluster;

use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};

use cavalry_proto::cluster::quorum;
use cavalry_raft::ElectionState;
use cavalry_raft::memory::Cluster;
use elected_cluster::Safety;

/// The seeds `just test` runs. With ADR 0225's rule taken out each of them finds an entry
/// called committed that no quorum can be counted for, and 18 of seeds 1 to 100 do. With
/// the rule kept for a member that begins to lead and taken out for one that takes a
/// leader, each of them does too, and 9 of seeds 1 to 100.
const SEEDS: [u64; 4] = [5, 14, 39, 51];

/// The rounds of one seed: in each a quorum loses its logs.
const ROUNDS: u32 = 3;

/// How long after a member lost its log a report it made before can count: the leader
/// counts a report for 10 s, and a message is up to 2 s late here, with 1 s over.
const REPORT_COUNTS_MS: i64 = 13_000;

/// A xorshift generator: the search is the seed's alone.
struct Draw(u64);

impl Draw {
    fn below(&mut self, bound: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % bound
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        let len = u64::try_from(items.len()).expect("a short list");
        items[usize::try_from(self.below(len)).expect("an index of the list")]
    }
}

/// One entry of a log: the position after it, and a hash of the log up to there, so that
/// two logs with one hash hold the same bytes up to it.
type Entry = (i64, u64);

/// What the check knows of one member's log.
#[derive(Default)]
struct Log {
    run: i64,
    entries: Vec<Entry>,
    /// Where the last entry begins.
    last_begins: i64,
    /// How many of the entries are synced and counted in [`Called::holders`].
    counted: usize,
    /// The hash at the last entry this member was seen to call committed.
    called: u64,
    /// The next time the log is found shorter or of another run, it was lost.
    lost: bool,
    /// What the member held when it lost its log, by the entries' hashes, with until when
    /// a report of it can count.
    reported: VecDeque<(i64, HashSet<u64>)>,
}

/// The check of what members call committed.
struct Called {
    quorum: usize,
    logs: Vec<Log>,
    /// Which members hold the log up to an entry, by its hash, or can have reported it
    /// before they lost it: a bit each.
    holders: HashMap<u64, u32>,
    /// The hashes that were counted on a quorum.
    on_a_quorum: HashSet<u64>,
    /// What was called committed since the last loss, in order.
    chain: Vec<Entry>,
    /// How many times a member was seen to call a further entry committed.
    calls: u64,
}

impl Called {
    fn new(voters: usize) -> Self {
        Self {
            quorum: quorum(voters),
            logs: (0..voters).map(|_| Log::default()).collect(),
            holders: HashMap::new(),
            on_a_quorum: HashSet::new(),
            chain: Vec::new(),
            calls: 0,
        }
    }

    /// The member `index` loses its log, or the end of it, before the next check. What was
    /// committed can be gone from here on.
    fn lost(&mut self, index: usize) {
        self.logs[index].lost = true;
        self.chain.clear();
    }

    /// Reads what changed of the member's log since the last step.
    fn read(&mut self, cluster: &Cluster, id: i32, index: usize) {
        let log = &mut self.logs[index];
        let run = cluster.run(id).expect("a member");
        let end = cluster.log_end(id);
        let known = log.entries.last().map_or(0, |last| last.0);
        if run != log.run || end != known {
            let hash = |before: u64, begins: i64, bytes: &[u8]| {
                let mut hasher = DefaultHasher::new();
                (before, begins, bytes).hash(&mut hasher);
                hasher.finish()
            };
            // The last entry is read again, and shows whether the log only grew.
            let mut read = cluster.entries(id, log.last_begins, i64::MAX).into_iter();
            let grew = end >= known
                && run == log.run
                && log.entries.last().is_none_or(|&(after, last)| {
                    let before = log.entries.iter().rev().nth(1).map_or(0, |entry| entry.1);
                    read.next().is_some_and(|(begins, ends, bytes)| {
                        ends == after && hash(before, begins, &bytes) == last
                    })
                });
            if !grew {
                let held: HashSet<u64> = log
                    .entries
                    .drain(..)
                    .take(log.counted)
                    .map(|(_, held)| held)
                    .collect();
                if log.lost {
                    log.reported
                        .push_back((cluster.time_ms() + REPORT_COUNTS_MS, held));
                } else {
                    for hash in held {
                        let still = log
                            .reported
                            .iter()
                            .any(|(_, before)| before.contains(&hash));
                        if !still && let Some(holders) = self.holders.get_mut(&hash) {
                            *holders &= !(1 << index);
                        }
                    }
                }
                log.counted = 0;
                log.last_begins = 0;
                read = cluster.entries(id, 0, i64::MAX).into_iter();
            }
            log.run = run;
            log.lost = false;
            for (begins, ends, bytes) in read {
                let before = log.entries.last().map_or(0, |entry| entry.1);
                log.entries.push((ends, hash(before, begins, &bytes)));
                log.last_begins = begins;
            }
        }
        let synced = cluster.append_position(id).expect("a member");
        while let Some(&(ends, held)) = log.entries.get(log.counted)
            && ends <= synced
        {
            let holders = self.holders.entry(held).or_insert(0);
            *holders |= 1 << index;
            if usize::try_from(holders.count_ones()).expect("few members") >= self.quorum {
                self.on_a_quorum.insert(held);
            }
            log.counted += 1;
        }
        // A report made before a loss counts no more.
        while let Some((until, _)) = log.reported.front()
            && *until <= cluster.time_ms()
            && let Some((_, before)) = log.reported.pop_front()
        {
            let now: HashSet<u64> = log.entries[..log.counted].iter().map(|it| it.1).collect();
            for hash in before {
                let still = now.contains(&hash)
                    || log.reported.iter().any(|(_, other)| other.contains(&hash));
                if !still && let Some(holders) = self.holders.get_mut(&hash) {
                    *holders &= !(1 << index);
                }
            }
        }
    }

    /// The check, after a step. An error says which member called what committed.
    fn check(&mut self, cluster: &Cluster, ids: &[i32]) -> Result<(), String> {
        for (index, &id) in ids.iter().enumerate() {
            self.read(cluster, id, index);
        }
        for (index, &id) in ids.iter().enumerate() {
            let log = &mut self.logs[index];
            let commit = cluster.commit_position(id).expect("a member");
            let synced = &log.entries[..log.counted];
            let below = synced.partition_point(|&(ends, _)| ends <= commit);
            let Some(&(ends, held)) = synced[..below].last() else {
                continue;
            };
            if held == log.called {
                continue;
            }
            log.called = held;
            self.calls += 1;
            if !self.on_a_quorum.contains(&held) {
                return Err(format!(
                    "{} ms: member {id} calls the entry that ends at {ends} committed, its \
                     commit position {commit}, and no quorum can be counted for it",
                    cluster.time_ms()
                ));
            }
            let shared = self.chain.len().min(below);
            if shared > 0 && self.chain[shared - 1] != synced[shared - 1] {
                return Err(format!(
                    "{} ms: member {id} calls the entry that ends at {ends} committed, and \
                     its log differs from what was called committed before",
                    cluster.time_ms()
                ));
            }
            self.chain.extend_from_slice(&synced[shared..below]);
        }
        Ok(())
    }
}

/// What one seed's run drew and met.
#[derive(Default)]
struct Drawn {
    rounds: u64,
    unsettled: u64,
    /// Times a member with an empty log, which had passed over a leader in this run, was
    /// started again on its directory.
    out_restarted: u64,
    /// Rounds that settled once the members still out of the cluster were started again.
    cured: u64,
    /// Members that were told a commit position past their log's end as the loss began.
    told_more: u64,
    /// Rounds in which a member that leads counted bytes as given up.
    given_up: u64,
    calls: u64,
}

/// One seed's cluster under the check, with the faults that come and go.
struct Search {
    cluster: Cluster,
    called: Called,
    /// Of the shared check, one leader to a term and one vote.
    terms: Safety,
    draw: Draw,
    ids: Vec<i32>,
    /// One entry is offered in how many steps.
    every: u64,
    /// One message in how many is lost, and how late one is at the most.
    delivery: (u64, u64),
    entry: u32,
    halted: Option<(i32, i64)>,
    cut: Option<(i32, i32, i64)>,
    /// The member an operator holds stopped.
    down: Option<i32>,
    out_restarted: u64,
}

impl Search {
    /// Steps for `length_ms` with entries offered. With `noise`, a member that is
    /// not of `busy` is halted for a while now and then, and two are cut from each other.
    fn run(&mut self, length_ms: u64, noise: bool, busy: &[i32]) -> Result<(), String> {
        for _ in 0..length_ms {
            let now = self.cluster.time_ms();
            if self.draw.below(self.every) == 0
                && self.cluster.offer(&self.entry.to_le_bytes()).is_ok()
            {
                self.entry += 1;
            }
            if let Some((id, until)) = self.halted
                && now >= until
            {
                self.cluster.resume(id);
                self.halted = None;
            }
            if let Some((a, b, until)) = self.cut
                && now >= until
            {
                self.cluster.heal_between(a, b);
                self.cut = None;
            }
            let span = i64::try_from(self.draw.below(15_000)).expect("a span");
            match self.draw.below(4_000) {
                0 if noise && self.halted.is_none() => {
                    let id = self.draw.pick(&self.ids);
                    if !busy.contains(&id) {
                        self.cluster.halt(id);
                        self.halted = Some((id, now + 300 + span));
                    }
                }
                1 if noise && self.cut.is_none() => {
                    let a = self.draw.pick(&self.ids);
                    let b = self.draw.pick(&self.ids);
                    if a != b {
                        self.cluster.cut_between(a, b);
                        self.cut = Some((a, b, now + 200 + span));
                    }
                }
                2 if noise && self.draw.below(3) == 0 => {
                    let id = self.draw.pick(&self.ids);
                    self.start_again(id);
                }
                _ => {}
            }
            self.cluster.step();
            self.called.check(&self.cluster, &self.ids)?;
            self.terms
                .terms(&self.cluster)
                .map_err(|what| format!("{} ms: {what}", self.cluster.time_ms()))?;
        }
        Ok(())
    }

    /// Starts a member that runs again on the log directory it has.
    fn start_again(&mut self, id: i32) {
        if self.down == Some(id) || self.halted.is_some_and(|(halted, _)| halted == id) {
            return;
        }
        let counts = self.cluster.counts(id).expect("a member");
        let out = self.cluster.append_position(id) == Some(0) && counts.leaders_withheld > 0;
        self.out_restarted += u64::from(out);
        self.cluster.restart(id);
    }

    /// Ends every fault that comes and goes.
    fn quiet(&mut self) {
        if let Some((id, _)) = self.halted.take() {
            self.cluster.resume(id);
        }
        if let Some((a, b, _)) = self.cut.take() {
            self.cluster.heal_between(a, b);
        }
    }

    /// Steps with no fault until every member follows one leader, votes again and has
    /// committed one entry more. `false` when that took longer than 3 minutes.
    fn settle(&mut self) -> Result<bool, String> {
        self.quiet();
        let mut next = None;
        // One time in three a member is started again meanwhile, whatever it does.
        let again = (self.draw.below(3) == 0).then(|| self.draw.below(120));
        for second in 0..180 {
            if again == Some(second) {
                let id = self.draw.pick(&self.ids);
                self.start_again(id);
            }
            if second == 60 {
                self.cluster.set_delivery(0, 0);
            }
            self.run(1_000, false, &[])?;
            let cluster = &self.cluster;
            let all = cluster.leader().is_some_and(|leader| {
                self.ids.iter().all(|&id| {
                    let member = cluster.member(id).expect("a member");
                    member.election_state() == ElectionState::Closed
                        && member.leader_member_id() == leader
                        && member.vote_floor() == -1
                })
            });
            match next {
                _ if !all => next = None,
                None => {
                    next = self
                        .ids
                        .iter()
                        .filter_map(|&id| cluster.append_position(id))
                        .max();
                }
                Some(next)
                    if self
                        .ids
                        .iter()
                        .all(|&id| cluster.commit_position(id) > Some(next)) =>
                {
                    self.cluster.set_delivery(self.delivery.0, self.delivery.1);
                    return Ok(true);
                }
                Some(_) => {}
            }
        }
        Ok(false)
    }

    /// What `docs/how-to/run-a-cluster.md` has an operator do where a member stays out of a
    /// cluster that has a leader: start it again on the directory it has. Returns whether
    /// there was one.
    fn bring_in(&mut self) -> bool {
        if self.cluster.leader().is_none() {
            return false;
        }
        let out: Vec<i32> = self
            .ids
            .iter()
            .copied()
            .filter(|&id| self.cluster.election_state(id) != Some(ElectionState::Closed))
            .collect();
        for &id in &out {
            self.start_again(id);
        }
        !out.is_empty()
    }

    /// Starts `id` on a new log directory.
    fn wipe(&mut self, id: i32) {
        self.lost(id);
        if self.down == Some(id) {
            self.down = None;
        }
        self.cluster.wipe(id);
        self.terms.forget_terms_nobody_stores(&self.cluster);
    }

    /// The member `id` loses its log, or the end of it.
    fn lost(&mut self, id: i32) {
        self.called.lost(usize::try_from(id).expect("an index"));
    }

    /// The voters of `lost`, a quorum, lose their logs in one of three ways.
    fn lose(&mut self, lost: &[i32]) -> Result<(), String> {
        // A member that is lost is not one that comes back by itself.
        if self.halted.is_some_and(|(id, _)| lost.contains(&id)) {
            self.halted = None;
        }
        let wait = |draw: &mut Draw| draw.below(20_000);
        match self.draw.below(3) {
            0 => {
                for &id in lost {
                    self.wipe(id);
                }
            }
            1 => {
                for &id in lost {
                    self.wipe(id);
                    let wait = wait(&mut self.draw);
                    self.run(wait, true, lost)?;
                }
            }
            _ => {
                let (&gone, withhold) = lost.split_first().expect("a quorum");
                self.cluster.halt(gone);
                self.down = Some(gone);
                for &id in withhold {
                    let end = self.cluster.append_position(id).unwrap_or(0);
                    let from = self.draw.below(u64::try_from(end).unwrap_or(0) + 1);
                    self.lost(id);
                    self.cluster
                        .delete_recordings_from(id, i64::try_from(from).expect("a position"));
                    self.cluster.restart(id);
                    self.terms.forget_terms_nobody_stores(&self.cluster);
                }
                // Each step of the page waits to see whether a member leads now.
                for &id in lost {
                    let wait = 30_000 + wait(&mut self.draw);
                    self.run(wait, true, lost)?;
                    if id == gone || self.cluster.leader().is_none() {
                        self.wipe(id);
                    }
                }
            }
        }
        Ok(())
    }
}

/// Runs `seed`, and returns what it drew, or what the check found.
fn search(seed: u64) -> Result<Drawn, String> {
    let mut draw = Draw(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let voters: i32 = draw.pick(&[3, 5]);
    let ids: Vec<i32> = (0..voters).collect();
    let mut cluster = Cluster::with_election(&ids, seed).expect("the members");
    let loss = draw.pick(&[0, 0, 200, 30]);
    let delay = draw.pick(&[0, 0, 20, 200, 2_000]);
    cluster.set_delivery(loss, delay);
    let mut it = Search {
        cluster,
        called: Called::new(ids.len()),
        terms: Safety::new(&ids),
        draw,
        ids: ids.clone(),
        every: 80,
        delivery: (loss, delay),
        entry: 0,
        halted: None,
        cut: None,
        down: None,
        out_restarted: 0,
    };
    let mut drawn = Drawn::default();
    if !it.settle()? {
        drawn.unsettled += 1;
        return Ok(drawn);
    }
    for _ in 0..ROUNDS {
        it.run(5_000, true, &[])?;
        // The voters that fall behind are followers, or the leader among them one time in
        // four, and the others are a quorum.
        let leader = it.cluster.leader().unwrap_or(0);
        let first = 1 + i32::try_from(it.draw.below(2)).expect("0 or 1");
        let quorum = quorum(ids.len());
        let first = if it.draw.below(4) == 0 { 0 } else { first };
        let behind: Vec<i32> = (0..voters)
            .map(|n| (leader + first + n) % voters)
            .filter(|&id| id != leader || first == 0)
            .take(ids.len() - quorum)
            .collect();
        let lost: Vec<i32> = ids
            .iter()
            .copied()
            .filter(|id| !behind.contains(id))
            .collect();
        for &id in &behind {
            it.cluster.cut(id);
        }
        let away = 2_000 + it.draw.below(18_000);
        it.every = 10;
        it.run(away, false, &[])?;
        it.every = 80;
        it.cluster.set_replay_rate(1);
        for &id in &behind {
            it.cluster.heal(id);
        }
        let caught = it.draw.pick(&[300, 600, 1_000, 2_000, 6_000]);
        it.run(caught, false, &[])?;
        for &id in &behind {
            let told = it.cluster.commit_position(id) > it.cluster.append_position(id);
            drawn.told_more += u64::from(told);
            if it.draw.below(10) == 0 {
                it.cluster.restart(id);
            }
        }
        let given_up = |cluster: &Cluster| -> Vec<u64> {
            ids.iter()
                .filter_map(|&id| cluster.counts(id))
                .map(|counts| counts.committed_bytes_given_up)
                .collect()
        };
        let before = given_up(&it.cluster);
        it.lose(&lost)?;
        let slow = it.draw.below(5_000);
        it.run(slow, true, &[])?;
        it.cluster.set_replay_rate(usize::MAX);
        let after = it.draw.pick(&[0, 5_000, 30_000]);
        it.run(after, true, &[])?;
        drawn.rounds += 1;
        let mut settled = it.settle()?;
        if !settled && it.bring_in() {
            settled = it.settle()?;
            drawn.cured += u64::from(settled);
        }
        let more = given_up(&it.cluster)
            .iter()
            .zip(&before)
            .any(|(now, before)| now > before);
        drawn.given_up += u64::from(more);
        if !settled {
            drawn.unsettled += 1;
            break;
        }
    }
    drawn.out_restarted = it.out_restarted;
    drawn.calls = it.called.calls;
    Ok(drawn)
}

/// No member of any seed calls an entry committed that no quorum is counted for, and the seeds
/// reach what they are for: members that were told more than they held, and leaders that
/// gave committed entries up.
#[test]
fn nothing_is_called_committed_that_no_quorum_held_though_a_quorum_loses_its_logs() {
    let setting = |name: &str| {
        std::env::var(name)
            .ok()
            .and_then(|it| it.parse::<u64>().ok())
    };
    let seeds: Vec<u64> = match setting("QUORUM_LOSS_SEARCH_FROM") {
        Some(from) => (from..from + setting("QUORUM_LOSS_SEARCH_COUNT").unwrap_or(1)).collect(),
        None => SEEDS.to_vec(),
    };
    let mut all = Drawn::default();
    let mut found = Vec::new();
    for &seed in &seeds {
        match search(seed) {
            Ok(drawn) => {
                all.rounds += drawn.rounds;
                all.unsettled += drawn.unsettled;
                all.out_restarted += drawn.out_restarted;
                all.cured += drawn.cured;
                all.told_more += drawn.told_more;
                all.given_up += drawn.given_up;
                all.calls += drawn.calls;
            }
            Err(what) => found.push(format!("seed {seed}, {what}")),
        }
    }
    let Drawn {
        rounds,
        unsettled,
        out_restarted,
        cured,
        told_more,
        given_up,
        calls,
    } = all;
    println!(
        "{} seeds, {rounds} rounds, {unsettled} unsettled, {cured} settled by starting who was \
         out, {out_restarted} starts of a member that had passed over a leader, {told_more} \
         members told more than they held, {given_up} rounds with bytes given up, {calls} \
         calls, {} found",
        seeds.len(),
        found.len()
    );
    assert!(found.is_empty(), "{}", found.join("\n"));
    assert!(
        rounds > unsettled && told_more > 0 && given_up > 0 && calls > 0,
        "the seeds do not reach what they are for"
    );
}
