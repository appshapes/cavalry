//! Over UDP, a subscriber's position is held for its writer until that writer lets it
//! go, as over IPC (work item 506; CLAUDE.md, invariant 1; ADR 0179). The other tests
//! of that rule are in `tests/stray_store.rs`.
//!
//! This test is a program of its own because it chooses a port and `stray_store.rs`
//! starts a child process. A port is tried by binding a socket, and on macOS a socket
//! is marked close-on-exec a moment after it is created: a child started from another
//! thread of the process in that moment keeps the socket, and the port, for its life,
//! and the driver's bind of the subscription's endpoint then fails with `Address
//! already in use` (`crates/cavalry-raft/tests/ports/mod.rs`, "What the rule does not
//! cover"). This program starts no child process.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use cavalry_client::Cavalry;
use cavalry_driver::Driver;
use cavalry_shm::counters::generated::COUNTERS_HELD;
// The one port this test chooses, from the one file that says how ports are taken and
// why, which is `cavalry-raft`'s.
#[path = "../../cavalry-raft/tests/ports/mod.rs"]
mod ports;

/// The stream this test publishes on.
const STREAM: i32 = 5065;

/// A directory of its own for the test, removed when the guard drops.
struct TestDir(PathBuf);

impl TestDir {
    fn new(test: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "cavalry-client-stray-udp-{}-{test}",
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

fn wait<T>(what: &str, within: Duration, mut done: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + within;
    loop {
        if let Some(value) = done() {
            return value;
        }
        assert!(Instant::now() < deadline, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Over UDP a position's record is freed when the receiver says that its reader is
/// gone, a cycle or more after its subscription went. It is held for its writer all
/// the same: here the client is closed and its subscription is neither polled nor
/// dropped, so nothing has said that its thread is done, and the client's process
/// holds its lock.
#[test]
fn over_udp_a_position_is_held_until_its_writer_lets_it_go() {
    let dir = TestDir::new("udp");
    let driver = Driver::start(dir.path(), dir.path().join("log")).expect("the driver starts");
    let channel = format!("cavalry:udp?endpoint=127.0.0.1:{}", ports::free_port());
    let mut publisher = Cavalry::connect_to(dir.path()).expect("the publisher connects");
    let mut subscriber = Cavalry::connect_to(dir.path()).expect("the subscriber connects");
    let mut subscription = subscriber
        .add_subscription(&channel, STREAM)
        .expect("the subscription");
    let publication = publisher
        .add_publication(&channel, STREAM)
        .expect("the publication");
    wait("the image arrives", Duration::from_secs(20), || {
        subscription.poll(|_, _| {}, 0).expect("polls");
        (subscription.image_count() == 1).then_some(())
    });
    let held = |client: &Cavalry| {
        client
            .counters()
            .read(COUNTERS_HELD.record())
            .expect("counters.held")
    };
    assert_eq!(held(&publisher), 0);
    subscriber.close().expect("the subscriber's client closes");
    wait("the position is held", Duration::from_secs(10), || {
        (held(&publisher) == 1).then_some(())
    });
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(
        held(&publisher),
        1,
        "held for as long as the subscription is neither polled nor dropped"
    );
    drop(subscription);
    wait("the record is let go", Duration::from_secs(10), || {
        (held(&publisher) == 0).then_some(())
    });
    drop(publication);
    publisher.close().expect("the publisher closes");
    driver.close().expect("the driver closes");
}
