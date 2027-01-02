//! The log buffer on disk: `LogBuffers` creates and opens it with the spec's checks, a
//! `TermAppender` claims, commits and offers, a `TermReader` reads what was committed,
//! and the driver's duties, cleaning, unblocking, rotation, connection and end of
//! stream, do what `spec/log-buffer.md` says (ADR 0013). The full case comes first
//! (`.claude/rules/data-plane.md`, "Bounds"). Every test works in a directory of its own
//! under the system's temporary directory and removes it after. Miri has no file-backed
//! mapping, so `just miri` skips these and runs the layout, cell and conformance tests.

use std::fs;
use std::path::{Path, PathBuf};

use cavalry_proto::frame::{DataFrameHeader, Flags, FrameType};
use cavalry_shm::log::layout::{
    HEADER_LENGTH, META_DATA_LENGTH, MIN_TERM_LENGTH, NOT_ENDED, PARTITION_COUNT, encode_header,
    file_name,
};
use cavalry_shm::log::{
    Action, ClaimError, HeaderFields, ImageScan, LogBuffers, LogDirectory, LogError, LogType, Tail,
    UnblockOutcome,
};

struct Dir(PathBuf);

impl Dir {
    fn new(test: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("cavalry-shm-log-{}-{test}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("a temporary directory");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn file(&self, correlation_id: i64) -> PathBuf {
        self.0.join(file_name(correlation_id))
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const T: u32 = MIN_TERM_LENGTH;
const MTU: u32 = 1408;
const CORRELATION: i64 = 42;

fn fields(log_type: LogType) -> HeaderFields {
    HeaderFields::new(log_type, CORRELATION, -5, T, MTU, T / 2, 1, 1001).unwrap()
}

/// A log whose publisher is never limited: the limit is the largest position.
fn unlimited() -> i64 {
    i64::MAX
}

/// Reads every committed frame from `reader`, returning the bodies.
fn drain(reader: &mut cavalry_shm::log::TermReader) -> Vec<Vec<u8>> {
    let mut bodies = Vec::new();
    loop {
        let before = reader.position();
        let poll = reader
            .poll(64, |body, _| bodies.push(body.to_vec()))
            .unwrap();
        if poll.position == before {
            return bodies;
        }
    }
}

#[test]
#[cfg_attr(miri, ignore)]
fn the_full_term_before_anything_else() {
    // A term fills, the claim that does not fit pads the rest and rotates, the retry
    // lands in the next term, and the reader follows across the term boundary.
    let dir = Dir::new("full-term");
    let log = LogBuffers::create(dir.path(), &fields(LogType::Concurrent)).unwrap();
    log.set_connected(true).unwrap();
    let mut appender = log.appender().unwrap();
    let mut reader = log.reader(0).unwrap();

    let body_len = 1000; // frame 1032, aligned 1056
    let per_term = (T / 1056) as usize; // 62 frames, 65472 bytes, 64 left
    let mut written = 0usize;
    for n in 0..per_term {
        let mut claim = appender.try_claim(body_len, unlimited()).unwrap();
        claim.body().fill(n as u8);
        let after = claim.commit();
        written += 1056;
        assert_eq!(after, written as i64, "position after frame {n}");
    }
    assert_eq!(log.tail(0), Tail::pack(-5, written as u32));
    assert_eq!(log.active_term_count(), 0);

    let refused = appender.try_claim(body_len, unlimited()).unwrap_err();
    assert_eq!(
        refused,
        ClaimError::AdminAction,
        "the frame does not fit: padding and rotation"
    );
    assert_eq!(refused.reason(), "admin-action");
    assert_eq!(log.active_term_count(), 1, "the stream rotated");
    assert_eq!(
        log.tail(1),
        Tail::pack(-4, 0),
        "the next partition holds the next term"
    );
    assert!(
        log.tail(0).raw_term_offset() > T,
        "the full term's tail is past its end"
    );
    assert_eq!(
        log.producer_position().unwrap(),
        i64::from(T),
        "the producer is at the next term's start"
    );

    let mut claim = appender.try_claim(body_len, unlimited()).unwrap();
    claim.body().fill(0xAB);
    assert_eq!(
        claim.commit(),
        i64::from(T) + 1056,
        "the retry lands in the next term"
    );

    let mut headers = Vec::new();
    let bodies = {
        let mut bodies = Vec::new();
        loop {
            let before = reader.position();
            let poll = reader
                .poll(1024, |body, header| {
                    bodies.push(body.to_vec());
                    headers.push(*header);
                })
                .unwrap();
            if poll.position == before {
                break;
            }
        }
        bodies
    };
    assert_eq!(
        bodies.len(),
        per_term + 1,
        "every data frame once, the padding skipped"
    );
    for (n, body) in bodies.iter().take(per_term).enumerate() {
        assert_eq!(body.len(), body_len);
        assert!(body.iter().all(|&b| b == n as u8), "frame {n} body");
    }
    assert!(bodies[per_term].iter().all(|&b| b == 0xAB));
    assert_eq!(headers[0].term_id(), -5);
    assert_eq!(headers[0].term_offset(), 0);
    assert_eq!(
        headers[per_term].term_id(),
        -4,
        "the last frame is in the next term"
    );
    assert_eq!(headers[per_term].term_offset(), 0);
    assert_eq!(reader.position(), i64::from(T) + 1056);
    assert_eq!(headers[0].session_id(), 1);
    assert_eq!(headers[0].stream_id(), 1001);
    assert_eq!(headers[0].flags(), Flags::UNFRAGMENTED);
}

#[test]
#[cfg_attr(miri, ignore)]
fn back_pressure_and_not_connected_at_the_limit() {
    let dir = Dir::new("limit");
    let log = LogBuffers::create(dir.path(), &fields(LogType::Concurrent)).unwrap();
    let mut appender = log.appender().unwrap();
    assert!(!log.is_connected());
    assert_eq!(
        appender.try_claim(8, 0).unwrap_err(),
        ClaimError::NotConnected
    );
    log.set_connected(true).unwrap();
    assert_eq!(
        appender.try_claim(8, 0).unwrap_err(),
        ClaimError::BackPressured
    );
    assert_eq!(appender.position().unwrap(), 0, "nothing was written");
    let claim = appender.try_claim(8, 64).unwrap();
    assert_eq!(claim.commit(), 64);
    assert_eq!(
        appender.try_claim(8, 64).unwrap_err(),
        ClaimError::BackPressured,
        "at the limit"
    );
    let claim = appender.try_claim(8, 65).unwrap();
    assert_eq!(
        claim.commit(),
        128,
        "below the limit, a claim may run past it"
    );
    let too_long = appender.try_claim(MTU as usize, unlimited()).unwrap_err();
    assert_eq!(
        too_long,
        ClaimError::TooLong {
            found: MTU as usize,
            limit: MTU as usize - 32
        }
    );
    assert_eq!(too_long.reason(), "too-long");
    assert!(
        too_long.to_string().contains(concat!(
            cavalry_proto::doc_url!("reference/log-buffer"),
            "#"
        )),
        "{too_long}"
    );
}

#[test]
#[cfg_attr(miri, ignore)]
fn create_then_open_round_trips_and_the_bytes_are_the_specs() {
    let dir = Dir::new("round-trip");
    let fields = fields(LogType::Exclusive);
    let log = LogBuffers::create(dir.path(), &fields).unwrap();
    assert_eq!(log.header(), fields);
    assert_eq!(
        fs::metadata(dir.file(CORRELATION)).unwrap().len(),
        fields.file_length()
    );
    assert_eq!(
        fields.file_length(),
        u64::from(T) * 3 + META_DATA_LENGTH as u64
    );
    assert_eq!(log.tail(0), Tail::pack(-5, 0));
    assert_eq!(log.tail(1), Tail::pack(-7, 0), "two terms back");
    assert_eq!(log.tail(2), Tail::pack(-6, 0), "one term back");
    assert_eq!(log.active_term_count(), 0);
    assert_eq!(log.end_of_stream_position(), NOT_ENDED);
    assert!(!log.is_connected());
    assert_eq!(log.producer_position().unwrap(), 0);

    let publisher = LogBuffers::open(dir.path(), CORRELATION, true).unwrap();
    assert_eq!(publisher.header(), fields);
    let subscriber = LogBuffers::open(dir.path(), CORRELATION, false).unwrap();
    assert_eq!(subscriber.header(), fields);
    let error = subscriber.appender().unwrap_err();
    assert!(
        matches!(error, LogError::Io(_)),
        "a read-only log has no appender: {error}"
    );
    assert!(matches!(
        subscriber.set_connected(true).unwrap_err(),
        LogError::Io(_)
    ));

    let bytes = fs::read(dir.file(CORRELATION)).unwrap();
    let meta = fields.meta_data_offset() as usize;
    assert_eq!(
        &bytes[meta..meta + HEADER_LENGTH],
        &encode_header(&fields)[..],
        "the header bytes are the spec's"
    );
    assert_eq!(
        &bytes[meta + 128..meta + 136],
        &Tail::pack(-5, 0).0.to_le_bytes(),
        "tail 0 at 128"
    );
    assert_eq!(
        &bytes[meta + 256..meta + 264],
        &Tail::pack(-7, 0).0.to_le_bytes(),
        "tail 1 at 256"
    );
    assert_eq!(
        &bytes[meta + 384..meta + 392],
        &Tail::pack(-6, 0).0.to_le_bytes(),
        "tail 2 at 384"
    );
    assert_eq!(
        &bytes[meta + 512..meta + 516],
        &0i32.to_le_bytes(),
        "active term count at 512"
    );
    assert_eq!(
        &bytes[meta + 640..meta + 648],
        &NOT_ENDED.to_le_bytes(),
        "end of stream at 640"
    );
    assert_eq!(
        &bytes[meta + 704..meta + 708],
        &0i32.to_le_bytes(),
        "is connected at 704"
    );
    assert!(bytes[..meta].iter().all(|&b| b == 0), "the terms are zero");
    assert_eq!(fields.positions().max_position(), i64::from(T) << 31);
}

#[test]
#[cfg_attr(miri, ignore)]
fn a_claim_commits_aborts_or_is_aborted_on_drop_and_the_reader_sees_it() {
    let dir = Dir::new("claim");
    let log = LogBuffers::create(dir.path(), &fields(LogType::Concurrent)).unwrap();
    log.set_connected(true).unwrap();
    let mut appender = log.appender().unwrap();
    let mut reader = log.reader(0).unwrap();

    let mut claim = appender.try_claim(5, unlimited()).unwrap();
    claim.body().copy_from_slice(b"hello");
    claim.set_reserved_value(77);
    assert_eq!(claim.position_after(), 64);
    assert_eq!(
        reader
            .poll(8, |_, _| panic!("nothing is committed"))
            .unwrap()
            .fragments,
        0
    );
    assert_eq!(claim.commit(), 64);

    let mut claim = appender.try_claim(3, unlimited()).unwrap();
    claim.body().copy_from_slice(b"bye");
    assert_eq!(claim.abort(), 128);

    {
        let mut claim = appender.try_claim(2, unlimited()).unwrap();
        claim.body().copy_from_slice(b"no");
        // dropped without commit: aborted
    }
    let mut claim = appender.try_claim(4, unlimited()).unwrap();
    claim.body().copy_from_slice(b"last");
    assert_eq!(claim.commit(), 256);

    let mut seen: Vec<(Vec<u8>, DataFrameHeader)> = Vec::new();
    let poll = reader
        .poll(8, |body, header| seen.push((body.to_vec(), *header)))
        .unwrap();
    assert_eq!(
        poll.fragments, 2,
        "the aborted and dropped claims are padding"
    );
    assert_eq!(poll.position, 256);
    assert_eq!(seen[0].0, b"hello");
    assert_eq!(seen[0].1.reserved_value(), 77);
    assert_eq!(seen[0].1.frame_type(), FrameType::Data);
    assert_eq!(seen[0].1.frame_length(), 37);
    assert_eq!(seen[1].0, b"last");
    assert_eq!(seen[1].1.term_offset(), 192);
    assert_eq!(reader.position(), 256);
    assert_eq!(appender.position().unwrap(), 256);
    assert_eq!(log.producer_position().unwrap(), 256);
}

#[test]
#[cfg_attr(miri, ignore)]
fn a_bounded_poll_stops_before_the_first_frame_at_or_past_its_limit() {
    // `spec/log-buffer.md`, "Reading": the bounded read (ADR 0066). Four frames of 64
    // bytes at 0, 64, 128 and 192, the third aborted and so padding, and a fifth
    // claimed at 256 and not committed.
    let dir = Dir::new("bounded");
    let log = LogBuffers::create(dir.path(), &fields(LogType::Concurrent)).unwrap();
    log.set_connected(true).unwrap();
    let mut appender = log.appender().unwrap();
    let mut reader = log.reader(0).unwrap();
    for (n, body) in [b"one..", b"two..", b"three", b"four."].iter().enumerate() {
        let mut claim = appender.try_claim(5, unlimited()).unwrap();
        claim.body().copy_from_slice(*body);
        if n == 2 {
            claim.abort();
        } else {
            claim.commit();
        }
    }
    let open = appender.try_claim(5, unlimited()).unwrap();
    let mut seen: Vec<Vec<u8>> = Vec::new();
    let mut poll = |reader: &mut cavalry_shm::log::TermReader, limit: i64, fragments: usize| {
        let before = seen.len();
        let poll = reader
            .bounded_poll(limit, fragments, |body, _| seen.push(body.to_vec()))
            .unwrap();
        assert_eq!(poll.fragments, seen.len() - before);
        assert_eq!(poll.position, reader.position());
        (poll.fragments, poll.position, seen.last().cloned())
    };

    // A limit at or below the position reads nothing, and the position stays.
    for limit in [i64::MIN, -1, 0] {
        assert_eq!(poll(&mut reader, limit, 8), (0, 0, None));
    }
    // A limit inside a frame: the frame begins below it and is delivered whole.
    assert_eq!(poll(&mut reader, 32, 8), (1, 64, Some(b"one..".to_vec())));
    // A limit at a frame's first byte: that frame is not read.
    assert_eq!(poll(&mut reader, 64, 8), (0, 64, Some(b"one..".to_vec())));
    // One byte past it, and it is.
    assert_eq!(poll(&mut reader, 65, 8), (1, 128, Some(b"two..".to_vec())));
    // A padding frame below the limit is passed and delivers nothing.
    assert_eq!(poll(&mut reader, 192, 8), (0, 192, Some(b"two..".to_vec())));
    // A limit below the position never moves it back.
    assert_eq!(poll(&mut reader, 64, 8), (0, 192, Some(b"two..".to_vec())));
    // The largest limit reads what is committed and stops at the claim that is not.
    assert_eq!(
        poll(&mut reader, i64::MAX, 8),
        (1, 256, Some(b"four.".to_vec()))
    );
    assert_eq!(
        poll(&mut reader, i64::MAX, 8),
        (0, 256, Some(b"four.".to_vec()))
    );
    drop(open);

    // The fragment limit holds under a bound, and a bounded read from the start gives
    // what a read with no bound gives.
    let mut second = log.reader(0).unwrap();
    assert_eq!(poll(&mut second, 1024, 1), (1, 64, Some(b"one..".to_vec())));
    let mut bounded = Vec::new();
    let mut third = log.reader(0).unwrap();
    third
        .bounded_poll(i64::MAX, 64, |body, _| bounded.push(body.to_vec()))
        .unwrap();
    let mut fourth = log.reader(0).unwrap();
    assert_eq!(bounded, drain(&mut fourth));
    assert_eq!(third.position(), fourth.position());
}

#[test]
#[cfg_attr(miri, ignore)]
fn a_bounded_poll_stops_at_the_end_of_a_term_and_goes_on_in_the_next() {
    // A limit past the term's end is the term's end for this read, as for a read with
    // no bound; the next read is in the next term, and its limit is a position there.
    let dir = Dir::new("bounded-term");
    let log = LogBuffers::create(dir.path(), &fields(LogType::Concurrent)).unwrap();
    log.set_connected(true).unwrap();
    let mut appender = log.appender().unwrap();
    let mut reader = log.reader(0).unwrap();
    let body_len = 1000; // frame 1032, aligned 1056
    let per_term = (T / 1056) as usize; // 62 frames, 65472 bytes, 64 left
    for _ in 0..per_term {
        appender.try_claim(body_len, unlimited()).unwrap().commit();
    }
    assert_eq!(
        appender.try_claim(body_len, unlimited()).unwrap_err(),
        ClaimError::AdminAction
    );
    for _ in 0..2 {
        appender.try_claim(body_len, unlimited()).unwrap().commit();
    }
    let term = i64::from(T);

    // A limit in the next term: this read ends at the term's end, past the padding.
    let limit = term + 1056;
    let poll = reader.bounded_poll(limit, 1024, |_, _| {}).unwrap();
    assert_eq!((poll.fragments, poll.position), (per_term, term));
    // The next read is bounded in the next term: one frame begins below the limit.
    let poll = reader.bounded_poll(limit, 1024, |_, _| {}).unwrap();
    assert_eq!((poll.fragments, poll.position), (1, term + 1056));
    let poll = reader.bounded_poll(limit, 1024, |_, _| {}).unwrap();
    assert_eq!((poll.fragments, poll.position), (0, term + 1056));
    // A limit that is the term's end exactly reads to it and not into the next term.
    let mut second = log.reader(0).unwrap();
    let poll = second.bounded_poll(term, 1024, |_, _| {}).unwrap();
    assert_eq!((poll.fragments, poll.position), (per_term, term));
    let poll = second.bounded_poll(term, 1024, |_, _| {}).unwrap();
    assert_eq!((poll.fragments, poll.position), (0, term));
}

#[test]
#[cfg_attr(miri, ignore)]
fn a_bounded_poll_reports_a_corrupt_frame_below_its_limit_and_never_reads_one_at_it() {
    // The bounded read is a loop of its own beside `poll`'s, with a frame check of its
    // own (`spec/frame.md`): a stream that cannot be read is reported, never guessed
    // at. Three frames of 64 bytes, the third's version byte 1, as
    // `a_reader_checks_positions_and_frames` makes them for `poll`.
    let dir = Dir::new("bounded-corrupt");
    let log = LogBuffers::create(dir.path(), &fields(LogType::Concurrent)).unwrap();
    log.set_connected(true).unwrap();
    let mut appender = log.appender().unwrap();
    for _ in 0..3 {
        appender.try_claim(8, unlimited()).unwrap().commit();
    }
    let path = dir.file(CORRELATION);
    let mut bytes = fs::read(&path).unwrap();
    bytes[128 + 4] = 1;
    fs::write(&path, &bytes).unwrap();
    let log = LogBuffers::open(dir.path(), CORRELATION, false).unwrap();
    let mut delivered = 0;

    // The corrupt frame at the limit: the read stops before it, so it is never checked.
    let mut reader = log.reader(0).unwrap();
    let poll = reader.bounded_poll(128, 8, |_, _| delivered += 1).unwrap();
    assert_eq!((poll.fragments, poll.position, delivered), (2, 128, 2));
    // A limit at or below the position reads nothing, whatever frame is there.
    for limit in [i64::MIN, 0, 64, 128] {
        let poll = reader
            .bounded_poll(limit, 8, |_, _| delivered += 1)
            .unwrap();
        assert_eq!((poll.fragments, poll.position, delivered), (0, 128, 2));
    }

    // The corrupt frame below the limit, by one byte or by all of them: the read
    // reports it and the position stays at it.
    for limit in [129, i64::MAX] {
        let error = reader
            .bounded_poll(limit, 8, |_, _| delivered += 1)
            .unwrap_err();
        assert!(matches!(error, LogError::Frame(_)), "{error}");
        assert_eq!(error.reason(), "frame");
        assert!(
            error.to_string().contains("frame rejected (version)"),
            "{error}"
        );
        assert_eq!((reader.position(), delivered), (128, 2));
    }

    // From the start, the two good frames are delivered before the report, as `poll`
    // delivers them.
    let mut reader = log.reader(0).unwrap();
    let error = reader
        .bounded_poll(i64::MAX, 8, |_, _| delivered += 1)
        .unwrap_err();
    assert!(matches!(error, LogError::Frame(_)), "{error}");
    assert_eq!((reader.position(), delivered), (128, 4));
}

#[test]
#[cfg_attr(miri, ignore)]
fn a_controlled_poll_leaves_the_frame_its_handler_aborts_for_the_next_read() {
    // `spec/log-buffer.md`, "Reading": the controlled read (ADR 0114). Five frames of
    // 64 bytes at 0, 64, 128, 192 and 256, the third aborted and so padding, and a
    // sixth claimed at 320 and not committed.
    let dir = Dir::new("controlled");
    let log = LogBuffers::create(dir.path(), &fields(LogType::Concurrent)).unwrap();
    log.set_connected(true).unwrap();
    let mut appender = log.appender().unwrap();
    let mut reader = log.reader(0).unwrap();
    for (n, body) in [b"one..", b"two..", b"three", b"four.", b"five."]
        .iter()
        .enumerate()
    {
        let mut claim = appender.try_claim(5, unlimited()).unwrap();
        claim.body().copy_from_slice(*body);
        if n == 2 {
            claim.abort();
        } else {
            claim.commit();
        }
    }
    let open = appender.try_claim(5, unlimited()).unwrap();
    // Each read is given the actions its handler returns, in order, and `Continue`
    // once they run out; it returns the frames taken, the position, and every body
    // the handler was handed, taken or not.
    let read = |reader: &mut cavalry_shm::log::TermReader,
                actions: &[Action],
                limit_position: i64,
                fragments: usize| {
        let mut handed: Vec<Vec<u8>> = Vec::new();
        let poll = reader
            .controlled_poll(limit_position, fragments, |body, _| {
                handed.push(body.to_vec());
                actions
                    .get(handed.len() - 1)
                    .copied()
                    .unwrap_or(Action::Continue)
            })
            .unwrap();
        assert_eq!(poll.position, reader.position());
        (poll.fragments, poll.position, handed)
    };
    let bodies = |bodies: &[&[u8]]| bodies.iter().map(|body| body.to_vec()).collect::<Vec<_>>();

    // The first frame aborted: nothing is taken and the position does not move.
    assert_eq!(
        read(&mut reader, &[Action::Abort], i64::MAX, 8),
        (0, 0, bodies(&[b"one.."]))
    );
    // The same frame is handed over again. Taken, and the second aborted: the
    // position is the second frame's first byte, and one frame is counted.
    assert_eq!(
        read(&mut reader, &[Action::Continue, Action::Abort], i64::MAX, 8),
        (1, 64, bodies(&[b"one..", b"two.."]))
    );
    // A break takes its frame and ends the read: the frame after it is not handed over.
    assert_eq!(
        read(&mut reader, &[Action::Break], i64::MAX, 8),
        (1, 128, bodies(&[b"two.."]))
    );
    // Padding below a frame that is not taken is passed: the position is the frame's.
    assert_eq!(
        read(&mut reader, &[Action::Abort], i64::MAX, 8),
        (0, 192, bodies(&[b"four."]))
    );
    // A limit position holds as in a bounded read: a frame that begins at or past it
    // is handed to no handler, and one that begins below it is.
    assert_eq!(read(&mut reader, &[], 192, 8), (0, 192, bodies(&[])));
    assert_eq!(
        read(&mut reader, &[Action::Abort], 193, 8),
        (0, 192, bodies(&[b"four."]))
    );
    // The fragment limit counts the frames taken.
    assert_eq!(
        read(&mut reader, &[], i64::MAX, 1),
        (1, 256, bodies(&[b"four."]))
    );
    // A handler that takes every frame reads what is committed and stops at the claim
    // that is not.
    assert_eq!(
        read(&mut reader, &[], i64::MAX, 8),
        (1, 320, bodies(&[b"five."]))
    );
    assert_eq!(read(&mut reader, &[], i64::MAX, 8), (0, 320, bodies(&[])));
    drop(open);

    // With every frame taken and no bound it reads what `poll` reads.
    let mut second = log.reader(0).unwrap();
    let (fragments, position, handed) = read(&mut second, &[], i64::MAX, 64);
    let mut third = log.reader(0).unwrap();
    assert_eq!(handed, drain(&mut third));
    assert_eq!((fragments, position), (handed.len(), third.position()));
}

#[test]
#[cfg_attr(miri, ignore)]
fn a_controlled_poll_ends_at_a_terms_end_and_reports_a_corrupt_frame() {
    // The controlled read is a loop of its own, with its own end of term and its own
    // frame check (`spec/frame.md`), as the bounded read's is.
    let dir = Dir::new("controlled-term");
    let log = LogBuffers::create(dir.path(), &fields(LogType::Concurrent)).unwrap();
    log.set_connected(true).unwrap();
    let mut appender = log.appender().unwrap();
    let mut reader = log.reader(0).unwrap();
    let body_len = 1000; // frame 1032, aligned 1056
    let per_term = (T / 1056) as usize; // 62 frames, 65472 bytes, 64 left
    for _ in 0..per_term {
        appender.try_claim(body_len, unlimited()).unwrap().commit();
    }
    assert_eq!(
        appender.try_claim(body_len, unlimited()).unwrap_err(),
        ClaimError::AdminAction
    );
    appender.try_claim(body_len, unlimited()).unwrap().commit();
    let term = i64::from(T);
    // This read ends at the term's end, past the padding that fills it; the next is
    // in the next term, and a frame aborted there leaves the position at the term's
    // first byte.
    let poll = reader
        .controlled_poll(i64::MAX, 1024, |_, _| Action::Continue)
        .unwrap();
    assert_eq!((poll.fragments, poll.position), (per_term, term));
    let poll = reader
        .controlled_poll(i64::MAX, 1024, |_, _| Action::Abort)
        .unwrap();
    assert_eq!((poll.fragments, poll.position), (0, term));
    let poll = reader
        .controlled_poll(i64::MAX, 1024, |_, _| Action::Break)
        .unwrap();
    assert_eq!((poll.fragments, poll.position), (1, term + 1056));

    // Three frames of 64 bytes, the third's version byte 1: the two good frames are
    // handed over, the third is reported, and the position stays at it.
    let dir = Dir::new("controlled-corrupt");
    let log = LogBuffers::create(dir.path(), &fields(LogType::Concurrent)).unwrap();
    log.set_connected(true).unwrap();
    let mut appender = log.appender().unwrap();
    for _ in 0..3 {
        appender.try_claim(8, unlimited()).unwrap().commit();
    }
    let path = dir.file(CORRELATION);
    let mut bytes = fs::read(&path).unwrap();
    bytes[128 + 4] = 1;
    fs::write(&path, &bytes).unwrap();
    let log = LogBuffers::open(dir.path(), CORRELATION, false).unwrap();
    let mut reader = log.reader(0).unwrap();
    let mut handed = 0;
    let error = reader
        .controlled_poll(i64::MAX, 8, |_, _| {
            handed += 1;
            Action::Continue
        })
        .unwrap_err();
    assert!(matches!(error, LogError::Frame(_)), "{error}");
    assert_eq!((reader.position(), handed), (128, 2));
    // A frame its handler does not take is checked all the same, before the handler
    // sees it: an aborted read of the corrupt frame is the report, not a retry.
    let error = reader
        .controlled_poll(i64::MAX, 8, |_, _| Action::Abort)
        .unwrap_err();
    assert!(matches!(error, LogError::Frame(_)), "{error}");
    assert_eq!(reader.position(), 128);
}

#[test]
#[cfg_attr(miri, ignore)]
fn an_offer_fragments_a_long_message_and_the_reader_reassembles_it() {
    let dir = Dir::new("offer");
    let log = LogBuffers::create(dir.path(), &fields(LogType::Concurrent)).unwrap();
    log.set_connected(true).unwrap();
    let mut appender = log.appender().unwrap();
    let mut reader = log.reader(0).unwrap();
    let max_payload = appender.max_payload_length();
    assert_eq!(max_payload, MTU as usize - 32);
    assert_eq!(appender.max_message_length(), (T / 8) as usize);

    let short: Vec<u8> = (0..100u8).collect();
    assert_eq!(appender.offer(&short, unlimited(), 5).unwrap(), 160);
    let long: Vec<u8> = (0..3000u32).map(|i| (i % 251) as u8).collect();
    let fragments = long.len().div_ceil(max_payload);
    assert_eq!(fragments, 3);
    let framed = 2 * MTU as i64 + ((long.len() - 2 * max_payload + 32).div_ceil(32) * 32) as i64;
    assert_eq!(appender.offer(&long, unlimited(), 9).unwrap(), 160 + framed);
    let too_long = vec![0u8; appender.max_message_length() + 1];
    assert_eq!(
        appender.offer(&too_long, unlimited(), 0).unwrap_err(),
        ClaimError::TooLong {
            found: too_long.len(),
            limit: appender.max_message_length()
        }
    );

    let mut frames: Vec<(Vec<u8>, Flags, i64)> = Vec::new();
    let poll = reader
        .poll(16, |body, header| {
            frames.push((body.to_vec(), header.flags(), header.reserved_value()))
        })
        .unwrap();
    assert_eq!(poll.fragments, 4);
    assert_eq!(frames[0], (short.clone(), Flags::UNFRAGMENTED, 5));
    assert_eq!(frames[1].1, Flags::BEGIN);
    assert_eq!(frames[2].1, Flags::NONE);
    assert_eq!(frames[3].1, Flags::END);
    assert!(frames[1..].iter().all(|(_, _, reserved)| *reserved == 9));
    let reassembled: Vec<u8> = frames[1..]
        .iter()
        .flat_map(|(body, _, _)| body.clone())
        .collect();
    assert_eq!(reassembled, long);
    assert_eq!(frames[1].0.len(), max_payload);
}

#[test]
#[cfg_attr(miri, ignore)]
fn an_exclusive_log_advances_its_tail_with_stores() {
    let dir = Dir::new("exclusive");
    let log = LogBuffers::create(dir.path(), &fields(LogType::Exclusive)).unwrap();
    log.set_connected(true).unwrap();
    let mut appender = log.appender().unwrap();
    let mut reader = log.reader(0).unwrap();
    for n in 0..3u8 {
        let mut claim = appender.try_claim(1, unlimited()).unwrap();
        claim.body()[0] = n;
        claim.commit();
    }
    assert_eq!(
        log.tail(0),
        Tail::pack(-5, 192),
        "the tail is stored after each claim"
    );
    assert_eq!(appender.position().unwrap(), 192);
    assert_eq!(drain(&mut reader), vec![vec![0], vec![1], vec![2]]);

    // Fill the term; the rotation moves the exclusive tail to the next term.
    let per_term = (T / 64) as usize - 3;
    for _ in 0..per_term {
        appender.try_claim(1, unlimited()).unwrap().commit();
    }
    assert_eq!(log.tail(0), Tail::pack(-5, T));
    assert_eq!(
        appender.try_claim(1, unlimited()).unwrap_err(),
        ClaimError::AdminAction
    );
    assert_eq!(log.active_term_count(), 1);
    assert_eq!(appender.position().unwrap(), i64::from(T));
    appender.try_claim(1, unlimited()).unwrap().commit();
    assert_eq!(log.tail(1), Tail::pack(-4, 64));
    assert_eq!(drain(&mut reader).len(), per_term + 1);
    assert_eq!(reader.position(), i64::from(T) + 64);
}

#[test]
#[cfg_attr(miri, ignore)]
fn the_driver_cleans_consumed_terms_before_they_are_reused() {
    let dir = Dir::new("clean");
    let log = LogBuffers::create(dir.path(), &fields(LogType::Concurrent)).unwrap();
    log.set_connected(true).unwrap();
    let mut appender = log.appender().unwrap();
    let mut reader = log.reader(0).unwrap();
    for _ in 0..4 {
        appender.try_claim(8, unlimited()).unwrap().commit();
    }
    assert_eq!(drain(&mut reader).len(), 4);

    // Clean the first two frames: a fresh reader at 0 then sees nothing committed.
    assert_eq!(log.clean(0, 128).unwrap(), 128);
    let mut fresh = log.reader(0).unwrap();
    assert_eq!(
        fresh.poll(8, |_, _| panic!("cleaned")).unwrap().fragments,
        0
    );
    let mut from_two = log.reader(128).unwrap();
    assert_eq!(
        from_two.poll(8, |_, _| {}).unwrap().fragments,
        2,
        "the uncleaned frames remain"
    );
    let bytes = fs::read(dir.file(CORRELATION)).unwrap();
    assert!(
        bytes[..128].iter().all(|&b| b == 0),
        "the cleaned bytes are zero"
    );

    // Cleaning stops at the end of a term and reports where it got to.
    let end_of_term = i64::from(T);
    assert_eq!(
        log.clean(end_of_term - 64, end_of_term + 64).unwrap(),
        end_of_term
    );
    assert_eq!(
        log.clean(end_of_term, end_of_term + 64).unwrap(),
        end_of_term + 64
    );
    assert_eq!(log.clean(256, 256).unwrap(), 256, "nothing to clean");
}

#[test]
#[cfg_attr(miri, ignore)]
fn the_cleaning_finds_how_far_the_frames_are_committed() {
    let dir = Dir::new("committed-to");
    let log = LogBuffers::create(dir.path(), &fields(LogType::Concurrent)).unwrap();
    log.set_connected(true).unwrap();
    let mut appender = log.appender().unwrap();
    for _ in 0..2 {
        appender.try_claim(8, unlimited()).unwrap().commit(); // 0..64..128
    }
    let mut other = log.appender().unwrap();
    let held = other.try_claim(40, unlimited()).unwrap(); // 128..224
    let later = appender.try_claim(8, unlimited()).unwrap().commit(); // 224..288
    assert_eq!(later, 288);

    assert_eq!(log.committed_to(0, 288).unwrap(), 128, "the open claim");
    assert_eq!(
        log.committed_to(128, 288).unwrap(),
        128,
        "and it stays there"
    );
    assert_eq!(
        log.committed_to(0, 64).unwrap(),
        64,
        "no further than asked"
    );
    assert_eq!(
        log.committed_to(0, 32).unwrap(),
        64,
        "the end of the frame that begins below"
    );
    assert_eq!(log.committed_to(64, 64).unwrap(), 64, "nothing to look at");
    held.commit();
    assert_eq!(log.committed_to(128, 288).unwrap(), 288);
    log.clean(224, 288).unwrap();
    assert_eq!(
        log.committed_to(0, 288).unwrap(),
        224,
        "a length of 0 is a claim whose header is not written"
    );

    // It ends with the term, as the cleaning does.
    let term = i64::from(T);
    while appender.position().unwrap() < term {
        let _ = appender
            .try_claim(8, unlimited())
            .map(|claim| claim.commit());
    }
    assert_eq!(log.committed_to(288, 2 * term).unwrap(), term);
}

/// A claim that only the cleaning waits for can be two terms behind, when its partition's
/// tail already says the next term that will use it. It is unblocked all the same, with or
/// without a header, and the padding is of its own term.
#[test]
#[cfg_attr(miri, ignore)]
fn the_driver_unblocks_a_claim_whose_partition_was_rotated_into() {
    for header in [true, false] {
        let dir = Dir::new(&format!("unblock-rotated-{header}"));
        let log = LogBuffers::create(dir.path(), &fields(LogType::Concurrent)).unwrap();
        log.set_connected(true).unwrap();
        let mut appender = log.appender().unwrap();
        let term = i64::from(T);
        appender.try_claim(8, unlimited()).unwrap().commit();
        std::mem::forget(appender.try_claim(8, unlimited()).unwrap()); // 64..128
        while log.active_term_count() < 3 {
            let _ = appender
                .try_claim(8, unlimited())
                .map(|claim| claim.commit());
        }
        assert_eq!(log.tail(0).term_id(), -2, "the first term's partition");
        if !header {
            log.clean(64, 128).unwrap();
        }
        assert_eq!(log.committed_to(64, term).unwrap(), 64);
        assert_eq!(log.unblock(64).unwrap(), UnblockOutcome::Unblocked);
        assert_eq!(log.active_term_count(), 3, "nothing rotated");
        assert_eq!(log.committed_to(64, term).unwrap(), term);
        let bytes = fs::read(dir.file(CORRELATION)).unwrap();
        let padding = DataFrameHeader::parse_within(&bytes[64..96], 64).unwrap();
        assert_eq!((padding.term_id(), padding.term_offset()), (-5, 64));
    }
}

#[test]
#[cfg_attr(miri, ignore)]
fn the_driver_unblocks_a_stale_claim_a_gap_and_the_end_of_a_term() {
    let dir = Dir::new("unblock");
    let log = LogBuffers::create(dir.path(), &fields(LogType::Concurrent)).unwrap();
    log.set_connected(true).unwrap();
    let mut appender = log.appender().unwrap();
    let mut reader = log.reader(0).unwrap();

    // A committed frame at the consumer position: nothing to do.
    appender.try_claim(8, unlimited()).unwrap().commit();
    assert_eq!(log.unblock(0).unwrap(), UnblockOutcome::NoAction);

    // A stale claim: the publisher claimed and never committed (std::mem::forget stands
    // for a dead process).
    let claim = appender.try_claim(8, unlimited()).unwrap();
    std::mem::forget(claim);
    appender.try_claim(8, unlimited()).unwrap().commit();
    assert_eq!(
        drain(&mut reader).len(),
        1,
        "the reader stops at the stale claim"
    );
    assert_eq!(reader.position(), 64);
    assert_eq!(log.unblock(64).unwrap(), UnblockOutcome::Unblocked);
    assert_eq!(
        drain(&mut reader).len(),
        1,
        "the padding is skipped and the later frame delivered"
    );
    assert_eq!(reader.position(), 192);

    // A gap of zeros before a later frame: the tail moved past bytes nobody wrote
    // (another publisher died before its claim header). Simulate with a second appender
    // whose claim is forgotten before the header is visible: we cannot, so clean the
    // frame's header instead.
    appender.try_claim(8, unlimited()).unwrap().commit(); // 192..256
    appender.try_claim(8, unlimited()).unwrap().commit(); // 256..320
    let zeroed = log.clean(192, 256).unwrap();
    assert_eq!(zeroed, 256);
    assert_eq!(
        log.unblock(192).unwrap(),
        UnblockOutcome::Unblocked,
        "a gap of zeros becomes padding"
    );
    assert_eq!(drain(&mut reader).len(), 1);
    assert_eq!(reader.position(), 320);

    // A gap of zeros to the end of the term, with the tail at the end: padding and a
    // rotation.
    let remaining = (T as usize - 320) / 64;
    for _ in 0..remaining {
        appender.try_claim(8, unlimited()).unwrap().commit();
    }
    assert_eq!(log.tail(0), Tail::pack(-5, T));
    assert_eq!(log.clean(320, i64::from(T)).unwrap(), i64::from(T));
    assert_eq!(log.unblock(320).unwrap(), UnblockOutcome::UnblockedToEnd);
    assert_eq!(log.active_term_count(), 1);
    assert_eq!(drain(&mut reader).len(), 0);
    assert_eq!(
        reader.position(),
        i64::from(T),
        "the reader moved over the padding into the next term"
    );

    // The consumer position at the start of the next term while the publisher has not
    // rotated: the driver rotates.
    appender.try_claim(8, unlimited()).unwrap().commit();
    assert_eq!(log.tail(1), Tail::pack(-4, 64));
    assert_eq!(
        log.unblock(i64::from(T) * 2).unwrap(),
        UnblockOutcome::Rotated
    );
    assert_eq!(log.active_term_count(), 2);
    assert_eq!(log.tail(2), Tail::pack(-3, 0));
}

#[test]
#[cfg_attr(miri, ignore)]
fn end_of_stream_and_connection_are_the_drivers() {
    let dir = Dir::new("eos");
    let log = LogBuffers::create(dir.path(), &fields(LogType::Concurrent)).unwrap();
    log.set_connected(true).unwrap();
    let mut appender = log.appender().unwrap();
    appender.try_claim(8, unlimited()).unwrap().commit();
    let mut reader = log.reader(0).unwrap();
    assert!(!reader.is_end_of_stream());
    log.set_end_of_stream_position(log.producer_position().unwrap())
        .unwrap();
    assert_eq!(log.end_of_stream_position(), 64);
    assert!(
        !reader.is_end_of_stream(),
        "not until the reader gets there"
    );
    drain(&mut reader);
    assert!(reader.is_end_of_stream());
    log.set_connected(false).unwrap();
    assert!(!log.is_connected());
}

#[test]
#[cfg_attr(miri, ignore)]
fn a_reader_checks_positions_and_frames() {
    let dir = Dir::new("reader-checks");
    let log = LogBuffers::create(dir.path(), &fields(LogType::Concurrent)).unwrap();
    log.set_connected(true).unwrap();
    let mut appender = log.appender().unwrap();
    for _ in 0..3 {
        appender.try_claim(8, unlimited()).unwrap().commit();
    }
    let error = log.reader(33).unwrap_err();
    assert!(
        matches!(error, LogError::Position { found: 33, .. }),
        "{error}"
    );
    assert_eq!(error.reason(), "position");
    assert!(matches!(
        log.reader(-32).unwrap_err(),
        LogError::Position { .. }
    ));
    assert!(matches!(
        log.reader(i64::from(T) << 31).unwrap_err(),
        LogError::Position { .. }
    ));

    let mut reader = log.reader(0).unwrap();
    reader.seek(64).unwrap();
    assert!(matches!(
        reader.seek(0).unwrap_err(),
        LogError::Position {
            found: 0,
            current: 64,
            ..
        }
    ));
    assert!(matches!(
        reader.seek(100).unwrap_err(),
        LogError::Position { found: 100, .. }
    ));
    assert!(
        matches!(
            reader.seek(i64::from(T) + 32).unwrap_err(),
            LogError::Position { .. }
        ),
        "beyond the end of the current term"
    );
    reader.seek(i64::from(T)).unwrap();
    reader.seek(i64::from(T) + 32).unwrap();
    let mut reader = log.reader(64).unwrap();
    assert_eq!(
        reader.poll(8, |_, _| {}).unwrap(),
        cavalry_shm::log::Poll {
            position: 192,
            fragments: 2
        }
    );

    // A corrupt frame: the version byte of the third frame is 1. The reader reports it
    // and stays there.
    let path = dir.file(CORRELATION);
    let mut bytes = fs::read(&path).unwrap();
    bytes[128 + 4] = 1;
    fs::write(&path, &bytes).unwrap();
    let log = LogBuffers::open(dir.path(), CORRELATION, false).unwrap();
    let mut reader = log.reader(0).unwrap();
    let error = reader.poll(8, |_, _| {}).unwrap_err();
    assert!(matches!(error, LogError::Frame(_)), "{error}");
    assert_eq!(error.reason(), "frame");
    assert!(
        error.to_string().contains("frame rejected (version)"),
        "{error}"
    );
    assert_eq!(reader.position(), 128, "the two good frames were delivered");
}

#[test]
#[cfg_attr(miri, ignore)]
fn a_block_holds_whole_committed_frames_up_to_the_limit_and_stops_at_a_claim() {
    let dir = Dir::new("block");
    let log = LogBuffers::create(dir.path(), &fields(LogType::Concurrent)).unwrap();
    log.set_connected(true).unwrap();
    let mut appender = log.appender().unwrap();
    let mut reader = log.reader(0).unwrap();

    let empty = reader.block(usize::MAX).unwrap();
    assert!(empty.is_empty() && !empty.padding && empty.bytes.is_empty());
    assert_eq!((empty.position, empty.end()), (0, 0));
    assert!(empty.uncommitted, "the scan ended at a frame not committed");

    for n in 0..3u8 {
        let mut claim = appender.try_claim(5, unlimited()).unwrap();
        claim.body().copy_from_slice(&[n; 5]);
        claim.commit(); // frame 37, aligned 64
    }
    let mut claim = appender.try_claim(5, unlimited()).unwrap();
    claim.body().copy_from_slice(b"later");

    let file = fs::read(dir.file(CORRELATION)).unwrap();
    let block = reader.block(usize::MAX).unwrap();
    assert_eq!(
        (block.position, block.length, block.padding),
        (0, 192, false)
    );
    assert_eq!(block.bytes, &file[..192], "three frames, headers included");
    assert_eq!(block.end(), 192);
    assert!(block.uncommitted, "the scan ended at the claim");
    assert_eq!(reader.position(), 0, "the position moves only on seek");
    assert_eq!(
        reader.block(100).unwrap().length,
        64,
        "the second frame does not fit"
    );
    assert!(
        !reader.block(100).unwrap().uncommitted && !reader.block(128).unwrap().uncommitted,
        "a block that ended for its limit did not reach a frame not committed"
    );
    assert_eq!(reader.block(128).unwrap().length, 128);
    assert_eq!(
        reader.block(0).unwrap().length,
        64,
        "the first frame is always taken"
    );

    assert_eq!(claim.commit(), 256);
    let block = reader.block(usize::MAX).unwrap();
    assert_eq!(block.length, 256);
    assert_eq!(&block.bytes[192 + 32..192 + 37], b"later");
    assert_eq!(
        format!("{block:?}"),
        "Block { position: 0, length: 256, padding: false }"
    );
    let end = block.end();
    reader.seek(end).unwrap();
    assert!(reader.block(usize::MAX).unwrap().is_empty());
}

#[test]
#[cfg_attr(miri, ignore)]
fn a_padding_frame_is_a_block_of_its_own_and_the_next_block_is_in_the_next_term() {
    let dir = Dir::new("block-padding");
    let log = LogBuffers::create(dir.path(), &fields(LogType::Concurrent)).unwrap();
    log.set_connected(true).unwrap();
    let mut appender = log.appender().unwrap();
    let mut reader = log.reader(0).unwrap();

    let body_len = 1000; // frame 1032, aligned 1056
    let per_term = (T / 1056) as usize; // 62 frames, 65472 bytes, 64 left
    for n in 0..per_term {
        let mut claim = appender.try_claim(body_len, unlimited()).unwrap();
        claim.body().fill(n as u8);
        claim.commit();
    }
    assert_eq!(
        appender.try_claim(body_len, unlimited()).unwrap_err(),
        ClaimError::AdminAction,
        "the frame does not fit: padding and rotation"
    );
    let mut claim = appender.try_claim(body_len, unlimited()).unwrap();
    claim.body().fill(0xAB);
    assert_eq!(claim.commit(), i64::from(T) + 1056);

    let file = fs::read(dir.file(CORRELATION)).unwrap();
    let data = reader.block(usize::MAX).unwrap();
    assert_eq!(
        (data.position, data.length, data.padding),
        (0, 65472, false)
    );
    assert_eq!(
        data.bytes,
        &file[..65472],
        "the block stops before the padding"
    );
    assert!(
        !data.uncommitted,
        "it ended at a padding frame, which is committed"
    );
    reader.seek(data.end()).unwrap();

    let padding = reader.block(usize::MAX).unwrap();
    assert_eq!(padding.position, 65472);
    assert!(padding.padding);
    assert_eq!(padding.bytes.len(), 32, "a padding frame's header alone");
    assert_eq!(padding.bytes, &file[65472..65472 + 32]);
    assert_eq!(padding.length, 64, "its aligned length in the stream");
    assert_eq!(padding.end(), i64::from(T));
    assert!(!padding.uncommitted, "more is committed in the next term");
    assert_eq!(
        &padding.bytes[..4],
        &64i32.to_le_bytes(),
        "the padding frame's length"
    );
    reader.seek(padding.end()).unwrap();

    let next = reader.block(usize::MAX).unwrap();
    assert_eq!(
        (next.position, next.length, next.padding),
        (i64::from(T), 1056, false)
    );
    assert!(next.uncommitted, "this one reaches as far as is committed");
    assert_eq!(
        next.bytes,
        &file[T as usize..T as usize + 1056],
        "the next term's first frame"
    );
    assert_eq!(next.bytes[32], 0xAB);
}

#[test]
#[cfg_attr(miri, ignore)]
fn a_block_stops_at_a_bad_frame_and_at_its_limit_without_reading_past_it() {
    let dir = Dir::new("block-checks");
    let log = LogBuffers::create(dir.path(), &fields(LogType::Concurrent)).unwrap();
    log.set_connected(true).unwrap();
    let mut appender = log.appender().unwrap();
    for _ in 0..3 {
        appender.try_claim(8, unlimited()).unwrap().commit();
    }
    // The version byte of the third frame is 1: the block from 0 is refused, and the
    // block from 0 with a limit of two frames never reads the third.
    let path = dir.file(CORRELATION);
    let mut bytes = fs::read(&path).unwrap();
    bytes[128 + 4] = 1;
    fs::write(&path, &bytes).unwrap();
    let log = LogBuffers::open(dir.path(), CORRELATION, false).unwrap();
    let reader = log.reader(0).unwrap();
    let error = reader.block(usize::MAX).unwrap_err();
    assert!(matches!(error, LogError::Frame(_)), "{error}");
    assert!(
        error.to_string().contains("frame rejected (version)"),
        "{error}"
    );
    assert_eq!(reader.position(), 0);
    assert_eq!(reader.block(128).unwrap().length, 128);
    let reader = log.reader(128).unwrap();
    assert!(matches!(
        reader.block(usize::MAX).unwrap_err(),
        LogError::Frame(_)
    ));
}

/// A valid file whose metadata header is then changed by `patch`, for the header checks.
fn log_with_header(dir: &Dir, patch: impl FnOnce(&mut [u8])) {
    let log = LogBuffers::create(dir.path(), &fields(LogType::Concurrent)).unwrap();
    drop(log);
    let path = dir.file(CORRELATION);
    let mut bytes = fs::read(&path).unwrap();
    let meta = bytes.len() - META_DATA_LENGTH;
    patch(&mut bytes[meta..meta + HEADER_LENGTH]);
    fs::write(&path, bytes).unwrap();
}

#[test]
#[cfg_attr(miri, ignore)]
fn a_reader_rejects_a_bad_file_by_name() {
    let dir = Dir::new("rejects");
    let open = |dir: &Dir| LogBuffers::open(dir.path(), CORRELATION, false).unwrap_err();

    fs::create_dir_all(dir.path().join("publications")).unwrap();
    fs::write(dir.file(CORRELATION), [0u8; 100]).unwrap();
    assert_eq!(open(&dir).reason(), "too-short");
    fs::remove_file(dir.file(CORRELATION)).unwrap();

    log_with_header(&dir, |h| h[..8].copy_from_slice(&[0; 8]));
    assert_eq!(open(&dir).reason(), "not-ready");
    fs::remove_file(dir.file(CORRELATION)).unwrap();

    log_with_header(&dir, |h| h[..8].copy_from_slice(b"CVLYCNTR"));
    let error = open(&dir);
    assert_eq!(error.reason(), "magic");
    assert!(error.to_string().contains("43564c59434e5452"), "{error}");
    fs::remove_file(dir.file(CORRELATION)).unwrap();

    for (name, patch) in [
        (
            "version",
            Box::new(|h: &mut [u8]| h[8] = 2) as Box<dyn Fn(&mut [u8])>,
        ),
        ("type", Box::new(|h: &mut [u8]| h[12] = 3)),
        (
            "term-length",
            Box::new(|h: &mut [u8]| h[28..32].copy_from_slice(&100_000i32.to_le_bytes())),
        ),
        (
            "mtu",
            Box::new(|h: &mut [u8]| h[32..36].copy_from_slice(&1400i32.to_le_bytes())),
        ),
        (
            "window",
            Box::new(|h: &mut [u8]| h[36..40].copy_from_slice(&0i32.to_le_bytes())),
        ),
        ("frame-header", Box::new(|h: &mut [u8]| h[64 + 6] = 0)),
    ] {
        log_with_header(&dir, |h| patch(h));
        let error = open(&dir);
        assert_eq!(error.reason(), name, "{error}");
        assert!(
            error.to_string().contains(concat!(
                cavalry_proto::doc_url!("reference/log-buffer"),
                "#"
            )),
            "{error}"
        );
        fs::remove_file(dir.file(CORRELATION)).unwrap();
    }

    // The metadata page is the file's last 4096 bytes, so a header whose term length
    // disagrees with the file's length is `length`: here a header for 128 KiB terms in a
    // file sized for 64 KiB terms.
    log_with_header(&dir, |h| {
        h[28..32].copy_from_slice(&(2 * T as i32).to_le_bytes())
    });
    let error = open(&dir);
    let full = u64::from(T) * 3 + META_DATA_LENGTH as u64;
    assert!(
        matches!(error, LogError::Length { found, needed } if found == full && needed == full + 3 * u64::from(T)),
        "{error}"
    );
    assert_eq!(error.reason(), "length");
    fs::remove_file(dir.file(CORRELATION)).unwrap();

    // A file padded or truncated after creation no longer ends with its header, so it
    // reads as not ready: the header is found from the file's size.
    let log = LogBuffers::create(dir.path(), &fields(LogType::Concurrent)).unwrap();
    drop(log);
    let path = dir.file(CORRELATION);
    fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(full + 4096)
        .unwrap();
    assert_eq!(open(&dir).reason(), "not-ready");
    fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(full - 4096)
        .unwrap();
    assert_eq!(
        open(&dir).reason(),
        "not-ready",
        "truncated, the last page is term bytes"
    );
    fs::remove_file(&path).unwrap();
    let log = LogBuffers::create(dir.path(), &fields(LogType::Concurrent)).unwrap();
    drop(log);

    let error = LogBuffers::create(dir.path(), &fields(LogType::Concurrent)).unwrap_err();
    assert_eq!(
        error.reason(),
        "io",
        "a log that exists is not recreated: {error}"
    );
    assert!(
        error
            .to_string()
            .contains(cavalry_proto::doc_url!("reference/log-buffer", "file")),
        "{error}"
    );
}

#[test]
#[cfg_attr(miri, ignore)]
fn header_fields_are_checked_in_the_specs_order() {
    let new =
        |term, mtu, window| HeaderFields::new(LogType::Concurrent, 1, 0, term, mtu, window, 1, 2);
    assert_eq!(new(100_000, 1408, 64).unwrap_err().reason(), "term-length");
    assert_eq!(new(T, 1400, 64).unwrap_err().reason(), "mtu");
    assert_eq!(new(T, 32, 64).unwrap_err().reason(), "mtu");
    assert_eq!(new(T, 65536, 64).unwrap_err().reason(), "mtu");
    assert_eq!(new(T, 1408, 0).unwrap_err().reason(), "window");
    assert_eq!(new(T, 1408, T / 2 + 1).unwrap_err().reason(), "window");
    assert_eq!(
        new(100_000, 1400, 0).unwrap_err().reason(),
        "term-length",
        "term-length comes first"
    );
    let fields = new(T, 1408, 1).unwrap();
    assert_eq!(fields.max_payload_length(), 1376);
    assert_eq!(fields.max_message_length(), T / 8);
    assert_eq!(
        HeaderFields::new(LogType::Concurrent, 1, 0, 1 << 30, 1408, 1, 1, 2)
            .unwrap()
            .max_message_length(),
        16 << 20
    );
    assert_eq!(fields.term_buffer_offset(2), 2 * u64::from(T));
    assert_eq!(PARTITION_COUNT, 3);
}

#[test]
#[cfg_attr(miri, ignore)]
fn every_error_names_the_page_that_explains_it() {
    let errors = [
        LogError::TooShort { given: 1 },
        LogError::NotReady,
        LogError::Magic {
            found: *b"CVLYCNTR",
        },
        LogError::Version { found: 1 },
        LogError::Type { found: 2 },
        LogError::TermLength { found: 100 },
        LogError::Mtu { found: 1400 },
        LogError::Window {
            found: 0,
            term_length: T,
        },
        LogError::FrameHeader,
        LogError::Length {
            found: 1,
            needed: 2,
        },
        LogError::Changed,
        LogError::Position {
            found: 33,
            current: 0,
            limit: 64,
        },
        LogError::Tail {
            found: 1,
            expected: 2,
        },
        LogError::Frame(cavalry_proto::frame::FrameError::Version { found: 1 }),
        LogError::TooLong { found: 5, limit: 4 },
        LogError::Io(std::io::Error::other("refused")),
    ];
    let reasons: Vec<&str> = errors.iter().map(LogError::reason).collect();
    assert_eq!(
        reasons,
        [
            "too-short",
            "not-ready",
            "magic",
            "version",
            "type",
            "term-length",
            "mtu",
            "window",
            "frame-header",
            "length",
            "changed",
            "position",
            "tail",
            "frame",
            "too-long",
            "io"
        ]
    );
    for error in &errors {
        let message = error.to_string();
        assert!(
            message.contains(&format!("({})", error.reason())),
            "{message}"
        );
        assert!(
            message.contains(concat!(cavalry_proto::doc_url!(), "reference/")),
            "{message}"
        );
    }
    for error in [
        ClaimError::NotConnected,
        ClaimError::BackPressured,
        ClaimError::AdminAction,
        ClaimError::MaxPositionExceeded,
        ClaimError::TooLong { found: 1, limit: 0 },
    ] {
        let message = error.to_string();
        assert!(
            message.contains(&format!("({})", error.reason())),
            "{message}"
        );
        assert!(
            message.ends_with(cavalry_proto::doc_url!(
                "reference/log-buffer",
                "claim-commit-and-abort"
            )),
            "{message}"
        );
    }
}

// ---- the replayer's writer (ADR 0030) ------------------------------------------------

/// The bytes a recording holds from `from` to the end of what is committed: every
/// block's bytes in stream order, a padding frame as its header and zeros to its
/// aligned length, as a segment file holds them (`spec/durable-log.md`, "Segment files").
fn record(log: &LogBuffers, from: i64) -> Vec<u8> {
    let mut reader = log.reader(from).unwrap();
    let mut out = Vec::new();
    loop {
        let block = reader.block(usize::MAX).unwrap();
        if block.is_empty() {
            return out;
        }
        out.extend_from_slice(block.bytes);
        if block.padding {
            out.resize(out.len() + block.length - block.bytes.len(), 0);
        }
        reader.seek(block.end()).unwrap();
    }
}

/// Every committed frame from `reader`: the body and its header.
fn drain_with_headers(
    reader: &mut cavalry_shm::log::TermReader,
) -> Vec<(Vec<u8>, DataFrameHeader)> {
    let mut frames = Vec::new();
    loop {
        let before = reader.position();
        let poll = reader
            .poll(64, |body, header| frames.push((body.to_vec(), *header)))
            .unwrap();
        if poll.position == before {
            return frames;
        }
    }
}

/// The replay's log: another correlation id, session and stream than the recording's.
fn replay_fields() -> HeaderFields {
    HeaderFields::new(LogType::Exclusive, 77, -5, T, MTU, T / 2, 9, 2001).unwrap()
}

/// Writes all of `recorded` through `writer`, as the replayer does block by block, and
/// returns how many bytes of the stream it consumed.
fn replay_all(writer: &mut cavalry_shm::log::TermWriter, recorded: &[u8]) -> usize {
    let mut consumed = 0;
    while consumed < recorded.len() {
        let step = writer.write(&recorded[consumed..], unlimited()).unwrap();
        assert!(step > 0, "no progress at {consumed}");
        consumed += step;
    }
    consumed
}

/// The full case first: a recording of two terms with a fragmented message, reserved
/// values and the padding frame at the first term's end, replayed from its start into a
/// log created at 0; a reader of the replay sees every frame at the recording's
/// position with its flags and reserved value, the replay's session and stream ids in
/// the header, and the replay rotated as the publisher did.
#[test]
#[cfg_attr(miri, ignore)]
fn a_replay_writer_copies_recorded_frames_at_the_recordings_positions() {
    let dir = Dir::new("replay-writer");
    let source = LogBuffers::create(dir.path(), &fields(LogType::Exclusive)).unwrap();
    source.set_connected(true).unwrap();
    let mut appender = source.appender().unwrap();
    let body_len = 1000; // frame 1032, aligned 1056: 62 per term and 64 bytes of padding
    let per_term = (T / 1056) as usize;
    for n in 0..per_term {
        let message = vec![n as u8; body_len];
        appender.offer(&message, unlimited(), n as i64 * 7).unwrap();
    }
    // A message of three fragments goes into the next term, after the padding.
    let long = (0..3000u32).map(|i| i as u8).collect::<Vec<_>>();
    let end = loop {
        match appender.offer(&long, unlimited(), -1) {
            Ok(after) => break after,
            Err(ClaimError::AdminAction) => continue,
            Err(error) => panic!("{error}"),
        }
    };
    assert_eq!(source.active_term_count(), 1);
    let recorded = record(&source, 0);
    assert_eq!(
        recorded.len() as i64,
        end,
        "the recording is the stream's bytes"
    );
    let mut expected = source.reader(0).unwrap();
    let expected = drain_with_headers(&mut expected);
    assert_eq!(expected.len(), per_term + 3);

    let replay = LogBuffers::create_at(dir.path(), &replay_fields(), 0).unwrap();
    assert_eq!(replay.producer_position().unwrap(), 0);
    let mut writer = replay.writer(1, 1001).unwrap();
    assert_eq!(writer.position(), 0);
    assert_eq!(writer.term_length(), T);
    assert_eq!(writer.mtu_length(), MTU);
    assert_eq!(replay_all(&mut writer, &recorded), recorded.len());
    assert_eq!(writer.position(), end);
    assert_eq!(replay.producer_position().unwrap(), end);
    assert_eq!(
        replay.active_term_count(),
        1,
        "the replay rotated as the publisher did"
    );
    assert_eq!(replay.tail(0), Tail::pack(-5, T));
    assert_eq!(replay.tail(1), Tail::pack(-4, (end - i64::from(T)) as u32));

    let mut reader = replay.reader(0).unwrap();
    let got = drain_with_headers(&mut reader);
    assert_eq!(got.len(), expected.len());
    for (i, ((body, header), (want_body, want))) in got.iter().zip(&expected).enumerate() {
        assert_eq!(body, want_body, "frame {i}: body");
        assert_eq!(
            header.frame_length(),
            want.frame_length(),
            "frame {i}: length"
        );
        assert_eq!(
            header.term_offset(),
            want.term_offset(),
            "frame {i}: term offset"
        );
        assert_eq!(header.term_id(), want.term_id(), "frame {i}: term id");
        assert_eq!(header.flags(), want.flags(), "frame {i}: flags");
        assert_eq!(
            header.reserved_value(),
            want.reserved_value(),
            "frame {i}: reserved"
        );
        assert_eq!(header.session_id(), 9, "frame {i}: the replay's session");
        assert_eq!(header.stream_id(), 2001, "frame {i}: the replay's stream");
    }
    assert_eq!(
        reader.position(),
        end,
        "the reader's positions are the recording's"
    );
    let file = fs::read(dir.file(77)).unwrap();
    assert_eq!(
        &file[T as usize - 64..T as usize - 64 + 4],
        &64i32.to_le_bytes(),
        "the padding frame was written as padding"
    );
    assert_eq!(
        &file[T as usize - 64 + 6..T as usize - 64 + 8],
        &0u16.to_le_bytes()
    );
}

/// A log created at a position starts there: the active term count, the three tails
/// and the producer position are the position's, a reader at the position reads what a
/// writer puts there, and the rotations out of that term and the next find the tails
/// they expect. A position that is not a multiple of 32 from 0 to below the largest is
/// refused with nothing created.
#[test]
#[cfg_attr(miri, ignore)]
fn a_replay_log_created_at_a_position_starts_there() {
    let dir = Dir::new("replay-create-at");
    for bad in [-32, 33, i64::from(T) << 31] {
        let error = LogBuffers::create_at(dir.path(), &replay_fields(), bad).unwrap_err();
        assert!(
            matches!(error, LogError::Position { found, .. } if found == bad),
            "{error}"
        );
        assert!(!dir.file(77).exists(), "nothing created for {bad}");
    }
    // The recording: a term and a bit, so that the replay starts in term 1.
    let source = LogBuffers::create(dir.path(), &fields(LogType::Exclusive)).unwrap();
    source.set_connected(true).unwrap();
    let mut appender = source.appender().unwrap();
    let start = i64::from(T) + 64;
    let mut position = 0;
    let mut n = 0u8;
    while position < i64::from(T) * 2 + 192 {
        match appender.offer(&[n; 32], unlimited(), 0) {
            Ok(after) => {
                position = after;
                n = n.wrapping_add(1);
            }
            Err(ClaimError::AdminAction) => {}
            Err(error) => panic!("{error}"),
        }
    }
    let end = position;
    let recorded = record(&source, start);

    let replay = LogBuffers::create_at(dir.path(), &replay_fields(), start).unwrap();
    assert_eq!(replay.active_term_count(), 1);
    assert_eq!(
        replay.tail(1),
        Tail::pack(-4, 64),
        "the position's term at its offset"
    );
    assert_eq!(
        replay.tail(2),
        Tail::pack(-6, 0),
        "three back from the term that follows"
    );
    assert_eq!(
        replay.tail(0),
        Tail::pack(-5, 0),
        "three back from the term after that"
    );
    assert_eq!(replay.producer_position().unwrap(), start);
    let mut writer = replay.writer(1, 1001).unwrap();
    assert_eq!(writer.position(), start);
    assert_eq!(replay_all(&mut writer, &recorded), recorded.len());
    assert_eq!(writer.position(), end);
    assert_eq!(
        replay.active_term_count(),
        2,
        "rotated out of term 1 into term 2"
    );
    assert_eq!(replay.tail(2), Tail::pack(-3, 192));

    let mut want = source.reader(start).unwrap();
    let want = drain_with_headers(&mut want);
    let mut reader = replay.reader(start).unwrap();
    let got = drain_with_headers(&mut reader);
    assert_eq!(got.len(), want.len());
    for ((body, header), (want_body, want)) in got.iter().zip(&want) {
        assert_eq!(body, want_body);
        assert_eq!(header.term_offset(), want.term_offset());
        assert_eq!(header.term_id(), want.term_id());
    }
    assert_eq!(reader.position(), end);
}

/// The writer stops at the publication limit, at a slice that ends inside a frame, and
/// counts a last frame's alignment padding the slice cut off; each stop leaves the
/// position where the next call continues.
#[test]
#[cfg_attr(miri, ignore)]
fn a_replay_writer_stops_at_the_limit_and_at_a_partial_frame() {
    let dir = Dir::new("replay-writer-limit");
    let source = LogBuffers::create(dir.path(), &fields(LogType::Exclusive)).unwrap();
    source.set_connected(true).unwrap();
    let mut appender = source.appender().unwrap();
    for n in 0..4u8 {
        appender.offer(&[n; 32], unlimited(), 0).unwrap(); // 64 bytes each
    }
    appender.offer(&[9u8; 40], unlimited(), 0).unwrap(); // frame 72, aligned 96
    let recorded = record(&source, 0);
    assert_eq!(recorded.len(), 256 + 96);

    let replay = LogBuffers::create_at(dir.path(), &replay_fields(), 0).unwrap();
    let mut writer = replay.writer(1, 1001).unwrap();
    assert_eq!(
        writer.write(&recorded, 128).unwrap(),
        128,
        "frames at 0 and 64, not 128"
    );
    assert_eq!(writer.position(), 128);
    assert_eq!(
        writer.write(&recorded[128..], 128).unwrap(),
        0,
        "at the limit"
    );
    assert_eq!(
        writer.write(&recorded[128..200], unlimited()).unwrap(),
        64,
        "a cut frame waits"
    );
    assert_eq!(writer.position(), 192);
    assert_eq!(writer.write(&recorded[192..], 256).unwrap(), 64);
    // The last frame's 72 bytes with 8 of its 24 padding bytes: counted whole.
    assert_eq!(
        writer.write(&recorded[256..256 + 80], unlimited()).unwrap(),
        96
    );
    assert_eq!(writer.position(), 352);
    assert_eq!(
        writer.write(&recorded[352..], unlimited()).unwrap(),
        0,
        "nothing left"
    );
    let mut reader = replay.reader(0).unwrap();
    let got = drain(&mut reader);
    assert_eq!(got.len(), 5);
    assert_eq!(got[4], vec![9u8; 40]);
}

/// A recorded frame whose header is not its position's or its recording's is refused
/// by name, with nothing of it written and the frames before it kept, as is one that
/// fails a check of spec/frame.md; the writer stays at the frame, so a corrected
/// recording continues there.
#[test]
#[cfg_attr(miri, ignore)]
fn a_replay_writer_refuses_a_frame_that_does_not_match_its_position_or_recording() {
    let dir = Dir::new("replay-writer-mismatch");
    let source = LogBuffers::create(dir.path(), &fields(LogType::Exclusive)).unwrap();
    source.set_connected(true).unwrap();
    let mut appender = source.appender().unwrap();
    for n in 0..3u8 {
        appender.offer(&[n; 32], unlimited(), 0).unwrap();
    }
    let recorded = record(&source, 0);
    let replay = LogBuffers::create_at(dir.path(), &replay_fields(), 0).unwrap();
    let mut writer = replay.writer(1, 1001).unwrap();
    let poison = |at: usize, bytes: &[u8]| {
        let mut copy = recorded.clone();
        copy[64 + at..64 + at + bytes.len()].copy_from_slice(bytes);
        copy
    };
    let cases: [(Vec<u8>, &str); 5] = [
        (poison(8, &128i32.to_le_bytes()), "term offset"),
        (poison(20, &(-4i32).to_le_bytes()), "term id"),
        (poison(12, &2i32.to_le_bytes()), "session id"),
        (poison(16, &1002i32.to_le_bytes()), "stream id"),
        (poison(4, &[1u8]), "version"),
    ];
    assert_eq!(writer.write(&recorded[..64], unlimited()).unwrap(), 64);
    for (bytes, what) in &cases {
        let error = writer.write(&bytes[64..], unlimited()).unwrap_err();
        assert_eq!(error.reason(), "frame", "{what}: {error}");
        match &error {
            LogError::Mismatch { field, .. } => assert_eq!(field, what),
            LogError::Frame(_) => assert_eq!(*what, "version"),
            other => panic!("{what}: {other}"),
        }
        assert!(
            error
                .to_string()
                .contains(concat!(cavalry_proto::doc_url!(), "reference/")),
            "{error}"
        );
        assert_eq!(
            writer.position(),
            64,
            "{what}: the first frame went, the second did not"
        );
    }
    assert_eq!(writer.write(&recorded[64..], unlimited()).unwrap(), 128);
    let mut reader = replay.reader(0).unwrap();
    assert_eq!(
        drain(&mut reader),
        vec![vec![0; 32], vec![1; 32], vec![2; 32]]
    );
}

/// The writer needs a writable log of type 1.
#[test]
#[cfg_attr(miri, ignore)]
fn a_replay_writer_needs_an_exclusive_writable_log() {
    let dir = Dir::new("replay-writer-type");
    let concurrent = LogBuffers::create(dir.path(), &fields(LogType::Concurrent)).unwrap();
    let error = concurrent.writer(1, 1001).unwrap_err();
    assert_eq!(error.reason(), "type", "{error}");
    let replay = LogBuffers::create(dir.path(), &replay_fields()).unwrap();
    assert!(replay.writer(1, 1001).is_ok());
    let read_only = LogBuffers::open(dir.path(), 77, false).unwrap();
    let error = read_only.writer(1, 1001).unwrap_err();
    assert_eq!(error.reason(), "io", "{error}");
}

// ---- images: `spec/log-buffer.md`, version 1; `spec/udp.md`, "The receiver" (ADR 0040) ----

fn image_fields() -> HeaderFields {
    HeaderFields::new_image(CORRELATION, -5, T, MTU, T / 4, 7, 1001).unwrap()
}

/// One data frame's bytes as a checked datagram yields them: header, body, padding.
fn wire_frame(term_offset: i32, term_id: i32, body: &[u8]) -> Vec<u8> {
    let frame_length = 32 + body.len();
    let aligned = (frame_length + 31) & !31;
    let mut bytes = vec![0u8; aligned];
    DataFrameHeader::new(FrameType::Data, Flags::UNFRAGMENTED, frame_length)
        .unwrap()
        .with_term_offset(term_offset)
        .with_session_id(7)
        .with_stream_id(1001)
        .with_term_id(term_id)
        .write(&mut bytes)
        .unwrap();
    bytes[32..frame_length].copy_from_slice(body);
    bytes
}

#[test]
#[cfg_attr(miri, ignore)]
fn an_image_is_created_under_images_and_read_back_as_one() {
    let dir = Dir::new("image-create");
    let log = LogBuffers::create(dir.path(), &image_fields()).unwrap();
    assert!(dir.path().join("images").join("42.logbuffer").is_file());
    assert_eq!(log.header().log_type(), LogType::Image);
    assert_eq!(log.header().receiver_window_length(), T / 4);
    assert_eq!(log.header().version(), 1);
    drop(log);
    let opened = LogBuffers::open_image(dir.path(), CORRELATION, false).unwrap();
    assert_eq!(opened.header(), image_fields());
    let named =
        LogBuffers::open_named(dir.path(), LogDirectory::Images, CORRELATION, false).unwrap();
    assert_eq!(named.header(), image_fields());
    assert_eq!(
        cavalry_shm::log::layout::parse_file_name(b"images/42.logbuffer"),
        Some((LogDirectory::Images, 42))
    );
    assert_eq!(
        cavalry_shm::log::layout::parse_file_name(b"publications/7.logbuffer"),
        Some((LogDirectory::Publications, 7))
    );
    assert_eq!(
        cavalry_shm::log::layout::parse_file_name(b"../42.logbuffer"),
        None
    );
    assert_eq!(
        cavalry_shm::log::layout::parse_file_name(b"images/../7.logbuffer"),
        None
    );
}

#[test]
#[cfg_attr(miri, ignore)]
fn an_image_refuses_a_publisher_and_a_publication_refuses_the_image_writer() {
    let dir = Dir::new("image-refuses");
    let image = LogBuffers::create(dir.path(), &image_fields()).unwrap();
    assert_eq!(image.appender().unwrap_err().reason(), "type");
    let publication = LogBuffers::create(dir.path(), &fields(LogType::Exclusive)).unwrap();
    assert_eq!(publication.image_writer().unwrap_err().reason(), "type");
    assert_eq!(
        HeaderFields::new_image(CORRELATION, -5, T, MTU, 0, 7, 1001)
            .unwrap_err()
            .reason(),
        "window"
    );
    assert_eq!(
        HeaderFields::new_image(CORRELATION, -5, T, MTU, T / 2 + 32, 7, 1001)
            .unwrap_err()
            .reason(),
        "window"
    );
}

#[test]
#[cfg_attr(miri, ignore)]
fn a_reader_stops_at_the_gap_until_the_receiver_fills_it() {
    let dir = Dir::new("image-gap");
    let log = LogBuffers::create(dir.path(), &image_fields()).unwrap();
    let mut writer = log.image_writer().unwrap();
    let mut reader = log.reader(0).unwrap();

    // Frames at 0 and 128 arrive; the one at 64 is lost on the wire.
    assert!(writer.insert(-5, 0, &wire_frame(0, -5, b"first")).unwrap());
    assert!(
        writer
            .insert(-5, 128, &wire_frame(128, -5, b"third"))
            .unwrap()
    );
    assert_eq!(drain(&mut reader), vec![b"first".to_vec()]);
    assert_eq!(reader.position(), 64, "the reader stops at the gap");

    // The retransmit fills the gap; the reader goes on past it.
    assert!(
        writer
            .insert(-5, 64, &wire_frame(64, -5, b"second"))
            .unwrap()
    );
    assert_eq!(
        drain(&mut reader),
        vec![b"second".to_vec(), b"third".to_vec()]
    );
    assert_eq!(reader.position(), 192);

    // A duplicate changes nothing and says so.
    assert!(
        !writer
            .insert(-5, 64, &wire_frame(64, -5, b"xxxxxx"))
            .unwrap()
    );
    let mut again = log.reader(64).unwrap();
    assert_eq!(
        drain(&mut again),
        vec![b"second".to_vec(), b"third".to_vec()]
    );
}

/// A padding frame as the wire carries it: its 32-byte header alone, with the padding's
/// length (`spec/udp.md`, "The datagram"; ADR 0045).
fn wire_padding(term_offset: i32, term_id: i32, frame_length: usize) -> Vec<u8> {
    let mut bytes = vec![0u8; 32];
    DataFrameHeader::new(FrameType::Pad, Flags::NONE, frame_length)
        .unwrap()
        .with_term_offset(term_offset)
        .with_session_id(7)
        .with_stream_id(1001)
        .with_term_id(term_id)
        .write(&mut bytes)
        .unwrap();
    bytes
}

#[test]
#[cfg_attr(miri, ignore)]
fn an_image_insert_writes_a_padding_frame_from_its_header_alone() {
    // The tail of the term, from 64 to its end, is a padding frame the sender carried
    // as its header: the reader skips it to the next term, and the scan reaches the
    // term's end, with the same rule for a padding frame in the middle of a term, which
    // an aborted claim leaves (`spec/log-buffer.md`, "Claim, commit and abort").
    let dir = Dir::new("image-padding");
    let log = LogBuffers::create(dir.path(), &image_fields()).unwrap();
    let mut writer = log.image_writer().unwrap();
    let mut reader = log.reader(0).unwrap();
    assert!(writer.insert(-5, 0, &wire_frame(0, -5, b"first")).unwrap());
    let tail = (T - 64) as usize;
    assert!(writer.insert(-5, 64, &wire_padding(64, -5, tail)).unwrap());
    assert!(
        !writer.insert(-5, 64, &wire_padding(64, -5, tail)).unwrap(),
        "a duplicate changes nothing"
    );
    assert!(
        writer
            .insert(-4, 0, &wire_frame(0, -4, b"next term"))
            .unwrap()
    );
    assert_eq!(
        drain(&mut reader),
        vec![b"first".to_vec(), b"next term".to_vec()],
        "the reader skips the padding and follows into the next term"
    );
    assert_eq!(reader.position(), i64::from(T) + 64);
    assert_eq!(
        writer.scan(0, i64::from(T) + 64, 1 << 20).unwrap(),
        ImageScan {
            rebuild_position: i64::from(T) + 64,
            next_frame: None,
            scanned_to: i64::from(T) + 64,
        },
        "the scan walks the padding by its aligned length"
    );

    // An aborted claim's padding in the middle of a term: an unaligned length, skipped
    // by its aligned length.
    let dir = Dir::new("image-padding-mid-term");
    let log = LogBuffers::create(dir.path(), &image_fields()).unwrap();
    let mut writer = log.image_writer().unwrap();
    let mut reader = log.reader(0).unwrap();
    assert!(writer.insert(-5, 0, &wire_padding(0, -5, 132)).unwrap());
    assert!(
        writer
            .insert(-5, 160, &wire_frame(160, -5, b"after"))
            .unwrap()
    );
    assert_eq!(drain(&mut reader), vec![b"after".to_vec()]);
    assert_eq!(reader.position(), 160 + 64);

    // A padding frame that would run past the term, or a data frame carried short, is
    // refused as before; a padding frame carried whole, bytes after its header, is not
    // the wire's shape and is refused too.
    assert_eq!(
        writer
            .insert(-5, T - 32, &wire_padding((T - 32) as i32, -5, 64))
            .unwrap_err()
            .reason(),
        "position"
    );
    let mut whole = wire_padding(320, -5, 64);
    whole.resize(64, 0);
    assert!(matches!(
        writer.insert(-5, 320, &whole).unwrap_err(),
        cavalry_shm::log::LogError::Mismatch {
            field: "padding frame bytes",
            found: 64,
            expected: 32
        }
    ));
    assert_eq!(
        writer
            .insert(
                -5,
                256,
                &wire_frame(256, -5, b"a body of some length")[..32]
            )
            .unwrap_err()
            .reason(),
        "frame"
    );
}

#[test]
#[cfg_attr(miri, ignore)]
fn an_image_insert_refuses_a_frame_outside_the_term_or_unaligned() {
    let dir = Dir::new("image-bounds");
    let log = LogBuffers::create(dir.path(), &image_fields()).unwrap();
    let mut writer = log.image_writer().unwrap();
    assert_eq!(
        writer
            .insert(-5, 48, &wire_frame(48, -5, b"x"))
            .unwrap_err()
            .reason(),
        "position"
    );
    assert_eq!(
        writer
            .insert(
                -5,
                T - 32,
                &wire_frame((T - 32) as i32, -5, b"too long for the end")
            )
            .unwrap_err()
            .reason(),
        "position"
    );
    assert_eq!(
        writer.insert(-5, 0, &[0u8; 16]).unwrap_err().reason(),
        "frame"
    );
    let mut bad = wire_frame(0, -5, b"v");
    bad[4] = 1;
    assert_eq!(writer.insert(-5, 0, &bad).unwrap_err().reason(), "frame");
    // A header that names another term or offset than the insert does: nothing lands.
    assert_eq!(
        writer
            .insert(-4, 0, &wire_frame(0, -5, b"w"))
            .unwrap_err()
            .reason(),
        "frame"
    );
    assert_eq!(
        writer
            .insert(-5, 64, &wire_frame(0, -5, b"w"))
            .unwrap_err()
            .reason(),
        "frame"
    );
    let mut reader = log.reader(0).unwrap();
    assert!(drain(&mut reader).is_empty(), "nothing was written");
}

#[test]
#[cfg_attr(miri, ignore)]
fn an_image_in_a_later_term_lands_in_its_partition() {
    let dir = Dir::new("image-partition");
    let position = 2 * i64::from(T) + 1024;
    let log = LogBuffers::create_at(dir.path(), &image_fields(), position).unwrap();
    let mut writer = log.image_writer().unwrap();
    let mut reader = log.reader(position).unwrap();
    assert!(
        writer
            .insert(-3, 1024, &wire_frame(1024, -3, b"third term"))
            .unwrap()
    );
    assert_eq!(drain(&mut reader), vec![b"third term".to_vec()]);
    assert_eq!(reader.position(), position + 64);
}

// ---- the rebuild scan: `spec/udp.md`, "The receiver", step 3 (ADR 0042) ----

/// A 64-byte frame at `term_offset` of term `term_id`, inserted.
fn insert_at(writer: &mut cavalry_shm::log::ImageWriter, term_id: i32, term_offset: u32) {
    assert!(
        writer
            .insert(
                term_id,
                term_offset,
                &wire_frame(term_offset as i32, term_id, b"body")
            )
            .unwrap()
    );
}

#[test]
#[cfg_attr(miri, ignore)]
fn a_scan_walks_the_contiguous_frames_to_the_high_water_mark() {
    let dir = Dir::new("scan-contiguous");
    let log = LogBuffers::create(dir.path(), &image_fields()).unwrap();
    let mut writer = log.image_writer().unwrap();
    for offset in [0, 64, 128] {
        insert_at(&mut writer, -5, offset);
    }
    assert_eq!(
        writer.scan(0, 192, 1 << 20).unwrap(),
        ImageScan {
            rebuild_position: 192,
            next_frame: None,
            scanned_to: 192,
        }
    );
    // From a later position, and from the high-water mark itself: nothing to walk.
    assert_eq!(writer.scan(64, 192, 1 << 20).unwrap().rebuild_position, 192);
    assert_eq!(
        writer.scan(192, 192, 1 << 20).unwrap(),
        ImageScan {
            rebuild_position: 192,
            next_frame: None,
            scanned_to: 192,
        }
    );
}

#[test]
#[cfg_attr(miri, ignore)]
fn a_scan_finds_the_gap_and_the_frame_after_it() {
    let dir = Dir::new("scan-gap");
    let log = LogBuffers::create(dir.path(), &image_fields()).unwrap();
    let mut writer = log.image_writer().unwrap();
    insert_at(&mut writer, -5, 0);
    insert_at(&mut writer, -5, 128);
    // The frame at 64 is lost: the gap is 64 bytes from 64, and the next frame is at 128.
    assert_eq!(
        writer.scan(0, 192, 1 << 20).unwrap(),
        ImageScan {
            rebuild_position: 64,
            next_frame: Some(128),
            scanned_to: 128,
        }
    );
    // The retransmit fills it: the frames run to the high-water mark.
    insert_at(&mut writer, -5, 64);
    assert_eq!(
        writer.scan(64, 192, 1 << 20).unwrap(),
        ImageScan {
            rebuild_position: 192,
            next_frame: None,
            scanned_to: 192,
        }
    );
}

#[test]
#[cfg_attr(miri, ignore)]
fn a_scan_with_zeros_to_the_high_water_mark_names_the_gap_to_it() {
    let dir = Dir::new("scan-tail-gap");
    let log = LogBuffers::create(dir.path(), &image_fields()).unwrap();
    let mut writer = log.image_writer().unwrap();
    insert_at(&mut writer, -5, 0);
    // A heartbeat moved the high-water mark to 256; nothing after 64 arrived.
    assert_eq!(
        writer.scan(0, 256, 1 << 20).unwrap(),
        ImageScan {
            rebuild_position: 64,
            next_frame: None,
            scanned_to: 256,
        }
    );
}

#[test]
#[cfg_attr(miri, ignore)]
fn a_scan_stops_at_its_bound_and_the_next_one_continues() {
    let dir = Dir::new("scan-bound");
    let log = LogBuffers::create(dir.path(), &image_fields()).unwrap();
    let mut writer = log.image_writer().unwrap();
    for offset in [0, 64, 128] {
        insert_at(&mut writer, -5, offset);
    }
    insert_at(&mut writer, -5, 1024);
    // 128 bytes of bound among the frames: the scan ends there, with no gap known yet.
    assert_eq!(
        writer.scan(0, 1088, 128).unwrap(),
        ImageScan {
            rebuild_position: 128,
            next_frame: None,
            scanned_to: 128,
        }
    );
    // The next call walks the last frame, then 64 bytes of the gap, and reports the gap
    // as far as it looked: the image's rebuild position moves to 192, and the gap is
    // open from there to at least 256.
    assert_eq!(
        writer.scan(128, 1088, 128).unwrap(),
        ImageScan {
            rebuild_position: 192,
            next_frame: None,
            scanned_to: 256,
        }
    );
    // The documented continuation, from `scanned_to`: it starts on a word of 0, so its
    // `rebuild_position` is its own start, 256, a position inside the gap, which the
    // caller does not store; the image's rebuild position stays 192. Bounded, it
    // extends the gap by another 128 bytes; unbounded, it finds the frame that ends it.
    assert_eq!(
        writer.scan(256, 1088, 128).unwrap(),
        ImageScan {
            rebuild_position: 256,
            next_frame: None,
            scanned_to: 384,
        }
    );
    assert_eq!(
        writer.scan(256, 1088, 1 << 20).unwrap(),
        ImageScan {
            rebuild_position: 256,
            next_frame: Some(1024),
            scanned_to: 1024,
        }
    );
    // From the rebuild position, unbounded: the whole gap and the frame after it.
    assert_eq!(
        writer.scan(192, 1088, 1 << 20).unwrap(),
        ImageScan {
            rebuild_position: 192,
            next_frame: Some(1024),
            scanned_to: 1024,
        }
    );
    // A retransmit that lands at a continuation's start is walked as any frame is: the
    // continuation's `rebuild_position` is then the end of those frames, and still not
    // the image's, which a scan from 192 leaves at 192 while the frame at 192 is lost.
    insert_at(&mut writer, -5, 256);
    assert_eq!(
        writer.scan(256, 1088, 1 << 20).unwrap(),
        ImageScan {
            rebuild_position: 320,
            next_frame: Some(1024),
            scanned_to: 1024,
        }
    );
    assert_eq!(
        writer.scan(192, 1088, 1 << 20).unwrap(),
        ImageScan {
            rebuild_position: 192,
            next_frame: Some(256),
            scanned_to: 256,
        }
    );
}

#[test]
#[cfg_attr(miri, ignore)]
fn a_scan_crosses_a_term_boundary() {
    let dir = Dir::new("scan-term");
    let position = i64::from(T) - 64;
    let log = LogBuffers::create_at(dir.path(), &image_fields(), position).unwrap();
    let mut writer = log.image_writer().unwrap();
    insert_at(&mut writer, -5, T - 64);
    insert_at(&mut writer, -4, 0);
    assert_eq!(
        writer.scan(position, i64::from(T) + 64, 1 << 20).unwrap(),
        ImageScan {
            rebuild_position: i64::from(T) + 64,
            next_frame: None,
            scanned_to: i64::from(T) + 64,
        }
    );
    // A gap that begins in the next term is found there.
    insert_at(&mut writer, -4, 128);
    assert_eq!(
        writer.scan(position, i64::from(T) + 192, 1 << 20).unwrap(),
        ImageScan {
            rebuild_position: i64::from(T) + 64,
            next_frame: Some(i64::from(T) + 128),
            scanned_to: i64::from(T) + 128,
        }
    );
}

#[test]
#[cfg_attr(miri, ignore)]
fn a_scan_refuses_a_bad_range() {
    let dir = Dir::new("scan-range");
    let log = LogBuffers::create(dir.path(), &image_fields()).unwrap();
    let writer = log.image_writer().unwrap();
    let max = log.positions().max_position();
    assert_eq!(writer.scan(0, 40, 64).unwrap_err().reason(), "position");
    // The refusal names the argument at fault as `found`, and the other as `current`
    // when `to` is at fault, so that its message reads true.
    let refused = |from: i64, to: i64| match writer.scan(from, to, 64).unwrap_err() {
        LogError::Position {
            found,
            current,
            limit,
        } => {
            assert_eq!(limit, max);
            (found, current)
        }
        other => panic!("expected a position refusal, got {other:?}"),
    };
    assert_eq!(refused(48, 192), (48, 0));
    assert_eq!(refused(-32, 64), (-32, 0));
    assert_eq!(refused(max + 32, max + 64), (max + 32, 0));
    assert_eq!(refused(0, 40), (40, 0));
    assert_eq!(refused(192, 64), (64, 192));
    assert_eq!(refused(0, max + 32), (max + 32, 0));
}

/// Where the child of
/// [`a_log_that_cannot_be_created_leaves_no_file`] creates its log.
const LIMITED_DIR: &str = "CAVALRY_SHM_TEST_LIMITED_DIR";

/// Every file under `dir`, by its path from `dir`.
fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(next) = pending.pop() {
        for entry in fs::read_dir(&next).expect("the directory is read") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                pending.push(path);
            } else {
                found.push(
                    path.strip_prefix(dir)
                        .expect("under the directory")
                        .to_path_buf(),
                );
            }
        }
    }
    found.sort();
    found
}

