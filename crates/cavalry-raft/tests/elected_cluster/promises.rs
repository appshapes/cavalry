//! What an elected cluster promises where logs are lost, and a check of it that names
//! what was lost (`spec/cluster.md`, "The log" and "A term that is led again"; work item
//! 913; CLAUDE.md, invariant 1). [`Safety`](super::Safety) takes every entry committed
//! once as kept for ever, which no cluster can hold once every voter that held it has
//! lost its log. This check says for each entry and each term who protects it.
//!
//! **Who protects what.**
//! - A voter protects an entry from the moment it reports it in its log until it loses
//!   that log, or the end of it that holds the entry. When it gets the entry again, it
//!   protects it again.
//! - A voter protects a term and its leader from the moment it stores the term from that
//!   leader's run, by its vote for it, by recording its term, or as that run, until it
//!   loses its log directory. Going on to a later term does not end that.
//! - A cut that the protocol makes is no loss.
//! - A member that the string of every member does not make a voter protects nothing, and
//!   neither does a voter that the operator gave up ([`Promises::give_up`]).
//!
//! **What is promised.**
//! 1. A committed entry stays: none that a voter protects is cut from that voter's log,
//!    and the leader of a later term holds each of them from its first step. That is
//!    looked at when a leader is elected, and again when an entry is first told, against
//!    each later leader whose term a voter still protects.
//! 2. A term has one leader: when a second run leads it, no voter still protects the
//!    first. No voter votes for a second run while the first can still lead the term.
//! 3. Committed means held: when a member is first told that an entry is committed, a
//!    quorum of the string that the leader counted with has had it in its log, and has
//!    lost it since only with its log; and each of them had recorded that leader's term.
//! 4. A service sees one history: what a member was told is committed is not replaced in
//!    its log, and no two members are told different entries at one position, while a
//!    voter protects one of them.
//! 5. A committed entry is one that was written: a leader of its term appended it there,
//!    and no message of a client stands twice. So a search gives each message a number of
//!    its own.
//!
//! It looks at logs, records of terms, votes and the commit positions that members were
//! told, and never at what a rule of the election keeps for itself, so no rule can
//! satisfy it by its own books. It asserts nothing: it writes down each [`Finding`],
//! broken or allowed.
//!
//! **What it does not look at:** what a client was told (work item 915), a service that
//! starts from a snapshot of a history that is gone, and a disk that lost a part in the
//! middle. A standby that kept its log while every voter that held it lost theirs can
//! differ for good from a term that is led again: that is the known limit of work item
//! 909, and [`Kind::TwoHistories`] counts it.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use cavalry_proto::cluster::{Message, Stream, quorum};
use cavalry_raft::memory::Cluster;
use cavalry_raft::{ElectionState, Role};

/// What a finding is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// Promise 1: a committed entry was cut from the log of a voter that protected it.
    EntryCut,
    /// Promise 1: the leader of a later term did not hold a committed entry.
    LeaderWithout,
    /// Promise 1: an entry was first told as committed after a later term had a leader that
    /// did not hold it, and a voter still protects that later leader.
    ToldTooLate,
    /// Promise 2: two runs led one term.
    TermLedTwice,
    /// Promise 2: one member id voted for a second run while the first could lead.
    VotedTwice,
    /// Promise 3: an entry was told as committed that no quorum had held.
    NotHeld,
    /// Promise 4: a member was told of another entry at a committed one's position.
    EntryWrittenOver,
    /// Promise 4: an entry that a member was told is committed left that member's log.
    ToldReplaced,
    /// The known limit of work item 909, never a broken promise.
    TwoHistories,
    /// Promise 5: no leader of its term appended a committed entry.
    NotWritten,
    /// Promise 5: one message of a client is committed at two positions.
    StandsTwice,
}

/// One thing that the promises speak of.
#[derive(Clone, Debug)]
pub struct Finding {
    pub kind: Kind,
    /// Milliseconds since the cluster's start.
    pub at_ms: i64,
    /// The voters that make it a broken promise, because they protect what was lost: none
    /// where it is allowed.
    pub kept_by: Vec<i32>,
    /// What happened, who protected it last where nobody does, and the logs lost before.
    pub text: String,
}

