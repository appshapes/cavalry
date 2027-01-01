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
//! asserts no bound on either: `spec/cluster.md` states none yet (work item 364). A test
//! that had none for more than 20 s keeps its directory, so that the members' counters
//! say why.
//!
//! # What a member may do
//!
//! A member that meets a fault may end by itself, and `docs/how-to/run-a-cluster.md`
//! then has the operator start it again on its log directory. The test does that for
//! the member the fault is made in, where the fault can lead there, and prints it with
//! the member's own reason: a member with no room, and one held past the timeouts of the
//! client it is to its own driver (`spec/client-protocol.md`, "Liveness and timeouts").
//! Any other member that ends by itself is a failure, in those tests as in every other: a
//! member the fault did not touch does not fall over (invariant 3).
//!
//! A step of a host's clock closes no open client, so in the two clock tests, which step
//! the clock that one member and its service read, no member and no service may end (ADR
//! 0226).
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
//! # What a run leaves
//!
//! A test that passes leaves nothing, but for one with a long time without a leader. That
//! one, a test that fails, and a program that is ended leave the test's directory,
//! `cavalry-faults-<process id>-<time>-<test>` in the host's directory for temporary
//! files, to be read: the members' logs, their counters and what they wrote. Their log
//! buffers, which are most of it, are removed. All that is left so, by this run and by
//! earlier ones, is held to 2 GiB, the newest staying.
//!
//! A run begins only where the directory for temporary files is on a disk, and has room
//! for the most that its tests can take: 4 GiB for each that runs at a time, the 2 GiB
//! that are kept, and 5 GiB that it leaves to the host, 23 GiB for four at a time. It
//! fails where there is less, and says how much there is. The tests are never what
//! fills a host's disk.
//!
//! The keeper is a process beside the program, which ends every process and undoes every
//! mount when the program is gone, and then removes the log buffers. Only a `SIGKILL` of
//! the program and the keeper at one moment, or a host that stops, leaves more: the
//! directories whole, 4 GiB at the most for each test that ran, until the next run holds
//! them to the 2 GiB. The services end by themselves. On Linux the kernel ends the members
//! with the program, by `setpriv` of util-linux, without which no run begins there. On
//! macOS they run on until the next run with the same directory for temporary files, which
//! ends them and names each (`faults/earlier.rs`). By hand, `ps axww | grep cavalry-faults-`
//! lists them beside those of every run that goes on: the number after `cavalry-faults-` is
//! the process id of the run, and a member is to be ended, by its own process id, only
//! where no process has that one. A disk image stays attached until that
//! run too, which detaches it without force and says so, or fails and names it when a
//! process still holds it. By hand, `hdiutil info` lists it, with `cavalry-faults-` in its
//! `image-path` and its device below that, and `hdiutil detach <device>` detaches it. On
//! Linux `mount | grep cavalry-faults-` lists a filesystem that is still mounted, and
//! `sudo umount -l <path>` clears it. One in a namespace is not listed there: it goes with
//! its last process.
//!
//! # The program
//!
//! It has no test harness (`harness = false`): it starts itself again as the services,
//! the keeper and the clock's probe, and it chooses every port on its one thread before
//! its first child (`crates/cavalry-raft/tests/ports/mod.rs`, "What the rule does not
//! cover"). It runs four tests at a time, or `RUST_TEST_THREADS`. An argument that is no
//! flag is a part of the names of the tests to run; `--skip <part>` leaves tests out and
//! `--test-threads <number>` says how many run at a time; any other flag is refused. A
//! run passes when every test it was asked for made its fault and passed: a test that
//! this host cannot make fails the run, which then says what the host lacks.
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
    cluster.closes_no_client();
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
        let program = std::os::unix::process::parent_id();
        keep();
        // The program is gone, or waits for this process with every test ended.
        faults::disk::tidy(Some(program));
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
    let asked = match Asked::read(std::env::args().skip(1)) {
        Ok(asked) => asked,
        Err(why) => {
            eprintln!("cluster_faults: {why}");
            return ExitCode::from(2);
        }
    };
    let chosen: VecDeque<_> = TESTS
        .into_iter()
        .filter(|(name, ..)| asked.wants(name))
        .map(|test| (test, ports::free_ports(PORTS)))
        .collect();
    let at_a_time = asked
        .threads
        .or_else(|| std::env::var("RUST_TEST_THREADS").ok()?.parse().ok())
        .unwrap_or(4)
        .clamp(1, 4);
    let count = chosen.len();
    println!("\nrunning {count} tests, {at_a_time} at a time");
    faults::disk::the_bounds_hold();
    faults::earlier::the_list_is_read();
    faults::image::the_list_is_read();
    // The members first, which write to the images, and both before the directories.
    let undone = faults::earlier::end_members().and_then(|members| {
        for member in members {
            println!("ended, an earlier run's: {member}");
        }
        faults::image::of_earlier_runs()
    });
    match undone {
        Ok(detached) => {
            for image in detached {
                println!("detached, an earlier run's: {image}");
            }
        }
        Err(why) => {
            println!("\ntest result: FAILED. 0 passed; no test was begun: {why}");
            return ExitCode::from(101);
        }
    }
    for dir in faults::disk::tidy(None) {
        println!("removed, an earlier run's: {dir}");
    }
    if count > 0 {
        let host = faults::process::the_check_finds_no_orphan()
            .and_then(|()| faults::disk::enough_free(at_a_time));
        match host {
            Ok(free) => println!("{free}"),
            Err(why) => {
                println!("\ntest result: FAILED. 0 passed; no test was begun: {why}");
                return ExitCode::from(101);
            }
        }
    }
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
    let mounted = faults::room::left(Path::new("/"));
    for mount in &mounted {
        println!(
            "still mounted, and to be unmounted by hand: {}",
            mount.display()
        );
    }
    // The system's own list, after every test and the keeper.
    let attached = faults::image::still_attached().unwrap_or_else(|why| vec![why]);
    for image in &attached {
        println!("still attached, and to be detached by hand: {image}");
    }
    let undone = mounted.is_empty() && attached.is_empty();
    // A fault that was not made proves nothing, so it is no pass.
    let result = match (failed.is_empty() && undone, not_made.is_empty()) {
        (true, true) => "ok",
        (true, false) => "NOT ALL MADE",
        (false, _) => "FAILED",
    };
    println!(
        "\ntest result: {result}. {} passed; {} failed; {} not made on this host",
        count - failed.len() - not_made.len(),
        failed.len(),
        not_made.len()
    );
    if result == "ok" {
        return ExitCode::SUCCESS;
    }
    if !failed.is_empty() {
        println!("failures: {}", failed.join(", "));
    }
    if !not_made.is_empty() {
        println!(
            "not made: {}; give this host what the line of each says it lacks, or leave \
             the test out with `--skip <name>`",
            not_made.join(", ")
        );
    }
    ExitCode::from(101)
}

