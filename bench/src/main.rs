//! `cavalry-bench`: the latency and throughput harness `just bench` runs (CLAUDE.md,
//! gate 2; ADR 0015). The log rows drive `cavalry-shm` directly: a publisher thread
//! claims and commits into a real log buffer, a subscriber thread reads it, and a
//! conductor thread does the driver's duties, the limit and the cleaning, through a real
//! counters file. The client rows take the path a user takes: `cavalry-client` against a
//! real `cavalry-driver` in this process, publication to subscription (ADR 0021). The
//! UDP rows take the client rows' path over `cavalry:udp` on the loopback, through the
//! driver's sender and receiver, one message in flight at a time; the link rows take it
//! across the direct link between the two bench hosts to a peer, `--echo`, that echoes
//! every message (ADR 0044). Every
//! sample is one message, timed with the time stamp counter, calibrated once (ADR 0028),
//! and every number reported is a percentile or a max of an HdrHistogram, never a mean. The measured loops run under a counting
//! allocator and the run fails when they allocate, naming the benchmark whose loops did.
//!
//! `cavalry-bench --help` lists the options; `docs/how-to/run-the-bench.md` is the page.

use std::alloc::System;
use std::backtrace::Backtrace;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::net::UdpSocket;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use cavalry_client::{Cavalry, Fault, Offer, Publication, Subscription};
use cavalry_driver::{Driver, DriverThread, IdleStrategy, ThreadStart, spec};
use cavalry_ffi::harness;
use cavalry_log::catalog::CatalogWriter;
use cavalry_log::dir::LogDir;
use cavalry_log::layout::{
    IndexHeader, Recording, SEGMENT_FILE_LENGTH, index_file_name, segment_file_name,
};
use cavalry_shm::counters::generated::{
    CHANNEL_PUBLICATIONS, IMAGE_ENDED, IMAGE_TIMED_OUT, PUBLICATION_LIMIT, PUBLICATION_POSITION,
    RECORDING_SEGMENTS_PURGED, SUBSCRIPTION_POSITION,
};
use cavalry_shm::counters::{CountersFile, CountersReader};
use cavalry_shm::log::{ClaimError, HeaderFields, LogBuffers, LogType};
use hdrhistogram::Histogram;
use tracking_allocator::{AllocationGroupId, AllocationRegistry, AllocationTracker, Allocator};

#[global_allocator]
static GLOBAL: Allocator<System> = Allocator::system();

/// The allocations every thread of this process made while a [`Counting`] window was
/// open, a reallocation counted as one, counted by the hook below; a window's count is
/// the difference between its two readings.
static ALLOCATIONS: AtomicUsize = AtomicUsize::new(0);
/// The backtrace of the first allocation a window saw, once per process, captured in
/// the hook, so that a run which fails the allocation gate names the frame that
/// allocated and the thread it ran on, not a count alone: one allocation in 20,000,000
/// messages on the macOS gate, seen now and then, could not be placed from the count
/// (card 176; ADR 0047).
static FIRST_ALLOCATION: OnceLock<String> = OnceLock::new();

/// The hook the allocator calls for every allocation while tracking is enabled, which
/// is only inside a [`Counting`] window: it counts, and on the first one it captures
/// the backtrace. The allocator ignores the allocations the capture itself makes, so
/// the capture neither recurses nor counts. A reallocation reaches it too: the
/// allocator keeps `GlobalAlloc`'s default `realloc`, which allocates anew through the
/// hooked `alloc`, so a vector grown past its capacity counts, where `stats_alloc`'s
/// count left it out (ADR 0047).
struct CountingTracker;

impl AllocationTracker for CountingTracker {
    fn allocated(
        &self,
        _addr: usize,
        _object_size: usize,
        _wrapped_size: usize,
        _group: AllocationGroupId,
    ) {
        if ALLOCATIONS.fetch_add(1, Ordering::Relaxed) == 0 {
            let _ = FIRST_ALLOCATION.set(Backtrace::force_capture().to_string());
        }
    }

    fn deallocated(
        &self,
        _addr: usize,
        _object_size: usize,
        _wrapped_size: usize,
        _source: AllocationGroupId,
        _current: AllocationGroupId,
    ) {
    }
}

/// A counting window around a measured loop: opened when the warm-up ends, closed when
/// the loop ends. Every thread's allocations count while it is open, the driver's and
/// the subscriber's included, as the gate's rule says; nothing counts outside one.
struct Counting {
    start: usize,
}

impl Counting {
    fn open() -> Self {
        let start = ALLOCATIONS.load(Ordering::Relaxed);
        AllocationRegistry::enable_tracking();
        Self { start }
    }

    /// Closes the window and returns the allocations it saw.
    fn close(&self) -> usize {
        AllocationRegistry::disable_tracking();
        ALLOCATIONS.load(Ordering::Relaxed).wrapping_sub(self.start)
    }
}

/// A window closes when it is dropped as well, so a measured loop that returns early
/// through `?` leaves no tracking enabled behind it. Closing twice is harmless.
impl Drop for Counting {
    fn drop(&mut self) {
        AllocationRegistry::disable_tracking();
    }
}

/// The first allocation's backtrace once the hook has captured it: `None` when no
/// window counted an allocation. Otherwise the thread that allocated first is still
/// symbolising the capture, or has finished, and this waits up to five seconds for it.
fn first_allocation() -> Option<&'static str> {
    if ALLOCATIONS.load(Ordering::Relaxed) == 0 {
        return None;
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(first) = FIRST_ALLOCATION.get() {
            return Some(first.as_str());
        }
        if Instant::now() > deadline {
            return None;
        }
        thread::yield_now();
    }
}

const SCHEMA: u32 = 0;
/// Spins of the conductor's loop between two reads of the clock, which decide when the
/// producer position is loaded: once every two milliseconds, the driver's cadence (ADR
/// 0022, ADR 0032;
/// [`PRODUCER_POSITION_INTERVAL_NS`]). The cadence was a count of 10,000 spins, about a
/// millisecond on the bench host, because a clock read on every spin cost the other two
/// threads at p99.99; on kip the same count was about half a millisecond, which put the
/// loads at the gate's percentile of the exclusive row (card 161), so the clock decides,
/// read once every this many spins, a 256th of that cost.
const CADENCE_SPINS: u32 = 256;
/// The driver's cadence for loading a publication's producer position, in nanoseconds
/// (ADR 0022; `cavalry_driver::spec::PRODUCER_POSITION_INTERVAL`).
const PRODUCER_POSITION_INTERVAL_NS: u64 =
    cavalry_driver::spec::PRODUCER_POSITION_INTERVAL.as_nanos() as u64;

const CORRELATION_ID: i64 = 7;
const SESSION_ID: i32 = 1;
const STREAM_ID: i32 = 1001;
const MTU: u32 = 1408;
/// The histogram's range: 1 ns to 60 s, three significant figures. A value past the
/// range saturates rather than resizing, so recording never allocates.
const MAX_NS: u64 = 60_000_000_000;
/// The share of `--messages` the UDP rows run: one in ten. The rows keep one message in
/// flight, so a message is the path's latency, about ten microseconds on the loopback
/// of a bench host against a tenth of one through shared memory for the client rows,
/// and a tenth of the messages measures the same percentile in the same time (ADR
/// 0044). The link rows take `--messages` as given, since they run alone.
const UDP_SHARE: u64 = 10;
/// The most `--messages` may be: a message row's subscriber has room for every sample
/// of its loop, eight bytes each ([`Samples`]), and a link row's takes two samples a
/// message. So the bound is 800 MB for a row and 1.6 GB for the link rows, where CI's
/// 5,000,000 are 40 MB and its link rows' 100,000 are 1.6 MB.
const MAX_MESSAGES: u64 = 100_000_000;
/// The warm-up of every UDP row, on the loopback and across the link, in place of the
/// rotation the shared-memory rows warm up with: a rotation's warm-up is so that no
/// measured message first-touches a page, and the driver pre-touches the publication's
/// log and the image's when it makes them (ADR 0027), so this many messages warm the
/// caches and the connection, a tenth of a second on the loopback and a second across
/// the link, where a rotation's 786,432 messages would be most of a run (ADR 0044).
const UDP_WARMUP: u64 = 10_000;
/// How long the UDP rows wait for the loopback stream to connect, the receiver's status
/// message answering the sender's setup frame, which goes every 100 ms.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long the link rows and the echo peer wait for each other: the two jobs of one
/// workflow run start when the single-host bench jobs are done, within seconds of each
/// other, and a person starting the two by hand types two commands (ADR 0044).
const LINK_TIMEOUT: Duration = Duration::from_secs(600);
/// The least body the link rows carry: this host's clock stamp, this host's wall-clock
/// stamp and the peer's wall-clock stamp, eight bytes each.
const LINK_BODY_LEAST: usize = 24;
/// The most fragments one poll of a shared-memory message row's subscriber takes, in
/// both parts of its loop.
const FRAGMENT_LIMIT: usize = 1024;
/// How many messages the publisher claims while the subscriber of a shared-memory
/// message row stays away from the log, in the second part of the row's loop
/// ([`Held`]; ADR 0127).
///
/// A subscriber that polls at the publisher's tail reads the line the publisher
/// writes next, and the publisher then waits to have it back. That wait is real. At
/// the tail the subscriber polls several times for each claim, and how many claims
/// pay the wait follows how the two threads happen to be timed against each other:
/// a build's layout, a process's address space or a step inside one process moved
/// the share across the gate's percentiles, and the row's p50 with it, with no
/// instruction changed (work item 316). A held subscriber comes to the tail once
/// for each stay, the same way each time, so about one claim in this many meets it,
/// on any host and at any rate: one in 71 to 94 on the bench hosts, since the
/// publisher also claims while the subscriber drains.
///
/// 64 and not more, by what both bench hosts read (ADR 0127, Evidence). A claim row
/// holds other slow claims that are rare: `bench` has about one in ten thousand with
/// no reader on the log at all, and a log row has one each time its conductor raises
/// the limit. With a stay of 1,000 messages or of 250, the claims that met the
/// reader were about as many as those, and a row's p99.99 fell among them or under
/// them by the run, the build and the process: `bench` read its client row from 90
/// to 160 ns, and `grip` its exclusive row from 40 to 67 ns. At 64 the meetings are
/// over a hundred times the gate's one in ten thousand, a row's p99.99 is a claim
/// that met the reader in every process of both hosts, and it reads at one level.
const HOLD_MESSAGES: u64 = 64;
/// The held subscriber's first stay, until it has drained [`HOLD_MESSAGES`] and so
/// knows the publisher's rate, in nanoseconds.
const HOLD_FIRST_NS: u64 = 4_000;
/// The least one stay may be, in nanoseconds: a publisher faster than any measured is
/// still left alone for this long.
const HOLD_LEAST_NS: u64 = 100;
/// The most one stay may be, in nanoseconds: a publisher that stalled does not hold
/// the subscriber away for the stall.
const HOLD_MOST_NS: u64 = 1_000_000;

struct Options {
    messages: u64,
    /// `--warmup`, or `None` for the default of one rotation (`Options::warmup()`).
    warmup_option: Option<u64>,
    body: usize,
    term_length: u32,
    profile: String,
    profile_suffix: String,
    out: Option<PathBuf>,
    /// The CPUs from `--pin`: the publisher's, the subscriber's, the driver's
    /// conductor's in the IPC rows and the sender's in the UDP rows, and the receiver's
    /// in the UDP rows when a fourth is given; the driver's recorder, replayer and
    /// the client's conductor run on the lowest CPU outside them, with the sender and
    /// the receiver in the IPC rows and the driver's conductor in the UDP rows.
    pin: Option<Pins>,
    /// That lowest CPU outside the pins, from the process's allowed set as it was before
    /// this thread pinned itself: the affinity a thread reads is its own.
    housekeeping: Option<usize>,
    /// `--link-here` and `--link-peer`: the link rows across the direct link in place
    /// of every single-host row, or with `--echo` the peer that echoes them.
    link: Option<Link>,
    /// How many times every benchmark runs; the reported run is the median by p99.99,
    /// and the result lists every run's.
    repeat: u32,
    /// `--only`: run only the benchmarks with a row whose name contains this, for a
    /// profile of one row; the result is written under the profile with `-only`
    /// appended, so it is never compared as a full run. A value no row's name contains
    /// is an error from `parse`, which lists the rows.
    only: Option<String>,
    /// `--purging`: the recorded rows run again as `recorded_purging`, while one `purge
    /// segments` removes a stopped recording's segment files on the driver's replayer,
    /// one file per duty cycle, for the whole run (card 177; ADR 0031's Evidence).
    purging: bool,
}

/// One benchmark of a pass, with the rows it writes to the table and the result.
/// `--only` is matched against the rows, since those are the names the table, the
/// result and the baseline use, and one run of a benchmark writes all of its rows, so
/// the benchmark runs when any of them is wanted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Benchmark {
    /// Two readings of the clock back to back: the `timer` row.
    Timer,
    /// A publisher, a subscriber and a conductor over a real log buffer of this type:
    /// the `claim_commit_<body>_<name>` and `one_way_<body>_<name>` rows, and the key
    /// of the retries and the producer position loads in the result.
    Log {
        log_type: LogType,
        name: &'static str,
    },
    /// The client path through a real driver, with the recorder on when `recorded`, and
    /// with `purging` a purge of a stopped recording's segment files running on the
    /// driver's replayer throughout (card 177): the same two rows under `name`,
    /// `client`, `recorded` or `recorded_purging`.
    Client {
        recorded: bool,
        purging: bool,
        name: &'static str,
    },
    /// The client path over `cavalry:udp` on the loopback, through the driver's sender
    /// and receiver, one message in flight (ADR 0044): the same two rows under `udp`.
    Udp,
    /// The client path over a control channel to two destinations, each a subscription
    /// of this driver on a loopback port, under `fc=min`, one message in flight,
    /// measured at the first (ADR 0053): the same two rows under `udp_mdc`, reported
    /// and never gated (ADR 0052, feature 1).
    UdpMdc,
    /// The client path through the C ABI (ADR 0051): `cavalry-ffi`'s `extern "C"`
    /// functions in this binary, so the rows need no C compiler and the allocation gate
    /// counts the ABI's path as it counts the client's; the same two rows under `ffi`.
    Ffi,
    /// A load and a store from two threads this many bytes apart (ADR 0011): the
    /// `slot_padding_<spacing>_load` and `slot_padding_<spacing>_store` rows.
    Slot { spacing: usize },
    /// The recorder's block path (ADR 0025): the `record_block_<body>` row.
    Record,
}

impl Benchmark {
    /// Every benchmark of a full pass, in the order they run: the timer, both log
    /// types, the client path with and without a recording on, the client path over
    /// UDP on the loopback, the client path through the C ABI, the three slot
    /// spacings, and last the recorder's block path, so its writes reach no other row.
    const ALL: [Benchmark; 12] = [
        Benchmark::Timer,
        Benchmark::Log {
            log_type: LogType::Exclusive,
            name: "exclusive",
        },
        Benchmark::Log {
            log_type: LogType::Concurrent,
            name: "concurrent",
        },
        Benchmark::Client {
            recorded: false,
            purging: false,
            name: "client",
        },
        Benchmark::Client {
            recorded: true,
            purging: false,
            name: "recorded",
        },
        Benchmark::Udp,
        Benchmark::UdpMdc,
        Benchmark::Ffi,
        Benchmark::Slot { spacing: 0 },
        Benchmark::Slot { spacing: 64 },
        Benchmark::Slot { spacing: 128 },
        Benchmark::Record,
    ];

    /// The recorded rows with a purge running on the replayer (card 177), which
    /// `--purging` adds after the recorded rows.
    const PURGING: Benchmark = Benchmark::Client {
        recorded: true,
        purging: true,
        name: "recorded_purging",
    };

    /// The rows this benchmark writes, named as the table and the result name them for
    /// a body of `body` bytes, in the order `run_pass` has their summaries: the claim
    /// row before the one-way row, then for a shared-memory row the claim with the
    /// subscriber at the publisher's tail (ADR 0127); the load row before the store row.
    fn rows(self, body: usize) -> Vec<String> {
        match self {
            Benchmark::Timer => vec!["timer".into()],
            Benchmark::Log { name, .. } | Benchmark::Client { name, .. } => vec![
                format!("claim_commit_{body}_{name}"),
                format!("one_way_{body}_{name}"),
                format!("claim_commit_{body}_{name}_at_tail"),
            ],
            Benchmark::Udp => vec![
                format!("claim_commit_{body}_udp"),
                format!("one_way_{body}_udp"),
            ],
            Benchmark::UdpMdc => vec![
                format!("claim_commit_{body}_udp_mdc"),
                format!("one_way_{body}_udp_mdc"),
            ],
            Benchmark::Ffi => vec![
                format!("claim_commit_{body}_ffi"),
                format!("one_way_{body}_ffi"),
                format!("claim_commit_{body}_ffi_at_tail"),
            ],
            Benchmark::Slot { spacing } => vec![
                format!("slot_padding_{spacing}_load"),
                format!("slot_padding_{spacing}_store"),
            ],
            Benchmark::Record => vec![format!("record_block_{body}")],
        }
    }
}

impl Options {
    /// Whether `--only` admits the row `name`: every row without it, else the rows
    /// whose name contains it.
    fn wanted(&self, name: &str) -> bool {
        self.only.as_deref().is_none_or(|only| name.contains(only))
    }

    /// Every benchmark this run can admit, in the order they run: [`Benchmark::ALL`],
    /// with [`Benchmark::PURGING`] after the recorded rows under `--purging`.
    fn all(&self) -> Vec<Benchmark> {
        let mut all = Benchmark::ALL.to_vec();
        if self.purging {
            let after = all
                .iter()
                .position(|benchmark| matches!(benchmark, Benchmark::Client { recorded: true, .. }))
                .map_or(all.len(), |index| index + 1);
            all.insert(after, Benchmark::PURGING);
        }
        all
    }

    /// The benchmarks of a pass, in the order they run: all of [`Options::all`]
    /// without `--only`, else those with a row `--only` admits. Empty when `--only`
    /// names no row, which `parse` refuses.
    fn benchmarks(&self) -> Vec<Benchmark> {
        self.all()
            .into_iter()
            .filter(|benchmark| benchmark.rows(self.body).iter().any(|row| self.wanted(row)))
            .collect()
    }

    /// Every row a full pass writes, in the order the benchmarks run: what `--only` is
    /// matched against, and what the error lists when it matches none.
    fn rows(&self) -> Vec<String> {
        self.all()
            .into_iter()
            .flat_map(|benchmark| benchmark.rows(self.body))
            .collect()
    }
}

const USAGE: &str = "\
cavalry-bench: the latency harness of `just bench` (CLAUDE.md, gate 2; ADR 0015).

Options:
  --messages N      messages each row measures after the warm-up (default 1000000, at
                    most 100000000); a shared-memory benchmark's loop runs them twice,
                    first with its subscriber at the publisher's tail, for the one_way
                    row and the claim_commit row named _at_tail, then with it held
                    behind the publisher, for the claim_commit row (ADR 0127)
  --warmup N        messages before recording starts; the default is one rotation through
                    all three terms, so no measured message first-touches a page (196608
                    for the default body and term), and 10000 for the UDP rows, whose
                    logs the driver pre-touches
  --body N          body bytes per message, at least 8 for the timestamp (default 32)
  --term-length N   term length of the log buffer, a power of two from 65536 (default 4194304)
  --profile NAME    the baseline profile; default $CAVALRY_BENCH_PROFILE or local-<os>-<arch>
  --profile-suffix S  appended to the profile; `just bench-unchecked` passes -unchecked
  --out DIR         where the result JSON goes (default bench/results); --no-write writes none
  --pin P,S,C[,R]   pin the publisher and the subscriber to CPUs P and S, the driver's
                    conductor to C in the IPC rows, and in the UDP rows the sender to C
                    and the receiver to R, distinct CPUs, Linux only; the driver's
                    recorder and replayer and the client's conductor run on the lowest
                    CPU outside them, the sender and the receiver with them in the IPC
                    rows and the driver's conductor with them in the UDP rows; three CPUs
                    refuse a UDP row; the bench host passes 8,10,12,14 (ADR 0016, ADR 0044)
  --link-here H:P   with --link-peer: run the link rows alone, udp_round_trip_<body> and
                    udp_one_way_<body>, across the direct link to a peer running --echo,
                    this host's link address and port for the echo to come back to, and
                    the peer's; the profile gets -link appended; --body is at least 24
  --link-peer H:P   the peer's link address and the port its receive endpoint binds
  --echo            with both link ends: be the peer, subscribing on --link-here and
                    echoing every message to --link-peer until the stream ends, with no
                    result written; the bench host runs it on grip (ADR 0044)
  --repeat N        run every benchmark N times, report each one's median run by p99.99,
                    and list every run's p99.99 in the result (default 1; CI passes 21)
  --only NAME       run only the benchmarks whose name contains NAME, for a profile of
                    one row; the result goes under the profile with -only appended, and
                    a NAME that no row's name contains is an error listing the rows
  --purging         run the recorded rows again as claim_commit_<body>_recorded_purging and
                    one_way_<body>_recorded_purging, with one `purge segments` of a stopped
                    recording's sparse segment files running on the driver's replayer, one
                    file per duty cycle, from before the warm-up until past the measured
                    loop; the recording has as many files as the bench directory's file
                    system removes in about 2.5 s, measured before each run (8,192 at
                    least, 1,000,000 at most); the lines under the table say how many
                    files went during the loop and whether the purge outlasted it; the
                    rows are reported until a baseline holds them
  --help            this text

Exit code 1 when a measured loop allocated, or a benchmark could not run.";

fn parse(args: &[String]) -> Result<Options, String> {
    let mut options = Options {
        messages: 1_000_000,
        warmup_option: None,
        body: 32,
        term_length: 4 * 1024 * 1024,
        profile: std::env::var("CAVALRY_BENCH_PROFILE").unwrap_or_else(|_| {
            format!("local-{}-{}", std::env::consts::OS, std::env::consts::ARCH)
        }),
        profile_suffix: String::new(),
        out: Some(PathBuf::from("bench/results")),
        pin: None,
        housekeeping: None,
        link: None,
        repeat: 1,
        only: None,
        purging: false,
    };
    let mut link_here: Option<String> = None;
    let mut link_peer: Option<String> = None;
    let mut echo = false;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let mut value = |name: &str| {
            iter.next()
                .ok_or_else(|| format!("{name} needs a value\n\n{USAGE}"))
        };
        match arg.as_str() {
            "--messages" => {
                options.messages = value("--messages")?
                    .parse()
                    .map_err(|e| format!("--messages: {e}"))?
            }
            "--warmup" => {
                options.warmup_option = Some(
                    value("--warmup")?
                        .parse()
                        .map_err(|e| format!("--warmup: {e}"))?,
                )
            }
            "--body" => {
                options.body = value("--body")?
                    .parse()
                    .map_err(|e| format!("--body: {e}"))?
            }
            "--term-length" => {
                options.term_length = value("--term-length")?
                    .parse()
                    .map_err(|e| format!("--term-length: {e}"))?;
            }
            "--profile" => options.profile = value("--profile")?.clone(),
            "--profile-suffix" => options.profile_suffix = value("--profile-suffix")?.clone(),
            "--out" => options.out = Some(PathBuf::from(value("--out")?)),
            "--no-write" => options.out = None,
            "--pin" => options.pin = Some(parse_pin(value("--pin")?)?),
            "--repeat" => {
                options.repeat = value("--repeat")?
                    .parse()
                    .map_err(|e| format!("--repeat: {e}"))?
            }
            "--only" => options.only = Some(value("--only")?.clone()),
            "--purging" => options.purging = true,
            "--link-here" => link_here = Some(value("--link-here")?.clone()),
            "--link-peer" => link_peer = Some(value("--link-peer")?.clone()),
            "--echo" => echo = true,
            "--help" | "-h" => return Err(USAGE.to_string()),
            other => return Err(format!("unknown option {other}\n\n{USAGE}")),
        }
    }
    if options.body < 8 {
        return Err(
            "--body must be at least 8: the first eight bytes carry the timestamp".to_string(),
        );
    }
    if options.messages == 0 {
        return Err("--messages must be at least 1".to_string());
    }
    if options.messages > MAX_MESSAGES {
        return Err(format!(
            "--messages {} is over {MAX_MESSAGES}: a message row's subscriber has room for \
             every sample, 8 bytes a message and 16 in the link rows, until its loop is \
             over (ADR 0090); run the rows more than once with --repeat instead",
            options.messages
        ));
    }
    if options.repeat == 0 {
        return Err("--repeat must be at least 1".to_string());
    }
    if options.pin.is_some() && !cfg!(target_os = "linux") {
        return Err(
            "--pin needs Linux: macOS has no call that binds a thread to a CPU (ADR 0015)"
                .to_string(),
        );
    }
    options.link = match (link_here, link_peer, echo) {
        (None, None, false) => None,
        (Some(here), Some(peer), echo) => Some(Link { here, peer, echo }),
        _ => {
            return Err(
                "--link-here and --link-peer go together, each <host>:<port>, and --echo needs \
                 both: the link rows run between this host and a peer running --echo (ADR 0044)"
                    .to_string(),
            );
        }
    };
    if let Some(link) = &options.link {
        if options.only.is_some() {
            return Err(
                "--only chooses among the single-host rows, and the link rows run alone: drop \
                 --only, or the link ends"
                    .to_string(),
            );
        }
        if options.body < LINK_BODY_LEAST {
            return Err(format!(
                "--body must be at least {LINK_BODY_LEAST} for the link rows: this host's two \
                 stamps and the peer's, eight bytes each"
            ));
        }
        if !link.echo {
            options.profile_suffix.push_str("-link");
        }
    }
    options.profile.push_str(&options.profile_suffix);
    if let Some(only) = &options.only {
        if options.benchmarks().is_empty() {
            return Err(format!(
                "--only {only}: no row's name contains it, so nothing would run. Pass one of these \
                 rows, or a part of one: {}",
                options.rows().join(", ")
            ));
        }
        options.profile.push_str("-only");
    }
    if let Some(pin) = options.pin {
        let udp = options.link.is_some()
            || options
                .benchmarks()
                .iter()
                .any(|benchmark| matches!(benchmark, Benchmark::Udp | Benchmark::UdpMdc));
        check_pins(pin, udp)?;
    }
    // Read here, before `main` pins this thread to the publisher's CPU, since the
    // allowed set a thread reads is its own.
    options.housekeeping = options.pin.map(housekeeping_cpu).transpose()?;
    Ok(options)
}

/// `--pin` with three CPUs and a UDP row to run is an error: the receiver would have
/// to share a CPU with a measured thread or go with the housekeeping threads, and a
/// number taken off an isolated core is not comparable with the baseline.
fn check_pins(pin: Pins, udp: bool) -> Result<(), String> {
    if udp && pin.receiver.is_none() {
        return Err(format!(
            "--pin {}: the UDP rows need a fourth CPU for the receiver, --pin P,S,C,R; pass four, \
             or --only a row without udp in its name (ADR 0044); see \
             docs/how-to/run-the-bench.md#when-it-does-not-work",
            pin.list()
        ));
    }
    Ok(())
}

impl Options {
    /// Messages before recording starts: `--warmup`, or enough to rotate once through all
    /// three terms, so that every page of the log is mapped and dirty before a sample is
    /// taken. A first touch of a page is a fault of microseconds, and 1,500 of them in a
    /// 5,000,000-message run are the whole p99.99; a driver pre-touches its log at
    /// creation, so the gate measures what comes after.
    fn warmup(&self) -> u64 {
        self.warmup_for(self.term_length)
    }

    /// The same warm-up for a log of three `term_length` terms that `--term-length` does
    /// not size, the driver's for the client rows.
    fn warmup_for(&self, term_length: u32) -> u64 {
        const DEFAULT: u64 = 100_000;
        self.warmup_option
            .unwrap_or_else(|| DEFAULT.max(3 * u64::from(term_length) / self.frame_length()))
    }

    /// The bytes one message takes in a log: its 32-byte header and `--body`, aligned
    /// to 32 (`spec/frame.md`). Never 0.
    fn frame_length(&self) -> u64 {
        const HEADER: usize = 32;
        (HEADER + self.body).next_multiple_of(32) as u64
    }

    /// The UDP rows' warm-up: `--warmup`, or [`UDP_WARMUP`].
    fn udp_warmup(&self) -> u64 {
        self.warmup_option.unwrap_or(UDP_WARMUP)
    }

    /// The UDP rows' messages per run: a tenth of `--messages`, [`UDP_SHARE`].
    fn udp_messages(&self) -> u64 {
        (self.messages / UDP_SHARE).max(1)
    }
}

