//! A cluster of three `cavalry run` processes, a service beside each and a client's
//! session, for `tests/cluster_faults.rs`, which makes one fault in it at a time.

use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread::ThreadId;
use std::time::{Duration, Instant, SystemTime};

use crate::relay::{Faults, Relay};

pub mod clock;
pub mod disk;
pub mod earlier;
pub mod image;
pub mod process;
pub mod room;
pub mod service;
pub mod session;
pub mod watch;

use clock::Clock;
use process::Process;
use room::Room;
use service::{Read, Service, What};
use session::Session;
use watch::{Standing, Watch};

/// The loopback ports of one cluster: five for each member and the client's.
pub const PORTS: usize = 16;

/// The bound of every wait for the cluster. The longest that ends by itself: an election
/// after a lost leader, 21 s at the most that has been seen (work item 510), then an
/// image cool-down, 10 s, and a service that finds its driver gone, 10 s.
const BOUND: Duration = Duration::from_secs(90);

/// How many numbers offered after a moment are answered before the test says that the
/// cluster commits again: half a second of the client's.
const COMMITS: usize = 100;

/// A time without a leader past which a test that passes keeps its directory, so that the
/// members' counters say why (`CLAUDE.md`, invariant 4). It is no bound of the cluster's:
/// `spec/cluster.md` states none yet (work item 364). Twenty runs on a Mac had 12.2 s at
/// the most but for one of 28.0 s, which nothing was left to explain, and one on Linux
/// had 15.8 s.
const LONG_WITHOUT: Duration = Duration::from_secs(20);

/// What a test needs of the host beside the three processes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum With {
    /// Nothing more.
    Nothing,
    /// The members' datagrams to each other through a relay that can cut one off.
    Relay,
    /// Each member's log directory on a small filesystem of its own.
    Rooms,
    /// Each member's processes on a clock of their own.
    Clocks,
}

/// Which member a fault is made in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Who {
    Leader,
    Follower,
}

struct Member {
    dir: PathBuf,
    log_dir: PathBuf,
    /// Everything the member's processes wrote to standard error, one after another.
    stderr: PathBuf,
    process: Option<Process>,
    service: Option<Service>,
}

pub struct Cluster {
    name: &'static str,
    dir: PathBuf,
    strings: Vec<String>,
    /// Before the rooms, which cannot go while a member writes to them: fields drop in
    /// this order.
    members: Vec<Member>,
    session: Option<Session>,
    watch: Option<Watch>,
    relay: Option<Relay>,
    rooms: Vec<Room>,
    clocks: Vec<Clock>,
    /// Members that are down because the test has them so.
    down: [bool; 3],
    /// The member that the test has told to stop.
    stopping: Option<usize>,
    /// The member that the fault was made in, once it is chosen.
    touched: Option<usize>,
    /// The member that the fault may lead to end by itself, which is then started again,
    /// as an operator does it. Any other member that ends by itself fails the test.
    starts_again: Option<usize>,
    said: Vec<String>,
    /// The most of the disk the test's directory has held, in KiB, and when it was last
    /// weighed.
    held: (u64, Instant),
    /// Whether the test's directory stays though the test passes.
    kept: bool,
    /// The thread the test runs on, which starts every member and outlives them.
    thread: ThreadId,
}

