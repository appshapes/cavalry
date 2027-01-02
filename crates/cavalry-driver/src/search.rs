//! A search of schedules over the real code (work item 918, way B of ADR 0233). Evidence
//! only: it is built with `--cfg cavalry_steps` and no other build holds any of it.
//!
//! A publisher runs on a thread of its own and stops before each of its loads and stores
//! in the log. At each stop it stands still, goes on or is dead, and the driver's own
//! passes and a reader's own polls take their turns. Turns are one after another, so this
//! plays every order of steps that it says and no weak memory order: the `loom` models of
//! the cells play those.
//!
//! What it holds each run to:
//!
//! - a reader never goes past the place of a message for which its publisher was told a
//!   position, or is told one later, unless it was handed that message whole and once, or
//!   is told a fault whose position is before the message's end. Where the stream ended
//!   with no end known, a reader is told so at the position where it stands;
//! - no claim is padded while its publisher lives and has not left it, and no publisher
//!   writes where something else stands;
//! - a stream is ended over a claim only when a publisher that lives has stood still, and
//!   a dead one's place is padded once fifteen looks have passed;
//! - a stream with an end is read to its end, and a publisher that lives comes to the end
//!   of what it does.
//!
//! A pass of the driver is one turn, except in `a_publisher_goes_on_inside_a_look` and the
//! tests of the orders, where a publisher goes on between two of the driver's own loads.
//!
//! Not here: a place without a length, behind which no exclusive publisher has written (a
//! test of the log has it).

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::Rc;
use std::sync::atomic::AtomicI64;
use std::sync::mpsc;
use std::thread::JoinHandle;

use cavalry_shm::log::{ClaimError, TermAppender, TermReader};
use cavalry_shm::steps;

use super::recording::Harness;
use super::*;

const STREAM: i32 = 1001;
const READER: i64 = 50;
const OTHER: i64 = 60;
const TERM: i64 = log_layout::MIN_TERM_LENGTH as i64;
const SECOND: i64 = 1_000_000_000;
/// A body of the frames that only bring the stream to a place.
const FILLER: u8 = 255;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum After {
    Commit,
    Abort,
    Forget,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Offer(usize),
    Claim(usize, After),
}

enum Event {
    /// Stops before the step of this name. True when what stands there is not the
    /// publisher's own.
    At(&'static str, bool),
    /// Refused for now: it asks again when it is let go.
    Waits,
    /// A message, where it begins and ends, and its body's length.
    Told(u8, i64, i64, usize),
    Forgot,
    Filled,
    Closed,
    /// The handle is gone.
    Gone,
}

/// A stream was ended over a claim. Nobody that lives stood there, and one that lives was
/// registered and had taken no slot in all fifteen looks.
const JOINING: &str = "ended over a claim: one that lives was joining, without its slot yet, \
                       in all fifteen looks";
/// It stands between the store that takes its name out of its slot and the one that empties
/// the slot, and the driver had not seen the slot before.
const LEAVING: &str = "ended over a claim: one that lives was leaving, its slot without its \
                       name and its remove not sent, and no look had seen it";
/// The same, and one that lives has its slot, which says that it stands nowhere: its client
/// went before it took that slot, and the driver counts it as one without.
const LATE: &str = "ended over a claim: one that lives took its slot after its client had gone, \
                    and is counted as one without";

/// A join ended the stream, and nobody that lives stood there then: the holder that the looks
/// had counted had moved on, and the next look would have padded what was left.
const MOVED_ON: &str = "ended over a claim at a join: nobody that lives stood there any more";
/// The same, where the holder is dead and its own last command joined the stream.
const OWN: &str = "ended over a claim: its holder was dead, and its own last command joined it";

/// A slot whose publisher stands nowhere.
const NO_WORD: i64 = i64::MAX;

struct Actor {
    client: i64,
    registration: i64,
    go: Option<mpsc::Sender<()>>,
    events: Rc<mpsc::Receiver<Event>>,
    thread: Option<JoinHandle<()>>,
    /// The client's, until its last handle is gone.
    lock: Option<Rc<File>>,
    /// The slot that it took.
    slot: Option<usize>,
    limit: Arc<AtomicI64>,
    /// The name of the step it stops at, or none when it asks again or is done.
    at: Option<&'static str>,
    gone: bool,
    /// It has brought the stream to its place.
    filled: bool,
    died: Option<i64>,
    client_removed: bool,
    removed_at: Option<i64>,
    /// Since when it has stood at one step.
    since: i64,
    /// The word in its slot, and since when it is that one.
    word: i64,
    word_since: i64,
    /// Since when it is registered, and since when it has its slot.
    added: i64,
    slot_since: Option<i64>,
    /// Since when its slot says whose it is, and whether the driver looked at a claim while
    /// it did.
    named_since: Option<i64>,
    was_named: bool,
    looked_at: bool,
    /// Its client went before it had taken its slot.
    late: bool,
    /// It takes no slot.
    slotless: bool,
    /// How often it has asked again since its client went.
    asked: u32,
}

/// What a publisher is to do, and where.
struct Work {
    dir: PathBuf,
    log_id: i64,
    client: i64,
    registration: i64,
    first_id: u8,
    fill: i64,
    /// A frame ends here on the way.
    by: i64,
    ops: Vec<Op>,
    slotless: bool,
    broken: &'static str,
}

#[allow(clippy::needless_pass_by_value)]
fn publish(
    work: Work,
    limit: Arc<AtomicI64>,
    events: mpsc::Sender<Event>,
    go: mpsc::Receiver<()>,
) {
    steps::set_broken(work.broken);
    let released = Rc::new(Cell::new(false));
    let ask = {
        let (released, events) = (Rc::clone(&released), events.clone());
        Rc::new(move |event: Event| {
            if !released.get() {
                let _ = events.send(event);
                released.set(go.recv().is_err());
            }
        })
    };
    let hook = || {
        let ask = Rc::clone(&ask);
        steps::set_hook(Some(Box::new(move |name, wrong| ask(Event::At(name, wrong)))));
    };
    let log = LogBuffers::open(&work.dir, work.log_id, true).expect("the log");
    hook();
    let mut appender = if work.slotless {
        log.appender()
    } else {
        appender(&log, work.client, work.registration)
    }
    .expect("an appender");
    steps::set_hook(None);
    let largest = appender.max_payload_length();
    while work.fill > 0 && !released.get() {
        let Ok(at) = appender.position() else { break };
        let left = work.fill - at;
        if left <= 0 {
            break;
        }
        let to = work.by - at;
        let left = if to > 0 { left.min(to) } else { left };
        // Nor past the term's end, where a frame would leave a padding.
        let in_term = TERM - at % TERM;
        let frame = left.min(in_term).min(largest as i64 + 32) as usize;
        match appender.offer(&vec![FILLER; frame - 32], limit.load(Ordering::SeqCst), 0) {
            Ok(_) | Err(ClaimError::AdminAction) => {}
            Err(ClaimError::Closed) => break,
            Err(_) => ask(Event::Waits),
        }
    }
    ask(Event::Filled);
    hook();
    let aligned = |length: usize| (length + 32).next_multiple_of(32) as i64;
    'ops: for (index, op) in work.ops.iter().enumerate() {
        let id = work.first_id + index as u8;
        loop {
            if released.get() {
                break 'ops;
            }
            let limit = limit.load(Ordering::SeqCst);
            let result = match *op {
                Op::Offer(length) => {
                    let framed = (length / largest) as i64 * aligned(largest)
                        + if length % largest > 0 || length == 0 {
                            aligned(length % largest)
                        } else {
                            0
                        };
                    appender.offer(&vec![id; length], limit, 0).map(|end| {
                        let _ = events.send(Event::Told(id, end - framed, end, length));
                    })
                }
                Op::Claim(length, after) => appender.try_claim(length, limit).map(|mut claim| {
                    claim.body().fill(id);
                    ask(Event::At("in the claim", false));
                    match after {
                        After::Commit => {
                            let end = claim.commit();
                            let begin = end - aligned(length);
                            let _ = events.send(Event::Told(id, begin, end, length));
                        }
                        After::Abort => {
                            claim.abort();
                        }
                        After::Forget => {
                            std::mem::forget(claim);
                            let _ = events.send(Event::Forgot);
                        }
                    }
                }),
            };
            match result {
                Ok(()) => break,
                Err(ClaimError::AdminAction) => {}
                Err(ClaimError::Closed) => {
                    let _ = events.send(Event::Closed);
                    break 'ops;
                }
                Err(ClaimError::BackPressured | ClaimError::NotConnected) => ask(Event::Waits),
                Err(error) => panic!("{error:?}"),
            }
        }
    }
    ask(Event::At("rests", false));
    drop(appender);
    steps::set_hook(None);
    let _ = events.send(Event::Gone);
}

/// A publisher's steps in the middle of what the driver does: at the driver's own step
/// `point`, counted from where this was armed, the publisher takes `steps` of its own.
struct Inside {
    on: Cell<bool>,
    seen: Cell<usize>,
    point: usize,
    steps: usize,
    who: usize,
    go: mpsc::Sender<()>,
    events: Rc<mpsc::Receiver<Event>>,
    /// What the publisher said, which the world hears after the driver is done.
    said: RefCell<VecDeque<Event>>,
    /// The driver's step at which it was.
    hit: Cell<Option<&'static str>>,
}

impl Inside {
    fn at(&self, name: &'static str) {
        if !self.on.get() {
            return;
        }
        let seen = self.seen.get();
        self.seen.set(seen + 1);
        if seen != self.point {
            return;
        }
        self.hit.set(Some(name));
        for _ in 0..self.steps {
            self.go.send(()).expect("it hears");
            loop {
                let event = self
                    .events
                    .recv_timeout(Duration::from_secs(30))
                    .expect("the publisher says something");
                let stops = matches!(event, Event::At(..) | Event::Waits | Event::Filled | Event::Gone);
                let done = matches!(event, Event::Waits | Event::Gone);
                self.said.borrow_mut().push_back(event);
                if done {
                    return;
                }
                if stops {
                    break;
                }
            }
        }
    }
}

struct Reader {
    subscription: i64,
    joined: i64,
    reader: TermReader,
    got: BTreeMap<u8, usize>,
    /// Its image was withdrawn.
    cut: bool,
    /// It reads to here and no further for now.
    until: i64,
}

struct World {
    h: Harness,
    now: i64,
    began: i64,
    log: LogBuffers,
    log_id: i64,
    actors: Vec<Actor>,
    readers: Vec<Reader>,
    told: Vec<(u8, i64, i64, usize)>,
    forgot: i64,
    died: bool,
    /// The longest a publisher that lives has stood at one step of a message.
    stood: i64,
    /// The longest that a handle has outlived its client.
    waited: i64,
    slotless: bool,
    /// A stream that has an end or none any more.
    ended: bool,
    next_id: i64,
    unblocked: i64,
    over_claim: i64,
    exclusive: bool,
    bad: BTreeSet<String>,
    /// Who stood where when a place was padded or an end stored that should not be.
    causes: BTreeSet<String>,
    broken: &'static str,
    other: Option<TermAppender>,
    other_says: u8,
    other_lock: Option<File>,
    /// The holder itself adds the publication again, and died with that command.
    own_last: bool,
    inside: Option<Rc<Inside>>,
    /// What a publisher said inside the driver and is not heard yet.
    said: VecDeque<Event>,
    /// The driver runs its whole duty cycle and gives clients up by its own clock.
    whole: bool,
}

