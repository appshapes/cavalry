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
//! Half of the rounds begin with a planned episode: the schedule in which an emptied voter
//! counts a report older than the entry, with its steps now and then left out and its
//! waits drawn. Moves drawn one by one do not put its eight steps in a row.
//!
//! At the end of a seed every fault is taken away and the cluster has to go on.
//!
//! `PROMISE_SEARCH_FROM` and `PROMISE_SEARCH_COUNT` name other seeds, and
//! `PROMISE_SEARCH_SHOW` says of how many seeds that break a promise the moves are printed.

mod elected_cluster;

use std::collections::BTreeMap;

use cavalry_raft::memory::Cluster;
use cavalry_raft::{ElectionState, Role};
use elected_cluster::promises::{Kind, Promises, Word};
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
    /// A quorum of the voters lost their logs, and each of them holds nothing or a vote
    /// floor: the cluster waits for a person (`docs/how-to/run-a-cluster.md`, "After a
    /// quorum has lost its log directories").
    QuorumLost,
    /// A voter whose log is empty passes the leader over: it heard a later term named in
    /// this election. A start of it ends the wait.
    LaterTermHeard,
    /// A member refuses to cut what it was told is committed, which the leader lacks.
    RefusesToCut,
    /// None of these, and so a fault.
    NoLeader,
    NothingCommitted,
    NotJoined,
}

impl Still {
    fn explained(self) -> bool {
        matches!(
            self,
            Self::QuorumLost | Self::LaterTermHeard | Self::RefusesToCut
        )
    }
}

/// What a run may do beside cuts, stops and starts.
#[derive(Clone, Copy, Debug)]
struct Faults {
    /// Log directories and recordings are lost.
    losses: bool,
    /// The end of a stopped member's log is cut, and nothing says so (work item 856).
    cuts: bool,
    /// Messages come late.
    late: bool,
    /// A replay outlives the run that asked for it (work item 912).
    replays: bool,
}

struct Ran {
    voters: usize,
    /// The untrue words that were acted on: which, and when.
    untrue: Vec<(Word, i64, String)>,
    /// How many runs led a term.
    led: usize,
    committed: usize,
    broke_at: i64,
    moves: Vec<String>,
    broken: Option<(Kind, String)>,
    allowed: BTreeMap<Kind, u32>,
    at_stake: u32,
    late: u32,
    losses: u32,
    still: Option<Still>,
    /// What each member was at the end, where the cluster stood still.
    members: Vec<String>,
    /// How many planned episodes were run.
    planned: u32,
    /// Where a promise broke: how the leader came to be elected.
    why: Option<(Why, String)>,
}

/// How a leader without a committed entry was elected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Why {
    /// A voter that had lost its log voted for it, and the last report it had from a voter
    /// that holds the entry was older than the entry. No message was late (work item 908).
    AgedReport,
    /// The same, and the report came late.
    LateReport,
    /// None of these: no work item has it yet.
    Unknown,
}

/// What a voter knew as it cast a vote.
struct Cast {
    voter: i32,
    candidate: i32,
    term: i64,
    empty: bool,
    /// The log that each other member had last reported to it.
    reports: Vec<(i32, Option<(i64, i64)>)>,
}

/// The most votes of which it keeps what the voter knew: the last ones.
const MAX_CAST: usize = 400;

struct Hunt {
    cast: std::collections::VecDeque<Cast>,
    votes_read: usize,
    /// Each run that began to lead: when, who, its term and where its log ended.
    led: Vec<String>,
    c: Cluster,
    p: Promises,
    draw: Draw,
    ids: Vec<i32>,
    voters: Vec<i32>,
    emptied: Vec<i32>,
    held: Option<(i32, i32)>,
    faults: Faults,
    entry: u32,
    ending: bool,
    moves: Vec<String>,
    late: u32,
    losses: u32,
    planned: u32,
    /// An entry is offered at one step in so many.
    offers: u64,
}

impl Hunt {
    fn new(seed: u64, faults: Faults) -> Self {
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
        let (stopped, on_offer) = (draw.one_in(2), draw.one_in(2));
        c.keep_replays_of_a_stopped_run(stopped && faults.replays);
        c.keep_replays_on_offer(on_offer && faults.replays);
        let p = Promises::new(&c, &ids);
        let offers = draw.pick(&[300, 1_000, 3_000]);
        Self {
            cast: std::collections::VecDeque::new(),
            votes_read: 0,
            led: Vec::new(),
            c,
            p,
            draw,
            ids,
            voters,
            emptied: Vec::new(),
            held: None,
            faults,
            entry: 0,
            ending: false,
            moves: Vec::new(),
            late: 0,
            losses: 0,
            planned: 0,
            offers,
        }
    }

    /// One step. Returns whether no promise is broken.
    fn step(&mut self) -> bool {
        if self.draw.one_in(self.offers) {
            self.offer();
        }
        let before = self.leading();
        self.p.step(&mut self.c);
        for (id, closed, term) in self.leading() {
            if !before.iter().any(|it| (it.0, it.2) == (id, term)) {
                let at = self.c.time_ms();
                let end = self.c.append_position(id);
                self.led.push(format!(
                    "{at} {id} leads term {term} from {end:?}, {closed}"
                ));
            }
        }
        self.note_votes();
        self.p.broken().is_none()
    }

