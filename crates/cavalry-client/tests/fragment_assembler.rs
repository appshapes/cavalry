//! `FragmentAssembler` against a real driver in this process (`spec/log-buffer.md`,
//! "Reassembling a message"; ADR 0200; invariants 1 and 3). The case at the bound, every
//! image a subscription holds inside a message at once, comes first; then every way a
//! message can fail to be whole, each break reported once at its place; then messages of
//! every length, whole, once and in order, over both transports, from one publisher and
//! from two. `tests/fragment_assembler_allocations.rs` is the allocation gate over the
//! same path, alone in its process.

use std::cell::RefCell;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use cavalry_client::{
    Action, AssemblyFault, Cavalry, DataFrameHeader, Fault, Flags, FragmentAssembler, FrameType,
    MAX_IMAGES, NULL_LENGTH, Offer, Positions, Publication, Subscription,
};
use cavalry_driver::Driver;
use cavalry_shm::counters::CountersReader;
use cavalry_shm::counters::generated::{
    CLIENT_DROPPED_MESSAGE_REPORTS, CLUSTER_COMMIT_POSITION, DRIVER_REGISTRY_FULL,
};
use cavalry_shm::log::{LogBuffers, TermWriter};

// This test's ports, from the one file that says how they are taken and why, which is
// `cavalry-raft`'s: `crates/cavalry-raft/tests/ports/mod.rs`.
#[path = "../../cavalry-raft/tests/ports/mod.rs"]
mod ports;

const DEADLINE: Duration = Duration::from_secs(20);

/// A directory of its own per test, removed when the guard drops.
struct TestDir(PathBuf);

