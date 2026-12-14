//! Why a driver could not start or stop. Every message says what the operator does
//! next and names the page that explains it.

use std::fmt;
use std::path::PathBuf;

use cavalry_log::dir::DirError;
use cavalry_shm::broadcast::BroadcastError;
use cavalry_shm::command_ring::CommandRingError;
use cavalry_shm::counters::CountersError;
use cavalry_shm::log::LogError;

/// The section of the book most messages name; a thread's panic names its thread's own
/// below (ADR 0197).
const DOC: &str = cavalry_proto::doc_url!("reference/client-protocol", "the-driver-directory");
const DOC_RECORDER: &str = cavalry_proto::doc_url!("reference/durable-log", "the-driver");
const DOC_REPLAYER: &str = cavalry_proto::doc_url!("reference/client-protocol", "commands");
const DOC_SENDER: &str = cavalry_proto::doc_url!("reference/udp", "the-sender");
const DOC_RECEIVER: &str = cavalry_proto::doc_url!("reference/udp", "the-receiver");

/// Why [`crate::Driver::start`] or [`crate::Driver::close`] failed.
#[derive(Debug)]
pub enum DriverError {
    /// The directory is another driver's: one holds the lock on it, running or starting
    /// there, or one of an earlier version, which holds none, has a fresh heartbeat.
    Active {
        /// The directory.
        dir: PathBuf,
        /// The holder's pid, as its `pid` file there says, or for a driver of an
        /// earlier version the creator pid its command ring names; 0 when no pid could
        /// be read.
        pid: i64,
    },
    /// The directory is not empty and is not known to be a driver's, so the driver
    /// removed nothing in it and did not start (ADR 0188).
    NotDriverDirectory {
        /// The directory.
        dir: PathBuf,
        /// How many entries it holds.
        entries: usize,
        /// At most three of their names: those that are not a driver's first, each group
        /// in order.
        names: Vec<String>,
    },
    /// The log directory is the driver directory, or the path to it goes through an
    /// entry of it of a name the driver makes there, so the driver made nothing, in
    /// either directory, and did not start (ADR 0191).
    LogInDriverDirectory {
        /// The driver directory.
        dir: PathBuf,
        /// The log directory.
        log_dir: PathBuf,
        /// The driver directory's entry the path to the log directory goes through, or
        /// `None` when the two are one directory.
        entry: Option<String>,
    },
    /// The operating system refused a step on the directory or a thread.
    Io {
        /// The step that failed.
        what: &'static str,
        /// The path it failed on.
        path: PathBuf,
        /// The error.
        source: std::io::Error,
    },
    /// The counters file could not be created.
    Counters(CountersError),
    /// The command ring could not be created.
    CommandRing(CommandRingError),
    /// The broadcast buffer could not be created.
    Broadcast(BroadcastError),
    /// A log buffer could not be created or opened.
    Log(LogError),
    /// The conductor thread panicked; the directory may be half kept.
    Conductor {
        /// The directory.
        dir: PathBuf,
    },
    /// The log directory could not be opened: another driver holds it, or the catalog
    /// or a file in it refused a step of the recovery pass (ADR 0025).
    LogDir(DirError),
    /// The recorder thread panicked; its recordings are live in the catalog, and the
    /// next driver to open the log directory stops them at what was written.
    Recorder {
        /// The log directory.
        log_dir: PathBuf,
    },
    /// The replayer thread panicked; its replays stopped where they were, and nothing
    /// of them is on disk.
    Replayer {
        /// The log directory.
        log_dir: PathBuf,
    },
    /// The sender thread panicked; its publications' receivers see heartbeats stop and
    /// time their images out.
    Sender {
        /// The directory.
        dir: PathBuf,
    },
    /// The receiver thread panicked; its images' senders see status messages stop and
    /// disconnect their publications.
    Receiver {
        /// The directory.
        dir: PathBuf,
    },
}

impl DriverError {
    /// The reason's name: `driver-active`, `not-driver-directory`,
    /// `log-in-driver-directory`, `io`, `counters`,
    /// `command-ring`, `broadcast`, `log`, `conductor`, `log-dir`, `recorder`,
    /// `replayer`, `sender` or `receiver`.
    pub const fn reason(&self) -> &'static str {
        match self {
            DriverError::Active { .. } => "driver-active",
            DriverError::NotDriverDirectory { .. } => "not-driver-directory",
            DriverError::LogInDriverDirectory { .. } => "log-in-driver-directory",
            DriverError::Io { .. } => "io",
            DriverError::Counters(_) => "counters",
            DriverError::CommandRing(_) => "command-ring",
            DriverError::Broadcast(_) => "broadcast",
            DriverError::Log(_) => "log",
            DriverError::Conductor { .. } => "conductor",
            DriverError::LogDir(_) => "log-dir",
            DriverError::Recorder { .. } => "recorder",
            DriverError::Replayer { .. } => "replayer",
            DriverError::Sender { .. } => "sender",
            DriverError::Receiver { .. } => "receiver",
        }
    }
}

