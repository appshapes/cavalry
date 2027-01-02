//! The consensus module: one member's [`Consensus`] run over a driver, as a client of
//! it (ADR 0063). It gives the core its [`Io`] through the commands every program
//! uses: the consensus messages on a publication to each peer and a subscription of
//! its own, the leader's log as a publication with every other member as a
//! destination, created at the term's base log position, and a recording of it that
//! begins there, a follower's log as a subscription with a recording armed on it, and
//! the record of terms in the `terms` file of the member's log directory. What the
//! core counts it stores in counters it adds to the driver's counters file, where
//! `cavalry doctor` reads them.
//!
//! One thread drives a module: [`ConsensusModule::do_work`] once per duty cycle. A
//! cycle reads the clock once, allocates nothing and sends no command; the commands, a
//! round trip each, come at the member's start, where its election adds, leaves or
//! gives up the log, where a leader starts or stops a replay for a member that is
//! behind (ADR 0091), where a member that is behind subscribes on its `catchup`
//! endpoint for a replay or removes that subscription (ADR 0094), and where a member
//! truncates its log (ADR 0095). One cycle more leaves the rule: the one in which a
//! member names a recording of its log writes the file of the log's recordings in the
//! driver directory, for the member's service, before the counter holds the id (ADR
//! 0103).
//!
//! The module serves its member's sessions in the same cycle (ADR 0115, ADR 0116): it
//! reads the ingress stream on the member's `ingress` endpoint, answers on egress
//! publications, and reads the member's own committed log on the log replay stream
//! for the entries that open and close a session. Those cycles send a command too
//! where a session connects, closes or is answered, where the member begins to lead
//! or stops, and where its read of its log is opened again at a recording's end.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use cavalry_client::{
    Action, ArmedRecording, Cavalry, ClientError, CommittedLog, Counter, Fault, Flags, Offer,
    Publication, Recording, Replay, Subscription,
};
use cavalry_log::catalog::{CatalogError, CatalogReader};
use cavalry_log::layout::State;
use cavalry_log::recordings::{ListedRecording, RecordingsError, RecordingsFile};
use cavalry_log::snapshots::{SnapshotsError, SnapshotsFile};
use cavalry_log::terms::{NO_RECORDING, TermsError, TermsFile};
use cavalry_proto::client_protocol::{ErrorCode, FOLLOW_LENGTH, ReplayStopReason};
use cavalry_proto::cluster::{
    CONSENSUS_STREAM_ID, ClusterAction, EGRESS_STREAM_ID, EMPTY_MEMBER, Endpoint,
    INGRESS_STREAM_ID, LOG_RECORDINGS_FILE_PREFIX, LOG_RECORDINGS_TMP_SUFFIX, LOG_REPLAY_STREAM_ID,
    LOG_STREAM_ID, LogRecording, LogRecordingsError, MAX_LOG_RECORDINGS_LENGTH, MAX_MEMBERS,
    MAX_TIMER_EVENTS_PER_DUTY_CYCLE, MembersError, Message, PROTOCOL_VERSION,
    SERVICE_SNAPSHOT_STREAM_ID, SNAPSHOT_STREAM_ID, Stream, parse_members, write_log_recordings,
};
use cavalry_proto::udp::UDP_TERM_LENGTH;
use cavalry_shm::counters::CounterId;
use cavalry_shm::counters::generated::{
    CLUSTER_APPEND_POSITION, CLUSTER_COMMIT_POSITION, CLUSTER_ELECTION_CAUSE,
    CLUSTER_ELECTION_STATE, CLUSTER_FLOOR_ANSWER, CLUSTER_IMAGES_BEYOND_BOUND, CLUSTER_IMAGES_GONE,
    CLUSTER_LEADER_MEMBER_ID, CLUSTER_LEADERSHIP_TERM_ID, CLUSTER_LOG_RECORDING_ID,
    CLUSTER_LOG_RECORDINGS_FORGOTTEN, CLUSTER_LOG_RECORDINGS_LISTED,
    CLUSTER_LOG_RECORDINGS_TURNED_AWAY, CLUSTER_LOG_RECORDINGS_UNSYNCED,
    CLUSTER_LOG_RECORDINGS_UNWRITTEN, CLUSTER_MESSAGES_REJECTED, CLUSTER_PROTOCOL_VERSION,
    CLUSTER_ROLE, CLUSTER_SESSIONS, CLUSTER_STANDBY, CLUSTER_TRUNCATION_OWED,
    CLUSTER_TRUNCATIONS_FINISHED, CLUSTER_VOTE_FLOOR, CLUSTER_VOTERS, CLUSTER_VOTERS_UNHEARD,
    COUNTERS,
};

use crate::consensus::{
    Clock, Consensus, Counts, ElectionState, Io, Log, MembersRefused, Refused, ReplayStopped, Role,
    base_above, candidate_term_at_start, floor_at_start, term_at_or_below, terms_above,
};
use crate::sessions::OpenSession;
use crate::sessions::{EGRESS_SLOTS, Ingress, Leadership, SessionCounts, SessionIo, Sessions};
use crate::snapshot::{
    self, ModuleSnapshot, OpenError, SERVICE_ACK_LIMIT, ServiceSnapshotCounts, SnapshotCounts,
    SnapshotDue,
};
use crate::timers::{ModuleTimers, TimerCounts};
use crate::toggle::ControlToggle;

/// The longest payload [`ConsensusModule::offer`] takes: what one frame of the log
/// carries after the frame header and the session message header, at the UDP
/// transport's MTU length of 1,408 bytes. An entry is one frame in this version, so
/// that no entry lies across the commit position. It is a client's session message's
/// bound too: a longer one is [`Ingress::Rejected`].
pub const MAX_PAYLOAD_LENGTH: usize = 1408 - 32 - 32;

/// How many consensus messages one duty cycle reads.
const CONSENSUS_POLL_LIMIT: usize = 16;

/// How many fragments of the log one duty cycle of a follower's module reads past.
const LOG_POLL_LIMIT: usize = 64;

/// How many messages of the ingress stream one duty cycle takes.
const INGRESS_POLL_LIMIT: usize = 16;

/// How many entries of its own committed log one duty cycle hands to the member's
/// sessions.
const SESSION_LOG_POLL_LIMIT: usize = 64;

/// The longest list of the members' ingress endpoints, `<id>=<host:port>` for each
/// member separated by `,`, that a redirect carries in one frame of the egress
/// stream: the MTU length of 1,408 bytes less the frame header, the message header,
/// the session event's fields and the length of its detail. A members string that
/// lists more is [`RaftError::IngressEndpoints`].
pub const MAX_INGRESS_ENDPOINTS_LENGTH: usize = 1408 - 32 - 8 - 44 - 4;

/// How long a member leaving the log waits for its recording's stop position.
const STOP_TIMEOUT: Duration = Duration::from_secs(1);
/// How many of the recordings of the log it has stopped a member keeps for replays:
/// the last this many, the oldest forgotten when one more stops (ADR 0091).
const KEPT_RECORDINGS: usize = 1024;

/// How many recordings of earlier runs' log publications a member that leads holds while it
/// asks for the recording of its own ([`Io::add_log`]; ADR 0231). Each is of a run of this
/// member whose process was killed within the driver's client liveness timeout, 10 s.
const TURNED_AWAY_RECORDINGS: usize = 16;
/// No sync asked for yet: no position a recording has written.
const NO_SYNC_ASKED: i64 = -1;
/// The snapshot interval: how far a leader's log grows past the last cluster action
/// that asked for a snapshot before the leader appends the next, 256 MiB
/// (`spec/cluster.md`, "Values"; ADR 0129).
pub const SNAPSHOT_INTERVAL: i64 = 256 << 20;

const DOC: &str = cavalry_proto::doc_url!("reference/cluster", "roles-and-the-election");
const DOC_MEMBERS: &str = cavalry_proto::doc_url!("reference/cluster", "members-and-streams");
const DOC_LOG: &str = cavalry_proto::doc_url!("reference/cluster", "the-log");
const DOC_LOG_RECORDINGS: &str =
    cavalry_proto::doc_url!("reference/cluster", "the-logs-recordings");
const DOC_KEPT_LOG: &str = cavalry_proto::doc_url!("reference/durable-log", "log-recordings");
const DOC_HOLD: &str = cavalry_proto::doc_url!("reference/durable-log", "the-driver");
/// How a member's log directory is copied to another disk, so that the copy is on it.
const DOC_COPY: &str =
    cavalry_proto::doc_url!("how-to/run-a-cluster", "copy-a-members-log-directory");
/// What an operator does with a member whose log directory is lost (`spec/cluster.md`,
/// "A member that lost its log"; ADR 0145), the words of each refusal that leaves a
/// member out of the cluster for want of the log directory it had.
const ON_A_NEW_LOG_DIRECTORY: &str = "start the member on a new log directory: it replicates \
     the log, and it withholds its vote and seeks no leadership until it has caught up past \
     the floor cluster.vote_floor holds and past its leader's answer, and joined its leader's \
     live log, which clears it. It takes \
     that leader only once it has heard every other member, so while one is stopped it \
     waits, and cluster.leaders_withheld rises: start the stopped member on the log \
     directory it kept. It catches up only from a leader whose log begins at position 0. \
     Where no other member's log does, leave the member stopped: the cluster goes on while a \
     quorum of the others runs. To have every member again then, stop every member and \
     start the cluster again as \
     a new cluster, every member on a new log directory: that gives up everything the \
     cluster has committed. Keep the old log directories, which hold the only copies, and \
     start no member of the new cluster on one of them";

/// A poll's answer with an image the driver refused (ADR 0190), and with one that went
/// before its stream was known to be read to its end ([`Fault::UNREAD`],
/// [`Fault::END_NOT_SEEN`]; ADR 0220), passed over as a poll that read nothing.
///
/// An image that went is a peer, a cluster client or a service that stopped or was cut
/// off. What the member did not read of it, it takes as not sent: an election's timeouts
/// act on a peer that is silent, a client's offer is not a commit, a service tells its
/// timers again, and the member's log is its recording and not its read of the image,
/// whose going the election is told ([`LogImage::Gone`]). So a peer's loss is no fault
/// of this member's duty cycle. The image is out of the subscription already, and the
/// next poll reads the others.
///
/// The member does not stop for a refused image: a refused image of the
/// consensus stream or the log is a peer this member does not hear, and one of the
/// ingress stream a cluster client whose session never opens, each of which looks
/// like a partition, and the protocol's own timeouts report it, election and connect.
/// The driver counted the refusal, `driver.registry_full`. A member stopped by a
/// cluster client that connected while its driver was full would be the leader taken
/// down by that client. A snapshot's load passes it over too. When the refused image
/// was the load's own replay's, the load ends with nothing read, as for any replay
/// that plays nothing to it: at the replay's end, if the driver ends it first for want
/// of a subscriber, or else at the load's deadline, 5 s from its start, which stops
/// the replay.
///
/// Two more are passed over and counted, in `reads` (ADR 0223). An image beyond the 256
/// that a subscription holds ([`Fault::ImagesFull`]) is a publication nobody reads: the
/// ones that were there first are read on, and a member that faulted instead would pause
/// for each while its client's queue of images fills, and a full one closes the client.
/// And an image that was gone before this client read its announcement
/// ([`Fault::GONE`]) is a peer or a client that left while the member was held up. What
/// still fails the duty cycle is an image whose frame fails a check, and a client that
/// is closed.
pub(crate) fn passed_over<T: Default>(
    polled: Result<T, Fault>,
    reads: &mut ReadCounts,
) -> Result<T, Fault> {
    let passed = match polled {
        Err(Fault::ImagesFull { .. }) => {
            reads.beyond_bound = reads.beyond_bound.saturating_add(1);
            T::default()
        }
        Err(Fault::Image {
            reason: Fault::GONE,
            ..
        }) => {
            reads.gone = reads.gone.saturating_add(1);
            T::default()
        }
        Err(
            Fault::ImageRefused { .. }
            | Fault::Image {
                reason: Fault::UNREAD | Fault::END_NOT_SEEN,
                ..
            },
        ) => T::default(),
        other => return other,
    };
    reads.passed = reads.passed.saturating_add(1);
    Ok(passed)
}

/// What a member's polls passed over (ADR 0223).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ReadCounts {
    /// `cluster.images_beyond_bound`.
    pub(crate) beyond_bound: u64,
    /// `cluster.images_gone`.
    pub(crate) gone: u64,
    /// Every fault that [`passed_over`] passed over, the two above among them. Each was a
    /// poll that took one fault and read no message, so a duty cycle counts it as work:
    /// what waits behind it is then read at once, and not after the caller has idled.
    passed: u64,
}

impl ReadCounts {
    /// How many faults were passed over since `before` was read.
    fn passed_since(&self, before: &Self) -> usize {
        usize::try_from(self.passed.saturating_sub(before.passed)).unwrap_or(usize::MAX)
    }
}

/// Why a consensus module did not start, or stopped.
#[derive(Debug)]
pub enum RaftError {
    /// The members string was refused.
    Members(MembersError),
    /// The member id is not one of the string's.
    Member(MembersRefused),
    /// The member's record of its log's recordings, the `log-recordings` file in its
    /// log directory, could not be read or written (`spec/durable-log.md`, "Log
    /// recordings"; ADR 0108). At a start the member does not start. In a duty cycle
    /// the recording that was to join the member's log is no part of it yet, and the
    /// next cycle writes the record again.
    Recordings(RecordingsError),
    /// The member's record of its snapshots, the `snapshots` file in its log
    /// directory, could not be read or written (`spec/durable-log.md`, "Snapshots";
    /// ADR 0128). At a start the member does not start. In a duty cycle the snapshot
    /// that was to be listed is no snapshot, and the next cluster action asks for
    /// one again.
    Snapshots(SnapshotsError),
    /// The member's log directory holds a log and no record of its terms
    /// (`spec/cluster.md`, "A member's start"; ADR 0104, ADR 0108): the `terms` file
    /// was removed or replaced, and with it went the terms of the log and the votes
    /// the member cast. Either the file is not there and the catalog holds a
    /// recording of the log's stream, or the file holds no term and the member's
    /// record of its recordings names a log. A member records a term before it
    /// records an entry, and a truncation that deletes every term has cut the log to
    /// nothing first, so no stop leaves either.
    TermsLost {
        /// A recording of the log that the directory holds: the first of the log's
        /// stream in the catalog where no `terms` file is there, else the first the
        /// member's record of its recordings names, −1 where it names none.
        recording_id: i64,
        /// Where the log the member's record of its recordings names ends; −1 where
        /// no `terms` file is there, and that record is not read.
        log_end: i64,
    },
    /// The member's log does not reach back to where its start reads it from
    /// (`spec/cluster.md`, "A member's start"; ADR 0108, ADR 0130): the member forgot
    /// a recording of its log while it ran, or would forget one as it started, or
    /// the recordings were purged, and no snapshot that the member can read is of a
    /// position at or above where the log now begins. A start reads the log from
    /// its newest snapshot's position into the module's own state, from position 0
    /// with no snapshot, so the member does not start.
    LogForgotten {
        /// Where the recordings the member would start on begin: the floor position
        /// of its record, or where the 1,024 newest of them begin.
        floor_position: i64,
        /// Where the start reads the log from: the log position of the newest
        /// snapshot it could read, 0 with none.
        from_position: i64,
        /// How many recordings that hold bytes the record names.
        recordings: usize,
        /// How many snapshots, newer than the one at `from_position`, the start
        /// could not read and passed over. Above 0, one of them may be a snapshot
        /// that the driver did not play back in time, which the next start reads.
        snapshots_passed_over: u64,
    },
    /// The catalog in the member's log directory does not hold the member's log as
    /// its record of the log's recordings names it (`spec/cluster.md`, "A member's
    /// start"; ADR 0108): the directory is not as the member left it, and the member
    /// does not start on a log it cannot vouch for.
    ListedRecording {
        /// The recording the record names.
        recording_id: i64,
        /// Where the record says it begins.
        listed_start: i64,
        /// What the catalog holds instead.
        found: ListedFound,
    },
    /// The member's log ends below where its start reads it from, and the catalog
    /// holds every recording that the member's record of the log's recordings names
    /// (`spec/cluster.md`, "A member's start"; ADR 0130). That position is the log
    /// position of the snapshot the start took its state from. The member read its
    /// log to it as committed, and a truncation never cuts a committed entry (ADR
    /// 0083), so the end of the member's log was cut, as by a `truncate recording`,
    /// or the record and the catalog are older than the snapshot. The member does
    /// not start on a log shorter than the one it reported. With the record's last
    /// recordings gone from the catalog the refusal is
    /// [`RaftError::ListedRecording`] with [`ListedFound::EndsBelowSnapshot`], which
    /// names the first of them.
    LogShort {
        /// Where the recordings the record names end.
        end_position: i64,
        /// The log position of the snapshot the start took its state from.
        from_position: i64,
    },
    /// Another process holds the lock a consensus module takes on the member's log
    /// directory, normally another module (`spec/durable-log.md`, "The driver"; ADR
    /// 0152). A module holds its log directory for its life by an
    /// exclusive advisory lock of the operating system on the directory itself, taken at
    /// its start before it reads or writes any of its files, and the operating system
    /// drops the lock when the module's process ends, however it ends. A module of any
    /// member id is refused, in this process or another: a log directory holds one
    /// member's files, and two modules would each write them from their own copy. The
    /// start wrote nothing.
    LogDirectoryHeld {
        /// The log directory.
        log_dir: PathBuf,
    },
    /// The member's log directory could not be opened, or its filesystem refused the
    /// lock by which the module holds it ([`RaftError::LogDirectoryHeld`]). The start
    /// wrote nothing.
    LogDirectoryLock {
        /// The log directory.
        log_dir: PathBuf,
        /// What was being done: `open` or `lock`.
        what: &'static str,
        /// The operating system's reason.
        source: std::io::Error,
    },
    /// The `terms` file could not be read or written.
    Terms(TermsError),
    /// The driver's catalog could not be read in the member's log directory, at the
    /// member's start or when a recording of the log was handed over, or its slot for
    /// that recording is empty or holds a recording of another session or stream,
    /// which is `unknown`: the member takes where a recording begins from it, and a
    /// catalog that is not its driver's would give another recording's (ADR 0093).
    Catalog(CatalogError),
    /// The driver refused a command, or the client is closed.
    Client(ClientError),
    /// A poll of the consensus stream or of the log stopped: an image that failed a
    /// check, or a client that is closed. What says only that one
    /// image is not read, or went, is not one, and the module goes on: an image the
    /// driver refused (ADR 0190), one that went before its end (ADR 0220), one beyond
    /// the 256 and one that was gone (ADR 0223).
    Poll(Fault),
    /// A step this version does not take.
    Unsupported {
        /// What was asked.
        what: &'static str,
    },
    /// The member leads, and its driver still holds the log publications of 16 or more
    /// earlier runs of it: the member holds the recordings of 16, the most it holds while
    /// it asks for that of its own, and asks for no more (ADR 0231). Nothing is appended.
    EarlierPublications {
        /// How many recordings of them it holds.
        held: usize,
    },
    /// The payload offered is longer than [`MAX_PAYLOAD_LENGTH`].
    PayloadTooLong {
        /// Its length.
        length: usize,
    },
    /// The members' ingress endpoints, as a redirect lists them, are longer than one
    /// frame of the egress stream carries ([`MAX_INGRESS_ENDPOINTS_LENGTH`]): the
    /// member does not start.
    IngressEndpoints {
        /// Their length as a redirect lists them.
        length: usize,
    },
    /// The offer was refused by the member's state; offer again as the reason says.
    Offer(Refused),
    /// The leader's log publication refused an entry for a reason that waiting does
    /// not mend (`spec/cluster.md`, "The log"): the stream is at the largest position
    /// its term length allows, the member's client is closed, or the entry is longer
    /// than one frame of the publication carries, which the module's own bounds
    /// refuse first: [`MAX_PAYLOAD_LENGTH`] for an offer and for a client's session
    /// message alike. Back
    /// pressure, a log no member has joined yet and a term that rotated are not this
    /// error: the entry is not appended, and the leader appends it again.
    Append {
        /// The publication's refusal.
        refusal: Offer,
    },
    /// A member leaving the log stopped the recording it held, and 1 s later had not
    /// read where the recording stopped. It holds the recording still, in init, and the
    /// next duty cycle stops it again. No duty cycle waits for a stop: each one that
    /// finds the stop not yet read returns, and this is the error of the first to
    /// find it a second old.
    StopTimeout {
        /// The recording held.
        recording_id: i64,
    },
    /// A member's start stopped a recording that its record of its log's recordings
    /// names and that was still being made, the driver having run on while the
    /// member was away, and 1 s later the catalog did not show where the recording
    /// stopped (`spec/cluster.md`, "A member's start"; ADR 0108). The member does
    /// not start. The recordings the start had stopped before it stay stopped, and
    /// nothing else was changed, so a start asked again does the same.
    StartStopTimeout {
        /// The recording the start stopped.
        recording_id: i64,
    },
    /// The file of the member's log's recordings could not be written in the driver
    /// directory (`spec/cluster.md`, "The log's recordings"; ADR 0103). The member
    /// names no recording to its service until a later duty cycle has written it,
    /// and every cycle until then returns this error after it has done its work.
    /// What calls `do_work` decides how long that may last: `cavalry run` tries a
    /// cycle that fails again every 100 ms and gives the member up after 10 s.
    LogRecordings {
        /// The file, or the name it is written under before it is renamed.
        path: PathBuf,
        /// The error.
        source: std::io::Error,
    },
}

