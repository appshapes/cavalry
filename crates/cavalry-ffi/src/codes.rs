//! The header's defines: the ABI version, the Rust API's public constants, the six
//! result codes of a claim or an offer, the error codes `cavalry_errcode` returns, why
//! a client closed, why a replay ended, what a committed entry is, what became of a
//! service's reply and what a service's handler does with its entry (`spec/c-abi.md`,
//! "Result codes", "Error codes" and "Constants"). cbindgen writes each as a `#define`.

use std::ffi::c_int;

/// This page's version: the header's `CAVALRY_ABI_VERSION`, which
/// `cavalry_context_init` passes to `cavalry_context_init_v` and the library compares
/// with its own.
pub const CAVALRY_ABI_VERSION: c_int = 9;
/// The environment variable a context's default directory reads.
pub const CAVALRY_DIR_ENV: &str = "CAVALRY_DIR";
/// The images a subscription holds at most.
pub const CAVALRY_MAX_IMAGES: usize = 256;
/// The `cavalry:ipc` stream a committed log's replay is played into
/// (`spec/cluster.md`, "Members and streams").
pub const CAVALRY_SERVICE_LOG_STREAM_ID: i32 = 104;
// The literal is what cbindgen writes in the header; this holds it to the Rust API's.
const _: () = assert!(CAVALRY_SERVICE_LOG_STREAM_ID == cavalry_client::SERVICE_LOG_STREAM_ID);
/// No position: a replay from the recording's start, a fault without one.
pub const CAVALRY_NULL_POSITION: i64 = -1;
/// A replay to the recording's extent as it stands.
pub const CAVALRY_NULL_LENGTH: i64 = -1;
/// A replay that follows a live recording.
pub const CAVALRY_FOLLOW_LENGTH: i64 = i64::MAX;

/// A claim or an offer: no subscriber has a position on the stream and no recording is
/// live.
pub const CAVALRY_PUBLICATION_NOT_CONNECTED: i64 = -1;
/// A claim or an offer: the slowest subscriber is a publication window behind.
pub const CAVALRY_PUBLICATION_BACK_PRESSURED: i64 = -2;
/// A claim or an offer: the term rotated under the claim; try again at once.
pub const CAVALRY_PUBLICATION_ADMIN_ACTION: i64 = -3;
/// A claim or an offer: the client this publication belongs to is closed.
pub const CAVALRY_PUBLICATION_CLOSED: i64 = -4;
/// A claim or an offer: the stream reached the largest position its term length allows.
pub const CAVALRY_PUBLICATION_MAX_POSITION_EXCEEDED: i64 = -5;
/// A claim or an offer: the thread's error is set; `cavalry_errcode` says what.
pub const CAVALRY_PUBLICATION_ERROR: i64 = -6;

