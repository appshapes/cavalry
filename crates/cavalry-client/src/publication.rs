//! [`Publication`]: a client's handle for writing one stream (`spec/log-buffer.md`,
//! "Claim, commit and abort"; ADR 0021).

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use cavalry_proto::client_protocol::Command;
use cavalry_shm::command_ring::Producer;
use cavalry_shm::counters::CounterValue;
use cavalry_shm::log::{BufferClaim, ClaimError, LogBuffers, TermAppender};

use crate::conductor::Shared;
use crate::error::ClientError;
use crate::subscription::REMOVAL_NOT_SENT;

/// Why a claim or an offer did not write: the result codes, as a type the caller
/// cannot drop by mistake. Nothing was written. The caller decides: wait on
/// `BackPressured` and `NotConnected`, try again at once on `AdminAction`, close on
/// `MaxPositionExceeded`, and stop on `Closed`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Offer {
    /// No subscriber has a position on this stream: nothing is lost, and the message
    /// would have nobody to reach.
    NotConnected,
    /// The slowest subscriber is a publication window behind: back-pressure, returned to
    /// the caller and never absorbed (invariant 3).
    BackPressured,
    /// The term rotated under the claim: try again at once.
    AdminAction,
    /// The stream reached the largest position its term length allows.
    MaxPositionExceeded,
    /// The client this publication belongs to is closed, by [`crate::Cavalry::close`]
    /// or by what its conductor found, and [`crate::Cavalry::closed`] says which. Every
    /// claim and offer after the close is refused so before anything is reserved and
    /// before the limit is looked at: the driver ends the stream at the producer position
    /// it loads on `client close`, and a frame reserved past it would be one no
    /// subscriber is told of (`spec/log-buffer.md`, "Closing").
    Closed,
    /// The message is longer than this log allows.
    TooLong {
        /// The length asked for.
        found: usize,
        /// The longest this publication allows for the call made.
        limit: usize,
    },
}

impl Offer {
    /// The result's name: `not-connected`, `back-pressured`, `admin-action`,
    /// `max-position-exceeded`, `closed` or `too-long`.
    pub const fn reason(self) -> &'static str {
        match self {
            Offer::NotConnected => "not-connected",
            Offer::BackPressured => "back-pressured",
            Offer::AdminAction => "admin-action",
            Offer::MaxPositionExceeded => "max-position-exceeded",
            Offer::Closed => "closed",
            Offer::TooLong { .. } => "too-long",
        }
    }
}

impl From<ClaimError> for Offer {
    fn from(error: ClaimError) -> Self {
        match error {
            ClaimError::NotConnected => Offer::NotConnected,
            ClaimError::BackPressured => Offer::BackPressured,
            ClaimError::AdminAction => Offer::AdminAction,
            ClaimError::MaxPositionExceeded => Offer::MaxPositionExceeded,
            ClaimError::Closed => Offer::Closed,
            ClaimError::TooLong { found, limit } => Offer::TooLong { found, limit },
        }
    }
}

impl fmt::Display for Offer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const DOC: &str = cavalry_proto::doc_url!("reference/log-buffer", "claim-commit-and-abort");
        let reason = self.reason();
        match self {
            Offer::Closed => write!(
                f,
                "offer refused ({reason}): the client is closed, and Cavalry::closed says why; \
                 connect a new client and add the publication again; see {DOC}"
            ),
            Offer::TooLong { found, limit } => write!(
                f,
                "offer refused ({reason}): a message of {found} bytes, this publication allows \
                 {limit}; split the message, or use offer, which fragments up to the term \
                 length ÷ 8, a term a cavalry:udp publication's channel may name longer \
                 with term-length; see {DOC}"
            ),
            other => write!(
                f,
                "offer refused ({reason}): {}; see {DOC}",
                match other {
                    Offer::NotConnected =>
                        "no subscriber has a position on this stream; nothing is lost, try \
                         again when one connects",
                    Offer::BackPressured =>
                        "the slowest subscriber is a window behind; try again later, and read \
                         subscription.position to find it",
                    Offer::AdminAction => "the term rotated; try again at once",
                    Offer::MaxPositionExceeded =>
                        "the stream reached the largest position its term length allows; \
                         close the publication and add a new one",
                    Offer::Closed | Offer::TooLong { .. } => unreachable!(),
                }
            ),
        }
    }
}

impl std::error::Error for Offer {}

