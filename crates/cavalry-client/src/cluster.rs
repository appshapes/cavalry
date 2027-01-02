//! A client's session with a cluster (`spec/cluster.md`, "The session protocol" and
//! "Sessions"; ADR 0117; `docs/glossary.md`, cluster session).
//!
//! [`Cavalry::connect_cluster`] opens the session: a subscription on the client's
//! response channel, a publication to every member's `ingress` endpoint, and a session
//! connect sent to one member after another, a redirect followed, until the leader
//! answers ok. From then on [`ClusterSession::offer`] sends a message to the leader
//! and [`ClusterSession::poll`] reads what the cluster sends back, keeps the session
//! alive, and follows the leader when the cluster elects another. Each reply is
//! handed over with its [`ReplyHeader`], and none whose leadership term is below that
//! of a reply handed over before: a stale reply is passed over and counted (ADR
//! 0121).

use std::fmt;
use std::time::Duration;

use cavalry_proto::cluster::{
    EGRESS_STREAM_ID, EMPTY_MEMBER, Endpoint, EventCode, INGRESS_STREAM_ID, KEEPALIVE_INTERVAL_NS,
    LEADER_HEARTBEAT_TIMEOUT_NS, MAX_MEMBERS, MembersError, Message, PROTOCOL_VERSION,
    SESSION_CONNECT_TIMEOUT_NS, Stream, parse_members,
};
use cavalry_proto::frame::{DataFrameHeader, Flags};
use cavalry_shm::counters::generated::CLUSTER_REPLIES_STALE;
use cavalry_shm::log::Action;

use crate::client::Cavalry;
use crate::conductor::nano_time;
use crate::counter::Counter;
use crate::error::ClientError;
use crate::publication::{Offer, Publication};
use crate::subscription::{Fault, Subscription};

/// Where every message of this module is explained.
const DOC: &str = cavalry_proto::doc_url!("reference/cluster", "sessions");

/// Where a service's snapshot is explained.
const DOC_SNAPSHOTS: &str = cavalry_proto::doc_url!("reference/cluster", "snapshots");
/// The section that says what a service reads of the committed log.
const DOC_SERVICE: &str = cavalry_proto::doc_url!("reference/cluster", "the-service");

/// How long [`Cavalry::connect_cluster`] goes on trying the members before it gives
/// up: the leader heartbeat timeout, which is how long a cluster that has lost its
/// leader takes to notice, and the session connect timeout twice, for the connect
/// that was lost with that leader and the one the next leader answers.
const CONNECT_GIVE_UP_NS: u64 = LEADER_HEARTBEAT_TIMEOUT_NS + 2 * SESSION_CONNECT_TIMEOUT_NS;

/// How long a connect waits before it turns to the next member when the member it
/// asked knows no leader: an election is running.
const NO_LEADER_PAUSE: Duration = Duration::from_millis(100);

/// How many fragments of the response channel one step of a connect reads.
const CONNECT_POLL_LIMIT: usize = 16;

/// The longest detail of a session event that closes a session which the session
/// keeps for [`ClusterSession::closed`]: `TIMEOUT` is 7 bytes.
const CLOSED_DETAIL_LENGTH: usize = 32;

/// What [`ClusterSession::closed`] gives for a session the client closed itself: its
/// leader was lost, and no member sent the new leader event in the time the session
/// waits for one.
const NO_LEADER_DETAIL: &[u8] = b"NO LEADER";

/// Why a session with a cluster could not be opened or closed.
#[derive(Debug)]
pub enum ClusterError {
    /// The members string failed a check of `spec/cluster.md`, "What a reader
    /// rejects".
    Members(MembersError),
    /// The client's own call failed: the driver refused a channel, or the client is
    /// closed.
    Client(ClientError),
    /// The leader refused the connect, with its reason as the session event's detail:
    /// `invalid client version`, `invalid response channel` or `concurrent session
    /// limit`.
    Refused {
        /// The leader's reason.
        detail: String,
    },
    /// The cluster speaks another major version of the cluster protocol.
    Version {
        /// The cluster's protocol version, in semantic form.
        version: i32,
    },
    /// No member opened a session within the time [`Cavalry::connect_cluster`] tries.
    ConnectTimeout {
        /// How many session connects were sent.
        connects: u32,
    },
    /// The read of the response channel stopped on a fault.
    Egress(Fault),
    /// A service's read of its member's committed log stopped on a fault.
    Log(Fault),
    /// A service read a committed entry that is not an entry of `spec/cluster.md`: the
    /// log is not this version's, or is damaged.
    Entry {
        /// The position the entry begins at.
        position: i64,
    },
    /// A service was asked for a snapshot where none is due: the last entry of its
    /// last poll was not an [`Entry::Snapshot`](crate::Entry::Snapshot) that the
    /// handler took, or a poll has been made since.
    NoSnapshotDue,
    /// The state a program gave a service's snapshot is longer than one snapshot
    /// holds.
    SnapshotTooLong {
        /// The state's length in bytes.
        found: usize,
        /// The most a snapshot holds: 1 GiB.
        limit: usize,
    },
    /// A service gave a snapshot up at one of its steps. The service is as it was,
    /// and no snapshot is listed for it.
    SnapshotFailed {
        /// The step.
        cause: SnapshotCause,
    },
    /// A service was asked to start from a snapshot after it had begun: a poll has
    /// opened its member's log, or an earlier call has answered where it starts.
    RestoreTooLate,
}

