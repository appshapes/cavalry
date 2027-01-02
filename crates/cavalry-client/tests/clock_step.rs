//! A client and the clock of its host (ADR 0226; CLAUDE.md, invariants 1 and 3;
//! `spec/client-protocol.md`, "Liveness and timeouts"): a client judges its driver by a
//! heartbeat that no longer changes, and never by how old its value looks.
//!
//! The test plays the driver, so that the heartbeat holds what the test says. A step of
//! the host's clock is then a heartbeat that is an hour off the client's own clock: an
//! hour old, as after a step forward before the driver has stored the next one, or an
//! hour ahead. No clock is set.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::time::{Duration, Instant};

use cavalry_client::{Cavalry, ClientError, Closed};
use cavalry_driver::spec;
use cavalry_proto::client_protocol::{Command, ErrorCode, Event, NO_CHANNEL_STATUS};
use cavalry_shm::broadcast::{BroadcastBuffer, Transmitter};
use cavalry_shm::clock::epoch_time;
use cavalry_shm::command_ring::{CommandRing, Consumer};
use cavalry_shm::counters::CountersFile;

const HOUR: i64 = 3_600_000_000_000;
const SECOND: i64 = 1_000_000_000;

/// The driver this test plays.
struct Played {
    dir: PathBuf,
    consumer: Consumer,
    transmitter: Transmitter,
    _counters: CountersFile,
}

