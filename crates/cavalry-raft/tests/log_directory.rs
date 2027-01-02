//! A cluster member's log directory, as ADR 0152 has it (`spec/durable-log.md`, "The
//! driver").
//!
//! The consensus module's hold on the directory: a second module on a directory one
//! holds is refused with `log-directory-held` and writes nothing, whatever its member
//! id and whatever its process, and the hold ends with the module, or with its process
//! however that ends, so that a member whose process was killed is started again on
//! its directory at once. The modules here are clients of a driver in the test's own
//! process, as a member embedded in a program of its own is a client of the host's
//! driver: two such programs on one host reach one log directory through one driver,
//! and only the module's own hold keeps the second out. `cavalry run` holds the driver
//! and the member in one process, so there a second process on the directory is
//! refused by the driver's lock on the catalog first (ADR 0025).
//!
//! And a start beside a `terms` file that is gone while the member's other files are
//! there: with no log, the member starts as one whose log is empty, which ADR 0145's
//! rule keeps from a second vote, and is not refused.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::time::{Duration, Instant};

use cavalry_client::Cavalry;
use cavalry_driver::Driver;
use cavalry_log::catalog::CatalogReader;
use cavalry_log::recordings::RecordingsFile;
use cavalry_log::terms::TermsFile;
use cavalry_proto::cluster::LOG_STREAM_ID;
use cavalry_raft::{ConsensusModule, ElectionState, RaftError, Role};
use cavalry_shm::counters::CountersReader;
use cavalry_shm::counters::generated::CLUSTER_LOG_RECORDINGS_TURNED_AWAY;
use cavalry_shm::counters::layout::State;
use cavalry_shm::log::LogBuffers;

mod ports;
use ports::free_ports;

/// The environment of the child of `a_member_whose_process_was_killed_starts_again_on_its_log_directory`:
/// the driver directory, the log directory and the members string.
const CHILD_DIR: &str = "CAVALRY_HOLD_CHILD_DIR";
const CHILD_LOG_DIR: &str = "CAVALRY_HOLD_CHILD_LOG_DIR";
const CHILD_MEMBERS: &str = "CAVALRY_HOLD_CHILD_MEMBERS";
/// The line the child prints once its module has started and holds the directory.
const HELD: &str = "cavalry-hold-test: the module started";
/// The line the child prints once its module leads and has committed what it offered.
const COMMITTED: &str = "cavalry-hold-test: the module leads and has committed";
/// How many publications of earlier runs the test at the bound leaves, and the line its child
/// prints once they are there.
const EARLIER: usize = 20;
const ADDED: &str = "cavalry-hold-test: the publications are added";
/// How long the child runs at most, should the test that started it end without
/// killing it.
const CHILD_LIFE: Duration = Duration::from_secs(60);

/// A child process, killed and waited for when the test ends however it ends, so that
/// a test that fails before it kills the child leaves no module holding the directory.
struct Killed(Child);

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct TestDir(PathBuf);

