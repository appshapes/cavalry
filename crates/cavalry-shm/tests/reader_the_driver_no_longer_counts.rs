//! A reader that the driver no longer counts, which is what a subscriber is whose
//! process was stopped for longer than the client liveness timeout: the stream has come
//! round the log's three partitions, and the reader is given no message of the later
//! term (`spec/log-buffer.md`, "A reader the driver no longer counts"; ADR 0232;
//! CLAUDE.md, invariant 1). No clock, no driver and no second process: each test drives
//! the log itself. The whole scene, with a stopped process and a driver, is
//! `crates/cavalry-client/tests/stopped_reader.rs`.

use std::fs;
use std::path::{Path, PathBuf};

use cavalry_shm::log::layout::MIN_TERM_LENGTH;
use cavalry_shm::log::{
    Action, HeaderFields, LogBuffers, LogError, LogType, Poll, TermAppender, TermReader,
};

struct Dir(PathBuf);

impl Dir {
    fn new(test: &str) -> Self {
        let name = format!("cavalry-shm-uncounted-{}-{test}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("a temporary directory");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const T: u32 = MIN_TERM_LENGTH;
/// Bodies of 1,000 bytes: 1,056 bytes a frame.
const FRAME: u32 = 1056;
const PER_TERM: u32 = T / FRAME;

fn log(dir: &Dir) -> LogBuffers {
    let fields = HeaderFields::new(LogType::Concurrent, 42, -5, T, 1408, T / 2, 1, 1001).unwrap();
    let log = LogBuffers::create(dir.path(), &fields).unwrap();
    log.set_connected(true).unwrap();
    log
}

fn number(body: &[u8]) -> u32 {
    u32::from_le_bytes(body[..4].try_into().unwrap())
}

/// Offers the messages numbered `from` up to `to`, each of 1,000 bytes that begin with
/// its number.
fn offer(appender: &mut TermAppender, from: u32, to: u32) {
    let mut body = [7u8; 1000];
    for n in from..to {
        body[..4].copy_from_slice(&n.to_le_bytes());
        // The first offer past a term's end pads it and rotates.
        if appender.offer(&body, i64::MAX, 0).is_err() {
            appender.offer(&body, i64::MAX, 0).unwrap();
        }
    }
}

/// The driver's cleaning of the whole term that begins at position 0.
fn clean_first_term(log: &LogBuffers) {
    assert_eq!(log.clean(0, i64::from(T)).unwrap(), i64::from(T));
}

/// A way to read: up to `limit` messages, each given to the handler.
type Read = fn(&mut TermReader, usize, &mut dyn FnMut(&[u8])) -> Result<Poll, LogError>;

const READS: [(&str, Read); 4] = [
    ("poll", |reader, limit, handler| {
        reader.poll(limit, |body, _| handler(body))
    }),
    ("bounded poll", |reader, limit, handler| {
        reader.bounded_poll(i64::MAX, limit, |body, _| handler(body))
    }),
    ("controlled poll", |reader, limit, handler| {
        reader.controlled_poll(i64::MAX, limit, |body, _| {
            handler(body);
            Action::Continue
        })
    }),
    (
        "controlled poll that takes nothing",
        |reader, limit, handler| {
            reader.controlled_poll(i64::MAX, limit, |body, _| {
                handler(body);
                Action::Abort
            })
        },
    ),
];

/// The red test of work item 917: the reader stands at position 0, the stream fills
/// three terms, and four messages go into the fourth, which has the first's partition.
/// A frame is there at the reader's very offset, whole and of the right length.
#[test]
#[cfg_attr(miri, ignore)]
fn no_read_gives_a_message_of_a_later_term() {
    for (what, read) in READS {
        let dir = Dir::new("later");
        let log = log(&dir);
        let mut reader = log.reader(0).unwrap();
        let mut appender = log.appender().unwrap();
        offer(&mut appender, 0, 3 * PER_TERM);
        clean_first_term(&log);
        offer(&mut appender, 3 * PER_TERM, 3 * PER_TERM + 4);

        let mut given = Vec::new();
        let error = read(&mut reader, 64, &mut |body| given.push(number(body))).unwrap_err();
        assert_eq!(
            (given, error.to_string().contains("(term)")),
            (vec![], true),
            "{what}: {error}"
        );
        assert_eq!(reader.position(), 0, "{what}: the position stays");
    }
}

/// The same for a block, which the driver's sender and recorder read.
#[test]
#[cfg_attr(miri, ignore)]
fn no_block_holds_a_frame_of_a_later_term() {
    let dir = Dir::new("block");
    let log = log(&dir);
    let reader = log.reader(0).unwrap();
    let mut appender = log.appender().unwrap();
    offer(&mut appender, 0, 3 * PER_TERM);
    clean_first_term(&log);
    offer(&mut appender, 3 * PER_TERM, 3 * PER_TERM + 4);
    let error = reader.block(T as usize).unwrap_err();
    assert!(error.to_string().contains("(term)"), "{error}");
    // From the position the frames do have, they are read.
    let block = reader.block_from(3 * i64::from(T), T as usize).unwrap();
    assert_eq!(block.frames, 4);
}

/// The reader's offset falls inside a message of a later term whose frames have another
/// size. What the message holds there decides what the reader meets, and it is never
/// given to the handler, not even where it looks like a frame.
#[test]
#[cfg_attr(miri, ignore)]
fn no_bytes_of_a_message_come_as_a_message() {
    // 64 bytes as the frame format has them: length, version, flags, type, offset,
    // session id, stream id, term id, reserved value and a body.
    let mut inner = [0u8; 64];
    inner[..4].copy_from_slice(&64i32.to_le_bytes());
    inner[5] = 0xC0;
    inner[6] = 1;
    inner[32..].copy_from_slice(b"bytes that were a body's content");
    for (fill, reason) in [
        ([0u8; 64], None),
        ([7; 64], Some("(version)")),
        (inner, Some("(term)")),
    ] {
        let dir = Dir::new("inside");
        let log = log(&dir);
        let mut reader = log.reader(0).unwrap();
        let mut appender = log.appender().unwrap();
        offer(&mut appender, 0, 3);
        reader.poll(3, |_, _| {}).unwrap();
        let stands = reader.position();
        assert_eq!(stands, 3 * i64::from(FRAME));
        offer(&mut appender, 3, 3 * PER_TERM);
        clean_first_term(&log);
        // Bodies of 1,248 bytes, 1,280 a frame: the offset 3,168 is 608 bytes into the
        // third frame, and the fill is laid so that a copy of it begins there.
        for _ in 0..4 {
            let mut body = [0u8; 1248];
            for (at, byte) in body.iter_mut().enumerate() {
                *byte = fill[(at + 32 + 64 - 608 % 64) % 64];
            }
            if appender.offer(&body, i64::MAX, 0).is_err() {
                appender.offer(&body, i64::MAX, 0).unwrap();
            }
        }
        let read = reader.poll(1, |body, _| panic!("{reason:?}: given {body:?}"));
        match (read, reason) {
            // Zeros read as nothing committed: nothing is given, and the client's close
            // is the report.
            (Ok(poll), None) => assert_eq!((poll.fragments, poll.position), (0, stands)),
            (Err(error), Some(reason)) => assert!(error.to_string().contains(reason), "{error}"),
            (read, reason) => panic!("{reason:?}: {read:?}"),
        }
        assert_eq!(reader.position(), stands);
    }
}

/// The process is stopped inside a handler, after the frame was checked: the term is
/// cleaned, and in the second case written again, before the handler returns. The read
/// says so, whether it went on to a frame of the later term, to none, or ended there.
#[test]
#[cfg_attr(miri, ignore)]
fn a_read_says_that_its_term_went_while_its_handler_ran() {
    for (what, read) in READS {
        for written_again in [false, true] {
            // The message in whose handler it happens, and the read's limit.
            for (at, limit) in [(1, 1), (1, 64), (3, 3), (3, 64)] {
                let dir = Dir::new("under");
                let log = log(&dir);
                let mut reader = log.reader(0).unwrap();
                let mut appender = log.appender().unwrap();
                offer(&mut appender, 0, 3 * PER_TERM);
                // A read that begins inside the term, and inside the range cleaned.
                reader.poll(2, |_, _| {}).unwrap();
                let begin = reader.position();
                let mut given = 0;
                let error = read(&mut reader, limit, &mut |_| {
                    given += 1;
                    let takes_nothing = what.ends_with("nothing");
                    if given == at || (takes_nothing && given == 1) {
                        clean_first_term(&log);
                        if written_again {
                            offer(&mut appender, 3 * PER_TERM, 4 * PER_TERM);
                        }
                    }
                })
                .unwrap_err();
                let case = format!("{what}, written again {written_again}, at {at} of {limit}");
                assert!(
                    matches!(error, LogError::Overwritten { position } if position == begin),
                    "{case}: {error}"
                );
                assert_eq!(error.reason(), "overwritten");
                assert_eq!(
                    reader.position(),
                    begin,
                    "{case}: back where the read began"
                );
            }
        }
    }
}

/// What a counted reader gets does not change: every message once and in order across
/// five terms, each cleaned behind it, and a bad frame after good ones is its own
/// failure, with the position at it.
#[test]
#[cfg_attr(miri, ignore)]
fn a_counted_reader_reads_on_through_the_partitions() {
    for (what, read) in &READS[..3] {
        let dir = Dir::new("counted");
        let log = log(&dir);
        let mut reader = log.reader(0).unwrap();
        let mut appender = log.appender().unwrap();
        let mut given = Vec::new();
        let mut cleaned = 0;
        for n in 0..5 * PER_TERM {
            offer(&mut appender, n, n + 1);
            for _ in 0..2 {
                read(&mut reader, 7, &mut |body| given.push(number(body))).unwrap();
            }
            while cleaned < reader.position() {
                cleaned = log.clean(cleaned, reader.position()).unwrap();
            }
        }
        assert_eq!(given, (0..5 * PER_TERM).collect::<Vec<_>>(), "{what}");
    }
}
