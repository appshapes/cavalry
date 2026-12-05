# 0183. Run the heavy tests on kip each night, and the light tests on the hosted runners

- **Status:** Accepted
- **Date:** 2026-12-04
- **Invariants affected:** 1, 2, 3; the gates that hold them in the cluster's tests run
  each night and before a release, on a host of our own, and no longer for every pull
  request
- **Supersedes:** 0181. With it goes, of ADRs 0016 and 0139, the bench harness's
  report in the `gates` job; and of ADRs 0170 and 0182, that the week's macOS run
  holds every test: it holds the light tests

## Context

Since ADR 0180 every job runs on GitHub's own runners. `gates (linux)` on
`ubuntu-24.04`, four cores, 16 GB and a 7.9 GB `/dev/shm`, then failed in `just test`
in the tests of three-member clusters, a different one each run (work item 553). ADR
0181 ran each program's tests one at a time there, which ended the failures for
memory. Two kinds stayed. `cavalry-raft`'s `snapshot` tests outran their 60 s waits,
or a recording's stop was not read within its 1 s, on the runs whose runner had one
slow virtual disk, and passed on the runs whose runner had a local NVMe drive: the
same commit, `1f5b21eb`, was red on `master` (run 47410736604) and the next commit
green (run 47431231825). And `cavalry-ffi`'s allocation test found five allocations on
some runs and none on others; work item 554 holds why, a driver's conductor removing a
publication five seconds after it closed, inside the counted window only when the test
ran slow.

Both are the same fault of the arrangement, not of a test. A cluster test starts
three drivers, each with its threads, its log buffers of 192 MiB a publication and its
recordings on a disk, and waits on the product's own timeouts. Its verdict needs a
machine whose processors, memory and disk are known. A hosted runner's are not ours,
differ from one run to the next, and were given no such duty by anyone but us. The
owner's direction on work item 553, 2026-12-04: "I really think we are asking too much
of a runner, to do throughput and latency checks", with the checks to move to a
machine of our own, each night or before a release.

Three machines of the house are self-hosted runners already: `bench` and `grip`, the
latency gate's hosts, and `kip`, the soak's host, 14 cores as 20 processors and 64 GB,
whose runner has had no job since ADR 0034.

## Decision

The tests of `just test` are of two kinds. A **heavy test** starts cluster members,
consensus modules on drivers; `heavy-tests.txt` lists them, by test program and, where
a program is heavy only in part, by test. Every other test is a **light test**.

1. `just test` runs every test, as before. `just test-light` runs the light tests:
   `scripts/test-light.py` selects them with cargo's own flags, so one build serves
   both.
2. `ci.yml`'s `gates` job runs `just test-light` where it ran `just test`, side by
   side as cargo runs them, on Linux for every pull request and every commit on
   `master`, and on macOS each week. It no longer runs the bench harness. Every other
   gate stays: `just lint`, the driver directory with no room, `just conformance`,
   `just loom`, `just miri`, `just docs`, `just lint-docs`, `just quickstart`, `just
   package` and `just replay-check`.
3. A new workflow, `heavy.yml`, runs `just test`, every test, on `kip` each night at
   05:37 UTC at `master`'s head, four tests of a program at a time, with the tests'
   directories on `kip`'s disk and at a lower priority than the soak. It is no
   required check. A red night is read the same day, ahead of the features
   (`docs/how-to/read-the-nightly-run-of-the-heavy-tests.md`), and `/next-task` gives
   it out.
4. By hand `heavy.yml` runs `just test` at a branch of this repository, or one `cargo
   test` command many times in a row: a heavy test is held to twenty runs on `kip`,
   not on a hosted runner.
5. Before a release, the release's commit is given the heavy tests on `kip` and every
   gate on a Mac, `just pre-release`
   (`docs/how-to/check-a-commit-before-a-release.md`).
6. `just lint` holds the list: every test program whose source calls
   `ConsensusModule::start` is in it, every line names a program that is there, and
   every test a line names is in its program.

A developer's machine runs `just test` before each commit, as before: it is where a
change meets the heavy tests first, and on macOS the only place between releases.

## Alternatives considered

- **Keep every test on the hosted runner and fix each test as it fails.** Lost: the
  owner's direction, and the evidence. Two fixes in one day, ADR 0180's bounds and ADR
  0181's flag, each moved the failure to another test, and the snapshot tests fail
  there for the disk the run was given. A wait long enough for the slowest disk
  GitHub may give tests the wait and not the product.
- **Put the tests' directories on `/dev/shm`.** Lost: measured on work item 553. The
  snapshot tests then pass twenty of twenty, and the doctor's tests of a directory on a
  disk fail; a recording that is written to no disk is also not what the snapshot
  tests are for.
- **`bench`, or `grip`.** Lost, the owner's ruling of 2026-12-04 among four options:
  "kip, nightly + pre-release". `bench` has the memory, but it and `grip` are the
  latency gate's instruments, with four processors left to anything else, and a run
  started by hand there could delay a night's measurement. `kip` has five times the
  processors and no measurement to disturb.
- **Before a release only, with no night.** Lost: a fault in the cluster that shows
  only on Linux would wait for the release, with every commit since the last one to
  search. A night keeps the search to a day's commits, as the latency gate's night
  does (ADR 0139), and costs nothing on a host of our own.
- **Locally only: a Linux container on a Mac before a release.** Lost: the cluster's
  tests would never run on a Linux machine, and a container on a laptop is the kind
  of host whose speed nobody controls.
