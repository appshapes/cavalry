# 0232. Hand a reader no message of a term that is not its position's

- **Status:** Accepted
- **Date:** 2027-01-02
- **Invariants affected:** 1, 2, 3, 4
- **Supersedes:** none. Amends `spec/frame.md` within its version 0 and
  `spec/log-buffer.md` within its version 1, and adds a counter. It is the ADR that ADR
  0195 asks for when a page's text changes within its version: "Why the pages keep their
  versions", below, says why they stay.

## Context

A log has three partitions. The driver cleans a term once every reader it counts has
passed it, and the publisher then writes a later term in the same place. So a reader that
the driver counts never finds a later term at its position.

The driver stops counting a reader when it times the reader's client out: no command of
the client arrived for the client liveness timeout, 10 s. The process may only have been
stopped, as a paused container, a suspended laptop and a program under a debugger are.
When it goes on, its client's conductor reads `client timeout` and closes the client. But
the thread that polls goes on at the same moment, and does not wait for the conductor.

Until now a read checked a frame's version, type and length, and not its term. So that
thread took whatever stood at its offset as the next message (work item 917).

**Shown, on a Mac, a debug build with the reader of `master` at `a415ad4b`,** by
`crates/cavalry-client/tests/stopped_reader.rs`: a subscriber that had read message 100
was stopped. A second reader kept the stream going. After the driver had timed the first
one out, the stream was three terms on, and the process was continued. Its poll gave it
message 190,751 as the next one, and no error. Invariant 1 says that a message is
delivered once, or its absence is reported. This delivered a message out of its order,
and 190,650 were missing with no word.

With messages of several sizes the reader's offset can fall inside a later message. Then
the message's own bytes are read as a frame's header, and bytes that look like one are
delivered as a message.

## Decision

**A reader checks that a frame is of its position's term.** After the checks of
`spec/frame.md` that exist, a reader that knows its position compares the frame's term id
and term offset with the position's. A frame that differs is rejected with `term`, a
padding frame too. All four reads have it: `poll`, `bounded_poll`, `controlled_poll` and
the block that the driver's sender and recorder read.

**A reader looks once more after its handlers.** A process can be stopped inside a
handler, after the frame was checked. So a read that gave its handler a frame looks again
at the frame where the read began, before it stores its position. When that frame is gone
or is of another term, the read fails with `overwritten`, and its position is where it
began. This is so when the read ended at a rejected frame as well: the messages before
that frame are in doubt too, and the program has to hear it.

**The driver's cleaning begins with the range's first frame.** It stores 0 in the first
eight bytes of a range and issues a release fence before it zeroes the rest. Until now
those eight bytes were zeroed last alone, so a look that fell inside a long cleaning found
the first frame whole while a message behind it had lost its bytes.

The store that was last stays last, so what it held still holds:

| Who meets the range | What it relies on | With the new first store |
| --- | --- | --- |
| a publisher, when the stream comes round | it acquires a limit that the driver raised after the whole cleaning | the same: the new store comes before that raise too |
| the driver's receiver, which inserts in an image where it finds 0 | it does its own cleaning, on the same thread, before it inserts | the same: it looks after its cleaning, never during it |
| a reader at the range's start, which finds 0 | it reads nothing there and stops, and nothing beyond it is read by that reader | the same, a little sooner. It waits for a positive length, and the publisher or the receiver stores that after writing the frame |
| the driver's unblocking, which looks for zeros | it runs on the thread that cleans | the same |
| the driver's sender, which reads frames again for a NAK while the conductor cleans | distance: it goes back half a term and one message at most, and the cleaning stays a full term behind it | the same |

Nobody takes a 0 in the first eight bytes to mean that the rest of the range is clean, and
nobody relies on the last store being last. So the order may change. Two loom models show
what is left to hold: a publisher that comes round finds the range clean, and a reader beside
a cleaning and an insert gets the new frame whole.

**What the program is told.** A poll returns `Fault::Image` with the session id, the
position and the reason, `Fault::TERM` or `Fault::OVERWRITTEN`, and the image ends, as for
any frame that fails a check. The text of `term` says that nothing from the position on
was delivered. The text of `overwritten` says that what this poll delivered of the image
may not be what was published, and that the program has to check what it did with it:
**this delivery cannot be taken back.** Both name the likely cause and say to connect
again.

The fault also names the check that a frame failed. Until now a poll said `frame` for
every one, where `spec/log-buffer.md` says that a frame's reasons are `spec/frame.md`'s.

**The C ABI stays at version 9.** Code 120 is a check that failed, and the message names
it. A program cannot do anything with `term` that it does not do with `version`: the
image has ended.

### What is counted

`client.rejected_frames`, 228, counts the reads of one client that failed. The client's
conductor adds it with `add counter` at the first one, as it does for
`client.conductor_parks_overdue` (ADR 0177), so it takes no new command, and the client
protocol does not change. `cavalry doctor` names the client and says what each reason
means. `counters.toml` and `spec/log-buffer.md` said that `log_buffer.rejected_frame`
counts what a subscriber rejects. It never did: the driver's sender, recorder and
replayer add to it, and both now say so.

**A limit of invariant 4: this record's own case is not counted.** A client that the
driver timed out has no counters, and the driver drops the commands it still sends. So a
frame that such a client rejects is counted nowhere, and the fault its program gets is
the one report. What `doctor` has is `client.timed_out`, and its text now says what a poll
of such a client returns.

The driver adds no count of its own at the time-out. A subscriber that stands still holds
its publisher back, so at the time-out it is at most a window behind, whatever it will
find when it wakes. And each subscriber of a client that was timed out meets this when
the stream has gone on, whether it had messages unread then or not. So the count would
say again what `client.timed_out` says. `client_protocol.dropped_command` moves as well
when such a client goes on, and it also moves in the ordinary course of a close, so it
keeps having no finding.

