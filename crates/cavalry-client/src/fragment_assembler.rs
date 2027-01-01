//! [`FragmentAssembler`]: hands a subscriber each message whole, however many frames
//! carried it (`spec/log-buffer.md`, "Reassembling a message"; ADR 0200).
//!
//! What it knows of an image is in the slot the subscription gave that image, so a poll
//! finds it with no search. A buffer is in a slot while a message is being put together
//! there, and in the pool otherwise, so images whose messages do not overlap share one.

use std::fmt;

use cavalry_proto::frame::{DataFrameHeader, Flags, HEADER_LENGTH};
use cavalry_shm::log::layout::aligned_length;
use cavalry_shm::log::{Action, LogError};

use crate::subscription::{Fault, Image, MAX_IMAGES, Subscription};

/// Why an assembler's poll could not go on. What was handed over before it is delivered
/// and not counted, as with a [`Fault`], and the next poll goes on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssemblyFault {
    /// The subscription's own read stopped: what [`Subscription::poll`] returns.
    Poll(Fault),
    /// A message was not handed over, no part of it, because the assembler was not given
    /// all of its fragments. This is the report of its absence (invariant 1), at its place
    /// among that image's messages. A message with a gap in it can be reported twice, once
    /// where it stops and once where its fragments go on, since those may be another
    /// message's: so the reports can be more than the messages, and are never fewer than
    /// the messages the assembler was given a part of. It goes on with the image's next
    /// whole message.
    MessageDropped {
        /// The session id of the image the message was read from.
        session_id: i32,
        /// The position of the first of the message's fragments that the assembler was
        /// given.
        position: i64,
        /// Which break it was: [`AssemblyFault::NO_BEGIN`],
        /// [`AssemblyFault::CUT_SHORT`], [`AssemblyFault::TOO_LONG`] or
        /// [`AssemblyFault::IMAGE_GONE`].
        reason: &'static str,
    },
}

impl AssemblyFault {
    /// The message's first fragment was never read: the image joined its stream, or a
    /// replay started, inside the message, or the driver put padding in the place of a
    /// fragment its publisher did not commit in time. Or these are the later fragments of
    /// a message already reported, after a gap that padding or a poll of the
    /// subscription's own left in it.
    pub const NO_BEGIN: &'static str = "no-begin";
    /// The fragments stopped before the message's last: its publisher died or was
    /// stopped inside its offer, and the driver filled the rest with padding, or the
    /// program read fragments of it with a poll of the subscription's own.
    pub const CUT_SHORT: &'static str = "cut-short";
    /// The fragments add up to more than the image's log allows a message to be, which
    /// no publication of Cavalry's sends.
    pub const TOO_LONG: &'static str = "too-long";
    /// The image went from the subscription before the message's last fragment came, or
    /// the assembler was given another subscription to poll.
    pub const IMAGE_GONE: &'static str = "image-gone";

    /// The fault's name: the [`Fault`]'s own, or `message-dropped`.
    pub const fn reason(&self) -> &'static str {
        match self {
            AssemblyFault::Poll(fault) => fault.reason(),
            AssemblyFault::MessageDropped { .. } => "message-dropped",
        }
    }
}

/// The reasons of [`AssemblyFault::MessageDropped`], each at its number less one in the key
/// of the counter `client.dropped_message_reports` (`counters.toml`).
pub(crate) const REASONS: [&str; crate::conductor::DROP_REASONS] = [
    AssemblyFault::NO_BEGIN,
    AssemblyFault::CUT_SHORT,
    AssemblyFault::TOO_LONG,
    AssemblyFault::IMAGE_GONE,
];

impl From<Fault> for AssemblyFault {
    fn from(fault: Fault) -> Self {
        AssemblyFault::Poll(fault)
    }
}

