//! A cluster's committed log as a service reads it (`spec/cluster.md`, "The service";
//! ADR 0066): a replay that follows a recording of the log that the cluster member on
//! this driver keeps, polled no further than the member's commit position. The
//! recording is the one that holds the position the log is opened at: the member's
//! live recording, or one below it that the member's file of its log's recordings
//! lists (ADR 0103). A position that file gives to the live recording, and that the
//! live recording has not reached, is no log yet (ADR 0135).

use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cavalry_proto::client_protocol::{ErrorCode, FOLLOW_LENGTH, ReplayStopReason};
use cavalry_proto::cluster::{
    LOG_RECORDINGS_FILE_PREFIX, LogRecordings, MAX_LOG_RECORDINGS_LENGTH,
};
use cavalry_proto::frame::{DataFrameHeader, FRAME_ALIGNMENT};
use cavalry_shm::counters::generated::{
    CLUSTER_COMMIT_POSITION, CLUSTER_LOG_RECORDING_ID, RECORDING_SYNCED_POSITION,
};
use cavalry_shm::counters::{CounterId, CounterValue, CountersReader};
use cavalry_shm::log::Positions;

use crate::client::Cavalry;
use crate::conductor::Shared;
use crate::error::ClientError;
use crate::replay::Replay;
use crate::subscription::{Fault, Image, Subscription};
use cavalry_shm::log::Action;

/// The channel of that stream: the service and its member's driver are on one host.
const CHANNEL: &str = "cavalry:ipc";

/// How many fragments of other sessions on the stream one poll reads past: another
/// service's replay on the same driver, whose publication this subscription would
/// otherwise hold at its own position.
const DISCARD_LIMIT: usize = 64;

/// How long a log whose image has not joined holds a refusal before it ends on it:
/// the driver's replay connect timeout, 5 s (`spec/client-protocol.md`, "Liveness and
/// timeouts"), in which the driver ends a replay that has no subscriber. A replay
/// whose image was refused for this log's subscription may still have one, another
/// reader's subscription on the stream, and then never ends: the log ends on the
/// refusal at this time instead (ADR 0190).
const REFUSAL_HOLD: Duration = Duration::from_secs(5);

/// The member id at the start of a cluster counter's key, little-endian
/// (`counters.toml`, `cluster.commit_position`).
pub(crate) type MemberKey = [u8; 4];

/// Whether record `id` of `counters` is, now, the counter of type `type_id` of the
/// member whose key is `member`: allocated, of that type, and keyed by that member id.
/// A record that cannot be read is not.
pub(crate) fn is_members(
    counters: &CountersReader,
    id: u32,
    type_id: CounterId,
    member: MemberKey,
) -> bool {
    matches!(
        counters.record(id),
        Ok(Some(record))
            if record.type_id() == type_id.0 && record.key().starts_with(&member)
    )
}

/// The first allocated record of type `type_id`, of `member` when one is given, with
/// the member id its key begins with.
pub(crate) fn find(
    counters: &CountersReader,
    type_id: CounterId,
    member: Option<MemberKey>,
) -> Option<(u32, MemberKey)> {
    (0..counters.capacity()).find_map(|id| {
        let record = counters.record(id).ok().flatten()?;
        if record.type_id() != type_id.0 {
            return None;
        }
        let key = MemberKey::try_from(record.key().get(..size_of::<MemberKey>())?).ok()?;
        (member.is_none() || member == Some(key)).then_some((id, key))
    })
}

/// The member on `counters` whose log a service opens: the first that names a
/// recording of its log, as [`CommittedLog::open`] finds it. `None` while the driver
/// hosts no such member. A member names a recording only once it has started, so
/// every counter it adds at its start holds its first value by then.
pub(crate) fn member_with_a_log(counters: &Arc<CountersReader>) -> Option<MemberKey> {
    Bound::find(counters).map(|bound| bound.member)
}

/// What a recording that a position is read from is in the member's log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    /// A recording the member's file lists below its live one.
    Listed,
    /// The member's live recording, by a file that says where it begins: no recording
    /// the file lists holds the position.
    Live {
        /// The file's live start position.
        start: i64,
    },
    /// The member's live recording, of a member that writes no file.
    LiveWithNoFile,
}

impl Part {
    /// Whether `position` is one that the live recording may not have reached yet,
    /// at which an open answers no log while that recording's synced position is
    /// below it (`spec/cluster.md`, "The service"; ADR 0135): a multiple of 32 that
    /// the file gives to the live recording at or above where that recording
    /// begins, or that is the live recording's of a member that writes no file.
    /// Never a position of a recording the file lists, which that recording holds
    /// or has lost to a purge, and never one below where the live recording
    /// begins, which the member's log has forgotten: those are the driver's to
    /// refuse and the caller's to be told.
    fn may_be_ahead(self, position: i64) -> bool {
        // A `usize` of 32 widens to an `i64` without loss.
        position % (FRAME_ALIGNMENT as i64) == 0
            && match self {
                Part::Listed => false,
                Part::Live { start } => position >= start,
                Part::LiveWithNoFile => true,
            }
    }

    /// Whether the driver's code 23 for `position` says that the live recording
    /// stopped below it, which is no log yet as well: only for a position that
    /// [`may_be_ahead`](Self::may_be_ahead) by a file that says where the live
    /// recording begins. With no file the open cannot tell a position above the
    /// recording's stop from one below its start, and the refusal is the caller's.
    fn stopped_below(self, position: i64) -> bool {
        matches!(self, Part::Live { .. }) && self.may_be_ahead(position)
    }
}

/// The recording a replay at a position is started of, and what it is in the member's
/// log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Found {
    recording_id: i64,
    part: Part,
}

/// What the member's file of its log's recordings says of a position
/// ([`recording_at`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FromFile {
    /// The recording the position is read from.
    Recording(Found),
    /// The file is of another live recording than the member's counter named.
    Another,
    /// There is no file.
    Absent,
}

/// The refusal `held` with `count` more images refused, the latest with `error_code`,
/// as the subscription's poll merges the refusals between two polls (ADR 0190).
fn merge_refusals(held: Option<Fault>, error_code: i32, count: u32) -> Fault {
    let before = match held {
        Some(Fault::ImageRefused { count, .. }) => count,
        _ => 0,
    };
    Fault::ImageRefused {
        error_code,
        count: before.saturating_add(count),
    }
}

/// What the driver says recording `recording_id` has synced, which is the recording's
/// extent while it is live (`spec/client-protocol.md`, "Commands"): the value of its
/// `recording.synced_position`, loaded and then checked to be of a record that is the
/// recording's, by the record's type and the recording id its key begins with. `None`
/// when the driver holds no such record: it allocates one before it announces a
/// recording and frees it when the recording stops, so the recording has stopped. One
/// scan of the counters' records, made at an open and never in a poll.
fn synced_position(counters: &CountersReader, recording_id: i64) -> Option<i64> {
    let key = recording_id.to_le_bytes();
    let is_recordings = |id: u32| {
        matches!(
            counters.record(id),
            Ok(Some(record))
                if record.type_id() == RECORDING_SYNCED_POSITION.0
                    && record.key().starts_with(&key)
        )
    };
    (0..counters.capacity()).find_map(|id| {
        if !is_recordings(id) {
            return None;
        }
        let synced = counters.value(id).ok()?.load_acquire();
        // A record that is the recording's after the load was the recording's at the
        // load: a recording id is never reused.
        is_recordings(id).then_some(synced)
    })
}