/// The step at which a service gave a snapshot up
/// ([`ClusterError::SnapshotFailed`]; `spec/cluster.md`, "A service's snapshot").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SnapshotCause {
    /// The recording the driver started is of another publication's session: a
    /// second service beside the member writes snapshots, where one does.
    Recording,
    /// A message was not written: the snapshot's publication took none for a
    /// second, or the recorder wrote none of what it took for a second.
    Write,
    /// The driver refused the recording's stop, or did not announce it within a
    /// second.
    Stop,
    /// The recording stopped short of what was written: a write or a sync of the
    /// recorder's failed.
    Short,
    /// The consensus module stream did not take the service ack within a second:
    /// the member is not running.
    Ack,
}

impl SnapshotCause {
    /// The cause's name: `recording`, `write`, `stop`, `short` or `ack`.
    pub const fn name(self) -> &'static str {
        match self {
            SnapshotCause::Recording => "recording",
            SnapshotCause::Write => "write",
            SnapshotCause::Stop => "stop",
            SnapshotCause::Short => "short",
            SnapshotCause::Ack => "ack",
        }
    }
}

impl ClusterError {
    /// The reason's name: `members`, `client`, `refused`, `version`,
    /// `connect-timeout`, `egress`, `log`, `entry`, `no-snapshot-due`,
    /// `snapshot-too-long`, `snapshot-failed` or `restore-too-late`.
    pub const fn reason(&self) -> &'static str {
        match self {
            ClusterError::Members(_) => "members",
            ClusterError::Client(_) => "client",
            ClusterError::Refused { .. } => "refused",
            ClusterError::Version { .. } => "version",
            ClusterError::ConnectTimeout { .. } => "connect-timeout",
            ClusterError::Egress(_) => "egress",
            ClusterError::Log(_) => "log",
            ClusterError::Entry { .. } => "entry",
            ClusterError::NoSnapshotDue => "no-snapshot-due",
            ClusterError::SnapshotTooLong { .. } => "snapshot-too-long",
            ClusterError::SnapshotFailed { .. } => "snapshot-failed",
            ClusterError::RestoreTooLate => "restore-too-late",
        }
    }
}

impl fmt::Display for ClusterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let reason = self.reason();
        match self {
            ClusterError::Members(error) => write!(
                f,
                "cluster session refused ({reason}): {error}; pass the members string the \
                 cluster's members were started with; see {DOC}"
            ),
            ClusterError::Client(error) => write!(f, "{error}"),
            ClusterError::Refused { detail } => write!(
                f,
                "cluster session refused ({reason}): the leader answered `{detail}`; for \
                 `concurrent session limit` close a session that is done or connect again \
                 later, for `invalid response channel` pass \
                 `cavalry:udp?endpoint=<host:port>`, and for `invalid client version` use a \
                 client of the cluster's version; see {DOC}"
            ),
            ClusterError::Version { version } => write!(
                f,
                "cluster session refused ({reason}): the cluster speaks protocol version \
                 {}.{}.{} and this client speaks major {}; use a client of the cluster's \
                 version; see {DOC}",
                version >> 16,
                (version >> 8) & 0xff,
                version & 0xff,
                PROTOCOL_VERSION >> 16
            ),
            ClusterError::ConnectTimeout { connects } => write!(
                f,
                "cluster session refused ({reason}): no member opened a session in {} s, \
                 after {connects} session connects; check that the members run, that each \
                 member's ingress endpoint in the members string is reachable from this \
                 host, and that the members can reach this client's response channel; see \
                 {DOC}",
                CONNECT_GIVE_UP_NS / 1_000_000_000
            ),
            ClusterError::Egress(fault) | ClusterError::Log(fault) => write!(f, "{fault}"),
            ClusterError::Entry { position } => write!(
                f,
                "cluster service stopped ({reason}): the committed entry at position \
                 {position} is not an entry of this version's cluster protocol; run a \
                 service of the cluster's version, and if it is, `cavalry doctor` on the \
                 member's driver says whether its recording is damaged; see {DOC_SERVICE}"
            ),
            ClusterError::NoSnapshotDue => write!(
                f,
                "cluster service snapshot refused ({reason}): no snapshot is due; call \
                 `ClusterService::snapshot` after a poll whose last entry was \
                 `Entry::Snapshot`, when `ClusterService::snapshot_due` is `Some`, and \
                 before the next poll; see {DOC_SNAPSHOTS}"
            ),
            ClusterError::SnapshotTooLong { found, limit } => write!(
                f,
                "cluster service snapshot refused ({reason}): the state is {found} bytes \
                 and one snapshot holds {limit}; give the service a state of at most \
                 {limit} bytes; see {DOC_SNAPSHOTS}"
            ),
            ClusterError::RestoreTooLate => write!(
                f,
                "cluster service restore refused ({reason}): the service has begun, by a \
                 poll that opened its member's log or by an earlier restore; call \
                 `ClusterService::restore` once, before the first poll, and again only \
                 while it answers `Restored::NoMember`; see {DOC_SNAPSHOTS}"
            ),
            ClusterError::SnapshotFailed { cause } => {
                write!(
                    f,
                    "cluster service snapshot failed ({reason}, {}): ",
                    cause.name()
                )?;
                match cause {
                    SnapshotCause::Recording => write!(
                        f,
                        "the driver recorded another publication of the service snapshot \
                         stream; run one service that takes snapshots beside each member"
                    ),
                    SnapshotCause::Write => write!(
                        f,
                        "the snapshot's messages were not written within a second of one \
                         another; `cavalry doctor` on the member's driver says whether its \
                         recorder writes, by `recording.write_failed` and the log \
                         directory's free space"
                    ),
                    SnapshotCause::Stop => write!(
                        f,
                        "the driver did not stop the snapshot's recording within a second; \
                         `cavalry doctor` on the member's driver says why"
                    ),
                    SnapshotCause::Short => write!(
                        f,
                        "the snapshot's recording stopped short of what was written; a write \
                         or a sync to the log directory failed, which `cavalry doctor` on the \
                         member's driver reports as `recording.write_failed`"
                    ),
                    SnapshotCause::Ack => write!(
                        f,
                        "the member did not take the service's word of the snapshot within a \
                         second; check that the cluster member runs on this driver"
                    ),
                }?;
                write!(
                    f,
                    ". No snapshot is listed, nothing committed is lost, and the service \
                     reads on: the next snapshot is asked for by itself; see {DOC_SNAPSHOTS}"
                )
            }
        }
    }
}