/// What a member's start found in the catalog in place of a recording its record of
/// the log's recordings names ([`RaftError::ListedRecording`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListedFound {
    /// A recording under that id that begins elsewhere or is of another stream: the
    /// catalog is not the one the record was written beside.
    Other {
        /// Where the catalog says it begins.
        start_position: i64,
        /// The stream the catalog says it is of.
        stream_id: i32,
    },
    /// A recording the driver found damaged, state 2 in the catalog.
    Invalid,
    /// No recording, while the catalog holds one the record names after it. A
    /// truncation purges a member's recordings from the last one back, so the ones
    /// a stop in the middle of it left missing are the record's last.
    Missing,
    /// A recording that begins past where the ones before it end.
    Gap {
        /// Where the recordings before it end.
        end_position: i64,
    },
    /// No recording, and none of the ones the record names after it either, where
    /// the recordings before it end below the position the start reads its log from,
    /// that of the snapshot it took its state from (ADR 0130). The member read its
    /// log to that position as committed, and a truncation never cuts a committed
    /// entry, so this is no truncation that a stop cut short: recordings of the
    /// member's log at or above the snapshot's position were removed.
    EndsBelowSnapshot {
        /// Where the recordings before it end.
        end_position: i64,
        /// The log position of the snapshot the start took its state from.
        from_position: i64,
    },
}

impl RaftError {
    /// The reason's name: `members`, `member`, `recordings`, `snapshots`,
    /// `terms-lost`, `log-forgotten`, `listed-recording`, `log-short`,
    /// `log-directory-held`, `log-directory-lock`, `terms`, `catalog`, `client`,
    /// `poll`, `unsupported`, `payload-too-long`, `ingress-endpoints`, `offer`,
    /// `append`, `earlier-publications`, `stop-timeout`, `start-stop-timeout` or
    /// `log-recordings`.
    pub const fn reason(&self) -> &'static str {
        match self {
            RaftError::Members(_) => "members",
            RaftError::Member(_) => "member",
            RaftError::Recordings(_) => "recordings",
            RaftError::Snapshots(_) => "snapshots",
            RaftError::TermsLost { .. } => "terms-lost",
            RaftError::LogForgotten { .. } => "log-forgotten",
            RaftError::ListedRecording { .. } => "listed-recording",
            RaftError::LogShort { .. } => "log-short",
            RaftError::LogDirectoryHeld { .. } => "log-directory-held",
            RaftError::LogDirectoryLock { .. } => "log-directory-lock",
            RaftError::Terms(_) => "terms",
            RaftError::Catalog(_) => "catalog",
            RaftError::Client(_) => "client",
            RaftError::Poll(_) => "poll",
            RaftError::Unsupported { .. } => "unsupported",
            RaftError::PayloadTooLong { .. } => "payload-too-long",
            RaftError::IngressEndpoints { .. } => "ingress-endpoints",
            RaftError::Offer(_) => "offer",
            RaftError::Append { .. } => "append",
            RaftError::EarlierPublications { .. } => "earlier-publications",
            RaftError::StopTimeout { .. } => "stop-timeout",
            RaftError::StartStopTimeout { .. } => "start-stop-timeout",
            RaftError::LogRecordings { .. } => "log-recordings",
        }
    }
}

impl core::fmt::Display for RaftError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let reason = self.reason();
        match self {
            RaftError::Members(error) => {
                write!(f, "member refused ({reason}): {error}; see {DOC_MEMBERS}")
            }
            RaftError::Member(error) => write!(f, "member refused ({reason}): {error}"),
            RaftError::Recordings(error) => write!(f, "member stopped ({reason}): {error}"),
            RaftError::Snapshots(error) => write!(f, "member stopped ({reason}): {error}"),
            RaftError::TermsLost {
                recording_id,
                log_end,
            } => {
                write!(
                    f,
                    "member refused ({reason}): the member's log directory holds "
                )?;
                if *log_end >= 0 {
                    write!(
                        f,
                        "its log to position {log_end}, and its record of terms, the \
                         `terms` file, holds no term: that file was removed or replaced"
                    )?;
                } else {
                    write!(
                        f,
                        "recording {recording_id} of a cluster's log and no `terms` file: \
                         that file was removed"
                    )?;
                }
                write!(
                    f,
                    ". The terms of the log and the votes the member cast were in it, and \
                     the member does not start without them. Start it with the log \
                     directory it had, whole, as its driver left it. If the file is lost, \
                     {ON_A_NEW_LOG_DIRECTORY}. Do not put an older copy of the file in its \
                     place: the member would vote with an older record than the votes it \
                     cast; see {DOC}"
                )
            }
            RaftError::LogForgotten {
                floor_position,
                from_position,
                recordings,
                snapshots_passed_over,
            } => {
                write!(
                    f,
                    "member refused ({reason}): the member's record of its log's \
                     recordings, the `log-recordings` file in its log directory, "
                )?;
                if *recordings > KEPT_RECORDINGS {
                    write!(
                        f,
                        "names {recordings} recordings that hold a part of its log, and a \
                         member keeps {KEPT_RECORDINGS}: the member would forget the \
                         oldest, and the ones it keeps begin at position {floor_position}"
                    )?;
                } else if *from_position > 0 {
                    write!(f, "begins at position {floor_position}")?;
                } else {
                    write!(
                        f,
                        "begins at position {floor_position} and not at 0: the recordings \
                         of its log below it are forgotten or purged"
                    )?;
                }
                if *from_position > 0 {
                    write!(
                        f,
                        ", and the newest snapshot the member can read is of position \
                         {from_position}, below that"
                    )?;
                } else {
                    write!(f, ", and the member has no snapshot it can read")?;
                }
                if *snapshots_passed_over > 0 {
                    write!(
                        f,
                        ". Snapshots that the start could not read, and passed over: \
                         {snapshots_passed_over}. A snapshot that the driver did not play \
                         back within 5 s, as on a loaded host, is one such: start the \
                         member once more before anything else"
                    )?;
                }
                write!(
                    f,
                    ". A member that starts reads its log from its newest snapshot's \
                     position, or from position 0 with none, which this \
                     one cannot, so it does not start: its log directory no longer \
                     holds the log from there, so {ON_A_NEW_LOG_DIRECTORY}; see \
                     {DOC_KEPT_LOG}"
                )
            }
            RaftError::ListedRecording {
                recording_id,
                listed_start,
                found,
            } => {
                write!(
                    f,
                    "member refused ({reason}): the member's record of its log's \
                     recordings, the `log-recordings` file in its log directory, names \
                     recording {recording_id} as part of its log from position \
                     {listed_start}, and the `catalog` beside it holds "
                )?;
                match found {
                    ListedFound::Other {
                        start_position,
                        stream_id,
                    } => write!(
                        f,
                        "under that id a recording of stream {stream_id} that begins at \
                         {start_position}: the two files are not of one directory"
                    )?,
                    ListedFound::Invalid => write!(
                        f,
                        "that recording as damaged, state 2, which `cavalry doctor` names"
                    )?,
                    ListedFound::Missing => write!(
                        f,
                        "no such recording, and holds one the record names after it: \
                         a recording of the member's log was removed"
                    )?,
                    ListedFound::Gap { end_position } => write!(
                        f,
                        "the recordings before it ending at {end_position}, below where \
                         it begins: part of the member's log is gone"
                    )?,
                    ListedFound::EndsBelowSnapshot {
                        end_position,
                        from_position,
                    } => write!(
                        f,
                        "no such recording, and none of the ones the record names after \
                         it, so the member's log would end at {end_position}, below \
                         position {from_position} of the newest snapshot the member can \
                         read. The member had read its log to that position as \
                         committed, and a truncation never cuts a committed entry: a \
                         recording of the member's log at or above its snapshot's \
                         position was removed, as by a `purge recording` of one too many"
                    )?,
                }
                write!(
                    f,
                    ". The member does not start on a log it cannot vouch for. Start it \
                     with the log directory it had, whole, as its driver left it. If that \
                     directory is lost or damaged, {ON_A_NEW_LOG_DIRECTORY}; see \
                     {DOC_KEPT_LOG}"
                )
            }
            RaftError::LogShort {
                end_position,
                from_position,
            } => write!(
                f,
                "member refused ({reason}): the member's record of its log's recordings, \
                 the `log-recordings` file in its log directory, names a log that the \
                 `catalog` beside it holds whole, and that log ends at {end_position}, \
                 below position {from_position} of the newest snapshot the member can \
                 read. The member had read its log to that position as committed, and \
                 a truncation never cuts a committed entry: the end of the member's \
                 log was cut, as by a `truncate recording`, or the two files are older \
                 than the snapshot. The member does not start on a log it cannot vouch \
                 for. Start it with the log directory it had, whole, as its driver \
                 left it. If that directory is lost or damaged, \
                 {ON_A_NEW_LOG_DIRECTORY}; see {DOC_KEPT_LOG}"
            ),
            RaftError::Terms(error) => write!(f, "member stopped ({reason}): {error}"),
            RaftError::Catalog(error) => write!(
                f,
                "member stopped ({reason}): {error}. The member reads where each of its \
                 recordings of the log begins from the catalog in its log directory, \
                 which must be its driver's. Start the member with the log directory its \
                 driver was started with. If that is the directory it has, the catalog \
                 there could not be read, and the error above names the file and the \
                 cause; see {DOC_MEMBERS}"
            ),
            RaftError::Client(error) => write!(f, "member stopped ({reason}): {error}"),
            RaftError::Poll(fault) => write!(f, "member stopped ({reason}): {fault}"),
            RaftError::Unsupported { what } => write!(
                f,
                "member stopped ({reason}): {what} is not in this version; start the cluster \
                 as a new cluster, every member on a new log directory; see {DOC}"
            ),
            RaftError::PayloadTooLong { length } => write!(
                f,
                "offer refused ({reason}): the payload is {length} bytes and an entry carries \
                 at most {MAX_PAYLOAD_LENGTH}; send it in parts of that length; see {DOC}"
            ),
            RaftError::IngressEndpoints { length } => write!(
                f,
                "member refused ({reason}): the members' ingress endpoints are {length} \
                 bytes as a redirect lists them, `<id>=<host:port>` for each member, and \
                 one frame of the egress stream carries {MAX_INGRESS_ENDPOINTS_LENGTH}; \
                 name the members' hosts by address or by shorter names in the members \
                 string; see {DOC_MEMBERS}"
            ),
            RaftError::Offer(refused) => write!(f, "{refused}"),
            RaftError::Append { refusal } => {
                write!(
                    f,
                    "member stopped ({reason}): the leader's log publication refused an \
                     entry, {}: ",
                    refusal.reason()
                )?;
                match refusal {
                    Offer::MaxPositionExceeded => write!(
                        f,
                        "the cluster's log is at the largest position its term length \
                         allows, and no leader can append past it. This version takes no \
                         snapshot to begin a new log from: stop every member, and start \
                         the cluster again as a new cluster, every member on a new log \
                         directory"
                    )?,
                    Offer::Closed => write!(
                        f,
                        "the member's client is closed, because its driver stopped \
                         answering it or was closed. Run `cavalry doctor` on the member's \
                         driver directory to see whether the driver runs, and start the \
                         member again: it starts on the log directory it kept, and the \
                         other members elect a leader meanwhile"
                    )?,
                    Offer::TooLong { found, limit } => write!(
                        f,
                        "an entry of {found} bytes where the publication takes {limit}. \
                         The consensus module checks an entry's length before it appends, \
                         so this is a fault of the module and not of what was offered: \
                         report it, with this message"
                    )?,
                    // Never built into this error: `log_refusal` has the leader append
                    // again.
                    Offer::NotConnected | Offer::BackPressured | Offer::AdminAction => {
                        write!(f, "the entry was not appended; append it again")?;
                    }
                }
                write!(f, "; see {DOC_LOG}")
            }
            RaftError::LogDirectoryHeld { log_dir } => write!(
                f,
                "member refused ({reason}): another process holds the lock a consensus \
                 module takes on the log directory {dir}: normally a cluster member that \
                 runs on it, in this process or another, of this member id or another, \
                 and a log directory holds one member's record of terms, of its log's \
                 recordings and of its snapshots. Nothing was written. Stop that process \
                 before you start this member on the directory, or start this member with \
                 a driver and a log directory of its own; `lsof {dir}` names the process \
                 that holds it. The hold ends with that process, however it ends, so a \
                 member whose process was killed holds nothing; see {DOC_HOLD}",
                dir = log_dir.display()
            ),
            RaftError::LogDirectoryLock {
                log_dir,
                what,
                source,
            } => write!(
                f,
                "member refused ({reason}): cannot {what} the log directory {dir} to hold \
                 it: {source}. A consensus module holds its log directory by an advisory \
                 lock of the operating system, so that no second module writes there, \
                 and does not start without it, as a driver does not start without its \
                 lock on the catalog. Nothing was written. A network filesystem refuses \
                 it: on NFS an exclusive lock of flock(2) needs a descriptor open for \
                 writing, which a directory never is. Give the member a log directory on \
                 a disk of this host: stop its driver, copy the whole directory there by \
                 the steps of {DOC_COPY}, and start the driver and the member on the copy, \
                 never on the old one again. `cavalry doctor \
                 --log-dir {dir}` says what the directory is on; see {DOC_HOLD}",
                dir = log_dir.display()
            ),
            RaftError::EarlierPublications { held } => write!(
                f,
                "member stopped ({reason}): this member leads, and its driver holds the log \
                 publications of {held} or more earlier runs of it, each of a process that \
                 was killed less than 10 s ago, so the member does not reach the recording of \
                 its own and appends nothing. Call do_work again, which tries it again: the \
                 driver removes each 10 s after its process ended. If this repeats, find what \
                 kills the member's process again and again; see {DOC_LOG}"
            ),
            RaftError::StopTimeout { recording_id } => write!(
                f,
                "member stopped ({reason}): the member stopped recording {recording_id} as \
                 it left the log, and 1 s later the driver had not said where it stopped, so \
                 the member does not know where its log ends; it stays in init holding the \
                 recording. Call do_work again, which stops it again; if this repeats, run \
                 `cavalry doctor`: the driver or this process is starved of CPU; see {DOC}"
            ),
            RaftError::StartStopTimeout { recording_id } => write!(
                f,
                "member refused ({reason}): the member's record of its log's recordings \
                 names recording {recording_id}, which its driver was still making; the \
                 start stopped it, and 1 s later the driver's catalog did not show where \
                 it stopped, so the member does not know where its log ends and does not \
                 start. Nothing else was changed. Start the member again: the start \
                 stops the recording again, which changes nothing, and waits again. If \
                 this repeats, run `cavalry doctor`: the driver is starved of CPU or \
                 cannot write its log directory; see {DOC_KEPT_LOG}"
            ),
            RaftError::LogRecordings { path, source } => {
                // The module's own writer refuses a list only if the module made one
                // the page forbids: nothing an operator can put right.
                let remedy = if source.kind() == std::io::ErrorKind::InvalidData {
                    "This is a fault of the consensus module and not of the directory: \
                     report it with this message"
                } else {
                    "Make the driver directory writable by the member's user and give it \
                     room"
                };
                write!(
                    f,
                    "member stopped ({reason}): {} could not be written: {source}. The \
                     member lists the recordings of its log there for its service, and \
                     names no recording in `cluster.log_recording_id` until the file is \
                     written: in each duty cycle that fails so it still records and \
                     replicates, and its service reads nothing. {remedy}; do_work writes \
                     the file again on its next call, and `cavalry run` makes that call \
                     every 100 ms and gives the member up after 10 s of cycles that fail; \
                     see {DOC_LOG_RECORDINGS}",
                    path.display()
                )
            }
        }
    }
}

/// A list of its log's recordings that the module made and the file's writer refused
/// ([`write_log_recordings`]). The writer's error is the reader's, and a reader's
/// advice, to stop whatever else writes in the driver directory, is wrong here: no
/// other process made this list. So the member says what the check found and no
/// more, and [`RaftError::LogRecordings`] adds that the fault is the module's own.
#[derive(Debug)]
struct RefusedList(LogRecordingsError);

impl std::fmt::Display for RefusedList {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the list the member made of its log's recordings is one the file's format \
             refuses ({}): {}",
            self.0.reason(),
            self.0.found()
        )
    }
}

impl std::error::Error for RefusedList {}

impl std::error::Error for RaftError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            RaftError::Members(error) => Some(error),
            RaftError::Member(error) => Some(error),
            RaftError::Terms(error) => Some(error),
            RaftError::Recordings(error) => Some(error),
            RaftError::Snapshots(error) => Some(error),
            RaftError::Catalog(error) => Some(error),
            RaftError::Client(error) => Some(error),
            RaftError::Poll(fault) => Some(fault),
            RaftError::Offer(error) => Some(error),
            RaftError::LogRecordings { source, .. } => Some(source),
            RaftError::LogDirectoryLock { source, .. } => Some(source),
            _ => None,
        }
    }
}

impl From<ClientError> for RaftError {
    fn from(error: ClientError) -> Self {
        RaftError::Client(error)
    }
}

impl From<TermsError> for RaftError {
    fn from(error: TermsError) -> Self {
        RaftError::Terms(error)
    }
}

impl From<RecordingsError> for RaftError {
    fn from(error: RecordingsError) -> Self {
        RaftError::Recordings(error)
    }
}

impl From<SnapshotsError> for RaftError {
    fn from(error: SnapshotsError) -> Self {
        RaftError::Snapshots(error)
    }
}

impl From<OpenError> for RaftError {
    fn from(error: OpenError) -> Self {
        match error {
            OpenError::Client(error) => RaftError::Client(error),
        }
    }
}

impl From<CatalogError> for RaftError {
    fn from(error: CatalogError) -> Self {
        RaftError::Catalog(error)
    }
}

/// The module's clock where it begins. A session that a start takes from a snapshot
/// is as old as the member's start: its timeout is counted from here until a leader
/// begins to serve it, and the cluster's time is not read for it.
const START_CLOCK: Clock = Clock {
    now_ns: 0,
    time_ms: 0,
};

/// The two clocks of a duty cycle: a monotonic one since the module started, and the
/// wall clock's milliseconds, the cluster's time.
fn read_clock(started: Instant) -> Clock {
    Clock {
        now_ns: u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX),
        time_ms: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| {
                i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
            }),
    }
}

/// `cavalry:udp?endpoint=<host>:<port>` for an endpoint of the members string.
fn endpoint_channel(endpoint: &Endpoint<'_>) -> String {
    format!("cavalry:udp?endpoint={}", host_port(endpoint))
}

/// `<host>:<port>`, an IPv6 literal in its square brackets again.
fn host_port(endpoint: &Endpoint<'_>) -> String {
    let host = String::from_utf8_lossy(endpoint.host);
    if host.contains(':') {
        format!("[{host}]:{}", endpoint.port)
    } else {
        format!("{host}:{}", endpoint.port)
    }
}

/// Another member as this one reaches it.
struct Peer {
    id: i32,
    /// The publication on the consensus stream to the peer's `consensus` endpoint.
    consensus: Publication,
    /// The peer's `log` endpoint as a destination of the leader's log.
    log_destination: String,
    /// The peer's `catchup` endpoint as the channel of a replay to it.
    catchup_channel: String,
}

/// A recording of the log this member made and stopped, by where it lies in the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Kept {
    recording_id: i64,
    /// The position its first frame is at.
    start: i64,
    /// The position it stopped at.
    stop: i64,
}

/// A recording of the log this member is making, with where it begins.
struct Held {
    recording: Recording,
    /// The recording's start position as the catalog holds it: where its first frame
    /// is. It is the image's join position when the recording was armed before the
    /// image arrived, and past it when the image came first (ADR 0093).
    start: i64,
    /// Where the member's log ended when the member subscribed for this recording.
    /// A recording of the live log that began below it is no part of the log: its
    /// image joined below the member's append position (ADR 0094). It is taken at
    /// the subscription and not when the driver hands the recording over: in a
    /// catch-up the replay goes on meanwhile and may carry the log past where the
    /// live recording begins before the module has the recording in hand. A
    /// recording of a replay's image is given the end of the recordings the member
    /// stopped, at the hand-over, and nothing reads it: a replay's recording counts
    /// by where it begins alone ([`ClientIo::end_below_live`]).
    floor: i64,
    /// Whether the election has been told this recording's image: [`Io::log_image`]
    /// has returned its start for the image's session, or [`Io::catchup_image`] has
    /// returned it. Only then can the recording become part of the member's log.
    checked: bool,
    /// Whether the member's record of its log's recordings names this recording (ADR
    /// 0108). Only then is it part of the member's log: the member reports no
    /// position this recording holds before the record that names it is synced, so
    /// that a member that starts again finds every recording it reported from.
    listed: bool,
}

impl Held {
    /// Whether this recording of the live log carries the member's log on from
    /// `end`: the election was told its image, it began at or past where the log
    /// ended when the member subscribed, and the log has since reached where it
    /// begins.
    /// With no catch-up that is a recording that began where the log ended (ADR
    /// 0093). In follower catch-up it is the live recording, which begins ahead of
    /// the log and counts once the replay's recording has reached its start (ADR
    /// 0094).
    fn carries_on_from(&self, end: i64) -> bool {
        self.listed && self.would_carry_on_from(end)
    }

    /// [`Self::carries_on_from`] but for the record of the log's recordings: what
    /// makes this recording one to list.
    fn would_carry_on_from(&self, end: i64) -> bool {
        self.checked && self.start >= self.floor && self.start <= end
    }

    /// This recording as the record of the log's recordings names it.
    fn as_listed(&self) -> ListedRecording {
        ListedRecording {
            recording_id: self.recording.recording_id(),
            start_position: self.start,
        }
    }
}

/// The image of the log on a follower's subscription, as the module noted it.
#[derive(Clone, Copy)]
enum LogImage {
    /// No image has joined the subscription yet.
    Awaited,
    /// The first image that joined the subscription, noted after the poll that applied
    /// it. Where this member's recording of it begins is the catalog's to say, not the
    /// image's (ADR 0093).
    Joined {
        /// The id the driver gave the image, which tells it from a later image of the
        /// same session.
        correlation_id: i64,
        session_id: i32,
    },
    /// The image noted is no longer available. No other image of the subscription is
    /// noted or read until the member leaves the log, so that the core sees the loss.
    Gone,
}

