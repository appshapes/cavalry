//! [`Subscription`] and [`Image`]: a client's handle for reading one stream, one image per
//! connected publication (`spec/log-buffer.md`, "Reading"; ADR 0021).
//!
//! The conductor opens an image's log and its position counter when the driver announces
//! it and hands them over through a bounded queue; the subscription applies the queue at
//! the start of each poll, and hands a mapping back through a second queue when its image
//! goes, so that the poll never opens or unmaps a file.

use std::collections::VecDeque;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};

use crate::owned::Owned as Counter;
use cavalry_proto::client_protocol::{Command, NULL_POSITION};
use cavalry_proto::frame::DataFrameHeader;
use cavalry_shm::command_ring::Producer;
use cavalry_shm::log::{Action, LogBuffers, LogError, Positions, TermReader};
use cavalry_shm::spsc;

use crate::conductor::Shared;
use crate::error::ClientError;

/// How many image events may wait for a subscription between two polls.
pub(crate) const IMAGE_QUEUE: usize = 64;

/// How many faults of images may wait for the polls that return them, one each: room
/// for every image a subscription holds. At the bound a poll leaves the next event in
/// its queue (ADR 0220).
const FAULT_LIST: usize = MAX_IMAGES;

/// How many terms a log has, so how many reads take a reader past the padding at its
/// position, whichever term it stands in.
const TERMS: usize = 3;

/// How many retired mappings may wait for the conductor to drop them.
pub(crate) const RETIRE_QUEUE: usize = 64;

/// How many images one subscription holds: the publications on one stream a process
/// reads at once. The driver holds 2048 images in all (`spec/client-protocol.md`,
/// "Sizes"); an image past this bound is reported as [`Fault::ImagesFull`] and retired
/// unread.
pub const MAX_IMAGES: usize = 256;

/// What the conductor hands a subscription: an image the driver announced, opened, or
/// one it withdrew.
pub(crate) enum ImageEvent {
    /// `available image`: the log and the position counter the driver allocated.
    Available {
        correlation_id: i64,
        session_id: i32,
        log: LogBuffers,
        position: Counter,
        source_identity: String,
    },
    /// `unavailable image`, by the image's correlation id.
    Unavailable { correlation_id: i64 },
    /// `available image` for an image whose log or position counter was gone when the
    /// conductor read the event (ADR 0078): nothing to map, and a fault to report.
    Gone { session_id: i32 },
}

/// A mapping the subscription no longer reads, for the conductor to drop. The image's
/// position is not in it: its handle was given up on the thread that polls, where its
/// release word is stored, and no other thread holds it afterwards (ADR 0179).
pub(crate) struct Retired {
    _log: LogBuffers,
}

/// What a subscription registers with the conductor when it is added, and what the
/// conductor sweeps when the subscription is gone.
pub(crate) struct Registration {
    pub(crate) registration_id: i64,
    pub(crate) images: spsc::Producer<ImageEvent>,
    pub(crate) retired: spsc::Consumer<Retired>,
    /// The correlation id of the subscription's `remove subscription`, which the
    /// subscription stores before it sends the command: [`NOT_REMOVED`] until then,
    /// [`REMOVAL_NOT_SENT`] when the command could not be written, and [`ADD_GAVE_UP`]
    /// when there never was a handle. The conductor sends what was not sent
    /// ([`crate::conductor::Conductor`], `send_owed`), keeps the registration until it
    /// reads the driver's answer to that command, and releases every record the driver
    /// announces for it meanwhile (ADR 0179).
    pub(crate) removal: Arc<AtomicI64>,
    /// Shared with the subscription: the images the driver refused it, which its next
    /// poll reports (ADR 0190).
    pub(crate) refusals: Arc<Refusals>,
    /// Whether the conductor has read the subscription's `subscription ready`: an
    /// `error` under its registration id after that answers no command, and is a
    /// refusal of one of its images (`spec/client-protocol.md`, "An image the driver
    /// could not make"). The conductor's alone.
    pub(crate) answered: bool,
}

/// The images the driver refused a subscription since its last poll, which the
/// conductor adds and the subscription's next poll takes whole (ADR 0190): one word,
/// the latest error code in its high half and the count in its low half. A slot of
/// one, never full: refusals between two polls merge, and the count stops at
/// `u32::MAX`, more images than a driver holds. A word of 0 is no refusal.
///
/// In a 128-byte slot of its own, as the client's state word is: the subscription
/// loads it on every poll, and the conductor's store, rare as it is, must not share
/// the line with what either thread writes often (ADR 0011).
#[repr(C, align(128))]
pub(crate) struct Refusals(AtomicU64);

impl Refusals {
    pub(crate) fn new() -> Self {
        Self(AtomicU64::new(0))
    }

    /// Adds one refusal with the driver's `error_code`. Called by the conductor alone.
    pub(crate) fn add(&self, error_code: i32) {
        // A compare-and-swap loop: the poll's take may empty the word between the
        // load and the store, and its count must not come back.
        let mut word = self.0.load(Ordering::Relaxed);
        loop {
            let count = u32::try_from(word & u64::from(u32::MAX))
                .unwrap_or(u32::MAX)
                .saturating_add(1);
            let next = (u64::from(error_code.cast_unsigned()) << 32) | u64::from(count);
            match self
                .0
                .compare_exchange_weak(word, next, Ordering::Release, Ordering::Relaxed)
            {
                Ok(_) => return,
                Err(actual) => word = actual,
            }
        }
    }