impl std::error::Error for ClusterError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ClusterError::Members(error) => Some(error),
            ClusterError::Client(error) => Some(error),
            ClusterError::Egress(fault) | ClusterError::Log(fault) => Some(fault),
            _ => None,
        }
    }
}

impl From<ClientError> for ClusterError {
    fn from(error: ClientError) -> Self {
        ClusterError::Client(error)
    }
}

/// What a session connect was answered with.
enum Answer {
    Ok {
        session_id: i64,
        leadership_term_id: i64,
        leader_member_id: i32,
        /// The session id of the image the event came on: the leader's egress
        /// publication for this session.
        image: i32,
        leader_heartbeat_timeout_ns: i64,
    },
    Redirect {
        leader_member_id: i32,
    },
    Refused {
        detail: String,
    },
    Version {
        version: i32,
    },
}

/// What a reply carries before its payload, as a session's handler is given it
/// ([`ClusterSession::poll`]): two fields of the reply's session message header
/// (`spec/cluster.md`, "Session message header, template 1"). The third, the session
/// id, is the session's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplyHeader {
    /// The leadership term of the entry the reply answers. A service answers an entry
    /// with the entry's term, and a leader appends a session's message in the term
    /// the session sent it with. So a reply that a service makes at a message's own
    /// entry carries the [`ClusterSession::leadership_term_id`] the session had when
    /// it offered the message. The terms of the replies a session hands over never
    /// fall.
    pub leadership_term_id: i64,
    /// The cluster's time when the leader appended that entry, milliseconds since
    /// 1970-01-01T00:00:00Z.
    pub timestamp: i64,
}

