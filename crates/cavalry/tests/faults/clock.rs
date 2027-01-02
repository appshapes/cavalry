//! The clock of one member's host, stepped: `clock-step.c`, built once by the C
//! compiler that Rust links with, and one file for each member that says by how much.
//!
//! A library that does not load is no error: `ld.so` and dyld run the program on the
//! host's clock, from a `TMPDIR` mounted `noexec` for one. So a clock is shown to work
//! where the test reads it. Each process that loads the library writes its id and its
//! program's name to a file of its member's ([`Clock::loaded_by`]), and each step is read
//! back by a probe, this program again, given the clock ([`probe`]): a step that no
//! process given the clock reads fails the test, and a host on which the probe cannot
//! load the library does not make the test.

use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{SystemTime, UNIX_EPOCH};

use super::process::output;

const SOURCE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/faults/clock-step.c");

/// Set for the probe's process: see [`probe`].
pub const PROBE: &str = "CAVALRY_CLUSTER_FAULTS_CLOCK";

/// The file that each process that loaded the library writes its id and its program to.
const LOADED: &str = "CAVALRY_TEST_CLOCK_LOADED";

/// How far a probe's reading may be from the step: the probe reads its clock between
/// this program's two readings, and the slack covers the rounding.
const SLACK_MS: i64 = 1000;

/// The clock that one member's process and the service beside it read.
pub struct Clock {
    library: PathBuf,
    step: PathBuf,
    loaded: PathBuf,
}

impl Clock {
    /// Builds the library into `dir`, for the clocks of `members` members, each with no
    /// step yet; or says why a process on this host does not load it.
    pub fn build(dir: &Path, members: usize) -> Result<Vec<Self>, String> {
        let library = dir.join("clock-step.so");
        let mut compile = Command::new("cc");
        compile
            .arg(if cfg!(target_os = "macos") {
                "-dynamiclib"
            } else {
                "-shared"
            })
            .args(["-fPIC", "-O2", "-Wall", "-Wextra", "-Werror", "-o"])
            .arg(&library)
            .arg(SOURCE)
            .arg("-ldl");
        output(&mut compile).expect("cc builds the clock-step library");
        let clocks: Vec<Self> = (0..members)
            .map(|member| {
                let step = dir.join(format!("clock-step-{member}"));
                std::fs::write(&step, 0i64.to_ne_bytes()).expect("the clock's step is written");
                Self {
                    library: library.clone(),
                    step,
                    loaded: dir.join(format!("clock-loaded-{member}")),
                }
            })
            .collect();
        for clock in &clocks {
            clock
                .probe()
                .map_err(|why| format!("a process does not load the clock-step library: {why}"))?;
        }
        Ok(clocks)
    }

    /// Has `command`'s process read this clock.
    pub fn give(&self, command: &mut Command) {
        let preload = if cfg!(target_os = "macos") {
            "DYLD_INSERT_LIBRARIES"
        } else {
            "LD_PRELOAD"
        };
        command
            .env(preload, &self.library)
            .env("CAVALRY_TEST_CLOCK_STEP", &self.step)
            .env(LOADED, &self.loaded);
    }

    /// Sets the clock `seconds` from the host's, ahead of it or behind, and returns the
    /// step in milliseconds that a process given the clock then read. Fails where it
    /// read none, or another.
    pub fn set(&self, seconds: i64) -> i64 {
        std::fs::OpenOptions::new()
            .write(true)
            .open(&self.step)
            .and_then(|file| file.write_all_at(&seconds.to_ne_bytes(), 0))
            .expect("the clock's step is written");
        let before = now_ms();
        let read = self
            .probe()
            .unwrap_or_else(|why| panic!("no process given the clock read it: {why}"));
        let after = now_ms();
        let step = seconds * 1000;
        let measured = read - (before + after) / 2;
        assert!(
            (before + step - SLACK_MS..=after + step + SLACK_MS).contains(&read),
            "the clock was set {seconds} s from the host's, and a process given it read \
             {measured} ms from it"
        );
        measured
    }

    /// Whether the process `id` loaded the library as the program at `program`, and so
    /// reads this clock. On Linux a member's process was `setpriv` first, with the same id
    /// ([`super::process::ends_with_its_parent`]), and that one's loading shows nothing of
    /// the member's.
    pub fn loaded_by(&self, id: u32, program: &Path) -> bool {
        lists(&self.loaded, id, program)
    }

