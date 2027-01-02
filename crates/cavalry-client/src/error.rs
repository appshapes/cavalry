//! Why a client could not attach, could not be served, or is closed. Every message
//! says what the operator does next and names the page that explains it.

use std::fmt;
use std::path::PathBuf;

use cavalry_proto::client_protocol::{ErrorCode, ProtocolError};
use cavalry_shm::broadcast::BroadcastError;
use cavalry_shm::command_ring::CommandRingError;
use cavalry_shm::counters::CountersError;
use cavalry_shm::log::LogError;

const DOC_DIRECTORY: &str =
    cavalry_proto::doc_url!("reference/client-protocol", "the-driver-directory");
const DOC_LIVENESS: &str =
    cavalry_proto::doc_url!("reference/client-protocol", "liveness-and-timeouts");
const DOC_START_AGAIN: &str =
    cavalry_proto::doc_url!("how-to/run-the-driver", "start-a-driver-again");
const DOC_ERRORS: &str = cavalry_proto::doc_url!("reference/client-protocol", "error-codes");
const DOC_SIZES: &str = cavalry_proto::doc_url!("reference/client-protocol", "sizes");
const DOC_COMMANDS: &str = cavalry_proto::doc_url!("reference/client-protocol", "commands");
const DOC_BROADCAST: &str = cavalry_proto::doc_url!("reference/broadcast-buffer", "receiving");
const DOC_REPLAY: &str =
    cavalry_proto::doc_url!("how-to/replay-a-recording", "when-it-does-not-work");

/// Why the client is closed: by the user, or by what the conductor found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Closed {
    /// [`crate::Cavalry::close`] was called.
    ByUser,
    /// The driver stored −1 in its heartbeat: it closed.
    DriverClosed,
    /// The driver's heartbeat did not change for the driver timeout: it died or stalled.
    DriverTimeout,
    /// The driver sent `client timeout` for this client: it saw no command for the
    /// client liveness timeout, and removed the client's publications and subscriptions.
    /// Or the client's lock file was no longer where the client made it when the client
    /// looked after opening a file of the driver directory by its name: that driver
    /// timed the client out, or another driver has started in the directory since
    /// (ADR 0186). In both, the client was paused or starved, and no driver that runs
    /// counts it as its client.
    ClientTimeout,
    /// The broadcast buffer lapped this client: events were overwritten unread, so what
    /// the driver did is unknown, and a client that cannot know does not guess.
    Lapped,
    /// The ring or the buffer failed a check of its page, or an event failed a decoding
    /// check (`too-short`, `type`, `string` or `length`): corrupt, not the driver's, or
    /// from a driver of another version.
    Corrupt,
    /// The driver announced or withdrew images faster than a subscription polled: its
    /// image queue was full, and a client that cannot keep its images is not told what it
    /// reads (ADR 0021).
    Overrun,
}

impl Closed {
    /// The reason's name: `by-user`, `driver-closed`, `driver-timeout`,
    /// `client-timeout`, `lapped`, `corrupt` or `overrun`.
    pub const fn reason(self) -> &'static str {
        match self {
            Closed::ByUser => "by-user",
            Closed::DriverClosed => "driver-closed",
            Closed::DriverTimeout => "driver-timeout",
            Closed::ClientTimeout => "client-timeout",
            Closed::Lapped => "lapped",
            Closed::Corrupt => "corrupt",
            Closed::Overrun => "overrun",
        }
    }

    pub(crate) const fn code(self) -> i32 {
        match self {
            Closed::ByUser => 1,
            Closed::DriverClosed => 2,
            Closed::DriverTimeout => 3,
            Closed::ClientTimeout => 4,
            Closed::Lapped => 5,
            Closed::Corrupt => 6,
            Closed::Overrun => 7,
        }
    }

    pub(crate) const fn from_code(code: i32) -> Option<Closed> {
        match code {
            1 => Some(Closed::ByUser),
            2 => Some(Closed::DriverClosed),
            3 => Some(Closed::DriverTimeout),
            4 => Some(Closed::ClientTimeout),
            5 => Some(Closed::Lapped),
            6 => Some(Closed::Corrupt),
            7 => Some(Closed::Overrun),
            _ => None,
        }
    }
}

