//! The calling thread's last error: a code and a message in a fixed buffer, set by every
//! function that fails and read by `cavalry_errcode` and `cavalry_errmsg`
//! (`spec/c-abi.md`, "Error codes" and "The message"). Nothing here allocates: the
//! message is formatted into the buffer, and a message longer than the buffer keeps its
//! head, `...` and its tail from the last `; see `, so the docs anchor survives.

use std::cell::RefCell;
use std::ffi::{c_char, c_int};
use std::fmt::{self, Write};

use cavalry_client::{ClientError, ClusterError, Fault, Offer};

use crate::codes::*;

/// The buffer's size: at most `BUFFER - 1` bytes of message, then the NUL.
pub(crate) const BUFFER: usize = 512;
/// The tail kept while a long message is formatted: its last bytes, in a ring.
const TAIL: usize = 128;
const ELLIPSIS: &[u8] = b"...";
const SEE: &[u8] = b"; see ";

struct State {
    code: c_int,
    /// The message, NUL-terminated inside the buffer.
    buffer: [u8; BUFFER],
}

thread_local! {
    static ERROR: RefCell<State> = const { RefCell::new(State { code: CAVALRY_ERR_NONE, buffer: [0; BUFFER] }) };
}

/// Formats a message into the head and the tail ring without allocating.
struct Writer {
    head: [u8; BUFFER - 1],
    head_len: usize,
    ring: [u8; TAIL],
    /// Bytes written in all; the ring holds the last `min(total, TAIL)` of them, with
    /// the newest at `total % TAIL`.
    total: usize,
}

impl Writer {
    const fn new() -> Self {
        Self {
            head: [0; BUFFER - 1],
            head_len: 0,
            ring: [0; TAIL],
            total: 0,
        }
    }

    /// The last `min(total, TAIL)` bytes, in order, copied out of the ring.
    fn tail(&self, out: &mut [u8; TAIL]) -> usize {
        let len = self.total.min(TAIL);
        let start = self.total % TAIL;
        for (i, slot) in out.iter_mut().enumerate().take(len) {
            *slot = self.ring[(start + TAIL - len + i) % TAIL];
        }
        len
    }

    /// Writes the message, whole or cut, NUL-terminated, into `buffer`.
    fn finish(&self, buffer: &mut [u8; BUFFER]) {
        if self.total < BUFFER {
            buffer[..self.head_len].copy_from_slice(&self.head[..self.head_len]);
            buffer[self.head_len] = 0;
            return;
        }
        let mut last = [0u8; TAIL];
        let last_len = self.tail(&mut last);
        // The tail: from the last `; see ` when that part fits the ring, else the
        // ring's bytes, moved forward to the start of a UTF-8 sequence.
        let mut tail_start = 0;
        if let Some(at) = rfind(&last[..last_len], SEE) {
            tail_start = at;
        }
        while tail_start < last_len && !is_boundary(last[tail_start]) {
            tail_start += 1;
        }
        let tail = &last[tail_start..last_len];
        let mut head_len = (BUFFER - 1).saturating_sub(ELLIPSIS.len() + tail.len());
        head_len = head_len.min(self.head_len);
        while head_len > 0 && !is_boundary(self.head[head_len]) {
            head_len -= 1;
        }
        let mut at = 0;
        buffer[at..at + head_len].copy_from_slice(&self.head[..head_len]);
        at += head_len;
        buffer[at..at + ELLIPSIS.len()].copy_from_slice(ELLIPSIS);
        at += ELLIPSIS.len();
        buffer[at..at + tail.len()].copy_from_slice(tail);
        at += tail.len();
        buffer[at] = 0;
    }
}

/// Whether a byte begins a UTF-8 sequence (or is ASCII).
const fn is_boundary(byte: u8) -> bool {
    byte & 0xC0 != 0x80
}

fn rfind(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.len() > haystack.len() {
        return None;
    }
    (0..=haystack.len() - needle.len())
        .rev()
        .find(|&i| &haystack[i..i + needle.len()] == needle)
}

impl Write for Writer {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for &byte in s.as_bytes() {
            if self.head_len < BUFFER - 1 {
                self.head[self.head_len] = byte;
                self.head_len += 1;
            }
            self.ring[self.total % TAIL] = byte;
            self.total += 1;
        }
        Ok(())
    }
}

