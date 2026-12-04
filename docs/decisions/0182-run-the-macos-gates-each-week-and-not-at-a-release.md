# 0182. Run the macOS gates each week, and not at a release

- **Status:** Accepted
- **Date:** 2026-12-04
- **Invariants affected:** 5, 6; the macOS half of invariant 5 runs each week, as before
- **Supersedes:** none whole. With it goes the "and at a release" of ADR 0170: a
  release no longer runs the macOS gates at its commit, by hand or by work item 491's
  workflow. The week's run at `master`'s head stands, and so does the rest of ADR 0170.

## Context

ADR 0170 ran the macOS gates each Monday at `master`'s head and at each release, the
release's run started by hand at its tag until work item 491's release workflow
called `ci.yml` for it. The macOS runs were seventy per cent of the organization's
Blacksmith bill for November 2026, and ADR 0180 moved every job to GitHub's own
runners, where they cost nothing on this public repository. They are still the
slowest job, 30 min 42 s on `macos-15` (run 47369572824), and a macOS job waits when
five already run in the organization.

## Decision

The macOS gates run once a week at `master`'s head (`macos.yml`'s schedule) and by
hand, and at no other time: not for a commit, not for a pull request and not at a
release. A release waits for no macOS run; the week's run after it is the macOS net
for what it shipped, and `docs/how-to/read-the-weekly-run-of-the-macos-gates.md` is
how a red one is read. Work item 491's release workflow, when it is written, calls no
macOS gates.

## Alternatives considered

- **Keep the release's run.** Lost: the owner's ruling below. A release is cut from a
  `master` whose Linux gates are green and whose commits passed the laptop's gates on
  a Mac, so the release's run would find what the next week's run finds, a few days
  sooner.
- **Once a month.** Lost: the owner offered a week or a month and left the choice to
  the session that landed this. A week is the schedule `macos.yml` already has, it
  keeps a failure on macOS to a week's commits to bisect, and on GitHub's runner it
  costs nothing.

## Evidence

The owner's word, 2026-12-04, on work item 552: "I think we want a weekly or monthly
macOS job, rather than every push or release. Generally if it works on Linux, it
works on macOS, and I am okay with some delay between macOS runs. Especially if this
simplifies our on-push jobs."

## Consequences

A release's commit may reach users with no macOS gates run at it; a failure only on
macOS shows at the next Monday's run, and `/next-task` gives it out. Nothing changes
for a commit or a pull request: neither had a macOS job since ADR 0170.

## References

Work item 552 on the Brigade Board; ADR 0170; ADR 0180; work item 491.