/// No failure yet on this thread.
pub const CAVALRY_ERR_NONE: c_int = 0;
/// The driver's refusal, `spec/client-protocol.md`'s code 1.
pub const CAVALRY_ERR_INVALID_CHANNEL: c_int = 1;
/// The driver's refusal, code 2.
pub const CAVALRY_ERR_UNKNOWN_SUBSCRIPTION: c_int = 2;
/// The driver's refusal, code 3.
pub const CAVALRY_ERR_UNKNOWN_PUBLICATION: c_int = 3;
/// The driver's refusal, code 4.
pub const CAVALRY_ERR_CHANNEL_ENDPOINT_ERROR: c_int = 4;
/// The driver's refusal, code 6.
pub const CAVALRY_ERR_UNKNOWN_COMMAND_TYPE: c_int = 6;
/// The driver's refusal, code 7.
pub const CAVALRY_ERR_MALFORMED_COMMAND: c_int = 7;
/// The driver's refusal, code 9.
pub const CAVALRY_ERR_UNKNOWN_HOST: c_int = 9;
/// The driver's refusal, code 10.
pub const CAVALRY_ERR_RESOURCE_TEMPORARILY_UNAVAILABLE: c_int = 10;
/// The driver's refusal, code 11.
pub const CAVALRY_ERR_GENERIC_ERROR: c_int = 11;
/// The driver's refusal, code 12.
pub const CAVALRY_ERR_STORAGE_SPACE: c_int = 12;
/// The driver's refusal, code 20.
pub const CAVALRY_ERR_NO_PUBLICATION_TO_RECORD: c_int = 20;
/// The driver's refusal, code 21.
pub const CAVALRY_ERR_UNKNOWN_RECORDING: c_int = 21;
/// The driver's refusal, code 22.
pub const CAVALRY_ERR_ALREADY_RECORDING: c_int = 22;
/// The driver's refusal, code 23.
pub const CAVALRY_ERR_POSITION_OUT_OF_RANGE: c_int = 23;
/// The driver's refusal, code 24.
pub const CAVALRY_ERR_RECORDING_BUSY: c_int = 24;
/// No driver at the directory.
pub const CAVALRY_ERR_NOT_FOUND: c_int = 100;
/// The driver at the directory closed, or its heartbeat is stale.
pub const CAVALRY_ERR_DRIVER_GONE: c_int = 101;
/// The client is closed; `cavalry_closed` says why.
pub const CAVALRY_ERR_CLOSED: c_int = 102;
/// The client holds as many subscriptions as the driver allows.
pub const CAVALRY_ERR_SUBSCRIPTIONS_FULL: c_int = 103;
/// The client follows as many replays as the driver allows at once.
pub const CAVALRY_ERR_REPLAYS_FULL: c_int = 104;
/// The client has as many replay starts waiting as its queue holds.
pub const CAVALRY_ERR_REPLAY_QUEUE_FULL: c_int = 105;
/// A command went unanswered for the response timeout, 10 s.
pub const CAVALRY_ERR_RESPONSE_TIMEOUT: c_int = 106;
/// The command ring refused a write, or failed a check.
pub const CAVALRY_ERR_COMMAND_RING: c_int = 107;
/// The broadcast buffer failed a check.
pub const CAVALRY_ERR_BROADCAST: c_int = 108;
/// The counters file failed a check.
pub const CAVALRY_ERR_COUNTERS: c_int = 109;
/// A command could not be encoded: a channel or a name too long.
pub const CAVALRY_ERR_PROTOCOL: c_int = 110;
/// A log buffer failed a check, or could not be opened.
pub const CAVALRY_ERR_LOG: c_int = 111;
/// The driver answered with something this version does not understand.
pub const CAVALRY_ERR_DRIVER: c_int = 112;
/// The operating system refused a step.
pub const CAVALRY_ERR_IO: c_int = 113;
/// A refusal whose code is outside 1 to 99; the raw code is in the message.
pub const CAVALRY_ERR_REFUSED: c_int = 114;
/// A poll stopped on an image that failed a check; `cavalry_subscription_fault` says
/// which.
pub const CAVALRY_ERR_FAULT_IMAGE: c_int = 120;
/// A poll stopped because the subscription holds `CAVALRY_MAX_IMAGES` images and the
/// driver announced another.
pub const CAVALRY_ERR_FAULT_IMAGES_FULL: c_int = 121;
/// A poll stopped because the client is closed.
pub const CAVALRY_ERR_FAULT_CLOSED: c_int = 122;
/// A poll stopped because the driver could not make one or more of the subscription's
/// images since the poll before; the message says how many, the latest of the
/// driver's codes, and what to do. The subscription and the client go on (ADR 0190).
pub const CAVALRY_ERR_FAULT_IMAGE_REFUSED: c_int = 123;
/// A poll stopped because an image went with messages unread, from the position that
/// `cavalry_subscription_fault` gives; neither they nor any sent later are delivered.
/// The subscription and the client go on: poll on (ADR 0220).
pub const CAVALRY_ERR_FAULT_IMAGE_UNREAD: c_int = 124;
/// A poll stopped because an image went before its end of stream was seen: all was read
/// up to the position, and the publisher may have sent more; what came behind a gap is
/// not delivered. The subscription and the client go on: poll on (ADR 0220).
pub const CAVALRY_ERR_FAULT_IMAGE_END_NOT_SEEN: c_int = 125;
/// A message longer than the publication allows; the message names the length and
/// the limit.
pub const CAVALRY_ERR_TOO_LONG: c_int = 130;
/// A null handle or a null required pointer.
pub const CAVALRY_ERR_NULL: c_int = 131;
/// A claim is outstanding on the publication, so the call is refused until its commit
/// or abort.
pub const CAVALRY_ERR_CLAIM_OUTSTANDING: c_int = 132;
/// The claim struct names no claim outstanding on its publication.
pub const CAVALRY_ERR_NO_CLAIM: c_int = 133;
/// The call came from inside the handle's own fragment handler, or, for a function
/// that takes a client, from inside the handler of a cluster service whose poll holds
/// that client.
pub const CAVALRY_ERR_POLLING: c_int = 134;
/// The header the program was built against is another version than the library's.
pub const CAVALRY_ERR_ABI_VERSION: c_int = 135;
/// A channel that is not UTF-8.
pub const CAVALRY_ERR_NOT_UTF8: c_int = 136;
/// An empty directory.
pub const CAVALRY_ERR_EMPTY_DIR: c_int = 137;
/// `cavalry_committed_log_entry_position` on a header that carries no position: one a
/// subscription's poll or a cluster session's handed its handler.
pub const CAVALRY_ERR_NO_POSITION: c_int = 138;
/// A header of another kind than the function reads: `cavalry_header_values` on a
/// cluster session's or a cluster service's, which carries no frame's fields,
/// `cavalry_cluster_reply_values` on any header but a cluster session's, which carries
/// no reply's values, or `cavalry_cluster_entry_values` on any header but a cluster
/// service's, which carries no entry's values.
pub const CAVALRY_ERR_WRONG_HEADER: c_int = 139;
/// A cluster session's connect: the members string failed a check.
pub const CAVALRY_ERR_CLUSTER_MEMBERS: c_int = 140;
/// A cluster session's connect: the leader refused it; its reason is in the message.
pub const CAVALRY_ERR_CLUSTER_REFUSED: c_int = 141;
/// A cluster session's connect: the cluster speaks another major protocol version.
pub const CAVALRY_ERR_CLUSTER_VERSION: c_int = 142;
/// A cluster session's connect: no member opened a session in 20 s.
pub const CAVALRY_ERR_CLUSTER_CONNECT_TIMEOUT: c_int = 143;
/// A cluster service's poll: a committed entry is no entry of this version's cluster
/// protocol; its position is in the message and in `cavalry_cluster_service_fault`.
pub const CAVALRY_ERR_CLUSTER_ENTRY: c_int = 144;
/// `cavalry_cluster_service_reply` or `cavalry_cluster_service_action` from outside the
/// service's fragment handler, where no entry is being handled.
pub const CAVALRY_ERR_CLUSTER_NO_ENTRY: c_int = 145;
/// `cavalry_cluster_service_action` with a value that is none of `CAVALRY_ACTION_ABORT`,
/// `CAVALRY_ACTION_BREAK` and `CAVALRY_ACTION_CONTINUE`.
pub const CAVALRY_ERR_CLUSTER_ACTION: c_int = 146;
/// `cavalry_cluster_service_snapshot` where no snapshot is due: the last entry of the
/// service's last poll was not a request for a snapshot that the handler took.
pub const CAVALRY_ERR_CLUSTER_NO_SNAPSHOT_DUE: c_int = 147;
/// `cavalry_cluster_service_snapshot` with a state longer than one snapshot holds,
/// 1 GiB; both lengths are in the message, and nothing was written.
pub const CAVALRY_ERR_CLUSTER_SNAPSHOT_TOO_LONG: c_int = 148;
/// `cavalry_cluster_service_snapshot` gave the snapshot up at one of its steps, which
/// the message names; the service is as it was, and the snapshot is still due.
pub const CAVALRY_ERR_CLUSTER_SNAPSHOT_FAILED: c_int = 149;
/// `cavalry_cluster_service_restore` after the service began: a poll opened its
/// member's log, or an earlier call answered where it starts.
pub const CAVALRY_ERR_CLUSTER_RESTORE_TOO_LATE: c_int = 150;