impl fmt::Display for AssemblyFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const DOC: &str = cavalry_proto::doc_url!("reference/log-buffer", "reassembling-a-message");
        match self {
            AssemblyFault::Poll(fault) => fault.fmt(f),
            AssemblyFault::MessageDropped {
                session_id,
                position,
                reason: cause,
            } => write!(
                f,
                "poll stopped ({}): a message of session {session_id}, its first fragment read \
                 at position {position}, was not delivered ({cause}): {}; poll again for the \
                 messages after it; see {DOC}",
                self.reason(),
                match *cause {
                    AssemblyFault::NO_BEGIN =>
                        "this reader joined the stream inside the message, or its publisher \
                         was stopped while it wrote it, or these are the later fragments of a \
                         message reported before; if this reader must have the message, \
                         replay a recording of the stream from before it",
                    AssemblyFault::CUT_SHORT =>
                        "its last fragments never came; look for what stopped its publisher, or \
                         for a poll of this subscription that is not the assembler's",
                    AssemblyFault::TOO_LONG =>
                        "it is longer than its log allows; its publisher is not one of \
                         Cavalry's, so find what sends on this stream",
                    _ =>
                        "its image went before its last fragment came, or the assembler was \
                         given another subscription; look for what stopped its publisher or \
                         the network between, and replay a recording of the stream if this \
                         reader must have the message",
                }
            ),
        }
    }
}

impl std::error::Error for AssemblyFault {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            AssemblyFault::Poll(fault) => Some(fault),
            AssemblyFault::MessageDropped { .. } => None,
        }
    }
}

/// Where the assembler is in one image's stream.
enum Progress {
    /// Between two messages, or at an image's join.
    Between,
    /// Inside a message that was reported dropped: its other fragments are passed, while
    /// each is where the one before it ended.
    Passing {
        /// The position its next fragment has.
        next: i64,
    },
    /// Inside a message, its fragments so far in the buffer.
    Assembling {
        buffer: Vec<u8>,
        /// How many of the buffer's bytes are fragments that were taken. The last
        /// fragment of a message the handler aborted may stand past them.
        length: usize,
        /// The header of the message's first fragment.
        first: DataFrameHeader,
        /// The position of the message's first fragment.
        begin: i64,
        /// The position its next fragment has: a message's fragments are consecutive.
        next: i64,
    },
}

/// What the assembler knows of the image that holds this slot of the subscription's.
struct Slot {
    correlation_id: i64,
    session_id: i32,
    progress: Progress,
}

/// The buffers no message is in.
struct Pool {
    free: Vec<Vec<u8>>,
    /// The capacity of every buffer, in the pool or in a slot, together.
    held: usize,
}

impl Pool {
    /// The smallest free buffer that holds `needed` bytes. With none, a new one of
    /// `needed` bytes, in the place of a free one that is too small: so there are never
    /// more buffers than messages were in assembly at once, one an image at the most, and
    /// each buffer that is given up is given up for a longer one.
    fn take(&mut self, needed: usize) -> Vec<u8> {
        let fits = (0..self.free.len())
            .filter(|&index| self.free[index].capacity() >= needed)
            .min_by_key(|&index| self.free[index].capacity());
        if let Some(index) = fits {
            let mut buffer = self.free.swap_remove(index);
            buffer.clear();
            return buffer;
        }
        if let Some(small) = self.free.pop() {
            self.held -= small.capacity();
        }
        let buffer = Vec::with_capacity(needed);
        self.held += buffer.capacity();
        buffer
    }

    fn give_back(&mut self, buffer: Vec<u8>) {
        // Never past its capacity, `MAX_IMAGES`: a slot has one buffer at the most, and
        // `take` adds one only when it finds none to replace.
        self.free.push(buffer);
    }
}

/// The header of a message of `length` bytes, from its first fragment's and its last's,
/// what the one frame that held it all would have carried at the first's place.
fn whole_header(first: &DataFrameHeader, last: &DataFrameHeader, length: usize) -> DataFrameHeader {
    // Never refused: a message is at most 16 MiB.
    DataFrameHeader::new(
        first.frame_type(),
        first.flags() | last.flags(),
        HEADER_LENGTH + length,
    )
    .map_or(*first, |header| {
        header
            .with_term_offset(first.term_offset())
            .with_session_id(first.session_id())
            .with_stream_id(first.stream_id())
            .with_term_id(first.term_id())
            .with_reserved_value(first.reserved_value())
    })
}

