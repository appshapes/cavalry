//! A replay the driver plays for a client: `start replay` and `stop replay` of
//! `spec/client-protocol.md` (ADR 0030). The replay belongs to the driver, not to the
//! client that started it: any client may stop it, and dropping a [`Replay`] stops
//! nothing. The handle reads the replay's position from the counters file, as `cavalry
//! doctor` does, and learns how the replay ended from the `replay stopped` event the
//! client's conductor keeps for it. The driver frees an ended replay's counter, and the
//! record is another counter's a second later. Until the conductor has read the event,
//! the handle tells that the record is no longer its replay's from the record's key,
//! which holds the replay session id, and returns what it last read from its own.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, Ordering};

use cavalry_proto::client_protocol::ReplayStopReason;
use cavalry_shm::counters::generated::REPLAY_POSITION;
use cavalry_shm::counters::{CounterValue, CountersReader};

use crate::recording::is_keyed_by;
use crate::{Cavalry, ClientError};

/// How a replay ended, as `replay stopped` said it: shared between the conductor, which
/// stores it once, and the handle, which reads it. A position of −1 means not ended.
/// The conductor marks it refused instead when its registry could not admit the
/// registration ([`crate::conductor::ReplayRegistry`]), which `start_replay` reads
/// before it hands the handle over.
pub(crate) struct ReplayEnd {
    position: AtomicI64,
    reason: AtomicI32,
    refused: AtomicBool,
}

impl ReplayEnd {
    pub(crate) fn new() -> Self {
        Self {
            position: AtomicI64::new(-1),
            reason: AtomicI32::new(-1),
            refused: AtomicBool::new(false),
        }
    }

    /// The conductor's store, once, from the event: the reason first, then the
    /// position with a release store, which the handle's acquire load orders after.
    pub(crate) fn set(&self, position: i64, reason: i32) {
        self.reason.store(reason, Ordering::Relaxed);
        self.position.store(position, Ordering::Release);
    }

    /// Whether the end has been stored: the registry forgets the registration then.
    pub(crate) fn is_set(&self) -> bool {
        self.position.load(Ordering::Acquire) >= 0
    }

    /// The conductor's mark that its registry was full and the registration dropped:
    /// nobody will store this end.
    pub(crate) fn refuse(&self) {
        self.refused.store(true, Ordering::Release);
    }

    /// Whether the registration was refused.
    pub(crate) fn refused(&self) -> bool {
        self.refused.load(Ordering::Acquire)
    }

    fn get(&self) -> Option<(i64, i32)> {
        let position = self.position.load(Ordering::Acquire);
        if position < 0 {
            return None;
        }
        Some((position, self.reason.load(Ordering::Relaxed)))
    }
}

/// A replay the driver started: its replay session id, the recording played, where it
/// started, the session and stream of its publication, and its position as the
/// replayer stores it (`spec/client-protocol.md`, "Events", `replay ready`). The
/// replay's frames are read through a [`crate::Subscription`] on the replay stream,
/// which sees the replay's publication as an image whose positions are the recording's:
/// the image with [`session_id`](Replay::session_id), and
/// [`crate::Image::positions`] names each frame's position in the recording from its
/// header. The client follows the end of every replay it started while the handle
/// lives, as many as the driver allows at once: [`Cavalry::start_replay`] says what
/// happens past that.
pub struct Replay {
    replay_session_id: i64,
    recording_id: i64,
    start_position: i64,
    session_id: i32,
    stream_id: i32,
    channel: String,
    counters: Arc<CountersReader>,
    /// The value slot of the replay's `replay.position` record; `None` for a handle made
    /// after the replay ended and its record was freed, which reads no counter.
    position: Option<CounterValue>,
    /// The highest value read from the record while its key named this replay, and the
    /// start position before the first: what a read returns when the record is no longer
    /// the replay's and the end has not arrived. Written by any thread that reads, with
    /// `fetch_max`, since two readers may finish out of order.
    last: AtomicI64,
    end: Arc<ReplayEnd>,
}

