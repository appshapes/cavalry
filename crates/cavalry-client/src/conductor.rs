//! The client conductor: the thread [`crate::Cavalry::connect`] starts, which keeps the
//! client alive and reads what the driver says (ADR 0021; `spec/client-protocol.md`,
//! "Liveness and timeouts"). Every 500 ms with nothing else sent it writes `client
//! keepalive`; on every cycle it loads the consumer heartbeat, which closes the client
//! on `driver-closed`, or on `driver-timeout` once the heartbeat has not changed for the
//! driver timeout (ADR 0226), and receives every event, which closes the
//! client on its own `client timeout`, on an event that fails a decoding check, or on
//! a lap of the broadcast buffer. A ring or a buffer that fails a check of its page
//! closes the client too. What it shares with the user's thread is in [`Shared`].
//! It idles with a backoff, so a quiet client costs a parked thread.
//! On macOS the client has a second thread, its watch, and each of the two ends a park
//! of the other that outlived its timeout (ADR 0177; `watch.rs`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, AtomicI64, AtomicU64, Ordering};
use std::time::Duration;

use cavalry_proto::client_protocol::{Command, Event};
use cavalry_shm::broadcast::{BroadcastError, Receiver};
use cavalry_shm::command_ring::layout::DRIVER_CLOSED;
use cavalry_shm::command_ring::{CommandRing, CommandRingError, Producer};
use cavalry_shm::counters::CounterId;
use cavalry_shm::counters::CountersWriter;
use cavalry_shm::counters::generated::{
    CLIENT_CONDUCTOR_PARKS_OVERDUE, CLIENT_REJECTED_FRAMES, SUBSCRIPTION_POSITION,
};

use crate::owned::Owned as Counter;
use cavalry_shm::log::{LogBuffers, LogDirectory, LogError};
use cavalry_shm::spsc;

use crate::error::Closed;
use crate::publication::{NOTHING_TO_REMOVE, PublicationRegistration};
use crate::recording::RecordingStop;
use crate::replay::ReplayEnd;
use crate::response::Response;
use crate::subscription::{ADD_GAVE_UP, ImageEvent, NOT_REMOVED, REMOVAL_NOT_SENT, Registration};
use crate::watch::{Pair, WakeDue};

/// How often a client sends `client keepalive` when it has sent nothing else
/// (`spec/client-protocol.md`, "Liveness and timeouts").
pub(crate) const KEEPALIVE_INTERVAL: Duration = Duration::from_millis(500);

/// A consumer heartbeat that has not changed for this long is `driver-timeout`; to
/// `connect`, which looks once, one that is older than this.
pub(crate) const DRIVER_TIMEOUT: Duration = Duration::from_secs(10);

/// How often the driver stores its heartbeat, and the most that one look of the
/// conductor adds to the time a heartbeat has stood ([`Shared::looked`]).
pub(crate) const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(1);

/// An add or remove command unanswered for this long is lost.
pub(crate) const RESPONSE_TIMEOUT: Duration = Duration::from_secs(10);

/// No command is waiting for an answer: correlation ids are 0 and up.
pub(crate) const NO_PENDING: i64 = -1;

/// How many answers the response queue holds: one command is in flight per client, and
/// the rest is room for an answer that arrives after its caller gave up.
pub(crate) const RESPONSE_QUEUE: usize = 4;

/// The driver's bound on publications: every registration of every client together, shared
/// or not (`spec/client-protocol.md`, "Sizes"). An `add publication` past it the driver
/// refuses with error code 10, and the client keeps nothing of it.
///
/// It is also how many registrations a client keeps for the commands that name one,
/// `Cavalry::publications`. Each add first forgets those whose handle has gone. Each
/// handle that is left has a registration that the driver counts, so the list is not
/// full when the driver has room for one more. But the driver ends a publication whose
/// log is damaged and forgets its registrations, while its handles may stay. For a
/// client that holds such handles the list can be full: the add then forgets the oldest,
/// and the publication is added all the same. What is lost is the way from a publication's
/// id to that handle's own registration: a destination added by that id is then refused
/// with code 3, unless the id is the registration's own.
pub(crate) const MAX_PUBLICATIONS: usize = 1024;

/// The driver's bound on subscriptions, those of every client together
/// (`spec/client-protocol.md`, "Sizes"): an `add subscription` past it the driver
/// refuses with error code 10. The conductor's registry holds one more,
/// [`SUBSCRIPTION_REGISTRY`], which says why that is enough.
pub(crate) const MAX_SUBSCRIPTIONS: usize = 1024;

/// How many registrations the conductor's subscriptions registry holds: the driver's
/// bound, [`MAX_SUBSCRIPTIONS`], and one for the `add subscription` in flight.
///
/// The registry keeps a removed subscription's registration until the conductor has
/// read the driver's answer to its `remove subscription` ([`Registry::removed`]; ADR
/// 0179). So a removal on its way takes a place beside the live subscriptions: a
/// client at the bound that removes one subscription and adds another at once has
/// both in the registry when the conductor admits the add, which it does before it
/// reads the removal's answer. The bound holds them all the same.
///
/// `add_subscription` takes the client by `&mut` and waits for its answer, so one add
/// is under way at a time. Take the last `add subscription` whose answer the
/// conductor read before it admits a registration; before the first there is none,
/// and none of the three below either. Once [`Registry::admit`] has swept, every other
/// registration the registry holds is one of three:
///
/// - Live: its add was answered `subscription ready` no later than that answer, and
///   it has sent no removal. The driver held it when it sent that answer.
/// - With its removal unsent, as when the ring was full: the same, and the driver
///   holds it until the conductor has sent the removal.
/// - With its removal on its way. The driver answers `remove subscription` as it reads
///   it, and the conductor reads the broadcast buffer in order and forgets the
///   registration at that answer. So the driver read this removal after it sent that
///   add's answer, and held the subscription when it sent it.
///
/// A registration of an add that the driver refused is forgotten at that answer. One
/// whose add gave up waiting ([`ADD_GAVE_UP`]) stays until the driver has answered, and
/// is one of the three from then on. Until then it takes a place, one for each response
/// timeout that passed while the driver answered nothing, and one whose command the
/// driver unblocked is never answered. So every other registration but the one admitted
/// is of a subscription the driver held at the one moment it sent that answer, and the
/// driver holds [`MAX_SUBSCRIPTIONS`] at most, of every client together. Against a driver
/// that keeps its bound the registry is never full after its sweep but for those, and
/// where it is full it refuses.
pub(crate) const SUBSCRIPTION_REGISTRY: usize = MAX_SUBSCRIPTIONS + 1;

/// How many registrations the conductor's publications registry holds: the
/// registrations of publications the driver holds for all its clients
/// (`spec/client-protocol.md`, "Sizes"), and one for the add in flight. Full even so,
/// which takes adds that gave up while the driver read nothing, a registration is
/// dropped: its handle still sends its own remove, and what is lost is the conductor's
/// second try.
pub(crate) const PUBLICATION_REGISTRY: usize = MAX_PUBLICATIONS + 1;

/// How many registrations may wait for the conductor between two of its cycles.
pub(crate) const REGISTRATION_QUEUE: usize = 64;

/// How many replays one client follows for their `replay stopped` at once: the
/// driver's own bound on replays, starting or live (`spec/client-protocol.md`, "Sizes";
/// ADR 0030), the one definition of which is `cavalry_proto`'s (ADR 0036).
/// [`ReplayRegistry`] forgets a replay once its end is stored or its handle
/// is gone, so what it holds is bounded by what the driver holds, and its capacity is
/// one more than this for the command in flight. Full even so, a registration is
/// refused, never dropped in silence: `start_replay` stops the replay and returns
/// [`crate::ClientError::ReplaysFull`].
pub(crate) const MAX_REPLAYS: usize = cavalry_proto::client_protocol::MAX_REPLAYS;

/// How many replay registrations may wait for the conductor between two of its cycles.
/// One command is in flight per client, so one waits at most; the rest is room.
pub(crate) const REPLAY_QUEUE: usize = 16;

/// What `start replay` registers with the conductor before it sends the command: where
/// the conductor stores the replay's `replay stopped` when it arrives. The conductor
/// forgets a registration once the end is stored or the handle is gone.
pub(crate) struct ReplayRegistration {
    pub(crate) replay_session_id: i64,
    pub(crate) end: Arc<ReplayEnd>,
}

/// How many recordings the driver holds, starting or live
/// (`spec/client-protocol.md`, "Sizes"), and so how many this client can have started
/// that have not stopped. The registry of the stops this client follows is one more
/// than this, for the command in flight, as [`MAX_REPLAYS`] is for replays.
pub(crate) const MAX_RECORDINGS: usize = cavalry_proto::client_protocol::MAX_RECORDINGS;

/// How many recording registrations may wait for the conductor between two of its
/// cycles. One command is in flight per client, so one waits at most; the rest is room.
pub(crate) const RECORDING_QUEUE: usize = 16;

/// What `start recording` registers with the conductor before it sends the command:
/// where the conductor stores the recording's `recording stopped` when it arrives. The
/// conductor learns the recording id from `recording ready`, and forgets a registration
/// once the stop is stored or the handle is gone.
pub(crate) struct RecordingRegistration {
    pub(crate) correlation_id: i64,
    pub(crate) stop: Arc<RecordingStop>,
    /// Where the conductor puts the command's second answer when the driver arms the
    /// recording instead of starting it (`spec/client-protocol.md`, "Commands", start
    /// recording): the queue of one an [`ArmedRecording`](crate::ArmedRecording)
    /// polls. `None` for `start_recording`, which holds no armed recording.
    pub(crate) armed: Option<spsc::Producer<Response>>,
}

/// How many registrations the conductor's recordings registry holds: the recordings
/// the driver holds, starting or live, the recordings it holds armed, at most one for
/// each stream and endpoint a live subscription holds and so at most its subscriptions
/// registry, and one for the command in flight.
pub(crate) const RECORDING_REGISTRY: usize = MAX_RECORDINGS + MAX_SUBSCRIPTIONS + 1;

/// The scratch buffer every command is encoded into: the longest command is a channel
/// of 4096 bytes and its header, and the ring's own limit is far above.
pub(crate) const COMMAND_SCRATCH: usize = 4096 + 64;

/// What the two threads share. The state is 0 while the client is open and a
/// [`Closed`] code after; the first thread to close wins, by compare-and-swap.
pub(crate) struct Shared {
    /// Loaded by every claim and offer before the limit, so in a slot of its own,
    /// apart from `last_sent`, which the conductor stores at each keepalive.
    state: StateSlot,
    /// The client's nano clock when a command was last sent by either thread.
    last_sent: AtomicI64,
    /// The correlation id of the command the user's thread waits on, or [`NO_PENDING`].
    /// Stored before the command is written and loaded after its answer is read, so the
    /// ring and the broadcast buffer order the two: see [`Conductor::events`].
    pending: AtomicI64,
    /// The consumer heartbeat the conductor saw at its last look, and for how long it
    /// has seen that value, in nanoseconds of its nano clock. The conductor alone
    /// stores the two ([`Shared::looked`]); a command of either thread loads them
    /// ([`Shared::write`]).
    heartbeat: AtomicI64,
    heartbeat_stood: AtomicI64,
    /// The reads of this client's subscriptions that failed (ADR 0232), which the
    /// conductor publishes in a counter of the client's own.
    rejected_frames: AtomicU64,
    /// The client's lock, where it could take one. Everything of the client that can
    /// store into a counter holds this state, so the lock is let go when the last of
    /// them is dropped (`spec/client-protocol.md`, "The records a client writes").
    lock: Option<crate::owned::ClientLock>,
}

/// The client's state word in a 128-byte slot of its own: a publisher loads it on
/// every claim and offer in its hot loop, and a store to a word beside it would make
/// that load fetch the line back from the storing core (ADR 0011;
/// `.claude/rules/data-plane.md`).
#[repr(C, align(128))]
struct StateSlot(AtomicI32);

impl Shared {
    /// `now` is the client's nano clock. `heartbeat` is the consumer heartbeat as the
    /// client found it when it opened the ring, and `age` how old it was then, so that
    /// a driver that stopped just before the client came is not given the driver
    /// timeout anew.
    pub(crate) fn new(
        now: i64,
        heartbeat: i64,
        age: i64,
        lock: Option<crate::owned::ClientLock>,
    ) -> Self {
        Self {
            state: StateSlot(AtomicI32::new(0)),
            last_sent: AtomicI64::new(now),
            pending: AtomicI64::new(NO_PENDING),
            heartbeat: AtomicI64::new(heartbeat),
            heartbeat_stood: AtomicI64::new(age.max(0)),
            rejected_frames: AtomicU64::new(0),
            lock,
        }
    }

    /// The conductor's look at the consumer heartbeat, `elapsed` nanoseconds of its nano
    /// clock after the look before: for how long it has now seen this value, 0 for a
    /// value it did not see last time. A running driver stores a new value every
    /// [`HEARTBEAT_INTERVAL`], so one that stands is a driver that stopped, whatever
    /// either process's wall clock says (ADR 0226).
    ///
    /// One look adds [`HEARTBEAT_INTERVAL`] at most. A process that was frozen together
    /// with its driver finds the old value at its first look, and a long time on its
    /// clock in which nobody could have stored another.
    fn looked(&self, heartbeat: i64, elapsed: i64) -> i64 {
        if heartbeat != self.heartbeat.load(Ordering::Relaxed) {
            // In this order, and the value with release: a thread that loads the new
            // value with acquire does not pair it with the time the old one stood.
            self.heartbeat_stood.store(0, Ordering::Relaxed);
            self.heartbeat.store(heartbeat, Ordering::Release);
            return 0;
        }
        let stood = self
            .heartbeat_stood
            .load(Ordering::Relaxed)
            .saturating_add(elapsed.clamp(0, nanos(HEARTBEAT_INTERVAL)));
        self.heartbeat_stood.store(stood, Ordering::Relaxed);
        stood
    }

    /// The clock reading at which `heartbeat` is as old as the conductor has seen it
    /// stand: what a claim on the ring takes the heartbeat's age from. A value the
    /// conductor has not seen yet was stored since its last look, and has no age.
    fn clock_at(&self, heartbeat: i64) -> i64 {
        if heartbeat == self.heartbeat.load(Ordering::Acquire) {
            heartbeat.saturating_add(self.heartbeat_stood.load(Ordering::Relaxed))
        } else {
            heartbeat
        }
    }

    /// Writes one command on the ring. Every command of an open client goes through
    /// here, so that the ring's check of the driver says what the conductor's says: a
    /// command that is refused while the client stays open would be lost where its
    /// caller cannot report it, as a handle that is dropped cannot, and a publication
    /// would then never end for its subscribers (ADR 0226).
    pub(crate) fn write(
        &self,
        producer: &mut Producer,
        type_id: i32,
        message: &[u8],
    ) -> Result<(), CommandRingError> {
        let heartbeat = producer.consumer_heartbeat();
        match producer.write(type_id, message, self.clock_at(heartbeat)) {
            // The claim loads the heartbeat again. Where the driver stored another
            // between the two loads, after its host's clock was set back, the age is of
            // two values and means nothing. Nothing was written: once more.
            Err(CommandRingError::DriverTimeout { .. })
                if producer.consumer_heartbeat() != heartbeat =>
            {
                let heartbeat = producer.consumer_heartbeat();
                producer.write(type_id, message, self.clock_at(heartbeat))
            }
            written => written,
        }
    }

    /// Counts one read that failed, from the thread that polls: on the path of a fault
    /// alone, and never on a message's.
    pub(crate) fn count_rejected_frame(&self) {
        self.rejected_frames.fetch_add(1, Ordering::Release);
    }

    /// The user's thread names the command it waits on before it sends it, and clears
    /// it after the answer or the timeout.
    pub(crate) fn set_pending(&self, correlation_id: i64) {
        self.pending.store(correlation_id, Ordering::Release);
    }

    fn pending(&self) -> i64 {
        self.pending.load(Ordering::Acquire)
    }

    /// Whether every file of the driver directory this client opened by its name
    /// before this call is of the driver it attached to: its lock file is still found
    /// through its handle on `clients/` ([`crate::by_name`]; ADR 0186). When it is not,
    /// or the look fails, the client is closed with `client-timeout`, and the error is
    /// the client's reason to be closed. A state with no lock, which only a test makes,
    /// passes.
    pub(crate) fn attached(&self) -> Result<(), Closed> {
        let Some(lock) = &self.lock else {
            return Ok(());
        };
        if matches!(lock.attached(), Ok(true)) {
            return Ok(());
        }
        self.close(Closed::ClientTimeout);
        Err(self.closed().unwrap_or(Closed::ClientTimeout))
    }

    /// Why the client is closed, or `None` while it is open.
    pub(crate) fn closed(&self) -> Option<Closed> {
        Closed::from_code(self.state.0.load(Ordering::Acquire))
    }

