//! Work item 918, a draft and evidence only: what an offer and a claim cost in the log as
//! it is before way B (`cavalry-shm-before`, the crate at the commit that `Cargo.toml` names) and with it. Both run
//! in one process, batch by batch in turn, on logs of their own. It measures the
//! publisher's side alone: no driver, no reader, threads not pinned.
//!
//! `cargo test --release -p cavalry-client --test cost_of_an_offer -- --ignored --nocapture`
#![allow(missing_docs)]

use std::hint::{black_box, spin_loop};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::*};
use std::time::Instant;

const TERM: u32 = 1 << 20;
const MTU: u32 = 1408;
/// Messages in one timed batch: the clock's own cost is then under a nanosecond each.
const BATCH: usize = 50;
const ROUNDS: usize = 100_000;
const WARM: usize = 5_000;
/// Messages timed one by one after each batch; the clock's two reads are in each.
const SINGLES: usize = 10;

#[derive(Clone, Copy)]
enum What {
    Offer(usize),
    Claim(usize),
}

/// One log and one publisher of it, at one of the two versions.
trait Publisher: Send {
    fn publish(&mut self, what: What, body: &[u8]);
    fn clean(&mut self);
}

macro_rules! version {
    ($module:ident, $shm:ident, $appender:expr) => {
        mod $module {
            use super::*;
            use $shm::log::{ClaimError, HeaderFields, LogBuffers, LogType, TermAppender};

            pub struct Side {
                log: LogBuffers,
                appender: TermAppender,
                cleaned: i64,
            }

            pub fn sides(dir: &Path, exclusive: bool, publishers: i64) -> Vec<Side> {
                let kind = if exclusive {
                    LogType::Exclusive
                } else {
                    LogType::Concurrent
                };
                let fields = HeaderFields::new(kind, 42, -5, TERM, MTU, TERM / 2, 1, 1001).unwrap();
                let first = LogBuffers::create(dir, &fields).unwrap();
                first.set_connected(true).unwrap();
                let mut logs = vec![first];
                for _ in 1..publishers {
                    logs.push(LogBuffers::open(dir, 42, true).unwrap());
                }
                let appender: fn(&LogBuffers, i64) -> TermAppender = $appender;
                logs.into_iter()
                    .zip(1..)
                    .map(|(log, id)| Side {
                        appender: appender(&log, id),
                        log,
                        cleaned: 0,
                    })
                    .collect()
            }

            impl Publisher for Side {
                #[inline(always)]
                fn publish(&mut self, what: What, body: &[u8]) {
                    loop {
                        let done = match what {
                            What::Offer(length) => self
                                .appender
                                .offer(&body[..length], i64::MAX, 0)
                                .map(|_| ()),
                            What::Claim(length) => {
                                self.appender.try_claim(length, i64::MAX).map(|mut claim| {
                                    claim.body().copy_from_slice(&body[..length]);
                                    claim.commit();
                                })
                            }
                        };
                        match done {
                            Ok(()) => return,
                            Err(ClaimError::AdminAction) => {}
                            Err(error) => panic!("{error}"),
                        }
                    }
                }

                fn clean(&mut self) {
                    let to = self.log.producer_position().unwrap();
                    while self.cleaned < to {
                        self.cleaned = self.log.clean(self.cleaned, to).unwrap();
                    }
                }
            }
        }
    };
}

version!(before, cavalry_shm_before, |log, _| log.appender().unwrap());
version!(with_b, cavalry_shm, |log, id| {
    let appender = log.appender_of(id).unwrap();
    assert!(appender.has_slot());
    appender
});

/// The publishers begin each batch together, and spin for it.
struct Gate {
    publishers: u64,
    arrived: AtomicU64,
}

impl Gate {
    fn wait(&self) {
        let round = self.arrived.fetch_add(1, AcqRel) / self.publishers;
        while self.arrived.load(Acquire) < (round + 1) * self.publishers {
            spin_loop();
        }
    }
}

/// Nanoseconds a message, in batches and one by one.
#[derive(Default)]
struct Times {
    batches: Vec<f64>,
    singles: Vec<f64>,
}

