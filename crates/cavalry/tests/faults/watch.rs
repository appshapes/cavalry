//! What the members' counters say while a fault runs: who leads, and for how long nobody
//! did.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cavalry_shm::counters::generated::{
    CLUSTER_APPEND_POSITION, CLUSTER_COMMIT_POSITION, CLUSTER_ELECTION_STATE,
    CLUSTER_LEADERSHIP_TERM_ID, CLUSTER_ROLE,
};
use cavalry_shm::counters::{CounterId, CountersReader};

use super::process::lock;

/// `cluster.role` of a leader and of a follower, and `cluster.election_state` with no
/// election running (`spec/cluster.md`, "Counters").
const LEADER: i64 = 2;
const FOLLOWER: i64 = 0;
const CLOSED: i64 = 17;

/// What a member says of itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Standing {
    pub role: i64,
    pub election: i64,
    pub term: i64,
    pub append: i64,
    pub commit: i64,
}

impl Standing {
    /// Read from the counters file in the driver directory `dir`; `None` while no member
    /// has its counters there.
    pub fn read(dir: &Path) -> Option<Self> {
        let counters = CountersReader::open(dir).ok()?;
        let mut found = [None; 5];
        for id in 0..counters.capacity() {
            let Ok(Some(record)) = counters.record(id) else {
                continue;
            };
            let place = match CounterId(record.type_id()) {
                CLUSTER_ROLE => 0,
                CLUSTER_ELECTION_STATE => 1,
                CLUSTER_LEADERSHIP_TERM_ID => 2,
                CLUSTER_APPEND_POSITION => 3,
                CLUSTER_COMMIT_POSITION => 4,
                _ => continue,
            };
            found[place] = counters.read(id).ok();
        }
        let [role, election, term, append, commit] = found;
        Some(Self {
            role: role?,
            election: election?,
            term: term?,
            append: append?,
            commit: commit?,
        })
    }

    pub fn leads(&self) -> bool {
        self.role == LEADER && self.election == CLOSED
    }

    pub fn follows(&self) -> bool {
        self.role == FOLLOWER && self.election == CLOSED
    }
}

/// Every counter of the driver directory `dir` that is not 0 and that says something of
/// a cluster, a recording or a driver's bounds, by its label.
pub fn counters(dir: &Path) -> String {
    let counters = match CountersReader::open(dir) {
        Ok(counters) => counters,
        Err(error) => return format!("no counters: {error}"),
    };
    let mut said = Vec::new();
    for id in 0..counters.capacity() {
        let (Ok(Some(record)), Ok(value)) = (counters.record(id), counters.read(id)) else {
            continue;
        };
        let label = record.label();
        let told = ["cluster.", "recording.", "run.", "driver.", "receiver."]
            .iter()
            .any(|family| label.starts_with(family));
        if told && value != 0 {
            said.push(format!("{label} = {value}"));
        }
    }
    said.join("; ")
}

/// Reads the members' counters every few milliseconds, on a thread of its own.
pub struct Watch {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

struct Shared {
    dirs: Vec<PathBuf>,
    stop: AtomicBool,
    /// Whether the member counts: one that was killed or is held leaves counters that say
    /// what it was, and one that is cut off leads nobody.
    counts: Vec<AtomicBool>,
    seen: Mutex<Seen>,
}

struct Seen {
    leader: Option<usize>,
    /// When nobody led, from when and for how long. The last goes on while there is no
    /// leader.
    without: Vec<(Instant, Duration)>,
}

impl Watch {
    pub fn start(dirs: Vec<PathBuf>) -> Self {
        let shared = Arc::new(Shared {
            counts: dirs.iter().map(|_| AtomicBool::new(true)).collect(),
            dirs,
            stop: AtomicBool::new(false),
            seen: Mutex::new(Seen {
                leader: None,
                without: Vec::new(),
            }),
        });
        let given = Arc::clone(&shared);
        let thread = std::thread::spawn(move || {
            while !given.stop.load(Ordering::Acquire) {
                given.look();
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        Self {
            shared,
            thread: Some(thread),
        }
    }

    /// Counts the member, or no longer.
    pub fn count(&self, member: usize, counts: bool) {
        self.shared.counts[member].store(counts, Ordering::Release);
        self.shared.look();
    }

    /// The member that leads now, among those that count.
    pub fn leader(&self) -> Option<usize> {
        lock(&self.shared.seen).leader
    }

    /// The longest time after `since` in which no member that counts led.
    pub fn longest_without(&self, since: Instant) -> Duration {
        lock(&self.shared.seen)
            .without
            .iter()
            .filter(|(from, lasted)| *from + *lasted >= since)
            .map(|(_, lasted)| *lasted)
            .max()
            .unwrap_or_default()
    }
}

impl Shared {
    fn look(&self) {
        // Under the lock from the first read: the thread and `Watch::count` both look, and
        // an older look must not be stored over a newer one.
        let mut seen = lock(&self.seen);
        let leader = (0..self.dirs.len())
            .filter(|&member| self.counts[member].load(Ordering::Acquire))
            .filter_map(|member| Some((member, Standing::read(&self.dirs[member])?)))
            .filter(|(_, standing)| standing.leads())
            .max_by_key(|(_, standing)| standing.term)
            .map(|(member, _)| member);
        match (leader, seen.leader) {
            (None, Some(_)) => seen.without.push((Instant::now(), Duration::ZERO)),
            (_, None) => {
                if let Some((from, lasted)) = seen.without.last_mut() {
                    *lasted = from.elapsed();
                }
            }
            _ => {}
        }
        seen.leader = leader;
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
