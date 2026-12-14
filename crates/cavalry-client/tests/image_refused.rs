//! An image the driver could not make, through the client against a real driver in this
//! process: the driver's images registry at its capacity, 2,048, refuses the next image
//! of a subscription with an `error` under the subscription's registration id, which
//! answers no command. The subscription's next poll reports it, `image-refused`, and the
//! subscription, its other images and the client go on (`spec/client-protocol.md`, "An
//! image the driver could not make"; ADR 0190; issue 16). And a committed log whose
//! replay's image is refused ends on the refusal only when the driver ends the replay,
//! which has no subscriber, 5 s after its start: not at once, so that a caller that
//! opens the log again does so at the driver's pace.
//!
//! The registry fills as the driver's own test of it does
//! (`crates/cavalry-driver/tests/driver.rs`, `the_image_registry_is_bounded_and_says_so`):
//! 4 exclusive publications times 512 subscriptions. Each publication's log is 192 MiB,
//! every page of it made resident as the driver makes it (ADR 0027), so the fewer the
//! publications the cheaper the test: 4, and a fifth, are 960 MiB. And 511 of the
//! subscriptions are a filler's, a client that writes its commands to the ring and reads
//! no event: a client maps every image of its own, and 2,048 mappings of 192 MiB took the
//! client 14 s to make and 16 s to drop on a laptop, where this way the test takes
//! 0.25 s.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use cavalry_client::{Cavalry, Fault, Offer, Publication, Subscription};
use cavalry_driver::{Driver, spec};
use cavalry_proto::client_protocol::Command;
use cavalry_proto::cluster::{
    LOG_RECORDINGS_FILE_PREFIX, MAX_LOG_RECORDINGS_LENGTH, write_log_recordings,
};
use cavalry_shm::command_ring::CommandRing;
use cavalry_shm::counters::CountersReader;
use cavalry_shm::counters::generated::{
    CLUSTER_COMMIT_POSITION, CLUSTER_LOG_RECORDING_ID, DRIVER_REGISTRY_FULL,
};

/// A directory of its own per test, removed when the guard drops.
struct TestDir(PathBuf);

