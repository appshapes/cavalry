//! `FragmentAssembler` against a real driver in this process (`spec/log-buffer.md`,
//! "Reassembling a message"; ADR 0200; invariants 1 and 3). The case at the memory
//! limit comes first; then every way a message can fail to be whole, each reported once
//! at its place; then messages of every length, whole, once and in order, over both
//! transports, from one publisher and from two. `tests/fragment_assembler_allocations.rs`
//! is the allocation gate over the same path, alone in its process.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use cavalry_client::{
    Action, AssemblyFault, Cavalry, DataFrameHeader, Fault, Flags, FragmentAssembler, FrameType,
    NULL_LENGTH, Offer, Positions, Publication, Subscription,
};
use cavalry_driver::Driver;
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

/// Runs `step` until it says it is done, within [`DEADLINE`].
fn until(what: &str, mut step: impl FnMut() -> bool) {
    let deadline = Instant::now() + DEADLINE;
    while !step() {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::yield_now();
    }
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

/// The full case (invariant 3). Under a limit of one buffer, two publishers' long
/// messages are in assembly one at a time: the image that finds no room is left at its
/// message, and nothing of either is lost, reordered or mixed.
#[test]
fn at_the_memory_limit_an_image_waits_and_nothing_is_lost() {
    let dir = TestDir::new("limit");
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
    let mut assembler = FragmentAssembler::with_memory_limit(0);
    let length = 10 * publications[0].max_payload_length();
    let short = 100;

    // Each publisher offers five long messages with a short one after each.
    for number in 0..10u64 {
        for (publisher, publication) in publications.iter_mut().enumerate() {
            let body = message(
                number * 2 + publisher as u64,
                if number % 2 == 0 { length } else { short },
            );
            until("the offer goes through", || offered(publication, &body));
        }
    }

    let sessions = [publications[0].session_id(), publications[1].session_id()];
    let mut received = [0u64; 2];
    let (mut waited, mut held) = (0, None);
    until("every message comes", || {
        // Three fragments a poll, so that every long message spans polls.
        assembler
            .poll(
                &mut subscription,
                |body, header| {
                    let publisher = usize::from(header.session_id() == sessions[1]);
                    let number = received[publisher];
                    let length = if number % 2 == 0 { length } else { short };
                    assert!(
                        body == message(number * 2 + publisher as u64, length),
                        "message {number} of publisher {publisher}, whole and in its order"
                    );
                    received[publisher] += 1;
                },
                3,
            )
            .expect("nothing is dropped");
        if assembler.waiting() > 0 {
            waited += 1;
            // The one that waits stands still, so its publisher is held as by any
            // subscriber that is behind.
            held.get_or_insert_with(|| {
                subscription
                    .images()
                    .iter()
                    .map(|image| image.position())
                    .min()
            });
        }
        assert!(assembler.memory() <= publications[0].max_message_length());
        received == [10, 10]
    });
    assert!(waited > 0, "the limit was met");
    assert_eq!(held, Some(Some(0)), "an image waited at its first message");
    assert_eq!(assembler.waiting(), 0);

    assert_eq!(assembler.memory(), publications[0].max_message_length());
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
/// does the next message where there is none. Each is one fault at its place, and what
/// is left of a dropped message is not a second one.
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

    // Padding after its second fragment, then a fragment its publisher wrote late, then a
    // message in one frame.
    let begin = log.data(Flags::BEGIN, b"one ");
    log.data(Flags::NONE, b"two ");
    log.padding(64);
    log.data(Flags::NONE, b"late ");
    log.data(Flags::UNFRAGMENTED, b"whole");
    assert_eq!(next(&mut assembler, &mut subscription), cut(begin));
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

    // A message whose first fragment was the one padded.
    log.padding(64);
    let position = log.data(Flags::NONE, b"seven ");
    log.data(Flags::END, b"eight");
    assert_eq!(
        next(&mut assembler, &mut subscription),
        Err(dropped(position, AssemblyFault::NO_BEGIN, &publication))
    );
    log.data(Flags::UNFRAGMENTED, b"nine");
    assert_eq!(
        next(&mut assembler, &mut subscription),
        Ok(vec![b"nine".to_vec()])
    );

    // A fragment the program read with a poll of the subscription's own.
    let begin = log.data(Flags::BEGIN, b"ten ");
    log.data(Flags::NONE, b"eleven ");
    log.data(Flags::NONE, b"twelve ");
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
