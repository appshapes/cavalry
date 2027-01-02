//! A subscriber's process that was stopped for longer than the client liveness timeout
//! must not hand its program a message of a later term as the next one (work item 917;
//! CLAUDE.md, invariant 1; `spec/log-buffer.md`, "A reader the driver no longer counts";
//! ADR 0232).
//!
//! The driver holds a publisher back for a subscriber that stands still, until it times
//! the subscriber's client out. Then it counts that reader no more, cleans its term, and
//! the publisher goes on round the log's three partitions. A process that is continued
//! polls before its conductor has read `client timeout`.
//!
//! The scene is the same each time. Child processes read every message and are stopped
//! with `SIGSTOP`: some stand between two polls, and one inside its handler. Once the
//! driver has timed all of them out, a second reader takes the stream exactly three terms
//! on and stops there, and the publisher fills its window behind that. All messages have
//! one size. So the next frame at a stopped child's offset is whole, committed and three
//! terms later, and the driver does not clean it, because the second reader stands at it.
//! Then the children are continued. What is left to chance is which of a child's two
//! threads runs first: a child may also find its client closed, and was then told so.
//!
//! No test of this program chooses a port, for the reason `tests/stray_store.rs` gives.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use cavalry_client::{Action, Cavalry, Fault, Offer, Publication};
use cavalry_driver::Driver;
use cavalry_shm::counters::generated::{CLIENT_REJECTED_FRAMES, CLIENT_TIMED_OUT};

/// What a child is started with: the driver's directory and how it reads.
const CHILD_DIR: &str = "CAVALRY_STOPPED_READER_DIR";
const CHILD_READS: &str = "CAVALRY_STOPPED_READER_READS";
/// The file whose appearance lets the child that stands in its handler go on.
const GO_ON: &str = "go-on";
const CHANNEL: &str = "cavalry:ipc";
const STREAM: i32 = 5063;
/// The message in whose handler the child `held` stands still.
const HELD_AT: u64 = 100;
/// The children: how each reads.
const CHILDREN: [&str; 7] = [
    "poll",
    "bounded",
    "controlled",
    "poll",
    "bounded",
    "controlled",
    "held",
];

/// A directory of its own, removed when the guard drops.
struct TestDir(PathBuf);

