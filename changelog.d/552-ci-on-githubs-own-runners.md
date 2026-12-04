- CI runs on GitHub's own runners, `ubuntu-24.04` and `macos-15`, and no longer on
  Blacksmith's, which billed each minute with no spending cap. What runs, and when, is
  unchanged; the gates job's bound is 70 minutes, from a 34-minute Linux run there
  ([ADR 0180](docs/decisions/0180-run-every-job-on-githubs-own-runners-and-none-on-blacksmiths.md)).
