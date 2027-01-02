//! The binary, as a user runs it: no arguments and unknown commands exit 2 with the
//! usage; `run` starts a driver that `doctor` reports running, stops on SIGTERM and
//! leaves a directory that `doctor` reports closed (CLAUDE.md, invariant 5; ADR 0002);
//! the directory comes from `--dir` or `CAVALRY_DIR`, so that these tests never touch
//! the default directory, and a value a key does not take is refused before anything
//! starts (ADR 0020); `replay` prints each frame's position from its header, across a
//! padding frame, and exits 1 naming the positions it did not print when the replay's
//! log went before it had read to the end (invariant 1; ADR 0030).

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use cavalry::{Cavalry, Driver, Offer, Publication, Recording};

fn cavalry() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_cavalry"));
    // The tests set what they test; the developer's shell does not leak in. A test that
    // runs a driver sets XDG_DATA_HOME to its own directory, so the default log directory
    // (`Driver::default_log_dir`) lands there and never under the developer's home.
    command.env_remove("CAVALRY_DIR");
    command.env_remove("CAVALRY_CONDUCTOR_IDLE_STRATEGY");
    command.env_remove("CAVALRY_CLUSTER_MEMBERS");
    command.env_remove("CAVALRY_CLUSTER_MEMBER_ID");
    command.env_remove("XDG_DATA_HOME");
    command
}

/// A directory of its own per test, removed when the guard drops.
struct TestDir(PathBuf);

impl TestDir {
    fn new(test: &str) -> Self {
        let path = std::env::temp_dir().join(format!("cavalry-cli-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        TestDir(path)
    }

    fn arg(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }
}

impl Drop for TestDir {
    /// Removes the directory, unless the test failed: then it is kept and named, so
    /// that a failure on this host can be read from its counters and its log.
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("kept for the failure: {}", self.0.display());
        } else {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

fn stderr_of(child: &mut Child) -> String {
    let mut stderr = String::new();
    if let Some(mut pipe) = child.stderr.take() {
        pipe.read_to_string(&mut stderr).ok();
    }
    stderr
}

/// Polls `doctor` on `dir` until it reports the driver running, or `run` ends early.
fn wait_until_running(run: &mut Child, doctor: impl Fn() -> Command) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let output = doctor().output().expect("doctor runs");
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        if output.status.success() && text.contains("is running") {
            return text;
        }
        if let Some(status) = run.try_wait().expect("try_wait") {
            panic!("run ended early with {status}: {}", stderr_of(run));
        }
        assert!(
            Instant::now() < deadline,
            "doctor never saw the driver running: {text}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// How long a test waits for `cavalry run` to exit after SIGTERM. The close of a driver
/// and of a cluster member takes well under a second, so a process that is still there
/// after this is stuck, and the test fails with what the process printed, where a wait
/// with no deadline would hold the test, and the job, until something outside ended it.
const EXITS_WITHIN: Duration = Duration::from_secs(30);

/// Stops `run` with SIGTERM, waits for it within [`EXITS_WITHIN`], and returns its
/// standard error; a `run` that does not exit 0 fails the test.
fn terminate(mut run: Child) -> String {
    let status = Command::new("kill")
        .args(["-TERM", &run.id().to_string()])
        .status()
        .expect("kill runs");
    assert!(status.success());
    let deadline = Instant::now() + EXITS_WITHIN;
    let exit = loop {
        if let Some(exit) = run.try_wait().expect("try_wait") {
            break exit;
        }
        if Instant::now() >= deadline {
            let _ = run.kill();
            let _ = run.wait();
            panic!(
                "run did not exit within {} s of SIGTERM: {}",
                EXITS_WITHIN.as_secs(),
                stderr_of(&mut run)
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let stderr = stderr_of(&mut run);
    assert!(exit.success(), "run exited with {exit}: {stderr}");
    stderr
}

#[test]
fn no_command_prints_the_usage_and_exits_2() {
    let output = cavalry().output().expect("runs");
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("usage: cavalry <command>"));

    let output = cavalry().arg("fly").output().expect("runs");
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("`fly` is not a command"));

    let output = cavalry().args(["doctor", "extra"]).output().expect("runs");
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("--dir <path>"));

    let output = cavalry().args(["doctor", "--dir"]).output().expect("runs");
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("--dir needs a path"));

    let output = cavalry().arg("--version").output().expect("runs");
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).starts_with("cavalry 0."));

    let output = cavalry().arg("--help").output().expect("runs");
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        text.contains("CAVALRY_DIR") && text.contains(cavalry_proto::doc_url!("reference/config"))
    );
}

#[test]
fn run_on_a_dir_flag_starts_a_driver_doctor_sees_and_sigterm_closes_it() {
    let dir = TestDir::new("flag");
    let mut run = cavalry()
        .args(["run", "--dir", &dir.arg()])
        .env("XDG_DATA_HOME", dir.arg())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run starts");
    let running = wait_until_running(&mut run, || {
        let mut c = cavalry();
        c.args(["doctor", &format!("--dir={}", dir.arg())]);
        c
    });
    assert!(running.contains("checks run:"), "{running}");
    assert!(running.contains(&dir.arg()), "{running}");
    for file in ["counters", "command-ring", "broadcast-buffer"] {
        assert!(dir.0.join(file).is_file(), "{file}");
    }

    let stderr = terminate(run);
    assert!(stderr.contains("driver started on"), "{stderr}");
    assert!(
        stderr.contains("conductor idle strategy backoff"),
        "{stderr}"
    );
    assert!(stderr.contains("closed;"), "{stderr}");

    let output = cavalry()
        .args(["doctor", "--dir", &dir.arg()])
        .output()
        .expect("doctor runs");
    assert_eq!(output.status.code(), Some(1));
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        text.contains("FAIL driver-heartbeat") && text.contains("closed"),
        "{text}"
    );
}

#[test]
fn the_environment_sets_the_directory_and_the_idle_strategy_and_the_flag_wins() {
    let from_env = TestDir::new("env");
    let from_flag = TestDir::new("env-flag");
    let mut run = cavalry()
        .arg("run")
        .env("CAVALRY_DIR", from_env.arg())
        .env("XDG_DATA_HOME", from_env.arg())
        .env("CAVALRY_CONDUCTOR_IDLE_STRATEGY", "yield")
        .stderr(Stdio::piped())
        .spawn()
        .expect("run starts");
    wait_until_running(&mut run, || {
        let mut c = cavalry();
        c.arg("doctor").env("CAVALRY_DIR", from_env.arg());
        c
    });
    let stderr = terminate(run);
    assert!(stderr.contains("conductor idle strategy yield"), "{stderr}");
    assert!(from_env.0.join("counters").is_file());

    // The flag wins over the variable.
    let mut run = cavalry()
        .args(["run", "--dir", &from_flag.arg()])
        .env("CAVALRY_DIR", from_env.arg())
        .env("XDG_DATA_HOME", from_flag.arg())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run starts");
    wait_until_running(&mut run, || {
        let mut c = cavalry();
        c.args(["doctor", "--dir", &from_flag.arg()]);
        c
    });
    let stderr = terminate(run);
    assert!(
        stderr.contains(&format!("driver started on {}", from_flag.arg())),
        "{stderr}"
    );
}

#[test]
fn a_value_a_key_does_not_take_stops_the_command_before_anything_starts() {
    let dir = TestDir::new("invalid");
    for command in ["run", "doctor"] {
        let output = cavalry()
            .args([command, "--dir", &dir.arg()])
            .env("CAVALRY_CONDUCTOR_IDLE_STRATEGY", "spin")
            .output()
            .expect("runs");
        assert_eq!(output.status.code(), Some(2), "{command}");
        let text = String::from_utf8_lossy(&output.stderr);
        assert!(
            text.contains("CAVALRY_CONDUCTOR_IDLE_STRATEGY is `spin`")
                && text.contains("one of backoff, yield, busy-spin")
                && text.contains(cavalry_proto::doc_url!(
                    "reference/config",
                    "conductoridlestrategy"
                )),
            "{text}"
        );
        assert!(
            !Path::new(&dir.0).exists(),
            "{command} created the directory"
        );
    }
}

/// `cavalry record` against a running driver with nothing publishing: the start and the
/// stop are refused with the driver's own messages and codes, exit 1; `--log-dir` names
/// the log directory on `run`, and `doctor --log-dir` checks it without failing.
#[test]
fn record_is_refused_with_the_drivers_message_when_nothing_publishes() {
    let dir = TestDir::new("record");
    let log_dir = format!("{}-log", dir.arg());
    let _ = std::fs::remove_dir_all(&log_dir);
    let mut run = cavalry()
        .args(["run", "--dir", &dir.arg(), "--log-dir", &log_dir])
        .stderr(Stdio::piped())
        .spawn()
        .expect("run starts");
    wait_until_running(&mut run, || {
        let mut c = cavalry();
        c.args(["doctor", "--dir", &dir.arg()]);
        c
    });
    let output = cavalry()
        .args(["record", "61", "--dir", &dir.arg()])
        .output()
        .expect("record runs");
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("no live publication on stream 61"),
        "{stderr}"
    );
    let output = cavalry()
        .args(["record", "--stop", "7", "--dir", &dir.arg()])
        .output()
        .expect("record runs");
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("not in the catalog"), "{stderr}");
    let output = cavalry()
        .args(["doctor", "--dir", &dir.arg(), "--log-dir", &log_dir])
        .output()
        .expect("doctor runs");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(
        Path::new(&log_dir).join("catalog").is_file(),
        "the driver opened the log directory"
    );
    let stderr = terminate(run);
    assert!(
        stderr.contains(&format!("recording into {log_dir}")),
        "{stderr}"
    );
    let _ = std::fs::remove_dir_all(&log_dir);
}

/// Waits up to ten seconds for `done`.
fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// A driver in this process on `dir`'s `driver` and `log` directories, a client, and
/// recording 0, live, of `messages` messages of 32 letters each on stream `stream_id`,
/// the letters `a`, `b` and on, with a padding frame of 64 bytes after the first
/// message when `padding` is set, which an aborted claim leaves (`spec/log-buffer.md`,
/// "Claim, commit and abort"); the recording is synced to its end, which is returned
/// with the publication and the recording's handle, for a test that follows it live.
fn recording(
    dir: &TestDir,
    stream_id: i32,
    messages: usize,
    padding: bool,
) -> (Driver, Cavalry, Publication, Recording, i64) {
    let driver = Driver::start(dir.0.join("driver"), dir.0.join("log")).expect("the driver starts");
    let mut client = Cavalry::connect_to(dir.0.join("driver")).expect("connects");
    let mut publication = client
        .add_exclusive_publication("cavalry:ipc", stream_id)
        .expect("a publication");
    let recording = client
        .start_recording("cavalry:ipc", stream_id)
        .expect("a recording");
    let mut after = 0;
    for n in 0..messages {
        let body = [b'a' + (n % 26) as u8; 32];
        wait("the offer goes through", || {
            publication
                .offer(&body)
                .map(|position| after = position)
                .is_ok()
        });
        if padding && n == 0 {
            wait("the claim goes through", || {
                match publication.try_claim(32) {
                    Ok(claim) => {
                        after = claim.abort();
                        true
                    }
                    Err(Offer::BackPressured | Offer::AdminAction | Offer::NotConnected) => false,
                    Err(other) => panic!("{other}"),
                }
            });
        }
    }
    wait("the recording is synced", || {
        recording.synced_position() == after
    });
    (driver, client, publication, recording, after)
}

