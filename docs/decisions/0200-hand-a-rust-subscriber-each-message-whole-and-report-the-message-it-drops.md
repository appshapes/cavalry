# 0200. Hand a Rust subscriber each message whole, and report the message it drops

- **Status:** Accepted
- **Date:** 2026-12-31
- **Invariants affected:** 1, 2, 3, 4, 6
- **Supersedes:** none. Adds the section "Reassembling a message" to
  `spec/log-buffer.md`, whose version stays 1.

## Context

A message longer than the MTU less 32 bytes is sent as fragments, each a data frame.
`Subscription::poll` calls its handler once for each frame, so a program that sends long
messages must join them itself. ADR 0138 counts a whole message among what a user
reaches for first (condition 2, feature 7), and ADR 0187 left it for after the beta. It is
requirement R3 of Cavalry's page on the Brigade Board. This is its first part, for Rust.
ADR 0195 binds it: a 0.1.x release moves no version, adds no variant to a public enum
and breaks no call.

A reader that joins them can find that it was not given all of a message. To drop what
it has and say nothing would break invariant 1: a message is delivered once, or its
absence is reported to the subscriber.

What a reader can meet, read in the driver and tried in
`crates/cavalry-client/tests/fragment_assembler.rs`:

- A `cavalry:ipc` image joins at the producer position, which is the end of a whole
  offer, so never inside a message.
- A subscription added to a live `cavalry:udp` image joins at its rebuild position
  (ADR 0145), which can be inside a message. A replay starts at any frame it is told.
- A publisher that dies inside an offer leaves its first fragments committed. After
  15 s the driver puts padding where the rest would be, and padding reaches no handler.
- A message may be longer than a receiver window, so a reader that waited for all of a
  message before it read any would wait for ever.
- The receiver reports the position of the slowest subscriber on its driver of a
  `cavalry:udp` stream, so a subscriber that leaves a message unread holds the stream for
  every other one there; and with `min` flow control, for those of every host.

## Decision

`cavalry-client` gains `FragmentAssembler`, which `cavalry` exports. A program makes one
beside a subscription and calls `assembler.poll(&mut subscription, handler,
fragment_limit)`, with the handler that `Subscription::poll` takes, or
`assembler.controlled_poll`, with the handler that `Subscription::controlled_poll` takes.
`Subscription::poll` does what it did.

**What the handler is given.** A message in one frame, as the view into the log it is. A
longer one once, from the assembler's buffer, with the header that one frame holding all
of it would have: the first fragment's place, ids and reserved value, 32 bytes and the
message's length, and the BEGIN and END flags. The position that the header names is
where the message begins, so a replay from it gives the message whole; one from the last
fragment's would begin inside it. An abort leaves the whole message, and the next read
hands it over again.

**How a dropped message is reported.** The poll that finds the break returns
`AssemblyFault::MessageDropped`, with the session id, the position of the first fragment
read, and one of four reasons: `no-begin`, `cut-short`, `too-long` and `image-gone`. It
returns at the break, before any later message of that image, so nothing is merged and
the place is known. The next poll goes on. The fragments that follow a break one after
another are passed, as the rest of the message that was reported. One that is not where
the one before it ended is a break of its own and is reported, because it may be another
message's: two publishers of one shared log can both be padded, one after the other. So
a message with a gap in it can be reported twice, once where it stops and once where its
fragments go on, and the reports can be more than the messages. No message that the
assembler was given a fragment of goes unreported.

**How a dropped message is counted.** The fault tells the program. An operator who has
`cavalry doctor` and not the program's output needs a counter (invariant 4), so
`counters.toml` gains `client.dropped_message_reports`, id 216, of the scope `client`.
It counts reports, which can be more than the messages.

- **Who adds it.** The client's conductor, at the first report for a reason, as it adds
  `client.conductor_parks_overdue` (ADR 0177). The poll that reports adds one to a word
  the two threads share and returns. No thread waits for the driver's answer, and a
  client that drops nothing has no such counter.
