//! The counters file on disk: `CountersFile` creates and writes it, `CountersReader`
//! opens it with the spec's checks, and the file's bytes are the spec's (ADR 0012). The
//! full case comes first (`.claude/rules/data-plane.md`, "Bounds"). Every test works in
//! a directory of its own under the system's temporary directory and removes it after.
//! Miri has no file-backed mapping, so `just miri` skips these and runs the layout,
//! cell and conformance tests.

use std::fs;
use std::path::{Path, PathBuf};

use cavalry_shm::counters::generated::{
    COUNTERS, COUNTERS_ALLOCATED, COUNTERS_ALLOCATION_FAILED, COUNTERS_ALLOCATIONS, COUNTERS_FREED,
};
use cavalry_shm::counters::layout::{
    FILE_NAME, HEADER_LENGTH, HeaderFields, MAX_LABEL_LENGTH, RECORD_LENGTH, RecordFields,
    SLOT_LENGTH, State, encode_header, encode_record,
};
use cavalry_shm::counters::{
    CounterId, CountersError, CountersFile, CountersReader, CountersWriter, Scope,
};

/// The capacity of every file these tests create: the smallest the header takes that
/// is above every static counter's id, since a static counter is in the record whose
/// index is its id (`spec/counters-file.md`, "`counters.toml`"), and `counters.toml`'s
/// largest static id is 204. A static counter of id 256 or more moves this to 512.
const CAPACITY: u32 = 256;

/// A fresh directory for one test, removed when the test ends.
struct Dir(PathBuf);