/// [`recording`], stopped at its end, which is returned.
fn recorded(
    dir: &TestDir,
    stream_id: i32,
    messages: usize,
    padding: bool,
) -> (Driver, Cavalry, i64) {
    let (driver, mut client, publication, _recording, after) =
        recording(dir, stream_id, messages, padding);
    client.stop_recording(0).expect("stops");
    publication.close().expect("closes");
    (driver, client, after)
}

/// `cavalry replay` against a driver in this process, on its directories.
fn replay(dir: &TestDir) -> Command {
    let mut command = cavalry();
    command.args([
        "replay",
        "--recording",
        "0",
        "--from",
        "0",
        "--dir",
        &dir.0.join("driver").to_string_lossy(),
        "--log-dir",
        &dir.0.join("log").to_string_lossy(),
    ]);
    command
}

/// Each line's position is the frame's, from its header: a padding frame between two
/// messages prints nothing and moves the next line's position past it, where a sum of
/// the lines' lengths would be 64 short (invariant 1; `spec/log-buffer.md`, "Positions").
#[test]
fn replay_prints_each_frames_position_from_its_header_across_a_padding_frame() {
    let dir = TestDir::new("replay-padding");
    let (driver, client, end) = recorded(&dir, 81, 2, true);
    assert_eq!(end, 192, "two frames of 64 and a padding frame of 64");
    let output = replay(&dir).output().expect("replay runs");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 3, "{stdout}");
    assert_eq!(lines[0], format!("0 {}", "a".repeat(32)));
    assert_eq!(lines[1], format!("128 {}", "b".repeat(32)));
    assert!(
        lines[2].contains("ended at position 192: 2 messages from position 0")
            && !lines[2].contains("read to"),
        "{stdout}"
    );
    client.close().expect("closes");
    driver.close().expect("closes");
}

/// A command whose stdout nobody reads: it blocks once the pipe is full, the replay
/// ends, the driver keeps the log for the publication linger, 5 s, then removes it; the
/// command says which positions it did not print, names the position to replay from,
/// and exits 1, never a summary that reads as complete (invariant 1).
#[test]
fn replay_exits_1_and_names_the_positions_not_printed_when_its_log_goes_first() {
    let dir = TestDir::new("replay-unread");
    let (driver, client, end) = recorded(&dir, 82, 8000, false);
    assert_eq!(end, 8000 * 64);
    let child = replay(&dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("replay starts");
    // 8000 lines of 40 bytes and more are far over a pipe's 64 KiB: the command blocks
    // on its stdout while the replay ends and its log lingers for 5 s and goes.
    std::thread::sleep(Duration::from_secs(7));
    let output = child.wait_with_output().expect("replay exits");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(1),
        "stdout:\n{stdout}\nstderr:\n{stderr}"
    );
    let last = stdout.lines().last().expect("a summary");
    assert!(
        last.contains(&format!("ended at position {end}:")) && last.contains(", read to position "),
        "{last}"
    );
    let read_to: i64 = last
        .rsplit("read to position ")
        .next()
        .and_then(|rest| rest.trim().parse().ok())
        .expect("the position read to");
    assert!(
        read_to > 0 && read_to < end && read_to % 64 == 0,
        "{read_to}"
    );
    assert_eq!(
        stdout.lines().count() as i64 - 1,
        read_to / 64,
        "every line up to the position read to, and none after"
    );
    assert!(
        stderr.contains(&format!("positions {read_to} to {end}"))
            && stderr.contains(&format!("--from {read_to}"))
            && stderr.contains(cavalry_proto::doc_url!(
                "how-to/replay-a-recording",
                "when-it-does-not-work"
            )),
        "{stderr}"
    );
    client.close().expect("closes");
    driver.close().expect("closes");
}

/// `cavalry replay --channel <a cavalry:udp channel> --stream <id>` plays the recording
/// to the channel's endpoint and prints the summary alone (ADR 0043): a subscription on
/// that endpoint in this process, on that stream, reads every message in order, and the
/// summary says the bytes, the positions and the channel.
#[test]
fn replay_on_a_udp_channel_plays_to_the_endpoints_subscriber_and_prints_the_summary() {
    let dir = TestDir::new("replay-udp");
    let (driver, mut client, end) = recorded(&dir, 9, 20, false);
    let port = loopback_ports(1)[0];
    let channel = format!("cavalry:udp?endpoint=127.0.0.1:{port}");
    let mut subscription = client
        .add_subscription(&channel, 9)
        .expect("a subscription on the endpoint");
    let output = replay(&dir)
        .args(["--channel", &channel, "--stream", "9"])
        .output()
        .expect("replay runs");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "stdout {stdout}; stderr {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 1, "the summary alone: {stdout}");
    assert!(lines[0].starts_with("replay "), "{stdout}");
    assert!(
        lines[0].ends_with(&format!(
            " of recording 0 ended at position {end}: {end} bytes from position 0 on {channel}"
        )),
        "{stdout}"
    );
    // The subscriber reads every message in order; the messages went to the wire, not
    // to the command's stdout.
    let mut bodies: Vec<Vec<u8>> = Vec::new();
    wait("the subscriber reads the recording", || {
        subscription
            .poll(|body, _| bodies.push(body.to_vec()), 64)
            .expect("the poll reads");
        bodies.len() >= 20
    });
    assert_eq!(bodies.len(), 20);
    for (n, body) in bodies.iter().enumerate() {
        assert_eq!(body, &[b'a' + (n % 26) as u8; 32], "message {n}");
    }
    subscription.close().expect("closes");
    client.close().expect("closes");
    driver.close().expect("the driver closes");
}

/// A replay over a `cavalry:udp` channel that no subscriber answers: the port is a
/// bound socket nobody reads, so the setup frames land and nothing answers them, the
/// replay ends after the replay connect timeout, 5 s, `for want of a subscriber`, and
/// the command prints the summary with `0 bytes` and exits 1 naming the endpoint, the
/// stream and what to do, never success for a replay that delivered nothing
/// (invariant 1).
#[test]
fn replay_on_a_udp_channel_exits_1_when_no_subscriber_answers() {
    let dir = TestDir::new("replay-udp-nobody");
    let (driver, client, _end) = recorded(&dir, 11, 4, false);
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").expect("a loopback socket");
    let port = socket.local_addr().expect("bound").port();
    let channel = format!("cavalry:udp?endpoint=127.0.0.1:{port}");
    let started = Instant::now();
    let output = replay(&dir)
        .args(["--channel", &channel, "--stream", "11"])
        .output()
        .expect("replay runs");
    let waited = started.elapsed();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(1),
        "stdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(
        waited >= Duration::from_secs(4),
        "the replay connect timeout passed first: {waited:?}"
    );
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 1, "the summary alone: {stdout}");
    assert!(
        lines[0].starts_with("replay ")
            && lines[0].ends_with(&format!(
                " of recording 0 ended for want of a subscriber at position 0: 0 bytes from \
                 position 0 on {channel}"
            )),
        "{stdout}"
    );
    assert!(
        stderr.starts_with("cavalry replay: no subscriber on ")
            && stderr.contains(&format!("{channel}, stream 11,"))
            && stderr.contains("nothing was played")
            && stderr.contains("replay.not_connected")
            && stderr.contains("udp-subscription-no-image")
            && stderr.contains(cavalry_proto::doc_url!(
                "how-to/replay-a-recording",
                "when-it-does-not-work"
            )),
        "{stderr}"
    );
    drop(socket);
    client.close().expect("closes");
    driver.close().expect("the driver closes");
}