/// A client's open session with a cluster: the handle for sending the cluster
/// messages and reading its replies.
///
/// One thread uses a session. [`poll`](Self::poll) is the session's duty cycle as
/// well as its read: call it at least every 500 ms, the keepalive interval, since a
/// session the leader hears nothing from for the session timeout, 10 s, is closed.
pub struct ClusterSession {
    egress: Subscription,
    /// A publication to each member's `ingress` endpoint, in the members string's
    /// order, held from the connect on so that following a new leader adds nothing.
    ingress: Vec<Publication>,
    member_ids: Vec<i32>,
    /// The place in `ingress` of the member the session sends to: the leader.
    leader: usize,
    session_id: i64,
    leadership_term_id: i64,
    /// The session's nano clock when it last sent anything, as the poll that came
    /// next read it, or [`KEEPALIVE_AT_ONCE`] to send a keepalive at the next poll.
    last_sent_ns: i64,
    /// Whether [`offer`](Self::offer) has sent a message since the last poll. `offer`
    /// reads no clock: the next poll counts the message as sent at its own time.
    sent: bool,
    /// The session id of the leader's image on the response channel: the image the ok
    /// event came on, or the last new leader event.
    leader_image: i32,
    /// How long the session waits for a new leader event once that image is gone:
    /// twice the leader heartbeat timeout the leader's ok event gave.
    new_leader_wait_ns: i64,
    /// The session's nano clock when it first found the leader's image gone, or 0
    /// while the image is there.
    leaderless_since_ns: i64,
    /// The highest leadership term among the replies handed over, −1 before the
    /// first. A reply of a term below it is stale and is not handed over.
    reply_term: i64,
    /// `cluster.replies_stale`, which the session adds on its client's driver and
    /// counts each stale reply in.
    stale: Counter,
    closed: bool,
    closed_detail: [u8; CLOSED_DETAIL_LENGTH],
    closed_detail_length: usize,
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

/// A time of the last send that makes a keepalive due at any reading of the nano clock.
/// The clock counts from the process's first reading, so in a process younger than the
/// keepalive interval 0 is not long enough ago.
const KEEPALIVE_AT_ONCE: i64 = i64::MIN;

/// Whether a session that last sent at `last_sent_ns` owes its leader a keepalive at
/// `now`. The age saturates, so [`KEEPALIVE_AT_ONCE`] gives the greatest one.
#[inline]
fn keepalive_due(now: i64, last_sent_ns: i64) -> bool {
    now.saturating_sub(last_sent_ns) >= KEEPALIVE_INTERVAL_NS as i64
}

/// Writes `message` into a claim of `publication` and commits it. Nothing is
/// allocated.
pub(crate) fn send(publication: &mut Publication, message: &Message<'_>) -> Result<i64, Offer> {
    let length = message.encoded_length();
    let mut claim = publication.try_claim(length)?;
    let limit = claim.body().len();
    match message.write(claim.body()) {
        Ok(_) => Ok(claim.commit()),
        Err(_) => {
            claim.abort();
            Err(Offer::TooLong {
                found: length,
                limit,
            })
        }
    }
}

impl ClusterSession {
    /// Opens a session, as [`Cavalry::connect_cluster`] says.
    pub(crate) fn connect(
        client: &mut Cavalry,
        members: &str,
        response_channel: &str,
    ) -> Result<Self, ClusterError> {
        let mut parsed = [EMPTY_MEMBER; MAX_MEMBERS];
        let count =
            parse_members(members.as_bytes(), &mut parsed, None).map_err(ClusterError::Members)?;
        let parsed = parsed.get(..count).unwrap_or(&[]);
        let mut egress = client.add_subscription(response_channel, EGRESS_STREAM_ID)?;
        let mut ingress = Vec::with_capacity(count);
        let mut member_ids = Vec::with_capacity(count);
        for member in parsed {
            ingress.push(client.add_exclusive_publication(
                &format!("cavalry:udp?endpoint={}", host_port(&member.ingress)),
                INGRESS_STREAM_ID,
            )?);
            member_ids.push(member.id);
        }
        let give_up = nano_time().saturating_add(CONNECT_GIVE_UP_NS as i64);
        // A correlation id no earlier connect of this client used: the clock, then
        // one more for each connect.
        let mut correlation_id = nano_time();
        let mut target = 0;
        let mut connects = 0u32;
        loop {
            if nano_time() >= give_up {
                return Err(ClusterError::ConnectTimeout { connects });
            }
            correlation_id = correlation_id.wrapping_add(1);
            let connect = Message::SessionConnect {
                correlation_id,
                response_stream_id: EGRESS_STREAM_ID,
                version: PROTOCOL_VERSION,
                response_channel: response_channel.as_bytes(),
                encoded_credentials: &[],
                client_info: &[],
            };
            let lost = nano_time()
                .saturating_add(SESSION_CONNECT_TIMEOUT_NS as i64)
                .min(give_up);
            let mut sent = false;
            let answer = loop {
                if !sent
                    && let Some(publication) = ingress.get_mut(target)
                    && send(publication, &connect).is_ok()
                {
                    sent = true;
                    connects += 1;
                }
                if let Some(answer) = Self::answer(&mut egress, correlation_id)? {
                    break Some(answer);
                }
                if nano_time() >= lost {
                    break None;
                }
                std::thread::sleep(Duration::from_millis(1));
            };
            match answer {
                Some(Answer::Ok {
                    session_id,
                    leadership_term_id,
                    leader_member_id,
                    image,
                    leader_heartbeat_timeout_ns,
                }) => {
                    // The member that answered ok is the leader, whatever id it
                    // names: a leader names itself.
                    let leader = member_ids
                        .iter()
                        .position(|&id| id == leader_member_id)
                        .unwrap_or(target);
                    // The session's one counter, keyed by the id the leader gave it.
                    // A client that cannot add it holds no session: it tells the
                    // leader so, once, and the session timeout closes what a lost
                    // close leaves open.
                    let stale = match client.add_counter(
                        CLUSTER_REPLIES_STALE.0,
                        &session_id.to_le_bytes(),
                        &format!("cluster.replies_stale {session_id}"),
                    ) {
                        Ok(stale) => stale,
                        Err(error) => {
                            if let Some(publication) = ingress.get_mut(leader) {
                                let _ = send(
                                    publication,
                                    &Message::SessionClose {
                                        leadership_term_id,
                                        cluster_session_id: session_id,
                                    },
                                );
                            }
                            return Err(error.into());
                        }
                    };
                    return Ok(Self {
                        egress,
                        ingress,
                        member_ids,
                        leader,
                        session_id,
                        leadership_term_id,
                        last_sent_ns: nano_time(),
                        sent: false,
                        leader_image: image,
                        new_leader_wait_ns: if leader_heartbeat_timeout_ns > 0 {
                            leader_heartbeat_timeout_ns.saturating_mul(2)
                        } else {
                            (LEADER_HEARTBEAT_TIMEOUT_NS as i64).saturating_mul(2)
                        },
                        leaderless_since_ns: 0,
                        reply_term: -1,
                        stale,
                        closed: false,
                        closed_detail: [0; CLOSED_DETAIL_LENGTH],
                        closed_detail_length: 0,
                    });
                }
                Some(Answer::Redirect { leader_member_id }) => {
                    match member_ids.iter().position(|&id| id == leader_member_id) {
                        Some(leader) => target = leader,
                        // The member knows no leader: an election is running.
                        None => {
                            std::thread::sleep(NO_LEADER_PAUSE);
                            target = (target + 1) % count;
                        }
                    }
                }
                Some(Answer::Refused { detail }) => return Err(ClusterError::Refused { detail }),
                Some(Answer::Version { version }) => return Err(ClusterError::Version { version }),
                // The connect was lost: the member is down, or cannot reach the
                // response channel. The next member may be reachable.
                None => target = (target + 1) % count,
            }
        }
    }

