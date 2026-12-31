//! A cluster of three `cavalry run` processes loses nothing it committed, whatever one
//! fault does to one of them (work item 807; `CLAUDE.md`, invariants 1 and 3).
//!
//! A service runs beside each member and a client offers numbers, one every 5 ms. The
//! test makes one fault in one member, the leader or a follower, while the numbers go
//! on. When the fault is over and the cluster commits again, it holds what every service
//! read, from the log's first entry each time a service started, to one log: each entry
//! once, in order, the same position, term and time beside every member, with every
//! number in it that the cluster had answered. The program first shows that this check
//! finds a loss, on logs made up for it, and that the clock's check finds a step that
//! no process read (`faults/clock.rs`).
//!
//! | Fault | What is done |
//! | --- | --- |
//! | killed | `SIGKILL` to the member's process, and its start on the log directory it had once the others commit without it |
//! | held | `SIGSTOP`, and `SIGCONT` after 4 s, or after 12 s and once the others commit without it: less and more than the leader heartbeat timeout, 10 s |
//! | cut off | every datagram between the member and both others lost, by the relay of `cavalry-raft`'s tests, for 12 s and until the others commit without it |
//! | no room | the member's log directory on a small filesystem that a file fills, for 12 s; then the file is removed, and after 12 s more the member is stopped with `SIGTERM` and started again (`faults/room.rs`) |
//! | clock step | the wall clock of the member and its service an hour ahead, then an hour behind, then right again; each step read back by a process given that clock, and the member's and its service's processes shown to read that clock, or the test fails; a host on which a process does not load the clock does not make the test (`faults/clock.rs`) |
//!
//! Each test prints how long the cluster had no leader and gave the client no answer. It
//! asserts no bound on either: `spec/cluster.md` states none yet (work item 364).
//!
//! # What a member may do
//!
//! A member that meets a fault may end by itself, and `docs/how-to/run-a-cluster.md`
//! then has the operator start it again on its log directory. The test does that for
//! the member the fault is made in, where the fault can lead there, and prints it with
//! the member's own reason: a member with no room, one held past the timeouts of the
//! client it is to its own driver, and one whose clock went forward past them
//! (`spec/client-protocol.md`, "Liveness and timeouts"). Any other member that ends by
//! itself is a failure, in those tests as in every other: a member the fault did not
//! touch does not fall over (invariant 3).
//!
//! A member with no room seldom ends. Its recording of the log has stopped, and it stays
//! what it was, also once there is room again, until an operator stops it: a follower
//! that falls behind (work item 528), or a leader beside which the cluster commits
//! nothing, since a commit position never passes the leader's own append position (work
//! item 808). The test prints which, and asserts neither, so that it holds before that
//! is mended and after.
//!
//! # A failure
//!
//! It prints each member's counters, all that it wrote and what its service read, and
//! keeps the test's directory, which it names. No process outlives the program, however
//! it ends: `faults/process.rs`.
//!
//! # The program
//!
//! It has no test harness (`harness = false`): it starts itself again as the services,
//! the keeper and the clock's probe, and it chooses every port on its one thread before
//! its first child (`crates/cavalry-raft/tests/ports/mod.rs`, "What the rule does not
//! cover"). It runs four tests at a time, or `RUST_TEST_THREADS`. An argument that is no
//! flag is a part of the names of the tests to run:
//!
//! ```sh
//! cargo test -p cavalry --test cluster_faults -- held
//! ```

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::process::ExitCode;
use std::sync::Mutex;
use std::time::{Duration, Instant};

mod faults;
use faults::clock::PROBE;
use faults::process::{KEEPER, end_keeper, keep, lock, start_keeper};
use faults::service::SERVICE;
use faults::{Cluster, PORTS, Who, With};

// The loopback ports and the relay of `cavalry-raft`'s tests, each from its one file.
#[path = "../../cavalry-raft/tests/ports/mod.rs"]
mod ports;
#[allow(dead_code)] // These tests lose no single frame and hold no log.
#[path = "../../cavalry-raft/tests/relay/mod.rs"]
mod relay;

/// Less than the leader heartbeat timeout, 10 s, and more.
const SHORT: Duration = Duration::from_secs(4);
const LONG: Duration = Duration::from_secs(12);

/// An hour, in seconds: past every timeout of the driver and the cluster.
const HOUR: i64 = 3600;

type Test = fn(&mut Cluster, Who);

/// The tests: a name, what the test needs of the host, the fault, and in whom.
const TESTS: [(&str, With, Test, Who); 12] = [
    ("a_leader_killed", With::Nothing, killed, Who::Leader),
    ("a_follower_killed", With::Nothing, killed, Who::Follower),
    (
        "a_leader_held_a_short_time",
        With::Nothing,
        held_short,
        Who::Leader,
    ),
    (
        "a_follower_held_a_short_time",
        With::Nothing,
        held_short,
        Who::Follower,
    ),
    (
        "a_leader_held_a_long_time",
        With::Nothing,
        held_long,
        Who::Leader,
    ),
    (
        "a_follower_held_a_long_time",
        With::Nothing,
        held_long,
        Who::Follower,
    ),
    ("a_leader_cut_off", With::Relay, cut_off, Who::Leader),
    ("a_follower_cut_off", With::Relay, cut_off, Who::Follower),
    ("a_leader_with_no_room", With::Rooms, no_room, Who::Leader),
    (
        "a_follower_with_no_room",
        With::Rooms,
        no_room,
        Who::Follower,
    ),
    (
        "a_leader_whose_clock_steps",
        With::Clocks,
        clock_steps,
        Who::Leader,
    ),
    (
        "a_follower_whose_clock_steps",
        With::Clocks,
        clock_steps,
        Who::Follower,
    ),
];