/// A log that cannot be created leaves no file (`spec/log-buffer.md`, "File"; ADR
/// 0172; work item 492; GitHub issue 238). The creation is made to fail for real,
/// after its file exists: a child process whose files the operating system limits
/// to less than the log, so that sizing the file fails, as it does in a directory
/// with no room. The child asks three times, as a caller that tries again does.
/// Without the removal each ask leaves a file, under one name here and under a new
/// name for each command's correlation id in a driver.
#[test]
#[cfg_attr(miri, ignore)]
fn a_log_that_cannot_be_created_leaves_no_file() {
    let dir = Dir::new("not-created");
    // The limit is in blocks of 512 or 1,024 bytes, by the shell: 64 or 128 KiB, and
    // the log is 3 × 64 KiB + 4 KiB. The signal a write past the limit sends is
    // ignored, so that the sizing returns its error.
    let child = std::process::Command::new("sh")
        .arg("-c")
        .arg(
            "trap '' XFSZ; ulimit -f 128 && exec \"$0\" a_log_is_created_where_files_are_limited \
             --exact --ignored --nocapture --test-threads=1",
        )
        .arg(std::env::current_exe().expect("this program's path"))
        .env(LIMITED_DIR, dir.path())
        .output()
        .expect("the child runs");
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );
    assert!(child.status.success(), "{said}");
    assert!(said.contains("refused three times"), "{said}");
    assert_eq!(files_under(dir.path()), Vec::<PathBuf>::new(), "{said}");
    // The same directory, with no limit: the log is created, at the path the three
    // refusals left free.
    let created = LogBuffers::create(dir.path(), &fields(LogType::Concurrent)).expect("create");
    assert_eq!(files_under(dir.path()).len(), 1);
    // And a creation that fails because a file is already at the path removes
    // nothing: that file is not its own. The log that is there still opens.
    assert!(matches!(
        LogBuffers::create(dir.path(), &fields(LogType::Concurrent)),
        Err(LogError::Io(_))
    ));
    assert_eq!(files_under(dir.path()).len(), 1);
    LogBuffers::open(dir.path(), CORRELATION, false).expect("the log that was there opens");
    drop(created);
}

