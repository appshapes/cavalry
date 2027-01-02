# Check a commit before a release

A how-to page: one task, running every gate at the commit a release will be cut from,
on Linux and on a Mac, before the release's tag is made. For a commit on `master`,
GitHub's Linux runner runs every gate but the heavy tests, the tests that start
cluster members on drivers, and no macOS runner runs anything. So a release's commit
is given two more runs: every test on the host `kip`, the heavy ones among them, and
every gate on a Mac.
Why the gates are divided so is
[ADR 0183](../decisions/0183-run-the-heavy-tests-on-kip-each-night-and-the-light-tests-on-the-hosted-runners.md).

## Prerequisites

- `gh`, signed in, with write access to this repository.
- A Mac with the tools that [Implement a feature](implement-a-feature.md) lists under
  Prerequisites, and beside them what `just conformance` and `just miri` use: Node 24,
  the Go of `clients/go/go.mod`, Java 25, the .NET 10 SDK, `cbindgen` 0.29.4, and the
  nightly toolchain with Miri (`rustup toolchain install nightly --component miri`).
  The steps of the `gates` job in `.github/workflows/ci.yml` list each with its
  reason.
- A checkout of this repository on that Mac with no change in it: `git status
  --short` prints nothing.
- Nothing else that takes the Mac's processors for the next half hour. The cluster's
  tests wait on clocks, and a second run of tests beside them can fail them for the
  load.

## Steps

1. Name the commit. For a release from `master` it is the head of `master`:

   ```sh
   # ignore: reads the repository on GitHub
   git fetch origin
   git rev-parse origin/master
   ```

   You will see one commit id of forty characters. The steps below call it `<commit>`.

2. Read the gates that GitHub's Linux runner ran at it:

   ```sh
   # ignore: needs gh signed in; the commit is from step 1
   gh run list --workflow ci.yml --commit <commit> --json databaseId,conclusion --jq '.[] | "\(.databaseId) \(.conclusion)"'
   ```

   You will see `<run id> success`. A run that is still in progress prints an empty
   conclusion: wait for it. A failure stops the release until it is fixed forward and
   this page is started again at the new head.

3. Run the heavy tests on `kip` at the commit:

   ```sh
   # ignore: needs gh signed in, with write access
   gh workflow run heavy.yml
   gh run list --workflow heavy.yml --limit 1
   gh run watch <run id>
   gh run view <run id> --log | grep "heavy: testing"
   ```

   The run takes about 11 minutes. The last command prints `heavy: testing
   master at <commit>`, the commit that `kip` checked out: it must be the commit of
   step 1. When `master` has moved since, either start again from step 1 at the new
   head, or make a branch at the commit, push it, and start the run with `-f
   branch=<the branch>`.

4. Run every gate on the Mac at the commit:

   ```sh
   # ignore: takes a quarter of an hour or more, and changes what the checkout holds
   git switch --detach <commit>
   just pre-release
   ```

   `just pre-release` runs `just lint`, `just test`, `just docs`, `just lint-docs`,
   `just conformance`, `just loom`, `just miri`, `just quickstart`, `just package`,
   `just replay-check` and `just bench --messages 5000000`, in that order, and stops
   at the first that fails. It took 14 minutes 17 seconds on a MacBook Pro with an
   M5 Pro, 18 cores and 64 GB, with the build already made; a first build adds its
   own time. The last thing it prints is the bench harness's table of percentiles, which is a
   report: no baseline is compared on a Mac. A gate that fails prints its own
   message, and the release stops as in step 2.

5. Read the latency gate's last night:

   ```sh
   # ignore: needs gh signed in
   gh run list --workflow bench.yml --event schedule --limit 1
   ```

   You will see last night's run with a `✓`. The latency gate measures `master` each
   night on the bench hosts and takes no host for a commit
   ([Run the bench](run-the-bench.md), "When the nightly run is red"). For a commit
   that landed after that night began, `gh workflow run bench.yml` measures the head
   of `master` now.

6. Record the check on the release's work item: the commit, the run ids of steps 2, 3
   and 5, and that `just pre-release` passed on the Mac, with the Mac's model.

   ```sh
   # ignore: needs brigade, in a checkout of the team's
   brigade work-item comment <work item> <<'EOF'
   Checked before the release, at <commit>: ci <run id>, heavy <run id>, bench <run id>,
   and `just pre-release` on <the Mac's model>, all green.
   EOF
   ```

## How to verify it worked

- Steps 2, 3 and 5 each name a run that passed, and steps 2 and 3 name the commit of
  step 1.
- `just pre-release` ended with the bench harness's table and exit code 0: `echo $?`
  right after it prints `0`.
- The work item holds the comment of step 6.

## When it does not work

- **`just pre-release` stops in `just conformance`, at the JVM client's runner.** The
  `java` on the `PATH` is not Java 25, or there is none. With Homebrew's,
  `export PATH=/opt/homebrew/opt/openjdk@25/bin:$PATH`, and start again.
- **A cluster test fails on the Mac with a wait that ran out, and passes when run
  alone.** Something else took the processors. Stop it, and run the test program
  twenty times, `scripts/test-times.sh 20 -p <crate> --test <name>`
  ([Run a test many times in a row](run-a-test-many-times.md)). Twenty of twenty is
  the load's fault; one failure is a fault to fix before the release.
- **`just test` was killed, and `cavalry run` processes or disk images of
  `cluster_faults` are left on the Mac.** Its next run ends and detaches them, and
  names each. To do it by hand:
  1. List the processes and the disk images. Each names a directory
     `cavalry-faults-<number>-...`. Another run that goes on now has some there too.

     ```sh
     # ignore: lists what runs of cluster_faults have on this Mac
     ps axww | grep cavalry-faults-
     hdiutil info
     ```

  2. For each number, ask whether its run has ended, with `ps -ww -o command= -p
     <number>`. Without `-ww` the line is cut at the width of the terminal, and a run that
     goes on can look ended. When it prints nothing, or a line with no `cluster_faults` in
     it, the run has ended, and what has this number is left over. **Leave everything of a
     run that goes on.**
  3. End each process that is left over by its own process id, the first number of its
     line, and then detach each image that is left over by its device, such as
     `/dev/disk4`. A member that the test had held does not end on `kill`. When a process
     is still listed after ten seconds, end it with `kill -KILL`.

     ```sh
     # ignore: ends processes and detaches disk images that a killed run left
     kill <process id>
     kill -KILL <process id>
     hdiutil detach <device>
     ```

- **`heavy (kip)` fails.** Read it as
  [Read the nightly run of the heavy tests](read-the-nightly-run-of-the-heavy-tests.md)
  says, from step 2. The release waits for the fix.
- **The Mac has no Docker.** `just package` needs none on macOS: it uses the Mac's
  own Python 3, .NET SDK and JDK. On Linux it runs in a container
  ([Build a native artefact at the floor](build-a-native-artefact-at-the-floor.md)).
- **The week's run of the macOS gates is red.** It is no part of this check
  ([ADR 0182](../decisions/0182-run-the-macos-gates-each-week-and-not-at-a-release.md)),
  and it runs the light tests alone. Read it as
  [Read the weekly run of the macOS gates](read-the-weekly-run-of-the-macos-gates.md)
  says: a failure there that step 4 does not show is the clean machine's.