impl TestDir {
    fn new(test: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "cavalry-client-assembler-{}-{test}",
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

std::thread_local! {
    /// The steps this test has waited for, in order: what each was, how many times it was
    /// waited for in a row, and how long that took.
    static WAITED: RefCell<Vec<(String, u32, Duration)>> = const { RefCell::new(Vec::new()) };
}

/// Runs `step` until it says it is done, within [`DEADLINE`]. A failure names the step
/// that waited, and how long each step before it took.
fn until(what: &str, mut step: impl FnMut() -> bool) {
    let began = Instant::now();
    while !step() {
        assert!(
            began.elapsed() < DEADLINE,
            "not within {DEADLINE:?}: {what}; the steps before it: {}",
            waited()
        );
        std::thread::yield_now();
    }
    WAITED.with_borrow_mut(|steps| match steps.last_mut() {
        Some((last, times, took)) if last == what => {
            *times += 1;
            *took += began.elapsed();
        }
        _ => steps.push((what.to_string(), 1, began.elapsed())),
    });
}

fn waited() -> String {
    WAITED.with_borrow(|steps| {
        let steps: Vec<String> = steps
            .iter()
            .map(|(what, times, took)| format!("{what}, {times} in {took:?}"))
            .collect();
        if steps.is_empty() {
            "none".to_string()
        } else {
            steps.join("; ")
        }
    })
}

/// The reports of dropped messages that the counters file holds for `client_id`, as
/// reason, first stream and count.
fn reports(dir: &Path, client_id: i64) -> Vec<(i32, i32, i64)> {
    let counters = CountersReader::open(dir).expect("the counters");
    let mut found: Vec<_> = (0..counters.capacity())
        .filter_map(|id| {
            let fields = counters.record(id).ok().flatten()?;
            let key = fields.key();
            let number = |at: usize| i32::from_le_bytes(key[at..at + 4].try_into().expect("4"));
            (fields.type_id() == CLIENT_DROPPED_MESSAGE_REPORTS.0
                && key[..8] == client_id.to_le_bytes())
            .then(|| (number(8), number(12), counters.read(id).expect("its value")))
        })
        .collect();
    found.sort_unstable();
    found
}

/// Joins `count` images and reads no frame.
fn join(subscription: &mut Subscription, count: usize) {
    until("the images join", || {
        subscription.poll(|_, _| {}, 0).expect("the poll applies");
        subscription.image_count() == count
    });
}

/// The position after `message` when the publication took it, and `None` when it is to be
/// offered again.
fn offer(publication: &mut Publication, message: &[u8]) -> Option<i64> {
    match publication.offer(message) {
        Ok(position) => Some(position),
        Err(Offer::NotConnected | Offer::BackPressured | Offer::AdminAction) => None,
        Err(other) => panic!("{other}"),
    }
}

fn offered(publication: &mut Publication, message: &[u8]) -> bool {
    offer(publication, message).is_some()
}

/// A message of `length` bytes that no other `number` or `length` gives.
fn message(number: u64, length: usize) -> Vec<u8> {
    (0..length as u64)
        .map(|i| (i.wrapping_mul(31) ^ (i >> 8) ^ number.wrapping_mul(97)) as u8)
        .collect()
}

fn dropped(position: i64, reason: &'static str, publication: &Publication) -> AssemblyFault {
    AssemblyFault::MessageDropped {
        session_id: publication.session_id(),
        position,
        reason,
    }
}

/// A publication whose frames a test writes one by one, as a publisher that is stopped
/// inside an offer leaves them, with padding where the driver unblocks it.
struct ByHand {
    writer: TermWriter,
    positions: Positions,
    session_id: i32,
    stream_id: i32,
}

impl ByHand {
    fn new(dir: &Path, publication: &Publication) -> Self {
        let log = LogBuffers::open(dir, publication.registration_id(), true).expect("the log");
        let (session_id, stream_id) = (publication.session_id(), publication.stream_id());
        ByHand {
            writer: log.writer(session_id, stream_id).expect("the writer"),
            positions: log.positions(),
            session_id,
            stream_id,
        }
    }

    /// Writes one frame at the tail and returns its position.
    fn frame(&mut self, frame_type: FrameType, flags: Flags, body: &[u8]) -> i64 {
        let position = self.writer.position();
        let header = DataFrameHeader::new(frame_type, flags, 32 + body.len())
            .expect("a header")
            .with_term_offset(self.positions.term_offset_of(position).cast_signed())
            .with_session_id(self.session_id)
            .with_stream_id(self.stream_id)
            .with_term_id(self.positions.term_id_of(position));
        let mut bytes = header.to_bytes().to_vec();
        bytes.extend_from_slice(body);
        self.writer.write(&bytes, i64::MAX).expect("written");
        assert!(self.writer.position() > position, "the frame is written");
        position
    }

    fn data(&mut self, flags: Flags, body: &[u8]) -> i64 {
        self.frame(FrameType::Data, flags, body)
    }

    fn padding(&mut self, length: usize) -> i64 {
        self.frame(FrameType::Pad, Flags::NONE, &vec![0; length - 32])
    }
}

/// What the next poll that reads or faults gives: the messages it handed over, or its
/// fault.
fn next(
    assembler: &mut FragmentAssembler,
    subscription: &mut Subscription,
) -> Result<Vec<Vec<u8>>, AssemblyFault> {
    let mut messages = Vec::new();
    let mut outcome = Ok(0);
    until("a message or a fault comes", || {
        outcome = assembler.poll(subscription, |body, _| messages.push(body.to_vec()), 100);
        outcome.is_err() || !messages.is_empty()
    });
    outcome.map(|_| messages)
}

/// The full case (invariant 3): all the images a subscription holds are inside a long
/// message at once. Each has a buffer, and no more is held; the image past the bound is
/// the subscription's own refusal; and every message then comes whole.
#[test]
fn every_image_a_subscription_holds_can_be_inside_a_message_at_once() {
    let dir = TestDir::new("bound");
    let driver = Driver::start(dir.path(), dir.path().join("log")).expect("the driver starts");
    let mut client = Cavalry::connect_to(dir.path()).expect("connects");
    // The shortest term, so that 257 publications' logs and images are small.
    let channel = format!("cavalry:udp?endpoint=127.0.0.1:{}", ports::free_port());
    let short_term = format!("{channel}|term-length=64k");
    let mut subscription = client.add_subscription(&channel, 1).expect("added");
    let mut sessions = Vec::new();
    let mut publications = Vec::new();
    for number in 0..MAX_IMAGES {
        let mut publication = client
            .add_exclusive_publication(&short_term, 1)
            .expect("added");
        join(&mut subscription, number + 1);
        let body = message(number as u64, publication.max_message_length());
        until("the offer goes through", || {
            offered(&mut publication, &body)
        });
        sessions.push(publication.session_id());
        publications.push(publication);
    }
    let longest = publications[0].max_message_length();
    assert!(longest > 5 * publications[0].max_payload_length());

    // No message is taken, so each stays in its buffer from its first fragment on.
    let mut assembler = FragmentAssembler::new();
    until("every image is inside its message", || {
        assembler
            .controlled_poll(&mut subscription, |_, _| Action::Abort, MAX_IMAGES)
            .expect("polls");
        subscription
            .images()
            .iter()
            .all(|image| image.position() > 0)
    });
    assert_eq!(assembler.memory(), MAX_IMAGES * longest);

    let past = client
        .add_exclusive_publication(&short_term, 1)
        .expect("added");
    let mut refused = Ok(0);
    until("the image past the bound is refused", || {
        refused = assembler.controlled_poll(&mut subscription, |_, _| Action::Abort, MAX_IMAGES);
        refused.is_err()
    });
    let session_id = past.session_id();
    assert_eq!(
        refused,
        Err(AssemblyFault::Poll(Fault::ImagesFull { session_id }))
    );

    let mut received = vec![0; MAX_IMAGES];
    until("every message comes", || {
        assembler
            .poll(
                &mut subscription,
                |body, header| {
                    let number = sessions
                        .iter()
                        .position(|&session| session == header.session_id())
                        .expect("a session of this test");
                    assert!(body == message(number as u64, longest), "message {number}");
                    received[number] += 1;
                },
                100,
            )
            .expect("nothing is dropped");
        received.iter().all(|&count| count > 0)
    });
    assert!(received.iter().all(|&count| count == 1));
    assert_eq!(assembler.memory(), MAX_IMAGES * longest);
    assembler.free_unused();
    assert_eq!(assembler.memory(), 0);
    client.close().expect("closes");
    driver.close().expect("the driver closes");
}

/// A replay that starts inside a message: no part of it is handed over, its absence is
/// one fault, and the message after it comes whole.
#[test]
fn a_replay_that_starts_inside_a_message_reports_it_once() {
    let dir = TestDir::new("replay");
    let driver = Driver::start(dir.path(), dir.path().join("log")).expect("the driver starts");
    let mut client = Cavalry::connect_to(dir.path()).expect("connects");
    let mut publication = client
        .add_exclusive_publication("cavalry:ipc", 1)
        .expect("added");
    let recording = client
        .start_recording("cavalry:ipc", 1)
        .expect("a recording");
    let payload = publication.max_payload_length();
    let bodies = [message(0, 5 * payload), message(1, 3 * payload + 1)];
    for body in &bodies {
        until("the offer goes through", || offered(&mut publication, body));
    }
    let end = publication.position().expect("a position");
    until("the recording is synced", || {
        recording.synced_position() == end
    });
    client
        .stop_recording(recording.recording_id())
        .expect("stops");

    let mut subscription = client.add_subscription("cavalry:ipc", 2).expect("added");
    // The second of the first message's five fragments.
    let inside = (payload + 32) as i64;
    let replay = client
        .start_replay(
            recording.recording_id(),
            inside,
            NULL_LENGTH,
            2,
            "cavalry:ipc",
        )
        .expect("a replay starts at a frame inside a message");
    let mut assembler = FragmentAssembler::new();
    assert_eq!(
        next(&mut assembler, &mut subscription),
        Err(AssemblyFault::MessageDropped {
            session_id: replay.session_id(),
            position: inside,
            reason: AssemblyFault::NO_BEGIN,
        })
    );
    assert_eq!(
        next(&mut assembler, &mut subscription),
        Ok(vec![bodies[1].clone()])
    );
    client.close().expect("closes");
    driver.close().expect("the driver closes");
}

/// A subscription added to a live `cavalry:udp` image joins it at its rebuild position,
/// which is inside a message when the message is longer than the receiver window: the
/// second subscriber is told of that message, and the first, which was there, gets it.
#[test]
fn a_subscription_that_joins_a_udp_image_inside_a_message_is_told() {
    let dir = TestDir::new("udp-join");
    let driver = Driver::start(dir.path(), dir.path().join("log")).expect("the driver starts");
    let mut client = Cavalry::connect_to(dir.path()).expect("connects");
    let channel = format!("cavalry:udp?endpoint=127.0.0.1:{}", ports::free_port());
    let mut first = client.add_subscription(&channel, 1).expect("added");
    let mut publication = client
        .add_exclusive_publication(&channel, 1)
        .expect("added");
    join(&mut first, 1);
    let bodies = [
        message(0, publication.max_message_length()),
        message(1, 9000),
    ];
    for body in &bodies {
        until("the offer goes through", || offered(&mut publication, body));
    }
    // Nobody reads, so the image fills to the window's end and stops there, inside the
    // first message. A second joins once some of it has come: until its join is past
    // the message's first fragment, it is taken back and added again.
    let mut second = client.add_subscription(&channel, 1).expect("added");
    join(&mut second, 1);
    until("the second joins past the first fragment", || {
        if second.images()[0].position() > 0 {
            return true;
        }
        second = client.add_subscription(&channel, 1).expect("added");
        join(&mut second, 1);
        false
    });
    let joined = second.images()[0].position();
    assert!(
        joined < publication.max_message_length() as i64,
        "inside it: {joined}"
    );

    let mut assemblers = [FragmentAssembler::new(), FragmentAssembler::new()];
    let mut got: [Vec<Vec<u8>>; 2] = [Vec::new(), Vec::new()];
    let mut faults = Vec::new();
    // The slower of the two holds the window, so they are read in turn.
    until("both read to the end", || {
        for (index, subscription) in [&mut first, &mut second].into_iter().enumerate() {
            let outcome =
                assemblers[index].poll(subscription, |body, _| got[index].push(body.to_vec()), 64);
            if let Err(fault) = outcome {
                faults.push((index, fault));
            }
        }
        got[0].len() == 2 && got[1].len() == 1
    });
    assert_eq!(
        faults,
        [(1, dropped(joined, AssemblyFault::NO_BEGIN, &publication))],
        "one report, to the one that missed it"
    );
    assert!(got[0] == bodies, "the first subscriber has both, whole");
    assert!(
        got[1] == bodies[1..],
        "the second has the one after its join"
    );
    client.close().expect("closes");
    driver.close().expect("the driver closes");
}

/// A publisher that dies inside its offer: the driver's padding ends the message, and so
/// does the next message where there is none. Each break is one fault at its place: what
/// comes after a break may be another message's, so it is reported too, and what follows
/// it without a break is not.
#[test]
fn a_message_with_no_end_is_reported_at_its_place() {
    let dir = TestDir::new("cut");
    let driver = Driver::start(dir.path(), dir.path().join("log")).expect("the driver starts");
    let mut client = Cavalry::connect_to(dir.path()).expect("connects");
    let mut subscription = client.add_subscription("cavalry:ipc", 1).expect("added");
    let publication = client
        .add_exclusive_publication("cavalry:ipc", 1)
        .expect("added");
    join(&mut subscription, 1);
    let mut log = ByHand::new(dir.path(), &publication);
    let mut assembler = FragmentAssembler::new();
    let cut = |position| Err(dropped(position, AssemblyFault::CUT_SHORT, &publication));
    let no_begin = |position| Err(dropped(position, AssemblyFault::NO_BEGIN, &publication));

    // Padding after its second fragment, then two fragments that its publisher wrote late,
    // or that are the rest of a second message whose first was padded as well: nothing in
    // the log tells which. Then a message in one frame.
    let begin = log.data(Flags::BEGIN, b"one ");
    log.data(Flags::NONE, b"two ");
    log.padding(64);
    let late = log.data(Flags::NONE, b"late ");
    log.data(Flags::END, b"later");
    log.data(Flags::UNFRAGMENTED, b"whole");
    assert_eq!(next(&mut assembler, &mut subscription), cut(begin));
    assert_eq!(next(&mut assembler, &mut subscription), no_begin(late));
    assert_eq!(
        next(&mut assembler, &mut subscription),
        Ok(vec![b"whole".to_vec()])
    );

    // Padding and nothing after it: reported without waiting for another message.
    let begin = log.data(Flags::BEGIN, b"three ");
    log.padding(96);
    assert_eq!(next(&mut assembler, &mut subscription), cut(begin));

    // The next message's first fragment, then one in one frame, straight after it.
    for flags in [Flags::BEGIN, Flags::UNFRAGMENTED] {
        let begin = log.data(Flags::BEGIN, b"four ");
        log.data(flags, b"five");
        if flags == Flags::BEGIN {
            log.data(Flags::END, b" six");
        }
        assert_eq!(next(&mut assembler, &mut subscription), cut(begin));
        let whole = if flags == Flags::BEGIN {
            "five six"
        } else {
            "five"
        };
        assert_eq!(
            next(&mut assembler, &mut subscription),
            Ok(vec![whole.as_bytes().to_vec()]),
            "the message that showed the break is not lost with it"
        );
    }

    // A message whose first fragment was padded, and a second padding inside it.
    log.padding(64);
    let first = log.data(Flags::NONE, b"seven ");
    log.data(Flags::NONE, b"and a half ");
    log.padding(32);
    let second = log.data(Flags::NONE, b"eight ");
    log.data(Flags::END, b"and a half");
    assert_eq!(next(&mut assembler, &mut subscription), no_begin(first));
    assert_eq!(next(&mut assembler, &mut subscription), no_begin(second));
    log.data(Flags::UNFRAGMENTED, b"nine");
    assert_eq!(
        next(&mut assembler, &mut subscription),
        Ok(vec![b"nine".to_vec()])
    );

    // A fragment the program read with a poll of the subscription's own.
    let begin = log.data(Flags::BEGIN, b"ten ");
    log.data(Flags::NONE, b"eleven ");
    let after = log.data(Flags::NONE, b"twelve ");
    log.data(Flags::END, b"thirteen");
    until("one fragment is read", || {
        assembler
            .poll(&mut subscription, |_, _| panic!("not whole"), 1)
            .expect("polls")
            == 1
    });
    assert_eq!(
        subscription.poll(|body, _| assert_eq!(body, b"eleven "), 1),
        Ok(1)
    );
    assert_eq!(next(&mut assembler, &mut subscription), cut(begin));
    assert_eq!(next(&mut assembler, &mut subscription), no_begin(after));
    log.data(Flags::UNFRAGMENTED, b"fourteen");
    assert_eq!(
        next(&mut assembler, &mut subscription),
        Ok(vec![b"fourteen".to_vec()])
    );
    client.close().expect("closes");
    driver.close().expect("the driver closes");
}

/// Fragments that add up to more than the log allows a message to be are no message: no
/// buffer grows for them.
#[test]
fn a_message_longer_than_its_log_allows_is_reported_and_grows_nothing() {
    let dir = TestDir::new("too-long");
    let driver = Driver::start(dir.path(), dir.path().join("log")).expect("the driver starts");
    let mut client = Cavalry::connect_to(dir.path()).expect("connects");
    let mut subscription = client.add_subscription("cavalry:ipc", 1).expect("added");
    let publication = client
        .add_exclusive_publication("cavalry:ipc", 1)
        .expect("added");
    join(&mut subscription, 1);
    let mut log = ByHand::new(dir.path(), &publication);
    let mut assembler = FragmentAssembler::new();
    let fragment = vec![7u8; 1 << 20];
    let longest = publication.max_message_length();
    let begin = log.data(Flags::BEGIN, &fragment);
    for _ in 1..longest / fragment.len() {
        log.data(Flags::NONE, &fragment);
    }
    log.data(Flags::NONE, b"one byte would be too many");
    log.data(Flags::END, b"");
    log.data(Flags::UNFRAGMENTED, b"whole");
    assert_eq!(
        next(&mut assembler, &mut subscription),
        Err(dropped(begin, AssemblyFault::TOO_LONG, &publication))
    );
    assert_eq!(assembler.memory(), longest);
    assert_eq!(
        next(&mut assembler, &mut subscription),
        Ok(vec![b"whole".to_vec()])
    );

    // One fragment that is too long by itself, and the rest of its message.
    let begin = log.data(Flags::BEGIN, &vec![7u8; longest + 1]);
    log.data(Flags::END, b"rest");
    log.data(Flags::UNFRAGMENTED, b"whole");
    assert_eq!(
        next(&mut assembler, &mut subscription),
        Err(dropped(begin, AssemblyFault::TOO_LONG, &publication))
    );
    assert_eq!(
        next(&mut assembler, &mut subscription),
        Ok(vec![b"whole".to_vec()])
    );
    assert_eq!(assembler.memory(), longest);
    client.close().expect("closes");
    driver.close().expect("the driver closes");
}

/// An image that goes inside a message: the message is reported and its buffer is free,
/// with no other image to read; so it is when the client closes, before the poll that
/// says so, and when the assembler is given another subscription.
#[test]
fn an_image_that_goes_inside_a_message_is_reported_and_frees_its_buffer() {
    let dir = TestDir::new("gone");
    let driver = Driver::start(dir.path(), dir.path().join("log")).expect("the driver starts");
    let mut client = Cavalry::connect_to(dir.path()).expect("connects");
    let mut subscription = client.add_subscription("cavalry:ipc", 1).expect("added");
    let mut other = client.add_subscription("cavalry:ipc", 2).expect("added");
    let mut assembler = FragmentAssembler::new();
    // Reads the first fragment of a message whose others never come.
    let mut begin = |assembler: &mut FragmentAssembler, subscription: &mut Subscription| {
        let publication = client
            .add_exclusive_publication("cavalry:ipc", 1)
            .expect("added");
        join(subscription, 1);
        let position = ByHand::new(dir.path(), &publication).data(Flags::BEGIN, b"one ");
        until("the fragment is read", || {
            assembler
                .poll(subscription, |_, _| panic!("not whole"), 10)
                .expect("polls")
                == 1
        });
        let gone = dropped(position, AssemblyFault::IMAGE_GONE, &publication);
        (publication, gone)
    };

    let (publication, gone) = begin(&mut assembler, &mut subscription);
    publication.close().expect("closes");
    assert_eq!(next(&mut assembler, &mut subscription), Err(gone));
    assert_eq!(subscription.image_count(), 0);
    let buffer = assembler.memory();

    let (publication, gone) = begin(&mut assembler, &mut subscription);
    assert_eq!(
        assembler.memory(),
        buffer,
        "the buffer was free and is used again"
    );
    assert_eq!(assembler.poll(&mut other, |_, _| {}, 10), Err(gone));
    assert_eq!(assembler.poll(&mut other, |_, _| {}, 10), Ok(0));
    publication.close().expect("closes");
    until("its image goes", || {
        subscription.poll(|_, _| {}, 10).expect("polls");
        subscription.image_count() == 0
    });

    let (_publication, gone) = begin(&mut assembler, &mut subscription);
    client.close().expect("closes");
    assert_eq!(next(&mut assembler, &mut subscription), Err(gone));
    let closed = Err(AssemblyFault::Poll(Fault::Closed));
    assert_eq!(next(&mut assembler, &mut subscription), closed);
    assert_eq!(next(&mut assembler, &mut subscription), closed);
    driver.close().expect("the driver closes");
}

/// Two images that go inside their messages between two polls, one of their places in the
/// subscription taken by a new image: each message is reported, one a poll, and the new
/// image's comes whole, with no byte of theirs.
#[test]
fn images_replaced_between_two_polls_are_each_reported() {
    let dir = TestDir::new("replaced");
    let driver = Driver::start(dir.path(), dir.path().join("log")).expect("the driver starts");
    let mut client = Cavalry::connect_to(dir.path()).expect("connects");
    let mut subscription = client.add_subscription("cavalry:ipc", 1).expect("added");
    let mut assembler = FragmentAssembler::new();
    let mut expected = Vec::new();
    let mut publications = Vec::new();
    for count in 1..=2 {
        let publication = client
            .add_exclusive_publication("cavalry:ipc", 1)
            .expect("added");
        join(&mut subscription, count);
        let begin = ByHand::new(dir.path(), &publication).data(Flags::BEGIN, b"theirs ");
        until("the fragment is read", || {
            assembler
                .poll(&mut subscription, |_, _| panic!("not whole"), 10)
                .expect("polls")
                == 1
        });
        expected.push(dropped(begin, AssemblyFault::IMAGE_GONE, &publication));
        publications.push(publication);
    }
    drop(publications);
    join(&mut subscription, 0);
    let publication = client
        .add_exclusive_publication("cavalry:ipc", 1)
        .expect("added");
    join(&mut subscription, 1);
    let mut log = ByHand::new(dir.path(), &publication);
    log.data(Flags::BEGIN, b"its ");
    log.data(Flags::END, b"own");

    for _ in 0..2 {
        let fault = next(&mut assembler, &mut subscription).expect_err("a message is gone");
        let index = expected.iter().position(|&one| one == fault);
        expected.swap_remove(index.expect("one of the two, once"));
    }
    assert_eq!(
        next(&mut assembler, &mut subscription),
        Ok(vec![b"its own".to_vec()])
    );
    client.close().expect("closes");
    driver.close().expect("the driver closes");
}

/// A frame that fails a check inside a message: the poll that meets it returns the
/// subscription's fault, and the next reports the message its image left.
#[test]
fn a_message_whose_image_fails_a_check_is_reported_after_the_fault() {
    let dir = TestDir::new("check");
    let driver = Driver::start(dir.path(), dir.path().join("log")).expect("the driver starts");
    let mut client = Cavalry::connect_to(dir.path()).expect("connects");
    let mut subscription = client.add_subscription("cavalry:ipc", 1).expect("added");
    let publication = client
        .add_exclusive_publication("cavalry:ipc", 1)
        .expect("added");
    join(&mut subscription, 1);
    let mut log = ByHand::new(dir.path(), &publication);
    let begin = log.data(Flags::BEGIN, b"one ");
    let after = log.writer.position();
    // A committed frame of version 9, written through the file: the log is in its first
    // term, whose first byte is the file's.
    let path = dir
        .path()
        .join("publications")
        .join(format!("{}.logbuffer", publication.registration_id()));
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(path)
        .expect("the log's file");
    file.write_all_at(&[9, 0x40, 1, 0], after as u64 + 4)
        .expect("written");
    file.write_all_at(&64i32.to_le_bytes(), after as u64)
        .expect("written");

    let mut assembler = FragmentAssembler::new();
    let fault = next(&mut assembler, &mut subscription).expect_err("the check fails");
    assert!(
        matches!(fault, AssemblyFault::Poll(Fault::Image { position, .. }) if position == after),
        "{fault}"
    );
    assert_eq!(
        next(&mut assembler, &mut subscription),
        Err(dropped(begin, AssemblyFault::IMAGE_GONE, &publication))
    );
    assert_eq!(subscription.image_count(), 0);
    client.close().expect("closes");
    driver.close().expect("the driver closes");
}

/// `Action::Abort` leaves the whole message, however many frames carried it, and
/// `Action::Break` ends the image's read after it.
#[test]
fn a_controlled_poll_answers_for_the_whole_message() {
    let dir = TestDir::new("controlled");
    let driver = Driver::start(dir.path(), dir.path().join("log")).expect("the driver starts");
    let mut client = Cavalry::connect_to(dir.path()).expect("connects");
    let mut subscription = client.add_subscription("cavalry:ipc", 1).expect("added");
    let mut publication = client
        .add_exclusive_publication("cavalry:ipc", 1)
        .expect("added");
    join(&mut subscription, 1);
    let payload = publication.max_payload_length();
    let bodies = [
        message(0, 3 * payload),
        message(1, 10),
        message(2, 2 * payload),
    ];
    let mut end = 0;
    for body in &bodies {
        until("the offer goes through", || {
            offer(&mut publication, body)
                .inspect(|&after| end = after)
                .is_some()
        });
    }
    let mut assembler = FragmentAssembler::new();
    // Each message: aborted twice, then taken with a break.
    let mut calls = Vec::new();
    until("every message is taken", || {
        let mut handed = 0;
        assembler
            .controlled_poll(
                &mut subscription,
                |body, header| {
                    handed += 1;
                    let number = calls.len() / 3;
                    assert!(
                        body == bodies[number],
                        "message {number}, whole at every call"
                    );
                    assert_eq!(header.flags(), Flags::UNFRAGMENTED);
                    calls.push(number);
                    if calls.len() % 3 == 0 {
                        Action::Break
                    } else {
                        Action::Abort
                    }
                },
                100,
            )
            .expect("polls");
        assert!(handed <= 1, "an abort and a break each end the read");
        calls.len() == 9
    });
    assert_eq!(calls, [0, 0, 0, 1, 1, 1, 2, 2, 2]);
    assert_eq!(subscription.images()[0].position(), end);
    client.close().expect("closes");
    driver.close().expect("the driver closes");
}

/// The lengths of a message in one frame, of the first in two, of several, and of the
/// longest allowed.
fn lengths(publication: &Publication) -> [usize; 6] {
    let payload = publication.max_payload_length();
    let longest = publication.max_message_length();
    [0, 1, payload, payload + 1, 5 * payload, longest]
}

/// Publishes every length twice on `channel` and reads each back whole, once, in order.
fn every_length_arrives_whole(test: &str, channel: &str) {
    let dir = TestDir::new(test);
    let driver = Driver::start(dir.path(), dir.path().join("log")).expect("the driver starts");
    let mut client = Cavalry::connect_to(dir.path()).expect("connects");
    let mut subscription = client.add_subscription(channel, 1).expect("added");
    let mut publication = client.add_publication(channel, 1).expect("added");
    join(&mut subscription, 1);
    let lengths = lengths(&publication);
    assert!(lengths[5] > 100 * lengths[2], "the longest is many frames");
    let total = 2 * lengths.len();
    let body = |number: usize| message(number as u64, lengths[number % lengths.len()]);
    let mut assembler = FragmentAssembler::new();
    let (mut sent, mut received) = (0, 0);
    let positions = subscription.images()[0].positions();
    // Where each message began, by its header; and where it ended, by its offer.
    let (mut begins, mut ends) = (Vec::new(), Vec::new());
    let mut outgoing = body(0);
    until("every message comes", || {
        if sent < total
            && let Some(end) = offer(&mut publication, &outgoing)
        {
            ends.push(end);
            sent += 1;
            outgoing = body(sent);
        }
        assembler
            .poll(
                &mut subscription,
                |message, header| {
                    assert!(
                        message == body(received),
                        "message {received}, whole, in order"
                    );
                    // The header is the whole message's, however many frames it had.
                    assert_eq!(header.flags(), Flags::UNFRAGMENTED);
                    assert_eq!(header.frame_length() as usize, 32 + message.len());
                    assert_eq!(header.stream_id(), 1);
                    begins.push(positions.position(header.term_id(), header.term_offset() as u32));
                    received += 1;
                },
                64,
            )
            .expect("nothing is dropped");
        received == total
    });
    for (number, (begin, end)) in begins.iter().zip(&ends).enumerate() {
        // Every full fragment's frame, and the last one's, to the next multiple of 32.
        let length = lengths[number % lengths.len()];
        let full = length.saturating_sub(1) / lengths[2];
        let framed =
            full * (lengths[2] + 32) + (length - full * lengths[2] + 32).next_multiple_of(32);
        assert_eq!(
            end - begin,
            framed as i64,
            "message {number} begins where it says"
        );
    }
    for _ in 0..100 {
        assert_eq!(
            assembler.poll(&mut subscription, |_, _| panic!("a message twice"), 64),
            Ok(0)
        );
    }
    client.close().expect("closes");
    driver.close().expect("the driver closes");
}

#[test]
fn every_length_arrives_whole_over_ipc() {
    every_length_arrives_whole("ipc", "cavalry:ipc");
}

#[test]
fn every_length_arrives_whole_over_udp() {
    let port = ports::free_port();
    every_length_arrives_whole("udp", &format!("cavalry:udp?endpoint=127.0.0.1:{port}"));
}

/// Two publishers' long messages on one stream, each poll ending inside one of each: no
/// message holds a byte of another.
#[test]
fn two_publishers_long_messages_are_not_mixed() {
    let dir = TestDir::new("two");
    let driver = Driver::start(dir.path(), dir.path().join("log")).expect("the driver starts");
    let mut client = Cavalry::connect_to(dir.path()).expect("connects");
    let mut subscription = client.add_subscription("cavalry:ipc", 1).expect("added");
    let mut publications: Vec<_> = (0..2)
        .map(|_| {
            client
                .add_exclusive_publication("cavalry:ipc", 1)
                .expect("added")
        })
        .collect();
    join(&mut subscription, 2);
    let length = 20 * publications[0].max_payload_length();
    for number in 0..20u64 {
        for (publisher, publication) in publications.iter_mut().enumerate() {
            let body = message(number * 2 + publisher as u64, length);
            until("the offer goes through", || offered(publication, &body));
        }
    }
    let first = publications[0].session_id();
    let mut assembler = FragmentAssembler::new();
    let mut order = Vec::new();
    let mut received = [0u64; 2];
    until("every message comes", || {
        assembler
            .poll(
                &mut subscription,
                |body, header| {
                    let publisher = usize::from(header.session_id() != first);
                    let number = received[publisher] * 2 + publisher as u64;
                    assert!(body == message(number, length), "message {number}, whole");
                    received[publisher] += 1;
                    order.push(publisher);
                },
                7,
            )
            .expect("nothing is dropped");
        received == [20, 20]
    });
    assert!(
        order.windows(2).filter(|pair| pair[0] != pair[1]).count() > 10,
        "the two were read in turn: {order:?}"
    );
    assert_eq!(
        assembler.memory(),
        2 * publications[0].max_message_length(),
        "both were in assembly at once"
    );
    client.close().expect("closes");
    driver.close().expect("the driver closes");
}

/// Breaks one message of `stream_id` in two places, with the public API alone: the
/// assembler reads its first fragment, a poll of the subscription's own takes the second,
/// and the assembler meets the third. That is two reports, `cut-short` and `no-begin`.
fn break_a_message(client: &mut Cavalry, stream_id: i32) {
    let mut subscription = client
        .add_subscription("cavalry:ipc", stream_id)
        .expect("added");
    let mut publication = client
        .add_exclusive_publication("cavalry:ipc", stream_id)
        .expect("added");
    join(&mut subscription, 1);
    let body = message(0, 4 * publication.max_payload_length());
    until("the offer goes through", || {
        offered(&mut publication, &body)
    });
    let mut assembler = FragmentAssembler::new();
    assert_eq!(
        assembler.poll(&mut subscription, |_, _| panic!("not whole"), 1),
        Ok(1)
    );
    assert_eq!(subscription.poll(|_, _| {}, 1), Ok(1));
    for expected in [AssemblyFault::CUT_SHORT, AssemblyFault::NO_BEGIN] {
        match next(&mut assembler, &mut subscription) {
            Err(AssemblyFault::MessageDropped { reason, .. }) => assert_eq!(reason, expected),
            other => panic!("{expected} was to be reported: {other:?}"),
        }
    }
}

/// The reports of a client are in the counters file, one counter for each reason however
/// many streams they were on, with the stream of the reason's first report (invariant 4).
/// A client that dropped nothing has none, and a client's go with it when it closes.
#[test]
fn a_clients_reports_are_counted_for_each_reason_with_the_first_stream() {
    let dir = TestDir::new("counted");
    let driver = Driver::start(dir.path(), dir.path().join("log")).expect("the driver starts");
    let mut client = Cavalry::connect_to(dir.path()).expect("connects");
    let quiet = Cavalry::connect_to(dir.path()).expect("connects");
    let client_id = client.client_id();
    assert_eq!(reports(dir.path(), client_id), [], "none before a report");

    break_a_message(&mut client, 7);
    until("the first reports are counted", || {
        reports(dir.path(), client_id) == [(1, 7, 1), (2, 7, 1)]
    });
    for stream_id in [-9, 11] {
        break_a_message(&mut client, stream_id);
    }
    until("the reports on other streams are added", || {
        reports(dir.path(), client_id) == [(1, 7, 3), (2, 7, 3)]
    });

    // A message that the subscription before left unfinished is of that one's stream.
    let mut old = client.add_subscription("cavalry:ipc", 21).expect("added");
    let mut new = client.add_subscription("cavalry:ipc", 22).expect("added");
    let mut publication = client
        .add_exclusive_publication("cavalry:ipc", 21)
        .expect("added");
    join(&mut old, 1);
    let body = message(0, 2 * publication.max_payload_length());
    until("the offer goes through", || {
        offered(&mut publication, &body)
    });
    let mut assembler = FragmentAssembler::new();
    assert_eq!(
        assembler.poll(&mut old, |_, _| panic!("not whole"), 1),
        Ok(1)
    );
    assert!(assembler.poll(&mut new, |_, _| {}, 1).is_err());
    until("the unfinished message is counted", || {
        reports(dir.path(), client_id) == [(1, 7, 3), (2, 7, 3), (4, 21, 1)]
    });
    assert_eq!(reports(dir.path(), quiet.client_id()), []);

    client.close().expect("closes");
    until("the driver frees the closed client's counters", || {
        reports(dir.path(), client_id).is_empty()
    });
    quiet.close().expect("closes");
    driver.close().expect("the driver closes");
}

/// A driver with no room for another client counter: the polls return their faults all
/// the same, the client asks once for each reason and never again, and it goes on.
#[test]
fn a_driver_with_no_room_for_the_counter_is_asked_once_and_the_faults_still_come() {
    let dir = TestDir::new("no-room");
    let driver = Driver::start(dir.path(), dir.path().join("log")).expect("the driver starts");
    let mut filler = Cavalry::connect_to(dir.path()).expect("connects");
    let mut held = Vec::new();
    while let Ok(counter) = filler.add_counter(
        CLUSTER_COMMIT_POSITION.0,
        &(held.len() as i32).to_le_bytes(),
        "cluster.commit_position filler",
    ) {
        held.push(counter);
        assert!(
            held.len() <= 256,
            "the driver refuses a counter at its bound"
        );
    }
    assert_eq!(held.len(), 256, "the table is full");
    let refusals = || {
        let counters = CountersReader::open(dir.path()).expect("the counters");
        counters
            .read(DRIVER_REGISTRY_FULL.record())
            .expect("a static counter")
    };
    let before = refusals();

    let mut client = Cavalry::connect_to(dir.path()).expect("connects");
    // Each checks that both faults come.
    break_a_message(&mut client, 1);
    until("the client asks for a counter for each reason", || {
        refusals() == before + 2
    });
    for stream_id in 2..5 {
        break_a_message(&mut client, stream_id);
    }
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(refusals(), before + 2, "asked once for each, and not again");
    assert_eq!(reports(dir.path(), client.client_id()), []);
    client.close().expect("closes");
    drop(held);
    filler.close().expect("closes");
    driver.close().expect("the driver closes");
}
