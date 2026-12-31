# 0200. Hand a Rust subscriber each message whole, and report the message it drops

- **Status:** Accepted
- **Date:** 2026-12-31
- **Invariants affected:** 1, 2, 3, 6, and 4, which this leaves short (Consequences)
- **Supersedes:** none. Adds the section "Reassembling a message" to
  `spec/log-buffer.md`, whose version stays 1.

## Context

A message longer than the MTU less 32 bytes is sent as fragments, each a data frame.
`Subscription::poll` calls its handler once for each frame, so a program that sends long
messages must join them itself. ADR 0138 counts that among what an Aeron user reaches
for first (condition 2, feature 7), and ADR 0187 left it for after the beta. It is
requirement R3 of Cavalry's page on the Brigade Board. This is its first part, for Rust.
ADR 0195 binds it: a 0.1.x release moves no version, adds no variant to a public enum
and breaks no call.

Aeron's `FragmentAssembler` wraps the program's handler. It passes a message in one
frame through. It copies a longer one into a buffer for its session, which grows, and
hands it on at its END flag. `ControlledFragmentAssembler` does the same for a controlled
poll. When a fragment does not follow the one before, or the
first was never seen, it drops the message and tells nobody. Invariant 1 does not allow
that: a message is delivered once, or its absence is reported.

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
message's length, and the BEGIN and END flags. That is Aeron's `completeHeader`. Work
item 805 says that Aeron hands on the last fragment's header, and its source says
otherwise. The position that the header names is where the message begins, so a replay
from it gives the message whole; one from the last fragment's would begin inside it. An
abort leaves the whole message, and the next read hands it over again.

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

- **A closure that wraps the handler, for `Subscription::poll` to call, as in Aeron.**
  Lost: a handler sees frames alone. It learns neither that padding ended a message nor
  that an image has gone, so it would report late or never, and would hold the buffer.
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
- **A buffer that grows from small, as Aeron's.** Lost: it copies the message again at
  each growth, inside a poll, and unwritten pages cost nothing.
- **A counter in the counters file.** Lost for now: the client would add it through a
  command, which every assembler would then wait for, and the program that polls is told
  already.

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

A message dropped is in no counter, so `cavalry doctor` cannot say that a subscriber
dropped one: only the program is told, by the fault. An operator who has the program's
output alone finds it there. This falls short of invariant 4, for the reason under
"Alternatives considered".

R3 does not hold yet: the C ABI and the five clients are the next part, which is 0.2.0.

Revisit: when that part is built, which may want the bounded polls or a copy into the
caller's buffer; or when an operator needs dropped messages from the counters file.

## References

- Work item 805 on the Brigade Board, under roadmap item 519
- `spec/log-buffer.md`, "Reassembling a message" and "Reading"; `spec/frame.md`, "Flags"
- ADRs 0021, 0114, 0138, 0145, 0187 and 0195
- [Read messages longer than one frame](../how-to/read-messages-longer-than-one-frame.md)
- Aeron, `aeron-client/src/main/java/io/aeron/{FragmentAssembler,
  ControlledFragmentAssembler,BufferBuilder}.java`, read at `master` on 2026-12-31