    /// Reads the response channel once for the session event that answers the connect
    /// with `correlation_id`.
    fn answer(
        egress: &mut Subscription,
        correlation_id: i64,
    ) -> Result<Option<Answer>, ClusterError> {
        let mut answer = None;
        // An image that went is a member, or the service beside one, that stopped or was
        // cut off (ADR 0220): the connect timeout turns to the next member, as for one
        // that never answered.
        // A controlled poll (ADR 0114), so that the connect takes nothing that is the
        // session's. A service may answer a session from its open event on, on a
        // publication of its own, and its reply can reach the response channel
        // before the leader's ok event does or beside it: a session message is left
        // where it is, and so is everything that follows the answer. The session's
        // polls hand them over (`spec/cluster.md`, "Sessions"; ADR 0118).
        let polled = egress.controlled_poll(
            |body: &[u8], header: &DataFrameHeader| {
                if answer.is_some() {
                    return Action::Abort;
                }
                if !header.flags().contains(Flags::UNFRAGMENTED) {
                    return Action::Continue;
                }
                let (
                    cluster_session_id,
                    answered,
                    leadership_term_id,
                    leader_member_id,
                    code,
                    version,
                    leader_heartbeat_timeout_ns,
                    detail,
                ) = match Message::parse(Stream::Egress, body) {
                    Ok(Message::SessionEvent {
                        cluster_session_id,
                        correlation_id,
                        leadership_term_id,
                        leader_member_id,
                        code,
                        version,
                        leader_heartbeat_timeout_ns,
                        detail,
                    }) => (
                        cluster_session_id,
                        correlation_id,
                        leadership_term_id,
                        leader_member_id,
                        code,
                        version,
                        leader_heartbeat_timeout_ns,
                        detail,
                    ),
                    Ok(Message::SessionMessage { .. }) => return Action::Abort,
                    _ => return Action::Continue,
                };
                if answered != correlation_id {
                    return Action::Continue;
                }
                answer = Some(if version >> 16 != PROTOCOL_VERSION >> 16 {
                    Answer::Version { version }
                } else {
                    match code {
                        EventCode::Ok => Answer::Ok {
                            session_id: cluster_session_id,
                            leadership_term_id,
                            leader_member_id,
                            image: header.session_id(),
                            leader_heartbeat_timeout_ns,
                        },
                        EventCode::Redirect => Answer::Redirect { leader_member_id },
                        _ => Answer::Refused {
                            detail: String::from_utf8_lossy(detail).into_owned(),
                        },
                    }
                });
                Action::Break
            },
            CONNECT_POLL_LIMIT,
        );
        match polled {
            Ok(_)
            | Err(Fault::Image {
                reason: Fault::UNREAD | Fault::END_NOT_SEEN,
                ..
            }) => Ok(answer),
            Err(fault) => Err(ClusterError::Egress(fault)),
        }
    }

