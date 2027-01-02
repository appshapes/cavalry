# Read the nightly run of the heavy tests

A how-to page: one task, reading the run of the heavy tests that starts each night on
the host `kip`, and acting on one that is red. A heavy test is a test that starts
cluster members, consensus modules on drivers, three of them in most; the file
`heavy-tests.txt` at the repository's root lists them. Why they run on a host of our
own each night, and not on GitHub's runners for every commit, is
[ADR 0183](../decisions/0183-run-the-heavy-tests-on-kip-each-night-and-the-light-tests-on-the-hosted-runners.md).

The run is the workflow `heavy` (`.github/workflows/heavy.yml`). It starts at
05:37 UTC each day at the head of `master`, and whenever a person starts it. It has two
jobs. `tree` reads the branch's head on a hosted runner. `heavy (kip)` checks that
commit out on `kip`, a self-hosted runner, and runs `just test`: every test, heavy and
light, four tests of a program at a time. It is no check of a pull request and no run
of `ci`, so a red night turns no pull request red. It is still a red `master`: no
other run on Linux holds the cluster's tests but one of them, so a red night is read
the same day, ahead of the features.

Each run has a name that says what it ran. `every test at master` is a night, or the
night's run made again by hand. `every test at <branch>` is a branch's run, and `20
times at <branch>: <arguments>` is one command held to twenty runs. Only the first
kind says whether `master` is red.

## Prerequisites

- `gh`, signed in. Reading a run needs no more. Starting a run needs write access to
  this repository.
- `brigade`, for the commands of step 3 and step 6. They read and write the team's
  Brigade Board, where a work item is the unit of work
  ([Implement a feature](implement-a-feature.md), Prerequisites).

## Steps

1. List the last nights, the newest first:

   ```sh
   # ignore: needs gh signed in
   gh run list --workflow heavy.yml --event schedule --limit 3
   ```

   You will see one line for each night, each named `every test at master`. In a
   terminal the first column is a mark: `✓` for a night that passed, `X` for one that
   did not. A night that passed needs nothing more. A night that GitHub cancelled is
   not red: "When it does not work", below. The `/next-task` skill reads the newest
   runs of that name, a night's and a person's, before it names a task.

2. For a red night, read which test failed:

   ```sh
   # ignore: needs gh signed in; the run id is from step 1
   gh run view <run id>
   gh run view <run id> --log-failed
   ```

   The first command prints the two jobs with a mark beside each step. The second
   prints the failed step's log: the test program, the test and its message, and for
   each program that failed a line that ends ``to rerun pass `-p <crate> --test
   <name>` ``, or `` `-p <crate> --lib` `` for a crate's unit tests. Cargo goes on
   after a program fails, so one night can name several. Write down each line's
   arguments and the test: steps 3 to 6 use them. A failure of `tree` is not a
   test's: its message says what it could not read.

3. Find out whether somebody has read this failure already:

   ```sh
   # ignore: needs brigade, in a checkout of the team's
   brigade work-item list --all | grep "Heavy tests on master:"
   ```

   A work item for a red night has a title that begins `Heavy tests on master:` and
   then names the test. `brigade work-item show <number>` prints one.

   - One in Wanting or Doing names this failure: it is known. Comment on it with this
     run's id (`brigade work-item comment <number>`, the text on stdin) and stop.
   - One in Done names it, and this run began before it moved to Done: the fix
     landed after the run. Start the night's run again, `gh workflow run heavy.yml`,
     and read that run when it ends.
   - One in Done names it, and this run began after it moved to Done: the fix did not
     hold. Move it back with `brigade work-item move <number> doing`, comment with
     this run's id, and go to step 5.
   - None names it: go on.

4. Hold the failed test to twenty runs on `kip`, at the head of `master`:

   ```sh
   # ignore: needs gh signed in, with write access
   gh workflow run heavy.yml -f arguments='-p <crate> --test <name>'
   gh run list --workflow heavy.yml --limit 1
   gh run watch <run id>
   ```

   The arguments are the ones cargo's line of step 2 gave. With `arguments` the job
   runs that one `cargo test` command twenty times in a row through
   `scripts/test-times.sh`, four tests at a time as the night runs them, and stops at
   the first run that fails ([Run a test many times in a row](run-a-test-many-times.md)).
   `kip` is the same machine every night, so there is no runner to blame:

   - A run fails again: the failure is the tree's. Go on.
   - Twenty of twenty pass: the test fails once in many runs. That is a fault too, of
     the test or of what it tests. Go to step 6, and say in the work item that it
     passed twenty times after the night.