thread_local! {
    /// This test prints what happens in a run.
    static TRACED: Cell<bool> = const { Cell::new(false) };
    /// The end of a run as the first search judged it: no poll after the last message.
    static FIRST_JUDGE: Cell<bool> = const { Cell::new(false) };
}

/// With `SEARCH_TRACE` set, what happens in a run.
macro_rules! say {
    ($world:expr, $($rest:tt)*) => {
        if TRACED.get() || std::env::var_os("SEARCH_TRACE").is_some() {
            println!("{:>9} ms {}", ($world.now - $world.began) / 1_000_000, format!($($rest)*));
        }
    };
}

fn lock(h: &Harness, client_id: i64) -> File {
    let file = File::options()
        .write(true)
        .create_new(true)
        .open(h.conductor.client_lock_path(client_id))
        .expect("the lock file");
    file.try_lock().expect("the client's lock");
    file
}

impl World {
    fn new(name: &str, exclusive: bool, broken: &'static str) -> Self {
        steps::set_broken(broken);
        let mut h = Harness::new(name);
        h.conductor.term_length = log_layout::MIN_TERM_LENGTH;
        let now = h.now;
        // The first publisher's registration makes the log.
        let held = lock(&h, 1);
        h.conductor.touch_client(1, now);
        h.conductor
            .add_publication(1, 2, STREAM, IPC_CHANNEL, exclusive, now);
        let log = LogBuffers::open(h.dir.path(), 2, true).expect("the log");
        let mut world = Self {
            h,
            now,
            began: now,
            log,
            log_id: 2,
            actors: Vec::new(),
            readers: Vec::new(),
            told: Vec::new(),
            forgot: 0,
            died: false,
            stood: 0,
            waited: 0,
            slotless: false,
            ended: false,
            next_id: 1_000,
            unblocked: 0,
            over_claim: 0,
            exclusive,
            bad: BTreeSet::new(),
            causes: BTreeSet::new(),
            broken,
            other: None,
            other_says: 200,
            other_lock: None,
            own_last: false,
            inside: None,
            said: VecDeque::new(),
            whole: false,
        };
        world.join();
        world.h.conductor.keep_publications(now);
        drop(held);
        // Made again below by the one that publishes.
        std::fs::remove_file(world.h.conductor.client_lock_path(1)).expect("removed");
        world
    }

    fn id(&mut self) -> i64 {
        self.next_id += 1;
        self.next_id
    }

    /// The publication's place in the driver, while it is there.
    fn index(&self) -> Option<usize> {
        self.h
            .conductor
            .publications
            .iter()
            .position(|publication| publication.registration_id == self.log_id)
    }

    fn open(&self) -> bool {
        self.index()
            .is_some_and(|index| self.h.conductor.publications[index].closing.is_none())
    }

    /// What was wrong, and with it who stood where.
    fn findings(&mut self) -> BTreeSet<String> {
        let mut bad = std::mem::take(&mut self.bad);
        if !bad.is_empty() {
            let causes: Vec<String> = std::mem::take(&mut self.causes).into_iter().collect();
            bad.insert(format!("[{}]", causes.join("; ")));
        }
        bad
    }

    /// From here on, and for one pass, one close or one join, publisher `who` takes `steps`
    /// steps at the driver's step `point`.
    fn arm(&mut self, who: usize, point: usize, steps: usize) {
        let actor = &self.actors[who];
        let inside = Rc::new(Inside {
            on: Cell::new(false),
            seen: Cell::new(0),
            point,
            steps,
            who,
            go: actor.go.clone().expect("it runs"),
            events: Rc::clone(&actor.events),
            said: RefCell::new(VecDeque::new()),
            hit: Cell::new(None),
        });
        let hook = Rc::clone(&inside);
        steps::set_hook(Some(Box::new(move |name, _| hook.at(name))));
        self.inside = Some(inside);
    }

    /// The driver begins or ends what it does in one go.
    fn driving(&self, on: bool) {
        if let Some(inside) = &self.inside {
            inside.on.set(on);
        }
    }