/// The recording of the member's log that `position` is read from, by the member's
/// file of its log's recordings in the driver directory `dir` (`spec/cluster.md`, "The
/// log's recordings"; ADR 0103): the first recording the file lists that holds the
/// position, and the member's live recording when none does. [`FromFile::Another`]
/// when the file is of another live recording than `live_recording_id`, the one the
/// member's counter named: the member has since named another, or none.
/// [`FromFile::Absent`] when there is no file, which the caller cannot read alone: the
/// member is of a version that writes none, or it has closed and removed its file. A
/// file that cannot be read, or that fails a check of its page, is
/// [`ClientError::Io`], the check as its source.
///
/// The file is read once, whole, and no further than the longest file's length: one
/// byte more is a file too long, which the length's check refuses.
fn recording_at(
    shared: &Shared,
    dir: &Path,
    member: MemberKey,
    live_recording_id: i64,
    position: i64,
) -> Result<FromFile, ClientError> {
    const WHAT: &str = "read the file of the cluster member's log's recordings";
    // An error of the operating system, with what to do about it: the file is the
    // member's, in the driver's directory, and the service's user must be able to
    // read it. Made at the open, never in a poll.
    fn unreadable(source: std::io::Error) -> std::io::Error {
        std::io::Error::new(
            source.kind(),
            format!(
                "{source}. Give the service's user the right to read the files of the \
                 driver directory, which the member's user wrote, as {} says",
                cavalry_proto::doc_url!("how-to/read-the-committed-log", "when-it-does-not-work")
            ),
        )
    }
    let member_id = i32::from_le_bytes(member);
    let path = dir.join(format!("{LOG_RECORDINGS_FILE_PREFIX}{member_id}"));
    // Opened and read by its name, and handed on only once the client's lock file is
    // found where it was made: the file is then of the driver this client attached
    // to (ADR 0186).
    let read = crate::by_name::open(shared, || {
        let file = match std::fs::File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(None);
            }
            Err(source) => {
                return Err(ClientError::Io {
                    what: WHAT,
                    path: path.clone(),
                    source: unreadable(source),
                });
            }
        };
        let mut bytes = Vec::with_capacity(MAX_LOG_RECORDINGS_LENGTH + 1);
        // A `usize` widens to a `u64` without loss.
        let limit = (MAX_LOG_RECORDINGS_LENGTH + 1) as u64;
        if let Err(source) = file.take(limit).read_to_end(&mut bytes) {
            return Err(ClientError::Io {
                what: WHAT,
                path: path.clone(),
                source: unreadable(source),
            });
        }
        Ok(Some(bytes))
    })?;
    let Some(bytes) = read else {
        return Ok(FromFile::Absent);
    };
    match LogRecordings::read(&bytes, member_id) {
        Ok(file) if file.live_recording_id() == live_recording_id => {
            let recording_id = file.recording_at(position);
            // The live recording is the answer when no recording the file lists holds
            // the position, and a member lists its live recording nowhere else.
            let part = if recording_id == live_recording_id {
                Part::Live {
                    start: file.live_start_position(),
                }
            } else {
                Part::Listed
            };
            Ok(FromFile::Recording(Found { recording_id, part }))
        }
        Ok(_) => Ok(FromFile::Another),
        Err(error) => Err(ClientError::Io {
            what: WHAT,
            path,
            source: std::io::Error::new(std::io::ErrorKind::InvalidData, error),
        }),
    }
}

/// The bound of a service's reading: its member's commit position, taken only while the
/// member still names the live recording it named when the log was opened
/// (`spec/cluster.md`, "The service"). That is the recording the service replays, or
/// one above it: a member cuts no recording of its log while it names a live one, so
/// the one check bounds a replay of either (ADR 0103).
struct Bound {
    counters: Arc<CountersReader>,
    member: MemberKey,
    commit: CounterValue,
    recording: CounterValue,
    /// The member's live recording when the log was opened.
    recording_id: i64,
    /// The highest commit position taken from the member's counter.
    commit_position: i64,
    /// The member no longer names the recording, or a record is no longer the
    /// member's: the counters are read no more.
    lost: bool,
}

impl Bound {
    /// The bound over the first member found on `counters` that names a recording of
    /// its log, or `None` when there is none.
    ///
    /// The member's commit position is looked for first and its recording's id read
    /// only then: a member stores −1 as its recording's id before it adds its commit
    /// position, so the id read here is never the 0 a counter holds between its
    /// allocation and its first store.
    fn find(counters: &Arc<CountersReader>) -> Option<Self> {
        let (commit_id, member) = find(counters, CLUSTER_COMMIT_POSITION, None)?;
        let (recording_counter, _) = find(counters, CLUSTER_LOG_RECORDING_ID, Some(member))?;
        let commit = counters.value(commit_id).ok()?;
        let recording = counters.value(recording_counter).ok()?;
        let recording_id = recording.load_acquire();
        let named = recording_id >= 0
            && is_members(
                counters,
                recording_counter,
                CLUSTER_LOG_RECORDING_ID,
                member,
            )
            && is_members(counters, commit_id, CLUSTER_COMMIT_POSITION, member);
        named.then(|| Self {
            counters: Arc::clone(counters),
            member,
            commit,
            recording,
            recording_id,
            commit_position: 0,
            lost: false,
        })
    }

    /// Whether the member still names the recording it named when this bound was
    /// found: its counter loaded again, from a record that is still the member's. A
    /// service that finds no file asks this before it replays the live recording
    /// (`spec/cluster.md`, "The service"; ADR 0103): a member of this version stores
    /// −1 here before it removes its file at its close, so the id it named, read
    /// again, says the member writes no file, and anything else says it has closed or
    /// left its log since.
    fn names_its_recording(&self) -> bool {
        self.recording.load_acquire() == self.recording_id
            && is_members(
                &self.counters,
                self.recording.id(),
                CLUSTER_LOG_RECORDING_ID,
                self.member,
            )
    }

    /// The recording a replay at `position` is started of, or `None` for no log: the
    /// member's file is of another live recording than its counter named, or there is
    /// no file and the counter no longer holds the id this bound read. With no file
    /// and the same id, the member is of a version that writes none, and the answer
    /// is its live recording.
    fn recording_to_replay(
        &self,
        shared: &Shared,
        dir: &Path,
        position: i64,
    ) -> Result<Option<Found>, ClientError> {
        Ok(
            match recording_at(shared, dir, self.member, self.recording_id, position)? {
                FromFile::Recording(found) => Some(found),
                FromFile::Another => None,
                FromFile::Absent => self.names_its_recording().then_some(Found {
                    recording_id: self.recording_id,
                    part: Part::LiveWithNoFile,
                }),
            },
        )
    }

    /// The member's commit position as the bound of the next read: loaded, and taken
    /// only if the counter's record is the member's after the load and the member still
    /// names this recording. The recording's id is loaded after the commit position: a
    /// member stores another id before it stores a commit position this recording does
    /// not hold, so an id that is still this recording's says the commit position
    /// loaded before it is one of this recording's, and of the log the recordings
    /// below it hold, none of which the member has cut meanwhile. From the first load that fails the
    /// counters are read no more: a record that has gone to another counter may come
    /// back as a later member's, and that member's commit position is of another log.
    fn load(&mut self) -> i64 {
        if !self.lost {
            let commit = self.commit.load_acquire();
            let named = is_members(
                &self.counters,
                self.commit.id(),
                CLUSTER_COMMIT_POSITION,
                self.member,
            ) && self.recording.load_acquire() == self.recording_id
                && is_members(
                    &self.counters,
                    self.recording.id(),
                    CLUSTER_LOG_RECORDING_ID,
                    self.member,
                );
            if named {
                self.commit_position = self.commit_position.max(commit);
            } else {
                self.lost = true;
            }
        }
        self.commit_position
    }
}

