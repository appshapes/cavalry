# 0228. Run a session's branch on kip before a person has read it

- **Status:** Accepted
- **Date:** 2027-01-01
- **Invariants affected:** 1, 2, 3; the tests that hold them in the cluster can run on
  Linux, on a host of our own, before a change merges and not only the night after
- **Supersedes:** of ADR 0183, the last sentence of its Consequences on a branch's run,
  "a branch that an agent wrote is run there after a person has read its diff", for the
  branches this ADR names. The rest of ADR 0183 stays, its Decision 7 above all

## Context

`kip` is a machine of our own that runs every test each night at `master`'s head, and
by hand at a branch of this repository, through `heavy.yml` (ADR 0183). It is not made
new for each run, and a test is code: what a run leaves in the runner's home is there
for the next one. So ADR 0183 let a branch that an agent wrote run there only after a
person had read its diff.

Most changes to Cavalry are now written by Claude Code sessions that a person of the
team started and that land through a pull request with no person's reading in the path
(ADR 0004). For those the sentence meant that the heavy tests, the tests that start
cluster members on drivers, never ran on Linux before the merge. The hosted runners
leave them out (ADR 0183), the developer's machine is a Mac, and the night finds a
fault only once it is on `master`.

The owner was asked on 2027-01-01 whether a branch that a session wrote may run its
tests on `kip` before a person has read its diff, and decided yes, as a standing rule.
The same day the owner said where Cavalry runs: every installation will be on Linux, and
on macOS a developer alone uses it. So a run on Linux is what proves a change, and it
was the run that a session could not have.

## Decision

A branch that a team member's session wrote may run on `kip` before a person has read
its diff. These terms hold for every such run:

1. It is started through `heavy.yml`'s `branch` input and in no other way. The tests
   then run as the runner's user, which has no `sudo`. Nobody builds or tests a branch
   on a host over `ssh`, where the login has `sudo`.
2. One run at a time. Whoever starts one first looks that none is in progress or
   waiting: `gh run list --workflow heavy.yml --limit 5`.
3. None is started from 05:00 UTC until the night's run, due at 05:37 UTC, has ended, and
   none before that hour that could still be going at 05:37. Every test takes about 12
   minutes at a night's run and about 13 at a branch's (Evidence). A command run many
   times in a row may take up to the job's bound of 90.
4. The soak on `kip` is read and never touched.
5. A red run is read, and not run again to make it green. It shows on `master`'s head
   commit, so the work item says which branch and commit it was.
6. `bench` and `grip` take no branch for this. They stay the latency gate's.
7. The gates on the developer's machine stay. A run on `kip` is beside them and not in
   their place, since that machine is where a change meets macOS.

**Every other branch keeps ADR 0183's sentence:** a person reads its diff before it
runs on `kip`. Above all that is a branch of the agent on GitHub, which starts no run
there itself. That agent works from an issue's text, and on a public repository anybody
can write an issue. The owner's decision was on a session's branch and does not name
this kind.

The owner's decision does not say either who a team member is, or what makes a branch a
session's. This record does:

- **A team member** is a person with write access to this repository, and a session that
  works for that person. Nobody else can push a branch here or start `heavy.yml` (ADR
  0183, Decision 7). GitHub keeps the list of who has write access, and no app is in it:
  neither the agent on GitHub nor Dependabot is a team member.
- **What decides is who wrote the lines,** and not whose name a commit carries. A line
  that an app's commit added is that app's until it is on `master`, under whatever name
  it stands later. A branch is a session's when its tree holds no
  such line.

**How that is checked, before every start:** by content, in the tree that is to run.

```sh
# ignore: needs the commit here, and origin to be this repository on GitHub
python3 scripts/agent-work.py <commit>
```

It takes every line that an app's commit added, in any pull request there has been and on
any branch of origin, and names the commits and files whose lines stand in the tree and
not on `master`. Its exit code says what follows:

- **0, none:** the run may start, once the accounts below are looked at.
- **1, some:** a person reads those commits first, and the work item says who read which,
  since the script goes on naming them. Lines can also stand there by chance: whoever
  starts the run reads what is named, and says on the work item why those lines are no
  work of an app's.
- **2, it could not look:** no run starts.

