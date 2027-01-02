- A cluster member whose log is empty gives no vote and does not stand for leader until it
  has heard every other voter in its election, also when it has voted before. Two voters
  with empty logs could elect a leader while the one that held every committed entry was
  stopped. `cluster.voters_unheard` counts the voters such a member waits for. See [ADR
  0229](docs/decisions/0229-have-a-voter-with-an-empty-log-wait-for-every-other-voter.md).
- [Promote a standby to a voter](docs/how-to/promote-a-standby.md) says which of the two
  members strings a voter is started with when it loses its log directory during the change.