impl Cluster {
    /// Starts the three members, their services and the client, and waits until the
    /// cluster commits; or says why this host cannot do what `with` asks.
    pub fn start(name: &'static str, ports: &[u16], with: With) -> Result<Self, String> {
        let dir = own_directory(name);
        let (own, client_port) = (&ports[..15], ports[15]);
        let plain = members_string(own);
        let relay = (with == With::Relay).then(|| {
            Relay::start(
                own,
                Faults {
                    drop_every: 0,
                    hold_every: 0,
                },
            )
        });
        let strings = (0..3)
            .map(|id| match &relay {
                Some(relay) => relay.members_string(id).to_owned(),
                None => plain.clone(),
            })
            .collect();
        let mut cluster = Self {
            name,
            strings,
            members: Vec::new(),
            session: None,
            watch: None,
            relay,
            rooms: Vec::new(),
            clocks: Vec::new(),
            down: [false; 3],
            stopping: None,
            touched: None,
            starts_again: None,
            said: Vec::new(),
            held: (0, Instant::now()),
            kept: false,
            thread: std::thread::current().id(),
            dir,
        };
        let dir = cluster.dir.clone();
        if with == With::Rooms {
            for member in 0..3 {
                cluster
                    .rooms
                    .push(Room::make(&dir, &format!("room-{member}"))?);
            }
        }
        if with == With::Clocks {
            cluster.clocks = Clock::build(&dir, 3)?;
        }
        for id in 0..3 {
            let log_dir = match cluster.rooms.get(id) {
                Some(room) => room.log_dir(),
                None => dir.join(format!("member-{id}-log")),
            };
            cluster.members.push(Member {
                dir: dir.join(format!("member-{id}")),
                log_dir,
                stderr: dir.join(format!("member-{id}.stderr")),
                process: None,
                service: None,
            });
            cluster.run(id);
        }
        cluster.watch = Some(Watch::start(
            cluster.members.iter().map(|m| m.dir.clone()).collect(),
        ));
        for id in 0..3 {
            let service = Service::start(cluster.members[id].dir.clone(), cluster.clocks.get(id));
            cluster.members[id].service = Some(service);
        }
        cluster.session = Some(Session::start(&dir, plain, client_port));
        cluster.settled("the cluster started");
        Ok(cluster)
    }

    /// Starts the member's `cavalry run`, on the directories it has.
    fn run(&mut self, id: usize) {
        let member = &mut self.members[id];
        let program = env!("CARGO_BIN_EXE_cavalry");
        assert_eq!(
            std::thread::current().id(),
            self.thread,
            "a member ends with the thread that starts it, so the test's own starts it"
        );
        let words = process::ends_with_its_parent(program);
        let mut command = match self.rooms.get(id) {
            Some(room) => room.enter(words[0]),
            None => Command::new(words[0]),
        };
        command.args(&words[1..]);
        // The test sets what it tests: the developer's shell does not leak in.
        for name in [
            "CAVALRY_DIR",
            "CAVALRY_LOG_DIR",
            "CAVALRY_CONDUCTOR_IDLE_STRATEGY",
        ] {
            command.env_remove(name);
        }
        let stderr = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&member.stderr)
            .expect("the member's standard error");
        command
            .arg("run")
            .arg("--dir")
            .arg(&member.dir)
            .arg("--log-dir")
            .arg(&member.log_dir)
            .env("CAVALRY_CLUSTER_MEMBERS", &self.strings[id])
            .env("CAVALRY_CLUSTER_MEMBER_ID", id.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(stderr);
        if let Some(clock) = self.clocks.get(id) {
            clock.give(&mut command);
        }
        member.process = Some(Process::start(&mut command));
    }

    /// Adds a line to what the test prints of itself when it passes.
    pub fn say(&mut self, line: impl Into<String>) {
        self.said.push(line.into());
    }

    fn watch(&self) -> &Watch {
        self.watch
            .as_ref()
            .expect("the watch runs with the cluster")
    }

    fn session(&self) -> &Session {
        self.session
            .as_ref()
            .expect("the client runs with the cluster")
    }

    fn standings(&self) -> Vec<Option<Standing>> {
        self.members
            .iter()
            .map(|m| Standing::read(&m.dir))
            .collect()
    }