    fn note_votes(&mut self) {
        let all = self.c.votes_cast();
        for vote in all.get(self.votes_read..).unwrap_or(&[]) {
            let Some(member) = self.c.member(vote.voter) else {
                continue;
            };
            if self.cast.len() == MAX_CAST {
                self.cast.pop_front();
            }
            let others = self.ids.iter().filter(|&&id| id != vote.voter);
            self.cast.push_back(Cast {
                voter: vote.voter,
                candidate: vote.candidate,
                term: vote.term,
                empty: self.c.append_position(vote.voter) == Some(0),
                reports: others.map(|&id| (id, member.report_of(id))).collect(),
            });
        }
        self.votes_read = all.len();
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
        if self.faults.cuts && (!self.faults.losses || self.draw.one_in(3)) {
            return Some(self.cut_unseen(id));
        }
        if !self.faults.losses {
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

    /// Cuts the end of the log of `id` at a place of the seed's, in half the draws just
    /// before its last entries, and starts it again.
    fn cut_unseen(&mut self, id: i32) -> String {
        let begins: Vec<i64> = self.c.entries_held(id).map(|it| it.0).collect();
        let Some(&last) = begins.last() else {
            return format!("{id} has nothing to cut");
        };
        let end = self.c.append_position(id).unwrap_or(0);
        let near = begins.len().saturating_sub(8);
        let from = if self.draw.one_in(2) {
            self.draw.pick(&begins[near..])
        } else {
            self.draw.pick(&begins)
        };
        self.losses += 1;
        self.p.cut_unseen(&mut self.c, id, from);
        format!("the log of {id} is cut from {end} to {from}, unseen; its last entry was at {last}")
    }

    /// Makes one move, and says which. `None` where the one drawn cannot be made now.
    fn make(&mut self) -> Option<String> {
        let id = self.member();
        let other = self.other(id);
        match self.draw.below(if self.faults.late { 24 } else { 19 }) {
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

    /// Whether a step of a planned episode is made: most are, and leaving one out now and
    /// then makes the schedules beside the planned one.
    fn does(&mut self) -> bool {
        !self.draw.one_in(12)
    }

    fn note(&mut self, what: String) {
        let at = self.c.time_ms();
        self.moves.push(format!("{at} planned: {what}"));
    }

    fn burst(&mut self) {
        for _ in 0..2 + self.draw.below(8) {
            self.offer();
        }
    }

    fn lose_directory(&mut self, id: i32) {
        self.losses += 1;
        self.p.wipe(&mut self.c, id);
        if !self.emptied.contains(&id) {
            self.emptied.push(id);
        }
        self.note(format!("{id} loses its directory"));
    }

    /// The leader and the other voters, in an order of the seed's.
    fn cast(&mut self) -> Option<(i32, Vec<i32>)> {
        let leader = self.c.leader()?;
        let mut rest: Vec<i32> = self.voters.iter().copied().collect();
        rest.retain(|&id| id != leader);
        for at in (1..rest.len()).rev() {
            let bound = u64::try_from(at + 1).expect("a short list");
            let with = usize::try_from(self.draw.below(bound)).expect("an index");
            rest.swap(at, with);
        }
        Some((leader, rest))
    }

    /// An emptied voter counts what another said before that one held the entry (the
    /// schedule of work item 908, with no late message). Returns whether no promise is
    /// broken.
    fn an_aged_report(&mut self) -> bool {
        let Some((m, rest)) = self.cast() else {
            return true;
        };
        self.planned += 1;
        let (h, k, behind) = (rest[0], rest[1], rest[2..].to_vec());
        self.note(format!("an aged report: leads {m}, holds {h}, emptied {k}"));
        for &id in &behind {
            if self.does() {
                self.c.cut(id);
            }
        }
        if self.does() {
            self.c.cut_one_way(m, h);
        }
        self.burst();
        let after = 50 + self.draw.below(300);
        if !self.run(after) {
            return false;
        }
        if self.does() {
            self.c.cut_between(m, k);
        }
        self.lose_directory(k);
        let heard = self.draw.pick(&[30, 100, 400, 400, 1_000]);
        if !self.run(heard) {
            return false;
        }
        if self.does() {
            self.c.cut_one_way(h, k);
        }
        self.c.heal_between(m, h);
        if !self.wait(When::Committed, 8_000) {
            return false;
        }
        if self.draw.one_in(6) {
            self.c.heal_between(h, k);
        }
        let after = self.draw.pick(&[0, 1, 5, 50, 300]);
        if !self.run(after) {
            return false;
        }
        if self.does() {
            self.c.cut(h);
        }
        self.lose_directory(m);
        self.c.heal_between(m, k);
        for &id in &behind {
            if self.does() {
                self.c.heal(id);
            }
        }
        self.goes_on()
    }

    /// A follower's log is cut behind its back, and the leader that had committed with it
    /// stops (work item 856).
    fn a_cut_behind_its_back(&mut self) -> bool {
        let Some((m, rest)) = self.cast() else {
            return true;
        };
        self.planned += 1;
        let quorum = self.voters.len() / 2;
        let (had, behind) = (rest[..quorum].to_vec(), rest[quorum..].to_vec());
        self.note(format!("a cut: leads {m}, had {had:?}, behind {behind:?}"));
        for &id in &behind {
            if self.does() {
                self.c.cut(id);
            }
        }
        self.burst();
        if !self.wait(When::Committed, 2_000) {
            return false;
        }
        let after = self.draw.pick(&[0, 1, 20, 500, 1_500]);
        if !self.run(after) {
            return false;
        }
        if self.does() {
            self.c.cut(m);
        }
        for &id in &had {
            if self.draw.one_in(had.len().try_into().expect("a few")) {
                let what = self.cut_unseen(id);
                self.note(what);
            }
        }
        for &id in &behind {
            self.c.heal(id);
        }
        if !self.goes_on() {
            return false;
        }
        self.c.heal(m);
        if self.draw.one_in(2) {
            self.c.restart(m);
        }
        self.run(3_000)
    }

    /// A leader is deposed while its replay is on offer to a member that stopped, which
    /// starts again and asks the new leader (work item 912).
    fn a_deposed_leaders_replay(&mut self) -> bool {
        let Some((old, rest)) = self.cast().filter(|it| it.1.len() == 4) else {
            return true;
        };
        self.planned += 1;
        self.c.keep_replays_on_offer(true);
        let (late, others) = (rest[0], rest[1..].to_vec());
        self.note(format!("a deposed leader's replay: {old} to {late}"));
        self.c.halt(late);
        for &id in &others {
            self.c.cut_between(old, id);
        }
        self.burst();
        let alone = 8_000 + self.draw.below(1_500);
        if !self.run(alone) {
            return false;
        }
        self.c.restart(late);
        let asked = self.c.counts(old).map_or(0, |it| it.catchups);
        for _ in 0..1_000 {
            if self.c.counts(old).is_some_and(|it| it.catchups > asked) {
                break;
            }
            if !self.step() {
                return false;
            }
        }
        if self.does() {
            self.c.halt(late);
        }
        if self.does() {
            self.c.stall(old);
        }
        for _ in 0..4_500 {
            if self.c.leader().is_some_and(|id| others.contains(&id)) {
                break;
            }
            if !self.step() {
                return false;
            }
        }
        self.burst();
        let after = self.draw.pick(&[1, 20, 200]);
        if !self.run(after) {
            return false;
        }
        self.c.restart(late);
        if !self.run(3_000) {
            return false;
        }
        // The one that is behind, and a commit that the late member is counted for.
        let Some(new) = self.c.leader() else {
            return self.goes_on();
        };
        let mut followers = others.clone();
        followers.retain(|&id| id != new);
        let behind = self.draw.pick(&followers);
        self.c.cut_between(new, behind);
        self.c.halt(behind);
        self.burst();
        if !self.run(500) {
            return false;
        }
        self.c.halt(new);
        for &id in followers.iter().filter(|&&id| id != behind) {
            self.c.halt(id);
        }
        self.c.resume(behind);
        self.c.unstall(old);
        for &id in &others {
            self.c.heal_between(old, id);
        }
        self.goes_on()
    }

    /// A report that a voter sent before it held the entry arrives after the leader that
    /// committed it lost its log.
    fn a_late_report(&mut self) -> bool {
        let Some((l, rest)) = self.cast() else {
            return true;
        };
        self.planned += 1;
        let (h, behind) = (rest[0], rest[1..].to_vec());
        self.note(format!("a late report: leads {l}, holds {h}"));
        if let Some((from, to)) = self.held.take() {
            self.c.release_stream(from, to);
        }
        self.c.hold_stream(h, l);
        if self.does() {
            self.c.restart(h);
        }
        let held = self.draw.pick(&[5, 20, 20, 100]);
        if !self.run(held) {
            return false;
        }
        let keep = 1 + usize::try_from(self.draw.below(4)).expect("a few");
        self.c.make_late(h, l, keep);
        for _ in 0..90 {
            if settled(&self.c, &self.ids) {
                break;
            }
            if !self.run(1_000) {
                return false;
            }
        }
        // One of three may fall behind, and two of five.
        for &id in &behind[..behind.len() / 2 + behind.len() % 2] {
            if self.does() {
                self.c.cut(id);
            }
        }
        self.burst();
        if !self.wait(When::Committed, 2_000) || !self.run(500) {
            return false;
        }
        if self.does() {
            self.c.cut(h);
        }
        // Where no log is lost, the leader that committed is only stopped for a while.
        if self.faults.losses {
            self.lose_directory(l);
        } else {
            self.c.restart(l);
        }
        for &id in &behind {
            self.c.heal(id);
        }
        let after = self.draw.pick(&[1, 20, 200, 500, 2_000]);
        if !self.run(after) {
            return false;
        }
        while self.c.late_messages().count() > 0 && self.c.deliver_late(0) {
            self.late += 1;
            if !self.run(1) {
                return false;
            }
        }
        self.goes_on()
    }

    /// Two of five voters are lost. An emptied one, `c`, has the answers of everybody, and
    /// the leader of the entry, which showed it, answers again once the end of its log is
    /// gone, which it knows (the researcher's third attack on work item 908).
    fn a_cut_leader_answers_again(&mut self) -> bool {
        let Some((a, rest)) = self.cast().filter(|it| it.1.len() == 4) else {
            return true;
        };
        self.planned += 1;
        let (b, c, behind) = (rest[0], rest[1], rest[2..].to_vec());
        self.note(format!(
            "a cut leader answers again: leads {a}, holds {b}, emptied {c}"
        ));
        for &id in &behind {
            if self.does() {
                self.c.cut(id);
            }
        }
        if self.does() {
            self.c.cut_one_way(a, b);
        }
        let before = self.c.append_position(a).unwrap_or(0);
        self.burst();
        let after = 50 + self.draw.below(300);
        if !self.run(after) {
            return false;
        }
        self.lose_directory(c);
        let heard = self.draw.pick(&[30, 100, 400, 1_000]);
        if !self.run(heard) {
            return false;
        }
        if self.does() {
            self.c.cut_one_way(b, c);
        }
        self.c.heal_between(a, b);
        if !self.wait(When::Committed, 8_000) {
            return false;
        }
        let after = self.draw.pick(&[0, 1, 5, 50]);
        if !self.run(after) {
            return false;
        }
        if self.does() {
            self.c.cut(b);
        }
        self.losses += 1;
        self.p.delete_recordings(&mut self.c, a, before);
        self.note(format!(
            "{a} loses the end of its log from {before}, and knows it"
        ));
        let after = self.draw.pick(&[1, 20, 200, 1_000]);
        if !self.run(after) {
            return false;
        }
        for &id in &behind {
            self.c.heal(id);
        }
        self.goes_on()
    }

    /// Waits for a leader and has it commit, while the member that holds all is away.
    fn goes_on(&mut self) -> bool {
        for _ in 0..90 {
            if self.c.leader().is_some() {
                break;
            }
            if !self.run(1_000) {
                return false;
            }
        }
        for _ in 0..3 {
            self.burst();
            if !self.run(700) {
                return false;
            }
        }
        true
    }

    /// Reads, at the step at which a promise broke, how that leader was elected.
    fn why(&self) -> Option<(Why, String)> {
        let broken = self.p.broken()?;
        let number = |after: &str| -> Option<i64> {
            let rest = broken.text.split_once(after)?.1;
            let end = rest.find(|c: char| !c.is_ascii_digit())?;
            rest[..end].parse().ok()
        };
        let all = (
            number("member "),
            number(" leads term "),
            number("the entry at "),
        );
        let (Some(leader), Some(term), Some(at)) = all else {
            return Some((Why::Unknown, broken.text.clone()));
        };
        let mut votes: Vec<i32> = Vec::new();
        let mut aged = false;
        let mut all = Vec::new();
        for cast in &self.cast {
            if (i64::from(cast.candidate), cast.term) != (leader, term) {
                continue;
            }
            votes.push(cast.voter);
            for &(by, report) in &cast.reports {
                if broken.kept_by.contains(&by) {
                    aged |= cast.empty && report.is_some_and(|(_, position)| position <= at);
                    let (voter, empty) = (cast.voter, cast.empty);
                    all.push(format!("{voter} (empty {empty}) had {report:?} of {by}"));
                }
            }
        }
        let why = match (aged, self.late) {
            (true, 0) => Why::AgedReport,
            (true, _) => Why::LateReport,
            _ => Why::Unknown,
        };
        Some((why, format!("votes of {votes:?}; {}", all.join(", "))))
    }

    fn members(&self) -> Vec<String> {
        let all = self.ids.iter().filter_map(|&id| {
            let member = self.c.member(id)?;
            Some(format!(
                "{id} {:?} {:?} term {} log {:?} floor {} unheard {}",
                member.role(),
                member.election_state(),
                member.leadership_term_id(),
                self.c.append_position(id),
                member.vote_floor(),
                member.voters_unheard()
            ))
        });
        all.collect()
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
            let without = self.voters.iter().filter(|&&id| {
                self.c.append_position(id) == Some(0)
                    || self.c.member(id).is_some_and(|it| it.vote_floor() >= 0)
            });
            let lost = without.count() > self.voters.len() / 2;
            return Some(if lost {
                Still::QuorumLost
            } else {
                Still::NoLeader
            });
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
        let before: Vec<_> = ids.iter().map(|&id| self.c.counts(id)).collect();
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
        if settled(&self.c, &ids) {
            return None;
        }
        // Why each member that has not joined has not. One without a reason is the fault.
        let mut why = None;
        for (&id, was) in ids.iter().zip(before) {
            if self.c.election_state(id) == Some(ElectionState::Closed) {
                continue;
            }
            let (Some(was), Some(is)) = (was, self.c.counts(id)) else {
                return Some(Still::NotJoined);
            };
            why = Some(if is.leaders_withheld > was.leaders_withheld {
                Still::LaterTermHeard
            } else if is.truncations_refused > was.truncations_refused {
                Still::RefusesToCut
            } else {
                return Some(Still::NotJoined);
            });
        }
        Some(why.unwrap_or(Still::NotJoined))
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
            if self.draw.one_in(2) {
                let mut episodes: Vec<fn(&mut Self) -> bool> = Vec::new();
                if self.faults.losses {
                    episodes.push(Self::an_aged_report);
                    episodes.push(Self::a_cut_leader_answers_again);
                }
                if self.faults.late {
                    episodes.push(Self::a_late_report);
                }
                if self.faults.cuts {
                    episodes.push(Self::a_cut_behind_its_back);
                }
                if self.faults.replays {
                    episodes.push(Self::a_deposed_leaders_replay);
                }
                let went = episodes.is_empty() || self.draw.pick(&episodes)(self);
                if !went {
                    return None;
                }
                if self.draw.one_in(2) {
                    continue;
                }
            }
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

fn hunt(seed: u64, faults: Faults) -> Ran {
    let mut hunt = Hunt::new(seed, faults);
    let still = hunt.hunt();
    let why = hunt.why();
    let members = still.map_or_else(Vec::new, |_| hunt.members());
    let mut allowed = BTreeMap::new();
    for finding in hunt.p.findings().iter().filter(|it| !it.broken()) {
        *allowed.entry(finding.kind).or_default() += 1;
    }
    let untrue = hunt.p.untrue().iter();
    Ran {
        voters: hunt.voters.len(),
        untrue: untrue
            .map(|it| (it.word, it.at_ms, it.text.clone()))
            .collect(),
        led: hunt.led.len(),
        committed: hunt.p.committed(),
        broke_at: hunt.p.broken().map_or(-1, |it| it.at_ms),
        broken: hunt
            .p
            .broken()
            .map(|it| (it.kind, format!("at {}: {}", it.at_ms, it.text))),
        moves: hunt.moves,
        allowed,
        at_stake: hunt.p.at_stake(),
        late: hunt.late,
        losses: hunt.losses,
        planned: hunt.planned,
        why,
        members,
        still,
    }
}

fn setting(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .map_or(default, |value| value.parse().expect("a whole number"))
}

const NONE: Faults = Faults {
    losses: false,
    cuts: false,
    late: false,
    replays: false,
};

/// The other way round: where no log is lost or cut and nothing comes late, every word is
/// true.
#[test]
fn nothing_is_untrue_where_no_log_is_lost_and_nothing_comes_late() {
    search("no log lost or cut", NONE);
}

/// The same where messages come late, and every log is kept.
#[test]
fn nothing_is_untrue_where_every_log_is_kept_and_messages_come_late() {
    let late = true;
    search("no log lost or cut, late messages", Faults { late, ..NONE });
}

#[test]
fn no_promise_is_broken_where_logs_are_lost() {
    let losses = true;
    search("lost logs", Faults { losses, ..NONE });
}

#[test]
fn no_promise_is_broken_where_logs_are_lost_and_messages_come_late() {
    let (losses, late) = (true, true);
    search(
        "lost logs, late messages",
        Faults {
            losses,
            late,
            ..NONE
        },
    );
}

#[test]
fn no_promise_is_broken_where_a_log_is_cut_behind_a_members_back() {
    let cuts = true;
    search("cut logs", Faults { cuts, ..NONE });
}

#[test]
fn no_promise_is_broken_where_a_replay_outlives_the_run_that_asked() {
    let replays = true;
    search("replays", Faults { replays, ..NONE });
}

fn search(name: &str, faults: Faults) {
    search_with(name, faults, 0);
}

fn search_with(name: &str, faults: Faults, parts: u32) {
    search_of(name, faults, parts, 3_000);
}

fn search_of(name: &str, faults: Faults, parts: u32, seeds: u64) {
    let from = setting("PROMISE_SEARCH_FROM", 1);
    let count = setting("PROMISE_SEARCH_COUNT", seeds);
    let show = setting("PROMISE_SEARCH_SHOW", 6);
    let threads = setting("PROMISE_SEARCH_THREADS", 3).max(1);
    let started = std::time::Instant::now();
    let mut ran: Vec<(u64, Ran)> = std::thread::scope(|scope| {
        let all: Vec<_> = (0..threads)
            .map(|thread| {
                scope.spawn(move || {
                    cavalry_raft::PARTS.with(|it| it.set(parts));
                    let seeds = (from..from + count).filter(|seed| seed % threads == thread);
                    seeds
                        .map(|seed| (seed, hunt(seed, faults)))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        all.into_iter()
            .flat_map(|one| one.join().expect("a thread of the search"))
            .collect()
    });
    ran.sort_by_key(|it| it.0);
    let (mut at_stake, mut lates, mut losses, mut planned) = (0, 0, 0, 0);
    let mut kinds: BTreeMap<Kind, Vec<u64>> = BTreeMap::new();
    let mut allowed: BTreeMap<Kind, u32> = BTreeMap::new();
    let mut still: BTreeMap<Still, Vec<u64>> = BTreeMap::new();
    let mut shown = 0;
    let mut whys: BTreeMap<Why, Vec<u64>> = BTreeMap::new();
    let mut words: BTreeMap<Word, Vec<u64>> = BTreeMap::new();
    let (mut no_word, mut word_alone, mut sooner) = (Vec::new(), 0, Vec::new());
    for (seed, it) in &ran {
        at_stake += u32::from(it.at_stake > 0);
        lates += it.late;
        losses += it.losses;
        for word in [Word::Report, Word::Vote, Word::Taken] {
            if it.untrue.iter().any(|it| it.0 == word) {
                words.entry(word).or_default().push(*seed);
            }
        }
        match (it.broken.is_some(), it.untrue.first()) {
            (true, None) => no_word.push(*seed),
            (true, Some(first)) => sooner.push(it.broke_at - first.1),
            (false, Some(first)) => {
                word_alone += 1;
                if word_alone <= show {
                    println!("seed {seed}, a word alone at {}: {}", first.1, first.2);
                    for what in &it.moves {
                        println!("    {what}");
                    }
                }
            }
            (false, None) => {}
        }
        planned += it.planned;
        for (&kind, count) in &it.allowed {
            *allowed.entry(kind).or_default() += count;
        }
        if let Some(why) = it.still {
            let seeds = still.entry(why).or_default();
            seeds.push(*seed);
            if !why.explained() && u64::try_from(seeds.len()).expect("a count") <= show {
                println!("seed {seed} stood still, {why:?}: {:#?}", it.members);
            }
        }
        if let Some((kind, text)) = &it.broken {
            kinds.entry(*kind).or_default().push(*seed);
            let (why, how) = it.why.as_ref().expect("a broken promise");
            whys.entry(*why).or_default().push(*seed);
            if *why == Why::Unknown && shown < show {
                shown += 1;
                println!("seed {seed}: {kind:?} {text}; {how}");
                for what in &it.moves {
                    println!("    {what}");
                }
            }
        }
    }
    println!(
        "#### {name}: {count} seeds from {from}: {at_stake} had something to lose, \
         {losses} logs lost, {planned} planned episodes, {lates} late messages read, {:.1} s",
        started.elapsed().as_secs_f32()
    );
    let moves = |what: &str| -> usize {
        let all = ran.iter().flat_map(|it| &it.1.moves);
        all.filter(|it| it.contains(what)).count()
    };
    println!(
        "  made: {} cut off, {} cut one way, {} cut from one another, {} healed, {} started again, \
         {} held still, {} senders held; {} leaderships, at most {} in a run; {} committed entries",
        moves("is cut off"),
        moves("one way"),
        moves("are cut from each other"),
        moves("healed") + moves("all is right"),
        moves("starts again"),
        moves("stands still"),
        moves("is held: true"),
        ran.iter().map(|it| it.1.led).sum::<usize>(),
        ran.iter().map(|it| it.1.led).max().unwrap_or(0),
        ran.iter().map(|it| it.1.committed).sum::<usize>(),
    );
    for size in [3, 5] {
        let of = || ran.iter().map(|it| &it.1).filter(|it| it.voters == size);
        let has = |word| {
            of().filter(|it| it.untrue.iter().any(|it| it.0 == word))
                .count()
        };
        println!(
            "  {size} voters: {} seeds, {} broken, {} with an untrue word (report {}, vote {}, taken \
             {}), {} stood still unexplained",
            of().count(),
            of().filter(|it| it.broken.is_some()).count(),
            of().filter(|it| !it.untrue.is_empty()).count(),
            has(Word::Report),
            has(Word::Vote),
            has(Word::Taken),
            of().filter(|it| it.still.is_some_and(|why| !why.explained()))
                .count(),
        );
    }
    for what in [
        "an aged report",
        "a cut leader answers again",
        "a late report",
        "a cut:",
        "a deposed leader's replay",
    ] {
        let of = || {
            ran.iter().map(|it| &it.1).filter(|it| {
                it.moves
                    .iter()
                    .any(|it| it.contains(&format!("planned: {what}")))
            })
        };
        println!(
            "  seeds with {what:?}: {}, {} broken, {} with an untrue word",
            of().count(),
            of().filter(|it| it.broken.is_some()).count(),
            of().filter(|it| !it.untrue.is_empty()).count(),
        );
    }
    sooner.sort_unstable();
    let counts = |all: &BTreeMap<Word, Vec<u64>>| -> Vec<String> {
        all.iter()
            .map(|(word, seeds)| {
                format!(
                    "{word:?} in {}: {:?}",
                    seeds.len(),
                    &seeds[..seeds.len().min(12)]
                )
            })
            .collect()
    };
    println!("  untrue words: {:?}", counts(&words));
    println!(
        "  broken with an untrue word before it: {}, the word sooner by {:?} ms (least, middle, \
         most); broken without one: {no_word:?}; an untrue word and nothing broken: {word_alone}",
        sooner.len(),
        [0, sooner.len() / 2, sooner.len().saturating_sub(1)].map(|at| sooner.get(at)),
    );
    let broken: Vec<String> = kinds
        .iter()
        .map(|(kind, seeds)| {
            format!(
                "{kind:?} in {}: {:?}",
                seeds.len(),
                &seeds[..seeds.len().min(12)]
            )
        })
        .collect();
    println!("  broken, by seed: {broken:?}");
    for (why, seeds) in &whys {
        println!(
            "  elected by {why:?} in {}: {:?}",
            seeds.len(),
            &seeds[..seeds.len().min(12)]
        );
    }
    println!("  allowed: {allowed:?}");
    println!("  stood still at the end, by seed: {still:?}");
    assert!(kinds.is_empty(), "a promise is broken: {broken:?}");
    assert!(
        words.is_empty(),
        "an untrue word was acted on: {:?}",
        counts(&words)
    );
    still.retain(|why, _| !why.explained());
    assert!(still.is_empty(), "a cluster stands still: {still:?}");
}

/// The mechanism of work item 908 against each row, with one part taken out at a time.
#[test]
fn head_0_nothing_none() {
    search_of("parts 0_nothing, none", NONE, 0, 1_000);
}

#[test]
fn head_0_nothing_late() {
    search_of(
        "parts 0_nothing, late",
        Faults { late: true, ..NONE },
        0,
        1_000,
    );
}

#[test]
fn head_0_nothing_lost() {
    search_of(
        "parts 0_nothing, lost",
        Faults {
            losses: true,
            ..NONE
        },
        0,
        1_000,
    );
}

#[test]
fn head_0_nothing_lost_late() {
    search_of(
        "parts 0_nothing, lost_late",
        Faults {
            losses: true,
            late: true,
            ..NONE
        },
        0,
        1_000,
    );
}

#[test]
fn head_0_nothing_replays() {
    search_of(
        "parts 0_nothing, replays",
        Faults {
            replays: true,
            ..NONE
        },
        0,
        1_000,
    );
}

#[test]
fn head_0_nothing_all() {
    search_of(
        "parts 0_nothing, all",
        Faults {
            losses: true,
            late: true,
            replays: true,
            ..NONE
        },
        0,
        1_000,
    );
}

#[test]
fn head_1_all_none() {
    search_of("parts 1_all, none", NONE, 31, 1_000);
}

#[test]
fn head_1_all_late() {
    search_of(
        "parts 1_all, late",
        Faults { late: true, ..NONE },
        31,
        1_000,
    );
}

#[test]
fn head_1_all_lost() {
    search_of(
        "parts 1_all, lost",
        Faults {
            losses: true,
            ..NONE
        },
        31,
        1_000,
    );
}

#[test]
fn head_1_all_lost_late() {
    search_of(
        "parts 1_all, lost_late",
        Faults {
            losses: true,
            late: true,
            ..NONE
        },
        31,
        1_000,
    );
}

#[test]
fn head_1_all_replays() {
    search_of(
        "parts 1_all, replays",
        Faults {
            replays: true,
            ..NONE
        },
        31,
        1_000,
    );
}

#[test]
fn head_1_all_all() {
    search_of(
        "parts 1_all, all",
        Faults {
            losses: true,
            late: true,
            replays: true,
            ..NONE
        },
        31,
        1_000,
    );
}

#[test]
fn head_2_address_alone_none() {
    search_of("parts 2_address_alone, none", NONE, 1, 1_000);
}

#[test]
fn head_2_address_alone_late() {
    search_of(
        "parts 2_address_alone, late",
        Faults { late: true, ..NONE },
        1,
        1_000,
    );
}

#[test]
fn head_2_address_alone_lost() {
    search_of(
        "parts 2_address_alone, lost",
        Faults {
            losses: true,
            ..NONE
        },
        1,
        1_000,
    );
}

#[test]
fn head_2_address_alone_lost_late() {
    search_of(
        "parts 2_address_alone, lost_late",
        Faults {
            losses: true,
            late: true,
            ..NONE
        },
        1,
        1_000,
    );
}

#[test]
fn head_2_address_alone_replays() {
    search_of(
        "parts 2_address_alone, replays",
        Faults {
            replays: true,
            ..NONE
        },
        1,
        1_000,
    );
}

#[test]
fn head_2_address_alone_all() {
    search_of(
        "parts 2_address_alone, all",
        Faults {
            losses: true,
            late: true,
            replays: true,
            ..NONE
        },
        1,
        1_000,
    );
}

#[test]
fn head_3_no_fresh_none() {
    search_of("parts 3_no_fresh, none", NONE, 29, 1_000);
}

#[test]
fn head_3_no_fresh_late() {
    search_of(
        "parts 3_no_fresh, late",
        Faults { late: true, ..NONE },
        29,
        1_000,
    );
}

#[test]
fn head_3_no_fresh_lost() {
    search_of(
        "parts 3_no_fresh, lost",
        Faults {
            losses: true,
            ..NONE
        },
        29,
        1_000,
    );
}

#[test]
fn head_3_no_fresh_lost_late() {
    search_of(
        "parts 3_no_fresh, lost_late",
        Faults {
            losses: true,
            late: true,
            ..NONE
        },
        29,
        1_000,
    );
}

#[test]
fn head_3_no_fresh_replays() {
    search_of(
        "parts 3_no_fresh, replays",
        Faults {
            replays: true,
            ..NONE
        },
        29,
        1_000,
    );
}

#[test]
fn head_3_no_fresh_all() {
    search_of(
        "parts 3_no_fresh, all",
        Faults {
            losses: true,
            late: true,
            replays: true,
            ..NONE
        },
        29,
        1_000,
    );
}

#[test]
fn head_4_no_runs_none() {
    search_of("parts 4_no_runs, none", NONE, 27, 1_000);
}

#[test]
fn head_4_no_runs_late() {
    search_of(
        "parts 4_no_runs, late",
        Faults { late: true, ..NONE },
        27,
        1_000,
    );
}

#[test]
fn head_4_no_runs_lost() {
    search_of(
        "parts 4_no_runs, lost",
        Faults {
            losses: true,
            ..NONE
        },
        27,
        1_000,
    );
}

#[test]
fn head_4_no_runs_lost_late() {
    search_of(
        "parts 4_no_runs, lost_late",
        Faults {
            losses: true,
            late: true,
            ..NONE
        },
        27,
        1_000,
    );
}

#[test]
fn head_4_no_runs_replays() {
    search_of(
        "parts 4_no_runs, replays",
        Faults {
            replays: true,
            ..NONE
        },
        27,
        1_000,
    );
}

#[test]
fn head_4_no_runs_all() {
    search_of(
        "parts 4_no_runs, all",
        Faults {
            losses: true,
            late: true,
            replays: true,
            ..NONE
        },
        27,
        1_000,
    );
}

#[test]
fn head_5_no_rounds_none() {
    search_of("parts 5_no_rounds, none", NONE, 23, 1_000);
}

#[test]
fn head_5_no_rounds_late() {
    search_of(
        "parts 5_no_rounds, late",
        Faults { late: true, ..NONE },
        23,
        1_000,
    );
}

#[test]
fn head_5_no_rounds_lost() {
    search_of(
        "parts 5_no_rounds, lost",
        Faults {
            losses: true,
            ..NONE
        },
        23,
        1_000,
    );
}

#[test]
fn head_5_no_rounds_lost_late() {
    search_of(
        "parts 5_no_rounds, lost_late",
        Faults {
            losses: true,
            late: true,
            ..NONE
        },
        23,
        1_000,
    );
}

#[test]
fn head_5_no_rounds_replays() {
    search_of(
        "parts 5_no_rounds, replays",
        Faults {
            replays: true,
            ..NONE
        },
        23,
        1_000,
    );
}

#[test]
fn head_5_no_rounds_all() {
    search_of(
        "parts 5_no_rounds, all",
        Faults {
            losses: true,
            late: true,
            replays: true,
            ..NONE
        },
        23,
        1_000,
    );
}

#[test]
fn head_6_no_replay_none() {
    search_of("parts 6_no_replay, none", NONE, 15, 1_000);
}

#[test]
fn head_6_no_replay_late() {
    search_of(
        "parts 6_no_replay, late",
        Faults { late: true, ..NONE },
        15,
        1_000,
    );
}

#[test]
fn head_6_no_replay_lost() {
    search_of(
        "parts 6_no_replay, lost",
        Faults {
            losses: true,
            ..NONE
        },
        15,
        1_000,
    );
}

#[test]
fn head_6_no_replay_lost_late() {
    search_of(
        "parts 6_no_replay, lost_late",
        Faults {
            losses: true,
            late: true,
            ..NONE
        },
        15,
        1_000,
    );
}

#[test]
fn head_6_no_replay_replays() {
    search_of(
        "parts 6_no_replay, replays",
        Faults {
            replays: true,
            ..NONE
        },
        15,
        1_000,
    );
}

#[test]
fn head_6_no_replay_all() {
    search_of(
        "parts 6_no_replay, all",
        Faults {
            losses: true,
            late: true,
            replays: true,
            ..NONE
        },
        15,
        1_000,
    );
}

/// Diagnosis, not for the tree.
#[test]
#[ignore = "a diagnosis"]
fn zz_read_the_unknown() {
    for (seed, late) in [(17, false)] {
        let faults = Faults {
            losses: true,
            late,
            ..NONE
        };
        let mut hunt = Hunt::new(seed, faults);
        let still = hunt.hunt();
        println!("#### seed {seed} late {late}: {still:?}; {:?}", hunt.why());
        for finding in hunt.p.findings().iter().take(4) {
            println!("  finding {finding:?}");
        }
        let long = true;
        if long || hunt.why().is_some_and(|it| it.0 == Why::Unknown) {
            for what in &hunt.moves {
                println!("    {what}");
            }
            for what in hunt.led.iter().rev().take(40).rev() {
                println!("    led: {what}");
            }
            for &id in &hunt.ids {
                println!("    {id}: {:?}", hunt.c.record_of_terms(id));
            }
            println!("    {:#?}", hunt.members());
            for &id in &hunt.ids {
                println!("    {id}: {:?}", hunt.c.counts(id));
            }
        }
    }
}