impl TestDir {
    fn new(test: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "cavalry-client-stopped-{}-{test}",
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

/// A child, continued and ended when the guard drops, so that a test that fails leaves
/// no stopped process behind.
struct Child {
    process: std::process::Child,
    said: BufReader<ChildStdout>,
    reads: &'static str,
}

impl Child {
    fn start(dir: &Path, reads: &'static str) -> Self {
        let mut process = Command::new(std::env::current_exe().expect("this program's path"))
            .args([
                "a_reader_checks_every_number",
                "--exact",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD_DIR, dir)
            .env(CHILD_READS, reads)
            .stdout(Stdio::piped())
            .spawn()
            .expect("the child starts");
        let said = BufReader::new(process.stdout.take().expect("the child's output"));
        Child {
            process,
            said,
            reads,
        }
    }

    /// The child's next line that begins with `reader: `, without that.
    fn says(&mut self) -> String {
        loop {
            let mut line = String::new();
            let read = self
                .said
                .read_line(&mut line)
                .expect("a line of the child's");
            assert!(read > 0, "the child that reads by {} ended", self.reads);
            // The test harness writes the test's name before the test's own first line.
            if let Some((_, said)) = line.split_once("reader: ") {
                return said.trim_end().to_owned();
            }
        }
    }

    fn signal(&self, name: &str) {
        let status = Command::new("kill")
            .arg(format!("-{name}"))
            .arg(self.process.id().to_string())
            .status()
            .expect("kill runs");
        assert!(status.success(), "kill -{name}");
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        // Only a child that has not ended yet: its id may be another process's after.
        if let Ok(None) = self.process.try_wait() {
            self.signal("CONT");
            let _ = self.process.kill();
            let _ = self.process.wait();
        }
    }
}

fn wait(what: &str, within: Duration, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + within;
    while !done() {
        assert!(Instant::now() < deadline, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Offers the message numbered `number`, 1,000 bytes, and says whether it was taken.
fn offer(publication: &mut Publication, number: u64) -> bool {
    let mut body = [7u8; 1000];
    body[..8].copy_from_slice(&number.to_le_bytes());
    match publication.offer(&body) {
        Ok(_) => true,
        Err(Offer::NotConnected | Offer::BackPressured | Offer::AdminAction) => false,
        Err(other) => panic!("{other}"),
    }
}

#[test]
fn a_reader_that_was_stopped_is_given_no_message_of_a_later_term() {
    let dir = TestDir::new("scene");
    let driver = Driver::start(dir.path(), dir.path().join("log")).expect("the driver starts");
    let mut client = Cavalry::connect_to(dir.path()).expect("connects");
    let mut publication = client
        .add_publication(CHANNEL, STREAM)
        .expect("the publication");
    let mut second = client
        .add_subscription(CHANNEL, STREAM)
        .expect("the second reader");
    wait("the second reader's image", Duration::from_secs(10), || {
        second.poll(|_, _| {}, 0).expect("polls");
        second.image_count() == 1
    });
    let session = second.images()[0].session_id();
    let term = i64::from(second.images()[0].positions().term_length());
    let mut children: Vec<Child> = CHILDREN
        .iter()
        .map(|reads| Child::start(dir.path(), reads))
        .collect();
    for child in &mut children {
        assert_eq!(child.says(), "ready");
    }

    // The children read up to a place inside the first term. The one that is held
    // stands in the handler of the last message.
    let mut next = 0u64;
    while next <= HELD_AT {
        if offer(&mut publication, next) {
            next += 1;
        }
        second.poll(|_, _| {}, 64).expect("polls");
    }
    for child in &mut children {
        assert_eq!(child.says(), format!("read {HELD_AT}"), "{}", child.reads);
    }
    let stopped_at = publication.position().expect("open");
    for child in &children {
        child.signal("STOP");
    }

    // The driver holds the publisher for them, and then times each of them out.
    let timed_out = |client: &Cavalry| {
        client
            .counters()
            .read(CLIENT_TIMED_OUT.record())
            .expect("client.timed_out")
    };
    wait(
        "the driver times every stopped client out",
        Duration::from_secs(30),
        || {
            second.poll(|_, _| {}, 64).expect("polls");
            timed_out(&client) == i64::try_from(CHILDREN.len()).expect("a count")
        },
    );

    // Three terms on, and no further: the second reader stands at the offset at which
    // the children stand, and the publisher fills its window from there.
    let behind = 3 * term + stopped_at - 1_056;
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut refused = 0;
    while refused < 1_000 {
        assert!(Instant::now() < deadline, "timed out: the stream goes on");
        if offer(&mut publication, next) {
            next += 1;
            refused = 0;
        } else if second
            .bounded_poll(session, |_, _| {}, behind, 64)
            .expect("polls")
            == 0
            && second.images()[0].position() == behind
        {
            refused += 1;
            std::thread::sleep(Duration::from_micros(100));
        }
    }
    assert!(
        publication.position().expect("open") > behind + term / 4,
        "a window behind it"
    );

    std::fs::write(dir.path().join(GO_ON), "").expect("the file is written");
    for child in &children {
        child.signal("CONT");
    }
    for child in &mut children {
        let said = child.says();
        println!(
            "a child that reads by {} was continued: {said}",
            child.reads
        );
        let right: &[&str] = match child.reads {
            // The poll it was stopped in says that what it delivered is in doubt.
            "held" => &["fault overwritten"],
            _ => &["fault term", "closed"],
        };
        assert!(right.contains(&said.as_str()), "{}: {said}", child.reads);
        let status = child.process.wait().expect("the child ends");
        assert!(status.success(), "{}: {status}", child.reads);
    }

    drop(publication);
    drop(second);
    client.close().expect("closes");
    driver.close().expect("the driver closes");
}

/// A client that the driver still counts adds a counter of its own at the first frame one
/// of its subscriptions rejects, and not before; the count goes up with each, and the
/// poll names the check that failed. Here the test damages a frame in each of two logs:
/// the term id of one, the version of the other (`spec/log-buffer.md`, "Counters").
#[test]
fn a_live_client_counts_the_frames_its_subscriptions_reject() {
    use std::os::unix::fs::FileExt;

    let dir = TestDir::new("counted");
    let driver = Driver::start(dir.path(), dir.path().join("log")).expect("the driver starts");
    let mut publisher = Cavalry::connect_to(dir.path()).expect("connects");
    let mut client = Cavalry::connect_to(dir.path()).expect("connects");
    let id = client.client_id();
    let counted = |client: &Cavalry| {
        let counters = client.counters();
        (0..counters.capacity()).find_map(|record| {
            let fields = counters.record(record).ok().flatten()?;
            (fields.type_id() == CLIENT_REJECTED_FRAMES.0 && fields.key()[..8] == id.to_le_bytes())
                .then(|| counters.read(record).expect("its value"))
        })
    };
    let logs = || -> Vec<PathBuf> {
        // The driver makes the directory with its first log.
        std::fs::read_dir(dir.path().join("publications"))
            .into_iter()
            .flatten()
            .map(|entry| entry.expect("an entry").path())
            .collect()
    };
    for (damaged, (offset, reason)) in [(20u64, "term"), (4, "version")].into_iter().enumerate() {
        let damaged = i64::try_from(damaged).expect("a count");
        assert_eq!(counted(&publisher), (damaged > 0).then_some(damaged));
        let stream = STREAM + 1 + i32::try_from(damaged).expect("a stream");
        let mut subscription = client
            .add_subscription(CHANNEL, stream)
            .expect("the subscription");
        let before = logs();
        let mut publication = publisher
            .add_publication(CHANNEL, stream)
            .expect("the publication");
        let log = logs()
            .into_iter()
            .find(|path| !before.contains(path))
            .expect("the publication's log");
        wait("the image", Duration::from_secs(10), || {
            subscription.poll(|_, _| {}, 0).expect("polls");
            subscription.image_count() == 1
        });
        wait("the message", Duration::from_secs(10), || {
            offer(&mut publication, 1)
        });
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(log)
            .expect("the log opens");
        // The term id's byte has any value, by the clock: a fixed one would be no damage
        // in one run of 256.
        let mut byte = [0];
        file.read_exact_at(&mut byte, offset).expect("one byte");
        file.write_all_at(&[!byte[0]], offset).expect("one byte");

        let fault = subscription
            .poll(|body, _| panic!("given {body:?}"), 1)
            .expect_err("the frame is rejected");
        assert!(
            matches!(fault, Fault::Image { reason: found, position: 0, .. } if found == reason),
            "{fault:?}"
        );
        assert_eq!(subscription.image_count(), 0, "the image is out");
        wait("the count", Duration::from_secs(10), || {
            counted(&publisher) == Some(damaged + 1)
        });
    }
    client.close().expect("closes");
    wait(
        "the driver frees the counter",
        Duration::from_secs(10),
        || counted(&publisher).is_none(),
    );
    publisher.close().expect("closes");
    driver.close().expect("the driver closes");
}

/// Evidence only, for work item 917: of 2,000 logs, each with one frame whose term id has
/// another low byte than it was written with, a reader hands over none.
#[test]
fn no_frame_with_a_damaged_term_id_is_handed_over() {
    use std::os::unix::fs::FileExt;

    const LOGS: u32 = 2_000;
    let dir = TestDir::new("term-ids");
    let driver = Driver::start(dir.path(), dir.path().join("log")).expect("the driver starts");
    let mut publisher = Cavalry::connect_to(dir.path()).expect("connects");
    let mut client = Cavalry::connect_to(dir.path()).expect("connects");
    let (mut was, mut wrote) = ([0u32; 256], [0u32; 256]);
    let (mut rejected, mut handed_over, mut other) = (0, 0, 0);
    for n in 0..LOGS {
        // The first term id is the driver's clock shifted right by 16, so its low byte goes
        // round in 16.8 ms. These waits lie over the whole of that round.
        std::thread::sleep(Duration::from_micros(u64::from(n) * 10_369 % 16_777));
        let stream = 20_000 + i32::try_from(n).expect("a stream");
        let mut subscription = client
            .add_subscription(CHANNEL, stream)
            .expect("the subscription");
        let mut publication = publisher
            .add_publication(CHANNEL, stream)
            .expect("the publication");
        let log = dir
            .path()
            .join("publications")
            .join(format!("{}.logbuffer", publication.registration_id()));
        wait("the image", Duration::from_secs(10), || {
            subscription.poll(|_, _| {}, 0).expect("polls");
            subscription.image_count() == 1
        });
        wait("the message", Duration::from_secs(10), || {
            offer(&mut publication, 1)
        });
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(log)
            .expect("the log opens");
        let mut byte = [0];
        file.read_exact_at(&mut byte, 20).expect("one byte");
        let damage = byte[0].wrapping_add(u8::try_from(n % 255).expect("a byte") + 1);
        assert_ne!(damage, byte[0]);
        file.write_all_at(&[damage], 20).expect("one byte");
        was[usize::from(byte[0])] += 1;
        wrote[usize::from(damage)] += 1;
        let mut given = 0;
        match subscription.poll(|_, _| given += 1, 1) {
            Err(Fault::Image {
                reason: "term",
                position: 0,
                ..
            }) if given == 0 => rejected += 1,
            found if given > 0 => {
                handed_over += 1;
                println!(
                    "HANDED OVER: log {n}, byte {} to {damage}: {found:?}",
                    byte[0]
                );
            }
            found => {
                other += 1;
                println!(
                    "ANOTHER ANSWER: log {n}, byte {} to {damage}: {found:?}",
                    byte[0]
                );
            }
        }
    }
    let met = was.iter().filter(|&&count| count > 0).count();
    println!(
        "{LOGS} logs: {rejected} rejected with the reason term, {handed_over} handed over, {other} another answer"
    );
    println!("the byte was 0x55 before in {} of them", was[0x55]);
    println!(
        "values the byte had: {met} of 256, each {} to {} times; values written: {} of 256",
        was.iter().min().expect("256"),
        was.iter().max().expect("256"),
        wrote.iter().filter(|&&count| count > 0).count()
    );
    println!("how often the byte was 0, 1, and so on: {was:?}");
    assert_eq!((rejected, handed_over, other), (LOGS, 0, 0));
    client.close().expect("closes");
    publisher.close().expect("closes");
    driver.close().expect("the driver closes");
}

/// The child: it reads every message, checks that each number follows the last, and
/// says what ended its reading.
#[test]
#[ignore = "a child process of the test above"]
fn a_reader_checks_every_number() {
    let Some(dir) = std::env::var_os(CHILD_DIR).map(PathBuf::from) else {
        return;
    };
    let reads = std::env::var(CHILD_READS).expect("how to read");
    let say = |line: String| {
        let mut out = std::io::stdout().lock();
        writeln!(out, "reader: {line}").expect("the line is written");
        out.flush().expect("the line is written");
    };
    let mut client = Cavalry::connect_to(&dir).expect("the child connects");
    let mut subscription = client
        .add_subscription(CHANNEL, STREAM)
        .expect("the child's subscription");
    wait("the child's image", Duration::from_secs(10), || {
        subscription.poll(|_, _| {}, 0).expect("polls");
        subscription.image_count() == 1
    });
    let session = subscription.images()[0].session_id();
    say("ready".to_owned());

    let mut expected = 0u64;
    let mut wrong = None;
    let ended = loop {
        let mut take = |body: &[u8]| {
            let number = u64::from_le_bytes(body[..8].try_into().expect("a number"));
            if number != expected && wrong.is_none() {
                wrong = Some(format!("given {number} where {expected} was next"));
            }
            expected = number + 1;
            if number == HELD_AT && reads == "held" {
                say(format!("read {number}"));
                while !dir.join(GO_ON).exists() {
                    std::hint::spin_loop();
                }
            }
        };
        let before = subscription
            .images()
            .first()
            .map(cavalry_client::Image::position);
        let polled = match reads.as_str() {
            "bounded" => subscription.bounded_poll(session, |body, _| take(body), i64::MAX, 8),
            "controlled" => subscription.controlled_poll(
                |body, _| {
                    take(body);
                    Action::Continue
                },
                8,
            ),
            _ => subscription.poll(|body, _| take(body), 8),
        };
        if let Some(wrong) = wrong {
            break wrong;
        }
        match polled {
            // Its position is stored, so it stands between two polls from here.
            Ok(1..) if expected == HELD_AT + 1 => say(format!("read {HELD_AT}")),
            Ok(_) => {}
            Err(Fault::Image {
                reason, position, ..
            }) => {
                assert_eq!(Some(position), before, "the position the read began at");
                break format!("fault {reason}");
            }
            Err(Fault::Closed) => break "closed".to_owned(),
            Err(other) => panic!("{other}"),
        }
    };
    say(ended);
    let _ = client.close();
}