    /// Takes every refusal added since the last take: the latest error code and the
    /// count, or `None`. One relaxed load when there is none, which is every poll but
    /// the one after a refusal.
    pub(crate) fn take(&self) -> Option<(i32, u32)> {
        if self.0.load(Ordering::Relaxed) == 0 {
            return None;
        }
        let word = self.0.swap(0, Ordering::Acquire);
        let count = u32::try_from(word & u64::from(u32::MAX)).unwrap_or(u32::MAX);
        let error_code = u32::try_from(word >> 32).unwrap_or(0).cast_signed();
        (count > 0).then_some((error_code, count))
    }
}

/// [`Registration::removal`] while the subscription has sent no `remove subscription`.
pub(crate) const NOT_REMOVED: i64 = -1;
/// [`Registration::removal`] when the handle is gone and its remove command could not
/// be written, as when the ring was full: the conductor sends it when it can.
pub(crate) const REMOVAL_NOT_SENT: i64 = -2;
/// [`Registration::removal`] when the add waited past the response timeout, so that no
/// handle was made: the driver may still register it, and the conductor sends the
/// remove once it has read that the driver did.
pub(crate) const ADD_GAVE_UP: i64 = -3;

/// Why a poll could not go on. A fault names the image it retired; the subscription
/// keeps its other images and the next poll continues with them. A poll that faults
/// returns the fault and not the count: the fragments it handed over before the fault
/// were delivered, and the handler is the place that counts them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// A frame of the image failed a check of `spec/frame.md`, or the join position was
    /// outside the log: nothing from it on is delivered, and the image is retired. A
    /// stream that cannot be read is not guessed at (invariant 1).
    ///
    /// With the reason [`Fault::GONE`] the image was never read: the driver had removed
    /// its log, or freed its position counter, before this client's conductor read the
    /// image's announcement. The driver keeps both for the counter reuse timeout, 1 s,
    /// after the announcement, so the conductor was more than that behind
    /// (`spec/client-protocol.md`, "Events"; ADR 0078). Frames its publisher published
    /// after the join, if any, were not delivered to this subscription, and this fault
    /// is their report. The subscription and its client go on.
    ///
    /// With [`Fault::UNREAD`] or [`Fault::END_NOT_SEEN`] no check failed: the driver
    /// withdrew the image before its stream was known to be read to its end (ADR 0220).
    /// An image that went with no fault was read to its end once a poll has returned no
    /// fault.
    ///
    /// With [`Fault::TERM`] or [`Fault::OVERWRITTEN`] the log had gone on without this
    /// reader, and with the second one what this poll delivered is in doubt (ADR 0232).
    Image {
        /// The image's session id.
        session_id: i32,
        /// The reader's position when the check failed or the image went;
        /// `NULL_POSITION`, −1, for an image that was [`Fault::GONE`], which had no
        /// reader.
        position: i64,
        /// The check that failed, as the log page names it, or one of this type's
        /// constants.
        reason: &'static str,
    },
    /// The subscription holds [`MAX_IMAGES`] images and the driver announced another; it
    /// is retired unread, and its publisher sees a subscriber that never moves.
    ImagesFull {
        /// The image's session id.
        session_id: i32,
    },
    /// The driver could not make one or more images of this subscription since the
    /// poll before: its images registry held its capacity, 2,048, or its counters file
    /// had no record for the image's position, and it answered with an `error` under
    /// the subscription's registration id (`spec/client-protocol.md`, "An image the
    /// driver could not make"; ADR 0190). No frame of those publishers reaches this
    /// subscription, and this fault is the report. The refusal names no session.
    /// Refusals that arrive between two polls are one fault. The subscription keeps
    /// its other images, and it and its client go on.
    ImageRefused {
        /// The driver's error code of the latest refusal: 10, resource temporarily
        /// unavailable, in this version.
        error_code: i32,
        /// How many images the driver refused since the poll before, 1 or more.
        count: u32,
    },
    /// The client this subscription belongs to is closed, by [`crate::Cavalry::close`]
    /// or by what its conductor found, and [`crate::Cavalry::closed`] says which: no
    /// image comes or goes from here, so nothing more is read.
    Closed,
}

impl Fault {
    /// The reason of a [`Fault::Image`] for an image whose log or position counter was
    /// gone when the conductor read its announcement (`spec/log-buffer.md`, "What a
    /// reader rejects").
    pub const GONE: &'static str = "gone";

    /// The reason of a [`Fault::Image`] for an image that went with messages unread: the
    /// driver withdrew it while a message stood at the reader's position, or while that
    /// position was below the stream's end (ADR 0220). The position is the reader's, and
    /// nothing from it on was delivered, nor is anything the publisher sent later.
    pub const UNREAD: &'static str = "unread";

    /// The reason of a [`Fault::Image`] for an image that went before its end of stream
    /// was seen: everything up to the fault's position was read, no message stood there,
    /// and the publisher may have sent more. A message that arrived behind a gap is not
    /// delivered (ADR 0220).
    pub const END_NOT_SEEN: &'static str = "end-not-seen";

    /// The reason of a [`Fault::Image`] for an image whose log had gone on without this
    /// reader: a message of a later term stood at the reader's position, and was not
    /// delivered, nor was anything after it. The driver no longer counted the reader,
    /// most likely because this process was stopped for longer than the client liveness
    /// timeout, and the client closes next (`spec/log-buffer.md`, "A reader the driver
    /// no longer counts"; ADR 0232).
    pub const TERM: &'static str = "term";

