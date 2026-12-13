- CI runs on GitHub's own runners, `ubuntu-24.04` and `macos-15`, and no longer on
  Blacksmith's, which billed each minute with no spending cap. What runs, and when, is
  unchanged; the gates job's bound was 70 minutes, from a 34-minute Linux run there,
  until ADR 0183 made it 60
  ([ADR 0180](docs/decisions/0180-run-every-job-on-githubs-own-runners-and-none-on-blacksmiths.md)).
