//! Work item 918: what a claim and a commit cost on a shared publication in each of the
//! ways that the decision record weighs. It compares the ways on one machine and is no
//! measure of Cavalry: it has a ring of its own, no driver, no limit and no mapping.
//!
//! `cargo test --release -p cavalry-shm --test ways_of_a_commit -- --ignored --nocapture`
#![allow(missing_docs)]

use std::hint::{black_box, spin_loop};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering::*};
use std::time::Instant;

const SLOTS: usize = 4096;
const FRAME: i64 = 64;
/// Messages in one timed batch: enough that the clock's own cost is a part of a
/// nanosecond a message, the same for each way.
const BATCH: usize = 50;
const ROUNDS: usize = 100_000;
const WARM: usize = 5_000;

const WAYS: [&str; 7] = [
    "today: two stores",
    "A, the commit alone",
    "A in full: two swaps",
    "C: two swaps and a load",
    "B: two stores more",
    "D: B, and A's commit",
    "E: C, if the tail says",
];

#[repr(C, align(64))]
struct Frame {
    word: AtomicU64,
    rest: [AtomicU64; 7],
}

#[repr(C, align(128))]
struct Line(AtomicI64);

/// The publishers begin each batch together, and spin for it: one that is parked comes
/// back after the other has finished.
struct Gate {
    publishers: i64,
    arrived: Line,
}

impl Gate {
    fn wait(&self) {
        let round = self.arrived.0.fetch_add(1, AcqRel) / self.publishers;
        while self.arrived.0.load(Acquire) < (round + 1) * self.publishers {
            spin_loop();
        }
    }
}

struct Shared {
    frames: Vec<Frame>,
    tail: Line,
    active: Line,
    read: Line,
    stop: AtomicBool,
}

fn committed(round_trip: i64) -> u64 {
    (round_trip as u32 as u64) << 32 | FRAME as u64
}

#[inline(always)]
fn publish<const WAY: usize>(shared: &Shared, mine: &Line, tag: u64, n: usize) -> bool {
    if WAY == 4 || WAY == 5 {
        mine.0.store(shared.tail.0.load(Acquire), Relaxed);
    }
    let before = shared.tail.0.fetch_add(FRAME, AcqRel);
    // E: a bit of the tail says whether the log has more than one publisher; here it is
    // the sign, which the test sets for the scenes with two.
    let swaps = WAY == 2 || WAY == 3 || WAY == 6 && before < 0;
    let at = (before & i64::MAX) / FRAME;
    let frame = &shared.frames[at as usize % SLOTS];
    let claimed = tag << 32 | u64::from((-FRAME as i32) as u32);
    if swaps {
        // What the round before left stands for the 0 of a cleaned place.
        let clean = committed(at - SLOTS as i64);
        if frame
            .word
            .compare_exchange(clean, claimed, AcqRel, Relaxed)
            .is_err()
        {
            return false;
        }
        if WAY == 3 && shared.active.0.load(Acquire) != 0 {
            return false;
        }
    } else {
        frame.word.store(claimed, Release);
    }
    for (i, cell) in frame.rest.iter().enumerate() {
        cell.store((n + i) as u64, Relaxed);
    }
    let done = if WAY == 0 || WAY == 4 || WAY == 6 && !swaps {
        frame.word.store(committed(at), Release);
        true
    } else {
        frame
            .word
            .compare_exchange(claimed, committed(at), Release, Relaxed)
            .is_ok()
    };
    if WAY == 4 || WAY == 5 {
        mine.0.store(i64::MAX, Release);
    }
    done
}

fn batch<const WAY: usize>(shared: &Shared, mine: &Line, tag: u64, paced: bool) -> f64 {
    if paced {
        while (shared.tail.0.load(Relaxed) & i64::MAX) / FRAME - shared.read.0.load(Acquire)
            > SLOTS as i64 / 4
        {
            spin_loop();
        }
    }
    let begin = Instant::now();
    for n in 0..BATCH {
        assert!(publish::<WAY>(shared, mine, tag, black_box(n)));
    }
    begin.elapsed().as_nanos() as f64 / BATCH as f64
}

