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

With this record such a publication is closed as the driver closed one with an impossible
tail until now: at its consumer position, and a sender is given that position as the end.
Over `cavalry:udp` a stream that was cut so can look whole to its subscriber. **Which end
a cut stream is told is not this record's to say but ADR 0235's** (work item 923), for both
cases together.

**Found on the way:** the unblocking took a partition's tail for the tail of the claim's
term. The publishers can be two terms past a claim that only the cleaning waits for, and
that tail then names a later term. A claim with no header would have been left there for
good, and a padding frame would have carried the later term's id. It now asks whose tail
it is.

## What it costs

Nothing for a publisher or a subscriber, and nothing on a message's path. The driver pays:
one acquire load for each frame before it is cleaned, from a line that the cleaning is
about to write. That reads as free and is not. A frame's length tells where the next frame
begins, so the processor cannot load ahead.

These are the driver's work for the frames it cleans, and no latency of a message. 4 MiB at
p50, beside the least time in which one publisher wrote as much with nothing else running,
and one pass over a window of 32 MiB, p50 / max. The publisher claimed and committed and
wrote nothing into its messages, so a real one takes longer.

On a Mac (Apple silicon), a release build, one run:

| Frames | 4 MiB written | Cleaned before | Cleaned now | A window before | A window now |
| --- | --- | --- | --- | --- | --- |
| 32 bytes | 1,056 µs | 71 µs | 315 µs | 0.57 / 0.61 ms | 2.53 / 2.65 ms |
| 64 bytes | 584 µs | 71 µs | 198 µs | 0.58 / 0.66 ms | 1.61 / 1.79 ms |
| 1,024 bytes | 320 µs | 71 µs | 202 µs | 0.57 / 0.63 ms | 0.93 / 1.08 ms |

On Linux (x86-64), on a host that also ran other work, a release build, three rounds. Here the
publisher fills its messages, and its time is the middle one of twelve terms. Each cell has the
range of the rounds' p50, and a window its longest pass behind that:

| Frames | 4 MiB written | Cleaned before | Cleaned now | A window before | A window now |
| --- | --- | --- | --- | --- | --- |
| 32 bytes | 3,588–3,590 µs | 239–241 µs | 499–514 µs | 1.9 / 2.2 ms | 4.6–6.5 / 7.0 ms |
| 64 bytes | 1,736–1,739 µs | 243–244 µs | 622–632 µs | 1.9 / 2.7 ms | 3.9–5.7 / 6.6 ms |
| 1,024 bytes | 422–424 µs | 242–244 µs | 408–410 µs | 1.9 / 2.0 ms | 2.3–3.3 / 3.5 ms |

**With frames of 1,024 bytes the cleaning keeps up with about one stream there that is written
as fast as memory takes it,** where it kept up with about one and three quarters. With frames of
32 bytes it is about seven, where it was fifteen. That is arithmetic on the table.

A run before this one, of the same code, cleaned faster: 4 MiB took 270 to 273 µs with frames of
1,024 bytes, and 423 to 639 with frames of 64. Why the two differ is not known. So the slower
one is the cost.

What follows is **arithmetic on the Mac's table, and not a run:**

- **Many streams.** One conductor cleans for every stream of its driver. Of publishers that
  write as fast as the table's, each on a stream of its own, it kept up with four at frames
  of 1,024 bytes and keeps up with one now. At frames of 32 bytes that was fourteen and is
  three.
- **An ordinary stream.** 100,000 messages a second take 0.5% of the conductor's time with
  frames of 1,024 bytes, where they took 0.2%, and 0.03% with frames of 64 bytes, where they
  took 0.01%. A driver that cleans a frame or two at each pass was not measured.

**The longest pass is what other streams feel.** One pass cleans as far as the slowest reader
went, at most to the end of a term. It is long when that reader jumps by a whole window, as
when a slow one is removed and the next one is at the front. Meanwhile the conductor reads no
command, a keepalive among them, stores no heartbeat, and raises no other stream's limit. The
sender's and the receiver's threads go on. So it was before, for 0.6 ms on the Mac and 2 ms on
Linux. A publisher that stands at its limit waits that much longer, and one with room left does
not notice. Several streams that jump in one cycle add up.

The pass grows with the window, which `spec/log-buffer.md` lets be half of a term of 1 GiB. By
arithmetic that is up to 112 ms on Linux with frames of 32 bytes, where it was 34, and 56 ms with
frames of 1,024. On the Mac it is 42 ms and 17, where it was 10. A client is given up after ten
seconds of silence, so none is given up for it. Work item 949 gives a pass a bound.

At the bound nothing is lost: the limit waits for the cleaning, and publishers are told `back
pressured`. **No counter says by itself that the cleaning is why.** It can be read from two
over `cavalry:ipc`: `publication.limit` stands a window past the slowest
`subscription.position` while the driver keeps up, less an eighth of it at the most, and
nearer than that when it does not. The text of `publication.limit` names a slow subscriber
alone. Work item 928 has that.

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

Revisit with ADR 0233, which decides what a publisher that wakes late may still write. And
when a driver's cleaning is seen not to keep up, or a stream is seen to wait for another
one's cleaning. There are two ways back: the look can be left out where only reading moved
the consumer position, and one pass can be given a bound of its own, which is work item 949.

## References

Work items 925, for this record, and 918; `spec/log-buffer.md`, "The driver"; ADRs 0010,
0048 and 0232.