    /// Waits until `done`, looking after the members meanwhile, or fails with `what`.
    fn wait(&mut self, what: &str, mut done: impl FnMut(&Self) -> bool) {
        let began = Instant::now();
        while !done(self) {
            assert!(
                began.elapsed() < BOUND,
                "{}: not within {} s: {what}",
                self.name,
                BOUND.as_secs()
            );
            self.tend();
            self.weigh();
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Goes on for `time`, looking after the members.
    pub fn go_on(&mut self, time: Duration) {
        let began = Instant::now();
        self.wait("some time passed", |_| began.elapsed() >= time);
    }

    /// Weighs the test's directory once a second, and fails a test that takes more of the
    /// disk than a run was begun with for it.
    fn weigh(&mut self) {
        if self.held.1.elapsed() < Duration::from_secs(1) {
            return;
        }
        let held = disk::held_kib(&self.dir).max(self.held.0);
        self.held = (held, Instant::now());
        assert!(
            held <= disk::A_TEST_KIB,
            "{}: the test's directory holds {held} KiB, past the {} that a run is begun \
             with for each test: `A_TEST_KIB` in faults/disk.rs, and what the host has to \
             have free, are too low",
            self.name,
            disk::A_TEST_KIB
        );
    }

    /// Finds a member whose process ended with nobody ending it: it is started again on
    /// its log directory where it is the member the fault may do that to, and fails the
    /// test where it is not.
    fn tend(&mut self) {
        for id in 0..3 {
            let ended = self.members[id].process.as_mut().and_then(Process::ended);
            let Some(status) = ended else { continue };
            self.members[id].process = None;
            assert!(
                self.starts_again == Some(id) || self.down[id],
                "{}: member {id}'s process ended by itself with {status}",
                self.name
            );
            if self.stopping == Some(id) {
                assert!(
                    status.success(),
                    "{}: member {id} was stopped with SIGTERM and ended with {status}",
                    self.name
                );
                self.say(format!("member {id} was stopped, with {status}"));
                continue;
            }
            let why = self.last_words(id);
            self.say(format!("member {id} ended by itself with {status}: {why}"));
            if !self.down[id] {
                self.run(id);
                self.say(format!(
                    "member {id} was started again on its log directory"
                ));
            }
        }
    }

    /// Why a member's process ended, from what it wrote.
    fn last_words(&self, id: usize) -> String {
        let said = std::fs::read_to_string(&self.members[id].stderr).unwrap_or_default();
        said.lines()
            .rev()
            .find(|line| line.contains("the cluster member stopped"))
            .or_else(|| said.lines().last())
            .unwrap_or("it wrote nothing")
            .to_owned()
    }

    /// Waits until one member leads the other two in one term, all three run, and the
    /// client's numbers are answered.
    pub fn settled(&mut self, what: &str) {
        self.wait(&format!("{what}: one leads and two follow"), |cluster| {
            let standings: Vec<Standing> = cluster.standings().into_iter().flatten().collect();
            standings.len() == 3
                && standings.iter().filter(|s| s.leads()).count() == 1
                && standings.iter().filter(|s| s.follows()).count() == 2
                && standings.iter().all(|s| s.term == standings[0].term)
        });
        self.commits(what);
    }

    /// Waits until the cluster answers numbers offered from now on.
    fn commits(&mut self, what: &str) {
        let since = Instant::now();
        self.wait(&format!("{what}: the cluster commits"), |cluster| {
            cluster.session().state(|s| s.answered_since(since)) >= COMMITS
        });
    }

    /// The member a fault is made in, now.
    pub fn pick(&mut self, who: Who) -> usize {
        let leader = self
            .watch()
            .leader()
            .expect("a settled cluster has a leader");
        let member = match who {
            Who::Leader => leader,
            Who::Follower => (leader + 1) % 3,
        };
        self.touched = Some(member);
        let term = Standing::read(&self.members[leader].dir).map(|s| s.term);
        self.say(format!(
            "member {leader} led in term {}; the fault was made in member {member}, {}",
            term.unwrap_or(-1),
            match who {
                Who::Leader => "the leader",
                Who::Follower => "a follower",
            }
        ));
        member
    }

    /// Waits until the other two have a leader and commit without the member.
    pub fn others_commit(&mut self, without: usize) {
        self.wait("the others have a leader", |cluster| {
            cluster
                .watch()
                .leader()
                .is_some_and(|leader| leader != without)
        });
        self.commits("without the member");
    }

    /// Says how long the cluster had no leader and gave no answer since `fault`. No bound
    /// is asserted: `spec/cluster.md` states none yet (work item 364). Past
    /// [`LONG_WITHOUT`] the test's directory is kept, to be read.
    pub fn say_how_long(&mut self, fault: Instant) {
        let leaderless = self.watch().longest_without(fault);
        let silent = self.session().state(|s| s.longest_silence(fault));
        self.say(format!(
            "no leader for {} ms, no answer to the client for {} ms",
            leaderless.as_millis(),
            silent.as_millis()
        ));
        self.kept |= leaderless > LONG_WITHOUT;
    }

    pub fn kill(&mut self, id: usize) {
        self.down[id] = true;
        if let Some(mut process) = self.members[id].process.take() {
            process.kill();
        }
        self.watch().count(id, false);
    }

    pub fn start_again(&mut self, id: usize) {
        self.run(id);
        self.down[id] = false;
        self.stopping = None;
        // Its counters are the killed process's until the new driver has made its own.
        let started = Instant::now();
        let dir = self.members[id].dir.join("counters");
        let old = std::fs::metadata(&dir).and_then(|m| m.modified()).ok();
        self.wait("the member's driver made its directory again", |_| {
            started.elapsed() > Duration::from_secs(1)
                || std::fs::metadata(&dir).and_then(|m| m.modified()).ok() != old
        });
        self.watch().count(id, true);
    }

    /// The id of the member's process, while it has one.
    pub fn process(&self, id: usize) -> Option<u32> {
        self.members[id].process.as_ref().map(Process::id)
    }

    /// Says whether the member is still the process it was before the fault. One that is
    /// says by its counters whether it stayed on its image of the log or joined it again.
    pub fn say_whether_it_lived(&mut self, id: usize, before: Option<u32>) {
        let counters = watch::counters(&self.members[id].dir);
        let cluster: Vec<&str> = counters
            .split("; ")
            .filter(|counter| counter.starts_with("cluster."))
            .collect();
        let what = if self.process(id) == before {
            "LIVED ON"
        } else {
            "ENDED, and runs again as a new process"
        };
        self.say(format!(
            "member {id} {what}; its counters: {}",
            cluster.join("; ")
        ));
    }

    pub fn hold(&mut self, id: usize) {
        if let Some(process) = &self.members[id].process {
            process.signal("STOP");
        }
        self.watch().count(id, false);
    }

    pub fn let_go(&mut self, id: usize) {
        if let Some(process) = &self.members[id].process {
            process.signal("CONT");
        }
        self.watch().count(id, true);
    }

    fn relay(&self) -> &Relay {
        self.relay.as_ref().expect("the test asked for a relay")
    }

    pub fn cut(&mut self, id: usize) {
        self.relay().cut(i32::try_from(id).expect("a member id"));
        self.watch().count(id, false);
    }

    pub fn mend(&mut self, id: usize) {
        let lost = self.relay().totals().cut;
        assert!(
            lost > 0,
            "{}: the relay lost no datagram, so member {id} was not cut off",
            self.name
        );
        self.say(format!(
            "{lost} datagrams to member {id} and from it were lost"
        ));
        self.relay().mend(i32::try_from(id).expect("a member id"));
        self.watch().count(id, true);
    }

    /// Fills the member's log directory's filesystem.
    pub fn fill(&mut self, id: usize) {
        let filled = self.rooms[id].fill();
        self.say(format!(
            "{} KiB filled member {id}'s log directory",
            filled / 1024
        ));
    }

    /// Waits until the member's recorder has failed a write, or the member has ended for
    /// it, which it may from here on, and leaves it so for `time`. Says what came of it.
    pub fn without_room(&mut self, id: usize, time: Duration) {
        self.down[id] = true;
        self.wait("the member failed to write its log", |cluster| {
            cluster.members[id].process.is_none()
                || watch::counters(&cluster.members[id].dir).contains("recording.write_failed")
        });
        let since = Instant::now();
        self.go_on(time);
        self.say_of(id, since, "with no room");
    }

    /// Says what became of the member, and of the cluster, since `since`.
    pub fn say_of(&mut self, id: usize, since: Instant, when: &str) {
        let answered = self.session().state(|s| s.answered_since(since));
        let standing = Standing::read(&self.members[id].dir);
        let runs = self.members[id].process.is_some();
        self.say(format!(
            "{when}, for {} s: {answered} numbers offered and answered; member {id} {}, {}",
            since.elapsed().as_secs(),
            if runs { "ran on" } else { "had ended" },
            match standing {
                Some(s) => format!(
                    "leads {}, follows {}, append position {}, commit position {}",
                    s.leads(),
                    s.follows(),
                    s.append,
                    s.commit
                ),
                None => "with no counters".to_owned(),
            }
        ));
    }

    /// Stops the member as an operator does, with `SIGTERM`, when it has not ended.
    pub fn stop(&mut self, id: usize) {
        self.down[id] = true;
        // One that has ended by itself is found before, and its end is not the signal's.
        self.tend();
        self.stopping = Some(id);
        if let Some(process) = &self.members[id].process {
            process.signal("TERM");
        }
        self.wait("the member stopped", |cluster| {
            cluster.members[id].process.is_none()
        });
        self.watch().count(id, false);
    }

    pub fn free(&mut self, id: usize) {
        self.rooms[id].free();
    }

    /// Lets the member `id`, the one the fault is made in, end by itself from here on and
    /// be started again. Another member that ends by itself still fails the test.
    pub fn starts_again(&mut self, id: usize) {
        self.starts_again = Some(id);
    }

    /// Sets the clock of the member's host `seconds` from this one's, and fails unless a
    /// process given that clock read the step, and the member's process and its
    /// service's both read that clock: a library that did not load into them leaves
    /// them on the host's clock with no error (`faults/clock.rs`).
    pub fn set_clock(&mut self, id: usize, seconds: i64) {
        let read = self.clocks[id].set(seconds);
        let member = &self.members[id];
        let cavalry = PathBuf::from(env!("CARGO_BIN_EXE_cavalry"));
        let processes = [
            ("process", member.process.as_ref().map(Process::id), cavalry),
            (
                "service",
                member.service.as_ref().map(Service::id),
                clock::this_program(),
            ),
        ];
        for (what, process, program) in processes {
            let process =
                process.unwrap_or_else(|| panic!("{}: member {id} has no {what}", self.name));
            assert!(
                self.clocks[id].loaded_by(process, &program),
                "{}: member {id}'s {what}, {process}, runs on the host's clock: the \
                 clock-step library did not load into it",
                self.name
            );
        }
        self.say(format!(
            "member {id}'s clock was set {seconds} s from the host's: a process given it \
             read {read} ms from the host's"
        ));
    }

    /// Stops the client's numbers, waits until every service has read the last, and
    /// holds every service's every life to one log: each entry once, in order, the same
    /// beside every member, with every number that was answered in it.
    pub fn nothing_is_lost(mut self) -> Vec<String> {
        self.session().quiet();
        let last = self
            .session()
            .state(|s| s.last())
            .expect("numbers were offered");
        self.wait("the last number was answered", |cluster| {
            cluster
                .session()
                .state(|s| s.answered.last().is_some_and(|(n, _)| *n == last))
        });
        self.wait("every service read the last number", |cluster| {
            cluster
                .members
                .iter()
                .all(|m| m.service.as_ref().is_some_and(|s| s.has_read(last)))
        });
        let (offered, answered, mut wrong, notes) = self.session().state(|s| {
            let answered: Vec<u32> = s.answered.iter().map(|(n, _)| *n).collect();
            (s.offered.len(), answered, s.wrong.clone(), s.notes.clone())
        });
        let lives: Vec<Vec<Vec<Read>>> = self
            .members
            .iter()
            .filter_map(|member| member.service.as_ref())
            .map(|service| {
                service.lives(|lives| lives.iter().map(|life| life.reads.clone()).collect())
            })
            .collect();
        // For whoever reads a directory that is kept: the members' logs are in it too.
        let list: String = answered.iter().map(|n| format!("{n}\n")).collect();
        std::fs::write(self.dir.join("answered.txt"), list).expect("the answered numbers");
        let log = held_to_one_log(&lives, &answered, &mut wrong);
        for note in notes {
            self.say(note);
        }
        for (member, lives) in lives.iter().enumerate() {
            if lives.len() > 1 {
                // A service ends where its member's driver did, or gave it up. Beside a
                // member that the fault did not touch neither has a reason.
                if self.touched != Some(member) {
                    wrong.push(format!(
                        "the service beside member {member}, which the fault did not touch, \
                         ended and started again"
                    ));
                }
                let read: Vec<usize> = lives.iter().map(Vec::len).collect();
                self.say(format!(
                    "the service beside member {member} read the log {} times from its \
                     start: {read:?} entries",
                    lives.len()
                ));
            }
        }
        let numbers = log
            .iter()
            .filter(|read| matches!(read.what, What::Number(_)))
            .count();
        let terms = log
            .iter()
            .filter(|read| matches!(read.what, What::Term(_)))
            .count();
        self.say(format!(
            "{offered} numbers offered, {} answered, {numbers} in the log, in {terms} terms; \
             every service read the same {} entries",
            answered.len(),
            log.len()
        ));
        assert!(
            wrong.is_empty(),
            "{}: AN ENTRY WAS LOST, REPEATED OR OUT OF ORDER, or a service ended that had no \
             reason to (invariants 1 and 3): {} findings, the first of them:\n{}",
            self.name,
            wrong.len(),
            wrong[..wrong.len().min(20)].join("\n")
        );
        self.say(format!("{} MiB of the disk at the most", self.held.0 >> 10));
        if self.kept {
            let report = self.dir.join("report.txt");
            std::fs::write(&report, self.report()).expect("the report of a test that is kept");
            self.say(format!(
                "more than {} s without a leader: the members' counters and logs are kept, \
                 and {} says what the counters were",
                LONG_WITHOUT.as_secs(),
                report.display()
            ));
        }
        std::mem::take(&mut self.said)
    }

    /// Every member's counters and what it wrote.
    fn report(&self) -> String {
        let mut report = vec![format!("{}: what the test had to say:", self.name)];
        report.extend(self.said.iter().map(|line| format!("  {line}")));
        if let Some(session) = &self.session {
            session.state(|s| {
                report.push(format!(
                    "the client offered {} numbers, the last answered {:?}",
                    s.offered.len(),
                    s.answered.last().map(|(n, _)| n)
                ));
                report.extend(
                    s.notes
                        .iter()
                        .chain(&s.wrong)
                        .map(|line| format!("  {line}")),
                );
            });
        }
        for (id, member) in self.members.iter().enumerate() {
            report.push(format!(
                "member {id}: {:?}, process {:?}, down {}",
                Standing::read(&member.dir),
                member.process.as_ref().map(Process::id),
                self.down[id]
            ));
            report.push(format!("  its counters: {}", watch::counters(&member.dir)));
            if let Some(service) = &member.service {
                service.lives(|lives| {
                    for life in lives {
                        report.push(format!(
                            "  its service read {} entries, the last {:?}; {}",
                            life.reads.len(),
                            life.reads.last(),
                            life.ended.as_deref().unwrap_or("it reads on")
                        ));
                    }
                });
            }
            report.push("  its standard error:".to_owned());
            let said = std::fs::read_to_string(&member.stderr).unwrap_or_default();
            report.extend(said.lines().map(|line| format!("    {line}")));
        }
        report.push(format!("kept, to be read: {}", self.dir.display()));
        report.join("\n")
    }
}

impl Drop for Cluster {
    /// Prints the report of a test that failed, ends every process, and removes the
    /// test's directory, or keeps it without its log buffers: for the failure, or for a
    /// long time without a leader.
    fn drop(&mut self) {
        let failed = std::thread::panicking();
        if failed {
            eprintln!("{}", self.report());
        }
        for member in &mut self.members {
            member.process = None;
            member.service = None;
        }
        self.session = None;
        self.watch = None;
        // A room is a mount in the directory, and goes first.
        self.rooms.clear();
        // Nothing is deleted through a mount that would not go.
        if !room::left(&self.dir).is_empty() {
            return;
        }
        if failed || self.kept {
            disk::keep(&self.dir);
        } else {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

/// Makes a directory for one test, which nobody else can write to and which was not
/// there before: a filesystem may be mounted in it as root. Its path has no link in it,
/// so that it is one place inside a mount namespace and outside.
fn own_directory(name: &str) -> PathBuf {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    let dir = std::env::temp_dir()
        .canonicalize()
        .expect("the host's directory for temporary files")
        .join(format!(
            "cavalry-faults-{}-{}-{name}",
            std::process::id(),
            now.as_millis()
        ));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .expect("a new directory for the test");
    dir
}

/// The members string of three members on the loopback `ports`, five for each.
fn members_string(ports: &[u16]) -> String {
    ports
        .chunks(5)
        .enumerate()
        .map(|(id, ports)| {
            let endpoints: Vec<String> = ports.iter().map(|p| format!("127.0.0.1:{p}")).collect();
            format!("{id},{}", endpoints.join(","))
        })
        .collect::<Vec<_>>()
        .join("|")
}

/// The length in the log of most entries of these tests: a 32-byte frame header, and a
/// message's 32-byte session header and its 8 bytes, a new leadership term event's 64, or
/// a session close event's 36, aligned to 32.
const FRAME: i64 = 96;

/// The length of a session's opening: the frame header, 48 bytes of the event, and the
/// client's channel with its length, 40 bytes at the most, aligned to 32
/// (`spec/cluster.md`, "Session open event, template 21"). The channel is
/// `cavalry:udp?endpoint=127.0.0.1:` and a port, which has four digits or five here.
const OPENING: i64 = 128;

/// Holds the services' lives, one list for each member, to one log and returns it: the
/// longest. Each life is the start of it, entry for entry, position, term and time
/// included; it holds each number once, in the order they were offered, and nothing no
/// test sent; an entry of a known length is followed by the next with no gap; and every
/// number `answered` is in it. What does not hold is added to `wrong`.
pub fn held_to_one_log(
    lives: &[Vec<Vec<Read>>],
    answered: &[u32],
    wrong: &mut Vec<String>,
) -> Vec<Read> {
    let log = lives
        .iter()
        .flatten()
        .max_by_key(|life| life.len())
        .cloned()
        .unwrap_or_default();
    for (member, lives) in lives.iter().enumerate() {
        for (life, reads) in lives.iter().enumerate() {
            if let Some(at) = (0..reads.len()).find(|&at| reads[at] != log[at]) {
                wrong.push(format!(
                    "the service beside member {member}, in its life {life}, read {:?} as \
                     entry {at}, where another read {:?}",
                    reads[at], log[at]
                ));
            }
        }
        // The last life reads on to the end.
        let read = lives.last().map_or(0, Vec::len);
        if read != log.len() {
            wrong.push(format!(
                "the service beside member {member} read {read} entries of {}",
                log.len()
            ));
        }
    }
    if log.first().is_some_and(|first| first.position != 0) {
        wrong.push(format!("the log begins with {:?}", log[0]));
    }
    for (at, pair) in log.windows(2).enumerate() {
        if !follows(&pair[0], &pair[1], log.get(at + 2)) {
            wrong.push(format!("{:?} is followed by {:?}", pair[0], pair[1]));
        }
    }
    let mut numbers = Vec::new();
    for read in &log {
        match read.what {
            What::Number(n) => {
                if numbers.last().is_some_and(|last| *last >= n) {
                    wrong.push(format!(
                        "{read:?} came after the number {:?}",
                        numbers.last()
                    ));
                }
                numbers.push(n);
            }
            What::Unknown => wrong.push(format!("no test sent {read:?}")),
            _ => {}
        }
    }
    numbers.sort_unstable();
    for number in answered {
        if numbers.binary_search(&i64::from(*number)).is_err() {
            wrong.push(format!("{number} was answered and is not in the log"));
        }
    }
    log
}

/// The length of a term of the log, and of its longest frame.
const TERM_LENGTH: i64 = 16 << 20;
const LONGEST_FRAME: i64 = 1408;

/// How much of the log an entry takes, for one whose length is known here.
fn frame(read: &Read) -> Option<i64> {
    match read.what {
        // Two headers of 32 bytes, the message, and up to a multiple of 32.
        What::Number(_) | What::Unknown => Some((64 + read.length + 31) / 32 * 32),
        What::Term(_) | What::Close(_) => Some(FRAME),
        What::Open(_) => Some(OPENING),
        // A snapshot's mark or a timer's, which no test of this program has.
        What::Other => None,
    }
}

/// Whether nothing is missing between two entries, by their positions. Padding stands
/// between them only at the end of a term, where the second did not fit any more
/// (`spec/log-buffer.md`, "Claim, commit and abort", step 3): the second begins the next
/// term, and what was left is shorter than it. `after` is the entry that follows both.
///
/// An entry gone from the end of a term is not found here when it and the padding together
/// are shorter than the one after: a number that was answered is found by its absence.
fn follows(first: &Read, second: &Read, after: Option<&Read>) -> bool {
    let gap = second.position - first.position;
    let Some(length) = frame(first) else {
        return gap >= FRAME;
    };
    let left = gap - length;
    let needed = frame(second)
        .or_else(|| after.map(|after| after.position - second.position))
        .unwrap_or(LONGEST_FRAME);
    left == 0 || (second.position % TERM_LENGTH == 0 && left > 0 && left < needed)
}

/// Shows that [`held_to_one_log`] finds what these tests are for, on logs made up here: a
/// check that found nothing in any log would pass every test of this program.
pub fn the_check_finds_a_loss() {
    let entry = |at: i64, what| Read {
        position: at * FRAME,
        term: 0,
        timestamp: at,
        length: if matches!(what, What::Number(_)) {
            8
        } else {
            0
        },
        what,
    };
    let whole: Vec<Read> = std::iter::once(entry(0, What::Term(1)))
        .chain((1..=5).map(|at| entry(at, What::Number(at - 1))))
        .collect();
    let found = |lives: &[Vec<Vec<Read>>]| {
        let mut wrong = Vec::new();
        held_to_one_log(lives, &[0, 1, 2, 3, 4], &mut wrong);
        wrong.len()
    };
    let beside = |other: &Vec<Read>| {
        [
            vec![whole.clone()],
            vec![other.clone()],
            vec![whole.clone()],
        ]
    };
    assert_eq!(found(&beside(&whole)), 0, "a whole log");
    // A life that ended early, before one that read it all.
    let lives = [
        vec![whole[..2].to_vec(), whole.clone()],
        vec![whole.clone()],
    ];
    assert_eq!(found(&lives), 0, "a service that started again");

    let mut lost = whole.clone();
    lost.remove(3);
    assert!(
        found(&beside(&lost)) > 0,
        "one service passed an entry over"
    );
    assert!(
        found(&[vec![lost.clone()], vec![lost]]) > 0,
        "every service did"
    );
    let short = whole[..5].to_vec();
    assert!(found(&beside(&short)) > 0, "one service stopped short");
    assert!(
        found(&[vec![short.clone()], vec![short]]) > 0,
        "the last entry is gone"
    );
    // A session's opening is longer than a message, and no entry is gone behind it unseen.
    let opened = |gone: i64| {
        let mut log = vec![entry(0, What::Term(1)), entry(1, What::Open(0))];
        log.extend((gone..5).map(|n| {
            let mut read = entry(n, What::Number(n));
            read.position = FRAME + OPENING + n * FRAME;
            read
        }));
        let mut wrong = Vec::new();
        held_to_one_log(&[vec![log]], &[], &mut wrong);
        wrong.len()
    };
    assert_eq!(opened(0), 0, "a session's opening");
    assert_eq!(opened(1), 1, "the entry after a session's opening is gone");
    let mut twice = whole.clone();
    twice.push(entry(6, What::Number(4)));
    assert!(
        found(&[vec![twice.clone()], vec![twice]]) > 0,
        "an entry is there twice"
    );
    let mut turned = whole.clone();
    (turned[2].what, turned[3].what) = (turned[3].what, turned[2].what);
    assert!(
        found(&[vec![turned.clone()], vec![turned]]) > 0,
        "two entries changed places"
    );
    padding_passes_at_the_end_of_a_term_alone();
    let mut other = whole.clone();
    other[4].timestamp += 1;
    assert!(found(&beside(&other)) > 0, "one member's entry is another");
}

/// The part of [`the_check_finds_a_loss`] about the end of a term: messages that fill one
/// frame each up to where the next does not fit, the padding, and the next term.
fn padding_passes_at_the_end_of_a_term_alone() {
    let log = |last: i64, next_length: i64| {
        let begins = (0..=last).map(|n| n * LONGEST_FRAME);
        let mut log: Vec<Read> = begins
            .chain([TERM_LENGTH])
            .zip(0..)
            .map(|(position, n)| Read {
                position,
                term: 0,
                timestamp: n,
                length: LONGEST_FRAME - 64,
                what: What::Number(n),
            })
            .collect();
        log.last_mut().expect("an entry").length = next_length;
        log
    };
    let found = |log: Vec<Read>| {
        let mut wrong = Vec::new();
        held_to_one_log(&[vec![log]], &[], &mut wrong);
        wrong.len()
    };
    // A term holds 11,915 such messages, and 896 bytes are left.
    let last = TERM_LENGTH / LONGEST_FRAME - 1;
    assert_eq!(TERM_LENGTH - (last + 1) * LONGEST_FRAME, 896);
    let long = LONGEST_FRAME - 64;
    assert_eq!(found(log(last, long)), 0, "padding at the end of a term");
    assert_eq!(found(log(last - 1, long)), 1, "its last entry is gone");
    assert_eq!(found(log(last, 8)), 1, "the next one had fitted");
    let mut elsewhere = log(last, long);
    elsewhere.last_mut().expect("an entry").position += 32;
    assert_eq!(
        found(elsewhere),
        1,
        "the same padding, not at the end of a term"
    );
    let mut short = log(last, long);
    short[7].length = 8;
    assert_eq!(found(short), 1, "a short message with a gap after it");
}