/// Sets the thread's error to `code` with the formatted message.
pub(crate) fn set(code: c_int, message: fmt::Arguments<'_>) {
    let mut writer = Writer::new();
    // Formatting into a fixed writer cannot fail.
    let _ = writer.write_fmt(message);
    ERROR.with(|state| {
        let mut state = state.borrow_mut();
        state.code = code;
        writer.finish(&mut state.buffer);
    });
}

/// Sets the thread's error from a client error: the driver's code on its value for a
/// refusal from 1 to 99, else the client's kind.
pub(crate) fn set_client(error: &ClientError) {
    let code = match error {
        ClientError::NotFound { .. } => CAVALRY_ERR_NOT_FOUND,
        ClientError::DriverGone { .. } => CAVALRY_ERR_DRIVER_GONE,
        ClientError::Closed(_) => CAVALRY_ERR_CLOSED,
        ClientError::Refused { raw_code, .. } => {
            if (1..=99).contains(raw_code) {
                *raw_code
            } else {
                CAVALRY_ERR_REFUSED
            }
        }
        ClientError::SubscriptionsFull { .. } => CAVALRY_ERR_SUBSCRIPTIONS_FULL,
        ClientError::ReplaysFull { .. } => CAVALRY_ERR_REPLAYS_FULL,
        ClientError::ReplayQueueFull { .. } => CAVALRY_ERR_REPLAY_QUEUE_FULL,
        // The code this answer had before the client named it, so that version 1 of
        // the ABI stands as it is; the message is the client's own. A code of its own,
        // and the call that holds an armed recording, come with the ABI's next version.
        ClientError::RecordingArmed { .. } => CAVALRY_ERR_DRIVER,
        ClientError::ResponseTimeout { .. } => CAVALRY_ERR_RESPONSE_TIMEOUT,
        ClientError::CommandRing(_) => CAVALRY_ERR_COMMAND_RING,
        ClientError::Broadcast(_) => CAVALRY_ERR_BROADCAST,
        ClientError::Counters(_) => CAVALRY_ERR_COUNTERS,
        ClientError::Protocol(_) => CAVALRY_ERR_PROTOCOL,
        ClientError::Log(_) => CAVALRY_ERR_LOG,
        ClientError::Driver { .. } => CAVALRY_ERR_DRIVER,
        ClientError::Io { .. } => CAVALRY_ERR_IO,
    };
    set(code, format_args!("{error}"));
}

/// Sets the thread's error from a cluster session's error or a cluster service's:
/// the session's own four kinds and the service's one on the cluster's codes, the
/// client's kind as [`set_client`] sets it, and a fault's as [`set_fault`] does
/// (`spec/c-abi.md`, "Error codes"). The four kinds of a service's snapshot and of
/// its start from one are on 147 to 150. Three of them have the ABI's own words, which
/// name the C call that was refused and the C calls that come before it, where the
/// Rust error's words name the Rust ones; a snapshot that failed has the Rust error's
/// own, which name its step and what the operator does, in no language's calls.
pub(crate) fn set_cluster(error: &ClusterError) {
    let code = match error {
        ClusterError::Client(error) => return set_client(error),
        ClusterError::Egress(fault) | ClusterError::Log(fault) => {
            set_fault(fault);
            return;
        }
        ClusterError::Members(_) => CAVALRY_ERR_CLUSTER_MEMBERS,
        ClusterError::Refused { .. } => CAVALRY_ERR_CLUSTER_REFUSED,
        ClusterError::Version { .. } => CAVALRY_ERR_CLUSTER_VERSION,
        ClusterError::ConnectTimeout { .. } => CAVALRY_ERR_CLUSTER_CONNECT_TIMEOUT,
        ClusterError::Entry { .. } => CAVALRY_ERR_CLUSTER_ENTRY,
        ClusterError::SnapshotFailed { .. } => CAVALRY_ERR_CLUSTER_SNAPSHOT_FAILED,
        ClusterError::NoSnapshotDue => {
            set(
                CAVALRY_ERR_CLUSTER_NO_SNAPSHOT_DUE,
                format_args!(
                    "cavalry_cluster_service_snapshot refused (no-snapshot-due): no snapshot \
                     is due; call it after a poll whose last entry was \
                     CAVALRY_CLUSTER_ENTRY_SNAPSHOT, while \
                     cavalry_cluster_service_snapshot_due answers true, and before the next \
                     poll; see {DOC}#a-services-snapshot-and-its-start"
                ),
            );
            return;
        }
        ClusterError::SnapshotTooLong { found, limit } => {
            set(
                CAVALRY_ERR_CLUSTER_SNAPSHOT_TOO_LONG,
                format_args!(
                    "cavalry_cluster_service_snapshot refused (snapshot-too-long): the state \
                     is {found} bytes and one snapshot holds {limit}; give the service a \
                     state of at most {limit} bytes; nothing was written, and the snapshot \
                     is due until the next poll; see {DOC}#a-services-snapshot-and-its-start"
                ),
            );
            return;
        }
        ClusterError::RestoreTooLate => {
            set(
                CAVALRY_ERR_CLUSTER_RESTORE_TOO_LATE,
                format_args!(
                    "cavalry_cluster_service_restore refused (restore-too-late): the service \
                     has begun, by a poll that opened its member's log or by an earlier \
                     restore; call it once, before the first poll, and again only while it \
                     answers CAVALRY_CLUSTER_RESTORED_NO_MEMBER; see \
                     {DOC}#a-services-snapshot-and-its-start"
                ),
            );
            return;
        }
    };
    set(code, format_args!("{error}"));
}

