- The beta's finish line is redrawn by the owner's rulings of 2026-12-13. Version
  0.1.0 is still a beta, and it ships the cluster's failover as it is: a leader whose
  process or host is lost is replaced in about 11 s. A leader replaced however it
  stops, a lost member replaced from a peer's snapshot, more than 10 sessions, a
  session message longer than one frame, a whole message handed to a subscriber, a
  list of recordings, `cavalry counters` and a term length on `cavalry:ipc` follow the
  beta, and so do the fault suite over processes, the job across three hosts and a
  soak of a release candidate. The release is proved by the gates at its commit and
  one read of the soak that has run since 2026-10-31
  ([ADR 0187](docs/decisions/0187-redraw-the-betas-finish-line-at-what-the-first-release-must-have.md),
  which supersedes ADR 0138 in part;
  [Where is Cavalry, and what is left before the beta?](docs/explanation/where-cavalry-is-and-what-is-left.md);
  work item 562).
- [Run a cluster of three members](docs/how-to/run-a-cluster.md) now states the rule
  that holds a committed entry when one member id could run on two hosts: run each
  member id on one host at a time, end its process before you start it on another
  host, and do not start it again on the log directory of the host before. No member
  checks this rule yet; its check follows the beta (work item 470,
  [ADR 0187](docs/decisions/0187-redraw-the-betas-finish-line-at-what-the-first-release-must-have.md)).
