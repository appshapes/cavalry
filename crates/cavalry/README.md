# cavalry

The one crate users touch (ADR 0002). Not on the data plane: it holds re-exports and the
binary's `main`.

## What this does

- `cargo add cavalry` gives the client API, `cavalry::Cavalry`, `Publication` and
  `Subscription`, re-exported from `cavalry-client`, and an embeddable driver,
  `cavalry::Driver`, re-exported from `cavalry-driver` with its `IdleStrategy`, with
  `Idler`, a strategy with the state of its backoff, for a duty cycle the program
  runs itself, and with
  `DriverThread` and `ThreadStart`, the hook `Driver::start_with_threads` takes, so a
  program can run with no separate daemon and can pin the driver's threads with no
  second dependency. One shared driver per host, `cavalry run`, is the production shape
  and the ten-minute path's; `examples/quickstart.rs` is that path's program, and
  `just quickstart` runs it end to end; `examples/replay-check.rs` is the replay gate's
  program, which `just replay-check` runs, and `examples/cluster-replay-check.rs` is
  the same gate's program for a cluster: three members in one process, each with a
  service beside it, whose recordings the gate replays and compares with each other
  and with what the services read; and `examples/cluster-timers-check.rs` is its
  program for a service's timers: three members whose programs schedule timers,
  through a start from a snapshot and a leader's stop, and what each program and a
  replay from position 0 were handed, which the gate compares. `examples/cluster-service.rs` is a service on its
  own: it prints each entry of the committed log of the member whose driver it is
  given (`docs/how-to/read-the-committed-log.md`). `examples/adder-service.rs` and
  `examples/adder-client.rs` are the cluster tutorial's two programs, a service that
  keeps a total and answers its sessions, and a client that sends it numbers
  (`docs/tutorials/run-a-cluster.md`); `just quickstart` runs that page's path too.
- `cavalry::cluster` is a cluster member's consensus module, re-exported from
  `cavalry-raft`: `ConsensusModule` replicates the cluster's log across drivers and
  commits it at a quorum, as a client of the driver beside it (ADR 0063).
- `cargo install cavalry` gives the `cavalry` binary: `run` starts a driver and stops
  it on Ctrl-C or SIGTERM, leaving the directory for `doctor`; with
  `CAVALRY_CLUSTER_MEMBERS`, the cluster's members string, and
  `CAVALRY_CLUSTER_MEMBER_ID`, this host's id in it, the driver is that member of the
  cluster: `run` starts the member's consensus module on a thread of its own, stops it
  before the driver, and refuses one key without the other. When the member cannot go
  on, its duty cycle failing for 10 s on end or its thread panicking, `run` gives it
  up at once, counts that in the driver's `run.member_given_up`, closes the driver
  and exits 1, and `doctor` reports the count from the directory the driver left. A
  member whose start fails is counted in `run.member_refused` the same way;
  `doctor` explains the
  driver from its counters and exits 0 when no check failed, listing every recording's
  two positions and, on a driver that is a cluster member, what the member is and
  what it waits for; `record <stream id>` records a stream's live publication to the durable
  log, `record --stop <id>` stops it (ADR 0025), and `record --truncate <id> --to <point>`,
  `--purge <id> --before <point>` and `--delete <id>` cut, purge and delete a stopped
  one (ADR 0031), and refuse it where the command can see that the recording is of a
  cluster member's log, or of a snapshot that the member's next start can need (ADR 0213,
  ADR 0215); `replay --recording <id> --from
  <position or instant>` plays a recording back into a subscription of its own and prints
  one line per message, the position from the frame's header and the body, from a
  position or an instant the time index resolves, to `--to` or the recording's extent,
  or `--follow`ing a live recording to its stop, and exits 1 naming the positions it did
  not print when the replay's log went before it had read to the end (ADR 0030), or,
  with `--channel <uri>` naming a `cavalry:udp` channel and `--stream <id>`, plays it to
  a subscriber on that channel's endpoint, on this host or another, and prints the
  summary alone, exit 1 when no subscriber answered (ADR 0043); `snapshot` asks the
  cluster member on the driver, which must lead its cluster, for a snapshot, and
  prints the snapshot's log position once that member lists its own, exit 1 with
  what to do when the member does not lead, names the leader when there is one, or
  lists no snapshot within 10 s
  ([Ask a cluster for a snapshot](../../docs/how-to/ask-for-a-snapshot.md); ADR 0147);
  `cavalry::index` is the lookup behind an instant; `console` arrives with its feature.
- Control-plane and command-line dependencies sit behind the `cli` feature, on by
  default so that `cargo install cavalry` needs no flag. `cargo add cavalry --no-
  default-features` is the lean library build; it skips the binary and `doctor`.