    /// Takes the steps inside out again, and says at which step of the driver they were.
    fn disarm(&mut self) -> Option<&'static str> {
        steps::set_hook(None);
        let inside = self.inside.take()?;
        let hit = inside.hit.get();
        if let Some(name) = hit {
            say!(self, "publisher {} went on inside the driver, at \"{name}\"", inside.who + 1);
        }
        let said: VecDeque<Event> = inside.said.take();
        let who = inside.who;
        drop(inside);
        self.said = said;
        while !self.said.is_empty() {
            self.hear(who);
        }
        hit
    }

    fn joined(&mut self) {
        if self.h.conductor.statics.publication_closed_over_claim.get() > self.over_claim {
            say!(self, "a join ended the stream");
            self.by_the_letter(true);
        }
    }

    /// Each publisher's word as its slot has it now, and since when.
    fn see_words(&mut self) {
        let words: Vec<(usize, i64, i64)> = self
            .log
            .publishers()
            .map(|slot| (slot.index, slot.client_id, slot.word))
            .collect();
        for actor in self.actors.iter_mut().filter(|actor| !actor.gone) {
            let word = words
                .iter()
                .find(|(slot, client, _)| Some(*slot) == actor.slot && *client == actor.client)
                .map_or(NO_WORD, |&(_, _, word)| word);
            if actor.slot_since.is_none() && actor.slot.is_some() {
                actor.slot_since = Some(self.now);
            }
            if !actor.slot.is_some_and(|slot| is_named(&self.log, slot, actor.registration)) {
                actor.named_since = None;
            } else if actor.named_since.is_none() {
                actor.named_since = Some(self.now);
                actor.was_named = true;
            }
            if word != actor.word {
                actor.word = word;
                actor.word_since = self.now;
            }
        }
    }

    /// A stream that was ended over a claim since this was asked last is held to the letter.
    fn by_the_letter(&mut self, at_a_join: bool) {
        // By the letter: one that lives at this look, as its lock says, and that has stood
        // at one and the same place in all fifteen.
        let over_claim = self.h.conductor.statics.publication_closed_over_claim.get();
        if over_claim > self.over_claim
            && !self.slotless
            && !self.actors.iter().any(|actor| {
                !actor.gone
                    && actor.died.is_none()
                    && actor.word != NO_WORD
                    && self.now - actor.word_since >= 13 * SECOND
            })
        {
            let lives = |actor: &&Actor| !actor.gone && actor.died.is_none();
            // Registered, and its slot did not say whose it is in any of the fifteen looks.
            let unnamed = |actor: &&Actor| {
                self.now - actor.added >= 13 * SECOND
                    && !actor.looked_at
                    && actor.named_since.is_none_or(|since| since >= self.now)
            };
            let mut unnamed = self.actors.iter().filter(lives).filter(unnamed);
            let what = if self.own_last {
                OWN
            } else if let Some(actor) = unnamed.next() {
                if actor.was_named && actor.named_since.is_none() {
                    LEAVING
                } else {
                    JOINING
                }
            } else if at_a_join {
                MOVED_ON
            } else if self.actors.iter().filter(lives).any(|actor| actor.late) {
                LATE
            } else {
                "a stream was ended over a claim, and nobody that lives stood there in all \
                 fifteen looks"
            };
            self.bad.insert(what.into());
            for actor in &self.actors {
                let state = format!(
                    "{}, client {}{}, slot {}, {}{}",
                    match actor.died {
                        _ if actor.gone => "handle dropped".into(),
                        None => "lives".into(),
                        Some(at) => format!("died {} s ago", (self.now - at) / SECOND),
                    },
                    if actor.client_removed { "gone" } else { "there" },
                    if actor.late { " before its slot" } else { "" },
                    if actor.slot.is_some() && !actor.gone { "taken" } else { "none" },
                    if actor.word == NO_WORD {
                        "stands nowhere".into()
                    } else {
                        format!("its word there for {} s", (self.now - actor.word_since) / SECOND)
                    },
                    match actor.at {
                        Some("slot take") => ", before its slot".into(),
                        Some(at @ ("slot named" | "slot empty")) => format!(
                            ", before \"{at}\" for {} s",
                            (self.now - actor.since) / SECOND
                        ),
                        _ => String::new(),
                    },
                );
                let twins = self.actors.iter().filter(|other| other.client == actor.client).count() > 1;
                self.causes.insert(format!(
                    "{}{}: {state}",
                    self.actors.iter().position(|it| std::ptr::eq(it, actor)).unwrap_or(0) + 1,
                    if twins { " (one of two of a client)" } else { "" }
                ));
            }
        }
        self.over_claim = over_claim;
    }

    /// A subscriber joins.
    fn join(&mut self) {
        if !self.open() {
            return;
        }
        let subscription = self.id();
        self.h
            .conductor
            .add_subscription(READER, subscription, STREAM, IPC_CHANNEL, self.now);
        let image = self
            .h
            .conductor
            .images
            .iter()
            .find(|image| image.subscription_id == subscription)
            .expect("an image");
        let joined = image.joined;
        self.readers.push(Reader {
            subscription,
            joined,
            reader: self.log.reader(joined).expect("a reader"),
            got: BTreeMap::new(),
            cut: false,
            until: i64::MAX,
        });
    }

    /// A publisher with a registration; the first has that of the log.
    fn add(&mut self, fill: i64, by: i64, ops: Vec<Op>, slotless: bool) {
        self.add_of(None, fill, by, ops, slotless);
    }

    /// The same, of the client of publisher `twin`, when one is named.
    fn add_of(&mut self, twin: Option<usize>, fill: i64, by: i64, ops: Vec<Op>, slotless: bool) {
        let number = self.actors.len() as i64 + 1;
        let client = twin.map_or(number, |twin| self.actors[twin].client);
        let registration = if number == 1 { 2 } else { self.id() };
        let held = match twin {
            Some(twin) => Rc::clone(self.actors[twin].lock.as_ref().expect("its client lives")),
            None => Rc::new(lock(&self.h, client)),
        };
        if number > 1 {
            self.h.conductor.touch_client(client, self.now);
            self.see_words();
            self.h.conductor.add_publication(
                client,
                registration,
                STREAM,
                IPC_CHANNEL,
                false,
                self.now,
            );
            self.joined();
            if !self.open() {
                return;
            }
        }
        let (go, granted) = mpsc::channel();
        let (said, events) = mpsc::channel();
        let limit = Arc::new(AtomicI64::new(0));
        let work = Work {
            dir: self.h.dir.path().to_path_buf(),
            log_id: self.log_id,
            client,
            registration,
            first_id: (number * 40) as u8,
            fill,
            by,
            ops,
            slotless,
            broken: self.broken,
        };
        let thread = {
            let limit = Arc::clone(&limit);
            std::thread::Builder::new()
                .stack_size(512 * 1024)
                .spawn(move || publish(work, limit, said, granted))
                .expect("a thread")
        };
        self.slotless |= slotless;
        self.actors.push(Actor {
            client,
            registration,
            go: Some(go),
            events: Rc::new(events),
            thread: Some(thread),
            lock: Some(held),
            slot: None,
            limit,
            at: None,
            gone: false,
            filled: false,
            died: None,
            client_removed: false,
            removed_at: None,
            since: self.now,
            word: NO_WORD,
            word_since: self.now,
            added: self.now,
            slot_since: None,
            named_since: None,
            was_named: false,
            looked_at: false,
            late: false,
            slotless,
            asked: 0,
        });
        self.hear(number as usize - 1);
        self.pass(0);
    }

    /// Hears what publisher `who` says until it stops.
    fn hear(&mut self, who: usize) {
        loop {
            let event = self.said.pop_front().unwrap_or_else(|| {
                self.actors[who]
                    .events
                    .recv_timeout(Duration::from_secs(30))
                    .unwrap_or_else(|error| panic!("publisher {who} says nothing: {error}"))
            });
            self.actors[who].since = self.now;
            if !matches!(event, Event::At("slot take", _)) && self.actors[who].slot.is_none() {
                let its = self.actors[who].client;
                let others: Vec<usize> = self
                    .actors
                    .iter()
                    .filter(|actor| !actor.gone)
                    .filter_map(|actor| actor.slot)
                    .collect();
                self.actors[who].slot = self
                    .log
                    .publishers()
                    .find(|slot| slot.client_id == its && !others.contains(&slot.index))
                    .map(|slot| slot.index);
            }
            if self.actors[who].filled || who > 0 {
                let what = match &event {
                    Event::At(name, wrong) => format!("at \"{name}\"{}", if *wrong { " WRONG" } else { "" }),
                    Event::Waits => "waits".into(),
                    Event::Told(id, begin, end, _) => format!("told {id}: {begin} to {end}"),
                    Event::Forgot => "forgot".into(),
                    Event::Filled => "filled".into(),
                    Event::Closed => "closed".into(),
                    Event::Gone => "gone".into(),
                };
                say!(self, "publisher {} {what}", who + 1);
            }
            match event {
                Event::At(name, wrong) => {
                    self.actors[who].at = Some(name);
                    if wrong {
                        self.bad
                            .insert(format!("a publisher that lives finds another's frame at its \"{name}\""));
                    }
                    return;
                }
                Event::Waits => {
                    self.actors[who].at = None;
                    if self.actors[who].client_removed {
                        self.actors[who].asked += 1;
                        if self.actors[who].asked == 40 {
                            // Its program gives up: it asks nothing more and drops its handle.
                            say!(self, "publisher {} gives up", who + 1);
                            self.actors[who].go = None;
                            continue;
                        }
                    }
                    return;
                }
                Event::Filled => {
                    self.actors[who].at = None;
                    self.actors[who].filled = true;
                    return;
                }
                Event::Told(id, begin, end, length) => self.told.push((id, begin, end, length)),
                Event::Forgot => self.forgot += 1,
                Event::Closed => {}
                Event::Gone => {
                    let (client, registration) =
                        (self.actors[who].client, self.actors[who].registration);
                    self.actors[who].gone = true;
                    if !self.actors[who].client_removed {
                        let id = self.id();
                        self.h
                            .conductor
                            .remove_publication(client, id, registration, self.now);
                    }
                    self.actors[who].lock = None;
                    return;
                }
            }
        }
    }

    /// Lets publisher `who` take the step it stops at.
    fn step(&mut self, who: usize) {
        let actor = &self.actors[who];
        if actor.gone || actor.died.is_some() {
            return;
        }
        actor.go.as_ref().expect("it runs").send(()).expect("it hears");
        self.hear(who);
    }

    fn kill(&mut self, who: usize) {
        if self.actors[who].gone || self.actors[who].died.is_some() {
            return;
        }
        self.died = true;
        say!(self, "publisher {} DIES at {:?}", who + 1, self.actors[who].at);
        // The process ended, with every handle of its client: the system lets its lock go.
        let client = self.actors[who].client;
        for actor in &mut self.actors {
            if actor.client == client && !actor.gone {
                actor.died = Some(self.now);
                actor.lock = None;
            }
        }
    }

    /// Its client is closed or given up, and its process goes on.
    fn close_client(&mut self, who: usize) {
        if self.actors[who].gone || self.actors[who].client_removed {
            return;
        }
        let its = self.actors[who].client;
        for actor in &mut self.actors {
            if actor.client == its && !actor.gone {
                actor.client_removed = true;
                actor.late = actor.slot.is_none();
                actor.removed_at = Some(self.now);
            }
        }
        say!(self, "the client of publisher {} is removed", who + 1);
        let client = self.actors[who].client;
        self.driving(true);
        remove_client(&mut self.h, client, self.now);
        self.driving(false);
    }

    /// One pass of the driver after `time`, and every reader reads what there is.
    fn pass(&mut self, time: i64) {
        self.now += time;
        self.h.now = self.now;
        let had_end = self.log.end_of_stream_position() != NOT_ENDED;
        self.see_words();
        for who in 0..self.actors.len() {
            let actor = &self.actors[who];
            if !actor.gone {
                let word = actor.word;
                let actor = &self.actors[who];
                let stands = if self.exclusive {
                    (actor.at != Some("rests")).then_some(actor.since)
                } else {
                    (word != NO_WORD).then_some(actor.word_since)
                };
                if let Some(since) = stands
                    && actor.died.is_none()
                {
                    self.stood = self.stood.max(self.now - since);
                }
                if let Some(at) = actor.removed_at {
                    self.waited = self.waited.max(self.now - at);
                }
            }
            // The driver gives a client up that has said nothing for ten seconds.
            let actor = &self.actors[who];
            let (client, died) = (actor.client, actor.died);
            if !self.whole
                && died.is_some_and(|at| self.now - at >= 10 * SECOND)
                && self.h.conductor.clients.iter().any(|known| known.id == client)
            {
                self.actors[who].client_removed = false;
                self.close_client(who);
            }
        }
        let looks = |world: &Self| {
            world
                .index()
                .map_or(0, |index| world.h.conductor.publications[index].claim_looks.count)
        };
        let looked = looks(self);
        self.driving(true);
        if self.whole {
            self.whole_cycle();
        } else {
            self.h.conductor.try_locks(self.now);
            self.h.conductor.keep_publications(self.now);
        }
        self.driving(false);
        if looks(self) != looked {
            for actor in &mut self.actors {
                actor.looked_at |= actor.named_since.is_some();
            }
        }
        if let Some(index) = self.index() {
            let limit = self.h.conductor.publications[index].limit.get();
            for actor in &self.actors {
                actor.limit.store(limit, Ordering::SeqCst);
            }
        }
        if let Some(index) = self.index()
            && time >= SECOND
        {
            let publication = &self.h.conductor.publications[index];
            say!(
                self,
                "the driver: tail {:?}, stalled {:?}, looks {}, holders {:b}, closing {:?}, slots {:?}, readers {:?}",
                publication.log.producer_position(),
                publication.stalled.map(|(place, _)| place),
                publication.claim_looks.count,
                publication.claim_looks.holders,
                publication.closing.map(|(end, _)| end),
                publication
                    .log
                    .publishers()
                    .map(|slot| (slot.client_id, slot.word))
                    .collect::<Vec<_>>(),
                self.readers
                    .iter()
                    .map(|reader| reader.reader.position())
                    .collect::<Vec<_>>()
            );
        }
        if !self.ended && !self.open() {
            say!(self, "THE STREAM ENDED");
        }
        self.ended |= !self.open();
        self.by_the_letter(false);
        let unblocked = self.h.conductor.statics.publication_unblocked.get();
        // One that forgot a claim inside this pass is heard after it.
        let forgot_inside = self.inside.as_ref().map_or(0, |inside| {
            inside.said.borrow().iter().filter(|event| matches!(event, Event::Forgot)).count() as i64
        });
        if unblocked > self.unblocked && !self.died && unblocked > self.forgot + forgot_inside {
            self.bad
                .insert("a claim was padded and nobody is dead or has forgotten one".into());
        }
        let ends = !had_end && self.log.end_of_stream_position() != NOT_ENDED;
        for what in [
            (unblocked > self.unblocked).then_some("padded"),
            ends.then_some("end stored"),
        ]
        .into_iter()
        .flatten()
        {
            for actor in &self.actors {
                if !actor.gone && actor.died.is_none() && !matches!(actor.at, None | Some("rests")) {
                    self.causes.insert(format!(
                        "{what}, {}{}, its client {}, before its \"{}\"{}",
                        if self.exclusive { "exclusive" } else { "shared" },
                        if actor.slotless { " without a slot" } else { "" },
                        if actor.client_removed { "gone" } else { "there" },
                        actor.at.unwrap_or_default(),
                        if self.now - actor.since > 13 * SECOND { ", stood 15 looks" } else { "" }
                    ));
                }
            }
        }
        self.unblocked = unblocked;
        for reader in &mut self.readers {
            let image = self.h.conductor.images.iter().find(|image| {
                image.subscription_id == reader.subscription && image.publication_id == self.log_id
            });
            let Some(image) = image else {
                reader.cut = true;
                continue;
            };
            if reader.cut {
                continue;
            }
            loop {
                let before = reader.reader.position();
                if before >= reader.until {
                    break;
                }
                let most = if reader.until == i64::MAX { 64 } else { 1 };
                let got = &mut reader.got;
                let polled = reader.reader.poll(most, |body, _| {
                    if let Some(&id) = body.first() {
                        *got.entry(id).or_default() += body.len();
                        if body.iter().any(|&byte| byte != id) {
                            *got.entry(0).or_default() += 1;
                        }
                    }
                });
                if let Err(error) = polled {
                    self.bad.insert(format!("a reader was given an error: {error}"));
                    break;
                }
                if reader.reader.position() == before {
                    break;
                }
            }
            image.position.store_release(reader.reader.position());
        }
    }

    /// The driver's own duty cycle. Each client that lives says so each time, and one that
    /// died has said so last when it died.
    fn whole_cycle(&mut self) {
        let dead: Vec<i64> = self
            .actors
            .iter()
            .filter(|actor| actor.died.is_some())
            .map(|actor| actor.client)
            .collect();
        let living: Vec<i64> = self
            .h
            .conductor
            .clients
            .iter()
            .map(|client| client.id)
            .filter(|client| !dead.contains(client))
            .collect();
        for client in living {
            self.h.conductor.touch_client(client, self.now);
        }
        self.h.conductor.duty_cycle(self.now);
        for actor in self.actors.iter_mut().filter(|actor| !actor.gone) {
            if !actor.client_removed
                && !self.h.conductor.clients.iter().any(|known| known.id == actor.client)
            {
                actor.client_removed = true;
                actor.late = actor.slot.is_none();
                actor.removed_at = Some(self.now);
            }
        }
    }

    /// Someone who shares the stream, never late: it has a registration and a slot, and
    /// with `talks` a message each second.
    fn share(&mut self) {
        self.other_lock = Some(lock(&self.h, OTHER));
        self.h.conductor.touch_client(OTHER, self.now);
        // As they are when the driver begins: one that goes on inside the join stood there.
        self.see_words();
        self.driving(true);
        self.h
            .conductor
            .add_publication(OTHER, 61, STREAM, IPC_CHANNEL, false, self.now);
        self.driving(false);
        self.joined();
        self.other = Some(appender(&self.log, OTHER, 61).expect("an appender"));
    }

    /// A publisher joins a stream in which everybody has finished what they began. It is
    /// the stream's own, and stays so.
    fn come_late(&mut self) {
        if self.open() && self.forgot == 0 && !self.died && self.other.is_none() {
            self.share();
            if !self.open() {
                self.bad
                    .insert("a stream that nobody holds was ended for one that joins".into());
                self.other = None;
            }
        }
    }

    fn talk(&mut self) {
        let Some(index) = self.index() else { return };
        let limit = self.h.conductor.publications[index].limit.get();
        if self.other_says == FILLER - 1 {
            return;
        }
        if let Some(other) = &mut self.other {
            let id = self.other_says;
            for _ in 0..3 {
                match other.offer(&[id; 60], limit, 0) {
                    Ok(end) => {
                        self.told.push((id, end - 96, end, 60));
                        self.other_says += 1;
                        break;
                    }
                    Err(ClaimError::AdminAction) => {}
                    Err(_) => break,
                }
            }
        }
    }

    /// Everybody that lives finishes, the time of every rule passes, and what was told is
    /// held against what was read. Returns whether the stream had an end that all know.
    fn judge(&mut self) -> bool {
        for turn in 0..4_000 {
            let busy: Vec<usize> = (0..self.actors.len())
                .filter(|&who| !self.actors[who].gone && self.actors[who].died.is_none())
                .collect();
            if busy.is_empty() {
                break;
            }
            self.step(busy[turn % busy.len()]);
            self.pass(SECOND / 500);
        }
        for _ in 0..if FIRST_JUDGE.get() { 30 } else { 50 } {
            self.pass(SECOND);
            self.talk();
        }
        if !FIRST_JUDGE.get() {
            self.pass(0);
        }
        if (0..self.actors.len())
            .any(|who| !self.actors[who].gone && self.actors[who].died.is_none())
        {
            self.bad
                .insert("a publisher that lives does not come to an end".into());
        }
        if self.open() {
            let stands = self.log.producer_position().expect("a position");
            if self.readers.iter().any(|reader| reader.reader.position() != stands) {
                self.bad
                    .insert("nobody that lives stands there, and the readers do not go on".into());
            }
        }
        if self.other.take().is_some() {
            self.pass(0);
            let id = self.id();
            self.h.conductor.remove_publication(OTHER, id, 61, self.now);
        }
        for _ in 0..25 {
            self.pass(SECOND);
        }
        let end = self.log.end_of_stream_position();
        let known = end != NOT_ENDED;
        if !self.ended {
            self.bad.insert("the stream did not end".into());
        }
        if !known
            && !self.died
            && !self.slotless
            && self.waited < 4 * SECOND
            && self.stood < 13 * SECOND
            && self.over_claim == 0
        {
            self.bad.insert("no end, and no publisher outlived its client or died".into());
        }
        for publication in &self.h.conductor.publications {
            for registration in &publication.registrations {
                if !self
                    .h
                    .conductor
                    .clients
                    .iter()
                    .any(|client| client.id == registration.client_id)
                {
                    self.bad.insert(
                        "a registration is left of a client that the driver no longer knows".into(),
                    );
                }
            }
        }
        for reader in &self.readers {
            if known && reader.reader.position() != end {
                self.bad.insert("a reader did not come to the end that was stored".into());
            }
            if reader.got.contains_key(&0) {
                self.bad.insert("a body of two messages".into());
            }
            for &(id, begin, end_of, length) in &self.told {
                let got = reader.got.get(&id).copied().unwrap_or(0);
                let passed = known || reader.reader.position() >= end_of;
                if begin >= reader.joined && got != length && (passed || got > length) {
                    self.bad.insert(
                        "a publisher was told a position, and a reader that was told no fault \
                         did not get the message whole"
                            .into(),
                    );
                }
            }
        }
        for actor in &mut self.actors {
            actor.go = None;
            if let Some(thread) = actor.thread.take() {
                let _ = thread.join();
            }
        }
        known
    }
}

