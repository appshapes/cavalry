- Two how-to pages say how a cluster's leader is stopped: [Upgrade a cluster one member at
  a time](docs/how-to/upgrade-a-cluster.md) and [Promote a standby to a
  voter](docs/how-to/promote-a-standby.md). Start it again within about 5 s, or wait
  until another member leads. A leader that is back about 10 s after it stopped can leave
  the cluster without one for a minute or longer.
- The book names the [known limits of a
  cluster](docs/explanation/where-cavalry-is-and-what-is-left.md#known-limits-of-a-cluster),
  and [Run a cluster of three members](docs/how-to/run-a-cluster.md) has the steps where
  there are any. It also says [how to free room on a member's
  disk](docs/how-to/run-a-cluster.md#free-room-on-a-members-disk): never cut a member's
  log. `cavalry record` refuses it where it can see that the log is a member's, and the
  page names the four ways that nothing refuses. Nothing in this version makes a member's
  log shorter, and it grows until the disk is full: plan the disk for it, and move a member
  to a larger one in time.
- The clients' pages and [the tutorial on a cluster](docs/tutorials/run-a-cluster.md) say
  what a missing answer means: the message can be in the log all the same, so one that is
  sent again can be applied twice. A program sends it again with the same id, and its
  service gives its answer again and does not apply it again.