impl Slot {
    /// Gives the slot's buffer back, if it has one, and leaves `progress` in its place.
    /// The position of the message that was in the buffer, when there was one.
    fn end(&mut self, pool: &mut Pool, progress: Progress) -> Option<i64> {
        match std::mem::replace(&mut self.progress, progress) {
            Progress::Assembling { buffer, begin, .. } => {
                pool.give_back(buffer);
                Some(begin)
            }
            Progress::Between | Progress::Passing { .. } => None,
        }
    }

    fn dropped(&self, position: i64, reason: &'static str) -> AssemblyFault {
        AssemblyFault::MessageDropped {
            session_id: self.session_id,
            position,
            reason,
        }
    }
}

/// Reads a subscription and hands its program each message whole, however many frames
/// carried it (`spec/log-buffer.md`, "Reassembling a message"; ADR 0200). A message
/// longer than [`Publication::max_payload_length`](crate::Publication::max_payload_length)
/// is sent as several fragments, and [`Subscription::poll`] hands over each by itself.
///
/// Make one assembler for a subscription and poll through it, and through nothing else.
/// Fragments that a poll of the subscription's own reads are not the assembler's, and an
/// assembler that is given another subscription starts afresh; either way the message it
/// was in is reported:
///
/// ```
/// use cavalry_client::{Cavalry, FragmentAssembler, Offer};
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let dir = std::env::temp_dir().join(format!("cavalry-assembler-doc-{}", std::process::id()));
/// # let log_dir = dir.with_extension("log");
/// # let driver = cavalry_driver::Driver::start(&dir, &log_dir)?;
/// let mut client = Cavalry::connect_to(&dir)?;
/// let mut subscription = client.add_subscription("cavalry:ipc", 1001)?;
/// let mut publication = client.add_publication("cavalry:ipc", 1001)?;
/// let mut assembler = FragmentAssembler::new();
///
/// // 100,000 bytes: 73 fragments at the default MTU.
/// let sent: Vec<u8> = (0..100_000).map(|i| (i % 251) as u8).collect();
/// while let Err(refused) = publication.offer(&sent) {
///     match refused {
///         Offer::NotConnected | Offer::BackPressured | Offer::AdminAction => {}
///         other => return Err(other.into()),
///     }
/// }
///
/// // One call of the handler, with all of them.
/// let mut received = Vec::new();
/// while received.is_empty() {
///     assembler.poll(&mut subscription, |message, _| received.push(message.to_vec()), 10)?;
/// }
/// assert_eq!(received, [sent]);
/// # client.close()?;
/// # driver.close()?;
/// # std::fs::remove_dir_all(&dir).ok();
/// # std::fs::remove_dir_all(&log_dir).ok();
/// # Ok(())
/// # }
/// ```
///
/// **A message in one frame** is handed over as the view into the log it is, with no
/// copy. **A longer one** is copied, fragment by fragment, into a buffer, and handed over
/// once, when its last fragment is read, with the header that one frame holding all of it
/// would have: the first fragment's place, ids and reserved value, 32 bytes and the
/// message's length as its frame length, and [`Flags::UNFRAGMENTED`]. So
/// [`Image::position_of`] of a header is where its message begins, and a replay from
/// there gives the message whole. The position after a longer message is not that
/// position and the frame length, since each fragment has a header of its own: it is
/// [`Image::position`] after a [`controlled_poll`](Self::controlled_poll) that broke at
/// the message.
///
/// **A message that cannot be whole** is dropped, and the poll that finds it out returns
/// [`AssemblyFault::MessageDropped`]. A
/// program that polls on after that fault is handed every whole message. The client counts
/// the faults, for each reason, in a counter it adds at the first one,
/// `client.dropped_message_reports`, which `cavalry doctor` explains.
///
/// **Memory** has a bound: one buffer for each image that is inside a long message, so
/// [`MAX_IMAGES`] of them at the most, each as long as the longest message its image's
/// log allows, the lesser of its term ÷ 8 and 16 MiB. Only the bytes that messages wrote
/// to a buffer are resident. A buffer is made when a long message begins and no free one
/// fits, is used again by whichever image needs one next, and is kept when its image
/// goes. No image ever waits for one: an image past the bound is one the subscription
/// does not hold, [`Fault::ImagesFull`]. [`memory`](Self::memory) says what the buffers
/// take, and [`free_unused`](Self::free_unused) gives back those no message is in.
pub struct FragmentAssembler {
    slots: Vec<Slot>,
    pool: Pool,
    /// The [`Subscription::identity`] the slots are of; 0 before the first poll.
    subscription: u64,
    /// That subscription's stream id, for the report of a message it left unfinished.
    stream_id: i32,
    /// The subscription's count of images gone, when every slot's image was last found.
    images_gone: u64,
}