/// `--pin P,S,C[,R]`: where each measured thread runs (ADR 0016, ADR 0044).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pins {
    publisher: usize,
    subscriber: usize,
    /// The driver's conductor in the IPC rows; the sender in the UDP rows, whose
    /// conductor runs with the housekeeping threads, since a bench host has four
    /// isolated cores and the publisher, the subscriber, the sender and the receiver
    /// take them.
    conductor: usize,
    /// The receiver in the UDP rows; `None` for `--pin` with three CPUs, which refuses
    /// a UDP row (`check_pins`).
    receiver: Option<usize>,
}

impl Pins {
    fn contains(self, id: usize) -> bool {
        self.publisher == id
            || self.subscriber == id
            || self.conductor == id
            || self.receiver == Some(id)
    }

    /// The CPUs as `--pin` spells them, `8,10,12,14`.
    fn list(self) -> String {
        let mut text = format!("{},{},{}", self.publisher, self.subscriber, self.conductor);
        if let Some(receiver) = self.receiver {
            let _ = write!(text, ",{receiver}");
        }
        text
    }

    /// The CPUs as the result writes them, `[8, 10, 12, 14]`.
    fn json(self) -> String {
        let mut text = format!(
            "[{}, {}, {}",
            self.publisher, self.subscriber, self.conductor
        );
        if let Some(receiver) = self.receiver {
            let _ = write!(text, ", {receiver}");
        }
        text.push(']');
        text
    }
}

/// The two ends of the direct link, `--link-here` and `--link-peer`, each `<host>:<port>`
/// as a `cavalry:udp` endpoint names them: this host's receive endpoint and the peer's.
/// The link rows publish to the peer's and subscribe on this host's; the echo peer does
/// the reverse (ADR 0044).
#[derive(Clone, Debug, PartialEq, Eq)]
struct Link {
    here: String,
    peer: String,
    echo: bool,
}

impl Link {
    fn here_channel(&self) -> String {
        format!("cavalry:udp?endpoint={}", self.here)
    }

    /// This host's address on the link, without its port: where the multi-destination
    /// cast rows' control channel and local destination are.
    fn here_host(&self) -> String {
        self.here
            .rsplit_once(':')
            .map_or_else(|| self.here.clone(), |(host, _)| host.to_string())
    }

    fn peer_channel(&self) -> String {
        format!("cavalry:udp?endpoint={}", self.peer)
    }
}

/// Where the log buffer and the counters file go: `/dev/shm` on Linux, the memory-backed
/// file system a driver's log buffers live in, so that no write-back ever write-protects
/// a page under the publisher; the system's temporary directory elsewhere.
fn bench_dir() -> PathBuf {
    let shm = PathBuf::from("/dev/shm");
    if cfg!(target_os = "linux") && shm.is_dir() {
        shm
    } else {
        std::env::temp_dir()
    }
}

/// `--pin P,S,C[,R]`: three or four distinct CPU numbers.
fn parse_pin(text: &str) -> Result<Pins, String> {
    let cpus: Vec<usize> = text
        .split(',')
        .map(|part| {
            part.trim()
                .parse::<usize>()
                .map_err(|e| format!("--pin: {part:?}: {e}"))
        })
        .collect::<Result<_, _>>()?;
    let pins = match cpus[..] {
        [publisher, subscriber, conductor] => Pins {
            publisher,
            subscriber,
            conductor,
            receiver: None,
        },
        [publisher, subscriber, conductor, receiver] => Pins {
            publisher,
            subscriber,
            conductor,
            receiver: Some(receiver),
        },
        _ => {
            return Err(format!(
                "--pin takes three or four CPUs, publisher,subscriber,conductor[,receiver]; got {}",
                cpus.len()
            ));
        }
    };
    let distinct = cpus
        .iter()
        .all(|cpu| cpus.iter().filter(|other| *other == cpu).count() == 1);
    if !distinct {
        return Err(
            "--pin: the CPUs must differ; two spinning threads on one CPU starve each other"
                .to_string(),
        );
    }
    Ok(pins)
}

/// Binds the calling thread to one CPU when `--pin` named one, and does nothing
/// otherwise. A thread the host refuses to bind is an error, not a noisier number: the
/// bench host's CPUs are isolated for this (`bench/host/check.sh`), and a number taken
/// off them is not comparable with the baseline.
fn pin_to(cpu: Option<usize>) -> Result<(), String> {
    match cpu {
        None => Ok(()),
        Some(id) if core_affinity::set_for_current(core_affinity::CoreId { id }) => Ok(()),
        Some(id) => Err(format!(
            "--pin: could not bind the thread to CPU {id}; is it online? (bench/host/check.sh)"
        )),
    }
}

/// One benchmark's result: the percentiles the gate reads, and the rate.
#[derive(Clone, Debug)]
struct Summary {
    count: u64,
    p50_ns: u64,
    p99_ns: u64,
    p99_99_ns: u64,
    max_ns: u64,
    rate_per_s: f64,
}

/// A histogram with the bounds and the precision every row is reported in: 1 ns to
/// [`MAX_NS`], three significant digits. Its counts are not resident: a measured loop
/// records in one from [`histogram`], and [`Samples`] makes one after its loop.
fn empty_histogram() -> Histogram<u64> {
    Histogram::new_with_bounds(1, MAX_NS, 3).expect("the fixed bounds are valid")
}

/// A histogram with the fixed bounds, every page of its counts resident. The counts are
/// allocated zeroed and lazily, so a rare value's first landing in a new bucket took a
/// page fault inside the measured loop, on the sample that was rare by construction:
/// 55 to 68 faults per histogram on the second bench host, in the p99.99 (card 136).
/// Every sub-bucket is recorded once before the loop, which writes every page of the
/// counts, and the histogram is reset; the references through `black_box` keep the
/// compiler from folding those writes into the zeroed allocation, which it did to a
/// plain `reset` (the faults stayed, spread over the loop, in the trace on kip).
fn histogram() -> Histogram<u64> {
    let mut hist = empty_histogram();
    // Three significant digits is 2048 sub-buckets per doubling: a step of value ÷ 2048
    // lands in every one of them, about 38,000 records in all, once.
    let mut value: u64 = 1;
    while value <= MAX_NS {
        hist.saturating_record(value);
        value += (value >> 11).max(1);
    }
    std::hint::black_box(&mut hist);
    hist.reset();
    std::hint::black_box(&mut hist);
    hist
}

/// The samples a message row's subscriber takes in its measured loop, kept so that
/// taking one never touches memory that is cold for it; the one-way histogram is made of
/// them once the loop is over (ADR 0090; card 198).
///
/// The subscriber's handler does not record in a histogram. A histogram's counts are
/// 54 pages, and a thread that streams a log through its cache keeps warm only the
/// lines of the latencies it usually sees. A delivery that was late landed in a line
/// that was cold, and the record of it was a load that missed, in the handler, before
/// the next delivery: so the next delivery was later by it and landed in another cold
/// line. On `grip`, where the subscriber has little to spare over the publisher's
/// 70 ns a message, that was most of the one-way rows' tail: 187 deliveries of a loop's
/// 5,000,000 were 600 ns late or more with the record in the handler and 4 without it,
/// and now and then it ran to a backlog of a hundred messages and a run whose p99.99
/// read up to three times its row's.
///
/// Here a sample under [`NEAR_NS`] is counted in an array of that many counts, one a
/// nanosecond, a kilobyte that the usual deliveries keep in the first-level cache. A
/// sample of [`NEAR_NS`] or more is written after the last such one into a buffer made
/// and written through at setup: a store to the next eight bytes, which waits for no
/// load whatever the sample's value, so a late delivery costs what a usual one does.
/// A first form kept every sample in the buffer; the stream of stores cost the fastest
/// row's one-way 14 ns at p99.99 on `grip`.
///
/// The publisher records its claim's time in a histogram as it always did. Its record
/// falls after one claim's time is taken and before the next begins, so a load that
/// misses there is in no sample and delays no delivery. Kept this way instead, a late
/// claim's store to a line of the buffer that had gone cold was still on its way when
/// the next claim began: `claim_commit_32_recorded` on `bench` read 440 ns at p99.99
/// in every run against 300.
struct Samples {
    /// How many samples were each nanosecond under [`NEAR_NS`].
    near: [u32; NEAR_NS],
    /// Room for the samples of [`NEAR_NS`] or more, in the order they were taken: the
    /// first `kept` of it are samples.
    far: Vec<u64>,
    kept: usize,
    /// Samples of [`NEAR_NS`] or more that a loop took beyond its room, which are not
    /// kept: there is nowhere to put them, and growing the room would allocate inside
    /// the counting window. No loop takes one, and `histogram` refuses to report a row
    /// that did.
    beyond: u64,
}

/// Where a subscriber's samples stop being counted and start being kept in order
/// ([`Samples`]): 256 ns. Under it are the shared-memory one-way rows' bodies on both
/// bench hosts, so the counts stay in the cache. At it and above, such a row sends the
/// buffer a few samples in a thousand on `grip`. On `bench` the exclusive and client
/// rows send fewer than one in a hundred, and the recorded row, whose p99 is above the
/// bound, more (ADR 0090 has the rows). A UDP, multi-destination or link row's
/// deliveries are all above it: such a row sends every sample to the buffer, which
/// keeps the line being written warm.
const NEAR_NS: usize = 256;

impl Samples {
    /// Room for the samples of a loop that measures `count` messages, every page of it
    /// written, so that no sample is the first touch of a page, as none is in
    /// [`histogram`]. Every sample of a UDP row is [`NEAR_NS`] or more, and the harness
    /// cannot know a row's samples before it has run, so the room is for all `count`.
    /// `--messages` is bounded ([`MAX_MESSAGES`]), so this is. The publisher's thread
    /// makes the room before it starts the subscriber: writing 40 MB through takes
    /// milliseconds, and a subscriber that made its own would start that much of the
    /// stream behind.
    fn with_capacity(count: u64) -> Self {
        let count = usize::try_from(count).unwrap_or(usize::MAX);
        let mut far = vec![u64::MAX; count];
        std::hint::black_box(&mut far);
        Self {
            near: [0; NEAR_NS],
            far,
            kept: 0,
            beyond: 0,
        }
    }

    /// Keeps one sample, in nanoseconds: a count, or a store to the next eight bytes
    /// of the room. Nothing here grows, allocates or can fail.
    #[inline]
    fn record(&mut self, ns: u64) {
        let near = usize::try_from(ns)
            .ok()
            .and_then(|ns| self.near.get_mut(ns));
        if let Some(count) = near {
            *count += 1;
        } else if let Some(next) = self.far.get_mut(self.kept) {
            *next = ns;
            self.kept += 1;
        } else {
            self.beyond += 1;
        }
    }

    /// The histogram of the samples, with the bounds and precision of every row
    /// ([`empty_histogram`]), so a row reads to the nanosecond as it did; or what to do
    /// about a loop that took more samples than it was sized for.
    fn histogram(&self) -> Result<Histogram<u64>, String> {
        if self.beyond > 0 {
            return Err(format!(
                "a measured loop took {} samples more than the {} it was sized for, so its \
                 row would leave them out; report this line as a bug in the harness \
                 (bench/src/main.rs, Samples)",
                self.beyond,
                self.far.len()
            ));
        }
        let mut hist = empty_histogram();
        // A count of none is skipped: recording none of a value still moves the
        // histogram's least and largest value to it.
        for (ns, count) in self.near.iter().enumerate() {
            if *count > 0 {
                hist.saturating_record_n(ns as u64, u64::from(*count));
            }
        }
        for value in &self.far[..self.kept] {
            hist.saturating_record(*value);
        }
        Ok(hist)
    }
}

/// The lowest CPU in the calling thread's allowed set outside the pins: where the
/// driver's recorder and replayer and the client's conductor run under `--pin`, with
/// the sender and the receiver in the IPC rows and the driver's conductor in the UDP
/// rows, so that a pinned CPU holds one measured thread alone (card 136, ADR 0044).
/// Read before any thread pins itself: the bench host's shells and runner start with
/// the housekeeping CPUs alone in their set, and a thread already pinned to one CPU
/// reads a set of one.
fn housekeeping_cpu(pin: Pins) -> Result<usize, String> {
    core_affinity::get_core_ids()
        .unwrap_or_default()
        .into_iter()
        .map(|core| core.id)
        .filter(|id| !pin.contains(*id))
        .min()
        .ok_or_else(|| {
            format!(
                "--pin: no CPU outside {} in the process's allowed set for the \
                 driver's recorder and replayer and the client's conductor; \
                 run the harness from a shell \
                 whose allowed set holds a housekeeping CPU as well: `taskset -cp $$` prints \
                 the shell's, and `taskset -c 0-7 just bench --pin 8,10,12,14` runs with CPUs 0 \
                 to 7 in it (docs/how-to/run-the-bench.md#when-it-does-not-work)",
                pin.list()
            )
        })
}

/// What each driver thread could not pin under `--pin`, one slot per thread: the hook
/// returns nothing, so a thread whose `pin_to` failed stores its CPU plus one here, 0 for
/// none, and the publisher reads a slot once it is ordered after that thread's hook.
struct DriverPins {
    conductor: AtomicUsize,
    recorder: AtomicUsize,
    replayer: AtomicUsize,
    sender: AtomicUsize,
    receiver: AtomicUsize,
}

impl DriverPins {
    fn new() -> Self {
        DriverPins {
            conductor: AtomicUsize::new(0),
            recorder: AtomicUsize::new(0),
            replayer: AtomicUsize::new(0),
            sender: AtomicUsize::new(0),
            receiver: AtomicUsize::new(0),
        }
    }

    /// The slot of `thread`.
    fn slot(&self, thread: DriverThread) -> &AtomicUsize {
        match thread {
            DriverThread::Conductor => &self.conductor,
            DriverThread::Recorder => &self.recorder,
            DriverThread::Replayer => &self.replayer,
            DriverThread::Sender => &self.sender,
            DriverThread::Receiver => &self.receiver,
        }
    }

    /// The error a failed pin of `thread` fails the run with, or nothing. Sound only
    /// where the caller is ordered after that thread's hook: after an answer from the
    /// driver's conductor for the conductor, after the driver has closed for both.
    fn check(&self, thread: DriverThread) -> Result<(), String> {
        match self.slot(thread).load(Ordering::Acquire) {
            0 => Ok(()),
            failed => Err(format!(
                "--pin: could not bind the driver's {} to CPU {}; is it online? \
                 `cat /sys/devices/system/cpu/online` says which CPUs exist \
                 (docs/how-to/run-the-bench.md#when-it-does-not-work)",
                match thread {
                    DriverThread::Conductor => "conductor",
                    DriverThread::Recorder => "recorder",
                    DriverThread::Replayer => "replayer",
                    DriverThread::Sender => "sender",
                    DriverThread::Receiver => "receiver",
                },
                failed - 1
            )),
        }
    }
}

fn summarize(hist: &Histogram<u64>, elapsed: Duration) -> Summary {
    let count = hist.len();
    Summary {
        count,
        p50_ns: hist.value_at_quantile(0.5),
        p99_ns: hist.value_at_quantile(0.99),
        p99_99_ns: hist.value_at_quantile(0.9999),
        max_ns: hist.max(),
        rate_per_s: if elapsed.is_zero() {
            0.0
        } else {
            count as f64 / elapsed.as_secs_f64()
        },
    }
}

/// The harness's clock for every sample: the time stamp counter, calibrated once at
/// start, with the monotonic clock as the fallback where the counter is not invariant
/// (ADR 0028). Made in `main` before the first row; `clock()` is one acquire load.
static CLOCK: std::sync::OnceLock<quanta::Clock> = std::sync::OnceLock::new();

#[inline(always)]
fn clock() -> &'static quanta::Clock {
    CLOCK.get_or_init(quanta::Clock::new)
}

/// A reading of the clock, in its own units: what a stamp and a span are made from.
#[inline(always)]
fn tick() -> u64 {
    clock().raw()
}

/// Nanoseconds from the reading `epoch` to now.
#[inline(always)]
fn nanos(epoch: u64) -> u64 {
    let clock = clock();
    clock.delta_as_nanos(epoch, clock.raw())
}

/// Nanoseconds between two readings.
#[inline(always)]
fn span_ns(from: u64, to: u64) -> u64 {
    clock().delta_as_nanos(from, to)
}

/// The subscriber of a shared-memory message row in the second part of its loop,
/// held behind the publisher (ADR 0127). After a poll that came back short of
/// [`FRAGMENT_LIMIT`], it stays away from the log for as long as the publisher has
/// been taking to claim `messages` messages, and after a full poll it polls again at
/// once, so no backlog grows. A short poll has reached a frame not yet committed,
/// which is the publisher's tail, or the end of a term.
///
/// The publisher's rate is the subscriber's own: what it has drained in this part
/// over the time the part has run, by the harness's clock, which is the time stamp
/// counter. So neither the estimate nor the stay reads or writes a line another
/// thread writes. A stay is a time and not a count of pause instructions, since a
/// pause is about 16 ns on `grip`'s processor and far less on `bench`'s; and it
/// follows the rate and is not one fixed time, since a fixed time leaves the
/// publisher a number of messages that follows the host: 20 million claims a second
/// on `grip`, 10 million on `bench` and 68 million on a laptop (ADR 0127, Evidence).
struct Held {
    /// How many messages the publisher is left to claim during one stay.
    messages: u64,
    /// When this part began, a reading of the clock.
    start: u64,
    /// The messages delivered in this part.
    drained: u64,
    /// The stay in force, in nanoseconds, within [`HOLD_LEAST_NS`] and
    /// [`HOLD_MOST_NS`].
    hold_ns: u64,
    /// The short polls so far ([`LogRun::held_polls`]).
    short_polls: u64,
}

impl Held {
    /// A subscriber about to begin the second part, over a log whose publication
    /// window is `window` bytes and whose frames are `frame` bytes: it leaves the
    /// publisher [`HOLD_MESSAGES`] messages, or a quarter of the window when that is
    /// less, so that holding it never back-pressures the publisher.
    fn new(window: u64, frame: u64) -> Self {
        Self {
            messages: HOLD_MESSAGES.min(window / frame.max(1) / 4).max(1),
            start: tick(),
            drained: 0,
            hold_ns: HOLD_FIRST_NS,
            short_polls: 0,
        }
    }

    /// Takes one poll's count of fragments, and stays away after a short one.
    #[inline(always)]
    fn polled(&mut self, delivered: usize) {
        self.drained += delivered as u64;
        if delivered < FRAGMENT_LIMIT {
            self.short_polls += 1;
            let from = tick();
            self.hold_ns = Self::stay_ns(
                self.messages,
                self.drained,
                span_ns(self.start, from),
                self.hold_ns,
            );
            while span_ns(from, tick()) < self.hold_ns {
                std::hint::spin_loop();
            }
        }
    }

    /// The next stay: the time the publisher has been taking to claim `messages`
    /// messages, `drained` of them in `elapsed_ns`, within the bounds; or the stay in
    /// force, `hold_ns`, until `messages` have been drained, since a rate read from
    /// fewer is the first poll's and not the publisher's.
    fn stay_ns(messages: u64, drained: u64, elapsed_ns: u64, hold_ns: u64) -> u64 {
        if drained < messages {
            return hold_ns;
        }
        (messages.saturating_mul(elapsed_ns) / drained).clamp(HOLD_LEAST_NS, HOLD_MOST_NS)
    }
}

/// How many pairs of consecutive readings `clock_step` takes.
const STEP_PAIRS: usize = 1_000_000;
/// The largest advance `clock_step` counts; a larger one is an interrupt or a migration.
const STEP_ADVANCES: usize = 4096;

/// The clock's step: the smallest change the counter reports, in nanoseconds rounded to
/// the nearest and in the counter's own ticks. Measured once, on the publisher's CPU
/// once it is pinned, before the first row: a million pairs of consecutive readings are
/// taken and their advances counted, with the counts on the stack, since a heap
/// allocation here moved the raw rows' tail by 60 ns on the bench host, and
/// `step_ticks` reads the step off the counts. `bench-compare` fails a gated row only
/// beyond one step as well as beyond its tolerance (ADR 0029), and the first line prints
/// both numbers, so the log shows which clock the harness is on.
fn clock_step() -> (u64, u64) {
    // How often each advance below STEP_ADVANCES ticks occurred; the rest are outliers.
    // Pairs with no advance are counted apart: a counter that moves less often than
    // the harness reads it shows its step as a jump, not as a divisor (ADR 0037).
    let mut counts = [0u32; STEP_ADVANCES];
    let mut unmoved = 0usize;
    for _ in 0..STEP_PAIRS {
        let a = tick();
        let b = tick();
        let advance = b.wrapping_sub(a) as usize;
        if advance == 0 {
            unmoved += 1;
        } else if advance < STEP_ADVANCES {
            counts[advance] += 1;
        }
    }
    let ticks = step_ticks(&counts, unmoved, STEP_PAIRS);
    // To the nearest nanosecond, not truncated: 37 ticks of a counter calibrated at
    // 3.7001 GHz are 9.9997 ns, and a floor of 9 would still fail a move of 10.
    let ns = (span_ns(0, ticks * 1000) + 500) / 1000;
    (ns.max(1), ticks)
}

/// The step in ticks that `counts` shows, where `counts[a]` is how many of `pairs` pairs
/// of readings advanced by `a` ticks and `unmoved` how many advanced by none. An
/// advance seen in fewer than one pair in a thousand is an interrupt or a migration and
/// is ignored. When most pairs advanced by none, the counter moves less often than the
/// harness reads it and its step is the jump it makes when it moves: the smallest
/// frequent advance, since the jumps of a counter whose period is not a whole number of
/// the reading's ticks come in two sizes and the smaller one under-reads the step,
/// which a floor may do and over-read may not (ADR 0037). On an Apple silicon laptop
/// `quanta` reads the machine's own counter at 1 GHz, which moves 24 million times a
/// second: 987,728 pairs in a million advanced by none, 3,318 by 41 ticks and 8,942 by
/// 42, which a divisor over 41 and 42 read as a step of 1 ns where the clock resolves
/// 42; the macOS CI runner's counter ticks at 24 MHz itself and reads 1 tick, 42 ns,
/// either way. Otherwise, as ADR 0029 says, an advance below half the most frequent one
/// is the counter's own residual, not a step, and is ignored too: the bench host's
/// counter moves by 37 ticks, 10 ns, at a time and reads 37 or 74 between two readings,
/// with a one-tick residual in 2 percent of them, and a divisor over everything read 1
/// there. The step is the greatest common divisor of what remains, at least 1: 37 ticks
/// on the bench host; 2 ticks, a third of a nanosecond each, on kip, whose readings are
/// 26 to 34 ticks apart in even numbers, so its percentiles resolve to the nanosecond.
/// Pure, so the tests below hold the bench hosts' and the laptop's histograms.
fn step_ticks(counts: &[u32; STEP_ADVANCES], unmoved: usize, pairs: usize) -> u64 {
    fn gcd(a: u64, b: u64) -> u64 {
        if b == 0 { a } else { gcd(b, a % b) }
    }
    let frequent = ((pairs / 1000) as u32).max(1);
    if unmoved > pairs / 2 {
        return (1..STEP_ADVANCES)
            .find(|&a| counts[a] >= frequent)
            .map_or(1, |a| a as u64);
    }
    let mode = (1..STEP_ADVANCES).max_by_key(|&a| counts[a]).unwrap_or(1);
    (mode / 2..STEP_ADVANCES)
        .filter(|&a| a > 0 && counts[a] >= frequent)
        .fold(0u64, |acc, a| gcd(acc, a as u64))
        .max(1)
}

/// Two readings of the harness's clock back to back: its own overhead, present in every
/// other sample.
fn bench_timer(options: &Options) -> Summary {
    let mut hist = histogram();
    let warmup = options.warmup();
    let start = Instant::now();
    for i in 0..warmup + options.messages {
        let t0 = tick();
        let t1 = tick();
        if i >= warmup {
            hist.saturating_record(span_ns(t0, t1));
        }
    }
    summarize(&hist, start.elapsed())
}

/// What the log benchmark produced for one log type.
struct LogRun {
    /// The publisher's claim and commit: for a shared-memory row, in the second part
    /// of its loop, with the subscriber held behind the publisher (ADR 0127).
    claim_commit: Summary,
    /// The delivery's time from the publisher's stamp: for a shared-memory row, in the
    /// first part of its loop, with the subscriber at the publisher's tail.
    one_way: Summary,
    /// The publisher's claim and commit in the first part of a shared-memory row's
    /// loop, with the subscriber at its tail: the `_at_tail` row, reported and never
    /// gated (ADR 0127). `None` for a UDP row, whose loop has one part: there the
    /// reader at the publisher's tail is the driver's sender, which the harness does
    /// not hold.
    claim_at_tail: Option<Summary>,
    /// How many polls of the held subscriber came back short of [`FRAGMENT_LIMIT`]:
    /// it had reached a frame not yet committed, the publisher's tail, or the end of
    /// a term. One claim met the reader for each, so this over `--messages` is the
    /// share of the claim row's samples that did. `None` for a UDP row.
    held_polls: Option<u64>,
    retries: u64,
    allocations: usize,
    /// How many times the harness's own conductor loaded the producer position during
    /// the measured run, for the log rows: about one every two milliseconds of the run (ADR
    /// 0022; card 161). The client rows run the driver's conductor, which is not counted.
    producer_position_loads: Option<u64>,
    /// The purge that ran through the loop, under `--purging` (card 177).
    purged: Option<Purged>,
}

/// What a purge running through a measured loop did (card 177), for one run or, after
/// [`merge_purged`], over a benchmark's runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Purged {
    /// The segment files the replayer removed while the loop ran, read from
    /// `recording.segments_purged` at the loop's two ends; over the runs, the fewest.
    during: u64,
    /// The files the purge had to remove, the run's pile; over the runs, the pile of
    /// the run that removed the fewest, since each run sizes its pile by its own probe.
    pile: u64,
    /// Whether the purge was still removing files when the loop ended; over the runs,
    /// whether it was in every one.
    outlasted: bool,
}

impl Purged {
    /// The figures over the runs so far, `self`, and the next run, `run`: the fewer
    /// files removed during a loop with the pile of the run that removed them, the
    /// earlier run's on a tie, and whether the purge outlasted both.
    fn and_run(self, run: Purged) -> Purged {
        let fewest = if run.during < self.during { run } else { self };
        Purged {
            outlasted: self.outlasted && run.outlasted,
            ..fewest
        }
    }
}

/// The short polls of a shared-memory benchmark's held subscriber over its runs
/// ([`LogRun::held_polls`]; ADR 0127): the fewest and the most of any run, a little
/// under `--messages` ÷ [`HOLD_MESSAGES`] each. A count far from that says the share of the
/// claim row's samples that met a reader has moved, and with it what the row's
/// p99.99 is, so both are printed and written to the result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct HeldPolls {
    fewest: u64,
    most: u64,
}

impl HeldPolls {
    /// The figures over the runs so far and one more run's count.
    fn and_run(self, polls: u64) -> HeldPolls {
        HeldPolls {
            fewest: self.fewest.min(polls),
            most: self.most.max(polls),
        }
    }
}

impl std::fmt::Display for HeldPolls {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} to {}", self.fewest, self.most)
    }
}

/// Adds a pass's purge figures to those of the runs before it, by benchmark name, as
/// the line under the table and the result's `segments_purged` report them (card 177).
fn merge_purged(by_benchmark: &mut BTreeMap<String, Purged>, pass: BTreeMap<String, Purged>) {
    for (name, run) in pass {
        by_benchmark
            .entry(name)
            .and_modify(|runs| *runs = runs.and_run(run))
            .or_insert(run);
    }
}

/// A publisher, a subscriber and a conductor over a real log buffer and counters file
/// under the system's temporary directory.
fn bench_log(options: &Options, log_type: LogType) -> Result<LogRun, String> {
    with_bench_dir(&format!("{log_type:?}"), |dir| {
        run_log(options, log_type, dir)
    })
}

