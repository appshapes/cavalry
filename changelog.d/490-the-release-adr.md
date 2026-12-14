- Release 0.1.0's surfaces are named. The ADR states the version of each of the ten
  `spec/` pages it ships, the C ABI at version 8 among them, and what 0.1.x promises.
  A 0.1.x release moves the version of no `spec/` page, so of no wire format,
  shared-memory layout or on-disk format, nor the C ABI's. It breaks no public API of
  the `cavalry` crate or of a client. The nine crates and the five clients of a 0.1.x
  release are released together, at one version. A change that moves one of those
  versions, or breaks one of those APIs, is released as 0.2.0, with its upgrade rule in
  its own ADR. The ADR also says how each registry spells 0.1.0, what two later
  changes may still refine, and what 0.1.0 does not hold
  ([ADR 0195](docs/decisions/0195-freeze-0-1-0s-surfaces-state-what-0-1-x-promises-and-carry-the-linked-crates-notices.md)).
