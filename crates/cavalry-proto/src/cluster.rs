//! The cluster protocol's messages, members string and arithmetic: `spec/cluster.md`,
//! version 0 (ADR 0058; ADR 0052, feature 2).
//!
//! A [`Message`] is one message of a cluster stream, the log, consensus, ingress or
//! egress stream or a snapshot, under the 8-byte message header of schema 1, version 0.
//! [`Message::parse`] runs the spec's checks in the spec's order and borrows the
//! variable fields and the payload from the bytes, so decoding allocates nothing;
//! [`Message::write`] puts a message in place. [`parse_members`] reads a members string
//! into a caller's array, and the free functions compute what "Roles and the election"
//! and "The log" define:
//!
//! - [`quorum`], the quorum of a member count, and [`commit_position`], the quorum
//!   position and the commit position from the members' append positions;
//! - [`log_at_least`], the order of two logs, and [`candidate`], whether a canvassing
//!   member nominates itself, unanimous or by quorum;
//! - [`request_vote`], a reader's vote on a request vote and its candidate term after
//!   it, and [`ballot`], whether a candidate wins its ballot;
//! - [`canvass_position_action`], what a leader does with a canvass position;
//! - [`new_leadership_term_action`], what a reader of new leadership term does with its
//!   log, and [`next_fields`], the next fields a leader writes into it;
//! - [`replication_stop`], where a follower's log replication stops, and
//!   [`replication_record`], the terms it records there;
//! - [`replay_end`], where a leader's replay begins and ends;
//! - [`entry_position`], the position after an entry.
//!
//! A log leadership term id, wherever one is given, is the spec's: the highest term in a
//! member's record of recorded terms, never the term of its last entry. What a member
//! does with a decoded message is `cavalry-raft`'s; this module is the bytes and the
//! rules.
//!
//! ```
//! use cavalry_proto::cluster::{ClusterError, Message, Stream};
//!
//! fn main() -> Result<(), ClusterError> {
//!     // The leader: its heartbeat to a follower, written into a claim on the consensus stream.
//!     let message = Message::CommitPosition { leadership_term_id: 3, log_position: 98304, leader_member_id: 0 };
//!     let mut claim = [0u8; 64];
//!     let length = message.write(&mut claim)?;
//!     assert_eq!(length, message.encoded_length());
//!     assert_eq!(length, 28); // the 8-byte header and the template's 20-byte block
//!
//!     // The follower: the message decoded in place from the consensus stream.
//!     let decoded = Message::parse(Stream::Consensus, &claim[..length])?;
//!     assert_eq!(decoded, message);
//!
//!     // The same bytes on the log stream are refused: the template is not one it carries.
//!     let rejected = Message::parse(Stream::Log, &claim[..length]).unwrap_err();
//!     assert_eq!(rejected.reason(), "stream");
//!     println!("{rejected}");
//!     Ok(())
//! }
//! ```

use core::fmt;

/// The schema id every message of `spec/cluster.md` carries.
pub const SCHEMA_ID: u16 = 1;

/// The version of `spec/cluster.md` this crate reads and writes: 3, which adds the
/// floor answer, template 58, and the floor bit of append position's flags (ADR 0163).
pub const VERSION: u16 = 3;

/// The version every message's header carries: the version of the page's layouts,
/// which is 0 in every version of the page whose major is 0, since none of them
/// changes a layout (`spec/cluster.md`, "Versions and the upgrade"; ADR 0136). A
/// member of version 0 rejects every message whose header carries another.
pub const HEADER_VERSION: u16 = 0;

/// The message header's length: block length, template id, schema id and version.
pub const HEADER_LENGTH: usize = 8;

/// A protocol version field's value for this version, in semantic form: the major
/// times 65536, the minor times 256 and the patch, added. It is 0.3.0, the page's
/// version being the minor while the major is 0. A reader reads every version of its
/// major (`spec/cluster.md`, "Encoding").
pub const PROTOCOL_VERSION: i32 = (VERSION as i32) << 8;

/// An id or a position that is none: Aeron's null value (`spec/cluster.md`, "Encoding").
pub const NULL_VALUE: i64 = -1;

/// How many timers may be pending in one service (`spec/cluster.md`, "Values", a
/// service's timers): a schedule of another id beyond them is refused to the program.
pub const MAX_SERVICE_TIMERS: usize = 1_024;

/// How many cancel timers a service holds for a consensus module stream that has not
/// taken them (`spec/cluster.md`, "Values", unsent cancels).
pub const MAX_UNSENT_TIMER_CANCELS: usize = 1_024;

/// How many timers a member holds, twice a service's (`spec/cluster.md`, "Values",
/// the member's timers).
pub const MAX_MEMBER_TIMERS: usize = 2 * MAX_SERVICE_TIMERS;

/// How often a service sends its member every pending timer again, and how long
/// after its driver refused its counters or its publication to its member it asks
/// for them again (ADR 0168), in nanoseconds of the service's monotonic clock: 1 s
/// (`spec/cluster.md`, "Values", timer refresh interval).
pub const TIMER_REFRESH_INTERVAL_NS: u64 = 1_000_000_000;

/// How many timer events a leader appends in one duty cycle (`spec/cluster.md`,
/// "Values", timer events).
pub const MAX_TIMER_EVENTS_PER_DUTY_CYCLE: usize = 10;

/// How many members a members string may name (`spec/cluster.md`, "Values").
pub const MAX_MEMBERS: usize = 8;

/// How many sessions a cluster holds open or connecting.
pub const MAX_SESSIONS: usize = 10;

/// The log stream's id.
pub const LOG_STREAM_ID: i32 = 100;

/// The ingress stream's id.
pub const INGRESS_STREAM_ID: i32 = 101;

/// The egress stream's id.
pub const EGRESS_STREAM_ID: i32 = 102;

/// The service log stream's id: the `cavalry:ipc` stream a service's replay of its
/// member's recording of the log is played into (`spec/cluster.md`, "The service";
/// ADR 0066).
pub const SERVICE_LOG_STREAM_ID: i32 = 104;

/// The log replay stream's id: the `cavalry:ipc` stream a member's consensus module
/// reads the member's own log on, a replay of its recordings, for its sessions
/// (`spec/cluster.md`, "Sessions"; ADR 0116). A stream of the module's own, so that
/// a service's replay on the service log stream and the module's never reach each
/// other's subscription. In Aeron, 103 is the cluster's replay stream.
pub const LOG_REPLAY_STREAM_ID: i32 = 103;

/// The consensus stream's id.
pub const CONSENSUS_STREAM_ID: i32 = 108;

/// The snapshot stream's id: the `cavalry:ipc` stream a member's consensus module
/// writes its snapshot on, which its driver records (`spec/cluster.md`, "Snapshots";
/// ADR 0129). In Aeron, 107 is the consensus module's snapshot stream.
pub const SNAPSHOT_STREAM_ID: i32 = 107;

/// The type id of a consensus module's snapshot, which its markers carry
/// (`spec/cluster.md`, "Snapshot marker, template 100").
pub const SNAPSHOT_TYPE_ID: i64 = 1;

/// The consensus module stream's id: the `cavalry:ipc` stream a service sends its
/// service acks on, to the member on its driver (`spec/cluster.md`, "Snapshots"; ADR
/// 0131). In Aeron, 105 is the stream of a service's messages to its consensus
/// module.
pub const CONSENSUS_MODULE_STREAM_ID: i32 = 105;

/// The service snapshot stream's id: the `cavalry:ipc` stream a service writes its
/// snapshot on, which its member's driver records (`spec/cluster.md`, "Snapshots";
/// ADR 0131). In Aeron, 106 is a service's snapshot stream.
pub const SERVICE_SNAPSHOT_STREAM_ID: i32 = 106;

/// The service snapshot replay stream's id: the `cavalry:ipc` stream a service's
/// start plays its snapshot's recording back on (`spec/cluster.md`, "A service's
/// start"; ADR 0132). A stream that is subscribed to only while a snapshot is
/// read, so that no reader that has stopped reading holds the replay back, as a
/// service that is not polling holds the service log stream's. None of Aeron's
/// stream ids.
pub const SERVICE_SNAPSHOT_REPLAY_STREAM_ID: i32 = 109;

/// The type id of a service's snapshot, which its markers carry (`spec/cluster.md`,
/// "Snapshot marker, template 100").
pub const SERVICE_SNAPSHOT_TYPE_ID: i64 = 2;

/// The id of the one service beside a member that takes snapshots
/// (`spec/cluster.md`, "Values").
pub const SERVICE_ID: i32 = 0;

/// The index of the section marker that stands before the program's bytes in a
/// service's snapshot.
pub const SERVICE_SNAPSHOT_STATE_INDEX: i32 = 1;

/// The most bytes of a program's state in one snapshot of a service: 1 GiB
/// (`spec/cluster.md`, "Values").
pub const MAX_SERVICE_SNAPSHOT_STATE_LENGTH: usize = 1 << 30;

/// How many bytes of a program's state one message of a service's snapshot carries;
/// the last carries the rest.
pub const SERVICE_SNAPSHOT_STATE_MESSAGE_LENGTH: usize = 1024;

/// What a control toggle holds to ask its member for a snapshot: 4, Aeron's
/// `SNAPSHOT`, the one state of Aeron's toggle this version acts on
/// (`spec/cluster.md`, "Values").
pub const CONTROL_TOGGLE_SNAPSHOT: i64 = 4;

/// The length of a control toggle's key: the member's id, an `i32`, and the toggle's
/// id, an `i64`.
pub const CONTROL_TOGGLE_KEY_LENGTH: usize = 12;

/// The control toggle look: how many metadata records of the counters file a leader
/// reads at a time to find a control toggle (`spec/cluster.md`, "Values").
pub const CONTROL_TOGGLE_LOOK_RECORDS: u32 = 16;

/// The control toggle look's interval, in nanoseconds: 1 ms. A leader looks no more
/// often.
pub const CONTROL_TOGGLE_LOOK_INTERVAL_NS: u64 = 1_000_000;

/// The control toggle timeout, in nanoseconds: 10 s, how long the command that added
/// a toggle waits for the member to take it and to list the snapshot.
pub const CONTROL_TOGGLE_TIMEOUT_NS: u64 = 10_000_000_000;

/// The leader heartbeat interval, in nanoseconds: 200 ms.
pub const LEADER_HEARTBEAT_INTERVAL_NS: u64 = 200_000_000;

/// The leader heartbeat timeout, in nanoseconds: 10 s.
pub const LEADER_HEARTBEAT_TIMEOUT_NS: u64 = 10_000_000_000;

/// The election timeout, in nanoseconds: 1 s.
pub const ELECTION_TIMEOUT_NS: u64 = 1_000_000_000;

/// The election status interval, in nanoseconds: 100 ms.
pub const ELECTION_STATUS_INTERVAL_NS: u64 = 100_000_000;

/// The startup canvass timeout, in nanoseconds: 60 s.
pub const STARTUP_CANVASS_TIMEOUT_NS: u64 = 60_000_000_000;

/// The session timeout, in nanoseconds: 10 s.
pub const SESSION_TIMEOUT_NS: u64 = 10_000_000_000;

/// The keepalive interval, in nanoseconds: 500 ms.
pub const KEEPALIVE_INTERVAL_NS: u64 = 500_000_000;

/// The session connect timeout, in nanoseconds: 5 s.
pub const SESSION_CONNECT_TIMEOUT_NS: u64 = 5_000_000_000;

/// The snapshot timeout, in nanoseconds: 1 s. How long a snapshot being taken, a
/// member's or a service's, may go without its next step before it is given up
/// (`spec/cluster.md`, "Values").
pub const SNAPSHOT_TIMEOUT_NS: u64 = 1_000_000_000;

/// The live-add window's cap, in bytes: a catching-up follower adds its live
/// subscription within the lesser of this and term length ÷ 4 of the leader's position.
pub const LIVE_ADD_MAX_WINDOW: i64 = 1_048_576;

/// The snapshot type id of the consensus module's own snapshot.
pub const CONSENSUS_MODULE_SNAPSHOT_TYPE_ID: i64 = 1;

/// The reason detail of an error session event for a client of another major version.
pub const INVALID_CLIENT_VERSION: &[u8] = b"invalid client version";

/// The reason detail of an error session event when the sessions are at their bound.
pub const CONCURRENT_SESSION_LIMIT: &[u8] = b"concurrent session limit";

/// The reason detail of an error session event for a connect whose response stream id
/// is not the egress stream's or whose response channel is not
/// `cavalry:udp?endpoint=<host:port>`.
pub const INVALID_RESPONSE_CHANNEL: &[u8] = b"invalid response channel";

/// How many redirects or refusals a member holds unsent at a time.
pub const MAX_PENDING_ANSWERS: usize = 10;

/// The docs anchor every error message names.
const DOC: &str = crate::doc_url!("reference/cluster", "what-a-reader-rejects");

/// The streams of `spec/cluster.md`, "Members and streams", and a snapshot, each
/// carrying its own templates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Stream {
    /// The leader's log, stream id 100.
    Log,
    /// The consensus messages between members, stream id 108.
    Consensus,
    /// A client's messages to a member, stream id 101.
    Ingress,
    /// The leader's events and replies to a client, stream id 102.
    Egress,
    /// A snapshot's messages, which a recording holds.
    Snapshot,
    /// A service's messages to the member on its driver, stream id 105.
    ConsensusModule,
}

impl Stream {
    /// The stream id, or `None` for a snapshot, which is not a stream.
    pub const fn stream_id(self) -> Option<i32> {
        match self {
            Stream::Log => Some(LOG_STREAM_ID),
            Stream::Consensus => Some(CONSENSUS_STREAM_ID),
            Stream::Ingress => Some(INGRESS_STREAM_ID),
            Stream::Egress => Some(EGRESS_STREAM_ID),
            Stream::Snapshot => None,
            Stream::ConsensusModule => Some(CONSENSUS_MODULE_STREAM_ID),
        }
    }

    /// The stream's name as the vectors spell it.
    pub const fn name(self) -> &'static str {
        match self {
            Stream::Log => "log",
            Stream::Consensus => "consensus",
            Stream::Ingress => "ingress",
            Stream::Egress => "egress",
            Stream::Snapshot => "snapshot",
            Stream::ConsensusModule => "consensus-module",
        }
    }

    /// Whether the stream carries the template (`spec/cluster.md`, "What a reader
    /// rejects", `stream`).
    pub const fn carries(self, template: Template) -> bool {
        match self {
            Stream::Log => matches!(
                template,
                Template::SessionMessage
                    | Template::TimerEvent
                    | Template::SessionOpenEvent
                    | Template::SessionCloseEvent
                    | Template::ClusterAction
                    | Template::NewLeadershipTermEvent
                    | Template::MembershipChangeEvent
            ),
            Stream::Consensus => matches!(
                template,
                Template::CanvassPosition
                    | Template::RequestVote
                    | Template::Vote
                    | Template::NewLeadershipTerm
                    | Template::AppendPosition
                    | Template::CommitPosition
                    | Template::CatchupPosition
                    | Template::StopCatchup
                    | Template::FloorAnswer
            ),
            Stream::Ingress => matches!(
                template,
                Template::SessionMessage
                    | Template::SessionConnect
                    | Template::SessionClose
                    | Template::SessionKeepalive
            ),
            Stream::Egress => matches!(
                template,
                Template::SessionMessage | Template::SessionEvent | Template::NewLeaderEvent
            ),
            Stream::Snapshot => matches!(
                template,
                Template::SnapshotMarker
                    | Template::ClientSession
                    | Template::ClusterSession
                    | Template::Timer
                    | Template::ConsensusModule
            ),
            Stream::ConsensusModule => matches!(
                template,
                Template::ScheduleTimer | Template::CancelTimer | Template::ServiceAck
            ),
        }
    }
}

/// The templates of this version, by Aeron's ids (`spec/cluster.md`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u16)]
pub enum Template {
    /// The session message header and its payload.
    SessionMessage = 1,
    /// A session event, the leader's answer to a connect or a closed session.
    SessionEvent = 2,
    /// A client's session connect.
    SessionConnect = 3,
    /// A client's session close.
    SessionClose = 4,
    /// A client's session keepalive.
    SessionKeepalive = 5,
    /// The new leader's word to a session.
    NewLeaderEvent = 6,
    /// A timer that fell due, a log entry.
    TimerEvent = 20,
    /// A session opened, a log entry.
    SessionOpenEvent = 21,
    /// A session closed, a log entry.
    SessionCloseEvent = 22,
    /// A cluster action, a log entry.
    ClusterAction = 23,
    /// A term's first entry.
    NewLeadershipTermEvent = 24,
    /// A member joined or quit, a log entry.
    MembershipChangeEvent = 25,
    /// A member's report of its log while it has no leader.
    CanvassPosition = 50,
    /// A candidate's request.
    RequestVote = 51,
    /// A member's answer to a candidate.
    Vote = 52,
    /// The leader's announcement of its term.
    NewLeadershipTerm = 53,
    /// A follower's append position.
    AppendPosition = 54,
    /// The leader's commit position and heartbeat.
    CommitPosition = 55,
    /// A follower's request for the log from a position.
    CatchupPosition = 56,
    /// The leader's word that a catch-up is over.
    StopCatchup = 57,
    /// The leader's answer to a follower that holds a vote floor and asked, from
    /// version 3 (ADR 0163).
    FloorAnswer = 58,
    /// A snapshot's begin, section or end.
    SnapshotMarker = 100,
    /// An open session in a consensus module's snapshot.
    ClusterSession = 103,
    /// The consensus module's own state in its snapshot.
    ConsensusModule = 105,
    /// An open session in a service's snapshot.
    ClientSession = 102,
    /// A service's word to its member that it took a snapshot.
    ServiceAck = 33,
    /// A service's word to its member that its program scheduled a timer.
    ScheduleTimer = 31,
    /// A service's word to its member that a timer is pending no more.
    CancelTimer = 32,
    /// A pending timer in a service's snapshot.
    Timer = 104,
}

impl Template {
    /// The template for an id, or `None` for one this version does not name, the
    /// reserved 7 and 8 among them.
    pub const fn from_id(id: u16) -> Option<Template> {
        Some(match id {
            1 => Template::SessionMessage,
            2 => Template::SessionEvent,
            3 => Template::SessionConnect,
            4 => Template::SessionClose,
            5 => Template::SessionKeepalive,
            6 => Template::NewLeaderEvent,
            20 => Template::TimerEvent,
            21 => Template::SessionOpenEvent,
            22 => Template::SessionCloseEvent,
            23 => Template::ClusterAction,
            24 => Template::NewLeadershipTermEvent,
            25 => Template::MembershipChangeEvent,
            50 => Template::CanvassPosition,
            51 => Template::RequestVote,
            52 => Template::Vote,
            53 => Template::NewLeadershipTerm,
            54 => Template::AppendPosition,
            55 => Template::CommitPosition,
            56 => Template::CatchupPosition,
            57 => Template::StopCatchup,
            58 => Template::FloorAnswer,
            100 => Template::SnapshotMarker,
            103 => Template::ClusterSession,
            105 => Template::ConsensusModule,
            102 => Template::ClientSession,
            33 => Template::ServiceAck,
            31 => Template::ScheduleTimer,
            32 => Template::CancelTimer,
            104 => Template::Timer,
            _ => return None,
        })
    }

    /// The template id.
    pub const fn id(self) -> u16 {
        self as u16
    }

    /// The block length: the fixed fields' length after the header.
    pub const fn block_length(self) -> u16 {
        match self {
            Template::SessionMessage => 24,
            Template::SessionEvent => 44,
            Template::SessionConnect => 16,
            Template::SessionClose | Template::SessionKeepalive => 16,
            Template::NewLeaderEvent => 20,
            Template::TimerEvent => 24,
            Template::SessionOpenEvent => 36,
            Template::SessionCloseEvent => 28,
            Template::ClusterAction => 32,
            Template::NewLeadershipTermEvent => 48,
            Template::MembershipChangeEvent => 40,
            Template::CanvassPosition | Template::RequestVote => 32,
            Template::Vote => 36,
            Template::NewLeadershipTerm => 96,
            Template::AppendPosition => 21,
            Template::CommitPosition | Template::CatchupPosition => 20,
            Template::StopCatchup => 12,
            Template::FloorAnswer => 28,
            Template::SnapshotMarker | Template::ClusterSession => 40,
            Template::ConsensusModule => 28,
            Template::ClientSession => 12,
            Template::ServiceAck => 36,
            Template::ScheduleTimer | Template::Timer => 16,
            Template::CancelTimer => 8,
        }
    }

