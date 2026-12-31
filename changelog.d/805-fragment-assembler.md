- A Rust subscriber can have each message whole, however many frames carried it: make a
  `FragmentAssembler` and poll the subscription through it. A message in one frame is
  not copied. A message that cannot be whole is reported, as
  `AssemblyFault::MessageDropped`, where Aeron's assembler drops it and tells nobody.
  `Subscription::poll` is unchanged, and the other five languages are still handed
  fragments
  ([Read messages longer than one frame](docs/how-to/read-messages-longer-than-one-frame.md);
  [ADR 0200](docs/decisions/0200-hand-a-rust-subscriber-each-message-whole-and-report-the-message-it-drops.md)).