/// The core's [`Io`] over the client.
struct ClientIo {
    client: Cavalry,
    terms: TermsFile,
    peers: Vec<Peer>,
    /// The leader's log channel: the control channel on this member's `log` endpoint.
    log_control_channel: String,
    /// A follower's log channel: this member's `log` endpoint.
    log_endpoint_channel: String,
    scratch: Box<[u8; 1408]>,
    // The leader's log.
    log_publication: Option<Publication>,
    /// The term `log_publication` was created for.
    log_term: Option<i64>,
    destinations_added: usize,
    log_recording: Option<Recording>,
    /// The recordings the driver started of an earlier run's log publication in place of
    /// this member's own, at most [`TURNED_AWAY_RECORDINGS`]: stopped once the member
    /// holds its own recording, or leaves the log (ADR 0231).
    turned_away: Vec<Recording>,
    /// The base `log_publication` was created at, where `log_recording` begins.
    log_base: i64,
    /// The recordings of the log this member stopped, in position order: the last
    /// [`KEPT_RECORDINGS`], allocated at the member's start.
    kept: VecDeque<Kept>,
    /// The member's record of its log's recordings, in its log directory: the ones
    /// kept and the ones being made that are part of the log (ADR 0108).
    recordings: RecordingsFile,
    /// The counts of that record's writes, of the recordings the table forgot and of
    /// the truncation the start finished, which the duty cycle stores (ADR 0108).
    list_counts: ListCounts,
    /// What this member's polls passed over (ADR 0223).
    read_counts: ReadCounts,
    /// Whether that record names `log_recording`, as [`Held::listed`].
    log_listed: bool,
    /// The replay this member started for each peer and has not yet said the end of,
    /// by the peer's place in `peers`.
    replays: Vec<Option<Replay>>,
    // A follower's log.
    log_subscription: Option<Subscription>,
    armed: Option<ArmedRecording>,
    /// A recording the driver has started and handed over whose start position has
    /// not yet been read from the catalog.
    starting: Option<Recording>,
    /// The image on the log subscription and where it joined.
    image: LogImage,
    held: Option<Held>,
    /// Where the member's log ended when it subscribed on its `log` endpoint: the
    /// floor of the recording armed there ([`Held::floor`]).
    log_floor: i64,
    /// The driver's catalog, in the member's log directory: where a recording of the
    /// log begins is read from it, once for each recording handed over (ADR 0093).
    catalog: CatalogReader,
    // A member's catch-up: its subscription on its `catchup` endpoint (ADR 0094).
    /// This member's id, which its catch-up position carries.
    member_id: i32,
    /// This member's `catchup` endpoint as a channel, and as the `host:port` its
    /// catch-up position carries.
    catchup_endpoint_channel: String,
    catchup_endpoint: String,
    catchup_subscription: Option<Subscription>,
    catchup_armed: Option<ArmedRecording>,
    /// As `starting`, for the recording armed on the catch-up subscription.
    catchup_starting: Option<Recording>,
    /// The recording of the replay's image the armed recording took.
    catchup_held: Option<Held>,
    /// The end of the contiguous span the recordings this member has stopped hold.
    stopped_at: i64,
    /// The position its recording of the log had written when this member last asked
    /// the recorder to sync it ([`ask_sync`]), `NO_SYNC_ASKED` from the moment the
    /// member takes a recording in hand: the mark is one recording's, and the next
    /// may write a position the one before it was asked at.
    sync_asked_at: i64,
    /// The same for its recording of a replay.
    catchup_sync_asked_at: i64,
    /// The recording whose stop this member last asked and has not yet read, and when
    /// that stop must have been read by, [`STOP_TIMEOUT`] after the command; `None`
    /// while no stop is awaited. A member stops its recordings one at a time and comes
    /// back to the one it asked before it stops another, so one slot serves them all.
    /// The id is kept so that a stop asked of another recording is never taken for
    /// asked, or held to this one's time ([`stop_recording`]).
    stop_asked: Option<(i64, Instant)>,
    // The file of the log's recordings, for the member's service (ADR 0103).
    /// `log-recordings-<member id>` in the driver directory.
    recordings_path: PathBuf,
    /// The name the file is written under before it is renamed.
    recordings_tmp_path: PathBuf,
    /// The file's bytes, the longest file's length, allocated at the member's start.
    recordings_file: Vec<u8>,
    /// The id `cluster.log_recording_id` holds, as the last duty cycle left it: −1
    /// while the member names no recording. A truncation waits for −1 (ADR 0103).
    named: i64,
    /// The egress publications of the member's sessions and pending answers, each in
    /// the slot [`Sessions`] names it by (ADR 0115).
    egress: [Option<Publication>; EGRESS_SLOTS],
}

/// Asks the driver to sync `recording`, this member's recording of the log, when the
/// recorder has written past what it has synced, without waiting for the answer
/// (`spec/client-protocol.md`, "Commands", sync recording; ADR 0060, ADR 0069). The
/// member's append position is the recording's synced position, so without the
/// request an entry counts toward a commit at the recorder's next sync of its own,
/// up to a second later. It asks once for each position written that it sees, never
/// once per duty cycle: while the sync runs the recorder writes nothing, the next
/// block it takes holds everything that arrived meanwhile, and one request then
/// covers that block, so the syncs group the entries by themselves. A request the
/// driver refuses, its recorder's queue full, is not asked again until the position
/// written moves; the recorder's own sync covers what it left within a second.
fn ask_sync(client: &mut Cavalry, recording: &Recording, asked_at: &mut i64) {
    let written = recording.position();
    if written > recording.synced_position()
        && written != *asked_at
        && recording.request_sync(client).is_ok()
    {
        *asked_at = written;
    }
}

/// Stops `recording` and says where it stopped, once the driver has said so: where
/// this member's log ends when the recording began where the log ended before it. It
/// never waits. `Ok(None)` says that the stop is asked and its position is not yet
/// read: the caller returns to the duty cycle with nothing else changed and calls
/// again on the next one, so that the thread that polls the member's streams is not
/// held for a stop (card 256). `asked` is the recording whose stop is awaited and
/// when it must have been read by, [`STOP_TIMEOUT`] after the command: a call for
/// that recording past that time is [`RaftError::StopTimeout`], and the call after
/// it sends the command again. A call for any other recording sends its own command
/// and takes the slot: a stop is never taken for asked, or timed, by another
/// recording's. A stop already read, the driver's at the stream's end or this
/// member's own on a cycle before, needs no command.
fn stop_recording(
    client: &mut Cavalry,
    recording: &Recording,
    asked: &mut Option<(i64, Instant)>,
) -> Result<Option<i64>, RaftError> {
    let recording_id = recording.recording_id();
    let awaited = asked.filter(|(id, _)| *id == recording_id);
    if let Some(stop) = recording.stop_position() {
        if awaited.is_some() {
            *asked = None;
        }
        return Ok(Some(stop));
    }
    match awaited {
        None => {
            client.stop_recording(recording_id)?;
            *asked = Some((recording_id, Instant::now() + STOP_TIMEOUT));
            Ok(None)
        }
        Some((_, deadline)) if Instant::now() >= deadline => {
            *asked = None;
            Err(RaftError::StopTimeout { recording_id })
        }
        Some(_) => Ok(None),
    }
}

/// Stops the recordings in `turned_away`, each forgotten once the driver has answered; a
/// stop that fails leaves it and the rest for the next call. One that has ended already,
/// by its publication's end or by another client, is forgotten with no command: it can
/// have been deleted since, and the driver refuses to stop a recording that it no longer
/// holds, at every call.
fn stop_turned_away(
    client: &mut Cavalry,
    turned_away: &mut Vec<Recording>,
) -> Result<(), RaftError> {
    while let Some(recording) = turned_away.last() {
        if recording.stop_position().is_none() {
            client.stop_recording(recording.recording_id())?;
        }
        turned_away.pop();
    }
    Ok(())
}

/// The first recording of the cluster's log stream that `catalog` holds, `None` when
/// it holds none. A member records its log, and the replays it replicates and catches
/// up by, on that stream alone, and records a term before it records an entry: so a
/// log directory whose catalog holds such a recording has been a member's. Read once,
/// at the member's start.
fn log_recording_in(catalog: &CatalogReader) -> Result<Option<i64>, RaftError> {
    let slots = i64::try_from(catalog.slots()?).unwrap_or(i64::MAX);
    for recording_id in 0..slots {
        if let Some(descriptor) = catalog.get(recording_id)?
            && descriptor.stream_id() == LOG_STREAM_ID
        {
            return Ok(Some(recording_id));
        }
    }
    Ok(None)
}

/// Takes the recording the driver has started for an armed `start recording`, and
/// reads where it begins. That is the catalog's word, never the image's: an image
/// that arrived between this member's `add subscription` and its `start recording`
/// is recorded from what it had received by then, past its join position (ADR 0093).
/// The driver writes the descriptor before it says the recording started, so its
/// slot in the driver's catalog holds this recording by now. A slot that is empty, or
/// that holds a recording of another session or stream, is in a catalog that is not
/// the driver's, and its start position would be another recording's: it is
/// `unknown`, as a slot the catalog does not have is. A read that fails leaves the
/// recording waiting in `starting`, and the next cycle reads again. `floor` is where
/// the member's log ended when it subscribed.
fn take_started(
    armed: &mut Option<ArmedRecording>,
    starting: &mut Option<Recording>,
    catalog: &CatalogReader,
    floor: i64,
) -> Result<Option<Held>, RaftError> {
    if let Some(waiting) = armed.as_mut()
        && let Some(recording) = waiting.poll()?
    {
        *starting = Some(recording);
        *armed = None;
    }
    let Some(recording) = starting.take() else {
        return Ok(None);
    };
    let recording_id = recording.recording_id();
    let found = catalog.get(recording_id).and_then(|descriptor| {
        descriptor
            .filter(|descriptor| {
                descriptor.session_id() == recording.session_id()
                    && descriptor.stream_id() == recording.stream_id()
            })
            .ok_or(CatalogError::Unknown { recording_id })
    });
    match found {
        Ok(descriptor) => Ok(Some(Held {
            recording,
            start: descriptor.start_position(),
            floor,
            checked: false,
            listed: false,
        })),
        Err(error) => {
            *starting = Some(recording);
            Err(error.into())
        }
    }
}

/// Writes the member's record of its log's recordings (`spec/durable-log.md`, "Log
/// recordings"; ADR 0108): the recordings it keeps, in the order they begin, and after
/// them the ones it is making that are part of its log or are to be, `open`, its
/// recording of a replay and then its recording of the live log or of the log it
/// leads. With them goes the floor position: where the first of them begins, and
/// `end`, where the member's log ends, when there is none, which is a log wholly in
/// recordings the table has forgotten, or no log. One write and one sync, when a
/// recording joins the log or a truncation has cut it, and no allocation.
fn write_list(
    recordings: &mut RecordingsFile,
    kept: &VecDeque<Kept>,
    open: [Option<ListedRecording>; 2],
    end: i64,
) -> Result<(), RaftError> {
    let entries = kept
        .iter()
        .map(|kept| ListedRecording {
            recording_id: kept.recording_id,
            start_position: kept.start,
        })
        .chain(open.into_iter().flatten());
    let floor = entries
        .clone()
        .next()
        .map_or(end, |first| first.start_position);
    Ok(recordings.write(floor, entries)?)
}

/// The module's counts of its record of the log's recordings (`spec/cluster.md`,
/// "Counters"; ADR 0108), and of the recordings it turned away as it began to lead
/// (ADR 0231), each stored in its counter at the end of a duty cycle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct ListCounts {
    /// `cluster.log_recordings_listed`: lists written and synced, the one a
    /// creation writes included.
    listed: u64,
    /// `cluster.log_recordings_unsynced`: writes of the list that failed.
    unsynced: u64,
    /// `cluster.log_recordings_forgotten`: recordings the table forgot.
    forgotten: u64,
    /// `cluster.truncations_finished`: 1 when the member's start finished a
    /// truncation that its stop had cut short.
    truncations_finished: u64,
    /// `cluster.log_recordings_turned_away`: recordings of an earlier run's log
    /// publication that the member was given in place of its own's (ADR 0231).
    turned_away: u64,
}

impl ListCounts {
    /// Counts one write of the list: written and synced, or failed.
    fn wrote(&mut self, written: &Result<(), RaftError>) {
        let count = if written.is_ok() {
            &mut self.listed
        } else {
            &mut self.unsynced
        };
        *count = count.saturating_add(1);
    }
}

/// What the catalog holds under the id of a recording the member's record of its
/// log's recordings names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cataloged {
    /// A valid recording: where it begins, its stream, and where it stopped, `None`
    /// for one still being made.
    Held {
        start: i64,
        stream_id: i32,
        stop: Option<i64>,
    },
    /// A recording the driver found damaged, state 2.
    Invalid,
    /// No recording: a slot the catalog does not have, an empty one, or one whose
    /// recording was purged, state 3.
    Missing,
}

/// The log a member kept, read back at its start (`spec/cluster.md`, "A member's
/// start"; ADR 0108): the recordings its record names, each carrying the log on from
/// where the ones before it end, the first from `floor`, the record's floor position.
/// Returns the table of them, where the log ends, and whether the record's last
/// recordings were missing from the catalog, a truncation that the member's stop cut
/// short, which `cluster.truncations_finished` counts; recordings purged below a
/// snapshot, at the record's head, are not that. `cataloged` says what the
/// catalog holds under a recording id, and `stop` stops a recording still being
/// made, the driver having run on while the member was away, and returns where it
/// stopped, so that a stop is read once and is final.
///
/// The catalog may lack the record's last recordings, and no others but its first
/// ones, purged below a snapshot (below): a truncation purges a member's recordings
/// from the last one back and writes the record after them, so a member that
/// stopped in the middle of one finds them missing, and its log ends where the
/// recordings the catalog holds end, when that is at or above `from` (below). With
/// all of them missing that is the floor. Everything else the catalog can hold in
/// place of a recording the record names is [`RaftError::ListedRecording`], and the
/// member does not start: a recording missing before one that is held, which is no
/// purge below a snapshot, one the driver found damaged, one that begins elsewhere
/// or is of another stream, and one that begins past where the ones before it end.
/// A log read back shorter than the member reported it would let the member vote
/// for a candidate that lacks a committed entry, so nothing here shortens the log
/// at its end but that one truncation, and that to no position below `from`
/// (below).
///
/// What each recording is in the catalog, and that none is missing before one that
/// is held, is checked before any is stopped, so a start refused for that has
/// changed nothing. Where a recording ends is known only once it is stopped, so a
/// recording that begins past the end of the ones before it, and a count that a
/// recording still being made takes past the table's bound, are refused after
/// the recordings before them were stopped; a stop changes nothing a later start
/// needs, since the record names the recording and its end is the catalog's. A
/// recording that holds nothing is left out of the table, as a truncation leaves
/// it out.
///
/// A start reads the log from `from`, the log position of the snapshot it took the
/// module's state from, or 0 with none (ADR 0130), so the log must be whole from
/// there and need not be below it. A record whose floor is above `from` is
/// [`RaftError::LogForgotten`], refused before the catalog is read. The record's
/// first recordings may be missing from the catalog when the first one that is
/// held begins at or below `from`: recordings of the log below the snapshot that
/// were purged, which a start leaves out of the table as a member that forgot them
/// would have. And a record that names more recordings that hold bytes than the
/// table keeps, [`KEPT_RECORDINGS`], forgets the oldest when the ones it keeps
/// begin at or below `from`, and is [`RaftError::LogForgotten`] when they do not;
/// that count is known only once the recordings still being made are stopped.
/// With `from` at 0 a start forgets nothing, and the one purge it takes is of
/// first recordings gone before a recording that begins at 0, which holds the log
/// from 0 itself.
///
/// The record's last recordings missing are a truncation cut short only while the
/// log the ones before them hold reaches `from`. The snapshot is of a position the
/// member read from its committed log, and a truncation never cuts below a commit
/// position (ADR 0083), so a log that ends below `from` lost recordings of its own
/// at or above the snapshot's position, as by a purge of one too many:
/// [`ListedFound::EndsBelowSnapshot`], refused once the recordings still being
/// made are stopped, since where the log ends is known only then. A start that
/// passed over to an older snapshot would not mend it: the log would still be
/// shorter than the member reported it. The same holds with no recording missing:
/// a log that the catalog holds whole and that ends below `from` had its end cut,
/// as by a `truncate recording`, or is an older record's, and is
/// [`RaftError::LogShort`].
fn kept_log(
    floor: i64,
    from: i64,
    listed: &[ListedRecording],
    mut cataloged: impl FnMut(i64) -> Result<Cataloged, RaftError>,
    mut stop: impl FnMut(i64) -> Result<i64, RaftError>,
) -> Result<(VecDeque<Kept>, i64, bool), RaftError> {
    let refused = |entry: &ListedRecording, found| RaftError::ListedRecording {
        recording_id: entry.recording_id,
        listed_start: entry.start_position,
        found,
    };
    if floor > from {
        return Err(RaftError::LogForgotten {
            floor_position: floor,
            from_position: from,
            recordings: listed.len(),
            snapshots_passed_over: 0,
        });
    }
    // What each recording is, before anything is stopped: `None` from the first
    // one missing.
    let mut stops: Vec<Option<i64>> = Vec::with_capacity(listed.len());
    let mut missing: Option<&ListedRecording> = None;
    // How many of the record's first recordings were purged below the snapshot.
    let mut purged = 0usize;
    for (index, entry) in listed.iter().enumerate() {
        match cataloged(entry.recording_id)? {
            Cataloged::Missing => {
                missing.get_or_insert(entry);
            }
            Cataloged::Invalid => return Err(refused(entry, ListedFound::Invalid)),
            Cataloged::Held {
                start,
                stream_id,
                stop,
            } => {
                if let Some(first_missing) = missing {
                    // Missing before one that is held. With nothing held before
                    // them, and this one beginning at or below where the start
                    // reads from, they are the log below the snapshot, purged.
                    // Anything else is a directory that is not as the member
                    // left it.
                    if stops.is_empty() && entry.start_position <= from {
                        purged = index;
                        missing = None;
                    } else {
                        return Err(refused(first_missing, ListedFound::Missing));
                    }
                }
                if start != entry.start_position || stream_id != LOG_STREAM_ID {
                    return Err(refused(
                        entry,
                        ListedFound::Other {
                            start_position: start,
                            stream_id,
                        },
                    ));
                }
                stops.push(stop);
            }
        }
    }
    // What is still missing is the record's last recordings, from the first that was
    // not purged: a truncation the member's stop cut short.
    let cut_short = missing.is_some();
    // The recordings the catalog holds, from the first that was not purged.
    let listed = listed.get(purged..).unwrap_or(&[]);
    // The stopped recordings that hold bytes: more of them than the table keeps,
    // with the ones it would keep beginning above where the start reads from, is
    // refused here, before anything is stopped.
    let stopped_holding: Vec<i64> = listed
        .iter()
        .zip(&stops)
        .filter(|(entry, stop)| stop.is_some_and(|stop| stop > entry.start_position))
        .map(|(entry, _)| entry.start_position)
        .collect();
    if let Some(first_kept) = stopped_holding
        .len()
        .checked_sub(KEPT_RECORDINGS)
        .filter(|forgotten| *forgotten > 0)
        .and_then(|forgotten| stopped_holding.get(forgotten))
        && *first_kept > from
    {
        return Err(RaftError::LogForgotten {
            floor_position: *first_kept,
            from_position: from,
            recordings: stopped_holding.len(),
            snapshots_passed_over: 0,
        });
    }
    let mut kept = VecDeque::with_capacity(KEPT_RECORDINGS);
    // Where the log the catalog holds begins: the floor, or past a purge the first
    // recording held.
    let mut end = match listed.first() {
        Some(first) if purged > 0 => first.start_position,
        _ => floor,
    };
    let mut holding = 0usize;
    for (entry, stopped) in listed.iter().zip(stops) {
        if entry.start_position > end {
            return Err(refused(entry, ListedFound::Gap { end_position: end }));
        }
        let stop = match stopped {
            Some(stop) => stop,
            None => stop(entry.recording_id)?,
        };
        end = end.max(stop);
        if stop > entry.start_position {
            holding += 1;
            // The table keeps the newest: one more forgets the oldest.
            if kept.len() == KEPT_RECORDINGS {
                kept.pop_front();
            }
            kept.push_back(Kept {
                recording_id: entry.recording_id,
                start: entry.start_position,
                stop,
            });
        }
    }
    // A log that ends below where the start reads from. The snapshot is of a
    // position the member read from its committed log, and a truncation never cuts
    // below a commit position (ADR 0083). So the record's last recordings missing
    // are no truncation the member's stop cut short, and with none missing the
    // log's end was cut or the record is an older one.
    if end < from {
        return Err(match missing {
            Some(first_missing) => refused(
                first_missing,
                ListedFound::EndsBelowSnapshot {
                    end_position: end,
                    from_position: from,
                },
            ),
            None => RaftError::LogShort {
                end_position: end,
                from_position: from,
            },
        });
    }
    if holding > KEPT_RECORDINGS
        && let Some(first) = kept.front()
        && first.start > from
    {
        return Err(RaftError::LogForgotten {
            floor_position: first.start,
            from_position: from,
            recordings: holding,
            snapshots_passed_over: 0,
        });
    }
    Ok((kept, end, cut_short))
}

/// What the driver's catalog holds under `recording_id`, for [`kept_log`].
fn cataloged(catalog: &CatalogReader, recording_id: i64) -> Result<Cataloged, RaftError> {
    match catalog.get(recording_id) {
        Ok(Some(descriptor)) => Ok(match descriptor.state() {
            State::Valid => Cataloged::Held {
                start: descriptor.start_position(),
                stream_id: descriptor.stream_id(),
                stop: (!descriptor.is_live()).then(|| descriptor.stop_position()),
            },
            State::Invalid => Cataloged::Invalid,
            State::Empty | State::Deleted => Cataloged::Missing,
        }),
        Ok(None) | Err(CatalogError::Unknown { .. }) => Ok(Cataloged::Missing),
        Err(error) => Err(error.into()),
    }
}

