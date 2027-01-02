//! A publisher that stands still inside a message, and goes on later (work items 918 and
//! 924; ADR 0010, invariant 1). The driver pads a claim that has stood for the unblock
//! timeout, 15 s, so that a publisher that died does not hold its readers for good. A
//! publisher that was only held still writes there all the same when it goes on.
//!
//! The program judges what the readers and the publishers were **told**, and nothing of
//! how the driver works inside:
//!
//! - **told and missing:** a message whose publisher was told its position reaches every
//!   reader of the stream at that position, whole, or that reader is told a fault at or
//!   below it.
//! - **two streams:** two readers of one stream hold the same messages as far as both
//!   have read, a recording among them.
//! - **wrong bytes:** no reader is handed bytes that nobody offered, or a message twice.
//! - **ended for nothing:** the stream goes on where nobody who is alive stands in it for
//!   the unblock timeout. Without this rule a driver that ends every stream would pass.
//!
//! # A real pause
//!
//! The publisher P is a process of its own, this program started again, and `SIGSTOP`
//! holds it. A second publisher Y and two readers run in this process. R1 reads all the
//! time; R2 stands from the moment both are at P's claim until P has gone on.
//!
//! - **Inside a claim:** P claims, says so, and waits. It is stopped then.
//! - **Before its header:** P publishes without rest and is stopped at a moment of
//!   chance. This program then looks at the last claim in the log: with a length of 0
//!   the tail has moved and the header is not written, which is the place. With any
//!   other, P goes on and is stopped again. It needs no hook in the library. Not hit
//!   within the bound, the scene is `NOT MADE`, which is no pass.
//!
//! - **Between two offers, alone on its stream** (`alone-`): the driver times P out, the
//!   reader has everything and its image goes, and P goes on. Whatever P is told from
//!   then on has to be in what the reader got, or the reader was told a fault.
//!
//! - **Inside a message in three fragments, alone on its stream** (`fragments-`): P
//!   offers such messages without rest and is stopped at a moment of chance. This program
//!   looks at the last three frames in the log: the last message's first fragment is not
//!   committed (`-first-`), or it is and a later one is not (`-later-`). Any other stop
//!   does not count. Each fragment names itself, so each is judged as a message is.
//!   With `-thread-` this program sends P's client keepalive while P is stopped, as P's
//!   conductor would if one thread alone stood still; with `-process-` nobody does, and
//!   the driver gives P up after the client timeout.
//!
//! A program with no test harness, since it starts itself again. `cargo test -p
//! cavalry-client --test publisher_held_still -- <words>` runs the scenes whose names
//! hold one of the words, at most four at a time.

use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write as _;
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cavalry_client::{Cavalry, Fault, NULL_LENGTH, Offer, Publication};
use cavalry_driver::Driver;
use cavalry_proto::client_protocol::Command as ClientCommand;
use cavalry_shm::clock::epoch_time;
use cavalry_shm::command_ring::{CommandRing, Producer};
use cavalry_shm::counters::generated::{
    CLIENT_TIMED_OUT, COMMAND_RING_UNBLOCKED, LOG_BUFFER_REJECTED_FRAME, LOG_BUFFER_REJECTED_TAIL,
    PUBLICATION_CLAIMS_HELD, PUBLICATION_CLOSED_OVER_CLAIM, PUBLICATION_UNBLOCKED,
};
use cavalry_shm::counters::{CounterId, CountersReader};
use cavalry_shm::log::LogBuffers;

#[path = "../../cavalry-raft/tests/ports/mod.rs"]
mod ports;

const IPC: &str = "cavalry:ipc";
const STREAM: i32 = 918;
const REPLAYED: i32 = 919;

/// What the process started again is told: the driver's directory and the channel.
const ROLE: &str = "CAVALRY_HELD_STILL_ROLE";
const DIR: &str = "CAVALRY_HELD_STILL_DIR";
const CHANNEL: &str = "CAVALRY_HELD_STILL_CHANNEL";

/// Every message fills a frame, so that each term has the same places for frames and a
/// message three terms later has the place of the claim.
const BODY: usize = 1376;
const FRAME: i64 = 1408;

/// How often P is stopped in search of the place before its header.
const STOPS: usize = 20_000;

type Sent = (i64, u64, u64);

const P: u64 = 1;
const Y: u64 = 2;

fn name(writer: u64) -> &'static str {
    if writer == P { "P" } else { "Y" }
}

fn fill(body: &mut [u8], writer: u64, number: u64) {
    body[16..].fill((writer * 37 + number) as u8);
    body[..8].copy_from_slice(&writer.to_le_bytes());
    body[8..16].copy_from_slice(&number.to_le_bytes());
}

/// The writer and the number a body names, and whether the rest of it is theirs.
fn read_body(body: &[u8]) -> (u64, u64, bool) {
    let word = |at: usize| {
        body.get(at..at + 8).map_or(0, |bytes| {
            u64::from_le_bytes(bytes.try_into().expect("eight bytes"))
        })
    };
    let (writer, number) = (word(0), word(8));
    let whole = body.len() == BODY
        && (writer == P || writer == Y)
        && body[16..]
            .iter()
            .all(|&byte| byte == (writer.wrapping_mul(37).wrapping_add(number)) as u8);
    (writer, number, whole)
}

/// Publishes one message in place, and returns where it stands.
fn publish(publication: &mut Publication, writer: u64, number: u64) -> Result<i64, Offer> {
    let mut claim = publication.try_claim(BODY)?;
    fill(claim.body(), writer, number);
    Ok(claim.commit() - FRAME)
}

/// Publishes one message of three full fragments, each of which names itself as a message
/// does, and returns where its first stands.
fn publish_three(publication: &mut Publication, writer: u64, number: u64) -> Result<i64, Offer> {
    let mut message = [0; 3 * BODY];
    for (piece, number) in message.chunks_mut(BODY).zip(number..) {
        fill(piece, writer, number);
    }
    Ok(publication.offer(&message)? - 3 * FRAME)
}

/// The same, tried again while nothing but time is in the way.
fn publish_within(
    publication: &mut Publication,
    writer: u64,
    number: u64,
    limit: Duration,
) -> Result<i64, Offer> {
    let deadline = Instant::now() + limit;
    loop {
        match publish(publication, writer, number) {
            Err(wait @ (Offer::NotConnected | Offer::BackPressured | Offer::AdminAction)) => {
                if Instant::now() > deadline {
                    return Err(wait);
                }
                std::thread::sleep(Duration::from_micros(50));
            }
            other => return other,
        }
    }
}

// ---------------------------------------------------------------------------------------
// P, the process that is held still
// ---------------------------------------------------------------------------------------

/// Claims a command in the driver's ring, says so and commits it never: where a process
/// stands that is killed while its client sends a keepalive.
fn stand_in_a_command() -> ! {
    let dir = PathBuf::from(std::env::var(DIR).expect("the driver's directory"));
    let ring = CommandRing::open(&dir, true).expect("the command ring opens");
    let mut producer = ring
        .producer(Duration::from_secs(10))
        .expect("a producer of commands");
    let _claim = producer
        .try_claim(1, 16, epoch_time())
        .expect("a command is claimed");
    println!("claimed a command");
    loop {
        std::thread::sleep(Duration::from_secs(60));
    }
}

