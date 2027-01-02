//! What the programs share that hold a publisher still with a real `SIGSTOP` and judge what
//! it and its reader were told: the publisher as a process of its own, the signals, a
//! reader that keeps what it was handed, a look at the log from outside, and the judge.
//!
//! The publisher's process is the program itself, started again with [`ROLE`] in its
//! environment; the program calls [`publisher`] then and returns.

use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write as _;
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cavalry_client::{Cavalry, Fault, Offer, Publication};
use cavalry_driver::Driver;
use cavalry_shm::log::LogBuffers;

pub const STREAM: i32 = 918;

/// What the process started again is told: what it is, the driver's directory and the
/// channel.
pub const ROLE: &str = "CAVALRY_HELD_STILL_ROLE";
const DIR: &str = "CAVALRY_HELD_STILL_DIR";
const CHANNEL: &str = "CAVALRY_HELD_STILL_CHANNEL";

/// Every message fills a frame.
pub const BODY: usize = 1376;
pub const FRAME: i64 = 1408;

pub type Sent = (i64, u64, u64);

pub const P: u64 = 1;
pub const Y: u64 = 2;

pub fn name(writer: u64) -> &'static str {
    if writer == P { "P" } else { "Y" }
}

pub fn fill(body: &mut [u8], writer: u64, number: u64) {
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
pub fn publish(publication: &mut Publication, writer: u64, number: u64) -> Result<i64, Offer> {
    let mut claim = publication.try_claim(BODY)?;
    fill(claim.body(), writer, number);
    Ok(claim.commit() - FRAME)
}

// ---------------------------------------------------------------------------------------
// P, the process that is held still
// ---------------------------------------------------------------------------------------

/// P's life: it does what each line of its input says, and says what it was told.
pub fn publisher(exclusive: bool) {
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
    let mut client = Cavalry::connect_to(dir).expect("P connects");
    let mut publication = if exclusive {
        client.add_exclusive_publication(&channel, STREAM)
    } else {
        client.add_publication(&channel, STREAM)
    }
    .expect("P's publication");
    let mut number = 0;
    let mut told: VecDeque<(i64, u64)> = VecDeque::new();
    println!("ready");
    while let Ok(line) = input.recv() {
        match line.as_str() {
            "flood" => {
                println!("ok");
                // Everything that is not the claim is a moment in which a stop misses.
                let mut closed = None;
                loop {
                    if number % 64 == 0 && input.try_recv().is_ok() {
                        break;
                    }
                    match publish(&mut publication, P, number) {
                        Ok(at) => {
                            if told.len() == 200_000 {
                                told.pop_front();
                            }
                            told.push_back((at, number));
                            number += 1;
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
            "told" => {
                let mut all = String::new();
                for (at, number) in &told {
                    let _ = writeln!(all, "{at} {number}");
                }
                print!("{all}");
                println!("end");
            }
            other => panic!("P does not know {other}"),
        }
    }
}

/// P as this program sees it.
pub struct Held {
    pub child: Child,
    stdin: ChildStdin,
    lines: mpsc::Receiver<String>,
}

impl Held {
    pub fn start(role: &str, dir: &Path, channel: &str) -> Self {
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

    pub fn say(&mut self, line: &str) {
        writeln!(self.stdin, "{line}").expect("the process reads");
    }

    pub fn hear(&self) -> String {
        self.lines
            .recv_timeout(Duration::from_secs(40))
            .expect("the process answers")
    }

    pub fn told(&mut self) -> Vec<Sent> {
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
pub struct Signals {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Signals {
    pub fn new() -> Self {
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

    pub fn send(&mut self, signal: &str, process: u32) {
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
pub struct Got {
    at: i64,
    writer: u64,
    number: u64,
    whole: bool,
}

/// What one reader was handed and told.
#[derive(Default, Debug)]
pub struct Seen {
    got: VecDeque<Got>,
    pub position: i64,
    session: Option<i32>,
    pub faults: Vec<(i64, String)>,
    pub gone: bool,
}

/// What a reader says while it runs.
#[derive(Default)]
struct Progress {
    position: AtomicI64,
    joined: AtomicBool,
    /// Its image went, or it was told a fault.
    over: AtomicBool,
    /// Nothing before this position has to be remembered.
    from: AtomicI64,
    end: AtomicBool,
}

/// A reader on a thread of its own, which keeps what it was handed and told.
pub struct Reader {
    name: &'static str,
    progress: Arc<Progress>,
    thread: Option<JoinHandle<Seen>>,
}

impl Reader {
    pub fn start(name: &'static str, dir: &Path, channel: &str, stream: i32) -> Self {
        let mut client = Cavalry::connect_to(dir).expect("a reader connects");
        let mut subscription = client
            .add_subscription(channel, stream)
            .expect("a subscription");
        let progress = Arc::new(Progress {
            from: AtomicI64::new(i64::MAX),
            ..Progress::default()
        });
        let says = Arc::clone(&progress);
        let thread = std::thread::spawn(move || {
            // A client that drops closes its subscriptions: it lives as long as they do.
            let _client = client;
            let mut seen = Seen::default();
            while !says.end.load(Ordering::Acquire) {
                let image = match seen.session {
                    None => subscription.images().first(),
                    Some(id) => subscription
                        .images()
                        .iter()
                        .find(|image| image.session_id() == id),
                }
                .map(|image| (image.session_id(), image.positions()));
                let before = seen.got.len();
                // A poll of a session that is not there takes what the driver announced.
                let (id, positions) = image.map_or((0, None), |it| (it.0, Some(it.1)));
                let got = &mut seen.got;
                let polled = subscription.bounded_poll(
                    id,
                    |body, header| {
                        let (writer, number, whole) = read_body(body);
                        let at = positions.map_or(-1, |positions| {
                            positions.position(header.term_id(), header.term_offset() as u32)
                        });
                        got.push_back(Got {
                            at,
                            writer,
                            number,
                            whole,
                        });
                    },
                    i64::MAX,
                    64,
                );
                let nothing = seen.got.len() == before;
                if image.is_some() {
                    seen.session = Some(id);
                }
                if let Some(id) = seen.session {
                    match subscription
                        .images()
                        .iter()
                        .find(|image| image.session_id() == id)
                    {
                        Some(image) => seen.position = image.position(),
                        None => seen.gone = true,
                    }
                }
                let from = says.from.load(Ordering::Acquire);
                while seen.got.len() > 200_000 && seen.got.front().is_some_and(|got| got.at < from)
                {
                    seen.got.pop_front();
                }
                let mut closed = false;
                if let Err(fault) = polled {
                    let at = match &fault {
                        Fault::Image { position, .. } => *position,
                        _ => seen.position,
                    };
                    if seen.faults.len() < 8 {
                        seen.faults.push((at, fault.reason().to_string()));
                    }
                    closed = matches!(fault, Fault::Closed);
                    seen.gone |= closed;
                }
                says.position.store(seen.position, Ordering::Release);
                says.joined.store(seen.session.is_some(), Ordering::Release);
                let over = seen.gone || !seen.faults.is_empty();
                says.over.store(over, Ordering::Release);
                if closed {
                    break;
                }
                if nothing {
                    std::thread::sleep(Duration::from_micros(200));
                }
            }
            seen
        });
        Reader {
            name,
            progress,
            thread: Some(thread),
        }
    }

    pub fn position(&self) -> i64 {
        self.progress.position.load(Ordering::Acquire)
    }

    /// Whether its image went, or it was told a fault.
    pub fn over(&self) -> bool {
        self.progress.over.load(Ordering::Acquire)
    }

    pub fn joined(&self) {
        wait("a reader joins", Duration::from_secs(20), || {
            assert!(!self.over(), "{} was told a fault", self.name);
            self.progress.joined.load(Ordering::Acquire)
        });
    }

    /// Nothing before `position` has to be remembered from now on.
    pub fn remember_from(&self, position: i64) {
        self.progress.from.store(position, Ordering::Release);
    }

    /// Ends the reading, and returns what the reader was handed and told.
    pub fn finish(mut self) -> Seen {
        self.progress.end.store(true, Ordering::Release);
        let thread = self.thread.take().expect("it is joined once");
        thread.join().expect("the reader ends")
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.progress.end.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub fn wait(what: &str, limit: Duration, mut done: impl FnMut() -> bool) {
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
pub fn judge(from: i64, told: &[Sent], readers: &[(&str, &Seen)]) -> Vec<String> {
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

/// A directory of its own per scene, removed when the guard drops.
pub struct TestDir(PathBuf);

impl TestDir {
    pub fn new(scene: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("cavalry-held-{}-{scene}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("the scene's directory");
        TestDir(path)
    }

    pub fn driver(&self, which: &str) -> (Driver, PathBuf) {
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
pub struct Look {
    log: LogBuffers,
    file: File,
}

impl Look {
    pub fn new(dir: &Path, registration_id: i64) -> Self {
        Look {
            log: LogBuffers::open(dir, registration_id, false).expect("the log opens"),
            file: File::open(
                dir.join("publications")
                    .join(format!("{registration_id}.logbuffer")),
            )
            .expect("the log's file"),
        }
    }

    pub fn term_length(&self) -> i64 {
        i64::from(self.log.positions().term_length())
    }

    pub fn last_claim(&self) -> Option<(i64, i32)> {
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

pub struct Outcome {
    pub wrong: Vec<String>,
    pub said: Vec<String>,
    /// Whether the stream went on to the end of the scene, with no fault told.
    pub went_on: bool,
}