/// The committed log of the cluster member on this client's driver: every entry of the
/// cluster's log that a quorum of members holds, in order, each once, from the position
/// the log was opened at ([`Cavalry::committed_log`]).
///
/// The log is read from the member's own recordings of it, one for each handle,
/// through a replay that follows the recording, so it is the same on the leader and on
/// a follower, it holds only what this member has made durable, and a service may open
/// it at any time, from position 0 or from the position it had reached
/// ([`position`](Self::position)). [`poll`](Self::poll) reads no further than the
/// member's commit position.
///
/// A member's log is one recording until the member leaves the log and joins it
/// again, a later term begins, or the member catches up through a replay; then it is
/// several, in a row (ADR 0103). A handle replays the one that holds the position it
/// was opened at ([`recording_id`](Self::recording_id)) and is ended at that
/// recording's stop, with none of the three reports below set; the service opens the
/// log again from [`position`](Self::position), as after any end, and the new handle
/// replays the next recording, or the member's live one.
///
/// The commit position is taken only from the member's own counter, and only while the
/// member still names the live recording it named when this handle was opened: after
/// each load the handle checks that the counter's record is still the member's and
/// that the member's `cluster.log_recording_id` is still that recording's id, and from
/// the first check that fails it reads the counter no more and keeps the highest position it took. A
/// record the driver has given to another counter, or to a later member, is never a
/// bound. From then on the handle delivers what is left below its bound, as the replay
/// plays it, and nothing after it. Once it has delivered all of that, or all the replay
/// played up to the recording's stop when that is lower, the handle
/// [is ended](Self::is_ended), and the service opens the log again from
/// [`position`](Self::position).
///
/// Three ends are short of that, and each has its own report, read once the handle is
/// ended. An ended handle has delivered every entry it was owed only when all three
/// are `None`.
///
/// The driver's replay of the recording can fail: a segment file it cannot read, or a
/// frame that fails a check. The replay ends there, with the member still running and
/// its commit position above it, and the handle is ended once it has read what the
/// replay played, or once the driver has withdrawn the image, as the next paragraph
/// says, whichever comes first. [`failed_at`](Self::failed_at) is the position the
/// replay failed at, and the entries from it on were not delivered.
///
/// The driver keeps the replay's image for the publication linger, 5 s, after the
/// replay ends, however it ended, and then withdraws it, read or not
/// (`spec/client-protocol.md`, "Events"). A service that has not read the entries
/// below its bound by then is ended short of them, and
/// [`withdrawn_at`](Self::withdrawn_at) says where the entries it was not given
/// begin. A replay that failed is withdrawn so too: both reports are then positions,
/// `withdrawn_at` the lower, and the entries from that one on were not delivered.
///
/// In every case what the handle delivered ends at [`position`](Self::position), with
/// no entry left out before it, and that is where the service opens the log again.
pub struct CommittedLog {
    subscription: Subscription,
    replay: Replay,
    /// The recording the replay plays: the member's live one, or one below it.
    recording_id: i64,
    /// The replay publication's session: the one image this handle reads.
    session_id: i32,
    /// The image's positions, once the image has joined the subscription.
    positions: Option<Positions>,
    bound: Bound,
    /// The position after the last entry delivered.
    position: i64,
    /// The image's position after the last poll that held it: where the next frame it
    /// reads begins, which is past [`position`](Self::position) by a padding frame
    /// when one follows the last entry. The open position until the image joins.
    read: i64,
    /// Whether the image is gone, the log's own fault, and the refusal it holds.
    ending: Ending,
    /// When the driver answered the replay's start: the hold of a refusal is measured
    /// from it.
    opened: Instant,
}

/// How a log ends: whether its image is gone, its own fault, and the refusal it holds
/// until its image joins or the log ends (ADR 0190). Every change a poll makes to
/// these three before the image joins is one of the methods below, and so is the
/// join itself, so that the rule is in one place. A log that has ended before its
/// image joined never joins it, [`join`](Self::join), and a log whose image is gone
/// reports no fault of its own after its end, [`own_fault`](Self::own_fault), so that
/// its later polls return 0. After the join no refusal is
/// held, and a poll's read sets `gone` when the image goes and keeps the first own
/// fault, as it did before ADR 0190.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Ending {
    /// The image is gone: the driver withdrew it, or it failed a check, or the log
    /// ended before it joined this subscription. Nothing more arrives through it.
    gone: bool,
    /// The fault of the replay's image, this log's own, from the poll that returned it
    /// on: the image failed a check, was gone, could not join, or may have been
    /// refused, and nothing more is delivered. Kept for the life of the handle
    /// ([`CommittedLog::faulted`]; ADR 0080).
    faulted: Option<Fault>,
    /// The images of the log's subscription the driver refused before the replay's
    /// image joined, merged as the subscription's poll merges them. The refusal names
    /// no session, so it may be of the replay's image, or of another session's on the
    /// stream. It is held, and not reported at once. Once the image joins, it was of
    /// another session's image, and it is dropped. When the replay ends with the image
    /// never joined, or the hold reaches [`REFUSAL_HOLD`] with the image not joined,
    /// it is the log's own fault, and the log ends on it. That keeps the pace at which
    /// a caller opens the log again at 5 s on a driver that has no room. A log that has
    /// ended holds none.
    refused: Option<Fault>,
}

impl Ending {
    /// The log's own fault, which the poll reports: it is kept, the image is gone, and
    /// the log, ended, holds no refusal.
    ///
    /// A log whose image is gone has ended, and takes no fault of its own after that
    /// end: `None`, and nothing changes, so that the poll returns 0 and `faulted` stays
    /// the fault a poll returned, or `None`. The hold's limit is the one end before the
    /// join after which an image of the log's session can still be announced, as
    /// [`join`](Self::join) says. That image can then fail to join: the subscription
    /// is full, its log cannot be read, or it has gone before the client's conductor
    /// read its announcement. Reported, it would be a second fault from a log that
    /// reports one at most, after the poll that ended it (ADR 0190).
    fn own_fault(&mut self, fault: Fault) -> Option<Fault> {
        if self.gone {
            return None;
        }
        self.faulted.get_or_insert(fault);
        self.gone = true;
        self.refused = None;
        Some(fault)
    }

    /// A refusal the subscription's poll returned while the image had not joined:
    /// held, merged with any held before, unless the log has ended.
    fn hold(&mut self, error_code: i32, count: u32) {
        if !self.gone {
            self.refused = Some(merge_refusals(self.refused, error_code, count));
        }
    }

    /// The join of the replay's image, which `find` looks for: its positions, or
    /// `None` while it has not joined. Once it joins, every refusal held was of
    /// another session's image, and is dropped.
    ///
    /// A log that has ended never joins, and `find` is not called. The replay's end
    /// and the log's own fault leave no image to join. The hold's limit does not: it
    /// ends a log whose replay plays on, and the replay's image can still arrive after
    /// it, when the client's conductor thread or the driver was held for the 5 s, by
    /// CPU throttling for one. A log that joined the image then would deliver entries
    /// after the poll that returned its fault, the entries that the log opened again
    /// at [`CommittedLog::position`] delivers too (invariant 1).
    fn join(&mut self, find: impl FnOnce() -> Option<Positions>) -> Option<Positions> {
        if self.gone {
            return None;
        }
        let positions = find()?;
        self.refused = None;
        Some(positions)
    }

    /// A poll that applied every event of the driver's found the image not joined.
    /// The log ends when `replay_ended`, the replay having ended before the poll, or
    /// when it holds a refusal and `held_past` says the hold has reached
    /// [`REFUSAL_HOLD`]; `held_past` is called only then. It ends on the refusal, if it
    /// holds one, which is returned for the poll to report, once.
    fn unjoined(&mut self, replay_ended: bool, held_past: impl FnOnce() -> bool) -> Option<Fault> {
        if !replay_ended && !(self.refused.is_some() && held_past()) {
            return None;
        }
        self.gone = true;
        // No own fault is kept here: `own_fault` drops the refusal, and after the join
        // `join` has, so a log reports one fault at most.
        let fault = self.refused.take()?;
        self.faulted = Some(fault);
        Some(fault)
    }
}