    /// Sends `message` to the leader as a session message: the session message
    /// header, with the term and the session id the session holds, then `message`.
    /// Returns the position after it on the session's publication to the leader.
    ///
    /// The refusals are [`Offer`]'s, and the caller decides what to do with each. A
    /// message is one frame in this version: one longer than
    /// [`max_message_length`](Self::max_message_length) is [`Offer::TooLong`]. Back
    /// pressure is the leader's log's, which reaches the caller here. A session the
    /// cluster closed is [`Offer::Closed`].
    ///
    /// An accepted message is on its way to the leader, not committed: the leader
    /// ignores one that carries an older term, and a leader lost before a quorum held
    /// the message loses it with no word. A caller that must know sends again when
    /// its service's reply does not come.
    ///
    /// A message sent puts off the session's keepalive. `offer` reads no clock for
    /// that: it marks the message sent, and the next [`poll`](Self::poll) counts it
    /// as sent at the time that poll reads. Nothing here allocates, and nothing reads
    /// a clock.
    pub fn offer(&mut self, message: &[u8]) -> Result<i64, Offer> {
        if self.closed {
            return Err(Offer::Closed);
        }
        let Some(publication) = self.ingress.get_mut(self.leader) else {
            return Err(Offer::Closed);
        };
        let position = send(
            publication,
            &Message::SessionMessage {
                leadership_term_id: self.leadership_term_id,
                cluster_session_id: self.session_id,
                timestamp: 0,
                payload: message,
            },
        )?;
        self.sent = true;
        Ok(position)
    }

    /// The longest message [`offer`](Self::offer) takes: what one frame carries after
    /// the session message header.
    pub fn max_message_length(&self) -> usize {
        self.ingress
            .get(self.leader)
            .map_or(0, |publication| publication.max_payload_length())
            .saturating_sub(SESSION_MESSAGE_HEADER_LENGTH)
    }