impl Dir {
    fn new(test: &str) -> Self {
        let path = std::env::temp_dir().join(format!("cavalry-shm-{}-{test}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("a temporary directory");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn file(&self) -> PathBuf {
        self.0.join(FILE_NAME)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Any instance type id: `counters.toml` has no instance counter yet, and the file
/// stores a type id without checking it against the table.
const INSTANCE: CounterId = CounterId(7);

/// The records of a file of `capacity` that no static counter occupies, in order: a
/// static counter sits in the record whose index is its id, so the free records need
/// not be contiguous.
fn free_records(capacity: u32) -> Vec<u32> {
    (0..capacity)
        .filter(|record| {
            !COUNTERS
                .iter()
                .any(|def| def.scope == Scope::Static && def.id.record() == *record)
        })
        .collect()
}

fn statics() -> usize {
    COUNTERS
        .iter()
        .filter(|def| def.scope == Scope::Static)
        .count()
}

/// A valid file whose header bytes are then changed by `patch`, for the header checks.
fn file_with_header(dir: &Dir, patch: impl FnOnce(&mut [u8])) {
    let file = CountersFile::create(dir.path(), CAPACITY).unwrap();
    drop(file);
    let mut bytes = fs::read(dir.file()).unwrap();
    patch(&mut bytes[..HEADER_LENGTH]);
    fs::write(dir.file(), bytes).unwrap();
}

#[test]
#[cfg_attr(miri, ignore)]
fn the_full_case_before_anything_else() {
    let dir = Dir::new("full");
    let capacity = CAPACITY;
    let mut file = CountersFile::create(dir.path(), capacity).unwrap();
    let statics = statics();
    let reader = CountersReader::open(dir.path()).unwrap();
    assert_eq!(
        reader.read(COUNTERS_ALLOCATED.record()).unwrap(),
        statics as i64
    );

    let free = free_records(capacity);
    assert_eq!(free.len(), capacity as usize - statics);
    for (n, &expected) in free.iter().enumerate() {
        let counter = file
            .allocate(
                INSTANCE,
                &[1, 2, 3],
                &format!("publication.back_pressure {n}"),
            )
            .unwrap_or_else(|error| panic!("allocation {n} refused: {error}"));
        assert_eq!(
            counter.id(),
            expected,
            "free records are handed out in order"
        );
        counter.increment();
    }
    assert_eq!(
        reader.read(COUNTERS_ALLOCATED.record()).unwrap(),
        i64::from(capacity)
    );
    assert_eq!(reader.read(COUNTERS_ALLOCATION_FAILED.record()).unwrap(), 0);

    let refused = file.allocate(INSTANCE, &[], "one too many").unwrap_err();
    assert!(
        matches!(refused, CountersError::Full { capacity: CAPACITY }),
        "{refused}"
    );
    assert_eq!(refused.reason(), "full");
    assert!(
        refused.to_string().contains(cavalry_proto::doc_url!(
            "reference/counters-file",
            "when-the-file-is-full"
        )),
        "{refused}"
    );
    assert_eq!(
        reader.read(COUNTERS_ALLOCATION_FAILED.record()).unwrap(),
        1,
        "the refusal is counted"
    );
    assert_eq!(
        reader.read(COUNTERS_ALLOCATED.record()).unwrap(),
        i64::from(capacity),
        "nothing was allocated"
    );
    for id in free {
        assert_eq!(reader.read(id).unwrap(), 1, "counter {id} kept its value");
    }
}

#[test]
#[cfg_attr(miri, ignore)]
fn create_then_open_round_trips_the_header_and_the_bytes_are_the_specs() {
    let dir = Dir::new("round-trip");
    let file = CountersFile::create(dir.path(), CAPACITY).unwrap();
    let header = file.header();
    assert_eq!(header.capacity(), CAPACITY);
    assert_eq!(header.creator_pid(), i64::from(std::process::id()));
    assert!(
        header.start_timestamp() > 1_700_000_000_000_000_000,
        "nanoseconds since the epoch"
    );
    assert_eq!(
        fs::metadata(dir.file()).unwrap().len(),
        (HEADER_LENGTH + CAPACITY as usize * (RECORD_LENGTH + SLOT_LENGTH)) as u64
    );

    let reader = CountersReader::open(dir.path()).unwrap();
    assert_eq!(reader.header(), header);
    assert_eq!(reader.capacity(), CAPACITY);

    let bytes = fs::read(dir.file()).unwrap();
    assert_eq!(
        &bytes[..HEADER_LENGTH],
        &encode_header(&header)[..],
        "the header bytes are the spec's"
    );
    let record = RecordFields::new(
        State::Allocated,
        COUNTERS_ALLOCATED.0,
        0,
        &[],
        "counters.allocated",
    )
    .unwrap();
    let offset = header.record_offset(COUNTERS_ALLOCATED.record()).unwrap();
    assert_eq!(
        &bytes[offset..offset + RECORD_LENGTH],
        &encode_record(&record)[..],
        "record 0 is the spec's"
    );
    let slot = header.slot_offset(COUNTERS_ALLOCATED.record()).unwrap();
    assert_eq!(
        &bytes[slot..slot + 8],
        &(statics() as i64).to_le_bytes(),
        "slot 0 holds counters.allocated"
    );
    assert!(
        bytes[slot + 8..slot + SLOT_LENGTH].iter().all(|&b| b == 0),
        "the slot's reserved bytes are 0"
    );
}

#[test]
#[cfg_attr(miri, ignore)]
fn static_counters_are_present_with_their_labels() {
    let dir = Dir::new("statics");
    let file = CountersFile::create(dir.path(), CAPACITY).unwrap();
    let reader = CountersReader::open(dir.path()).unwrap();
    for def in COUNTERS.iter().filter(|def| def.scope == Scope::Static) {
        let id = def.id.record();
        let record = reader
            .record(id)
            .unwrap()
            .unwrap_or_else(|| panic!("{} has no record", def.name));
        assert_eq!(record.state(), State::Allocated);
        assert_eq!(record.type_id(), def.id.0);
        assert_eq!(
            record.label(),
            def.name,
            "a static counter's label is its name"
        );
        assert_eq!(
            record.key(),
            &[0u8; 112],
            "a static counter's key is all zero"
        );
        assert_eq!(record.reclaim_deadline(), 0);
        let handle = file.counter(id).unwrap();
        assert_eq!(handle.id(), id);
        assert_eq!(handle.get(), reader.read(id).unwrap());
    }
    assert_eq!(
        reader.read(COUNTERS_ALLOCATED.record()).unwrap(),
        statics() as i64
    );
    assert_eq!(reader.read(COUNTERS_ALLOCATION_FAILED.record()).unwrap(), 0);
    assert!(
        reader.record(free_records(CAPACITY)[0]).unwrap().is_none(),
        "the first free record is unused"
    );
}

#[test]
#[cfg_attr(miri, ignore)]
fn a_handle_moves_the_value_a_reader_sees() {
    let dir = Dir::new("handle");
    let mut file = CountersFile::create(dir.path(), CAPACITY).unwrap();
    let reader = CountersReader::open(dir.path()).unwrap();
    let counter = file.allocate(INSTANCE, &[9], "image.gaps 9").unwrap();
    let id = counter.id();
    assert_eq!(reader.read(id).unwrap(), 0, "a new counter is 0");
    counter.increment();
    counter.add(10);
    assert_eq!(reader.read(id).unwrap(), 11);
    assert_eq!(counter.get(), 11);
    counter.set(-3);
    assert_eq!(reader.read(id).unwrap(), -3);

    let record = reader.record(id).unwrap().unwrap();
    assert_eq!(record.type_id(), INSTANCE.0);
    assert_eq!(record.label(), "image.gaps 9");
    assert_eq!(record.key()[0], 9);

    let clone = counter.clone();
    drop(file);
    clone.increment();
    assert_eq!(
        reader.read(id).unwrap(),
        -2,
        "a handle outlives the file handle"
    );
    assert_eq!(format!("{counter:?}"), format!("Counter {{ id: {id} }}"));
}

#[test]
#[cfg_attr(miri, ignore)]
fn too_short_when_the_file_has_no_header() {
    let dir = Dir::new("too-short");
    fs::write(dir.file(), [0u8; 100]).unwrap();
    let error = CountersReader::open(dir.path()).unwrap_err();
    assert!(
        matches!(error, CountersError::TooShort { given: 100 }),
        "{error}"
    );
    assert_eq!(error.reason(), "too-short");
}

#[test]
#[cfg_attr(miri, ignore)]
fn not_ready_while_the_magic_is_zero() {
    let dir = Dir::new("not-ready");
    fs::write(
        dir.file(),
        vec![0u8; HEADER_LENGTH + 64 * (RECORD_LENGTH + SLOT_LENGTH)],
    )
    .unwrap();
    let error = CountersReader::open(dir.path()).unwrap_err();
    assert!(matches!(error, CountersError::NotReady), "{error}");
    assert_eq!(error.reason(), "not-ready");
}

#[test]
#[cfg_attr(miri, ignore)]
fn magic_when_the_file_is_another_layout() {
    let dir = Dir::new("magic");
    file_with_header(&dir, |header| header[..8].copy_from_slice(b"CVLYLOGB"));
    let error = CountersReader::open(dir.path()).unwrap_err();
    assert!(
        matches!(error, CountersError::Magic { found } if &found == b"CVLYLOGB"),
        "{error}"
    );
    assert_eq!(error.reason(), "magic");
    assert!(error.to_string().contains("43564c594c4f4742"), "{error}");
}

#[test]
#[cfg_attr(miri, ignore)]
fn version_when_the_file_is_from_another_cavalry() {
    // A file of version 0, which a driver before ADR 0179 wrote: a client of this build
    // does not attach to it, and stores nothing there. The message says that the
    // driver is the older side and what to do (`spec/client-protocol.md`, "Crossing to
    // this version").
    let dir = Dir::new("version-0");
    file_with_header(&dir, |header| header[8] = 0);
    for error in [
        CountersReader::open(dir.path()).unwrap_err(),
        CountersWriter::open(dir.path()).unwrap_err(),
    ] {
        assert!(
            matches!(error, CountersError::Version { found: 0 }),
            "{error}"
        );
        assert_eq!(error.reason(), "version");
        let said = error.to_string();
        for part in [
            "version 0, this program reads version 1",
            "the driver of this directory is of an older build of Cavalry than this program",
            "Stop that driver and every client of it, and start them from this program's build, \
             the driver first",
            cavalry_proto::doc_url!("reference/counters-file", "what-a-reader-rejects"),
        ] {
            assert!(said.contains(part), "{part}: {said}");
        }
    }
    // A reader that only reads, `cavalry doctor`, opens the older file: it stores
    // nothing, and the newer build's doctor reads an older driver during an upgrade.
    let reader = CountersReader::open_to_read(dir.path()).expect("version 0, to read");
    assert_eq!(reader.capacity(), CAPACITY);
    // And a file of a later version: this program is the older side.
    let dir = Dir::new("version-2");
    file_with_header(&dir, |header| header[8] = 2);
    let error = CountersReader::open(dir.path()).unwrap_err();
    assert!(
        matches!(error, CountersError::Version { found: 2 }),
        "{error}"
    );
    assert!(
        matches!(
            CountersReader::open_to_read(dir.path()).unwrap_err(),
            CountersError::Version { found: 2 }
        ),
        "no reader reads a version later than its own"
    );
    let said = error.to_string();
    for part in [
        "version 2, this program reads version 1",
        "this program is of an older build of Cavalry than the driver of this directory",
        "start them from the driver's build, the driver first",
    ] {
        assert!(said.contains(part), "{part}: {said}");
    }
}

/// A record whose value a client writes is held when it is freed, and is given out
/// again only when its writer has stored the release word, however much time has
/// passed (`spec/counters-file.md`, "Metadata record" and "Value slot"; ADR 0179).
#[test]
#[cfg_attr(miri, ignore)]
fn a_held_record_is_given_out_only_when_its_writer_has_let_it_go() {
    let dir = Dir::new("held");
    let mut file = CountersFile::create(dir.path(), CAPACITY).unwrap();
    let reader = CountersReader::open(dir.path()).unwrap();
    let writer = CountersWriter::open(dir.path()).unwrap();
    let free = free_records(64);
    let (a, b, c) = (free[0], free[1], free[2]);
    assert_eq!(
        file.allocate(INSTANCE, &[1], "image.gaps 1").unwrap().id(),
        a
    );
    // The client's handle, taken while the record is allocated, as it takes it.
    let handle = writer.counter(a).unwrap();
    handle.store_release(64_000);
    assert!(!file.released(a).unwrap(), "allocated with the word at 0");

    file.hold(a).unwrap();
    assert!(
        reader.record(a).unwrap().is_none(),
        "a held record is no counter to a reader, at once"
    );
    assert!(matches!(reader.read(a).unwrap_err(), CountersError::Unallocated { id } if id == a));
    assert_eq!(
        file.allocate(INSTANCE, &[2], "image.gaps 2").unwrap().id(),
        b,
        "a held record is not given out, whatever the clock reads"
    );
    // The writer stores on, as a thread that was not told yet does: into its own record.
    handle.store_release(64_032);
    assert!(!file.released(a).unwrap());
    assert!(
        matches!(file.let_go(b, 0).unwrap_err(), CountersError::NotHeld { id } if id == b),
        "an allocated record is not held"
    );
    assert_eq!(
        file.let_go(b, 0).unwrap_err().reason(),
        "not-held",
        "and the refusal has its name"
    );

    // Its last store is the word. Then, and only then, the driver gives the record a
    // deadline, and the next allocation past it takes the record.
    handle.release();
    assert!(file.released(a).unwrap());
    file.let_go(a, i64::MAX - 1).unwrap();
    assert_eq!(
        file.allocate(INSTANCE, &[3], "image.gaps 3").unwrap().id(),
        c,
        "let go, and its deadline is ahead"
    );
    assert!(
        matches!(file.let_go(a, 0).unwrap_err(), CountersError::NotHeld { id } if id == a),
        "a record is let go once"
    );
    file.free(c, 0).unwrap();
    file.hold(b).unwrap();
    assert!(matches!(file.hold(b).unwrap_err(), CountersError::Unallocated { id } if id == b));
    // A record the client holds no handle on is released by its id.
    assert!(!file.released(b).unwrap());
    writer.release(b).unwrap();
    assert!(file.released(b).unwrap());
    assert!(matches!(
        writer.release(CAPACITY).unwrap_err(),
        CountersError::Id { .. }
    ));
    file.let_go(b, 0).unwrap();
    let again = file.allocate(INSTANCE, &[4], "image.gaps 4").unwrap();
    assert_eq!(again.id(), b, "the first record that is free again");
    assert!(
        !file.released(b).unwrap(),
        "an allocation sets the release word to 0 with the value"
    );
    assert_eq!(reader.read(b).unwrap(), 0);
}

#[test]
#[cfg_attr(miri, ignore)]
fn capacity_when_the_header_claims_an_impossible_one() {
    let dir = Dir::new("capacity");
    file_with_header(&dir, |header| {
        header[12..16].copy_from_slice(&100i32.to_le_bytes())
    });
    let error = CountersReader::open(dir.path()).unwrap_err();
    assert!(
        matches!(error, CountersError::Capacity { found: 100 }),
        "{error}"
    );
    assert_eq!(error.reason(), "capacity");
}

#[test]
#[cfg_attr(miri, ignore)]
fn length_when_the_file_is_truncated() {
    let dir = Dir::new("length");
    let file = CountersFile::create(dir.path(), CAPACITY).unwrap();
    drop(file);
    let full = fs::metadata(dir.file()).unwrap().len();
    fs::OpenOptions::new()
        .write(true)
        .open(dir.file())
        .unwrap()
        .set_len(full - 1)
        .unwrap();
    let error = CountersReader::open(dir.path()).unwrap_err();
    assert!(
        matches!(error, CountersError::Length { found, needed } if found == full - 1 && needed == full),
        "{error}"
    );
    assert_eq!(error.reason(), "length");
}

#[test]
#[cfg_attr(miri, ignore)]
fn a_longer_file_is_fine() {
    let dir = Dir::new("longer");
    let file = CountersFile::create(dir.path(), CAPACITY).unwrap();
    drop(file);
    let full = fs::metadata(dir.file()).unwrap().len();
    fs::OpenOptions::new()
        .write(true)
        .open(dir.file())
        .unwrap()
        .set_len(full + 4096)
        .unwrap();
    let reader = CountersReader::open(dir.path()).unwrap();
    assert_eq!(
        reader.read(COUNTERS_ALLOCATED.record()).unwrap(),
        statics() as i64
    );
}

#[test]
#[cfg_attr(miri, ignore)]
fn id_when_a_counter_is_beyond_the_capacity() {
    let dir = Dir::new("id");
    let mut file = CountersFile::create(dir.path(), CAPACITY).unwrap();
    let reader = CountersReader::open(dir.path()).unwrap();
    for error in [
        reader.read(CAPACITY).unwrap_err(),
        reader.record(CAPACITY).unwrap_err(),
        file.counter(CAPACITY).unwrap_err(),
        file.free(CAPACITY, 0).unwrap_err(),
    ] {
        assert!(
            matches!(
                error,
                CountersError::Id {
                    found: CAPACITY,
                    capacity: CAPACITY
                }
            ),
            "{error}"
        );
        assert_eq!(error.reason(), "id");
    }
}

#[test]
#[cfg_attr(miri, ignore)]
fn unallocated_when_the_record_holds_no_counter() {
    let dir = Dir::new("unallocated");
    let mut file = CountersFile::create(dir.path(), CAPACITY).unwrap();
    let reader = CountersReader::open(dir.path()).unwrap();
    let unused = free_records(64)[0];
    assert!(reader.record(unused).unwrap().is_none());
    for error in [
        reader.read(unused).unwrap_err(),
        file.counter(unused).unwrap_err(),
        file.free(unused, 0).unwrap_err(),
    ] {
        assert!(
            matches!(error, CountersError::Unallocated { id } if id == unused),
            "{error}"
        );
        assert_eq!(error.reason(), "unallocated");
    }
}

#[test]
#[cfg_attr(miri, ignore)]
fn free_then_reuse_after_the_deadline() {
    let dir = Dir::new("free");
    let mut file = CountersFile::create(dir.path(), CAPACITY).unwrap();
    let reader = CountersReader::open(dir.path()).unwrap();
    let statics = statics() as i64;
    let free = free_records(64);
    let (a, b) = (free[0], free[1]);
    let first = file.allocate(INSTANCE, &[1], "image.gaps 1").unwrap();
    assert_eq!(first.id(), a, "the first free record");
    first.add(5);
    assert_eq!(
        reader.read(COUNTERS_ALLOCATED.record()).unwrap(),
        statics + 1
    );

    file.free(a, i64::MAX).unwrap();
    assert_eq!(
        reader.read(COUNTERS_ALLOCATED.record()).unwrap(),
        statics,
        "the gauge drops"
    );
    assert!(
        reader.record(a).unwrap().is_none(),
        "a reclaimed record is not a counter"
    );
    assert!(matches!(reader.read(a).unwrap_err(), CountersError::Unallocated { id } if id == a));
    assert!(
        matches!(file.free(a, 0).unwrap_err(), CountersError::Unallocated { id } if id == a),
        "freeing twice"
    );

    let second = file.allocate(INSTANCE, &[2], "image.gaps 2").unwrap();
    assert_eq!(
        second.id(),
        b,
        "the freed record's deadline is ahead, so the next free record is taken"
    );

    file.free(b, 0).unwrap();
    let third = file.allocate(INSTANCE, &[3], "image.gaps 3").unwrap();
    assert_eq!(
        third.id(),
        b,
        "a reclaimed record whose deadline passed is reused"
    );
    assert_eq!(reader.read(b).unwrap(), 0, "a reused slot starts at 0");
    let record = reader.record(b).unwrap().unwrap();
    assert_eq!(record.label(), "image.gaps 3");
    assert_eq!(record.key()[0], 3);
    assert_eq!(
        record.reclaim_deadline(),
        0,
        "allocation rewrites every field"
    );
    assert_eq!(
        reader.read(COUNTERS_ALLOCATED.record()).unwrap(),
        statics + 1
    );
}

#[test]
#[cfg_attr(miri, ignore)]
fn create_refuses_a_file_that_exists_and_an_impossible_capacity() {
    let dir = Dir::new("create");
    let error = CountersFile::create(dir.path(), 100).unwrap_err();
    assert!(
        matches!(error, CountersError::Capacity { found: 100 }),
        "{error}"
    );
    let error = CountersFile::create(dir.path(), 32).unwrap_err();
    assert!(
        matches!(error, CountersError::Capacity { found: 32 }),
        "{error}"
    );
    assert!(!dir.file().exists(), "a refused capacity creates nothing");

    let file = CountersFile::create(dir.path(), CAPACITY).unwrap();
    let error = CountersFile::create(dir.path(), CAPACITY).unwrap_err();
    assert!(matches!(error, CountersError::Io(_)), "{error}");
    assert_eq!(error.reason(), "io");
    assert!(
        error
            .to_string()
            .contains(cavalry_proto::doc_url!("reference/counters-file", "file")),
        "{error}"
    );
    drop(file);

    let error = CountersReader::open(Path::new("/nonexistent/cavalry")).unwrap_err();
    assert!(matches!(error, CountersError::Io(_)), "{error}");
}

#[test]
#[cfg_attr(miri, ignore)]
fn allocate_refuses_a_long_key_or_label_without_touching_the_file() {
    let dir = Dir::new("bounds");
    let mut file = CountersFile::create(dir.path(), CAPACITY).unwrap();
    let reader = CountersReader::open(dir.path()).unwrap();
    let error = file.allocate(INSTANCE, &[0u8; 113], "x").unwrap_err();
    assert!(
        matches!(error, CountersError::Key { found: 113 }),
        "{error}"
    );
    assert_eq!(error.reason(), "key");
    let label = "y".repeat(MAX_LABEL_LENGTH + 1);
    let error = file.allocate(INSTANCE, &[], &label).unwrap_err();
    assert!(
        matches!(error, CountersError::Label { found: 125 }),
        "{error}"
    );
    assert_eq!(error.reason(), "label");
    assert_eq!(
        reader.read(COUNTERS_ALLOCATED.record()).unwrap(),
        statics() as i64
    );
    assert_eq!(reader.read(COUNTERS_ALLOCATION_FAILED.record()).unwrap(), 0);
    assert!(reader.record(free_records(64)[0]).unwrap().is_none());

    let widest = file
        .allocate(INSTANCE, &[0u8; 112], &"z".repeat(MAX_LABEL_LENGTH))
        .unwrap();
    assert_eq!(
        reader.record(widest.id()).unwrap().unwrap().label().len(),
        MAX_LABEL_LENGTH
    );
}

#[test]
#[cfg_attr(miri, ignore)]
fn every_error_names_the_page_that_explains_it() {
    let errors = [
        CountersError::TooShort { given: 1 },
        CountersError::NotReady,
        CountersError::Magic {
            found: *b"CVLYLOGB",
        },
        CountersError::Version { found: 1 },
        CountersError::Capacity { found: 100 },
        CountersError::Length {
            found: 1,
            needed: 2,
        },
        CountersError::Changed,
        CountersError::Id {
            found: 64,
            capacity: 64,
        },
        CountersError::State { found: 2 },
        CountersError::Label { found: 125 },
        CountersError::Key { found: 113 },
        CountersError::Full { capacity: 64 },
        CountersError::Unallocated { id: 5 },
        CountersError::Io(std::io::Error::other("refused")),
    ];
    let reasons: Vec<&str> = errors.iter().map(CountersError::reason).collect();
    assert_eq!(
        reasons,
        [
            "too-short",
            "not-ready",
            "magic",
            "version",
            "capacity",
            "length",
            "changed",
            "id",
            "state",
            "label",
            "key",
            "full",
            "unallocated",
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
            message.contains(concat!(
                cavalry_proto::doc_url!("reference/counters-file"),
                "#"
            )),
            "{message}"
        );
    }
    let header = HeaderFields::new(64, 1, 0).unwrap();
    assert_eq!(header.file_length(), 128 + 64 * 384);
}

#[test]
#[cfg_attr(miri, ignore)]
fn a_value_handle_reads_what_the_owner_stores_and_outlives_its_reader() {
    let dir = Dir::new("value-handle");
    let mut file = CountersFile::create(dir.path(), CAPACITY).unwrap();
    let limit = file
        .allocate(INSTANCE, &[1, 2, 3, 4], "publication.limit 1")
        .unwrap();
    let reader = CountersReader::open(dir.path()).unwrap();
    let value = reader.value(limit.id()).unwrap();
    assert_eq!(value.id(), limit.id());
    assert_eq!(value.get(), 0);
    limit.store_release(4096);
    assert_eq!(
        value.load_acquire(),
        4096,
        "a release store is seen by an acquire load"
    );
    limit.add(-96);
    assert_eq!(value.get(), 4000);
    assert!(format!("{value:?}").contains("CounterValue"));

    // The handle keeps the mapping alive without the reader.
    drop(reader);
    limit.set(7);
    assert_eq!(value.load_acquire(), 7);

    // A record that holds no counter, and an id past the capacity, are refused at the
    // one check, not in the hot loop.
    let reader = CountersReader::open(dir.path()).unwrap();
    let free = free_records(CAPACITY);
    let unallocated = free
        .iter()
        .copied()
        .find(|record| *record != limit.id())
        .unwrap();
    assert_eq!(
        reader.value(unallocated).unwrap_err().reason(),
        "unallocated"
    );
    assert_eq!(reader.value(CAPACITY).unwrap_err().reason(), "id");
}

#[test]
#[cfg_attr(miri, ignore)]
fn a_writer_stores_the_value_of_the_counter_the_driver_allocated_for_it() {
    let dir = Dir::new("writer");
    let mut file = CountersFile::create(dir.path(), CAPACITY).unwrap();
    let position = file
        .allocate(INSTANCE, &[1, 2, 3, 4], "subscription.position 1")
        .unwrap();
    position.store_release(64);

    let writer = CountersWriter::open(dir.path()).unwrap();
    assert_eq!(writer.capacity(), CAPACITY);
    assert_eq!(writer.header(), file.header());
    assert!(format!("{writer:?}").contains("CountersWriter"));
    let owned = writer.counter(position.id()).unwrap();
    assert_eq!(owned.id(), position.id());
    assert_eq!(owned.load_acquire(), 64, "what the driver set at the join");
    owned.store_release(4096);
    assert_eq!(
        position.load_acquire(),
        4096,
        "the driver's handle sees the store"
    );
    let reader = CountersReader::open(dir.path()).unwrap();
    assert_eq!(reader.read_acquire(position.id()).unwrap(), 4096);
    assert_eq!(writer.read(position.id()).unwrap(), 4096);
    assert_eq!(writer.value(position.id()).unwrap().load_acquire(), 4096);

    // The same refusals as a reader, at the one check.
    let free = free_records(CAPACITY);
    let unallocated = free
        .iter()
        .copied()
        .find(|record| *record != position.id())
        .unwrap();
    assert_eq!(
        writer.counter(unallocated).unwrap_err().reason(),
        "unallocated"
    );
    assert_eq!(writer.counter(CAPACITY).unwrap_err().reason(), "id");
    assert_eq!(
        writer.read(unallocated).unwrap_err().reason(),
        "unallocated"
    );
    assert_eq!(writer.read(CAPACITY).unwrap_err().reason(), "id");
    assert_eq!(
        writer.value(unallocated).unwrap_err().reason(),
        "unallocated"
    );
    assert_eq!(writer.value(CAPACITY).unwrap_err().reason(), "id");
    assert_eq!(
        CountersWriter::open(Dir::new("writer-none").path())
            .unwrap_err()
            .reason(),
        "io"
    );
}

/// Invariant 4: an allocation and a free each add one to a counter of their own, so the
/// record's transitions are counted and not inferred from the `counters.allocated` gauge.
#[test]
#[cfg_attr(miri, ignore)]
fn every_allocation_and_every_free_is_counted() {
    let dir = Dir::new("transitions");
    let mut file = CountersFile::create(dir.path(), CAPACITY).unwrap();
    let reader = CountersReader::open(dir.path()).unwrap();
    let read = |id: CounterId| reader.read(id.record()).unwrap();
    let statics = statics() as i64;
    assert_eq!(
        read(COUNTERS_ALLOCATIONS),
        statics,
        "create allocates every static counter's record"
    );
    assert_eq!(read(COUNTERS_FREED), 0);
    assert_eq!(
        read(COUNTERS_ALLOCATIONS) - read(COUNTERS_FREED),
        read(COUNTERS_ALLOCATED),
        "allocations minus freed is the gauge after create"
    );
    let first = file.allocate(INSTANCE, &[1], "first").unwrap();
    let second = file.allocate(INSTANCE, &[2], "second").unwrap();
    assert_eq!(read(COUNTERS_ALLOCATIONS), statics + 2);
    file.free(first.id(), 0).unwrap();
    assert_eq!(read(COUNTERS_FREED), 1);
    assert_eq!(
        read(COUNTERS_ALLOCATIONS) - read(COUNTERS_FREED),
        read(COUNTERS_ALLOCATED),
        "allocations minus freed is the gauge after a free"
    );
    let _again = file.allocate(INSTANCE, &[3], "again").unwrap();
    assert_eq!(
        read(COUNTERS_ALLOCATIONS),
        statics + 3,
        "a reclaimed record allocated again is an allocation"
    );
    assert_eq!(read(COUNTERS_FREED), 1);
    assert_eq!(
        read(COUNTERS_ALLOCATIONS) - read(COUNTERS_FREED),
        read(COUNTERS_ALLOCATED),
        "allocations minus freed is the gauge after a reallocation"
    );
    drop(second);
}