impl CommittedLog {
    /// Opens the committed log of the member on `client`'s driver at `position`, or
    /// `None` while the driver hosts no member that has a recording of its log, or
    /// while the member's file of its log's recordings is of another live recording
    /// than the member's counter names, or there is no file and the counter no longer
    /// holds the id read before the file was looked for: a member between two
    /// recordings, or one that closed meanwhile.
    ///
    /// `None` too while the member's live recording has not reached `position`
    /// (`spec/cluster.md`, "The service"; ADR 0135). The member's log holds the
    /// position in a recording of a catch-up's replay, which the member's file lists
    /// with the stop it had when the file was written and which went on past it. The
    /// position is then the live recording's by the file, at or above where that
    /// recording begins and above what it has synced, and the live log reaches it
    /// later. While the driver's counter of the live recording says so, nothing is
    /// asked of the driver. When the recording has stopped, though the member names
    /// it still, the driver holds no such counter: the replay is asked for, and the
    /// driver's refusal with code 23 is that same answer when the file says where
    /// the live recording begins. A position below where the live recording begins,
    /// one the member's log no longer holds, stays the driver's code 23 and the
    /// caller's error, and so do one that is not a multiple of 32, one in a
    /// recording the file lists, and one past the stop of the live recording of a
    /// member that writes no file ([`Part::may_be_ahead`], [`Part::stopped_below`]).
    pub(crate) fn open(
        client: &mut Cavalry,
        stream_id: i32,
        position: i64,
    ) -> Result<Option<Self>, ClientError> {
        let Some(bound) = Bound::find(&client.shared_counters()) else {
            return Ok(None);
        };
        // The file is read after the counter: a file of the recording the counter
        // named is the member's log as it was while it named it, and with no file the
        // counter is loaded again (`spec/cluster.md`, "The service").
        let Some(found) = bound.recording_to_replay(client.shared(), client.dir(), position)?
        else {
            return Ok(None);
        };
        let Found { recording_id, part } = found;
        // The live recording has not synced to the position: no log there yet, and no
        // command, so that a caller that asks in every duty cycle costs the driver
        // nothing while it waits.
        if part.may_be_ahead(position)
            && synced_position(&bound.counters, recording_id)
                .is_some_and(|synced| position > synced)
        {
            return Ok(None);
        }
        // The subscription first: a replay with no subscriber does not move.
        let subscription = client.add_subscription(CHANNEL, stream_id)?;
        let replay =
            match client.start_replay(recording_id, position, FOLLOW_LENGTH, stream_id, CHANNEL) {
                Ok(replay) => replay,
                // The driver's code 23 for a position that is a multiple of 32 at or above
                // where the live recording begins: the recording does not hold the
                // position, having stopped below it while the member names it still. No
                // log there now; the member names another recording next, and its file
                // then lists one that holds the position. Every other refusal, and code 23
                // for any other position or recording, is the caller's.
                Err(ClientError::Refused {
                    code: Some(ErrorCode::PositionOutOfRange),
                    ..
                }) if part.stopped_below(position) => {
                    subscription.close()?;
                    return Ok(None);
                }
                Err(error) => return Err(error),
            };
        let opened = Instant::now();
        Ok(Some(Self {
            subscription,
            session_id: replay.session_id(),
            replay,
            recording_id,
            positions: None,
            bound,
            position,
            read: position,
            ending: Ending::default(),
            opened,
        }))
    }

    /// Whether `fault` is this log's own: its image failed a check or could not join.
    /// Another session's is a fault of another service's replay, not of this log.
    ///
    /// An image the driver refused names no session, so it is never one of these at
    /// once: [`Ending::refused`] holds it until the replay's image joins or the log
    /// ends without it (ADR 0190).
    ///
    /// Nor is an image that went before it was read to its end, this log's own included
    /// (ADR 0220). A log is read to the member's commit position, so its image can go in
    /// the ordinary way with entries past that left unread. The polls see that the image
    /// has gone, and [`withdrawn_at`](Self::withdrawn_at) says whether entries below the
    /// log's end were not delivered, and from where.
    fn is_own(&self, fault: &Fault) -> bool {
        match fault {
            Fault::Image {
                reason: Fault::UNREAD | Fault::END_NOT_SEEN,
                ..
            } => false,
            Fault::Image { session_id, .. } | Fault::ImagesFull { session_id } => {
                *session_id == self.session_id
            }
            Fault::ImageRefused { .. } | Fault::Closed => false,
        }
    }

    /// Reads up to `fragment_limit` entries that begin below the member's commit
    /// position, each handed to `handler` as its bytes, in `spec/cluster.md`'s
    /// encoding, its frame's header, and its position in the log. Returns how many
    /// were delivered, or the [`Fault`] that stopped the poll.
    ///
    /// An entry the leader appended as one frame arrives whole, and this version's
    /// leader appends no other. A longer entry would arrive as its fragments, in order,
    /// the header's flags saying which, as from [`Subscription::poll`]. The header's
    /// session id and stream id are the replay's and not the leader's.
    ///
    /// Per poll: two acquire loads and two reads of a counter's record for the bound,
    /// the bounded read, and a scan of at most the subscription's images for the
    /// image's position after it. Nothing here allocates or locks. Before the image
    /// has joined, while the log holds a refusal (ADR 0190), a poll that has applied
    /// the driver's events reads the monotonic clock once, the only call that may
    /// enter the kernel; no entry can be delivered then.
    pub fn poll<F>(&mut self, mut handler: F, fragment_limit: usize) -> Result<usize, Fault>
    where
        F: FnMut(&[u8], &DataFrameHeader, i64),
    {
        let Some(positions) = self.before_read()? else {
            return Ok(0);
        };
        let bound = self.bound.load();
        let mut next = self.position;
        let polled = self.subscription.bounded_poll(
            self.session_id,
            |body, header| {
                let position = positions.position(header.term_id(), header.term_offset() as u32);
                handler(body, header, position);
                // The frame's length is the header's 32 bytes and the body, and the next
                // frame begins at the next multiple of 32 (`spec/frame.md`).
                let aligned = (i64::from(header.frame_length()) + 31) & !31;
                next = position.saturating_add(aligned);
            },
            bound,
            fragment_limit,
        );
        self.position = next;
        self.after_read(polled)
    }

    /// [`poll`](Self::poll) with a handler that says for each entry whether the read
    /// takes it (ADR 0114, ADR 0118): [`Action::Continue`] takes the entry and goes on,
    /// [`Action::Break`] takes it and ends the read, and [`Action::Abort`] leaves it,
    /// so that the next call hands the same entry over again and
    /// [`position`](Self::position) stays before it. For a service that cannot take
    /// an entry yet: the reply it owes a session is back-pressured. The bound, the
    /// checks and the cost are `poll`'s; `poll`'s own read is not this one.
    pub fn controlled_poll<F>(
        &mut self,
        mut handler: F,
        fragment_limit: usize,
    ) -> Result<usize, Fault>
    where
        F: FnMut(&[u8], &DataFrameHeader, i64) -> Action,
    {
        let Some(positions) = self.before_read()? else {
            return Ok(0);
        };
        let bound = self.bound.load();
        let mut next = self.position;
        let polled = self.subscription.bounded_controlled_poll(
            self.session_id,
            |body, header| {
                let position = positions.position(header.term_id(), header.term_offset() as u32);
                let action = handler(body, header, position);
                if action != Action::Abort {
                    let aligned = (i64::from(header.frame_length()) + 31) & !31;
                    next = position.saturating_add(aligned);
                }
                action
            },
            bound,
            fragment_limit,
        );
        self.position = next;
        self.after_read(polled)
    }

