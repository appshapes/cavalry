//! [`FragmentAssembler`]: hands a subscriber each message whole, however many frames
//! carried it (`spec/log-buffer.md`, "Reassembling a message"; ADR 0200). In Aeron, this
//! is `FragmentAssembler` and `ControlledFragmentAssembler` (`docs/glossary.md`).
//!
//! What it knows of an image is in the slot the subscription gave that image, so a poll
//! finds it with no search. A buffer is in a slot while a message is being put together
//! there, and in the pool otherwise, so images whose messages do not overlap share one.

use std::fmt;

use cavalry_proto::frame::{DataFrameHeader, Flags, HEADER_LENGTH};
use cavalry_shm::log::layout::aligned_length;
use cavalry_shm::log::{Action, LogError};

use crate::subscription::{Fault, Image, MAX_IMAGES, Subscription};

/// The most memory the buffers of a [`FragmentAssembler::new`] take together: 256 MiB,
/// which is 16 messages of the longest any log allows, 16 MiB, in assembly at once, 32 of
/// the longest a `cavalry:ipc` publication sends, 8 MiB, and 128 of the longest a
/// `cavalry:udp` publication sends with the default term, 2 MiB.
/// [`FragmentAssembler::with_memory_limit`] takes another.
pub const ASSEMBLY_MEMORY: usize = 256 * 1024 * 1024;

/// Why an assembler's poll could not go on. What was handed over before it is delivered
/// and not counted, as with a [`Fault`], and the next poll goes on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssemblyFault {
    /// The subscription's own read stopped: what [`Subscription::poll`] returns.
    Poll(Fault),
    /// A message was not handed over, no part of it, because the assembler was not given
    /// all of its fragments. This is the report of its absence (invariant 1): one for
    /// each break in an image's stream, at its place among that image's messages. The
    /// assembler goes on with the image's next whole message.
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
    /// replay started, inside the message.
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
                        "this reader joined the stream inside the message; if it must have the \
                         message, replay a recording of the stream from the message's start",
                    AssemblyFault::CUT_SHORT =>
                        "its last fragments never came; look for what stopped its publisher, or \
                         for a poll of this subscription that is not the assembler's",
                    AssemblyFault::TOO_LONG =>
                        "it is longer than its log allows; its publisher is not one of \
                         Cavalry's, so find what sends on this stream",
                    _ =>
                        "its image went before its last fragment came; look for what stopped its \
                         publisher or the network between, and replay a recording of the stream \
                         if this reader must have the message",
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
    /// Inside a message that was reported dropped: its other fragments are passed.
    Passing,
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

/// The buffers no message is in, the bound on all of them, and the images that wait for
/// one.
struct Pool {
    free: Vec<Vec<u8>>,
    /// The capacity of every buffer, in the pool or in a slot, together.
    held: usize,
    limit: usize,
    /// By slot: when its image began to wait for a buffer, or [`NOT_WAITING`].
    tickets: Vec<u64>,
    next_ticket: u64,
    waiting: usize,
}

/// A slot's ticket while its image waits for no buffer: later than every ticket.
const NOT_WAITING: u64 = u64::MAX;

impl Pool {
    /// A buffer of at least `needed` bytes for the message that begins in `slot`'s image,
    /// or `None`: the image waits, and gets one before an image that began to wait later.
    fn admit(&mut self, slot: usize, needed: usize) -> Option<Vec<u8>> {
        let ticket = self.tickets.get(slot).copied().unwrap_or(NOT_WAITING);
        // A scan of the slots only while another image waits.
        let others = self.waiting - usize::from(ticket != NOT_WAITING);
        let behind = others > 0 && self.tickets.iter().any(|&other| other < ticket);
        let buffer = if behind { None } else { self.take(needed) };
        if buffer.is_some() {
            self.forget(slot);
        } else if ticket == NOT_WAITING
            && let Some(entry) = self.tickets.get_mut(slot)
        {
            *entry = self.next_ticket;
            self.next_ticket += 1;
            self.waiting += 1;
        }
        buffer
    }