impl Drop for Played {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// What the played driver has read.
#[derive(Default)]
struct Read {
    keepalives: AtomicI64,
    removals: AtomicI64,
}

impl Played {
    /// A driver directory whose heartbeat is `age` nanoseconds old.
    fn start(name: &str, age: i64) -> Self {
        let dir =
            std::env::temp_dir().join(format!("cavalry-client-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("clients")).expect("the driver directory");
        let counters =
            CountersFile::create(&dir, spec::COUNTERS_CAPACITY).expect("the counters file");
        let ring = CommandRing::create(&dir, spec::COMMAND_RING_CAPACITY).expect("the ring");
        let consumer = ring
            .consumer(spec::COMMAND_RING_UNBLOCK_TIMEOUT)
            .expect("the ring's consumer");
        consumer.store_heartbeat(epoch_time() - age);
        let broadcast =
            BroadcastBuffer::create(&dir, spec::BROADCAST_CAPACITY).expect("the broadcast buffer");
        Self {
            dir,
            transmitter: broadcast.transmitter().expect("the transmitter"),
            consumer,
            _counters: counters,
        }
    }

    /// Reads every command that waits: an `add subscription` is answered with its id,
    /// and anything else that waits for an answer is refused.
    fn answer(&mut self, read: &Read) {
        let mut answers = Vec::new();
        self.consumer
            .read(16, |type_id, message| {
                match Command::parse(type_id, message) {
                    Ok(Command::AddSubscription { correlation_id, .. }) => {
                        answers.push((correlation_id, true));
                    }
                    Ok(Command::StopRecording { correlation_id, .. }) => {
                        answers.push((correlation_id, false));
                    }
                    Ok(Command::ClientKeepalive { .. }) => {
                        read.keepalives.fetch_add(1, Ordering::AcqRel);
                    }
                    Ok(Command::RemoveSubscription { .. }) => {
                        read.removals.fetch_add(1, Ordering::AcqRel);
                    }
                    _ => {}
                }
            })
            .expect("the ring is read");
        for (correlation_id, added) in answers {
            let event = if added {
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
            };
            let mut bytes = [0u8; 256];
            let length = event.write(&mut bytes).expect("the event encodes");
            self.transmitter
                .transmit(event.event_type() as i32, &bytes[..length])
                .expect("the event is transmitted");
        }
    }
}

fn wait(what: &str, within: Duration, mut until: impl FnMut() -> bool) {
    let started = Instant::now();
    while !until() {
        assert!(started.elapsed() < within, "{what}: not in {within:?}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// The heartbeat is an hour off, backward and then forward, for two keepalives each
/// time. The client stays open, its keepalives go, a command is answered, and the
/// `remove subscription` of a handle that is dropped arrives: refused, it would be lost
/// with nobody told.
#[test]
fn a_step_of_the_hosts_clock_closes_no_client_and_loses_no_command() {
    let mut driver = Played::start("clock-step", 0);
    let mut client = Cavalry::connect_to(&driver.dir).expect("the client connects");
    let offset = AtomicI64::new(0);
    let done = AtomicBool::new(false);
    let read = Read::default();
    std::thread::scope(|scope| {
        let (offset, done, read) = (&offset, &done, &read);
        let driver = &mut driver;
        scope.spawn(move || {
            // As the driver does: once a second, and at once after a step.
            let (mut stored, mut with) = (Instant::now(), 0);
            while !done.load(Ordering::Acquire) {
                let now = offset.load(Ordering::Acquire);
                if now != with || stored.elapsed() >= Duration::from_secs(1) {
                    driver.consumer.store_heartbeat(epoch_time() + now);
                    (stored, with) = (Instant::now(), now);
                }
                driver.answer(read);
                std::thread::sleep(Duration::from_micros(200));
            }
        });
        // Ends the played driver also when an assertion below fails, or the scope
        // would wait for it for ever.
        struct End<'a>(&'a AtomicBool);
        impl Drop for End<'_> {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }
        let _end = End(done);
        for (step, by) in [("an hour old", -HOUR), ("an hour ahead", HOUR)] {
            offset.store(by, Ordering::Release);
            let (keepalives, removals) = (
                read.keepalives.load(Ordering::Acquire),
                read.removals.load(Ordering::Acquire),
            );
            // Two keepalives are half a second apart or more, in which the client looks at
            // the heartbeat hundreds of times.
            wait(
                "two keepalives reach the driver",
                Duration::from_secs(30),
                || {
                    assert_eq!(client.closed(), None, "a heartbeat {step}");
                    read.keepalives.load(Ordering::Acquire) >= keepalives + 2
                },
            );
            let subscription = client
                .add_subscription("cavalry:ipc", 7)
                .unwrap_or_else(|error| panic!("a heartbeat {step}: {error}"));
            drop(subscription);
            wait(
                "the removal reaches the driver",
                Duration::from_secs(5),
                || read.removals.load(Ordering::Acquire) == removals + 1,
            );
        }
    });
    assert_eq!(client.closed(), None);
}

/// A driver that stops is found the driver timeout after its last heartbeat. The
/// client's next command then says the same. Each look of the conductor adds a second at
/// most, so a host that holds the client up makes it later, never earlier.
#[test]
fn an_open_client_finds_a_driver_that_stopped_ten_seconds_after_its_last_heartbeat() {
    let driver = Played::start("driver-stopped", 0);
    let stopped = Instant::now();
    let mut client = Cavalry::connect_to(&driver.dir).expect("the client connects");
    wait("the client closes", Duration::from_secs(60), || {
        client.is_closed()
    });
    let after = stopped.elapsed();
    assert_eq!(client.closed(), Some(Closed::DriverTimeout));
    assert!(after >= Duration::from_millis(9_900), "closed {after:?} on");
    assert!(after < Duration::from_secs(20), "closed {after:?} on");
    assert!(matches!(
        client.add_subscription("cavalry:ipc", 7),
        Err(ClientError::Closed(Closed::DriverTimeout))
    ));
}

/// A client that connects eight seconds after the driver's last heartbeat finds it two
/// seconds later: it is not given the driver timeout anew.
#[test]
fn a_client_counts_the_age_of_the_heartbeat_it_found() {
    let driver = Played::start("driver-stopped-before", 8 * SECOND);
    let connected = Instant::now();
    let client = Cavalry::connect_to(&driver.dir).expect("the client connects");
    wait("the client closes", Duration::from_secs(60), || {
        client.is_closed()
    });
    let after = connected.elapsed();
    assert_eq!(client.closed(), Some(Closed::DriverTimeout));
    assert!(after >= Duration::from_millis(1_900), "closed {after:?} on");
    assert!(after < Duration::from_secs(9), "closed {after:?} on");
}
