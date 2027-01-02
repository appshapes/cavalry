- A message is never mixed with another publisher's any more when a subscriber is replaced
  while a publisher stands between claim and commit. Before, a stream over `cavalry:ipc`
  that went on for three terms wrote a later message into that publisher's place, and its
  commit then changed bytes inside it. The driver now keeps the place until the publisher
  commits, or for 15 s, and the stream's other publishers can be refused meanwhile. The
  new counter `publication.cleaning_held` says so, and `cavalry doctor` explains it
  ([ADR 0237](docs/decisions/0237-clean-no-place-that-is-not-committed.md)).