impl FragmentAssembler {
    /// An assembler for one subscription. It allocates its tables here, and a buffer when
    /// a message first needs one.
    pub fn new() -> Self {
        Self {
            slots: (0..MAX_IMAGES)
                .map(|_| Slot {
                    correlation_id: -1,
                    session_id: 0,
                    progress: Progress::Between,
                })
                .collect(),
            pool: Pool {
                free: Vec::with_capacity(MAX_IMAGES),
                held: 0,
            },
            subscription: 0,
            stream_id: 0,
            images_gone: 0,
        }
    }

    /// [`Subscription::poll`], with `handler` given each message whole. `fragment_limit`
    /// counts fragments, as there, so a poll can end inside a message, and a later one
    /// goes on with it: a poll that returns above 0 may have handed over nothing. Returns
    /// how many fragments were read, or the [`AssemblyFault`] that stopped the poll.
    ///
    /// Nothing here locks or makes a syscall, and nothing allocates but a buffer the
    /// first time messages need it.
    pub fn poll<F>(
        &mut self,
        subscription: &mut Subscription,
        mut handler: F,
        fragment_limit: usize,
    ) -> Result<usize, AssemblyFault>
    where
        F: FnMut(&[u8], &DataFrameHeader),
    {
        self.read(
            subscription,
            |message, header| {
                handler(message, header);
                Action::Continue
            },
            fragment_limit,
        )
    }

    /// [`Subscription::controlled_poll`], with `handler` given each message whole and
    /// answering for all of it. [`Action::Abort`] leaves the message: the next read of
    /// the image hands the whole of it over again. The image's position is then at the
    /// message's last fragment, and the fragments before it are in the assembler, so a
    /// reader that starts again elsewhere starts where the message begins, which its header
    /// says.
    pub fn controlled_poll<F>(
        &mut self,
        subscription: &mut Subscription,
        handler: F,
        fragment_limit: usize,
    ) -> Result<usize, AssemblyFault>
    where
        F: FnMut(&[u8], &DataFrameHeader) -> Action,
    {
        self.read(subscription, handler, fragment_limit)
    }

    /// The length of the assembler's buffers together, in use and free. What messages
    /// have not written of it is not resident.
    pub fn memory(&self) -> usize {
        self.pool.held
    }

    /// Gives the buffers no message is in back to the allocator, for a program that has
    /// read its long messages and keeps the assembler.
    pub fn free_unused(&mut self) {
        while let Some(buffer) = self.pool.free.pop() {
            self.pool.held -= buffer.capacity();
        }
    }

    /// [`read_on`](Self::read_on), with a message reported dropped counted for the
    /// client whose subscription is polled. A message that another subscription left
    /// unfinished is counted there too, under the stream it was on.
    fn read<F>(
        &mut self,
        subscription: &mut Subscription,
        handler: F,
        fragment_limit: usize,
    ) -> Result<usize, AssemblyFault>
    where
        F: FnMut(&[u8], &DataFrameHeader) -> Action,
    {
        let read = self.read_on(subscription, handler, fragment_limit);
        if let Err(AssemblyFault::MessageDropped { reason, .. }) = &read
            && let Some(index) = REASONS.iter().position(|known| known == reason)
        {
            subscription.shared.drops.add(index, self.stream_id);
        }
        read
    }