/// What a refusal of the appender is to the caller. A refusal that waits on the
/// subscribers, `not-connected` or `back-pressured`, is `closed` once the client is,
/// since the limit will not move again: the client may close between the state's load
/// before the claim and the claim's refusal.
fn refusal(shared: &Shared, error: ClaimError) -> Offer {
    match error {
        ClaimError::NotConnected | ClaimError::BackPressured if shared.closed().is_some() => {
            Offer::Closed
        }
        error => Offer::from(error),
    }
}

/// What an `add publication` registers with the conductor before the command goes: what
/// the conductor needs to remove the publication when its handle could not, or when
/// there never was one.
pub(crate) struct PublicationRegistration {
    /// The correlation id of the add command, which is the client's registration.
    pub(crate) registration_id: i64,
    /// [`NOT_REMOVED`](crate::subscription::NOT_REMOVED) while the add is under way and
    /// while the handle lives; then [`NOTHING_TO_REMOVE`], [`REMOVAL_NOT_SENT`] or
    /// [`ADD_GAVE_UP`](crate::subscription::ADD_GAVE_UP). The client's thread stores it,
    /// and the conductor acts on it.
    pub(crate) removal: Arc<AtomicI64>,
    /// Whether the conductor has read the driver's `publication ready` for it. The
    /// conductor's alone.
    pub(crate) answered: bool,
}

/// [`PublicationRegistration::removal`] when the driver has the remove command, or has
/// nothing to remove: the conductor forgets the registration.
pub(crate) const NOTHING_TO_REMOVE: i64 = -4;

/// A client's handle for writing one stream on one channel: claim a frame and commit
/// it, or offer a message, each against the limit the driver maintains. One
/// publication is used from one thread at a time. Closing sends `remove publication`;
/// dropping does the same.
pub struct Publication {
    log: LogBuffers,
    appender: TermAppender,
    limit: CounterValue,
    shared: Arc<Shared>,
    producer: Producer,
    client_id: i64,
    registration_id: i64,
    /// This handle's own registration, which its commands name: the correlation id of
    /// its add command, and another than `registration_id` when it joined a publication.
    own_registration_id: i64,
    /// What became of this registration, for the conductor and for the client
    /// ([`PublicationRegistration::removal`]).
    removal: Arc<AtomicI64>,
    session_id: i32,
    stream_id: i32,
    channel: String,
    exclusive: bool,
    /// Whether `remove publication` was sent, so that `close` and `Drop` send it once.
    removed: bool,
    scratch: Vec<u8>,
}

