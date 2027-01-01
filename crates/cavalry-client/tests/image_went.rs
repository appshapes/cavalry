//! What a subscription is told when the driver withdraws an image (ADR 0220): a fault
//! when its stream is not known to be read to its end, and nothing when it is. Through
//! real drivers in this process, over `cavalry:ipc` and `cavalry:udp` (invariant 1).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use cavalry_client::{Cavalry, Fault, Offer, Publication, Subscription};
use cavalry_driver::Driver;

// This test's ports, from the one file that says how they are taken and why.
#[path = "../../cavalry-raft/tests/ports/mod.rs"]
mod ports;

const IPC: &str = "cavalry:ipc";

/// A message of 8 bytes is a frame of 40, aligned to 64.
const FRAME: i64 = 64;

/// A directory of its own per driver, removed when the guard drops.
struct TestDir(PathBuf);

impl TestDir {
    fn new(test: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("cavalry-client-went-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        TestDir(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn driver(&self) -> Driver {
        Driver::start(self.path(), self.path().join("log")).expect("the driver starts")
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn publish(publication: &mut Publication, number: u64) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        match publication.offer(&number.to_le_bytes()) {
            Ok(_) => return,
            Err(Offer::NotConnected | Offer::BackPressured | Offer::AdminAction) => {
                assert!(Instant::now() < deadline, "the publisher never got through");
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(other) => panic!("{other}"),
        }
    }
}

/// Polls until the subscription holds `count` images, reading nothing.
fn join(subscription: &mut Subscription, count: usize) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while subscription.image_count() < count {
        assert!(Instant::now() < deadline, "the images did not join");
        subscription.poll(|_, _| {}, 0).expect("no image has gone");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Polls for messages until `count` have come, and returns them.
fn read(subscription: &mut Subscription, count: usize) -> Vec<u64> {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut got = Vec::new();
    while got.len() < count {
        assert!(Instant::now() < deadline, "{} of {count} came", got.len());
        subscription
            .poll(
                |body, _| got.push(u64::from_le_bytes(body.try_into().expect("8 bytes"))),
                1,
            )
            .expect("no image has gone");
    }
    got
}

/// Polls until no image is left, and returns every fault on the way and every message.
fn until_gone(subscription: &mut Subscription, limit: Duration) -> (Vec<Fault>, usize) {
    let deadline = Instant::now() + limit;
    let (mut faults, mut messages) = (Vec::new(), 0);
    loop {
        match subscription.poll(|_, _| {}, 10) {
            Ok(count) => messages += count,
            Err(fault) => {
                faults.push(fault);
                continue;
            }
        }
        if subscription.image_count() == 0 {
            return (faults, messages);
        }
        assert!(Instant::now() < deadline, "the image stays");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Waits until the driver of `dir` keeps `left` logs in `directory`, `publications` or
/// `images`. It removes a log after it has sent `unavailable image`, so the image has been
/// withdrawn by then however slow the driver was; the second more is the client's, whose
/// conductor reads the event. No poll is needed, which would read the image.
fn withdrawn(dir: &TestDir, directory: &str, left: usize) {
    let deadline = Instant::now() + Duration::from_secs(60);
    let logs = || std::fs::read_dir(dir.path().join(directory)).map_or(0, Iterator::count);
    while logs() > left {
        assert!(Instant::now() < deadline, "{} logs stay", logs());
        std::thread::sleep(Duration::from_millis(10));
    }
    std::thread::sleep(Duration::from_secs(1));
}

#[test]
fn an_image_that_goes_with_messages_unread_is_one_fault_and_the_others_go_on() {
    let dir = TestDir::new("unread");
    let driver = dir.driver();
    let mut client = Cavalry::connect_to(dir.path()).expect("connects");
    let mut subscription = client.add_subscription(IPC, 1).expect("adds");
    let mut closes = client.add_exclusive_publication(IPC, 1).expect("adds");
    join(&mut subscription, 1);
    for number in 0..3 {
        publish(&mut closes, number);
    }
    assert_eq!(read(&mut subscription, 1), [0]);
    let session_id = closes.session_id();
    let mut stays = client.add_exclusive_publication(IPC, 1).expect("adds");
    join(&mut subscription, 2);
    closes.close().expect("closes");
    withdrawn(&dir, "publications", 1);
    let mut handed = 0;
    let fault = subscription
        .poll(|_, _| handed += 1, 10)
        .expect_err("the image went with two messages unread");
    assert_eq!(
        fault,
        Fault::Image {
            session_id,
            position: FRAME,
            reason: Fault::UNREAD
        }
    );
    assert_eq!(handed, 0);
    assert_eq!(subscription.image_count(), 1);
    // Once, and the other image delivers.
    publish(&mut stays, 7);
    assert_eq!(read(&mut subscription, 1), [7]);
    assert!(client.closed().is_none());
    drop((stays, subscription, client));
    driver.close().expect("closes");
}

/// A poll that reads nothing tells it too, and so do the bounded and the controlled one.
#[test]
fn every_kind_of_poll_returns_the_fault() {
    use cavalry_client::Action;
    type Poll = fn(&mut Subscription, i32) -> Result<usize, Fault>;
    let polls: [(&str, Poll); 4] = [
        ("limit 0", |s, _| s.poll(|_, _| {}, 0)),
        ("bounded", |s, id| {
            s.bounded_poll(id, |_, _| {}, i64::MAX, 1)
        }),
        ("controlled", |s, _| {
            s.controlled_poll(|_, _| Action::Continue, 1)
        }),
        ("bounded controlled", |s, id| {
            s.bounded_controlled_poll(id, |_, _| Action::Continue, i64::MAX, 1)
        }),
    ];
    let dir = TestDir::new("kinds");
    let driver = dir.driver();
    let mut client = Cavalry::connect_to(dir.path()).expect("connects");
    let mut held = Vec::new();
    for (stream_id, (name, poll)) in (1..).zip(polls) {
        let mut subscription = client.add_subscription(IPC, stream_id).expect("adds");
        let mut publication = client
            .add_exclusive_publication(IPC, stream_id)
            .expect("adds");
        join(&mut subscription, 1);
        publish(&mut publication, 1);
        let session_id = publication.session_id();
        publication.close().expect("closes");
        held.push((name, poll, subscription, session_id));
    }
    withdrawn(&dir, "publications", 0);
    for (name, poll, mut subscription, session_id) in held {
        assert_eq!(
            poll(&mut subscription, session_id),
            Err(Fault::Image {
                session_id,
                position: 0,
                reason: Fault::UNREAD
            }),
            "{name}"
        );
        assert_eq!(poll(&mut subscription, session_id), Ok(0), "{name}, once");
    }
    drop(client);
    driver.close().expect("closes");
}

#[test]
fn a_stream_read_to_its_end_goes_with_no_fault() {
    let dir = TestDir::new("whole");
    let driver = dir.driver();
    let mut client = Cavalry::connect_to(dir.path()).expect("connects");
    // Read to the end; empty; and with an aborted claim, which is padding, unread at its
    // end.
    for (stream_id, messages, padding) in [(1, 3, false), (2, 0, false), (3, 3, true)] {
        let mut subscription = client.add_subscription(IPC, stream_id).expect("adds");
        let mut publication = client
            .add_exclusive_publication(IPC, stream_id)
            .expect("adds");
        join(&mut subscription, 1);
        for number in 0..messages {
            publish(&mut publication, number);
        }
        read(&mut subscription, messages as usize);
        if padding {
            publication.try_claim(32).expect("a claim").abort();
        }
        publication.close().expect("closes");
        if padding {
            withdrawn(&dir, "publications", 0);
        }
        let (faults, more) = until_gone(&mut subscription, Duration::from_secs(10));
        assert_eq!((faults, more), (vec![], 0), "stream {stream_id}");
    }
    drop(client);
    driver.close().expect("closes");
}

/// Two drivers, one publisher's and one subscriber's, and a stream between them.
struct TwoHosts {
    publisher: (Driver, Cavalry, Publication),
    subscriber: (Driver, Cavalry, Subscription),
    dirs: (TestDir, TestDir),
}

fn two_hosts(test: &str) -> TwoHosts {
    let dirs = (
        TestDir::new(&format!("{test}-publisher")),
        TestDir::new(&format!("{test}-subscriber")),
    );
    let (sends, receives) = (dirs.0.driver(), dirs.1.driver());
    let channel = format!("cavalry:udp?endpoint=127.0.0.1:{}", ports::free_port());
    let mut reader = Cavalry::connect_to(dirs.1.path()).expect("connects");
    let mut subscription = reader.add_subscription(&channel, 1).expect("adds");
    let mut writer = Cavalry::connect_to(dirs.0.path()).expect("connects");
    let publication = writer.add_exclusive_publication(&channel, 1).expect("adds");
    join(&mut subscription, 1);
    TwoHosts {
        publisher: (sends, writer, publication),
        subscriber: (receives, reader, subscription),
        dirs,
    }
}

#[test]
fn over_udp_a_stream_that_arrived_whole_and_was_not_read_is_unread() {
    let mut hosts = two_hosts("arrived");
    for number in 0..3 {
        publish(&mut hosts.publisher.2, number);
    }
    assert_eq!(read(&mut hosts.subscriber.2, 1), [0]);
    let session_id = hosts.publisher.2.session_id();
    hosts.publisher.2.close().expect("closes");
    // The image goes the liveness timeout, 10 s, after the last datagram.
    withdrawn(&hosts.dirs.1, "images", 0);
    assert_eq!(
        until_gone(&mut hosts.subscriber.2, Duration::from_secs(10)),
        (
            vec![Fault::Image {
                session_id,
                position: FRAME,
                reason: Fault::UNREAD
            }],
            0
        )
    );
}

#[test]
fn over_udp_a_publishers_driver_that_stops_is_an_end_not_seen_and_a_close_is_not() {
    let mut hosts = two_hosts("stops");
    for number in 0..3 {
        publish(&mut hosts.publisher.2, number);
    }
    read(&mut hosts.subscriber.2, 3);
    let session_id = hosts.publisher.2.session_id();
    let (driver, _client, _publication) = hosts.publisher;
    driver.close().expect("stops");
    assert_eq!(
        until_gone(&mut hosts.subscriber.2, Duration::from_secs(20)),
        (
            vec![Fault::Image {
                session_id,
                position: 3 * FRAME,
                reason: Fault::END_NOT_SEEN
            }],
            0
        )
    );

    // The control: the same stream, closed by its publisher.
    let mut hosts = two_hosts("closes");
    for number in 0..3 {
        publish(&mut hosts.publisher.2, number);
    }
    read(&mut hosts.subscriber.2, 3);
    hosts.publisher.2.close().expect("closes");
    assert_eq!(
        until_gone(&mut hosts.subscriber.2, Duration::from_secs(20)),
        (vec![], 0)
    );
}