/// The child of [`a_log_that_cannot_be_created_leaves_no_file`], which runs it in a
/// process whose files are limited: on its own it has nothing to do.
#[test]
#[ignore = "the child of a_log_that_cannot_be_created_leaves_no_file"]
fn a_log_is_created_where_files_are_limited() {
    let Some(dir) = std::env::var_os(LIMITED_DIR) else {
        return;
    };
    let dir = PathBuf::from(dir);
    for ask in 1..=3 {
        match LogBuffers::create(&dir, &fields(LogType::Concurrent)) {
            Err(LogError::Io(error)) => {
                assert_eq!(
                    files_under(&dir),
                    Vec::<PathBuf>::new(),
                    "after ask {ask}, refused with {error}"
                );
            }
            Err(other) => panic!("ask {ask}: {other}"),
            Ok(_) => panic!("ask {ask}: the log was created under the limit"),
        }
    }
    println!("refused three times");
}

/// The driver closes a concurrent log's tail while four publishers offer, in whatever
/// term they are: no offer is told a position past the end that the close returned, and
/// nobody gets a place after it, also with no look at "is connected" (ADR 0233).
#[test]
fn a_closed_tail_gives_nobody_a_place_past_its_end() {
    for round in 0..200u64 {
        let dir = Dir::new("closed-tail");
        let log = LogBuffers::create(&dir.0, &fields(LogType::Concurrent)).expect("a log");
        let stop = std::sync::atomic::AtomicBool::new(false);
        let (end, furthest) = std::thread::scope(|scope| {
            let publishers: Vec<_> = (0..4)
                .map(|client| {
                    let mut appender = log.appender_of(client, client).expect("an appender");
                    assert!(appender.has_slot());
                    let stop = &stop;
                    scope.spawn(move || {
                        let mut furthest = 0;
                        let mut after = 0;
                        while after < 100 {
                            if stop.load(std::sync::atomic::Ordering::Acquire) {
                                after += 1;
                            }
                            if let Ok(position) = appender.offer(&[7; 1000], i64::MAX, 0) {
                                furthest = furthest.max(position);
                            }
                        }
                        furthest
                    })
                })
                .collect();
            std::thread::sleep(std::time::Duration::from_micros(round * 7));
            let end = log.close_tail().expect("the tail closes");
            stop.store(true, std::sync::atomic::Ordering::Release);
            let furthest = publishers
                .into_iter()
                .map(|publisher| publisher.join().expect("a publisher"))
                .max();
            (end, furthest.expect("four publishers"))
        });
        assert!(
            furthest <= end,
            "round {round}: told {furthest}, the end is {end}"
        );
        assert_eq!(log.publishers().count(), 0, "each gave its slot back");
    }
}