impl Replay {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        replay_session_id: i64,
        recording_id: i64,
        start_position: i64,
        session_id: i32,
        stream_id: i32,
        channel: String,
        counters: &Arc<CountersReader>,
        position: Option<CounterValue>,
        end: Arc<ReplayEnd>,
    ) -> Self {
        Self {
            replay_session_id,
            recording_id,
            start_position,
            session_id,
            stream_id,
            channel,
            counters: Arc::clone(counters),
            position,
            last: AtomicI64::new(start_position),
            end,
        }
    }

    /// The replay session id: the `start replay` command's correlation id, which names
    /// the replay's log and which `stop replay` names.
    pub fn replay_session_id(&self) -> i64 {
        self.replay_session_id
    }

    /// The recording being played.
    pub fn recording_id(&self) -> i64 {
        self.recording_id
    }

    /// Where the replay started: the recording's start position when the command asked
    /// for −1, else the position asked for.
    pub fn start_position(&self) -> i64 {
        self.start_position
    }

    /// The replay publication's session id, which the subscription's image carries.
    pub fn session_id(&self) -> i32 {
        self.session_id
    }

    /// The replay stream id.
    pub fn stream_id(&self) -> i32 {
        self.stream_id
    }

    /// The replay publication's channel as `start_replay` was given it: `cavalry:ipc`,
    /// or a `cavalry:udp` channel whose endpoint the driver's sender plays the
    /// recording to (ADR 0043).
    pub fn channel(&self) -> &str {
        &self.channel
    }

    /// How far the replayer has written the recording into the replay's log: the
    /// `replay.position` counter, read with an acquire load, while the replay lives, and
    /// the end position once [`ended`](Replay::ended) says it ended.
    ///
    /// Between the two, when the replay has ended and its `replay stopped` is still on its
    /// way, it is the highest position this handle has returned, or the start position
    /// when it has read none: at or below the end, and never the value of another counter.
    /// The driver frees the counter when the replay ends and may give its record to
    /// another, so each read checks after the load that the record is still this replay's.
    /// A client whose conductor is held up can be told this older position for as long as
    /// that lasts.
    ///
    /// It moves no faster than the slowest subscriber's position plus the publication
    /// window, and not at all with no subscriber. The check reads the counter's record,
    /// so ask once in a while and not for each message.
    pub fn position(&self) -> i64 {
        if let Some((end, _)) = self.ended() {
            return end;
        }
        if let Some(value) = &self.position {
            let live = value.load_acquire();
            if is_keyed_by(
                &self.counters,
                value.id(),
                REPLAY_POSITION,
                self.replay_session_id,
            ) {
                return self.last.fetch_max(live, Ordering::Relaxed).max(live);
            }
        }
        // The end may have arrived since it was first looked at.
        self.ended()
            .map_or_else(|| self.last.load(Ordering::Relaxed), |(end, _)| end)
    }

    /// How the replay ended, once `replay stopped` has arrived: the position after the
    /// last frame written, where the subscription's image ends, and the reason;
    /// `None` while the replay lives. The frames up to the position may still be
    /// unread: poll the subscription until its image's position reaches it.
    ///
    /// Keep the image's position from each poll, and compare that with the end. The
    /// driver withdraws a replay's image once every subscriber has read it to the
    /// end of stream, and `replay stopped` can reach this client after that. A
    /// reader that has read every frame may therefore see `Some` here when the
    /// subscription no longer holds the image, and one that waits to see both at
    /// once waits for ever.
    ///
    /// The other order happens too: `Some` here before the replay's image has joined
    /// the subscription. The driver announces the image before the replay can end, and
    /// this client's conductor queues it for the subscription and then stores the end,
    /// but the image joins only at the subscription's next poll. So read this first and
    /// poll after it: an image still not held after that poll came and went, or never
    /// came. Read the other way round, an end stored between the poll and the read is
    /// taken for an image that went, with nothing read ([`CommittedLog`] keeps this
    /// order).
    ///
    /// [`CommittedLog`]: crate::CommittedLog
    pub fn ended(&self) -> Option<(i64, Option<ReplayStopReason>)> {
        self.end
            .get()
            .map(|(position, reason)| (position, ReplayStopReason::from_code(reason)))
    }

    /// Stops this replay through `client`, which need not be the client that started
    /// it: [`Cavalry::stop_replay`] with [`replay_session_id`], and the same answers.
    ///
    /// [`replay_session_id`]: Replay::replay_session_id
    pub fn stop(&self, client: &mut Cavalry) -> Result<(), ClientError> {
        client.stop_replay(self.replay_session_id)
    }
}

impl std::fmt::Debug for Replay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Replay")
            .field("replay_session_id", &self.replay_session_id)
            .field("recording_id", &self.recording_id)
            .field("start_position", &self.start_position)
            .field("session_id", &self.session_id)
            .field("stream_id", &self.stream_id)
            .field("position", &self.position())
            .field("ended", &self.ended())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cavalry_shm::counters::CountersFile;
    use cavalry_shm::counters::generated::PUBLICATION_POSITION;

    /// The driver frees `replay.position` when the replay ends, and gives the record to
    /// another counter after the counter reuse timeout (`spec/counters-file.md`, "Metadata
    /// record"). The handle learns of the end from `replay stopped`, which its client's
    /// conductor reads: one that is held up for longer than that timeout has not read it
    /// yet. The position asked for in between is never another counter's value (work item
    /// 920). The record is given away here as the driver does it, with no time between, so
    /// that nothing hangs on a thread that is late.
    #[test]
    fn a_position_is_never_that_of_a_counter_the_replays_record_was_given_to() {
        let dir = std::env::temp_dir().join(format!("cavalry-replay-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a directory");
        let mut driver = CountersFile::create(&dir, 1024).expect("the counters file");
        let counters = Arc::new(CountersReader::open(&dir).expect("opens"));

        let position = driver
            .allocate(REPLAY_POSITION, &7i64.to_le_bytes(), "replay.position 7 0")
            .expect("the replay's counter");
        let record = position.id();
        position.set(640);
        let end = Arc::new(ReplayEnd::new());
        let replay = Replay::new(
            7,
            0,
            0,
            1,
            2,
            "cavalry:ipc".to_string(),
            &counters,
            Some(counters.value(record).expect("the value")),
            Arc::clone(&end),
        );
        // The control: the replay lives, and its handle follows it.
        assert_eq!((replay.position(), replay.ended()), (640, None));

        // The replay ends at 1,280. The driver frees its record, a reuse deadline that has
        // passed stands for the second a held-up conductor lets go by, and the next counter
        // allocated takes the record.
        position.set(1280);
        driver.free(record, i64::MIN).expect("freed");
        assert_eq!(
            replay.position(),
            640,
            "a freed record says nothing, so the handle says what it last read"
        );
        let other = driver
            .allocate(PUBLICATION_POSITION, &[1; 16], "publication.position 9 9 9")
            .expect("another counter");
        assert_eq!(
            other.id(),
            record,
            "the record was given to the next counter"
        );
        other.set(999_936);

        let between = replay.position();
        // `replay stopped` is read at last, and says the end.
        end.set(1280, 0);
        assert_eq!(replay.position(), 1280);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            between, 640,
            "the position last read from the replay's own record, and not {between}, the \
             position of the counter that has the record now"
        );
    }
}
