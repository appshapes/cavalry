//! What the tests of an elected cluster in memory share: the check that holds after
//! every step whoever leads, and a cluster of three run until it has one leader
//! (`spec/cluster.md`, "Roles and the election"; ADR 0077, ADR 0100).

#![allow(dead_code)]

pub mod promises;

use std::collections::HashMap;

use cavalry_proto::cluster::quorum;
use cavalry_raft::memory::Cluster;
use cavalry_raft::{ElectionState, Role};

/// What must hold after every step (invariant 1), whoever leads. The bytes a leader
/// has committed are kept, and every later commit of any leader extends them: a
/// committed entry is never lost and never replaced. A member's own log up to the
/// commit position it knows is part of them. The leader's commit position is at or
/// below the append positions of a quorum, a quorum of the members the leader's own
/// members string gives a vote (ADR 0134), what a member holds and knows as
/// committed never ends lower than before, where a commit position past the end of its log
/// can fall to that end (ADR 0225), and no two members lead one term, running or stopped.
///
/// Across the whole run, and across a wipe, which a member's new run forgets (work item
/// 476): one term is led by one run of one member, never by two members nor by two
/// runs of one; and a member id that voted in a term for one run votes in it for
/// another only once the first can no longer lead it, being wiped or started again, or
/// out of its ballot for the term without leading it. The votes are those
/// [`Cluster::votes_cast`] records as they are written.
pub struct Safety {
    ids: Vec<i32>,
    committed: Vec<u8>,
    /// Where what each member held and knew as committed ended at the last step.
    last_commit: Vec<i64>,
    /// The leader, its run, its commit position and the length of [`Safety::committed`]
    /// when the leader's log was last compared with it.
    compared_leader: (i32, i64, i64, usize),
    /// For each member, its run, the commit position it knew, how much of the log below
    /// that it held, and the same length, when it was last compared.
    compared: Vec<(i64, i64, i64, usize)>,
    /// For each member, what it had appended when it was last wiped: an append
    /// position it sent before it lost its log can still reach the leader and count
    /// toward a commit, as a datagram sent before a host's loss can, so the quorum
    /// below counts the member at that position until it holds as much again. The
    /// vote floor is what keeps that commit (ADR 0145).
    appended_before_wipe: Vec<i64>,
    /// The run that led each term: its member and its run number.
    leaders: HashMap<i64, (i32, i64)>,
    /// The run each member id last voted for in each term, and that run's number.
    votes: HashMap<(i32, i64), (i32, i64)>,
    /// How many of [`Cluster::votes_cast`] this check has read.
    votes_read: usize,
    /// What the members' services have applied, when the test asks for that check.
    applied: Option<Applied>,
}

/// What the services beside the members can have applied. A service reads its member's log
/// up to the commit position the member knows, in every state of an election, and what it
/// has applied it cannot take back (`spec/cluster.md`, "The service"; ADR 0214).
struct Applied {
    /// The longest log any of them has applied.
    log: Vec<u8>,
    /// The highest term in which a member brought one of them further.
    term: i64,
    /// How far each member's own has read.
    to: Vec<i64>,
    /// For each member, what its service was last compared at: the member's run, how far
    /// the service had read and how long [`Applied::log`] was.
    compared: Vec<(i64, i64, usize)>,
    /// For each member, the term it led and how long [`Applied::log`] was when its log was
    /// last compared as a leader's: a leader only appends within its term.
    led: Vec<(i64, i64, usize)>,
    /// The leader that is in leader ready (state 8), its term and for how many steps.
    ready: (i32, i64, u64),
    /// The most steps one leader of one term stayed there.
    longest_ready: u64,
}

impl Safety {
    pub fn new(ids: &[i32]) -> Self {
        Self {
            ids: ids.to_vec(),
            committed: Vec::new(),
            last_commit: vec![0; ids.len()],
            compared_leader: (-1, -1, -1, 0),
            compared: vec![(-1, -1, -1, 0); ids.len()],
            appended_before_wipe: vec![0; ids.len()],
            leaders: HashMap::new(),
            votes: HashMap::new(),
            votes_read: 0,
            applied: None,
        }
    }