/// The value "ended" in "is connected": looked at before the limit, never taken back, in
/// a concurrent and an exclusive log (ADR 0233).
#[test]
fn a_stream_that_ended_takes_no_claim_whatever_the_limit_says() {
    for log_type in [LogType::Concurrent, LogType::Exclusive] {
        let dir = Dir::new("ended");
        let log = LogBuffers::create(&dir.0, &fields(log_type)).expect("a log");
        let mut appender = log.appender_of(7, 7).expect("an appender");
        appender.offer(&[1; 32], i64::MAX, 0).expect("a message");
        log.set_connected(true).expect("connected");
        log.set_ended().expect("ended");
        log.set_connected(true).expect("it stays ended");
        log.set_connected(false).expect("it stays ended");
        assert!(log.has_ended() && !log.is_connected());
        assert!(matches!(
            appender.try_claim(32, i64::MAX),
            Err(ClaimError::Closed)
        ));
        assert_eq!(
            appender.offer(&[1; 32], 0, 0),
            Err(ClaimError::Closed),
            "and not back pressured"
        );
        assert_eq!(
            appender.position().is_err(),
            log_type == LogType::Concurrent,
            "a concurrent log's tail says nothing after the end"
        );
    }
}

/// The publishers' slots: one each, the 27th publisher has none, and a slot that is given
/// back is taken again with no claim in it (invariant 3; ADR 0233).
#[test]
fn a_log_has_a_slot_for_each_of_twenty_six_publishers() {
    let dir = Dir::new("slots");
    let log = LogBuffers::create(&dir.0, &fields(LogType::Concurrent)).expect("a log");
    let mut appenders: Vec<_> = (0..27)
        .map(|client| log.appender_of(client, client).expect("an appender"))
        .collect();
    assert!(!appenders[26].has_slot() && appenders[25].has_slot());
    assert!(appenders[26].offer(&[1; 32], i64::MAX, 0).is_ok());
    std::mem::forget(appenders[3].try_claim(32, i64::MAX).expect("a claim"));
    let word = |client| {
        log.publishers()
            .find(|slot| slot.client_id == client)
            .map(|slot| slot.word)
    };
    assert_eq!(word(3), Some(64));
    assert_eq!(word(4), Some(cavalry_shm::log::layout::NO_CLAIM));
    appenders[3].give_slot_back();
    assert_eq!(word(3), None);
    let again = log.appender_of(40, 40).expect("an appender");
    assert!(again.has_slot());
    assert_eq!(word(40), Some(cavalry_shm::log::layout::NO_CLAIM));
}