impl TestDir {
    fn new(test: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "cavalry-raft-log-directory-{}-{test}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        TestDir(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The members string of three members on the loopback.
fn members_string() -> String {
    let ports = free_ports(15);
    (0..3)
        .map(|member| {
            let endpoints: Vec<String> = ports[member * 5..member * 5 + 5]
                .iter()
                .map(|port| format!("127.0.0.1:{port}"))
                .collect();
            format!("{member},{}", endpoints.join(","))
        })
        .collect::<Vec<_>>()
        .join("|")
}

/// The bytes of the member's three files in `log_dir`, in the order `terms`,
/// `log-recordings`, `snapshots`.
fn files(log_dir: &Path) -> Vec<Vec<u8>> {
    ["terms", "log-recordings", "snapshots"]
        .iter()
        .map(|name| std::fs::read(log_dir.join(name)).expect("the member's file is there"))
        .collect()
}

/// The refusal of a start on a directory another module holds, and that it names the
/// directory and what to do.
fn assert_held(refused: Result<ConsensusModule, RaftError>, log_dir: &Path) {
    let error = match refused {
        Ok(_) => panic!("a second module started on a log directory a module holds"),
        Err(error) => error,
    };
    assert!(
        matches!(&error, RaftError::LogDirectoryHeld { log_dir: held } if held == log_dir),
        "{error:?}"
    );
    assert_eq!(error.reason(), "log-directory-held");
    let text = error.to_string();
    assert!(
        text.starts_with(&format!(
            "member refused (log-directory-held): another process holds the lock a \
             consensus module takes on the log directory {}",
            log_dir.display()
        )),
        "{text}"
    );
    assert!(text.contains("Nothing was written"), "{text}");
    assert!(
        text.contains(&format!("`lsof {}`", log_dir.display())),
        "{text}"
    );
    assert!(
        text.ends_with(concat!(
            "see ",
            cavalry_proto::doc_url!("reference/durable-log", "the-driver")
        )),
        "{text}"
    );
}

#[test]
fn a_second_module_on_a_held_log_directory_is_refused_and_writes_nothing() {
    let dir = TestDir::new("second");
    let (driver_dir, log_dir) = (dir.path().join("driver"), dir.path().join("log"));
    let _driver = Driver::start(&driver_dir, &log_dir).expect("the driver starts");
    let members = members_string();
    let first = ConsensusModule::start(&driver_dir, &log_dir, &members, 1)
        .expect("the first module starts");
    let before = files(&log_dir);

    // The same member id, and another: a log directory holds one member's files.
    assert_held(
        ConsensusModule::start(&driver_dir, &log_dir, &members, 1),
        &log_dir,
    );
    assert_held(
        ConsensusModule::start(&driver_dir, &log_dir, &members, 2),
        &log_dir,
    );
    assert_eq!(files(&log_dir), before, "the refused starts wrote nothing");

    // The hold ends with the module that held it.
    drop(first);
    let again = ConsensusModule::start(&driver_dir, &log_dir, &members, 1)
        .expect("the member starts again once the module that held it is gone");
    assert_held(
        ConsensusModule::start(&driver_dir, &log_dir, &members, 1),
        &log_dir,
    );
    drop(again);
}

/// A module of member 1 in a process of its own, a client of the driver on `driver_dir`,
/// once it has printed `until`.
fn child_module(driver_dir: &Path, log_dir: &Path, members: &str, until: &str) -> Killed {
    child(
        "a_module_in_a_process_of_its_own",
        driver_dir,
        log_dir,
        members,
        until,
    )
}

/// The ignored test `name` of this program in a process of its own, with the two
/// directories and `third` in its environment, once it has printed `until`.
fn child(name: &str, driver_dir: &Path, log_dir: &Path, third: &str, until: &str) -> Killed {
    let child = Command::new(std::env::current_exe().expect("this program's path"))
        .args([
            name,
            "--exact",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD_DIR, driver_dir)
        .env(CHILD_LOG_DIR, log_dir)
        .env(CHILD_MEMBERS, third)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("the child starts");
    let mut child = Killed(child);
    // The child's lines, read on a thread of their own so that the wait has a bound
    // whether or not a line comes. The harness writes `test <name> ... ` before the
    // test's own output, on the same line.
    let stdout = child.0.stdout.take().expect("the child's standard output");
    let (lines, read) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if lines.send(line).is_err() {
                break;
            }
        }
    });
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match read.recv_timeout(left) {
            Ok(line) if line.contains(until) => break,
            Ok(_) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                panic!("the child did not say `{until}` within 30 s");
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                let status = child.0.wait().expect("the child is waited for");
                panic!("the child ended before it said `{until}`: {status}");
            }
        }
    }
    child
}

/// A member's module in a process of its own, killed with `SIGKILL`: nothing of it
/// closes, and the operating system drops its hold with the process, so the member
/// starts again on its log directory at once: no claim is left to grow old.
#[test]
fn a_member_whose_process_was_killed_starts_again_on_its_log_directory() {
    let dir = TestDir::new("killed");
    let (driver_dir, log_dir) = (dir.path().join("driver"), dir.path().join("log"));
    let _driver = Driver::start(&driver_dir, &log_dir).expect("the driver starts");
    let members = members_string();
    let mut child = child_module(&driver_dir, &log_dir, &members, HELD);

    // The child's module holds the directory, from its own process.
    assert_held(
        ConsensusModule::start(&driver_dir, &log_dir, &members, 1),
        &log_dir,
    );

    // The module tries the lock once and never waits, so a start that is not refused
    // is one that found no claim left.
    child.0.kill().expect("the child is killed");
    child.0.wait().expect("the child is waited for");
    let module = ConsensusModule::start(&driver_dir, &log_dir, &members, 1)
        .expect("the member starts again on its log directory once its process is killed");
    drop(module);
}