    /// Closes with `reason` unless already closed; returns whether this call closed it.
    pub(crate) fn close(&self, reason: Closed) -> bool {
        self.state
            .0
            .compare_exchange(0, reason.code(), Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    pub(crate) fn sent(&self, now: i64) {
        self.last_sent.store(now, Ordering::Release);
    }

    fn last_sent(&self) -> i64 {
        self.last_sent.load(Ordering::Acquire)
    }
}

// The client's two clocks (`spec/client-protocol.md`, "Liveness and timeouts"; ADRs
// 0109 and 0226). The epoch clock is for `connect` alone, which looks at the consumer
// heartbeat once and can only ask how old it is. The nano clock is for everything an
// open client measures, which a step of the host's clock must not move.
pub(crate) use cavalry_shm::clock::{epoch_time, nano_time};

pub(crate) const fn nanos(duration: Duration) -> i64 {
    let nanos = duration.as_nanos();
    if nanos > i64::MAX as u128 {
        i64::MAX
    } else {
        nanos as i64
    }
}

/// The conductor's backoff: spins, then yields, then parks from a microsecond to a
/// millisecond.
///
/// The park is [`std::thread::park_timeout`], not a sleep, so that the client's close
/// can end it: an unpark of the conductor's thread makes the park return at once. The
/// close stores its reason and then unparks, and does not depend on the park's own
/// timeout, which is not sure on every machine: on one Mac a wait of 1 ms in about 40
/// million did not return until its thread was woken (ADR 0171).
struct Backoff {
    spins: u32,
    yields: u32,
    park: Duration,
}

impl Backoff {
    const fn new() -> Self {
        Self {
            spins: 0,
            yields: 0,
            park: Duration::from_micros(1),
        }
    }

    /// `due` is where the conductor says when its park is to end, for the client's
    /// watch (ADR 0177): two stores and a read of the clock around the park, and none
    /// for a client that has no watch.
    fn idle(&mut self, due: Option<&WakeDue>) {
        if self.spins < 10 {
            self.spins += 1;
            std::hint::spin_loop();
        } else if self.yields < 20 {
            self.yields += 1;
            std::thread::yield_now();
        } else {
            #[cfg(test)]
            let park = {
                let held = PARK_FOR_TEST.get();
                if PARK_FOR_TEST_ONCE.get() {
                    PARK_FOR_TEST.set(None);
                }
                held.unwrap_or(self.park)
            };
            #[cfg(not(test))]
            let park = self.park;
            match due {
                Some(due) => {
                    // What was asked, not what a test makes of it: the watch ends a
                    // park that outlived the timeout it was given.
                    due.parking(nano_time(), self.park);
                    std::thread::park_timeout(park);
                    due.woke();
                }
                None => std::thread::park_timeout(park),
            }
            self.park = (self.park * 2).min(Duration::from_millis(1));
        }
    }

    const fn reset(&mut self) {
        self.spins = 0;
        self.yields = 0;
        self.park = Duration::from_micros(1);
    }
}

#[cfg(test)]
thread_local! {
    /// For a test: how long this thread's backoff parks, in place of at most 1 ms. A
    /// client takes the value of the thread that connects it for its conductor's
    /// thread. An hour stands for the park whose timeout never comes, so that a test
    /// passes only when something unparks the conductor.
    pub(crate) static PARK_FOR_TEST: std::cell::Cell<Option<Duration>> =
        const { std::cell::Cell::new(None) };
    /// For a test: [`PARK_FOR_TEST`] is for the conductor's next park alone, so that it
    /// parks as it should once that park has been ended.
    pub(crate) static PARK_FOR_TEST_ONCE: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
    /// For a test: whether a client that this thread connects has a watch, in place of
    /// what its system gives, and with it how long the watch's first park lasts in
    /// place of a period. `Some(None)` is no watch; `Some(Some(None))` a watch;
    /// `Some(Some(Some(hour)))` a watch whose first park is held.
    pub(crate) static WATCH_FOR_TEST: std::cell::Cell<Option<Option<Option<Duration>>>> =
        const { std::cell::Cell::new(None) };
    /// For a test: a flag that holds the conductor of a client this thread connects.
    /// While it is set the conductor does nothing at the top of its pass, as a thread
    /// that its system does not run does nothing, and the application's thread goes
    /// on. A client takes the flag of the thread that connects it for its conductor's
    /// thread.
    pub(crate) static HOLD_FOR_TEST: std::cell::RefCell<Option<std::sync::Arc<std::sync::atomic::AtomicBool>>> =
        const { std::cell::RefCell::new(None) };
}

/// A count that the conductor publishes in a counter of the client's own, which it adds
/// itself with `add counter`, as any client adds one (ADR 0062), the first time the
/// count is above 0: the overdue parks (ADR 0177) and the reads that failed (ADR 0232).
struct Own {
    /// The counter, by its definition in `counters.toml`.
    id: CounterId,
    /// Its name there, which begins its label.
    name: &'static str,
    published: Published,
}

/// How far a count of [`Own`] is published.
enum Published {
    /// Nothing was counted yet: the client has no counter for it.
    None,
    /// `add counter` was sent with this correlation id, and its answer has not come.
    Asked(i64),
    /// The counter, and the count last stored in it.
    Counter(Counter, u64),
    /// The driver refused the counter, most likely for want of a record, or named a
    /// record this client cannot write: the count stays in the process, and the
    /// conductor does not ask again. A record the driver gave and this client could
    /// not open stays the client's until its close, as every counter of a client does.
    Refused,
}

impl Own {
    fn new(id: CounterId, name: &'static str) -> Self {
        Self {
            id,
            name,
            published: Published::None,
        }
    }
}

/// The conductor's state: its own producer on the ring, the one receiver on the
/// broadcast buffer, and what it shares with the user's thread.
pub(crate) struct Conductor {
    dir: PathBuf,
    ring: CommandRing,
    producer: Producer,
    receiver: Receiver,
    counters: CountersWriter,
    shared: Arc<Shared>,
    responses: spsc::Producer<Response>,
    registrations: spsc::Consumer<Registration>,
    registry: Registry,
    publication_registrations: spsc::Consumer<PublicationRegistration>,
    publications: PublicationRegistry,
    replay_registrations: spsc::Consumer<ReplayRegistration>,
    replays: ReplayRegistry,
    recording_registrations: spsc::Consumer<RecordingRegistration>,
    recordings: RecordingRegistry,
    client_id: i64,
    scratch: Vec<u8>,
    /// What this conductor shares with the client's watch, where the client has one.
    pair: Option<Arc<Pair>>,
    /// The count of overdue parks as published.
    overdue: Own,
    /// The count of reads that failed as published.
    rejected: Own,
    /// The client's nano clock at the last look at the consumer heartbeat.
    last_look: i64,
}

/// Takes the driver's answer to the conductor's own `add counter`, when the event is
/// that answer: the counter, in which the count is stored at the next pass, or a
/// refusal, after which the count stays in the process. Every other event is left as
/// it is, and is decoded here only while that answer is awaited.
fn own_answer(
    own: &mut Own,
    counters: &CountersWriter,
    shared: &Arc<Shared>,
    type_id: i32,
    message: &[u8],
) {
    let Published::Asked(asked) = own.published else {
        return;
    };
    match Event::parse(type_id, message) {
        Ok(Event::CounterReady {
            correlation_id,
            counter_id,
        }) if correlation_id == asked => {
            own.published = match u32::try_from(counter_id)
                .ok()
                .and_then(|id| counters.counter(id).ok())
            {
                Some(counter) => Published::Counter(Counter::new(counter, Arc::clone(shared)), 0),
                None => Published::Refused,
            };
        }
        Ok(Event::Error {
            offending_correlation_id,
            ..
        }) if offending_correlation_id == asked => {
            own.published = Published::Refused;
        }
        _ => {}
    }
}

impl Conductor {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        dir: PathBuf,
        ring: CommandRing,
        producer: Producer,
        receiver: Receiver,
        counters: CountersWriter,
        shared: Arc<Shared>,
        responses: spsc::Producer<Response>,
        registrations: spsc::Consumer<Registration>,
        publication_registrations: spsc::Consumer<PublicationRegistration>,
        replay_registrations: spsc::Consumer<ReplayRegistration>,
        recording_registrations: spsc::Consumer<RecordingRegistration>,
        client_id: i64,
    ) -> Self {
        Self {
            dir,
            ring,
            producer,
            receiver,
            counters,
            shared,
            responses,
            registrations,
            registry: Registry::new(),
            publication_registrations,
            publications: PublicationRegistry::with_capacity(PUBLICATION_REGISTRY),
            replay_registrations,
            replays: ReplayRegistry::with_capacity(MAX_REPLAYS + 1),
            recording_registrations,
            recordings: RecordingRegistry::with_capacity(RECORDING_REGISTRY),
            client_id,
            scratch: vec![0u8; COMMAND_SCRATCH],
            pair: None,
            overdue: Own::new(
                CLIENT_CONDUCTOR_PARKS_OVERDUE,
                "client.conductor_parks_overdue",
            ),
            rejected: Own::new(CLIENT_REJECTED_FRAMES, "client.rejected_frames"),
            last_look: nano_time(),
        }
    }

    /// Gives the conductor the client's watch.
    pub(crate) fn watched(mut self, pair: Option<Arc<Pair>>) -> Self {
        self.pair = pair;
        self
    }

    /// The loop: until the client is closed by either thread.
    pub(crate) fn run(mut self) {
        let mut backoff = Backoff::new();
        let pair = self.pair.clone();
        if let Some(pair) = &pair {
            let _ = pair.conductor_thread.set(std::thread::current());
        }
        // The due time of the watch's park last counted (ADR 0177).
        let mut counted = 0;
        #[cfg(test)]
        let hold = HOLD_FOR_TEST.with_borrow(Clone::clone);
        while self.shared.closed().is_none() {
            #[cfg(test)]
            if let Some(hold) = &hold {
                while hold.load(std::sync::atomic::Ordering::Acquire)
                    && self.shared.closed().is_none()
                {
                    std::thread::park_timeout(Duration::from_millis(1));
                }
            }
            let now = nano_time();
            if let Some(reason) = self.liveness(now) {
                self.shared.close(reason);
                break;
            }
            let work = match self.duty_cycle(now) {
                Ok(work) => work,
                Err(reason) => {
                    self.shared.close(reason);
                    break;
                }
            };
            if let Some(pair) = &pair {
                let total = pair.parks_overdue.load(Ordering::Acquire);
                self.publish(|conductor| &mut conductor.overdue, total);
            }
            let total = self.shared.rejected_frames.load(Ordering::Acquire);
            self.publish(|conductor| &mut conductor.rejected, total);
            if work == 0 {
                if let Some(pair) = &pair {
                    pair.conductor_looks(now, &mut counted);
                }
                backoff.idle(pair.as_deref().map(|pair| &pair.conductor));
            } else {
                backoff.reset();
            }
        }
    }

    /// Publishes `total`, a count of the client's own, when it has moved: one compare on a
    /// pass where it has not. The first time, the conductor adds the client's counter for
    /// it, and stores the count once the driver has answered.
    fn publish(&mut self, own: impl Fn(&mut Self) -> &mut Own, total: u64) {
        let closed = self.shared.closed().is_some();
        let Own {
            id,
            name,
            ref mut published,
        } = *own(self);
        match published {
            // Not once the client is closed: a command after its `client close` would
            // read to the driver as a new client's first.
            Published::None if total > 0 && !closed => {
                let correlation_id = self.producer.next_correlation_id();
                let key = self.client_id.to_le_bytes();
                let mut label = [0u8; 64];
                let label = {
                    use std::io::Write;
                    let mut rest = &mut label[..];
                    let _ = write!(rest, "{name} {}", self.client_id);
                    let used = 64 - rest.len();
                    &label[..used]
                };
                let command = Command::AddCounter {
                    client_id: self.client_id,
                    correlation_id,
                    type_id: id.0,
                    key: &key,
                    label,
                };
                let Ok(length) = command.write(&mut self.scratch) else {
                    return;
                };
                // A full ring, or a claim that was unblocked, leaves it to a later pass.
                if self
                    .shared
                    .write(
                        &mut self.producer,
                        command.command_type() as i32,
                        &self.scratch[..length],
                    )
                    .is_ok()
                {
                    own(self).published = Published::Asked(correlation_id);
                }
            }
            Published::Counter(counter, stored) if *stored != total => {
                counter.store_release(i64::try_from(total).unwrap_or(i64::MAX));
                *stored = total;
            }
            _ => {}
        }
    }

    /// One cycle's work after the heartbeat: the keepalive, the subscriptions added or
    /// gone since the last cycle, the removes still owed, then a batch of events.
    fn duty_cycle(&mut self, now: i64) -> Result<usize, Closed> {
        Ok(self.keepalive(now)? + self.registrations() + self.send_owed() + self.events()?)
    }

    /// Sends the driver every remove that no handle can send: the handle's own found the
    /// ring full, or the add gave up waiting and the driver has registered it since.
    /// Until it is sent, a publication does not end for its subscribers, and a
    /// subscription holds its publishers back. A ring that is still full leaves the
    /// rest to a later cycle (ADR 0236).
    fn send_owed(&mut self) -> usize {
        let mut sent = 0;
        loop {
            let subscription = self.registry.owed();
            let Some(registration_id) = subscription.or_else(|| self.publications.owed()) else {
                return sent;
            };
            // Not once the client is closed: a command after its `client close` would
            // read to the driver as a new client's first.
            if self.shared.closed().is_some() {
                return sent;
            }
            let (client_id, correlation_id) = (self.client_id, self.producer.next_correlation_id());
            let command = if subscription.is_some() {
                Command::RemoveSubscription {
                    client_id,
                    correlation_id,
                    registration_id,
                }
            } else {
                Command::RemovePublication {
                    client_id,
                    correlation_id,
                    registration_id,
                }
            };
            let Ok(length) = command.write(&mut self.scratch) else {
                return sent;
            };
            let written = self.shared.write(
                &mut self.producer,
                command.command_type() as i32,
                &self.scratch[..length],
            );
            if written.is_err() {
                return sent;
            }
            if subscription.is_some() {
                self.registry.sent(registration_id, correlation_id);
            } else {
                self.publications.forget(registration_id);
            }
            sent += 1;
        }
    }

    /// Drops the mappings the subscriptions retired and forgets a registration whose
    /// subscription is gone, a replay whose end is stored or whose handle is gone, and a
    /// recording whose stop is stored or whose handle is gone, then admits the
    /// subscriptions, replays and recordings the user's thread added: the sweeps first,
    /// so that one dropped before another was added leaves its place to it.
    fn registrations(&mut self) -> usize {
        self.registry.sweep()
            + self.publications.sweep()
            + self.replays.sweep()
            + self.recordings.sweep()
            + self.admit()
    }

    /// Admits every registration queued, each through [`Registry::admit`], every replay
    /// registration, each through [`ReplayRegistry::admit`], and every recording
    /// registration, each through [`RecordingRegistry::admit`].
    fn admit(&mut self) -> usize {
        let mut work = 0;
        while let Some(registration) = self.registrations.poll() {
            self.registry.admit(registration);
            work += 1;
        }
        while let Some(registration) = self.publication_registrations.poll() {
            self.publications.admit(registration);
            work += 1;
        }
        while let Some(registration) = self.replay_registrations.poll() {
            self.replays.admit(registration);
            work += 1;
        }
        while let Some(registration) = self.recording_registrations.poll() {
            self.recordings.admit(registration);
            work += 1;
        }
        work
    }

    /// The consumer heartbeat: −1 is `driver-closed`; one that has not changed for the
    /// driver timeout on the client's nano clock, `now`, is `driver-timeout`.
    fn liveness(&mut self, now: i64) -> Option<Closed> {
        let heartbeat = self.ring.consumer_heartbeat();
        let elapsed = now.saturating_sub(self.last_look);
        self.last_look = now;
        if heartbeat == DRIVER_CLOSED {
            Some(Closed::DriverClosed)
        } else if self.shared.looked(heartbeat, elapsed) > nanos(DRIVER_TIMEOUT) {
            Some(Closed::DriverTimeout)
        } else {
            None
        }
    }

    /// `client keepalive` when nothing was sent for the keepalive interval. A full ring
    /// and an unblocked claim are left to the next cycle, as the command ring page says
    /// a producer retries: a full ring clears, and an unblocked claim was not delivered.
    /// A driver the write finds closed or stale closes the client as the heartbeat
    /// would; any other refusal is a ring that failed a check of its page, and closes it.
    /// The interval is measured on the nano clock, `now`, so that a clock set back does
    /// not silence the client for the length of the step.
    fn keepalive(&mut self, now: i64) -> Result<usize, Closed> {
        if now.saturating_sub(self.shared.last_sent()) < nanos(KEEPALIVE_INTERVAL) {
            return Ok(0);
        }
        let command = Command::ClientKeepalive {
            client_id: self.client_id,
            correlation_id: self.producer.next_correlation_id(),
        };
        let Ok(length) = command.write(&mut self.scratch) else {
            return Ok(0);
        };
        match self.shared.write(
            &mut self.producer,
            command.command_type() as i32,
            &self.scratch[..length],
        ) {
            Ok(()) => {
                self.shared.sent(now);
                Ok(1)
            }
            Err(CommandRingError::Full { .. } | CommandRingError::Unblocked { .. }) => Ok(0),
            Err(CommandRingError::DriverClosed) => Err(Closed::DriverClosed),
            Err(CommandRingError::DriverTimeout { .. }) => Err(Closed::DriverTimeout),
            Err(_) => Err(Closed::Corrupt),
        }
    }

    /// Up to a batch of events; each closes the client when [`event`] says so, answers
    /// the command the user's thread waits on through the response queue when it is
    /// that command's event, goes to the subscription, replay or recording it names when
    /// it is theirs, an armed recording's second answer among them, and is dropped
    /// otherwise; a lap or a corrupt buffer closes the client too.
    ///
    /// The pending correlation id is loaded inside the handler, after the event is read,
    /// never before the receive. The user's thread stores it (release) before it writes
    /// the command; the driver reads the command from the ring, then writes its answer to
    /// the broadcast buffer, which this receive reads (acquire). So a load after the read
    /// sees the id of every command whose answer it is reading; a load before the
    /// receive could see [`NO_PENDING`] and drop the answer: a false `response-timeout`,
    /// with a registration left on the driver.
    ///
    /// The same chain orders the registration queues: `add subscription` and `start
    /// recording` queue their registration before they write the command, so admitting
    /// the queues before an answer or an image is handled finds every registration the
    /// driver could have answered: an image that follows its answer in one batch finds
    /// its subscription, and the `recording ready` that binds a recording to its id, or
    /// the `operation success` that marks it armed, finds its registration.
    fn events(&mut self) -> Result<usize, Closed> {
        let mut received = 0;
        let client_id = self.client_id;
        while received < 16 {
            let shared = &self.shared;
            let recordings = &self.recordings;
            let registrations = &mut self.registrations;
            let registry = &mut self.registry;
            let mut own = [&mut self.overdue, &mut self.rejected];
            let publication_registrations = &mut self.publication_registrations;
            let publications = &mut self.publications;
            let counters = &self.counters;
            let mut outcome = Ok(Outcome::Nothing);
            let got = self.receiver.receive(|type_id, message| {
                // The answer to an `add counter` of the conductor's own, which is
                // nobody's pending command and which `event` passes over (ADR 0177).
                for own in &mut own {
                    own_answer(own, counters, shared, type_id, message);
                }
                // The driver's answer to a `remove subscription`, which is nobody's
                // pending command either: its registration can be forgotten, since
                // the driver announces nothing more for it (ADR 0179). And its answer
                // to an add, whatever command the user's thread waits on by now: one
                // that gave up is owed a remove only if the driver registered it. A
                // `subscription ready` is taken below, by `event`.
                while let Some(registration) = registrations.poll() {
                    registry.admit(registration);
                }
                while let Some(registration) = publication_registrations.poll() {
                    publications.admit(registration);
                }
                if registry.waits() || publications.waits() {
                    match Event::parse(type_id, message) {
                        Ok(Event::OperationSuccess { correlation_id }) => {
                            registry.removed(correlation_id);
                        }
                        Ok(
                            Event::PublicationReady { correlation_id, .. }
                            | Event::ExclusivePublicationReady { correlation_id, .. },
                        ) => publications.answer(correlation_id),
                        Ok(Event::Error {
                            offending_correlation_id,
                            ..
                        }) => {
                            registry.removed(offending_correlation_id);
                            registry.refused(offending_correlation_id);
                            publications.refused(offending_correlation_id);
                        }
                        _ => {}
                    }
                }
                outcome = event(
                    client_id,
                    shared.pending(),
                    &|correlation_id| recordings.awaits(correlation_id),
                    &mut |ask| answer_ask(registrations, registry, ask),
                    type_id,
                    message,
                );
            });
            match got {
                Ok(true) => {
                    received += 1;
                    let outcome = outcome?;
                    if outcome != Outcome::Nothing {
                        self.admit();
                    }
                    match outcome {
                        Outcome::Nothing => {}
                        Outcome::Answer(response) => {
                            // The recording's id, before its answer goes: the stop that
                            // follows names the id, and the registration was queued under
                            // the command's correlation id.
                            if let Response::RecordingReady {
                                correlation_id,
                                recording_id,
                                ..
                            } = response
                            {
                                self.recordings.bind(correlation_id, recording_id);
                            }
                            // `operation success` to a command that registered for a
                            // second answer: the driver armed its recording, and the
                            // event that names this correlation id next is that answer,
                            // whatever command the user's thread waits on by then.
                            if let Response::Success { correlation_id } = response {
                                self.recordings.armed(correlation_id);
                            }
                            // Full means the caller gave up on several answers in a row and
                            // the queue holds them; the caller clears the queue before its
                            // next command, so a dropped stale answer is nothing lost.
                            let _ = self.responses.offer(response);
                        }
                        Outcome::ImageAvailable {
                            correlation_id,
                            session_id,
                            subscriber_registration_id,
                            position_counter_id,
                            log_name,
                            source_identity,
                        } => self.image_available(
                            correlation_id,
                            session_id,
                            subscriber_registration_id,
                            position_counter_id,
                            log_name,
                            source_identity,
                        )?,
                        Outcome::ImageUnavailable {
                            correlation_id,
                            subscriber_registration_id,
                        } => self.image_unavailable(correlation_id, subscriber_registration_id)?,
                        Outcome::ReplayStopped {
                            replay_session_id,
                            position,
                            reason,
                        } => {
                            if let Some(end) = self.replays.end(replay_session_id) {
                                end.set(position, reason);
                            }
                        }
                        Outcome::RecordingStopped {
                            recording_id,
                            stop_position,
                        } => {
                            if let Some(stop) = self.recordings.stop(recording_id) {
                                stop.set(stop_position);
                            }
                        }
                        Outcome::ArmedAnswer(response) => self.recordings.answer(response),
                        Outcome::ImageRefused {
                            subscriber_registration_id,
                            error_code,
                        } => self.image_refused(subscriber_registration_id, error_code),
                    }
                }
                Ok(false) => break,
                Err(BroadcastError::Lapped { .. }) => return Err(Closed::Lapped),
                Err(_) => return Err(Closed::Corrupt),
            }
        }
        Ok(received)
    }

    /// `available image`: hands the subscription what [`announced`] makes of the event,
    /// the image's log and position counter or the word that the image is gone. An
    /// image for a subscription this client no longer holds, or whose handle is gone
    /// and only waits to be swept, is dropped, as the driver will withdraw it on the
    /// remove: nothing would ever read it. A subscription whose queue is full has not
    /// polled while the driver announced a queue's worth of images: `overrun`.
    fn image_available(
        &mut self,
        correlation_id: i64,
        session_id: i32,
        subscriber_registration_id: i64,
        position_counter_id: i32,
        log_name: (LogDirectory, i64),
        source_identity: String,
    ) -> Result<(), Closed> {
        let Some(registration) = self.registry.get(subscriber_registration_id) else {
            return Ok(());
        };
        if registration.images.peer_dropped() {
            // The subscription's handle is gone and the driver has yet to answer its
            // removal: the record this event names is this client's all the same, and
            // nothing will poll it. Its release word is stored here, by its id.
            if let Ok(record) = u32::try_from(position_counter_id) {
                release_unheld(&self.counters, record, correlation_id, session_id);
            }
            return Ok(());
        }
        let event = announced(
            &self.dir,
            (&self.counters, &self.shared),
            correlation_id,
            session_id,
            position_counter_id,
            log_name,
            source_identity,
        )?;
        registration
            .images
            .offer(event)
            .map_err(|_| Closed::Overrun)
    }

    /// An image the driver could not make for a subscription of this client's: added
    /// to the subscription's refusals, which its next poll reports as one fault, never
    /// full (ADR 0190). A subscription whose handle is gone, which nothing polls, has
    /// it dropped.
    fn image_refused(&mut self, subscriber_registration_id: i64, error_code: i32) {
        let Some(registration) = self.registry.get(subscriber_registration_id) else {
            return;
        };
        if registration.images.peer_dropped() {
            return;
        }
        registration.refusals.add(error_code);
    }

    /// `unavailable image`: tells the subscription, which retires the image on its next
    /// poll and hands the mapping back here.
    fn image_unavailable(
        &mut self,
        correlation_id: i64,
        subscriber_registration_id: i64,
    ) -> Result<(), Closed> {
        self.registry
            .unavailable(subscriber_registration_id, correlation_id)
    }
}

/// What an `available image` is to its subscription: the image's log, opened
/// read-only, with the owner's handle on the position counter the driver allocated,
/// or the word that the image is gone.
///
/// The driver keeps the log for the counter reuse timeout after the event, unless
/// the subscription is removed first (`spec/client-protocol.md`, "Events"; ADR 0078).
/// The counter's record it gives to no other owner before this client has let it go,
/// however late this conductor reads the event (`spec/client-protocol.md`, "The
/// records a client writes"; ADR 0179): no time is in that. So a log that is not
/// there, or a record that holds no counter, is an image that is `gone`: it ended, or
/// this client's own `remove subscription` was on its way, before this conductor read
/// the event. The image is not added, the conductor stores the record's release word
/// by its id, the subscription's next poll reports the fault, and the client stays
/// open. A record that holds another image's counter is treated the same and is
/// stored into by nobody; the rule above says it is never met. A log that is there
/// and fails a check, or a record id no counters file has, is the driver saying one
/// thing and the directory another: corrupt. The client closes, and the record is
/// held until the driver has the client's lock.
fn announced(
    dir: &Path,
    owner: (&CountersWriter, &Arc<Shared>),
    correlation_id: i64,
    session_id: i32,
    position_counter_id: i32,
    log_name: (LogDirectory, i64),
    source_identity: String,
) -> Result<ImageEvent, Closed> {
    let (counters, shared) = owner;
    let (directory, log_id) = log_name;
    let log = crate::by_name::open(shared, || {
        match LogBuffers::open_named(dir, directory, log_id, false) {
            Ok(log) => Ok(Some(log)),
            Err(LogError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(Closed::Corrupt),
        }
    })?;
    let record = u32::try_from(position_counter_id).map_err(|_| Closed::Corrupt)?;
    // The record is this image's while its key begins with the image's correlation id
    // and session id (`spec/log-buffer.md`, "Counters"): freed, it holds no counter,
    // and allocated again to another image it holds that image's key. The key is the
    // image's and not the subscription's, so a record allocated again to another
    // subscription on this same image is not told apart here. The driver frees a
    // record while its image lives only when the record's subscription is removed, so
    // the event then names a subscription this client has removed, whose handle is
    // gone or on its way out: `image_available` drops the event for one that is gone,
    // and nothing polls, or stores a position through, one on its way out.
    let named = match counters.record(record) {
        Ok(Some(fields)) => {
            let key = fields.key();
            fields.type_id() == SUBSCRIPTION_POSITION.0
                && key[..8] == correlation_id.to_le_bytes()
                && key[8..12] == session_id.to_le_bytes()
        }
        Ok(None) => false,
        Err(_) => return Err(Closed::Corrupt),
    };
    let position = if named {
        counters
            .counter(record)
            .ok()
            .map(|cell| Counter::new(cell, Arc::clone(shared)))
    } else {
        None
    };
    Ok(match (log, position) {
        (Some(log), Some(position)) => ImageEvent::Available {
            correlation_id,
            session_id,
            log,
            position,
            source_identity,
        },
        // The image is not added. The record the event named is this client's from the
        // event on, and the driver gives it to nobody until its release word is
        // stored: by the handle's drop when one was taken, and by the record's id
        // when none was (`spec/client-protocol.md`, "The records a client writes").
        (_, Some(position)) => {
            drop(position);
            ImageEvent::Gone { session_id }
        }
        (_, None) => {
            release_unheld(counters, record, correlation_id, session_id);
            ImageEvent::Gone { session_id }
        }
    })
}

/// Stores, by its id, the release word of a record this client was told of in an
/// `available image` and holds no handle on (`spec/client-protocol.md`, "The records a
/// client writes"). The record is the client's from the event on, and the driver gives
/// it to nobody before the word is stored, so the record either holds no counter, the
/// driver having freed it and holding it, or is still the image's own. A record that
/// holds another counter is neither: something broke the rule, and nothing is stored
/// into it.
fn release_unheld(counters: &CountersWriter, record: u32, correlation_id: i64, session_id: i32) {
    let ours = match counters.record(record) {
        Ok(None) => true,
        Ok(Some(fields)) => {
            let key = fields.key();
            fields.type_id() == SUBSCRIPTION_POSITION.0
                && key[..8] == correlation_id.to_le_bytes()
                && key[8..12] == session_id.to_le_bytes()
        }
        Err(_) => false,
    };
    if ours {
        let _ = counters.release(record);
    }
}

/// The subscriptions one client holds, by registration id, with the queues to each:
/// bounded, and never full in silence.
pub(crate) struct Registry {
    subscriptions: Vec<Registration>,
    capacity: usize,
}

impl Registry {
    /// The conductor's registry, of [`SUBSCRIPTION_REGISTRY`].
    pub(crate) fn new() -> Self {
        Self::with_capacity(SUBSCRIPTION_REGISTRY)
    }

    pub(crate) fn with_capacity(capacity: usize) -> Self {
        Self {
            subscriptions: Vec::with_capacity(capacity),
            capacity,
        }
    }

    /// Admits `registration`, sweeping first when the registry is full. Still full, the
    /// registration is dropped here and the call returns `false`: its subscription's
    /// halves of the two queues see their peer dropped, and `add subscription`, which
    /// looks after the answer, removes the subscription and returns
    /// [`crate::ClientError::SubscriptionsFull`]. A subscription is refused, never left
    /// without its images. At [`SUBSCRIPTION_REGISTRY`] that is a driver past its own
    /// bound, and a removal waiting for its answer takes no place a live subscription
    /// needs: the constant gives the argument.
    pub(crate) fn admit(&mut self, registration: Registration) -> bool {
        if self.subscriptions.len() >= self.capacity {
            self.sweep();
        }
        if self.subscriptions.len() >= self.capacity {
            drop(registration);
            return false;
        }
        self.subscriptions.push(registration);
        true
    }

    /// Drops the mappings the subscriptions retired, and forgets a registration whose
    /// subscription is gone, which its queue's dropped half says. Returns the work done.
    pub(crate) fn sweep(&mut self) -> usize {
        let mut work = 0;
        let mut index = 0;
        while index < self.subscriptions.len() {
            while let Some(retired) = self.subscriptions[index].retired.poll() {
                drop(retired);
                work += 1;
            }
            // A registration whose subscription sent `remove subscription` stays until
            // the driver has answered it (`removed`): until then the driver may
            // announce an image for it, whose record `image_available` releases. So
            // does one whose removal could not be written, until the conductor has sent
            // it (`owed`), and one whose add gave up, until the driver has answered.
            // One whose halves were dropped with none of these, an `add subscription`
            // that was never sent, has nothing to wait for.
            if self.subscriptions[index].images.peer_dropped()
                && self.subscriptions[index].removal.load(Ordering::Acquire) == NOT_REMOVED
            {
                self.subscriptions.swap_remove(index);
                work += 1;
            } else {
                index += 1;
            }
        }
        work
    }

    /// Whether the subscription with `registration_id` is registered here, which is
    /// what makes an `available image` this client's.
    pub(crate) fn holds(&self, registration_id: i64) -> bool {
        self.subscriptions
            .iter()
            .any(|registration| registration.registration_id == registration_id)
    }

    /// Marks the subscription with `registration_id` answered: its `subscription ready`
    /// was read, and an `error` under its id from now on answers no command. Returns
    /// whether it is registered here.
    pub(crate) fn answer(&mut self, registration_id: i64) -> bool {
        match self.get(registration_id) {
            Some(registration) => {
                registration.answered = true;
                true
            }
            None => false,
        }
    }

    /// Whether an `error` under `registration_id` is a refusal of one of a
    /// subscription's images: the subscription is registered here and answered.
    pub(crate) fn refuses(&self, registration_id: i64) -> bool {
        self.subscriptions.iter().any(|registration| {
            registration.registration_id == registration_id && registration.answered
        })
    }

    /// Forgets the registration whose `remove subscription` had correlation id
    /// `correlation_id`, which the driver has now answered: it announces nothing more
    /// for that subscription. Returns whether one was forgotten.
    pub(crate) fn removed(&mut self, correlation_id: i64) -> bool {
        // A correlation id is 0 or more. The values below it are this field's own, for
        // a subscription that has sent no removal and for one that could not: an
        // event that carried one of them, as an error the driver could not place may,
        // must forget neither.
        if correlation_id < 0 {
            return false;
        }
        let found = self.subscriptions.iter().position(|registration| {
            registration.removal.load(Ordering::Acquire) == correlation_id
        });
        match found {
            Some(index) => {
                self.subscriptions.swap_remove(index);
                true
            }
            None => false,
        }
    }

    /// Forgets the registration `registration_id` whose add the driver refused. An
    /// `error` under the id of one that is answered is a refusal of an image, and
    /// forgets nothing ([`Registry::refuses`]).
    pub(crate) fn refused(&mut self, registration_id: i64) {
        self.subscriptions.retain(|registration| {
            registration.answered || registration.registration_id != registration_id
        });
    }

    /// Whether a registration waits for the answer to its add or to its removal.
    pub(crate) fn waits(&self) -> bool {
        self.subscriptions.iter().any(|registration| {
            !registration.answered || registration.removal.load(Ordering::Acquire) >= 0
        })
    }

    /// A subscription whose `remove subscription` the conductor has to send.
    pub(crate) fn owed(&self) -> Option<i64> {
        self.subscriptions
            .iter()
            .find(|registration| owes(&registration.removal, registration.answered))
            .map(|registration| registration.registration_id)
    }

    /// Tells the subscription `registration_id` that its image `correlation_id` went. A
    /// subscription whose queue is full has not polled while a queue's worth of events
    /// came: `overrun`. One whose handle is gone, and which waits for its removal, is
    /// told nothing: nobody would read it, and a full queue would close the client.
    pub(crate) fn unavailable(
        &mut self,
        registration_id: i64,
        correlation_id: i64,
    ) -> Result<(), Closed> {
        let Some(registration) = self.get(registration_id) else {
            return Ok(());
        };
        if registration.images.peer_dropped() {
            return Ok(());
        }
        registration
            .images
            .offer(ImageEvent::Unavailable { correlation_id })
            .map_err(|_| Closed::Overrun)
    }

    /// The conductor sent the removal of `registration_id` as `correlation_id`.
    pub(crate) fn sent(&mut self, registration_id: i64, correlation_id: i64) {
        if let Some(registration) = self.get(registration_id) {
            registration
                .removal
                .store(correlation_id, Ordering::Release);
        }
    }

    /// The registration of the subscription with `registration_id`.
    pub(crate) fn get(&mut self, registration_id: i64) -> Option<&mut Registration> {
        self.subscriptions
            .iter_mut()
            .find(|registration| registration.registration_id == registration_id)
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.subscriptions.len()
    }
}

/// Whether the conductor has to send the remove of a registration: its handle could not,
/// or its add gave up and the driver has answered it since.
fn owes(removal: &AtomicI64, answered: bool) -> bool {
    match removal.load(Ordering::Acquire) {
        REMOVAL_NOT_SENT => true,
        ADD_GAVE_UP => answered,
        _ => false,
    }
}

/// The publications one client holds or is adding, by the correlation id of the add,
/// so that one whose handle could not send its remove, or that never had a handle, is
/// removed all the same (`spec/client-protocol.md`, "Commands"). Bounded by
/// [`PUBLICATION_REGISTRY`].
pub(crate) struct PublicationRegistry {
    publications: Vec<PublicationRegistration>,
    capacity: usize,
}

impl PublicationRegistry {
    pub(crate) fn with_capacity(capacity: usize) -> Self {
        Self {
            publications: Vec::with_capacity(capacity),
            capacity,
        }
    }

    /// Admits `registration`, sweeping first when the registry is full. Still full, it is
    /// dropped and the call returns `false`; [`PUBLICATION_REGISTRY`] says what is lost.
    pub(crate) fn admit(&mut self, registration: PublicationRegistration) -> bool {
        if self.publications.len() >= self.capacity {
            self.sweep();
        }
        if self.publications.len() >= self.capacity {
            return false;
        }
        self.publications.push(registration);
        true
    }

    /// Forgets every registration with nothing left to remove. Returns how many.
    pub(crate) fn sweep(&mut self) -> usize {
        let before = self.publications.len();
        self.publications.retain(|registration| {
            registration.removal.load(Ordering::Acquire) != NOTHING_TO_REMOVE
        });
        before - self.publications.len()
    }

    /// The driver has registered the add `registration_id`.
    pub(crate) fn answer(&mut self, registration_id: i64) {
        for registration in &mut self.publications {
            if registration.registration_id == registration_id {
                registration.answered = true;
            }
        }
    }

    /// The driver has refused the add `registration_id`, and holds nothing of it.
    pub(crate) fn refused(&mut self, registration_id: i64) {
        self.publications.retain(|registration| {
            registration.answered || registration.registration_id != registration_id
        });
    }

    /// Whether a registration waits for the answer to its add.
    pub(crate) fn waits(&self) -> bool {
        self.publications
            .iter()
            .any(|registration| !registration.answered)
    }

    /// A publication whose `remove publication` the conductor has to send.
    pub(crate) fn owed(&self) -> Option<i64> {
        self.publications
            .iter()
            .find(|registration| owes(&registration.removal, registration.answered))
            .map(|registration| registration.registration_id)
    }

    /// The conductor sent the removal of `registration_id`: nothing follows that the
    /// client has to read.
    pub(crate) fn forget(&mut self, registration_id: i64) {
        self.publications
            .retain(|registration| registration.registration_id != registration_id);
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.publications.len()
    }
}

/// The replays one client follows for their `replay stopped`, by replay session id:
/// bounded, and never full in silence.
///
/// A registration is forgotten once its end is stored or its handle is gone, so the
/// list holds replays live at the driver, or whose `replay stopped` this conductor has
/// not read yet, each with a handle waiting for the end. The driver accepts `start
/// replay` only with a free place among its [`MAX_REPLAYS`], and it sends `replay
/// stopped` as it frees a place, so by the time this conductor reads a `replay ready`
/// it has read the `replay stopped` of every replay that made room for it, and at
/// most [`MAX_REPLAYS`] of its registrations have no end stored. The capacity is one
/// more than that: the registration of the command in flight is queued before the
/// command is sent and may be admitted before that `replay stopped` is read, and one
/// command is in flight per client. Full even so, [`ReplayRegistry::admit`] refuses.
pub(crate) struct ReplayRegistry {
    replays: Vec<ReplayRegistration>,
    capacity: usize,
}

impl ReplayRegistry {
    pub(crate) fn with_capacity(capacity: usize) -> Self {
        Self {
            replays: Vec::with_capacity(capacity),
            capacity,
        }
    }

    /// Admits `registration`, sweeping first when the registry is full. Still full,
    /// the registration's end is marked refused and the registration dropped here, and
    /// the call returns `false`: `start_replay`, which looks after the answer, finds
    /// the mark, stops the replay and returns [`crate::ClientError::ReplaysFull`]. A
    /// replay is refused, never left with a handle that never learns its end.
    pub(crate) fn admit(&mut self, registration: ReplayRegistration) -> bool {
        if self.replays.len() >= self.capacity {
            self.sweep();
        }
        if self.replays.len() >= self.capacity {
            registration.end.refuse();
            drop(registration);
            return false;
        }
        self.replays.push(registration);
        true
    }

    /// Forgets a registration whose end is stored, which its handle has read or will
    /// read from the shared end, or whose handle is gone, which the `Arc` count says.
    /// Returns how many were forgotten.
    pub(crate) fn sweep(&mut self) -> usize {
        let before = self.replays.len();
        self.replays
            .retain(|replay| Arc::strong_count(&replay.end) > 1 && !replay.end.is_set());
        before - self.replays.len()
    }

    /// The end shared with the handle of replay `replay_session_id`.
    pub(crate) fn end(&self, replay_session_id: i64) -> Option<&ReplayEnd> {
        self.replays
            .iter()
            .find(|replay| replay.replay_session_id == replay_session_id)
            .map(|replay| &*replay.end)
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.replays.len()
    }
}

/// What one event is to the conductor, once decoded and not a close.
#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    /// Not for this client, or for a caller that gave up.
    Nothing,
    /// The answer to the command the user's thread waits on.
    Answer(Response),
    /// `available image` for one of this client's subscriptions.
    ImageAvailable {
        correlation_id: i64,
        session_id: i32,
        subscriber_registration_id: i64,
        position_counter_id: i32,
        log_name: (LogDirectory, i64),
        source_identity: String,
    },
    /// `unavailable image` for one of this client's subscriptions.
    ImageUnavailable {
        correlation_id: i64,
        subscriber_registration_id: i64,
    },
    /// `replay stopped`, for a replay this client may hold a handle on.
    ReplayStopped {
        replay_session_id: i64,
        position: i64,
        reason: i32,
    },
    /// `recording stopped`, for a recording this client may hold a handle on.
    RecordingStopped {
        recording_id: i64,
        stop_position: i64,
    },
    /// The second answer to an armed `start recording` of this client: `recording
    /// ready` or `error` under the arming command's correlation id.
    ArmedAnswer(Response),
    /// `error` under the registration id of one of this client's subscriptions that
    /// was answered: the driver could not make one of its images (ADR 0190).
    ImageRefused {
        subscriber_registration_id: i64,
        error_code: i32,
    },
}

/// Answers what [`event`] asks of this client's subscriptions. A subscription is
/// registered before its command goes, so the registrations queued now are admitted
/// before the registry is asked: the subscription's answer, its images and their
/// refusals find it, even when the answer is read in the cycle in which the user's
/// thread queued the registration, after that cycle's own admission.
fn answer_ask(
    registrations: &mut spsc::Consumer<Registration>,
    registry: &mut Registry,
    ask: Ask,
) -> bool {
    while let Some(registration) = registrations.poll() {
        registry.admit(registration);
    }
    match ask {
        Ask::Holds(registration_id) => registry.holds(registration_id),
        Ask::Answered(registration_id) => registry.answer(registration_id),
        Ask::Refuses(registration_id) => registry.refuses(registration_id),
    }
}

/// What [`event`] asks of this client's subscriptions, by registration id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ask {
    /// Whether the subscription is this client's: an `available image` for it is.
    Holds(i64),
    /// The subscription's `subscription ready` was read: mark it answered
    /// ([`Registry::answer`]). The answer is ignored.
    Answered(i64),
    /// Whether an `error` under the id is a refusal of one of the subscription's
    /// images: a subscription of this client's that was answered ([`Registry::refuses`]).
    Refuses(i64),
}