    /// The wall clock, in milliseconds since 1970, that a probe given this clock read.
    fn probe(&self) -> Result<i64, String> {
        self.probe_by(Command::new(this_program()))
    }

    /// What a probe that `command` runs read.
    fn probe_by(&self, mut command: Command) -> Result<i64, String> {
        command.env(PROBE, "1");
        self.give(&mut command);
        let said = output(&mut command)?;
        said.parse()
            .map_err(|_| format!("the probe printed `{said}`"))
    }
}

/// Shows that the clock's check finds what it is for, in a directory of its own: a step
/// that a process given the clock read, a library that did not load, which the loader
/// takes for no error, and on Linux one that loaded into another program, which then
/// became the one that is asked about. A check that took every clock for stepped would
/// pass both clock tests with no fault made. On a host where no process loads the library,
/// only the libraries that did not load are shown, and the clock tests say that they were
/// not made. Returns what it showed.
pub fn the_check_finds_a_clock_not_stepped() -> String {
    let dir = super::own_directory("clock-check");
    let clocks = Clock::build(&dir, 1);
    let not_loaded = Clock {
        library: dir.join("not-built.so"),
        step: dir.join("clock-step-0"),
        loaded: dir.join("clock-loaded-by-none"),
    };
    let read = not_loaded.probe();
    assert!(
        read.is_err(),
        "a probe given a library that is not there read {read:?}: the clock's check finds \
         nothing"
    );
    if let Ok(clocks) = &clocks
        && cfg!(target_os = "linux")
    {
        // `env` loads the library and becomes the probe, which does not: one process id.
        let mut command = Command::new("env");
        command.args(["-u", "LD_PRELOAD"]).arg(this_program());
        let read = clocks[0].probe_by(command);
        let loaded = std::fs::read_to_string(&clocks[0].loaded).unwrap_or_default();
        // The probes before it were this program. `env` may have another name of its own.
        let ours = this_program();
        let ours = ours
            .file_name()
            .expect("a program's name")
            .to_string_lossy();
        let by_another = |line: &str| line.split_once(' ').is_some_and(|(_, it)| it != ours);
        assert!(
            read.is_err() && loaded.lines().any(by_another),
            "a probe that did not load the library, started by a program that did, read \
             {read:?}; the library loaded into {loaded:?}"
        );
    }
    let shown = match clocks {
        Ok(clocks) => {
            let steps = [3600, -3600, 0];
            let read: Vec<i64> = steps
                .iter()
                .map(|&seconds| clocks[0].set(seconds))
                .collect();
            format!("steps of {steps:?} s were read as {read:?} ms")
        }
        Err(why) => format!("no step was read, so the clock tests are not made here: {why}"),
    };
    let _ = std::fs::remove_dir_all(&dir);
    format!("the clock's check: a library that did not load was found; {shown}")
}

/// The probe's process: prints the wall clock it reads, in milliseconds since 1970, once
/// the clock-step library has said that it loaded into this process; or says that it did
/// not, beside what the loader said, and fails.
pub fn probe() -> ExitCode {
    let loaded = std::env::var_os(LOADED)
        .is_some_and(|path| lists(Path::new(&path), std::process::id(), &this_program()));
    if !loaded {
        eprintln!("the library did not load into the probe, which reads the host's clock");
        return ExitCode::FAILURE;
    }
    println!("{}", now_ms());
    ExitCode::SUCCESS
}

/// Whether the file `path` of the processes that loaded the library lists the process
/// `id` with the program at `program`.
fn lists(path: &Path, id: u32, program: &Path) -> bool {
    let name = program.file_name().expect("a program's name");
    let wanted = format!("{id} {}", name.to_string_lossy());
    std::fs::read_to_string(path).is_ok_and(|said| said.lines().any(|line| line == wanted))
}

/// The path of this program, which the services and the probe are too.
pub fn this_program() -> PathBuf {
    std::env::current_exe().expect("this program's path")
}

/// This process's wall clock, in milliseconds since 1970.
fn now_ms() -> i64 {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("a clock after 1970");
    i64::try_from(since.as_millis()).expect("a time in milliseconds")
}