### Why the pages keep their versions

Every frame that a writer of `spec/log-buffer.md` writes, a commit, an abort, a padding
frame, an unblock, the receiver's insert and a replay, carries its position's term id and
term offset already, and passes the check. No layout, field, encoding or order of a
writer's stores changes. The cleaning's new store writes what the cleaning writes anyway.
So a driver and a client work together as before when one of them has this change and the
other has not: a new client with an older driver has the check and a look that can miss a
cleaning that is running, and an older client has neither. `spec/frame.md` stays at
version 0 and `spec/log-buffer.md` at 1.

## What it costs

For each message: two compares. Both fields lie in the 32 bytes that the reader loads
already. For each read that delivered something: one acquire fence, which is no
instruction on x86-64 and one barrier on Arm, two loads from a line that this thread read
in the same call, and two compares. For each read: one shift and one add, for the term id.
For each cleaning, in the driver: one store and one release fence. No allocation, lock,
system call or clock, and no store to a line that another thread reads.

`cfg(cavalry_unchecked)` builds both parts out with the other checks, so that
`just bench-unchecked` measures them (ADR 0010). The nightly bench judges them (ADR 0139).

## Alternatives considered

- **One compare for each read, at its start, and the look after the handlers.** It costs
  nothing per message. Lost: a process stopped inside a read is then given up to one read
  of wrong messages, and is told afterwards, where the compare per message stops at the
  next one. It is what to fall back to should the nightly bench refuse the two compares.
- **The driver writes its clean position into the log's header, and the reader compares
  it before and after a read.** Exact, with no work per message. Lost: a new field is a
  new version of the layout, and a stop inside a read is still told only afterwards.
- **Leave the cleaning's order as it was.** The look costs the same. Lost: when the driver
  has cleaned up to the position that the stopped client stored last, the range it cleans
  next begins at the very frame where that client's read began. That frame was zeroed
  last, so a look during that cleaning would have missed it, and a message with part of
  its bytes gone would have been delivered with no word.
- **Copy each message out, look, and then call the handler.** It closes every case. Lost:
  a copy of every byte, and a buffer for the longest frame. Reading in place is what the
  log is laid out for.
- **The driver cleans nothing behind a client that was timed out until the client's lock
  is free,** as it keeps the records of its counters (ADR 0179). Lost: one stopped
  process would hold its publishers for as long as it is stopped, against invariant 3.
- **The reader measures the time since its last poll, and stops past the timeout.** Lost:
  a clock read for each poll, and a host whose clock does not count a suspension.
- **Two codes of their own in the C ABI,** as ADR 0220 made for an image that goes. Lost:
  an image that goes is routine, and a program goes on; here its client is closing.

## Evidence

`crates/cavalry-shm/tests/reader_the_driver_no_longer_counts.rs` has each
read, the offset inside a message and the stop inside a handler, with no clock and no
second process. Each part of the change, taken out, turns its own test red. The loom
model `a_look_after_the_handler_finds_the_cleaning_it_ran_beside` fails without either
fence. `a_publisher_that_acquired_the_limit_finds_the_range_clean` and
`a_reader_beside_a_cleaning_and_an_insert_gets_the_new_frame_whole` pass with the new
first store in place. Both pass without it as well: they show that it harms nobody, and
not that it is needed, which the first model shows.
`crates/cavalry-client/tests/stopped_reader.rs` has the whole scene with seven stopped
processes, and is red with the reader as it was. The vectors of the region `read` in
`spec/vectors/log-buffer.json` have the check, and the committed log rounds
of Python, Node, Go, the JVM and .NET in `conformance/` meet a frame that names the term
three on. A test of `cavalry-ffi` has that frame for the C ABI.

## Consequences

- A program that is paused for longer than 10 s and goes on gets a fault, or finds its
  client closed, and never a later message as the next one.
- Two cases stay open, and `spec/log-buffer.md`, "A reader the driver no longer counts",
  names them. A reader whose offset has no frame in the later term, or lies in a message's
  zeros, reads that nothing is committed until its client closes. And a look that falls
  inside one running cleaning, by a read that began behind the first frame of the range
  cleaned, can pass though a later message of that read had lost bytes. Over `cavalry:ipc`
  that is the exception. Over `cavalry:udp` it is the usual place for a read, since an image
  is cleaned a term behind; there it takes a handler that goes on in the moment in which the
  driver cleans, and a processor that reorders stores, such as an Arm one.
- A reader that the driver counts can be told `overwritten` when nothing was overwritten. A
  publisher was held for longer than the unblock timeout before it wrote its claim's header,
  the driver padded the place, and the header comes while the handler of a read that began
  there runs. The image then ends, and what it was given was right. The fault is the late
  header's, work item 918, and ADR 0233 decides what becomes of that store.
- A body that holds a copy of a frame of this very log, with the term id and the offset
  of the reader's position, would still be taken for that frame. Chance does not make one.
- A program that compared the reason `frame` in a `Fault::Image` now finds the check.
- A client of this release at a driver of an earlier one asks for a counter that driver
  does not know. The driver refuses it once, and the client goes on without.

Revisit when the nightly bench shows a regression that is this check's, with the first
alternative, and when the log's layout gets a new version, which can carry the clean
position.

## References

Work items 917, for this record, and 913, where the scene was found by reading;
`spec/log-buffer.md`, "Reading" and "The driver"; `spec/frame.md`, "What a reader
rejects"; ADRs 0010, 0177, 0179, 0195 and 0220.
