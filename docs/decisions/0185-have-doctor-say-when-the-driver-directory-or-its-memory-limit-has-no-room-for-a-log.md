# 0185. Have doctor say when the driver directory or its memory limit has no room for a log

- **Status:** Accepted
- **Date:** 2026-11-26
- **Invariants affected:** 4, 5, 6
- **Supersedes:** none. It changes which `doctor` check the refusal of ADR 0175 names
  and the page its anchor leads to, and how `doctor` reads a filesystem's room.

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
and Docker gives a container a `/dev/shm` of 64 MiB unless it is told otherwise. An
operator who runs `doctor` before the member starts is told nothing of it, and one
who runs it after is sent to a check that has no line.

The independent read of ADR 0175 found a second limit that no refusal precedes. A
tmpfs page counts against the memory limit of the control group that first takes
it, and since ADR 0175 that is the driver when it gives a log its room. Under a
limit of 128 MiB each of the read's six containers ended killed, with status 137.
ADR 0175 leaves a check of that to this work item.

## Decision

`cavalry doctor` has two more checks of a driver directory, on Linux, each a
warning that says what to change, and each silent where there is room.

`driver-directory-room` reads the filesystem under the driver directory and
compares what is free with the length of one `cavalry:ipc` log, 3 × 64 MiB + 4 KiB.
Less free than that is a warning: the driver refuses the next such publication. A
filesystem whose whole size is less, as a container's 64 MiB is, is said to hold
none, with the way to a larger one. Where the directory does not exist yet, the
nearest directory above it that does is read, so the check answers before a driver
has run. A filesystem that reports no size at all, a tmpfs mounted with none or a
ramfs, has no finding: the driver does not look at such a one either (ADR 0175).
The refusal's message in `cavalry-shm` names this check, and its anchor, like the
finding's, is the "When it does not work" section of `docs/how-to/run-the-driver.md`,
which has an entry for it.

`doctor` reads a filesystem's size and free room in its own process, with `statvfs`
and on macOS with `statfs`, for this check and for the three findings of the log
directory that read them, and no longer runs `df`: an image that holds the binary
and no `df` is the kind of container this check is for.

`driver-memory-limit` reads the memory limit of the driver's control group, for a
driver directory in memory, and compares it with the same length. The driver is
the process that holds the lock on its directory, read from `/proc/locks` as
`log-directory-held` reads a consensus module (ADR 0152). Its group is read from
its `/proc/<pid>/cgroup`: the `0::` line and `memory.max` under `/sys/fs/cgroup` for
control groups of version 2, and the line that names `memory` and
`memory.limit_in_bytes` under `/sys/fs/cgroup/memory` for version 1. The limit is
the lowest of that group's and of each group's above it, as `doctor`'s own mount of
the hierarchy shows them: where that mount shows only `doctor`'s own group, as in a
container with no control group namespace, a driver in another group is not read,
and `doctor`'s own limit is never said to be the driver's. A limit below one log is
a warning: the kernel can kill a process of the group when the driver creates one.
Where no holder is listed, where no group has a limit, where the directory is on a
device, and where the memory controller is mounted elsewhere, the check says
nothing.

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
- **Keep `df`, and say so where it cannot be run.** The first version of this
  change read the room as the log directory's checks did, from `df -P -k`. The
  independent read of it ran `doctor` with no `df` on the `PATH` in a container of
  64 MiB: the header counted the check and no line came. Lost: a refusal would
  again name a check that prints nothing, and `nix`, which the driver takes, has
  the call.
- **The limit left under the limit, `memory.max` less `memory.current`.** Lost:
  what a group has taken includes file pages the kernel gives back under pressure,
  so the difference says less room than there is, and would warn of hosts that are
  well. The limit alone cannot be wrong that way: a limit below one log holds none.
- **The memory limit for a directory on a device too.** The first version did not
  look at what the directory is on. The read made a file of a log's length on the
  container's own filesystem under a limit of 128 MiB, allocated and then written
  with `dd`, not by a driver: nothing was killed. Its reasoning, which no run
  holds, is that the kernel writes such pages back and gives them up. Lost: the
  check is for a directory in memory.
