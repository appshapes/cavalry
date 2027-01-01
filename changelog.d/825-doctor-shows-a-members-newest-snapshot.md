- `cavalry doctor` gives the log position of each cluster member's newest snapshot, in its
  `cluster-member` note. Compare it with the position that `cavalry snapshot` printed to
  know that the member can start again from that snapshot
  ([Ask a cluster for a snapshot](docs/how-to/ask-for-a-snapshot.md)). The messages that
  name a new cluster as the way out now say what it gives up.