fn run_log(options: &Options, log_type: LogType, dir: &std::path::Path) -> Result<LogRun, String> {
    let window = options.term_length / 2;
    let fields = HeaderFields::new(
        log_type,
        CORRELATION_ID,
        0,
        options.term_length,
        MTU,
        window,
        SESSION_ID,
        STREAM_ID,
    )
    .map_err(|e| e.to_string())?;
    if options.body > fields.max_payload_length() as usize {
        return Err(format!(
            "--body {} is over the MTU's payload of {}",
            options.body,
            fields.max_payload_length()
        ));
    }
    // Every static counter lives in the record whose index is its id, so the file holds
    // more records than the largest static id in counters.toml (204, `run.member_refused`).
    let mut counters = CountersFile::create(dir, 256).map_err(|e| e.to_string())?;
    let mut key = [0u8; 16];
    key[..8].copy_from_slice(&CORRELATION_ID.to_le_bytes());
    key[8..12].copy_from_slice(&SESSION_ID.to_le_bytes());
    key[12..].copy_from_slice(&STREAM_ID.to_le_bytes());
    let label = |name: &str| format!("{name} {CORRELATION_ID} {SESSION_ID} {STREAM_ID}");
    let limit = counters
        .allocate(PUBLICATION_LIMIT, &key, &label("publication.limit"))
        .map_err(|e| e.to_string())?;
    let publisher_position = counters
        .allocate(PUBLICATION_POSITION, &key, &label("publication.position"))
        .map_err(|e| e.to_string())?;
    let subscriber_position = counters
        .allocate(SUBSCRIPTION_POSITION, &key, &label("subscription.position"))
        .map_err(|e| e.to_string())?;
    let log = Arc::new(LogBuffers::create(dir, &fields).map_err(|e| e.to_string())?);
    log.set_connected(true).map_err(|e| e.to_string())?;
    limit.store_release(i64::from(window));

    let warmup = options.warmup();
    // The loop's two parts, `--messages` each (ADR 0127): the first with the
    // subscriber at the publisher's tail, which the one-way row needs, and the second,
    // from message `held_from`, with it held behind, which the claim row is read in.
    let held_from = warmup + options.messages;
    let total = held_from + options.messages;
    let epoch = tick();
    let done = Arc::new(AtomicBool::new(false));

    // The subscriber: a read-only mapping of its own, as a client has.
    let subscriber = {
        let dir = dir.to_path_buf();
        let position = subscriber_position.clone();
        let cpu = options.pin.map(|pin| pin.subscriber);
        let (held_window, frame) = (u64::from(window), options.frame_length());
        let mut hist = Samples::with_capacity(options.messages);
        thread::Builder::new()
            .name("subscriber".into())
            .spawn(move || -> Result<(Samples, u64), String> {
                pin_to(cpu)?;
                let log =
                    LogBuffers::open(&dir, CORRELATION_ID, false).map_err(|e| e.to_string())?;
                let mut reader = log.reader(0).map_err(|e| e.to_string())?;
                let mut received: u64 = 0;
                // The first part: at the publisher's tail, each delivery timed. A poll
                // can run past the part's end, so the handler keeps a sample only of a
                // message inside it.
                while received < held_from {
                    let poll = reader
                        .poll(FRAGMENT_LIMIT, |body, _| {
                            let stamp = u64::from_le_bytes(body[..8].try_into().expect("8 bytes"));
                            if (warmup..held_from).contains(&received) {
                                hist.record(nanos(epoch).saturating_sub(stamp));
                            }
                            received += 1;
                        })
                        .map_err(|e| e.to_string())?;
                    position.store_release(poll.position);
                    if poll.fragments == 0 {
                        std::hint::spin_loop();
                    }
                }
                // The second part: held behind the publisher (`Held`). The body is
                // read as the first part reads it, and nothing is timed.
                let mut held = Held::new(held_window, frame);
                while received < total {
                    let poll = reader
                        .poll(FRAGMENT_LIMIT, |body, _| {
                            std::hint::black_box(u64::from_le_bytes(
                                body[..8].try_into().expect("8 bytes"),
                            ));
                            received += 1;
                        })
                        .map_err(|e| e.to_string())?;
                    position.store_release(poll.position);
                    held.polled(poll.fragments);
                }
                Ok((hist, held.short_polls))
            })
            .map_err(|e| e.to_string())?
    };

    // The conductor: the driver's duty cycle, the limit and the cleaning.
    let conductor = {
        let log = Arc::clone(&log);
        let done = Arc::clone(&done);
        let limit = limit.clone();
        let subscriber_position = subscriber_position.clone();
        let publisher_position = publisher_position.clone();
        let window = i64::from(window);
        let cpu = options.pin.map(|pin| pin.conductor);
        thread::Builder::new()
            .name("conductor".into())
            .spawn(move || -> Result<u64, String> {
                pin_to(cpu)?;
                let mut clean_position: i64 = 0;
                let mut limit_now = window;
                let trip_gain = window / 8;
                // The producer position at the driver's cadence by the clock, once every
                // two milliseconds (ADR 0022, ADR 0032): the publisher stores to that line
                // on every commit, and a load on every spin kept the line moving between
                // the two caches, which was the publisher's p50 and its p99.99 band on the
                // bench host.
                // The clock is read once every CADENCE_SPINS spins, not on every spin: a
                // clock read on every spin of this thread cost the publisher 100 ns and
                // the subscriber 70 to 130 ns at p99.99 on the bench host, in every one
                // of eight processes measured on 2026-10-13, for a reason not found. A
                // count of 10,000 spins stood in for the clock until card 161: about a
                // millisecond on the bench host and about half of one on kip, where the
                // loads then landed at the gate's percentile of the exclusive row. The
                // loads are counted and reported, so each host's cadence is on record.
                let mut spins: u32 = 0;
                let mut last_load = tick();
                let mut loads: u64 = 0;
                while !done.load(Ordering::Acquire) {
                    let consumed = subscriber_position.load_acquire();
                    if consumed + window >= limit_now + trip_gain {
                        while clean_position < consumed {
                            clean_position = log
                                .clean(clean_position, consumed)
                                .map_err(|e| e.to_string())?;
                        }
                        limit_now = consumed + window;
                        limit.store_release(limit_now);
                    }
                    spins += 1;
                    if spins >= CADENCE_SPINS {
                        spins = 0;
                        let now = tick();
                        if span_ns(last_load, now) >= PRODUCER_POSITION_INTERVAL_NS {
                            publisher_position
                                .store_release(log.producer_position().map_err(|e| e.to_string())?);
                            last_load = now;
                            loads += 1;
                        }
                    }
                    std::hint::spin_loop();
                }
                Ok(loads)
            })
            .map_err(|e| e.to_string())?
    };

    // The publisher, on this thread, with its own writable mapping.
    let publisher_log = LogBuffers::open(dir, CORRELATION_ID, true).map_err(|e| e.to_string())?;
    let mut appender = publisher_log.appender().map_err(|e| e.to_string())?;
    // One histogram for each part: a claim with the subscriber at the tail, then a
    // claim with it held behind.
    let mut at_tail = histogram();
    let mut hist = histogram();
    let mut retries: u64 = 0;
    let mut counting: Option<Counting> = None;
    let mut start = Instant::now();
    let mut held_start = start;
    for i in 0..total {
        if i == warmup {
            counting = Some(Counting::open());
            start = Instant::now();
        } else if i == held_from {
            held_start = Instant::now();
        }
        let stamp = nanos(epoch);
        let t0 = tick();
        loop {
            match appender.try_claim(options.body, limit.load_acquire()) {
                Ok(mut claim) => {
                    claim.body()[..8].copy_from_slice(&stamp.to_le_bytes());
                    claim.commit();
                    break;
                }
                Err(ClaimError::BackPressured | ClaimError::AdminAction) => {
                    retries += 1;
                    std::hint::spin_loop();
                }
                Err(other) => return Err(other.to_string()),
            }
        }
        let taken = span_ns(t0, tick());
        if i >= held_from {
            hist.saturating_record(taken);
        } else if i >= warmup {
            at_tail.saturating_record(taken);
        }
    }
    let (at_tail_elapsed, elapsed) = parts_elapsed(start, held_start);
    let allocations = counting.as_ref().map_or(0, Counting::close);
    let (one_way, held_polls) = subscriber
        .join()
        .map_err(|_| "the subscriber thread panicked".to_string())??;
    done.store(true, Ordering::Release);
    let producer_position_loads = conductor
        .join()
        .map_err(|_| "the conductor thread panicked".to_string())??;
    // The one-way histogram is made once both threads are joined: making it allocates
    // and reads the samples through, which the subscriber's last deliveries should not
    // meet, and a loop it refuses leaves no thread behind.
    let one_way = one_way.histogram()?;
    Ok(LogRun {
        claim_commit: summarize(&hist, elapsed),
        one_way: summarize(&one_way, at_tail_elapsed),
        claim_at_tail: Some(summarize(&at_tail, at_tail_elapsed)),
        held_polls: Some(held_polls),
        retries,
        allocations,
        producer_position_loads: Some(producer_position_loads),
        purged: None,
    })
}

/// How long each part of a shared-memory row's measured loop took, read when the loop
/// has ended: the first from `start`, when the warm-up ended, to `held_start`, when
/// the publisher claimed the second part's first message, and the second from there
/// to now. A row's rate is its own part's (ADR 0127).
fn parts_elapsed(start: Instant, held_start: Instant) -> (Duration, Duration) {
    (held_start.duration_since(start), held_start.elapsed())
}

/// The client rows: a real driver and a real client in this process, a publication and a
/// subscription on one stream, the publisher on this thread and the subscriber on its
/// own, each message claimed, written in place and committed, then delivered to the
/// subscription's handler (ADR 0021). Under `--pin` the driver's conductor pins itself
/// to the third CPU and the driver's recorder, replayer, sender and receiver and the
/// client's conductor run on the lowest CPU outside the pins, as `run_client` says and does; a thread inherits the
/// affinity of the thread that spawns it, which is what the placement arranges. The log
/// is the driver's, 64 MiB terms (`spec/client-protocol.md`,
/// "Sizes"), so the warm-up is one rotation of that log, not of `--term-length`'s, for the
/// same reason as the log rows': no measured message first-touches a page.
fn bench_client(
    options: &Options,
    recorded: bool,
    purging: bool,
    name: &str,
) -> Result<LogRun, String> {
    with_bench_dir(name, |dir| run_client(options, dir, recorded, purging))
}

/// How long the purge of a pile is sized to last, in seconds. The pile has as many
/// files as the bench directory's file system removes in this long, by a probe made
/// before the pile is built ([`removal_rate`]), because the rate is the file system's
/// and no one number of files serves two of them: a laptop's disk removed about
/// 22,000 sparse files a second through the replayer and a Linux host's `/dev/shm`
/// about 590,000 (card 177), so a pile that lasts the laptop five seconds is gone from
/// `/dev/shm` before the warm-up ends. The purge must outlast the warm-up and the
/// measured loop, about half a second for 5,000,000 messages on a bench host, and one
/// `purge segments` removes the whole pile, so its reply must come inside the client's
/// 10 s response timeout: the replayer removes a file per duty cycle and never faster
/// than the probe, which leaves it up to four times slower before the timeout.
const PILE_SECONDS: f64 = 2.5;
/// The sparse files the probe creates and removes to measure the rate.
const PILE_PROBE: u64 = 4_096;
/// The fewest files in a pile, for a file system slower than any measured.
const PILE_LEAST: u64 = 8_192;
/// The most files in a pile: on a memory-backed file system each file is an inode held
/// in memory, about a kibibyte, so a million are about 1 GiB for the seconds the pile
/// lives, and a `/dev/shm` holds as many inodes as half the host's memory has pages:
/// about two million on `grip`'s 16 GB, which a larger pile would run out of. A million
/// last `/dev/shm` about 1.7 s at the rate above, three times a bench host's row.
const PILE_MOST: u64 = 1_000_000;
/// The pile's term length, the smallest the durable log admits: nothing reads its
/// bytes, and a segment file is at least a term.
const PILE_TERM_LENGTH: i32 = 64 * 1024;

/// The pile `--purging` purges (card 177): a stopped recording in the log directory,
/// in the driver's catalog before the driver opens it, with `segments` segment files.
struct Pile {
    recording_id: i64,
    segments: u64,
    segment_length: i64,
}

impl Pile {
    /// The position past every file: what `purge segments` is asked to retain from.
    fn stop_position(&self) -> i64 {
        self.segment_length.saturating_mul(self.segments as i64)
    }
}

/// The sparse files a second the file system that will hold `log_dir` removes: the
/// probe creates [`PILE_PROBE`] files of a segment's length beside it, never written,
/// as the pile's are, and times their removal alone. The replayer removes the pile's
/// files with the same call, one per duty cycle, so this is the most it can do. The
/// probe's directory is removed whatever the probe returns: a failure part way leaves
/// up to [`PILE_PROBE`] files, on `/dev/shm` inodes held in memory, and the next run's
/// process id names another directory.
fn removal_rate(log_dir: &std::path::Path) -> Result<f64, String> {
    let probe = log_dir.with_extension("probe");
    let _ = std::fs::remove_dir_all(&probe);
    let measured = (|| -> Result<f64, String> {
        std::fs::create_dir_all(&probe)
            .map_err(|e| format!("creating {}: {e}", probe.display()))?;
        let length = SEGMENT_FILE_LENGTH as u64;
        let paths: Vec<PathBuf> = (0..PILE_PROBE).map(|k| probe.join(k.to_string())).collect();
        for path in &paths {
            std::fs::File::create(path)
                .and_then(|file| file.set_len(length))
                .map_err(|e| format!("creating the probe's {}: {e}", path.display()))?;
        }
        let started = Instant::now();
        for path in &paths {
            std::fs::remove_file(path)
                .map_err(|e| format!("removing the probe's {}: {e}", path.display()))?;
        }
        let seconds = started.elapsed().as_secs_f64();
        Ok(PILE_PROBE as f64 / seconds.max(f64::EPSILON))
    })();
    let _ = std::fs::remove_dir_all(&probe);
    measured
}

/// The files of a pile for a file system that removes `rate` files a second: what it
/// removes in [`PILE_SECONDS`], within [`PILE_LEAST`] and [`PILE_MOST`].
fn pile_segments(rate: f64) -> u64 {
    ((rate * PILE_SECONDS) as u64).clamp(PILE_LEAST, PILE_MOST)
}

/// Builds a pile of `segments` segment files in `log_dir` before any driver opens it: a
/// recording added to the catalog and stopped at the end of its last file, its index
/// header, and each file created at the segment length and never written, so it is
/// sparse and costs no block; the driver's recovery pass leaves a stopped slot whose
/// checksums hold alone, and a purge removes files without reading them
/// (`spec/durable-log.md`, "Recovery", "The driver").
fn build_pile(log_dir: &std::path::Path, segments: u64) -> Result<Pile, String> {
    let now = realtime_nanos() as i64;
    let (log, _) = LogDir::open(log_dir, now).map_err(|e| e.to_string())?;
    // The directory's lock goes with it; the catalog is written below without one,
    // since no driver has the directory yet.
    drop(log);
    let mut catalog = CatalogWriter::open(log_dir, now).map_err(|e| e.to_string())?;
    let recording_id = catalog
        .add(&Recording {
            recording_id: 0,
            start_timestamp: now,
            start_position: 0,
            initial_term_id: 0,
            term_length: PILE_TERM_LENGTH,
            mtu_length: MTU as i32,
            session_id: 0,
            stream_id: STREAM_ID,
            channel: "cavalry:ipc",
            source_identity: "cavalry:ipc",
        })
        .map_err(|e| e.to_string())?;
    let pile = Pile {
        recording_id,
        segments,
        segment_length: i64::from(SEGMENT_FILE_LENGTH),
    };
    catalog
        .stop(recording_id, pile.stop_position(), now)
        .map_err(|e| e.to_string())?;
    drop(catalog);
    let index = log_dir.join(index_file_name(recording_id));
    let header = IndexHeader::new(recording_id).map_err(|e| e.to_string())?;
    std::fs::write(&index, header.encode())
        .map_err(|e| format!("writing {}: {e}", index.display()))?;
    for k in 0..segments {
        let base = pile.segment_length.saturating_mul(k as i64);
        let path = log_dir.join(segment_file_name(recording_id, base));
        std::fs::File::create(&path)
            .and_then(|file| file.set_len(pile.segment_length as u64))
            .map_err(|e| format!("creating the pile's {}: {e}", path.display()))?;
    }
    Ok(pile)
}

/// The purge of the pile, on a thread and a client of its own: one `purge segments`
/// for every file, sent before the warm-up and answered once the replayer has removed
/// the last file, so no command is admitted while the loop runs and nothing allocates
/// for one (the replayer lists a command's files once, when it is admitted). The
/// thread keeps its client open after the reply and closes it only once it is
/// released, which the publisher does after its counting window: a client that closes
/// sends the driver's conductor a command, and what the conductor does for a command
/// allocates and would be counted (card 176). A purge that failed ends the thread at
/// once, so that its message is the run's and not a wait's timeout.
struct Purger {
    thread: Option<JoinHandle<Result<(), String>>>,
    release: Arc<AtomicBool>,
}

impl Purger {
    fn spawn(
        dir: &std::path::Path,
        pile: &Pile,
        housekeeping: Option<usize>,
    ) -> Result<Self, String> {
        let dir = dir.to_path_buf();
        let recording_id = pile.recording_id;
        let position = pile.stop_position();
        let release = Arc::new(AtomicBool::new(false));
        let released = Arc::clone(&release);
        let thread = thread::Builder::new()
            .name("bench-purger".into())
            .spawn(move || {
                pin_to(housekeeping)?;
                let mut client = Cavalry::connect_to(&dir).map_err(|e| e.to_string())?;
                // A purge that failed, refused or unanswered, ends the thread here and
                // not at the release, its client closing as it drops: before the loop
                // `failed` then has the refusal's own message while the run waits for
                // the first file, and inside it `finish` has it after the loop, so the
                // run fails with it and never reports the window that close was in.
                client
                    .purge_segments(recording_id, position)
                    .map_err(|e| format!("purging the pile: {e}"))?;
                while !released.load(Ordering::Acquire) {
                    thread::sleep(Duration::from_millis(1));
                }
                client.close().map_err(|e| e.to_string())
            })
            .map_err(|e| format!("spawning the purger: {e}"))?;
        Ok(Self {
            thread: Some(thread),
            release,
        })
    }

    /// The purger's own error when its thread has ended, which before the release is
    /// only ever a failure: a connect, or a purge the driver refused or did not answer.
    fn failed(&mut self) -> Option<String> {
        if !self.thread.as_ref().is_some_and(JoinHandle::is_finished) {
            return None;
        }
        self.finish().err()
    }

    /// Releases the thread, which closes its client, and waits for it: the purge's
    /// own result, once the reply has come.
    fn finish(&mut self) -> Result<(), String> {
        self.release.store(true, Ordering::Release);
        match self.thread.take().map(JoinHandle::join) {
            Some(Ok(result)) => result,
            Some(Err(_)) => Err("the purger thread panicked".to_string()),
            None => Ok(()),
        }
    }
}

