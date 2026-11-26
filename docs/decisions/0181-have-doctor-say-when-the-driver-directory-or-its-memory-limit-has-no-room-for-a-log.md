# 0181. Have doctor say when the driver directory or its memory limit has no room for a log

- **Status:** Accepted
- **Date:** 2026-11-26
- **Invariants affected:** 4, 5, 6
- **Supersedes:** none. It changes which `doctor` check the refusal of ADR 0175 names.

## Context

Where the filesystem under the driver directory cannot hold a new log buffer, the
driver refuses the publication with error code 12 and counts it in
`driver.log_create_failed` (ADR 0172, ADR 0175). The refusal's message ends "run
`cavalry doctor` (driver-directory-backing)". That check says whether the directory
is on a filesystem in memory, and is silent on a tmpfs, which is the case the
message is for. What `doctor` does print there is the counter's warning, after the
first refusal. Nothing in `doctor` looks at how much room the filesystem has. The
independent read of work item 492 found this (work item 496).

The case is a default one. Since ADR 0168 every cluster service asks its driver
for a `cavalry:ipc` log, 192 MiB and 4 KiB, when it first opens its member's log,
and a container's default `/dev/shm` is 64 MiB. An operator who runs `doctor`
before the member starts is told nothing, and one who runs it after is sent to a
check that has no line.

The independent read of ADR 0175 found a second limit that no refusal precedes. A
tmpfs page counts against the memory limit of the control group that first takes
it, and since ADR 0175 that is the driver when it gives a log its room. Under a
limit of 128 MiB each of the read's six containers ended killed, with status 137.
ADR 0175 leaves a check of that to this work item.

## Decision

`cavalry doctor` has two more checks of a driver directory, on Linux, each a
warning that says what to change, and each silent where there is room.

`driver-directory-room` reads the filesystem under the driver directory, as
`log-directory-space` reads the log directory's, and compares what is free with the
length of one `cavalry:ipc` log, 3 × 64 MiB + 4 KiB. Less free than that is a
warning: the driver refuses the next such publication. A filesystem whose whole
size is less, as a container's 64 MiB is, is said to hold none, with the way to a
larger one. The refusal's message in `cavalry-shm` names this check, and its
anchor, like the finding's, is the "When it does not work" section of
`docs/how-to/run-the-driver.md`, which has an entry for it.

`driver-memory-limit` reads the memory limit of the driver's control group and
compares it with the same length. The driver is the process that holds the lock on
its directory, read from `/proc/locks` as `log-directory-held` reads a consensus
module (ADR 0152); its group is the `0::` line of its `/proc/<pid>/cgroup`; the
limit is the lowest `memory.max` of that group and of each group above it under
`/sys/fs/cgroup`. A limit below one log is a warning: the kernel kills a process
of the group when the driver creates one. Where no holder is seen, as from another
container, where no group has a limit, and on a host with control groups of
version 1 alone, the check says nothing.

Both are Linux's. Elsewhere a log's file is given its length alone and a full
volume is not refused (work item 505), and there is no control group to read.

## Alternatives considered

- **Name `driver.log_create_failed` in the refusal's message, and add no check.**
  The counter's warning already says the sizes and what to free. Lost: it fires
  after the first refusal and never before, it does not read the filesystem, so it
  cannot say "64 MiB in all", and a message that names a counter sends the operator
  to a line that an earlier refusal, long mended, also leaves there.
- **Warn under a tenth free, as `log-directory-space` does.** Lost: a tenth of a
  16 GiB `/dev/shm` is 1.6 GiB, eight logs, and a tenth of 64 MiB is nothing the
  driver can use. What the driver needs next is one log, and that is a length, not
  a share.
- **Compare with the smallest log a channel can ask for**, or with the logs the
  counters say are live. Lost: `doctor` cannot know the next channel, and the
  `cavalry:ipc` log is the largest a default asks for and the one every cluster
  service asks for. A `cavalry:udp` publication's log is 48 MiB by default: a
  directory with 100 MiB free is warned of though such a publication fits, and the
  message says which log it is of.
- **Make it a failure.** Lost: a driver with a full directory that serves the
  publications it has is running as it should.
