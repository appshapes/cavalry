- A cluster that lost its leader under load goes on when the logs of the members that are
  left differ. Before, the new leader and its follower could wait for each other for good:
  the election never closed, and nothing was committed until a follower was started again
  ([ADR 0214](docs/decisions/0214-raise-the-leaders-commit-position-once-a-quorum-has-recorded-its-term.md)).