- **Its key** is the client id, the reason, and the stream of the first report for that
  reason, so a client has four at the most. `doctor` names all three, and says that other
  streams of the client may have dropped messages too, and that each fault names its own.
- **When the driver refuses it,** because its 256 client counters are taken or because it
  is of a version that does not know id 216 (error code 11), the conductor does not ask
  again. The reports are then in no counter, and `doctor` cannot say that a message was
  dropped. The program is told as before. The refusal itself is counted, one for each
  reason: a full table in `driver.registry_full`, and an id the driver does not know in
  `client_protocol.rejected_command`. For the second, the `doctor` of 0.1.0 says that a
  client sent a command the protocol does not allow, and to stop that client, though the
  client is sound. That text cannot change any more; from this version on `doctor`'s
  says that a newer client may have asked for a counter the driver does not know.
- **When the client closes** or is timed out, the driver frees the counter and the count
  goes with it. An operator who looks after the program has ended finds nothing.

No page of `spec/` changes its version for it: a counter a client adds is an entry of
`counters.toml`, and `add counter` is as it was. ADR 0195 says that a driver's counter is
no public API, because it is such an entry and the counters file stays at its version.
Both are so of a client's counter, so a 0.1.x may add this one.

`AssemblyFault` is a type of its own, whose other variant carries the subscription's
`Fault`: a new variant of `Fault` would be 0.2.0 (ADR 0195).

**When buffers are made, and their bound.** A buffer is made when a long message begins
and no free one fits. It is as long as the longest message its image's log allows, the
lesser of a term ÷ 8 and 16 MiB, so it never grows under a message. Its unwritten pages
are not resident. It goes back to a pool at the message's end, and there are never more
buffers than messages were in assembly at once, one for each image: 256 at the most,
`MAX_IMAGES`, each no longer than the longest message of any image the assembler has
read. A buffer is kept when its image goes, until `free_unused`.

**What happens at the bound.** Nothing waits and nothing is dropped, because the bound
is the subscription's own: every image it can hold has a buffer when it needs one. The
image past it is refused by the subscription, as `Fault::ImagesFull`, with an assembler
or without.

**What frees the buffer of an image that has gone.** The assembler's next poll. The
subscription counts the images it gives up, and an assembler that finds the count moved
looks for its images, reports a message left unfinished as `image-gone`, and takes the
buffer back. What it knows is kept by the image's correlation id, which a driver gives
once, and not by its session id, so a session that comes back on a new image never
meets the old one's fragments.

**What is covered.** `poll` and `controlled_poll`. `bounded_poll` and
`bounded_controlled_poll` are not: they read a cluster's log, whose entries are one frame
each in this version, and a limit inside a message would hold part of it. A later version
can add them.

**Why the page's version stays 1.** No byte of the file, the layout or the wire changes,
and every reader of version 1 reads what it read. The new section describes a reader
that a client may offer above "Reading". It says that a reader that hands on each frame
conforms, as the five other clients' do, so no conformance vector or test changes.

## Alternatives considered

- **A closure that wraps the handler, for `Subscription::poll` to call.** Lost: a handler
  sees frames alone. It learns neither that padding ended a message nor that an image has
  gone, so it would report late or never, and would hold the buffer.
- **A second handler, or a `Result` in the handler, for the report.** Lost: every other
  fault of a subscriber is the poll's own answer (ADR 0021), which `?` carries and a
  binding turns into an exception.
- **An assembler that owns the subscription.** It would rule out a second poll beside
  it. Lost: a program would reach its subscription through another type, and the C ABI's
  handle, the next part, holds a subscription already. A second poll that
  reads part of a message is reported instead.
- **Wait for the whole message in the log, and copy it once.** One buffer for each
  subscription. Lost: a message longer than the receiver window never comes whole.
- **A buffer for every image at its join.** Lost: 256 images of `cavalry:ipc` are 2 GiB
  for streams that may never carry a long message.
- **A limit in bytes on all the buffers, with a message that finds no room left unread
  until one is free.** This was built first, with 256 MiB as the limit. Lost: two
  subscribers of one `cavalry:udp` stream, each inside a message that the other has left
  unread, hold both publishers at their windows, so neither message ends and both wait
  for ever, with no fault (invariant 3). An image that went while its message waited took
  the message with it, unreported (invariant 1).