/// A `--follow` replay over a `cavalry:udp` channel whose driver goes before the
/// recording stops: no `replay stopped` comes, the command's client closes with the
/// driver, and the command exits 1 naming the reason and what to do, with no summary
/// line, since where the replay ended is unknown to it (invariant 1); it never waits
/// for an end that cannot come.
#[test]
fn replay_on_a_udp_channel_exits_1_when_the_driver_goes_before_the_replay_ends() {
    let dir = TestDir::new("replay-udp-driver-gone");
    let (driver, mut client, publication, recording, end) = recording(&dir, 10, 4, false);
    assert_eq!(end, 4 * 64);
    let port = loopback_ports(1)[0];
    let channel = format!("cavalry:udp?endpoint=127.0.0.1:{port}");
    let mut subscription = client
        .add_subscription(&channel, 10)
        .expect("a subscription on the endpoint");
    let mut child = replay(&dir)
        .args(["--follow", "--channel", &channel, "--stream", "10"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("replay starts");
    // The replay is live and connected once the subscriber has read what was recorded,
    // and the recording is live, so the replay follows it and does not end.
    let mut read = 0;
    wait("the subscriber reads the recording", || {
        subscription
            .poll(|_, _| read += 1, 64)
            .expect("the poll reads");
        read >= 4
    });
    assert!(
        child.try_wait().expect("try_wait").is_none(),
        "the command follows the live recording"
    );
    driver.close().expect("the driver closes");
    let deadline = Instant::now() + Duration::from_secs(10);
    while child.try_wait().expect("try_wait").is_none() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the command did not exit within 10 s of the driver closing");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let output = child.wait_with_output().expect("the pipes drain");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(1),
        "stdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(
        stdout.is_empty(),
        "no summary names an end the command does not know: {stdout}"
    );
    assert!(
        stderr.starts_with("cavalry replay: client closed (driver-closed)")
            && stderr.contains("of recording 0 from position 0 on ")
            && stderr.contains("had not ended when the client closed")
            && stderr.contains("`cavalry doctor`")
            && stderr.contains(cavalry_proto::doc_url!(
                "how-to/replay-a-recording",
                "when-it-does-not-work"
            )),
        "{stderr}"
    );
    // The test's own client closed with the driver too; a driver that is gone cannot be
    // told, and that is not an error.
    drop(subscription);
    drop(publication);
    drop(recording);
    client.close().expect("closes");
}

/// `cavalry record --truncate`, `--purge` and `--delete` against a stopped recording in
/// this process's driver: each prints its line and exit 0; an instant for `--before`
/// resolves through the time index and rounds down to a segment base, here the start,
/// which is nothing to purge, so the driver refuses it with code 23 and the message
/// names the retained position (ADR 0031).
#[test]
fn record_truncates_purges_and_deletes_a_stopped_recording() {
    let dir = TestDir::new("retention");
    let (driver, client, after) = recorded(&dir, 1001, 100, false);
    assert_eq!(after, 100 * 64);
    let record = |args: &[&str]| {
        let mut command = cavalry();
        command.arg("record").args(args).args([
            "--dir",
            &dir.0.join("driver").to_string_lossy(),
            "--log-dir",
            &dir.0.join("log").to_string_lossy(),
        ]);
        command.output().expect("runs")
    };

    let out = record(&["--truncate", "0", "--to", "3200"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "recording 0 truncated to 3200\n"
    );

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("after the epoch")
        .as_nanos();
    let out = record(&["--purge", "0", "--before", &format!("@{now}")]);
    assert!(!out.status.success(), "a purge of nothing is refused");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("purging before the segment base 0"),
        "{stdout}"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.starts_with("cavalry record: ") && stderr.contains("retained"),
        "{stderr}"
    );

    let out = record(&["--delete", "0"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "recording 0 deleted\n"
    );
    assert!(!dir.0.join("log").join("0-0.rec").exists(), "the file went");

    client.close().expect("closes");
    driver.close().expect("closes");
}

/// The retained position and the stop of recording 0 as the catalog in `log` holds them.
fn extent_of_recording_0(log: &Path) -> (i64, i64) {
    let descriptor = cavalry_log::catalog::CatalogReader::open(log)
        .expect("the catalog opens")
        .get(0)
        .expect("the catalog is read")
        .expect("recording 0 is there");
    (descriptor.retained_position(), descriptor.stop_position())
}

/// This instant as a point of the command line, `@<nanoseconds since the epoch>`.
fn this_instant() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("after the epoch")
        .as_nanos();
    format!("@{now}")
}

/// `cavalry record` with a point that is an instant, sent to the driver of `dir`: the time
/// index it reads is that of `log_dir`, or of the default log directory under `data` when
/// none is named. Returns everything it printed.
fn record_by_an_instant(
    dir: &TestDir,
    args: &[&str],
    log_dir: Option<&Path>,
    data: &Path,
) -> String {
    let mut command = cavalry();
    command
        .env("XDG_DATA_HOME", data)
        .arg("record")
        .args(args)
        .arg("--dir")
        .arg(dir.0.join("driver"));
    if let Some(log_dir) = log_dir {
        command.arg("--log-dir").arg(log_dir);
    }
    let out = command.output().expect("runs");
    format!(
        "{}\nstdout: {}\nstderr: {}",
        out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// A cut by an instant takes nothing that was written before the instant, whichever log
/// directory the command reads (work item 919). The default log directory holds the log of
/// an earlier driver, and the driver that runs records elsewhere. Both have a recording 0,
/// of 640 bytes there and of 6,400 here, and the instant is after every byte of both. The
/// command names no log directory.
#[test]
fn a_cut_by_an_instant_reads_no_log_directory_of_another_driver() {
    let data = TestDir::new("cut-by-an-instant-data");
    let earlier = TestDir(data.0.join("cavalry"));
    let (driver, client, after) = recorded(&earlier, 1001, 10, false);
    assert_eq!(after, 640);
    client.close().expect("closes");
    driver.close().expect("closes");

    let dir = TestDir::new("cut-by-an-instant");
    let log = dir.0.join("log");
    let (driver, client, after) = recorded(&dir, 1001, 100, false);
    assert_eq!(after, 6400);
    let instant = this_instant();
    let cut = ["--truncate", "0", "--to", instant.as_str()];

    // The control: with the driver's own log directory the same cut takes nothing.
    let own = record_by_an_instant(&dir, &cut, Some(&log), &data.0);
    assert_eq!(extent_of_recording_0(&log), (0, 6400), "{own}");

    let default = record_by_an_instant(&dir, &cut, None, &data.0);
    assert_eq!(
        extent_of_recording_0(&log),
        (0, 6400),
        "a cut to an instant after every byte took some: {default}"
    );
    client.close().expect("closes");
    driver.close().expect("closes");
}

/// A purge before an instant takes nothing that was written after the instant, whichever
/// log directory the command reads (work item 919). Another driver's log directory is
/// named, whose recording 0 was past its first segment by then. Of the recording 0 of the
/// driver that runs, ten messages were written by then, and the rest after it.
#[test]
fn a_purge_before_an_instant_reads_no_log_directory_of_another_driver() {
    const SEGMENT: i64 = cavalry_log::layout::SEGMENT_FILE_LENGTH as i64;
    // Ten messages, the instant, and then a little more than one segment file.
    let record_past_a_segment = |dir: &TestDir| {
        let (driver, mut client, mut publication, recording, ten) = recording(dir, 1001, 10, false);
        std::thread::sleep(Duration::from_millis(50));
        let instant = this_instant();
        std::thread::sleep(Duration::from_millis(50));
        let body = vec![b'x'; publication.max_message_length().min(1 << 20)];
        let mut after = ten;
        while after < SEGMENT + (1 << 20) {
            wait("the offer goes through", || {
                publication
                    .offer(&body)
                    .map(|position| after = position)
                    .is_ok()
            });
        }
        wait("the recording is synced", || {
            recording.synced_position() == after
        });
        client.stop_recording(0).expect("stops");
        publication.close().expect("closes");
        (driver, client, after, instant)
    };
    let data = TestDir::new("purge-by-an-instant-data");
    let earlier = TestDir::new("purge-by-an-instant-earlier");
    let (driver, client, ..) = record_past_a_segment(&earlier);
    client.close().expect("closes");
    driver.close().expect("closes");

    let dir = TestDir::new("purge-by-an-instant");
    let log = dir.0.join("log");
    let (driver, client, after, instant) = record_past_a_segment(&dir);
    let purge = ["--purge", "0", "--before", instant.as_str()];

    // The control: with the driver's own log directory the same purge takes nothing.
    let own = record_by_an_instant(&dir, &purge, Some(&log), &data.0);
    assert_eq!(extent_of_recording_0(&log), (0, after), "{own}");

    let other = record_by_an_instant(&dir, &purge, Some(&earlier.0.join("log")), &data.0);
    assert_eq!(
        extent_of_recording_0(&log),
        (0, after),
        "a purge before an instant took what was written after it: {other}"
    );
    client.close().expect("closes");
    driver.close().expect("closes");
}

/// Every point that is read from a log directory, `start` among them, and a replay's
/// instants: another directory named, by the flag or by its variable, is refused with what
/// to do, and nothing is cut or played; with none named the driver's own is read, whatever
/// the default one holds (ADR 0234).
#[test]
fn a_point_is_read_from_the_drivers_own_log_directory_or_refused() {
    let data = TestDir::new("own-log-data");
    // An earlier driver's log in the default directory, whose recording 0 has 640 bytes in
    // all, and so reads another position for every point.
    let earlier = TestDir(data.0.join("cavalry"));
    let (driver, client, _) = recorded(&earlier, 1001, 10, false);
    client.close().expect("closes");
    driver.close().expect("closes");
    let other = earlier.0.join("log");

    let dir = TestDir::new("own-log");
    let log = dir.0.join("log");
    let before = this_instant();
    std::thread::sleep(Duration::from_millis(20));
    let (driver, client, after) = recorded(&dir, 1001, 100, false);
    assert_eq!(after, 6400);
    let instant = this_instant();
    let run = |args: &[&str], flag: Option<&Path>, variable: Option<&Path>| {
        let mut command = cavalry();
        command
            .env("XDG_DATA_HOME", &data.0)
            .args(args)
            .arg("--dir")
            .arg(dir.0.join("driver"));
        if let Some(flag) = flag {
            command.arg("--log-dir").arg(flag);
        }
        if let Some(variable) = variable {
            command.env("CAVALRY_LOG_DIR", variable);
        }
        let out = command.output().expect("runs");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let cuts: [&[&str]; 7] = [
        &["record", "--truncate", "0", "--to", &instant],
        &["record", "--truncate", "0", "--to", "start"],
        &["record", "--truncate", "0", "--to", "64"],
        &["record", "--purge", "0", "--before", &instant],
        &["record", "--purge", "0", "--before", "start"],
        &["record", "--delete", "0"],
        &["record", "--stop", "0"],
    ];
    let replay_to: &[&str] = &[
        "replay",
        "--recording",
        "0",
        "--from",
        "0",
        "--to",
        &instant,
    ];
    let replay_from: &[&str] = &["replay", "--recording", "0", "--from", &before];
    for args in cuts.iter().chain([&replay_to, &replay_from]) {
        for (flag, variable) in [(Some(other.as_path()), None), (None, Some(other.as_path()))] {
            let (success, stdout, stderr) = run(args, flag, variable);
            assert!(!success, "{args:?} went through: {stdout}");
            assert!(
                stderr.contains("is not the log directory the driver records into")
                    && stderr.contains(&*log.to_string_lossy())
                    && stderr.contains("leave out --log-dir")
                    && stderr.contains("look the recording up first with `cavalry doctor`")
                    && stderr.contains("how-to/record-a-stream.html#when-it-does-not-work"),
                "{args:?}: {stderr}"
            );
            assert_eq!(stdout, "", "{args:?}");
            assert_eq!(extent_of_recording_0(&log), (0, 6400), "{args:?}");
        }
    }
    // A replay between two positions reads no directory, so none is refused.
    let (success, _, stderr) = run(
        &["replay", "--recording", "0", "--from", "0", "--to", "640"],
        Some(&other),
        None,
    );
    assert!(success, "{stderr}");

    // None named: the driver's own. The last index entry is at the last sync's position, so
    // the replay's end is past the 640 that the default directory has.
    let (success, stdout, stderr) = run(replay_to, None, None);
    assert!(success, "{stderr}");
    assert!(
        stdout.lines().filter(|line| line.contains(' ')).count() > 11,
        "{stdout}"
    );
    let (success, stdout, stderr) = run(replay_from, None, None);
    assert!(
        success && stdout.contains("ended at position 6400"),
        "{stdout}{stderr}"
    );
    // `start` of the driver's own recording: nothing lies before it, and a cut to it is
    // the whole.
    let (success, _, stderr) = run(cuts[4], None, None);
    assert!(!success && stderr.contains("error code 23"), "{stderr}");
    let (success, stdout, stderr) = run(cuts[1], None, None);
    assert!(
        success && stdout.contains("truncated to 0"),
        "{stdout}{stderr}"
    );
    assert_eq!(extent_of_recording_0(&log), (0, 0));
    client.close().expect("closes");
    driver.close().expect("closes");
}

/// What the driver cannot say, and a path that leads elsewhere (ADR 0234): a path of 110
/// bytes is in the counter's label and one of 111 is not, and then the command asks for
/// the directory; and where another directory has come to the path, the command refuses it
/// and takes the driver's by its new name.
#[test]
fn a_log_directory_that_the_driver_cannot_say_or_that_moved_is_asked_for() {
    let record = |dir: &TestDir, log_dir: Option<&Path>| {
        let out = record_by_an_instant(
            dir,
            &["--truncate", "0", "--to", "3200"],
            log_dir,
            &dir.0.join("data"),
        );
        (out.contains("recording 0 truncated to 3200"), out)
    };
    for (length, said) in [(110, true), (111, false)] {
        let dir = TestDir::new(&format!("bound-{length}"));
        let base = dir.0.join("").as_os_str().len();
        assert!(
            base < length,
            "the temporary directory's path is too long for this test"
        );
        let log = dir.0.join("l".repeat(length - base));
        assert_eq!(log.as_os_str().len(), length);
        let driver = Driver::start(dir.0.join("driver"), &log).expect("the driver starts");
        let mut client = Cavalry::connect_to(dir.0.join("driver")).expect("connects");
        let mut publication = client
            .add_exclusive_publication("cavalry:ipc", 1001)
            .expect("a publication");
        let recording = client
            .start_recording("cavalry:ipc", 1001)
            .expect("a recording");
        let mut after = 0;
        for _ in 0..100 {
            wait("the offer goes through", || {
                publication
                    .offer(&[b'm'; 32])
                    .map(|position| after = position)
                    .is_ok()
            });
        }
        wait("the recording is synced", || {
            recording.synced_position() == after
        });
        client.stop_recording(0).expect("stops");
        assert_eq!(extent_of_recording_0(&log), (0, 6400));
        let (cut, out) = record(&dir, None);
        assert_eq!(cut, said, "{out}");
        if !said {
            assert!(
                out.contains("name the directory with --log-dir")
                    && out.contains("how-to/record-a-stream.html#when-it-does-not-work"),
                "{out}"
            );
            assert_eq!(extent_of_recording_0(&log), (0, 6400));
            assert!(record(&dir, Some(&log)).0);
        }
        drop(publication);
        client.close().expect("closes");
        driver.close().expect("closes");
    }

    let dir = TestDir::new("moved");
    let (driver, client, _) = recorded(&dir, 1001, 100, false);
    let (log, moved) = (dir.0.join("log"), dir.0.join("moved"));
    std::fs::rename(&log, &moved).expect("moved");
    std::fs::create_dir(&log).expect("another directory");
    std::fs::copy(moved.join("catalog"), log.join("catalog")).expect("another catalog");
    let (cut, out) = record(&dir, None);
    assert!(
        !cut && out.contains("does not lead to the driver's catalog")
            && out.contains("with --log-dir"),
        "{out}"
    );
    assert_eq!(extent_of_recording_0(&moved), (0, 6400));
    // The driver itself writes by the path, so it is put back before the cut is let go.
    std::fs::rename(&log, dir.0.join("gone")).expect("moved away");
    std::fs::rename(&moved, &log).expect("moved back");
    assert!(record(&dir, None).0);
    client.close().expect("closes");
    driver.close().expect("closes");
}

/// `doctor` prints where the running driver records, reads that directory when none is
/// named, and warns when `CAVALRY_LOG_DIR` names another (ADR 0234).
#[test]
fn doctor_says_where_the_driver_records_and_warns_of_another_directory() {
    let dir = TestDir::new("doctor-log");
    let log = dir.0.join("log");
    let driver = Driver::start(dir.0.join("driver"), &log).expect("the driver starts");
    let doctor = |variable: Option<&Path>| {
        let mut command = cavalry();
        command
            .env("XDG_DATA_HOME", dir.0.join("data"))
            .arg("doctor")
            .arg("--dir")
            .arg(dir.0.join("driver"));
        if let Some(variable) = variable {
            command.env("CAVALRY_LOG_DIR", variable);
        }
        let out = command.output().expect("runs");
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        said.lines()
            .find(|line| line.contains("log-directory-of-driver"))
            .unwrap_or_else(|| panic!("no finding: {said}"))
            .to_string()
    };
    for named in [None, Some(log.as_path())] {
        let line = doctor(named);
        assert!(
            line.contains("note log-directory-of-driver")
                && line.contains(&format!("records into {}", log.display())),
            "{line}"
        );
    }
    let other = dir.0.join("other");
    let line = doctor(Some(&other));
    assert!(
        line.contains("WARN log-directory-of-driver")
            && line.contains(&format!("records into {}", log.display()))
            && line.contains(&*other.to_string_lossy())
            && line.contains("Unset CAVALRY_LOG_DIR")
            && line.contains("how-to/record-a-stream.html#when-it-does-not-work"),
        "{line}"
    );
    driver.close().expect("closes");
}

/// The stop that `cavalry record` prints when it started a recording, and the one in the
/// driver's refusal to cut a live recording, name the driver: typed as printed in a shell
/// whose own driver is another, they reach the one that has the recording (work item 930).
#[test]
fn a_printed_stop_reaches_its_driver_from_any_shell() {
    let dir = TestDir::new("printed-stop");
    let driver_dir = dir.0.join("driver");
    let driver = Driver::start(&driver_dir, dir.0.join("log")).expect("the driver starts");
    let mut client = Cavalry::connect_to(&driver_dir).expect("connects");
    let publication = client
        .add_exclusive_publication("cavalry:ipc", 1001)
        .expect("a publication");
    // The shell's own driver directory has no driver, so a command that names none fails.
    let shell = |args: &[&str]| {
        let out = cavalry()
            .env("CAVALRY_DIR", dir.0.join("the-shells-own"))
            .env_remove("CAVALRY_LOG_DIR")
            .args(args)
            .output()
            .expect("runs");
        let said = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        (out.status.success(), said(&out.stdout), said(&out.stderr))
    };
    let named = driver_dir.to_string_lossy();
    let stop = format!("cavalry record --dir {named} --stop 0");
    let (success, started, stderr) = shell(&["record", "1001", "--dir", &named]);
    assert!(success, "{stderr}");
    assert!(started.contains(&format!("`{stop}`")), "{started}");
    let purge = [
        "record", "--purge", "0", "--before", "start", "--dir", &named,
    ];
    let (success, stdout, refused) = shell(&purge);
    assert!(!success, "a live recording was purged: {stdout}");
    assert!(refused.contains(&format!("`{stop}`")), "{refused}");

    let typed: Vec<&str> = stop.split(' ').skip(1).collect();
    let (success, stdout, stderr) = shell(&typed);
    assert!(success, "`{stop}`: {stderr}");
    assert_eq!(stdout, "recording 0 stopped\n");
    publication.close().expect("closes");
    client.close().expect("closes");
    driver.close().expect("closes");
}

/// The stop and the purge that `cavalry doctor` prints for a live recording over half of
/// its disk, typed as printed, reach the driver that doctor was pointed at with `--dir`, and
/// never the one that the shell's commands reach without it (work item 930). Both drivers
/// have a recording 0. It needs a filesystem that one segment file is over half of.
#[test]
#[ignore = "needs a directory on a filesystem of about 230 MiB, in CAVALRY_CLI_TEST_SMALL_DISK"]
fn the_stop_and_the_purge_that_doctor_prints_reach_the_driver_it_looked_at() {
    const SEGMENT: i64 = cavalry_log::layout::SEGMENT_FILE_LENGTH as i64;
    let small = std::env::var_os("CAVALRY_CLI_TEST_SMALL_DISK").expect("the small disk's path");
    let small = TestDir(PathBuf::from(small).join(format!("log-{}", std::process::id())));

    // The shell's own driver, and its live recording 0 of more than one segment file.
    let own = TestDir::new("printed-own");
    let (own_driver, own_client, mut publication, recording_0, mut after) =
        recording(&own, 1001, 10, false);
    let body = vec![b'x'; publication.max_message_length().min(1 << 20)];
    while after < SEGMENT + (1 << 20) {
        wait("the offer goes through", || {
            publication
                .offer(&body)
                .map(|position| after = position)
                .is_ok()
        });
    }
    wait("the recording is synced", || {
        recording_0.synced_position() == after
    });

    // The other driver, whose live recording 0 takes over half of the small disk.
    let other = TestDir::new("printed-other");
    let other_dir = other.0.join("driver");
    let other_driver = Driver::start(&other_dir, &small.0).expect("the other driver starts");
    let mut other_client = Cavalry::connect_to(&other_dir).expect("connects");
    let _other_publication = other_client
        .add_exclusive_publication("cavalry:ipc", 2002)
        .expect("a publication");
    let other_recording = other_client
        .start_recording("cavalry:ipc", 2002)
        .expect("a recording");

    let shell = |args: &[&str]| {
        let out = cavalry()
            .env("CAVALRY_DIR", own.0.join("driver"))
            .env("XDG_DATA_HOME", own.0.join("data"))
            .env_remove("CAVALRY_LOG_DIR")
            .args(args)
            .output()
            .expect("runs");
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        (said, String::from_utf8_lossy(&out.stderr).into_owned())
    };
    let (report, _) = shell(&["doctor", "--dir", &other_dir.to_string_lossy()]);
    let finding = report
        .lines()
        .find(|line| line.contains("recording-over-half"))
        .unwrap_or_else(|| panic!("no finding: {report}"));
    let printed: Vec<&str> = finding
        .split('`')
        .filter_map(|part| part.strip_prefix("cavalry "))
        .collect();
    assert_eq!(printed.len(), 2, "a stop and a purge: {finding}");
    let instant = this_instant();
    let mut answers = Vec::new();
    for command in printed {
        let command = command.replace("<position or instant>", &instant);
        let args: Vec<&str> = command.split(' ').collect();
        let (stdout, stderr) = shell(&args);
        answers.push(format!("`cavalry {command}`: {stdout}{stderr}"));
    }
    let answers = answers.concat();
    println!("{finding}\n{answers}");

    assert_eq!(
        (
            recording_0.stop_position(),
            extent_of_recording_0(&own.0.join("log")).0
        ),
        (None, 0),
        "what doctor printed for the other driver stopped the shell's driver's recording, or \
         removed its first bytes: {answers}"
    );
    wait("the other driver's recording stops", || {
        other_recording.stop_position().is_some()
    });
    publication.close().expect("closes");
    own_client.close().expect("closes");
    own_driver.close().expect("closes");
    other_client.close().expect("closes");
    other_driver.close().expect("closes");
}

/// `cavalry record` cuts no recording of a cluster member's log, and cuts every other
/// recording as it did: on a driver that hosts no member, whether or not a log directory
/// is named, and beside a member with its log directory named. A client stands in for the
/// member: it adds the counters a member adds, and the log directory holds a member's
/// list (ADR 0213).
#[test]
fn record_cuts_no_recording_of_a_cluster_members_log() {
    use cavalry_log::recordings::{ListedRecording, RecordingsFile};
    use cavalry_log::snapshots::{CONSENSUS_MODULE, ListedSnapshot, SnapshotsFile};
    use cavalry_shm::counters::generated::{
        CLUSTER_LOG_PURGE_POSITION, CLUSTER_LOG_RECORDING_ID, CLUSTER_ROLE,
        CLUSTER_SERVICE_SNAPSHOTS_PASSED_OVER, CLUSTER_SNAPSHOTS_PASSED_OVER,
    };

    let dir = TestDir::new("members-log");
    let (driver, mut client, after) = recorded(&dir, 1002, 100, false);
    // Recordings 1 to 4 beside the stopped recording 0, each of a stream of its own.
    let publications: Vec<_> = (0..4)
        .map(|n| {
            let stream_id = 1003 + n;
            let mut publication = client
                .add_exclusive_publication("cavalry:ipc", stream_id)
                .expect("a publication");
            let recording = client
                .start_recording("cavalry:ipc", stream_id)
                .expect("a recording");
            assert_eq!(recording.recording_id(), i64::from(n) + 1);
            wait("the offer goes through", || {
                publication.offer(b"one").is_ok()
            });
            (publication, recording)
        })
        .collect();
    let log_dir = dir.0.join("log");
    let record = |args: &[&str], with_log_dir: bool| {
        let mut command = cavalry();
        command
            .arg("record")
            .args(args)
            .arg("--dir")
            .arg(dir.0.join("driver"))
            // The default log directory is another than the driver's, for root too.
            .env_remove("USER")
            .env_remove("CAVALRY_LOG_DIR")
            .env("HOME", dir.0.join("home"))
            .env("XDG_DATA_HOME", dir.0.join("home"));
        if with_log_dir {
            command.arg("--log-dir").arg(&log_dir);
        }
        command.output().expect("runs")
    };
    let goes = |args: &[&str], with_log_dir: bool| {
        let out = record(args, with_log_dir);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{args:?}: {stderr}");
    };
    let refused = |args: &[&str], with_log_dir: bool, why: &str| {
        let out = record(args, with_log_dir);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{args:?} went through");
        assert!(
            stderr.contains("was not sent") && stderr.contains(why),
            "{args:?}: {stderr}"
        );
        assert!(
            stderr.contains("how-to/run-a-cluster.html#free-room-on-a-members-disk"),
            "{stderr}"
        );
    };

    // No member: as before, and with no log directory named.
    goes(&["--stop", "1"], false);
    goes(&["--delete", "1"], false);
    goes(&["--stop", "2"], true);

    // No member hosted and no log directory named, and the default one holds a member's
    // files: it is not the driver's, and nothing there is read (ADR 0234).
    let default_log_dir = dir.0.join("home/cavalry/log");
    std::fs::create_dir_all(&default_log_dir).expect("the default log directory");
    let lists_recording = |log_dir: &Path, recording_id| {
        RecordingsFile::open(log_dir, 1)
            .expect("the list")
            .write(
                0,
                [ListedRecording {
                    recording_id,
                    start_position: 0,
                }],
            )
            .expect("written");
    };
    lists_recording(&default_log_dir, 2);
    goes(&["--stop", "2"], false);
    // The driver's own holds a member's files, as after a start without the cluster's
    // keys: the command refuses, and names the directory it read.
    lists_recording(&log_dir, 3);
    refused(&["--stop", "3"], false, "this driver hosts no member now");
    refused(&["--stop", "3"], false, &log_dir.to_string_lossy());

    // A member: recordings 0 and 4 hold its log, and 2 and 3 are another program's.
    RecordingsFile::open(&log_dir, 1)
        .expect("the list")
        .write(
            0,
            [(0, 0), (4, 0)].map(|(recording_id, start_position)| ListedRecording {
                recording_id,
                start_position,
            }),
        )
        .expect("written");
    let gauges: Vec<_> = [
        (CLUSTER_ROLE, 2),
        (CLUSTER_LOG_RECORDING_ID, 4),
        (CLUSTER_LOG_PURGE_POSITION, 0),
        (CLUSTER_SNAPSHOTS_PASSED_OVER, 0),
    ]
    .into_iter()
    .map(|(type_id, value)| {
        let gauge = client
            .add_counter(type_id.0, &1i32.to_le_bytes(), "cluster 1")
            .expect("a counter");
        gauge.store_release(value).expect("stored");
        gauge
    })
    .collect();

    let part = "is part of cluster member 1's log";
    refused(&["--stop", "4"], true, part);
    refused(&["--truncate", "0", "--to", "3200"], true, part);
    refused(&["--purge", "0", "--before", "0"], true, part);
    refused(&["--delete", "0"], true, part);
    // With none named the command reads the driver's own, and says the same.
    refused(&["--stop", "4"], false, part);
    assert!(log_dir.join("0-0.rec").exists(), "nothing was cut");

    // In an election the member records no live log, and nothing proves the directory.
    gauges[1].store_release(-1).expect("stored");
    refused(&["--stop", "3"], true, "records no live log now");
    gauges[1].store_release(4).expect("stored");

    let of_the_service = client
        .add_counter(
            CLUSTER_SERVICE_SNAPSHOTS_PASSED_OVER.0,
            &1i32.to_le_bytes(),
            "cluster 1",
        )
        .expect("a counter");
    of_the_service.store_release(0).expect("stored");

    // Recordings 2 and 3 hold two snapshots of the member's. What `doctor` names goes by
    // the command, and what it leaves out does not.
    goes(&["--stop", "3"], true);
    let mut listed = SnapshotsFile::open(&log_dir, 1).expect("the list");
    for (recording_id, log_position) in [(2, 640), (3, 1280)] {
        listed
            .list(ListedSnapshot {
                recording_id,
                leadership_term_id: 0,
                term_base_log_position: 0,
                log_position,
                timestamp: 1,
                service_id: CONSENSUS_MODULE,
            })
            .expect("listed");
    }
    drop(listed);
    let said = cavalry()
        .arg("doctor")
        .arg("--dir")
        .arg(dir.0.join("driver"))
        .arg("--log-dir")
        .arg(&log_dir)
        .output()
        .expect("runs");
    let said = String::from_utf8_lossy(&said.stdout);
    let named: Vec<&str> = said
        .lines()
        .find(|line| line.contains("log-directory-snapshots"))
        .and_then(|line| line.split("by itself: ").nth(1)?.split(". While").next())
        .map(|numbers| numbers.split(", ").collect())
        .unwrap_or_default();
    assert_eq!(named, ["2"], "{said}");
    refused(&["--delete", "3"], true, "the newest of its state");
    for recording in named {
        goes(&["--delete", recording], true);
    }

    // Another program's, beside the member: as before.
    std::fs::remove_file(SnapshotsFile::path_in(&log_dir)).expect("removed");
    goes(&["--delete", "3"], true);
    // Not the member's first recording, though the member and its service need nothing of
    // it: both have snapshots at its end, and started from them. Another member can need it.
    gauges[2].store_release(after).expect("stored");
    refused(&["--delete", "0"], true, part);
    drop(of_the_service);
    assert!(log_dir.join("0-0.rec").exists(), "nothing was cut");

    drop(gauges);
    drop(publications);
    client.close().expect("closes");
    driver.close().expect("closes");
}

/// Loopback ports for this file's tests, counted out from 10000 to 19999 and never
/// tried: no socket is opened here to choose one.
///
/// This file's tests run at once, and most of them start child processes. On macOS a
/// socket is marked close-on-exec a moment after it is created, not as it is created,
/// so a child that another test starts in that moment keeps the socket, and with it
/// the port, for as long as the child lives. A test that bound a socket to find a
/// free port and dropped it could then find the port taken when its driver, or a
/// member of its cluster, came to bind it: `Address already in use`, code 4. A member
/// that cannot bind an endpoint stops, or never joins the log, and its election never
/// closes.
///
/// The range is below the ports an operating system gives a socket bound to port 0,
/// from 32768 on Linux and from 49152 on macOS, so no send socket of a driver is
/// given one of them, and apart from the 20000 to 31999 of `cavalry-raft`'s cluster
/// tests. Each port is given once in this process. The process id picks where the
/// count starts, through a hash that puts neighbouring ids far apart, so that two
/// test processes on one host seldom meet. A port another program holds is not seen
/// here: it shows as the bind's refusal, in the error of the test's own driver or in
/// the standard error of the member, which `Runs` prints.
fn loopback_ports(count: usize) -> Vec<u16> {
    use std::sync::atomic::{AtomicU32, Ordering};
    const FIRST: u32 = 10_000;
    const SPAN: u32 = 10_000;
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let count = u32::try_from(count).expect("a few ports");
    // In 64 bits, so that the product does not wrap.
    let start = u64::from(std::process::id()) * 2_654_435_761 % u64::from(SPAN);
    let start = u32::try_from(start).expect("below the span");
    let first = NEXT.fetch_add(count, Ordering::Relaxed);
    (0..count)
        .map(|port| u16::try_from(FIRST + (start + first + port) % SPAN).expect("below 20000"))
        .collect()
}

/// The value of a member's cluster counter named `name` in the driver directory `dir`,
/// read as `doctor` reads it, or `None` while the member has not added it.
fn cluster_counter(dir: &Path, name: &str) -> Option<i64> {
    let client = Cavalry::connect_to(dir).ok()?;
    let counters = client.counters();
    let value = (0..counters.capacity()).find_map(|id| {
        let record = counters.record(id).ok()??;
        // The label is the name, a space and the member id.
        let named = record
            .label()
            .strip_prefix(name)
            .is_some_and(|rest| rest.starts_with(' '));
        named.then(|| counters.read(id).ok())?
    });
    client.close().ok()?;
    value
}

/// The members a test started, each killed when the test ends before it stopped them:
/// a failed assertion would otherwise leave three drivers running after the test. When
/// the test failed, each member's standard error is printed with the failure, so that
/// the reason a member gave, a duty cycle's error among them, is in the test's output.
struct Runs(Vec<Child>);

impl Drop for Runs {
    fn drop(&mut self) {
        for (member, run) in self.0.iter_mut().enumerate() {
            let _ = run.kill();
            let _ = run.wait();
            if std::thread::panicking() {
                eprintln!("member {member}'s standard error:\n{}", stderr_of(run));
            }
        }
    }
}

/// `cluster.role` and `cluster.election_state` in `counters.toml`, by name: the
/// consensus module labels each of its counters with the counter's name and its
/// member id, and a name does not move when an id in that file does.
const CLUSTER_ROLE: &str = "cluster.role";
const CLUSTER_ELECTION_STATE: &str = "cluster.election_state";
const CLUSTER_LEADERSHIP_TERM_ID: &str = "cluster.leadership_term_id";

/// The counters of a member's election that say how far it went and what it met on
/// the way, by name: printed for each member when the election does not close in
/// time, so that a failure on a runner tells a start that took more than one ballot,
/// a failed election or a log image lost from one that waited on a single step.
const ELECTION_COUNTERS: [&str; 18] = [
    "cluster.election_state",
    "cluster.role",
    "cluster.leadership_term_id",
    "cluster.election_cause",
    "cluster.elections",
    "cluster.elections_failed",
    "cluster.candidacies",
    "cluster.ballots_lost",
    "cluster.votes_for",
    "cluster.votes_against",
    "cluster.votes_withheld",
    "cluster.voters_unheard",
    "cluster.leaders_withheld",
    "cluster.log_images_lost",
    "cluster.join_position_mismatches",
    "cluster.higher_terms_seen",
    "cluster.append_position",
    "cluster.commit_position",
];

/// How long a three-member start's elections may take in these tests, 30 s. A start
/// can take one leader heartbeat timeout and an election more, in two ways that end
/// by themselves. A follower handed a log image of a term its leader gave up, which
/// still lingers, waits out the leader heartbeat timeout, 10 s, for the image it asked
/// for, and fails its election (work item 510: 2 of 200 starts on a laptop, the slowest
/// 10,038 ms). A follower that took the term of a leader that has since given it up
/// waits out the same timeout for that leader's log before it canvasses again (work
/// item 512: 11.7 s in work item 510's measure). Both are left for after the beta (ADR
/// 0187). A bound of 10 s is the timeout itself, and it cannot tell a start that
/// settles after it from one that never does; 30 s says that a start did not settle.
const ELECTION_BOUND: Duration = Duration::from_secs(30);

/// The leader heartbeat timeout (`spec/cluster.md`, "Roles and the election"), the
/// cluster's own constant: a start that took longer is reported, though it passes.
const LEADER_HEARTBEAT_TIMEOUT: Duration =
    Duration::from_nanos(cavalry_proto::cluster::LEADER_HEARTBEAT_TIMEOUT_NS);

/// Each counter the election report reads is one `counters.toml` names, so that a
/// counter renamed there fails here, where it would print `None` in a failure's report.
#[test]
fn the_election_report_reads_counters_that_exist() {
    let counters = include_str!("../../../counters.toml");
    for name in ELECTION_COUNTERS {
        assert!(
            counters.contains(&format!("name = \"{name}\"")),
            "{name} is not in counters.toml"
        );
    }
}

/// Each member's counters of [`ELECTION_COUNTERS`], and the members string, whose ports
/// a member's error names.
fn election_report(dirs: &[TestDir], members: &str) -> String {
    let mut report = vec![format!("the members string: {members}")];
    for (member, dir) in dirs.iter().enumerate() {
        let counters: Vec<String> = ELECTION_COUNTERS
            .iter()
            .map(|name| format!("{name} {:?}", cluster_counter(&dir.0, name)))
            .collect();
        report.push(format!("member {member}: {}", counters.join(", ")));
    }
    report.join("\n")
}

/// Waits until `closed`, the members' elections closed, within [`ELECTION_BOUND`]. A
/// wait that took longer than the leader heartbeat timeout prints each member's
/// election counters and passes, so that a slow start is seen; one that reached the
/// bound fails with them.
fn wait_for_elections(
    what: &str,
    dirs: &[TestDir],
    members: &str,
    mut closed: impl FnMut() -> bool,
) {
    let began = Instant::now();
    while !closed() {
        assert!(
            began.elapsed() < ELECTION_BOUND,
            "{what} within {} s\n{}",
            ELECTION_BOUND.as_secs(),
            election_report(dirs, members)
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    if began.elapsed() > LEADER_HEARTBEAT_TIMEOUT {
        eprintln!(
            "{what} in {} ms, past the leader heartbeat timeout (work items 510 and 512):\n{}",
            began.elapsed().as_millis(),
            election_report(dirs, members)
        );
    }
}

#[test]
fn run_with_the_cluster_keys_starts_a_member_and_three_of_them_elect_a_leader() {
    let ports = loopback_ports(15);
    let members = (0..3)
        .map(|member| {
            let endpoints: Vec<String> = ports[member * 5..member * 5 + 5]
                .iter()
                .map(|port| format!("127.0.0.1:{port}"))
                .collect();
            format!("{member},{}", endpoints.join(","))
        })
        .collect::<Vec<_>>()
        .join("|");
    let dirs: Vec<TestDir> = (0..3)
        .map(|member| TestDir::new(&format!("cluster-{member}")))
        .collect();
    let start = |member: usize| {
        cavalry()
            .args(["run", "--dir", &dirs[member].arg()])
            .args(["--log-dir", &format!("{}-log", dirs[member].arg())])
            .env("CAVALRY_CLUSTER_MEMBERS", &members)
            .env("CAVALRY_CLUSTER_MEMBER_ID", member.to_string())
            .stderr(Stdio::piped())
            .spawn()
            .expect("run starts")
    };
    let mut runs = Runs((0..3).map(start).collect());
    for (member, run) in runs.0.iter_mut().enumerate() {
        wait_until_running(run, || {
            let mut c = cavalry();
            c.args(["doctor", "--dir", &dirs[member].arg()]);
            c
        });
    }
    // Every member's election closes, state 17, one member leading, role 2, whichever
    // the members elected, and the others following, role 0: read from each driver's
    // counters file.
    // A wait that fails says where each member's election stood and how it got there,
    // from the counters of `ELECTION_COUNTERS`, and the members string, whose ports a
    // member's error names; `Runs` then prints what each member's `run` wrote, and
    // each member's directory is kept on this host. Together they tell a member that
    // could not bind an endpoint from one whose leader closed without it, and a start
    // that took more than one ballot, or failed an election, from one that waited on
    // a single step. A start that took longer than the leader heartbeat timeout prints
    // the same report and passes (`ELECTION_BOUND`).
    wait_for_elections("every member's election closed", &dirs, &members, || {
        dirs.iter()
            .all(|dir| cluster_counter(&dir.0, CLUSTER_ELECTION_STATE) == Some(17))
    });
    let roles: Vec<Option<i64>> = dirs
        .iter()
        .map(|dir| cluster_counter(&dir.0, CLUSTER_ROLE))
        .collect();
    let mut sorted = roles.clone();
    sorted.sort_unstable();
    assert_eq!(
        sorted,
        [Some(0), Some(0), Some(2)],
        "one leader and two followers: {roles:?}"
    );
    // The term they elected in: 0, or one more for each ballot that was split.
    let follower = roles
        .iter()
        .position(|role| *role == Some(0))
        .expect("a follower");
    let term = cluster_counter(&dirs[follower].0, CLUSTER_LEADERSHIP_TERM_ID)
        .expect("the follower's term");
    assert!(term >= 0, "term {term}");
    let leader = roles
        .iter()
        .position(|role| *role == Some(2))
        .expect("a leader");

    // Doctor with the keys set as the members have them finds nothing wrong with them,
    // and explains the member.
    let output = cavalry()
        .args(["doctor", "--dir", &dirs[follower].arg()])
        .env("CAVALRY_CLUSTER_MEMBERS", &members)
        .env("CAVALRY_CLUSTER_MEMBER_ID", follower.to_string())
        .output()
        .expect("doctor runs");
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(!text.contains("FAIL cluster-member"), "{text}");
    // And says what the member is, who it follows and why its last election began,
    // from its own counters (ADR 0102; `docs/how-to/run-a-cluster.md`, step 4).
    assert!(
        text.contains("note cluster-member")
            && text.contains(&format!(
                "this driver is cluster member {follower}, a follower in term {term}, election \
                 closed"
            ))
            && text.contains(&format!(
                "; it follows member {leader}; its last election began because "
            )),
        "{text}"
    );
    // The leader follows no member, so after its positions its line says the cause alone.
    let output = cavalry()
        .args(["doctor", "--dir", &dirs[leader].arg()])
        .env("CAVALRY_CLUSTER_MEMBERS", &members)
        .env("CAVALRY_CLUSTER_MEMBER_ID", leader.to_string())
        .output()
        .expect("doctor runs");
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        text.contains("note cluster-member")
            && text.contains(&format!(
                "this driver is cluster member {leader}, the leader in term {term}, election \
                 closed"
            ))
            && text.contains("; its last election began because ")
            && !text.contains("it follows member"),
        "{text}"
    );
    // Every member's note ends with the members that its own string gives a vote to,
    // by their ids, so that the notes of all members show one started with another
    // string (ADR 0134), and then with the version of the cluster protocol the member
    // runs, from the gauge it stored when it started (ADR 0137).
    assert!(
        text.contains(
            "; its members string gives a vote to members 0, 1 and 2; it runs version 3 of \
             the cluster protocol, 0.3.0; see "
        ),
        "{text}"
    );

    // SIGTERM stops the member and then the driver, and the exit is clean.
    while let Some(run) = runs.0.pop() {
        let member = runs.0.len();
        let stderr = terminate(run);
        assert!(
            stderr.contains(&format!("cluster member {member} started")),
            "{stderr}"
        );
        // The start line names the two counters by the labels this test read them by,
        // in the file it read them from, and no command that does not show them.
        assert!(
            stderr.contains(&format!(
                "the counters labelled `{CLUSTER_ROLE} {member}` and \
                 `{CLUSTER_ELECTION_STATE} {member}` in {}",
                dirs[member].0.join("counters").display()
            )),
            "{stderr}"
        );
        assert!(
            stderr.contains(cavalry_proto::doc_url!("reference/counters")),
            "{stderr}"
        );
        // And the command that reads them for the operator, which the test ran above.
        assert!(
            stderr.contains(
                "`cavalry doctor` explains the member from them in its `cluster-member` note"
            ),
            "{stderr}"
        );
        assert!(stderr.contains("closed;"), "{stderr}");
    }

    // Each member starts again on the log directory it had (ADR 0108): the three
    // elect a leader again, in a term above the one they held, since each kept its
    // record of terms and its vote, and SIGTERM closes each cleanly.
    let mut runs = Runs((0..3).map(start).collect());
    for (member, run) in runs.0.iter_mut().enumerate() {
        wait_until_running(run, || {
            let mut c = cavalry();
            c.args(["doctor", "--dir", &dirs[member].arg()]);
            c
        });
    }
    wait_for_elections(
        "every member's election closed again in a later term",
        &dirs,
        &members,
        || {
            dirs.iter().all(|dir| {
                cluster_counter(&dir.0, CLUSTER_ELECTION_STATE) == Some(17)
                    && cluster_counter(&dir.0, CLUSTER_LEADERSHIP_TERM_ID)
                        .is_some_and(|again| again > term)
            })
        },
    );
    let mut roles: Vec<Option<i64>> = dirs
        .iter()
        .map(|dir| cluster_counter(&dir.0, CLUSTER_ROLE))
        .collect();
    roles.sort_unstable();
    assert_eq!(
        roles,
        [Some(0), Some(0), Some(2)],
        "one leader and two followers"
    );
    while let Some(run) = runs.0.pop() {
        let member = runs.0.len();
        let stderr = terminate(run);
        assert!(
            stderr.contains(&format!("cluster member {member} started")),
            "{stderr}"
        );
        assert!(stderr.contains("closed;"), "{stderr}");
    }
    for dir in &dirs {
        let _ = std::fs::remove_dir_all(format!("{}-log", dir.arg()));
    }
}

#[test]
fn one_cluster_key_without_the_other_stops_run_and_fails_doctor() {
    let dir = TestDir::new("cluster-keys");
    let output = cavalry()
        .args(["run", "--dir", &dir.arg()])
        .env("XDG_DATA_HOME", dir.arg())
        .env("CAVALRY_CLUSTER_MEMBER_ID", "1")
        .output()
        .expect("runs");
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("CAVALRY_CLUSTER_MEMBER_ID is set and CAVALRY_CLUSTER_MEMBERS is not"),
        "{stderr}"
    );
    assert!(
        stderr.contains(cavalry_proto::doc_url!(
            "reference/config",
            "clustermembers"
        )),
        "{stderr}"
    );
    assert!(!dir.0.exists(), "nothing was started");

    // Doctor names the key that is wrong, and a members string the protocol refuses.
    let output = cavalry()
        .args(["doctor", "--dir", &dir.arg()])
        .env("CAVALRY_CLUSTER_MEMBERS", "0,127.0.0.1:9000")
        .env("CAVALRY_CLUSTER_MEMBER_ID", "0")
        .output()
        .expect("doctor runs");
    assert_eq!(output.status.code(), Some(1));
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("FAIL cluster-members"), "{text}");
    assert!(text.contains("members-grammar"), "{text}");

    // A member id that is not a whole number is refused before anything starts.
    let output = cavalry()
        .args(["run", "--dir", &dir.arg()])
        .env("CAVALRY_CLUSTER_MEMBER_ID", "two")
        .output()
        .expect("runs");
    assert_ne!(output.status.code(), Some(0));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("CAVALRY_CLUSTER_MEMBER_ID is `two`"),
        "{stderr}"
    );
    assert!(stderr.contains("or -1 for no member"), "{stderr}");
    assert!(!dir.0.exists(), "nothing was started");
}

/// A cluster member whose start fails stops `cavalry run`, which closes the driver,
/// and the member, which never ran, counted nothing of its own. `cavalry run` counts
/// the refusal in the driver's `run.member_refused` before it closes, so `cavalry
/// doctor` names it from the directory the closed driver left, with where the reason
/// was printed and what to do (work item 472). The refusal here is a member id the
/// members string does not hold, which the consensus module refuses before it binds
/// anything.
#[test]
fn a_member_whose_start_is_refused_stops_run_and_doctor_names_it() {
    let dir = TestDir::new("cluster-refused");
    let log_dir = TestDir::new("cluster-refused-log");
    let output = cavalry()
        .args(["run", "--dir", &dir.arg(), "--log-dir", &log_dir.arg()])
        .env(
            "CAVALRY_CLUSTER_MEMBERS",
            "0,127.0.0.1:9000,127.0.0.1:9001,127.0.0.1:9002,127.0.0.1:9003,127.0.0.1:9004",
        )
        .env("CAVALRY_CLUSTER_MEMBER_ID", "5")
        .output()
        .expect("runs");
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("cavalry run: member refused ("), "{stderr}");
    assert!(
        !stderr.contains("run.member_refused could not be written"),
        "{stderr}"
    );

    let output = cavalry()
        .args(["doctor", "--dir", &dir.arg()])
        .output()
        .expect("doctor runs");
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("WARN run.member_refused"), "{text}");
    assert!(
        text.contains(
            "run.member_refused is 1: `cavalry run` stopped this driver because its cluster \
             member's start failed"
        ),
        "{text}"
    );
    assert!(
        text.contains("`cavalry run: member refused (`")
            && text.contains(cavalry_proto::doc_url!("how-to/run-a-cluster"))
            && text.contains("start `cavalry run` again"),
        "where the reason is and what to do: {text}"
    );
}

