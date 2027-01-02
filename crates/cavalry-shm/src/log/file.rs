// Parts of this file follow algorithms in Aeron and Agrona, Copyright 2014-2025 Real
// Logic Limited, licensed under the Apache License, Version 2.0. They were rewritten in
// Rust and changed. The NOTICE file has the whole notice.

//! The log buffer on disk: creating it, mapping it, the publisher's appender, the
//! subscriber's reader, the replayer's writer and the driver's duties, each over the
//! cells of `cells`. Every `unsafe` block that touches a mapping is in this module;
//! `cells` and `layout` never see a file.

use core::fmt;
use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;

use cavalry_proto::frame::{
    DataFrameHeader, Flags, FrameError, FrameType, HEADER_LENGTH as FRAME_HEADER_LENGTH,
};
use memmap2::{Mmap, MmapMut, MmapOptions};

use crate::allocate;
use crate::pretouch;

use super::LogError;
use super::cells::{FrameCells, MetaDataCells, PublisherCells};
use super::layout::{
    self, ClaimRefused, ENDED, HEADER_LENGTH, HeaderFields, LogDirectory, LogType,
    META_DATA_LENGTH, NO_CLAIM, NOT_ENDED, PARTITION_COUNT, Padding, Positions, Reserved, Rotation,
    Tail, aligned_length,
};

const FRAME_ALIGNMENT: u32 = cavalry_proto::frame::FRAME_ALIGNMENT as u32;
const FRAME_HEADER: u32 = FRAME_HEADER_LENGTH as u32;

/// The writable mapping of the driver and the publishers, or the read-only mapping of a
/// subscriber.
enum Map {
    Writer(MmapMut),
    Reader(Mmap),
}

/// A mapping with the header fields it was checked against. Every cell is a view at an
/// offset of `base`, and every `unsafe` block below relies on the same facts: the mapping
/// is exactly `fields.file_length()` bytes, checked in `new`, and every offset is derived
/// from `fields` or from a position or tail clamped to the term length; the base is
/// page-aligned, so a multiple of 32 keeps the 8-byte alignment the frame cells need and
/// 3 × term length, a multiple of 64 KiB, keeps the 128-byte alignment the metadata page
/// needs; and the cells are `#[repr(C)]` atomics and byte arrays in `UnsafeCell`s, valid
/// for every bit pattern, which other processes write only through the protocols `cells`
/// names.
struct Mapped {
    _map: Map,
    base: *const u8,
    length: usize,
    fields: HeaderFields,
    positions: Positions,
    writable: bool,
}

// SAFETY: `base` points into `_map`, which lives as long as `self`, and the only
// accesses through it are the atomics and the protocols of `cells`, whose types are
// `Sync`, and the body slices whose arguments are at `body` and `body_mut`; the pointer
// itself is never written after `new`.
unsafe impl Send for Mapped {}
// SAFETY: as above.
unsafe impl Sync for Mapped {}

impl Mapped {
    fn new(mut map: Map, fields: HeaderFields) -> Result<Self, LogError> {
        // The writer's pointer comes from `&mut [u8]`, so it keeps permission to write;
        // the map is never dereferenced again, so nothing invalidates it.
        let (base, length, writable) = match &mut map {
            Map::Writer(map) => (map.as_mut_ptr().cast_const(), map.len(), true),
            Map::Reader(map) => (map.as_ptr(), map.len(), false),
        };
        let needed = fields.file_length();
        if length as u64 != needed {
            return Err(LogError::Length {
                found: length as u64,
                needed,
            });
        }
        Ok(Self {
            _map: map,
            base,
            length,
            fields,
            positions: fields.positions(),
            writable,
        })
    }

    fn term_length(&self) -> u32 {
        self.fields.term_length()
    }

    fn meta(&self) -> &MetaDataCells {
        let offset = self.fields.meta_data_offset() as usize;
        debug_assert!(offset + META_DATA_LENGTH == self.length);
        // SAFETY: the mapping is exactly `file_length()` bytes (`new`), so the 4096 bytes
        // at 3 × term length are the mapping's last 4096; that offset is a multiple of
        // 64 KiB from a page-aligned base, which the page's 128-byte alignment needs;
        // `MetaDataCells` is atomics and bytes in `UnsafeCell`s; the reference lives no
        // longer than `self`, which owns the map.
        unsafe { &*self.base.add(offset).cast::<MetaDataCells>() }
    }

    /// The frame cells at `term_offset` in `partition`: a multiple of 32 at least 32
    /// below the term length, in a partition below 3, which every caller derives from a
    /// position or a clamped tail and has checked fits.
    fn frame(&self, partition: usize, term_offset: u32) -> &FrameCells {
        debug_assert!(partition < PARTITION_COUNT);
        debug_assert!(
            term_offset.is_multiple_of(FRAME_ALIGNMENT)
                && term_offset + FRAME_HEADER <= self.term_length()
        );
        let offset = partition * self.term_length() as usize + term_offset as usize;
        // SAFETY: `partition` is below 3 and `term_offset` a multiple of 32 at least 32
        // below the term length (the callers' checks, asserted above in debug builds), so
        // the 32 bytes are inside the term, which is inside the mapping; a multiple of 32
        // from a page-aligned base keeps the 8-byte alignment; `FrameCells` is an atomic
        // and bytes in an `UnsafeCell`; the reference lives no longer than `self`.
        unsafe { &*self.base.add(offset).cast::<FrameCells>() }
    }

    /// The body of the committed frame at `term_offset` with `frame_length`, which the
    /// caller acquired through the frame's word and checked with `parse_within` against
    /// the bytes left in the term.
    fn body(&self, partition: usize, term_offset: u32, frame_length: u32) -> &[u8] {
        let start =
            partition * self.term_length() as usize + term_offset as usize + FRAME_HEADER_LENGTH;
        let length = (frame_length - FRAME_HEADER) as usize;
        debug_assert!(term_offset + frame_length <= self.term_length());
        // SAFETY: `parse_within` checked `frame_length` against the bytes from the frame
        // to the end of the term, so the body is inside the term and the mapping; the
        // publisher released the positive length after writing the body and the caller
        // acquired it, so the bytes are complete; nothing rewrites a committed frame
        // until the driver cleans it, which happens only below every subscriber's
        // position, after this reader stored its own with release. A process that writes
        // here regardless breaks the spec; ADR 0010 accepts the driver's directory as
        // the trust boundary.
        unsafe { core::slice::from_raw_parts(self.base.add(start), length) }
    }

    /// The bytes of a block of committed frames: `length` bytes from `term_offset` in
    /// `partition`, which the caller scanned frame by frame, acquiring each frame's
    /// positive length through its word, headers included.
    fn block(&self, partition: usize, term_offset: u32, length: u32) -> &[u8] {
        let start = partition * self.term_length() as usize + term_offset as usize;
        debug_assert!(
            term_offset.is_multiple_of(FRAME_ALIGNMENT)
                && term_offset + length <= self.term_length()
        );
        // SAFETY: the caller acquired a positive length at `term_offset` and at the start
        // of every frame up to `term_offset + length`, each stored by its publisher with
        // release after the header's other 24 bytes and the body were written
        // (`cells::FrameCells`), so every byte of the range is complete, the eight bytes
        // of each word included, which the acquire load ordered before this read (the
        // loom model `a_block_scan_reads_the_word_it_acquired_without_a_race`); nothing
        // rewrites a committed frame until the driver cleans it, which happens only
        // below every reader's position, after this reader stored its own with release
        // (`spec/log-buffer.md`, "The driver"). The range is inside the term, which is
        // inside the mapping. A process that writes here regardless breaks the spec;
        // ADR 0010 accepts the driver's directory as the trust boundary.
        unsafe { core::slice::from_raw_parts(self.base.add(start), length as usize) }
    }

    /// The body of the frame at `term_offset` with `frame_length`, to write into until
    /// it is published: the frame a publisher has just claimed, or the one the receiver
    /// found unwritten in an image (`ImageWriter::insert`).
    #[allow(clippy::mut_from_ref)]
    fn body_mut(&self, partition: usize, term_offset: u32, frame_length: u32) -> &mut [u8] {
        debug_assert!(self.writable);
        let start =
            partition * self.term_length() as usize + term_offset as usize + FRAME_HEADER_LENGTH;
        let length = (frame_length - FRAME_HEADER) as usize;
        debug_assert!(term_offset + aligned_length(frame_length) <= self.term_length());
        // SAFETY: the caller is the only writer of these bytes until it publishes the
        // frame, by one of two invariants. In a publication's log (types 0 and 1), the
        // publisher reserved the aligned frame length at `term_offset` with the tail's
        // fetch-and-add, or owns the tail (type 1), so no other publisher writes them;
        // the slice lives as long as the `BufferClaim`, which publishes or aborts the
        // frame when it ends, and the driver's unblock rewrites an abandoned claim only
        // after the unblock timeout, a bound in time. In an image (type 2),
        // `ImageWriter::insert` loaded a frame word of 0 at `term_offset` with acquire
        // before any write, the invariant `cells::FrameCells::insert_rest` names: the
        // driver's receiver is the sole writer of an image's terms, writes a frame once,
        // and cleans a term only below every subscriber's position, so a word of 0 means
        // nobody is writing or reading these bytes (`spec/udp.md`, "The receiver", step
        // 2; the loom model `a_reader_acquires_the_frame_the_receiver_inserted`). In
        // both, readers read a body only after acquiring a positive length, which the
        // claim's commit or the insert's last store releases after the writes through
        // this slice (`spec/log-buffer.md`, "Reading"). The mapping is writable (asserted
        // above).
        unsafe { core::slice::from_raw_parts_mut(self.base.cast_mut().add(start), length) }
    }

    fn require_writable(&self) -> Result<(), LogError> {
        if self.writable {
            Ok(())
        } else {
            Err(LogError::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "the log buffer was opened read-only; open it writable to publish or to run the driver's duties",
            )))
        }
    }

    /// The active term count and the active tail, as a publisher or the driver loads
    /// them, with the spec's `tail` check.
    fn active(&self) -> Result<(i32, Tail), LogError> {
        let meta = self.meta();
        let count = meta.active_term_count.load();
        let tail = meta.tails[Positions::partition_of_count(count)].load();
        let expected = self.positions.initial_term_id().wrapping_add(count);
        // Built out only to measure the check's cost (ADR 0010; `just bench-unchecked`).
        #[cfg(not(cavalry_unchecked))]
        if tail.term_id() != expected {
            return Err(LogError::Tail {
                found: tail.term_id(),
                expected,
            });
        }
        #[cfg(cavalry_unchecked)]
        let _ = expected;
        Ok((count, tail))
    }

    /// Rotation, as `spec/log-buffer.md` says: compare-and-swap the next partition's
    /// tail while it still holds the term three back, then the active term count.
    fn rotate(&self, rotation: &Rotation, term_count: i32) -> bool {
        let meta = self.meta();
        let tails = &meta.tails[rotation.next_partition];
        loop {
            let found = tails.load();
            if found.term_id() != rotation.expected_term_id {
                break;
            }
            if tails.compare_exchange(found, rotation.next_tail).is_ok() {
                break;
            }
        }
        meta.active_term_count
            .compare_exchange(term_count, rotation.next_term_count)
    }

    /// Writes a padding frame over `padding` in `partition` of term `term_id`, by the
    /// claim protocol with type 0.
    fn pad(
        &self,
        partition: usize,
        term_id: i32,
        padding: Padding,
        default_header: &[u8; FRAME_HEADER_LENGTH],
    ) {
        let claimed = layout::claim_header(
            default_header,
            padding.term_offset,
            padding.frame_length,
            term_id,
            0,
        );
        let frame = self.frame(partition, padding.term_offset);
        frame.claim(&claimed);
        frame.publish(layout::frame_word(&layout::aborted_header(&claimed)));
    }
}

/// Why a claim or an offer did not write: the spec's four results that are not a claim,
/// and the caller's own error, a message longer than the log allows. The caller decides
/// what to do: wait on `BackPressured`, retry at once on `AdminAction`, close on
/// `MaxPositionExceeded`. Nothing was written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ClaimError {
    /// No subscriber has a position on this log, and the position is at the limit.
    NotConnected,
    /// The slowest subscriber is a window behind: try again later.
    BackPressured,
    /// A rotation happened: try again at once, in the next term.
    AdminAction,
    /// The stream reached the largest position its term length allows: close the
    /// publication and create a new one.
    MaxPositionExceeded,
    /// The driver has ended the stream: add the publication again, for a new one.
    Closed,
    /// A message longer than the log allows: MTU length − 32 for a claim, the smaller of
    /// term length ÷ 8 and 16 MiB for an offer.
    TooLong {
        /// The length asked for.
        found: usize,
        /// The longest this log allows.
        limit: usize,
    },
}

impl ClaimError {
    /// The result's name: `not-connected`, `back-pressured`, `admin-action`,
    /// `max-position-exceeded` or `too-long`.
    pub const fn reason(self) -> &'static str {
        match self {
            ClaimError::NotConnected => "not-connected",
            ClaimError::BackPressured => "back-pressured",
            ClaimError::AdminAction => "admin-action",
            ClaimError::MaxPositionExceeded => "max-position-exceeded",
            ClaimError::Closed => "closed",
            ClaimError::TooLong { .. } => "too-long",
        }
    }
}

impl From<ClaimRefused> for ClaimError {
    fn from(refused: ClaimRefused) -> Self {
        match refused {
            ClaimRefused::NotConnected => ClaimError::NotConnected,
            ClaimRefused::BackPressured => ClaimError::BackPressured,
            ClaimRefused::AdminAction => ClaimError::AdminAction,
            ClaimRefused::MaxPositionExceeded => ClaimError::MaxPositionExceeded,
        }
    }
}

