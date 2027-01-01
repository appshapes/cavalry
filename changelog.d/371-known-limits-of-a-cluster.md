- Two how-to pages change what an operator does before a cluster's leader is stopped:
  [Upgrade a cluster one member at a time](docs/how-to/upgrade-a-cluster.md) and
  [Promote a standby to a voter](docs/how-to/promote-a-standby.md). The clients stop
  sending first, and every member names the same append position and the same commit
  position. A leader that stops while a follower lacks one of its entries can leave a
  cluster that commits nothing.
- The book names the [known limits of a
  cluster](docs/explanation/where-cavalry-is-and-what-is-left.md#known-limits-of-a-cluster),
  and [Run a cluster of three members](docs/how-to/run-a-cluster.md) has the steps where
  there are any. It also says [how to free room on a member's
  disk](docs/how-to/run-a-cluster.md#free-room-on-a-members-disk): `cavalry record
  --delete` on a member's own log can lose committed entries, and `cavalry doctor` names
  that command.
- The clients' pages and [the tutorial on a cluster](docs/tutorials/run-a-cluster.md) say
  what a missing answer means: the message can be in the log all the same, so one that is
  sent again can be applied twice. A program sends it again with the same id, and its
  service gives its answer again and does not apply it again.
