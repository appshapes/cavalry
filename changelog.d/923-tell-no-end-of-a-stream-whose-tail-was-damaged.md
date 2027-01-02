- A subscriber on another host is told when the publisher's driver closed the stream because
  a client had damaged the publication's log: its poll returns `Fault::Image` with the reason
  `end-not-seen`. Before, the stream could end as if it were whole, with messages missing.
  What was committed is still sent for the 5 s that the driver keeps a closed publication.
  `image.timed_out` counts such an end on the subscriber's host, and `cavalry doctor` names
  the cause there. On the publisher's own host a subscriber is told the same, also one that
  had read every message. Before, such a program was told nothing and its image went at
  once; now it is told after 5 s. This is meant: nobody knows whether there was more ([ADR 0235](docs/decisions/0235-tell-no-end-of-a-stream-whose-tail-was-damaged.md)).
- `log_buffer.rejected_tail` counts a damaged log once, and no longer once for each duty
  cycle of the driver.
- Two new counters on the publisher's host, `sender.dropped_frames` and
  `sender.dropped_unknown`, count the datagrams that a send endpoint drops: those that it
  cannot read, and those for a stream that it does not send
  ([Counters](docs/reference/counters.md)).
