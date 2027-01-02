//! More images go at once than a subscription's queue holds, 64, and more of their
//! faults wait than its list holds, 256 (ADR 0220; CLAUDE.md, invariants 1, 2 and 3):
//! each is reported once and in order, the client stays open, a poll that returns a
//! fault hands over no message, the image that stays is read from where it stood, and
//! none of those polls allocates.
//!
//! The test plays the driver, for two reasons. Its logs have terms of 64 KiB, where a
//! driver's `cavalry:ipc` logs are 192 MiB each with every page made resident, and it
//! makes 277 of them. And nothing else in the process has work to do while the
//! allocations are counted. Before each window the client's conductor has read every
//! event: the client asks for something that is refused, and the refusal comes after
//! them. Alone in its binary, as every test that counts allocations.

use std::alloc::System;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use cavalry_client::{Cavalry, ClientError, Fault, Subscription};
use cavalry_driver::spec;
use cavalry_proto::client_protocol::{Command, ErrorCode, Event, NO_CHANNEL_STATUS};
use cavalry_shm::broadcast::{BroadcastBuffer, Transmitter};
use cavalry_shm::command_ring::{CommandRing, Consumer};
use cavalry_shm::counters::CountersFile;
use cavalry_shm::counters::generated::SUBSCRIPTION_POSITION;
use cavalry_shm::log::{HeaderFields, LogBuffers, LogType};
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

const CHANNEL: &str = "cavalry:ipc";
const STREAM: i32 = 7;
/// Under the queue's 64 events, and two bursts are over it.
const BURST: i32 = 51;
/// Five bursts of images that wait, and one that stays: the 256 a subscription holds.
const BURSTS: i32 = 5;
/// Images that join and go while the list is nearly full: 40 events, one burst.
const LATE: i32 = 20;
/// The session of the image that stays.
const STAYS: i32 = 1000;

struct Dir(PathBuf);

impl Drop for Dir {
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

/// The driver this test plays.
struct Played {
    dir: PathBuf,
    consumer: Consumer,
    transmitter: Transmitter,
    counters: CountersFile,
    /// Every log made, held so that its file stays.
    logs: Vec<LogBuffers>,
}

impl Played {
    fn send(&mut self, event: &Event<'_>) {
        let mut bytes = [0u8; 256];
        let length = event.write(&mut bytes).expect("the event encodes");
        self.consumer.store_heartbeat(now_nanos());
        self.transmitter
            .transmit(event.event_type() as i32, &bytes[..length])
            .expect("the event is transmitted");
    }

    /// Runs `asks`, a call of the client that waits for its answer, and answers it: an
    /// `add subscription` with its id, and a `stop recording` with a refusal.
    fn answering<T>(&mut self, asks: impl FnOnce() -> T) -> T {
        let done = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let done = &done;
            scope.spawn(move || {
                while !done.load(Ordering::Acquire) {
                    let mut ids = Vec::new();
                    self.consumer
                        .read(16, |type_id, message| {
                            match Command::parse(type_id, message) {
                                Ok(Command::AddSubscription { correlation_id, .. }) => {
                                    ids.push((correlation_id, true));
                                }
                                Ok(Command::StopRecording { correlation_id, .. }) => {
                                    ids.push((correlation_id, false));
                                }
                                _ => {}
                            }
                        })
                        .expect("the ring is read");
                    for (correlation_id, added) in ids {
                        self.send(&if added {
                            Event::SubscriptionReady {
                                correlation_id,
                                channel_status_indicator_id: NO_CHANNEL_STATUS,
                            }
                        } else {
                            Event::Error {
                                offending_correlation_id: correlation_id,
                                error_code: ErrorCode::UnknownRecording as i32,
                                error_message: b"no such recording",
                            }
                        });
                    }
                    self.consumer.store_heartbeat(now_nanos());
                    std::thread::sleep(Duration::from_micros(200));
                }
            });
            let answer = asks();
            done.store(true, Ordering::Release);
            answer
        })
    }

    /// Returns when the client's conductor has read every event sent before this call.
    fn read_up_to_here(&mut self, client: &mut Cavalry) {
        match self.answering(|| client.stop_recording(i64::MAX)) {
            Err(ClientError::Refused { .. }) => {}
            other => panic!("the conductor did not read up to here: {other:?}"),
        }
    }

    /// An image of `messages` messages, ended or not, announced to the subscription.
    fn image(&mut self, subscription_id: i64, session_id: i32, messages: usize, ended: bool) {
        let correlation_id = correlation_id(session_id);
        let fields = HeaderFields::new(
            LogType::Exclusive,
            correlation_id,
            0,
            64 * 1024,
            1408,
            32 * 1024,
            session_id,
            STREAM,
        )
        .expect("the header's fields");
        let log = LogBuffers::create(&self.dir, &fields).expect("the log");
        let mut end = 0;
        {
            let mut appender = log.appender().expect("the appender");
            for _ in 0..messages {
                end = appender.offer(b"8 bytes.", i64::MAX, 0).expect("fits");
            }
        }
        if ended {
            log.set_end_of_stream_position(end).expect("writable");
        }
        let mut key = [0u8; 16];
        key[..8].copy_from_slice(&correlation_id.to_le_bytes());
        key[8..12].copy_from_slice(&session_id.to_le_bytes());
        key[12..].copy_from_slice(&STREAM.to_le_bytes());
        let position = self
            .counters
            .allocate(SUBSCRIPTION_POSITION, &key, "subscription.position")
            .expect("a record");
        self.logs.push(log);
        let log_file_name = format!("publications/{correlation_id}.logbuffer");
        self.send(&Event::AvailableImage {
            correlation_id,
            session_id,
            stream_id: STREAM,
            subscriber_registration_id: subscription_id,
            subscriber_position_counter_id: i32::try_from(position.id()).expect("an id"),
            log_file_name: log_file_name.as_bytes(),
            source_identity: CHANNEL.as_bytes(),
        });
    }

    fn withdraw(&mut self, subscription_id: i64, session_id: i32) {
        self.send(&Event::UnavailableImage {
            correlation_id: correlation_id(session_id),
            subscriber_registration_id: subscription_id,
            stream_id: STREAM,
            channel: CHANNEL.as_bytes(),
        });
    }
}

