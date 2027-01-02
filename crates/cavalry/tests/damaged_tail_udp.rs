//! Work item 923: what the subscriber on another host is told of a stream that the
//! driver closed for a damaged tail, and which control frames a sender counts.

use std::collections::BTreeMap;
use std::net::UdpSocket;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use cavalry_client::{Cavalry, Fault, Offer, Publication, Subscription};
use cavalry_driver::Driver;
use cavalry_proto::udp::StatusMessage;
use cavalry_shm::counters::CountersReader;

#[path = "../../cavalry-raft/tests/ports/mod.rs"]
mod ports;

/// A message of 8 bytes is a frame of 40, aligned to 64.
const FRAME: i64 = 64;
/// 256,000 bytes of frames: past the receiver window of 131,072, and far inside a term.
const MESSAGES: u64 = 4_000;

struct TestDir(PathBuf);

impl TestDir {
    fn new(test: &str) -> Self {
        let path = std::env::temp_dir().join(format!("cavalry-923-{}-{test}", std::process::id()));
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

/// Every counter in use, by its label.
fn counters(dir: &Path) -> BTreeMap<String, i64> {
    let reader = CountersReader::open(dir).expect("the counters file opens");
    (0..reader.capacity())
        .filter_map(|id| {
            let record = reader.record(id).ok()??;
            let value = reader.value(id).ok()?.get();
            Some((record.label().to_string(), value))
        })
        .collect()
}

fn named(dir: &Path, name: &str) -> i64 {
    counters(dir)
        .iter()
        .find(|(label, _)| label.split(' ').next() == Some(name))
        .map_or(0, |(_, value)| *value)
}

fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn publish_all(publication: &mut Publication) {
    let deadline = Instant::now() + Duration::from_secs(20);
    for number in 0..MESSAGES {
        loop {
            match publication.offer(&number.to_le_bytes()) {
                Ok(_) => break,
                Err(Offer::NotConnected | Offer::BackPressured | Offer::AdminAction) => {
                    assert!(Instant::now() < deadline, "the publisher never got through");
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(other) => panic!("{other}"),
            }
        }
    }
}

/// Writes the active tail of the one publication in `dir` with a term id that is not
/// the active one's, as a buggy client would (`spec/log-buffer.md`, "Tail counters").
fn damage_the_tail(dir: &Path) {
    change_the_tail(dir, |tail| tail.wrapping_add(7 << 32));
}

fn change_the_tail(dir: &Path, change: impl Fn(i64) -> i64) {
    let logs: Vec<_> = std::fs::read_dir(dir.join("publications"))
        .expect("the directory")
        .map(|entry| entry.expect("an entry").path())
        .collect();
    assert_eq!(logs.len(), 1, "{logs:?}");
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&logs[0])
        .expect("the log opens");
    // The metadata page is the file's last 4,096 bytes ("The file").
    let page = file.metadata().expect("the length").len() - 4096;
    let mut magic = [0; 8];
    file.read_exact_at(&mut magic, page).expect("the magic");
    assert_eq!(&magic, b"CVLYLOGB");
    let mut term = [0; 4];
    file.read_exact_at(&mut term, page + 512)
        .expect("the term count");
    assert_eq!(i32::from_le_bytes(term), 0, "the first term is active");
    let mut tail = [0; 8];
    file.read_exact_at(&mut tail, page + 128).expect("the tail");
    let tail = change(i64::from_le_bytes(tail));
    file.write_all_at(&tail.to_le_bytes(), page + 128)
        .expect("the tail is damaged");
}

/// Reads until no image is left: the faults on the way and the messages, in order.
fn until_gone(subscription: &mut Subscription) -> (Vec<Fault>, Vec<u64>) {
    let deadline = Instant::now() + Duration::from_secs(40);
    let (mut faults, mut got) = (Vec::new(), Vec::new());
    loop {
        let polled = subscription.poll(
            |body, _| got.push(u64::from_le_bytes(body.try_into().expect("8 bytes"))),
            64,
        );
        if let Err(fault) = polled {
            faults.push(fault);
            continue;
        }
        if subscription.image_count() == 0 {
            return (faults, got);
        }
        assert!(Instant::now() < deadline, "the image stays");
        std::thread::sleep(Duration::from_micros(100));
    }
}

#[derive(Clone, Copy, PartialEq)]
enum End {
    /// By a damaged tail, and the subscriber reads on after some heartbeats.
    DamagedTail,
    /// By a tail whose term id is right and whose offset went back, below what was sent.
    TailWentBack,
    /// By a damaged tail, and the subscriber reads on as soon as the driver found it.
    DamagedTailReadAtOnce,
    /// By a damaged tail, and the subscriber reads on once the publisher's driver has
    /// let the publication go: what was not sent by then never comes.
    DamagedTailReadTooLate,
    /// By a close that comes before the driver has looked at the damaged tail, or just
    /// after: either way the driver closes the publication once.
    DamagedTailThenClose,
    /// By a close, the tail sound.
    Close,
}

/// How a subscriber was told of the end of its stream.
#[derive(Debug, PartialEq)]
struct Told {
    faults: Vec<Fault>,
    read: u64,
    /// Whether the recording of the publication, if there was one, holds every message.
    recorded_whole: Option<bool>,
}

/// The one fault of a stream whose end its publisher's driver did not know, where the
/// subscriber read `read` messages.
fn end_not_seen(faults: &[Fault], read: u64) {
    assert!(
        matches!(
            faults,
            [Fault::Image { position, reason: Fault::END_NOT_SEEN, .. }]
                if *position == read as i64 * FRAME
        ),
        "read {read}: {faults:?}"
    );
}

/// A publisher that is ahead of its held-back sender when its stream ends, over UDP to
/// another driver. Returns what the subscriber was told and what it read. `keys` are
/// the channel's beside its endpoint; with `record` the publication is recorded.
fn over_udp(test: &str, end: End, keys: &str, record: bool) -> Told {
    let (here, there) = (
        TestDir::new(&format!("{test}-sends")),
        TestDir::new(&format!("{test}-receives")),
    );
    let (sends, receives) = (here.driver(), there.driver());
    let endpoint = format!("cavalry:udp?endpoint=127.0.0.1:{}", ports::free_port());
    let channel = format!("{endpoint}{keys}");
    let mut reader = Cavalry::connect_to(there.path()).expect("connects");
    let mut subscription = reader.add_subscription(&endpoint, 1).expect("adds");
    let mut writer = Cavalry::connect_to(here.path()).expect("connects");
    let mut publication = writer.add_exclusive_publication(&channel, 1).expect("adds");
    let recording = record.then(|| writer.start_recording(&channel, 1).expect("records"));
    wait("the image joins", || {
        subscription.poll(|_, _| {}, 0).expect("no image has gone");
        subscription.image_count() == 1
    });
    // The subscriber reads nothing, so the sender stops at the receiver's window.
    publish_all(&mut publication);
    let all = MESSAGES as i64 * FRAME;
    wait("the driver sees every message", || {
        named(here.path(), "publication.position") == all
    });
    std::thread::sleep(Duration::from_millis(500));
    let sent = named(here.path(), "sender.position");
    assert!(
        0 < sent && sent < all,
        "the sender is held back: {sent} of {all}"
    );
    match end {
        End::Close => {}
        End::TailWentBack => change_the_tail(here.path(), |tail| tail & !0xffff_ffff | 4096),
        _ => damage_the_tail(here.path()),
    }
    let mut publication = Some(publication);
    if matches!(end, End::Close | End::DamagedTailThenClose) {
        let closed = publication.take().expect("open").close();
        assert!(closed.is_ok() || end != End::Close, "{closed:?}");
    }
    if end != End::Close {
        wait("the driver finds the tail", || {
            named(here.path(), "log_buffer.rejected_tail") > 0
        });
    }
    match end {
        End::DamagedTailReadAtOnce => {}
        End::DamagedTailReadTooLate => wait("the publisher's driver lets it go", || {
            std::fs::read_dir(here.path().join("publications")).map_or(0, Iterator::count) == 0
        }),
        // Several heartbeats, before the subscriber reads on.
        _ => std::thread::sleep(Duration::from_secs(1)),
    }
    let (faults, got) = until_gone(&mut subscription);
    eprintln!(
        "{test}: read {} of {MESSAGES}, faults {faults:?}",
        got.len()
    );
    assert!(
        got.iter().copied().eq(0..got.len() as u64),
        "what was read is in order, with no gap"
    );
    // The counters of both hosts tell this end from a whole stream's, and `doctor`
    // explains it on both.
    let damaged = end != End::Close;
    assert_eq!(
        [
            named(here.path(), "log_buffer.rejected_tail"),
            named(there.path(), "image.timed_out"),
            named(there.path(), "image.ended"),
        ],
        if damaged { [1, 1, 0] } else { [0, 0, 1] },
        "the damage counted once, and the image as timed out or as ended"
    );
    for (dir, check, part) in [
        (here.path(), "log_buffer.rejected_tail", "end-not-seen"),
        (there.path(), "image.timed_out", "log_buffer.rejected_tail"),
    ] {
        let report = cavalry_control::doctor::examine(dir);
        let found = report
            .findings
            .iter()
            .any(|finding| finding.check == check && finding.message.contains(part));
        assert_eq!(found, damaged, "{check}: {report}");
    }
    let recorded_whole = recording.map(|recording| {
        wait("the recording stops", || {
            recording.stop_position().is_some()
        });
        recording.stop_position() == Some(all)
    });
    drop((subscription, reader, publication, writer));
    sends.close().expect("closes");
    receives.close().expect("closes");
    Told {
        faults,
        read: got.len() as u64,
        recorded_whole,
    }
}

/// What was committed before the damage still reaches a subscriber that reads on within
/// the linger, and it is told that the end was not seen.
#[test]
fn over_udp_a_stream_cut_by_a_damaged_tail_is_told_to_the_subscriber() {
    let told = over_udp("damaged", End::DamagedTail, "", false);
    assert_eq!(told.read, MESSAGES);
    end_not_seen(&told.faults, told.read);
}

/// A tail that says less than what was sent: taken for the end, it would end the stream
/// where the sender stands.
#[test]
fn over_udp_a_tail_that_went_back_is_no_end() {
    let told = over_udp("went-back", End::TailWentBack, "", false);
    assert_eq!(told.read, MESSAGES);
    end_not_seen(&told.faults, told.read);
}

#[test]
fn over_udp_it_is_told_to_a_subscriber_that_reads_on_at_once() {
    let told = over_udp("at-once", End::DamagedTailReadAtOnce, "", false);
    assert_eq!(told.read, MESSAGES);
    end_not_seen(&told.faults, told.read);
}

/// A subscriber that reads on after the linger has lost messages, and is told so.
#[test]
fn over_udp_it_is_told_to_a_subscriber_that_lost_messages_by_it() {
    let told = over_udp("too-late", End::DamagedTailReadTooLate, "", false);
    assert!(0 < told.read && told.read < MESSAGES, "{}", told.read);
    end_not_seen(&told.faults, told.read);
}

/// The publisher closes with the tail damaged: the second place where the driver finds
/// it, counted once whichever comes first.
#[test]
fn over_udp_a_close_over_a_damaged_tail_is_told_as_the_damage_is() {
    let told = over_udp("then-close", End::DamagedTailThenClose, "", false);
    assert_eq!(told.read, MESSAGES);
    end_not_seen(&told.faults, told.read);
}

/// A recorded publication: the recording stops with every committed message in it, and
/// the subscriber is told as without one, also where the recording alone connects it.
#[test]
fn over_udp_a_recorded_publication_keeps_what_was_committed() {
    for (test, keys) in [("recorded", ""), ("recorded-ssc", "|ssc=true")] {
        let told = over_udp(test, End::DamagedTail, keys, true);
        assert_eq!((told.read, told.recorded_whole), (MESSAGES, Some(true)));
        end_not_seen(&told.faults, told.read);
    }
}

/// Two destinations on a host each, one that reads on at once and one that never reads in
/// time: each is told, and neither takes the stream as whole. Each has a driver of its
/// own, since `fc=min` tells receivers apart by their driver.
#[test]
fn over_udp_every_destination_is_told() {
    let here = TestDir::new("fan-out-sends");
    let there = [1, 2].map(|host| TestDir::new(&format!("fan-out-receives-{host}")));
    let (sends, receives) = (here.driver(), there.each_ref().map(TestDir::driver));
    let mut readers = there
        .each_ref()
        .map(|dir| Cavalry::connect_to(dir.path()).expect("connects"));
    let endpoints =
        [(); 2].map(|()| format!("cavalry:udp?endpoint=127.0.0.1:{}", ports::free_port()));
    let mut subscriptions = [0, 1].map(|host| {
        readers[host]
            .add_subscription(&endpoints[host], 1)
            .expect("adds")
    });
    let mut writer = Cavalry::connect_to(here.path()).expect("connects");
    let control = format!(
        "cavalry:udp?control=127.0.0.1:{}|control-mode=manual|fc=min",
        ports::free_port()
    );
    let mut publication = writer.add_exclusive_publication(&control, 1).expect("adds");
    for channel in &endpoints {
        writer
            .add_destination(publication.registration_id(), channel)
            .expect("adds the destination");
    }
    wait("both images join", || {
        subscriptions.iter_mut().all(|subscription| {
            subscription.poll(|_, _| {}, 0).expect("no image has gone");
            subscription.image_count() == 1
        })
    });
    publish_all(&mut publication);
    damage_the_tail(here.path());
    // The first reads on at once, the second once the publication has gone. Both are
    // polled to the end together: an image that nobody polls goes unread.
    let mut told = [(); 2].map(|()| (Vec::new(), Vec::new()));
    let deadline = Instant::now() + Duration::from_secs(40);
    while subscriptions.iter().any(|s| s.image_count() > 0) {
        assert!(Instant::now() < deadline, "the images stay");
        let gone =
            std::fs::read_dir(here.path().join("publications")).map_or(0, Iterator::count) == 0;
        for (index, subscription) in subscriptions.iter_mut().enumerate() {
            let (faults, got) = &mut told[index];
            if index == 1 && !gone {
                continue;
            }
            if let Err(fault) = subscription.poll(
                |body, _| got.push(u64::from_le_bytes(body.try_into().expect("8 bytes"))),
                64,
            ) {
                faults.push(fault);
            }
        }
        std::thread::sleep(Duration::from_micros(100));
    }
    for (index, (faults, got)) in told.iter().enumerate() {
        let read = got.len() as u64;
        // `fc=min` holds the sender a window past the second, so neither has them all.
        assert!(
            0 < read && read < MESSAGES,
            "destination {index}: {read}, {faults:?}"
        );
        assert!(got.iter().copied().eq(0..read), "destination {index}");
        end_not_seen(faults, read);
    }
    assert_eq!(named(here.path(), "log_buffer.rejected_tail"), 1);
    for dir in &there {
        assert_eq!(
            [
                named(dir.path(), "image.timed_out"),
                named(dir.path(), "image.ended"),
            ],
            [1, 0]
        );
    }
    drop((subscriptions, readers, publication, writer));
    sends.close().expect("closes");
    for driver in receives {
        driver.close().expect("closes");
    }
}

#[test]
fn control_over_udp_a_close_from_the_same_state_brings_every_message() {
    let told = over_udp("closed", End::Close, "", false);
    assert_eq!((told.faults, told.read), (vec![], MESSAGES));
}

/// On one host a subscriber that has read every message is told too: what it cannot see
/// is whether there was more behind a frame that was claimed and never committed.
#[test]
fn on_one_host_a_subscriber_at_the_last_message_is_told_that_it_saw_no_end() {
    let dir = TestDir::new("one-host-read");
    let driver = dir.driver();
    let mut client = Cavalry::connect_to(dir.path()).expect("connects");
    let mut subscription = client.add_subscription("cavalry:ipc", 1).expect("adds");
    let mut publication = client
        .add_exclusive_publication("cavalry:ipc", 1)
        .expect("adds");
    let recording = client.start_recording("cavalry:ipc", 1).expect("records");
    wait("the image joins", || {
        subscription.poll(|_, _| {}, 0).expect("no image has gone");
        subscription.image_count() == 1
    });
    publish_all(&mut publication);
    let mut read = 0;
    wait("everything is read", || {
        read += subscription.poll(|_, _| {}, 64).expect("no image has gone") as u64;
        read == MESSAGES
    });
    damage_the_tail(dir.path());
    let (faults, got) = until_gone(&mut subscription);
    assert_eq!(got, Vec::<u64>::new());
    end_not_seen(&faults, MESSAGES);
    wait("the recording stops", || {
        recording.stop_position().is_some()
    });
    assert_eq!(recording.stop_position(), Some(MESSAGES as i64 * FRAME));
    assert_eq!(named(dir.path(), "log_buffer.rejected_tail"), 1);
    drop((subscription, recording, publication, client));
    driver.close().expect("closes");
}

#[test]
fn control_on_one_host_the_same_damage_is_a_fault() {
    let dir = TestDir::new("one-host");
    let driver = dir.driver();
    let mut client = Cavalry::connect_to(dir.path()).expect("connects");
    let mut subscription = client.add_subscription("cavalry:ipc", 1).expect("adds");
    let mut publication = client
        .add_exclusive_publication("cavalry:ipc", 1)
        .expect("adds");
    wait("the image joins", || {
        subscription.poll(|_, _| {}, 0).expect("no image has gone");
        subscription.image_count() == 1
    });
    publish_all(&mut publication);
    damage_the_tail(dir.path());
    wait("the driver finds the tail", || {
        named(dir.path(), "log_buffer.rejected_tail") > 0
    });
    // The driver withdraws the image, the linger after the close.
    wait("the log goes", || {
        std::fs::read_dir(dir.path().join("publications")).map_or(0, Iterator::count) == 0
    });
    std::thread::sleep(Duration::from_secs(1));
    let (faults, got) = until_gone(&mut subscription);
    assert!(
        matches!(
            faults[..],
            [Fault::Image {
                position: 0,
                reason: Fault::UNREAD,
                ..
            }]
        ) && got.is_empty(),
        "{faults:?}, read {}",
        got.len()
    );
    assert_eq!(named(dir.path(), "log_buffer.rejected_tail"), 1);
    drop((subscription, client));
    driver.close().expect("closes");
}

/// A control frame that a sender cannot read, and one for a session it does not have:
/// which counter of the sending driver moves for each, and that no other does.
#[test]
fn a_sender_counts_each_control_frame_it_rejects() {
    let dir = TestDir::new("rejects");
    let driver = dir.driver();
    // The receiving side is a socket of this test's.
    let port = ports::free_port();
    let peer = UdpSocket::bind(("127.0.0.1", port)).expect("binds");
    peer.set_read_timeout(Some(Duration::from_secs(10)))
        .expect("a timeout");
    let mut client = Cavalry::connect_to(dir.path()).expect("connects");
    let publication = client
        .add_exclusive_publication(&format!("cavalry:udp?endpoint=127.0.0.1:{port}"), 1)
        .expect("adds");
    let mut frame = [0; 2048];
    let (_, sender) = peer.recv_from(&mut frame).expect("a setup frame arrives");
    let status = |session_id: i32| {
        let message = StatusMessage {
            flags: 0,
            session_id,
            stream_id: 1,
            consumption_term_id: 0,
            consumption_term_offset: 0,
            receiver_window_length: 131_072,
            receiver_id: 923,
            group_tag: None,
        };
        message.to_bytes()[..message.frame_length()].to_vec()
    };
    let mut version = status(publication.session_id());
    version[4] = 99;
    let another = status(publication.session_id().wrapping_add(1));
    // The positive control: of this session, at a position far outside the window.
    let known = status(publication.session_id());
    for (name, datagram, counter) in [
        ("too short", vec![1, 2, 3], "sender.dropped_frames"),
        ("another version", version, "sender.dropped_frames"),
        ("another session", another, "sender.dropped_unknown"),
        (
            "control: this session",
            known,
            "sender.status_messages_rejected",
        ),
    ] {
        let rejections = || {
            [
                "sender.dropped_frames",
                "sender.dropped_unknown",
                "sender.status_messages_rejected",
            ]
            .map(|counter| (counter, named(dir.path(), counter)))
        };
        let expected = rejections()
            .map(|(other, value)| (other, if other == counter { value + 50 } else { value }));
        for _ in 0..50 {
            peer.send_to(&datagram, sender).expect("sends");
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        while rejections() != expected && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(rejections(), expected, "{name}, 50 sent");
    }
    drop((publication, client));
    driver.close().expect("closes");
}