/// Stops a recording of the member's log that is still being made at the member's
/// start, and waits for its stop position in the catalog, within [`STOP_TIMEOUT`].
fn stop_listed(
    client: &mut Cavalry,
    catalog: &CatalogReader,
    recording_id: i64,
) -> Result<i64, RaftError> {
    match client.stop_recording(recording_id) {
        Ok(()) => {}
        // Stopped between the catalog's read and the command.
        Err(ClientError::Refused {
            code: Some(ErrorCode::UnknownRecording),
            ..
        }) => {}
        Err(error) => return Err(error.into()),
    }
    let deadline = Instant::now() + STOP_TIMEOUT;
    loop {
        if let Some(stop) = catalog.stop_position(recording_id)? {
            return Ok(stop);
        }
        if Instant::now() >= deadline {
            return Err(RaftError::StartStopTimeout { recording_id });
        }
        std::thread::sleep(Duration::from_micros(50));
    }
}

impl ClientIo {
    /// Makes the recordings that have come to carry the member's log on part of it
    /// (ADR 0108): its recording of a replay, once the election was told its image
    /// and it begins where the log ends, and its recording of the live log, once the
    /// election was told its image and the log has reached where it begins. The
    /// member's record of its log's recordings is written with them, synced, and only
    /// then do they count: [`Io::append_position`] reports nothing either holds
    /// before. A record that cannot be written leaves them out of the log, and the
    /// next duty cycle writes it again. Nothing is written in a cycle in which no
    /// recording joins.
    fn list_counted(&mut self) -> Result<(), RaftError> {
        let end = self.stopped_at;
        let joins = |held: &&Held| held.checked && held.start == end;
        let replay = self.catchup_held.as_ref().filter(joins);
        let reached = replay.map_or(end, |held| end.max(held.recording.synced_position()));
        let live = self
            .held
            .as_ref()
            .filter(|held| held.would_carry_on_from(reached));
        if !replay.is_some_and(|held| !held.listed) && !live.is_some_and(|held| !held.listed) {
            return Ok(());
        }
        let open = [replay.map(Held::as_listed), live.map(Held::as_listed)];
        let (replay, live) = (replay.is_some(), live.is_some());
        let written = write_list(&mut self.recordings, &self.kept, open, end);
        self.list_counts.wrote(&written);
        written?;
        if let Some(held) = self.catchup_held.as_mut().filter(|_| replay) {
            held.listed = true;
        }
        if let Some(held) = self.held.as_mut().filter(|_| live) {
            held.listed = true;
        }
        Ok(())
    }

    /// Where this member's log ends below its recording of the live log: the end of
    /// the recordings it has stopped, and past it what its recording of a replay has
    /// synced, once the election was told the replay's image and when that recording
    /// begins where the stopped ones end. Nothing is asked of the driver.
    fn end_below_live(&self) -> i64 {
        let end = self.stopped_at;
        self.catchup_held
            .as_ref()
            .filter(|held| held.checked && held.listed && held.start == end)
            .map_or(end, |held| end.max(held.recording.synced_position()))
    }

    /// The recording of the leader's image that is part of this member's log: the one
    /// held, once the election has been told its image and when it carries the log
    /// on from where the log ends below it (ADR 0093, ADR 0094).
    fn counted(&self) -> Option<&Held> {
        let end = self.end_below_live();
        self.held.as_ref().filter(|held| held.carries_on_from(end))
    }

    /// Stops this member's recording of a replay and takes its stop as the log's end
    /// when the election was told its image and it began where the log ended; the
    /// recording is then kept for a replay of this member's own. One the election was
    /// never told, or that began elsewhere, is stopped and is no part of the log. The
    /// recording stays held until its stop has been read, as in [`Io::leave_log`]:
    /// `Ok(false)` says that a stop is asked and not yet read.
    fn settle_catchup(&mut self) -> Result<bool, RaftError> {
        if let Some(held) = self.catchup_held.as_ref() {
            let Some(stop) =
                stop_recording(&mut self.client, &held.recording, &mut self.stop_asked)?
            else {
                return Ok(false);
            };
            let kept = Kept {
                recording_id: held.recording.recording_id(),
                start: held.start,
                stop,
            };
            if held.checked && held.listed && kept.start == self.stopped_at {
                self.stopped_at = stop;
                self.keep(kept);
            }
            self.catchup_held = None;
        }
        if let Some(recording) = self.catchup_starting.as_ref() {
            if stop_recording(&mut self.client, recording, &mut self.stop_asked)?.is_none() {
                return Ok(false);
            }
            self.catchup_starting = None;
        }
        Ok(true)
    }

    /// Takes what arrived on the catch-up subscription: applies the images the driver
    /// announced or withdrew, reads past what has arrived of the image this member's
    /// recording holds, so that the replay is not held back and its image can go when
    /// it has ended, and takes the armed recording once the driver has started it.
    /// The module acts on no entry in this version: the recording is the member's
    /// log. An image of another session, a replay this member's recording did not
    /// take, is never read.
    fn observe_catchup(&mut self) -> Result<(), RaftError> {
        let Some(subscription) = self.catchup_subscription.as_mut() else {
            return Ok(());
        };
        passed_over(subscription.poll(|_, _| {}, 0), &mut self.read_counts)
            .map_err(RaftError::Poll)?;
        if let Some(held) = self.catchup_held.as_ref() {
            passed_over(
                subscription.bounded_poll(
                    held.recording.session_id(),
                    |_, _| {},
                    i64::MAX,
                    LOG_POLL_LIMIT,
                ),
                &mut self.read_counts,
            )
            .map_err(RaftError::Poll)?;
        }
        let floor = self.stopped_at;
        if let Some(held) = take_started(
            &mut self.catchup_armed,
            &mut self.catchup_starting,
            &self.catalog,
            floor,
        )? {
            self.catchup_held = Some(held);
            // The mark is of the recording before this one: a position this one
            // writes may equal it, and its sync must still be asked.
            self.catchup_sync_asked_at = NO_SYNC_ASKED;
        }
        Ok(())
    }

    /// Keeps a recording this member stopped, for the replays a leader serves. A full
    /// table forgets its oldest, counted in `cluster.log_recordings_forgotten`: that
    /// recording stays in the driver's catalog, and this member no longer replays it
    /// (ADR 0091). The record of the log's recordings names it until its next write,
    /// which is of the table as it then is, with a floor above 0. A member that has
    /// forgotten a recording runs on, and starts again on its log directory only
    /// from a snapshot of a position at or above where its log then begins
    /// ([`RaftError::LogForgotten`] without one; ADR 0108, ADR 0130).
    ///
    /// A recording that holds nothing is kept too, though a start leaves it out:
    /// the record names it until its next write, and a truncation purges what the
    /// table holds from its last recording back. Were it not in the table, a
    /// truncation that a stop cut short could leave it in the catalog after a
    /// recording that was purged, which a start refuses.
    fn keep(&mut self, kept: Kept) {
        if self.kept.len() >= KEPT_RECORDINGS {
            self.kept.pop_front();
            self.list_counts.forgotten = self.list_counts.forgotten.saturating_add(1);
        }
        self.kept.push_back(kept);
    }

    /// The recording this member records the live log into, with where it begins: the
    /// leader's of its publication, from the base it was created at, or a follower's
    /// of the leader's image once it is part of the member's log ([`Self::counted`]).
    fn live_recording(&self) -> Option<(i64, i64)> {
        // A leader's recording once the record of the log's recordings names it,
        // as a follower's ([`Self::counted`]): no service is told of a recording
        // that is not yet part of the member's log (ADR 0108).
        match self.log_recording.as_ref().filter(|_| self.log_listed) {
            Some(recording) => Some((recording.recording_id(), self.log_base)),
            None => self
                .counted()
                .map(|held| (held.recording.recording_id(), held.start)),
        }
    }

    /// Writes the file of this member's log's recordings for the live recording
    /// `live_recording_id`, which begins at `live_start_position` (`spec/cluster.md`,
    /// "The log's recordings"; ADR 0103): the recordings the member stopped and
    /// keeps, in the order they begin, and after them its recording of a catch-up's
    /// replay while it still makes it, with what that recording has synced. One that
    /// holds nothing has no entry. The file is written whole under its other name
    /// and renamed, so that a service reads this file or the one before it. Before
    /// each, the member looks for its client's lock file, and stops when it is gone
    /// ([`Cavalry::confirm_attached`]; ADR 0186). A write and a rename with a look
    /// before each, eight system calls, in the duty cycle in which the member names a
    /// recording, and again in each cycle while one of them fails. A write and a rename that succeed
    /// allocate nothing: the bytes and both paths were made at the member's start, and
    /// the look writes the lock file's name on the stack. One that fails clones the
    /// path into its error.
    fn write_log_recordings(
        &mut self,
        live_recording_id: i64,
        live_start_position: i64,
    ) -> Result<(), RaftError> {
        let kept = self.kept.iter().map(|kept| LogRecording {
            recording_id: kept.recording_id,
            start_position: kept.start,
            stop_position: kept.stop,
        });
        let end = self.stopped_at;
        let replayed = self
            .catchup_held
            .as_ref()
            .filter(|held| held.checked && held.listed && held.start == end)
            .map(|held| LogRecording {
                recording_id: held.recording.recording_id(),
                start_position: held.start,
                stop_position: held.recording.synced_position(),
            });
        let entries = kept
            .chain(replayed)
            .filter(|entry| entry.stop_position > entry.start_position);
        let length = write_log_recordings(
            &mut self.recordings_file,
            self.member_id,
            live_recording_id,
            live_start_position,
            entries,
        )
        .map_err(|error| RaftError::LogRecordings {
            path: self.recordings_path.clone(),
            source: std::io::Error::new(std::io::ErrorKind::InvalidData, RefusedList(error)),
        })?;
        let bytes = self.recordings_file.get(..length).unwrap_or(&[]);
        // Each name is this driver's directory's only while the client's lock file is
        // still where it was made, so the member looks before each step by name: a
        // member whose driver was replaced since it attached stops there, and writes
        // neither the next driver's member's file nor its file under the other name.
        // A step that lands after its look is the exception `spec/cluster.md` names,
        // "The log's recordings" (ADR 0186).
        self.client.confirm_attached()?;
        // by name: after the look, the exception spec/cluster.md names (ADR 0186).
        std::fs::write(&self.recordings_tmp_path, bytes).map_err(|source| {
            RaftError::LogRecordings {
                path: self.recordings_tmp_path.clone(),
                source,
            }
        })?;
        self.client.confirm_attached()?;
        // by name: after the look, the exception spec/cluster.md names (ADR 0186).
        std::fs::rename(&self.recordings_tmp_path, &self.recordings_path).map_err(|source| {
            RaftError::LogRecordings {
                path: self.recordings_path.clone(),
                source,
            }
        })
    }

    /// The recording that holds `position`, and where it stopped, `None` for the
    /// leader's live one: the recording kept that begins at or below the position and
    /// stopped above it, else the live recording of the log this member leads, when
    /// the position is at or above the base its publication was created at.
    fn recording_at(&self, position: i64) -> Option<(i64, Option<i64>)> {
        self.kept
            .iter()
            .find(|kept| kept.start <= position && position < kept.stop)
            .map(|kept| (kept.recording_id, Some(kept.stop)))
            .or_else(|| {
                self.log_recording
                    .as_ref()
                    .filter(|_| position >= self.log_base)
                    .map(|recording| (recording.recording_id(), None))
            })
    }

    /// Takes the images the driver announced or withdrew on the log subscription, notes
    /// a new image's join position before a frame of it is read, hands over an armed
    /// recording the driver has started, and reads past what has arrived of the image
    /// noted, so that the stream is not held back by a subscriber that stands still:
    /// the module acts on no entry in this version, and the recording is the member's
    /// log.
    ///
    /// An image is never read in the poll that applies it. The client's conductor runs
    /// on a thread of its own and hands an image over whenever it has read the driver's
    /// `available image`, between any two polls, and every poll applies what was handed
    /// over before it reads. A poll that read every image would read up to
    /// `LOG_POLL_LIMIT` frames of an image it had just applied, and the position
    /// noted on the next cycle would be past the image's join: a join position mismatch
    /// counted for a follower whose log had none, and a recording never counted, since
    /// it would not begin where it was noted to. So the poll with a fragment limit of 0
    /// applies and reads nothing, the image is noted after it, and the read is a bounded
    /// poll of the noted session alone, which reads no image of another session that
    /// the conductor hands over meanwhile. An image of the same session that the
    /// conductor hands over in place of the noted one, which that read may read, is
    /// never noted: the noted image is gone by the next cycle, and nothing is noted on
    /// the subscription after it.
    fn observe_log(&mut self) -> Result<(), RaftError> {
        let Some(subscription) = self.log_subscription.as_mut() else {
            return Ok(());
        };
        passed_over(subscription.poll(|_, _| {}, 0), &mut self.read_counts)
            .map_err(RaftError::Poll)?;
        self.image = match self.image {
            LogImage::Awaited => subscription
                .images()
                .first()
                .map_or(LogImage::Awaited, |image| LogImage::Joined {
                    correlation_id: image.correlation_id(),
                    session_id: image.session_id(),
                }),
            LogImage::Joined { correlation_id, .. }
                if subscription
                    .images()
                    .iter()
                    .any(|image| image.correlation_id() == correlation_id) =>
            {
                self.image
            }
            LogImage::Joined { .. } | LogImage::Gone => LogImage::Gone,
        };
        let LogImage::Joined { session_id, .. } = self.image else {
            return Ok(());
        };
        passed_over(
            subscription.bounded_poll(session_id, |_, _| {}, i64::MAX, LOG_POLL_LIMIT),
            &mut self.read_counts,
        )
        .map_err(RaftError::Poll)?;
        if let Some(held) = take_started(
            &mut self.armed,
            &mut self.starting,
            &self.catalog,
            self.log_floor,
        )? {
            self.held = Some(held);
            // The mark is of the recording before this one: a position this one
            // writes may equal it, and its sync must still be asked.
            self.sync_asked_at = NO_SYNC_ASKED;
        }
        Ok(())
    }
}

impl Io for ClientIo {
    type Fault = RaftError;

    fn send(&mut self, member: i32, message: &Message<'_>) -> bool {
        let Some(peer) = self.peers.iter_mut().find(|peer| peer.id == member) else {
            return false;
        };
        let mut buffer = [0u8; 128];
        let Ok(length) = message.write(&mut buffer) else {
            return false;
        };
        buffer
            .get(..length)
            .is_some_and(|bytes| peer.consensus.offer(bytes).is_ok())
    }

    fn store_candidate_term(&mut self, term: i64) -> Result<(), Self::Fault> {
        Ok(self.terms.set_candidate_term(term)?)
    }

    /// The session of this run's exclusive consensus publication to `member`, added once
    /// at the module's start (ADR 0163).
    fn consensus_session(&mut self, member: i32) -> Option<i32> {
        self.peers
            .iter()
            .find(|peer| peer.id == member)
            .map(|peer| peer.consensus.session_id())
    }

    fn record_term(&mut self, term: i64, base: i64) -> Result<(), Self::Fault> {
        Ok(self.terms.append(term, base, NO_RECORDING)?)
    }

    /// The `terms` file's stored candidate term as the module holds it in memory. The
    /// core reads it once, in its first init (ADR 0089): −1 on a new log directory,
    /// and what the member stored on one it kept (ADR 0108).
    fn candidate_term(&mut self) -> i64 {
        self.terms.candidate_term()
    }

    /// The highest term of the `terms` file, from memory, as [`Io::candidate_term`].
    fn log_leadership_term_id(&mut self) -> i64 {
        self.terms.log_leadership_term_id()
    }

    /// The `terms` file's vote floor, from memory, as [`Io::candidate_term`]: −1 on a
    /// new log directory and on one whose member never took a leader with its log
    /// empty (ADR 0145).
    fn vote_floor(&mut self) -> i64 {
        self.terms.vote_floor().unwrap_or(-1)
    }

    /// The vote floor in its slot of the `terms` file, one synced write (ADR 0145).
    fn store_vote_floor(&mut self, position: i64) -> Result<(), Self::Fault> {
        Ok(self.terms.set_vote_floor(position)?)
    }

    /// The vote floor's slot of the `terms` file written as zeros, one synced write,
    /// which every reader reads as no floor (ADR 0161).
    fn clear_vote_floor(&mut self) -> Result<(), Self::Fault> {
        Ok(self.terms.clear_vote_floor()?)
    }

    fn add_log(&mut self, term: i64, base: i64) -> Result<Option<Log>, Self::Fault> {
        // The publication held is the one of the term it was created for, at that
        // term's base: a call for the same term is a step tried again, and one for
        // another term would append that term's entries where the earlier term's
        // publication stands. A member that led an earlier term in this process gives
        // its publication and its recording up before it leads again, in init, by
        // `remove_log` (ADR 0082, ADR 0091).
        if self.log_term.is_some_and(|held| held != term) {
            return Err(RaftError::Unsupported {
                what: "a term led by a member that still holds the log publication of an \
                       earlier term",
            });
        }
        if self.log_publication.is_none() {
            // A term's publication is created at the term's base, so that every frame
            // of the term lies at its position in the cluster's log, and the recording
            // started below begins there (`spec/cluster.md`, state 5; ADR 0059).
            let Some(channel) = log_channel_at(&self.log_control_channel, base) else {
                return Err(RaftError::Unsupported {
                    what: "a term whose base no publication's position keys can name",
                });
            };
            self.log_publication = Some(
                self.client
                    .add_exclusive_publication(&channel, LOG_STREAM_ID)?,
            );
            self.log_term = Some(term);
            self.log_base = base;
        }
        let Some(publication) = self.log_publication.as_ref() else {
            return Ok(None);
        };
        while let Some(peer) = self.peers.get(self.destinations_added) {
            self.client
                .add_destination(publication.registration_id(), &peer.log_destination)?;
            self.destinations_added += 1;
        }
        if self.log_recording.is_none() {
            // A driver keeps the publication of a process that was killed until the client
            // liveness timeout, and starts a recording of the oldest publication of the
            // stream that none records. So the recording can be of an earlier run of this member, whose
            // log it is no part of: the leader appends on its own publication, and would
            // take the other's synced position for what is recorded of it. It is held while
            // the member asks again, since a recording stopped first would be the one the
            // driver starts next (ADR 0231). One that has stopped is let go: its
            // publication ended, so the driver starts no recording of it again.
            self.turned_away
                .retain(|recording| recording.stop_position().is_none());
            if self.turned_away.len() >= TURNED_AWAY_RECORDINGS {
                return Err(RaftError::EarlierPublications {
                    held: self.turned_away.len(),
                });
            }
            let recording = self
                .client
                .start_recording(&self.log_control_channel, LOG_STREAM_ID)?;
            if recording.session_id() != publication.session_id() {
                self.turned_away.push(recording);
                self.list_counts.turned_away = self.list_counts.turned_away.saturating_add(1);
                return Ok(None);
            }
            self.log_recording = Some(recording);
            self.sync_asked_at = NO_SYNC_ASKED;
            self.log_listed = false;
        }
        stop_turned_away(&mut self.client, &mut self.turned_away)?;
        // The recording is part of the member's log once the record of the log's
        // recordings names it, and the leader appends nothing before (ADR 0108). A
        // record that could not be written returns here, and the step is tried again.
        if !self.log_listed
            && let Some(recording) = self.log_recording.as_ref()
        {
            let own = ListedRecording {
                recording_id: recording.recording_id(),
                start_position: self.log_base,
            };
            let written = write_list(
                &mut self.recordings,
                &self.kept,
                [None, Some(own)],
                self.stopped_at,
            );
            self.list_counts.wrote(&written);
            written?;
            self.log_listed = true;
        }
        Ok(self.log_recording.as_ref().map(|recording| Log {
            session_id: publication.session_id(),
            recording_id: recording.recording_id(),
        }))
    }

    fn join_log(&mut self) -> Result<(), Self::Fault> {
        if self.log_subscription.is_none() {
            // Where the log ends now: the image that joins this subscription joins
            // at or past it, and its recording must not begin below it.
            self.log_floor = self.end_below_live();
            self.log_subscription = Some(
                self.client
                    .add_subscription(&self.log_endpoint_channel, LOG_STREAM_ID)?,
            );
        }
        if self.armed.is_none() && self.starting.is_none() && self.held.is_none() {
            self.armed = Some(
                self.client
                    .arm_recording(&self.log_endpoint_channel, LOG_STREAM_ID)?,
            );
        }
        Ok(())
    }

    /// Where this member's recording of the image with `session_id` begins, which is
    /// the image's join position as the election is to check it (ADR 0093): `None`
    /// until that image is on the subscription and the driver has started this
    /// member's recording of it, and again once the image is no longer available. A
    /// recording that began past the image's join, the image having arrived before
    /// the recording was armed, is reported where it begins, so that the election
    /// finds an image that joined past the member's append position. A recording of
    /// another session's image is never reported. Reporting a recording is what makes
    /// it part of the member's log: [`Io::append_position`] counts none before.
    fn log_image(&mut self, session_id: i32) -> Result<Option<i64>, Self::Fault> {
        let LogImage::Joined {
            session_id: noted, ..
        } = self.image
        else {
            return Ok(None);
        };
        if noted != session_id {
            return Ok(None);
        }
        Ok(self
            .held
            .as_mut()
            .filter(|held| held.recording.session_id() == session_id)
            .map(|held| {
                held.checked = true;
                held.start
            }))
    }