    /// The template's name as the vectors spell it.
    pub const fn name(self) -> &'static str {
        match self {
            Template::SessionMessage => "session-message",
            Template::SessionEvent => "session-event",
            Template::SessionConnect => "session-connect",
            Template::SessionClose => "session-close",
            Template::SessionKeepalive => "session-keepalive",
            Template::NewLeaderEvent => "new-leader-event",
            Template::TimerEvent => "timer-event",
            Template::SessionOpenEvent => "session-open-event",
            Template::SessionCloseEvent => "session-close-event",
            Template::ClusterAction => "cluster-action",
            Template::NewLeadershipTermEvent => "new-leadership-term-event",
            Template::MembershipChangeEvent => "membership-change-event",
            Template::CanvassPosition => "canvass-position",
            Template::RequestVote => "request-vote",
            Template::Vote => "vote",
            Template::NewLeadershipTerm => "new-leadership-term",
            Template::AppendPosition => "append-position",
            Template::CommitPosition => "commit-position",
            Template::CatchupPosition => "catchup-position",
            Template::StopCatchup => "stop-catchup",
            Template::FloorAnswer => "floor-answer",
            Template::SnapshotMarker => "snapshot-marker",
            Template::ClusterSession => "cluster-session",
            Template::ConsensusModule => "consensus-module",
            Template::ClientSession => "client-session",
            Template::ServiceAck => "service-ack",
            Template::ScheduleTimer => "schedule-timer",
            Template::CancelTimer => "cancel-timer",
            Template::Timer => "timer",
        }
    }
}

/// A session event's code (`spec/cluster.md`, "Session event").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum EventCode {
    /// The connect was accepted and the session is open.
    Ok = 0,
    /// The connect was refused; the detail says why.
    Error = 1,
    /// The member is not the leader; the detail lists the ingress endpoints.
    Redirect = 2,
    /// Reserved: Aeron's authentication, sent by no member of this version.
    AuthenticationRejected = 3,
    /// The session was closed; the detail is the reason.
    Closed = 4,
}

/// Why a session closed (`spec/cluster.md`, "Session close event").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum CloseReason {
    /// The client sent session close.
    ClientAction = 0,
    /// The service closed it; out of this version.
    ServiceAction = 1,
    /// The session timeout passed.
    Timeout = 2,
}

/// What a cluster action asks (`spec/cluster.md`, "Cluster action").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum ClusterAction {
    /// Suspend the ingress.
    Suspend = 0,
    /// Resume the ingress.
    Resume = 1,
    /// Take a snapshot.
    Snapshot = 2,
}

/// How the membership changed (`spec/cluster.md`, "Membership change event").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum ChangeType {
    /// A member joined.
    Join = 0,
    /// A member quit.
    Quit = 1,
}

/// A snapshot marker's place in the snapshot (`spec/cluster.md`, "Snapshot marker").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum SnapshotMark {
    /// The first message.
    Begin = 0,
    /// The first message of a section.
    Section = 1,
    /// The last message.
    End = 2,
}

/// The unit of the cluster's time: milliseconds, the one unit of this version.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum TimeUnit {
    /// Milliseconds since 1970-01-01T00:00:00Z.
    Millis = 0,
}

macro_rules! enumeration {
    ($type:ident, $($value:expr => $variant:ident),+ $(,)?) => {
        impl $type {
            /// The variant for a wire value, or `None` for one the table does not name.
            pub const fn from_code(code: i32) -> Option<$type> {
                match code {
                    $($value => Some($type::$variant),)+
                    _ => None,
                }
            }

            /// The wire value.
            pub const fn code(self) -> i32 {
                self as i32
            }
        }
    };
}

enumeration!(EventCode, 0 => Ok, 1 => Error, 2 => Redirect, 3 => AuthenticationRejected, 4 => Closed);
enumeration!(CloseReason, 0 => ClientAction, 1 => ServiceAction, 2 => Timeout);
enumeration!(ClusterAction, 0 => Suspend, 1 => Resume, 2 => Snapshot);
enumeration!(ChangeType, 0 => Join, 1 => Quit);
enumeration!(SnapshotMark, 0 => Begin, 1 => Section, 2 => End);
enumeration!(TimeUnit, 0 => Millis);

/// Why a message was refused: the checks of `spec/cluster.md`, "What a reader rejects",
/// and [`ClusterError::reason`] is the name the spec and the vectors use. A writer
/// reports [`ClusterError::TooShort`] for a buffer too small.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ClusterError {
    /// The message, or the buffer to write into, is shorter than the header or the
    /// block needs.
    TooShort {
        /// How many bytes there are.
        given: usize,
        /// How many are needed.
        needed: usize,
    },
    /// The schema id is not 1.
    Schema {
        /// The schema id found.
        found: u16,
    },
    /// The version is not 0, or a protocol version field's major is not 0.
    Version {
        /// The version found: the header's, or the field's value.
        found: i32,
    },
    /// The template id is not one this version names.
    Template {
        /// The template id found.
        found: u16,
    },
    /// The template is not one the stream carries.
    Stream {
        /// The template found.
        template: Template,
        /// The stream it arrived on.
        stream: Stream,
    },
    /// The block length is not the template's.
    BlockLength {
        /// The block length found.
        found: u16,
        /// The template's.
        expected: u16,
    },
    /// A variable field runs past the message, or bytes remain after the last field.
    Length {
        /// The bytes available after the field's length, or left over.
        available: usize,
        /// The length the field claims, or 0 for bytes left over.
        claimed: usize,
    },
    /// An enumeration holds a value its table does not name.
    Enum {
        /// The field's name.
        field: &'static str,
        /// The value found.
        found: i32,
    },
    /// An ASCII field holds a byte outside 0x20 to 0x7E.
    Ascii {
        /// The field's name.
        field: &'static str,
        /// The byte found.
        byte: u8,
    },
    /// A member id is below what its field allows.
    MemberId {
        /// The field's name.
        field: &'static str,
        /// The value found.
        found: i32,
    },
    /// A position is below what its field allows.
    Position {
        /// The field's name.
        field: &'static str,
        /// The value found.
        found: i64,
    },
    /// A term id is below −1.
    Term {
        /// The field's name.
        field: &'static str,
        /// The value found.
        found: i64,
    },
}

impl ClusterError {
    /// The reason's name in `spec/cluster.md`, "What a reader rejects".
    pub const fn reason(self) -> &'static str {
        match self {
            ClusterError::TooShort { .. } => "too-short",
            ClusterError::Schema { .. } => "schema",
            ClusterError::Version { .. } => "version",
            ClusterError::Template { .. } => "template",
            ClusterError::Stream { .. } => "stream",
            ClusterError::BlockLength { .. } => "block-length",
            ClusterError::Length { .. } => "length",
            ClusterError::Enum { .. } => "enum",
            ClusterError::Ascii { .. } => "ascii",
            ClusterError::MemberId { .. } => "member-id",
            ClusterError::Position { .. } => "position",
            ClusterError::Term { .. } => "term",
        }
    }
}

impl fmt::Display for ClusterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            ClusterError::TooShort { given, needed } => write!(
                f,
                "cluster message rejected (too-short): {given} bytes, {needed} needed; the \
                 message is truncated or the writer runs another Cavalry version; see {DOC}"
            ),
            ClusterError::Schema { found } => write!(
                f,
                "cluster message rejected (schema): schema id {found}, this reader knows \
                 {SCHEMA_ID}; the stream carries another protocol; see {DOC}"
            ),
            ClusterError::Version { found } => write!(
                f,
                "cluster message rejected (version): version {found}, this reader knows \
                 {HEADER_VERSION} in a message's header and the protocol versions of major \
                 {}; the writer runs another major of the cluster protocol, and members of \
                 two majors form no cluster: run every member at one major; see {DOC}",
                PROTOCOL_VERSION >> 16
            ),
            ClusterError::Template { found } => write!(
                f,
                "cluster message rejected (template): template {found} is not one of version \
                 {VERSION}; the writer runs another Cavalry version or a reserved message; see \
                 {DOC}"
            ),
            ClusterError::Stream { template, stream } => write!(
                f,
                "cluster message rejected (stream): {} on the {} stream, which does not carry \
                 it; the writer sent it to the wrong endpoint; see {DOC}",
                template.name(),
                stream.name()
            ),
            ClusterError::BlockLength { found, expected } => write!(
                f,
                "cluster message rejected (block-length): block length {found}, the template's \
                 is {expected}; the writer runs another Cavalry version; see {DOC}"
            ),
            ClusterError::Length { available, claimed } => write!(
                f,
                "cluster message rejected (length): a field of {claimed} bytes with {available} \
                 available, or {available} bytes left after the last field; the message is \
                 corrupt or the writer does not conform; see {DOC}"
            ),
            ClusterError::Enum { field, found } => write!(
                f,
                "cluster message rejected (enum): {field} is {found}, which this version does \
                 not name; the writer runs another Cavalry version; see {DOC}"
            ),
            ClusterError::Ascii { field, byte } => write!(
                f,
                "cluster message rejected (ascii): {field} holds the byte 0x{byte:02x}, outside \
                 printable ASCII; the writer does not conform; see {DOC}"
            ),
            ClusterError::MemberId { field, found } => write!(
                f,
                "cluster message rejected (member-id): {field} is {found}, below what the field \
                 allows; the writer does not conform; see {DOC}"
            ),
            ClusterError::Position { field, found } => write!(
                f,
                "cluster message rejected (position): {field} is {found}, below what the field \
                 allows; the writer does not conform; see {DOC}"
            ),
            ClusterError::Term { field, found } => write!(
                f,
                "cluster message rejected (term): {field} is {found}, below -1; the writer does \
                 not conform; see {DOC}"
            ),
        }
    }
}

impl core::error::Error for ClusterError {}

/// One message of `spec/cluster.md`, decoded from or to be written as a message of its
/// stream. Variable fields and the payload borrow the bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Message<'a> {
    /// Template 1: the session message header and the payload after it.
    SessionMessage {
        /// The term the message belongs to.
        leadership_term_id: i64,
        /// The session's id.
        cluster_session_id: i64,
        /// The cluster's time; 0 on the ingress stream.
        timestamp: i64,
        /// The service's message, the rest of the bytes.
        payload: &'a [u8],
    },
    /// Template 2.
    SessionEvent {
        /// The session's id, or −1 for none.
        cluster_session_id: i64,
        /// The connect's correlation id, or −1 for an event the client did not ask for.
        correlation_id: i64,
        /// The sender's term.
        leadership_term_id: i64,
        /// The leader's member id, or −1 for none.
        leader_member_id: i32,
        /// The code.
        code: EventCode,
        /// The cluster's protocol version, in semantic form, read whatever its major: a
        /// client that reads a major not its own reports it to its caller and sends
        /// nothing more.
        version: i32,
        /// The leader heartbeat timeout in nanoseconds.
        leader_heartbeat_timeout_ns: i64,
        /// Empty for ok, the reason for error and closed, the ingress endpoints for redirect.
        detail: &'a [u8],
    },
    /// Template 3.
    SessionConnect {
        /// The client's correlation id.
        correlation_id: i64,
        /// The egress stream id.
        response_stream_id: i32,
        /// The client's protocol version, in semantic form.
        version: i32,
        /// The channel the client subscribes to on the egress stream.
        response_channel: &'a [u8],
        /// Empty in this version.
        encoded_credentials: &'a [u8],
        /// Any text the client gives, empty allowed.
        client_info: &'a [u8],
    },
    /// Template 4.
    SessionClose {
        /// The term the client knows.
        leadership_term_id: i64,
        /// The session's id.
        cluster_session_id: i64,
    },
    /// Template 5.
    SessionKeepalive {
        /// The term the client knows.
        leadership_term_id: i64,
        /// The session's id.
        cluster_session_id: i64,
    },
    /// Template 6.
    NewLeaderEvent {
        /// The new term.
        leadership_term_id: i64,
        /// The session's id.
        cluster_session_id: i64,
        /// The new leader's member id.
        leader_member_id: i32,
        /// The ingress endpoints, `<id>=<host:port>` separated by `,`.
        ingress_endpoints: &'a [u8],
    },
    /// Template 20.
    TimerEvent {
        /// The term.
        leadership_term_id: i64,
        /// The timer's correlation id.
        correlation_id: i64,
        /// The cluster's time.
        timestamp: i64,
    },
    /// Template 21.
    SessionOpenEvent {
        /// The term.
        leadership_term_id: i64,
        /// The session connect's correlation id.
        correlation_id: i64,
        /// The id the leader gave the session.
        cluster_session_id: i64,
        /// The cluster's time.
        timestamp: i64,
        /// The client's egress stream id.
        response_stream_id: i32,
        /// The client's response channel.
        response_channel: &'a [u8],
        /// Empty in this version.
        encoded_principal: &'a [u8],
    },
    /// Template 22.
    SessionCloseEvent {
        /// The term.
        leadership_term_id: i64,
        /// The session's id.
        cluster_session_id: i64,
        /// The cluster's time.
        timestamp: i64,
        /// Why the session closed.
        close_reason: CloseReason,
    },
    /// Template 23.
    ClusterAction {
        /// The term.
        leadership_term_id: i64,
        /// The entry's position.
        log_position: i64,
        /// The cluster's time.
        timestamp: i64,
        /// The action.
        action: ClusterAction,
        /// 0 in this version.
        flags: i32,
    },
    /// Template 24.
    NewLeadershipTermEvent {
        /// The new term.
        leadership_term_id: i64,
        /// The term base log position.
        log_position: i64,
        /// The cluster's time.
        timestamp: i64,
        /// The same position.
        term_base_log_position: i64,
        /// The leader's member id.
        leader_member_id: i32,
        /// The session id of the leader's log publication.
        log_session_id: i32,
        /// Milliseconds.
        time_unit: TimeUnit,
        /// The service's version, 0 for none.
        app_version: i32,
    },
    /// Template 25.
    MembershipChangeEvent {
        /// The term.
        leadership_term_id: i64,
        /// The entry's position.
        log_position: i64,
        /// The cluster's time.
        timestamp: i64,
        /// The leader's member id.
        leader_member_id: i32,
        /// The members after the change.
        cluster_size: i32,
        /// Join or quit.
        change_type: ChangeType,
        /// The member that joined or quit.
        member_id: i32,
        /// The members string after the change.
        cluster_members: &'a [u8],
    },
    /// Template 50.
    CanvassPosition {
        /// The sender's log leadership term id: the highest term in its record of
        /// recorded terms (`spec/cluster.md`, "The log"), which is not the term of its
        /// last entry; −1 for none.
        log_leadership_term_id: i64,
        /// The sender's append position.
        log_position: i64,
        /// The sender's candidate term: the highest term it has voted in, proposed or
        /// followed, at least its log leadership term id; −1 for none.
        leadership_term_id: i64,
        /// The sender's member id.
        follower_member_id: i32,
        /// 0.
        protocol_version: i32,
    },
    /// Template 51.
    RequestVote {
        /// The candidate's log leadership term id, the highest term in its record, as
        /// canvass position's; −1 for none.
        log_leadership_term_id: i64,
        /// The candidate's append position.
        log_position: i64,
        /// The term the candidate proposes to lead.
        candidate_term_id: i64,
        /// The candidate's member id.
        candidate_member_id: i32,
        /// 0.
        protocol_version: i32,
    },
    /// Template 52.
    Vote {
        /// The request's candidate term id.
        candidate_term_id: i64,
        /// The voter's log leadership term id, the highest term in its record, as
        /// canvass position's; −1 for none.
        log_leadership_term_id: i64,
        /// The voter's append position.
        log_position: i64,
        /// The request's candidate member id.
        candidate_member_id: i32,
        /// The voter's member id.
        follower_member_id: i32,
        /// For the candidate, or against.
        vote: bool,
    },
    /// Template 53.
    NewLeadershipTerm {
        /// The highest term in the leader's record at or below the term the receiver
        /// reported ([`answered_term`]), −1 when the record holds none.
        log_leadership_term_id: i64,
        /// The lowest term in the leader's record above the log leadership term id, the
        /// leader's own when none lies between; −1 when the log leadership term id is
        /// the leader's own term ([`next_fields`]).
        next_leadership_term_id: i64,
        /// That term's base position, or −1.
        next_term_base_log_position: i64,
        /// That term's end position, or −1.
        next_log_position: i64,
        /// The leader's term.
        leadership_term_id: i64,
        /// The position at which the leader's term began.
        term_base_log_position: i64,
        /// The leader's append position.
        log_position: i64,
        /// The recording id of the leader's recording of the log, or −1.
        leader_recording_id: i64,
        /// The cluster's time.
        timestamp: i64,
        /// The leader's member id.
        leader_member_id: i32,
        /// The session id of the leader's log publication.
        log_session_id: i32,
        /// The service's version, 0 for none.
        app_version: i32,
        /// Whether the term is of the leader's first election since the leader
        /// started (`spec/cluster.md`, "New leadership term, template 53").
        is_startup: bool,
        /// The leader's commit position.
        commit_position: i64,
    },
    /// Template 54.
    AppendPosition {
        /// The sender's log leadership term id, the highest term in its record of
        /// recorded terms, as canvass position's; not the term of its last entry.
        leadership_term_id: i64,
        /// The follower's append position.
        log_position: i64,
        /// The follower's member id.
        follower_member_id: i32,
        /// Bit 0 catch-up, [`APPEND_POSITION_FLAG_CATCHUP`]; bit 1 floor, from
        /// version 3, [`APPEND_POSITION_FLAG_FLOOR`]; the other bits reserved.
        flags: u8,
    },
    /// Template 55.
    CommitPosition {
        /// The leader's term.
        leadership_term_id: i64,
        /// The commit position.
        log_position: i64,
        /// The leader's member id.
        leader_member_id: i32,
    },
    /// Template 56.
    CatchupPosition {
        /// The leader's term.
        leadership_term_id: i64,
        /// The position the follower wants the log from.
        log_position: i64,
        /// The follower's member id.
        follower_member_id: i32,
        /// The follower's `catchup` endpoint, `host:port`.
        catchup_endpoint: &'a [u8],
    },
    /// Template 57.
    StopCatchup {
        /// The leader's term.
        leadership_term_id: i64,
        /// The follower's member id.
        follower_member_id: i32,
    },
    /// Template 58, from version 3: the leader's answer to an append position with the
    /// floor flag (ADR 0163).
    FloorAnswer {
        /// The leader's term.
        leadership_term_id: i64,
        /// The leader's append position, read as it wrote the answer.
        log_position: i64,
        /// The leader's member id.
        leader_member_id: i32,
        /// The follower's member id, as the append position named it.
        follower_member_id: i32,
        /// The session id of the data frame the append position came in: the session
        /// of the follower's consensus publication to the leader.
        session_id: i32,
    },
    /// Template 100.
    SnapshotMarker {
        /// Whose snapshot: 1 the consensus module's.
        type_id: i64,
        /// The commit position the snapshot was taken at.
        log_position: i64,
        /// The term at that position.
        leadership_term_id: i64,
        /// The section's index, 0 for begin and end.
        index: i32,
        /// Begin, section or end.
        mark: SnapshotMark,
        /// Milliseconds.
        time_unit: TimeUnit,
        /// The service's version, 0 for none.
        app_version: i32,
    },
    /// Template 103.
    ClusterSession {
        /// The session's id.
        cluster_session_id: i64,
        /// The correlation id of the session connect that opened it.
        correlation_id: i64,
        /// The position at which the session's session open event begins.
        opened_log_position: i64,
        /// Written as [`NULL_VALUE`], as Aeron writes it; a reader ignores it.
        time_of_last_activity: i64,
        /// Written as [`CLOSE_REASON_NONE`]: a session in a snapshot is open. A reader
        /// ignores it.
        close_reason: i32,
        /// The client's egress stream id.
        response_stream_id: i32,
        /// The client's response channel.
        response_channel: &'a [u8],
    },
    /// Template 105.
    ConsensusModule {
        /// One more than the highest cluster session id of a session open event below
        /// the snapshot's log position, 0 for none: the log's, and not a leader's own
        /// next session id, which it moves when it accepts a connect, before that
        /// session open event is committed (`spec/cluster.md`, "Consensus module,
        /// template 105"; ADR 0129).
        next_session_id: i64,
        /// Aeron's, of a service's own messages, which no service sends here: written
        /// as 0, and a reader ignores it.
        next_service_session_id: i64,
        /// Aeron's, as the field before it: written as 0, and a reader ignores it.
        log_service_session_id: i64,
        /// Aeron's, as the two fields before it: written as 0, and a reader ignores it.
        pending_message_capacity: i32,
    },
    /// Template 102.
    ClientSession {
        /// The session's id.
        cluster_session_id: i64,
        /// The client's egress stream id.
        response_stream_id: i32,
        /// The client's response channel.
        response_channel: &'a [u8],
        /// Written with no bytes: this version has no authentication. A reader
        /// ignores it.
        encoded_principal: &'a [u8],
    },
    /// Template 33.
    ServiceAck {
        /// The log position of the service's snapshot.
        log_position: i64,
        /// The cluster's time of the cluster action that asked for the snapshot.
        timestamp: i64,
        /// Aeron's count of a service's acks: written as 0, and a reader ignores it.
        ack_id: i64,
        /// The id of the snapshot's recording in the catalog of the member's driver.
        relevant_id: i64,
        /// The service's id, [`SERVICE_ID`].
        service_id: i32,
    },
    /// Template 31.
    ScheduleTimer {
        /// The timer's correlation id.
        correlation_id: i64,
        /// The cluster's time at or after which the timer is due.
        deadline: i64,
    },
    /// Template 32.
    CancelTimer {
        /// The timer's correlation id.
        correlation_id: i64,
    },
    /// Template 104.
    Timer {
        /// The timer's correlation id.
        correlation_id: i64,
        /// The cluster's time at or after which the timer is due.
        deadline: i64,
    },
}

