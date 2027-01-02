//! The service beside a member: this program again, as a process of its own, since a
//! stepped clock is a host's and the service is on its member's host. It reads the
//! committed log from position 0, answers each message with the message, and prints a
//! line for each entry. When its client closes, its member's driver having gone, it
//! starts again from position 0 as a new service would, a new life: so every life has to
//! read the same log from its first entry.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::process::parent_id;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cavalry::{Action, Cavalry, ClientError, ClusterError, Entry, Reply};

use super::clock::Clock;
use super::process::{Process, lock};

/// Set for a service's process: the driver directory of its member.
pub const SERVICE: &str = "CAVALRY_CLUSTER_FAULTS_SERVICE";

/// A message of these tests: a number and its complement.
pub fn message(number: u32) -> [u8; 8] {
    let mut bytes = [0; 8];
    bytes[..4].copy_from_slice(&number.to_le_bytes());
    bytes[4..].copy_from_slice(&(!number).to_le_bytes());
    bytes
}

/// The number a message holds, or `None` for bytes that no test sent.
pub fn number(bytes: &[u8]) -> Option<u32> {
    let number = u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?);
    (bytes == message(number)).then_some(number)
}

/// One committed entry, as a service was handed it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Read {
    pub position: i64,
    pub term: i64,
    /// The cluster's time in milliseconds: the wall clock of the leader that appended it.
    pub timestamp: i64,
    /// How many bytes its message has, 0 for an entry that is no message.
    pub length: i64,
    pub what: What,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    /// The message that holds this number.
    Number(i64),
    /// A message that holds none: nothing here sent it.
    Unknown,
    Open(i64),
    Close(i64),
    Term(i64),
    Other,
}

impl What {
    fn fields(self) -> (&'static str, i64) {
        match self {
            What::Number(n) => ("number", n),
            What::Unknown => ("unknown", 0),
            What::Open(id) => ("open", id),
            What::Close(id) => ("close", id),
            What::Term(leader) => ("term", leader),
            What::Other => ("other", 0),
        }
    }

    fn from_fields(name: &str, value: i64) -> Option<Self> {
        Some(match name {
            "number" => What::Number(value),
            "unknown" => What::Unknown,
            "open" => What::Open(value),
            "close" => What::Close(value),
            "term" => What::Term(value),
            "other" => What::Other,
            _ => return None,
        })
    }
}

/// The service's process, until it is killed or the program that started it is gone. No
/// line on its output says that a program was killed while the service waits for a driver.
pub fn run(dir: &Path) {
    let program = parent_id();
    loop {
        let ended = live(dir, program);
        println!("ended {ended}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Ends this process when `program`, which started it, is no longer its parent.
fn end_without(program: u32) {
    if parent_id() != program {
        std::process::exit(0);
    }
}

/// One life of the service: why it ended.
fn live(dir: &Path, program: u32) -> String {
    let mut client = loop {
        match Cavalry::connect_to(dir) {
            Ok(client) => break client,
            // No driver runs there now.
            Err(_) => {
                end_without(program);
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    };
    println!("life");
    let mut service = client.cluster_service();
    let mut out = std::io::stdout().lock();
    loop {
        let polled = service.poll(
            &mut client,
            |committed, replies| {
                let mut length = 0;
                let what = match committed.entry {
                    Entry::SessionMessage {
                        session_id,
                        payload,
                    } => {
                        if replies.reply(session_id, payload) == Reply::Retry {
                            return Action::Abort;
                        }
                        length = payload.len();
                        number(payload).map_or(What::Unknown, |n| What::Number(i64::from(n)))
                    }
                    Entry::SessionOpen { session_id } => What::Open(session_id),
                    Entry::SessionClose { session_id, .. } => What::Close(session_id),
                    Entry::NewLeadershipTerm { leader_member_id } => {
                        What::Term(i64::from(leader_member_id))
                    }
                    Entry::Snapshot | Entry::Timer { .. } | Entry::Other => What::Other,
                };
                let (name, value) = what.fields();
                let _ = writeln!(
                    out,
                    "read {} {} {} {length} {name} {value}",
                    committed.position, committed.leadership_term_id, committed.timestamp
                );
                Action::Continue
            },
            64,
        );
        match polled {
            Ok(0) => {
                end_without(program);
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok(_) => {}
            Err(ClusterError::Client(ClientError::Closed(why))) => {
                return format!("closed: {}", why.reason());
            }
            Err(error) => return format!("error: {error}"),
        }
    }
}

/// What one life read, in order.
#[derive(Default)]
pub struct Life {
    pub reads: Vec<Read>,
    /// Why it ended, once it has.
    pub ended: Option<String>,
}

/// The service beside one member, as the test holds it.
pub struct Service {
    process: Process,
    lives: Arc<Mutex<Vec<Life>>>,
}

impl Service {
    pub fn start(dir: PathBuf, clock: Option<&Clock>) -> Self {
        let mut command = Command::new(std::env::current_exe().expect("this program's path"));
        command
            .env(SERVICE, dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped());
        if let Some(clock) = clock {
            clock.give(&mut command);
        }
        let mut process = Process::start(&mut command);
        let out = process.child().stdout.take().expect("the service's output");
        let lives: Arc<Mutex<Vec<Life>>> = Arc::default();
        let told = Arc::clone(&lives);
        // Ends with the process's output.
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines() {
                let Ok(line) = line else { break };
                hear(&mut lock(&told), &line);
            }
        });
        Self { process, lives }
    }

    /// The id of the service's process.
    pub fn id(&self) -> u32 {
        self.process.id()
    }

    /// Hands `look` every life the service has had.
    pub fn lives<T>(&self, look: impl FnOnce(&[Life]) -> T) -> T {
        look(&lock(&self.lives))
    }

    /// True once the service's present life has read the message `number`.
    pub fn has_read(&self, number: u32) -> bool {
        let wanted = What::Number(i64::from(number));
        self.lives(|lives| {
            lives.last().is_some_and(|life| {
                life.ended.is_none() && life.reads.iter().rev().any(|read| read.what == wanted)
            })
        })
    }
}

fn hear(lives: &mut Vec<Life>, line: &str) {
    if line == "life" {
        lives.push(Life::default());
        return;
    }
    let Some(life) = lives.last_mut() else {
        return;
    };
    if let Some(why) = line.strip_prefix("ended ") {
        life.ended = Some(why.to_owned());
        return;
    }
    let fields: Vec<&str> = line.split(' ').collect();
    let read = match fields[..] {
        ["read", position, term, timestamp, length, name, value] => (|| {
            Some(Read {
                position: position.parse().ok()?,
                term: term.parse().ok()?,
                timestamp: timestamp.parse().ok()?,
                length: length.parse().ok()?,
                what: What::from_fields(name, value.parse().ok()?)?,
            })
        })(),
        _ => None,
    };
    life.reads
        .push(read.unwrap_or_else(|| panic!("a service printed `{line}`")));
}