fn correlation_id(session_id: i32) -> i64 {
    1_000_000 + i64::from(session_id)
}

/// One poll, which must return the fault of `session_id`, hand nothing over and
/// allocate nothing.
fn told(subscription: &mut Subscription, session_id: i32) {
    let mut handed = 0;
    let region = Region::new(GLOBAL);
    let polled = subscription.poll(|_, _| handed += 1, 10);
    let change = region.change();
    assert_eq!(
        polled,
        Err(Fault::Image {
            session_id,
            position: 0,
            reason: Fault::UNREAD
        })
    );
    assert_eq!(handed, 0, "a poll that returns a fault hands nothing over");
    assert_eq!(
        change.allocations + change.reallocations,
        0,
        "the poll that returned session {session_id}'s fault allocated: {change:?}"
    );
}

#[test]
fn bursts_of_images_that_go_are_each_told_once_in_order_with_no_allocation() {
    let dir = Dir(
        std::env::temp_dir().join(format!("cavalry-client-went-bursts-{}", std::process::id()))
    );
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(dir.0.join("clients")).expect("the driver directory");
    let counters =
        CountersFile::create(&dir.0, spec::COUNTERS_CAPACITY).expect("the counters file");
    let ring = CommandRing::create(&dir.0, spec::COMMAND_RING_CAPACITY).expect("the ring");
    let consumer = ring
        .consumer(spec::COMMAND_RING_UNBLOCK_TIMEOUT)
        .expect("the ring's consumer");
    consumer.store_heartbeat(now_nanos());
    let broadcast =
        BroadcastBuffer::create(&dir.0, spec::BROADCAST_CAPACITY).expect("the broadcast buffer");
    let mut driver = Played {
        dir: dir.0.clone(),
        consumer,
        transmitter: broadcast.transmitter().expect("the transmitter"),
        counters,
        logs: Vec::new(),
    };
    let mut client = Cavalry::connect_to(&dir.0).expect("the client connects");
    let mut subscription = driver
        .answering(|| client.add_subscription(CHANNEL, STREAM))
        .expect("the subscription");
    let id = subscription.registration_id();

    // The 256 images: one that stays, with two messages, and five bursts that will go,
    // each image with one message unread.
    driver.image(id, STAYS, 2, false);
    for burst in 0..BURSTS {
        for session_id in burst * BURST..(burst + 1) * BURST {
            driver.image(id, session_id, 1, true);
        }
        driver.read_up_to_here(&mut client);
        assert_eq!(subscription.poll(|_, _| {}, 0), Ok(0));
    }
    assert_eq!(subscription.image_count(), 256);

    // Five bursts go, with one poll after each. A poll that stopped at each fault would
    // leave 50 events of the first burst, and the second would fill the queue.
    for burst in 0..BURSTS {
        for session_id in burst * BURST..(burst + 1) * BURST {
            driver.withdraw(id, session_id);
        }
        driver.read_up_to_here(&mut client);
        assert_eq!(client.closed(), None, "burst {burst}");
        told(&mut subscription, burst);
    }
    // 250 faults wait. 20 more images join and go: the list is full after six of them,
    // and the next events stay in the queue until there is room.
    let first_late = BURSTS * BURST;
    for session_id in first_late..first_late + LATE {
        driver.image(id, session_id, 1, true);
        driver.withdraw(id, session_id);
    }
    driver.read_up_to_here(&mut client);
    for session_id in BURSTS..first_late + LATE {
        told(&mut subscription, session_id);
    }

    // Every fault was returned, and the image that stays is read from where it stood.
    let mut read = Vec::new();
    let polled = subscription.poll(
        |body, header| read.push((header.session_id(), body.len())),
        10,
    );
    assert_eq!(polled, Ok(2));
    assert_eq!(read, [(STAYS, 8), (STAYS, 8)]);
    assert_eq!(subscription.image_count(), 1);
    assert_eq!(client.closed(), None);
}