#[test]
fn a_member_id_of_minus_one_written_out_is_no_member() {
    // The id's default, -1, written into a unit file, is no member: without a members
    // string `run` starts a driver in no cluster, as with the key unset.
    let dir = TestDir::new("cluster-no-member");
    let log_dir = TestDir::new("cluster-no-member-log");
    let mut run = cavalry()
        .args(["run", "--dir", &dir.arg(), "--log-dir", &log_dir.arg()])
        .env("CAVALRY_CLUSTER_MEMBER_ID", "-1")
        .stderr(Stdio::piped())
        .spawn()
        .expect("run starts");
    let text = wait_until_running(&mut run, || {
        let mut c = cavalry();
        c.args(["doctor", "--dir", &dir.arg(), "--log-dir", &log_dir.arg()])
            .env("CAVALRY_CLUSTER_MEMBER_ID", "-1");
        c
    });
    assert!(!text.contains("cluster-member"), "{text}");
    let stderr = terminate(run);
    assert!(!stderr.contains("cluster member"), "{stderr}");
    assert!(stderr.contains("closed;"), "{stderr}");

    // With a members string, -1 is the id left out, and `run` says so before anything
    // starts.
    let other = TestDir::new("cluster-no-member-other");
    let output = cavalry()
        .args(["run", "--dir", &other.arg(), "--log-dir", &log_dir.arg()])
        .env(
            "CAVALRY_CLUSTER_MEMBERS",
            "0,127.0.0.1:9000,127.0.0.1:9001,127.0.0.1:9002,127.0.0.1:9003,127.0.0.1:9004",
        )
        .env("CAVALRY_CLUSTER_MEMBER_ID", "-1")
        .output()
        .expect("runs");
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(
            "CAVALRY_CLUSTER_MEMBERS is set and CAVALRY_CLUSTER_MEMBER_ID is unset or -1, no \
             member"
        ),
        "{stderr}"
    );
    // The page it names is the missing key's, as doctor's finding names it.
    assert!(
        stderr.contains(cavalry_proto::doc_url!(
            "reference/config",
            "clustermemberid"
        )),
        "{stderr}"
    );
    assert!(!other.0.exists(), "nothing was started");
}

