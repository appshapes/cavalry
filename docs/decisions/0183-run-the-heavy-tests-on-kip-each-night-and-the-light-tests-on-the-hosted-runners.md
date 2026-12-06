# 0183. Run the heavy tests on kip each night, and the light tests on the hosted runners

- **Status:** Accepted
- **Date:** 2026-12-06
- **Invariants affected:** 1, 2, 3; the gates that hold them in the cluster's tests run
  each night and before a release, on a host of our own, and no longer for every pull
  request
- **Supersedes:** 0181. With it goes, of ADRs 0170 and 0182, that the week's macOS run
  holds every test: it holds the light tests. And ADR 0182's "A release waits for no
  macOS run" now reads of GitHub's runner alone: a release waits for `just
  pre-release` on a Mac (Decision 5). And of ADR 0034's Consequences, that `kip`'s
  runner is removed: `kip` has a runner, and this ADR gives it its work

## Context

Since ADR 0180 the gates jobs run on GitHub's own runners. `gates (linux)` on
`ubuntu-24.04`, four cores, 16 GB and a 7.9 GB `/dev/shm`, then failed in `just test`
in the tests of three-member clusters, a different one each run (work item 553). ADR
0181 ran each program's tests one at a time there, which ended the failures for
memory. One kind stayed that is the runner's: `cavalry-raft`'s `snapshot` tests outran
their 60 s waits, or a recording's stop was not read within its 1 s, on the runs whose
runner had one slow virtual disk, and passed on the runs whose runner had a local NVMe
drive. The same commit, `1f5b21eb`, was red on `master` (run 47410736604), and the
next commit green (run 47431231825).

That is a fault of the arrangement and not of a test. A cluster test starts three
drivers, each with its threads, its log buffers of 192 MiB a publication and its
recordings on a disk, and waits on the product's own timeouts. Its verdict needs a
machine whose processors, memory and disk are known. A hosted runner's are not ours
and differ from one run to the next. The owner's direction on work item 553,
2026-12-04: "I really think we are asking too much of a runner, to do throughput and
latency checks", with such checks to move to a developer's machine before a release,
or to one of our self-hosted runners.

A second failure there looked the same and is not: `cavalry-ffi`'s allocation test
found five allocations on some runs and none on others. It is a fault of the test,
on any machine (Evidence; work item 554), and moving it cures nothing.

Three machines of the house are self-hosted runners already: `bench` and `grip`, the
latency gate's hosts, and `kip`, the soak's host, 14 cores as 20 processors and 64 GB.
ADR 0034 took `kip` out of the latency gate and removed its runner. A runner was
registered on it again on 2026-11-26, and no workflow on `master` names its label.
ADR 0034 left `kip` for a band in its p99.99 that has no cause on record, the
likeliest being its two kinds of core. That does not touch a test that waits ten
seconds for an election.

## Decision

The tests of `just test` are of two kinds. A **heavy test** starts cluster members,
consensus modules on drivers; `heavy-tests.txt` lists them, by test program and, where
a program is heavy only in part, by test. Every other test is a **light test**.

1. `just test` runs every test, as before. `just test-light` runs the light tests:
   `scripts/test-light.py` selects them with cargo's own flags, a package at a time.
2. `ci.yml`'s `gates` job runs `just test-light` where it ran `just test`, side by
   side as cargo runs them, on Linux for every pull request and every commit on
   `master`, and on macOS each week. Every other gate stays, among them two that the
   session first meant to move. `just replay-check` stays: it is the one replay gate
   of invariant 1 that a pull request has. The bench harness stays, by the owner's
   ruling of 2026-12-06, for the one thing of it that needs no quiet host: it fails
   when a measured loop allocates, a C ABI's row among them, and nothing compares its
   numbers there. And one heavy test stays on Linux as a step of its own, `just
   throttle-cgroup`: the CPU-throttle test under a cgroup's quota, which only that
   runner can give it.
3. A new workflow, `heavy.yml`, runs `just test --no-fail-fast`, every test, on `kip`
   each night at 05:37 UTC at `master`'s head: four tests of a program at a time, the
   tests' directories on `kip`'s disk, at a lower priority than the soak. It is no
   required check. A red night is a red `master`, read the same day
   (`docs/how-to/read-the-nightly-run-of-the-heavy-tests.md`), and `/next-task` gives
   it out under its first rule.
4. By hand `heavy.yml` runs every test at a branch of this repository, or one `cargo
   test` command many times in a row, four tests at a time as the night: a heavy test
   is held to twenty runs on `kip`, not on a hosted runner.
5. Before a release, the release's commit is given every test on `kip`, and `just
   pre-release` on a Mac (`docs/how-to/check-a-commit-before-a-release.md`). The
   owner's ruling of 2026-12-04 put the heavy checks on macOS on a developer's Mac
   before a release, by one recipe. The recipe is every gate and not the heavy tests
   alone: `just test` is the one command that runs the heavy tests, the other gates
   add about four minutes to the ten of `just lint` and `just test`, and a second
   selection would be one more list to keep. No hosted macOS run is started for a release, as ADR 0182 decided.
6. `just lint` holds the list as far as a reading of the source can. Every line names
   a test program that is there, and every test a line names is in its program. A
   test program under `tests/` whose source calls `ConsensusModule::start`, in its own
   file or in a file it includes, is listed whole. A library's unit tests that call
   it are in a module the list names by its path; one test's name does not cover
   its file. A binary's unit tests that call it are refused, and the bench harness's
   own. The reading is written to give a finding where it is in doubt:
   `scripts/test-light.py` says which files it takes for a target's, and what it
   cannot see.
7. Two settings of GitHub's, and not a workflow's shape, keep a stranger's code off
   `kip`, `bench` and `grip`, by the owner's ruling of 2026-12-04. The repository
   asks a maintainer's approval before any workflow runs for a pull request of any
   outside contributor. The runner group `cavalry`, which holds the three hosts, gives
   its runners to `bench.yml` and `heavy.yml` as they stand at `refs/heads/master`,
   and to no other workflow and no branch's copy of those. `heavy.yml` adds its own
   part, as `bench.yml` does: its input is a branch's name, resolved in this
   repository on a hosted runner. A run of a branch's copy of either, one started
   with `--ref <branch>`, is given no runner and waits a day until GitHub cancels
   it. So `heavy.yml`'s concurrency group carries the ref of its copy, and such a
   run holds no place that a night's run needs.

A developer's machine runs `just test` before each commit, as before: it is where a
change meets the heavy tests first, and on macOS the only place between releases.

## Alternatives considered

- **Keep every test on the hosted runner and fix each test as it fails.** Lost: the
  owner's direction, and the evidence. ADR 0181's flag ended the failures for memory
  and left the failures for the disk: the snapshot tests fail there for the disk
  the run was given. A wait long enough for the slowest disk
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
  the tutorial of invariant 5. None has failed on the hosted runner for the runner.
  They take 21 s, 3 min 24 s and 13 s there (run 47431231825). One that fails for the
  runner and not for the tree moves to `kip`, by the rule of this ADR. The session
  that landed this asked the owner about the heavy tests "plus the bench report and
  replay-check", and then kept `just replay-check` on reading what it holds; this
  line is that correction.
- **Take the bench harness out of the hosted job**, as that question to the owner
  said. Lost, the owner's ruling of 2026-12-06 among three options: "Keep it, as an
  allocation check". ADR 0139 left the harness in the job for its count of
  allocations when the latency gate left, the step takes 22 s, and with the C ABI's
  allocation test a heavy test it is the count through the C ABI that a pull request
  has. It may leave when work item 554 brings that test back to every pull request.
- **Run the CPU-throttle test on `kip` alone, as the other heavy tests.** Lost: on
  `kip` the runner's user has no `sudo`, so the test throttles its member by stopping
  its process, as on a Mac, and gate 3's own case, a cgroup's quota, would run on no
  machine. Giving that user `sudo` for `systemd-run` is root for whatever a branch's
  tests do there. The hosted runner has both, and the test passed there in the three
  runs read, throttled in 50 of 50 periods (47431231825, 47459802681, 47675901102).
- **Mark the heavy tests in their own files, with a `cfg` that the hosted job sets.**
  Lost: a flag in `RUSTFLAGS` gives every crate a second build, the job would build
  the workspace twice or run its other gates on a build no user makes, and a part of a
  test program can be left out by name without it.
- **Split `crates/cavalry/tests/cli.rs` and the library tests of `cavalry-raft` into
  heavy and light files.** Lost: `cargo test -- --skip <name>` leaves a test or a
  module out of a program with no file moved, and the check holds the names.
- **Keep `-- --test-threads=1` on the hosted runner (ADR 0181).** Lost: it was for
  cluster tests side by side, which no longer run there. The light tests side by side
  passed in three runs of three (Evidence).
- **Let `kip` run as many tests at a time as it has processors.** Lost: the twenty
  snapshot tests that run, side by side, failed the first run of a hold (run
  47446025479). Four at a time, the number the tests were written beside, held twenty
  of twenty.

## Evidence

- The weight, from `master`'s green run 47431231825 on `ubuntu-24.04` (27 min 15 s,
  `just test` 18 min 37 s of it, one test at a time): the test programs took 944 s
  by the test harness's own lines, fourteen of the fifteen that are heavy whole 344 s
  of that, and the two that are heavy in part 69 s. The fifteenth, `throttle`, prints
  no such line and took 11 s. `just bench --messages 5000000` took 22 s.
- The failures that stayed after ADR 0181, all on `ubuntu-24.04`, one test at a time:
  `cavalry-raft --test snapshot` at run 1 of 20 (47410880191), on `master`
  (47410736604), and at run 2 of 20 with the directories on a second disk that was
  the same disk (47419786273); `cavalry-ffi --test allocations` at run 1 of 20
  (47419825543). The same programs on `macos-15`: 20 of 20.
- `gates (linux)` with the light tests, from the branch `trial-553-heavy`, a warm
  cache, four runs of four green. Three were of the job without the harness's step,
  which the session had taken out and the owner's ruling put back: 17 min 50 s with
  `just test-light` 9 min 41 s of it and the light test programs 417 s
  (47442842429); 16 min 9 s (47446223840); 16 min 2 s with `just throttle-cgroup`,
  11 s, throttled in 50 of 50 periods (47459802681). One was of the job's steps as
  they land: 16 min 9 s, `just test-light` 8 min 12 s, `just throttle-cgroup` 11 s
  and the harness 19 s (47675901102).
- `gates (macos)` with the light tests, the same branch, no cache: 29 min 43 s, at
  the third attempt of run 47442848332. The first two failed in one light test,
  `cavalry-client --test subscription`, which fails on that runner without this
  change: two runs at `master` that day show it (47400105185, 47446117524), and one
  at a measuring branch (47419790766). Work item 555.
- `heavy.yml` on `kip`, started by a push of a throwaway branch: `just test
  --no-fail-fast` took 10 min 33 s and 10 min 37 s (runs 47444397322, 47459879723),
  the build 14 s (47442820935). In each of four whole runs (47444397322, 47446025479
  twice, 47459879723) every test program of the workspace passed but one, every
  cluster test among them; the bench harness's own unit tests, the recipe's second
  command, did not run after that one. `cavalry-raft --test snapshot`, the program
  that failed on the hosted runner: 20 of 20 at four tests at a time, 42 s to 47 s a
  run (47459879723).
- The one that fails on `kip` is `cavalry-ffi --test allocations`: in five runs of
  five of `just test` (47442820935, 47444397322, 47446025479 twice, 47459879723) and
  in one of three under a probe (47443949474). The probe printed each allocation's
  backtrace: 6 allocations and 4 reallocations in the cluster service's window, every
  one on a `cavalry-conductor` thread in `on_image_retired`, `remove_udp_image` and
  `remove_image_log`, a driver removing the log of an image that the cluster's start
  left behind, two seconds after the test begins. On the hosted runner, read
  on a Mac at `abffc41a` by slowing the third window to six seconds, it was 5
  allocations and 4 reallocations on a `cavalry-conductor` thread in `close_if_done`
  and `remove_log`, a closed publication's removal after its linger of 5 s. Neither
  is an allocation on the message path. Both are a control plane's cleanup inside a
  window that counts every thread: a slow machine meets the one, a fast machine the
  other. Work item 554.
- The CPU-throttle test on `kip`: "throttled by SIGSTOP and SIGCONT (`sudo -n
  systemd-run --scope` ran no command as this user)" (47444397322).
- The runner group's list: a branch's copy of `heavy.yml` that the list does not
  name ran its hosted job, and its job for `kip` waited a day for a runner and was
  cancelled (47459891646), while the copy the list named for the trial ran
  (47459879723), and `bench.yml`'s nights of 2026-12-05 and 2026-12-06 took their
  hosts as before (47493516210, 47622329066).
- `just pre-release` on a Mac, a MacBook Pro with an M5 Pro, 18 cores and 64 GB, the
  build already made: 14 min 17 s, every recipe green.
- The check of the list: `scripts/test-light-test.py`, on a made-up workspace and on
  this one, among its tests that every test program is in a light command or listed
  whole, so that none is in neither.

## Consequences

`gates (linux)` no longer comes and goes with the runner it was given, and takes
about 16 minutes where it took 27. A pull request that breaks a heavy test and was
not run on a developer's machine merges green; the night finds it within a day. The
review loop's agent works on a hosted runner and runs `just test-light` there, so a
change of its own to the cluster is first held by the night, or by a run a person
starts at its branch after reading the diff: the agents' briefs say so.

Two allocation counts are heavy tests and no longer run for a pull request:
`cavalry-ffi`'s `allocations` and `cavalry-raft`'s `module_allocations`. The
allocation tests of `cavalry-client`, `cavalry-raft`'s `allocations` and
`sessions_allocations`, and the harness stay in every pull request.

The night is red until work item 554 lands. `kip`'s verdict is meant to be the
tree's, and for `cavalry-ffi --test allocations` it is: the test counts a conductor's
cleanup, and on `kip` that lands in a window in every run of `just test` so far.
Work item 554 makes the count the message path's, and divides the program so that
its windows on one driver come back to every pull request; it is the next work of
the session that landed this, and its title begins `Heavy tests on master:`, so that
`/next-task` reads a red night as that work item's.

We now maintain a list, a script, a nightly workflow and two settings, and a host has
a second duty. The soak shares `kip` with the tests for about 11 minutes a night. The
tests run at a lower priority, which bounds what they take of the processors and not
of the drive that the soak's volume shares; work item 525 reads the soak. The check
of the list reads source: a test that starts members as processes of the binary, a
call through a helper of a library, through a macro or under another name, and a
documentation test are the author's to list, with the rest of what the script's
header names.

Every run of `heavy.yml` that is given `kip` is a run of `master`'s copy of it, a
branch's run and a hold of one command among them, so a red one shows on `master`'s
head commit beside the night's.
The run's name says which it was, and `/next-task` reads the runs by name.

A copy of `bench.yml` or `heavy.yml` on a branch gets no host, so a change to either
can no longer be tried on the hosts from a branch: the owner adds the branch's copy
to the runner group's list for the trial, as was done for this one, and takes it out
after. A branch's tests still run there through the `branch` input, which is what
write access means: `kip` is not made new for each run, so a branch that an agent
wrote is run there after a person has read its diff.

`bench.yml`'s concurrency group stays the one name `bench`, since its jobs on two
hosts must not run beside another run's. A run of a branch's copy of it therefore
keeps the group until it ends, as GitHub holds a group for a run that waits, and the
night's run waits behind it: such a run is cancelled by hand, `gh run cancel <run
id>`, when it is seen. No page tells a reader to start one.

ADR 0182's consequence, that a release's commit "may reach users with no macOS gates
run at it", no longer holds: `just pre-release` runs them on a Mac.

Revisit when: a gate that stayed in the hosted job fails there for the runner (it
moves to `kip`); work item 554 has landed (the harness may leave the hosted job); the
night's run nears its bound; `kip` is given other work that the tests disturb; `kip`
gains a cgroup the runner's user may set without `sudo` (the throttle step may
leave); or a macOS machine of our own becomes a runner, which would give the heavy
tests a night on macOS too.

## References

Work items 553, 554 and 555 on the Brigade Board; the owner's four rulings, of
2026-12-04 and 2026-12-06, are comments on 553. ADR 0180 (work item 552); ADR 0181;
ADRs 0170 and 0182; ADRs 0016, 0047 and 0139; ADR 0034. `heavy-tests.txt`;
`scripts/test-light.py`; `.github/workflows/heavy.yml`;
`docs/how-to/read-the-nightly-run-of-the-heavy-tests.md`;
`docs/how-to/check-a-commit-before-a-release.md`;
`docs/how-to/run-a-test-many-times.md`; `docs/how-to/set-up-a-bench-host.md`, step 2.
