- `spec/client-protocol.md` now says what a reader does with a string's padding, or a
  bytes field's, when the padding is not zero. The reader passes over it without
  reading it, and the field's value is the same as with zero padding. A writer still
  writes zeros, and the page's version is still 11. The test vectors gain an optional
  key, `encoded`: the bytes a valid vector's fields encode to, where they differ from
  the vector's own. Four new vectors pin the rule, so an implementation in another
  language is held to it by `just conformance`
  ([ADR 0189](docs/decisions/0189-let-a-reader-pass-over-a-strings-padding.md)).
