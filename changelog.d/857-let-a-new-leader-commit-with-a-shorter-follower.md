- A cluster elects a new leader and goes on when the logs of the members that are left
  differ. The new leader tells its followers that its log is committed to where its term
  begins once a quorum has recorded the term, so neither waits for the other
  ([ADR 0214](docs/decisions/0214-raise-the-leaders-commit-position-once-a-quorum-has-recorded-its-term.md)).