    /// The same, and at every step what the services have applied: no two of them ever
    /// applied logs that differ, whichever leader told them, one that an election then
    /// deposed included; no member's log ends below what its own has applied, a start on
    /// the log it kept included; and every leader of that term or a later one holds all of
    /// it from its first step as leader, before it commits anything.
    pub fn with_services(ids: &[i32]) -> Self {
        let mut safety = Self::new(ids);
        safety.applied = Some(Applied {
            log: Vec::new(),
            term: -1,
            to: vec![0; ids.len()],
            compared: vec![(-1, -1, 0); ids.len()],
            led: vec![(-1, -1, 0); ids.len()],
            ready: (-1, -1, 0),
            longest_ready: 0,
        });
        safety
    }

    /// The most steps that one leader of one term stayed in leader ready, state 8, which
    /// it leaves once a member has joined its log. Steps at which it was halted or stalled
    /// are left out.
    pub fn longest_ready(&self) -> u64 {
        self.applied.as_ref().map_or(0, |it| it.longest_ready)
    }

    /// Whether `member`'s log holds all that a service beside any member has applied.
    pub fn holds_all_applied(&self, cluster: &Cluster, member: i32) -> bool {
        self.applied
            .as_ref()
            .is_some_and(|it| cluster.log(member).starts_with(&it.log))
    }

    fn check_applied(&mut self, cluster: &Cluster) {
        let Some(applied) = self.applied.as_mut() else {
            return;
        };
        for (index, (&id, to)) in self.ids.iter().zip(&mut applied.to).enumerate() {
            let member = cluster.member(id).expect("a member");
            let end = cluster.append_position(id).expect("a member");
            assert!(
                end >= *to,
                "member {id}'s log ends at {end}, below {to}, which its service has applied"
            );
            *to = cluster
                .commit_position(id)
                .expect("a member")
                .min(end)
                .max(*to);
            // Compared again only when something of it changed: a log shorter than what
            // its service applied is caught above.
            let run = cluster.run(id).expect("a member");
            if applied.compared[index] == (run, *to, applied.log.len()) {
                continue;
            }
            let log = cluster.log_to(id, *to);
            assert!(
                applied.log.starts_with(&log) || log.starts_with(&applied.log),
                "member {id}'s service has applied a log that differs from another's"
            );
            if log.len() > applied.log.len() {
                applied.log = log;
                applied.term = applied.term.max(member.leadership_term_id());
            }
            applied.compared[index] = (run, *to, applied.log.len());
        }
        // Steps that a leader stood still for neither count nor begin its count again.
        let mut ready = applied.ready;
        for (index, &id) in self.ids.iter().enumerate() {
            let member = cluster.member(id).expect("a member");
            let term = member.leadership_term_id();
            if member.role() != Role::Leader {
                continue;
            }
            // The leader that runs: a halted or a stalled one stands in a state and waits for
            // nothing.
            if member.election_state() == ElectionState::LeaderReady && cluster.leader() == Some(id)
            {
                let steps = if (applied.ready.0, applied.ready.1) == (id, term) {
                    applied.ready.2
                } else {
                    0
                };
                ready = (id, term, steps + 1);
            }
            let now = (cluster.run(id).expect("a member"), term, applied.log.len());
            if term < applied.term || applied.led[index] == now {
                continue;
            }
            assert!(
                cluster.log(id).starts_with(&applied.log),
                "member {id} leads term {term} and lacks what a service has applied in term {}",
                applied.term
            );
            applied.led[index] = now;
        }
        applied.ready = ready;
        applied.longest_ready = applied.longest_ready.max(ready.2);
    }

    /// A member that lost its log, or the end of it, has a service that starts anew.
    fn forget_applied(&mut self, index: usize) {
        if let Some(to) = self.applied.as_mut().and_then(|it| it.to.get_mut(index)) {
            *to = 0;
        }
    }

    /// Forgets the terms led and the votes cast, as a cluster whose every member lost
    /// its log directory forgets them: a test that wipes them all and means to show
    /// what the check of the committed log says next calls it.
    pub fn forget_terms(&mut self) {
        self.leaders.clear();
        self.votes.clear();
    }