- **The same limit, with the message dropped and reported.** Lost: it drops messages that
  the subscriber had the means to read, to save a small part of what its logs take.
- **A buffer that grows from small.** Lost: it copies the message again at each growth,
  inside a poll, and unwritten pages cost nothing.
- **No counter.** This record first chose that, and gave two reasons, both wrong. It
  said that every assembler would wait for the command that adds the counter; ADR 0177
  had already shown a conductor adding one that nobody waits for, and the record's author
  had not looked. And it said that the program is told already; that is invariant 1, and
  invariant 4 is for the operator, who may not have the program's output.
- **A counter for each subscription and reason,** so that `doctor` names every stream.
  Lost: a driver holds 256 client counters for all its clients, and a cluster member's
  are among them. One program with many subscriptions could fill the table, and a member
  that started later would be refused its own. A bound outranks what is observed. The
  choice makes that rarer and does not end it: four is the bound of a client, and a
  driver takes 256 clients. Sixty-four clients with a report for each reason fill the
  table, and so do 256 that each joined a `cavalry:udp` stream inside a message.

## Evidence

- `crates/cavalry-client/tests/fragment_assembler.rs`, twelve tests against a real driver:
  256 images inside a message at once, and the one past them; a replay and a second
  `cavalry:udp` subscription that begin inside a message, each told once; a message cut
  by padding, by the next message and by a second poll, and fragments left after a second
  break; messages too long; an image that goes, two that go between two polls with a new
  one in their place, an image that fails a check, a client that closes and another
  subscription; aborts and breaks; six lengths, 0 bytes to the longest allowed, over
  `cavalry:ipc` and `cavalry:udp`; two publishers' messages of 20 fragments, read 7
  fragments at a time.
- The counter, in the same file: three streams' reports under one key for each reason,
  with the first stream; a report of the subscription that was polled before, under that
  one's stream; none for a client that dropped nothing, and none after the close. With
  the driver's 256 client counters taken, both faults still come, the driver counts two
  refusals, one for each reason, and no more after further reports.
- `crates/cavalry/tests/dropped_messages.rs`: `doctor` names the client, the reason and
  the stream of a dropped message from the directory of a running driver.
- Error code 11 is tested where the conductor reads the answer, in
  `crates/cavalry-client/src/conductor.rs`, and not against a driver of 0.1.0:
  `conformance/upgrade/` runs each program with a driver of its own build, so it does not
  hold that pair. Work item 845 runs it, this client against the published driver of
  0.1.0, before 0.1.1 is cut.
- `crates/cavalry-client/tests/fragment_assembler_allocations.rs`: 6,000 messages on
  each transport from two publishers, two in three of them of ten fragments, with no
  allocation and no reallocation in the process.
- No latency was measured, and none is claimed.

## Consequences

A Rust program reads long messages with one more line. The cost for a message in one
frame is a look at its flags; for a longer one it is one copy. A program that polls
through the assembler handles one more fault, which a subscriber that joins a busy UDP
stream can meet at its start.

A buffer is made inside a poll, the first time messages need it. A program whose first
long message must not wait for the allocator sends one before it measures. With streams
of different term lengths a short buffer is given up for a longer one, so sizes only
rise and that ends.

A poll that returns costs one look at what it returns, and a client's conductor looks at
four words on each pass. Neither is work for each message.

R3 does not hold yet: the C ABI and the five clients are the next part, which is 0.2.0.

Revisit: when that part is built, which may want the bounded polls or a copy into the
caller's buffer; or when an operator needs the count of a client that has closed, or
each stream's own.

## References

- Work item 805 on the Brigade Board, under roadmap item 519
- `spec/log-buffer.md`, "Reassembling a message" and "Reading"; `spec/frame.md`, "Flags"
- ADRs 0021, 0114, 0138, 0145, 0187 and 0195
- [Read messages longer than one frame](../how-to/read-messages-longer-than-one-frame.md)