impl fmt::Display for ClaimError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const DOC: &str = cavalry_proto::doc_url!("reference/log-buffer", "claim-commit-and-abort");
        let reason = self.reason();
        match self {
            ClaimError::NotConnected => write!(
                f,
                "claim refused ({reason}): no subscriber has a position on this log; nothing is lost, \
                 try again when one connects; see {DOC}"
            ),
            ClaimError::BackPressured => write!(
                f,
                "claim refused ({reason}): the slowest subscriber is a window behind; try again later, \
                 and read subscription.position to find it; see {DOC}"
            ),
            ClaimError::AdminAction => write!(
                f,
                "claim refused ({reason}): the term rotated; try again at once; see {DOC}"
            ),
            ClaimError::MaxPositionExceeded => write!(
                f,
                "claim refused ({reason}): the stream reached the largest position its term length \
                 allows; close the publication and create a new one, with a longer term to make this \
                 rarer; see {DOC}"
            ),
            ClaimError::Closed => write!(
                f,
                "claim refused ({reason}): the driver has ended this stream; add the \
                 publication again; see {DOC}"
            ),
            ClaimError::TooLong { found, limit } => write!(
                f,
                "claim refused ({reason}): a message of {found} bytes, this log allows {limit}; split the \
                 message, or create the publication with a longer term or MTU; see {DOC}"
            ),
        }
    }
}

impl std::error::Error for ClaimError {}

/// What the driver's unblock did (`spec/log-buffer.md`, "The driver").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnblockOutcome {
    /// The frame at the consumer position is committed, or a claim there is still in
    /// progress with nothing beyond it: nothing to do.
    NoAction,
    /// A padding frame now covers the stale claim or the zero gap.
    Unblocked,
    /// A padding frame covers the rest of the term, and the stream rotated.
    UnblockedToEnd,
    /// The consumer position was the first byte of the term after the active one: the
    /// stream rotated.
    Rotated,
}

/// One log buffer: the mapping the driver created or a client opened. `Send` and
/// `Sync`: a [`TermAppender`] or a [`TermReader`] made from it keeps the mapping alive on
/// its own, and the driver's duties are methods here.
pub struct LogBuffers {
    mapped: Arc<Mapped>,
}

impl LogBuffers {
    /// Creates `dir/publications/<correlation id>.logbuffer` for `fields` and publishes
    /// it: sizes the file, sets tail 0 to (initial term id, 0) and tails 1 and 2 to the
    /// terms two and one back, the end of stream position to not ended, is connected
    /// to 0, and writes the header magic-last (`spec/log-buffer.md`, "Metadata page").
    /// A file already at that path is [`LogError::Io`], and stays. A log that cannot
    /// be created leaves no file: where the sizing, the mapping or the touch of every
    /// page fails after this call created the file, as in a directory with no room,
    /// the file is removed before the error is returned (`spec/log-buffer.md`, "File";
    /// ADR 0172).
    pub fn create(dir: &Path, fields: &HeaderFields) -> Result<Self, LogError> {
        Self::create_at(dir, fields, 0)
    }

