//! An image the driver could not make, through the client against a real driver in this
//! process: the driver's images registry at its capacity, 2,048, refuses the next image
//! of a subscription with an `error` under the subscription's registration id, which
//! answers no command. The subscription's next poll reports it, `image-refused`, and the
//! subscription, its other images and the client go on (`spec/client-protocol.md`, "An
//! image the driver could not make"; ADR 0190; issue 16). And a committed log whose
//! replay's image is refused ends on the refusal only when its image has still not
//! joined at the replay's end or 5 s after the open, whichever comes first: not at
//! once, so that a caller that opens the log again does so every 5 s.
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

use cavalry_client::{
    Cavalry, CommittedLog, Counter, Fault, Offer, Publication, Recording, Subscription,
};
use cavalry_driver::{Driver, spec};
use cavalry_proto::client_protocol::Command;
use cavalry_proto::cluster::{
    LOG_RECORDINGS_FILE_PREFIX, MAX_LOG_RECORDINGS_LENGTH, write_log_recordings,
};
use cavalry_shm::command_ring::CommandRing;
use cavalry_shm::counters::generated::{
    CLUSTER_COMMIT_POSITION, CLUSTER_LOG_RECORDING_ID, DRIVER_REGISTRY_FULL, REPLAY_NOT_CONNECTED,
};
use cavalry_shm::counters::{CounterId, CountersReader};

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
        let ring = CommandRing::open(dir, true).expect("the ring opens");
        let mut producer = ring.producer(spec::DRIVER_TIMEOUT).expect("a producer");
        let client_id = producer.next_correlation_id();
        let mut buffer = vec![0u8; 256];
        for _ in 0..subscriptions {
            let command = Command::AddSubscription {
                client_id,
                correlation_id: producer.next_correlation_id(),
                stream_id: STREAM_ID,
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

/// A member's id, for the committed log's tests: the key of its two counters.
const MEMBER: i32 = 3;

/// The stream the member's log is recorded from.
const RECORDED_STREAM: i32 = 1610;

/// The entries of the member's log, all committed.
const ENTRIES: usize = 3;

/// One poll of a committed log that delivers no entry: there is no image to deliver one.
fn poll_nothing(log: &mut CommittedLog) -> Result<usize, Fault> {
    log.poll(|_, _, _| panic!("an entry, through no image"), 16)
}

/// The value of the driver's counter `id`.
fn counter(dir: &Path, id: CounterId) -> i64 {
    CountersReader::open(dir)
        .expect("the counters open")
        .read(id.record())
        .expect("the counter reads")
}

/// A member played by a client of the driver, as in `tests/committed_log.rs`: a
/// recording of a stream of its own with [`ENTRIES`] entries, all committed, the two
/// counters a service finds a member by, and the member's file of its log's
/// recordings. The recording is live, so a replay of it follows it and does not end.
struct Member {
    client: Cavalry,
    publication: Publication,
    recording: Recording,
    counters: [Counter; 2],
}

impl Member {
    fn with_a_log(dir: &Path) -> Self {
        let mut client = Cavalry::connect_to(dir).expect("the member's client connects");
        let key = MEMBER.to_le_bytes();
        let log_recording_id = client
            .add_counter(
                CLUSTER_LOG_RECORDING_ID.0,
                &key,
                &format!("cluster.log_recording_id {MEMBER}"),
            )
            .expect("the recording's id counter");
        log_recording_id.store_release(-1).expect("stores");
        let commit_position = client
            .add_counter(
                CLUSTER_COMMIT_POSITION.0,
                &key,
                &format!("cluster.commit_position {MEMBER}"),
            )
            .expect("the commit position counter");
        let mut publication = client
            .add_exclusive_publication("cavalry:ipc", RECORDED_STREAM)
            .expect("the member's publication");
        let recording = client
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
            dir.join(format!("{LOG_RECORDINGS_FILE_PREFIX}{MEMBER}")),
            &file[..length],
        )
        .expect("the file is stored");
        log_recording_id
            .store_release(recording.recording_id())
            .expect("stores");
        commit_position.store_release(end).expect("stores");
        Self {
            client,
            publication,
            recording,
            counters: [log_recording_id, commit_position],
        }
    }

    fn close(self) {
        let Self {
            client,
            publication,
            recording,
            counters,
        } = self;
        drop(counters);
        drop(publication);
        drop(recording);
        client.close().expect("the member's client closes");
    }
}

/// Two committed logs opened on a driver whose images registry is full. Each replay's
/// image is refused for both logs' subscriptions, since both read the service log
/// stream, so neither replay has a subscriber, and the driver ends each after its
/// connect timeout, 5 s. Each log holds its refusals until a poll that has applied
/// every event finds its replay ended, or finds the hold 5 s old, and then ends on
/// them as its own fault, once (ADR 0190).
///
/// - Log A is polled throughout. Every poll for 4 s returns 0, and the log is not
///   ended. Then one poll returns the refusal, at least 5 s after the open. So a
///   service or a consensus module that opens the log again on each end does so every
///   5 s, as before the refusal was reported, and not in every duty cycle.
/// - Log B is not polled until its replay has ended, which the driver counts in
///   `replay.not_connected`, so its refusals and its replay's end both arrive before
///   its first poll. That poll takes the refusals and returns 0, and the log is not
///   ended: the replay's end alone does not end a log whose image never joined. The
///   next poll returns the refusal. B was opened over 5 s before it, so the hold's
///   limit ends it there as well as the replay's end; the unit tests of `Ending` hold
///   the replay's end alone.
/// - A publication added on the stream after both have ended is refused for both
///   subscriptions. Neither log reports it, over 100 ms of polls, and each keeps its
///   fault as it was.
///
/// The registry is filled as in the test above, with 3 publications: 683 subscriptions
/// of the filler times 3 is 2,049 pairs, one past the registry.
#[test]
fn a_committed_log_whose_replays_image_is_refused_ends_on_it_when_the_replay_ends() {
    const FILL_PUBLICATIONS: usize = 3;
    const FILL_SUBSCRIPTIONS: usize = spec::MAX_IMAGES / FILL_PUBLICATIONS + 1;
    let dir = TestDir::new("committed-log");
    let driver = Driver::start(dir.path(), dir.path().join("log")).expect("the driver starts");
    let mut member = Member::with_a_log(dir.path());

    // The registry filled past its 2,048: the filler's subscriptions first, then the
    // member's publications.
    let filler = Filler::subscribe(dir.path(), FILL_SUBSCRIPTIONS);
    let fill: Vec<Publication> = (0..FILL_PUBLICATIONS)
        .map(|_| {
            member
                .client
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
    let not_connected = counter(dir.path(), REPLAY_NOT_CONNECTED);

    // The two logs: each a subscription on the service log stream and a replay on it.
    // A's subscription is refused A's replay image, then B's; B's is refused A's, as
    // the subscription is added, and then its own: four refusals, two for each.
    let mut service = Cavalry::connect_to(dir.path()).expect("the service connects");
    let opened = Instant::now();
    let mut log_a = service
        .committed_log(0)
        .expect("the driver answers")
        .expect("the member has its log");
    let mut log_b = service
        .committed_log(0)
        .expect("the driver answers")
        .expect("the member has its log");
    let deadline = Instant::now() + WAIT;
    while registry_full(dir.path()) < full + 4 {
        assert!(
            Instant::now() < deadline,
            "the replays' images were not refused"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    let refused = Fault::ImageRefused {
        error_code: 10,
        count: 2,
    };

    // A: held while the replay lasts, which the driver cannot end before 5 s.
    while opened.elapsed() < Duration::from_secs(4) {
        assert_eq!(
            poll_nothing(&mut log_a),
            Ok(0),
            "log A reported the refusal before its replay ended"
        );
        assert!(!log_a.is_ended(), "log A ended before its replay did");
        std::thread::sleep(Duration::from_millis(1));
    }
    // Then the replay's end, or the hold's limit, makes the refusals the log's own
    // fault, once.
    let deadline = Instant::now() + WAIT;
    loop {
        match poll_nothing(&mut log_a) {
            Ok(0) => {
                assert!(!log_a.is_ended(), "log A ended with no fault");
                assert!(Instant::now() < deadline, "log A never ended");
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(fault) => {
                assert_eq!(fault, refused, "log A");
                break;
            }
            other => panic!("log A: {other:?}"),
        }
    }
    assert!(
        opened.elapsed() >= Duration::from_secs(5),
        "log A ended after {:?}",
        opened.elapsed()
    );
    assert!(log_a.is_ended());
    assert_eq!(log_a.faulted(), Some(refused));
    assert_eq!(
        (log_a.withdrawn_at(), log_a.failed_at(), log_a.position()),
        (None, None, 0)
    );

    // B: its refusals and its replay's end are both stored before its first poll. That
    // poll takes the refusals; the log is not ended by the end alone; the next poll
    // reports them.
    let deadline = Instant::now() + WAIT;
    while counter(dir.path(), REPLAY_NOT_CONNECTED) < not_connected + 2 {
        assert!(
            Instant::now() < deadline,
            "the driver did not end the two replays"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    // The driver sends `replay stopped` as it counts the end: time for the client's
    // conductor to store it.
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(poll_nothing(&mut log_b), Ok(0), "log B's first poll");
    assert!(
        !log_b.is_ended(),
        "log B ended before a poll reported its refusal"
    );
    assert_eq!(log_b.faulted(), None);
    assert_eq!(
        poll_nothing(&mut log_b),
        Err(refused),
        "log B's second poll"
    );
    assert!(log_b.is_ended());
    assert_eq!(log_b.faulted(), Some(refused));

    // A refusal after the end: neither log reports it, and each keeps its fault.
    let late = member
        .client
        .add_exclusive_publication("cavalry:ipc", cavalry_client::SERVICE_LOG_STREAM_ID)
        .expect("a publication on the service log stream");
    let deadline = Instant::now() + WAIT;
    while registry_full(dir.path()) < full + 6 {
        assert!(
            Instant::now() < deadline,
            "the late publication's images were not refused"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    let polled = Instant::now();
    while polled.elapsed() < Duration::from_millis(100) {
        assert_eq!(poll_nothing(&mut log_a), Ok(0), "log A after its end");
        assert_eq!(poll_nothing(&mut log_b), Ok(0), "log B after its end");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(
        (log_a.faulted(), log_b.faulted()),
        (Some(refused), Some(refused)),
        "each keeps its first fault"
    );

    drop(late);
    drop(log_a);
    drop(log_b);
    drop(fill);
    drop(filler);
    service.close().expect("the service closes");
    member.close();
    driver.close().expect("the driver closes");
}

/// A committed log whose replay's image is refused for its subscription while
/// another reader on the same driver reads the service log stream. That reader's
/// subscription holds an image of the replay, so the replay has a subscriber, follows
/// the member's live recording and never ends. The log holds the refusal for 5 s, the
/// replay connect timeout, with its image not joined, and then ends on it, once
/// (ADR 0190).
///
/// The registry is left three images short of full. Three subscriptions on a stream
/// of their own take an image each of one publication; the filler's 682 subscriptions
/// times 3 publications, 2,046 pairs, then fill the rest, one pair past it; and the
/// three subscriptions are closed. Log B, the other reader, opens and joins: its
/// image takes the first of the three. Log A opens: its subscription takes an image
/// of B's replay, and its replay's images are made in the driver's order of
/// subscriptions, B's first, which takes the last of the three, and then A's, which
/// is refused.
#[test]
fn a_committed_log_whose_replay_another_reader_keeps_playing_ends_on_its_refusal_after_5_s() {
    const SPARE_STREAM: i32 = 1611;
    const ANSWERED_STREAM: i32 = 1612;
    const SPARE: usize = 3;
    const FILL_PUBLICATIONS: usize = 3;
    const FILL_SUBSCRIPTIONS: usize = (spec::MAX_IMAGES - SPARE) / FILL_PUBLICATIONS + 1;
    let dir = TestDir::new("committed-log-playing");
    let driver = Driver::start(dir.path(), dir.path().join("log")).expect("the driver starts");
    let mut member = Member::with_a_log(dir.path());
    let mut service = Cavalry::connect_to(dir.path()).expect("the service connects");

    // The three images to free once the registry is full.
    let mut spare: Vec<Subscription> = (0..SPARE)
        .map(|_| {
            service
                .add_subscription("cavalry:ipc", SPARE_STREAM)
                .expect("a spare subscription")
        })
        .collect();
    let spare_publication = member
        .client
        .add_exclusive_publication("cavalry:ipc", SPARE_STREAM)
        .expect("the spare publication");
    let deadline = Instant::now() + WAIT;
    while spare
        .iter()
        .any(|subscription| subscription.image_count() != 1)
    {
        for subscription in &mut spare {
            assert_eq!(
                subscription.poll(|_, _| {}, 16),
                Ok(0),
                "a spare subscription"
            );
        }
        assert!(Instant::now() < deadline, "the spare images never joined");
        std::thread::sleep(Duration::from_millis(1));
    }

    // The rest of the registry, one pair past it: the refused pair is the fill's last.
    let filler = Filler::subscribe(dir.path(), FILL_SUBSCRIPTIONS);
    let fill: Vec<Publication> = (0..FILL_PUBLICATIONS)
        .map(|_| {
            member
                .client
                .add_exclusive_publication("cavalry:ipc", STREAM_ID)
                .expect("a publication of the fill")
        })
        .collect();
    let deadline = Instant::now() + WAIT;
    while registry_full(dir.path()) == 0 {
        assert!(Instant::now() < deadline, "the registry never filled");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(registry_full(dir.path()), 1, "one pair past the registry");

    // Three free: the driver reads one client's commands in order, so the answer to
    // the add that follows the closes says it has removed the spare subscriptions and
    // their images.
    for subscription in spare {
        subscription.close().expect("a spare subscription closes");
    }
    let answered = service
        .add_subscription("cavalry:ipc", ANSWERED_STREAM)
        .expect("the driver answers after the closes");

    // B, the other reader: its image takes the first of the three, and it reads the log.
    let mut log_b = service
        .committed_log(0)
        .expect("the driver answers")
        .expect("the member has its log");
    let mut entries = 0;
    let deadline = Instant::now() + WAIT;
    while entries < ENTRIES {
        entries += log_b
            .poll(|_, _, _| {}, 16)
            .expect("log B reads the member's log");
        assert!(Instant::now() < deadline, "log B read {entries} entries");
        std::thread::sleep(Duration::from_millis(1));
    }

    // A: an image of B's replay for its subscription, B's subscription's image of A's
    // replay, and A's own refused.
    let not_connected = counter(dir.path(), REPLAY_NOT_CONNECTED);
    let opened = Instant::now();
    let mut log_a = service
        .committed_log(0)
        .expect("the driver answers")
        .expect("the member has its log");
    let deadline = Instant::now() + WAIT;
    while registry_full(dir.path()) < 2 {
        assert!(Instant::now() < deadline, "log A's image was not refused");
        std::thread::sleep(Duration::from_millis(1));
    }
    let refused = Fault::ImageRefused {
        error_code: 10,
        count: 1,
    };
    let deadline = Instant::now() + WAIT;
    loop {
        match poll_nothing(&mut log_a) {
            Ok(0) => {
                assert!(!log_a.is_ended(), "log A ended with no fault");
                assert!(Instant::now() < deadline, "log A never ended");
            }
            Err(fault) => {
                assert_eq!(fault, refused, "log A");
                break;
            }
            other => panic!("log A: {other:?}"),
        }
        assert_eq!(
            log_b.poll(|_, _, _| panic!("log B: an entry past the log"), 16),
            Ok(0),
            "log B reads past A's replay"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(
        opened.elapsed() >= Duration::from_secs(5),
        "log A ended after {:?}",
        opened.elapsed()
    );
    assert_eq!(
        counter(dir.path(), REPLAY_NOT_CONNECTED),
        not_connected,
        "A's replay had a subscriber, B's, so the driver did not end it"
    );
    assert!(log_a.is_ended());
    assert_eq!(log_a.faulted(), Some(refused));
    assert_eq!(
        (log_a.withdrawn_at(), log_a.failed_at(), log_a.position()),
        (None, None, 0)
    );
    assert!(!log_b.is_ended(), "log B reads on");
    assert_eq!(log_b.faulted(), None);

    log_a.close(&mut service).expect("log A closes");
    log_b.close(&mut service).expect("log B closes");
    drop(answered);
    drop(fill);
    drop(filler);
    drop(spare_publication);
    service.close().expect("the service closes");
    member.close();
    driver.close().expect("the driver closes");
}