    /// The reason of a [`Fault::Image`] for an image whose log was cleaned or written
    /// again while the handler of this very poll ran, for the same cause as
    /// [`Fault::TERM`]. The messages that the poll delivered of this image, from the
    /// fault's position on, may not be what was published, and cannot be taken back: a
    /// program that acted on them has to check what it did (ADR 0232).
    pub const OVERWRITTEN: &'static str = "overwritten";

    /// The fault's name: `image`, `images-full`, `image-refused` or `closed`, and for an
    /// image that went before its stream was read to its end `image-unread` or
    /// `image-end-not-seen`.
    pub fn reason(&self) -> &'static str {
        match self {
            Fault::Image {
                reason: Fault::UNREAD,
                ..
            } => "image-unread",
            Fault::Image {
                reason: Fault::END_NOT_SEEN,
                ..
            } => "image-end-not-seen",
            Fault::Image { .. } => "image",
            Fault::ImagesFull { .. } => "images-full",
            Fault::ImageRefused { .. } => "image-refused",
            Fault::Closed => "closed",
        }
    }
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const DOC: &str = cavalry_proto::doc_url!("reference/log-buffer", "reading");
        const DOC_UNCOUNTED: &str = cavalry_proto::doc_url!(
            "reference/log-buffer",
            "a-reader-the-driver-no-longer-counts"
        );
        const DOC_LIVENESS: &str =
            cavalry_proto::doc_url!("reference/client-protocol", "liveness-and-timeouts");
        const DOC_REFUSED: &str = cavalry_proto::doc_url!(
            "reference/client-protocol",
            "an-image-the-driver-could-not-make"
        );
        const DOC_GOES: &str =
            cavalry_proto::doc_url!("reference/client-protocol", "an-image-that-goes");
        let reason = self.reason();
        match self {
            Fault::Image {
                session_id,
                reason: Fault::GONE,
                ..
            } => write!(
                f,
                "poll stopped ({reason}): the image of session {session_id} was gone before \
                 this client read its announcement: the driver had removed its log or freed \
                 its position counter, so nothing from it is delivered, and frames published \
                 after the join, if any, were missed; the subscription and the client go on. \
                 The driver keeps both for the counter reuse timeout after it announces an \
                 image, so this client's conductor read the announcement later than that: \
                 look for what stopped this process, and if the stream was a replay, start \
                 it again from the position you hold; see {DOC_LIVENESS}"
            ),
            Fault::Image {
                session_id,
                position,
                reason: Fault::UNREAD,
            } => write!(
                f,
                "poll stopped ({reason}): the image of session {session_id} went with \
                 messages unread from position {position} on; neither they nor any sent \
                 later are delivered: its publication closed or went silent while this \
                 subscriber was behind; the subscription and the client go on. Read \
                 faster, or close a publication once its subscribers have answered; a \
                 recording, if there is one, has the rest; see {DOC_GOES}"
            ),
            Fault::Image {
                session_id,
                position,
                reason: Fault::END_NOT_SEEN,
            } => write!(
                f,
                "poll stopped ({reason}): the image of session {session_id} went before its \
                 end of stream was seen; all was read up to position {position}, and the \
                 publisher may have sent more; what came behind a gap is not delivered; the \
                 subscription and the client go on. Its host or the network went away, it \
                 removed this destination, or its end did not arrive: run `cavalry doctor` on \
                 both hosts; see {DOC_GOES}"
            ),
            Fault::Image {
                session_id,
                position,
                reason: check @ Fault::TERM,
            } => write!(
                f,
                "poll stopped ({reason}): the image of session {session_id} failed the `{check}` \
                 check at position {position}: its log went on without this reader; nothing \
                 from it on is delivered. This process was most likely stopped for longer than \
                 the client liveness timeout, and its client closes: connect a new one; a \
                 recording, if there is one, has the rest; see {DOC_UNCOUNTED}"
            ),
            Fault::Image {
                session_id,
                position,
                reason: check @ Fault::OVERWRITTEN,
            } => write!(
                f,
                "poll stopped ({reason}): the image of session {session_id} was `{check}` while \
                 its handler ran: what this poll delivered of it from position {position} on may \
                 not be what was published, so check what was done with it. This process was \
                 most likely stopped for longer than the client liveness timeout, and its \
                 client closes: connect a new one; see {DOC_UNCOUNTED}"
            ),
            Fault::Image {
                session_id,
                position,
                reason: check,
            } => write!(
                f,
                "poll stopped ({reason}): the image of session {session_id} failed the `{check}` \
                 check at position {position}; nothing from it on is delivered and the image is \
                 retired; the publisher wrote what the log page forbids, or the log is corrupt; \
                 run `cavalry doctor`; see {DOC}"
            ),
            Fault::ImagesFull { session_id } => write!(
                f,
                "poll stopped ({reason}): this subscription holds {MAX_IMAGES} images and the \
                 driver announced session {session_id}; it is retired unread; split the stream's \
                 readers across subscriptions; see {DOC}"
            ),
            Fault::ImageRefused { error_code, count } => write!(
                f,
                // Short enough to cross the C ABI whole with its URL: 494 bytes at a count
                // of 3 and code 10, where the ABI's buffer holds 511 (spec/c-abi.md).
                "poll stopped ({reason}): the driver could not make {count} of this \
                 subscription's images since the poll before, the latest with error code \
                 {error_code}; their frames do not reach it, but its other images and the \
                 client go on. Code 10: the driver's images registry or counters file is \
                 full; remove the subscriptions and publications nobody reads, then remove \
                 this subscription and add it again; see {DOC_REFUSED}"
            ),
            Fault::Closed => write!(
                f,
                "poll refused ({reason}): the client is closed, and Cavalry::closed says why; \
                 connect a new client and add the subscription again; see {DOC}"
            ),
        }
    }
}