    /// [`LogBuffers::create`] at `position`: the active term count is the position's
    /// term count, the tail of its partition is its term id at its term offset, and the
    /// other two tails hold the terms three back from the two terms that follow, so
    /// that the first frame written lands at the position and rotation finds what it
    /// expects. A replay's log is created this way, at the replay's start position, so
    /// that its positions are the recording's (`spec/log-buffer.md`, "Metadata page";
    /// ADR 0030). A position that is not a multiple of 32 from 0 to below the largest
    /// position is [`LogError::Position`], with nothing created.
    pub fn create_at(dir: &Path, fields: &HeaderFields, position: i64) -> Result<Self, LogError> {
        let positions = fields.positions();
        let limit = positions.max_position();
        if position < 0 || position >= limit || position % i64::from(FRAME_ALIGNMENT) != 0 {
            return Err(LogError::Position {
                found: position,
                current: 0,
                limit,
            });
        }
        let path = dir.join(fields.file_name());
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)?;
        // From here the file is this call's. A log that is not created leaves no
        // file (`spec/log-buffer.md`, "File"; ADR 0172): whatever fails below,
        // the sizing, the mapping, the touch of every page or the header, the file
        // is removed before the error is returned, and with it the pages the
        // filesystem had given it. The file's name holds the command's correlation
        // id, so a caller that asks again would leave one more each time, and the
        // first would keep what room a full directory had left (GitHub issue 238).
        // A file that was already at the path failed the open above, and is not
        // this call's to remove.
        match Self::fill(&file, fields, &positions, position) {
            Ok(mapped) => Ok(Self { mapped }),
            Err(error) => {
                drop(file);
                // The error returned is the creation's: a file that cannot be
                // removed either, as in a directory made read-only meanwhile, stays.
                let _ = std::fs::remove_file(&path);
                Err(error)
            }
        }
    }

    /// Sizes, maps and touches the file [`LogBuffers::create_at`] has just created, and
    /// publishes its header at `position`. An error drops the mapping it made, so that
    /// the caller's removal of the file gives its pages back.
    fn fill(
        file: &std::fs::File,
        fields: &HeaderFields,
        positions: &Positions,
        position: i64,
    ) -> Result<Arc<Mapped>, LogError> {
        let length = fields.file_length();
        allocate::sized(file, length)?;
        // SAFETY: memmap2 marks mapping a file `unsafe` because another process could
        // truncate it under the mapping and turn a load into a fault. The caller,
        // `create_at`, has just created the file, in the driver's directory, the trust
        // boundary every shared layout assumes (ADR 0010 bounds the values a peer
        // writes, not whether the file exists); a truncation is a fault, never silent
        // misbehaviour.
        let map = unsafe { MmapOptions::new().len(length as usize).map_mut(file)? };
        pretouch::writable(&map)?;
        let mapped = Arc::new(Mapped::new(Map::Writer(map), *fields)?);
        let meta = mapped.meta();
        // The term count fits an i32: the position is below term length × 2^31.
        let term_count = positions.term_count_of(position) as i32;
        let term_id = positions.term_id_of(position);
        let active = Positions::partition_of_count(term_count);
        meta.tails[active].store(Tail::pack(term_id, positions.term_offset_of(position)));
        for back in 1..PARTITION_COUNT {
            // The partition `back` terms on holds the term three back from that one.
            let partition = (active + back) % PARTITION_COUNT;
            let held = term_id
                .wrapping_add(back as i32)
                .wrapping_sub(PARTITION_COUNT as i32);
            meta.tails[partition].store(Tail::pack(held, 0));
        }
        meta.active_term_count.store(term_count);
        meta.stream.set_end_of_stream_position(NOT_ENDED);
        meta.stream.set_connected(false);
        for publisher in &meta.publishers {
            publisher.empty_it();
        }
        meta.header.publish(fields);
        Ok(mapped)
    }

    /// Opens the log of publication `correlation_id` under `dir`, writable for a
    /// publisher or the driver and read-only for a subscriber, and runs the spec's
    /// checks in the spec's order (`spec/log-buffer.md`, "What a reader rejects"): the
    /// file's size (`too-short`), the header read once from the file (`not-ready` to
    /// `length`), then the header again through the final mapping, which must equal the
    /// first read (`changed`).
    pub fn open(dir: &Path, correlation_id: i64, writable: bool) -> Result<Self, LogError> {
        Self::open_path(dir.join(layout::file_name(correlation_id)), writable)
    }

    /// [`LogBuffers::open`] for the image `correlation_id`, whose log is
    /// `dir/images/<correlation id>.logbuffer` (ADR 0040).
    pub fn open_image(dir: &Path, correlation_id: i64, writable: bool) -> Result<Self, LogError> {
        Self::open_path(dir.join(layout::image_file_name(correlation_id)), writable)
    }

    /// [`LogBuffers::open`] for the log a `publication ready` or `available image`
    /// event names: `directory` and `correlation_id` from [`layout::parse_file_name`].
    pub fn open_named(
        dir: &Path,
        directory: LogDirectory,
        correlation_id: i64,
        writable: bool,
    ) -> Result<Self, LogError> {
        match directory {
            LogDirectory::Images => Self::open_image(dir, correlation_id, writable),
            LogDirectory::Publications => Self::open(dir, correlation_id, writable),
        }
    }

    fn open_path(path: std::path::PathBuf, writable: bool) -> Result<Self, LogError> {
        let mut file = OpenOptions::new().read(true).write(writable).open(&path)?;
        let file_length = file.metadata()?.len();
        if file_length < META_DATA_LENGTH as u64 {
            return Err(LogError::TooShort { given: file_length });
        }
        let mut probe = [0u8; HEADER_LENGTH];
        file.seek(SeekFrom::Start(file_length - META_DATA_LENGTH as u64))?;
        file.read_exact(&mut probe)?;
        let first = layout::parse_header(&probe, file_length)?;
        // SAFETY: as at `create`: memmap2 marks the mapping `unsafe` because another
        // process could truncate the file underneath it, and the driver's directory is
        // the trust boundary; a truncation faults, never lies.
        let map = if writable {
            let map = unsafe {
                MmapOptions::new()
                    .len(file_length as usize)
                    .map_mut(&file)?
            };
            pretouch::writable(&map)?;
            Map::Writer(map)
        } else {
            // SAFETY: as above.
            let map = unsafe { MmapOptions::new().len(file_length as usize).map(&file)? };
            pretouch::readable(&map)?;
            Map::Reader(map)
        };
        let mapped = Mapped::new(map, first)?;
        let second = mapped.meta().header.read(file_length)?;
        if second != first {
            return Err(LogError::Changed);
        }
        Ok(Self {
            mapped: Arc::new(mapped),
        })
    }

    /// The header's fields.
    pub fn header(&self) -> HeaderFields {
        self.mapped.fields
    }

    /// The position arithmetic of this log.
    pub fn positions(&self) -> Positions {
        self.mapped.positions
    }

    /// The tail of `partition`, taken modulo 3, with an acquire load.
    pub fn tail(&self, partition: usize) -> Tail {
        self.mapped.meta().tails[partition % PARTITION_COUNT].load()
    }

    /// The active term count, with an acquire load.
    pub fn active_term_count(&self) -> i32 {
        self.mapped.meta().active_term_count.load()
    }

    /// The producer position: the position of the active tail. [`LogError::Tail`] when
    /// the active tail's term id is not the active term's, which the driver reports.
    pub fn producer_position(&self) -> Result<i64, LogError> {
        let (_, tail) = self.mapped.active()?;
        let positions = self.mapped.positions;
        Ok(positions.position(tail.term_id(), tail.term_offset(positions.term_length())))
    }

    /// Whether at least one subscriber has a position on this log.
    pub fn is_connected(&self) -> bool {
        self.mapped.meta().stream.is_connected()
    }

    /// The driver sets whether a subscriber has a position on this log.
    pub fn set_connected(&self, connected: bool) -> Result<(), LogError> {
        self.mapped.require_writable()?;
        self.mapped.meta().stream.set_connected(connected);
        Ok(())
    }

    /// The end of stream position: [`layout::NOT_ENDED`] while the publication is open.
    pub fn end_of_stream_position(&self) -> i64 {
        self.mapped.meta().stream.end_of_stream_position()
    }

    /// The driver sets the end of stream position when the publication is closed.
    pub fn set_end_of_stream_position(&self, position: i64) -> Result<(), LogError> {
        self.mapped.require_writable()?;
        self.mapped
            .meta()
            .stream
            .set_end_of_stream_position(position);
        Ok(())
    }

    /// How far the frames from position `from`, where a frame begins, are committed, for
    /// the driver's cleaning: the position after the last committed frame that begins
    /// below `to`, within `from`'s term. An answer below both `to` and the end of that
    /// term is the place of a claim that is still open, which its publisher can yet write
    /// into: the driver cleans no byte from there on (`spec/log-buffer.md`, "The driver",
    /// "Cleaning"; ADR 0237). Each frame's length is an acquire load, so what its
    /// publisher wrote comes before what the cleaning writes over it. A length that no
    /// frame at its place can have is [`LogError::Frame`]: nothing tells where the next
    /// frame begins.
    pub fn committed_to(&self, from: i64, to: i64) -> Result<i64, LogError> {
        let positions = self.mapped.positions;
        if to <= from || from < 0 || from % i64::from(FRAME_ALIGNMENT) != 0 {
            return Ok(from);
        }
        let term_length = positions.term_length();
        let partition = positions.partition_of(from);
        let begin = positions.term_offset_of(from);
        let until = (to - from).min(i64::from(term_length - begin)) as u32 + begin;
        let mut offset = begin;
        while offset < until {
            let length = layout::frame_word_length(self.mapped.frame(partition, offset).word());
            if length == 0 {
                break;
            }
            let left = term_length - offset;
            let magnitude = length.unsigned_abs();
            if magnitude < FRAME_HEADER || magnitude > left {
                return Err(LogError::Frame(cavalry_proto::frame::FrameError::Length {
                    found: i64::from(length),
                    limit: left as usize,
                }));
            }
            if length < 0 {
                break;
            }
            offset += layout::aligned_length(magnitude);
        }
        Ok(from + i64::from(offset - begin))
    }

    /// The driver's cleaning: zeroes the bytes from position `from` up to `to`, one
    /// term at a time, with the first eight bytes of the range zeroed first, before a
    /// release fence, and again last with a release store, and returns the new clean
    /// position: the end of the range cleaned, which is `to` or the end of `from`'s term,
    /// whichever is first. The caller cleans only below the slowest subscriber's position
    /// and what [`committed_to`](Self::committed_to) answers, before it raises the limit
    /// (`spec/log-buffer.md`, "The driver").
    pub fn clean(&self, from: i64, to: i64) -> Result<i64, LogError> {
        self.mapped.require_writable()?;
        let positions = self.mapped.positions;
        if to <= from || from < 0 || from % i64::from(FRAME_ALIGNMENT) != 0 {
            return Ok(from);
        }
        let term_length = positions.term_length();
        let partition = positions.partition_of(from);
        let offset = positions.term_offset_of(from);
        let length = (to - from).min(i64::from(term_length - offset)) as u32 / FRAME_ALIGNMENT
            * FRAME_ALIGNMENT;
        if length == 0 {
            return Ok(from);
        }
        self.mapped.frame(partition, offset).clean_begin();
        for cell in (offset + FRAME_ALIGNMENT..offset + length).step_by(FRAME_ALIGNMENT as usize) {
            self.mapped.frame(partition, cell).clean_rest();
        }
        self.mapped.frame(partition, offset).clean_first();
        Ok(from + i64::from(length))
    }

    /// The driver's unblocking at `consumer_position`, the slowest subscriber's position
    /// that has not moved for the unblock timeout, or the place of an open claim below it
    /// at which the cleaning has stood for as long (`spec/log-buffer.md`, "The driver"):
    /// a stale claim becomes a padding frame, a gap of zeros before a later frame
    /// becomes one, a gap to the end of the term becomes one and the stream rotates, and
    /// a consumer position at the start of the next term rotates.
    pub fn unblock(&self, consumer_position: i64) -> Result<UnblockOutcome, LogError> {
        self.mapped.require_writable()?;
        let positions = self.mapped.positions;
        let term_length = positions.term_length();
        if consumer_position < 0 || consumer_position % i64::from(FRAME_ALIGNMENT) != 0 {
            return Err(LogError::Position {
                found: consumer_position,
                current: 0,
                limit: positions.max_position(),
            });
        }
        let blocked_count = positions.term_count_of(consumer_position) as i32;
        let blocked_offset = positions.term_offset_of(consumer_position);
        let meta = self.mapped.meta();
        let active = meta.active_term_count.load();
        let default_header = self.mapped.fields.default_frame_header();
        if active == blocked_count.wrapping_sub(1) && blocked_offset == 0 {
            let term_id = meta.tails[Positions::partition_of_count(active)]
                .load()
                .term_id();
            self.mapped.rotate(&rotation_after(active, term_id), active);
            return Ok(UnblockOutcome::Rotated);
        }
        let partition = Positions::partition_of_count(blocked_count);
        let raw = meta.tails[partition].load();
        // A place that only the cleaning waits for can be two terms behind the publishers,
        // and the partition's tail then says the next term that will use it: the place's
        // own term is full.
        let term_id = positions.term_id_of(consumer_position);
        let tail_offset = if raw.term_id().wrapping_sub(term_id) > 0 {
            term_length
        } else {
            raw.term_offset(term_length)
        };
        let first = self.mapped.frame(partition, blocked_offset);
        let length = layout::frame_word_length(first.word());
        if length < 0 {
            let magnitude = length.checked_neg().and_then(|m| u32::try_from(m).ok());
            let Some(padding) =
                magnitude.filter(|&m| m >= FRAME_HEADER && m <= term_length - blocked_offset)
            else {
                return Err(LogError::Frame(cavalry_proto::frame::FrameError::Length {
                    found: i64::from(length),
                    limit: (term_length - blocked_offset) as usize,
                }));
            };
            self.mapped.pad(
                partition,
                term_id,
                Padding {
                    term_offset: blocked_offset,
                    frame_length: padding,
                },
                &default_header,
            );
            return Ok(UnblockOutcome::Unblocked);
        }
        if length > 0 {
            return Ok(UnblockOutcome::NoAction);
        }
        let mut current = blocked_offset + FRAME_ALIGNMENT;
        while current < tail_offset {
            if layout::frame_word_length(self.mapped.frame(partition, current).word()) != 0 {
                if self.zeroed_between(partition, blocked_offset, current) {
                    let padding = Padding {
                        term_offset: blocked_offset,
                        frame_length: current - blocked_offset,
                    };
                    self.mapped
                        .pad(partition, term_id, padding, &default_header);
                    return Ok(UnblockOutcome::Unblocked);
                }
                return Ok(UnblockOutcome::NoAction);
            }
            current += FRAME_ALIGNMENT;
        }
        if current == term_length && layout::frame_word_length(first.word()) == 0 {
            let padding = Padding {
                term_offset: blocked_offset,
                frame_length: term_length - blocked_offset,
            };
            self.mapped
                .pad(partition, term_id, padding, &default_header);
            self.mapped
                .rotate(&rotation_after(blocked_count, term_id), blocked_count);
            return Ok(UnblockOutcome::UnblockedToEnd);
        }
        Ok(UnblockOutcome::NoAction)
    }

    /// The driver ends the stream: every claim and offer that begins after this is
    /// [`ClaimError::Closed`], whatever the limit says. It is never taken back.
    pub fn set_ended(&self) -> Result<(), LogError> {
        self.mapped.require_writable()?;
        self.mapped.meta().stream.set_ended();
        Ok(())
    }

    /// Whether the driver has ended the stream.
    pub fn has_ended(&self) -> bool {
        self.mapped.meta().stream.state() == ENDED
    }

    /// The publishers that have a slot in this log, in the order of the slots.
    pub fn publishers(&self) -> impl Iterator<Item = PublisherSlot> + '_ {
        self.mapped
            .meta()
            .publishers
            .iter()
            .enumerate()
            .filter_map(|(index, cells)| {
                cells.client_id().map(|client_id| {
                    crate::step!("driver: word");
                    let registration_id = cells.registration_id();
                    crate::step!("driver: registration");
                    PublisherSlot {
                        index,
                        client_id,
                        registration_id,
                        word: cells.word(),
                    }
                })
            })
    }

    /// Empties every slot of client `client_id`, of which nothing is left that could
    /// store: the driver holds its lock (ADR 0179).
    pub fn empty_slots_of(&self, client_id: i64) -> Result<(), LogError> {
        self.mapped.require_writable()?;
        for cells in &self.mapped.meta().publishers {
            if cells.client_id() == Some(client_id) {
                cells.empty_it();
            }
        }
        Ok(())
    }

    /// One look at `place`, a frame's beginning, for the driver: whether it is open, and
    /// which publishers may still write there. `claimed_to` is the producer position,
    /// **which the caller loaded before this call**: the words come after it and the
    /// place last. In this order a publisher that claimed the place is seen by its word,
    /// and one that has committed it is seen by the place.
    pub fn look(&self, place: i64, claimed_to: i64) -> Result<Look, LogError> {
        let positions = self.mapped.positions;
        if place < 0 || place % i64::from(FRAME_ALIGNMENT) != 0 {
            return Err(LogError::Position {
                found: place,
                current: 0,
                limit: positions.max_position(),
            });
        }
        let mut holders = 0u32;
        let mut lowest = NO_CLAIM;
        crate::step!("driver: words");
        let early = crate::broken!("the word before the place").then(|| {
            let word = self
                .mapped
                .frame(positions.partition_of(place), positions.term_offset_of(place))
                .word();
            crate::step!("driver: words after the place");
            word
        });
        for publisher in self.publishers() {
            lowest = lowest.min(publisher.word);
            if publisher.word <= place {
                holders |= 1 << publisher.index;
            }
        }
        let claimed_to = if crate::broken!("the tail before the word") {
            self.producer_position()?
        } else {
            claimed_to
        };
        let frame = self.mapped.frame(
            positions.partition_of(place),
            positions.term_offset_of(place),
        );
        crate::step!("driver: place");
        let word = early.unwrap_or_else(|| frame.word());
        let length = layout::frame_word_length(word);
        // The place is loaded once more after the proof: its publisher may have committed
        // and gone on between the two.
        let left = (length < 0 && self.mapped.fields.log_type() == LogType::Exclusive)
            .then(|| {
                if crate::broken!("a store behind") {
                    let end = place + i64::from(aligned_length(length.unsigned_abs()));
                    return (end < claimed_to).then_some(end);
                }
                if crate::broken!("the proof before the second look") && frame.word() != word {
                    return None;
                }
                crate::step!("driver: behind the place");
                self.end_with_a_store_behind(place, length.unsigned_abs())
            })
            .flatten()
            .filter(|_| {
                crate::step!("driver: place again");
                crate::broken!("the second look")
                    || crate::broken!("the proof before the second look")
                    || frame.word() == word
            });
        crate::step!("driver: looked");
        Ok(Look {
            open: claimed_to > place && length <= 0,
            left,
            holders,
            lowest,
        })
    }

    /// The end of the frame of `length` bytes at `place`, when its publisher has written
    /// behind it: the word at exactly its end is not 0, which it is until then, as each
    /// reader that comes there relies on. Or the log has turned to a later term, when the
    /// frame ends with its own.
    fn end_with_a_store_behind(&self, place: i64, length: u32) -> Option<i64> {
        let positions = self.mapped.positions;
        let left = positions.term_length() - positions.term_offset_of(place);
        if !(FRAME_HEADER..=left).contains(&length) {
            return None;
        }
        let end = place + i64::from(aligned_length(length));
        let written = if aligned_length(length) < left {
            self.mapped
                .frame(positions.partition_of(end), positions.term_offset_of(end))
                .word()
                != 0
        } else {
            let count = positions.term_count_of(place) as i32;
            self.active_term_count().wrapping_sub(count) > 0
        };
        written.then_some(end)
    }

    /// The offset in `place`'s term at which `to` stands, or the term's end.
    fn end_within_term(&self, place: i64, to: i64) -> u32 {
        let positions = self.mapped.positions;
        let begin = positions.term_offset_of(place);
        let left = positions.term_length() - begin;
        begin + (to - place).clamp(0, i64::from(left)) as u32
    }

    /// Writes a padding frame over each open place from `from`, a frame's beginning, up
    /// to `to`, within `from`'s term, and returns how many it wrote. The caller has
    /// looked ([`look`](Self::look)): nobody who could still write stands below `to`,
    /// and `to` is at most the producer position that the look was given. A concurrent
    /// log whose term is full with this rotates, as the publisher would have.
    pub fn pad_open_places(&self, from: i64, to: i64) -> Result<u32, LogError> {
        self.mapped.require_writable()?;
        let positions = self.mapped.positions;
        let term_length = positions.term_length();
        let partition = positions.partition_of(from);
        let term_id = positions.term_id_of(from);
        let until = self.end_within_term(from, to);
        let default_header = self.mapped.fields.default_frame_header();
        let word = |offset| layout::frame_word_length(self.mapped.frame(partition, offset).word());
        let mut offset = positions.term_offset_of(from);
        let mut padded = 0;
        while offset < until {
            crate::step!("driver: place to pad");
            let length = word(offset);
            let magnitude = length.unsigned_abs();
            let left = term_length - offset;
            if length != 0 && (magnitude < FRAME_HEADER || magnitude > left) {
                return Err(LogError::Frame(cavalry_proto::frame::FrameError::Length {
                    found: i64::from(length),
                    limit: left as usize,
                }));
            }
            let frame_length = if length == 0 {
                let mut next = offset + FRAME_ALIGNMENT;
                while next < until && word(next) == 0 {
                    next += FRAME_ALIGNMENT;
                }
                next - offset
            } else {
                magnitude
            };
            // The look found the first place open, and it is loaded again just above.
            let unread = offset == positions.term_offset_of(from)
                && crate::broken!("the place again before the padding");
            if length <= 0 || unread {
                let padding = Padding {
                    term_offset: offset,
                    frame_length,
                };
                self.mapped
                    .pad(partition, term_id, padding, &default_header);
                padded += 1;
            }
            offset += aligned_length(frame_length);
        }
        if padded > 0
            && offset == term_length
            && self.mapped.fields.log_type() == LogType::Concurrent
        {
            let count = positions.term_count_of(from) as i32;
            self.mapped.rotate(&rotation_after(count, term_id), count);
        }
        Ok(padded)
    }

    /// The driver closes a concurrent log's tail for good and returns where the stream
    /// ends: no claim gets a place from here on, also one whose publisher had looked at
    /// "is connected" and at the limit before [`set_ended`](Self::set_ended) and adds
    /// only now. The next partition is given to no term, with an offset of a whole term,
    /// so nobody rotates into it, and the active tail is filled; what the last add
    /// returns is the end. **The tail says nothing afterwards**: the caller keeps the end
    /// and loads the producer position no more.
    pub fn close_tail(&self) -> Result<i64, LogError> {
        self.mapped.require_writable()?;
        if self.mapped.fields.log_type() != LogType::Concurrent {
            return Err(LogError::Type {
                found: self.mapped.fields.log_type() as i32,
            });
        }
        let positions = self.mapped.positions;
        let term_length = positions.term_length();
        let meta = self.mapped.meta();
        loop {
            let (count, tail) = self.mapped.active()?;
            let rotation = rotation_after(count, tail.term_id());
            let next = &meta.tails[rotation.next_partition];
            let found = next.load();
            if found.term_id() == rotation.next_tail.term_id() {
                // Somebody is rotating: the count is raised for them, and the next term
                // is the one to close.
                meta.active_term_count
                    .compare_exchange(count, rotation.next_term_count);
                continue;
            }
            if found.term_id() != rotation.expected_term_id {
                return Err(LogError::Tail {
                    found: found.term_id(),
                    expected: rotation.expected_term_id,
                });
            }
            let nobodys = Tail::pack(rotation.next_tail.term_id().wrapping_add(1), term_length);
            if next.compare_exchange(found, nobodys).is_ok() {
                let partition = Positions::partition_of_count(count);
                let last = meta.tails[partition].fetch_add(term_length);
                return Ok(positions.position(last.term_id(), last.term_offset(term_length)));
            }
        }
    }

    /// Whether every frame word from `from` up to `until` in `partition` is 0.
    fn zeroed_between(&self, partition: usize, from: u32, until: u32) -> bool {
        (from..until)
            .step_by(FRAME_ALIGNMENT as usize)
            .all(|offset| {
                layout::frame_word_length(self.mapped.frame(partition, offset).word()) == 0
            })
    }

    /// A publisher's appender on this log, which must be writable and not an image:
    /// [`LogError::Type`] on type 2, whose terms the receiver writes.
    pub fn appender(&self) -> Result<TermAppender, LogError> {
        TermAppender::new(Arc::clone(&self.mapped))
    }

    /// The appender of a publisher of client `client_id`, which takes a slot in a
    /// the log: there it says where it may still write, so that the driver pads no place
    /// of a publisher that lives. In an exclusive log it says so once, for as long as it
    /// has the slot. With every slot taken it has none, and the driver takes it for one
    /// that may write anywhere.
    pub fn appender_of(
        &self,
        client_id: i64,
        registration_id: i64,
    ) -> Result<TermAppender, LogError> {
        let mut appender = TermAppender::new(Arc::clone(&self.mapped))?;
        let publishers = &self.mapped.meta().publishers;
        appender.own = publishers
            .iter()
            .position(|cells| cells.take(client_id, registration_id));
        if appender.exclusive.is_none() {
            appender.slot = appender.own;
        } else if let Some(cells) = publisher(&self.mapped, appender.own) {
            // No store for each message in the log that people choose for its speed: the
            // word says for as long as the handle lives that its publisher may write.
            cells.enter(0);
        }
        Ok(appender)
    }

    /// The driver's receiver's writer on this log, which must be writable and of type
    /// 2, an image: [`LogError::Type`] otherwise (`spec/udp.md`, "The receiver"; ADR
    /// 0040).
    pub fn image_writer(&self) -> Result<ImageWriter, LogError> {
        ImageWriter::new(Arc::clone(&self.mapped))
    }

    /// A subscriber's reader on this log, starting at `position`, a multiple of 32 from
    /// 0 to below the largest position; otherwise [`LogError::Position`].
    pub fn reader(&self, position: i64) -> Result<TermReader, LogError> {
        TermReader::new(Arc::clone(&self.mapped), position)
    }

    /// The replayer's writer on this log, which must be writable and of type 1
    /// (exclusive), at the active tail: the frames it writes carry
    /// `recorded_session_id` and `recorded_stream_id`, the recording's, which it checks
    /// and replaces with this log's (ADR 0030). [`LogError::Type`] on a concurrent log,
    /// [`LogError::Tail`] when the active tail is not the active term's.
    pub fn writer(
        &self,
        recorded_session_id: i32,
        recorded_stream_id: i32,
    ) -> Result<TermWriter, LogError> {
        TermWriter::new(
            Arc::clone(&self.mapped),
            recorded_session_id,
            recorded_stream_id,
        )
    }
}

