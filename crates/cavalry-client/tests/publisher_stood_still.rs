//! A publisher that stood still past the client timeout is told no position for a message
//! that nobody reads (work item 931; invariant 1).
//!
//! **The scene:** a publisher P is alone on its stream and publishes without rest. A reader
//! R1 reads everything. `SIGSTOP` holds P between two offers for 12 s, past the client
//! timeout of 10 s, while the driver goes on: it lets P's client go, stores the end of the
//! stream and removes the log, and R1 has read the whole of it. Then P is woken and offers
//! at once.
//!
//! **Red** when P was told a position for a message that R1 does not have, and R1 was told
//! no fault. **The control** is a stop of 6 s, after which everything P is told is read.
//!
//! P is a process of its own, this program started again. It is stopped at a moment of
//! chance, and a stop counts when the last claim in the log is committed. So P stands
//! between two offers as far as anybody outside can see; it may have begun the next one.
//!
//! A program with no test harness (`harness = false` in the crate's `Cargo.toml`), since it
//! starts itself again. `cargo test -p cavalry-client --test publisher_stood_still --
//! <words>` runs the rounds whose names hold one of the words.

use std::time::{Duration, Instant};

#[path = "held_still/mod.rs"]
mod held_still;

use held_still::{
    FRAME, Held, Look, Outcome, ROLE, Reader, STREAM, Signals, TestDir, judge, publisher, wait,
};

const IPC: &str = "cavalry:ipc";

/// How often P is stopped in search of a place between two offers.
const STOPS: usize = 20_000;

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
        if let Some((at, 1..)) = look.last_claim() {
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
    r1.remember_from(from);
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
    let seen = r1.finish();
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

fn main() {
    match std::env::var(ROLE).as_deref() {
        Ok("publisher") => return publisher(false),
        Ok("exclusive") => return publisher(true),
        _ => {}
    }
    let words: Vec<String> = std::env::args()
        .skip(1)
        .filter(|word| !word.starts_with('-'))
        .collect();
    let chosen = |name: &str| words.is_empty() || words.iter().any(|word| name.contains(word));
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
        println!("ROUND {name}: {verdict}");
        for line in lines {
            println!("    {line}");
        }
    };
    // Ten rounds of each kind and four of its control, four at a time.
    let mut alone: Vec<(String, bool, bool)> = Vec::new();
    for (kind, exclusive) in [("shared", false), ("exclusive", true)] {
        alone.extend((0..10).map(|n| (format!("{kind}-{n}"), exclusive, false)));
        alone.extend((0..4).map(|n| (format!("control-{kind}-{n}"), exclusive, true)));
    }
    alone.retain(|(name, _, _)| chosen(name));
    for batch in alone.chunks(4) {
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
    println!("{failed} round(s) not green");
    if failed > 0 {
        std::process::exit(1);
    }
}
