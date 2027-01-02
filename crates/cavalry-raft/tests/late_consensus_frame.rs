//! Whether a member's new run can read a frame of a peer's consensus publication that
//! the peer wrote before that run began (work items 908 and 912; `spec/udp.md`, "The
//! sender" and "The receiver"; `spec/cluster.md`, "A member that lost its log"). At the
//! transport: an exclusive publication on one driver, as a member adds one for each
//! peer, a subscription on another, and a wire between them that can hold datagrams. The
//! second driver is stopped and a new one takes its endpoint, as a member's new run does.
//! What the run's log directory holds makes no difference here.

use std::collections::VecDeque;
use std::net::{SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cavalry_client::{Cavalry, Offer, Publication, Subscription};
use cavalry_driver::Driver;
use cavalry_proto::cluster::CONSENSUS_STREAM_ID;
use cavalry_proto::frame::FrameType;
use cavalry_shm::counters::generated::{
    RECEIVER_DROPPED_IN_PROGRESS, RECEIVER_DROPPED_PENDING, RECEIVER_NAKS_SENT,
    RECEIVER_SETUPS_ELICITED, RECEIVER_UNDER_RUNS,
};
use cavalry_shm::counters::{CounterId, CountersReader};

mod ports;
use ports::free_ports;

const ROUNDS: usize = 10;

/// The type of a setup frame (`spec/udp.md`, "Setup frame").
const SETUP: u16 = 5;

struct TestDir(PathBuf);

impl TestDir {
    fn new(test: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("cavalry-raft-late-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        TestDir(path)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// What the wire does to the sender's datagrams.
#[derive(Default)]
struct Wire {
    stop: AtomicBool,
    /// The next this many setup frames are held, and every data datagram while `data`.
    setups: AtomicUsize,
    data: AtomicBool,
    /// A copy of every data datagram is held, and the datagram itself goes on.
    copy: AtomicBool,
    /// Nothing of the sender's gets through but what is released.
    quiet: AtomicBool,
    release: AtomicBool,
    held: Mutex<VecDeque<Vec<u8>>>,
}

struct Peer {
    wire: Arc<Wire>,
    thread: Option<std::thread::JoinHandle<()>>,
    channel: String,
}

fn kind(datagram: &[u8]) -> (u16, i32) {
    (
        u16::from_le_bytes([datagram[6], datagram[7]]),
        i32::from_le_bytes([datagram[0], datagram[1], datagram[2], datagram[3]]),
    )
}

impl Peer {
    fn start(endpoint: SocketAddr) -> Self {
        let facing_sender = UdpSocket::bind("127.0.0.1:0").expect("a socket");
        let facing_receiver = UdpSocket::bind("127.0.0.1:0").expect("a socket");
        facing_sender.set_nonblocking(true).expect("non-blocking");
        facing_receiver.set_nonblocking(true).expect("non-blocking");
        let channel = format!(
            "cavalry:udp?endpoint={}",
            facing_sender.local_addr().expect("bound")
        );
        let wire = Arc::new(Wire::default());
        let shared = Arc::clone(&wire);
        let thread = std::thread::spawn(move || {
            let mut buffer = vec![0u8; 65536];
            let mut sender = None;
            while !shared.stop.load(Ordering::Acquire) {
                let mut moved = false;
                if shared.release.swap(false, Ordering::AcqRel) {
                    for datagram in shared.held.lock().expect("the wire").drain(..) {
                        let _ = facing_receiver.send_to(&datagram, endpoint);
                    }
                }
                while let Ok((length, from)) = facing_sender.recv_from(&mut buffer) {
                    moved = true;
                    sender = Some(from);
                    let datagram = &buffer[..length];
                    let (frame, frame_length) = kind(datagram);
                    let setup = frame == SETUP;
                    let data = frame == FrameType::Data as u16 && frame_length != 0;
                    let hold = (setup
                        && shared
                            .setups
                            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1))
                            .is_ok())
                        || (data && shared.data.load(Ordering::Acquire));
                    if hold || (data && shared.copy.load(Ordering::Acquire)) {
                        shared
                            .held
                            .lock()
                            .expect("the wire")
                            .push_back(datagram.to_vec());
                    }
                    if !hold && !shared.quiet.load(Ordering::Acquire) {
                        let _ = facing_receiver.send_to(datagram, endpoint);
                    }
                }
                while let Ok((length, _)) = facing_receiver.recv_from(&mut buffer) {
                    moved = true;
                    if let Some(sender) = sender {
                        let _ = facing_sender.send_to(&buffer[..length], sender);
                    }
                }
                if !moved {
                    std::thread::sleep(Duration::from_micros(50));
                }
            }
        });
        Self {
            wire,
            thread: Some(thread),
            channel,
        }
    }

    fn held(&self) -> usize {
        self.wire.held.lock().expect("the wire").len()
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        self.wire.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// One run of the reading member: its driver, its client and its subscription.
struct Run {
    driver: Driver,
    client: Cavalry,
    subscription: Subscription,
    dir: PathBuf,
}

impl Run {
    fn start(dir: &Path, name: &str, endpoint: SocketAddr) -> Self {
        let dir = dir.join(name);
        let driver = Driver::start(&dir, &dir.join("log")).expect("the driver starts");
        let mut client = Cavalry::connect_to(&dir).expect("a client");
        let subscription = client
            .add_subscription(
                &format!("cavalry:udp?endpoint={endpoint}"),
                CONSENSUS_STREAM_ID,
            )
            .expect("the subscription");
        Self {
            driver,
            client,
            subscription,
            dir,
        }
    }

    fn stop(self) {
        drop(self.subscription);
        self.client.close().expect("the client closes");
        self.driver.close().expect("the driver closes");
    }

    fn read(&mut self, into: &mut Vec<u64>) {
        self.subscription
            .poll(
                |body, _| into.push(u64::from_le_bytes(body[..8].try_into().expect("eight"))),
                256,
            )
            .expect("the poll reads");
    }

    fn counter(&self, id: CounterId) -> i64 {
        CountersReader::open(&self.dir)
            .expect("the counters file opens")
            .read_acquire(id.record())
            .expect("the counter is read")
    }
}

/// The peer's side: its publication and the number of its next message.
struct Writer {
    publication: Publication,
    next: u64,
}

impl Writer {
    /// A message of 64 bytes, 96 in the log, as most consensus messages are or less.
    fn offer(&mut self) -> Result<(), Offer> {
        let mut message = [0u8; 64];
        message[..8].copy_from_slice(&self.next.to_le_bytes());
        self.publication.offer(&message)?;
        self.next += 1;
        Ok(())
    }

    fn write(&mut self, count: u64) {
        let end = self.next + count;
        let deadline = Instant::now() + Duration::from_secs(10);
        while self.next < end {
            if self.offer().is_err() {
                assert!(Instant::now() < deadline, "ten seconds with no room");
                std::thread::sleep(Duration::from_micros(100));
            }
        }
    }
}

struct Scene {
    _dir: TestDir,
    _driver: Driver,
    _client: Cavalry,
    writer: Writer,
    peer: Peer,
    endpoint: SocketAddr,
}

/// A peer that writes, and the first run of the reader, which has read what it wrote.
/// The first `setups` setup frames are held.
fn scene(name: &str, setups: usize) -> (Scene, Run) {
    let dir = TestDir::new(name);
    let endpoint = SocketAddr::from(([127, 0, 0, 1], free_ports(1)[0]));
    let peer = Peer::start(endpoint);
    peer.wire.setups.store(setups, Ordering::Release);
    let first = Run::start(&dir.0, "first", endpoint);
    let peer_dir = dir.0.join("peer");
    let driver = Driver::start(&peer_dir, &peer_dir.join("log")).expect("the driver starts");
    let mut client = Cavalry::connect_to(&peer_dir).expect("a client");
    let publication = client
        .add_exclusive_publication(&peer.channel, CONSENSUS_STREAM_ID)
        .expect("the publication");
    let mut scene = Scene {
        _dir: dir,
        _driver: driver,
        _client: client,
        writer: Writer {
            publication,
            next: 0,
        },
        peer,
        endpoint,
    };
    scene.writer.write(20);
    (scene, first)
}

fn read_until(run: &mut Run, last: u64) -> Vec<u64> {
    let mut read = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    while read.last() != Some(&last) {
        assert!(Instant::now() < deadline, "read {read:?}, not {last}");
        run.read(&mut read);
        std::thread::sleep(Duration::from_micros(100));
    }
    read
}

/// What the second run reads in a second in which the peer writes on, a message each
/// 10 ms, and how many of it the peer had written before the run began, `began`.
fn second_run(scene: &mut Scene, run: &mut Run, began: u64) -> (Vec<u64>, usize) {
    let mut read = Vec::new();
    let end = Instant::now() + Duration::from_secs(1);
    while Instant::now() < end {
        let _ = scene.writer.offer();
        run.read(&mut read);
        std::thread::sleep(Duration::from_millis(10));
    }
    let old = read.iter().filter(|&&number| number < began).count();
    (read, old)
}

fn report(what: &str, round: usize, run: &Run, began: u64, read: &[u64], old: usize) {
    eprintln!(
        "{what} {round}: the run began at message {began}; it read {} from {:?}, {old} of them \
         older; pending {} in progress {} under-runs {} elicited {} NAKs {}",
        read.len(),
        read.first(),
        run.counter(RECEIVER_DROPPED_PENDING),
        run.counter(RECEIVER_DROPPED_IN_PROGRESS),
        run.counter(RECEIVER_UNDER_RUNS),
        run.counter(RECEIVER_SETUPS_ELICITED),
        run.counter(RECEIVER_NAKS_SENT),
    );
}

/// 1, data: three messages held in the network and let go to the new run, as the first
/// datagrams it gets or once it has read a later message.
#[test]
fn held_data() {
    for (what, first) in [("held data first", true), ("held data later", false)] {
        let mut taken = 0;
        for round in 0..ROUNDS {
            let (mut scene, mut before) = scene(&format!("data-{first}-{round}"), 0);
            read_until(&mut before, 19);
            scene.peer.wire.data.store(true, Ordering::Release);
            scene.writer.write(3);
            while scene.peer.held() == 0 {
                std::thread::sleep(Duration::from_micros(100));
            }
            scene.peer.wire.quiet.store(true, Ordering::Release);
            before.stop();
            scene.peer.wire.data.store(false, Ordering::Release);
            let began = scene.writer.next;
            let mut run = Run::start(&scene._dir.0, "second", scene.endpoint);
            if first {
                scene.peer.wire.release.store(true, Ordering::Release);
                std::thread::sleep(Duration::from_millis(20));
            }
            scene.peer.wire.quiet.store(false, Ordering::Release);
            let (mut read, mut old) = second_run(&mut scene, &mut run, began);
            if !first {
                assert!(!read.is_empty(), "it has an image");
                scene.peer.wire.release.store(true, Ordering::Release);
                let (more, older) = second_run(&mut scene, &mut run, began);
                read.extend(more);
                old += older;
            }
            report(what, round, &run, began, &read, old);
            taken += usize::from(old > 0);
            run.stop();
        }
        eprintln!("TOTAL {what}: older messages read in {taken} of {ROUNDS}");
    }
}

/// 1, setup: the peer's first setup frame held in the network; its second connects the
/// first run. The held one is let go to the new run, while the peer writes on.
#[test]
fn held_setup() {
    for (what, quiet) in [
        ("held setup, nothing before it", true),
        ("held setup, beside the live stream", false),
    ] {
        let mut taken = 0;
        for round in 0..ROUNDS {
            let (mut scene, mut before) = scene(&format!("setup-{quiet}-{round}"), 1);
            read_until(&mut before, 19);
            assert_eq!(scene.peer.held(), 1);
            scene.peer.wire.quiet.store(quiet, Ordering::Release);
            before.stop();
            let began = scene.writer.next;
            let mut run = Run::start(&scene._dir.0, "second", scene.endpoint);
            scene.peer.wire.release.store(true, Ordering::Release);
            if quiet {
                std::thread::sleep(Duration::from_millis(20));
            }
            scene.peer.wire.quiet.store(false, Ordering::Release);
            let (read, old) = second_run(&mut scene, &mut run, began);
            report(what, round, &run, began, &read, old);
            taken += usize::from(old > 0);
            run.stop();
        }
        eprintln!("TOTAL {what}: older messages read in {taken} of {ROUNDS}");
    }
}

/// The peer's first setup frame and a copy of its first messages held in the network, and
/// the peer gone when they are let go to the new run: nothing is sent again for a NAK.
#[test]
fn held_setup_and_data_of_a_peer_that_stopped() {
    let what = "held setup and data, the peer stopped";
    let mut taken = 0;
    for round in 0..ROUNDS {
        let dir = TestDir::new(&format!("gone-{round}"));
        let endpoint = SocketAddr::from(([127, 0, 0, 1], free_ports(1)[0]));
        let peer = Peer::start(endpoint);
        peer.wire.setups.store(1, Ordering::Release);
        peer.wire.copy.store(true, Ordering::Release);
        let mut before = Run::start(&dir.0, "first", endpoint);
        let peer_dir = dir.0.join("peer");
        let driver = Driver::start(&peer_dir, &peer_dir.join("log")).expect("the driver starts");
        let mut client = Cavalry::connect_to(&peer_dir).expect("a client");
        let publication = client
            .add_exclusive_publication(&peer.channel, CONSENSUS_STREAM_ID)
            .expect("the publication");
        let mut writer = Writer {
            publication,
            next: 0,
        };
        writer.write(20);
        read_until(&mut before, 19);
        let began = writer.next;
        before.stop();
        drop(writer);
        client.close().expect("the client closes");
        driver.close().expect("the driver closes");
        assert!(peer.held() > 1, "the setup and some data");
        let mut run = Run::start(&dir.0, "second", endpoint);
        // The setup goes first and the messages once the run has its image: a data frame
        // that comes while the image is being made is dropped.
        let data = peer.wire.held.lock().expect("the wire").split_off(1);
        peer.wire.release.store(true, Ordering::Release);
        std::thread::sleep(Duration::from_millis(100));
        peer.wire.held.lock().expect("the wire").extend(data);
        peer.wire.release.store(true, Ordering::Release);
        let mut read = Vec::new();
        let end = Instant::now() + Duration::from_secs(1);
        while Instant::now() < end {
            run.read(&mut read);
            std::thread::sleep(Duration::from_millis(5));
        }
        report(what, round, &run, began, &read, read.len());
        taken += usize::from(!read.is_empty());
        run.stop();
    }
    eprintln!("TOTAL {what}: older messages read in {taken} of {ROUNDS}");
}

/// 2: the first run's client stands still and its driver runs, until the peer's sender
/// waits on the window; then the new run starts.
#[test]
fn held_at_the_sender() {
    let what = "held at the sender";
    let mut taken = 0;
    for round in 0..ROUNDS {
        let (mut scene, mut before) = scene(&format!("sender-{round}"), 0);
        read_until(&mut before, 19);
        scene.writer.write(3_000);
        std::thread::sleep(Duration::from_millis(200));
        before.stop();
        let began = scene.writer.next;
        let mut run = Run::start(&scene._dir.0, "second", scene.endpoint);
        let (read, old) = second_run(&mut scene, &mut run, began);
        report(what, round, &run, began, &read, old);
        taken += usize::from(old > 0);
        run.stop();
    }
    eprintln!("TOTAL {what}: older messages read in {taken} of {ROUNDS}");
}

/// 3: the reader stands still, its driver runs, and no run begins: how much waits for
/// it, and whether it reads all of it.
#[test]
fn held_at_the_reader() {
    let (mut scene, mut run) = scene("reader", 0);
    read_until(&mut run, 19);
    let mut refused = 0;
    while refused < 200 {
        match scene.writer.offer() {
            Ok(()) => refused = 0,
            Err(Offer::BackPressured | Offer::AdminAction) => {
                refused += 1;
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(other) => panic!("{other}"),
        }
    }
    let last = scene.writer.next - 1;
    let read = read_until(&mut run, last);
    eprintln!(
        "TOTAL held at the reader: {} messages, {} bytes of log, waited; read from {:?} to {last}, \
         none missing: {}",
        last - 19,
        (last - 19) * 96,
        read.first(),
        read.windows(2).all(|pair| pair[0] + 1 == pair[1])
    );
    run.stop();
}