/// Why a client closed: `cavalry_close` was called.
pub const CAVALRY_CLOSED_BY_USER: i32 = 1;
/// Why a client closed: the driver closed.
pub const CAVALRY_CLOSED_DRIVER_CLOSED: i32 = 2;
/// Why a client closed: the driver's heartbeat went stale.
pub const CAVALRY_CLOSED_DRIVER_TIMEOUT: i32 = 3;
/// Why a client closed: the driver timed this client out, or another driver has
/// started in its directory (ADR 0186).
pub const CAVALRY_CLOSED_CLIENT_TIMEOUT: i32 = 4;
/// Why a client closed: the broadcast buffer lapped this client.
pub const CAVALRY_CLOSED_LAPPED: i32 = 5;
/// Why a client closed: a file or an event failed a check.
pub const CAVALRY_CLOSED_CORRUPT: i32 = 6;
/// Why a client closed: images were announced faster than a subscription polled.
pub const CAVALRY_CLOSED_OVERRUN: i32 = 7;

/// Why a replay ended: it reached the end of what it was asked to play.
pub const CAVALRY_REPLAY_STOP_ENDED: i32 = 0;
/// Why a replay ended: `cavalry_stop_replay` was called.
pub const CAVALRY_REPLAY_STOP_STOPPED: i32 = 1;
/// Why a replay ended: its publication was not connected.
pub const CAVALRY_REPLAY_STOP_NOT_CONNECTED: i32 = 2;
/// Why a replay ended: the driver failed to play it.
pub const CAVALRY_REPLAY_STOP_FAILED: i32 = 3;