impl fmt::Debug for LogBuffers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LogBuffers")
            .field("header", &self.mapped.fields)
            .finish()
    }
}

/// The rotation out of term `term_id`, the active term with count `term_count`.
fn rotation_after(term_count: i32, term_id: i32) -> Rotation {
    let next_term_id = term_id.wrapping_add(1);
    let next_term_count = term_count.wrapping_add(1);
    Rotation {
        next_partition: Positions::partition_of_count(next_term_count),
        expected_term_id: next_term_id.wrapping_sub(PARTITION_COUNT as i32),
        next_tail: Tail::pack(next_term_id, 0),
        next_term_count,
    }
}

/// The one publisher's copy of the tail in an exclusive log (type 1).
#[derive(Clone, Copy, Debug)]
struct ExclusiveTail {
    term_count: i32,
    term_id: i32,
    term_offset: u32,
}

/// A publisher's slot in a concurrent log, as the driver finds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PublisherSlot {
    /// Which slot it is, from 0.
    pub index: usize,
    /// The client whose publisher it is.
    pub client_id: i64,
    /// The registration whose publisher took the slot: the correlation id of its `add
    /// publication`. `None` while it is being taken.
    pub registration_id: Option<i64>,
    /// The lowest position at which the publisher may have an open claim, or
    /// [`layout::NO_CLAIM`].
    pub word: i64,
}

/// What [`LogBuffers::look`] found at a place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Look {
    /// The place is claimed and not committed.
    pub open: bool,
    /// In an exclusive log, where the open frame at the place ends, when its publisher has
    /// left it for good, as a program does that forgets a claim. **Only what stands behind
    /// the frame proves that:** the publisher writes strictly in order, so its first store
    /// there comes after its last one in the frame. Its tail proves nothing, since a
    /// message in fragments moves it once, before the first of them is written.
    pub left: Option<i64>,
    /// The slots, a bit for each by its index, whose publishers may still write at the
    /// place: their word is at or below it.
    pub holders: u32,
    /// The lowest word of all publishers.
    pub lowest: i64,
}

/// A publisher's handle on a log: claims frames in place and offers messages by copy
/// (`spec/log-buffer.md`, "Claim, commit and abort"). One per publishing thread; several
/// appenders on one concurrent log coordinate through the tail's fetch-and-add. The
/// handle is `Send`, borrows nothing from the [`LogBuffers`] and keeps the mapping alive.
pub struct TermAppender {
    mapped: Arc<Mapped>,
    default_header: [u8; FRAME_HEADER_LENGTH],
    exclusive: Option<ExclusiveTail>,
    /// This publisher's slot.
    own: Option<usize>,
    /// The same slot in a concurrent log, where each claim stores its word; none in an
    /// exclusive one.
    slot: Option<usize>,
}

/// The cells of slot `slot`.
#[inline(always)]
fn publisher(mapped: &Mapped, slot: Option<usize>) -> Option<&PublisherCells> {
    slot.and_then(|index| mapped.meta().publishers.get(index))
}

impl TermAppender {
    fn new(mapped: Arc<Mapped>) -> Result<Self, LogError> {
        mapped.require_writable()?;
        let default_header = mapped.fields.default_frame_header();
        let exclusive = match mapped.fields.log_type() {
            LogType::Concurrent => None,
            // No claim ever lands in an image: the receiver writes it by term offset
            // (`ImageWriter`), so an appender over one is refused here, once.
            LogType::Image => {
                return Err(LogError::Type {
                    found: LogType::Image as i32,
                });
            }
            LogType::Exclusive => {
                let (term_count, tail) = mapped.active()?;
                Some(ExclusiveTail {
                    term_count,
                    term_id: tail.term_id(),
                    term_offset: tail.term_offset(mapped.term_length()),
                })
            }
        };
        Ok(Self {
            mapped,
            default_header,
            exclusive,
            own: None,
            slot: None,
        })
    }

    /// Whether this publisher has a slot.
    pub fn has_slot(&self) -> bool {
        self.own.is_some()
    }

    /// Gives the slot back: this appender claims no more.
    pub fn give_slot_back(&mut self) {
        if let Some(cells) = publisher(&self.mapped, self.own) {
            cells.empty_it();
        }
        self.own = None;
        self.slot = None;
    }

    /// The longest body one claim carries: MTU length − 32.
    pub fn max_payload_length(&self) -> usize {
        self.mapped.fields.max_payload_length() as usize
    }

    /// The longest message one offer carries: the smaller of term length ÷ 8 and 16 MiB.
    pub fn max_message_length(&self) -> usize {
        self.mapped.fields.max_message_length() as usize
    }

    /// The producer position as this appender sees it.
    ///
    /// [`LogError::Ended`] on a concurrent log that the driver has ended, whose tail it
    /// closes.
    pub fn position(&self) -> Result<i64, LogError> {
        let active = self.active();
        // After the tail: one that the driver closed is never taken for a position.
        if self.exclusive.is_none() && self.mapped.meta().stream.state() == ENDED {
            return Err(LogError::Ended);
        }
        let (_, tail) = active?;
        let positions = self.mapped.positions;
        Ok(positions.position(tail.term_id(), tail.term_offset(positions.term_length())))
    }

    fn active(&self) -> Result<(i32, Tail), LogError> {
        match self.exclusive {
            Some(ex) => Ok((ex.term_count, Tail::pack(ex.term_id, ex.term_offset))),
            None => self.mapped.active(),
        }
    }

    /// Step 2: reserves `aligned` bytes and returns the tail before the reservation.
    fn reserve(&mut self, term_count: i32, aligned: u32) -> Tail {
        match &mut self.exclusive {
            Some(ex) => {
                let before = Tail::pack(ex.term_id, ex.term_offset);
                ex.term_offset = ex.term_offset.saturating_add(aligned);
                let partition = Positions::partition_of_count(term_count);
                self.mapped.meta().tails[partition].store(Tail::pack(ex.term_id, ex.term_offset));
                before
            }
            None => self.mapped.meta().tails[Positions::partition_of_count(term_count)]
                .fetch_add(aligned),
        }
    }

    /// Steps 1 to 3 for a reservation of `aligned` bytes: the term and offset the frame
    /// goes to, or the refusal. A publisher with a slot has its word there when this
    /// returns a place, and none when it returns a refusal.
    fn place(&mut self, aligned: u32, limit: i64) -> Result<(usize, i32, u32, i64), ClaimError> {
        let positions = self.mapped.positions;
        // Before the limit, whose counter the driver gives to another publication once
        // this stream is gone, and before the tail, which the driver closes.
        let state = self.mapped.meta().stream.state();
        if state == ENDED && !crate::broken!("ended is read") {
            return Err(ClaimError::Closed);
        }
        let (term_count, tail) = match self.active() {
            Ok(active) => active,
            Err(_) => return Err(ClaimError::AdminAction),
        };
        let position =
            layout::before_reserve(&positions, term_count, tail, aligned, limit, state == 1)?;
        // Before the add, and only for a claim that is allowed: a publisher that waits at
        // the limit stands in nobody's way.
        if let Some(cells) = publisher(&self.mapped, self.slot) {
            if !crate::broken!("word before the add") {
                cells.enter(position);
            }
        }
        let before = self.reserve(term_count, aligned);
        if let Some(cells) = publisher(&self.mapped, self.slot)
            && crate::broken!("word before the add")
        {
            cells.enter(position);
        }
        let partition = Positions::partition_of_count(term_count);
        match layout::after_reserve(&positions, term_count, before, aligned) {
            Reserved::Fits {
                term_id,
                term_offset,
                position_after,
            } => Ok((partition, term_id, term_offset, position_after)),
            Reserved::EndOfTerm {
                term_id,
                padding,
                rotation,
            } => {
                if let Some(padding) = padding {
                    self.mapped
                        .pad(partition, term_id, padding, &self.default_header);
                }
                self.mapped.rotate(&rotation, term_count);
                if let Some(ex) = &mut self.exclusive {
                    ex.term_count = rotation.next_term_count;
                    ex.term_id = rotation.next_tail.term_id();
                    ex.term_offset = 0;
                }
                self.leave();
                Err(ClaimError::AdminAction)
            }
            Reserved::MaxPositionExceeded { term_id, padding } => {
                if let Some(padding) = padding {
                    self.mapped
                        .pad(partition, term_id, padding, &self.default_header);
                }
                self.leave();
                Err(ClaimError::MaxPositionExceeded)
            }
        }
    }

    /// The last store of a claim is made.
    #[inline(always)]
    fn leave(&self) {
        if let Some(cells) = publisher(&self.mapped, self.slot) {
            cells.leave();
        }
    }

    /// Claims a frame for a body of `length` bytes while the producer position is below
    /// `limit`, the publisher limit the driver maintains. The claim's body is written in
    /// place and published by [`BufferClaim::commit`]. The refusals are
    /// [`ClaimError`]'s; a `length` over [`TermAppender::max_payload_length`] is
    /// [`ClaimError::TooLong`] before anything is reserved.
    pub fn try_claim(&mut self, length: usize, limit: i64) -> Result<BufferClaim<'_>, ClaimError> {
        let max = self.max_payload_length();
        if length > max {
            return Err(ClaimError::TooLong {
                found: length,
                limit: max,
            });
        }
        let frame_length = length as u32 + FRAME_HEADER;
        let aligned = aligned_length(frame_length);
        let (partition, term_id, term_offset, position_after) = self.place(aligned, limit)?;
        let header =
            layout::claim_header(&self.default_header, term_offset, frame_length, term_id, 0);
        let frame = self.mapped.frame(partition, term_offset);
        frame.claim(&header);
        let body = self.mapped.body_mut(partition, term_offset, frame_length);
        Ok(BufferClaim {
            frame,
            body,
            header,
            position_after,
            slot: publisher(&self.mapped, self.slot),
            done: false,
        })
    }

    /// Copies `message` in as one frame, or as consecutive fragments of
    /// [`TermAppender::max_payload_length`] bytes with the BEGIN flag on the first and
    /// END on the last, each committed in order, while the producer position is below
    /// `limit`; `reserved_value` goes in every fragment's header. Returns the position
    /// after the message. A message over [`TermAppender::max_message_length`] is
    /// [`ClaimError::TooLong`] before anything is reserved.
    pub fn offer(
        &mut self,
        message: &[u8],
        limit: i64,
        reserved_value: i64,
    ) -> Result<i64, ClaimError> {
        let max_payload = self.max_payload_length();
        let max_message = self.max_message_length();
        if message.len() > max_message {
            return Err(ClaimError::TooLong {
                found: message.len(),
                limit: max_message,
            });
        }
        if message.len() <= max_payload {
            let mut claim = self.try_claim(message.len(), limit)?;
            claim.body().copy_from_slice(message);
            claim.set_reserved_value(reserved_value);
            return Ok(claim.commit());
        }
        let full = message.len() / max_payload;
        let rest = message.len() % max_payload;
        let framed = full as u32 * (max_payload as u32 + FRAME_HEADER)
            + if rest > 0 {
                aligned_length(rest as u32 + FRAME_HEADER)
            } else {
                0
            };
        let (partition, term_id, mut term_offset, position_after) = self.place(framed, limit)?;
        let mut remaining = message;
        let mut flags = Flags::BEGIN;
        while !remaining.is_empty() {
            let take = remaining.len().min(max_payload);
            if take == remaining.len() {
                flags = flags | Flags::END;
            }
            let frame_length = take as u32 + FRAME_HEADER;
            let mut header = layout::claim_header(
                &self.default_header,
                term_offset,
                frame_length,
                term_id,
                reserved_value,
            );
            header[5] = flags.bits();
            let frame = self.mapped.frame(partition, term_offset);
            frame.claim(&header);
            self.mapped
                .body_mut(partition, term_offset, frame_length)
                .copy_from_slice(&remaining[..take]);
            frame.publish(layout::frame_word(&layout::committed_header(&header)));
            if crate::broken!("word until the last fragment") {
                self.leave();
            }
            remaining = &remaining[take..];
            term_offset += aligned_length(frame_length);
            flags = Flags::NONE;
        }
        self.leave();
        Ok(position_after)
    }
}

