- A Rust subscriber can have each message whole, however many frames carried it: make a
  `FragmentAssembler` and poll the subscription through it. A message in one frame is
  not copied. A message that cannot be whole is reported, as
  `AssemblyFault::MessageDropped`, and no part of it is handed over; the client counts
  those reports in `client.dropped_message_reports`, which `cavalry doctor` explains.
  `Subscription::poll` is unchanged. The assembler is in the Rust client in 0.1.1, and
  comes to the five other clients, Python, Node, Go, Java and .NET, with 0.2.0: until
  then they are handed fragments
  ([Read messages longer than one frame](docs/how-to/read-messages-longer-than-one-frame.md);
  [ADR 0200](docs/decisions/0200-hand-a-rust-subscriber-each-message-whole-and-report-the-message-it-drops.md)).