/// Why a call on the client failed.
#[derive(Debug)]
pub enum ClientError {
    /// No driver directory, or no command ring in it: no driver runs there.
    NotFound {
        /// The directory looked in.
        dir: PathBuf,
    },
    /// The driver at the directory closed, or its heartbeat is stale, or it stopped
    /// while it created its files, which a connecting client concludes after waiting
    /// the driver timeout for them (`spec/client-protocol.md`, "The driver directory";
    /// ADR 0072).
    DriverGone {
        /// The directory.
        dir: PathBuf,
        /// `driver-closed`, or `driver-timeout` for a stale heartbeat and for a driver
        /// that stopped while it created its files.
        reason: Closed,
    },
    /// The client is closed: by the user, or by what the conductor found.
    Closed(Closed),
    /// The driver refused a command with an `error` event.
    Refused {
        /// The code, when this version knows it.
        code: Option<ErrorCode>,
        /// The code as sent.
        raw_code: i32,
        /// The driver's message.
        message: String,
    },
    /// The driver accepted `add subscription`, but this client's conductor already
    /// holds as many subscriptions as the driver allows, so it could not hand the new
    /// one its images. The subscription is removed again, and nothing is read from it.
    SubscriptionsFull {
        /// The bound: the driver's own on subscriptions.
        limit: usize,
    },
    /// The driver accepted `start replay`, but this client's conductor already follows
    /// as many replays as the driver allows at once, so it could not keep the new
    /// one's end for its handle. The replay is stopped again, and nothing is played.
    /// The conductor forgets a replay once it has ended or its handle is dropped, so
    /// this names a client with that many replays live at once.
    ReplaysFull {
        /// The bound: the driver's own on replays.
        limit: usize,
    },
    /// This client has as many `start replay` commands waiting for the driver's answer
    /// as its conductor keeps registrations for between two of its cycles, so a new
    /// one was not sent. Nothing reached the driver; the conductor takes the waiting
    /// registrations at its next cycle, and a start after that is sent.
    ReplayQueueFull {
        /// The bound: the client's own on starts in flight.
        limit: usize,
    },
    /// The driver answered `start recording` by arming the recording: the stream has a
    /// live subscription and no publication or image yet, so the recording starts when
    /// the stream's next image arrives (`spec/client-protocol.md`, "Commands"; ADR
    /// 0059). [`Cavalry::start_recording`](crate::Cavalry::start_recording) returns a
    /// started recording or nothing, so it returns this; the driver holds the armed
    /// recording all the same, and
    /// [`Cavalry::arm_recording`](crate::Cavalry::arm_recording) is the call that holds
    /// it from the start.
    RecordingArmed {
        /// The stream the recording is armed on.
        stream_id: i32,
    },
    /// An add or remove command went unanswered for the response timeout.
    ResponseTimeout {
        /// The command, by name.
        command: &'static str,
    },
    /// The command ring refused a write, or failed a check.
    CommandRing(CommandRingError),
    /// The broadcast buffer failed a check.
    Broadcast(BroadcastError),
    /// The counters file failed a check.
    Counters(CountersError),
    /// A command could not be encoded: a channel or a name too long.
    Protocol(ProtocolError),
    /// A log buffer failed a check, or could not be opened.
    Log(LogError),
    /// The driver answered with something this version does not understand, or with an
    /// answer that does not match the command: another log, stream or kind.
    Driver {
        /// What it said.
        what: String,
    },
    /// The operating system refused a step, or a file this client reads whole, a
    /// cluster member's file of its log's recordings, failed a check of its page: the
    /// source is then that check, under the kind `InvalidData`.
    Io {
        /// The step that failed.
        what: &'static str,
        /// The path it failed on.
        path: PathBuf,
        /// The error.
        source: std::io::Error,
    },
}

impl ClientError {
    /// The reason's name: `not-found`, `driver-gone`, `closed`, `refused`,
    /// `subscriptions-full`, `replays-full`, `replay-queue-full`, `recording-armed`,
    /// `response-timeout`,
    /// `command-ring`, `broadcast`, `counters`, `protocol`, `log`, `driver` or `io`.
    pub const fn reason(&self) -> &'static str {
        match self {
            ClientError::NotFound { .. } => "not-found",
            ClientError::DriverGone { .. } => "driver-gone",
            ClientError::Closed(_) => "closed",
            ClientError::Refused { .. } => "refused",
            ClientError::SubscriptionsFull { .. } => "subscriptions-full",
            ClientError::ReplaysFull { .. } => "replays-full",
            ClientError::ReplayQueueFull { .. } => "replay-queue-full",
            ClientError::RecordingArmed { .. } => "recording-armed",
            ClientError::ResponseTimeout { .. } => "response-timeout",
            ClientError::CommandRing(_) => "command-ring",
            ClientError::Broadcast(_) => "broadcast",
            ClientError::Counters(_) => "counters",
            ClientError::Protocol(_) => "protocol",
            ClientError::Log(_) => "log",
            ClientError::Driver { .. } => "driver",
            ClientError::Io { .. } => "io",
        }
    }
}