impl Finding {
    pub fn broken(&self) -> bool {
        !self.kept_by.is_empty()
    }
}

/// The most findings it writes down: a run is read from its first.
const MAX_FINDINGS: usize = 64;

/// One run of one member, as [`Cluster::run`] numbers it.
type Run = (i32, i64);

/// An entry as a log holds it, lent.
type Lent<'a> = (i64, i64, &'a [u8]);

#[derive(Clone, Debug)]
struct Entry {
    begin: i64,
    end: i64,
    bytes: Rc<[u8]>,
    /// The term it stands in, by the record of the member that was told of it.
    term: i64,
}

impl Entry {
    fn is(&self, other: &Lent<'_>) -> bool {
        (self.begin, self.end) == (other.0, other.1) && *self.bytes == *other.2
    }
}

/// How many entries the two hold alike from the start.
fn shared(log: &[Lent<'_>], entries: &[Entry]) -> usize {
    let both = log.iter().zip(entries);
    both.take_while(|(log, entry)| entry.is(log)).count()
}

fn holds(log: &[Lent<'_>], entry: &Entry) -> bool {
    log.binary_search_by_key(&entry.begin, |it| it.0)
        .is_ok_and(|at| entry.is(&log[at]))
}

/// The same for a log that the check keeps.
fn held(log: &[Entry], entry: &Entry) -> bool {
    log.binary_search_by_key(&entry.begin, |it| it.begin)
        .is_ok_and(|at| log[at].end == entry.end && log[at].bytes == entry.bytes)
}

fn term_at(record: &[(i64, i64)], position: i64) -> i64 {
    let below = record.iter().rev().find(|&&(_, base)| base <= position);
    below.map_or(-1, |&(term, _)| term)
}

/// What a member had when it lost its log or the end of it.
struct Before {
    log: Vec<Entry>,
    recorded: BTreeSet<i64>,
}

/// The check's book of one member.
#[derive(Default)]
struct Book {
    /// How many of the committed entries it protects, counted from the first.
    has: usize,
    /// Every entry it was told is committed and held, since it last lost its log.
    told: Vec<Entry>,
    /// For each term, the runs it has stored the term from since it last lost its
    /// directory.
    knows: BTreeMap<i64, BTreeSet<Run>>,
    /// The terms its record has held since then.
    recorded: BTreeSet<i64>,
    lost: Vec<Before>,
    /// What it was last compared at.
    compared: Option<(i64, i64, i64, i64, u64, usize)>,
}

/// Committed entries that nobody protects any more.
struct Gone {
    from: usize,
    to: usize,
    how: String,
}

/// A leader's log at its first step.
struct Elected {
    run: Run,
    term: i64,
    log: Vec<Entry>,
}

/// What a member says to another and is acted on, which has to be true (work item 908).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Word {
    /// A leader holds a report of its own term for a member that never had the leader's log
    /// up to there since this leadership began.
    Report,
    /// A voter voted for a log without a committed entry that the voter once had in its own
    /// log, while a voter still protects that entry.
    Vote,
    /// A member that took its leader's log, live or replayed, holds bytes that are not the
    /// leader's: what it reports is untrue, and what it gives its service is another's.
    Taken,
}

/// An untrue word that was acted on.
#[derive(Clone, Debug)]
pub struct Untrue {
    pub word: Word,
    pub at_ms: i64,
    pub text: String,
}

/// One leadership, and how far each member has had its log since it began.
struct Leadership {
    run: Run,
    term: i64,
    had: Vec<i64>,
    /// What it was last compared at: each log's run and end.
    compared: Vec<(i64, i64, i64)>,
    /// The members whose untrue report is written down already, and those that hold
    /// another's bytes.
    found: BTreeSet<usize>,
    other_bytes: BTreeSet<usize>,
}

pub struct Promises {
    leaderships: Vec<Leadership>,
    untrue: Vec<Untrue>,
    ids: Vec<i32>,
    started_ms: i64,
    given_up: BTreeSet<i32>,
    /// Every committed entry, in order.
    committed: Vec<Entry>,
    /// The term of the leader that each of them was told under first: an entry of an older
    /// term is committed by a later leader.
    told_in: Vec<i64>,
    /// Counts the changes of `committed`, so that no member is compared with an old one.
    version: u64,
    books: Vec<Book>,
    /// For each term, the runs that led it, in order.
    led: BTreeMap<i64, Vec<Run>>,
    elected: Vec<Elected>,
    /// For each member id and term, the runs it voted for, in order.
    votes: BTreeMap<(i32, i64), Vec<Run>>,
    votes_read: usize,
    /// The position of each committed message of a client.
    messages: BTreeMap<Vec<u8>, i64>,
    gone: Vec<Gone>,
    losses: Vec<String>,
    at_stake: u32,
    highest_told: i64,
    findings: Vec<Finding>,
}

impl Promises {
    pub fn new(cluster: &Cluster, ids: &[i32]) -> Self {
        Self {
            leaderships: Vec::new(),
            untrue: Vec::new(),
            ids: ids.to_vec(),
            started_ms: cluster.time_ms(),
            given_up: BTreeSet::new(),
            committed: Vec::new(),
            told_in: Vec::new(),
            version: 0,
            books: ids.iter().map(|_| Book::default()).collect(),
            led: BTreeMap::new(),
            elected: Vec::new(),
            votes: BTreeMap::new(),
            votes_read: 0,
            messages: BTreeMap::new(),
            gone: Vec::new(),
            losses: Vec::new(),
            at_stake: 0,
            highest_told: 0,
            findings: Vec::new(),
        }
    }

    pub fn findings(&self) -> &[Finding] {
        &self.findings
    }

    /// The untrue words that were acted on, in order. None of them ends a run.
    pub fn untrue(&self) -> &[Untrue] {
        &self.untrue
    }

    fn say_untrue(&mut self, cluster: &Cluster, word: Word, text: String) {
        if self.untrue.len() < MAX_FINDINGS {
            let at_ms = self.now(cluster);
            self.untrue.push(Untrue { word, at_ms, text });
        }
    }

    /// Whether the member at `place` ever had the committed entry at `index` in its log.
    fn ever_had(&self, place: usize, index: usize) -> bool {
        let book = &self.books[place];
        let entry = &self.committed[index];
        book.has > index || book.lost.iter().any(|before| held(&before.log, entry))
    }

    /// A vote says that the candidate's log holds every committed entry that the voter ever
    /// had, while anybody protects it.
    fn check_word_of_vote(&mut self, cluster: &Cluster, voter: i32, candidate: i32, term: i64) {
        let Some(place) = self.place(voter) else {
            return;
        };
        let log: Vec<Lent<'_>> = cluster.entries_held(candidate).collect();
        let from = shared(&log, &self.committed);
        let voters = self.voters(cluster);
        let lacks = (from..self.committed.len()).find(|&index| {
            self.ever_had(place, index) && !self.protectors(&voters, index).is_empty()
        });
        if let Some(index) = lacks {
            let text = format!(
                "member {voter} voted in term {term} for member {candidate}, whose log lacks the \
                 committed entry at {} that {voter} once had; protected by {:?}",
                self.committed[index].begin,
                self.protectors(&voters, index)
            );
            self.say_untrue(cluster, Word::Vote, text);
        }
    }

    /// A report says that the member has the leader's log up to there.
    fn check_words_of_reports(&mut self, cluster: &Cluster) {
        for place in 0..self.ids.len() {
            let id = self.ids[place];
            let member = cluster.member(id).expect("a member");
            if member.role() != Role::Leader {
                continue;
            }
            let (term, run) = (
                member.leadership_term_id(),
                (id, cluster.run(id).expect("a run")),
            );
            let known = |it: &Leadership| (it.run, it.term) == (run, term);
            let at = self.leaderships.iter().position(known).unwrap_or_else(|| {
                self.leaderships.push(Leadership {
                    run,
                    term,
                    had: vec![0; self.ids.len()],
                    compared: vec![(-1, -1, -1); self.ids.len()],
                    found: BTreeSet::new(),
                    other_bytes: BTreeSet::new(),
                });
                self.leaderships.len() - 1
            });
            let own_end = cluster.log_end(id);
            let mut of_leader: Option<Vec<Lent<'_>>> = None;
            let (mut untrue, mut taken) = (Vec::new(), Vec::new());
            for (other, &by) in self.ids.iter().enumerate() {
                if other == place {
                    continue;
                }
                let leadership = &mut self.leaderships[at];
                let end = cluster.append_position(by).unwrap_or(0);
                let now = (cluster.run(by).unwrap_or(-1), end, own_end);
                if leadership.compared[other] != now {
                    leadership.compared[other] = now;
                    let own = of_leader.get_or_insert_with(|| cluster.entries_held(id).collect());
                    let same = Self::reported(cluster, by);
                    let both = own.iter().zip(&same).take_while(|(own, its)| own == its);
                    let had = both.last().map_or(0, |(own, _)| own.1);
                    leadership.had[other] = leadership.had[other].max(had);
                    let of = cluster.member(by).expect("a member");
                    let follows = of.role() == Role::Follower
                        && of.leadership_term_id() == term
                        && of.leader_member_id() == id
                        && matches!(
                            of.election_state(),
                            ElectionState::FollowerCatchup
                                | ElectionState::FollowerLogInit
                                | ElectionState::FollowerLogAwait
                                | ElectionState::FollowerReady
                                | ElectionState::Closed
                        );
                    let end = same.last().map_or(0, |it| it.1);
                    if follows && had < end && leadership.other_bytes.insert(other) {
                        taken.push(format!(
                            "member {by} follows member {id} in term {term} and holds another \
                             log than its leader's from {had} to {end}"
                        ));
                    }
                }
                if let Some((of, position)) = member.report_of(by)
                    && of == term
                    && position > leadership.had[other]
                    && leadership.found.insert(other)
                {
                    untrue.push(format!(
                        "member {id} leads term {term} and holds a report of {position} for \
                         member {by}, which has had its log only to {}",
                        leadership.had[other]
                    ));
                }
            }
            for text in taken {
                self.say_untrue(cluster, Word::Taken, text);
            }
            for text in untrue {
                self.say_untrue(cluster, Word::Report, text);
            }
        }
    }

    /// The first broken promise, which ends a run.
    pub fn broken(&self) -> Option<&Finding> {
        self.findings.iter().find(|finding| finding.broken())
    }

    /// How many elections came after a loss while a voter still protected a committed
    /// entry. A run in which there was none tests nothing.
    pub fn at_stake(&self) -> u32 {
        self.at_stake
    }

    /// The highest position that a member was told is committed.
    pub fn highest_told(&self) -> i64 {
        self.highest_told
    }

    /// How many entries were committed.
    pub fn committed(&self) -> usize {
        self.committed.len()
    }

    /// How many of the committed entries some voter protects.
    pub fn protected(&self, cluster: &Cluster) -> usize {
        let voters = self.voters(cluster);
        voters
            .iter()
            .map(|&at| self.books[at].has)
            .max()
            .unwrap_or(0)
    }

    /// Whether `member` protects every committed entry.
    pub fn holds_all(&self, member: i32) -> bool {
        self.place(member)
            .is_some_and(|at| self.books[at].has == self.committed.len())
    }

    /// The operator gives `member` up for good: it protects nothing from here on, as the
    /// steps of `docs/how-to/run-a-cluster.md` say.
    pub fn give_up(&mut self, member: i32) {
        self.given_up.insert(member);
    }

    fn place(&self, member: i32) -> Option<usize> {
        self.ids.iter().position(|&id| id == member)
    }

    fn now(&self, cluster: &Cluster) -> i64 {
        cluster.time_ms() - self.started_ms
    }

    /// The places of the members that `mask` makes voters, a bit for each in the rising
    /// order of the ids.
    fn places(&self, mask: i64) -> Vec<usize> {
        let mut rising = self.ids.clone();
        rising.sort_unstable();
        (0..self.ids.len())
            .filter(|&at| {
                let bit = rising.iter().position(|&id| id == self.ids[at]);
                bit.is_some_and(|bit| mask >> bit & 1 == 1)
            })
            .collect()
    }

    /// The voters of every member's string that were not given up.
    fn voters(&self, cluster: &Cluster) -> Vec<usize> {
        let members = self.ids.iter().filter_map(|&id| cluster.member(id));
        let all = self.places(members.fold(-1_i64, |all, member| all & member.voters()));
        let left = all.into_iter();
        left.filter(|&at| !self.given_up.contains(&self.ids[at]))
            .collect()
    }

    /// The entries of `member`'s log as far as it reports them.
    fn reported<'a>(cluster: &'a Cluster, member: i32) -> Vec<Lent<'a>> {
        let end = cluster.append_position(member).unwrap_or(0);
        let all = cluster.entries_held(member);
        all.take_while(|it| it.1 <= end).collect()
    }

    fn owned(cluster: &Cluster, member: i32, log: &[Lent<'_>]) -> Vec<Entry> {
        let (record, _) = cluster.record_of_terms(member).unwrap_or_default();
        log.iter()
            .map(|&(begin, end, bytes)| Entry {
                begin,
                end,
                bytes: bytes.into(),
                term: term_at(&record, begin),
            })
            .collect()
    }

    /// Writes down what `member` has, before it loses some of it.
    fn before_a_loss(&mut self, cluster: &Cluster, place: usize) -> usize {
        let id = self.ids[place];
        let log = Self::owned(cluster, id, &Self::reported(cluster, id));
        let recorded = self.books[place].recorded.clone();
        self.books[place].lost.push(Before { log, recorded });
        self.protected(cluster)
    }

    fn after_a_loss(&mut self, cluster: &Cluster, before: usize, how: String) {
        let left = self.protected(cluster);
        if left < before {
            self.gone.push(Gone {
                from: left,
                to: before,
                how: how.clone(),
            });
        }
        self.losses.push(how);
    }

    /// Starts `member` again on an empty log directory.
    pub fn wipe(&mut self, cluster: &mut Cluster, member: i32) {
        let Some(place) = self.place(member) else {
            return;
        };
        let before = self.before_a_loss(cluster, place);
        cluster.wipe(member);
        let lost = std::mem::take(&mut self.books[place].lost);
        self.books[place] = Book {
            lost,
            ..Book::default()
        };
        let at = self.now(cluster);
        self.after_a_loss(
            cluster,
            before,
            format!("member {member} its directory at {at}"),
        );
    }

    /// Deletes `member`'s recordings from `position` and starts it again on the rest.
    pub fn delete_recordings(&mut self, cluster: &mut Cluster, member: i32, position: i64) {
        let Some(place) = self.place(member) else {
            return;
        };
        let before = self.before_a_loss(cluster, place);
        cluster.delete_recordings_from(member, position);
        cluster.restart(member);
        let log = Self::reported(cluster, member);
        let book = &mut self.books[place];
        book.has = book.has.min(shared(&log, &self.committed));
        let told = shared(&log, &book.told);
        book.told.truncate(told);
        let at = self.now(cluster);
        self.after_a_loss(
            cluster,
            before,
            format!("member {member} its log from {position} at {at}"),
        );
    }

    /// Cuts the end of `member`'s log at `position` while it is stopped, with nothing left
    /// behind that says so, and starts it again (work item 856).
    pub fn cut_unseen(&mut self, cluster: &mut Cluster, member: i32, position: i64) {
        let Some(place) = self.place(member) else {
            return;
        };
        let before = self.before_a_loss(cluster, place);
        cluster.halt(member);
        cluster.truncate_log_unseen(member, position);
        cluster.restart(member);
        let log = Self::reported(cluster, member);
        let book = &mut self.books[place];
        book.has = book.has.min(shared(&log, &self.committed));
        let told = shared(&log, &book.told);
        book.told.truncate(told);
        let at = self.now(cluster);
        self.after_a_loss(
            cluster,
            before,
            format!("member {member} the end of its log from {position} at {at}, unseen"),
        );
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
            text: format!("{what}; protected by {kept_by:?}; lost before it: {lost}"),
            kept_by,
        });
    }

    /// Who took the committed entry at `index` from the last voter that protected it.
    fn last_of(&self, index: usize) -> String {
        let of = |gone: &&Gone| (gone.from..gone.to).contains(&index);
        let gone = self.gone.iter().rev().find(of);
        gone.map_or_else(
            || "no voter ever protected it".to_owned(),
            |gone| format!("the last to protect it lost it: {}", gone.how),
        )
    }

    /// The voters that protect the committed entry at `index`.
    fn protectors(&self, voters: &[usize], index: usize) -> Vec<i32> {
        let has = voters.iter().filter(|&&at| self.books[at].has > index);
        has.map(|&at| self.ids[at]).collect()
    }

    /// One step of the cluster, and the check after it.
    pub fn step(&mut self, cluster: &mut Cluster) {
        cluster.step();
        self.check(cluster);
    }

    pub fn check(&mut self, cluster: &Cluster) {
        let voters = self.voters(cluster);
        self.check_votes(cluster);
        for place in 0..self.ids.len() {
            self.check_leader(cluster, &voters, place);
        }
        self.note_records(cluster);
        self.check_words_of_reports(cluster);
        for place in 0..self.ids.len() {
            self.check_log(cluster, &voters, place);
        }
    }

    /// Reads every log once more, whether or not it changed.
    pub fn check_again(&mut self, cluster: &Cluster) {
        for book in &mut self.books {
            book.compared = None;
        }
        self.check(cluster);
    }

    fn check_votes(&mut self, cluster: &Cluster) {
        let cast: Vec<_> = cluster.votes_cast()[self.votes_read..].to_vec();
        self.votes_read += cast.len();
        for vote in cast {
            self.check_word_of_vote(cluster, vote.voter, vote.candidate, vote.term);
            let to = (vote.candidate, vote.run);
            let before = self.votes.entry((vote.voter, vote.term)).or_default();
            if before.contains(&to) {
                continue;
            }
            let others = before.clone();
            before.push(to);
            if let Some(place) = self.place(vote.voter) {
                let knows = &mut self.books[place].knows;
                knows.entry(vote.term).or_default().insert(to);
            }
            let first = others
                .iter()
                .find(|&&run| can_lead(cluster, run, vote.term));
            if let Some(&(first, run)) = first {
                let what = format!(
                    "member {} voted in term {} for member {first}'s run {run}, which can still \
                     lead it, and then for member {}'s run {}",
                    vote.voter, vote.term, vote.candidate, vote.run
                );
                self.find(cluster, Kind::VotedTwice, vec![first], &what);
            }
        }
    }

    fn check_leader(&mut self, cluster: &Cluster, voters: &[usize], place: usize) {
        let id = self.ids[place];
        let member = cluster.member(id).expect("a member");
        if member.role() != Role::Leader {
            return;
        }
        let (term, run) = (
            member.leadership_term_id(),
            (id, cluster.run(id).expect("a run")),
        );
        let before = self.led.entry(term).or_default();
        if before.contains(&run) {
            return;
        }
        let others = before.clone();
        before.push(run);
        let knows = self.books[place].knows.entry(term).or_default();
        let knew = knows.clone();
        knows.insert(run);
        if !others.is_empty() {
            let of = |&&at: &&usize| {
                let knows = if at == place {
                    Some(&knew)
                } else {
                    self.books[at].knows.get(&term)
                };
                knows.is_some_and(|knows| others.iter().any(|other| knows.contains(other)))
            };
            let kept_by: Vec<i32> = voters.iter().filter(of).map(|&at| self.ids[at]).collect();
            let what = format!("term {term} was led by the runs {others:?} and then by {run:?}");
            self.find(cluster, Kind::TermLedTwice, kept_by, &what);
        }
        let log: Vec<Lent<'_>> = cluster.entries_held(id).collect();
        let same = shared(&log, &self.committed);
        let protected = self.protected(cluster);
        if protected > 0 && !self.losses.is_empty() {
            self.at_stake += 1;
        }
        if self
            .told_in
            .get(same)
            .is_some_and(|&told_in| told_in < term)
        {
            let kept_by = self.protectors(voters, same);
            let what = format!(
                "member {id} leads term {term} without the entry at {}, committed in term {}{}",
                self.committed[same].begin,
                self.told_in[same],
                self.unprotected(same, &kept_by)
            );
            self.find(cluster, Kind::LeaderWithout, kept_by, &what);
        }
        let log = Self::owned(cluster, id, &log);
        self.elected.push(Elected { run, term, log });
    }

    fn unprotected(&self, index: usize, kept_by: &[i32]) -> String {
        if kept_by.is_empty() {
            format!(" ({})", self.last_of(index))
        } else {
            String::new()
        }
    }

    /// Notes each term that a record holds now and did not before, as stored from the run
    /// that led it last.
    fn note_records(&mut self, cluster: &Cluster) {
        for (place, &id) in self.ids.iter().enumerate() {
            let (record, _) = cluster.record_of_terms(id).expect("a member");
            let book = &mut self.books[place];
            for (term, _) in record {
                if book.recorded.insert(term)
                    && let Some(&run) = self.led.get(&term).and_then(|runs| runs.last())
                {
                    book.knows.entry(term).or_default().insert(run);
                }
            }
        }
    }

    fn check_log(&mut self, cluster: &Cluster, voters: &[usize], place: usize) {
        let id = self.ids[place];
        let appended = cluster.append_position(id).expect("a member");
        let commit = cluster.commit_position(id).expect("a member");
        let now = (
            cluster.run(id).expect("a member"),
            appended,
            commit,
            cluster.log_end(id),
            self.version,
            self.committed.len(),
        );
        if self.books[place].compared == Some(now) {
            return;
        }
        let log = Self::reported(cluster, id);
        let votes = voters.contains(&place);
        self.check_told(cluster, voters, place, &log);
        let claim = log.iter().take_while(|it| it.1 <= commit).count();
        self.check_claim(cluster, voters, place, &log[..claim]);
        let same = shared(&log, &self.committed);
        let has = self.books[place].has;
        if same < has {
            let entry = &self.committed[same];
            let what = format!(
                "the committed entry at {} of term {} was cut from member {id}'s log",
                entry.begin, entry.term
            );
            self.books[place].has = same;
            if votes {
                self.find(cluster, Kind::EntryCut, vec![id], &what);
            }
        } else {
            self.books[place].has = same;
        }
        self.books[place].compared = Some((
            now.0,
            now.1,
            now.2,
            now.3,
            self.version,
            self.committed.len(),
        ));
    }

    /// What the member was told before still stands in its log.
    fn check_told(&mut self, cluster: &Cluster, voters: &[usize], place: usize, log: &[Lent<'_>]) {
        let stands = shared(log, &self.books[place].told);
        let Some(entry) = self.books[place].told.get(stands).cloned() else {
            return;
        };
        let kept_by: Vec<i32> = if self
            .committed
            .get(stands)
            .is_some_and(|it| it.is(&(entry.begin, entry.end, &entry.bytes)))
        {
            self.protectors(voters, stands)
        } else {
            Vec::new()
        };
        let what = format!(
            "the entry at {} of term {}, which member {} was told is committed, left its log{}",
            entry.begin,
            entry.term,
            self.ids[place],
            self.unprotected(stands, &kept_by)
        );
        self.books[place].told.truncate(stands);
        self.find(cluster, Kind::ToldReplaced, kept_by, &what);
    }

    /// The entries that the member at `place` is told are committed, `claim`.
    fn check_claim(
        &mut self,
        cluster: &Cluster,
        voters: &[usize],
        place: usize,
        claim: &[Lent<'_>],
    ) {
        let id = self.ids[place];
        let told = self.books[place].told.len();
        if claim.len() <= told && claim.len() <= self.committed.len() {
            return;
        }
        let claimed = Self::owned(cluster, id, claim);
        let same = shared(claim, &self.committed);
        let mut from = same;
        if same < claim.len() && same < self.committed.len() {
            let leads = cluster.role(id) == Some(Role::Leader);
            let kept_by = self.protectors(voters, same);
            if claim.len() > told {
                let entry = &claimed[same];
                // A standby that kept the log of a history that every voter lost: a term
                // was led again since, and nobody asks a standby for its own.
                let twice = self.led.values().any(|runs| runs.len() > 1);
                let what = format!(
                    "member {id} was told of another committed entry at {}, of term {} and not \
                     {}{}",
                    entry.begin,
                    entry.term,
                    self.committed[same].term,
                    self.unprotected(same, &kept_by)
                );
                if !voters.contains(&place) && twice {
                    self.find(cluster, Kind::TwoHistories, Vec::new(), &what);
                } else {
                    self.find(cluster, Kind::EntryWrittenOver, kept_by.clone(), &what);
                }
            }
            if leads && kept_by.is_empty() {
                self.committed.truncate(same);
                self.told_in.truncate(same);
                self.version += 1;
                let end = claimed[same].begin;
                self.messages.retain(|_, &mut at| at < end);
                for book in &mut self.books {
                    book.has = book.has.min(same);
                }
            } else {
                from = claim.len();
            }
        }
        for entry in claimed.iter().skip(from) {
            self.commit(cluster, voters, place, entry);
        }
        if claimed.len() > told {
            self.highest_told = self.highest_told.max(claimed.last().map_or(0, |it| it.end));
            self.books[place].told = claimed;
        }
    }

    /// An entry is told as committed for the first time, to the member at `place`.
    fn commit(&mut self, cluster: &Cluster, voters: &[usize], place: usize, entry: &Entry) {
        let id = self.ids[place];
        let index = self.committed.len();
        self.committed.push(entry.clone());
        self.version += 1;
        for &at in voters {
            if self.books[at].has == index && holds(&Self::reported(cluster, self.ids[at]), entry) {
                self.books[at].has = index + 1;
            }
        }

        // Promise 3.
        let term = cluster.member(id).expect("a member").leadership_term_id();
        self.told_in.push(term);
        let leads = |id: &i32| {
            let member = cluster.member(*id).expect("a member");
            member.role() == Role::Leader && member.leadership_term_id() == term
        };
        let leader = self.ids.iter().copied().find(leads).unwrap_or(id);
        let string = self.places(cluster.member(leader).expect("a member").voters());
        let had = |&&at: &&usize| {
            let book = &self.books[at];
            (book.recorded.contains(&term) && holds(&Self::reported(cluster, self.ids[at]), entry))
                || book
                    .lost
                    .iter()
                    .any(|before| before.recorded.contains(&term) && held(&before.log, entry))
        };
        let held_by: Vec<i32> = string.iter().filter(had).map(|&at| self.ids[at]).collect();
        if held_by.len() < quorum(string.len()) {
            let what = format!(
                "member {id} was told in term {term} that the entry at {} of term {} is \
                 committed, which only {held_by:?} had held, of {} voters",
                entry.begin,
                entry.term,
                string.len()
            );
            self.find(cluster, Kind::NotHeld, vec![leader], &what);
        }

        // Promise 1, for a leader that was elected before the entry was told, while a voter
        // still protects that leader's term: one that every voter lost binds nobody.
        let without = self.elected.iter().find_map(|elected| {
            if elected.term <= term || held(&elected.log, entry) {
                return None;
            }
            let knows = |&&at: &&usize| {
                let knows = self.books[at].knows.get(&elected.term);
                knows.is_some_and(|runs| runs.contains(&elected.run))
            };
            let by: Vec<i32> = voters
                .iter()
                .filter(knows)
                .map(|&at| self.ids[at])
                .collect();
            (!by.is_empty()).then_some((elected.run, elected.term, by))
        });
        if let Some((run, later, by)) = without {
            let what = format!(
                "the entry at {} was told as committed in term {term} to member {id} after \
                 {run:?} led term {later} without it",
                entry.begin
            );
            self.find(cluster, Kind::ToldTooLate, by, &what);
        }

        // Promise 5.
        if !cluster.appended_in(entry.term, entry.begin, entry.end, &entry.bytes) {
            let what = format!(
                "no leader of term {} appended the entry at {} that member {id} was told is \
                 committed",
                entry.term, entry.begin
            );
            self.find(cluster, Kind::NotWritten, vec![id], &what);
        }
        if let Ok(Message::SessionMessage { payload, .. }) =
            Message::parse(Stream::Log, &entry.bytes)
            && let Some(first) = self.messages.insert(payload.to_vec(), entry.begin)
        {
            let what = format!(
                "one message of a client is committed at {first} and at {}",
                entry.begin
            );
            self.find(cluster, Kind::StandsTwice, vec![id], &what);
        }
    }
}

/// Whether `run` can still lead `term`: it leads it, or stands in it.
fn can_lead(cluster: &Cluster, (id, run): Run, term: i64) -> bool {
    cluster.run(id) == Some(run)
        && cluster
            .member(id)
            .is_some_and(|member| match member.role() {
                Role::Leader => member.leadership_term_id() == term,
                Role::Candidate => {
                    cluster.record_of_terms(id).map(|(_, stored)| stored) == Some(term)
                }
                Role::Follower => false,
            })
}
