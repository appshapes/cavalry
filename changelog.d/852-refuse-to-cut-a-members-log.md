- `cavalry record` refuses `--stop`, `--truncate`, `--purge` and `--delete` for every
  recording of a cluster member's log. A member whose log was cut by command could vote
  without entries it had acknowledged, and entries answered to a client could be lost. So
  every member keeps the whole log in this version, and its disk has to hold it ([ADR
  0215](docs/decisions/0215-cut-nothing-of-a-cluster-members-log-by-command.md)). It
  refuses all four for the recording of a member's newest snapshot too, which can be the
  only copy of the log below it. It refuses where it can see that the recording is a
  member's. A program that calls the client's functions itself is not refused, and [the
  page on a member's disk](docs/how-to/run-a-cluster.md#free-room-on-a-members-disk)
  names the other way. On a driver that hosts a member the command reads the log
  directory that the driver records into, and refuses every cut while the member records
  no live log, as in an election ([ADR
  0213](docs/decisions/0213-withhold-the-vote-of-a-member-whose-last-recordings-are-missing.md)).
- `cavalry doctor` names a member's older snapshots, which can be deleted to free room:
  `note log-directory-snapshots`. Nothing removes them by itself.
- `cavalry doctor` names none of these commands for a recording of a cluster member's log
  or for its newest snapshots. For a member's log directory that is full, cannot be written
  or is in the wrong place, it names no other directory and no older copy, where the member
  would be without its log. It names the page with the steps that move a member with its
  whole log ([Run a cluster](docs/how-to/run-a-cluster.md#free-room-on-a-members-disk)).
