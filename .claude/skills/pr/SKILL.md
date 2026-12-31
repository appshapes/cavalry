---
name: pr
description: Open this branch's pull request and see it through the review loop from the author's side: the four gates one command at a time, the review record as the body, master merged in, the auto-merge label, then the wait each stage needs and the one manual step each stall needs, and just tidy after the merge
argument-hint: "[work item number] | watch <pull request number>"
---

Land a branch on `master` through a pull request. `/commit` is a person's path, straight
to `master`; this is the path for a Claude Code session working a work item on a branch, which
CLAUDE.md gives to bots and agents (Working rules for agents; ADR 0004). The pull request
is reviewed by the loop in `docs/how-to/ask-the-agent.md`, and that page describes the
loop from the issue's side. This skill is the author's side: what to run, what to wait
for, and the one thing to do at each stall. Everything the loop does by itself is left to
it; a hand on the controls at the wrong moment is what this skill exists to prevent.

The arguments are: $ARGUMENTS. A work item number opens the pull request (section 1) and then
watches it (section 2). `watch <number>` watches an open pull request. Empty: on a branch
with commits ahead of `origin/master` and no pull request, open; with an open pull
request, watch; on `master`, stop and say that `/commit` is the path from `master`.

Merges only. Never `rebase`, never `--force`, never `git merge --abort` to escape a
conflict: a conflict is resolved in place, as step 4 says.

## 1. Open the pull request