    /// Forgets the terms, with their leaders and their votes, that no member stores any
    /// more: none of the members, a stopped one and a standby among them, holds that term
    /// or a later one in its record of terms or as its candidate term. Such a term can be
    /// led again (`spec/cluster.md`, "A term that is led again"; ADR 0227). While one
    /// member stores it, a second leader of it fails the check.
    ///
    /// A term stored is lost with its member's log alone. So a test that takes the logs of a
    /// quorum calls this right after each loss, before the next step, and any other test
    /// never does.
    pub fn forget_terms_nobody_stores(&mut self, cluster: &Cluster) {
        let stored = self
            .ids
            .iter()
            .filter_map(|&id| cluster.record_of_terms(id))
            .map(|(record, candidate)| {
                record
                    .iter()
                    .map(|&(term, _)| term)
                    .fold(candidate, i64::max)
            })
            .max()
            .unwrap_or(-1);
        self.leaders.retain(|&term, _| term <= stored);
        self.votes.retain(|&(_, term), _| term <= stored);
    }

    /// One vote of a member id in a term, and one run of one member to lead it. A member
    /// votes again in a term only once the run it first voted for can no longer lead it.
    /// An error says what was met: a second vote, a second leader, or both, each found
    /// whatever the other is.
    pub fn terms(&mut self, cluster: &Cluster) -> Result<(), String> {
        let votes = self.votes_of_terms(cluster);
        let leaders = self.leaders_of_terms(cluster);
        match (votes, leaders) {
            (Err(votes), Err(leaders)) => Err(format!("{votes}; and {leaders}")),
            (votes, leaders) => votes.and(leaders),
        }
    }

    fn leaders_of_terms(&mut self, cluster: &Cluster) -> Result<(), String> {
        for &id in &self.ids {
            let Some(member) = cluster.member(id) else {
                continue;
            };
            if member.role() != Role::Leader {
                continue;
            }
            let term = member.leadership_term_id();
            let run = cluster.run(id).expect("a member");
            let first = *self.leaders.entry(term).or_insert((id, run));
            if first != (id, run) {
                return Err(format!(
                    "term {term} led by member {} in its run {} and by member {id} in its run \
                     {run}",
                    first.0, first.1
                ));
            }
        }
        Ok(())
    }

    fn votes_of_terms(&mut self, cluster: &Cluster) -> Result<(), String> {
        let cast = cluster.votes_cast();
        for vote in cast.get(self.votes_read..).unwrap_or(&[]) {
            let key = (vote.voter, vote.term);
            let now = (vote.candidate, vote.run);
            let Some(&(candidate, run)) = self.votes.get(&key) else {
                self.votes.insert(key, now);
                continue;
            };
            if (candidate, run) == now {
                continue;
            }
            let can_lead = cluster.run(candidate) == Some(run)
                && cluster
                    .member(candidate)
                    .is_some_and(|first| match first.role() {
                        Role::Leader => first.leadership_term_id() == vote.term,
                        Role::Candidate => {
                            cluster.record_of_terms(candidate).map(|(_, term)| term)
                                == Some(vote.term)
                        }
                        Role::Follower => false,
                    });
            if can_lead {
                return Err(format!(
                    "member {} voted in term {} for member {candidate}'s run {run}, which can \
                     still lead it, and then for member {}'s run {}",
                    vote.voter, vote.term, vote.candidate, vote.run
                ));
            }
            self.votes.insert(key, now);
        }
        self.votes_read = cast.len();
        if cluster.votes_unrecorded() > 0 {
            return Err("votes went unrecorded".into());
        }
        Ok(())
    }