impl Drop for Purger {
    /// On an early return the thread is released and waited for here, while the driver
    /// it talks to is still up: locals drop in reverse, and the driver is declared
    /// before the purger.
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

/// The client rows, and with `recorded` the same rows while the driver's recorder writes
/// the stream to the log directory beside the bench directory (ADR 0025): the recorder is
/// one more reader of the log, whose position the publisher's limit respects, and its
/// writes run on the driver's recorder thread. Under `--pin` the driver's conductor has
/// the third CPU to itself, and the recorder, the replayer, the sender, the receiver
/// and the client's conductor run on the lowest CPU outside the pins: the threads on
/// one pinned CPU kept it ticking and waking within itself (card 136); the replayer
/// holds no replay in any row and stays parked, and the sender and the receiver hold
/// no endpoint and park too. The recording must reach the publisher's final
/// position before the run counts, so a recorder that lost a byte or fell behind fails
/// the run, never a row.
fn run_client(
    options: &Options,
    dir: &std::path::Path,
    recorded: bool,
    purging: bool,
) -> Result<LogRun, String> {
    let housekeeping = options.housekeeping;
    let conductor_cpu = options.pin.map(|pin| pin.conductor);
    // A pin a driver thread could not take is reported through `pins`, since the hook
    // returns nothing. `Driver::start_with_threads` returns as soon as its three threads
    // are spawned and `Cavalry::connect_to` waits for no answer, so a load here would
    // race the hooks: the conductor's slot is read after the driver's first answer,
    // which its conductor sends from its loop, after its hook, and reaches this thread
    // through release and acquire stores; every slot is read again once `driver.close()`
    // has joined the three threads, which is where the recorder's and the replayer's are
    // first ordered. A failed pin fails the run either way, and the row's numbers are
    // never written.
    let pins = Arc::new(DriverPins::new());
    let on_thread_start: ThreadStart = {
        let pins = Arc::clone(&pins);
        Arc::new(move |thread| {
            // The sender and the receiver hold no endpoint in these rows and park, so
            // they go with the housekeeping threads; the UDP rows give each a core of
            // its own (`udp_thread_start`).
            let cpu = match thread {
                DriverThread::Conductor => conductor_cpu,
                DriverThread::Recorder
                | DriverThread::Replayer
                | DriverThread::Sender
                | DriverThread::Receiver => housekeeping,
            };
            if pin_to(cpu).is_err() {
                pins.slot(thread)
                    .store(cpu.map_or(0, |cpu| cpu + 1), Ordering::Release);
            }
        })
    };
    // This thread's affinity is what the client's conductor inherits.
    pin_to(housekeeping)?;
    // The log directory is the bench directory's sibling, not under it: the driver
    // removes a directory of its own that has no command ring before it starts
    // (`conductor::prepare_dir`), which would take a log directory under it, and the
    // pile is built there before the driver opens it. `with_bench_dir` removes both.
    let log_dir = dir.with_extension("log");
    let pile = if purging {
        Some(build_pile(
            &log_dir,
            pile_segments(removal_rate(&log_dir)?),
        )?)
    } else {
        None
    };
    let driver = Driver::start_with_threads(dir, &log_dir, IdleStrategy::Backoff, on_thread_start)
        .map_err(|e| e.to_string())?;
    let mut client = Cavalry::connect_to(dir).map_err(|e| e.to_string())?;
    let mut subscription = client
        .add_subscription("cavalry:ipc", STREAM_ID)
        .map_err(|e| e.to_string())?;
    // The driver's conductor has answered, so its hook has run.
    pins.check(DriverThread::Conductor)?;
    let mut publication = client
        .add_publication("cavalry:ipc", STREAM_ID)
        .map_err(|e| e.to_string())?;
    let recording = if recorded {
        Some(
            client
                .start_recording("cavalry:ipc", STREAM_ID)
                .map_err(|e| e.to_string())?,
        )
    } else {
        None
    };
    // The purge starts here, before the warm-up, and runs on the driver's replayer
    // through the loop; the counter says how much of the pile went during it.
    let mut purger = pile
        .as_ref()
        .map(|pile| Purger::spawn(dir, pile, housekeeping))
        .transpose()?;
    let counters = pile
        .as_ref()
        .map(|_| CountersReader::open(dir).map_err(|e| e.to_string()))
        .transpose()?;
    let purged_at = |counters: &Option<CountersReader>| {
        counters.as_ref().map_or(Ok(0), |reader| {
            reader
                .read_acquire(RECORDING_SEGMENTS_PURGED.record())
                .map_err(|e| e.to_string())
        })
    };
    let mut purged_before: u64 = 0;
    // The replayer lists the pile's files once, when the command is admitted, which
    // allocates and takes a while for a large pile; the loop starts once the first file
    // has gone, so the listing is behind it and only removals run through it.
    if counters.is_some() {
        let deadline = Instant::now() + Duration::from_secs(60);
        while purged_at(&counters)? == 0 {
            if let Some(message) = purger.as_mut().and_then(Purger::failed) {
                return Err(message);
            }
            if Instant::now() > deadline {
                return Err("the purge removed no file of the pile in 60 s; see \
                            docs/how-to/run-the-bench.md#when-it-does-not-work"
                    .to_string());
            }
            thread::sleep(Duration::from_micros(200));
        }
    }
    pin_to(options.pin.map(|pin| pin.publisher))?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while !subscription.is_connected() {
        subscription.poll(|_, _| {}, 1).map_err(|e| e.to_string())?;
        if Instant::now() > deadline {
            return Err("the subscription never connected".to_string());
        }
    }

    let warmup = options.warmup_for(spec::IPC_TERM_LENGTH);
    // The loop's two parts, as in `run_log` (ADR 0127).
    let held_from = warmup + options.messages;
    let total = held_from + options.messages;
    let epoch = tick();

    let subscriber = {
        let cpu = options.pin.map(|pin| pin.subscriber);
        let (held_window, frame) = (
            u64::from(spec::IPC_PUBLICATION_WINDOW),
            options.frame_length(),
        );
        let mut hist = Samples::with_capacity(options.messages);
        thread::Builder::new()
            .name("client-subscriber".into())
            // The subscription comes back with the histogram and is closed by the
            // publisher's thread after the counting window, as the UDP rows' is:
            // dropped on this thread's way out, it wrote `remove subscription` onto the
            // driver's command ring while the publisher was still inside the window
            // once in twenty million messages, and the driver's conductor ran
            // `drop_subscription` on its next duty cycle; that allocates, and the
            // window counted it (card 176).
            .spawn(move || -> Result<(Subscription, Samples, u64), String> {
                pin_to(cpu)?;
                let mut received: u64 = 0;
                // The first part: at the publisher's tail, each delivery timed.
                while received < held_from {
                    let delivered = subscription
                        .poll(
                            |body, _| {
                                let stamp =
                                    u64::from_le_bytes(body[..8].try_into().expect("8 bytes"));
                                if (warmup..held_from).contains(&received) {
                                    hist.record(nanos(epoch).saturating_sub(stamp));
                                }
                                received += 1;
                            },
                            FRAGMENT_LIMIT,
                        )
                        .map_err(|e| e.to_string())?;
                    if delivered == 0 {
                        std::hint::spin_loop();
                    }
                }
                // The second part: held behind the publisher, as in `run_log`.
                let mut held = Held::new(held_window, frame);
                while received < total {
                    let delivered = subscription
                        .poll(
                            |body, _| {
                                std::hint::black_box(u64::from_le_bytes(
                                    body[..8].try_into().expect("8 bytes"),
                                ));
                                received += 1;
                            },
                            FRAGMENT_LIMIT,
                        )
                        .map_err(|e| e.to_string())?;
                    held.polled(delivered);
                }
                Ok((subscription, hist, held.short_polls))
            })
            .map_err(|e| e.to_string())?
    };

    let mut at_tail = histogram();
    let mut hist = histogram();
    let mut retries: u64 = 0;
    // The retries of the message being claimed. A subscriber that has returned, or one
    // that has stopped reading, leaves the publisher back-pressured for ever; the retry is
    // bounded so the run fails with the reason instead of hanging (invariant 3).
    let mut stalled: u64 = 0;
    const STALL_CHECK: u64 = 4096;
    const STALL_LIMIT: Duration = Duration::from_secs(10);
    let mut counting: Option<Counting> = None;
    let mut start = Instant::now();
    let mut held_start = start;
    for i in 0..total {
        if i == warmup {
            purged_before = purged_at(&counters)? as u64;
            counting = Some(Counting::open());
            start = Instant::now();
        } else if i == held_from {
            held_start = Instant::now();
        }
        let stamp = nanos(epoch);
        let t0 = tick();
        loop {
            match publication.try_claim(options.body) {
                Ok(mut claim) => {
                    claim.body()[..8].copy_from_slice(&stamp.to_le_bytes());
                    claim.commit();
                    break;
                }
                Err(Offer::BackPressured | Offer::AdminAction | Offer::NotConnected) => {
                    retries += 1;
                    stalled += 1;
                    if subscriber.is_finished() {
                        return Err(subscriber_failure(subscriber.join()));
                    }
                    if stalled.is_multiple_of(STALL_CHECK)
                        && span_ns(t0, tick()) > STALL_LIMIT.as_nanos() as u64
                    {
                        return Err(format!(
                            "the publisher was back-pressured for over {} s at message {i} of \
                             {total}, so the subscriber stopped reading; see \
                             docs/how-to/run-the-bench.md",
                            STALL_LIMIT.as_secs()
                        ));
                    }
                    std::hint::spin_loop();
                }
                Err(other) => return Err(other.to_string()),
            }
        }
        stalled = 0;
        let taken = span_ns(t0, tick());
        if i >= held_from {
            hist.saturating_record(taken);
        } else if i >= warmup {
            at_tail.saturating_record(taken);
        }
    }
    let (at_tail_elapsed, elapsed) = parts_elapsed(start, held_start);
    // The counter at the loop's end, read before the window closes so that it is the
    // loop's and not the close's: files of the pile still to go mean the purge outlasted
    // the loop, exactly, where the reply's arrival would say so a duty cycle or two late.
    let purged_after = purged_at(&counters)? as u64;
    let allocations = counting.as_ref().map_or(0, Counting::close);
    let (subscription, one_way, held_polls) = match subscriber.join() {
        Ok(Ok(returned)) => returned,
        failed => return Err(subscriber_failure(failed)),
    };
    // The window is closed, so the purger may close its client; its result is the
    // purge's own, the reply that the replayer has removed the last file.
    let purged = match (purger.as_mut(), pile.as_ref()) {
        (Some(purger), Some(pile)) => {
            purger.finish()?;
            Some(Purged {
                during: purged_after.saturating_sub(purged_before),
                pile: pile.segments,
                outlasted: purged_after < pile.segments,
            })
        }
        _ => None,
    };
    if let Some(recording) = recording {
        // The recorder's lag is bounded by the window; it reaches the publisher within
        // a window's worth of writing, or the run says so.
        let end = publication.position().map_err(|e| e.to_string())?;
        let deadline = Instant::now() + Duration::from_secs(30);
        while recording.position() < end {
            if Instant::now() > deadline {
                return Err(format!(
                    "the recorder stopped at {} of {end} bytes: a byte lost, or a disk that \
                     fell behind by over 30 s; see docs/how-to/record-a-stream.md",
                    recording.position()
                ));
            }
            std::hint::spin_loop();
        }
        client
            .stop_recording(recording.recording_id())
            .map_err(|e| e.to_string())?;
    }
    subscription.close().map_err(|e| e.to_string())?;
    publication.close().map_err(|e| e.to_string())?;
    client.close().map_err(|e| e.to_string())?;
    driver.close().map_err(|e| e.to_string())?;
    // Every driver thread is joined, so every hook is ordered before these loads.
    pins.check(DriverThread::Conductor)?;
    pins.check(DriverThread::Recorder)?;
    pins.check(DriverThread::Replayer)?;
    // The one-way histogram is made last, as in `run_log`.
    let one_way = one_way.histogram()?;
    Ok(LogRun {
        claim_commit: summarize(&hist, elapsed),
        one_way: summarize(&one_way, at_tail_elapsed),
        claim_at_tail: Some(summarize(&at_tail, at_tail_elapsed)),
        held_polls: Some(held_polls),
        retries,
        allocations,
        producer_position_loads: None,
        purged,
    })
}

fn bench_ffi(options: &Options) -> Result<LogRun, String> {
    with_bench_dir("ffi", |dir| run_ffi(options, dir))
}

/// The client rows through the C ABI (ADR 0051): the same driver, client, subscription
/// and publication as `run_client`'s, reached through `cavalry-ffi`'s `extern "C"`
/// functions in this binary, behind its `harness` module's safe methods, since this
/// crate may hold no `unsafe`. The stamp crosses the ABI in the claimed body, and the
/// subscriber's C fragment handler hands it back. The driver's
/// threads, the pins, the warm-up, the counting window and the stall bound are the
/// client rows', so the two sets of rows differ by the boundary alone.
fn run_ffi(options: &Options, dir: &std::path::Path) -> Result<LogRun, String> {
    let housekeeping = options.housekeeping;
    let conductor_cpu = options.pin.map(|pin| pin.conductor);
    let pins = Arc::new(DriverPins::new());
    let on_thread_start: ThreadStart = {
        let pins = Arc::clone(&pins);
        Arc::new(move |thread| {
            let cpu = match thread {
                DriverThread::Conductor => conductor_cpu,
                DriverThread::Recorder
                | DriverThread::Replayer
                | DriverThread::Sender
                | DriverThread::Receiver => housekeeping,
            };
            if pin_to(cpu).is_err() {
                pins.slot(thread)
                    .store(cpu.map_or(0, |cpu| cpu + 1), Ordering::Release);
            }
        })
    };
    pin_to(housekeeping)?;
    let driver =
        Driver::start_with_threads(dir, dir.join("log"), IdleStrategy::Backoff, on_thread_start)
            .map_err(|e| e.to_string())?;
    let mut client = harness::Client::connect(dir)?;
    let mut subscription = client.add_subscription("cavalry:ipc", STREAM_ID)?;
    pins.check(DriverThread::Conductor)?;
    let mut publication = client.add_publication("cavalry:ipc", STREAM_ID)?;
    pin_to(options.pin.map(|pin| pin.publisher))?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while !subscription.is_connected() {
        subscription.poll(&mut |_| {}, 1)?;
        if Instant::now() > deadline {
            return Err("the subscription never connected".to_string());
        }
    }

    let warmup = options.warmup_for(spec::IPC_TERM_LENGTH);
    // The loop's two parts, as in `run_log` (ADR 0127).
    let held_from = warmup + options.messages;
    let total = held_from + options.messages;
    let epoch = tick();

    let subscriber = {
        let cpu = options.pin.map(|pin| pin.subscriber);
        let (held_window, frame) = (
            u64::from(spec::IPC_PUBLICATION_WINDOW),
            options.frame_length(),
        );
        let mut hist = Samples::with_capacity(options.messages);
        thread::Builder::new()
            .name("ffi-subscriber".into())
            .spawn(
                move || -> Result<(harness::Subscription, Samples, u64), String> {
                    pin_to(cpu)?;
                    let mut received: u64 = 0;
                    // The first part: at the publisher's tail, each delivery timed.
                    while received < held_from {
                        let delivered = subscription.poll(
                            &mut |body| {
                                let stamp =
                                    u64::from_le_bytes(body[..8].try_into().expect("8 bytes"));
                                if (warmup..held_from).contains(&received) {
                                    hist.record(nanos(epoch).saturating_sub(stamp));
                                }
                                received += 1;
                            },
                            FRAGMENT_LIMIT,
                        )?;
                        if delivered == 0 {
                            std::hint::spin_loop();
                        }
                    }
                    // The second part: held behind the publisher, as in `run_log`.
                    let mut held = Held::new(held_window, frame);
                    while received < total {
                        let delivered = subscription.poll(
                            &mut |body| {
                                std::hint::black_box(u64::from_le_bytes(
                                    body[..8].try_into().expect("8 bytes"),
                                ));
                                received += 1;
                            },
                            FRAGMENT_LIMIT,
                        )?;
                        held.polled(delivered);
                    }
                    Ok((subscription, hist, held.short_polls))
                },
            )
            .map_err(|e| e.to_string())?
    };

    let mut at_tail = histogram();
    let mut hist = histogram();
    let mut retries: u64 = 0;
    let mut stalled: u64 = 0;
    const STALL_CHECK: u64 = 4096;
    const STALL_LIMIT: Duration = Duration::from_secs(10);
    let mut counting: Option<Counting> = None;
    let mut start = Instant::now();
    let mut held_start = start;
    for i in 0..total {
        if i == warmup {
            counting = Some(Counting::open());
            start = Instant::now();
        } else if i == held_from {
            held_start = Instant::now();
        }
        let stamp = nanos(epoch);
        let t0 = tick();
        loop {
            let position = publication.claim_commit(options.body, stamp);
            if position >= 0 {
                break;
            }
            match position {
                cavalry_ffi::CAVALRY_PUBLICATION_BACK_PRESSURED
                | cavalry_ffi::CAVALRY_PUBLICATION_ADMIN_ACTION
                | cavalry_ffi::CAVALRY_PUBLICATION_NOT_CONNECTED => {
                    retries += 1;
                    stalled += 1;
                    if subscriber.is_finished() {
                        return Err(subscriber_failure(subscriber.join()));
                    }
                    if stalled.is_multiple_of(STALL_CHECK)
                        && span_ns(t0, tick()) > STALL_LIMIT.as_nanos() as u64
                    {
                        return Err(format!(
                            "the publisher was back-pressured for over {} s at message {i} of \
                             {total}, so the subscriber stopped reading; see \
                             docs/how-to/run-the-bench.md",
                            STALL_LIMIT.as_secs()
                        ));
                    }
                    std::hint::spin_loop();
                }
                other => return Err(harness::refusal(other)),
            }
        }
        stalled = 0;
        let taken = span_ns(t0, tick());
        if i >= held_from {
            hist.saturating_record(taken);
        } else if i >= warmup {
            at_tail.saturating_record(taken);
        }
    }
    let (at_tail_elapsed, elapsed) = parts_elapsed(start, held_start);
    let allocations = counting.as_ref().map_or(0, Counting::close);
    let (subscription, one_way, held_polls) = match subscriber.join() {
        Ok(Ok(returned)) => returned,
        failed => return Err(subscriber_failure(failed)),
    };
    // The subscription is handed back and closed after the window, as the client rows'
    // is (card 176): its close is the conductor's work, not the window's.
    publication.close()?;
    subscription.close()?;
    client.close()?;
    driver.close().map_err(|e| e.to_string())?;
    pins.check(DriverThread::Conductor)?;
    pins.check(DriverThread::Recorder)?;
    pins.check(DriverThread::Replayer)?;
    // The one-way histogram is made last, as in `run_log`.
    let one_way = one_way.histogram()?;
    Ok(LogRun {
        claim_commit: summarize(&hist, elapsed),
        one_way: summarize(&one_way, at_tail_elapsed),
        claim_at_tail: Some(summarize(&at_tail, at_tail_elapsed)),
        held_polls: Some(held_polls),
        retries,
        allocations,
        producer_position_loads: None,
        purged: None,
    })
}

/// Why the client subscriber thread ended before the publisher was done: its own error,
/// or its panic.
fn subscriber_failure<T>(joined: thread::Result<Result<T, String>>) -> String {
    match joined {
        Ok(Err(message)) => format!("the client subscriber failed: {message}"),
        Ok(Ok(_)) => "the client subscriber returned before the publisher was done".to_string(),
        Err(_) => "the client subscriber thread panicked".to_string(),
    }
}

/// `N` loopback ports that no socket holds at the moment they are read, no two of them
/// the same: every socket is bound before any is released, so the system cannot give
/// one port twice. Rows that need several ports that must differ, a control address
/// and its destinations, take them in one call. A port bound, read and released, and
/// then another the same way, can be the same port again, since nothing held the first
/// (work item 461).
fn free_ports<const N: usize>() -> Result<[u16; N], String> {
    let error = |e: std::io::Error| format!("finding a free loopback port: {e}");
    let mut sockets = Vec::with_capacity(N);
    for _ in 0..N {
        sockets.push(UdpSocket::bind("127.0.0.1:0").map_err(error)?);
    }
    let mut ports = [0u16; N];
    for (port, socket) in ports.iter_mut().zip(&sockets) {
        *port = socket.local_addr().map_err(error)?.port();
    }
    Ok(ports)
}

/// One such port: the UDP rows' channel is `cavalry:udp?endpoint=127.0.0.1:<port>`.
fn free_port() -> Result<u16, String> {
    free_ports::<1>().map(|[port]| port)
}

/// The wall clock in nanoseconds since the Unix epoch, chrony's on the bench hosts: the
/// one-way row's stamp, read on this host before the message goes and on the peer as it
/// arrives (ADR 0044). A `clock_gettime` through the vDSO, with the tail ADR 0028 names,
/// which the round trip, stamped by the harness's clock, does not carry.
fn realtime_nanos() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos() as u64)
}

/// The driver's idle strategy for the UDP rows and the link rows: busy-spin under
/// `--pin`, where the sender and the receiver each have a core and the conductor a
/// housekeeping CPU, which is what `doctor` recommends on isolated cores; backoff
/// otherwise, where five spinning driver and harness threads on a laptop's or a shared
/// runner's cores would starve each other. The client rows keep backoff with the
/// conductor pinned, as their baselines were recorded (ADR 0044).
fn driver_idle(options: &Options) -> IdleStrategy {
    if options.pin.is_some() {
        IdleStrategy::BusySpin
    } else {
        IdleStrategy::Backoff
    }
}

/// The hook that places the driver's threads for the UDP rows and the link rows: under
/// `--pin` the sender on the third CPU, the receiver on the fourth, and the conductor
/// with the recorder and the replayer on the housekeeping CPU, as the recorder runs for
/// the recorded rows (ADR 0039, ADR 0044). A pin a thread could not take is reported
/// through `pins`, as `run_client` does.
fn udp_thread_start(options: &Options, pins: &Arc<DriverPins>) -> ThreadStart {
    let housekeeping = options.housekeeping;
    let sender_cpu = options.pin.map(|pin| pin.conductor);
    let receiver_cpu = options.pin.and_then(|pin| pin.receiver);
    let pins = Arc::clone(pins);
    Arc::new(move |thread| {
        let cpu = match thread {
            DriverThread::Sender => sender_cpu,
            DriverThread::Receiver => receiver_cpu,
            DriverThread::Conductor | DriverThread::Recorder | DriverThread::Replayer => {
                housekeeping
            }
        };
        if pin_to(cpu).is_err() {
            pins.slot(thread)
                .store(cpu.map_or(0, |cpu| cpu + 1), Ordering::Release);
        }
    })
}

/// A driver, a client, a publication and a subscription for a `cavalry:udp` row, with
/// the pins its driver threads reported.
struct UdpStream {
    driver: Driver,
    client: Cavalry,
    publication: Publication,
    subscription: Subscription,
    pins: Arc<DriverPins>,
}

/// A driver and a client in `dir`, a subscription on `subscribe` and a publication on
/// `publish`, connected both ways within `timeout`: the publication once a receiver on
/// `publish`'s endpoint has answered its setup frame, the subscription once a setup frame
/// has reached `subscribe`'s endpoint and made its image. On the loopback both are this
/// driver's; over the link the other end is the peer's, and the two wait for each other.
/// This thread is on the housekeeping CPU while the driver and the client spawn, so
/// their threads inherit it, and on the publisher's CPU when this returns.
fn udp_stream(
    options: &Options,
    dir: &std::path::Path,
    subscribe: &str,
    publish: &str,
    timeout: Duration,
) -> Result<UdpStream, String> {
    let pins = Arc::new(DriverPins::new());
    let on_thread_start = udp_thread_start(options, &pins);
    pin_to(options.housekeeping)?;
    let driver =
        Driver::start_with_threads(dir, dir.join("log"), driver_idle(options), on_thread_start)
            .map_err(|e| e.to_string())?;
    let mut client = Cavalry::connect_to(dir).map_err(|e| e.to_string())?;
    let mut subscription = client
        .add_subscription(subscribe, STREAM_ID)
        .map_err(|e| e.to_string())?;
    // The driver's conductor has answered, so its hook has run.
    pins.check(DriverThread::Conductor)?;
    let publication = client
        .add_publication(publish, STREAM_ID)
        .map_err(|e| e.to_string())?;
    pin_to(options.pin.map(|pin| pin.publisher))?;
    // A poll with a fragment limit of 0 applies the subscription's events, the image
    // joining among them, and delivers nothing: the other end of the link may start
    // publishing the moment its own publication connects, which is before this end
    // sees its publication connected, and a message delivered here would be lost to
    // the echo.
    let deadline = Instant::now() + timeout;
    while !(publication.is_connected() && subscription.is_connected()) {
        subscription.poll(|_, _| {}, 0).map_err(|e| e.to_string())?;
        if Instant::now() > deadline {
            return Err(format!(
                "the stream did not connect in {} s: the publication on {publish} is {}, the \
                 subscription on {subscribe} {}; a setup frame goes every 100 ms, so a receiver \
                 on the publication's endpoint whose subscription wants the stream answers within \
                 one, and the subscription's image comes with the first setup frame on its \
                 endpoint (docs/how-to/run-the-bench.md#when-it-does-not-work)",
                timeout.as_secs(),
                if publication.is_connected() {
                    "connected"
                } else {
                    "not connected"
                },
                if subscription.is_connected() {
                    "has its image"
                } else {
                    "has no image"
                }
            ));
        }
        std::thread::sleep(Duration::from_micros(100));
    }
    // The receiver answered a setup frame the sender sent, so both hooks have run.
    pins.check(DriverThread::Sender)?;
    pins.check(DriverThread::Receiver)?;
    Ok(UdpStream {
        driver,
        client,
        publication,
        subscription,
        pins,
    })
}

/// Closes a stream's four handles in order, the publication first, so that the stream's
/// end goes out, and reads every driver thread's pin, ordered by the driver's join. With
/// `linger`, waits after the publication's close until its linger has ended, with the
/// subscription and its receive endpoint still open: a closed publication lingers with
/// heartbeats carrying end of stream until a status message with the flag answers or
/// the linger passes, and a driver closed before its first heartbeat went, within the
/// heartbeat interval of the close, would leave the peer's image to time out after 10 s
/// instead of ending (`spec/udp.md`, "The sender"); the receive endpoint stays open so
/// that the peer's own end of stream, which it sends once its image has ended, is
/// answered the same way and its linger ends early too. The loopback rows skip the
/// wait: their own subscription goes with the publication, and nothing answers.
fn close_stream(
    dir: &std::path::Path,
    publication: Publication,
    subscription: Subscription,
    client: Cavalry,
    driver: Driver,
    pins: &DriverPins,
    linger: bool,
) -> Result<(), String> {
    publication.close().map_err(|e| e.to_string())?;
    if linger {
        wait_publications_lingered(dir)?;
    }
    subscription.close().map_err(|e| e.to_string())?;
    client.close().map_err(|e| e.to_string())?;
    driver.close().map_err(|e| e.to_string())?;
    for thread in [
        DriverThread::Conductor,
        DriverThread::Recorder,
        DriverThread::Replayer,
        DriverThread::Sender,
        DriverThread::Receiver,
    ] {
        pins.check(thread)?;
    }
    Ok(())
}

/// The margin past the publication linger that [`wait_publications_lingered`] allows
/// the driver to remove the publication and release its endpoint: a few conductor duty
/// cycles, each at most a millisecond under backoff, and the counter reuse timeout.
const LINGER_MARGIN: Duration = Duration::from_secs(3);