5. Find the change. The night's commit is the bad one, and the commit of the last
   night that passed is the good one:

   ```sh
   # ignore: needs gh signed in
   gh run view <run id> --log | grep "heavy: testing"
   gh run list --workflow heavy.yml --event schedule --status success --limit 1
   gh run view <that run's id> --log | grep "heavy: testing"
   git log --oneline <good commit>..<bad commit>
   ```

   Each `grep` prints `heavy: testing master at <commit>`: the commit that `kip`
   checked out, which the `tree` job read when the run started.

   A day of `master` is a few commits to a few dozen. Run the test at the bad commit
   on your own machine first, `cargo test -p <crate> --test <name>`: every session ran
   `just test` there before its commit, so a test that fails there too is found by
   `git bisect start <bad commit> <good commit>` and `git bisect run cargo test -p
   <crate> --test <name>`. When it passes on your machine and fails on `kip`, the
   failure needs Linux. Search on `kip` then: make a branch at a chosen commit, push
   it, and start the workflow with `-f branch=<the branch>` and the arguments of
   step 4, and without `--ref`. The run is then `master`'s copy of the workflow, the
   only copy that is given `kip`, and it checks out the branch's tree, so a branch
   from before this workflow landed runs too.

6. Act on it, and record it. Whoever reads the red night first acts: a session that
   `/next-task` gave the task to, or a person whom GitHub notified of the failed run.
   Add the work item, with the title's first words as below, so that step 3 finds it:

   ```sh
   # ignore: needs brigade, in a checkout of the team's
   brigade work-item add --tag cavalry <<'EOF'
   Heavy tests on master: <the crate, the test program and the test>

   What failed and its message, the run's id, the result of the twenty runs, the
   first bad commit and its work item.

   ## Done when

   - The test holds twenty runs in a row on kip at the fix's commit.
   - A run of `heavy` at the head of `master` is green.
   EOF
   ```

   Then fix it forward in a pull request, as any change
   ([Implement a feature](implement-a-feature.md)). Tell the session whose commit it
   was. After the fix lands, start the run by hand, below. Its green run is the
   night's result, and the work item moves to Done with that run's id in its landing
   comment.

## Run it by hand

```sh
# ignore: needs gh signed in, with write access
gh workflow run heavy.yml
gh workflow run heavy.yml -f branch=<branch>
gh run list --workflow heavy.yml --limit 1
gh run watch <run id>
```

The first command runs `just test` on `kip` at the head of `master`, as the night
does. The second runs it at the head of a branch of this repository: for a change to
the cluster that you want to see on Linux before its pull request opens, and for a
release's commit ([Check a commit before a release](check-a-commit-before-a-release.md)).
The input is a branch's name. A commit id, a tag and a pull request's ref are refused,
so that `kip` runs only what a person with write access pushed here. Two settings of
GitHub's keep everything else off the host: a pull request from outside waits for a
maintainer's approval before any workflow runs for it, and the runner group that holds
`kip` gives it to this workflow and `bench.yml` as they stand on `master`, and to no
branch's copy of them
([ADR 0183](../decisions/0183-run-the-heavy-tests-on-kip-each-night-and-the-light-tests-on-the-hosted-runners.md),
Decision 7).

`kip` is not a new machine for each run, and a test is code. Two kinds of branch are
told apart
([ADR 0228](../decisions/0228-run-a-sessions-branch-on-kip-before-a-person-has-read-it.md)).
A team member there is a person with write access to this repository, and a session that
works for that person.

- **A session's branch:** its tree holds no line that an app, the agent on GitHub or
  Dependabot, wrote and `master` has not. It may run before a person has read its diff.
  Start it with `gh workflow run heavy.yml -f branch=<branch>`, the second command at the
  head of this section, and never over `ssh`. Look first that no run is in progress
  or waiting, `gh run list --workflow heavy.yml --limit 5`: a second run that waits
  cancels the one that waited before it. Start none from 05:00 UTC until the night's run
  has ended, and none before that which could still be going at 05:37 UTC.
- **Every other branch:** a person reads the app's commits first, also where a session
  copied that work into a commit of its own.

Look for an app's work by its content, before each run of a branch:

```sh
# ignore: needs the commit here, and origin to be this repository on GitHub
python3 scripts/agent-work.py <commit>
```