    /// Reads up to `fragment_limit` messages the cluster sent this session, each
    /// handed to `handler` as its payload and its [`ReplyHeader`]: the leadership
    /// term of the entry the reply answers, and the cluster's time when the leader
    /// appended that entry. Returns how many were handed over, or the [`Fault`] that
    /// stopped the read of the response channel.
    ///
    /// A service's replies are in the order that service sent them, and the terms of
    /// the replies handed over never fall. The service of a term's leader stops
    /// answering once its member leads the term no more, so across a change of
    /// leader a reply of the earlier term can reach the session after one of the
    /// later only while the former leader has not yet learnt that it lost its
    /// quorum, the leader heartbeat timeout at most (`spec/cluster.md`, "Replies").
    /// Such a reply is stale: its term is below that of a reply the session has
    /// handed over. The session passes it over, counts it in `cluster.replies_stale`
    /// on its client's driver, and does not count it in what this call returns;
    /// [`stale_replies`](Self::stale_replies) reads the count. So once the handler
    /// has been given a reply of a term, no reply to an entry of an earlier term
    /// follows. Where the service answers each message at the message's own entry,
    /// a message the session offered in an earlier term, and that has no answer yet,
    /// will have none: a program that needs one sends the message again (ADR 0121).
    ///
    /// This is the session's duty cycle too. A new leader event turns the session to
    /// the new leader with its term, and the next thing sent is a keepalive. A session
    /// event of code closed closes the session, and [`closed`](Self::closed) then
    /// gives the cluster's reason. A leader sends an idle session nothing, so the
    /// session knows its leader is lost by the leader's image going from the response
    /// channel. It then waits for a new leader event for twice the leader heartbeat
    /// timeout the leader gave it, 20 s, offering its keepalive meanwhile, and after
    /// that closes itself: `closed()` gives `NO LEADER`.
    ///
    /// A fault whose reason is [`Fault::UNREAD`] says that a publication of the cluster's
    /// to this session went while messages of it were not read yet. It has two causes.
    /// The program did not poll for 5 s or more after the publication closed. Or, over
    /// `cavalry:udp`, the leader was lost, and the program did not poll in the 10 s in
    /// which nothing arrived from it. Those replies are not handed over. The session
    /// stays open, and the next poll goes on: when the image was its leader's, it waits
    /// for the next leader, as above. Send again what has no answer.
    ///
    /// A leader that is lost after every reply of its was read is no fault here: its
    /// image goes with no fault, or with the reason [`Fault::END_NOT_SEEN`], which the
    /// session passes over. Replies that its loss cut off are those of an earlier term,
    /// above. One case is not reported: when nothing reaches the client for 10 s while
    /// the leader still hears it, and then the leader's image is back in the same term,
    /// the messages sent meanwhile are lost and the session goes on. A program that lives
    /// from messages it did not ask for has its service number them.
    ///
    /// When the keepalive interval, 500 ms, has passed since the session last sent
    /// anything, a keepalive is sent. A message [`offer`](Self::offer) sent counts
    /// from the first poll after it, since `offer` reads no clock. So the keepalive
    /// never goes sooner than 500 ms after the last message, and at most one poll
    /// interval later than that, which the session timeout, 10 s, absorbs. A poll
    /// reads the clock once. Nothing here allocates: the publication to each member
    /// was added by the connect.
    pub fn poll<F>(&mut self, mut handler: F, fragment_limit: usize) -> Result<usize, Fault>
    where
        F: FnMut(&[u8], &ReplyHeader),
    {
        let Self {
            egress,
            ingress,
            member_ids,
            leader,
            session_id,
            leadership_term_id,
            last_sent_ns,
            sent,
            leader_image,
            new_leader_wait_ns,
            leaderless_since_ns,
            reply_term,
            stale,
            closed,
            closed_detail,
            closed_detail_length,
        } = self;
        let mut delivered = 0;
        let polled = egress.poll(
            |body: &[u8], header: &DataFrameHeader| {
                if !header.flags().contains(Flags::UNFRAGMENTED) {
                    return;
                }
                match Message::parse(Stream::Egress, body) {
                    Ok(Message::SessionMessage {
                        leadership_term_id,
                        cluster_session_id,
                        timestamp,
                        payload,
                    }) if cluster_session_id == *session_id => {
                        if leadership_term_id < *reply_term {
                            // Stale: of a term below one this session has handed
                            // over. One compare and one relaxed add, no allocation.
                            let _ = stale.increment();
                        } else {
                            *reply_term = leadership_term_id;
                            handler(
                                payload,
                                &ReplyHeader {
                                    leadership_term_id,
                                    timestamp,
                                },
                            );
                            delivered += 1;
                        }
                    }
                    Ok(Message::NewLeaderEvent {
                        leadership_term_id: term,
                        cluster_session_id,
                        leader_member_id,
                        ..
                    }) if cluster_session_id == *session_id && term >= *leadership_term_id => {
                        *leadership_term_id = term;
                        if let Some(place) =
                            member_ids.iter().position(|&id| id == leader_member_id)
                        {
                            *leader = place;
                        }
                        // The new leader's events come on its own publication.
                        *leader_image = header.session_id();
                        *leaderless_since_ns = 0;
                        // The next thing sent is a keepalive, with the new term. A
                        // message offered before this event went with the old term,
                        // so it does not put the keepalive off.
                        *last_sent_ns = KEEPALIVE_AT_ONCE;
                        *sent = false;
                    }
                    Ok(Message::SessionEvent {
                        cluster_session_id,
                        code: EventCode::Closed,
                        detail,
                        ..
                    }) if cluster_session_id == *session_id => {
                        *closed = true;
                        let length = detail.len().min(CLOSED_DETAIL_LENGTH);
                        if let (Some(held), Some(detail)) =
                            (closed_detail.get_mut(..length), detail.get(..length))
                        {
                            held.copy_from_slice(detail);
                            *closed_detail_length = length;
                        }
                    }
                    _ => {}
                }
            },
            fragment_limit,
        );
        // An image that went with its end not seen is a leader that was lost, or the
        // service beside it: the session waits for the next leader below, and is no
        // error for it (ADR 0220). Every other fault is the program's to hear, one that
        // says that replies were there and were not handed over among them.
        match polled {
            Ok(_)
            | Err(Fault::Image {
                reason: Fault::END_NOT_SEEN,
                ..
            }) => {}
            Err(fault) => return Err(fault),
        }
        if *closed {
            return Ok(delivered);
        }
        // The poll's one clock read, for the leader's loss and the keepalive both.
        let now = nano_time();
        // A message offered since the last poll was sent no later than now.
        if *sent {
            *last_sent_ns = now;
            *sent = false;
        }
        // A leader sends an idle session nothing, so its silence says nothing. Its
        // image going from the response channel does: the leader is lost, and the
        // session waits for the member that leads next to say so.
        let present = egress
            .images()
            .iter()
            .any(|image| image.session_id() == *leader_image);
        if present {
            *leaderless_since_ns = 0;
        } else if *leaderless_since_ns == 0 {
            *leaderless_since_ns = now.max(1);
        } else if now.saturating_sub(*leaderless_since_ns) >= *new_leader_wait_ns {
            *closed = true;
            if let Some(held) = closed_detail.get_mut(..NO_LEADER_DETAIL.len()) {
                held.copy_from_slice(NO_LEADER_DETAIL);
                *closed_detail_length = NO_LEADER_DETAIL.len();
            }
            return Ok(delivered);
        }
        if keepalive_due(now, *last_sent_ns)
            && let Some(publication) = ingress.get_mut(*leader)
            && send(
                publication,
                &Message::SessionKeepalive {
                    leadership_term_id: *leadership_term_id,
                    cluster_session_id: *session_id,
                },
            )
            .is_ok()
        {
            *last_sent_ns = now;
        }
        Ok(delivered)
    }

    /// The id the leader gave this session.
    pub fn session_id(&self) -> i64 {
        self.session_id
    }

    /// The leadership term the session sends with: the term of the leader that
    /// opened it, or of the last new leader event.
    pub fn leadership_term_id(&self) -> i64 {
        self.leadership_term_id
    }

    /// The id of the member the session sends to: the leader, as the cluster last
    /// said.
    pub fn leader_member_id(&self) -> i32 {
        self.member_ids.get(self.leader).copied().unwrap_or(-1)
    }

    /// How many stale replies the session has read and not handed over: replies whose
    /// leadership term was below that of a reply it had handed over before
    /// ([`poll`](Self::poll)). It is the value of the session's
    /// `cluster.replies_stale`, which `cavalry doctor` on this client's host reports
    /// above 0, by the session's id.
    pub fn stale_replies(&self) -> i64 {
        self.stale.get()
    }