1. **Read the state.** `git fetch --quiet origin`, then `git status` (never `-uall`),
   `git log --oneline origin/master..HEAD`, `git diff` and `git diff --cached`. The branch
   is `<work item>-<slug>`; a change sitting on `master` moves to one first with
   `git switch -c <work item>-<slug>`. Check the diff against CLAUDE.md as `/commit` does
   (one crate per commit, docs in the same commit, for a data-plane change the sentence
   on what work it adds per message, a dependency's justification, an ADR for `spec/`),
   and scan every added line for a
   secret. A diff over about a thousand changed lines, generated and recorded files
   aside, is more than one pull request: split it by crate and by plane as
   `docs/how-to/implement-a-feature.md`, step 3.8, says, so that the first review's
   blockers fit one fix run, and open the rest from their own branches after this one
   merges.

2. **Run the gates, one command each.** Read each exit code before the next command:

   ```
   just lint;      echo "lint exit $?"
   just test;      echo "test exit $?"
   just docs;      echo "docs exit $?"
   just lint-docs; echo "lint-docs exit $?"
   ```

   Never chain a gate through a pipe or behind `&&` of a pipe: `just lint 2>&1 | tail -1
   && git commit` reports `tail`'s exit code, and the failed gate goes through. Two
   commits reached pull request 57's branch that way on 2026-10-26, one that failed
   `just lint` and one that did not build, and each cost a review cycle. A non-zero exit
   stops the sequence; fix, then start this step again.

   The laptop's gates compile the laptop's platform alone. A change that adds or
   touches a `cfg(target_os = "linux")` block, or its `not` twin, is type-checked for
   Linux before the push, because the Linux gates build it, and so do both bench hosts
   in the night's run:

   ```
   cargo check --workspace --all-targets --target x86_64-unknown-linux-gnu; echo "check exit $?"
   ```

   `rustup target add x86_64-unknown-linux-gnu`, once, installs the target; a check
   needs no linker. Pull request 94's first review on 2026-11-01 was CI's three Linux
   errors in a file every macOS gate had passed.
   A `cfg(target_os)` ladder with more than two arms is checked on a target that is
   neither, `--target x86_64-unknown-freebsd` after `rustup target add` once: on the two
   targets CI runs exactly one arm is live, so a third arm that is dead there, or an arm
   that overlaps another, shows only elsewhere. Pull request 95's second review on
   2026-11-01 was two constants defined twice on every target but Linux and macOS.

3. **Commit.** The message is the review record, as `/commit` writes it: subject
   `<work item>: <Imperative subject>` under 72 characters; body with what changed, which
   invariant by number, and the evidence (the gate results, the ADR number, for a change
   under a data-plane crate the sentence on what work it adds per message, the `just
   conformance` and `just replay-check` results when the change claims correctness). Several commits on the
   branch are fine; the squash merge takes the pull request's title and body as the
   commit on `master` (`auto-merge.yml`), so the branch's messages are drafts of that.

4. **Merge `master` in.** `git merge --no-edit origin/master`. A conflict in a file
   everyone appends to (`docs/SUMMARY.md`, `docs/glossary.md`, `spec/README.md`,
   `counters.toml`, a crate's `lib.rs`; no longer `CHANGELOG.md`, since an entry is a
   file of its own under `changelog.d/`, ADR 0075) is resolved by keeping both
   sides with `master`'s lines first (CLAUDE.md, Working rules for agents); any other
   conflict by keeping what both changes meant, with the files and the resolution named
   in the pull request body (card 218). After a merge commit, run step 2 again.

5. **Check what CI will check.** CI's `lint-docs` runs over `origin/master...HEAD`, the
   whole branch, while the laptop's checks the working tree or the last commit alone
   (`scripts/lint-docs.py`, header). Run CI's range before pushing:

   ```
   LINT_DOCS_RANGE=origin/master...HEAD just lint-docs; echo "lint-docs exit $?"
   ```

   This is also why an ADR Accepted in one commit of the branch and edited in a later
   one passes CI but fails the laptop's `HEAD~1..HEAD` check as "Accepted at HEAD and
   changed": over the branch's range the ADR is new. Trust the range CI runs.

6. **Push and open.** `git push -u origin <branch>`. Write the body to a file, never
   inline: it is the commit message on `master`, so it is the review record in full,
   built from the branch's commit messages the way the loop's `open-pr` job builds it
   from the agent's: what changed, which invariant by number, the evidence, and what CI
   does not check (the `just fuzz` result after a parser change). The evidence says
   which gates ran on the laptop and that it is a Mac: no check runs the change on
   macOS before the week's run (ADR 0170), so that line is its macOS result until
   then, and the reviewer reads it. A bench table is not
   owed: no change takes a bench host, and the latency gate runs each night on `master`
   (ADR 0139). End it with `Closes #<issue>` when an
   issue exists, and with nothing after that: **no attribution lines**, in the body
   or in a commit message of the branch. That is no `Co-Authored-By:` line that names
   Claude, no `Claude-Session:` line with a session's link, and no "Generated with
   Claude Code" line (the owner's ruling of 2026-11-26; work item 475; `/commit`,
   step 5, has the reason). The body is the one that matters most, since it becomes
   the commit on `master`. The project's `.claude/settings.json` turns the lines off
   (`attribution`), and this check of the body's file shows that none is there. It
   prints the lines to take out, or `no attribution lines`, or that it did not read
   the file, which is no pass. It finds a line that begins with one of the three,
   after any quote mark of Markdown or list mark, and a session's link anywhere. A
   sentence that names the lines, as this step does, is not one of them, and neither
   is a person's `Co-Authored-By:`. A person's line that it prints because their
   address has `claude` in it stays:

   ```
   grep -n -i -E '^[^[:alnum:]"`]*(co-authored-by:.*(claude([^a-z]|$)|anthropic)|claude-session:|generated with \[?claude code)|claude\.ai/code/session' <file>; case $? in 0) ;; 1) echo "no attribution lines" ;; *) echo "the check did not read <file>: give it the body's file" ;; esac
   ```

   Run it again on the new file before any `gh pr edit <number> --body-file <file>`.
   A commit that is already pushed keeps its lines: never amend or force-push to
   remove one, since the squash takes the body and not the branch's messages. Then:

   ```
   gh pr create --title "<work item>: <Imperative subject>" --body-file <file> --label auto-merge
   ```

   `auto-merge` goes on at creation: the reviewer's approval of the current head then
   arms a squash merge that lands when the required checks pass, with no person in the
   path (`auto-merge.yml`). Leave it off only when the user asked to read the pull
   request first.

7. **Confirm the review started.** Within a minute, `gh run list --workflow "dispatch
   review" --limit 3` shows a `pull_request_target` run titled with the pull request,
   and a minute later `gh run list --workflow "review pr" --limit 3` shows `review pr
   <number>, attempt 1`. The reviewer runs on `master` (ADR 0005), so it is on the
   Actions tab, not among the pull request's checks. Nothing after two minutes:
   `gh pr edit <number> --add-label review` and look again.

## 2. Watch the pull request

Read the state in one go, then wait. A review lands up to thirty minutes after a push,
most inside fifteen, the longest on an ADR with reviews behind it, and its run is
cancelled at sixty (card 213); a fix run takes up to thirty minutes; no change takes a bench host (ADR 0139), so a
pull request's one required check is `gates (linux)`. Poll no more often than every five
minutes, and touch nothing a rule below does not name. Every wait here is the loop's own work in progress; the stalls are the rules.

```
gh pr view <number> --json state,mergeable,headRefOid,labels,reviewDecision
gh api repos/{owner}/{repo}/pulls/<number>/reviews --jq '.[] | "\(.submitted_at) \(.state) \(.commit_id[0:7]) \(.user.login)"'
gh run list --workflow claude --limit 5
gh run list --workflow "dispatch review" --limit 5
gh run list --workflow "review pr" --limit 5
gh pr checks <number>
```

- **Changes requested by `claude[bot]`.** A `claude` run (event `pull_request_review`)
  starts within a minute and applies the blockers on the branch. Push nothing while it
  runs or waits: one writer per cycle. Its runs queue one at a time per pull request
  and GitHub keeps one pending run per queue, so a push of yours now gets its own
  review, and the fix run that review starts cancels the one already waiting; on pull
  request 57 two reviews lost their fix run that way and the run that did work answered
  a review two heads old. The fixer commits each blocker as its test passes and pushes
  as it goes, so the head may move more than once during one run; the review is of the
  head it leaves. When the run completes, its last job deletes the `ci` runs GitHub
  held on the heads the agent pushed before its last (`claude.yml`, "Delete the runs
  held on the heads the fixer left behind": a held run left alone ends as a failure,
  with a mail, when the branch is deleted at the merge; the `auto merge` run sweeps
  what that job left held, right before the merge), approves the `ci` run held on
  the last push, and adds the `review` label if the head has no `dispatch review` run
  yet, or if the fix was an edit to the pull request body alone (`claude.yml`, "Ask for
  the review of the agent's push"), so a `dispatch review` run appears within a minute
  of the run's end. Add `review` yourself only when a minute has passed and none has.

- **A `claude` run failed in "Approve the runs GitHub held on the fixer's push".** The
  fixer pushed and its push has no gates: the step found no `ci` run at the branch's
  tip on a pull request that does not conflict, or the held run refused the approval,
  and the step that asks for the review was skipped (card 215). The step's last line names the commands: `gh run list
  --workflow ci.yml --branch <branch>`, `gh api -X POST
  repos/{owner}/{repo}/actions/runs/<id>/approve` on the run that reads
  `action_required`, then `gh pr edit <number> --add-label review`; with no held run,
  a push of yours raises one and its review (`docs/how-to/ask-the-agent.md`, "The
  fixer's push has no gates").

- **"Autonomous fix cap reached".** The fourth changes-requested review ends the fixer's
  part (`claude.yml`, `MAX_ATTEMPTS: 3`). The pull request is the author's now: fix,
  step 2, step 4, push. A person's push raises its own `dispatch review` run.

- **A blocker the fixer cannot apply.** The fixer's run denies writes to
  `.github/workflows/**`, `.claude/**` and `bench/baseline.json`, and to `spec/**` but
  for a page that an Accepted ADR the branch adds names, with its vectors and
  `spec/README.md` (`claude.yml`, `settings.deny`; ADR 0140), so a review whose blockers
  are all there ends its run
  with "Fix session ended without a push landing ... and without a change to the pull
  request body", and the run says so in a comment on the pull request. So does a run on
  a pull request that changes `claude.yml`, where the fixer does not run at all. These
  are the author's from the first review: apply them, push. A
  blocker on the pull request body alone the fixer applies itself with `gh pr edit`,
  and its run asks for the review of the unchanged head (issue 11); when you edit the
  body yourself, `gh pr edit <number> --body-file <file>` and then `gh pr edit <number>
  --add-label review`, because an edit to the body raises no review.

- **No review thirty minutes after a head.** `gh run list --workflow "review pr"`: a
  run still `in_progress` is working, and is left alone until it ends or its sixty
  minutes pass; a run whose reviewer session ended without a verdict is retried as
  `attempt 2` by the loop itself; a failed `attempt 2` is the second miss, and `gh pr
  edit <number> --add-label review` starts a third. A run `cancelled` at the sixty
  minutes gets no retry: the same label. A head with no `dispatch review` run at all,
  after a push of yours: the same label.

- **`CONFLICTING`.** `master` moved under the branch; GitHub starts no run on a
  conflicting pull request. Step 4, step 2, push.

- **A red check.** `gh run view <run id> --log-failed`. A pull request's check is
  `gates (linux)`: no bench job runs for a change (ADR 0139). The bench hosts, `bench` and `grip`, run the nightly `bench` workflow:
  never run a bench on either while one of its jobs may be running (`gh run list
  --workflow bench.yml` shows it `in_progress` or `queued`).

- **Approved.** `auto-merge.yml` arms the merge on an approval whose `commit_id` is the
  current head; an approval of an older head arms nothing, and the newer head gets its
  own review. A push after the approval, yours (`dispatch-review.yml`) or the fixer's
  (`claude.yml`, its last job), disarms the merge, as does a review that requests
  changes on the approved head (`auto-merge.yml`), and an open request from a
  collaborator on the head arms nothing, which the `auto merge` run says; the
  reviewer's approval of the new head arms it again, so disarm nothing by hand.
  The merge lands when the required checks pass: `gh pr checks <number>
  --required`. A branch that moved after the approval is refused by GitHub, and the
  `auto merge` run says why: a notice, and the run green, when GitHub raised runs for
  the new tip, which the loop reviews on its own; a failure when it raised none within
  a minute, the pull request object still naming the approved commit, and then only a
  push moves it: step 4, step 2, push (`auto-merge.yml`'s header; pull request 106 on
  2026-11-04).

- **Merged.** `git fetch --quiet origin` and `git log --oneline -1 origin/master` show
  the squash commit with the pull request's title; `gh run list --branch master
  --workflow ci --commit <full sha>` is its CI run, the full hash being what `git
  rev-parse origin/master` prints, since the short one matches nothing there; and the
  pull request is not done until a run on `master` whose commit holds the squash is
  green. That is the squash's own run unless another change landed while it waited: runs on
  `master` go one at a time with one waiting, and a newer landing takes the waiting
  one's place (`docs/how-to/implement-a-feature.md`, "How to verify it worked"). The
  squash's run then reads `cancelled` with no job run, and the run to watch is the
  next one on `master` that starts, `gh run list --branch master --workflow ci
  --limit 5`, whose tree holds the squash; its tree, which holds the commits before
  it that had no run, is what is measured. Name that run in the landing comment and
  say which landings it covers, since a run that did not happen cannot be linked.
  When a run that covers several landings is red, the failed job's log says whose
  change it is: fix yours forward, and tell the session whose it is when it is not
  yours. A red run there is yours to fix forward, before the work item and before
  any other work. It has one job, `gates (linux)`: no bench job (ADR 0139), and no
  macOS job, since the macOS gates run each week at `master`'s head (ADRs 0170 and 0182; `docs/how-to/read-the-weekly-run-of-the-macos-gates.md`). Then comment the commit hash and the run on the work item (`brigade
  work-item comment <number>`, the text on stdin), and run `just tidy`: it retires the
  branch locally, with its worktree, and GitHub has already deleted it on origin. The
  work item moves to Done only when this was its last pull request and every "Done
  when" item holds (`docs/how-to/implement-a-feature.md`, step 4): under
  `/work-item-start` that is its steps 5 and 6, the work item's scratch cleared
  first and the landing comment then being this comment; otherwise remove the work
  item's scratch as `CLAUDE.md` says (Working rules for agents), then `brigade
  work-item move <number> done`, then put it into the release to come, `brigade
  work-item release <number> Cavalry <version>`, or into none when it changes nothing a
  user of the release gets (the same rules; ADR 0199). The release to come is the lowest
  version that `brigade release Cavalry` lists as not out and whose tag `v<version>` is
  not pushed (`git ls-remote origin refs/tags/v<version>` prints nothing). The comment
  above says which.
  Never `close` it, which is the owner's word.

## 3. Report

Give the pull request number and URL; each review's verdict, who answered it and with
which push; the squash commit on `master` and its CI run; and that `just tidy` ran. If a
rule above was applied, say which and why. If the pull request waits on a fix run or a
review, say so and what the next check is; do not add a label to hurry it.