    pub fn check(&mut self, cluster: &Cluster) {
        if let Err(what) = self.terms(cluster) {
            panic!("{what}");
        }
        self.check_applied(cluster);
        let mut led: Vec<i64> = self
            .ids
            .iter()
            .filter_map(|&id| cluster.member(id))
            .filter(|member| member.role() == Role::Leader)
            .map(|member| member.leadership_term_id())
            .collect();
        led.sort_unstable();
        assert!(
            led.windows(2).all(|pair| pair[0] != pair[1]),
            "two members lead one term: {led:?}"
        );
        if let Some(leader) = cluster.leader() {
            let commit = cluster.commit_position(leader).expect("the leader");
            // The voters as the leader counts them: one bit of its `voters` for each
            // member in the rising order of the ids.
            let mask = cluster.member(leader).expect("the leader").voters();
            let mut rising = self.ids.clone();
            rising.sort_unstable();
            let mut appended: Vec<i64> = rising
                .iter()
                .enumerate()
                .filter(|(place, _)| mask >> place & 1 == 1)
                .map(|(_, &id)| {
                    let appended = cluster.append_position(id).expect("a member");
                    self.ids
                        .iter()
                        .position(|&known| known == id)
                        .and_then(|index| self.appended_before_wipe.get(index))
                        .map_or(appended, |&before| appended.max(before))
                })
                .collect();
            // A member that holds as much again as it had appended before its wipe is
            // counted at its own position from then on.
            for (index, &id) in self.ids.iter().enumerate() {
                if cluster.append_position(id) >= self.appended_before_wipe.get(index).copied() {
                    self.appended_before_wipe[index] = 0;
                }
            }
            appended.sort_unstable_by(|a, b| b.cmp(a));
            let durable_on_a_quorum = appended[quorum(appended.len()) - 1];
            assert!(
                commit <= durable_on_a_quorum,
                "member {leader} leads and commits {commit}, above what a quorum has \
                 synced, {durable_on_a_quorum}"
            );
            // A log is compared again when the run, the position or what was committed
            // changed since: each comparison reads the whole log, and a step is 1 ms.
            let run = cluster.run(leader).expect("the leader");
            if self.compared_leader != (leader, run, commit, self.committed.len()) {
                let committed = cluster.log_to(leader, commit);
                assert!(
                    committed.starts_with(&self.committed)
                        || self.committed.starts_with(&committed),
                    "member {leader} leads with a log that differs from what was committed"
                );
                if committed.len() > self.committed.len() {
                    self.committed = committed;
                }
                self.compared_leader = (leader, run, commit, self.committed.len());
            }
        }
        for (index, &id) in self.ids.iter().enumerate() {
            let known = cluster.commit_position(id).expect("a member");
            let end = cluster.append_position(id).expect("a member").min(known);
            assert!(
                end >= self.last_commit[index],
                "member {id} held {} bytes that it knew as committed, and holds {end}",
                self.last_commit[index]
            );
            self.last_commit[index] = end;
            let run = cluster.run(id).expect("a member");
            let now = (run, known, end, self.committed.len());
            if self.compared[index] == now {
                continue;
            }
            self.compared[index] = now;
            let held = cluster.log_to(id, known);
            assert!(
                self.committed.starts_with(&held) || held.starts_with(&self.committed),
                "member {id} holds, below the commit position it knows, bytes that were \
                 not committed"
            );
        }
    }

    pub fn run(&mut self, cluster: &mut Cluster, milliseconds: u64) {
        for _ in 0..milliseconds {
            cluster.step();
            self.check(cluster);
        }
    }

    /// Starts `member` again on the log directory it kept ([`Cluster::restart`]). A
    /// member that starts knows no commit position until a leader tells it one, so
    /// the last it knew is forgotten here; what the cluster committed is not, and
    /// every check of it goes on.
    pub fn restart(&mut self, cluster: &mut Cluster, member: i32) {
        cluster.restart(member);
        if let Some(index) = self.ids.iter().position(|&id| id == member) {
            self.last_commit[index] = 0;
        }
    }

    /// Starts `member` again on the log directory it kept, with a members string that
    /// marks the members of `standby_ids` its standbys ([`Cluster::restart_with`]):
    /// one member's step of a promotion. The commit position it knew is forgotten,
    /// as in [`Safety::restart`].
    pub fn restart_with(&mut self, cluster: &mut Cluster, member: i32, standby_ids: &[i32]) {
        cluster
            .restart_with(member, standby_ids)
            .expect("the marks leave a voter");
        if let Some(index) = self.ids.iter().position(|&id| id == member) {
            self.last_commit[index] = 0;
        }
    }