- **The limit left under the limit, `memory.max` less `memory.current`.** Lost:
  what a group has taken includes file pages the kernel gives back under pressure,
  so the difference says less room than there is, and would warn of hosts that are
  well. The limit alone cannot be wrong that way: a limit below one log holds none.
- **The driver's pid from the command ring's header.** Lost: that pid is of the
  driver's own pid namespace, and a `doctor` in another reads some other process's
  group under it. The lock's holder in `/proc/locks` is of this namespace or is
  not listed.
- **The driver reads its own limit and refuses the log.** It would turn the kill
  into a refusal. Lost for now: it is a read of two files at every log's creation
  on the conductor's thread and a rule for which processes share the group, and
  nothing has shown a member that meets the limit and not the 64 MiB first. It is
  what to revisit if one does.

## Evidence

From one laptop, an Apple M5 Pro with macOS 26.6.1; the Linux runs in Docker,
`rust:1` on Linux 7.0.14 on aarch64, a debug build, `cavalry run` and then `cavalry
doctor` in the same container.

- **A `/dev/shm` of 64 MiB**, a container's default: "WARN driver-directory-room
  the filesystem under the driver directory /dev/shm/cavalry-default is 64 MiB in
  all, and the log of one cavalry:ipc publication takes 192 MiB and 4 KiB: the
  driver refuses every one with error code 12", and no `driver-memory-limit`.
- **A `/dev/shm` of 1 GiB and `--memory=128m`**: "WARN driver-memory-limit the
  control group of the driver at /dev/shm/cavalry-default (pid 14) has a memory
  limit of 128 MiB", and no `driver-directory-room`. The container's own
  `/proc/self/cgroup` reads `0::/` and its `/sys/fs/cgroup/memory.max` 134217728.
- **A `/dev/shm` of 1 GiB and no limit**: neither line.
- **Tests**, `crates/cavalry-control/src/doctor.rs`. A filesystem of 64 MiB, one of
  256 MiB with 148 free, and one a byte short of a log each warn, with the first
  two messages held word for word; exactly a log's room, more, and a filesystem
  that cannot be read are silent, and so is the whole report on the tests' own
  directory. A limit of 128 MiB and one a byte short warn; a log's length, 4 GiB,
  and no limit are silent. The `0::` line is found beside version 1's lines and is
  absent where they are alone. In a made tree a parent's limit binds a child with
  none, a child's lower one is its own, a file that holds no number and a path
  that leaves the tree give none, and a limit at the tree's top is a container's.
- What a memory limit below a log does was run by the read of ADR 0175 and is
  there. No host with control groups of version 1 was run.

## Consequences

- An operator is told of a `/dev/shm` too small for a cluster member before the
  member starts, with the flag that enlarges it, and the refusal's message names a
  check that has a line.
- `doctor` on Linux runs two more checks of a directory that exists; its header's
  count rises by two there.
- `driver-directory-room` warns of a directory that has room for a `cavalry:udp`
  log and not for a `cavalry:ipc` one. That is the length it names.
- `driver-memory-limit` is as good as `/proc/locks`: it never says that a driver
  has no limit, only that one it sees has too low a one. A `doctor` on the host
  beside a driver in a container sees no holder and says nothing; the how-to says
  to run it in the driver's container.
- A limit a little above one log is not warned of, and the driver's other logs
  and the group's processes count against it too. The message says to raise it
  above them together; `doctor` does not add them up.
- What would make this be revisited: a member killed at a limit that `doctor`
  could have added up, or the driver reading its own limit (Alternatives).

## References

- Work item 496, and work item 497's ADR:
  [ADR 0175](0175-give-a-new-shared-file-its-room-before-it-is-mapped.md), the
  refusal whose message this changes and the read that found the limit.
- [ADR 0172](0172-remove-the-file-of-a-log-that-could-not-be-created.md) and
  [ADR 0168](0168-add-a-services-counters-and-its-publication-to-its-member-when-it-first-opens-its-members-log.md):
  the refusal, and why every cluster service asks for a log of 192 MiB.
- [ADR 0152](0152-sync-the-log-directory-when-a-members-terms-file-is-created-and-hold-the-directory-for-the-consensus-modules-life.md): the read of
  `/proc/locks`.
- `crates/cavalry-control/src/doctor.rs`, `docs/how-to/run-the-driver.md`, "When
  it does not work".