/// What a cluster session's `close reason` holds in a snapshot, where every session
/// is open: the null of an enumeration of an `i32`, −2147483648, which Aeron writes
/// there (`spec/cluster.md`, "Cluster session, template 103").
pub const CLOSE_REASON_NONE: i32 = i32::MIN;

/// The catch-up bit of an append position's flags: the follower is in follower
/// catch-up and on the live log, its append position at or past the position its live
/// image joined at, so its leader may stop its catch-up replay (`spec/cluster.md`,
/// "Append position, template 54").
pub const APPEND_POSITION_FLAG_CATCHUP: u8 = 0x01;

/// The floor bit of an append position's flags, from version 3: the follower holds a
/// vote floor and has taken no floor answer for the term it follows, in this run, and
/// asks its leader for one
/// (`spec/cluster.md`, "Append position, template 54", "The floor answer"; ADR 0163).
/// A reader of an earlier version ignores it, as it ignores every reserved bit.
pub const APPEND_POSITION_FLAG_FLOOR: u8 = 0x02;

/// A reader of little-endian fields from a message, every read bounds-checked.
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, length: usize) -> Result<&'a [u8], ClusterError> {
        let end = self.at.checked_add(length).ok_or(ClusterError::Length {
            available: self.bytes.len().saturating_sub(self.at),
            claimed: length,
        })?;
        let slice = self.bytes.get(self.at..end).ok_or(ClusterError::Length {
            available: self.bytes.len().saturating_sub(self.at),
            claimed: length,
        })?;
        self.at = end;
        Ok(slice)
    }

    fn i64(&mut self) -> Result<i64, ClusterError> {
        let bytes = self.take(8)?;
        let mut array = [0u8; 8];
        array.copy_from_slice(bytes);
        Ok(i64::from_le_bytes(array))
    }

    fn i32(&mut self) -> Result<i32, ClusterError> {
        let bytes = self.take(4)?;
        let mut array = [0u8; 4];
        array.copy_from_slice(bytes);
        Ok(i32::from_le_bytes(array))
    }

    fn u8(&mut self) -> Result<u8, ClusterError> {
        let bytes = self.take(1)?;
        Ok(bytes.first().copied().unwrap_or(0))
    }

    /// A variable field: a u32 length and its bytes.
    fn variable(&mut self) -> Result<&'a [u8], ClusterError> {
        let bytes = self.take(4)?;
        let mut array = [0u8; 4];
        array.copy_from_slice(bytes);
        let length = u32::from_le_bytes(array) as usize;
        self.take(length)
    }

    fn rest(&mut self) -> &'a [u8] {
        let rest = self.bytes.get(self.at..).unwrap_or(&[]);
        self.at = self.bytes.len();
        rest
    }

    fn done(&self) -> Result<(), ClusterError> {
        let left = self.bytes.len().saturating_sub(self.at);
        if left == 0 {
            Ok(())
        } else {
            Err(ClusterError::Length {
                available: left,
                claimed: 0,
            })
        }
    }
}

/// A writer of little-endian fields into a buffer, every write bounds-checked.
struct Writer<'a> {
    buffer: &'a mut [u8],
    at: usize,
    needed: usize,
}

impl Writer<'_> {
    fn put(&mut self, bytes: &[u8]) -> Result<(), ClusterError> {
        let end = self.at + bytes.len();
        match self.buffer.get_mut(self.at..end) {
            Some(slot) => {
                slot.copy_from_slice(bytes);
                self.at = end;
                Ok(())
            }
            None => Err(ClusterError::TooShort {
                given: self.buffer.len(),
                needed: self.needed,
            }),
        }
    }

    fn i64(&mut self, value: i64) -> Result<(), ClusterError> {
        self.put(&value.to_le_bytes())
    }

    fn i32(&mut self, value: i32) -> Result<(), ClusterError> {
        self.put(&value.to_le_bytes())
    }

    fn u8(&mut self, value: u8) -> Result<(), ClusterError> {
        self.put(&[value])
    }

    fn variable(&mut self, bytes: &[u8]) -> Result<(), ClusterError> {
        let length = u32::try_from(bytes.len()).map_err(|_| ClusterError::Length {
            available: u32::MAX as usize,
            claimed: bytes.len(),
        })?;
        self.put(&length.to_le_bytes())?;
        self.put(bytes)
    }
}

fn ascii(field: &'static str, bytes: &[u8]) -> Result<(), ClusterError> {
    match bytes.iter().find(|&&byte| !(0x20..=0x7E).contains(&byte)) {
        Some(&byte) => Err(ClusterError::Ascii { field, byte }),
        None => Ok(()),
    }
}

fn member_id(field: &'static str, found: i32, null_allowed: bool) -> Result<(), ClusterError> {
    let least = if null_allowed { -1 } else { 0 };
    if found < least {
        Err(ClusterError::MemberId { field, found })
    } else {
        Ok(())
    }
}

fn position(field: &'static str, found: i64, null_allowed: bool) -> Result<(), ClusterError> {
    let least = if null_allowed { NULL_VALUE } else { 0 };
    if found < least {
        Err(ClusterError::Position { field, found })
    } else {
        Ok(())
    }
}

fn term(field: &'static str, found: i64) -> Result<(), ClusterError> {
    if found < NULL_VALUE {
        Err(ClusterError::Term { field, found })
    } else {
        Ok(())
    }
}

fn protocol_version(found: i32) -> Result<(), ClusterError> {
    // The major is the value shifted right by 16 bits, arithmetic, so a negative value
    // has a negative major and is rejected (spec/cluster.md, "Encoding").
    if found >> 16 != 0 {
        Err(ClusterError::Version { found })
    } else {
        Ok(())
    }
}

fn bool_field(field: &'static str, found: i32) -> Result<bool, ClusterError> {
    match found {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(ClusterError::Enum { field, found }),
    }
}

macro_rules! enum_field {
    ($type:ident, $field:literal, $found:expr) => {
        $type::from_code($found).ok_or(ClusterError::Enum {
            field: $field,
            found: $found,
        })
    };
}

impl<'a> Message<'a> {
    /// The template.
    pub const fn template(&self) -> Template {
        match self {
            Message::SessionMessage { .. } => Template::SessionMessage,
            Message::SessionEvent { .. } => Template::SessionEvent,
            Message::SessionConnect { .. } => Template::SessionConnect,
            Message::SessionClose { .. } => Template::SessionClose,
            Message::SessionKeepalive { .. } => Template::SessionKeepalive,
            Message::NewLeaderEvent { .. } => Template::NewLeaderEvent,
            Message::TimerEvent { .. } => Template::TimerEvent,
            Message::SessionOpenEvent { .. } => Template::SessionOpenEvent,
            Message::SessionCloseEvent { .. } => Template::SessionCloseEvent,
            Message::ClusterAction { .. } => Template::ClusterAction,
            Message::NewLeadershipTermEvent { .. } => Template::NewLeadershipTermEvent,
            Message::MembershipChangeEvent { .. } => Template::MembershipChangeEvent,
            Message::CanvassPosition { .. } => Template::CanvassPosition,
            Message::RequestVote { .. } => Template::RequestVote,
            Message::Vote { .. } => Template::Vote,
            Message::NewLeadershipTerm { .. } => Template::NewLeadershipTerm,
            Message::AppendPosition { .. } => Template::AppendPosition,
            Message::CommitPosition { .. } => Template::CommitPosition,
            Message::CatchupPosition { .. } => Template::CatchupPosition,
            Message::StopCatchup { .. } => Template::StopCatchup,
            Message::FloorAnswer { .. } => Template::FloorAnswer,
            Message::SnapshotMarker { .. } => Template::SnapshotMarker,
            Message::ClusterSession { .. } => Template::ClusterSession,
            Message::ConsensusModule { .. } => Template::ConsensusModule,
            Message::ClientSession { .. } => Template::ClientSession,
            Message::ServiceAck { .. } => Template::ServiceAck,
            Message::ScheduleTimer { .. } => Template::ScheduleTimer,
            Message::CancelTimer { .. } => Template::CancelTimer,
            Message::Timer { .. } => Template::Timer,
        }
    }

    /// Decodes one message of `stream`, running the spec's checks in the spec's order
    /// (`spec/cluster.md`, "What a reader rejects"): the header's length, schema id,
    /// version and template; the stream; the block length; every variable field's
    /// length and the bytes left over; a consensus message's protocol version field's
    /// major, a session connect's or a session event's version read whatever it is;
    /// the enumerations; the ASCII
    /// fields; the member ids; the positions; the term ids.
    pub fn parse(stream: Stream, bytes: &'a [u8]) -> Result<Self, ClusterError> {
        if bytes.len() < HEADER_LENGTH {
            return Err(ClusterError::TooShort {
                given: bytes.len(),
                needed: HEADER_LENGTH,
            });
        }
        let header = bytes.get(..HEADER_LENGTH).unwrap_or(&[]);
        let field = |at: usize| -> u16 {
            let mut array = [0u8; 2];
            array.copy_from_slice(header.get(at..at + 2).unwrap_or(&[0, 0]));
            u16::from_le_bytes(array)
        };
        let (block_length, template_id, schema_id, version) =
            (field(0), field(2), field(4), field(6));
        let needed = HEADER_LENGTH + block_length as usize;
        if bytes.len() < needed {
            return Err(ClusterError::TooShort {
                given: bytes.len(),
                needed,
            });
        }
        if schema_id != SCHEMA_ID {
            return Err(ClusterError::Schema { found: schema_id });
        }
        if version != HEADER_VERSION {
            return Err(ClusterError::Version {
                found: i32::from(version),
            });
        }
        let template =
            Template::from_id(template_id).ok_or(ClusterError::Template { found: template_id })?;
        if !stream.carries(template) {
            return Err(ClusterError::Stream { template, stream });
        }
        if block_length != template.block_length() {
            return Err(ClusterError::BlockLength {
                found: block_length,
                expected: template.block_length(),
            });
        }
        let mut reader = Reader {
            bytes,
            at: HEADER_LENGTH,
        };
        let message = match template {
            Template::SessionMessage => {
                let leadership_term_id = reader.i64()?;
                let cluster_session_id = reader.i64()?;
                let timestamp = reader.i64()?;
                let payload = reader.rest();
                term("leadership term id", leadership_term_id)?;
                Message::SessionMessage {
                    leadership_term_id,
                    cluster_session_id,
                    timestamp,
                    payload,
                }
            }
            Template::SessionEvent => {
                let cluster_session_id = reader.i64()?;
                let correlation_id = reader.i64()?;
                let leadership_term_id = reader.i64()?;
                let leader_member_id = reader.i32()?;
                let code = reader.i32()?;
                let version = reader.i32()?;
                let leader_heartbeat_timeout_ns = reader.i64()?;
                let detail = reader.variable()?;
                reader.done()?;
                // Any major is read here: a client that reads one not its own reports the
                // cluster's version to its caller (spec/cluster.md, "Sessions").
                let code = enum_field!(EventCode, "code", code)?;
                ascii("detail", detail)?;
                member_id("leader member id", leader_member_id, true)?;
                term("leadership term id", leadership_term_id)?;
                Message::SessionEvent {
                    cluster_session_id,
                    correlation_id,
                    leadership_term_id,
                    leader_member_id,
                    code,
                    version,
                    leader_heartbeat_timeout_ns,
                    detail,
                }
            }
            Template::SessionConnect => {
                let correlation_id = reader.i64()?;
                let response_stream_id = reader.i32()?;
                let version = reader.i32()?;
                let response_channel = reader.variable()?;
                let encoded_credentials = reader.variable()?;
                let client_info = reader.variable()?;
                reader.done()?;
                // Any major is read here: the leader refuses one not its own with
                // `invalid client version` (spec/cluster.md, "Sessions").
                ascii("response channel", response_channel)?;
                ascii("client info", client_info)?;
                Message::SessionConnect {
                    correlation_id,
                    response_stream_id,
                    version,
                    response_channel,
                    encoded_credentials,
                    client_info,
                }
            }
            Template::SessionClose | Template::SessionKeepalive => {
                let leadership_term_id = reader.i64()?;
                let cluster_session_id = reader.i64()?;
                reader.done()?;
                term("leadership term id", leadership_term_id)?;
                if template == Template::SessionClose {
                    Message::SessionClose {
                        leadership_term_id,
                        cluster_session_id,
                    }
                } else {
                    Message::SessionKeepalive {
                        leadership_term_id,
                        cluster_session_id,
                    }
                }
            }
            Template::NewLeaderEvent => {
                let leadership_term_id = reader.i64()?;
                let cluster_session_id = reader.i64()?;
                let leader_member_id = reader.i32()?;
                let ingress_endpoints = reader.variable()?;
                reader.done()?;
                ascii("ingress endpoints", ingress_endpoints)?;
                member_id("leader member id", leader_member_id, false)?;
                term("leadership term id", leadership_term_id)?;
                Message::NewLeaderEvent {
                    leadership_term_id,
                    cluster_session_id,
                    leader_member_id,
                    ingress_endpoints,
                }
            }
            Template::TimerEvent => {
                let leadership_term_id = reader.i64()?;
                let correlation_id = reader.i64()?;
                let timestamp = reader.i64()?;
                reader.done()?;
                term("leadership term id", leadership_term_id)?;
                Message::TimerEvent {
                    leadership_term_id,
                    correlation_id,
                    timestamp,
                }
            }
            Template::SessionOpenEvent => {
                let leadership_term_id = reader.i64()?;
                let correlation_id = reader.i64()?;
                let cluster_session_id = reader.i64()?;
                let timestamp = reader.i64()?;
                let response_stream_id = reader.i32()?;
                let response_channel = reader.variable()?;
                let encoded_principal = reader.variable()?;
                reader.done()?;
                ascii("response channel", response_channel)?;
                term("leadership term id", leadership_term_id)?;
                Message::SessionOpenEvent {
                    leadership_term_id,
                    correlation_id,
                    cluster_session_id,
                    timestamp,
                    response_stream_id,
                    response_channel,
                    encoded_principal,
                }
            }
            Template::SessionCloseEvent => {
                let leadership_term_id = reader.i64()?;
                let cluster_session_id = reader.i64()?;
                let timestamp = reader.i64()?;
                let close_reason = reader.i32()?;
                reader.done()?;
                let close_reason = enum_field!(CloseReason, "close reason", close_reason)?;
                term("leadership term id", leadership_term_id)?;
                Message::SessionCloseEvent {
                    leadership_term_id,
                    cluster_session_id,
                    timestamp,
                    close_reason,
                }
            }
            Template::ClusterAction => {
                let leadership_term_id = reader.i64()?;
                let log_position = reader.i64()?;
                let timestamp = reader.i64()?;
                let action = reader.i32()?;
                let flags = reader.i32()?;
                reader.done()?;
                let action = enum_field!(ClusterAction, "action", action)?;
                position("log position", log_position, false)?;
                term("leadership term id", leadership_term_id)?;
                Message::ClusterAction {
                    leadership_term_id,
                    log_position,
                    timestamp,
                    action,
                    flags,
                }
            }
            Template::NewLeadershipTermEvent => {
                let leadership_term_id = reader.i64()?;
                let log_position = reader.i64()?;
                let timestamp = reader.i64()?;
                let term_base_log_position = reader.i64()?;
                let leader_member_id = reader.i32()?;
                let log_session_id = reader.i32()?;
                let time_unit = reader.i32()?;
                let app_version = reader.i32()?;
                reader.done()?;
                let time_unit = enum_field!(TimeUnit, "time unit", time_unit)?;
                member_id("leader member id", leader_member_id, false)?;
                position("log position", log_position, false)?;
                position("term base log position", term_base_log_position, false)?;
                term("leadership term id", leadership_term_id)?;
                Message::NewLeadershipTermEvent {
                    leadership_term_id,
                    log_position,
                    timestamp,
                    term_base_log_position,
                    leader_member_id,
                    log_session_id,
                    time_unit,
                    app_version,
                }
            }
            Template::MembershipChangeEvent => {
                let leadership_term_id = reader.i64()?;
                let log_position = reader.i64()?;
                let timestamp = reader.i64()?;
                let leader_member_id = reader.i32()?;
                let cluster_size = reader.i32()?;
                let change_type = reader.i32()?;
                let member = reader.i32()?;
                let cluster_members = reader.variable()?;
                reader.done()?;
                let change_type = enum_field!(ChangeType, "change type", change_type)?;
                ascii("cluster members", cluster_members)?;
                member_id("leader member id", leader_member_id, false)?;
                member_id("member id", member, false)?;
                position("log position", log_position, false)?;
                term("leadership term id", leadership_term_id)?;
                Message::MembershipChangeEvent {
                    leadership_term_id,
                    log_position,
                    timestamp,
                    leader_member_id,
                    cluster_size,
                    change_type,
                    member_id: member,
                    cluster_members,
                }
            }
            Template::CanvassPosition => {
                let log_leadership_term_id = reader.i64()?;
                let log_position = reader.i64()?;
                let leadership_term_id = reader.i64()?;
                let follower_member_id = reader.i32()?;
                let protocol = reader.i32()?;
                reader.done()?;
                protocol_version(protocol)?;
                member_id("follower member id", follower_member_id, false)?;
                position("log position", log_position, false)?;
                term("log leadership term id", log_leadership_term_id)?;
                term("leadership term id", leadership_term_id)?;
                Message::CanvassPosition {
                    log_leadership_term_id,
                    log_position,
                    leadership_term_id,
                    follower_member_id,
                    protocol_version: protocol,
                }
            }
            Template::RequestVote => {
                let log_leadership_term_id = reader.i64()?;
                let log_position = reader.i64()?;
                let candidate_term_id = reader.i64()?;
                let candidate_member_id = reader.i32()?;
                let protocol = reader.i32()?;
                reader.done()?;
                protocol_version(protocol)?;
                member_id("candidate member id", candidate_member_id, false)?;
                position("log position", log_position, false)?;
                term("log leadership term id", log_leadership_term_id)?;
                term("candidate term id", candidate_term_id)?;
                Message::RequestVote {
                    log_leadership_term_id,
                    log_position,
                    candidate_term_id,
                    candidate_member_id,
                    protocol_version: protocol,
                }
            }
            Template::Vote => {
                let candidate_term_id = reader.i64()?;
                let log_leadership_term_id = reader.i64()?;
                let log_position = reader.i64()?;
                let candidate_member_id = reader.i32()?;
                let follower_member_id = reader.i32()?;
                let vote = reader.i32()?;
                reader.done()?;
                let vote = bool_field("vote", vote)?;
                member_id("candidate member id", candidate_member_id, false)?;
                member_id("follower member id", follower_member_id, false)?;
                position("log position", log_position, false)?;
                term("candidate term id", candidate_term_id)?;
                term("log leadership term id", log_leadership_term_id)?;
                Message::Vote {
                    candidate_term_id,
                    log_leadership_term_id,
                    log_position,
                    candidate_member_id,
                    follower_member_id,
                    vote,
                }
            }
            Template::NewLeadershipTerm => {
                let log_leadership_term_id = reader.i64()?;
                let next_leadership_term_id = reader.i64()?;
                let next_term_base_log_position = reader.i64()?;
                let next_log_position = reader.i64()?;
                let leadership_term_id = reader.i64()?;
                let term_base_log_position = reader.i64()?;
                let log_position = reader.i64()?;
                let leader_recording_id = reader.i64()?;
                let timestamp = reader.i64()?;
                let leader_member_id = reader.i32()?;
                let log_session_id = reader.i32()?;
                let app_version = reader.i32()?;
                let is_startup = reader.i32()?;
                let commit_position = reader.i64()?;
                reader.done()?;
                let is_startup = bool_field("is startup", is_startup)?;
                member_id("leader member id", leader_member_id, false)?;
                position(
                    "next term base log position",
                    next_term_base_log_position,
                    true,
                )?;
                position("next log position", next_log_position, true)?;
                position("term base log position", term_base_log_position, false)?;
                position("log position", log_position, false)?;
                position("commit position", commit_position, false)?;
                term("log leadership term id", log_leadership_term_id)?;
                term("next leadership term id", next_leadership_term_id)?;
                term("leadership term id", leadership_term_id)?;
                Message::NewLeadershipTerm {
                    log_leadership_term_id,
                    next_leadership_term_id,
                    next_term_base_log_position,
                    next_log_position,
                    leadership_term_id,
                    term_base_log_position,
                    log_position,
                    leader_recording_id,
                    timestamp,
                    leader_member_id,
                    log_session_id,
                    app_version,
                    is_startup,
                    commit_position,
                }
            }
            Template::AppendPosition => {
                let leadership_term_id = reader.i64()?;
                let log_position = reader.i64()?;
                let follower_member_id = reader.i32()?;
                let flags = reader.u8()?;
                reader.done()?;
                member_id("follower member id", follower_member_id, false)?;
                position("log position", log_position, false)?;
                term("leadership term id", leadership_term_id)?;
                Message::AppendPosition {
                    leadership_term_id,
                    log_position,
                    follower_member_id,
                    flags,
                }
            }
            Template::CommitPosition => {
                let leadership_term_id = reader.i64()?;
                let log_position = reader.i64()?;
                let leader_member_id = reader.i32()?;
                reader.done()?;
                member_id("leader member id", leader_member_id, false)?;
                position("log position", log_position, false)?;
                term("leadership term id", leadership_term_id)?;
                Message::CommitPosition {
                    leadership_term_id,
                    log_position,
                    leader_member_id,
                }
            }
            Template::CatchupPosition => {
                let leadership_term_id = reader.i64()?;
                let log_position = reader.i64()?;
                let follower_member_id = reader.i32()?;
                let catchup_endpoint = reader.variable()?;
                reader.done()?;
                ascii("catchup endpoint", catchup_endpoint)?;
                member_id("follower member id", follower_member_id, false)?;
                position("log position", log_position, false)?;
                term("leadership term id", leadership_term_id)?;
                Message::CatchupPosition {
                    leadership_term_id,
                    log_position,
                    follower_member_id,
                    catchup_endpoint,
                }
            }
            Template::StopCatchup => {
                let leadership_term_id = reader.i64()?;
                let follower_member_id = reader.i32()?;
                reader.done()?;
                member_id("follower member id", follower_member_id, false)?;
                term("leadership term id", leadership_term_id)?;
                Message::StopCatchup {
                    leadership_term_id,
                    follower_member_id,
                }
            }
            Template::FloorAnswer => {
                let leadership_term_id = reader.i64()?;
                let log_position = reader.i64()?;
                let leader_member_id = reader.i32()?;
                let follower_member_id = reader.i32()?;
                let session_id = reader.i32()?;
                reader.done()?;
                member_id("leader member id", leader_member_id, false)?;
                member_id("follower member id", follower_member_id, false)?;
                position("log position", log_position, false)?;
                term("leadership term id", leadership_term_id)?;
                Message::FloorAnswer {
                    leadership_term_id,
                    log_position,
                    leader_member_id,
                    follower_member_id,
                    session_id,
                }
            }
            Template::SnapshotMarker => {
                let type_id = reader.i64()?;
                let log_position = reader.i64()?;
                let leadership_term_id = reader.i64()?;
                let index = reader.i32()?;
                let mark = reader.i32()?;
                let time_unit = reader.i32()?;
                let app_version = reader.i32()?;
                reader.done()?;
                let mark = enum_field!(SnapshotMark, "mark", mark)?;
                let time_unit = enum_field!(TimeUnit, "time unit", time_unit)?;
                position("log position", log_position, false)?;
                term("leadership term id", leadership_term_id)?;
                Message::SnapshotMarker {
                    type_id,
                    log_position,
                    leadership_term_id,
                    index,
                    mark,
                    time_unit,
                    app_version,
                }
            }
            Template::ClusterSession => {
                let cluster_session_id = reader.i64()?;
                let correlation_id = reader.i64()?;
                let opened_log_position = reader.i64()?;
                let time_of_last_activity = reader.i64()?;
                let close_reason = reader.i32()?;
                let response_stream_id = reader.i32()?;
                let response_channel = reader.variable()?;
                reader.done()?;
                ascii("response channel", response_channel)?;
                position("opened log position", opened_log_position, false)?;
                Message::ClusterSession {
                    cluster_session_id,
                    correlation_id,
                    opened_log_position,
                    time_of_last_activity,
                    close_reason,
                    response_stream_id,
                    response_channel,
                }
            }
            Template::ConsensusModule => {
                let next_session_id = reader.i64()?;
                let next_service_session_id = reader.i64()?;
                let log_service_session_id = reader.i64()?;
                let pending_message_capacity = reader.i32()?;
                reader.done()?;
                Message::ConsensusModule {
                    next_session_id,
                    next_service_session_id,
                    log_service_session_id,
                    pending_message_capacity,
                }
            }
            Template::ClientSession => {
                let cluster_session_id = reader.i64()?;
                let response_stream_id = reader.i32()?;
                let response_channel = reader.variable()?;
                let encoded_principal = reader.variable()?;
                reader.done()?;
                ascii("response channel", response_channel)?;
                Message::ClientSession {
                    cluster_session_id,
                    response_stream_id,
                    response_channel,
                    encoded_principal,
                }
            }
            Template::ServiceAck => {
                let log_position = reader.i64()?;
                let timestamp = reader.i64()?;
                let ack_id = reader.i64()?;
                let relevant_id = reader.i64()?;
                let service_id = reader.i32()?;
                reader.done()?;
                position("log position", log_position, false)?;
                Message::ServiceAck {
                    log_position,
                    timestamp,
                    ack_id,
                    relevant_id,
                    service_id,
                }
            }
            Template::ScheduleTimer => {
                let correlation_id = reader.i64()?;
                let deadline = reader.i64()?;
                reader.done()?;
                Message::ScheduleTimer {
                    correlation_id,
                    deadline,
                }
            }
            Template::CancelTimer => {
                let correlation_id = reader.i64()?;
                reader.done()?;
                Message::CancelTimer { correlation_id }
            }
            Template::Timer => {
                let correlation_id = reader.i64()?;
                let deadline = reader.i64()?;
                reader.done()?;
                Message::Timer {
                    correlation_id,
                    deadline,
                }
            }
        };
        Ok(message)
    }

