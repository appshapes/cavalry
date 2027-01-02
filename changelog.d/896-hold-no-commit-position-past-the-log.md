- A cluster member that is elected, or takes a leader, no longer calls an entry committed
  that no quorum holds. It could when the voters with the longer logs had lost them, or were
  started on new log directories, and the member had been told a commit position past the
  end of its own log. `cluster.committed_bytes_given_up` counts the committed bytes that
  such a cluster goes on without. See [ADR
  0225](docs/decisions/0225-hold-no-commit-position-past-the-end-of-a-members-own-log.md).