- **Exit 0,** `holds no line that an app wrote and master has not`: go on to the accounts
  below. Its silence is a sign and no proof. The head of the script lists what it cannot
  see, a line that somebody changed after the app wrote it among them.
- **Exit 1:** it names the app's commits and the files that hold their lines. Start no run
  until a person has read those commits, and write on the work item who read which: the
  script goes on naming them. Lines can also stand there by chance, as an old line of the
  agent's that somebody wrote again. Then write on the work item which lines they are and
  why they are no work of an app's, and go on.
- **Exit 2:** it could not look. Start no run. Fetch the commit when this clone does not
  have it. Where `origin` is another clone, give this repository's address on GitHub as
  the second argument.

Then look at the accounts that wrote the branch's own commits:

```sh
# ignore: needs gh signed in, with write access, and the branch pushed to this repository
gh api --paginate repos/appshapes/cavalry/collaborators \
  --jq '.[] | select(.permissions.push) | .login' | sort -u
gh api --paginate "repos/appshapes/cavalry/compare/master...<branch>" \
  --jq '.commits[] | .author.login // "(no account)"' | sort -u
```

The first command prints the team members, one account on GitHub a line. The second
prints the account of each commit of the branch that is not on `master`, once each. A
line of the second that is no line of the first makes the branch the other kind:

- `github-actions[bot]`: the agent on GitHub. Its commits carry the name `claude[bot]`,
  and GitHub links them to this account.
- `dependabot[bot]`: Dependabot.
- `(no account)`: a commit whose email GitHub links to no account. When it is your own
  commit, add that email to your account on GitHub, and run the command again.

## How to verify it worked

- Step 1 lists last night's run, and it passed.
- The run held the two jobs, and `kip` ran the tests:

  ```sh
  # ignore: needs gh signed in; the run id is from step 1
  gh run view <run id> --json jobs --jq '.jobs[] | "\(.name) \(.conclusion)"'
  ```

  You will see two lines, `tree success` and `heavy (kip) success`.
- After a fix, the run you started by hand is the newest line of `gh run list
  --workflow heavy.yml --limit 1`, and it passed.

## When it does not work

- **No run is listed for last night.** GitHub starts a schedule late when it is busy,
  and can skip one. It also stops the schedules of a public repository that has had no
  activity for 60 days. `gh workflow list --all` prints each workflow's state, which
  is `active` while its schedule runs, and `gh workflow enable heavy.yml` starts it
  again. Start the night's run by hand.
- **`heavy (kip)` stays `queued`.** The runner on `kip` takes one job at a time, and a
  second run waits behind the first. When no run is in progress, one of two things
  holds. The run was started with `--ref <branch>`, so it is the branch's copy of the
  workflow, which the runner group gives no runner: GitHub cancels it after a day;
  cancel it and start it again with `-f branch=<branch>`. Or the runner is not
  listening: `gh api orgs/appshapes/actions/runners --jq '.runners[] | "\(.name)
  \(.status)"'`, which needs an owner of the organization, prints `kip offline`. On
  `kip`, `sudo systemctl status 'actions.runner.*'` says why, and `sudo systemctl
  restart 'actions.runner.*'` starts it again.
- **A night's run reads `cancelled`.** One run holds `kip` and one more waits; a run
  that starts while another waits takes the waiting one's place, and GitHub cancels
  the one that waited. A night that waited behind a person's run and was replaced by
  a second one is cancelled so. It is no red night: start it by hand.
- **A red `heavy` shows on `master`'s head commit, and the night was green.** Every
  run that is given `kip` is a run of `master`'s copy of this workflow, a branch's
  run and a hold among them. The run's name says which it was.
- **`tree` fails with `this repository has no branch named ...`.** The input names a
  branch that is not pushed here, or a commit id or a tag. Push the branch, or make
  one at the commit, and name it.
- **A test fails with `No space left on device`, or a driver is refused a log
  buffer's room.** The tests' directories are on `kip`'s disk, under the runner's own
  temporary directory, which the runner empties before and after every job. `df -h
  /home/runner/actions-runner/_work` on `kip` prints what is left; the soak's volume
  is another one and is not the tests' to use
  ([Set up a soak host](set-up-a-soak-host.md)).
- **Every cluster test fails at once, with waits that ran out.** Something else is
  taking `kip`'s processors or its disk. `uptime` there prints the load: the soak
  alone is about 1.5. Find what runs, and start the night again when it has ended.
