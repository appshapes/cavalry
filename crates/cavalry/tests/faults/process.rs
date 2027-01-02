//! The processes a test starts, and the keeper that ends them whatever becomes of the
//! test.
//!
//! A test that fails kills its processes as it unwinds. A test program that is itself
//! killed, or interrupted, unwinds nothing, and a member it had stopped with `SIGSTOP`
//! can never end itself. So the first child of the program is a keeper: this program
//! again, in a process group of its own and deaf to an interrupt, a hang-up and a
//! `SIGTERM`, so that what ends the program does not end it. It is told on its standard
//! input what to undo, a process to kill or a disk image to detach, and when it was
//! undone. Its input ends when the program does, however that comes, and it then undoes
//! what is left. A `SIGKILL` of the program and the keeper at one moment is the one end
//! that nobody tidies then. The next run ends the members it left on a Mac
//! (`faults/earlier.rs`) and detaches its disk images (`faults/image.rs`). No member
//! outlives it on Linux: the kernel kills each one, held or not, when the thread that
//! started it ends ([`ends_with_its_parent`]).
//!
//! No signal from here goes to a process that no run of this program started. The program
//! signals its own children, before it has reaped them, and on a Mac the members that an
//! earlier run left, each known for what it is (`faults/earlier.rs`). The keeper notes
//! when each process began as it is told of it, and kills none that began at another
//! time: by then the process may have ended, and its id may be another's.

use std::collections::BTreeMap;
use std::io::{BufRead, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Set for the keeper's process.
pub const KEEPER: &str = "CAVALRY_CLUSTER_FAULTS_KEEPER";

static KEPT: OnceLock<Mutex<Keeper>> = OnceLock::new();

/// One process is started at a time: on macOS a pipe is marked close-on-exec a moment
/// after it is made, and a child started in that moment would hold another's pipe open.
static STARTING: Mutex<()> = Mutex::new(());

/// The lock, whether or not a test panicked while it held it: every state these tests
/// guard is whole between two statements.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Keeper {
    child: Child,
    input: Option<ChildStdin>,
    next: u64,
}

