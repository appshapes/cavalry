# 0236. Have a client remove what it added and no handle can remove

- **Status:** Accepted
- **Date:** 2027-01-02
- **Invariants affected:** 1, 2, 3, 6
- **Supersedes:** none. It amends `spec/client-protocol.md`, "The records a client writes",
  with no new version: no command, no event and no byte of a file changes, and the driver
  does nothing that it did not do before.

## Context

A publication or a subscription ends at the driver when the client sends its remove command.
The handle sends it, when it is closed or dropped. In three cases no handle could:

1. **The remove found the command ring full.** It was not written, and nobody tried again.
   `close()` returned success.
2. **The add waited longer than the response timeout, 10 s.** The program got the error and
   no handle. The driver registered the add when it came to it, and the client passed over
   the answer.
3. **A publication's log did not open after the driver's answer,** for want of a file
   descriptor, for one. Again the program got an error and no handle.

The registration then stayed until the client closed or was timed out. The protocol page
said so of the second case and a subscription, as if it were the rule.

**A publication that stays does not end for its subscribers,** and its log stays. **A
subscription that stays stops its stream.** The driver counts it as a reader that reads
nothing. Once the window is used, the publisher is refused as back-pressured, and every
other reader of the stream gets nothing more. No message is lost, and nothing ends it but
the close of a client whose program believes that it has no subscription there.

## Decision

**The client's conductor sends every remove that no handle can send.** It keeps each
publication and each subscription of the client from before its add command goes until its
remove is with the driver.

- **A handle's remove that was not written** is sent when the ring has room.
- **An add that gave up waiting** is kept until the driver answers it. An error ends it
  there. After a ready event the conductor sends the remove.
- **A publication whose handle could not be made** after the answer is removed at once.

An image that the driver announces for such a subscription is handled as one of a removed
subscription: nothing maps it, and its record is released. When the image goes, nobody is
told. Before, those events filled the queue of a handle that was gone, and the 65th closed
the client.

What is kept is bounded: 1,025 publications and 1,025 subscriptions, the driver's own bound
and the add in flight. An add that gave up takes a place until the driver answers it, and
one whose command the driver unblocked is never answered (`spec/command-ring.md`,
"Unblocking"). That is one place for each 10 s that the program waited. Full, the registry of subscriptions refuses the next one with an
error. That of publications drops the entry, and what is lost is the conductor's second try.

**A counter's remove that finds the ring full is not sent again.** The counter holds one
record of the counters file until its client closes, and it holds back no stream.

**An older client beside a newer driver** leaves the registration behind, as the page said
before this record. The driver cannot tell it from one in use. No release had such a client.

## Alternatives considered

- **The handle waits for room.** A drop that waits blocks the program's thread for as long
  as the driver is held up, and it does nothing for an add that gave up.
- **`close()` returns the error.** A program that drops its handle sees none, and one that
  sees it has given its handle up.
- **The add that gave up sends its remove at once.** The ring keeps the order, so the driver
  reads the remove after the add. But an add can wait inside the driver for an endpoint that
  closes (ADR 0154). The remove would then find no registration, and the add would run after
  it.
- **The driver removes a subscription that does not move.** A reader may stop for as long as
  it likes, and its stream waits for it: that is what back-pressure promises.

## Evidence

On one Mac on 2027-01-02, in debug builds, one run of each. The tests hold an unfinished
claim on the command ring, so that a real driver stops reading commands and goes on with
everything else. What each was expected to do was written on work item 927 before its run.

| `crates/cavalry-client/tests/owed_removes.rs` | Without | With |
| --- | --- | --- |
| a publication closed on a full ring | its stream had not ended after 20 s | ends |
| a publication registered after its add gave up | its log was there after 20 s | goes |
| a subscription closed on a full ring | its stream stopped after 32 MiB, the window | 128 MiB arrive |
| a subscription registered after its add gave up | the same | 128 MiB arrive |
| the two closes with room on the ring | as they should | as they should |

- In both cases of a subscription the publisher was told `back-pressured` for the 20 s that
  the test waited, and the other reader was told nothing. The stream went on within 25 ms of
  the close of the client that had left the subscription.
- `an_add_whose_log_does_not_open_leaves_nothing_with_the_driver`: the log was there after
  20 s without the change, and goes with it.
- `a_remove_is_owed_when_it_was_not_sent_or_its_add_gave_up_and_was_answered` holds the
  order of the steps and the bound of the publications.
- `images_that_go_after_their_subscription_close_no_client` is a unit test of the
  registry: red at the first image past the queue's room without that half of the change.

By reading alone: an add that waits inside the driver for a closing endpoint and is
answered after its client gave up.

## Consequences

- A program may close a handle, or take a response timeout, without holding back a stream it
  no longer reads.
- The conductor looks through the client's publications and subscriptions once each cycle,
  one load each. Nothing is added for a message.
- Until the driver has read the remove, a subscription still holds its stream back. A driver
  that reads no command for a time therefore still shows.
- `cavalry doctor` says nothing of a stream that one reader holds back, whatever the reason.
  That was so before, and work item 928 has it.
- **Revisit** when a client can hold more counters than it can afford to leave behind.

## References

Work item 927, and 926, whose reading found the cases. `spec/client-protocol.md`, "The
records a client writes" and "Commands". ADRs 0154, 0179 and 0226.
