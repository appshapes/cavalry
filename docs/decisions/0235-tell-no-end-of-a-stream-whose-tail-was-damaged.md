# 0235. Tell no end of a stream whose tail was damaged

- **Status:** Accepted
- **Date:** 2027-01-01
- **Invariants affected:** 1, 4
- **Amends:** `spec/udp.md`, "The sender", "Counters" and "What a reader rejects", within
  version 4, and `spec/log-buffer.md`, "Reading" and "The driver", "Checks", within version
  1, and the row `end-not-seen` of `spec/client-protocol.md`, within version 11. No frame,
  no channel key and no layout changes. Where ADR 0220 says that the driver
  ends such a log at the slowest reader's position, this record replaces it

## Context

A publication's log is shared memory that its publisher's process can write. The driver
checks the tail before it uses it (ADR 0010). When the tail is damaged, the driver closes the
publication. It used the position of the slowest reader as the end of the stream.

Over `cavalry:ipc` that was right in most cases. A subscriber has the log itself, looks for a
message at its position, and reports `unread` (ADR 0220). One case was left. A frame that was
claimed and never committed can stand at the reader's position, with committed messages behind
it. The reader was then at the stored end and found nothing, so it took the stream for whole.

Over `cavalry:udp` it was a false report of delivery. The slowest reader there is the sender.
The sender was given its own position as the end, so it was there already. It said "end of
stream" at once and sent nothing more. The driver on the other host ended the image there, as
it ends a stream that was read whole.

Measured at commit `a415ad4b`, in eleven rounds of eleven: a publisher had committed 4,000
messages, and its sender was held back by a subscriber that read nothing for a while. The tail
was damaged. The subscriber read 2,048 messages and its image went. No fault was returned.
`image.ended` rose on its host, as after any close. An ordinary close from the same state
brought all 4,000.

Two counters were wrong beside it. The driver counted the one damaged tail again on each duty
cycle, 703,452 to 907,036 times in those rounds. And a send endpoint dropped control frames
that it could not read, or that named a session it does not have, without a count. The page
says that every rejection counts.

## Decision

**With a damaged tail the driver stores no end of stream, and gives the sender none.** It does
not know where such a stream ends, so it does not say. The sender does what it did before the close, for the linger
of 5 s: it sends what was committed, as far as its receivers let it, answers NAKs and sends
heartbeats. None carries the end of stream. Then it stops, as a publisher's host does that
goes away.

**The subscriber's host sees an image that timed out.** That is 10 s after the last frame. The
poll returns `end-not-seen`, `image.timed_out` rises and `image.ended` does not. `cavalry
doctor` names a damaged publication among the causes, and the counters on the publisher's host
that confirm it: `log_buffer.rejected_tail` for a tail, `log_buffer.rejected_frame` for a frame.

**On the publisher's host the log stays for the linger,** and a subscriber reads on what was
committed. When the image goes, it is told `unread` if a message stands at its position, and
`end-not-seen` if none does.

**A recording of the publication is stopped by the driver** once it has stood still for the
length of the linger with no committed frame at its position. It has no end to stop at by
itself. It takes everything committed up to the first frame that was claimed and not
committed. A recorder that is held up is waited for without a bound, as at an ordinary close.

**A tail that went back is damaged too.** Its term id can be right and its offset too low. The
driver took such a value for the producer position, and at a close for the end, below what its
sender had sent. Now a position below the highest one that the driver has loaded, or below its
sender's, is a damaged tail. It is one comparison each time the driver loads the tail, at most
every 2 ms. At a close the driver also looks whether a committed frame stands at the end that
it has loaded. If one does, it loads the tail once more. A publisher that was still at work has
moved the tail past that frame; a tail that was lowered has not moved, and is damaged.

**A frame whose length is impossible ends the publication in the same way.** The driver's
cleaning can meet one (ADR 0237), and closes the publication then. Nothing tells where such a
stream ends either, so no end is told.

**`log_buffer.rejected_tail` counts a publication, and counts it once,** wherever the driver
meets the tail: in its duty cycle, when the publisher closes, or when a recording starts. A
tail that was found damaged stays so for the driver. A publisher that stores a sound value over
it later does not bring the stream back.

**A send endpoint counts what it drops.** `sender.dropped_frames` (id 226) counts what fails a
check and what only a receiver takes. `sender.dropped_unknown` (id 227) counts a status
message, NAK or RTT measurement for a stream that no publication on the endpoint has. The
second has no finding in `cavalry doctor`, because a few follow every close.

## Why version 4 stays

ADR 0195 lets a 0.1.x carry a rule that is refined within what the version's readers accept. A
receiver of 0.1.0 already meets a sender that stops with no end: that is a publisher's host
that went away. No frame is new, and none has a new meaning.

| Publisher's host | Subscriber's host | What happens |
| --- | --- | --- |
| This change | Before it | The image times out, and the subscriber is told as that version tells it |
| Before it | This change | As before: a stream that was cut can look whole |

