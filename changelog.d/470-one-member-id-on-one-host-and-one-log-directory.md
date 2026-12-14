- `spec/cluster.md`, "A member's start", now states the rule that keeps a cluster from
  losing a committed entry when one member id runs in two places. A member id runs
  on one host and one log directory at a time. Once it has run on another log
  directory, it never starts on the one before again, or on an older copy of it. No
  member checks this in this version, and no counter names the breach that loses an
  entry. The page
  says which forms of endpoint let two hosts run one member id, and how the entry is
  then lost. [Run a cluster of three members](docs/how-to/run-a-cluster.md) and [Promote a
  standby to a voter](docs/how-to/promote-a-standby.md) point at it. The page's
  version is still 3
  ([ADR 0173](docs/decisions/0173-state-that-a-member-id-runs-on-one-host-and-one-log-directory-at-a-time.md)).