/// The most bytes of a message that the C ABI hands over whole (`spec/c-abi.md`, "The
/// message"). Of a longer one it drops the middle.
const WHOLE_MESSAGE: usize = 511;

/// What a client says of the log directory, which only a driver's counters file names.
const ITS_LOG: &str = "never start a cluster member on another log directory than it had";

/// A message that ends with the command that starts a driver in `dir`. The command names both
/// directories: without them it starts a driver on those of the shell it is typed in, and in a
/// shell that names a cluster member it starts that member on an empty log (work item 941).
/// The path is printed whole, where a shell reads it as it stands and the message then fits
/// [`WHOLE_MESSAGE`]. Otherwise its place says what goes there, which no shell runs.
fn with_a_start(dir: &std::path::Path, message: impl Fn(&str) -> String) -> String {
    let command =
        |driver: &str| format!("`cavalry run --dir {driver} --log-dir <its log directory>`");
    std::path::absolute(dir)
        .ok()
        .as_deref()
        .and_then(std::path::Path::to_str)
        .filter(|dir| cavalry_proto::is_typed_as_printed(dir))
        .map(|dir| message(&command(dir)))
        .filter(|message| message.len() <= WHOLE_MESSAGE)
        .unwrap_or_else(|| message(&command("<that directory>")))
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let reason = self.reason();
        match self {
            ClientError::NotFound { dir } => f.write_str(&with_a_start(dir, |run| {
                format!(
                    "client refused ({reason}): no driver at {}; set CAVALRY_DIR to the \
                     directory of the driver to use, or start one with {run}. A first driver \
                     needs no --log-dir; {ITS_LOG}; see {DOC_START_AGAIN}",
                    dir.display()
                )
            })),
            ClientError::DriverGone { dir, reason: why } => {
                f.write_str(&with_a_start(dir, |run| {
                    format!(
                        "client refused ({reason}): the driver at {} is gone ({}); start it \
                         again with {run}, then connect again; {ITS_LOG}; see {DOC_START_AGAIN}",
                        dir.display(),
                        why.reason()
                    )
                }))
            }
            ClientError::Closed(why @ Closed::DriverClosed) => write!(
                f,
                "client closed ({}): the driver closed; start it again with `cavalry run --dir \
                 <its driver directory> --log-dir <its log directory>` and connect a new \
                 client; {ITS_LOG}; see {DOC_START_AGAIN}",
                why.reason()
            ),
            ClientError::Closed(why) => write!(
                f,
                "client closed ({}): {}; see {DOC_LIVENESS}",
                why.reason(),
                match why {
                    Closed::ByUser => "close was called; connect a new client",
                    Closed::DriverClosed => "the driver closed",
                    Closed::DriverTimeout =>
                        "the driver's heartbeat went stale; check whether it is alive with \
                         `cavalry doctor`, and connect a new client",
                    Closed::ClientTimeout =>
                        "no driver that runs counts this client as its own: the driver timed it \
                         out, as it does when the client's conductor sends no command for 10 s, \
                         or another driver has started in the directory since this client \
                         attached; a paused or starved process does either; connect a new client",
                    Closed::Lapped =>
                        "the broadcast buffer lapped this client: events were overwritten before \
                         it read them, so the state of its publications and subscriptions is \
                         unknown; connect a new client, and poll it more often or run fewer clients",
                    Closed::Corrupt =>
                        "a file of the driver directory failed a check of its page, or an event \
                         from the driver failed a decoding check: run `cavalry doctor`, check that \
                         the driver and the client are the same version, then restart the driver, \
                         which remakes its files",
                    Closed::Overrun =>
                        "images were announced faster than a subscription polled, and its queue \
                         filled; connect a new client, and poll each subscription at least every \
                         few hundred image changes",
                }
            ),
            ClientError::Refused {
                code,
                raw_code,
                message,
            } => {
                write!(
                    f,
                    "command refused ({reason}, error code {raw_code}{}): {message}",
                    code.map_or(String::new(), |code| format!(", {code:?}"))
                )?;
                // The driver's message ends with the page and section that explains it,
                // so the section is named once, and last. A message that ends otherwise,
                // as one from a driver of another version may, gets this page's.
                if ends_with_its_section(message) {
                    Ok(())
                } else {
                    write!(f, "; see {DOC_ERRORS}")
                }
            }
            ClientError::SubscriptionsFull { limit } => write!(
                f,
                "command refused ({reason}): this client holds {limit} subscriptions, the \
                 driver's bound; the new one was removed again; close subscriptions this \
                 process no longer polls, or spread them across processes; see {DOC_SIZES}"
            ),
            ClientError::ReplaysFull { limit } => write!(
                f,
                "command refused ({reason}): this client follows {limit} replays at once, the \
                 driver's bound; the new one was stopped again; wait for one of them to end, or \
                 stop one this process no longer needs; see {DOC_SIZES}"
            ),
            ClientError::ReplayQueueFull { limit } => write!(
                f,
                "command refused ({reason}): this client has {limit} replay starts waiting for \
                 the driver's answer, its own queue's bound, and sent nothing; wait for one to \
                 be answered, then start the next; see {DOC_REPLAY}"
            ),
            ClientError::RecordingArmed { stream_id } => write!(
                f,
                "no recording yet ({reason}): stream {stream_id} has a subscription and no \
                 publication or image, so the driver armed the recording, which starts when \
                 the stream's next image arrives, and this call holds no handle on it; call \
                 `Cavalry::arm_recording` before the publisher starts to hold the recording \
                 from its first frame, or start the recording once the image is there; see \
                 {DOC_COMMANDS}"
            ),
            ClientError::ResponseTimeout { command } => write!(
                f,
                "command lost ({reason}): no answer to {command} within 10 s; the driver is \
                 stalled or the command was unblocked; run `cavalry doctor`, then try again; see \
                 {DOC_LIVENESS}"
            ),
            ClientError::CommandRing(error) => write!(f, "client refused ({reason}): {error}"),
            ClientError::Broadcast(error) => {
                write!(f, "client refused ({reason}): {error}; see {DOC_BROADCAST}")
            }
            ClientError::Counters(error) => write!(f, "client refused ({reason}): {error}"),
            ClientError::Protocol(error) => write!(f, "command refused ({reason}): {error}"),
            ClientError::Log(error) => write!(f, "client refused ({reason}): {error}"),
            ClientError::Driver { what } => write!(
                f,
                "client refused ({reason}): the driver answered with {what}, which this version \
                 does not understand or did not ask for; a driver newer than the client says \
                 what it cannot read, so upgrade the client to the driver's version; if they \
                 are the same version, the answer does not match its command, which is a bug: \
                 run `cavalry doctor` and report it; see {DOC_ERRORS}"
            ),
            ClientError::Io { what, path, source } => write!(
                f,
                "client refused ({reason}): cannot {what} at {}: {source}; see {DOC_DIRECTORY}",
                path.display()
            ),
        }
    }
}

