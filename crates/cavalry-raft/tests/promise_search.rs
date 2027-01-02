//! A search for a broken promise of an elected cluster where voters lose their logs and
//! messages come late (`spec/cluster.md`, "A member that lost its log" and "A term that is
//! led again"; work item 913; CLAUDE.md, invariant 1). The check is
//! [`promises`](elected_cluster::promises), which says what is promised and who protects it.
//!
//! Three or five voters, with a standby in some seeds, run in memory under a delivery seed.
//! Each seed draws a few rounds of moves. A move does not come at any moment: it waits for
//! something to happen in the cluster, a vote, a new leader, an emptied voter that takes a
//! leader or catches up, and comes a few milliseconds after. The moments in which a
//! schedule goes wrong are that short, and moves at any time hardly ever meet them.
//!
//! The moves: a member or a pair is cut off, one way or both, and healed; a member starts
//! again on its log, loses its directory or its last recordings, is halted, or stands
//! still while its driver runs on; a consensus stream is held, and what it held arrives
//! late, past any start or loss of its two ends; a leader's live sender is held; a replay
//! outlives the run that started it. A log is lost mostly while another voter holds all
//! that was committed, so that there is something to lose.
//!
//! At the end of a seed every fault is taken away and the cluster has to go on.
//!
//! `PROMISE_SEARCH_FROM` and `PROMISE_SEARCH_COUNT` name other seeds, and
//! `PROMISE_SEARCH_SHOW` says of how many seeds that break a promise the moves are printed.

mod elected_cluster;

use std::collections::BTreeMap;

use cavalry_raft::memory::Cluster;
use cavalry_raft::{ElectionState, Role};
use elected_cluster::promises::{Kind, Promises};
use elected_cluster::settled;

/// A xorshift generator: the search is the seed's alone.
struct Draw(u64);

impl Draw {
    fn below(&mut self, bound: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % bound
    }

    fn one_in(&mut self, count: u64) -> bool {
        self.below(count) == 0
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        let len = u64::try_from(items.len()).expect("a short list");
        items[usize::try_from(self.below(len)).expect("an index of the list")]
    }
}

/// The most entries that one seed offers.
const MAX_ENTRIES: u32 = 600;

/// What a move waits for.
#[derive(Clone, Copy, Debug)]
enum When {
    Now,
    /// A vote is cast.
    Vote,
    /// A run begins to lead, or its election closes.
    Leads,
    /// A member that lost its log takes a leader, and so its vote floor.
    Floor,
    /// A member that lost its log holds something again.
    Refilled,
    /// Entries are committed.
    Committed,
    /// No member leads.
    Nobody,
}

/// Why a seed's run did not go on once every fault was gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Still {
    NoLeader,
    NothingCommitted,
    NotJoined,
}

struct Ran {
    moves: Vec<String>,
    broken: Option<(Kind, String)>,
    allowed: BTreeMap<Kind, u32>,
    at_stake: u32,
    late: u32,
    losses: u32,
    still: Option<Still>,
}

struct Hunt {
    c: Cluster,
    p: Promises,
    draw: Draw,
    ids: Vec<i32>,
    voters: Vec<i32>,
    emptied: Vec<i32>,
    held: Option<(i32, i32)>,
    late_moves: bool,
    entry: u32,
    ending: bool,
    moves: Vec<String>,
    late: u32,
    losses: u32,
    /// An entry is offered at one step in so many.
    offers: u64,
}