/// P's life: it does what each line of its input says, and says what it was told.
fn publisher(exclusive: bool) {
    let (dir, channel) = (
        std::env::var(DIR).expect("the driver's directory"),
        std::env::var(CHANNEL).expect("the channel"),
    );
    let (lines, input) = mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lines().map_while(Result::ok) {
            if lines.send(line).is_err() {
                return;
            }
        }
        // This program has gone, or closed the pipe.
        std::process::exit(0);
    });
    let mut client = Some(Cavalry::connect_to(dir).expect("P connects"));
    let of = client.as_mut().expect("just made");
    let mut publication = if exclusive {
        of.add_exclusive_publication(&channel, STREAM)
    } else {
        of.add_publication(&channel, STREAM)
    }
    .expect("P's publication");
    let mut number = 0;
    let mut told: VecDeque<(i64, u64)> = VecDeque::new();
    println!("ready");
    while let Ok(line) = input.recv() {
        match line.as_str() {
            "one" => {
                let at = publish_within(&mut publication, P, number, Duration::from_secs(20))
                    .expect("P");
                told.push_back((at, number));
                number += 1;
                println!("ok");
            }
            "hold" => {
                let mut claim = loop {
                    // The claim is taken again below; a borrow that is returned from a
                    // loop is one the compiler does not follow.
                    if publication.limit() > 0 {
                        break publication.try_claim(BODY).expect("P's claim");
                    }
                };
                println!("held {}", claim.position_after() - FRAME);
                while let Ok(line) = input.recv() {
                    match line.as_str() {
                        "drop the client" => {
                            drop(client.take());
                            println!("dropped");
                        }
                        "claim a command" => stand_in_a_command(),
                        _ => break,
                    }
                }
                fill(claim.body(), P, number);
                told.push_back((claim.commit() - FRAME, number));
                number += 1;
                println!("ok");
            }
            "flood" | "flood three" => {
                let pieces = if line == "flood three" { 3 } else { 1 };
                let mut offers = 0u32;
                println!("ok");
                // Everything that is not the claim is a moment in which a stop misses.
                let mut closed = None;
                loop {
                    offers = offers.wrapping_add(1);
                    if offers % 64 == 0 && input.try_recv().is_ok() {
                        break;
                    }
                    let sent = if pieces == 3 {
                        publish_three(&mut publication, P, number)
                    } else {
                        publish(&mut publication, P, number)
                    };
                    match sent {
                        Ok(at) => {
                            for piece in 0..pieces {
                                if told.len() == 200_000 {
                                    told.pop_front();
                                }
                                told.push_back((at + piece * FRAME, number));
                                number += 1;
                            }
                        }
                        Err(Offer::BackPressured | Offer::AdminAction | Offer::NotConnected) => {
                            if input.try_recv().is_ok() {
                                break;
                            }
                        }
                        Err(other) => {
                            closed = Some(other);
                            let _ = input.recv();
                            break;
                        }
                    }
                }
                println!("ended {closed:?}");
            }
            "let go" => {
                drop(publication);
                println!("ok");
                while input.recv().is_ok_and(|line| line == "told") {
                    for (at, number) in &told {
                        println!("{at} {number}");
                    }
                    println!("end");
                }
                return;
            }
            "told" => {
                let mut all = String::new();
                for (at, number) in &told {
                    let _ = writeln!(all, "{at} {number}");
                }
                print!("{all}");
                println!("end");
            }
            other => match other.strip_prefix("count from ") {
                Some(from) => number = from.parse().expect("a number"),
                None => panic!("P does not know {other}"),
            },
        }
    }
}

/// P as this program sees it.
struct Held {
    child: Child,
    stdin: ChildStdin,
    lines: mpsc::Receiver<String>,
}