    /// Stops the recording held and takes its stop as the log's end, then drops the
    /// subscription. The recording stays held until its stop has been read. A stop
    /// that is asked and not yet read returns `Ok(false)` at once, with nothing else
    /// changed, and so does each call until the driver has said where the recording
    /// stopped: the core stays in init with the log joined and calls again on its
    /// next cycle, and the duty cycle's thread is never held for the stop. A stop the
    /// driver refused, or one not read within `STOP_TIMEOUT`, is a fault, with
    /// nothing else changed either, and the call after it stops the recording again,
    /// a success with nothing written for one already stopped. So a leave that fails
    /// never loses the recording whose stop is the log's end, and it never takes a
    /// synced position short of the stop.
    fn leave_log(&mut self) -> Result<bool, Self::Fault> {
        // A member that leaves in follower catch-up holds two recordings, and the
        // live one begins inside what the replay's holds: the replay's recording is
        // stopped first, so that the live one is kept after it and the log's end is
        // the further of the two stops (ADR 0094). Init removes the catch-up
        // subscription next.
        if !self.settle_catchup()? {
            return Ok(false);
        }
        if let Some(held) = self.held.as_ref() {
            let Some(stop) =
                stop_recording(&mut self.client, &held.recording, &mut self.stop_asked)?
            else {
                return Ok(false);
            };
            let kept = Kept {
                recording_id: held.recording.recording_id(),
                start: held.start,
                stop,
            };
            // The recording's stop is where this member's log ends when the election
            // was told its image and the recording carries the log on: it began where
            // the log ended, or, in a catch-up, ahead of it and no further than the
            // replay's recording reached. One that began past that, or whose image
            // the election never asked for, is no part of the member's contiguous
            // log, and is not kept for a replay.
            if held.carries_on_from(self.stopped_at) {
                self.stopped_at = self.stopped_at.max(stop);
                self.keep(kept);
            }
            self.held = None;
        }
        // A recording handed over whose start was never read is stopped the same way,
        // and is no part of the log: the election was never told its image.
        if let Some(recording) = self.starting.as_ref() {
            if stop_recording(&mut self.client, recording, &mut self.stop_asked)?.is_none() {
                return Ok(false);
            }
            self.starting = None;
        }
        // The driver drops a recording still armed with the stream's last subscription.
        self.armed = None;
        self.log_subscription = None;
        self.image = LogImage::Awaited;
        Ok(true)
    }

    /// Gives up the log of the term this member led (ADR 0082, ADR 0091): stops its
    /// recording and takes the stop as the log's end, as a follower that leaves the
    /// log does, then closes the publication and forgets the term it was for, so that
    /// the next term the member leads has a publication of its own at that term's
    /// base. What the leader appended and its recorder had not written is not in its
    /// log: it never reported it. The recording stays held until its stop has been
    /// read: a stop asked and not yet read returns `Ok(false)` at once, and one the
    /// driver refused or did not answer in time is a fault, each with nothing else
    /// changed, and init calls again on the next cycle. The core asks it of a member
    /// that led and holds an election, in init, and not again once it returned
    /// `Ok(true)`.
    fn remove_log(&mut self) -> Result<bool, Self::Fault> {
        stop_turned_away(&mut self.client, &mut self.turned_away)?;
        if let Some(recording) = self.log_recording.as_ref() {
            let Some(stop) = stop_recording(&mut self.client, recording, &mut self.stop_asked)?
            else {
                return Ok(false);
            };
            let kept = Kept {
                recording_id: recording.recording_id(),
                start: self.log_base,
                stop,
            };
            self.log_recording = None;
            // A leader's recording begins at its term's base, which was its append
            // position, the end of its log, when it began to lead. One the record of
            // the log's recordings never named is no part of the log: nothing was
            // appended to it.
            if kept.start == self.stopped_at && self.log_listed {
                self.stopped_at = stop;
                self.keep(kept);
            }
            self.log_listed = false;
        }
        if let Some(publication) = self.log_publication.take() {
            publication.close()?;
        }
        self.log_term = None;
        self.destinations_added = 0;
        Ok(true)
    }

    /// Truncates the member's log to `position` (ADR 0083, ADR 0095): of the
    /// recordings it keeps, the ones it stopped, `purge recording` on each that
    /// begins above the position and `truncate recording` on each that begins at or
    /// below it and stopped above it, which with a catch-up can be two that overlap
    /// (ADR 0094); then the `terms` file's `truncate_above`, each write synced. The
    /// kept table is cut with each command, so that no replay of this member's own
    /// brings entries its log no longer holds, and a recording left holding nothing
    /// is forgotten. Then the log ends at the position, and the highest term the
    /// record holds is returned.
    ///
    /// Every command waits for the driver's answer, so the truncation is one step
    /// and `Ok(None)` is returned in two cases alone. The member still holds a
    /// recording of the log or of a replay, which the core never asks of. Or
    /// `cluster.log_recording_id` still holds the id of the recording the member
    /// left, which the duty cycle that left it stores −1 over: a service takes the
    /// member's commit position as its bound while the counter names a recording, and
    /// no recording of the log is cut under that bound (ADR 0103). A command or a
    /// write that faults returns with what was cut so far cut in the table too, with
    /// the file and the record of terms as far as its steps went, and with where the
    /// log ends as it was. The
    /// core then owes the truncation and asks for it again, to the same position,
    /// each duty cycle until it finishes, and the member neither leads nor joins a log
    /// meanwhile (ADR 0148): a purge of a recording already purged, or a truncation to
    /// where a recording already stops, changes nothing. The position is never above
    /// the one that faulted, so the table, which ends at or above that position, ends
    /// where the truncation says.
    /// The core asks it of a member that is out of the log, with a position below its
    /// append position and at or above the commit position it knows (ADR 0083).
    fn truncate_log(&mut self, position: i64) -> Result<Option<i64>, Self::Fault> {
        if self.log_recording.is_some()
            || self.held.is_some()
            || self.starting.is_some()
            || self.catchup_held.is_some()
            || self.catchup_starting.is_some()
            || self.named != NO_RECORDING
        {
            return Ok(None);
        }
        // The table is in the order its recordings begin, so the ones that begin
        // above the position are at its end.
        while let Some(last) = self.kept.back().copied()
            && last.start > position
        {
            match self.client.purge_recording(last.recording_id) {
                Ok(()) => {}
                // Purged by a call before this one whose answer was not read.
                Err(ClientError::Refused {
                    code: Some(ErrorCode::UnknownRecording),
                    ..
                }) => {}
                Err(error) => return Err(error.into()),
            }
            self.kept.pop_back();
        }
        for index in 0..self.kept.len() {
            let Some(kept) = self.kept.get(index).copied() else {
                break;
            };
            if kept.stop > position {
                self.client
                    .truncate_recording(kept.recording_id, position)?;
                if let Some(slot) = self.kept.get_mut(index) {
                    slot.stop = position;
                }
            }
        }
        // A recording cut to where it begins holds nothing to replay.
        self.kept.retain(|kept| kept.stop > kept.start);
        // The record of the log's recordings, without what was purged, before the
        // record of terms: a member that stops between the two starts again with a
        // term based above the end of its log, which it then deletes (ADR 0108). With
        // no recording left in the table, the record's floor says where the log ends.
        let end = self.stopped_at.min(position);
        let written = write_list(&mut self.recordings, &self.kept, [None, None], end);
        self.list_counts.wrote(&written);
        written?;
        self.terms.truncate_above(position)?;
        self.stopped_at = end;
        Ok(Some(self.terms.log_leadership_term_id()))
    }

    fn append_position(&mut self) -> i64 {
        if let Some(recording) = self.log_recording.as_ref().filter(|_| self.log_listed) {
            ask_sync(&mut self.client, recording, &mut self.sync_asked_at);
            return recording.synced_position();
        }
        // The contiguous end of what this member's recordings hold: the ones it has
        // stopped, then its recording of a replay, then its recording of the live
        // log once the log has reached where that one begins (ADR 0094).
        let mut end = self.stopped_at;
        if let Some(held) = self
            .catchup_held
            .as_ref()
            .filter(|held| held.checked && held.listed && held.start == end)
        {
            ask_sync(
                &mut self.client,
                &held.recording,
                &mut self.catchup_sync_asked_at,
            );
            end = end.max(held.recording.synced_position());
        }
        if let Some(held) = self.held.as_ref().filter(|held| held.carries_on_from(end)) {
            ask_sync(&mut self.client, &held.recording, &mut self.sync_asked_at);
            end = end.max(held.recording.synced_position());
        }
        end
    }

    fn terms_after(&mut self, term: i64) -> [Option<(i64, i64)>; 2] {
        // The `terms` file's entries as it holds them in memory: nothing is read from
        // the disk here.
        terms_above(
            self.terms
                .terms()
                .map(|entry| (entry.leadership_term_id, entry.term_base_log_position)),
            term,
        )
    }

    /// From the `terms` file's entries in memory, as [`Io::terms_after`] reads them.
    fn term_at_or_below(&mut self, term: i64) -> i64 {
        term_at_or_below(
            self.terms
                .terms()
                .map(|entry| (entry.leadership_term_id, entry.term_base_log_position)),
            term,
        )
    }

    /// Deletes every term above `term` from the `terms` file, each write synced
    /// (`spec/durable-log.md`; ADR 0096). The core asks it of a member that is out of
    /// the log, after it has truncated what it held above the base of the lowest of
    /// those terms.
    fn drop_terms_above(&mut self, term: i64) -> Result<i64, Self::Fault> {
        Ok(self.terms.drop_above_term(term)?)
    }

    fn term_base_above(&mut self, position: i64) -> Option<i64> {
        // From the same entries in memory, as `terms_after` reads them.
        base_above(
            self.terms
                .terms()
                .map(|entry| (entry.leadership_term_id, entry.term_base_log_position)),
            position,
        )
    }

