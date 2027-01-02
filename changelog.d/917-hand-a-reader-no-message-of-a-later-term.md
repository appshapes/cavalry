- A subscriber whose process was stopped for longer than 10 s, a paused container for
  example, is never handed a message from much later in the stream as the next one. Its
  poll returns `Fault::Image` with the reason `term`, or `overwritten` when it was
  stopped inside its handler, and then what that poll delivered is in doubt. A
  `Fault::Image` for a bad frame now names the check that failed, where it said `frame`.
  `cavalry doctor` has a finding for the new counter `client.rejected_frames`
  ([ADR 0232](docs/decisions/0232-hand-a-reader-no-message-of-a-term-that-is-not-its-positions.md)).
