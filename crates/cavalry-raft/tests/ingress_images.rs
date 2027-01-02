//! Images that a member cannot read (ADR 0223). More publications than one subscription
//! holds images reach its ingress endpoint: any program that reaches the endpoint can add
//! one, and no session is asked for. Or a publication has come and gone while the member
//! was held up. The member is to go on, and to read the publications that it can.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use cavalry_client::{Cavalry, MAX_IMAGES, Publication};
use cavalry_driver::{Driver, IdleStrategy, Idler};
use cavalry_proto::cluster::{CONSENSUS_STREAM_ID, INGRESS_STREAM_ID};
use cavalry_raft::{ConsensusModule, ElectionState, Role};
use cavalry_shm::counters::CountersReader;
use cavalry_shm::counters::generated::{
    CLUSTER_IMAGES_BEYOND_BOUND, CLUSTER_IMAGES_GONE, SUBSCRIPTION_POSITION,
};

// A cluster's ports, taken as `ports/mod.rs` says and for its reason.
mod ports;
use ports::free_ports;

struct TestDir(PathBuf);

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// How many images of `stream` the member's driver holds.
fn images(counters: &CountersReader, stream: i32) -> usize {
    (0..counters.capacity())
        .filter(|&id| {
            matches!(
                counters.record(id),
                Ok(Some(record)) if record.type_id() == SUBSCRIPTION_POSITION.0
                    && record.key().get(12..16) == Some(&stream.to_le_bytes()[..])
            )
        })
        .count()
}

/// The value of the one counter of `type_id` in the driver of `dir`, once it is there.
fn counted_in(dir: &Path, type_id: i32) -> Option<i64> {
    let counters = CountersReader::open(dir).expect("the counters file opens");
    (0..counters.capacity()).find_map(|id| {
        let record = counters.record(id).ok().flatten()?;
        (record.type_id() == type_id).then(|| counters.read_acquire(id).expect("it is read"))
    })
}

/// The members string of three members on `ports`, five each.
fn members_on(ports: &[u16]) -> String {
    (0..3)
        .map(|id| {
            let endpoints: Vec<String> = ports[id * 5..id * 5 + 5]
                .iter()
                .map(|port| format!("127.0.0.1:{port}"))
                .collect();
            format!("{id},{}", endpoints.join(","))
        })
        .collect::<Vec<_>>()
        .join("|")
}

/// What is known of a member while its thread runs it.
#[derive(Debug, Default)]
struct Seen {
    leads: AtomicBool,
    faults: AtomicUsize,
}

/// What a member's thread gives back: each fault, and whether it gave the member up.
struct Ran {
    faults: Vec<String>,
    given_up: bool,
}

