# Run a test many times in a row

A how-to page: one task, running one test program many times in a row, on a laptop,
on both of CI's hosted runners or on the host `kip`, to hold a test to more than one
pass or to find a failure that comes once in many runs. Why a test that waits on a
clock is held to twenty runs is
[ADR 0077](../decisions/0077-elect-the-leader-by-vote-and-close-a-ballot-on-the-members-heard.md),
"Evidence": what the implementation proves goes in its commit messages, the twenty
runs of the tests of three drivers on the loopback among it. Those ran on both of
CI's hosted runners then; since
[ADR 0183](../decisions/0183-run-the-heavy-tests-on-kip-each-night-and-the-light-tests-on-the-hosted-runners.md)
they are heavy tests and run on `kip` and on a Mac, as the third paragraph says.

Which runner a test needs, and when: a new or changed test that waits on a clock, a
socket or another process needs both, before its pull request opens. `ci` then runs
it on Linux for every change, where a failure that comes and goes stops every pull
request. On macOS it runs once a week
([ADR 0170](../decisions/0170-run-the-macos-gates-each-week-and-at-a-release-and-not-for-every-commit.md)),
so these twenty runs are the only ones on the macOS runner that name the change. A
laptop's twenty passes do not stand in for them: the runner is a slower machine, and
a race that the laptop passed 20 of 20 failed there (ADR 0170, "Evidence").

A heavy test is the exception. It is a test that starts cluster members, consensus
modules on drivers, and `heavy-tests.txt` at the repository's root lists every one:
the `cluster` program of the steps below is one. The hosted runners do not run the
heavy tests, for a change or for these runs: there they passed or failed with the
runner's memory and disk. One is kept there as a step of `ci`, the CPU-throttle test
under a cgroup's quota, which only that runner can give it
([ADR 0183](../decisions/0183-run-the-heavy-tests-on-kip-each-night-and-the-light-tests-on-the-hosted-runners.md)).
The host `kip`, a self-hosted Linux runner, runs every test each night, so a new or
changed heavy test needs twenty runs on `kip` and twenty on a Mac before its pull
request opens.

## Prerequisites

- `cargo`, as for every gate.
- A machine that runs nothing else that is timed. Two test runs at once on one machine
  slow each other's clocks, and a test that waits on a clock may then fail for the load
  and not for itself.
- For the runs on CI's runners and on `kip`: `gh`, signed in with write access to the
  repository.

## Steps

1. Choose the test by the arguments `cargo test` takes: the crate, the test program,
   and a filter when you want one test of it. For the tests of three cluster members
   over three drivers:

   ```sh
   cargo test -p cavalry-raft --test cluster
   ```

   You will see the program's tests run once and `test result: ok. N passed`, with N
   the number of tests you meant to run. A filter that matches no test gives `running
   0 tests` and `0 passed`, and passes: correct the filter before step 2.

2. Run it twenty times in a row on this machine:

   ```sh
   scripts/test-times.sh 20 -p cavalry-raft --test cluster
   ```

   The script builds once, then runs the command twenty times. You will see each run's
   own output, one line after each run, and one line at the end:

   ```text
   test-times: run 1 of 20 passed in 15 s
   ...
   test-times: 20 of 20 runs passed
   ```

   At the first run that fails the script stops, with that run's output above its last
   line and the run's exit code as its own:

   ```text
   test-times: run 7 of 20 failed with exit code 101 after 14 s; its output is above, and the 13 runs after it were not made
   ```

   To see what a test prints, give the test program `--nocapture` after `--`, as
   `cargo test` takes it: `scripts/test-times.sh 20 -p cavalry-raft --test cluster --
   --nocapture`.

3. Run it twenty times in a row where CI runs it, at a branch that is pushed. Which
   command depends on the test.

   A heavy test, as `cluster` is, runs on `kip`. `kip` is not made new for each run,
   so a run at a branch that no person has read holds the terms of
   [ADR 0228](../decisions/0228-run-a-sessions-branch-on-kip-before-a-person-has-read-it.md).
   [Run it by hand](read-the-nightly-run-of-the-heavy-tests.md#run-it-by-hand) gives
   the commands for them and what each result means. Start the run only when all
   three hold:

   - `python3 scripts/agent-work.py <commit>`, with the commit at the branch's head,
     exits 0, and every account that wrote the branch's commits has write access to
     this repository. When one of the two fails, the branch holds an app's work, the
     agent's on GitHub or Dependabot's, and a person reads those commits first.
   - `gh run list --workflow heavy.yml --limit 5` shows no run in progress or waiting.
     `kip` takes one job at a time and GitHub keeps one run waiting: a run started
     while another waits takes its place, and GitHub cancels the one that waited, a
     night's among them.
   - The night's run, due at 05:37 UTC, cannot be kept waiting. Start none from 05:00
     UTC until the night's run has ended, and none before 05:00 UTC that could still
     be going at 05:37 UTC. A run takes the build and twenty times the `passed in N s`
     of step 2, and at most the job's bound of 90 minutes ("When it does not work",
     below).

   Then start it:

   ```sh
   gh workflow run heavy.yml -f branch=<branch> -f arguments='-p cavalry-raft --test cluster'
   ```

   The workflow reads the branch's head on a hosted runner and runs the script of
   step 2 at that commit on `kip`, as the job `heavy (kip)`. The Mac's twenty runs are
   step 2, on a Mac.

   A light test, any test that `heavy-tests.txt` does not list, runs on both of CI's
   hosted runners, at a branch that holds both `scripts/test-times.sh` and
   `.github/workflows/test-times.yml`. A branch made from `master` after
   `.github/workflows/test-times.yml` landed on `master` holds both; a branch made
   before that holds neither until it merges `master` ("When it does not work",
   below):

   ```sh
   gh workflow run test-times.yml --ref <branch> -f arguments='-p cavalry-client --test cluster_session'
   ```

   The workflow runs the script of step 2 once on the Linux runner and once on the
   macOS runner, as the jobs `test times (linux)` and `test times (macos)`.

   For either workflow, `-f times=50` asks for another count, from 1 to 1000, as many
   as fit in the job's 90 minutes ("When it does not work", below). No push and no
   pull request starts either, and neither is a check of a pull request.

