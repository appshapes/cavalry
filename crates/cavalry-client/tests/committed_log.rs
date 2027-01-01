//! A service's read of a member's log across the member's recordings, through the
//! client API against a real driver in this process (`spec/cluster.md`, "The service"
//! and "The log's recordings"; ADR 0103). The member is played by a client of the same
//! driver: two recordings it makes, the two counters a service finds it by, and the
//! file of its log's recordings. The consensus module's own side, which writes that
//! file before its counter names a recording, is `cavalry-raft`'s to test, over three
//! drivers.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use cavalry_client::{Action, Cavalry, ClientError, CommittedLog, Counter, Publication, Recording};
use cavalry_driver::Driver;
use cavalry_proto::client_protocol::ErrorCode;
use cavalry_proto::cluster::{
    LOG_RECORDINGS_FILE_PREFIX, LogRecording, MAX_LOG_RECORDINGS, MAX_LOG_RECORDINGS_LENGTH,
    write_log_recordings,
};
use cavalry_shm::counters::generated::{
    CLUSTER_COMMIT_POSITION, CLUSTER_LOG_RECORDING_ID, REPLAY_START_FAILED, REPLAY_STARTED,
};

/// A directory of its own per test, removed when the guard drops.
struct TestDir(PathBuf);

impl TestDir {
    fn new(test: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "cavalry-client-committed-log-{}-{test}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("the test directory");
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

/// Waits up to ten seconds for `done`.
fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// The member's id.
const MEMBER: i32 = 3;
/// The length on the stream of each entry the member appends: a frame header and 32
/// bytes.
const ENTRY: i64 = 64;

/// One recording the member makes of a stream of its own, with its publication.
struct Recorded {
    publication: Publication,
    recording: Recording,
    /// The position after the last entry appended.
    end: i64,
}

impl Recorded {
    /// Appends `count` entries, each numbered from where the stream is, and waits for
    /// the recording to have synced them.
    fn append(&mut self, count: i64) {
        for _ in 0..count {
            let mut entry = [0u8; 32];
            entry[..8].copy_from_slice(&(self.end / ENTRY).to_le_bytes());
            entry[8..12].copy_from_slice(&self.publication.stream_id().to_le_bytes());
            let mut after = self.end;
            wait("the offer goes through", || {
                match self.publication.offer(&entry) {
                    Ok(position) => {
                        after = position;
                        true
                    }
                    Err(_) => false,
                }
            });
            self.end = after;
        }
        wait("the recording is synced", || {
            self.recording.synced_position() == self.end
        });
    }
}

/// A cluster member as a service sees one: a driver, the member's client, its two
/// counters and its driver directory.
struct Member {
    client: Cavalry,
    log_recording_id: Counter,
    commit_position: Counter,
    dir: PathBuf,
    driver: Driver,
    _test: TestDir,
}

impl Member {
    /// A driver and a member on it that names no recording yet: its recording's id
    /// counter added first and holding −1, then its commit position.
    fn start(test: &str) -> Self {
        let test = TestDir::new(test);
        let dir = test.path().join("driver");
        let driver = Driver::start(&dir, test.path().join("log")).expect("the driver starts");
        let mut client = Cavalry::connect_to(&dir).expect("the member's client connects");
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
        Member {
            client,
            log_recording_id,
            commit_position,
            dir,
            driver,
            _test: test,
        }
    }

    /// A recording of `stream`, a stream of the member's own, holding `count` entries.
    fn record(&mut self, stream: i32, count: i64) -> Recorded {
        let publication = self
            .client
            .add_exclusive_publication("cavalry:ipc", stream)
            .expect("a publication");
        let recording = self
            .client
            .start_recording("cavalry:ipc", stream)
            .expect("a recording");
        let mut recorded = Recorded {
            publication,
            recording,
            end: 0,
        };
        recorded.append(count);
        recorded
    }

    /// Stops `recorded` and returns its id and the position it stopped at.
    fn stop(&mut self, recorded: Recorded) -> (i64, i64) {
        let id = recorded.recording.recording_id();
        self.client.stop_recording(id).expect("the recording stops");
        recorded
            .publication
            .close()
            .expect("the publication closes");
        (id, recorded.end)
    }

    /// The path of the member's file of its log's recordings.
    fn file(&self) -> PathBuf {
        self.dir
            .join(format!("{LOG_RECORDINGS_FILE_PREFIX}{MEMBER}"))
    }

    /// Writes the member's file: the live recording and where it begins, and the
    /// recordings below it, each as its id, its start and its stop.
    fn write_file(&self, live: i64, live_start: i64, below: &[(i64, i64, i64)]) {
        let mut bytes = vec![0; MAX_LOG_RECORDINGS_LENGTH];
        let length = write_log_recordings(
            &mut bytes,
            MEMBER,
            live,
            live_start,
            below.iter().map(|&(id, start, stop)| LogRecording {
                recording_id: id,
                start_position: start,
                stop_position: stop,
            }),
        )
        .expect("the file is written");
        std::fs::write(self.file(), &bytes[..length]).expect("the file is stored");
    }

    /// Names `live` as the member's live recording, after its file, and stores
    /// `commit` as its commit position.
    fn name(&self, live: i64, live_start: i64, below: &[(i64, i64, i64)], commit: i64) {
        self.write_file(live, live_start, below);
        self.log_recording_id.store_release(live).expect("stores");
        self.commit_position.store_release(commit).expect("stores");
    }

    fn close(self) {
        self.client.close().expect("the member's client closes");
        self.driver.close().expect("the driver closes");
    }
}

/// What a service read: each entry's position and its number on its stream.
type Read = Vec<(i64, i64, i32)>;

/// One poll of `log` into `read`.
fn poll(log: &mut CommittedLog, read: &mut Read) {
    log.poll(
        |body, _, position| {
            let number = i64::from_le_bytes(body[..8].try_into().expect("eight bytes"));
            let stream = i32::from_le_bytes(body[8..12].try_into().expect("four bytes"));
            read.push((position, number, stream));
        },
        64,
    )
    .expect("the poll");
}

/// The log opened at `position`, which the test expects to be there.
fn open(service: &mut Cavalry, position: i64) -> CommittedLog {
    service
        .committed_log(position)
        .expect("the driver answers")
        .expect("the member has its log")
}

/// A member whose log is two recordings, the first stopped at 640 and the live one
/// from there, and a service that starts at 0. It reads the first recording no
/// further than the member's commit position, though the recording holds all of
/// it; reads on when the commit position covers the rest; is ended at the
/// recording's stop with nothing reported; and opens the log again there, on the
/// live recording. Every entry once, in order.
#[test]
fn a_service_reads_a_recording_below_the_live_one_to_its_stop_and_then_the_live_one() {
    let mut member = Member::start("across");
    let first = member.record(71, 10);
    let (first_id, first_end) = member.stop(first);
    assert_eq!(first_end, 10 * ENTRY);
    // The live recording is a stream of its own that began at 0; the member's log
    // takes it from 640, where an entry of it begins.
    let live = member.record(72, 12);
    let live_id = live.recording.recording_id();
    let committed = 4 * ENTRY;
    member.name(live_id, first_end, &[(first_id, 0, first_end)], committed);

    let mut service = Cavalry::connect_to(&member.dir).expect("the service's client connects");
    let mut log = open(&mut service, 0);
    assert_eq!(log.recording_id(), first_id);
    assert_eq!(log.member_id(), MEMBER);
    let mut read = Read::new();
    wait("the service read to the commit position", || {
        poll(&mut log, &mut read);
        log.position() == committed
    });
    // The replay plays on to the recording's stop; the service is given no more.
    let until = Instant::now() + Duration::from_millis(200);
    while Instant::now() < until {
        poll(&mut log, &mut read);
    }
    assert_eq!(read.len(), 4);
    assert_eq!(log.commit_position(), committed);
    assert!(!log.is_ended(), "entries of the recording are still owed");

    // The commit position passes the recording's stop, one entry into the live one.
    member
        .commit_position
        .store_release(first_end + ENTRY)
        .expect("stores");
    wait("the service read the recording to its stop", || {
        poll(&mut log, &mut read);
        log.is_ended()
    });
    assert_eq!(log.position(), first_end);
    assert_eq!(
        (log.failed_at(), log.withdrawn_at(), log.faulted()),
        (None, None, None)
    );
    assert_eq!(read.len(), 10);
    let ended_at = log.position();
    log.close(&mut service).expect("the handle closes");

    let mut log = open(&mut service, ended_at);
    assert_eq!(log.recording_id(), live_id);
    wait("the service read on in the live recording", || {
        poll(&mut log, &mut read);
        log.position() == first_end + ENTRY
    });
    let expected: Read = (0..10)
        .map(|number| (number * ENTRY, number, 71))
        .chain([(first_end, 10, 72)])
        .collect();
    assert_eq!(read, expected);
    assert!(!log.is_ended(), "the live recording is followed");
    log.close(&mut service).expect("the handle closes");
    service.close().expect("the service's client closes");
    member.close();
}

/// The bound of a recording below the live one is the commit position the member
/// stored while it named that live recording, and none it stores after. The member
/// names another recording with a commit position past the first recording's stop,
/// as a member does that cut its log and went on: the handle is ended where its
/// bound was, and delivers nothing of what the replay had played past it.
#[test]
fn a_service_takes_no_commit_position_stored_after_its_member_named_another_recording() {
    let mut member = Member::start("bound");
    let first = member.record(71, 10);
    let (first_id, first_end) = member.stop(first);
    let live = member.record(72, 12);
    let live_id = live.recording.recording_id();
    let committed = 4 * ENTRY;
    member.name(live_id, first_end, &[(first_id, 0, first_end)], committed);

    let mut service = Cavalry::connect_to(&member.dir).expect("the service's client connects");
    let mut log = open(&mut service, 0);
    let mut read = Read::new();
    wait("the service read to the commit position", || {
        poll(&mut log, &mut read);
        log.position() == committed
    });

    // The member leaves its live recording, and names another, with more committed.
    member.log_recording_id.store_release(-1).expect("stores");
    let next = member.record(73, 12);
    member.name(
        next.recording.recording_id(),
        committed,
        &[(first_id, 0, committed)],
        first_end + ENTRY,
    );
    wait("the handle is ended", || {
        poll(&mut log, &mut read);
        log.is_ended()
    });
    assert_eq!(log.position(), committed);
    assert_eq!(log.commit_position(), committed, "the bound it took, kept");
    assert_eq!(read.len(), 4, "nothing past the bound was delivered");
    log.close(&mut service).expect("the handle closes");

    // The log opened again is read by the member's file as it is now.
    let log = open(&mut service, committed);
    assert_eq!(log.recording_id(), next.recording.recording_id());
    log.close(&mut service).expect("the handle closes");
    service.close().expect("the service's client closes");
    member.close();
}

/// A service holds no commit position of its member's longer than the recording that the
/// member named with it (ADR 0225; work item 896). The member had been told a commit
/// position far past the end of its log, and the service's handle took it. Then the member
/// goes on with a new leader: it names no recording, its commit position falls to the end
/// of its log, and it names the next recording. The service opens the log again, in the
/// same process, and its new handle takes the position that fell. It is handed nothing of
/// the next recording, which holds entries already, until the member calls them committed.
#[test]
fn a_service_that_opens_the_log_again_takes_the_commit_position_that_fell() {
    let mut member = Member::start("fell");
    let first = member.record(71, 10);
    let (first_id, first_end) = member.stop(first);
    let live = member.record(72, 12);
    let live_id = live.recording.recording_id();
    let told = 1_000 * ENTRY;
    member.name(live_id, first_end, &[(first_id, 0, first_end)], told);

    let mut service = Cavalry::connect_to(&member.dir).expect("the service's client connects");
    let mut log = open(&mut service, 0);
    let mut read = Read::new();
    wait("the service read the first recording", || {
        poll(&mut log, &mut read);
        log.is_ended()
    });
    assert_eq!(log.position(), first_end);
    assert_eq!(
        log.commit_position(),
        told,
        "the control: it took the number"
    );
    log.close(&mut service).expect("the handle closes");

    // The member takes a new leader with its log ending at `first_end`.
    member.log_recording_id.store_release(-1).expect("stores");
    member
        .commit_position
        .store_release(first_end)
        .expect("stores");
    let next = member.record(73, 12);
    member.name(
        next.recording.recording_id(),
        first_end,
        &[(first_id, 0, first_end)],
        first_end,
    );
    let mut log = open(&mut service, first_end);
    assert_eq!(log.recording_id(), next.recording.recording_id());
    let until = Instant::now() + Duration::from_millis(500);
    while Instant::now() < until {
        poll(&mut log, &mut read);
    }
    assert_eq!(log.commit_position(), first_end, "the number that fell");
    assert_eq!(
        read.len(),
        10,
        "an entry that is not committed was handed over"
    );

    member
        .commit_position
        .store_release(first_end + ENTRY)
        .expect("stores");
    wait("the service reads what is committed now", || {
        poll(&mut log, &mut read);
        log.position() == first_end + ENTRY
    });
    assert_eq!(read.last(), Some(&(first_end, 10, 73)));
    log.close(&mut service).expect("the handle closes");
    service.close().expect("the service's client closes");
    member.close();
}

/// The committed log's controlled poll (ADR 0114, ADR 0118): the handler says for each
/// entry whether the read takes it. An entry it aborts is left, with the log's
/// position before it, and is handed over again; a break takes its entry and ends
/// the read; and the bound is the poll's, so no entry above the member's commit
/// position is handed over at all.
#[test]
fn a_controlled_poll_of_the_log_leaves_an_aborted_entry_and_reads_no_further_than_the_bound() {
    let mut member = Member::start("controlled");
    let live = member.record(73, 5);
    let live_id = live.recording.recording_id();
    // Three of the five entries are committed.
    member.name(live_id, 0, &[], 3 * ENTRY);
    let mut service = Cavalry::connect_to(&member.dir).expect("the service's client connects");
    let mut log = open(&mut service, 0);

    // One call, with what the handler answers for each entry's number; returns the
    // count the call returned and each entry handed over, its position and number.
    let read = |log: &mut CommittedLog, answer: &dyn Fn(i64) -> Action| {
        let mut handed: Vec<(i64, i64)> = Vec::new();
        let taken = log
            .controlled_poll(
                |body, _, position| {
                    let number = i64::from_le_bytes(body[..8].try_into().expect("eight bytes"));
                    handed.push((position, number));
                    answer(number)
                },
                64,
            )
            .expect("the controlled poll");
        (taken, handed)
    };

    // Aborted at once: the first entry is handed over and left, call after call. The
    // calls before the replay has brought it read nothing.
    let mut aborted = 0;
    wait("the first entry is handed over and left", || {
        let (taken, handed) = read(&mut log, &|_| Action::Abort);
        assert_eq!((taken, log.position()), (0, 0));
        if !handed.is_empty() {
            assert_eq!(handed, [(0, 0)]);
            aborted += 1;
        }
        aborted == 3
    });
    // Taken up to the bound: the three committed entries, and neither of the two
    // above the commit position.
    let mut taken_so_far = Vec::new();
    wait("the committed entries are taken", || {
        let (taken, handed) = read(&mut log, &|_| Action::Continue);
        assert_eq!(taken, handed.len());
        taken_so_far.extend(handed);
        log.position() == 3 * ENTRY
    });
    assert_eq!(taken_so_far, [(0, 0), (ENTRY, 1), (2 * ENTRY, 2)]);
    assert_eq!(read(&mut log, &|_| Action::Continue), (0, vec![]));

    // The commit position covers all five: a break takes the fourth and ends the
    // read, and the fifth is handed over by the next call.
    member.name(live_id, 0, &[], 5 * ENTRY);
    wait("a break takes one entry", || {
        let (taken, handed) = read(&mut log, &|_| Action::Break);
        if taken == 1 {
            assert_eq!(handed, [(3 * ENTRY, 3)]);
        }
        taken == 1
    });
    assert_eq!(log.position(), 4 * ENTRY);
    wait("the last entry is taken", || {
        read(&mut log, &|_| Action::Continue) == (1, vec![(4 * ENTRY, 4)])
    });
    assert_eq!(log.position(), 5 * ENTRY);

    log.close(&mut service).expect("the handle closes");
    service.close().expect("the service's client closes");
    drop(live);
    member.close();
}

/// A follower in a catch-up: its recording of the replay is still being made and is
/// listed with what it had synced, 640, below a live recording that begins at 320,
/// inside it. A service at 0 follows the replay's recording past the listed stop to
/// where it stops, 768, and opens the log again there, on the live recording.
#[test]
fn a_service_follows_a_recording_still_being_made_to_where_it_stops() {
    let mut member = Member::start("catch-up");
    let mut replayed = member.record(71, 10);
    let replayed_id = replayed.recording.recording_id();
    let live = member.record(72, 14);
    let live_id = live.recording.recording_id();
    member.name(
        live_id,
        5 * ENTRY,
        &[(replayed_id, 0, replayed.end)],
        14 * ENTRY,
    );

    let mut service = Cavalry::connect_to(&member.dir).expect("the service's client connects");
    // A position the two share is read from the earlier one.
    let shared = open(&mut service, 6 * ENTRY);
    assert_eq!(shared.recording_id(), replayed_id);
    shared.close(&mut service).expect("the handle closes");

    let mut log = open(&mut service, 0);
    assert_eq!(log.recording_id(), replayed_id);
    let mut read = Read::new();
    wait("the service read what the recording held", || {
        poll(&mut log, &mut read);
        log.position() == 10 * ENTRY
    });
    assert!(!log.is_ended(), "the recording is still being made");
    replayed.append(2);
    wait("the service read what the recording gained", || {
        poll(&mut log, &mut read);
        log.position() == 12 * ENTRY
    });
    let (_, stopped_at) = member.stop(replayed);
    assert_eq!(stopped_at, 12 * ENTRY);
    wait("the handle is ended at the recording's stop", || {
        poll(&mut log, &mut read);
        log.is_ended()
    });
    assert_eq!(
        (log.failed_at(), log.withdrawn_at(), log.faulted()),
        (None, None, None)
    );
    assert_eq!(read.len(), 12);
    assert!(read.iter().all(|&(_, _, stream)| stream == 71));
    let ended_at = log.position();
    log.close(&mut service).expect("the handle closes");

    let mut log = open(&mut service, ended_at);
    assert_eq!(log.recording_id(), live_id);
    wait("the service read on in the live recording", || {
        poll(&mut log, &mut read);
        log.position() == 14 * ENTRY
    });
    assert_eq!(read[12..], [(12 * ENTRY, 12, 72), (13 * ENTRY, 13, 72)]);
    log.close(&mut service).expect("the handle closes");
    service.close().expect("the service's client closes");
    member.close();
}

/// Where the log of [`ahead`]'s member ends, in its recording of the replay.
const AHEAD: i64 = 12 * ENTRY;

/// A follower whose catch-up ran ahead of the live log (work item 352; ADR 0135): the
/// leader's replay gave its recording of the replay 12 entries, to 768, [`AHEAD`],
/// where that recording stopped, while its recording of the live log, which begins at
/// 320, has synced 8, to 512, as it does when the leader's sender is paced by a slower
/// member. The file lists the replay's recording with what it had synced when the
/// member named its live recording, 640, and the member's log is committed to the
/// replay's end. Returns the member, its live recording, and the ids of the replay's
/// recording and of the live one.
fn ahead(test: &str) -> (Member, Recorded, i64, i64) {
    let mut member = Member::start(test);
    let replayed = member.record(71, 12);
    let replayed_id = replayed.recording.recording_id();
    let live = member.record(72, 8);
    let live_id = live.recording.recording_id();
    member.name(live_id, 5 * ENTRY, &[(replayed_id, 0, 10 * ENTRY)], AHEAD);
    let (_, stopped_at) = member.stop(replayed);
    assert_eq!(stopped_at, AHEAD);
    (member, live, replayed_id, live_id)
}

/// The value of the driver's static counter `counter`.
fn count(service: &Cavalry, counter: cavalry_shm::counters::CounterId) -> i64 {
    service
        .counters()
        .read(counter.record())
        .expect("the counter")
}

/// A service beside [`ahead`]'s member that read the replay's recording to its stop
/// opens the log again at 768, which no listed recording holds and the live
/// recording has not reached: there is no log there yet, and no replay is asked of
/// the driver. A position there that is not a multiple of 32 is the driver's code 23
/// still. Once the live recording has synced to 768, the same call gives the entries
/// from it.
#[test]
fn the_log_opened_past_what_the_live_recording_has_synced_is_no_log_yet() {
    let (member, mut live, replayed_id, live_id) = ahead("ahead");
    let stopped_at = AHEAD;

    let mut service = Cavalry::connect_to(&member.dir).expect("the service's client connects");
    let mut log = open(&mut service, 0);
    assert_eq!(log.recording_id(), replayed_id);
    let mut read = Read::new();
    wait(
        "the handle is ended at the replay's recording's stop",
        || {
            poll(&mut log, &mut read);
            log.is_ended()
        },
    );
    assert_eq!(log.position(), stopped_at);
    assert_eq!(
        (log.failed_at(), log.withdrawn_at(), log.faulted()),
        (None, None, None)
    );
    log.close(&mut service).expect("the handle closes");

    let started_before = count(&service, REPLAY_STARTED);
    let failed_before = count(&service, REPLAY_START_FAILED);
    for _ in 0..3 {
        assert!(
            service
                .committed_log(stopped_at)
                .expect("a position the live recording has not reached is no refusal")
                .is_none(),
            "no log at the position yet"
        );
    }
    assert_eq!(
        (
            count(&service, REPLAY_STARTED),
            count(&service, REPLAY_START_FAILED)
        ),
        (started_before, failed_before),
        "no replay was asked of the driver"
    );
    // A position past what the live recording has synced where no frame can begin:
    // the driver is asked, and its refusal is the caller's.
    let unaligned = service
        .committed_log(stopped_at + 16)
        .expect_err("a position that is not a multiple of 32");
    assert!(
        matches!(
            unaligned,
            ClientError::Refused {
                code: Some(ErrorCode::PositionOutOfRange),
                ..
            }
        ),
        "{unaligned}"
    );

    // The live log reaches the position, one entry short of passing it: the log is
    // there from the position on, with nothing to read yet.
    live.append(4);
    assert_eq!(live.end, stopped_at);
    let mut log = open(&mut service, stopped_at);
    assert_eq!(log.recording_id(), live_id);
    live.append(2);
    member
        .commit_position
        .store_release(14 * ENTRY)
        .expect("stores");
    wait("the service read on in the live recording", || {
        poll(&mut log, &mut read);
        log.position() == 14 * ENTRY
    });
    let expected: Read = (0..12)
        .map(|number| (number * ENTRY, number, 71))
        .chain([(12 * ENTRY, 12, 72), (13 * ENTRY, 13, 72)])
        .collect();
    assert_eq!(read, expected, "every entry once, in order");
    log.close(&mut service).expect("the handle closes");
    service.close().expect("the service's client closes");
    member.close();
}

/// [`ahead`]'s member, whose recording of the live log then stops at 512 while the
/// member names it still, as a follower's does when its driver retires the image of a
/// leader it has lost. The driver holds no counter of that recording now, so the open
/// at 768 asks for the replay, and the driver's code 23 for a position at or above
/// where the live recording begins is the same answer: no log there now. A position
/// that is not a multiple of 32 stays the caller's code 23. Once the member has left
/// its log and named its next recording, which begins where its log ended, the same
/// call gives the entries from 768 (ADR 0135).
#[test]
fn the_log_opened_past_the_stop_of_a_named_live_recording_that_stopped_is_no_log() {
    let (mut member, live, replayed_id, live_id) = ahead("ahead-stopped");
    let (_, live_stopped_at) = member.stop(live);
    assert_eq!(live_stopped_at, 8 * ENTRY);

    let mut service = Cavalry::connect_to(&member.dir).expect("the service's client connects");
    let started_before = count(&service, REPLAY_STARTED);
    let failed_before = count(&service, REPLAY_START_FAILED);
    for _ in 0..3 {
        assert!(
            service
                .committed_log(AHEAD)
                .expect("a position past the stop of the recording the member names is no refusal")
                .is_none(),
            "no log at the position now"
        );
    }
    assert_eq!(
        (
            count(&service, REPLAY_STARTED),
            count(&service, REPLAY_START_FAILED)
        ),
        (started_before, failed_before + 3),
        "the driver was asked each time, and refused"
    );
    let unaligned = service
        .committed_log(AHEAD + 16)
        .expect_err("a position that is not a multiple of 32");
    assert!(
        matches!(
            unaligned,
            ClientError::Refused {
                code: Some(ErrorCode::PositionOutOfRange),
                ..
            }
        ),
        "{unaligned}"
    );

    // The member leaves its log, then names its next recording, which begins where
    // its log ended, with the two it stopped listed below it.
    member.log_recording_id.store_release(-1).expect("stores");
    assert!(
        service
            .committed_log(AHEAD)
            .expect("the driver answers")
            .is_none(),
        "the member names no recording"
    );
    let next = member.record(73, 14);
    let next_id = next.recording.recording_id();
    member.name(
        next_id,
        AHEAD,
        &[
            (replayed_id, 0, AHEAD),
            (live_id, 5 * ENTRY, live_stopped_at),
        ],
        14 * ENTRY,
    );
    let mut log = open(&mut service, AHEAD);
    assert_eq!(log.recording_id(), next_id);
    let mut read = Read::new();
    wait("the service read on in the next recording", || {
        poll(&mut log, &mut read);
        log.position() == 14 * ENTRY
    });
    let expected: Read = vec![(12 * ENTRY, 12, 73), (13 * ENTRY, 13, 73)];
    assert_eq!(
        read, expected,
        "the entries from the position on, each once"
    );
    log.close(&mut service).expect("the handle closes");
    service.close().expect("the service's client closes");
    member.close();
}

/// The refusals that stay the caller's beside [`ahead`]'s member (ADR 0135): code 23
/// is how a service learns that its member's log no longer holds its position, so
/// none of these is ever answered as no log yet. A member that writes no file, whose
/// live recording has stopped below the position: the open does not know where that
/// recording begins. A position that, by the file, is below where the live recording
/// begins: the member's log has forgotten it. And a position in a recording the file
/// lists that the recording no longer holds, here cut short as a purge would leave
/// it. Before each, the answer beside it that is no log yet, so that the refusal is
/// the difference's and not the setup's.
#[test]
fn a_position_the_log_does_not_hold_is_refused_and_never_no_log_yet() {
    let (mut member, live, replayed_id, live_id) = ahead("ahead-refused");
    let mut service = Cavalry::connect_to(&member.dir).expect("the service's client connects");
    let no_log = |service: &mut Cavalry, what: &str| {
        assert!(
            service.committed_log(AHEAD).expect("no refusal").is_none(),
            "{what}"
        );
    };
    let refused = |service: &mut Cavalry, position: i64, what: &str| {
        let error = service.committed_log(position).expect_err(what);
        assert!(
            matches!(
                error,
                ClientError::Refused {
                    code: Some(ErrorCode::PositionOutOfRange),
                    ..
                }
            ),
            "{what}: {error}"
        );
    };

    // A member that writes no file, while its live recording is live: the driver's
    // counter says that the recording has not reached the position.
    std::fs::remove_file(member.file()).expect("the file is removed");
    no_log(
        &mut service,
        "no file, and the live recording has synced 512",
    );
    // The live recording stops while the member names it. With no file, the
    // driver's refusal is the caller's.
    let (_, live_stopped_at) = member.stop(live);
    assert_eq!(live_stopped_at, 8 * ENTRY);
    refused(
        &mut service,
        AHEAD,
        "no file, and the live recording stopped below the position",
    );

    // The file again: the same position is no log yet, and by a file whose live
    // recording begins above it the position is one the log has forgotten.
    member.write_file(live_id, 5 * ENTRY, &[(replayed_id, 0, 10 * ENTRY)]);
    no_log(
        &mut service,
        "the live recording begins at 320 and stopped at 512",
    );
    member.write_file(live_id, 16 * ENTRY, &[]);
    refused(
        &mut service,
        AHEAD,
        "a position below where the live recording begins",
    );

    // A recording the file lists as holding 640 that holds it no more: cut to 512.
    member
        .client
        .truncate_recording(replayed_id, 8 * ENTRY)
        .expect("the recording is cut");
    member.write_file(live_id, 5 * ENTRY, &[(replayed_id, 0, AHEAD)]);
    refused(
        &mut service,
        10 * ENTRY,
        "a position a listed recording no longer holds",
    );

    service.close().expect("the service's client closes");
    member.close();
}

/// How long an open that answers no log yet takes, for ADR 0135's Consequences: the
/// call a service or a member's consensus module makes in each of its duty cycles
/// while the live recording has not reached its position. Run it alone, in a release
/// build: `cargo test --release -p cavalry-client --test committed_log -- --ignored
/// --nocapture timed`.
#[test]
#[ignore = "a measurement, not a check: run it alone, in a release build"]
fn an_open_that_answers_no_log_yet_timed() {
    let (member, _live, _, _) = ahead("ahead-timed");
    let mut service = Cavalry::connect_to(&member.dir).expect("the service's client connects");
    let mut nanos: Vec<u128> = (0..10_000)
        .map(|_| {
            let asked = Instant::now();
            let opened = service.committed_log(AHEAD).expect("the driver answers");
            let took = asked.elapsed().as_nanos();
            assert!(opened.is_none(), "no log at the position yet");
            took
        })
        .collect();
    nanos.sort_unstable();
    // The value that `per_ten_thousand` of every 10,000 calls took no longer than.
    let at = |per_ten_thousand: usize| {
        nanos[(nanos.len() * per_ten_thousand / 10_000).saturating_sub(1)]
    };
    println!(
        "an open that answers no log yet, {} calls: p50 {} ns, p99 {} ns, p99.99 {} ns, max {} ns",
        nanos.len(),
        at(5_000),
        at(9_900),
        at(9_999),
        nanos[nanos.len() - 1]
    );
    service.close().expect("the service's client closes");
    member.close();
}

/// A service whose member's commit position stays below the stop of a recording the
/// member has stopped: the driver withdraws the replay's image the publication
/// linger, 5 s, after the replay ended, the handle is ended with `withdrawn_at` at
/// the service's position, and the log opened again there is the same recording,
/// which gives the rest once it is committed.
#[test]
fn a_service_held_below_a_stopped_recordings_end_opens_that_recording_again() {
    let mut member = Member::start("held");
    let first = member.record(71, 10);
    let (first_id, first_end) = member.stop(first);
    let live = member.record(72, 12);
    let committed = 4 * ENTRY;
    member.name(
        live.recording.recording_id(),
        first_end,
        &[(first_id, 0, first_end)],
        committed,
    );

    let mut service = Cavalry::connect_to(&member.dir).expect("the service's client connects");
    let mut log = open(&mut service, 0);
    let mut read = Read::new();
    wait("the image was withdrawn with entries unread", || {
        poll(&mut log, &mut read);
        log.is_ended()
    });
    assert_eq!(log.position(), committed);
    assert_eq!(log.withdrawn_at(), Some(committed));
    assert_eq!((log.failed_at(), log.faulted()), (None, None));
    assert_eq!(read.len(), 4);
    log.close(&mut service).expect("the handle closes");

    let mut log = open(&mut service, committed);
    assert_eq!(log.recording_id(), first_id);
    member
        .commit_position
        .store_release(first_end)
        .expect("stores");
    wait("the service read the rest of the recording", || {
        poll(&mut log, &mut read);
        log.is_ended()
    });
    assert_eq!(log.withdrawn_at(), None);
    let expected: Read = (0..10).map(|number| (number * ENTRY, number, 71)).collect();
    assert_eq!(read, expected);
    log.close(&mut service).expect("the handle closes");
    service.close().expect("the service's client closes");
    member.close();
}

/// A member whose live recording has stopped while its counter still names it: the
/// driver retired the image a follower recorded, or a write to the recording's
/// segment file failed, and the member has not yet left its log. A service that read
/// the recording to its stop is ended whole there; the log opened again at the stop is
/// the same recording, ended at once, before the 5 s linger, with no report set and no
/// entry, which is the answer a service pauses after before it asks again. Once the
/// member stores −1 the call answers that there is no log.
#[test]
fn the_log_opened_at_the_stop_of_a_named_live_recording_that_stopped_is_ended_at_once() {
    let mut member = Member::start("stopped");
    let live = member.record(72, 4);
    let live_id = live.recording.recording_id();
    member.name(live_id, 0, &[], 4 * ENTRY);

    let mut service = Cavalry::connect_to(&member.dir).expect("the service's client connects");
    let mut log = open(&mut service, 0);
    assert_eq!(log.recording_id(), live_id);
    let mut read = Read::new();
    wait("the service read what was committed", || {
        poll(&mut log, &mut read);
        log.position() == 4 * ENTRY
    });
    // The recording stops; the member still names it.
    let (_, stopped_at) = member.stop(live);
    assert_eq!(stopped_at, 4 * ENTRY);
    wait("the handle is ended at the recording's stop", || {
        poll(&mut log, &mut read);
        log.is_ended()
    });
    assert_eq!(
        (log.failed_at(), log.withdrawn_at(), log.faulted()),
        (None, None, None)
    );
    assert_eq!(log.position(), stopped_at);
    log.close(&mut service).expect("the handle closes");

    // Opened again at the stop: the same recording, ended at once.
    for _ in 0..3 {
        let opened = Instant::now();
        let mut again = open(&mut service, stopped_at);
        assert_eq!(again.recording_id(), live_id, "the same recording");
        wait("the handle on the same recording is ended", || {
            poll(&mut again, &mut read);
            again.is_ended()
        });
        assert!(
            opened.elapsed() < Duration::from_secs(4),
            "ended at once, not by the driver's withdrawal 5 s after the replay ended: {:?}",
            opened.elapsed()
        );
        assert_eq!(
            (again.failed_at(), again.withdrawn_at(), again.faulted()),
            (None, None, None)
        );
        assert_eq!(again.position(), stopped_at);
        again.close(&mut service).expect("the handle closes");
    }
    let expected: Read = (0..4).map(|number| (number * ENTRY, number, 72)).collect();
    assert_eq!(
        read, expected,
        "every entry once, and none from the handles after"
    );

    // The member leaves its log: no log now.
    member.log_recording_id.store_release(-1).expect("stores");
    assert!(
        service
            .committed_log(stopped_at)
            .expect("the driver answers")
            .is_none(),
        "the member names no recording"
    );
    service.close().expect("the service's client closes");
    member.close();
}

/// What the call answers for each state of the member's file. No file: a member of a
/// version that writes none, and the live recording is replayed. A file of another
/// live recording than the counter names: the member has moved on, and the call
/// answers that there is no log now. A file that fails a check: an error that names
/// the file and the check, and no replay is started.
#[test]
fn the_members_file_is_read_as_missing_as_anothers_and_as_damaged() {
    let mut member = Member::start("file");
    let live = member.record(72, 4);
    let live_id = live.recording.recording_id();
    member
        .log_recording_id
        .store_release(live_id)
        .expect("stores");
    member
        .commit_position
        .store_release(4 * ENTRY)
        .expect("stores");
    let mut service = Cavalry::connect_to(&member.dir).expect("the service's client connects");

    assert!(!member.file().exists());
    let log = open(&mut service, 0);
    assert_eq!(log.recording_id(), live_id);
    log.close(&mut service).expect("the handle closes");

    member.write_file(live_id + 1, 0, &[]);
    assert!(
        service
            .committed_log(0)
            .expect("the driver answers")
            .is_none(),
        "the file is of a recording the member does not name"
    );

    let replays_started = |service: &Cavalry| {
        service
            .counters()
            .read(REPLAY_STARTED.record())
            .expect("the counter")
    };
    let replays_before = replays_started(&service);
    std::fs::write(
        member.file(),
        b"CVLYTERM and then some more bytes, forty and over",
    )
    .expect("the file is stored");
    let damaged = service
        .committed_log(0)
        .expect_err("a file that is not a file of recordings");
    match &damaged {
        ClientError::Io { path, source, .. } => {
            assert_eq!(*path, member.file());
            assert_eq!(source.kind(), std::io::ErrorKind::InvalidData);
        }
        other => panic!("{other}"),
    }
    let text = damaged.to_string();
    assert!(text.contains("recordings-magic"), "{text}");
    assert!(
        text.contains(&format!("{LOG_RECORDINGS_FILE_PREFIX}{MEMBER}")),
        "{text}"
    );
    // A long file of zeros fails the first check it fails, its magic.
    std::fs::write(member.file(), vec![0u8; 4 * MAX_LOG_RECORDINGS_LENGTH])
        .expect("the file is stored");
    let zeros = service.committed_log(0).expect_err("a file of zeros");
    assert!(zeros.to_string().contains("recordings-magic"), "{zeros}");
    // A file longer than the longest is read to one byte past the longest and no
    // further, and refused by its length: the most entries a file holds, every
    // other check passing, with bytes after them. The message says how many bytes
    // were read, so it fails if the read's bound goes.
    let most: Vec<(i64, i64, i64)> = (0..i64::try_from(MAX_LOG_RECORDINGS).expect("a count"))
        .map(|index| (1_000 + index, index * 32, (index + 1) * 32))
        .collect();
    let end = i64::try_from(MAX_LOG_RECORDINGS).expect("a count") * 32;
    member.write_file(live_id, end, &most);
    let mut bytes = std::fs::read(member.file()).expect("the file is read");
    assert_eq!(bytes.len(), MAX_LOG_RECORDINGS_LENGTH, "the longest file");
    bytes.resize(4 * MAX_LOG_RECORDINGS_LENGTH, 0);
    std::fs::write(member.file(), &bytes).expect("the file is stored");
    let too_long = service.committed_log(0).expect_err("a file too long");
    let text = too_long.to_string();
    assert!(
        text.contains("recordings-length")
            && text.contains(&format!("in {} bytes", MAX_LOG_RECORDINGS_LENGTH + 1)),
        "{text}"
    );
    // A file the operating system will not let the service read: a directory in
    // its place. The error names the file and says what to do.
    std::fs::remove_file(member.file()).expect("the file is removed");
    std::fs::create_dir(member.file()).expect("a directory in the file's place");
    let unreadable = service
        .committed_log(0)
        .expect_err("a file that cannot be read");
    assert!(
        matches!(&unreadable, ClientError::Io { path, .. } if *path == member.file()),
        "{unreadable}"
    );
    let text = unreadable.to_string();
    assert!(
        text.contains("Give the service's user the right to read")
            && text.contains(cavalry_proto::doc_url!(
                "how-to/read-the-committed-log",
                "when-it-does-not-work"
            )),
        "{text}"
    );
    std::fs::remove_dir(member.file()).expect("the directory is removed");
    assert_eq!(
        replays_started(&service),
        replays_before,
        "no replay was started for a file that failed"
    );

    member.write_file(live_id, 0, &[]);
    let log = open(&mut service, 0);
    assert_eq!(log.recording_id(), live_id);
    log.close(&mut service).expect("the handle closes");
    service.close().expect("the service's client closes");
    member.close();
}
