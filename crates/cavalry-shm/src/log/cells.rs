//! The metadata page and the frames as cells: the atomics the protocols of
//! `spec/log-buffer.md` need, around the plain bytes of [`layout`]. As in
//! `counters::cells`, nothing here is constructed in production: `file` casts an offset
//! of the mapping to one of these, so every struct is `#[repr(C)]` at the spec's
//! offsets and holds nothing but atomics and byte arrays in `UnsafeCell`s, valid for
//! every bit pattern. Under `cfg(loom)` the atomics are loom's and the tests at the
//! bottom check the claim protocol and the tail; `just loom` runs them.

// Under loom, `file` is not compiled (loom's atomics have another size), so the parts of
// the cells only `file` calls are unused there.
#![cfg_attr(loom, allow(dead_code))]

use cavalry_proto::frame::HEADER_LENGTH as FRAME_HEADER_LENGTH;

use super::LogError;
use super::layout::{
    self, ENDED, HEADER_LENGTH, HeaderFields, MAGIC, META_DATA_LENGTH, NO_CLAIM, PARTITION_COUNT,
    PUBLISHER_SLOTS, SLOT_LENGTH, Tail,
};
use crate::sync::{AtomicI32, AtomicI64, AtomicU64, Ordering, UnsafeCell, fence};

/// The header: the magic as the atomic the creator stores last and a reader loads
/// first, then the other fields as bytes. The same protocol as the counters file's.
#[repr(C)]
pub(crate) struct HeaderCells {
    magic: AtomicU64,
    rest: UnsafeCell<[u8; HEADER_LENGTH - 8]>,
}

// SAFETY: `rest` is written once, by the creator, before its release store of `magic`
// (`publish`), and read only after an acquire load of `magic` found the spec's value
// (`read`), so no two parties touch the bytes at once; `magic` is an atomic (spec,
// "Header").
unsafe impl Sync for HeaderCells {}

impl HeaderCells {
    #[cfg(any(test, loom))]
    pub(crate) fn zeroed() -> Self {
        Self {
            magic: AtomicU64::new(0),
            rest: UnsafeCell::new([0; HEADER_LENGTH - 8]),
        }
    }

    /// The creator's protocol: the fields after the magic, then the magic with a release
    /// store. Everything else in the metadata page was written before this call.
    pub(crate) fn publish(&self, fields: &HeaderFields) {
        let rest = layout::encode_header_rest(fields);
        // SAFETY: the creator is the only writer of a header and publishes once, on a
        // file it created (`file::LogBuffers::create`); no reader reads `rest` before the
        // release store below, which `read` acquires first.
        self.rest.with_mut(|p| unsafe { p.write(rest) });
        self.magic
            .store(u64::from_ne_bytes(MAGIC), Ordering::Release);
    }

    /// A reader's protocol: the magic with an acquire load, then the rest, then the
    /// spec's checks for a file of `file_length` bytes, in order.
    pub(crate) fn read(&self, file_length: u64) -> Result<HeaderFields, LogError> {
        let magic = self.magic.load(Ordering::Acquire).to_ne_bytes();
        layout::check_magic(magic)?;
        // SAFETY: the acquire load above saw the magic the creator stored with release
        // after writing `rest`, and the header never changes after that (spec,
        // "Header"), so the bytes are complete and nobody writes them.
        let rest = self.rest.with(|p| unsafe { p.read() });
        layout::parse_header_rest(&rest, file_length)
    }
}

/// One tail counter in its 128-byte slot (ADR 0011).
#[repr(C, align(128))]
pub(crate) struct TailCells {
    tail: AtomicI64,
    reserved: UnsafeCell<[u8; SLOT_LENGTH - 8]>,
}

// SAFETY: `tail` is an atomic and `reserved` is written once by the creator, as zero,
// and read by nobody (spec, "Metadata page").
unsafe impl Sync for TailCells {}

impl TailCells {
    #[cfg(any(test, loom))]
    pub(crate) fn zeroed() -> Self {
        Self {
            tail: AtomicI64::new(0),
            reserved: UnsafeCell::new([0; SLOT_LENGTH - 8]),
        }
    }

    /// The tail, with an acquire load.
    pub(crate) fn load(&self) -> Tail {
        Tail(self.tail.load(Ordering::Acquire))
    }

    /// Stores the tail with a release store: the exclusive publisher after a claim, and
    /// the creator at initialisation.
    pub(crate) fn store(&self, tail: Tail) {
        self.tail.store(tail.0, Ordering::Release);
    }

    /// The concurrent publisher's reservation: adds `aligned_length` and returns the
    /// tail before the add, which is the claim's term id and offset.
    pub(crate) fn fetch_add(&self, aligned_length: u32) -> Tail {
        Tail(
            self.tail
                .fetch_add(i64::from(aligned_length), Ordering::AcqRel),
        )
    }

    /// Rotation's compare-and-swap: `expected` to `next`, or the value found.
    pub(crate) fn compare_exchange(&self, expected: Tail, next: Tail) -> Result<Tail, Tail> {
        self.tail
            .compare_exchange(expected.0, next.0, Ordering::AcqRel, Ordering::Acquire)
            .map(Tail)
            .map_err(Tail)
    }
}

/// The active term count in its 128-byte slot.
#[repr(C, align(128))]
pub(crate) struct ActiveTermCountCells {
    count: AtomicI32,
    reserved: UnsafeCell<[u8; SLOT_LENGTH - 4]>,
}

// SAFETY: as `TailCells`.
unsafe impl Sync for ActiveTermCountCells {}

impl ActiveTermCountCells {
    #[cfg(all(test, loom))]
    fn zeroed() -> Self {
        Self {
            count: AtomicI32::new(0),
            reserved: UnsafeCell::new([0; SLOT_LENGTH - 4]),
        }
    }

    /// The active term count, with an acquire load.
    pub(crate) fn load(&self) -> i32 {
        self.count.load(Ordering::Acquire)
    }

    /// The creator's store, before the header's magic is published: 0 for a
    /// publication's log, the start position's term count for a replay's (spec,
    /// "Metadata page").
    pub(crate) fn store(&self, count: i32) {
        self.count.store(count, Ordering::Release);
    }