/// What happens at the step at which a publisher is stopped.
#[derive(Clone, Copy, Debug)]
enum Then {
    /// It stands for so many seconds and goes on.
    Stands(i64),
    Dies,
    /// Its client is closed or given up, and it goes on after so many seconds.
    ClientGoes(i64),
}

const THENS: [Then; 9] = [
    Then::Stands(3),
    Then::Stands(16),
    Then::Stands(40),
    Then::Dies,
    Then::ClientGoes(0),
    Then::ClientGoes(3),
    Then::ClientGoes(7),
    Then::ClientGoes(20),
    Then::Stands(17),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    Inside,
    /// The first message ends with its term.
    Exact,
    /// The first message has no room in its term.
    Trips,
    /// As `Inside`, `Exact` and `Trips`, in a term whose partition was used before.
    AgainInside,
    AgainExact,
    AgainTrips,
    /// The first message begins 32 bytes below the limit, in such a term.
    AtLimit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Beside {
    Nobody,
    /// Another publisher, which says something each second.
    Another,
}

#[derive(Clone, Debug)]
struct Case {
    exclusive: bool,
    ops: Vec<Op>,
    place: Place,
    beside: Beside,
    slotless: bool,
}

const LARGEST: usize = 1_376;

fn programs() -> Vec<Vec<Op>> {
    let small = Op::Offer(50);
    vec![
        vec![Op::Offer(100), small],
        vec![Op::Offer(2 * LARGEST + 100), small],
        vec![Op::Claim(100, After::Commit), small],
        vec![Op::Claim(100, After::Abort), small],
        vec![Op::Claim(100, After::Forget), small],
        vec![Op::Claim(100, After::Forget)],
        vec![small, Op::Offer(2 * LARGEST + 100)],
    ]
}

fn cases(exclusive: bool) -> Vec<Case> {
    let mut cases = Vec::new();
    for ops in programs() {
        for place in [
            Place::Inside,
            Place::Exact,
            Place::Trips,
            Place::AgainInside,
            Place::AgainExact,
            Place::AgainTrips,
            Place::AtLimit,
        ] {
            for beside in [Beside::Nobody, Beside::Another] {
                if exclusive && beside == Beside::Another {
                    continue;
                }
                cases.push(Case {
                    exclusive,
                    ops: ops.clone(),
                    place,
                    beside,
                    slotless: false,
                });
            }
        }
    }
    cases
}

/// One run: the publisher of `case` is stopped at its step `stop`. Returns the step's name,
/// or none when it has no such step, whether there was an end, and what was wrong.
fn scene(
    case: &Case,
    stop: usize,
    then: Then,
    broken: &'static str,
) -> (Option<&'static str>, bool, BTreeSet<String>) {
    let name = format!("search-{:?}", std::thread::current().id());
    let mut world = World::new(&name, case.exclusive, broken);
    let first = match case.ops[0] {
        Op::Offer(length) | Op::Claim(length, _) => {
            (length / LARGEST * (LARGEST + 32) + (length % LARGEST + 32).next_multiple_of(32))
                as i64
        }
    };
    let fill = match case.place {
        Place::Inside => 192,
        Place::Exact => TERM - first,
        Place::Trips => TERM - 32,
        Place::AgainInside => 3 * TERM + 192,
        Place::AgainExact => 4 * TERM - first,
        Place::AgainTrips => 4 * TERM - 32,
        Place::AtLimit => 4 * TERM + 4_096 - 32,
    };
    let held = if case.place == Place::AtLimit {
        fill + 32 - TERM / 2
    } else {
        0
    };
    let mut stopped = None;
    let mut steps = 0;
    world.add(fill, held, case.ops.clone(), case.slotless);
    if held > 0 {
        world.readers[0].until = held;
    }
    if case.beside == Beside::Another {
        world.share();
    }
    let mut turns = 0;
    while !world.actors[0].gone && world.actors[0].died.is_none() {
        turns += 1;
        assert!(
            turns < 20_000,
            "no end: {case:?}, step {stop}, {then:?}, at {:?}",
            world.actors[0].at
        );
        if world.actors[0].filled && world.actors[0].at.is_none() && steps > 1 {
            // It waits at the limit: the reader goes on.
            world.readers[0].until = i64::MAX;
        }
        if let Some(at) = world.actors[0].at {
            if steps == stop {
                stopped = Some(at);
                world.readers[0].until = i64::MAX;
                match then {
                    Then::Stands(seconds) | Then::ClientGoes(seconds) => {
                        if matches!(then, Then::ClientGoes(_)) {
                            world.close_client(0);
                        }
                        for second in 0..seconds {
                            world.pass(SECOND);
                            world.talk();
                            if second == 8 {
                                world.join();
                            }
                        }
                    }
                    Then::Dies => {
                        world.kill(0);
                        break;
                    }
                }
            }
            if at == "rests" && !case.exclusive {
                world.come_late();
            }
            steps += 1;
        }
        world.step(0);
        let waits = world.actors[0].asked > 0 && world.actors[0].at.is_none();
        world.pass(if waits { SECOND } else { SECOND / 500 });
    }
    world.readers[0].until = i64::MAX;
    let known = world.judge();
    (stopped, known, world.findings())
}

/// Every case, every step and everything that happens there. Prints what was found, and
/// stops at the first fault when `first`. Returns how many runs had one.
fn every_step(what: &str, cases: &[Case], broken: &'static str, first: bool) -> usize {
    let mut found: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let (mut runs, mut ends, mut red) = (0, 0, 0);
    let began = std::time::Instant::now();
    'all: for case in cases {
        println!("{what}: {runs} runs, {red} red after {:?}; now {case:?}", began.elapsed());
        for then in THENS {
            for stop in 0.. {
                let (at, has_end, mut bad) = scene(case, stop, then, broken);
                let Some(at) = at else { break };
                if first && bad.iter().all(|fault| known(fault)) {
                    bad.clear();
                }
                runs += 1;
                ends += usize::from(has_end);
                red += usize::from(!bad.is_empty());
                for fault in bad {
                    found
                        .entry(fault)
                        .or_insert_with_key(|fault| {
                            let example = format!("{case:?}, step {stop} \"{at}\", {then:?}");
                            println!("{what}: FOUND {fault}; {example}");
                            (0, example)
                        })
                        .0 += 1;
                }
                if first && red > 0 {
                    break 'all;
                }
            }
        }
    }
    println!("{what}: {runs} runs, {ends} with an end, {red} red");
    for (fault, (times, example)) in found {
        println!("{what}:   {times} x {fault}; first: {example}");
    }
    red
}

#[test]
fn every_step_of_an_exclusive_publisher() {
    assert_eq!(every_step("exclusive", &cases(true), "", false), 0);
}

#[test]
fn every_step_of_a_shared_publisher() {
    assert_eq!(every_step("shared", &cases(false), "", false), 0);
}

#[test]
fn every_step_of_a_publisher_without_a_slot() {
    let cases: Vec<Case> = cases(false)
        .into_iter()
        .map(|case| Case {
            slotless: true,
            ..case
        })
        .collect();
    assert_eq!(every_step("no slot", &cases, "", false), 0);
}

/// xorshift64*: the same seed, the same schedule.
struct Chance(u64);

impl Chance {
    fn below(&mut self, bound: u64) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 32) % bound
    }
}

/// Up to three publishers of one stream, several stops, deaths, closes and joins.
fn by_chance(seed: u64, broken: &'static str) -> (bool, BTreeSet<String>) {
    by_chance_of(seed, broken, false)
}

