//! Consensus messages that arrive long after they were sent, past a start or a loss of
//! the member that sent them or of the one that reads them (`spec/cluster.md`, "A member
//! that lost its log"; work items 908 and 913; CLAUDE.md, invariant 1), in the in-memory
//! cluster.
//!
//! The first tests show that each move the cluster offers is made: a late message
//! outlives its sender's run and its reader's, and a replay outlives the run that
//! started it. The scenes after them are schedules that readers and a search found. Each
//! holds the two promises of [`promises`]: while a voter that holds a committed entry
//! keeps its log, no other entry is written there, and while a voter that stored a term
//! keeps its directory, that term has one leader and no voter votes twice in it. A scene
//! is made over many seeds, and a test fails as well where too few seeds reach it, so a
//! scene that no longer comes about does not pass.
//!
//! The replay of a deposed leader is work item 912's, in `deposed_replay.rs`.

mod elected_cluster;

use std::collections::BTreeMap;

use cavalry_proto::cluster::{Message, Stream};
use cavalry_raft::memory::{Cluster, MAX_LATE};
use cavalry_raft::{ElectionState, Role};
use elected_cluster::promises::{Kind, Promises};
use elected_cluster::settled;

/// A cluster and the check of its promises, stepped together.
struct World {
    c: Cluster,
    p: Promises,
    ids: Vec<i32>,
    /// Whether what a scene made late arrives. The control of each scene loses it, with
    /// every other step the same.
    late: bool,
}

impl World {
    fn new(seed: u64, members: i32, late: bool) -> Self {
        let ids: Vec<i32> = (0..members).collect();
        let c = Cluster::with_election(&ids, seed).expect("the members");
        let p = Promises::new(&c, &ids);
        Self { c, p, ids, late }
    }

    fn run(&mut self, ms: u64) {
        for _ in 0..ms {
            self.p.step(&mut self.c);
        }
    }

    /// Steps until `done`, for at most `ms`. `None` where it does not come: the seed does
    /// not make the scene.
    fn until(&mut self, ms: u64, done: impl Fn(&Cluster) -> bool) -> Option<()> {
        for _ in 0..ms {
            if done(&self.c) {
                return Some(());
            }
            self.p.step(&mut self.c);
        }
        done(&self.c).then_some(())
    }

    fn settle(&mut self, ms: u64, of: &[i32]) -> Option<()> {
        self.until(ms, |c| settled(c, of))
    }

    /// Settled, and no member holds a vote floor.
    fn settle_whole(&mut self, ms: u64) -> Option<()> {
        let ids = self.ids.clone();
        self.until(ms, |c| {
            settled(c, &ids) && ids.iter().all(|&id| c.member(id).unwrap().vote_floor() < 0)
        })
    }

    /// Offers `count` entries that name `tag`, one in each step, and runs on for `after`.
    /// Returns the position after the last that was taken.
    fn offer(&mut self, tag: &str, count: u32, after: u64) -> i64 {
        let mut end = 0;
        for n in 0..count {
            if let Ok(position) = self.c.offer(format!("{tag} {n:03}").as_bytes()) {
                end = position;
            }
            self.run(1);
        }
        self.run(after);
        end
    }

    fn wipe(&mut self, member: i32) {
        self.p.wipe(&mut self.c, member);
    }

    fn others(&self, than: &[i32]) -> Vec<i32> {
        let rest = self.ids.iter().copied();
        rest.filter(|id| !than.contains(id)).collect()
    }

