//! The processes a test starts, and the keeper that ends them whatever becomes of the
//! test.
//!
//! A test that fails kills its processes as it unwinds. A test program that is itself
//! killed, or interrupted, unwinds nothing, and a member it had stopped with `SIGSTOP`
//! can never end itself. So the first child of the program is a keeper: this program
//! again, in a process group of its own, so that an interrupt at the terminal does not
//! reach it. It is told on its standard input what to undo, a process to kill or a disk
//! image to detach, and when it was undone. Its input ends when the program does,
//! however that comes, and it then undoes what is left.

use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::os::unix::process::CommandExt;
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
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
    let mut child = Command::new(program)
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
                left.insert(key, command);
            }
            None => eprintln!("cluster_faults: the keeper was told `{line}`"),
        }
    }
    // The last first: a member goes before the disk image it writes to.
    for command in left.into_values().rev() {
        if let Some((program, arguments)) = command.split_first() {
            let _ = Command::new(program)
                .args(arguments)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

/// Something the keeper undoes unless [`Undo::done`] says that it was.
pub struct Undo(u64);

impl Undo {
    /// Tells the keeper the command that undoes what was just done.
    pub fn with(command: &[&str]) -> Self {
        let mut keeper = lock(KEPT.get().expect("the keeper"));
        keeper.next += 1;
        let key = keeper.next;
        keeper.tell(&format!("{key}\t{}", command.join("\t")));
        Self(key)
    }

    pub fn done(&self) {
        lock(KEPT.get().expect("the keeper")).tell(&self.0.to_string());
    }
}

impl Keeper {
    fn tell(&mut self, line: &str) {
        if let Some(input) = self.input.as_mut() {
            writeln!(input, "{line}").expect("the keeper reads its input");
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
    let child = {
        let _one = lock(&STARTING);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
    };
    let mut child = child.map_err(|error| format!("{name} did not start: {error}"))?;
    if wait_within(&mut child, Duration::from_secs(60)).is_none() {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!("{name} did not end within 60 s"));
    }
    let output = child
        .wait_with_output()
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    } else {
        Err(format!(
            "{name} ended with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

/// A process of the test's, killed when it is dropped.
pub struct Process {
    child: Child,
    undo: Option<Undo>,
}

impl Process {
    pub fn start(command: &mut Command) -> Self {
        let _one = lock(&STARTING);
        let child = command.spawn().expect("the process starts");
        let undo = Undo::with(&["kill", "-KILL", &child.id().to_string()]);
        Self {
            child,
            undo: Some(undo),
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