**Its silence is a sign and no proof.** It does not see:

- a line that somebody changed after the app wrote it, or one under 12 characters;
- a line that `master` has in any file, which an app put in a new place;
- what an app took away, and where a symbolic link leads;
- work that is on no branch of origin and in no pull request as it stands now, one that
  was pushed over since among them.

**The accounts are looked at too,** since they show an app's commit on the branch itself,
one that only took lines away included. GitHub finds a commit's account from the email
that the commit's author wrote in it.

```sh
# ignore: needs gh signed in, with write access, and the branch pushed to this repository
gh api --paginate repos/appshapes/cavalry/collaborators \
  --jq '.[] | select(.permissions.push) | .login' | sort -u
gh api --paginate "repos/appshapes/cavalry/compare/master...<branch>" \
  --jq '.commits[] | .author.login // "(no account)"' | sort -u
```

The first command prints the team members, one account a line. The second prints the
account of each commit of the branch that is not on `master`, once each. A line of the
second that is no line of the first makes the branch the other kind until a person has
read those commits:

- `github-actions[bot]`: the agent on GitHub. Its commits carry the name `claude[bot]`,
  and GitHub links them to this account by the number in their email.
- `dependabot[bot]`: Dependabot.
- `(no account)`: a commit whose email GitHub links to no account. When it is a team
  member's own commit, they add that email to their account on GitHub, and the commit
  then prints their account.

So a session's own branch becomes the other kind when the agent pushes a fix to it after
a review, and a branch of the agent's stays so when a session builds on it.

The accounts alone do not settle it: work of the agent's that a session squashes, or
copies as a patch, into a commit of its own carries the session's account. And the email
that finds an account is what the committing program wrote, and can be forged: these
checks guard against a mistake, and not against that.

The workflow holds none of these terms by itself, and the alternatives below say why.

## Alternatives considered

- **Keep the sentence for every branch.** Lost: the owner's decision. Each change to
  the cluster would meet Linux on `master`, where a fault is everybody's.
- **Allow it for one release's landing alone.** Lost: the owner's decision, which
  prefers a standing rule. The reason for it does not end with a release.
- **Allow it for the agent on GitHub too.** Lost: nothing needs it, its branch can carry
  what a stranger asked for, and `kip` is not made new after a run.
- **Tell the kinds apart by who opened the branch or the pull request.** Lost: the
  agent pushes its fixes to branches that sessions opened, so the first name on a
  branch says nothing of its last commit.
- **Let the author of each commit decide.** Lost: it was the first draft of this record,
  and the first night showed what passes it (Evidence).
- **Look for carried work in the pull requests that the branch takes from.** Lost:
  whoever looks has to know which they are. In that night a session looked through nine
  and not through the tenth, which had it.
- **Have `heavy.yml` run the script and refuse.** Lost for now: a line that is the same
  by chance needs somebody's judgement, and the workflow could ask nobody.
- **Tell a team member's commit by the name on it.** Lost: a name is free text that the
  repository lists nowhere, so a reader with nobody to ask could not tell which names
  count. An account can be looked up in GitHub's list of who has write access.
- **Count the team's roster on the Brigade Board as the team.** Lost: reading it needs
  `brigade` and a checkout of the team's, which the repository alone does not give, and
  its labels are not the accounts that GitHub links commits to. A person on it without
  write access could push no branch here either.
- **Have the workflow refuse a branch's run near the night's hour.** Lost: it would not
  protect the night. GitHub holds one run that waits for each concurrency group, and a
  run that is started takes that place before any job of it runs. So a second run by
  hand can cancel a waiting night before a check in the file is reached. What a check
  could prevent is a night that starts late, by at most the job's bound of 90 minutes.
  It would also leave one more red run on `master`'s head commit each time it refused.
  Term 2 prevents the cancelled night, and term 3 the late one.
- **Run a session's branch on `kip` over `ssh`.** Lost: that login has `sudo`, and the
  runner's user has none.

## Evidence

- Every test takes `kip` about 12 minutes: the night of 2027-01-01 took from 05:41:45 to
  05:53:25 UTC and passed. GitHub started the nights of 2026-12-25 to 2027-01-01
  between 05:41 and 05:45 UTC.