/// `cavalry snapshot` asks the member that leads for a snapshot and prints the log
/// position once that member lists it; every member then lists a snapshot at that
/// position. Beside a follower it asks nothing and names the leader, and on a driver
/// that hosts no member it says so (`spec/cluster.md`, "The control toggle"; ADR
/// 0147).
#[test]
fn snapshot_asks_the_leader_names_it_beside_a_follower_and_finds_no_member_on_a_plain_driver() {
    const CLUSTER_SNAPSHOT_POSITION: &str = "cluster.snapshot_position";
    const CLUSTER_SNAPSHOT_ACTIONS: &str = "cluster.snapshot_actions";

    let ports = loopback_ports(15);
    let members = (0..3)
        .map(|member| {
            let endpoints: Vec<String> = ports[member * 5..member * 5 + 5]
                .iter()
                .map(|port| format!("127.0.0.1:{port}"))
                .collect();
            format!("{member},{}", endpoints.join(","))
        })
        .collect::<Vec<_>>()
        .join("|");
    let dirs: Vec<TestDir> = (0..3)
        .map(|member| TestDir::new(&format!("snapshot-{member}")))
        .collect();
    let start = |member: usize| {
        cavalry()
            .args(["run", "--dir", &dirs[member].arg()])
            .args(["--log-dir", &format!("{}-log", dirs[member].arg())])
            .env("CAVALRY_CLUSTER_MEMBERS", &members)
            .env("CAVALRY_CLUSTER_MEMBER_ID", member.to_string())
            .stderr(Stdio::piped())
            .spawn()
            .expect("run starts")
    };
    let mut runs = Runs((0..3).map(start).collect());
    for (member, run) in runs.0.iter_mut().enumerate() {
        wait_until_running(run, || {
            let mut c = cavalry();
            c.args(["doctor", "--dir", &dirs[member].arg()]);
            c
        });
    }
    wait_for_elections("every member's election closed", &dirs, &members, || {
        dirs.iter()
            .all(|dir| cluster_counter(&dir.0, CLUSTER_ELECTION_STATE) == Some(17))
    });
    let leader = dirs
        .iter()
        .position(|dir| cluster_counter(&dir.0, CLUSTER_ROLE) == Some(2))
        .expect("one member leads");
    let follower = (leader + 1) % 3;
    let snapshot = |dir: &TestDir| {
        cavalry()
            .args(["snapshot", "--dir", &dir.arg()])
            .output()
            .expect("snapshot runs")
    };

    // Beside a follower: nothing is asked, and the message names the leader.
    let refused = snapshot(&dirs[follower]);
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert_eq!(refused.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.starts_with(&format!(
            "cavalry snapshot: member {follower} does not lead, so nothing was asked: member \
             {leader} leads. Run `cavalry snapshot` on member {leader}'s host"
        )) && stderr.trim_end().ends_with(concat!(
            "; see ",
            cavalry_proto::doc_url!("how-to/ask-for-a-snapshot", "when-it-does-not-work")
        )),
        "{stderr}"
    );
    for dir in &dirs {
        assert_eq!(cluster_counter(&dir.0, CLUSTER_SNAPSHOT_ACTIONS), Some(0));
        assert_eq!(
            cluster_counter(&dir.0, "cluster.control_toggle"),
            None,
            "no request was added beside a member that does not lead"
        );
    }

    // Beside the leader: one action, and the position it prints is the one every
    // member lists its snapshot at.
    let asked = snapshot(&dirs[leader]);
    let stdout = String::from_utf8_lossy(&asked.stdout);
    assert_eq!(
        asked.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&asked.stderr)
    );
    let position: i64 = stdout
        .strip_prefix(&format!(
            "member {leader} lists a snapshot of log position "
        ))
        .and_then(|rest| rest.split(':').next())
        .and_then(|position| position.parse().ok())
        .unwrap_or_else(|| panic!("the command prints the position: {stdout}"));
    assert!(position > 0, "{stdout}");
    assert_eq!(
        cluster_counter(&dirs[leader].0, CLUSTER_SNAPSHOT_POSITION),
        Some(position),
        "the leader lists its snapshot before the command returns"
    );
    wait("every member lists the snapshot", || {
        dirs.iter()
            .all(|dir| cluster_counter(&dir.0, CLUSTER_SNAPSHOT_POSITION) == Some(position))
    });
    assert_eq!(
        cluster_counter(&dirs[leader].0, CLUSTER_SNAPSHOT_ACTIONS),
        Some(1)
    );
    // The command's toggle is gone: the driver frees it once it has taken the
    // command's remove, or its close.
    wait("the command's toggle is gone", || {
        cluster_counter(&dirs[leader].0, "cluster.control_toggle").is_none()
    });

    // A second request is a second snapshot, one entry later.
    let again = snapshot(&dirs[leader]);
    assert_eq!(
        again.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&again.stderr)
    );
    assert_eq!(
        cluster_counter(&dirs[leader].0, CLUSTER_SNAPSHOT_ACTIONS),
        Some(2)
    );
    assert!(
        cluster_counter(&dirs[leader].0, CLUSTER_SNAPSHOT_POSITION) > Some(position),
        "a later position"
    );

    while let Some(run) = runs.0.pop() {
        terminate(run);
    }
    for dir in &dirs {
        let _ = std::fs::remove_dir_all(format!("{}-log", dir.arg()));
    }

    // A driver that hosts no member: nobody to ask.
    let plain = TestDir::new("snapshot-plain");
    let mut run = cavalry()
        .args(["run", "--dir", &plain.arg()])
        .args(["--log-dir", &format!("{}-log", plain.arg())])
        .stderr(Stdio::piped())
        .spawn()
        .expect("run starts");
    wait_until_running(&mut run, || {
        let mut c = cavalry();
        c.args(["doctor", "--dir", &plain.arg()]);
        c
    });
    let nobody = snapshot(&plain);
    let stderr = String::from_utf8_lossy(&nobody.stderr);
    assert_eq!(nobody.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.starts_with("cavalry snapshot: the driver in ")
            && stderr.contains("hosts no cluster member, so there is nobody to ask"),
        "{stderr}"
    );
    terminate(run);
    let _ = std::fs::remove_dir_all(format!("{}-log", plain.arg()));
}