impl std::error::Error for Fault {}

/// One publisher's stream as this subscription sees it.
pub struct Image {
    correlation_id: i64,
    session_id: i32,
    source_identity: String,
    reader: TermReader,
    position: Counter,
    log: LogBuffers,
}

impl Image {
    /// The id the driver gave this image: the `available image` event's correlation id.
    pub fn correlation_id(&self) -> i64 {
        self.correlation_id
    }

    /// The publication's session id.
    pub fn session_id(&self) -> i32 {
        self.session_id
    }

    /// Where the stream came from: `cavalry:ipc` in this version.
    pub fn source_identity(&self) -> &str {
        &self.source_identity
    }

    /// The reader's position: the start of the next frame it will read.
    pub fn position(&self) -> i64 {
        self.reader.position()
    }

    /// Whether the publication closed and this image has read everything it wrote.
    pub fn is_end_of_stream(&self) -> bool {
        self.reader.is_end_of_stream()
    }

    /// The position of a frame the handler was given from this image, from its
    /// header's term id and term offset (`spec/log-buffer.md`, "Positions"): for a
    /// replay's image, the position in the recording (ADR 0030). A frame's position is
    /// not the sum of the aligned lengths delivered before it: a padding frame, which
    /// fills the end of a term or covers an aborted claim, moves the position and is
    /// handed to no handler. The handler holds no borrow of the image while the
    /// subscription polls; [`Image::positions`] is the same arithmetic as a value it
    /// can hold.
    pub fn position_of(&self, header: &DataFrameHeader) -> i64 {
        self.positions()
            .position(header.term_id(), header.term_offset() as u32)
    }

    /// The position arithmetic of this image's log, the initial term id and the term
    /// length, as a copyable value: a fragment handler, which holds no borrow of the
    /// image, names the position of the frame it was given as
    /// `positions.position(header.term_id(), header.term_offset() as u32)`, which is
    /// [`Image::position_of`] of that header. The images a poll reads from are those
    /// [`Subscription::images`] lists before it; a poll with a fragment limit of 0
    /// applies the images the driver announced and reads no frame.
    pub fn positions(&self) -> Positions {
        self.log.positions()
    }

    /// Why this image, which the driver withdrew, is not known to be read to its end:
    /// [`Fault::UNREAD`], [`Fault::END_NOT_SEEN`], or `None` for one that is (ADR 0220).
    /// The mapping is as the driver left it: removing a log unlinks its file, and the
    /// driver stores the end of stream position before it announces that the image goes.
    ///
    /// A message at the reader's position is looked for before the positions are
    /// compared, so that one that was there and not read is told as `unread`, also where
    /// the driver stored no end. Padding holds no message and is passed, so that an
    /// unread frame of it at the end is no report. Once for each image, when it goes:
    /// no allocation, no lock, no system call.
    fn went(&mut self) -> Option<&'static str> {
        for _ in 0..TERMS {
            let before = self.reader.position();
            let mut message = false;
            let read = self.reader.controlled_poll(i64::MAX, 1, |_, _| {
                message = true;
                Action::Abort
            });
            // A frame that fails its check was not read either.
            if message || read.is_err() {
                return Some(Fault::UNREAD);
            }
            if self.reader.position() == before {
                break;
            }
        }
        if self.reader.is_end_of_stream() {
            None
        } else if self.log.end_of_stream_position() == i64::MAX {
            Some(Fault::END_NOT_SEEN)
        } else {
            Some(Fault::UNREAD)
        }
    }

    fn retire(self) -> Retired {
        // On the thread that polls, between two polls: the position's handle is
        // given up here, which stores its release word, and nothing stores this
        // image's position after this (ADR 0179). The mapping is dropped elsewhere.
        self.position.release();
        Retired { _log: self.log }
    }
}

impl fmt::Debug for Image {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Image")
            .field("correlation_id", &self.correlation_id)
            .field("session_id", &self.session_id)
            .field("position", &self.position())
            .finish()
    }
}

/// A client's handle for reading one stream on one channel, from every publication on
/// it, through a fragment handler. One subscription is polled from one thread at a
/// time. Closing sends `remove subscription`; dropping does the same.
pub struct Subscription {
    registration_id: i64,
    stream_id: i32,
    channel: String,
    client_id: i64,
    shared: Arc<Shared>,
    producer: Producer,
    images: Vec<Image>,
    incoming: spsc::Consumer<ImageEvent>,
    retired: spsc::Producer<Retired>,
    next: usize,
    /// Whether `remove subscription` was sent, so that `close` and `Drop` send it once.
    removed: bool,
    /// Whether this subscription has stored its images' release words: at its removal,
    /// or at the first poll that found its client closed.
    released: bool,
    /// Shared with the conductor's registration: the removal's correlation id.
    removal: Arc<AtomicI64>,
    /// Shared with the conductor's registration: the images the driver refused.
    refusals: Arc<Refusals>,
    /// The faults of images that no poll has returned yet, oldest first, at most
    /// [`FAULT_LIST`]: its room is made here, so that no poll allocates.
    faults: VecDeque<Fault>,
    scratch: Vec<u8>,
}