impl Held {
    fn start(role: &str, dir: &Path, channel: &str) -> Self {
        let mut child = Command::new(std::env::current_exe().expect("this program"))
            .env(ROLE, role)
            .env(DIR, dir)
            .env(CHANNEL, channel)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("the process starts");
        let stdin = child.stdin.take().expect("its input");
        let stdout: ChildStdout = child.stdout.take().expect("its output");
        let (send, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if send.send(line).is_err() {
                    return;
                }
            }
        });
        Held {
            child,
            stdin,
            lines,
        }
    }

    fn say(&mut self, line: &str) {
        writeln!(self.stdin, "{line}").expect("the process reads");
    }

    fn hear(&self) -> String {
        self.lines
            .recv_timeout(Duration::from_secs(40))
            .expect("the process answers")
    }

    fn told(&mut self) -> Vec<Sent> {
        self.say("told");
        let mut told = Vec::new();
        loop {
            let line = self.hear();
            if line == "end" {
                return told;
            }
            let (at, number) = line.split_once(' ').expect("two numbers");
            told.push((
                at.parse().expect("a position"),
                P,
                number.parse().expect("a number"),
            ));
        }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        // It ends a stopped process as it ends one that runs.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A shell that sends signals with its own `kill`, so that a stop costs no new process.
struct Signals {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Signals {
    fn new() -> Self {
        let mut child = Command::new("sh")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("a shell");
        let stdin = child.stdin.take().expect("its input");
        let stdout = BufReader::new(child.stdout.take().expect("its output"));
        Signals {
            child,
            stdin,
            stdout,
        }
    }

    fn send(&mut self, signal: &str, process: u32) {
        writeln!(
            self.stdin,
            "kill -{signal} {process} && echo sent || echo not"
        )
        .expect("the shell reads");
        let mut line = String::new();
        self.stdout.read_line(&mut line).expect("the shell answers");
        assert_eq!(line.trim(), "sent", "{signal} to {process}");
    }
}

/// Whether a process that was sent `SIGSTOP` has stopped: a signal is on its way for a
/// while on a busy machine, and what the process does until then is no stop.
fn stands(process: u32) -> bool {
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        let state = Command::new("ps")
            .args(["-o", "state=", "-p", &process.to_string()])
            .output()
            .expect("ps runs");
        if state.stdout.trim_ascii_start().starts_with(b"T") {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    false
}

impl Drop for Signals {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// ---------------------------------------------------------------------------------------
// The readers
// ---------------------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct Got {
    at: i64,
    writer: u64,
    number: u64,
    whole: bool,
}

/// What one reader was handed and told.
#[derive(Default, Debug)]
struct Seen {
    got: VecDeque<Got>,
    position: i64,
    session: Option<i32>,
    faults: Vec<(i64, String)>,
    gone: bool,
}

struct Reader {
    name: &'static str,
    seen: Arc<Mutex<Seen>>,
    /// Nothing at or past this position is read.
    below: Arc<AtomicI64>,
    /// Nothing before this position has to be remembered.
    from: Arc<AtomicI64>,
    end: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Reader {
    fn start(name: &'static str, dir: &Path, channel: &str, stream: i32) -> Self {
        let mut client = Cavalry::connect_to(dir).expect("a reader connects");
        let mut subscription = client
            .add_subscription(channel, stream)
            .expect("a subscription");
        let seen = Arc::new(Mutex::new(Seen::default()));
        let below = Arc::new(AtomicI64::new(i64::MAX));
        let from = Arc::new(AtomicI64::new(i64::MAX));
        let end = Arc::new(AtomicBool::new(false));
        let (seen_by, below_by, from_by, end_by) = (
            Arc::clone(&seen),
            Arc::clone(&below),
            Arc::clone(&from),
            Arc::clone(&end),
        );
        let thread = std::thread::spawn(move || {
            // A client that drops closes its subscriptions: it lives as long as they do.
            let client = client;
            let mut batch: Vec<Got> = Vec::with_capacity(64);
            while !end_by.load(Ordering::Acquire) {
                let session = seen_by.lock().expect("seen").session;
                let image = match session {
                    None => subscription.images().first(),
                    Some(id) => subscription
                        .images()
                        .iter()
                        .find(|image| image.session_id() == id),
                }
                .map(|image| (image.session_id(), image.positions(), image.position()));
                batch.clear();
                // A poll of a session that is not there takes what the driver announced.
                let (id, positions) = image.map_or((0, None), |it| (it.0, Some(it.1)));
                let polled = subscription.bounded_poll(
                    id,
                    |body, header| {
                        let (writer, number, whole) = read_body(body);
                        let at = positions.map_or(-1, |positions| {
                            positions.position(header.term_id(), header.term_offset() as u32)
                        });
                        batch.push(Got {
                            at,
                            writer,
                            number,
                            whole,
                        });
                    },
                    if image.is_some() {
                        below_by.load(Ordering::Acquire)
                    } else {
                        0
                    },
                    64,
                );
                let mut seen = seen_by.lock().expect("seen");
                if let Some((id, _, _)) = image {
                    seen.session = Some(id);
                    match subscription
                        .images()
                        .iter()
                        .find(|image| image.session_id() == id)
                    {
                        Some(image) => seen.position = image.position(),
                        None => seen.gone = true,
                    }
                } else if session.is_some() {
                    seen.gone = true;
                }
                let nothing = batch.is_empty();
                seen.got.extend(batch.drain(..));
                let from = from_by.load(Ordering::Acquire);
                while seen.got.len() > 200_000 && seen.got.front().is_some_and(|got| got.at < from)
                {
                    seen.got.pop_front();
                }
                if let Err(fault) = polled {
                    let at = match &fault {
                        Fault::Image { position, .. } => *position,
                        _ => seen.position,
                    };
                    if seen.faults.len() < 8 {
                        let mut told = fault.reason().to_string();
                        if matches!(fault, Fault::Closed) {
                            told = format!("{told}, its client {:?}", client.closed());
                        }
                        seen.faults.push((at, told));
                    }
                    if matches!(fault, Fault::Closed) {
                        seen.gone = true;
                        return;
                    }
                }
                drop(seen);
                if nothing {
                    std::thread::sleep(Duration::from_micros(200));
                }
            }
        });
        Reader {
            name,
            seen,
            below,
            from,
            end,
            thread: Some(thread),
        }
    }

    fn position(&self) -> i64 {
        self.seen.lock().expect("seen").position
    }

    fn over(&self) -> bool {
        let seen = self.seen.lock().expect("seen");
        seen.gone || !seen.faults.is_empty()
    }

    fn joined(&self) {
        wait("a reader joins", Duration::from_secs(20), || {
            let seen = self.seen.lock().expect("seen");
            assert!(seen.faults.is_empty(), "{}: {:?}", self.name, seen.faults);
            seen.session.is_some()
        });
    }

    /// Reads nothing at or past `position` from now on.
    fn stand_at(&self, position: i64) {
        self.below.store(position, Ordering::Release);
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.end.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn wait(what: &str, limit: Duration, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + limit;
    while !done() {
        assert!(Instant::now() < deadline, "{what}: not within {limit:?}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

// ---------------------------------------------------------------------------------------
// The judge
// ---------------------------------------------------------------------------------------

/// Everything in `seen` from `from` on that a reader may not be handed or not be told.
fn judge(from: i64, told: &[Sent], readers: &[(&str, &Seen)]) -> Vec<String> {
    let mut wrong = Vec::new();
    let mut maps = Vec::new();
    for (name_of, seen) in readers {
        let mut map: BTreeMap<i64, &Got> = BTreeMap::new();
        let mut last = -1;
        for got in seen.got.iter().filter(|got| got.at >= from) {
            if !got.whole {
                wrong.push(format!(
                    "WRONG BYTES: {name_of} was handed a message at {} that nobody offered",
                    got.at
                ));
            }
            if got.at <= last {
                wrong.push(format!("TWICE: {name_of} was handed {} again", got.at));
            }
            last = got.at;
            map.insert(got.at, got);
        }
        let fault = seen.faults.iter().map(|fault| fault.0).min();
        let mut missing: Vec<String> = Vec::new();
        for (at, writer, number) in told.iter().filter(|sent| sent.0 >= from) {
            let came = map.get(at);
            if came.is_some_and(|got| got.whole && got.writer == *writer && got.number == *number)
                || fault.is_some_and(|position| position <= *at)
            {
                continue;
            }
            let instead = came.map_or("nothing".to_string(), |got| {
                format!("{}#{}", name(got.writer), got.number)
            });
            missing.push(format!("{}#{number} at {at}, got {instead}", name(*writer)));
        }
        if !missing.is_empty() {
            wrong.push(format!(
                "TOLD AND MISSING: {name_of}, which was told no fault for it, lacks {} \
                 message(s) that the publisher was told; the first: {}",
                missing.len(),
                missing[..missing.len().min(3)].join("; ")
            ));
        }
        maps.push((name_of, seen.position, map));
    }
    for (index, (one, position, map)) in maps.iter().enumerate() {
        for (other, other_position, other_map) in &maps[index + 1..] {
            let both = (*position).min(*other_position);
            let held = |map: &BTreeMap<i64, &Got>| -> Vec<Sent> {
                map.range(from..both)
                    .map(|(at, got)| (*at, got.writer, got.number))
                    .collect()
            };
            let (left, right) = (held(map), held(other_map));
            if left != right {
                let first = left
                    .iter()
                    .filter(|sent| !right.contains(sent))
                    .chain(right.iter().filter(|sent| !left.contains(sent)))
                    .next();
                wrong.push(format!(
                    "TWO STREAMS: up to {both}, {one} holds {} messages and {other} {}; the \
                     first that differs: {first:?}",
                    left.len(),
                    right.len()
                ));
            }
        }
    }
    wrong
}

// ---------------------------------------------------------------------------------------
// The scenes
// ---------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    InsideAClaim,
    BeforeItsHeader,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Then {
    /// It goes on after 12 s: nothing was padded yet.
    WokenBefore,
    /// After 18 s, 2 s after the driver's second try of the holder's lock.
    WokenSoonAfter,
    /// Once another message has the claim's place, three terms later.
    WokenTermsLater,
    /// Killed where it stands.
    Killed,
    /// Killed 12 s later, when the driver has timed its client out.
    KilledLate,
    /// Its process runs on and one thread of it stands in the claim, and the process is
    /// killed after so many seconds: the driver gives the client up 10 s after that.
    HungThenKilled(u64),
    /// The same, but it is killed between the claim of a command and its commit, where a
    /// kill falls by chance while the client sends a keepalive.
    KilledInACommand(u64),
    /// Its process runs on and one thread of it is held for 18 s, with no other publisher
    /// on the stream.
    HeldAlone,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Over {
    Ipc,
    Udp,
    Recorded,
}

#[derive(Clone)]
struct Scene {
    name: String,
    place: Place,
    then: Then,
    over: Over,
}

/// A directory of its own per scene, removed when the guard drops.
struct TestDir(PathBuf);

impl TestDir {
    fn new(scene: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("cavalry-held-{}-{scene}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("the scene's directory");
        TestDir(path)
    }

    fn driver(&self, which: &str) -> (Driver, PathBuf) {
        let dir = self.0.join(which);
        let driver = Driver::start(&dir, self.0.join(format!("{which}-log"))).expect("a driver");
        (driver, dir)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The log as a stranger sees it: where the last claim begins, and its length word.
/// Each file of `clients/` and who holds its lock, as the kernel lists them on Linux: a
/// look that takes no lock, so that it gets into nobody's way. Empty elsewhere.
fn held_locks(clients: &Path, held_still: u32) -> Vec<(String, String)> {
    use std::os::unix::fs::MetadataExt;
    let Ok(listed) = std::fs::read_to_string("/proc/locks") else {
        return Vec::new();
    };
    let Ok(files) = std::fs::read_dir(clients) else {
        return Vec::new();
    };
    let mut held: Vec<(String, String)> = files
        .filter_map(Result::ok)
        .filter_map(|file| {
            let inode = file.metadata().ok()?.ino().to_string();
            let holders: Vec<String> = listed
                .lines()
                .filter_map(|line| {
                    let words: Vec<&str> = line.split_whitespace().collect();
                    let of = words.iter().position(|word| {
                        word.matches(':').count() == 2 && word.rsplit(':').next() == Some(&inode)
                    })?;
                    Some(match words.get(of - 1)?.parse::<u32>() {
                        Ok(process) if process == held_still => "P".to_string(),
                        Ok(process) if process == std::process::id() => "this program".to_string(),
                        _ => format!("another, {}", words[of - 1]),
                    })
                })
                .collect();
            let name = file.file_name().to_string_lossy().into_owned();
            Some((name, holders.join(" and ")))
        })
        .collect();
    held.sort();
    held
}

/// What the driver's counters of this scene did, and when.
struct Watched {
    end: Arc<AtomicBool>,
    thread: JoinHandle<Vec<String>>,
}

impl Watched {
    fn start(dir: &Path, since: Instant, held_still: u32) -> Self {
        const WATCHED: [(CounterId, &str); 7] = [
            (PUBLICATION_CLAIMS_HELD, "claims_held"),
            (PUBLICATION_CLOSED_OVER_CLAIM, "closed_over_claim"),
            (PUBLICATION_UNBLOCKED, "unblocked"),
            (LOG_BUFFER_REJECTED_FRAME, "rejected_frame"),
            (LOG_BUFFER_REJECTED_TAIL, "rejected_tail"),
            (COMMAND_RING_UNBLOCKED, "command_ring_unblocked"),
            (CLIENT_TIMED_OUT, "client_timed_out"),
        ];
        let end = Arc::new(AtomicBool::new(false));
        let ended = Arc::clone(&end);
        let reader = CountersReader::open(dir).expect("the counters file opens");
        let clients = dir.join("clients");
        let thread = std::thread::spawn(move || {
            let mut last = [0_i64; 7];
            let mut locks: Vec<(String, String)> = Vec::new();
            let mut said = Vec::new();
            while !ended.load(Ordering::Acquire) {
                for ((id, name), last) in WATCHED.iter().zip(&mut last) {
                    let now = reader.read(id.record()).unwrap_or(-1);
                    if now != *last {
                        said.push(format!(
                            "{name} {now} at {:.3} s",
                            since.elapsed().as_secs_f64()
                        ));
                        *last = now;
                    }
                }
                let now = held_locks(&clients, held_still);
                if now != locks {
                    said.push(format!(
                        "locks {now:?} at {:.3} s",
                        since.elapsed().as_secs_f64()
                    ));
                    locks = now;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            said
        });
        Watched { end, thread }
    }

    fn end(self) -> String {
        self.end.store(true, Ordering::Release);
        let said = self.thread.join().expect("the watcher");
        format!("the driver's counters: {}", said.join(", "))
    }
}

struct Look {
    log: LogBuffers,
    file: File,
}

impl Look {
    fn new(dir: &Path, registration_id: i64) -> Self {
        Look {
            log: LogBuffers::open(dir, registration_id, false).expect("the log opens"),
            file: File::open(
                dir.join("publications")
                    .join(format!("{registration_id}.logbuffer")),
            )
            .expect("the log's file"),
        }
    }

    fn term_length(&self) -> i64 {
        i64::from(self.log.positions().term_length())
    }

    fn last_claim(&self) -> Option<(i64, i32)> {
        let partition = usize::try_from(self.log.active_term_count() % 3).ok()?;
        let tail = self.log.tail(partition);
        let (end, term_length) = (i64::from(tail.raw_term_offset()), self.term_length());
        if end < FRAME || end > term_length {
            return None;
        }
        let offset = end - FRAME;
        let mut length = [0; 4];
        let at = partition as i64 * term_length + offset;
        self.file.read_exact_at(&mut length, at as u64).ok()?;
        Some((
            self.log.positions().position(tail.term_id(), offset as u32),
            i32::from_le_bytes(length),
        ))
    }
}

impl Look {
    /// Where the last message of three fragments begins, and its frames' length words.
    fn last_three(&self) -> Option<(i64, [i32; 3])> {
        let partition = usize::try_from(self.log.active_term_count() % 3).ok()?;
        let tail = self.log.tail(partition);
        let (end, term_length) = (i64::from(tail.raw_term_offset()), self.term_length());
        if end < 3 * FRAME || end > term_length {
            return None;
        }
        let begin = end - 3 * FRAME;
        let mut lengths = [0; 3];
        for (length, piece) in lengths.iter_mut().zip(0..) {
            let mut word = [0; 4];
            let at = partition as i64 * term_length + begin + piece * FRAME;
            self.file.read_exact_at(&mut word, at as u64).ok()?;
            *length = i32::from_le_bytes(word);
        }
        Some((
            self.log.positions().position(tail.term_id(), begin as u32),
            lengths,
        ))
    }
}

/// The ids of the clients whose lock files are in a driver's directory.
fn clients(dir: &Path) -> Vec<i64> {
    std::fs::read_dir(dir.join("clients"))
        .expect("the clients")
        .filter_map(|entry| {
            let name = entry.ok()?.file_name().into_string().ok()?;
            name.strip_suffix(".lock")?.parse().ok()
        })
        .collect()
}

/// Sends the keepalive of a client whose process is stopped.
struct Alive {
    producer: Producer,
    client_id: i64,
}

impl Alive {
    fn say(&mut self) {
        let keepalive = ClientCommand::ClientKeepalive {
            client_id: self.client_id,
            correlation_id: self.producer.next_correlation_id(),
        };
        let mut scratch = [0; 64];
        let length = keepalive.write(&mut scratch).expect("a keepalive");
        self.producer
            .write(
                keepalive.command_type() as i32,
                &scratch[..length],
                epoch_time(),
            )
            .expect("the keepalive is sent");
    }
}

struct Outcome {
    wrong: Vec<String>,
    said: Vec<String>,
    /// Whether both readers were handed what Y sent at the end.
    went_on: bool,
}

/// Y, and what it was told.
struct Writer {
    /// `None` once it has left the stream.
    publication: Option<Publication>,
    number: u64,
    told: Vec<Sent>,
    refused: Option<(i64, Offer)>,
}

impl Writer {
    fn close(&mut self) {
        if let Some(publication) = self.publication.take() {
            publication.close().expect("Y closes its publication");
        }
    }

    /// Publishes `count` messages, or as many as it may, and none once it has left.
    fn publish(&mut self, count: usize) {
        let Some(publication) = &mut self.publication else {
            return;
        };
        for _ in 0..count {
            if self.refused.is_some() {
                return;
            }
            match publish_within(publication, Y, self.number, Duration::from_secs(8)) {
                Ok(at) => {
                    self.told.push((at, Y, self.number));
                    self.number += 1;
                }
                Err(refused) => {
                    self.refused = Some((self.told.last().map_or(0, |sent| sent.0), refused));
                }
            }
        }
    }
}

fn play(scene: &Scene) -> Result<Outcome, String> {
    let dir = TestDir::new(&scene.name);
    let (_near, near) = dir.driver("near");
    let far = (scene.over == Over::Udp).then(|| dir.driver("far"));
    let channel = match scene.over {
        Over::Udp => format!("cavalry:udp?endpoint=127.0.0.1:{}", ports::free_port()),
        _ => IPC.to_string(),
    };
    let readers_at = far.as_ref().map_or(&near, |far| &far.1);
    let r1 = Reader::start("R1", readers_at, &channel, STREAM);
    let r2 = Reader::start("R2", readers_at, &channel, STREAM);
    let mut client = Cavalry::connect_to(&near).expect("Y connects");
    let publication = client
        .add_publication(&channel, STREAM)
        .expect("Y's publication");
    assert_eq!(
        publication.max_payload_length(),
        BODY,
        "a message fills a frame"
    );
    let look = Look::new(&near, publication.registration_id());
    let recording = (scene.over == Over::Recorded).then(|| {
        client
            .start_recording(&channel, STREAM)
            .expect("a recording")
    });
    let mut y = Writer {
        publication: Some(publication),
        number: 0,
        told: Vec::new(),
        refused: None,
    };
    let mut p = Held::start("publisher", &near, &channel);
    assert_eq!(p.hear(), "ready");
    r1.joined();
    r2.joined();
    y.publish(5);
    p.say("one");
    assert_eq!(p.hear(), "ok");
    let alone = scene.then == Then::HeldAlone;
    if alone {
        y.close();
    }

    // P stands still.
    let mut signals = Signals::new();
    let mut said = Vec::new();
    let at = match scene.place {
        Place::InsideAClaim => {
            p.say("hold");
            let held = p.hear();
            if !alone
                && !matches!(
                    scene.then,
                    Then::HungThenKilled(_) | Then::KilledInACommand(_)
                )
            {
                signals.send("STOP", p.child.id());
                assert!(stands(p.child.id()), "P stands");
            }
            held.strip_prefix("held ")
                .expect("where P stands")
                .parse()
                .expect("a position")
        }
        Place::BeforeItsHeader => {
            p.say("flood");
            assert_eq!(p.hear(), "ok");
            let (mut inside, mut found, mut stops) = (0, None, 0);
            let mut chance = 0x2545_F491_4F6C_DD1Du64;
            while found.is_none() && stops < STOPS {
                chance ^= chance << 13;
                chance ^= chance >> 7;
                chance ^= chance << 17;
                std::thread::sleep(Duration::from_micros(chance % 300));
                signals.send("STOP", p.child.id());
                stops += 1;
                std::thread::sleep(Duration::from_micros(300));
                match look.last_claim() {
                    Some((at, 0)) => {
                        // The stop may still have been on its way.
                        if stands(p.child.id()) && look.last_claim() == Some((at, 0)) {
                            found = Some(at);
                        }
                    }
                    Some((_, length)) if length < 0 => inside += 1,
                    _ => {}
                }
                if found.is_none() {
                    signals.send("CONT", p.child.id());
                }
            }
            said.push(format!("{stops} stops, {inside} of them inside a claim"));
            found.ok_or_else(|| format!("no stop fell before the header: {said:?}"))?
        }
    };
    let stopped = Instant::now();
    let watched = matches!(
        scene.then,
        Then::HungThenKilled(_) | Then::KilledInACommand(_)
    )
    .then(|| Watched::start(&near, stopped, p.child.id()));
    let from = at - 50 * FRAME;
    r1.from.store(from, Ordering::Release);
    r2.from.store(from, Ordering::Release);
    y.publish(5);
    wait(
        "both readers reach the claim",
        Duration::from_secs(8),
        || r1.position() >= at && r2.position() >= at,
    );
    assert_eq!((r1.position(), r2.position()), (at, at), "they stand at it");
    r2.stand_at(at);

    let until = |seconds: u64| {
        std::thread::sleep(Duration::from_secs(seconds).saturating_sub(stopped.elapsed()));
    };
    match scene.then {
        Then::WokenBefore => until(12),
        Then::HeldAlone => until(18),
        Then::WokenSoonAfter => {
            until(17);
            y.publish(5);
            until(18);
        }
        Then::Killed => {
            p.child.kill().expect("P is killed");
            p.child.wait().expect("P has gone");
            until(17);
        }
        Then::HungThenKilled(seconds) | Then::KilledInACommand(seconds) => {
            until(seconds);
            if matches!(scene.then, Then::KilledInACommand(_)) {
                p.say("claim a command");
                assert_eq!(p.hear(), "claimed a command");
            }
            p.child.kill().expect("P is killed");
            p.child.wait().expect("P has gone");
            for second in seconds + 1..=seconds + 16 {
                until(second);
                y.publish(1);
            }
            said.push(format!("P hung for {seconds} s and was killed then"));
        }
        Then::KilledLate => {
            until(12);
            p.child.kill().expect("P is killed");
            p.child.wait().expect("P has gone");
            until(18);
        }
        Then::WokenTermsLater => {
            until(18);
            let place = at + 3 * look.term_length();
            r1.stand_at(place);
            r2.stand_at(place);
            while y.refused.is_none() && y.told.last().is_some_and(|sent| sent.0 < place + FRAME) {
                y.publish(1);
            }
            wait(
                "both readers reach the place",
                Duration::from_secs(20),
                || {
                    [&r1, &r2]
                        .iter()
                        .all(|reader| reader.over() || reader.position() >= place)
                },
            );
            said.push(format!(
                "the place three terms later: {}",
                if y.told.iter().any(|sent| sent.0 == place) {
                    "taken by Y"
                } else {
                    "not reached"
                }
            ));
        }
    }
    let mut told = Vec::new();
    if !matches!(
        scene.then,
        Then::Killed | Then::KilledLate | Then::HungThenKilled(_) | Then::KilledInACommand(_)
    ) {
        if scene.place == Place::InsideAClaim {
            p.say("finish");
        } else {
            p.say("stop");
        }
        if !alone {
            signals.send("CONT", p.child.id());
        }
        said.push(format!("P woken after {:.1?}", stopped.elapsed()));
        let end = p.hear();
        if alone {
            p.say("one");
            assert_eq!(p.hear(), "ok", "P publishes again");
        }
        said.push(format!("P: {end}"));
        told = p.told();
        let mine = told.iter().find(|sent| sent.0 == at);
        said.push(format!(
            "P was told of its message at {at}: {}",
            mine.is_some()
        ));
    }
    std::thread::sleep(Duration::from_millis(500));
    r1.stand_at(i64::MAX);
    r2.stand_at(i64::MAX);
    y.publish(5);
    said.push(format!(
        "Y was refused: {:?}, its client: {:?}",
        y.refused,
        client.closed()
    ));
    if let Some(watched) = watched {
        said.push(format!("its directory: {}", dir.0.display()));
        said.push(watched.end());
    }
    told.extend(y.told.iter().copied());
    told.sort_unstable();
    let last = told.iter().map(|sent| sent.0).max().unwrap_or(0) + FRAME;
    // A reader that has neither the last message nor a fault by then is judged as it is.
    let deadline = Instant::now() + Duration::from_secs(35);
    while Instant::now() < deadline
        && ![&r1, &r2]
            .iter()
            .all(|reader| reader.over() || reader.position() >= last)
    {
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(Duration::from_millis(200));

    let replayed = recording.map(|recording| {
        // The client may be the one that the driver ended nothing of: it is Y's.
        let id = recording.recording_id();
        let _ = client.stop_recording(id);
        let reader = Reader::start("the recording", &near, IPC, REPLAYED);
        reader.from.store(from, Ordering::Release);
        let replay = client
            .start_replay(id, 0, NULL_LENGTH, REPLAYED, IPC)
            .expect("a replay");
        wait("the replay ends", Duration::from_secs(20), || {
            replay.ended().is_some() && reader.over()
        });
        reader
    });
    let mut seen = vec![&r1, &r2];
    let locks: Vec<_> = {
        seen.extend(replayed.as_ref());
        seen.iter()
            .map(|reader| (reader.name, reader.seen.lock().expect("seen")))
            .collect()
    };
    for (name_of, seen) in &locks {
        said.push(format!(
            "{name_of}: {} messages from {from} on, to {}, faults {:?}",
            seen.got.iter().filter(|got| got.at >= from).count(),
            seen.position,
            seen.faults
        ));
    }
    // The recording stops with the stream or where it was stopped. That is not a fault a
    // reader is told of, so a recording is judged against the readers alone.
    let (first, rest) = locks.split_at(2);
    let live: Vec<(&str, &Seen)> = first.iter().map(|(name, seen)| (*name, &**seen)).collect();
    let mut wrong = judge(from, &told, &live);
    for (name_of, seen) in rest {
        for live in &live {
            wrong.extend(
                judge(from, &[], &[(name_of, seen), *live])
                    .into_iter()
                    .filter(|line| line.starts_with("TWO")),
            );
        }
    }
    let went_on = y.refused.is_none() && live.iter().all(|(_, seen)| seen.faults.is_empty());
    // A publisher that lives and stands in a shared stream for longer than the timeout
    // may end it; every other scene has to go on.
    let may_end = matches!(scene.then, Then::WokenSoonAfter | Then::WokenTermsLater);
    if !went_on && !may_end {
        wrong.push("ENDED FOR NOTHING: the stream had to go on".to_string());
    }
    Ok(Outcome {
        wrong,
        said,
        went_on,
    })
}

// ---------------------------------------------------------------------------------------
// Driver and clients held still together
// ---------------------------------------------------------------------------------------

/// The driver alone, for a scene that wakes it before its clients, or after them.
fn driver() {
    let dir = PathBuf::from(std::env::var(DIR).expect("a directory"));
    let _driver = Driver::start(dir.join("near"), dir.join("log")).expect("a driver");
    println!("ready");
    let mut line = String::new();
    let _ = std::io::stdin().read_line(&mut line);
}

/// P, Y and both readers in one process, and the driver with them unless it runs in one
/// of its own, which the scenes below hold still with P inside a claim. It says what each
/// was told.
fn host(own_driver: bool) {
    let dir = PathBuf::from(std::env::var(DIR).expect("a directory"));
    let near = dir.join("near");
    let _driver = own_driver.then(|| Driver::start(&near, dir.join("log")).expect("a driver"));
    let r1 = Reader::start("R1", &near, IPC, STREAM);
    let r2 = Reader::start("R2", &near, IPC, STREAM);
    r1.from.store(0, Ordering::Release);
    r2.from.store(0, Ordering::Release);
    let mut p_client = Cavalry::connect_to(&near).expect("P connects");
    let mut y_client = Cavalry::connect_to(&near).expect("Y connects");
    let mut y = Writer {
        publication: Some(y_client.add_publication(IPC, STREAM).expect("Y's")),
        number: 0,
        told: Vec::new(),
        refused: None,
    };
    let mut p = p_client.add_publication(IPC, STREAM).expect("P's");
    r1.joined();
    r2.joined();
    y.publish(5);
    let mut told = Vec::new();
    {
        let mut claim = p.try_claim(BODY).expect("P's claim");
        y.publish(5);
        println!("held");
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
        fill(claim.body(), P, 0);
        told.push((claim.commit() - FRAME, P, 0));
    }
    std::thread::sleep(Duration::from_millis(500));
    y.publish(5);
    std::thread::sleep(Duration::from_secs(1));
    println!("Y was refused: {:?}", y.refused);
    println!(
        "P's client: {:?}, Y's: {:?}",
        p_client.closed(),
        y_client.closed()
    );
    told.extend(y.told.iter().copied());
    let (one, two) = (r1.seen.lock().expect("seen"), r2.seen.lock().expect("seen"));
    for (name_of, seen) in [("R1", &one), ("R2", &two)] {
        println!(
            "{name_of}: {} messages, to {}, faults {:?}",
            seen.got.len(),
            seen.position,
            seen.faults
        );
    }
    for line in judge(0, &told, &[("R1", &one), ("R2", &two)]) {
        println!("wrong {line}");
    }
    println!("end");
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Wake {
    /// Driver and clients are one process.
    AsOne,
    ClientsFirst,
    DriverFirst,
    /// One process, held three times for 6 s with a second between: each is shorter than
    /// every timeout, and together they are longer than the unblock timeout.
    ThreeShort,
}

fn play_together(name: &str, wake: Wake) -> Result<Outcome, String> {
    let dir = TestDir::new(name);
    let mut driver = matches!(wake, Wake::ClientsFirst | Wake::DriverFirst).then(|| {
        let driver = Held::start("driver", &dir.0, IPC);
        assert_eq!(driver.hear(), "ready");
        driver
    });
    let role = if driver.is_some() { "clients" } else { "host" };
    let mut host = Held::start(role, &dir.0, IPC);
    if host.hear() != "held" {
        return Err("the host did not come to the claim".to_string());
    }
    let mut signals = Signals::new();
    signals.send("STOP", host.child.id());
    if let Some(driver) = &driver {
        signals.send("STOP", driver.child.id());
    }
    if wake == Wake::ThreeShort {
        for _ in 0..2 {
            std::thread::sleep(Duration::from_secs(6));
            signals.send("CONT", host.child.id());
            std::thread::sleep(Duration::from_secs(1));
            signals.send("STOP", host.child.id());
        }
        std::thread::sleep(Duration::from_secs(6));
    } else {
        std::thread::sleep(Duration::from_secs(20));
    }
    let apart = Duration::from_millis(100);
    match (wake, &driver) {
        (Wake::ClientsFirst, Some(driver)) => {
            signals.send("CONT", host.child.id());
            std::thread::sleep(apart);
            signals.send("CONT", driver.child.id());
        }
        (Wake::DriverFirst, Some(driver)) => {
            signals.send("CONT", driver.child.id());
            std::thread::sleep(apart);
            signals.send("CONT", host.child.id());
        }
        _ => signals.send("CONT", host.child.id()),
    }
    // P's thread gets its turn a second after the host is back.
    std::thread::sleep(Duration::from_secs(1));
    host.say("finish");
    let mut outcome = Outcome {
        wrong: Vec::new(),
        said: Vec::new(),
        went_on: true,
    };
    loop {
        let line = host.hear();
        if line == "end" {
            break;
        }
        match line.strip_prefix("wrong ") {
            Some(wrong) => outcome.wrong.push(wrong.to_string()),
            None => {
                outcome.went_on &= !line.contains("Some(") && !line.contains("faults [(");
                outcome.said.push(line);
            }
        }
    }
    if wake == Wake::ThreeShort && !outcome.went_on {
        outcome
            .wrong
            .push("ENDED FOR NOTHING: the stream had to go on".to_string());
    }
    drop(host);
    driver.take();
    Ok(outcome)
}

// ---------------------------------------------------------------------------------------
// A publisher alone on its stream, held still between two offers
// ---------------------------------------------------------------------------------------

/// `short` is the control: a stop of 6 s, under the client timeout of 10 s, after which
/// everything P is told has to be read.
fn play_alone(name: &str, exclusive: bool, short: bool) -> Result<Outcome, String> {
    let dir = TestDir::new(name);
    let (_near, near) = dir.driver("near");
    let r1 = Reader::start("R1", &near, IPC, STREAM);
    let role = if exclusive { "exclusive" } else { "publisher" };
    let mut p = Held::start(role, &near, IPC);
    assert_eq!(p.hear(), "ready");
    r1.joined();
    let log = std::fs::read_dir(near.join("publications"))
        .expect("the logs")
        .find_map(|entry| {
            let name = entry.ok()?.file_name().into_string().ok()?;
            name.strip_suffix(".logbuffer")?.parse().ok()
        })
        .expect("P's log");
    let look = Look::new(&near, log);
    let mut signals = Signals::new();
    p.say("flood");
    assert_eq!(p.hear(), "ok");
    std::thread::sleep(Duration::from_millis(50));
    let mut stops = 0;
    let at = loop {
        signals.send("STOP", p.child.id());
        stops += 1;
        std::thread::sleep(Duration::from_millis(3));
        // A committed last claim: P stands between two offers, as far as a stranger sees.
        if matches!(look.last_claim(), Some((_, 1..)))
            && stands(p.child.id())
            && let Some((at, 1..)) = look.last_claim()
        {
            break at;
        }
        if stops == STOPS {
            return Err(format!("no stop fell between two offers in {stops}"));
        }
        signals.send("CONT", p.child.id());
        std::thread::sleep(Duration::from_micros(700));
    };
    let stopped = Instant::now();
    let from = at - 50 * FRAME;
    r1.from.store(from, Ordering::Release);
    wait("R1 reads everything", Duration::from_secs(8), || {
        r1.position() >= at + FRAME
    });
    if !short {
        wait("R1's image goes", Duration::from_secs(40), || r1.over());
    }
    let held = Duration::from_secs(if short { 6 } else { 12 });
    std::thread::sleep(held.saturating_sub(stopped.elapsed()));
    let mut said = vec![format!("P woken after {:.1?}", stopped.elapsed())];
    signals.send("CONT", p.child.id());
    std::thread::sleep(Duration::from_millis(500));
    p.say("stop");
    said.push(format!("P: {}", p.hear()));
    let told = p.told();
    let past = told.iter().filter(|sent| sent.0 > at).count();
    said.push(format!("P was told {past} position(s) after it was woken"));
    if short {
        let last = told.last().map_or(0, |sent| sent.0) + FRAME;
        let deadline = Instant::now() + Duration::from_secs(8);
        while Instant::now() < deadline && !r1.over() && r1.position() < last {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    let seen = r1.seen.lock().expect("seen");
    said.push(format!(
        "R1: read to {}, faults {:?}",
        seen.position, seen.faults
    ));
    let mut wrong = judge(from, &told, &[("R1", &seen)]);
    let went_on = !seen.gone && seen.faults.is_empty();
    if short && (!went_on || past == 0) {
        wrong.push("ENDED FOR NOTHING: the stream had to go on".to_string());
    }
    Ok(Outcome {
        wrong,
        said,
        went_on,
    })
}

/// P, alone on its stream, is stopped for 17 s inside a message of three fragments.
fn play_fragments(
    name: &str,
    exclusive: bool,
    first: bool,
    thread_alone: bool,
) -> Result<Outcome, String> {
    let dir = TestDir::new(name);
    let (_near, near) = dir.driver("near");
    let r1 = Reader::start("R1", &near, IPC, STREAM);
    let before = clients(&near);
    let role = if exclusive { "exclusive" } else { "publisher" };
    let mut p = Held::start(role, &near, IPC);
    assert_eq!(p.hear(), "ready");
    r1.joined();
    let mine: Vec<i64> = clients(&near)
        .into_iter()
        .filter(|id| !before.contains(id))
        .collect();
    assert_eq!(mine.len(), 1, "P is one client");
    let mut alive = thread_alone.then(|| Alive {
        producer: CommandRing::open(&near, true)
            .expect("the ring")
            .producer(Duration::from_secs(10))
            .expect("a producer"),
        client_id: mine[0],
    });
    let log = std::fs::read_dir(near.join("publications"))
        .expect("the logs")
        .find_map(|entry| {
            let name = entry.ok()?.file_name().into_string().ok()?;
            name.strip_suffix(".logbuffer")?.parse().ok()
        })
        .expect("P's log");
    let look = Look::new(&near, log);
    let mut signals = Signals::new();
    p.say("flood three");
    assert_eq!(p.hear(), "ok");
    std::thread::sleep(Duration::from_millis(50));
    let wanted = |lengths: &[i32; 3]| {
        if first {
            lengths[0] <= 0
        } else {
            lengths[0] > 0 && lengths[2] <= 0
        }
    };
    let (mut stops, mut chance) = (0, 0x2545_F491_4F6C_DD1Du64);
    let (begin, lengths) = loop {
        chance ^= chance << 13;
        chance ^= chance >> 7;
        chance ^= chance << 17;
        std::thread::sleep(Duration::from_micros(chance % 300));
        signals.send("STOP", p.child.id());
        stops += 1;
        std::thread::sleep(Duration::from_micros(300));
        if look
            .last_three()
            .is_some_and(|(_, lengths)| wanted(&lengths))
        {
            // The stop may still have been on its way.
            if stands(p.child.id())
                && let Some((begin, lengths)) = look.last_three()
                && wanted(&lengths)
            {
                break (begin, lengths);
            }
        }
        if stops == STOPS {
            return Err(format!("no stop fell inside the message in {stops}"));
        }
        signals.send("CONT", p.child.id());
    };
    let stopped = Instant::now();
    let committed = lengths.iter().take_while(|&&length| length > 0).count() as i64;
    let at = begin + committed * FRAME;
    let from = begin - 50 * FRAME;
    r1.from.store(from, Ordering::Release);
    let mut said = vec![format!(
        "{stops} stops; the message at {begin}, its length words {lengths:?}; the first \
         that is not committed at {at}"
    )];
    wait("R1 reaches the place", Duration::from_secs(8), || {
        r1.position() >= at
    });
    assert_eq!(r1.position(), at, "it stands at it");
    let mut passed = None;
    while stopped.elapsed() < Duration::from_secs(18) {
        if let Some(alive) = &mut alive {
            alive.say();
        }
        if passed.is_none() && r1.position() > at {
            passed = Some(stopped.elapsed());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    said.push(format!("R1 passed the place while P stood: {passed:.1?}"));
    signals.send("CONT", p.child.id());
    std::thread::sleep(Duration::from_millis(500));
    p.say("stop");
    said.push(format!("P: {}", p.hear()));
    let told = p.told();
    said.push(format!(
        "P was told of the message: {}, and of {} fragment(s) after it",
        told.iter().any(|sent| sent.0 == begin),
        told.iter()
            .filter(|sent| sent.0 >= begin + 3 * FRAME)
            .count()
    ));
    let last = told.last().map_or(0, |sent| sent.0) + FRAME;
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline && !r1.over() && r1.position() < last {
        std::thread::sleep(Duration::from_millis(1));
    }
    let seen = r1.seen.lock().expect("seen");
    let pieces = (0..3)
        .filter(|piece| seen.got.iter().any(|got| got.at == begin + piece * FRAME))
        .count();
    said.push(format!(
        "R1: {pieces} of the message's 3 fragments, read to {}, faults {:?}, gone {}",
        seen.position, seen.faults, seen.gone
    ));
    let mut wrong = judge(from, &told, &[("R1", &seen)]);
    let went_on = !seen.gone && seen.faults.is_empty();
    if thread_alone && !went_on {
        wrong.push("ENDED FOR NOTHING: the stream had to go on".to_string());
    }
    Ok(Outcome {
        wrong,
        said,
        went_on,
    })
}

/// P, alone on its stream, closes its client while it holds a claim, and commits `held`
/// seconds later. Nobody is stopped. A client may be closed before its publications, and
/// a claim that was taken can still be committed and is told a position. With `lets_go`
/// it drops the publication right after the commit, as an ordinary program does: then
/// the reader has the whole stream and is told no fault.
fn play_dropped(name: &str, exclusive: bool, held: u64, lets_go: bool) -> Result<Outcome, String> {
    let dir = TestDir::new(name);
    let (_near, near) = dir.driver("near");
    let r1 = Reader::start("R1", &near, IPC, STREAM);
    r1.from.store(0, Ordering::Release);
    let role = if exclusive { "exclusive" } else { "publisher" };
    let mut p = Held::start(role, &near, IPC);
    assert_eq!(p.hear(), "ready");
    r1.joined();
    for _ in 0..3 {
        p.say("one");
        assert_eq!(p.hear(), "ok");
    }
    p.say("hold");
    let mut said = vec![p.hear()];
    p.say("drop the client");
    assert_eq!(p.hear(), "dropped");
    std::thread::sleep(Duration::from_secs(held));
    p.say("finish");
    assert_eq!(p.hear(), "ok");
    if lets_go {
        p.say("let go");
        assert_eq!(p.hear(), "ok");
    }
    let finished = Instant::now();
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline && !r1.over() {
        std::thread::sleep(Duration::from_millis(5));
    }
    said.push(format!(
        "R1's image went, or it was told a fault, {:.2?} after P was done",
        finished.elapsed()
    ));
    let told = p.told();
    let seen = r1.seen.lock().expect("seen");
    said.push(format!("P was told {told:?}"));
    said.push(format!(
        "R1: {} messages, to {}, faults {:?}, gone {}",
        seen.got.len(),
        seen.position,
        seen.faults,
        seen.gone
    ));
    let mut wrong = judge(0, &told, &[("R1", &seen)]);
    if lets_go && !(seen.gone && seen.faults.is_empty()) {
        wrong.push(format!(
            "NO WHOLE STREAM: P let go and R1 was told {:?}",
            seen.faults
        ));
    }
    Ok(Outcome {
        wrong,
        said,
        went_on: !seen.gone,
    })
}

/// What a reader of every image was handed and told, and when.
#[derive(Default)]
struct All {
    got: Vec<(Instant, i32, u64)>,
    faults: Vec<(Instant, String)>,
    /// Each image, when it came, and when it went.
    images: Vec<(i32, Instant, Option<Instant>)>,
}

/// P, alone on a shared stream, hangs in a claim and is killed `hung` seconds later. A new
/// process adds the same publication 2 s after that and publishes ten messages, 100 ms
/// apart. One reader is there from the start and reads every image.
fn play_restarted(name: &str, hung: u64) -> Result<Outcome, String> {
    let dir = TestDir::new(name);
    let (_near, near) = dir.driver("near");
    let all = Arc::new(Mutex::new(All::default()));
    let end = Arc::new(AtomicBool::new(false));
    let (all_by, end_by, at) = (Arc::clone(&all), Arc::clone(&end), near.clone());
    let reader = std::thread::spawn(move || {
        let mut client = Cavalry::connect_to(at).expect("the reader connects");
        let mut subscription = client
            .add_subscription(IPC, STREAM)
            .expect("a subscription");
        while !end_by.load(Ordering::Acquire) {
            let mut got = Vec::new();
            let polled = subscription.poll(
                |body, header| got.push((Instant::now(), header.session_id(), read_body(body).1)),
                64,
            );
            let now = Instant::now();
            let here: Vec<i32> = subscription
                .images()
                .iter()
                .map(|image| image.session_id())
                .collect();
            let mut all = all_by.lock().expect("all");
            let nothing = got.is_empty();
            all.got.extend(got);
            for &session in &here {
                if !all.images.iter().any(|image| image.0 == session) {
                    all.images.push((session, now, None));
                }
            }
            for image in &mut all.images {
                if !here.contains(&image.0) && image.2.is_none() {
                    image.2 = Some(now);
                }
            }
            if let Err(fault) = polled {
                all.faults.push((now, fault.reason().to_string()));
                if matches!(fault, Fault::Closed) {
                    return;
                }
            }
            drop(all);
            if nothing {
                std::thread::sleep(Duration::from_micros(200));
            }
        }
    });
    let mut p = Held::start("publisher", &near, IPC);
    assert_eq!(p.hear(), "ready");
    wait("the reader joins", Duration::from_secs(20), || {
        !all.lock().expect("all").images.is_empty()
    });
    for _ in 0..3 {
        p.say("one");
        assert_eq!(p.hear(), "ok");
    }
    p.say("hold");
    let held = p.hear();
    let stood = Instant::now();
    std::thread::sleep(Duration::from_secs(hung));
    p.child.kill().expect("P is killed");
    p.child.wait().expect("P has gone");
    std::thread::sleep(Duration::from_secs(2));
    let mut next = Held::start("publisher", &near, IPC);
    assert_eq!(next.hear(), "ready");
    next.say("count from 1000");
    let mut sent = Vec::new();
    for _ in 0..10 {
        next.say("one");
        if next.hear() != "ok" {
            break;
        }
        sent.push(Instant::now());
        std::thread::sleep(Duration::from_millis(100));
    }
    let of_next = |all: &All| all.got.iter().filter(|got| got.2 >= 1000).count();
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline && of_next(&all.lock().expect("all")) < sent.len() {
        std::thread::sleep(Duration::from_millis(1));
    }
    // An end or a fault of the old image may come after the last message.
    std::thread::sleep(Duration::from_secs(8));
    end.store(true, Ordering::Release);
    reader.join().expect("the reader ends");
    let told = next.told();
    let all = all.lock().expect("all");
    let since = |at: Instant| at.saturating_duration_since(stood).as_secs_f64();
    let first = all.got.iter().find(|got| got.2 >= 1000);
    let mut said = vec![
        held,
        format!("P hung for {hung} s and was killed; all times are since it hung"),
        format!(
            "the new P sent its first at {:.2} s, and the reader had it at {}",
            sent.first().map_or(0.0, |&at| since(at)),
            first.map_or("no time".to_string(), |got| format!(
                "{:.2} s",
                since(got.0)
            ))
        ),
        format!(
            "WAITED {}",
            first.map_or("for ever".to_string(), |got| format!(
                "{:.2} s",
                got.0.saturating_duration_since(sent[0]).as_secs_f64()
            ))
        ),
    ];
    for (session, came, went) in &all.images {
        said.push(format!(
            "an image came at {:.2} s and {}, with messages {:?}",
            since(*came),
            went.map_or("stayed".to_string(), |at| format!(
                "went at {:.2} s",
                since(at)
            )),
            all.got
                .iter()
                .filter(|got| got.1 == *session)
                .map(|got| got.2)
                .collect::<Vec<_>>()
        ));
    }
    said.push(format!(
        "the reader was told {:?}",
        all.faults
            .iter()
            .map(|(at, fault)| format!("{fault} at {:.2} s", since(*at)))
            .collect::<Vec<_>>()
    ));
    let mut wrong = Vec::new();
    let numbers: Vec<u64> = all.got.iter().map(|got| got.2).collect();
    let owed: Vec<u64> = (0..3).chain(told.iter().map(|sent| sent.2)).collect();
    if numbers != owed {
        wrong.push(format!(
            "TOLD AND MISSING, or twice, or out of order: told {owed:?}, read {numbers:?}"
        ));
    }
    if !all.faults.is_empty() {
        wrong.push("A FAULT FOR NOTHING: nobody who was alive stood in the stream".to_string());
    }
    Ok(Outcome {
        wrong,
        said,
        went_on: all.images.len() == 1 && all.images[0].2.is_none(),
    })
}

fn main() {
    match std::env::var(ROLE).as_deref() {
        Ok("publisher") => return publisher(false),
        Ok("exclusive") => return publisher(true),
        Ok("host") => return host(true),
        Ok("clients") => return host(false),
        Ok("driver") => return driver(),
        _ => {}
    }
    fn scene(name: &str, place: Place, then: Then, over: Over) -> Scene {
        Scene {
            name: name.to_string(),
            place,
            then,
            over,
        }
    }
    use Over::{Ipc, Recorded, Udp};
    use Place::{BeforeItsHeader, InsideAClaim};
    use Then::{
        HeldAlone, HungThenKilled, Killed, KilledInACommand, KilledLate, WokenBefore,
        WokenSoonAfter, WokenTermsLater,
    };
    let scenes = [
        scene("claim-woken-before", InsideAClaim, WokenBefore, Ipc),
        scene("claim-woken-soon-after", InsideAClaim, WokenSoonAfter, Ipc),
        scene(
            "claim-woken-terms-later",
            InsideAClaim,
            WokenTermsLater,
            Ipc,
        ),
        scene("claim-killed", InsideAClaim, Killed, Ipc),
        scene("claim-killed-late", InsideAClaim, KilledLate, Ipc),
        scene("claim-hung-3-killed", InsideAClaim, HungThenKilled(3), Ipc),
        scene("claim-hung-7-killed", InsideAClaim, HungThenKilled(7), Ipc),
        scene(
            "claim-command-7-killed",
            InsideAClaim,
            KilledInACommand(7),
            Ipc,
        ),
        scene("claim-held-alone", InsideAClaim, HeldAlone, Ipc),
        scene("claim-udp", InsideAClaim, WokenSoonAfter, Udp),
        scene("claim-recorded", InsideAClaim, WokenSoonAfter, Recorded),
        scene("header-woken-before", BeforeItsHeader, WokenBefore, Ipc),
        scene(
            "header-woken-soon-after",
            BeforeItsHeader,
            WokenSoonAfter,
            Ipc,
        ),
        scene(
            "header-woken-terms-later",
            BeforeItsHeader,
            WokenTermsLater,
            Ipc,
        ),
        scene("header-killed", BeforeItsHeader, Killed, Ipc),
    ];
    const TOGETHER: [(&str, Wake); 7] = [
        ("together-as-one-0", Wake::AsOne),
        ("together-as-one-1", Wake::AsOne),
        ("together-as-one-2", Wake::AsOne),
        ("together-as-one-3", Wake::AsOne),
        ("together-clients-first", Wake::ClientsFirst),
        ("together-driver-first", Wake::DriverFirst),
        ("together-three-short", Wake::ThreeShort),
    ];
    let (rounds, words): (Vec<String>, Vec<String>) = std::env::args()
        .skip(1)
        .filter(|word| !word.starts_with('-'))
        .partition(|word| {
            word.strip_prefix('x')
                .is_some_and(|n| n.parse::<u32>().is_ok())
        });
    // `x10` among the words makes ten rounds of each scene.
    let rounds: u32 = rounds
        .first()
        .map_or(1, |word| word[1..].parse().expect("rounds"));
    // `w2` makes at most two rounds at a time, for a machine with few cores.
    let (widths, words): (Vec<String>, Vec<String>) = words.into_iter().partition(|word| {
        word.strip_prefix('w')
            .is_some_and(|n| n.parse::<usize>().is_ok())
    });
    let wide: usize = widths
        .first()
        .map_or(6, |word| word[1..].parse().expect("a width"))
        .max(1);
    println!(
        "at most {wide} round(s) at a time, on {} core(s), {}",
        std::thread::available_parallelism().map_or(0, usize::from),
        std::env::consts::OS
    );
    let chosen = |name: &str| words.is_empty() || words.iter().any(|word| name.contains(word));
    // The ports are chosen on this thread, and a child may start on another: the one
    // scene that needs a port runs in a batch of its own (`ports`, "What the rule does
    // not cover").
    let mut batches: Vec<Vec<&Scene>> = Vec::new();
    let scenes: Vec<Scene> = scenes
        .iter()
        .filter(|scene| chosen(&scene.name))
        .flat_map(|scene| {
            (0..rounds).map(|round| Scene {
                name: format!("{}-r{round}", scene.name),
                ..scene.clone()
            })
        })
        .collect();
    for scene in &scenes {
        match batches.last_mut() {
            Some(batch)
                if batch.len() < wide
                    && scene.over != Udp
                    && batch.iter().all(|it| it.over != Udp) =>
            {
                batch.push(scene);
            }
            _ => batches.push(vec![scene]),
        }
    }
    let mut failed = 0;
    let mut report = |name: &str, outcome: std::thread::Result<Result<Outcome, String>>| {
        let (verdict, lines) = match outcome {
            Ok(Ok(outcome)) => {
                let verdict = if outcome.wrong.is_empty() {
                    "green"
                } else {
                    "RED"
                };
                let mut lines = outcome.wrong;
                lines.extend(outcome.said);
                lines.push(format!("the stream went on: {}", outcome.went_on));
                (verdict, lines)
            }
            Ok(Err(why)) => ("NOT MADE", vec![why]),
            Err(_) => ("PANICKED", Vec::new()),
        };
        failed += usize::from(verdict != "green");
        println!("SCENE {name}: {verdict}");
        for line in lines {
            println!("    {line}");
        }
    };
    for batch in batches {
        std::thread::scope(|scope| {
            let running: Vec<_> = batch
                .iter()
                .map(|&scene| (scene.name.as_str(), scope.spawn(move || play(scene))))
                .collect();
            for (name, thread) in running {
                report(name, thread.join());
            }
        });
    }
    let together: Vec<(String, Wake)> = TOGETHER
        .into_iter()
        .filter(|(name, _)| chosen(name))
        .flat_map(|(name, wake)| (0..rounds).map(move |round| (format!("{name}-r{round}"), wake)))
        .collect();
    for batch in together.chunks(wide) {
        std::thread::scope(|scope| {
            let running: Vec<_> = batch
                .iter()
                .map(|(name, wake)| (name, scope.spawn(move || play_together(name, *wake))))
                .collect();
            for (name, thread) in running {
                report(name, thread.join());
            }
        });
    }
    let dropped: Vec<(String, bool, u64, bool)> = [
        ("dropped-exclusive-soon", true, 3, false),
        ("dropped-shared-soon", false, 3, false),
        ("dropped-exclusive-later", true, 7, false),
        ("dropped-shared-later", false, 7, false),
        ("dropped-exclusive-lets-go", true, 3, true),
        ("dropped-shared-lets-go", false, 3, true),
    ]
    .into_iter()
    .filter(|(name, _, _, _)| chosen(name))
    .flat_map(|(name, exclusive, held, lets_go)| {
        (0..rounds).map(move |round| (format!("{name}-r{round}"), exclusive, held, lets_go))
    })
    .collect();
    for batch in dropped.chunks(wide) {
        std::thread::scope(|scope| {
            let running: Vec<_> = batch
                .iter()
                .map(|(name, exclusive, held, lets_go)| {
                    (
                        name,
                        scope.spawn(move || play_dropped(name, *exclusive, *held, *lets_go)),
                    )
                })
                .collect();
            for (name, thread) in running {
                report(name, thread.join());
            }
        });
    }
    let mut fragments: Vec<(String, bool, bool, bool)> = Vec::new();
    for (kind, exclusive) in [("exclusive", true), ("shared", false)] {
        for (place, first) in [("first", true), ("later", false)] {
            for (who, thread_alone) in [("thread", true), ("process", false)] {
                let name = format!("fragments-{kind}-{place}-{who}");
                if chosen(&name) {
                    fragments.extend(
                        (0..rounds)
                            .map(|n| (format!("{name}-r{n}"), exclusive, first, thread_alone)),
                    );
                }
            }
        }
    }
    for batch in fragments.chunks(wide) {
        std::thread::scope(|scope| {
            let running: Vec<_> = batch
                .iter()
                .map(|(name, exclusive, first, thread_alone)| {
                    (
                        name,
                        scope
                            .spawn(move || play_fragments(name, *exclusive, *first, *thread_alone)),
                    )
                })
                .collect();
            for (name, thread) in running {
                report(name, thread.join());
            }
        });
    }
    let restarted: Vec<(String, u64)> = [("restarted-hung-3", 3), ("restarted-hung-17", 17)]
        .into_iter()
        .filter(|(name, _)| chosen(name))
        .flat_map(|(name, hung)| (0..rounds).map(move |n| (format!("{name}-r{n}"), hung)))
        .collect();
    for batch in restarted.chunks(wide) {
        std::thread::scope(|scope| {
            let running: Vec<_> = batch
                .iter()
                .map(|(name, hung)| (name, scope.spawn(move || play_restarted(name, *hung))))
                .collect();
            for (name, thread) in running {
                report(name, thread.join());
            }
        });
    }
    // Ten rounds of each kind and four of its control, at most four at a time.
    let mut alone: Vec<(String, bool, bool)> = Vec::new();
    for (kind, exclusive) in [("shared", false), ("exclusive", true)] {
        alone.extend((0..10).map(|n| (format!("alone-{kind}-{n}"), exclusive, false)));
        alone.extend((0..4).map(|n| (format!("alone-control-{kind}-{n}"), exclusive, true)));
    }
    alone.retain(|(name, _, _)| chosen(name));
    for batch in alone.chunks(wide.min(4)) {
        std::thread::scope(|scope| {
            let running: Vec<_> = batch
                .iter()
                .map(|(name, exclusive, short)| {
                    (
                        name,
                        scope.spawn(move || play_alone(name, *exclusive, *short)),
                    )
                })
                .collect();
            for (name, thread) in running {
                report(name, thread.join());
            }
        });
    }
    println!("{failed} scene(s) not green");
    if failed > 0 {
        std::process::exit(1);
    }
}