/// Waits until no send endpoint of the driver in `dir` carries a publication, reading
/// `channel.publications` of every endpoint from the counters file as `doctor` does: the
/// count falls when a closed publication's linger has ended, which a status message
/// with the end-of-stream flag ends early and the linger timeout ends otherwise
/// (`spec/udp.md`, "The sender"). A receive endpoint's count is 0. After the linger and
/// [`LINGER_MARGIN`] a publication still carried is an error.
fn wait_publications_lingered(dir: &std::path::Path) -> Result<(), String> {
    let reader = CountersReader::open(dir).map_err(|e| e.to_string())?;
    let deadline = Instant::now() + spec::PUBLICATION_LINGER + LINGER_MARGIN;
    loop {
        let carried = (0..reader.capacity()).any(|id| {
            reader
                .record(id)
                .ok()
                .flatten()
                .is_some_and(|fields| fields.type_id() == CHANNEL_PUBLICATIONS.0)
                && reader.read_acquire(id).is_ok_and(|count| count > 0)
        });
        if !carried {
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err(format!(
                "a send endpoint still carried a publication {} s past the publication linger: \
                 the driver did not remove the closed publication when its linger ended; see \
                 docs/how-to/run-the-bench.md#when-it-does-not-work",
                LINGER_MARGIN.as_secs()
            ));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Runs `benchmark` with a directory of its own under the bench directory, named by the
/// process and `suffix`, made empty before and removed after, whatever the outcome.
fn with_bench_dir<T>(
    suffix: &str,
    benchmark: impl FnOnce(&std::path::Path) -> Result<T, String>,
) -> Result<T, String> {
    let dir = bench_dir().join(format!("{BENCH_DIR_PREFIX}{}-{suffix}", std::process::id()));
    // The client rows alone keep the driver's log directory beside the bench
    // directory, as `dir.with_extension("log")`, so that goes too; the other rows with
    // a driver keep theirs under it, as `dir.join("log")`, which goes with `dir`.
    let log_dir = dir.with_extension("log");
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&log_dir);
    std::fs::create_dir_all(&dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    let result = benchmark(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&log_dir);
    result
}

/// What every directory the harness makes under the bench directory begins with; the
/// process's id and a hyphen follow, then the row's name, `.log` or `.probe` after it
/// for the two directories a row keeps beside its own.
const BENCH_DIR_PREFIX: &str = "cavalry-bench-";

/// What a sweep found under the bench directory.
#[derive(Debug, Default, PartialEq, Eq)]
struct Swept {
    /// This user's entries of processes that no longer run, removed.
    removed: usize,
    /// Another user's entries of such processes, left untouched.
    others: usize,
    /// This user's entries of such processes that could not be removed.
    failed: usize,
    /// The first of those, with the error.
    first_failure: Option<String>,
    /// Entries named for other processes that the sweep could not judge and so did
    /// not touch, and why it could not: [`UNTOLD_PROCESSES`] or [`UNTOLD_USER`].
    untold: usize,
    /// See `untold`.
    untold_why: &'static str,
}

/// Why nothing was judged: no way to ask for a process finds this one.
const UNTOLD_PROCESSES: &str = "which of them have ended cannot be told here, with no /proc and no `ps -p` that finds this process";

/// Why nothing was judged: the user this process runs as could not be read.
const UNTOLD_USER: &str =
    "this process's user could not be read, so its entries cannot be told from another user's";

/// The process id in an entry's name under the bench directory, `None` for a name
/// the harness did not give: another prefix, or anything but the id as the harness
/// writes it where the id goes, so not `+77` and not `077`.
fn bench_dir_owner(name: &str) -> Option<u32> {
    let (field, _row) = name.strip_prefix(BENCH_DIR_PREFIX)?.split_once('-')?;
    let pid: u32 = field.parse().ok()?;
    (pid > 0 && pid.to_string() == field).then_some(pid)
}

/// How this process tells a running process from one that has ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Processes {
    /// Linux: `/proc/<pid>` is a directory while a process, or a thread, has the id.
    Proc,
    /// Elsewhere: `ps -p <pid>` exits 0 while one has.
    Ps,
    /// Neither finds this process itself, a `/proc` that is not mounted and a `ps`
    /// that is missing or refused, so no process is known to have ended.
    Unknown,
}

impl Processes {
    /// The way that finds this process, which is the proof that it answers at all:
    /// a `ps` that fails for every id must not read as every process having ended.
    fn detect() -> Self {
        let me = std::process::id();
        if std::path::Path::new("/proc").join(me.to_string()).is_dir() {
            Self::Proc
        } else if ps_finds(me) {
            Self::Ps
        } else {
            Self::Unknown
        }
    }

    /// Whether a process with this id runs now, whoever's it is, as this process sees
    /// processes: one in another PID namespace is not seen. An id whose process ended
    /// may have been given to another; its entries then wait for a later sweep.
    fn runs(self, pid: u32) -> bool {
        match self {
            Self::Proc => std::path::Path::new("/proc").join(pid.to_string()).is_dir(),
            Self::Ps => ps_finds(pid),
            Self::Unknown => true,
        }
    }

    /// The user that owns what this process creates, asked the same way and without
    /// a write, since a bench directory that is full is when the sweep matters most:
    /// the file-system user on the `Uid:` line of `/proc/self/status`, or what
    /// `ps -o uid=` prints for this process. Not the owner of `/proc/<pid>`, which is
    /// root for a process that may not be dumped. The standard library has no call
    /// for it. `None` where it cannot be read.
    fn user(self) -> Option<u32> {
        match self {
            Self::Proc => status_user(&std::fs::read_to_string("/proc/self/status").ok()?),
            Self::Ps => std::process::Command::new("ps")
                .args(["-o", "uid=", "-p", &std::process::id().to_string()])
                .stdin(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .output()
                .ok()
                .filter(|output| output.status.success())
                .and_then(|output| String::from_utf8(output.stdout).ok())
                .and_then(|uid| uid.trim().parse().ok()),
            Self::Unknown => None,
        }
    }
}

/// The file-system user of `/proc/<pid>/status`: the fourth number of its `Uid:`
/// line, after the real, the effective and the saved one.
fn status_user(status: &str) -> Option<u32> {
    status
        .lines()
        .find_map(|line| line.strip_prefix("Uid:"))?
        .split_whitespace()
        .nth(3)?
        .parse()
        .ok()
}

/// Whether `ps -p` finds a process with this id.
fn ps_finds(pid: u32) -> bool {
    std::process::Command::new("ps")
        .args(["-p", &pid.to_string()])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// The user that owns an entry, itself and not what a link names; `None` for an
/// entry that is no longer there, and where the platform has no such user.
fn owning_user(path: &std::path::Path) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        std::fs::symlink_metadata(path).map(|meta| meta.uid()).ok()
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

/// A name under `dir` that nothing has, for an entry this process takes before it
/// removes it: this process's own id, so that no other sweep reads it as a dead
/// process's while this one runs. An earlier process with the same id may have left
/// one it could not remove, so the names in use are passed over.
fn taken_name(dir: &std::path::Path) -> Option<PathBuf> {
    (0..SWEPT_NAMES)
        .map(|n| {
            dir.join(format!(
                "{BENCH_DIR_PREFIX}{}-swept-{n}",
                std::process::id()
            ))
        })
        .find(|name| std::fs::symlink_metadata(name).is_err())
}

/// The names [`taken_name`] tries. One is in use only while its entry is being
/// removed, or for good when it would not go, so this many is that many failures.
const SWEPT_NAMES: usize = 4_096;

/// How long the answer that a process has ended is taken to hold. Removing what a
/// process left can take seconds, in which its id can be given out anew, so the
/// answer is asked for again once it is this old; within it, the entries of one
/// process cost one question, which is a `ps` each where there is no `/proc`.
const ENDED_HOLDS: Duration = Duration::from_millis(50);

/// Removes what this user's bench processes that no longer run left under `dir`. A
/// row removes its directory when it ends, passed or failed ([`with_bench_dir`]); a
/// process killed before then, a job cancelled by a newer push or stopped at its
/// timeout, leaves it, and on `/dev/shm` what it leaves is memory until something
/// removes it (card 251). So every harness removes, before its first row, each entry
/// named for a process for which `runs` answers no and `mine` answers yes.
///
/// - An entry of a running process is not touched: the udp pair's two ends, and a
///   run by hand beside a job, each keep theirs. A process found running is asked
///   for once; one found ended is asked for again when the answer is older than
///   [`ENDED_HOLDS`]. What is left is the moment between that answer and the rename
///   below, in which the id would have to be given to a new bench process that
///   makes a directory of the same name: the system's whole range of ids apart.
/// - Another user's entry is counted and not touched, so none is left half removed,
///   and a process this user cannot see, another's under `hidepid`, loses nothing.
///   `mine` answers `None` for an entry that is gone, which is then nobody's count.
/// - A name the harness did not give is not read.
/// - An entry is renamed under this process's own name before it is removed, in one
///   step. Once it is, a process that starts with the dead one's id and makes the
///   same directory while the files go does not lose its own, and of two sweeps
///   started together one takes an entry and the other finds it gone and counts
///   nothing. What cannot be removed stays under that name and is the next run's to
///   try, once this process has ended.
///
/// The work has the directory's entries as its bound.
fn sweep_dead(
    dir: &std::path::Path,
    mine: impl Fn(&std::path::Path) -> Option<bool>,
    runs: impl Fn(u32) -> bool,
) -> Swept {
    let mut swept = Swept::default();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return swept;
    };
    let mut running: Vec<u32> = Vec::new();
    let mut ended: Option<(u32, Instant)> = None;
    for entry in entries.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(bench_dir_owner) else {
            continue;
        };
        if running.contains(&pid) {
            continue;
        }
        let held = ended.is_some_and(|(id, asked)| id == pid && asked.elapsed() < ENDED_HOLDS);
        if !held {
            if runs(pid) {
                running.push(pid);
                continue;
            }
            ended = Some((pid, Instant::now()));
        }
        let path = entry.path();
        match mine(&path) {
            Some(true) => {}
            Some(false) => {
                swept.others += 1;
                continue;
            }
            // Gone since the directory was read: another sweep's, and its to count.
            None => continue,
        }
        let mut fail = |left: &std::path::Path, error: String| {
            swept.failed += 1;
            swept
                .first_failure
                .get_or_insert_with(|| format!("{}: {error}", left.display()));
        };
        let Some(taken) = taken_name(dir) else {
            fail(
                &path,
                format!("no free name of {SWEPT_NAMES} to take it under"),
            );
            continue;
        };
        match std::fs::rename(&path, &taken) {
            Ok(()) => {}
            // Another sweep that started with this one took it first: its to count.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                fail(&path, error.to_string());
                continue;
            }
        }
        let gone = if taken.is_dir() {
            std::fs::remove_dir_all(&taken)
        } else {
            std::fs::remove_file(&taken)
        };
        match gone {
            Ok(()) => swept.removed += 1,
            Err(error) => fail(&taken, error.to_string()),
        }
    }
    swept
}

/// The sweep the harness runs before its first row: this user's entries of processes
/// that have ended, under the bench directory. Where the state of a process or this
/// process's user cannot be told, nothing is touched and the entries named for other
/// processes are counted, so that the line says they are there and why they stay.
fn sweep_bench_dir(dir: &std::path::Path) -> Swept {
    sweep_as(dir, Processes::detect())
}

/// [`sweep_bench_dir`] with the way to ask for a process given.
fn sweep_as(dir: &std::path::Path, processes: Processes) -> Swept {
    let untold = |why| Swept {
        untold: others_entries(dir),
        untold_why: why,
        ..Swept::default()
    };
    if processes == Processes::Unknown {
        return untold(UNTOLD_PROCESSES);
    }
    let Some(user) = processes.user() else {
        return untold(UNTOLD_USER);
    };
    sweep_dead(
        dir,
        |path| owning_user(path).map(|owner| owner == user),
        |pid| processes.runs(pid),
    )
}

/// How many entries under `dir` are named for a bench process other than this one.
fn others_entries(dir: &std::path::Path) -> usize {
    std::fs::read_dir(dir).map_or(0, |entries| {
        entries
            .flatten()
            .filter_map(|entry| entry.file_name().to_str().and_then(bench_dir_owner))
            .filter(|pid| *pid != std::process::id())
            .count()
    })
}

/// "1 entry" or "N entries".
fn entries(count: usize) -> String {
    if count == 1 {
        "1 entry".to_string()
    } else {
        format!("{count} entries")
    }
}

/// The sweep's line, when it found anything: what went, what is another user's, what
/// would not go, and what it could not judge.
fn swept_line(swept: &Swept, dir: &std::path::Path) -> Option<String> {
    let mut parts = Vec::new();
    if swept.removed > 0 {
        parts.push(format!(
            "removed {} under {} that bench processes no longer running left",
            entries(swept.removed),
            dir.display()
        ));
    }
    if swept.others > 0 {
        parts.push(format!(
            "{} under {} that such processes left belong to another user and were not \
             touched: a bench run as that user removes them",
            entries(swept.others),
            dir.display()
        ));
    }
    if let Some(first) = swept.first_failure.as_ref() {
        parts.push(format!(
            "{} that such processes left could not be removed, the first: {first}",
            entries(swept.failed)
        ));
    }
    if swept.untold > 0 {
        parts.push(format!(
            "{} under {} are named for other bench processes and none was removed: {}",
            entries(swept.untold),
            dir.display(),
            swept.untold_why
        ));
    }
    if parts.is_empty() {
        return None;
    }
    Some(format!(
        "cavalry-bench: {} (docs/how-to/run-the-bench.md#when-it-does-not-work)",
        parts.join("; ")
    ))
}

/// What a run with one message in flight produced on the publisher's side.
struct Published {
    claim_commit: Histogram<u64>,
    elapsed: Duration,
    retries: u64,
    allocations: usize,
}

/// One run of a stream with one message in flight: its warm-up and its length, the
/// body, the clock reading its stamps count from, whether it crosses the link, and what
/// a message that does not reach the subscriber means on its path, for the stall's error.
#[derive(Clone, Copy)]
struct Run {
    warmup: u64,
    total: u64,
    body: usize,
    epoch: u64,
    link: bool,
    stall: &'static str,
}

/// One run with one message in flight: this thread, the publisher, claims message i
/// once `received` says the subscriber's handler has had message i − 1, stamps it and
/// commits it, timing the claim and the commit for the claim row; the subscriber thread
/// times the rest. The first eight bytes of the body carry the harness's clock and, over
/// the link, the next eight the wall clock, for the peer to answer beside. A subscriber
/// that returned, or a message that does not come back for ten seconds, fails the run
/// with the reason instead of hanging (invariant 3).
fn publish_one_in_flight<T>(
    publication: &mut Publication,
    received: &AtomicU64,
    subscriber: &JoinHandle<T>,
    run: Run,
) -> Result<Published, String> {
    let Run {
        warmup,
        total,
        body,
        epoch,
        link,
        stall,
    } = run;
    const STALL_CHECK: u64 = 4096;
    const STALL_LIMIT: Duration = Duration::from_secs(10);
    let mut hist = histogram();
    let mut retries: u64 = 0;
    let mut counting: Option<Counting> = None;
    let mut start = Instant::now();
    for i in 0..total {
        if i == warmup {
            counting = Some(Counting::open());
            start = Instant::now();
        }
        // One in flight: the last message has reached the subscriber's handler.
        let waited = tick();
        let mut spins: u64 = 0;
        while received.load(Ordering::Acquire) < i {
            spins += 1;
            if spins.is_multiple_of(STALL_CHECK) {
                if subscriber.is_finished() {
                    return Err("the subscriber returned before the publisher was done".to_string());
                }
                if span_ns(waited, tick()) > STALL_LIMIT.as_nanos() as u64 {
                    return Err(format!(
                        "message {} of {total} did not reach the subscriber in {} s: {stall}; \
                         see docs/how-to/run-the-bench.md#when-it-does-not-work",
                        i.saturating_sub(1),
                        STALL_LIMIT.as_secs(),
                    ));
                }
            }
            std::hint::spin_loop();
        }
        let wall = if link { realtime_nanos() } else { 0 };
        let stamp = nanos(epoch);
        let t0 = tick();
        let mut stalled: u64 = 0;
        loop {
            match publication.try_claim(body) {
                Ok(mut claim) => {
                    let out = claim.body();
                    out[..8].copy_from_slice(&stamp.to_le_bytes());
                    if link {
                        out[8..16].copy_from_slice(&wall.to_le_bytes());
                    }
                    claim.commit();
                    break;
                }
                Err(Offer::BackPressured | Offer::AdminAction | Offer::NotConnected) => {
                    retries += 1;
                    stalled += 1;
                    if stalled.is_multiple_of(STALL_CHECK)
                        && span_ns(t0, tick()) > STALL_LIMIT.as_nanos() as u64
                    {
                        return Err(format!(
                            "the publisher was refused for over {} s at message {i} of {total} \
                             with one message in flight: the publication lost its connection; \
                             see docs/how-to/run-the-bench.md#when-it-does-not-work",
                            STALL_LIMIT.as_secs()
                        ));
                    }
                    std::hint::spin_loop();
                }
                Err(other) => return Err(other.to_string()),
            }
        }
        if i >= warmup {
            hist.saturating_record(span_ns(t0, tick()));
        }
    }
    let elapsed = start.elapsed();
    let allocations = counting.as_ref().map_or(0, Counting::close);
    Ok(Published {
        claim_commit: hist,
        elapsed,
        retries,
        allocations,
    })
}

/// What a subscriber thread hands back: its subscription, for the next run, the
/// histogram of the row it timed from the harness's stamp, the one-way row's over the
/// link, and how many one-way samples read below zero. A tuple and not a `Vec`: the
/// thread returns as soon as it has handled the last message, when the publisher's
/// counting region can still be open, so nothing on its way out may allocate.
type Received = Result<(Subscription, Samples, Option<Samples>, u64), String>;

/// The subscriber of a run with one message in flight, on its own thread: polls until
/// `total` messages have come, times each from the harness's stamp in its first eight
/// bytes, the one-way row on the loopback and the round trip over the link, and over the
/// link times the peer's wall-clock stamp against this host's, the one-way row; then
/// tells the publisher through `received` that the message has been handled. A one-way
/// sample below zero, the peer's clock behind this host's by more than the path, is
/// recorded as 0 and counted, so that the row is read beside the offset chrony gives.
fn spawn_subscriber(
    name: &'static str,
    cpu: Option<usize>,
    mut subscription: Subscription,
    received: Arc<AtomicU64>,
    run: Run,
) -> Result<JoinHandle<Received>, String> {
    let Run {
        warmup,
        total,
        epoch,
        link,
        ..
    } = run;
    let mut first = Samples::with_capacity(total - warmup);
    let mut second = link.then(|| Samples::with_capacity(total - warmup));
    thread::Builder::new()
        .name(name.into())
        .spawn(move || -> Received {
            pin_to(cpu)?;
            let mut below_zero: u64 = 0;
            let mut count: u64 = 0;
            while count < total {
                let delivered = subscription
                    .poll(
                        |body, _| {
                            let stamp = u64::from_le_bytes(body[..8].try_into().expect("8 bytes"));
                            if count >= warmup {
                                first.record(nanos(epoch).saturating_sub(stamp));
                                if let Some(second) = second.as_mut() {
                                    let sent = u64::from_le_bytes(
                                        body[8..16].try_into().expect("8 bytes"),
                                    );
                                    let peer = u64::from_le_bytes(
                                        body[16..24].try_into().expect("8 bytes"),
                                    );
                                    match peer.checked_sub(sent) {
                                        Some(one_way) => second.record(one_way),
                                        None => {
                                            second.record(0);
                                            below_zero += 1;
                                        }
                                    }
                                }
                            }
                            count += 1;
                            received.store(count, Ordering::Release);
                        },
                        1024,
                    )
                    .map_err(|e| e.to_string())?;
                if delivered == 0 {
                    std::hint::spin_loop();
                }
            }
            Ok((subscription, first, second, below_zero))
        })
        .map_err(|e| e.to_string())
}

/// The UDP rows: the client rows' path over `cavalry:udp` on the loopback, a
/// publication and a subscription on one port through a real driver in this process,
/// every message through the driver's sender and receiver, the publisher on this thread
/// and the subscriber on its own, one message in flight at a time: the publisher claims
/// the next once the subscriber's handler has had the last, so that a sample is the
/// path's latency and not the depth of the sender's window, which a publisher that runs
/// ahead fills, a publication window of 8 MiB a message then waits in for tens of
/// milliseconds (ADR 0044). Under `--pin` the sender has the third CPU and the receiver
/// the fourth, and the driver's conductor runs with the housekeeping threads, since a
/// bench host has four isolated cores; the driver's threads busy-spin when each has a
/// core and back off otherwise. The rows run a tenth of `--messages` ([`UDP_SHARE`])
/// after [`UDP_WARMUP`] messages.
fn bench_udp(options: &Options) -> Result<LogRun, String> {
    with_bench_dir("udp", |dir| run_udp(options, dir))
}

/// The multi-destination cast rows, `claim_commit_<body>_udp_mdc` and
/// `one_way_<body>_udp_mdc` (ADR 0052, feature 1; ADR 0053): the UDP rows' path over
/// a control channel, `cavalry:udp?control=<host>:<port>|control-mode=manual|fc=min`,
/// whose sender sends every datagram to two destinations, one message in flight,
/// measured at the first destination, a subscription of this driver on a port of this
/// host. In the loopback pass the second destination is a subscription of this driver
/// too, drained on a thread of its own, on the housekeeping CPU under `--pin`, so that
/// `fc=min` paces the sender by the slower of two readers that both keep up; in the link
/// pass it is the peer's endpoint across the cable, where the peer's `--echo` reads the
/// stream as its second image and echoes none of it. Reported and never gated: every
/// isolated core of both bench hosts is taken (ADR 0044), and the row joins the gate
/// with the host change that gives it cores (ADR 0052's Revisit).
fn bench_udp_mdc(options: &Options) -> Result<LogRun, String> {
    with_bench_dir("udp-mdc", |dir| {
        let pins = Arc::new(DriverPins::new());
        let on_thread_start = udp_thread_start(options, &pins);
        pin_to(options.housekeeping)?;
        let driver =
            Driver::start_with_threads(dir, dir.join("log"), driver_idle(options), on_thread_start)
                .map_err(|e| e.to_string())?;
        let mut client = Cavalry::connect_to(dir).map_err(|e| e.to_string())?;
        // The three ports together, since they must differ: the control address, the
        // measured destination and the drained one.
        let [control, first, second] = free_ports::<3>()?;
        let second = format!("cavalry:udp?endpoint=127.0.0.1:{second}");
        let run = mdc_rows(
            options,
            &mut client,
            &pins,
            "127.0.0.1",
            [control, first],
            Second::Drained(&second),
            CONNECT_TIMEOUT,
        )?;
        client.close().map_err(|e| e.to_string())?;
        driver.close().map_err(|e| e.to_string())?;
        for thread in [
            DriverThread::Conductor,
            DriverThread::Recorder,
            DriverThread::Replayer,
            DriverThread::Sender,
            DriverThread::Receiver,
        ] {
            pins.check(thread)?;
        }
        Ok(run)
    })
}

/// Where the multi-destination cast rows' second destination is, by the channel of its
/// endpoint.
#[derive(Clone, Copy)]
enum Second<'a> {
    /// A subscription of this driver, drained on a thread of its own ([`spawn_drain`]):
    /// the loopback pass.
    Drained(&'a str),
    /// The peer's endpoint, whose `--echo` reads the stream and echoes none of it: the
    /// link pass.
    Peer(&'a str),
}

impl<'a> Second<'a> {
    fn channel(self) -> &'a str {
        match self {
            Second::Drained(channel) | Second::Peer(channel) => channel,
        }
    }

    /// What a message that does not reach the measured subscriber means, for the
    /// stall's error: under `fc=min` either destination's image holds the sender back.
    fn stall(self) -> &'static str {
        match self {
            Second::Drained(_) => {
                "the stream stopped on the loopback, at either destination, since under \
                 fc=min the slower image holds the sender back"
            }
            Second::Peer(_) => {
                "the peer stopped reading the second destination's image, which under fc=min \
                 holds the sender back, or the link lost a datagram the sender no longer holds"
            }
        }
    }
}

/// One run of the multi-destination cast rows on `client`, whose driver already runs:
/// a subscription on the second of the two ports given, on `host`, the measured
/// destination, with the first port for the control address, a second
/// subscription on the second destination when it is [`Second::Drained`], a
/// publication on a control channel of `host` with both as its destinations, connected
/// within `timeout`, the measured run, the drain stopped and joined whatever the run's
/// outcome, and the handles closed in the order `close_stream` keeps, the publication
/// first so that the stream's end goes out.
fn mdc_rows(
    options: &Options,
    client: &mut Cavalry,
    pins: &DriverPins,
    host: &str,
    [control, first]: [u16; 2],
    second: Second<'_>,
    timeout: Duration,
) -> Result<LogRun, String> {
    let control = format!("cavalry:udp?control={host}:{control}|control-mode=manual|fc=min");
    let first = format!("cavalry:udp?endpoint={host}:{first}");
    let mut subscription = client
        .add_subscription(&first, STREAM_ID)
        .map_err(|e| e.to_string())?;
    let mut drained = match second {
        Second::Drained(channel) => Some(
            client
                .add_subscription(channel, STREAM_ID)
                .map_err(|e| e.to_string())?,
        ),
        Second::Peer(_) => None,
    };
    let second_channel = second.channel();
    pins.check(DriverThread::Conductor)?;
    let mut publication = client
        .add_publication(&control, STREAM_ID)
        .map_err(|e| e.to_string())?;
    let id = publication.registration_id();
    client
        .add_destination(id, &first)
        .map_err(|e| e.to_string())?;
    client
        .add_destination(id, second_channel)
        .map_err(|e| e.to_string())?;
    pin_to(options.pin.map(|pin| pin.publisher))?;
    let deadline = Instant::now() + timeout;
    loop {
        subscription.poll(|_, _| {}, 0).map_err(|e| e.to_string())?;
        if let Some(drained) = drained.as_mut() {
            drained.poll(|_, _| {}, 0).map_err(|e| e.to_string())?;
        }
        if publication.is_connected()
            && subscription.is_connected()
            && drained.as_ref().is_none_or(Subscription::is_connected)
        {
            break;
        }
        if Instant::now() > deadline {
            let image = |subscription: &Subscription| {
                if subscription.is_connected() {
                    "has its image"
                } else {
                    "has no image"
                }
            };
            let second_state = match drained.as_ref() {
                Some(drained) => format!(
                    "the second destination's subscription on {second_channel} {}",
                    image(drained)
                ),
                None => format!(
                    "the second destination is the peer's endpoint {second_channel}, whose answer \
                     the wait does not need"
                ),
            };
            return Err(format!(
                "the control channel's stream did not connect in {} s: the publication on \
                 {control} is {}, and a status message from either destination connects it; \
                 the subscription on {first} {}; {second_state}; a setup frame goes to each \
                 destination every 100 ms, so a receiver on it whose subscription wants the \
                 stream answers within one (docs/how-to/run-the-bench.md#when-it-does-not-work)",
                timeout.as_secs(),
                if publication.is_connected() {
                    "connected"
                } else {
                    "not connected"
                },
                image(&subscription),
            ));
        }
        std::thread::sleep(Duration::from_micros(100));
    }
    pins.check(DriverThread::Sender)?;
    pins.check(DriverThread::Receiver)?;
    let warmup = options.udp_warmup();
    let run = Run {
        warmup,
        total: warmup + options.udp_messages(),
        body: options.body,
        epoch: tick(),
        link: false,
        stall: second.stall(),
    };
    let received = Arc::new(AtomicU64::new(0));
    let subscriber = spawn_subscriber(
        "udp-mdc-subscriber",
        options.pin.map(|pin| pin.subscriber),
        subscription,
        Arc::clone(&received),
        run,
    )?;
    let stop = Arc::new(AtomicBool::new(false));
    let drain = drained
        .map(|drained| {
            spawn_drain(
                "udp-mdc-drain",
                options.housekeeping,
                drained,
                Arc::clone(&stop),
            )
        })
        .transpose()?;
    let measured = publish_one_in_flight(&mut publication, &received, &subscriber, run).and_then(
        |published| match subscriber.join() {
            Ok(Ok((subscription, one_way, _, _))) => Ok((published, subscription, one_way)),
            failed => Err(subscriber_failure(failed)),
        },
    );
    // The drain stops whatever the run's outcome, so that its join is bounded; a drain
    // that failed is reported first, since under `fc=min` it is why the stream stalled.
    let drained = drain.map(|drain| join_drain(drain, &stop)).transpose()?;
    let (published, subscription, one_way) = measured?;
    publication.close().map_err(|e| e.to_string())?;
    subscription.close().map_err(|e| e.to_string())?;
    if let Some(drained) = drained {
        drained.close().map_err(|e| e.to_string())?;
    }
    Ok(LogRun {
        claim_commit: summarize(&published.claim_commit, published.elapsed),
        one_way: summarize(&one_way.histogram()?, published.elapsed),
        claim_at_tail: None,
        held_polls: None,
        retries: published.retries,
        allocations: published.allocations,
        producer_position_loads: None,
        purged: None,
    })
}

/// How long the second destination's drain sleeps after a poll that delivered nothing:
/// short beside the time its image's receiver window of 128 KiB (`spec/udp.md`,
/// "Values") takes to fill with one message in flight, about 20 ms of 64-byte frames at
/// the loopback's 10 µs a message and about 1 ms of the MTU's frames, so that under
/// `fc=min` the drain does not pace the sender; long enough that the drain does not load
/// the housekeeping CPU it shares with the driver's conductor under `--pin`.
const DRAIN_IDLE: Duration = Duration::from_micros(100);

/// A thread that polls `subscription`, the second destination's reader in the loopback
/// pass, keeping nothing, until `stop` is set, and returns the subscription. It pins
/// itself to `cpu` first, the housekeeping CPU under `--pin`, as the subscriber pins
/// itself, since a thread spawned from the publisher's thread inherits the publisher's
/// CPU and a pinned CPU holds one measured thread alone (card 136); after a poll that
/// delivered nothing it sleeps [`DRAIN_IDLE`]. [`join_drain`] waits one poll and one
/// sleep past `stop` at most.
fn spawn_drain(
    name: &'static str,
    cpu: Option<usize>,
    mut subscription: Subscription,
    stop: Arc<AtomicBool>,
) -> Result<JoinHandle<Result<Subscription, String>>, String> {
    thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            pin_to(cpu)?;
            while !stop.load(Ordering::Acquire) {
                let delivered = subscription
                    .poll(|_, _| {}, 1024)
                    .map_err(|e| e.to_string())?;
                if delivered == 0 {
                    thread::sleep(DRAIN_IDLE);
                }
            }
            Ok(subscription)
        })
        .map_err(|e| format!("the second destination's drain thread did not start: {e}"))
}

/// Sets `stop` and joins the drain, with its subscription, or what failed in it.
fn join_drain(
    drain: JoinHandle<Result<Subscription, String>>,
    stop: &AtomicBool,
) -> Result<Subscription, String> {
    stop.store(true, Ordering::Release);
    match drain.join() {
        Ok(Ok(subscription)) => Ok(subscription),
        Ok(Err(message)) => Err(format!("the second destination's drain failed: {message}")),
        Err(_) => Err(
            "the second destination's drain thread panicked: the panic's message, printed \
             above, names the line to look at"
                .to_string(),
        ),
    }
}

fn run_udp(options: &Options, dir: &std::path::Path) -> Result<LogRun, String> {
    let channel = format!("cavalry:udp?endpoint=127.0.0.1:{}", free_port()?);
    let UdpStream {
        driver,
        client,
        mut publication,
        subscription,
        pins,
    } = udp_stream(options, dir, &channel, &channel, CONNECT_TIMEOUT)?;
    let warmup = options.udp_warmup();
    let run = Run {
        warmup,
        total: warmup + options.udp_messages(),
        body: options.body,
        epoch: tick(),
        link: false,
        stall: "the stream stopped on the loopback",
    };
    let received = Arc::new(AtomicU64::new(0));
    let subscriber = spawn_subscriber(
        "udp-subscriber",
        options.pin.map(|pin| pin.subscriber),
        subscription,
        Arc::clone(&received),
        run,
    )?;
    let published = publish_one_in_flight(&mut publication, &received, &subscriber, run)?;
    let (subscription, one_way, _, _) = match subscriber.join() {
        Ok(Ok(received)) => received,
        failed => return Err(subscriber_failure(failed)),
    };
    close_stream(dir, publication, subscription, client, driver, &pins, false)?;
    Ok(LogRun {
        claim_commit: summarize(&published.claim_commit, published.elapsed),
        one_way: summarize(&one_way.histogram()?, published.elapsed),
        claim_at_tail: None,
        held_polls: None,
        retries: published.retries,
        allocations: published.allocations,
        producer_position_loads: None,
        purged: None,
    })
}

/// What one run of the link rows produced.
struct LinkRun {
    round_trip: Summary,
    one_way: Summary,
    retries: u64,
    allocations: usize,
    below_zero: u64,
}

/// The link rows, `udp_round_trip_<body>` and `udp_one_way_<body>`: the UDP rows' path
/// across the direct link to the peer running `--echo` on the other bench host, which
/// claims every message it receives on a publication back to this host, so that the
/// round trip is measured on this host's clock alone, publisher's stamp to subscriber's
/// handler, and gated; and the one-way is this host's wall-clock stamp against the
/// peer's at its handler, which carries the offset between the two hosts' clocks, so
/// it is reported beside the offset chrony gives on the peer and never gated (ADR 0039,
/// ADR 0044). The stream, the driver and the peer's image live across every run, so a
/// run after the first starts connected; `--messages` is the count per run, as given.
fn bench_link(options: &Options, link: &Link) -> Result<(Vec<LinkRun>, LogRun), String> {
    with_bench_dir("link", |dir| run_link(options, dir, link))
}

fn run_link(
    options: &Options,
    dir: &std::path::Path,
    link: &Link,
) -> Result<(Vec<LinkRun>, LogRun), String> {
    let UdpStream {
        driver,
        mut client,
        mut publication,
        subscription,
        pins,
    } = udp_stream(
        options,
        dir,
        &link.here_channel(),
        &link.peer_channel(),
        LINK_TIMEOUT,
    )?;
    let warmup = options.udp_warmup();
    let mut subscription = Some(subscription);
    let mut runs = Vec::with_capacity(options.repeat as usize);
    for _ in 0..options.repeat {
        let run = Run {
            warmup,
            total: warmup + options.messages,
            body: options.body,
            epoch: tick(),
            link: true,
            stall: "the peer stopped echoing, or the link lost a datagram the sender no longer \
                    holds",
        };
        let received = Arc::new(AtomicU64::new(0));
        let held = subscription
            .take()
            .ok_or_else(|| "the subscription is held between runs".to_string())?;
        let subscriber = spawn_subscriber(
            "link-subscriber",
            options.pin.map(|pin| pin.subscriber),
            held,
            Arc::clone(&received),
            run,
        )?;
        let published = publish_one_in_flight(&mut publication, &received, &subscriber, run)?;
        let (returned, round_trip, one_way, below_zero) = match subscriber.join() {
            Ok(Ok(received)) => received,
            failed => return Err(subscriber_failure(failed)),
        };
        subscription = Some(returned);
        let Some(one_way) = one_way else {
            return Err("the link subscriber measured no one-way row".to_string());
        };
        runs.push(LinkRun {
            round_trip: summarize(&round_trip.histogram()?, published.elapsed),
            one_way: summarize(&one_way.histogram()?, published.elapsed),
            retries: published.retries,
            allocations: published.allocations,
            below_zero,
        });
    }
    // The multi-destination cast rows over the cable and this host at once (ADR 0052,
    // feature 1): a control channel on this host's link address with the peer's
    // endpoint and a subscription of this driver as its destinations, measured here;
    // the peer reads the stream as a second image and echoes none of it, so the link
    // subscription, held unpolled until the close, gets nothing.
    let peer = link.peer_channel();
    let mdc = mdc_rows(
        options,
        &mut client,
        &pins,
        &link.here_host(),
        // Together, since the two must differ. They are free on the loopback, which
        // says nothing of the link's address: `crates/cavalry-raft/tests/ports/mod.rs`,
        // "What the rule does not cover".
        free_ports::<2>()?,
        Second::Peer(&peer),
        LINK_TIMEOUT,
    )?;
    let subscription = subscription
        .take()
        .ok_or_else(|| "the subscription is held after the runs".to_string())?;
    close_stream(dir, publication, subscription, client, driver, &pins, true)?;
    Ok((runs, mdc))
}

/// The echo peer, `--echo`: the other end of the link rows, on the other bench host. A
/// driver and a client, a subscription on this host's link endpoint and a publication to
/// the peer's; every message the subscription delivers is claimed on the publication
/// with the same body, this host's wall clock written at its third eight bytes, and
/// committed, so that the other host times the round trip on its own clock and the
/// one-way against this host's. Only the link stream's image is echoed, the first image,
/// by its session id: the multi-destination cast rows' publication, which the other
/// host opens after the link rows with this endpoint as its second destination, makes a
/// second image of the same stream id here, which is read to keep up under its `fc=min`
/// and echoed nowhere, so that nothing of it fills the other host's link subscription,
/// which nothing polls then, or lands on its receiver beside the measured datagrams. The
/// loop ends when the link stream's image ends with the stream's end, and fails when
/// that image goes without one or no message comes for the link timeout (ADR 0044). Of
/// a poll's fault for an image that went before its stream was read to its end (ADR
/// 0220), the other image's is passed over; the link stream's `end-not-seen` is that
/// image going without its end, and its `unread` fails the run with the fault's text.
/// Under `--pin` the echo runs on the publisher's CPU, with the sender and the receiver
/// on theirs.
fn run_echo(options: &Options, link: &Link) -> Result<(), String> {
    with_bench_dir("echo", |dir| echo(options, dir, link))
}