/// Every command of Cavalry that `text` prints between backquotes, as its arguments.
fn printed_commands(text: &str) -> Vec<Vec<String>> {
    text.split('`')
        .skip(1)
        .step_by(2)
        .filter_map(|command| command.strip_prefix("cavalry "))
        .map(|arguments| arguments.split_whitespace().map(str::to_string).collect())
        .collect()
}

/// A shell whose own driver directory and default log directory are `own`'s, and whose
/// environment names cluster member `member` of `members`, when one is given: `args` typed
/// into it.
fn typed(own: &TestDir, member: Option<(&str, usize)>, args: &[String]) -> Command {
    let mut command = cavalry();
    command
        .env("CAVALRY_DIR", own.0.join("driver"))
        .env_remove("CAVALRY_LOG_DIR")
        .env("XDG_DATA_HOME", own.0.join("data"))
        .args(args);
    if let Some((members, id)) = member {
        command
            .env("CAVALRY_CLUSTER_MEMBERS", members)
            .env("CAVALRY_CLUSTER_MEMBER_ID", id.to_string());
    }
    command
}

fn said(out: &std::process::Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// A members string of three, on ports of its own.
fn three_members() -> String {
    let ports = loopback_ports(15);
    (0..3)
        .map(|member| {
            let endpoints: Vec<String> = ports[member * 5..member * 5 + 5]
                .iter()
                .map(|port| format!("127.0.0.1:{port}"))
                .collect();
            format!("{member},{}", endpoints.join(","))
        })
        .collect::<Vec<_>>()
        .join("|")
}

/// Member `id` of `members`, started as the page on running a cluster starts it: its two
/// directories by their flags.
fn start_member_on(members: &str, id: usize, dir: &Path, log: &Path) -> Child {
    let mut run = cavalry()
        .arg("run")
        .arg("--dir")
        .arg(dir)
        .arg("--log-dir")
        .arg(log)
        .env("CAVALRY_CLUSTER_MEMBERS", members)
        .env("CAVALRY_CLUSTER_MEMBER_ID", id.to_string())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run starts");
    wait_until_running(&mut run, || {
        let mut doctor = cavalry();
        doctor.arg("doctor").arg("--dir").arg(dir);
        doctor
    });
    run
}

fn until(what: &str, seconds: u64, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    while !done() {
        assert!(Instant::now() < deadline, "{what} within {seconds} s");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// `cavalry doctor` prints the command that starts a driver again for one that closed. Typed
/// as printed, in the shell that names a cluster member and whose own directories are others,
/// it starts the member on the log directory that the member had (work item 941). Printed
/// with no directory, it started the member on an empty log there, and the cluster then
/// committed an entry that neither of the logs holds which its members went back to.
#[test]
fn the_start_that_doctor_prints_starts_a_member_on_the_log_it_had() {
    let members = three_members();
    let dirs: Vec<TestDir> = (0..3)
        .map(|member| TestDir::new(&format!("941-run-{member}")))
        .collect();
    let own = TestDir::new("941-run-shell");
    let driver = |member: usize| dirs[member].0.join("driver");
    let log = |member: usize| dirs[member].0.join("log");
    let mut runs = Runs(
        (0..3)
            .map(|member| start_member_on(&members, member, &driver(member), &log(member)))
            .collect(),
    );
    let closed = |dir: &Path| cluster_counter(dir, CLUSTER_ELECTION_STATE) == Some(17);
    until("the first election closes", 60, || {
        (0..3).all(|member| closed(&driver(member)))
    });
    let stopped = (0..3)
        .find(|member| cluster_counter(&driver(*member), CLUSTER_ROLE) != Some(2))
        .expect("a follower");

    terminate(runs.0.remove(stopped));
    let doctor = cavalry()
        .arg("doctor")
        .arg("--dir")
        .arg(driver(stopped))
        .output()
        .expect("doctor runs");
    let text = said(&doctor);
    let run = printed_commands(&text)
        .into_iter()
        .find(|command| command[0] == "run")
        .unwrap_or_else(|| panic!("doctor prints a run: {text}"));
    runs.0.push(
        typed(&own, Some((&members, stopped)), &run)
            .stderr(Stdio::piped())
            .spawn()
            .expect("run starts"),
    );
    let elsewhere = own.0.join("driver");
    until("the member runs", 60, || {
        closed(&driver(stopped)) || closed(&elsewhere)
    });
    assert!(
        !elsewhere.exists() && !own.0.join("data").exists(),
        "`cavalry {}` started member {stopped} on the shell's own directories",
        run.join(" ")
    );
    let again = cavalry()
        .arg("doctor")
        .arg("--dir")
        .arg(driver(stopped))
        .output()
        .expect("doctor runs");
    let text = said(&again);
    assert!(
        text.contains(&format!(
            "the driver records into {}",
            log(stopped).display()
        )),
        "{text}"
    );
}

/// Draft, work item 941: what the printed command leads to, with every log looked at. A member that was started with its directories as flags has
/// stopped. `cavalry doctor --dir <its driver directory>` says to start a driver with
/// `cavalry run`. Typed as printed in the shell that names the member, it is to start the
/// member on the log directory it has, or not at all.
#[test]
fn the_run_that_doctor_prints_starts_a_member_on_no_other_log() {
    let members = three_members();
    let dirs: Vec<TestDir> = (0..3)
        .map(|member| TestDir::new(&format!("941-long-{member}")))
        .collect();
    let own = TestDir::new("941-long-shell");
    let driver = |member: usize| dirs[member].0.join("driver");
    let log = |member: usize| dirs[member].0.join("log");
    let mut runs: Vec<Option<Child>> = (0..3)
        .map(|member| {
            Some(start_member_on(
                &members,
                member,
                &driver(member),
                &log(member),
            ))
        })
        .collect();
    let closed = |dir: &Path| cluster_counter(dir, CLUSTER_ELECTION_STATE) == Some(17);
    until("the first election closes", 60, || {
        (0..3).all(|m| closed(&driver(m)))
    });
    let leader = (0..3)
        .find(|m| cluster_counter(&driver(*m), CLUSTER_ROLE) == Some(2))
        .expect("a leader");
    let (stopped, third) = ((leader + 1) % 3, (leader + 2) % 3);

    terminate(runs[stopped].take().expect("runs"));
    let doctor = cavalry()
        .arg("doctor")
        .arg("--dir")
        .arg(driver(stopped))
        .output()
        .expect("doctor runs");
    let text = said(&doctor);
    let run = printed_commands(&text)
        .into_iter()
        .find(|command| command[0] == "run")
        .unwrap_or_else(|| panic!("doctor prints a run: {text}"));
    eprintln!("doctor printed: cavalry {}", run.join(" "));

    let mut again = typed(&own, Some((&members, stopped)), &run)
        .stderr(Stdio::piped())
        .spawn()
        .expect("run starts");
    let elsewhere = own.0.join("driver");
    until("the member runs somewhere, or its start ended", 30, || {
        closed(&elsewhere)
            || closed(&driver(stopped))
            || again.try_wait().expect("try_wait").is_some()
    });
    if !closed(&elsewhere) {
        let _ = again.kill();
        let _ = again.wait();
        for run in runs.into_iter().flatten() {
            terminate(run);
        }
        return;
    }
    let second = own.0.join("data").join("cavalry").join("log");
    eprintln!(
        "member {stopped} runs in {} on the log directory {}, whose terms file is there: {}; \
         the log it had is in {}",
        elsewhere.display(),
        second.display(),
        second.join("cluster-terms").exists() || second.read_dir().is_ok(),
        log(stopped).display()
    );

    // What that leads to. The third member stops; the leader and the member on its second
    // log commit an entry, the one that a request for a snapshot makes.
    terminate(runs[third].take().expect("runs"));
    let before = cluster_counter(&driver(leader), "cluster.commit_position").expect("a commit");
    let asked = cavalry()
        .arg("snapshot")
        .arg("--dir")
        .arg(driver(leader))
        .output()
        .expect("snapshot runs");
    eprintln!("with the third member stopped: {}", said(&asked).trim());
    assert!(asked.status.success(), "{}", said(&asked));
    let committed = cluster_counter(&driver(leader), "cluster.commit_position").expect("a commit");
    until("the member on its second log has the entry", 10, || {
        cluster_counter(&elsewhere, "cluster.commit_position") == Some(committed)
    });
    // The entry, by what follows its frame's header: the frame is copied from log to log with
    // another session id, and the entry with its instant is not changed.
    let first = std::fs::read(log(leader).join("0-0.rec")).expect("the leader's log");
    let (from, to) = (before as usize, committed as usize);
    let length = u32::from_le_bytes(first[from..from + 4].try_into().expect("a length")) as usize;
    assert!(from + length <= to, "{from} + {length} <= {to}");
    let entry = first[from + 32..from + length].to_vec();
    let holds = |directory: &Path| {
        std::fs::read_dir(directory)
            .expect("a log directory")
            .filter_map(|file| file.ok().map(|file| file.path()))
            .filter(|path| path.extension().is_some_and(|extension| extension == "rec"))
            .filter(|path| {
                let bytes = std::fs::read(path).expect("a recording");
                bytes[..bytes.len().min(1 << 16)]
                    .windows(entry.len())
                    .any(|window| window == entry)
            })
            .map(|path| {
                path.file_name()
                    .expect("a name")
                    .to_string_lossy()
                    .into_owned()
            })
            .collect::<Vec<_>>()
    };
    let logs = |when: &str| {
        eprintln!(
            "the recordings that hold the entry, {when}: the old leader's log {:?}, member \
             {stopped}'s first log {:?}, its second log {:?}, member {third}'s log {:?}",
            holds(&log(leader)),
            holds(&log(stopped)),
            holds(&second),
            holds(&log(third))
        );
    };
    logs("once it was committed");
    // The leader's host is lost. The person sees the second log and starts the member where
    // it was before, and the third member starts again.
    terminate(runs[leader].take().expect("runs"));
    terminate(again);
    let back = start_member_on(&members, stopped, &driver(stopped), &log(stopped));
    let other = start_member_on(&members, third, &driver(third), &log(third));
    // A member whose first election has not closed canvasses for 60 s before it goes on
    // without the members that it has not heard (`spec/cluster.md`, startup canvass timeout).
    let mut lost = None;
    let deadline = Instant::now() + Duration::from_secs(150);
    while Instant::now() < deadline {
        let leads = [stopped, third]
            .into_iter()
            .find(|m| closed(&driver(*m)) && cluster_counter(&driver(*m), CLUSTER_ROLE) == Some(2));
        if let Some(leads) = leads {
            let now = cluster_counter(&driver(leads), "cluster.commit_position");
            lost = Some((leads, now));
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    eprintln!(
        "committed before: {committed}; then, with the old leader gone, (leader, its commit \
         position): {lost:?}"
    );
    logs("with the new leader");
    // The old leader's host comes back, and its member starts on its own log.
    let old = start_member_on(&members, leader, &driver(leader), &log(leader));
    let deadline = Instant::now() + Duration::from_secs(90);
    while Instant::now() < deadline && !closed(&driver(leader)) {
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_secs(3));
    eprintln!(
        "the old leader is back: (member, election closed, role, commit position) {:?}",
        [leader, stopped, third].map(|m| (
            m,
            closed(&driver(m)),
            cluster_counter(&driver(m), CLUSTER_ROLE),
            cluster_counter(&driver(m), "cluster.commit_position")
        ))
    );
    logs("with the old leader back");
    terminate(old);
    terminate(back);
    terminate(other);
    logs("with every member stopped");
    panic!("the printed command started member {stopped} on another log directory than its own");
}