/// The same, and with `twins` the second or the third is of another's client.
fn by_chance_of(seed: u64, broken: &'static str, twins: bool) -> (bool, BTreeSet<String>) {
    let mut chance = Chance(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let exclusive = chance.below(5) == 0;
    let name = format!("chance-{:?}", std::thread::current().id());
    let mut world = World::new(&name, exclusive, broken);
    let publishers = if exclusive { 1 } else { 2 + chance.below(2) };
    // The third comes while the others are at work.
    let late = 10 + chance.below(60);
    let mut third = None;
    for who in 0..publishers {
        let ops = (0..1 + chance.below(4))
            .map(|_| match chance.below(8) {
                0..=2 => Op::Offer(chance.below(200) as usize + 1),
                3 | 4 => Op::Offer(LARGEST + 1 + chance.below(2_000) as usize),
                5 => Op::Claim(100, After::Commit),
                6 => Op::Claim(100, After::Abort),
                _ => Op::Claim(100, After::Forget),
            })
            .collect();
        if who == 2 {
            third = Some(ops);
            continue;
        }
        let fill = if who > 0 {
            0
        } else if chance.below(3) == 0 {
            192
        } else {
            TERM - 32 * (1 + chance.below(60) as i64)
        };
        let slotless = !exclusive && chance.below(12) == 0;
        let twin = (twins && who == 1 && chance.below(2) == 0).then_some(0);
        let lives = |actor: &Actor| actor.lock.is_some() && !actor.client_removed;
        let twin = twin.filter(|&twin: &usize| lives(&world.actors[twin]));
        world.add_of(twin, fill, 0, ops, slotless);
        // The first brings the stream to its place before another is there.
        while who == 0 && !world.actors[0].filled {
            world.step(0);
            world.pass(SECOND / 500);
        }
    }
    for turn in 0..90 + chance.below(200) {
        if turn == late
            && world.open()
            && let Some(ops) = third.take()
        {
            let twin = twins.then(|| chance.below(world.actors.len() as u64) as usize);
            let lives = |actor: &Actor| actor.lock.is_some() && !actor.client_removed;
            let twin = twin.filter(|&twin| lives(&world.actors[twin]));
            world.add_of(twin, 0, 0, ops, false);
        }
        let publishers = world.actors.len() as u64;
        let who = chance.below(publishers) as usize;
        match chance.below(100) {
            0..=69 => {
                world.step(who);
            }
            70..=79 => world.pass(SECOND / 500),
            80..=88 => world.pass(SECOND),
            89..=93 => {
                // One stands still, and the others go on beside it.
                for _ in 0..3 + chance.below(20) {
                    for other in 0..publishers as usize {
                        for _ in 0..chance.below(6) {
                            if other != who {
                                world.step(other);
                            }
                        }
                    }
                    world.pass(SECOND);
                }
            }
            94 | 95 => world.kill(who),
            96 | 97 => world.close_client(who),
            _ => {
                if world.readers.len() < 6 {
                    world.join();
                }
            }
        }
    }
    let known = world.judge();
    (known, world.findings())
}

/// Seeds from `SEARCH_SEED` on, `SEARCH_RUNS` of them.
fn known(fault: &str) -> bool {
    fault == JOINING || fault == LEAVING || fault.starts_with('[')
}

fn seeds(what: &str, broken: &'static str, runs: u64, first: bool) -> usize {
    let number = |name: &str, or: u64| {
        std::env::var(name)
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(or)
    };
    let begin = number("SEARCH_SEED", 1);
    let runs = number("SEARCH_RUNS", runs);
    let mut found: BTreeMap<String, (usize, u64)> = BTreeMap::new();
    let mut lost: BTreeMap<String, Vec<u64>> = BTreeMap::new();
    let (mut done, mut ends, mut red) = (0, 0, 0);
    for seed in begin..begin + runs {
        let (has_end, mut bad) = by_chance(seed, broken);
        if first && bad.iter().all(|fault| known(fault)) {
            bad.clear();
        }
        done += 1;
        ends += usize::from(has_end);
        red += usize::from(!bad.is_empty());
        if bad.iter().any(|fault| fault.contains("did not get the message whole")) {
            let whole: Vec<&str> = bad.iter().map(String::as_str).collect();
            lost.entry(whole.join(" | ")).or_default().push(seed);
        }
        for fault in bad {
            found.entry(fault).or_insert((0, seed)).0 += 1;
        }
        if first && red > 0 {
            break;
        }
    }
    println!("{what}: {done} runs from seed {begin}, {ends} with an end, {red} red");
    for (fault, (times, seed)) in found {
        println!("{what}:   {times} x {fault}; first: seed {seed}");
    }
    for (whole, seeds) in lost {
        println!("{what}: LOST {} x {whole}; seeds {seeds:?}", seeds.len());
    }
    red
}

#[test]
fn several_publishers_by_chance() {
    assert_eq!(seeds("chance", "", 10_000, true), 0);
}

/// Seeds in which two publishers are of one client.
#[test]
fn two_of_one_client_by_chance() {
    let (mut red, mut joining) = (0, 0);
    for seed in 1..=8_000 {
        let (_, bad) = by_chance_of(seed, "", true);
        if bad.is_empty() {
            continue;
        }
        if bad.iter().all(|fault| known(fault)) {
            joining += 1;
            continue;
        }
        red += 1;
        println!("twins: seed {seed}: {bad:?}");
    }
    println!("twins: 8000 runs from seed 1, {joining} of the draft's rule, {red} red");
    assert_eq!(red, 0);
}

/// A client with two publishers goes while the second has no slot yet. Then the first drops
/// its handle or stays, the second takes its slot or does not, before or after that, and a
/// publisher of another client dies in a claim. The place is padded and the stream goes on
/// once the slots of both were there to see; while one has none, the draft's rule holds.
#[test]
fn a_client_with_two_publishers_goes() {
    assert_eq!(two_of_one_client_that_goes("of one client", ""), 0);
}

fn two_of_one_client_that_goes(what: &str, broken: &'static str) -> usize {
    let mut found: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let (mut runs, mut red) = (0, 0);
    for first in [None, Some(0), Some(2), Some(5)] {
        for second in [None, Some(0), Some(1), Some(3), Some(6)] {
            for dies in [false, true] {
                for late in [0, 3, 12, 20] {
                    for stands in [false, true] {
                        let name = format!("of-one-{:?}", std::thread::current().id());
                        let mut world = World::new(&name, false, broken);
                        let one = || vec![Op::Offer(50)];
                        world.add(192, 0, one(), false);
                        while !world.actors[0].filled {
                            world.step(0);
                            world.pass(SECOND / 500);
                        }
                        world.add_of(Some(0), 0, 0, one(), false);
                        // The third stays, so that the stream has one that lives.
                        world.share();
                        world.add(0, 0, vec![Op::Claim(20, After::Commit)], false);
                        world.close_client(0);
                        for second_of in 0..late + 30 {
                            if first == Some(second_of) {
                                for _ in 0..40 {
                                    world.step(0);
                                }
                            }
                            // It takes its slot, and stands at its first step or goes on.
                            if second.is_some_and(|at| second_of >= at)
                                && world.actors[1].slot.is_none()
                            {
                                while !world.actors[1].gone && !world.actors[1].filled {
                                    world.step(1);
                                }
                                if stands {
                                    while world.actors[1].word == NO_WORD
                                        && !matches!(world.actors[1].at, Some("rests"))
                                        && !world.actors[1].gone
                                    {
                                        world.step(1);
                                        world.pass(0);
                                    }
                                }
                            }
                            if second_of == late {
                                while !matches!(world.actors[2].at, Some("in the claim" | "rests")) {
                                    world.step(2);
                                }
                                if dies {
                                    world.kill(2);
                                }
                            }
                            world.pass(SECOND);
                        }
                        world.judge();
                        runs += 1;
                        let bad = world.findings();
                        red += usize::from(!bad.iter().all(|fault| known(fault)));
                        for fault in bad {
                            let example = format!(
                                "the first goes {first:?}, the second's slot {second:?}, stands {stands}, a third in a claim at {late}, dies {dies}"
                            );
                            found.entry(fault).or_insert((0, example)).0 += 1;
                        }
                    }
                }
            }
        }
    }
    println!("{what}: {runs} runs, {red} red");
    for (fault, (times, example)) in found {
        println!("{what}:   {times} x {fault}; first: {example}");
    }
    red
}

/// Ten times as many, in four parts.
macro_rules! more {
    ($($name:ident $begin:literal)*) => {
        $(
            #[test]
            #[ignore = "ten thousand seeds"]
            fn $name() {
                let (mut red, mut joining, mut leaving) = (0, 0, 0);
                for seed in $begin..$begin + 10_000 {
                    let (_, bad) = by_chance(seed, "");
                    leaving += usize::from(bad.contains(LEAVING));
                    if !bad.is_empty() && bad.iter().all(|fault| known(fault)) {
                        joining += 1;
                    } else if !bad.is_empty() {
                        red += 1;
                        println!("more: seed {seed}: {bad:?}");
                    }
                }
                println!("more: 10000 runs from seed {}, {joining} of the draft's rule, {leaving} of them leaving, {red} red", $begin);
                assert_eq!(red, 0);
            }
        )*
    };
}

more! {
    more_by_chance_1 10_001
    more_by_chance_2 20_001
    more_by_chance_3 30_001
    more_by_chance_4 40_001
}

/// What becomes of one of two that stand in a claim at once.
#[derive(Clone, Copy, Debug)]
enum Fate {
    /// It goes on after so many looks.
    GoesOn(i64),
    Dies(i64),
    /// Its client closes, and its handle goes on at the end.
    Closes(i64),
    /// Its client closes, and its process dies a look later.
    ClosesAndDies(i64),
    /// Its client closes at the first look, and the handle goes on at this one.
    ClosedAndGoesOn(i64),
}

/// Two publishers stand, each before one of its steps, and a third one that lives shares
/// the stream or nobody does.
fn two(stops: [usize; 2], fates: [Fate; 2], third: bool, broken: &'static str) -> Option<BTreeSet<String>> {
    let name = format!("two-{:?}", std::thread::current().id());
    let mut world = World::new(&name, false, broken);
    world.add(192, 0, vec![Op::Offer(100), Op::Offer(50)], false);
    while !world.actors[0].filled {
        world.step(0);
        world.pass(SECOND / 500);
    }
    world.add(0, 0, vec![Op::Claim(100, After::Commit), Op::Offer(50)], false);
    while !world.actors[1].filled {
        world.step(1);
        world.pass(SECOND / 500);
    }
    if third {
        world.share();
    }
    for (who, stop) in stops.into_iter().enumerate() {
        for _ in 0..=stop {
            world.step(who);
        }
        if matches!(world.actors[who].at, None | Some("rests")) {
            return None;
        }
    }
    for look in 0..22 {
        for (who, fate) in fates.into_iter().enumerate() {
            match fate {
                Fate::GoesOn(at) if look >= at => world.step(who),
                Fate::Dies(at) if look == at => world.kill(who),
                Fate::Closes(at) if look == at => world.close_client(who),
                Fate::ClosesAndDies(at) if look == at => world.close_client(who),
                Fate::ClosesAndDies(at) if look == at + 1 => world.kill(who),
                Fate::ClosedAndGoesOn(_) if look == 0 => world.close_client(who),
                Fate::ClosedAndGoesOn(at) if look >= at => world.step(who),
                _ => {}
            }
        }
        world.pass(SECOND);
        world.talk();
    }
    world.judge();
    Some(world.findings())
}

/// Every two steps at which two publishers stand at once, and what becomes of them about
/// the fifteenth look.
#[test]
fn two_that_stand_at_once() {
    let mut found: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let (mut runs, mut red) = (0, 0);
    let mut firsts = Vec::new();
    for at in [0, 6, 12, 13, 14, 15, 16] {
        firsts.extend([
            Fate::Dies(at),
            Fate::Closes(at),
            Fate::ClosesAndDies(at),
            Fate::ClosedAndGoesOn(at),
        ]);
    }
    let seconds = [Fate::GoesOn(3), Fate::GoesOn(14), Fate::GoesOn(21), Fate::Dies(9), Fate::Closes(9)];
    for third in [false, true] {
        for swapped in [false, true] {
            for (&a, &b) in firsts.iter().flat_map(|a| seconds.iter().map(move |b| (a, b))) {
                let fates = if swapped { [b, a] } else { [a, b] };
                for stops in (0..8).flat_map(|i| (0..8).map(move |j| [i, j])) {
                    let Some(bad) = two(stops, fates, third, "") else {
                        continue;
                    };
                    runs += 1;
                    red += usize::from(!bad.is_empty());
                    for fault in bad {
                        let example = format!("steps {stops:?}, {fates:?}, third {third}");
                        found.entry(fault).or_insert((0, example)).0 += 1;
                    }
                }
            }
        }
    }
    println!("two: {runs} runs, {red} red");
    for (fault, (times, example)) in found {
        println!("two:   {times} x {fault}; first: {example}");
    }
    assert_eq!(red, 0);
}

/// What the publisher in the claim is when another one joins its stream.
#[derive(Clone, Copy, Debug)]
enum Holder {
    Lives,
    /// It died a look before.
    Died,
    /// It dies, and the join is the driver's next step.
    Dies,
    /// It dies, its client is removed and the join is served, in one pass.
    DiesAndIsRemoved,
    /// Its client is removed in the same pass, and its handle lives.
    IsRemoved,
    /// Its client went at the first look, and it dies now.
    RemovedAndDies,
}

/// A lone publisher stands before its step `stop` for `looks` looks, and then another one
/// joins, or the client of the holder itself.
fn join_past(
    op: Op,
    stop: usize,
    looks: i64,
    holder: Holder,
    own: bool,
    on_after: i64,
) -> Option<BTreeSet<String>> {
    let name = format!("join-{:?}", std::thread::current().id());
    let mut world = World::new(&name, false, "");
    world.add(192, 0, vec![op, Op::Offer(50)], false);
    while !world.actors[0].filled {
        world.step(0);
        world.pass(SECOND / 500);
    }
    for _ in 0..=stop {
        world.step(0);
    }
    if matches!(world.actors[0].at, None | Some("rests")) {
        return None;
    }
    for look in 0..looks {
        match holder {
            Holder::Died if look == looks - 1 => world.kill(0),
            Holder::RemovedAndDies if look == 0 => world.close_client(0),
            _ => {}
        }
        world.pass(SECOND);
    }
    match holder {
        Holder::Lives | Holder::Died => {}
        Holder::Dies | Holder::RemovedAndDies => world.kill(0),
        Holder::DiesAndIsRemoved => {
            world.kill(0);
            world.close_client(0);
        }
        Holder::IsRemoved => world.close_client(0),
    }
    if own {
        world.own_last = world.died;
        say!(world, "the holder's client adds the publication again");
        world.h.conductor.touch_client(1, world.now);
        world
            .h
            .conductor
            .add_publication(1, 62, STREAM, IPC_CHANNEL, false, world.now);
        world.joined();
    } else if world.open() {
        say!(world, "another one joins");
        world.share();
        if !world.open() {
            world.other = None;
        }
    }
    for _ in 0..on_after {
        world.pass(SECOND);
        world.talk();
    }
    while !world.actors[0].gone && world.actors[0].died.is_none() {
        world.step(0);
        world.pass(if world.actors[0].asked > 0 { SECOND } else { SECOND / 500 });
    }
    if own && !world.died {
        let id = world.id();
        world.h.conductor.remove_publication(1, id, 62, world.now);
    }
    world.judge();
    Some(world.findings())
}

/// A join while the holder is dead, while it lives, in the step in which it dies and in the
/// pass in which it is removed, by another client and by the holder's own.
#[test]
fn a_join_past_a_claim() {
    let mut found: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let (mut runs, mut red) = (0, 0);
    for op in [Op::Offer(100), Op::Offer(2_852), Op::Claim(100, After::Commit)] {
        for looks in [1, 3, 12, 13, 14, 15, 16, 17, 25] {
            for (holder, own) in [
                (Holder::Lives, false),
                (Holder::Died, false),
                (Holder::Dies, false),
                (Holder::DiesAndIsRemoved, false),
                (Holder::IsRemoved, false),
                (Holder::RemovedAndDies, false),
                (Holder::Lives, true),
                (Holder::Died, true),
                (Holder::Dies, true),
            ] {
                for on_after in [0, 3, 20] {
                    for stop in 0..12 {
                        let Some(bad) = join_past(op, stop, looks, holder, own, on_after) else {
                            break;
                        };
                        runs += 1;
                        red += usize::from(!bad.is_empty());
                        for fault in bad {
                            let example = format!(
                                "{op:?}, step {stop}, {looks} looks, {holder:?}, own {own}, on after {on_after}"
                            );
                            found.entry(fault).or_insert((0, example)).0 += 1;
                        }
                    }
                }
            }
        }
    }
    println!("join: {runs} runs, {red} red");
    for (fault, (times, example)) in found {
        println!("join:   {times} x {fault}; first: {example}");
    }
    assert_eq!(red, 0);
}

/// A publisher that was made and has never offered, beside one that dies at each of its
/// steps or forgets a claim: the place is padded and the stream goes on.
#[test]
fn an_idle_publisher_beside_one_that_dies() {
    let mut found: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let (mut runs, mut red) = (0, 0);
    for ops in programs() {
        for place in [Place::Inside, Place::Exact, Place::Trips] {
            for late in [0, 9, 13, 14, 15, 20] {
                for stop in 0.. {
                    let fill = match place {
                        Place::Exact => TERM - 128,
                        Place::Trips => TERM - 32,
                        _ => 192,
                    };
                    let name = format!("idle-{:?}", std::thread::current().id());
                    let mut world = World::new(&name, false, "");
                    world.add(fill, 0, ops.clone(), false);
                    while !world.actors[0].filled {
                        world.step(0);
                        world.pass(SECOND / 500);
                    }
                    world.share();
                    let mut steps = 0;
                    while steps <= stop && !world.actors[0].gone {
                        world.step(0);
                        world.pass(SECOND / 500);
                        steps += 1;
                    }
                    if world.actors[0].gone {
                        break;
                    }
                    for _ in 0..late {
                        world.pass(SECOND);
                    }
                    let open = world.open();
                    world.kill(0);
                    for _ in 0..80 {
                        world.pass(SECOND);
                    }
                    // One that stood for fifteen looks while it lived ends the stream.
                    if open && !world.open() {
                        world.bad.insert("the idle one's stream was ended".into());
                    }
                    let stands = world.log.producer_position().unwrap_or(0);
                    if world.open() && world.readers.iter().any(|it| it.reader.position() != stands) {
                        world.bad.insert("the idle one's stream stands still".into());
                    }
                    world.judge();
                    runs += 1;
                    let bad = world.findings();
                    red += usize::from(!bad.is_empty());
                    for fault in bad {
                        let example = format!("{ops:?}, {place:?}, step {stop}, dies after {late}");
                        found.entry(fault).or_insert((0, example)).0 += 1;
                    }
                }
            }
        }
    }
    println!("idle: {runs} runs, {red} red");
    for (fault, (times, example)) in found {
        println!("idle:   {times} x {fault}; first: {example}");
    }
    assert_eq!(red, 0);
}

/// Where the driver is when a publisher goes on inside what it does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum During {
    /// The pass after so many looks.
    Look(usize),
    /// The close of its client, after so many seconds.
    Close(usize),
    /// The pass after the close of its client.
    AfterClose,
    /// Another publisher's join after so many looks.
    Join(usize),
}