/// The recordings whose stop this client follows: one registration per `start
/// recording` whose handle is alive and whose `recording stopped` has not been read,
/// bounded, and never full in silence.
///
/// A registration is queued under its command's correlation id, learns its recording id
/// from `recording ready`, and is forgotten once its stop is stored or its handle is
/// gone, a refused command's among them. The driver accepts `start recording` only with
/// a free place among its [`MAX_RECORDINGS`] and sends `recording stopped` as it frees
/// one, so by the time this conductor reads a `recording ready` it has read the stop of
/// every recording that made room for it, and at most [`MAX_RECORDINGS`] of its
/// registrations follow a recording with no stop stored. A registration whose command
/// the driver answered by arming the recording waits for the second answer, and the
/// driver holds at most [`MAX_SUBSCRIPTIONS`] armed. The capacity is the two together
/// and one more, for the command in flight ([`RECORDING_REGISTRY`]). Full even so,
/// [`RecordingRegistry::admit`] refuses.
pub(crate) struct RecordingRegistry {
    recordings: Vec<FollowedRecording>,
    capacity: usize,
}

/// One registration: the command's correlation id, the recording id once `recording
/// ready` gave it, −1 until then, the stop shared with the handle, and, for a command
/// that may be answered twice, where its second answer goes and whether the first,
/// `operation success`, has been read.
struct FollowedRecording {
    correlation_id: i64,
    recording_id: i64,
    stop: Arc<RecordingStop>,
    armed: Option<spsc::Producer<Response>>,
    armed_answered: bool,
}