    /// The message's length in bytes: the header, the block and the variable fields or
    /// the payload.
    pub fn encoded_length(&self) -> usize {
        let block = HEADER_LENGTH + self.template().block_length() as usize;
        let variable: usize = match *self {
            Message::SessionMessage { payload, .. } => payload.len(),
            Message::SessionEvent { detail, .. } => 4 + detail.len(),
            Message::SessionConnect {
                response_channel,
                encoded_credentials,
                client_info,
                ..
            } => 12 + response_channel.len() + encoded_credentials.len() + client_info.len(),
            Message::NewLeaderEvent {
                ingress_endpoints, ..
            } => 4 + ingress_endpoints.len(),
            Message::SessionOpenEvent {
                response_channel,
                encoded_principal,
                ..
            } => 8 + response_channel.len() + encoded_principal.len(),
            Message::MembershipChangeEvent {
                cluster_members, ..
            } => 4 + cluster_members.len(),
            Message::CatchupPosition {
                catchup_endpoint, ..
            } => 4 + catchup_endpoint.len(),
            Message::ClusterSession {
                response_channel, ..
            } => 4 + response_channel.len(),
            Message::ClientSession {
                response_channel,
                encoded_principal,
                ..
            } => 8 + response_channel.len() + encoded_principal.len(),
            _ => 0,
        };
        block + variable
    }

    /// Writes the message at the start of `buffer` and returns its length, or
    /// [`ClusterError::TooShort`] when the buffer is shorter than
    /// [`Message::encoded_length`]; nothing else fails, since a message built in Rust
    /// holds values the spec allows except where its field is a plain integer the
    /// reader checks on the way back in.
    pub fn write(&self, buffer: &mut [u8]) -> Result<usize, ClusterError> {
        let needed = self.encoded_length();
        if buffer.len() < needed {
            return Err(ClusterError::TooShort {
                given: buffer.len(),
                needed,
            });
        }
        let template = self.template();
        let mut writer = Writer {
            buffer,
            at: 0,
            needed,
        };
        writer.put(&template.block_length().to_le_bytes())?;
        writer.put(&template.id().to_le_bytes())?;
        writer.put(&SCHEMA_ID.to_le_bytes())?;
        writer.put(&HEADER_VERSION.to_le_bytes())?;
        match *self {
            Message::SessionMessage {
                leadership_term_id,
                cluster_session_id,
                timestamp,
                payload,
            } => {
                writer.i64(leadership_term_id)?;
                writer.i64(cluster_session_id)?;
                writer.i64(timestamp)?;
                writer.put(payload)?;
            }
            Message::SessionEvent {
                cluster_session_id,
                correlation_id,
                leadership_term_id,
                leader_member_id,
                code,
                version,
                leader_heartbeat_timeout_ns,
                detail,
            } => {
                writer.i64(cluster_session_id)?;
                writer.i64(correlation_id)?;
                writer.i64(leadership_term_id)?;
                writer.i32(leader_member_id)?;
                writer.i32(code.code())?;
                writer.i32(version)?;
                writer.i64(leader_heartbeat_timeout_ns)?;
                writer.variable(detail)?;
            }
            Message::SessionConnect {
                correlation_id,
                response_stream_id,
                version,
                response_channel,
                encoded_credentials,
                client_info,
            } => {
                writer.i64(correlation_id)?;
                writer.i32(response_stream_id)?;
                writer.i32(version)?;
                writer.variable(response_channel)?;
                writer.variable(encoded_credentials)?;
                writer.variable(client_info)?;
            }
            Message::SessionClose {
                leadership_term_id,
                cluster_session_id,
            }
            | Message::SessionKeepalive {
                leadership_term_id,
                cluster_session_id,
            } => {
                writer.i64(leadership_term_id)?;
                writer.i64(cluster_session_id)?;
            }
            Message::NewLeaderEvent {
                leadership_term_id,
                cluster_session_id,
                leader_member_id,
                ingress_endpoints,
            } => {
                writer.i64(leadership_term_id)?;
                writer.i64(cluster_session_id)?;
                writer.i32(leader_member_id)?;
                writer.variable(ingress_endpoints)?;
            }
            Message::TimerEvent {
                leadership_term_id,
                correlation_id,
                timestamp,
            } => {
                writer.i64(leadership_term_id)?;
                writer.i64(correlation_id)?;
                writer.i64(timestamp)?;
            }
            Message::SessionOpenEvent {
                leadership_term_id,
                correlation_id,
                cluster_session_id,
                timestamp,
                response_stream_id,
                response_channel,
                encoded_principal,
            } => {
                writer.i64(leadership_term_id)?;
                writer.i64(correlation_id)?;
                writer.i64(cluster_session_id)?;
                writer.i64(timestamp)?;
                writer.i32(response_stream_id)?;
                writer.variable(response_channel)?;
                writer.variable(encoded_principal)?;
            }
            Message::SessionCloseEvent {
                leadership_term_id,
                cluster_session_id,
                timestamp,
                close_reason,
            } => {
                writer.i64(leadership_term_id)?;
                writer.i64(cluster_session_id)?;
                writer.i64(timestamp)?;
                writer.i32(close_reason.code())?;
            }
            Message::ClusterAction {
                leadership_term_id,
                log_position,
                timestamp,
                action,
                flags,
            } => {
                writer.i64(leadership_term_id)?;
                writer.i64(log_position)?;
                writer.i64(timestamp)?;
                writer.i32(action.code())?;
                writer.i32(flags)?;
            }
            Message::NewLeadershipTermEvent {
                leadership_term_id,
                log_position,
                timestamp,
                term_base_log_position,
                leader_member_id,
                log_session_id,
                time_unit,
                app_version,
            } => {
                writer.i64(leadership_term_id)?;
                writer.i64(log_position)?;
                writer.i64(timestamp)?;
                writer.i64(term_base_log_position)?;
                writer.i32(leader_member_id)?;
                writer.i32(log_session_id)?;
                writer.i32(time_unit.code())?;
                writer.i32(app_version)?;
            }
            Message::MembershipChangeEvent {
                leadership_term_id,
                log_position,
                timestamp,
                leader_member_id,
                cluster_size,
                change_type,
                member_id,
                cluster_members,
            } => {
                writer.i64(leadership_term_id)?;
                writer.i64(log_position)?;
                writer.i64(timestamp)?;
                writer.i32(leader_member_id)?;
                writer.i32(cluster_size)?;
                writer.i32(change_type.code())?;
                writer.i32(member_id)?;
                writer.variable(cluster_members)?;
            }
            Message::CanvassPosition {
                log_leadership_term_id,
                log_position,
                leadership_term_id,
                follower_member_id,
                protocol_version,
            } => {
                writer.i64(log_leadership_term_id)?;
                writer.i64(log_position)?;
                writer.i64(leadership_term_id)?;
                writer.i32(follower_member_id)?;
                writer.i32(protocol_version)?;
            }
            Message::RequestVote {
                log_leadership_term_id,
                log_position,
                candidate_term_id,
                candidate_member_id,
                protocol_version,
            } => {
                writer.i64(log_leadership_term_id)?;
                writer.i64(log_position)?;
                writer.i64(candidate_term_id)?;
                writer.i32(candidate_member_id)?;
                writer.i32(protocol_version)?;
            }
            Message::Vote {
                candidate_term_id,
                log_leadership_term_id,
                log_position,
                candidate_member_id,
                follower_member_id,
                vote,
            } => {
                writer.i64(candidate_term_id)?;
                writer.i64(log_leadership_term_id)?;
                writer.i64(log_position)?;
                writer.i32(candidate_member_id)?;
                writer.i32(follower_member_id)?;
                writer.i32(i32::from(vote))?;
            }
            Message::NewLeadershipTerm {
                log_leadership_term_id,
                next_leadership_term_id,
                next_term_base_log_position,
                next_log_position,
                leadership_term_id,
                term_base_log_position,
                log_position,
                leader_recording_id,
                timestamp,
                leader_member_id,
                log_session_id,
                app_version,
                is_startup,
                commit_position,
            } => {
                writer.i64(log_leadership_term_id)?;
                writer.i64(next_leadership_term_id)?;
                writer.i64(next_term_base_log_position)?;
                writer.i64(next_log_position)?;
                writer.i64(leadership_term_id)?;
                writer.i64(term_base_log_position)?;
                writer.i64(log_position)?;
                writer.i64(leader_recording_id)?;
                writer.i64(timestamp)?;
                writer.i32(leader_member_id)?;
                writer.i32(log_session_id)?;
                writer.i32(app_version)?;
                writer.i32(i32::from(is_startup))?;
                writer.i64(commit_position)?;
            }
            Message::AppendPosition {
                leadership_term_id,
                log_position,
                follower_member_id,
                flags,
            } => {
                writer.i64(leadership_term_id)?;
                writer.i64(log_position)?;
                writer.i32(follower_member_id)?;
                writer.u8(flags)?;
            }
            Message::CommitPosition {
                leadership_term_id,
                log_position,
                leader_member_id,
            } => {
                writer.i64(leadership_term_id)?;
                writer.i64(log_position)?;
                writer.i32(leader_member_id)?;
            }
            Message::CatchupPosition {
                leadership_term_id,
                log_position,
                follower_member_id,
                catchup_endpoint,
            } => {
                writer.i64(leadership_term_id)?;
                writer.i64(log_position)?;
                writer.i32(follower_member_id)?;
                writer.variable(catchup_endpoint)?;
            }
            Message::StopCatchup {
                leadership_term_id,
                follower_member_id,
            } => {
                writer.i64(leadership_term_id)?;
                writer.i32(follower_member_id)?;
            }
            Message::FloorAnswer {
                leadership_term_id,
                log_position,
                leader_member_id,
                follower_member_id,
                session_id,
            } => {
                writer.i64(leadership_term_id)?;
                writer.i64(log_position)?;
                writer.i32(leader_member_id)?;
                writer.i32(follower_member_id)?;
                writer.i32(session_id)?;
            }
            Message::SnapshotMarker {
                type_id,
                log_position,
                leadership_term_id,
                index,
                mark,
                time_unit,
                app_version,
            } => {
                writer.i64(type_id)?;
                writer.i64(log_position)?;
                writer.i64(leadership_term_id)?;
                writer.i32(index)?;
                writer.i32(mark.code())?;
                writer.i32(time_unit.code())?;
                writer.i32(app_version)?;
            }
            Message::ClusterSession {
                cluster_session_id,
                correlation_id,
                opened_log_position,
                time_of_last_activity,
                close_reason,
                response_stream_id,
                response_channel,
            } => {
                writer.i64(cluster_session_id)?;
                writer.i64(correlation_id)?;
                writer.i64(opened_log_position)?;
                writer.i64(time_of_last_activity)?;
                writer.i32(close_reason)?;
                writer.i32(response_stream_id)?;
                writer.variable(response_channel)?;
            }
            Message::ConsensusModule {
                next_session_id,
                next_service_session_id,
                log_service_session_id,
                pending_message_capacity,
            } => {
                writer.i64(next_session_id)?;
                writer.i64(next_service_session_id)?;
                writer.i64(log_service_session_id)?;
                writer.i32(pending_message_capacity)?;
            }
            Message::ClientSession {
                cluster_session_id,
                response_stream_id,
                response_channel,
                encoded_principal,
            } => {
                writer.i64(cluster_session_id)?;
                writer.i32(response_stream_id)?;
                writer.variable(response_channel)?;
                writer.variable(encoded_principal)?;
            }
            Message::ServiceAck {
                log_position,
                timestamp,
                ack_id,
                relevant_id,
                service_id,
            } => {
                writer.i64(log_position)?;
                writer.i64(timestamp)?;
                writer.i64(ack_id)?;
                writer.i64(relevant_id)?;
                writer.i32(service_id)?;
            }
            Message::ScheduleTimer {
                correlation_id,
                deadline,
            }
            | Message::Timer {
                correlation_id,
                deadline,
            } => {
                writer.i64(correlation_id)?;
                writer.i64(deadline)?;
            }
            Message::CancelTimer { correlation_id } => {
                writer.i64(correlation_id)?;
            }
        }
        Ok(writer.at)
    }
}