/// Runs the member as `cavalry run` does (`spawn_member` of the command): after a cycle
/// that found no work it idles by the default strategy, the backoff, which parks for up to
/// 1 ms. A cycle that faults is tried again after 100 ms, and the member is given up after
/// 10 s of cycles that fail on end.
fn run(mut module: ConsensusModule, stop: &AtomicBool, seen: &Seen) -> Ran {
    let mut ran = Ran {
        faults: Vec::new(),
        given_up: false,
    };
    let mut idler = Idler::new(IdleStrategy::Backoff);
    let mut failing_since: Option<Instant> = None;
    while !stop.load(Ordering::Acquire) {
        match module.do_work() {
            Ok(work) => {
                failing_since = None;
                let leads = module.role() == Role::Leader
                    && module.election_state() == ElectionState::Closed;
                seen.leads.store(leads, Ordering::Release);
                if work == 0 {
                    idler.idle();
                } else {
                    idler.reset();
                }
            }
            Err(error) => {
                ran.faults.push(error.to_string());
                seen.faults.store(ran.faults.len(), Ordering::Release);
                let since = *failing_since.get_or_insert_with(Instant::now);
                if since.elapsed() >= Duration::from_secs(10) {
                    seen.leads.store(false, Ordering::Release);
                    ran.given_up = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
    let _ = module.close();
    ran
}

/// Each fault once, with how often it came, for the test's output.
fn counted(faults: &[String]) -> Vec<(usize, String)> {
    let mut found: Vec<(usize, String)> = Vec::new();
    for fault in faults {
        let kind: String = fault.chars().take(90).collect();
        match found.iter_mut().find(|(_, held)| *held == kind) {
            Some((count, _)) => *count += 1,
            None => found.push((1, kind)),
        }
    }
    found
}

/// The leader of a cluster of three is given `beyond` publications more than a
/// subscription holds images, and is to lead on, with no fault of its duty cycle.
fn a_leader_with_publications_beyond_its_images(test: &str, beyond: usize) {
    let dir = TestDir(std::env::temp_dir().join(format!(
        "cavalry-raft-ingress-images-{}-{test}",
        std::process::id()
    )));
    let _ = std::fs::remove_dir_all(&dir.0);
    let ports = free_ports(15);
    let members = members_on(&ports);
    let stop = Arc::new(AtomicBool::new(false));
    let mut drivers = Vec::new();
    let mut threads = Vec::new();
    let mut all: Vec<Arc<Seen>> = Vec::new();
    for id in 0..3 {
        let member_dir = dir.0.join(format!("member-{id}"));
        let log_dir = dir.0.join(format!("member-{id}-log"));
        drivers.push(Driver::start(&member_dir, &log_dir).expect("the member's driver"));
        let module =
            ConsensusModule::start(&member_dir, &log_dir, &members, id).expect("the member starts");
        let seen = Arc::new(Seen::default());
        all.push(Arc::clone(&seen));
        let stop = Arc::clone(&stop);
        threads.push(std::thread::spawn(move || run(module, &stop, &seen)));
    }
    let wait = |what: &str, seconds: u64, done: &dyn Fn() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(seconds);
        while !done() {
            assert!(Instant::now() < deadline, "{what}: {all:?}");
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    let leads = |id: usize| all[id].leads.load(Ordering::Acquire);
    wait("a member leads", 90, &|| (0..3).any(leads));
    let leader = (0..3).position(leads).expect("a member leads");

    let client_dir = dir.0.join("client");
    let client_driver =
        Driver::start(&client_dir, dir.0.join("client-log")).expect("the client's driver");
    let mut client = Cavalry::connect_to(&client_dir).expect("connects");
    let channel = format!(
        "cavalry:udp?endpoint=127.0.0.1:{}|term-length=64k",
        ports[leader * 5]
    );
    let counters = CountersReader::open(&dir.0.join(format!("member-{leader}")))
        .expect("the counters file opens");
    let mut publications: Vec<Publication> = Vec::with_capacity(MAX_IMAGES + beyond);
    for count in 1..=MAX_IMAGES {
        publications.push(
            client
                .add_exclusive_publication(&channel, INGRESS_STREAM_ID)
                .expect("a publication to the member's ingress"),
        );
        wait("the member's driver holds the image", 20, &|| {
            images(&counters, INGRESS_STREAM_ID) >= count
        });
    }
    std::thread::sleep(Duration::from_millis(500));
    let before = all[leader].faults.load(Ordering::Acquire);
    println!("{test}: {MAX_IMAGES} publications, {before} faults");
    assert_eq!(before, 0, "the control: the bound itself is no fault");

    let begun = Instant::now();
    for _ in 0..beyond {
        publications.push(
            client
                .add_exclusive_publication(&channel, INGRESS_STREAM_ID)
                .expect("a publication to the member's ingress"),
        );
    }
    println!("{test}: {beyond} more were added in {:?}", begun.elapsed());
    // Longer than the 10 s after which the member would be given up.
    let until = Instant::now() + Duration::from_secs(25);
    // A publisher beyond the bound offers until it is refused, since nobody reads it. The
    // first publisher of all is read on: far more of its messages are taken than the
    // 1,024 that a publication nobody reads gets rid of at most. What they hold is no
    // message of the cluster, and the member rejects each after it has read it.
    let (first, later) = publications.split_first_mut().expect("a publication");
    let last = later.last_mut().expect("a publication");
    let mut taken = 0;
    let mut refused = None;
    let mut read = 0;
    while Instant::now() < until {
        read += usize::from(first.offer(&[0u8; 32]).is_ok());
        match last.offer(&[0u8; 32]) {
            Ok(_) => taken += 1,
            Err(refusal) => refused = Some(refusal),
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let first = publications.iter().take(MAX_IMAGES);
    let first = first.filter(|p| p.is_connected()).count();
    let later = publications.iter().skip(MAX_IMAGES);
    let later = later.filter(|p| p.is_connected()).count();
    let beyond_bound = counted_in(
        &dir.0.join(format!("member-{leader}")),
        CLUSTER_IMAGES_BEYOND_BOUND.0,
    );
    println!(
        "{test}: cluster.images_beyond_bound {beyond_bound:?}; the last publication offered \
         {taken} messages that were taken, then {refused:?}; the first {read}"
    );
    let leaders = (0..3).filter(|&id| leads(id)).collect::<Vec<_>>();
    stop.store(true, Ordering::Release);
    let mut ran: Vec<Ran> = threads
        .into_iter()
        .map(|thread| thread.join().expect("the member's thread"))
        .collect();
    let ran = ran.swap_remove(leader);
    println!(
        "{test}: after {:?}: given up {}, members that lead {leaders:?}, \
         connected: {first} of the first {MAX_IMAGES}, {later} of the {beyond} later; faults {:?}",
        begun.elapsed(),
        ran.given_up,
        counted(&ran.faults)
    );
    assert!(!ran.given_up, "the member is not given up");
    assert!(ran.faults.is_empty(), "no duty cycle faults");
    assert_eq!(leaders, [leader], "the same member leads");
    assert_eq!(
        first, MAX_IMAGES,
        "the ones that were there first stay connected"
    );
    assert!(read > 2 * 1_024, "the first is read on: {read} taken");
    assert_eq!(beyond_bound, Some(beyond as i64), "each one is counted");

    drop(publications);
    client.close().expect("the client closes");
    client_driver.close().expect("the client's driver closes");
    for driver in drivers {
        driver.close().expect("the member's driver closes");
    }
}

/// One publication more than the member's subscription holds images.
#[test]
fn a_leader_goes_on_when_one_publication_too_many_reaches_its_ingress() {
    a_leader_with_publications_beyond_its_images("one", 1);
}

/// A burst of them. A poll passes over one image, so a member that idled after each would
/// take out fewer than arrive: the 64 that may wait would be there soon, and the next one
/// would close its client.
#[test]
fn a_leader_goes_on_when_a_burst_of_publications_too_many_reaches_its_ingress() {
    a_leader_with_publications_beyond_its_images("burst", 400);
}

const CHILD_DIR: &str = "CAVALRY_TEST_HELD_UP_DIR";
const CHILD_LOG_DIR: &str = "CAVALRY_TEST_HELD_UP_LOG_DIR";
const CHILD_MEMBERS: &str = "CAVALRY_TEST_HELD_UP_MEMBERS";

/// The child, continued and ended when the guard drops: a test that fails leaves no
/// stopped process behind, nor one that runs for ever.
struct Member(Child);

impl Member {
    /// Sends `name` to the child by its process id. The child is this test's own and has
    /// not been waited for, so the id is no other process's.
    fn signal(&self, name: &str) -> bool {
        Command::new("kill")
            .args([format!("-{name}"), self.0.id().to_string()])
            .status()
            .is_ok_and(|status| status.success())
    }
}

impl Drop for Member {
    fn drop(&mut self) {
        if let Ok(None) = self.0.try_wait() {
            let _ = self.signal("CONT");
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

/// The child of the test below: member 0 alone, its driver in the test's process. It says
/// each fault of its duty cycle and goes on, until the test ends it.
#[test]
#[ignore = "the child process of a_member_that_was_held_up_while_a_peer_came_and_went_goes_on"]
fn a_member_in_a_process_of_its_own() {
    let path = |name| std::env::var_os(name).map(PathBuf::from);
    let (Some(dir), Some(log_dir)) = (path(CHILD_DIR), path(CHILD_LOG_DIR)) else {
        return;
    };
    let members = std::env::var(CHILD_MEMBERS).expect("the members string");
    let mut module = ConsensusModule::start(dir, log_dir, &members, 0).expect("the member starts");
    println!("member: started");
    loop {
        match module.do_work() {
            Ok(_) => std::thread::sleep(Duration::from_micros(200)),
            Err(error) => {
                println!("member: fault: {error}");
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

/// A member's process stands still while a peer's publication comes and goes. The driver
/// keeps the image's position counter for 1 s after it announced the image, and then
/// frees it. The test waits for that, so when the member runs again and reads the
/// announcement the image is gone. Its duty cycle meets no fault, and counts one image.
#[test]
fn a_member_that_was_held_up_while_a_peer_came_and_went_goes_on() {
    let dir = TestDir(std::env::temp_dir().join(format!(
        "cavalry-raft-ingress-images-{}-held-up",
        std::process::id()
    )));
    let _ = std::fs::remove_dir_all(&dir.0);
    let (member_dir, log_dir) = (dir.0.join("member"), dir.0.join("member-log"));
    let driver = Driver::start(&member_dir, &log_dir).expect("the member's driver");
    let ports = free_ports(15);
    let mut member = Member(
        Command::new(std::env::current_exe().expect("this program's path"))
            .args([
                "a_member_in_a_process_of_its_own",
                "--exact",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD_DIR, &member_dir)
            .env(CHILD_LOG_DIR, &log_dir)
            .env(CHILD_MEMBERS, members_on(&ports))
            .stdout(Stdio::piped())
            .spawn()
            .expect("the child starts"),
    );
    // The child's lines, read on a thread of their own, so that every wait has a bound.
    let output = member.0.stdout.take().expect("the child's output");
    let (line, lines) = mpsc::channel();
    std::thread::spawn(move || {
        for said in BufReader::new(output).lines().map_while(Result::ok) {
            if line.send(said).is_err() {
                break;
            }
        }
    });
    let started = Instant::now() + Duration::from_secs(30);
    // The harness writes the test's name before the test's own first line.
    while !lines
        .recv_timeout(started.saturating_duration_since(Instant::now()))
        .expect("the member starts within 30 s")
        .contains("member: started")
    {}

    let peer_dir = dir.0.join("peer");
    let peer_driver =
        Driver::start(&peer_dir, dir.0.join("peer-log")).expect("the peer's driver starts");
    let mut peer = Cavalry::connect_to(&peer_dir).expect("the peer connects");
    let counters = CountersReader::open(&member_dir).expect("the counters file opens");
    let wait = |what: &str, done: &dyn Fn() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(8);
        while !done() {
            assert!(Instant::now() < deadline, "{what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    assert_eq!(images(&counters, CONSENSUS_STREAM_ID), 0, "no peer runs");

    assert!(member.signal("STOP"), "the member is stopped");
    let stopped = Instant::now();
    let publication = peer
        .add_exclusive_publication(
            &format!("cavalry:udp?endpoint=127.0.0.1:{}", ports[1]),
            CONSENSUS_STREAM_ID,
        )
        .expect("a publication to the member's consensus endpoint");
    wait("the member's driver has the image", &|| {
        images(&counters, CONSENSUS_STREAM_ID) == 1
    });
    drop(publication);
    wait("the image goes", &|| {
        images(&counters, CONSENSUS_STREAM_ID) == 0
    });
    // Its position counter is freed: from here on a client that has not read the
    // announcement finds the image gone, whether or not its log is still there.
    assert!(member.signal("CONT"), "the member runs again");
    let held = stopped.elapsed();
    println!("held up for {held:?}");
    assert!(
        held < Duration::from_secs(10),
        "the control: the driver has not given the member's client up"
    );

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut faults = Vec::new();
    while let Ok(said) = lines.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        faults.push(said);
    }
    let gone = counted_in(&member_dir, CLUSTER_IMAGES_GONE.0);
    println!("cluster.images_gone {gone:?}, faults {faults:?}");
    assert_eq!(faults, Vec::<String>::new(), "no duty cycle faults");
    assert_eq!(gone, Some(1), "the image that was gone is counted");
    assert!(
        matches!(member.0.try_wait(), Ok(None)),
        "the member runs on"
    );

    drop(member);
    peer.close().expect("the peer closes");
    peer_driver.close().expect("the peer's driver closes");
    driver.close().expect("the member's driver closes");
}