    fn read_on<F>(
        &mut self,
        subscription: &mut Subscription,
        mut handler: F,
        fragment_limit: usize,
    ) -> Result<usize, AssemblyFault>
    where
        F: FnMut(&[u8], &DataFrameHeader) -> Action,
    {
        if subscription.closed() {
            // Its images are gone: the messages they left unfinished come first, each the
            // fault of one poll.
            self.find_gone(subscription)?;
            return Err(Fault::Closed.into());
        }
        subscription.apply_events()?;
        self.find_gone(subscription)?;
        let count = subscription.images.len();
        if count == 0 {
            return Ok(0);
        }
        let start = subscription.turn(count);
        let mut taken = 0;
        for step in 0..count {
            if taken >= fragment_limit {
                break;
            }
            let index = (start + step) % count;
            let image = &mut subscription.images[index];
            match self.read_image(image, &mut handler, fragment_limit - taken) {
                Ok((fragments, None)) => taken += fragments,
                Ok((_, Some(dropped))) => return Err(dropped),
                Err(error) => return Err(subscription.retire_faulted(index, &error).into()),
            }
        }
        Ok(taken)
    }

    /// Reads one image's share and stores its position. A message dropped ends the read.
    fn read_image<F>(
        &mut self,
        image: &mut Image,
        handler: &mut F,
        fragment_limit: usize,
    ) -> Result<(usize, Option<AssemblyFault>), LogError>
    where
        F: FnMut(&[u8], &DataFrameHeader) -> Action,
    {
        let Self { slots, pool, .. } = self;
        // The subscription's slots and these are both `MAX_IMAGES`.
        let Some(slot) = slots.get_mut(image.slot) else {
            return Ok((0, None));
        };
        if slot.correlation_id != image.correlation_id {
            // A new image. `find_gone` has emptied the slot of the one before.
            slot.correlation_id = image.correlation_id;
            slot.session_id = image.session_id;
        }
        let positions = image.positions();
        let longest = image.max_message_length();
        let mut dropped = None;
        let poll = image
            .reader
            .controlled_poll(i64::MAX, fragment_limit, |body, header| {
                let flags = header.flags();
                let begins = flags.contains(Flags::BEGIN);
                let ends = flags.contains(Flags::END);
                if begins {
                    if matches!(slot.progress, Progress::Assembling { .. }) {
                        // The message before has no end. This one is read by the next poll.
                        if let Some(begin) = slot.end(pool, Progress::Between) {
                            dropped = Some(slot.dropped(begin, AssemblyFault::CUT_SHORT));
                        }
                        return Action::Abort;
                    }
                    if ends {
                        slot.progress = Progress::Between;
                        return handler(body, header);
                    }
                }
                let position =
                    positions.position(header.term_id(), header.term_offset().cast_unsigned());
                let after =
                    position + i64::from(aligned_length(header.frame_length().cast_unsigned()));
                if begins {
                    if body.len() > longest {
                        slot.progress = Progress::Passing { next: after };
                        dropped = Some(slot.dropped(position, AssemblyFault::TOO_LONG));
                        return Action::Break;
                    }
                    let mut buffer = pool.take(longest);
                    buffer.extend_from_slice(body);
                    slot.progress = Progress::Assembling {
                        length: buffer.len(),
                        buffer,
                        first: *header,
                        begin: position,
                        next: after,
                    };
                    return Action::Continue;
                }
                // What the rest of a dropped message leaves behind.
                let rest = if ends {
                    Progress::Between
                } else {
                    Progress::Passing { next: after }
                };
                let (broken_at, reason) = match &mut slot.progress {
                    Progress::Passing { next } if *next == position => {
                        slot.progress = rest;
                        return Action::Continue;
                    }
                    // With no message in progress, or past a second break in one that was
                    // reported: this fragment may be another message's.
                    Progress::Between | Progress::Passing { .. } => {
                        (position, AssemblyFault::NO_BEGIN)
                    }
                    Progress::Assembling { next, .. } if *next != position => {
                        // It is no part of this message, so the next poll reads it.
                        if let Some(begin) = slot.end(pool, Progress::Between) {
                            dropped = Some(slot.dropped(begin, AssemblyFault::CUT_SHORT));
                        }
                        return Action::Abort;
                    }
                    Progress::Assembling { begin, length, .. }
                        if *length + body.len() > longest =>
                    {
                        (*begin, AssemblyFault::TOO_LONG)
                    }
                    Progress::Assembling {
                        buffer,
                        length,
                        first,
                        next,
                        ..
                    } => {
                        // The buffer holds `longest`, so this never grows it.
                        buffer.truncate(*length);
                        buffer.extend_from_slice(body);
                        if !ends {
                            *length = buffer.len();
                            *next = after;
                            return Action::Continue;
                        }
                        let action = handler(buffer, &whole_header(first, header, buffer.len()));
                        if action != Action::Abort {
                            slot.end(pool, Progress::Between);
                        }
                        return action;
                    }
                };
                slot.end(pool, rest);
                dropped = Some(slot.dropped(broken_at, reason));
                Action::Break
            })?;
        image.position.store_release(poll.position);
        // Padding is handed to no handler: a read that passed some inside a message has
        // passed the place its next fragment had.
        if let Progress::Assembling { next, .. } = slot.progress
            && next != poll.position
            && let Some(begin) = slot.end(pool, Progress::Between)
        {
            dropped = Some(slot.dropped(begin, AssemblyFault::CUT_SHORT));
        }
        Ok((poll.fragments, dropped))
    }

