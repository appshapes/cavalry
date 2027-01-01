- A cluster whose leader can no longer write its log, on a full disk for one, goes on by
  itself: the leader gives up leadership once it has seen that the other members can
  elect another, and they elect it and commit. With a voter stopped it can lead on, and
  `cavalry doctor` on it then says what to do. Before, that leader led on and nothing was committed until an operator stopped
  it. `cavalry doctor` reports `cluster-recording-stopped` on that member and says what
  to do, and the counter `cluster.leader_recordings_stopped` counts it. On a member without
  a leader, `cavalry doctor` now names the voters that it has not heard for 10 s.
  Before, `cluster-no-leader` said that fewer than a quorum of the members ran, also where
  a quorum ran and one of them, on a new log directory, could not vote yet
  ([ADR 0201](docs/decisions/0201-have-a-leader-that-can-no-longer-write-its-log-give-up-leadership.md)).