- Needs no arguments and no configuration: the directory is
  `spec/client-protocol.md`'s default, `/dev/shm/cavalry-<user>` on Linux and
  `<tmp>/cavalry-<user>` elsewhere, the log directory is `~/.local/share/cavalry/log`,
  and the conductor backs off when idle. Three keys of `config.toml` change that:
  `--dir <path>` on every command, or `CAVALRY_DIR`; `--log-dir <path>` on `run`,
  or `CAVALRY_LOG_DIR`, while `doctor`, `record` and `replay` read the running driver's own
  log directory without it (ADR 0234); and `CAVALRY_CONDUCTOR_IDLE_STRATEGY`, `backoff`,
  `yield` or `busy-spin`. Two more make the driver a cluster member, as the bullet on
  `run` says: `CAVALRY_CLUSTER_MEMBERS` and `CAVALRY_CLUSTER_MEMBER_ID`, which have no
  flag and are set together; a member id of −1 is the key unset. Where a key has a
  flag, the flag wins over the variable, and a value a key does not take exits 2
  before anything starts, saying what to do. Every key is in
  `docs/reference/config.md` with its
  `why_not_default` and its `doctor` check (invariant 5; ADR 0020), and
  `cavalry::config` is the reader behind them.

## What it must never do

- Grow logic of its own. `src/lib.rs` holds only `pub use` re-exports, and `just lint`
  fails on anything else (ADR 0002). Code belongs in the crate it is about and is re-
  exported here; `src/main.rs` only parses the command and calls that code.
- Need configuration to work. Zero configuration is the primary supported configuration:
  `cavalry` with no arguments works on a laptop and on a cloud VM (invariant 5). A new
  configuration key needs a written reason why the default cannot be right, and a
  `doctor` check that fires when it is set wrong.
- Carry a knob that exists to make a benchmark pass.
- Exit 0 while it does nothing. No command prints the usage and exits 2; a command
  that is not built says so and exits non-zero.

## Example

An embedded driver, examined by `doctor` while it runs and after it has closed. This
is the crate's doctest.

```rust
use cavalry::{Driver, DriverError, doctor};

fn main() -> Result<(), DriverError> {
    let dir = std::env::temp_dir().join(format!("cavalry-readme-{}", std::process::id()));
    let log_dir = std::env::temp_dir().join(format!("cavalry-readme-{}-log", std::process::id()));
    let driver = Driver::start(&dir, &log_dir)?;

    // While it runs, doctor finds a fresh heartbeat and nothing to fix.
    let report = doctor::examine(&dir);
    assert!(report.ok(), "{report}");
    assert!(report.findings.iter().any(|f| f.check == "driver-heartbeat" && f.message.contains("is running")));

    // After it closes, doctor finds the heartbeat at -1 and says what to do.
    driver.close()?;
    let report = doctor::examine(&dir);
    assert!(!report.ok());
    assert_eq!(report.exit_code(), 1);
    assert!(report.findings[0].message.contains("closed"));
    println!("{report}");
    std::fs::remove_dir_all(&dir).ok();
    std::fs::remove_dir_all(&log_dir).ok();
    Ok(())
}
```

Running it prints the second report, failures first; on Linux the host checks may add
warnings after the failure:

```text
cavalry doctor: /tmp/cavalry-readme-4242, checks run: 14
  FAIL driver-heartbeat       the driver that made /tmp/cavalry-readme-4242 (pid 4242) closed; its counters below are the last it wrote; start it again with `cavalry run --dir /tmp/cavalry-readme-4242 --log-dir /tmp/cavalry-readme-4242-log`; see https://appshapes.github.io/cavalry/0.1.0/how-to/run-the-driver.html#start-a-driver-again
  note driver-directory-backing whether /tmp/cavalry-readme-4242 is in memory cannot be read on this host: on macOS the directory is on disk, the best the default can do there; on Linux the default is a tmpfs, /dev/shm; see https://appshapes.github.io/cavalry/0.1.0/reference/config.html#dir
  1 failed, 0 warnings
```

## What to read next

- [Run a driver and read doctor](../../docs/how-to/run-the-driver.md), the how-to for
  the binary, [Record a stream](../../docs/how-to/record-a-stream.md) and
  [Replay a recording](../../docs/how-to/replay-a-recording.md), the how-tos for
  `record` and `replay`, and [`spec/client-protocol.md`](../../spec/client-protocol.md),
  the directory, the commands and the events it keeps.
- [Configuration](../../docs/reference/config.md), every key with its environment
  variable and its doctor check, and how one is set, and
  [ADR 0020](../../docs/decisions/0020-configure-by-environment-variable.md), why by
  environment variable.
- [`cavalry-driver`](../cavalry-driver/README.md), the driver behind `run`, and
  [`cavalry-control`](../cavalry-control/README.md), the checks behind `doctor`.
- [ADR 0002](../../docs/decisions/0002-one-crate-named-cavalry.md), why this is the one
  crate, and [ADR 0007](../../docs/decisions/0007-build-ipc-pub-sub-first.md), the
  slice the binary is the fourth feature of.