- The first run of a session's branch under the owner's decision, run 53214691139 of
  2027-01-01, took 13 min 20 s on `kip`, from 23:14:05 to 23:27:25 UTC. 1,317 tests
  passed and none failed by the test harness's count. The run is red by two tests of
  that branch, not on `master` then, that need a user namespace, which `kip` did not
  give the runner's user until later that day. Run 53219228322, of another session's
  branch, passed in 13 min 40 s, from 23:54:18 to 00:07:58 UTC.
- `scripts/heavy-workflow-test.py` holds what the terms lean on: no pull request and no
  push starts the workflow, its input is a branch's name that a hosted job resolves in
  this repository, no token is left on the host, and one run at a time holds it.
- The commits of the 40 pull requests merged last before this ADR, #440 to #481: 743
  have a person's name as their author, 45 `claude[bot]`, 2 `dependabot[bot]`, and none
  another.
- On 2027-01-02, the commits of the 45 pull requests #440 to #484 that were merged or
  open: GitHub linked every commit named `claude[bot]` to `github-actions[bot]`, every
  one named `dependabot[bot]` to `dependabot[bot]`, and every other one to an account
  with write access. The list of accounts with write access held one, a person's. The
  commands above printed `github-actions[bot]` for the agent's branch
  `claude/pr-78-20261031-1307`, and for this ADR's branch, before the agent's fix of its
  review, the one account with write access alone.
- **The agent's work was on `kip` unread in seven runs of the first night of the owner's
  decision,** from 2027-01-01 23:13 to 2027-01-02 00:47 UTC. Each time it came in commits
  with a session's name, from a pull request that the change was built on.
  - Six runs had `0166430d` and `0d782e0a` of pull request 451, which changed test code:
    53214691139, 53216310444, 53216625296, 53219228322, 53220804455 and 53223578944.
  - Run 53218005752 had `bed099de` and `36f64f3d` of pull request 482, which merged 21
    minutes after the run was started. None of that code ran: it was in the bench, which
    the run did not build, and in comments.

  Two sessions had said of their own runs that they held none of the agent's work. The
  owner was told of the six and asked whether the results count and who reads the two
  commits.
- `scripts/agent-work.py` names the two commits of 451 in the trees of all six runs, and
  the two of 482 in the seventh's. It names nothing in the trees of pull requests 483 and
  485, which ran on `kip` the same night. In the six it also names four lines of two older
  commits, which stand there by chance. `scripts/agent-work-test.py` holds the case: an
  agent's line that a person's commit carried to another branch is found, and none of
  the settings of git that it sets makes the search silent.

## Consequences

A change to the cluster can meet Linux before it merges, in about 13 minutes and with
nothing of the developer's machine.

**What is given up:** a person's reading between the code and the host. A session's
branch can hold a mistake, or something harmful that the session was led into by a page
it read, a dependency it added or an issue that a stranger wrote. It then runs on `kip`
as the runner's user, and can read and change what that user can: the runner's home and
its build directories, which the next run uses. It can also take the processors and the
drive that the soak shares.

**What still keeps a stranger's code off the hosts** is as it was (ADR 0183, Decision
7). A pull request from outside waits for a maintainer's approval before any workflow
runs for it. The runner group gives its hosts to `bench.yml` and `heavy.yml` as they
stand on `master`, and to no branch's copy. The input is the name of a branch in this
repository, where a stranger can make none.

The terms are held by whoever starts a run, and no gate checks them. The script is run
by hand, and `just test` runs its tests.

Revisit when: a run of a branch leaves something on `kip` that changes a later run; a
branch's run delays or cancels a night; `kip` becomes a machine that is made new for
each run, which would end the reason for reading the other branches; or GitHub links
the agent's commits, or Dependabot's, to an account with write access.

## References

Work item 906 on the Brigade Board, and the owner's decision of 2027-01-01 on the
project Cavalry there, `ab238735` and `819879d2`. ADR 0183; ADR 0004.
`.github/workflows/heavy.yml`; `scripts/heavy-workflow-test.py`; `scripts/agent-work.py`;
`docs/how-to/read-the-nightly-run-of-the-heavy-tests.md`.
