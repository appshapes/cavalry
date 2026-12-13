# 0181. Run each test program's tests one at a time on CI's Linux runner

- **Status:** Superseded by 0183
- **Date:** 2026-12-04
- **Invariants affected:** none; every gate runs as before, and on Linux the tests of
  `just test` run one after another
- **Supersedes:** none

## Context

Since ADR 0180, `gates (linux)` runs on GitHub's `ubuntu-24.04`: four cores, 16 GB of
memory, a 7.9 GB `/dev/shm` and `/tmp` on the runner's own disk. At its first run there
it failed in `just test`, at a test of a three-member cluster, and a different test at
each run after it (work item 553). The same tree passed on Blacksmith's Linux runner
and on GitHub's `macos-15`.

A test of a cluster starts three drivers, and every driver maps a log buffer for each
publication it holds, three terms of 64 MiB for an IPC publication, 201,330,688 bytes,
with its room given first (ADR 0175) and every page touched (ADR 0027). `cargo test`
runs a program's tests side by side, four at a time on four cores, and four such tests
at once need more than the runner's memory: with the drivers' directories on `/dev/shm`
a driver was refused a log buffer's room, and on `/tmp`, where the tests put them, the same
gigabytes are dirty pages on a slow disk, and writeback stalls the drivers past the
tests' 10 s waits. `docs/how-to/run-a-test-many-times.md` had already measured a
member's start at 1.5 s to 2.2 s on Blacksmith's Linux runner, where a laptop takes a
few milliseconds.

## Decision

On CI's Linux runner, `ci.yml` runs `just test -- --test-threads=1`: the test programs
run one after another as before, and each program's tests now run one at a time too.
macOS, the bench hosts and a developer's machine run them side by side as before. A
test of a cluster held to twenty runs on the Linux runner is run with
`-- --test-threads=1` too, so that it is held to what `ci` runs there
(`docs/how-to/run-a-test-many-times.md`). Nothing in a test and nothing in the driver
changes: a host that runs one cluster has the memory for it, and the tests ask for one.

## Alternatives considered

- **The drivers' directories on `/dev/shm` in the tests.** Lost: it removes the disk
  and keeps the side-by-side clusters, which then fill `/dev/shm` (run 47399611525,
  `cluster_service`: "the file needs 201330688 bytes and the filesystem has 24064000
  free").
- **A lock in each test file that starts a cluster.** Lost for now: the tests that
  start clusters are spread over many files of four crates, `cavalry-raft`'s
  `snapshot` among them, the lock would have to be held in each and kept as files are
  added, and it buys the same as one flag in one place. Revisit if one at a time makes `just test`
  too slow on Linux.
- **Smaller terms for the tests' publications.** Lost: the tests would then not run the
  sizes a user runs, and the memory one cluster needs is the product's own.
- **Longer waits in the tests.** Lost: the waits are the product's timeouts (a
  follower's 10 s), and a test that outwaits them tests something else.

## Evidence

All on `ubuntu-24.04`, through `test-times.yml` and `ci.yml` by hand, at no cost:

- `-p cavalry --test cli`, side by side, ten runs: run 3 failed, a leader in state 8
  and both followers in state 15 with no image of its log (run 47398175908). With
  `-- --test-threads=1`: 10 of 10 (run 47398181133).
- The whole of `just test`'s first command with `--no-fail-fast`, side by side: one
  program failed, `cavalry-raft`'s `snapshot`, after 899 s (run 47400100246). With
  `-- --test-threads=1`: every program passed, the job 17 min 24 s against 16 min 03 s
  side by side (run 47400105185).
- `ci.yml`'s gates job with this change, on the branch `fix-553-test-threads`, a cold
  cache: green in 33 min 42 s, `just test` 22 min 10 s of it (run 47403413370). The
  job's bound goes from 65 to 70 minutes, twice that run.

## Consequences

`gates (linux)` is green on GitHub's runner. One at a time costs little there: the
whole of `just test`'s first command took 17 min 24 s against 16 min 03 s side by side
(runs 47400105185 and 47400100246), the second of which failed. A test that only fails beside another is not found by CI's Linux
runner; macOS still runs them side by side each week. If `just test` on Linux grows too
slow one at a time, a lock around a cluster's life in the tests that start one is the
next step, so that tests with no cluster run side by side again.

## References

Work item 553 on the Brigade Board; ADR 0180 (work item 552); ADR 0027; ADR 0175;
`docs/how-to/run-a-test-many-times.md`.
