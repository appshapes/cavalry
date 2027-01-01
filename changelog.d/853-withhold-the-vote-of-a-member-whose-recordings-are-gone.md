- A cluster member that starts and finds the last recordings of its log missing gives no
  vote and does not stand for leader before it has caught up with a leader. So a cluster
  elects no leader that lacks an entry which only that member and a lost one had held.
  When recordings are missing from the end of every voter's log, nobody leads
  ([ADR 0213](docs/decisions/0213-withhold-the-vote-of-a-member-whose-last-recordings-are-missing.md)).