- **The driver's pid from the command ring's header.** Lost: that pid is of the
  driver's own pid namespace, and a `doctor` in another reads some other process's
  group under it. The lock's holder in `/proc/locks` is of `doctor`'s own namespace
  or is not listed.
- **Version 2 of control groups alone.** Lost: RHEL 8, Ubuntu 20.04 and Amazon
  Linux 2, the hosts ADR 0175 is for, start with version 1, and its file is read
  the same way. It is read with tests on a made tree, and no such host was run.
- **`statvfs` on every system.** It is the call `df` makes, and the first fix to
  the missing `df` used it everywhere. The second read made a volume of 20 TiB on
  the laptop: macOS's `statvfs` counts blocks in 32 bits and said 4 TiB, where
  `statfs` and `df` said 20. Lost on macOS to `statfs`.
- **The driver reads its own limit and refuses the log.** It would turn the kill
  into a refusal. Lost for now: it is a read of two files at every log's creation
  on the conductor's thread and a rule for which processes share the group, and
  nothing has shown a member that meets the limit and not the 64 MiB first. It is
  what to revisit if one does.

## Evidence

From one laptop, an Apple M5 Pro with macOS 26.6.1; the Linux runs in Docker,
`rust:1` on Linux 7.0.14 on aarch64, control groups of version 2, a debug build,
`cavalry doctor` in the container the driver is in.

- **A `/dev/shm` of 64 MiB with a driver running:** "WARN driver-directory-room the
  filesystem under the driver directory /dev/shm/cavalry-default is 64 MiB in all,
  and the log of one cavalry:ipc publication takes 192 MiB and 4 KiB: the driver
  refuses every one with error code 12", and no `driver-memory-limit`.
- **The same before any driver has run:** `FAIL driver-directory`, then the same
  warning.
- **The same with no `df` on the `PATH`:** the same warning.
- **A `/dev/shm` of 1 GiB and `--memory=128m`:** "WARN driver-memory-limit the
  control group of the driver at /dev/shm/cavalry-default (pid 9) has a memory limit
  of 128 MiB", and no `driver-directory-room`. The container's own
  `/sys/fs/cgroup/memory.max` reads 134217728.
- **A `/dev/shm` of 1 GiB and no limit:** neither line.
- **A tmpfs mounted with `size=0`**, which `df` reports as 0 blocks, with a driver
  running on it: neither line.
- **A driver directory on the container's own filesystem under `--memory=128m`:**
  neither line.
- **Another pid namespace**, by the independent read, on version 2. A `doctor` in
  a second container that shared the driver's `/dev/shm` saw no lock and printed
  no `driver-memory-limit`. One with the host's pid and control group namespaces
  printed it, with the driver's pid as the host numbers it, beside a
  `driver-heartbeat` line that has the pid the driver knows itself by. One with
  the host's pid namespace and a control group namespace of its own saw the lock
  and read no limit. And one under a limit of its own of 100 MiB that shared the
  pid namespace of a driver with no limit printed no line.
- **Tests**, `crates/cavalry-control/src/doctor.rs`. A filesystem of 64 MiB and one
  of 256 MiB with 148 free each warn, with the message held word for word, and one
  a byte short of a log warns; exactly a log's room, more, a filesystem that cannot
  be read and one that reports no size are silent. A missing directory is read at
  the nearest one above it, and a relative one at the working directory. A limit
  of 128 MiB and one a byte short warn; a log's length, 4 GiB, version 1's number
  for no limit and no limit are silent. A limit is read only for a driver that is
  seen on a directory in memory. A process's group is read from version 2's line,
  from version 1's line that names `memory` alone or among others, and from
  neither, and each version's mount and file are the ones named above. In a made
  tree a parent's limit binds a child with none, a child's lower one is its own, a
  file that holds no number and a path that leaves the tree give none, and each
  version's file is read only for it. In a tree that shows one group at its top, a
  driver in that group or under it has the top's limit and a driver elsewhere has
  none. On Linux the holder of a lock this process takes on a directory is this
  process.
- **The whole of `doctor` on a filesystem smaller than a log** is one test that
  needs such a filesystem, and runs in `just shm-exhaustion`, which CI's Linux job
  runs on a tmpfs of 64 MiB: for a directory that is there and for one that is not
  yet, the report has the one line and it says the size. In a container with a
  `/dev/shm` of 64 MiB it passed.