    /// Starts `member` again on an empty log directory ([`Cluster::wipe`]). It knows
    /// no commit position, so the last it knew is forgotten here; what the cluster
    /// committed is not, so a quorum that loses its directories and commits another
    /// history fails the check.
    pub fn wipe(&mut self, cluster: &mut Cluster, member: i32) {
        let appended = cluster.append_position(member).unwrap_or(0);
        cluster.wipe(member);
        if let Some(index) = self.ids.iter().position(|&id| id == member) {
            self.last_commit[index] = 0;
            // A second wipe before the member holds as much again keeps the larger: an
            // append position sent before the first can still be on its way.
            self.appended_before_wipe[index] = self.appended_before_wipe[index].max(appended);
            self.forget_applied(index);
        }
    }

    /// Deletes `member`'s recordings of the log that begin at or above `position`, and
    /// starts it again on what is left ([`Cluster::delete_recordings_from`]). What it
    /// had appended before is kept, as at a wipe: a position it reported can still
    /// count toward a commit, and what was committed by it has to stay.
    pub fn delete_recordings(&mut self, cluster: &mut Cluster, member: i32, position: i64) {
        let appended = cluster.append_position(member).unwrap_or(0);
        cluster.delete_recordings_from(member, position);
        self.restart(cluster, member);
        if let Some(index) = self.ids.iter().position(|&id| id == member) {
            self.appended_before_wipe[index] = self.appended_before_wipe[index].max(appended);
            self.forget_applied(index);
        }
    }

    /// Cuts the log of `member`, which is halted, to `position`
    /// ([`Cluster::truncate_log_unseen`]). The last it knew as committed is forgotten, and
    /// what it had appended is kept, as at [`Safety::delete_recordings`]. Every check of
    /// the other members goes on.
    pub fn truncate_log_unseen(&mut self, cluster: &mut Cluster, member: i32, position: i64) {
        let appended = cluster.append_position(member).unwrap_or(0);
        cluster.truncate_log_unseen(member, position);
        if let Some(index) = self.ids.iter().position(|&id| id == member) {
            self.last_commit[index] = 0;
            self.appended_before_wipe[index] = self.appended_before_wipe[index].max(appended);
            self.forget_applied(index);
        }
    }

    /// Steps until `done`, for at most `limit_ms`, and returns how many steps it took.
    pub fn run_until(
        &mut self,
        cluster: &mut Cluster,
        limit_ms: u64,
        what: &str,
        done: impl Fn(&Cluster) -> bool,
    ) -> u64 {
        for step in 0..limit_ms {
            if done(cluster) {
                return step;
            }
            cluster.step();
            self.check(cluster);
        }
        assert!(done(cluster), "{what}: not within {limit_ms} ms");
        limit_ms
    }
}

/// Whether `log`, a member's log as [`Cluster::log`] gives it, holds `payload`.
pub fn holds(log: &[u8], payload: &[u8]) -> bool {
    log.windows(payload.len()).any(|bytes| bytes == payload)
}

/// Whether every member of `ids` has closed its election behind one leader.
pub fn settled(cluster: &Cluster, ids: &[i32]) -> bool {
    cluster.leader().is_some_and(|leader| {
        ids.iter().all(|&id| {
            let member = cluster.member(id).expect("a member");
            member.election_state() == ElectionState::Closed && member.leader_member_id() == leader
        })
    })
}

/// A cluster of three that elects, run until every member has closed its election
/// behind one leader; returns the leader's id.
pub fn elected(seed: u64, safety: &mut Safety) -> (Cluster, i32) {
    let ids = [0, 1, 2];
    let mut cluster = Cluster::with_election(&ids, seed).expect("three members");
    safety.run_until(&mut cluster, 3_000, "the first election", |cluster| {
        settled(cluster, &ids)
    });
    let leader = cluster.leader().expect("a leader");
    (cluster, leader)
}