impl fmt::Display for DriverError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DriverError::Active { dir, pid: 0 } => write!(
                f,
                "driver refused (driver-active): another driver holds {}, running or starting \
                 there; its pid could not be read from the `pid` file there; stop that driver, \
                 or start this one on another directory; see {DOC}",
                dir.display()
            ),
            DriverError::Active { dir, pid } => write!(
                f,
                "driver refused (driver-active): another driver holds {}, running or starting \
                 there, pid {pid}; stop that driver, or start this one on another directory; \
                 see {DOC}",
                dir.display()
            ),
            DriverError::NotDriverDirectory {
                dir,
                entries,
                names,
            } => {
                let names = names
                    .iter()
                    .map(|name| format!("`{name}`"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let holds = match *entries {
                    1 => format!("one entry, {names}"),
                    n if n <= 3 => format!("{n} entries, {names}"),
                    n => format!("{n} entries, among them {names}"),
                };
                write!(
                    f,
                    "driver refused (not-driver-directory): {} is not empty and is not a \
                     driver's directory: it holds {holds}, and no `counters`, `command-ring` \
                     or `broadcast-buffer` of a driver; the driver removed nothing there and \
                     did not start; give it a directory that is empty or not there yet, with \
                     `--dir` or `CAVALRY_DIR`, or the default, which needs neither; see {DOC}",
                    dir.display()
                )
            }
            DriverError::LogInDriverDirectory {
                dir,
                log_dir,
                entry: None,
            } => write!(
                f,
                "driver refused (log-in-driver-directory): the log directory {} is the driver \
                 directory {}; a crash in the log's recovery would leave its catalog and \
                 segment files beside the driver's `pid`, and no later start could tell them \
                 from a person's files, so no driver would start there again; the driver made \
                 nothing and did not start; give the log a directory of its own with \
                 `--log-dir` or `CAVALRY_LOG_DIR`, or the default, which needs neither; see \
                 {DOC}",
                log_dir.display(),
                dir.display()
            ),
            DriverError::LogInDriverDirectory {
                dir,
                log_dir,
                entry: Some(entry),
            } => write!(
                f,
                "driver refused (log-in-driver-directory): the path to the log directory {} goes \
                 through `{entry}` in the driver directory {}, a name the driver makes there, \
                 which each start removes or writes over; the driver made nothing and did not \
                 start; give the log a directory outside the driver directory, or under a name \
                 there that is not a driver's, such as `log`, with `--log-dir` or \
                 `CAVALRY_LOG_DIR`, or the default, which needs neither; see {DOC}",
                log_dir.display(),
                dir.display()
            ),
            DriverError::Io { what, path, source } => write!(
                f,
                "driver failed (io): could not {what} at {}: {source}; check the directory's \
                 permissions and the space on its filesystem; see {DOC}",
                path.display()
            ),
            DriverError::Counters(error) => write!(f, "driver failed (counters): {error}"),
            DriverError::CommandRing(error) => write!(f, "driver failed (command-ring): {error}"),
            DriverError::Broadcast(error) => write!(f, "driver failed (broadcast): {error}"),
            DriverError::Log(error) => write!(f, "driver failed (log): {error}"),
            DriverError::Conductor { dir } => write!(
                f,
                "driver failed (conductor): the conductor thread of the driver at {} panicked; \
                 the directory may be half kept, and the next driver to start removes it; see {DOC}",
                dir.display()
            ),
            DriverError::LogDir(error) => write!(f, "driver failed (log-dir): {error}"),
            DriverError::Recorder { log_dir } => write!(
                f,
                "driver failed (recorder): the recorder thread of the driver on {} panicked; \
                 its recordings stay live in the catalog, and the next driver to open the \
                 directory stops them at what was written; see \
                 {DOC_RECORDER}",
                log_dir.display()
            ),
            DriverError::Replayer { log_dir } => write!(
                f,
                "driver failed (replayer): the replayer thread of the driver on {} panicked; \
                 its replays stopped where they were, and a client that was reading one sees \
                 its images end there; start the replays again on the next driver; see \
                 {DOC_REPLAYER}",
                log_dir.display()
            ),
            DriverError::Sender { dir } => write!(
                f,
                "driver failed (sender): the sender thread of the driver at {} panicked; its \
                 cavalry:udp publications stopped on the wire, and their receivers time their \
                 images out; add the publications again on the next driver; see \
                 {DOC_SENDER}",
                dir.display()
            ),
            DriverError::Receiver { dir } => write!(
                f,
                "driver failed (receiver): the receiver thread of the driver at {} panicked; its \
                 cavalry:udp subscriptions' images stopped filling, and their senders read not \
                 connected after the connection timeout; add the subscriptions again on the next \
                 driver; see {DOC_RECEIVER}",
                dir.display()
            ),
        }
    }
}

impl std::error::Error for DriverError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            DriverError::Io { source, .. } => Some(source),
            DriverError::Counters(error) => Some(error),
            DriverError::CommandRing(error) => Some(error),
            DriverError::Broadcast(error) => Some(error),
            DriverError::Log(error) => Some(error),
            DriverError::LogDir(error) => Some(error),
            DriverError::Active { .. }
            | DriverError::NotDriverDirectory { .. }
            | DriverError::LogInDriverDirectory { .. }
            | DriverError::Conductor { .. }
            | DriverError::Recorder { .. }
            | DriverError::Replayer { .. }
            | DriverError::Sender { .. }
            | DriverError::Receiver { .. } => None,
        }
    }
}

impl From<CountersError> for DriverError {
    fn from(error: CountersError) -> Self {
        DriverError::Counters(error)
    }
}

impl From<CommandRingError> for DriverError {
    fn from(error: CommandRingError) -> Self {
        DriverError::CommandRing(error)
    }
}

impl From<BroadcastError> for DriverError {
    fn from(error: BroadcastError) -> Self {
        DriverError::Broadcast(error)
    }
}

impl From<LogError> for DriverError {
    fn from(error: LogError) -> Self {
        DriverError::Log(error)
    }
}

impl From<DirError> for DriverError {
    fn from(error: DirError) -> Self {
        DriverError::LogDir(error)
    }
}