// ---- the members string ---------------------------------------------------------------

/// Why a members string was refused: the checks of `spec/cluster.md`, "What a reader
/// rejects", for a members string, and [`MembersError::reason`] their names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MembersError {
    /// An empty string, a member with fewer than six fields or more than seven or
    /// with a seventh that is not `standby`, an id that is not an integer from 0 to
    /// 2147483647, or an endpoint without a host or a port from 1 to 65535.
    Grammar {
        /// Which member, counting from 0.
        member: usize,
    },
    /// Two members with one id.
    Duplicate {
        /// The id.
        id: i32,
    },
    /// More than [`MAX_MEMBERS`] members.
    Count {
        /// How many.
        found: usize,
    },
    /// Every member is a standby: the string gives no member a vote (ADR 0134).
    NoVoter {
        /// How many members, each a standby.
        standbys: usize,
    },
    /// The member's own id is not in the string.
    SelfNotFound {
        /// The id looked for.
        id: i32,
    },
}

impl MembersError {
    /// The reason's name in the spec and the vectors.
    pub const fn reason(self) -> &'static str {
        match self {
            MembersError::Grammar { .. } => "members-grammar",
            MembersError::Duplicate { .. } => "members-duplicate",
            MembersError::Count { .. } => "members-count",
            MembersError::NoVoter { .. } => "members-voters",
            MembersError::SelfNotFound { .. } => "members-self",
        }
    }
}

impl fmt::Display for MembersError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            MembersError::Grammar { member } => write!(
                f,
                "members string rejected (members-grammar): member {member} is not \
                 `id,ingress,consensus,log,catchup,archive` with an id from 0 upward and \
                 every endpoint `host:port`, or the same followed by `,standby`; fix the \
                 string; see {DOC}"
            ),
            MembersError::Duplicate { id } => write!(
                f,
                "members string rejected (members-duplicate): two members have the id {id}; \
                 give every member its own; see {DOC}"
            ),
            MembersError::Count { found } => write!(
                f,
                "members string rejected (members-count): {found} members, at most \
                 {MAX_MEMBERS} allowed; see {DOC}"
            ),
            MembersError::NoVoter { standbys } => write!(
                f,
                "members string rejected (members-voters): each of its {standbys} members \
                 is marked `standby`, so no member has a vote and none can lead; take \
                 `,standby` off the members that vote; see {DOC}"
            ),
            MembersError::SelfNotFound { id } => write!(
                f,
                "members string rejected (members-self): this member's id {id} is not in the \
                 string; add it or run with an id the string names; see {DOC}"
            ),
        }
    }
}

impl core::error::Error for MembersError {}

/// An endpoint of the members string, `host:port`, the host as written without an IPv6
/// literal's brackets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Endpoint<'a> {
    /// The host name or address literal.
    pub host: &'a [u8],
    /// The port, 1 to 65535.
    pub port: u16,
}

/// One member of the members string.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Member<'a> {
    /// The member id.
    pub id: i32,
    /// Where it receives clients.
    pub ingress: Endpoint<'a>,
    /// Where it receives consensus messages.
    pub consensus: Endpoint<'a>,
    /// Where it receives the log.
    pub log: Endpoint<'a>,
    /// Where it receives a catch-up replay.
    pub catchup: Endpoint<'a>,
    /// Where a peer asks it to replicate its recording.
    pub archive: Endpoint<'a>,
    /// Whether the string marks it a standby, with a seventh field `standby`: a member
    /// that follows the log and has no vote (`spec/cluster.md`, "Standbys"; ADR 0134).
    pub standby: bool,
}

/// The integer that `text`'s ASCII digits make, any number of them, leading zeros
/// included, as the members string's grammar reads an id or a port; `None` when `text`
/// is empty or holds another byte. The value saturates at `u64::MAX`, so a run of
/// digits too large for its field fails the caller's range check, never overflows.
fn digits(text: &[u8]) -> Option<u64> {
    if text.is_empty() {
        return None;
    }
    let mut value: u64 = 0;
    for &digit in text {
        if !digit.is_ascii_digit() {
            return None;
        }
        value = value
            .saturating_mul(10)
            .saturating_add(u64::from(digit - b'0'));
    }
    Some(value)
}

fn parse_endpoint(text: &[u8]) -> Option<Endpoint<'_>> {
    let colon = text.iter().rposition(|&byte| byte == b':')?;
    let (host, port) = (text.get(..colon)?, text.get(colon + 1..)?);
    if host.is_empty() {
        return None;
    }
    let port = u16::try_from(digits(port)?)
        .ok()
        .filter(|&port| port != 0)?;
    let host = match (host.first(), host.last()) {
        (Some(b'['), Some(b']')) if host.len() > 2 => host.get(1..host.len() - 1)?,
        _ if host.contains(&b':') => return None, // an IPv6 literal is written in brackets
        _ => host,
    };
    Some(Endpoint { host, port })
}

fn parse_member(text: &[u8]) -> Option<Member<'_>> {
    let mut fields = text.split(|&byte| byte == b',');
    let id = i32::try_from(digits(fields.next()?)?).ok()?;
    let ingress = parse_endpoint(fields.next()?)?;
    let consensus = parse_endpoint(fields.next()?)?;
    let log = parse_endpoint(fields.next()?)?;
    let catchup = parse_endpoint(fields.next()?)?;
    let archive = parse_endpoint(fields.next()?)?;
    // A seventh field is the standby's mark and nothing else, and no eighth follows.
    let standby = match fields.next() {
        None => false,
        Some(mark) if mark == STANDBY_MARK => true,
        Some(_) => return None,
    };
    if fields.next().is_some() {
        return None;
    }
    Some(Member {
        id,
        ingress,
        consensus,
        log,
        catchup,
        archive,
        standby,
    })
}

/// The seventh field of a member that the members string marks a standby
/// (`spec/cluster.md`, "Members and streams").
pub const STANDBY_MARK: &[u8] = b"standby";

/// Parses a members string into `members`, returning how many it holds, with the
/// spec's checks in the spec's order: the grammar of every member, duplicate ids, the
/// count, a member that is no standby, and `self_id` named in the string when one is
/// given. Allocates nothing: a string of more than [`MAX_MEMBERS`] members is refused
/// before any is stored.
pub fn parse_members<'a>(
    text: &'a [u8],
    members: &mut [Member<'a>; MAX_MEMBERS],
    self_id: Option<i32>,
) -> Result<usize, MembersError> {
    if text.is_empty() {
        return Err(MembersError::Grammar { member: 0 });
    }
    let items = || text.split(|&byte| byte == b'|');
    for (index, item) in items().enumerate() {
        if parse_member(item).is_none() {
            return Err(MembersError::Grammar { member: index });
        }
    }
    for (index, item) in items().enumerate() {
        let id = parse_member(item).map(|m| m.id).unwrap_or(-1);
        if items()
            .skip(index + 1)
            .any(|other| parse_member(other).map(|m| m.id) == Some(id))
        {
            return Err(MembersError::Duplicate { id });
        }
    }
    let count = items().count();
    if count > MAX_MEMBERS {
        return Err(MembersError::Count { found: count });
    }
    if items().all(|item| parse_member(item).is_some_and(|member| member.standby)) {
        return Err(MembersError::NoVoter { standbys: count });
    }
    if let Some(id) = self_id
        && !items().any(|item| parse_member(item).map(|m| m.id) == Some(id))
    {
        return Err(MembersError::SelfNotFound { id });
    }
    for (slot, item) in members.iter_mut().zip(items()) {
        if let Some(member) = parse_member(item) {
            *slot = member;
        }
    }
    Ok(count)
}

/// A member with nothing in it, for an array [`parse_members`] fills.
pub const EMPTY_MEMBER: Member<'static> = Member {
    id: -1,
    ingress: EMPTY_ENDPOINT,
    consensus: EMPTY_ENDPOINT,
    log: EMPTY_ENDPOINT,
    catchup: EMPTY_ENDPOINT,
    archive: EMPTY_ENDPOINT,
    standby: false,
};

const EMPTY_ENDPOINT: Endpoint<'static> = Endpoint { host: b"", port: 0 };

// ---- arithmetic -------------------------------------------------------------------------

/// The quorum of a cluster of `members`: half plus one (`spec/cluster.md`, "Roles and
/// the election").
pub const fn quorum(members: usize) -> usize {
    members / 2 + 1
}

/// One member's last append position, the term it was reported for and how long ago
/// it arrived, for [`commit_position`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MemberPosition {
    /// The append position.
    pub position: i64,
    /// How long ago it arrived, in nanoseconds; 0 for the leader's own.
    pub age_ns: u64,
    /// The leadership term id the report carried, the leader's own for its position.
    pub term: i64,
}

/// The quorum position and the commit position.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CommitPosition {
    /// The quorum-th highest append position among the active members, 0 with fewer
    /// than a quorum active.
    pub quorum_position: i64,
    /// The lesser of the quorum position and the leader's own append position.
    pub commit_position: i64,
}

/// The commit position from the members' append positions, the leader's own among
/// them, and the leader's append position, term and term base log position
/// (`spec/cluster.md`, "The commit position"): a member counts when it is active, its
/// position younger than `timeout_ns`, its last report was for `leader_term` and its
/// position is at or past `term_base`; Raft's rule, not Aeron's. At most
/// [`MAX_MEMBERS`] positions are ranked; any beyond are ignored.
pub fn commit_position(
    positions: &[MemberPosition],
    leader_position: i64,
    leader_term: i64,
    term_base: i64,
    timeout_ns: u64,
) -> CommitPosition {
    let count = positions.len().min(MAX_MEMBERS);
    let mut ranked = [0i64; MAX_MEMBERS];
    let mut active = 0usize;
    for member in positions.iter().take(count) {
        if member.age_ns >= timeout_ns || member.term != leader_term || member.position < term_base
        {
            continue;
        }
        active += 1;
        // Insert into the descending ranking, pushing the smaller down.
        let mut new = member.position;
        for slot in ranked.iter_mut().take(count) {
            if new > *slot {
                core::mem::swap(&mut new, slot);
            }
        }
    }
    let q = quorum(count);
    let quorum_position = if active >= q && q >= 1 {
        ranked.get(q - 1).copied().unwrap_or(0)
    } else {
        0
    };
    CommitPosition {
        quorum_position,
        commit_position: quorum_position.min(leader_position),
    }
}

/// Whether the log (`term`, `position`) is at least the log (`other_term`,
/// `other_position`): the term decides, then the position (`spec/cluster.md`, "Logs
/// compared").
pub const fn log_at_least(term: i64, position: i64, other_term: i64, other_position: i64) -> bool {
    if term != other_term {
        term > other_term
    } else {
        position >= other_position
    }
}

/// A ballot's outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Ballot {
    /// Whether the candidate leads the term.
    pub leader: bool,
    /// Whether every member the candidate has heard voted for it and those votes make a
    /// quorum, which decides at once.
    pub unanimous: bool,
    /// Whether a vote against the candidate's term has been cast: no ballot with one
    /// makes a leader, at once or at the election timeout, and the candidate canvasses
    /// again at once (ADR 0105). A candidate also loses its ballot once it holds no
    /// vote of its own for its term. The votes name no candidate, so that is not
    /// read here: the caller checks it.
    pub lost: bool,
}

/// One vote a candidate recorded against a member.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Vote {
    /// For the candidate, or against.
    pub vote: bool,
    /// The candidate term the vote answers.
    pub term: i64,
}

/// A candidate's ballot for `candidate_term` among `members` members, `votes[i]` the
/// vote of member `i`, `None` for one not yet cast, and `heard[i]` whether the
/// candidate has read a consensus message from member `i` since its election began
/// (`spec/cluster.md`, "candidate ballot"; ADR 0077). Over the votes for the
/// candidate's current candidate term alone, its own among them: leader at once when
/// they make a quorum, none is against and every member heard has cast one for; else
/// leader once the election timeout has passed when a quorum voted for and none
/// against; and lost, at once, when one is against. A vote for an older candidate term
/// of the candidate's counts for nothing, for or against, and a member that has said
/// nothing since the election began is not waited for. A member past the end of
/// `heard` counts as not heard.
pub fn ballot(
    members: usize,
    candidate_term: i64,
    votes: &[Option<Vote>],
    heard: &[bool],
    timeout_passed: bool,
) -> Ballot {
    let cast = |member: usize| {
        votes
            .get(member)
            .copied()
            .flatten()
            .filter(|vote| vote.term == candidate_term)
    };
    // A member past the end of both slices has neither voted nor been heard, so the
    // walk ends with the longer of them, whatever `members` is.
    let known = members.min(votes.len().max(heard.len()));
    let for_ = (0..known)
        .filter(|&member| cast(member).is_some_and(|vote| vote.vote))
        .count();
    let against = (0..known)
        .filter(|&member| cast(member).is_some_and(|vote| !vote.vote))
        .count();
    // A member heard that has cast no vote for the term is one the candidate waits
    // for, until the election timeout.
    let awaited = (0..known)
        .filter(|&member| heard.get(member).copied().unwrap_or(false) && cast(member).is_none())
        .count();
    let quorate = members >= 1 && against == 0 && for_ >= quorum(members);
    if quorate && awaited == 0 {
        return Ballot {
            leader: true,
            unanimous: true,
            lost: false,
        };
    }
    Ballot {
        leader: timeout_passed && quorate,
        unanimous: false,
        lost: against > 0,
    }
}

/// One member's canvass report: its log leadership term id and append position.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LogReport {
    /// Its log leadership term id: the highest term in its record of recorded terms
    /// (`spec/cluster.md`, "The log"), which is not the term of its last entry; −1 for
    /// none.
    pub term: i64,
    /// Its append position.
    pub position: i64,
}

/// Whether a canvassing member nominates itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Candidate {
    /// Whether it goes to nominate.
    pub nominate: bool,
    /// Whether every member reported and none is ahead, which decides at once.
    pub unanimous: bool,
}

/// A canvassing member's nomination among `members` members, `reports[i]` member `i`'s
/// canvass report or `None` while it has not reported, `own` the member's own log
/// (`spec/cluster.md`, "canvass"): a unanimous candidate at once when every member has
/// reported and none has a log ahead of `own`; a quorum candidate once the deadline has
/// passed when those that reported with a log not ahead make a quorum. The member
/// counts itself through its own entry in `reports`.
pub fn candidate(
    members: usize,
    reports: &[Option<LogReport>],
    own: LogReport,
    deadline_passed: bool,
) -> Candidate {
    let reported = reports.iter().take(members).flatten();
    let reported_count = reported.clone().count();
    let not_ahead = reported
        .filter(|r| log_at_least(own.term, own.position, r.term, r.position))
        .count();
    if reported_count == members && not_ahead == members && members >= 1 {
        return Candidate {
            nominate: true,
            unanimous: true,
        };
    }
    Candidate {
        nominate: deadline_passed && not_ahead >= quorum(members),
        unanimous: false,
    }
}

/// Whether a member withholds its vote and its candidacy (`spec/cluster.md`, "A member
/// that lost its log"; ADR 0145, ADR 0161). It does while its log is empty, log
/// leadership term id −1 at position 0, and `log_heard`: a member's report in this
/// election, or the request it answers, holds a log. Such a member may have lost a log
/// directory that held entries a quorum committed with its acknowledgement, and with
/// them the record of its votes. It does too for as long as it holds a vote floor,
/// `vote_floor` 0 or more, −1 for none: the floor it stored when it took a leader with
/// its log empty, which it holds until [`clears_vote_floor`] says it has caught up. A
/// member whose log is empty while no member holds a log is one of a new cluster. If it
/// holds no candidate term either, `candidate_term` −1, as a member whose log directory
/// was lost holds none, it withholds too until `all_reported`: every other voter of its
/// members string has reported in this election. One that lost its log in the
/// cluster's first ballot may have voted there, and a candidate it voted for names the
/// term only in a report (work item 476). Once every voter has reported, it votes by
/// the one case in which a member that withholds votes ([`withheld_vote`],
/// [`votes_in_term`]). A member that holds a candidate term holds one at or above every
/// term it could have voted in, kept, or stored while it held nothing by standing
/// ([`candidacy_term`]) or by that case, and it votes only in a term above it, so it is
/// not held back so.
pub const fn withholds(
    own: LogReport,
    vote_floor: i64,
    log_heard: bool,
    all_reported: bool,
    candidate_term: i64,
) -> bool {
    let empty = own.term < 0 && own.position == 0;
    (empty && (log_heard || (candidate_term < 0 && !all_reported))) || vote_floor >= 0
}

/// Whether a member clears its vote floor (`spec/cluster.md`, "A member that lost its
/// log"; ADR 0161, ADR 0163): when it holds one, `vote_floor` 0 or more; `joined`, it
/// has joined the live log of a leader it took by the rules of "Taking a leader",
/// going to follower ready, since it stored the floor and in this run of its module;
/// its `append_position` is at or past the floor; and it is at or past `answered`, the
/// lowest log position of the floor answers it took since it stored the floor, in this
/// run, −1 for none. Every entry an earlier run of the member held came from the
/// leader's recordings, by a replay, or from the leader's sender, on the live log. The
/// answer, written after the leader read a report of the member's present run, holds
/// the first: a replay reads no further than a recording's synced position, and the
/// leader's append position, read as it writes the answer, counts that position as it
/// is then. The join holds
/// the second: the live image joins at the sender's position, which never goes back,
/// and a follower goes to follower ready only with its append position there.
pub const fn clears_vote_floor(
    vote_floor: i64,
    joined: bool,
    append_position: i64,
    answered: i64,
) -> bool {
    vote_floor >= 0
        && joined
        && append_position >= vote_floor
        && answered >= 0
        && append_position >= answered
}

/// Whether a member that withholds votes all the same for a candidate whose log is
/// `candidate` (`spec/cluster.md`, "A member that lost its log"; ADR 0145): when each
/// of the `voters` voters has reported its log in this election, `reports[i]` voter
/// `i`'s, the member's own and the candidate's among them, and the candidate's log is
/// at least each. A log at least that of a member that holds a committed entry holds
/// the entry, as Raft's vote rule has it, so such a candidate holds every committed
/// entry that any voter still holds. While a voter has not reported, the member votes
/// for no one: that voter may hold an entry the candidate lacks.
pub fn withheld_vote(voters: usize, reports: &[Option<LogReport>], candidate: LogReport) -> bool {
    voters >= 1
        && reports.len() >= voters
        && reports.iter().take(voters).all(|report| match report {
            Some(report) => log_at_least(
                candidate.term,
                candidate.position,
                report.term,
                report.position,
            ),
            None => false,
        })
}

/// Whether a voter whose log is empty takes the sender of a new leadership term for
/// `term` as its leader, and so stores its vote floor (`spec/cluster.md`, "A member
/// that lost its log", "Taking a leader"; ADR 0145). It does when it voted for that
/// leader in that term in this election, `voted`. It does too when each of the
/// `voters` voters but itself, the voter at `own`, has been heard in this election,
/// `heard[i]` the highest term voter `i` named by a canvass position or a new
/// leadership term, `None` for one not heard, and none named a term above `term`. The
/// caller counts the message itself as the leader's. A leader that a later term
/// deposed answers a member whose candidate term is −1, and the voter that holds the
/// later term names it; while a voter is not heard it may hold one.
pub fn takes_leader(
    voters: usize,
    own: usize,
    heard: &[Option<i64>],
    term: i64,
    voted: bool,
) -> bool {
    voted
        || (voters >= 1
            && heard.len() >= voters
            && heard
                .iter()
                .take(voters)
                .enumerate()
                .all(|(index, named)| index == own || named.is_some_and(|named| named <= term)))
}

