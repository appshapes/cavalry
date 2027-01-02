//! `cavalry doctor`: explains a driver's state from its directory alone, counters first
//! (CLAUDE.md, invariant 4). [`examine`] opens the counters file and the command ring
//! read-only, as the layouts' pages say a reader does, runs every check, and returns a
//! [`Report`] whose findings each name the docs anchor that explains them;
//! [`examine_with`] adds the log directory: its backing, every recording's two positions,
//! and the catalog slots recovery could not repair (ADR 0025). Nothing here writes, and
//! nothing here is on the data plane.
//!
//! ```
//! use cavalry_control::doctor::{Level, examine};
//!
//! // A directory with no driver: one finding, failed, and it says what to do.
//! let dir = std::env::temp_dir().join(format!("cavalry-doctor-doc-{}", std::process::id()));
//! let report = examine(&dir);
//! assert!(!report.ok());
//! assert_eq!(report.findings[0].check, "driver-directory");
//! assert_eq!(report.findings[0].level, Level::Fail);
//! assert!(report.findings[0].message.contains("cavalry run"));
//! assert!(report.findings[0].doc.starts_with("https://appshapes.github.io/cavalry/"));
//! println!("{report}");
//! ```

use std::fmt;
use std::net::{Ipv4Addr, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use cavalry_driver::IdleStrategy;
use cavalry_driver::spec::IPC_TERM_LENGTH;
use cavalry_log::catalog::CatalogReader;
use cavalry_log::layout::{Descriptor, State as SlotState, locate};
use cavalry_log::{recordings, snapshots};
use cavalry_proto::client_protocol::{CLIENT_GONE_SUFFIX, CLIENT_LOCK_DIRECTORY};
use cavalry_proto::cluster::{
    CONTROL_TOGGLE_SNAPSHOT, EMPTY_MEMBER, Endpoint, LEADER_HEARTBEAT_TIMEOUT_NS, MAX_MEMBERS,
    STARTUP_CANVASS_TIMEOUT_NS, TURNED_AWAY_RECORDINGS, control_toggle_id, parse_members, quorum,
};
#[cfg(target_os = "linux")]
use cavalry_proto::udp::DATAGRAMS_PER_BURST;
use cavalry_proto::udp::{LINGER, MTU_LENGTH_DEFAULT, SOCKET_RCVBUF_LENGTH, UDP_TERM_LENGTH};
use cavalry_shm::command_ring::{CommandRing, CommandRingError, layout::DRIVER_CLOSED};
use cavalry_shm::counters::generated::{
    CHANNEL_DESTINATIONS, CHANNEL_IMAGES, CHANNEL_PUBLICATIONS, CHANNEL_SOCKET_RCVBUF,
    CHANNEL_SOCKET_SNDBUF, CHANNEL_STATUS, CLIENT_CONDUCTOR_PARKS_OVERDUE, CLIENT_REJECTED_FRAMES,
    CONDUCTOR_IDLE_STRATEGY as IDLE_STRATEGY_COUNTER, COUNTERS, COUNTERS_ALLOCATED,
    COUNTERS_ALLOCATION_FAILED, COUNTERS_HELD, IMAGE_CREATED, IMAGE_ENDED, IMAGE_HWM_POSITION,
    IMAGE_REBUILD_POSITION, PUBLICATION_LIMIT, PUBLICATION_POSITION, RECORDING_ARMED,
    RECORDING_ARMED_DROPPED, RECORDING_ARMED_FAILED, RECORDING_ARMED_STARTED, RECORDING_BYTES,
    RECORDING_INVALIDATED, RECORDING_POSITION, RECORDING_SYNCED_POSITION, RECORDING_WRITE_FAILED,
    SENDER_BYTES_UNSENT, SENDER_FLOW_CONTROL_RECEIVERS, SENDER_FLOW_CONTROL_RECEIVERS_FULL,
    SENDER_FLOW_CONTROL_RECEIVERS_TIMED_OUT, SENDER_JOINS_REFUSED, SENDER_LIMIT, SENDER_POSITION,
    SUBSCRIPTION_POSITION,
};
use cavalry_shm::counters::generated::{
    CLUSTER_APPEND_POSITION, CLUSTER_COMMIT_POSITION, CLUSTER_CONTROL_TOGGLE,
    CLUSTER_CONTROL_TOGGLE_TAKEN, CLUSTER_ELECTION_CAUSE, CLUSTER_ELECTION_STATE,
    CLUSTER_ELECTIONS_FAILED, CLUSTER_FLOOR_ANSWER, CLUSTER_FLOOR_ANSWERS_IGNORED,
    CLUSTER_IMAGES_BEYOND_BOUND, CLUSTER_IMAGES_GONE, CLUSTER_JOIN_POSITION_MISMATCHES,
    CLUSTER_LEADER_HEARTBEAT_TIMEOUTS, CLUSTER_LEADER_MEMBER_ID, CLUSTER_LEADER_QUORUM_LOSSES,
    CLUSTER_LEADERS_WITHHELD, CLUSTER_LEADERSHIP_TERM_ID, CLUSTER_LOG_IMAGES_LOST,
    CLUSTER_LOG_RECORDING_ID, CLUSTER_LOG_RECORDINGS_FORGOTTEN, CLUSTER_LOG_RECORDINGS_TURNED_AWAY,
    CLUSTER_LOG_RECORDINGS_UNSYNCED, CLUSTER_LOG_RECORDINGS_UNWRITTEN,
    CLUSTER_LOG_REPLICATIONS_UNAVAILABLE, CLUSTER_MESSAGES_REJECTED, CLUSTER_PROTOCOL_VERSION,
    CLUSTER_REPLIES_DROPPED, CLUSTER_REPLIES_STALE, CLUSTER_ROLE, CLUSTER_SERVICE_ACKS_REJECTED,
    CLUSTER_SERVICE_SNAPSHOT_START_POSITION, CLUSTER_SERVICE_SNAPSHOTS_FAILED,
    CLUSTER_SERVICE_SNAPSHOTS_PASSED_OVER, CLUSTER_SERVICE_SNAPSHOTS_TAKEN,
    CLUSTER_SERVICE_TIMER_CANCELS_DROPPED, CLUSTER_SERVICE_TIMER_EVENTS_PASSED_OVER,
    CLUSTER_SERVICE_TIMERS, CLUSTER_SNAPSHOTS_FAILED, CLUSTER_SNAPSHOTS_PASSED_OVER,
    CLUSTER_STANDBY, CLUSTER_STANDBY_VOTE_REQUESTS, CLUSTER_TIMERS, CLUSTER_TIMERS_CLEARED,
    CLUSTER_TRUNCATION_OWED, CLUSTER_TRUNCATIONS_FAULTED, CLUSTER_TRUNCATIONS_REFUSED,
    CLUSTER_VOTE_FLOOR, CLUSTER_VOTE_FLOORS_CLEARED, CLUSTER_VOTERS, CLUSTER_VOTERS_UNHEARD,
    CLUSTER_VOTES_WITHHELD,
};
use cavalry_shm::counters::generated::{
    DRIVER_REGISTRY_FULL, PUBLICATION_ADD_DEFERRED_WAITING, SUBSCRIPTION_ADD_DEFERRED_WAITING,
};
use cavalry_shm::counters::layout::VERSION as COUNTERS_VERSION;
use cavalry_shm::counters::{CounterId, CountersError, CountersReader, Scope};

use crate::config::Config;
use crate::config::generated::{
    CLUSTER_MEMBER_ID as MEMBER_ID_KEY, CLUSTER_MEMBERS as MEMBERS_KEY,
    CONDUCTOR_IDLE_STRATEGY as IDLE_STRATEGY_KEY, DIR as DIR_KEY, LOG_DIR as LOG_DIR_KEY,
};
use crate::driver_log::{DOC_START_AGAIN, DriverLog, run_again};

/// The driver timeout of `spec/client-protocol.md`: a heartbeat older than this is a
/// stopped driver.
const DRIVER_TIMEOUT: Duration = Duration::from_secs(10);

/// The fill of the command ring that is worth a finding.
const RING_FILL_WARNING: f64 = 0.5;

/// The share of the counters file allocated that is worth a finding.
const COUNTERS_FILL_WARNING: f64 = 0.9;

const DOC_DIRECTORY: &str =
    cavalry_proto::doc_url!("reference/client-protocol", "the-driver-directory");
const DOC_STANDBY: &str = cavalry_proto::doc_url!("how-to/promote-a-standby");
/// What to ask before a cluster member that runs is stopped.
const DOC_BEFORE_A_STOP: &str =
    cavalry_proto::doc_url!("how-to/run-a-cluster", "before-you-stop-a-member");
/// The section that says which members string a voter that lost its log directory starts with
/// while a standby's mark is changed. It is named in words beside its page: the URL of the
/// section is longer than what the C ABI keeps of a message whole (`spec/c-abi.md`).
const LOST_IN_A_CHANGE: &str = "\"If a voter loses its log directory during the change\"";
const DOC_RING_FULL: &str =
    cavalry_proto::doc_url!("reference/command-ring", "when-the-ring-is-full");
const DOC_COUNTERS_FULL: &str =
    cavalry_proto::doc_url!("reference/counters-file", "when-the-file-is-full");
/// Where a driver directory with no room for a log, and a memory limit below one, are
/// explained, with what to do (ADR 0185).
const DOC_DIRECTORY_ROOM: &str =
    cavalry_proto::doc_url!("how-to/run-the-driver", "when-it-does-not-work");
/// Where a registry refused as full and the adds held in it are explained, with what
/// to do (work item 452).
const DOC_HELD_ADDS: &str =
    cavalry_proto::doc_url!("how-to/publish-between-two-hosts", "when-it-does-not-work");
const DOC_COUNTERS: &str = cavalry_proto::doc_url!("reference/counters");
const DOC_RECORDS: &str =
    cavalry_proto::doc_url!("reference/client-protocol", "the-records-a-client-writes");
/// Why a subscriber's read ends an image (ADR 0232).
const DOC_LOG_REJECTS: &str =
    cavalry_proto::doc_url!("reference/log-buffer", "what-a-reader-rejects");
/// How long a client that has gone may hold its lock before doctor names it: every
/// client that closes holds it for a moment, until its objects are dropped.
const GONE_CLIENT_SECONDS: i64 = 2;
/// Where a consensus module's hold on its log directory is stated (ADR 0152).
const DOC_LOG_DIRECTORY_HELD: &str = cavalry_proto::doc_url!("reference/durable-log", "the-driver");
const DOC_COUNTERS_REJECTS: &str =
    cavalry_proto::doc_url!("reference/counters-file", "what-a-reader-rejects");
/// The host findings point at the bench host's page until a page on tuning a host for
/// Cavalry exists: it is the one page that says how each setting is changed.
const DOC_HOST: &str = cavalry_proto::doc_url!("how-to/set-up-a-bench-host");

/// The Linux filesystem types that live in memory: a log buffer on one of these never
/// waits on write-back. `/dev/shm` is a tmpfs on every common distribution.
const MEMORY_FILESYSTEMS: [&str; 3] = ["tmpfs", "ramfs", "hugetlbfs"];

/// Filesystem types that are not a disk of this host's own: an overlay a container
/// loses, or a network mount, where a sync and an advisory lock mean little. A log
/// directory on one is a finding (ADR 0025).
const OVERLAY_OR_NETWORK_FILESYSTEMS: [&str; 8] = [
    "overlay",
    "nfs",
    "nfs4",
    "cifs",
    "smb3",
    "9p",
    "fuse.sshfs",
    "afs",
];

/// The least free space under the log directory worth no finding: eight segment files
/// of 128 MiB, 1 GiB (ADR 0025).
const LOG_FREE_WARNING: u64 = 8 * 128 * 1024 * 1024;

/// The least share of its filesystem free under the log directory worth no finding
/// naming a purge: one part in this many, a tenth (ADR 0031).
const LOG_FREE_SHARE: u64 = 10;

/// The segment files one `purge segments` command removes within the client's 10 second
/// response timeout, one file's work per duty cycle, in the order of ten thousand (ADR
/// 0031); a finding that names a larger purge says to send it as several.
const SEGMENTS_PER_PURGE: i64 = 10_000;

const DOC_DURABLE_LOG_DRIVER: &str = cavalry_proto::doc_url!("reference/durable-log", "the-driver");
const DOC_RECORDING_COMMANDS: &str =
    cavalry_proto::doc_url!("reference/client-protocol", "commands");
/// Where an operator of a cluster member whose disk is full or filling is told what to do.
const DOC_MEMBERS_DISK: &str =
    cavalry_proto::doc_url!("how-to/run-a-cluster", "free-room-on-a-members-disk");
/// What to do when a recording of a member's log is gone or damaged.
const DOC_MEMBERS_RECORDING_GONE: &str = cavalry_proto::doc_url!(
    "how-to/run-a-cluster",
    "when-a-recording-of-a-members-log-was-deleted"
);
const DOC_UDP_SENDER: &str = cavalry_proto::doc_url!("reference/udp", "the-sender");
const DOC_UDP_RECEIVER: &str = cavalry_proto::doc_url!("reference/udp", "the-receiver");
const DOC_UDP_VALUES: &str = cavalry_proto::doc_url!("reference/udp", "values");

/// The least MTU an interface needs to carry a datagram of the stream's MTU whole: the
/// datagram and its IPv4 and UDP headers, 20 and 8 bytes (`spec/udp.md`, "Values"; ADR
/// 0044). A datagram longer than the interface's MTU is fragmented by the kernel, and a
/// lost fragment loses the whole datagram, or is dropped where fragmentation is off.
const INTERFACE_MTU_LEAST: u32 = MTU_LENGTH_DEFAULT + 20 + 8;

/// The least send buffer a send endpoint's socket needs: one datagram of the MTU,
/// and on Linux a burst, the sixteen datagrams one `sendmmsg` hands the socket in one call
/// (`spec/udp.md`, "Values"; ADR 0041). Elsewhere the sender sends one `sendmsg` per
/// datagram, so a burst never meets the buffer, and macOS's default, 9216 bytes from
/// `net.inet.udp.maxdgram`, holds one datagram: it is not a cap, and a burst as the
/// line there would name every send endpoint on a Mac.
#[cfg(target_os = "linux")]
const SNDBUF_LEAST: i64 = DATAGRAMS_PER_BURST as i64 * MTU_LENGTH_DEFAULT as i64;
#[cfg(not(target_os = "linux"))]
const SNDBUF_LEAST: i64 = MTU_LENGTH_DEFAULT as i64;

/// What [`SNDBUF_LEAST`] is, for the finding.
#[cfg(target_os = "linux")]
const SNDBUF_LEAST_WHAT: &str = "a burst, sixteen datagrams of the MTU in one sendmmsg";
#[cfg(not(target_os = "linux"))]
const SNDBUF_LEAST_WHAT: &str = "one datagram of the MTU";

/// What raises a send buffer below [`SNDBUF_LEAST`]. The driver sets no send buffer
/// (`spec/udp.md`, "Values"; ADR 0041), so the socket holds the operating system's
/// default for a new UDP socket, and the sysctl that moves it is the default's, not the
/// cap on `setsockopt(SO_SNDBUF)`, a call the driver never makes: on Linux
/// `net.core.wmem_default`, since `wmem_max` caps a buffer a socket asks for and does
/// not move one that asked for nothing; elsewhere `net.inet.udp.maxdgram`, the name XNU
/// and FreeBSD both give `udp_sendspace` (`net.inet.udp.sendspace` is no oid on macOS
/// 15), the buffer a new UDP socket is given there. Two arms, linux and not-linux, as
/// `cavalry-driver`'s `socket.rs` is written, so that exactly one is live on every
/// target.
#[cfg(target_os = "linux")]
const SNDBUF_REMEDY: &str = "raise net.core.wmem_default with sysctl (wmem_max caps a \
                             buffer a socket asks for, and the driver asks for none)";
#[cfg(not(target_os = "linux"))]
const SNDBUF_REMEDY: &str = "raise net.inet.udp.maxdgram with sysctl";

/// The receive buffer the driver asks of a send endpoint's socket (`spec/udp.md`,
/// "Values"), as the socket reads it back when the host granted the ask: on Linux
/// `getsockopt(SO_RCVBUF)` returns twice what `setsockopt` set, the kernel's allowance
/// for its own bookkeeping, so a host that granted the ask reads back twice it, and a
/// readback below that is `net.core.rmem_max` below the ask; elsewhere the socket reads
/// back what was set.
#[cfg(target_os = "linux")]
const RCVBUF_EXPECTED: i64 = 2 * SOCKET_RCVBUF_LENGTH as i64;
#[cfg(not(target_os = "linux"))]
const RCVBUF_EXPECTED: i64 = SOCKET_RCVBUF_LENGTH as i64;

/// What raises a receive buffer below [`RCVBUF_EXPECTED`]: the host's cap on a buffer
/// a socket asks for, which is what the driver does for this one. On Linux
/// `net.core.rmem_max`; elsewhere `kern.ipc.maxsockbuf`, the cap `sbreserve` applies on
/// macOS and the BSDs alike. Two arms, linux and not-linux, so that exactly one is live
/// on every target.
#[cfg(target_os = "linux")]
const RCVBUF_REMEDY: &str = "raise net.core.rmem_max with sysctl";
#[cfg(not(target_os = "linux"))]
const RCVBUF_REMEDY: &str = "raise kern.ipc.maxsockbuf with sysctl";

/// How serious a finding is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Level {
    /// The driver is not working: an operator acts now.
    Fail,
    /// Something is wrong or will be: an operator looks.
    Warn,
    /// A fact worth knowing, or a recommendation.
    Note,
}

impl Level {
    const fn name(self) -> &'static str {
        match self {
            Level::Fail => "FAIL",
            Level::Warn => "WARN",
            Level::Note => "note",
        }
    }
}

/// One finding: which check, how serious, what it means and what to do, and where the
/// docs explain it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    /// The check's name, stable, for a test or a dashboard.
    pub check: &'static str,
    /// How serious.
    pub level: Level,
    /// What was found and what the operator does next.
    pub message: String,
    /// The docs anchor that explains it.
    pub doc: &'static str,
}

/// Everything `doctor` found on one directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    /// The directory examined.
    pub dir: PathBuf,
    /// The findings, failures first.
    pub findings: Vec<Finding>,
    /// How many checks ran.
    pub checks: usize,
}

impl Report {
    /// Whether no check failed.
    pub fn ok(&self) -> bool {
        !self
            .findings
            .iter()
            .any(|finding| finding.level == Level::Fail)
    }

    /// The process exit code `cavalry doctor` ends with: 0 when no check failed, 1
    /// otherwise.
    pub fn exit_code(&self) -> u8 {
        u8::from(!self.ok())
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "cavalry doctor: {}, checks run: {}",
            self.dir.display(),
            self.checks
        )?;
        for finding in &self.findings {
            writeln!(
                f,
                "  {:<4} {:<22} {}; see {}",
                finding.level.name(),
                finding.check,
                finding.message,
                finding.doc
            )?;
        }
        let fails = self
            .findings
            .iter()
            .filter(|finding| finding.level == Level::Fail)
            .count();
        let warns = self
            .findings
            .iter()
            .filter(|finding| finding.level == Level::Warn)
            .count();
        write!(f, "  {fails} failed, {warns} warnings")
    }
}

fn now_nanos() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_nanos()).unwrap_or(i64::MAX)
        })
}

fn seconds(nanos: i64) -> f64 {
    nanos as f64 / 1e9
}

/// Runs every check on the driver directory `dir` and returns the report. A missing
/// directory or a dead driver stops the checks that need a running driver, and says so.
/// The log directory's checks need its path: [`examine_with`].
pub fn examine(dir: &Path) -> Report {
    examine_with(dir, None)
}

/// [`examine`], and with `log_dir` the log directory's checks too: the length of its
/// path, its backing, whether
/// the driver's user can write it and how much room it has (`log-directory-backing`,
/// the `log.dir` key's check), under a tenth of its filesystem free with the purge that
/// frees the most (`log-directory-space`), a cluster member's older snapshots
/// (`log-directory-snapshots`, ADR 0215), the catalog slots recovery set to invalid,
/// named (`recording-invalid`), every recording's two positions from the counters file,
/// with a recorder that holds its publisher (`recording-stalled`), and
/// failed
/// writes (`recording-write-failed`) as findings (ADR 0025, ADR 0101), and a recording over half
/// its filesystem, live by its gauge or stopped by its descriptor
/// (`recording-over-half`, ADR 0031).
pub fn examine_with(dir: &Path, log_dir: Option<&Path>) -> Report {
    examine_in(dir, log_dir, None)
}

/// [`examine_with`], and with `cluster` what the members string says of the cluster the
/// driver's member is in, so that a member with no leader is told whether it is the one
/// that leads ([`examine_config`]).
fn examine_in(dir: &Path, log_dir: Option<&Path>, cluster: Option<&Cluster>) -> Report {
    let mut findings = Vec::new();
    let mut checks = 0;
    if let Some(log_dir) = log_dir {
        checks += log_directory_checks(dir, log_dir, hosts_a_member_at(dir), &mut findings);
    }

    checks += 1;
    if !dir.is_dir() {
        findings.push(Finding {
            check: "driver-directory",
            level: Level::Fail,
            message: format!(
                "no driver directory at {}; point doctor at the directory the driver uses, or \
                 start a driver with {}",
                dir.display(),
                run_again(dir, None)
            ),
            doc: DOC_START_AGAIN,
        });
        // Where the driver will create it is already there, and its room is what a
        // driver started now would meet (ADR 0185).
        if cfg!(target_os = "linux") {
            let filesystem = nearest_existing(dir).and_then(filesystem_bytes);
            checks += room_check(dir, filesystem, &mut findings);
        }
        let host = host_checks(&mut findings);
        return finish(dir, findings, checks + host);
    }
    checks += backing_check(dir, &mut findings);
    // What the driver refuses a log for, said before it refuses one (ADR 0185). Both
    // are Linux's: there a log is given its room when it is created (ADR 0175), and
    // only there is a control group read.
    if cfg!(target_os = "linux") {
        checks += room_check(dir, filesystem_bytes(dir), &mut findings);
        checks += memory_limit_check(dir, driver_memory_limit(dir), &mut findings);
    }

    checks += 1;
    let start = || run_again(dir, CountersReader::open(dir).ok().as_ref());
    let running = match CommandRing::open(dir, false) {
        Ok(ring) => {
            let heartbeat = ring.consumer_heartbeat();
            let age = now_nanos().saturating_sub(heartbeat);
            let pid = ring.header().creator_pid();
            if heartbeat == DRIVER_CLOSED {
                findings.push(Finding {
                    check: "driver-heartbeat",
                    level: Level::Fail,
                    message: format!(
                        "the driver that made {} (pid {pid}) closed; its counters below are the \
                         last it wrote; start it again with {}",
                        dir.display(),
                        start()
                    ),
                    doc: DOC_START_AGAIN,
                });
                false
            } else if age > i64::try_from(DRIVER_TIMEOUT.as_nanos()).unwrap_or(i64::MAX) {
                findings.push(Finding {
                    check: "driver-heartbeat",
                    level: Level::Fail,
                    message: format!(
                        "the driver at {} (pid {pid}) stopped without closing: its heartbeat is \
                         {:.1} s old; the process died or is stalled; check whether pid {pid} is \
                         alive, then start it again with {}",
                        dir.display(),
                        seconds(age),
                        start()
                    ),
                    doc: DOC_START_AGAIN,
                });
                false
            } else {
                let up = now_nanos().saturating_sub(ring.header().start_timestamp());
                findings.push(Finding {
                    check: "driver-heartbeat",
                    level: Level::Note,
                    message: format!(
                        "the driver at {} (pid {pid}) is running, up {:.0} s, heartbeat {:.2} s old",
                        dir.display(),
                        seconds(up),
                        seconds(age)
                    ),
                    doc: DOC_DIRECTORY,
                });
                checks += 1;
                let used = ring.size();
                let fill = f64::from(used) / f64::from(ring.capacity());
                if fill >= RING_FILL_WARNING {
                    findings.push(Finding {
                        check: "command-ring-fill",
                        level: Level::Warn,
                        message: format!(
                            "the command ring holds {used} of {} bytes ({:.0}%): clients issue \
                             commands faster than the conductor reads them, or the conductor is \
                             stalled; look at the heartbeat above and at the clients",
                            ring.capacity(),
                            fill * 100.0
                        ),
                        doc: DOC_RING_FULL,
                    });
                }
                true
            }
        }
        Err(CommandRingError::NotReady) => {
            findings.push(Finding {
                check: "driver-heartbeat",
                level: Level::Warn,
                message: format!(
                    "the command ring at {} is not ready: a driver is creating it now, or died \
                     while creating it; run doctor again in a second",
                    dir.display()
                ),
                doc: DOC_DIRECTORY,
            });
            false
        }
        Err(error) => {
            findings.push(Finding {
                check: "driver-heartbeat",
                level: Level::Fail,
                message: format!(
                    "the command ring at {} cannot be read: {error}; the directory is not a \
                     driver's, or a driver died while creating it. A start remakes the ring in a \
                     driver's directory, and is refused in any other with \
                     `not-driver-directory`, naming what is in it. Start the driver with {}",
                    dir.display(),
                    start()
                ),
                doc: DOC_START_AGAIN,
            });
            false
        }
    };

    checks += counters_checks(dir, running, log_dir, cluster, &mut findings);
    checks += host_checks(&mut findings);
    finish(dir, findings, checks)
}

/// The `log.dir` key's check: the directory in memory loses every recording at a reboot;
/// on an overlay or a network filesystem a sync and a lock mean little; a directory the
/// driver's user cannot write, or with less than eight segment files of room, stops the
/// next recording. A directory that does not exist yet is a note: the driver creates it.
fn log_directory_checks(
    dir: &Path,
    log_dir: &Path,
    hosted: bool,
    findings: &mut Vec<Finding>,
) -> usize {
    let canonical = log_dir
        .canonicalize()
        .unwrap_or_else(|_| log_dir.to_path_buf());
    log_directory_checks_on(
        dir,
        log_dir,
        hosted,
        backing(&canonical),
        filesystem_bytes(&canonical),
        findings,
    )
}

/// [`log_directory_checks`] on what the directory is on and the room there. Apart from it
/// so a test can give it both. `hosted` says that the driver hosts a cluster member: a
/// directory with no list of the member's is then not the member's, as the default one that
/// `doctor` reads without `--log-dir`, and what it says of it must not move the member.
fn log_directory_checks_on(
    dir: &Path,
    log_dir: &Path,
    hosted: bool,
    backing: Backing,
    filesystem: Option<Filesystem>,
    findings: &mut Vec<Finding>,
) -> usize {
    // The path's length first, directory or not: the recorder opens each segment file
    // by its full path, and the standard library allocates a C string for a path of
    // 384 bytes or more instead of using its stack buffer, so a roll on the recorder
    // thread would allocate (`cavalry_log::recorder::LOG_DIR_PATH_LIMIT`).
    let mut checks = 1;
    let member_log = MemberLog::read(log_dir, hosted);
    let length = log_dir.as_os_str().len();
    if length > cavalry_log::recorder::LOG_DIR_PATH_LIMIT {
        let (advice, doc) = member_log.elsewhere(&format!(
            "a path of at most {} bytes",
            cavalry_log::recorder::LOG_DIR_PATH_LIMIT
        ));
        findings.push(Finding {
            check: "log-directory-backing",
            level: Level::Warn,
            message: format!(
                "the log directory's path {} is {length} bytes, over the {} under which a segment \
                 roll opens its file without allocating on the recorder thread (the standard \
                 library opens a path on its stack only under 384 bytes, and the longest segment \
                 name is {}); {advice}",
                log_dir.display(),
                cavalry_log::recorder::LOG_DIR_PATH_LIMIT,
                cavalry_log::recorder::LONGEST_SEGMENT_NAME
            ),
            doc,
        });
    }
    checks += 1;
    if !log_dir.is_dir() {
        findings.push(Finding {
            check: "log-directory-backing",
            level: Level::Note,
            message: format!(
                "no log directory at {} yet; the driver creates it when it starts, under its \
                 lock",
                log_dir.display()
            ),
            doc: LOG_DIR_KEY.anchor,
        });
        return checks;
    }
    match backing {
        Backing::Memory => {
            let (advice, doc) =
                member_log.elsewhere("a directory on a disk with room for the recordings");
            findings.push(Finding {
                check: "log-directory-backing",
                level: Level::Warn,
                message: format!(
                    "the log directory {} is in memory: a reboot loses every recording; {advice}",
                    log_dir.display()
                ),
                doc,
            });
        }
        Backing::Disk { fstype, mount }
            if OVERLAY_OR_NETWORK_FILESYSTEMS.contains(&fstype.as_str()) =>
        {
            let (advice, doc) = member_log.elsewhere("a directory on a disk of this host");
            findings.push(Finding {
                check: "log-directory-backing",
                level: Level::Warn,
                message: format!(
                    "the log directory {} is on {fstype} at {mount}, an overlay or network \
                     filesystem, where a sync does not make a byte durable on this host, the \
                     catalog's lock may not hold against another driver, and a cluster \
                     member's consensus module may not take its lock on the directory at all, \
                     as on NFS, where a member then does not start (`log-directory-lock`); \
                     {advice}",
                    log_dir.display()
                ),
                doc,
            })
        }
        Backing::Disk { .. } => {}
        Backing::Unknown => findings.push(Finding {
            check: "log-directory-backing",
            level: Level::Note,
            message: format!(
                "whether {} is on a disk of this host cannot be read here: on macOS the default \
                 is under the home directory, on disk; on Linux doctor reads the mount",
                log_dir.display()
            ),
            doc: LOG_DIR_KEY.anchor,
        }),
    }
    // Who holds the directory, read without trying its lock, which would refuse a
    // member that started at that moment (ADR 0152). Only Linux has the table, and it
    // shows only the holders it can: it never says that a directory is free.
    checks += 1;
    let holders = flock_holders(log_dir);
    for pid in &holders {
        findings.push(Finding {
            check: "log-directory-held",
            level: Level::Note,
            message: format!(
                "the log directory {} is held by pid {pid}, by the lock a cluster member's \
                 consensus module takes, so normally a member runs on it: a second member \
                 started on it, of any member id, is refused with `log-directory-held`; \
                 stop pid {pid} before you start another member there, or give the other \
                 member a driver and a log directory of its own",
                log_dir.display()
            ),
            doc: DOC_LOG_DIRECTORY_HELD,
        });
    }
    if holders.is_empty() && log_dir.join(cavalry_log::terms::FILE_NAME).is_file() {
        let message = if cfg!(target_os = "linux") {
            format!(
                "no process that holds the log directory {dir}, a cluster member's, is visible \
                 from here: /proc/locks lists only the locks of processes in doctor's pid \
                 namespace, so a member in another container is not shown, and on btrfs it \
                 gives a subvolume's files another device number; so a member may hold it \
                 all the same. `lsof {dir}`, run where the member runs, names the process \
                 that holds it",
                dir = log_dir.display()
            )
        } else {
            format!(
                "whether a consensus module holds the log directory {dir}, a cluster \
                 member's, cannot be read here: doctor does not try the lock, since a try \
                 refuses a member that starts at that moment, and this platform has no \
                 table of locks; `lsof {dir}` names a process that holds it",
                dir = log_dir.display()
            )
        };
        findings.push(Finding {
            check: "log-directory-held",
            level: Level::Note,
            message,
            doc: DOC_LOG_DIRECTORY_HELD,
        });
    }
    // Writable, without writing: the driver creates the catalog and every segment file in
    // the directory, so the directory's mode bits must let this user add entries; and
    // opening the catalog for writing is what the driver's lock needs, when there is one.
    checks += 1;
    let catalog = log_dir.join(cavalry_log::layout::CATALOG_FILE_NAME);
    if let Some(user) = UserIds::current()
        && let Ok(metadata) = std::fs::metadata(log_dir)
        && !user.may_add_entries(&metadata)
    {
        let (advice, doc) = member_log.elsewhere("a directory it can write");
        findings.push(Finding {
            check: "log-directory-backing",
            level: Level::Warn,
            message: format!(
                "the log directory {} cannot be written by this user (uid {}): its mode is \
                 {:o}, owner uid {}, group gid {}; the driver cannot create the catalog or a \
                 segment file there; run the driver as a user that owns the log directory, \
                 or give the directory to it; where neither can be, {advice}",
                log_dir.display(),
                user.uid,
                std::os::unix::fs::PermissionsExt::mode(&metadata.permissions()) & 0o7777,
                std::os::unix::fs::MetadataExt::uid(&metadata),
                std::os::unix::fs::MetadataExt::gid(&metadata)
            ),
            doc,
        });
    } else if catalog.is_file()
        && let Err(error) = std::fs::OpenOptions::new().append(true).open(&catalog)
    {
        findings.push(Finding {
            check: "log-directory-backing",
            level: Level::Warn,
            message: format!(
                "the catalog at {} cannot be opened for writing by this user: {error}; the \
                 driver must run as a user that owns the log directory, or the directory must \
                 be given to it",
                catalog.display()
            ),
            doc: LOG_DIR_KEY.anchor,
        });
    }
    checks += 1;
    if let Some(filesystem) = filesystem
        && filesystem.free < LOG_FREE_WARNING
    {
        let (advice, doc) = member_log.elsewhere("a directory with room");
        findings.push(Finding {
            check: "log-directory-backing",
            level: Level::Warn,
            message: format!(
                "the filesystem under {} has {} MiB free, less than eight segment files of \
                 128 MiB: the next recording, or the next segment of a live one, cannot be \
                 created; free space; where there is none to free, {advice}",
                log_dir.display(),
                filesystem.free / (1024 * 1024)
            ),
            doc,
        });
    }
    checks += low_space_check(dir, log_dir, hosted, filesystem, findings);
    checks += older_snapshots_check(dir, log_dir, findings);
    checks
}

/// This process's effective user and groups, read from `id -u` and `id -G`, which every
/// Unix has; `None` when either cannot be run or read, which is not a finding.
struct UserIds {
    uid: u32,
    gids: Vec<u32>,
}

impl UserIds {
    fn current() -> Option<UserIds> {
        let id = |flag: &str| -> Option<Vec<u32>> {
            let output = std::process::Command::new("id").arg(flag).output().ok()?;
            if !output.status.success() {
                return None;
            }
            String::from_utf8_lossy(&output.stdout)
                .split_whitespace()
                .map(|field| field.parse().ok())
                .collect()
        };
        let uid = *id("-u")?.first()?;
        Some(UserIds {
            uid,
            gids: id("-G")?,
        })
    }

    /// Whether the mode bits of a directory let this user create an entry in it: write
    /// and search, from the owner's, the group's or the others' bits, the first class
    /// that applies, as the kernel decides; root may always. An ACL is not read.
    fn may_add_entries(&self, metadata: &std::fs::Metadata) -> bool {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if self.uid == 0 {
            return true;
        }
        let mode = metadata.permissions().mode();
        let bits = if metadata.uid() == self.uid {
            mode >> 6
        } else if self.gids.contains(&metadata.gid()) {
            mode >> 3
        } else {
            mode
        };
        bits & 0o3 == 0o3
    }
}

/// The bytes of the filesystem under a path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Filesystem {
    /// Its size.
    total: u64,
    /// The bytes free to this user.
    free: u64,
}

/// The filesystem under `path`: its size, and the bytes free to a user who is not
/// the superuser, which is `df`'s "Available". Read in this process, so that an image
/// that holds the binary and no `df` is read too (ADR 0185): with `statvfs(3)`, and on
/// macOS with `statfs(2)`, whose block counts are 64 bits wide where that system's
/// `statvfs` has 32 and reads a volume of 16 TiB or more as less. `None` when the call
/// fails, which is not a finding.
fn filesystem_bytes(path: &Path) -> Option<Filesystem> {
    /// The C library's block counts and sizes are of different widths on different
    /// systems: widened here so that the lines below are the same on each.
    fn wide(count: impl Into<u128>) -> u64 {
        u64::try_from(count.into()).unwrap_or(u64::MAX)
    }
    #[cfg(target_os = "macos")]
    let (blocks, available, block) = {
        let said = nix::sys::statfs::statfs(path).ok()?;
        (
            wide(said.blocks()),
            wide(said.blocks_available()),
            wide(said.block_size()),
        )
    };
    #[cfg(not(target_os = "macos"))]
    let (blocks, available, block) = {
        let said = nix::sys::statvfs::statvfs(path).ok()?;
        (
            wide(said.blocks()),
            wide(said.blocks_available()),
            wide(said.fragment_size()),
        )
    };
    Some(Filesystem {
        total: blocks.saturating_mul(block),
        free: available.saturating_mul(block),
    })
}

/// A stopped recording's segment files, from its descriptor with no file read: the
/// segments from the retained position's to the one holding the stop position's last
/// byte, each of the segment file length (ADR 0031).
#[derive(Clone, Copy, Debug)]
struct StoppedRecording {
    recording_id: i64,
    /// The segment files it holds, by its descriptor.
    segments: i64,
    /// The segment files a `purge segments` to `purge_position` removes: those whose
    /// bytes lie wholly before the stop.
    purgeable: i64,
    segment_file_length: i64,
    /// The highest segment base at or below the stop position: the position a purge
    /// names, since a purge position must be a segment base and the stop is one only
    /// when the recording stopped on a boundary.
    purge_position: i64,
}

impl StoppedRecording {
    /// `None` for a recording that is live, deleted or invalid.
    fn from_descriptor(descriptor: &Descriptor) -> Option<Self> {
        if descriptor.state() != SlotState::Valid || descriptor.is_live() {
            return None;
        }
        let length = i64::from(descriptor.segment_file_length());
        let retained = descriptor.retained_position();
        let stop = descriptor.stop_position();
        let retained_base = locate(descriptor, retained).ok()?.segment_base_position;
        let held = (stop - retained_base).max(0);
        let purgeable = held / length;
        Some(StoppedRecording {
            recording_id: descriptor.recording_id(),
            segments: (held + length - 1) / length,
            purgeable,
            segment_file_length: length,
            purge_position: retained_base.saturating_add(purgeable.saturating_mul(length)),
        })
    }

    fn bytes(&self) -> u64 {
        u64::try_from(self.segments.saturating_mul(self.segment_file_length)).unwrap_or(0)
    }

    fn mib(&self, segments: i64) -> i64 {
        segments.saturating_mul(self.segment_file_length) / (1024 * 1024)
    }
}

/// The stopped recordings of the catalog at `log_dir`; none when there is no catalog
/// or it cannot be read, which is not this check's finding.
fn stopped_recordings(log_dir: &Path) -> Vec<StoppedRecording> {
    let Ok(catalog) = CatalogReader::open(log_dir) else {
        return Vec::new();
    };
    let Ok(slots) = catalog.slots() else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for slot in 0..slots {
        let Ok(recording_id) = i64::try_from(slot) else {
            break;
        };
        if let Ok(Some(descriptor)) = catalog.get(recording_id)
            && let Some(recording) = StoppedRecording::from_descriptor(&descriptor)
        {
            found.push(recording);
        }
    }
    found
}

/// The recordings of a cluster member among those of a log directory: its log's and its
/// snapshots'. A finding names no command that stops, purges or deletes one of them: a
/// member whose log was cut by command can vote without entries it has acknowledged, and
/// then entries that the cluster answered are lost; and a snapshot can be the only copy of
/// the log below it (work items 852, 853 and 858; ADR 0213, ADR 0215).
#[derive(Debug)]
enum MemberLog {
    /// The directory holds no member's log.
    None,
    /// The member's id, the recordings its two lists name, and those of them that hold an
    /// older snapshot, which can go.
    Listed {
        member_id: i32,
        recordings: Vec<i64>,
        older: Vec<i64>,
    },
    /// A member's log may be there, and which recordings hold it cannot be told.
    Unknown,
}

/// What to do where a member's log may be in the directory or in another one.
const WHICH_DIRECTORY: &str = "a cluster member's log can be here or in another directory, and \
     nothing here tells which: run doctor again with --log-dir set to the log directory that \
     the member was started with, and start the member on no other one. When it is this one, \
     its list of recordings cannot be read: cut nothing in it, and keep it whole";

impl MemberLog {
    /// Read from `log_dir`. `hosted` says that the driver hosts a member: a directory
    /// with no list is then not that member's.
    fn read(log_dir: &Path, hosted: bool) -> Self {
        let (log, held) = match (
            recordings::Listing::read(log_dir),
            snapshots::Listing::read(log_dir),
        ) {
            (Ok(None), Ok(None)) if !hosted => return MemberLog::None,
            (Ok(Some(log)), Ok(held)) => (log, held),
            _ => return MemberLog::Unknown,
        };
        let older = held.as_ref().map(older_snapshots).unwrap_or_default();
        let snapshots = held.map(|held| held.entries).unwrap_or_default();
        MemberLog::Listed {
            member_id: log.member_id,
            older,
            recordings: log
                .entries
                .iter()
                .map(|entry| entry.recording_id)
                .chain(snapshots.iter().map(|entry| entry.recording_id))
                .collect(),
        }
    }

    /// Whether the recording is of a member's log or holds a snapshot of it, or may.
    fn holds(&self, recording_id: i64) -> bool {
        match self {
            MemberLog::None => false,
            MemberLog::Listed { recordings, .. } => recordings.contains(&recording_id),
            MemberLog::Unknown => true,
        }
    }

    /// What to do about the room that one recording takes, one that the member
    /// [`holds`](Self::holds).
    fn advice_on(&self, recording_id: i64) -> String {
        match self {
            MemberLog::Listed {
                member_id, older, ..
            } if older.contains(&recording_id) => format!(
                "it holds an older snapshot of cluster member {member_id} or its service, \
                 which can go: the line `log-directory-snapshots` names it, with the command"
            ),
            _ => self.advice(),
        }
    }

    /// Where a log directory goes that cannot stay as it is, and the page that says how:
    /// by the key to `other`, or, where a member's log is in it, never without that log.
    fn elsewhere(&self, other: &str) -> (String, &'static str) {
        let whose = match self {
            MemberLog::None => {
                let advice = format!("set {}=<{other}>, or --log-dir", LOG_DIR_KEY.env);
                return (advice, LOG_DIR_KEY.anchor);
            }
            MemberLog::Listed { member_id, .. } => {
                format!("this directory holds cluster member {member_id}'s log")
            }
            MemberLog::Unknown => return (WHICH_DIRECTORY.to_string(), DOC_MEMBERS_DISK),
        };
        (
            format!(
                "{whose}: move the member with its whole log to {other}, by the steps of the \
                 page, and start it on no directory without that log"
            ),
            DOC_MEMBERS_DISK,
        )
    }

    /// What to do about the room that a recording of the member's log takes.
    fn advice(&self) -> String {
        let (whose, next) = match self {
            MemberLog::Listed { member_id, .. } => (
                format!("it is part of cluster member {member_id}'s log or snapshots"),
                "Give the filesystem more room, or move the member to a larger disk in time as \
                 the page says: nothing makes a member's log shorter",
            ),
            MemberLog::None | MemberLog::Unknown => (
                "it can be part of a cluster member's log or snapshots".to_string(),
                WHICH_DIRECTORY,
            ),
        };
        format!(
            "{whose}, and is not to be cut: a member whose log was cut can vote without \
             entries it has acknowledged. What to do: {next}"
        )
    }
}

/// The recordings of a member's list that hold an older snapshot: each but the newest of
/// its state.
fn older_snapshots(listing: &snapshots::Listing) -> Vec<i64> {
    let listed = listing.entries.iter().map(|entry| entry.recording_id);
    listed
        .filter(|recording_id| listing.is_newest(*recording_id) == Some(false))
        .collect()
}

/// A member's log as a driver's counters and its log directory show it: the directory
/// says so when the member has stopped too, and the counters when it is not known.
fn member_log_of(reader: &CountersReader, log_dir: Option<&Path>) -> MemberLog {
    let hosted = hosts_a_member(reader);
    match log_dir {
        Some(log_dir) => MemberLog::read(log_dir, hosted),
        None if hosted => MemberLog::Unknown,
        None => MemberLog::None,
    }
}

/// The `doctor` text of a static counter, for a driver beside a member's log or not. What
/// is right for another log directory can cost a member its log, so such a text of
/// `counters.toml` has two parts, and [`FOR_A_MEMBER`] begins the second.
fn text_for(text: &'static str, member_log: &MemberLog) -> &'static str {
    match (text.split_once(FOR_A_MEMBER), member_log) {
        (None, _) => text,
        (Some((others, _)), MemberLog::None) => others,
        (Some((_, members)), _) => members,
    }
}

/// What begins the part of a counter's text that is for a cluster member.
const FOR_A_MEMBER: &str = " For a cluster member: ";

/// Whether the driver at `dir` hosts a cluster member, by its counters file.
fn hosts_a_member_at(dir: &Path) -> bool {
    CountersReader::open(dir).is_ok_and(|reader| hosts_a_member(&reader))
}

/// Whether the driver whose counters these are hosts a cluster member.
fn hosts_a_member(reader: &CountersReader) -> bool {
    (0..reader.capacity()).any(|id| {
        matches!(reader.record(id), Ok(Some(record))
            if record.type_id() == cavalry_shm::counters::generated::CLUSTER_ROLE.0)
    })
}

/// `cavalry record` on the driver whose directory is `dir`, as a finding prints it before
/// what the command is to do. The directory is from the root, so that the command can be
/// typed as printed in any shell, wherever that stands and whatever driver its
/// environment names. And it comes first: a text that is cut short anywhere then leaves
/// no command that stops or removes a recording of the shell's own driver.
fn record_on(dir: &Path) -> String {
    format!("cavalry record --dir {}", from_root(dir).display())
}

/// `directory` from the root, or as it is where the working directory cannot be read.
fn from_root(directory: &Path) -> PathBuf {
    std::path::absolute(directory).unwrap_or_else(|_| directory.to_path_buf())
}

/// The purge that frees a stopped recording's segment files, for a finding. The commands
/// name `dir`, the driver that doctor read, as every printed command that stops, cuts or
/// deletes a recording does: without it they reach the driver of the shell they are
/// typed in, where a recording of the same id is another one. And they name `log_dir`,
/// whose catalog the recording is in: doctor can be given another directory than the
/// driver's, and `cavalry record` then refuses them (ADR 0234).
fn purge_advice(dir: &Path, log_dir: &Path, recording: &StoppedRecording) -> String {
    let several = if recording.purgeable > SEGMENTS_PER_PURGE {
        format!(
            ", sent as several purges of at most {SEGMENTS_PER_PURGE} segments each, one \
             command's work within the client's response timeout"
        )
    } else {
        String::new()
    };
    let record = format!(
        "{} --log-dir {}",
        record_on(dir),
        from_root(log_dir).display()
    );
    format!(
        "`{record} --purge {} --before {}` removes the {} segment files \
         before that position, the highest segment base at or below its stop, {} \
         MiB{several}, and `{record} --delete {}` removes every file of it",
        recording.recording_id,
        recording.purge_position,
        recording.purgeable,
        recording.mib(recording.purgeable),
        recording.recording_id,
    )
}

/// The free-space check (ADR 0031): under a tenth of the filesystem free, the finding
/// names the stopped recording whose segment files a purge would free the most of and
/// the `purge segments` command that removes them. Apart from
/// [`log_directory_checks`] so a test can give it a filesystem.
fn low_space_check(
    dir: &Path,
    log_dir: &Path,
    hosted: bool,
    filesystem: Option<Filesystem>,
    findings: &mut Vec<Finding>,
) -> usize {
    let Some(filesystem) = filesystem else {
        return 1;
    };
    if filesystem.free.saturating_mul(LOG_FREE_SHARE) >= filesystem.total {
        return 1;
    }
    let member_log = MemberLog::read(log_dir, hosted);
    let (members, others): (Vec<_>, Vec<_>) = stopped_recordings(log_dir)
        .into_iter()
        .filter(|recording| recording.purgeable > 0)
        .partition(|recording| member_log.holds(recording.recording_id));
    let largest = |recordings: Vec<StoppedRecording>| {
        recordings
            .into_iter()
            .max_by_key(|recording| recording.purgeable)
    };
    let mut doc = DOC_RECORDING_COMMANDS;
    let advice = match (largest(others), largest(members)) {
        (Some(recording), _) => format!(
            "recording {} holds the most segment files a purge frees, {} of {} MiB; {}",
            recording.recording_id,
            recording.purgeable,
            recording.mib(1),
            purge_advice(dir, log_dir, &recording)
        ),
        (None, Some(recording)) => {
            doc = DOC_MEMBERS_DISK;
            format!(
                "stopped recording {} holds {} whole segment files, and {}",
                recording.recording_id,
                recording.purgeable,
                member_log.advice_on(recording.recording_id)
            )
        }
        (None, None) if matches!(member_log, MemberLog::Unknown) => {
            doc = DOC_MEMBERS_DISK;
            WHICH_DIRECTORY.to_string()
        }
        (None, None) if !matches!(member_log, MemberLog::None) => {
            doc = DOC_MEMBERS_DISK;
            format!(
                "where a member's recording takes the room, {}",
                member_log.advice()
            )
        }
        (None, None) => format!(
            "no stopped recording holds a segment file a purge frees; free space, or set \
             {}=<a directory with room>, or --log-dir",
            LOG_DIR_KEY.env
        ),
    };
    findings.push(Finding {
        check: "log-directory-space",
        level: Level::Warn,
        message: format!(
            "the filesystem under {} has {} MiB free of {} MiB, under a tenth: {advice}",
            log_dir.display(),
            filesystem.free / (1024 * 1024),
            filesystem.total / (1024 * 1024)
        ),
        doc,
    });
    1
}

/// Names the recordings that hold a cluster member's older snapshots, its own and its
/// service's: nothing removes one by itself, nothing else says which recordings they are,
/// and with the log kept whole they are what a member can spare (ADR 0215). The newest of
/// each is not named, and `cavalry record` refuses it.
fn older_snapshots_check(dir: &Path, log_dir: &Path, findings: &mut Vec<Finding>) -> usize {
    let Ok(Some(listing)) = snapshots::Listing::read(log_dir) else {
        return 1;
    };
    let listed = older_snapshots(&listing);
    let older: Vec<String> = stopped_recordings(log_dir)
        .iter()
        .map(|recording| recording.recording_id)
        .filter(|recording_id| listed.contains(recording_id))
        .map(|recording_id| recording_id.to_string())
        .collect();
    let Some(first) = older.first() else {
        return 1;
    };
    findings.push(Finding {
        check: "log-directory-snapshots",
        level: Level::Note,
        message: format!(
            "these recordings hold older snapshots of cluster member {} or its service, and \
             nothing removes them by itself: {}. While the member runs, `{} --log-dir {} \
             --delete {first}` removes the first; the \
             page says when to delete none",
            listing.member_id,
            older.join(", "),
            record_on(dir),
            from_root(log_dir).display()
        ),
        doc: DOC_MEMBERS_DISK,
    });
    1
}

/// The check of each recording's bytes against its filesystem (ADR 0031): one over
/// half of it, from the `recording.bytes` gauge while it is live and from its
/// descriptor once stopped, is the one to purge before the filesystem fills. Apart from
/// [`recording_checks`] so a test can give it a filesystem.
fn over_half_checks(
    dir: &Path,
    log_dir: &Path,
    filesystem: Option<Filesystem>,
    live: &[(i64, i64)],
    member_log: &MemberLog,
    findings: &mut Vec<Finding>,
) -> usize {
    let Some(filesystem) = filesystem else {
        return 1;
    };
    let half = filesystem.total / 2;
    let total_mib = filesystem.total / (1024 * 1024);
    for &(recording_id, bytes) in live {
        if u64::try_from(bytes).unwrap_or(0) > half {
            if member_log.holds(recording_id) {
                findings.push(Finding {
                    check: "recording-over-half",
                    level: Level::Warn,
                    message: format!(
                        "live recording {recording_id} takes {} MiB, over half of the \
                         {total_mib} MiB filesystem under {}: {}",
                        bytes / (1024 * 1024),
                        log_dir.display(),
                        member_log.advice_on(recording_id)
                    ),
                    doc: DOC_MEMBERS_DISK,
                });
                continue;
            }
            let record = record_on(dir);
            findings.push(Finding {
                check: "recording-over-half",
                level: Level::Warn,
                message: format!(
                    "live recording {recording_id} takes {} MiB, over half of the {total_mib} \
                     MiB filesystem under {}: stop it with `{record} --stop {recording_id}` \
                     before the filesystem fills, then `{record} --purge {recording_id} --before \
                     <position or instant>` removes its segment files before that point",
                    bytes / (1024 * 1024),
                    log_dir.display()
                ),
                doc: DOC_RECORDING_COMMANDS,
            });
        }
    }
    for recording in stopped_recordings(log_dir) {
        if recording.bytes() > half {
            let (advice, doc) = if member_log.holds(recording.recording_id) {
                (
                    member_log.advice_on(recording.recording_id),
                    DOC_MEMBERS_DISK,
                )
            } else {
                (
                    purge_advice(dir, log_dir, &recording),
                    DOC_RECORDING_COMMANDS,
                )
            };
            findings.push(Finding {
                check: "recording-over-half",
                level: Level::Warn,
                message: format!(
                    "recording {} takes {} MiB by its descriptor, {} segment files, over half \
                     of the {total_mib} MiB filesystem under {}: {}",
                    recording.recording_id,
                    recording.mib(recording.segments),
                    recording.segments,
                    log_dir.display(),
                    advice
                ),
                doc,
            });
        }
    }
    1
}

/// The counters file: full or filling, then every static counter whose `doctor` text
/// applies when it is above 0, then the recordings.
fn counters_checks(
    dir: &Path,
    running: bool,
    log_dir: Option<&Path>,
    cluster: Option<&Cluster>,
    findings: &mut Vec<Finding>,
) -> usize {
    let reader = match CountersReader::open_to_read(dir) {
        Ok(reader) => reader,
        Err(CountersError::NotReady) => {
            findings.push(Finding {
                check: "counters-file",
                level: Level::Warn,
                message: format!(
                    "the counters file at {} is not ready: a driver is creating it now, or died \
                     while creating it; run doctor again in a second",
                    dir.display()
                ),
                doc: DOC_COUNTERS_REJECTS,
            });
            return 1;
        }
        // A file of a version after this program's: the driver there is of a newer
        // build. The file's own message is for a client and its driver, which must stop
        // together, and a restart remakes nothing that is wrong. This program only
        // reads, and has one thing to do.
        Err(CountersError::Version { found }) if found > COUNTERS_VERSION => {
            findings.push(Finding {
                check: "counters-file",
                level: if running { Level::Fail } else { Level::Warn },
                message: format!(
                    "the counters file at {} is at version {found}, and this `cavalry doctor` \
                     reads up to version {COUNTERS_VERSION}: the driver there is of a newer \
                     build of Cavalry than this program, and nothing is wrong with its file; \
                     run the `cavalry doctor` of the driver's own build",
                    dir.display()
                ),
                doc: DOC_COUNTERS_REJECTS,
            });
            return 1;
        }
        Err(error) => {
            findings.push(Finding {
                check: "counters-file",
                level: if running { Level::Fail } else { Level::Warn },
                message: format!(
                    "the counters file at {} cannot be read: {error}; the file is corrupt, from \
                     another version, or not a driver's; restart the driver: it remakes the \
                     file in a driver's directory, and refuses any other with \
                     `not-driver-directory`, naming what is in it. When the driver hosts a \
                     cluster member, read {DOC_BEFORE_A_STOP} first",
                    dir.display()
                ),
                doc: DOC_COUNTERS_REJECTS,
            });
            return 1;
        }
    };
    let mut checks = 1;
    let capacity = i64::from(reader.capacity());
    let read = |name: &'static str, id: CounterId, findings: &mut Vec<Finding>| {
        read_static(&reader, name, id, findings)
    };
    let allocated = read("counters.allocated", COUNTERS_ALLOCATED, findings);
    let failed = read(
        "counters.allocation_failed",
        COUNTERS_ALLOCATION_FAILED,
        findings,
    );
    if let (Some(allocated), Some(failed)) = (allocated, failed) {
        if failed > 0 {
            findings.push(Finding {
                check: "counters-file",
                level: Level::Fail,
                message: format!(
                    "{failed} counter allocations were refused: the counters file is full at \
                     {allocated} of {capacity}; publications and subscriptions were refused \
                     with them; close what is not used; the capacity is fixed in this version"
                ),
                doc: DOC_COUNTERS_FULL,
            });
        } else if allocated as f64 >= capacity as f64 * COUNTERS_FILL_WARNING {
            findings.push(Finding {
                check: "counters-file",
                level: Level::Warn,
                message: format!(
                    "the counters file is {allocated} of {capacity} allocated: the next \
                     publications or subscriptions will be refused when it is full; close what \
                     is not used; the capacity is fixed in this version"
                ),
                doc: DOC_COUNTERS_FULL,
            });
        }
    }
    checks += driver_log_check(&reader, log_dir, running, findings);
    // The counters with a check of their own below are reported there, never a second
    // time here.
    let member_log = member_log_of(&reader, log_dir);
    for def in COUNTERS.iter().filter(|def| {
        def.scope == Scope::Static
            && !def.doctor.is_empty()
            && def.id != COUNTERS_ALLOCATED
            && def.id != COUNTERS_ALLOCATION_FAILED
            && def.id != RECORDING_WRITE_FAILED
            && def.id != RECORDING_INVALIDATED
            && def.id != RECORDING_ARMED
            && def.id != COUNTERS_HELD
    }) {
        checks += 1;
        let Some(value) = read(def.name, def.id, findings) else {
            continue;
        };
        if value > 0 {
            findings.push(Finding {
                check: def.name,
                level: Level::Warn,
                message: format!(
                    "{} is {value}: {}",
                    def.name,
                    text_for(def.doctor, &member_log)
                ),
                doc: DOC_COUNTERS,
            });
        }
    }
    // Records held for their writers (ADR 0179). The gauge alone is no finding: it is
    // above 0 for a moment at every subscription and client that closes. A client
    // that has gone and whose process still holds its lock is one: the driver has
    // given its lock file the name `clients/<client id>.gone`, and removes the file
    // within the lock check interval of the lock being let go. Only a running driver
    // tries the locks: a `.gone` file that a driver that stopped or died left in its
    // directory says nothing of any process, and the `driver-heartbeat` finding
    // already says to start a driver, which removes `clients/`.
    if running {
        checks += 1;
        if let Some(held) = read("counters.held", COUNTERS_HELD, findings) {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| {
                    i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
                });
            for (client, file) in gone_clients(dir, now) {
                findings.push(Finding {
                    check: "counters.held",
                    level: Level::Warn,
                    message: format!(
                        "client {client} closed or was timed out, and its process still holds \
                         its lock, {CLIENT_LOCK_DIRECTORY}/{file}: a thread of it may still \
                         store into its counters, so the driver gives their records to \
                         nobody. counters.held is {held}. The process is stopped, or it keeps \
                         an object of that client alive: continue or end the process, or drop \
                         the client and what was made from it, and the records are free \
                         within the lock check interval and the counter reuse timeout"
                    ),
                    doc: DOC_RECORDS,
                });
            }
        }
    }
    // What a client counts of itself: the parks of its conductor that its watch ended
    // (ADR 0177) and the reads that failed (ADR 0232). Each such client adds the counter
    // at its first, so most clients have none. One finding for each client that has one
    // above 0, named by the client id in its key.
    for (counter, doc) in [
        (CLIENT_CONDUCTOR_PARKS_OVERDUE, DOC_COUNTERS),
        (CLIENT_REJECTED_FRAMES, DOC_LOG_REJECTS),
    ] {
        checks += 1;
        let Some(def) = COUNTERS.iter().find(|def| def.id == counter) else {
            continue;
        };
        for id in 0..reader.capacity() {
            let Some(fields) = reader.record(id).ok().flatten() else {
                continue;
            };
            if fields.type_id() != def.id.0 {
                continue;
            }
            let Some(client) = fields
                .key()
                .get(..8)
                .and_then(|key| <[u8; 8]>::try_from(key).ok())
                .map(i64::from_le_bytes)
            else {
                continue;
            };
            let value = reader.read(id).unwrap_or(0);
            if value > 0 {
                findings.push(Finding {
                    check: def.name,
                    level: Level::Warn,
                    message: format!("client {client}'s {} is {value}: {}", def.name, def.doctor),
                    doc,
                });
            }
        }
    }
    // The adds held behind an endpoint that is closing each take a slot of their
    // registry until they run (ADR 0049, ADR 0153, ADR 0154), so a registry can refuse
    // an add with code 10 while fewer are registered than it holds. A wait is a
    // receiver or sender cycle or a few while the driver keeps up, so a held add seen
    // here at all is a thread that is behind. The gauges say what holds now, so a driver
    // that has stopped has nothing held, whatever it left in them. And they say nothing
    // of what was held at an earlier refusal: `driver.registry_full` counts every
    // code 10 since the driver started, so the finding never says a held add took a
    // slot from a past refusal, only that one can have.
    if running {
        let mut registry_full = None;
        for (name, id, command, registry, holder) in [
            (
                "subscription.add_deferred_waiting",
                SUBSCRIPTION_ADD_DEFERRED_WAITING,
                "add subscription",
                "subscriptions",
                "a receive endpoint whose last subscription was removed, or the control \
                 socket of a closed publication on the endpoint's address,",
            ),
            (
                "publication.add_deferred_waiting",
                PUBLICATION_ADD_DEFERRED_WAITING,
                "add publication",
                "publications",
                "a receive endpoint on the publication's control address whose last \
                 subscription was removed",
            ),
        ] {
            checks += 1;
            let Some(held) = read(name, id, findings) else {
                continue;
            };
            if held <= 0 {
                continue;
            }
            // Read once, and only for a held add: the static loop above reports it too.
            let full = *registry_full.get_or_insert_with(|| {
                read_static(
                    &reader,
                    "driver.registry_full",
                    DRIVER_REGISTRY_FULL,
                    &mut Vec::new(),
                )
                .unwrap_or(0)
            });
            let refused = if full > 0 {
                format!(
                    "; driver.registry_full is {full}, so an add was refused with code 10 since \
                     the driver started: if its message named the {registry} registry, that \
                     refusal may have come while fewer were registered than the registry \
                     holds, since held adds take slots too, but the counters do not say \
                     whether an add was held when it came; closing what is not used frees \
                     slots either way"
                )
            } else {
                String::new()
            };
            let (commands, wait, holding) = if held == 1 {
                ("command", "waits", "holding")
            } else {
                ("commands", "wait", "each holding")
            };
            findings.push(Finding {
                check: name,
                level: Level::Warn,
                message: format!(
                    "{held} `{command}` {commands} {wait} now for {holder} to close, {holding} a \
                     slot of the {registry} registry{refused}; a wait lasts a receiver or \
                     sender cycle or a few while the driver keeps up, and is refused with \
                     code 4 at the closing endpoint wait, so a held add seen here is a driver \
                     thread that is behind: give the driver's threads the CPU they need; if a \
                     recording of a retired image or of a closed publication has not stopped, \
                     check recording.write_failed and the log directory's disk"
                ),
                doc: DOC_HELD_ADDS,
            });
        }
    }
    // An armed recording that started, failed or was dropped is armed no more: the
    // counter's own sentence compares the four, so the check does, and a recording a
    // cluster's follower armed and its leader's image started is nothing to report.
    checks += 1;
    let armed = [
        read("recording.armed", RECORDING_ARMED, findings),
        read("recording.armed_started", RECORDING_ARMED_STARTED, findings),
        read("recording.armed_failed", RECORDING_ARMED_FAILED, findings),
        read("recording.armed_dropped", RECORDING_ARMED_DROPPED, findings),
    ];
    if let [Some(armed), Some(started), Some(failed), Some(dropped)] = armed {
        let waiting = armed - started - failed - dropped;
        if waiting > 0 {
            findings.push(Finding {
                check: "recording.armed",
                level: Level::Warn,
                message: format!(
                    "{waiting} armed recording(s) wait for an image: recording.armed is {armed} \
                     and {started} started, {failed} failed and {dropped} were dropped; check \
                     the publisher and the channel, and that the subscription's endpoint is \
                     the one the publication sends to"
                ),
                doc: DOC_COUNTERS,
            });
        }
    }
    // The conductor's idle strategy, from the counter the driver stored it in: the check
    // of the `conductor.idle.strategy` key (config.toml). What a stopped driver ran with
    // is nothing to act on, so it is read only while the driver runs.
    if running {
        checks += 1;
        if let Some(value) = read("conductor.idle_strategy", IDLE_STRATEGY_COUNTER, findings) {
            idle_strategy_check(value, findings);
        }
    }
    checks += recording_checks(&reader, dir, log_dir, findings);
    checks += udp_checks(&reader, running, findings);
    checks += cluster_checks(&reader, running, cluster, findings);
    checks
}

const DOC_CLUSTER: &str = cavalry_proto::doc_url!("how-to/run-a-cluster", "when-it-does-not-work");
/// Where `cavalry snapshot` and a request that waits are explained.
const DOC_SNAPSHOT: &str =
    cavalry_proto::doc_url!("how-to/ask-for-a-snapshot", "when-it-does-not-work");

/// A member's counts that no other check of a member reads, each with a `counters.toml`
/// doctor sentence that says what to do when it is above 0: each is reported by its
/// name with that sentence, as a static counter is (`counters_checks`), since a client
/// counter is not in that loop. A peer of another major shows in the first, a leader
/// gone silent in the second, the leader's log stream lost in the third. The next
/// three are of the two files a member writes of its log's recordings: the one for
/// its service in its driver directory that it could not write (ADR 0103), the list
/// in its log directory that it could not write or sync, so that a recording stayed
/// out of its log, and a recording of its log that it forgot, after which it starts
/// again on its log directory only from a snapshot at or above where its log then
/// begins (ADR 0108, ADR 0130). The next two are of its snapshots: one that it gave
/// up while it ran (ADR 0129), and one that its start could not read and passed
/// over for an older one, or for none (ADR 0130). The last three are of the
/// snapshots of the service beside it: a service ack for which the member listed
/// nothing, a snapshot the service gave up (ADR 0131), and a snapshot the service
/// was told of at its start and passed over (ADR 0132). The service counts the
/// last two under its member's id. The next is a standby's: a request vote that
/// reached it, from a member whose string gives it a vote (ADR 0134). The last two
/// are of a voter that started on an empty log directory (ADR 0145): a request vote
/// it answered with nothing while it withholds its vote, and a leader it passed over
/// while its log was empty. The second to last is reported only while the member's
/// log is still empty and it has no leader, since the core counts it only then and the
/// count does not fall ([`cluster_checks`]). The last is a truncation of the member's
/// log whose command or write faulted, which the member owed until one finished (ADR
/// 0148). After it, two of a service's timers (ADR 0151): a member that removed
/// every timer it held, its table full with none marked, so that some of them were
/// pending nowhere, and a cancel that the service beside it dropped, which it
/// counts under its member's id. The last is a floor answer the member read and did
/// not take, one for another run, term or leader (ADR 0163). After it, the images that
/// its polls could not read: beyond the 256 one subscription holds, and gone before
/// they were opened (ADR 0223).
const MEMBER_COUNTS: [CounterId; 20] = [
    CLUSTER_MESSAGES_REJECTED,
    CLUSTER_LEADER_HEARTBEAT_TIMEOUTS,
    CLUSTER_LOG_IMAGES_LOST,
    CLUSTER_LOG_RECORDINGS_UNWRITTEN,
    CLUSTER_LOG_RECORDINGS_UNSYNCED,
    CLUSTER_LOG_RECORDINGS_FORGOTTEN,
    CLUSTER_SNAPSHOTS_FAILED,
    CLUSTER_SNAPSHOTS_PASSED_OVER,
    CLUSTER_SERVICE_ACKS_REJECTED,
    CLUSTER_SERVICE_SNAPSHOTS_FAILED,
    CLUSTER_SERVICE_SNAPSHOTS_PASSED_OVER,
    CLUSTER_STANDBY_VOTE_REQUESTS,
    CLUSTER_VOTES_WITHHELD,
    CLUSTER_LEADERS_WITHHELD,
    CLUSTER_TRUNCATIONS_FAULTED,
    CLUSTER_TIMERS_CLEARED,
    CLUSTER_SERVICE_TIMER_CANCELS_DROPPED,
    CLUSTER_FLOOR_ANSWERS_IGNORED,
    CLUSTER_IMAGES_BEYOND_BOUND,
    CLUSTER_IMAGES_GONE,
];

/// The counters that a service adds, as a client of its member's driver, each keyed
/// by the member's id (`spec/cluster.md`, "Counters", "Snapshots", "Timers"): its
/// dropped replies when it first opens its member's log; two for a start from a
/// snapshot, before it reads one; and five together, two of its snapshots and three of
/// its timers, when it first opens its member's log too (ADR 0168), where a service of
/// a build before that ADR added them at the first of its first snapshot, the first
/// thing it had to tell its member of a timer and the first timer event it passed
/// over. It holds each from then to its close, and the driver frees them when its client closes or times out.
/// So a member with none of them in its driver's counters has no service beside it
/// that has opened its log or begun a start from a snapshot (ADR 0167). A program
/// that reads the committed log and is no service adds none. A new counter that a
/// service adds is added here, and to the list in the test that names these.
const SERVICE_COUNTERS: [CounterId; 8] = [
    CLUSTER_REPLIES_DROPPED,
    CLUSTER_SERVICE_SNAPSHOT_START_POSITION,
    CLUSTER_SERVICE_SNAPSHOTS_PASSED_OVER,
    CLUSTER_SERVICE_SNAPSHOTS_TAKEN,
    CLUSTER_SERVICE_SNAPSHOTS_FAILED,
    CLUSTER_SERVICE_TIMERS,
    CLUSTER_SERVICE_TIMER_EVENTS_PASSED_OVER,
    CLUSTER_SERVICE_TIMER_CANCELS_DROPPED,
];

/// Where a cluster session's findings are explained.
const DOC_SESSIONS: &str = cavalry_proto::doc_url!("reference/cluster", "sessions");

/// The cluster's counters whose key is a cluster session id, an `i64`, and not a
/// member id (`spec/cluster.md`, "Counters"; ADR 0121). A client adds one for a session
/// it holds, on its own driver, which need be no member's, so its record says nothing
/// of a member. [`cluster_checks`] keeps these out of its grouping by member, where
/// the low half of a session id would be read as a member that has no role and no
/// leader, and reports each one above 0 by its name, with the session and the
/// counter's doctor sentence, as it reports a member's counts. A new counter keyed by
/// a session goes here, and a test holds the list to what `counters.toml` says of
/// each counter's key.
const SESSION_COUNTS: [CounterId; 1] = [CLUSTER_REPLIES_STALE];

/// One cluster member as its counters show it (`spec/cluster.md`, "Counters"): what its
/// consensus module stored, by the member id in each counter's key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct MemberCounters {
    id: i32,
    role: Option<i64>,
    election_state: Option<i64>,
    term: Option<i64>,
    append_position: Option<i64>,
    commit_position: Option<i64>,
    elections_failed: i64,
    join_position_mismatches: i64,
    leader_quorum_losses: i64,
    /// `cluster.leader_member_id`: the member this one leads as or follows, −1 while it
    /// has none (ADR 0102); `None` while the counters file holds no such record for
    /// the member, whose consensus module adds its counters one after another when it
    /// starts.
    leader: Option<i64>,
    /// `cluster.election_cause`: why its last election began; `None` as above.
    cause: Option<i64>,
    /// `cluster.truncations_refused` and `cluster.log_replications_unavailable`, the
    /// two rules a member can fail an election on besides the join.
    truncations_refused: i64,
    replications_unavailable: i64,
    /// `cluster.voters`: the members the member's own string gives a vote, one bit
    /// each in the rising order of their ids (ADR 0134); `None` while the counters
    /// file holds no such record, as for a member of a version before it.
    voters: Option<i64>,
    /// `cluster.standby`: 1 when the member's own string marks it a standby; `None`
    /// as above.
    standby: Option<i64>,
    /// `cluster.protocol_version`: the member's own version of `spec/cluster.md`, in
    /// semantic form (ADR 0137); `None` while the counters file holds no such record,
    /// as for a member of a build older than the counter: every build of version 0,
    /// and the first build of version 1.
    protocol_version: Option<i64>,
    /// `cluster.vote_floor`: the vote floor the member holds, which it withholds its vote
    /// while it holds, −1 for none or once cleared (ADR 0145, ADR 0161); `None` while the
    /// counters file holds no such record, as for a member of a build older than the
    /// counter.
    vote_floor: Option<i64>,
    /// `cluster.log_recording_id`: the recording of the live log that the member holds, −1
    /// for none; `None` while the counters file holds no such record.
    log_recording: Option<i64>,
    /// What tells a member that waits for earlier runs' publications (ADR 0231), over every
    /// record keyed by the member and not the last alone. The driver keeps the counters of
    /// a run whose process was killed for as long as its publications, so such a member
    /// has the counters of killed runs beside its own, in any order. Whether an election
    /// state is leader log replication, whether a `cluster.log_recording_id` is −1, whether
    /// one names a recording that the driver is making, and the highest
    /// `cluster.log_recordings_turned_away`.
    begins_to_lead: bool,
    names_no_recording: bool,
    names_live_recording: bool,
    turned_away: i64,
    /// `cluster.voters_unheard`: the voters the member has not heard report in its
    /// present election (work item 476); `None` while the counters file holds no such
    /// record, as for a member of a build older than the counter.
    voters_unheard: Option<i64>,
    /// `cluster.truncation_owed`: the position of the truncation the member owes, −1
    /// for none (ADR 0148); `None` while the counters file holds no such record, as
    /// for a member of a build older than the counter.
    truncation_owed: Option<i64>,
    /// `cluster.vote_floors_cleared`: the vote floors the member cleared, having joined a
    /// leader's live log (ADR 0161); `None` while the counters file holds no such
    /// record, as for a member of a build before ADR 0161, which never clears its floor
    /// and votes once its log has reached it.
    vote_floors_cleared: Option<i64>,
    /// `cluster.floor_answer`: the lowest log position of the floor answers the member
    /// took since it stored its vote floor, −1 for none (ADR 0163); `None` while the
    /// counters file holds no such record, as for a member of a version before 3 of the
    /// cluster protocol, which clears its floor with no answer.
    floor_answer: Option<i64>,
    /// `cluster.timers`: how many timers the member holds, each told to it by the
    /// service beside it (ADR 0151); `None` while the counters file holds no such
    /// record, as for a member of a build that holds none.
    timers: Option<i64>,
    /// `cluster.service_timers`: how many timers are pending in the service beside
    /// the member, which the service stores under its member's id; `None` while no
    /// service beside the member has added it.
    service_timers: Option<i64>,
    /// Whether the file holds one of [`SERVICE_COUNTERS`] keyed by the member: a
    /// service runs beside it.
    serves: bool,
    /// The highest id among the control toggles beside the member that ask for a
    /// snapshot, each a counter that a `cavalry snapshot` adds and removes
    /// (`spec/cluster.md`, "The control toggle"; ADR 0147); `None` while there is
    /// none, which is nearly always.
    toggle: Option<i64>,
    /// `cluster.control_toggle_taken`: the id of the toggle the member took last, −1
    /// for none; `None` while the counters file holds no such record, as for a member
    /// of a build that takes no toggle.
    toggle_taken: Option<i64>,
    /// The values of [`MEMBER_COUNTS`], in its order.
    counts: [i64; MEMBER_COUNTS.len()],
}

impl MemberCounters {
    /// The member this one has taken as its leader, when its gauge names one that is
    /// not itself.
    fn followed(&self) -> Option<i32> {
        self.leader
            .and_then(|leader| i32::try_from(leader).ok())
            .filter(|&leader| leader >= 0 && leader != self.id)
    }
}

/// What `cluster.protocol_version` says, as the last clause of a member's note: the
/// version of the cluster protocol the member runs (`spec/cluster.md`, "Versions and
/// the upgrade"; ADR 0137). The gauge holds the version in semantic form, the major
/// times 65536, the minor times 256 and the patch, added. While the major is 0 the
/// page's version is the minor, so the clause names it first and the semantic form
/// after it: 256 is `version 1 of the cluster protocol, 0.1.0`. A member whose
/// counters hold no such gauge runs a build older than the counter, which is every
/// build of version 0 and the first build of version 1, the tree before ADR 0137:
/// the clause says that, and does not say which of the two versions it is, since
/// nothing in the counters file tells them apart. A gauge that holds 0 is not stored
/// yet: a member adds the counter and stores its version straight after, and a
/// counter holds 0 between its allocation and its first store, so a doctor that runs
/// between the two reads 0, which no build stores. The clause says that, and names
/// no version 0.
/// The members of a cluster may be of different versions of one major, as they are
/// during an upgrade, so the clause is said of every member and is no finding.
fn protocol_version_text(version: Option<i64>) -> String {
    let Some(value) = version else {
        return "; it has no cluster.protocol_version, so it runs a build older than that \
                counter: version 0 of the cluster protocol, or the first build of version 1"
            .to_string();
    };
    // The 0 of the counter's allocation, before the member's one store.
    if value == 0 {
        return "; its cluster.protocol_version is not stored yet, as for a moment while a \
                member starts"
            .to_string();
    }
    // A version is an i32 that is not negative (`spec/cluster.md`, "Encoding").
    match i32::try_from(value) {
        Ok(version) if version >= 0 => {
            let (major, minor, patch) = (version >> 16, (version >> 8) & 0xff, version & 0xff);
            if major == 0 {
                format!(
                    "; it runs version {minor} of the cluster protocol, \
                     {major}.{minor}.{patch}"
                )
            } else {
                format!("; it runs {major}.{minor}.{patch} of the cluster protocol")
            }
        }
        _ => format!(
            "; its cluster.protocol_version is {value}, which this doctor does not read as \
             a version of the cluster protocol: run the doctor of the driver's own version"
        ),
    }
}

/// What `cluster.election_cause` says, as the end of "its last election began
/// because" (`spec/cluster.md`, "Counters"; ADR 0102).
fn election_cause_text(code: i64) -> String {
    match code {
        0 => "the member started".to_string(),
        1 => "its leader said nothing for the leader heartbeat timeout".to_string(),
        2 => "its image of the leader's log was no longer available".to_string(),
        3 => "it led and its active members fell below a quorum".to_string(),
        4 => "a message carried a term above its own".to_string(),
        5 => "its election before failed".to_string(),
        _ => format!(
            "of cause {code}, one this doctor does not know: run the doctor of the \
             driver's own version"
        ),
    }
}

/// What the members string doctor was given says of the cluster: its members' ids, so
/// that doctor knows whether the driver's member is in it and how many members a
/// quorum is; and each member's consensus, log and catchup endpoints, so that a check
/// of a path between two members names their ports.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Cluster {
    ids: [i32; MAX_MEMBERS],
    count: usize,
    /// Each member's consensus endpoint, `host:port`, in the order of `ids`.
    consensus: [String; MAX_MEMBERS],
    /// Each member's log endpoint, `host:port`, in the order of `ids`.
    log: [String; MAX_MEMBERS],
    /// Each member's catchup endpoint, `host:port`, in the order of `ids`: where a
    /// leader's replay reaches a member that replicates or catches up.
    catchup: [String; MAX_MEMBERS],
    /// Whether the string marks each member a standby, in the order of `ids`: a
    /// member that follows the log and has no vote (ADR 0134).
    standby: [bool; MAX_MEMBERS],
}

/// An endpoint of the members string as the string writes it, `host:port`, an IPv6
/// literal in its brackets.
fn endpoint_text(endpoint: &Endpoint<'_>) -> String {
    let host = String::from_utf8_lossy(endpoint.host);
    if host.contains(':') {
        format!("[{host}]:{}", endpoint.port)
    } else {
        format!("{host}:{}", endpoint.port)
    }
}

impl Cluster {
    /// The cluster of a members string, or none when there is no string or the cluster
    /// protocol refuses it, which `cluster-members` reports.
    fn of(members: Option<&str>) -> Option<Cluster> {
        let mut parsed = [EMPTY_MEMBER; MAX_MEMBERS];
        let count = parse_members(members?.as_bytes(), &mut parsed, None).ok()?;
        let mut cluster = Cluster {
            ids: [0; MAX_MEMBERS],
            count,
            consensus: Default::default(),
            log: Default::default(),
            catchup: Default::default(),
            standby: [false; MAX_MEMBERS],
        };
        for (index, member) in parsed.iter().take(count).enumerate() {
            if let (Some(id), Some(consensus), Some(log), Some(catchup), Some(standby)) = (
                cluster.ids.get_mut(index),
                cluster.consensus.get_mut(index),
                cluster.log.get_mut(index),
                cluster.catchup.get_mut(index),
                cluster.standby.get_mut(index),
            ) {
                *id = member.id;
                *consensus = endpoint_text(&member.consensus);
                *log = endpoint_text(&member.log);
                *catchup = endpoint_text(&member.catchup);
                *standby = member.standby;
            }
        }
        Some(cluster)
    }

    /// How many members the string gives a vote: what a quorum is counted over
    /// (`spec/cluster.md`, "Standbys").
    fn voters(&self) -> usize {
        self.standby
            .iter()
            .take(self.count)
            .filter(|standby| !**standby)
            .count()
    }

    /// The members' ids in rising order, with whether the string marks each a
    /// standby: the order of the bits of `cluster.voters`.
    fn rising(&self) -> Vec<(i32, bool)> {
        let mut members: Vec<(i32, bool)> = self
            .ids()
            .iter()
            .copied()
            .zip(self.standby.iter().copied())
            .collect();
        members.sort_by_key(|(id, _)| *id);
        members
    }

    /// The members the string gives a vote as `cluster.voters` holds them: one bit
    /// for each member in the rising order of the ids, set for a voter.
    fn voters_mask(&self) -> i64 {
        self.rising()
            .iter()
            .enumerate()
            .filter(|(_, (_, standby))| !standby)
            .fold(0i64, |mask, (place, _)| {
                mask | u32::try_from(place)
                    .ok()
                    .and_then(|place| 1i64.checked_shl(place))
                    .unwrap_or(0)
            })
    }

    /// Whether a `cluster.voters` of `mask` gives member `id` a vote, by the member's place
    /// in this string; `None` where it cannot be told: this string does not name the
    /// member, or the mask names a place this string has no member for.
    fn votes_in(&self, mask: i64, id: i32) -> Option<bool> {
        let rising = self.rising();
        let places = u32::try_from(rising.len()).ok()?;
        if mask <= 0 || mask.checked_shr(places).unwrap_or(0) != 0 {
            return None;
        }
        let place = rising.iter().position(|(member, _)| *member == id)?;
        Some(mask >> place & 1 == 1)
    }

    /// The one member whose mark this string changes against a `cluster.voters` of `runs`,
    /// with whether this string gives it a vote; `None` when the two differ by another
    /// number of marks, or are not of the same members.
    fn one_mark_changed(&self, runs: i64) -> Option<(i32, bool)> {
        let given = self.voters_mask();
        let mut changed = self
            .ids()
            .iter()
            .filter(|&&id| self.votes_in(runs, id) != self.votes_in(given, id));
        let (Some(&id), None) = (changed.next(), changed.next()) else {
            return None;
        };
        self.votes_in(runs, id)?;
        Some((id, self.votes_in(given, id)?))
    }

    /// The voters a `cluster.voters` of `mask` names, by their ids in this string:
    /// `member 0`, `members 0 and 1`, `members 0, 1 and 3`. A mask that names a
    /// place the string has no member for is of another string, and is said by its
    /// value.
    fn voters_text(&self, mask: i64) -> String {
        let rising = self.rising();
        let beyond = u32::try_from(rising.len())
            .ok()
            .and_then(|places| mask.checked_shr(places))
            .unwrap_or(0);
        if mask <= 0 || beyond != 0 {
            return format!("members this string does not name (cluster.voters is {mask})");
        }
        let ids: Vec<String> = rising
            .iter()
            .enumerate()
            .filter(|(place, _)| mask >> place & 1 == 1)
            .map(|(_, (id, _))| id.to_string())
            .collect();
        match ids.split_last() {
            Some((only, [])) => format!("member {only}"),
            Some((last, rest)) => format!("members {} and {last}", rest.join(", ")),
            None => "no member".to_string(),
        }
    }

    fn ids(&self) -> &[i32] {
        self.ids.get(..self.count).unwrap_or(&[])
    }

    /// Member `id`'s consensus and log endpoints, none for an id the string does not hold.
    fn endpoints(&self, id: i32) -> Option<(&str, &str)> {
        let index = self.ids().iter().position(|&member| member == id)?;
        Some((self.consensus.get(index)?, self.log.get(index)?))
    }

    /// Member `id`'s catchup endpoint, none for an id the string does not hold.
    fn catchup(&self, id: i32) -> Option<&str> {
        let index = self.ids().iter().position(|&member| member == id)?;
        self.catchup.get(index).map(String::as_str)
    }
}

/// The election states of `spec/cluster.md`, "Roles and the election", by their code:
/// every state of the table, in the table's order.
const ELECTION_STATES: [&str; 18] = [
    "init",
    "canvass",
    "nominate",
    "candidate ballot",
    "follower ballot",
    "leader log replication",
    "leader replay",
    "leader init",
    "leader ready",
    "follower log replication",
    "follower replay",
    "follower catch-up init",
    "follower catch-up await",
    "follower catch-up",
    "follower log init",
    "follower log await",
    "follower ready",
    "closed",
];

/// The state in which a leader asks its driver for the recording of its log, by its place
/// in [`ELECTION_STATES`].
const LEADER_LOG_REPLICATION: i64 = 5;

/// The name of an election state's code, as `spec/cluster.md` names it, or the code
/// itself for one the table does not hold.
fn election_state_name(code: i64) -> String {
    match usize::try_from(code)
        .ok()
        .and_then(|index| ELECTION_STATES.get(index))
    {
        Some(name) => (*name).to_string(),
        None => format!("state {code}, one this doctor does not know"),
    }
}

/// The cluster member this driver is, when it is one, from the counters its consensus
/// module added (`spec/cluster.md`, "Counters"; ADR 0062): who it is and what it knows,
/// with who it follows and why its last election began, from its two gauges (ADR
/// 0102), the members its own string gives a vote (ADR 0134) and the version of the
/// cluster protocol it runs (ADR 0137), a note (`cluster-member`); a member that
/// follows no leader, with where its election stands and what elects a leader
/// (`cluster-no-leader`); a member that has
/// taken its leader and joins its log, with what its election's state waits for and
/// the path that needs, a note (`cluster-joining`); a leader that lost its quorum
/// (`cluster-quorum-lost`); a commit position behind the leader's own append position
/// (`cluster-commit-waits`); a leader whose recording of its log has ended
/// (`cluster-leader-not-recorded`; ADR 0231); a member elected to lead that waits for its
/// driver to remove the log publications of earlier runs of it
/// (`cluster-earlier-publications`; ADR 0231); a member that runs with other voters than
/// the members string doctor was given names (`cluster-voters`; ADR 0134); a voter that
/// lost its log and follows a leader that its own string marks a standby
/// (`cluster-leader-standby`; ADR 0229); a voter that holds a vote
/// floor, which withholds its vote until it has joined a leader's live log at or past
/// the floor and, from version 3, past its leader's answer, with where
/// its log is (`cluster.vote_floor`; ADR 0145, ADR 0161), or, for a member of a build
/// before ADR 0161, one below its floor, and no standby, which has no vote to withhold; a
/// member that owes a truncation whose command or write faulted, with the position it
/// owes and the end it reports (`cluster.truncation_owed`; ADR 0148); a leader beside
/// which no service runs, a warning when it holds timers that a service told it of
/// and a note when it holds none (`cluster-no-service`; ADR 0167);
/// and each of [`MEMBER_COUNTS`] above 0, by its counter's name with its doctor
/// sentence, consensus messages rejected among them, but for
/// `cluster.leaders_withheld`, which is reported only while the member's log is empty
/// and it has no leader. A stopped
/// driver's member is gone with its client, so the checks run while the driver runs,
/// and only where a member is. With `cluster`, from the members string doctor was
/// given, a quorum is named by its size and a check of a path between two members
/// names their endpoints. A record whose type id `counters.toml` does not hold is not
/// read: 113, the id of a counter that was retired, is one (ADR 0107).
///
/// A client's session with a cluster has counters of its own, [`SESSION_COUNTS`],
/// keyed by the session's id on the client's driver. They are no member's: each above
/// 0 is a finding by its counter's name that names the session, after the members'
/// findings, and a driver that holds a session and no member gets no finding of a
/// member.
fn cluster_checks(
    reader: &CountersReader,
    running: bool,
    cluster: Option<&Cluster>,
    findings: &mut Vec<Finding>,
) -> usize {
    if !running {
        return 0;
    }
    // The cluster's counters, by their names in `counters.toml`: their ids are not one
    // range, and each feature of the cluster adds its own after whatever came before.
    let cluster_ids: Vec<i32> = COUNTERS
        .iter()
        .filter(|entry| entry.name.starts_with("cluster."))
        .map(|entry| entry.id.0)
        .collect();
    let mut members: Vec<MemberCounters> = Vec::new();
    let recordings = live_recordings(reader);
    // The control toggles that ask for a snapshot, each with the member it asks: a
    // command's counters, and no member's, so one beside no member is no member.
    let mut toggles: Vec<(i32, i64)> = Vec::new();
    // The sessions' counts above 0, each with its session's id, and whether the file
    // holds a session's record at all.
    let mut stale: Vec<(i64, CounterId, i64)> = Vec::new();
    let mut sessions = false;
    for id in 0..reader.capacity() {
        let Some(fields) = reader.record(id).ok().flatten() else {
            continue;
        };
        let type_id = fields.type_id();
        if !cluster_ids.contains(&type_id) {
            continue;
        }
        let Ok(value) = reader.read_acquire(id) else {
            continue;
        };
        if let Some(counter) = SESSION_COUNTS.iter().find(|counter| counter.0 == type_id) {
            // Keyed by a session id, eight bytes, and no member's record.
            sessions = true;
            let mut key = [0u8; 8];
            if let Some(head) = fields.key().get(..8) {
                key.copy_from_slice(head);
            }
            if value > 0 {
                stale.push((i64::from_le_bytes(key), *counter, value));
            }
            continue;
        }
        let mut key = [0u8; 4];
        if let Some(head) = fields.key().get(..4) {
            key.copy_from_slice(head);
        }
        let member_id = i32::from_le_bytes(key);
        if type_id == CLUSTER_CONTROL_TOGGLE.0 {
            // A command's, keyed by the member's id and then its own: kept apart, and
            // given to its member once every record is read.
            if value == CONTROL_TOGGLE_SNAPSHOT
                && let Some(toggle) = control_toggle_id(fields.key(), member_id)
            {
                toggles.push((member_id, toggle));
            }
            continue;
        }
        let index = match members.iter().position(|member| member.id == member_id) {
            Some(index) => index,
            None => {
                members.push(MemberCounters {
                    id: member_id,
                    ..MemberCounters::default()
                });
                members.len() - 1
            }
        };
        let Some(member) = members.get_mut(index) else {
            continue;
        };
        if SERVICE_COUNTERS.iter().any(|counter| counter.0 == type_id) {
            member.serves = true;
        }
        if type_id == CLUSTER_ROLE.0 {
            member.role = Some(value);
        } else if type_id == CLUSTER_ELECTION_STATE.0 {
            member.election_state = Some(value);
            member.begins_to_lead |= value == LEADER_LOG_REPLICATION;
        } else if type_id == CLUSTER_LEADERSHIP_TERM_ID.0 {
            member.term = Some(value);
        } else if type_id == CLUSTER_APPEND_POSITION.0 {
            member.append_position = Some(value);
        } else if type_id == CLUSTER_COMMIT_POSITION.0 {
            member.commit_position = Some(value);
        } else if type_id == CLUSTER_ELECTIONS_FAILED.0 {
            member.elections_failed = value;
        } else if type_id == CLUSTER_JOIN_POSITION_MISMATCHES.0 {
            member.join_position_mismatches = value;
        } else if type_id == CLUSTER_LEADER_QUORUM_LOSSES.0 {
            member.leader_quorum_losses = value;
        } else if type_id == CLUSTER_LEADER_MEMBER_ID.0 {
            member.leader = Some(value);
        } else if type_id == CLUSTER_ELECTION_CAUSE.0 {
            member.cause = Some(value);
        } else if type_id == CLUSTER_TRUNCATIONS_REFUSED.0 {
            member.truncations_refused = value;
        } else if type_id == CLUSTER_LOG_REPLICATIONS_UNAVAILABLE.0 {
            member.replications_unavailable = value;
        } else if type_id == CLUSTER_VOTERS.0 {
            member.voters = Some(value);
        } else if type_id == CLUSTER_STANDBY.0 {
            member.standby = Some(value);
        } else if type_id == CLUSTER_PROTOCOL_VERSION.0 {
            member.protocol_version = Some(value);
        } else if type_id == CLUSTER_VOTE_FLOOR.0 {
            member.vote_floor = Some(value);
        } else if type_id == CLUSTER_LOG_RECORDING_ID.0 {
            member.log_recording = Some(value);
            member.names_no_recording |= value < 0;
            member.names_live_recording |= recordings.contains(&value);
        } else if type_id == CLUSTER_LOG_RECORDINGS_TURNED_AWAY.0 {
            member.turned_away = member.turned_away.max(value);
        } else if type_id == CLUSTER_VOTERS_UNHEARD.0 {
            member.voters_unheard = Some(value);
        } else if type_id == CLUSTER_TRUNCATION_OWED.0 {
            member.truncation_owed = Some(value);
        } else if type_id == CLUSTER_VOTE_FLOORS_CLEARED.0 {
            member.vote_floors_cleared = Some(value);
        } else if type_id == CLUSTER_FLOOR_ANSWER.0 {
            member.floor_answer = Some(value);
        } else if type_id == CLUSTER_TIMERS.0 {
            member.timers = Some(value);
        } else if type_id == CLUSTER_SERVICE_TIMERS.0 {
            member.service_timers = Some(value);
        } else if type_id == CLUSTER_CONTROL_TOGGLE_TAKEN.0 {
            member.toggle_taken = Some(value);
        } else if let Some(count) = MEMBER_COUNTS
            .iter()
            .position(|counter| counter.0 == type_id)
            .and_then(|index| member.counts.get_mut(index))
        {
            *count = value;
        }
    }
    // Each member's toggle: the highest id when two commands ask one member at once.
    // A toggle that names a member this driver does not host is told by no finding:
    // its command says so itself, and ends.
    for (member_id, toggle) in toggles {
        if let Some(member) = members.iter_mut().find(|member| member.id == member_id) {
            member.toggle = member.toggle.max(Some(toggle));
        }
    }
    let mut checks = 0;
    if !members.is_empty() {
        members.sort_by_key(|member| member.id);
        for member in &members {
            member_findings(member, cluster, &recordings, findings);
        }
        // The fourteen of `member_findings`, the vote floor's (ADR 0145), the control
        // toggle's (ADR 0147), the owed truncation's (ADR 0148), the leader's
        // timers' (ADR 0151) and the leader's service's (ADR 0167) among them, and
        // one for each of the member's counts.
        checks += 14 + MEMBER_COUNTS.len();
    }
    if sessions {
        stale.sort_by_key(|(session, counter, _)| (*session, counter.0));
        for (session, counter, value) in stale {
            let Some(def) = COUNTERS.iter().find(|def| def.id == counter) else {
                continue;
            };
            findings.push(Finding {
                check: def.name,
                level: Level::Warn,
                message: format!(
                    "session {session}'s {} is {value}: {}",
                    def.name, def.doctor
                ),
                doc: DOC_SESSIONS,
            });
        }
        // One for each of a session's counts.
        checks += SESSION_COUNTS.len();
    }
    checks
}

/// The path between a member and its leader that the member's election needs, as the
/// members string names it: the leader's log to this member's log endpoint, the
/// leader's replay to this member's catchup endpoint, and this member's consensus
/// messages to the leader's consensus endpoint. The leader is the member its gauge
/// `cluster.leader_member_id` names (ADR 0102).
struct LogPath {
    /// This member's log endpoint, followed by a comma.
    own_log: String,
    /// This member's catchup endpoint, with no comma after it.
    own_catchup: String,
    /// The leader the member has taken, as the words after "has taken": `its leader,
    /// member N,` when the member's gauge names it, and `its leader` when the gauge
    /// names none, so that the sentence names no leader twice.
    taken: String,
    /// The leader's host, as a phrase.
    leader_host: String,
    /// The leader's consensus endpoint, as a phrase.
    leader_consensus: String,
}

impl LogPath {
    /// The path of `member`, its endpoints named from `cluster` when it holds the
    /// member, and by their field in the member's entry when it does not.
    fn of(member: &MemberCounters, cluster: Option<&Cluster>) -> LogPath {
        let id = member.id;
        let members = MEMBERS_KEY.env;
        let known = cluster.filter(|cluster| cluster.ids().contains(&id));
        let own_log = match known.and_then(|cluster| cluster.endpoints(id)) {
            Some((_, log)) => format!("this member's log endpoint in {members}, {log},"),
            None => {
                format!("this member's log endpoint, the fourth field of its entry in {members},")
            }
        };
        let own_catchup = match known.and_then(|cluster| cluster.catchup(id)) {
            Some(catchup) => format!("this member's catchup endpoint in {members}, {catchup}"),
            None => {
                format!("this member's catchup endpoint, the fifth field of its entry in {members}")
            }
        };
        // The leader this member has taken, by its own gauge (ADR 0102).
        if let Some(leader) = member.followed() {
            let consensus = known.and_then(|cluster| cluster.endpoints(leader));
            return LogPath {
                own_log,
                own_catchup,
                taken: format!("its leader, member {leader},"),
                leader_host: format!("member {leader}'s host"),
                leader_consensus: match consensus {
                    Some((consensus, _)) => {
                        format!("member {leader}'s consensus endpoint, {consensus}")
                    }
                    None => format!(
                        "member {leader}'s consensus endpoint, the third field of its entry \
                         in {members}"
                    ),
                },
            };
        }
        // A gauge that names no leader, or no gauge: the leader by its place, and its
        // endpoint by its field.
        LogPath {
            own_log,
            own_catchup,
            taken: "its leader".to_string(),
            leader_host: "its leader's host".to_string(),
            leader_consensus: format!(
                "its leader's consensus endpoint, the third field of that member's entry in \
                 {members}"
            ),
        }
    }

    /// What to check of the path: both of its directions.
    fn check(&self) -> String {
        self.check_toward("this member's log endpoint")
    }

    /// What to check of the path, the leader's direction toward `endpoints`, a phrase
    /// for the endpoints of this member that its state receives on: the log endpoint
    /// for the live log's image, the catchup endpoint for a replay.
    fn check_toward(&self, endpoints: &str) -> String {
        format!(
            "that {} reaches {endpoints} over UDP, and that this host reaches {}",
            self.leader_host, self.leader_consensus
        )
    }
}

/// The election states in which a member has taken a leader and joins its log before
/// its election closes (`spec/cluster.md`, "Roles and the election"): follower log
/// replication, follower replay, the three states of a catch-up, follower log init,
/// follower log await and follower ready.
const JOINING_STATES: [i64; 8] = [9, 10, 11, 12, 13, 14, 15, 16];

/// What a member is told of the elections it has failed, as a sentence to end a
/// finding with, empty when it has failed none. A member begins again after each
/// (`spec/cluster.md`, "Roles and the election"), so the count is history unless it
/// keeps rising. Three counters beside it each count one rule that fails an election,
/// and they do not hold every failure: an election also fails on a step that made no
/// progress for the leader heartbeat timeout, on a log the member cannot join its
/// leader with, and, for a member that leads before its election has closed, on a
/// term above its own or on the loss of its quorum, the last counted in
/// `cluster.leader_quorum_losses` (`counters.toml`, `cluster.elections_failed`). So
/// the failures the three do not hold are counted out and said too.
fn failed_elections_text(member: &MemberCounters) -> String {
    if member.elections_failed == 0 {
        return String::new();
    }
    let timeout = LEADER_HEARTBEAT_TIMEOUT_NS / 1_000_000_000;
    let named = member
        .join_position_mismatches
        .saturating_add(member.truncations_refused)
        .saturating_add(member.replications_unavailable);
    let others = member.elections_failed.saturating_sub(named);
    let rest = if others > 0 {
        format!(
            " The other {others} failed on none of these three: a step that made no \
             progress for the leader heartbeat timeout, {timeout} s, a log this member \
             cannot join its leader with, or, while this member led and before its \
             election closed, a term above its own or active members that fell below a \
             quorum. cluster.leader_quorum_losses counts each time this member lost its \
             quorum as a leader, before its election closed or after: {} on this member.",
            member.leader_quorum_losses
        )
    } else {
        String::new()
    };
    format!(
        " {} of its elections have failed, and it began again after each: {} on an image \
         that joined somewhere other than where its log ends \
         (cluster.join_position_mismatches), {} on a truncation below a commit position it \
         knows (cluster.truncations_refused), and {} on a replication that did not move for \
         the leader heartbeat timeout (cluster.log_replications_unavailable).{rest} If the \
         count keeps rising, run doctor again and read which of these counters rises with \
         it.",
        member.elections_failed,
        member.join_position_mismatches,
        member.truncations_refused,
        member.replications_unavailable
    )
}

/// What `cluster-no-leader` says of a member that has no leader: where its election
/// stands, why it began, what elects a leader, and where to look when it stays so
/// (`spec/cluster.md`, "Roles and the election", states 1 to 4; ADR 0077). With
/// `cluster`, when it holds the member, the quorum is named by its size. In canvass
/// it also says what a canvass after a replication is: a member that has replicated
/// a term it missed goes back to canvass with no leader, in the election it was in,
/// its cause as it was (follower log replication; ADR 0086), and what it waits for
/// there is one member's answer and not a quorum's votes.
fn no_leader_message(member: &MemberCounters, state: i64, cluster: Option<&Cluster>) -> String {
    let id = member.id;
    let startup = STARTUP_CANVASS_TIMEOUT_NS / 1_000_000_000;
    let members = MEMBERS_KEY.env;
    let began = member.cause.map_or(String::new(), |cause| {
        format!(", and began because {}", election_cause_text(cause))
    });
    let of = match cluster.filter(|cluster| cluster.ids().contains(&id)) {
        // A string with a standby: the quorum is of its voters (ADR 0134).
        Some(cluster) if cluster.voters() < cluster.count => format!(
            "a quorum of the voters in {members}, {} of {}, the members it does not mark \
             `standby`,",
            quorum(cluster.voters()),
            cluster.voters()
        ),
        Some(cluster) => format!(
            "a quorum of the members in {members}, {} of {},",
            quorum(cluster.count),
            cluster.count
        ),
        None => format!("a quorum of the members in {members}"),
    };
    // Who must report and who must run: the voters, where the string marks a standby.
    let who = match cluster.filter(|cluster| cluster.ids().contains(&id)) {
        Some(cluster) if cluster.voters() < cluster.count => "voter",
        _ => "member",
    };
    let standby = if member.standby == Some(1) {
        " This member is a standby: it casts no vote and nominates nothing, and it \
         follows the leader the voters elect."
    } else {
        ""
    };
    // A member whose log is empty, as a new cluster's members' are before their first
    // entry, neither stands nor votes until it has heard every voter, whatever candidate
    // term it stores (work items 476 and 908), and the gauge counts the voters it waits
    // for: 0 for a member whose log holds anything. A standby casts no vote and stands for nothing anyway.
    let unheard = match member.voters_unheard {
        Some(unheard) if unheard > 0 && member.standby != Some(1) => format!(
            " Its log is empty, as a new cluster's members' are before their first entry \
             and as a lost log directory leaves one, and it has not heard {unheard} of \
             the other {who}s in this election: such a member neither stands nor votes \
             until it has heard every {who}. So a new cluster elects no leader until each \
             {who} has started, and one whose first leader stopped before the others held \
             any of its log waits for that one. Start each {who} that does not run, on the log \
             directory it has, but none whose log was cut at its end, or may have been: read \
             {DOC_MEMBERS_RECORDING_GONE} first. Restart none that runs: a {who} that runs and \
             is not heard does not reach this member."
        ),
        _ => String::new(),
    };
    let replicated = if state == 1 {
        " A member that has replicated a term it missed from a leader's recordings also \
         canvasses again, with no leader, in the same election: it waits there for that \
         leader to answer its canvass position with the next new leadership term, and if \
         it stays, this host and that leader's host do not reach each other's consensus \
         endpoints."
    } else {
        ""
    };
    format!(
        "member {id} follows no leader: its election is in {}{began}. The members elect \
         their leader: each canvasses, one that no member which reported is ahead of \
         nominates itself after a delay of up to half a second, and it leads once {of} has \
         voted for it. At its start a member that holds a log waits in canvass up to \
         {startup} s for every {who} to report, and moves to nominate at once when all \
         have; one whose log is empty waits for every {who}, with no bound. If this member stays without a \
         leader, fewer than a quorum of the {who}s run or reach each other: run \
         doctor on each member's host, and check that each reaches the consensus endpoint \
         of every other, the third field of its entry in {members}.{unheard}{standby}{replicated}{}",
        election_state_name(state),
        failed_elections_text(member)
    )
}

/// The leader that `member` follows and that the member's own members string marks a
/// standby, while the member is a voter that holds a vote floor; `None` otherwise, and
/// where the string doctor was given does not say which place is the leader's. Such a
/// member lost its log and was started with the wrong one of the two strings of a change
/// (`spec/cluster.md`, "Changing a standby's mark", rule 3; ADR 0229): with its string it
/// helps to elect a leader and never asks the one it follows, whose log can be the only
/// one left with a committed entry.
fn leader_marked_standby(member: &MemberCounters, cluster: &Cluster) -> Option<i32> {
    let leader = member
        .leader
        .and_then(|leader| i32::try_from(leader).ok())
        .filter(|&leader| leader >= 0 && leader != member.id)?;
    (holds_vote_floor(member) && cluster.votes_in(member.voters?, leader) == Some(false))
        .then_some(leader)
}

/// Whether `member` is a voter that holds a vote floor, and so withholds its vote. A
/// standby can hold one too, and has no vote to withhold.
fn holds_vote_floor(member: &MemberCounters) -> bool {
    member.standby != Some(1) && member.vote_floor.is_some_and(|floor| floor >= 0)
}

/// Whether `member` is a voter whose log is empty, or that holds a vote floor: it lost its
/// log and has not got it back.
fn lost_its_log(member: &MemberCounters) -> bool {
    holds_vote_floor(member) || (member.standby != Some(1) && member.append_position == Some(0))
}

/// Whether `member` has no leader, by its own gauge.
fn follows_none(member: &MemberCounters) -> bool {
    member.leader.is_some_and(|leader| leader < 0)
}

/// What `cluster-leader-standby` says: which string the member needs, and whether the one
/// on this host is that one. It names neither string as the newer: the member's own is the
/// newer one where a voter was made a standby, and the older one where a standby was
/// promoted.
fn leader_standby_message(id: i32, leader: i32, cluster: &Cluster) -> String {
    let members = MEMBERS_KEY.env;
    let which = if cluster.votes_in(cluster.voters_mask(), leader) == Some(true) {
        format!("{members} on this host is that string")
    } else {
        format!(
            "{members} on this host gives member {leader} no vote either: set it to that \
             string first, on this host alone"
        )
    };
    format!(
        "member {id} lost its log, holds a vote floor, and follows member {leader}, which the \
         members string that member {id} runs with marks a standby. While it runs with that \
         string it can help to elect a leader that lacks an entry the cluster committed, and \
         member {leader} can be the only member that still holds it. Do not stop member \
         {leader}. Start member {id} again, on the log directory it has now, with the members \
         string that gives member {leader} a vote. {which}. Do this before any other step of a \
         change of a standby's mark: read {LOST_IN_A_CHANGE} in {DOC_STANDBY}"
    )
}

/// What `cluster-voters` says: the member runs with a members string that gives a
/// vote to other members than the string doctor was given, the one this host is
/// configured with (`spec/cluster.md`, "Changing a standby's mark"; ADR 0134). A
/// member takes its string when it starts, so the finding is a member not yet
/// started with a new string, or a host whose configuration is not the cluster's.
/// A member that was started with an older string on a host that still holds it has
/// no such finding: its `cluster-member` note names the voters it runs with.
///
/// A voter that lost its log is not always to start with the newest string at once (rule 3;
/// ADR 0229), so what it is told follows what its counters say ([`newest_string_step`]).
fn voters_message(member: &MemberCounters, runs: i64, cluster: &Cluster) -> String {
    let members = MEMBERS_KEY.env;
    let id = member.id;
    let differ = format!(
        "member {id} runs with a members string that gives a vote to {}, and {members} \
         on this host gives one to {}.",
        cluster.voters_text(runs),
        cluster.voters_text(cluster.voters_mask())
    );
    if leader_marked_standby(member, cluster).is_some() {
        return format!(
            "{differ} This member lost its log during the change, and which string it needs is \
             not always the newest: do what its cluster-leader-standby finding says, before \
             any other step: read {LOST_IN_A_CHANGE} in {DOC_STANDBY}"
        );
    }
    // The host's string gives one more voter a vote, and this member has neither its log nor
    // a leader. Where that voter is being made a standby the host's string is the older one,
    // and where it is promoted the newer one: in both it is the one that asks that voter.
    if let Some((voter, true)) = cluster.one_mark_changed(runs)
        && lost_its_log(member)
        && follows_none(member)
    {
        return format!(
            "{differ} This member lost its log. If member {voter} runs or can run again, start \
             this member again with the string on this host, on the log directory it has now, \
             whichever of the two is the newer: member {voter} can be the only one that holds \
             what this member has lost. If member {voter} is gone for good, leave this member \
             as it is. Read {LOST_IN_A_CHANGE} in {DOC_STANDBY}"
        );
    }
    format!(
        "{differ} A member takes its members string when it \
         starts, and no member may be started with an older string than the \
         cluster's newest, but for a voter that loses its log directory during a change, \
         which {LOST_IN_A_CHANGE} in {DOC_STANDBY} is about: if {members} here is the \
         newest, {}; if this member runs the \
         newest, set {members} here to it and start \
         nothing. While a standby's mark is changed, start each \
         member again with the new string, one at a time and the leader last; the \
         change is complete when no member has this finding, every member's \
         cluster-member note names the same voters, every member that runs follows \
         one leader, and the voters among them are a quorum of the new string's \
         voters; a standby that runs is not one of them. Make no second change before \
         that: {DOC_STANDBY}",
        newest_string_step(member, runs, cluster)
    )
}

/// What the member is to do where the string on its host is the cluster's newest. It is to
/// start again with it, but for a voter that lost its log while the newest string makes
/// another voter a standby: that one waits for the other voter, or for its own vote floor
/// to clear, since with the newest string it no longer asks the voter that can be the only
/// one left with a committed entry (`spec/cluster.md`, "Changing a standby's mark", rule 3;
/// ADR 0229). Whether that other voter still runs is on no counter of this host, so the
/// operator is asked.
fn newest_string_step(member: &MemberCounters, runs: i64, cluster: &Cluster) -> String {
    let start = format!("read {DOC_BEFORE_A_STOP}, then start this member again with it");
    let floor = holds_vote_floor(member);
    match cluster.one_mark_changed(runs) {
        // A promotion: the newest string names every voter of the older one.
        Some((_, true)) if floor => format!(
            "start this member again with it now, and do not wait for its cluster.vote_floor \
             finding to end: read {LOST_IN_A_CHANGE} in {DOC_STANDBY}"
        ),
        Some((standby, false))
            if standby != member.id && follows_none(member) && lost_its_log(member) =>
        {
            let then = if floor {
                " If no leader is elected then, do what its cluster.vote_floor finding says."
            } else {
                ""
            };
            format!(
                "ask first whether member {standby}, which it makes a standby, runs or can run \
                 again. If it does, leave this member as it is, since member {standby} can be \
                 the only one that holds what this member has lost. If member {standby} is gone \
                 for good, start this member with the newest string now, since it waits for \
                 member {standby} without end.{then} Read {LOST_IN_A_CHANGE} in {DOC_STANDBY}"
            )
        }
        Some((standby, false)) if standby != member.id && floor => format!(
            "do not start this member with it yet, and do not stop the leader: this member lost \
             its log and has not got it back. Once it has no cluster.vote_floor finding, start \
             it again with the newest string: read {LOST_IN_A_CHANGE} in {DOC_STANDBY}"
        ),
        // A member that did not lose its log, and one that did and is itself the voter
        // that becomes a standby: it has no vote to give with the newest string.
        _ => start,
    }
}

/// What `cluster-joining` says of a member that has taken its leader, its election in
/// `state`: the leader, what the state does, what bounds it, and the path it needs
/// (`spec/cluster.md`, "Roles and the election", states 9 to 16; ADR 0085, ADR 0088).
/// States 9 to 15 wait on endpoints of this member that the leader's host sends to.
/// In follower ready the image has arrived, and what is left is this member's append
/// position: the one direction to check is this host's toward the leader's consensus
/// endpoint.
fn joining_message(member: &MemberCounters, state: i64, cluster: Option<&Cluster>) -> String {
    let id = member.id;
    let timeout = LEADER_HEARTBEAT_TIMEOUT_NS / 1_000_000_000;
    let path = LogPath::of(member, cluster);
    let replays = format!(
        "The leader's replay must arrive, over UDP, on {}",
        path.own_catchup
    );
    // What the state does; which waits the leader heartbeat timeout bounds; and the
    // endpoints of this member that the leader's host must reach for it.
    let (step, waits, check) = match state {
        9 => (
            format!(
                "It replicates a term it missed from its leader's recordings, one replay \
                 for each request. {replays}"
            ),
            "Each wait",
            path.check_toward("this member's catchup endpoint"),
        ),
        // Its own replay needs no other member and has no timeout (`spec/cluster.md`,
        // follower replay); what follows it is a catch-up or the live log's image.
        10 => (
            "It replays its own log first, for as long as that takes: no timeout bounds \
             the replay, and it needs no other member. Then it joins its leader's log, \
             through a catch-up when its append position is behind the leader's log \
             position"
                .to_string(),
            "Each wait after the replay",
            path.check_toward("this member's log endpoint and its catchup endpoint"),
        ),
        // In follower catch-up init and follower catch-up await the member has
        // subscribed on its catchup endpoint alone: it sends catch-up position and
        // waits for the replay's image there. Its log endpoint's subscription comes in
        // follower catch-up (`spec/cluster.md`, states 11 to 13; ADR 0088).
        11 | 12 => (
            format!(
                "It catches up within its leader's term: it asks the leader to replay \
                 what it lacks, and it does not subscribe to the live log until the \
                 replay has brought its log near the leader's position. {replays}"
            ),
            "Each wait",
            path.check_toward("this member's catchup endpoint"),
        ),
        13 => (
            format!(
                "It catches up within its leader's term: the leader replays what this \
                 member lacks, this member also records the live log once the replay has \
                 brought its log near the leader's position, and the catch-up ends when \
                 its log reaches where that recording begins. {replays}, and an image of \
                 the leader's log on {}",
                path.own_log.trim_end_matches(',')
            ),
            "Each wait",
            path.check_toward("this member's catchup endpoint and its log endpoint"),
        ),
        // The image arrived in follower log await; what is left is the append
        // position, sent to the leader (`spec/cluster.md`, follower ready), so the one
        // direction to check is this host's toward the leader's consensus endpoint.
        16 => (
            format!(
                "The image of the leader's log has arrived on {} and what is left is this \
                 member's append position, which must reach the leader",
                path.own_log
            ),
            "Sending it",
            format!("that this host reaches {}", path.leader_consensus),
        ),
        _ => (
            format!(
                "An image of the leader's log must arrive, over UDP, on {} and this \
                 member's append position must reach the leader",
                path.own_log
            ),
            "Each wait",
            path.check(),
        ),
    };
    format!(
        "member {id} has taken {} and joins its log: its election is in {}. \
         {step}. {waits} is bounded by the leader heartbeat timeout, {timeout} s; when \
         it runs out, the election fails, counted in cluster.elections_failed, and the \
         member begins again. If it does not close, check {check}.{}",
        path.taken,
        election_state_name(state),
        failed_elections_text(member)
    )
}

/// The ids of the recordings that the driver is making: each has its `recording.position`,
/// which the driver frees when the recording stops.
fn live_recordings(reader: &CountersReader) -> Vec<i64> {
    (0..reader.capacity())
        .filter_map(|id| reader.record(id).ok().flatten())
        .filter(|fields| fields.type_id() == RECORDING_POSITION.0)
        .filter_map(|fields| Some(i64::from_le_bytes(fields.key().get(..8)?.try_into().ok()?)))
        .collect()
}

/// The findings of one cluster member's counters, `live_recordings` beside them.
fn member_findings(
    member: &MemberCounters,
    cluster: Option<&Cluster>,
    live_recordings: &[i64],
    findings: &mut Vec<Finding>,
) {
    let id = member.id;
    let leads = member.role == Some(2);
    let state = member.election_state.unwrap_or(0);
    let closed = state == 17;
    let term = member.term.unwrap_or(-1);
    let append = member.append_position.unwrap_or(0);
    let commit = member.commit_position.unwrap_or(0);
    // Who it follows and why its last election began, from its two gauges (ADR
    // 0102); a member whose counters do not hold them yet says neither.
    let follows = match member.leader {
        Some(leader) if leader == i64::from(id) => String::new(),
        Some(leader) if leader >= 0 => format!("; it follows member {leader}"),
        Some(_) => "; it has no leader".to_string(),
        None => String::new(),
    };
    let began = member.cause.map_or(String::new(), |cause| {
        format!(
            "; its last election began because {}",
            election_cause_text(cause)
        )
    });
    // The members its own string gives a vote to, in every member's note: a member
    // whose host holds an older string agrees with its host and has no
    // `cluster-voters`, so it is seen only where the notes of all members are read
    // together (ADR 0134). By their ids when the string doctor was given names the
    // member, and by the gauge's value when it does not.
    let voters = match (
        member.voters,
        cluster.filter(|cluster| cluster.ids().contains(&id)),
    ) {
        (Some(runs), Some(cluster)) => format!(
            "; its members string gives a vote to {}",
            cluster.voters_text(runs)
        ),
        (Some(runs), None) => format!(
            "; cluster.voters is {runs}, a bit for each member its members string gives \
             a vote to, in the rising order of the ids"
        ),
        (None, _) => String::new(),
    };
    // The version of the cluster protocol it runs, last: the versions of a cluster
    // are read from the notes of all its members, as its voters are (ADR 0137).
    let version = protocol_version_text(member.protocol_version);
    findings.push(Finding {
        check: "cluster-member",
        level: Level::Note,
        message: format!(
            "this driver is cluster member {id}, {} in term {term}, election {}: append \
             position {append}, commit position {commit}{follows}{began}{voters}{version}",
            if leads {
                "the leader"
            } else if member.standby == Some(1) {
                "a standby, which follows the log and has no vote,"
            } else {
                "a follower"
            },
            election_state_name(state)
        ),
        doc: DOC_CLUSTER,
    });
    // The voters the member runs with against the voters of the string doctor was
    // given, when that string names the member (ADR 0134).
    if let (Some(runs), Some(cluster)) = (
        member.voters,
        cluster.filter(|cluster| cluster.ids().contains(&id)),
    ) && runs != cluster.voters_mask()
    {
        findings.push(Finding {
            check: "cluster-voters",
            level: Level::Warn,
            message: voters_message(member, runs, cluster),
            doc: DOC_CLUSTER,
        });
    }
    // A voter that lost its log during a change of a standby's mark and runs with the
    // string that does not ask the leader it follows (ADR 0229). Where both strings agree
    // it is the only finding that says so.
    if let Some(cluster) = cluster.filter(|cluster| cluster.ids().contains(&id))
        && let Some(leader) = leader_marked_standby(member, cluster)
    {
        findings.push(Finding {
            check: "cluster-leader-standby",
            level: Level::Warn,
            message: leader_standby_message(id, leader, cluster),
            doc: DOC_CLUSTER,
        });
    }
    // A member begins again after an election that fails, and joins by replication and
    // catch-up: it is told where its election stands, why it began and what has failed,
    // and never to start the cluster again.
    if !leads && JOINING_STATES.contains(&state) {
        findings.push(Finding {
            check: "cluster-joining",
            level: Level::Note,
            message: joining_message(member, state, cluster),
            doc: DOC_CLUSTER,
        });
    } else if !leads && !closed {
        findings.push(Finding {
            check: "cluster-no-leader",
            level: Level::Warn,
            message: no_leader_message(member, state, cluster),
            doc: DOC_CLUSTER,
        });
    }
    if leads && member.leader_quorum_losses > 0 {
        // A leader that loses its quorum stops leading and holds an election
        // (`spec/cluster.md`, "The commit position"), so this one leads again.
        let then = "each time it stopped leading and held an election, and it leads again now";
        findings.push(Finding {
            check: "cluster-quorum-lost",
            level: Level::Warn,
            message: format!(
                "the leader, member {id}, has lost its quorum {} time(s): fewer than a \
                 majority of the members reported within 10 s, and {then}. Check that a \
                 majority of the members in {} run and reach this member's consensus \
                 endpoint; a member the string marks `standby` has no vote and is none \
                 of them",
                member.leader_quorum_losses, MEMBERS_KEY.env
            ),
            doc: DOC_CLUSTER,
        });
    }
    // A leader whose recording has ended records nothing of what it appends: its append
    // position stands still and equals its commit position, as an idle leader's do, so
    // nothing above tells it (ADR 0231).
    if leads
        && closed
        && let Some(recording) = member.log_recording
        && recording >= 0
        && !live_recordings.contains(&recording)
    {
        findings.push(Finding {
            check: "cluster-leader-not-recorded",
            level: Level::Warn,
            message: format!(
                "the leader, member {id}, holds recording {recording} as that of its log, and its \
                 driver is not making that recording: nothing that this leader appends is \
                 recorded on this host, and its append position {append} stands still. Run \
                 doctor once more, since a leader that is just leaving can show this for a \
                 moment. If it stays, look at recording.write_failed and at the disk of the log \
                 directory first, then read {DOC_BEFORE_A_STOP}, and start this member again on \
                 its log directory"
            ),
            doc: DOC_CLUSTER,
        });
    }
    // A member elected to lead that holds as many recordings of earlier runs as it may asks
    // for no other, and its step fails until one has ended (ADR 0231). The count alone does
    // not tell it: it only rises, so it is as high in a member that turned them away in
    // several elections and leads. Nor do a waiting run's counters and recordings: where that
    // run was killed too, the driver keeps both for up to 10 s, beside the next run, which
    // can lead by then. A run that leads or follows names a recording that the driver is
    // making. A killed run's is stopped as the next run starts, so it does not count.
    if member.begins_to_lead
        && member.names_no_recording
        && !member.names_live_recording
        && usize::try_from(member.turned_away).is_ok_and(|held| held >= TURNED_AWAY_RECORDINGS)
        && live_recordings.len() >= TURNED_AWAY_RECORDINGS
    {
        findings.push(Finding {
            check: "cluster-earlier-publications",
            level: Level::Warn,
            message: format!(
                "member {id} was elected to lead and appends nothing yet: its process was killed \
                 {TURNED_AWAY_RECORDINGS} times or more within 10 s while it led or began to lead, and \
                 its driver still holds the log publications of those runs. The member holds recordings of \
                 {TURNED_AWAY_RECORDINGS} of them and asks for no more until one has ended \
                 (cluster.log_recordings_turned_away is {}). The driver removes each publication \
                 10 s after its process ended, and the member leads once its program calls \
                 do_work again after that. Find what kills this member's process, in the log of \
                 what starts it. Run doctor once more: the finding goes once the member leads",
                member.turned_away
            ),
            doc: DOC_CLUSTER,
        });
    }
    if leads && closed && commit < append {
        findings.push(Finding {
            check: "cluster-commit-waits",
            level: Level::Note,
            message: format!(
                "the leader, member {id}, has appended to position {append} and a quorum has \
                 recorded to {commit}: {} bytes wait for a quorum. Each member asks its \
                 recorder to sync an entry as soon as it is written, so what waits at any \
                 moment is what was appended since the syncs now running began, or up to a \
                 second of entries where a member's driver refused the request, which its \
                 driver.registry_full counts; if the commit position stays while the append \
                 position moves, a quorum of members is not reporting or their disks are \
                 not syncing: run doctor on each member's host",
                append - commit
            ),
            doc: DOC_CLUSTER,
        });
    }
    // A member that holds a vote floor withholds its vote (ADR 0145, ADR 0161, ADR 0163)
    // until it has joined a leader's live log since it stored the floor and in this run,
    // with its log at or past the floor and, from version 3, past its leader's answer,
    // which clears it: the gauge's
    // text, with where its log is, while it lasts, and nothing once the floor is
    // cleared. A log at or past the floor is said so, since such a member still
    // withholds: it waits for the live log too, not for the position alone. A standby that starts
    // on an empty log directory stores a floor too, which applies once it is promoted,
    // but it has no vote to withhold and its catch-up costs the cluster no tolerance
    // (ADR 0134): nothing.
    // A member of a build before ADR 0161 registers no cluster.vote_floors_cleared: it
    // never clears its floor, and votes once its log has reached it. Below its floor it
    // withholds, as that build's rule has it; at or past it, it votes, and is named all
    // the same, since a later build reads that floor and withholds until it clears it
    // (ADR 0161, ADR 0163): an upgrade waits on it.
    // A member of this build registers its counts after its gauges, so one that is
    // starting can show a floor and no cluster.vote_floors_cleared for a moment: its
    // cluster.floor_answer, a gauge, tells it from an older build.
    let older_build = member.vote_floors_cleared.is_none() && member.floor_answer.is_none();
    if member.standby != Some(1)
        && let Some(floor) = member.vote_floor
        && floor >= 0
        && let Some(def) = COUNTERS.iter().find(|def| def.id == CLUSTER_VOTE_FLOOR)
    {
        // A member of version 3 waits for its leader's answer to its present run as
        // well (ADR 0163): an answer of none, which a leader of an earlier version never
        // sends, or one its log has not reached, is said so.
        let where_it_is = if append < floor {
            format!(
                "its cluster.append_position {append}, {} bytes short",
                floor - append
            )
        } else if older_build {
            format!(
                "its cluster.append_position {append}, at or past it, in a build before ADR \
                 0161, which votes now but never clears the floor: a later build reads it at \
                 its start and withholds until it clears it, so start this member on the last \
                 build of version 2 of the cluster protocol, of ADR 0161, which clears it once \
                 it has joined its leader's live log, before an upgrade to version 3"
            )
        } else if member.floor_answer.is_some_and(|answer| answer < 0) {
            format!(
                "its cluster.append_position {append}, at or past it, and no leader has \
                 answered it in this run: it clears only once a leader of version 3 or later \
                 answers it, which a leader of an earlier version never does; if its \
                 cluster.floor_answers_ignored rises meanwhile, answers come and name \
                 another run, term or leader"
            )
        } else if let Some(answer) = member.floor_answer.filter(|&answer| append < answer) {
            format!(
                "its cluster.append_position {append}, {} bytes short of its leader's \
                 answer at {answer}",
                answer - append
            )
        } else {
            format!(
                "its cluster.append_position {append}, at or past it, and it has not yet \
                 joined its leader's live log since it last started or stored the floor"
            )
        };
        findings.push(Finding {
            check: def.name,
            level: Level::Warn,
            message: format!(
                "member {id}'s {} is {floor} and {where_it_is}: {}",
                def.name, def.doctor
            ),
            doc: DOC_CLUSTER,
        });
    }
    // A member that owes a truncation whose command or write faulted is out of the log
    // until it finishes (ADR 0148): the gauge's text, with the position it owes and the
    // end it reports, while it lasts, and nothing once it finished.
    if let Some(owed) = member.truncation_owed
        && owed >= 0
        && let Some(def) = COUNTERS
            .iter()
            .find(|def| def.id == CLUSTER_TRUNCATION_OWED)
    {
        findings.push(Finding {
            check: def.name,
            level: Level::Warn,
            message: format!(
                "member {id}'s {} is {owed} and its cluster.append_position {append}: {}",
                def.name, def.doctor
            ),
            doc: DOC_CLUSTER,
        });
    }
    // A leader that holds no timer appends no timer event, so an application's timers
    // wait while it leads (`spec/cluster.md`, "The service", "Timers"; ADR 0151). A
    // service that has timers pending sends each to its member again every second, so
    // a leader with none beside a service with some is a member that is not told, or
    // does not read what it is told: the gauge's text, with both counts. A service
    // tells its member nothing while it reads its history after a start, so one run
    // may catch that: the finding asks for a second. A leader beside which no
    // service has added the gauge is told of in nothing here: no service has opened
    // its log, which `cluster-no-service` below names, or the service is of a build
    // before ADR 0168, which added the gauge with its first snapshot, its first
    // timer or the first timer event it passed over.
    if leads
        && closed
        && member.timers == Some(0)
        && let Some(pending) = member.service_timers.filter(|pending| *pending > 0)
        && let Some(def) = COUNTERS.iter().find(|def| def.id == CLUSTER_TIMERS)
    {
        findings.push(Finding {
            check: def.name,
            level: Level::Warn,
            message: format!(
                "the leader, member {id}, holds no timer, its {} is 0, and the service \
                 beside it has {pending} pending, its cluster.service_timers: where a \
                 second run of doctor says the same, the member is not told of them, \
                 and they wait while it leads. {}",
                def.name, def.doctor
            ),
            doc: DOC_CLUSTER,
        });
    }
    // A leader beside which no service runs is told of no timer, and no service
    // answers what is appended in its term (`spec/cluster.md`, "The service",
    // "Replies", "Timers"): where the program runs beside the other members, its
    // timers wait while this member leads. The sign is the service's own counters,
    // [`SERVICE_COUNTERS`]: a service adds the first when it first opens its member's
    // log, and they go with its client (ADR 0167). A leader that holds timers was
    // told of them by a service, so one that holds some with no service beside it
    // is a service that stopped: a warning. A leader that holds none may be of a
    // cluster that runs no program yet, which the leader's host cannot tell from one
    // whose other members' programs wait: a note that says both. A program that was
    // killed keeps its counters until its client times out, and one that has just
    // started has not added them yet, which both lines say.
    if leads && closed && !member.serves {
        let none = "this driver's counters hold none of the counters a service adds for \
                    the member, cluster.replies_dropped among them";
        let started = "A program that started a moment ago has not added them yet: run \
                       doctor again";
        let (level, message) = match member.timers.filter(|held| *held > 0) {
            Some(held) => (
                Level::Warn,
                format!(
                    "the leader, member {id}, holds {} that a service told it of, its \
                     cluster.timers, and no service runs beside it: {none}. The program \
                     beside this member has stopped; one that was killed is seen here \
                     once its client has timed out, about 10 s later. \
                     While it is stopped, the member is told of no timer and appends one \
                     event at the most for each it holds, and nothing answers what is \
                     appended in its term: where the program runs beside the other \
                     members, its timers wait while this member leads. Start the program \
                     beside this member; a client whose message got no reply sends it \
                     again. {started}.",
                    if held == 1 {
                        "1 timer".to_string()
                    } else {
                        format!("{held} timers")
                    }
                ),
            ),
            None => (
                Level::Note,
                format!(
                    "no service runs beside the leader, member {id}: {none}. Where a \
                     program runs beside the other members, its timers wait and nothing \
                     answers what is appended in this term while this member leads: \
                     start the program beside this member too. A cluster that runs no \
                     program yet has nothing to start. {started}."
                ),
            ),
        };
        findings.push(Finding {
            check: "cluster-no-service",
            level,
            message,
            doc: DOC_CLUSTER,
        });
    }
    for (counter, value) in MEMBER_COUNTS.iter().zip(member.counts) {
        let Some(def) = COUNTERS.iter().find(|def| def.id == *counter) else {
            continue;
        };
        // The core passes over a leader only while the member's log is empty (ADR
        // 0145), and the count does not fall. It is a fault only while the member
        // still has no leader and its log is still empty: a new cluster's member that
        // starts after the others have elected can pass over one before a follower's
        // answer reaches it, and once its log holds anything, the term's first entry
        // at least, a later election's open state says nothing of what it counted.
        if *counter == CLUSTER_LEADERS_WITHHELD && (closed || append > 0) {
            continue;
        }
        if value > 0 {
            findings.push(Finding {
                check: def.name,
                level: Level::Warn,
                message: format!("member {id}'s {} is {value}: {}", def.name, def.doctor),
                doc: DOC_CLUSTER,
            });
        }
    }
    // A request for a snapshot that the member has not taken: a toggle whose id is
    // above the last it took. Told in the order `cavalry snapshot` asks its member:
    // whether it leads with its election closed, and only then its build. A member of
    // this build adds `cluster.control_toggle_taken` during its start, after its role,
    // its election's state and its leader, so a member without the gauge is of an
    // older build only once it leads with its election closed; before that, it is a
    // member that does not lead. Beside a member that does not lead the request is
    // never taken, and the operator ran the command on the wrong host; beside a
    // leader of a build that takes none it is never taken either; beside a leader of
    // this build it is taken within a second or so, and is worth a note
    // (`spec/cluster.md`, "The control toggle"; ADR 0147).
    if let Some(toggle) = member.toggle {
        let waiting = match member.toggle_taken {
            Some(taken) if toggle <= taken => None,
            _ if !(leads && closed) => Some((
                Level::Warn,
                match member.followed() {
                    Some(leader) => format!(
                        "a `cavalry snapshot` asks member {id} for a snapshot, and the member \
                         does not lead: member {leader} does. The request is never taken \
                         here, and its command ends by itself; run `cavalry snapshot` on \
                         member {leader}'s host"
                    ),
                    None => format!(
                        "a `cavalry snapshot` asks member {id} for a snapshot, and the member \
                         does not lead: the cluster is holding an election. The request is \
                         not taken until this member leads, and its command ends by itself; \
                         run `cavalry snapshot` on the leader's host once the election has \
                         closed"
                    ),
                },
            )),
            // A leader with its election closed, from here on. `cavalry snapshot`
            // adds no request beside one without the gauge, since it reads the gauge
            // first and refuses, so another program added this one.
            None => Some((
                Level::Warn,
                format!(
                    "a request for a snapshot waits beside member {id}, and the member is of \
                     a build that takes none: it leads, with its election closed, and has \
                     no cluster.control_toggle_taken, so the request is never taken here. It \
                     stays until the program that added it removes it or ends; upgrade the \
                     member, or wait for the snapshot it asks for by itself each 256 MiB of \
                     log"
                ),
            )),
            Some(_) => Some((
                Level::Note,
                format!(
                    "a `cavalry snapshot` asks member {id} for a snapshot, and the member has \
                     not taken the request yet: it takes one when it takes no snapshot of \
                     its own and has read its committed log past its last cluster action, \
                     within a second or so. If this note stays, a snapshot of the member's \
                     own does not end, see cluster.snapshots_failed, or its followers have \
                     not committed its last cluster action, see cluster-commit-waits"
                ),
            )),
        };
        if let Some((level, message)) = waiting {
            findings.push(Finding {
                check: "cluster.control_toggle",
                level,
                message,
                doc: DOC_SNAPSHOT,
            });
        }
    }
}

/// One endpoint, send or receive, as the counters file shows it: the `channel.status`
/// record's key and label, and the endpoint's other counters joined by the key. A send
/// endpoint carries publications and no image, a receive endpoint images and no
/// publication (`spec/udp.md`, "Counters").
struct EndpointCounters {
    id: i64,
    channel: String,
    status: i64,
    sndbuf: Option<i64>,
    rcvbuf: Option<i64>,
    publications: Option<i64>,
    images: Option<i64>,
    /// `channel.destinations`: present on a driver of ADR 0053's version, 0 off a
    /// control channel.
    destinations: Option<i64>,
}

impl EndpointCounters {
    /// What the endpoint is, from its counts. A send endpoint carries publications and
    /// closes when it has none; a receive endpoint carries images, or none while it
    /// waits for a setup frame, and is the only kind that is active with nothing on it.
    /// One that is closing with nothing on it could be either, and is called an
    /// endpoint.
    fn kind(&self) -> &'static str {
        if self.publications.unwrap_or(0) > 0 {
            "send endpoint"
        } else if self.images.unwrap_or(0) > 0 || (self.status == 1 && self.images.is_some()) {
            "receive endpoint"
        } else {
            "endpoint"
        }
    }
}

/// One image as the counters file shows it: the key of its `image.hwm_position` record,
/// its label's three ids, and the two positions joined by the key.
struct ImageCounters {
    key: [u8; 16],
    registration_id: i64,
    session_id: i32,
    stream_id: i32,
    hwm: Option<i64>,
    rebuild: Option<i64>,
}

/// The `cavalry:udp` checks ADR 0039 names, from the counters file alone (ADR 0041,
/// ADR 0042): a publication no receiver has answered, whose `sender.limit` is 0 while
/// the driver runs, a control channel's with no destination told apart; an endpoint's
/// socket buffer the host capped, a send buffer below [`SNDBUF_LEAST`] or a receive
/// buffer below [`RCVBUF_EXPECTED`], each finding naming the sysctl of the platform
/// `doctor` runs on, which is the driver's host; loss on an image, whose
/// `image.hwm_position` runs ahead of its `image.rebuild_position`; a receive endpoint
/// with no image, whose subscriptions wait for a setup frame that has not come; and
/// ADR 0053's three, a `min` publication with fewer receivers answering than its
/// endpoint has destinations, read from the gauges whose label names `fc=min`, a
/// receiver dropped from a `min` table and a table that was full. A publication no
/// receiver has answered whose channel names `ssc=true`, which is one with a
/// `sender.bytes_unsent` of its own, and whose stream has a live recording is
/// connected by that recording: a note, `udp-publication-recorded-alone`, and not the
/// warning; and the warning names the key where it would help, a recorded stream
/// without it, or a recording where the key waits for one (ADR 0098). Such a
/// publication whose `sender.joins_refused` is above 0 is a warning,
/// `udp-publication-join-refused`: a receiver tried to join it and named a position
/// more than a term behind, which is a term too short for the publisher's rate, and
/// the finding names `term-length` (ADR 0099). Every endpoint is
/// listed as a note, as recordings are, with its status,
/// its publications or images, its destinations on a control channel, and its buffers.
fn udp_checks(reader: &CountersReader, running: bool, findings: &mut Vec<Finding>) -> usize {
    if !running {
        return 0;
    }
    let capacity = reader.capacity();
    let mut endpoints: Vec<EndpointCounters> = Vec::new();
    let mut buffers: Vec<(i64, i32, i64)> = Vec::new();
    let mut unanswered: Vec<(i64, i32, i32, i64)> = Vec::new();
    // The publications whose channel names `ssc=true`, by correlation id, each with
    // the bytes its sender passed unsent; and the live recordings' streams, by session
    // id and stream id, each with its recording id (ADR 0098).
    let mut spied: Vec<(i64, i64)> = Vec::new();
    // The joins each of those publications refused, by correlation id (ADR 0099).
    let mut refused: Vec<(i64, i64)> = Vec::new();
    let mut recorded: Vec<(i32, i32, i64)> = Vec::new();
    let mut images: Vec<ImageCounters> = Vec::new();
    let mut positions: Vec<([u8; 16], i32, i64)> = Vec::new();
    // Every `sender.flow_control_receivers` gauge of a `min` publication: its
    // publication's ids, its endpoint's registration id and its value; a `max`
    // publication's, which the sender holds at 0, is not read (ADR 0053).
    let mut receivers: Vec<(i64, i32, i32, i64, i64)> = Vec::new();
    let endpoint_id = |key: &[u8]| {
        let mut bytes = [0u8; 8];
        if let Some(head) = key.get(..8) {
            bytes.copy_from_slice(head);
        }
        i64::from_le_bytes(bytes)
    };
    for id in 0..capacity {
        let Some(fields) = reader.record(id).ok().flatten() else {
            continue;
        };
        let Ok(value) = reader.read_acquire(id) else {
            continue;
        };
        let type_id = fields.type_id();
        if type_id == CHANNEL_STATUS.0 {
            let channel = fields
                .label()
                .split_once(' ')
                .map_or_else(String::new, |(_, channel)| channel.to_string());
            endpoints.push(EndpointCounters {
                id: endpoint_id(fields.key()),
                channel,
                status: value,
                sndbuf: None,
                rcvbuf: None,
                publications: None,
                images: None,
                destinations: None,
            });
        } else if type_id == CHANNEL_SOCKET_SNDBUF.0
            || type_id == CHANNEL_SOCKET_RCVBUF.0
            || type_id == CHANNEL_PUBLICATIONS.0
            || type_id == CHANNEL_IMAGES.0
            || type_id == CHANNEL_DESTINATIONS.0
        {
            buffers.push((endpoint_id(fields.key()), type_id, value));
        } else if type_id == SENDER_FLOW_CONTROL_RECEIVERS.0 {
            // The label: the name, the correlation id, the session id, the stream id
            // and the endpoint's registration id, as sender.limit's, then the
            // strategy, `fc=max` or `fc=min`; only a `min` publication keeps a table.
            let mut words = fields.label().split_whitespace().skip(1);
            let (Some(correlation), Some(session), Some(stream), Some(endpoint), Some("fc=min")) = (
                words.next(),
                words.next(),
                words.next(),
                words.next(),
                words.next(),
            ) else {
                continue;
            };
            let (Ok(correlation_id), Ok(session_id), Ok(stream_id), Ok(endpoint_id)) = (
                correlation.parse::<i64>(),
                session.parse::<i32>(),
                stream.parse::<i32>(),
                endpoint.parse::<i64>(),
            ) else {
                continue;
            };
            receivers.push((correlation_id, session_id, stream_id, endpoint_id, value));
        } else if type_id == IMAGE_HWM_POSITION.0 || type_id == IMAGE_REBUILD_POSITION.0 {
            let mut key = [0u8; 16];
            if let Some(head) = fields.key().get(..16) {
                key.copy_from_slice(head);
            }
            positions.push((key, type_id, value));
            if type_id == IMAGE_HWM_POSITION.0 {
                // The label: the name, the registration id, the session id, the stream id.
                let mut words = fields.label().split_whitespace().skip(1);
                let (Some(registration), Some(session), Some(stream)) =
                    (words.next(), words.next(), words.next())
                else {
                    continue;
                };
                let (Ok(registration_id), Ok(session_id), Ok(stream_id)) = (
                    registration.parse::<i64>(),
                    session.parse::<i32>(),
                    stream.parse::<i32>(),
                ) else {
                    continue;
                };
                images.push(ImageCounters {
                    key,
                    registration_id,
                    session_id,
                    stream_id,
                    hwm: None,
                    rebuild: None,
                });
            }
        } else if type_id == SENDER_BYTES_UNSENT.0 {
            spied.push((endpoint_id(fields.key()), value));
        } else if type_id == SENDER_JOINS_REFUSED.0 {
            refused.push((endpoint_id(fields.key()), value));
        } else if type_id == RECORDING_POSITION.0 {
            // The label: the name, the recording id, the session id and the stream id.
            let mut words = fields.label().split_whitespace().skip(1);
            if let (Some(Ok(recording)), Some(Ok(session)), Some(Ok(stream))) = (
                words.next().map(str::parse::<i64>),
                words.next().map(str::parse::<i32>),
                words.next().map(str::parse::<i32>),
            ) {
                recorded.push((session, stream, recording));
            }
        } else if type_id == SENDER_LIMIT.0 && value == 0 {
            // The label: the name, the correlation id, the session id, the stream id
            // and the endpoint's registration id.
            let mut words = fields.label().split_whitespace().skip(1);
            let (Some(correlation), Some(session), Some(stream), Some(endpoint)) =
                (words.next(), words.next(), words.next(), words.next())
            else {
                continue;
            };
            let (Ok(correlation_id), Ok(session_id), Ok(stream_id), Ok(endpoint_id)) = (
                correlation.parse::<i64>(),
                session.parse::<i32>(),
                stream.parse::<i32>(),
                endpoint.parse::<i64>(),
            ) else {
                continue;
            };
            unanswered.push((correlation_id, session_id, stream_id, endpoint_id));
        }
    }
    for (id, type_id, value) in buffers {
        if let Some(endpoint) = endpoints.iter_mut().find(|endpoint| endpoint.id == id) {
            if type_id == CHANNEL_SOCKET_SNDBUF.0 {
                endpoint.sndbuf = Some(value);
            } else if type_id == CHANNEL_SOCKET_RCVBUF.0 {
                endpoint.rcvbuf = Some(value);
            } else if type_id == CHANNEL_PUBLICATIONS.0 {
                endpoint.publications = Some(value);
            } else if type_id == CHANNEL_DESTINATIONS.0 {
                endpoint.destinations = Some(value);
            } else {
                endpoint.images = Some(value);
            }
        }
    }
    for (key, type_id, value) in positions {
        if let Some(image) = images.iter_mut().find(|image| image.key == key) {
            if type_id == IMAGE_HWM_POSITION.0 {
                image.hwm = Some(value);
            } else {
                image.rebuild = Some(value);
            }
        }
    }
    let channel_of = |id: i64| {
        endpoints
            .iter()
            .find(|endpoint| endpoint.id == id)
            .map_or_else(
                || format!("endpoint {id}"),
                |endpoint| endpoint.channel.clone(),
            )
    };
    let destinations_of = |id: i64| {
        endpoints
            .iter()
            .find(|endpoint| endpoint.id == id)
            .and_then(|endpoint| endpoint.destinations)
    };
    let is_control = |id: i64| {
        endpoints
            .iter()
            .find(|endpoint| endpoint.id == id)
            .is_some_and(|endpoint| endpoint.channel.contains("control="))
    };
    for (correlation_id, session_id, stream_id, endpoint_id) in &unanswered {
        let channel = channel_of(*endpoint_id);
        let unsent = spied
            .iter()
            .find(|(correlation, _)| correlation == correlation_id)
            .map(|(_, unsent)| *unsent);
        let recording = recorded
            .iter()
            .find(|(session, stream, _)| session == session_id && stream == stream_id)
            .map(|(_, _, recording)| *recording);
        // Connected by its recording alone: what the channel asked for, so a note,
        // unless a receiver tried to join it and could not: a term too short for what
        // the publisher writes while a join takes, so a warning (ADR 0099).
        if let (Some(unsent), Some(recording)) = (unsent, recording) {
            let joins_refused = refused
                .iter()
                .find(|(correlation, _)| correlation == correlation_id)
                .map_or(0, |(_, refused)| *refused);
            if joins_refused > 0 {
                findings.push(Finding {
                    check: "udp-publication-join-refused",
                    level: Level::Warn,
                    message: format!(
                        "publication {correlation_id} on stream {stream_id} (session \
                         {session_id}) names ssc=true and is alone with recording \
                         {recording}, and {joins_refused} status message(s) of a receiver \
                         that would join it on {channel} named a position more than a term \
                         behind its sender: the publisher writes more than a term between a \
                         setup frame and the receiver's answer, so the receiver's image \
                         receives nothing, times out and tries again; name a longer \
                         term-length on the publication's channel, one that holds what the \
                         publisher writes in 16 milliseconds at its fastest, or leave the \
                         key out for the 16 MiB term; what the receiver missed is in \
                         recording {recording}, for a replay"
                    ),
                    doc: DOC_UDP_SENDER,
                });
                continue;
            }
            let destinations = if is_control(*endpoint_id) {
                format!(
                    "the control channel {channel}, {} destination(s)",
                    destinations_of(*endpoint_id).unwrap_or(0)
                )
            } else {
                channel.clone()
            };
            findings.push(Finding {
                check: "udp-publication-recorded-alone",
                level: Level::Note,
                message: format!(
                    "publication {correlation_id} on stream {stream_id} (session \
                     {session_id}) names ssc=true and is connected by recording {recording} \
                     alone: no receiver has answered on {destinations}, its sender has \
                     passed {unsent} bytes without sending them, and they are in the \
                     recording; a receiver that joins is sent the stream from where its own \
                     image begins and replays recording {recording} for what came before; if a \
                     receiver was expected, check that a subscription on stream {stream_id} \
                     exists on its host and that its driver receives on that port; if a \
                     stop of recording {recording} has been asked, the publication is not \
                     connected from that moment, though the recording's counters stay \
                     until the stop is done, which the counters do not tell apart"
                ),
                doc: DOC_UDP_SENDER,
            });
            continue;
        }
        // What `ssc` would change, when one half of it is there (ADR 0098).
        let ssc_hint = match (unsent, recording) {
            (Some(_), None) => format!(
                "; its channel names ssc=true, so a live recording of stream {stream_id} \
                 would connect it: start one with `cavalry record` or start recording"
            ),
            (None, Some(recording)) => format!(
                "; recording {recording} records the stream: if it should take messages \
                 with no receiver, name ssc=true on the publication's channel"
            ),
            _ => String::new(),
        };
        let message = if is_control(*endpoint_id) && destinations_of(*endpoint_id) == Some(0) {
            format!(
                "publication {correlation_id} on stream {stream_id} (session {session_id}) \
                 sends on the control channel {channel}, which has no destination: nothing \
                 goes on the wire, its sender limit is 0 and the publisher reads not \
                 connected; add a destination with add destination on the publication, \
                 cavalry:udp?endpoint=<host>:<port> of a host whose driver subscribes to \
                 stream {stream_id} on that port"
            )
        } else if is_control(*endpoint_id) {
            format!(
                "publication {correlation_id} on stream {stream_id} (session {session_id}) \
                 sends on the control channel {channel} to {} destination(s) and none has \
                 answered: its sender limit is 0, its setup frames go unanswered every 100 \
                 ms and the publisher reads not connected; check that a subscription on \
                 stream {stream_id} exists on each destination's host, that its driver \
                 receives on that port and can reach the control address, and that both \
                 drivers run the same version; a rising sender.send_failed is a destination \
                 the control socket cannot send to",
                destinations_of(*endpoint_id).unwrap_or(0)
            )
        } else {
            format!(
                "publication {correlation_id} on stream {stream_id} (session {session_id}) \
                 sends on {channel} and no receiver has answered: its sender limit is 0, its \
                 setup frames go unanswered every 100 ms and the publisher reads not \
                 connected; check that a subscription on stream {stream_id} exists on the \
                 endpoint's host, that its driver receives on that port, and that both \
                 drivers run the same version"
            )
        };
        findings.push(Finding {
            check: "udp-publication-not-connected",
            level: Level::Warn,
            message: format!("{message}{ssc_hint}"),
            doc: DOC_UDP_SENDER,
        });
    }
    // A `min` publication with fewer receivers in its table than its endpoint has
    // destinations: a destination that is not answering within 5 s, which holds the
    // stream back until the timeout drops it and then runs without it (ADR 0053).
    for (correlation_id, session_id, stream_id, endpoint_id, answering) in &receivers {
        if let Some(destinations) = destinations_of(*endpoint_id)
            && destinations > 0
            && *answering < destinations
        {
            findings.push(Finding {
                check: "udp-flow-control-receivers",
                level: Level::Warn,
                message: format!(
                    "publication {correlation_id} on stream {stream_id} (session \
                     {session_id}) sends under fc=min on {} to {destinations} destination(s) \
                     and {answering} answer within 5 s: the sender limit follows the slowest \
                     receiver that answers, and a destination that stopped answering held the \
                     stream back for the flow control receiver timeout before it was dropped \
                     (sender.flow_control_receivers_timed_out); check that destination's \
                     driver and its subscription on stream {stream_id}, or remove the \
                     destination with remove destination",
                    channel_of(*endpoint_id)
                ),
                doc: DOC_UDP_SENDER,
            });
        }
    }
    // The counter counts a receiver dropped for the timeout alone; one whose stream
    // ended, as every receiver's does after a clean close, is not in it (ADR 0054).
    if let Some(timed_out) = read_static(
        reader,
        "sender.flow_control_receivers_timed_out",
        SENDER_FLOW_CONTROL_RECEIVERS_TIMED_OUT,
        findings,
    ) && timed_out > 0
    {
        findings.push(Finding {
            check: "udp-flow-control-receiver-timed-out",
            level: Level::Warn,
            message: format!(
                "sender.flow_control_receivers_timed_out is {timed_out}: that many times a \
                 receiver of a publication under fc=min sent no status message for 5 s and \
                 was dropped from the publication's table, each time after holding the \
                 stream back for the timeout; a receiver whose stream ended is not counted, \
                 so this is a destination whose driver stopped, lost its subscription or \
                 lost its route: find it by the publication whose \
                 sender.flow_control_receivers is below its endpoint's \
                 channel.destinations, check its driver, or remove the destination"
            ),
            doc: DOC_UDP_SENDER,
        });
    }
    if let Some(full) = read_static(
        reader,
        "sender.flow_control_receivers_full",
        SENDER_FLOW_CONTROL_RECEIVERS_FULL,
        findings,
    ) && full > 0
    {
        findings.push(Finding {
            check: "udp-flow-control-receivers-full",
            level: Level::Warn,
            message: format!(
                "sender.flow_control_receivers_full is {full}: that many status messages \
                 came from a receiver a publication's full table of 64 did not hold, so the \
                 sender limit does not follow that receiver; 64 destinations never produce \
                 this, but a receiver that restarts draws a new receiver id each time, so a \
                 flapping destination fills the table: find it from its driver's \
                 image.created, and let the dropped ids time out"
            ),
            doc: DOC_UDP_SENDER,
        });
    }
    // A raised sysctl reaches a socket opened after it, and an endpoint's socket is
    // opened once, by the first `add publication` on its channel, and closed when its
    // last publication's linger ends (`spec/udp.md`, "The receiver"), so the step after
    // the sysctl is to close the endpoint and open a new one.
    let reopen = format!(
        "then remove every publication on the channel, wait the {} s linger for the \
         endpoint to close, and add them again",
        LINGER.as_secs()
    );
    for endpoint in &endpoints {
        let kind = endpoint.kind();
        if let Some(sndbuf) = endpoint.sndbuf
            && sndbuf < SNDBUF_LEAST
            && kind != "receive endpoint"
        {
            findings.push(Finding {
                check: "udp-socket-buffers",
                level: Level::Warn,
                message: format!(
                    "send endpoint {}: the socket's send buffer is {sndbuf} bytes, below the \
                     {SNDBUF_LEAST} that {SNDBUF_LEAST_WHAT} needs; the driver sets no send \
                     buffer, so this is the operating system's default for a new UDP socket, \
                     which the host lowered: {SNDBUF_REMEDY}, {reopen}; until then expect \
                     sender.send_failed and sender.short_sends",
                    endpoint.channel
                ),
                doc: DOC_UDP_VALUES,
            });
        }
        if let Some(rcvbuf) = endpoint.rcvbuf
            && rcvbuf < RCVBUF_EXPECTED
        {
            let cost = if kind == "receive endpoint" {
                "data datagrams dropped under load, each a gap to NAK"
            } else {
                "status messages and NAKs dropped under load"
            };
            findings.push(Finding {
                check: "udp-socket-buffers",
                level: Level::Warn,
                message: format!(
                    "{kind} {}: the socket's receive buffer reads back {rcvbuf} bytes, \
                     below the {RCVBUF_EXPECTED} a host that granted the {SOCKET_RCVBUF_LENGTH} \
                     asked reads back, so the host capped the ask: {RCVBUF_REMEDY}, {reopen}; \
                     until then expect {cost}",
                    endpoint.channel
                ),
                doc: DOC_UDP_VALUES,
            });
        }
        // A receive endpoint whose subscriptions have no image: no sender's setup
        // frame has reached this port for a stream they want, or the stream they had
        // ended and its image went while they stayed (ADR 0042). image.created and
        // image.ended are driver-wide, every receive endpoint's images since the
        // driver started, and the file holds no count per endpoint, so they settle
        // the cause on a driver with one receive endpoint and no earlier stream alone;
        // the finding says so and keeps the checks for a stream that never came.
        if kind == "receive endpoint" && endpoint.status == 1 && endpoint.images == Some(0) {
            let created = read_static(reader, "image.created", IMAGE_CREATED, findings);
            let ended = read_static(reader, "image.ended", IMAGE_ENDED, findings);
            // A count read_static could not read has its own Note or Fail, and is
            // never printed as 0.
            let tell = match (created, ended) {
                (Some(created), Some(ended)) => format!(
                    "image.created {created} and image.ended {ended} are driver-wide, every \
                     receive endpoint's images since the driver started: image.created 0 is a \
                     stream that has reached no receive endpoint on this driver, and \
                     image.created above 0 with image.ended at it is a stream that came and \
                     ended on a receive endpoint here, which one the counters file does not say"
                ),
                _ => "image.created and image.ended, the driver-wide counts of every receive \
                      endpoint's images that would say which, cannot be read from this file, \
                      as their own finding says"
                    .to_string(),
            };
            findings.push(Finding {
                check: "udp-subscription-no-image",
                level: Level::Warn,
                message: format!(
                    "receive endpoint {}: no image: either no sender's setup frame has reached \
                     this port for a stream a subscription here wants, or the stream it had \
                     ended and its image went while the subscription stayed, so the \
                     subscriptions read nothing; {tell}; with more than one receive endpoint, \
                     or a stream that ended before, the checks for a stream that never came \
                     still apply to this endpoint: that the sender's channel names this host \
                     and port and its stream id matches, that the port is open between the \
                     hosts, and that both drivers run the same version; a rising \
                     receiver.setups_unwanted is a sender on another stream id, and a rising \
                     receiver.dropped_frames a peer of another version",
                    endpoint.channel
                ),
                doc: DOC_UDP_RECEIVER,
            });
        }
        findings.push(Finding {
            check: "udp-endpoint",
            level: Level::Note,
            message: format!(
                "{kind} {}: status {}, {} publication(s), {} image(s){}, send buffer {} \
                 bytes, receive buffer {} bytes",
                endpoint.channel,
                match endpoint.status {
                    0 => "initializing".to_string(),
                    1 => "active".to_string(),
                    2 => "closing".to_string(),
                    -1 => "errored".to_string(),
                    other => other.to_string(),
                },
                endpoint.publications.unwrap_or(0),
                endpoint.images.unwrap_or(0),
                if endpoint.channel.contains("control=") {
                    format!(", {} destination(s)", endpoint.destinations.unwrap_or(0))
                } else {
                    String::new()
                },
                endpoint.sndbuf.unwrap_or(0),
                endpoint.rcvbuf.unwrap_or(0)
            ),
            doc: DOC_UDP_VALUES,
        });
    }
    let checks = 7 + interface_mtu_checks(&endpoints, findings);
    // Loss on an image: the high-water mark past the rebuild position is a gap the
    // receiver is NAKing, or one the sender no longer answers (ADR 0042).
    for image in &images {
        if let (Some(hwm), Some(rebuild)) = (image.hwm, image.rebuild)
            && hwm > rebuild
        {
            findings.push(Finding {
                check: "udp-image-loss",
                level: Level::Warn,
                message: format!(
                    "image {} on stream {} (session {}): its high-water mark {hwm} is {} bytes \
                     past its rebuild position {rebuild}: a gap on the wire the receiver NAKs \
                     every 100 µs until the sender mends it (receiver.gaps_detected, \
                     receiver.naks_sent here; sender.retransmits_sent on the sending host); a \
                     rebuild position that stands still is a gap the sender no longer holds \
                     (sender.naks_ignored there), and the image times out after 10 s; look at \
                     the link and at the socket buffers on both hosts",
                    image.registration_id,
                    image.stream_id,
                    image.session_id,
                    hwm - rebuild
                ),
                doc: DOC_UDP_RECEIVER,
            });
        }
    }
    checks
}

/// The interface MTU check ADR 0039 names (ADR 0044), on Linux: every active endpoint
/// whose address routes over an interface with an MTU below [`INTERFACE_MTU_LEAST`] is
/// a warning, from the main routing table and the interface's `mtu` file. The check
/// counts as run on Linux whether or not the table can be read, as the other host
/// checks count theirs; elsewhere there is nothing to read, and the check does not run.
fn interface_mtu_checks(endpoints: &[EndpointCounters], findings: &mut Vec<Finding>) -> usize {
    if !cfg!(target_os = "linux") {
        return 0;
    }
    if let Some(routes) = routing_table() {
        interface_mtu_findings(endpoints, &routes, &interface_mtu, findings);
    }
    1
}

/// The main routing table of a Linux host as `/proc/net/route` prints it, one route per
/// line after a header, the interface, the destination and the mask as hexadecimal words
/// in the host's byte order, the flags with bit 0 for a route that is up and bit 9 for
/// one that rejects, and the metric; `None` when it cannot be read or the host is not
/// Linux.
fn routing_table() -> Option<String> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    std::fs::read_to_string("/proc/net/route").ok()
}

/// An interface's MTU on a Linux host, from its `mtu` file under `/sys/class/net`.
fn interface_mtu(interface: &str) -> Option<u32> {
    std::fs::read_to_string(format!("/sys/class/net/{interface}/mtu"))
        .ok()
        .and_then(|text| text.trim().parse::<u32>().ok())
}

/// The findings of the interface MTU check over `routes`, the main routing table as
/// Linux prints it, and `mtu_of`, an interface's MTU: for each active endpoint whose
/// channel names an IPv4 address, the interface its datagrams go through, the one that
/// holds the channel's `interface=` address when the channel names one and the one the
/// endpoint's address routes over otherwise, and a warning when that interface's MTU is
/// below [`INTERFACE_MTU_LEAST`]. An IPv6 endpoint, an endpoint bound to every address
/// and one that is closing are left alone, and the pages say so. Pure over its inputs,
/// so the tests hold a table of their own.
fn interface_mtu_findings(
    endpoints: &[EndpointCounters],
    routes: &str,
    mtu_of: &dyn Fn(&str) -> Option<u32>,
    findings: &mut Vec<Finding>,
) {
    for endpoint in endpoints.iter().filter(|endpoint| endpoint.status == 1) {
        let Some((address, interface_address)) = endpoint_addresses(&endpoint.channel) else {
            continue;
        };
        let Some(interface) = route_interface(routes, interface_address.unwrap_or(address)) else {
            continue;
        };
        let Some(mtu) = mtu_of(&interface) else {
            continue;
        };
        if mtu < INTERFACE_MTU_LEAST {
            let kind = endpoint.kind();
            let direction = match kind {
                "send endpoint" => "leave through",
                "receive endpoint" => "arrive through",
                _ => "go through",
            };
            findings.push(Finding {
                check: "udp-interface-mtu",
                level: Level::Warn,
                message: format!(
                    "{kind} {}: its datagrams {direction} {interface}, whose MTU is {mtu} bytes, \
                     below the {INTERFACE_MTU_LEAST} a datagram of the stream's MTU, \
                     {MTU_LENGTH_DEFAULT} bytes, needs with its IPv4 and UDP headers; a datagram \
                     longer than the interface's MTU is fragmented by the kernel, and one lost \
                     fragment loses the whole datagram, or it is dropped where fragmentation is \
                     off; raise the interface's MTU to {INTERFACE_MTU_LEAST} or more, or route \
                     the endpoint over an interface that carries it; the stream's MTU has no key \
                     in this version",
                    endpoint.channel
                ),
                doc: DOC_UDP_VALUES,
            });
        }
    }
}

/// The IPv4 address a `cavalry:udp` channel's endpoint names, and the address of its
/// `interface=` option when it has one, as the counters file's labels hold them: the
/// driver resolves a name once, as the command is handled, and writes the resolved
/// channel into the label (`spec/udp.md`, "The channel URI"), so no name is looked up
/// here. `None` for an IPv6 endpoint or an unspecified address.
fn endpoint_addresses(channel: &str) -> Option<(Ipv4Addr, Option<Ipv4Addr>)> {
    let ipv4 = |text: &str| -> Option<Ipv4Addr> {
        let host = match text.rsplit_once(':') {
            Some((host, port)) if port.parse::<u16>().is_ok() => host,
            _ => text,
        };
        host.parse::<Ipv4Addr>().ok()
    };
    let mut parameters = channel.strip_prefix("cavalry:udp?endpoint=")?.split('|');
    let address = ipv4(parameters.next()?).filter(|address| !address.is_unspecified())?;
    let interface = parameters
        .find_map(|parameter| parameter.strip_prefix("interface="))
        .and_then(ipv4)
        .filter(|interface| !interface.is_unspecified());
    Some((address, interface))
}

/// The interface a datagram to `destination` leaves through, from `routes`, the main
/// routing table as `/proc/net/route` prints it: among the routes that are up and do
/// not reject, the one with the longest mask that covers the destination, and the lowest
/// metric among those of equal length. A loopback destination is `lo`, which the main
/// table does not list.
fn route_interface(routes: &str, destination: Ipv4Addr) -> Option<String> {
    const UP: u32 = 0x1;
    const REJECT: u32 = 0x200;
    if destination.is_loopback() {
        return Some("lo".to_string());
    }
    let word = |field: &str| u32::from_str_radix(field, 16).ok();
    let mut best: Option<(u32, u32, String)> = None;
    for line in routes.lines().skip(1) {
        let mut fields = line.split_whitespace();
        let (Some(interface), Some(dest), _gateway, Some(flags), _, _, Some(metric), Some(mask)) = (
            fields.next(),
            fields.next().and_then(word),
            fields.next(),
            fields.next().and_then(word),
            fields.next(),
            fields.next(),
            fields.next().and_then(|field| field.parse::<u32>().ok()),
            fields.next().and_then(word),
        ) else {
            continue;
        };
        if flags & UP == 0 || flags & REJECT != 0 {
            continue;
        }
        // The words are the addresses as the host stores them, so their bytes in the
        // host's order are the address in network order.
        let dest = Ipv4Addr::from(dest.to_ne_bytes());
        let mask = Ipv4Addr::from(mask.to_ne_bytes());
        if u32::from(destination) & u32::from(mask) != u32::from(dest) {
            continue;
        }
        let length = u32::from(mask).count_ones();
        let better = best
            .as_ref()
            .is_none_or(|(bits, cost, _)| length > *bits || (length == *bits && metric < *cost));
        if better {
            best = Some((length, metric, interface.to_string()));
        }
    }
    best.map(|(_, _, interface)| interface)
}

/// A static counter's value, or a finding: a counter that cannot be read is never a
/// silent zero, since the file is the one instrument, so a reader that rejects it reports
/// it (spec/counters-file.md); one the file does not hold is a driver older than doctor.
/// A record of this id that holds a counter of another type is such a driver's too: it
/// never allocated the record for this counter, so it gave the record to an instance or
/// to a client, and that counter's value is never read as this one's.
fn read_static(
    reader: &CountersReader,
    name: &'static str,
    id: CounterId,
    findings: &mut Vec<Finding>,
) -> Option<i64> {
    let record = id.record();
    let value = match reader.record(record) {
        Ok(Some(fields)) if fields.type_id() == id.0 => reader.read(record),
        Ok(_) => Err(CountersError::Unallocated { id: record }),
        Err(error) => Err(error),
    };
    match value {
        Ok(value) => Some(value),
        Err(CountersError::Unallocated { .. } | CountersError::Id { .. }) => {
            findings.push(Finding {
                check: name,
                level: Level::Note,
                message: format!(
                    "counter {name} is not in this driver's file: the driver is older than \
                     doctor; upgrade it when convenient"
                ),
                doc: DOC_COUNTERS,
            });
            None
        }
        Err(error) => {
            findings.push(Finding {
                check: name,
                level: Level::Fail,
                message: format!(
                    "counter {name} cannot be read: {error}; the counters file is corrupt or \
                     not a driver's; restart the driver: it remakes the file in a driver's \
                     directory, and refuses any other with `not-driver-directory`, naming what \
                     is in it. When the driver hosts a cluster member, read \
                     {DOC_BEFORE_A_STOP} first"
                ),
                doc: DOC_COUNTERS_REJECTS,
            });
            None
        }
    }
}

/// One recording as the counters file shows it: the `recording.position` record's key
/// and label, and its value.
struct RecordingCounters {
    recording_id: i64,
    session_id: i32,
    stream_id: i32,
    position: i64,
    synced: Option<i64>,
}

/// The recordings: every `recording.position` counter with its `recording.synced_position`,
/// listed; a recorder that holds its publisher (`recording-stalled`);
/// writes that failed (`recording-write-failed`); and the catalog slots recovery set to
/// invalid, named from the catalog when the log directory is known
/// (`recording-invalid`) (`spec/client-protocol.md`, "Commands"; ADR 0025).
///
/// `recording-stalled` reads no window of its own (ADR 0101). The driver keeps a
/// recorded publication's limit one publication window past its slowest reader, so
/// when the recorder is that reader, `publication.limit` less `recording.position` is
/// the room the recorder gives the publisher, whatever the log's term: it is the
/// window, or up to an eighth short of it, since the limit is raised in steps of an
/// eighth. A claim is refused when the publisher's position is not below its limit,
/// and one that starts below it is reserved whole (`spec/log-buffer.md`, "Claim,
/// commit and abort", step 1), so a publisher held by its recorder stands at its
/// limit or up to a message past it. The check warns when `publication.position` has
/// reached `publication.limit`, the condition the publisher is refused on, and at no
/// fraction of the room below it, where nobody is held.
/// It judges a recording only when it can tell which publication it reads: one
/// publication on this driver with the recording's session id and stream id, and no
/// image with them, since a recording's label names neither. And it leaves a recording
/// alone when another reader of the publication, its sender or a subscriber, is
/// further behind than the recorder: that reader holds the publisher then.
fn recording_checks(
    reader: &CountersReader,
    dir: &Path,
    log_dir: Option<&Path>,
    findings: &mut Vec<Finding>,
) -> usize {
    let mut checks = 0;
    let capacity = reader.capacity();
    let record = |id: u32| reader.record(id).ok().flatten();
    // The instance counters, by type id: a recording's two, and every publication's
    // position, keyed by correlation id, session id and stream id.
    let mut recordings: Vec<RecordingCounters> = Vec::new();
    let mut synced: Vec<([u8; 8], i64)> = Vec::new();
    // By key, 16 bytes: the correlation id, the session id and the stream id. A
    // publication's position and limit, and its other readers' positions, its sender's
    // and its subscribers', are under the publication's key; an image's high-water
    // mark is under the image's, with the stream's session id and stream id.
    let mut publications: Vec<([u8; 16], i64)> = Vec::new();
    let mut limits: Vec<([u8; 16], i64)> = Vec::new();
    let mut readers: Vec<([u8; 16], i64)> = Vec::new();
    let mut images: Vec<[u8; 8]> = Vec::new();
    let key_of = |key: &[u8]| -> Option<[u8; 16]> { key.get(..16)?.try_into().ok() };
    let mut live_bytes: Vec<(i64, i64)> = Vec::new();
    for id in 0..capacity {
        let Some(fields) = record(id) else { continue };
        let Ok(value) = reader.read_acquire(id) else {
            continue;
        };
        let key = fields.key();
        if fields.type_id() == RECORDING_POSITION.0 {
            // The label: the name, the recording id, the session id and the stream id.
            let mut words = fields.label().split_whitespace().skip(1);
            let (Some(rid), Some(session), Some(stream)) =
                (words.next(), words.next(), words.next())
            else {
                continue;
            };
            let (Ok(recording_id), Ok(session_id), Ok(stream_id)) = (
                rid.parse::<i64>(),
                session.parse::<i32>(),
                stream.parse::<i32>(),
            ) else {
                continue;
            };
            recordings.push(RecordingCounters {
                recording_id,
                session_id,
                stream_id,
                position: value,
                synced: None,
            });
        } else if fields.type_id() == RECORDING_SYNCED_POSITION.0 {
            let mut rid = [0u8; 8];
            rid.copy_from_slice(&key[..8]);
            synced.push((rid, value));
        } else if fields.type_id() == PUBLICATION_POSITION.0 {
            if let Some(key) = key_of(key) {
                publications.push((key, value));
            }
        } else if fields.type_id() == PUBLICATION_LIMIT.0 {
            if let Some(key) = key_of(key) {
                limits.push((key, value));
            }
        } else if fields.type_id() == SENDER_POSITION.0
            || fields.type_id() == SUBSCRIPTION_POSITION.0
        {
            if let Some(key) = key_of(key) {
                readers.push((key, value));
            }
        } else if fields.type_id() == IMAGE_HWM_POSITION.0 {
            if let Some(stream) = key.get(8..16).and_then(|tail| tail.try_into().ok()) {
                images.push(stream);
            }
        } else if fields.type_id() == RECORDING_BYTES.0 {
            // The gauge's label is the position's: the name, then the recording id.
            if let Some(rid) = fields.label().split_whitespace().nth(1)
                && let Ok(recording_id) = rid.parse::<i64>()
            {
                live_bytes.push((recording_id, value));
            }
        }
    }
    for recording in &mut recordings {
        let rid = recording.recording_id.to_le_bytes();
        recording.synced = synced.iter().find(|(key, _)| *key == rid).map(|(_, v)| *v);
    }
    for recording in &recordings {
        checks += 1;
        let synced = recording
            .synced
            .map_or("unknown".to_string(), |value| value.to_string());
        findings.push(Finding {
            check: "recording",
            level: Level::Note,
            message: format!(
                "recording {} of stream {} session {}: position {}, synced {}",
                recording.recording_id,
                recording.stream_id,
                recording.session_id,
                recording.position,
                synced
            ),
            doc: DOC_RECORDING_COMMANDS,
        });
        // The one publication the recording can be reading, or none that the counters
        // name: see the function's comment.
        let mut stream = [0u8; 8];
        stream[..4].copy_from_slice(&recording.session_id.to_le_bytes());
        stream[4..].copy_from_slice(&recording.stream_id.to_le_bytes());
        let mut on_stream = publications.iter().filter(|(key, _)| key[8..] == stream);
        let (Some((key, publisher)), None) = (on_stream.next(), on_stream.next()) else {
            continue;
        };
        if images.contains(&stream) {
            continue;
        }
        let Some(limit) = limits
            .iter()
            .find(|(limit_key, _)| limit_key == key)
            .map(|(_, limit)| *limit)
        else {
            continue;
        };
        let slower_reader = readers
            .iter()
            .any(|(reader_key, position)| reader_key == key && *position < recording.position);
        let room = limit.saturating_sub(recording.position);
        let behind = publisher.saturating_sub(recording.position);
        // Held now: the publisher's position has reached its limit, which is what its
        // next claim is refused on, and the limit waits for the recorder.
        if !slower_reader && room > 0 && *publisher >= limit {
            // A window of a quarter of the default term or less is a short term's: a
            // burst fills it on any disk, and the remedy is the term (ADR 0099).
            let short = if room <= i64::from(UDP_TERM_LENGTH / 4) {
                "; a window this short is a short term's, which a term-length on a \
                 cavalry:udp publication's channel or the driver's term length gives, \
                 and a burst longer than it waits for the recorder on any disk: if the \
                 recorder has caught up when doctor runs again and the publisher reads \
                 back-pressured, name a longer term-length"
            } else {
                ""
            };
            findings.push(Finding {
                check: "recording-stalled",
                level: Level::Warn,
                message: format!(
                    "recording {} holds its publisher: the publisher's position is {behind} \
                     bytes past the recorder's and its limit {room} bytes past it, and a \
                     publisher whose position has reached its limit is back-pressured \
                     until the limit rises, which waits for the recorder; a recorder that \
                     stays behind is on a slow or failing disk, so check \
                     recording.write_failed and the log directory's disk, and `recording \
                     stopped` if it gives up, and run doctor again, since a recorder that \
                     has caught up by then was waiting for a sync{short}",
                    recording.recording_id
                ),
                doc: DOC_RECORDING_COMMANDS,
            });
        }
    }
    let member_log = member_log_of(reader, log_dir);
    let member = !matches!(member_log, MemberLog::None);
    checks += 1;
    if let Some(failed) = read_static(
        reader,
        "recording.write_failed",
        RECORDING_WRITE_FAILED,
        findings,
    ) && failed > 0
    {
        findings.push(Finding {
            check: "recording-write-failed",
            level: Level::Warn,
            message: format!(
                "{failed} of this driver's recordings stopped because a write or a sync of \
                 theirs failed, or their stop's own writes did: after a write the disk refused, at the position \
                 written; after a sync or a stop that failed, at the position last synced, \
                 with no stop in the catalog until the driver starts again. The log \
                 directory's filesystem is full, read-only or failing: {}",
                if member {
                    "this driver hosts a cluster member, which records no more of its log until \
                     it is started again. Give that filesystem room, read on the page what to \
                     look at before you stop a member, then stop `cavalry run` with SIGTERM and \
                     start it again on the same log directory. Cut nothing of its log by command"
                        .to_string()
                } else {
                    format!(
                        "free space, or move the log directory with {}, start the driver \
                         again, then start the recording again; a recording is whole and \
                         replayable up to the stop position its `recording stopped` gave",
                        LOG_DIR_KEY.env
                    )
                }
            ),
            doc: if member {
                DOC_MEMBERS_DISK
            } else {
                DOC_RECORDING_COMMANDS
            },
        });
    }
    checks += 1;
    if let Some(invalid) = read_static(
        reader,
        "recording.invalidated",
        RECORDING_INVALIDATED,
        findings,
    ) && invalid > 0
    {
        let slots = log_dir
            .and_then(|log_dir| CatalogReader::open(log_dir).ok())
            .and_then(|catalog| {
                let slots = catalog.slots().ok()?;
                // A reader reports an invalid slot as `invalid` and reads nothing else
                // from it (spec/durable-log.md, "Descriptor"); that report names the slot.
                let mut named = Vec::new();
                for slot in 0..slots {
                    match catalog.get(i64::try_from(slot).ok()?) {
                        Err(error) if error.reason() == "invalid" => named.push(slot.to_string()),
                        Ok(Some(descriptor)) if descriptor.state() == SlotState::Invalid => {
                            named.push(slot.to_string());
                        }
                        _ => {}
                    }
                }
                Some(named)
            });
        let which = match slots {
            Some(named) if !named.is_empty() => format!("catalog slots {}", named.join(", ")),
            Some(_) => "no slot of the catalog reads as invalid now".to_string(),
            None => format!(
                "run doctor with {} or --log-dir set to the log directory to see which slots",
                LOG_DIR_KEY.env
            ),
        };
        findings.push(Finding {
            check: "recording-invalid",
            level: Level::Warn,
            message: format!(
                "{invalid} catalog slots were set to invalid when the driver opened the log \
                 directory, recordings their files cannot repair ({which}): check the disk, and \
                 {}; the slots are never reused",
                if member {
                    "put no older copy of a cluster member's log directory back, since the \
                     member would vote without entries it has acknowledged since: where the \
                     recording is of its log, the page says what to do"
                } else {
                    "restore the directory from a backup if the recording matters"
                }
            ),
            doc: if member {
                DOC_MEMBERS_RECORDING_GONE
            } else {
                DOC_DURABLE_LOG_DRIVER
            },
        });
    }
    if let Some(log_dir) = log_dir {
        checks += over_half_checks(
            dir,
            log_dir,
            filesystem_bytes(log_dir),
            &live_bytes,
            &member_log,
            findings,
        );
    }
    checks
}

/// The check of the `conductor.idle.strategy` key: busy-spin on a host with no isolated
/// CPU takes a core from the clients for a thread with little to do; backoff on a host
/// with isolated CPUs leaves the limit a publisher waits on to a sleep of up to 1 ms.
fn idle_strategy_check(value: i64, findings: &mut Vec<Finding>) {
    let isolated = isolated_cpus();
    match IdleStrategy::from_counter_value(value) {
        None => findings.push(Finding {
            check: "conductor-idle-strategy",
            level: Level::Warn,
            message: format!(
                "conductor.idle_strategy is {value}, which this doctor does not know: the driver \
                 is newer than doctor, or the counters file is corrupt; upgrade doctor to the \
                 driver's version"
            ),
            doc: IDLE_STRATEGY_KEY.anchor,
        }),
        Some(IdleStrategy::BusySpin) if isolated.is_none() => findings.push(Finding {
            check: "conductor-idle-strategy",
            level: Level::Warn,
            message: format!(
                "the conductor busy-spins and no CPU is isolated: it takes a whole core from the \
                 clients and the rest of the host for a thread with little to do; set {}=backoff, \
                 or isolate a core, pin the driver there and keep busy-spin",
                IDLE_STRATEGY_KEY.env
            ),
            doc: IDLE_STRATEGY_KEY.anchor,
        }),
        Some(strategy @ (IdleStrategy::Backoff | IdleStrategy::Yield)) => {
            if let Some(cpus) = isolated {
                findings.push(Finding {
                    check: "conductor-idle-strategy",
                    level: Level::Note,
                    message: format!(
                        "CPUs {cpus} are isolated and the conductor runs {}: pin the driver there \
                         and set {}=busy-spin, so that the limit a publisher waits on moves without \
                         a sleep of up to 1 ms",
                        strategy.name(),
                        IDLE_STRATEGY_KEY.env
                    ),
                    doc: IDLE_STRATEGY_KEY.anchor,
                });
            }
        }
        Some(IdleStrategy::BusySpin) => {}
    }
}

/// The isolated CPUs of a Linux host, as `/sys/devices/system/cpu/isolated` lists them,
/// or `None` when there are none or the host is not Linux.
fn isolated_cpus() -> Option<String> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    std::fs::read_to_string("/sys/devices/system/cpu/isolated")
        .ok()
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

/// What a driver directory is on.
#[derive(Debug, PartialEq, Eq)]
enum Backing {
    /// A filesystem in memory: one of [`MEMORY_FILESYSTEMS`].
    Memory,
    /// A filesystem that writes back to a device, with its type and mount point.
    Disk { fstype: String, mount: String },
    /// The host does not say: not Linux, or `/proc/self/mountinfo` cannot be read.
    Unknown,
}

/// The check of the `dir` key: a log buffer on a disk-backed filesystem goes through the
/// page cache, and write-back can stall the publisher writing it.
fn backing_check(dir: &Path, findings: &mut Vec<Finding>) -> usize {
    let canonical = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    match backing(&canonical) {
        Backing::Memory => {}
        Backing::Disk { fstype, mount } => findings.push(Finding {
            check: "driver-directory-backing",
            level: Level::Warn,
            message: format!(
                "the driver directory {} is on {fstype} at {mount}, not a filesystem in memory: \
                 a publisher's writes to a log buffer go through the page cache, and write-back \
                 can stall it; set {}=<a directory on a tmpfs, /dev/shm on most Linux hosts> for \
                 the driver and its clients, or mount a tmpfs there",
                dir.display(),
                DIR_KEY.env
            ),
            doc: DIR_KEY.anchor,
        }),
        Backing::Unknown => findings.push(Finding {
            check: "driver-directory-backing",
            level: Level::Note,
            message: format!(
                "whether {} is in memory cannot be read on this host: on macOS the directory \
                 is on disk, the best the default can do there; on Linux the default is a tmpfs, \
                 /dev/shm",
                dir.display()
            ),
            doc: DIR_KEY.anchor,
        }),
    }
    1
}

/// The bytes the log of one `cavalry:ipc` publication takes in the driver directory:
/// three terms of 64 MiB and the page of metadata (`spec/log-buffer.md`, "File").
fn ipc_log_bytes() -> u64 {
    3 * u64::from(IPC_TERM_LENGTH) + 4096
}

/// The directory whose filesystem a driver directory is on or will be on: `dir`
/// itself where it exists, and else the nearest directory above it that does, which
/// is where the driver will create it. A relative path's last parent is the working
/// directory, which it is relative to (`config.toml`, `dir`). `None` where no part
/// of the path exists.
fn nearest_existing(dir: &Path) -> Option<&Path> {
    dir.ancestors()
        .map(|path| {
            if path.as_os_str().is_empty() {
                Path::new(".")
            } else {
                path
            }
        })
        .find(|path| path.is_dir())
}

/// The check of the driver directory's room (ADR 0185): a filesystem with less free
/// than the log of one `cavalry:ipc` publication is where the driver refuses the next
/// one with error code 12, and one whose whole size is less, as a container's
/// `/dev/shm` of 64 MiB is, refuses every one. The refusal's message names this check,
/// which says so before the first refusal, and before a driver has run. Apart from
/// [`examine_in`] so a test can give it a filesystem. Two answers are no finding:
/// `None`, a filesystem that could not be read, and one that reports no size at all,
/// as a tmpfs with no size and a ramfs do, which the driver does not look at either
/// (ADR 0175).
fn room_check(dir: &Path, filesystem: Option<Filesystem>, findings: &mut Vec<Finding>) -> usize {
    let Some(filesystem) = filesystem else {
        return 1;
    };
    let log = ipc_log_bytes();
    if filesystem.total == 0 || filesystem.free >= log {
        return 1;
    }
    const MIB: u64 = 1024 * 1024;
    let needs = "the log of one cavalry:ipc publication takes 192 MiB and 4 KiB";
    let message = if filesystem.total < log {
        format!(
            "the filesystem under the driver directory {} is {} MiB in all, and {needs}: the \
             driver refuses every one with error code 12, and a cluster member's service asks \
             for one when it starts; where this is a container's /dev/shm, which Docker makes \
             64 MiB unless it is told otherwise, start the container with a larger one, \
             --shm-size=1g; or set {}=<a directory on a filesystem with room> for the driver \
             and its clients",
            dir.display(),
            filesystem.total / MIB,
            DIR_KEY.env
        )
    } else {
        format!(
            "the filesystem under the driver directory {} has {} MiB free of {} MiB, and \
             {needs}: the driver refuses the next one with error code 12 and counts it in \
             driver.log_create_failed; close publications that are not used, give the \
             filesystem room, or set {}=<a directory on a filesystem with room> for the \
             driver and its clients",
            dir.display(),
            filesystem.free / MIB,
            filesystem.total / MIB,
            DIR_KEY.env
        )
    };
    findings.push(Finding {
        check: "driver-directory-room",
        level: Level::Warn,
        message,
        doc: DOC_DIRECTORY_ROOM,
    });
    1
}

/// The check of the memory limit on the driver's control group (ADR 0185), for a
/// driver directory in memory: the pages of every shared file the driver creates
/// there count against the limit, and where it is less than the log of one
/// `cavalry:ipc` publication the kernel can kill a process of the group when the
/// driver creates one, which no refusal precedes. `limit` is the driver's pid and its
/// group's limit in bytes; `None`, a driver that is not seen, a directory that is not
/// in memory or a group with no limit, is no finding.
fn memory_limit_check(dir: &Path, limit: Option<(u32, u64)>, findings: &mut Vec<Finding>) -> usize {
    let Some((pid, limit)) = limit else {
        return 1;
    };
    if limit >= ipc_log_bytes() {
        return 1;
    }
    findings.push(Finding {
        check: "driver-memory-limit",
        level: Level::Warn,
        message: format!(
            "the control group of the driver at {} (pid {pid}) has a memory limit of {} MiB, \
             and the log of one cavalry:ipc publication takes 192 MiB and 4 KiB of it, the \
             directory being in memory: the kernel can kill a process of the group when the \
             driver creates one, and the driver refuses nothing first; raise the limit, \
             --memory with Docker, above what the driver's logs take together with the \
             group's processes",
            dir.display(),
            limit / (1024 * 1024)
        ),
        doc: DOC_DIRECTORY_ROOM,
    });
    1
}

/// The pid of the driver on `dir` and the memory limit of its control group, in
/// bytes, on Linux, for a directory in memory ([`limit_of_a_driver_in_memory`]).
/// The limit is read from the driver's group as doctor's own mount of the
/// hierarchy shows it ([`MemoryGroup`], [`memory_limit_under`]).
fn driver_memory_limit(dir: &Path) -> Option<(u32, u64)> {
    let canonical = dir.canonicalize().ok()?;
    limit_of_a_driver_in_memory(&backing(&canonical), driver_pid(dir), |pid| {
        let membership = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
        let own = std::fs::read_to_string("/proc/self/cgroup").ok()?;
        let (root, group, limit) = MemoryGroup::of(&membership)?.place();
        let (own_root, own, _) = MemoryGroup::of(&own)?.place();
        // Doctor reads the driver's group through its own mount of that hierarchy:
        // a driver whose memory controller is of the other version is not read.
        (root == own_root).then_some(())?;
        memory_limit_under(Path::new(root), own, group, limit)
    })
}

/// [`driver_memory_limit`] with what it reads given: what the directory is on, the
/// driver's pid, and the limit of a pid's group. `None` where the directory is on a
/// device, whose pages the kernel can write back and give up under pressure, or is
/// not known to be in memory; where no driver is seen ([`driver_pid`]); and where
/// its group has no limit that is read.
fn limit_of_a_driver_in_memory(
    backing: &Backing,
    pid: Option<u32>,
    limit_of: impl FnOnce(u32) -> Option<u64>,
) -> Option<(u32, u64)> {
    if *backing != Backing::Memory {
        return None;
    }
    let pid = pid?;
    Some((pid, limit_of(pid)?))
}

/// The pid of the driver on `dir`: the process that holds the lock a driver takes on
/// its directory for its life, read from `/proc/locks` ([`flock_holders`]). The
/// command ring's header holds a pid too, but of the driver's own pid namespace, and a
/// doctor in another would read some other process under it; a holder this lists is
/// of doctor's own namespace. `None` where none is listed: no driver, a driver in
/// another pid namespace, or a host that is not Linux.
fn driver_pid(dir: &Path) -> Option<u32> {
    flock_holders(dir).first().copied()
}

/// The control group that holds a process's memory limit, from the text of its
/// `/proc/<pid>/cgroup` (`cgroups(7)`).
#[derive(Debug, PartialEq, Eq)]
enum MemoryGroup<'a> {
    /// Control groups of version 2: the line `0::<path>`.
    Unified(&'a str),
    /// Version 1's memory controller: the line `<n>:<controllers>:<path>` whose
    /// controllers name `memory`.
    Legacy(&'a str),
}

impl<'a> MemoryGroup<'a> {
    /// A version 1 line that names `memory` wins: on a host with both versions the
    /// controller is where that line says. A path that does not begin at the root is
    /// not taken.
    fn of(membership: &'a str) -> Option<Self> {
        let rooted = |group: &'a str| Some(group.trim()).filter(|group| group.starts_with('/'));
        let legacy = membership.lines().find_map(|line| {
            let mut fields = line.splitn(3, ':');
            let (_, controllers, group) = (fields.next()?, fields.next()?, fields.next()?);
            controllers
                .split(',')
                .any(|controller| controller == "memory")
                .then_some(group)
        });
        if let Some(group) = legacy {
            return rooted(group).map(Self::Legacy);
        }
        membership
            .lines()
            .find_map(|line| line.strip_prefix("0::"))
            .and_then(rooted)
            .map(Self::Unified)
    }

    /// Where the group's limit is read: the directory the hierarchy is mounted at, the
    /// group's path under it, and the name of the file that holds the limit. Version
    /// 2 is mounted at `/sys/fs/cgroup` and a limit is `memory.max` (`cgroups(7)`).
    /// Version 1's memory controller is at `/sys/fs/cgroup/memory` by the convention
    /// of systemd and of the container runtimes, which the kernel does not fix, and a
    /// limit is `memory.limit_in_bytes`. A host with both versions whose memory
    /// controller is in version 2 mounts that elsewhere, and nothing is found there.
    fn place(&self) -> (&'static str, &'a str, &'static str) {
        match *self {
            Self::Unified(group) => ("/sys/fs/cgroup", group, "memory.max"),
            Self::Legacy(group) => ("/sys/fs/cgroup/memory", group, "memory.limit_in_bytes"),
        }
    }
}

/// The lowest limit of the control group `group` and of each group above it, each
/// read from its file `limit` under `root`, where doctor sees the hierarchy mounted:
/// a limit on a parent binds its children. `own` is doctor's own group, which says
/// what that mount shows.
///
/// Where `own` is a directory under `root`, the mount shows the hierarchy from its
/// top, as on a host and in a container with a control group namespace of its own,
/// where `own` is `/`: `group` is walked from the top. Where it is not, the mount
/// shows doctor's own group at its top, as in a container with no such namespace,
/// whose paths are the host's: only a `group` that is `own` or under it is there,
/// and it is walked from `own`. Any other is another container's, which this mount
/// does not show, and the answer is `None` and never doctor's own limit.
///
/// `None` also where no group on the way has a limit. The walk is as long as the
/// group's path is deep.
fn memory_limit_under(root: &Path, own: &str, group: &str, limit: &str) -> Option<u64> {
    // A group's name is one component: anything else is not a path under `root`.
    let parts = |path: &'_ str| -> Option<Vec<String>> {
        path.split('/')
            .filter(|part| !part.is_empty())
            .map(|part| (part != "." && part != "..").then(|| part.to_string()))
            .collect()
    };
    let (own, group) = (parts(own)?, parts(group)?);
    let from_the_top = own
        .iter()
        .fold(root.to_path_buf(), |path, part| path.join(part))
        .is_dir();
    let walked = if from_the_top {
        &group[..]
    } else {
        group.strip_prefix(&own[..])?
    };
    let mut lowest: Option<u64> = None;
    let mut lower = |path: &Path| {
        if let Some(found) = memory_limit_in(path, limit) {
            lowest = Some(lowest.map_or(found, |lowest| lowest.min(found)));
        }
    };
    // The top: a container's own limit where the mount shows its group there, and
    // on a host no file in version 2 and the number for no limit in version 1.
    lower(root);
    let mut path = root.to_path_buf();
    for part in walked {
        path.push(part);
        lower(&path);
    }
    lowest
}

/// A group's limit in bytes, from its file `limit`; `None` for version 2's `max`,
/// which is no limit, and for a file that is not there or does not hold a number.
/// Version 1 writes no limit as a number near 2^63, which is above any log's length.
fn memory_limit_in(group: &Path, limit: &str) -> Option<u64> {
    std::fs::read_to_string(group.join(limit))
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// The pids that hold a lock of `flock(2)` on `path`, from `/proc/locks` on Linux:
/// how doctor names the consensus module that holds a log directory without trying
/// the lock itself (ADR 0152). Elsewhere there is no such table, and none is named.
fn flock_holders(path: &Path) -> Vec<u32> {
    if !cfg!(target_os = "linux") {
        return Vec::new();
    }
    let (Ok(metadata), Ok(locks)) = (
        std::fs::metadata(path),
        std::fs::read_to_string("/proc/locks"),
    ) else {
        return Vec::new();
    };
    flock_holders_in(
        &locks,
        std::os::unix::fs::MetadataExt::dev(&metadata),
        std::os::unix::fs::MetadataExt::ino(&metadata),
    )
}

/// [`flock_holders`] from the text of `/proc/locks`, as `proc(5)` lays a line out: an
/// ordinal and a colon, the lock's kind, `FLOCK` for one of `flock(2)`, `ADVISORY`,
/// `READ` or `WRITE`, the holder's pid, then the file as its device's major and minor
/// numbers in hexadecimal and its inode in decimal, joined by colons, then the range.
/// A lock that waits for one is written after `->`, and holds nothing.
fn flock_holders_in(locks: &str, dev: u64, ino: u64) -> Vec<u32> {
    // The device number's encoding on Linux, as `makedev(3)` builds it.
    let major = ((dev >> 8) & 0xfff) | ((dev >> 32) & 0xffff_f000);
    let minor = (dev & 0xff) | ((dev >> 12) & 0xffff_ff00);
    let mut pids = Vec::new();
    for line in locks.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let [_, "FLOCK", _, _, pid, file, ..] = fields.as_slice() else {
            continue;
        };
        let mut parts = file.split(':');
        let (Some(file_major), Some(file_minor), Some(file_ino), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let same = u64::from_str_radix(file_major, 16) == Ok(major)
            && u64::from_str_radix(file_minor, 16) == Ok(minor)
            && file_ino.parse::<u64>() == Ok(ino);
        if same
            && let Ok(pid) = pid.parse::<u32>()
            && !pids.contains(&pid)
        {
            pids.push(pid);
        }
    }
    pids
}

/// What `path` is on, from `/proc/self/mountinfo` on Linux.
fn backing(path: &Path) -> Backing {
    if !cfg!(target_os = "linux") {
        return Backing::Unknown;
    }
    match std::fs::read_to_string("/proc/self/mountinfo") {
        Ok(mountinfo) => backing_from_mountinfo(path, &mountinfo),
        Err(_) => Backing::Unknown,
    }
}

/// The mount of the longest mount point that is `path` or a parent of it, as
/// `proc(5)` lays `mountinfo` out: mount point fifth, then the options, optional fields
/// to a `-`, then the filesystem type. A mount point's space, tab, newline and backslash
/// are octal escapes.
fn backing_from_mountinfo(path: &Path, mountinfo: &str) -> Backing {
    let path = path.to_string_lossy();
    let mut best: Option<(String, String)> = None;
    for line in mountinfo.lines() {
        let mut fields = line.split(' ');
        let Some(mount) = fields.nth(4).map(unescape_mount) else {
            continue;
        };
        let Some(fstype) = fields.skip_while(|field| *field != "-").nth(1) else {
            continue;
        };
        let under = mount == "/"
            || *path == *mount
            || path
                .strip_prefix(mount.as_str())
                .is_some_and(|rest| rest.starts_with('/'));
        if under && best.as_ref().is_none_or(|(m, _)| mount.len() > m.len()) {
            best = Some((mount, fstype.to_string()));
        }
    }
    match best {
        Some((_, fstype)) if MEMORY_FILESYSTEMS.contains(&fstype.as_str()) => Backing::Memory,
        Some((mount, fstype)) => Backing::Disk { fstype, mount },
        None => Backing::Unknown,
    }
}

/// `\040` and the other octal escapes of a mount point, decoded.
fn unescape_mount(field: &str) -> String {
    let bytes = field.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\'
            && i + 3 < bytes.len()
            && let Ok(code) = u8::from_str_radix(&field[i + 1..i + 4], 8)
        {
            out.push(code);
            i += 4;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The host, on Linux: transparent huge pages, the governor, isolated CPUs and
/// `/dev/shm`. Elsewhere there is nothing to read, and the check says so.
fn host_checks(findings: &mut Vec<Finding>) -> usize {
    if !cfg!(target_os = "linux") {
        return 0;
    }
    let mut checks = 0;
    let read = |path: &str| {
        std::fs::read_to_string(path)
            .ok()
            .map(|text| text.trim().to_string())
    };

    checks += 1;
    if let Some(thp) = read("/sys/kernel/mm/transparent_hugepage/enabled") {
        let setting = thp
            .split_whitespace()
            .find(|word| word.starts_with('['))
            .map_or(thp.clone(), |word| {
                word.trim_matches(['[', ']']).to_string()
            });
        // `madvise` is harmless: the driver never asks for huge pages, so only `always`
        // puts the kernel's compaction under its mappings.
        if setting == "always" {
            findings.push(Finding {
                check: "host-huge-pages",
                level: Level::Warn,
                message: format!(
                    "transparent huge pages are `{setting}`: the kernel may compact memory under \
                     the driver's mappings and stall a publisher; set them to madvise or never"
                ),
                doc: DOC_HOST,
            });
        }
    }

    checks += 1;
    if let Some(governor) = read("/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor")
        && governor != "performance"
    {
        findings.push(Finding {
            check: "host-governor",
            level: Level::Warn,
            message: format!(
                "the CPU governor is `{governor}`: cores clock down between messages and the \
                 tail grows; set it to performance"
            ),
            doc: DOC_HOST,
        });
    }

    checks += 1;
    if let Some(isolated) = isolated_cpus() {
        findings.push(Finding {
            check: "host-isolated-cpus",
            level: Level::Note,
            message: format!(
                "CPUs {isolated} are isolated: run the driver's threads there with the busy-spin \
                 idle strategy for the lowest tail"
            ),
            doc: DOC_HOST,
        });
    }

    checks += 1;
    if !Path::new("/dev/shm").is_dir() {
        findings.push(Finding {
            check: "host-shm",
            level: Level::Warn,
            message: "/dev/shm is missing: the driver's files go to the temporary directory, \
                      where write-back can stall a publisher; mount a tmpfs at /dev/shm"
                .to_string(),
            doc: DOC_DIRECTORY,
        });
    }
    checks
}

/// [`examine_with`] for a configuration, with the checks of the keys that name a
/// cluster: `cluster.members` and `cluster.member.id` set together, the members string
/// one the cluster protocol takes, the member id one of the string's, and every
/// endpoint of the string a name that resolves (`cluster-members`,
/// `cluster-member-id`; ADR 0060). Neither key set is no cluster and no finding. A
/// members string the protocol takes is also given to the checks of the driver's
/// member, so that `cluster-no-leader` names a quorum by its size and `cluster-joining`
/// names the endpoints of the path between the member and its leader.
pub fn examine_config(config: &Config) -> Report {
    let cluster = Cluster::of(config.cluster_members.as_deref());
    let mut report = examine_in(&config.dir, config.log_dir.as_deref(), cluster.as_ref());
    let mut findings = std::mem::take(&mut report.findings);
    let checks = report.checks
        + cluster_key_checks(
            config.cluster_members.as_deref(),
            config.cluster_member_id,
            &mut findings,
        );
    finish(&config.dir, findings, checks)
}

/// Where the driver records, from its own word (ADR 0234), and whether `log_dir`, which
/// doctor was told to read, is that directory: a command that is given another reads the
/// wrong recordings. A driver that closed says where it recorded, and nothing of where the
/// next one will, so only a running one's directory is compared. Returns how many checks
/// ran.
fn driver_log_check(
    reader: &CountersReader,
    log_dir: Option<&Path>,
    running: bool,
    findings: &mut Vec<Finding>,
) -> usize {
    let Some(driver) = DriverLog::read(reader) else {
        return 0;
    };
    let place = match &driver.path {
        Some(path) => path.display().to_string(),
        None => "a log directory whose path is too long for it to say, or not UTF-8".to_string(),
    };
    let (level, message) = match log_dir {
        Some(log_dir) if running && !driver.is(log_dir) => (
            Level::Warn,
            format!(
                "the driver records into {place}, and doctor was given {} by --log-dir, {} or \
                 the default: what this report says of a log directory is of that one, and \
                 `cavalry record` and `cavalry replay` refuse it. Unset {}, or name the \
                 driver's directory",
                log_dir.display(),
                LOG_DIR_KEY.env,
                LOG_DIR_KEY.env
            ),
        ),
        _ if running => (Level::Note, format!("the driver records into {place}")),
        _ => (
            Level::Note,
            format!("the last driver here recorded into {place}"),
        ),
    };
    findings.push(Finding {
        check: "log-directory-of-driver",
        level,
        message,
        doc: crate::driver_log::DOC,
    });
    1
}

/// The checks of the `cluster.members` and `cluster.member.id` keys: what `cavalry run`
/// would refuse or a member could not reach, said before the member is started. Returns
/// how many checks ran: none for a driver that is in no cluster.
fn cluster_key_checks(
    members: Option<&str>,
    member_id: Option<i32>,
    findings: &mut Vec<Finding>,
) -> usize {
    let (members, member_id) = match (members, member_id) {
        (None, None) => return 0,
        (Some(_), None) => {
            findings.push(Finding {
                check: "cluster-member-id",
                level: Level::Fail,
                message: format!(
                    "{} is set and {} is unset or -1, no member, so `cavalry run` cannot \
                     tell which member this host is and starts none: set {} to this host's \
                     id in the members string, or unset {} for a driver in no cluster",
                    MEMBERS_KEY.env, MEMBER_ID_KEY.env, MEMBER_ID_KEY.env, MEMBERS_KEY.env
                ),
                doc: MEMBER_ID_KEY.anchor,
            });
            return 2;
        }
        (None, Some(id)) => {
            findings.push(Finding {
                check: "cluster-members",
                level: Level::Fail,
                message: format!(
                    "{} is {id} and {} is not set, so there is no cluster for member {id} to \
                     be in: set {} to the cluster's members string, the same on every \
                     member, or unset {} for a driver in no cluster",
                    MEMBER_ID_KEY.env, MEMBERS_KEY.env, MEMBERS_KEY.env, MEMBER_ID_KEY.env
                ),
                doc: MEMBERS_KEY.anchor,
            });
            return 2;
        }
        (Some(members), Some(member_id)) => (members, member_id),
    };
    let mut parsed = [EMPTY_MEMBER; MAX_MEMBERS];
    let count = match parse_members(members.as_bytes(), &mut parsed, None) {
        Ok(count) => count,
        Err(error) => {
            findings.push(Finding {
                check: "cluster-members",
                level: Level::Fail,
                message: format!(
                    "{} is refused ({}): {error}; write each member as \
                     `id,ingress,consensus,log,catchup,archive`, an id from 0 and five \
                     `host:port` endpoints, members separated by `|`, and give every member \
                     the same string",
                    MEMBERS_KEY.env,
                    error.reason()
                ),
                doc: MEMBERS_KEY.anchor,
            });
            return 2;
        }
    };
    let parsed = parsed.get(..count).unwrap_or(&[]);
    if !parsed.iter().any(|member| member.id == member_id) {
        let ids: Vec<String> = parsed.iter().map(|member| member.id.to_string()).collect();
        findings.push(Finding {
            check: "cluster-member-id",
            level: Level::Fail,
            message: format!(
                "{} is {member_id}, which is not a member of {}, whose ids are {}: set it to \
                 this host's id in the string",
                MEMBER_ID_KEY.env,
                MEMBERS_KEY.env,
                ids.join(", ")
            ),
            doc: MEMBER_ID_KEY.anchor,
        });
    }
    // One lookup for each host name, however many endpoints name it: a lookup blocks,
    // and a name that does not resolve is one thing to correct. At most five endpoints
    // for each of `MAX_MEMBERS` members, so the list is bounded by the string.
    let mut hosts: Vec<NamedHost> = Vec::new();
    for member in parsed {
        for (name, endpoint) in [
            ("ingress", member.ingress),
            ("consensus", member.consensus),
            ("log", member.log),
            ("catchup", member.catchup),
            ("archive", member.archive),
        ] {
            let host = String::from_utf8_lossy(endpoint.host);
            match hosts.iter_mut().find(|known| known.host == host) {
                Some(known) => known.named_by.push((member.id, name)),
                None => hosts.push(NamedHost {
                    host: host.into_owned(),
                    port: endpoint.port,
                    named_by: vec![(member.id, name)],
                }),
            }
        }
    }
    for NamedHost {
        host,
        port,
        named_by,
    } in &hosts
    {
        let resolved = (host.as_str(), *port)
            .to_socket_addrs()
            .map(|mut addresses| addresses.next().is_some());
        if matches!(resolved, Ok(true)) {
            continue;
        }
        findings.push(Finding {
            check: "cluster-members",
            level: Level::Fail,
            message: format!(
                "the host name {host} resolves to no address on this host: it is the host \
                 of {} in {}, which no member can reach by that name; correct the host \
                 name in the string on every member, or make the name resolve",
                endpoints_named(named_by),
                MEMBERS_KEY.env
            ),
            doc: MEMBERS_KEY.anchor,
        });
    }
    2
}

/// One host name of the members string: the name, the port of the first endpoint that
/// names it, which a lookup takes with the name, and every endpoint that names it, by
/// its member and its part.
struct NamedHost {
    host: String,
    port: u16,
    named_by: Vec<(i32, &'static str)>,
}

/// The endpoints that name one host, as a finding says them: each member once, with its
/// endpoints in the order of the members string, such as `member 1's ingress and log
/// endpoints and member 2's archive endpoint`.
fn endpoints_named(named_by: &[(i32, &'static str)]) -> String {
    let mut members: Vec<(i32, Vec<&'static str>)> = Vec::new();
    for &(id, name) in named_by {
        match members.iter_mut().find(|(known, _)| *known == id) {
            Some((_, names)) => names.push(name),
            None => members.push((id, vec![name])),
        }
    }
    let said: Vec<String> = members
        .iter()
        .map(|(id, names)| {
            let word = if names.len() == 1 {
                "endpoint"
            } else {
                "endpoints"
            };
            format!("member {id}'s {} {word}", list_of(names))
        })
        .collect();
    let said: Vec<&str> = said.iter().map(String::as_str).collect();
    list_of(&said)
}

/// `a`, `a and b`, or `a, b and c`.
fn list_of(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => (*one).to_string(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

/// The clients that have gone and whose lock the driver has not taken for
/// [`GONE_CLIENT_SECONDS`], each with its file's name: the files
/// `clients/<client id>.gone` whose name is that old, by the time the file's entry
/// last changed, in order of client id. `now` is seconds since the Unix epoch.
fn gone_clients(dir: &Path, now: i64) -> Vec<(i64, String)> {
    use std::os::unix::fs::MetadataExt;
    let Ok(entries) = std::fs::read_dir(dir.join(CLIENT_LOCK_DIRECTORY)) else {
        return Vec::new();
    };
    let mut clients: Vec<(i64, String)> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            let client = cavalry_shm::client_lock::client_id(name, CLIENT_GONE_SUFFIX)?;
            let changed = entry.metadata().ok()?.ctime();
            (now.saturating_sub(changed) >= GONE_CLIENT_SECONDS).then(|| (client, name.to_owned()))
        })
        .collect();
    clients.sort_unstable();
    clients
}

fn finish(dir: &Path, mut findings: Vec<Finding>, checks: usize) -> Report {
    let rank = |level: Level| match level {
        Level::Fail => 0,
        Level::Warn => 1,
        Level::Note => 2,
    };
    findings.sort_by_key(|finding| rank(finding.level));
    Report {
        dir: dir.to_path_buf(),
        findings,
        checks,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cavalry_log::catalog::CatalogWriter;
    use cavalry_log::layout::{CatalogHeader, Recording};
    use cavalry_proto::cluster::PROTOCOL_VERSION;
    use cavalry_shm::command_ring::CommandRing;
    use cavalry_shm::counters::CountersFile;
    use cavalry_shm::counters::generated::{
        CLIENT_TIMED_OUT, DRIVER_PARKS_OVERDUE, IMAGE_TIMED_OUT, RECORDING_CUT_TO_SYNCED,
        RUN_MEMBER_GIVEN_UP, RUN_MEMBER_REFUSED,
    };

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(test: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("cavalry-doctor-{}-{test}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("the test directory");
            TestDir(path)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn finding<'a>(report: &'a Report, check: &str) -> &'a Finding {
        report
            .findings
            .iter()
            .find(|finding| finding.check == check)
            .unwrap_or_else(|| panic!("no finding {check} in {report}"))
    }

    /// ADR 0039's two `cavalry:udp` checks, from the counters file alone: a publication
    /// whose `sender.limit` is 0 is one no receiver answered, named with its endpoint's
    /// channel from the label's endpoint id; a send buffer below [`SNDBUF_LEAST`] is a
    /// host that lowered the default the driver leaves alone, and the finding names the
    /// sysctl of that default, not `wmem_max`, which does not move a buffer nobody asked
    /// for; a receive buffer below [`RCVBUF_EXPECTED`] is a host that capped the ask,
    /// and the finding names the cap; each half is exercised alone, with the other at
    /// its line, so that a message or a threshold of one half cannot pass for the
    /// other's; and every send endpoint is listed as a note. The figures below the line
    /// are below it on every platform, so the test reads the same on Linux and macOS,
    /// whose lines differ.
    #[test]
    fn a_udp_publication_no_receiver_answered_and_a_capped_socket_buffer_are_warnings() {
        let dir = TestDir::new("udp");
        let mut counters = CountersFile::create(&dir.0, 256).expect("counters");
        let ring = CommandRing::create(&dir.0, 4096).expect("ring");
        let _consumer = ring.consumer(Duration::from_secs(10)).expect("consumer");
        let endpoint_id = 9i64;
        let channel = "cavalry:udp?endpoint=10.0.0.2:40123";
        let endpoint_key = endpoint_id.to_le_bytes();
        let status = counters
            .allocate(
                CHANNEL_STATUS,
                &endpoint_key,
                &format!("channel.status {channel}"),
            )
            .expect("room");
        status.set(1);
        let sndbuf = counters
            .allocate(
                CHANNEL_SOCKET_SNDBUF,
                &endpoint_key,
                &format!("channel.socket_sndbuf {channel}"),
            )
            .expect("room");
        // Below one datagram of the MTU, so below the line on every platform.
        sndbuf.set(1024);
        let rcvbuf = counters
            .allocate(
                CHANNEL_SOCKET_RCVBUF,
                &endpoint_key,
                &format!("channel.socket_rcvbuf {channel}"),
            )
            .expect("room");
        rcvbuf.set(RCVBUF_EXPECTED);
        let publications = counters
            .allocate(
                CHANNEL_PUBLICATIONS,
                &endpoint_key,
                &format!("channel.publications {channel}"),
            )
            .expect("room");
        publications.set(1);
        let mut key = [0u8; 16];
        key[..8].copy_from_slice(&7i64.to_le_bytes());
        key[8..12].copy_from_slice(&5i32.to_le_bytes());
        key[12..].copy_from_slice(&1001i32.to_le_bytes());
        let limit = counters
            .allocate(SENDER_LIMIT, &key, "sender.limit 7 5 1001 9")
            .expect("room");
        limit.set(0);
        let buffer_findings = |report: &Report| -> Vec<String> {
            report
                .findings
                .iter()
                .filter(|f| f.check == "udp-socket-buffers")
                .inspect(|f| assert_eq!(f.level, Level::Warn))
                .inspect(|f| assert_eq!(f.doc, cavalry_proto::doc_url!("reference/udp", "values")))
                .map(|f| f.message.clone())
                .collect()
        };
        let reopen = format!("wait the {} s linger", LINGER.as_secs());

        // No receiver answered, and the send buffer is below the line: two warnings.
        let report = examine(&dir.0);
        let found = finding(&report, "udp-publication-not-connected");
        assert_eq!(found.level, Level::Warn);
        assert!(found.message.contains("stream 1001"), "{}", found.message);
        assert!(found.message.contains(channel), "{}", found.message);
        assert_eq!(
            found.doc,
            cavalry_proto::doc_url!("reference/udp", "the-sender")
        );
        let buffers = buffer_findings(&report);
        assert_eq!(buffers.len(), 1, "{report}");
        let message = &buffers[0];
        assert!(message.contains("send buffer is 1024 bytes"), "{message}");
        assert!(
            message.contains(&format!("below the {SNDBUF_LEAST} ")),
            "{message}"
        );
        assert!(message.contains(SNDBUF_REMEDY), "{message}");
        assert!(message.contains(&reopen), "{message}");
        assert!(
            !message.contains("wmem_max with"),
            "wmem_max moves nothing: {message}"
        );
        let note = finding(&report, "udp-endpoint");
        assert_eq!(note.level, Level::Note);
        assert!(note.message.contains("active"), "{}", note.message);
        assert!(note.message.contains("1 publication"), "{}", note.message);
        assert!(report.ok(), "warnings do not fail: {report}");

        // The send buffer is Linux's default, and the receive buffer reads back one
        // byte below what a host that granted the ask reads back: the receive half
        // alone, naming the cap.
        sndbuf.set(212_992);
        rcvbuf.set(RCVBUF_EXPECTED - 1);
        let report = examine(&dir.0);
        let buffers = buffer_findings(&report);
        assert_eq!(buffers.len(), 1, "{report}");
        let message = &buffers[0];
        assert!(
            message.contains(&format!(
                "receive buffer reads back {} bytes",
                RCVBUF_EXPECTED - 1
            )),
            "{message}"
        );
        assert!(
            message.contains(&format!("below the {RCVBUF_EXPECTED} ")),
            "{message}"
        );
        assert!(
            message.contains(&format!("the {SOCKET_RCVBUF_LENGTH} asked")),
            "{message}"
        );
        assert!(message.contains(RCVBUF_REMEDY), "{message}");
        assert!(message.contains(&reopen), "{message}");
        assert!(!message.contains("send buffer"), "{message}");

        // A receiver answered and the host gave both buffers: the note alone remains.
        limit.store_release(131_072);
        rcvbuf.set(RCVBUF_EXPECTED);
        let report = examine(&dir.0);
        assert!(
            !report.findings.iter().any(|f| {
                f.check == "udp-publication-not-connected" || f.check == "udp-socket-buffers"
            }),
            "{report}"
        );
        assert!(report.findings.iter().any(|f| f.check == "udp-endpoint"));
    }

    /// ADR 0098's readings of a publication no receiver has answered, from the counters
    /// file alone. Its channel names `ssc=true`, which a `sender.bytes_unsent` of its
    /// own says, and its stream has a live recording: connected by the recording, a
    /// note that gives the bytes passed unsent, and no warning. The key and no
    /// recording: the warning, saying that a recording would connect it. A recording
    /// and no key: the warning, naming the key.
    #[test]
    fn a_publication_connected_by_its_recording_alone_is_a_note_and_the_warning_names_ssc() {
        let dir = TestDir::new("udp-ssc");
        let mut counters = CountersFile::create(&dir.0, 256).expect("counters");
        let ring = CommandRing::create(&dir.0, 4096).expect("ring");
        let _consumer = ring.consumer(Duration::from_secs(10)).expect("consumer");
        let channel = "cavalry:udp?control=10.0.0.1:40456|control-mode=manual";
        let endpoint_key = 9i64.to_le_bytes();
        counters
            .allocate(
                CHANNEL_STATUS,
                &endpoint_key,
                &format!("channel.status {channel}"),
            )
            .expect("room")
            .set(1);
        counters
            .allocate(
                CHANNEL_DESTINATIONS,
                &endpoint_key,
                &format!("channel.destinations {channel}"),
            )
            .expect("room")
            .set(2);
        let mut key = [0u8; 16];
        key[..8].copy_from_slice(&7i64.to_le_bytes());
        key[8..12].copy_from_slice(&5i32.to_le_bytes());
        key[12..].copy_from_slice(&1001i32.to_le_bytes());
        counters
            .allocate(SENDER_LIMIT, &key, "sender.limit 7 5 1001 9")
            .expect("room")
            .set(0);
        let warning = |report: &Report| -> Option<String> {
            report
                .findings
                .iter()
                .find(|finding| finding.check == "udp-publication-not-connected")
                .map(|finding| finding.message.clone())
        };

        // Neither the key nor a recording: the warning as it was, with no word of ssc.
        let plain = warning(&examine(&dir.0)).expect("the warning");
        assert!(!plain.contains("ssc"), "{plain}");

        // A recording and no key: the warning names the key.
        let recording = counters
            .allocate(
                RECORDING_POSITION,
                &3i64.to_le_bytes(),
                "recording.position 3 5 1001",
            )
            .expect("room");
        let recorded = warning(&examine(&dir.0)).expect("the warning");
        assert!(
            recorded.ends_with(
                "; recording 3 records the stream: if it should take messages with no \
                 receiver, name ssc=true on the publication's channel"
            ),
            "{recorded}"
        );

        // The key and the recording: connected by it, a note and no warning.
        let unsent = counters
            .allocate(SENDER_BYTES_UNSENT, &key, "sender.bytes_unsent 7 5 1001 9")
            .expect("room");
        unsent.set(64_000);
        let report = examine(&dir.0);
        assert_eq!(warning(&report), None, "{report}");
        let note = finding(&report, "udp-publication-recorded-alone");
        assert_eq!(note.level, Level::Note);
        assert!(
            note.message.starts_with(
                "publication 7 on stream 1001 (session 5) names ssc=true and is connected \
                 by recording 3 alone: no receiver has answered on the control channel \
                 cavalry:udp?control=10.0.0.1:40456|control-mode=manual, 2 destination(s), \
                 its sender has passed 64000 bytes without sending them"
            ),
            "{}",
            note.message
        );
        // The recording connects it until its stop is asked, which no counter marks:
        // the note says so and claims no more (`spec/udp.md`, "The sender").
        assert!(
            note.message.contains(
                "if a stop of recording 3 has been asked, the publication is not connected"
            ),
            "{}",
            note.message
        );

        // A receiver that could not join it: the warning that names term-length, and
        // no note (ADR 0099).
        let joins_refused = counters
            .allocate(
                SENDER_JOINS_REFUSED,
                &key,
                "sender.joins_refused 7 5 1001 9",
            )
            .expect("room");
        joins_refused.add(3);
        let report = examine(&dir.0);
        let refused = finding(&report, "udp-publication-join-refused");
        assert_eq!(refused.level, Level::Warn);
        assert!(
            refused.message.starts_with(
                "publication 7 on stream 1001 (session 5) names ssc=true and is alone \
                 with recording 3, and 3 status message(s) of a receiver that would join \
                 it on cavalry:udp?control=10.0.0.1:40456|control-mode=manual named a \
                 position more than a term behind its sender"
            ),
            "{}",
            refused.message
        );
        assert!(
            refused.message.contains("name a longer term-length"),
            "{}",
            refused.message
        );
        assert!(
            !report
                .findings
                .iter()
                .any(|finding| finding.check == "udp-publication-recorded-alone"),
            "{report}"
        );
        counters.free(joins_refused.id(), 0).expect("freed");

        // The key and no recording: the warning, saying what would connect it.
        counters.free(recording.id(), 0).expect("freed");
        let report = examine(&dir.0);
        assert!(
            !report
                .findings
                .iter()
                .any(|finding| finding.check == "udp-publication-recorded-alone"),
            "{report}"
        );
        let keyed = warning(&report).expect("the warning");
        assert!(
            keyed.contains(
                "; its channel names ssc=true, so a live recording of stream 1001 would \
                 connect it"
            ),
            "{keyed}"
        );
    }

    /// ADR 0053's checks from the counters file alone: a control channel with no
    /// destination is told apart in the not-connected warning, a `min` publication
    /// with fewer receivers answering than its endpoint has destinations warns naming
    /// both counts, a dropped receiver and a full table warn from their static
    /// counters, and the endpoint's note counts its destinations.
    #[test]
    fn a_control_channel_without_destinations_and_a_min_publication_short_of_receivers_warn() {
        let dir = TestDir::new("udp-mdc");
        let mut counters = CountersFile::create(&dir.0, 256).expect("counters");
        let ring = CommandRing::create(&dir.0, 4096).expect("ring");
        let _consumer = ring.consumer(Duration::from_secs(10)).expect("consumer");
        let endpoint_id = 9i64;
        let channel = "cavalry:udp?control=10.0.0.1:40456|control-mode=manual";
        let endpoint_key = endpoint_id.to_le_bytes();
        let status = counters
            .allocate(
                CHANNEL_STATUS,
                &endpoint_key,
                &format!("channel.status {channel}"),
            )
            .expect("room");
        status.set(1);
        let sndbuf = counters
            .allocate(
                CHANNEL_SOCKET_SNDBUF,
                &endpoint_key,
                &format!("channel.socket_sndbuf {channel}"),
            )
            .expect("room");
        sndbuf.set(212_992);
        let rcvbuf = counters
            .allocate(
                CHANNEL_SOCKET_RCVBUF,
                &endpoint_key,
                &format!("channel.socket_rcvbuf {channel}"),
            )
            .expect("room");
        rcvbuf.set(RCVBUF_EXPECTED);
        let publications = counters
            .allocate(
                CHANNEL_PUBLICATIONS,
                &endpoint_key,
                &format!("channel.publications {channel}"),
            )
            .expect("room");
        publications.set(1);
        let destinations = counters
            .allocate(
                CHANNEL_DESTINATIONS,
                &endpoint_key,
                &format!("channel.destinations {channel}"),
            )
            .expect("room");
        destinations.set(0);
        let mut key = [0u8; 16];
        key[..8].copy_from_slice(&7i64.to_le_bytes());
        key[8..12].copy_from_slice(&5i32.to_le_bytes());
        key[12..].copy_from_slice(&1001i32.to_le_bytes());
        let limit = counters
            .allocate(SENDER_LIMIT, &key, "sender.limit 7 5 1001 9")
            .expect("room");
        limit.set(0);
        let receivers = counters
            .allocate(
                SENDER_FLOW_CONTROL_RECEIVERS,
                &key,
                "sender.flow_control_receivers 7 5 1001 9 fc=min",
            )
            .expect("room");
        receivers.set(0);

        // No destination: the not-connected warning says to add one.
        let report = examine(&dir.0);
        let found = finding(&report, "udp-publication-not-connected");
        assert_eq!(found.level, Level::Warn);
        assert!(
            found.message.contains("has no destination"),
            "{}",
            found.message
        );
        assert!(
            found.message.contains("add destination"),
            "{}",
            found.message
        );
        assert!(
            !report
                .findings
                .iter()
                .any(|f| f.check == "udp-flow-control-receivers"),
            "{report}"
        );
        let note = finding(&report, "udp-endpoint");
        assert!(
            note.message.contains("0 destination(s)"),
            "{}",
            note.message
        );

        // Two destinations and one receiver answering, the publication connected: the
        // min warning names both counts.
        destinations.set(2);
        limit.store_release(131_072);
        receivers.set(1);
        let report = examine(&dir.0);
        assert!(
            !report
                .findings
                .iter()
                .any(|f| f.check == "udp-publication-not-connected"),
            "{report}"
        );
        let found = finding(&report, "udp-flow-control-receivers");
        assert_eq!(found.level, Level::Warn);
        assert!(
            found.message.contains("2 destination(s)"),
            "{}",
            found.message
        );
        assert!(found.message.contains("1 answer"), "{}", found.message);
        assert_eq!(
            found.doc,
            cavalry_proto::doc_url!("reference/udp", "the-sender")
        );
        let note = finding(&report, "udp-endpoint");
        assert!(
            note.message.contains("2 destination(s)"),
            "{}",
            note.message
        );

        // Both answer: no warning; the static counters warn on their own.
        receivers.set(2);
        counters
            .counter(SENDER_FLOW_CONTROL_RECEIVERS_TIMED_OUT.record())
            .expect("static")
            .increment();
        counters
            .counter(SENDER_FLOW_CONTROL_RECEIVERS_FULL.record())
            .expect("static")
            .add(3);
        let report = examine(&dir.0);
        assert!(
            !report
                .findings
                .iter()
                .any(|f| f.check == "udp-flow-control-receivers"),
            "{report}"
        );
        let found = finding(&report, "udp-flow-control-receiver-timed-out");
        assert_eq!(found.level, Level::Warn);
        assert!(found.message.contains("is 1"), "{}", found.message);
        let found = finding(&report, "udp-flow-control-receivers-full");
        assert_eq!(found.level, Level::Warn);
        assert!(found.message.contains("is 3"), "{}", found.message);
        assert!(report.ok(), "warnings do not fail: {report}");
    }

    /// A control channel's send endpoint in `counters` as the conductor allocates one:
    /// active, its buffers, one publication and `destinations` destinations.
    fn control_endpoint(counters: &mut CountersFile, endpoint_id: i64, destinations: i64) {
        let channel = "cavalry:udp?control=10.0.0.1:40456|control-mode=manual";
        let key = endpoint_id.to_le_bytes();
        for (id, name, value) in [
            (CHANNEL_STATUS, "channel.status", 1),
            (CHANNEL_SOCKET_SNDBUF, "channel.socket_sndbuf", 212_992),
            (
                CHANNEL_SOCKET_RCVBUF,
                "channel.socket_rcvbuf",
                RCVBUF_EXPECTED,
            ),
            (CHANNEL_PUBLICATIONS, "channel.publications", 1),
            (CHANNEL_DESTINATIONS, "channel.destinations", destinations),
        ] {
            counters
                .allocate(id, &key, &format!("{name} {channel}"))
                .expect("room")
                .set(value);
        }
    }

    /// A publication's `sender.limit` and `sender.flow_control_receivers` on stream
    /// 1001, session 5, labelled as the conductor labels them, `strategy` last.
    fn sender_gauges(
        counters: &mut CountersFile,
        correlation_id: i64,
        endpoint_id: i64,
        strategy: &str,
        (limit, receivers): (i64, i64),
    ) {
        let mut key = [0u8; 16];
        key[..8].copy_from_slice(&correlation_id.to_le_bytes());
        key[8..12].copy_from_slice(&5i32.to_le_bytes());
        key[12..].copy_from_slice(&1001i32.to_le_bytes());
        counters
            .allocate(
                SENDER_LIMIT,
                &key,
                &format!("sender.limit {correlation_id} 5 1001 {endpoint_id}"),
            )
            .expect("room")
            .set(limit);
        counters
            .allocate(
                SENDER_FLOW_CONTROL_RECEIVERS,
                &key,
                &format!(
                    "sender.flow_control_receivers {correlation_id} 5 1001 {endpoint_id} \
                     {strategy}"
                ),
            )
            .expect("room")
            .set(receivers);
    }

    /// A `max` publication keeps no table, and the sender holds its
    /// `sender.flow_control_receivers` at 0 (ADR 0053): `doctor` reads the strategy
    /// from the gauge's label, so a `max` publication on a control channel with two
    /// destinations, connected, gets no `udp-flow-control-receivers` warning, and a
    /// `min` one beside it with one receiver answering gets the one warning.
    #[test]
    fn a_max_publication_on_a_control_channel_is_not_read_as_short_of_receivers() {
        let dir = TestDir::new("udp-mdc-max");
        let mut counters = CountersFile::create(&dir.0, 256).expect("counters");
        let ring = CommandRing::create(&dir.0, 4096).expect("ring");
        let _consumer = ring.consumer(Duration::from_secs(10)).expect("consumer");
        control_endpoint(&mut counters, 9, 2);
        sender_gauges(&mut counters, 7, 9, "fc=max", (131_072, 0));
        let report = examine(&dir.0);
        for check in [
            "udp-flow-control-receivers",
            "udp-publication-not-connected",
        ] {
            assert!(
                !report.findings.iter().any(|f| f.check == check),
                "{check}: {report}"
            );
        }
        sender_gauges(&mut counters, 8, 9, "fc=min", (131_072, 1));
        let report = examine(&dir.0);
        let found: Vec<&Finding> = report
            .findings
            .iter()
            .filter(|f| f.check == "udp-flow-control-receivers")
            .collect();
        assert_eq!(found.len(), 1, "{report}");
        assert!(
            found[0].message.contains("publication 8 on stream"),
            "{}",
            found[0].message
        );
    }

    /// A `min` publication on a control channel during the linger after a clean close
    /// (ADR 0056), its counters as the driver's
    /// `a_clean_close_of_a_min_publication_counts_no_receiver_timed_out` reads them
    /// before the linger ends: both destinations' receivers ended their streams and
    /// stay in the table, so the gauge reads the endpoint's 2 destinations, the limit
    /// is above 0 and nothing timed out, and `doctor` gives no `udp-` warning. A live
    /// `min` publication beside it with one of the two answering still warns, and the
    /// warning names it alone.
    #[test]
    fn a_min_publication_lingering_after_a_clean_close_leaves_doctor_with_no_warning() {
        let dir = TestDir::new("udp-mdc-min-linger");
        let mut counters = CountersFile::create(&dir.0, 256).expect("counters");
        let ring = CommandRing::create(&dir.0, 4096).expect("ring");
        let _consumer = ring.consumer(Duration::from_secs(10)).expect("consumer");
        control_endpoint(&mut counters, 9, 2);
        sender_gauges(&mut counters, 8, 9, "fc=min", (131_072, 2));
        // The udp checks: the test's directory may be on a disk, which another warns of.
        let report = examine(&dir.0);
        let warnings: Vec<&Finding> = report
            .findings
            .iter()
            .filter(|f| f.level == Level::Warn && f.check.starts_with("udp-"))
            .collect();
        assert!(warnings.is_empty(), "{report}");
        sender_gauges(&mut counters, 10, 9, "fc=min", (131_072, 1));
        let report = examine(&dir.0);
        let found: Vec<&Finding> = report
            .findings
            .iter()
            .filter(|f| f.check == "udp-flow-control-receivers")
            .collect();
        assert_eq!(found.len(), 1, "{report}");
        assert!(
            found[0].message.contains("publication 10 on stream"),
            "{}",
            found[0].message
        );
        assert!(
            found[0].message.contains("1 answer"),
            "{}",
            found[0].message
        );
    }

    /// A clean close of a `min` publication on a control channel (ADR 0054, ADR 0056):
    /// its receiver ended its stream, so the sender kept it in the table uncounted
    /// until the linger ended, and the close then freed the publication's counters.
    /// What the close leaves, the endpoint open for a `max` publication beside it to
    /// its one destination and both static counters at 0, gives `doctor` no warning.
    #[test]
    fn a_clean_close_of_a_min_publication_leaves_doctor_with_no_warning() {
        let dir = TestDir::new("udp-mdc-min-close");
        let mut counters = CountersFile::create(&dir.0, 256).expect("counters");
        let ring = CommandRing::create(&dir.0, 4096).expect("ring");
        let _consumer = ring.consumer(Duration::from_secs(10)).expect("consumer");
        control_endpoint(&mut counters, 9, 1);
        sender_gauges(&mut counters, 8, 9, "fc=max", (131_072, 0));
        // The udp checks: the test's directory may be on a disk, which another warns of.
        let report = examine(&dir.0);
        let warnings: Vec<&Finding> = report
            .findings
            .iter()
            .filter(|f| f.level == Level::Warn && f.check.starts_with("udp-"))
            .collect();
        assert!(warnings.is_empty(), "{report}");
        // The counter the sweep used to raise on that close: now it means a timeout,
        // and the finding says so.
        counters
            .counter(SENDER_FLOW_CONTROL_RECEIVERS_TIMED_OUT.record())
            .expect("static")
            .increment();
        let report = examine(&dir.0);
        let found = finding(&report, "udp-flow-control-receiver-timed-out");
        assert!(
            found
                .message
                .contains("a receiver whose stream ended is not counted"),
            "{}",
            found.message
        );
        assert!(
            !found.message.contains("or ended its stream"),
            "{}",
            found.message
        );
    }

    /// ADR 0042's two `cavalry:udp` checks for the receiving side, from the counters
    /// file alone: a receive endpoint, one with images and no publication, that is
    /// active with no image is a subscription waiting for a setup frame that has not
    /// come; an image whose high-water mark is past its rebuild position is loss on the
    /// wire, named with the gap's bytes; neither fires once the image is there and
    /// whole. The receive endpoint's note says what it is and the capped receive buffer
    /// names the receive endpoint's cost.
    #[test]
    fn a_receive_endpoint_with_no_image_and_an_image_with_a_gap_are_warnings() {
        let dir = TestDir::new("udp-receive");
        let mut counters = CountersFile::create(&dir.0, 256).expect("counters");
        let ring = CommandRing::create(&dir.0, 4096).expect("ring");
        let _consumer = ring.consumer(Duration::from_secs(10)).expect("consumer");
        let endpoint_id = 11i64;
        let channel = "cavalry:udp?endpoint=0.0.0.0:40123";
        let endpoint_key = endpoint_id.to_le_bytes();
        let allocate = |counters: &mut CountersFile, id, name: &str| {
            counters
                .allocate(id, &endpoint_key, &format!("{name} {channel}"))
                .expect("room")
        };
        let status = allocate(&mut counters, CHANNEL_STATUS, "channel.status");
        status.set(1);
        let sndbuf = allocate(
            &mut counters,
            CHANNEL_SOCKET_SNDBUF,
            "channel.socket_sndbuf",
        );
        sndbuf.set(1024);
        let rcvbuf = allocate(
            &mut counters,
            CHANNEL_SOCKET_RCVBUF,
            "channel.socket_rcvbuf",
        );
        rcvbuf.set(RCVBUF_EXPECTED - 1);
        let publications = allocate(&mut counters, CHANNEL_PUBLICATIONS, "channel.publications");
        publications.set(0);
        let images = allocate(&mut counters, CHANNEL_IMAGES, "channel.images");
        images.set(0);

        // No image yet: the warning names the endpoint; the capped receive buffer names
        // the receive endpoint's cost; the send buffer, which a receive endpoint never
        // uses, raises nothing; the note says receive endpoint.
        let report = examine(&dir.0);
        let found = finding(&report, "udp-subscription-no-image");
        assert_eq!(found.level, Level::Warn);
        assert!(found.message.contains(channel), "{}", found.message);
        assert!(found.message.contains("setup frame"), "{}", found.message);
        assert_eq!(
            found.doc,
            cavalry_proto::doc_url!("reference/udp", "the-receiver")
        );
        let buffers: Vec<&Finding> = report
            .findings
            .iter()
            .filter(|f| f.check == "udp-socket-buffers")
            .collect();
        assert_eq!(buffers.len(), 1, "{report}");
        assert!(
            buffers[0].message.starts_with("receive endpoint"),
            "{}",
            buffers[0].message
        );
        assert!(
            buffers[0].message.contains("data datagrams dropped"),
            "{}",
            buffers[0].message
        );
        assert!(
            found
                .message
                .contains("image.created 0 and image.ended 0 are driver-wide"),
            "{}",
            found.message
        );
        assert!(
            found.message.contains("still apply to this endpoint"),
            "{}",
            found.message
        );
        let note = finding(&report, "udp-endpoint");
        assert!(
            note.message.starts_with("receive endpoint"),
            "{}",
            note.message
        );
        assert!(note.message.contains("0 image(s)"), "{}", note.message);
        assert!(
            !report.findings.iter().any(|f| f.check == "udp-image-loss"),
            "{report}"
        );

        // A stream that came and ended on a receive endpoint of this driver, this one
        // or another: the two counts are driver-wide, so the finding prints them, says
        // the file does not name the endpoint, and keeps the checks for a stream that
        // never came.
        let created = counters
            .counter(IMAGE_CREATED.record())
            .expect("a static counter");
        let ended = counters
            .counter(IMAGE_ENDED.record())
            .expect("a static counter");
        created.set(1);
        ended.set(1);
        let report = examine(&dir.0);
        let found = finding(&report, "udp-subscription-no-image");
        assert_eq!(found.level, Level::Warn);
        assert!(
            found
                .message
                .contains("image.created 1 and image.ended 1 are driver-wide"),
            "{}",
            found.message
        );
        assert!(
            found
                .message
                .contains("which one the counters file does not say"),
            "{}",
            found.message
        );
        assert!(
            found.message.contains("still apply to this endpoint"),
            "{}",
            found.message
        );
        assert!(found.message.contains("setup frame"), "{}", found.message);

        // An image with a gap: its high-water mark past its rebuild position.
        images.set(1);
        rcvbuf.set(RCVBUF_EXPECTED);
        let mut key = [0u8; 16];
        key[..8].copy_from_slice(&42i64.to_le_bytes());
        key[8..12].copy_from_slice(&5i32.to_le_bytes());
        key[12..].copy_from_slice(&1001i32.to_le_bytes());
        let hwm = counters
            .allocate(IMAGE_HWM_POSITION, &key, "image.hwm_position 42 5 1001")
            .expect("room");
        let rebuild = counters
            .allocate(
                IMAGE_REBUILD_POSITION,
                &key,
                "image.rebuild_position 42 5 1001",
            )
            .expect("room");
        hwm.set(8192);
        rebuild.set(4096);
        let report = examine(&dir.0);
        assert!(
            !report
                .findings
                .iter()
                .any(|f| f.check == "udp-subscription-no-image"),
            "{report}"
        );
        let found = finding(&report, "udp-image-loss");
        assert_eq!(found.level, Level::Warn);
        assert!(
            found
                .message
                .contains("image 42 on stream 1001 (session 5)"),
            "{}",
            found.message
        );
        assert!(
            found.message.contains("4096 bytes past"),
            "{}",
            found.message
        );
        assert_eq!(
            found.doc,
            cavalry_proto::doc_url!("reference/udp", "the-receiver")
        );
        assert!(report.ok(), "warnings do not fail: {report}");

        // The gap mended: nothing but the note.
        rebuild.set(8192);
        let report = examine(&dir.0);
        assert!(
            !report.findings.iter().any(|f| {
                f.check == "udp-image-loss"
                    || f.check == "udp-subscription-no-image"
                    || f.check == "udp-socket-buffers"
            }),
            "{report}"
        );
        assert!(
            finding(&report, "udp-endpoint")
                .message
                .contains("1 image(s)")
        );

        // Closing with nothing on it, a send endpoint after its last linger or a
        // receive endpoint after its last image: the note calls it an endpoint, and
        // no warning fires for it.
        status.set(2);
        images.set(0);
        let report = examine(&dir.0);
        let note = finding(&report, "udp-endpoint");
        assert!(note.message.starts_with("endpoint "), "{}", note.message);
        assert!(
            !report
                .findings
                .iter()
                .any(|f| f.check == "udp-subscription-no-image"),
            "{report}"
        );
    }

    #[test]
    fn no_directory_is_one_failure_that_says_cavalry_run() {
        let dir = std::env::temp_dir().join(format!("cavalry-doctor-none-{}", std::process::id()));
        let report = examine(&dir);
        assert!(!report.ok());
        assert_eq!(report.exit_code(), 1);
        let found = finding(&report, "driver-directory");
        assert_eq!(found.level, Level::Fail);
        assert!(found.message.contains(&format!(
            "`cavalry run --dir {} --log-dir <its log directory>`",
            dir.display()
        )));
        assert_eq!(found.doc, DOC_START_AGAIN);
    }

    #[test]
    fn a_closed_and_a_stopped_driver_are_told_apart() {
        let dir = TestDir::new("stopped");
        let counters = CountersFile::create(&dir.0, 256).expect("counters");
        let ring = CommandRing::create(&dir.0, 4096).expect("ring");
        let consumer = ring.consumer(Duration::from_secs(10)).expect("consumer");

        let report = examine(&dir.0);
        assert!(report.ok(), "{report}");
        assert_eq!(finding(&report, "driver-heartbeat").level, Level::Note);

        consumer.store_heartbeat(now_nanos() - 11_000_000_000);
        let report = examine(&dir.0);
        let found = finding(&report, "driver-heartbeat");
        assert_eq!(found.level, Level::Fail);
        assert!(
            found.message.contains("stopped without closing"),
            "{}",
            found.message
        );

        consumer.close();
        let report = examine(&dir.0);
        let found = finding(&report, "driver-heartbeat");
        assert_eq!(found.level, Level::Fail);
        assert!(found.message.contains("closed"), "{}", found.message);
        drop(counters);
    }

    /// The `log.dir` key's check: a directory not yet created is a note; one that exists
    /// is judged by its backing, in memory a warning, a disk nothing, unreadable a note.
    #[test]
    fn a_missing_log_directory_is_a_note_and_an_existing_one_is_judged_by_its_backing() {
        let dir = TestDir::new("log-dir");
        let missing = dir.0.join("log-missing");
        let report = examine_with(&dir.0, Some(&missing));
        let found = finding(&report, "log-directory-backing");
        assert_eq!(found.level, Level::Note);
        assert!(
            found.message.contains("no log directory"),
            "{}",
            found.message
        );
        assert_eq!(found.doc, LOG_DIR_KEY.anchor);

        let present = dir.0.join("log");
        std::fs::create_dir_all(&present).expect("the log directory");
        let report = examine_with(&dir.0, Some(&present));
        let about: Vec<&Finding> = report
            .findings
            .iter()
            .filter(|f| f.check == "log-directory-backing")
            .collect();
        match backing(&present.canonicalize().expect("canonical")) {
            Backing::Memory => {
                assert!(
                    about
                        .iter()
                        .any(|f| f.level == Level::Warn && f.message.contains("in memory")),
                    "{report}"
                );
            }
            Backing::Disk { .. } => {
                assert!(
                    about.iter().all(|f| !f.message.contains("in memory")),
                    "{report}"
                );
            }
            Backing::Unknown => {
                assert!(
                    about
                        .iter()
                        .any(|f| f.level == Level::Note && f.message.contains("cannot be read")),
                    "{report}"
                );
            }
        }
        if cfg!(target_os = "linux") && Path::new("/dev/shm").is_dir() {
            let shm = PathBuf::from(format!(
                "/dev/shm/cavalry-doctor-{}-log",
                std::process::id()
            ));
            std::fs::create_dir_all(&shm).expect("a directory in memory");
            let report = examine_with(&dir.0, Some(&shm));
            let _ = std::fs::remove_dir_all(&shm);
            let found = finding(&report, "log-directory-backing");
            assert_eq!(found.level, Level::Warn);
            assert!(
                found.message.contains("in memory") && found.message.contains(LOG_DIR_KEY.env),
                "{}",
                found.message
            );
        }
    }

    /// The pids `/proc/locks` names as holders of a lock of `flock(2)` on one file
    /// (ADR 0152): a lock that waits, a lock of another kind, and one of another inode
    /// or another device hold nothing of it, and a pid that holds it twice is named
    /// once. The device numbers are encoded as `makedev(3)` encodes them, a major and a
    /// minor past their low bits among them.
    #[test]
    fn the_holders_of_a_files_flock_are_read_from_proc_locks() {
        let makedev = |major: u64, minor: u64| {
            ((major & 0xffff_f000) << 32)
                | ((major & 0xfff) << 8)
                | ((minor & 0xffff_ff00) << 12)
                | (minor & 0xff)
        };
        let locks = "\
1: FLOCK  ADVISORY  WRITE 4242 08:02:1311234 0 EOF
1: -> FLOCK  ADVISORY  WRITE 999 08:02:1311234 0 EOF
2: POSIX  ADVISORY  WRITE 5151 08:02:1311234 0 EOF
3: FLOCK  ADVISORY  WRITE 6161 08:02:1311235 0 EOF
4: FLOCK  ADVISORY  WRITE 7171 08:03:1311234 0 EOF
5: OFDLCK ADVISORY  READ  -1 103:01:77 0 EOF
6: FLOCK  ADVISORY  WRITE 8181 103:01:77 0 EOF
7: FLOCK  ADVISORY  READ  4242 08:02:1311234 0 EOF
8: FLOCK  ADVISORY  WRITE 10 1000:100:3 0 EOF
";
        assert_eq!(
            flock_holders_in(locks, makedev(8, 2), 1_311_234),
            vec![4242]
        );
        assert_eq!(flock_holders_in(locks, makedev(259, 1), 77), vec![8181]);
        assert_eq!(flock_holders_in(locks, makedev(4096, 256), 3), vec![10]);
        assert!(flock_holders_in(locks, makedev(8, 2), 5).is_empty());
        assert!(flock_holders_in("", makedev(8, 2), 1_311_234).is_empty());
    }

    /// On Linux doctor names the process that holds a log directory by the lock a
    /// consensus module takes, a note, and it never tries the lock itself: the holder
    /// keeps it. For a member's directory that no visible process holds it says that
    /// none is visible from here on Linux, and that the hold cannot be read elsewhere,
    /// and never that the directory is free. A directory of no member, held by none,
    /// gives no note (ADR 0152).
    #[test]
    fn a_log_directory_a_module_holds_is_a_note_that_names_its_pid_on_linux() {
        let dir = TestDir::new("log-dir-held");
        let log_dir = dir.0.join("log");
        std::fs::create_dir_all(&log_dir).expect("the log directory");
        let held = |report: &Report| -> Vec<Finding> {
            report
                .findings
                .iter()
                .filter(|finding| finding.check == "log-directory-held")
                .cloned()
                .collect()
        };
        let report = examine_with(&dir.0, Some(&log_dir));
        assert!(held(&report).is_empty(), "no member's, no note: {report}");

        // A member's directory, held by none.
        std::fs::write(log_dir.join("terms"), b"").expect("a terms file");
        let report = examine_with(&dir.0, Some(&log_dir));
        let found = held(&report);
        assert_eq!(found.len(), 1, "{report}");
        assert_eq!(found[0].level, Level::Note);
        assert_eq!(found[0].doc, DOC_LOG_DIRECTORY_HELD);
        let unseen = if cfg!(target_os = "linux") {
            "is visible from here"
        } else {
            "cannot be read here"
        };
        assert!(
            found[0].message.contains(unseen)
                && found[0]
                    .message
                    .contains(&format!("`lsof {}`", log_dir.display()))
                && !found[0].message.contains("free"),
            "{}",
            found[0].message
        );

        let hold = std::fs::File::open(&log_dir).expect("the directory opens");
        hold.try_lock().expect("the lock is taken");
        let report = examine_with(&dir.0, Some(&log_dir));
        let found = held(&report);
        assert_eq!(found.len(), 1, "{report}");
        // On btrfs `/proc/locks` gives a subvolume's files another device number than
        // `stat` does, so no holder is matched there, and the note says so.
        let btrfs = matches!(
            backing(&log_dir.canonicalize().expect("canonical")),
            Backing::Disk { fstype, .. } if fstype == "btrfs"
        );
        if cfg!(target_os = "linux") && !btrfs {
            assert!(
                found[0]
                    .message
                    .contains(&format!("pid {}", std::process::id()))
                    && found[0].message.contains("`log-directory-held`"),
                "{}",
                found[0].message
            );
        } else {
            assert!(found[0].message.contains(unseen), "{}", found[0].message);
        }
        let other = std::fs::File::open(&log_dir).expect("the directory opens");
        assert!(
            matches!(other.try_lock(), Err(std::fs::TryLockError::WouldBlock)),
            "doctor left the holder's lock as it was"
        );
        drop(hold);
    }

    /// The `log.dir` key's check on the path's length: over the limit a segment roll
    /// would allocate on the recorder thread, so doctor warns before the driver runs,
    /// whether or not the directory exists; at the limit it says nothing.
    #[test]
    fn a_log_directory_path_over_the_limit_warns_and_one_at_it_does_not() {
        use cavalry_log::recorder::LOG_DIR_PATH_LIMIT;
        let dir = TestDir::new("log-dir-path");
        let over_the_limit = |report: &Report| {
            report
                .findings
                .iter()
                .find(|f| {
                    f.check == "log-directory-backing"
                        && f.level == Level::Warn
                        && f.message.contains("bytes, over the")
                })
                .cloned()
        };
        let mut long = dir.0.clone();
        while long.as_os_str().len() <= LOG_DIR_PATH_LIMIT {
            long.push("x".repeat(120));
        }
        let report = examine_with(&dir.0, Some(&long));
        let found = over_the_limit(&report).unwrap_or_else(|| panic!("no warning: {report}"));
        assert!(
            found
                .message
                .contains(&format!("is {} bytes", long.as_os_str().len()))
                && found.message.contains(&LOG_DIR_PATH_LIMIT.to_string())
                && found.message.contains(LOG_DIR_KEY.env),
            "{}",
            found.message
        );
        assert_eq!(found.doc, LOG_DIR_KEY.anchor);

        // A test directory already at the limit leaves no room for a path at it exactly.
        let Some(room) = LOG_DIR_PATH_LIMIT.checked_sub(dir.0.as_os_str().len() + 1) else {
            return;
        };
        let mut at = dir.0.clone();
        at.push("y".repeat(room));
        assert_eq!(at.as_os_str().len(), LOG_DIR_PATH_LIMIT);
        let report = examine_with(&dir.0, Some(&at));
        assert!(over_the_limit(&report).is_none(), "{report}");
    }

    /// A log directory this user cannot add entries to warns before any driver has used
    /// it, and so does a catalog this user cannot open for writing; root may write both,
    /// so the test says nothing as root.
    #[test]
    fn a_log_directory_or_catalog_this_user_cannot_write_warns() {
        use std::os::unix::fs::PermissionsExt;
        let user = UserIds::current().expect("id -u and id -G");
        if user.uid == 0 {
            return;
        }
        let dir = TestDir::new("log-dir-mode");
        let log_dir = dir.0.join("log");
        std::fs::create_dir_all(&log_dir).expect("the log directory");
        let unwritable = |report: &Report| {
            report
                .findings
                .iter()
                .find(|f| {
                    f.check == "log-directory-backing"
                        && f.level == Level::Warn
                        && f.message.contains("by this user")
                })
                .cloned()
        };
        let report = examine_with(&dir.0, Some(&log_dir));
        assert!(unwritable(&report).is_none(), "{report}");

        // No catalog yet, a directory of mode 0500: the driver could not create one.
        let set = |path: &Path, mode: u32| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("chmod")
        };
        set(&log_dir, 0o500);
        let report = examine_with(&dir.0, Some(&log_dir));
        set(&log_dir, 0o700);
        let found = unwritable(&report).unwrap_or_else(|| panic!("no warning: {report}"));
        assert!(
            found.message.contains("cannot be written")
                && found.message.contains("mode is 500")
                && found.message.contains(LOG_DIR_KEY.env),
            "{}",
            found.message
        );
        assert_eq!(found.doc, LOG_DIR_KEY.anchor);

        // A catalog of mode 0400 in a directory this user may write.
        let catalog = log_dir.join(cavalry_log::layout::CATALOG_FILE_NAME);
        drop(CatalogWriter::open(&log_dir, now_nanos()).expect("the catalog"));
        set(&catalog, 0o400);
        let report = examine_with(&dir.0, Some(&log_dir));
        set(&catalog, 0o600);
        let found = unwritable(&report).unwrap_or_else(|| panic!("no warning: {report}"));
        assert!(
            found.message.contains("cannot be opened for writing"),
            "{}",
            found.message
        );
    }

    /// A counters file with the counters a recorded publication has, for the tests of
    /// `recording-stalled`: its key is its correlation id, its session id and its
    /// stream id, and its recording's label names the last two.
    struct Recorded {
        position: cavalry_shm::counters::Counter,
        limit: cavalry_shm::counters::Counter,
        recorder: cavalry_shm::counters::Counter,
    }

    fn position_key(correlation: i64, session: i32, stream: i32) -> [u8; 16] {
        let mut key = [0u8; 16];
        key[..8].copy_from_slice(&correlation.to_le_bytes());
        key[8..12].copy_from_slice(&session.to_le_bytes());
        key[12..].copy_from_slice(&stream.to_le_bytes());
        key
    }

    fn recorded(
        counters: &mut CountersFile,
        correlation: i64,
        session: i32,
        stream: i32,
        recording: i64,
    ) -> Recorded {
        let key = position_key(correlation, session, stream);
        let label = |name: &str| format!("{name} {correlation} {session} {stream}");
        Recorded {
            position: counters
                .allocate(PUBLICATION_POSITION, &key, &label("publication.position"))
                .expect("the publication's position"),
            limit: counters
                .allocate(PUBLICATION_LIMIT, &key, &label("publication.limit"))
                .expect("the publication's limit"),
            recorder: counters
                .allocate(
                    RECORDING_POSITION,
                    &recording.to_le_bytes(),
                    &format!("recording.position {recording} {session} {stream}"),
                )
                .expect("the recording's position"),
        }
    }

    fn stalled(report: &Report) -> Vec<String> {
        report
            .findings
            .iter()
            .filter(|finding| finding.check == "recording-stalled")
            .map(|finding| finding.message.clone())
            .collect()
    }

    /// Every recording is listed with its two positions, and a recorder that holds its
    /// publisher is `recording-stalled`: the publisher stands at its limit, here a
    /// `cavalry:ipc` window of 32 MiB past the recorder, or a message past it, since a
    /// claim that starts below the limit is reserved whole. A frame short of the limit
    /// nobody is held, and nothing is said.
    #[test]
    fn recordings_are_listed_and_a_recorder_that_holds_its_publisher_warns() {
        let dir = TestDir::new("recordings");
        let mut counters = CountersFile::create(&dir.0, 256).expect("counters");
        let ring = CommandRing::create(&dir.0, 4096).expect("ring");
        let _consumer = ring.consumer(Duration::from_secs(10)).expect("consumer");
        let publication = recorded(&mut counters, 7, -5, 1001, 3);
        let mib = 1024 * 1024;
        publication.recorder.store_release(2 * mib);
        publication.limit.store_release(34 * mib);
        publication.position.store_release(34 * mib);
        let synced = counters
            .allocate(
                RECORDING_SYNCED_POSITION,
                &3i64.to_le_bytes(),
                "recording.synced_position 3 -5 1001",
            )
            .expect("the recording's synced position");
        synced.store_release(mib);

        let report = examine(&dir.0);
        let listed = finding(&report, "recording");
        assert_eq!(listed.level, Level::Note);
        assert_eq!(
            listed.message,
            "recording 3 of stream 1001 session -5: position 2097152, synced 1048576"
        );
        let found = finding(&report, "recording-stalled");
        assert_eq!(found.level, Level::Warn);
        assert!(
            found.message.starts_with(
                "recording 3 holds its publisher: the publisher's position is 33554432 \
                 bytes past the recorder's and its limit 33554432 bytes past it"
            ),
            "{}",
            found.message
        );
        // A message past the limit, which the last claim below it was reserved to.
        publication.position.store_release(34 * mib + 4096);
        let past = stalled(&examine(&dir.0));
        assert_eq!(past.len(), 1, "{past:?}");
        assert!(
            past[0].starts_with(
                "recording 3 holds its publisher: the publisher's position is 33558528 \
                 bytes past the recorder's and its limit 33554432 bytes past it"
            ),
            "{}",
            past[0]
        );
        // A frame short of the limit: the next claim is reserved, so nobody is held.
        publication.position.store_release(34 * mib - 64);
        let report = examine(&dir.0);
        assert!(stalled(&report).is_empty(), "not held: {report}");

        // The recorder catches up and the conductor raises the limit a window past it.
        publication.position.store_release(34 * mib);
        publication.recorder.store_release(34 * mib - 64);
        publication.limit.store_release(34 * mib - 64 + 32 * mib);
        let report = examine(&dir.0);
        assert!(stalled(&report).is_empty(), "caught up: {report}");
    }

    /// `recording-stalled` reads the room from the publication's own limit, so it
    /// needs no window (ADR 0101). A `cavalry:udp` publication held by its recorder
    /// stands as the driver leaves it: the limit an eighth of its 8 MiB window short
    /// of the recorder's position plus the window, the publisher at the limit, the
    /// sender ahead of the recorder. A log of another term reads the same way, its
    /// publisher a message past its limit. A frame short of the limit, nothing; and a
    /// reader further behind than the recorder, a sender whose receivers are slow or a
    /// subscriber, is the one that holds the publisher, so the recorder is not named.
    #[test]
    fn a_held_publisher_is_read_from_its_limit_and_its_slowest_reader() {
        let dir = TestDir::new("recordings-held");
        let mut counters = CountersFile::create(&dir.0, 256).expect("counters");
        let ring = CommandRing::create(&dir.0, 4096).expect("ring");
        let _consumer = ring.consumer(Duration::from_secs(10)).expect("consumer");
        let mib = 1024 * 1024;
        // A cavalry:udp publication, window 8 MiB, with its sender's position.
        let udp = recorded(&mut counters, 7, -5, 1001, 3);
        let sender = counters
            .allocate(
                SENDER_POSITION,
                &position_key(7, -5, 1001),
                "sender.position 7 -5 1001 9",
            )
            .expect("its sender position");
        udp.recorder.store_release(mib);
        udp.limit.store_release(mib + 7 * mib);
        udp.position.store_release(mib + 7 * mib);
        sender.store_release(mib + 7 * mib);
        // A publication whose log has a 1 MiB term, window 512 KiB, held the same way,
        // a message past its limit.
        let small = recorded(&mut counters, 8, -6, 1002, 4);
        small.recorder.store_release(mib);
        small.limit.store_release(mib + 512 * 1024);
        small.position.store_release(mib + 512 * 1024 + 4096);
        let found = stalled(&examine(&dir.0));
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(
            found[0].starts_with(
                "recording 3 holds its publisher: the publisher's position is 7340032 \
                 bytes past the recorder's and its limit 7340032 bytes past it"
            ),
            "{}",
            found[0]
        );
        assert!(
            found[1].starts_with(
                "recording 4 holds its publisher: the publisher's position is 528384 \
                 bytes past the recorder's and its limit 524288 bytes past it"
            ),
            "{}",
            found[1]
        );
        // The short window is named as one, with its remedy, and the default is not
        // (ADR 0099).
        assert!(
            found[1].ends_with("name a longer term-length"),
            "{}",
            found[1]
        );
        assert!(!found[0].contains("term-length"), "{}", found[0]);

        // A frame short of the limit: the next claim is reserved, nobody is held. At
        // the limit: the warning.
        udp.position.store_release(mib + 7 * mib - 64);
        small.position.store_release(mib + 512 * 1024 - 64);
        assert!(stalled(&examine(&dir.0)).is_empty());
        udp.position.store_release(mib + 7 * mib);
        assert_eq!(stalled(&examine(&dir.0)).len(), 1);

        // The sender further behind than the recorder: its receivers hold the
        // publisher, and the recorder keeps up.
        sender.store_release(mib - 64);
        assert!(stalled(&examine(&dir.0)).is_empty());
        // A subscriber further behind than the recorder, over cavalry:ipc, the same.
        sender.store_release(mib + 7 * mib);
        small.position.store_release(mib + 512 * 1024);
        assert_eq!(stalled(&examine(&dir.0)).len(), 2);
        let subscriber = counters
            .allocate(
                SUBSCRIPTION_POSITION,
                &position_key(8, -6, 1002),
                "subscription.position 8 -6 1002",
            )
            .expect("a subscriber's position");
        subscriber.store_release(mib - 64);
        let found = stalled(&examine(&dir.0));
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].starts_with("recording 3 "), "{}", found[0]);
    }

    /// A limit the recorder has reached or passed is not the recorder's hold: a
    /// `cavalry:udp` publication that lost its receivers has its limit lowered to the
    /// sender position, and once the recorder has written what the sender sent, the
    /// publisher stands at or past a limit that does not wait for the recorder. Nothing
    /// is said (ADR 0101, Consequences; the review of pull request 244 asked for it).
    #[test]
    fn a_limit_the_recorder_has_reached_is_not_its_hold() {
        let dir = TestDir::new("recordings-limit-reached");
        let mut counters = CountersFile::create(&dir.0, 256).expect("counters");
        let ring = CommandRing::create(&dir.0, 4096).expect("ring");
        let _consumer = ring.consumer(Duration::from_secs(10)).expect("consumer");
        let mib = 1024 * 1024;
        let lost = recorded(&mut counters, 7, -5, 1001, 3);
        let sender = counters
            .allocate(
                SENDER_POSITION,
                &position_key(7, -5, 1001),
                "sender.position 7 -5 1001 9",
            )
            .expect("its sender position");
        // The limit fell to the sender position; the publisher wrote a message past it.
        sender.store_release(8 * mib);
        lost.limit.store_release(8 * mib);
        lost.position.store_release(8 * mib + 4096);
        // The recorder at the limit, and then past it with the publisher's last bytes.
        lost.recorder.store_release(8 * mib);
        assert!(stalled(&examine(&dir.0)).is_empty());
        lost.recorder.store_release(8 * mib + 4096);
        assert!(stalled(&examine(&dir.0)).is_empty());
        // Still behind the sender, the check is met, as the ADR says.
        lost.recorder.store_release(8 * mib - 4096);
        assert_eq!(stalled(&examine(&dir.0)).len(), 1);
    }

    /// A recording's label names a session id and a stream id and not what it reads, so
    /// `recording-stalled` judges none it cannot place: two publications on this driver
    /// with them, or an image with them, which a driver that receives its own stream
    /// has (ADR 0101).
    #[test]
    fn a_recording_that_cannot_be_placed_is_not_judged() {
        let dir = TestDir::new("recordings-unplaced");
        let mut counters = CountersFile::create(&dir.0, 256).expect("counters");
        let ring = CommandRing::create(&dir.0, 4096).expect("ring");
        let _consumer = ring.consumer(Duration::from_secs(10)).expect("consumer");
        let mib = 1024 * 1024;
        let held = recorded(&mut counters, 7, -5, 1001, 3);
        held.recorder.store_release(mib);
        held.limit.store_release(9 * mib);
        held.position.store_release(9 * mib);
        assert_eq!(stalled(&examine(&dir.0)).len(), 1, "placed: judged");
        // An image of the same session and stream: the recording may be the image's.
        let image = counters
            .allocate(
                IMAGE_HWM_POSITION,
                &position_key(20, -5, 1001),
                "image.hwm_position 20 -5 1001",
            )
            .expect("an image's high-water mark");
        assert!(stalled(&examine(&dir.0)).is_empty());
        counters.free(image.id(), 0).expect("freed");
        assert_eq!(stalled(&examine(&dir.0)).len(), 1);
        // A second publication with the session id and the stream id.
        counters
            .allocate(
                PUBLICATION_POSITION,
                &position_key(9, -5, 1001),
                "publication.position 9 -5 1001",
            )
            .expect("another publication's position");
        assert!(stalled(&examine(&dir.0)).is_empty());
    }

    /// The adds held behind a closing endpoint (ADR 0049, ADR 0153, ADR 0154; work item
    /// 452): none held, no finding; held in either registry, a warning that names how
    /// many, what holds them, the registry slot each takes and what to do; with
    /// `driver.registry_full` above 0 beside them, the warning says that a code 10 naming
    /// that registry may have come while fewer were registered, and that the counters do
    /// not say whether an add was held then, since the gauges count what is held now and
    /// `driver.registry_full` every refusal since the driver started; and nothing once the
    /// driver has stopped.
    #[test]
    fn held_adds_are_a_warning_that_names_their_registry_and_what_to_do() {
        let dir = TestDir::new("held-adds");
        let counters = CountersFile::create(&dir.0, 256).expect("counters");
        let ring = CommandRing::create(&dir.0, 4096).expect("ring");
        let consumer = ring.consumer(Duration::from_secs(10)).expect("consumer");
        let held = |report: &Report| -> Vec<Finding> {
            report
                .findings
                .iter()
                .filter(|finding| finding.check.ends_with(".add_deferred_waiting"))
                .cloned()
                .collect()
        };
        assert!(held(&examine(&dir.0)).is_empty(), "none held, no finding");

        counters
            .counter(SUBSCRIPTION_ADD_DEFERRED_WAITING.record())
            .expect("static")
            .set(3);
        let found = held(&examine(&dir.0));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].check, "subscription.add_deferred_waiting");
        assert_eq!(found[0].level, Level::Warn);
        assert_eq!(found[0].doc, DOC_HELD_ADDS);
        let message = &found[0].message;
        assert!(
            message.starts_with("3 `add subscription` commands wait now for a receive endpoint")
                && message.contains("the control socket of a closed publication")
                && message.contains("each holding a slot of the subscriptions registry")
                && message.contains("give the driver's threads the CPU they need")
                && !message.contains("driver.registry_full"),
            "{message}"
        );

        counters
            .counter(PUBLICATION_ADD_DEFERRED_WAITING.record())
            .expect("static")
            .set(1);
        counters
            .counter(DRIVER_REGISTRY_FULL.record())
            .expect("static")
            .add(2);
        let found = held(&examine(&dir.0));
        assert_eq!(found.len(), 2, "{found:?}");
        let publications = found
            .iter()
            .find(|finding| finding.check == "publication.add_deferred_waiting")
            .expect("the publications registry's finding");
        assert!(
            publications.message.starts_with(
                "1 `add publication` command waits now for a receive endpoint on the \
                 publication's control address whose last subscription was removed to close, \
                 holding a slot of the publications registry; driver.registry_full is 2"
            ) && publications.message.contains(
                "if its message named the publications registry, that refusal may have come \
                 while fewer were registered than the registry holds, since held adds take \
                 slots too, but the counters do not say whether an add was held when it came; \
                 closing what is not used frees slots either way"
            ) && !publications.message.contains("took part of its slots"),
            "{}",
            publications.message
        );
        assert!(
            found
                .iter()
                .all(|finding| finding.message.contains("driver.registry_full is 2")),
            "both registries say it"
        );
        // driver.registry_full is read once more here and reported once, by its own check.
        let report = examine(&dir.0);
        assert_eq!(
            report
                .findings
                .iter()
                .filter(|finding| finding.check == "driver.registry_full")
                .count(),
            1
        );

        // A driver that has stopped holds nothing, whatever its gauges were left at.
        consumer.close();
        assert!(
            held(&examine(&dir.0)).is_empty(),
            "a stopped driver holds nothing"
        );
        drop(counters);
    }

    /// `recording-write-failed` and `recording-invalid`, the latter naming the catalog's
    /// invalid slots when the log directory is given, and saying how to see them when not.
    #[test]
    fn failed_writes_and_invalid_slots_are_findings_that_name_the_slots() {
        use std::os::unix::fs::FileExt;
        let dir = TestDir::new("recording-failures");
        let counters = CountersFile::create(&dir.0, 256).expect("counters");
        let ring = CommandRing::create(&dir.0, 4096).expect("ring");
        let _consumer = ring.consumer(Duration::from_secs(10)).expect("consumer");
        counters
            .counter(RECORDING_WRITE_FAILED.record())
            .expect("static")
            .increment();
        counters
            .counter(RECORDING_INVALIDATED.record())
            .expect("static")
            .add(2);
        let log_dir = dir.0.join("log");
        std::fs::create_dir_all(&log_dir).expect("the log directory");
        let now = now_nanos();
        {
            let mut catalog = CatalogWriter::open(&log_dir, now).expect("the catalog");
            for stream_id in [1, 2] {
                catalog
                    .add(&Recording {
                        recording_id: 0,
                        start_timestamp: now,
                        start_position: 0,
                        initial_term_id: 1,
                        term_length: 65536,
                        mtu_length: 1408,
                        session_id: 1,
                        stream_id,
                        channel: "cavalry:ipc",
                        source_identity: "cavalry:ipc",
                    })
                    .expect("a slot");
            }
        }
        let catalog = std::fs::OpenOptions::new()
            .write(true)
            .open(log_dir.join(cavalry_log::layout::CATALOG_FILE_NAME))
            .expect("the catalog opens");
        catalog
            .write_all_at(
                &(SlotState::Invalid as i32).to_le_bytes(),
                CatalogHeader::slot_offset(0),
            )
            .expect("state 2 on slot 0");

        let report = examine_with(&dir.0, Some(&log_dir));
        let failed = finding(&report, "recording-write-failed");
        assert_eq!(failed.level, Level::Warn);
        assert!(
            failed
                .message
                .starts_with("1 of this driver's recordings stopped because a write"),
            "{}",
            failed.message
        );
        let invalid = finding(&report, "recording-invalid");
        assert_eq!(invalid.level, Level::Warn);
        assert!(
            invalid.message.contains("(catalog slots 0)"),
            "{}",
            invalid.message
        );
        assert!(
            !report
                .findings
                .iter()
                .any(|f| f.check == "recording.write_failed" || f.check == "recording.invalidated"),
            "each counter is reported once: {report}"
        );

        let report = examine(&dir.0);
        assert!(
            finding(&report, "recording-invalid")
                .message
                .contains("--log-dir"),
            "{report}"
        );
    }

    #[test]
    fn a_counter_above_zero_brings_its_doctor_text() {
        let dir = TestDir::new("counter");
        let counters = CountersFile::create(&dir.0, 256).expect("counters");
        let ring = CommandRing::create(&dir.0, 4096).expect("ring");
        let _consumer = ring.consumer(Duration::from_secs(10)).expect("consumer");
        counters
            .counter(CLIENT_TIMED_OUT.record())
            .expect("static")
            .increment();
        let report = examine(&dir.0);
        let found = finding(&report, "client.timed_out");
        assert_eq!(found.level, Level::Warn);
        assert!(
            found
                .message
                .starts_with("client.timed_out is 1: A client stopped"),
            "{}",
            found.message
        );
        assert!(report.ok(), "a warning does not fail: {report}");
        assert!(
            report.to_string().contains("WARN client.timed_out"),
            "{report}"
        );
    }

    /// An image that timed out because its publication was closed (work item 886): the
    /// sender lingers 5 s after a close and no longer, so a subscriber that was behind
    /// loses the rest, and its host counts the image as timed out. The sender, its host
    /// and the link are well then, as they are when the publisher removed this host from
    /// its destinations, so doctor names both beside them, says that messages can be
    /// missing, and says what the publisher's program does about a close.
    #[test]
    fn an_image_that_timed_out_names_a_close_among_its_causes() {
        let dir = TestDir::new("image-timed-out");
        let counters = CountersFile::create(&dir.0, 256).expect("counters");
        let ring = CommandRing::create(&dir.0, 4096).expect("ring");
        let _consumer = ring.consumer(Duration::from_secs(10)).expect("consumer");
        counters
            .counter(IMAGE_TIMED_OUT.record())
            .expect("static")
            .increment();
        let report = examine(&dir.0);
        let found = finding(&report, "image.timed_out");
        assert_eq!(found.level, Level::Warn);
        for part in [
            "image.timed_out is 1: The sender stopped",
            "its host went away",
            "the link dropped everything for 10 s",
            "the publisher removed this host from its destinations",
            "the publication was closed and its linger, at most 5 s, ended before the end of \
             the stream had reached this host",
            "the last messages can be missing",
            "close only once each subscriber has answered",
        ] {
            assert!(found.message.contains(part), "{part}: {}", found.message);
        }
        assert!(report.ok(), "a warning does not fail: {report}");
    }

    /// A driver thread that did not come back from a timed wait, and that the driver's
    /// watch woke (ADR 0176): doctor says from the counter alone what happened, what it
    /// cost, that a few a day on a Mac need nothing done, and the page that says how to
    /// probe the machine.
    #[test]
    fn a_park_the_watch_ended_is_explained_from_its_counter() {
        let dir = TestDir::new("parks-overdue");
        let counters = CountersFile::create(&dir.0, 256).expect("counters");
        let ring = CommandRing::create(&dir.0, 4096).expect("ring");
        let _consumer = ring.consumer(Duration::from_secs(10)).expect("consumer");
        let parks = counters
            .counter(DRIVER_PARKS_OVERDUE.record())
            .expect("static");
        parks.increment();
        parks.increment();
        let report = examine(&dir.0);
        let found = finding(&report, "driver.parks_overdue");
        assert_eq!(found.level, Level::Warn);
        assert!(
            found.message.starts_with(
                "driver.parks_overdue is 2: A thread of this driver did not come back from a \
                 timed wait and was woken by the driver's watch"
            ),
            "{}",
            found.message
        );
        for words in [
            "a stall of up to 300 ms past its timeout",
            "nothing to do",
            cavalry_proto::doc_url!("how-to/find-a-wait-that-does-not-return"),
            "could not run the driver's threads",
        ] {
            assert!(found.message.contains(words), "{words}: {}", found.message);
        }
        assert!(report.ok(), "a warning does not fail: {report}");
    }

    /// A counters file of a version after this program's is a driver of a newer build,
    /// and nothing is wrong with it: the finding says to run that build's `doctor`, and
    /// does not say to stop or restart anything.
    #[test]
    fn a_counters_file_of_a_newer_build_says_to_run_that_builds_doctor() {
        use std::os::unix::fs::FileExt;
        let dir = TestDir::new("newer-counters");
        let counters = CountersFile::create(&dir.0, 256).expect("counters");
        let ring = CommandRing::create(&dir.0, 4096).expect("ring");
        let _consumer = ring.consumer(Duration::from_secs(10)).expect("consumer");
        drop(counters);
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(dir.0.join("counters"))
            .expect("the counters file");
        file.write_all_at(&(COUNTERS_VERSION + 1).to_le_bytes(), 8)
            .expect("the next version");
        let report = examine(&dir.0);
        let found: Vec<&Finding> = report
            .findings
            .iter()
            .filter(|finding| finding.check == "counters-file")
            .collect();
        assert_eq!(found.len(), 1, "{report}");
        let message = &found[0].message;
        let found_version = format!("is at version {}", COUNTERS_VERSION + 1);
        let readable = format!("reads up to version {COUNTERS_VERSION}");
        for words in [
            found_version.as_str(),
            readable.as_str(),
            "run the `cavalry doctor` of the driver's own build",
        ] {
            assert!(message.contains(words), "{words}: {message}");
        }
        for words in ["restart the driver", "Stop that driver"] {
            assert!(!message.contains(words), "{words}: {message}");
        }
    }

    /// A client that has gone and still holds its lock is named, with the file that
    /// says so, once it has held it for longer than a closing client does (ADR 0179),
    /// and only while a driver runs and tries the locks. The gauge alone, which every
    /// close moves for a moment, is no finding.
    #[test]
    fn a_client_that_has_gone_and_holds_its_lock_is_named_by_its_file() {
        let dir = TestDir::new("gone-client");
        let _counters = CountersFile::create(&dir.0, 256).expect("counters");
        let ring = CommandRing::create(&dir.0, 4096).expect("ring");
        let consumer = ring.consumer(Duration::from_secs(10)).expect("consumer");
        let clients = dir.0.join(CLIENT_LOCK_DIRECTORY);
        std::fs::create_dir(&clients).expect("the directory");
        let gone_name = String::from("41.gone");
        std::fs::write(clients.join(&gone_name), b"").expect("a gone client's file");
        std::fs::write(clients.join("40.lock"), b"").expect("a running client's file");
        std::fs::write(clients.join("notes.gone"), b"").expect("a file that names no client");
        std::fs::write(clients.join("39-1.gone"), b"").expect("a name that is no client id");
        // The time is the file's own, so the bound is exact and no stall moves it.
        let changed = {
            use std::os::unix::fs::MetadataExt;
            std::fs::metadata(clients.join(&gone_name))
                .expect("the gone client's file")
                .ctime()
        };
        assert!(
            gone_clients(&dir.0, changed + GONE_CLIENT_SECONDS - 1).is_empty(),
            "a file renamed less than the bound ago is a client that is closing"
        );
        assert_eq!(
            gone_clients(&dir.0, changed + GONE_CLIENT_SECONDS),
            vec![(41, gone_name.clone())]
        );
        assert!(gone_clients(&dir.0.join("nowhere"), changed + 10).is_empty());

        // The whole report, once the file is old enough.
        std::thread::sleep(Duration::from_secs(
            u64::try_from(GONE_CLIENT_SECONDS).expect("positive") + 1,
        ));
        let report = examine(&dir.0);
        let found: Vec<&Finding> = report
            .findings
            .iter()
            .filter(|finding| finding.check == "counters.held")
            .collect();
        assert_eq!(found.len(), 1, "{report}");
        assert_eq!(found[0].level, Level::Warn);
        let named = format!(
            "client 41 closed or was timed out, and its process still holds its lock, \
             clients/{gone_name}"
        );
        for words in [
            named.as_str(),
            "counters.held is 0",
            "continue or end the process, or drop the client",
            "free within the lock check interval and the counter reuse timeout",
        ] {
            assert!(
                found[0].message.contains(words),
                "{words}: {}",
                found[0].message
            );
        }
        assert_eq!(
            found[0].doc,
            cavalry_proto::doc_url!("reference/client-protocol", "the-records-a-client-writes")
        );
        assert!(report.ok(), "a warning does not fail: {report}");

        // Only a running driver tries the locks and removes the files: a `.gone` file
        // in the directory of a driver that stopped without closing, or that closed,
        // says nothing of any process, so it is no finding.
        let held = |report: &Report| {
            report
                .findings
                .iter()
                .filter(|finding| finding.check == "counters.held")
                .count()
        };
        consumer.store_heartbeat(now_nanos() - 11_000_000_000);
        let report = examine(&dir.0);
        assert_eq!(finding(&report, "driver-heartbeat").level, Level::Fail);
        assert_eq!(held(&report), 0, "a driver that stopped: {report}");
        consumer.close();
        let report = examine(&dir.0);
        assert_eq!(finding(&report, "driver-heartbeat").level, Level::Fail);
        assert_eq!(held(&report), 0, "a driver that closed: {report}");
    }

    /// A subscriber that met a frame it must not deliver (ADR 0232): doctor names the
    /// client from the counter the client added, says where the fault is to be found and
    /// what each reason means, and a client whose counter reads 0 is not named.
    #[test]
    fn a_frame_that_a_subscriber_rejected_is_explained_from_its_clients_counter() {
        let dir = TestDir::new("client-rejected-frames");
        let mut counters = CountersFile::create(&dir.0, 256).expect("counters");
        let ring = CommandRing::create(&dir.0, 4096).expect("ring");
        let _consumer = ring.consumer(Duration::from_secs(10)).expect("consumer");
        for (client, value) in [(41i64, 2), (42i64, 0)] {
            counters
                .allocate(
                    CLIENT_REJECTED_FRAMES,
                    &client.to_le_bytes(),
                    &format!("client.rejected_frames {client}"),
                )
                .expect("room")
                .store_release(value);
        }
        let report = examine(&dir.0);
        let found: Vec<&Finding> = report
            .findings
            .iter()
            .filter(|finding| finding.check == "client.rejected_frames")
            .collect();
        assert_eq!(found.len(), 1, "one client above 0: {report}");
        assert_eq!(
            (found[0].level, found[0].doc),
            (Level::Warn, DOC_LOG_REJECTS)
        );
        for words in [
            "client 41's client.rejected_frames is 2: A subscriber of this client met a frame",
            "look for it in that client's program",
            "the reason overwritten, where what the same poll had delivered is in doubt",
            "With term or overwritten from a client that was stopped for a while",
            DOC_LOG_REJECTS,
        ] {
            assert!(
                found[0].message.contains(words),
                "{words}: {}",
                found[0].message
            );
        }
    }

    /// A client's conductor that did not come back from a timed wait, and that the
    /// client's watch woke (ADR 0177): doctor says from the client's own counter which
    /// client, what happened, what it cost, and the page that says how to probe the
    /// machine. A client whose counter reads 0 is not named.
    #[test]
    fn a_clients_conductor_that_its_watch_woke_is_explained_from_the_clients_counter() {
        let dir = TestDir::new("client-parks-overdue");
        let mut counters = CountersFile::create(&dir.0, 256).expect("counters");
        let ring = CommandRing::create(&dir.0, 4096).expect("ring");
        let _consumer = ring.consumer(Duration::from_secs(10)).expect("consumer");
        for (client, value) in [(41i64, 3), (42i64, 0)] {
            counters
                .allocate(
                    CLIENT_CONDUCTOR_PARKS_OVERDUE,
                    &client.to_le_bytes(),
                    &format!("client.conductor_parks_overdue {client}"),
                )
                .expect("room")
                .store_release(value);
        }
        let report = examine(&dir.0);
        let found: Vec<&Finding> = report
            .findings
            .iter()
            .filter(|finding| finding.check == "client.conductor_parks_overdue")
            .collect();
        assert_eq!(found.len(), 1, "one client above 0: {report}");
        assert_eq!(found[0].level, Level::Warn);
        assert!(
            found[0].message.starts_with(
                "client 41's client.conductor_parks_overdue is 3: A client's conductor did \
                 not come back from a timed wait and was woken by the client's watch"
            ),
            "{}",
            found[0].message
        );
        for words in [
            "a stall of up to 300 ms past its timeout",
            "nothing to do",
            cavalry_proto::doc_url!("how-to/find-a-wait-that-does-not-return"),
            "could not run the client's threads",
        ] {
            assert!(
                found[0].message.contains(words),
                "{words}: {}",
                found[0].message
            );
        }
        assert!(report.ok(), "a warning does not fail: {report}");
    }

    /// A recovery that cut a recording to what it had synced, after a crash of any kind
    /// (ADR 0144): doctor says from the counter alone what was dropped, that nothing a
    /// client was told is durable was, and what to look for when it recurs.
    #[test]
    fn a_recording_cut_to_its_synced_position_is_explained_from_its_counter() {
        let dir = TestDir::new("cut-to-synced");
        let counters = CountersFile::create(&dir.0, 256).expect("counters");
        let ring = CommandRing::create(&dir.0, 4096).expect("ring");
        let _consumer = ring.consumer(Duration::from_secs(10)).expect("consumer");
        counters
            .counter(RECORDING_CUT_TO_SYNCED.record())
            .expect("static")
            .add(2);
        let report = examine(&dir.0);
        let found = finding(&report, "recording.cut_to_synced");
        assert_eq!(found.level, Level::Warn);
        for words in [
            "recording.cut_to_synced is 2:",
            "the host lost power",
            "the frames written after the last sync were dropped",
            "nothing a client was told is durable went with it",
            "a member takes what it lacks from its leader",
        ] {
            assert!(found.message.contains(words), "{words}: {}", found.message);
        }
        assert_eq!(found.doc, DOC_COUNTERS);
        assert!(report.ok(), "a warning does not fail: {report}");
    }

    /// A recording that was armed and then started, which every follower of a cluster
    /// has, is nothing to report; one still armed is, with how many wait.
    #[test]
    fn an_armed_recording_is_reported_only_while_it_waits() {
        let dir = TestDir::new("armed");
        let counters = CountersFile::create(&dir.0, 256).expect("counters");
        let ring = CommandRing::create(&dir.0, 4096).expect("ring");
        let _consumer = ring.consumer(Duration::from_secs(10)).expect("consumer");
        let bump = |id: CounterId| counters.counter(id.record()).expect("static").increment();
        bump(RECORDING_ARMED);
        bump(RECORDING_ARMED_STARTED);
        let report = examine(&dir.0);
        assert!(
            !report.to_string().contains("recording.armed"),
            "armed and started is no finding: {report}"
        );
        bump(RECORDING_ARMED);
        bump(RECORDING_ARMED);
        bump(RECORDING_ARMED_DROPPED);
        let report = examine(&dir.0);
        let found = finding(&report, "recording.armed");
        assert_eq!(found.level, Level::Warn);
        assert!(
            found.message.starts_with(
                "1 armed recording(s) wait for an image: recording.armed is 3 and 1 started, 0 \
                 failed and 1 were dropped"
            ),
            "{}",
            found.message
        );
    }

    #[test]
    fn a_counter_the_driver_does_not_have_is_a_note_and_a_corrupt_file_fails() {
        let dir = TestDir::new("older");
        // A driver older than doctor: its file has no record for the last static counter
        // that doctor reports, the last with a doctor text.
        let last = COUNTERS
            .iter()
            .filter(|def| def.scope == Scope::Static && !def.doctor.is_empty())
            .map(|def| def.id.record())
            .max()
            .expect("a static counter");
        let _counters = CountersFile::create(&dir.0, 256).expect("counters");
        let ring = CommandRing::create(&dir.0, 4096).expect("ring");
        let _consumer = ring.consumer(Duration::from_secs(10)).expect("consumer");
        {
            use std::os::unix::fs::FileExt;
            let header = CountersReader::open(&dir.0).expect("opens").header();
            let offset = header.record_offset(last).expect("a record");
            let file = std::fs::OpenOptions::new()
                .write(true)
                .open(dir.0.join("counters"))
                .expect("writable");
            // State 0: unused, as an older driver's file would have it.
            file.write_at(&0i32.to_le_bytes(), offset as u64)
                .expect("written");
        }
        let report = examine(&dir.0);
        let name = COUNTERS
            .iter()
            .find(|def| def.id.record() == last)
            .expect("the def")
            .name;
        let found = finding(&report, name);
        assert_eq!(found.level, Level::Note, "{}", found.message);
        assert!(
            found.message.contains("older than doctor"),
            "{}",
            found.message
        );
        assert!(report.ok(), "{report}");

        // A corrupt record: a state the spec does not define fails that counter's read,
        // and the finding names the page that says what a reader rejects.
        {
            use std::os::unix::fs::FileExt;
            let header = CountersReader::open(&dir.0).expect("opens").header();
            let offset = header.record_offset(last).expect("a record");
            let file = std::fs::OpenOptions::new()
                .write(true)
                .open(dir.0.join("counters"))
                .expect("writable");
            file.write_at(&7i32.to_le_bytes(), offset as u64)
                .expect("written");
        }
        let report = examine(&dir.0);
        let found = finding(&report, name);
        assert_eq!(found.level, Level::Fail, "{}", found.message);
        assert_eq!(found.doc, DOC_COUNTERS_REJECTS);
        assert!(
            found.message.contains("cannot be read") && found.message.contains("restart"),
            "{}",
            found.message
        );

        // A corrupt file: the magic is wrong, and every read fails loudly.
        {
            use std::os::unix::fs::FileExt;
            let file = std::fs::OpenOptions::new()
                .write(true)
                .open(dir.0.join("counters"))
                .expect("writable");
            file.write_at(b"NOTCVLY!", 0).expect("written");
        }
        let report = examine(&dir.0);
        let found = finding(&report, "counters-file");
        assert_eq!(found.level, Level::Fail);
        assert_eq!(found.doc, DOC_COUNTERS_REJECTS);
        assert!(
            found.message.contains("cannot be read") && found.message.contains("restart"),
            "{}",
            found.message
        );
    }

    /// The record a static counter would have, holding a counter of another type: the
    /// file of a driver older than that counter, which gave the record to a client. What
    /// that counter counted is never reported as the static counter's.
    #[test]
    fn a_record_of_another_type_is_an_older_drivers_and_its_value_is_not_read() {
        let dir = TestDir::new("another-type");
        let counters = CountersFile::create(&dir.0, 256).expect("counters");
        let ring = CommandRing::create(&dir.0, 4096).expect("ring");
        let _consumer = ring.consumer(Duration::from_secs(10)).expect("consumer");
        let record = RUN_MEMBER_GIVEN_UP.record();
        counters.counter(record).expect("static").add(7);
        {
            use std::os::unix::fs::FileExt;
            let header = CountersReader::open(&dir.0).expect("opens").header();
            let offset = header.record_offset(record).expect("a record");
            let file = std::fs::OpenOptions::new()
                .write(true)
                .open(dir.0.join("counters"))
                .expect("writable");
            // The type id, four bytes after the state: one a client gave its own counter
            // (`spec/client-protocol.md`, "Commands"), no entry of counters.toml.
            file.write_at(&1000i32.to_le_bytes(), offset as u64 + 4)
                .expect("written");
        }
        let report = examine(&dir.0);
        let found = finding(&report, "run.member_given_up");
        assert_eq!(found.level, Level::Note, "{}", found.message);
        assert!(
            found.message.contains("older than doctor"),
            "{}",
            found.message
        );
        assert!(!report.to_string().contains("is 7"), "{report}");
        assert!(report.ok(), "{report}");
    }

    /// `cavalry run` started a driver for a cluster member whose start failed, and closed
    /// the driver: the member never ran, so the driver's own count is all there is, and
    /// doctor says where the reason was printed and what to do (work item 472).
    #[test]
    fn a_member_whose_start_failed_is_reported_from_the_file_a_closed_driver_left() {
        let dir = TestDir::new("member-refused");
        let counters = CountersFile::create(&dir.0, 256).expect("counters");
        let ring = CommandRing::create(&dir.0, 4096).expect("ring");
        let consumer = ring.consumer(Duration::from_secs(10)).expect("consumer");
        let report = examine(&dir.0);
        assert!(
            !report
                .findings
                .iter()
                .any(|found| found.check == "run.member_refused"),
            "nothing to say of a member whose start did not fail: {report}"
        );
        counters
            .counter(RUN_MEMBER_REFUSED.record())
            .expect("static")
            .increment();
        consumer.store_heartbeat(DRIVER_CLOSED);
        drop(counters);
        let report = examine(&dir.0);
        let found = finding(&report, "run.member_refused");
        assert_eq!(found.level, Level::Warn, "{}", found.message);
        assert!(
            found.message.starts_with(
                "run.member_refused is 1: `cavalry run` stopped this driver because its \
                 cluster member's start failed"
            ),
            "{}",
            found.message
        );
        assert!(
            found
                .message
                .contains(cavalry_proto::doc_url!("how-to/run-a-cluster"))
                && found.message.contains("start `cavalry run` again"),
            "where to read why and what to do: {}",
            found.message
        );
    }

    /// `cavalry run` gave its cluster member up and closed the driver: the count is the
    /// driver's own, so it is in the file the closed driver left, and doctor says what
    /// happened and what to do beside the finding that the driver closed.
    #[test]
    fn a_member_given_up_is_reported_from_the_file_a_closed_driver_left() {
        let dir = TestDir::new("member-given-up");
        let counters = CountersFile::create(&dir.0, 256).expect("counters");
        let ring = CommandRing::create(&dir.0, 4096).expect("ring");
        let consumer = ring.consumer(Duration::from_secs(10)).expect("consumer");
        let report = examine(&dir.0);
        assert!(
            !report
                .findings
                .iter()
                .any(|found| found.check == "run.member_given_up"),
            "nothing to say of a member that was not given up: {report}"
        );
        counters
            .counter(RUN_MEMBER_GIVEN_UP.record())
            .expect("static")
            .increment();
        consumer.store_heartbeat(DRIVER_CLOSED);
        drop(counters);
        let report = examine(&dir.0);
        assert_eq!(finding(&report, "driver-heartbeat").level, Level::Fail);
        let found = finding(&report, "run.member_given_up");
        assert_eq!(found.level, Level::Warn, "{}", found.message);
        assert!(
            found
                .message
                .starts_with("run.member_given_up is 1: `cavalry run` stopped this driver"),
            "{}",
            found.message
        );
        assert!(
            found.message.contains("start `cavalry run` again"),
            "what to do next: {}",
            found.message
        );
        assert_eq!(found.doc, DOC_COUNTERS);
    }

    #[test]
    fn the_command_ring_fill_warns_at_half() {
        let dir = TestDir::new("fill");
        let _counters = CountersFile::create(&dir.0, 256).expect("counters");
        let ring = CommandRing::create(&dir.0, 4096).expect("ring");
        let _consumer = ring.consumer(Duration::from_secs(10)).expect("consumer");
        let opened = CommandRing::open(&dir.0, true).expect("opens");
        let mut producer = opened.producer(Duration::from_secs(10)).expect("producer");
        // Records of 512 bytes, 520 aligned: three are below half of 4096, four above.
        for _ in 0..3 {
            producer
                .write(1, &[0u8; 512], now_nanos())
                .expect("written");
        }
        let report = examine(&dir.0);
        assert!(
            !report
                .findings
                .iter()
                .any(|f| f.check == "command-ring-fill"),
            "{report}"
        );
        producer
            .write(1, &[0u8; 512], now_nanos())
            .expect("written");
        let report = examine(&dir.0);
        let found = finding(&report, "command-ring-fill");
        assert_eq!(found.level, Level::Warn);
        assert!(found.message.contains("2080 of 4096"), "{}", found.message);
    }

    #[test]
    fn the_counters_file_warns_at_nine_tenths() {
        let dir = TestDir::new("nine-tenths");
        let mut counters = CountersFile::create(&dir.0, 256).expect("counters");
        let ring = CommandRing::create(&dir.0, 4096).expect("ring");
        let _consumer = ring.consumer(Duration::from_secs(10)).expect("consumer");
        let statics = COUNTERS
            .iter()
            .filter(|def| def.scope == Scope::Static)
            .count();
        // Up to 230 of 256 allocated is under nine tenths; 231 is over.
        for _ in statics..230 {
            counters
                .allocate(CLIENT_TIMED_OUT, &[], "filler")
                .expect("room");
        }
        let report = examine(&dir.0);
        assert!(
            !report.findings.iter().any(|f| f.check == "counters-file"),
            "{report}"
        );
        counters
            .allocate(CLIENT_TIMED_OUT, &[], "filler")
            .expect("room");
        let report = examine(&dir.0);
        let found = finding(&report, "counters-file");
        assert_eq!(found.level, Level::Warn);
        assert!(found.message.contains("231 of 256"), "{}", found.message);
        assert!(report.ok());
    }

    #[test]
    fn failures_come_first_in_the_report() {
        let dir = TestDir::new("order");
        let counters = CountersFile::create(&dir.0, 256).expect("counters");
        let ring = CommandRing::create(&dir.0, 4096).expect("ring");
        let consumer = ring.consumer(Duration::from_secs(10)).expect("consumer");
        counters
            .counter(CLIENT_TIMED_OUT.record())
            .expect("static")
            .increment();
        consumer.store_heartbeat(now_nanos() - 11_000_000_000);
        let report = examine(&dir.0);
        let levels: Vec<Level> = report.findings.iter().map(|f| f.level).collect();
        assert!(
            levels.contains(&Level::Fail) && levels.contains(&Level::Warn),
            "{report}"
        );
        let rank = |level: &Level| match level {
            Level::Fail => 0,
            Level::Warn => 1,
            Level::Note => 2,
        };
        assert!(
            levels
                .windows(2)
                .all(|pair| rank(&pair[0]) <= rank(&pair[1])),
            "{report}"
        );
    }

    #[test]
    fn a_ring_not_yet_ready_warns_and_a_wrong_one_fails() {
        let dir = TestDir::new("ring-state");
        let _counters = CountersFile::create(&dir.0, 256).expect("counters");
        // A zero-filled ring of a plausible length: a creator at work.
        std::fs::write(dir.0.join("command-ring"), vec![0u8; 4096 + 768]).expect("written");
        let report = examine(&dir.0);
        let found = finding(&report, "driver-heartbeat");
        assert_eq!(found.level, Level::Warn);
        assert!(found.message.contains("not ready"), "{}", found.message);
        // A ring too short to be one: not a driver's.
        std::fs::write(dir.0.join("command-ring"), vec![0u8; 100]).expect("written");
        let report = examine(&dir.0);
        let found = finding(&report, "driver-heartbeat");
        assert_eq!(found.level, Level::Fail);
        // The ring's own error names the page on what a reader rejects.
        assert_eq!(found.doc, DOC_START_AGAIN);
        for said in [
            cavalry_proto::doc_url!("reference/command-ring", "what-a-reader-rejects").to_string(),
            format!("`cavalry run --dir {} --log-dir ", dir.0.display()),
        ] {
            assert!(found.message.contains(&said), "{}", found.message);
        }
        assert!(
            found.message.contains("cannot be read"),
            "{}",
            found.message
        );
    }

    #[test]
    fn a_counters_file_not_yet_ready_warns() {
        let dir = TestDir::new("counters-not-ready");
        let _counters = CountersFile::create(&dir.0, 256).expect("counters");
        let ring = CommandRing::create(&dir.0, 4096).expect("ring");
        let _consumer = ring.consumer(Duration::from_secs(10)).expect("consumer");
        // A zero magic in a file of the right length: a creator at work.
        {
            use std::os::unix::fs::FileExt;
            let file = std::fs::OpenOptions::new()
                .write(true)
                .open(dir.0.join("counters"))
                .expect("writable");
            file.write_at(&[0u8; 8], 0).expect("written");
        }
        let report = examine(&dir.0);
        let found = finding(&report, "counters-file");
        assert_eq!(found.level, Level::Warn);
        assert_eq!(found.doc, DOC_COUNTERS_REJECTS);
        assert!(
            found.message.contains("not ready") && found.message.contains("run doctor again"),
            "{}",
            found.message
        );
        assert!(report.ok(), "a file being created does not fail: {report}");
    }

    const MOUNTINFO: &str = "\
22 28 0:21 / /proc rw,nosuid,nodev,noexec,relatime shared:5 - proc proc rw
28 1 259:2 / / rw,relatime shared:1 - ext4 /dev/nvme0n1p2 rw,errors=remount-ro
30 22 0:25 / /dev/shm rw,nosuid,nodev shared:4 - tmpfs tmpfs rw,inode64
31 28 0:30 / /mnt/with\\040space rw,relatime shared:9 - tmpfs tmpfs rw,size=1024k
32 28 0:31 / /mnt/huge rw,relatime shared:10 - hugetlbfs nodev rw,pagesize=2M
33 28 8:1 / /data rw,relatime shared:11 - xfs /dev/sda1 rw,attr2
";

    #[test]
    fn the_filesystem_under_a_directory_is_read_from_mountinfo() {
        let under = |path: &str| backing_from_mountinfo(Path::new(path), MOUNTINFO);
        assert_eq!(under("/dev/shm/cavalry-rjae"), Backing::Memory);
        assert_eq!(under("/dev/shm"), Backing::Memory);
        assert_eq!(under("/mnt/with space/cavalry"), Backing::Memory);
        assert_eq!(under("/mnt/huge/d"), Backing::Memory);
        assert_eq!(
            under("/tmp/cavalry-rjae"),
            Backing::Disk {
                fstype: "ext4".to_string(),
                mount: "/".to_string()
            }
        );
        // A mount point is a path component, not a prefix of one.
        assert_eq!(
            under("/dev/shmfoo/cavalry"),
            Backing::Disk {
                fstype: "ext4".to_string(),
                mount: "/".to_string()
            }
        );
        assert_eq!(
            under("/data/cavalry"),
            Backing::Disk {
                fstype: "xfs".to_string(),
                mount: "/data".to_string()
            }
        );
        assert_eq!(
            backing_from_mountinfo(Path::new("/x"), ""),
            Backing::Unknown
        );
        assert_eq!(
            backing_from_mountinfo(Path::new("/x"), "garbage\n"),
            Backing::Unknown
        );
        assert_eq!(unescape_mount("/a\\040b\\011c\\134d"), "/a b\tc\\d");
        assert_eq!(unescape_mount("/a\\04"), "/a\\04");
    }

    #[test]
    fn a_directory_on_disk_warns_and_names_the_variable() {
        let dir = TestDir::new("backing");
        let report = examine(&dir.0);
        let found = finding(&report, "driver-directory-backing");
        assert_eq!(
            found.doc,
            cavalry_proto::doc_url!("reference/config", "dir")
        );
        let canonical = dir.0.canonicalize().expect("exists");
        match backing(&canonical) {
            Backing::Memory => panic!("a directory in memory has no finding: {report}"),
            Backing::Disk { fstype, mount } => {
                assert_eq!(found.level, Level::Warn);
                assert!(found.message.contains("CAVALRY_DIR="), "{}", found.message);
                assert!(
                    found.message.contains(&format!("on {fstype} at {mount}")),
                    "{}",
                    found.message
                );
            }
            Backing::Unknown => {
                assert_eq!(found.level, Level::Note);
                assert!(
                    found.message.contains("cannot be read"),
                    "{}",
                    found.message
                );
            }
        }
        // The check runs only on a directory that exists, after driver-directory.
        let missing =
            std::env::temp_dir().join(format!("cavalry-doctor-nodir-{}", std::process::id()));
        let report = examine(&missing);
        assert!(
            !report
                .findings
                .iter()
                .any(|f| f.check == "driver-directory-backing"),
            "{report}"
        );
    }

    #[test]
    fn a_directory_in_memory_has_no_backing_finding() {
        // Linux hosts with /dev/shm: the default directory's filesystem is in memory.
        if !Path::new("/dev/shm").is_dir() || backing(Path::new("/dev/shm")) != Backing::Memory {
            return;
        }
        let path = PathBuf::from(format!(
            "/dev/shm/cavalry-doctor-{}-memory",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("the test directory");
        let dir = TestDir(path);
        let report = examine(&dir.0);
        assert!(
            !report
                .findings
                .iter()
                .any(|f| f.check == "driver-directory-backing"),
            "{report}"
        );
    }

    #[test]
    fn the_idle_strategy_is_judged_against_the_isolated_cpus() {
        let dir = TestDir::new("idle");
        let counters = CountersFile::create(&dir.0, 256).expect("counters");
        let ring = CommandRing::create(&dir.0, 4096).expect("ring");
        let consumer = ring.consumer(Duration::from_secs(10)).expect("consumer");
        let strategy = counters
            .counter(IDLE_STRATEGY_COUNTER.record())
            .expect("static");
        let idle = |report: &Report| {
            report
                .findings
                .iter()
                .find(|f| f.check == "conductor-idle-strategy")
                .cloned()
        };
        let isolated = isolated_cpus();

        strategy.set(IdleStrategy::BusySpin.counter_value());
        let report = examine(&dir.0);
        match (&isolated, idle(&report)) {
            (None, Some(found)) => {
                assert_eq!(found.level, Level::Warn);
                assert!(
                    found
                        .message
                        .contains("CAVALRY_CONDUCTOR_IDLE_STRATEGY=backoff"),
                    "{}",
                    found.message
                );
                assert_eq!(
                    found.doc,
                    cavalry_proto::doc_url!("reference/config", "conductoridlestrategy")
                );
                assert!(report.ok(), "a warning does not fail: {report}");
            }
            (Some(_), None) => {}
            (isolated, found) => panic!("isolated {isolated:?}, finding {found:?}: {report}"),
        }

        strategy.set(IdleStrategy::Backoff.counter_value());
        let report = examine(&dir.0);
        match (&isolated, idle(&report)) {
            (None, None) => {}
            (Some(cpus), Some(found)) => {
                assert_eq!(found.level, Level::Note);
                assert!(found.message.contains(cpus), "{}", found.message);
                assert!(
                    found
                        .message
                        .contains("CAVALRY_CONDUCTOR_IDLE_STRATEGY=busy-spin"),
                    "{}",
                    found.message
                );
            }
            (isolated, found) => panic!("isolated {isolated:?}, finding {found:?}: {report}"),
        }

        strategy.set(7);
        let report = examine(&dir.0);
        let found = idle(&report).expect("a value doctor does not know is a finding");
        assert_eq!(found.level, Level::Warn);
        assert!(found.message.contains("does not know"), "{}", found.message);

        // A stopped driver's strategy is nothing to act on: the check does not run.
        consumer.close();
        let report = examine(&dir.0);
        assert!(idle(&report).is_none(), "{report}");
    }

    #[test]
    fn a_full_counters_file_fails() {
        let dir = TestDir::new("full");
        let mut counters = CountersFile::create(&dir.0, 256).expect("counters");
        let ring = CommandRing::create(&dir.0, 4096).expect("ring");
        let _consumer = ring.consumer(Duration::from_secs(10)).expect("consumer");
        let mut n = 0;
        while counters.allocate(CLIENT_TIMED_OUT, &[], "filler").is_ok() {
            n += 1;
            assert!(n < 256);
        }
        let report = examine(&dir.0);
        let found = finding(&report, "counters-file");
        assert_eq!(found.level, Level::Fail);
        assert!(
            found.message.contains("counter allocations were refused"),
            "{}",
            found.message
        );
    }

    const MIB: u64 = 1024 * 1024;
    const SEGMENT: i64 = cavalry_log::layout::SEGMENT_FILE_LENGTH as i64;

    /// A catalog of three recordings: 0 stopped 4096 bytes into its fourth segment, 1
    /// stopped after three with its first purged, and 2 live.
    fn catalog_with_three(dir: &TestDir) -> PathBuf {
        let log_dir = dir.0.join("log");
        std::fs::create_dir_all(&log_dir).expect("the log directory");
        let now = now_nanos();
        let mut catalog = CatalogWriter::open(&log_dir, now).expect("the catalog");
        for recording_id in 0..3 {
            catalog
                .add(&Recording {
                    recording_id,
                    start_timestamp: now,
                    start_position: 0,
                    initial_term_id: 1,
                    term_length: 65536,
                    mtu_length: 1408,
                    session_id: 1,
                    stream_id: 1001,
                    channel: "cavalry:ipc",
                    source_identity: "cavalry:ipc",
                })
                .expect("a slot");
        }
        catalog
            .stop(0, 3 * SEGMENT + 4096, now + 1)
            .expect("stopped");
        catalog.stop(1, 3 * SEGMENT, now + 1).expect("stopped");
        catalog.retain(1, SEGMENT).expect("purged");
        log_dir
    }

    fn messages<'a>(findings: &'a [Finding], check: &str) -> Vec<&'a str> {
        findings
            .iter()
            .filter(|finding| finding.check == check)
            .map(|finding| finding.message.as_str())
            .collect()
    }

    #[test]
    fn a_driver_directory_with_less_room_than_a_log_warns_before_a_refusal() {
        let dir = Path::new("/dev/shm/cavalry-room");
        assert_eq!(ipc_log_bytes(), 201_330_688);

        // A container's /dev/shm as Docker makes it: 64 MiB in all, which holds no
        // such log even when it is empty.
        let mut findings = Vec::new();
        let container = Some(Filesystem {
            total: 64 * MIB,
            free: 64 * MIB,
        });
        assert_eq!(room_check(dir, container, &mut findings), 1);
        let found = messages(&findings, "driver-directory-room");
        assert_eq!(found.len(), 1, "{findings:?}");
        assert_eq!(
            found[0],
            "the filesystem under the driver directory /dev/shm/cavalry-room is 64 MiB in \
             all, and the log of one cavalry:ipc publication takes 192 MiB and 4 KiB: the \
             driver refuses every one with error code 12, and a cluster member's service \
             asks for one when it starts; where this is a container's /dev/shm, which \
             Docker makes 64 MiB unless it is told otherwise, start the container with a \
             larger one, --shm-size=1g; or set CAVALRY_DIR=<a directory on a filesystem \
             with room> for the driver and its clients"
        );
        assert_eq!(findings[0].level, Level::Warn);
        assert_eq!(findings[0].doc, DOC_DIRECTORY_ROOM);

        // A filesystem that could hold one and has not the room for the next.
        let mut findings = Vec::new();
        let taken = Some(Filesystem {
            total: 256 * MIB,
            free: 148 * MIB,
        });
        assert_eq!(room_check(dir, taken, &mut findings), 1);
        let found = messages(&findings, "driver-directory-room");
        assert_eq!(found.len(), 1, "{findings:?}");
        assert_eq!(
            found[0],
            "the filesystem under the driver directory /dev/shm/cavalry-room has 148 MiB \
             free of 256 MiB, and the log of one cavalry:ipc publication takes 192 MiB and \
             4 KiB: the driver refuses the next one with error code 12 and counts it in \
             driver.log_create_failed; close publications that are not used, give the \
             filesystem room, or set CAVALRY_DIR=<a directory on a filesystem with room> \
             for the driver and its clients"
        );

        // One byte short of a log is short.
        let mut findings = Vec::new();
        let short = Some(Filesystem {
            total: 1024 * MIB,
            free: ipc_log_bytes() - 1,
        });
        room_check(dir, short, &mut findings);
        assert_eq!(findings.len(), 1, "{findings:?}");
    }

    #[test]
    fn a_driver_directory_with_room_for_a_log_has_no_room_finding() {
        let dir = Path::new("/dev/shm/cavalry-room");
        let mut findings = Vec::new();
        // Exactly a log's room, more than it, and a filesystem that could not be read.
        let exactly = Some(Filesystem {
            total: 1024 * MIB,
            free: ipc_log_bytes(),
        });
        let plenty = Some(Filesystem {
            total: 16 * 1024 * MIB,
            free: 8 * 1024 * MIB,
        });
        assert_eq!(room_check(dir, exactly, &mut findings), 1);
        assert_eq!(room_check(dir, plenty, &mut findings), 1);
        assert_eq!(room_check(dir, None, &mut findings), 1);
        // A tmpfs with no size, and a ramfs, report no blocks at all: that is no
        // size to be short of, and the driver creates a log there.
        let unsized_tmpfs = Some(Filesystem { total: 0, free: 0 });
        assert_eq!(room_check(dir, unsized_tmpfs, &mut findings), 1);
        assert!(findings.is_empty(), "{findings:?}");

        // And on the test's own directory, which has the room wherever the tests
        // run: the whole report holds neither finding, for the directory and for one
        // under it that does not exist yet. That the checks run where there is no
        // room is `just shm-exhaustion`'s test, below; elsewhere than on Linux they
        // do not run at all.
        let own = TestDir::new("room");
        let has_room = filesystem_bytes(&own.0).is_none_or(|said| said.free >= ipc_log_bytes());
        for dir in [own.0.clone(), own.0.join("not-yet")] {
            let report = examine(&dir);
            if has_room {
                assert!(
                    !report
                        .findings
                        .iter()
                        .any(|f| f.check == "driver-directory-room"
                            || f.check == "driver-memory-limit"),
                    "{report}"
                );
            }
        }
    }

    /// Where `just shm-exhaustion` names a directory on a small tmpfs, 64 MiB in CI:
    /// the one test that needs a filesystem with no room for a log runs there.
    const FULL_DIR: &str = "CAVALRY_CONTROL_TEST_FULL_DIR";

    #[test]
    #[ignore = "needs a directory on a tmpfs smaller than a log: just shm-exhaustion <dir>"]
    fn doctor_says_that_a_filesystem_smaller_than_a_log_holds_none() {
        let root =
            PathBuf::from(std::env::var(FULL_DIR).expect("it names a directory on a small tmpfs"));
        std::fs::create_dir_all(&root).expect("the directory");
        let said = filesystem_bytes(&root).expect("the filesystem is read");
        assert!(
            said.total > 0 && said.total < ipc_log_bytes(),
            "{} is on a filesystem of {} bytes, which is not smaller than a log",
            root.display(),
            said.total
        );
        // The whole of doctor, for a directory that is there and for one that a driver
        // has not created yet: each report has the one line, and it says the size.
        for dir in [root.clone(), root.join("not-yet").join("cavalry")] {
            let report = examine(&dir);
            let found: Vec<&Finding> = report
                .findings
                .iter()
                .filter(|finding| finding.check == "driver-directory-room")
                .collect();
            assert_eq!(found.len(), 1, "{report}");
            assert_eq!(found[0].level, Level::Warn);
            assert!(
                found[0].message.contains(&format!(
                    "the filesystem under the driver directory {} is {} MiB in all",
                    dir.display(),
                    said.total / MIB
                )),
                "{report}"
            );
            assert!(
                found[0]
                    .message
                    .contains("the driver refuses every one with error code 12"),
                "{report}"
            );
        }
    }

    #[test]
    fn a_missing_driver_directory_is_read_where_the_driver_will_create_it() {
        let own = TestDir::new("nearest");
        assert_eq!(nearest_existing(&own.0), Some(own.0.as_path()));
        assert_eq!(
            nearest_existing(&own.0.join("not-yet")),
            Some(own.0.as_path())
        );
        assert_eq!(
            nearest_existing(&own.0.join("not-yet").join("nor-this")),
            Some(own.0.as_path())
        );
        // A file is not a directory a driver directory can be under.
        let file = own.0.join("a-file");
        std::fs::write(&file, b"x").expect("the file");
        assert_eq!(
            nearest_existing(&file.join("under-it")),
            Some(own.0.as_path())
        );
        // A relative path that does not exist yet is relative to the working
        // directory, which is there.
        assert_eq!(
            nearest_existing(Path::new("cavalry-doctor-not-yet")),
            Some(Path::new("."))
        );
        assert_eq!(
            nearest_existing(Path::new("cavalry-doctor-not-yet/nor-this")),
            Some(Path::new("."))
        );
        // The filesystem is read in this process, and says a size and no more free
        // than it.
        let said = filesystem_bytes(&own.0).expect("statvfs answers here");
        assert!(said.total > 0 && said.free <= said.total, "{said:?}");
        assert_eq!(filesystem_bytes(&own.0.join("not-yet")), None);
    }

    #[test]
    fn a_memory_limit_below_a_log_warns_and_one_at_or_above_it_does_not() {
        let dir = Path::new("/dev/shm/cavalry-limit");
        let mut findings = Vec::new();
        assert_eq!(
            memory_limit_check(dir, Some((4242, 128 * MIB)), &mut findings),
            1
        );
        let found = messages(&findings, "driver-memory-limit");
        assert_eq!(found.len(), 1, "{findings:?}");
        assert_eq!(
            found[0],
            "the control group of the driver at /dev/shm/cavalry-limit (pid 4242) has a \
             memory limit of 128 MiB, and the log of one cavalry:ipc publication takes 192 \
             MiB and 4 KiB of it, the directory being in memory: the kernel can kill a \
             process of the group when the driver creates one, and the driver refuses \
             nothing first; raise the limit, --memory with Docker, above what the driver's \
             logs take together with the group's processes"
        );
        assert_eq!(findings[0].level, Level::Warn);
        assert_eq!(findings[0].doc, DOC_DIRECTORY_ROOM);

        // One byte short of a log is short.
        let mut findings = Vec::new();
        memory_limit_check(dir, Some((4242, ipc_log_bytes() - 1)), &mut findings);
        assert_eq!(findings.len(), 1, "{findings:?}");

        // A limit of a log's length or more, version 1's number for no limit, no
        // limit, and a driver that is not seen.
        let mut findings = Vec::new();
        memory_limit_check(dir, Some((4242, ipc_log_bytes())), &mut findings);
        memory_limit_check(dir, Some((4242, 4 * 1024 * MIB)), &mut findings);
        memory_limit_check(dir, Some((4242, 9_223_372_036_854_771_712)), &mut findings);
        assert_eq!(memory_limit_check(dir, None, &mut findings), 1);
        assert!(findings.is_empty(), "{findings:?}");
    }

    #[test]
    fn a_process_memory_group_is_read_from_its_membership() {
        // Version 2 alone: one line, the root group of a container's own namespace
        // or a path on a host.
        assert_eq!(MemoryGroup::of("0::/\n"), Some(MemoryGroup::Unified("/")));
        assert_eq!(
            MemoryGroup::of("0::/system.slice/docker-0123abcd.scope\n"),
            Some(MemoryGroup::Unified("/system.slice/docker-0123abcd.scope"))
        );
        // Version 1: the line whose controllers name memory, alone or among others,
        // wherever it stands, and beside a version 2 line on a host with both.
        assert_eq!(
            MemoryGroup::of("12:pids:/a\n7:memory:/docker/0123\n1:name=systemd:/b\n"),
            Some(MemoryGroup::Legacy("/docker/0123"))
        );
        assert_eq!(
            MemoryGroup::of("4:cpu,cpuacct:/a\n3:hugetlb,memory:/kubepods/pod1\n0::/c\n"),
            Some(MemoryGroup::Legacy("/kubepods/pod1"))
        );
        // A host with both whose memory controller is in version 2.
        assert_eq!(
            MemoryGroup::of("1:name=systemd:/user.slice\n0::/user.slice\n"),
            Some(MemoryGroup::Unified("/user.slice"))
        );
        // A controller whose name only holds the word, nothing, and a path that does
        // not begin at the root.
        assert_eq!(MemoryGroup::of("5:memory_x:/a\n"), None);
        assert_eq!(MemoryGroup::of(""), None);
        assert_eq!(MemoryGroup::of("0::relative\n"), None);
        assert_eq!(MemoryGroup::of("7:memory:relative\n"), None);
    }

    #[test]
    fn each_versions_limit_is_read_at_its_own_place() {
        assert_eq!(
            MemoryGroup::Unified("/a/b").place(),
            ("/sys/fs/cgroup", "/a/b", "memory.max")
        );
        assert_eq!(
            MemoryGroup::Legacy("/docker/0123").place(),
            (
                "/sys/fs/cgroup/memory",
                "/docker/0123",
                "memory.limit_in_bytes"
            )
        );
    }

    #[test]
    fn a_groups_memory_limit_is_the_lowest_of_its_own_and_its_parents() {
        let root = TestDir::new("cgroup");
        let group = |path: &str, file: &str, limit: &str| {
            let dir = root.0.join(path);
            std::fs::create_dir_all(&dir).expect("the group");
            std::fs::write(dir.join(file), limit).expect("its limit");
        };
        let max = "memory.max";
        group("kubepods", max, "max\n");
        group("kubepods/pod1", max, "134217728\n");
        group("kubepods/pod1/driver", max, "max\n");
        group("kubepods/pod2", max, "4294967296\n");
        group("kubepods/pod2/driver", max, "268435456\n");
        group("free/driver", max, "max\n");
        group("odd", max, "a lot\n");
        group("user/doctor", max, "max\n");

        // A host: doctor's own group is under the mount, which shows the hierarchy
        // from its top. The parent's limit binds a child that has none; a child's
        // lower one is its own; no limit anywhere, a file that is not a number and a
        // group that is not there are none.
        let under = |group: &str| memory_limit_under(&root.0, "/user/doctor", group, max);
        assert_eq!(under("/kubepods/pod1/driver"), Some(134_217_728));
        assert_eq!(under("/kubepods/pod2/driver"), Some(268_435_456));
        assert_eq!(under("/kubepods/pod2"), Some(4_294_967_296));
        assert_eq!(under("/free/driver"), None);
        assert_eq!(under("/odd"), None);
        assert_eq!(under("/absent"), None);
        assert_eq!(under("/"), None);
        // A path that leaves the hierarchy is not followed, the driver's or doctor's.
        assert_eq!(under("/kubepods/../kubepods/pod1"), None);
        assert_eq!(
            memory_limit_under(&root.0, "/user/../user/doctor", "/kubepods/pod1", max),
            None
        );

        // Version 1's file, in the same tree: its number for no limit is a number,
        // and the lowest is still the one that binds.
        let legacy = "memory.limit_in_bytes";
        group("kubepods", legacy, "9223372036854771712\n");
        group("kubepods/pod1", legacy, "9223372036854771712\n");
        group("kubepods/pod1/driver", legacy, "104857600\n");
        let under_legacy = |group: &str| memory_limit_under(&root.0, "/user/doctor", group, legacy);
        assert_eq!(under_legacy("/kubepods/pod1/driver"), Some(104_857_600));
        assert_eq!(
            under_legacy("/kubepods/pod1"),
            Some(9_223_372_036_854_771_712)
        );
        // The other version's file is not read for it.
        assert_eq!(under_legacy("/free/driver"), None);
    }

    #[test]
    fn a_containers_limit_is_read_at_the_top_of_its_own_mount_and_never_for_another() {
        // A container with a control group namespace of its own: every process in it
        // reads `/` for its group, and the mount's top holds the container's limit.
        let root = TestDir::new("cgroup-namespace");
        let max = "memory.max";
        std::fs::write(root.0.join(max), "134217728\n").expect("the top's limit");
        assert_eq!(
            memory_limit_under(&root.0, "/", "/", max),
            Some(134_217_728)
        );
        // A driver that another namespace holds reads as a path that leaves this one.
        assert_eq!(memory_limit_under(&root.0, "/", "/../0123", max), None);

        // A container with no such namespace, as with version 1: the paths are the
        // host's, and the mount shows doctor's own group at its top. A driver in
        // that group, or in one under it, is read there.
        let root = TestDir::new("cgroup-bound");
        let legacy = "memory.limit_in_bytes";
        std::fs::write(root.0.join(legacy), "134217728\n").expect("the top's limit");
        std::fs::create_dir_all(root.0.join("inner")).expect("a group under it");
        std::fs::write(root.0.join("inner").join(legacy), "67108864\n").expect("its limit");
        let own = "/docker/doctors";
        assert_eq!(
            memory_limit_under(&root.0, own, "/docker/doctors", legacy),
            Some(134_217_728)
        );
        assert_eq!(
            memory_limit_under(&root.0, own, "/docker/doctors/inner", legacy),
            Some(67_108_864)
        );
        // A driver in another container, seen through a shared pid namespace, is not
        // in this mount: doctor's own limit is not said to be the driver's.
        assert_eq!(
            memory_limit_under(&root.0, own, "/docker/drivers", legacy),
            None
        );
        assert_eq!(memory_limit_under(&root.0, own, "/docker", legacy), None);
        assert_eq!(memory_limit_under(&root.0, own, "/", legacy), None);
    }

    #[test]
    fn a_limit_is_read_for_a_driver_that_is_seen_on_a_directory_in_memory() {
        let disk = Backing::Disk {
            fstype: "ext4".to_string(),
            mount: "/".to_string(),
        };
        let limit = |pid: u32| {
            assert_eq!(pid, 4242);
            Some(128 * MIB)
        };
        assert_eq!(
            limit_of_a_driver_in_memory(&Backing::Memory, Some(4242), limit),
            Some((4242, 128 * MIB))
        );
        // A directory on a device, and one that cannot be told, have none, whatever
        // the group's limit is; nor has a driver that is not seen, or a group with no
        // limit.
        assert_eq!(limit_of_a_driver_in_memory(&disk, Some(4242), limit), None);
        assert_eq!(
            limit_of_a_driver_in_memory(&Backing::Unknown, Some(4242), limit),
            None
        );
        assert_eq!(
            limit_of_a_driver_in_memory(&Backing::Memory, None, limit),
            None
        );
        assert_eq!(
            limit_of_a_driver_in_memory(&Backing::Memory, Some(4242), |_| None),
            None
        );
    }

    #[test]
    fn the_drivers_pid_is_the_holder_of_its_directorys_lock() {
        let dir = TestDir::new("holder");
        // Nobody holds it: no driver is seen, on any system.
        assert_eq!(driver_pid(&dir.0), None);
        assert_eq!(driver_memory_limit(&dir.0), None);
        // This process takes the lock a driver takes, on the directory itself.
        let lock = std::fs::File::open(&dir.0).expect("the directory opens");
        lock.try_lock().expect("nobody else holds it");
        if cfg!(target_os = "linux") {
            assert_eq!(driver_pid(&dir.0), Some(std::process::id()));
        } else {
            // Only Linux lists a lock's holder.
            assert_eq!(driver_pid(&dir.0), None);
        }
        drop(lock);
    }

    /// The driver directory that the checks below are given as the one doctor read.
    const DRIVER: &str = "/dev/shm/cavalry-of-another-shell";

    /// Every command that a finding prints and that stops, cuts or deletes a recording
    /// names the driver that doctor read, so that, typed in a shell whose own driver is
    /// another, it does not reach that one's recording of the same id (work item 930).
    #[test]
    fn every_printed_command_that_stops_cuts_or_deletes_names_the_driver_it_read() {
        let dir = TestDir::new("printed-commands");
        let log_dir = catalog_with_three(&dir);
        let small = Some(Filesystem {
            total: 300 * MIB,
            free: 10 * MIB,
        });
        // A path from where doctor ran is printed from the root.
        let from_here = Path::new("a-driver-of-this-folder");
        let from_root = std::env::current_dir()
            .expect("a working directory")
            .join(from_here);
        for (read, printed) in [
            (Path::new(DRIVER), PathBuf::from(DRIVER)),
            (from_here, from_root),
        ] {
            let mut findings = Vec::new();
            low_space_check(read, &log_dir, false, small, &mut findings);
            let live = [(7, 400 * MIB as i64)];
            over_half_checks(
                read,
                &log_dir,
                small,
                &live,
                &MemberLog::None,
                &mut findings,
            );
            // Recording 1 holds an older snapshot of a member's, which may be deleted.
            let members = TestDir::new("printed-commands-member");
            let members_log = with_a_members_log(&members);
            list_snapshots(&members_log, [(1, 640), (9, 1280)]);
            older_snapshots_check(read, &members_log, &mut findings);

            let commands: Vec<&str> = findings
                .iter()
                .flat_map(|finding| finding.message.split('`').skip(1).step_by(2))
                .filter(|code| {
                    ["--stop", "--truncate", "--purge", "--delete"]
                        .iter()
                        .any(|cut| code.contains(cut))
                })
                .collect();
            for cut in [
                "--stop 7",
                "--purge 7",
                "--purge 0",
                "--delete 0",
                "--delete 1",
            ] {
                assert!(
                    commands.iter().any(|command| command.contains(cut)),
                    "no finding printed {cut}: {commands:#?}"
                );
            }
            // Before what it does, so that no cut of the text leaves that without it.
            let named = format!("cavalry record --dir {} ", printed.display());
            for command in commands {
                assert!(
                    command.starts_with(&named),
                    "a shell's own driver can take `{command}`, which does not begin `{named}`"
                );
            }
        }
    }

    #[test]
    fn low_free_space_names_the_stopped_recording_a_purge_frees_the_most_of() {
        let dir = TestDir::new("low-space");
        let log_dir = catalog_with_three(&dir);
        let mut findings = Vec::new();
        let low = Some(Filesystem {
            total: 100 * 1024 * MIB,
            free: 5 * 1024 * MIB,
        });
        assert_eq!(
            low_space_check(Path::new(DRIVER), &log_dir, false, low, &mut findings),
            1
        );
        let found = messages(&findings, "log-directory-space");
        assert_eq!(found.len(), 1, "{findings:?}");
        assert_eq!(
            found[0],
            format!(
                "the filesystem under {} has 5120 MiB free of 102400 MiB, under a tenth: \
                 recording 0 holds the most segment files a purge frees, 3 of 128 MiB; \
                 `cavalry record --dir {DRIVER} --log-dir {} --purge 0 --before {}` removes the 3 \
                 segment files before that position, the highest segment base at or below its stop, \
                 384 MiB, and `cavalry record --dir {DRIVER} --log-dir {} --delete 0` removes every \
                 file of it",
                log_dir.display(),
                log_dir.display(),
                3 * SEGMENT,
                log_dir.display()
            )
        );
        assert_eq!(findings[0].level, Level::Warn);
        assert_eq!(findings[0].doc, DOC_RECORDING_COMMANDS);

        // A tenth free, or the filesystem unknown, is no finding.
        let mut findings = Vec::new();
        let enough = Some(Filesystem {
            total: 100 * 1024 * MIB,
            free: 10 * 1024 * MIB,
        });
        assert_eq!(
            low_space_check(Path::new(DRIVER), &log_dir, false, enough, &mut findings),
            1
        );
        assert_eq!(
            low_space_check(Path::new(DRIVER), &log_dir, false, None, &mut findings),
            1
        );
        assert!(findings.is_empty(), "{findings:?}");

        // With nothing to purge, the finding says so and names the key.
        let empty = TestDir::new("low-space-empty");
        let mut findings = Vec::new();
        low_space_check(Path::new(DRIVER), &empty.0, false, low, &mut findings);
        let found = messages(&findings, "log-directory-space");
        assert_eq!(found.len(), 1, "{findings:?}");
        assert!(
            found[0].contains("no stopped recording holds a segment file a purge frees"),
            "{}",
            found[0]
        );
        assert!(found[0].contains(LOG_DIR_KEY.env), "{}", found[0]);
    }

    /// The commands that cut a recording, which no finding names for a member's log.
    const CUTS: [&str; 5] = [
        "--stop",
        "--truncate",
        "--purge",
        "--delete",
        LOG_DIR_KEY.env,
    ];

    /// [`catalog_with_three`], with recording 0 in the list of cluster member 1's log.
    fn with_a_members_log(dir: &TestDir) -> PathBuf {
        let log_dir = catalog_with_three(dir);
        cavalry_log::recordings::RecordingsFile::open(&log_dir, 1)
            .expect("the list")
            .write(
                0,
                [cavalry_log::recordings::ListedRecording {
                    recording_id: 0,
                    start_position: 0,
                }],
            )
            .expect("written");
        log_dir
    }

    #[test]
    fn no_finding_names_a_command_that_cuts_a_members_log() {
        let dir = TestDir::new("members-log");
        let log_dir = with_a_members_log(&dir);
        let small = Some(Filesystem {
            total: 600 * MIB,
            free: 10 * MIB,
        });
        // Recording 0 stopped, and as the live one; recording 7 is another program's.
        let live = [(0, 400 * MIB as i64), (7, 400 * MIB as i64)];
        let mut findings = Vec::new();
        let member_log = MemberLog::read(&log_dir, true);
        over_half_checks(
            Path::new(DRIVER),
            &log_dir,
            small,
            &live,
            &member_log,
            &mut findings,
        );
        let found: Vec<_> = findings
            .iter()
            .filter(|finding| finding.check == "recording-over-half")
            .collect();
        assert_eq!(found.len(), 3, "{findings:?}");
        for finding in [found[0], found[2]] {
            assert!(
                finding
                    .message
                    .contains("part of cluster member 1's log or snapshots"),
                "{}",
                finding.message
            );
            for cut in CUTS {
                assert!(!finding.message.contains(cut), "{}", finding.message);
            }
            assert_eq!(finding.doc, DOC_MEMBERS_DISK);
        }
        assert!(
            found[1]
                .message
                .contains(&format!("`cavalry record --dir {DRIVER} --stop 7`")),
            "{}",
            found[1].message
        );

        // Low space: another program's recording is named before the member's larger one.
        let mut findings = Vec::new();
        low_space_check(Path::new(DRIVER), &log_dir, false, small, &mut findings);
        let found = messages(&findings, "log-directory-space");
        assert!(found[0].contains("--purge 1 --before"), "{}", found[0]);
        assert!(!found[0].contains("--delete 0"), "{}", found[0]);
        // Recording 1 holds a snapshot of the member's: then it is the member's too.
        snapshots::SnapshotsFile::open(&log_dir, 1)
            .expect("the list")
            .list(snapshots::ListedSnapshot {
                recording_id: 1,
                leadership_term_id: 0,
                term_base_log_position: 0,
                log_position: 640,
                timestamp: 1,
                service_id: snapshots::CONSENSUS_MODULE,
            })
            .expect("listed");
        assert!(MemberLog::read(&log_dir, true).holds(1));
        let mut findings = Vec::new();
        low_space_check(Path::new(DRIVER), &log_dir, false, small, &mut findings);
        let found = messages(&findings, "log-directory-space");
        for cut in CUTS {
            assert!(!found[0].contains(cut), "{}", found[0]);
        }
        // And with nothing else to free, the member's is named with no command.
        CatalogWriter::open(&log_dir, now_nanos())
            .expect("the catalog")
            .delete(1)
            .expect("deleted");
        let mut findings = Vec::new();
        low_space_check(Path::new(DRIVER), &log_dir, false, small, &mut findings);
        let found = messages(&findings, "log-directory-space");
        assert!(
            found[0].contains("stopped recording 0 holds 3"),
            "{}",
            found[0]
        );
        for cut in CUTS {
            assert!(!found[0].contains(cut), "{}", found[0]);
        }
        assert_eq!(findings[0].doc, DOC_MEMBERS_DISK);
    }

    /// A member whose whole log is one live recording has nothing stopped to name. It is
    /// not sent to an empty log directory, on which it would have lost its log.
    #[test]
    fn low_space_under_a_members_live_log_names_no_other_directory() {
        let dir = TestDir::new("members-live-log");
        let log_dir = with_a_members_log(&dir);
        let mut catalog = CatalogWriter::open(&log_dir, now_nanos()).expect("the catalog");
        for stopped in [0, 1] {
            catalog.delete(stopped).expect("deleted");
        }
        drop(catalog);
        let low = Some(Filesystem {
            total: 600 * MIB,
            free: 10 * MIB,
        });
        let mut findings = Vec::new();
        low_space_check(Path::new(DRIVER), &log_dir, false, low, &mut findings);
        let found = messages(&findings, "log-directory-space");
        assert_eq!(found.len(), 1, "{findings:?}");
        assert!(!found[0].contains(LOG_DIR_KEY.env), "{}", found[0]);
        assert!(found[0].contains("to a larger disk"), "{}", found[0]);
        assert_eq!(findings[0].doc, DOC_MEMBERS_DISK);
    }

    /// One recording gets one advice: an older snapshot can go, and the two lines on room
    /// send to the line that names it.
    #[test]
    fn an_older_snapshot_is_not_called_one_that_must_stay() {
        let dir = TestDir::new("older-and-large");
        let log_dir = with_a_members_log(&dir);
        let mut catalog = CatalogWriter::open(&log_dir, now_nanos()).expect("the catalog");
        catalog.delete(0).expect("deleted");
        drop(catalog);
        // Recording 1, of two whole segment files, holds the older one.
        list_snapshots(&log_dir, [(1, 640), (9, 1280)]);
        let small = Some(Filesystem {
            total: 300 * MIB,
            free: 10 * MIB,
        });
        let mut findings = Vec::new();
        low_space_check(Path::new(DRIVER), &log_dir, false, small, &mut findings);
        let member_log = MemberLog::read(&log_dir, true);
        over_half_checks(
            Path::new(DRIVER),
            &log_dir,
            small,
            &[],
            &member_log,
            &mut findings,
        );
        for check in ["log-directory-space", "recording-over-half"] {
            let found = messages(&findings, check);
            assert_eq!(found.len(), 1, "{check}: {findings:?}");
            assert!(found[0].contains("recording 1 "), "{}", found[0]);
            assert!(!found[0].contains("not to be cut"), "{}", found[0]);
            assert!(found[0].contains("log-directory-snapshots"), "{}", found[0]);
        }
    }

    /// Lists snapshots of the member's own state: a recording and its log position each.
    fn list_snapshots(log_dir: &Path, listed: [(i64, i64); 2]) {
        let mut file = snapshots::SnapshotsFile::open(log_dir, 1).expect("the list");
        for (recording_id, log_position) in listed {
            file.list(snapshots::ListedSnapshot {
                recording_id,
                leadership_term_id: 0,
                term_base_log_position: 0,
                log_position,
                timestamp: 1,
                service_id: snapshots::CONSENSUS_MODULE,
            })
            .expect("listed");
        }
    }

    /// What a finding on a member's log directory must not say: another log directory or
    /// an empty one, where the member has lost its log; an older copy of this one, on which
    /// it votes without what it acknowledged since; and a cut (ADR 0215).
    const AGAINST_A_MEMBER: [&str; 9] = [
        LOG_DIR_KEY.env,
        "`--log-dir`",
        "a new directory",
        "an empty",
        "backup",
        "--stop",
        "--truncate",
        "--purge",
        "`purge segments`",
    ];

    /// Whose the log directory is that the test below brings the findings about on.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum Whose {
        /// No member runs on the driver, and none has a list there.
        Nobodys,
        /// A member's, by its list.
        Members,
        /// The driver hosts a member, and the directory has no list of it: the default one,
        /// where the member was given another.
        BesideAMember,
    }

    /// Each finding on a log directory and its recordings that exists today, brought about:
    /// beside no member, where it says what it always did, and on a member's directory or
    /// beside a member, where none may say one of [`AGAINST_A_MEMBER`]. A static counter's
    /// text that is added with such a word fails here by itself. Another new finding does so
    /// only when it is brought about here too.
    #[test]
    fn no_finding_sends_a_member_away_from_its_log() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDir::new("away");
        let mut long = dir.0.join("l");
        while long.as_os_str().len() <= cavalry_log::recorder::LOG_DIR_PATH_LIMIT {
            long = long.join("a-name-that-makes-the-path-long");
        }
        let all = |whose: Whose| {
            let hosted = whose != Whose::Nobodys;
            let place = TestDir(long.join(format!("{whose:?}")));
            let log_dir = if whose == Whose::Members {
                // Recording 0 is of its log, and 1 holds an older snapshot: no recording of
                // another program, which may be cut.
                let log_dir = with_a_members_log(&place);
                list_snapshots(&log_dir, [(1, 640), (9, 1280)]);
                log_dir
            } else {
                catalog_with_three(&place)
            };
            let mut findings = Vec::new();
            // The two places that a directory can be on and should not, and one with no room.
            let small = || {
                Some(Filesystem {
                    total: 300 * MIB,
                    free: 10 * MIB,
                })
            };
            let overlay = Backing::Disk {
                fstype: "overlay".to_string(),
                mount: "/".to_string(),
            };
            let mode = |mode| {
                std::fs::set_permissions(&log_dir, std::fs::Permissions::from_mode(mode))
                    .expect("the mode");
            };
            mode(0o500);
            log_directory_checks_on(
                Path::new(DRIVER),
                &log_dir,
                hosted,
                Backing::Memory,
                small(),
                &mut findings,
            );
            log_directory_checks_on(
                Path::new(DRIVER),
                &log_dir,
                hosted,
                overlay,
                None,
                &mut findings,
            );
            mode(0o700);
            let member_log = MemberLog::read(&log_dir, hosted);
            let live = [(0, 400 * MIB as i64)];
            over_half_checks(
                Path::new(DRIVER),
                &log_dir,
                small(),
                &live,
                &member_log,
                &mut findings,
            );
            // No stopped recording at all, as under a member's one live recording.
            let mut catalog = CatalogWriter::open(&log_dir, now_nanos()).expect("the catalog");
            catalog.delete(0).expect("deleted");
            catalog.delete(1).expect("deleted");
            drop(catalog);
            low_space_check(Path::new(DRIVER), &log_dir, hosted, small(), &mut findings);
            // Every static counter that has a text.
            std::fs::create_dir_all(&place.0).expect("the driver directory");
            let mut counters = CountersFile::create(&place.0, 256).expect("counters");
            let ring = CommandRing::create(&place.0, 4096).expect("ring");
            let _consumer = ring.consumer(Duration::from_secs(10)).expect("consumer");
            for def in COUNTERS
                .iter()
                .filter(|def| def.scope == Scope::Static && !def.doctor.is_empty())
            {
                counters
                    .counter(def.id.record())
                    .expect("static")
                    .store_release(1);
            }
            let _role = hosted.then(|| {
                counters
                    .allocate(CLUSTER_ROLE, &1i32.to_le_bytes(), "cluster.role 1")
                    .expect("the member's role")
            });
            findings.extend(examine_with(&place.0, Some(&log_dir)).findings);
            findings
        };
        let against = |finding: &&Finding| {
            AGAINST_A_MEMBER
                .iter()
                .any(|word| finding.message.contains(word))
        };
        let named = |findings: &[Finding]| -> Vec<String> {
            let mut named: Vec<String> = findings
                .iter()
                .filter(against)
                .map(|finding| format!("{}: {}", finding.check, finding.message))
                .collect();
            named.sort_unstable();
            named.dedup();
            named
        };
        for whose in [Whose::Nobodys, Whose::Members, Whose::BesideAMember] {
            let findings = all(whose);
            // Each of them is there, so that none passes because it was not brought about.
            for (check, least) in [
                ("log-directory-backing", 5),
                ("log-directory-space", 2),
                ("recording-over-half", 2),
                ("recording-write-failed", 1),
                ("recording-invalid", 1),
                ("recording.start_failed", 1),
                ("recording.catalog_full", 1),
                ("replay.failed", 1),
            ] {
                let found = messages(&findings, check);
                assert!(
                    found.len() >= least,
                    "{whose:?}, {check}: {} of {least}: {found:#?}",
                    found.len()
                );
                let words = named(&findings);
                let with = words
                    .iter()
                    .filter(|finding| finding.starts_with(&format!("{check}: ")))
                    .count();
                assert!(
                    whose != Whose::Nobodys || with >= least,
                    "{check}: {with} of {least} say it beside no member: {words:#?}"
                );
            }
            let against = named(&findings);
            assert!(
                whose == Whose::Nobodys || against.is_empty(),
                "{} findings on a directory that is {whose:?}: {against:#?}",
                against.len()
            );
            if whose == Whose::BesideAMember {
                for finding in findings.iter().filter(|finding| {
                    ["log-directory-backing", "log-directory-space"].contains(&finding.check)
                }) {
                    assert!(
                        finding
                            .message
                            .contains("--log-dir set to the log directory")
                            || finding.level == Level::Note,
                        "{}",
                        finding.message
                    );
                }
            }
        }
    }

    #[test]
    fn a_members_older_snapshots_are_named_and_its_newest_are_not() {
        let dir = TestDir::new("older-snapshots");
        let log_dir = with_a_members_log(&dir);
        let mut file = snapshots::SnapshotsFile::open(&log_dir, 1).expect("the list");
        let mut list = |recording_id, log_position, service_id| {
            file.list(snapshots::ListedSnapshot {
                recording_id,
                leadership_term_id: 0,
                term_base_log_position: 0,
                log_position,
                timestamp: 1,
                service_id,
            })
            .expect("listed");
        };
        let found = || {
            let mut findings = Vec::new();
            assert_eq!(
                older_snapshots_check(Path::new(DRIVER), &log_dir, &mut findings),
                1
            );
            messages(&findings, "log-directory-snapshots")
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
        };
        // One of each state: each is the newest of its own.
        list(1, 640, snapshots::CONSENSUS_MODULE);
        list(2, 640, 0);
        assert_eq!(found(), Vec::<String>::new());
        // A newer one of the member's own: recording 1 is an older one then.
        list(9, 1280, snapshots::CONSENSUS_MODULE);
        let named = found();
        assert_eq!(named.len(), 1, "{named:?}");
        assert!(named[0].contains("by itself: 1. While"), "{}", named[0]);
        assert!(
            named[0].contains(&format!(
                "`cavalry record --dir {DRIVER} --log-dir {} --delete 1`",
                log_dir.display()
            )),
            "{}",
            named[0]
        );
        // Once it was deleted, nothing names it, though the member's list still does.
        CatalogWriter::open(&log_dir, now_nanos())
            .expect("the catalog")
            .delete(1)
            .expect("deleted");
        assert_eq!(found(), Vec::<String>::new());
    }

    #[test]
    fn a_log_that_may_be_a_members_is_advised_on_as_one() {
        let dir = TestDir::new("members-log-unknown");
        let log_dir = catalog_with_three(&dir);
        // The driver hosts a member and the directory has no list: it is not that
        // member's, and what its recordings are cannot be told.
        assert!(MemberLog::read(&log_dir, true).holds(0));
        assert!(!MemberLog::read(&log_dir, false).holds(0));
        // A list that cannot be read is no proof that there is none.
        std::fs::write(
            cavalry_log::recordings::RecordingsFile::path_in(&log_dir),
            b"damage",
        )
        .expect("written");
        assert!(MemberLog::read(&log_dir, false).holds(0));
    }

    #[test]
    fn a_recording_over_half_its_filesystem_is_named_live_or_stopped() {
        let dir = TestDir::new("over-half");
        let log_dir = catalog_with_three(&dir);
        let mut findings = Vec::new();
        let filesystem = Some(Filesystem {
            total: 600 * MIB,
            free: 10 * MIB,
        });
        let live = [(7, 400 * MIB as i64), (8, 100 * MIB as i64)];
        assert_eq!(
            over_half_checks(
                Path::new(DRIVER),
                &log_dir,
                filesystem,
                &live,
                &MemberLog::None,
                &mut findings
            ),
            1
        );
        let found = messages(&findings, "recording-over-half");
        assert_eq!(found.len(), 2, "{findings:?}");
        assert!(
            found[0].starts_with("live recording 7 takes 400 MiB, over half of the 600 MiB"),
            "{}",
            found[0]
        );
        assert!(
            found[0].contains(&format!("`cavalry record --dir {DRIVER} --stop 7`")),
            "{}",
            found[0]
        );
        assert!(
            found[1].starts_with(
                "recording 0 takes 512 MiB by its descriptor, 4 segment files, over half of \
                 the 600 MiB"
            ),
            "{}",
            found[1]
        );
        assert!(found[1].contains("--purge 0 --before"), "{}", found[1]);
        // Recording 1's two segments left, 256 MiB, are under half; so is the unknown.
        let mut findings = Vec::new();
        over_half_checks(
            Path::new(DRIVER),
            &log_dir,
            None,
            &live,
            &MemberLog::None,
            &mut findings,
        );
        assert!(findings.is_empty(), "{findings:?}");
    }

    #[test]
    fn the_filesystem_under_a_directory_is_read() {
        let dir = TestDir::new("filesystem");
        let filesystem = filesystem_bytes(&dir.0).expect("statvfs answers here");
        assert!(filesystem.total >= filesystem.free, "{filesystem:?}");
        assert!(filesystem.total > 0, "{filesystem:?}");
    }

    /// A Linux routing table as `/proc/net/route` prints it: two default routes of
    /// different metrics over two ports, the link's /30 over the cable, a /24 that is
    /// down, a /16 that rejects, and a /24 over the wired port.
    const ROUTES: &str = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n\
        wlan0\t00000000\t0101A8C0\t0003\t0\t0\t600\t00000000\t0\t0\t0\n\
        enp3s0\t00000000\t0101A8C0\t0003\t0\t0\t100\t00000000\t0\t0\t0\n\
        eno2\t0000000A\t00000000\t0001\t0\t0\t0\tFCFFFFFF\t0\t0\t0\n\
        tun0\t0000000A\t00000000\t0000\t0\t0\t0\t00FFFFFF\t0\t0\t0\n\
        *\t0000000A\t00000000\t0201\t0\t0\t0\t0000FFFF\t0\t0\t0\n\
        enp3s0\t0001A8C0\t00000000\t0001\t0\t0\t100\t00FFFFFF\t0\t0\t0\n";

    /// The route with the longest mask that is up and does not reject carries the
    /// destination, the lowest metric among equals; the loopback is `lo`, which the main
    /// table does not list.
    #[test]
    fn a_destination_routes_over_the_longest_mask_that_is_up() {
        assert_eq!(
            route_interface(ROUTES, Ipv4Addr::new(10, 0, 0, 2)).as_deref(),
            Some("eno2"),
            "the /30 over the cable, not the /24 that is down nor the /16 that rejects"
        );
        assert_eq!(
            route_interface(ROUTES, Ipv4Addr::new(10, 0, 9, 9)).as_deref(),
            Some("enp3s0"),
            "past the /30, the /16 rejects and the default route carries it"
        );
        assert_eq!(
            route_interface(ROUTES, Ipv4Addr::new(192, 168, 1, 7)).as_deref(),
            Some("enp3s0")
        );
        assert_eq!(
            route_interface(ROUTES, Ipv4Addr::new(8, 8, 8, 8)).as_deref(),
            Some("enp3s0"),
            "the default route with the lower metric, listed second"
        );
        assert_eq!(
            route_interface(ROUTES, Ipv4Addr::new(127, 0, 0, 1)).as_deref(),
            Some("lo")
        );
        assert_eq!(route_interface("", Ipv4Addr::new(10, 0, 0, 2)), None);
    }

    /// A channel's endpoint and its interface option are read as the labels hold them,
    /// resolved by the driver, so no name is looked up; an IPv6 endpoint, an unspecified
    /// one and a name give nothing, so the check says nothing of them.
    #[test]
    fn an_endpoints_addresses_are_read_from_its_channel() {
        assert_eq!(
            endpoint_addresses("cavalry:udp?endpoint=10.0.0.2:40123"),
            Some((Ipv4Addr::new(10, 0, 0, 2), None))
        );
        assert_eq!(
            endpoint_addresses("cavalry:udp?endpoint=10.0.0.2:40123|interface=10.0.0.1"),
            Some((Ipv4Addr::new(10, 0, 0, 2), Some(Ipv4Addr::new(10, 0, 0, 1))))
        );
        assert_eq!(
            endpoint_addresses("cavalry:udp?endpoint=10.0.0.2:40123|interface=10.0.0.1:40000"),
            Some((Ipv4Addr::new(10, 0, 0, 2), Some(Ipv4Addr::new(10, 0, 0, 1))))
        );
        assert_eq!(
            endpoint_addresses("cavalry:udp?endpoint=10.0.0.2:40123|interface=0.0.0.0"),
            Some((Ipv4Addr::new(10, 0, 0, 2), None)),
            "an unspecified interface address names no interface"
        );
        assert_eq!(endpoint_addresses("cavalry:udp?endpoint=[::1]:40123"), None);
        assert_eq!(
            endpoint_addresses("cavalry:udp?endpoint=0.0.0.0:40123"),
            None
        );
        assert_eq!(endpoint_addresses("cavalry:ipc"), None);
        assert_eq!(
            endpoint_addresses("cavalry:udp?endpoint=grip-link:40123"),
            None,
            "a name is never in a label, and is not looked up"
        );
    }

    /// The MTU check ADR 0039 names (ADR 0044): an active endpoint whose address routes
    /// over an interface with an MTU below the stream's datagram and its headers is a
    /// warning naming the interface, its MTU and the least that carries the stream, the
    /// interface option choosing the interface when the channel names one; an endpoint
    /// over an interface that carries it, one whose interface has no MTU to read, and
    /// one that is closing are not.
    #[test]
    fn an_interface_mtu_below_the_streams_datagram_is_a_warning() {
        let endpoint = |channel: &str, publications: i64, status: i64| EndpointCounters {
            id: 1,
            channel: channel.to_string(),
            status,
            sndbuf: None,
            rcvbuf: None,
            publications: Some(publications),
            images: Some(0),
            destinations: None,
        };
        let narrow = |interface: &str| match interface {
            "eno2" => Some(1280),
            "enp3s0" => Some(1500),
            _ => None,
        };
        let warnings = |endpoints: &[EndpointCounters]| {
            let mut findings = Vec::new();
            interface_mtu_findings(endpoints, ROUTES, &narrow, &mut findings);
            findings
        };
        let found = warnings(&[
            endpoint("cavalry:udp?endpoint=10.0.0.2:40183", 1, 1),
            endpoint("cavalry:udp?endpoint=192.168.1.7:40182", 0, 1),
            endpoint("cavalry:udp?endpoint=127.0.0.1:40123", 1, 1),
        ]);
        assert_eq!(found.len(), 1, "{found:?}");
        let found = &found[0];
        assert_eq!(found.check, "udp-interface-mtu");
        assert_eq!(found.level, Level::Warn);
        assert_eq!(found.doc, DOC_UDP_VALUES);
        assert!(
            found
                .message
                .starts_with("send endpoint cavalry:udp?endpoint=10.0.0.2:40183: its datagrams leave through eno2,"),
            "{}",
            found.message
        );
        for word in [
            "1280 bytes",
            "below the 1436",
            "1408 bytes",
            "raise the interface's MTU to 1436",
        ] {
            assert!(found.message.contains(word), "{word} in {}", found.message);
        }
        // A receive endpoint on the narrow interface, with the direction of its datagrams.
        let found = warnings(&[endpoint("cavalry:udp?endpoint=10.0.0.1:40182", 0, 1)]);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            found[0].message.starts_with("receive endpoint cavalry:udp?endpoint=10.0.0.1:40182: its datagrams arrive through eno2,"),
            "{}",
            found[0].message
        );
        // The interface option chooses the interface: a destination the table sends over
        // the wide port, bound to the narrow one, and the converse.
        let found = warnings(&[endpoint(
            "cavalry:udp?endpoint=192.168.1.7:40183|interface=10.0.0.1",
            1,
            1,
        )]);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            found[0].message.contains("leave through eno2,"),
            "{}",
            found[0].message
        );
        let found = warnings(&[endpoint(
            "cavalry:udp?endpoint=10.0.0.2:40183|interface=192.168.1.5",
            1,
            1,
        )]);
        assert!(found.is_empty(), "{found:?}");
        // A closing endpoint is left alone, and so is every endpoint over a wide interface.
        let found = warnings(&[endpoint("cavalry:udp?endpoint=10.0.0.2:40183", 0, 2)]);
        assert!(found.is_empty(), "{found:?}");
        let wide = |_: &str| Some(1500);
        let mut findings = Vec::new();
        interface_mtu_findings(
            &[endpoint("cavalry:udp?endpoint=10.0.0.2:40183", 1, 1)],
            ROUTES,
            &wide,
            &mut findings,
        );
        assert!(findings.is_empty(), "{findings:?}");
        // The check runs on Linux alone and counts as run there, table or no table.
        let mut findings = Vec::new();
        let counted = interface_mtu_checks(&[], &mut findings);
        assert_eq!(counted, usize::from(cfg!(target_os = "linux")));
        assert!(findings.is_empty());
    }

    #[test]
    fn the_cluster_keys_are_checked_together_and_against_the_members_string() {
        let checked = |members: Option<&str>, id: Option<i32>| {
            let mut findings = Vec::new();
            let checks = cluster_key_checks(members, id, &mut findings);
            (checks, findings)
        };
        let members = "0,127.0.0.1:9000,127.0.0.1:9001,127.0.0.1:9002,127.0.0.1:9003,127.0.0.1:9004\
                       |1,localhost:9010,localhost:9011,localhost:9012,localhost:9013,localhost:9014";

        // No cluster: nothing to check, nothing found.
        assert_eq!(checked(None, None).0, 0);
        assert!(checked(None, None).1.is_empty());
        // A cluster as it should be set.
        let (checks, findings) = checked(Some(members), Some(1));
        assert_eq!(checks, 2);
        assert!(findings.is_empty(), "{findings:?}");

        // One key without the other, each named by the key that is missing; a member id
        // of -1, its default, is no member, as `Config::from_vars` reads it.
        let (_, findings) = checked(Some(members), None);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].check, "cluster-member-id");
        assert_eq!(findings[0].level, Level::Fail);
        assert!(
            findings[0]
                .message
                .contains("CAVALRY_CLUSTER_MEMBER_ID is unset or -1, no member"),
            "{}",
            findings[0].message
        );
        assert!(
            findings[0]
                .message
                .contains("set CAVALRY_CLUSTER_MEMBER_ID")
        );
        assert_eq!(
            findings[0].doc,
            cavalry_proto::doc_url!("reference/config", "clustermemberid")
        );
        let (_, findings) = checked(None, Some(1));
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].check, "cluster-members");
        assert!(findings[0].message.contains("set CAVALRY_CLUSTER_MEMBERS"));
        assert_eq!(
            findings[0].doc,
            cavalry_proto::doc_url!("reference/config", "clustermembers")
        );

        // A string the cluster protocol refuses, with its reason.
        let (_, findings) = checked(Some("0,127.0.0.1:9000"), Some(0));
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].check, "cluster-members");
        assert!(
            findings[0].message.contains("members-grammar"),
            "{}",
            findings[0].message
        );
        // An id the string does not hold, with the ids it does.
        let (_, findings) = checked(Some(members), Some(2));
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].check, "cluster-member-id");
        assert!(
            findings[0].message.contains("whose ids are 0, 1"),
            "{}",
            findings[0].message
        );
        // An endpoint whose name resolves to nothing, named with its member and its part.
        let unresolved = members.replace("localhost:9012", "no-such-host.invalid:9012");
        let (_, findings) = checked(Some(&unresolved), Some(0));
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0].check, "cluster-members");
        assert!(
            findings[0].message.contains(
                "the host name no-such-host.invalid resolves to no address on this host: it \
                 is the host of member 1's log endpoint in CAVALRY_CLUSTER_MEMBERS"
            ),
            "{}",
            findings[0].message
        );
        // One host that every endpoint of a member names is one finding, not five: the
        // name is one thing to correct, and it is looked up once.
        let unresolved = members.replace("localhost", "no-such-host.invalid");
        let (checks, findings) = checked(Some(&unresolved), Some(0));
        assert_eq!(checks, 2);
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0].level, Level::Fail);
        assert!(
            findings[0].message.contains(
                "it is the host of member 1's ingress, consensus, log, catchup and archive \
                 endpoints in CAVALRY_CLUSTER_MEMBERS"
            ),
            "{}",
            findings[0].message
        );
        // Two members on one such host are said in that one finding, each once.
        let unresolved = members
            .replace("localhost", "no-such-host.invalid")
            .replace("127.0.0.1:9004", "no-such-host.invalid:9004");
        let (_, findings) = checked(Some(&unresolved), Some(0));
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert!(
            findings[0].message.contains(
                "it is the host of member 0's archive endpoint and member 1's ingress, \
                 consensus, log, catchup and archive endpoints in CAVALRY_CLUSTER_MEMBERS"
            ),
            "{}",
            findings[0].message
        );
    }

    /// A counters file with one cluster member's counters, each set as given, and
    /// beside the member a service that has opened its log: the service's
    /// `cluster.replies_dropped`, at 0. A test of a member with no service, or with
    /// another of a service's counters, builds its file with [`member_file_beside`].
    fn member_file(dir: &TestDir, id: i32, values: &[(CounterId, i64)]) -> CountersReader {
        member_file_beside(dir, id, values, &[(CLUSTER_REPLIES_DROPPED, id)])
    }

    /// A counters file with one cluster member's counters, each set as given, and
    /// the counters given beside them, each keyed by the member id given with it and
    /// at 0: a service's counters, the member's own or another member's.
    fn member_file_beside(
        dir: &TestDir,
        id: i32,
        values: &[(CounterId, i64)],
        beside: &[(CounterId, i32)],
    ) -> CountersReader {
        let mut file = CountersFile::create(&dir.0, 1024).expect("the counters file");
        for (type_id, value) in values {
            let counter = file
                .allocate(*type_id, &id.to_le_bytes(), &format!("cluster {id}"))
                .expect("a counter");
            counter.set(*value);
        }
        for (type_id, member) in beside {
            file.allocate(
                *type_id,
                &member.to_le_bytes(),
                &format!("cluster {member}"),
            )
            .expect("a counter beside the member");
        }
        CountersReader::open(&dir.0).expect("opens")
    }

    /// The cluster's findings but the member's own note, for a member with the
    /// counters given beside it ([`member_file_beside`]).
    fn cluster_findings_beside(
        test: &str,
        id: i32,
        values: &[(CounterId, i64)],
        beside: &[(CounterId, i32)],
    ) -> Vec<Finding> {
        let dir = TestDir::new(test);
        let reader = member_file_beside(&dir, id, values, beside);
        let mut findings = Vec::new();
        cluster_checks(&reader, true, None, &mut findings);
        findings.retain(|finding| finding.check != "cluster-member");
        findings
    }

    fn cluster_findings(test: &str, id: i32, values: &[(CounterId, i64)]) -> (usize, Vec<Finding>) {
        cluster_findings_in(test, id, None, values)
    }

    /// [`cluster_findings`] with the cluster doctor was given a members string for.
    fn cluster_findings_in(
        test: &str,
        id: i32,
        cluster: Option<&Cluster>,
        values: &[(CounterId, i64)],
    ) -> (usize, Vec<Finding>) {
        let dir = TestDir::new(test);
        let reader = member_file(&dir, id, values);
        let mut findings = Vec::new();
        let checks = cluster_checks(&reader, true, cluster, &mut findings);
        (checks, findings)
    }

    const THREE_MEMBERS: &str = "0,127.0.0.1:9000,127.0.0.1:9001,127.0.0.1:9002,127.0.0.1:9003,127.0.0.1:9004\
                                 |1,127.0.0.1:9010,127.0.0.1:9011,127.0.0.1:9012,127.0.0.1:9013,127.0.0.1:9014\
                                 |2,127.0.0.1:9020,127.0.0.1:9021,127.0.0.1:9022,127.0.0.1:9023,127.0.0.1:9024";

    /// A member whose log is empty, a new cluster's among them, and that has not heard
    /// every voter, is told it neither stands nor votes until it has, and to start the
    /// voter it has not heard (work items 476 and 908).
    /// The core counts the voters it waits for only for such a member: one whose gauge
    /// reads 0, as a member that holds a log reads, is told nothing of it, and nor is a
    /// standby, which casts no vote.
    #[test]
    fn a_new_clusters_member_that_has_not_heard_every_voter_is_told_to_start_it() {
        let cluster = Cluster::of(Some(THREE_MEMBERS)).expect("the members string parses");
        let waiting = |append: i64, unheard: i64| {
            [
                (CLUSTER_ROLE, 0),
                (CLUSTER_ELECTION_STATE, 1),
                (CLUSTER_LEADERSHIP_TERM_ID, -1),
                (CLUSTER_LEADER_MEMBER_ID, -1),
                (CLUSTER_ELECTION_CAUSE, 0),
                (CLUSTER_PROTOCOL_VERSION, 768),
                (CLUSTER_APPEND_POSITION, append),
                (CLUSTER_VOTERS_UNHEARD, unheard),
            ]
        };
        let no_leader = |findings: Vec<Finding>| {
            findings
                .into_iter()
                .find(|found| found.check == "cluster-no-leader")
                .expect("a cluster-no-leader finding")
                .message
        };
        let (_, findings) =
            cluster_findings_in("new-cluster-waits", 0, Some(&cluster), &waiting(0, 1));
        let message = &no_leader(findings);
        assert!(
            message.contains(
                "Its log is empty, as a new cluster's members' are before their first entry \
                 and as a lost log directory leaves one, and it has not heard 1 of the other \
                 members in this election: such a member neither stands nor votes until it \
                 has heard every member"
            ),
            "{message}"
        );
        assert!(
            message.contains(&format!(
                "Start each member that does not run, on the log directory it has, but none \
                 whose log was cut at its end, or may have been: read \
                 {DOC_MEMBERS_RECORDING_GONE} first. Restart none that runs: a member that \
                 runs and is not heard does not reach this member."
            )),
            "{message}"
        );
        let (_, findings) =
            cluster_findings_in("holds-a-log-waits", 0, Some(&cluster), &waiting(4096, 0));
        let message = &no_leader(findings);
        assert!(!message.contains("Its log is empty"), "{message}");
        let mut standby = waiting(0, 1).to_vec();
        standby.push((CLUSTER_STANDBY, 1));
        let (_, findings) = cluster_findings_in("standby-waits", 0, Some(&cluster), &standby);
        let message = &no_leader(findings);
        assert!(!message.contains("Its log is empty"), "{message}");
    }

    /// The sentences of `text` that tell an operator to start members that do not run.
    fn starts_the_stopped(text: &str) -> Vec<&str> {
        let stopped = [
            "stopped voter",
            "stopped member",
            "that do not run",
            "that does not run",
        ];
        text.split_inclusive(". ")
            .filter(|sentence| {
                let sentence = sentence.to_lowercase();
                sentence.contains("start ") && stopped.iter().any(|who| sentence.contains(who))
            })
            .collect()
    }

    /// A text that says of entries that they were never committed names the cases in which
    /// they can have been: a voter that lost its log directory, and one whose log was cut
    /// at its end and that does not know it (work items 856 and 950; CLAUDE.md, invariant 1).
    /// The second is a run in memory, in `cavalry-raft`'s `deleted_recordings.rs`.
    #[test]
    fn no_text_says_that_entries_were_never_committed_without_the_cases_where_they_were() {
        let mut say_it = Vec::new();
        let mut without = Vec::new();
        for def in COUNTERS {
            if def.doctor.contains("never committed") {
                say_it.push(def.name);
                if !(def.doctor.contains("lost its log directory")
                    && def.doctor.contains("was cut at its end"))
                {
                    without.push((def.name, def.doctor));
                }
            }
        }
        assert!(without.is_empty(), "{without:#?}");
        assert_eq!(say_it, ["cluster.log_truncations"]);
    }

    /// Wherever doctor says to start the members that do not run, it says in the same
    /// sentence which of them never to start, one whose log was cut at its end, and names
    /// the section that has its steps: such a member votes without entries that it has
    /// acknowledged, and a committed entry can be lost by its start (work item 950;
    /// CLAUDE.md, invariant 1).
    #[test]
    fn no_text_says_to_start_a_stopped_member_without_the_exception_for_a_cut_log() {
        let cluster = Cluster::of(Some(THREE_MEMBERS)).expect("the members string parses");
        let waits = [
            (CLUSTER_ROLE, 0),
            (CLUSTER_ELECTION_STATE, 1),
            (CLUSTER_LEADER_MEMBER_ID, -1),
            (CLUSTER_APPEND_POSITION, 0),
            (CLUSTER_VOTERS_UNHEARD, 1),
            (CLUSTER_VOTE_FLOOR, 0),
            (CLUSTER_VOTES_WITHHELD, 1),
            (CLUSTER_LEADERS_WITHHELD, 1),
        ];
        let (_, findings) = cluster_findings_in("unheard-exception", 0, Some(&cluster), &waits);
        // A counter's text is printed whole, so that the exception is not what is cut off.
        for counter in [
            CLUSTER_VOTE_FLOOR,
            CLUSTER_VOTES_WITHHELD,
            CLUSTER_LEADERS_WITHHELD,
        ] {
            let def = COUNTERS
                .iter()
                .find(|def| def.id == counter)
                .expect("a counter");
            assert!(
                findings
                    .iter()
                    .any(|finding| finding.check == def.name
                        && finding.message.ends_with(def.doctor)),
                "{}: {findings:#?}",
                def.name
            );
        }
        let mut texts: Vec<(&str, String)> = COUNTERS
            .iter()
            .map(|def| (def.name, def.doctor.to_string()))
            .collect();
        texts.extend(
            findings
                .into_iter()
                .filter(|finding| finding.check == "cluster-no-leader")
                .map(|finding| (finding.check, finding.message)),
        );
        let mut say_it = Vec::new();
        let mut without = Vec::new();
        for (name, text) in &texts {
            for sentence in starts_the_stopped(text) {
                say_it.push(*name);
                if !sentence.contains("cut at its end, or may have been")
                    || !(text.contains("When a recording of a member's log was deleted")
                        || text.contains(DOC_MEMBERS_RECORDING_GONE))
                {
                    without.push((*name, sentence));
                }
            }
        }
        assert_eq!(
            say_it,
            [
                "cluster.vote_floor",
                "cluster.votes_withheld",
                "cluster.leaders_withheld",
                "cluster.voters_unheard",
                "cluster-no-leader",
            ],
            "the texts that say it, so that a new one is read here too"
        );
        assert!(without.is_empty(), "{without:#?}");
    }

    /// A member that has no leader is told where its election stands, why it began,
    /// from its gauge, and what elects a leader, and never that a member leads without
    /// a vote or to start the cluster again (ADR 0100, ADR 0102). In canvass it is told
    /// what a canvass after a replication waits for. The elections it has failed are
    /// counted against the three counters that each name a rule, and those the three
    /// do not hold are counted out, with what else fails an election.
    #[test]
    fn a_member_that_elects_and_has_no_leader_is_told_why_its_election_began() {
        let cluster = Cluster::of(Some(THREE_MEMBERS)).expect("the members string parses");
        let canvass = [
            (CLUSTER_ROLE, 0),
            (CLUSTER_ELECTION_STATE, 1),
            (CLUSTER_LEADERSHIP_TERM_ID, 3),
            (CLUSTER_LEADER_MEMBER_ID, -1),
            (CLUSTER_ELECTION_CAUSE, 1),
            (CLUSTER_PROTOCOL_VERSION, 256),
        ];
        let (_, findings) = cluster_findings_in("elects-no-leader", 2, Some(&cluster), &canvass);
        let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
        assert_eq!(found, ["cluster-member", "cluster-no-leader"]);
        assert!(
            findings[0].message.ends_with(
                "; it has no leader; its last election began because its leader said \
                 nothing for the leader heartbeat timeout; it runs version 1 of the \
                 cluster protocol, 0.1.0"
            ),
            "{}",
            findings[0].message
        );
        assert_eq!(findings[1].level, Level::Warn);
        let message = &findings[1].message;
        assert!(
            message.starts_with(
                "member 2 follows no leader: its election is in canvass, and began because \
                 its leader said nothing for the leader heartbeat timeout. The members elect \
                 their leader:"
            ),
            "{message}"
        );
        assert!(
            message.contains(
                "it leads once a quorum of the members in CAVALRY_CLUSTER_MEMBERS, 2 of 3, \
                 has voted for it"
            ),
            "{message}"
        );
        assert!(
            message.contains(
                "waits in canvass up to 60 s for every member to report, and moves to \
                 nominate at once when all have"
            ),
            "{message}"
        );
        let replicated = "the third field of its entry in CAVALRY_CLUSTER_MEMBERS. A member \
                          that has replicated a term it missed from a leader's recordings \
                          also canvasses again, with no leader, in the same election: it \
                          waits there for that leader to answer its canvass position with \
                          the next new leadership term, and if it stays, this host and that \
                          leader's host do not reach each other's consensus endpoints.";
        assert!(message.ends_with(replicated), "{message}");
        for absent in [
            "appointed",
            "new cluster",
            "lowest id",
            "elections have failed",
        ] {
            assert!(!message.contains(absent), "{absent}: {message}");
        }

        // The canvass after a replication: no leader, the cause as it was, and the
        // same sentence. A state that is not canvass does not say it.
        let after_replication = [
            (CLUSTER_ROLE, 0),
            (CLUSTER_ELECTION_STATE, 1),
            (CLUSTER_LEADERSHIP_TERM_ID, 4),
            (CLUSTER_LEADER_MEMBER_ID, -1),
            (CLUSTER_ELECTION_CAUSE, 4),
        ];
        let (_, findings) =
            cluster_findings_in("elects-after-replication", 2, None, &after_replication);
        let message = &findings[1].message;
        assert!(
            message.starts_with(
                "member 2 follows no leader: its election is in canvass, and began because \
                 a message carried a term above its own."
            ),
            "{message}"
        );
        assert!(message.ends_with(replicated), "{message}");
        let nominate = [
            (CLUSTER_ROLE, 0),
            (CLUSTER_ELECTION_STATE, 2),
            (CLUSTER_LEADERSHIP_TERM_ID, 4),
            (CLUSTER_LEADER_MEMBER_ID, -1),
            (CLUSTER_ELECTION_CAUSE, 4),
        ];
        let (_, findings) = cluster_findings_in("elects-nominate", 2, None, &nominate);
        let message = &findings[1].message;
        assert!(
            message.contains("its election is in nominate,"),
            "{message}"
        );
        assert!(
            message.ends_with("the third field of its entry in CAVALRY_CLUSTER_MEMBERS."),
            "{message}"
        );
        // A candidate, in its ballot, is a member with no leader too.
        let ballot = [
            (CLUSTER_ROLE, 1),
            (CLUSTER_ELECTION_STATE, 3),
            (CLUSTER_LEADERSHIP_TERM_ID, 4),
            (CLUSTER_LEADER_MEMBER_ID, -1),
            (CLUSTER_ELECTION_CAUSE, 1),
        ];
        let (_, findings) = cluster_findings_in("elects-candidate", 2, None, &ballot);
        let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
        assert_eq!(found, ["cluster-member", "cluster-no-leader"]);
        assert!(
            findings[1]
                .message
                .contains("its election is in candidate ballot,"),
            "{}",
            findings[1].message
        );

        // With elections that failed: how many, and on which rule.
        let failed = [
            (CLUSTER_ROLE, 0),
            (CLUSTER_ELECTION_STATE, 1),
            (CLUSTER_LEADERSHIP_TERM_ID, 3),
            (CLUSTER_LEADER_MEMBER_ID, -1),
            (CLUSTER_ELECTION_CAUSE, 5),
            (CLUSTER_ELECTIONS_FAILED, 3),
            (CLUSTER_JOIN_POSITION_MISMATCHES, 2),
            (CLUSTER_TRUNCATIONS_REFUSED, 1),
        ];
        let (_, findings) = cluster_findings_in("elects-failed", 2, None, &failed);
        let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
        assert_eq!(found, ["cluster-member", "cluster-no-leader"]);
        let message = &findings[1].message;
        assert!(
            message.contains("and began because its election before failed."),
            "{message}"
        );
        assert!(
            message.contains("a quorum of the members in CAVALRY_CLUSTER_MEMBERS has voted"),
            "{message}"
        );
        assert!(
            message.contains(
                " 3 of its elections have failed, and it began again after each: 2 on an \
                 image that joined somewhere other than where its log ends \
                 (cluster.join_position_mismatches), 1 on a truncation below a commit \
                 position it knows (cluster.truncations_refused), and 0 on a replication"
            ),
            "{message}"
        );
        assert!(
            message.ends_with(
                "(cluster.log_replications_unavailable). If the count keeps rising, run \
                 doctor again and read which of these counters rises with it."
            ),
            "{message}"
        );
        for absent in ["new cluster", "The other"] {
            assert!(!message.contains(absent), "{absent}: {message}");
        }

        // Elections that failed on none of the three rules: the three counters hold
        // none of the four, and the message says so and what else fails an election.
        let others = [
            (CLUSTER_ROLE, 0),
            (CLUSTER_ELECTION_STATE, 1),
            (CLUSTER_LEADERSHIP_TERM_ID, 6),
            (CLUSTER_LEADER_MEMBER_ID, -1),
            (CLUSTER_ELECTION_CAUSE, 5),
            (CLUSTER_ELECTIONS_FAILED, 4),
            (CLUSTER_LEADER_QUORUM_LOSSES, 1),
        ];
        let (_, findings) = cluster_findings_in("elects-failed-others", 2, None, &others);
        let message = &findings[1].message;
        assert!(
            message.contains(
                " 4 of its elections have failed, and it began again after each: 0 on an \
                 image"
            ),
            "{message}"
        );
        assert!(
            message.ends_with(
                "(cluster.log_replications_unavailable). The other 4 failed on none of \
                 these three: a step that made no progress for the leader heartbeat \
                 timeout, 10 s, a log this member cannot join its leader with, or, while \
                 this member led and before its election closed, a term above its own or \
                 active members that fell below a quorum. cluster.leader_quorum_losses \
                 counts each time this member lost its quorum as a leader, before its \
                 election closed or after: 1 on this member. If the count keeps rising, \
                 run doctor again and read which of these counters rises with it."
            ),
            "{message}"
        );
        // One the three hold and one they do not.
        let mixed = [
            (CLUSTER_ROLE, 0),
            (CLUSTER_ELECTION_STATE, 1),
            (CLUSTER_LEADERSHIP_TERM_ID, 6),
            (CLUSTER_LEADER_MEMBER_ID, -1),
            (CLUSTER_ELECTION_CAUSE, 5),
            (CLUSTER_ELECTIONS_FAILED, 2),
            (CLUSTER_LOG_REPLICATIONS_UNAVAILABLE, 1),
        ];
        let (_, findings) = cluster_findings_in("elects-failed-mixed", 2, None, &mixed);
        let message = &findings[1].message;
        assert!(
            message.contains(
                "and 1 on a replication that did not move for the leader heartbeat timeout \
                 (cluster.log_replications_unavailable). The other 1 failed on none of \
                 these three:"
            ),
            "{message}"
        );
        assert!(message.contains(": 0 on this member."), "{message}");
    }

    /// Every cause `cluster.election_cause` holds has its words, and a code this
    /// doctor does not know says what to run (`spec/cluster.md`, "Counters"; ADR 0102).
    #[test]
    fn every_election_cause_has_its_words() {
        let causes = [
            (0, "the member started"),
            (
                1,
                "its leader said nothing for the leader heartbeat timeout",
            ),
            (2, "its image of the leader's log was no longer available"),
            (3, "it led and its active members fell below a quorum"),
            (4, "a message carried a term above its own"),
            (5, "its election before failed"),
            (
                6,
                "of cause 6, one this doctor does not know: run the doctor of the driver's \
                 own version",
            ),
        ];
        for (code, words) in causes {
            assert_eq!(election_cause_text(code), words, "cause {code}");
        }
        // The member's own line carries them, a leader's too.
        let lost = [
            (CLUSTER_ROLE, 2),
            (CLUSTER_ELECTION_STATE, 17),
            (CLUSTER_LEADERSHIP_TERM_ID, 5),
            (CLUSTER_LEADER_MEMBER_ID, 1),
            (CLUSTER_ELECTION_CAUSE, 3),
            (CLUSTER_LEADER_QUORUM_LOSSES, 2),
            (CLUSTER_PROTOCOL_VERSION, 256),
        ];
        let (_, findings) = cluster_findings_in("elects-quorum-lost", 1, None, &lost);
        let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
        assert_eq!(found, ["cluster-member", "cluster-quorum-lost"]);
        assert!(
            findings[0].message.ends_with(
                "; its last election began because it led and its active members fell \
                 below a quorum; it runs version 1 of the cluster protocol, 0.1.0"
            ),
            "{}",
            findings[0].message
        );
        // A leader that elects stopped leading at each loss, and leads again.
        assert!(
            findings[1].message.starts_with(
                "the leader, member 1, has lost its quorum 2 time(s): fewer than a \
                 majority of the members reported within 10 s, and each time it stopped \
                 leading and held an election, and it leads again now. Check that"
            ),
            "{}",
            findings[1].message
        );
    }

    /// A member that elects and has taken a leader names the member its gauge holds,
    /// whichever member that is, and is told what its state does:
    /// the live log's image, a replication, its own replay, or a catch-up, each with
    /// the endpoint it needs and the endpoints to check, and in follower ready the
    /// append position alone and the leader's consensus endpoint (ADR 0102).
    #[test]
    fn a_member_that_elects_and_joins_names_the_leader_its_gauge_holds() {
        let cluster = Cluster::of(Some(THREE_MEMBERS)).expect("the members string parses");
        let joining = |test: &str, state: i64, cluster: Option<&Cluster>| {
            let values = [
                (CLUSTER_ROLE, 0),
                (CLUSTER_ELECTION_STATE, state),
                (CLUSTER_LEADERSHIP_TERM_ID, 4),
                (CLUSTER_LEADER_MEMBER_ID, 1),
                (CLUSTER_ELECTION_CAUSE, 4),
                (CLUSTER_PROTOCOL_VERSION, 256),
            ];
            let (_, findings) = cluster_findings_in(test, 2, cluster, &values);
            let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
            assert_eq!(found, ["cluster-member", "cluster-joining"]);
            assert_eq!(findings[1].level, Level::Note);
            assert!(
                findings[0].message.ends_with(
                    "; it follows member 1; its last election began because a message \
                     carried a term above its own; it runs version 1 of the cluster \
                     protocol, 0.1.0"
                ),
                "{}",
                findings[0].message
            );
            findings[1].message.clone()
        };

        let message = joining("elects-log-await", 15, Some(&cluster));
        assert!(
            message.starts_with(
                "member 2 has taken its leader, member 1, and joins its log: its election \
                 is in follower log await. An image of the leader's log must arrive, over \
                 UDP, on this member's log endpoint in CAVALRY_CLUSTER_MEMBERS, \
                 127.0.0.1:9022,"
            ),
            "{message}"
        );
        assert!(
            message.contains(
                "check that member 1's host reaches this member's log endpoint over UDP, \
                 and that this host reaches member 1's consensus endpoint, 127.0.0.1:9011."
            ),
            "{message}"
        );
        assert!(
            message.contains("the election fails, counted in cluster.elections_failed, and the member begins again"),
            "{message}"
        );
        for absent in ["appointed", "new cluster", "no catch-up"] {
            assert!(!message.contains(absent), "{absent}: {message}");
        }

        // A replication's replay arrives on the catchup endpoint, so that is the
        // endpoint named and the one to check, with its address from the string.
        let message = joining("elects-replication", 9, Some(&cluster));
        assert!(
            message.contains(
                "its election is in follower log replication. It replicates a term it \
                 missed from its leader's recordings, one replay for each request. The \
                 leader's replay must arrive, over UDP, on this member's catchup endpoint \
                 in CAVALRY_CLUSTER_MEMBERS, 127.0.0.1:9023. Each wait is bounded by the \
                 leader heartbeat timeout, 10 s;"
            ),
            "{message}"
        );
        assert!(
            message.ends_with(
                "If it does not close, check that member 1's host reaches this member's \
                 catchup endpoint over UDP, and that this host reaches member 1's \
                 consensus endpoint, 127.0.0.1:9011."
            ),
            "{message}"
        );
        assert!(!message.contains("log endpoint"), "{message}");
        let message = joining("elects-replication-no-string", 9, None);
        assert!(
            message.contains(
                "on this member's catchup endpoint, the fifth field of its entry in \
                 CAVALRY_CLUSTER_MEMBERS. Each wait"
            ),
            "{message}"
        );

        // Its own replay has no timeout and needs no other member; what follows has
        // both.
        let message = joining("elects-replay", 10, Some(&cluster));
        assert!(
            message.contains(
                "its election is in follower replay. It replays its own log first, for as \
                 long as that takes: no timeout bounds the replay, and it needs no other \
                 member. Then it joins its leader's log, through a catch-up when its \
                 append position is behind the leader's log position. Each wait after the \
                 replay is bounded by the leader heartbeat timeout, 10 s;"
            ),
            "{message}"
        );
        assert!(
            message.contains(
                "check that member 1's host reaches this member's log endpoint and its \
                 catchup endpoint over UDP, and that this host reaches"
            ),
            "{message}"
        );

        // A catch-up's first two states wait on the catchup endpoint alone: the member
        // subscribes on its log endpoint only in follower catch-up (`spec/cluster.md`,
        // states 11 to 13).
        for (state, name) in [
            (11, "follower catch-up init"),
            (12, "follower catch-up await"),
        ] {
            let message = joining(&format!("elects-catch-up-{state}"), state, Some(&cluster));
            assert!(
                message.contains(&format!(
                    "its election is in {name}. It catches up within its leader's term: it \
                     asks the leader to replay what it lacks, and it does not subscribe to \
                     the live log until the replay has brought its log near the leader's \
                     position. The leader's replay must arrive, over UDP, on this member's \
                     catchup endpoint in CAVALRY_CLUSTER_MEMBERS, 127.0.0.1:9023. Each wait \
                     is bounded"
                )),
                "{message}"
            );
            assert!(
                message.ends_with(
                    "If it does not close, check that member 1's host reaches this \
                     member's catchup endpoint over UDP, and that this host reaches member \
                     1's consensus endpoint, 127.0.0.1:9011."
                ),
                "{message}"
            );
            assert!(!message.contains("log endpoint"), "{message}");
        }

        // Follower catch-up needs the replay and, once the replay has brought its log
        // near the leader's position, the live log as well.
        let message = joining("elects-catch-up-13", 13, Some(&cluster));
        assert!(
            message.contains(
                "its election is in follower catch-up. It catches up within its leader's \
                 term: the leader replays what this member lacks, this member also records \
                 the live log once the replay has brought its log near the leader's \
                 position,"
            ),
            "{message}"
        );
        assert!(
            message.contains(
                "The leader's replay must arrive, over UDP, on this member's catchup \
                 endpoint in CAVALRY_CLUSTER_MEMBERS, 127.0.0.1:9023, and an image of \
                 the leader's log on this member's log endpoint in \
                 CAVALRY_CLUSTER_MEMBERS, 127.0.0.1:9022. Each wait is bounded"
            ),
            "{message}"
        );
        assert!(
            message.contains(
                "check that member 1's host reaches this member's catchup endpoint and \
                 its log endpoint over UDP, and that this host reaches"
            ),
            "{message}"
        );

        // Follower log init waits for what follower log await does.
        let message = joining("elects-log-init", 14, Some(&cluster));
        assert!(
            message.contains(
                "its election is in follower log init. An image of the leader's log must \
                 arrive, over UDP, on this member's log endpoint in \
                 CAVALRY_CLUSTER_MEMBERS, 127.0.0.1:9022,"
            ),
            "{message}"
        );

        // In follower ready the image has arrived: what is left is the append position,
        // and the one direction to check is this host's toward the leader's consensus
        // endpoint (`spec/cluster.md`, follower ready).
        let message = joining("elects-ready", 16, Some(&cluster));
        assert!(
            message.contains(
                "its election is in follower ready. The image of the leader's log has \
                 arrived on this member's log endpoint in CAVALRY_CLUSTER_MEMBERS, \
                 127.0.0.1:9022, and what is left is this member's append position, which \
                 must reach the leader. Sending it is bounded by the leader heartbeat \
                 timeout, 10 s;"
            ),
            "{message}"
        );
        assert!(
            message.ends_with(
                "If it does not close, check that this host reaches member 1's consensus \
                 endpoint, 127.0.0.1:9011."
            ),
            "{message}"
        );
        for absent in [
            "must arrive",
            "reaches this member's log endpoint",
            "catchup",
        ] {
            assert!(!message.contains(absent), "{absent}: {message}");
        }

        // Without the members string the leader is still named, its endpoint by its
        // field.
        let message = joining("elects-no-string", 16, None);
        assert!(
            message.contains(
                "has arrived on this member's log endpoint, the fourth field of its entry in \
                 CAVALRY_CLUSTER_MEMBERS, and what is left is this member's append position"
            ),
            "{message}"
        );
        assert!(
            message.ends_with(
                "If it does not close, check that this host reaches member 1's consensus \
                 endpoint, the third field of its entry in CAVALRY_CLUSTER_MEMBERS."
            ),
            "{message}"
        );
        for absent in [
            "must arrive",
            "reaches this member's log endpoint",
            "catchup",
        ] {
            assert!(!message.contains(absent), "{absent}: {message}");
        }
    }

    /// A leader whose election has closed has the note alone: it names no member it
    /// follows, and ends with why its last election began and the version it runs.
    #[test]
    fn a_leader_whose_election_closed_has_the_note_alone() {
        let cluster = Cluster::of(Some(THREE_MEMBERS)).expect("the members string parses");
        let leader = [
            (CLUSTER_ROLE, 2),
            (CLUSTER_ELECTION_STATE, 17),
            (CLUSTER_LEADERSHIP_TERM_ID, 0),
            (CLUSTER_LEADER_MEMBER_ID, 0),
            (CLUSTER_ELECTION_CAUSE, 0),
            (CLUSTER_PROTOCOL_VERSION, 256),
        ];
        let (_, findings) = cluster_findings_in("elects-leader", 0, Some(&cluster), &leader);
        let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
        assert_eq!(found, ["cluster-member"]);
        assert!(
            findings[0].message.ends_with(
                "commit position 0; its last election began because the member started; it \
                 runs version 1 of the cluster protocol, 0.1.0"
            ),
            "{}",
            findings[0].message
        );
    }

    /// Every state in which a member has taken its leader and joins its log is
    /// `cluster-joining`, a note that names the leader and the state and says what
    /// bounds each wait, and never `cluster-no-leader`.
    #[test]
    fn a_member_in_every_state_of_the_join_is_joining() {
        for state in JOINING_STATES {
            let (_, findings) = cluster_findings(
                &format!("cluster-joining-{state}"),
                2,
                &[
                    (CLUSTER_ROLE, 0),
                    (CLUSTER_ELECTION_STATE, state),
                    (CLUSTER_LEADERSHIP_TERM_ID, 0),
                    (CLUSTER_LEADER_MEMBER_ID, 1),
                    (CLUSTER_ELECTION_CAUSE, 0),
                ],
            );
            let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
            assert_eq!(
                found,
                ["cluster-member", "cluster-joining"],
                "state {state}"
            );
            assert_eq!(findings[1].level, Level::Note);
            let message = &findings[1].message;
            assert!(
                message.starts_with(&format!(
                    "member 2 has taken its leader, member 1, and joins its log: its election \
                     is in {}.",
                    election_state_name(state)
                )),
                "{message}"
            );
            // Every state's waits have the one bound; follower replay's own replay has
            // none, so its sentence is of the waits after it, and follower ready has one
            // wait, for its append position to be sent.
            assert!(
                message.contains(match state {
                    10 => {
                        "Each wait after the replay is bounded by the leader heartbeat \
                         timeout, 10 s;"
                    }
                    16 => "Sending it is bounded by the leader heartbeat timeout, 10 s;",
                    _ => "Each wait is bounded by the leader heartbeat timeout, 10 s;",
                }),
                "{message}"
            );

            // A member read before it has added its gauges, or whose gauge names no
            // leader yet: the sentence says that it has taken a leader, once.
            for gauge in [None, Some(-1)] {
                let mut counters = vec![
                    (CLUSTER_ROLE, 0),
                    (CLUSTER_ELECTION_STATE, state),
                    (CLUSTER_LEADERSHIP_TERM_ID, 0),
                ];
                counters.extend(gauge.map(|leader| (CLUSTER_LEADER_MEMBER_ID, leader)));
                let (_, findings) = cluster_findings(
                    &format!("cluster-joining-unnamed-{state}-{}", gauge.is_some()),
                    2,
                    &counters,
                );
                let message = &findings[1].message;
                assert_eq!(findings[1].check, "cluster-joining", "state {state}");
                assert!(
                    message.starts_with(&format!(
                        "member 2 has taken its leader and joins its log: its election is \
                         in {}.",
                        election_state_name(state)
                    )),
                    "{message}"
                );
            }
        }
    }

    /// The members string doctor was given is read for its members' ids and their
    /// endpoints, an IPv6 literal in its brackets. A finding names a quorum's size and
    /// a path's endpoints for a member the string holds, and names the endpoints by
    /// their fields, and a quorum without its size, for a member it does not hold.
    #[test]
    fn the_members_string_names_a_quorum_and_a_path_for_a_member_it_holds() {
        let cluster = Cluster::of(Some(
            "0,127.0.0.1:9000,127.0.0.1:9001,127.0.0.1:9002,127.0.0.1:9003,127.0.0.1:9004\
             |1,127.0.0.1:9010,127.0.0.1:9011,127.0.0.1:9012,127.0.0.1:9013,127.0.0.1:9014\
             |2,[::1]:9020,[::1]:9021,[::1]:9022,[::1]:9023,[::1]:9024",
        ))
        .expect("the members string parses");
        assert_eq!(cluster.ids(), [0, 1, 2]);
        assert_eq!(Cluster::of(Some("0,nonsense")), None);
        assert_eq!(Cluster::of(None), None);
        assert_eq!(
            cluster.endpoints(0),
            Some(("127.0.0.1:9001", "127.0.0.1:9002"))
        );
        assert_eq!(cluster.endpoints(2), Some(("[::1]:9021", "[::1]:9022")));
        assert_eq!(cluster.endpoints(5), None);

        // A member the string holds, joining: its own log endpoint and its leader's
        // consensus endpoint, each as the string writes it.
        let joining = [
            (CLUSTER_ROLE, 0),
            (CLUSTER_ELECTION_STATE, 15),
            (CLUSTER_LEADERSHIP_TERM_ID, 0),
            (CLUSTER_LEADER_MEMBER_ID, 0),
            (CLUSTER_ELECTION_CAUSE, 0),
        ];
        let (_, findings) =
            cluster_findings_in("cluster-joining-named", 2, Some(&cluster), &joining);
        let message = &findings[1].message;
        assert!(
            message.contains(
                "on this member's log endpoint in CAVALRY_CLUSTER_MEMBERS, [::1]:9022, and \
                 this member's append position must reach the leader"
            ),
            "{message}"
        );
        assert!(
            message.contains(
                "check that member 0's host reaches this member's log endpoint over UDP, and \
                 that this host reaches member 0's consensus endpoint, 127.0.0.1:9001."
            ),
            "{message}"
        );

        // A member the string does not hold, as when doctor was given another cluster's
        // string: the endpoints by their fields, and a quorum without its size.
        let (_, findings) =
            cluster_findings_in("cluster-joining-other", 7, Some(&cluster), &joining);
        let message = &findings[1].message;
        assert!(
            message.contains(
                "on this member's log endpoint, the fourth field of its entry in \
                 CAVALRY_CLUSTER_MEMBERS, and this member's append position must reach the \
                 leader"
            ),
            "{message}"
        );
        assert!(
            message.contains(
                "that this host reaches member 0's consensus endpoint, the third field of \
                 its entry in CAVALRY_CLUSTER_MEMBERS."
            ),
            "{message}"
        );
        let canvass = [
            (CLUSTER_ROLE, 0),
            (CLUSTER_ELECTION_STATE, 1),
            (CLUSTER_LEADERSHIP_TERM_ID, -1),
            (CLUSTER_LEADER_MEMBER_ID, -1),
            (CLUSTER_ELECTION_CAUSE, 0),
        ];
        let (_, findings) =
            cluster_findings_in("cluster-no-leader-other", 7, Some(&cluster), &canvass);
        let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
        assert_eq!(found, ["cluster-member", "cluster-no-leader"]);
        let message = &findings[1].message;
        assert!(
            message.contains(
                "it leads once a quorum of the members in CAVALRY_CLUSTER_MEMBERS has voted \
                 for it"
            ),
            "{message}"
        );
    }

    /// Type id 113 was `cluster.appointed_leader_behind`'s until that counter left
    /// `counters.toml`, and no entry takes the id again (ADR 0107). A counters file
    /// that holds a record of it is read as the same file without the record: no check
    /// reads a record whose type id `counters.toml` does not hold, so the report has
    /// the checks and the findings it had before the record was there, whatever the
    /// record's value.
    #[test]
    fn a_record_of_the_retired_type_113_changes_no_finding() {
        const RETIRED: CounterId = CounterId(113);
        assert!(
            COUNTERS.iter().all(|def| def.id != RETIRED),
            "an entry of counters.toml has id 113, which cluster.appointed_leader_behind \
             had and which is never used again (ADR 0107)"
        );
        let dir = TestDir::new("retired-113");
        let mut counters = CountersFile::create(&dir.0, 256).expect("counters");
        let ring = CommandRing::create(&dir.0, 4096).expect("ring");
        let _consumer = ring.consumer(Duration::from_secs(10)).expect("consumer");
        let member: i32 = 0;
        let mut add = |type_id: CounterId, value: i64| {
            counters
                .allocate(type_id, &member.to_le_bytes(), "cluster 0")
                .expect("a counter")
                .set(value);
        };
        // A member in canvass that follows no leader.
        for (type_id, value) in [
            (CLUSTER_ROLE, 0),
            (CLUSTER_ELECTION_STATE, 1),
            (CLUSTER_LEADERSHIP_TERM_ID, 3),
            (CLUSTER_LEADER_MEMBER_ID, -1),
            (CLUSTER_ELECTION_CAUSE, 0),
        ] {
            add(type_id, value);
        }
        // The whole report but the driver's heartbeat, whose note holds its age.
        let read = || {
            let report = examine(&dir.0);
            let findings: Vec<Finding> = report
                .findings
                .iter()
                .filter(|finding| finding.check != "driver-heartbeat")
                .cloned()
                .collect();
            (report.checks, findings)
        };
        let before = read();
        let cluster: Vec<&str> = before
            .1
            .iter()
            .map(|finding| finding.check)
            .filter(|check| check.starts_with("cluster"))
            .collect();
        assert_eq!(cluster, ["cluster-no-leader", "cluster-member"]);

        // The record, with a value above 0, in the member's key.
        add(RETIRED, 2);
        assert_eq!(read(), before);
    }

    /// Every code of the spec's table of election states has the table's name, and a
    /// code it does not hold, as from a newer driver, is printed as its number.
    #[test]
    fn every_election_state_of_the_spec_is_named() {
        let spec = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../spec/cluster.md"),
        )
        .expect("spec/cluster.md");
        let table: Vec<(i64, String)> = spec
            .lines()
            .skip_while(|line| !line.starts_with("| Code | State |"))
            .skip(2)
            .take_while(|line| line.starts_with('|'))
            .map(|line| {
                let cells: Vec<&str> = line.split('|').map(str::trim).collect();
                (cells[1].parse().expect("a code"), cells[2].to_string())
            })
            .collect();
        assert_eq!(table.len(), ELECTION_STATES.len(), "{table:?}");
        for (code, name) in &table {
            assert_eq!(&election_state_name(*code), name, "code {code}");
        }
        for code in [-1, 18, 99] {
            assert_eq!(
                election_state_name(code),
                format!("state {code}, one this doctor does not know")
            );
        }

        // The note names a state by the table's name, and the note and the finding name
        // a state the table does not hold by its code.
        let (_, findings) = cluster_findings(
            "cluster-catch-up",
            1,
            &[
                (CLUSTER_ROLE, 0),
                (CLUSTER_ELECTION_STATE, 13),
                (CLUSTER_LEADERSHIP_TERM_ID, 2),
            ],
        );
        assert!(
            findings[0]
                .message
                .contains("a follower in term 2, election follower catch-up:"),
            "{}",
            findings[0].message
        );
        let (_, findings) = cluster_findings(
            "cluster-unknown-state",
            1,
            &[(CLUSTER_ROLE, 0), (CLUSTER_ELECTION_STATE, 23)],
        );
        assert!(
            findings[0]
                .message
                .contains("election state 23, one this doctor does not know: append position"),
            "{}",
            findings[0].message
        );
        assert!(
            findings[1]
                .message
                .contains("its election is in state 23, one this doctor does not know."),
            "{}",
            findings[1].message
        );
    }

    /// A member that passed over images its polls could not read is named for each of the
    /// two reasons, with what to look for, and for neither at 0 (ADR 0223).
    #[test]
    fn a_member_that_passed_over_images_is_named_with_what_to_look_for() {
        let led = [
            (CLUSTER_ROLE, 2),
            (CLUSTER_ELECTION_STATE, 17),
            (CLUSTER_LEADERSHIP_TERM_ID, 0),
        ];
        let named = |test: &str, beyond: i64, gone: i64| {
            let mut counters = led.to_vec();
            counters.push((CLUSTER_IMAGES_BEYOND_BOUND, beyond));
            counters.push((CLUSTER_IMAGES_GONE, gone));
            let (_, findings) = cluster_findings(test, 0, &counters);
            findings
                .into_iter()
                .filter(|finding| finding.check.starts_with("cluster.images_"))
                .map(|finding| (finding.check, finding.level, finding.message, finding.doc))
                .collect::<Vec<_>>()
        };
        assert!(named("cluster-images-none", 0, 0).is_empty());
        let found = named("cluster-images", 150, 1);
        assert_eq!(found.len(), 2, "{found:?}");
        for ((check, level, message, doc), (name, begins, says)) in found.iter().zip([
            (
                "cluster.images_beyond_bound",
                "member 0's cluster.images_beyond_bound is 150: More than 256 publications",
                "look for a program that adds publications without closing them",
            ),
            (
                "cluster.images_gone",
                "member 0's cluster.images_gone is 1: This member's process was held up",
                "Look for what holds the process up",
            ),
        ]) {
            assert_eq!((*check, *level, *doc), (name, Level::Warn, DOC_CLUSTER));
            assert!(message.starts_with(begins), "{message}");
            assert!(message.contains(says), "{message}");
        }
    }

    /// The member's counts with a doctor sentence of their own are reported by their
    /// name and that sentence when above 0: a peer of another major, whose consensus
    /// messages the member rejects, beside the `cluster-no-leader` it causes; a follower
    /// that lost its leader's heartbeat and its log image, its election closed again;
    /// and a member that could not write the two files of its log's recordings, or
    /// forgot a recording, the three reported in `MEMBER_COUNTS`' order, each with its
    /// level, its page, its sentence's first words and its instruction, and none of
    /// them reported at 0.
    #[test]
    fn a_member_count_with_a_doctor_sentence_is_reported_with_it() {
        let (_, findings) = cluster_findings(
            "cluster-rejected",
            1,
            &[
                (CLUSTER_ROLE, 0),
                (CLUSTER_ELECTION_STATE, 1),
                (CLUSTER_LEADERSHIP_TERM_ID, -1),
                (CLUSTER_MESSAGES_REJECTED, 12),
                (CLUSTER_LEADER_HEARTBEAT_TIMEOUTS, 0),
                (CLUSTER_LOG_IMAGES_LOST, 0),
            ],
        );
        let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
        assert_eq!(
            found,
            [
                "cluster-member",
                "cluster-no-leader",
                "cluster.messages_rejected"
            ]
        );
        let rejected = &findings[2];
        assert_eq!(rejected.level, Level::Warn);
        assert_eq!(
            rejected.message,
            "member 1's cluster.messages_rejected is 12: Another member sends consensus \
             messages this member cannot read, or a client sends session messages no entry \
             of the log holds: check that every member and every cluster client runs the \
             same major of the cluster protocol, which the cluster-member note of cavalry \
             doctor names on each member, and that a client sends at most 1,344 bytes in a \
             message."
        );
        assert_eq!(rejected.doc, DOC_CLUSTER);

        let (_, findings) = cluster_findings(
            "cluster-heartbeat",
            2,
            &[
                (CLUSTER_ROLE, 0),
                (CLUSTER_ELECTION_STATE, 17),
                (CLUSTER_LEADERSHIP_TERM_ID, 0),
                (CLUSTER_LEADER_HEARTBEAT_TIMEOUTS, 1),
                (CLUSTER_LOG_IMAGES_LOST, 2),
            ],
        );
        let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
        assert_eq!(
            found,
            [
                "cluster-member",
                "cluster.leader_heartbeat_timeouts",
                "cluster.log_images_lost"
            ]
        );
        assert!(
            findings[1].message.starts_with(
                "member 2's cluster.leader_heartbeat_timeouts is 1: The follower stopped \
                 hearing its leader"
            ),
            "{}",
            findings[1].message
        );
        assert!(
            findings[2].message.starts_with(
                "member 2's cluster.log_images_lost is 2: The follower lost the leader's log \
                 stream"
            ),
            "{}",
            findings[2].message
        );

        // A member that could not write the two files of its log's recordings, and
        // one that forgot a recording: each count says what it means and what to do.
        let (_, findings) = cluster_findings(
            "cluster-lists",
            0,
            &[
                (CLUSTER_ROLE, 0),
                (CLUSTER_ELECTION_STATE, 17),
                (CLUSTER_LEADERSHIP_TERM_ID, 3),
                (CLUSTER_LOG_RECORDINGS_UNWRITTEN, 4),
                (CLUSTER_LOG_RECORDINGS_UNSYNCED, 7),
                (CLUSTER_LOG_RECORDINGS_FORGOTTEN, 1),
            ],
        );
        let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
        assert_eq!(
            found,
            [
                "cluster-member",
                "cluster.log_recordings_unwritten",
                "cluster.log_recordings_unsynced",
                "cluster.log_recordings_forgotten"
            ]
        );
        for (finding, begins, holds) in [
            (
                &findings[1],
                "member 0's cluster.log_recordings_unwritten is 4: A member that counts here \
                 cannot write in its driver's directory",
                "check that the driver directory is writable",
            ),
            (
                &findings[2],
                "member 0's cluster.log_recordings_unsynced is 7: A member that counts here \
                 cannot write or sync a file in its log directory",
                "check that the log directory is writable",
            ),
            (
                &findings[3],
                "member 0's cluster.log_recordings_forgotten is 1: This member's log is in \
                 more recordings than a member keeps, 1,024",
                "this member will not start again on this log directory",
            ),
        ] {
            assert_eq!(finding.level, Level::Warn);
            assert_eq!(finding.doc, DOC_CLUSTER);
            assert!(finding.message.starts_with(begins), "{}", finding.message);
            assert!(finding.message.contains(holds), "{}", finding.message);
        }
        // The step that brings every member back says what it costs (work item 825).
        assert!(
            findings[3].message.contains(
                "that gives up everything the cluster has committed. Keep the old log directories"
            ),
            "{}",
            findings[3].message
        );
        // At 0 none of the three is reported.
        let (_, findings) = cluster_findings(
            "cluster-lists-none",
            0,
            &[
                (CLUSTER_ROLE, 0),
                (CLUSTER_ELECTION_STATE, 17),
                (CLUSTER_LEADERSHIP_TERM_ID, 3),
                (CLUSTER_LOG_RECORDINGS_UNWRITTEN, 0),
                (CLUSTER_LOG_RECORDINGS_UNSYNCED, 0),
                (CLUSTER_LOG_RECORDINGS_FORGOTTEN, 0),
            ],
        );
        let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
        assert_eq!(found, ["cluster-member"], "{findings:?}");

        // A member that gave a snapshot up: the count says that nothing committed is
        // lost and where to look, and at 0 it is not reported (ADR 0129).
        let (_, findings) = cluster_findings(
            "cluster-snapshots-failed",
            0,
            &[
                (CLUSTER_ROLE, 0),
                (CLUSTER_ELECTION_STATE, 17),
                (CLUSTER_LEADERSHIP_TERM_ID, 3),
                (CLUSTER_SNAPSHOTS_FAILED, 2),
            ],
        );
        let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
        assert_eq!(found, ["cluster-member", "cluster.snapshots_failed"]);
        let finding = &findings[1];
        assert_eq!(finding.level, Level::Warn);
        assert_eq!(finding.doc, DOC_CLUSTER);
        assert!(
            finding.message.starts_with(
                "member 0's cluster.snapshots_failed is 2: This member gave up a snapshot."
            ),
            "{}",
            finding.message
        );
        // With no counter of the driver above 0 it says what else it is: a slow step, a
        // member's log the recorder did not sync to the snapshot's position in time
        // (ADR 0143), or a second snapshot asked for while one was being taken, and
        // where that shows.
        assert!(
            finding
                .message
                .contains("the recorder took longer than 2 s to sync this member's log"),
            "{}",
            finding.message
        );
        assert!(
            finding.message.contains(
                "a second snapshot was asked for while one was being taken: \
                 cluster.snapshot_actions on the leader then rose twice within a few seconds"
            ),
            "{}",
            finding.message
        );
        assert!(
            finding.message.contains("nothing committed is lost"),
            "{}",
            finding.message
        );
        let (_, findings) = cluster_findings(
            "cluster-snapshots-failed-none",
            0,
            &[
                (CLUSTER_ROLE, 0),
                (CLUSTER_ELECTION_STATE, 17),
                (CLUSTER_LEADERSHIP_TERM_ID, 3),
                (CLUSTER_SNAPSHOTS_FAILED, 0),
            ],
        );
        let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
        assert_eq!(found, ["cluster-member"], "{findings:?}");

        // A member whose start passed a snapshot over: the count says that nothing
        // committed is lost and what became of the snapshot's recording, and at 0 it
        // is not reported (ADR 0130).
        let (_, findings) = cluster_findings(
            "cluster-snapshots-passed-over",
            0,
            &[
                (CLUSTER_ROLE, 0),
                (CLUSTER_ELECTION_STATE, 17),
                (CLUSTER_LEADERSHIP_TERM_ID, 3),
                (CLUSTER_SNAPSHOTS_PASSED_OVER, 1),
            ],
        );
        let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
        assert_eq!(found, ["cluster-member", "cluster.snapshots_passed_over"]);
        let finding = &findings[1];
        assert_eq!(finding.level, Level::Warn);
        assert_eq!(finding.doc, DOC_CLUSTER);
        assert!(
            finding.message.starts_with(
                "member 0's cluster.snapshots_passed_over is 1: This member started from an \
                 older snapshot than its newest, or from none"
            ),
            "{}",
            finding.message
        );
        for holds in ["Nothing committed is lost", "recording.invalidated"] {
            assert!(finding.message.contains(holds), "{}", finding.message);
        }
        let (_, findings) = cluster_findings(
            "cluster-snapshots-passed-over-none",
            0,
            &[
                (CLUSTER_ROLE, 0),
                (CLUSTER_ELECTION_STATE, 17),
                (CLUSTER_LEADERSHIP_TERM_ID, 3),
                (CLUSTER_SNAPSHOTS_PASSED_OVER, 0),
            ],
        );
        let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
        assert_eq!(found, ["cluster-member"], "{findings:?}");

        // The snapshots of the service beside the member: an ack the member listed
        // nothing for, and a snapshot the service gave up, each with what to check;
        // at 0 neither is reported (ADR 0131).
        let (_, findings) = cluster_findings(
            "cluster-service-snapshots",
            0,
            &[
                (CLUSTER_ROLE, 0),
                (CLUSTER_ELECTION_STATE, 17),
                (CLUSTER_LEADERSHIP_TERM_ID, 3),
                (CLUSTER_SERVICE_ACKS_REJECTED, 3),
                (CLUSTER_SERVICE_SNAPSHOTS_FAILED, 1),
                (CLUSTER_SERVICE_SNAPSHOTS_PASSED_OVER, 1),
            ],
        );
        let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
        assert_eq!(
            found,
            [
                "cluster-member",
                "cluster.service_acks_rejected",
                "cluster.service_snapshots_failed",
                "cluster.service_snapshots_passed_over"
            ]
        );
        for (finding, begins, holds) in [
            (
                &findings[1],
                "member 0's cluster.service_acks_rejected is 3: A service beside this member \
                 said it took a snapshot that the member could not list",
                "run one service beside each member",
            ),
            (
                &findings[2],
                "member 0's cluster.service_snapshots_failed is 1: The service beside this \
                 member took no snapshot where its program gave its state",
                "Check that the member runs",
            ),
            (
                &findings[3],
                "member 0's cluster.service_snapshots_passed_over is 1: The service beside \
                 this member started from position 0 and not from its snapshot",
                "Start the service once more first",
            ),
        ] {
            assert_eq!(finding.level, Level::Warn);
            assert_eq!(finding.doc, DOC_CLUSTER);
            assert!(finding.message.starts_with(begins), "{}", finding.message);
            assert!(finding.message.contains(holds), "{}", finding.message);
            assert!(
                finding.message.contains("Nothing committed is lost"),
                "{}",
                finding.message
            );
        }
        let (_, findings) = cluster_findings(
            "cluster-service-snapshots-none",
            0,
            &[
                (CLUSTER_ROLE, 0),
                (CLUSTER_ELECTION_STATE, 17),
                (CLUSTER_LEADERSHIP_TERM_ID, 3),
                (CLUSTER_SERVICE_ACKS_REJECTED, 0),
                (CLUSTER_SERVICE_SNAPSHOTS_FAILED, 0),
                (CLUSTER_SERVICE_SNAPSHOTS_PASSED_OVER, 0),
            ],
        );
        let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
        assert_eq!(found, ["cluster-member"], "{findings:?}");
    }

    /// A member that owes a truncation whose command faulted is named while it owes
    /// it, with the position it owes and the end it reports, and the truncation that
    /// faulted is reported with what the member does meanwhile (ADR 0148). Once a
    /// truncation to that position has finished the gauge is −1 and the member is not
    /// named; the count, which does not fall, is still reported.
    #[test]
    fn a_member_that_owes_a_truncation_is_named_until_it_finishes() {
        let owing = [
            (CLUSTER_ROLE, 0),
            (CLUSTER_ELECTION_STATE, 1),
            (CLUSTER_LEADERSHIP_TERM_ID, 2),
            (CLUSTER_LEADER_MEMBER_ID, -1),
            (CLUSTER_APPEND_POSITION, 4096),
            (CLUSTER_TRUNCATION_OWED, 1024),
            (CLUSTER_TRUNCATIONS_FAULTED, 1),
        ];
        let (_, findings) = cluster_findings("truncation-owed", 2, &owing);
        let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
        assert!(found.contains(&"cluster.truncation_owed"), "{findings:?}");
        assert!(
            found.contains(&"cluster.truncations_faulted"),
            "{findings:?}"
        );
        let owed = findings
            .iter()
            .find(|finding| finding.check == "cluster.truncation_owed")
            .expect("the owed truncation");
        assert_eq!(owed.level, Level::Warn);
        assert!(
            owed.message.starts_with(
                "member 2's cluster.truncation_owed is 1024 and its cluster.append_position \
                 4096: This member is out of the log until a truncation of its log finishes"
            ),
            "{}",
            owed.message
        );
        assert_eq!(owed.doc, DOC_CLUSTER);
        let faulted = findings
            .iter()
            .find(|finding| finding.check == "cluster.truncations_faulted")
            .expect("the count");
        assert!(
            faulted
                .message
                .starts_with("member 2's cluster.truncations_faulted is 1: A truncation"),
            "{}",
            faulted.message
        );

        let finished = [
            (CLUSTER_ROLE, 0),
            (CLUSTER_ELECTION_STATE, 17),
            (CLUSTER_LEADERSHIP_TERM_ID, 3),
            (CLUSTER_LEADER_MEMBER_ID, 1),
            (CLUSTER_APPEND_POSITION, 8192),
            (CLUSTER_TRUNCATION_OWED, -1),
            (CLUSTER_TRUNCATIONS_FAULTED, 1),
        ];
        let (_, findings) = cluster_findings("truncation-finished", 2, &finished);
        let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
        assert!(!found.contains(&"cluster.truncation_owed"), "{findings:?}");
        assert!(
            found.contains(&"cluster.truncations_faulted"),
            "{findings:?}"
        );
    }

    /// A leader beside which no service runs is named (ADR 0167): with a warning when
    /// it holds timers, which a service told it of and has since stopped, and with a
    /// note when it holds none, as in a cluster that runs no program yet. What says
    /// that a service runs is any one of the counters a service adds, keyed by the
    /// member: another member's, a client's session's and the member's own counters
    /// of its service's snapshots say nothing. A follower and a leader whose election
    /// is open are told of in neither. Neither line says "cluster member", the words
    /// by which `docs/tutorials/run-a-cluster.md` picks the member's own note.
    #[test]
    fn a_leader_beside_which_no_service_runs_is_named() {
        let member = |role: i64, state: i64, more: &[(CounterId, i64)]| {
            let mut counters = vec![
                (CLUSTER_ROLE, role),
                (CLUSTER_ELECTION_STATE, state),
                (CLUSTER_LEADERSHIP_TERM_ID, 3),
                (CLUSTER_LEADER_MEMBER_ID, 1),
                (CLUSTER_APPEND_POSITION, 4096),
                (CLUSTER_COMMIT_POSITION, 4096),
            ];
            counters.extend_from_slice(more);
            counters
        };
        let of = |findings: &[Finding]| -> Vec<(&'static str, Level, String)> {
            findings
                .iter()
                .map(|finding| {
                    assert_eq!(finding.doc, DOC_CLUSTER);
                    assert!(
                        !finding.message.contains("cluster member"),
                        "{}",
                        finding.message
                    );
                    (finding.check, finding.level, finding.message.clone())
                })
                .collect()
        };
        let none = "this driver's counters hold none of the counters a service adds for the \
                    member, cluster.replies_dropped among them";
        let started = "A program that started a moment ago has not added them yet: run doctor \
                       again.";
        let warning = |timers: &str| {
            (
                "cluster-no-service",
                Level::Warn,
                format!(
                    "the leader, member 1, holds {timers} that a service told it of, its \
                     cluster.timers, and no service runs beside it: {none}. The program \
                     beside this member has stopped; one that was killed is seen here once \
                     its client has timed out, about 10 s later. While it is stopped, the \
                     member is told of no timer and appends one event at the most for each \
                     it holds, and nothing answers what is appended in its term: where the \
                     program runs beside the other members, its timers wait while this \
                     member leads. Start the program beside this member; a client whose \
                     message got no reply sends it again. \
                     {started}"
                ),
            )
        };
        let note = (
            "cluster-no-service",
            Level::Note,
            format!(
                "no service runs beside the leader, member 1: {none}. Where a program runs \
                 beside the other members, its timers wait and nothing answers what is \
                 appended in this term while this member leads: start the program beside \
                 this member too. A cluster that runs no program yet has nothing to start. \
                 {started}"
            ),
        );
        // The program beside the leader has stopped, and its counters went with it: the
        // member holds the timers it was last told of.
        for (held, timers) in [(1, "1 timer"), (3, "3 timers")] {
            let findings = cluster_findings_beside(
                "service-stopped",
                1,
                &member(2, 17, &[(CLUSTER_TIMERS, held)]),
                &[],
            );
            assert_eq!(of(&findings), [warning(timers)]);
        }
        // What is no service's counter for this member says nothing: a service's
        // beside another member, a client's session's, whose key begins with the same
        // four bytes as the member's id, and the member's own counters of its
        // service's snapshots and acks.
        let findings = cluster_findings_beside(
            "service-others",
            1,
            &member(
                2,
                17,
                &[
                    (CLUSTER_TIMERS, 2),
                    (CLUSTER_SERVICE_ACKS_REJECTED, 0),
                    (CLUSTER_SNAPSHOTS_FAILED, 0),
                ],
            ),
            &[(CLUSTER_REPLIES_DROPPED, 2), (CLUSTER_REPLIES_STALE, 1)],
        );
        // The other member's counter is read as a member 2 that has no leader, as any
        // counter keyed by a member is: that finding is member 2's, and is set aside.
        let own: Vec<Finding> = findings
            .into_iter()
            .filter(|finding| finding.check != "cluster-no-leader")
            .collect();
        assert_eq!(of(&own), [warning("2 timers")]);
        // A leader that holds no timer, and one of a build without the gauge: a note.
        for (name, more) in [
            ("service-none", &[(CLUSTER_TIMERS, 0)][..]),
            ("service-none-older-build", &[][..]),
        ] {
            let findings = cluster_findings_beside(name, 1, &member(2, 17, more), &[]);
            assert_eq!(of(&findings), std::slice::from_ref(&note), "{name}");
        }
        // Each of a service's counters, alone, is a service that runs: nothing. The
        // eight are named here and not taken from the list under test: those that
        // `crates/cavalry-client/src/service.rs` adds.
        let adds = [
            CLUSTER_REPLIES_DROPPED,
            CLUSTER_SERVICE_SNAPSHOT_START_POSITION,
            CLUSTER_SERVICE_SNAPSHOTS_PASSED_OVER,
            CLUSTER_SERVICE_SNAPSHOTS_TAKEN,
            CLUSTER_SERVICE_SNAPSHOTS_FAILED,
            CLUSTER_SERVICE_TIMERS,
            CLUSTER_SERVICE_TIMER_EVENTS_PASSED_OVER,
            CLUSTER_SERVICE_TIMER_CANCELS_DROPPED,
        ];
        // And every other counter of the cluster that is keyed by a member, the
        // member's own, is no service's: a leader that holds them all, as a real
        // member does, and none of the eight, has the warning. A list that named one
        // of the member's own would find a service beside every member.
        let mut whole = member(2, 17, &[(CLUSTER_TIMERS, 2)]);
        for def in COUNTERS.iter() {
            let named = whole.iter().any(|(counter, _)| *counter == def.id);
            if def.name.starts_with("cluster.")
                && !named
                && !adds.contains(&def.id)
                && !SESSION_COUNTS.contains(&def.id)
                && def.id != CLUSTER_CONTROL_TOGGLE
            {
                whole.push((def.id, 0));
            }
        }
        assert!(whole.len() > 60, "{}", whole.len());
        let findings = cluster_findings_beside("service-whole-member", 1, &whole, &[]);
        let own: Vec<Finding> = findings
            .into_iter()
            .filter(|finding| finding.check == "cluster-no-service")
            .collect();
        assert_eq!(of(&own), [warning("2 timers")]);
        for counter in adds {
            let findings = cluster_findings_beside(
                "service-runs",
                1,
                &member(2, 17, &[(CLUSTER_TIMERS, 1)]),
                &[(counter, 1)],
            );
            assert_eq!(of(&findings), [], "{counter:?}");
        }
        // Nothing for a follower, nor for a leader whose election is open, with no
        // service beside it.
        for (name, counters) in [
            ("service-follower", member(0, 17, &[(CLUSTER_TIMERS, 1)])),
            (
                "service-election-open",
                member(2, 5, &[(CLUSTER_TIMERS, 1)]),
            ),
        ] {
            let findings = cluster_findings_beside(name, 1, &counters, &[]);
            assert!(
                !findings
                    .iter()
                    .any(|finding| finding.check == "cluster-no-service"),
                "{name}: {findings:?}"
            );
        }
        // The gauge of a service's timers is one of the eight, so a leader that holds
        // no timer beside a service that has some gets the older warning, and nothing
        // of a missing service.
        let findings = cluster_findings_beside(
            "service-gauge",
            1,
            &member(2, 17, &[(CLUSTER_TIMERS, 0), (CLUSTER_SERVICE_TIMERS, 3)]),
            &[],
        );
        let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
        assert_eq!(found, ["cluster.timers"]);
    }

    /// A leader that holds no timer is named when the service beside it has timers
    /// pending, with both counts and what to check; a leader beside which no service
    /// has added its gauge, as beside a service of a build before ADR 0168 whose
    /// program schedules no timer, a
    /// leader that holds timers, a leader beside a service with none pending, a
    /// follower and a member of a build without the gauge are told of in nothing
    /// (ADR 0151). A member that removed
    /// every timer it held, and a service that dropped a cancel, are reported with
    /// what they mean.
    #[test]
    fn a_leader_that_was_told_of_no_timer_is_named() {
        let leader = |more: &[(CounterId, i64)]| {
            let mut counters = vec![
                (CLUSTER_ROLE, 2),
                (CLUSTER_ELECTION_STATE, 17),
                (CLUSTER_LEADERSHIP_TERM_ID, 3),
                (CLUSTER_LEADER_MEMBER_ID, 1),
                (CLUSTER_APPEND_POSITION, 4096),
                (CLUSTER_COMMIT_POSITION, 4096),
            ];
            counters.extend_from_slice(more);
            counters
        };
        let checks = |name: &str, counters: &[(CounterId, i64)]| {
            let (_, findings) = cluster_findings(name, 1, counters);
            findings
        };
        // The service has timers and the leader none: a warning with both counts.
        let findings = checks(
            "timers-untold",
            &leader(&[(CLUSTER_TIMERS, 0), (CLUSTER_SERVICE_TIMERS, 3)]),
        );
        let untold = findings
            .iter()
            .find(|finding| finding.check == "cluster.timers")
            .unwrap_or_else(|| panic!("{findings:?}"));
        assert_eq!(untold.level, Level::Warn);
        assert!(
            untold.message.starts_with(
                "the leader, member 1, holds no timer, its cluster.timers is 0, and the \
                 service beside it has 3 pending, its cluster.service_timers: where a second \
                 run of doctor says the same, the member is not told of them, and they wait \
                 while it leads. Read it beside cluster.service_timers on the same host."
            ),
            "{}",
            untold.message
        );
        assert_eq!(untold.doc, DOC_CLUSTER);
        // Nothing of timers for: a leader beside which no service has added its
        // gauge, a leader that holds some, a leader beside a service with none
        // pending, a member of a build without the gauge, and a follower.
        let follower = [
            (CLUSTER_ROLE, 0),
            (CLUSTER_ELECTION_STATE, 17),
            (CLUSTER_LEADERSHIP_TERM_ID, 3),
            (CLUSTER_LEADER_MEMBER_ID, 2),
            (CLUSTER_APPEND_POSITION, 4096),
            (CLUSTER_COMMIT_POSITION, 4096),
            (CLUSTER_TIMERS, 0),
            (CLUSTER_SERVICE_TIMERS, 3),
        ];
        for (name, counters) in [
            ("timers-no-service", leader(&[(CLUSTER_TIMERS, 0)])),
            (
                "timers-held",
                leader(&[(CLUSTER_TIMERS, 3), (CLUSTER_SERVICE_TIMERS, 3)]),
            ),
            (
                "timers-none-pending",
                leader(&[(CLUSTER_TIMERS, 0), (CLUSTER_SERVICE_TIMERS, 0)]),
            ),
            ("timers-older-build", leader(&[(CLUSTER_SERVICE_TIMERS, 3)])),
            ("timers-follower", follower.to_vec()),
        ] {
            let findings = checks(name, &counters);
            assert!(
                !findings
                    .iter()
                    .any(|finding| finding.check == "cluster.timers"),
                "{name}: {findings:?}"
            );
        }
        // A table that the member cleared, and a cancel its service dropped.
        let findings = checks(
            "timers-counts",
            &leader(&[
                (CLUSTER_TIMERS, 2),
                (CLUSTER_SERVICE_TIMERS, 2),
                (CLUSTER_TIMERS_CLEARED, 1),
                (CLUSTER_SERVICE_TIMER_CANCELS_DROPPED, 4),
            ]),
        );
        let cleared = findings
            .iter()
            .find(|finding| finding.check == "cluster.timers_cleared")
            .unwrap_or_else(|| panic!("{findings:?}"));
        assert!(
            cleared.message.starts_with(
                "member 1's cluster.timers_cleared is 1: This member's table of timers was \
                 full, 2,048, with no timer in it whose event the member had appended"
            ),
            "{}",
            cleared.message
        );
        let dropped = findings
            .iter()
            .find(|finding| finding.check == "cluster.service_timer_cancels_dropped")
            .unwrap_or_else(|| panic!("{findings:?}"));
        assert!(
            dropped.message.starts_with(
                "member 1's cluster.service_timer_cancels_dropped is 4: The service beside \
                 this member could not tell it of cancels"
            ),
            "{}",
            dropped.message
        );
    }

    /// A member that removed every timer it held, its table full with no timer
    /// marked, is reported with what that means, what it costs and what to check
    /// (ADR 0151); a member that never did is told of in nothing.
    #[test]
    fn a_member_that_cleared_its_timers_is_reported() {
        let leader = |cleared: i64| {
            [
                (CLUSTER_ROLE, 2),
                (CLUSTER_ELECTION_STATE, 17),
                (CLUSTER_LEADERSHIP_TERM_ID, 3),
                (CLUSTER_LEADER_MEMBER_ID, 1),
                (CLUSTER_APPEND_POSITION, 4096),
                (CLUSTER_COMMIT_POSITION, 4096),
                (CLUSTER_TIMERS_CLEARED, cleared),
            ]
        };
        let (_, findings) = cluster_findings("timers-cleared", 1, &leader(1));
        let cleared = findings
            .iter()
            .find(|finding| finding.check == "cluster.timers_cleared")
            .unwrap_or_else(|| panic!("{findings:?}"));
        assert_eq!(cleared.level, Level::Warn);
        assert!(
            cleared.message.starts_with(
                "member 1's cluster.timers_cleared is 1: This member's table of timers was \
                 full, 2,048, with no timer in it whose event the member had appended"
            ),
            "{}",
            cleared.message
        );
        let (_, findings) = cluster_findings("timers-not-cleared", 1, &leader(0));
        assert!(
            !findings
                .iter()
                .any(|finding| finding.check == "cluster.timers_cleared"),
            "{findings:?}"
        );
    }

    /// A member that came back on an empty log directory and has not caught up with
    /// its vote floor is named, with where its log is and how far it has to go, and
    /// the requests it left unanswered meanwhile are reported with what they mean
    /// (ADR 0145); one at or past its floor that has not joined the live log since it
    /// started is named too, since it still withholds (ADR 0161), and one of version 3
    /// that no leader has answered, or whose log is short of the answer (ADR 0163).
    /// Once its floor is
    /// cleared, doctor says nothing of it. One that
    /// has taken no leader yet, waiting to hear a voter, is reported with the leaders
    /// it passed over and what to start; once it has a leader, or its log holds
    /// anything, in a later election too, those are history and are not reported. A
    /// standby below a floor is not named: it has no vote to withhold.
    #[test]
    fn a_member_below_its_vote_floor_is_named_and_its_withheld_votes_explained() {
        let below = [
            (CLUSTER_ROLE, 0),
            (CLUSTER_ELECTION_STATE, 17),
            (CLUSTER_LEADERSHIP_TERM_ID, 2),
            (CLUSTER_LEADER_MEMBER_ID, 1),
            (CLUSTER_APPEND_POSITION, 4096),
            (CLUSTER_VOTE_FLOOR, 1 << 20),
            (CLUSTER_VOTES_WITHHELD, 3),
        ];
        let (_, findings) = cluster_findings("vote-floor-below", 2, &below);
        let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
        assert_eq!(
            found,
            [
                "cluster-member",
                "cluster.vote_floor",
                "cluster.votes_withheld"
            ],
            "{findings:?}"
        );
        let floor = &findings[1];
        assert_eq!(floor.level, Level::Warn);
        assert!(
            floor.message.starts_with(
                "member 2's cluster.vote_floor is 1048576 and its cluster.append_position \
                 4096, 1044480 bytes short: This member took a leader with its log empty"
            ),
            "{}",
            floor.message
        );
        assert!(
            floor
                .message
                .contains("the cluster tolerates one failed member fewer meanwhile"),
            "{}",
            floor.message
        );
        // The step that brings every member back says what it costs (work item 825).
        assert!(
            floor.message.contains(
                "that gives up everything the cluster has committed. Keep the old log directories"
            ),
            "{}",
            floor.message
        );
        assert_eq!(floor.doc, DOC_CLUSTER);
        let withheld = &findings[2];
        assert!(
            withheld
                .message
                .starts_with("member 2's cluster.votes_withheld is 3: This member lost its log"),
            "{}",
            withheld.message
        );
        // A floor from a start that found recordings missing is a cause too (ADR 0213).
        assert!(
            withheld
                .message
                .contains("its start found the last recordings of its log missing"),
            "{}",
            withheld.message
        );

        // At its floor and still holding it, it withholds until it joins the live log
        // in this run too, and doctor says so (ADR 0161).
        let reached = [
            (CLUSTER_ROLE, 0),
            (CLUSTER_ELECTION_STATE, 1),
            (CLUSTER_LEADERSHIP_TERM_ID, 2),
            (CLUSTER_LEADER_MEMBER_ID, 1),
            (CLUSTER_APPEND_POSITION, 1 << 20),
            (CLUSTER_VOTE_FLOOR, 1 << 20),
            (CLUSTER_VOTES_WITHHELD, 0),
            (CLUSTER_VOTE_FLOORS_CLEARED, 0),
        ];
        let (_, findings) = cluster_findings("vote-floor-reached", 2, &reached);
        let floor = findings
            .iter()
            .find(|finding| finding.check == "cluster.vote_floor")
            .expect("a floor held is named");
        assert!(
            floor.message.starts_with(
                "member 2's cluster.vote_floor is 1048576 and its cluster.append_position \
                 1048576, at or past it, and it has not yet joined its leader's live log \
                 since it last started or stored the floor: "
            ),
            "{}",
            floor.message
        );
        assert!(
            floor
                .message
                .contains("it waits for the live log too, not for the position alone"),
            "{}",
            floor.message
        );

        // A member of a build before ADR 0161, which registers no
        // cluster.vote_floors_cleared, votes once its log has reached its floor, which
        // it never clears: at its floor, doctor names it all the same, since a later
        // build withholds on that floor, so that an upgrade waits on it (ADR 0163).
        let older = [
            (CLUSTER_ROLE, 0),
            (CLUSTER_ELECTION_STATE, 17),
            (CLUSTER_LEADERSHIP_TERM_ID, 2),
            (CLUSTER_LEADER_MEMBER_ID, 1),
            (CLUSTER_APPEND_POSITION, 1 << 20),
            (CLUSTER_VOTE_FLOOR, 1 << 20),
            (CLUSTER_VOTES_WITHHELD, 0),
        ];
        let (_, findings) = cluster_findings("vote-floor-older-build", 2, &older);
        let floor = findings
            .iter()
            .find(|finding| finding.check == "cluster.vote_floor")
            .unwrap_or_else(|| panic!("{findings:?}"));
        assert_eq!(floor.level, Level::Warn);
        assert!(
            floor
                .message
                .contains("in a build before ADR 0161, which votes now but never clears the floor"),
            "{}",
            floor.message
        );

        // A member of version 3 waits for its leader's answer to its present run as
        // well (ADR 0163): none yet, as beside a leader of an earlier version, and one its
        // log has not reached, are each said so.
        for (name, answer, says) in [
            (
                "vote-floor-unanswered",
                -1,
                "and no leader has answered it in this run: it clears only once a leader \
                 of version 3 or later answers it",
            ),
            (
                "vote-floor-short-of-the-answer",
                (1 << 20) + 4096,
                "4096 bytes short of its leader's answer at 1052672",
            ),
        ] {
            let waiting = [
                (CLUSTER_ROLE, 0),
                (CLUSTER_ELECTION_STATE, 17),
                (CLUSTER_LEADERSHIP_TERM_ID, 2),
                (CLUSTER_LEADER_MEMBER_ID, 1),
                (CLUSTER_APPEND_POSITION, 1 << 20),
                (CLUSTER_VOTE_FLOOR, 1 << 19),
                (CLUSTER_VOTES_WITHHELD, 0),
                (CLUSTER_VOTE_FLOORS_CLEARED, 0),
                (CLUSTER_FLOOR_ANSWER, answer),
            ];
            let (_, findings) = cluster_findings(name, 2, &waiting);
            let floor = findings
                .iter()
                .find(|finding| finding.check == "cluster.vote_floor")
                .unwrap_or_else(|| panic!("{name}: {findings:?}"));
            assert_eq!(floor.level, Level::Warn, "{name}");
            assert!(floor.message.contains(says), "{name}: {}", floor.message);
        }

        // Its floor cleared, once it joined the live log, it votes as any voter, and
        // doctor names nothing.
        let cleared = [
            (CLUSTER_ROLE, 0),
            (CLUSTER_ELECTION_STATE, 17),
            (CLUSTER_LEADERSHIP_TERM_ID, 2),
            (CLUSTER_LEADER_MEMBER_ID, 1),
            (CLUSTER_APPEND_POSITION, 1 << 20),
            (CLUSTER_VOTE_FLOOR, -1),
            (CLUSTER_VOTES_WITHHELD, 0),
        ];
        let (_, findings) = cluster_findings("vote-floor-cleared", 2, &cleared);
        let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
        assert_eq!(found, ["cluster-member"], "{findings:?}");

        // Before it takes a leader it has no floor, and the leaders it passed over
        // name the voter it waits for.
        let waiting = [
            (CLUSTER_ROLE, 0),
            (CLUSTER_ELECTION_STATE, 1),
            (CLUSTER_LEADERSHIP_TERM_ID, -1),
            (CLUSTER_APPEND_POSITION, 0),
            (CLUSTER_VOTE_FLOOR, -1),
            (CLUSTER_LEADERS_WITHHELD, 4),
        ];
        let (_, findings) = cluster_findings("vote-floor-waiting", 2, &waiting);
        let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
        assert!(!found.contains(&"cluster.vote_floor"), "{findings:?}");
        let passed_over = findings
            .iter()
            .find(|finding| finding.check == "cluster.leaders_withheld")
            .expect("the leaders it passed over are reported");
        assert_eq!(passed_over.level, Level::Warn);
        assert!(
            passed_over.message.starts_with(
                "member 2's cluster.leaders_withheld is 4: This member started on an empty \
                 log directory and a leader answered it"
            ),
            "{}",
            passed_over.message
        );
        assert_eq!(passed_over.doc, DOC_CLUSTER);

        // Once it has taken a leader, the leaders it passed over before are history.
        let joined = [
            (CLUSTER_ROLE, 0),
            (CLUSTER_ELECTION_STATE, 17),
            (CLUSTER_LEADERSHIP_TERM_ID, 2),
            (CLUSTER_LEADER_MEMBER_ID, 1),
            (CLUSTER_APPEND_POSITION, 1 << 20),
            // Joined the live log, its floor is cleared (ADR 0161).
            (CLUSTER_VOTE_FLOOR, -1),
            (CLUSTER_LEADERS_WITHHELD, 1),
        ];
        let (_, findings) = cluster_findings("vote-floor-joined", 2, &joined);
        let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
        assert_eq!(found, ["cluster-member"], "{findings:?}");

        // In a later election, its leader gone and its log caught up, they are history
        // still: the line names no voter it waits for, since it waits for none.
        let later = [
            (CLUSTER_ROLE, 0),
            (CLUSTER_ELECTION_STATE, 1),
            (CLUSTER_LEADERSHIP_TERM_ID, 2),
            (CLUSTER_LEADER_MEMBER_ID, -1),
            (CLUSTER_APPEND_POSITION, 1 << 20),
            (CLUSTER_VOTE_FLOOR, -1),
            (CLUSTER_LEADERS_WITHHELD, 1),
        ];
        let (_, findings) = cluster_findings("vote-floor-later-election", 2, &later);
        let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
        assert!(!found.contains(&"cluster.leaders_withheld"), "{findings:?}");
        assert!(found.contains(&"cluster-no-leader"), "{findings:?}");

        // A standby that catches up from an empty log directory stores a floor too,
        // and has no vote to withhold: its note says what it is, and nothing more.
        let standby = [
            (CLUSTER_ROLE, 0),
            (CLUSTER_ELECTION_STATE, 17),
            (CLUSTER_LEADERSHIP_TERM_ID, 2),
            (CLUSTER_LEADER_MEMBER_ID, 1),
            (CLUSTER_STANDBY, 1),
            (CLUSTER_APPEND_POSITION, 4096),
            (CLUSTER_VOTE_FLOOR, 1 << 20),
        ];
        let (_, findings) = cluster_findings("vote-floor-standby", 3, &standby);
        let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
        assert_eq!(found, ["cluster-member"], "{findings:?}");
        assert!(
            findings[0]
                .message
                .contains("a standby, which follows the log and has no vote,"),
            "{}",
            findings[0].message
        );
    }

    const THREE_VOTERS_AND_A_STANDBY: &str = "0,127.0.0.1:9000,127.0.0.1:9001,127.0.0.1:9002,127.0.0.1:9003,127.0.0.1:9004\
                                 |1,127.0.0.1:9010,127.0.0.1:9011,127.0.0.1:9012,127.0.0.1:9013,127.0.0.1:9014\
                                 |2,127.0.0.1:9020,127.0.0.1:9021,127.0.0.1:9022,127.0.0.1:9023,127.0.0.1:9024\
                                 |3,127.0.0.1:9030,127.0.0.1:9031,127.0.0.1:9032,127.0.0.1:9033,127.0.0.1:9034,standby";

    /// A leader that names a recording its driver does not make records nothing, and its
    /// append and commit positions are equal as an idle leader's are (ADR 0231). A leader
    /// whose recording is made, one that names none yet, a follower and a member in an
    /// election have no such finding.
    #[test]
    fn a_leader_whose_recording_has_ended_is_told_that_it_records_nothing() {
        let found = |test: &str, role: i64, state: i64, recording: i64, made: &[i64]| {
            let dir = TestDir::new(test);
            let mut file = CountersFile::create(&dir.0, 1024).expect("the counters file");
            for (type_id, value) in [
                (CLUSTER_ROLE, role),
                (CLUSTER_ELECTION_STATE, state),
                (CLUSTER_LEADERSHIP_TERM_ID, 1),
                (CLUSTER_LEADER_MEMBER_ID, 1),
                (CLUSTER_APPEND_POSITION, 1120),
                (CLUSTER_COMMIT_POSITION, 1120),
                (CLUSTER_LOG_RECORDING_ID, recording),
            ] {
                let counter = file
                    .allocate(type_id, &1i32.to_le_bytes(), "cluster 1")
                    .expect("a counter");
                counter.set(value);
            }
            for recording in made {
                file.allocate(
                    RECORDING_POSITION,
                    &recording.to_le_bytes(),
                    &format!("recording.position {recording} 77 100"),
                )
                .expect("the recording's position");
            }
            let reader = CountersReader::open(&dir.0).expect("opens");
            let mut findings = Vec::new();
            cluster_checks(&reader, true, None, &mut findings);
            findings
                .into_iter()
                .find(|finding| finding.check == "cluster-leader-not-recorded")
        };
        let ended = found("leader-not-recorded", 2, 17, 1, &[0]).expect("the finding");
        assert_eq!((ended.level, ended.doc), (Level::Warn, DOC_CLUSTER));
        assert!(
            ended.message.starts_with(
                "the leader, member 1, holds recording 1 as that of its log, and its driver is \
                 not making that recording"
            ) && ended.message.contains(DOC_BEFORE_A_STOP),
            "{}",
            ended.message
        );
        for (test, role, state, recording, made) in [
            ("leader-recorded", 2, 17, 1, &[0i64, 1][..]),
            ("leader-names-none", 2, 17, -1, &[]),
            ("leader-in-its-election", 2, 5, 1, &[]),
            ("follower-not-recorded", 0, 17, 1, &[]),
        ] {
            assert!(
                found(test, role, state, recording, made).is_none(),
                "{test}"
            );
        }
    }

    /// A member that holds sixteen recordings of earlier runs, elected to lead, is told what
    /// it waits for, wherever a killed run's counters stand beside its own (ADR 0231). One
    /// that turned as many away and leads is told nothing of it, nor is one that leads a
    /// later term, one below the bound, or one that leads beside what is left of a run that
    /// was killed while it waited: its counters, and its sixteen recordings still made.
    #[test]
    fn a_member_that_waits_for_its_earlier_runs_publications_is_told_what_it_waits_for() {
        // Each run: its election state, its recording and what it turned away.
        let found = |test: &str, runs: &[(i64, i64, i64)], made: i64| {
            let dir = TestDir::new(test);
            let mut file = CountersFile::create(&dir.0, 1024).expect("the counters file");
            for &(state, recording, turned_away) in runs {
                for (type_id, value) in [
                    (CLUSTER_ROLE, 2),
                    (CLUSTER_ELECTION_STATE, state),
                    (CLUSTER_LEADERSHIP_TERM_ID, 1),
                    (CLUSTER_LEADER_MEMBER_ID, 1),
                    (CLUSTER_APPEND_POSITION, 1120),
                    (CLUSTER_COMMIT_POSITION, 0),
                    (CLUSTER_LOG_RECORDING_ID, recording),
                    (CLUSTER_LOG_RECORDINGS_TURNED_AWAY, turned_away),
                ] {
                    file.allocate(type_id, &1i32.to_le_bytes(), "cluster 1")
                        .expect("a counter")
                        .set(value);
                }
            }
            for recording in 1..=made {
                file.allocate(
                    RECORDING_POSITION,
                    &recording.to_le_bytes(),
                    &format!("recording.position {recording} 77 100"),
                )
                .expect("the recording's position");
            }
            let reader = CountersReader::open(&dir.0).expect("opens");
            let mut findings = Vec::new();
            cluster_checks(&reader, true, None, &mut findings);
            findings
                .into_iter()
                .find(|finding| finding.check == "cluster-earlier-publications")
        };
        let (killed, waits) = ((17, 0, 0), (5, -1, 16));
        for (test, runs) in [
            ("earlier-alone", &[waits][..]),
            ("earlier-after-the-killed-run", &[killed, waits]),
            ("earlier-before-the-killed-run", &[waits, killed]),
        ] {
            let told = found(test, runs, 16).unwrap_or_else(|| panic!("{test}: no finding"));
            assert_eq!((told.level, told.doc), (Level::Warn, DOC_CLUSTER));
            assert!(
                told.message.starts_with(
                    "member 1 was elected to lead and appends nothing yet: its process was killed \
                     16 times or more within 10 s"
                ) && told
                    .message
                    .contains("(cluster.log_recordings_turned_away is 16)"),
                "{}",
                told.message
            );
        }
        for (test, runs, made) in [
            ("earlier-and-leads", &[(17, 17, 16)][..], 1),
            ("earlier-and-leads-a-later-term", &[(5, -1, 16)], 0),
            ("earlier-below-the-bound", &[(5, -1, 15)], 15),
            ("earlier-beside-many-recordings", &[(17, 17, 16)], 40),
            ("earlier-killed-while-it-waited", &[waits, (17, 17, 3)], 17),
            (
                "earlier-killed-while-it-waited-after",
                &[(17, 17, 3), waits],
                17,
            ),
            (
                "earlier-killed-while-it-waited-and-gone",
                &[waits, (17, 17, 3)],
                1,
            ),
        ] {
            assert!(found(test, runs, made).is_none(), "{test}");
        }
        assert_eq!(
            usize::try_from(LEADER_LOG_REPLICATION).map(|state| ELECTION_STATES[state]),
            Ok("leader log replication")
        );
    }

    /// A standby is said to be one, from its own gauge and with no members string: it
    /// follows the log and has no vote. A standby with no leader is told that it
    /// nominates nothing, and the quorum it waits for is of the voters, by their
    /// number in the string doctor was given. A request vote that reached it is
    /// reported with what it means: two members run with strings that differ (ADR
    /// 0134).
    #[test]
    fn a_standby_is_named_and_is_told_what_elects_its_leader() {
        let standby = [
            (CLUSTER_ROLE, 0),
            (CLUSTER_ELECTION_STATE, 17),
            (CLUSTER_LEADERSHIP_TERM_ID, 2),
            (CLUSTER_LEADER_MEMBER_ID, 1),
            (CLUSTER_VOTERS, 0b0111),
            (CLUSTER_STANDBY, 1),
            (CLUSTER_PROTOCOL_VERSION, 256),
            (CLUSTER_STANDBY_VOTE_REQUESTS, 0),
        ];
        let (_, findings) = cluster_findings("standby-follows", 3, &standby);
        let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
        assert_eq!(found, ["cluster-member"], "{findings:?}");
        assert!(
            findings[0].message.starts_with(
                "this driver is cluster member 3, a standby, which follows the log and has \
                 no vote, in term 2, election closed:"
            ),
            "{}",
            findings[0].message
        );
        // With no members string the note gives the gauge as it is, and then the
        // version the member runs.
        assert!(
            findings[0].message.ends_with(
                "; it follows member 1; cluster.voters is 7, a bit for each member its \
                 members string gives a vote to, in the rising order of the ids; it runs \
                 version 1 of the cluster protocol, 0.1.0"
            ),
            "{}",
            findings[0].message
        );
        // A voter of the same string is a follower, as before.
        let voter = [
            (CLUSTER_ROLE, 0),
            (CLUSTER_ELECTION_STATE, 17),
            (CLUSTER_LEADERSHIP_TERM_ID, 2),
            (CLUSTER_VOTERS, 0b0111),
            (CLUSTER_STANDBY, 0),
        ];
        let (_, findings) = cluster_findings("standby-voter", 0, &voter);
        assert!(
            findings[0]
                .message
                .starts_with("this driver is cluster member 0, a follower in term 2,"),
            "{}",
            findings[0].message
        );

        let cluster =
            Cluster::of(Some(THREE_VOTERS_AND_A_STANDBY)).expect("the members string parses");
        assert_eq!((cluster.count, cluster.voters()), (4, 3));
        assert_eq!(cluster.voters_mask(), 0b0111);
        let canvass = [
            (CLUSTER_ROLE, 0),
            (CLUSTER_ELECTION_STATE, 1),
            (CLUSTER_LEADERSHIP_TERM_ID, 2),
            (CLUSTER_LEADER_MEMBER_ID, -1),
            (CLUSTER_ELECTION_CAUSE, 1),
            (CLUSTER_VOTERS, 0b0111),
            (CLUSTER_STANDBY, 1),
            (CLUSTER_STANDBY_VOTE_REQUESTS, 2),
        ];
        let (_, findings) = cluster_findings_in("standby-no-leader", 3, Some(&cluster), &canvass);
        let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
        assert_eq!(
            found,
            [
                "cluster-member",
                "cluster-no-leader",
                "cluster.standby_vote_requests"
            ],
            "{findings:?}"
        );
        let no_leader = &findings[1].message;
        assert!(
            no_leader.contains(
                "it leads once a quorum of the voters in CAVALRY_CLUSTER_MEMBERS, 2 of 3, the \
                 members it does not mark `standby`, has voted for it"
            ),
            "{no_leader}"
        );
        // It is the voters that report in canvass and that make the quorum.
        assert!(
            no_leader.contains(
                "for every voter to report, and moves to nominate at once when all have; one \
                 whose log is empty waits for every voter, with no bound. If this member stays without a leader, fewer \
                 than a quorum of the voters run or reach each other"
            ),
            "{no_leader}"
        );
        assert!(
            no_leader.contains(
                "This member is a standby: it casts no vote and nominates nothing, and it \
                 follows the leader the voters elect."
            ),
            "{no_leader}"
        );
        let asked = &findings[2];
        assert_eq!(asked.level, Level::Warn);
        assert_eq!(asked.doc, DOC_CLUSTER);
        assert!(
            asked.message.starts_with(
                "member 3's cluster.standby_vote_requests is 2: A candidate asked this member \
                 for a vote, and this member is a standby by its own members string"
            ),
            "{}",
            asked.message
        );
        assert!(
            asked
                .message
                .contains(cavalry_proto::doc_url!("how-to/promote-a-standby")),
            "{}",
            asked.message
        );
    }

    /// The members string of members 0 to `standbys.len() - 1`, one that `standbys` says
    /// true of marked a standby.
    fn marked(standbys: &[bool]) -> String {
        let member = |(id, standby): (usize, &bool)| {
            let ports: Vec<String> = (0..5)
                .map(|port| format!("127.0.0.1:{}", 9000 + id * 10 + port))
                .collect();
            let mark = if *standby { ",standby" } else { "" };
            format!("{id},{}{mark}", ports.join(","))
        };
        standbys
            .iter()
            .enumerate()
            .map(member)
            .collect::<Vec<_>>()
            .join("|")
    }

    /// A voter that lost its log directory while a standby's mark is changed: what it is
    /// told for each of the two strings it can run with and each that its host can hold
    /// (`spec/cluster.md`, "Changing a standby's mark", rule 3; ADR 0229). The wrong string
    /// loses a committed entry, and waiting with the older one can have no end, so each
    /// case has its own step. The member that is asked is member 0, and member 1 leads
    /// where one does.
    #[test]
    fn a_voter_that_lost_its_log_is_told_which_members_string_to_start_with() {
        const FOLLOW: &str = "cluster-leader-standby";
        const DIFFER: &str = "cluster-voters";
        let all = [false, false, false];
        let one_is_standby = [false, true, false];
        let two_is_standby = [false, false, true];
        let zero_is_standby = [true, false, false];
        // The leader, the vote floor and the append position.
        let leads = (1, 4096, 0);
        let empty = (-1, -1, 0);
        // The case; the marks the member runs with; the marks on its host; what it follows
        // and holds; the findings about a string, each with a part of what it says.
        type Case<'a> = (
            &'a str,
            [bool; 3],
            [bool; 3],
            (i64, i64, i64),
            &'a [(&'a str, &'a str)],
        );
        let cases: [Case<'_>; 13] = [
            (
                "1: the newest string made its leader a standby, and the host has it too",
                one_is_standby,
                one_is_standby,
                leads,
                &[(
                    FOLLOW,
                    "Start member 0 again, on the log directory it has now, with the members \
                     string that gives member 1 a vote. CAVALRY_CLUSTER_MEMBERS on this host \
                     gives member 1 no vote either: set it to that string first, on this host \
                     alone.",
                )],
            ),
            (
                "2: as 1, and the host still has the older string",
                one_is_standby,
                all,
                leads,
                &[
                    (
                        DIFFER,
                        "do what its cluster-leader-standby finding says, before",
                    ),
                    (
                        FOLLOW,
                        "gives member 1 a vote. CAVALRY_CLUSTER_MEMBERS on this host is that string.",
                    ),
                ],
            ),
            (
                "3: a promoted standby leads, the member has the older string and the host the newest",
                one_is_standby,
                all,
                leads,
                &[
                    (
                        DIFFER,
                        "do what its cluster-leader-standby finding says, before",
                    ),
                    (FOLLOW, "Do not stop member 1."),
                ],
            ),
            (
                "4: as 3, and the host has the older string too",
                one_is_standby,
                one_is_standby,
                leads,
                &[(FOLLOW, "set it to that string first")],
            ),
            (
                "5: a voter is made a standby, and the member catches up with the older string",
                all,
                one_is_standby,
                leads,
                &[(
                    DIFFER,
                    "is the newest, do not start this member with it yet, and do not stop the \
                     leader: this member lost its log and has not got it back. Once it has no \
                     cluster.vote_floor finding, start it again with the newest string",
                )],
            ),
            (
                "6: a standby is promoted, and the member catches up with the older string",
                two_is_standby,
                all,
                leads,
                &[(
                    DIFFER,
                    "is the newest, start this member again with it now, and do not wait for its \
                     cluster.vote_floor finding to end",
                )],
            ),
            (
                "7 and 8: a voter is made a standby, and the member has taken no leader",
                all,
                two_is_standby,
                empty,
                &[(
                    DIFFER,
                    "is the newest, ask first whether member 2, which it makes a standby, runs \
                     or can run again. If it does, leave this member as it is, since member 2 \
                     can be the only one that holds what this member has lost. If member 2 is \
                     gone for good, start this member with the newest string now",
                )],
            ),
            (
                "9: the newest string on both, and no leader: nothing on this host shows it",
                two_is_standby,
                two_is_standby,
                empty,
                &[],
            ),
            (
                "9, and the host has the older string: never told to take it off the host",
                two_is_standby,
                all,
                empty,
                &[(
                    DIFFER,
                    "gives one to members 0, 1 and 2. This member lost its log. If member 2 runs \
                     or can run again, start this member again with the string on this host, on \
                     the log directory it has now, whichever of the two is the newer: member 2 \
                     can be the only one that holds what this member has lost. If member 2 is \
                     gone for good, leave this member as it is. Read ",
                )],
            ),
            (
                "9 as above, and it holds a floor and part of the log",
                two_is_standby,
                all,
                (-1, 4096, 1024),
                &[(
                    DIFFER,
                    "start this member again with the string on this host",
                )],
            ),
            (
                "7 and 8, and it had followed a leader, and holds a floor and part of the log",
                all,
                two_is_standby,
                (-1, 4096, 1024),
                &[(
                    DIFFER,
                    "since it waits for member 2 without end. If no leader is elected then, do \
                     what its cluster.vote_floor finding says. Read ",
                )],
            ),
            (
                "the member that lost its log is the one that becomes a standby, and follows",
                all,
                zero_is_standby,
                leads,
                &[(
                    DIFFER,
                    "then start this member again with it; if this member runs",
                )],
            ),
            (
                "the same, and it has taken no leader",
                all,
                zero_is_standby,
                empty,
                &[(
                    DIFFER,
                    "then start this member again with it; if this member runs",
                )],
            ),
        ];
        for (place, (case, runs, host, holds, expected)) in cases.iter().enumerate() {
            let host = Cluster::of(Some(&marked(host))).expect("the host's string parses");
            let runs_with = Cluster::of(Some(&marked(runs))).expect("the member's string parses");
            let (leader, floor, append) = *holds;
            let (_, findings) = cluster_findings_in(
                &format!("lost-in-a-change-{place}"),
                0,
                Some(&host),
                &[
                    (CLUSTER_ROLE, 0),
                    (CLUSTER_ELECTION_STATE, if leader < 0 { 1 } else { 17 }),
                    (CLUSTER_LEADERSHIP_TERM_ID, 2),
                    (CLUSTER_LEADER_MEMBER_ID, leader),
                    (CLUSTER_APPEND_POSITION, append),
                    (CLUSTER_VOTERS, runs_with.voters_mask()),
                    (CLUSTER_STANDBY, 0),
                    (CLUSTER_VOTE_FLOOR, floor),
                ],
            );
            let said: Vec<&Finding> = findings
                .iter()
                .filter(|found| [FOLLOW, DIFFER].contains(&found.check))
                .collect();
            assert_eq!(
                said.iter().map(|found| found.check).collect::<Vec<_>>(),
                expected.iter().map(|(check, _)| *check).collect::<Vec<_>>(),
                "{case}: {findings:?}"
            );
            for (found, (_, part)) in said.iter().zip(*expected) {
                assert_eq!(found.level, Level::Warn, "{case}");
                assert!(found.message.contains(part), "{case}: {}", found.message);
            }
        }
    }

    /// The steps for a voter that lost its log are said to no other member: a voter with a
    /// log, while it has no leader for a moment too, a standby that holds a floor, which has no vote to withhold, and a member whose
    /// string differs by two marks, which no rule allows, get the step of every change.
    #[test]
    fn the_steps_for_a_lost_log_are_said_to_no_other_member() {
        let as_ever = "is the newest, read ";
        // The case; the marks the member runs with; the marks on its host; its own mark; its
        // vote floor; its leader.
        for (test, runs, host, standby, floor, leader) in [
            ("has-its-log", [false; 3], [false, true, false], 0, -1, 1),
            (
                "has-its-log-and-no-leader-a-voter-fewer",
                [false; 3],
                [false, true, false],
                0,
                -1,
                -1,
            ),
            (
                "has-its-log-and-no-leader-a-voter-more",
                [false, true, false],
                [false; 3],
                0,
                -1,
                -1,
            ),
            (
                "a-standby",
                [true, false, false],
                [true, true, false],
                1,
                4096,
                1,
            ),
            ("two-marks", [false; 3], [false, true, true], 0, 4096, 1),
        ] {
            let host = Cluster::of(Some(&marked(&host))).expect("the host's string parses");
            let runs = Cluster::of(Some(&marked(&runs))).expect("the member's string parses");
            let (_, findings) = cluster_findings_in(
                test,
                0,
                Some(&host),
                &[
                    (CLUSTER_ROLE, 0),
                    (CLUSTER_ELECTION_STATE, if leader < 0 { 1 } else { 17 }),
                    (CLUSTER_LEADERSHIP_TERM_ID, 2),
                    (CLUSTER_LEADER_MEMBER_ID, leader),
                    (CLUSTER_APPEND_POSITION, 8192),
                    (CLUSTER_VOTERS, runs.voters_mask()),
                    (CLUSTER_STANDBY, standby),
                    (CLUSTER_VOTE_FLOOR, floor),
                ],
            );
            let differ = findings
                .iter()
                .find(|found| found.check == "cluster-voters")
                .expect("the strings differ");
            assert!(
                differ.message.contains(as_ever),
                "{test}: {}",
                differ.message
            );
            assert!(
                !findings
                    .iter()
                    .any(|found| found.check == "cluster-leader-standby"),
                "{test}: {findings:?}"
            );
        }
    }

    /// A member that runs with other voters than the string doctor was given names is
    /// reported, with both sets by their ids and what to do: a member takes its string
    /// when it starts. A member that runs with the string's voters has no such
    /// finding, nor one whose counters hold no `cluster.voters`, as a member of a
    /// version before it, which holds no `cluster.protocol_version` either, nor one
    /// the string does not name (ADR 0134).
    #[test]
    fn a_member_that_runs_with_other_voters_than_the_hosts_string_is_reported() {
        let cluster =
            Cluster::of(Some(THREE_VOTERS_AND_A_STANDBY)).expect("the members string parses");
        let follower = |voters: Option<i64>| {
            let mut values = vec![
                (CLUSTER_ROLE, 0),
                (CLUSTER_ELECTION_STATE, 17),
                (CLUSTER_LEADERSHIP_TERM_ID, 2),
                (CLUSTER_LEADER_MEMBER_ID, 1),
            ];
            if let Some(voters) = voters {
                values.push((CLUSTER_VOTERS, voters));
                values.push((CLUSTER_STANDBY, 0));
                values.push((CLUSTER_PROTOCOL_VERSION, 256));
            }
            values
        };
        // The member was started when member 3 had a vote and member 2 had none.
        let (_, findings) =
            cluster_findings_in("voters-differ", 0, Some(&cluster), &follower(Some(0b1011)));
        let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
        assert_eq!(found, ["cluster-member", "cluster-voters"], "{findings:?}");
        // The note names the voters the member runs with, by their ids, and then the
        // version it runs.
        assert!(
            findings[0].message.ends_with(
                "; it follows member 1; its members string gives a vote to members 0, 1 and \
                 3; it runs version 1 of the cluster protocol, 0.1.0"
            ),
            "{}",
            findings[0].message
        );
        let differ = &findings[1];
        assert_eq!(differ.level, Level::Warn);
        assert_eq!(differ.doc, DOC_CLUSTER);
        assert_eq!(
            differ.message,
            format!(
                "member 0 runs with a members string that gives a vote to members 0, 1 and 3, \
             and CAVALRY_CLUSTER_MEMBERS on this host gives one to members 0, 1 and 2. A \
             member takes its members string when it starts, and no member may be started \
             with an older string than the cluster's newest, but for a voter that loses its \
             log directory during a change, which {LOST_IN_A_CHANGE} in \
             {DOC_STANDBY} is about: if CAVALRY_CLUSTER_MEMBERS here is the newest, read \
             {DOC_BEFORE_A_STOP}, then start this member again with \
             it; if this member runs the \
             newest, set CAVALRY_CLUSTER_MEMBERS here to it and start nothing. While a \
             standby's mark is changed, start each member again \
             with the new string, one at a time and the leader last; the change is complete \
             when no member has this finding, every member's cluster-member note names the \
             same voters, every member that runs follows one leader, and the voters among \
             them are a quorum of the new string's voters; a standby that runs is not one \
             of them. Make no second change before that: {DOC_STANDBY}"
            )
        );
        // One voter, and a value of another string's.
        assert_eq!(cluster.voters_text(0b0001), "member 0");
        assert_eq!(cluster.voters_text(0b1100), "members 2 and 3");
        assert_eq!(
            cluster.voters_text(0b1_0111),
            "members this string does not name (cluster.voters is 23)"
        );

        for (test, id, voters, note_ends) in [
            (
                "voters-same",
                0,
                Some(0b0111),
                "; its members string gives a vote to members 0, 1 and 2; it runs version 1 \
                 of the cluster protocol, 0.1.0",
            ),
            (
                "voters-none",
                0,
                None,
                "; it follows member 1; it has no cluster.protocol_version, so it runs a \
                 build older than that counter: version 0 of the cluster protocol, or the \
                 first build of version 1",
            ),
            (
                "voters-other-member",
                9,
                Some(0b1011),
                "; cluster.voters is 11, a bit for each member its members string gives a \
                 vote to, in the rising order of the ids; it runs version 1 of the cluster \
                 protocol, 0.1.0",
            ),
        ] {
            let (_, findings) = cluster_findings_in(test, id, Some(&cluster), &follower(voters));
            let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
            assert_eq!(found, ["cluster-member"], "{test}: {findings:?}");
            assert!(
                findings[0].message.ends_with(note_ends),
                "{test}: {}",
                findings[0].message
            );
        }
        // A member whose host holds an older string agrees with its host: no finding
        // of its own, and its note names the older voters, which is how it is found
        // beside the others' notes.
        let older = Cluster::of(Some(&THREE_VOTERS_AND_A_STANDBY.replace(",standby", "")))
            .expect("the members string parses");
        let (_, findings) = cluster_findings_in(
            "voters-stale-host",
            0,
            Some(&older),
            &follower(Some(0b1111)),
        );
        let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
        assert_eq!(found, ["cluster-member"], "{findings:?}");
        assert!(
            findings[0].message.ends_with(
                "; its members string gives a vote to members 0, 1, 2 and 3; it runs version \
                 1 of the cluster protocol, 0.1.0"
            ),
            "{}",
            findings[0].message
        );
        // With no members string there is nothing to hold the member's voters to.
        let (_, findings) = cluster_findings("voters-no-string", 0, &follower(Some(0b1011)));
        let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
        assert_eq!(found, ["cluster-member"], "{findings:?}");
    }

    /// A member's note ends with the version of the cluster protocol the member runs,
    /// from its own gauge: the page's version and its semantic form while the major is
    /// 0, as 256 is version 1, 0.1.0, and a later minor by the same rule. A member
    /// whose counters hold no such gauge is said to run a build older than the
    /// counter, version 0 or the first build of version 1, and is not said to be of
    /// either. A gauge that holds 0 is one its member has added and not stored yet,
    /// which a doctor that runs while a member starts can read: it is said to be
    /// that, and never version 0, which no build stores. None of the four has a
    /// finding for it: the members of a cluster may be of different versions of one
    /// major, as they are during an upgrade, and doctor of one build reads a member
    /// of another (ADR 0137).
    #[test]
    fn a_members_note_ends_with_the_version_of_the_cluster_protocol_it_runs() {
        let cluster = Cluster::of(Some(THREE_MEMBERS)).expect("the members string parses");
        let follower = |version: Option<i64>| {
            let mut values = vec![
                (CLUSTER_ROLE, 0),
                (CLUSTER_ELECTION_STATE, 17),
                (CLUSTER_LEADERSHIP_TERM_ID, 2),
                (CLUSTER_LEADER_MEMBER_ID, 1),
                (CLUSTER_ELECTION_CAUSE, 0),
                (CLUSTER_VOTERS, 0b0111),
                (CLUSTER_STANDBY, 0),
            ];
            if let Some(version) = version {
                values.push((CLUSTER_PROTOCOL_VERSION, version));
            }
            values
        };
        for (test, version, note_ends) in [
            (
                "version-1",
                Some(256),
                "; it follows member 1; its last election began because the member started; \
                 its members string gives a vote to members 0, 1 and 2; it runs version 1 of \
                 the cluster protocol, 0.1.0",
            ),
            (
                "version-none",
                None,
                "; its members string gives a vote to members 0, 1 and 2; it has no \
                 cluster.protocol_version, so it runs a build older than that counter: \
                 version 0 of the cluster protocol, or the first build of version 1",
            ),
            (
                "version-later-minor",
                Some(1795),
                "; its members string gives a vote to members 0, 1 and 2; it runs version 7 \
                 of the cluster protocol, 0.7.3",
            ),
            (
                "version-not-stored",
                Some(0),
                "; its members string gives a vote to members 0, 1 and 2; its \
                 cluster.protocol_version is not stored yet, as for a moment while a member \
                 starts",
            ),
        ] {
            let (_, findings) = cluster_findings_in(test, 0, Some(&cluster), &follower(version));
            let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
            assert_eq!(found, ["cluster-member"], "{test}: {findings:?}");
            assert_eq!(findings[0].level, Level::Note, "{test}");
            assert!(
                findings[0].message.ends_with(note_ends),
                "{test}: {}",
                findings[0].message
            );
        }
        // The value this build's members store is the one the note reads as version 3.
        assert_eq!(
            protocol_version_text(Some(i64::from(PROTOCOL_VERSION))),
            "; it runs version 3 of the cluster protocol, 0.3.0"
        );
        // Another major is named in semantic form alone: its page's version is no
        // longer the minor.
        assert_eq!(
            protocol_version_text(Some(65536 + 2 * 256 + 3)),
            "; it runs 1.2.3 of the cluster protocol"
        );
        // A value that is no version, as a version is an i32 that is not negative, is
        // given as it is.
        for value in [-1, i64::from(i32::MAX) + 1] {
            assert_eq!(
                protocol_version_text(Some(value)),
                format!(
                    "; its cluster.protocol_version is {value}, which this doctor does not \
                     read as a version of the cluster protocol: run the doctor of the \
                     driver's own version"
                )
            );
        }
    }

    #[test]
    fn a_cluster_member_is_explained_from_its_counters() {
        // No member: no check, nothing found. A stopped driver's: the same.
        let dir = TestDir::new("cluster-none");
        let reader = member_file_beside(&dir, 0, &[], &[]);
        let mut findings = Vec::new();
        assert_eq!(cluster_checks(&reader, true, None, &mut findings), 0);
        assert!(findings.is_empty());
        let follower = [
            (CLUSTER_ROLE, 0),
            (CLUSTER_ELECTION_STATE, 17),
            (CLUSTER_LEADERSHIP_TERM_ID, 0),
            (CLUSTER_APPEND_POSITION, 4096),
            (CLUSTER_COMMIT_POSITION, 4096),
        ];
        let dir = TestDir::new("cluster-stopped");
        let reader = member_file(&dir, 1, &follower);
        assert_eq!(cluster_checks(&reader, false, None, &mut findings), 0);
        assert!(findings.is_empty());

        // A follower that follows: the note alone, with who it is and what it knows.
        let (checks, findings) = cluster_findings("cluster-follower", 1, &follower);
        assert_eq!(checks, 34);
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0].check, "cluster-member");
        assert_eq!(findings[0].level, Level::Note);
        assert!(
            findings[0].message.contains(
                "cluster member 1, a follower in term 0, election closed: append position \
                 4096, commit position 4096"
            ),
            "{}",
            findings[0].message
        );
        assert_eq!(
            findings[0].doc,
            cavalry_proto::doc_url!("how-to/run-a-cluster", "when-it-does-not-work")
        );

        // A member in canvass with no failure behind it: no leader yet.
        let (_, findings) = cluster_findings(
            "cluster-no-leader",
            2,
            &[
                (CLUSTER_ROLE, 0),
                (CLUSTER_ELECTION_STATE, 1),
                (CLUSTER_LEADERSHIP_TERM_ID, -1),
            ],
        );
        let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
        assert_eq!(found, ["cluster-member", "cluster-no-leader"]);
        assert!(
            findings[1].message.contains("election is in canvass"),
            "{}",
            findings[1].message
        );

        // A leader that lost its quorum, with a commit position behind its own append.
        let (_, findings) = cluster_findings(
            "cluster-leader",
            0,
            &[
                (CLUSTER_ROLE, 2),
                (CLUSTER_ELECTION_STATE, 17),
                (CLUSTER_LEADERSHIP_TERM_ID, 0),
                (CLUSTER_APPEND_POSITION, 9600),
                (CLUSTER_COMMIT_POSITION, 4800),
                (CLUSTER_LEADER_QUORUM_LOSSES, 1),
            ],
        );
        let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
        assert_eq!(
            found,
            [
                "cluster-member",
                "cluster-quorum-lost",
                "cluster-commit-waits"
            ]
        );
        assert!(
            findings[0]
                .message
                .contains("the leader in term 0, election closed")
        );
        assert!(findings[2].message.contains("4800 bytes wait for a quorum"));
        // The note explains the gap by what the members do now: each asks for its sync,
        // and a refused request is the recorder's own sync, within a second.
        assert!(
            findings[2].message.contains(
                "Each member asks its recorder to sync an entry as soon as it is written"
            ),
            "{}",
            findings[2].message
        );
        assert!(
            findings[2]
                .message
                .contains("up to a second of entries where a member's driver refused the request"),
            "{}",
            findings[2].message
        );
        assert!(!findings[2].message.contains("syncs once a second"));
    }

    /// A counters file that holds one `cluster.replies_stale` record, keyed by
    /// `session` as a client's session keys it (ADR 0121), beside the member's records
    /// of `member` when there is one.
    fn session_file(
        dir: &TestDir,
        session: i64,
        stale: i64,
        member: Option<(i32, &[(CounterId, i64)])>,
    ) -> CountersReader {
        let mut file = CountersFile::create(&dir.0, 1024).expect("the counters file");
        if let Some((id, values)) = member {
            for (type_id, value) in values {
                let counter = file
                    .allocate(*type_id, &id.to_le_bytes(), &format!("cluster {id}"))
                    .expect("a counter");
                counter.set(*value);
            }
        }
        let counter = file
            .allocate(
                CLUSTER_REPLIES_STALE,
                &session.to_le_bytes(),
                &format!("cluster.replies_stale {session}"),
            )
            .expect("a counter");
        counter.set(stale);
        CountersReader::open(&dir.0).expect("opens")
    }

    /// A session's counter is no member's (ADR 0121). `cluster.replies_stale` is keyed
    /// by a session id, and a client's driver holds one while a session is open: doctor
    /// finds no member there and no election, and the count above 0 is one finding
    /// that names the session, with the counter's sentence and where it is explained.
    #[test]
    fn a_sessions_stale_replies_are_no_members_and_are_reported_by_the_session() {
        // An open session that passed over nothing: its one check ran, nothing found,
        // where the low half of the session's id, 7, was once read as member 7 in init.
        let dir = TestDir::new("cluster-session-none");
        let reader = session_file(&dir, 7, 0, None);
        let mut findings = Vec::new();
        assert_eq!(cluster_checks(&reader, true, None, &mut findings), 1);
        assert!(findings.is_empty(), "{findings:?}");

        // Two stale replies: one finding, the session's.
        let dir = TestDir::new("cluster-session-stale");
        let reader = session_file(&dir, 7, 2, None);
        let mut findings = Vec::new();
        assert_eq!(cluster_checks(&reader, true, None, &mut findings), 1);
        let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
        assert_eq!(found, ["cluster.replies_stale"], "{findings:?}");
        assert_eq!(findings[0].level, Level::Warn);
        assert!(
            findings[0].message.starts_with(
                "session 7's cluster.replies_stale is 2: A session passed over a reply that \
                 came too late"
            ),
            "{}",
            findings[0].message
        );
        assert!(
            findings[0]
                .message
                .contains("check that every member's service is of the cluster's version"),
            "{}",
            findings[0].message
        );
        assert_eq!(
            findings[0].doc,
            cavalry_proto::doc_url!("reference/cluster", "sessions")
        );

        // The session's id is read whole, all eight bytes of the key.
        let session = (3_i64 << 32) + 5;
        let dir = TestDir::new("cluster-session-wide");
        let reader = session_file(&dir, session, 1, None);
        let mut findings = Vec::new();
        cluster_checks(&reader, true, None, &mut findings);
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert!(
            findings[0]
                .message
                .starts_with("session 12884901893's cluster.replies_stale is 1: "),
            "{}",
            findings[0].message
        );

        // On a member's driver that a client's session is on as well: the member is
        // explained once, as itself, and the session's finding comes after it.
        let follower = [
            (CLUSTER_ROLE, 0),
            (CLUSTER_ELECTION_STATE, 17),
            (CLUSTER_LEADERSHIP_TERM_ID, 0),
            (CLUSTER_APPEND_POSITION, 4096),
            (CLUSTER_COMMIT_POSITION, 4096),
        ];
        let dir = TestDir::new("cluster-session-member");
        let reader = session_file(&dir, 7, 2, Some((1, &follower)));
        let mut findings = Vec::new();
        assert_eq!(cluster_checks(&reader, true, None, &mut findings), 35);
        let found: Vec<&str> = findings.iter().map(|finding| finding.check).collect();
        assert_eq!(
            found,
            ["cluster-member", "cluster.replies_stale"],
            "{findings:?}"
        );
        assert!(
            findings[0].message.contains("cluster member 1, a follower"),
            "{}",
            findings[0].message
        );

        // A stopped driver's: nothing, as for a member.
        let dir = TestDir::new("cluster-session-stopped");
        let reader = session_file(&dir, 7, 2, None);
        let mut findings = Vec::new();
        assert_eq!(cluster_checks(&reader, false, None, &mut findings), 0);
        assert!(findings.is_empty());
    }

    /// The list of the counters keyed by a session is what `counters.toml` says: each
    /// `cluster.*` counter whose entry gives its key as a cluster session id is in
    /// `SESSION_COUNTS`, and no other is. A counter keyed by a session that the list
    /// lacked would be grouped with a member's, and doctor would explain a member that
    /// does not exist.
    #[test]
    fn the_counters_keyed_by_a_session_are_the_ones_kept_from_the_members() {
        let mut keyed_by_a_session = 0;
        for def in COUNTERS
            .iter()
            .filter(|def| def.name.starts_with("cluster."))
        {
            let by_session = def.doc.contains("key: cluster session id");
            assert_eq!(
                by_session,
                SESSION_COUNTS.contains(&def.id),
                "{}: its entry in counters.toml and doctor's SESSION_COUNTS disagree on \
                 whether its key is a cluster session id",
                def.name
            );
            keyed_by_a_session += usize::from(by_session);
        }
        assert_eq!(keyed_by_a_session, SESSION_COUNTS.len());
    }

    /// A request for a snapshot that waits beside a member is explained by what the
    /// member can do with it (`spec/cluster.md`, "The control toggle"; ADR 0147): a
    /// warning beside a member that does not lead, which names the leader and where to
    /// run the command; a warning beside a member of a build that takes none; a note
    /// beside a leader that has not taken it yet; and nothing once the member has
    /// taken it, or for a toggle that asks for no snapshot.
    #[test]
    fn a_control_toggle_that_waits_is_explained_by_its_members_role() {
        use cavalry_proto::cluster::control_toggle_key;

        // A member's counters and one control toggle beside it, of id 40.
        let with_toggle = |test: &str, values: &[(CounterId, i64)], toggle: i64| {
            let dir = TestDir::new(test);
            let mut file = CountersFile::create(&dir.0, 1024).expect("the counters file");
            for (type_id, value) in values {
                file.allocate(*type_id, &1i32.to_le_bytes(), "cluster 1")
                    .expect("a counter")
                    .set(*value);
            }
            file.allocate(
                CLUSTER_CONTROL_TOGGLE,
                &control_toggle_key(1, 40),
                "cluster.control_toggle 1",
            )
            .expect("the toggle")
            .set(toggle);
            let reader = CountersReader::open(&dir.0).expect("opens");
            let mut findings = Vec::new();
            cluster_checks(&reader, true, None, &mut findings);
            findings
                .into_iter()
                .filter(|finding| finding.check == "cluster.control_toggle")
                .collect::<Vec<_>>()
        };
        let follower = [
            (CLUSTER_ROLE, 0),
            (CLUSTER_ELECTION_STATE, 17),
            (CLUSTER_LEADERSHIP_TERM_ID, 3),
            (CLUSTER_LEADER_MEMBER_ID, 2),
            (CLUSTER_CONTROL_TOGGLE_TAKEN, -1),
        ];
        let found = with_toggle("toggle-follower", &follower, 4);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].level, Level::Warn);
        assert_eq!(
            found[0].message,
            "a `cavalry snapshot` asks member 1 for a snapshot, and the member does not lead: \
             member 2 does. The request is never taken here, and its command ends by itself; \
             run `cavalry snapshot` on member 2's host"
        );
        assert_eq!(
            found[0].doc,
            cavalry_proto::doc_url!("how-to/ask-for-a-snapshot", "when-it-does-not-work")
        );

        // In an election: no leader to name.
        let electing = [
            (CLUSTER_ROLE, 1),
            (CLUSTER_ELECTION_STATE, 5),
            (CLUSTER_LEADERSHIP_TERM_ID, 3),
            (CLUSTER_LEADER_MEMBER_ID, -1),
            (CLUSTER_CONTROL_TOGGLE_TAKEN, -1),
        ];
        let found = with_toggle("toggle-electing", &electing, 4);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].level, Level::Warn);
        assert!(
            found[0]
                .message
                .contains("the cluster is holding an election"),
            "{}",
            found[0].message
        );

        // A leader of a build that takes no toggle: it leads with its election closed
        // and has no gauge. No `cavalry snapshot` adds a request there, so the finding
        // does not say one did.
        let old = [(CLUSTER_ROLE, 2), (CLUSTER_ELECTION_STATE, 17)];
        let found = with_toggle("toggle-old", &old, 4);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].level, Level::Warn);
        assert_eq!(
            found[0].message,
            "a request for a snapshot waits beside member 1, and the member is of a build \
             that takes none: it leads, with its election closed, and has no \
             cluster.control_toggle_taken, so the request is never taken here. It stays \
             until the program that added it removes it or ends; upgrade the member, or wait \
             for the snapshot it asks for by itself each 256 MiB of log"
        );

        // A member with no gauge that does not lead, a follower or one whose start has
        // not added the gauge yet: told it does not lead, as `cavalry snapshot` tells
        // it, and not to upgrade.
        let follower_without_gauge = &follower[..4];
        let found = with_toggle("toggle-follower-old", follower_without_gauge, 4);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].level, Level::Warn);
        assert_eq!(
            found[0].message,
            "a `cavalry snapshot` asks member 1 for a snapshot, and the member does not lead: \
             member 2 does. The request is never taken here, and its command ends by itself; \
             run `cavalry snapshot` on member 2's host"
        );
        let electing_without_gauge = &electing[..4];
        let found = with_toggle("toggle-electing-old", electing_without_gauge, 4);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].level, Level::Warn);
        assert!(
            found[0]
                .message
                .contains("the cluster is holding an election"),
            "{}",
            found[0].message
        );

        // A leader that has not taken it yet: a note. One that has: nothing.
        let leader = |taken: i64| {
            [
                (CLUSTER_ROLE, 2),
                (CLUSTER_ELECTION_STATE, 17),
                (CLUSTER_LEADERSHIP_TERM_ID, 3),
                (CLUSTER_LEADER_MEMBER_ID, 1),
                (CLUSTER_CONTROL_TOGGLE_TAKEN, taken),
            ]
        };
        let found = with_toggle("toggle-leader", &leader(39), 4);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].level, Level::Note);
        assert!(
            found[0].message.contains("has not taken the request yet"),
            "{}",
            found[0].message
        );
        // Both of the reasons a leader leaves a request where it is, each with where
        // doctor tells it: a snapshot of its own, and a commit that waits.
        assert!(
            found[0].message.contains(
                "a snapshot of the member's own does not end, see cluster.snapshots_failed"
            ),
            "{}",
            found[0].message
        );
        assert!(
            found[0].message.contains(
                "its followers have not committed its last cluster action, see \
                 cluster-commit-waits"
            ),
            "{}",
            found[0].message
        );
        assert!(with_toggle("toggle-taken", &leader(40), 4).is_empty());
        assert!(with_toggle("toggle-answered", &leader(41), 4).is_empty());
        // A toggle that holds another value asks for nothing.
        assert!(with_toggle("toggle-suspend", &follower, 2).is_empty());

        // Two toggles beside a leader that took the lower: the higher still waits. A
        // toggle keyed with another member's id, which this driver does not host, is
        // no member and no finding.
        let dir = TestDir::new("toggle-two");
        let mut file = CountersFile::create(&dir.0, 1024).expect("the counters file");
        // The other member's toggle first, so that it is read before any member's
        // own counter.
        for (member, toggle) in [(7, 99), (1, 41), (1, 40)] {
            file.allocate(
                CLUSTER_CONTROL_TOGGLE,
                &control_toggle_key(member, toggle),
                "cluster.control_toggle",
            )
            .expect("the toggle")
            .set(CONTROL_TOGGLE_SNAPSHOT);
        }
        for (type_id, value) in leader(40) {
            file.allocate(type_id, &1i32.to_le_bytes(), "cluster 1")
                .expect("a counter")
                .set(value);
        }
        // A service beside the leader, so that the toggle's is its one finding.
        file.allocate(CLUSTER_REPLIES_DROPPED, &1i32.to_le_bytes(), "cluster 1")
            .expect("a service's counter");
        let reader = CountersReader::open(&dir.0).expect("opens");
        let mut findings = Vec::new();
        cluster_checks(&reader, true, None, &mut findings);
        let found: Vec<(&str, Level)> = findings
            .iter()
            .map(|finding| (finding.check, finding.level))
            .collect();
        assert_eq!(
            found,
            [
                ("cluster-member", Level::Note),
                ("cluster.control_toggle", Level::Note)
            ],
            "one member, and the toggle of id 41 that it has not taken: {findings:?}"
        );
    }
}