#[derive(Clone, Copy, Debug)]
struct Within {
    exclusive: bool,
    ops: usize,
    place: Place,
    /// Another publisher died in the claim that the reader stands at.
    beside_dead: bool,
    /// The step that the publisher stands at, of its own.
    stop: usize,
    during: During,
    point: usize,
    steps: usize,
}

/// One run with a publisher's steps inside one thing the driver does. None when the
/// publisher has no such step or is done there; else the driver's step, or none when it
/// has no such one.
#[allow(clippy::type_complexity)]
fn within(case: Within, broken: &'static str) -> Option<(Option<&'static str>, BTreeSet<String>)> {
    let name = format!("within-{:?}", std::thread::current().id());
    let mut world = World::new(&name, case.exclusive, broken);
    let ops = programs()[case.ops].clone();
    let fill = match case.place {
        Place::Exact => TERM - 128,
        Place::Trips => TERM - 32,
        _ => 192,
    };
    // The dead one's claim of 64 bytes stands before the first message.
    let fill = if case.beside_dead { fill - 64 } else { fill };
    world.add(fill, 0, ops, false);
    while !world.actors[0].filled {
        world.step(0);
        world.pass(SECOND / 500);
    }
    if case.beside_dead {
        world.add(0, 0, vec![Op::Claim(20, After::Commit)], false);
        while world.actors[1].at != Some("in the claim") {
            world.step(1);
        }
        world.kill(1);
    }
    for _ in 0..=case.stop {
        if world.actors[0].gone {
            return None;
        }
        world.step(0);
    }
    if matches!(world.actors[0].at, None | Some("rests")) {
        return None;
    }
    let hit = match case.during {
        During::Look(looks) => {
            for _ in 0..looks {
                world.pass(SECOND);
            }
            world.arm(0, case.point, case.steps);
            world.pass(SECOND);
            world.disarm()
        }
        During::Close(seconds) => {
            for _ in 0..seconds {
                world.pass(SECOND);
            }
            world.arm(0, case.point, case.steps);
            world.close_client(0);
            world.disarm()
        }
        During::AfterClose => {
            world.close_client(0);
            world.arm(0, case.point, case.steps);
            world.pass(SECOND);
            world.disarm()
        }
        During::Join(looks) => {
            for _ in 0..looks {
                world.pass(SECOND);
            }
            world.arm(0, case.point, case.steps);
            if world.open() {
                world.share();
                if !world.open() {
                    world.other = None;
                }
            }
            world.disarm()
        }
    };
    for _ in 0..3 {
        world.pass(SECOND);
        world.talk();
    }
    world.judge();
    Some((hit, world.findings()))
}

/// What a part of the search inside the driver covers.
struct Part {
    exclusive: bool,
    beside_dead: bool,
    during: &'static [During],
    ops: &'static [usize],
}

const LOOKS: &[During] = &[During::Look(14), During::Look(15), During::Look(16)];
const CLOSES: &[During] = &[During::Close(0), During::AfterClose];
const BESIDE_ONE_THAT_DIED: Part = Part {
    exclusive: false,
    beside_dead: true,
    during: LOOKS,
    ops: &[1, 2],
};
const ALONE: Part = Part {
    exclusive: false,
    beside_dead: false,
    during: LOOKS,
    ops: &[1, 2],
};
const EXCLUSIVE: Part = Part {
    exclusive: true,
    beside_dead: false,
    during: LOOKS,
    ops: &[1, 2, 4],
};
const SHARED_CLOSES: Part = Part {
    exclusive: false,
    beside_dead: false,
    during: CLOSES,
    ops: &[1, 2],
};
const EXCLUSIVE_CLOSES: Part = Part {
    exclusive: true,
    beside_dead: false,
    during: CLOSES,
    ops: &[1, 2],
};
/// At a join the driver reads only once its looks are counted, at a holder that lives.
const JOINS: Part = Part {
    exclusive: false,
    beside_dead: false,
    during: &[During::Join(16), During::Join(20)],
    ops: &[1, 2],
};
/// The last look and the close of a client fall together, beside one that died.
const LATE_CLOSES: Part = Part {
    exclusive: false,
    beside_dead: true,
    during: &[During::Close(14), During::Close(15), During::Close(16)],
    ops: &[0, 1],
};