    /// The smallest free buffer that holds `needed` bytes. With none, a new one of
    /// `needed` bytes in the place of a free one that is too small, so that there are
    /// never more buffers than messages were in assembly at once; and `None` when the
    /// bytes in use leave no room for it under the limit. One buffer is always allowed.
    fn take(&mut self, needed: usize) -> Option<Vec<u8>> {
        let fits = (0..self.free.len())
            .filter(|&index| self.free[index].capacity() >= needed)
            .min_by_key(|&index| self.free[index].capacity());
        if let Some(index) = fits {
            let mut buffer = self.free.swap_remove(index);
            buffer.clear();
            return Some(buffer);
        }
        let idle: usize = self.free.iter().map(Vec::capacity).sum();
        let in_use = self.held - idle;
        if in_use > 0 && in_use.saturating_add(needed) > self.limit {
            return None;
        }
        // The free ones are all too small. One makes way for the new one, and more do
        // while the limit asks for it.
        while let Some(small) = self.free.pop() {
            self.held -= small.capacity();
            if self.held.saturating_add(needed) <= self.limit {
                break;
            }
        }
        let buffer = Vec::with_capacity(needed);
        self.held += buffer.capacity();
        Some(buffer)
    }

    fn give_back(&mut self, buffer: Vec<u8>) {
        // Never past its capacity, `MAX_IMAGES`: a slot has one buffer at the most, and
        // `take` makes one only when it finds none to replace.
        self.free.push(buffer);
    }

    /// `slot`'s image waits no longer.
    fn forget(&mut self, slot: usize) {
        if let Some(ticket) = self.tickets.get_mut(slot)
            && *ticket != NOT_WAITING
        {
            *ticket = NOT_WAITING;
            self.waiting -= 1;
        }
    }
}

/// The header of a message of `length` bytes, from its first fragment's and its last's,
/// as Aeron's `BufferBuilder` completes it: what the one frame that held it all would
/// have carried at the first's place.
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
            Progress::Between | Progress::Passing => None,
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
/// is sent as several fragments, and [`Subscription::poll`] hands over each by itself. In
/// Aeron, this is `FragmentAssembler`, and `ControlledFragmentAssembler` for
/// [`controlled_poll`](Self::controlled_poll).
///
/// Make one assembler for a subscription and poll through it, and through nothing else:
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
/// [`AssemblyFault::MessageDropped`]. Aeron's assembler drops it and tells nobody. A
/// program that polls on after that fault is handed every whole message.
///
/// **Memory** has a bound. A buffer holds the longest message its image's log allows, the
/// lesser of its term ÷ 8 and 16 MiB. It is made when a long message begins and no free
/// buffer fits, is used again for the next, and only the bytes that messages wrote to it
/// are resident. All of them together stay within the limit, [`ASSEMBLY_MEMORY`] unless
/// [`with_memory_limit`](Self::with_memory_limit) gave another. When a long message
/// begins and there is no room for its buffer, its image is left where it is, that
/// message unread, until a message in assembly ends: nothing is dropped, its publisher is
/// back-pressured as by any subscriber that is behind, and the images that wait are
/// served in the order they came. [`waiting`](Self::waiting) counts them.
pub struct FragmentAssembler {
    slots: Vec<Slot>,
    pool: Pool,
    /// The [`Subscription::identity`] the slots are of; 0 before the first poll.
    subscription: u64,
    /// The subscription's count of images gone, when every slot's image was last found.
    images_gone: u64,
}

impl FragmentAssembler {
    /// An assembler whose buffers take [`ASSEMBLY_MEMORY`] at the most. It allocates its
    /// tables here, and a buffer when a message first needs one.
    pub fn new() -> Self {
        Self::with_memory_limit(ASSEMBLY_MEMORY)
    }

    /// An assembler whose buffers take `limit` bytes together at the most. One buffer is
    /// always allowed, so that a message of any length is delivered under any limit: a
    /// limit below one message's buffer assembles one long message at a time.
    pub fn with_memory_limit(limit: usize) -> Self {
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
                limit,
                tickets: vec![NOT_WAITING; MAX_IMAGES],
                next_ticket: 0,
                waiting: 0,
            },
            subscription: 0,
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

