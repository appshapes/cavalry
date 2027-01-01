# Read messages longer than one frame

A how-to page: one task, have a Rust subscriber's handler called once for each message,
with all of it, when a message is longer than one frame. What the reader does is in
[the log buffer page, "Reassembling a message"](../reference/log-buffer.md#reassembling-a-message);
why it works so is
[ADR 0200](../decisions/0200-hand-a-rust-subscriber-each-message-whole-and-report-the-message-it-drops.md).

A publication sends a message longer than `publication.max_payload_length()`, 1,376 bytes
by default, as several fragments, each in a frame of its own. `Subscription::poll` calls
its handler once for each fragment.

**Python, Node, Go, Java and .NET:** the assembler of this page is in the Rust client
alone, from 0.1.1. It comes to the five other clients with 0.2.0. Until then their `poll`
calls the handler once for each fragment.

## Prerequisites

- A Rust program that subscribes, as in
  [Publish and subscribe in ten minutes](../tutorials/publish-and-subscribe.md).
- For the memory: one buffer for each publisher whose long message is being read, 256 at
  the most, the publishers one subscription holds. A buffer is the longest message the
  stream allows, `publication.max_message_length()`: 8 MiB on `cavalry:ipc`, and 2 MiB on
  `cavalry:udp` with its default term. Only the bytes your messages fill are resident.

## Steps

1. Make one assembler for the subscription, beside it:

   ```rust,ignore
   // Not run here: `FragmentAssembler`'s own documentation holds the whole program, and
   // `just docs` runs it.
   let mut subscription = client.add_subscription("cavalry:ipc", 1001)?;
   let mut assembler = FragmentAssembler::new();
   ```

2. Poll through the assembler, and nowhere else through the subscription:

   ```rust,ignore
   // Not run here, as above.
   match assembler.poll(&mut subscription, |message, header| handle(message, header), 10) {
       Ok(_fragments) => {}
       Err(fault @ AssemblyFault::MessageDropped { .. }) => eprintln!("{fault}"),
       Err(AssemblyFault::Poll(fault)) => return Err(fault.into()),
   }
   ```

   `handle` is called once for each message, with all its bytes. The limit, 10, counts
   fragments: a poll can end inside a message, and a later poll goes on with it. So a
   poll that returns 10 may have called `handle` for no message.

3. Decide what your program does when a message is missing. `MessageDropped` names the
   session, the position and the reason. Poll again: the messages after it come whole. One
   message can be reported twice, so the reports can be more than the messages. A program
   that must have every message starts a replay of a recording of the stream ([Replay a
   recording into a subscription](replay-a-recording.md)).

4. Only when the program keeps the assembler and has read its long messages: call
   `assembler.free_unused()` to give the buffers back. `assembler.memory()` says how many
   bytes long they are together.

## How to verify it worked

Publish one message of 100,000 bytes. `handle` is called once, with a `message.len()` of
100,000. With `subscription.poll` in the place of `assembler.poll` it is called 73 times.

## When it does not work

`cavalry doctor` says which client dropped messages, for which reason, and on which
stream it first did, from the counter `client.dropped_message_reports`
([Run a driver and read doctor](run-the-driver.md)). Look while the program runs: the
count goes when its client closes. It names the first stream alone; the fault your
program prints names each message's session and position.

Two cases leave the count out, and `doctor` then says something else:

- **The driver already holds 256 counters of its clients.** `doctor` reports
  `driver.registry_full`.
- **The driver is older than 0.1.1.** It does not know the counter, and `doctor` reports
  `client_protocol.rejected_command`. The `doctor` of 0.1.0 tells you to stop the client
  and check its version. The client is sound: upgrade the driver.

- `MessageDropped` with `no-begin`, once, at the start: the subscription joined the
  stream inside a message. That is expected for a subscriber that joins a busy
  `cavalry:udp` stream, or a replay from a position inside a message. Messages from the
  next one on are whole.
- `MessageDropped` with `cut-short`, or with `no-begin` later than the start: the
  publisher stopped inside its offer, or your program also calls `subscription.poll`.
  Look for a second poll first. A message with a gap in it can be reported twice, once
  where it stops and once where its fragments go on.
- `MessageDropped` with `image-gone`: the publisher or the network went before the
  message's end, or the assembler was given another subscription. Make one assembler for
  each subscription, and run `cavalry doctor`.
- `MessageDropped` with `too-long`: something that is not a Cavalry publication sends on
  this stream.