impl std::error::Error for ClientError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ClientError::CommandRing(error) => Some(error),
            ClientError::Broadcast(error) => Some(error),
            ClientError::Counters(error) => Some(error),
            ClientError::Protocol(error) => Some(error),
            ClientError::Log(error) => Some(error),
            ClientError::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// Whether a driver's error message ends with the page and section that explains it,
/// as the spec has every one of them end (`spec/client-protocol.md`, "Events", error
/// message): its last words are `see` and the section's URL in the book, with nothing
/// after. A driver of another version names the book of its own version, and one older
/// than ADR 0197 names the page by its path under `docs/`: either is its section.
fn ends_with_its_section(message: &str) -> bool {
    message.rsplit_once("see ").is_some_and(|(_, section)| {
        (section.starts_with(cavalry_proto::BOOK) || section.starts_with("docs/"))
            && !section.contains(char::is_whitespace)
    })
}

impl From<CommandRingError> for ClientError {
    fn from(error: CommandRingError) -> Self {
        ClientError::CommandRing(error)
    }
}

impl From<BroadcastError> for ClientError {
    fn from(error: BroadcastError) -> Self {
        ClientError::Broadcast(error)
    }
}

impl From<CountersError> for ClientError {
    fn from(error: CountersError) -> Self {
        ClientError::Counters(error)
    }
}

impl From<ProtocolError> for ClientError {
    fn from(error: ProtocolError) -> Self {
        ClientError::Protocol(error)
    }
}

impl From<Closed> for ClientError {
    fn from(reason: Closed) -> Self {
        ClientError::Closed(reason)
    }
}

