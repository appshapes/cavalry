# Read messages longer than one frame

A how-to page: one task, have a Rust subscriber's handler called once for each message,
with all of it, when a message is longer than one frame. What the reader does is in
[the log buffer page, "Reassembling a message"](../reference/log-buffer.md#reassembling-a-message);
why it works so is
[ADR 0200](../decisions/0200-hand-a-rust-subscriber-each-message-whole-and-report-the-message-it-drops.md).
In Aeron, this is `FragmentAssembler` ([glossary](../glossary.md)).

A publication sends a message longer than `publication.max_payload_length()`, 1,376 bytes
by default, as several fragments, each in a frame of its own. `Subscription::poll` calls
its handler once for each fragment. The other five languages have that call alone in this
version.

## Prerequisites

- A Rust program that subscribes, as in
  [Publish and subscribe in ten minutes](../tutorials/publish-and-subscribe.md).
- For the memory: one buffer for each long message that is being read at one time. A
  buffer is the longest message the stream allows, `publication.max_message_length()`:
  8 MiB on `cavalry:ipc`, and 2 MiB on `cavalry:udp` with its default term. Only the
  bytes your messages fill are resident.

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
   session, the position and the reason, and the next poll goes on with the next whole
   message. A program that must have every message starts a replay of a recording of the
   stream ([Replay a recording into a subscription](replay-a-recording.md)).

4. Only when the program has less memory than the default allows, 256 MiB of buffers:
   make the assembler with `FragmentAssembler::with_memory_limit(bytes)`. A long message
   that finds no room waits in the log, unread, and its publisher is back-pressured.
   Nothing is dropped. `assembler.waiting()` says how many publishers' streams wait.

## How to verify it worked

Publish one message of 100,000 bytes. `handle` is called once, with a `message.len()` of
100,000. With `subscription.poll` in the place of `assembler.poll` it is called 73 times.

## When it does not work

- `MessageDropped` with `no-begin`, once, at the start: the subscription joined the
  stream inside a message. That is expected for a subscriber that joins a busy
  `cavalry:udp` stream, or a replay from a position inside a message. Messages from the
  next one on are whole.
- `MessageDropped` with `cut-short`: the publisher stopped inside its offer, or your
  program also calls `subscription.poll`. Look for a second poll first.
- `MessageDropped` with `image-gone`: the publisher or the network went before the
  message's end. Run `cavalry doctor`
  ([Run a driver and read doctor](run-the-driver.md)).
- `MessageDropped` with `too-long`: something that is not a Cavalry publication sends on
  this stream.
- Messages arrive late, and `assembler.waiting()` stays above 0: the memory limit holds
  them. Raise it, or read the stream with more subscriptions, each with an assembler.
