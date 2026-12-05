- CI's hosted runners no longer run the heavy tests, the tests that start cluster
  members on drivers, whose verdicts came and went with a hosted runner's memory and
  disk. `just test-light` runs every other test there, for every pull request and
  every commit on `master`; `just test` still runs every test, on a developer's
  machine before a commit and on the host `kip` each night at `master`'s head;
  `heavy-tests.txt` lists the heavy tests and `just lint` holds the list. The hosted
  job no longer runs the bench harness. Before a release, the release's commit is
  given the heavy tests on `kip` and `just pre-release` on a Mac
  ([ADR 0183](docs/decisions/0183-run-the-heavy-tests-on-kip-each-night-and-the-light-tests-on-the-hosted-runners.md),
  which supersedes ADR 0181;
  [Read the nightly run of the heavy tests](docs/how-to/read-the-nightly-run-of-the-heavy-tests.md);
  [Check a commit before a release](docs/how-to/check-a-commit-before-a-release.md)).