/// How much of the log [`ENTRIES`] entries of [`PAYLOAD`] take at least: their payloads.
const ENTRIES: i64 = 8;
const PAYLOAD: [u8; 64] = [7; 64];
const OFFERED: i64 = ENTRIES * 64;

/// Whether `module` leads with its election closed.
fn leads(module: &ConsensusModule) -> bool {
    module.role() == Role::Leader && module.election_state() == ElectionState::Closed
}

/// The standby of the voter, on a driver of its own, run by a thread until it is dropped.
struct Standby {
    stop: Arc<AtomicBool>,
    /// Its append position.
    held: Arc<AtomicI64>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Standby {
    fn start(dir: &Path, members: &str) -> Self {
        let (stop, held) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicI64::new(0)),
        );
        let (driver_dir, log_dir) = (dir.join("standby"), dir.join("standby-log"));
        let (members, stopped, holds) = (members.to_string(), stop.clone(), held.clone());
        let thread = std::thread::spawn(move || {
            let _driver = Driver::start(&driver_dir, &log_dir).expect("the standby's driver");
            let mut module =
                ConsensusModule::start(&driver_dir, &log_dir, &members, 2).expect("the standby");
            while !stopped.load(Ordering::Relaxed) {
                let _ = module.do_work();
                holds.store(module.append_position(), Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        Self {
            stop,
            held,
            thread: Some(thread),
        }
    }
}

impl Drop for Standby {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Claims room for an entry on the live log publication that `driver_dir` holds, and never
/// commits it: what a process leaves that is killed between a claim and its commit.
fn claim_and_never_commit(driver_dir: &Path) {
    let logs: Vec<LogBuffers> = std::fs::read_dir(driver_dir.join("publications"))
        .expect("the driver's publications")
        .filter_map(|entry| entry.ok()?.path().file_stem()?.to_str()?.parse().ok())
        .filter_map(|id| LogBuffers::open(driver_dir, id, true).ok())
        .filter(|log| log.header().stream_id() == LOG_STREAM_ID)
        .collect();
    let [log] = &logs[..] else {
        panic!("one publication of the log: {}", logs.len());
    };
    let mut appender = log.appender().expect("an appender");
    let limit = appender.position().expect("the position") + 65_536;
    let claim = appender.try_claim(PAYLOAD.len(), limit).expect("a claim");
    // Dropped, it would be aborted, which a killed process does not do.
    std::mem::forget(claim);
}

/// A voter and a standby, each on a driver of its own, whose voter's process was killed while
/// it led.
struct KilledLeader {
    driver_dir: PathBuf,
    log_dir: PathBuf,
    members: String,
    /// When it was killed.
    killed: Instant,
    standby: Standby,
    _driver: Driver,
    _dir: TestDir,
}

/// The `log` endpoint of member 1 in the members string of [`KilledLeader::new`].
fn log_endpoint(members: &str) -> &str {
    members.split(['|', ',']).nth(3).expect("the log endpoint")
}

impl KilledLeader {
    /// The voter runs in a process of its own, leads, and commits [`ENTRIES`] entries with
    /// its standby there, which is the control. Then it is killed. Its driver runs on, and
    /// keeps the killed client and the log publication it led on until the client liveness
    /// timeout, 10 s.
    fn new(test: &str) -> Self {
        let dir = TestDir::new(test);
        let (driver_dir, log_dir) = (dir.path().join("driver"), dir.path().join("log"));
        let driver = Driver::start(&driver_dir, &log_dir).expect("the driver starts");
        let ports = free_ports(10);
        let endpoints = |from: usize| {
            ports[from..from + 5]
                .iter()
                .map(|port| format!("127.0.0.1:{port}"))
                .collect::<Vec<_>>()
                .join(",")
        };
        let members = format!("1,{}|2,{},standby", endpoints(0), endpoints(5));
        let standby = Standby::start(dir.path(), &members);
        let mut voter = child_module(&driver_dir, &log_dir, &members, COMMITTED);
        voter.0.kill().expect("the voter is killed");
        voter.0.wait().expect("the voter is waited for");
        Self {
            driver_dir,
            log_dir,
            members,
            killed: Instant::now(),
            standby,
            _driver: driver,
            _dir: dir,
        }
    }

    fn start_again(&self) -> ConsensusModule {
        ConsensusModule::start(&self.driver_dir, &self.log_dir, &self.members, 1)
            .expect("the voter starts")
    }

    /// Each recording in the voter's catalog: its session, its start and its stop, −1 while
    /// it is made.
    fn recordings(&self) -> Vec<(i32, i64, i64)> {
        let catalog = CatalogReader::open(&self.log_dir).expect("the catalog opens");
        let slots = i64::try_from(catalog.slots().expect("the slots")).expect("few recordings");
        (0..slots)
            .filter_map(|id| catalog.get(id).expect("the recording is read"))
            .map(|held| {
                (
                    held.session_id(),
                    held.start_position(),
                    held.stop_position(),
                )
            })
            .collect()
    }

    /// The largest value of member 1's `cluster.log_recordings_turned_away` in the
    /// driver's counters file (ADR 0231). Each run of the member whose client the driver
    /// holds has a counter of its own there, under the same member id: the killed run's
    /// stays until the client liveness timeout, and reads 0, since that run turned no
    /// recording away. So the largest is the new run's.
    fn turned_away(&self) -> i64 {
        let reader = CountersReader::open(&self.driver_dir).expect("the counters file opens");
        let key = 1i32.to_le_bytes();
        (0..reader.capacity())
            .filter_map(|id| {
                let record = reader.record(id).expect("a record")?;
                let member_1 = record.state() == State::Allocated
                    && record.type_id() == CLUSTER_LOG_RECORDINGS_TURNED_AWAY.0
                    && record.key().starts_with(&key);
                // A counter the driver frees between the two reads is passed over.
                member_1.then(|| reader.read_acquire(id).ok()).flatten()
            })
            .max()
            .expect("member 1 has a counter of the recordings it turned away")
    }

    /// Runs `voter` until it has led, offered [`ENTRIES`] entries and committed them, and
    /// its standby holds them. Then its log is whole: it is made by the recording it holds,
    /// which begins where the killed run's ended and is of another publication, and it has
    /// counted at least one recording it turned away. And it starts once more on its log
    /// directory. Returns when it led, after the kill.
    fn commits_and_starts_once_more(&self, mut voter: ConsensusModule) -> Duration {
        let began = Instant::now();
        let (mut led, mut offered) = (None, 0);
        loop {
            let _ = voter.do_work();
            if leads(&voter) {
                let (_, led_at) =
                    *led.get_or_insert_with(|| (self.killed.elapsed(), voter.append_position()));
                if offered < ENTRIES && voter.offer(&PAYLOAD).is_ok() {
                    offered += 1;
                }
                let end = led_at + OFFERED;
                if offered == ENTRIES
                    && voter.commit_position() >= end
                    && self.standby.held.load(Ordering::Relaxed) >= end
                {
                    break;
                }
            }
            assert!(
                began.elapsed() < Duration::from_secs(20),
                "the voter led {led:?}, offered {offered} of {ENTRIES} entries, and has \
                 committed to {} of its log, which ends at {}; its standby holds {}; the \
                 recordings in the voter's catalog are {:?}",
                voter.commit_position(),
                voter.append_position(),
                self.standby.held.load(Ordering::Relaxed),
                self.recordings()
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        let recordings = self.recordings();
        let (killed_run, _, end) = recordings[0];
        let held = voter.log_recording_id().expect("the leader's recording");
        let (session, start, _) = recordings[usize::try_from(held).expect("an id")];
        assert!(
            session != killed_run && start == end,
            "the leader holds recording {held} of {recordings:?}"
        );
        let turned_away = self.turned_away();
        assert!(
            turned_away >= 1,
            "the leader counted {turned_away} recordings turned away, of {recordings:?}"
        );
        voter.close().expect("the voter closes");
        self.start_again().close().expect("the voter closes again");
        led.expect("it led").0
    }
}

/// A leader that was killed and started again within the client liveness timeout records its
/// own publication and not the killed run's, commits what it appends, and its standby holds
/// it (work item 914; ADR 0231).
#[test]
fn a_leader_that_was_killed_and_started_again_at_once_commits() {
    let cluster = KilledLeader::new("killed-leader");
    let led = cluster.commits_and_starts_once_more(cluster.start_again());
    assert!(
        led < Duration::from_secs(8),
        "the driver still holds the killed run's publication: {led:?}"
    );
}

/// The same leader, killed between a claim on its log and the claim's commit. A recording of
/// the killed run's publication begins after that claim, whose bytes nobody holds, and the
/// leader called them committed.
#[test]
fn a_leader_that_was_killed_in_a_claim_commits_nothing_it_does_not_hold() {
    let cluster = KilledLeader::new("killed-in-a-claim");
    claim_and_never_commit(&cluster.driver_dir);
    let mut voter = cluster.start_again();
    while !leads(&voter) {
        let _ = voter.do_work();
        assert!(
            cluster.killed.elapsed() < Duration::from_secs(8),
            "it leads"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    let (_, _, end) = cluster.recordings()[0];
    assert_eq!(
        (voter.commit_position(), voter.append_position()),
        (end, end),
        "nothing was offered yet, and the voter's log ends at {end}"
    );
    cluster.commits_and_starts_once_more(voter);
}

/// The bound of what a leader turns away, 16 recordings. A process adds [`EARLIER`]
/// publications of the voter's log, as so many killed runs would leave, and is killed. The
/// voter leads, turns 16 recordings away and asks for no more: its step fails with an error
/// that says what to do, its driver starts no recording more, however often the step is
/// tried, and `cluster.log_recordings_turned_away` reads 16. Once the driver has removed the publications, at the client liveness timeout, the
/// step goes through.
#[test]
fn a_leader_that_turned_sixteen_recordings_away_waits_for_the_client_liveness_timeout() {
    let cluster = KilledLeader::new("many-earlier-runs");
    let mut earlier = child(
        "publications_in_a_process_of_their_own",
        &cluster.driver_dir,
        &cluster.log_dir,
        log_endpoint(&cluster.members),
        ADDED,
    );
    earlier.0.kill().expect("the process is killed");
    earlier.0.wait().expect("the process is waited for");
    let gone = Instant::now();

    let mut voter = cluster.start_again();
    let (mut refusals, mut message) = (0, String::new());
    while refusals < 100 {
        match voter.do_work() {
            Err(error @ RaftError::EarlierPublications { held: 16 }) => {
                refusals += 1;
                message = error.to_string();
            }
            Err(error) => panic!("another error: {error}"),
            Ok(_) => {}
        }
        assert!(
            gone.elapsed() < Duration::from_secs(8),
            "{refusals} refusals"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(
        message.starts_with("member stopped (earlier-publications): this member leads")
            && message.contains("Call do_work again")
            && message.ends_with("reference/cluster.html#the-log"),
        "{message}"
    );
    assert!(!leads(&voter));
    assert_eq!(voter.log_recording_id(), None);
    assert_eq!(
        cluster.recordings().len(),
        1 + 16,
        "the killed run's recording, and those turned away"
    );
    // The counters are stored before the step's fault is returned, so the failed step's
    // own count is there.
    assert_eq!(
        cluster.turned_away(),
        16,
        "cluster.log_recordings_turned_away while the step fails"
    );
    let led = cluster.commits_and_starts_once_more(voter);
    assert!(led > Duration::from_secs(8), "{led:?}");
}

/// The child of
/// `a_leader_that_turned_sixteen_recordings_away_waits_for_the_client_liveness_timeout`: a
/// client of the parent's driver with [`EARLIER`] publications of a member's log, until it
/// is killed, or for [`CHILD_LIFE`] at most.
#[test]
#[ignore = "the child of a_leader_that_turned_sixteen_recordings_away_waits_for_the_client_liveness_timeout"]
fn publications_in_a_process_of_their_own() {
    let (Ok(dir), Ok(endpoint)) = (std::env::var(CHILD_DIR), std::env::var(CHILD_MEMBERS)) else {
        return;
    };
    let mut client = Cavalry::connect_to(dir).expect("the child's client");
    let channel = format!("cavalry:udp?control={endpoint}|control-mode=manual|fc=min");
    let _publications: Vec<_> = (0..EARLIER)
        .map(|_| {
            client
                .add_exclusive_publication(&channel, LOG_STREAM_ID)
                .expect("a publication")
        })
        .collect();
    println!("{ADDED}");
    std::thread::sleep(CHILD_LIFE);
}

/// The child of `a_member_whose_process_was_killed_starts_again_on_its_log_directory`:
/// a module of member 1, a client of the parent's driver, that says when it has
/// started and then runs until it is killed, or for [`CHILD_LIFE`] at most. Run alone,
/// with no environment from that test, it does nothing.
#[test]
#[ignore = "the child of a_member_whose_process_was_killed_starts_again_on_its_log_directory"]
fn a_module_in_a_process_of_its_own() {
    let (Ok(dir), Ok(log_dir), Ok(members)) = (
        std::env::var(CHILD_DIR),
        std::env::var(CHILD_LOG_DIR),
        std::env::var(CHILD_MEMBERS),
    ) else {
        return;
    };
    let mut module =
        ConsensusModule::start(&dir, &log_dir, &members, 1).expect("the child's module starts");
    println!("{HELD}");
    let started = Instant::now();
    let (mut offered, mut said) = (0, false);
    while started.elapsed() < CHILD_LIFE {
        let _ = module.do_work();
        if leads(&module) && offered < ENTRIES && module.offer(&PAYLOAD).is_ok() {
            offered += 1;
        }
        if !said && offered == ENTRIES && module.commit_position() >= OFFERED {
            said = true;
            println!("{COMMITTED}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A member whose `terms` file is gone while its `log-recordings` and `snapshots` files
/// are there, with no log, starts as a member whose log is empty: with no candidate
/// term and no vote floor, as on a new log directory, and with the files it kept. Its
/// log is empty, so ADR 0145's rule holds the vote it may have cast and the leader it
/// may have taken: it withholds while a member's log holds anything. It is not refused,
/// as a new log directory would give it the same state and no more. Since ADR 0152 no
/// crash leaves this: the `terms` file is created, and the directory synced, before the
/// other two. With a log, the start is `terms-lost` (`tests/cluster.rs`).
#[test]
fn a_member_whose_terms_file_is_gone_beside_no_log_starts_with_its_log_empty() {
    let dir = TestDir::new("terms-gone");
    let (driver_dir, log_dir) = (dir.path().join("driver"), dir.path().join("log"));
    let _driver = Driver::start(&driver_dir, &log_dir).expect("the driver starts");
    let members = members_string();
    // A member that voted in term 7 and took a leader with its log empty, recording
    // no term: its candidate term and its vote floor, then its first start.
    let mut terms = TermsFile::create(&log_dir).expect("the terms file is created");
    terms.set_candidate_term(7).expect("the vote is stored");
    terms.set_vote_floor(4096).expect("the floor is stored");
    drop(terms);
    let module =
        ConsensusModule::start(&driver_dir, &log_dir, &members, 1).expect("the member starts");
    module.close().expect("the member closes");
    let kept = RecordingsFile::open_kept(&log_dir, 1).expect("the list is there");
    let (sequence, floor) = (kept.sequence(), kept.floor_position());
    drop(kept);

    std::fs::remove_file(TermsFile::path_in(&log_dir)).expect("the terms file is removed");
    let module = ConsensusModule::start(&driver_dir, &log_dir, &members, 1)
        .expect("a member with no log starts without its terms file");
    assert_eq!(module.append_position(), 0, "its log is empty");
    let terms = TermsFile::open(&log_dir).expect("the terms file was created again");
    assert_eq!(terms.candidate_term(), -1, "the vote went with the file");
    assert_eq!(terms.vote_floor(), None, "and the floor");
    assert_eq!(terms.log_leadership_term_id(), -1);
    drop(terms);
    let kept = RecordingsFile::open_kept(&log_dir, 1).expect("the list is there");
    assert_eq!(
        (kept.sequence(), kept.floor_position()),
        (sequence, floor),
        "the list it kept, unchanged"
    );
    module.close().expect("the member closes");
}
