//! Five members over five drivers on the loopback, and a leader with entries that no other
//! member holds, which the others stop hearing or which stops hearing them (work item 943;
//! `spec/cluster.md`, "Roles and the election").
//!
//! - `both-ways`: nothing passes between the leader and the others for 9.8 to 10.05 s, the
//!   cut that left five voters in memory with no leader for good.
//! - `one-way`: three of the four others cannot reach the leader, and it reaches all four:
//!   a firewall on the leader's host that refuses what those three send first and lets
//!   answers through. The leader's last entries are lost on their way. It gives up its lead
//!   without a quorum. The fourth, which it hears, stands first, and then the firewall is
//!   opened. From there every member runs and hears every other.
//!
//! `cargo test -p cavalry-raft --test cut_off_leader_drivers -- [both-ways] [one-way] [x<rounds>]`

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use cavalry_driver::Driver;
use cavalry_proto::cluster::CONSENSUS_STREAM_ID;
use cavalry_raft::{ConsensusModule, ElectionState, Role};
use cavalry_shm::counters::CountersReader;
use cavalry_shm::counters::generated::SUBSCRIPTION_POSITION;

mod ports;
#[allow(dead_code, reason = "this test uses a part of what the relay can do")]
mod relay;
use ports::free_ports;
use relay::{Faults, Relay};

const NO_FAULTS: Faults = Faults {
    drop_every: 0,
    hold_every: 0,
};

/// How long a step that is no subject of the test may take.
const LONG: Duration = Duration::from_secs(60);

/// A cluster whose members all run and hear each other has a leader within this.
const BOUND: Duration = Duration::from_secs(30);

/// How long the members follow one leader before a round takes it for elected: a member
/// that is about to open an election still follows.
const STAYS: Duration = Duration::from_secs(2);

/// How long a round without a leader is watched, to tell "late" from "for good".
const WATCH: Duration = Duration::from_secs(90);

struct TestDir(PathBuf);

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Member {
    driver: Driver,
    module: ConsensusModule,
    dir: PathBuf,
}

impl Member {
    fn start(dir: &Path, relay: &Relay, id: i32) -> Self {
        let driver_dir = dir.join(format!("member-{id}"));
        let log_dir = dir.join(format!("member-{id}-log"));
        let driver = Driver::start(&driver_dir, &log_dir).expect("the driver starts");
        let module = ConsensusModule::start(&driver_dir, &log_dir, relay.members_string(id), id)
            .expect("the member starts");
        Self {
            driver,
            module,
            dir: driver_dir,
        }
    }

    fn stop(self) {
        self.module.close().expect("the member closes");
        self.driver.close().expect("the driver closes");
    }

    fn is(&self, state: ElectionState) -> bool {
        self.module.election_state() == state
    }

    /// How many images of consensus streams the member's driver holds.
    fn consensus_images(&self) -> usize {
        let counters = CountersReader::open(&self.dir).expect("the counters file opens");
        let is = |id: &u32| {
            matches!(
                counters.record(*id),
                Ok(Some(record)) if record.type_id() == SUBSCRIPTION_POSITION.0
                    && record.key().get(12..16) == Some(&CONSENSUS_STREAM_ID.to_le_bytes()[..])
            )
        };
        (0..counters.capacity()).filter(is).count()
    }
}

fn states(members: &[Member]) -> Vec<String> {
    members.iter().map(|m| format!("{:?}", m.module)).collect()
}

/// Runs a duty cycle of each member that `runs`, until `done` or for `within`. Returns
/// whether it was done.
fn run(
    members: &mut [Member],
    within: Duration,
    runs: impl Fn(&Member) -> bool,
    mut done: impl FnMut(&[Member]) -> bool,
) -> bool {
    let deadline = Instant::now() + within;
    while !done(members) {
        if Instant::now() >= deadline {
            return false;
        }
        let mut work = 0;
        for member in members.iter_mut().filter(|m| runs(m)) {
            work += member.module.do_work().expect("the member's duty cycle");
        }
        if work == 0 {
            std::thread::sleep(Duration::from_micros(200));
        }
    }
    true
}