    /// What a poll does before it reads: the other sessions on the stream are read
    /// past, and this log's image is found once it has joined. Returns the image's
    /// positions, or `None` when there is nothing to read yet, or ever.
    fn before_read(&mut self) -> Result<Option<Positions>, Fault> {
        // Before the image has joined: whether the replay had ended before this poll
        // applies the driver's events. The driver announces a replay's image before the
        // replay can end, and the client's conductor hands the two over in that order,
        // so an image that is still not held once every event is applied came and went
        // before this handle saw it, or never came. One acquire load, and none once the
        // image has joined.
        let ended_before_join = self.positions.is_none() && self.replay.ended().is_some();
        // Another session on the stream is read past and dropped. One that fails a
        // check is removed by that read; it is not this log, so it is no fault here.
        // A fault of this log's own session is: its image could not join, and nothing
        // of the log will be delivered through this handle.
        let applied = match self
            .subscription
            .discard_others(self.session_id, DISCARD_LIMIT)
        {
            Ok(_) => true,
            Err(Fault::Closed) => return Err(Fault::Closed),
            // A log that has ended reports none: it has no image to read, and its poll
            // returns 0 (`Ending::own_fault`).
            Err(fault) if self.is_own(&fault) => {
                return self.ending.own_fault(fault).map_or(Ok(None), Err);
            }
            // A refusal before the image has joined is held, for this log's or another
            // session's image; one after the join is another session's (ADR 0190). The
            // subscription's poll reports it before it applies the events, so these
            // may not have been applied yet.
            Err(Fault::ImageRefused { error_code, count }) => {
                if self.positions.is_none() {
                    self.ending.hold(error_code, count);
                }
                false
            }
            // The events after another session's fault may not have been applied yet.
            Err(_) => false,
        };
        let positions = match self.positions {
            Some(positions) => positions,
            None => {
                // The image is looked for only while the log has not ended: an ended
                // log never joins it, however late it arrives (`Ending::join`).
                let (subscription, session_id) = (&self.subscription, self.session_id);
                let joined = self.ending.join(|| {
                    subscription
                        .images()
                        .iter()
                        .find(|image| image.session_id() == session_id)
                        .map(Image::positions)
                });
                let Some(positions) = joined else {
                    // The replay ended with its image never joined, or a refusal has
                    // been held for the replay connect timeout with the image not
                    // joined: the refused image may have been the replay's, and the
                    // refusal is this log's fault (ADR 0190). The clock is read only
                    // while a refusal is held, when no entry can be delivered.
                    if applied {
                        let opened = self.opened;
                        if let Some(fault) = self
                            .ending
                            .unjoined(ended_before_join, || opened.elapsed() >= REFUSAL_HOLD)
                        {
                            return Err(fault);
                        }
                    }
                    return Ok(None);
                };
                self.positions = Some(positions);
                positions
            }
        };
        Ok(Some(positions))
    }

    /// What a poll does after its read: where the image stands, whether it has gone,
    /// and which fault is this log's own.
    fn after_read(&mut self, polled: Result<usize, Fault>) -> Result<usize, Fault> {
        // The image's position after the read, which `is_ended` and `withdrawn_at`
        // compare. An image that joined and is no longer held has gone: the driver
        // withdrew it, at its end or at the linger's, or a frame of it failed a check.
        match self
            .subscription
            .images()
            .iter()
            .find(|image| image.session_id() == self.session_id)
        {
            Some(image) => self.read = image.position(),
            None => self.ending.gone = true,
        }
        match polled {
            Err(fault) if self.is_own(&fault) => {
                self.ending.faulted.get_or_insert(fault);
                Err(fault)
            }
            // Another session's image, announced since `discard_others` and refused as
            // it joined, before this log's image was read, or one the driver refused
            // once this log's had joined: not this log's fault, and the next poll goes
            // on.
            Err(Fault::Image { .. } | Fault::ImagesFull { .. } | Fault::ImageRefused { .. }) => {
                Ok(0)
            }
            other => other,
        }
    }

    /// The four bytes a counter of this log's member begins its key with: the member
    /// id, little-endian.
    pub(crate) fn member_key(&self) -> MemberKey {
        self.bound.member
    }

    /// The position after the last entry delivered, or the position the log was opened
    /// at before the first: where a service that has applied every entry it was given
    /// opens the log again.
    pub fn position(&self) -> i64 {
        self.position
    }

    /// The bound of the last read: the highest commit position taken from the member's
    /// counter, 0 before the first poll. It never falls.
    pub fn commit_position(&self) -> i64 {
        self.bound.commit_position
    }

    /// Whether this handle has come to its end: no poll will deliver another entry.
    /// That is so once the polls have read the replay's image to
    /// [`commit_position`](Self::commit_position) after the member stopped naming the
    /// live recording it named when the handle was opened, or its counters went; once
    /// the replay has ended, because its recording stopped, or had stopped before the
    /// handle was opened, a recording below the member's live one, or because the
    /// driver could not play the recording on, and the image has been read to where
    /// the replay ended; once the
    /// replay's image failed a check; or once the driver has withdrawn the image.
    ///
    /// What an ended handle has delivered is said by three reports, read after this
    /// returns true. With [`failed_at`](Self::failed_at),
    /// [`withdrawn_at`](Self::withdrawn_at) and [`faulted`](Self::faulted) all `None`,
    /// it has delivered every entry below the bound it took, or below the
    /// recording's stop when that is lower: open the log again from
    /// [`position`](Self::position), at once after a recording below the member's
    /// live one, and when the member names a recording again after its live one. With
    /// `failed_at` a position, the driver's replay failed there, and the entries from
    /// it on were not delivered, though the member is still running and may have
    /// committed them. With `withdrawn_at` a position, the entries from it on were
    /// played and not delivered. Both can be positions: the driver withdraws a replay
    /// that failed as it does any other, and `withdrawn_at` is then the lower, so the
    /// entries from it on, those below `failed_at` among them, were not delivered.
    /// With `faulted` a fault, this client's read of the replay's image stopped there;
    /// `withdrawn_at` is then `None`, and `failed_at` is a position only when the
    /// driver's replay failed as well, which is then the cause to look at first. In
    /// every case what the handle delivered ends at [`position`](Self::position).
    ///
    /// Until then a poll that returns 0 says only that nothing below the bound has
    /// arrived yet. A replay plays no further than what the member's recorder has
    /// synced, which a member asks for as each entry is written, and a follower's
    /// commit position comes from its leader, so the bound may be ahead of the replay
    /// by the entries that recorder has yet to sync; and when the member leaves the
    /// log or closes, the replay plays on to the recording's stop.
    ///
    /// The image's position is the one compared, not [`position`](Self::position): a
    /// padding frame at a term's end moves it and is handed to no handler. The image's
    /// position is the one the last poll left, so a call reads no shared memory but
    /// the replay's end, one acquire load.
    ///
    /// A log whose image has not joined is ended by a poll, and not by the replay's
    /// end alone. That poll finds the replay ended once it has applied every event of
    /// the driver's, so it has taken first any refusal of an image of the log's
    /// subscription, which may have been the replay's, and it reports that refusal as
    /// the log's fault (ADR 0190). Until such a poll this returns `false`. A log that
    /// holds a refusal is ended so 5 s after the open too, by the first such poll,
    /// when its replay has not ended: another reader's subscription on the stream can
    /// hold an image of the replay, which then has a subscriber and plays on. The
    /// replay's image may still be announced to the log's subscription after that end;
    /// this handle never reads it, reports no fault of it, and later polls return 0.
    pub fn is_ended(&self) -> bool {
        self.ending.faulted.is_some()
            || self.ending.gone
            || (self.bound.lost && self.read >= self.bound.commit_position)
            || (self.positions.is_some()
                && self.replay.ended().is_some_and(|(end, _)| self.read >= end))
    }

    /// Where the entries this handle was not given begin, when the driver withdrew the
    /// replay's image before the polls had read it to its end, or to the bound once the
    /// member stopped naming the live recording it named when the handle was opened,
    /// whichever is lower; `None` otherwise. The driver keeps a replay's image for the
    /// publication linger, 5 s, after the replay ends, and then withdraws it whether or
    /// not its subscriber has read it (`spec/client-protocol.md`, "Events"): a service
    /// that did not poll for that long after its member closed or left the log, or
    /// whose handler took that long, ends so. [`is_ended`](Self::is_ended) is true by
    /// then, and the position is [`position`](Self::position), or past it by a padding
    /// frame, which holds no entry.
    ///
    /// The entries from there on were played and not delivered, and nothing else
    /// delivers them. Open the log again from [`position`](Self::position): the new
    /// handle replays the recording that holds them, this one again or, for a member
    /// that has cut its log since, the one that holds that position now. A handle on
    /// a recording below the member's live one ends so when the member's commit
    /// position stays below that recording's stop for the linger: the entries past
    /// the commit position are not committed yet, and the next handle waits for them
    /// in the same way.
    pub fn withdrawn_at(&self) -> Option<i64> {
        if !self.ending.gone || self.ending.faulted.is_some() {
            return None;
        }
        // The replay's end is known by the time its image goes: the driver sends
        // `replay stopped` first. An end not known is taken as no end at all, so that
        // a short end is never taken for a whole one.
        let mut end = self.replay.ended().map_or(i64::MAX, |(end, _)| end);
        if self.bound.lost {
            end = end.min(self.bound.commit_position);
        }
        (self.read < end).then_some(self.read)
    }

