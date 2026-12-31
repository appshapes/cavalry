//! Every move of the election and of the role, checked against `counters.toml`
//! (CLAUDE.md, invariant 4; ADR 0067, ADR 0081, ADR 0082, ADR 0086, ADR 0088, ADR 0201). One call into a core, a
//! duty cycle or
//! a message read, moves its election at most once and its role at most once. After
//! every call the test checks that each move it made is a `[[transition]]` of its
//! machine, `cluster_election` or `cluster_role`, and that a counter registered for it
//! rose, read through [`Counts::by_counter`], or through
//! [`Consensus::leader_recordings_stopped`], the one count that is not there. The paths below make every registered
//! transition of both machines, and the test fails on a row that none of them made, so
//! the registry and the core cannot drift apart in either direction.

mod common;

use std::collections::BTreeSet;
use std::fmt::Debug;

use cavalry_proto::cluster::Message;
use cavalry_raft::{Consensus, Counts, ElectionState, Role};
use cavalry_shm::counters::generated::COUNTERS;
use common::{Stub, append_position, at, canvass_position, hear_the_others, new_leadership_term};

/// The two machines a core moves.
const ELECTION: &str = "cluster_election";
const ROLE: &str = "cluster_role";

/// One `[[transition]]` row of a machine: from, to and counter.
type Row = (String, String, String);

/// The rows of `machine` in `counters.toml`, the file `just lint-counters` checks.
fn registered(machine: &str) -> Vec<Row> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../counters.toml");
    let text = std::fs::read_to_string(path).expect("counters.toml at the workspace root");
    let mut tables: Vec<Vec<(String, String)>> = Vec::new();
    let mut in_transition = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with("[[") {
            in_transition = line == "[[transition]]";
            if in_transition {
                tables.push(Vec::new());
            }
        } else if in_transition
            && let (Some(table), Some((key, value))) = (tables.last_mut(), line.split_once('='))
        {
            table.push((
                key.trim().to_owned(),
                value.trim().trim_matches('"').to_owned(),
            ));
        }
    }
    let field = |table: &[(String, String)], key: &str| {
        table
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
            .expect("every [[transition]] has machine, from, to and counter")
    };
    tables
        .iter()
        .filter(|table| field(table, "machine") == machine)
        .map(|table| {
            (
                field(table, "from"),
                field(table, "to"),
                field(table, "counter"),
            )
        })
        .collect()
}

