# 0234. Have the driver name its log directory in a counter

- **Status:** Accepted
- **Date:** 2027-01-02
- **Invariants affected:** 1, 4, 5
- **Supersedes:** none. It closes two of the ways that ADR 0213 left open, where the
  command reads another log directory than the one the driver records into.

## Context

`cavalry record --purge <id> --before <instant>` and `--truncate <id> --to <instant>` find
the position in the recording's time index, in a log directory. They send the position to
the running driver. Nothing tied that directory to the driver. The command read the one it
was given, or the default one.

Recording ids count from 0 in every log directory. So a directory left by an earlier driver
nearly always has a recording of the same id. Its position for the instant is another one,
and the driver can take it. Then recorded data goes that was to stay, the command prints
that it went well, and nothing brings the data back. `start` was read the same way, and so
was a replay's instant, which removes nothing and plays from the wrong place.

A command could not know better. The client protocol does not say where the driver records.
The counters named a recording only while it was live, and a cut is of a stopped one.

## Decision

**The driver allocates one counter at its start, `log.directory`.** Its key is the device
number and the inode number of the catalog file it holds the lock on. Its label is the
directory's absolute path.

**A command reads that directory and no other.**

- With none named, it takes the path from the label, and checks that the catalog there has
  the key's two numbers.
- With one named, by `--log-dir` or `CAVALRY_LOG_DIR`, it makes the same check, and refuses
  a directory that fails it.
- It never falls back to the default directory. It refuses when the path is too long for the
  label, when it leads to another catalog from where the command runs, and when the driver
  has no such counter. Each refusal says what to do.

This holds for `--stop`, `--truncate`, `--purge` and `--delete`, since each reads the
directory to see whether the recording is a cluster member's (ADR 0215), and for a replay
with an instant. A replay between two positions reads no directory.

**`cavalry doctor` prints the directory,** reads it when none is named, and warns when it
was given another.

**A driver from before the counter is refused,** by a command of a later version. A cut
cannot be undone, and such a driver cannot say where it records. The `cavalry` command of
the driver's own version does what it did. No release is without the counter: 0.1.0 is the
first, and has it.

## Alternatives considered

- **Ask who holds the catalog's lock.** `/proc/locks` is Linux's alone. It does not show a
  driver in another container, and on btrfs it can give another device number. Elsewhere a
  command can only see that somebody holds the lock.
- **A command to the driver that resolves the instant.** It ends the question for an
  instant. It is a new command in the client protocol, and the check for a cluster member's
  recordings would still read a directory of its own choice.
- **The path alone, with no identity.** A path can lead elsewhere in another container, or
  after the directory was moved. The command would read the wrong one again and not know it.
- **The identity alone, with no path.** Every operator with a directory of their own would
  have to name it each time, to be told only whether it is right.
- **A file in the driver directory that holds the path.** It has room for any path. It is a
  new name in the table of that directory, which every start clears by, and a counter is
  where `doctor` and a client look already (invariant 4).

## Evidence

Two tests in `crates/cavalry/tests/cli.rs` were red at `a415ad4b`, on a Mac with macOS on
arm64, on 2027-01-02. Each begins with the same command given the driver's own directory,
which takes nothing.

- `--truncate 0 --to <instant>` with no directory named left 640 of 6,400 bytes, and ended
  with exit code 0. The instant was after every byte.
- `--purge 0 --before <instant>` with another driver's directory named removed the first
  segment file, 134,217,728 bytes, and ended with exit code 0. Of these only the first 640
  bytes were recorded before the instant.

With this change both are green there. So are the tests of `start`, of a replay's instants,
of a path of 110 bytes and of 111, of a path that another catalog has come to, and of what
`doctor` prints. A driver without the counter is refused in a unit test, over a counters
file that has none.

## Consequences

- The counters file of every driver has one more record, allocated once at the start.
  Nothing on a message's path changes.
- A path of over 110 bytes has to be named with `--log-dir`. The command then still checks
  that it is the right one.
- Where a file system gives one file two identities, in two containers for instance, the
  right directory is refused. The command then has to run where the driver runs.
- A program that calls `cavalry::index` itself still names the directory itself.
- The path is readable to whoever can read the driver's counters file.

## References

Work item 919, and work item 860, which asked for the driver to say where it records.
`spec/durable-log.md`, "The driver". ADR 0031, the retention commands. ADR 0213 and ADR
0215, the cuts that a cluster member's log does not take. `docs/how-to/record-a-stream.md`.