impl Subscription {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        registration_id: i64,
        stream_id: i32,
        channel: String,
        client_id: i64,
        shared: Arc<Shared>,
        producer: Producer,
        incoming: spsc::Consumer<ImageEvent>,
        retired: spsc::Producer<Retired>,
        removal: Arc<AtomicI64>,
        refusals: Arc<Refusals>,
    ) -> Self {
        Self {
            registration_id,
            stream_id,
            channel,
            client_id,
            shared,
            producer,
            images: Vec::with_capacity(MAX_IMAGES),
            incoming,
            retired,
            next: 0,
            removed: false,
            released: false,
            removal,
            refusals,
            faults: VecDeque::with_capacity(FAULT_LIST),
            scratch: vec![0u8; 64],
        }
    }

    /// Whether the client is closed. The first call that finds it so stores the
    /// release word of every image this subscription holds, and of every image queued
    /// for it: this thread polls, and stores, no more, and says so (ADR 0179).
    fn closed(&mut self) -> bool {
        if self.shared.closed().is_none() {
            return false;
        }
        self.release_images();
        true
    }

    /// Stores the release word of every image position this subscription holds or was
    /// handed, once. The caller polls no more.
    fn release_images(&mut self) {
        if self.released {
            return;
        }
        self.released = true;
        // Each image is taken out: its position's handle is given up here, and its
        // mapping goes to the conductor to drop, or is dropped here when the
        // conductor has gone, which unmaps on this thread and only now.
        while let Some(image) = self.images.pop() {
            self.retire(image);
        }
        // What the conductor queued and no poll took: the handle's drop is its release.
        while let Some(event) = self.incoming.poll() {
            drop(event);
        }
    }

    /// Reads up to `fragment_limit` fragments across the images, each handed to
    /// `handler` as its body and its header, a view into the log; stores each image's
    /// position with a release store after its share (`spec/log-buffer.md`, "Reading").
    /// Images the driver announced since the last poll join first; the images are
    /// polled in turn, starting one further along each call. An image joins once the
    /// client's conductor has handed it over, which is after the driver made it, so a
    /// publication can accept an offer before the subscription holds the image: a poll
    /// then delivers nothing, and the frames arrive on a later poll, from the image's
    /// join position, none lost. A caller that needs the image first polls until
    /// [`image_count`](Self::image_count) is above 0. Returns how many fragments
    /// were delivered, or the [`Fault`] that stopped the poll, with what was delivered
    /// before it already handed over and not counted in the result. A client that is
    /// closed is [`Fault::Closed`], one acquire load per poll. Nothing here allocates,
    /// locks, opens or unmaps, on the fault path either.
    ///
    /// An image that went with messages unread, or before its end was seen, is a
    /// [`Fault::Image`] of a poll, with [`Fault::UNREAD`] or [`Fault::END_NOT_SEEN`] (ADR
    /// 0220). It is a report and no end: poll on, and the other images deliver. When
    /// several images went at once, each poll returns one fault, the oldest first, and the
    /// images are out of [`images`](Self::images) from the first. Only a poll that returns
    /// no fault says that no fault waits: an image that went with none was then read to
    /// its end.
    pub fn poll<F>(&mut self, mut handler: F, fragment_limit: usize) -> Result<usize, Fault>
    where
        F: FnMut(&[u8], &DataFrameHeader),
    {
        if self.closed() {
            return Err(Fault::Closed);
        }
        self.apply_events()?;
        let count = self.images.len();
        if count == 0 {
            return Ok(0);
        }
        let start = self.next % count;
        self.next = (start + 1) % count;
        let mut delivered = 0;
        let mut faulted: Option<(usize, LogError)> = None;
        for step in 0..count {
            if delivered >= fragment_limit {
                break;
            }
            let index = (start + step) % count;
            let image = &mut self.images[index];
            match image.reader.poll(fragment_limit - delivered, &mut handler) {
                Ok(poll) => {
                    delivered += poll.fragments;
                    image.position.store_release(poll.position);
                }
                Err(error) => {
                    faulted = Some((index, error));
                    break;
                }
            }
        }
        if let Some((index, error)) = faulted {
            return Err(self.failed(index, &error));
        }
        Ok(delivered)
    }

    /// Reads up to `fragment_limit` fragments of one image, the first whose session id
    /// is `session_id`, and no frame that begins at or past `limit_position`: a frame
    /// that begins below the limit is delivered whole, and a limit at or below the
    /// image's position reads nothing (`spec/log-buffer.md`, "Reading"; ADR 0066). A
    /// limit of `i64::MAX` reads the image with no bound. The subscription's other images
    /// are not read by this call.
    ///
    /// The bound is for a stream that may be read only as far as something else has
    /// got: a cluster's service reads its log no further than the commit position
    /// ([`CommittedLog`](crate::CommittedLog)). A bound cannot be applied in the
    /// handler instead, since a frame the handler was given is behind the image's
    /// position and cannot be handed back.
    ///
    /// Images the driver announced since the last poll join first, as in
    /// [`poll`](Self::poll). Returns how many fragments were delivered, 0 when the
    /// subscription holds no image of that session, or the [`Fault`] that stopped the
    /// poll. Nothing here allocates, locks, opens or unmaps, on the fault path either.
    pub fn bounded_poll<F>(
        &mut self,
        session_id: i32,
        mut handler: F,
        limit_position: i64,
        fragment_limit: usize,
    ) -> Result<usize, Fault>
    where
        F: FnMut(&[u8], &DataFrameHeader),
    {
        if self.closed() {
            return Err(Fault::Closed);
        }
        self.apply_events()?;
        let Some(index) = self
            .images
            .iter()
            .position(|image| image.session_id == session_id)
        else {
            return Ok(0);
        };
        self.bounded_poll_at(index, limit_position, fragment_limit, &mut handler)
    }

    /// Reads up to `fragment_limit` fragments across the images, as [`poll`](Self::poll)
    /// does, with a handler that says for each fragment whether the read takes it
    /// (`spec/log-buffer.md`, "Reading"; ADR 0114). [`Action::Continue`] takes the
    /// fragment and goes on. [`Action::Break`] takes it and ends the read of that image.
    /// [`Action::Abort`] does not take it: the read of that image ends with the image's
    /// position at the fragment's first byte, the fragment is not counted, and the next
    /// read of the image hands the same fragment over again.
    ///
    /// The call is for a reader that learns from a fragment whether it can take it: one
    /// it must offer on a publication that is back-pressured now, or one after which
    /// the rest of the batch must wait. A handler given a fragment by `poll` cannot hand
    /// it back, since the image's position is past it. A fragment that is not taken
    /// holds its publisher as any unread fragment does: the publication's limit follows
    /// its slowest subscriber, so the publisher's `offer` returns back pressure once its
    /// window is full, and nothing is buffered between the two.
    ///
    /// An action ends the read of the image it was given a fragment of, and the call
    /// goes on to the next image, in turn as in `poll`, until `fragment_limit`
    /// fragments are taken or every image was read once. A handler that must take
    /// nothing more in this call returns [`Action::Abort`] for each fragment it is
    /// handed after that. Each image's position is stored after its share, so an
    /// aborted fragment is never behind the position the driver reads.
    ///
    /// Returns how many fragments were taken, or the [`Fault`] that stopped the call,
    /// as `poll` does. Nothing here allocates, locks, opens or unmaps, on the fault path
    /// either.
    pub fn controlled_poll<F>(
        &mut self,
        mut handler: F,
        fragment_limit: usize,
    ) -> Result<usize, Fault>
    where
        F: FnMut(&[u8], &DataFrameHeader) -> Action,
    {
        if self.closed() {
            return Err(Fault::Closed);
        }
        self.apply_events()?;
        let count = self.images.len();
        if count == 0 {
            return Ok(0);
        }
        let start = self.next % count;
        self.next = (start + 1) % count;
        let mut taken = 0;
        let mut faulted: Option<(usize, LogError)> = None;
        for step in 0..count {
            if taken >= fragment_limit {
                break;
            }
            let index = (start + step) % count;
            let image = &mut self.images[index];
            match image
                .reader
                .controlled_poll(i64::MAX, fragment_limit - taken, &mut handler)
            {
                Ok(poll) => {
                    taken += poll.fragments;
                    image.position.store_release(poll.position);
                }
                Err(error) => {
                    faulted = Some((index, error));
                    break;
                }
            }
        }
        if let Some((index, error)) = faulted {
            return Err(self.failed(index, &error));
        }
        Ok(taken)
    }

    /// [`bounded_poll`](Self::bounded_poll) with a handler that says for each fragment
    /// whether the read takes it, as [`controlled_poll`](Self::controlled_poll)'s does:
    /// one image, the first of `session_id`, no frame that begins at or past
    /// `limit_position`, and a fragment the handler aborts left at the image's
    /// position for the next read (`spec/log-buffer.md`, "Reading"; ADR 0114, ADR
    /// 0118).
    ///
    /// It is for a reader of a stream that may be read only so far, which learns
    /// from a fragment whether it can take it: a cluster's service, which reads its
    /// log no further than the commit position and leaves an entry unread while the
    /// reply it owes is back-pressured ([`ClusterService`](crate::ClusterService)).
    ///
    /// Returns how many fragments were taken, 0 when the subscription holds no image
    /// of that session, or the [`Fault`] that stopped the poll. Nothing here
    /// allocates, locks, opens or unmaps, on the fault path either.
    pub fn bounded_controlled_poll<F>(
        &mut self,
        session_id: i32,
        mut handler: F,
        limit_position: i64,
        fragment_limit: usize,
    ) -> Result<usize, Fault>
    where
        F: FnMut(&[u8], &DataFrameHeader) -> Action,
    {
        if self.closed() {
            return Err(Fault::Closed);
        }
        self.apply_events()?;
        let Some(index) = self
            .images
            .iter()
            .position(|image| image.session_id == session_id)
        else {
            return Ok(0);
        };
        let Some(image) = self.images.get_mut(index) else {
            return Ok(0);
        };
        match image
            .reader
            .controlled_poll(limit_position, fragment_limit, &mut handler)
        {
            Ok(poll) => {
                image.position.store_release(poll.position);
                Ok(poll.fragments)
            }
            Err(error) => Err(self.failed(index, &error)),
        }
    }

    /// Reads every image but the first of `session_id` with no bound, up to
    /// `fragment_limit` fragments in all, and drops what it reads: for a reader of one
    /// session on a stream others may publish on, whose images would otherwise hold
    /// their publishers at this subscription's position (`spec/log-buffer.md`, "The
    /// driver": a publication's limit follows its slowest subscriber).
    pub(crate) fn discard_others(
        &mut self,
        session_id: i32,
        fragment_limit: usize,
    ) -> Result<usize, Fault> {
        if self.closed() {
            return Err(Fault::Closed);
        }
        self.apply_events()?;
        let kept = self
            .images
            .iter()
            .position(|image| image.session_id == session_id);
        let mut dropped = 0;
        let mut index = 0;
        while index < self.images.len() && dropped < fragment_limit {
            if Some(index) == kept {
                index += 1;
                continue;
            }
            // A fault removes the image at `index` and returns: the next call goes on.
            dropped += self.bounded_poll_at(
                index,
                i64::MAX,
                fragment_limit - dropped,
                &mut |_: &[u8], _: &DataFrameHeader| {},
            )?;
            index += 1;
        }
        Ok(dropped)
    }

    /// Takes out the image at `index`, whose read failed with `error`, counts it (ADR
    /// 0232) and says what the poll returns: for a frame, the check of `spec/frame.md`
    /// that it failed. Its position is not stored again: what the driver reads of it
    /// stays where the read began.
    #[cold]
    fn failed(&mut self, index: usize, error: &LogError) -> Fault {
        self.shared.count_rejected_frame();
        let image = self.images.swap_remove(index);
        let fault = Fault::Image {
            session_id: image.session_id,
            position: image.position(),
            reason: match error {
                LogError::Frame(frame) => frame.reason(),
                other => other.reason(),
            },
        };
        self.retire(image);
        fault
    }

    /// The bounded read of the image at `index`, its position stored after it; a frame
    /// that fails a check removes the image, as in [`poll`](Self::poll).
    fn bounded_poll_at<F>(
        &mut self,
        index: usize,
        limit_position: i64,
        fragment_limit: usize,
        handler: &mut F,
    ) -> Result<usize, Fault>
    where
        F: FnMut(&[u8], &DataFrameHeader),
    {
        let Some(image) = self.images.get_mut(index) else {
            return Ok(0);
        };
        match image
            .reader
            .bounded_poll(limit_position, fragment_limit, handler)
        {
            Ok(poll) => {
                image.position.store_release(poll.position);
                Ok(poll.fragments)
            }
            Err(error) => Err(self.failed(index, &error)),
        }
    }

    /// Applies what the conductor queued: new images join, withdrawn ones go. The
    /// images the driver refused since the last poll come first, as one fault; the
    /// queue's events are applied at the next poll (ADR 0190).
    ///
    /// Every event that waits is applied, and the oldest fault is returned: a poll that
    /// stopped at each fault would take one event of a burst, and a full queue closes
    /// the client (ADR 0220). The other faults wait in `faults`, and at its bound the
    /// next event stays in the queue.
    fn apply_events(&mut self) -> Result<(), Fault> {
        if let Some((error_code, count)) = self.refusals.take() {
            return Err(Fault::ImageRefused { error_code, count });
        }
        while self.faults.len() < FAULT_LIST {
            let Some(event) = self.incoming.poll() else {
                break;
            };
            if let Some(fault) = self.apply(event) {
                self.faults.push_back(fault);
            }
        }
        match self.faults.pop_front() {
            Some(fault) => Err(fault),
            None => Ok(()),
        }
    }

    /// Applies one event, and says what it was a fault of, if it was one.
    fn apply(&mut self, event: ImageEvent) -> Option<Fault> {
        match event {
            ImageEvent::Available {
                correlation_id,
                session_id,
                log,
                position,
                source_identity,
            } => {
                if self.images.len() >= MAX_IMAGES {
                    self.retire_parts(log, position);
                    return Some(Fault::ImagesFull { session_id });
                }
                let join = position.load_acquire();
                let reader = match log.reader(join) {
                    Ok(reader) => reader,
                    Err(error) => {
                        self.retire_parts(log, position);
                        return Some(Fault::Image {
                            session_id,
                            position: join,
                            reason: error.reason(),
                        });
                    }
                };
                self.images.push(Image {
                    correlation_id,
                    session_id,
                    source_identity,
                    reader,
                    position,
                    log,
                });
                None
            }
            ImageEvent::Unavailable { correlation_id } => {
                let index = self
                    .images
                    .iter()
                    .position(|image| image.correlation_id == correlation_id)?;
                let mut image = self.images.swap_remove(index);
                let fault = image.went().map(|reason| Fault::Image {
                    session_id: image.session_id,
                    position: image.position(),
                    reason,
                });
                self.retire(image);
                fault
            }
            ImageEvent::Gone { session_id } => Some(Fault::Image {
                session_id,
                position: NULL_POSITION,
                reason: Fault::GONE,
            }),
        }
    }

    /// Hands a mapping back to the conductor to drop. When the retire queue is full the
    /// mapping is dropped here, which unmaps on this thread: rare, since the conductor
    /// drains the queue on every cycle, and said here.
    fn retire(&mut self, image: Image) {
        let retired = image.retire();
        if let Err(retired) = self.retired.offer(retired) {
            drop(retired);
        }
    }

    fn retire_parts(&mut self, log: LogBuffers, position: Counter) {
        position.release();
        let retired = Retired { _log: log };
        if let Err(retired) = self.retired.offer(retired) {
            drop(retired);
        }
    }

    /// How many images the subscription reads from.
    pub fn image_count(&self) -> usize {
        self.images.len()
    }

    /// The images, in no particular order.
    pub fn images(&self) -> &[Image] {
        &self.images
    }

    /// Whether at least one publication is connected: an image exists.
    pub fn is_connected(&self) -> bool {
        !self.images.is_empty()
    }

    /// The id under which the driver knows this subscription: the add command's
    /// correlation id.
    pub fn registration_id(&self) -> i64 {
        self.registration_id
    }

    /// The stream id.
    pub fn stream_id(&self) -> i32 {
        self.stream_id
    }

    /// The channel.
    pub fn channel(&self) -> &str {
        &self.channel
    }

    /// Whether the client this subscription belongs to is closed, so that every poll
    /// from here is [`Fault::Closed`]. [`Subscription::close`] consumes the handle, so a
    /// subscription the caller still holds is closed only with its client.
    pub fn is_closed(&self) -> bool {
        self.shared.closed().is_some()
    }

    /// Sends `remove subscription`, so the driver withdraws this subscription's images
    /// and frees their position counters, and drops the images here, on the control
    /// plane. A driver that is gone cannot be told, and that is not an error here.
    pub fn close(mut self) -> Result<(), ClientError> {
        self.remove();
        Ok(())
    }

    fn remove(&mut self) {
        if self.removed {
            return;
        }
        self.removed = true;
        // The release words first: nothing polls this subscription again, and the
        // driver gives none of its records to another owner before it reads them
        // (ADR 0179). Then the command, with its correlation id where the conductor
        // reads it, so that the conductor keeps the registration, and releases what
        // the driver still announces for it, until the driver has answered.
        self.release_images();
        // A client that is closed has nothing registered with the driver, which
        // removed this subscription with the client: a command from it now would read
        // to the driver as a new client's first.
        if self.shared.closed().is_some() {
            self.removal.store(REMOVAL_NOT_SENT, Ordering::Release);
            self.images.clear();
            return;
        }
        let correlation_id = self.producer.next_correlation_id();
        let command = Command::RemoveSubscription {
            client_id: self.client_id,
            correlation_id,
            registration_id: self.registration_id,
        };
        let sent = command.write(&mut self.scratch).is_ok_and(|length| {
            self.removal.store(correlation_id, Ordering::Release);
            self.shared
                .write(
                    &mut self.producer,
                    command.command_type() as i32,
                    &self.scratch[..length],
                )
                .is_ok()
        });
        if !sent {
            self.removal.store(REMOVAL_NOT_SENT, Ordering::Release);
        }
        self.images.clear();
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.remove();
    }
}

