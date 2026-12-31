//! The allocation gate over `FragmentAssembler` (CLAUDE.md, invariant 2 and gate 2; ADR
//! 0200): two publishers' messages, of several frames and of one, on one stream over
//! `cavalry:udp` and one over `cavalry:ipc`, the driver's threads in this process, under
//! `stats_alloc`. Once each image's messages have had their buffers, no message
//! allocates and none grows a buffer. The test adds the allocator's reallocations to its
//! allocations, as `tests/udp_receive_allocations.rs` does and for its reason. Alone in
//! its binary, so that no other test's threads are counted.

use std::alloc::System;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use cavalry_client::{Action, Cavalry, FragmentAssembler, Offer, Publication, Subscription};
use cavalry_driver::Driver;
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};

// This test's ports, from the one file that says how they are taken and why, which is
// `cavalry-raft`'s: `crates/cavalry-raft/tests/ports/mod.rs`.
#[path = "../../cavalry-raft/tests/ports/mod.rs"]
mod ports;

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

/// The messages of one round from each publisher: every third is one frame, the others
/// are ten.
const MESSAGES_PER_ROUND: u64 = 30;
const ROUNDS: u64 = 100;
const LONG: usize = 13_000;
const SHORT: usize = 32;

/// How long any wait in this test may last before it fails with a message.
const DEADLINE: Duration = Duration::from_secs(20);

/// A directory of its own per test, removed when the guard drops.
struct TestDir(PathBuf);

impl TestDir {
    fn new(test: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "cavalry-client-assembler-alloc-{}-{test}",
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

/// One stream: its two publishers, its subscriber, and how far each publisher's messages
/// were sent and read.
struct Stream {
    publications: [Publication; 2],
    subscription: Subscription,
    assembler: FragmentAssembler,
    sent: [u64; 2],
    received: [u64; 2],
}

impl Stream {
    fn new(client: &mut Cavalry, channel: &str) -> Self {
        let mut subscription = client.add_subscription(channel, 7).expect("a subscription");
        let publications = [0, 1].map(|_| {
            client
                .add_exclusive_publication(channel, 7)
                .expect("a publication")
        });
        let deadline = Instant::now() + DEADLINE;
        while subscription.image_count() < 2 {
            subscription.poll(|_, _| {}, 0).expect("the poll applies");
            assert!(Instant::now() < deadline, "two images join");
            std::thread::sleep(Duration::from_millis(1));
        }
        Self {
            publications,
            subscription,
            assembler: FragmentAssembler::new(),
            sent: [0; 2],
            received: [0; 2],
        }
    }

    /// Sends one round from each publisher and reads it back, a few fragments a poll so
    /// that both publishers' messages are in assembly at once. Nothing here allocates.
    fn round(&mut self, message: &mut [u8]) {
        let Self {
            publications,
            subscription,
            assembler,
            sent,
            received,
        } = self;
        let deadline = Instant::now() + DEADLINE;
        let end = sent[0] + MESSAGES_PER_ROUND;
        let first = publications[0].session_id();
        while *received != [end; 2] {
            for (publication, sent) in publications.iter_mut().zip(sent.iter_mut()) {
                if *sent == end {
                    continue;
                }
                let length = if *sent % 3 == 0 { SHORT } else { LONG };
                message[..8].copy_from_slice(&sent.to_le_bytes());
                message[length - 8..length].copy_from_slice(&sent.to_le_bytes());
                match publication.offer(&message[..length]) {
                    Ok(_) => *sent += 1,
                    Err(Offer::NotConnected | Offer::BackPressured | Offer::AdminAction) => {}
                    Err(other) => panic!("{other}"),
                }
            }
            // A poll that leaves every message it is handed, then one that takes them.
            for take in [false, true] {
                assembler
                    .controlled_poll(
                        subscription,
                        |body, header| {
                            if !take {
                                return Action::Abort;
                            }
                            let received = &mut received[usize::from(header.session_id() != first)];
                            let expected = received.to_le_bytes();
                            let length = if *received % 3 == 0 { SHORT } else { LONG };
                            assert_eq!(body.len(), length);
                            assert_eq!(body[..8], expected);
                            assert_eq!(body[length - 8..], expected);
                            *received += 1;
                            Action::Continue
                        },
                        7,
                    )
                    .expect("nothing is dropped");
            }
            assert!(
                Instant::now() < deadline,
                "stopped at {received:?} of {end}"
            );
        }
    }
}

/// Six thousand messages on each of the two transports, two in three of them ten
/// fragments, allocate nothing (CLAUDE.md, invariant 2).
#[test]
fn a_message_of_many_frames_allocates_nothing_once_its_buffer_is_made() {
    let dir = TestDir::new("allocations");
    let driver = Driver::start(dir.path(), dir.path().join("log")).expect("the driver starts");
    let mut client = Cavalry::connect_to(dir.path()).expect("connects");
    let udp = format!("cavalry:udp?endpoint=127.0.0.1:{}", ports::free_port());
    let mut streams = ["cavalry:ipc", &udp].map(|channel| Stream::new(&mut client, channel));
    let mut message = vec![7u8; LONG];
    // Warm up: five rounds at the least, and rounds until both publishers' messages have
    // been in assembly at once, so that every buffer is made, every thread's first cycle,
    // and a quiet second for the client's first keepalive and every first-time path.
    let deadline = Instant::now() + DEADLINE;
    for stream in &mut streams {
        let buffers = 2 * stream.publications[0].max_message_length();
        let mut rounds = 0;
        while rounds < 5 || stream.assembler.memory() < buffers {
            stream.round(&mut message);
            rounds += 1;
            assert!(Instant::now() < deadline, "two buffers are made");
        }
    }
    let buffers = streams.each_ref().map(|stream| stream.assembler.memory());
    std::thread::sleep(Duration::from_millis(1200));

    let region = Region::new(GLOBAL);
    for stream in &mut streams {
        for _ in 0..ROUNDS {
            stream.round(&mut message);
        }
    }
    std::thread::sleep(Duration::from_millis(250));
    let change = region.change();
    assert_eq!(
        change.allocations + change.reallocations,
        0,
        "the assembler's path allocated or reallocated: {change:?}; see \
         docs/how-to/run-the-bench.md, \"When it does not work\""
    );
    for (stream, buffers) in streams.iter().zip(buffers) {
        let longest = stream.publications[0].max_message_length();
        assert_eq!(
            buffers,
            2 * longest,
            "both publishers' messages had a buffer"
        );
        assert_eq!(stream.assembler.memory(), buffers);
    }
    client.close().expect("closes");
    driver.close().expect("the driver closes");
}
