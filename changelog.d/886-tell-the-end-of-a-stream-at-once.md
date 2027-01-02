- A subscriber over `cavalry:udp` is told that a stream ended as soon as the last message
  has gone, and not up to 100 ms later. A stream whose last message went in the last
  100 ms of the 5 s that the driver keeps a closed publication arrived whole, was never
  told as ended, and its image timed out
  ([ADR 0221](docs/decisions/0221-send-the-first-heartbeat-with-the-end-of-stream-at-once.md)).