    /// Where the driver's replay of the member's recording failed, when it did: a
    /// segment file could not be read or a frame failed a check, after the frame that
    /// ends at this position (`spec/client-protocol.md`, "Events", `replay stopped`,
    /// reason 3). `None` for a log that is live, that ended because its member closed
    /// or left the recording, or that ended whole at the stop of a recording below the
    /// member's live one. A log opened at a position where no entry begins ends so at
    /// once, at that position, with nothing delivered, since the bytes there are no
    /// frame; a log that read entries before it failed is a recording whose files are
    /// damaged, which `cavalry doctor` names. Either way no entry from the position on
    /// is delivered. The entries below it may still be on their way
    /// when this first says so: read it once [`is_ended`](Self::is_ended) does. They
    /// have all been delivered by then unless the driver withdrew the replay's image
    /// first, which it does 5 s after a replay ends, one that failed included:
    /// [`withdrawn_at`](Self::withdrawn_at) is then a position below this one, and the
    /// entries from there on were not delivered either. What the handle delivered
    /// ends at [`position`](Self::position), with no entry left out before it.
    pub fn failed_at(&self) -> Option<i64> {
        match self.replay.ended() {
            Some((position, Some(ReplayStopReason::Failed))) => Some(position),
            _ => None,
        }
    }

    /// The fault of this log's own image, when it faulted: [`Fault::Image`] when a frame
    /// of the replay's image failed a check, with the reader's position, or when the
    /// image was [`Fault::GONE`] before this client's conductor read its announcement,
    /// with no position; [`Fault::ImagesFull`] when the image could not join;
    /// [`Fault::ImageRefused`] when the driver refused an image of the log's
    /// subscription, which may have been the replay's, and the replay's image had
    /// still not joined when the replay ended or 5 s after the open, whichever came
    /// first. The driver ends a replay with no subscriber after 5 s, so such a log ends
    /// about 5 s after it was opened, and not at the refusal (ADR 0190). `None` for a
    /// log whose image has not faulted.
    ///
    /// It is the fault one [`poll`](Self::poll) returned, the first of this log's own
    /// if there were ever a second, kept from that poll on for the life of the handle:
    /// later polls return 0, and nothing else reports it. So
    /// a service that did not keep that poll's answer reads it here, once
    /// [`is_ended`](Self::is_ended) is true, and tells this end from a whole one
    /// (ADR 0080). No entry from the fault on was delivered through this handle,
    /// though the member may have committed more: what the handle delivered ends at
    /// [`position`](Self::position), and the service opens the log again there.
    ///
    /// A fault of another session's image on the stream, another service's replay, is
    /// not this log's: no poll of this handle returns it, and it is never kept. Nor
    /// is [`Fault::Closed`], which is the client's state and which
    /// [`Cavalry::closed`] reads.
    pub fn faulted(&self) -> Option<Fault> {
        self.ending.faulted
    }

    /// The id of the member whose log this is.
    pub fn member_id(&self) -> i32 {
        i32::from_le_bytes(self.bound.member)
    }

    /// The id of the member's recording that this handle replays: the member's live
    /// recording, or one below it that held the position the log was opened at.
    pub fn recording_id(&self) -> i64 {
        self.recording_id
    }

    /// Stops the replay, if it has not ended, and closes the subscription. Dropping
    /// the handle closes the subscription alone, and the driver then ends the replay
    /// after the replay connect timeout, 5 s, for want of a subscriber.
    pub fn close(self, client: &mut Cavalry) -> Result<(), ClientError> {
        // A replay that ended between the look and the command is one the driver no
        // longer knows, and its refusal is the state asked for.
        let stopped = match self.replay.ended() {
            Some(_) => Ok(()),
            None => match self.replay.stop(client) {
                Err(ClientError::Refused { .. }) => Ok(()),
                other => other,
            },
        };
        self.subscription.close()?;
        stopped
    }
}