impl fmt::Debug for Subscription {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Subscription")
            .field("registration_id", &self.registration_id)
            .field("stream_id", &self.stream_id)
            .field("channel", &self.channel)
            .field("images", &self.images.len())
            .field("closed", &self.is_closed())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::{Fault, Refusals};

    /// The slot of one (ADR 0190): refusals between two takes merge into one, with
    /// their count and the latest code, whatever its sign; a take empties it; and the
    /// count stops at `u32::MAX` rather than wrap to a word that reads as none.
    #[test]
    fn refusals_merge_into_one_until_taken_and_the_count_stops_at_its_bound() {
        let refusals = Refusals::new();
        assert_eq!(refusals.take(), None);
        refusals.add(10);
        assert_eq!(refusals.take(), Some((10, 1)));
        assert_eq!(refusals.take(), None, "a take empties the slot");
        for _ in 0..127 {
            refusals.add(10);
        }
        refusals.add(-3);
        assert_eq!(
            refusals.take(),
            Some((-3, 128)),
            "the latest code, every refusal"
        );
        refusals.0.store(u64::from(u32::MAX) - 1, Ordering::Relaxed);
        refusals.add(10);
        refusals.add(10);
        assert_eq!(refusals.take(), Some((10, u32::MAX)));
        assert_eq!(refusals.take(), None);
    }