impl RecordingRegistry {
    pub(crate) fn with_capacity(capacity: usize) -> Self {
        Self {
            recordings: Vec::with_capacity(capacity),
            capacity,
        }
    }

    /// Admits `registration`, sweeping first when the registry is full. Still full, the
    /// registration's stop is marked refused and the registration dropped here, and the
    /// call returns `false`: `start_recording`, which looks after the answer, finds the
    /// mark and returns an error, never a handle that would never learn its stop.
    pub(crate) fn admit(&mut self, registration: RecordingRegistration) -> bool {
        if self.recordings.len() >= self.capacity {
            self.sweep();
        }
        if self.recordings.len() >= self.capacity {
            registration.stop.refuse();
            return false;
        }
        self.recordings.push(FollowedRecording {
            correlation_id: registration.correlation_id,
            recording_id: -1,
            stop: registration.stop,
            armed: registration.armed,
            armed_answered: false,
        });
        true
    }

    /// `operation success` for the command `correlation_id`: when its registration
    /// holds a place for a second answer, the driver armed the recording, and the next
    /// event that names the correlation id is that answer.
    pub(crate) fn armed(&mut self, correlation_id: i64) {
        if let Some(recording) = self.recordings.iter_mut().find(|recording| {
            recording.correlation_id == correlation_id && recording.armed.is_some()
        }) {
            recording.armed_answered = true;
        }
    }

    /// Whether an event that names `correlation_id` is the second answer to an armed
    /// `start recording` of this client: its registration read `operation success` and
    /// still waits. Correlation ids come from the driver's one counter, so no other
    /// client's event names one of this client's.
    pub(crate) fn awaits(&self, correlation_id: i64) -> bool {
        self.recordings.iter().any(|recording| {
            recording.correlation_id == correlation_id
                && recording.armed_answered
                && recording.armed.is_some()
        })
    }

    /// The second answer to an armed `start recording`: handed to the handle through
    /// its queue of one, which holds nothing before it. `recording ready` binds the
    /// registration to its recording, whose stop it follows from here; `error`, the
    /// armed recording dropped or its start failed, ends the registration.
    pub(crate) fn answer(&mut self, response: Response) {
        let correlation_id = response.correlation_id();
        let Some(index) = self
            .recordings
            .iter()
            .position(|recording| recording.correlation_id == correlation_id)
        else {
            return;
        };
        let Some(mut answers) = self.recordings[index].armed.take() else {
            return;
        };
        if let Response::RecordingReady { recording_id, .. } = response {
            self.recordings[index].recording_id = recording_id;
        } else {
            self.recordings.swap_remove(index);
        }
        // One answer into a queue of one that nothing else is offered to.
        let _ = answers.offer(response);
    }

    /// Forgets a registration whose stop is stored, which its handle has read or will
    /// read from the shared stop, or whose handle is gone, which the `Arc` count says.
    /// Returns how many were forgotten.
    pub(crate) fn sweep(&mut self) -> usize {
        let before = self.recordings.len();
        self.recordings.retain(|recording| {
            Arc::strong_count(&recording.stop) > 1 && recording.stop.get().is_none()
        });
        before - self.recordings.len()
    }

    /// `recording ready` for the command `correlation_id`: its registration follows
    /// recording `recording_id` from here.
    pub(crate) fn bind(&mut self, correlation_id: i64, recording_id: i64) {
        if let Some(recording) = self
            .recordings
            .iter_mut()
            .find(|recording| recording.correlation_id == correlation_id)
        {
            recording.recording_id = recording_id;
        }
    }

    /// The stop shared with the handle of recording `recording_id`, when this client
    /// follows it.
    pub(crate) fn stop(&self, recording_id: i64) -> Option<&RecordingStop> {
        self.recordings
            .iter()
            .find(|recording| recording_id >= 0 && recording.recording_id == recording_id)
            .map(|recording| &*recording.stop)
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.recordings.len()
    }
}

/// The kind and registration id a log file name carries: `publications/<id>.logbuffer`
/// or `images/<id>.logbuffer`, as `spec/client-protocol.md`, "The driver directory"
/// names them; anything else is a corrupt event (ADR 0010).
fn log_name(log_file_name: &[u8]) -> Option<(LogDirectory, i64)> {
    cavalry_shm::log::layout::parse_file_name(log_file_name)
}