- **Move `just replay-check`, `just conformance` and the cluster's tutorial in `just
  quickstart` too.** Lost for now. Each starts a cluster of three members, as the
  heavy tests do. Each is also the one gate of its kind that a pull request has: the
  replay of invariant 1, the five clients over the C ABI, the upgrade of invariant 3,
  the tutorial of invariant 5. None has failed on the hosted runner. They take 21 s,
  3 min 24 s and 13 s there (run 47431231825). They move, by the rule of this ADR, if
  one fails for the runner and not for the tree. The session that landed this asked
  the owner about the heavy tests "plus the bench report and replay-check", and then
  kept `just replay-check` in the job on reading what it holds; this line is that
  correction.
- **Mark the heavy tests in their own files, with a `cfg` that the hosted job sets.**
  Lost: a flag in `RUSTFLAGS` gives every crate a second build, the job would build
  the workspace twice or run its other gates on a build no user makes, and a part of a
  test program can be left out by name without it.
- **Split `crates/cavalry/tests/cli.rs` and the library tests of `cavalry-raft` into
  heavy and light files.** Lost: `cargo test -- --skip <name>` leaves a test or a
  module out of a program with no file moved, and the check holds the names.
- **Keep `-- --test-threads=1` on the hosted runner (ADR 0181).** Lost: it was for
  cluster tests side by side, which no longer run there. The light tests side by side
  take 417 s there where one at a time they took about 529 s, and PENDING-LIGHT-RUNS.

## Evidence

- The weight, from `master`'s green run 47431231825 on `ubuntu-24.04` (27 min 10 s,
  `just test` 18 min 37 s of it, one test at a time): the test programs took 944 s,
  and the heavy tests about 415 s of that. `just bench --messages 5000000` took 22 s.
- The failures that stayed after ADR 0181, all on `ubuntu-24.04`, one test at a time:
  `cavalry-raft --test snapshot` at run 1 of 20 (47410880191), on `master`
  (47410736604), and at run 2 of 20 with the directories on a second disk that was
  the same disk (47419786273); `cavalry-ffi --test allocations` at run 1 of 20
  (47419825543). The same programs on `macos-15`: 20 of 20.
- The allocation, read on a Mac at `abffc41a`: with the third window slowed to six
  seconds the test fails as it did on the runner, 5 allocations and 4 reallocations,
  every one on a `cavalry-conductor` thread in `close_if_done` and `remove_log` (work
  item 554). Not an allocation on the message path.
- `heavy.yml` on `kip`, started by a push of a throwaway branch and testing the
  branch `trial-553-heavy`: `just test --no-fail-fast -- --test-threads=4` took 10 min
  33 s, the build 14 s of it, and 116 of its 117 test programs passed, every cluster
  test among them (run 47444397322). PENDING-KIP-HOLDS.
- The one that failed there is `cavalry-ffi --test allocations`, in PENDING-ALLOC-COUNT
  (47442820935, 47444397322, and one of three under a probe in 47443949474): 6
  allocations and 4 reallocations in the cluster service's window, every one on a
  `cavalry-conductor` thread in `on_image_retired` and `remove_image_log`, a driver
  removing the log of an image that the cluster's start left behind, one to two
  seconds after the test begins. The same fault as on the hosted runner, a control
  plane's cleanup inside a counted window, met from the other side: there the test
  was slow enough for a linger of 5 s to end in a window, on `kip` it is fast enough
  for a retirement to. Work item 554.
- `gates (linux)` with the light tests, the same branch, a warm cache: 17 min 50 s,
  `just test-light` 9 min 41 s of it (run 47442842429). PENDING-LINUX-RUNS.
- `gates (macos)` with the light tests, the same branch: PENDING-MACOS.
- `just pre-release` on a Mac: PENDING-MAC.
- The check of the list: `scripts/test-light-test.py`, 19 tests on a made-up
  workspace and three on this one, among them that every test program is in a light
  command or listed whole, so that none is in neither.

## Consequences

`gates (linux)` no longer comes and goes with the runner it was given, and takes
about 18 minutes where it took 27. A pull request that breaks a heavy test and
was not run on a developer's machine merges green; the night finds it within a day.
The review loop's agent works on a hosted runner and runs `just test-light` there, so
a change of its own to the cluster is first held by the night: the reviewer's brief
says so.

Between the nights the C ABI's allocation test runs on developers' machines alone:
its one test counts beside three members, so the whole program is heavy. The
allocation tests of `cavalry-client`, which count the same core, stay in every pull
request. That test is also the one test that fails on `kip`, about one run in three
(Evidence), so until work item 554 changes what it counts, a night is red for it
about one time in three. A red night for a known work item is that work item's
(`/next-task`, rule 2), and 554 is the next work of the session that landed this: it
makes the count the message path's, and divides the program so that its windows on
one driver come back to every pull request.

We now maintain a list, a script and a nightly workflow, and a host has a second
duty. The soak shares `kip` with the tests for about 11 minutes a night;
the tests run at a lower priority, and work item 525 reads the soak. A test that
starts members some other way than `ConsensusModule::start`, as `cli.rs` does with
processes of the binary, is listed by its author: the check cannot see it.

Revisit when: a gate that stayed in the hosted job fails there for the runner (it
moves to `kip`); the night's run nears its bound; `kip` is given other work that the
tests disturb; or a macOS machine of our own becomes a runner, which would give the
heavy tests a night on macOS too.

## References

Work items 553 and 554 on the Brigade Board; the owner's two rulings of 2026-12-04 are
comments on 553. ADR 0180 (work item 552); ADR 0181; ADRs 0170 and 0182; ADRs 0016 and
0139; ADR 0034. `heavy-tests.txt`; `scripts/test-light.py`;
`.github/workflows/heavy.yml`; `docs/how-to/read-the-nightly-run-of-the-heavy-tests.md`;
`docs/how-to/check-a-commit-before-a-release.md`;
`docs/how-to/run-a-test-many-times.md`.