/// Every step of the driver in one look, close or join, and several numbers of steps that
/// a publisher takes there. Returns how many runs had a fault.
fn inside(what: &str, parts: &[Part], broken: &'static str, first: bool) -> usize {
    let mut found: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let mut at: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut red_at: BTreeMap<&'static str, usize> = BTreeMap::new();
    let (mut runs, mut red) = (0, 0);
    let began = std::time::Instant::now();
    let mut set = Vec::new();
    for part in parts {
        for &during in part.during {
            for place in [Place::Inside, Place::Exact] {
                for &ops in part.ops {
                    set.push((part.exclusive, part.beside_dead, during, place, ops));
                }
            }
        }
    }
    'all: for (exclusive, beside_dead, during, place, ops) in set {
        println!("{what}: {runs} runs, {red} red after {:?}; now {during:?}, {place:?}, {ops}", began.elapsed());
        'stops: for stop in 0..24 {
            for steps in [1, 2, 3, 5, 9] {
                for point in 0.. {
                    let case = Within {
                        exclusive,
                        ops,
                        place,
                        beside_dead,
                        stop,
                        during,
                        point,
                        steps,
                    };
                    let Some((hit, mut bad)) = within(case, broken) else {
                        break 'stops;
                    };
                    let Some(hit) = hit else { break };
                    if bad.iter().all(|fault| known(fault)) {
                        bad.clear();
                    }
                    runs += 1;
                    *at.entry(hit).or_default() += 1;
                    red += usize::from(!bad.is_empty());
                    if !bad.is_empty() {
                        *red_at.entry(hit).or_default() += 1;
                    }
                    for fault in bad {
                        let example = format!("{case:?} at \"{hit}\"");
                        found.entry(fault).or_insert((0, example)).0 += 1;
                    }
                    if first && red > 0 {
                        break 'all;
                    }
                }
            }
        }
    }
    println!("{what}: {runs} runs, {red} red after {:?}; the driver's steps {at:?}", began.elapsed());
    println!("{what}: red at {red_at:?}");
    for (fault, (times, example)) in found {
        println!("{what}:   {times} x {fault}; first: {example}");
    }
    assert!(runs > 0, "{what}: the driver has no step there");
    red
}

macro_rules! insides {
    ($($name:ident $part:ident)*) => {
        $(
            #[test]
            fn $name() {
                assert_eq!(inside(stringify!($name), &[$part], "", false), 0);
            }
        )*
    };
}

insides! {
    inside_a_look_beside_one_that_died BESIDE_ONE_THAT_DIED
    inside_a_look_alone ALONE
    inside_a_look_of_an_exclusive_one EXCLUSIVE
    inside_a_close SHARED_CLOSES
    inside_a_close_of_an_exclusive_one EXCLUSIVE_CLOSES
    inside_a_join JOINS
    inside_a_late_close LATE_CLOSES
}

/// What the first publisher does in the claim at which the reader stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum First {
    Dies,
    Forgets,
    Lives,
}

/// What the driver does while the one that joins goes on inside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Meets {
    Look(usize),
    /// The first one's client is closed, the second's, or both, the second's last.
    FirstCloses,
    SecondCloses,
    BothClose,
    /// The second's client went at the first look.
    LookAfterItWent,
    /// A third one joins.
    Join,
}

/// A second publisher is registered and has taken `stop` steps of its own, to its slot and
/// on, and takes `steps` more at one step of the driver.
#[derive(Clone, Copy, Debug)]
struct Joining {
    first: First,
    /// It is registered after so many looks.
    after: usize,
    /// The driver cannot ask whether its client lives: the lock's file has no name.
    unasked: bool,
    meets: Meets,
    stop: usize,
    point: usize,
    steps: usize,
}

#[allow(clippy::type_complexity)]
fn joining(case: Joining, broken: &'static str) -> Option<(Option<&'static str>, BTreeSet<String>)> {
    let name = format!("joining-{:?}", std::thread::current().id());
    let mut world = World::new(&name, false, broken);
    let after = if case.first == First::Forgets { After::Forget } else { After::Commit };
    world.add(192, 0, vec![Op::Claim(20, after)], false);
    while !world.actors[0].filled {
        world.step(0);
        world.pass(SECOND / 500);
    }
    while world.actors[0].at != Some("in the claim") {
        world.step(0);
    }
    match case.first {
        First::Dies => world.kill(0),
        First::Lives => {}
        First::Forgets => {
            while !world.actors[0].gone && world.actors[0].at != Some("rests") {
                world.step(0);
            }
        }
    }
    let looks = match case.meets {
        Meets::Look(looks) => looks,
        _ => 15,
    };
    for look in 0..looks {
        if look == case.after {
            // The first one's client was given up, and its stream closed with it.
            if !world.open() {
                return None;
            }
            world.add(0, 0, vec![Op::Offer(50), Op::Claim(30, After::Commit)], false);
            for _ in 0..case.stop {
                world.step(1);
            }
            if matches!(world.actors[1].at, Some("rests")) || world.actors[1].gone {
                return None;
            }
            if case.unasked {
                let path = world.h.conductor.client_lock_path(world.actors[1].client);
                std::fs::remove_file(path).expect("its name goes");
            }
            if case.meets == Meets::LookAfterItWent {
                world.close_client(1);
            }
        }
        world.pass(SECOND);
    }
    if case.meets == Meets::BothClose {
        world.close_client(0);
    }
    world.arm(1, case.point, case.steps);
    match case.meets {
        Meets::Look(_) | Meets::LookAfterItWent => world.pass(SECOND),
        Meets::FirstCloses => world.close_client(0),
        Meets::SecondCloses | Meets::BothClose => world.close_client(1),
        Meets::Join => {
            if world.open() {
                world.share();
                if !world.open() {
                    world.other = None;
                }
            }
        }
    }
    let hit = world.disarm();
    for _ in 0..3 {
        world.pass(SECOND);
        world.talk();
    }
    world.judge();
    Some((hit, world.findings()))
}

fn joinings(what: &str, first: First, broken: &'static str) -> usize {
    let mut found: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let mut at: BTreeMap<&'static str, usize> = BTreeMap::new();
    let (mut runs, mut red) = (0, 0);
    let began = std::time::Instant::now();
    for meets in [
        Meets::Look(14),
        Meets::Look(15),
        Meets::Look(16),
        Meets::FirstCloses,
        Meets::SecondCloses,
        Meets::BothClose,
        Meets::LookAfterItWent,
        Meets::Join,
    ] {
        for after in [0, 1, 13] {
            for unasked in [false, true] {
                'stops: for stop in 0..12 {
                    for steps in [1, 2, 4, 8] {
                        for point in 0.. {
                            let case = Joining { first, after, unasked, meets, stop, point, steps };
                            let Some((hit, bad)) = joining(case, broken) else {
                                break 'stops;
                            };
                            let Some(hit) = hit else { break };
                            runs += 1;
                            *at.entry(hit).or_default() += 1;
                            red += usize::from(!bad.iter().all(|fault| known(fault)));
                            for fault in bad {
                                let example = format!("{case:?} at \"{hit}\"");
                                found.entry(fault).or_insert((0, example)).0 += 1;
                            }
                        }
                    }
                }
            }
        }
    }
    println!("{what}: {runs} runs, {red} red after {:?}; the driver's steps {at:?}", began.elapsed());
    for (fault, (times, example)) in found {
        println!("{what}:   {times} x {fault}; first: {example}");
    }
    assert!(runs > 0, "{what}: no run");
    red
}

#[test]
fn one_joins_beside_one_that_died() {
    assert_eq!(joinings("joins, the first died", First::Dies, ""), 0);
}

#[test]
fn one_joins_beside_one_that_forgot() {
    assert_eq!(joinings("joins, the first forgot", First::Forgets, ""), 0);
}

#[test]
fn one_joins_beside_one_that_lives() {
    assert_eq!(joinings("joins, the first lives", First::Lives, ""), 0);
}

/// Who stands is asked before the place at a join. Who had no slot in fifteen looks stood
/// there either way.
#[test]
fn order_who_stands_at_a_join() {
    let rule = "the place before who stands";
    let mut red = inside("order at a join", &[JOINS], rule, false);
    for first in [First::Dies, First::Lives] {
        red += joinings("order at a join, one joins", first, rule);
    }
    assert_eq!(red, 0);
}

/// The driver's reads in another order, or one of them left out: is a fault found?
macro_rules! orders {
    ($($name:ident $part:ident $red:literal $rule:literal)*) => {
        $(
            #[test]
            fn $name() {
                let what = format!("order without \"{}\"", $rule);
                let red = inside(&what, &[$part], $rule, true);
                assert_eq!(red > 0, $red, "without \"{}\"", $rule);
            }
        )*
    };
}

// The place that a look found open is read once more before it is padded. So the order of
// the word and the place, and the second look at an exclusive one, are each held twice:
// it takes both guards out to lose a message.
orders! {
    order_the_tail_before_the_word LATE_CLOSES true "the tail before the word"
    order_the_close_before_the_word SHARED_CLOSES true "the close before the word"
    order_the_exclusive_close EXCLUSIVE_CLOSES true "asked before the tail"
    order_the_settling EXCLUSIVE_CLOSES true "the settling asks first"
    order_the_place_again_alone BESIDE_ONE_THAT_DIED false "the place again before the padding"
    order_the_place_again_exclusive EXCLUSIVE false "the place again before the padding"
    order_the_word_before_the_place ALONE false "the word before the place"
    order_the_word_and_the_place_again ALONE true
        "the word before the place and the place again before the padding"
    order_the_second_look EXCLUSIVE false "the second look"
    order_the_second_look_and_the_place_again EXCLUSIVE true
        "the second look and the place again before the padding"
    order_the_proof_alone EXCLUSIVE false "the proof before the second look"
    order_the_proof_and_the_place_again EXCLUSIVE true
        "the proof before the second look and the place again before the padding"
}

/// The holder of a claim goes on in the step in which another one joins, or commits, claims
/// again at the next place and stands still there: the stream is ended only over a claim
/// that it has stood at in all fifteen looks.
#[test]
fn a_join_after_the_holder_went_on() {
    let mut found: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let (mut runs, mut red) = (0, 0);
    let ops = vec![Op::Claim(100, After::Commit), Op::Claim(50, After::Commit)];
    for looks in [14, 15, 16, 20] {
        for dead in [false, true] {
            for stands in [0, 1, 5, 13, 14, 15, 16, 20] {
                for stop in 0..10 {
                    for steps in 0..18 {
                        let name = format!("went-on-{:?}", std::thread::current().id());
                        let mut world = World::new(&name, false, "");
                        world.add(192, 0, ops.clone(), false);
                        while !world.actors[0].filled {
                            world.step(0);
                            world.pass(SECOND / 500);
                        }
                        for _ in 0..=stop {
                            world.step(0);
                        }
                        // One that dies in a claim behind it.
                        if dead {
                            world.add(0, 0, vec![Op::Claim(20, After::Commit)], false);
                            while world.open() && world.actors[1].at != Some("in the claim") {
                                world.step(1);
                            }
                            world.kill(1);
                        }
                        for _ in 0..looks {
                            world.pass(SECOND);
                        }
                        for _ in 0..steps {
                            world.step(0);
                        }
                        for _ in 0..stands {
                            world.pass(SECOND);
                        }
                        if world.open() {
                            world.share();
                            if !world.open() {
                                world.other = None;
                                // What a join ends is the claim that one that lives has
                                // stood at in all fifteen looks: its word says so.
                                world.pass(0);
                            }
                        }
                        world.judge();
                        runs += 1;
                        let bad = world.findings();
                        red += usize::from(!bad.is_empty());
                        for fault in bad {
                            let example = format!(
                                "{looks} looks at step {stop}, {steps} steps, stands {stands}, one dead {dead}"
                            );
                            found.entry(fault).or_insert((0, example)).0 += 1;
                        }
                    }
                }
            }
        }
    }
    println!("went on: {runs} runs, {red} red");
    for (fault, (times, example)) in found {
        println!("went on:   {times} x {fault}; first: {example}");
    }
    assert_eq!(red, 0);
}