impl Drop for TermAppender {
    fn drop(&mut self) {
        self.give_slot_back();
    }
}

impl fmt::Debug for TermAppender {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TermAppender")
            .field("correlation_id", &self.mapped.fields.correlation_id())
            .field("exclusive", &self.exclusive)
            .finish()
    }
}

/// A claimed frame: the body to write, then [`BufferClaim::commit`] or
/// [`BufferClaim::abort`]. Dropping a claim without either aborts it, so a panic between
/// claim and commit leaves a padding frame, not a stale claim; a publisher that dies
/// still leaves one, which the driver's unblock resolves.
pub struct BufferClaim<'a> {
    frame: &'a FrameCells,
    body: &'a mut [u8],
    header: [u8; FRAME_HEADER_LENGTH],
    position_after: i64,
    /// The publisher's slot, whose word goes when the frame is written.
    slot: Option<&'a PublisherCells>,
    done: bool,
}

impl BufferClaim<'_> {
    /// The claim's last store, and after it the publisher's word.
    #[inline(always)]
    fn publish(&mut self, header: &[u8; FRAME_HEADER_LENGTH]) {
        if let Some(cells) = self.slot
            && crate::broken!("word until the commit")
        {
            cells.leave();
        }
        self.frame.publish(layout::frame_word(header));
        if let Some(cells) = self.slot {
            cells.leave();
        }
        self.done = true;
    }

    /// The body, in place in the term: write the message here.
    pub fn body(&mut self) -> &mut [u8] {
        self.body
    }

    /// The stream position after this frame: what commit returns.
    pub fn position_after(&self) -> i64 {
        self.position_after
    }

    /// Sets the header's reserved value, carried to the subscriber unchanged; 0 unless
    /// set.
    pub fn set_reserved_value(&mut self, value: i64) {
        self.header[24..].copy_from_slice(&value.to_le_bytes());
        self.frame.set_reserved_value(value);
    }

    /// Publishes the frame with a release store of its positive length, and returns the
    /// position after it.
    pub fn commit(mut self) -> i64 {
        self.publish(&layout::committed_header(&self.header));
        self.position_after
    }

    /// Turns the frame into padding a reader skips, and returns the position after it.
    pub fn abort(mut self) -> i64 {
        self.publish(&layout::aborted_header(&self.header));
        self.position_after
    }
}

impl Drop for BufferClaim<'_> {
    fn drop(&mut self) {
        if !self.done {
            self.publish(&layout::aborted_header(&self.header));
        }
    }
}

impl fmt::Debug for BufferClaim<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BufferClaim")
            .field("body_length", &self.body.len())
            .field("position_after", &self.position_after)
            .finish()
    }
}

/// A block of committed frames from one term, headers included, which
/// [`TermReader::block`] scanned: what a recorder writes into a segment file with one
/// positional write, so that a recorded position is the stream's position (ADR 0025).
#[derive(Clone, Copy)]
pub struct Block<'a> {
    /// The position of the block's first byte: the reader's position.
    pub position: i64,
    /// The bytes to write: every frame of the block with its header, or, for a padding
    /// frame, its 32-byte header alone, since a padding frame's body is zeros a writer
    /// skips.
    pub bytes: &'a [u8],
    /// The block's length in the stream: `bytes.len()`, or the padding frame's aligned
    /// length. The next block starts at `position + length`.
    pub length: usize,
    /// Whether the block is one padding frame.
    pub padding: bool,
    /// How many frames the block holds: the data frames, or 1 for a padding frame.
    pub frames: usize,
    /// Whether the scan ended at a frame that is not committed, so that the block
    /// reaches as far as the stream is committed: the scan read the word a publisher
    /// writes next. False for a block that ended for its limit, at its term's end or
    /// before a padding frame, and for a padding frame's own block; more may be
    /// committed after any of those.
    pub uncommitted: bool,
}

impl Block<'_> {
    /// The position after the block, which the reader seeks to once the bytes are used.
    pub fn end(&self) -> i64 {
        self.position + self.length as i64
    }

    /// Whether nothing is committed at the position.
    pub fn is_empty(&self) -> bool {
        self.length == 0
    }
}

impl fmt::Debug for Block<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Block")
            .field("position", &self.position)
            .field("length", &self.length)
            .field("padding", &self.padding)
            .finish()
    }
}

/// What one poll did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Poll {
    /// The reader's position after the poll.
    pub position: i64,
    /// How many data frames were delivered.
    pub fragments: usize,
}

/// What the handler of a controlled read does with the data frame it was given
/// (`spec/log-buffer.md`, "Reading"; ADR 0114). No action stores the position in the
/// middle of a read: a read stores its position once, when it ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    /// The frame is taken and the read goes on to the next.
    Continue,
    /// The frame is taken and the read ends after it.
    Break,
    /// The frame is not taken: the read ends with the position at the frame's first
    /// byte, and the next read begins with the same frame.
    Abort,
}

/// A subscriber's reader on a log (`spec/log-buffer.md`, "Reading"): it keeps its
/// position, delivers committed data frames in order to a handler, skips padding, and
/// stops at a length of 0 or less or at the end of a term. The subscriber stores the
/// position it returns in its position counter with a release store. The handle is
/// `Send` and keeps the mapping alive.
pub struct TermReader {
    mapped: Arc<Mapped>,
    position: i64,
}

/// The checks of `spec/frame.md` on the header at `offset` of the term `term_id`, in
/// their order: [`DataFrameHeader::parse_within`] against the bytes left in the term,
/// then the position's term id and offset (ADR 0232).
#[cfg(not(cavalry_unchecked))]
#[inline(always)]
fn checked(
    bytes: &[u8; FRAME_HEADER_LENGTH],
    term_length: u32,
    term_id: i32,
    offset: u32,
) -> Result<DataFrameHeader, FrameError> {
    let header = DataFrameHeader::parse_within(bytes, (term_length - offset) as usize)?;
    header.check_position(term_id, offset)?;
    Ok(header)
}

impl TermReader {
    fn new(mapped: Arc<Mapped>, position: i64) -> Result<Self, LogError> {
        let limit = mapped.positions.max_position();
        if position < 0 || position >= limit || position % i64::from(FRAME_ALIGNMENT) != 0 {
            return Err(LogError::Position {
                found: position,
                current: 0,
                limit,
            });
        }
        Ok(Self { mapped, position })
    }

    /// The reader's position: the start of the next frame it will read.
    pub fn position(&self) -> i64 {
        self.position
    }

    /// Moves the reader to `position`, a multiple of 32 from the current position to the
    /// end of the current term inclusive; otherwise [`LogError::Position`].
    pub fn seek(&mut self, position: i64) -> Result<(), LogError> {
        let positions = self.mapped.positions;
        let current = self.position;
        let limit = current - i64::from(positions.term_offset_of(current))
            + i64::from(positions.term_length());
        if position < current || position > limit || position % i64::from(FRAME_ALIGNMENT) != 0 {
            return Err(LogError::Position {
                found: position,
                current,
                limit,
            });
        }
        self.position = position;
        Ok(())
    }

    /// Whether the reader's position is at or past the end of stream position: it has
    /// seen everything the publication wrote.
    pub fn is_end_of_stream(&self) -> bool {
        self.position >= self.mapped.meta().stream.end_of_stream_position()
    }

    /// Reads up to `limit` data frames from the position: each committed frame is
    /// checked as `spec/frame.md` says and a data frame's body is handed to `handler`
    /// with its header; a frame that fails a check is [`LogError::Frame`], the position
    /// stays at it, and nothing from it on is delivered. The read stops at a frame that
    /// is not committed or at the end of the term; the next poll continues, in the next
    /// term when this one is done.
    ///
    /// Always inlined into its caller: this is the subscriber's per-message loop, and
    /// whether the compiler inlined it was the whole of a 60 ns move at p99.99 (and 20 ns
    /// at p50) of the bench's `one_way` rows on the bench host, flipped by an unrelated
    /// change to the size of the harness's subscriber closure, which the card 144
    /// experiments found by reading the binaries' symbols. Out of line, the handler's
    /// state lives in memory across the call instead of in registers.
    #[inline(always)]
    pub fn poll<F>(&mut self, limit: usize, mut handler: F) -> Result<Poll, LogError>
    where
        F: FnMut(&[u8], &DataFrameHeader),
    {
        let positions = self.mapped.positions;
        let term_length = positions.term_length();
        let partition = positions.partition_of(self.position);
        let begin = self.position;
        #[cfg(not(cavalry_unchecked))]
        let term_id = positions.term_id_of(begin);
        let mut offset = positions.term_offset_of(begin);
        let term_begin = begin - i64::from(offset);
        let mut fragments = 0;
        while fragments < limit && offset < term_length {
            let frame = self.mapped.frame(partition, offset);
            let word = frame.word();
            if layout::frame_word_length(word) <= 0 {
                break;
            }
            let bytes = frame.header(word);
            // The spec's checks, built out only to measure their cost (ADR 0010).
            #[cfg(not(cavalry_unchecked))]
            let header = match checked(&bytes, term_length, term_id, offset) {
                Ok(header) => header,
                Err(error) => return Err(self.rejected(begin, fragments > 0, error)),
            };
            #[cfg(cavalry_unchecked)]
            let header = DataFrameHeader::decode_unchecked(&bytes);
            let frame_length = header.frame_length() as u32;
            if header.frame_type() == FrameType::Data {
                let body = self.mapped.body(partition, offset, frame_length);
                handler(body, &header);
                fragments += 1;
            }
            offset += aligned_length(frame_length);
            self.position = term_begin + i64::from(offset);
        }
        #[cfg(not(cavalry_unchecked))]
        if fragments > 0 {
            self.look_again(begin)?;
        }
        Ok(Poll {
            position: self.position,
            fragments,
        })
    }

    /// [`TermReader::poll`] bounded by `limit_position` (`spec/log-buffer.md`,
    /// "Reading"; ADR 0066): the read also stops before the first frame that begins at
    /// or past the limit, committed or not, and a frame that begins below it is
    /// delivered whole. A limit at or below the reader's position reads nothing, and
    /// the position never moves back.
    ///
    /// A loop of its own and not a parameter of [`TermReader::poll`]: that loop is the
    /// subscriber's per-message path and its shape is measured, as its comment says,
    /// and a reader that passes no bound must not pay for one.
    #[inline]
    pub fn bounded_poll<F>(
        &mut self,
        limit_position: i64,
        limit: usize,
        mut handler: F,
    ) -> Result<Poll, LogError>
    where
        F: FnMut(&[u8], &DataFrameHeader),
    {
        let positions = self.mapped.positions;
        let term_length = positions.term_length();
        let partition = positions.partition_of(self.position);
        let begin = self.position;
        #[cfg(not(cavalry_unchecked))]
        let term_id = positions.term_id_of(begin);
        let mut offset = positions.term_offset_of(begin);
        let term_begin = begin - i64::from(offset);
        // Where in this term the read stops: the limit's offset, or the term's end when
        // the limit is past it. The position is 0 or more and so is the term's begin,
        // so the difference cannot overflow, and it is above the offset here.
        let limit_offset = if limit_position <= self.position {
            offset
        } else {
            (limit_position - term_begin).min(i64::from(term_length)) as u32
        };
        let mut fragments = 0;
        while fragments < limit && offset < limit_offset {
            let frame = self.mapped.frame(partition, offset);
            let word = frame.word();
            if layout::frame_word_length(word) <= 0 {
                break;
            }
            let bytes = frame.header(word);
            // The spec's checks, built out only to measure their cost (ADR 0010).
            #[cfg(not(cavalry_unchecked))]
            let header = match checked(&bytes, term_length, term_id, offset) {
                Ok(header) => header,
                Err(error) => return Err(self.rejected(begin, fragments > 0, error)),
            };
            #[cfg(cavalry_unchecked)]
            let header = DataFrameHeader::decode_unchecked(&bytes);
            let frame_length = header.frame_length() as u32;
            if header.frame_type() == FrameType::Data {
                let body = self.mapped.body(partition, offset, frame_length);
                handler(body, &header);
                fragments += 1;
            }
            offset += aligned_length(frame_length);
            self.position = term_begin + i64::from(offset);
        }
        #[cfg(not(cavalry_unchecked))]
        if fragments > 0 {
            self.look_again(begin)?;
        }
        Ok(Poll {
            position: self.position,
            fragments,
        })
    }