/// Whether a voter that withholds and votes all the same ([`withheld_vote`]) gives its
/// vote in `term` to the candidate at index `candidate`: only when each of the
/// `voters` voters but itself, voter `own`, and the candidate has been heard in this
/// election, `heard[i]` the highest term voter `i` named or `None`, and named a term
/// below `term` (`spec/cluster.md`, "A member that lost its log"; ADR 0145). A vote the
/// member cast in `term` before it lost its log went to a candidate that stored `term`
/// first and names it since, so with every other voter below `term`, that candidate is
/// this one, and the member votes no second time in the term.
pub fn votes_in_term(
    voters: usize,
    own: usize,
    candidate: usize,
    heard: &[Option<i64>],
    term: i64,
) -> bool {
    voters >= 1
        && heard.len() >= voters
        && heard.iter().take(voters).enumerate().all(|(index, named)| {
            index == own || index == candidate || named.is_some_and(|named| named < term)
        })
}

/// The term a member takes when it nominates itself and votes for itself
/// (`spec/cluster.md`, state 2, nominate; ADR 0174): its `candidate_term` + 1, or, for a
/// member that holds nothing, its log `own` empty and `candidate_term` −1, the term
/// above each term a member named in this election too, `heard[i]` the highest term
/// member `i` named or `None`, where that is higher. Such a member may have voted in a
/// term before it lost its log directory, and a voter it voted for, or one whose vote it
/// took, stored that term first and names it or a later one in every report the member
/// reads in its present run (work item 476). Standing above each term named, it gives
/// itself no second vote in a term, and a vote held for a candidacy of its earlier run
/// matches none of its present ballots. A brand-new cluster, every term named −1, stands
/// in term 0 as before.
pub fn candidacy_term(own: LogReport, candidate_term: i64, heard: &[Option<i64>]) -> i64 {
    let next = candidate_term.saturating_add(1);
    let holds_nothing = own.term < 0 && own.position == 0 && candidate_term < 0;
    if !holds_nothing {
        return next;
    }
    heard
        .iter()
        .flatten()
        .fold(next, |term, &named| term.max(named.saturating_add(1)))
}

/// The fields of a request vote a reader answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VoteRequest {
    /// The term the candidate proposes to lead.
    pub candidate_term_id: i64,
    /// The candidate's log leadership term id, the highest term in its record.
    pub log_leadership_term_id: i64,
    /// The candidate's append position.
    pub log_position: i64,
}

/// A reader's answer to a request vote.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VoteAnswer {
    /// `Some(true)` for the candidate, `Some(false)` against, `None` for no answer.
    pub vote: Option<bool>,
    /// The reader's candidate term after the request, stored before the vote is sent
    /// when it changed.
    pub candidate_term: i64,
}

/// The election states, numbered as `spec/cluster.md`'s table, in which a member votes
/// for a candidate: canvass, nominate, candidate ballot and follower ballot.
pub const VOTING_STATES: [u8; 4] = [1, 2, 3, 4];

/// What a reader with `candidate_term`, log `log` and election state `state`, numbered
/// as `spec/cluster.md`'s table, answers `request` (`spec/cluster.md`, "Messages during
/// an election", request vote): against with the term unchanged for a term at or below
/// its own, so that it votes once in a term; against, taking the term, for a higher
/// term from a log behind its own; for, taking the term, for a higher term from a log
/// at least its own in one of [`VOTING_STATES`]; nothing in init, once the election has
/// closed ([`CLOSED_STATE`]), when the member holds an election instead, or in any
/// other state.
pub const fn request_vote(
    candidate_term: i64,
    log: LogReport,
    state: u8,
    request: VoteRequest,
) -> VoteAnswer {
    let term = request.candidate_term_id;
    if state == 0 || state == CLOSED_STATE {
        return VoteAnswer {
            vote: None,
            candidate_term,
        };
    }
    if term <= candidate_term {
        return VoteAnswer {
            vote: Some(false),
            candidate_term,
        };
    }
    if !log_at_least(
        request.log_leadership_term_id,
        request.log_position,
        log.term,
        log.position,
    ) {
        return VoteAnswer {
            vote: Some(false),
            candidate_term: term,
        };
    }
    if matches!(state, 1..=4) {
        return VoteAnswer {
            vote: Some(true),
            candidate_term: term,
        };
    }
    VoteAnswer {
        vote: None,
        candidate_term,
    }
}

/// The election state "closed", numbered as `spec/cluster.md`'s table: no election runs.
pub const CLOSED_STATE: u8 = 17;

/// The two terms of a canvass position a leader reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CanvassTerms {
    /// The sender's candidate term.
    pub leadership_term_id: i64,
    /// The highest term in the sender's record.
    pub log_leadership_term_id: i64,
}

/// What a leader does with a canvass position.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CanvassAction {
    /// Answer with new leadership term for the highest term in the leader's record at
    /// or below the reported log leadership term id ([`answered_term`]).
    Answer,
    /// Hold an election from init: Raft's step-down once closed, a failed election in
    /// leader log replication or leader ready.
    Election,
    /// Update the sender's position in the table alone.
    Table,
}

impl CanvassAction {
    /// The action's name as the vectors spell it.
    pub const fn name(self) -> &'static str {
        match self {
            CanvassAction::Answer => "answer",
            CanvassAction::Election => "election",
            CanvassAction::Table => "table",
        }
    }
}

/// What a leader of `leader_term` in election state `state`, 5 to 8 or
/// [`CLOSED_STATE`], does with a canvass position whose terms are `message`
/// (`spec/cluster.md`, "Messages during an election" and "Messages outside an
/// election"): an election when either term is above its own, in leader log
/// replication, leader ready or closed, Raft's step-down; an answer when the log
/// leadership term id is below its term, or at it once closed; else the table alone.
pub const fn canvass_position_action(
    leader_term: i64,
    state: u8,
    message: CanvassTerms,
) -> CanvassAction {
    if message.leadership_term_id > leader_term || message.log_leadership_term_id > leader_term {
        return if matches!(state, 5 | 8 | CLOSED_STATE) {
            CanvassAction::Election
        } else {
            CanvassAction::Table
        };
    }
    if message.log_leadership_term_id < leader_term || state == CLOSED_STATE {
        return CanvassAction::Answer;
    }
    CanvassAction::Table
}

/// Where a follower's log replication stops.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ReplicationStop {
    /// Whether the follower replicates at all: false when the new leadership term gives
    /// it no stop position.
    pub replicate: bool,
    /// The stop position, or −1 for none.
    pub stop_position: i64,
}

/// The stop position of a follower whose append position is below the leader's term
/// base log position, from the new leadership term's next term base log position and
/// next log position, each −1 for none (`spec/cluster.md`, "follower log replication"):
/// the next term base log position when the append position is below it, else the
/// next log position when the message carries one.
pub const fn replication_stop(
    append_position: i64,
    next_term_base_log_position: i64,
    next_log_position: i64,
) -> ReplicationStop {
    if next_term_base_log_position != NULL_VALUE && append_position < next_term_base_log_position {
        ReplicationStop {
            replicate: true,
            stop_position: next_term_base_log_position,
        }
    } else if next_term_base_log_position != NULL_VALUE
        && append_position == next_term_base_log_position
        && next_log_position != NULL_VALUE
    {
        ReplicationStop {
            replicate: true,
            stop_position: next_log_position,
        }
    } else {
        ReplicationStop {
            replicate: false,
            stop_position: NULL_VALUE,
        }
    }
}

/// What a reader of new leadership term does with its log (`spec/cluster.md`,
/// "Messages during an election").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TermAction {
    /// A term below the reader's candidate term, or in a ballot state any term but the
    /// candidate term: the message is ignored.
    Ignore,
    /// The message's log leadership term id is not the reader's, and the message
    /// drops none of the reader's terms: back to canvass.
    Canvass,
    /// The message names a term below the reader's log term and a next term above it:
    /// the leader's record holds none of the reader's terms above the one named. The
    /// reader drops them, truncating to the base of the lowest when it holds bytes
    /// above it, and reads the message again with the log it then holds (ADR 0096).
    Drop,
    /// Below the leader's term base with a stop position: follower log replication.
    Replicate,
    /// At or above the leader's term base: follower replay.
    Replay,
    /// At the next term's base with no end carried: wait for a later message.
    Wait,
    /// Below the leader's term base with no next term carried: the election fails.
    Fail,
}

impl TermAction {
    /// The action's name as the vectors spell it.
    pub const fn name(self) -> &'static str {
        match self {
            TermAction::Ignore => "ignore",
            TermAction::Canvass => "canvass",
            TermAction::Drop => "drop",
            TermAction::Replicate => "replicate",
            TermAction::Replay => "replay",
            TermAction::Wait => "wait",
            TermAction::Fail => "fail",
        }
    }
}

/// A reader's answer to new leadership term.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NewLeadershipTermAction {
    /// What the reader does next.
    pub action: TermAction,
    /// The position it truncates its log to first, or −1 for no truncation. For
    /// [`TermAction::Drop`] it is the base of the lowest of the terms dropped, when
    /// the reader's append position is above it.
    pub truncate_to: i64,
    /// The stop position of a replication, or −1.
    pub stop_position: i64,
    /// The term and base the reader records before it reports: the leader's term at
    /// its base when the reader's append position, after any truncation, is at that
    /// base; `None` otherwise.
    pub records: Option<(i64, i64)>,
}

/// The fields of new leadership term a reader decides by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TermFields {
    /// The leader's term.
    pub leadership_term_id: i64,
    /// The term the message describes: the highest term in the leader's record at or
    /// below the log leadership term id the reader reported.
    pub log_leadership_term_id: i64,
    /// The term after it in the leader's log, or −1.
    pub next_leadership_term_id: i64,
    /// That term's base position, or −1.
    pub next_term_base_log_position: i64,
    /// That term's end position, or −1.
    pub next_log_position: i64,
    /// The position at which the leader's term began.
    pub term_base_log_position: i64,
}

/// What a reader with `log_leadership_term_id`, `append_position` and `candidate_term`,
/// in canvass when `in_canvass` and in a ballot state otherwise, does with a new
/// leadership term whose fields are `message` (`spec/cluster.md`, "Messages during an
/// election"): ignore a term below the candidate term, or in a ballot state any term but
/// the candidate term, so that a member that voted in a term follows no leader of a
/// lower one; when the log terms differ, drop the reader's terms above the one named
/// when the message names a lower term and a next term above the reader's log term, and
/// canvass otherwise; else truncate to a next term base log
/// position the message carries when above it; then, below the leader's term base, fail
/// with no next term, replicate to the stop position, or wait; at or above it, replay.
///
/// `own_base_above` is the base of the lowest term in the reader's own record above the
/// message's log leadership term id, −1 for none. A message that names a term below the
/// reader's log term says that the leader's record holds none of the reader's terms
/// above it. Its next leadership term id is the lowest term in the leader's record
/// above the term the reader reported, so one above the reader's log term answers the
/// log the reader holds, and the reader drops those terms; one at or below it answers
/// an older report, and the reader canvasses (ADR 0096).
pub const fn new_leadership_term_action(
    log_leadership_term_id: i64,
    append_position: i64,
    candidate_term: i64,
    in_canvass: bool,
    own_base_above: i64,
    message: TermFields,
) -> NewLeadershipTermAction {
    let term = message.leadership_term_id;
    if term < candidate_term || (!in_canvass && term != candidate_term) {
        return NewLeadershipTermAction {
            action: TermAction::Ignore,
            truncate_to: NULL_VALUE,
            stop_position: NULL_VALUE,
            records: None,
        };
    }
    if message.log_leadership_term_id != log_leadership_term_id {
        if message.log_leadership_term_id < log_leadership_term_id
            && message.next_leadership_term_id > log_leadership_term_id
            && own_base_above != NULL_VALUE
        {
            return NewLeadershipTermAction {
                action: TermAction::Drop,
                truncate_to: if append_position > own_base_above {
                    own_base_above
                } else {
                    NULL_VALUE
                },
                stop_position: NULL_VALUE,
                records: None,
            };
        }
        return NewLeadershipTermAction {
            action: TermAction::Canvass,
            truncate_to: NULL_VALUE,
            stop_position: NULL_VALUE,
            records: None,
        };
    }
    let next_base = message.next_term_base_log_position;
    let (truncate_to, append) = if next_base != NULL_VALUE && append_position > next_base {
        (next_base, next_base)
    } else {
        (NULL_VALUE, append_position)
    };
    if append < message.term_base_log_position {
        if message.next_leadership_term_id == NULL_VALUE {
            return NewLeadershipTermAction {
                action: TermAction::Fail,
                truncate_to,
                stop_position: NULL_VALUE,
                records: None,
            };
        }
        let stop = replication_stop(append, next_base, message.next_log_position);
        if stop.replicate {
            return NewLeadershipTermAction {
                action: TermAction::Replicate,
                truncate_to,
                stop_position: stop.stop_position,
                records: None,
            };
        }
        return NewLeadershipTermAction {
            action: TermAction::Wait,
            truncate_to,
            stop_position: NULL_VALUE,
            records: None,
        };
    }
    NewLeadershipTermAction {
        action: TermAction::Replay,
        truncate_to,
        stop_position: NULL_VALUE,
        records: if append == message.term_base_log_position {
            Some((message.leadership_term_id, message.term_base_log_position))
        } else {
            None
        },
    }
}

/// The next fields of a new leadership term.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NextFields {
    /// The next leadership term id, or −1.
    pub next_leadership_term_id: i64,
    /// The next term base log position, or −1.
    pub next_term_base_log_position: i64,
    /// The next log position, or −1.
    pub next_log_position: i64,
}

/// The log leadership term id a leader with `terms`, its record, writes into new
/// leadership term for a member that reported `reported_term` (`spec/cluster.md`, "New
/// leadership term, template 53"): the highest term its record holds at or below the
/// reported one, −1 when it holds none, so that the term a leader answers for is one
/// its own record holds and a member's record converges on its leader's (ADR 0096).
pub fn answered_term(terms: &[TermSpan], reported_term: i64) -> i64 {
    terms
        .iter()
        .map(|span| span.term)
        .filter(|&term| term <= reported_term)
        .max()
        .unwrap_or(NULL_VALUE)
}

/// The next fields a leader with `terms`, its record, of `leader_term` based at
/// `leader_base` writes into new leadership term for `reported_term`
/// (`spec/cluster.md`, "New leadership term, template 53"): −1 for all three when the
/// reported term is the leader's own; else the lowest term in the record above the
/// reported one, with its base and end, so that a reader holding an uncommitted tail
/// of a term the record skips truncates it to the next recorded term's base; else, for
/// a record without the leader's own term, that term at its base with no end.
pub fn next_fields(
    terms: &[TermSpan],
    reported_term: i64,
    leader_term: i64,
    leader_base: i64,
) -> NextFields {
    if reported_term == leader_term {
        return NextFields {
            next_leadership_term_id: NULL_VALUE,
            next_term_base_log_position: NULL_VALUE,
            next_log_position: NULL_VALUE,
        };
    }
    match terms
        .iter()
        .filter(|t| t.term > reported_term)
        .min_by_key(|t| t.term)
    {
        Some(entry) => NextFields {
            next_leadership_term_id: entry.term,
            next_term_base_log_position: entry.base,
            next_log_position: entry.end,
        },
        None => NextFields {
            next_leadership_term_id: leader_term,
            next_term_base_log_position: leader_base,
            next_log_position: NULL_VALUE,
        },
    }
}

/// One term of a leader's log, for [`replay_end`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TermSpan {
    /// The leadership term id.
    pub term: i64,
    /// The term base log position.
    pub base: i64,
    /// The position the term ends at, the next term's base, or −1 for an open term.
    pub end: i64,
}

/// Where the leader's replay for a position begins and ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ReplayEnd {
    /// The term whose recording the replay begins in, or −1 when none holds the position.
    pub term: i64,
    /// The first term base log position above the position, or −1 when the position
    /// lies in the leader's open term, a catch-up that follows the live recording.
    pub end_position: i64,
}

/// The leader's replay for `position` over its `terms` (`spec/cluster.md`, "Messages
/// outside an election"): it begins in the recording of the term that begins at or
/// below the position and ends above it, and a replication's replays end at the first
/// term base log position above the position.
pub fn replay_end(terms: &[TermSpan], position: i64) -> ReplayEnd {
    let holder = terms
        .iter()
        .find(|t| t.base <= position && (t.end == NULL_VALUE || position < t.end));
    let Some(holder) = holder else {
        return ReplayEnd {
            term: NULL_VALUE,
            end_position: NULL_VALUE,
        };
    };
    let end_position = terms
        .iter()
        .filter(|t| t.base > position)
        .map(|t| t.base)
        .min()
        .unwrap_or(NULL_VALUE);
    ReplayEnd {
        term: holder.term,
        end_position,
    }
}

/// The terms a follower's record holds when its replication has reached its stop
/// position.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RecordedTerms {
    /// The term replicated and its base, always in the record: the follower's own
    /// log term, or a term it recorded at that base when it began to replicate it.
    pub replicated: (i64, i64),
    /// The leader's term and its base, recorded after it when the stop position is
    /// the leader's term base log position; `None` otherwise.
    pub leader: Option<(i64, i64)>,
    /// The member's log leadership term id afterwards, the highest term recorded.
    pub log_leadership_term_id: i64,
}

/// What a follower's record holds when its replication of `term_replicated`, based at
/// `term_base`, reaches `stop_position` under a leader of `leader_term` based at
/// `leader_base` (`spec/cluster.md`, "follower log replication"): the term replicated,
/// which it holds before the stop, and the leader's term at the leader's base after
/// it, recorded at the stop, when the stop is that base.
pub const fn replication_record(
    term_replicated: i64,
    term_base: i64,
    stop_position: i64,
    leader_term: i64,
    leader_base: i64,
) -> RecordedTerms {
    if stop_position == leader_base {
        RecordedTerms {
            replicated: (term_replicated, term_base),
            leader: Some((leader_term, leader_base)),
            log_leadership_term_id: if leader_term > term_replicated {
                leader_term
            } else {
                term_replicated
            },
        }
    } else {
        RecordedTerms {
            replicated: (term_replicated, term_base),
            leader: None,
            log_leadership_term_id: term_replicated,
        }
    }
}

/// The position after an entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EntryPosition {
    /// How many frames carry it.
    pub fragments: usize,
    /// The position after its last frame.
    pub position_after: i64,
}

/// The position after an entry of `length` bytes that begins at `position` on a stream
/// with `mtu` (`spec/cluster.md`, "The log"): fragments of `mtu − 32` and a last of the
/// remainder, each frame's length rounded up to a multiple of 32. `None` when `mtu` is
/// 32 or less, which leaves a fragment no payload, or when a frame's length or the
/// position after the entry overflows; every step is checked, so no input panics.
pub const fn entry_position(position: i64, length: usize, mtu: usize) -> Option<EntryPosition> {
    if mtu <= 32 {
        return None;
    }
    let payload = mtu - 32;
    let fragments = if length == 0 {
        1
    } else {
        length.div_ceil(payload)
    };
    // The last fragment carries what the others leave: 0 bytes for an empty entry, else
    // the remainder, or a whole payload when the length is a multiple of it.
    let last_payload = match length % payload {
        0 if length > 0 => payload,
        remainder => remainder,
    };
    let (Some(full), Some(last)) = (aligned_frame(payload), aligned_frame(last_payload)) else {
        return None;
    };
    // `fragments` is at least 1, so `fragments - 1` cannot underflow.
    let Some(bytes) = full.checked_mul(fragments - 1) else {
        return None;
    };
    let Some(bytes) = bytes.checked_add(last) else {
        return None;
    };
    // A `usize` widens to a `u64` without loss; one above `i64::MAX` is no position.
    let bytes = bytes as u64;
    if bytes > i64::MAX as u64 {
        return None;
    }
    let Some(position_after) = position.checked_add(bytes as i64) else {
        return None;
    };
    Some(EntryPosition {
        fragments,
        position_after,
    })
}

