//! A member's ingress endpoint under more publications than one subscription holds
//! images (work item 887). Any program that reaches the endpoint can add one: no session
//! is asked for. The member is to go on, and to read the publications that were there first.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use cavalry_client::{Cavalry, MAX_IMAGES, Publication};
use cavalry_driver::Driver;
use cavalry_proto::cluster::INGRESS_STREAM_ID;
use cavalry_raft::{ConsensusModule, ElectionState, Role};
use cavalry_shm::counters::CountersReader;
use cavalry_shm::counters::generated::{CLUSTER_IMAGES_BEYOND_BOUND, SUBSCRIPTION_POSITION};

// A cluster's ports, taken as `ports/mod.rs` says and for its reason.
mod ports;
use ports::free_ports;

struct TestDir(PathBuf);

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// How many images of the ingress stream the member's driver holds.
fn ingress_images(counters: &CountersReader) -> usize {
    (0..counters.capacity())
        .filter(|&id| {
            matches!(
                counters.record(id),
                Ok(Some(record)) if record.type_id() == SUBSCRIPTION_POSITION.0
                    && record.key().get(12..16) == Some(&INGRESS_STREAM_ID.to_le_bytes()[..])
            )
        })
        .count()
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

/// Runs the member as `cavalry run` does (`spawn_member` of the command): a cycle that
/// faults is tried again after 100 ms, and the member is given up after 10 s of cycles
/// that fail on end.
fn run(mut module: ConsensusModule, stop: &AtomicBool, seen: &Seen) -> Ran {
    let mut ran = Ran {
        faults: Vec::new(),
        given_up: false,
    };
    let mut failing_since: Option<Instant> = None;
    while !stop.load(Ordering::Acquire) {
        match module.do_work() {
            Ok(work) => {
                failing_since = None;
                let leads = module.role() == Role::Leader
                    && module.election_state() == ElectionState::Closed;
                seen.leads.store(leads, Ordering::Release);
                if work == 0 {
                    std::thread::sleep(Duration::from_micros(200));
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
    let members = (0..3)
        .map(|id| {
            let endpoints: Vec<String> = ports[id * 5..id * 5 + 5]
                .iter()
                .map(|port| format!("127.0.0.1:{port}"))
                .collect();
            format!("{id},{}", endpoints.join(","))
        })
        .collect::<Vec<_>>()
        .join("|");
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
            ingress_images(&counters) >= count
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
    // 1,024 that a publication nobody reads gets rid of at most. What they hold is no message of the cluster, and the member rejects
    // each after it has read it.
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
    let found = CountersReader::open(&dir.0.join(format!("member-{leader}")))
        .expect("the counters file opens");
    let beyond_bound = (0..found.capacity()).find_map(|id| {
        let record = found.record(id).ok().flatten()?;
        (record.type_id() == CLUSTER_IMAGES_BEYOND_BOUND.0)
            .then(|| found.read_acquire(id).expect("the counter is read"))
    });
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

/// A burst of them, more than wait for a subscription between two polls.
#[test]
fn a_leader_goes_on_when_a_burst_of_publications_too_many_reaches_its_ingress() {
    a_leader_with_publications_beyond_its_images("burst", 150);
}