fn echo(options: &Options, dir: &std::path::Path, link: &Link) -> Result<(), String> {
    /// How long a claim is retried before the message is dropped from the echo: with
    /// one message in flight the publication is never back-pressured, so a refusal that
    /// lasts is a lost connection.
    const CLAIM_LIMIT_NS: u64 = 1_000_000_000;
    println!(
        "cavalry-bench: echo peer on {}, answering to {}, waiting up to {} s for the stream",
        link.here,
        link.peer,
        LINK_TIMEOUT.as_secs()
    );
    let UdpStream {
        driver,
        client,
        mut publication,
        mut subscription,
        pins,
    } = udp_stream(
        options,
        dir,
        &link.here_channel(),
        &link.peer_channel(),
        LINK_TIMEOUT,
    )?;
    let Some((session, source)) = subscription
        .images()
        .first()
        .map(|image| (image.session_id(), image.source_identity().to_string()))
    else {
        return Err(format!(
            "the stream from {} lost its image as it connected: run the harness on both hosts \
             again",
            link.peer
        ));
    };
    println!("cavalry-bench: the stream from {source} is connected, echoing");
    let started = Instant::now();
    let mut echoed: u64 = 0;
    let mut refused: u64 = 0;
    // Messages of another image, the multi-destination cast rows', read and not echoed.
    let mut unechoed: u64 = 0;
    let mut last = tick();
    let mut end_not_seen = false;
    loop {
        let polled = subscription.poll(
            |body, header| {
                if header.session_id() != session {
                    unechoed += 1;
                    return;
                }
                let now = realtime_nanos();
                let t0 = tick();
                loop {
                    match publication.try_claim(body.len()) {
                        Ok(mut claim) => {
                            let out = claim.body();
                            out.copy_from_slice(body);
                            if out.len() >= LINK_BODY_LEAST {
                                out[16..24].copy_from_slice(&now.to_le_bytes());
                            }
                            claim.commit();
                            echoed += 1;
                            break;
                        }
                        Err(Offer::BackPressured | Offer::AdminAction | Offer::NotConnected) => {
                            if span_ns(t0, tick()) > CLAIM_LIMIT_NS {
                                refused += 1;
                                break;
                            }
                            std::hint::spin_loop();
                        }
                        Err(_) => {
                            refused += 1;
                            break;
                        }
                    }
                }
            },
            1,
        );
        let delivered = match echo_polled(polled, session)? {
            EchoPolled::Delivered(delivered) => delivered,
            // Poll again before looking at the images: the link stream's may have gone in
            // the same poll, and its own fault waits then.
            EchoPolled::OtherWent => continue,
            // The error below says so, with the counters.
            EchoPolled::EndNotSeen => {
                end_not_seen = true;
                break;
            }
        };
        if delivered > 0 {
            last = tick();
            continue;
        }
        match subscription
            .images()
            .iter()
            .find(|image| image.session_id() == session)
        {
            // The image has read everything the stream wrote, so every echo is claimed:
            // leave now, and not when the receiver retires the image, which it does in
            // the same cycle, so that the exit does not wait on the retire. The other
            // image's end, which comes first, is not the link stream's.
            Some(image) if image.is_end_of_stream() => break,
            Some(_) => {}
            // The link stream's image went. With no fault it was read to its end, and the
            // client may apply its going before this loop has looked at the flag above;
            // without its end, the poll has said so (ADR 0220).
            None => break,
        }
        if span_ns(last, tick()) > LINK_TIMEOUT.as_nanos() as u64 {
            return Err(format!(
                "no message for {} s after {echoed} echoed from {source}: the other host's run \
                 stopped without ending the stream; see \
                 docs/how-to/run-the-bench.md#when-it-does-not-work",
                LINK_TIMEOUT.as_secs()
            ));
        }
        std::hint::spin_loop();
    }
    // What the error below names, as `doctor` would read it: the driver's counters, which
    // are for every image and so decide nothing here (`spec/udp.md`, "The receiver",
    // step 5).
    let (image_ended, image_timed_out) = {
        let reader = CountersReader::open(dir).map_err(|e| e.to_string())?;
        (
            reader
                .read_acquire(IMAGE_ENDED.record())
                .map_err(|e| e.to_string())?,
            reader
                .read_acquire(IMAGE_TIMED_OUT.record())
                .map_err(|e| e.to_string())?,
        )
    };
    close_stream(dir, publication, subscription, client, driver, &pins, true)?;
    if end_not_seen {
        return Err(format!(
            "the stream from {source} went after {echoed} messages without its end: the other \
             host's harness stopped, or its image timed out here after 10 s without a datagram \
             (image.ended {image_ended}, image.timed_out {image_timed_out}); see \
             docs/how-to/run-the-bench.md#when-it-does-not-work"
        ));
    }
    println!(
        "cavalry-bench: echoed {echoed} messages from {source} back to {} in {:.1} s, {refused} \
         claim(s) refused, {unechoed} of the multi-destination cast rows' image read and not \
         echoed",
        link.peer,
        started.elapsed().as_secs_f64()
    );
    Ok(())
}

/// What one poll of the echo's subscription came to, when it does not end the run with an
/// error: see [`echo_polled`].
#[derive(Debug, PartialEq, Eq)]
enum EchoPolled {
    /// The messages it delivered.
    Delivered(usize),
    /// The multi-destination cast rows' image went before its stream was read to its end.
    OtherWent,
    /// The link stream's image went with its end not seen.
    EndNotSeen,
}

/// What the echo makes of one poll of its subscription, whose link stream's image is of
/// session `session`.
///
/// An image that went before its stream was read to its end is a fault of the poll (ADR
/// 0220, "The readers inside Cavalry"). The multi-destination cast rows' image is read and
/// echoed nowhere, so how it goes does not matter. Of the link stream's image,
/// `end-not-seen` is the echo's own error, which names the counters. Its `unread` ends the
/// run with the fault's text, as every other fault does: messages of the link stream were
/// not echoed.
fn echo_polled(polled: Result<usize, Fault>, session: i32) -> Result<EchoPolled, String> {
    match polled {
        Ok(delivered) => Ok(EchoPolled::Delivered(delivered)),
        Err(Fault::Image {
            session_id,
            reason: Fault::UNREAD | Fault::END_NOT_SEEN,
            ..
        }) if session_id != session => Ok(EchoPolled::OtherWent),
        Err(Fault::Image {
            reason: Fault::END_NOT_SEEN,
            ..
        }) => Ok(EchoPolled::EndNotSeen),
        Err(fault) => Err(fault.to_string()),
    }
}

/// Thirty-two words, 256 bytes, so two of them can sit 0, 64 or 128 bytes apart.
#[repr(C, align(256))]
struct Words {
    words: [AtomicI64; 32],
}

/// One thread stores to word 0 and times each store, as a subscriber stores its
/// position; another loads the word `spacing` bytes away and times each load, as a
/// publisher loads its limit, until the stores are done. 0 shares the cache line, 64
/// shares the 128-byte pair the prefetcher moves, 128 shares nothing (ADR 0011). Returns
/// the load and the store summaries. The loads run on this thread, the publisher's CPU
/// under `--pin`; the stores run on the subscriber's.
fn bench_slot(options: &Options, spacing: usize) -> Result<(Summary, Summary), String> {
    let words = Arc::new(Words {
        words: std::array::from_fn(|_| AtomicI64::new(0)),
    });
    let done = Arc::new(AtomicBool::new(false));
    let warmup = options.warmup();
    let total = warmup + options.messages;
    let writer = {
        let words = Arc::clone(&words);
        let done = Arc::clone(&done);
        let cpu = options.pin.map(|pin| pin.subscriber);
        thread::spawn(move || -> Result<Summary, String> {
            pin_to(cpu)?;
            let mut hist = histogram();
            let mut start = Instant::now();
            for i in 0..total {
                if i == warmup {
                    start = Instant::now();
                }
                let t0 = tick();
                words.words[0].store(i as i64, Ordering::Release);
                let t1 = tick();
                if i >= warmup {
                    hist.saturating_record(span_ns(t0, t1));
                }
            }
            let elapsed = start.elapsed();
            done.store(true, Ordering::Release);
            Ok(summarize(&hist, elapsed))
        })
    };
    let index = spacing / 8;
    let mut hist = histogram();
    let mut sink: i64 = 0;
    let mut i: u64 = 0;
    let mut start = Instant::now();
    while !done.load(Ordering::Acquire) {
        if i == warmup {
            start = Instant::now();
        }
        let t0 = tick();
        sink = sink.wrapping_add(words.words[index].load(Ordering::Acquire));
        let t1 = tick();
        if i >= warmup {
            hist.saturating_record(span_ns(t0, t1));
        }
        i += 1;
    }
    let elapsed = start.elapsed();
    let stores = writer
        .join()
        .map_err(|_| "the writer thread panicked".to_string())??;
    std::hint::black_box(sink);
    Ok((summarize(&hist, elapsed), stores))
}

/// The commit the result names. `CAVALRY_BENCH_GIT` comes first: the bench workflow
/// measures the head of a branch it names, which is not the commit the workflow itself
/// runs for, `GITHUB_SHA`, the head of `master` (ADR 0139). Then `GITHUB_SHA`, for a
/// job that checks out the commit it runs for, and then the checkout's own head.
fn git_sha() -> String {
    for key in ["CAVALRY_BENCH_GIT", "GITHUB_SHA"] {
        match std::env::var(key) {
            Ok(sha) if !sha.is_empty() => return sha,
            _ => {}
        }
    }
    std::process::Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|| "unknown".to_string())
}