impl std::fmt::Debug for CommittedLog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommittedLog")
            .field("member_id", &self.member_id())
            .field("recording_id", &self.recording_id)
            .field("position", &self.position)
            .field("commit_position", &self.bound.commit_position)
            .field("is_ended", &self.is_ended())
            .field("failed_at", &self.failed_at())
            .field("withdrawn_at", &self.withdrawn_at())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use cavalry_shm::counters::CountersFile;
    use cavalry_shm::counters::generated::RECORDING_POSITION;

    use super::*;

    /// A counters file of its own, in a directory this test alone uses.
    fn counters_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cavalry-committed-log-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create the directory");
        dir
    }

    /// The bound is the member's commit position and nothing else's. The member's and
    /// the driver's sides are played on a counters file directly, with a reclaim
    /// deadline of 0 so that a freed record is reused with no wait.
    #[test]
    fn a_bound_is_the_members_commit_position_while_it_names_the_recording() {
        let dir = counters_dir("bound");
        let mut file = CountersFile::create(&dir, 1024).expect("create the counters file");
        let counters = Arc::new(CountersReader::open(&dir).expect("open the counters file"));
        let member = 3i32.to_le_bytes();

        // No member, and then a member in the order a consensus module adds its
        // counters: the recording's id first, −1 stored, and the commit position after.
        assert!(Bound::find(&counters).is_none(), "no member");
        let recording = file
            .allocate(
                CLUSTER_LOG_RECORDING_ID,
                &member,
                "cluster.log_recording_id 3",
            )
            .expect("allocate");
        assert_eq!(recording.get(), 0, "an allocated counter holds 0");
        assert!(
            Bound::find(&counters).is_none(),
            "a recording id with no commit position is not read: it may be the allocation's 0"
        );
        recording.store_release(-1);
        let commit = file
            .allocate(
                CLUSTER_COMMIT_POSITION,
                &member,
                "cluster.commit_position 3",
            )
            .expect("allocate");
        assert!(
            Bound::find(&counters).is_none(),
            "the member has no recording"
        );

        // The member has its recording, 0, the first of a new log directory.
        recording.store_release(0);
        commit.store_release(960);
        let mut bound = Bound::find(&counters).expect("a member that names a recording");
        assert_eq!((bound.recording_id, bound.member), (0, member));
        assert_eq!(
            bound.commit_position, 0,
            "nothing taken before the first load"
        );
        assert_eq!(bound.load(), 960);
        commit.store_release(1920);
        assert_eq!(bound.load(), 1920);
        commit.store_release(1000);
        assert_eq!(bound.load(), 1920, "the bound never falls");
        assert!(!bound.lost);

        // The member leaves the recording: another id first, and only then a commit
        // position the recording does not hold. The bound stays, for good: the same id
        // stored again later does not bring the counter back.
        let mut left = Bound::find(&counters).expect("a second reader");
        assert_eq!(left.load(), 1000);
        recording.store_release(-1);
        commit.store_release(1 << 40);
        assert_eq!(left.load(), 1000, "a commit position of another recording");
        assert!(left.lost);
        recording.store_release(0);
        assert_eq!(left.load(), 1000, "lost is for good");
        assert!(
            Bound::find(&counters).is_some(),
            "a new reader takes the member at its word again"
        );
        commit.store_release(1920);

        // The member's consensus module closes and the driver frees its counters. The
        // slots still hold the last values, but a freed record proves nothing.
        file.free(recording.id(), 0).expect("free");
        let mut freed = Bound::find(&counters);
        assert!(freed.is_none(), "a member with no recording counter");
        file.free(commit.id(), 0).expect("free");
        assert_eq!(bound.load(), 1920);
        assert!(bound.lost);
        freed.take();
        assert!(Bound::find(&counters).is_none(), "no member");

        // The records go to a later member with the same id, on a log of its own whose
        // first recording is 0 too. Its recording id counter is allocated first, in the
        // first free record, and holds the allocation's 0, which is this reader's
        // recording id, until the member stores −1.
        let later_recording = file
            .allocate(
                CLUSTER_LOG_RECORDING_ID,
                &member,
                "cluster.log_recording_id 3",
            )
            .expect("allocate");
        assert_eq!(later_recording.id(), recording.id());
        assert_eq!(later_recording.get(), 0);
        assert!(Bound::find(&counters).is_none());
        later_recording.store_release(-1);
        let later_commit = file
            .allocate(
                CLUSTER_COMMIT_POSITION,
                &member,
                "cluster.commit_position 3",
            )
            .expect("allocate");
        assert_eq!(later_commit.id(), commit.id());
        later_commit.store_release(1 << 41);
        later_recording.store_release(0);
        assert_eq!(
            bound.load(),
            1920,
            "the later member's commit position, in the records this reader holds"
        );
        let mut later = Bound::find(&counters).expect("the later member's reader");
        assert_eq!(later.load(), 1 << 41);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A reader that did not load between the free and the reuse: the records it holds
    /// are a later member's when it looks again, and the later member's recording id
    /// says so, because that member stored −1 before its commit position existed.
    #[test]
    fn a_reader_that_missed_the_free_is_stopped_by_the_recording_id() {
        let dir = counters_dir("missed");
        let mut file = CountersFile::create(&dir, 1024).expect("create the counters file");
        let counters = Arc::new(CountersReader::open(&dir).expect("open the counters file"));
        let member = 0i32.to_le_bytes();
        let recording = file
            .allocate(
                CLUSTER_LOG_RECORDING_ID,
                &member,
                "cluster.log_recording_id 0",
            )
            .expect("allocate");
        recording.store_release(-1);
        let commit = file
            .allocate(
                CLUSTER_COMMIT_POSITION,
                &member,
                "cluster.commit_position 0",
            )
            .expect("allocate");
        recording.store_release(0);
        commit.store_release(96);
        let mut bound = Bound::find(&counters).expect("a member that names a recording");
        assert_eq!(bound.load(), 96);

        // Freed and reused while the reader was away. The later member is in canvass,
        // with no recording yet, and has stored a commit position.
        file.free(recording.id(), 0).expect("free");
        file.free(commit.id(), 0).expect("free");
        let later_recording = file
            .allocate(
                CLUSTER_LOG_RECORDING_ID,
                &member,
                "cluster.log_recording_id 0",
            )
            .expect("allocate");
        later_recording.store_release(-1);
        let later_commit = file
            .allocate(
                CLUSTER_COMMIT_POSITION,
                &member,
                "cluster.commit_position 0",
            )
            .expect("allocate");
        later_commit.store_release(9600);
        assert_eq!(
            (later_recording.id(), later_commit.id()),
            (recording.id(), commit.id())
        );
        assert_eq!(bound.load(), 96);
        assert!(bound.lost);

        // And a record that went to a counter of another type is no bound either.
        let dir_other = counters_dir("other-type");
        let mut file = CountersFile::create(&dir_other, 1024).expect("create the counters file");
        let counters = Arc::new(CountersReader::open(&dir_other).expect("open the counters file"));
        let recording = file
            .allocate(
                CLUSTER_LOG_RECORDING_ID,
                &member,
                "cluster.log_recording_id 0",
            )
            .expect("allocate");
        recording.store_release(-1);
        let commit = file
            .allocate(
                CLUSTER_COMMIT_POSITION,
                &member,
                "cluster.commit_position 0",
            )
            .expect("allocate");
        recording.store_release(0);
        commit.store_release(96);
        let mut bound = Bound::find(&counters).expect("a member that names a recording");
        assert_eq!(bound.load(), 96);
        file.free(recording.id(), 0).expect("free");
        file.free(commit.id(), 0).expect("free");
        let other = file
            .allocate(
                RECORDING_POSITION,
                &0i64.to_le_bytes(),
                "recording.position 0 1 10",
            )
            .expect("allocate");
        let other_too = file
            .allocate(
                RECORDING_POSITION,
                &1i64.to_le_bytes(),
                "recording.position 1 1 10",
            )
            .expect("allocate");
        other.store_release(0);
        other_too.store_release(1 << 40);
        assert_eq!(bound.load(), 96);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&dir_other);
    }

    /// The positions at which an open answers no log yet are the live recording's
    /// alone (`spec/cluster.md`, "The service"; ADR 0135). A position of a recording
    /// the file lists, one below where the live recording begins and one that is not
    /// a multiple of 32 are never among them: the driver's code 23 for each is how a
    /// caller learns that its member's log no longer holds its position. And with no
    /// file, the driver's code 23 is never taken for a recording that stopped below
    /// the position, since the open does not know where that recording begins.
    #[test]
    fn an_open_waits_only_at_a_position_the_live_recording_may_reach() {
        let live = Part::Live { start: 320 };
        for (part, position, ahead, stopped) in [
            // At and above where the live recording begins.
            (live, 320, true, true),
            (live, 768, true, true),
            // Below where it begins: forgotten by the member's log.
            (live, 288, false, false),
            (live, 0, false, false),
            // No frame begins there.
            (live, 784, false, false),
            (live, 769, false, false),
            // A recording the file lists holds the position, or held it.
            (Part::Listed, 768, false, false),
            (Part::Listed, 0, false, false),
            // A member that writes no file: the counter's word is taken, the
            // driver's refusal is not.
            (Part::LiveWithNoFile, 768, true, false),
            (Part::LiveWithNoFile, 0, true, false),
            (Part::LiveWithNoFile, 784, false, false),
        ] {
            assert_eq!(
                (part.may_be_ahead(position), part.stopped_below(position)),
                (ahead, stopped),
                "{part:?} at {position}"
            );
        }
    }

    /// With no file of the member's log's recordings the counter is loaded again
    /// (`spec/cluster.md`, "The service"; ADR 0103). A member that still names the
    /// recording writes no file, and its live recording is replayed. A member of this
    /// version stores −1 before it removes its file at its close, and one that names
    /// another recording or whose counters are gone has moved on: each is no log, where
    /// one load alone would ask for a replay of the recording the member left.
    #[test]
    fn with_no_file_the_live_recording_is_replayed_only_while_the_counter_still_names_it() {
        let dir = counters_dir("no-file");
        let mut file = CountersFile::create(&dir, 1024).expect("create the counters file");
        let counters = Arc::new(CountersReader::open(&dir).expect("open the counters file"));
        let member = 3i32.to_le_bytes();
        let recording = file
            .allocate(
                CLUSTER_LOG_RECORDING_ID,
                &member,
                "cluster.log_recording_id 3",
            )
            .expect("allocate");
        recording.store_release(-1);
        let commit = file
            .allocate(
                CLUSTER_COMMIT_POSITION,
                &member,
                "cluster.commit_position 3",
            )
            .expect("allocate");
        commit.store_release(960);
        let found = |counters: &Arc<CountersReader>| {
            Bound::find(counters).expect("a member that names a recording")
        };
        let replayed = |bound: &Bound| {
            bound
                .recording_to_replay(&crate::conductor::Shared::new(0, 0, 0, None), &dir, 96)
                .expect("no file is no error")
        };

        // A member of a version that writes no file names recording 5 all along.
        recording.store_release(5);
        let bound = found(&counters);
        assert_eq!(
            replayed(&bound),
            Some(Found {
                recording_id: 5,
                part: Part::LiveWithNoFile
            })
        );

        // A member of this version closes between the two loads: −1, then no file.
        let bound = found(&counters);
        recording.store_release(-1);
        assert_eq!(replayed(&bound), None, "the member named no recording");

        // A member names another recording between the two loads.
        recording.store_release(5);
        let bound = found(&counters);
        recording.store_release(6);
        assert_eq!(replayed(&bound), None, "the member named recording 6");

        // The driver has removed the member's counters.
        let bound = found(&counters);
        assert_eq!(bound.recording_id, 6);
        file.free(recording.id(), 0).expect("free");
        file.free(commit.id(), 0).expect("free");
        assert_eq!(replayed(&bound), None, "the member's counters were gone");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn refusals_held_before_the_join_add_up_and_keep_the_latest_code() {
        let first = merge_refusals(None, 10, 1);
        assert_eq!(
            first,
            Fault::ImageRefused {
                error_code: 10,
                count: 1
            }
        );
        assert_eq!(
            merge_refusals(Some(first), 12, 2),
            Fault::ImageRefused {
                error_code: 12,
                count: 3
            }
        );
        assert_eq!(
            merge_refusals(
                Some(Fault::ImageRefused {
                    error_code: 10,
                    count: u32::MAX
                }),
                10,
                1
            ),
            Fault::ImageRefused {
                error_code: 10,
                count: u32::MAX
            },
            "the count stops at its bound, as the subscription's does"
        );
    }

    /// The refusal a log whose image has not joined holds, ADR 0190: one held refusal
    /// for the tests below, and a closure for the hold's time that must not be read.
    const REFUSED: Fault = Fault::ImageRefused {
        error_code: 10,
        count: 1,
    };

    fn not_read() -> bool {
        panic!("the clock was read with no refusal held")
    }

    #[test]
    fn a_refusal_held_while_the_replay_plays_ends_the_log_at_the_replays_end_or_the_hold_limit() {
        // Held: no end while the replay plays and the hold is short.
        let mut ending = Ending::default();
        ending.hold(10, 1);
        assert_eq!(ending.unjoined(false, || false), None);
        assert_eq!((ending.gone, ending.faulted), (false, None));
        // At the hold's limit, the replay still playing: another reader's image keeps
        // it connected. The log ends on the refusal, once.
        assert_eq!(ending.unjoined(false, || true), Some(REFUSED));
        assert_eq!(
            (ending.gone, ending.faulted, ending.refused),
            (true, Some(REFUSED), None)
        );
        assert_eq!(ending.unjoined(true, || true), None, "reported once");
        // At the replay's end, the clock unread.
        let mut ending = Ending::default();
        ending.hold(10, 1);
        assert_eq!(ending.unjoined(true, not_read), Some(REFUSED));
        assert_eq!(ending.faulted, Some(REFUSED));
    }

    #[test]
    fn a_log_whose_replay_ended_with_no_refusal_ends_with_no_fault_and_holds_none_after() {
        let mut ending = Ending::default();
        // No refusal: the clock is not read, and the log goes on until the replay ends.
        assert_eq!(ending.unjoined(false, not_read), None);
        assert!(!ending.gone);
        assert_eq!(ending.unjoined(true, not_read), None);
        assert_eq!((ending.gone, ending.faulted), (true, None));
        // A refusal after the end, of another session's image, is not held.
        ending.hold(10, 1);
        assert_eq!(ending.refused, None);
        assert_eq!(ending.unjoined(true, || true), None);
        assert_eq!(ending.faulted, None);
    }

    #[test]
    fn the_logs_own_fault_drops_a_refusal_held_before_it_so_one_fault_is_reported() {
        let own = Fault::ImagesFull { session_id: 7 };
        let mut ending = Ending::default();
        ending.hold(10, 1);
        assert_eq!(ending.own_fault(own), Some(own));
        assert_eq!(
            (ending.gone, ending.faulted, ending.refused),
            (true, Some(own), None)
        );
        // The replay's end and the hold's limit after it report nothing, and the
        // fault kept is the first.
        assert_eq!(ending.unjoined(true, || true), None);
        assert_eq!(ending.unjoined(false, || true), None);
        assert_eq!(ending.faulted, Some(own));
        // A second own fault is not reported, and the first is kept.
        assert_eq!(
            ending.own_fault(Fault::Image {
                session_id: 7,
                position: -1,
                reason: Fault::GONE,
            }),
            None
        );
        assert_eq!(ending.faulted, Some(own));
    }

    /// The three faults of the log's own session that the subscription's poll can
    /// return as its image is announced: the subscription is full, the image's log
    /// cannot be read, or the image had gone before the conductor read its
    /// announcement.
    const LATE: [Fault; 3] = [
        Fault::ImagesFull { session_id: 7 },
        Fault::Image {
            session_id: 7,
            position: 0,
            reason: "bad",
        },
        Fault::Image {
            session_id: 7,
            position: -1,
            reason: Fault::GONE,
        },
    ];

    /// A log that has ended reports no fault of its own after that end, however its
    /// image fails to join later: one fault at most, and later polls return 0
    /// (ADR 0190).
    #[test]
    fn a_log_that_has_ended_reports_no_later_fault_of_its_own() {
        for late in LATE {
            // At the hold's limit, the replay playing on: its image is announced
            // later, and fails to join.
            let mut ending = Ending::default();
            ending.hold(10, 1);
            assert_eq!(ending.unjoined(false, || true), Some(REFUSED));
            assert_eq!(
                ending.own_fault(late),
                None,
                "a log ended at the hold's limit reported a second fault"
            );
            assert_eq!(
                (ending.gone, ending.faulted, ending.refused),
                (true, Some(REFUSED), None)
            );
            // At the replay's end, with no fault: the reports read at the end stay
            // as they were.
            let mut ending = Ending::default();
            assert_eq!(ending.unjoined(true, not_read), None);
            assert_eq!(ending.own_fault(late), None);
            assert_eq!(
                ending.faulted, None,
                "a log ended with no fault kept one after its end"
            );
        }
    }

    /// The positions of the replay's image, for the joins below.
    const IMAGE: Positions = Positions::new(0, 64 * 1024);

    #[test]
    fn a_join_drops_every_refusal_held_before_it() {
        let mut ending = Ending::default();
        ending.hold(10, 2);
        ending.hold(10, 1);
        let held = Some(Fault::ImageRefused {
            error_code: 10,
            count: 3,
        });
        assert_eq!(ending.refused, held);
        // Not joined yet: the refusals stay held.
        assert_eq!(ending.join(|| None), None);
        assert_eq!(ending.refused, held);
        assert_eq!(ending.join(|| Some(IMAGE)), Some(IMAGE));
        assert_eq!(ending, Ending::default());
    }

    /// A log that has ended before its image joined never joins it, however late the
    /// image arrives: no entry is delivered after the poll that ended it (ADR 0190).
    #[test]
    fn a_log_that_ended_before_its_image_joined_never_joins_it() {
        // At the hold's limit, the replay playing on: its image arrives later.
        let mut ending = Ending::default();
        ending.hold(10, 1);
        assert_eq!(ending.unjoined(false, || true), Some(REFUSED));
        assert_eq!(
            ending.join(|| Some(IMAGE)),
            None,
            "a log ended at the hold's limit joined its image"
        );
        assert_eq!(
            (ending.gone, ending.faulted, ending.refused),
            (true, Some(REFUSED), None)
        );
        // By its own fault, with a refusal held before it.
        let own = Fault::ImagesFull { session_id: 7 };
        let mut ending = Ending::default();
        ending.hold(10, 1);
        assert_eq!(ending.own_fault(own), Some(own));
        assert_eq!(
            ending.join(|| Some(IMAGE)),
            None,
            "a log ended by its own fault joined its image"
        );
        assert_eq!(ending.faulted, Some(own));
        // At the replay's end, with no refusal.
        let mut ending = Ending::default();
        assert_eq!(ending.unjoined(true, not_read), None);
        assert_eq!(
            ending.join(|| Some(IMAGE)),
            None,
            "a log ended at its replay's end joined its image"
        );
        assert_eq!((ending.gone, ending.faulted), (true, None));
    }
}