/// The same with every member, where anything but done is no round.
fn run_until(
    members: &mut [Member],
    what: &str,
    within: Duration,
    done: impl FnMut(&[Member]) -> bool,
) -> Result<(), String> {
    if run(members, within, |_| true, done) {
        return Ok(());
    }
    Err(format!("{what}: {:?}", states(members)))
}

fn leads(member: &Member) -> bool {
    member.module.role() == Role::Leader
}

/// Whether every member follows one leader.
fn led(members: &[Member]) -> bool {
    members.iter().all(|m| m.is(ElectionState::Closed))
        && members.iter().filter(|m| leads(m)).count() == 1
}

/// Five members, the leader first, with one entry committed on all of them.
fn cluster(dir: &Path, relay: &Relay) -> Result<Vec<Member>, String> {
    let mut members: Vec<Member> = (0..5).map(|id| Member::start(dir, relay, id)).collect();
    run_until(&mut members, "the images", LONG, |members| {
        members.iter().all(|m| m.consensus_images() >= 4)
    })?;
    run_until(&mut members, "a first leader", LONG, |members| {
        led(members) && members.iter().all(|m| m.module.commit_position() > 0)
    })?;
    let leader = members.iter().position(leads).expect("a leader");
    members.swap(0, leader);
    let before = members[0].module.append_position();
    members[0].module.offer(b"everyone").expect("room");
    run_until(&mut members, "the first entry", LONG, |members| {
        members.iter().all(|m| m.module.commit_position() > before)
    })?;
    Ok(members)
}

/// The leader, the first, appends three entries.
fn three_entries(members: &mut [Member]) {
    for n in 0..3_u64 {
        members[0].module.offer(&n.to_le_bytes()).expect("room");
    }
}

/// How long until every member follows one leader and goes on doing so for [`STAYS`],
/// watched for [`WATCH`].
fn elects(members: &mut [Member]) -> Option<Duration> {
    let from = Instant::now();
    let mut since: Option<Instant> = None;
    let stayed = run(
        members,
        WATCH,
        |_| true,
        |members| {
            if !led(members) {
                since = None;
                return false;
            }
            since.get_or_insert_with(Instant::now).elapsed() >= STAYS
        },
    );
    since.filter(|_| stayed).map(|since| since - from)
}

/// How many elections the members held, the first of the cluster among them.
fn elections(members: &[Member]) -> u64 {
    members.iter().map(|m| m.module.counts().elections).sum()
}

/// What a round showed: what it did, and how long the cluster then took to elect.
type Round = Result<(String, Option<Duration>), String>;

fn both_ways(dir: &Path, number: u64, rounds: u64) -> Round {
    let relay = Relay::start(&free_ports(25), NO_FAULTS);
    let mut members = cluster(dir, &relay)?;
    let old = members[0].module.member_id();
    let cut_for = Duration::from_millis(9_800 + 250 * number / (rounds - 1).max(1));
    relay.cut(old);
    let cut = Instant::now();
    three_entries(&mut members);
    run(&mut members, cut_for, |_| true, |_| false);
    let images = members[0].consensus_images();
    let stood = candidacies(&members);
    let began = elections(&members);
    relay.mend(old);
    let lasted = cut.elapsed();
    let took = elects(&mut members);
    let said = format!(
        "cut for {} ms; at its end the old leader held {images} images, and the members had \
         begun {began} elections and stood {stood} times; in the end {} and {}; the old \
         leader leads again: {}",
        lasted.as_millis(),
        elections(&members),
        candidacies(&members),
        took.is_some() && leads(&members[0])
    );
    members.into_iter().for_each(Member::stop);
    Ok((said, took))
}

/// How often the members stood for leader.
fn candidacies(members: &[Member]) -> u64 {
    members.iter().map(|m| m.module.counts().candidacies).sum()
}

