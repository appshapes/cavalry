- On CI's Linux runner each test program's tests run one at a time, so that tests of
  three-member clusters no longer run side by side on a 16 GB host and stall for
  memory; macOS and a developer's machine run them side by side as before
  ([ADR 0181](docs/decisions/0181-run-each-test-programs-tests-one-at-a-time-on-cis-linux-runner.md)).
