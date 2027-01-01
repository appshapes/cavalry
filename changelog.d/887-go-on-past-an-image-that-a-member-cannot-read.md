- A cluster member goes on when more than 256 publications reach its ingress endpoint. It
  reads the 256 that were there first, and `cavalry doctor` prints `WARN
  cluster.images_beyond_bound` for the others. Before, a burst of them stopped the member. A
  burst that meets a slow duty cycle still can. See [ADR
  0223](docs/decisions/0223-go-on-past-an-image-that-a-member-cannot-read.md).