    /// Whether the session is closed, and why: `TIMEOUT` when the leader closed it for
    /// hearing nothing from it for the session timeout, and `NO LEADER` when its leader
    /// was lost and no member sent the new leader event in twice the leader heartbeat
    /// timeout. `None` while the session is open.
    pub fn closed(&self) -> Option<&str> {
        self.closed.then(|| {
            core::str::from_utf8(
                self.closed_detail
                    .get(..self.closed_detail_length)
                    .unwrap_or(&[]),
            )
            .unwrap_or("")
        })
    }

    /// Closes the session: a session close to the leader, which answers nothing,
    /// then the session's publications, its subscription and its counter. The
    /// session close is offered for at most the keepalive interval; a leader that
    /// does not take it in that time closes the session by its timeout.
    pub fn close(mut self) -> Result<(), ClusterError> {
        if !self.closed {
            let close = Message::SessionClose {
                leadership_term_id: self.leadership_term_id,
                cluster_session_id: self.session_id,
            };
            let give_up = nano_time().saturating_add(KEEPALIVE_INTERVAL_NS as i64);
            while let Some(publication) = self.ingress.get_mut(self.leader) {
                match send(publication, &close) {
                    Err(Offer::BackPressured | Offer::NotConnected | Offer::AdminAction)
                        if nano_time() < give_up =>
                    {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    _ => break,
                }
            }
        }
        for publication in self.ingress.drain(..) {
            publication.close()?;
        }
        self.egress.close()?;
        self.stale.close();
        Ok(())
    }
}

/// The length of the session message header before a session message's payload: the
/// message header and its 24 bytes of fields (`spec/cluster.md`, "Session message
/// header, template 1").
pub(crate) const SESSION_MESSAGE_HEADER_LENGTH: usize = 32;

impl fmt::Debug for ClusterSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClusterSession")
            .field("session_id", &self.session_id)
            .field("leadership_term_id", &self.leadership_term_id)
            .field("leader_member_id", &self.leader_member_id())
            .field("stale_replies", &self.stale_replies())
            .field("closed", &self.closed())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The keepalive that a new leader event asks for is due at every reading of the
    /// clock, the first of a process among them, and a session that sent a moment ago
    /// owes none.
    #[test]
    fn a_keepalive_asked_for_at_once_is_due_in_a_process_of_any_age() {
        let interval = KEEPALIVE_INTERVAL_NS as i64;
        for now in [0, 1, interval - 1, interval, i64::MAX] {
            assert!(keepalive_due(now, KEEPALIVE_AT_ONCE), "at {now}");
            assert!(!keepalive_due(now, now), "at {now}");
        }
        assert!(!keepalive_due(interval - 1, 0));
        assert!(keepalive_due(interval, 0));
    }

    /// A snapshot's three errors each say what happened, what to do, and where it
    /// is explained; a snapshot that failed names its step and says that nothing is
    /// lost.
    #[test]
    fn a_snapshots_errors_say_what_to_do() {
        let none = ClusterError::NoSnapshotDue;
        assert_eq!(none.reason(), "no-snapshot-due");
        let text = none.to_string();
        assert!(
            text.starts_with("cluster service snapshot refused (no-snapshot-due)"),
            "{text}"
        );
        assert!(
            text.contains("after a poll whose last entry was `Entry::Snapshot`"),
            "{text}"
        );
        assert!(text.ends_with(DOC_SNAPSHOTS), "{text}");

        let long = ClusterError::SnapshotTooLong {
            found: 1_073_741_825,
            limit: 1_073_741_824,
        };
        assert_eq!(long.reason(), "snapshot-too-long");
        let text = long.to_string();
        assert!(
            text.contains("the state is 1073741825 bytes and one snapshot holds 1073741824"),
            "{text}"
        );
        assert!(text.ends_with(DOC_SNAPSHOTS), "{text}");

        for (cause, name, says) in [
            (
                SnapshotCause::Recording,
                "recording",
                "run one service that takes snapshots beside each member",
            ),
            (SnapshotCause::Write, "write", "`recording.write_failed`"),
            (SnapshotCause::Stop, "stop", "`cavalry doctor`"),
            (SnapshotCause::Short, "short", "`recording.write_failed`"),
            (
                SnapshotCause::Ack,
                "ack",
                "check that the cluster member runs on this driver",
            ),
        ] {
            let failed = ClusterError::SnapshotFailed { cause };
            assert_eq!(failed.reason(), "snapshot-failed");
            assert_eq!(cause.name(), name);
            let text = failed.to_string();
            assert!(
                text.starts_with(&format!(
                    "cluster service snapshot failed (snapshot-failed, {name}): "
                )),
                "{text}"
            );
            assert!(text.contains(says), "{text}");
            assert!(text.contains("nothing committed is lost"), "{text}");
            assert!(text.ends_with(DOC_SNAPSHOTS), "{text}");
        }
    }
}