/// A fault's code, with nothing set. An image's has three, by its reason: the two of an
/// image that went before its stream was known to be read to its end (ADR 0220), and
/// `CAVALRY_ERR_FAULT_IMAGE` for a check that failed and for an image that was gone.
pub(crate) fn fault_code(fault: &Fault) -> c_int {
    match fault {
        Fault::Image {
            reason: Fault::UNREAD,
            ..
        } => CAVALRY_ERR_FAULT_IMAGE_UNREAD,
        Fault::Image {
            reason: Fault::END_NOT_SEEN,
            ..
        } => CAVALRY_ERR_FAULT_IMAGE_END_NOT_SEEN,
        Fault::Image { .. } => CAVALRY_ERR_FAULT_IMAGE,
        Fault::ImagesFull { .. } => CAVALRY_ERR_FAULT_IMAGES_FULL,
        Fault::ImageRefused { .. } => CAVALRY_ERR_FAULT_IMAGE_REFUSED,
        Fault::Closed => CAVALRY_ERR_FAULT_CLOSED,
    }
}

/// Sets the thread's error from a poll's fault and returns its code.
pub(crate) fn set_fault(fault: &Fault) -> c_int {
    let code = fault_code(fault);
    set(code, format_args!("{fault}"));
    code
}

/// The result code of a claim or an offer refusal; `TooLong` sets the thread's error.
pub(crate) fn offer_code(offer: &Offer) -> i64 {
    match offer {
        Offer::NotConnected => CAVALRY_PUBLICATION_NOT_CONNECTED,
        Offer::BackPressured => CAVALRY_PUBLICATION_BACK_PRESSURED,
        Offer::AdminAction => CAVALRY_PUBLICATION_ADMIN_ACTION,
        Offer::MaxPositionExceeded => CAVALRY_PUBLICATION_MAX_POSITION_EXCEEDED,
        Offer::Closed => CAVALRY_PUBLICATION_CLOSED,
        Offer::TooLong { .. } => {
            set(CAVALRY_ERR_TOO_LONG, format_args!("{offer}"));
            CAVALRY_PUBLICATION_ERROR
        }
    }
}

/// The docs anchor the ABI's own messages end with.
pub(crate) const DOC: &str = cavalry_proto::doc_url!("reference/c-abi");

/// A null handle or a null required pointer, in `function`.
pub(crate) fn null(function: &str, what: &str) {
    set(
        CAVALRY_ERR_NULL,
        format_args!(
            "{function} refused (null): {what} is null; pass the handle or the pointer the \
             call needs; see {DOC}#when-a-function-cannot-answer"
        ),
    );
}

/// The calling thread's last error code; 0 with no failure yet.
#[unsafe(no_mangle)]
pub extern "C" fn cavalry_errcode() -> c_int {
    ERROR.with(|state| state.borrow().code)
}