fn publisher(shared: &Shared, gate: &Gate, tag: u64, paced: bool) -> [Vec<f64>; 7] {
    let mine = Line(AtomicI64::new(i64::MAX));
    let mut times: [Vec<f64>; 7] = Default::default();
    for round in 0..WARM + ROUNDS {
        for step in 0..WAYS.len() {
            let way = (round + step) % WAYS.len();
            gate.wait();
            let ns = match way {
                0 => batch::<0>(shared, &mine, tag, paced),
                1 => batch::<1>(shared, &mine, tag, paced),
                2 => batch::<2>(shared, &mine, tag, paced),
                3 => batch::<3>(shared, &mine, tag, paced),
                4 => batch::<4>(shared, &mine, tag, paced),
                5 => batch::<5>(shared, &mine, tag, paced),
                _ => batch::<6>(shared, &mine, tag, paced),
            };
            if round >= WARM {
                times[way].push(ns);
            }
        }
    }
    times
}

fn read_all(shared: &Shared) {
    let mut at = 0;
    while !shared.stop.load(Relaxed) {
        let frame = &shared.frames[at as usize % SLOTS];
        if frame.word.load(Acquire) == committed(at) {
            black_box(frame.rest[3].load(Relaxed));
            at += 1;
            shared.read.0.store(at, Release);
        } else {
            spin_loop();
        }
    }
}

fn measure(publishers: usize, reader: bool) {
    let shared = Shared {
        frames: (0..SLOTS as i64)
            .map(|at| Frame {
                word: AtomicU64::new(committed(at - SLOTS as i64)),
                rest: Default::default(),
            })
            .collect(),
        tail: Line(AtomicI64::new(if publishers > 1 { i64::MIN } else { 0 })),
        active: Line(AtomicI64::new(0)),
        read: Line(AtomicI64::new(0)),
        stop: AtomicBool::new(false),
    };
    let gate = Gate {
        publishers: publishers as i64,
        arrived: Line(AtomicI64::new(0)),
    };
    let (shared, gate) = (&shared, &gate);
    let times: Vec<[Vec<f64>; 7]> = std::thread::scope(|scope| {
        if reader {
            scope.spawn(move || read_all(shared));
        }
        let threads: Vec<_> = (0..publishers as u64)
            .map(|p| scope.spawn(move || publisher(shared, gate, 7 + p, reader)))
            .collect();
        let times = threads.into_iter().map(|t| t.join().unwrap()).collect();
        shared.stop.store(true, Relaxed);
        times
    });
    println!(
        "{publishers} publisher(s), {}",
        if reader {
            "a reader spins on the next word"
        } else {
            "no reader"
        }
    );
    println!(
        "  {:<24} {:>7} {:>7} {:>7} {:>8} {:>9}  ns a message, in batches of {BATCH}",
        "", "p50", "p90", "p99", "p99.99", "max"
    );
    for (way, name) in WAYS.iter().enumerate() {
        let mut ns: Vec<f64> = times.iter().flat_map(|t| t[way].iter().copied()).collect();
        ns.sort_by(f64::total_cmp);
        let at = |p: f64| ns[((ns.len() - 1) as f64 * p) as usize];
        println!(
            "  {name:<24} {:7.1} {:7.1} {:7.1} {:8.1} {:9.1}  {} messages",
            at(0.5),
            at(0.9),
            at(0.99),
            at(0.9999),
            at(1.0),
            ns.len() * BATCH
        );
    }
}

/// Prints and judges nothing: the decision record reads the numbers.
#[test]
#[ignore = "a comparison for work item 918, which prints and asserts no time"]
fn the_ways_side_by_side() {
    let processor = std::fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|text| {
            text.lines()
                .find(|line| line.starts_with("model name"))
                .map(str::to_owned)
        });
    println!(
        "{} {}, {}, {} processors, threads not pinned",
        std::env::consts::OS,
        std::env::consts::ARCH,
        processor.unwrap_or_default(),
        std::thread::available_parallelism().map_or(0, usize::from)
    );
    for publishers in [1, 2] {
        for reader in [false, true] {
            measure(publishers, reader);
        }
    }
}
