- A cluster of five no longer stays without a leader when its old leader comes back at the
  wrong moment. When that leader held entries that no other member had, and was heard again
  just as the others elected, they could vote for a candidate that could not win, over and
  over, until a member was started again. No log and no committed entry was lost by it
  ([ADR 0238](docs/decisions/0238-have-a-candidate-that-a-longer-log-voted-against-wait.md)).