/// A committed entry: a session's message. Its payload is the handler's `buffer` and
/// `length`; a session id of −1 is a message the leader's own process appended.
pub const CAVALRY_CLUSTER_ENTRY_SESSION_MESSAGE: i32 = 1;
/// A committed entry: a session opened.
pub const CAVALRY_CLUSTER_ENTRY_SESSION_OPEN: i32 = 2;
/// A committed entry: a session closed; `timed_out` says whether the leader closed it.
pub const CAVALRY_CLUSTER_ENTRY_SESSION_CLOSE: i32 = 3;
/// A committed entry: a leadership term began, led by `leader_member_id`.
pub const CAVALRY_CLUSTER_ENTRY_NEW_LEADERSHIP_TERM: i32 = 4;
/// A committed entry that a service of this version does nothing with: a cluster
/// action that suspends or resumes, or a membership change event.
pub const CAVALRY_CLUSTER_ENTRY_OTHER: i32 = 5;
/// A committed entry: the leader asks for a snapshot here. The poll ends after it, and
/// the program gives its state to `cavalry_cluster_service_snapshot` before its next
/// poll, or polls on and takes none. 6, after `CAVALRY_CLUSTER_ENTRY_OTHER`, which
/// version 5 of the ABI handed this entry over as.
pub const CAVALRY_CLUSTER_ENTRY_SNAPSHOT: i32 = 6;
/// A committed entry: a timer of the program's is handed over, with its id in
/// `correlation_id`. Its event is in the log at or after its deadline, and the
/// handler is handed it once, at one position beside every member. 7, after the
/// kinds of version 6, which handed every timer event over as
/// `CAVALRY_CLUSTER_ENTRY_OTHER`.
pub const CAVALRY_CLUSTER_ENTRY_TIMER: i32 = 7;

/// A schedule of a timer: the timer is pending with the deadline given.
pub const CAVALRY_CLUSTER_TIMER_SCHEDULED: c_int = 1;
/// A schedule of a timer: the service holds 1,024 pending timers and the id is none
/// of them, so nothing changed. A program with more deadlines than that keeps them
/// in its own state and schedules one timer for the earliest.
pub const CAVALRY_CLUSTER_TIMER_REFUSED: c_int = 2;

/// A service's start: the driver hosts no cluster member that has a log yet. Call
/// `cavalry_cluster_service_restore` again before the first poll.
pub const CAVALRY_CLUSTER_RESTORED_NO_MEMBER: c_int = 1;
/// A service's start: the member lists no snapshot of a service, or the one it lists
/// could not be taken; the polls read the log from position 0.
pub const CAVALRY_CLUSTER_RESTORED_FROM_START: c_int = 2;
/// A service's start: the program's state at the snapshot is in `*state` and
/// `*length`, and the polls read the log from the snapshot's position.
pub const CAVALRY_CLUSTER_RESTORED_STATE: c_int = 3;

/// A service's reply: it is on its way to the session, or an earlier handling of the
/// same entry sent it.
pub const CAVALRY_CLUSTER_REPLY_SENT: c_int = 1;
/// A service's reply: this service does not answer the entry. Nothing to do.
pub const CAVALRY_CLUSTER_REPLY_NOT_ANSWERING: c_int = 2;
/// A service's reply: the session's response channel did not take it now. Abort the
/// entry with `cavalry_cluster_service_action`, and the next poll hands it over again.
pub const CAVALRY_CLUSTER_REPLY_RETRY: c_int = 3;
/// A service's reply: it is lost, and counted in `cluster.replies_dropped`.
pub const CAVALRY_CLUSTER_REPLY_DROPPED: c_int = 4;
/// A service's reply: no session with that id is open in the log at this entry.
pub const CAVALRY_CLUSTER_REPLY_NO_SESSION: c_int = 5;
/// A service's reply: it is longer than one frame carries, 1,344 bytes; the thread's
/// error is `CAVALRY_ERR_TOO_LONG`, with both lengths in the message.
pub const CAVALRY_CLUSTER_REPLY_TOO_LONG: c_int = 6;

/// A service's handler: the entry is not taken, the poll ends, and the next poll
/// begins with the same entry.
pub const CAVALRY_ACTION_ABORT: i32 = 1;
/// A service's handler: the entry is taken and the poll ends after it.
pub const CAVALRY_ACTION_BREAK: i32 = 2;
/// A service's handler: the entry is taken and the poll goes on, which is what a
/// handler that does not call `cavalry_cluster_service_action` does.
/// There is no action 3.
pub const CAVALRY_ACTION_CONTINUE: i32 = 4;

/// The header's BEGIN flag: the first fragment of a message.
pub const CAVALRY_FLAGS_BEGIN: u8 = 0x80;
/// The header's END flag: the last fragment of a message.
pub const CAVALRY_FLAGS_END: u8 = 0x40;
/// The header's EOS flag: the end of the stream.
pub const CAVALRY_FLAGS_EOS: u8 = 0x20;
/// BEGIN and END together: a message in one frame.
pub const CAVALRY_FLAGS_UNFRAGMENTED: u8 = 0xC0;
/// The header's type for a padding frame.
pub const CAVALRY_FRAME_TYPE_PAD: u16 = 0;
/// The header's type for a data frame.
pub const CAVALRY_FRAME_TYPE_DATA: u16 = 1;
