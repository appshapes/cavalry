# 0184. Allow `pull_request_target` for `dispatch review` alone, by an Actions policy of the repository

- **Status:** Accepted
- **Date:** 2026-12-13
- **Invariants affected:** 6; the review loop of ADR 0004 and ADR 0005 is unchanged
- **Supersedes:** none

## Context

ADR 0005 starts the reviewer from `.github/workflows/dispatch-review.yml`, which runs on
`pull_request_target`. That trigger is there for one reason: a run that Dependabot's
own events raise on `pull_request` gets a read-only token and no secrets, so it cannot
start the reviewer. A run on `pull_request_target` gets the permissions the workflow
declares, and Dependabot's pull requests reach the reviewer like any other. The workflow
holds no secret, checks out nothing and runs nothing from the pull request.

GitHub now restricts `pull_request_target` on public repositories by default. This
repository is public. From 2026-12-05 every run of `dispatch review` ended in
`startup_failure` with no job: runs 47578434282 and 47578435189 for Dependabot's pull
requests on 2026-12-05, 49035820557 and others on 2026-12-12, and both runs for pull
request 408 on 2026-12-13. So no review started for any pull request, and none merged.
`gh run view <id>` said only "This run likely failed because of a workflow file issue".
The run's page on github.com said why: "GitHub restricts `pull_request_target` on
public repositories by default. To allow the event trigger, configure an Actions
policy." The workflow file's one change between the last run that started, on
2026-11-28, and the first that failed, on 2026-12-05, was its runner label, on
2026-12-04 (fb2c3e3, ADR 0180). Under that same label the runs start again once the
policy is there (Evidence). The repository's and the organization's Actions settings
read as before.

An *Actions policy* is a rule of the repository's settings, outside the repository's
files. It names the workflows it applies to by path and the events they may run on. A
fork of this repository, or a repository made again from it, does not carry it.

## Decision

The repository has one Actions policy, made through GitHub's REST API on the owner's
decision of 2026-12-13: id 31416, "Allow pull_request_target for dispatch review",
enforcement `active`, for the one workflow path `.github/workflows/dispatch-review.yml`,
with the one rule `restrict_action_events` that allows `pull_request_target`. No other
workflow may run on `pull_request_target`. `dispatch-review.yml` keeps its trigger.
Its header names the policy, says what its absence looks like, and gives the commands
that list the policies and make this one again. `docs/how-to/ask-the-agent.md` has the
case under "When it does not work".

The body that made it, sent with
`gh api -X POST -H "X-GitHub-Api-Version: 2026-03-10" repos/<owner>/<repository>/actions/policies --input <file>`,
answered 201:

```json
{
  "name": "Allow pull_request_target for dispatch review",
  "enforcement": "active",
  "conditions": {
    "workflow_path": {
      "include": [".github/workflows/dispatch-review.yml"],
      "exclude": []
    }
  },
  "rules": [
    {
      "type": "restrict_action_events",
      "parameters": { "allowed_events": ["pull_request_target"] }
    }
  ]
}
```

GitHub's pages say `exclude` is required even when it is empty. They also say the
event rule is an allow-list for the workflows the path matches: a trigger added to
`dispatch-review.yml` later is added to the policy in the same change, or the
workflow stops starting again.

## Alternatives considered

- **Change the trigger to `pull_request`.** Lost for now: that is the trigger ADR 0005
  left, because Dependabot's runs on it get no write permission and could not start the
  reviewer. Whether something else now covers that gap is left open: this decision
  only makes the loop start again.
- **Start each review by hand,** with the call the workflow makes: `gh workflow run
  review-pull-request.yml --ref master -f pr_number=<n> -f head_sha=<sha>`. This was the
  stop-gap chosen for pull request 408 while the cause was found, and the policy came
  before it was needed. Lost: every pull request, the fixer's pushes
  and Dependabot's weekly ones included, would need a person or a session to start its
  review. The loop exists so that none does.
- **Allow `pull_request_target` for every workflow of the repository.** Lost: only
  `dispatch-review.yml` needs it, and a policy for one path keeps a workflow added later
  from running in the base's context without anyone deciding it.

## Evidence

- The failed runs above, `startup_failure` with no job, every one since 2026-12-05. The
  last run that started was on 2026-11-28.
- The policy as GitHub holds it:
  `gh api -H "X-GitHub-Api-Version: 2026-03-10" repos/appshapes/cavalry/actions/policies/31416`
  returns the fields above, with `"target":"actions"` added by GitHub.
- After the policy: run 49107463098 of `dispatch review`, for Dependabot's pull request
  406, succeeded and started the reviewer. Run 49108661218, for pull request 408,
  succeeded, and its review, run 49108676091, approved the pull request, which merged.
  The other workflows start as before.

## Consequences

- The review loop rests on a setting outside the repository's files. Whoever forks the
  repository, or makes it again, makes the policy too. The workflow's header says how.
- A new trigger on `dispatch-review.yml` is a change to the policy as well.
- A `startup_failure` of `dispatch review` with no job is the first sign that the policy
  is missing or changed. Read the run's page on github.com, where GitHub names the
  reason; `gh run view` does not show it.
- Revisit when GitHub changes this default again, or when the trigger moves off
  `pull_request_target`.

## References

- Work item 561, which this decision was carried by; found on work item 551's pull
  request, 408.
- ADR 0004 (the loop), ADR 0005 (the trigger and why), ADR 0180 (the runner label, the
  only other change to the workflow in that time).
- `.github/workflows/dispatch-review.yml`, its header.
- `docs/how-to/ask-the-agent.md`, "When it does not work".