/// A frame's length on the stream: the 32-byte header and `payload`, rounded up to a
/// multiple of 32; `None` when that does not fit a `usize`.
const fn aligned_frame(payload: usize) -> Option<usize> {
    match payload.checked_add(32 + 31) {
        Some(length) => Some(length / 32 * 32),
        None => None,
    }
}

// ---- a service's timers -----------------------------------------------------------------

/// A schedule that [`ServiceTimers`] refused: [`MAX_SERVICE_TIMERS`] timers are pending
/// and the id is not one of them. The refusal is by the count of pending timers alone,
/// so every member's service refuses the same call at the same entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimersFull;

/// A timer of a service's snapshot that [`ServiceTimers::load`] refused: its
/// correlation id is not above the one before it, or the table is full.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimerOutOfOrder;

/// What a service tells the member on its driver of one timer, on the consensus
/// module stream (`spec/cluster.md`, "The service", "Timers", "What a service tells
/// its member").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimerWord {
    /// A cancel timer: the timer is pending no more.
    Cancel {
        /// The timer's correlation id.
        correlation_id: i64,
    },
    /// A schedule timer: the timer is pending with this deadline.
    Schedule {
        /// The timer's correlation id.
        correlation_id: i64,
        /// The cluster's time at or after which it is due.
        deadline: i64,
    },
}

impl TimerWord {
    /// The message that says it.
    pub const fn message(self) -> Message<'static> {
        match self {
            TimerWord::Cancel { correlation_id } => Message::CancelTimer { correlation_id },
            TimerWord::Schedule {
                correlation_id,
                deadline,
            } => Message::ScheduleTimer {
                correlation_id,
                deadline,
            },
        }
    }
}

/// What a timer event is to a service, by [`ServiceTimers::begin_event`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimerEventIs {
    /// The timer is pending with a deadline at or before the event's timestamp: the
    /// event is handed to the program, and [`ServiceTimers::end_entry`] follows with
    /// whether the program took it.
    Handed,
    /// The timer is not pending: the event is passed over.
    NotPending,
    /// The timer is pending with this deadline, which is after the event's timestamp:
    /// the event is passed over.
    Early(i64),
}

/// The timers of one moment: what [`ServiceTimers`] holds, and keeps a second time
/// while a program handles an entry.
#[derive(Clone, Debug)]
struct Timers {
    ids: [i64; MAX_SERVICE_TIMERS],
    deadlines: [i64; MAX_SERVICE_TIMERS],
    // Whether the member has not been sent the timer with this deadline.
    unsent: [bool; MAX_SERVICE_TIMERS],
    len: usize,
}

impl Timers {
    const fn new() -> Self {
        Timers {
            ids: [0; MAX_SERVICE_TIMERS],
            deadlines: [0; MAX_SERVICE_TIMERS],
            unsent: [false; MAX_SERVICE_TIMERS],
            len: 0,
        }
    }

    // Where `correlation_id` is, or where it would be put.
    fn find(&self, correlation_id: i64) -> Result<usize, usize> {
        self.ids
            .get(..self.len)
            .unwrap_or(&[])
            .binary_search(&correlation_id)
    }

    fn insert(&mut self, index: usize, correlation_id: i64, deadline: i64) {
        if self.len >= MAX_SERVICE_TIMERS || index > self.len {
            return;
        }
        self.ids.copy_within(index..self.len, index + 1);
        self.deadlines.copy_within(index..self.len, index + 1);
        self.unsent.copy_within(index..self.len, index + 1);
        self.len += 1;
        if let (Some(id), Some(slot), Some(unsent)) = (
            self.ids.get_mut(index),
            self.deadlines.get_mut(index),
            self.unsent.get_mut(index),
        ) {
            *id = correlation_id;
            *slot = deadline;
            *unsent = true;
        }
    }

    fn remove(&mut self, index: usize) {
        if index >= self.len {
            return;
        }
        self.ids.copy_within(index + 1..self.len, index);
        self.deadlines.copy_within(index + 1..self.len, index);
        self.unsent.copy_within(index + 1..self.len, index);
        self.len -= 1;
    }

    // Takes the timers of `other`, of which only the first `other.len` are read.
    fn copy_from(&mut self, other: &Timers) {
        let len = other.len.min(MAX_SERVICE_TIMERS);
        if let (Some(to), Some(from)) = (self.ids.get_mut(..len), other.ids.get(..len)) {
            to.copy_from_slice(from);
        }
        if let (Some(to), Some(from)) = (self.deadlines.get_mut(..len), other.deadlines.get(..len))
        {
            to.copy_from_slice(from);
        }
        if let (Some(to), Some(from)) = (self.unsent.get_mut(..len), other.unsent.get(..len)) {
            to.copy_from_slice(from);
        }
        self.len = len;
    }
}

/// A service's pending timers (`spec/cluster.md`, "The service", "Timers"; ADR 0151):
/// for each a correlation id and a deadline in the cluster's time, held in the rising
/// order of the ids, which is the order a snapshot writes them in. The table is a
/// function of the entries a program took and of the calls it made while it took
/// them, and of nothing else, so it is the same beside every member.
///
/// A service brackets its handling of every entry: [`ServiceTimers::begin_entry`], or
/// [`ServiceTimers::begin_event`] for a timer event, then the program's calls,
/// [`ServiceTimers::schedule`] and [`ServiceTimers::cancel`], then
/// [`ServiceTimers::end_entry`] with whether the program took the entry. An entry
/// that is not taken leaves every timer as it was before its handling, whatever the
/// program did, so the next handling of it is answered as the first was. A service
/// refuses its program a call outside a handling before the call reaches the table:
/// one that reached it would be undone when the next handling begins.
///
/// It holds [`MAX_SERVICE_TIMERS`] timers in itself, twice, and allocates nothing.
/// Beside them it holds what is no part of that function, what the service has yet to
/// tell the member on its driver: a mark on each timer the member has not been sent,
/// and at most [`MAX_UNSENT_TIMER_CANCELS`] cancels. Both follow from the entries
/// taken: an entry that is not taken tells the member nothing.
/// [`ServiceTimers::next_word`] gives them in the order the member must be told, and
/// [`ServiceTimers::told`] takes one off once the consensus module stream has taken
/// its message.
///
/// What it costs a service's reading: nothing for an entry that is no timer event
/// and whose handler touches no timer, and nothing for a timer event that is
/// passed over. A timer event that is handed over costs the move of the timers
/// above its own, 17 bytes for each, when its handler touches no timer. A handler
/// that schedules or cancels costs a copy of the pending timers at its first
/// change, 17 bytes for each, a move of as much for a timer put in or taken out,
/// and one pass over both copies when the handling ends. Telling a member every
/// timer again is one pass over the table, and a read with nothing to tell reads
/// none of it.
///
/// ```
/// use cavalry_proto::cluster::{ServiceTimers, TimerEventIs, TimerWord};
///
/// let mut timers = Box::new(ServiceTimers::new());
/// // A program schedules timer 7 while it takes an entry.
/// timers.begin_entry();
/// timers.schedule(7, 1_000).expect("room");
/// timers.end_entry(true);
/// assert_eq!(
///     timers.next_word(),
///     Some(TimerWord::Schedule { correlation_id: 7, deadline: 1_000 })
/// );
/// // An event before the deadline, and one for a timer nobody scheduled: passed over.
/// assert_eq!(timers.begin_event(7, 999), TimerEventIs::Early(1_000));
/// timers.end_entry(true);
/// assert_eq!(timers.begin_event(8, 2_000), TimerEventIs::NotPending);
/// timers.end_entry(true);
/// // An event at the deadline is handed over. A program that does not take it is
/// // handed it again; once it has taken it the timer is pending no more.
/// assert_eq!(timers.begin_event(7, 1_000), TimerEventIs::Handed);
/// timers.end_entry(false);
/// assert_eq!(timers.begin_event(7, 1_000), TimerEventIs::Handed);
/// timers.end_entry(true);
/// assert_eq!(timers.deadline(7), None);
/// assert_eq!(timers.begin_event(7, 5_000), TimerEventIs::NotPending);
/// ```
#[derive(Clone, Debug)]
pub struct ServiceTimers {
    now: Timers,
    // The timers as they were before the entry being handled, taken at the first
    // call that changes one: what an entry that is not taken goes back to, and what
    // the member is told the difference from.
    before: Timers,
    saved: bool,
    // Whether an entry is being handled: nothing is told until its handling ends.
    handling: bool,
    // Whether every pending timer is to be marked when the handling ends: a refresh
    // that came while an entry was being handled.
    again: bool,
    // No timer below this index is marked: where the search for the next timer to
    // tell begins, so that telling every timer is one pass over the table.
    scan_from: usize,
    // The cancels the member has not been sent, oldest first, in a ring.
    cancels: [i64; MAX_UNSENT_TIMER_CANCELS],
    cancels_head: usize,
    cancels_len: usize,
    // Whether the service is reading history, and tells its member nothing.
    held: bool,
    // The timer event being handled: its id, and what it is to the service.
    event: Option<(i64, TimerEventIs)>,
    // Whether the timer whose event the program is handling stays pending once the
    // program has taken the event: the last thing the program did with its id was to
    // schedule it.
    stays: bool,
}

impl Default for ServiceTimers {
    fn default() -> Self {
        Self::new()
    }
}

impl ServiceTimers {
    /// A table with no timer pending.
    pub const fn new() -> Self {
        ServiceTimers {
            now: Timers::new(),
            before: Timers::new(),
            saved: false,
            handling: false,
            again: false,
            scan_from: 0,
            cancels: [0; MAX_UNSENT_TIMER_CANCELS],
            cancels_head: 0,
            cancels_len: 0,
            held: false,
            event: None,
            stays: false,
        }
    }

    /// How many timers are pending. The timer whose event a program is handling
    /// counts until the program has taken the event.
    pub const fn len(&self) -> usize {
        self.now.len
    }

    /// Whether no timer is pending.
    pub const fn is_empty(&self) -> bool {
        self.now.len == 0
    }

    /// The deadline of the timer `correlation_id`, or `None` when it is not pending.
    pub fn deadline(&self, correlation_id: i64) -> Option<i64> {
        let index = self.now.find(correlation_id).ok()?;
        self.now.deadlines.get(index).copied()
    }

    /// The pending timers, each a correlation id and a deadline, in the rising order
    /// of the ids: what a snapshot writes.
    pub fn iter(&self) -> impl Iterator<Item = (i64, i64)> + '_ {
        let ids = self.now.ids.get(..self.now.len).unwrap_or(&[]);
        let deadlines = self.now.deadlines.get(..self.now.len).unwrap_or(&[]);
        ids.iter().copied().zip(deadlines.iter().copied())
    }

    // Keeps the timers as they are, once in the handling of an entry, before the
    // first change to one.
    fn save(&mut self) {
        if !self.saved {
            self.before.copy_from(&self.now);
            self.saved = true;
        }
    }

    /// Begins the handling of an entry that is no timer event. An entry whose
    /// handling was begun and not ended is ended as not taken.
    pub fn begin_entry(&mut self) {
        self.end_entry(false);
        self.handling = true;
    }

    /// Begins the handling of the timer event of `correlation_id` at `timestamp`, and
    /// says what the event is to this service. For [`TimerEventIs::Handed`] the
    /// service hands the event to its program; the timer stays in the table, and
    /// counts toward the bound, until [`ServiceTimers::end_entry`]. For the two other
    /// answers the service hands its program nothing and ends the entry as taken.
    pub fn begin_event(&mut self, correlation_id: i64, timestamp: i64) -> TimerEventIs {
        self.end_entry(false);
        let is = match self.deadline(correlation_id) {
            None => TimerEventIs::NotPending,
            Some(deadline) if deadline > timestamp => TimerEventIs::Early(deadline),
            Some(_) => TimerEventIs::Handed,
        };
        self.event = Some((correlation_id, is));
        self.stays = false;
        self.handling = true;
        is
    }

    /// Schedules the timer `correlation_id` for `deadline`, whether it was pending or
    /// not. Refused, with nothing changed, when the id is not pending and
    /// [`MAX_SERVICE_TIMERS`] timers are.
    pub fn schedule(&mut self, correlation_id: i64, deadline: i64) -> Result<(), TimersFull> {
        match self.now.find(correlation_id) {
            Ok(index) => {
                self.save();
                if let Some(slot) = self.now.deadlines.get_mut(index) {
                    *slot = deadline;
                }
            }
            Err(index) => {
                if self.now.len >= MAX_SERVICE_TIMERS {
                    return Err(TimersFull);
                }
                self.save();
                self.now.insert(index, correlation_id, deadline);
            }
        }
        if self.handed() == Some(correlation_id) {
            self.stays = true;
        }
        Ok(())
    }

    /// Cancels the timer `correlation_id`: it is pending no more. It answers nothing,
    /// since a program that is handed an entry again makes the same call and must be
    /// given the same answer. The timer whose event the program is handling stays in
    /// the table until [`ServiceTimers::end_entry`], and counts toward the bound till
    /// then.
    pub fn cancel(&mut self, correlation_id: i64) {
        if self.handed() == Some(correlation_id) {
            self.stays = false;
            return;
        }
        if let Ok(index) = self.now.find(correlation_id) {
            self.save();
            self.now.remove(index);
        }
    }

    // The id of the timer whose event the program is handling.
    fn handed(&self) -> Option<i64> {
        match self.event {
            Some((correlation_id, TimerEventIs::Handed)) => Some(correlation_id),
            _ => None,
        }
    }

    /// Ends the handling of an entry. With `taken`, the program took it: what it
    /// scheduled and cancelled stands, the timer whose event it was handed is pending
    /// no more unless the last thing the program did with its id was to schedule it,
    /// and what changed is held for the member, a cancel for each timer that is
    /// pending no more and a mark on each that is new or has another deadline. A
    /// timer event that was passed over changes nothing and holds nothing. Without
    /// `taken`, the program did not
    /// take the entry and is handed it again: every timer is as it was before the
    /// handling, and nothing is held for the member.
    ///
    /// It answers how many cancels were dropped, [`MAX_UNSENT_TIMER_CANCELS`] being
    /// held already, the oldest for each: what
    /// `cluster.service_timer_cancels_dropped` counts. 0 with nothing changed when no
    /// handling was begun.
    pub fn end_entry(&mut self, taken: bool) -> usize {
        let event = self.event.take();
        self.handling = false;
        let dropped = self.end(event, taken);
        if self.again {
            self.again = false;
            self.mark_all();
        }
        dropped
    }

    // What `end_entry` does to the timers, before a refresh that waited for it.
    fn end(&mut self, event: Option<(i64, TimerEventIs)>, taken: bool) -> usize {
        if !taken {
            if self.saved {
                self.now.copy_from(&self.before);
                self.saved = false;
                self.scan_from = 0;
            }
            return 0;
        }
        let mut dropped = 0;
        // The timer a program was handed and scheduled again is sent to the member
        // whatever its deadline, the same one included: the member marked it when it
        // appended the event, and only a schedule timer takes that mark off.
        let mut again = None;
        match event {
            Some((correlation_id, TimerEventIs::Handed)) if self.stays => {
                again = Some(correlation_id);
            }
            Some((correlation_id, TimerEventIs::Handed)) => {
                if let Ok(index) = self.now.find(correlation_id) {
                    if !self.saved {
                        // The handler changed no timer: the one handed over is taken
                        // out where it is, with no copy and no pass over the table.
                        self.now.remove(index);
                        if index < self.scan_from {
                            self.scan_from -= 1;
                        }
                        return self.hold_cancel(correlation_id);
                    }
                    self.now.remove(index);
                }
            }
            _ => {}
        }
        if !self.saved {
            return dropped;
        }
        self.saved = false;
        // The first timer that is marked, for the next search to begin at.
        let mut first = self.now.len;
        // What the entry changed, by one pass over the two tables in the order of the
        // ids: a timer that was pending and is not is a cancel for the member; one
        // that is new, or has another deadline, is marked; any other keeps its mark.
        let (mut was, mut is) = (0, 0);
        while was < self.before.len || is < self.now.len {
            let before = self
                .before
                .ids
                .get(was)
                .copied()
                .filter(|_| was < self.before.len);
            let now = self.now.ids.get(is).copied().filter(|_| is < self.now.len);
            match (before, now) {
                (Some(old), Some(new)) if old == new => {
                    let same = self.before.deadlines.get(was) == self.now.deadlines.get(is);
                    let mark = self.before.unsent.get(was).copied().unwrap_or(true);
                    if let Some(unsent) = self.now.unsent.get_mut(is) {
                        *unsent = !same || mark;
                        if *unsent {
                            first = first.min(is);
                        }
                    }
                    was += 1;
                    is += 1;
                }
                (Some(old), Some(new)) if old < new => {
                    dropped += self.hold_cancel(old);
                    was += 1;
                }
                (Some(old), None) => {
                    dropped += self.hold_cancel(old);
                    was += 1;
                }
                (_, Some(_)) => {
                    if let Some(unsent) = self.now.unsent.get_mut(is) {
                        *unsent = true;
                        first = first.min(is);
                    }
                    is += 1;
                }
                (None, None) => break,
            }
        }
        if let Some(correlation_id) = again
            && let Ok(index) = self.now.find(correlation_id)
            && let Some(unsent) = self.now.unsent.get_mut(index)
        {
            *unsent = true;
            first = first.min(index);
        }
        self.scan_from = first;
        dropped
    }

    // Holds a cancel of `correlation_id` for the member, and answers 1 when the
    // oldest cancel held was dropped for it. Nothing is held while the service reads
    // history.
    fn hold_cancel(&mut self, correlation_id: i64) -> usize {
        if self.held {
            return 0;
        }
        let mut dropped = 0;
        if self.cancels_len >= MAX_UNSENT_TIMER_CANCELS {
            self.cancels_head = (self.cancels_head + 1) % MAX_UNSENT_TIMER_CANCELS;
            self.cancels_len -= 1;
            dropped = 1;
        }
        let at = (self.cancels_head + self.cancels_len) % MAX_UNSENT_TIMER_CANCELS;
        if let Some(slot) = self.cancels.get_mut(at) {
            *slot = correlation_id;
            self.cancels_len += 1;
        }
        dropped
    }

    /// Takes one timer of a service's snapshot, which holds them in the rising order
    /// of their ids, no two alike: refused for an id that is not above the last one
    /// taken, and for one more than [`MAX_SERVICE_TIMERS`]. A timer so taken is marked
    /// not yet sent to the member.
    pub fn load(&mut self, correlation_id: i64, deadline: i64) -> Result<(), TimerOutOfOrder> {
        if self.now.len >= MAX_SERVICE_TIMERS {
            return Err(TimerOutOfOrder);
        }
        if let Some(last) = self
            .now
            .len
            .checked_sub(1)
            .and_then(|last| self.now.ids.get(last))
            && *last >= correlation_id
        {
            return Err(TimerOutOfOrder);
        }
        self.now.insert(self.now.len, correlation_id, deadline);
        Ok(())
    }

    /// Removes every timer, and everything still to tell the member: a service that
    /// passes a snapshot over starts with none. A service that was reading history
    /// ([`ServiceTimers::hold`]) is reading it still.
    pub fn clear(&mut self) {
        self.now.len = 0;
        self.saved = false;
        self.handling = false;
        self.again = false;
        self.scan_from = 0;
        self.event = None;
        self.cancels_head = 0;
        self.cancels_len = 0;
    }

    /// Holds everything back from the member, and forgets the cancels held for it: a
    /// service that reads history, the entries its member held when the service
    /// opened its log, tells its member nothing of them, since what they schedule
    /// and cancel a service before it told the member, or is long past.
    /// [`ServiceTimers::next_word`] gives nothing until
    /// [`ServiceTimers::release`], which the service calls when it has read that
    /// history.
    pub fn hold(&mut self) {
        self.held = true;
        self.again = false;
        self.cancels_head = 0;
        self.cancels_len = 0;
    }

    /// Ends [`ServiceTimers::hold`]: the service has read its history, and sends its
    /// member every pending timer, as [`ServiceTimers::tell_all_again`] marks them.
    pub fn release(&mut self) {
        self.held = false;
        self.tell_all_again();
    }

    /// Marks every pending timer not yet sent to the member: the service sends each
    /// again, as it does at each timer refresh interval
    /// ([`TIMER_REFRESH_INTERVAL_NS`]). A timer that is marked already stays
    /// marked, so a stream that takes nothing holds no more for a second call than
    /// for the first. Nothing while the service reads history, which
    /// [`ServiceTimers::release`] ends with every timer marked. While an entry is
    /// being handled the timers are marked when its handling ends, taken or not.
    pub fn tell_all_again(&mut self) {
        if self.held {
            return;
        }
        if self.handling || self.saved {
            self.again = true;
            return;
        }
        self.mark_all();
    }

    fn mark_all(&mut self) {
        if let Some(unsent) = self.now.unsent.get_mut(..self.now.len) {
            unsent.fill(true);
        }
        self.scan_from = 0;
    }

    // The index of the first timer that is marked, at or after `scan_from`, below
    // which none is.
    fn first_unsent(&self) -> Option<usize> {
        let from = self.scan_from.min(self.now.len);
        let unsent = self.now.unsent.get(from..self.now.len).unwrap_or(&[]);
        Some(from + unsent.iter().position(|unsent| *unsent)?)
    }

    /// The next thing to tell the member: the oldest cancel held, and with none
    /// held the first timer, in the order of the ids, that the member has not been
    /// sent. Every cancel held is of an entry taken before the last entry that
    /// scheduled its id, since a timer that an entry leaves pending holds no cancel
    /// for that entry: so cancels before schedules is, for each id, the order of the
    /// entries. Nothing while the service reads history, and nothing while an entry
    /// is being handled.
    pub fn next_word(&self) -> Option<TimerWord> {
        if self.held || self.handling || self.saved {
            return None;
        }
        if self.cancels_len > 0 {
            let correlation_id = *self.cancels.get(self.cancels_head)?;
            return Some(TimerWord::Cancel { correlation_id });
        }
        let index = self.first_unsent()?;
        Some(TimerWord::Schedule {
            correlation_id: *self.now.ids.get(index)?,
            deadline: *self.now.deadlines.get(index)?,
        })
    }

    /// Takes `word` off what is still to tell, once the consensus module stream has
    /// taken its message: the oldest cancel held, when it is that one; the mark of
    /// a timer that is pending with that deadline still. A timer that has since
    /// been scheduled for another deadline stays to be told, and a word that is
    /// neither changes nothing.
    pub fn told(&mut self, word: TimerWord) {
        match word {
            TimerWord::Cancel { correlation_id } => {
                if self.cancels_len > 0
                    && self.cancels.get(self.cancels_head) == Some(&correlation_id)
                {
                    self.cancels_head = (self.cancels_head + 1) % MAX_UNSENT_TIMER_CANCELS;
                    self.cancels_len -= 1;
                }
            }
            TimerWord::Schedule {
                correlation_id,
                deadline,
            } => {
                if let Ok(index) = self.now.find(correlation_id)
                    && self.now.deadlines.get(index) == Some(&deadline)
                {
                    let first = self.first_unsent();
                    if let Some(unsent) = self.now.unsent.get_mut(index) {
                        *unsent = false;
                    }
                    if first == Some(index) {
                        self.scan_from = index + 1;
                    }
                }
            }
        }
    }
}