/// The calling thread's last error message, UTF-8 and NUL-terminated, valid until the
/// next failing call on this thread; the empty string with no failure yet.
#[unsafe(no_mangle)]
pub extern "C" fn cavalry_errmsg() -> *const c_char {
    ERROR.with(|state| state.borrow().buffer.as_ptr().cast::<c_char>())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message() -> Vec<u8> {
        ERROR.with(|state| {
            let state = state.borrow();
            let end = state.buffer.iter().position(|&b| b == 0).expect("a NUL");
            state.buffer[..end].to_vec()
        })
    }

    #[test]
    fn a_short_message_is_written_whole() {
        set(7, format_args!("short; see {DOC}"));
        assert_eq!(cavalry_errcode(), 7);
        assert_eq!(message(), format!("short; see {DOC}").into_bytes());
    }

    #[test]
    fn a_long_message_keeps_its_anchor_and_stays_utf8() {
        let what = "é".repeat(3000);
        set(
            112,
            format_args!(
                "client refused (driver): the driver answered with {what}; see {DOC}#result-codes"
            ),
        );
        let bytes = message();
        assert!(bytes.len() < BUFFER);
        let text = std::str::from_utf8(&bytes).expect("valid UTF-8");
        assert!(text.starts_with("client refused (driver): the driver answered with é"));
        assert!(text.contains("..."), "{text}");
        assert!(
            text.ends_with(&format!("; see {DOC}#result-codes")),
            "{text}"
        );
    }

    /// The bytes `cavalry_errmsg` points at up to its NUL, which must be inside the
    /// buffer, as a C caller reads them.
    fn errmsg_bytes() -> Vec<u8> {
        // SAFETY: `cavalry_errmsg` points at this thread's buffer of `BUFFER` bytes,
        // valid until the next failing call on the thread, and none runs here.
        let buffer = unsafe { std::slice::from_raw_parts(cavalry_errmsg().cast::<u8>(), BUFFER) };
        let end = buffer
            .iter()
            .position(|&b| b == 0)
            .expect("the NUL is inside the 512 bytes");
        buffer[..end].to_vec()
    }

    #[test]
    fn a_long_error_message_keeps_its_docs_anchor() {
        use std::path::PathBuf;

        // The three messages ADR 0051 names ("The message"), formatted by the crates
        // that write them, each with the anchor its own Display puts last.
        // 4,096 bytes, ending in three-byte characters.
        let what = format!("a{}", "€".repeat(1365));
        // 4,096 bytes, none of them ASCII.
        let path = "é".repeat(2048);
        assert_eq!((what.len(), path.len()), (4096, 4096));
        let driver = ClientError::Driver { what };
        let io = ClientError::Io {
            what: "open the counters file",
            path: PathBuf::from(path),
            source: std::io::Error::from(std::io::ErrorKind::NotFound),
        };
        let too_long = Offer::TooLong {
            found: usize::MAX,
            limit: usize::MAX,
        };

        set_client(&driver);
        assert_eq!(cavalry_errcode(), CAVALRY_ERR_DRIVER);
        let anchor = concat!(
            "; see ",
            cavalry_proto::doc_url!("reference/client-protocol", "error-codes")
        );
        check(&driver.to_string(), anchor);

        set_client(&io);
        assert_eq!(cavalry_errcode(), CAVALRY_ERR_IO);
        let anchor = concat!(
            "; see ",
            cavalry_proto::doc_url!("reference/client-protocol", "the-driver-directory")
        );
        check(&io.to_string(), anchor);

        assert_eq!(offer_code(&too_long), CAVALRY_PUBLICATION_ERROR);
        assert_eq!(cavalry_errcode(), CAVALRY_ERR_TOO_LONG);
        let anchor = concat!(
            "; see ",
            cavalry_proto::doc_url!("reference/log-buffer", "claim-commit-and-abort")
        );
        check(&too_long.to_string(), anchor);

        /// The message in the buffer is valid UTF-8, ends with the error's own anchor,
        /// and is the whole message when that fits, else its head, `...` and its tail.
        fn check(whole: &str, anchor: &str) {
            assert!(whole.ends_with(anchor), "the error's Display ends {anchor}");
            let bytes = errmsg_bytes();
            assert!(bytes.len() < BUFFER);
            let text = std::str::from_utf8(&bytes).expect("valid UTF-8 before the NUL");
            assert!(text.ends_with(anchor), "{text}");
            if whole.len() < BUFFER {
                assert_eq!(text, whole);
            } else {
                let (head, _) = text.split_once("...").expect("a cut message holds `...`");
                assert!(whole.starts_with(head), "{text}");
                assert!(head.len() > BUFFER / 2, "the head keeps most of the buffer");
            }
        }
    }

    /// A cluster session's error on the codes of `spec/c-abi.md`, "Error codes": the
    /// session's own four kinds on 140 to 143, each with the error's own message,
    /// which ends with its anchor; the client's kind and a fault's on the codes they
    /// have everywhere else.
    #[test]
    fn a_cluster_sessions_error_has_the_clusters_codes() {
        use cavalry_proto::cluster::{EMPTY_MEMBER, MAX_MEMBERS, parse_members};

        let mut parsed = [EMPTY_MEMBER; MAX_MEMBERS];
        let members = parse_members(b"0,127.0.0.1:9", &mut parsed, None)
            .expect_err("a member with one endpoint fails a check");
        for (error, code) in [
            (ClusterError::Members(members), CAVALRY_ERR_CLUSTER_MEMBERS),
            (
                ClusterError::Refused {
                    detail: "concurrent session limit".to_owned(),
                },
                CAVALRY_ERR_CLUSTER_REFUSED,
            ),
            (
                ClusterError::Version { version: 2 << 16 },
                CAVALRY_ERR_CLUSTER_VERSION,
            ),
            (
                ClusterError::ConnectTimeout { connects: 4 },
                CAVALRY_ERR_CLUSTER_CONNECT_TIMEOUT,
            ),
        ] {
            set_cluster(&error);
            assert_eq!(cavalry_errcode(), code, "{error}");
            let text = String::from_utf8(message()).expect("UTF-8");
            assert_eq!(text, error.to_string(), "the error's own words");
            assert!(
                text.ends_with(concat!(
                    "; see ",
                    cavalry_proto::doc_url!("reference/cluster", "sessions")
                )),
                "{text}"
            );
        }
        set_cluster(&ClusterError::Client(ClientError::ResponseTimeout {
            command: "add subscription",
        }));
        assert_eq!(cavalry_errcode(), CAVALRY_ERR_RESPONSE_TIMEOUT);
        set_cluster(&ClusterError::Egress(Fault::Closed));
        assert_eq!(cavalry_errcode(), CAVALRY_ERR_FAULT_CLOSED);
        assert_eq!(
            String::from_utf8(message()).expect("UTF-8"),
            Fault::Closed.to_string()
        );
    }

    /// A cluster service's error on the codes of `spec/c-abi.md`, "Error codes": its
    /// own kind, an entry that is no entry, on 144 with the error's own message, which
    /// names the position and ends with its anchor; a fault of its read of the log on
    /// the fault's code.
    #[test]
    fn a_cluster_services_error_has_the_clusters_codes() {
        let entry = ClusterError::Entry { position: 4_096 };
        set_cluster(&entry);
        assert_eq!(cavalry_errcode(), CAVALRY_ERR_CLUSTER_ENTRY);
        let text = String::from_utf8(message()).expect("UTF-8");
        assert_eq!(text, entry.to_string(), "the error's own words");
        assert!(text.contains("position 4096"), "{text}");
        assert!(
            text.ends_with(concat!(
                "; see ",
                cavalry_proto::doc_url!("reference/cluster", "the-service")
            )),
            "{text}"
        );
        let fault = Fault::ImagesFull { session_id: 7 };
        set_cluster(&ClusterError::Log(fault));
        assert_eq!(cavalry_errcode(), CAVALRY_ERR_FAULT_IMAGES_FULL);
        assert_eq!(
            String::from_utf8(message()).expect("UTF-8"),
            fault.to_string()
        );
        let fault = Fault::ImageRefused {
            error_code: 10,
            count: 3,
        };
        set_cluster(&ClusterError::Log(fault));
        assert_eq!(cavalry_errcode(), CAVALRY_ERR_FAULT_IMAGE_REFUSED);
        let text = String::from_utf8(message()).expect("UTF-8");
        assert_eq!(text, fault.to_string());
        assert!(
            text.ends_with(concat!(
                "see ",
                cavalry_proto::doc_url!(
                    "reference/client-protocol",
                    "an-image-the-driver-could-not-make"
                )
            )),
            "{text}"
        );
    }

    /// An image's fault has three codes, by its reason, and each reason that the client
    /// names has the code that the page gives it (`spec/c-abi.md`, "Error codes"; ADR
    /// 0220).
    #[test]
    fn an_images_fault_has_its_code_by_its_reason() {
        for (reason, code) in [
            (Fault::UNREAD, CAVALRY_ERR_FAULT_IMAGE_UNREAD),
            (Fault::END_NOT_SEEN, CAVALRY_ERR_FAULT_IMAGE_END_NOT_SEEN),
            (Fault::GONE, CAVALRY_ERR_FAULT_IMAGE),
            ("version", CAVALRY_ERR_FAULT_IMAGE),
            (Fault::TERM, CAVALRY_ERR_FAULT_IMAGE),
            (Fault::OVERWRITTEN, CAVALRY_ERR_FAULT_IMAGE),
        ] {
            let fault = Fault::Image {
                session_id: i32::MIN,
                position: i64::MAX,
                reason,
            };
            assert_eq!(fault_code(&fault), code, "{reason}");
            assert_eq!(set_fault(&fault), code, "{reason}");
            // The two of ADR 0220 and the two of ADR 0232 are whole in the buffer, with the
            // longest session and position too. The older `gone` is longer than it and keeps
            // its head and its anchor.
            if reason != Fault::GONE {
                assert_eq!(
                    String::from_utf8(message()).expect("UTF-8"),
                    fault.to_string(),
                    "{reason}"
                );
            }
        }
    }

    /// The four kinds of a service's snapshot and its start on 147 to 150
    /// (`spec/c-abi.md`, "Error codes"; ADR 0146). The three a program's call order
    /// meets name the C calls, never the Rust ones, and end with the anchor of the
    /// page's walk through a snapshot; a snapshot that failed keeps the Rust error's
    /// words, which name the step in the parentheses, for each of the five steps.
    #[test]
    fn a_services_snapshot_errors_have_codes_of_their_own() {
        use cavalry_client::SnapshotCause;

        let anchor = concat!(
            "; see ",
            cavalry_proto::doc_url!("reference/c-abi", "a-services-snapshot-and-its-start")
        );
        for (error, code, starts) in [
            (
                ClusterError::NoSnapshotDue,
                CAVALRY_ERR_CLUSTER_NO_SNAPSHOT_DUE,
                "cavalry_cluster_service_snapshot refused (no-snapshot-due): ",
            ),
            (
                ClusterError::SnapshotTooLong {
                    found: (1 << 30) + 1,
                    limit: 1 << 30,
                },
                CAVALRY_ERR_CLUSTER_SNAPSHOT_TOO_LONG,
                "cavalry_cluster_service_snapshot refused (snapshot-too-long): the state is \
                 1073741825 bytes and one snapshot holds 1073741824; ",
            ),
            (
                ClusterError::RestoreTooLate,
                CAVALRY_ERR_CLUSTER_RESTORE_TOO_LATE,
                "cavalry_cluster_service_restore refused (restore-too-late): ",
            ),
        ] {
            set_cluster(&error);
            assert_eq!(cavalry_errcode(), code, "{error}");
            let text = String::from_utf8(message()).expect("UTF-8");
            assert!(text.starts_with(starts) && text.ends_with(anchor), "{text}");
            assert!(
                !text.contains("ClusterService::") && !text.contains("Entry::"),
                "no Rust call in a C caller's message: {text}"
            );
        }
        for cause in [
            SnapshotCause::Recording,
            SnapshotCause::Write,
            SnapshotCause::Stop,
            SnapshotCause::Short,
            SnapshotCause::Ack,
        ] {
            let error = ClusterError::SnapshotFailed { cause };
            set_cluster(&error);
            assert_eq!(cavalry_errcode(), CAVALRY_ERR_CLUSTER_SNAPSHOT_FAILED);
            let text = String::from_utf8(message()).expect("UTF-8");
            assert_eq!(text, error.to_string(), "the error's own words");
            assert!(
                text.starts_with(&format!(
                    "cluster service snapshot failed (snapshot-failed, {}): ",
                    cause.name()
                )),
                "{text}"
            );
        }
    }

    #[test]
    fn a_long_message_with_no_anchor_keeps_its_last_bytes() {
        let what = "ü".repeat(600);
        set(1, format_args!("{what}END"));
        let bytes = message();
        let text = std::str::from_utf8(&bytes).expect("valid UTF-8");
        assert!(text.ends_with("üEND"), "{text}");
        assert!(bytes.len() < BUFFER);
    }
}
