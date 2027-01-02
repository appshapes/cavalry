//! A publisher that stands between claim and commit while the stream's subscriber is
//! replaced keeps the place that it claimed: the driver does not clean it, and no later
//! message is written there (`spec/log-buffer.md`, "The driver", "Cleaning"; ADR 0237;
//! work item 925; CLAUDE.md, invariant 1).
//!
//! A subscriber joins at the producer position, which is past a claim that is open. When
//! it is the only one left, every position that the driver counts is past the claim. The
//! claim is held here by a program that does not commit, for less than the unblock
//! timeout of 15 s: nothing is stopped, and nothing is unblocked.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use cavalry_client::{Cavalry, Offer, Publication, Subscription};
use cavalry_driver::Driver;
use cavalry_shm::counters::generated::PUBLICATION_UNBLOCKED;

const CHANNEL: &str = "cavalry:ipc";
const STREAM: i32 = 925;
const TERM: i64 = 64 * 1024 * 1024;
/// What Y offers, all of one byte, in frames of 1,024 bytes.
const BODY: [u8; 992] = [0x5A; 992];

struct TestDir(PathBuf);

impl TestDir {
    fn new(test: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("cavalry-open-claim-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        TestDir(path)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "not within 10 s: {what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn join(client: &mut Cavalry) -> Subscription {
    let mut subscription = client.add_subscription(CHANNEL, STREAM).expect("added");
    wait("the image", || {
        subscription.poll(|_, _| {}, 0).expect("polls");
        subscription.image_count() == 1
    });
    subscription
}

fn stands_at(subscription: &Subscription) -> i64 {
    subscription.images()[0].position()
}

/// The position after the offer, or the refusal.
fn offer(publication: &mut Publication, body: &[u8]) -> Result<i64, Offer> {
    match publication.offer(body) {
        Err(Offer::MaxPositionExceeded | Offer::Closed | Offer::TooLong { .. }) => {
            panic!("the stream ended")
        }
        taken_or_refused => taken_or_refused,
    }
}

/// How the subscriber that stood at the claim is replaced.
#[derive(Clone, Copy, PartialEq)]
enum Change {
    /// It stays.
    None,
    /// It leaves, and then the next one joins.
    Replaced,
    /// The next one joins, and then it leaves: a rolling restart.
    Rolling,
}

/// P holds a claim of 96 bytes at 64, or none, over `change`. Then Y offers until it has
/// been refused for a second, or until its message takes P's place three terms on, and P
/// commits. Returns how far Y came, and every message, of those read from the change to
/// the middle of the fourth term, that was not as Y offered it.
fn scene(test: &str, held: bool, change: Change) -> (i64, Vec<Vec<u8>>) {
    let dir = TestDir::new(test);
    let driver = Driver::start(&dir.0, dir.0.join("log")).expect("the driver starts");
    let connect = || Cavalry::connect_to(&dir.0).expect("connects");
    let (mut p_client, mut y_client, mut reading) = (connect(), connect(), connect());
    let mut p = p_client.add_publication(CHANNEL, STREAM).expect("added");
    let mut y = y_client.add_publication(CHANNEL, STREAM).expect("added");
    let mut first = join(&mut reading);
    wait("the first message", || offer(&mut y, &[1; 8]).is_ok());
    wait("it is read", || {
        first.poll(|_, _| {}, 1).expect("polls") == 1
    });
    let mut claim = held.then(|| p.try_claim(64).expect("P claims"));
    let after_claim = claim.as_ref().map_or(64, |claim| {
        assert_eq!(claim.position_after(), 160, "P's place is 64 to 160");
        160
    });

    let mut reader = match change {
        Change::None => first,
        Change::Replaced => {
            first.close().expect("closes");
            wait("not connected", || !y.is_connected());
            join(&mut reading)
        }
        Change::Rolling => {
            let next = join(&mut reading);
            assert_eq!(stands_at(&first), 64, "the first stands at the claim");
            first.close().expect("closes");
            next
        }
    };
    if change != Change::None {
        assert_eq!(stands_at(&reader), after_claim, "it joined past the claim");
    }

    let unblocked = || {
        reading
            .counters()
            .read(PUBLICATION_UNBLOCKED.record())
            .expect("publication.unblocked")
    };
    let mut wrong: Vec<Vec<u8>> = Vec::new();
    let mut read = |reader: &mut Subscription| {
        reader
            .poll(
                |body, _| {
                    if body != BODY {
                        wrong.push(body.to_vec());
                    }
                },
                64,
            )
            .expect("polls")
    };
    // Y's message after this position takes the place of P's claim.
    let round = 3 * TERM;
    let (mut came, mut refused_since) = (0, None);
    loop {
        let taken = offer(&mut y, &BODY);
        if let Ok(position) = taken {
            came = position;
            if came > round {
                // Not read before P commits.
                break;
            }
        }
        if read(&mut reader) > 0 || taken.is_ok() {
            refused_since = None;
        } else if refused_since.get_or_insert_with(Instant::now).elapsed() >= Duration::from_secs(1)
        {
            break;
        }
    }
    if let Some(mut claim) = claim.take() {
        claim.body().fill(0xEE);
        assert_eq!(claim.commit(), 160);
    }
    // The stream goes on past the place, and nobody was unblocked.
    let (mut last, mut begin) = (came, Instant::now());
    while last <= round + TERM / 2 || stands_at(&reader) < last {
        let taken = if last <= round + TERM / 2 {
            offer(&mut y, &BODY).ok()
        } else {
            None
        };
        last = taken.unwrap_or(last);
        if read(&mut reader) > 0 || taken.is_some() {
            begin = Instant::now();
        }
        assert!(
            begin.elapsed() < Duration::from_secs(10),
            "the stream stands at {last}, and its reader at {}",
            stands_at(&reader)
        );
    }
    assert_eq!(unblocked(), 0);
    drop((reader, y));
    driver.close().expect("closes");
    (came, wrong)
}

#[test]
fn a_claim_that_the_subscriber_stands_at_holds_the_stream() {
    let (came, wrong) = scene("stays", true, Change::None);
    assert!(came < TERM, "Y came to {came}");
    assert_eq!(wrong, [vec![0xEE; 64]], "P's own message, once");
}

#[test]
fn a_subscriber_replaced_with_no_claim_open_holds_nothing() {
    let (came, wrong) = scene("no-claim", false, Change::Replaced);
    assert!(came > 3 * TERM, "Y came to {came}");
    assert_eq!(wrong, Vec::<Vec<u8>>::new());
}

#[test]
fn a_claim_is_its_publishers_when_the_only_subscriber_is_replaced() {
    let (came, wrong) = scene("replaced", true, Change::Replaced);
    assert_eq!(wrong, Vec::<Vec<u8>>::new(), "Y came to {came}");
    assert!(came < TERM, "Y came to {came}");
}

#[test]
fn a_claim_is_its_publishers_over_a_rolling_restart() {
    let (came, wrong) = scene("rolling", true, Change::Rolling);
    assert_eq!(wrong, Vec::<Vec<u8>>::new(), "Y came to {came}");
    assert!(came < TERM, "Y came to {came}");
}

/// Two publishers offer without rest while the one subscriber is replaced a hundred
/// times, by turns with a gap and in a rolling restart, so that it joins while claims are
/// open. The stream does not end, nothing is unblocked, and from each join on every
/// publisher's messages come whole and without a gap.
#[test]
fn a_busy_stream_goes_on_over_a_hundred_changes_of_its_subscriber() {
    let dir = TestDir::new("busy");
    let driver = Driver::start(&dir.0, dir.0.join("log")).expect("the driver starts");
    let stop = Arc::new(AtomicBool::new(false));
    let publishers: Vec<_> = (0..2u8)
        .map(|publisher| {
            let (path, stop) = (dir.0.clone(), Arc::clone(&stop));
            std::thread::spawn(move || {
                let mut client = Cavalry::connect_to(&path).expect("connects");
                let mut publication = client.add_publication(CHANNEL, STREAM).expect("added");
                let mut number = 0u64;
                while !stop.load(Ordering::Relaxed) {
                    let mut body = [publisher; BODY.len()];
                    body[..8].copy_from_slice(&number.to_le_bytes());
                    if offer(&mut publication, &body).is_ok() {
                        number += 1;
                    }
                }
            })
        })
        .collect();

    let mut client = Cavalry::connect_to(&dir.0).expect("connects");
    let mut reader = join(&mut client);
    let session = reader.images()[0].session_id();
    let mut before = 0;
    for round in 0..100 {
        let from = stands_at(&reader);
        assert!(from >= before, "round {round}: {from} after {before}");
        let (mut next, mut wrong) = ([None::<u64>; 2], 0);
        let deadline = Instant::now() + Duration::from_secs(30);
        // Four mebibytes a round, so that the stream passes six terms.
        while stands_at(&reader) < from + 4 * 1024 * 1024 {
            assert!(
                Instant::now() < deadline,
                "round {round}: the reader stands at {} of {from}",
                stands_at(&reader)
            );
            reader
                .poll(
                    |body, _| {
                        let (number, rest) = body.split_at(8);
                        let number = u64::from_le_bytes(number.try_into().expect("eight"));
                        let publisher = usize::from(rest[0]);
                        let whole = body.len() == BODY.len()
                            && publisher < 2
                            && rest.iter().all(|&byte| byte == rest[0]);
                        if !whole || next[publisher].is_some_and(|next| next != number) {
                            wrong += 1;
                        }
                        if whole {
                            next[publisher] = Some(number + 1);
                        }
                    },
                    64,
                )
                .expect("polls");
        }
        assert_eq!(wrong, 0, "round {round}");
        before = stands_at(&reader);
        reader = if round % 2 == 0 {
            reader.close().expect("closes");
            join(&mut client)
        } else {
            let next = join(&mut client);
            reader.close().expect("closes");
            next
        };
        assert_eq!(reader.images()[0].session_id(), session, "round {round}");
    }
    assert!(before > 6 * TERM);
    let unblocked = client.counters().read(PUBLICATION_UNBLOCKED.record());
    assert_eq!(unblocked.expect("publication.unblocked"), 0);
    stop.store(true, Ordering::Relaxed);
    for publisher in publishers {
        publisher.join().expect("a publisher");
    }
    reader.close().expect("closes");
    client.close().expect("closes");
    driver.close().expect("closes");
}