    /// [`TermReader::bounded_poll`] whose handler says, for each data frame, whether
    /// the read takes it (`spec/log-buffer.md`, "Reading"; ADR 0114). After
    /// [`Action::Continue`] the read goes on. After [`Action::Break`] it ends with the
    /// frame taken. After [`Action::Abort`] it ends with the frame not taken: the
    /// position stays at the frame's first byte, the frame is not counted, and the
    /// next read hands the same frame to its handler again. Padding below a frame
    /// that is not taken is passed, as in any read. A `limit_position` of `i64::MAX`
    /// reads with no bound.
    ///
    /// It is for a reader that learns from a frame whether it can take it: a frame it
    /// must write somewhere that has no room now, or one that ends what the frames
    /// after it are read for. A handler that was given a frame by [`TermReader::poll`]
    /// has the position past it and cannot hand it back.
    ///
    /// A loop of its own, as [`TermReader::bounded_poll`]'s is and for its reason: the
    /// loop of [`TermReader::poll`] is measured and is not touched.
    #[inline]
    pub fn controlled_poll<F>(
        &mut self,
        limit_position: i64,
        limit: usize,
        mut handler: F,
    ) -> Result<Poll, LogError>
    where
        F: FnMut(&[u8], &DataFrameHeader) -> Action,
    {
        let positions = self.mapped.positions;
        let term_length = positions.term_length();
        let partition = positions.partition_of(self.position);
        let begin = self.position;
        #[cfg(not(cavalry_unchecked))]
        let term_id = positions.term_id_of(begin);
        let mut offset = positions.term_offset_of(begin);
        let term_begin = begin - i64::from(offset);
        // As in `bounded_poll`: the limit's offset in this term, or the term's end.
        let limit_offset = if limit_position <= self.position {
            offset
        } else {
            (limit_position - term_begin).min(i64::from(term_length)) as u32
        };
        let mut fragments = 0;
        // Whether the handler was given a frame, taken or not: then the read looks again.
        #[cfg(not(cavalry_unchecked))]
        let mut handled = false;
        while fragments < limit && offset < limit_offset {
            let frame = self.mapped.frame(partition, offset);
            let word = frame.word();
            if layout::frame_word_length(word) <= 0 {
                break;
            }
            let bytes = frame.header(word);
            // The spec's checks, built out only to measure their cost (ADR 0010).
            #[cfg(not(cavalry_unchecked))]
            let header = match checked(&bytes, term_length, term_id, offset) {
                Ok(header) => header,
                Err(error) => return Err(self.rejected(begin, handled, error)),
            };
            #[cfg(cavalry_unchecked)]
            let header = DataFrameHeader::decode_unchecked(&bytes);
            let frame_length = header.frame_length() as u32;
            let mut action = Action::Continue;
            if header.frame_type() == FrameType::Data {
                let body = self.mapped.body(partition, offset, frame_length);
                #[cfg(not(cavalry_unchecked))]
                {
                    handled = true;
                }
                action = handler(body, &header);
                if action == Action::Abort {
                    // The position is the frame's first byte: nothing moved for it.
                    break;
                }
                fragments += 1;
            }
            offset += aligned_length(frame_length);
            self.position = term_begin + i64::from(offset);
            if action == Action::Break {
                break;
            }
        }
        #[cfg(not(cavalry_unchecked))]
        if handled {
            self.look_again(begin)?;
        }
        Ok(Poll {
            position: self.position,
            fragments,
        })
    }

    /// The look after the handlers: [`LogError::Overwritten`], with the position back at
    /// `begin`, when the term this read began in was cleaned or written again while they
    /// ran (`spec/log-buffer.md`, "A reader the driver no longer counts"; ADR 0232). One
    /// fence, two loads and two compares for a read that delivered something, and none
    /// for one that did not.
    #[cfg(not(cavalry_unchecked))]
    #[inline(always)]
    fn look_again(&mut self, begin: i64) -> Result<(), LogError> {
        let positions = self.mapped.positions;
        let frame = self.mapped.frame(
            positions.partition_of(begin),
            positions.term_offset_of(begin),
        );
        if frame.is_still_of(positions.term_id_of(begin)) {
            return Ok(());
        }
        self.position = begin;
        Err(LogError::Overwritten { position: begin })
    }

    /// What a read that met a bad frame returns: [`LogError::Overwritten`] when its
    /// handlers were given frames and the look after them fails, since then those are in
    /// doubt as well, and the frame's own failure otherwise.
    #[cfg(not(cavalry_unchecked))]
    #[cold]
    fn rejected(&mut self, begin: i64, handled: bool, error: FrameError) -> LogError {
        if handled && let Err(overwritten) = self.look_again(begin) {
            return overwritten;
        }
        LogError::Frame(error)
    }

    /// Scans a block of committed frames from the position: it loads each frame's length
    /// with an acquire load and checks the frame as `spec/frame.md` says, as
    /// [`TermReader::poll`] does, and takes whole frames in order until the next would
    /// carry the block past `limit` bytes, the term ends, or a frame is not yet
    /// committed. The first committed frame is always taken, so a block makes progress
    /// under any limit. A padding frame
    /// at the position is a block of its own, with its header as the bytes and its
    /// aligned length as the length; a padding frame after the first frame ends the
    /// block before it. A frame that fails a check is [`LogError::Frame`], and nothing is
    /// returned. The reader's position does not move: the caller seeks to [`Block::end`]
    /// once it has used the bytes, so a write that failed leaves the position where it
    /// was and the next call scans the same block again.
    pub fn block(&self, limit: usize) -> Result<Block<'_>, LogError> {
        self.block_from(self.position, limit)
    }

    /// [`TermReader::block`] from `position` instead of the reader's own: a multiple of
    /// 32 from 0 up to the log's largest position, else [`LogError::Position`]. The
    /// reader does not move. The driver's sender scans the blocks of one burst this way,
    /// each from the end of the one before, hands every block's bytes to the socket in
    /// one call, and seeks to the end of the last block the socket took whole; and it
    /// answers a NAK from a position below its own, inside the resend window the driver
    /// keeps unclean (`spec/udp.md`, "The sender"; ADR 0041). A position the driver has
    /// cleaned, or the publisher has not reached, scans as an empty block.
    pub fn block_from(&self, position: i64, limit: usize) -> Result<Block<'_>, LogError> {
        let positions = self.mapped.positions;
        let max_position = positions.max_position();
        if position < 0 || position >= max_position || position % i64::from(FRAME_ALIGNMENT) != 0 {
            return Err(LogError::Position {
                found: position,
                current: self.position,
                limit: max_position,
            });
        }
        let term_length = positions.term_length();
        let partition = positions.partition_of(position);
        #[cfg(not(cavalry_unchecked))]
        let term_id = positions.term_id_of(position);
        let start = positions.term_offset_of(position);
        let end = (start as usize)
            .saturating_add(limit)
            .min(term_length as usize) as u32;
        let mut offset = start;
        let mut frames = 0;
        let mut uncommitted = false;
        while offset < term_length && (offset == start || offset < end) {
            let frame = self.mapped.frame(partition, offset);
            let word = frame.word();
            if layout::frame_word_length(word) <= 0 {
                uncommitted = true;
                break;
            }
            let bytes = frame.header(word);
            // The spec's checks, built out only to measure their cost (ADR 0010).
            #[cfg(not(cavalry_unchecked))]
            let header = checked(&bytes, term_length, term_id, offset)?;
            #[cfg(cavalry_unchecked)]
            let header = DataFrameHeader::decode_unchecked(&bytes);
            let aligned = aligned_length(header.frame_length() as u32);
            if header.frame_type() != FrameType::Data {
                if offset == start {
                    return Ok(Block {
                        position,
                        bytes: self.mapped.block(partition, start, FRAME_HEADER),
                        length: aligned as usize,
                        padding: true,
                        frames: 1,
                        uncommitted: false,
                    });
                }
                break;
            }
            if offset != start && offset + aligned > end {
                break;
            }
            offset += aligned;
            frames += 1;
        }
        let length = offset - start;
        Ok(Block {
            position,
            bytes: self.mapped.block(partition, start, length),
            length: length as usize,
            padding: false,
            frames,
            uncommitted,
        })
    }
}

impl fmt::Debug for TermReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TermReader")
            .field("correlation_id", &self.mapped.fields.correlation_id())
            .field("position", &self.position)
            .finish()
    }
}

/// The replayer's writer on a replay's log (`spec/client-protocol.md`, "Commands"; ADR
/// 0030): it copies a recording's frames into the terms at their recorded term offsets
/// by the claim protocol, one frame at a time, each with its header as recorded but for
/// the session id and the stream id, which become this log's, so that a subscriber's
/// [`TermReader`] reads a replay as it reads any stream. The log is type 1 and this is
/// its one writer: it keeps the tail itself and stores it with a release store after
/// each frame, as an exclusive publisher does, and rotates a full term as a publisher
/// does. The handle is `Send` and keeps the mapping alive. It is the driver's replayer
/// thread's, not a publisher's: it allocates nothing, and a frame it refuses is written
/// in no part.
pub struct TermWriter {
    mapped: Arc<Mapped>,
    term_count: i32,
    term_id: i32,
    term_offset: u32,
    recorded_session_id: i32,
    recorded_stream_id: i32,
}

impl TermWriter {
    fn new(
        mapped: Arc<Mapped>,
        recorded_session_id: i32,
        recorded_stream_id: i32,
    ) -> Result<Self, LogError> {
        mapped.require_writable()?;
        if mapped.fields.log_type() != LogType::Exclusive {
            return Err(LogError::Type {
                found: mapped.fields.log_type() as i32,
            });
        }
        let (term_count, tail) = mapped.active()?;
        let term_offset = tail.term_offset(mapped.term_length());
        Ok(Self {
            mapped,
            term_count,
            term_id: tail.term_id(),
            term_offset,
            recorded_session_id,
            recorded_stream_id,
        })
    }

    /// The position the next frame goes to: the producer position of the log.
    pub fn position(&self) -> i64 {
        self.mapped
            .positions
            .position(self.term_id, self.term_offset)
    }

    /// The log's term length.
    pub fn term_length(&self) -> u32 {
        self.mapped.term_length()
    }

    /// The log's MTU length: the longest frame a recording of it holds.
    pub fn mtu_length(&self) -> u32 {
        self.mapped.fields.mtu_length()
    }

    /// Writes the frames at the front of `recorded`, the recording's bytes from this
    /// writer's position within one term, into the log: whole frames in order, each
    /// checked as `spec/frame.md` says and against its position and recording
    /// (`spec/durable-log.md`, "Segment files") before any of it is written, until a
    /// frame would begin at or past `limit`, the publication limit the driver maintains,
    /// the term ends, or the bytes end inside a frame. A padding frame's bytes are its
    /// header alone, as a recording holds them. Each frame goes in by the claim protocol:
    /// its header with the length negated and this log's session id and stream id, its
    /// body, then the positive length with a release store; then the tail. A term that
    /// is full is rotated before the call returns, so the position is in the next term.
    /// Returns the bytes of `recorded` consumed, which is where the caller's next bytes
    /// begin; it can exceed `recorded.len()` by the alignment padding of the last frame
    /// when the slice ends inside that padding, and [`TermWriter::position`] moved by
    /// the same amount. A frame that fails a check is [`LogError::Frame`] or
    /// [`LogError::Mismatch`], with the frames before it written and nothing of it.
    pub fn write(&mut self, recorded: &[u8], limit: i64) -> Result<usize, LogError> {
        let term_length = self.mapped.term_length();
        let mut consumed = 0usize;
        while self.term_offset < term_length {
            if self.position() >= limit {
                break;
            }
            let Some(bytes) = recorded.get(consumed..) else {
                break;
            };
            let Some(head) = bytes.get(..FRAME_HEADER_LENGTH) else {
                break;
            };
            let available = (term_length - self.term_offset) as usize;
            let header = DataFrameHeader::parse_within(head, available)?;
            self.check(&header)?;
            let frame_length = header.frame_length() as u32;
            let aligned = aligned_length(frame_length);
            let is_data = header.frame_type() == FrameType::Data;
            let body_end = if is_data {
                frame_length as usize
            } else {
                FRAME_HEADER_LENGTH
            };
            if bytes.len() < body_end {
                break;
            }
            let partition = Positions::partition_of_count(self.term_count);
            let mut claimed = [0u8; FRAME_HEADER_LENGTH];
            claimed.copy_from_slice(head);
            claimed[..4].copy_from_slice(&(frame_length as i32).wrapping_neg().to_le_bytes());
            claimed[12..16].copy_from_slice(&self.mapped.fields.session_id().to_le_bytes());
            claimed[16..20].copy_from_slice(&self.mapped.fields.stream_id().to_le_bytes());
            let frame = self.mapped.frame(partition, self.term_offset);
            frame.claim(&claimed);
            if is_data {
                self.mapped
                    .body_mut(partition, self.term_offset, frame_length)
                    .copy_from_slice(&bytes[FRAME_HEADER_LENGTH..body_end]);
            }
            frame.publish(layout::frame_word(&layout::committed_header(&claimed)));
            self.term_offset += aligned;
            self.mapped.meta().tails[partition].store(Tail::pack(self.term_id, self.term_offset));
            consumed = consumed.saturating_add(aligned as usize);
        }
        if self.term_offset >= term_length {
            let rotation = rotation_after(self.term_count, self.term_id);
            self.mapped.rotate(&rotation, self.term_count);
            self.term_count = rotation.next_term_count;
            self.term_id = rotation.next_tail.term_id();
            self.term_offset = 0;
        }
        Ok(consumed)
    }