- The independent read changed the checks' code to see which tests fail. They
  failed for both ends of each threshold, the read at the tree's top, the lowest
  taken for the highest, a path that leaves the tree, a group that does not begin
  at the root and the "in all" branch. They passed for two. One, the two calls in
  `examine` answered with nothing, is what the test in `just shm-exhaustion` was
  added for, and it holds the call of `driver-directory-room`; the call of
  `driver-memory-limit` in `examine` is held by the container runs alone. The
  other, the last holder taken for the first, changes nothing while a directory
  has one holder, which a driver's has.
- What a memory limit below a log does was run by the read of ADR 0175 and is
  there; what swap was free in those runs nobody read. The read of this change
  saw 216 kB of 1 GiB of swap free in a run of its own that ended the same way. No
  host with control groups of version 1 was run, and none with swap free.

## Consequences

- An operator is told of a `/dev/shm` too small for a cluster member before the
  member starts and before a driver has run, with the flag that enlarges it, and
  the refusal's message names a check that has a line.
- `doctor` on Linux runs two more checks of a directory that exists and one more
  of a directory that does not; its header's count rises by as many there.
- `doctor` starts no `df`. The three findings of the log directory that read its
  filesystem, `log-directory-space` and `recording-over-half` (ADR 0031) and the
  room for eight segment files in `log-directory-backing` (ADR 0025), read the
  same numbers `df` prints: the second read compared them on a tmpfs, on one with
  no size, on an overlay, on ext4 with a reserve for the superuser, and on the
  laptop's own volume.
- `cavalry-control` takes `nix` with its feature `fs`, the version the driver takes:
  no crate is new in the lock file.
- `driver-directory-room` warns of a directory that has room for a `cavalry:udp`
  log and not for a `cavalry:ipc` one. That is the length it names.
- `driver-memory-limit` is as good as `/proc/locks`: it never says that a driver
  has no limit, only that one it sees has too low a one. It reads a limit only
  where the lock's holder is listed to `doctor`, which is where `doctor` shares the
  driver's pid namespace, and then only where `doctor`'s mount of the hierarchy
  shows the driver's group: in the driver's container, or with the host's pid and
  control group namespaces. The how-to says to run it in the driver's container.
  With the host's namespaces the line names the driver by the host's pid, and
  `driver-heartbeat` by the driver's own.
- On version 1 the lowest limit above a group is taken as binding it. Before
  Linux 5.11 that is so only where the group's `memory.use_hierarchy` is 1, which
  is not read: on a host that has it 0, a parent's lower limit is warned of
  though it does not bind.
- The warning says that the kernel can kill, not that it does: a host with swap
  free may move a log's pages there instead. That was not run.
- A limit a little above one log is not warned of, and the driver's other logs
  and the group's processes count against it too. The message says to raise it
  above them together; `doctor` does not add them up.
- A lock's holder that has ended, with its lock inherited by a process it started
  and its pid given to another, would be read as the driver. The driver starts no
  process, so nothing is known to make it.
- What would make this be revisited: a member killed at a limit that `doctor`
  could have added up, or the driver reading its own limit (Alternatives).

## References

- Work item 496, and work item 497's ADR:
  [ADR 0175](0175-give-a-new-shared-file-its-room-before-it-is-mapped.md), the
  refusal whose message this changes and the read that found the limit.
- [ADR 0172](0172-remove-the-file-of-a-log-that-could-not-be-created.md) and
  [ADR 0168](0168-add-a-services-counters-and-its-publication-to-its-member-when-it-first-opens-its-members-log.md):
  the refusal, and why every cluster service asks for a log of 192 MiB.
- [ADR 0152](0152-sync-the-log-directory-when-a-members-terms-file-is-created-and-hold-the-directory-for-the-consensus-modules-life.md):
  the read of `/proc/locks`.
- [ADR 0031](0031-truncate-purge-and-delete-a-stopped-recording.md) and
  [ADR 0025](0025-record-a-stream-in-the-driver.md): the
  findings of the log directory that read its filesystem.
- `crates/cavalry-control/src/doctor.rs`, `docs/how-to/run-the-driver.md`, "When
  it does not work".