4. Find the run and wait for it:

   ```sh
   gh run list --workflow heavy.yml --limit 3
   gh run list --workflow test-times.yml --limit 3
   gh run watch <run id>
   ```

   You will see `heavy (kip)` end with success when all twenty runs passed on `kip`,
   and for a light test both of `test-times`'s jobs.

5. Put the run's link where the evidence belongs: in the pull request body of the change
   the test is for, with the count and both jobs' results, or on the work item of the
   failure you were looking for.

## How to verify it worked

- `gh run view <run id> --log | grep 'test-times:'` prints the lines of step 2, for
  `kip` or for both hosted runners. The last line of each job is `test-times: 20 of
  20 runs passed`.
- `gh run view <run id> --log | grep 'test result:'` prints one line for each test
  program each run ran, `test result: ok. N passed; 0 failed; ...`. Check that N is
  the number of tests you meant to run. The script counts a run that ran no test as a
  pass, so twenty runs of a filter that matches nothing also end `20 of 20 runs
  passed`, each with `0 passed`; that is no evidence.

## When it does not work

- `test-times: run 7 of 20 failed with exit code 101 ...`: the test failed. The
  failed run's output is in the job's log, above that line. A failure that comes once
  in many runs is a finding, not a reason to run again: read the test's own message,
  look for what the test waited on, and record the run's link and the message on the
  work item before changing anything. A test that fails only when another test run shares
  the machine is a test that depends on the machine's load; say so on the work item, with
  both runs.
- A test of a cluster fails on a slow Linux machine alone, as it did on the hosted
  Linux runner before these tests moved to `kip` (ADR 0183), with an entry in the log
  that the test did not offer, a session that is closed, or `offer refused (election)`:
  the test stood its cluster still. One thread of a test drives every member's duty
  cycle and sends its sessions' keepalives, and a cluster's timeouts are of real
  time: after 10 s with nothing from its leader a follower holds an election, and
  after 10 s with nothing from a session its leader closes it. A step of the test
  that waits on a driver or a disk stops all of that for as long as it takes.
  Measured on the Linux runner in run 45507357539, a member's start took 1.5 s to
  2.2 s and a service's snapshot 1.7 s to 2.9 s, where a laptop takes a few
  milliseconds; three snapshots in a row stood a cluster still for 7.5 s. In
  `crates/cavalry-raft/tests/snapshot.rs`, `meanwhile` runs such a step on a thread
  of its own while the members and the keepalives go on. A failing test of that
  file prints, on standard error, each step that took 200 ms or more and each
  second or more in which its members stood still; and the message of a refused
  offer, of a refused request for a snapshot and of a wait that ran out says what
  each member counted of its elections, their cause, and its sessions timed out.
  Read those lines first. To be a slow runner on any machine, slow every such
  step: `CAVALRY_TEST_STEP_DELAY_MS=4000 cargo test -p cavalry-raft --test snapshot`
  takes two minutes and fails a test that takes three such steps in a row on its
  own thread. With 11000, above the timeouts, one such step fails its test; name
  the test, since the whole file then takes more than half an hour. The other test
  programs that drive three members from one thread have the same loops and no
  such helper yet (work item 446).
- A job ends without success and with no `test-times: N of N runs passed` line, and
  its log ends with GitHub's notice that the job has exceeded the maximum execution
  time of 90 minutes: the runs did not fit in the job's bound. Each job that makes
  the runs, `test times (linux)`, `test times (macos)` and `heavy (kip)`, stops at 90
  minutes, its `timeout-minutes`, and the checkout, the toolchain and the build take
  part of them before the first run. The count times the
  time of one run, the `passed in N s` of step 2, has to fit in the rest, and a
  runner can be slower than your laptop. Measured on the hosted Linux runner, in the
  `gates (linux)` job of run 47442842429: the slowest light test program,
  `cavalry-raft`'s `timer_search`, takes 93.7 s, so about 50 runs of it fit.
  Measured on `kip`, in run 47459879723: the slowest heavy one, `cavalry-raft`'s
  `snapshot`, takes 42 s to 47 s, so about 110 runs of it fit. 1000 runs fit for
  neither. The runs whose `passed` lines the log holds did pass. Ask for fewer, or start the workflow more than once and put each workflow
  run's link and count on the work item.
- `gh workflow run` stops with `HTTP 422` and `Workflow does not have
  'workflow_dispatch' trigger`: the branch does not hold
  `.github/workflows/test-times.yml`, because it was made from `master` before that
  file landed on `master`. Merge `master` into the branch and push it, then start the
  workflow again:

  ```sh
  git pull --no-rebase --no-edit origin master
  git push
  ```

  `--no-rebase` makes the pull a merge, as this repository's branches take `master`.
  Without it, a git that has no `pull.rebase` setting refuses a branch that has moved
  apart from `master`, with `Need to specify how to reconcile divergent branches`.

- `gh workflow run` stops with `HTTP 422` and `No ref found for: <branch>`: the
  branch is not on origin. Push it, then start the workflow again.