    /// The recorded frame's header against its position and its recording: the term
    /// id and term offset the position computes, the session id and stream id of the
    /// recording (`spec/durable-log.md`, "Segment files").
    fn check(&self, header: &DataFrameHeader) -> Result<(), LogError> {
        let mismatch = |field, found: i32, expected: i32| LogError::Mismatch {
            field,
            found: i64::from(found),
            expected: i64::from(expected),
        };
        if header.term_id() != self.term_id {
            return Err(mismatch("term id", header.term_id(), self.term_id));
        }
        if header.term_offset() != self.term_offset as i32 {
            return Err(mismatch(
                "term offset",
                header.term_offset(),
                self.term_offset as i32,
            ));
        }
        if header.session_id() != self.recorded_session_id {
            return Err(mismatch(
                "session id",
                header.session_id(),
                self.recorded_session_id,
            ));
        }
        if header.stream_id() != self.recorded_stream_id {
            return Err(mismatch(
                "stream id",
                header.stream_id(),
                self.recorded_stream_id,
            ));
        }
        Ok(())
    }
}

impl fmt::Debug for TermWriter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TermWriter")
            .field("correlation_id", &self.mapped.fields.correlation_id())
            .field("position", &self.position())
            .finish()
    }
}

/// The driver's receiver's handle on an image: inserts frames from the wire at their
/// term offset (`spec/udp.md`, "The receiver", step 2; ADR 0040). One per image, on the
/// receiver thread; the handle is `Send`, borrows nothing from the [`LogBuffers`] and
/// keeps the mapping alive.
pub struct ImageWriter {
    mapped: Arc<Mapped>,
}

impl ImageWriter {
    fn new(mapped: Arc<Mapped>) -> Result<Self, LogError> {
        mapped.require_writable()?;
        if !mapped.fields.log_type().is_image() {
            return Err(LogError::Type {
                found: mapped.fields.log_type() as i32,
            });
        }
        Ok(Self { mapped })
    }

    /// The log's term length.
    pub fn term_length(&self) -> u32 {
        self.mapped.term_length()
    }

    /// The log's header fields.
    pub fn header(&self) -> HeaderFields {
        self.mapped.fields
    }

    /// Inserts one frame, `frame` being its bytes from its header to the end of its
    /// alignment padding as a checked datagram yields them
    /// (`cavalry_proto::udp::Datagram::frames`), at `term_offset` of the term
    /// `term_id`: the bytes after the first eight with plain stores, then the first
    /// eight with a release store, and only where the frame length there is 0, so that a
    /// duplicate changes nothing. A padding frame comes as its 32-byte header alone
    /// (`spec/udp.md`, "The datagram"; ADR 0045): its header is written the same way
    /// and nothing after it, its body being the zeros the term holds before a frame
    /// lands, and a reader skips it by its aligned length. Returns whether the frame
    /// was written. The term offset must be a multiple of 32 with the frame within the
    /// term, and `frame` at least a header long with, for a data frame, a frame length
    /// that fits it; otherwise [`LogError::Position`] or [`LogError::Frame`], with
    /// nothing written, as is a header whose term id or term offset is not the one
    /// given, or a padding frame carried with bytes after its header, the one shape
    /// the wire has, [`LogError::Mismatch`], so that a frame never lands at an offset
    /// its header does not name. The caller keeps the receiver's bounds
    /// (`cavalry_proto::udp::receiver_bounds`): this writer trusts that the term is the
    /// stream's current one, as the datagram check trusted its term offset.
    pub fn insert(
        &mut self,
        term_id: i32,
        term_offset: u32,
        frame: &[u8],
    ) -> Result<bool, LogError> {
        let term_length = self.mapped.term_length();
        let Some(head) = frame.get(..FRAME_HEADER_LENGTH) else {
            return Err(LogError::Frame(FrameError::TooShort { given: frame.len() }));
        };
        // A data frame's length is held to the bytes given, a padding frame's to the
        // term, and the position check below holds it to the term's end.
        let header = DataFrameHeader::parse_on_wire(head, frame.len(), term_length)?;
        if header.frame_type() == FrameType::Pad && frame.len() != FRAME_HEADER_LENGTH {
            return Err(LogError::Mismatch {
                field: "padding frame bytes",
                found: frame.len() as i64,
                expected: FRAME_HEADER_LENGTH as i64,
            });
        }
        if header.term_id() != term_id {
            return Err(LogError::Mismatch {
                field: "term id",
                found: i64::from(header.term_id()),
                expected: i64::from(term_id),
            });
        }
        if u32::try_from(header.term_offset()) != Ok(term_offset) {
            return Err(LogError::Mismatch {
                field: "term offset",
                found: i64::from(header.term_offset()),
                expected: i64::from(term_offset),
            });
        }
        let frame_length = header.frame_length() as u32;
        let aligned = aligned_length(frame_length);
        let end = u64::from(term_offset) + u64::from(aligned);
        if !term_offset.is_multiple_of(FRAME_ALIGNMENT) || end > u64::from(term_length) {
            let positions = self.mapped.positions;
            return Err(LogError::Position {
                found: positions.position(term_id, term_offset),
                current: positions.position(term_id, 0),
                limit: positions.position(term_id, term_length),
            });
        }
        let position = self.mapped.positions.position(term_id, term_offset);
        // The term count fits an i32: the position is below term length × 2^31.
        let term_count = self.mapped.positions.term_count_of(position) as i32;
        let partition = Positions::partition_of_count(term_count);
        let cells = self.mapped.frame(partition, term_offset);
        if layout::frame_word_length(cells.word()) != 0 {
            return Ok(false);
        }
        let mut rest = [0u8; FRAME_HEADER_LENGTH - 8];
        rest.copy_from_slice(&head[8..]);
        cells.insert_rest(&rest);
        // A data frame's body; a padding frame has none on the wire, and its zeros are
        // already in the term.
        if header.frame_type() == FrameType::Data && frame_length as usize > FRAME_HEADER_LENGTH {
            let body_end = (frame_length as usize).min(frame.len());
            self.mapped
                .body_mut(partition, term_offset, frame_length)
                .copy_from_slice(&frame[FRAME_HEADER_LENGTH..body_end]);
        }
        let mut word = [0u8; 8];
        word.copy_from_slice(&head[..8]);
        cells.publish(u64::from_ne_bytes(word));
        Ok(true)
    }

    /// The log's positions: term ids, offsets and partitions from positions.
    pub fn positions(&self) -> Positions {
        self.mapped.positions
    }

    /// The receiver's rebuild scan (`spec/udp.md`, "The receiver", step 3; ADR 0042):
    /// from `from`, a multiple of 32, reads the frame length word of each frame with an
    /// acquire load and walks the contiguous committed frames to their end, then on from
    /// there in 32-byte steps over the words of 0 until the first frame with a length,
    /// the end of the gap a NAK names, or `to`, the high-water mark. `limit` bounds the
    /// bytes of term the two walks read together, so that one call is bounded work on
    /// the receiver's cycle. Nothing is checked on the scan: the frames were checked as
    /// their datagrams were and inserted whole ([`ImageWriter::insert`]), and a
    /// subscriber checks what it reads.
    ///
    /// What the result means depends on where the scan started. From the greater of the
    /// image's rebuild position and the fastest reader's position, the start step 3
    /// names, [`ImageScan::rebuild_position`] is where the image's rebuild position
    /// moves to, and a gap runs from it to [`ImageScan::next_frame`], or as far as
    /// [`ImageScan::scanned_to`] when no frame was found before the bound or `to`. A
    /// scan the bound ended inside a gap, `next_frame` `None` and `scanned_to` below
    /// `to`, is continued by a call from `scanned_to`, and a continuation's result is
    /// read differently: its `rebuild_position` is the end of the contiguous frames
    /// from its own `from`, `from` itself while the gap is still open there, and never
    /// the image's rebuild position, which the caller leaves where the scan from it put
    /// it; its `next_frame`, or its `scanned_to` when it found none, ends the gap that
    /// began at the earlier call's `rebuild_position`, as far as it looked. The image's
    /// rebuild position moves only on a scan from it. `from` below 0, above the largest
    /// position or not a multiple of 32, and `to` below `from`, above the largest
    /// position or not a multiple of 32, are [`LogError::Position`] with the argument at
    /// fault as its `found`.
    pub fn scan(&self, from: i64, to: i64, limit: u32) -> Result<ImageScan, LogError> {
        let positions = self.mapped.positions;
        let align = i64::from(FRAME_ALIGNMENT);
        let max_position = positions.max_position();
        // The refusal names the argument at fault: `from` on its own, then `to` against
        // it, so that the message reads true.
        if from < 0 || from > max_position || from % align != 0 {
            return Err(LogError::Position {
                found: from,
                current: 0,
                limit: max_position,
            });
        }
        if to < from || to > max_position || to % align != 0 {
            return Err(LogError::Position {
                found: to,
                current: from,
                limit: max_position,
            });
        }
        let term_length = self.mapped.term_length();
        let end = to.min(from.saturating_add(i64::from(limit)));
        // The contiguous frames: each word's length, 0 at a gap, else the aligned
        // length to the next frame, which never runs past the term since the writer
        // inserted it within the term; a length past it is clamped to the term's end so
        // that a corrupt word cannot move the scan outside the mapping.
        let mut position = from;
        while position < end {
            let offset = positions.term_offset_of(position);
            let word = self
                .mapped
                .frame(positions.partition_of(position), offset)
                .word();
            let length = layout::frame_word_length(word);
            if length <= 0 {
                break;
            }
            let aligned = aligned_length(length as u32).min(term_length - offset);
            position = position.saturating_add(i64::from(aligned));
        }
        let rebuild_position = position.min(to);
        // The gap: words of 0 from the rebuild position to the next frame, the bound or
        // `to`.
        let mut next_frame = None;
        while position < end {
            let word = self
                .mapped
                .frame(
                    positions.partition_of(position),
                    positions.term_offset_of(position),
                )
                .word();
            if layout::frame_word_length(word) != 0 {
                next_frame = Some(position);
                break;
            }
            position += align;
        }
        Ok(ImageScan {
            rebuild_position,
            next_frame,
            scanned_to: position.min(to),
        })
    }
}

/// What [`ImageWriter::scan`] found between a position and the high-water mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImageScan {
    /// The end of the contiguous committed frames the scan walked from its `from`, as
    /// far as the bound let it. It is the image's rebuild position, where that moves
    /// to, only when `from` was the greater of the rebuild position and the fastest
    /// reader's position; a continuation from an earlier scan's `scanned_to` inside a
    /// gap starts on a word of 0, so its `rebuild_position` is its own `from`, a
    /// position inside the gap, which the caller does not store
    /// ([`ImageWriter::scan`]).
    pub rebuild_position: i64,
    /// The first position past the rebuild position with a frame, when the scan found
    /// one before its bound and below `to`: the end of the gap. `None` when the frames
    /// ran to `to`, when the words of 0 ran to `to`, or when the bound ended the scan.
    pub next_frame: Option<i64>,
    /// Where the scan stopped, and where a continuation starts: `to` when the scan
    /// reached it; `next_frame` itself, the position of the last word read, when a
    /// frame ended the gap; the position after the last word of 0 read when the bound
    /// ended the scan inside the gap; and the rebuild position itself when the bound
    /// ended it among the frames.
    pub scanned_to: i64,
}

impl fmt::Debug for ImageWriter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ImageWriter")
            .field("correlation_id", &self.mapped.fields.correlation_id())
            .finish()
    }
}

/// Nothing, but in this crate's own tests: there a publisher takes its steps between two
/// reads of one [`LogBuffers::look`].
#[cfg(not(test))]
#[inline(always)]
const fn between_two_reads() {}

#[cfg(test)]
fn between_two_reads() {
    let step = BETWEEN_TWO_READS.take();
    if let Some(mut step) = step {
        step();
        BETWEEN_TWO_READS.set(Some(step));
    }
}

#[cfg(test)]
thread_local! {
    /// What a test does between two reads of a look.
    static BETWEEN_TWO_READS: std::cell::Cell<Option<Box<dyn FnMut()>>> =
        const { std::cell::Cell::new(None) };
}

#[cfg(test)]
mod a_live_claim_behind_a_dead_one {
    //! Work item 924. A publisher reserves its place with an add to the tail and writes
    //! its claim's header after that. One that dies between the two leaves zeros, and the
    //! driver pads them up to the next frame that has a length. The place of a publisher
    //! that is not late can lie in that range. The steps of a claim are called apart here,
    //! which only a test in this crate can, so nothing rests on a clock or on chance.
    use std::cell::Cell;
    use std::rc::Rc;

    use super::*;
    use crate::log::LogType;

    const T: u32 = layout::MIN_TERM_LENGTH;
    /// A body of 8 bytes behind a header of 32, aligned to 32.
    const FRAME: u32 = 64;
    const DEAD: i64 = 1;
    const LIVE: i64 = 2;

    /// The driver at an open place, once it holds the dead publisher's lock: one look, and
    /// the padding as far as nobody that lives may write (ADR 0233).
    fn pads(log: &LogBuffers, place: i64) -> u32 {
        log.empty_slots_of(DEAD).unwrap();
        let claimed_to = log.producer_position().unwrap();
        let look = log.look(place, claimed_to).unwrap();
        assert!(look.open && look.holders == 0);
        log.pad_open_places(place, look.lowest.min(claimed_to))
            .unwrap()
    }

    struct Dir(std::path::PathBuf);