impl TestDir {
    fn new(test: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "cavalry-client-refused-{}-{test}",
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

const STREAM_ID: i32 = 1601;
const SUBSCRIPTIONS: usize = spec::MAX_SUBSCRIPTIONS / 2;
const PUBLICATIONS: usize = spec::MAX_IMAGES / SUBSCRIPTIONS;
const WAIT: Duration = Duration::from_secs(20);

/// Polls `subscription` until the driver's refusals of `expected` images have been
/// reported, and returns the faults that reported them. Every fault on the way is an
/// `image-refused` with code 10; a poll that delivers a fragment, or a count past
/// `expected`, fails the test, and so does a wait past [`WAIT`].
fn refusals(subscription: &mut Subscription, expected: u32, what: &str) -> Vec<u32> {
    let deadline = Instant::now() + WAIT;
    let mut counts = Vec::new();
    while counts.iter().sum::<u32>() < expected {
        match subscription.poll(|_, _| panic!("{what}: a fragment, none published"), 16) {
            Ok(_) => {
                assert!(
                    Instant::now() < deadline,
                    "{what}: {} of {expected} refusals reported in {WAIT:?}: {counts:?}",
                    counts.iter().sum::<u32>()
                );
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(Fault::ImageRefused { error_code, count }) => {
                assert_eq!(error_code, 10, "{what}: the driver's code");
                counts.push(count);
            }
            Err(other) => panic!("{what}: {other}"),
        }
    }
    assert_eq!(counts.iter().sum::<u32>(), expected, "{what}: {counts:?}");
    counts
}

/// Offers `message` until the publication takes it.
fn publish(publication: &mut Publication, message: &[u8]) {
    let deadline = Instant::now() + WAIT;
    loop {
        match publication.offer(message) {
            Ok(_) => return,
            Err(Offer::NotConnected | Offer::BackPressured | Offer::AdminAction) => {
                assert!(Instant::now() < deadline, "the publisher never got through");
                std::thread::sleep(Duration::from_micros(100));
            }
            Err(other) => panic!("{other}"),
        }
    }
}

/// The driver's `driver.registry_full` counter.
fn registry_full(dir: &Path) -> i64 {
    CountersReader::open(dir)
        .expect("the counters open")
        .read(DRIVER_REGISTRY_FULL.record())
        .expect("the counter reads")
}

/// The filler: a client that adds subscriptions by writing to the command ring and
/// reads no event, kept alive by a thread of its own until it is dropped, so that the
/// driver does not time it out and free its images while the test runs.
struct Filler {
    stop: Arc<AtomicBool>,
    keepalive: Option<std::thread::JoinHandle<()>>,
}

impl Filler {
    fn subscribe(dir: &Path, subscriptions: usize) -> Self {
        Self::subscribe_on(dir, STREAM_ID, subscriptions)
    }

    fn subscribe_on(dir: &Path, stream_id: i32, subscriptions: usize) -> Self {
        let ring = CommandRing::open(dir, true).expect("the ring opens");
        let mut producer = ring.producer(spec::DRIVER_TIMEOUT).expect("a producer");
        let client_id = producer.next_correlation_id();
        let mut buffer = vec![0u8; 256];
        for _ in 0..subscriptions {
            let command = Command::AddSubscription {
                client_id,
                correlation_id: producer.next_correlation_id(),
                stream_id,
                channel: b"cavalry:ipc",
            };
            let length = command.write(&mut buffer).expect("encodes");
            producer
                .write(
                    command.command_type() as i32,
                    &buffer[..length],
                    now_nanos(),
                )
                .expect("written");
        }
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let keepalive = std::thread::spawn(move || {
            while !stopped.load(Ordering::Acquire) {
                let command = Command::ClientKeepalive {
                    client_id,
                    correlation_id: producer.next_correlation_id(),
                };
                let length = command.write(&mut buffer).expect("encodes");
                let _ = producer.write(
                    command.command_type() as i32,
                    &buffer[..length],
                    now_nanos(),
                );
                std::thread::sleep(Duration::from_millis(200));
            }
        });
        Self {
            stop,
            keepalive: Some(keepalive),
        }
    }
}

impl Drop for Filler {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(keepalive) = self.keepalive.take() {
            let _ = keepalive.join();
        }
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

#[test]
fn an_image_past_the_images_registry_is_a_fault_on_its_subscription() {
    const {
        assert!(
            PUBLICATIONS * SUBSCRIPTIONS == spec::MAX_IMAGES,
            "the image registry is not a whole number of publications times half the \
             subscriptions registry; choose this test's publications and subscriptions again"
        );
    }
    let dir = TestDir::new("past-the-registry");
    let driver = Driver::start(dir.path(), dir.path().join("log")).expect("the driver starts");
    let mut client = Cavalry::connect_to(dir.path()).expect("the client connects");
    // The filler's subscriptions first, then the client's publications: the driver reads
    // the ring in order, so the client's answer to each add follows the filler's adds,
    // and with the client's own subscription the registry holds its 2,048.
    let filler = Filler::subscribe(dir.path(), SUBSCRIPTIONS - 1);
    let mut publications: Vec<Publication> = (0..PUBLICATIONS)
        .map(|_| {
            client
                .add_exclusive_publication("cavalry:ipc", STREAM_ID)
                .expect("a publication")
        })
        .collect();
    let mut subscription = client
        .add_subscription("cavalry:ipc", STREAM_ID)
        .expect("a subscription");
    let deadline = Instant::now() + WAIT;
    while subscription.images().len() < PUBLICATIONS {
        subscription
            .poll(|_, _| {}, 16)
            .unwrap_or_else(|fault| panic!("the subscription: {fault}"));
        assert!(
            Instant::now() < deadline,
            "the subscription holds {} of {PUBLICATIONS} images",
            subscription.images().len()
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(registry_full(dir.path()), 0, "nothing refused yet");

    // One more publication: its image of every subscription is refused. The client's
    // subscription is told once, at its next poll; the filler reads nothing.
    let mut fifth = client
        .add_exclusive_publication("cavalry:ipc", STREAM_ID)
        .expect("the fifth publication is registered, though no image of it fits");
    assert_eq!(refusals(&mut subscription, 1, "the subscription"), [1]);
    assert_eq!(subscription.images().len(), PUBLICATIONS);
    assert_eq!(registry_full(dir.path()), SUBSCRIPTIONS as i64);

    // The subscription and the client go on: the first publication's message reaches
    // the subscription through the images it holds.
    publish(&mut publications[0], b"after the refusal");
    let mut received = Vec::new();
    let deadline = Instant::now() + WAIT;
    while received.is_empty() {
        subscription
            .poll(|body, _| received.push(body.to_vec()), 16)
            .unwrap_or_else(|fault| panic!("the subscription: {fault}"));
        assert!(
            Instant::now() < deadline,
            "the subscription never read the message"
        );
    }
    assert_eq!(received, [b"after the refusal".to_vec()]);
    assert!(!client.is_closed(), "{:?}", client.closed());

    // A subscription that arrives at a full registry: its `subscription ready` is
    // followed at once by a refusal for each of the five publications, which may reach
    // the conductor in the batch of the answer, while the add is still pending and
    // before the user's thread has the subscription. None is dropped.
    let mut late = client
        .add_subscription("cavalry:ipc", STREAM_ID)
        .expect("the subscription is registered, though none of its images fits");
    let counts = refusals(&mut late, PUBLICATIONS as u32 + 1, "the late subscription");
    assert!(late.images().is_empty());
    assert_eq!(
        registry_full(dir.path()),
        (SUBSCRIPTIONS + PUBLICATIONS + 1) as i64,
        "the late subscription's refusals: {counts:?}"
    );
    // Nothing more to report, and the client is open.
    for _ in 0..3 {
        assert_eq!(late.poll(|_, _| {}, 16), Ok(0));
    }
    assert!(!client.is_closed(), "{:?}", client.closed());

    // The fifth publication has no image anywhere: its publisher sees no subscriber.
    assert!(matches!(
        fifth.offer(b"no image of it"),
        Err(Offer::NotConnected)
    ));
    drop(fifth);
    drop(late);
    drop(subscription);
    drop(publications);
    drop(filler);
    client.close().expect("the client closes");
    driver.close().expect("the driver closes");
}

/// A member's id, for the committed log's test: the key of its two counters.
const MEMBER: i32 = 3;

/// A committed log opened on a driver whose images registry is full. Its replay's image
/// is refused, and the replay, with no subscriber, is ended by the driver after its
/// connect timeout, 5 s. The log holds the refusal until then: every poll returns 0 and
/// the log is not ended. Then one poll returns the refusal, as the log's own fault, and
/// the log is ended with it, with nothing delivered and no other report. So a service
/// or a consensus module that opens the log again on each end does so every 5 s, as it
/// did before the refusal was reported, and not in every duty cycle (ADR 0190).
///
/// The member is played by a client of the driver, as in `tests/committed_log.rs`: a
/// recording of a stream of its own, the two counters a service finds it by, and its
/// file. The registry is filled as in the test above, with 3 publications: 683
/// subscriptions of the filler times 3 is 2,049 pairs, one past the registry.
#[test]
fn a_committed_log_whose_replays_image_is_refused_ends_on_it_when_the_replay_ends() {
    const RECORDED_STREAM: i32 = 1610;
    const FILL_PUBLICATIONS: usize = 3;
    const FILL_SUBSCRIPTIONS: usize = spec::MAX_IMAGES / FILL_PUBLICATIONS + 1;
    const ENTRIES: i64 = 3;
    let dir = TestDir::new("committed-log");
    let driver = Driver::start(dir.path(), dir.path().join("log")).expect("the driver starts");
    let mut member = Cavalry::connect_to(dir.path()).expect("the member's client connects");
    let key = MEMBER.to_le_bytes();
    let log_recording_id = member
        .add_counter(
            CLUSTER_LOG_RECORDING_ID.0,
            &key,
            &format!("cluster.log_recording_id {MEMBER}"),
        )
        .expect("the recording's id counter");
    log_recording_id.store_release(-1).expect("stores");
    let commit_position = member
        .add_counter(
            CLUSTER_COMMIT_POSITION.0,
            &key,
            &format!("cluster.commit_position {MEMBER}"),
        )
        .expect("the commit position counter");
    // The member's log: a recording of its stream, three entries, all committed.
    let mut publication = member
        .add_exclusive_publication("cavalry:ipc", RECORDED_STREAM)
        .expect("the member's publication");
    let recording = member
        .start_recording("cavalry:ipc", RECORDED_STREAM)
        .expect("the member's recording");
    let mut end = 0;
    for _ in 0..ENTRIES {
        let deadline = Instant::now() + WAIT;
        end = loop {
            if let Ok(position) = publication.offer(&[7u8; 32]) {
                break position;
            }
            assert!(
                Instant::now() < deadline,
                "the member's offer never went through"
            );
            std::thread::sleep(Duration::from_millis(1));
        };
    }
    let deadline = Instant::now() + WAIT;
    while recording.synced_position() != end {
        assert!(
            Instant::now() < deadline,
            "the member's recording never synced"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    let mut file = vec![0; MAX_LOG_RECORDINGS_LENGTH];
    let length = write_log_recordings(
        &mut file,
        MEMBER,
        recording.recording_id(),
        0,
        std::iter::empty(),
    )
    .expect("the file is written");
    std::fs::write(
        dir.path()
            .join(format!("{LOG_RECORDINGS_FILE_PREFIX}{MEMBER}")),
        &file[..length],
    )
    .expect("the file is stored");
    log_recording_id
        .store_release(recording.recording_id())
        .expect("stores");
    commit_position.store_release(end).expect("stores");

    // The registry filled past its 2,048: the filler's subscriptions first, then the
    // member's publications.
    let filler = Filler::subscribe_on(dir.path(), STREAM_ID, FILL_SUBSCRIPTIONS);
    let fill: Vec<Publication> = (0..FILL_PUBLICATIONS)
        .map(|_| {
            member
                .add_exclusive_publication("cavalry:ipc", STREAM_ID)
                .expect("a publication of the fill")
        })
        .collect();
    // The driver makes a publication's images after its answer: the fill is complete
    // when the one pair past the registry has been refused.
    let deadline = Instant::now() + WAIT;
    while registry_full(dir.path()) == 0 {
        assert!(Instant::now() < deadline, "the registry never filled");
        std::thread::sleep(Duration::from_millis(1));
    }
    let full = registry_full(dir.path());

    // The service opens the log: its subscription, then the replay, whose image the
    // driver refuses.
    let mut service = Cavalry::connect_to(dir.path()).expect("the service connects");
    let opened = Instant::now();
    let mut log = service
        .committed_log(0)
        .expect("the driver answers")
        .expect("the member has its log");
    let deadline = Instant::now() + WAIT;
    while registry_full(dir.path()) == full {
        assert!(
            Instant::now() < deadline,
            "the replay's image was not refused"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    // Held while the replay lasts: the driver cannot end it before 5 s.
    while opened.elapsed() < Duration::from_secs(4) {
        assert_eq!(
            log.poll(|_, _, _| panic!("an entry, through no image"), 16),
            Ok(0),
            "the log reported the refusal before its replay ended"
        );
        assert!(!log.is_ended(), "the log ended before its replay did");
        std::thread::sleep(Duration::from_millis(1));
    }
    // Then the replay's end makes the refusal the log's own fault, once.
    let refused = Fault::ImageRefused {
        error_code: 10,
        count: 1,
    };
    let deadline = Instant::now() + WAIT;
    loop {
        match log.poll(|_, _, _| panic!("an entry, through no image"), 16) {
            Ok(0) => {
                assert!(!log.is_ended(), "the log ended with no fault");
                assert!(Instant::now() < deadline, "the log never ended");
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(fault) => {
                assert_eq!(fault, refused);
                break;
            }
            other => panic!("{other:?}"),
        }
    }
    assert!(
        opened.elapsed() >= Duration::from_secs(5),
        "ended after {:?}",
        opened.elapsed()
    );
    assert!(log.is_ended());
    assert_eq!(log.faulted(), Some(refused));
    assert_eq!(
        (log.withdrawn_at(), log.failed_at(), log.position()),
        (None, None, 0)
    );
    assert_eq!(log.poll(|_, _, _| {}, 16), Ok(0), "reported once");

    drop(log);
    drop(fill);
    drop(filler);
    service.close().expect("the service closes");
    drop(publication);
    drop(recording);
    member.close().expect("the member's client closes");
    driver.close().expect("the driver closes");
}