    /// How many images waited for a buffer when they were last read: 0 unless the memory
    /// limit holds a long message back.
    pub fn waiting(&self) -> usize {
        self.pool.waiting
    }

    /// The bytes the assembler's buffers take now, in use and free.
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

    fn read<F>(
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
        let place = image.slot;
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
                        slot.progress = Progress::Passing;
                        dropped = Some(slot.dropped(position, AssemblyFault::TOO_LONG));
                        return Action::Break;
                    }
                    let Some(mut buffer) = pool.admit(place, longest) else {
                        return Action::Abort;
                    };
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
                    Progress::Passing
                };
                let (broken_at, reason) = match &mut slot.progress {
                    Progress::Passing => {
                        slot.progress = rest;
                        return Action::Continue;
                    }
                    Progress::Between => (position, AssemblyFault::NO_BEGIN),
                    Progress::Assembling { begin, next, .. } if *next != position => {
                        (*begin, AssemblyFault::CUT_SHORT)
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
            && let Some(begin) = slot.end(pool, Progress::Passing)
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
            self.pool.forget(place);
            // The next image to hold the slot is a new one, whatever its id.
            slot.correlation_id = -1;
            if let Some(begin) = slot.end(&mut self.pool, Progress::Between) {
                return Err(slot.dropped(begin, AssemblyFault::IMAGE_GONE));
            }
        }
        self.subscription = subscription.identity;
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
            .field("memory_limit", &self.pool.limit)
            .field("waiting", &self.waiting())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_IMAGES, NOT_WAITING, Pool};

    fn pool(limit: usize) -> Pool {
        Pool {
            free: Vec::with_capacity(MAX_IMAGES),
            held: 0,
            limit,
            tickets: vec![NOT_WAITING; MAX_IMAGES],
            next_ticket: 0,
            waiting: 0,
        }
    }

    /// At the bound a message waits, the images are served in the order they began to
    /// wait, and one that goes leaves the line.
    #[test]
    fn a_full_pool_serves_the_images_that_wait_in_their_order() {
        let mut pool = pool(100);
        let first = pool.admit(0, 60).expect("room");
        assert!(pool.admit(1, 60).is_none());
        assert!(
            pool.admit(2, 40).is_none(),
            "it fits, and image 1 came first"
        );
        assert!(pool.admit(3, 10).is_none());
        assert_eq!(pool.waiting, 3);
        pool.give_back(first);
        assert!(
            pool.admit(0, 60).is_none(),
            "the last to come, though it had it before"
        );
        assert!(pool.admit(2, 40).is_none());
        let second = pool.admit(1, 60).expect("the first that waited");
        assert_eq!((pool.waiting, pool.held), (3, 60));
        pool.forget(2);
        let third = pool.admit(3, 40).expect("image 2 has gone");
        assert_eq!((pool.waiting, pool.held), (1, 100));
        pool.give_back(second);
        pool.give_back(third);
        assert!(pool.admit(0, 60).is_some());
        assert_eq!((pool.waiting, pool.held), (0, 100));
    }

    /// One buffer is allowed under any limit, and only one.
    #[test]
    fn a_limit_below_one_message_allows_one_at_a_time() {
        let mut pool = pool(0);
        let buffer = pool.admit(0, 8192).expect("one is always allowed");
        assert!(pool.admit(1, 8192).is_none());
        pool.give_back(buffer);
        assert!(pool.admit(1, 16384).is_some(), "the free one made way");
        assert_eq!(pool.held, 16384);
    }

    /// Every image in assembly at once, in both sizes: the free list never passes the
    /// capacity it was made with, and a second round allocates nothing.
    #[test]
    fn there_are_never_more_buffers_than_images() {
        let mut pool = pool(usize::MAX);
        for needed in [64, 128, 64, 128] {
            let buffers: Vec<_> = (0..MAX_IMAGES)
                .map(|slot| pool.admit(slot, needed).expect("room"))
                .collect();
            for buffer in buffers {
                pool.give_back(buffer);
            }
            assert_eq!(pool.free.len(), MAX_IMAGES);
        }
        assert_eq!(pool.free.capacity(), MAX_IMAGES);
        assert_eq!(pool.held, 128 * MAX_IMAGES);
    }
}