/// What one event means to client `client_id` while it waits on the command with
/// correlation id `pending` ([`NO_PENDING`] for none), and while `awaits` accepts the
/// correlation id of each armed `start recording` of this client whose second answer
/// has not been read ([`RecordingRegistry::awaits`]): `client timeout` with the client's
/// id closes it with [`Closed::ClientTimeout`]; an event that fails a decoding check,
/// `too-short`, `type`, `string` or `length`, closes it with [`Closed::Corrupt`], since
/// an event it cannot decode may be the one it needed (`spec/client-protocol.md`, "What
/// the driver rejects"); `available image` and `unavailable image` are for the
/// subscription they name, whatever is pending, and an `available image` is this
/// client's only when `subscriptions` holds the subscriber registration id it names
/// ([`Ask::Holds`], asked once the queued registrations are admitted): the driver
/// announces every image to every client, and one that is another client's is nothing
/// to this one, with nothing copied from it, so that a conductor allocates nothing for
/// its neighbours' images (card 253); `replay stopped` is for the replay
/// handle it names, and `recording stopped` is for the recording handle it names; a
/// `recording ready` or an `error` that names a correlation id `awaits` accepts is the
/// second answer to an armed `start recording`, for that recording's handle, and is
/// checked before the pending command's answer, since the image may arrive while the
/// user's thread still names the arming command's id as pending; a `subscription
/// ready` marks its subscription answered ([`Ask::Answered`]), and an `error` that
/// names a subscription of this client's that is answered is a refusal of one of its
/// images, whatever its code, checked before the pending command's answer too, since
/// the user's thread may still name that subscription's `add subscription` as pending
/// (`spec/client-protocol.md`, "An image the driver could not make"; ADR 0190);
/// `publication ready`,
/// `exclusive publication ready`, `subscription ready`, `operation success`, `counter
/// ready`, `recording ready`, `replay ready` and `error` with the pending correlation id
/// are the answer; every other event leaves the client open and is nothing to it. An
/// `available image` whose log file name is not the page's shape is `corrupt`.
fn event(
    client_id: i64,
    pending: i64,
    awaits: &dyn Fn(i64) -> bool,
    subscriptions: &mut dyn FnMut(Ask) -> bool,
    type_id: i32,
    message: &[u8],
) -> Result<Outcome, Closed> {
    let event = Event::parse(type_id, message).map_err(|_| Closed::Corrupt)?;
    if let Event::ClientTimeout { client_id: id } = event
        && id == client_id
    {
        return Err(Closed::ClientTimeout);
    }
    // Before any refusal of the subscription's images, which the driver sends after
    // this answer; the answer itself goes on below, to the pending command.
    if let Event::SubscriptionReady { correlation_id, .. } = event {
        subscriptions(Ask::Answered(correlation_id));
    }
    match event {
        Event::AvailableImage {
            correlation_id,
            session_id,
            subscriber_registration_id,
            subscriber_position_counter_id,
            log_file_name,
            source_identity,
            ..
        } => {
            let log_name = log_name(log_file_name).ok_or(Closed::Corrupt)?;
            // The driver announces an image to every client. Nothing is copied from
            // one that is another client's: its source identity, `cavalry:ipc` or the
            // sender's address, is made a `String` for this client's subscription
            // alone, so a client's conductor allocates nothing for its neighbours.
            if !subscriptions(Ask::Holds(subscriber_registration_id)) {
                return Ok(Outcome::Nothing);
            }
            return Ok(Outcome::ImageAvailable {
                correlation_id,
                session_id,
                subscriber_registration_id,
                position_counter_id: subscriber_position_counter_id,
                log_name,
                source_identity: String::from_utf8_lossy(source_identity).into_owned(),
            });
        }
        Event::UnavailableImage {
            correlation_id,
            subscriber_registration_id,
            ..
        } => {
            return Ok(Outcome::ImageUnavailable {
                correlation_id,
                subscriber_registration_id,
            });
        }
        Event::ReplayStopped {
            replay_session_id,
            position,
            reason,
        } => {
            return Ok(Outcome::ReplayStopped {
                replay_session_id,
                position,
                reason,
            });
        }
        Event::RecordingStopped {
            recording_id,
            stop_position,
        } => {
            return Ok(Outcome::RecordingStopped {
                recording_id,
                stop_position,
            });
        }
        // An armed recording's second answer, looked for before the pending command's:
        // the image may arrive while the user's thread has not yet cleared the arming
        // command's correlation id, and the answer is the handle's, not the command's.
        Event::RecordingReady {
            correlation_id,
            recording_id,
            session_id,
            recording_position_counter_id,
            recording_synced_position_counter_id,
        } if awaits(correlation_id) => {
            return Ok(Outcome::ArmedAnswer(Response::RecordingReady {
                correlation_id,
                recording_id,
                session_id,
                position_counter_id: recording_position_counter_id,
                synced_position_counter_id: recording_synced_position_counter_id,
            }));
        }
        Event::Error {
            offending_correlation_id,
            error_code,
            error_message,
        } if awaits(offending_correlation_id) => {
            return Ok(Outcome::ArmedAnswer(Response::Error {
                correlation_id: offending_correlation_id,
                code: error_code,
                message: String::from_utf8_lossy(error_message).into_owned(),
            }));
        }
        // A refusal of an image of a subscription that was answered: it answers no
        // command, even while the subscription's own add is still pending.
        Event::Error {
            offending_correlation_id,
            error_code,
            ..
        } if subscriptions(Ask::Refuses(offending_correlation_id)) => {
            return Ok(Outcome::ImageRefused {
                subscriber_registration_id: offending_correlation_id,
                error_code,
            });
        }
        _ => {}
    }
    if pending == NO_PENDING {
        return Ok(Outcome::Nothing);
    }
    Ok(match event {
        Event::PublicationReady {
            correlation_id,
            registration_id,
            session_id,
            stream_id,
            publication_limit_counter_id,
            log_file_name,
            ..
        } if correlation_id == pending => Outcome::Answer(Response::PublicationReady {
            correlation_id,
            registration_id,
            session_id,
            stream_id,
            limit_counter_id: publication_limit_counter_id,
            log_file_name: String::from_utf8_lossy(log_file_name).into_owned(),
            exclusive: false,
        }),
        Event::ExclusivePublicationReady {
            correlation_id,
            registration_id,
            session_id,
            stream_id,
            publication_limit_counter_id,
            log_file_name,
            ..
        } if correlation_id == pending => Outcome::Answer(Response::PublicationReady {
            correlation_id,
            registration_id,
            session_id,
            stream_id,
            limit_counter_id: publication_limit_counter_id,
            log_file_name: String::from_utf8_lossy(log_file_name).into_owned(),
            exclusive: true,
        }),
        Event::SubscriptionReady { correlation_id, .. } if correlation_id == pending => {
            Outcome::Answer(Response::SubscriptionReady { correlation_id })
        }
        Event::OperationSuccess { correlation_id } if correlation_id == pending => {
            Outcome::Answer(Response::Success { correlation_id })
        }
        Event::CounterReady {
            correlation_id,
            counter_id,
        } if correlation_id == pending => Outcome::Answer(Response::CounterReady {
            correlation_id,
            counter_id,
        }),
        Event::RecordingReady {
            correlation_id,
            recording_id,
            session_id,
            recording_position_counter_id,
            recording_synced_position_counter_id,
        } if correlation_id == pending => Outcome::Answer(Response::RecordingReady {
            correlation_id,
            recording_id,
            session_id,
            position_counter_id: recording_position_counter_id,
            synced_position_counter_id: recording_synced_position_counter_id,
        }),
        Event::ReplayReady {
            correlation_id,
            replay_session_id,
            recording_id,
            start_position,
            session_id,
            stream_id,
        } if correlation_id == pending => Outcome::Answer(Response::ReplayReady {
            correlation_id,
            replay_session_id,
            recording_id,
            start_position,
            session_id,
            stream_id,
        }),
        Event::Error {
            offending_correlation_id,
            error_code,
            error_message,
        } if offending_correlation_id == pending => Outcome::Answer(Response::Error {
            correlation_id: offending_correlation_id,
            code: error_code,
            message: String::from_utf8_lossy(error_message).into_owned(),
        }),
        _ => Outcome::Nothing,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicI64, Ordering};

    use cavalry_shm::spsc;

    use super::{
        Ask, CountersWriter, Event, LogDirectory, MAX_REPLAYS, MAX_SUBSCRIPTIONS, NO_PENDING,
        Outcome, RECORDING_REGISTRY, RecordingRegistration, RecordingRegistry, Registry,
        ReplayRegistration, ReplayRegistry, SUBSCRIPTION_POSITION, SUBSCRIPTION_REGISTRY,
        announced, answer_ask, event, log_name,
    };
    use crate::error::Closed;
    use crate::recording::RecordingStop;
    use crate::replay::ReplayEnd;
    use crate::response::Response;
    use crate::subscription::{ImageEvent, Registration, Retired};

    const HOUR: std::time::Duration = std::time::Duration::from_secs(3600);

    /// A heartbeat is as old as the conductor has seen it stand (ADR 0226). A value that
    /// changed has no age, whichever way it went, and neither has one the conductor has
    /// not seen yet. A look after a long gap adds a second, so a process that was frozen
    /// with its driver does not find it stopped at its first look, and eleven looks find
    /// a driver that did stop, however far apart they are.
    #[test]
    fn a_heartbeat_is_as_old_as_the_conductor_has_seen_it_stand() {
        let second = super::nanos(super::HEARTBEAT_INTERVAL);
        let timeout = super::nanos(super::DRIVER_TIMEOUT);
        let hour = super::nanos(HOUR);
        let first = 100 * hour;
        let shared = super::Shared::new(0, first, second, None);
        assert_eq!(
            shared.clock_at(first),
            first + second,
            "its age at the connect"
        );
        assert_eq!(shared.looked(first, 1_000), second + 1_000);
        assert_eq!(shared.clock_at(first), first + second + 1_000);
        for step in [hour, -hour] {
            let stepped = first + step;
            assert_eq!(shared.clock_at(stepped), stepped, "not seen yet: {step}");
            assert_eq!(shared.looked(stepped, 1_000), 0, "{step}");
            assert_eq!(shared.clock_at(stepped), stepped, "{step}");
        }
        let last = first - hour;
        for look in 1..=10 {
            let stood = shared.looked(last, hour);
            assert_eq!(stood, look * second);
            assert!(stood <= timeout, "found stopped at look {look}");
        }
        assert!(shared.looked(last, hour) > timeout, "the eleventh look");
        assert_eq!(shared.looked(last, -5), 11 * second, "never younger");
        assert_eq!(
            super::Shared::new(0, first, -hour, None).clock_at(first),
            first
        );
    }

    /// A driver on a directory of its own for a test of the client's watch.
    fn watch_test_driver(test: &str) -> (std::path::PathBuf, cavalry_driver::Driver) {
        let dir = std::env::temp_dir().join(format!(
            "cavalry-client-conductor-{test}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let driver = cavalry_driver::Driver::start(&dir, dir.join("log")).expect("the driver");
        (dir, driver)
    }

    /// The value of the counter `client.conductor_parks_overdue` that client
    /// `client_id` added in the driver's counters file, when it has added one.
    fn conductor_parks_overdue(dir: &std::path::Path, client_id: i64) -> Option<i64> {
        let counters = cavalry_shm::counters::CountersReader::open(dir).expect("the counters");
        (0..counters.capacity()).find_map(|id| match counters.record(id) {
            Ok(Some(fields))
                if fields.type_id()
                    == cavalry_shm::counters::generated::CLIENT_CONDUCTOR_PARKS_OVERDUE.0
                    && fields.key()[..8] == client_id.to_le_bytes() =>
            {
                Some(counters.read(id).expect("its value"))
            }
            _ => None,
        })
    }

    /// Waits for `what`, or panics with `failure` after 20 s.
    fn wait_within<T>(failure: &str, mut what: impl FnMut() -> Option<T>) -> T {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            if let Some(found) = what() {
                return found;
            }
            assert!(std::time::Instant::now() < deadline, "{failure}");
            std::thread::park_timeout(std::time::Duration::from_millis(10));
        }
    }

    /// A client whose conductor is slow must not store an ended image's position into
    /// the record of the image that came next (work item 506; invariant 1). The driver
    /// frees an image's position record when it sends `unavailable image`, and gives
    /// the record out again after the counter reuse timeout, 1 s. The subscriber's
    /// thread stores its position after each poll until its conductor has handed it
    /// the event. Here the conductor is held across one publication's end and the next
    /// one's start, for longer than that timeout, while the subscriber's thread polls
    /// as an application does. The next image's position must stay where that image
    /// joined, 0, until the subscriber reads it, and its publisher must be held at its
    /// window: a position ahead of the reader lets the publisher write over what the
    /// reader has not read.
    #[test]
    fn a_slow_conductor_does_not_store_an_ended_images_position_into_the_next_images_record() {
        use cavalry_shm::counters::generated::{PUBLICATION_LIMIT, SUBSCRIPTION_POSITION};
        const STREAM: i32 = 5062;
        const CHANNEL: &str = "cavalry:ipc";
        // Four terms of the driver's 64 MiB, in messages of 1,024 bytes with their
        // headers: an end position that is two terms and more past a new image's 0.
        const FIRST: usize = 4 * 64 * 1024;
        let (dir, driver) = watch_test_driver("stray-store-next-image");
        let counters = cavalry_shm::counters::CountersReader::open(&dir).expect("the counters");
        let records_of = |type_id: i32| -> Vec<u32> {
            (0..counters.capacity())
                .filter(|id| {
                    counters
                        .record(*id)
                        .ok()
                        .flatten()
                        .is_some_and(|fields| fields.type_id() == type_id)
                })
                .collect()
        };
        let offer_all = |publication: &mut crate::Publication, count: usize| -> usize {
            let mut offered = 0;
            for _ in 0..count {
                let deadline = std::time::Instant::now() + std::time::Duration::from_millis(200);
                loop {
                    match publication.offer(&[7u8; 992]) {
                        Ok(_) => {
                            offered += 1;
                            break;
                        }
                        Err(crate::Offer::AdminAction) => {}
                        // Held at its limit for 200 ms with nobody reading: that is
                        // as far as the publisher is let write.
                        Err(crate::Offer::BackPressured) => {
                            if std::time::Instant::now() >= deadline {
                                return offered;
                            }
                            std::hint::spin_loop();
                        }
                        Err(other) => panic!("{other}"),
                    }
                }
            }
            offered
        };

        super::WATCH_FOR_TEST.set(Some(None));
        let mut publisher = crate::Cavalry::connect_to(&dir).expect("the publisher connects");
        let hold = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        super::HOLD_FOR_TEST.set(Some(std::sync::Arc::clone(&hold)));
        let mut subscriber = crate::Cavalry::connect_to(&dir).expect("the subscriber connects");
        super::HOLD_FOR_TEST.set(None);
        super::WATCH_FOR_TEST.set(None);
        let mut subscription = subscriber
            .add_subscription("cavalry:ipc", STREAM)
            .expect("the subscription");

        // The first publication, all read.
        let mut first = publisher
            .add_publication(CHANNEL, STREAM)
            .expect("the first");
        let mut read = 0usize;
        let mut offered = 0usize;
        while offered < FIRST {
            offered += offer_all(&mut first, 64);
            read += subscription.poll(|_, _| {}, 256).expect("polls");
        }
        wait_within("the subscriber did not read the first publication", || {
            read += subscription.poll(|_, _| {}, 256).expect("polls");
            (read == FIRST).then_some(())
        });
        let record = *records_of(SUBSCRIPTION_POSITION.0)
            .first()
            .expect("the image's position");
        let end = counters.read(record).expect("the position");
        assert_eq!(
            usize::try_from(end),
            Ok(FIRST * 1024),
            "the first image's position at its end"
        );

        // The conductor is held; the first publication ends; the driver frees the
        // record; the subscriber's thread polls on, as it would.
        //
        // A held conductor sends no keepalive. So the hold, from here to its release
        // below, must stay under the client liveness timeout, 10 s
        // (`cavalry_driver::spec::CLIENT_LIVENESS_TIMEOUT`). Past it the driver times
        // the subscriber's client out, and the test fails with its report. The hold
        // spans four things: the driver's free of the record, the counter reuse timeout
        // and 200 ms, 300 ms of polls, and the publisher's fill. The free waits out no
        // publication linger, because the subscriber has read to the end. The whole
        // test runs in about 2.2 s on the Linux runner.
        hold.store(true, std::sync::atomic::Ordering::Release);
        first.close().expect("the first publication closes");
        wait_within("the driver did not free the first image's position", || {
            subscription.poll(|_, _| {}, 16).expect("polls");
            counters
                .record(record)
                .ok()
                .flatten()
                .is_none()
                .then_some(())
        });
        let freed = std::time::Instant::now();
        while freed.elapsed()
            < cavalry_driver::spec::COUNTER_REUSE_TIMEOUT + std::time::Duration::from_millis(200)
        {
            subscription.poll(|_, _| {}, 16).expect("polls");
        }

        // The next publication on the stream. The record that was freed is held for the
        // subscriber, whose thread has not said that it is done with it: the next
        // image's position is in another record, and the held one is no counter to a
        // reader and is counted in `counters.held`.
        let held = || {
            counters
                .read(cavalry_shm::counters::generated::COUNTERS_HELD.record())
                .expect("counters.held")
        };
        assert_eq!(
            held(),
            1,
            "the ended image's position is held for its writer"
        );
        let mut second = publisher
            .add_publication(CHANNEL, STREAM)
            .expect("the second");
        let next = wait_within("the next image's position was not allocated", || {
            let positions = records_of(SUBSCRIPTION_POSITION.0);
            (positions.len() == 1).then(|| positions[0])
        });
        assert_ne!(
            next, record,
            "the record the subscriber's thread still stores into went to the next image"
        );
        let record = next;
        let limit = *records_of(PUBLICATION_LIMIT.0).first().expect("its limit");
        // The subscriber's thread polls its old image on: its conductor is held, so it
        // has not been told that the image ended.
        let mut seen = vec![counters.read(record).expect("the position")];
        let polled = std::time::Instant::now();
        while polled.elapsed() < std::time::Duration::from_millis(300) {
            subscription.poll(|_, _| {}, 16).expect("polls");
            let value = counters.read(record).expect("the position");
            if seen.last() != Some(&value) {
                seen.push(value);
            }
        }
        let window_limit = counters.read(limit).expect("the limit");
        // What the publisher is let write while the subscriber has read nothing of the
        // new image.
        let written = offer_all(&mut second, 2 * FIRST);

        // The conductor goes on: the subscriber takes the new image and reads it.
        hold.store(false, std::sync::atomic::Ordering::Release);
        let mut delivered = 0usize;
        let mut fault = None;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while delivered < written && fault.is_none() && std::time::Instant::now() < deadline {
            match subscription.poll(|_, _| {}, 256) {
                Ok(count) => delivered += count,
                Err(error) => fault = Some(format!("{error:?}")),
            }
        }
        let report = format!(
            "the next image's position record {record} read {seen:?} while the subscriber had \
             read nothing of it (the first image ended at {end}); its publisher's limit was \
             {window_limit} and it wrote {written} messages of 1,024 bytes into terms of 64 MiB; \
             the subscriber then read {delivered} of them, fault {fault:?}"
        );
        assert_eq!(seen, vec![0], "{report}");
        assert_eq!(
            window_limit,
            i64::from(cavalry_driver::spec::IPC_PUBLICATION_WINDOW),
            "the publisher is held at its window while nothing is read: {report}"
        );
        assert_eq!(written * 1024, 32 * 1024 * 1024, "{report}");
        assert_eq!(delivered, written, "{report}");
        assert!(fault.is_none(), "{report}");
        // The subscriber's thread has polled since its conductor went on: it took the
        // ended image out and stored its release word, and the driver let the record go.
        wait_within("the ended image's record was not let go", || {
            subscription.poll(|_, _| {}, 16).expect("polls");
            (held() == 0).then_some(())
        });

        drop(second);
        drop(subscription);
        subscriber.close().expect("the subscriber closes");
        publisher.close().expect("the publisher closes");
        driver.close().expect("the driver closes");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A client's watch ends a park of its conductor that outlived its timeout, and
    /// the client counts it where `doctor` reads it (ADR 0177). The conductor's first
    /// park lasts an hour here, which stands for the park whose timeout never comes.
    /// Until it is ended the client has no counter for it. The watch unparks the
    /// conductor, which adds the client's counter and stores 1 in it: only a conductor
    /// that went on can do either. The count stays 1, and the client takes a command
    /// as before.
    #[test]
    fn the_watch_ends_the_conductors_park_and_the_conductor_counts_it_in_its_own_counter() {
        let (dir, driver) = watch_test_driver("watch-ends-conductor");
        super::WATCH_FOR_TEST.set(Some(Some(None)));
        super::PARK_FOR_TEST.set(Some(HOUR));
        super::PARK_FOR_TEST_ONCE.set(true);
        let mut client = crate::Cavalry::connect_to(&dir).expect("connects");
        super::WATCH_FOR_TEST.set(None);
        super::PARK_FOR_TEST.set(None);
        super::PARK_FOR_TEST_ONCE.set(false);
        let client_id = client.client_id();
        assert_eq!(
            conductor_parks_overdue(&dir, client_id),
            None,
            "no counter before a park was overdue"
        );
        wait_within(
            "the watch did not end the conductor's park, or the conductor did not count it",
            || (conductor_parks_overdue(&dir, client_id) == Some(1)).then_some(()),
        );
        // The conductor parks as it should from here on, so the count stands: a count
        // taken at every look, or a conductor still held, would move it.
        std::thread::park_timeout(std::time::Duration::from_millis(500));
        assert_eq!(
            conductor_parks_overdue(&dir, client_id),
            Some(1),
            "one park, counted once"
        );
        let publication = client
            .add_publication("cavalry:ipc", 2413)
            .expect("the client takes a command after its conductor was woken");
        drop(publication);
        client.close().expect("closes");
        // The driver frees it when it reads the client's close, a duty cycle later.
        wait_within(
            "the driver did not free the client's counter at its close",
            || {
                conductor_parks_overdue(&dir, client_id)
                    .is_none()
                    .then_some(())
            },
        );
        driver.close().expect("the driver closes");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A client's conductor ends the park of its watch when that outlived its timeout,
    /// and counts it once (ADR 0177). The watch's first park lasts an hour here, and
    /// the conductor is not held: a watch that is parked counts nothing, so the count
    /// is the conductor's.
    #[test]
    fn the_conductor_ends_its_watchs_park_and_counts_it_once() {
        let (dir, driver) = watch_test_driver("conductor-ends-watch");
        super::WATCH_FOR_TEST.set(Some(Some(Some(HOUR))));
        let client = crate::Cavalry::connect_to(&dir).expect("connects");
        super::WATCH_FOR_TEST.set(None);
        let client_id = client.client_id();
        wait_within("the conductor did not end its watch's park", || {
            (conductor_parks_overdue(&dir, client_id) == Some(1)).then_some(())
        });
        std::thread::park_timeout(std::time::Duration::from_millis(500));
        assert_eq!(conductor_parks_overdue(&dir, client_id), Some(1));
        client.close().expect("closes");
        driver.close().expect("the driver closes");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A driver with no counter left refuses the conductor's own (ADR 0177). The park
    /// was ended all the same, and the conductor asks once: it does not ask again, and
    /// it does not spin or wait on the refusal. A second client first adds counters
    /// until the driver refuses one. Then a client whose conductor's first park lasts
    /// an hour connects; its watch ends the park, and its conductor's `add counter` is
    /// refused. The driver's two counters of a refused add move by one between them
    /// and stay there, the client has no counter, and it takes a command as before.
    #[test]
    fn a_driver_with_no_counter_left_refuses_the_conductors_own_and_is_asked_once() {
        let (dir, driver) = watch_test_driver("watch-no-counter-left");
        let refusals = |dir: &std::path::Path| {
            let counters = cavalry_shm::counters::CountersReader::open(dir).expect("counters");
            [
                cavalry_shm::counters::generated::DRIVER_REGISTRY_FULL,
                cavalry_shm::counters::generated::COUNTERS_ALLOCATION_FAILED,
            ]
            .into_iter()
            .map(|id| counters.read(id.record()).expect("a static counter"))
            .sum::<i64>()
        };
        super::WATCH_FOR_TEST.set(Some(None));
        let mut filler = crate::Cavalry::connect_to(&dir).expect("the filling client");
        let mut held = Vec::new();
        for key in 0i32.. {
            match filler.add_counter(
                cavalry_shm::counters::generated::CLUSTER_COMMIT_POSITION.0,
                &key.to_le_bytes(),
                "cluster.commit_position filler",
            ) {
                Ok(counter) => held.push(counter),
                Err(_) => break,
            }
            assert!(key < 100_000, "the driver refuses a counter at some count");
        }
        let before = refusals(&dir);

        super::WATCH_FOR_TEST.set(Some(Some(None)));
        super::PARK_FOR_TEST.set(Some(HOUR));
        super::PARK_FOR_TEST_ONCE.set(true);
        let mut client = crate::Cavalry::connect_to(&dir).expect("connects");
        super::WATCH_FOR_TEST.set(None);
        super::PARK_FOR_TEST.set(None);
        super::PARK_FOR_TEST_ONCE.set(false);
        let client_id = client.client_id();
        wait_within("the conductor did not ask for its counter", || {
            (refusals(&dir) == before + 1).then_some(())
        });
        std::thread::park_timeout(std::time::Duration::from_millis(500));
        assert_eq!(refusals(&dir), before + 1, "asked once, and not again");
        assert_eq!(conductor_parks_overdue(&dir, client_id), None);
        let publication = client
            .add_publication("cavalry:ipc", 2414)
            .expect("the client takes a command after the refusal");
        drop(publication);
        client.close().expect("closes");
        drop(held);
        filler.close().expect("the filling client closes");
        driver.close().expect("the driver closes");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A close does not wait on the conductor's park to time out (ADR 0171). The
    /// conductor's backoff parks for an hour here, which stands for the park whose
    /// timeout never comes, and the client has no watch, so `close` returns in time
    /// only if it unparks the conductor's thread after it stores the closed state.
    /// A client with no watch adds no counter.
    #[test]
    fn close_ends_the_conductor_though_its_park_would_not_time_out() {
        let dir = std::env::temp_dir().join(format!(
            "cavalry-client-conductor-close-unparks-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let driver = cavalry_driver::Driver::start(&dir, dir.join("log")).expect("the driver");
        super::WATCH_FOR_TEST.set(Some(None));
        super::PARK_FOR_TEST.set(Some(std::time::Duration::from_secs(3600)));
        let client = crate::Cavalry::connect_to(&dir).expect("connects");
        super::WATCH_FOR_TEST.set(None);
        super::PARK_FOR_TEST.set(None);
        let client_id = client.client_id();
        // Long enough for the conductor to spend its spins and yields and park, and for
        // a watch, had there been one, to have ended that park.
        std::thread::park_timeout(std::time::Duration::from_millis(600));
        assert_eq!(conductor_parks_overdue(&dir, client_id), None);
        let (closed, close) = std::sync::mpsc::channel();
        let closer = std::thread::spawn(move || {
            let _ = closed.send(client.close());
        });
        let result = close
            .recv_timeout(std::time::Duration::from_secs(20))
            .expect("close returned: the conductor stayed parked, so the close did not unpark it");
        result.expect("closes");
        closer.join().expect("the closing thread ended");
        driver.close().expect("the driver closes");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The conductor stores a release word by a record's id only into a record that is
    /// the client's to release: one that holds no counter, which the driver has freed
    /// and holds, or one that is still the image's own. Into a record that holds
    /// another counter it stores nothing: that record is another owner's, and its
    /// word would let the driver give it away under its writer (ADR 0179).
    #[test]
    fn the_conductor_releases_by_id_only_a_record_that_is_the_images_or_holds_no_counter() {
        use cavalry_shm::counters::CountersFile;
        use cavalry_shm::counters::generated::PUBLICATION_LIMIT;
        let dir = std::env::temp_dir().join(format!(
            "cavalry-client-conductor-release-by-id-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the directory");
        let mut file = CountersFile::create(&dir, 256).expect("the counters file");
        let writer = CountersWriter::open(&dir).expect("a client's mapping");
        let (image, session) = (41i64, 7i32);
        let mut key = [0u8; 16];
        key[..8].copy_from_slice(&image.to_le_bytes());
        key[8..12].copy_from_slice(&session.to_le_bytes());
        let mut allocate = |type_id, key: &[u8]| {
            file.allocate(type_id, key, "a counter")
                .expect("a record")
                .id()
        };
        let own = allocate(SUBSCRIPTION_POSITION, &key);
        let held = allocate(SUBSCRIPTION_POSITION, &key);
        let other_image = allocate(SUBSCRIPTION_POSITION, &[9u8; 16]);
        let other_type = allocate(PUBLICATION_LIMIT, &key);
        file.hold(held).expect("held");

        for record in [own, held, other_image, other_type] {
            assert!(!file.released(record).expect("a record"));
            super::release_unheld(&writer, record, image, session);
        }
        assert!(file.released(own).expect("a record"), "the image's own");
        assert!(
            file.released(held).expect("a record"),
            "freed and held for this client"
        );
        assert!(
            !file.released(other_image).expect("a record"),
            "another image's position is another owner's"
        );
        assert!(
            !file.released(other_type).expect("a record"),
            "and so is a counter of another kind"
        );
        super::release_unheld(&writer, 100_000, image, session);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What [`announced`] makes of an `available image`, against a real driver's
    /// directory: the image when its log and its position counter are there; `gone`
    /// when the log is not there, or the record holds no counter, or another image's
    /// by its key; and `corrupt` only when a check fails, a record id no counters file
    /// has or a log that is there and is no log (ADR 0078).
    #[test]
    fn an_announced_image_is_its_log_and_counter_or_gone_and_corrupt_only_on_a_failed_check() {
        let dir = std::env::temp_dir().join(format!(
            "cavalry-client-conductor-announced-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let driver = cavalry_driver::Driver::start(&dir, dir.join("log")).expect("the driver");
        let mut client = crate::Cavalry::connect_to(&dir).expect("connects");
        let subscription = client
            .add_subscription("cavalry:ipc", 2412)
            .expect("a subscription");
        let publication = client
            .add_publication("cavalry:ipc", 2412)
            .expect("a publication");
        let (image, session) = (publication.registration_id(), publication.session_id());
        let counters = CountersWriter::open(&dir).expect("the counters file opens");
        let capacity = counters.capacity();
        // The image's position counter, found by its type and its key's first field.
        let position = |counters: &CountersWriter| {
            (0..capacity).find(|id| {
                matches!(counters.record(*id), Ok(Some(fields))
                    if fields.type_id() == SUBSCRIPTION_POSITION.0
                        && fields.key()[..8] == image.to_le_bytes())
            })
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let record = loop {
            if let Some(record) = position(&counters) {
                break i32::try_from(record).expect("a counter id");
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the driver made the image"
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        };
        let free = (0..capacity)
            .rev()
            .find(|id| matches!(counters.record(*id), Ok(None)))
            .and_then(|id| i32::try_from(id).ok())
            .expect("a record with no counter");
        let log = (LogDirectory::Publications, image);
        let of = |correlation_id, session_id, record, log| {
            announced(
                &dir,
                (&counters, &Arc::new(super::Shared::new(0, 0, 0, None))),
                correlation_id,
                session_id,
                record,
                log,
                String::new(),
            )
        };
        let gone = |made: Result<ImageEvent, Closed>| matches!(made, Ok(ImageEvent::Gone { session_id }) if session_id == session);

        assert!(matches!(
            of(image, session, record, log),
            Ok(ImageEvent::Available { correlation_id, session_id, .. })
                if correlation_id == image && session_id == session
        ));
        // Gone: no log by that name; a record that holds no counter; and a record
        // that holds a counter whose key names another image, or another session.
        let no_log = (LogDirectory::Publications, image + 1_000_000);
        assert!(gone(of(image, session, record, no_log)));
        assert!(gone(of(image, session, free, log)));
        assert!(gone(of(image + 1, session, record, log)));
        assert!(matches!(
            of(image, session.wrapping_add(1), record, log),
            Ok(ImageEvent::Gone { .. })
        ));
        // Corrupt: a record id no counters file has, and a log that is there and is
        // no log.
        assert_eq!(of(image, session, -1, log).err(), Some(Closed::Corrupt));
        let past = i32::try_from(capacity).expect("a capacity");
        assert_eq!(of(image, session, past, log).err(), Some(Closed::Corrupt));
        std::fs::write(dir.join("publications/999999.logbuffer"), b"not a log").expect("a file");
        let not_a_log = (LogDirectory::Publications, 999_999);
        assert_eq!(
            of(image, session, record, not_a_log).err(),
            Some(Closed::Corrupt)
        );

        // The look after the open (ADR 0186): with the client's lock file where it was
        // made, the image is handed out; once its `clients/` was removed and made
        // again, as a driver that starts does, the same log is not, and the client is
        // closed with `client-timeout`.
        let locks = dir.with_extension("locks");
        let _ = std::fs::remove_dir_all(&locks);
        std::fs::create_dir_all(locks.join("clients")).expect("a directory of locks");
        let handle = cavalry_shm::client_lock::ClientsDir::open(&locks).expect("the handle");
        let lock = crate::owned::ClientLock::take(&handle, 1).expect("the lock");
        let shared = Arc::new(super::Shared::new(0, 0, 0, Some(lock)));
        let looked = |shared: &Arc<super::Shared>| {
            announced(
                &dir,
                (&counters, shared),
                image,
                session,
                record,
                log,
                String::new(),
            )
        };
        assert!(matches!(looked(&shared), Ok(ImageEvent::Available { .. })));
        assert_eq!(shared.closed(), None);
        std::fs::remove_dir_all(locks.join("clients")).expect("removed");
        std::fs::create_dir(locks.join("clients")).expect("made again");
        assert_eq!(looked(&shared).err(), Some(Closed::ClientTimeout));
        assert_eq!(shared.closed(), Some(Closed::ClientTimeout));
        let _ = std::fs::remove_dir_all(&locks);

        drop(subscription);
        drop(publication);
        drop(client);
        drop(driver);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A replay registration and the handle's half of its end.
    fn replay(replay_session_id: i64) -> (ReplayRegistration, Arc<ReplayEnd>) {
        let end = Arc::new(ReplayEnd::new());
        (
            ReplayRegistration {
                replay_session_id,
                end: Arc::clone(&end),
            },
            end,
        )
    }

    /// The full case first (CLAUDE.md, gate 3): the registry at its capacity with every
    /// replay live and every handle held refuses the next and marks it, and an end
    /// stored or a handle dropped frees a place at the next admission, so that a client
    /// that keeps the handles of ended replays is never refused.
    #[test]
    fn a_full_replay_registry_sweeps_then_refuses_and_an_end_frees_a_place() {
        let capacity = MAX_REPLAYS + 1;
        let mut registry = ReplayRegistry::with_capacity(capacity);
        let mut held = Vec::with_capacity(capacity);
        for id in 0..capacity as i64 {
            let (registration, end) = replay(id);
            assert!(registry.admit(registration));
            held.push(end);
        }
        assert_eq!(registry.len(), capacity);

        // Full, every replay live and every handle held: the next is refused and
        // marked, which `start_replay` turns into `replays-full`.
        let over = capacity as i64;
        let (refused, end) = replay(over);
        assert!(!registry.admit(refused));
        assert!(end.refused());
        assert!(registry.end(over).is_none());
        assert_eq!(registry.len(), capacity);

        // One replay ended, its handle kept: the admission sweeps it and the new one
        // takes its place, admitted and not marked.
        registry.end(0).expect("registered").set(640, 0);
        let (admitted, end) = replay(over + 1);
        assert!(registry.admit(admitted));
        assert!(!end.refused());
        assert!(registry.end(0).is_none());
        assert!(registry.end(over + 1).is_some());
        assert_eq!(registry.len(), capacity);

        // One handle dropped: the same.
        drop(held.swap_remove(1));
        let (admitted, end) = replay(over + 2);
        assert!(registry.admit(admitted));
        assert!(!end.refused());
        assert!(registry.end(1).is_none());
        assert_eq!(registry.len(), capacity);

        // The cycle's sweep forgets an ended replay without waiting for an admission.
        registry.end(2).expect("registered").set(64, 1);
        assert_eq!(registry.sweep(), 1);
        assert!(registry.end(2).is_none());
        assert_eq!(registry.sweep(), 0);
    }

    /// A recording registration and the handle's half of its stop.
    fn recording(correlation_id: i64) -> (RecordingRegistration, Arc<RecordingStop>) {
        let stop = Arc::new(RecordingStop::new());
        (
            RecordingRegistration {
                correlation_id,
                stop: Arc::clone(&stop),
                armed: None,
            },
            stop,
        )
    }

    /// The second answer to an armed `start recording` is its handle's, not the pending
    /// command's: the registration that read `operation success` takes the `recording
    /// ready` or the `error` that names its correlation id next, even while the user's
    /// thread still names that id as pending, and a `start_recording` registration,
    /// with no place for a second answer, never does.
    #[test]
    fn an_armed_recordings_second_answer_goes_to_its_handle() {
        let mut registry = RecordingRegistry::with_capacity(4);
        let encode = |event: Event<'_>| {
            let mut buffer = [0u8; 256];
            let length = event.write(&mut buffer).expect("the event encodes");
            (event.event_type() as i32, buffer[..length].to_vec())
        };
        let ready = |correlation_id| {
            encode(Event::RecordingReady {
                correlation_id,
                recording_id: 7,
                session_id: 3,
                recording_position_counter_id: 200,
                recording_synced_position_counter_id: 201,
            })
        };

        let stop = Arc::new(RecordingStop::new());
        let (producer, mut answers) = spsc::queue::<Response>(1);
        assert!(registry.admit(RecordingRegistration {
            correlation_id: 40,
            stop: Arc::clone(&stop),
            armed: Some(producer),
        }));
        // Before `operation success`, `recording ready` under the pending id is the
        // command's one answer: the driver started the recording at once.
        let (type_id, message) = ready(40);
        assert!(!registry.awaits(40));
        assert!(matches!(
            event(
                5,
                40,
                &|id| registry.awaits(id),
                &mut holds_every,
                type_id,
                &message
            ),
            Ok(Outcome::Answer(Response::RecordingReady { .. }))
        ));
        // `operation success` arms it. The image arrives before the user's thread has
        // cleared its pending id: the answer is the handle's all the same.
        registry.armed(40);
        assert!(registry.awaits(40));
        let outcome = event(
            5,
            40,
            &|id| registry.awaits(id),
            &mut holds_every,
            type_id,
            &message,
        );
        let Ok(Outcome::ArmedAnswer(response)) = outcome else {
            panic!("the second answer was read as {outcome:?}");
        };
        registry.answer(response.clone());
        assert_eq!(answers.poll(), Some(response));
        assert!(!registry.awaits(40), "answered twice, and no third time");
        // The registration follows the recording the second answer named.
        registry
            .stop(7)
            .expect("bound by the second answer")
            .set(4096);
        assert_eq!(stop.get(), Some(4096));

        // An armed recording dropped, or one whose start failed: `error` under the
        // arming id goes to the handle and ends the registration, with nothing pending.
        let dropped_stop = Arc::new(RecordingStop::new());
        let (producer, mut answers) = spsc::queue::<Response>(1);
        assert!(registry.admit(RecordingRegistration {
            correlation_id: 41,
            stop: Arc::clone(&dropped_stop),
            armed: Some(producer),
        }));
        registry.armed(41);
        let before = registry.len();
        let (type_id, message) = encode(Event::Error {
            offending_correlation_id: 41,
            error_code: 20,
            error_message: b"the stream's last subscription is gone",
        });
        let outcome = event(
            5,
            NO_PENDING,
            &|id| registry.awaits(id),
            &mut holds_every,
            type_id,
            &message,
        );
        let Ok(Outcome::ArmedAnswer(response)) = outcome else {
            panic!("the second answer was read as {outcome:?}");
        };
        registry.answer(response);
        assert!(matches!(
            answers.poll(),
            Some(Response::Error {
                correlation_id: 41,
                code: 20,
                ..
            })
        ));
        assert_eq!(registry.len(), before - 1);

        // `start_recording` registers no place for a second answer: `operation
        // success` under its id arms nothing here, and a later event that names the id
        // is nobody's.
        let (plain, _plain_stop) = recording(42);
        assert!(registry.admit(plain));
        registry.armed(42);
        assert!(!registry.awaits(42));
        let (type_id, message) = ready(42);
        assert_eq!(
            event(
                5,
                NO_PENDING,
                &|id| registry.awaits(id),
                &mut holds_every,
                type_id,
                &message
            ),
            Ok(Outcome::Nothing)
        );
    }

    /// The full case first (CLAUDE.md, gate 3): the registry at its capacity with every
    /// recording live and every handle held refuses the next and marks it; a stop
    /// stored or a handle dropped frees a place at the next admission; a registration
    /// follows a recording only once `recording ready` has bound its id, and a stop for
    /// a recording this client does not follow finds nothing.
    #[test]
    fn a_full_recording_registry_sweeps_then_refuses_and_a_stop_frees_a_place() {
        let capacity = RECORDING_REGISTRY;
        let mut registry = RecordingRegistry::with_capacity(capacity);
        let mut held = Vec::with_capacity(capacity);
        for id in 0..capacity as i64 {
            let (registration, stop) = recording(1_000 + id);
            assert!(registry.admit(registration));
            // `recording ready` gives the command's registration its recording id.
            registry.bind(1_000 + id, id);
            held.push(stop);
        }
        assert_eq!(registry.len(), capacity);

        // Full, every recording live and every handle held: the next is refused and
        // marked, which `start_recording` turns into an error.
        let over = capacity as i64;
        let (refused, stop) = recording(1_000 + over);
        assert!(!registry.admit(refused));
        assert!(stop.refused());
        assert_eq!(registry.len(), capacity);

        // A stop is stored for the recording it names and for no other; one this
        // client does not follow, and the id of none, find nothing.
        registry.stop(0).expect("followed").set(640);
        assert_eq!(held[0].get(), Some(640));
        assert_eq!(held[1].get(), None);
        assert!(registry.stop(over + 7).is_none());
        assert!(registry.stop(-1).is_none());

        // The stopped recording's place goes to the next admission, its handle kept.
        let (admitted, stop) = recording(1_000 + over + 1);
        assert!(registry.admit(admitted));
        assert!(!stop.refused());
        assert!(registry.stop(0).is_none());
        assert_eq!(registry.len(), capacity);
        // Not bound yet, it follows no recording: a stop that names another's id, or
        // an id it has not been given, is not stored in it.
        assert!(registry.stop(over + 1).is_none());
        registry.bind(1_000 + over + 1, over + 1);
        registry.stop(over + 1).expect("bound").set(64);
        assert_eq!(stop.get(), Some(64));

        // A handle dropped, a refused command's among them: the cycle's sweep forgets
        // it without waiting for an admission, with the stop just stored.
        drop(held.swap_remove(1));
        assert_eq!(registry.sweep(), 2);
        assert!(registry.stop(1).is_none());
        assert_eq!(registry.sweep(), 0);
        assert_eq!(registry.len(), capacity - 2);
    }

    /// The subscription's side of a registration: its halves of the two queues, and the
    /// word its `remove subscription`'s correlation id is stored in. Dropped as it is,
    /// it is an `add subscription` that returned an error, the driver's refusal or no
    /// answer: the halves go, and no removal is sent. A subscription that was handed
    /// out goes by [`Side::remove`] or [`Side::remove_unsent`].
    struct Side {
        incoming: spsc::Consumer<ImageEvent>,
        retired: spsc::Producer<Retired>,
        removal: Arc<AtomicI64>,
    }

    impl Side {
        /// What a subscription's drop does (`Subscription::remove`): the removal's
        /// correlation id stored before the command goes, then the halves dropped with
        /// the handle.
        fn remove(self, correlation_id: i64) {
            self.removal.store(correlation_id, Ordering::Release);
            drop(self);
        }

        /// The same, for a subscription whose removal could not be written.
        fn remove_unsent(self) {
            self.removal
                .store(crate::subscription::REMOVAL_NOT_SENT, Ordering::Release);
            drop(self);
        }
    }

    /// A registration and the subscription's side of it.
    fn registration(registration_id: i64) -> (Registration, Side) {
        let (images, incoming) = spsc::queue::<ImageEvent>(2);
        let (retired, retired_consumer) = spsc::queue::<Retired>(2);
        let removal = Arc::new(AtomicI64::new(crate::subscription::NOT_REMOVED));
        (
            Registration {
                registration_id,
                images,
                retired: retired_consumer,
                removal: Arc::clone(&removal),
                refusals: Arc::new(crate::subscription::Refusals::new()),
                answered: false,
            },
            Side {
                incoming,
                retired,
                removal,
            },
        )
    }

    /// The registry at its capacity. It is full so only against a driver past its own
    /// bound (`SUBSCRIPTION_REGISTRY`), and the refusal is for that case: a registration
    /// past the capacity is refused, and its subscription sees the refusal. A place is
    /// freed by an add whose halves went with no removal, at the admission's sweep, and
    /// by the driver's answer to a removal, but not by the removal itself.
    #[test]
    fn a_full_registry_sweeps_then_refuses_and_its_subscription_sees_the_refusal() {
        let mut registry = Registry::new();
        let mut held = Vec::with_capacity(SUBSCRIPTION_REGISTRY);
        for id in 0..SUBSCRIPTION_REGISTRY as i64 {
            let (registration, side) = registration(id);
            assert!(registry.admit(registration));
            held.push(side);
        }
        assert_eq!(registry.len(), SUBSCRIPTION_REGISTRY);

        // Full, with every subscription alive: the next is refused, and its
        // subscription's halves see their peer dropped, which `add subscription` reports.
        let over = SUBSCRIPTION_REGISTRY as i64;
        let (refused, side) = registration(over);
        assert!(!registry.admit(refused));
        assert!(side.incoming.peer_dropped());
        assert!(side.retired.peer_dropped());
        assert!(registry.get(over).is_none());
        assert_eq!(registry.len(), SUBSCRIPTION_REGISTRY);

        // A subscription removed, its removal on its way: the admission's sweep keeps
        // its registration, which waits for the driver's answer, so the next is refused.
        held.swap_remove(0).remove(5000);
        let (waits, side) = registration(over + 1);
        assert!(!registry.admit(waits));
        assert!(side.incoming.peer_dropped());
        assert!(registry.get(0).is_some());

        // The answer forgets it, and the next takes its place.
        assert!(registry.removed(5000));
        let (admitted, side) = registration(over + 2);
        assert!(registry.admit(admitted));
        assert!(!side.incoming.peer_dropped());
        held.push(side);
        assert_eq!(registry.len(), SUBSCRIPTION_REGISTRY);

        // An add that returned an error after its registration was admitted, then
        // another added before any cycle swept: the admission sweeps first, and the
        // new one takes the place.
        drop(held.pop());
        let (admitted, side) = registration(over + 3);
        assert!(registry.admit(admitted));
        assert!(!side.incoming.peer_dropped());
        assert!(registry.get(over + 2).is_none());
        assert!(registry.get(over + 3).is_some());
        assert_eq!(registry.len(), SUBSCRIPTION_REGISTRY);
    }

    /// The case of `SUBSCRIPTION_REGISTRY`: a client at the driver's bound removes a
    /// subscription and adds another at once. The conductor admits the add at the start
    /// of its next cycle, before that cycle's events, so before the driver's answer to
    /// the removal, while the removal's registration waits for it. The add is admitted,
    /// as the driver, which reads the removal first, admits it; the removal's answer
    /// then takes the registry back to the bound. A client that replaces its
    /// subscriptions one at a time so is never refused.
    #[test]
    fn a_registry_at_the_drivers_bound_admits_an_add_while_a_removal_waits_for_its_answer() {
        let mut registry = Registry::new();
        let mut held = Vec::with_capacity(MAX_SUBSCRIPTIONS);
        for id in 0..MAX_SUBSCRIPTIONS as i64 {
            let (registration, side) = registration(id);
            assert!(registry.admit(registration));
            held.push(side);
        }
        for round in 0..4i64 {
            // The oldest subscription dropped: its removal is on its way.
            let removal = 10_000 + round;
            held.remove(0).remove(removal);
            // The next cycle: its sweep, then its admissions, then its events.
            assert_eq!(registry.sweep(), 0, "kept until the driver has answered");
            let added = MAX_SUBSCRIPTIONS as i64 + round;
            let (registration, side) = registration(added);
            assert!(
                registry.admit(registration),
                "round {round}: an add the driver admits is admitted here, with {} \
                 registrations held, one of them a removal on its way",
                registry.len()
            );
            assert!(!side.incoming.peer_dropped());
            assert!(!side.retired.peer_dropped());
            assert!(registry.get(added).is_some());
            assert!(
                registry
                    .get(round)
                    .expect("the removed one waits for its answer")
                    .images
                    .peer_dropped()
            );
            assert_eq!(registry.len(), MAX_SUBSCRIPTIONS + 1);
            assert!(registry.removed(removal));
            assert!(registry.get(round).is_none());
            assert_eq!(registry.len(), MAX_SUBSCRIPTIONS);
            held.push(side);
        }
    }

    #[test]
    fn a_sweep_forgets_a_registration_whose_subscription_is_gone() {
        let mut registry = Registry::with_capacity(4);
        let (first, first_side) = registration(1);
        let (second, _second_side) = registration(2);
        assert!(registry.admit(first));
        assert!(registry.admit(second));
        drop(first_side);
        assert_eq!(registry.sweep(), 1);
        assert!(registry.get(1).is_none());
        assert!(registry.get(2).is_some());
        assert_eq!(registry.sweep(), 0);
    }

    /// More images go than the queue holds, before the driver has read the removal: a
    /// subscription whose handle is gone is told nothing and the client stays open, and
    /// one whose handle lives and does not poll is `overrun` (work item 927).
    #[test]
    fn images_that_go_after_their_subscription_close_no_client() {
        let mut registry = Registry::with_capacity(4);
        for id in [1, 2] {
            let (registration, side) = registration(id);
            assert!(registry.admit(registration));
            assert!(registry.answer(id));
            // The queue of these tests holds two.
            if id == 1 {
                side.remove_unsent();
                for image in 10..20 {
                    assert_eq!(registry.unavailable(1, image), Ok(()), "image {image}");
                }
            } else {
                assert_eq!(registry.unavailable(2, 10), Ok(()));
                assert_eq!(registry.unavailable(2, 11), Ok(()));
                assert_eq!(registry.unavailable(2, 12), Err(Closed::Overrun));
                drop(side);
            }
        }
    }

    /// The conductor sends a remove once, for a handle that could not and for an add that
    /// gave up, and for the second only once the driver has registered it; a refused add
    /// is forgotten (work item 927). The registry of publications is bounded, and sweeps
    /// before it refuses.
    #[test]
    fn a_remove_is_owed_when_it_was_not_sent_or_its_add_gave_up_and_was_answered() {
        use super::PublicationRegistry;
        use crate::publication::{NOTHING_TO_REMOVE, PublicationRegistration};
        use crate::subscription::{ADD_GAVE_UP, NOT_REMOVED, REMOVAL_NOT_SENT};
        // A subscription.
        let mut registry = Registry::with_capacity(4);
        let (unsent, unsent_side) = registration(1);
        let (late, late_side) = registration(2);
        let (refused, refused_side) = registration(3);
        for registration in [unsent, late, refused] {
            assert!(registry.admit(registration));
        }
        assert!(registry.waits(), "for the answers to the adds");
        assert!(registry.answer(1));
        assert_eq!(registry.owed(), None, "its handle lives");
        unsent_side.remove_unsent();
        assert_eq!(registry.owed(), Some(1));
        registry.sent(1, 77);
        assert_eq!(registry.owed(), None, "it is sent once");
        assert!(registry.removed(77));
        late_side.removal.store(ADD_GAVE_UP, Ordering::Release);
        drop(late_side);
        refused_side.removal.store(ADD_GAVE_UP, Ordering::Release);
        drop(refused_side);
        registry.sweep();
        assert_eq!(registry.len(), 2, "both wait for the driver's answer");
        assert_eq!(
            registry.owed(),
            None,
            "the driver may not have read the add"
        );
        registry.refused(3);
        assert_eq!(registry.len(), 1, "the driver holds nothing of it");
        assert!(registry.answer(2));
        assert_eq!(registry.owed(), Some(2));
        registry.refused(2);
        assert_eq!(registry.len(), 1, "an image refused is not the add refused");

        // A publication, and the registry at its capacity.
        let publication = |registration_id| {
            let removal = Arc::new(AtomicI64::new(NOT_REMOVED));
            let registration = PublicationRegistration {
                registration_id,
                removal: Arc::clone(&removal),
                answered: false,
            };
            (registration, removal)
        };
        let mut registry = PublicationRegistry::with_capacity(3);
        let (unsent, unsent_removal) = publication(1);
        let (late, late_removal) = publication(2);
        let (refused, refused_removal) = publication(3);
        for registration in [unsent, late, refused] {
            assert!(registry.admit(registration));
        }
        assert!(
            !registry.admit(publication(4).0),
            "full, and nothing to sweep"
        );
        registry.answer(1);
        assert_eq!(registry.owed(), None, "its handle lives");
        unsent_removal.store(REMOVAL_NOT_SENT, Ordering::Release);
        assert_eq!(registry.owed(), Some(1));
        registry.forget(1);
        late_removal.store(ADD_GAVE_UP, Ordering::Release);
        refused_removal.store(ADD_GAVE_UP, Ordering::Release);
        assert_eq!(
            registry.owed(),
            None,
            "the driver may not have read the add"
        );
        registry.refused(3);
        assert_eq!(registry.len(), 1);
        registry.answer(2);
        assert!(!registry.waits());
        assert_eq!(registry.owed(), Some(2));
        registry.forget(2);
        for id in 5..8 {
            let (registration, removal) = publication(id);
            assert!(registry.admit(registration));
            removal.store(NOTHING_TO_REMOVE, Ordering::Release);
        }
        assert!(
            registry.admit(publication(8).0),
            "a full registry sweeps first"
        );
        assert_eq!(registry.len(), 1);
    }

    /// A registration whose subscription sent `remove subscription` is kept until the
    /// driver has answered that command: until then the driver may announce an image
    /// for the subscription, and the conductor must still know the registration to
    /// store that image's release word (ADR 0179). One whose removal could not be
    /// written is kept until the conductor has sent it. Only one whose halves went with
    /// no removal at all, an add that was never sent, is forgotten at a sweep.
    #[test]
    fn a_removed_subscriptions_registration_is_kept_until_the_driver_has_answered() {
        use crate::subscription::REMOVAL_NOT_SENT;
        let mut registry = Registry::with_capacity(4);
        let (removed, removed_side) = registration(1);
        let (unsent, unsent_side) = registration(2);
        let (refused, refused_side) = registration(3);
        for registration in [removed, unsent, refused] {
            assert!(registry.admit(registration));
        }
        assert!(registry.answer(1) && registry.answer(2));
        assert!(registry.waits(), "the third has no answer to its add");
        removed_side.remove(77);
        unsent_side.remove_unsent();
        drop(refused_side);
        assert!(registry.waits());
        assert_eq!(registry.sweep(), 1, "the add that was not sent, alone");
        assert!(registry.get(3).is_none());
        let kept = registry.get(1).expect("kept until the driver answers");
        assert!(
            kept.images.peer_dropped(),
            "and known as a subscription whose handle is gone, so that an image \
             announced for it is released and not queued"
        );
        assert!(registry.get(2).is_some());
        assert_eq!(registry.sweep(), 0);
        // Another command's answer forgets nothing; the removal's own does, once.
        assert!(!registry.removed(76));
        assert!(!registry.removed(REMOVAL_NOT_SENT));
        assert!(
            !registry.removed(crate::subscription::NOT_REMOVED),
            "nor a subscription that has sent no removal: an event with no correlation \
             id of its own must not take a live subscription's images away"
        );
        assert!(registry.removed(77));
        assert!(registry.get(1).is_none());
        assert!(!registry.removed(77));
        assert!(!registry.waits());
        assert!(
            registry.get(2).is_some(),
            "the driver was not told of this one yet"
        );
    }

    /// What `event` is told by a client that holds every subscription it is asked
    /// about, none of them answered.
    fn holds_every(ask: Ask) -> bool {
        matches!(ask, Ask::Holds(_))
    }

    // Vectors from `spec/vectors/client-protocol.json`, by name.

    /// `client-timeout`: type 3850, client id 5.
    const CLIENT_TIMEOUT: (i32, &[u8]) = (3850, &[5, 0, 0, 0, 0, 0, 0, 0]);
    /// `operation-success`: type 3844, correlation id 3.
    const OPERATION_SUCCESS: (i32, &[u8]) = (3844, &[3, 0, 0, 0, 0, 0, 0, 0]);
    /// The vectors whose `error` is set, with that error: `event-too-short`,
    /// `event-unknown-type`, `event-string-runs-past-message` and `event-length-trailing`.
    const MALFORMED: [(&str, i32, &[u8]); 4] = [
        ("too-short", 3844, &[3, 0, 0, 0]),
        ("type", 3851, &[3, 0, 0, 0, 0, 0, 0, 0]),
        (
            "string",
            3841,
            &[
                4, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 8, 0, 0, 0, 0x61, 0x62, 0x63, 0,
            ],
        ),
        ("length", 3850, &[5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
    ];

    #[test]
    fn client_timeout_for_this_client_closes_it() {
        let (type_id, message) = CLIENT_TIMEOUT;
        assert_eq!(
            event(
                5,
                NO_PENDING,
                &|_| false,
                &mut holds_every,
                type_id,
                message
            ),
            Err(Closed::ClientTimeout)
        );
        assert_eq!(
            event(5, 3, &|_| false, &mut holds_every, type_id, message),
            Err(Closed::ClientTimeout)
        );
    }

    #[test]
    fn client_timeout_for_another_client_leaves_it_open() {
        let (type_id, message) = CLIENT_TIMEOUT;
        assert_eq!(
            event(
                6,
                NO_PENDING,
                &|_| false,
                &mut holds_every,
                type_id,
                message
            ),
            Ok(Outcome::Nothing)
        );
    }

    #[test]
    fn a_decoded_event_nobody_waits_for_leaves_it_open() {
        let (type_id, message) = OPERATION_SUCCESS;
        assert_eq!(
            event(
                5,
                NO_PENDING,
                &|_| false,
                &mut holds_every,
                type_id,
                message
            ),
            Ok(Outcome::Nothing)
        );
        assert_eq!(
            event(5, 4, &|_| false, &mut holds_every, type_id, message),
            Ok(Outcome::Nothing),
            "another command's"
        );
    }

    #[test]
    fn the_pending_commands_event_is_its_answer() {
        let (type_id, message) = OPERATION_SUCCESS;
        assert_eq!(
            event(5, 3, &|_| false, &mut holds_every, type_id, message),
            Ok(Outcome::Answer(Response::Success { correlation_id: 3 }))
        );
        // `error`: type 3841, offending correlation id 4, code 1, message "abc".
        let error: &[u8] = &[
            4, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 3, 0, 0, 0, 0x61, 0x62, 0x63, 0,
        ];
        assert_eq!(
            event(5, 4, &|_| false, &mut holds_every, 3841, error),
            Ok(Outcome::Answer(Response::Error {
                correlation_id: 4,
                code: 1,
                message: "abc".to_string()
            }))
        );
    }

    /// An `error` under a subscription's registration id answers its `add subscription`
    /// until the subscription's `subscription ready` is read, and after that is a
    /// refusal of one of its images, whatever its code, even while the user's thread
    /// still names the add as pending (ADR 0190). An `error` under an id no
    /// subscription here holds is the pending command's answer or nothing, as before.
    #[test]
    fn an_error_after_its_subscriptions_answer_refuses_an_image_even_while_the_add_is_pending() {
        let encode = |event: Event<'_>| {
            let mut buffer = [0u8; 256];
            let length = event.write(&mut buffer).expect("the event encodes");
            (event.event_type() as i32, buffer[..length].to_vec())
        };
        let error = |offending_correlation_id, error_code| {
            encode(Event::Error {
                offending_correlation_id,
                error_code,
                error_message: b"the driver's images registry holds 2048 and is full",
            })
        };
        let (ready_type, ready) = encode(Event::SubscriptionReady {
            correlation_id: 6,
            channel_status_indicator_id: -1,
        });
        let mut registry = Registry::with_capacity(4);
        let (registration, _side) = registration(6);
        assert!(registry.admit(registration));
        let mut ask = |ask| match ask {
            Ask::Holds(id) => registry.holds(id),
            Ask::Answered(id) => registry.answer(id),
            Ask::Refuses(id) => registry.refuses(id),
        };
        let refused = |code| {
            Ok(Outcome::ImageRefused {
                subscriber_registration_id: 6,
                error_code: code,
            })
        };

        // Before the answer: the driver refused the add itself.
        let (type_id, message) = error(6, 10);
        assert_eq!(
            event(5, 6, &|_| false, &mut ask, type_id, &message),
            Ok(Outcome::Answer(Response::Error {
                correlation_id: 6,
                code: 10,
                message: "the driver's images registry holds 2048 and is full".to_string(),
            }))
        );
        // The answer, then a refusal in the same batch, the add still pending.
        assert_eq!(
            event(5, 6, &|_| false, &mut ask, ready_type, &ready),
            Ok(Outcome::Answer(Response::SubscriptionReady {
                correlation_id: 6
            }))
        );
        assert_eq!(
            event(5, 6, &|_| false, &mut ask, type_id, &message),
            refused(10)
        );
        // Later, with nothing pending or another command pending, and whatever the code.
        assert_eq!(
            event(5, NO_PENDING, &|_| false, &mut ask, type_id, &message),
            refused(10)
        );
        let (type_id, message) = error(6, 11);
        assert_eq!(
            event(5, 9, &|_| false, &mut ask, type_id, &message),
            refused(11)
        );
        // Another id: the pending command's answer, or nothing.
        let (type_id, message) = error(9, 10);
        assert!(matches!(
            event(5, 9, &|_| false, &mut ask, type_id, &message),
            Ok(Outcome::Answer(Response::Error {
                correlation_id: 9,
                ..
            }))
        ));
        assert_eq!(
            event(5, NO_PENDING, &|_| false, &mut ask, type_id, &message),
            Ok(Outcome::Nothing)
        );
        // A subscription the registry does not hold is never answered, nor refused.
        assert!(!registry.answer(8));
        assert!(!registry.refuses(8));
    }

    /// A registration still in its queue when the subscription's answer is read, as when
    /// the user's thread queued it after the conductor's admission of that cycle, is
    /// admitted before it is marked answered, so its refusals that follow find it.
    #[test]
    fn a_queued_registration_is_admitted_before_its_answer_marks_it() {
        let mut registry = Registry::with_capacity(4);
        let (mut queue, mut queued) = spsc::queue::<Registration>(4);
        let (registration, _side) = registration(6);
        assert!(queue.offer(registration).is_ok());
        assert!(!registry.holds(6), "not admitted yet");
        assert!(answer_ask(&mut queued, &mut registry, Ask::Answered(6)));
        assert!(answer_ask(&mut queued, &mut registry, Ask::Refuses(6)));
        assert!(answer_ask(&mut queued, &mut registry, Ask::Holds(6)));
        assert!(!answer_ask(&mut queued, &mut registry, Ask::Refuses(7)));
    }

    #[test]
    fn an_image_event_is_for_its_subscription_whatever_is_pending() {
        // An `available image`: correlation 7, session -2, stream 1001, subscriber
        // registration 6, position counter 14, log "publications/7.logbuffer", source
        // "cavalry:ipc" (11 bytes, one byte of padding).
        let mut message = Vec::new();
        message.extend_from_slice(&7i64.to_le_bytes());
        message.extend_from_slice(&(-2i32).to_le_bytes());
        message.extend_from_slice(&1001i32.to_le_bytes());
        message.extend_from_slice(&6i64.to_le_bytes());
        message.extend_from_slice(&14i32.to_le_bytes());
        let log = b"publications/7.logbuffer";
        message.extend_from_slice(&(log.len() as i32).to_le_bytes());
        message.extend_from_slice(log);
        let source = b"cavalry:ipc";
        message.extend_from_slice(&(source.len() as i32).to_le_bytes());
        message.extend_from_slice(source);
        message.push(0);
        assert_eq!(
            event(
                5,
                NO_PENDING,
                &|_| false,
                &mut |ask| ask == Ask::Holds(6),
                0x0F02,
                &message
            ),
            Ok(Outcome::ImageAvailable {
                correlation_id: 7,
                session_id: -2,
                subscriber_registration_id: 6,
                position_counter_id: 14,
                log_name: (LogDirectory::Publications, 7),
                source_identity: "cavalry:ipc".to_string(),
            })
        );
        // The same image, announced to a client that does not hold subscription 6: it
        // is nothing to that client, whatever it waits on, and the check is asked of
        // the registration id the event names.
        let mut asked = Vec::new();
        assert_eq!(
            event(
                5,
                NO_PENDING,
                &|_| false,
                &mut |ask| {
                    asked.push(ask);
                    false
                },
                0x0F02,
                &message
            ),
            Ok(Outcome::Nothing)
        );
        assert_eq!(asked, [Ask::Holds(6)]);
        assert_eq!(
            event(5, 7, &|_| false, &mut |_| false, 0x0F02, &message),
            Ok(Outcome::Nothing)
        );
        // An image whose log file name is not the page's shape is corrupt before the
        // subscription is asked for: an event this client cannot decode closes it,
        // whoever the event was for.
        let mut misnamed = message.clone();
        // The log file name starts after 28 bytes of fields and its length: the slash
        // of `publications/7.logbuffer` is its thirteenth byte.
        assert_eq!(misnamed[32 + 12], b'/');
        misnamed[32 + 12] = b'-';
        assert_eq!(
            event(5, NO_PENDING, &|_| false, &mut |_| false, 0x0F02, &misnamed),
            Err(Closed::Corrupt)
        );
        assert_eq!(
            log_name(b"publications/42.logbuffer"),
            Some((LogDirectory::Publications, 42))
        );
        assert_eq!(
            log_name(b"images/42.logbuffer"),
            Some((LogDirectory::Images, 42))
        );
        assert_eq!(log_name(b"42.logbuffer"), None);
        assert_eq!(log_name(b"publications/x.logbuffer"), None);
    }

    #[test]
    fn an_event_that_fails_a_decoding_check_closes_it() {
        for (error, type_id, message) in MALFORMED {
            // The fixture fails the check it is named for, so that one which drifts from
            // the vectors fails here rather than passing on another check.
            assert_eq!(
                Event::parse(type_id, message).map_err(|e| e.reason()),
                Err(error),
                "the `{error}` vector"
            );
            assert_eq!(
                event(
                    5,
                    NO_PENDING,
                    &|_| false,
                    &mut holds_every,
                    type_id,
                    message
                ),
                Err(Closed::Corrupt),
                "the `{error}` vector"
            );
        }
    }
}
