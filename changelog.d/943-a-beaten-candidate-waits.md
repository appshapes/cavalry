- A cluster no longer goes without a leader when its old leader comes back at the wrong
  moment. When that leader held entries that no other member had, and was back about 10 s
  after it stopped, just as the others elected, they voted for a candidate that could not
  win, over and over. Three voters had no leader for a minute, and five had none until a
  member was started again. No committed entry was lost by it
  ([ADR 0238](docs/decisions/0238-have-a-candidate-that-a-longer-log-voted-against-wait.md)).