fn json_summary(out: &mut String, name: &str, s: &Summary, runs: &[u64]) {
    let every = runs
        .iter()
        .map(u64::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    let _ = write!(
        out,
        "    \"{name}\": {{\"count\": {}, \"p50_ns\": {}, \"p99_ns\": {}, \"p99_99_ns\": {}, \"max_ns\": {}, \"rate_per_s\": {:.0}, \"p99_99_ns_runs\": [{every}]}}",
        s.count, s.p50_ns, s.p99_ns, s.p99_99_ns, s.max_ns, s.rate_per_s
    );
}

/// `name count, name count` over a map by name, for the lines under the table, or
/// `empty` when nothing was kept.
fn listed<T: std::fmt::Display>(by_name: &BTreeMap<String, T>, empty: &str) -> String {
    if by_name.is_empty() {
        return empty.to_string();
    }
    by_name
        .iter()
        .map(|(name, count)| format!("{name} {count}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The members of a JSON object over a map by name, `"name": count, "name": count`.
fn json_object<T: std::fmt::Display>(by_name: &BTreeMap<String, T>) -> String {
    by_name
        .iter()
        .map(|(name, count)| format!("\"{name}\": {count}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The failure a run exits 1 with when a measured loop allocated: the count, the
/// benchmarks whose loops made it, each under the name the lines under the table list
/// it by, and the anchor that explains it; `None` when every benchmark's count is 0.
/// A count of 1 in 20,500,000 messages, which `gates (macos)` read at cb2f538, could
/// not be placed from the sum alone, so the message carries `first`, the backtrace of
/// the first allocation a window saw ([`FIRST_ALLOCATION`]), frame by frame.
fn allocation_failure(
    by_benchmark: &BTreeMap<String, usize>,
    first: Option<&str>,
) -> Option<String> {
    let allocations: usize = by_benchmark.values().sum();
    if allocations == 0 {
        return None;
    }
    let allocated: BTreeMap<String, usize> = by_benchmark
        .iter()
        .filter(|(_, count)| **count > 0)
        .map(|(name, &count)| (name.clone(), count))
        .collect();
    let mut message = format!(
        "the measured loops allocated {allocations} times, by benchmark {}; the gate requires \
         zero allocations per message (CLAUDE.md, gate 2; .claude/rules/data-plane.md); see \
         docs/how-to/run-the-bench.md#when-it-does-not-work",
        listed(&allocated, "")
    );
    match first {
        Some(backtrace) => {
            let _ = write!(
                message,
                "\n  the first allocation a measured loop saw, frame by frame from the \
                 allocator's hook to the thread's start:\n{backtrace}"
            );
        }
        None => message.push_str(
            "\n  no backtrace was captured for the first allocation within five seconds of the \
             last row; run the same command again, since each run captures afresh",
        ),
    }
    Some(message)
}

/// What the record row produced.
struct RecordRun {
    record_block: Summary,
    allocations: usize,
}

/// The recorder's block path (ADR 0025): a publisher fills one block of frames into an
/// exclusive log, then one scan of the block (`TermReader::block`) and its one positional
/// write into a segment file (`RecordingWriter::write`), timed per block under the
/// counting allocator. The log directory sits under the bench directory, `/dev/shm` on
/// the host, and the row runs last, so its writes reach no other row. The log holds
/// three terms and the segment two, so the row records at most two terms less a block,
/// whatever `--messages` says, and never rolls a segment.
fn bench_record(options: &Options) -> Result<RecordRun, String> {
    with_bench_dir("record", |dir| run_record(options, dir))
}

fn run_record(options: &Options, dir: &std::path::Path) -> Result<RecordRun, String> {
    const BLOCK: usize = 1024 * 1024;
    const MS: i64 = 1_000_000;
    let window = options.term_length / 2;
    let fields = HeaderFields::new(
        LogType::Exclusive,
        CORRELATION_ID,
        0,
        options.term_length,
        MTU,
        window,
        SESSION_ID,
        STREAM_ID,
    )
    .map_err(|e| e.to_string())?;
    if options.body > fields.max_payload_length() as usize {
        return Err(format!(
            "--body {} is over the MTU's payload of {}",
            options.body,
            fields.max_payload_length()
        ));
    }
    let log = LogBuffers::create(dir, &fields).map_err(|e| e.to_string())?;
    log.set_connected(true).map_err(|e| e.to_string())?;
    let mut appender = log.appender().map_err(|e| e.to_string())?;
    let mut reader = log.reader(0).map_err(|e| e.to_string())?;
    let mut now = i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_nanos(),
    )
    .map_err(|e| e.to_string())?;
    let (mut log_dir, _) = LogDir::open(&dir.join("log"), now).map_err(|e| e.to_string())?;
    let recording = Recording {
        recording_id: 0,
        start_timestamp: now,
        start_position: 0,
        initial_term_id: 0,
        term_length: i32::try_from(options.term_length).map_err(|e| e.to_string())?,
        mtu_length: i32::try_from(MTU).map_err(|e| e.to_string())?,
        session_id: SESSION_ID,
        stream_id: STREAM_ID,
        channel: "cavalry:ipc",
        source_identity: "cavalry:ipc",
    };
    let mut writer = log_dir.start(&recording, now).map_err(|e| e.to_string())?;

    // Frames per block, and the blocks the log and the segment allow.
    let frame = (32 + options.body).div_ceil(32) * 32;
    let per_block = BLOCK / frame;
    let most = (2 * options.term_length as usize) / BLOCK - 1;
    let blocks =
        (usize::try_from(options.messages).unwrap_or(usize::MAX) / per_block).clamp(1, most);
    let warmup = blocks.min(8);
    let mut hist = histogram();
    let mut counting: Option<Counting> = None;
    let mut start = Instant::now();
    for block in 0..warmup + blocks {
        if block == warmup {
            counting = Some(Counting::open());
            start = Instant::now();
        }
        for _ in 0..per_block {
            loop {
                match appender.try_claim(options.body, i64::MAX) {
                    Ok(claim) => {
                        claim.commit();
                        break;
                    }
                    Err(ClaimError::AdminAction) => std::hint::spin_loop(),
                    Err(other) => return Err(other.to_string()),
                }
            }
        }
        now += MS;
        let t0 = tick();
        let scanned = reader.block(BLOCK).map_err(|e| e.to_string())?;
        let end = scanned.end();
        writer
            .write(scanned.bytes, scanned.length, now)
            .map_err(|e| e.to_string())?;
        reader.seek(end).map_err(|e| e.to_string())?;
        if block >= warmup {
            hist.saturating_record(span_ns(t0, tick()));
        }
    }
    let elapsed = start.elapsed();
    let allocations = counting.as_ref().map_or(0, Counting::close);
    log_dir.stop(writer, now).map_err(|e| e.to_string())?;
    Ok(RecordRun {
        record_block: summarize(&hist, elapsed),
        allocations,
    })
}

/// What one pass over every benchmark produced.
#[derive(Default)]
struct Pass {
    benchmarks: BTreeMap<String, Summary>,
    retries: BTreeMap<String, u64>,
    producer_position_loads: BTreeMap<String, u64>,
    /// The allocations each benchmark's measured loops made, under the name its retries
    /// are kept under and `record` for the recorder's block row, so that a run which
    /// fails the allocation gate names the loop to look at; the sum over the names is
    /// the count the run is judged on.
    allocations: BTreeMap<String, usize>,
    /// The messages the message benchmarks' counting windows covered, for the
    /// allocations per message: twice `--messages` for each shared-memory benchmark,
    /// whose loop has two parts (ADR 0127), and a tenth of `--messages` for each UDP
    /// one ([`UDP_SHARE`]); fewer under `--only`.
    messages_measured: u64,
    /// What the purge running through a benchmark's loop did, under its name (card 177).
    purged: BTreeMap<String, Purged>,
    /// The short polls of each shared-memory benchmark's held subscriber, under its
    /// name ([`LogRun::held_polls`]; ADR 0127).
    held_polls: BTreeMap<String, u64>,
}

impl Pass {
    /// Records `summaries` under `benchmark`'s rows, in the order [`Benchmark::rows`]
    /// names them, so a row is written under the name `--only` was matched against.
    fn insert_rows(
        &mut self,
        benchmark: Benchmark,
        body: usize,
        summaries: impl IntoIterator<Item = Summary>,
    ) {
        for (row, summary) in benchmark.rows(body).into_iter().zip(summaries) {
            self.benchmarks.insert(row, summary);
        }
    }

    /// Records a message benchmark's run, a log, a client or a UDP one: its rows, and
    /// its retries, producer position loads, held polls and allocations under `name`.
    /// `messages` is what each part of its loop measured: a shared-memory benchmark's
    /// loop has two parts under one counting window (ADR 0127), so it adds twice that
    /// to the messages the allocations are counted over, and a UDP benchmark's has one.
    fn insert_message_run(
        &mut self,
        benchmark: Benchmark,
        name: &str,
        body: usize,
        run: LogRun,
        messages: u64,
    ) {
        let parts = if run.claim_at_tail.is_some() { 2 } else { 1 };
        self.insert_rows(
            benchmark,
            body,
            [Some(run.claim_commit), Some(run.one_way), run.claim_at_tail]
                .into_iter()
                .flatten(),
        );
        if let Some(polls) = run.held_polls {
            self.held_polls.insert(name.into(), polls);
        }
        self.retries.insert(name.into(), run.retries);
        if let Some(loads) = run.producer_position_loads {
            self.producer_position_loads.insert(name.into(), loads);
        }
        self.allocations.insert(name.into(), run.allocations);
        if let Some(purged) = run.purged {
            self.purged.insert(name.into(), purged);
        }
        self.messages_measured += parts * messages;
    }
}

/// Every benchmark `--only` admits once, in [`Benchmark::ALL`]'s order: the timer, both
/// log types, the client path with and without a recording on, the client path over
/// UDP on the loopback, the client path through the C ABI, the three slot spacings,
/// and last the recorder's block path.
fn run_pass(options: &Options) -> Result<Pass, String> {
    let mut pass = Pass::default();
    for benchmark in options.benchmarks() {
        match benchmark {
            Benchmark::Timer => {
                pass.insert_rows(benchmark, options.body, [bench_timer(options)]);
            }
            Benchmark::Log { log_type, name } => {
                let run = bench_log(options, log_type)
                    .map_err(|message| format!("the {name} log benchmark failed: {message}"))?;
                pass.insert_message_run(benchmark, name, options.body, run, options.messages);
            }
            Benchmark::Client {
                recorded,
                purging,
                name,
            } => {
                let run = bench_client(options, recorded, purging, name)
                    .map_err(|message| format!("the {name} benchmark failed: {message}"))?;
                pass.insert_message_run(benchmark, name, options.body, run, options.messages);
            }
            Benchmark::Udp => {
                let run = bench_udp(options)
                    .map_err(|message| format!("the udp benchmark failed: {message}"))?;
                pass.insert_message_run(
                    benchmark,
                    "udp",
                    options.body,
                    run,
                    options.udp_messages(),
                );
            }
            Benchmark::UdpMdc => {
                let run = bench_udp_mdc(options)
                    .map_err(|message| format!("the udp_mdc benchmark failed: {message}"))?;
                pass.insert_message_run(
                    benchmark,
                    "udp_mdc",
                    options.body,
                    run,
                    options.udp_messages(),
                );
            }
            Benchmark::Ffi => {
                let run = bench_ffi(options)
                    .map_err(|message| format!("the ffi benchmark failed: {message}"))?;
                pass.insert_message_run(benchmark, "ffi", options.body, run, options.messages);
            }
            Benchmark::Slot { spacing } => {
                let (loads, stores) = bench_slot(options, spacing).map_err(|message| {
                    format!("the slot_padding_{spacing} benchmark failed: {message}")
                })?;
                pass.insert_rows(benchmark, options.body, [loads, stores]);
            }
            Benchmark::Record => {
                let record = bench_record(options)
                    .map_err(|message| format!("the record benchmark failed: {message}"))?;
                pass.insert_rows(benchmark, options.body, [record.record_block]);
                pass.allocations.insert("record".into(), record.allocations);
            }
        }
    }
    Ok(pass)
}

fn main() -> ExitCode {
    // The hook behind the measured loops' allocation count, set once per process and
    // enabled only inside a counting window.
    if AllocationRegistry::set_global_tracker(CountingTracker).is_err() {
        eprintln!(
            "cavalry-bench: the allocation tracker was already set, which nothing in this binary \
             does before main; the allocation gate cannot count without its own, so report this \
             line as a bug in the harness (bench/src/main.rs, main; ADR 0047)"
        );
        return ExitCode::FAILURE;
    }
    // The clock calibrates once, for up to 200 ms, before the first row (ADR 0028).
    let _ = clock();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let options = match parse(&args) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::FAILURE;
        }
    };
    let cpus = thread::available_parallelism().map_or(0, |n| n.get());
    if cpus < 3 {
        eprintln!(
            "cavalry-bench: {cpus} cores available; the log benchmarks run three spinning threads and will be noisy"
        );
    }
    // What killed bench processes left under the bench directory goes before the first
    // row, and before this thread is pinned, so that the file work is on no measured
    // CPU (card 251).
    let scratch = bench_dir();
    if let Some(line) = swept_line(&sweep_bench_dir(&scratch), &scratch) {
        eprintln!("{line}");
    }
    // The publisher is this thread, and so are the timer and the slot-padding loads,
    // and the echo peer's loop.
    if let Err(message) = pin_to(options.pin.map(|pin| pin.publisher)) {
        eprintln!("cavalry-bench: {message}");
        return ExitCode::FAILURE;
    }
    if let Some(link) = options.link.as_ref().filter(|link| link.echo) {
        return match run_echo(&options, link) {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("cavalry-bench: {message}");
                ExitCode::FAILURE
            }
        };
    }
    // The clock's step, on the publisher's CPU now that it is pinned (ADR 0029).
    let (clock_step, clock_step_ticks) = clock_step();
    let pinned = options.pin.map_or_else(
        || "unpinned".to_string(),
        |pin| format!("pinned to CPUs {}", pin.list()),
    );
    let rows = options.link.as_ref().map_or_else(
        || {
            format!(
                "{} messages after {} warm-up",
                options.messages,
                options.warmup()
            )
        },
        |link| {
            format!(
                "the link rows alone from {} to the peer at {}, {} messages after {} warm-up",
                link.here,
                link.peer,
                options.messages,
                options.udp_warmup()
            )
        },
    );
    let sha = git_sha();
    let date_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    println!(
        "cavalry-bench: profile {}, git {sha}, {} {}, {cpus} cores, {pinned}, clock step {clock_step} ns ({clock_step_ticks} ticks), {rows}, body {} bytes, term {} bytes, files under {}, {} run(s) per benchmark",
        options.profile,
        std::env::consts::OS,
        std::env::consts::ARCH,
        options.body,
        options.term_length,
        bench_dir().display(),
        options.repeat
    );

    // Every pass, then each benchmark's median run by p99.99: on one pass, a 0.01 percent
    // tail of a few hundred nanoseconds lands anywhere in a band 50 percent wide, while
    // the median of 21 passes holds within 3 percent, and the result keeps every run's
    // p99.99 so that the band is on record (ADR 0016). For an even count the upper of
    // the two middle runs is reported, never a mean of them.
    let mut passes: BTreeMap<String, Vec<Summary>> = BTreeMap::new();
    let mut retries: BTreeMap<String, u64> = BTreeMap::new();
    let mut producer_position_loads: BTreeMap<String, u64> = BTreeMap::new();
    // Each benchmark's allocations under its name, summed over the runs, `link` for the
    // link rows; the sum over the names is the count the exit code is decided on.
    let mut allocations_by_benchmark: BTreeMap<String, usize> = BTreeMap::new();
    // The purge's figures over the runs: the fewest files removed during a loop, of
    // that run's pile, and whether it outlasted every loop (card 177; `merge_purged`).
    let mut purged_by_benchmark: BTreeMap<String, Purged> = BTreeMap::new();
    // The short polls of each shared-memory benchmark's held subscriber: the fewest
    // and the most of any run (ADR 0127).
    let mut held_polls: BTreeMap<String, HeldPolls> = BTreeMap::new();
    let mut messages_measured: u64 = 0;
    let mut below_zero: u64 = 0;
    if let Some(link) = &options.link {
        // The link rows alone, every run over one stream, so the runs are the pass.
        let (runs, mdc) = match bench_link(&options, link) {
            Ok(runs) => runs,
            Err(message) => {
                eprintln!("cavalry-bench: the link rows failed: {message}");
                return ExitCode::FAILURE;
            }
        };
        for (row, summary) in Benchmark::UdpMdc
            .rows(options.body)
            .into_iter()
            .zip([mdc.claim_commit, mdc.one_way])
        {
            passes.entry(row).or_default().push(summary);
        }
        retries.insert("udp_mdc".to_string(), mdc.retries);
        *allocations_by_benchmark
            .entry("udp_mdc".to_string())
            .or_insert(0) += mdc.allocations;
        messages_measured += options.udp_messages();
        let round_trip = format!("udp_round_trip_{}", options.body);
        let one_way = format!("udp_one_way_{}", options.body);
        for run in runs {
            passes
                .entry(round_trip.clone())
                .or_default()
                .push(run.round_trip);
            passes.entry(one_way.clone()).or_default().push(run.one_way);
            let worst = retries.entry("link".to_string()).or_insert(0);
            *worst = (*worst).max(run.retries);
            *allocations_by_benchmark
                .entry("link".to_string())
                .or_insert(0) += run.allocations;
            messages_measured += options.messages;
            below_zero = below_zero.max(run.below_zero);
        }
    }
    let passes_to_run = if options.link.is_some() {
        0
    } else {
        options.repeat
    };
    for _ in 0..passes_to_run {
        let pass = match run_pass(&options) {
            Ok(pass) => pass,
            Err(message) => {
                eprintln!("cavalry-bench: {message}");
                return ExitCode::FAILURE;
            }
        };
        for (name, summary) in pass.benchmarks {
            passes.entry(name).or_default().push(summary);
        }
        for (name, count) in pass.retries {
            let worst = retries.entry(name).or_insert(0);
            *worst = (*worst).max(count);
        }
        for (name, count) in pass.producer_position_loads {
            let most = producer_position_loads.entry(name).or_insert(0);
            *most = (*most).max(count);
        }
        for (name, count) in pass.allocations {
            *allocations_by_benchmark.entry(name).or_insert(0) += count;
        }
        merge_purged(&mut purged_by_benchmark, pass.purged);
        for (name, polls) in pass.held_polls {
            held_polls
                .entry(name)
                .and_modify(|runs| *runs = runs.and_run(polls))
                .or_insert(HeldPolls {
                    fewest: polls,
                    most: polls,
                });
        }
        messages_measured += pass.messages_measured;
    }
    let mut benchmarks: BTreeMap<String, Summary> = BTreeMap::new();
    let mut runs: BTreeMap<String, Vec<u64>> = BTreeMap::new();
    for (name, summaries) in passes {
        runs.insert(
            name.clone(),
            summaries.iter().map(|s| s.p99_99_ns).collect(),
        );
        let mut sorted = summaries;
        sorted.sort_by_key(|s| s.p99_99_ns);
        let median = sorted.swap_remove(sorted.len() / 2);
        benchmarks.insert(name, median);
    }

    // The messages the message benchmarks' counting windows covered: in a full pass
    // twice `--messages` for each of the two log benchmarks, the two client ones and
    // the ffi one, whose loops have two parts (ADR 0127), and a tenth of `--messages`
    // for each UDP one, or the link rows alone; fewer under `--only`, and none when it
    // admitted only the timer, slot or record rows, where the ratio has no denominator
    // and is left out of the line and the result, while the count still decides the
    // exit code. The recorder's block row adds its allocations to the count and no
    // messages.
    let allocations: usize = allocations_by_benchmark.values().sum();
    let allocations_per_message =
        (messages_measured > 0).then_some(allocations as f64 / messages_measured as f64);

    // The name column is as wide as the longest row's name, 28 at the least: an
    // `_at_tail` row's name is longer than that (ADR 0127).
    let wide = benchmarks.keys().map(String::len).fold(28, usize::max);
    println!();
    println!(
        "  {:<wide$} {:>10} {:>10} {:>10} {:>10} {:>12} {:>14}  p99.99 ns of every run",
        "benchmark", "count", "p50 ns", "p99 ns", "p99.99 ns", "max ns", "per second"
    );
    for (name, s) in &benchmarks {
        let every = runs.get(name).map_or(String::new(), |r| {
            r.iter().map(u64::to_string).collect::<Vec<_>>().join(" ")
        });
        println!(
            "  {:<wide$} {:>10} {:>10} {:>10} {:>10} {:>12} {:>14.0}  {every}",
            name, s.count, s.p50_ns, s.p99_ns, s.p99_99_ns, s.max_ns, s.rate_per_s
        );
    }
    println!();
    println!(
        "  publisher retries (back pressure, rotation or not connected), the most of any run: {}",
        listed(&retries, "no message row ran")
    );
    println!(
        "  producer position loads by the harness's conductor, at the driver's cadence by the clock, the most of any run: {}",
        listed(&producer_position_loads, "no log row ran")
    );
    println!(
        "  short polls of the held subscriber, each a meeting with the publisher's tail or a term's end, the fewest and the most of any run of {} messages: {}",
        options.messages,
        listed(&held_polls, "no shared-memory message row ran")
    );
    println!(
        "  allocations by benchmark, summed over the runs: {}",
        listed(
            &allocations_by_benchmark,
            "no row ran under the counting allocator"
        )
    );
    match allocations_per_message {
        Some(ratio) => println!(
            "  allocations per message: {ratio} ({allocations} in {messages_measured} messages)"
        ),
        None => println!(
            "  allocations per message: no message row ran ({allocations} allocations in the measured loops)"
        ),
    }
    if options.link.is_some() {
        println!(
            "  one-way samples below zero, the peer's clock behind this host's by more than the path, recorded as 0, the most of any run: {below_zero}"
        );
    }
    for (name, purged) in &purged_by_benchmark {
        println!(
            "  segment files the replayer removed during {name}'s measured loop, the fewest of any run: {} of that run's pile of {}; the purge {} the loop in every run",
            purged.during,
            purged.pile,
            if purged.outlasted {
                "outlasted"
            } else {
                "did not outlast"
            }
        );
    }

    let mut out = String::new();
    let _ = writeln!(out, "{{");
    let _ = writeln!(out, "  \"schema\": {SCHEMA},");
    let _ = writeln!(out, "  \"profile\": \"{}\",", options.profile);
    let _ = writeln!(out, "  \"git\": \"{sha}\",");
    let _ = writeln!(out, "  \"date_unix\": {date_unix},");
    let _ = writeln!(out, "  \"os\": \"{}\",", std::env::consts::OS);
    let _ = writeln!(out, "  \"arch\": \"{}\",", std::env::consts::ARCH);
    let _ = writeln!(out, "  \"cpus\": {cpus},");
    let _ = writeln!(
        out,
        "  \"pinned\": {},",
        options.pin.map_or_else(|| "null".to_string(), Pins::json)
    );
    let _ = writeln!(out, "  \"messages\": {},", options.messages);
    let _ = writeln!(out, "  \"repeat\": {},", options.repeat);
    // The warm-up the run used: the UDP rows' alone in link mode, where no other row ran.
    let _ = writeln!(
        out,
        "  \"warmup\": {},",
        if options.link.is_some() {
            options.udp_warmup()
        } else {
            options.warmup()
        }
    );
    let _ = writeln!(out, "  \"body\": {},", options.body);
    let _ = writeln!(out, "  \"term_length\": {},", options.term_length);
    let _ = writeln!(
        out,
        "  \"publisher_retries\": {{{}}},",
        json_object(&retries)
    );
    if options.link.is_some() {
        let _ = writeln!(out, "  \"link_one_way_below_zero\": {below_zero},");
    }
    let _ = writeln!(
        out,
        "  \"producer_position_loads\": {{{}}},",
        json_object(&producer_position_loads)
    );
    // The held subscriber's short polls by benchmark, `[fewest, most]` over the runs:
    // over `messages`, the share of a claim row's samples that met a reader (ADR 0127).
    let held_polls_json: BTreeMap<String, String> = held_polls
        .iter()
        .map(|(name, polls)| (name.clone(), format!("[{}, {}]", polls.fewest, polls.most)))
        .collect();
    let _ = writeln!(
        out,
        "  \"held_polls\": {{{}}},",
        json_object(&held_polls_json)
    );
    // Each benchmark's share of the count under its name, then the count the exit code
    // is decided on, beside the ratio: `bench-compare` judges the count when no message
    // row ran and the ratio is `null` (card 161), and reads neither the shares nor the
    // names.
    let _ = writeln!(
        out,
        "  \"allocations_by_benchmark\": {{{}}},",
        json_object(&allocations_by_benchmark)
    );
    let _ = writeln!(out, "  \"allocations\": {allocations},");
    let _ = writeln!(
        out,
        "  \"allocations_per_message\": {},",
        allocations_per_message.map_or_else(|| "null".to_string(), |ratio| ratio.to_string())
    );
    let _ = writeln!(out, "  \"clock_step_ns\": {clock_step},");
    let purged_json: BTreeMap<String, String> = purged_by_benchmark
        .iter()
        .map(|(name, purged)| {
            (
                name.clone(),
                format!(
                    "{{\"during_least\": {}, \"pile_of_that_run\": {}, \"outlasted_every_run\": {}}}",
                    purged.during, purged.pile, purged.outlasted
                ),
            )
        })
        .collect();
    let _ = writeln!(
        out,
        "  \"segments_purged\": {{{}}},",
        json_object(&purged_json)
    );
    let _ = writeln!(out, "  \"benchmarks\": {{");
    let entries: Vec<String> = benchmarks
        .iter()
        .map(|(name, s)| {
            let mut line = String::new();
            json_summary(
                &mut line,
                name,
                s,
                runs.get(name).map_or(&[][..], Vec::as_slice),
            );
            line
        })
        .collect();
    let _ = writeln!(out, "{}", entries.join(",\n"));
    let _ = writeln!(out, "  }}");
    let _ = writeln!(out, "}}");

    if let Some(dir) = &options.out {
        if let Err(e) = std::fs::create_dir_all(dir) {
            eprintln!("cavalry-bench: creating {}: {e}", dir.display());
            return ExitCode::FAILURE;
        }
        let path = dir.join(format!("{}-{date_unix}.json", options.profile));
        if let Err(e) = std::fs::write(&path, &out) {
            eprintln!("cavalry-bench: writing {}: {e}", path.display());
            return ExitCode::FAILURE;
        }
        println!("  written to {}", path.display());
    }

    if let Some(message) = allocation_failure(&allocations_by_benchmark, first_allocation()) {
        eprintln!("cavalry-bench: {message}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A histogram from `(advance, pairs)` entries, every other advance unseen.
    fn counts(advances: &[(usize, u32)]) -> [u32; STEP_ADVANCES] {
        let mut counts = [0u32; STEP_ADVANCES];
        for &(advance, n) in advances {
            counts[advance] = n;
        }
        counts
    }

    /// The bench host's counter on its publisher CPU at 5712454 (ADR 0029, Evidence):
    /// 37 ticks in 965,497 pairs of a million, 74 in 11,203, and the one-tick residual in
    /// 23,282, which a divisor over everything turned into a step of 1. Two more runs of
    /// the same loop on 2026-10-28 counted 37: 968,470, 1: 24,772, 74: 6,758, and
    /// 37: 972,972, 1: 27,027.
    #[test]
    fn the_bench_hosts_counter_steps_by_37_ticks_despite_its_residual() {
        let bench = counts(&[(37, 965_497), (1, 23_282), (74, 11_203)]);
        assert_eq!(step_ticks(&bench, 18, STEP_PAIRS), 37);
    }

    /// kip's counter on its publisher CPU on 2026-10-28, from `clock_step`'s loop printing
    /// its counts: every advance even, 26 to 34 ticks, so the step is 2 ticks, a third of
    /// a nanosecond, and the harness prints `1 ns (2 ticks)`.
    #[test]
    fn kips_counter_steps_by_2_ticks() {
        let kip = counts(&[
            (26, 6_383),
            (28, 216_425),
            (30, 571_482),
            (32, 173_417),
            (34, 32_290),
        ]);
        assert_eq!(step_ticks(&kip, 3, STEP_PAIRS), 2);
    }

    /// The Apple silicon laptop pull request 58 was written on, a million pairs of
    /// `quanta` raw readings in `clock_step`'s own loop (card 154): the counter counts at
    /// 1 GHz and moves 24 million times a second, so 987,728 pairs advanced by none,
    /// 3,318 by 41 ticks and 8,942 by 42, with 18, 58 and 59 a few times each. A
    /// divisor over 41 and 42 read 1; the jump is the step, and the smaller of the two
    /// sizes it comes in, 41 ticks, 41 ns (ADR 0037).
    #[test]
    fn a_counter_that_moves_less_often_than_it_is_read_steps_by_its_jump() {
        let laptop = counts(&[(41, 3_318), (42, 8_942), (18, 3), (58, 2), (59, 4)]);
        assert_eq!(step_ticks(&laptop, 987_728, STEP_PAIRS), 41);
    }

    /// The macOS CI runner's counter ticks at 24 MHz itself: most pairs read the same
    /// value and the rest are one tick apart, 42 ns, as before (ADR 0029).
    #[test]
    fn a_counter_read_faster_than_it_ticks_steps_by_one_tick() {
        let runner = counts(&[(1, 12_000), (2, 30)]);
        assert_eq!(step_ticks(&runner, 987_970, STEP_PAIRS), 1);
    }

    /// Just under half the pairs unmoved is still a counter that advances on most
    /// readings, read by the divisor: the bench host with a slow half would read 37.
    #[test]
    fn the_jump_rule_needs_most_pairs_unmoved() {
        let half = counts(&[(41, 200_000), (42, 300_000)]);
        assert_eq!(
            step_ticks(&half, 500_000, STEP_PAIRS),
            1,
            "41 and 42 divide to 1"
        );
        assert_eq!(step_ticks(&half, 500_001, STEP_PAIRS), 41);
    }

    /// An advance in fewer than one pair in a thousand is an interrupt or a migration,
    /// whatever it would divide the step to; at one in a thousand it counts.
    #[test]
    fn a_rare_advance_is_left_out() {
        assert_eq!(
            step_ticks(&counts(&[(37, 998_000), (1_001, 999)]), 0, STEP_PAIRS),
            37
        );
        assert_eq!(
            step_ticks(&counts(&[(37, 998_000), (1_001, 1_000)]), 0, STEP_PAIRS),
            1
        );
    }

    /// A residual below half the most frequent advance is left out however often it
    /// occurs; at half it is a step.
    #[test]
    fn a_residual_below_half_the_mode_is_left_out() {
        assert_eq!(
            step_ticks(&counts(&[(40, 500_000), (19, 400_000)]), 0, STEP_PAIRS),
            40
        );
        assert_eq!(
            step_ticks(&counts(&[(40, 500_000), (20, 400_000)]), 0, STEP_PAIRS),
            20
        );
    }

    /// No frequent advance at all reads one tick: the floor is never zero.
    #[test]
    fn an_empty_histogram_reads_one_tick() {
        assert_eq!(step_ticks(&counts(&[]), 0, STEP_PAIRS), 1);
        assert_eq!(step_ticks(&counts(&[]), STEP_PAIRS, STEP_PAIRS), 1);
    }

    /// `parse` over `args` with a fixed profile and no `--pin`, so no CPU is read and
    /// the environment's profile plays no part.
    fn parsed(args: &[&str]) -> Result<Options, String> {
        let mut all = vec!["--profile".to_string(), "p".to_string()];
        all.extend(args.iter().map(ToString::to_string));
        parse(&all)
    }

    /// `parse` over `args` that must parse.
    fn options(args: &[&str]) -> Options {
        match parsed(args) {
            Ok(options) => options,
            Err(error) => panic!("{args:?} did not parse: {error}"),
        }
    }

    /// Without `--only`, every benchmark runs, in `Benchmark::ALL`'s order, and the
    /// profile is the one given.
    #[test]
    fn without_only_every_benchmark_runs() {
        let options = options(&[]);
        assert_eq!(options.benchmarks(), Benchmark::ALL.to_vec());
        assert_eq!(options.profile, "p");
    }

    /// `--only` with a full slot row name, as the table writes it, admits the pair
    /// that writes the row and nothing else, and the result goes under `-only`. The
    /// pair was admitted on its prefix alone, `slot_padding_64`, which the full name
    /// does not contain, so `--only slot_padding_64_load` ran nothing.
    #[test]
    fn only_with_a_full_slot_row_name_admits_its_pair() {
        for row in ["slot_padding_64_load", "slot_padding_64_store"] {
            let options = options(&["--only", row]);
            assert!(options.wanted(row));
            assert_eq!(options.benchmarks(), vec![Benchmark::Slot { spacing: 64 }]);
            assert_eq!(options.profile, "p-only");
        }
    }

    /// `--only` admits a message benchmark on either of its rows, since one run writes
    /// both, and a part of a name admits every benchmark with a row containing it.
    #[test]
    fn only_admits_a_benchmark_on_any_of_its_rows() {
        let exclusive = Benchmark::Log {
            log_type: LogType::Exclusive,
            name: "exclusive",
        };
        for row in ["claim_commit_32_exclusive", "one_way_32_exclusive"] {
            assert_eq!(options(&["--only", row]).benchmarks(), vec![exclusive]);
        }
        assert_eq!(
            options(&["--only", "one_way_32_udp"]).benchmarks(),
            vec![Benchmark::Udp, Benchmark::UdpMdc],
            "a name one row contains is in the mdc row too"
        );
        assert_eq!(
            options(&["--only", "one_way_32_udp_mdc"]).benchmarks(),
            vec![Benchmark::UdpMdc]
        );
        assert_eq!(
            options(&["--only", "slot_padding"]).benchmarks(),
            vec![
                Benchmark::Slot { spacing: 0 },
                Benchmark::Slot { spacing: 64 },
                Benchmark::Slot { spacing: 128 },
            ]
        );
        // The rows carry the body, so `--body` changes what a name must contain.
        assert_eq!(
            options(&["--only", "record_block_64", "--body", "64"]).benchmarks(),
            vec![Benchmark::Record]
        );
    }

    /// `--only` with a name no row contains is an error that lists every row of a full
    /// pass, so the operator knows what to pass, in place of a run that wrote an empty
    /// result and exited 0.
    #[test]
    fn only_with_no_matching_row_is_an_error_listing_the_rows() {
        let Err(error) = parsed(&["--only", "slot_padding_96"]) else {
            panic!("--only slot_padding_96 parsed, and no row's name contains it");
        };
        assert!(error.starts_with("--only slot_padding_96:"), "{error}");
        // The timer, two rows each of the seven message benchmarks and the three slot
        // pairs, the `_at_tail` row of each of the five shared-memory message
        // benchmarks (ADR 0127), and the record row.
        let rows = options(&[]).rows();
        assert_eq!(rows.len(), 27);
        assert_eq!(
            rows.iter().filter(|row| row.ends_with("_at_tail")).count(),
            5
        );
        assert!(
            !rows
                .iter()
                .any(|row| row.contains("udp") && row.ends_with("_at_tail"))
        );
        for row in rows {
            assert!(error.contains(&row), "{error} does not list {row}");
        }
    }

    /// `--pin` takes three CPUs, the receiver left out, or four, all distinct.
    #[test]
    fn pin_takes_three_or_four_distinct_cpus() {
        let three = parse_pin("8,10,12").expect("three parse");
        assert_eq!(
            three,
            Pins {
                publisher: 8,
                subscriber: 10,
                conductor: 12,
                receiver: None
            }
        );
        assert_eq!(three.list(), "8,10,12");
        assert_eq!(three.json(), "[8, 10, 12]");
        let four = parse_pin("4,5,6,7").expect("four parse");
        assert_eq!(four.receiver, Some(7));
        assert_eq!(four.list(), "4,5,6,7");
        assert_eq!(four.json(), "[4, 5, 6, 7]");
        assert!(four.contains(7) && !four.contains(8));
        for text in ["8,10", "8,10,12,14,16", "8,10,12,12", "8,10,8", "8,10,x"] {
            assert!(parse_pin(text).is_err(), "{text} parsed");
        }
    }

    /// Three pins refuse a UDP row, which needs the fourth for the receiver, and admit
    /// a run without one; four admit both.
    #[test]
    fn three_pins_refuse_a_udp_row() {
        let three = parse_pin("8,10,12").expect("three parse");
        let four = parse_pin("8,10,12,14").expect("four parse");
        assert!(check_pins(three, false).is_ok());
        let error = check_pins(three, true).expect_err("a UDP row needs four");
        assert!(
            error.contains("--pin 8,10,12")
                && error.contains("fourth")
                && error.contains("docs/how-to/run-the-bench.md#when-it-does-not-work"),
            "{error}"
        );
        assert!(check_pins(four, true).is_ok());
    }

    /// The link rows need both ends, the profile gets `-link`, `--only` and a short body
    /// are refused, and `--echo` needs the ends too and leaves the profile alone.
    #[test]
    fn the_link_rows_need_both_ends() {
        for args in [
            ["--link-here", "bench-link:40182"].as_slice(),
            ["--link-peer", "grip-link:40183"].as_slice(),
            ["--echo"].as_slice(),
        ] {
            let Err(error) = parsed(args) else {
                panic!("{args:?} parsed, and one end alone is refused");
            };
            assert!(
                error.contains("--link-here and --link-peer go together"),
                "{error}"
            );
        }
        let both = [
            "--link-here",
            "bench-link:40182",
            "--link-peer",
            "grip-link:40183",
        ];
        let link = options(&both);
        assert_eq!(
            link.link,
            Some(Link {
                here: "bench-link:40182".into(),
                peer: "grip-link:40183".into(),
                echo: false
            })
        );
        assert_eq!(link.profile, "p-link");
        assert_eq!(
            link.link.as_ref().map(Link::here_channel).as_deref(),
            Some("cavalry:udp?endpoint=bench-link:40182")
        );
        let mut echo = both.to_vec();
        echo.push("--echo");
        let echo = options(&echo);
        assert!(echo.link.as_ref().is_some_and(|link| link.echo));
        assert_eq!(echo.profile, "p");
        let mut only = both.to_vec();
        only.extend(["--only", "udp"]);
        assert!(matches!(parsed(&only), Err(error) if error.contains("--only chooses")));
        let mut short = both.to_vec();
        short.extend(["--body", "16"]);
        assert!(matches!(parsed(&short), Err(error) if error.contains("at least 24")));
    }

    /// The UDP rows run a tenth of the messages, never none, after their own warm-up;
    /// `--warmup` sets theirs as it sets the others'.
    #[test]
    fn the_udp_rows_run_a_tenth() {
        let defaults = options(&[]);
        assert_eq!(defaults.udp_messages(), 100_000);
        assert_eq!(defaults.udp_warmup(), 10_000);
        assert_eq!(options(&["--messages", "5"]).udp_messages(), 1);
        assert_eq!(options(&["--warmup", "7"]).udp_warmup(), 7);
    }

    /// A message row keeps every sample, so `--messages` has a bound and says why.
    #[test]
    fn messages_are_bounded_by_what_a_row_keeps() {
        assert_eq!(options(&["--messages", "100000000"]).messages, 100_000_000);
        let error = parsed(&["--messages", "100000001"])
            .err()
            .expect("over the bound");
        assert!(error.contains("ADR 0090"), "{error}");
        assert!(error.contains("--repeat"), "{error}");
    }

    /// A loop's samples are kept in the order they were taken and its histogram is made
    /// of them afterwards, with the harness's bounds and precision: the same count, the
    /// same percentiles and the same largest sample as recording each one as it came.
    /// The room is made at setup and is never grown: a loop that took more than it was
    /// sized for does not get a row.
    #[test]
    fn a_loops_samples_make_the_histogram_recording_them_would_have() {
        let values: Vec<u64> = (0..100_000u64)
            .map(|i| 20 + (i * 2_654_435_761) % 977 + if i % 9_973 == 0 { 250_000 } else { 0 })
            .collect();
        let mut samples = Samples::with_capacity(values.len() as u64);
        assert_eq!(samples.far.len(), values.len());
        assert_eq!(samples.kept, 0);
        let mut direct = histogram();
        for value in &values {
            samples.record(*value);
            direct.saturating_record(*value);
        }
        assert_eq!(samples.far.len(), values.len(), "the room was grown");
        // The usual samples were counted and the others kept, in order.
        let near = values.iter().filter(|v| **v < NEAR_NS as u64).count();
        assert!(near > 10_000 && near < 90_000, "{near}");
        let counted: u64 = samples.near.iter().map(|c| u64::from(*c)).sum();
        assert_eq!(counted, near as u64);
        let far: Vec<u64> = values
            .iter()
            .copied()
            .filter(|v| *v >= NEAR_NS as u64)
            .collect();
        assert_eq!(samples.far[..samples.kept], far);
        let at_255 = values.iter().filter(|v| **v == 255).count();
        assert_eq!(samples.near[255] as usize, at_255);
        let made = samples.histogram().expect("no sample beyond the room");
        assert_eq!(made.len(), direct.len());
        for quantile in [0.5, 0.99, 0.9999, 1.0] {
            assert_eq!(
                made.value_at_quantile(quantile),
                direct.value_at_quantile(quantile),
                "{quantile}"
            );
        }
        assert_eq!(made.max(), direct.max());
        // A value past the histogram's range saturates there, as it did.
        let mut far = Samples::with_capacity(1);
        far.record(u64::MAX);
        assert_eq!(
            far.histogram().expect("one sample").max(),
            histogram_with(&[u64::MAX]).max()
        );
        // One sample too many for the buffer is counted, not kept, and the row is
        // refused; samples under the bound need no room.
        let mut small = Samples::with_capacity(2);
        for value in [5, 300, 6, 400, 7, 500] {
            small.record(value);
        }
        assert_eq!(small.far, vec![300, 400]);
        assert_eq!((small.kept, small.beyond), (2, 1));
        assert_eq!((small.near[5], small.near[6], small.near[7]), (1, 1, 1));
        let error = small.histogram().expect_err("one sample beyond the room");
        assert!(error.contains("1 samples more than the 2"), "{error}");
        // A loop whose samples are all usual ones reports its own least and largest:
        // a count of none moves neither, as recording none of a value would.
        let mut usual = Samples::with_capacity(4);
        for value in [40, 41, 41, 90] {
            usual.record(value);
        }
        let made = usual.histogram().expect("four samples");
        assert_eq!((made.len(), made.min(), made.max()), (4, 40, 90));
        assert_eq!(usual.kept, 0);
        // A loop of no messages has no samples and an empty histogram.
        let empty = Samples::with_capacity(0).histogram().expect("empty");
        assert_eq!((empty.len(), empty.max()), (0, 0));
    }

    fn histogram_with(values: &[u64]) -> Histogram<u64> {
        let mut hist = histogram();
        for value in values {
            hist.saturating_record(*value);
        }
        hist
    }

    /// A pass keeps each message benchmark's allocations under its name, so that the
    /// failure can name the loop that allocated, and its messages in the sum.
    #[test]
    fn a_pass_keeps_allocations_by_benchmark() {
        let run = |allocations, two_parts: bool| {
            let empty = Summary {
                count: 0,
                p50_ns: 0,
                p99_ns: 0,
                p99_99_ns: 0,
                max_ns: 0,
                rate_per_s: 0.0,
            };
            LogRun {
                claim_commit: empty.clone(),
                one_way: empty.clone(),
                claim_at_tail: two_parts.then(|| empty.clone()),
                held_polls: two_parts.then_some(7),
                retries: 0,
                allocations,
                producer_position_loads: None,
                purged: None,
            }
        };
        let mut pass = Pass::default();
        pass.insert_message_run(Benchmark::Udp, "udp", 32, run(1, false), 10);
        pass.insert_message_run(
            Benchmark::Client {
                recorded: false,
                purging: false,
                name: "client",
            },
            "client",
            32,
            run(0, true),
            100,
        );
        assert_eq!(
            pass.allocations,
            BTreeMap::from([("client".to_string(), 0), ("udp".to_string(), 1)])
        );
        // The client benchmark's window covered both parts of its loop, 100 messages
        // each (ADR 0127); the UDP benchmark's loop has one.
        assert_eq!(pass.messages_measured, 210);
        assert_eq!(
            pass.benchmarks
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            [
                "claim_commit_32_client",
                "claim_commit_32_client_at_tail",
                "claim_commit_32_udp",
                "one_way_32_client",
                "one_way_32_udp",
            ]
        );
        assert_eq!(pass.held_polls, BTreeMap::from([("client".to_string(), 7)]));
    }

    /// A held subscriber leaves the publisher 64 messages, or a quarter of the window
    /// when the window holds fewer than 256 frames, and one at the least, so that
    /// holding it never back-pressures the publisher (ADR 0127).
    #[test]
    fn a_held_subscriber_leaves_64_messages_or_a_quarter_of_the_window() {
        // The log rows' default: a 4 MiB term's window of 2 MiB, 64-byte frames.
        assert_eq!(Held::new(2 * 1024 * 1024, 64).messages, 64);
        // The driver's: a 32 MiB window, the largest frame of the MTU.
        assert_eq!(Held::new(32 * 1024 * 1024, 1408).messages, 64);
        // The least term, 64 KiB: a window of 512 frames of 64 bytes.
        assert_eq!(Held::new(32 * 1024, 64).messages, 64);
        // The same window in the MTU's largest frames holds 23: a quarter is 5.
        assert_eq!(Held::new(32 * 1024, 1408).messages, 5);
        // A window of fewer than four frames still leaves one.
        assert_eq!(Held::new(1024, 1408).messages, 1);
    }

    /// The stay is the time the publisher has been taking to claim the messages it is
    /// left, by what the subscriber drained over the part so far, within its bounds;
    /// until that many have been drained the stay in force stands.
    #[test]
    fn a_stay_follows_the_drained_rate_within_its_bounds() {
        // Fewer drained than a stay leaves: the rate is not known yet.
        assert_eq!(Held::stay_ns(64, 63, 3_000, HOLD_FIRST_NS), HOLD_FIRST_NS);
        // 20 million a second, `grip`'s client row held: 3.2 µs for 64 messages.
        assert_eq!(Held::stay_ns(64, 20_000_000, 1_000_000_000, 4_000), 3_200);
        // 10 million a second, `bench`'s: 6.4 µs.
        assert_eq!(Held::stay_ns(64, 10_000_000, 1_000_000_000, 4_000), 6_400);
        // 68 million a second, a laptop's: under a microsecond, and inside the bounds.
        assert_eq!(Held::stay_ns(64, 68_000_000, 1_000_000_000, 4_000), 941);
        // A publisher that stalled for ten seconds does not hold the subscriber away
        // for more than the bound, and a rate past any measured still leaves a stay.
        assert_eq!(Held::stay_ns(64, 64, 10_000_000_000, 4_000), HOLD_MOST_NS);
        assert_eq!(
            Held::stay_ns(64, 5_000_000, 1_000_000, 4_000),
            HOLD_LEAST_NS
        );
        // A quarter of a small window: 5 messages at 10 million a second.
        assert_eq!(Held::stay_ns(5, 10_000_000, 1_000_000_000, 4_000), 500);
    }

    /// Over the runs the held subscriber's short polls keep the fewest and the most,
    /// which is what the line under the table and the result's `held_polls` say.
    #[test]
    fn the_held_polls_over_runs_keep_the_fewest_and_the_most() {
        let first = HeldPolls {
            fewest: 78_300,
            most: 78_300,
        };
        let over = first.and_run(78_100).and_run(78_900);
        assert_eq!(
            over,
            HeldPolls {
                fewest: 78_100,
                most: 78_900
            }
        );
        assert_eq!(over.to_string(), "78100 to 78900");
    }

    /// A run whose loops allocated fails naming the count, the benchmarks that made it
    /// and the anchor, and one whose every benchmark counted 0 does not fail.
    #[test]
    fn the_allocation_failure_names_the_benchmarks_that_allocated() {
        let mut by_benchmark = BTreeMap::from([("client".to_string(), 0), ("udp".to_string(), 0)]);
        assert_eq!(allocation_failure(&by_benchmark, None), None);
        by_benchmark.insert("udp".to_string(), 1);
        by_benchmark.insert("record".to_string(), 2);
        let message = allocation_failure(&by_benchmark, None).expect("three allocations fail");
        assert!(
            message.contains("allocated 3 times")
                && message.contains("by benchmark record 2, udp 1;")
                && !message.contains("client")
                && message.contains("docs/how-to/run-the-bench.md#when-it-does-not-work"),
            "{message}"
        );
    }

    /// The failure's message carries the first allocation's backtrace when one was
    /// captured, and says so when none was.
    #[test]
    fn the_failure_carries_the_first_allocations_backtrace() {
        let by_benchmark = BTreeMap::from([("udp".to_string(), 1)]);
        let frames = "   0: alloc::raw_vec::grow\n   1: cavalry_bench::entry";
        let message =
            allocation_failure(&by_benchmark, Some(frames)).expect("one allocation fails");
        assert!(
            message.contains("allocated 1 times, by benchmark udp 1"),
            "{message}"
        );
        assert!(message.contains("frame by frame"), "{message}");
        assert!(message.contains("0: alloc::raw_vec::grow"), "{message}");
        let message = allocation_failure(&by_benchmark, None).expect("one allocation fails");
        assert!(message.contains("no backtrace was captured"), "{message}");
    }

    /// The tests that open a counting window take this first, so they run one at a
    /// time: tracking is process-wide, and one test's window closing would stop the
    /// count inside another's. The tests that open none run beside them, and their
    /// allocations count in an open window, so a window's count is a lower bound.
    static ONE_WINDOW: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn one_window() -> std::sync::MutexGuard<'static, ()> {
        ONE_WINDOW
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// A counting window counts the allocations made while it is open and keeps the
    /// first one's backtrace, captured inside the allocator's hook.
    #[test]
    fn a_counting_window_counts_and_keeps_the_first_backtrace() {
        let _one = one_window();
        // The tracker is process-wide and set once; another test may have set it.
        let _ = AllocationRegistry::set_global_tracker(CountingTracker);
        let window = Counting::open();
        let grown: Vec<u8> = std::hint::black_box(vec![7u8; 4096]);
        let counted = window.close();
        assert_eq!(grown.len(), 4096);
        assert!(counted >= 1, "counted {counted}");
        let first = first_allocation().expect("the first allocation's backtrace");
        assert!(!first.is_empty());
    }

    /// A vector grown past a capacity it already had counts: the allocator keeps
    /// `GlobalAlloc`'s default `realloc`, which allocates anew through the hooked
    /// `alloc`, copies and frees. `stats_alloc` counted a reallocation apart from the
    /// allocations the gate read, so before ADR 0047 none of these counted.
    #[test]
    fn a_counting_window_counts_a_vector_grown_past_its_capacity() {
        // Each grow below is from a capacity of one or more, so each is a reallocation
        // and none an allocation from empty; 64 of them, so that the count is the
        // grows' and not the few allocations another test makes inside the window.
        const GROWS: usize = 64;
        let _one = one_window();
        let _ = AllocationRegistry::set_global_tracker(CountingTracker);
        let mut grown: Vec<u8> = Vec::with_capacity(1);
        grown.push(0);
        let window = Counting::open();
        for _ in 0..GROWS {
            grown.reserve_exact(1);
            grown.push(7);
            std::hint::black_box(&mut grown);
        }
        let counted = window.close();
        assert_eq!(grown.len(), GROWS + 1);
        assert!(
            counted >= GROWS,
            "counted {counted} in {GROWS} reallocations"
        );
    }

    /// A pile is a stopped recording the driver's open leaves alone: its slot holds
    /// the stop at the end of its last file, every file is there at the segment length
    /// and sparse, the recovery pass finds nothing to repair, and the next recording
    /// takes the next slot.
    #[test]
    fn a_pile_is_a_stopped_recording_the_driver_leaves_alone() {
        use cavalry_log::catalog::CatalogReader;
        use cavalry_log::dir::{DirError, Recovery};
        let dir = std::env::temp_dir().join(format!("cavalry-bench-pile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let pile = build_pile(&dir, 8).expect("the pile");
        assert_eq!((pile.recording_id, pile.segments), (0, 8));
        let reader = CatalogReader::open(&dir).expect("the catalog");
        assert_eq!(reader.slots().expect("slots"), 1);
        let slot = reader.get(0).expect("slot 0").expect("the pile's slot");
        assert_eq!(slot.stop_position(), pile.stop_position());
        assert!(!slot.is_live());
        for k in 0..8 {
            let path = dir.join(segment_file_name(0, k * pile.segment_length));
            let length = std::fs::metadata(&path).expect("the file").len();
            assert_eq!(length, pile.segment_length as u64, "{}", path.display());
        }
        drop(reader);
        // The driver's open: recovery leaves the slot as it is, and a recording added
        // next takes slot 1. Another test of this process may be starting a child just
        // now, which has a copy of every open file until its exec, `build_pile`'s catalog
        // with its lock among them. So `locked` is waited out here, for 10 s at most.
        let now = realtime_nanos() as i64;
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let (mut log, recovery) = loop {
            match LogDir::open(&dir, now) {
                Err(DirError::Locked { .. }) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(1));
                }
                opened => break opened.expect("the driver's open"),
            }
        };
        assert_eq!(recovery, Recovery::default());
        assert_eq!(log.catalog().slots(), 1);
        let writer = log
            .start(
                &Recording {
                    recording_id: 0,
                    start_timestamp: now,
                    start_position: 0,
                    initial_term_id: 7,
                    term_length: 64 * 1024,
                    mtu_length: MTU as i32,
                    session_id: 1,
                    stream_id: STREAM_ID,
                    channel: "cavalry:ipc",
                    source_identity: "cavalry:ipc",
                },
                now,
            )
            .expect("the next recording");
        assert_eq!(writer.recording_id(), 1);
        drop(writer);
        drop(log);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A pile is what the file system removes in the pile's seconds, within its
    /// bounds: the laptop's and the Linux host's measured rates, and both ends.
    #[test]
    fn a_pile_is_sized_by_the_removal_rate_within_its_bounds() {
        assert_eq!(pile_segments(0.0), PILE_LEAST);
        assert_eq!(pile_segments(f64::NAN), PILE_LEAST);
        assert_eq!(pile_segments(22_000.0), 55_000);
        assert_eq!(pile_segments(300_000.0), 750_000);
        assert_eq!(pile_segments(590_000.0), PILE_MOST);
        assert_eq!(pile_segments(5_000_000.0), PILE_MOST);
        assert_eq!(pile_segments(f64::INFINITY), PILE_MOST);
    }

    /// The probe measures a rate above zero, in a directory of its own beside the log
    /// directory, and leaves neither it nor the log directory behind.
    #[test]
    fn the_probe_measures_a_removal_rate_and_leaves_nothing_behind() {
        let log_dir =
            std::env::temp_dir().join(format!("cavalry-bench-probe-{}.log", std::process::id()));
        let rate = removal_rate(&log_dir).expect("the probe");
        assert!(rate.is_finite() && rate > 0.0, "{rate}");
        assert!(!log_dir.with_extension("probe").exists());
        assert!(!log_dir.exists());
    }

    /// An empty directory of the test's own to stand for the bench directory.
    fn sweep_scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sweep-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the scratch directory");
        dir
    }

    /// The names left in a scratch directory, sorted.
    fn names_in(dir: &std::path::Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .expect("the scratch directory")
            .map(|entry| {
                entry
                    .expect("an entry")
                    .file_name()
                    .into_string()
                    .expect("a name")
            })
            .collect();
        names.sort();
        names
    }

    /// A name is the harness's when the process id stands where the harness puts it,
    /// written as the harness writes it.
    #[test]
    fn a_bench_directorys_owner_is_read_from_its_name_and_no_other_name_has_one() {
        assert_eq!(
            bench_dir_owner("cavalry-bench-1205210-link"),
            Some(1_205_210)
        );
        assert_eq!(
            bench_dir_owner("cavalry-bench-77-recorded_purging.log"),
            Some(77)
        );
        assert_eq!(bench_dir_owner("cavalry-bench-77-udp-mdc"), Some(77));
        for name in [
            "cavalry-bench-pile-77",
            "cavalry-bench-probe-77.log",
            "cavalry-bench-77",
            "cavalry-bench--77-link",
            "cavalry-bench-77x-link",
            "cavalry-bench-+77-link",
            "cavalry-bench-077-link",
            "cavalry-bench-0-link",
            "cavalry-bench-4294967296-link",
            "cavalry-77-link",
            "cavalry-driver-77",
            "",
        ] {
            assert_eq!(bench_dir_owner(name), None, "{name}");
        }
    }

    /// What a killed process left goes, whole: its row's directory with the files in
    /// it, the log directory and the probe beside it, and a file under its name. What a
    /// running process keeps stays, and so does every name the harness did not give.
    /// A running process is asked for once, however many entries it has; an ended one
    /// once while the answer holds, and at most once an entry.
    #[test]
    fn a_sweep_removes_a_dead_processs_entries_and_leaves_a_running_ones_and_other_names() {
        let dir = sweep_scratch("dead");
        let (dead, running) = (4_000_001_u32, 4_000_002_u32);
        for name in [
            format!("cavalry-bench-{dead}-recorded"),
            format!("cavalry-bench-{dead}-recorded.log"),
            format!("cavalry-bench-{dead}-recorded.probe"),
            format!("cavalry-bench-{running}-udp"),
            format!("cavalry-bench-{running}-udp.log"),
            "cavalry-bench-pile-4000001".to_string(),
            "cavalry-bench-+4000001-link".to_string(),
            "cavalry-driver".to_string(),
        ] {
            std::fs::create_dir_all(dir.join(&name).join("nested")).expect("an entry");
            std::fs::write(dir.join(&name).join("nested").join("file"), b"left").expect("a file");
        }
        std::fs::write(dir.join(format!("cavalry-bench-{dead}-file")), b"left").expect("a file");
        std::fs::write(dir.join("other.log"), b"kept").expect("a file");
        let mut kept = vec![
            format!("cavalry-bench-{running}-udp"),
            format!("cavalry-bench-{running}-udp.log"),
            "cavalry-bench-+4000001-link".to_string(),
            "cavalry-bench-pile-4000001".to_string(),
            "cavalry-driver".to_string(),
            "other.log".to_string(),
        ];
        kept.sort();

        let asked = std::cell::RefCell::new(Vec::new());
        let runs = |pid: u32| {
            asked.borrow_mut().push(pid);
            pid != dead
        };
        let swept = sweep_dead(&dir, |_| Some(true), runs);
        assert_eq!(
            swept,
            Swept {
                removed: 4,
                ..Swept::default()
            }
        );
        assert_eq!(names_in(&dir), kept);
        assert!(
            dir.join(format!("cavalry-bench-{running}-udp/nested/file"))
                .exists()
        );
        let asked = asked.into_inner();
        assert_eq!(asked.iter().filter(|pid| **pid == running).count(), 1);
        let dead_asks = asked.iter().filter(|pid| **pid == dead).count();
        assert!((1..=4).contains(&dead_asks), "{dead_asks}");
        let line = swept_line(&swept, &dir).expect("a line");
        assert!(
            line.starts_with("cavalry-bench: removed 4 entries under ")
                && line.ends_with("(docs/how-to/run-the-bench.md#when-it-does-not-work)")
                && !line.contains("another user"),
            "{line}"
        );
        // A second sweep finds nothing to do, and says nothing.
        let again = sweep_dead(&dir, |_| Some(true), |pid| pid != dead);
        assert_eq!(again, Swept::default());
        assert_eq!(swept_line(&again, &dir), None);
        std::fs::remove_dir_all(&dir).expect("removing the scratch directory");
    }

    /// Another user's entry of a process that has ended is counted and not touched,
    /// not a file of it, and the line says whose it is to remove.
    #[test]
    fn a_sweep_does_not_touch_another_users_entries_and_says_so() {
        let dir = sweep_scratch("others");
        let theirs = dir.join("cavalry-bench-4000001-link");
        let ours = dir.join("cavalry-bench-4000001-udp");
        for entry in [&theirs, &ours] {
            std::fs::create_dir_all(entry.join("nested")).expect("an entry");
            std::fs::write(entry.join("nested").join("file"), b"left").expect("a file");
        }
        let swept = sweep_dead(&dir, |path| Some(path != theirs), |_| false);
        assert_eq!(
            swept,
            Swept {
                removed: 1,
                others: 1,
                ..Swept::default()
            }
        );
        assert_eq!(names_in(&dir), ["cavalry-bench-4000001-link"]);
        assert!(theirs.join("nested").join("file").exists());
        let line = swept_line(&swept, &dir).expect("a line");
        assert!(
            line.starts_with("cavalry-bench: removed 1 entry under ")
                && line.contains("; 1 entry under ")
                && line.contains("belong to another user and were not touched")
                && line.ends_with("(docs/how-to/run-the-bench.md#when-it-does-not-work)"),
            "{line}"
        );
        // With nothing of this user's to remove, the line does not open with a removal.
        let swept = sweep_dead(&dir, |_| Some(false), |_| false);
        let line = swept_line(&swept, &dir).expect("a line");
        assert!(
            line.starts_with("cavalry-bench: 1 entry under ") && !line.contains("removed"),
            "{line}"
        );
        std::fs::remove_dir_all(&dir).expect("removing the scratch directory");
    }

    /// An entry of this user's that will not go, here a directory in it that cannot be
    /// written, is counted with its error and is not called another user's. It stays
    /// under the sweeping process's name. A user that file modes do not hold, root,
    /// removes it, and the test then has only that to see.
    #[cfg(unix)]
    #[test]
    fn a_sweep_reports_what_it_could_not_remove_with_the_error() {
        use std::os::unix::fs::PermissionsExt;
        let dir = sweep_scratch("failed");
        let entry = dir.join("cavalry-bench-4000001-link");
        std::fs::create_dir_all(entry.join("locked")).expect("an entry");
        std::fs::write(entry.join("locked").join("file"), b"left").expect("a file");
        let lock = |path: &std::path::Path, mode| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("modes");
        };
        lock(&entry.join("locked"), 0o555);

        let swept = sweep_dead(&dir, |_| Some(true), |_| false);
        let taken = dir.join(format!("cavalry-bench-{}-swept-0", std::process::id()));
        if taken.exists() {
            lock(&taken.join("locked"), 0o755);
            assert_eq!(
                (swept.removed, swept.others, swept.failed, swept.untold),
                (0, 0, 1, 0)
            );
            let line = swept_line(&swept, &dir).expect("a line");
            assert!(
                line.starts_with(
                    "cavalry-bench: 1 entry that such processes left could not be removed, \
                     the first: "
                ) && line.contains("-swept-0: ")
                    && !line.contains("another user")
                    && line.ends_with("(docs/how-to/run-the-bench.md#when-it-does-not-work)"),
                "{line}"
            );
        } else {
            assert_eq!(
                swept,
                Swept {
                    removed: 1,
                    ..Swept::default()
                }
            );
        }
        std::fs::remove_dir_all(&dir).expect("removing the scratch directory");
    }

    /// An entry another sweep took first is that sweep's to count: this one finds it
    /// gone and counts nothing, neither removed nor failed. The other sweep is played
    /// by the question itself, which removes the entry as it answers.
    #[test]
    fn an_entry_another_sweep_took_first_is_counted_by_neither_as_this_ones() {
        let dir = sweep_scratch("raced");
        let entry = dir.join("cavalry-bench-4000001-link");
        std::fs::create_dir_all(entry.join("nested")).expect("an entry");
        let swept = sweep_dead(
            &dir,
            |_| Some(true),
            |_| {
                std::fs::remove_dir_all(&entry).expect("the other sweep");
                false
            },
        );
        assert_eq!(swept, Swept::default());
        assert_eq!(swept_line(&swept, &dir), None);
        assert_eq!(names_in(&dir), Vec::<String>::new());
        // And one that is gone when its owner is asked for is not another user's.
        std::fs::create_dir_all(entry.join("nested")).expect("an entry");
        let swept = sweep_dead(
            &dir,
            |path| {
                std::fs::remove_dir_all(path).expect("the other sweep");
                owning_user(path).map(|_| true)
            },
            |_| false,
        );
        assert_eq!(swept, Swept::default());
        std::fs::remove_dir_all(&dir).expect("removing the scratch directory");
    }

    /// A name an earlier process with this one's id left in use is passed over, and
    /// the entry is taken under the next and removed.
    #[test]
    fn a_taken_name_already_in_use_is_passed_over() {
        let dir = sweep_scratch("names");
        let me = std::process::id();
        let stale = format!("cavalry-bench-{me}-swept-0");
        std::fs::create_dir_all(dir.join(&stale).join("nested")).expect("a stale entry");
        std::fs::create_dir_all(dir.join("cavalry-bench-4000001-link").join("nested"))
            .expect("an entry");
        assert_eq!(
            taken_name(&dir),
            Some(dir.join(format!("cavalry-bench-{me}-swept-1")))
        );
        let swept = sweep_dead(&dir, |_| Some(true), |pid| pid == me);
        assert_eq!(
            swept,
            Swept {
                removed: 1,
                ..Swept::default()
            }
        );
        assert_eq!(names_in(&dir), [stale]);
        std::fs::remove_dir_all(&dir).expect("removing the scratch directory");
    }

    /// The way to ask finds this process, or it is `Unknown` and says every process
    /// runs. Where it can tell, an id no process has does not run, and neither does a
    /// child that has ended and been waited for; and it tells this process's user,
    /// which is the owner of what this process creates.
    #[test]
    fn a_running_process_is_told_from_an_ended_one_or_nothing_is_called_ended() {
        let processes = Processes::detect();
        assert!(processes.runs(std::process::id()));
        assert!(Processes::Unknown.runs(u32::MAX - 1));
        if processes == Processes::Unknown {
            return;
        }
        #[cfg(unix)]
        assert!(processes.runs(std::os::unix::process::parent_id()));
        assert!(!processes.runs(u32::MAX - 1));
        let mut child =
            std::process::Command::new(std::env::current_exe().expect("this test binary"))
                .arg("--list")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("a child process");
        let pid = child.id();
        child.wait().expect("the child's end");
        assert!(!processes.runs(pid), "{pid}");
        #[cfg(unix)]
        {
            assert_eq!(Processes::Unknown.user(), None);
            let dir = sweep_scratch("user");
            assert_eq!(processes.user(), owning_user(&dir));
            std::fs::remove_dir_all(&dir).expect("removing the scratch directory");
        }
    }

    /// The user is the fourth number of the status file's `Uid:` line, the one files
    /// are created as, and a file without the line has none.
    #[test]
    fn the_file_system_user_is_read_from_a_status_files_uid_line() {
        let status = "Name:\tcavalry-bench\nUid:\t1000\t1001\t1002\t1003\nGid:\t7\t7\t7\t7\n";
        assert_eq!(status_user(status), Some(1003));
        assert_eq!(
            status_user("Name:\tcavalry-bench\nGid:\t7\t7\t7\t7\n"),
            None
        );
        assert_eq!(status_user("Uid:\t1000\t1001\n"), None);
    }

    /// The harness's own sweep takes this user's entry of an ended process and leaves
    /// one named for this process.
    #[cfg(unix)]
    #[test]
    fn the_harnesss_sweep_removes_this_users_dead_entries_and_keeps_this_processs() {
        let processes = Processes::detect();
        if processes == Processes::Unknown {
            return;
        }
        let dir = sweep_scratch("own");
        let dead = format!("cavalry-bench-{}-recorded", u32::MAX - 1);
        let alive = format!("cavalry-bench-{}-udp", std::process::id());
        for name in [&dead, &alive] {
            std::fs::create_dir_all(dir.join(name).join("nested")).expect("an entry");
        }
        let swept = sweep_as(&dir, processes);
        assert_eq!(
            swept,
            Swept {
                removed: 1,
                ..Swept::default()
            }
        );
        assert_eq!(names_in(&dir), [alive]);
        std::fs::remove_dir_all(&dir).expect("removing the scratch directory");
    }

    /// Where no way to ask finds this process, nothing is touched, and the line says
    /// how many entries are named for other processes and that none was removed.
    #[test]
    fn a_sweep_that_cannot_tell_an_ended_process_touches_nothing_and_says_what_is_there() {
        let dir = sweep_scratch("untold");
        let mut names = vec![
            format!("cavalry-bench-{}-recorded", u32::MAX - 1),
            format!("cavalry-bench-{}-recorded.log", u32::MAX - 1),
            format!("cavalry-bench-{}-udp", std::process::id()),
            "cavalry-driver".to_string(),
        ];
        for name in &names {
            std::fs::create_dir_all(dir.join(name).join("nested")).expect("an entry");
        }
        names.sort();
        let swept = sweep_as(&dir, Processes::Unknown);
        assert_eq!(
            swept,
            Swept {
                untold: 2,
                untold_why: UNTOLD_PROCESSES,
                ..Swept::default()
            }
        );
        assert_eq!(names_in(&dir), names);
        let line = swept_line(&swept, &dir).expect("a line");
        assert!(
            line.starts_with("cavalry-bench: 2 entries under ")
                && line.contains("none was removed: which of them have ended cannot be told")
                && line.ends_with("(docs/how-to/run-the-bench.md#when-it-does-not-work)"),
            "{line}"
        );
        // The other reason is given as itself, not as this one.
        let line = swept_line(
            &Swept {
                untold: 1,
                untold_why: UNTOLD_USER,
                ..Swept::default()
            },
            &dir,
        )
        .expect("a line");
        assert!(
            line.contains("1 entry under ")
                && line.contains("none was removed: this process's user could not be read")
                && !line.contains("/proc"),
            "{line}"
        );
        std::fs::remove_dir_all(&dir).expect("removing the scratch directory");
    }

    /// A purge the driver refuses ends the purger at once: while the run waits for the
    /// first file, `failed` has the refusal's own code and message, and not nothing
    /// until the release, which would have the run report a stuck replayer after a
    /// minute. A recording the catalog does not hold is code 21.
    #[test]
    fn a_purge_the_driver_refuses_is_the_purgers_failure_at_once() {
        let dir =
            std::env::temp_dir().join(format!("cavalry-bench-refused-{}", std::process::id()));
        let log_dir = dir.with_extension("log");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&log_dir);
        let driver = Driver::start(&dir, &log_dir).expect("the driver");
        // The log directory is new, so its catalog holds no recording 7.
        let pile = Pile {
            recording_id: 7,
            segments: 1,
            segment_length: i64::from(SEGMENT_FILE_LENGTH),
        };
        let mut purger = Purger::spawn(&dir, &pile, None).expect("the purger");
        let deadline = Instant::now() + Duration::from_secs(5);
        let message = loop {
            if let Some(message) = purger.failed() {
                break message;
            }
            assert!(
                Instant::now() < deadline,
                "the refused purge is not the purger's failure after 5 s"
            );
            thread::sleep(Duration::from_millis(1));
        };
        assert!(
            message.starts_with("purging the pile: command refused"),
            "{message}"
        );
        assert!(message.contains("error code 21"), "{message}");
        drop(purger);
        drop(driver);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&log_dir);
    }

    /// The recorded benchmark of [`Benchmark::ALL`], wherever it stands there.
    fn recorded_benchmark() -> Benchmark {
        *Benchmark::ALL
            .iter()
            .find(|benchmark| {
                matches!(
                    benchmark,
                    Benchmark::Client {
                        recorded: true,
                        purging: false,
                        ..
                    }
                )
            })
            .expect("the recorded benchmark")
    }

    /// `--purging` adds the recorded rows with a purge running, right after the
    /// recorded rows, and the rows grow by its three: the claim, the one-way and the
    /// claim with the subscriber at the tail (ADR 0127).
    #[test]
    fn purging_adds_the_recorded_purging_benchmark_after_recorded() {
        let without = options(&[]).rows().len();
        let options = options(&["--purging"]);
        let recorded = Benchmark::ALL
            .iter()
            .position(|benchmark| *benchmark == recorded_benchmark())
            .expect("the recorded benchmark");
        let mut expected = Benchmark::ALL.to_vec();
        expected.insert(recorded + 1, Benchmark::PURGING);
        assert_eq!(options.benchmarks(), expected);
        assert_eq!(options.rows().len(), without + 3);
        assert!(
            options
                .rows()
                .contains(&"one_way_32_recorded_purging".to_string())
        );
        assert!(
            options
                .rows()
                .contains(&"claim_commit_32_recorded_purging_at_tail".to_string())
        );
    }

    /// `--only recorded_purging` runs that benchmark alone under `--purging`, and is
    /// an error without the flag, since no row of such a run has the name; `--only
    /// recorded` under the flag admits both recorded benchmarks.
    #[test]
    fn only_recorded_purging_needs_purging() {
        assert_eq!(
            options(&["--only", "recorded_purging", "--purging"]).benchmarks(),
            vec![Benchmark::PURGING]
        );
        assert!(parsed(&["--only", "recorded_purging"]).is_err());
        assert_eq!(
            options(&["--only", "recorded", "--purging"]).benchmarks(),
            vec![recorded_benchmark(), Benchmark::PURGING]
        );
    }

    /// A pass keeps the purge's figures under the benchmark's name, and a run without
    /// a purge leaves none.
    #[test]
    fn a_pass_keeps_the_purge_figures_by_benchmark() {
        let empty = Summary {
            count: 0,
            p50_ns: 0,
            p99_ns: 0,
            p99_99_ns: 0,
            max_ns: 0,
            rate_per_s: 0.0,
        };
        let run = |purged| LogRun {
            claim_commit: empty.clone(),
            one_way: empty.clone(),
            claim_at_tail: Some(empty.clone()),
            held_polls: Some(0),
            retries: 0,
            allocations: 0,
            producer_position_loads: None,
            purged,
        };
        let purged = Purged {
            during: 3107,
            pile: 100_000,
            outlasted: true,
        };
        let mut pass = Pass::default();
        pass.insert_message_run(
            Benchmark::PURGING,
            "recorded_purging",
            32,
            run(Some(purged)),
            10,
        );
        pass.insert_message_run(recorded_benchmark(), "recorded", 32, run(None), 10);
        assert_eq!(
            pass.purged,
            BTreeMap::from([("recorded_purging".to_string(), purged)])
        );
    }

    /// Over runs whose piles differ, the figures are the fewest files any run removed
    /// during its loop with that run's own pile, never another run's, the earlier
    /// run's on a tie, and whether the purge outlasted the loop in every run.
    #[test]
    fn the_purge_figures_over_runs_keep_the_pile_of_the_run_that_removed_fewest() {
        let over = |runs: &[Purged]| {
            let mut by_benchmark = BTreeMap::new();
            for run in runs {
                merge_purged(
                    &mut by_benchmark,
                    BTreeMap::from([("recorded_purging".to_string(), *run)]),
                );
            }
            by_benchmark
                .remove("recorded_purging")
                .expect("the figures")
        };
        let purged = |during, pile, outlasted| Purged {
            during,
            pile,
            outlasted,
        };
        assert_eq!(
            over(&[
                purged(60_000, 509_189, true),
                purged(51_009, 498_000, true),
                purged(70_000, 520_000, true),
            ]),
            purged(51_009, 498_000, true)
        );
        // A later run that did not outlast its loop is every run's, whichever removed
        // fewest; a tie keeps the earlier run's pile.
        assert_eq!(
            over(&[
                purged(51_009, 509_189, true),
                purged(60_000, 498_000, false),
                purged(51_009, 520_000, true),
            ]),
            purged(51_009, 509_189, false)
        );
        // Another benchmark's figures stay its own.
        let mut by_benchmark = BTreeMap::new();
        merge_purged(
            &mut by_benchmark,
            BTreeMap::from([
                ("a".to_string(), purged(1, 10, true)),
                ("b".to_string(), purged(2, 20, true)),
            ]),
        );
        merge_purged(
            &mut by_benchmark,
            BTreeMap::from([("b".to_string(), purged(1, 30, true))]),
        );
        assert_eq!(
            by_benchmark,
            BTreeMap::from([
                ("a".to_string(), purged(1, 10, true)),
                ("b".to_string(), purged(1, 30, true)),
            ])
        );
    }

    /// The ports of one call are bound together, so no two are the same, however many
    /// times they are taken: the multi-destination rows' control address and its
    /// destinations must differ (work item 461). A picker that takes them one at a
    /// time gave two the same in 22 draws of 100,000 on a Mac.
    #[test]
    fn the_ports_of_one_call_are_never_the_same() {
        for draw in 0..20_000 {
            let [control, first, second] = free_ports::<3>().expect("three ports");
            assert!(
                control != first && control != second && first != second,
                "draw {draw} gave {control}, {first} and {second}"
            );
        }
        let [alone] = free_ports::<1>().expect("one port");
        assert_ne!(alone, 0);
    }

    /// The echo passes over the other image going before its end, either reason; ends with
    /// its own error when the link stream's image went with its end not seen; and ends the
    /// run at the link stream's `unread` and at every other fault (ADR 0220,
    /// "The readers inside Cavalry").
    #[test]
    fn the_echo_passes_over_the_other_image_going_and_not_its_own_unread() {
        const LINK: i32 = 7;
        const OTHER: i32 = 8;
        let went = |session_id, reason| {
            Err(Fault::Image {
                session_id,
                position: 4096,
                reason,
            })
        };
        assert_eq!(echo_polled(Ok(3), LINK), Ok(EchoPolled::Delivered(3)));
        for reason in [Fault::UNREAD, Fault::END_NOT_SEEN] {
            assert_eq!(
                echo_polled(went(OTHER, reason), LINK),
                Ok(EchoPolled::OtherWent),
                "{reason}"
            );
        }
        assert_eq!(
            echo_polled(went(LINK, Fault::END_NOT_SEEN), LINK),
            Ok(EchoPolled::EndNotSeen)
        );
        for (session_id, reason) in [
            (LINK, Fault::UNREAD),
            (LINK, Fault::GONE),
            (OTHER, Fault::GONE),
            (OTHER, "version"),
        ] {
            assert!(
                echo_polled(went(session_id, reason), LINK).is_err(),
                "{session_id}: {reason}"
            );
        }
        assert!(echo_polled(Err(Fault::Closed), LINK).is_err());
    }
}