fn step<P: Publisher>(
    side: &mut P,
    what: What,
    gate: &Gate,
    cleans: bool,
    keep: Option<&mut Times>,
) {
    let body = [7u8; 2048];
    gate.wait();
    let begin = Instant::now();
    for _ in 0..BATCH {
        side.publish(what, black_box(&body));
    }
    let batch = begin.elapsed().as_nanos() as f64 / BATCH as f64;
    gate.wait();
    let mut singles = [0.0; SINGLES];
    for single in &mut singles {
        let begin = Instant::now();
        side.publish(what, black_box(&body));
        *single = begin.elapsed().as_nanos() as f64;
    }
    if let Some(times) = keep {
        times.batches.push(batch);
        times.singles.extend(singles);
    }
    gate.wait();
    if cleans {
        side.clean();
    }
}

fn row(name: &str, mut ns: Vec<f64>) {
    ns.sort_by(f64::total_cmp);
    let at = |p: f64| ns[((ns.len() - 1) as f64 * p) as usize];
    println!(
        "  {name:<22} {:8.1} {:8.1} {:8.1} {:8.1} {:10.1}   {}",
        at(0.5),
        at(0.9),
        at(0.99),
        at(0.9999),
        at(1.0),
        ns.len()
    );
}

fn measure(dir: &Path, name: &str, exclusive: bool, publishers: i64, what: What) {
    let dirs = [dir.join("before"), dir.join("with-b")];
    for dir in &dirs {
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir).unwrap();
    }
    let old = before::sides(&dirs[0], exclusive, publishers);
    let new = with_b::sides(&dirs[1], exclusive, publishers);
    let gate = Gate {
        publishers: publishers as u64,
        arrived: AtomicU64::new(0),
    };
    let times: Vec<[Times; 2]> = std::thread::scope(|scope| {
        let threads: Vec<_> = old
            .into_iter()
            .zip(new)
            .enumerate()
            .map(|(index, (mut old, mut new))| {
                let gate = &gate;
                scope.spawn(move || {
                    let mut times: [Times; 2] = Default::default();
                    for round in 0..WARM + ROUNDS {
                        for turn in 0..2 {
                            let version = (round + turn) % 2;
                            let keep = (round >= WARM).then_some(&mut times[version]);
                            if version == 0 {
                                step(&mut old, what, gate, index == 0, keep);
                            } else {
                                step(&mut new, what, gate, index == 0, keep);
                            }
                        }
                    }
                    times
                })
            })
            .collect();
        threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect()
    });
    println!("{name}");
    let mut all: [Times; 2] = Default::default();
    for mut of_one in times {
        for version in 0..2 {
            all[version].batches.append(&mut of_one[version].batches);
            all[version].singles.append(&mut of_one[version].singles);
        }
    }
    let [old, new] = all;
    row("batches, before", old.batches);
    row("batches, with B", new.batches);
    row("one by one, before", old.singles);
    row("one by one, with B", new.singles);
}

fn base() -> PathBuf {
    let shm = Path::new("/dev/shm");
    let base = if shm.is_dir() {
        shm.to_path_buf()
    } else {
        std::env::temp_dir()
    };
    base.join(format!("cavalry-cost-918-{}", std::process::id()))
}

/// Prints and judges nothing: the decision record reads the numbers.
#[test]
#[ignore = "a comparison for work item 918, which prints and asserts no time"]
fn an_offer_and_a_claim_before_and_with_way_b() {
    let processor = std::fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|text| {
            text.lines()
                .find(|line| line.starts_with("model name"))
                .map(str::to_owned)
        });
    println!(
        "{} {}, {}, {} processors; ns a message: batches of {BATCH}, and one by one with the clock in it",
        std::env::consts::OS,
        std::env::consts::ARCH,
        processor.unwrap_or_default(),
        std::thread::available_parallelism().map_or(0, usize::from)
    );
    println!(
        "  {:<22} {:>8} {:>8} {:>8} {:>8} {:>10}   count",
        "", "p50", "p90", "p99", "p99.99", "max"
    );
    let dir = base();
    for (who, exclusive, publishers) in [
        ("shared, one publisher", false, 1),
        ("shared, two publishers", false, 2),
        ("exclusive", true, 1),
    ] {
        for (op, what) in [
            ("offer of 32 bytes", What::Offer(32)),
            ("offer of 1,024 bytes", What::Offer(1024)),
            ("claim of 32 bytes", What::Claim(32)),
        ] {
            measure(&dir, &format!("{who}, {op}"), exclusive, publishers, what);
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}
