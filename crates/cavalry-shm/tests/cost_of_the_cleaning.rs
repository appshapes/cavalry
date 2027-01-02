//! What the cleaning's look at each frame costs in the driver (ADR 0237), by hand:
//! `cargo test --release -p cavalry-shm --test cost_of_the_cleaning -- --ignored --nocapture`.
//! A branch for measuring, never merged.
//!
//! Another thread writes a term of frames of one size. This thread then cleans it range by
//! range, as the conductor does behind a reader, by turns without the look and with it, and
//! times each range. Every figure is of one range, cleaned once. The longest is the window,
//! half a term: what one pass cleans when the slowest reader jumps by a window. The writing is timed as
//! well, a term at a time and with nothing else running: what one publisher can write at
//! the most, which is what the cleaning has to keep up with.

use std::time::Instant;

use cavalry_shm::log::layout::LogType;
use cavalry_shm::log::{HeaderFields, LogBuffers};

const TERM: u32 = 64 * 1024 * 1024;
const ROUNDS: usize = 12;

/// The writing of a term by turns with nothing in the messages and with every body filled,
/// which is what a publisher of real messages does at the least.
fn time_the_writing(dir: &std::path::Path, frame: usize) {
    let mut times = [Vec::new(), Vec::new()];
    for round in 0..2 * ROUNDS {
        let filled = round % 2 == 1;
        let _ = std::fs::remove_dir_all(dir);
        let fields = HeaderFields::new(LogType::Concurrent, 42, 0, TERM, 1408, TERM / 2, 1, 1001)
            .expect("fields");
        let log = LogBuffers::create(dir, &fields).expect("a log");
        let mut appender = log.appender().expect("an appender");
        let begin = Instant::now();
        for n in 0..TERM as usize / frame {
            let mut claim = appender.try_claim(frame - 32, i64::MAX).expect("a claim");
            if filled {
                claim.body().fill(n as u8 | 1);
            }
            claim.commit();
        }
        times[usize::from(filled)].push(begin.elapsed().as_nanos());
    }
    for (name, times) in ["empty", "filled"].iter().zip(&mut times) {
        times.sort_unstable();
        println!(
            "frames of {frame:>4}, a term written with its bodies {name}: {} / {} / {} µs, fastest / middle / slowest ({ROUNDS})",
            times[0] / 1000,
            times[ROUNDS / 2] / 1000,
            times[ROUNDS - 1] / 1000
        );
    }
}

#[test]
#[ignore = "a measurement"]
fn the_cost_of_the_look_at_each_frame() {
    let dir = std::env::temp_dir().join(format!("cavalry-cleaning-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    println!("{} {}", std::env::consts::OS, std::env::consts::ARCH);
    println!("ns for one range: p50 / p99 / p99.99 / max (ranges)");
    for frame in [32usize, 64, 1024] {
        time_the_writing(&dir, frame);
        for range in [4096i64, 65_536, 4 * 1024 * 1024, 32 * 1024 * 1024] {
            let mut times = [Vec::new(), Vec::new()];
            let mut written = Vec::new();
            for round in 0..ROUNDS {
                let _ = std::fs::remove_dir_all(&dir);
                let fields =
                    HeaderFields::new(LogType::Concurrent, 42, 0, TERM, 1408, TERM / 2, 1, 1001)
                        .expect("fields");
                let log = LogBuffers::create(&dir, &fields).expect("a log");
                let mut appender = log.appender().expect("an appender");
                let begin = Instant::now();
                std::thread::scope(|scope| {
                    scope.spawn(|| {
                        for _ in 0..TERM as usize / frame {
                            appender
                                .try_claim(frame - 32, i64::MAX)
                                .expect("a claim")
                                .commit();
                        }
                    });
                });
                written.push(begin.elapsed().as_nanos());
                let (mut clean, mut turn) = (0, round);
                while clean < i64::from(TERM) {
                    let look = turn % 2;
                    let begin = Instant::now();
                    let to = if look == 1 {
                        log.committed_to(clean, clean + range).expect("frames")
                    } else {
                        clean + range
                    };
                    let cleaned = log.clean(clean, to).expect("cleans");
                    let took = begin.elapsed().as_nanos();
                    assert_eq!(cleaned, clean + range);
                    times[look].push(took);
                    clean = cleaned;
                    turn += 1;
                }
            }
            written.sort_unstable();
            println!(
                "frames of {frame:>4}, a term written in {} / {} / {} µs, fastest / middle / slowest ({ROUNDS})",
                written[0] / 1000,
                written[ROUNDS / 2] / 1000,
                written[ROUNDS - 1] / 1000
            );
            for (name, times) in ["without", "with   "].iter().zip(&mut times) {
                times.sort_unstable();
                let at = |share: f64| times[((times.len() - 1) as f64 * share) as usize];
                println!(
                    "frames of {frame:>4}, range {range:>7}, {name} the look: {} / {} / {} / {} ({})",
                    at(0.5),
                    at(0.99),
                    at(0.9999),
                    at(1.0),
                    times.len()
                );
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}
