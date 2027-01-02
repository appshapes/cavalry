# 0237. Clean no place that is not committed

- **Status:** Accepted
- **Date:** 2027-01-02
- **Invariants affected:** 1, 3, 4
- **Supersedes:** none. Amends `spec/log-buffer.md` within its version 1, "The driver", and
  adds a counter. No layout changes, and no store of a publisher or a subscriber.

## Context

The driver cleans a publication's log up to the consumer position, the slowest reader's.
It took every byte below that for read. But a subscriber joins at the producer position,
and so does a recording that is a publication's first reader. The consumer position then
jumps, and the jump can pass a claim that is still open:

1. Publisher P claims a place on a shared publication and stands still before it commits.
2. The stream's only subscriber leaves, and another one joins, past the claim. In a rolling
   restart the new one joins first. A recording that is stopped at the claim while a
   subscriber is past it does the same.
3. Nothing that the driver counts stands at the claim any more, so it cleaned the place.
4. Another publisher goes on. Three terms later its message has that place.
5. P goes on, writes its body and commits, **into the middle of that message.**

**Shown on a Mac on 2027-01-02, with a real driver, at `a415ad4b`:** the subscriber was
handed a message with 72 of its 992 bytes from P, and no error. P was told a position. It
was so when the only subscriber was replaced and in a rolling restart (work item 925).
No counter moved. It takes three terms, 192 MiB over `cavalry:ipc`, and a pause of seconds.

Invariant 1 is broken in silence, so the release 0.1.0 waited for this record's change.

## Decision

**The cleaning goes from frame to frame and stands still at the first place that is not
committed.** It looks at the frame lengths alone, before it zeroes them. It does not matter
who joined, left or stopped recording.

**An open claim is told from a place that nobody claimed by the tail.** A publisher moves
the tail first and writes its header after that. In between, its place has a length of 0,
as a place has that nobody claimed. The cleaning looks only below the consumer position.
That position is a reader's, who read up to it, or the producer position at a join, which
is a tail the driver loaded. Every place below a tail was claimed, so a length of 0 there
is a claim whose header is still to come.

**For the limit the open claim is one more reader, which stands at it.** The other
publishers can go on for a window past it, and are then told `back pressured`. The stream
behaves as if the earlier subscriber still stood there.

They have to be able to go on that far. A publisher that died before it wrote its header
leaves a length of 0, and the unblocking finds where that claim ends by the next frame
behind it. The first draft of this change only held the limit still while the claim was
open. When the stream had no subscriber for a moment, the limit had been lowered to the
claim. So nobody could write behind it, and the stream would have stood for good. Review
found that before it was merged.

**After the unblock timeout, 15 s, the driver unblocks the claim,** as it does where a
subscriber stands at one. Without that, a publisher that died would hold its stream for
good.

**Counted:** `publication.cleaning_held`, for each claim at which the cleaning has stood
for a second. A publisher that runs commits within microseconds, and a join in that moment
is no news. `cavalry doctor` explains it.

**A frame length that is impossible at its place closes the publication,** as an impossible
tail does (ADR 0010), and is counted in `log_buffer.rejected_frame`. Nothing tells where
the next frame begins, so nothing tells which places are open.

**Found on the way:** the unblocking took a partition's tail for the tail of the claim's
term. The publishers can be two terms past a claim that only the cleaning waits for, and
that tail then names a later term. A claim with no header would have been left there for
good, and a padding frame would have carried the later term's id. It now asks whose tail
it is.

## What it costs

Nothing for a publisher or a subscriber, and nothing for a message. In the driver, one
acquire load for each frame before it is cleaned, from a line that the cleaning is about to
write.

## Alternatives considered

- **Look for open claims when the first subscriber joins.** Lost: a rolling restart and a
  recording that stops jump as well, and a claim that is open for a microsecond would have
  to be remembered and let go.
- **Let the limit run a whole term past the claim,** and not the window. The other publishers
  would be refused half a term later. Lost for now: it is a new rule for when a publisher is
  refused, and the window is enough. Work item 918 can take it up.
- **Start a new subscriber at the lowest open claim.** Lost: it would be handed messages
  from before it joined, and a recording would begin before its command.
- **Let the publisher check its place at commit.** That is a swap for each message, and work
  item 918 weighs it.

## Evidence

On a Mac on 2027-01-02, debug builds. What each run was expected to show was written on
work item 925 before it.

`crates/cavalry-client/tests/open_claim.rs`, on a real driver, one run without the change
and two with it:

| The subscriber | Without | With |
| --- | --- | --- |
| stays at the claim | the other publisher waits within a term, and every message is whole | the same |
| is replaced, and no claim is open | every message is whole | the same |
| the only one is replaced while a claim is open | **one message with the claim's bytes inside** | every message is whole, and the other publisher waits within a term |
| is replaced in a rolling restart | **the same** | the same as above |
| is replaced a hundred times under two publishers that do not rest | every message is whole, and the stream goes on | the same |

`publication.unblocked` stayed 0 in all of them. They hold the claim in a process that runs,
and the loom model `a_place_is_cleaned_only_once_its_publisher_has_committed` holds the
moment between the tail and the header.

Each rule was taken out once, and its tests were red:

| Taken out | Red |
| --- | --- |
| the cleaning looks at each frame | all five tests of the conductor for this record |
| the claim bounds the limit | the limit within a window of the claim, and a claim with no header and nothing behind it |
| the claim lets the limit rise to its window | a claim with no header and nothing behind it |
| the unblocking looks where the cleaning stands | those two, and the unblocking of a claim with and without a header |
| the unblocking asks whose tail it is | a claim whose partition was rotated into, in `cavalry-shm` |
| a length of 0 is a claim | the loom model, as two threads that write the same bytes |

## Consequences

- A subscriber can be replaced while a publisher stands inside a claim, and no message is
  changed.
- **The other publishers of that stream can be refused for up to 15 s** where they went on
  before. With the earlier subscriber still there they were refused as well.
- **What P is told is not changed.** It is told a position for a message that was claimed
  before the new subscriber joined, which that subscriber does not get, as with any message
  from before a join.
- **A publisher that stands still for longer than 15 s is not covered.** The driver has
  padded its place by then. When it commits after that, it writes into a place that is not
  its own any more. That was so before, and is work item 918's.
- Several claims left open by publishers that died are unblocked one after the other, 15 s
  each, as where a subscriber meets them.

Revisit with ADR 0233, which decides what a publisher that wakes late may still write.

## References

Work items 925, for this record, and 918; `spec/log-buffer.md`, "The driver"; ADRs 0010,
0048 and 0232.