## Alternatives considered

- **End the stream at the last committed frame that the driver finds.** The driver would scan
  forward from the sender's position and tell that as the end. It lost because a damaged tail
  is the one thing that says how much was claimed. A frame that another thread had claimed and
  not committed hides every frame after it. The stream would be told as whole again, with
  messages missing.
- **A flag in the heartbeat that says the stream was cut.** The subscriber would know at once
  and not after 10 s. It lost because it changes the wire, which takes a version of its own,
  for a fault that a program in order never causes. Nothing here prevents it later.
- **Stop sending at once.** The subscriber would be told in the same way, but messages that
  were committed and could still arrive would be lost for nothing.
- **Count the tail once, and leave the end as it was.** It lost to invariant 1.

## Consequences

- **A subscriber that read every committed message is told `end-not-seen` too,** on both
  hosts. It is true: nobody knows whether there was more. Over `cavalry:ipc` such a
  subscriber was told nothing before, and its image went at once and not after the linger.
- **A replay of such a recording ends as whole at its stop.** It holds what the recorder
  took, and the catalog has no word for a stream that was cut.
- **The report comes late:** 10 s after the sender's last frame, so up to 15 s after the
  damage.
- **A subscription that joins within the linger** can get an image of the stream, which then
  times out.
- **No work is added for a message.** The sender compares its position with the end once in a
  duty cycle, as before. The two counters move only for a datagram that is dropped.
- **Some wrong values still pass.** A tail that was lowered within the last 2 ms to a place
  inside a message, and not to the start of one, looks like a sound one at a close. The stream
  can then still be told as whole without its last messages. A tail that is too high tells no
  untruth: no reader reaches that end.
- **The publisher's program is not told, as before.** An exclusive publication keeps its tail
  itself, so its claims succeed up to the limit that stood at the damage, and are refused as
  `back-pressured` from then on. A shared one reads the tail in the log. With a damaged tail
  it is refused as `admin-action`. With a damaged frame the tail is sound, so its claims
  succeed up to the limit too, and are then refused as `back-pressured`. What such a claim
  commits in the linger is still sent if no open claim and no damaged frame stands before
  it, and what is claimed after the linger reaches nobody. `cavalry doctor` names the damage
  on that host. A refusal that says what happened is left for a change of its own.
  So is one case that such a change has to hold: the driver frees the limit's counter with
  the publication, and a publisher that goes on then reads what stands in that record, its
  next owner's value if there is one. That is an exclusive publisher, and after a damaged
  frame a shared one as well.
- **What stays:** a cluster member's log is published the same way, and its followers take
  such an image as one that timed out. That was not tried with a member.

## Evidence

`crates/cavalry/tests/damaged_tail_udp.rs` starts two drivers, or three for two destinations.
On macOS:

| Case, 4,000 messages committed | Before, at `a415ad4b` | With this change |
| --- | --- | --- |
| Over UDP, read on after 1 s | 2,048 read, no fault, 11 of 11 rounds | 4,000 read, `end-not-seen` |
| Over UDP, read on at once | 4,000 read, no fault, 11 of 11 rounds | 4,000 read, `end-not-seen` |
| Over UDP, read on after the linger | not run | fewer than 4,000 read, `end-not-seen` |
| Over UDP, closed over the damaged tail | not run | 4,000 read, `end-not-seen` |
| Over UDP, recorded, with and without `ssc=true` | not run | 4,000 read, `end-not-seen`, all in the recording |
| Two destinations under `fc=min`, one that reads late | not run | both `end-not-seen` |
| Over UDP, the tail gone back below what was sent | not run | 4,000 read, `end-not-seen` |
| Over UDP, an ordinary close | 4,000 read, no fault, 11 of 11 rounds | the same |
| Over IPC, nothing read | 0 read, `unread` | the same |
| Over IPC, everything read | not run | `end-not-seen`, all in the recording |

With this change `log_buffer.rejected_tail` is 1 in every damaged case. On the subscriber's
host `image.timed_out` is 1 and `image.ended` 0, and `cavalry doctor` names the cause on both
hosts. Of 50 datagrams that are too short, 50 of another version and 50 of another session,
each was counted in its counter and in no other. Before, none was.

Five tests of the conductor hold the rest: a recorder that is held up for 100 s with more than
2 MiB waiting records all of it, a tail that went back is damaged in the duty cycle and at a
close, one that went back unseen is found at the close, a sound close on a term's end keeps
its end where frames of an earlier term still stand behind it, and an ordinary close leaves a
dead publisher's claim the time at which it is unblocked. The test of ADR 0237 for a frame of
an impossible length also holds that no end is stored.

**Not run:** the frame that was claimed and never committed, which the context names, was found
by reading. A frame of an impossible length was not tried over UDP. Nor was a damaged tail of a cluster member's log tried.