impl Hunt {
    fn new(seed: u64, late_moves: bool) -> Self {
        let mut draw = Draw(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        draw.below(2);
        let count = if draw.below(5) < 2 { 5 } else { 3 };
        let voters: Vec<i32> = (0..count).collect();
        let mut ids = voters.clone();
        let c = if draw.one_in(4) {
            ids.push(count);
            Cluster::with_standbys(&ids, &[count], seed)
        } else {
            Cluster::with_election(&ids, seed)
        };
        let mut c = c.expect("the members");
        if draw.one_in(3) {
            c.set_delivery(20 + draw.below(200), 1 + draw.below(60));
        }
        c.keep_replays_of_a_stopped_run(draw.one_in(2));
        c.keep_replays_on_offer(draw.one_in(2));
        let p = Promises::new(&c, &ids);
        let offers = draw.pick(&[300, 1_000, 3_000]);
        Self {
            c,
            p,
            draw,
            ids,
            voters,
            emptied: Vec::new(),
            held: None,
            late_moves,
            entry: 0,
            ending: false,
            moves: Vec::new(),
            late: 0,
            losses: 0,
            offers,
        }
    }

    /// One step. Returns whether no promise is broken.
    fn step(&mut self) -> bool {
        if self.draw.one_in(self.offers) {
            self.offer();
        }
        self.p.step(&mut self.c);
        self.p.broken().is_none()
    }

    fn offer(&mut self) {
        // Each entry has a number of its own. Logs stay short, because the check reads
        // them whole.
        if self.entry < MAX_ENTRIES
            && self
                .c
                .offer(
                    format!(
                        "{} {:06}",
                        if self.ending { "last" } else { "entry" },
                        self.entry
                    )
                    .as_bytes(),
                )
                .is_ok()
        {
            self.entry += 1;
        }
    }

    fn run(&mut self, ms: u64) -> bool {
        (0..ms).all(|_| self.step())
    }

    fn floors(&self) -> usize {
        let held = self.emptied.iter().filter(|&&id| {
            self.c
                .member(id)
                .is_some_and(|member| member.vote_floor() >= 0)
        });
        held.count()
    }

    fn refilled(&self) -> usize {
        let held = self.emptied.iter();
        held.filter(|&&id| self.c.append_position(id) > Some(0))
            .count()
    }

    fn leading(&self) -> Vec<(i32, bool, i64)> {
        let all = self.ids.iter().filter_map(|&id| {
            let member = self.c.member(id)?;
            (member.role() == Role::Leader).then(|| {
                let closed = member.election_state() == ElectionState::Closed;
                (id, closed, member.leadership_term_id())
            })
        });
        all.collect()
    }

    /// Steps until `when` happens, for at most `ms`.
    fn wait(&mut self, when: When, ms: u64) -> bool {
        let (votes, leading, floors, refilled, committed) = (
            self.c.votes_cast().len(),
            self.leading(),
            self.floors(),
            self.refilled(),
            self.p.committed(),
        );
        for _ in 0..ms {
            let came = match when {
                When::Now => true,
                When::Vote => self.c.votes_cast().len() > votes,
                When::Leads => self.leading().iter().any(|it| !leading.contains(it)),
                When::Floor => self.floors() > floors,
                When::Refilled => self.refilled() > refilled,
                When::Committed => self.p.committed() > committed,
                When::Nobody => self.c.leader().is_none(),
            };
            if came {
                return true;
            }
            if !self.step() {
                return false;
            }
        }
        true
    }

    /// A member, the leader or an emptied one more often than any other.
    fn member(&mut self) -> i32 {
        let of = self.draw.below(6);
        match (of, self.c.leader(), self.emptied.is_empty()) {
            (0 | 1, Some(leader), _) => leader,
            (2 | 3, _, false) => self.draw.pick(&self.emptied),
            _ => self.draw.pick(&self.ids),
        }
    }

    fn other(&mut self, than: i32) -> i32 {
        loop {
            let id = self.member();
            if id != than {
                return id;
            }
            let id = self.draw.pick(&self.ids);
            if id != than {
                return id;
            }
        }
    }

    fn lose(&mut self, id: i32) -> Option<String> {
        let kept = self
            .voters
            .iter()
            .any(|&voter| voter != id && self.p.holds_all(voter));
        if self.p.committed() == 0 || (!kept && !self.draw.one_in(8)) {
            return None;
        }
        self.losses += 1;
        if self.draw.one_in(4) {
            let end = self.c.append_position(id).unwrap_or(0);
            let from = i64::try_from(self.draw.below(u64::try_from(end).unwrap_or(0) + 1))
                .expect("a position");
            self.p.delete_recordings(&mut self.c, id, from);
            return Some(format!("{id} loses its recordings from {from}"));
        }
        self.p.wipe(&mut self.c, id);
        if !self.emptied.contains(&id) {
            self.emptied.push(id);
        }
        Some(format!("{id} loses its directory"))
    }

    /// Makes one move, and says which. `None` where the one drawn cannot be made now.
    fn make(&mut self) -> Option<String> {
        let id = self.member();
        let other = self.other(id);
        match self.draw.below(if self.late_moves { 24 } else { 19 }) {
            0 | 1 => {
                self.c.cut(id);
                Some(format!("{id} is cut off"))
            }
            2 => {
                self.c.cut_between(id, other);
                Some(format!("{id} and {other} are cut from each other"))
            }
            3 | 4 => {
                self.c.cut_one_way(id, other);
                Some(format!("{id} is cut from {other} one way"))
            }
            5..=7 => {
                self.c.heal(id);
                for &to in &self.ids {
                    self.c.heal_between(id, to);
                }
                Some(format!("{id} is healed"))
            }
            8 => {
                for &id in &self.ids {
                    self.c.heal(id);
                    for &to in &self.ids {
                        self.c.heal_between(id, to);
                    }
                }
                Some("all are healed".to_owned())
            }
            9 | 10 => {
                self.c.restart(id);
                Some(format!("{id} starts again"))
            }
            11..=15 => self.lose(id),
            16 => {
                self.c.stall(id);
                Some(format!("{id} stands still"))
            }
            17 => {
                self.c.unstall(id);
                Some(format!("{id} goes on"))
            }
            18 => {
                let at = self.c.append_position(id);
                let hold = self.draw.one_in(2);
                self.c.hold_sender(id, at.filter(|_| hold));
                Some(format!("the sender of {id} is held: {hold}"))
            }
            19..=21 => match self.held.take() {
                None => {
                    self.c.hold_stream(id, other);
                    self.held = Some((id, other));
                    Some(format!("the stream from {id} to {other} is held"))
                }
                Some((from, to)) => {
                    let keep = 1 + usize::try_from(self.draw.below(6)).expect("a few");
                    let became = self.c.make_late(from, to, keep);
                    Some(format!("{became} from {from} to {to} are late"))
                }
            },
            _ => {
                let count = u64::try_from(self.c.late_messages().count()).expect("a few");
                if count == 0 {
                    return None;
                }
                let place = usize::try_from(self.draw.below(count)).expect("a place");
                let what = self
                    .c
                    .late_messages()
                    .nth(place)
                    .map(|(from, to, _)| format!("a late one from {from} reaches {to}"));
                self.c.deliver_late(place);
                self.late += 1;
                what
            }
        }
    }

    fn all_right(&mut self) {
        if let Some((from, to)) = self.held.take() {
            self.c.release_stream(from, to);
        }
        while self.c.late_messages().count() > 0 && self.c.deliver_late(0) {}
        self.c.set_delivery(0, 1);
        for &id in &self.ids {
            self.c.heal(id);
            self.c.unstall(id);
            self.c.resume(id);
            self.c.hold_sender(id, None);
            for &to in &self.ids {
                self.c.heal_between(id, to);
            }
        }
    }

    /// Takes every fault away, and has the cluster commit past the highest position ever
    /// told. Returns what kept it from that.
    fn end(&mut self) -> Option<Still> {
        self.all_right();
        let ids = self.ids.clone();
        for _ in 0..180_000 {
            if settled(&self.c, &ids) {
                break;
            }
            if !self.step() {
                return None;
            }
        }
        if self.c.leader().is_none() {
            return Some(Still::NoLeader);
        }
        let past = self.p.highest_told();
        self.entry = 0;
        self.ending = true;
        for _ in 0..30_000 {
            if self.draw.one_in(50) {
                self.offer();
            }
            if !self.step() {
                return None;
            }
            if self
                .c
                .leader()
                .is_some_and(|id| self.c.commit_position(id) > Some(past))
            {
                break;
            }
        }
        if !self.run(2_000) {
            return None;
        }
        self.p.check_again(&self.c);
        let committed = self
            .c
            .leader()
            .is_some_and(|id| self.c.commit_position(id) > Some(past));
        if !committed {
            return Some(Still::NothingCommitted);
        }
        (!settled(&self.c, &ids)).then_some(Still::NotJoined)
    }

    fn hunt(&mut self) -> Option<Still> {
        let ids = self.ids.clone();
        for _ in 0..20_000 {
            if settled(&self.c, &ids) {
                break;
            }
            if !self.step() {
                return None;
            }
        }
        self.offer();
        if !self.run(500) {
            return None;
        }
        let rounds = 1 + self.draw.below(3);
        for _ in 0..rounds {
            for _ in 0..4 + self.draw.below(14) {
                let when = self.draw.pick(&[
                    When::Now,
                    When::Now,
                    When::Vote,
                    When::Leads,
                    When::Leads,
                    When::Floor,
                    When::Refilled,
                    When::Committed,
                    When::Nobody,
                ]);
                let most = self.draw.pick(&[200, 2_000, 12_000, 25_000]);
                let after = self.draw.pick(&[0, 1, 2, 5, 20, 300]);
                if self.draw.one_in(3) {
                    for _ in 0..1 + self.draw.below(8) {
                        self.offer();
                    }
                }
                if !self.wait(when, most) || !self.run(after) {
                    return None;
                }
                if let Some(what) = self.make() {
                    let at = self.c.time_ms();
                    self.moves.push(format!("{at} after {when:?}: {what}"));
                }
            }
            // Between rounds, mostly, the cluster is whole for a while.
            if self.draw.below(3) > 0 {
                self.all_right();
                self.moves
                    .push(format!("{} all is right", self.c.time_ms()));
                let whole = 1_000 + self.draw.below(40_000);
                if !self.run(whole) {
                    return None;
                }
                let c = &self.c;
                self.emptied.retain(|&id| {
                    c.member(id).is_some_and(|member| member.vote_floor() >= 0)
                        || c.append_position(id) == Some(0)
                });
            }
        }
        self.end()
    }
}

fn hunt(seed: u64, late: bool) -> Ran {
    let mut hunt = Hunt::new(seed, late);
    let still = hunt.hunt();
    let mut allowed = BTreeMap::new();
    for finding in hunt.p.findings().iter().filter(|it| !it.broken()) {
        *allowed.entry(finding.kind).or_default() += 1;
    }
    Ran {
        broken: hunt
            .p
            .broken()
            .map(|it| (it.kind, format!("at {}: {}", it.at_ms, it.text))),
        moves: hunt.moves,
        allowed,
        at_stake: hunt.p.at_stake(),
        late: hunt.late,
        losses: hunt.losses,
        still,
    }
}

fn setting(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .map_or(default, |value| value.parse().expect("a whole number"))
}

#[test]
fn no_promise_is_broken_where_logs_are_lost() {
    search(false);
}

#[test]
fn no_promise_is_broken_where_logs_are_lost_and_messages_come_late() {
    search(true);
}

fn search(late: bool) {
    let from = setting("PROMISE_SEARCH_FROM", 1);
    let count = setting("PROMISE_SEARCH_COUNT", 3_000);
    let show = setting("PROMISE_SEARCH_SHOW", 6);
    let threads = setting("PROMISE_SEARCH_THREADS", 3).max(1);
    let started = std::time::Instant::now();
    let mut ran: Vec<(u64, Ran)> = std::thread::scope(|scope| {
        let all: Vec<_> = (0..threads)
            .map(|thread| {
                scope.spawn(move || {
                    let seeds = (from..from + count).filter(|seed| seed % threads == thread);
                    seeds
                        .map(|seed| (seed, hunt(seed, late)))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        all.into_iter()
            .flat_map(|one| one.join().expect("a thread of the search"))
            .collect()
    });
    ran.sort_by_key(|it| it.0);
    let (mut at_stake, mut lates, mut losses) = (0, 0, 0);
    let mut kinds: BTreeMap<Kind, Vec<u64>> = BTreeMap::new();
    let mut allowed: BTreeMap<Kind, u32> = BTreeMap::new();
    let mut still: BTreeMap<Still, Vec<u64>> = BTreeMap::new();
    let mut shown = 0;
    for (seed, it) in &ran {
        at_stake += u32::from(it.at_stake > 0);
        lates += it.late;
        losses += it.losses;
        for (&kind, count) in &it.allowed {
            *allowed.entry(kind).or_default() += count;
        }
        if let Some(why) = it.still {
            still.entry(why).or_default().push(*seed);
        }
        if let Some((kind, text)) = &it.broken {
            kinds.entry(*kind).or_default().push(*seed);
            if shown < show {
                shown += 1;
                println!("seed {seed}: {kind:?} {text}");
                for what in &it.moves {
                    println!("    {what}");
                }
            }
        }
    }
    println!(
        "{count} seeds from {from}, late messages {late}: {at_stake} had something to lose, \
         {losses} logs lost, {lates} late messages read, {:.1} s",
        started.elapsed().as_secs_f32()
    );
    println!("  broken, by seed: {kinds:?}");
    println!("  allowed: {allowed:?}");
    println!("  stood still at the end, by seed: {still:?}");
    assert!(kinds.is_empty(), "a promise is broken: {kinds:?}");
}