    /// Replays the recording that holds `position` to `member`, on stream 100 at the
    /// member's `catchup` endpoint as this member's members string names it (ADR 0085,
    /// ADR 0091). With `end`, a replication's, it runs to `end` or to the recording's
    /// stop, whichever comes first. With none, a catch-up's, it follows the live
    /// recording of the term this member leads for as long as it grows, and a
    /// position in a recording that has stopped starts nothing: a catch-up is within
    /// the leader's term (ADR 0087). `false`, with nothing started, when no recording
    /// this member keeps holds the position, or the driver no longer holds the
    /// recording or the position.
    ///
    /// A replay still held for the member is stopped first, and the new one starts
    /// once it has stopped, the order [`Io::start_replay`] leaves to the I/O: the
    /// driver answers `stop replay` once its replayer has written the replay's last
    /// frame (`spec/client-protocol.md`, "Commands"), and this waits for that answer,
    /// as the commands of [`Io::add_log`] wait for theirs. How the earlier replay
    /// ended is forgotten. The core asks it of a leader that has read a member's
    /// catch-up position, and holds at most one replay a member (ADR 0085).
    fn start_replay(
        &mut self,
        member: i32,
        position: i64,
        end: Option<i64>,
    ) -> Result<bool, Self::Fault> {
        let Some(index) = self.peers.iter().position(|peer| peer.id == member) else {
            return Ok(false);
        };
        let Some((recording_id, stop)) = self.recording_at(position) else {
            return Ok(false);
        };
        let length = match (end, stop) {
            (Some(end), Some(stop)) => end.min(stop).saturating_sub(position),
            (Some(end), None) => end.saturating_sub(position),
            // A catch-up follows the recording of the term this member leads. One
            // that has stopped is of an earlier term, and a member behind it
            // replicates, with an end.
            (None, Some(_)) => return Ok(false),
            (None, None) => FOLLOW_LENGTH,
        };
        if length <= 0 {
            return Ok(false);
        }
        self.stop_replay(member)?;
        let (Some(peer), Some(slot)) = (self.peers.get(index), self.replays.get_mut(index)) else {
            return Ok(false);
        };
        match self.client.start_replay(
            recording_id,
            position,
            length,
            LOG_STREAM_ID,
            &peer.catchup_channel,
        ) {
            Ok(replay) => {
                *slot = Some(replay);
                Ok(true)
            }
            // The catalog no longer holds the recording, or the recording no longer
            // holds the position, purged by retention: nothing to replay, as for a
            // recording this member has forgotten (`spec/client-protocol.md`,
            // "Commands", codes 21 and 23).
            Err(ClientError::Refused {
                code: Some(ErrorCode::UnknownRecording | ErrorCode::PositionOutOfRange),
                ..
            }) => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    /// Stops the replay held for `member`, when it has not ended: `stop replay`, which
    /// waits for the driver's answer, sent once the replayer has written the replay's
    /// last frame. A second stop of one replay is answered at once. Nothing for a
    /// member with no replay.
    fn stop_replay(&mut self, member: i32) -> Result<(), Self::Fault> {
        let Some(index) = self.peers.iter().position(|peer| peer.id == member) else {
            return Ok(());
        };
        if let Some(Some(replay)) = self.replays.get(index)
            && replay.ended().is_none()
        {
            replay.stop(&mut self.client)?;
        }
        Ok(())
    }

    /// How the replay held for `member` ended, once the driver has said so, handed
    /// over once: the position it reached, and whether it ended by itself at its end.
    /// One that had no subscriber for the replay connect timeout, or failed, did not.
    fn replay_stopped(&mut self, member: i32) -> Result<Option<ReplayStopped>, Self::Fault> {
        let Some(slot) = self
            .peers
            .iter()
            .position(|peer| peer.id == member)
            .and_then(|index| self.replays.get_mut(index))
        else {
            return Ok(None);
        };
        let Some((position, reason)) = slot.as_ref().and_then(Replay::ended) else {
            return Ok(None);
        };
        *slot = None;
        Ok(Some(ReplayStopped {
            position,
            ended: reason == Some(ReplayStopReason::Ended),
        }))
    }

    /// Subscribes to stream 100 on this member's `catchup` endpoint and arms a
    /// recording on it (ADR 0086, ADR 0094). The core calls it with no catch-up
    /// subscription held and before it asks its leader for a replay (ADR 0092), so
    /// the stream has no image when the recording is armed, and the replay's image
    /// is recorded from its join position. A call that failed at its second command
    /// is tried again and sends that one alone. The core asks it of a member behind
    /// its leader: once for each replay of a replication, and once for a catch-up.
    fn add_catchup(&mut self) -> Result<(), Self::Fault> {
        if self.catchup_subscription.is_none() {
            self.catchup_subscription = Some(
                self.client
                    .add_subscription(&self.catchup_endpoint_channel, LOG_STREAM_ID)?,
            );
        }
        if self.catchup_armed.is_none()
            && self.catchup_starting.is_none()
            && self.catchup_held.is_none()
        {
            self.catchup_armed = Some(
                self.client
                    .arm_recording(&self.catchup_endpoint_channel, LOG_STREAM_ID)?,
            );
        }
        Ok(())
    }

    /// Sends catch-up position to `leader` with this member's id and its own
    /// `catchup` endpoint, `host:port` as its members string has it. The message is
    /// encoded into the module's scratch, 1,408 bytes, since an endpoint with a long
    /// host name does not fit the 128 bytes the other consensus messages are encoded
    /// into. `false` when the leader is no member, or its publication did not take
    /// the message: the core sends again on a later cycle.
    fn send_catchup_position(&mut self, leader: i32, term: i64, position: i64) -> bool {
        let message = Message::CatchupPosition {
            leadership_term_id: term,
            log_position: position,
            follower_member_id: self.member_id,
            catchup_endpoint: self.catchup_endpoint.as_bytes(),
        };
        let Some(peer) = self.peers.iter_mut().find(|peer| peer.id == leader) else {
            return false;
        };
        let Ok(length) = message.write(self.scratch.as_mut_slice()) else {
            return false;
        };
        self.scratch
            .get(..length)
            .is_some_and(|bytes| peer.consensus.offer(bytes).is_ok())
    }

    /// Where this member's recording of the replay's image begins, which is the
    /// image's join position as the election is to check it (ADR 0093, ADR 0094):
    /// `None` before the driver has started the recording armed on the catch-up
    /// subscription, and again once that recording has stopped, which it does when
    /// its image goes, the replay having ended or been stopped. A recording is
    /// reported once at least, so that a replay short enough to come and go between
    /// two duty cycles is still checked, counted and seen to have gone. Reporting it
    /// is what makes it part of the member's log.
    fn catchup_image(&mut self) -> Result<Option<i64>, Self::Fault> {
        let Some(held) = self.catchup_held.as_mut() else {
            return Ok(None);
        };
        if held.checked && held.recording.stop_position().is_some() {
            return Ok(None);
        }
        held.checked = true;
        Ok(Some(held.start))
    }

    /// Stops this member's recording of the replay, whose stop is where its log ends
    /// when the election was told its image and it began where the log ended, then
    /// removes the catch-up subscription. A stop asked and not yet read returns
    /// `Ok(false)` at once, and one the driver did not answer in time is a fault,
    /// each with the recording still held, and the core calls again.
    fn remove_catchup(&mut self) -> Result<bool, Self::Fault> {
        if !self.settle_catchup()? {
            return Ok(false);
        }
        // The driver drops a recording still armed with the stream's last subscription.
        self.catchup_armed = None;
        self.catchup_subscription = None;
        Ok(true)
    }

    fn append(&mut self, entry: &Message<'_>) -> Result<bool, Self::Fault> {
        ClientIo::append(self, entry)
    }
}

impl ClientIo {
    /// Appends `entry` to the leader's log: what the election's [`Io::append`] and
    /// the sessions' [`SessionIo::append`] both are. `Ok(false)` when the publication
    /// is back-pressured, not yet connected or rotating a term, and nothing was
    /// written. An entry longer than one frame of the log carries, the publication's
    /// [`Publication::max_payload_length`], is [`RaftError::Append`] with
    /// [`Offer::TooLong`], and nothing is written: the publication would split it
    /// into fragments, and the log holds entries of one frame alone (ADR 0066).
    /// Waiting never makes it fit, so it is never `Ok(false)`, which would have the
    /// caller hold what made it. The module checks every entry's length before it
    /// appends, so this is the module's fault.
    fn append(&mut self, entry: &Message<'_>) -> Result<bool, RaftError> {
        let Some(publication) = self.log_publication.as_mut() else {
            return Ok(false);
        };
        let limit = publication.max_payload_length().min(self.scratch.len());
        let written = self
            .scratch
            .get_mut(..limit)
            .map(|scratch| entry.write(scratch));
        let Some(Ok(length)) = written else {
            return Err(RaftError::Append {
                refusal: Offer::TooLong {
                    found: entry.encoded_length(),
                    limit,
                },
            });
        };
        let Some(bytes) = self.scratch.get(..length) else {
            return Ok(false);
        };
        match publication.offer(bytes) {
            Ok(_) => Ok(true),
            Err(refusal) => log_refusal(refusal),
        }
    }
}

impl SessionIo for ClientIo {
    type Fault = RaftError;

    /// An exclusive publication on the egress stream to `channel`. The driver's
    /// refusal of the channel, one that is malformed or names a host that does not
    /// resolve, is `Ok(false)`; any other failure is the client's.
    fn add_egress(&mut self, slot: usize, channel: &[u8]) -> Result<bool, Self::Fault> {
        let Some(held) = self.egress.get_mut(slot) else {
            return Ok(false);
        };
        let Ok(channel) = core::str::from_utf8(channel) else {
            return Ok(false);
        };
        match self
            .client
            .add_exclusive_publication(channel, EGRESS_STREAM_ID)
        {
            Ok(publication) => {
                *held = Some(publication);
                Ok(true)
            }
            Err(ClientError::Refused { .. }) => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    fn send_egress(&mut self, slot: usize, message: &Message<'_>) -> bool {
        let Some(Some(publication)) = self.egress.get_mut(slot) else {
            return false;
        };
        let Ok(length) = message.write(self.scratch.as_mut_slice()) else {
            return false;
        };
        let Some(bytes) = self.scratch.get(..length) else {
            return false;
        };
        publication.offer(bytes).is_ok()
    }

    fn remove_egress(&mut self, slot: usize) -> Result<(), Self::Fault> {
        if let Some(publication) = self.egress.get_mut(slot).and_then(Option::take) {
            publication.close()?;
        }
        Ok(())
    }

    fn append(&mut self, entry: &Message<'_>) -> Result<bool, Self::Fault> {
        ClientIo::append(self, entry)
    }
}

/// The module's controlled read of its ingress stream for one duty cycle
/// (`spec/cluster.md`, "Sessions"; ADR 0114, ADR 0116): what it does with each
/// fragment the poll hands it, and what the poll is to do next.
struct IngressRead<'a, I: SessionIo> {
    sessions: &'a mut Sessions,
    io: &'a mut I,
    clock: Clock,
    lead: Leadership,
    /// The session id of the image whose message the sessions left unread, from one
    /// cycle to the next: until that message is taken, nothing of another image is.
    held: &'a mut Option<i32>,
    /// `cluster.messages_rejected`, as the module counts it.
    rejected: &'a mut u64,
    /// Whether this cycle left a message unread or met a fault: nothing more is read
    /// until the next.
    stopped: bool,
    /// The first fault of the sessions' calls this cycle.
    fault: Option<I::Fault>,
}

impl<I: SessionIo> IngressRead<'_, I> {
    /// One fragment of the image with `session_id`. A fragment of a longer message,
    /// a message that does not parse, and a message the sessions reject, a session
    /// message whose payload is longer than [`MAX_PAYLOAD_LENGTH`], are each counted
    /// in `rejected` and taken: nothing of them is acted on, and the read goes on to
    /// the next fragment, of this image or another. Only a message the sessions leave
    /// unread, or a fault, stops the read and holds its image.
    fn fragment(&mut self, session_id: i32, flags: Flags, body: &[u8]) -> Action {
        if self.stopped || (*self.held).is_some_and(|image| image != session_id) {
            return Action::Abort;
        }
        if !flags.contains(Flags::UNFRAGMENTED) {
            *self.rejected = self.rejected.saturating_add(1);
            return Action::Continue;
        }
        let Ok(message) = Message::parse(Stream::Ingress, body) else {
            *self.rejected = self.rejected.saturating_add(1);
            return Action::Continue;
        };
        match self
            .sessions
            .on_ingress(self.clock, self.lead, &message, self.io)
        {
            Ok(Ingress::Taken) => {
                *self.held = None;
                Action::Continue
            }
            Ok(Ingress::Rejected) => {
                *self.held = None;
                *self.rejected = self.rejected.saturating_add(1);
                Action::Continue
            }
            Ok(Ingress::Unread) => {
                *self.held = Some(session_id);
                self.stopped = true;
                Action::Abort
            }
            Err(error) => {
                if self.fault.is_none() {
                    self.fault = Some(error);
                }
                self.stopped = true;
                Action::Abort
            }
        }
    }
}

/// One duty cycle of the member's sessions (`spec/cluster.md`, "Sessions"; ADR 0115,
/// ADR 0116), after the election's own. First the member's own committed log: the
/// read a service makes of it, on the log replay stream, opened where the last one
/// stopped, whose session open and close events open and close the member's
/// sessions. Then the ingress stream, by a controlled poll ([`IngressRead`]): a
/// message the sessions leave unread stays at its image's position, and until it is
/// taken no fragment of another image is. Then what the sessions owe. An entry or a
/// message that is not one frame, does not parse, is a session message longer than
/// an entry of one frame holds, or is an entry the table cannot hold is counted in
/// `rejected`. Returns how much it did.
#[allow(clippy::too_many_arguments)]
fn work_sessions(
    core: &Consensus,
    io: &mut ClientIo,
    sessions: &mut Sessions,
    ingress: &mut Subscription,
    held: &mut Option<i32>,
    log: &mut Option<CommittedLog>,
    position: &mut i64,
    rejected: &mut u64,
    clock: Clock,
    snapshot_writing: bool,
    due: &mut Option<SnapshotDue>,
) -> Result<usize, RaftError> {
    let mut work = 0;
    let mut fault: Option<RaftError> = None;
    if log.is_none() {
        *log = io
            .client
            .committed_log_on(LOG_REPLAY_STREAM_ID, *position)?;
    }
    // While a snapshot's messages are being written the log is not read: they are
    // written from the table of sessions, which must stay the table at the
    // snapshot's position (`spec/cluster.md`, "Snapshots"; ADR 0129).
    if !snapshot_writing && let Some(reader) = log.as_mut() {
        // The term and the cluster's time of a cluster action that asks for a
        // snapshot, when the read met one. The read ends at that entry, so that the
        // table is what every entry below the snapshot's position made it.
        let mut asked: Option<(i64, i64)> = None;
        let polled = reader.controlled_poll(
            |bytes, header, entry_position| {
                if !header.flags().contains(Flags::UNFRAGMENTED) {
                    *rejected = rejected.saturating_add(1);
                    return Action::Continue;
                }
                match Message::parse(Stream::Log, bytes) {
                    Ok(entry) => {
                        match sessions.on_entry(clock, entry_position, &entry, io) {
                            Ok(true) => {}
                            Ok(false) => *rejected = rejected.saturating_add(1),
                            Err(error) => {
                                if fault.is_none() {
                                    fault = Some(error);
                                }
                            }
                        }
                        if let Message::ClusterAction {
                            action: ClusterAction::Snapshot,
                            leadership_term_id,
                            timestamp,
                            ..
                        } = entry
                        {
                            asked = Some((leadership_term_id, timestamp));
                            return Action::Break;
                        }
                    }
                    Err(_) => *rejected = rejected.saturating_add(1),
                }
                Action::Continue
            },
            SESSION_LOG_POLL_LIMIT,
        );
        *position = reader.position();
        // The snapshot is of the position after the action's entry, in the action's
        // term, whose base the member recorded before it recorded the entry.
        if let Some((leadership_term_id, timestamp)) = asked
            && let Some(term) = io
                .terms
                .terms()
                .find(|term| term.leadership_term_id == leadership_term_id)
        {
            *due = Some(SnapshotDue {
                log_position: *position,
                leadership_term_id,
                term_base_log_position: term.term_base_log_position,
                timestamp,
            });
        }
        // A handle that has ended, at its recording's stop or on a fault, is closed:
        // the next cycle opens the log again where this one stopped.
        let ended = polled.is_err() || reader.is_ended();
        if ended && let Some(reader) = log.take() {
            reader.close(&mut io.client)?;
        }
        work += passed_over(polled, &mut io.read_counts).map_err(RaftError::Poll)?;
    }
    // The member serves sessions once it leads, its election has closed, and it has
    // read its log to its term's base: every session the terms before opened, and
    // every id they gave, is then in its table.
    let lead = Leadership {
        leads: core.role() == Role::Leader
            && core.election_state() == ElectionState::Closed
            && *position >= core.term_base_log_position(),
        leadership_term_id: core.leadership_term_id(),
        leader_member_id: i32::try_from(core.leader_gauge()).unwrap_or(-1),
    };
    let mut read = IngressRead {
        sessions: &mut *sessions,
        io: &mut *io,
        clock,
        lead,
        held: &mut *held,
        rejected: &mut *rejected,
        stopped: false,
        fault: None,
    };
    let polled = ingress.controlled_poll(
        |body, header| read.fragment(header.session_id(), header.flags(), body),
        INGRESS_POLL_LIMIT,
    );
    let read_fault = read.fault;
    let taken = passed_over(polled, &mut io.read_counts).map_err(RaftError::Poll)?;
    if fault.is_none() {
        fault = read_fault;
    }
    work += taken;
    // An image that went while its message was held holds nothing any more.
    if let Some(image) = *held
        && !ingress
            .images()
            .iter()
            .any(|held| held.session_id() == image)
    {
        *held = None;
    }
    if let Some(error) = fault {
        return Err(error);
    }
    work += sessions.do_work(clock, lead, io)?;
    Ok(work)
}

/// What a refusal of the leader's log publication is to the election: `Ok(false)`,
/// the entry is not appended and the leader appends it again, for back pressure, a
/// log no member has joined yet and a term that rotated; and for every other refusal
/// [`RaftError::Append`], which says what the operator does next.
fn log_refusal(refusal: Offer) -> Result<bool, RaftError> {
    match refusal {
        Offer::BackPressured | Offer::NotConnected | Offer::AdminAction => Ok(false),
        Offer::MaxPositionExceeded | Offer::Closed | Offer::TooLong { .. } => {
            Err(RaftError::Append { refusal })
        }
    }
}

/// The channel of a log publication whose first frame lies at `base`: `control`, the
/// member's log control channel, as it is for a base of 0, where a publication's log
/// begins unless its channel says otherwise, and for any other base `control` with
/// the three position keys, an `init-term-id` of 0, the whole terms below `base` as
/// `term-id` and the rest of `base` as `term-offset` (`spec/udp.md`, "The sender";
/// ADR 0059). `None` for a base below 0 and for one whose terms are more than a
/// `term-id` holds, 2,147,483,647 terms of 16 MiB.
fn log_channel_at(control: &str, base: i64) -> Option<String> {
    if base == 0 {
        return Some(control.to_owned());
    }
    if base < 0 {
        return None;
    }
    let term_length = i64::from(UDP_TERM_LENGTH);
    let term_id = i32::try_from(base.checked_div(term_length)?).ok()?;
    let term_offset = base.checked_rem(term_length)?;
    Some(format!(
        "{control}|init-term-id=0|term-id={term_id}|term-offset={term_offset}"
    ))
}

/// One of the module's counters with the value it last stored.
struct Stored {
    counter: Counter,
    last: i64,
}

impl Stored {
    /// Adds the counter of type `id` for `member_id` and stores `value` in it at once,
    /// so that the 0 a counter holds between its allocation and its first store is
    /// never read as a value: term 0 is a real term, and recording 0 a real recording.
    fn add(
        client: &mut Cavalry,
        id: CounterId,
        name: &str,
        member_id: i32,
        value: i64,
    ) -> Result<Self, ClientError> {
        let counter = client.add_counter(
            id.0,
            &member_id.to_le_bytes(),
            &format!("{name} {member_id}"),
        )?;
        counter.store_release(value)?;
        Ok(Self {
            counter,
            last: value,
        })
    }

    /// Stores `value` when it is not the value last stored: a release store, which a
    /// reader of a position loads with acquire. Whether the counter holds `value`
    /// now: not when the client is closed, which stores nothing.
    fn store(&mut self, value: i64) -> bool {
        if value != self.last && self.counter.store_release(value).is_ok() {
            self.last = value;
        }
        self.last == value
    }
}

/// A count as a counter's value.
fn count_value(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

/// The member's role as `cluster.role` holds it: 0 follower, 1 candidate, 2 leader.
fn role_code(core: &Consensus) -> i64 {
    i64::from(core.role() as u8)
}

/// The member's counters in the counters file (`spec/cluster.md`, "Counters").
struct Counters {
    role: Stored,
    election_state: Stored,
    leadership_term_id: Stored,
    /// `cluster.leader_member_id`: the member this one leads as or follows, −1 while
    /// it has none (ADR 0102).
    leader_member_id: Stored,
    /// `cluster.election_cause`: why its last election began (ADR 0102).
    election_cause: Stored,
    /// `cluster.voters` and `cluster.standby`: which members the member's own string
    /// gives a vote, and whether it marks the member itself a standby (ADR 0134).
    /// Stored once, when they are added: a member takes its string when it starts.
    _voters: Stored,
    _standby: Stored,
    /// `cluster.protocol_version`: the version of `spec/cluster.md` this member is
    /// of, in semantic form, [`PROTOCOL_VERSION`] (ADR 0137). Stored once, when it is
    /// added: a member's build does not change while it runs. The member holds no
    /// peer's version.
    _protocol_version: Stored,
    /// `cluster.vote_floor`: the vote floor the member holds, which it withholds its
    /// vote while it holds, −1 for none, stored each cycle, since the member stores it
    /// once when it takes a leader with its log empty and clears it once it has joined a
    /// leader's live log with its log at or past the floor (ADR 0145, ADR 0161), and
    /// past an answer of its leader's to its present run (ADR 0163).
    vote_floor: Stored,
    /// `cluster.voters_unheard`: while the member's log is empty, the voters it has not
    /// heard report in its present election, and 0 for a member whose log holds
    /// anything, stored each cycle; a member whose log is empty stands and votes only
    /// once it is 0 (work items 476 and 908).
    voters_unheard: Stored,
    /// `cluster.floor_answer`: the lowest log position of the floor answers the member
    /// took since it stored its vote floor, in this run, −1 for none, stored each cycle
    /// (ADR 0163).
    floor_answer: Stored,
    /// `cluster.truncation_owed`: the position of the truncation the member owes, −1
    /// while it owes none (ADR 0148).
    truncation_owed: Stored,
    append_position: Stored,
    /// `cluster.log_recording_id`, added before `cluster.commit_position` and stored
    /// before it (`spec/cluster.md`, "The service").
    log_recording_id: Stored,
    commit_position: Stored,
    /// The core's counts, one counter each, in the order of [`Counts::by_counter`]:
    /// [`Counts::LEN`] of them, added once when the module starts.
    counts: Vec<Stored>,
    messages_rejected: Stored,
    /// `cluster.log_recordings_unwritten`: the duty cycles in which the file of the
    /// log's recordings could not be written (ADR 0103).
    log_recordings_unwritten: Stored,
    /// `cluster.images_beyond_bound` and `cluster.images_gone` (ADR 0223).
    reads: [Stored; 2],
    /// The four counts of the record of the log's recordings in the log directory
    /// (ADR 0108), then `cluster.log_recordings_turned_away`, the recordings of an
    /// earlier run's log publication that the member turned away (ADR 0231): the five
    /// in the order of [`ListCounts`]'s fields.
    lists: [Stored; 5],
    /// `cluster.sessions`, and the sessions' counts, one counter each, in the order
    /// of [`SessionCounts::by_counter`] (ADR 0115).
    sessions: Stored,
    session_counts: Vec<Stored>,
}

impl Counters {
    /// Adds the member's counters, each holding what `core` holds from its first
    /// store, which follows its add at once. `cluster.log_recording_id` is added and
    /// holds −1 before `cluster.commit_position` is added: a service reads the
    /// recording id only of a member whose commit position it has found
    /// (`spec/cluster.md`, "The service"). `lists` is what the member's start
    /// counted of its record of the log's recordings: the list a creation wrote, the
    /// list the start wrote, and the truncation it finished.
    fn add(
        client: &mut Cavalry,
        member_id: i32,
        core: &Consensus,
        lists: ListCounts,
    ) -> Result<Self, ClientError> {
        let mut add = |id, name, value| Stored::add(client, id, name, member_id, value);
        Ok(Self {
            role: add(CLUSTER_ROLE, "cluster.role", role_code(core))?,
            election_state: add(
                CLUSTER_ELECTION_STATE,
                "cluster.election_state",
                i64::from(core.election_state().code()),
            )?,
            leadership_term_id: add(
                CLUSTER_LEADERSHIP_TERM_ID,
                "cluster.leadership_term_id",
                core.leadership_term_id(),
            )?,
            leader_member_id: add(
                CLUSTER_LEADER_MEMBER_ID,
                "cluster.leader_member_id",
                core.leader_gauge(),
            )?,
            election_cause: add(
                CLUSTER_ELECTION_CAUSE,
                "cluster.election_cause",
                i64::from(core.election_cause().code()),
            )?,
            _voters: add(CLUSTER_VOTERS, "cluster.voters", core.voters())?,
            _standby: add(
                CLUSTER_STANDBY,
                "cluster.standby",
                i64::from(core.is_standby()),
            )?,
            _protocol_version: add(
                CLUSTER_PROTOCOL_VERSION,
                "cluster.protocol_version",
                i64::from(PROTOCOL_VERSION),
            )?,
            vote_floor: add(CLUSTER_VOTE_FLOOR, "cluster.vote_floor", core.vote_floor())?,
            voters_unheard: add(
                CLUSTER_VOTERS_UNHEARD,
                "cluster.voters_unheard",
                core.voters_unheard(),
            )?,
            floor_answer: add(
                CLUSTER_FLOOR_ANSWER,
                "cluster.floor_answer",
                core.floor_answer(),
            )?,
            truncation_owed: add(
                CLUSTER_TRUNCATION_OWED,
                "cluster.truncation_owed",
                core.truncation_owed(),
            )?,
            append_position: add(
                CLUSTER_APPEND_POSITION,
                "cluster.append_position",
                core.append_position(),
            )?,
            log_recording_id: add(
                CLUSTER_LOG_RECORDING_ID,
                "cluster.log_recording_id",
                NO_RECORDING,
            )?,
            commit_position: add(
                CLUSTER_COMMIT_POSITION,
                "cluster.commit_position",
                core.commit_position(),
            )?,
            counts: {
                // Each count's counter, by the id the core pairs it with and under the
                // name `counters.toml` gives that id (ADR 0067). Every id of
                // `by_counter` is an entry of that table, which its doctest checks,
                // so the other name is never a label.
                let mut counts = Vec::with_capacity(Counts::LEN);
                for (id, value) in core.counts().by_counter() {
                    let name = COUNTERS
                        .iter()
                        .find(|entry| entry.id == id)
                        .map_or("cluster.count", |entry| entry.name);
                    counts.push(add(id, name, count_value(value))?);
                }
                counts
            },
            messages_rejected: add(CLUSTER_MESSAGES_REJECTED, "cluster.messages_rejected", 0)?,
            log_recordings_unwritten: add(
                CLUSTER_LOG_RECORDINGS_UNWRITTEN,
                "cluster.log_recordings_unwritten",
                0,
            )?,
            reads: [
                add(
                    CLUSTER_IMAGES_BEYOND_BOUND,
                    "cluster.images_beyond_bound",
                    0,
                )?,
                add(CLUSTER_IMAGES_GONE, "cluster.images_gone", 0)?,
            ],
            lists: [
                add(
                    CLUSTER_LOG_RECORDINGS_LISTED,
                    "cluster.log_recordings_listed",
                    count_value(lists.listed),
                )?,
                add(
                    CLUSTER_LOG_RECORDINGS_UNSYNCED,
                    "cluster.log_recordings_unsynced",
                    count_value(lists.unsynced),
                )?,
                add(
                    CLUSTER_LOG_RECORDINGS_FORGOTTEN,
                    "cluster.log_recordings_forgotten",
                    count_value(lists.forgotten),
                )?,
                add(
                    CLUSTER_TRUNCATIONS_FINISHED,
                    "cluster.truncations_finished",
                    count_value(lists.truncations_finished),
                )?,
                add(
                    CLUSTER_LOG_RECORDINGS_TURNED_AWAY,
                    "cluster.log_recordings_turned_away",
                    count_value(lists.turned_away),
                )?,
            ],
            sessions: add(CLUSTER_SESSIONS, "cluster.sessions", 0)?,
            session_counts: {
                // As the election's counts above: each under the name `counters.toml`
                // gives its id (ADR 0115).
                let mut counts = Vec::with_capacity(SessionCounts::LEN);
                for (id, value) in SessionCounts::default().by_counter() {
                    let name = COUNTERS
                        .iter()
                        .find(|entry| entry.id == id)
                        .map_or("cluster.count", |entry| entry.name);
                    counts.push(add(id, name, count_value(value))?);
                }
                counts
            },
        })
    }

    /// Stores what the core holds, each value only when it has moved, and
    /// `log_recording_id`, the recording the member records the live log into or −1.
    /// The recording id is stored before the commit position, and a commit position
    /// only once the counter holds that id, so that no commit position is stored
    /// beside a recording id that does not hold it (`spec/cluster.md`, "The service").
    /// The term is stored before the id of the member this one leads as or follows,
    /// and both before the commit position: a service that reads an entry asks, by
    /// those two, whether its member leads the entry's term still, and loads them in
    /// the reverse order (the fifth rule of order there; ADR 0118). Keep that order.
    /// Returns the recording id the counter holds after it. `module` is the module's
    /// own two counts: the consensus messages it rejected, and the duty cycles in
    /// which it could not write the file of its log's recordings. `lists` is its
    /// counts of the record of those recordings in its log directory. `reads` is what its
    /// polls passed over.
    fn store(
        &mut self,
        core: &Consensus,
        module: [u64; 2],
        lists: ListCounts,
        reads: ReadCounts,
        log_recording_id: i64,
        sessions: &Sessions,
    ) -> i64 {
        let [messages_rejected, log_recordings_unwritten] = module;
        let counts: Counts = core.counts();
        self.role.store(role_code(core));
        self.election_state
            .store(i64::from(core.election_state().code()));
        self.leadership_term_id.store(core.leadership_term_id());
        self.leader_member_id.store(core.leader_gauge());
        self.election_cause
            .store(i64::from(core.election_cause().code()));
        self.vote_floor.store(core.vote_floor());
        self.voters_unheard.store(core.voters_unheard());
        self.floor_answer.store(core.floor_answer());
        self.truncation_owed.store(core.truncation_owed());
        self.append_position.store(core.append_position());
        if self.log_recording_id.store(log_recording_id) {
            self.commit_position.store(core.commit_position());
        }
        for (stored, (_, value)) in self.counts.iter_mut().zip(counts.by_counter()) {
            stored.store(count_value(value));
        }
        self.messages_rejected.store(count_value(messages_rejected));
        self.log_recordings_unwritten
            .store(count_value(log_recordings_unwritten));
        for (stored, value) in self.reads.iter_mut().zip([reads.beyond_bound, reads.gone]) {
            stored.store(count_value(value));
        }
        let values = [
            lists.listed,
            lists.unsynced,
            lists.forgotten,
            lists.truncations_finished,
            lists.turned_away,
        ];
        for (stored, value) in self.lists.iter_mut().zip(values) {
            stored.store(count_value(value));
        }
        self.sessions
            .store(i64::try_from(sessions.open()).unwrap_or(i64::MAX));
        for (stored, (_, value)) in self
            .session_counts
            .iter_mut()
            .zip(sessions.counts().by_counter())
        {
            stored.store(count_value(value));
        }
        self.log_recording_id.last
    }
}

/// One cluster member's consensus module, a client of the driver in its directory.
pub struct ConsensusModule {
    core: Consensus,
    consensus: Subscription,
    /// The member's sessions, and its subscription on its `ingress` endpoint (ADR
    /// 0115, ADR 0116).
    sessions: Sessions,
    ingress: Subscription,
    /// The session id of the ingress image whose message the sessions left unread:
    /// until that message is taken, nothing of another image is read.
    held_ingress: Option<i32>,
    /// The member's read of its own committed log, for its sessions, and the position
    /// after the last entry it handed them.
    session_log: Option<CommittedLog>,
    session_log_position: i64,
    /// The member's snapshot of its sessions, one at a time, and the file that lists
    /// the ones it took (ADR 0128, ADR 0129).
    snapshot: ModuleSnapshot,
    /// The position after the last cluster action asking for a snapshot that the
    /// member read in its log or appended to it: a leader asks for the next one a
    /// snapshot interval past it.
    snapshot_asked_at: i64,
    /// The member's side of the control toggle, by which a command on its host asks
    /// it for a snapshot: its look in the counters file and its two gauges.
    toggle: ControlToggle,
    /// The timers the service beside this member told it of, and its four counters
    /// of them (`spec/cluster.md`, "The service", "Timers"; ADR 0151).
    timers: ModuleTimers,
    io: ClientIo,
    counters: Counters,
    messages_rejected: u64,
    /// The fault of a read of the consensus stream that a cycle held back, because a
    /// message the same read had handed over faulted first and that cycle returned the
    /// message's fault. The next cycle returns this one before it reads (work item 459).
    held_poll_fault: Option<Fault>,
    /// The duty cycles in which the file of the log's recordings could not be
    /// written, `cluster.log_recordings_unwritten` (ADR 0103).
    log_recordings_unwritten: u64,
    started: Instant,
    /// The clock of the last duty cycle, which an offer between two cycles is stamped
    /// with: the clock is read once a cycle and never per entry.
    clock: Clock,
    /// The module's hold on its log directory, the directory opened and locked
    /// ([`hold_log_dir`]; ADR 0152). The last field, so that it is dropped after the
    /// member's files are closed.
    _log_dir_hold: std::fs::File,
}

/// Takes a consensus module's hold on its log directory (`spec/durable-log.md`, "The
/// driver"; ADR 0152): an exclusive advisory lock of the operating system on the
/// directory itself, tried once. The driver's lock is on the directory's catalog (ADR
/// 0025), so the two never meet. The operating system drops the lock with the file this
/// returns, or with the process however it ends, so no hold outlives its module.
fn hold_log_dir(log_dir: &Path) -> Result<std::fs::File, RaftError> {
    let refused = |what, source| RaftError::LogDirectoryLock {
        log_dir: log_dir.to_path_buf(),
        what,
        source,
    };
    // by name: the log directory, not the driver's, and held for the module's life.
    let dir = std::fs::File::open(log_dir).map_err(|source| refused("open", source))?;
    match dir.try_lock() {
        Ok(()) => Ok(dir),
        Err(std::fs::TryLockError::WouldBlock) => Err(RaftError::LogDirectoryHeld {
            log_dir: log_dir.to_path_buf(),
        }),
        Err(std::fs::TryLockError::Error(source)) => Err(refused("lock", source)),
    }
}

impl ConsensusModule {
    /// Starts the member with id `member_id` of the cluster `members` names, the
    /// members string of `spec/cluster.md`, "Members and streams", as a client of the
    /// driver in `dir`, with its record of terms in `log_dir`, the driver's log
    /// directory. It subscribes to the consensus stream on its `consensus` endpoint,
    /// adds a publication to every other member's, and adds its counters; the log comes
    /// with its election.
    ///
    /// A log directory with no catalog is [`RaftError::Catalog`], and nothing is
    /// written into it: `log_dir` must be the directory the driver in `dir` was started
    /// with, whose catalog says where each of the member's recordings of the log
    /// begins (ADR 0093).
    ///
    /// The module holds `log_dir` for its life, by an exclusive advisory lock of the
    /// operating system on the directory itself, taken before it reads or writes any
    /// of its files and dropped with the module, or with its process however that
    /// ends (ADR 0152). A directory another module holds, of any member id and in any
    /// process, is [`RaftError::LogDirectoryHeld`], and nothing is written into it.
    ///
    /// On the log directory it kept the member takes up its log (`spec/cluster.md`, "A
    /// member's start"; ADR 0089, ADR 0108): the candidate term it stored, its record
    /// of terms, and the recordings its record of the log's recordings names, each
    /// with the stop the catalog holds for it, which is where its log ends. A term
    /// the record of terms holds above that end is deleted: a truncation the member's
    /// stop cut short. Nothing else shortens the log a member starts on. A directory
    /// of another member's, a record of terms that holds a term beside no record of
    /// the log's recordings, which a version before ADR 0108 left
    /// ([`RaftError::Recordings`]), a log beside a record of terms that holds no
    /// term ([`RaftError::TermsLost`]), and a catalog that does not hold the
    /// recordings the record names ([`RaftError::ListedRecording`]) are each refused
    /// with what to do, and the member does not start.
    ///
    /// The member's own state, its sessions, is taken from the newest snapshot of it
    /// that the member's snapshots file lists and the driver plays back whole, and
    /// the member's read of its log begins at that snapshot's position
    /// ([`ConsensusModule::session_log_position`]); with none, the table is empty and
    /// the read begins at 0 (ADR 0130). The log need be whole from that position
    /// alone: recordings below it that the member forgot, or that were purged, do
    /// not refuse the start, a log that begins above it is
    /// [`RaftError::LogForgotten`], and a log that ends below it is refused too:
    /// [`RaftError::ListedRecording`] with [`ListedFound::EndsBelowSnapshot`] when
    /// its last recordings are gone, and [`RaftError::LogShort`] when the catalog
    /// holds every one of them.
    pub fn start(
        dir: impl AsRef<Path>,
        log_dir: impl AsRef<Path>,
        members: &str,
        member_id: i32,
    ) -> Result<Self, RaftError> {
        let mut parsed = [EMPTY_MEMBER; MAX_MEMBERS];
        let count = parse_members(members.as_bytes(), &mut parsed, Some(member_id))
            .map_err(RaftError::Members)?;
        let parsed = parsed.get(..count).unwrap_or(&[]);
        // The members the string gives a vote, and those it marks standbys, each in
        // the string's order (`spec/cluster.md`, "Standbys"; ADR 0134).
        let mut voters = [0i32; MAX_MEMBERS];
        let mut standbys = [0i32; MAX_MEMBERS];
        let (mut voting, mut standing) = (0usize, 0usize);
        for member in parsed {
            let (ids, held) = if member.standby {
                (&mut standbys, &mut standing)
            } else {
                (&mut voters, &mut voting)
            };
            if let Some(slot) = ids.get_mut(*held) {
                *slot = member.id;
                *held = held.saturating_add(1);
            }
        }
        // The seed of the member's nomination delays: the operating system's, through
        // the standard library's `RandomState`, mixed with the member id, so that two
        // members never draw one sequence (ADR 0077).
        let seed = {
            use std::hash::{BuildHasher, Hasher};
            let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
            hasher.write_i32(member_id);
            hasher.finish()
        };
        let core = Consensus::with_standbys(
            voters.get(..voting).unwrap_or(&[]),
            standbys.get(..standing).unwrap_or(&[]),
            member_id,
            seed,
        )
        .map_err(RaftError::Member)?;
        let Some(own) = parsed.iter().find(|member| member.id == member_id) else {
            return Err(RaftError::Member(MembersRefused::NotAMember {
                id: member_id,
            }));
        };
        // What a redirect and a new leader event carry: every member's ingress
        // endpoint, in the string's order (`spec/cluster.md`, "Session event,
        // template 2"). It must fit one frame of the egress stream.
        let ingress_endpoints = parsed
            .iter()
            .map(|member| format!("{}={}", member.id, host_port(&member.ingress)))
            .collect::<Vec<_>>()
            .join(",");
        if ingress_endpoints.len() > MAX_INGRESS_ENDPOINTS_LENGTH {
            return Err(RaftError::IngressEndpoints {
                length: ingress_endpoints.len(),
            });
        }

        // The driver's catalog, which the driver created when it started on this
        // directory: a directory without one is not the driver's. It is opened before
        // the `terms` file, which is created when it is not there, so that a
        // directory the module refuses is left as it was.
        let catalog = CatalogReader::open(log_dir.as_ref())?;
        // The module's hold on the directory, before it reads or writes any of its
        // files: a second module on it is refused here, and every check below reads
        // files that no other module is writing (ADR 0152).
        let log_dir_hold = hold_log_dir(log_dir.as_ref())?;
        // A `terms` file that is not there is created, for a member on a new log
        // directory. A directory that holds a recording of the log is not new: its
        // member recorded a term before it recorded an entry, so its `terms` file was
        // removed, and with it the votes the member cast. It is refused before the
        // file is created, so that the directory is left as it was (ADR 0104).
        if !TermsFile::path_in(log_dir.as_ref()).exists()
            && let Some(recording_id) = log_recording_in(&catalog)?
        {
            return Err(RaftError::TermsLost {
                recording_id,
                log_end: -1,
            });
        }
        let mut terms = TermsFile::open(log_dir.as_ref())?;
        // A member whose record holds a term holds a log, and is given no new record
        // of its recordings: an empty one would say that it holds none, and the
        // member would start with a log shorter than it reported (ADR 0108).
        let mut recordings = if terms.log_leadership_term_id() == -1 {
            RecordingsFile::open(log_dir.as_ref(), member_id)?
        } else {
            RecordingsFile::open_kept(log_dir.as_ref(), member_id)?
        };

        let recordings_path = dir
            .as_ref()
            .join(format!("{LOG_RECORDINGS_FILE_PREFIX}{member_id}"));
        let recordings_tmp_path = dir.as_ref().join(format!(
            "{LOG_RECORDINGS_FILE_PREFIX}{member_id}{LOG_RECORDINGS_TMP_SUFFIX}"
        ));
        let mut client = Cavalry::connect_to(dir)?;
        // The log the member kept, before it reads a message: its recordings and
        // where they end. Then, in a truncation's order, the record of them as the
        // catalog holds them, and a record of terms that holds no term above that
        // end: a truncation the member's stop cut short ends here.
        // The newest snapshot of the module that the member's file lists and the
        // driver plays back whole: the state the start begins from, and where its
        // read of its log begins. With none, an empty table and position 0. The
        // log need be whole from that position alone (ADR 0130).
        // The member's table of sessions is filled as the snapshot is chosen. A
        // snapshot whose sessions the table does not take whole is passed over, as
        // one that cannot be read: the member never begins its read at a snapshot's
        // position with another state than that snapshot's (invariant 1).
        let snapshots = SnapshotsFile::open(log_dir.as_ref(), member_id)?;
        let mut sessions = Sessions::new(member_id, ingress_endpoints.as_bytes());
        let (restored, passed_over) = snapshot::load(
            &mut client,
            &snapshots,
            |recording_id| {
                matches!(
                    cataloged(&catalog, recording_id),
                    Ok(Cataloged::Held {
                        start,
                        stream_id: SNAPSHOT_STREAM_ID,
                        stop: Some(stop),
                    }) if stop > start
                )
            },
            |restored| {
                let mut table = Sessions::new(member_id, ingress_endpoints.as_bytes());
                let whole = restored.sessions.iter().all(|session| {
                    table.restore_session(
                        START_CLOCK,
                        OpenSession {
                            id: session.id,
                            correlation_id: session.correlation_id,
                            opened_log_position: session.opened_log_position,
                            response_channel: &session.response_channel,
                        },
                    )
                });
                if whole {
                    table.restore_next_session_id(restored.next_session_id);
                    sessions = table;
                }
                whole
            },
        );
        let from = restored
            .as_ref()
            .map_or(0, |restored| restored.log_position);
        // A recording the catalog lacks at the end of the record is a truncation the
        // member's stop cut short, `cut_short`; one that holds nothing is not, and
        // neither is one purged below the snapshot, at the record's head.
        let (kept, stopped_at, cut_short) = kept_log(
            recordings.floor_position(),
            from,
            recordings.entries(),
            |recording_id| cataloged(&catalog, recording_id),
            |recording_id| stop_listed(&mut client, &catalog, recording_id),
        )
        // The refusal of a log that begins above the snapshot says how many newer
        // snapshots the start could not read.
        .map_err(|error| match error {
            RaftError::LogForgotten {
                floor_position,
                from_position,
                recordings,
                ..
            } => RaftError::LogForgotten {
                floor_position,
                from_position,
                recordings,
                snapshots_passed_over: passed_over,
            },
            other => other,
        })?;
        // A log and no term of it: the record of terms is not the one this log was
        // recorded beside, and the member's votes went with it.
        if stopped_at > 0 && terms.log_leadership_term_id() == -1 {
            return Err(RaftError::TermsLost {
                recording_id: kept.front().map_or(-1, |first| first.recording_id),
                log_end: stopped_at,
            });
        }
        let floor = kept.front().map_or(stopped_at, |first| first.start);
        let unchanged = recordings.floor_position() == floor
            && recordings.entries().len() == kept.len()
            && recordings
                .entries()
                .iter()
                .zip(&kept)
                .all(|(listed, kept)| listed.recording_id == kept.recording_id);
        // What the start counts, stored once the member has its counters: the list
        // a creation wrote, the list written here, and the truncation finished.
        let mut list_counts = ListCounts {
            listed: u64::from(recordings.was_created()),
            ..ListCounts::default()
        };
        // Before the list is written, and not after: once it is, a later start finds
        // nothing missing, and a stop between the two would leave a member that votes
        // on a log shorter than it reported (ADR 0213).
        if let Some(floor) = floor_at_start(cut_short, terms.vote_floor().unwrap_or(-1)) {
            terms.set_vote_floor(floor)?;
        }
        if !unchanged {
            // A list that cannot be written ends the start before a term is deleted.
            write_list(&mut recordings, &kept, [None, None], stopped_at)?;
            list_counts.listed += 1;
        }
        // Where the record loses a term, the candidate term keeps it, stored first (ADR
        // 0213).
        let highest_term = terms.log_leadership_term_id();
        let last = terms
            .terms()
            .last()
            .map(|term| (term.leadership_term_id, term.term_base_log_position));
        if let Some(term) = candidate_term_at_start(last, stopped_at, terms.candidate_term()) {
            terms.set_candidate_term(term)?;
        }
        terms.truncate_above(stopped_at)?;
        if cut_short || terms.log_leadership_term_id() != highest_term {
            list_counts.truncations_finished = 1;
        }
        let consensus =
            client.add_subscription(&endpoint_channel(&own.consensus), CONSENSUS_STREAM_ID)?;
        let ingress =
            client.add_subscription(&endpoint_channel(&own.ingress), INGRESS_STREAM_ID)?;
        let mut peers = Vec::with_capacity(MAX_MEMBERS);
        for member in parsed.iter().filter(|member| member.id != member_id) {
            peers.push(Peer {
                id: member.id,
                consensus: client.add_exclusive_publication(
                    &endpoint_channel(&member.consensus),
                    CONSENSUS_STREAM_ID,
                )?,
                log_destination: endpoint_channel(&member.log),
                catchup_channel: endpoint_channel(&member.catchup),
            });
        }
        let replays = peers.iter().map(|_| None).collect();
        // Each counter holds the core's value from its add: −1 for the term and the
        // recording, before a duty cycle has run.
        let counters = Counters::add(&mut client, member_id, &core, list_counts)?;
        // The member's counters of its snapshots, after the others, with what the
        // start took from its snapshots file (ADR 0128, ADR 0129, ADR 0130).
        let snapshot = ModuleSnapshot::open(
            &mut client,
            snapshots,
            member_id,
            (
                restored
                    .as_ref()
                    .map_or(-1, |restored| restored.log_position),
                passed_over,
            ),
        )?;
        // The two gauges a command reads its answer in, after the snapshots' own
        // (ADR 0147).
        let toggle = ControlToggle::open(&mut client, member_id)?;
        // And its timers' counters: a member that starts holds no timer.
        let timers = ModuleTimers::open(&mut client, member_id)?;
        let started = Instant::now();
        Ok(Self {
            core,
            consensus,
            sessions,
            ingress,
            held_ingress: None,
            session_log: None,
            session_log_position: from,
            snapshot,
            snapshot_asked_at: from,
            toggle,
            timers,
            io: ClientIo {
                client,
                terms,
                peers,
                log_control_channel: format!(
                    "cavalry:udp?control={}|control-mode=manual|fc=min",
                    host_port(&own.log)
                ),
                log_endpoint_channel: endpoint_channel(&own.log),
                member_id,
                catchup_endpoint_channel: endpoint_channel(&own.catchup),
                catchup_endpoint: host_port(&own.catchup),
                catchup_subscription: None,
                catchup_armed: None,
                catchup_starting: None,
                catchup_held: None,
                catchup_sync_asked_at: NO_SYNC_ASKED,
                stop_asked: None,
                scratch: Box::new([0u8; 1408]),
                log_publication: None,
                log_term: None,
                destinations_added: 0,
                log_recording: None,
                turned_away: Vec::with_capacity(TURNED_AWAY_RECORDINGS),
                log_base: 0,
                kept,
                recordings,
                list_counts,
                read_counts: ReadCounts::default(),
                log_listed: false,
                replays,
                log_subscription: None,
                armed: None,
                starting: None,
                image: LogImage::Awaited,
                held: None,
                log_floor: 0,
                catalog,
                stopped_at,
                sync_asked_at: NO_SYNC_ASKED,
                recordings_path,
                recordings_tmp_path,
                recordings_file: vec![0; MAX_LOG_RECORDINGS_LENGTH],
                named: NO_RECORDING,
                egress: [const { None }; EGRESS_SLOTS],
            },
            counters,
            messages_rejected: 0,
            held_poll_fault: None,
            log_recordings_unwritten: 0,
            started,
            clock: read_clock(started),
            _log_dir_hold: log_dir_hold,
        })
    }

    /// One duty cycle: the consensus messages that have arrived, at most 16, what a
    /// follower's log subscription holds, the core's own cycle, and the counters that
    /// moved. Returns how much it did, 0 for nothing, for the caller's idle strategy.
    /// An image that a poll passed over is work too, though no message was read: while
    /// more of them wait, the caller is not to idle between them (ADR 0223).
    /// An error is a step the member cannot go on without; the member stays in the
    /// state it was in, and a later call tries the step again. A consensus message
    /// whose step faults does not take the rest of its batch with it: every message
    /// the poll read is handed to the core, as it would be on the next cycle, and the
    /// first fault among them is returned once the batch is done, before the log is
    /// observed. When the read of the stream itself fails in the same cycle, after a
    /// message it had handed over faulted, the member has two faults of one cycle. It
    /// returns the message's fault from that call, since that is the step the member
    /// tries again and the cause a reader needs first, and the read's fault,
    /// [`RaftError::Poll`], from the next call, before it reads anything: neither is
    /// dropped (work item 459). An error of the core's own cycle is returned after the
    /// counters are stored (ADR 0091). One error is
    /// not of that kind: [`RaftError::LogRecordings`], a file of the log's recordings
    /// that could not be written, is returned after the core's cycle has run, so the
    /// member has moved on, records and replicates, and names no recording to a
    /// service until a later call writes the file (ADR 0103).
    pub fn do_work(&mut self) -> Result<usize, RaftError> {
        self.clock = read_clock(self.started);
        let clock = self.clock;
        // The fault of the last cycle's read, which that cycle held back behind the
        // fault of a message the same read had handed over.
        if let Some(held) = self.held_poll_fault.take() {
            return Err(RaftError::Poll(held));
        }
        let reads_before = self.io.read_counts;
        let Self {
            core,
            consensus,
            sessions,
            ingress,
            held_ingress,
            session_log,
            session_log_position,
            io,
            messages_rejected,
            held_poll_fault,
            ..
        } = self;
        let mut fault = None;
        // A member in init reads nothing (`spec/cluster.md`, "Messages during an
        // election"): what has arrived stays on the stream for the cycle after the
        // member has left init. Init can last several cycles, while a recording's
        // stop is asked and not yet read, and a message polled in it would be taken
        // from the stream and acted on by nobody. A message of a batch can itself
        // move the core to init, by a term above the member's own or a step that
        // fails its election. So the stream is read by a controlled poll (ADR 0114),
        // and the read stops there: the message that moved the core is taken, and
        // ends its image's read, and every fragment the call hands over after it, of
        // any image, is left where it is, to be read once the member has left init
        // (work item 282).
        let polled = if core.election_state() == ElectionState::Init {
            Ok(0)
        } else {
            consensus.controlled_poll(
                |body, header| {
                    if core.election_state() == ElectionState::Init {
                        return Action::Abort;
                    }
                    // A consensus message is one frame; a fragment of something longer
                    // is none of this page's, and is counted as a message that failed
                    // its length.
                    let whole = header.flags().contains(Flags::UNFRAGMENTED);
                    match Message::parse(Stream::Consensus, body) {
                        Ok(message) if whole => {
                            // A message that faults leaves the rest of the poll's
                            // batch to the core all the same. They are what the next
                            // cycle would have read, and a message taken from the
                            // stream and handed to nobody is lost with no count
                            // (invariant 4). The first fault is the one returned.
                            // With the session of the frame it came in, which a leader
                            // names in a floor answer (ADR 0163).
                            if let Err(error) =
                                core.on_message_in(clock, &message, header.session_id(), io)
                                && fault.is_none()
                            {
                                fault = Some(error);
                            }
                        }
                        _ => *messages_rejected += 1,
                    }
                    if core.election_state() == ElectionState::Init {
                        Action::Break
                    } else {
                        Action::Continue
                    }
                },
                CONSENSUS_POLL_LIMIT,
            )
        };
        let polled = passed_over(polled, &mut io.read_counts);
        // The core's fault before the read's own. A read can fail after it handed a
        // message over, on a later frame of the same image or on another image, and
        // that message's fault happened first: returning the read's error alone would
        // drop it, and whoever reads the member's end would read the wrong cause
        // (invariant 4). The read's fault is kept for the next call.
        if let Some(error) = fault {
            *held_poll_fault = polled.err();
            return Err(error);
        }
        let read = polled.map_err(RaftError::Poll)?;
        io.observe_log()?;
        io.observe_catchup()?;
        // The core's fault is returned after the counters are stored: a member that
        // faults at a step it tries again each cycle, a replay it cannot start, still
        // shows its role, its state and its counts (ADR 0091).
        let stepped = core.do_work(clock, io);
        // A recording the election was just told of joins the member's log here, with
        // the record that names it synced; the next cycle reports what it holds (ADR
        // 0108). Its error is returned after the core's own.
        let listed = io.list_counted();
        // The member's sessions, after the election's cycle and with what it left.
        // Their error is returned after the core's own, and after the counters are
        // stored, as the core's is.
        let mut due = None;
        let session_work = work_sessions(
            core,
            io,
            sessions,
            ingress,
            held_ingress,
            session_log,
            session_log_position,
            messages_rejected,
            clock,
            self.snapshot.is_writing(),
            &mut due,
        );
        // The snapshot a cluster action asked for begins in the cycle that read the
        // action, and moves a step in each cycle after it. A snapshot that fails is
        // counted and is no fault of the member's; only a list that cannot be
        // written is, returned after the core's own.
        if let Some(due) = due {
            self.snapshot_asked_at = self.snapshot_asked_at.max(due.log_position);
            self.snapshot.begin(&mut self.io.client, due);
        }
        let snapshot_work = self
            .snapshot
            .do_work(
                &mut self.io.client,
                &self.sessions,
                self.core.append_position(),
            )
            .map_err(RaftError::Snapshots);
        // A leader that serves asks for a snapshot when its log has grown by the
        // snapshot interval since the last one asked for. An action the log does not
        // take is asked again on a later cycle.
        let asked = self.ask_snapshot_at_the_interval();
        // And when a command on its host asks, with a control toggle: a look of a
        // few records of the counters file, no more often than each millisecond.
        let toggled = self.take_control_toggle();
        // What the service beside this member says of the snapshots it took, read
        // and listed here. Its error, a stream that stopped or a list that could
        // not be written, is returned after the core's own.
        let acks_work = self.work_service_acks();
        // And the timer events that are due, while this member leads.
        let timers_work = self.append_timer_events();
        // The file of the log's recordings is written before the counter names a
        // recording it did not name (`spec/cluster.md`, "The service"; ADR 0103). A
        // file that could not be written leaves the counter at −1, and the next
        // cycle writes it again; its error is returned after the core's own.
        let mut written = Ok(());
        let log_recording_id = match self.io.live_recording() {
            Some((id, start)) if id != self.io.named => {
                match self.io.write_log_recordings(id, start) {
                    Ok(()) => id,
                    Err(error) => {
                        // Counted, so that `cavalry doctor` tells this member from
                        // one whose recording never started (invariant 4).
                        self.log_recordings_unwritten =
                            self.log_recordings_unwritten.saturating_add(1);
                        written = Err(error);
                        NO_RECORDING
                    }
                }
            }
            Some((id, _)) => id,
            None => NO_RECORDING,
        };
        self.io.named = self.counters.store(
            &self.core,
            [self.messages_rejected, self.log_recordings_unwritten],
            self.io.list_counts,
            self.io.read_counts,
            log_recording_id,
            &self.sessions,
        );
        self.snapshot.store();
        self.timers.store();
        let work = read + stepped?;
        listed?;
        written?;
        asked?;
        toggled?;
        let passed = self.io.read_counts.passed_since(&reads_before);
        Ok(work + passed + session_work? + snapshot_work? + acks_work? + timers_work?)
    }

    /// Reads the consensus module stream, at most [`SERVICE_ACK_LIMIT`] messages a
    /// duty cycle, and lists a service's snapshot for each service ack that names
    /// one the member can hold (`spec/cluster.md`, "The member's list of a service's
    /// snapshots"; ADR 0131). A schedule timer and a cancel timer change the
    /// member's timers, whatever its role (`spec/cluster.md`, "The service",
    /// "Timers", "The member's timers"; ADR 0151). A message that is none of the
    /// three is counted as rejected. The member answers nothing: a service does not
    /// wait for it.
    ///
    /// Nothing here runs for a message of the log. A cycle that reads nothing costs
    /// the poll of an empty stream; an ack costs a read of the catalog and a write
    /// and a sync of the snapshots file, once in a snapshot interval; and a timer
    /// message costs a search of the member's table and, for a new id, a move in
    /// it. A cycle that read a message is followed by the next at once, so a
    /// service's refresh of 1,024 timers is read in about a hundred cycles.
    fn work_service_acks(&mut self) -> Result<usize, RaftError> {
        let mut acks = [None; SERVICE_ACK_LIMIT];
        let timers = &mut self.timers;
        let read_acks = self.snapshot.read_acks(&mut acks, |word| timers.take(word));
        let (read, told, rejected) =
            passed_over(read_acks, &mut self.io.read_counts).map_err(RaftError::Poll)?;
        self.messages_rejected = self.messages_rejected.saturating_add(rejected);
        let commit_position = self.core.commit_position();
        for ack in acks.iter().flatten() {
            let held = matches!(
                cataloged(&self.io.catalog, ack.recording_id)?,
                Cataloged::Held {
                    start,
                    stream_id: SERVICE_SNAPSHOT_STREAM_ID,
                    stop: Some(stop),
                } if stop > start
            );
            // The term the snapshot's position is in: the newest whose base is below
            // it. A snapshot is of the position after an entry, and a term's base is
            // where its first entry begins.
            let term = self.io.terms.terms().fold(None, |found, term| {
                if term.term_base_log_position < ack.log_position {
                    Some((term.leadership_term_id, term.term_base_log_position))
                } else {
                    found
                }
            });
            self.snapshot
                .list_service(*ack, held, commit_position, term)
                .map_err(RaftError::Snapshots)?;
        }
        Ok(read + told)
    }

    /// Appends a timer event for each timer this member holds whose deadline its
    /// wall clock has reached, the earliest first and at most
    /// [`MAX_TIMER_EVENTS_PER_DUTY_CYCLE`], while it leads with its election closed
    /// (`spec/cluster.md`, "The service", "Timers", "The leader's timer events";
    /// ADR 0151), and of two that are due with one deadline the lower correlation
    /// id first (ADR 0158). It marks each with the position at which its event
    /// begins, so that it appends no second event for it until a schedule timer
    /// names it again. An event the back-pressured log does not take is appended on
    /// a later cycle, and its timer is not marked. A member that does not lead
    /// appends none.
    ///
    /// A cycle with no timer due costs one compare while the table has not changed
    /// since the last look: the table keeps its earliest deadline. After a timer
    /// message or an append, the next look scans the table once, 2,048 slots at the
    /// most.
    fn append_timer_events(&mut self) -> Result<usize, RaftError> {
        let leads =
            self.core.role() == Role::Leader && self.core.election_state() == ElectionState::Closed;
        if !leads {
            return Ok(0);
        }
        let mut appended = 0;
        while appended < MAX_TIMER_EVENTS_PER_DUTY_CYCLE {
            let Some(correlation_id) = self.timers.due(self.clock.time_ms) else {
                break;
            };
            // Where the event begins, if the log takes it.
            let begins = self
                .io
                .log_publication
                .as_ref()
                .and_then(|publication| publication.position().ok())
                .unwrap_or(0);
            if self
                .core
                .timer_event(self.clock, correlation_id, &mut self.io)?
                .is_err()
            {
                break;
            }
            self.timers.appended(correlation_id, begins);
            appended += 1;
        }
        Ok(appended)
    }

    /// What this member has counted of its timers, and how many it holds
    /// (`cluster.timers`).
    pub fn timer_counts(&self) -> (TimerCounts, usize) {
        (self.timers.counts(), self.timers.len())
    }

    /// Appends the cluster action that asks every member for a snapshot when this
    /// member leads, serves its sessions, and its log has grown by
    /// [`SNAPSHOT_INTERVAL`] since the last such action it read or appended.
    fn ask_snapshot_at_the_interval(&mut self) -> Result<(), RaftError> {
        let serves = self.core.role() == Role::Leader
            && self.core.election_state() == ElectionState::Closed
            && self.session_log_position >= self.core.term_base_log_position();
        if !serves {
            return Ok(());
        }
        let Some(Ok(position)) = self.io.log_publication.as_ref().map(Publication::position) else {
            return Ok(());
        };
        if position.saturating_sub(self.snapshot_asked_at) < SNAPSHOT_INTERVAL {
            return Ok(());
        }
        self.append_snapshot_action(position).map(|_| ())
    }

    /// Appends the action at `position`, the log publication's, and notes where the
    /// log then ends. `None` when it was not appended: the core refuses, which a
    /// leader that serves is never refused but for back pressure. Else the position
    /// after the action's entry, the snapshot's log position, itself `None` when the
    /// publication's position could not be read after the append.
    fn append_snapshot_action(&mut self, position: i64) -> Result<Option<Option<i64>>, RaftError> {
        let appended = self
            .core
            .snapshot(self.clock, position, &mut self.io)?
            .is_ok();
        if !appended {
            return Ok(None);
        }
        let end = self
            .io
            .log_publication
            .as_ref()
            .and_then(|publication| publication.position().ok());
        self.snapshot_asked_at = self.snapshot_asked_at.max(end.unwrap_or(position));
        self.snapshot.count_action();
        Ok(Some(end))
    }

    /// Takes a control toggle, when this member leads and a look finds one that asks
    /// for a snapshot (`spec/cluster.md`, "Snapshots", "The control toggle"; ADR
    /// 0147): the leader appends the cluster action and stores what it took for the
    /// command that asked. It takes one only while it takes no snapshot of its own
    /// and its read of its log has passed every action it appended, so that the
    /// action it appends is the one snapshot being taken; until then the toggle
    /// waits where it is. An action the back-pressured log does not take is tried
    /// at the next look. A member that does not lead looks for none.
    fn take_control_toggle(&mut self) -> Result<(), RaftError> {
        let serves = self.core.role() == Role::Leader
            && self.core.election_state() == ElectionState::Closed
            && self.session_log_position >= self.core.term_base_log_position();
        if !serves {
            return Ok(());
        }
        let Some(found) = self
            .toggle
            .look(self.io.client.counters(), self.clock.now_ns)
        else {
            return Ok(());
        };
        let Some(Ok(position)) = self.io.log_publication.as_ref().map(Publication::position) else {
            return Ok(());
        };
        // The last action this member appended, where its log still holds it: a
        // leader that was deposed with an action not yet committed had its log cut
        // below that action, and the position it noted then is past where its log
        // ends now. Its read never reaches a position the log does not have.
        let asked_at = self.snapshot_asked_at.min(position);
        if !self.snapshot.is_idle() || self.session_log_position < asked_at {
            return Ok(());
        }
        if let Some(end) = self.append_snapshot_action(position)? {
            self.toggle.took(found, end);
        }
        Ok(())
    }

    /// Asks every member of the cluster for a snapshot, for the leader's own process:
    /// appends a cluster action to the log, which each member acts on when it is
    /// committed and the member's read of its log reaches it (`spec/cluster.md`,
    /// "Snapshots"; ADR 0129). A leader asks by itself each time its log has grown
    /// by the snapshot interval, so a program calls this only to have a snapshot
    /// now. A follower, a leader whose election has not closed and a back-pressured
    /// log are [`RaftError::Offer`], each with what to do, as for
    /// [`ConsensusModule::offer`].
    pub fn snapshot(&mut self) -> Result<(), RaftError> {
        let position = self
            .io
            .log_publication
            .as_ref()
            .and_then(|publication| publication.position().ok())
            .unwrap_or(0);
        let asked = self
            .core
            .snapshot(self.clock, position, &mut self.io)?
            .map_err(RaftError::Offer);
        if asked.is_ok() {
            let end = self
                .io
                .log_publication
                .as_ref()
                .and_then(|publication| publication.position().ok())
                .unwrap_or(position);
            self.snapshot_asked_at = self.snapshot_asked_at.max(end);
            self.snapshot.count_action();
        }
        asked
    }

    /// What this member has counted of its snapshots: the actions it appended as the
    /// leader, and the snapshots it began, wrote, took and gave up.
    pub fn snapshot_counts(&self) -> SnapshotCounts {
        self.snapshot.counts()
    }

    /// The log position of the newest snapshot of its consensus module that this
    /// member's snapshots file lists, `None` when it lists none: every entry below
    /// it is in that snapshot.
    pub fn snapshot_position(&self) -> Option<i64> {
        Some(self.snapshot.newest_position()).filter(|position| *position >= 0)
    }

    /// What this member has counted of the snapshots of the service beside it: the
    /// ones it listed for a service ack, and the acks it listed nothing for
    /// (`spec/cluster.md`, "The member's list of a service's snapshots"; ADR 0131).
    pub fn service_snapshot_counts(&self) -> ServiceSnapshotCounts {
        self.snapshot.service_counts()
    }

    /// The log position of the newest snapshot of a service that this member's
    /// snapshots file lists, `None` when it lists none.
    pub fn service_snapshot_position(&self) -> Option<i64> {
        Some(self.snapshot.newest_service_position()).filter(|position| *position >= 0)
    }

    /// The position this member's log is needed from, `cluster.log_purge_position`:
    /// the lower of the log positions of the newest snapshot of its consensus module
    /// and of the newest snapshot of a service that it lists, 0 while it lists no
    /// snapshot of one of the two (`spec/cluster.md`, "A member's start"; ADR 0132).
    /// Nothing is deleted by it in this version: every member keeps its whole log (ADR
    /// 0215). The position assumes a service whose program calls
    /// `ClusterService::restore` at its start. The member cannot tell whether it
    /// does: a service that takes snapshots and never calls it reads the log from
    /// position 0 all the same.
    pub fn log_purge_position(&self) -> i64 {
        self.snapshot.purge_position()
    }

    /// Appends `payload` to the cluster's log as a session message of no session, for
    /// the leader's own process (`spec/cluster.md`, "Session message header, template
    /// 1"). It is committed once a quorum has recorded it, which
    /// [`ConsensusModule::commit_position`] says. The entry carries the cluster's time
    /// of the last duty cycle. A follower, a leader whose election
    /// has not closed and a back-pressured log are [`RaftError::Offer`], each with what
    /// to do; a payload over [`MAX_PAYLOAD_LENGTH`] is [`RaftError::PayloadTooLong`].
    pub fn offer(&mut self, payload: &[u8]) -> Result<(), RaftError> {
        if payload.len() > MAX_PAYLOAD_LENGTH {
            return Err(RaftError::PayloadTooLong {
                length: payload.len(),
            });
        }
        self.core
            .offer(self.clock, payload, &mut self.io)?
            .map_err(RaftError::Offer)
    }

    /// How far this member has read its own committed log for its sessions: the
    /// position after the last entry it handed them, and before the first the log
    /// position of the snapshot it started from, 0 when it started from none (ADR
    /// 0130). It follows
    /// the commit position by the member's read through its driver's replayer, and
    /// a leader serves sessions once it has reached its term base log position (ADR
    /// 0116).
    pub fn session_log_position(&self) -> i64 {
        self.session_log_position
    }

    /// This member's id.
    pub fn member_id(&self) -> i32 {
        self.core.member_id()
    }

    /// This member's role.
    pub fn role(&self) -> Role {
        self.core.role()
    }

    /// The state of this member's election, closed when none runs.
    pub fn election_state(&self) -> ElectionState {
        self.core.election_state()
    }

    /// The term this member leads or follows, −1 before the first.
    pub fn leadership_term_id(&self) -> i64 {
        self.core.leadership_term_id()
    }

    /// This member's append position: what its recording of the log has synced.
    pub fn append_position(&self) -> i64 {
        self.core.append_position()
    }

    /// The commit position this member knows. It falls in one case alone: to the end of
    /// the member's log, as the member begins to lead a term or takes a leader (ADR 0225).
    pub fn commit_position(&self) -> i64 {
        self.core.commit_position()
    }

    /// What this member has counted, as its counters in the counters file say it.
    pub fn counts(&self) -> Counts {
        self.core.counts()
    }

    /// The id of this member's recording of the log, once it has one: the leader's of
    /// its publication, a follower's of the leader's image once its election has been
    /// told where that recording begins and it begins where the member's log ended
    /// (ADR 0093); `None` before the first and
    /// from when the member has left the log, its recording's stop read, until it has
    /// joined it again. A leave that failed holds the recording, named, while the next
    /// cycle tries it again. Each duty
    /// cycle stores it in `cluster.log_recording_id`, −1 for `None`, before the commit
    /// position (`spec/cluster.md`, "The service").
    pub fn log_recording_id(&self) -> Option<i64> {
        self.io.live_recording().map(|(id, _)| id)
    }

    /// Stops the module. It stores −1 in `cluster.log_recording_id`, closes its client,
    /// which removes its publications, its subscriptions and its counters, and then
    /// removes its file of the log's recordings (`spec/cluster.md`, "The log's
    /// recordings"; ADR 0103). The store comes first because it is done when it
    /// returns, and the driver removes a client's counters only when it reads the
    /// command: a service that finds no file loads the counter again, and must not
    /// find there the id of a recording whose file is gone. The member's recordings
    /// are the driver's and stay; the driver stops each when its publication or its
    /// image ends.
    pub fn close(self) -> Result<(), RaftError> {
        self.close_observed(|| ())
    }

    /// [`close`](Self::close), with `stored` called once −1 is stored in
    /// `cluster.log_recording_id` and before anything else is done: the window through
    /// which a test sees that the counter names no recording while the file is there.
    fn close_observed(self, stored: impl FnOnce()) -> Result<(), RaftError> {
        let Self {
            consensus,
            ingress,
            session_log,
            io,
            mut counters,
            ..
        } = self;
        counters.log_recording_id.store(NO_RECORDING);
        stored();
        drop(counters);
        drop(consensus);
        drop(ingress);
        let ClientIo {
            mut client,
            peers,
            log_publication,
            log_subscription,
            egress,
            recordings_path,
            recordings_tmp_path,
            ..
        } = io;
        drop(peers);
        drop(log_publication);
        drop(log_subscription);
        drop(egress);
        // The replay of the member's own log ends with its handle; one the driver
        // has ended already refuses the stop, which is the state asked for.
        if let Some(log) = session_log {
            let _ = log.close(&mut client);
        }
        // The two names are this driver's directory's only while the client's lock
        // file is still where it was made: looked for before the client closes and
        // lets its lock go. A member whose driver was replaced since it attached
        // leaves the names alone, which may be the next driver's member's files by
        // now (ADR 0186).
        let attached = client.confirm_attached().is_ok();
        let closed = client.close();
        // The file, and what a write that failed left under its other name. A file
        // that is not there was never written: the member named no recording. Any
        // other error is ignored too: a file left behind names a recording that the
        // counter no longer names, so no service reads a log from it
        // (`spec/cluster.md`, "The service"), and the driver removes it with the rest
        // of its directory when it next starts. A remove that lands after the look is
        // the exception `spec/cluster.md` names, "The log's recordings".
        if attached {
            // by name: after the look, the exception spec/cluster.md names (ADR 0186).
            let _ = std::fs::remove_file(recordings_path);
            // by name: as above.
            let _ = std::fs::remove_file(recordings_tmp_path);
        }
        Ok(closed?)
    }
}

impl core::fmt::Debug for ConsensusModule {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ConsensusModule")
            .field("member_id", &self.core.member_id())
            .field("role", &self.core.role())
            .field("election_state", &self.core.election_state())
            .field("leadership_term_id", &self.core.leadership_term_id())
            .field("append_position", &self.core.append_position())
            .field("commit_position", &self.core.commit_position())
            .finish()
    }
}

#[cfg(test)]
mod tests;

/// The rule for a refused image, apart from `tests`, whose tests start members and
/// run only with the heavy tests (heavy-tests.txt): this one starts nothing.
#[cfg(test)]
mod refusal_tests {
    use super::*;

    /// An image that went with messages unread, or before its end was seen, is passed
    /// over as a poll that read nothing (ADR 0220): it is a peer, a client or a service
    /// that the member no longer hears.
    #[test]
    fn an_image_that_went_before_its_end_is_passed_over() {
        for reason in [Fault::UNREAD, Fault::END_NOT_SEEN] {
            let went = Fault::Image {
                session_id: 4,
                position: 4096,
                reason,
            };
            assert!(
                matches!(
                    passed_over::<usize>(Err(went), &mut ReadCounts::default()),
                    Ok(0)
                ),
                "{reason}"
            );
            assert!(
                matches!(
                    passed_over::<(usize, usize, u64)>(Err(went), &mut ReadCounts::default()),
                    Ok((0, 0, 0))
                ),
                "{reason}"
            );
        }
    }

    /// An image beyond the 256 that a subscription holds, and one that was gone before it
    /// could be read, are passed over and counted, each apart (ADR 0223).
    #[test]
    fn an_image_beyond_the_bound_and_one_that_was_gone_are_passed_over_and_counted() {
        let mut reads = ReadCounts::default();
        let full = Fault::ImagesFull { session_id: 4 };
        let gone = Fault::Image {
            session_id: 4,
            position: cavalry_client::NULL_POSITION,
            reason: Fault::GONE,
        };
        for fault in [full, gone, full] {
            assert!(
                matches!(passed_over::<usize>(Err(fault), &mut reads), Ok(0)),
                "{fault}"
            );
        }
        assert_eq!(
            reads,
            ReadCounts {
                beyond_bound: 2,
                gone: 1,
                passed: 3,
            }
        );
    }

    /// Each fault that is passed over counts once as work of the duty cycle, whatever its
    /// kind, so that a member that meets many of them does not idle between two (ADR
    /// 0223). A poll that read, and a fault that fails the cycle, add nothing to it.
    #[test]
    fn every_fault_that_is_passed_over_is_work() {
        let image = |reason| Fault::Image {
            session_id: 4,
            position: 4096,
            reason,
        };
        let refused = Fault::ImageRefused {
            error_code: 10,
            count: 3,
        };
        let mut reads = ReadCounts::default();
        for fault in [
            Fault::ImagesFull { session_id: 4 },
            image(Fault::GONE),
            refused,
            image(Fault::UNREAD),
            image(Fault::END_NOT_SEEN),
        ] {
            let before = reads;
            assert_eq!(passed_over::<usize>(Err(fault), &mut reads), Ok(0));
            assert_eq!(reads.passed_since(&before), 1, "{fault}");
        }
        let before = reads;
        assert_eq!(passed_over(Ok(7usize), &mut reads), Ok(7));
        assert!(passed_over::<usize>(Err(image("frame")), &mut reads).is_err());
        assert_eq!(reads.passed_since(&before), 0);
    }

    /// An image the driver refused is passed over as a poll that read nothing, and every
    /// other fault but the two above still fails the duty cycle (ADR 0190).
    #[test]
    fn a_refused_image_is_passed_over_and_every_other_fault_is_not() {
        let refused = Fault::ImageRefused {
            error_code: 10,
            count: 3,
        };
        assert!(matches!(
            passed_over::<usize>(Err(refused), &mut ReadCounts::default()),
            Ok(0)
        ));
        assert!(matches!(
            passed_over::<(usize, usize, u64)>(Err(refused), &mut ReadCounts::default()),
            Ok((0, 0, 0))
        ));
        assert!(matches!(
            passed_over(Ok(7usize), &mut ReadCounts::default()),
            Ok(7)
        ));
        for fault in [
            Fault::Image {
                session_id: 4,
                position: 4096,
                reason: "frame",
            },
            Fault::Closed,
        ] {
            assert_eq!(
                passed_over::<usize>(Err(fault), &mut ReadCounts::default()),
                Err(fault)
            );
        }
    }
}

/// The error of a leader that holds as many recordings of earlier runs as it may, apart
/// from `tests`, whose tests start members and run only with the heavy tests
/// (heavy-tests.txt): this one starts nothing (ADR 0231).
#[cfg(test)]
mod earlier_publications_tests {
    use super::*;

    /// The error names its reason, says that 16 or more earlier runs are there and what
    /// to do, and ends with the section of the reference that explains it, "The log".
    #[test]
    fn the_error_of_a_leader_at_the_bound_says_what_to_do_and_where_to_read() {
        let error = RaftError::EarlierPublications {
            held: TURNED_AWAY_RECORDINGS,
        };
        let message = error.to_string();
        assert_eq!(error.reason(), "earlier-publications");
        assert!(
            message.starts_with("member stopped (earlier-publications): this member leads"),
            "{message}"
        );
        assert!(message.contains(" 16 or more earlier runs "), "{message}");
        assert!(message.contains("Call do_work again"), "{message}");
        assert!(message.ends_with(&format!("; see {DOC_LOG}")), "{message}");
        assert!(DOC_LOG.ends_with("reference/cluster.html#the-log"));
    }
}