fn one_way(dir: &Path) -> Round {
    let relay = Relay::start(&free_ports(25), NO_FAULTS);
    let mut members = cluster(dir, &relay)?;
    let old = members[0].module.member_id();
    let heard = members[1].module.member_id();
    let unheard: Vec<i32> = members[2..].iter().map(|m| m.module.member_id()).collect();
    for &id in &unheard {
        relay.refuse(id, old);
    }
    let refused = Instant::now();
    // The entries of its last second as leader are lost on their way.
    run(&mut members, Duration::from_secs(9), |_| true, |_| false);
    for member in &members[1..] {
        relay.hold_log(member.module.member_id());
    }
    three_entries(&mut members);
    run_until(&mut members, "the leader gives up", LONG, |members| {
        members.iter().all(|m| !m.is(ElectionState::Closed))
    })?;
    let gave_up = refused.elapsed();
    for member in &members[1..] {
        relay.release_log(member.module.member_id());
    }
    let longest = members[0].module.append_position();
    if members[1..]
        .iter()
        .any(|m| m.module.append_position() >= longest)
    {
        return Err(format!("another holds the entries: {:?}", states(&members)));
    }
    // The one that the old leader hears stands first: whoever else is to stand rests until
    // it has asked. Each draws its delay, at most 500 ms, so one round in four goes so by
    // itself.
    let asked = run(
        &mut members,
        LONG,
        |m| m.module.member_id() == heard || !m.is(ElectionState::Nominate),
        |members| members[1].is(ElectionState::CandidateBallot),
    );
    if !asked {
        return Err(format!("nobody stands: {:?}", states(&members)));
    }
    let stood = refused.elapsed();
    // It alone runs until each request has left and arrived, so that the others read it
    // before they do anything else.
    for _ in 0..50 {
        members[1]
            .module
            .do_work()
            .expect("the member's duty cycle");
        std::thread::sleep(Duration::from_millis(1));
    }
    run_until(&mut members, "the others wait for it", LONG, |members| {
        members[2..]
            .iter()
            .all(|m| m.is(ElectionState::FollowerBallot))
    })?;
    for &id in &unheard {
        relay.accept(id, old);
    }
    let against = members[0].module.counts().votes_against;
    let took = elects(&mut members);
    let said = format!(
        "the leader gave up after {} ms; the one that it hears stood after {} ms; the old \
         leader had voted against {against} times; at the end it holds {} images, the members \
         stood {} times, and the old leader leads: {}",
        gave_up.as_millis(),
        stood.as_millis(),
        members[0].consensus_images(),
        candidacies(&members),
        took.is_some() && leads(&members[0])
    );
    members.into_iter().for_each(Member::stop);
    Ok((said, took))
}

fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let rounds = words
        .iter()
        .find_map(|word| word.strip_prefix('x')?.parse().ok())
        .unwrap_or(1_u64);
    let scenes = ["both-ways", "one-way"];
    let named = |name: &str| words.iter().any(|word| word == name);
    let all = !scenes.iter().any(|name| named(name));
    let (mut red, mut none) = (0, 0);
    for scene in scenes.into_iter().filter(|name| all || named(name)) {
        for number in 0..rounds {
            let dir = TestDir(std::env::temp_dir().join(format!(
                "cavalry-raft-{scene}-{}-{number}",
                std::process::id()
            )));
            let _ = std::fs::remove_dir_all(&dir.0);
            let round = match scene {
                "both-ways" => both_ways(&dir.0, number, rounds),
                _ => one_way(&dir.0),
            };
            match round {
                Ok((said, Some(took))) => {
                    let late = took > BOUND;
                    red += u32::from(late);
                    let word = if late { "RED, late" } else { "green" };
                    let took = took.as_millis();
                    println!("SCENE {scene} {number}: {word}: a leader after {took} ms; {said}");
                }
                Ok((said, None)) => {
                    red += 1;
                    let watched = WATCH.as_secs();
                    println!("SCENE {scene} {number}: RED: no leader in {watched} s; {said}");
                }
                Err(why) => {
                    none += 1;
                    println!("SCENE {scene} {number}: NOT MADE: {why}");
                }
            }
        }
    }
    println!("{red} red, {none} not made");
    if red + none == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
