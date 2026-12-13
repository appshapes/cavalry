# 0180. Run every job on GitHub's own runners, and none on Blacksmith's

- **Status:** Accepted
- **Date:** 2026-12-04
- **Invariants affected:** 5, 6; every gate runs as before, on other machines
- **Supersedes:** none whole. With it goes ADR 0004's choice of Blacksmith runners for
  CI and the agents' loop ("all on Blacksmith runners", and the alternative "GitHub-hosted
  runners" it gave up). What ADR 0004 decided about the loop stands. ADRs 0016, 0073,
  0142, 0160 and 0170 name Blacksmith as the runner they were measured on; each stands,
  and its measurements are of that runner.

## Context

Since ADR 0004 every job of this repository's workflows ran on Blacksmith's runners,
`blacksmith-4vcpu-ubuntu-2404` and `blacksmith-6vcpu-macos-latest`, except
`brigade-server.yml`'s, which ran on a runner of GitHub's own on purpose (ADR 0142), and
the bench jobs, which run on the two bench hosts (ADR 0016). Blacksmith bills each
minute of a job, a macOS minute at ten times a Linux one, and the organization pays.

The organization's Blacksmith bill for November 2026 was one the owner cannot pay again.
Seventy per cent of it was macOS minutes, and this repository's runs were about 88 per
cent of it: `gates (macos)` for every pull request commit until ADR 0073, and for every
push to `master` until ADR 0170, about 15 minutes each; 80 runs of `test-times.yml` by
hand, each on both runners; and the loop's runs, where each push of the fixer runs the
15 minutes of `gates (linux)` again and the agents' jobs hold a runner while the model
works (917 runs of this repository's workflows on 2026-11-25 and 26). Blacksmith offers
no limit that stops jobs at a spend: its one control is an email when a month's spend
passes a threshold (docs.blacksmith.sh, "Settings", "Spending Alerts"), and it has no
concurrency limit ("Concurrency").

This repository is public. GitHub's standard runners cost nothing on a public
repository, Linux, Windows and macOS alike, and their use is not metered against the
organization's plan.

## Decision

Every job of this repository's workflows runs on a runner of GitHub's own:
`ubuntu-24.04` where it ran on `blacksmith-4vcpu-ubuntu-2404`, and `macos-15` where it
ran on `blacksmith-6vcpu-macos-latest`. The bench jobs stay on the bench hosts. No
workflow names a Blacksmith label, and `scripts/macos-workflow-test.py` holds that for
every workflow. Once Brigade and Muster have done the same, the owner uninstalls Blacksmith's
GitHub App from the organization, so that a Blacksmith label anywhere waits for a runner
that never comes and costs nothing (work item 552). The gates job's bound is set again
from its runs on GitHub's runners (Evidence). What runs where and when is unchanged:
ADR 0170's week and release for macOS, ADR 0139's nights for the bench. The jobs move
before `gates (linux)` is green on `ubuntu-24.04`: until work item 553 makes the
cluster's tests hold there, `master`'s run of `ci` is red at those tests, by the
owner's choice (Evidence).

## Alternatives considered

- **Keep Blacksmith for Linux, and move macOS to GitHub's runners.** Lost: it removes
  seventy per cent of the bill and leaves no limit on the rest. The loop's volume is
  what made the Linux part, and nothing on Blacksmith's side stops it.
- **Keep Blacksmith and run less.** Lost: every rule that runs less (ADRs 0073, 0139,
  0170) came after the minutes were spent, and none of them is a limit.
- **Suspend Blacksmith's app first, and move after.** Lost: every job on a Blacksmith
  label would wait until its file moved, and no pull request could merge meanwhile.

## Evidence

The owner's ruling, 2026-12-04, asked with the three options above: "Leave Blacksmith
(Recommended)" (work item 552).

The bill's split was measured on 2026-12-04 from Blacksmith's invoice and from GitHub's
job timings of every run of the three repositories in November. GitHub kept the runs of
2026-11-22 to 30 whole; the earlier runs had been deleted by the seven-day retention
then in force, and their share is read from the run numbers missing between the runs
that are left.

The measuring branch `measure-552-github-runners` held this change's runner labels
(and, on the runs below, a bound of 90 minutes for the gates job), and ran `ci.yml` by
hand and `macos.yml` by hand, at no cost:

- `gates (macos)` on `macos-15`, run 47369572824: green, 30 min 42 s, a cold cache.
  On Blacksmith's macOS runner the job took 13 min 18 s (run 43766622479) to about
  15 minutes (ADR 0170). The bound becomes 65 minutes, twice the slowest, rounded up.
- `gates (linux)` on `ubuntu-24.04`, run 47369565793: red at both attempts in the
  cluster's tests, a different test each time. Attempt 1:
  `cavalry-ffi`'s `a_reply_offered_before_its_sessions_channel_connects_is_tried_again_and_sent_once`
  at its 60 s deadline, with no reply. Attempt 2: `cavalry`'s
  `run_with_the_cluster_keys_starts_a_member_and_three_of_them_elect_a_leader` and
  `snapshot_asks_the_leader_names_it_beside_a_follower_and_finds_no_member_on_a_plain_driver`,
  each with an election that did not close within 10 s. The same tree passed on
  Blacksmith's Linux runner (`master` at 235edd7f, run 46199351125) and on `macos-15`
  above. Asked with that evidence on 2026-12-04 whether to move now or fix the tests
  first, the owner chose "Move now; I fix the tests next (Recommended)": the session
  that moved the jobs takes the tests next, as work item 553.
- Brigade's `ci.yml` on `ubuntu-24.04` (its ADR 0043) took about twice as long per job
  as on Blacksmith's 4-core runner: its `scripts/ci` tests 251 s against 159 s.

## Consequences

Until work item 553 lands, `gates (linux)` is red on `master` and on every pull request,
so no pull request of the loop merges; nobody works in this repository while its
sessions are paused (since 2026-11-26), and 553 is the first work when they resume.

CI costs nothing however often it runs, so no rule needs to ration a run for its cost:
the twenty runs on both runners of `docs/how-to/run-a-test-many-times.md` stay, and are
free. The jobs are slower, as Evidence says, and a macOS job waits when five already run
in the organization, the limit GitHub's Team plan sets. GitHub's own cache store serves
`Swatinem/rust-cache`, ten gigabytes a repository, evicted oldest first.
`brigade-server.yml` no longer stands apart for its runner; it still keeps
`cache-mode: none` for its reasons in ADR 0142.

Revisit if this repository turns private, where GitHub's minutes are metered: the
organization's GitHub Actions budget stops metered use at zero since 2026-12-04, so
CI would stop rather than bill.

## References

Work items 552 and 553 on the Brigade Board. ADR 0004; ADR 0170; ADR 0142. Brigade's
ADR 0043 and Muster's ADR 0019, the same decision in those repositories.