/// One hangs in a claim and its process is killed then, while another goes on: the claim is
/// padded, whenever the kill falls and whatever the driver does first in a cycle, the last
/// look or the client's end by its timeout. The driver runs its own whole cycle here.
/// With `tries`, its first so many tries of the dead one's lock after the kill fail.
fn killed_while_hung(what: &str, cycle: i64, tries: u32, broken: &'static str) -> usize {
    let mut found: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let (mut runs, mut red) = (0, 0);
    for hung in (0..32).map(|half| half * SECOND / 2) {
        for off in 0..5 {
            for talks_at in [0, 1, 3] {
                let name = format!("hung-{:?}", std::thread::current().id());
                let mut world = World::new(&name, false, broken);
                world.add(192, 0, vec![Op::Claim(100, After::Commit)], false);
                while world.actors[0].at != Some("in the claim") {
                    world.step(0);
                    world.pass(SECOND / 500);
                }
                world.share();
                world.whole = true;
                // The looks begin at the first cycle that finds the claim, and the kill
                // and the other one's messages fall at every place between two of them.
                let killed = hung + off * cycle;
                let mut passed = 0;
                let mut talked = 0;
                let mut spare = None;
                while passed < 32 * SECOND {
                    // Over one that lives the stream is ended by the rule: nothing to ask.
                    if !world.open() && world.actors[0].died.is_none() {
                        break;
                    }
                    if passed >= killed && world.actors[0].died.is_none() {
                        world.kill(0);
                        if tries > 0 {
                            steps::set_failing(tries);
                            spare = Some(());
                        }
                    }
                    if passed >= talked * SECOND + talks_at * cycle {
                        world.talk();
                        talked += 1;
                    }
                    world.pass(cycle);
                    passed += cycle;
                }
                if spare.is_some() {
                    steps::set_failing(0);
                }
                let case = format!(
                    "killed after {} ms, cycles of {} ms, a message at {talks_at}",
                    killed / (SECOND / 1_000),
                    cycle / (SECOND / 1_000)
                );
                if world.actors[0].died.is_none() {
                    continue;
                }
                if !world.open() {
                    world.bad.insert("the stream was ended, and its holder was dead".into());
                } else if world.unblocked == 0 {
                    world.bad.insert("the claim of the dead one was not padded".into());
                }
                runs += 1;
                let bad = world.findings();
                red += usize::from(!bad.is_empty());
                for fault in bad {
                    found.entry(fault).or_insert((0, case.clone())).0 += 1;
                }
            }
        }
    }
    println!("{what}: {runs} runs, {red} red");
    for (fault, (times, example)) in found {
        println!("{what}:   {times} x {fault}; first: {example}");
    }
    red
}

#[test]
fn killed_while_hung_in_cycles_of_100_ms() {
    assert_eq!(killed_while_hung("hung, 100 ms", SECOND / 10, 0, ""), 0);
}

#[test]
fn killed_while_hung_in_cycles_of_20_ms() {
    assert_eq!(killed_while_hung("hung, 20 ms", SECOND / 50, 0, ""), 0);
}

/// What one try of the lock that fails does, though nobody holds it any more.
#[test]
fn killed_while_hung_and_a_try_of_the_lock_fails() {
    for tries in [1, 2, 3] {
        let what = format!("hung, {tries} failed");
        let red = killed_while_hung(&what, SECOND / 10, tries, "");
        // At the second failure in a row the driver says that it cannot tell.
        assert_eq!(red > 0, tries > 1, "{what}");
    }
}

/// A dead holder's lock cannot be taken at a join: the lone publisher's stream is ended, and
/// the one that joins has one of its own. What the dead one had committed is read, and no
/// reader is told an end that is not there.
#[test]
fn a_join_while_a_try_of_the_lock_fails() {
    let mut found: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let (mut runs, mut ended) = (0, 0);
    for op in [Op::Offer(100), Op::Offer(2_852), Op::Claim(100, After::Commit)] {
        for looks in [14, 15, 16, 17, 25] {
            for before in [0, 1, 2] {
                for stop in 0..12 {
                    let name = format!("join-fails-{:?}", std::thread::current().id());
                    let mut world = World::new(&name, false, "");
                    world.add(192, 0, vec![Op::Offer(40), op, Op::Offer(50)], false);
                    while !world.actors[0].filled {
                        world.step(0);
                        world.pass(SECOND / 500);
                    }
                    for _ in 0..=stop {
                        world.step(0);
                    }
                    if matches!(world.actors[0].at, None | Some("rests")) {
                        break;
                    }
                    for look in 0..looks {
                        if look + before == looks {
                            world.kill(0);
                        }
                        world.pass(SECOND);
                    }
                    world.kill(0);
                    steps::set_failing(1);
                    if world.open() {
                        world.share();
                        if !world.open() {
                            ended += 1;
                            world.other = None;
                        }
                    }
                    steps::set_failing(0);
                    for _ in 0..20 {
                        world.pass(SECOND);
                        world.talk();
                    }
                    world.judge();
                    runs += 1;
                    for fault in world.findings() {
                        let example = format!("{op:?}, step {stop}, {looks} looks, died {before} before");
                        found.entry(fault).or_insert((0, example)).0 += 1;
                    }
                }
            }
        }
    }
    println!("join, a try fails: {runs} runs, {ended} ended at the join");
    for (fault, (times, example)) in &found {
        println!("join, a try fails:   {times} x {fault}; first: {example}");
    }
    // That nobody who lives stood there is the price of the one try, and no lie.
    assert!(found.keys().all(|fault| fault == MOVED_ON || fault.starts_with('[')));
    assert!(ended > 0);
}

/// Schedules to read, step by step.
#[test]
#[ignore = "for its trace"]
fn traces() {
    TRACED.set(true);
    for seed in [47_691, 20_434, 23_354, 24_064, 25_054] {
        println!("== seed {seed}");
        println!("{:?}", by_chance(seed, ""));
    }
    for seed in [6_551] {
        println!("== twins, seed {seed}");
        println!("{:?}", by_chance_of(seed, "", true));
    }
    let mut case = cases(false).remove(0);
    case.slotless = true;
    for first in [true, false] {
        FIRST_JUDGE.set(first);
        println!("== the readers, judged {}", if first { "as at first" } else { "as now" });
        println!("{:?}", scene(&case, 0, Then::Stands(3), ""));
    }
    FIRST_JUDGE.set(false);
    TRACED.set(false);
}

/// The search goes without `rule` and has to find a fault.
fn finds(rule: &'static str) {
    let what = format!("without \"{rule}\"");
    if rule == "a second try" {
        assert!(killed_while_hung(&what, SECOND / 10, 1, rule) > 0);
        return;
    }
    if rule == "the slot names its registration" {
        // One client with one publisher does not show it.
        let red = two_of_one_client_that_goes(&what, rule);
        let mut kinds: BTreeMap<String, (usize, u64)> = BTreeMap::new();
        for seed in 1..=8_000 {
            for fault in by_chance_of(seed, rule, true).1 {
                if !fault.starts_with('[') {
                    kinds.entry(fault).or_insert((0, seed)).0 += 1;
                }
            }
        }
        let twins: usize = kinds.iter().filter(|(fault, _)| !known(fault)).map(|(_, it)| it.0).sum();
        println!("{what}: {red} red of the client that goes, {twins} of the seeds");
        for (fault, (times, seed)) in kinds {
            println!("{what}:   {times} x {fault}; first: seed {seed}");
        }
        assert!(red + twins > 0);
        return;
    }
    if seeds(&what, rule, 4_000, true) > 0 {
        return;
    }
    let mut cases = cases(true);
    cases.extend(self::cases(false));
    let slotless: Vec<Case> = self::cases(false)
        .into_iter()
        .map(|case| Case {
            slotless: true,
            ..case
        })
        .collect();
    cases.extend(slotless);
    let red = every_step(&what, &cases, rule, true);
    assert!(
        red > 0,
        "nothing was found without the rule \"{rule}\""
    );
}

macro_rules! rules {
    ($($name:ident $rule:literal)*) => {
        $(
            #[test]
            fn $name() {
                finds($rule);
            }
        )*
    };
}

rules! {
    without_the_word_before_the_add "word before the add"
    without_the_word_until_the_last_fragment "word until the last fragment"
    without_the_word_until_the_commit "word until the commit"
    without_a_look_at_ended "ended is read"
    without_a_store_behind "a store behind"
    without_the_lowest_word "the lowest word"
    without_the_lock "the lock"
    without_an_end_that_waits "the end waits"
    without_a_closed_tail "the tail is closed"
    without_fifteen_looks "fifteen looks"
    without_fifteen_looks_at_a_slot "fifteen looks at a slot"
    without_a_publisher_that_has_no_slot "no slot"
    without_a_new_count "a new count"
    without_a_dead_holders_lock "a dead holder's lock"
    without_a_slot_that_comes_late "a slot that comes late"
    without_the_registration_in_the_slot "the slot names its registration"
    without_a_second_try "a second try"
}

/// One run, by `SEARCH_ONLY=<exclusive|shared|slotless>:<case>:<step>:<then>`.
#[test]
#[ignore = "one run, for its trace"]
fn one_run() {
    let only = std::env::var("SEARCH_ONLY").expect("SEARCH_ONLY names the run");
    let parts: Vec<&str> = only.split(':').collect();
    let number = |at: usize| parts[at].parse::<usize>().expect("a number");
    let mut case = cases(parts[0] == "exclusive").remove(number(1));
    case.slotless = parts[0] == "slotless";
    let then = THENS[number(3)];
    println!("{case:?}, step {}, {then:?}", number(2));
    println!("{:?}", scene(&case, number(2), then, ""));
}

/// Whether the slot says whose it is, by the registration where it has one.
fn is_named(log: &LogBuffers, slot: usize, registration_id: i64) -> bool {
    log.publishers().any(|it| it.index == slot && it.registration_id == Some(registration_id))
}

/// The publisher of a registration, with a slot.
fn appender(log: &LogBuffers, client_id: i64, registration_id: i64) -> Result<TermAppender, cavalry_shm::log::LogError> {
    log.appender_of(client_id, registration_id)
}

/// The client closes: the driver forgets it, and its handles may live.
fn remove_client(h: &mut Harness, client_id: i64, now: i64) {
    h.conductor.remove_client(client_id, now);
}