    /// Rotation's compare-and-swap of the count: `expected` to `next`.
    pub(crate) fn compare_exchange(&self, expected: i32, next: i32) -> bool {
        self.count
            .compare_exchange(expected, next, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
}

/// The end of stream position and the is connected flag, in the slot at 640: the
/// position at its start and the flag 64 bytes on, as the spec places them.
#[repr(C, align(128))]
pub(crate) struct StreamCells {
    end_of_stream_position: AtomicI64,
    reserved_a: UnsafeCell<[u8; 56]>,
    is_connected: AtomicI32,
    reserved_b: UnsafeCell<[u8; 60]>,
}

// SAFETY: two atomics and reserved bytes written once by the creator and read by nobody.
unsafe impl Sync for StreamCells {}

impl StreamCells {
    pub(crate) fn end_of_stream_position(&self) -> i64 {
        self.end_of_stream_position.load(Ordering::Acquire)
    }

    pub(crate) fn set_end_of_stream_position(&self, position: i64) {
        self.end_of_stream_position
            .store(position, Ordering::Release);
    }

    #[cfg(not(loom))]
    pub(crate) fn is_connected(&self) -> bool {
        self.is_connected.load(Ordering::Acquire) == 1
    }

    /// The driver's yes or no. One thread makes every store of this field, the
    /// conductor, so a stream that has ended stays so.
    pub(crate) fn set_connected(&self, connected: bool) {
        if self.is_connected.load(Ordering::Relaxed) != ENDED {
            self.is_connected
                .store(i32::from(connected), Ordering::Release);
        }
    }

    /// "Is connected" as it stands, for a claim: 0, 1 or [`ENDED`].
    pub(crate) fn state(&self) -> i32 {
        self.is_connected.load(Ordering::Acquire)
    }

    /// The driver ends the stream, once and for good.
    pub(crate) fn set_ended(&self) {
        self.is_connected.store(ENDED, Ordering::Release);
    }
}

/// One publisher's slot: whose it is, and its word, the lowest position at which it may
/// have an open claim. One publisher writes the word for each message and the driver
/// loads it once a second at the most, so the two share a slot of their own (ADR 0011).
#[repr(C, align(128))]
pub(crate) struct PublisherCells {
    /// The client's id plus 1, or 0 for an empty slot.
    client: AtomicI64,
    word: AtomicI64,
    /// The registration's id plus 1, or 0 until its publisher has the slot.
    registration: AtomicI64,
    reserved: UnsafeCell<[u8; SLOT_LENGTH - 24]>,
}

// SAFETY: three atomics and reserved bytes written once by the creator and read by nobody.
unsafe impl Sync for PublisherCells {}

impl PublisherCells {
    #[cfg(loom)]
    pub(crate) fn empty() -> Self {
        Self {
            client: AtomicI64::new(0),
            word: AtomicI64::new(NO_CLAIM),
            registration: AtomicI64::new(0),
            reserved: UnsafeCell::new([0; SLOT_LENGTH - 24]),
        }
    }

    /// Takes the slot for the publisher that `registration_id` names, client `client_id`'s,
    /// if it is empty. The word is stored again, since an earlier driver created it as 0.
    /// The registration comes last: whoever finds it finds a slot that says where its
    /// publisher may write, from its first claim on.
    pub(crate) fn take(&self, client_id: i64, registration_id: i64) -> bool {
        let taken = self
            .client
            .compare_exchange(
                0,
                client_id.wrapping_add(1),
                Ordering::AcqRel,
                Ordering::Relaxed,
            )
            .is_ok();
        if taken {
            self.leave();
            self.registration
                .store(registration_id.wrapping_add(1), Ordering::Release);
        }
        taken
    }

    /// Empties the slot, the client last: whoever takes it next finds no claim in it, and
    /// nobody finds it under the one before.
    pub(crate) fn empty_it(&self) {
        self.leave();
        self.registration.store(0, Ordering::Release);
        self.client.store(0, Ordering::Release);
    }

    /// The client whose slot this is.
    pub(crate) fn client_id(&self) -> Option<i64> {
        match self.client.load(Ordering::Acquire) {
            0 => None,
            client => Some(client.wrapping_sub(1)),
        }
    }

    /// The registration whose publisher has this slot, once it has said so.
    pub(crate) fn registration_id(&self) -> Option<i64> {
        match self.registration.load(Ordering::Acquire) {
            0 => None,
            registration => Some(registration.wrapping_sub(1)),
        }
    }

    /// The publisher is about to claim at `position` or past it. Before its add to the
    /// tail, which has release order: whoever loads a tail past the claim finds this
    /// word, or a later one of this publisher's. A release store itself: whoever finds
    /// it finds the commit of the claim before it too.
    #[inline(always)]
    pub(crate) fn enter(&self, position: i64) {
        self.word.store(position, Ordering::Release);
    }

    /// The publisher has made the last store of its claim.
    #[inline(always)]
    pub(crate) fn leave(&self) {
        self.word.store(NO_CLAIM, Ordering::Release);
    }

    pub(crate) fn word(&self) -> i64 {
        self.word.load(Ordering::Acquire)
    }
}

/// The whole 4096-byte metadata page.
#[repr(C, align(128))]
pub(crate) struct MetaDataCells {
    pub(crate) header: HeaderCells,
    pub(crate) tails: [TailCells; PARTITION_COUNT],
    pub(crate) active_term_count: ActiveTermCountCells,
    pub(crate) stream: StreamCells,
    pub(crate) publishers: [PublisherCells; PUBLISHER_SLOTS],
}

// SAFETY: every field is `Sync` by the arguments above.
unsafe impl Sync for MetaDataCells {}

/// The first 32 bytes of a frame: the word the claim protocol stores (frame length,
/// version, flags and type), and the rest of the header as bytes. Any 32-aligned offset
/// of a term is one of these; the body that follows a header is plain bytes `file`
/// reaches by pointer, ordered by the same word.
#[repr(C)]
pub(crate) struct FrameCells {
    word: AtomicU64,
    rest: UnsafeCell<[u8; FRAME_HEADER_LENGTH - 8]>,
}

// SAFETY: `rest` is written by the publisher after its release store of the negative
// length and before its release store of the positive length (`claim`, `publish`), and
// read only after an acquire load found a positive length (`length`, `header`); a
// reader that loaded a length of 0 or less reads nothing (spec, "Claim, commit and
// abort", "Reading"). The driver rewrites a frame only when it cleans a term every
// subscriber has passed, or unblocks a claim no reader has acquired.
unsafe impl Sync for FrameCells {}

impl FrameCells {
    #[cfg(any(test, loom))]
    pub(crate) fn zeroed() -> Self {
        Self {
            word: AtomicU64::new(0),
            rest: UnsafeCell::new([0; FRAME_HEADER_LENGTH - 8]),
        }
    }

    /// Step 4 of a claim: `header` is the 32 bytes from [`layout::claim_header`], with
    /// the frame length negated. The first eight bytes go in one release store, then
    /// the other 24 as plain stores.
    pub(crate) fn claim(&self, header: &[u8; FRAME_HEADER_LENGTH]) {
        self.word
            .store(layout::frame_word(header), Ordering::Release);
        let mut rest = [0u8; FRAME_HEADER_LENGTH - 8];
        rest.copy_from_slice(&header[8..]);
        // SAFETY: the word stored above holds a negative length, so a reader that loads
        // it stops before reading `rest`; the publisher is the only writer of this
        // frame until it publishes a positive length, which orders this write before
        // the reader's acquire (`publish`). The driver's unblock rewrites an abandoned
        // claim only after the unblock timeout, a bound in time that loom cannot model.
        self.rest.with_mut(|p| unsafe { p.write(rest) });
    }

    /// Sets the reserved value of a claimed frame, header bytes 24 to 32, before commit.
    pub(crate) fn set_reserved_value(&self, value: i64) {
        // SAFETY: as `claim`: the frame is claimed and not yet published.
        self.rest.with_mut(|p| unsafe {
            let bytes = value.to_le_bytes();
            let rest = &mut *p;
            rest[16..24].copy_from_slice(&bytes);
        });
    }

    /// Step 5 of a claim, commit or abort: the committed or aborted word, with a release
    /// store that publishes the header and the body.
    pub(crate) fn publish(&self, word: u64) {
        self.word.store(word, Ordering::Release);
    }

    /// The receiver's insert into an image, the first half: header bytes 8 to 32 with
    /// plain stores while the word is 0, before the body and before `publish` stores
    /// the positive length with release (`spec/udp.md`, "The receiver", step 2; ADR
    /// 0040). The caller checked that the word is 0 (`word`), which is what makes a
    /// duplicate a no-op.
    pub(crate) fn insert_rest(&self, rest: &[u8; FRAME_HEADER_LENGTH - 8]) {
        // SAFETY: the word is 0, so a reader that loads it reads nothing of `rest`
        // (spec, "Reading"); the driver's receiver is the only writer of an image's
        // terms and writes this frame once, then publishes a positive length with
        // release, which orders this write before any reader's acquire. The driver
        // cleans a term only once every subscriber has passed it.
        self.rest.with_mut(|p| unsafe { p.write(*rest) });
    }

    /// The frame word with an acquire load; its low 32 bits are the frame length, 0 for
    /// never written or cleaned, negative for a claim in progress.
    pub(crate) fn word(&self) -> u64 {
        self.word.load(Ordering::Acquire)
    }

    /// The 32 header bytes of a published frame, given the `word` an acquire load found
    /// with a positive length.
    pub(crate) fn header(&self, word: u64) -> [u8; FRAME_HEADER_LENGTH] {
        debug_assert!(layout::frame_word_length(word) > 0);
        let mut bytes = [0u8; FRAME_HEADER_LENGTH];
        bytes[..8].copy_from_slice(&word.to_le_bytes());
        // SAFETY: the caller acquired `word` with a positive length, which the publisher
        // stored with release after writing `rest` (`claim`, `publish`), and nothing
        // rewrites a published frame until the driver cleans it, which happens only
        // below every subscriber's position.
        let rest = self.rest.with(|p| unsafe { p.read() });
        bytes[8..].copy_from_slice(&rest);
        bytes
    }

    /// The look after the handlers (`spec/log-buffer.md`, "A reader the driver no longer
    /// counts"; ADR 0232): whether this frame, at which a read began, is still committed
    /// and still of the term `term_id`. The fence keeps every load the handlers made
    /// before the loads here: a handler that read a byte the cleaning or a later term
    /// wrote finds the word that was stored before that byte, and not the old one.
    #[cfg_attr(cavalry_unchecked, allow(dead_code))]
    #[inline(always)]
    pub(crate) fn is_still_of(&self, term_id: i32) -> bool {
        if !self.is_still_committed() {
            return false;
        }
        // SAFETY: the four bytes at 12 of `rest` are bytes 20 to 24 of the header, the
        // term id, inside the cell. The word was just acquired with a positive length,
        // so they are complete; if the driver, which no longer counts this reader,
        // starts to clean the frame between the two loads, they are read while they are
        // zeroed, which is why the read is volatile and its value is compared with the
        // one expected and used for nothing else: any other value is the answer "no".
        let found = self
            .rest
            .with(|p| unsafe { p.cast::<[u8; 4]>().add(3).read_volatile() });
        i32::from_le_bytes(found) == term_id
    }

    /// The first half of [`FrameCells::is_still_of`]: the fence and the frame's length.
    #[cfg_attr(cavalry_unchecked, allow(dead_code))]
    #[inline(always)]
    fn is_still_committed(&self) -> bool {
        fence(Ordering::Acquire);
        layout::frame_word_length(self.word.load(Ordering::Acquire)) > 0
    }

    /// Cleaning, the first store of a range, to its first frame cell: the word to zero
    /// and a release fence, so that whoever sees any later store of the cleaning sees
    /// this one ([`FrameCells::is_still_of`]; ADR 0232).
    pub(crate) fn clean_begin(&self) {
        self.word.store(0, Ordering::Relaxed);
        fence(Ordering::Release);
    }

    /// Cleaning, for the frame cells after the first in a range: everything to zero
    /// with plain and relaxed stores; the first cell's `clean_first` publishes them.
    pub(crate) fn clean_rest(&self) {
        // SAFETY: the range being cleaned is below every subscriber's position, so no
        // reader reads it, and the driver is the only writer of a term it cleans (spec,
        // "The driver").
        self.rest
            .with_mut(|p| unsafe { p.write([0; FRAME_HEADER_LENGTH - 8]) });
        self.word.store(0, Ordering::Relaxed);
    }

    /// Cleaning, for the first frame cell of a range: the rest to zero, then the word to
    /// zero with a release store, so a reader that loads 0 here never sees a
    /// half-cleaned range beyond it.
    pub(crate) fn clean_first(&self) {
        // SAFETY: as `clean_rest`.
        self.rest
            .with_mut(|p| unsafe { p.write([0; FRAME_HEADER_LENGTH - 8]) });
        self.word.store(0, Ordering::Release);
    }
}

// The spec's offsets and sizes, checked at compile time; under loom the atomics have
// another size and the protocols, not the layout, are under test.
#[cfg(not(loom))]
const _: () = {
    assert!(size_of::<HeaderCells>() == HEADER_LENGTH);
    assert!(size_of::<TailCells>() == SLOT_LENGTH);
    assert!(size_of::<ActiveTermCountCells>() == SLOT_LENGTH);
    assert!(size_of::<StreamCells>() == SLOT_LENGTH);
    assert!(
        core::mem::offset_of!(StreamCells, is_connected)
            == layout::IS_CONNECTED_OFFSET - layout::END_OF_STREAM_POSITION_OFFSET
    );
    assert!(size_of::<MetaDataCells>() == META_DATA_LENGTH);
    assert!(align_of::<MetaDataCells>() == SLOT_LENGTH);
    assert!(core::mem::offset_of!(MetaDataCells, tails) == layout::TAIL_COUNTERS_OFFSET);
    assert!(
        core::mem::offset_of!(MetaDataCells, active_term_count) == layout::ACTIVE_TERM_COUNT_OFFSET
    );
    assert!(core::mem::offset_of!(MetaDataCells, stream) == layout::END_OF_STREAM_POSITION_OFFSET);
    assert!(size_of::<FrameCells>() == FRAME_HEADER_LENGTH);
    assert!(align_of::<FrameCells>() == 8);
};

#[cfg(all(test, not(loom)))]
mod tests {
    use cavalry_proto::frame::DataFrameHeader;

    use super::*;
    use crate::log::layout::LogType;

    fn fields() -> HeaderFields {
        HeaderFields::new(LogType::Concurrent, 42, -5, 65536, 1408, 32768, 1, 1001).unwrap()
    }

    #[test]
    fn a_header_reads_not_ready_until_published_then_its_fields() {
        let cells = HeaderCells::zeroed();
        let length = fields().file_length();
        assert!(matches!(cells.read(length), Err(LogError::NotReady)));
        cells.publish(&fields());
        assert_eq!(cells.read(length).unwrap(), fields());
        assert!(matches!(
            cells.read(length + 1),
            Err(LogError::Length { .. })
        ));
    }

    /// The look after the handlers, without a mapping, so that Miri runs its one plain
    /// read (ADR 0232): a committed frame of the term, one of another term, and the frame
    /// from the first store of its cleaning on.
    #[test]
    fn a_frame_is_still_of_its_term_until_its_cleaning_begins() {
        let cells = FrameCells::zeroed();
        assert!(!cells.is_still_of(-5), "never written");
        let claimed = layout::claim_header(&fields().default_frame_header(), 64, 40, -5, 0);
        cells.claim(&claimed);
        assert!(!cells.is_still_of(-5), "claimed and not committed");
        cells.publish(layout::frame_word(&layout::committed_header(&claimed)));
        assert!(cells.is_still_of(-5));
        assert!(!cells.is_still_of(-2), "three terms on");
        cells.clean_begin();
        assert!(!cells.is_still_of(-5), "the cleaning has begun");
        cells.clean_first();
        assert_eq!(cells.word(), 0);
    }

    #[test]
    fn a_frame_reads_nothing_until_committed_then_its_header() {
        let cells = FrameCells::zeroed();
        let default = fields().default_frame_header();
        let claimed = layout::claim_header(&default, 64, 40, -5, 0);
        cells.claim(&claimed);
        assert!(
            layout::frame_word_length(cells.word()) < 0,
            "a claim in progress reads negative"
        );
        cells.set_reserved_value(7);
        let committed = layout::committed_header(&layout::claim_header(&default, 64, 40, -5, 7));
        cells.publish(layout::frame_word(&committed));
        let word = cells.word();
        assert_eq!(layout::frame_word_length(word), 40);
        assert_eq!(cells.header(word), committed);
        let header = DataFrameHeader::parse_within(&cells.header(word), 4096).unwrap();
        assert_eq!(header.reserved_value(), 7);
        assert_eq!(header.term_offset(), 64);
        cells.clean_first();
        assert_eq!(cells.word(), 0);
    }

    #[test]
    fn a_tail_adds_and_rotates() {
        let cells = TailCells::zeroed();
        cells.store(Tail::pack(-5, 0));
        assert_eq!(cells.fetch_add(64), Tail::pack(-5, 0));
        assert_eq!(cells.fetch_add(32), Tail::pack(-5, 64));
        assert_eq!(cells.load(), Tail::pack(-5, 96));
        assert_eq!(
            cells.compare_exchange(Tail::pack(-5, 0), Tail::pack(-4, 0)),
            Err(Tail::pack(-5, 96))
        );
        assert_eq!(
            cells.compare_exchange(Tail::pack(-5, 96), Tail::pack(-4, 0)),
            Ok(Tail::pack(-5, 96))
        );
        assert_eq!(cells.load(), Tail::pack(-4, 0));
    }
}

#[cfg(loom)]
mod loom_tests {
    use loom::sync::Arc;
    use loom::thread;

    use super::*;
    use crate::log::layout::LogType;

    fn fields() -> HeaderFields {
        HeaderFields::new(LogType::Concurrent, 42, -5, 65536, 1408, 32768, 1, 1001).unwrap()
    }

    /// The publisher claims (negative length, then the header's bytes), sets the
    /// reserved value and commits with a release store; a reader that acquires a
    /// positive length sees every header byte, and reads none before. loom explores
    /// every interleaving and fails on a read that races a write.
    #[test]
    fn a_reader_acquires_the_frame_the_publisher_committed() {
        loom::model(|| {
            let cells = Arc::new(FrameCells::zeroed());
            let default = fields().default_frame_header();
            let committed =
                layout::committed_header(&layout::claim_header(&default, 64, 40, -5, 7));
            let publisher = {
                let cells = Arc::clone(&cells);
                thread::spawn(move || {
                    cells.claim(&layout::claim_header(&default, 64, 40, -5, 0));
                    cells.set_reserved_value(7);
                    cells.publish(layout::frame_word(&committed));
                })
            };
            loop {
                let word = cells.word();
                if layout::frame_word_length(word) > 0 {
                    assert_eq!(cells.header(word), committed);
                    break;
                }
                thread::yield_now();
            }
            publisher.join().unwrap();
        });
    }

    /// The block scan's one step beyond `header`: after acquiring a positive length it
    /// reads the word's own eight bytes without synchronisation, as the block's slice
    /// over the mapping does (`file`, `Mapped::block`, ADR 0025), and loom checks that
    /// the read never races the publisher's two stores of the word; a scan that read
    /// them before the acquire would fail here.
    #[test]
    fn a_block_scan_reads_the_word_it_acquired_without_a_race() {
        loom::model(|| {
            let cells = Arc::new(FrameCells::zeroed());
            let default = fields().default_frame_header();
            let committed =
                layout::committed_header(&layout::claim_header(&default, 64, 40, -5, 0));
            let publisher = {
                let cells = Arc::clone(&cells);
                thread::spawn(move || {
                    cells.claim(&layout::claim_header(&default, 64, 40, -5, 0));
                    cells.publish(layout::frame_word(&committed));
                })
            };
            loop {
                let word = cells.word();
                if layout::frame_word_length(word) > 0 {
                    // SAFETY: the acquire load above saw the positive length the publisher
                    // stored with release, after which nobody writes the word; loom
                    // checks exactly that claim.
                    let plain = unsafe { cells.word.unsync_load() };
                    assert_eq!(plain, word);
                    assert_eq!(cells.header(word), committed);
                    break;
                }
                thread::yield_now();
            }
            publisher.join().unwrap();
        });
    }

    /// The receiver inserts a frame into an image: the header's rest and then the
    /// positive length with release, with no negative length first; a reader that
    /// acquires the positive length sees every header byte, and reads none before
    /// (`spec/udp.md`, "The receiver", step 2; ADR 0040).
    #[test]
    fn a_reader_acquires_the_frame_the_receiver_inserted() {
        loom::model(|| {
            let cells = Arc::new(FrameCells::zeroed());
            let default = fields().default_frame_header();
            let committed =
                layout::committed_header(&layout::claim_header(&default, 64, 40, -5, 7));
            let receiver = {
                let cells = Arc::clone(&cells);
                thread::spawn(move || {
                    if layout::frame_word_length(cells.word()) == 0 {
                        let mut rest = [0u8; FRAME_HEADER_LENGTH - 8];
                        rest.copy_from_slice(&committed[8..]);
                        cells.insert_rest(&rest);
                        cells.publish(layout::frame_word(&committed));
                    }
                })
            };
            loop {
                let word = cells.word();
                if layout::frame_word_length(word) > 0 {
                    assert_eq!(cells.header(word), committed);
                    break;
                }
                thread::yield_now();
            }
            receiver.join().unwrap();
        });
    }

    /// The look after the handlers against the driver's cleaning of a range that begins at
    /// the frame (`spec/log-buffer.md`, "A reader the driver no longer counts"; ADR
    /// 0232): a reader that the driver no longer counts reads a byte further on while the
    /// range is cleaned, and then looks. Whenever the byte was gone, the look finds the
    /// frame gone as well. The byte is an atomic here, with relaxed accesses as weak as
    /// the plain ones of the mapping: loom refuses a plain race, and the order is what
    /// the model is for. Without the release fence of `clean_begin`, or without the
    /// acquire fence of `is_still_of`, it fails.
    #[test]
    fn a_look_after_the_handler_finds_the_cleaning_it_ran_beside() {
        loom::model(|| {
            let word = Arc::new(FrameCells::zeroed());
            let later_byte = Arc::new(AtomicU64::new(7));
            let default = fields().default_frame_header();
            let committed =
                layout::committed_header(&layout::claim_header(&default, 64, 40, -5, 0));
            word.publish(layout::frame_word(&committed));
            let driver = {
                let (word, later_byte) = (Arc::clone(&word), Arc::clone(&later_byte));
                thread::spawn(move || {
                    word.clean_begin();
                    later_byte.store(0, Ordering::Relaxed);
                })
            };
            let found = later_byte.load(Ordering::Relaxed);
            // `is_still_of` without its second load, the plain read of the term id, which
            // the cleaning may race: its value can only turn the answer to "no".
            let still_there = word.is_still_committed();
            assert!(
                found == 7 || !still_there,
                "a byte went and the look passed"
            );
            driver.join().unwrap();
        });
    }

    /// A frame of an earlier term, committed, as a range to be cleaned begins with.
    fn an_old_frame() -> FrameCells {
        let cells = FrameCells::zeroed();
        let old = layout::claim_header(&fields().default_frame_header(), 64, 40, -5, 0);
        cells.claim(&old);
        cells.publish(layout::frame_word(&layout::committed_header(&old)));
        cells
    }

    /// What the cleaning's last store holds, with its first store in front (ADR 0232): the
    /// publisher that comes round to the partition. The driver cleans the range and raises
    /// the limit with release; the publisher acquires the limit and claims. It finds both
    /// frames of the range all zero, its writes race none of the cleaning's, and a reader
    /// that acquires its commit reads its header whole.
    #[test]
    fn a_publisher_that_acquired_the_limit_finds_the_range_clean() {
        loom::model(|| {
            let frames = Arc::new([an_old_frame(), an_old_frame()]);
            let limit = Arc::new(AtomicI64::new(0));
            let driver = {
                let (frames, limit) = (Arc::clone(&frames), Arc::clone(&limit));
                thread::spawn(move || {
                    frames[0].clean_begin();
                    frames[1].clean_rest();
                    frames[0].clean_first();
                    limit.store(1, Ordering::Release);
                })
            };
            while limit.load(Ordering::Acquire) == 0 {
                thread::yield_now();
            }
            for frame in frames.iter() {
                assert_eq!(frame.word(), 0);
                // SAFETY: the limit was acquired, so the cleaning is over, and this thread
                // is the one publisher; loom checks that claim.
                let rest = frame.rest.with(|p| unsafe { p.read() });
                assert_eq!(rest, [0; FRAME_HEADER_LENGTH - 8]);
            }
            let next = layout::claim_header(&fields().default_frame_header(), 0, 40, -2, 0);
            frames[0].claim(&next);
            let committed = layout::committed_header(&next);
            frames[0].publish(layout::frame_word(&committed));
            assert_eq!(frames[0].header(frames[0].word()), committed);
            driver.join().unwrap();
        });
    }

    /// The cleaning against a claim that a subscriber joined behind (ADR 0237). The
    /// publisher reserves its place, writes the header and commits. The driver loads the
    /// tail, as for a join, and the consumer position is past the place at once. It cleans
    /// the place only when its frame is committed, and the next publisher then writes a
    /// frame of a later term there. A tail past the place with a length of 0 is a claim
    /// whose header is not written yet, and no place that nobody claimed: the driver looks
    /// at none of those, since none is below the tail it loaded. Whatever the driver found,
    /// the later frame stands whole. Without the look, or with a look that takes a length
    /// of 0 for free, the two writers race and it fails.
    #[test]
    fn a_place_is_cleaned_only_once_its_publisher_has_committed() {
        loom::model(|| {
            let tail = Arc::new(TailCells::zeroed());
            tail.store(Tail::pack(-5, 0));
            let place = Arc::new(FrameCells::zeroed());
            let default = fields().default_frame_header();
            let publisher = {
                let (tail, place) = (Arc::clone(&tail), Arc::clone(&place));
                thread::spawn(move || {
                    let before = tail.fetch_add(64);
                    let claimed =
                        layout::claim_header(&default, before.raw_term_offset() as u32, 40, -5, 0);
                    place.claim(&claimed);
                    place.publish(layout::frame_word(&layout::committed_header(&claimed)));
                })
            };
            let joined_at = tail.load().raw_term_offset();
            if joined_at == 64 && layout::frame_word_length(place.word()) > 0 {
                place.clean_begin();
                place.clean_first();
                let later = layout::claim_header(&default, 0, 72, -2, 0);
                place.claim(&later);
                let committed = layout::committed_header(&later);
                place.publish(layout::frame_word(&committed));
                assert_eq!(place.header(place.word()), committed);
            }
            publisher.join().unwrap();
        });
    }

    /// Two claims of one publisher with a slot, and the driver's one look at the second
    /// place (`spec/log-buffer.md`, "The driver", "Unblocking"; ADR 0233): the tail, the
    /// word, the place. When the driver finds the place open and no word at or below it,
    /// it pads, and no publisher that lives may be there. **Each rule is red without it:**
    /// the word's release store in `enter`, the word before the add, and the place loaded
    /// last. The place written here is what the driver pads, so a publisher in it races.
    #[test]
    fn a_place_is_padded_only_where_no_publisher_that_lives_stands() {
        loom::model(|| {
            let tail = Arc::new(TailCells::zeroed());
            tail.store(Tail::pack(-5, 0));
            let slot = Arc::new(PublisherCells::empty());
            assert!(slot.take(7, 7));
            let places = Arc::new([FrameCells::zeroed(), FrameCells::zeroed()]);
            let publisher = {
                let (tail, slot, places) =
                    (Arc::clone(&tail), Arc::clone(&slot), Arc::clone(&places));
                thread::spawn(move || {
                    // The only publisher knows its tail. It does not load it here: loom
                    // keeps one last load for each atomic, and this one would hide the
                    // driver's, so that no other order is explored.
                    for (index, place) in places.iter().enumerate() {
                        slot.enter(index as i64 * 64);
                        let before = tail.fetch_add(64);
                        let claimed = layout::claim_header(
                            &fields().default_frame_header(),
                            before.raw_term_offset(),
                            40,
                            -5,
                            0,
                        );
                        place.claim(&claimed);
                        place.publish(layout::frame_word(&layout::committed_header(&claimed)));
                        slot.leave();
                    }
                })
            };
            let claimed_to = i64::from(tail.load().raw_term_offset());
            for (index, place) in places.iter().enumerate() {
                let at = index as i64 * 64;
                if claimed_to <= at {
                    break;
                }
                let word = slot.word();
                let length = layout::frame_word_length(place.word());
                assert!(
                    length > 0 || word <= at,
                    "the driver would pad a living publisher's place {at}: word {word}"
                );
            }
            publisher.join().unwrap();
        });
    }

    /// An exclusive publisher in a message of two fragments, and a driver that pads the
    /// first when it finds it open, the second's header behind it, and the first still
    /// open after that (`spec/log-buffer.md`, "The driver", "Unblocking"; ADR 0233). Red
    /// when the place is not loaded again after what stands behind it, and when the
    /// header behind it is there before the first is committed.
    #[test]
    fn an_exclusive_fragment_is_left_once_the_next_one_is_there() {
        loom::model(|| {
            let places = Arc::new([FrameCells::zeroed(), FrameCells::zeroed()]);
            let publisher = {
                let places = Arc::clone(&places);
                thread::spawn(move || {
                    let default = fields().default_frame_header();
                    for (index, place) in places.iter().enumerate() {
                        let claimed = layout::claim_header(&default, index as u32 * 64, 40, -5, 0);
                        place.claim(&claimed);
                        place.publish(layout::frame_word(&layout::committed_header(&claimed)));
                    }
                })
            };
            let word = places[0].word();
            let behind = places[1].word();
            let again = places[0].word();
            assert!(
                layout::frame_word_length(word) >= 0 || behind == 0 || again != word,
                "the driver would pad a fragment that is in use"
            );
            publisher.join().unwrap();
        });
    }

    /// A publisher takes its slot and claims, beside one look of the driver, which holds it
    /// for one that may write anywhere until it has found its registration in a slot. It
    /// looks for that last, after the words, so it can find a slot that held no word when
    /// it read them. The tail came before both: a claim that lies below it was made from a
    /// slot whose word the driver finds (ADR 0233).
    fn a_slot_taken_beside_a_look(tail_first: bool) {
        loom::model(move || {
            let tail = Arc::new(TailCells::zeroed());
            tail.store(Tail::pack(-5, 0));
            let slot = Arc::new(PublisherCells::empty());
            let place = Arc::new(FrameCells::zeroed());
            let publisher = {
                let (tail, slot, place) =
                    (Arc::clone(&tail), Arc::clone(&slot), Arc::clone(&place));
                thread::spawn(move || {
                    assert!(slot.take(7, 9));
                    slot.enter(0);
                    let before = tail.fetch_add(64);
                    let claimed = layout::claim_header(
                        &fields().default_frame_header(),
                        before.raw_term_offset(),
                        40,
                        -5,
                        0,
                    );
                    place.claim(&claimed);
                    place.publish(layout::frame_word(&layout::committed_header(&claimed)));
                    slot.leave();
                })
            };
            let early = tail_first.then(|| tail.load().raw_term_offset());
            let word = match slot.client_id() {
                Some(_) => slot.word(),
                None => NO_CLAIM,
            };
            let claimed_to = early.unwrap_or_else(|| tail.load().raw_term_offset());
            let length = layout::frame_word_length(place.word());
            let seen = slot.registration_id() == Some(9);
            assert!(
                claimed_to == 0 || length > 0 || word <= 0 || !seen,
                "the driver would pad a living publisher's place"
            );
            publisher.join().unwrap();
        });
    }

    #[test]
    fn a_slot_taken_beside_a_look_with_the_tail_first() {
        a_slot_taken_beside_a_look(true);
    }

    #[test]
    #[should_panic(expected = "the driver would pad a living publisher's place")]
    fn a_slot_taken_beside_a_look_with_the_tail_after_the_words() {
        a_slot_taken_beside_a_look(false);
    }

    /// A slot that one publisher gives back and another takes, beside a driver that looks
    /// at the first one's place: the first has committed there, so the driver finds the
    /// place committed whenever it finds the word gone or the second one's. The second's
    /// word is its own when the driver finds its id: red when `empty_it` gives the id back
    /// before the word, since the first one's `leave` then falls on the second's claim.
    #[test]
    fn a_slot_that_is_taken_again_hides_no_claim() {
        loom::model(|| {
            let tail = Arc::new(TailCells::zeroed());
            tail.store(Tail::pack(-5, 0));
            let slot = Arc::new(PublisherCells::empty());
            let place = Arc::new(FrameCells::zeroed());
            assert!(slot.take(7, 7));
            let first = {
                let (tail, slot, place) =
                    (Arc::clone(&tail), Arc::clone(&slot), Arc::clone(&place));
                thread::spawn(move || {
                    slot.enter(0);
                    let before = tail.fetch_add(64);
                    let claimed = layout::claim_header(
                        &fields().default_frame_header(),
                        before.raw_term_offset(),
                        40,
                        -5,
                        0,
                    );
                    place.claim(&claimed);
                    place.publish(layout::frame_word(&layout::committed_header(&claimed)));
                    slot.empty_it();
                })
            };
            let second = {
                let (tail, slot) = (Arc::clone(&tail), Arc::clone(&slot));
                thread::spawn(move || {
                    if slot.take(8, 8) {
                        slot.enter(64);
                        tail.fetch_add(64);
                        // In its claim until the end: the word is there.
                        assert_eq!(slot.word(), 64, "its word was wiped out");
                    }
                })
            };
            if tail.load().raw_term_offset() >= 64 {
                let word = slot.word();
                let length = layout::frame_word_length(place.word());
                assert!(length > 0 || word <= 0, "word {word}");
            }
            first.join().unwrap();
            second.join().unwrap();
        });
    }

    /// The receiver, which cleans an image's term and later inserts in it on the one
    /// thread, beside a reader that looks at the range's first frame all the while
    /// (`spec/udp.md`, "The receiver"; ADR 0232). The insert takes a word of 0 for "not
    /// yet written" only after the whole cleaning, its own; and the reader, which reads
    /// nothing at 0 from either store of the cleaning, gets the new frame whole.
    #[test]
    fn a_reader_beside_a_cleaning_and_an_insert_gets_the_new_frame_whole() {
        loom::model(|| {
            let cells = Arc::new(an_old_frame());
            let claimed = layout::claim_header(&fields().default_frame_header(), 64, 72, -2, 7);
            let inserted = layout::committed_header(&claimed);
            let receiver = {
                let cells = Arc::clone(&cells);
                thread::spawn(move || {
                    cells.clean_begin();
                    cells.clean_first();
                    assert_eq!(cells.word(), 0, "the insert's own look");
                    let mut rest = [0u8; FRAME_HEADER_LENGTH - 8];
                    rest.copy_from_slice(&inserted[8..]);
                    cells.insert_rest(&rest);
                    cells.publish(layout::frame_word(&inserted));
                })
            };
            loop {
                let word = cells.word();
                // The earlier term's word is the uncounted reader's case, which the look
                // is for; a counted reader comes here only after the cleaning.
                if layout::frame_word_length(word) == 72 {
                    assert_eq!(cells.header(word), inserted);
                    break;
                }
                thread::yield_now();
            }
            receiver.join().unwrap();
        });
    }

    /// Two concurrent publishers reserve with fetch-and-add and get disjoint offsets.
    #[test]
    fn two_publishers_reserve_disjoint_offsets() {
        loom::model(|| {
            let cells = Arc::new(TailCells::zeroed());
            cells.store(Tail::pack(-5, 0));
            let other = {
                let cells = Arc::clone(&cells);
                thread::spawn(move || cells.fetch_add(64).raw_term_offset())
            };
            let mine = cells.fetch_add(32).raw_term_offset();
            let theirs = other.join().unwrap();
            assert!(
                (mine == 0 && theirs == 32) || (theirs == 0 && mine == 64),
                "{mine} {theirs}"
            );
            assert_eq!(cells.load(), Tail::pack(-5, 96));
        });
    }

    // A publisher's store between two loads of one look of the driver (ADR 0233). Each model
    // is given the rule that it goes without: it holds with every rule, and fails without
    // any one of them.

    #[derive(Clone, Copy, PartialEq)]
    enum Without {
        Nothing,
        /// The publisher adds and then stores its word.
        WordBeforeAdd,
        /// The driver does not load the place again after the proof.
        SecondLook,
        /// It loads it again, and then asks for the proof.
        ProofFirst,
        /// The driver loads the word and then closes the tail.
        CloseBeforeWord,
    }

    /// The length of an exclusive frame, and what stands behind it: the next frame's word,
    /// or at the term's end the active term count.
    fn exclusive_look(at_the_end: bool, without: Without) {
        loom::model(move || {
            let places = Arc::new([FrameCells::zeroed(), FrameCells::zeroed()]);
            let count = Arc::new(ActiveTermCountCells::zeroed());
            count.store(0);
            let publisher = {
                let (places, count) = (Arc::clone(&places), Arc::clone(&count));
                thread::spawn(move || {
                    let default = fields().default_frame_header();
                    for (index, place) in places.iter().enumerate() {
                        if index == 1 && at_the_end {
                            assert!(count.compare_exchange(0, 1));
                        }
                        let claimed = layout::claim_header(&default, index as u32 * 64, 40, -5, 0);
                        place.claim(&claimed);
                        place.publish(layout::frame_word(&layout::committed_header(&claimed)));
                    }
                })
            };
            let proof = || {
                if at_the_end {
                    count.load() > 0
                } else {
                    places[1].word() != 0
                }
            };
            let word = places[0].word();
            let (left, again);
            match without {
                Without::SecondLook => {
                    left = proof();
                    again = word;
                }
                Without::ProofFirst => {
                    again = places[0].word();
                    left = proof();
                }
                _ => {
                    left = proof();
                    again = places[0].word();
                }
            }
            assert!(
                layout::frame_word_length(word) >= 0 || !left || again != word,
                "a frame in use would be padded"
            );
            publisher.join().unwrap();
        });
    }

    #[test]
    fn an_exclusive_look_inside_a_term_with_every_rule() {
        exclusive_look(false, Without::Nothing);
    }
    #[test]
    fn an_exclusive_look_at_a_terms_end_with_every_rule() {
        exclusive_look(true, Without::Nothing);
    }
    #[test]
    #[should_panic(expected = "a frame in use would be padded")]
    fn an_exclusive_look_inside_a_term_without_the_second_look() {
        exclusive_look(false, Without::SecondLook);
    }
    #[test]
    #[should_panic(expected = "a frame in use would be padded")]
    fn an_exclusive_look_inside_a_term_with_the_second_look_before_the_proof() {
        exclusive_look(false, Without::ProofFirst);
    }
    #[test]
    #[should_panic(expected = "a frame in use would be padded")]
    fn an_exclusive_look_at_a_terms_end_without_the_second_look() {
        exclusive_look(true, Without::SecondLook);
    }
    #[test]
    #[should_panic(expected = "a frame in use would be padded")]
    fn an_exclusive_look_at_a_terms_end_with_the_second_look_before_the_proof() {
        exclusive_look(true, Without::ProofFirst);
    }

    /// The end of a shared log: the driver closes the tail and then loads the word.
    fn closed_end(without: Without) {
        const TERM: u32 = 128;
        loom::model(move || {
            let tail = Arc::new(TailCells::zeroed());
            tail.store(Tail::pack(-5, 0));
            let slot = Arc::new(PublisherCells::empty());
            let places = Arc::new([FrameCells::zeroed(), FrameCells::zeroed()]);
            assert!(slot.take(7, 7));
            let publisher = {
                let (tail, slot, places) =
                    (Arc::clone(&tail), Arc::clone(&slot), Arc::clone(&places));
                thread::spawn(move || {
                    for index in 0..2i64 {
                        let at = if without == Without::WordBeforeAdd {
                            let at = tail.fetch_add(64).raw_term_offset();
                            slot.enter(index * 64);
                            at
                        } else {
                            slot.enter(index * 64);
                            tail.fetch_add(64).raw_term_offset()
                        };
                        if at < TERM {
                            let claimed = layout::claim_header(
                                &fields().default_frame_header(),
                                at,
                                40,
                                -5,
                                0,
                            );
                            let place = &places[at as usize / 64];
                            place.claim(&claimed);
                            place.publish(layout::frame_word(&layout::committed_header(&claimed)));
                        }
                        slot.leave();
                    }
                })
            };
            let (end, word);
            if without == Without::CloseBeforeWord {
                word = slot.word();
                end = tail.fetch_add(TERM).raw_term_offset().min(TERM);
            } else {
                end = tail.fetch_add(TERM).raw_term_offset().min(TERM);
                word = slot.word();
            }
            if word == NO_CLAIM {
                for at in (0..end).step_by(64) {
                    let length = layout::frame_word_length(places[at as usize / 64].word());
                    assert!(length > 0, "the end is past an open place");
                }
            }
            publisher.join().unwrap();
        });
    }

    #[test]
    fn an_end_with_every_rule() {
        closed_end(Without::Nothing);
    }
    #[test]
    #[should_panic(expected = "the end is past an open place")]
    fn an_end_without_the_close_before_the_word() {
        closed_end(Without::CloseBeforeWord);
    }
    #[test]
    #[should_panic(expected = "the end is past an open place")]
    fn an_end_without_the_word_before_the_add() {
        closed_end(Without::WordBeforeAdd);
    }
    // ---- QA, evidence only: a store and then a load of another place, and the other side
    // the other way round (work item 918).

    fn qa_stream() -> StreamCells {
        StreamCells {
            end_of_stream_position: AtomicI64::new(super::super::layout::NOT_ENDED),
            reserved_a: UnsafeCell::new([0; 56]),
            is_connected: AtomicI32::new(1),
            reserved_b: UnsafeCell::new([0; 60]),
        }
    }

    /// Claims 64 bytes at `at` and commits them.
    fn qa_write(place: &FrameCells, at: u32) {
        let claimed = layout::claim_header(&fields().default_frame_header(), at, 40, -5, 0);
        place.claim(&claimed);
        place.publish(layout::frame_word(&layout::committed_header(&claimed)));
    }

    /// An exclusive publisher's whole life beside the close of its stream: it takes its slot,
    /// writes one message and gives the slot back. What it was told is not past the end.
    fn qa_exclusive_life(word_first: bool, asked_first: bool) {
        loom::model(move || {
            let stream = Arc::new(qa_stream());
            let tail = Arc::new(TailCells::zeroed());
            tail.store(Tail::pack(-5, 0));
            let slot = Arc::new(PublisherCells::empty());
            let publisher = {
                let (stream, tail, slot) =
                    (Arc::clone(&stream), Arc::clone(&tail), Arc::clone(&slot));
                thread::spawn(move || {
                    if word_first {
                        slot.client
                            .compare_exchange(0, 8, Ordering::AcqRel, Ordering::Relaxed)
                            .expect("the slot is empty");
                        slot.enter(0);
                        slot.registration.store(10, Ordering::Release);
                    } else {
                        assert!(slot.take(7, 9));
                        slot.enter(0);
                    }
                    let mut told = 0;
                    if stream.state() != ENDED {
                        tail.store(Tail::pack(-5, 64));
                        told = 64;
                    }
                    slot.empty_it();
                    told
                })
            };
            stream.set_ended();
            let load = || tail.load().raw_term_offset();
            let early = (!asked_first).then(load);
            // The entry goes once the registration is seen, and the words come after it.
            let seen = slot.registration_id() == Some(9);
            let word = match slot.client_id() {
                Some(_) => slot.word(),
                None => NO_CLAIM,
            };
            let end = early.unwrap_or_else(load);
            let told = publisher.join().unwrap();
            if seen && word == NO_CLAIM {
                assert!(told <= end, "a message past the end: told {told}, the end {end}");
            }
        });
    }

    #[test]
    fn qa_an_exclusive_life_beside_a_close_with_the_word_first() {
        qa_exclusive_life(true, true);
    }

    #[test]
    #[should_panic(expected = "a message past the end")]
    fn qa_an_exclusive_life_beside_a_close_as_at_48c9ce0d() {
        qa_exclusive_life(false, true);
    }

    #[test]
    #[should_panic(expected = "a message past the end")]
    fn qa_an_exclusive_life_beside_a_close_with_the_tail_first() {
        qa_exclusive_life(true, false);
    }

    /// The close of a shared log beside a publisher's first claim, which begins with its
    /// slot. `again`: another publisher had the slot, claimed before it and gives it back.
    fn qa_first_claim_beside_a_close(again: bool, closes_first: bool) {
        const TERM: u32 = 128;
        loom::model(move || {
            let tail = Arc::new(TailCells::zeroed());
            tail.store(Tail::pack(-5, 0));
            let slot = Arc::new(PublisherCells::empty());
            let places = Arc::new([FrameCells::zeroed(), FrameCells::zeroed()]);
            if again {
                assert!(slot.take(6, 6));
            }
            let claim = |tail: &TailCells, slot: &PublisherCells, places: &[FrameCells; 2]| {
                slot.enter(tail.load().raw_term_offset().into());
                let at = tail.fetch_add(64).raw_term_offset();
                if at < TERM {
                    qa_write(&places[at as usize / 64], at);
                }
            };
            let publisher = {
                let (tail, slot, places) =
                    (Arc::clone(&tail), Arc::clone(&slot), Arc::clone(&places));
                thread::spawn(move || {
                    if again {
                        claim(&tail, &slot, &places);
                        slot.empty_it();
                    }
                    assert!(slot.take(7, 9));
                    claim(&tail, &slot, &places);
                    slot.leave();
                })
            };
            let close = || tail.fetch_add(TERM).raw_term_offset().min(TERM);
            let early = closes_first.then(close);
            let seen = slot.registration_id() == Some(9);
            let word = match slot.client_id() {
                Some(_) => slot.word(),
                None => NO_CLAIM,
            };
            let end = early.unwrap_or_else(close);
            if seen && word == NO_CLAIM {
                for at in (0..end).step_by(64) {
                    let length = layout::frame_word_length(places[at as usize / 64].word());
                    assert!(length > 0, "the end is past an open place");
                }
            }
            publisher.join().unwrap();
        });
    }

    #[test]
    fn qa_a_first_claim_beside_a_close() {
        qa_first_claim_beside_a_close(false, true);
    }

    #[test]
    fn qa_a_first_claim_in_a_slot_used_before_beside_a_close() {
        qa_first_claim_beside_a_close(true, true);
    }

    #[test]
    #[should_panic(expected = "the end is past an open place")]
    fn qa_a_first_claim_beside_a_close_that_comes_after_the_words() {
        qa_first_claim_beside_a_close(false, false);
    }

    /// The close stores "ended" and gives the limit's counter to another stream after it. A
    /// publisher loads the limit and then the state: with the other's limit it is refused.
    fn qa_the_limit_of_another_stream(limit_first: bool) {
        loom::model(move || {
            let stream = Arc::new(qa_stream());
            let limit = Arc::new(AtomicI64::new(64));
            let driver = {
                let (stream, limit) = (Arc::clone(&stream), Arc::clone(&limit));
                thread::spawn(move || {
                    stream.set_ended();
                    limit.store(1_000, Ordering::Release);
                })
            };
            let early = limit_first.then(|| limit.load(Ordering::Acquire));
            let state = stream.state();
            let limit = early.unwrap_or_else(|| limit.load(Ordering::Acquire));
            assert!(limit == 64 || state == ENDED, "a claim under another stream's limit");
            driver.join().unwrap();
        });
    }

    #[test]
    fn qa_the_limit_before_the_state() {
        qa_the_limit_of_another_stream(true);
    }

    #[test]
    #[should_panic(expected = "a claim under another stream's limit")]
    fn qa_the_limit_after_the_state() {
        qa_the_limit_of_another_stream(false);
    }

    // ---- QA, evidence only: the rows of the table of pairs that had no model (918).

    const QA_TERM: u32 = 65_536;

    /// A shared log's tails and its term count, the last frame of the first term free.
    struct QaTails {
        tails: [TailCells; 3],
        count: ActiveTermCountCells,
    }

    impl QaTails {
        fn new(offset: u32) -> Self {
            let it = Self {
                tails: [TailCells::zeroed(), TailCells::zeroed(), TailCells::zeroed()],
                count: ActiveTermCountCells::zeroed(),
            };
            it.tails[0].store(Tail::pack(-5, offset));
            it.tails[1].store(Tail::pack(-7, 0));
            it.tails[2].store(Tail::pack(-6, 0));
            it
        }

        /// As `Mapped::rotate`: from the term that `count` counts.
        fn rotate(&self, count: i32) {
            let next = &self.tails[(count as usize + 1) % 3];
            let term = -5 + count;
            loop {
                let found = next.load();
                if found.term_id() != term - 2
                    || next.compare_exchange(found, Tail::pack(term + 1, 0)).is_ok()
                {
                    break;
                }
            }
            self.count.compare_exchange(count, count + 1);
        }

        /// One attempt at a claim of 64 bytes, as `TermAppender::place`: its position.
        fn claim(&self, slot: &PublisherCells) -> Option<i64> {
            let count = self.count.load();
            let active = &self.tails[count as usize % 3];
            let tail = active.load();
            if tail.term_id() != -5 + count {
                return None;
            }
            let position = |tail: Tail, offset: u32| {
                i64::from(tail.term_id() + 5) * i64::from(QA_TERM) + i64::from(offset)
            };
            slot.enter(position(tail, tail.term_offset(QA_TERM)));
            let before = active.fetch_add(64);
            if before.term_offset(QA_TERM) + 64 <= QA_TERM {
                return Some(position(before, before.raw_term_offset()));
            }
            self.rotate(before.term_id() + 5);
            slot.leave();
            None
        }

        /// As `LogBuffers::close_tail`; `next_too`: the next partition is given to no term.
        fn close(&self, next_too: bool) -> i64 {
            loop {
                let count = self.count.load();
                let active = &self.tails[count as usize % 3];
                let term = active.load().term_id();
                if term != -5 + count {
                    // The count was read before a turn and the tail after it.
                    thread::yield_now();
                    continue;
                }
                let next = &self.tails[(count as usize + 1) % 3];
                let found = next.load();
                if found.term_id() == term + 1 {
                    self.count.compare_exchange(count, count + 1);
                    continue;
                }
                assert_eq!(found.term_id(), term - 2);
                if !next_too || next.compare_exchange(found, Tail::pack(term + 2, QA_TERM)).is_ok() {
                    let last = active.fetch_add(QA_TERM);
                    return i64::from(last.term_id() + 5) * i64::from(QA_TERM)
                        + i64::from(last.term_offset(QA_TERM));
                }
            }
        }
    }

    /// Row 4: a publisher claims the last frame of a term and turns the log, beside the
    /// close. What it was given is not past the end, and with no word nothing below is open.
    fn qa_a_turn_beside_a_close(next_too: bool) {
        loom::model(move || {
            let log = Arc::new(QaTails::new(QA_TERM - 64));
            let slot = Arc::new(PublisherCells::empty());
            let places = Arc::new([FrameCells::zeroed(), FrameCells::zeroed()]);
            assert!(slot.take(7, 7));
            let publisher = {
                let (log, slot, places) =
                    (Arc::clone(&log), Arc::clone(&slot), Arc::clone(&places));
                thread::spawn(move || {
                    let mut told = 0;
                    for _ in 0..3 {
                        if let Some(at) = log.claim(&slot) {
                            qa_write(&places[usize::from(at >= i64::from(QA_TERM))], 0);
                            slot.leave();
                            told = at + 64;
                        }
                    }
                    told
                })
            };
            let end = log.close(next_too);
            if slot.word() == NO_CLAIM {
                for (at, place) in [i64::from(QA_TERM) - 64, i64::from(QA_TERM)].iter().zip(&*places) {
                    let length = layout::frame_word_length(place.word());
                    assert!(*at >= end || length > 0, "the end is past an open place");
                }
            }
            let told = publisher.join().unwrap();
            assert!(told <= end, "a claim past the end: {told}, the end {end}");
        });
    }

    #[test]
    fn qa_a_publisher_that_turns_the_log_beside_a_close() {
        qa_a_turn_beside_a_close(true);
    }

    #[test]
    #[should_panic(expected = "a claim past the end")]
    fn qa_a_publisher_that_turns_the_log_beside_a_close_of_one_tail() {
        qa_a_turn_beside_a_close(false);
    }

    /// Row 9: the driver pads the last frame of a full term and turns the log, and so does a
    /// publisher, which claims in the new term. No claim there is given twice.
    fn qa_two_turn_the_log(compares: bool) {
        loom::model(move || {
            let log = Arc::new(QaTails::new(QA_TERM));
            let slot = Arc::new(PublisherCells::empty());
            assert!(slot.take(7, 7));
            let publisher = {
                let (log, slot) = (Arc::clone(&log), Arc::clone(&slot));
                thread::spawn(move || (0..3).filter(|_| log.claim(&slot).is_some()).count())
            };
            if compares {
                log.rotate(0);
            } else if log.tails[1].load().term_id() == -7 {
                log.tails[1].store(Tail::pack(-4, 0));
                log.count.compare_exchange(0, 1);
            }
            let claims = publisher.join().unwrap();
            assert_eq!(log.count.load(), 1);
            let tail = log.tails[1].load();
            assert_eq!(tail.term_id(), -4);
            assert_eq!(tail.raw_term_offset() as usize, 64 * claims, "a place is given twice");
        });
    }

    #[test]
    fn qa_the_driver_and_a_publisher_turn_the_log() {
        qa_two_turn_the_log(true);
    }

    #[test]
    #[should_panic(expected = "a place is given twice")]
    fn qa_the_driver_and_a_publisher_turn_the_log_without_the_compare() {
        qa_two_turn_the_log(false);
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Ends {
        AsWritten,
        /// The end is stored with nobody asked.
        WithoutAsking,
        /// The publisher takes its claim back before it commits.
        WordBeforeCommit,
    }

    /// Row 10: a reader that finds the end of a shared log finds every place below it
    /// committed. The publisher's record has a value, and a release word.
    fn qa_a_reader_at_the_end(form: Ends) {
        const TERM: u32 = 128;
        loom::model(move || {
            let stream = Arc::new(qa_stream());
            let tail = Arc::new(TailCells::zeroed());
            tail.store(Tail::pack(-5, 0));
            let value = Arc::new(AtomicI64::new(-1));
            let released = Arc::new(AtomicI64::new(0));
            let place = Arc::new(FrameCells::zeroed());
            let publisher = {
                let (tail, value, released, place) = (
                    Arc::clone(&tail),
                    Arc::clone(&value),
                    Arc::clone(&released),
                    Arc::clone(&place),
                );
                thread::spawn(move || {
                    value.store(0, Ordering::Release);
                    let given = tail.fetch_add(64).raw_term_offset() < TERM;
                    if form == Ends::WordBeforeCommit {
                        value.store(-1, Ordering::Release);
                    }
                    if given {
                        qa_write(&place, 0);
                    }
                    value.store(-1, Ordering::Release);
                    released.store(1, Ordering::Release);
                })
            };
            let reader = {
                let (stream, place) = (Arc::clone(&stream), Arc::clone(&place));
                thread::spawn(move || {
                    let end = stream.end_of_stream_position();
                    if end != super::super::layout::NOT_ENDED && end > 0 {
                        let length = layout::frame_word_length(place.word());
                        assert!(length > 0, "a reader finds an open place below the end");
                    }
                })
            };
            let end = tail.fetch_add(TERM).raw_term_offset().min(TERM);
            if form == Ends::WithoutAsking
                || value.load(Ordering::Acquire) == -1
                || released.load(Ordering::Acquire) == 1
            {
                stream.set_end_of_stream_position(end.into());
            }
            publisher.join().unwrap();
            reader.join().unwrap();
        });
    }

    #[test]
    fn qa_a_reader_that_finds_the_end_finds_what_is_below_it() {
        qa_a_reader_at_the_end(Ends::AsWritten);
    }

    #[test]
    #[should_panic(expected = "a reader finds an open place below the end")]
    fn qa_a_reader_that_finds_an_end_that_did_not_wait() {
        qa_a_reader_at_the_end(Ends::WithoutAsking);
    }

    #[test]
    #[should_panic(expected = "a reader finds an open place below the end")]
    fn qa_a_reader_at_an_end_beside_a_claim_taken_back_too_early() {
        qa_a_reader_at_the_end(Ends::WordBeforeCommit);
    }

    /// Row 11: a publisher that asks for its position takes no closed tail for one.
    fn qa_a_position_beside_a_close(tail_first: bool) {
        loom::model(move || {
            let stream = Arc::new(qa_stream());
            let tail = Arc::new(TailCells::zeroed());
            tail.store(Tail::pack(-5, 64));
            let driver = {
                let (stream, tail) = (Arc::clone(&stream), Arc::clone(&tail));
                thread::spawn(move || {
                    stream.set_ended();
                    tail.fetch_add(QA_TERM);
                })
            };
            let early = tail_first.then(|| tail.load());
            let state = stream.state();
            let found = early.unwrap_or_else(|| tail.load()).raw_term_offset();
            assert!(found == 64 || state == ENDED, "a closed tail is taken for a position");
            driver.join().unwrap();
        });
    }

    #[test]
    fn qa_a_position_with_the_tail_before_the_state() {
        qa_a_position_beside_a_close(true);
    }

    #[test]
    #[should_panic(expected = "a closed tail is taken for a position")]
    fn qa_a_position_with_the_state_before_the_tail() {
        qa_a_position_beside_a_close(false);
    }

    /// Row 13: a publisher without a slot commits, and its client sends the remove after it.
    /// The driver that reads the remove counts it no more, and finds what it committed.
    fn qa_a_remove_after_the_last_commit(ordering: Ordering) {
        loom::model(move || {
            let tail = Arc::new(TailCells::zeroed());
            tail.store(Tail::pack(-5, 0));
            let place = Arc::new(FrameCells::zeroed());
            let command = Arc::new(AtomicI64::new(0));
            let publisher = {
                let (tail, place, command) =
                    (Arc::clone(&tail), Arc::clone(&place), Arc::clone(&command));
                thread::spawn(move || {
                    if tail.fetch_add(64).raw_term_offset() == 0 {
                        qa_write(&place, 0);
                    }
                    command.store(1, ordering);
                })
            };
            if command.load(Ordering::Acquire) == 1 {
                let end = tail.fetch_add(QA_TERM).raw_term_offset();
                let length = layout::frame_word_length(place.word());
                assert!(end == 0 || length > 0, "the end is past an open place");
            }
            publisher.join().unwrap();
        });
    }

    #[test]
    fn qa_a_remove_that_is_sent_with_release() {
        qa_a_remove_after_the_last_commit(Ordering::Release);
    }

    #[test]
    #[should_panic(expected = "the end is past an open place")]
    fn qa_a_remove_that_is_sent_without_release() {
        qa_a_remove_after_the_last_commit(Ordering::Relaxed);
    }

    // ---- QA, evidence only: a publisher's word that the driver gives, as a record of the
    // counters file (918, decision 24399d3c). A design and no code: plain atomics. The old
    // publisher is at its end: what it sent lies committed in the first place.

    /// The value of a record: no claim; and an exclusive publisher's, "may write".
    const NONE: i64 = i64::MAX;
    const MAY: i64 = 0;
    /// A place: claimed by a publisher, by its number below 0; committed, above; or padded.
    const PADDED: i64 = 99;

    struct QaRecord {
        value: AtomicI64,
        released: AtomicI64,
        tail: AtomicI64,
        places: [AtomicI64; 2],
        answer: AtomicI64,
        remove: AtomicI64,
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Given {
        AsWritten,
        /// The old handle stores its release word before its last value.
        ReleasedFirst,
        /// The release word is stored a second time.
        ReleasedTwice,
        /// The driver gives on a remove, which was sent before the last value.
        OnRemove,
        /// The driver gives at "no claim".
        AtNoClaim,
        /// The driver answers before it makes the record ready.
        AnswerFirst,
        /// The driver loads the tail after the word.
        TailLast,
    }

    fn qa_a_record_given_again(form: Given) {
        loom::model(move || {
            let it = Arc::new(QaRecord {
                value: AtomicI64::new(if form == Given::AtNoClaim { NONE } else { 0 }),
                released: AtomicI64::new(0),
                tail: AtomicI64::new(1),
                places: [AtomicI64::new(1), AtomicI64::new(0)],
                answer: AtomicI64::new(0),
                remove: AtomicI64::new(0),
            });
            let old = {
                let it = Arc::clone(&it);
                thread::spawn(move || {
                    // What comes too late comes at any moment: the load lets loom stop here.
                    let late = || {
                        it.answer.load(Ordering::Relaxed);
                    };
                    match form {
                        Given::ReleasedFirst => {
                            it.released.store(1, Ordering::Release);
                            late();
                            it.value.store(NONE, Ordering::Release);
                        }
                        Given::ReleasedTwice => {
                            it.value.store(NONE, Ordering::Release);
                            it.released.store(1, Ordering::Release);
                            late();
                            it.released.store(1, Ordering::Release);
                        }
                        Given::OnRemove => {
                            it.remove.store(1, Ordering::Release);
                            late();
                            it.value.store(NONE, Ordering::Release);
                            it.released.store(1, Ordering::Release);
                        }
                        _ => {
                            late();
                            it.value.store(NONE, Ordering::Release);
                            it.released.store(1, Ordering::Release);
                        }
                    }
                })
            };
            let new = {
                let it = Arc::clone(&it);
                thread::spawn(move || {
                    if it.answer.load(Ordering::Acquire) == 0 {
                        return;
                    }
                    it.value
                        .store(it.tail.load(Ordering::Acquire), Ordering::Release);
                    let at = it.tail.fetch_add(1, Ordering::AcqRel) as usize;
                    let found = it.places[at].swap(-2, Ordering::AcqRel);
                    assert_eq!(found, 0, "padded before its claim is written");
                    let found = it.places[at].swap(2, Ordering::AcqRel);
                    assert_eq!(found, -2, "padded while its message is written");
                    it.value.store(NONE, Ordering::Release);
                })
            };
            let gives = match form {
                Given::OnRemove => it.remove.load(Ordering::Acquire) == 1,
                Given::AtNoClaim => it.value.load(Ordering::Acquire) == NONE,
                _ => it.released.load(Ordering::Acquire) == 1,
            };
            if gives {
                if form == Given::AnswerFirst {
                    it.answer.store(1, Ordering::Release);
                }
                it.value.store(NONE, Ordering::Release);
                it.released.store(0, Ordering::Release);
                if form != Given::AnswerFirst {
                    it.answer.store(1, Ordering::Release);
                }
                let holds = || {
                    let lowest = it.value.load(Ordering::Acquire);
                    (it.released.load(Ordering::Acquire) == 0).then_some(lowest)
                };
                let (claimed_to, lowest) = if form == Given::TailLast {
                    let lowest = holds();
                    (it.tail.load(Ordering::Acquire), lowest)
                } else {
                    (it.tail.load(Ordering::Acquire), holds())
                };
                for at in 0..claimed_to {
                    let place = &it.places[at as usize];
                    if place.load(Ordering::Acquire) <= 0 && lowest.is_none_or(|low| low > at) {
                        place.swap(PADDED, Ordering::AcqRel);
                    }
                }
            }
            old.join().unwrap();
            new.join().unwrap();
        });
    }

    #[test]
    fn qa_given_again_as_written() {
        qa_a_record_given_again(Given::AsWritten);
    }

    #[test]
    #[should_panic(expected = "padded")]
    fn qa_given_again_with_the_answer_before_the_record() {
        qa_a_record_given_again(Given::AnswerFirst);
    }

    #[test]
    #[should_panic(expected = "padded")]
    fn qa_given_again_with_the_tail_after_the_word() {
        qa_a_record_given_again(Given::TailLast);
    }

    /// The same record, and the new publisher stands in its claim: what the old handle stores
    /// too late wipes its word, and the driver pads over it. Two threads, because loom
    /// passes over the orders of a late store where the new publisher is a third one.
    fn qa_a_record_given_again_beside_one_that_stands(form: Given) {
        loom::model(move || {
            let value = Arc::new(AtomicI64::new(if form == Given::AtNoClaim { NONE } else { 0 }));
            let released = Arc::new(AtomicI64::new(0));
            let remove = Arc::new(AtomicI64::new(0));
            let old = {
                let (value, released, remove) =
                    (Arc::clone(&value), Arc::clone(&released), Arc::clone(&remove));
                thread::spawn(move || {
                    match form {
                        Given::ReleasedFirst => released.store(1, Ordering::Release),
                        Given::OnRemove => remove.store(1, Ordering::Release),
                        _ => {}
                    }
                    value.store(NONE, Ordering::Release);
                    if form != Given::ReleasedFirst {
                        released.store(1, Ordering::Release);
                    }
                    if form == Given::ReleasedTwice {
                        released.store(1, Ordering::Release);
                    }
                })
            };
            let gives = match form {
                Given::OnRemove => remove.load(Ordering::Acquire) == 1,
                Given::AtNoClaim => value.load(Ordering::Acquire) == NONE,
                _ => released.load(Ordering::Acquire) == 1,
            };
            if gives {
                value.store(NONE, Ordering::Release);
                released.store(0, Ordering::Release);
                // The new publisher: its word, and then its place, which stays open.
                value.store(1, Ordering::Release);
                for _ in 0..2 {
                    let word = value.load(Ordering::Acquire);
                    let holds = released.load(Ordering::Acquire) == 0 && word <= 1;
                    assert!(holds, "padded while its message is written");
                    thread::yield_now();
                }
            }
            old.join().unwrap();
        });
    }

    #[test]
    fn qa_given_again_beside_one_that_stands() {
        qa_a_record_given_again_beside_one_that_stands(Given::AsWritten);
    }

    #[test]
    #[should_panic(expected = "padded")]
    fn qa_given_again_with_the_release_word_before_the_last_value() {
        qa_a_record_given_again_beside_one_that_stands(Given::ReleasedFirst);
    }

    #[test]
    #[should_panic(expected = "padded")]
    fn qa_given_again_with_the_release_word_stored_twice() {
        qa_a_record_given_again_beside_one_that_stands(Given::ReleasedTwice);
    }

    #[test]
    #[should_panic(expected = "padded")]
    fn qa_given_again_on_a_remove_before_the_last_value() {
        qa_a_record_given_again_beside_one_that_stands(Given::OnRemove);
    }

    #[test]
    #[should_panic(expected = "padded")]
    fn qa_given_again_at_no_claim() {
        qa_a_record_given_again_beside_one_that_stands(Given::AtNoClaim);
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Closes {
        AsWritten,
        /// The driver loads the tail before the release word.
        TailFirst,
        /// The publisher writes "may write" itself, and "no claim" is nobody's.
        OwnWord,
        /// The driver writes "may write" after its answer, and "no claim" is nobody's.
        DriversLate,
        /// The publisher stores its release word before its last commit.
        ReleasedEarly,
        /// The driver answers before it makes the record ready.
        AnswerFirst,
    }

    /// `at_once`: the places below the end are looked at when it is stored, as a reader may.
    fn qa_an_exclusive_close(form: Closes, at_once: bool) {
        loom::model(move || {
            let by_value = matches!(form, Closes::OwnWord | Closes::DriversLate);
            // The record's last owner has released it.
            let value = Arc::new(AtomicI64::new(NONE));
            let released = Arc::new(AtomicI64::new(1));
            let ended = Arc::new(AtomicI64::new(0));
            let tail = Arc::new(AtomicI64::new(0));
            let places = Arc::new([AtomicI64::new(0), AtomicI64::new(0)]);
            let answer = Arc::new(AtomicI64::new(0));
            let publisher = {
                let (value, released, ended, tail, places, answer) = (
                    Arc::clone(&value),
                    Arc::clone(&released),
                    Arc::clone(&ended),
                    Arc::clone(&tail),
                    Arc::clone(&places),
                    Arc::clone(&answer),
                );
                thread::spawn(move || {
                    if answer.load(Ordering::Acquire) == 0 {
                        return None;
                    }
                    if form == Closes::OwnWord {
                        value.store(MAY, Ordering::Release);
                    }
                    let mut told = 0;
                    for at in 0..2usize {
                        if ended.load(Ordering::Acquire) == 1 {
                            break;
                        }
                        tail.store(at as i64 + 1, Ordering::Release);
                        places[at].store(-1, Ordering::Release);
                        if form == Closes::ReleasedEarly && at == 1 {
                            released.store(1, Ordering::Release);
                        }
                        places[at].store(1, Ordering::Release);
                        told = at as i64 + 1;
                    }
                    if form != Closes::ReleasedEarly || told < 2 {
                        released.store(1, Ordering::Release);
                    }
                    Some(told)
                })
            };
            if form == Closes::AnswerFirst {
                answer.store(1, Ordering::Release);
            }
            if !by_value {
                value.store(MAY, Ordering::Release);
            }
            released.store(0, Ordering::Release);
            answer.store(1, Ordering::Release);
            if form == Closes::DriversLate {
                value.store(MAY, Ordering::Release);
            }
            ended.store(1, Ordering::Release);
            let early = (form == Closes::TailFirst).then(|| tail.load(Ordering::Acquire));
            let goes = (0..2).any(|_| {
                released.load(Ordering::Acquire) == 1
                    || by_value && value.load(Ordering::Acquire) == NONE
            });
            let end = goes.then(|| early.unwrap_or_else(|| tail.load(Ordering::Acquire)));
            let whole = |end: i64| {
                for place in &places[..end as usize] {
                    let found = place.load(Ordering::Acquire);
                    assert!(found > 0, "the end is past an open place");
                }
            };
            if let Some(end) = end
                && at_once
            {
                whole(end);
            }
            let told = publisher.join().unwrap();
            if let Some(end) = end {
                assert!(told.unwrap_or(0) <= end, "a message past the end");
                whole(end);
            }
            if told.is_some() {
                let last = released.load(Ordering::Acquire);
                assert_eq!(last, 1, "its release word is wiped out");
            }
        });
    }

    #[test]
    fn qa_closed_as_written() {
        qa_an_exclusive_close(Closes::AsWritten, true);
    }

    #[test]
    #[should_panic(expected = "a message past the end")]
    fn qa_closed_with_the_tail_before_the_release_word() {
        qa_an_exclusive_close(Closes::TailFirst, false);
    }

    #[test]
    #[should_panic(expected = "a message past the end")]
    fn qa_closed_with_may_write_stored_by_the_publisher() {
        qa_an_exclusive_close(Closes::OwnWord, false);
    }

    /// No red: the driver's own store comes before its own load, whoever was answered.
    #[test]
    fn qa_closed_with_may_write_stored_by_the_driver_after_its_answer() {
        qa_an_exclusive_close(Closes::DriversLate, true);
    }

    #[test]
    #[should_panic(expected = "the end is past an open place")]
    fn qa_closed_with_the_release_word_before_the_last_commit() {
        qa_an_exclusive_close(Closes::ReleasedEarly, true);
    }

    #[test]
    #[should_panic(expected = "its release word is wiped out")]
    fn qa_closed_with_the_answer_before_the_record() {
        qa_an_exclusive_close(Closes::AnswerFirst, false);
    }

    /// An add that gives up, beside the conductor: the release word is stored once. With
    /// `unsent_too` the conductor stores it also for a handle whose remove was not sent.
    fn qa_an_add_that_gives_up(unsent_too: bool) {
        const GAVE_UP: i64 = -3;
        const NOT_SENT: i64 = -2;
        loom::model(move || {
            let answered = Arc::new(AtomicI64::new(0));
            let removal = Arc::new(AtomicI64::new(0));
            let stores = Arc::new(AtomicI64::new(0));
            let user = {
                let (answered, removal, stores) =
                    (Arc::clone(&answered), Arc::clone(&removal), Arc::clone(&stores));
                thread::spawn(move || {
                    if answered.load(Ordering::Acquire) == 1 {
                        stores.fetch_add(1, Ordering::AcqRel);
                        removal.store(NOT_SENT, Ordering::Release);
                    } else {
                        removal.store(GAVE_UP, Ordering::Release);
                    }
                })
            };
            answered.store(1, Ordering::Release);
            let acts = |found: i64| found == GAVE_UP || unsent_too && found == NOT_SENT;
            let mut done = acts(removal.load(Ordering::Acquire));
            if done {
                stores.fetch_add(1, Ordering::AcqRel);
            }
            user.join().unwrap();
            if !done {
                done = acts(removal.load(Ordering::Acquire));
                if done {
                    stores.fetch_add(1, Ordering::AcqRel);
                }
            }
            assert_eq!(stores.load(Ordering::Acquire), 1, "stored once: {done}");
        });
    }

    #[test]
    fn qa_an_add_that_gives_up_is_released_once() {
        qa_an_add_that_gives_up(false);
    }

    #[test]
    #[should_panic(expected = "stored once")]
    fn qa_an_add_whose_remove_was_not_sent_is_released_twice() {
        qa_an_add_that_gives_up(true);
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Looks {
        AfterTheOpen,
        BeforeTheOpen,
        Never,
    }

    /// A driver that starts again, beside a client of the one before that opens a log by its
    /// name. The driver removes `clients/`, and the client's lock file with it, before it
    /// makes anything. The client writes into no log whose driver does not read its word.
    fn qa_a_log_opened_over_a_restart(looks: Looks) {
        loom::model(move || {
            let lock_file = Arc::new(AtomicI64::new(1));
            // Whose log has the name: the first driver's, nobody's, or the second's.
            let log = Arc::new(AtomicI64::new(1));
            let driver = {
                let (lock_file, log) = (Arc::clone(&lock_file), Arc::clone(&log));
                thread::spawn(move || {
                    lock_file.store(0, Ordering::Release);
                    log.store(0, Ordering::Release);
                    log.store(2, Ordering::Release);
                })
            };
            let attached = || lock_file.load(Ordering::Acquire) == 1;
            let before = looks != Looks::BeforeTheOpen || attached();
            let opened = log.load(Ordering::Acquire);
            let after = looks != Looks::AfterTheOpen || attached();
            if opened != 0 && before && after {
                assert_eq!(opened, 1, "it writes into the next driver's log");
            }
            driver.join().unwrap();
        });
    }

    #[test]
    fn qa_a_log_opened_over_a_restart_with_the_look_after_the_open() {
        qa_a_log_opened_over_a_restart(Looks::AfterTheOpen);
    }

    #[test]
    #[should_panic(expected = "it writes into the next driver's log")]
    fn qa_a_log_opened_over_a_restart_with_the_look_before_the_open() {
        qa_a_log_opened_over_a_restart(Looks::BeforeTheOpen);
    }

    #[test]
    #[should_panic(expected = "it writes into the next driver's log")]
    fn qa_a_log_opened_over_a_restart_without_the_look() {
        qa_a_log_opened_over_a_restart(Looks::Never);
    }
}