// ---- the file of a member's log's recordings -------------------------------------------

/// Where the file of a member's log's recordings is explained.
const LOG_RECORDINGS_DOC: &str = crate::doc_url!("reference/cluster", "the-logs-recordings");

/// What the name of a member's file of its log's recordings begins with, in its
/// driver's directory; the member's id in decimal follows (`spec/cluster.md`, "The
/// log's recordings"; ADR 0103).
pub const LOG_RECORDINGS_FILE_PREFIX: &str = "log-recordings-";

/// What the name the file is written under ends with, before it is renamed.
pub const LOG_RECORDINGS_TMP_SUFFIX: &str = ".tmp";

/// The file's magic, `CVLYLREC`.
pub const LOG_RECORDINGS_MAGIC: [u8; 8] = *b"CVLYLREC";

/// The file's version.
pub const LOG_RECORDINGS_VERSION: i32 = 0;

/// The length of the file's header.
pub const LOG_RECORDINGS_HEADER_LENGTH: usize = 40;

/// The length of one entry.
pub const LOG_RECORDING_ENTRY_LENGTH: usize = 24;

/// The most entries a file holds: the 1,024 recordings a member keeps and its
/// recording of a catch-up's replay.
pub const MAX_LOG_RECORDINGS: usize = 1025;

/// The length of the longest file.
pub const MAX_LOG_RECORDINGS_LENGTH: usize =
    LOG_RECORDINGS_HEADER_LENGTH + MAX_LOG_RECORDINGS * LOG_RECORDING_ENTRY_LENGTH;

/// One recording that holds a member's log below its live recording.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LogRecording {
    /// The recording's id in the member's driver's catalog.
    pub recording_id: i64,
    /// The position its first frame is at.
    pub start_position: i64,
    /// The position it stopped at, or, for a recording still being made, the position
    /// it had synced when the file was written.
    pub stop_position: i64,
}

/// Why a file of a member's log's recordings was refused: the checks of
/// `spec/cluster.md`, "What a reader rejects", for that file, in their order, and
/// [`LogRecordingsError::reason`] their names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LogRecordingsError {
    /// Fewer than [`LOG_RECORDINGS_HEADER_LENGTH`] bytes.
    TooShort {
        /// The length found.
        length: usize,
    },
    /// The magic is not [`LOG_RECORDINGS_MAGIC`].
    Magic,
    /// The version is not [`LOG_RECORDINGS_VERSION`].
    Version {
        /// The version found.
        found: i32,
    },
    /// The member id is below 0, or is not the one the file's name gives.
    Member {
        /// The member id found.
        found: i32,
        /// The id in the file's name.
        expected: i32,
    },
    /// The entry count is below 0 or above [`MAX_LOG_RECORDINGS`], or the length is
    /// not the header's and that many entries'.
    Length {
        /// The entry count found.
        count: i32,
        /// The length found.
        length: usize,
    },
    /// The live recording id is below 0, or the live start position is below 0 or
    /// not a multiple of 32.
    Live {
        /// The live recording id found.
        recording_id: i64,
        /// The live start position found.
        start_position: i64,
    },
    /// An entry's recording id is below 0; its start position is below 0, not a
    /// multiple of 32 or below the start position of the entry before it; or its
    /// stop position is not a multiple of 32 or not above its start position.
    Entry {
        /// Which entry, counting from 0.
        index: usize,
    },
}

impl LogRecordingsError {
    /// The reason's name in the spec and the vectors.
    pub const fn reason(self) -> &'static str {
        match self {
            LogRecordingsError::TooShort { .. } => "recordings-too-short",
            LogRecordingsError::Magic => "recordings-magic",
            LogRecordingsError::Version { .. } => "recordings-version",
            LogRecordingsError::Member { .. } => "recordings-member",
            LogRecordingsError::Length { .. } => "recordings-length",
            LogRecordingsError::Live { .. } => "recordings-live",
            LogRecordingsError::Entry { .. } => "recordings-entry",
        }
    }

    /// What the check found, in words and with no advice. [`Display`](fmt::Display)
    /// adds what a reader of the file does next, and that is not what a writer does:
    /// when [`write_log_recordings`] refuses, the entries are the writer's own and no
    /// other process wrote them, so a writer says this and its own remedy.
    pub const fn found(self) -> LogRecordingsFound {
        LogRecordingsFound(self)
    }
}

/// What a check of a file of a member's log's recordings found, in words
/// ([`LogRecordingsError::found`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LogRecordingsFound(LogRecordingsError);

impl fmt::Display for LogRecordingsFound {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            LogRecordingsError::TooShort { length } => write!(
                f,
                "it is {length} bytes, fewer than its header's {LOG_RECORDINGS_HEADER_LENGTH}"
            ),
            LogRecordingsError::Magic => write!(f, "its first eight bytes are not `CVLYLREC`"),
            LogRecordingsError::Version { found } => write!(
                f,
                "its version is {found} and this reader knows {LOG_RECORDINGS_VERSION}"
            ),
            LogRecordingsError::Member { found, expected } => write!(
                f,
                "it names member {found} and its name gives member {expected}"
            ),
            LogRecordingsError::Length { count, length } => write!(
                f,
                "it counts {count} entries, of at most {MAX_LOG_RECORDINGS}, in {length} bytes, \
                 which is not {LOG_RECORDINGS_HEADER_LENGTH} and {LOG_RECORDING_ENTRY_LENGTH} \
                 for each"
            ),
            LogRecordingsError::Live {
                recording_id,
                start_position,
            } => write!(
                f,
                "its live recording is {recording_id} from position {start_position}, and an \
                 id is 0 or more and a position 0 or more and a multiple of 32"
            ),
            LogRecordingsError::Entry { index } => write!(
                f,
                "entry {index} has an id below 0, a position that is not a multiple of 32, a \
                 start below the entry before it, or a stop that is not above its start"
            ),
        }
    }
}

impl fmt::Display for LogRecordingsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the file of a cluster member's log's recordings was rejected ({}): {}",
            self.reason(),
            self.found()
        )?;
        // What a reader does next. Every reason but the version's is a file no member
        // of this version writes.
        if matches!(self, LogRecordingsError::Version { .. }) {
            write!(
                f,
                "; run the service and the member at versions that share one"
            )?;
        } else {
            write!(
                f,
                "; the member writes the file again when it next names a recording, so stop \
                 whatever else writes in the driver directory and open the log again"
            )?;
        }
        write!(f, "; see {LOG_RECORDINGS_DOC}")
    }
}

impl core::error::Error for LogRecordingsError {}

/// A file of a member's log's recordings, read and checked (`spec/cluster.md`, "The
/// log's recordings"): the member's live recording, and the recordings that hold its
/// log below it, in the order they begin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LogRecordings<'a> {
    member_id: i32,
    live_recording_id: i64,
    live_start_position: i64,
    /// The entries' bytes, a whole number of entries, each checked.
    entries: &'a [u8],
}

/// The `i32` at `at` of `bytes`, 0 when the bytes are not there.
fn i32_at(bytes: &[u8], at: usize) -> i32 {
    bytes
        .get(at..at.saturating_add(4))
        .and_then(|field| field.try_into().ok())
        .map_or(0, i32::from_le_bytes)
}

/// The `i64` at `at` of `bytes`, 0 when the bytes are not there.
fn i64_at(bytes: &[u8], at: usize) -> i64 {
    bytes
        .get(at..at.saturating_add(8))
        .and_then(|field| field.try_into().ok())
        .map_or(0, i64::from_le_bytes)
}

/// The key of a control toggle, the counter by which a command on a member's host
/// asks that member for a snapshot: the member's id and then the toggle's id, the
/// command's client id, little-endian (`spec/cluster.md`, "The control toggle").
///
/// ```
/// use cavalry_proto::cluster::{control_toggle_id, control_toggle_key};
///
/// let key = control_toggle_key(2, 77);
/// assert_eq!(key, [2, 0, 0, 0, 77, 0, 0, 0, 0, 0, 0, 0]);
/// assert_eq!(control_toggle_id(&key, 2), Some(77));
/// ```
pub fn control_toggle_key(member_id: i32, toggle_id: i64) -> [u8; CONTROL_TOGGLE_KEY_LENGTH] {
    let mut key = [0u8; CONTROL_TOGGLE_KEY_LENGTH];
    let (member, toggle) = key.split_at_mut(4);
    member.copy_from_slice(&member_id.to_le_bytes());
    toggle.copy_from_slice(&toggle_id.to_le_bytes());
    key
}

/// The id of the control toggle whose counter has the key `key`, when that toggle is
/// `member_id`'s: `None` for another member's, and for a key too short to be one. A
/// counters file's record holds a key with zero bytes after it, which are not read.
///
/// ```
/// use cavalry_proto::cluster::{control_toggle_id, control_toggle_key};
///
/// // A record's key: the toggle's 12 bytes, then zero bytes to 112.
/// let mut record = [0u8; 112];
/// record[..12].copy_from_slice(&control_toggle_key(2, 77));
/// assert_eq!(control_toggle_id(&record, 2), Some(77));
/// // Another member's toggle, and a key that is no toggle's.
/// assert_eq!(control_toggle_id(&record, 1), None);
/// assert_eq!(control_toggle_id(&record[..8], 2), None);
/// ```
pub fn control_toggle_id(key: &[u8], member_id: i32) -> Option<i64> {
    let member = key.get(..4)?;
    let toggle = key.get(4..CONTROL_TOGGLE_KEY_LENGTH)?;
    (member == member_id.to_le_bytes()).then(|| i64_at(toggle, 0))
}

/// The entry in the bytes of `entry`.
fn log_recording(entry: &[u8; LOG_RECORDING_ENTRY_LENGTH]) -> LogRecording {
    LogRecording {
        recording_id: i64_at(entry, 0),
        start_position: i64_at(entry, 8),
        stop_position: i64_at(entry, 16),
    }
}

impl<'a> LogRecordings<'a> {
    /// Reads the file's `bytes`, of the member `member_id` whose id the file's name
    /// gives, running the checks of "What a reader rejects" in their order.
    pub fn read(bytes: &'a [u8], member_id: i32) -> Result<Self, LogRecordingsError> {
        let length = bytes.len();
        if length < LOG_RECORDINGS_HEADER_LENGTH {
            return Err(LogRecordingsError::TooShort { length });
        }
        if bytes.get(..8) != Some(&LOG_RECORDINGS_MAGIC[..]) {
            return Err(LogRecordingsError::Magic);
        }
        let version = i32_at(bytes, 8);
        if version != LOG_RECORDINGS_VERSION {
            return Err(LogRecordingsError::Version { found: version });
        }
        let found = i32_at(bytes, 12);
        if found < 0 || found != member_id {
            return Err(LogRecordingsError::Member {
                found,
                expected: member_id,
            });
        }
        let count = i32_at(bytes, 32);
        let entries = usize::try_from(count)
            .ok()
            .filter(|count| *count <= MAX_LOG_RECORDINGS)
            .and_then(|count| {
                let end = LOG_RECORDINGS_HEADER_LENGTH + count * LOG_RECORDING_ENTRY_LENGTH;
                (end == length)
                    .then(|| bytes.get(LOG_RECORDINGS_HEADER_LENGTH..end))
                    .flatten()
            })
            .ok_or(LogRecordingsError::Length { count, length })?;
        let live_recording_id = i64_at(bytes, 16);
        let live_start_position = i64_at(bytes, 24);
        if live_recording_id < 0 || live_start_position < 0 || live_start_position % 32 != 0 {
            return Err(LogRecordingsError::Live {
                recording_id: live_recording_id,
                start_position: live_start_position,
            });
        }
        let mut before = 0;
        let (whole, _) = entries.as_chunks::<LOG_RECORDING_ENTRY_LENGTH>();
        for (index, entry) in whole.iter().enumerate() {
            let entry = log_recording(entry);
            let valid = entry.recording_id >= 0
                && entry.start_position >= before
                && entry.start_position % 32 == 0
                && entry.stop_position % 32 == 0
                && entry.stop_position > entry.start_position;
            if !valid {
                return Err(LogRecordingsError::Entry { index });
            }
            before = entry.start_position;
        }
        Ok(Self {
            member_id,
            live_recording_id,
            live_start_position,
            entries,
        })
    }

    /// The member whose log this is.
    pub const fn member_id(&self) -> i32 {
        self.member_id
    }

    /// The recording the member records the live log into: the id it stores in
    /// `cluster.log_recording_id` once it has written this file.
    pub const fn live_recording_id(&self) -> i64 {
        self.live_recording_id
    }

    /// Where the live recording begins.
    pub const fn live_start_position(&self) -> i64 {
        self.live_start_position
    }

    /// How many recordings the file lists below the live one.
    pub const fn len(&self) -> usize {
        self.entries.len() / LOG_RECORDING_ENTRY_LENGTH
    }

    /// Whether the file lists no recording below the live one.
    pub const fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The recordings below the live one, in the order they begin.
    pub fn entries(&self) -> impl Iterator<Item = LogRecording> + '_ {
        self.entries
            .as_chunks::<LOG_RECORDING_ENTRY_LENGTH>()
            .0
            .iter()
            .map(log_recording)
    }

    /// The recording `position` is read from: the first the file lists whose start is
    /// at or below the position and whose stop is above it, and the live recording
    /// when none is so (`spec/cluster.md`, "The log"). The live recording is the
    /// answer for a position below everything the file lists too, which the driver
    /// then refuses a replay of.
    pub fn recording_at(&self, position: i64) -> i64 {
        self.entries()
            .find(|entry| entry.start_position <= position && position < entry.stop_position)
            .map_or(self.live_recording_id, |entry| entry.recording_id)
    }
}

/// Writes a file of the log's recordings of member `member_id` into `out` and returns
/// its length: the live recording, where it begins, and `entries`, the recordings
/// below it in the order they begin. What is written is read back through
/// [`LogRecordings::read`], so a writer is refused whatever a reader would refuse,
/// with the same reason; more than [`MAX_LOG_RECORDINGS`] entries, or an `out` too
/// short for them, is [`LogRecordingsError::Length`].
pub fn write_log_recordings(
    out: &mut [u8],
    member_id: i32,
    live_recording_id: i64,
    live_start_position: i64,
    entries: impl IntoIterator<Item = LogRecording>,
) -> Result<usize, LogRecordingsError> {
    let capacity = out.len();
    let mut count: usize = 0;
    let mut at = LOG_RECORDINGS_HEADER_LENGTH;
    for entry in entries {
        let slot = (count < MAX_LOG_RECORDINGS)
            .then(|| out.get_mut(at..at + LOG_RECORDING_ENTRY_LENGTH))
            .flatten();
        let Some(slot) = slot else {
            return Err(LogRecordingsError::Length {
                count: i32::try_from(count.saturating_add(1)).unwrap_or(i32::MAX),
                length: capacity,
            });
        };
        let (id, positions) = slot.split_at_mut(8);
        let (start, stop) = positions.split_at_mut(8);
        id.copy_from_slice(&entry.recording_id.to_le_bytes());
        start.copy_from_slice(&entry.start_position.to_le_bytes());
        stop.copy_from_slice(&entry.stop_position.to_le_bytes());
        count += 1;
        at += LOG_RECORDING_ENTRY_LENGTH;
    }
    // `count` is at most `MAX_LOG_RECORDINGS`, which fits an `i32`.
    let entry_count = i32::try_from(count).unwrap_or(i32::MAX);
    let Some(header) = out.get_mut(..LOG_RECORDINGS_HEADER_LENGTH) else {
        return Err(LogRecordingsError::Length {
            count: entry_count,
            length: capacity,
        });
    };
    header.fill(0);
    let fields: [(usize, &[u8]); 6] = [
        (0, &LOG_RECORDINGS_MAGIC),
        (8, &LOG_RECORDINGS_VERSION.to_le_bytes()),
        (12, &member_id.to_le_bytes()),
        (16, &live_recording_id.to_le_bytes()),
        (24, &live_start_position.to_le_bytes()),
        (32, &entry_count.to_le_bytes()),
    ];
    for (offset, field) in fields {
        if let Some(slot) = header.get_mut(offset..offset + field.len()) {
            slot.copy_from_slice(field);
        }
    }
    LogRecordings::read(out.get(..at).unwrap_or(&[]), member_id)?;
    Ok(at)
}
