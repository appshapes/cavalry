//! A handle that is gone leaves nothing with the driver, also when its remove command
//! met a full command ring, and when the add that would have given the handle waited
//! past the response timeout and was registered after it (`spec/client-protocol.md`,
//! "Commands"; work item 927; CLAUDE.md, invariants 1 and 3).
//!
//! A claim on the command ring that is neither committed nor aborted stops the driver's
//! reading there, as a program stopped in the middle of a command does, while the
//! driver goes on with everything else. So these tests fill the ring, or keep an add
//! unread, with a real driver and nothing stopped.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use cavalry_client::{Cavalry, ClientError, Publication, Subscription};
use cavalry_driver::{Driver, spec};
use cavalry_shm::command_ring::{CommandRing, CommandRingError, Producer};

/// How long the driver has for what follows a remove: the publication linger of 5 s, and
/// room.
const WAIT: Duration = Duration::from_secs(20);

struct TestDir(PathBuf);

impl TestDir {
    fn new(test: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("cavalry-client-owed-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        TestDir(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    /// How many publications' logs the driver holds.
    fn logs(&self) -> usize {
        std::fs::read_dir(self.0.join("publications")).map_or(0, Iterator::count)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn now_nanos() -> i64 {
    i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos()),
    )
    .unwrap_or(i64::MAX)
}

fn producer(dir: &Path) -> Producer {
    CommandRing::open(dir, true)
        .expect("the ring opens")
        .producer(spec::DRIVER_TIMEOUT)
        .expect("a producer")
}

/// Runs `step` while the driver reads no command, and the ring has room for none when
/// `full`.
fn with_the_ring_held(dir: &Path, full: bool, step: impl FnOnce()) {
    let mut first = producer(dir);
    let held = first.try_claim(1, 8, now_nanos()).expect("a claim");
    if full {
        let mut filler = producer(dir);
        for length in [filler.max_message_length(), 4096, 256, 8] {
            loop {
                match filler.try_claim(1, length, now_nanos()) {
                    Ok(claim) => claim.abort().expect("padding"),
                    Err(CommandRingError::Full { .. }) => break,
                    Err(error) => panic!("filling the ring: {error}"),
                }
            }
        }
    }
    step();
    held.abort().expect("the driver reads on");
}

/// Runs `add` such that it waits past the response timeout, and then lets the driver
/// read its command. Two claims hold the ring one after the other, so that the driver
/// reads the clients' keepalives between them and times out no client.
fn with_the_add_read_late(dir: &Path, add: impl FnOnce()) {
    let (ready, is_ready) = mpsc::channel();
    let (added, was_added) = mpsc::channel::<()>();
    let at = dir.to_path_buf();
    let holder = std::thread::spawn(move || {
        let (mut first, mut second) = (producer(&at), producer(&at));
        let one = first.try_claim(1, 8, now_nanos()).expect("a claim");
        std::thread::sleep(Duration::from_secs(4));
        let two = second.try_claim(1, 8, now_nanos()).expect("a claim");
        ready.send(()).expect("the test waits");
        std::thread::sleep(Duration::from_secs(4));
        one.abort().expect("the driver reads the keepalives");
        was_added.recv().expect("the add returned");
        two.abort().expect("the driver reads the add");
    });
    is_ready.recv().expect("the ring is held");
    add();
    added.send(()).expect("the holder waits");
    holder.join().expect("the holder ends");
}

fn wait_for(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !condition() {
        assert!(Instant::now() < deadline, "not within {WAIT:?}: {what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn images(subscription: &mut Subscription) -> usize {
    subscription.poll(|_, _| {}, 64).expect("polls");
    subscription.image_count()
}

/// Sends 128 MiB, twice the term, to `reader`, which reads all of it at once. A stream
/// that another subscription holds back stops at the window: then `holder`, the client
/// of that subscription, is closed, and the panic says what the publisher and the
/// reader were told meanwhile and how long the stream took to go on after the close.
fn stream_to(
    publication: &mut Publication,
    reader: &mut Subscription,
    holder: &mut Option<Cavalry>,
) {
    let message = vec![7u8; 1024 * 1024];
    for sent in 0..128 {
        let mut stalled = None;
        let begin = Instant::now();
        loop {
            let read = reader.poll(|_, _| {}, 64);
            let told = match publication.offer(&message) {
                Ok(_) => break,
                Err(error) => error.reason().to_string(),
            };
            if let (None, true) = (&stalled, begin.elapsed() >= WAIT) {
                let said = format!(
                    "held back after {sent} MiB for {WAIT:?}: the publisher is told {told:?}, \
                     connected {}; the reader's poll gives {read:?} with {} image(s)",
                    publication.is_connected(),
                    reader.image_count(),
                );
                let client = holder.take().expect("the client");
                assert_eq!(client.closed(), None, "its client is open");
                client.close().expect("closes");
                stalled = Some((said, Instant::now()));
            }
            assert!(
                begin.elapsed() < 2 * WAIT,
                "{stalled:?}, and after the close too"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        if let Some((said, closed)) = stalled {
            panic!(
                "{said}; it went on {:?} after the client closed",
                closed.elapsed()
            );
        }
    }
}

fn close_a_publication(test: &str, full: bool) {
    let dir = TestDir::new(test);
    let driver = Driver::start(dir.path(), dir.path().join("log")).expect("the driver starts");
    let mut client = Cavalry::connect_to(dir.path()).expect("connects");
    let mut other = Cavalry::connect_to(dir.path()).expect("connects");
    let mut reader = other.add_subscription("cavalry:ipc", 1).expect("added");
    let publication = client.add_publication("cavalry:ipc", 1).expect("added");
    wait_for("the image", || images(&mut reader) == 1);
    with_the_ring_held(dir.path(), full, || {
        publication.close().expect("closes");
    });
    wait_for("the end of the stream", || images(&mut reader) == 0);
    wait_for("the log goes", || dir.logs() == 0);
    assert_eq!(client.closed(), None);
    reader.close().expect("closes");
    other.close().expect("closes");
    client.close().expect("closes");
    driver.close().expect("closes");
}

#[test]
fn a_publication_closed_with_room_on_the_ring_ends() {
    close_a_publication("publication-room", false);
}

#[test]
fn a_publication_closed_on_a_full_ring_ends() {
    close_a_publication("publication-full", true);
}

fn close_a_subscription(test: &str, full: bool) {
    let dir = TestDir::new(test);
    let driver = Driver::start(dir.path(), dir.path().join("log")).expect("the driver starts");
    let mut client = Cavalry::connect_to(dir.path()).expect("connects");
    let mut other = Cavalry::connect_to(dir.path()).expect("connects");
    let mut reader = other.add_subscription("cavalry:ipc", 2).expect("added");
    let mut closing = client.add_subscription("cavalry:ipc", 2).expect("added");
    let mut publication = other.add_publication("cavalry:ipc", 2).expect("added");
    wait_for("the images", || {
        images(&mut reader) == 1 && images(&mut closing) == 1
    });
    with_the_ring_held(dir.path(), full, || closing.close().expect("closes"));
    let mut holder = Some(client);
    stream_to(&mut publication, &mut reader, &mut holder);
    publication.close().expect("closes");
    reader.close().expect("closes");
    other.close().expect("closes");
    holder.expect("open").close().expect("closes");
    driver.close().expect("closes");
}

#[test]
fn a_subscription_closed_with_room_on_the_ring_holds_nobody_back() {
    close_a_subscription("subscription-room", false);
}

#[test]
fn a_subscription_closed_on_a_full_ring_holds_nobody_back() {
    close_a_subscription("subscription-full", true);
}

#[test]
fn a_publication_registered_after_its_add_gave_up_ends() {
    let dir = TestDir::new("publication-late");
    let driver = Driver::start(dir.path(), dir.path().join("log")).expect("the driver starts");
    let mut client = Cavalry::connect_to(dir.path()).expect("connects");
    with_the_add_read_late(dir.path(), || {
        let error = client
            .add_publication("cavalry:ipc", 3)
            .expect_err("nobody answers");
        assert!(
            matches!(error, ClientError::ResponseTimeout { .. }),
            "{error}"
        );
    });
    // The driver reads commands in order: once it has answered this add, it has taken
    // the late one.
    let marker = client.add_publication("cavalry:ipc", 4).expect("added");
    assert_eq!(client.closed(), None);
    wait_for("the log of the late add goes", || dir.logs() == 1);
    marker.close().expect("closes");
    client.close().expect("closes");
    driver.close().expect("closes");
}

#[test]
fn a_subscription_registered_after_its_add_gave_up_holds_nobody_back() {
    let dir = TestDir::new("subscription-late");
    let driver = Driver::start(dir.path(), dir.path().join("log")).expect("the driver starts");
    let mut client = Cavalry::connect_to(dir.path()).expect("connects");
    let mut other = Cavalry::connect_to(dir.path()).expect("connects");
    with_the_add_read_late(dir.path(), || {
        let error = client
            .add_subscription("cavalry:ipc", 5)
            .expect_err("nobody answers");
        assert!(
            matches!(error, ClientError::ResponseTimeout { .. }),
            "{error}"
        );
    });
    let mut reader = other.add_subscription("cavalry:ipc", 5).expect("added");
    let mut publication = other.add_publication("cavalry:ipc", 5).expect("added");
    wait_for("the image", || images(&mut reader) == 1);
    assert_eq!(client.closed(), None);
    let mut holder = Some(client);
    stream_to(&mut publication, &mut reader, &mut holder);
    publication.close().expect("closes");
    reader.close().expect("closes");
    other.close().expect("closes");
    holder.expect("open").close().expect("closes");
    driver.close().expect("closes");
}