/// The state's name in `counters.toml`: the variant, lower-cased, with an underscore
/// between words, as `just lint-counters` reads it.
fn name(state: impl Debug) -> String {
    let mut out = String::new();
    for (index, ch) in format!("{state:?}").chars().enumerate() {
        if ch.is_ascii_uppercase() {
            if index > 0 {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

/// What a core has counted: its counts, and its count of leaderships given up with its
/// recording stopped, which [`Counts`] does not hold (ADR 0201).
type Counted = (Counts, u64);

fn counted(core: &Consensus) -> Counted {
    (core.counts(), core.leader_recordings_stopped())
}

/// The value of the counter named `counter` among `counts`.
fn value((counts, recordings_stopped): Counted, counter: &str) -> u64 {
    if counter == "cluster.leader_recordings_stopped" {
        return recordings_stopped;
    }
    let def = COUNTERS
        .iter()
        .find(|def| def.name == counter)
        .unwrap_or_else(|| panic!("{counter} is a [[counter]] of counters.toml"));
    counts
        .by_counter()
        .iter()
        .find(|(id, _)| *id == def.id)
        .map(|&(_, value)| value)
        .unwrap_or_else(|| panic!("{counter} is one of the core's counts"))
}

/// One machine's registry, and the rows the calls so far have made.
struct Machine {
    name: &'static str,
    rows: Vec<Row>,
    made: BTreeSet<Row>,
}

impl Machine {
    fn new(name: &'static str) -> Self {
        let rows = registered(name);
        assert!(!rows.is_empty(), "{name} has transitions");
        Self {
            name,
            rows,
            made: BTreeSet::new(),
        }
    }

    /// Checks the move, if any, from the state named `from` to the one named `to`, with
    /// the counts before the call and after it.
    fn check(&mut self, from: String, to: String, counted: Counted, counts: Counted) {
        if from == to {
            return;
        }
        let machine = self.name;
        let rows: Vec<Row> = self
            .rows
            .iter()
            .filter(|row| row.0 == from && row.1 == to)
            .cloned()
            .collect();
        assert!(
            !rows.is_empty(),
            "{from} -> {to} is no [[transition]] of {machine} in counters.toml"
        );
        let mut rose = false;
        for row in rows {
            if value(counts, &row.2) > value(counted, &row.2) {
                rose = true;
                self.made.insert(row);
            }
        }
        assert!(
            rose,
            "{from} -> {to} of {machine} added one to none of its counters"
        );
    }

    /// The rows no call has made.
    fn unmade(&self) -> Vec<Row> {
        let rows: BTreeSet<Row> = self.rows.iter().cloned().collect();
        rows.difference(&self.made).cloned().collect()
    }
}

/// The registry of both machines, and the rows the calls so far have made.
struct Watch {
    election: Machine,
    role: Machine,
}

impl Watch {
    fn new() -> Self {
        Self {
            election: Machine::new(ELECTION),
            role: Machine::new(ROLE),
        }
    }

    /// Checks the moves, if any, that one call made from `before` to `core`'s state
    /// and role.
    fn check(&mut self, before: (ElectionState, Role, Counted), core: &Consensus) {
        let (state, role, earlier) = before;
        let counts = counted(core);
        self.election
            .check(name(state), name(core.election_state()), earlier, counts);
        self.role
            .check(name(role), name(core.role()), earlier, counts);
    }

    /// One duty cycle at `ms`, checked.
    fn work(&mut self, core: &mut Consensus, io: &mut Stub, ms: u64) {
        let before = (core.election_state(), core.role(), counted(core));
        core.do_work(at(ms), io).expect("no fault");
        self.check(before, core);
    }

    /// One message read at `ms`, checked. Before a new leadership term the core has
    /// heard every other member, as a member whose log is empty has in a cluster before
    /// it takes a leader ([`hear_the_others`]; ADR 0145); those reads move nothing.
    fn read(&mut self, core: &mut Consensus, io: &mut Stub, ms: u64, message: &Message<'_>) {
        if let Message::NewLeadershipTerm {
            leader_member_id, ..
        } = *message
        {
            hear_the_others(core, io, ms, leader_member_id);
        }
        let before = (core.election_state(), core.role(), counted(core));
        core.on_message(at(ms), message, io).expect("no fault");
        self.check(before, core);
    }
}

/// The leader's new leadership term to a member that reported term 0, as a member that
/// has followed the term and begun again reports it.
fn term_zero_again(log_position: i64) -> Message<'static> {
    Message::NewLeadershipTerm {
        log_leadership_term_id: 0,
        next_leadership_term_id: -1,
        next_term_base_log_position: -1,
        next_log_position: -1,
        leadership_term_id: 0,
        term_base_log_position: 0,
        log_position,
        leader_recording_id: 5,
        timestamp: 1_700_000_000_000,
        leader_member_id: 0,
        log_session_id: 77,
        app_version: 0,
        is_startup: true,
        commit_position: 0,
    }
}

/// A follower of `[0, 1, 2]` with id 2, taken from init to follower log await by the
/// leader's term at position 0, from `ms` on; returns the next millisecond.
fn to_follower_log_await(
    watch: &mut Watch,
    follower: &mut Consensus,
    io: &mut Stub,
    ms: u64,
    term: &Message<'_>,
) -> u64 {
    watch.work(follower, io, ms);
    assert_eq!(follower.election_state(), ElectionState::Canvass);
    // `Watch::read` has it hear the other members first.
    watch.read(follower, io, ms + 1, term);
    watch.work(follower, io, ms + 2);
    watch.work(follower, io, ms + 3);
    assert_eq!(follower.election_state(), ElectionState::FollowerLogAwait);
    ms + 4
}

/// A member of `[0, 1, 2]` with id 0, taken from init to nominate by the
/// other two members' canvass positions, neither ahead of it, from `ms` on; returns the
/// next millisecond.
fn to_nominate(watch: &mut Watch, member: &mut Consensus, io: &mut Stub, ms: u64) -> u64 {
    watch.work(member, io, ms);
    assert_eq!(member.election_state(), ElectionState::Canvass);
    for other in [1, 2] {
        watch.read(member, io, ms + 1, &canvass_position(other, -1, 0));
    }
    watch.work(member, io, ms + 2);
    assert_eq!(member.election_state(), ElectionState::Nominate);
    ms + 3
}

/// Member 0 of `[0, 1, 2]`, in canvass, reads at `ms` the canvass positions of the
/// other two members, each with no log, and moves nothing: what a member whose log is
/// empty has heard before it votes in a cluster of empty logs (work item 476). Its
/// next duty cycle would take it to nominate.
fn hear_both(watch: &mut Watch, member: &mut Consensus, io: &mut Stub, ms: u64) {
    for other in [1, 2] {
        watch.read(member, io, ms, &canvass_position(other, -1, 0));
    }
    assert_eq!(member.election_state(), ElectionState::Canvass);
}

/// The same member taken on to candidate ballot: nominate's delay is below half the
/// election timeout, 500 ms. Returns the millisecond its ballot began at.
fn to_candidate_ballot(watch: &mut Watch, member: &mut Consensus, io: &mut Stub, ms: u64) -> u64 {
    let ms = to_nominate(watch, member, io, ms) + 500;
    watch.work(member, io, ms);
    assert_eq!(member.election_state(), ElectionState::CandidateBallot);
    ms
}

/// The same member taken on to leader log replication as the leader of term 0, on both
/// votes, with its log added. Returns the next millisecond; the other members
/// reported last in canvass, 505 ms before it.
fn to_leader_log_replication(
    watch: &mut Watch,
    member: &mut Consensus,
    io: &mut Stub,
    ms: u64,
) -> u64 {
    let ms = to_candidate_ballot(watch, member, io, ms);
    for voter in [1, 2] {
        let vote = Message::Vote {
            candidate_term_id: 0,
            log_leadership_term_id: -1,
            log_position: 0,
            candidate_member_id: 0,
            follower_member_id: voter,
            vote: true,
        };
        watch.read(member, io, ms + 1, &vote);
    }
    watch.work(member, io, ms + 2);
    assert_eq!(member.election_state(), ElectionState::LeaderLogReplication);
    watch.work(member, io, ms + 3);
    ms + 4
}

/// The leader taken on to leader ready, where it stays: member 1 joined its log and
/// then canvassed again, so no member but the leader counts for the term. Returns the
/// next millisecond.
fn to_leader_ready(watch: &mut Watch, member: &mut Consensus, io: &mut Stub, ms: u64) -> u64 {
    let ms = to_leader_log_replication(watch, member, io, ms);
    watch.read(member, io, ms, &append_position(1, 0));
    watch.work(member, io, ms);
    assert_eq!(member.election_state(), ElectionState::LeaderReplay);
    watch.read(member, io, ms, &canvass_position(1, -1, 0));
    for step in 1..4 {
        watch.work(member, io, ms + step);
    }
    assert_eq!(member.election_state(), ElectionState::LeaderReady);
    ms + 4
}

/// The leader taken on to closed: both members have joined its log. Returns the next
/// millisecond.
fn to_closed_leader(watch: &mut Watch, member: &mut Consensus, io: &mut Stub, ms: u64) -> u64 {
    let ms = to_leader_log_replication(watch, member, io, ms);
    for step in 0..6 {
        for other in [1, 2] {
            watch.read(member, io, ms + step, &append_position(other, 0));
        }
        watch.work(member, io, ms + step);
    }
    assert_eq!(member.election_state(), ElectionState::Closed);
    assert_eq!(member.role(), Role::Leader);
    ms + 6
}

/// Member 1's new leadership term for term 0 with its base at 64 and no next term, to
/// a member whose log holds no term and ends at 0. The member is below the term's
/// base and is told no term to replicate: the leader's log does not reach its
/// position, and its election fails. No leader of this version sends it to such a
/// member; it is the message's rule for a log that is not the leader's.
fn term_out_of_reach() -> Message<'static> {
    let mut term = new_leadership_term(1, 64);
    if let Message::NewLeadershipTerm {
        next_leadership_term_id,
        next_term_base_log_position,
        term_base_log_position,
        ..
    } = &mut term
    {
        *next_leadership_term_id = -1;
        *next_term_base_log_position = -1;
        *term_base_log_position = 64;
    }
    term
}

/// Member 2's new leadership term for term 1, which begins at 64, to a member whose
/// log is of term 0: the leader's own term is the next, with no end. A member whose
/// log of term 0 ends at 0 is below that base and replicates the 64 bytes of its own
/// term that it lacks (state 9), to a stop that is the leader's base. The commit
/// position it carries is 64.
fn term_one_from_64() -> Message<'static> {
    common::leadership_term(2, 1, 64, 64, 0, [1, 64, -1])
}

/// Member 0 of three, that followed term 0, led by member 1
/// from 0 with nothing in it, and heard nothing for the leader heartbeat timeout: in
/// canvass, its log of term 0 and its candidate term 0. Every call is checked.
/// Returns the member and the next millisecond.
fn after_term_zero(watch: &mut Watch, io: &mut Stub, seed: u64) -> (Consensus, u64) {
    let mut member = elector(seed);
    let ms = to_follower_log_await(watch, &mut member, io, 1, &new_leadership_term(1, 0));
    io.image = Some(0);
    watch.work(&mut member, io, ms);
    watch.work(&mut member, io, ms + 1);
    assert_eq!(member.election_state(), ElectionState::Closed);
    // It took its leader with its log empty, so it holds a vote floor of 0 until its
    // leader answers its present run (ADR 0163): the answer, for the session of its
    // publication to member 1 in this stub.
    let answer = Message::FloorAnswer {
        leadership_term_id: 0,
        log_position: 0,
        leader_member_id: 1,
        follower_member_id: member.member_id(),
        session_id: 1001,
    };
    watch.read(&mut member, io, ms + 1, &answer);
    watch.work(&mut member, io, ms + 1);
    assert_eq!(member.vote_floor(), -1, "the answer clears the floor");
    let ms = ms + 1 + 10_000;
    watch.work(&mut member, io, ms);
    assert_eq!(member.election_state(), ElectionState::Init);
    io.image = None;
    watch.work(&mut member, io, ms + 1);
    assert_eq!(member.election_state(), ElectionState::Canvass);
    (member, ms + 2)
}

/// The same member taken on to nominate, by the other two members' canvass positions,
/// each a log of term 0 that ends at 0. Returns the next millisecond.
fn nominate_after_term_zero(
    watch: &mut Watch,
    member: &mut Consensus,
    io: &mut Stub,
    ms: u64,
) -> u64 {
    for other in [1, 2] {
        watch.read(member, io, ms, &canvass_position(other, 0, 0));
    }
    watch.work(member, io, ms + 1);
    assert_eq!(member.election_state(), ElectionState::Nominate);
    ms + 2
}

/// Member 1's request vote for `term`, with a log that holds no term.
fn request_vote(term: i64) -> Message<'static> {
    Message::RequestVote {
        log_leadership_term_id: -1,
        log_position: 0,
        candidate_term_id: term,
        candidate_member_id: 1,
        protocol_version: 0,
    }
}

