- A subscriber that is replaced while a publisher stands between claim and commit no longer
  lets a later message into that publisher's place. Before, a stream over `cavalry:ipc` that
  went on for three terms wrote one there, and the publisher's commit then changed bytes
  inside it. The driver now keeps the place until the publisher commits, or for 15 s, and
  the stream's other publishers can be refused meanwhile. A commit that comes after the 15 s
  can still change what stands there by then. The new counter
  `publication.cleaning_held` says so, and `cavalry doctor` explains it
  ([ADR 0237](docs/decisions/0237-clean-no-place-that-is-not-committed.md)).
