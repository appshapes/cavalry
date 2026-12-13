- `dispatch review`, the workflow that starts the reviewer, runs only because an
  Actions policy of the repository allows its `pull_request_target` trigger. GitHub
  restricts that event on public repositories by default, and from 2026-12-05 every
  run ended in `startup_failure` until the policy was made. A fork, or a repository
  made again from this one, makes the policy too: the workflow's header has the
  command, and [Ask the agent to make a change](docs/how-to/ask-the-agent.md), "When it does not work",
  says how to recognise its absence
  ([ADR 0184](docs/decisions/0184-allow-pull-request-target-for-dispatch-review-by-an-actions-policy.md)).
