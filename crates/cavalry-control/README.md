# cavalry-control

Cavalry's control plane: the configuration keys, and `cavalry doctor`, which explains a
driver and a cluster member from their counters. Control plane: `async` is allowed here.

The admin API, discovery and the OpenTelemetry export will live in this crate, and none
of the three is built yet. [Where is Cavalry, and what is left before the
beta?](../../docs/explanation/where-cavalry-is-and-what-is-left.md#after-the-line) places
them after the beta.

## What this does

- Loads configuration: `config::Config` is every key of `config.toml` resolved, the
  defaults with each key whose environment variable is set applied, and a value a key
  does not take refused before anything starts. Every key lives in `config.toml` with a
  non-empty `why_not_default`, a `doctor` check that fires when it is set wrong, and a
  section of the generated reference; `config::generated` is the key table written from
  it (ADR 0020).
- Explains a driver from its directory: `doctor` opens the counters file and the command
  ring read-only, as their pages say a reader does, and every finding names the docs
  anchor that explains it (`CLAUDE.md`, invariant 4). The adds held behind an endpoint
  that is closing, which take slots of the subscriptions and publications registries,
  are a warning each on a running driver (`subscription.add_deferred_waiting`,
  `publication.add_deferred_waiting`) that says what holds them and what to do, and,
  when `driver.registry_full` is above 0, that a code 10 naming that registry may have
  come while fewer were registered, though the counters do not say whether an add was
  held when it came (ADR 0049, ADR 0153, ADR 0154; work item 452). The checks of the
  configuration keys are here: the filesystem under the driver directory (`driver-directory-backing`)
  and under the log directory (`log-directory-backing`), on Linux whether the driver
  directory's filesystem has the room for the log of one `cavalry:ipc` publication,
  said before the driver refuses one and before a driver has run, and for a directory
  in memory whether the memory limit of the driver's control group is below one, where
  the kernel can kill a process of the group and nothing is refused first
  (`driver-directory-room`, `driver-memory-limit`, ADR 0185), on Linux the pid of the
  cluster member's consensus module that holds the log directory, read from
  `/proc/locks` without trying the lock, and for a member's directory with no holder
  visible, that none is visible from here, or elsewhere that the hold cannot be read
  here, never that the directory is free (`log-directory-held`, ADR 0152), the idle
  strategy the running
  conductor recorded in its counter against the host's isolated CPUs
  (`conductor-idle-strategy`), and the two cluster keys, checked together and against
  the members string (`cluster-members`, `cluster-member-id`): each host name of the
  string is looked up once, and one that resolves to no address is one finding that
  names every endpoint it is the host of. `doctor::examine_config`
  runs every check with the configuration the keys give, and the `cavalry doctor`
  command is that call behind a `main`.
- Records what `cavalry run` did, for `doctor` to read once the driver has closed:
  `run::member_given_up` adds one to `run.member_given_up` in the driver's counters
  file when `cavalry run` gives up the cluster member it runs beside its driver, and
  `run::member_refused` adds one to `run.member_refused` when that member's start
  fails, so that none of its own counters remains. The
  counter is static, the driver's own, so it is in the directory a closed driver
  leaves, and `doctor` reports it there with its sentence from `counters.toml`; what
  the member counted is freed with its client. `doctor` reads a static counter only
  from a record of that counter's type: in the file of a driver older than the
  counter the record may hold another, and that is the note `older than doctor`.
- Explains a cluster member from the counters its consensus module stores, while its
  driver runs: who the member is and what it knows, its role, term, election state,
  append position and commit position, from its two gauges who it follows and why
  its last election began, the members that its own members string gives a vote
  to, so that the notes of all members show one that was started with another
  string, and last the version of the cluster protocol that the member runs, from
  its gauge `cluster.protocol_version`, as `it runs version 3 of the cluster
  protocol, 0.3.0`, so that the notes of all members give the versions of a
  cluster during an upgrade; of a member that holds no such gauge the note says
  `it has no cluster.protocol_version, so it runs a build older than that
  counter`, which is version 0 or the first build of version 1
  (`cluster-member`, a note; ADR 0102, ADR 0134, ADR 0137); a member that follows
  no leader, with the state its election is in, why it began, and that a quorum of
  the members elects a leader, the quorum by its size when `examine_config` has the
  members string, and of the voters when the string marks a standby
  (`cluster-no-leader`); a standby, named as one in its note; a member that runs
  with other voters than the members string its host is configured with, both sets
  by their ids, as while a standby's mark is changed (`cluster-voters`; ADR 0134);
  a voter that lost its log during such a change and follows a leader that its own
  string marks a standby, with the string it needs (`cluster-leader-standby`; ADR 0229);
  a member that has taken its leader and joins
  its log, with what its election's state waits for, an image of the leader's log, a
  replication or a catch-up, and the path that needs with its endpoints
  (`cluster-joining`, a note); a request for a snapshot that waits beside the
  member, the control toggle a `cavalry snapshot` adds, as a note beside a leader
  that has not taken it yet and as a warning beside a member that does not lead,
  which names the leader or the election, or beside a leader of a build that takes
  none
  (`cluster.control_toggle`; ADR 0147); a leader beside which no service runs, by
  the counters a service adds for its member, as a warning when the leader holds
  timers, which a service that has stopped told it of, and as a note when it holds
  none (`cluster-no-service`; ADR 0167); a leader that lost its quorum (`cluster-quorum-lost`); a
  commit position behind the leader's own append position (`cluster-commit-waits`); a
  leader whose recording of its log its driver is not making
  (`cluster-leader-not-recorded`; ADR 0231); a member elected to lead that waits for
  its driver to remove the log publications of 16 or more killed runs of it
  (`cluster-earlier-publications`; ADR 0231);
  and, with each counter's own doctor sentence from `counters.toml`, consensus messages
  the member rejected, as from a member of another version
  (`cluster.messages_rejected`), a leader it stopped hearing
  (`cluster.leader_heartbeat_timeouts`), a leader's log stream it lost
  (`cluster.log_images_lost`), the file of its log's recordings that it could not
  write for its service (`cluster.log_recordings_unwritten`), the list of them in
  its log directory that it could not write or sync
  (`cluster.log_recordings_unsynced`), a recording of its log that it forgot,
  after which it starts again on its log directory only from a snapshot at or above
  where its log then begins
  (`cluster.log_recordings_forgotten`), a snapshot of its consensus module that
  it gave up, with nothing committed lost (`cluster.snapshots_failed`; ADR 0129),
  a snapshot that its start could not read and passed over for an older one, or
  for none (`cluster.snapshots_passed_over`; ADR 0130), and two of the service
  beside it: a snapshot the service said it took and the member could not list
  (`cluster.service_acks_rejected`), a snapshot the service gave up
  (`cluster.service_snapshots_failed`; ADR 0131), and a snapshot the service was
  told of at its start and could not take, so that it read the log from position
  0 (`cluster.service_snapshots_passed_over`; ADR 0132). A
  client's session with a cluster keeps its
  counter on the client's own driver, keyed by the session's id and not by a member's
  (ADR 0121): `doctor` takes it for no member, and reports the stale replies a
  session passed over, above 0, by the session's id with the counter's sentence
  (`cluster.replies_stale`). `cluster-no-leader` and `cluster-joining` end with the
  elections the member has failed, the counters of three rules that fail one, and
  how many failed on none of the three. A member begins its election again after one
  that fails, so no finding tells an operator to start the cluster again (ADR 0100).
  Every member elects its leader, and `doctor` has one set of findings for it (ADR
  0107). [Run a cluster of three
  members](../../docs/how-to/run-a-cluster.md#when-it-does-not-work) says what an
  operator does about each.
- May use `async` and an executor: nothing a message passes through lives here.

## What it must never do

- Sit on the path a message takes. The data plane never waits on this crate, and no
  data-plane crate may depend on it; `just lint` fails that dependency.
- Add a lock, a syscall or an allocation to the data plane by reaching into shared
  state. It reads the counters file; it does not write the hot path's structures.
- Replace counters with logs as the primary instrument (invariant 4). Logs and traces
  are derived from counters and are zero-cost when disabled.
- Add a configuration key without a written reason why the default cannot be right
  (invariant 5). Tune by detection, not by documentation.

## Example

`doctor` explains a driver from its directory alone: it opens the counters file and the
command ring read-only, runs every check, and every finding says what the operator does
next and where the docs explain it. This is the crate's doctest.

```rust
use cavalry_control::doctor::{Level, examine};

fn main() {
    // A directory with no driver: the first finding fails and says what to do.
    let dir = std::env::temp_dir().join(format!("cavalry-control-readme-{}", std::process::id()));
    let report = examine(&dir);
    assert!(!report.ok());
    assert_eq!(report.exit_code(), 1);

    let first = &report.findings[0];
    assert_eq!(first.check, "driver-directory");
    assert_eq!(first.level, Level::Fail);
    assert!(first.message.contains("cavalry run"));
    assert_eq!(
        first.doc,
        "https://appshapes.github.io/cavalry/0.1.0/how-to/run-the-driver.html#start-a-driver-again"
    );

    // With a driver running, the same call reports its heartbeat, the command ring's
    // fill, the counters file's fill, every static counter whose doctor text applies,
    // and the host's huge pages, governor and isolated CPUs on Linux.
    println!("{report}");
}
```

Running it prints the report, one line per finding. On macOS:

```text
cavalry doctor: /tmp/cavalry-control-readme-4242, checks run: 1
  FAIL driver-directory       no driver directory at /tmp/cavalry-control-readme-4242; point doctor at the directory the driver uses, or start a driver with `cavalry run --dir /tmp/cavalry-control-readme-4242 --log-dir <its log directory>`, with the log directory that the driver had: never start a cluster member on another one, and leave --log-dir out only where no driver ran before; see https://appshapes.github.io/cavalry/0.1.0/how-to/run-the-driver.html#start-a-driver-again
  1 failed, 0 warnings
```

On Linux the four host checks and `driver-directory-room` run too, so the header reads
`checks run: 6`. `driver-directory-room` reads the nearest directory above the one that
does not exist yet, and adds a `WARN driver-directory-room` line only where that
filesystem has less room than a log. A laptop whose governor is not `performance` adds a
`WARN host-governor` line; a host with isolated CPUs adds a `note host-isolated-cpus`
line recommending busy-spin there. A directory that exists adds
`driver-directory-backing`, a warning on Linux when it is not on a filesystem in memory,
and on Linux `driver-directory-room` and `driver-memory-limit`, each silent where there
is room; a running driver adds `conductor-idle-strategy`.

## What to read next

- [Configuration](../../docs/reference/config.md), every key, how one is set and the
  check that fires when it is set wrong, generated from `config.toml`; and
  [ADR 0020](../../docs/decisions/0020-configure-by-environment-variable.md), why keys
  are read from the environment and what a secret will look like.
- [Counters](../../docs/reference/counters.md), what each counter `doctor` reads means
  and what to do, generated from `counters.toml`; and
  [Run a driver and read doctor](../../docs/how-to/run-the-driver.md), the report as an
  operator sees it.
- [`CLAUDE.md`](../../CLAUDE.md), invariants 4 and 5, which this crate enforces, and
  [ADR 0003](../../docs/decisions/0003-lay-out-the-workspace.md), how the workspace is
  laid out. The admin API, discovery and the OpenTelemetry export are not built yet, so
  they have no page; [After the
  line](../../docs/explanation/where-cavalry-is-and-what-is-left.md#after-the-line) says
  where they are in the order of work.
