//! What an elected cluster promises where logs are lost, and a check of it that names
//! what was lost (`spec/cluster.md`, "The log" and "A term that is led again"; work item
//! 913). [`Safety`](super::Safety) takes every entry committed once as kept for ever,
//! which no cluster can hold once every voter that held it has lost its log. This check
//! holds the two promises the page makes, each by who kept what:
//!
//! 1. **An entry.** While a voter that holds a committed entry keeps its log, no other
//!    entry is written at that entry's position.
//! 2. **A term.** While a voter that stored a term, or a later one, keeps its log
//!    directory, that term has one leader, and no voter votes twice in it.
//!
//! It asserts nothing: it writes down each [`Finding`], broken or allowed, so that a
//! search can report the kinds apart and say which logs were lost before.
//!
//! A voter is a member that the string of every member gives a vote, so while two
//! strings are in use a member that only one of them makes a voter protects nothing
//! here. An entry is committed once any member was told so, which a late commit
//! position can do wrongly: the check finds that when the cluster commits another.

use std::collections::{BTreeMap, BTreeSet};

use cavalry_raft::Role;
use cavalry_raft::memory::Cluster;

/// What a finding is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// An entry was committed at the position of another committed entry.
    EntryWrittenOver,
    /// Two runs led one term.
    TermLedTwice,
    /// One member id voted for two runs in one term.
    VotedTwice,
}

/// One thing that the promises speak of.
#[derive(Clone, Debug)]
pub struct Finding {
    pub kind: Kind,
    /// Milliseconds since the cluster's start.
    pub at_ms: i64,
    /// The voters whose logs or directories make it a broken promise: none where it is
    /// allowed, because every voter that held it had lost it.
    pub kept_by: Vec<i32>,
    /// What happened, and the logs lost before it.
    pub text: String,
}

impl Finding {
    pub fn broken(&self) -> bool {
        !self.kept_by.is_empty()
    }
}

/// The most findings it writes down: a run is read from its first.
const MAX_FINDINGS: usize = 64;

pub struct Promises {
    ids: Vec<i32>,
    started_ms: i64,
    /// The bytes of every committed entry, in order.
    committed: Vec<u8>,
    /// For each member, how many of those bytes it has held since it last lost a log: a
    /// truncation that the protocol made takes nothing from this, a loss does.
    kept: Vec<usize>,
    /// For each member, its run, append position, commit position and the two lengths
    /// above, when it was last compared.
    compared: Vec<(i64, i64, i64, usize, usize)>,
    /// For each member, every higher term it stored since it last lost its directory,
    /// and when.
    stored: Vec<Vec<(i64, i64)>>,
    /// For each term, the first run that led it and when, and every run that did.
    led: BTreeMap<i64, (i64, BTreeSet<(i32, i64)>)>,
    /// For each member id and term, when it first voted, and the runs it voted for.
    votes: BTreeMap<(i32, i64), (i64, BTreeSet<(i32, i64)>)>,
    /// For each member, when it lost its directory.
    lost_ms: Vec<Vec<i64>>,
    votes_read: usize,
    losses: Vec<String>,
    findings: Vec<Finding>,
}

fn shared(a: &[u8], b: &[u8]) -> usize {
    a.iter().zip(b).take_while(|(a, b)| a == b).count()
}

impl Promises {
    pub fn new(cluster: &Cluster, ids: &[i32]) -> Self {
        Self {
            ids: ids.to_vec(),
            started_ms: cluster.time_ms(),
            committed: Vec::new(),
            kept: vec![0; ids.len()],
            compared: vec![(-1, -1, -1, 0, 0); ids.len()],
            stored: vec![Vec::new(); ids.len()],
            led: BTreeMap::new(),
            votes: BTreeMap::new(),
            lost_ms: vec![Vec::new(); ids.len()],
            votes_read: 0,
            losses: Vec::new(),
            findings: Vec::new(),
        }
    }

    pub fn findings(&self) -> &[Finding] {
        &self.findings
    }

    /// The first broken promise, which ends a run.
    pub fn broken(&self) -> Option<&Finding> {
        self.findings.iter().find(|finding| finding.broken())
    }