impl Publication {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        log: LogBuffers,
        limit: CounterValue,
        shared: Arc<Shared>,
        producer: Producer,
        client_id: i64,
        registration_id: i64,
        own_registration_id: i64,
        removal: Arc<AtomicI64>,
        session_id: i32,
        stream_id: i32,
        channel: String,
        exclusive: bool,
    ) -> Result<Self, ClientError> {
        let appender = log.appender_of(client_id, own_registration_id)?;
        Ok(Self {
            log,
            appender,
            limit,
            shared,
            producer,
            client_id,
            registration_id,
            own_registration_id,
            removal,
            session_id,
            stream_id,
            channel,
            exclusive,
            removed: false,
            scratch: vec![0u8; 64],
        })
    }

    /// Claims a frame for a body of `length` bytes: write it in place through
    /// [`BufferClaim::body`], then [`BufferClaim::commit`], or [`BufferClaim::abort`].
    /// Nothing is allocated; the client's state and the limit are one acquire load
    /// each. The refusals are [`Offer`]'s; a claim after the client closed is
    /// [`Offer::Closed`] and `length` over [`Publication::max_payload_length`] is
    /// [`Offer::TooLong`], each before anything is reserved.
    pub fn try_claim(&mut self, length: usize) -> Result<BufferClaim<'_>, Offer> {
        if self.shared.closed().is_some() {
            return Err(Offer::Closed);
        }
        let limit = self.limit.load_acquire();
        let shared = &self.shared;
        self.appender
            .try_claim(length, limit)
            .map_err(|error| refusal(shared, error))
    }

    /// Copies `message` in, as one frame or as fragments of
    /// [`Publication::max_payload_length`] bytes committed in order, and returns the
    /// position after it. An offer after the client closed is [`Offer::Closed`] and a
    /// message over [`Publication::max_message_length`] is [`Offer::TooLong`], each
    /// before anything is reserved.
    pub fn offer(&mut self, message: &[u8]) -> Result<i64, Offer> {
        if self.shared.closed().is_some() {
            return Err(Offer::Closed);
        }
        let limit = self.limit.load_acquire();
        self.appender
            .offer(message, limit, 0)
            .map_err(|error| refusal(&self.shared, error))
    }

    /// The producer position: where the next frame goes.
    pub fn position(&self) -> Result<i64, ClientError> {
        Ok(self.appender.position()?)
    }

    /// The position up to which this publication may write, as the driver last set it:
    /// the slowest subscriber's position plus the publication window; 0 once the driver
    /// has ended the stream.
    pub fn limit(&self) -> i64 {
        // The limit first: the driver gives its counter to another publication only
        // after it has ended this one.
        let limit = self.limit.load_acquire();
        if self.log.has_ended() { 0 } else { limit }
    }

    /// Whether a subscriber has a position on this stream, as the driver last set it,
    /// and the client is open.
    pub fn is_connected(&self) -> bool {
        !self.is_closed() && self.log.is_connected()
    }

    /// The longest body one claim carries.
    pub fn max_payload_length(&self) -> usize {
        self.appender.max_payload_length()
    }

    /// The longest message one offer carries.
    pub fn max_message_length(&self) -> usize {
        self.appender.max_message_length()
    }

    /// The id under which the driver knows this publication: the log's name, and the
    /// first registration's id when the publication is shared, so that every publisher
    /// of it gives the same one.
    pub fn registration_id(&self) -> i64 {
        self.registration_id
    }

    /// This publication's identity on the stream.
    pub fn session_id(&self) -> i32 {
        self.session_id
    }

    /// The stream id.
    pub fn stream_id(&self) -> i32 {
        self.stream_id
    }

    /// The channel.
    pub fn channel(&self) -> &str {
        &self.channel
    }

    /// Whether this is an exclusive publication: one session, one publisher.
    pub fn is_exclusive(&self) -> bool {
        self.exclusive
    }

    /// Whether the client this publication belongs to is closed, so that every claim
    /// and offer from here is [`Offer::Closed`]. [`Publication::close`] consumes the
    /// handle, so a publication the caller still holds is closed only with its client.
    pub fn is_closed(&self) -> bool {
        self.shared.closed().is_some() || self.log.has_ended()
    }

    /// Sends `remove publication`: the driver closes the log when every registration
    /// of it is gone, lets subscribers drain it for the linger, and removes it. A
    /// driver that is gone cannot be told, and that is not an error here.
    pub fn close(mut self) -> Result<(), ClientError> {
        self.remove();
        Ok(())
    }

    fn remove(&mut self) {
        if self.removed {
            return;
        }
        self.removed = true;
        // Before the command: the driver that reads it finds no publisher here.
        self.appender.give_slot_back();
        // A client that is closed has nothing registered with the driver, which
        // removed this publication's registration with the client: a command from it
        // now would read to the driver as a new client's first (ADR 0179).
        if self.shared.closed().is_some() {
            self.removal.store(NOTHING_TO_REMOVE, Ordering::Release);
            return;
        }
        let command = Command::RemovePublication {
            client_id: self.client_id,
            correlation_id: self.producer.next_correlation_id(),
            // This handle's own, and not the publication's, which the driver knows as
            // another client's, or as another handle's of this one (`spec/client-protocol.md`,
            // "Commands", remove publication).
            registration_id: self.own_registration_id,
        };
        let sent = command.write(&mut self.scratch).is_ok_and(|length| {
            self.shared
                .write(
                    &mut self.producer,
                    command.command_type() as i32,
                    &self.scratch[..length],
                )
                .is_ok()
        });
        // A full ring takes no command, and nobody is left to send it again but the
        // conductor: until the driver has it, the stream does not end.
        let removal = if sent {
            NOTHING_TO_REMOVE
        } else {
            REMOVAL_NOT_SENT
        };
        self.removal.store(removal, Ordering::Release);
    }
}

impl Drop for Publication {
    fn drop(&mut self) {
        self.remove();
    }
}

impl fmt::Debug for Publication {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Publication")
            .field("registration_id", &self.registration_id)
            .field("session_id", &self.session_id)
            .field("stream_id", &self.stream_id)
            .field("channel", &self.channel)
            .field("exclusive", &self.exclusive)
            .field("closed", &self.is_closed())
            .finish()
    }
}