fn killed(cluster: &mut Cluster, who: Who) {
    let member = cluster.pick(who);
    let fault = Instant::now();
    cluster.kill(member);
    cluster.others_commit(member);
    cluster.start_again(member);
    cluster.settled("the member started again");
    cluster.say_how_long(fault);
}

fn held_short(cluster: &mut Cluster, who: Who) {
    let member = cluster.pick(who);
    let fault = Instant::now();
    cluster.hold(member);
    cluster.go_on(SHORT);
    cluster.let_go(member);
    cluster.settled("the member was let go");
    cluster.say_how_long(fault);
}

fn held_long(cluster: &mut Cluster, who: Who) {
    let member = cluster.pick(who);
    let fault = Instant::now();
    cluster.hold(member);
    cluster.go_on(LONG);
    cluster.others_commit(member);
    cluster.starts_again(member);
    cluster.let_go(member);
    cluster.settled("the member was let go");
    cluster.say_how_long(fault);
}

fn cut_off(cluster: &mut Cluster, who: Who) {
    let member = cluster.pick(who);
    let fault = Instant::now();
    cluster.cut(member);
    cluster.go_on(LONG);
    cluster.others_commit(member);
    cluster.mend(member);
    cluster.settled("the member was joined again");
    cluster.say_how_long(fault);
}

fn no_room(cluster: &mut Cluster, who: Who) {
    let member = cluster.pick(who);
    let fault = Instant::now();
    cluster.fill(member);
    cluster.without_room(member, LONG);
    cluster.free(member);
    let freed = Instant::now();
    cluster.go_on(LONG);
    cluster.say_of(member, freed, "with room again");
    cluster.say(match who {
        Who::Leader => "a leader that leads on and commits nothing here is work item 808",
        Who::Follower => "a follower that follows on and falls behind here is work item 528",
    });
    cluster.stop(member);
    cluster.others_commit(member);
    cluster.start_again(member);
    cluster.settled("the member had room again");
    cluster.say_how_long(fault);
}

fn clock_steps(cluster: &mut Cluster, who: Who) {
    let member = cluster.pick(who);
    let fault = Instant::now();
    cluster.starts_again(member);
    for seconds in [HOUR, -HOUR, 0] {
        cluster.set_clock(member, seconds);
        // Past every timeout that a clock could have moved.
        cluster.go_on(LONG);
        cluster.settled("the clock was stepped");
    }
    cluster.say_how_long(fault);
}

fn main() -> ExitCode {
    if std::env::var_os(KEEPER).is_some() {
        keep();
        return ExitCode::SUCCESS;
    }
    if let Some(dir) = std::env::var_os(SERVICE) {
        faults::service::run(Path::new(&dir));
        return ExitCode::SUCCESS;
    }
    if std::env::var_os(PROBE).is_some() {
        return faults::clock::probe();
    }
    faults::the_check_finds_a_loss();
    let wanted: Vec<String> = std::env::args()
        .skip(1)
        .filter(|argument| !argument.starts_with('-'))
        .collect();
    let chosen: VecDeque<_> = TESTS
        .into_iter()
        .filter(|(name, ..)| wanted.is_empty() || wanted.iter().any(|part| name.contains(part)))
        .map(|test| (test, ports::free_ports(PORTS)))
        .collect();
    let at_a_time = std::env::var("RUST_TEST_THREADS")
        .ok()
        .and_then(|threads| threads.parse().ok())
        .unwrap_or(4)
        .clamp(1, 4);
    let count = chosen.len();
    println!("\nrunning {count} tests, {at_a_time} at a time");
    start_keeper();
    // Its children start after every port is chosen, and the keeper first.
    println!("{}", faults::clock::the_check_finds_a_clock_not_stepped());
    let (chosen, failed) = (Mutex::new(chosen), Mutex::new(Vec::new()));
    let not_made = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..at_a_time {
            scope.spawn(|| {
                loop {
                    let Some((test, ports)) = lock(&chosen).pop_front() else {
                        break;
                    };
                    let name = test.0;
                    let began = Instant::now();
                    match catch_unwind(AssertUnwindSafe(|| run(test, &ports))) {
                        Ok(Ok(said)) => println!(
                            "test {name} ... ok in {} s\n    {}",
                            began.elapsed().as_secs(),
                            said.join("\n    ")
                        ),
                        Ok(Err(why)) => {
                            println!("test {name} ... NOT MADE on this host: {why}");
                            lock(&not_made).push(name);
                        }
                        Err(_) => {
                            println!("test {name} ... FAILED");
                            lock(&failed).push(name);
                        }
                    }
                }
            });
        }
    });
    end_keeper();
    let (failed, not_made) = (lock(&failed), lock(&not_made));
    println!(
        "\ntest result: {}. {} passed; {} failed; {} not made on this host",
        if failed.is_empty() { "ok" } else { "FAILED" },
        count - failed.len() - not_made.len(),
        failed.len(),
        not_made.len()
    );
    if failed.is_empty() {
        ExitCode::SUCCESS
    } else {
        println!("failures: {}", failed.join(", "));
        ExitCode::from(101)
    }
}

/// Runs one test: what it has to say, or why this host cannot make its fault.
fn run(
    (name, with, fault, who): (&'static str, With, Test, Who),
    ports: &[u16],
) -> Result<Vec<String>, String> {
    let mut cluster = Cluster::start(name, ports, with)?;
    fault(&mut cluster, who);
    Ok(cluster.nothing_is_lost())
}