/// What the command line asks for: the forms of the standard harness that name tests, and
/// no other.
#[derive(Default)]
struct Asked {
    names: Vec<String>,
    skipped: Vec<String>,
    threads: Option<usize>,
}

impl Asked {
    fn read(mut arguments: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut asked = Self::default();
        while let Some(argument) = arguments.next() {
            let (flag, mut value) = match argument.split_once('=') {
                Some((flag, value)) if flag.starts_with("--") => {
                    (flag.to_owned(), Some(value.to_owned()))
                }
                _ => (argument, None),
            };
            let mut value = || {
                let value = value.take().or_else(|| arguments.next());
                value.ok_or_else(|| format!("{flag} takes a value"))
            };
            match flag.as_str() {
                "--skip" => asked.skipped.push(value()?),
                "--test-threads" => {
                    let threads = value()?;
                    let count = threads.parse().ok().filter(|count| *count > 0);
                    asked.threads =
                        Some(count.ok_or_else(|| format!("--test-threads {threads}: a number"))?);
                }
                // This program prints everything as it comes.
                "--nocapture" | "--no-capture" | "--show-output" => {}
                flag if flag.starts_with('-') => {
                    return Err(format!(
                        "{flag} is not known here: give parts of tests' names, --skip <part> \
                         or --test-threads <number>"
                    ));
                }
                _ => asked.names.push(flag),
            }
        }
        Ok(asked)
    }

    fn wants(&self, name: &str) -> bool {
        let has = |parts: &[String]| parts.iter().any(|part| name.contains(part));
        (self.names.is_empty() || has(&self.names)) && !has(&self.skipped)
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
