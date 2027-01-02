- A client stays open when its host's clock is set forward by more than 10 s, or its host
  wakes from a suspend that long. It judges its driver by a heartbeat that stopped
  changing, and no longer by how old the heartbeat looks
  ([ADR 0226](docs/decisions/0226-judge-an-open-clients-driver-by-a-heartbeat-that-stopped-changing.md)).
  A heartbeat's age alone no longer closes an open client. A test that stored an old
  heartbeat to close one needs another way: [What closes a client for
  sure](docs/explanation/what-brigades-server-relies-on.md#what-closes-a-client-for-sure).