    /// Makes what the stream holds late and keeps the last message that `is` says.
    fn late_only(&mut self, from: i32, to: i32, is: impl Fn(&Message<'_>) -> bool) -> Option<()> {
        self.c.make_late(from, to, MAX_LATE);
        let found = self
            .c
            .late_messages()
            .map(|(_, _, bytes)| Message::parse(Stream::Consensus, bytes).is_ok_and(|it| is(&it)))
            .collect::<Vec<_>>();
        let last = found.iter().rposition(|&found| found);
        for place in (0..found.len()).rev().filter(|&place| Some(place) != last) {
            self.c.drop_late(place);
        }
        last.map(|_| ())
    }

    /// The first late message arrives and is read, or is lost in the control.
    fn arrives(&mut self) {
        self.first_arrives(self.late);
    }

    fn first_arrives(&mut self, arrives: bool) {
        let went = if arrives {
            self.c.deliver_late(0)
        } else {
            self.c.drop_late(0)
        };
        assert!(went, "a late message");
        self.run(1);
    }

    /// Waits for a leader among `of` whose election closed, and has it commit enough
    /// other entries to reach past what was committed before.
    fn others_go_on(&mut self, of: &[i32], ms: u64) {
        if self
            .until(ms, |c| of.iter().any(|&id| closed_leader(c, id)))
            .is_some()
        {
            self.offer("other", 60, 1_000);
        }
    }
}

fn state(c: &Cluster, id: i32) -> ElectionState {
    c.election_state(id).expect("a member")
}

fn leads(c: &Cluster, id: i32) -> bool {
    c.role(id) == Some(Role::Leader)
}

fn closed_leader(c: &Cluster, id: i32) -> bool {
    leads(c, id) && state(c, id) == ElectionState::Closed
}

fn term(c: &Cluster, id: i32) -> i64 {
    c.member(id).expect("a member").leadership_term_id()
}

fn stored(c: &Cluster, id: i32) -> i64 {
    c.record_of_terms(id).expect("a member").1
}

fn held(c: &Cluster, id: i32) -> i64 {
    c.append_position(id).expect("a member")
}

fn told(c: &Cluster, id: i32) -> i64 {
    c.commit_position(id).expect("a member")
}

/// How many seeds made a scene, and in how many of them each kind of promise was the
/// first broken.
#[derive(Default)]
struct Count {
    made: u32,
    /// In how many a loss was followed by an election while an entry was protected.
    at_stake: u32,
    kinds: BTreeMap<Kind, u32>,
    first: Option<String>,
}

impl Count {
    fn broken(&self) -> u32 {
        self.kinds.values().sum()
    }
}

fn count(seeds: u64, scene: impl Fn(u64) -> Option<World>) -> Count {
    let mut all = Count::default();
    for seed in 1..=seeds {
        let Some(world) = scene(seed) else { continue };
        all.made += 1;
        all.at_stake += u32::from(world.p.at_stake() > 0);
        let Some(finding) = world.p.broken() else {
            continue;
        };
        *all.kinds.entry(finding.kind).or_default() += 1;
        all.first
            .get_or_insert_with(|| format!("seed {seed}: {finding:?}"));
    }
    all
}

/// Makes `scene` over `seeds`, without its late message and with it, and holds the
/// promises in each that came about, at least `least` of them.
fn hold(what: &str, seeds: u64, least: u32, scene: impl Fn(u64, bool) -> Option<World>) {
    for late in [false, true] {
        let how = if late { "arrives" } else { "is lost" };
        let all = count(seeds, |seed| scene(seed, late));
        println!(
            "{what} {how}: made {} of {seeds}, {} with something to lose; the first promise \
             broken: {:?}",
            all.made, all.at_stake, all.kinds
        );
        assert!(
            all.made >= least,
            "{what} {how}: only {} of {seeds} seeds make the scene",
            all.made
        );
        assert!(
            all.first.is_none(),
            "{what} {how}: a promise is broken in {} of {}; {}",
            all.broken(),
            all.made,
            all.first.unwrap_or_default()
        );
    }
}

// The moves.

/// Three members that settled, the leader and the two others.
fn three(seed: u64, late: bool) -> Option<(World, i32, [i32; 2])> {
    let mut w = World::new(seed, 3, late);
    w.settle(5_000, &[0, 1, 2])?;
    w.offer("early", 10, 1_000);
    let leader = w.c.leader()?;
    let others = w.others(&[leader]);
    Some((w, leader, [others[0], others[1]]))
}

#[test]
fn a_late_message_outlives_its_senders_run_and_its_readers() {
    let (mut w, leader, [follower, _]) = three(1, true).expect("three members");
    w.c.hold_stream(follower, leader);
    w.offer("more", 5, 20);
    let kept = w.c.held_stream_count(follower, leader);
    assert!(kept >= 3);
    assert_eq!(
        w.c.make_late(follower, leader, 2),
        2,
        "the last two of {kept}"
    );
    assert_eq!(w.c.held_stream_count(follower, leader), 0);
    let late = |w: &World| {
        let messages = w.c.late_messages();
        messages
            .map(|(from, to, bytes)| (from, to, bytes.to_vec()))
            .collect::<Vec<_>>()
    };
    let before = late(&w);
    assert!(
        before
            .iter()
            .all(|&(from, to, _)| (from, to) == (follower, leader))
    );
    w.wipe(follower);
    w.wipe(leader);
    w.c.restart(leader);
    w.run(5_000);
    assert_eq!(
        late(&w),
        before,
        "no start and no loss takes a late message"
    );
    assert!(w.c.drop_late(1));
    assert!(!w.c.drop_late(1));
    // The next step's own messages are in flight already, so the count rises by the one.
    let in_flight = w.c.in_flight();
    assert!(w.c.deliver_late(0));
    assert_eq!(w.c.in_flight(), in_flight + 1);
    assert!(!w.c.deliver_late(0), "none is left");
}

/// A stream that is held when its sender starts again keeps what the earlier run wrote:
/// that run's messages can become late, where a release sends only the present run's.
#[test]
fn what_a_stopped_run_wrote_can_become_late() {
    let (mut w, leader, [follower, _]) = three(1, true).expect("three members");
    w.c.hold_stream(follower, leader);
    w.offer("more", 5, 20);
    let kept = w.c.held_stream_count(follower, leader);
    w.wipe(follower);
    assert_eq!(
        w.c.held_stream_count(follower, leader),
        0,
        "of its present run"
    );
    assert_eq!(w.c.make_late(follower, leader, usize::MAX), kept);
}

#[test]
fn no_more_messages_are_late_than_there_is_room_for() {
    let (mut w, leader, [follower, _]) = three(1, true).expect("three members");
    w.c.hold_stream(leader, follower);
    w.run(1);
    w.until(600_000, |c| {
        let _ = c.leader();
        c.held_stream_count(leader, follower) > MAX_LATE
    })
    .expect("more than the bound");
    assert_eq!(w.c.make_late(leader, follower, usize::MAX), MAX_LATE);
    w.c.hold_stream(leader, follower);
    w.run(2_000);
    assert_eq!(w.c.make_late(leader, follower, usize::MAX), 0, "no room");
    assert_eq!(w.c.late_messages().count(), MAX_LATE);
}

/// A leader starts a replay to a member that stops before it arrives, and then itself
/// starts again or loses its log. Its replay stays on offer with the log as it was, and
/// reaches the member's next subscription, if the test asked for that.
#[test]
fn a_replay_outlives_the_run_that_started_it_where_a_test_asks() {
    for (stays, lost) in [(true, true), (true, false), (false, true), (false, false)] {
        let (mut w, leader, [late, other]) = three(1, true).expect("three members");
        w.c.keep_replays_on_offer(stays);
        w.c.keep_replays_of_a_stopped_run(stays);
        w.c.halt(late);
        w.offer("more", 10, 100);
        w.c.restart(late);
        w.until(20_000, |c| c.replays_on_offer(leader, late) > 0)
            .expect("a catch-up replay");
        w.c.halt(late);
        if lost {
            w.wipe(leader);
        } else {
            w.c.restart(leader);
        }
        assert_eq!(w.c.replays_on_offer(leader, late), usize::from(stays));
        // A second replay, of the other member's, comes second unless a test says so.
        w.c.offer_replays_first(other, late);
        w.run(4_900);
        assert_eq!(w.c.replays_on_offer(leader, late), usize::from(stays));
        w.run(200);
        assert_eq!(
            w.c.replays_on_offer(leader, late),
            0,
            "the replay connect timeout"
        );
    }
}

// One log is lost, of three.

/// A follower's canvass position from before it held the entries reaches the leader that
/// lost its log, and the follower, which kept its own, is stopped.
fn short_report(seed: u64, late: bool) -> Option<World> {
    let (mut w, l, [h, b]) = three(seed, late)?;
    let short = held(&w.c, h);
    w.c.hold_stream(h, l);
    w.c.restart(h);
    w.run(20);
    w.late_only(
        h,
        l,
        |it| matches!(it, Message::CanvassPosition { log_position, .. } if *log_position == short),
    )?;
    w.settle(90_000, &[0, 1, 2])?;
    if w.c.leader() != Some(l) {
        return None;
    }
    w.c.cut(b);
    let end = w.offer("kept", 20, 500);
    if told(&w.c, l) < end || held(&w.c, h) < end {
        return None;
    }
    w.c.cut(h);
    w.wipe(l);
    w.c.heal(b);
    w.run(500);
    w.arrives();
    w.others_go_on(&[l, b], 120_000);
    Some(w)
}

/// The same with a canvass position of an empty log, to both others, from the cluster's
/// first moments. The third never held a byte.
fn empty_report(seed: u64, late: bool) -> Option<World> {
    let mut w = World::new(seed, 3, late);
    let h = i32::try_from(seed % 3).expect("a member");
    let (l, b) = ((h + 1) % 3, (h + 2) % 3);
    w.c.hold_stream(h, l);
    w.c.hold_stream(h, b);
    w.run(20);
    if w.c.make_late(h, l, 1) + w.c.make_late(h, b, 1) != 2 {
        return None;
    }
    w.until(5_000, |c| c.leader().is_some())?;
    w.c.cut(b);
    if held(&w.c, b) != 0 {
        return None;
    }
    w.settle(20_000, &[h, l])?;
    let end = w.offer("kept", 20, 500);
    if told(&w.c, h) < end {
        return None;
    }
    w.c.cut(h);
    w.wipe(l);
    w.c.restart(b);
    w.c.heal(b);
    w.run(500);
    w.arrives();
    w.arrives();
    w.others_go_on(&[l, b], 120_000);
    Some(w)
}

#[test]
fn one_log_of_three_lost_and_a_late_report_of_a_shorter_log() {
    hold("a late report of a shorter log", 40, 20, short_report);
}

#[test]
fn one_log_of_three_lost_and_a_late_report_of_an_empty_log() {
    hold("a late report of an empty log", 40, 20, empty_report);
}

// Two logs are lost, one after the other, of three.

/// The vote that a member's lost run cast for a candidate's lost run reaches the
/// candidate's next run, which stands in the same term. The leader that committed is
/// stopped and keeps everything, and the voter has not been told of the commit.
fn old_vote(seed: u64, late: bool) -> Option<World> {
    let (mut w, l, o) = three(seed, late)?;
    w.c.cut(l);
    let stands = |c: &Cluster| {
        let mut of = o.iter().copied();
        of.find(|&id| state(c, id) == ElectionState::CandidateBallot)
    };
    w.until(60_000, |c| stands(c).is_some())?;
    let x = stands(&w.c)?;
    let b = w.others(&[l, x])[0];
    w.c.hold_stream(b, x);
    let old = stored(&w.c, x) + 1;
    let cast = |c: &Cluster| {
        let mut votes = c.votes_cast().iter();
        votes.any(|it| (it.voter, it.candidate, it.term) == (b, x, old))
    };
    w.until(20_000, |c| cast(c) || leads(c, b) || stored(c, b) > old)?;
    if !cast(&w.c) || leads(&w.c, x) || w.c.make_late(b, x, 2) != 2 {
        return None;
    }
    let is = |w: &World, place: usize, vote: bool| {
        let (_, _, bytes) = w.c.late_messages().nth(place).expect("two are late");
        match Message::parse(Stream::Consensus, bytes) {
            Ok(Message::CanvassPosition { .. }) => !vote,
            Ok(Message::Vote { vote: given, .. }) => vote && given,
            _ => false,
        }
    };
    if !is(&w, 0, false) || !is(&w, 1, true) {
        return None;
    }
    w.wipe(x);
    w.run(1);
    w.wipe(b);
    w.c.heal(l);
    w.settle_whole(60_000)?;
    if w.c.leader() != Some(l) || term(&w.c, l) != old - 1 {
        return None;
    }
    w.offer("both", 3, 1_000);
    w.c.cut(x);
    w.c.hold_stream(l, b);
    let end = w.offer("kept", 10, 0);
    w.until(2_000, |c| told(c, l) >= end)?;
    w.c.cut(l);
    w.run(5);
    if told(&w.c, b) >= end {
        return None;
    }
    w.until(30_000, |c| state(c, x) == ElectionState::Canvass)?;
    // X does not stand without it, so the control has it too and loses the vote alone.
    w.first_arrives(true);
    w.until(30_000, |c| state(c, x) == ElectionState::CandidateBallot)?;
    if stored(&w.c, x) != old {
        return None;
    }
    w.arrives();
    w.run(5);
    w.c.make_late(l, b, 0);
    w.c.heal(x);
    w.others_go_on(&[x, b], 60_000);
    Some(w)
}

/// A report of a log that its sender lost reaches the leader of a term led again, whose
/// own log was lost as well. It is the member's append position, or the canvass position
/// it sent after.
fn old_report(seed: u64, late: bool, canvass: bool) -> Option<World> {
    let (mut w, k, o) = three(seed, late)?;
    w.c.cut(k);
    w.settle(60_000, &o)?;
    // Terms rise by a ballot each, until one of them leads two above what K stored.
    for _ in 0..4 {
        let highest = o
            .iter()
            .filter(|&&id| leads(&w.c, id))
            .map(|&id| term(&w.c, id))
            .max();
        if highest.is_some_and(|highest| highest >= stored(&w.c, k) + 2) {
            break;
        }
        w.c.cut_between(o[0], o[1]);
        w.until(30_000, |c| {
            o.iter().all(|&id| state(c, id) == ElectionState::Canvass)
        })?;
        w.c.heal_between(o[0], o[1]);
        w.settle(60_000, &o)?;
    }
    let a = o.into_iter().find(|&id| leads(&w.c, id))?;
    let b = w.others(&[k, a])[0];
    let t = term(&w.c, a);
    if t != stored(&w.c, k) + 2 {
        return None;
    }
    w.run(500);
    let before = told(&w.c, a);
    w.c.hold_stream(b, a);
    let end = w.offer("lost", 40, 0);
    w.until(1_000, |c| held(c, b) == end)?;
    w.run(3);
    if told(&w.c, a) > before {
        return None;
    }
    if canvass {
        w.c.make_late(b, a, 0);
        w.c.hold_stream(b, a);
        w.wipe(a);
        w.until(30_000, |c| state(c, b) == ElectionState::Canvass)?;
        w.run(150);
        w.late_only(b, a, |it| {
            matches!(it, Message::CanvassPosition { log_position, log_leadership_term_id, .. }
                if (*log_position, *log_leadership_term_id) == (end, t))
        })?;
    } else {
        w.late_only(
            b,
            a,
            |it| matches!(it, Message::AppendPosition { log_position, .. } if *log_position == end),
        )?;
        w.wipe(a);
        w.run(1);
    }
    w.wipe(b);
    w.c.heal(k);
    w.settle_whole(60_000)?;
    if w.c.leader() != Some(k) || term(&w.c, k) != t - 1 {
        return None;
    }
    w.offer("both", 2, 1_000);
    w.c.cut(k);
    w.until(60_000, |c| {
        closed_leader(c, a) && state(c, b) == ElectionState::Closed
    })?;
    if term(&w.c, a) != t {
        return None;
    }
    w.run(500);
    w.c.cut(b);
    for n in 0..200 {
        if held(&w.c, a) >= end {
            break;
        }
        let _ = w.c.offer(format!("alone {n:03}").as_bytes());
        w.run(2);
    }
    if held(&w.c, a) < end || told(&w.c, a) >= end || !leads(&w.c, a) {
        return None;
    }
    w.arrives();
    w.run(3);
    w.c.cut(a);
    w.c.heal(k);
    w.c.heal(b);
    w.others_go_on(&[k, b], 90_000);
    Some(w)
}

#[test]
fn two_logs_of_three_lost_and_the_late_vote_of_a_lost_run() {
    hold("the late vote of a lost run", 60, 15, old_vote);
}

#[test]
fn two_logs_of_three_lost_and_the_late_append_position_of_a_lost_run() {
    hold(
        "the late append position of a lost run",
        60,
        15,
        |seed, late| old_report(seed, late, false),
    );
}

#[test]
fn two_logs_of_three_lost_and_the_late_canvass_position_of_a_lost_run() {
    hold(
        "the late canvass position of a lost run",
        60,
        15,
        |seed, late| old_report(seed, late, true),
    );
}

// Three logs are lost, one after the other, of five.

/// A new leadership term of a leader that lost its log reaches a follower that recorded
/// lower terms since and acknowledged an entry in them.
fn late_term(seed: u64, late: bool) -> Option<World> {
    let mut w = World::new(seed, 5, late);
    w.settle(5_000, &[0, 1, 2, 3, 4])?;
    w.offer("early", 10, 1_000);
    let m = w.c.leader()?;
    let (t0, l) = (term(&w.c, m), (m + 1) % 5);
    let o = w.others(&[l, m]);
    w.c.cut(m);
    // The three lead a term at least three above the one that all hold. L hears them by
    // what they hold back and is heard by nobody.
    for &id in &o {
        w.c.cut_one_way(id, l);
    }
    w.c.cut_between(o[2], o[0]);
    w.c.cut_between(o[2], o[1]);
    w.until(200_000, |c| stored(c, o[0]) >= t0 + 2)?;
    w.c.heal_between(o[2], o[0]);
    w.c.heal_between(o[2], o[1]);
    let high = |c: &Cluster| {
        let mut of = o.iter().copied();
        of.find(|&id| closed_leader(c, id) && term(c, id) >= t0 + 3)
    };
    w.until(120_000, |c| high(c).is_some())?;
    let a = high(&w.c)?;
    let t5 = term(&w.c, a);
    w.c.hold_stream(a, l);
    w.run(1_500);
    w.late_only(a, l, |it| matches!(it, Message::NewLeadershipTerm { .. }))?;
    for &id in &o {
        w.wipe(id);
        w.run(1);
    }
    for &id in &o {
        w.c.heal_between(id, l);
    }
    w.c.heal(m);
    w.until(120_000, |c| {
        leads(c, m)
            && !matches!(
                state(c, l),
                ElectionState::Init
                    | ElectionState::Canvass
                    | ElectionState::Nominate
                    | ElectionState::CandidateBallot
                    | ElectionState::FollowerBallot
                    | ElectionState::FollowerLogReplication
            )
    })?;
    w.c.hold_stream(m, l);
    w.settle_whole(9_000)?;
    let (r, p, q) = (o[0], o[1], o[2]);
    for id in [p, q] {
        w.c.cut(id);
        w.c.restart(id);
    }
    let end = w.offer("kept", 10, 100);
    if told(&w.c, m) < end || term(&w.c, m) >= t5 || held(&w.c, l) < end {
        return None;
    }
    w.c.cut(m);
    w.c.cut(r);
    w.c.make_late(m, l, 0);
    w.until(30_000, |c| state(c, l) == ElectionState::Canvass)?;
    w.arrives();
    w.run(3);
    w.c.heal(p);
    w.c.heal(q);
    w.others_go_on(&[l, p, q], 120_000);
    Some(w)
}

/// A commit position of a term that is led twice reaches a follower of the second
/// leadership, which calls entries committed that only it and its leader hold.
fn late_commit(seed: u64, late: bool) -> Option<World> {
    let mut w = World::new(seed, 5, late);
    let all = [0, 1, 2, 3, 4];
    w.settle(5_000, &all)?;
    w.offer("early", 10, 1_000);
    let d = w.c.leader()?;
    let (t0, e) = (term(&w.c, d), (d + 1) % 5);
    let o = w.others(&[d, e]);
    w.c.cut(d);
    w.c.cut(e);
    let leader = |c: &Cluster| o.iter().copied().find(|&id| closed_leader(c, id));
    let mut a = -1;
    for _ in 0..4 {
        w.until(60_000, |c| leader(c).is_some())?;
        a = leader(&w.c)?;
        if term(&w.c, a) >= t0 + 2 {
            break;
        }
        w.c.cut(a);
        w.until(30_000, |c| !leads(c, a))?;
        w.run(1_000);
        w.c.heal(a);
    }
    let t = term(&w.c, a);
    if t != t0 + 2 || !leads(&w.c, a) {
        return None;
    }
    let end = w.offer("lost", 60, 500);
    w.c.hold_stream(a, e);
    w.run(500);
    w.late_only(a, e, |it| matches!(it, Message::CommitPosition { .. }))?;
    for &id in &o {
        w.wipe(id);
        w.run(1);
    }
    w.c.heal(d);
    w.c.heal(e);
    w.settle_whole(120_000)?;
    let was = w.c.leader()?;
    if term(&w.c, was) != t - 1 || was == e {
        return None;
    }
    w.c.cut(was);
    let rest = w.others(&[was]);
    w.until(60_000, |c| {
        settled(c, &rest) && rest.iter().any(|&id| leads(c, id))
    })?;
    if !leads(&w.c, a) || term(&w.c, a) != t {
        return None;
    }
    w.run(500);
    let apart = w.others(&[was, a, e]);
    for &id in &apart {
        w.c.cut(id);
    }
    w.offer("alone", 10, 100);
    if held(&w.c, e) != held(&w.c, a) || held(&w.c, e) > end || told(&w.c, a) >= held(&w.c, a) {
        return None;
    }
    w.arrives();
    w.run(3);
    w.c.cut(a);
    w.c.cut(e);
    for &id in &apart {
        w.c.heal(id);
    }
    w.c.heal(was);
    w.others_go_on(&w.others(&[a, e]), 120_000);
    Some(w)
}

#[test]
fn three_logs_of_five_lost_and_the_late_new_leadership_term_of_a_lost_run() {
    hold(
        "the late new leadership term of a lost run",
        60,
        8,
        late_term,
    );
}

#[test]
fn three_logs_of_five_lost_and_the_late_commit_position_of_a_lost_run() {
    hold(
        "the late commit position of a lost run",
        200,
        8,
        late_commit,
    );
}

// Two strings in use, one mark apart. No message is late.

/// The leader is a standby in the string that the two others start with, and a third
/// member that is behind has started with it already. The leader commits with the other,
/// which loses its log, starts with `string` and hears nothing of the leader.
fn mark(seed: u64, older: bool) -> Option<World> {
    let (mut w, l, [one, two]) = three(seed, true)?;
    w.c.restart_with(two, &[l]).expect("two voters are left");
    w.settle(30_000, &[0, 1, 2])?;
    if w.c.leader() != Some(l) {
        return None;
    }
    w.c.cut(two);
    let end = w.offer("kept", 10, 0);
    w.until(2_000, |c| told(c, l) >= end)?;
    w.wipe(one);
    let string: &[i32] = if older { &[] } else { &[l] };
    w.c.restart_with(one, string).expect("two voters are left");
    if held(&w.c, two) >= end {
        return None;
    }
    w.c.cut(l);
    w.c.heal(two);
    w.others_go_on(&[one, two], 60_000);
    Some(w)
}

/// Whether the leader that was cut off is the only member that holds the entries it
/// committed, and another committed others in their place.
fn written_over(w: &World) -> bool {
    let holds = |id: i32, what: &[u8]| {
        let log = w.c.log(id);
        log.windows(what.len()).any(|it| it == what)
    };
    let kept: Vec<i32> = w
        .ids
        .iter()
        .copied()
        .filter(|&id| holds(id, b"kept 000"))
        .collect();
    kept.len() == 1
        && w.ids
            .iter()
            .any(|&id| holds(id, b"other 000") && !kept.contains(&id))
}

/// What the operator of a changed mark is asked to keep to, and why (`spec/cluster.md`,
/// "Changing a standby's mark"). No message carries a members string, so a voter that
/// lost its log asks the voters of its own string and no others. Started with the new
/// string while the running leader is a standby in it, it does not ask the leader, and
/// what the two of them committed is written over. That is not promised, so this test
/// holds that it happens: a change that closes it changes this test. Started with the
/// older string it waits for the leader, and nothing is lost.
#[test]
fn a_voter_that_lost_its_log_while_a_mark_changes_asks_the_voters_of_its_own_string() {
    for (older, lost) in [(true, false), (false, true)] {
        let (mut made, mut over) = (0, 0);
        for seed in 1..=40 {
            let Some(w) = mark(seed, older) else { continue };
            made += 1;
            over += u32::from(written_over(&w));
        }
        println!("the older string {older}: made {made}, entries written over in {over}");
        assert!(made >= 20, "only {made} of 40 seeds make the scene");
        assert_eq!(
            over,
            if lost { made } else { 0 },
            "the older string {older}"
        );
    }
}