/// A member with id 0 among `[0, 1, 2]` and a seed of its own.
fn elector(seed: u64) -> Consensus {
    Consensus::with_election(&[0, 1, 2], 0, seed).expect("a member")
}

#[test]
fn every_transition_of_the_election_and_the_role_adds_one_to_a_counter_registered_for_it() {
    let mut watch = Watch::new();

    // The leader of three: init, canvass, nominate, its ballot, then leader log
    // replication, replay, init and ready, and closed once both members have joined at
    // its log position.
    let mut io = Stub::new();
    let mut leader = elector(40);
    to_closed_leader(&mut watch, &mut leader, &mut io, 1);

    // A cluster of one leads from init, a leader from follower with no ballot.
    let mut io = Stub::new();
    let mut alone = Consensus::with_election(&[5], 5, 41).expect("a member");
    for ms in 1..=10 {
        watch.work(&mut alone, &mut io, ms);
    }
    assert_eq!(alone.election_state(), ElectionState::Closed);
    assert_eq!(alone.counts().candidacies, 0);

    // A follower joins and closes; loses its image and begins again; joins again and
    // closes; then hears nothing for the leader heartbeat timeout and begins again.
    let mut io = Stub::new();
    let mut follower = Consensus::with_election(&[0, 1, 2], 2, 42).expect("a member");
    let ms = to_follower_log_await(
        &mut watch,
        &mut follower,
        &mut io,
        1,
        &new_leadership_term(0, 0),
    );
    io.image = Some(0);
    watch.work(&mut follower, &mut io, ms);
    watch.work(&mut follower, &mut io, ms + 1);
    assert_eq!(follower.election_state(), ElectionState::Closed);
    io.image = None;
    watch.work(&mut follower, &mut io, ms + 2);
    assert_eq!(follower.election_state(), ElectionState::Init);
    let ms = to_follower_log_await(
        &mut watch,
        &mut follower,
        &mut io,
        ms + 3,
        &term_zero_again(0),
    );
    io.image = Some(0);
    watch.work(&mut follower, &mut io, ms);
    watch.work(&mut follower, &mut io, ms + 1);
    assert_eq!(follower.election_state(), ElectionState::Closed);
    watch.work(&mut follower, &mut io, ms + 1 + 10_000);
    assert_eq!(follower.election_state(), ElectionState::Init);

    // A member in canvass below a leader's term base, told no term to replicate,
    // cannot join: the leader's log does not reach its position, and it fails in
    // canvass.
    let mut io = Stub::new();
    let mut below = elector(43);
    watch.work(&mut below, &mut io, 1);
    assert_eq!(below.election_state(), ElectionState::Canvass);
    watch.read(&mut below, &mut io, 2, &term_out_of_reach());
    assert_eq!(below.election_state(), ElectionState::Init);
    assert_eq!(below.counts().elections_failed, 1);

    // An image that joins past the append position: the follower fails in follower
    // log await.
    let mut io = Stub::new();
    let mut late = Consensus::with_election(&[0, 1, 2], 2, 44).expect("a member");
    let ms = to_follower_log_await(
        &mut watch,
        &mut late,
        &mut io,
        1,
        &new_leadership_term(0, 0),
    );
    io.image = Some(64);
    watch.work(&mut late, &mut io, ms);
    assert_eq!(late.election_state(), ElectionState::Init);

    // A follower whose append position cannot be sent for the leader heartbeat timeout
    // fails in follower ready.
    let mut io = Stub::new();
    let mut unheard = Consensus::with_election(&[0, 1, 2], 2, 45).expect("a member");
    let ms = to_follower_log_await(
        &mut watch,
        &mut unheard,
        &mut io,
        1,
        &new_leadership_term(0, 0),
    );
    io.image = Some(0);
    io.refuse_send = true;
    watch.work(&mut unheard, &mut io, ms);
    assert_eq!(unheard.election_state(), ElectionState::FollowerReady);
    watch.work(&mut unheard, &mut io, ms + 1);
    watch.work(&mut unheard, &mut io, ms + 10_000);
    assert_eq!(unheard.election_state(), ElectionState::Init);

    // A candidate: canvass, nominate, candidate ballot, and the leader of term 0 on
    // both votes, each from a member it heard.
    let mut io = Stub::new();
    let mut candidate = elector(1);
    let ms = to_candidate_ballot(&mut watch, &mut candidate, &mut io, 1);
    for voter in [1, 2] {
        let vote = Message::Vote {
            candidate_term_id: 0,
            log_leadership_term_id: -1,
            log_position: 0,
            candidate_member_id: 0,
            follower_member_id: voter,
            vote: true,
        };
        watch.read(&mut candidate, &mut io, ms + 1, &vote);
    }
    watch.work(&mut candidate, &mut io, ms + 2);
    assert_eq!(
        candidate.election_state(),
        ElectionState::LeaderLogReplication
    );

    // A candidate with no vote but its own canvasses again at the election timeout.
    let mut io = Stub::new();
    let mut unanswered = elector(2);
    let ms = to_candidate_ballot(&mut watch, &mut unanswered, &mut io, 1);
    watch.work(&mut unanswered, &mut io, ms + 1_000);
    assert_eq!(unanswered.election_state(), ElectionState::Canvass);

    // A candidate that reads a request vote for a higher term from a log at least its
    // own votes for it and waits for it; its new leadership term then takes it to
    // follower replay.
    let mut io = Stub::new();
    let mut outbid = elector(3);
    let ms = to_candidate_ballot(&mut watch, &mut outbid, &mut io, 1);
    watch.read(&mut outbid, &mut io, ms + 1, &request_vote(1));
    assert_eq!(outbid.election_state(), ElectionState::FollowerBallot);
    let mut term_one = new_leadership_term(1, 0);
    if let Message::NewLeadershipTerm {
        leadership_term_id,
        next_leadership_term_id,
        ..
    } = &mut term_one
    {
        *leadership_term_id = 1;
        *next_leadership_term_id = 1;
    }
    watch.read(&mut outbid, &mut io, ms + 2, &term_one);
    assert_eq!(outbid.election_state(), ElectionState::FollowerReplay);

    // A candidate that reads the new leadership term of its own candidate term from
    // another member follows it, a follower by the step to follower replay. Its ballot
    // ended with a leader, so it counts no ballot lost.
    let mut io = Stub::new();
    let mut beaten = elector(4);
    let ms = to_candidate_ballot(&mut watch, &mut beaten, &mut io, 1);
    watch.read(&mut beaten, &mut io, ms + 1, &new_leadership_term(1, 0));
    assert_eq!(beaten.election_state(), ElectionState::FollowerReplay);
    assert_eq!(beaten.role(), Role::Follower);
    assert_eq!(beaten.leader_member_id(), 1);
    assert_eq!(beaten.counts().ballots_lost, 0);

    // A candidate below that leader's term base, told no term to replicate, cannot
    // join: it fails, a follower from the same call, and is one still when init
    // begins its next election.
    let mut io = Stub::new();
    let mut below = elector(5);
    let ms = to_candidate_ballot(&mut watch, &mut below, &mut io, 1);
    watch.read(&mut below, &mut io, ms + 1, &term_out_of_reach());
    assert_eq!(below.election_state(), ElectionState::Init);
    assert_eq!(below.role(), Role::Follower);
    watch.work(&mut below, &mut io, ms + 2);
    assert_eq!(below.election_state(), ElectionState::Canvass);
    assert_eq!(below.role(), Role::Follower);

    // A candidate ahead of that leader's term base truncates to it, which moves
    // neither its election nor its role, and follows from there.
    let mut io = Stub::new();
    io.append_position = 64;
    let mut ahead = elector(5);
    let ms = to_candidate_ballot(&mut watch, &mut ahead, &mut io, 1);
    watch.read(&mut ahead, &mut io, ms + 1, &new_leadership_term(1, 0));
    assert_eq!(ahead.election_state(), ElectionState::FollowerReplay);
    assert_eq!(ahead.counts().log_truncations, 1);

    // A member in canvass votes for a candidate and waits for it; with no new
    // leadership term for the election timeout it canvasses again. It has heard both
    // other members, each with no log, as a member that holds nothing, its log empty
    // and no candidate term stored, must before it votes (work item 476).
    let mut io = Stub::new();
    let mut voter = elector(6);
    watch.work(&mut voter, &mut io, 1);
    hear_both(&mut watch, &mut voter, &mut io, 2);
    watch.read(&mut voter, &mut io, 2, &request_vote(0));
    assert_eq!(voter.election_state(), ElectionState::FollowerBallot);
    watch.work(&mut voter, &mut io, 2 + 1_000);
    assert_eq!(voter.election_state(), ElectionState::Canvass);

    // A member in nominate votes for a candidate, as one in canvass does.
    let mut io = Stub::new();
    let mut nominee = elector(7);
    let ms = to_nominate(&mut watch, &mut nominee, &mut io, 1);
    watch.read(&mut nominee, &mut io, ms, &request_vote(0));
    assert_eq!(nominee.election_state(), ElectionState::FollowerBallot);

    // A member in nominate reads a leader's term as canvass does: it follows, or
    // fails where the leader's log does not reach it.
    let mut io = Stub::new();
    let mut nominee = elector(8);
    let ms = to_nominate(&mut watch, &mut nominee, &mut io, 1);
    watch.read(&mut nominee, &mut io, ms, &new_leadership_term(1, 0));
    assert_eq!(nominee.election_state(), ElectionState::FollowerReplay);
    let mut io = Stub::new();
    let mut nominee = elector(9);
    let ms = to_nominate(&mut watch, &mut nominee, &mut io, 1);
    watch.read(&mut nominee, &mut io, ms, &term_out_of_reach());
    assert_eq!(nominee.election_state(), ElectionState::Init);

    // A member in nominate that holds nothing reads a report that holds a log during
    // its delay, and goes back to canvass when the delay ends, storing nothing (ADR
    // 0174).
    let mut io = Stub::new();
    let mut nominee = elector(11);
    let ms = to_nominate(&mut watch, &mut nominee, &mut io, 1);
    watch.read(&mut nominee, &mut io, ms, &canvass_position(1, 0, 64));
    watch.work(&mut nominee, &mut io, ms + 500);
    assert_eq!(nominee.election_state(), ElectionState::Canvass);
    assert_eq!(nominee.counts().candidacies, 0);

    // A member in follower ballot below its candidate's term base, told no term to
    // replicate, fails.
    let mut io = Stub::new();
    let mut voter = elector(10);
    watch.work(&mut voter, &mut io, 1);
    hear_both(&mut watch, &mut voter, &mut io, 2);
    watch.read(&mut voter, &mut io, 2, &request_vote(0));
    assert_eq!(voter.election_state(), ElectionState::FollowerBallot);
    watch.read(&mut voter, &mut io, 3, &term_out_of_reach());
    assert_eq!(voter.election_state(), ElectionState::Init);

    // Follower log replication (ADR 0086). A member whose log of term 0 ends below
    // the base of the next leader's term replicates what it lacks, from each of the
    // four states that read a new leadership term. From canvass: it asks, the
    // replay's image joins at its append position, and at its stop, the leader's
    // base and the commit position it was told, it records the leader's term and
    // canvasses again.
    let mut io = Stub::new();
    let (mut replica, ms) = after_term_zero(&mut watch, &mut io, 20);
    watch.read(&mut replica, &mut io, ms, &term_one_from_64());
    assert_eq!(
        replica.election_state(),
        ElectionState::FollowerLogReplication
    );
    watch.work(&mut replica, &mut io, ms + 1);
    io.catchup_image = Some(0);
    io.append_position = 64;
    watch.work(&mut replica, &mut io, ms + 2);
    assert_eq!(replica.election_state(), ElectionState::Canvass);
    assert_eq!(replica.counts().log_replications, 1);

    // From nominate, and then the replay's image joins somewhere else than at the
    // member's append position: its election fails.
    let mut io = Stub::new();
    let (mut replica, ms) = after_term_zero(&mut watch, &mut io, 21);
    let ms = nominate_after_term_zero(&mut watch, &mut replica, &mut io, ms);
    watch.read(&mut replica, &mut io, ms, &term_one_from_64());
    assert_eq!(
        replica.election_state(),
        ElectionState::FollowerLogReplication
    );
    watch.work(&mut replica, &mut io, ms + 1);
    io.catchup_image = Some(32);
    watch.work(&mut replica, &mut io, ms + 2);
    assert_eq!(replica.election_state(), ElectionState::Init);
    assert_eq!(replica.counts().join_position_mismatches, 1);

    // From candidate ballot, on the term the candidate nominated itself for, won by
    // another member whose log was ahead: a follower by the step. Then nothing
    // arrives for the leader heartbeat timeout, and its election fails.
    let mut io = Stub::new();
    let (mut replica, ms) = after_term_zero(&mut watch, &mut io, 22);
    let ms = nominate_after_term_zero(&mut watch, &mut replica, &mut io, ms) + 500;
    watch.work(&mut replica, &mut io, ms);
    assert_eq!(replica.election_state(), ElectionState::CandidateBallot);
    watch.read(&mut replica, &mut io, ms + 1, &term_one_from_64());
    assert_eq!(
        replica.election_state(),
        ElectionState::FollowerLogReplication
    );
    assert_eq!(replica.role(), Role::Follower);
    assert_eq!(replica.counts().ballots_lost, 0);
    watch.work(&mut replica, &mut io, ms + 2);
    watch.work(&mut replica, &mut io, ms + 1 + 10_000);
    assert_eq!(replica.election_state(), ElectionState::Init);
    assert_eq!(replica.counts().log_replications_unavailable, 1);

    // From follower ballot, on the term of the candidate the member voted for.
    let mut io = Stub::new();
    let (mut replica, ms) = after_term_zero(&mut watch, &mut io, 23);
    let ahead = Message::RequestVote {
        log_leadership_term_id: 0,
        log_position: 64,
        candidate_term_id: 1,
        candidate_member_id: 2,
        protocol_version: 0,
    };
    watch.read(&mut replica, &mut io, ms, &ahead);
    assert_eq!(replica.election_state(), ElectionState::FollowerBallot);
    watch.read(&mut replica, &mut io, ms + 1, &term_one_from_64());
    assert_eq!(
        replica.election_state(),
        ElectionState::FollowerLogReplication
    );

    // The catch-up within a leader's term (ADR 0088). A member with no term is told
    // term 0, which begins at 0, by a leader whose log is at 96: level with the
    // term's base and behind the leader's log, it goes from follower replay to
    // follower catch-up init, asks, takes the replay's image where it asked from,
    // adds the live log, and when the leader has said stop and it holds the log to
    // where the live image joined, goes through follower log init, already
    // subscribed, to follower ready and closes.
    let stop = Message::StopCatchup {
        leadership_term_id: 0,
        follower_member_id: 0,
    };
    let mut io = Stub::new();
    let mut behind = elector(30);
    watch.work(&mut behind, &mut io, 1);
    watch.read(&mut behind, &mut io, 2, &new_leadership_term(1, 96));
    assert_eq!(behind.election_state(), ElectionState::FollowerReplay);
    watch.work(&mut behind, &mut io, 3);
    assert_eq!(behind.election_state(), ElectionState::FollowerCatchupInit);
    watch.work(&mut behind, &mut io, 4);
    assert_eq!(behind.election_state(), ElectionState::FollowerCatchupAwait);
    io.catchup_image = Some(0);
    watch.work(&mut behind, &mut io, 5);
    assert_eq!(behind.election_state(), ElectionState::FollowerCatchup);
    io.append_position = 96;
    io.image = Some(64);
    watch.work(&mut behind, &mut io, 6);
    watch.read(&mut behind, &mut io, 7, &stop);
    watch.work(&mut behind, &mut io, 8);
    assert_eq!(behind.election_state(), ElectionState::FollowerLogInit);
    watch.work(&mut behind, &mut io, 9);
    assert_eq!(behind.election_state(), ElectionState::FollowerReady);
    watch.work(&mut behind, &mut io, 10);
    assert_eq!(behind.election_state(), ElectionState::Closed);
    assert_eq!(behind.counts().catchups, 1);

    // Its catch-up position does not leave for the leader heartbeat timeout: its
    // election fails in follower catch-up init.
    let mut io = Stub::new();
    let mut behind = elector(31);
    watch.work(&mut behind, &mut io, 1);
    watch.read(&mut behind, &mut io, 2, &new_leadership_term(1, 96));
    watch.work(&mut behind, &mut io, 3);
    io.refuse_send = true;
    watch.work(&mut behind, &mut io, 4);
    watch.work(&mut behind, &mut io, 3 + 10_000);
    assert_eq!(behind.election_state(), ElectionState::Init);

    // The replay's image joins somewhere else than where it asked from: its election
    // fails in follower catch-up await.
    let mut io = Stub::new();
    let mut behind = elector(32);
    watch.work(&mut behind, &mut io, 1);
    watch.read(&mut behind, &mut io, 2, &new_leadership_term(1, 96));
    watch.work(&mut behind, &mut io, 3);
    watch.work(&mut behind, &mut io, 4);
    io.catchup_image = Some(32);
    watch.work(&mut behind, &mut io, 5);
    assert_eq!(behind.election_state(), ElectionState::Init);
    assert_eq!(behind.counts().join_position_mismatches, 1);

    // Nothing arrives for the leader heartbeat timeout: its election fails in
    // follower catch-up.
    let mut io = Stub::new();
    let mut behind = elector(33);
    watch.work(&mut behind, &mut io, 1);
    watch.read(&mut behind, &mut io, 2, &new_leadership_term(1, 96));
    watch.work(&mut behind, &mut io, 3);
    watch.work(&mut behind, &mut io, 4);
    io.catchup_image = Some(0);
    watch.work(&mut behind, &mut io, 5);
    assert_eq!(behind.election_state(), ElectionState::FollowerCatchup);
    // The state's time runs from the image's joining, at 5 ms.
    watch.work(&mut behind, &mut io, 4 + 10_000);
    assert_eq!(behind.election_state(), ElectionState::FollowerCatchup);
    watch.work(&mut behind, &mut io, 5 + 10_000);
    assert_eq!(behind.election_state(), ElectionState::Init);

    // A leader, its election closed, holds an election on a term above its own, a
    // follower from the same call: on a canvass position, a request vote and a commit
    // position.
    let higher_canvass = Message::CanvassPosition {
        log_leadership_term_id: 0,
        log_position: 0,
        leadership_term_id: 1,
        follower_member_id: 2,
        protocol_version: 0,
    };
    let higher_commit = Message::CommitPosition {
        leadership_term_id: 1,
        log_position: 0,
        leader_member_id: 2,
    };
    for message in [higher_canvass, request_vote(1), higher_commit] {
        let mut io = Stub::new();
        let mut leader = elector(11);
        let ms = to_closed_leader(&mut watch, &mut leader, &mut io, 1);
        watch.read(&mut leader, &mut io, ms, &message);
        assert_eq!(leader.election_state(), ElectionState::Init);
        assert_eq!(leader.role(), Role::Follower);
        watch.work(&mut leader, &mut io, ms + 1);
        assert_eq!(leader.election_state(), ElectionState::Canvass);
    }

    // Its active members fall below a quorum: closed, it holds an election; in leader
    // log replication and in leader ready, its election fails.
    let mut io = Stub::new();
    let mut leader = elector(12);
    let ms = to_closed_leader(&mut watch, &mut leader, &mut io, 1);
    watch.work(&mut leader, &mut io, ms + 10_000);
    assert_eq!(leader.election_state(), ElectionState::Init);
    assert_eq!(leader.role(), Role::Follower);
    let mut io = Stub::new();
    let mut leader = elector(13);
    let ms = to_leader_log_replication(&mut watch, &mut leader, &mut io, 1);
    watch.work(&mut leader, &mut io, ms + 10_000);
    assert_eq!(leader.election_state(), ElectionState::Init);
    assert_eq!(leader.role(), Role::Follower);
    let mut io = Stub::new();
    let mut leader = elector(14);
    let ms = to_leader_ready(&mut watch, &mut leader, &mut io, 1);
    watch.work(&mut leader, &mut io, ms + 10_000);
    assert_eq!(leader.election_state(), ElectionState::Init);
    assert_eq!(leader.role(), Role::Follower);

    // Its recording of its log has stopped, in each of the same three states: it gives
    // up leadership, once a member that can vote has reported (ADR 0201).
    let mut io = Stub::new();
    let mut leader = elector(18);
    let ms = to_closed_leader(&mut watch, &mut leader, &mut io, 1);
    io.recording_stopped = true;
    watch.work(&mut leader, &mut io, ms);
    assert_eq!(leader.election_state(), ElectionState::Init);
    let mut io = Stub::new();
    let mut leader = elector(19);
    let ms = to_leader_log_replication(&mut watch, &mut leader, &mut io, 1);
    watch.read(&mut leader, &mut io, ms, &append_position(1, 0));
    io.recording_stopped = true;
    watch.work(&mut leader, &mut io, ms);
    assert_eq!(leader.election_state(), ElectionState::Init);
    let mut io = Stub::new();
    let mut leader = elector(20);
    let ms = to_leader_ready(&mut watch, &mut leader, &mut io, 1);
    watch.read(&mut leader, &mut io, ms, &append_position(1, 0));
    io.recording_stopped = true;
    watch.work(&mut leader, &mut io, ms);
    assert_eq!(leader.election_state(), ElectionState::Init);
    assert_eq!(leader.leader_recordings_stopped(), 1);

    // A leader whose election has not closed fails it on a canvass position with a
    // term above its own, in leader log replication and in leader ready.
    let mut io = Stub::new();
    let mut leader = elector(15);
    let ms = to_leader_log_replication(&mut watch, &mut leader, &mut io, 1);
    watch.read(&mut leader, &mut io, ms, &higher_canvass);
    assert_eq!(leader.election_state(), ElectionState::Init);
    assert_eq!(leader.counts().leader_quorum_losses, 0);
    let mut io = Stub::new();
    let mut leader = elector(16);
    let ms = to_leader_ready(&mut watch, &mut leader, &mut io, 1);
    watch.read(&mut leader, &mut io, ms, &higher_canvass);
    assert_eq!(leader.election_state(), ElectionState::Init);
    assert_eq!(leader.counts().leader_quorum_losses, 0);

    // A follower, member 2, its election closed behind member 0, holds an election on
    // member 1's request vote and on member 1's commit position, each of a term above
    // its own.
    let commit_of_another = Message::CommitPosition {
        leadership_term_id: 1,
        log_position: 0,
        leader_member_id: 1,
    };
    for message in [request_vote(1), commit_of_another] {
        let mut io = Stub::new();
        let mut follower = Consensus::with_election(&[0, 1, 2], 2, 17).expect("a member");
        let ms = to_follower_log_await(
            &mut watch,
            &mut follower,
            &mut io,
            1,
            &new_leadership_term(0, 0),
        );
        io.image = Some(0);
        watch.work(&mut follower, &mut io, ms);
        watch.work(&mut follower, &mut io, ms + 1);
        assert_eq!(follower.election_state(), ElectionState::Closed);
        watch.read(&mut follower, &mut io, ms + 2, &message);
        assert_eq!(follower.election_state(), ElectionState::Init);
        assert_eq!(follower.counts().higher_terms_seen, 1);
    }

    for machine in [&watch.election, &watch.role] {
        let unmade = machine.unmade();
        assert!(
            unmade.is_empty(),
            "registered for {} in counters.toml and made by no path of this test: {unmade:?}",
            machine.name
        );
    }
}
