//! What the members of a cluster, and a client's session with it, make of images that go
//! before their streams were read to an end (ADR 0220; work item 886). A host that stops
//! ends no stream, so 10 s later each subscription that read from it is told that the
//! end was not seen. In a cluster that is an ordinary loss of a peer or of a client, and
//! a fault of nobody's duty cycle.
//!
//! Each member is a driver and a module on a thread of its own, and every fault of a
//! duty cycle is kept. A host's stop is its driver's: the driver is closed while its
//! clients still hold their publications, so that no stream of theirs is ended.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cavalry_client::Cavalry;
use cavalry_driver::Driver;
use cavalry_raft::{ConsensusModule, ElectionState, Role};

// A cluster's ports, taken as `ports/mod.rs` says and for its reason.
mod ports;
use ports::{free_port, free_ports};

struct TestDir(PathBuf);

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// What a member's thread has seen: whether it leads now, and each fault since it was last
/// asked for them.
struct Seen {
    leads: Arc<AtomicBool>,
    faults: mpsc::Receiver<String>,
}

struct Cluster {
    members: String,
    drivers: Vec<Option<Driver>>,
    seen: Vec<Seen>,
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    dir: TestDir,
}

impl Cluster {
    /// Three members on the loopback, run until one of them leads.
    fn start(test: &str) -> Self {
        let dir = TestDir(std::env::temp_dir().join(format!(
            "cavalry-raft-images-that-go-{}-{test}",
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
        let mut cluster = Self {
            members,
            drivers: Vec::new(),
            seen: Vec::new(),
            stop: Arc::new(AtomicBool::new(false)),
            threads: Vec::new(),
            dir,
        };
        for id in 0..3 {
            let member_dir = cluster.dir.0.join(format!("member-{id}"));
            let log_dir = cluster.dir.0.join(format!("member-{id}-log"));
            let driver = Driver::start(&member_dir, &log_dir).expect("the member's driver");
            let module = ConsensusModule::start(&member_dir, &log_dir, &cluster.members, id)
                .expect("the member starts");
            let leads = Arc::new(AtomicBool::new(false));
            let (fault, faults) = mpsc::channel();
            let stop = Arc::clone(&cluster.stop);
            cluster.drivers.push(Some(driver));
            cluster.seen.push(Seen {
                leads: Arc::clone(&leads),
                faults,
            });
            cluster.threads.push(std::thread::spawn(move || {
                run(module, &stop, &leads, &fault)
            }));
        }
        cluster.wait("a member leads", 90, |cluster| cluster.leader().is_some());
        cluster
    }

    fn leader(&self) -> Option<usize> {
        (0..3).find(|&id| self.drivers[id].is_some() && self.seen[id].leads.load(Ordering::Acquire))
    }

    /// The member's faults since this was last asked.
    fn faults(&self, id: usize) -> Vec<String> {
        self.seen[id].faults.try_iter().collect()
    }

    /// Who leads, and every member's faults, for a test that fails.
    fn state(&self) -> String {
        let faults: Vec<_> = (0..3).map(|id| self.faults(id)).collect();
        format!("leader {:?}, faults {faults:?}", self.leader())
    }

    fn wait(&self, what: &str, seconds: u64, done: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(seconds);
        while !done(self) {
            assert!(Instant::now() < deadline, "{what}: {}", self.state());
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// The member's host stops: its driver goes, with nobody's stream ended.
    fn lose(&mut self, id: usize) {
        let driver = self.drivers[id].take().expect("the member's driver runs");
        driver.close().expect("the driver closes");
    }

    fn close(mut self) {
        self.stop.store(true, Ordering::Release);
        for thread in self.threads.drain(..) {
            thread.join().expect("the member's thread");
        }
        for driver in self.drivers.drain(..).flatten() {
            driver.close().expect("the member's driver closes");
        }
    }
}

/// The member's duty cycles until `stop`, each fault kept.
fn run(
    mut module: ConsensusModule,
    stop: &AtomicBool,
    leads: &AtomicBool,
    faults: &mpsc::Sender<String>,
) {
    while !stop.load(Ordering::Acquire) {
        let cycle = module.do_work();
        leads.store(
            module.role() == Role::Leader && module.election_state() == ElectionState::Closed,
            Ordering::Release,
        );
        if let Err(error) = &cycle {
            // The test has ended when nobody takes them any more.
            let _ = faults.send(error.to_string());
        }
        match cycle {
            Ok(0) => std::thread::sleep(Duration::from_micros(200)),
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
    let _ = module.close();
}

/// The leader's host stops. The two members that are left elect another leader, and a
/// client's session goes on with it. None of the three meets a fault: each has lost the
/// leader's images with their ends not seen.
#[test]
fn a_leader_whose_host_stops_is_no_fault_of_its_followers_nor_of_a_session() {
    let mut cluster = Cluster::start("leader");
    let client_dir = cluster.dir.0.join("client");
    let client_driver =
        Driver::start(&client_dir, cluster.dir.0.join("client-log")).expect("the client's driver");
    let mut client = Cavalry::connect_to(&client_dir).expect("connects");
    let channel = format!("cavalry:udp?endpoint=127.0.0.1:{}", free_port());
    let mut session = client
        .connect_cluster(&cluster.members, &channel)
        .expect("the session opens");
    let lost = cluster.leader().expect("a leader");
    assert_eq!(session.leader_member_id(), lost as i32);

    cluster.lose(lost);
    // The images go 10 s after the stop, and the election begins then. The session waits
    // 20 s at most, and is polled for some time after it has turned.
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut turned: Option<Instant> = None;
    while turned.is_none_or(|at| at.elapsed() < Duration::from_secs(5)) {
        session
            .poll(|_, _| {}, 16)
            .expect("a lost leader is no fault of the session");
        assert_eq!(session.closed(), None);
        if turned.is_none() && session.leader_member_id() != lost as i32 {
            turned = Some(Instant::now());
        }
        assert!(
            Instant::now() < deadline,
            "no new leader: {}",
            cluster.state()
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    let next = cluster.leader().expect("another member leads");
    assert_ne!(next, lost);
    for id in (0..3).filter(|&id| id != lost) {
        assert_eq!(cluster.faults(id), Vec::<String>::new(), "member {id}");
    }

    session.close().expect("the session closes");
    client.close().expect("the client closes");
    client_driver.close().expect("the client's driver closes");
    cluster.close();
}

/// A cluster client's host stops, its session open. The leader it was connected to, and
/// the members it holds a publication to, meet no fault, and the leader leads on.
#[test]
fn a_cluster_client_whose_host_stops_is_no_fault_of_a_member() {
    let cluster = Cluster::start("client");
    let leader = cluster.leader().expect("a leader");
    let client_dir = cluster.dir.0.join("client");
    let client_driver =
        Driver::start(&client_dir, cluster.dir.0.join("client-log")).expect("the client's driver");
    let mut client = Cavalry::connect_to(&client_dir).expect("connects");
    let channel = format!("cavalry:udp?endpoint=127.0.0.1:{}", free_port());
    let session = client
        .connect_cluster(&cluster.members, &channel)
        .expect("the session opens");

    client_driver.close().expect("the client's driver closes");
    // Past the image liveness timeout, 10 s, after which the images go.
    std::thread::sleep(Duration::from_secs(15));
    for id in 0..3 {
        assert_eq!(cluster.faults(id), Vec::<String>::new(), "member {id}");
    }
    assert_eq!(cluster.leader(), Some(leader), "the leader leads on");
    drop(session);
    drop(client);
    cluster.close();
}