/// Starts the keeper, before any other thread or process.
pub fn start_keeper() {
    let program = std::env::current_exe().expect("this program's path");
    // A signal that is ignored stays so in the program that `exec` runs.
    let mut child = Command::new("sh")
        .args(["-c", "trap '' HUP INT TERM; exec \"$0\""])
        .arg(program)
        .env(KEEPER, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .process_group(0)
        .spawn()
        .expect("the keeper starts");
    let input = child.stdin.take();
    let kept = KEPT.set(Mutex::new(Keeper {
        child,
        input,
        next: 0,
    }));
    assert!(kept.is_ok(), "one keeper");
}

/// Ends the keeper, which undoes whatever is left, and waits for it.
pub fn end_keeper() {
    let mut keeper = lock(KEPT.get().expect("the keeper"));
    drop(keeper.input.take());
    let _ = wait_within(&mut keeper.child, Duration::from_secs(60));
}

/// The keeper's own process: see the module's doc.
pub fn keep() {
    let mut left: BTreeMap<u64, Vec<String>> = BTreeMap::new();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let mut fields = line.split('\t').map(str::to_owned);
        let key = fields.next().and_then(|key| key.parse().ok());
        let command: Vec<String> = fields.collect();
        match key {
            Some(key) if command.is_empty() => {
                left.remove(&key);
            }
            Some(key) => {
                let command = match command.as_slice() {
                    [end, id] if end == END => {
                        vec![END.to_owned(), id.clone(), began(id).unwrap_or_default()]
                    }
                    _ => command,
                };
                left.insert(key, command);
            }
            None => eprintln!("cluster_faults: the keeper was told `{line}`"),
        }
    }
    // The last first: a member goes before the disk image it writes to.
    for mut command in left.into_values().rev() {
        if let [end, id, then] = command.as_slice()
            && end == END
        {
            if then.is_empty() || began(id).as_ref() != Some(then) {
                continue;
            }
            command = vec!["kill".to_owned(), "-KILL".to_owned(), id.clone()];
        }
        if let [detach, file] = command.as_slice()
            && detach == DETACH
        {
            if let Err(why) = super::image::detach(Path::new(file), None) {
                let _ = writeln!(std::io::stderr(), "cluster_faults: the keeper: {why}");
            }
            continue;
        }
        if let Some((program, arguments)) = command.split_first() {
            let _ = Command::new(program)
                .args(arguments)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

/// What the keeper is told of a process, with its id: to kill it.
const END: &str = "end";

/// What the keeper is told of a disk image, with its file: to detach it, as
/// [`super::image::detach`] does.
pub const DETACH: &str = "detach";

/// When the process `id` began, to the second, or `None` when there is none.
pub fn began(id: &str) -> Option<String> {
    let mut ps = Command::new("ps");
    ps.env("LC_ALL", "C").args(["-o", "lstart=", "-p", id]);
    output(&mut ps).ok().filter(|began| !began.is_empty())
}

/// The words that run `program` so that the kernel kills it, with `SIGKILL`, when the
/// thread that starts it ends, whatever ended that: `setpriv` asks for it and then
/// becomes the program, with its process id. Only Linux has this. A change of the
/// process's credentials clears it, so these words come after any that enter a user
/// namespace. A thread that ends before `setpriv` has asked is not noticed.
///
/// The thread matters, and not the process: a member started from a thread that ends
/// before the member's test does would be killed in the middle of it. Every member is
/// started, the first time and again, on the thread that `main` runs its test on, which
/// ends when no test is left, after `Cluster`'s drop has ended the test's members.
/// `Cluster` holds it: a member started on another thread fails the test.
pub fn ends_with_its_parent(program: &str) -> Vec<&str> {
    if cfg!(target_os = "linux") {
        vec!["setpriv", "--pdeathsig", "KILL", program]
    } else {
        vec![program]
    }
}

/// Shows, on Linux, that a process started so ends when its parent is killed, or says
/// what the host lacks. Without it a member could outlive a killed run, and hold its
/// ports and a processor on a host where nobody looks.
pub fn the_check_finds_no_orphan() -> Result<(), String> {
    if !cfg!(target_os = "linux") {
        return Ok(());
    }
    output(Command::new("setpriv").arg("--version"))?;
    let words = ends_with_its_parent("sleep").join(" ");
    let mut parent = Command::new("sh")
        .args(["-c", &format!("{words} 60 & echo $!; wait")])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|error| format!("sh did not start: {error}"))?;
    let mut said = String::new();
    let out = parent.stdout.take().expect("the parent's output");
    let _ = std::io::BufReader::new(out).read_line(&mut said);
    // Time for `setpriv` to have become the program.
    std::thread::sleep(Duration::from_millis(500));
    let orphan: Option<u32> = said.trim().parse().ok();
    let ran = orphan.is_some_and(runs);
    let _ = parent.kill();
    let _ = parent.wait();
    let orphan = orphan.filter(|_| ran).ok_or("setpriv started no process")?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while runs(orphan) {
        if Instant::now() >= deadline {
            return Err(format!(
                "process {orphan}, a sleep of 60 s, outlived its killed parent: \
                 `setpriv --pdeathsig KILL` does nothing here"
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

/// Whether a process has the id and has not ended: taken for one that does when it
/// cannot be told. One that has ended and waits for its parent to ask holds nothing.
pub fn runs(id: u32) -> bool {
    match ended(Command::new("ps").args(["-o", "stat=", "-p", &id.to_string()])) {
        // A `ps` that was itself killed has told nothing.
        Ok((status, state, _)) => {
            status.code().is_none() || !(state.is_empty() || state.starts_with('Z'))
        }
        Err(_) => true,
    }
}

/// Something the keeper undoes unless [`Undo::done`] says that it was.
pub struct Undo(u64);

impl Undo {
    /// Tells the keeper the command that undoes what is about to be done: undoing what
    /// was never done only fails.
    pub fn with(command: &[&str]) -> Self {
        Self::told(command).expect("the keeper reads its input")
    }

    fn told(command: &[&str]) -> std::io::Result<Self> {
        let mut keeper = lock(KEPT.get().expect("the keeper"));
        keeper.next += 1;
        let key = keeper.next;
        keeper.tell(&format!("{key}\t{}", command.join("\t")))?;
        Ok(Self(key))
    }

    /// Says that it was undone. A keeper that has gone is no reason to stop here: the
    /// caller has more to undo.
    pub fn done(&self) {
        let _ = lock(KEPT.get().expect("the keeper")).tell(&self.0.to_string());
    }
}

impl Keeper {
    fn tell(&mut self, line: &str) -> std::io::Result<()> {
        match self.input.as_mut() {
            Some(input) => input.write_all(format!("{line}\n").as_bytes()),
            None => Ok(()),
        }
    }
}

/// Waits for `child` to end, within `bound`.
fn wait_within(child: &mut Child, bound: Duration) -> Option<ExitStatus> {
    let deadline = Instant::now() + bound;
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            return Some(status);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Runs a command to its end, and returns what it printed, or what went wrong. A
/// command that takes a minute is killed.
pub fn output(command: &mut Command) -> Result<String, String> {
    let name = command.get_program().to_string_lossy().into_owned();
    match ended(command)? {
        (status, said, _) if status.success() => Ok(said),
        (status, _, complained) => Err(format!("{name} ended with {status}: {complained}")),
    }
}

/// Runs a command to its end: how it ended, what it printed and what it complained of.
fn ended(command: &mut Command) -> Result<(ExitStatus, String, String), String> {
    let name = command.get_program().to_string_lossy().into_owned();
    let child = {
        let _one = lock(&STARTING);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
    };
    let mut child = child.map_err(|error| format!("{name} did not start: {error}"))?;
    // Read while it runs: a pipe holds 64 KiB, and a command with more to say, as `ps` on
    // a busy host, waits for its reader and never ends.
    let said = said_by(child.stdout.take());
    let complained = said_by(child.stderr.take());
    if wait_within(&mut child, Duration::from_secs(60)).is_none() {
        // `sudo` is root's and takes no signal from here: it is not waited for.
        let _ = child.kill();
        let _ = wait_within(&mut child, Duration::from_secs(5));
        return Err(format!("{name} did not end within 60 s"));
    }
    let status = child.wait().map_err(|error| error.to_string())?;
    let text = |from: JoinHandle<Vec<u8>>| {
        let bytes = from.join().unwrap_or_default();
        String::from_utf8_lossy(&bytes).trim().to_owned()
    };
    Ok((status, text(said), text(complained)))
}

/// Reads what a command prints, on a thread of its own, to the end.
fn said_by(pipe: Option<impl Read + Send + 'static>) -> JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = pipe {
            // What came before an error is what there is.
            let _ = pipe.read_to_end(&mut bytes);
        }
        bytes
    })
}

/// A process of the test's, killed when it is dropped.
pub struct Process {
    child: Child,
    undo: Option<Undo>,
}

impl Process {
    pub fn start(command: &mut Command) -> Self {
        let _one = lock(&STARTING);
        let mut child = command.spawn().expect("the process starts");
        match Undo::told(&[END, &child.id().to_string()]) {
            Ok(undo) => Self {
                child,
                undo: Some(undo),
            },
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("the keeper has gone, and nothing is started without it: {error}");
            }
        }
    }

    pub fn id(&self) -> u32 {
        self.child.id()
    }

    pub fn child(&mut self) -> &mut Child {
        &mut self.child
    }

    /// How the process ended, once it has.
    pub fn ended(&mut self) -> Option<ExitStatus> {
        let status = self
            .child
            .try_wait()
            .expect("the process is this one's child");
        if status.is_some()
            && let Some(undo) = self.undo.take()
        {
            undo.done();
        }
        status
    }

    /// Sends the signal `name` to this process alone, by its id.
    pub fn signal(&self, name: &str) {
        output(Command::new("kill").args([&format!("-{name}"), &self.id().to_string()]))
            .expect("the signal is sent");
    }

    /// `SIGKILL`, which ends a stopped process as it ends one that runs.
    pub fn kill(&mut self) {
        if self.ended().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
            let _ = self.ended();
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.kill();
    }
}
