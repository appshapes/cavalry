- A cluster whose leader can no longer write its log, on a full disk for one, goes on by
  itself: the leader gives up leadership, and the other members elect another and
  commit. Before, that leader led on and nothing was committed until an operator stopped
  it. `cavalry doctor` reports `cluster-recording-stopped` on that member and says what
  to do, and the counter `cluster.leader_recordings_stopped` counts it
  ([ADR 0201](docs/decisions/0201-have-a-leader-that-can-no-longer-write-its-log-give-up-leadership.md)).