    /// How many bytes of committed entries `member` has held since it last lost a log.
    pub fn kept(&self, member: i32) -> usize {
        self.place(member).map_or(0, |at| self.kept[at])
    }

    /// How many bytes of entries were committed.
    pub fn committed(&self) -> usize {
        self.committed.len()
    }

    fn place(&self, member: i32) -> Option<usize> {
        self.ids.iter().position(|&id| id == member)
    }

    fn now(&self, cluster: &Cluster) -> i64 {
        cluster.time_ms() - self.started_ms
    }

    /// The voters of every member's string, by their places among the ids.
    fn voters(&self, cluster: &Cluster) -> Vec<usize> {
        let mut rising = self.ids.clone();
        rising.sort_unstable();
        let masks = self
            .ids
            .iter()
            .filter_map(|&id| cluster.member(id))
            .fold(-1_i64, |all, member| all & member.voters());
        (0..self.ids.len())
            .filter(|&at| {
                let bit = rising.iter().position(|&id| id == self.ids[at]);
                bit.is_some_and(|bit| masks >> bit & 1 == 1)
            })
            .collect()
    }

    /// Starts `member` again on an empty log directory.
    pub fn wipe(&mut self, cluster: &mut Cluster, member: i32) {
        cluster.wipe(member);
        let at = self.now(cluster);
        if let Some(place) = self.place(member) {
            self.kept[place] = 0;
            self.stored[place].clear();
            self.lost_ms[place].push(at);
            self.losses
                .push(format!("member {member} its directory at {at}"));
        }
    }

    /// Deletes `member`'s recordings from `position` and starts it again on the rest.
    pub fn delete_recordings(&mut self, cluster: &mut Cluster, member: i32, position: i64) {
        cluster.delete_recordings_from(member, position);
        cluster.restart(member);
        let at = self.now(cluster);
        if let Some(place) = self.place(member) {
            let holds = shared(&cluster.log(member), &self.committed);
            self.kept[place] = self.kept[place].min(holds);
            self.losses
                .push(format!("member {member} its log from {position} at {at}"));
        }
    }

    fn find(&mut self, cluster: &Cluster, kind: Kind, kept_by: Vec<i32>, what: &str) {
        if self.findings.len() >= MAX_FINDINGS {
            return;
        }
        let lost = if self.losses.is_empty() {
            "nothing".to_owned()
        } else {
            self.losses.join(", ")
        };
        self.findings.push(Finding {
            kind,
            at_ms: self.now(cluster),
            text: format!("{what}; kept by {kept_by:?}; lost before it: {lost}"),
            kept_by,
        });
    }

    /// One step of the cluster, and the check after it.
    pub fn step(&mut self, cluster: &mut Cluster) {
        cluster.step();
        self.check(cluster);
    }

    pub fn check(&mut self, cluster: &Cluster) {
        let voters = self.voters(cluster);
        self.check_terms(cluster, &voters);
        self.check_entries(cluster, &voters);
    }

    /// When the member at `place` stored `term` or a later one, if it still has it.
    fn since(&self, place: usize, term: i64) -> Option<i64> {
        let stored = self.stored[place].iter();
        stored
            .filter(|&&(at_least, _)| at_least >= term)
            .map(|&(_, at)| at)
            .next()
    }

    /// The voters that keep a term that was led, or voted in, until `until_ms`, when the
    /// member at `stands` leads it or is voted for in it again: each that stored the
    /// term by then, or before that member stood in it, or that stored a later one. The
    /// storing that the second candidacy makes by itself, the candidate's own and that of
    /// those who vote for it, keeps nothing.
    fn keepers(&self, voters: &[usize], term: i64, until_ms: i64, stands: usize) -> Vec<i32> {
        let stood = self.since(stands, term).unwrap_or(i64::MAX);
        let keeps = |&&voter: &&usize| {
            self.since(voter, term)
                .is_some_and(|at| at <= until_ms || at < stood)
                || self.since(voter, term + 1).is_some()
        };
        let kept = voters.iter().filter(keeps);
        kept.map(|&voter| self.ids[voter]).collect()
    }

