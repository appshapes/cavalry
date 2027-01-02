//! The members that an earlier run left on a Mac when it and its keeper were killed at one
//! moment: the next run ends them. On Linux the kernel has ended them
//! (`process::ends_with_its_parent`).
//!
//! They are processes that this run did not start, on a computer that its user and other
//! programs work on, so each has to be known for what it is. All of these hold, or it is
//! left alone:
//!
//! - It is this user's, and its parent is the system's first process: a member whose
//!   program ended has no other. One that a person started has the person's shell, for as
//!   long as that runs. So one that a person started by hand, in the background of a shell
//!   that has ended and on a member's directory of a test that was kept, meets all of
//!   these and is ended too.
//! - It is `cavalry run`, and its `--dir` is a member's directory in a test's directory,
//!   right in the host's directory for temporary files. The path is taken as a whole, and
//!   is the same with every link in it resolved.
//! - The program that made the test's directory has ended. Its process id is in the
//!   directory's name ([`whose`]), and the system is asked for it ([`runs`]). A name with
//!   no id in it is no test's. An id that a process has, or that the system does not
//!   answer for, is taken for a program that runs.
//! - It began when it did as it was found: that is asked again right before each signal,
//!   since the id may be another's by then.
//!
//! It gets `SIGTERM` first and `SIGKILL` after [`GENTLY`], which ends one that is held too.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use super::disk::whose;
use super::process::{began, output, runs};

/// For how long the members may end by themselves, and then at all.
const GENTLY: Duration = Duration::from_secs(10);
const AT_ALL: Duration = Duration::from_secs(5);

/// The members in `said` that an earlier run left, each with its directory: what `ps`
/// prints of each process, its id, its parent's and its command. `runs` tells whether the
/// program with an id still runs.
fn left_in(said: &str, temporary: &Path, runs: impl Fn(u32) -> bool) -> Vec<(u32, PathBuf)> {
    said.lines()
        .filter_map(|line| {
            let (id, rest) = line.trim_start().split_once(' ')?;
            let (parent, command) = rest.trim_start().split_once(' ')?;
            let (program, arguments) = command.split_once(" run --dir ")?;
            let (dir, _) = arguments.split_once(" --log-dir ")?;
            let dir = Path::new(dir);
            let member = dir.file_name()?.to_str()?.strip_prefix("member-")?;
            let test = dir
                .parent()
                .filter(|test| test.parent() == Some(temporary))?;
            let (made_by, _) = whose(test.file_name()?.to_str()?)?;
            let ours = parent == "1"
                && Path::new(program.trim_start()).file_name()? == "cavalry"
                && member.parse::<u32>().is_ok()
                && !runs(made_by);
            ours.then_some((id.parse().ok()?, dir.to_owned()))
        })
        .collect()
}

/// Whether a path is there and leads nowhere else, by a link or otherwise.
fn is_itself(dir: &Path) -> bool {
    dir.canonicalize().is_ok_and(|real| real == dir)
}

/// A member that was found, and when it began.
struct Found {
    id: u32,
    dir: PathBuf,
    began: String,
}

impl Found {
    /// Whether the process with the id is known to be the one that was found, which alone
    /// is signalled: not when the system does not say when it began.
    fn is_there(&self) -> bool {
        runs(self.id) && began(&self.id.to_string()).as_ref() == Some(&self.began)
    }

    /// Whether it is known to have ended: nobody has the id, or another process does.
    fn has_ended(&self) -> bool {
        !runs(self.id) || began(&self.id.to_string()).is_some_and(|other| other != self.began)
    }
}

/// Ends each member that an earlier run left on this Mac, and returns what it ended. One
/// that does not end is an error with its name.
pub fn end_members() -> Result<Vec<String>, String> {
    if !cfg!(target_os = "macos") {
        return Ok(Vec::new());
    }
    let temporary = std::env::temp_dir()
        .canonicalize()
        .map_err(|error| format!("the directory for temporary files: {error}"))?;
    // This user's processes alone, and each line whole.
    let list = || output(Command::new("ps").args(["-xwwo", "pid=,ppid=,command="]));
    let mut found: Vec<Found> = left_in(&list()?, &temporary, runs)
        .into_iter()
        .filter(|(_, dir)| is_itself(dir))
        .filter_map(|(id, dir)| {
            let began = began(&id.to_string())?;
            Some(Found { id, dir, began })
        })
        .collect();
    // Read again after the times: each time is the listed process's own.
    let listed = left_in(&list()?, &temporary, runs);
    found.retain(|it| {
        listed
            .iter()
            .any(|(id, dir)| *id == it.id && *dir == it.dir)
    });
    let ended = found
        .iter()
        .map(|it| format!("process {}, the member on {}", it.id, it.dir.display()))
        .collect();
    for (signal, bound) in [("-TERM", GENTLY), ("-KILL", AT_ALL)] {
        for member in found.iter().filter(|member| member.is_there()) {
            // It may end in this moment, and the signal then finds nobody.
            let _ = output(Command::new("kill").args([signal, &member.id.to_string()]));
        }
        let deadline = Instant::now() + bound;
        while !found.is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
            found.retain(|member| !member.has_ended());
        }
    }
    match found.first() {
        None => Ok(ended),
        Some(member) => Err(format!(
            "an earlier run's member does not end: process {} on {}",
            member.id,
            member.dir.display()
        )),
    }
}

/// Shows, before any test, that an earlier run's members are found in a list as `ps`
/// prints it, and that nobody else's process is.
pub fn the_list_is_read() {
    // On a busy host the list is longer than a pipe holds.
    let long = output(Command::new("head").args(["-c", "200000", "/dev/zero"]));
    assert_eq!(long.map(|said| said.len()), Ok(200_000), "a long answer");

    // Program 7 has ended and program 8 runs.
    let member = |line: &str| {
        left_in(line, Path::new("/t/T"), |program| program == 8)
            .first()
            .map(|(id, _)| *id)
    };
    let ours = "   21     1 /a b/cavalry run --dir /t/T/cavalry-faults-7-1-x/member-0 --log-dir /l";
    assert_eq!(member(ours), Some(21), "an ended run's member");
    for (what, is, would_be) in [
        ("its parent lives", "     1 /a", "   300 /a"),
        ("its run goes on", "faults-7", "faults-8"),
        ("another program", "/cavalry run", "/other run"),
        ("another command", " run ", " doctor "),
        ("another's directory", "/t/T/", "/t/U/"),
        ("a directory deeper", "/t/T/", "/t/T/mine/"),
        (
            "no test's name",
            "cavalry-faults-7-1-x",
            "my-cavalry-faults-7-1-x",
        ),
        ("no id in it", "cavalry-faults-7-1-x", "cavalry-faults-x"),
        ("no member's", "member-0", "data"),
        ("no member's number", "member-0", "member-0-log"),
        ("a way out of it", "x/member-0", "x/../../U/member-0"),
    ] {
        assert!(ours.contains(is), "{what}: the line has `{is}`");
        assert_eq!(member(&ours.replace(is, would_be)), None, "{what}");
    }
    assert!(is_itself(Path::new("/dev")) && !is_itself(Path::new("/dev/../dev")));

    // This program, as if it were found: once as it is, once begun at another time.
    let (id, dir) = (std::process::id(), PathBuf::new());
    let began = began(&id.to_string()).expect("when this program began");
    let mut found = Found { id, dir, began };
    assert!(found.is_there() && !found.has_ended(), "it runs");
    found.began.push('?');
    assert!(!found.is_there() && found.has_ended(), "another has its id");
}
