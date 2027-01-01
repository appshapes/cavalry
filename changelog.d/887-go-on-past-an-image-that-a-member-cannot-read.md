- More than 256 publications to a cluster member's ingress endpoint no longer stop the
  member. It goes on with the 256 that were there first, and `cavalry doctor` prints `WARN
  cluster.images_beyond_bound` for the others. See [ADR
  0223](docs/decisions/0223-go-on-past-an-image-that-a-member-cannot-read.md).