    fn check_terms(&mut self, cluster: &Cluster, voters: &[usize]) {
        let now = self.now(cluster);
        for place in 0..self.ids.len() {
            let (record, candidate) = cluster.record_of_terms(self.ids[place]).expect("a member");
            let term = record
                .last()
                .map_or(candidate, |&(term, _)| term.max(candidate));
            if term >= 0
                && self.stored[place]
                    .last()
                    .is_none_or(|&(last, _)| term > last)
            {
                self.stored[place].push((term, now));
            }
        }
        for place in 0..self.ids.len() {
            let id = self.ids[place];
            let member = cluster.member(id).expect("a member");
            if member.role() != Role::Leader {
                continue;
            }
            let (term, run) = (member.leadership_term_id(), cluster.run(id).expect("a run"));
            let (first_ms, runs) = self.led.entry(term).or_insert((now, BTreeSet::new()));
            if !runs.insert((id, run)) || runs.len() == 1 {
                continue;
            }
            let (first_ms, runs) = (*first_ms, runs.clone());
            let kept_by = self.keepers(voters, term, first_ms, place);
            let what = format!("term {term} was led by the runs {runs:?}");
            self.find(cluster, Kind::TermLedTwice, kept_by, &what);
        }
        let cast: Vec<_> = cluster.votes_cast()[self.votes_read..].to_vec();
        self.votes_read += cast.len();
        for vote in cast {
            let (first_ms, runs) = self
                .votes
                .entry((vote.voter, vote.term))
                .or_insert((now, BTreeSet::new()));
            if !runs.insert((vote.candidate, vote.run)) || runs.len() == 1 {
                continue;
            }
            let (first_ms, runs) = (*first_ms, runs.clone());
            // Its first vote held until it lost its directory: a voter that stored the
            // term before then knew the term that the lost vote was cast in.
            let held_to = self
                .place(vote.voter)
                .and_then(|place| self.lost_ms[place].iter().find(|&&at| at >= first_ms))
                .copied()
                .unwrap_or(first_ms);
            let Some(stands) = self.place(vote.candidate) else {
                continue;
            };
            let kept_by = self.keepers(voters, vote.term, held_to, stands);
            let what = format!(
                "member {} voted in term {} for the runs {runs:?}",
                vote.voter, vote.term
            );
            self.find(cluster, Kind::VotedTwice, kept_by, &what);
        }
    }

    fn check_entries(&mut self, cluster: &Cluster, voters: &[usize]) {
        for place in 0..self.ids.len() {
            let id = self.ids[place];
            let appended = cluster.append_position(id).expect("a member");
            let told = cluster.commit_position(id).expect("a member");
            let run = cluster.run(id).expect("a member");
            let now = (run, appended, told, self.committed.len(), self.kept[place]);
            if self.compared[place] == now {
                continue;
            }
            let claim = cluster.log_to(id, told.min(appended));
            let same = shared(&claim, &self.committed);
            if same < claim.len() && same == self.committed.len() {
                self.committed = claim;
            } else if same < claim.len() {
                // The member was told that another entry is committed there.
                let kept_by: Vec<i32> = voters
                    .iter()
                    .filter(|&&voter| self.kept[voter] > same)
                    .map(|&voter| self.ids[voter])
                    .collect();
                let what = format!(
                    "member {id} was told of another committed entry, {same} bytes into \
                     the {} committed",
                    self.committed.len()
                );
                let replaces = kept_by.is_empty() && cluster.role(id) == Some(Role::Leader);
                self.find(cluster, Kind::EntryWrittenOver, kept_by, &what);
                if replaces {
                    self.committed = claim;
                    for kept in &mut self.kept {
                        *kept = (*kept).min(same);
                    }
                }
            }
            let holds = shared(&cluster.log_to(id, appended), &self.committed);
            self.kept[place] = self.kept[place].max(holds);
            self.compared[place] = (run, appended, told, self.committed.len(), self.kept[place]);
        }
    }
}