    /// The fault's message says what was refused, how many, the latest code, what to
    /// do next, and the docs anchor; its name is `image-refused`.
    #[test]
    fn an_image_refused_says_how_many_the_latest_code_and_what_to_do() {
        let fault = Fault::ImageRefused {
            error_code: 10,
            count: 128,
        };
        assert_eq!(fault.reason(), "image-refused");
        let message = fault.to_string();
        for part in [
            "poll stopped (image-refused)",
            "128 of this subscription's images",
            "error code 10",
            "remove this subscription and add it again",
            cavalry_proto::doc_url!(
                "reference/client-protocol",
                "an-image-the-driver-could-not-make"
            ),
        ] {
            assert!(message.contains(part), "{part:?} in {message:?}");
        }
    }

    /// The two reports of an image that went fit the C ABI's buffer whole, 511 bytes, with
    /// the longest session and position, and say what happened and where (ADR 0220).
    #[test]
    fn the_faults_of_an_image_that_went_fit_the_abis_message_and_name_the_position() {
        for (reason, name) in [
            (Fault::UNREAD, "image-unread"),
            (Fault::END_NOT_SEEN, "image-end-not-seen"),
        ] {
            let fault = Fault::Image {
                session_id: i32::MIN,
                position: i64::MAX,
                reason,
            };
            assert_eq!(fault.reason(), name);
            let message = fault.to_string();
            assert!(message.len() <= 511, "{} bytes: {message}", message.len());
            for part in [
                name,
                "the subscription and the client go on",
                &i64::MAX.to_string(),
                cavalry_proto::doc_url!("reference/client-protocol", "an-image-that-goes"),
            ] {
                assert!(message.contains(part), "{part:?} in {message:?}");
            }
        }
    }
}