impl From<LogError> for ClientError {
    fn from(error: LogError) -> Self {
        ClientError::Log(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each error that says to start a driver prints a command that starts none on the
    /// directories of the shell it is typed in: it names the driver directory, whole or not
    /// at all, and has a place for the log directory, which a client does not know. The
    /// message fits what the C ABI hands over whole with a driver directory of up to 132
    /// bytes, and names it twice up to 74.
    #[test]
    fn a_start_that_an_error_prints_names_both_directories() {
        let gone = |dir: &std::path::Path| {
            [
                ClientError::NotFound { dir: dir.into() },
                ClientError::DriverGone {
                    dir: dir.into(),
                    reason: Closed::DriverTimeout,
                },
            ]
            .map(|error| error.to_string())
        };
        for named in [
            "/dev/shm/cavalry-operator".to_string(),
            format!("/{}", "d".repeat(73)),
        ] {
            for message in gone(std::path::Path::new(&named)) {
                assert!(
                    message.contains(&format!(
                        "`cavalry run --dir {named} --log-dir <its log directory>`"
                    )),
                    "{message}"
                );
                assert!(
                    message.len() <= WHOLE_MESSAGE,
                    "{}: {message}",
                    message.len()
                );
                assert!(message.contains(ITS_LOG) && message.ends_with(DOC_START_AGAIN));
            }
        }
        // The path is named once already. Here there is no room for it twice, or a shell
        // would end it at the `&`.
        let long = format!("/{}", "d".repeat(131));
        for message in [long.as_str(), "/srv/a&b"]
            .into_iter()
            .flat_map(|dir| gone(std::path::Path::new(dir)))
        {
            assert!(
                message
                    .contains("`cavalry run --dir <that directory> --log-dir <its log directory>`"),
                "{message}"
            );
            assert!(
                message.len() <= WHOLE_MESSAGE,
                "{}: {message}",
                message.len()
            );
        }
        let closed = ClientError::Closed(Closed::DriverClosed).to_string();
        assert!(
            closed.contains(
                "`cavalry run --dir <its driver directory> --log-dir <its log directory>`"
            ) && closed.contains(ITS_LOG)
                && closed.len() <= WHOLE_MESSAGE,
            "{closed}"
        );
    }

    /// A refused command's text names one page and section, and ends with it: the
    /// driver's own where its message ends with one, whichever page that is, and this
    /// client's where it does not, a section in the middle of a message included.
    #[test]
    fn a_refused_command_ends_with_one_docs_section() {
        let text = |message: &str| {
            ClientError::Refused {
                code: None,
                raw_code: 99,
                message: message.to_string(),
            }
            .to_string()
        };
        let refused = "command refused (refused, error code 99): stream 7 is refused";
        // The driver's message ends with this client's section: nothing is added.
        assert_eq!(
            text(&format!("stream 7 is refused; see {DOC_ERRORS}")),
            format!("{refused}; see {DOC_ERRORS}")
        );
        // It ends with another page: that page explains it, and nothing is added.
        let counters = cavalry_proto::doc_url!("reference/counters");
        assert_eq!(
            text(&format!("stream 7 is refused; see {counters}")),
            format!("{refused}; see {counters}")
        );
        // A driver of another version names its own version's book: its section too.
        let other = format!("{}9.8.7/reference/counters.html#a", cavalry_proto::BOOK);
        assert_eq!(
            text(&format!("stream 7 is refused; see {other}")),
            format!("{refused}; see {other}")
        );
        // A driver older than the book's URLs names a path under docs/: its section too.
        // `concat!` splits the path so that `lint-docs`, which refuses a path in a
        // message here, does not read this one, which only an older driver writes.
        let older = concat!("docs/", "reference/counters.md");
        assert_eq!(
            text(&format!("stream 7 is refused; see {older}")),
            format!("{refused}; see {older}")
        );
        // An address outside the book is no section of it.
        assert_eq!(
            text("stream 7 is refused; see https://example.com/a.html"),
            format!("{refused}; see https://example.com/a.html; see {DOC_ERRORS}")
        );
        // It names no section: this client's is added.
        assert_eq!(
            text("stream 7 is refused"),
            format!("{refused}; see {DOC_ERRORS}")
        );
        // It names one and goes on: the text still ends with a section.
        assert_eq!(
            text(&format!(
                "stream 7 is refused; see {DOC_ERRORS}; the disk said no"
            )),
            format!("{refused}; see {DOC_ERRORS}; the disk said no; see {DOC_ERRORS}")
        );
        // `see` with no page after it is no section.
        assert_eq!(
            text("stream 7 is refused; see the log"),
            format!("{refused}; see the log; see {DOC_ERRORS}")
        );
    }
}
