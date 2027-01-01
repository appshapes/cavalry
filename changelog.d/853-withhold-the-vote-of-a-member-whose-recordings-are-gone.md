- A cluster member that starts and finds the last recordings of its log missing no longer
  votes, or stands, before it has caught up with a leader. Before, a cluster could elect a
  leader without entries that it had answered to a client, and lose them, after a
  recording of one member's log was deleted and the leader was lost
  ([ADR 0213](docs/decisions/0213-withhold-the-vote-of-a-member-whose-last-recordings-are-missing.md)).