    /// Ends what the slots hold of images that have gone from the subscription, or of
    /// another subscription: a message in assembly is the fault, one a call, and its
    /// buffer is free.
    fn find_gone(&mut self, subscription: &Subscription) -> Result<(), AssemblyFault> {
        let same = self.subscription == subscription.identity;
        if same && self.images_gone == subscription.images_gone {
            return Ok(());
        }
        for (place, slot) in self.slots.iter_mut().enumerate() {
            let here = same
                && subscription.images.iter().any(|image| {
                    image.slot == place && image.correlation_id == slot.correlation_id
                });
            if here {
                continue;
            }
            // The next image to hold the slot is a new one, whatever its id.
            slot.correlation_id = -1;
            if let Some(begin) = slot.end(&mut self.pool, Progress::Between) {
                return Err(slot.dropped(begin, AssemblyFault::IMAGE_GONE));
            }
        }
        self.subscription = subscription.identity;
        self.stream_id = subscription.stream_id();
        self.images_gone = subscription.images_gone;
        Ok(())
    }
}

impl Default for FragmentAssembler {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for FragmentAssembler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FragmentAssembler")
            .field("memory", &self.memory())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::{FragmentAssembler, MAX_IMAGES};

    /// Every image in assembly at once, in both sizes: the free list never passes the
    /// capacity it was made with, and a second round makes no buffer.
    #[test]
    fn there_are_never_more_buffers_than_images() {
        let mut pool = FragmentAssembler::new().pool;
        for (needed, held) in [(64, 64), (128, 128), (64, 128), (128, 128)] {
            let buffers: Vec<_> = (0..MAX_IMAGES).map(|_| pool.take(needed)).collect();
            assert!(pool.free.is_empty());
            for buffer in buffers {
                assert!(buffer.is_empty() && buffer.capacity() >= needed);
                pool.give_back(buffer);
            }
            assert_eq!(pool.held, held * MAX_IMAGES);
        }
        assert_eq!(pool.free.capacity(), MAX_IMAGES);
    }

    /// A free buffer that is long enough is used, the shortest such; one that is not makes
    /// way for one that is, so sizes only rise.
    #[test]
    fn the_shortest_free_buffer_that_fits_is_used_and_a_short_one_makes_way() {
        let mut pool = FragmentAssembler::new().pool;
        let (small, large) = (pool.take(64), pool.take(256));
        pool.give_back(large);
        pool.give_back(small);
        assert_eq!(pool.take(32).capacity(), 64);
        let large = pool.take(128);
        assert_eq!(large.capacity(), 256);
        pool.give_back(large);
        assert_eq!(pool.take(512).capacity(), 512);
        assert_eq!(pool.held, 64 + 512);
    }
}