    impl Dir {
        fn new(test: &str) -> Self {
            let name = format!("cavalry-shm-live-claim-{}-{test}", std::process::id());
            let path = std::env::temp_dir().join(name);
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn log(dir: &Dir) -> LogBuffers {
        let fields =
            HeaderFields::new(LogType::Concurrent, 42, -5, T, 1408, T / 2, 1, 1001).unwrap();
        let log = LogBuffers::create(&dir.0, &fields).unwrap();
        log.set_connected(true).unwrap();
        log
    }

    /// A place that was reserved and whose claim's header is not written yet.
    struct Reserved {
        partition: usize,
        term_id: i32,
        term_offset: u32,
        position_after: i64,
    }

    /// The first half of `try_claim` for a body of 8 bytes: the add to the tail.
    fn reserve(publisher: &mut TermAppender) -> Reserved {
        let (partition, term_id, term_offset, position_after) =
            publisher.place(FRAME, i64::MAX).unwrap();
        Reserved {
            partition,
            term_id,
            term_offset,
            position_after,
        }
    }

    /// The second half of `try_claim`: the claim's header.
    fn write_header(publisher: &TermAppender, place: &Reserved) -> [u8; FRAME_HEADER as usize] {
        let header = layout::claim_header(
            &publisher.default_header,
            place.term_offset,
            FRAME_HEADER + 8,
            place.term_id,
            0,
        );
        publisher
            .mapped
            .frame(place.partition, place.term_offset)
            .claim(&header);
        header
    }

    /// The body and the commit, and the position that the publisher is told.
    fn commit(
        publisher: &TermAppender,
        place: &Reserved,
        header: &[u8; FRAME_HEADER as usize],
        body: &[u8; 8],
    ) -> i64 {
        publisher
            .mapped
            .body_mut(place.partition, place.term_offset, FRAME_HEADER + 8)
            .copy_from_slice(body);
        publisher
            .mapped
            .frame(place.partition, place.term_offset)
            .publish(layout::frame_word(&layout::committed_header(header)));
        place.position_after
    }

    /// The length that stands at an offset: 0 for none, negative for a claim.
    fn length_at(log: &LogBuffers, partition: usize, offset: u32) -> i32 {
        layout::frame_word_length(log.mapped.frame(partition, offset).word())
    }

    /// Every body from the reader's position on, and where it stands then.
    fn drained(reader: &mut TermReader) -> (Vec<String>, i64) {
        let mut bodies = Vec::new();
        loop {
            let before = reader.position();
            reader
                .poll(64, |body, _| {
                    bodies.push(String::from_utf8_lossy(body).into_owned());
                })
                .unwrap();
            if reader.position() == before {
                return (bodies, before);
            }
        }
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn a_fresh_claim_before_the_next_frame_is_read_or_refused() {
        let dir = Dir::new("next-frame");
        let log = log(&dir);
        let mut dead = log.appender_of(DEAD, DEAD).unwrap();
        let mut live = log.appender_of(LIVE, LIVE).unwrap();
        let mut next = log.appender().unwrap();
        let mut reader = log.reader(0).unwrap();

        let d = reserve(&mut dead);
        let x = reserve(&mut live);
        assert_eq!((d.term_offset, x.term_offset), (0, FRAME));
        assert_eq!(next.offer(b"the next", i64::MAX, 0).unwrap(), 192);
        assert_eq!([0, 64, 128].map(|at| length_at(&log, 0, at)), [0, 0, 40]);

        let outcome = pads(&log, 0);
        let padding = length_at(&log, 0, 0);
        let header = write_header(&live, &x);
        let told = commit(&live, &x, &header, b"the live");
        let (read, stands) = drained(&mut reader);
        println!(
            "next frame: {outcome} padded, a padding of {padding} bytes at 0; the live publisher \
             was told {told}; the reader was given {read:?} and stands at {stands}"
        );
        assert_eq!((outcome, padding), (1, 64));
        assert_eq!(
            read,
            ["the live", "the next"],
            "a publisher was told position {told} and the reader at {stands} has passed it"
        );
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn a_fresh_claim_at_the_end_of_the_term_is_read_or_refused() {
        let dir = Dir::new("end-of-term");
        let log = log(&dir);
        let mut dead = log.appender_of(DEAD, DEAD).unwrap();
        let mut live = log.appender_of(LIVE, LIVE).unwrap();
        let mut reader = log.reader(0).unwrap();
        for _ in 0..T / FRAME - 2 {
            dead.offer(b"a filler", i64::MAX, 0).unwrap();
        }
        let blocked = i64::from(T - 2 * FRAME);
        assert_eq!(drained(&mut reader).1, blocked);

        let d = reserve(&mut dead);
        let x = reserve(&mut live);
        assert_eq!((d.term_offset, x.term_offset), (T - 2 * FRAME, T - FRAME));
        assert_eq!(x.position_after, i64::from(T));

        let outcome = pads(&log, blocked);
        let padding = length_at(&log, 0, d.term_offset);
        let header = write_header(&live, &x);
        let told = commit(&live, &x, &header, b"the live");
        // The padding stops before the live one's place, so the term is not turned for it:
        // the next publisher does that, and is told to offer again.
        let mut next = log.appender().unwrap();
        assert_eq!(
            next.offer(b"the next", i64::MAX, 0),
            Err(ClaimError::AdminAction)
        );
        next.offer(b"the next", i64::MAX, 0).unwrap();
        let (read, stands) = drained(&mut reader);
        println!(
            "end of the term: {outcome} padded, a padding of {padding} bytes at {blocked}; the \
             live publisher was told {told}; the reader was given {read:?} and stands at \
             {stands}"
        );
        assert_eq!((outcome, padding), (1, 64));
        assert_eq!(
            read,
            ["the live", "the next"],
            "a publisher was told position {told} and the reader at {stands} has passed it"
        );
    }

    /// An exclusive publisher that stands between its tail's store and its header, with
    /// bytes of a body behind the place that could be taken for a later frame: the look
    /// says that the place is open and no claim's end, so the driver waits.
    #[test]
    #[cfg_attr(miri, ignore)]
    fn what_lies_behind_a_place_without_a_header_is_not_read() {
        let dir = Dir::new("no-header");
        let fields =
            HeaderFields::new(LogType::Exclusive, 42, -5, T, 1408, T / 2, 1, 1001).unwrap();
        let log = LogBuffers::create(&dir.0, &fields).unwrap();
        log.set_connected(true).unwrap();
        let mut held = log.appender_of(LIVE, LIVE).unwrap();
        let mut claim = held.try_claim(200, i64::MAX).unwrap();
        claim.body().fill(0x28);
        std::mem::forget(claim);
        log.mapped.frame(0, 0).publish(0);
        let look = log.look(0, log.producer_position().unwrap()).unwrap();
        assert!(look.open);
        assert_eq!(look.left, None);
    }

    /// A look in which `steps` happen between its reads number `at` and the next one, and
    /// whether the look came that far.
    fn look_beside(
        log: &Arc<LogBuffers>,
        place: i64,
        at: usize,
        steps: impl Fn(&LogBuffers) + 'static,
    ) -> (Look, bool) {
        let claimed_to = log.producer_position().unwrap();
        let (beside, count) = (Arc::clone(log), Rc::new(Cell::new(0)));
        let counted = Rc::clone(&count);
        BETWEEN_TWO_READS.set(Some(Box::new(move || {
            if counted.replace(counted.get() + 1) == at {
                steps(&beside);
            }
        })));
        let look = log.look(place, claimed_to).unwrap();
        BETWEEN_TWO_READS.set(None);
        (look, count.get() > at)
    }

    /// The publisher of a shared log commits and takes its word back between two reads of
    /// one look, whichever they are. No look finds the place open and nobody there: the
    /// words are read before the place.
    #[test]
    #[cfg_attr(miri, ignore)]
    fn a_commit_inside_a_look_leaves_no_open_place_without_its_holder() {
        let mut came = 0;
        for at in 0..3 {
            let dir = Dir::new(&format!("inside-a-look-{at}"));
            let log = Arc::new(log(&dir));
            let mut held = log.appender_of(LIVE, LIVE).unwrap();
            std::mem::forget(held.try_claim(8, i64::MAX).unwrap());
            let (look, beside) = look_beside(&log, 0, at, |log| {
                let word = log.mapped.frame(0, 0).word();
                let length = -layout::frame_word_length(word);
                log.mapped
                    .frame(0, 0)
                    .publish(layout::frame_word_with_length(word, length));
                for cells in &log.mapped.meta().publishers {
                    if cells.client_id() == Some(LIVE) {
                        cells.leave();
                    }
                }
            });
            came += usize::from(beside);
            assert!(!look.open || look.holders != 0, "after read {at}: {look:?}");
        }
        assert!(came >= 2, "the look stops between its reads");
    }

    /// An exclusive publisher commits its frame and goes on between two reads of one look,
    /// inside a term and where the frame ends with it. No look takes the frame for one that
    /// was left open: the place is read again after the proof.
    #[test]
    #[cfg_attr(miri, ignore)]
    fn a_publisher_that_goes_on_inside_a_look_has_left_nothing() {
        for with_its_term in [false, true] {
            let mut came = 0;
            for at in 0..3 {
                let dir = Dir::new(&format!("goes-on-inside-{with_its_term}-{at}"));
                let fields =
                    HeaderFields::new(LogType::Exclusive, 42, -5, T, 1408, T / 2, 1, 1001).unwrap();
                let log = Arc::new(LogBuffers::create(&dir.0, &fields).unwrap());
                log.set_connected(true).unwrap();
                let mut held = log.appender_of(LIVE, LIVE).unwrap();
                let place = if with_its_term { T - FRAME } else { 0 };
                while held.position().unwrap() < i64::from(place) {
                    held.offer(&[7; 8], i64::MAX, 0).unwrap();
                }
                std::mem::forget(held.try_claim(8, i64::MAX).unwrap());
                let held = std::cell::RefCell::new(held);
                let (look, beside) = look_beside(&log, i64::from(place), at, move |log| {
                    let frame = log.mapped.frame(0, place);
                    let word = frame.word();
                    let length = -layout::frame_word_length(word);
                    frame.publish(layout::frame_word_with_length(word, length));
                    let mut held = held.borrow_mut();
                    while held.offer(&[8; 8], i64::MAX, 0) == Err(ClaimError::AdminAction) {}
                });
                came += usize::from(beside);
                assert_eq!(
                    look.left, None,
                    "{with_its_term}, after read {at}: {look:?}"
                );
            }
            assert!(came >= 2, "the look stops between its reads");
        }
    }

    /// An exclusive publisher in a message of two fragments, whose tail is past both. It
    /// has left the first when the second's header is there, and not before: a first one
    /// that is open then was forgotten.
    #[test]
    #[cfg_attr(miri, ignore)]
    fn an_exclusive_publisher_has_left_a_fragment_once_it_wrote_behind_it() {
        let dir = Dir::new("fragments");
        let fields =
            HeaderFields::new(LogType::Exclusive, 42, -5, T, 1408, T / 2, 1, 1001).unwrap();
        let log = LogBuffers::create(&dir.0, &fields).unwrap();
        log.set_connected(true).unwrap();
        let mut held = log.appender_of(LIVE, LIVE).unwrap();
        let (_, term_id, _, after) = held.place(2 * FRAME, i64::MAX).unwrap();
        assert_eq!(log.producer_position().unwrap(), after);
        let header = |at| layout::claim_header(&held.default_header, at, 40, term_id, 0);
        let look = |place: u32| {
            let look = log.look(i64::from(place), after).unwrap();
            (look.open, look.left)
        };
        log.mapped.frame(0, 0).claim(&header(0));
        assert_eq!(look(0), (true, None), "it writes the first");
        let committed = layout::frame_word(&layout::committed_header(&header(0)));
        log.mapped.frame(0, 0).publish(committed);
        log.mapped.frame(0, FRAME).claim(&header(FRAME));
        assert_eq!(look(0), (false, None));
        assert_eq!(look(FRAME), (true, None), "it writes the second");
        log.mapped
            .frame(0, 0)
            .publish(layout::frame_word(&header(0)));
        assert_eq!(look(0), (true, Some(i64::from(FRAME))), "forgotten");
    }

    /// The control: the same three places with nobody dead.
    #[test]
    #[cfg_attr(miri, ignore)]
    fn three_claims_that_all_commit_are_all_read() {
        let dir = Dir::new("nobody-dead");
        let log = log(&dir);
        let mut first = log.appender().unwrap();
        let mut live = log.appender_of(LIVE, LIVE).unwrap();
        let mut next = log.appender().unwrap();
        let mut reader = log.reader(0).unwrap();

        let d = reserve(&mut first);
        let x = reserve(&mut live);
        next.offer(b"the next", i64::MAX, 0).unwrap();
        let header = write_header(&live, &x);
        commit(&live, &x, &header, b"the live");
        let header = write_header(&first, &d);
        commit(&first, &d, &header, b"the late");
        assert_eq!(
            drained(&mut reader),
            (
                vec!["the late".into(), "the live".into(), "the next".into()],
                192
            )
        );
    }

    /// The second control: one is dead, and the live one's header is there when the
    /// driver comes. The padding ends before it.
    #[test]
    #[cfg_attr(miri, ignore)]
    fn a_claim_whose_header_is_written_is_not_padded_over() {
        let dir = Dir::new("header-there");
        let log = log(&dir);
        let mut dead = log.appender_of(DEAD, DEAD).unwrap();
        let mut live = log.appender_of(LIVE, LIVE).unwrap();
        let mut next = log.appender().unwrap();
        let mut reader = log.reader(0).unwrap();

        reserve(&mut dead);
        let x = reserve(&mut live);
        next.offer(b"the next", i64::MAX, 0).unwrap();
        let header = write_header(&live, &x);
        assert_eq!(pads(&log, 0), 1);
        assert_eq!(length_at(&log, 0, 0), 64);
        commit(&live, &x, &header, b"the live");
        assert_eq!(
            drained(&mut reader),
            (vec!["the live".into(), "the next".into()], 192)
        );
    }
}
