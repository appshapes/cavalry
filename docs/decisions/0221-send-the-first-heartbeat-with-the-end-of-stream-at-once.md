# 0221. Send the first heartbeat with the end of stream at once

- **Status:** Accepted
- **Date:** 2027-01-01
- **Invariants affected:** 1, 4
- **Supersedes:** two sentences of ADR 0220, which "Consequences" names, and nothing else of
  it. It amends `spec/udp.md`, "The sender", step 3, within version 4: no frame changes, and
  no channel key.

## Context

A subscriber over `cavalry:udp` learns that its stream ended from one thing: a heartbeat
with EOS, which the sender sends once the publication is closed and everything was sent.
That heartbeat waited for the heartbeat interval, 100 ms after the last data. The sender
ends a closed publication's linger 5 s after the close, and then sends nothing more.

So a stream whose last data goes out in the last 100 ms of the linger arrives whole and is
never told as ended. Its image times out 10 s later. `image.timed_out` counts it,
`is_end_of_stream` is never true, and the program cannot tell it from a stream that was cut.

A run of 2027-01-01 showed it (work item 886). A publisher with two destinations under
`fc=min` closed 71 ms after one of them went quiet. The other one's last message arrived
4.978 s after the close. It had read all 4,196 messages, and its image timed out.

No loss and no fault of a network is needed for this. It is the sender's own order of
things.

**The cut is another case, and this record does not change it.** The linger can also end while
a part of the stream is still unsent, because a slow subscriber holds the sender back, or under
`fc=min` another destination that went silent. That part is then never sent: the stream is cut.
The subscriber is told by a fault when its image goes (ADR 0220), and not how much is missing.
Work item 886 has both cases.

## Decision

Once a publication is closed and its sender position has reached the end of stream position,
the sender sends a heartbeat with EOS in the same duty cycle, whenever the last data went.
The heartbeats after it follow at the heartbeat interval, as before. When the sender position
goes back for a receiver that returns (ADR 0098) and reaches the end again, the end is told
again at once.

The sender's duty cycle sends data first, then the heartbeat, and looks at the linger last.
So a publication that has sent everything by the end of its linger has always sent at least
one heartbeat with EOS, if a receiver ever answered it.

## Why version 4 stays

ADR 0195 lets a 0.1.x carry a rule that is refined within what the version's readers accept.
A receiver of 0.1.0 that has an image takes a heartbeat with EOS whenever it comes, within
the bounds that hold for every heartbeat. It notes the position as the end, and ends the
image once it has rebuilt up to it. It has no rule on how long after the data the heartbeat
comes. One that comes while it has no image yet it drops, and waits for the next, as before.
The frame, its flags and its position are unchanged.

| Publisher's host | Subscriber's host | What happens |
| --- | --- | --- |
| This change | 0.1.0 | The subscriber sees the end, as with this change on both |
| 0.1.0 | This change | As today: a stream that ends late in the linger can go untold |

## Alternatives considered

- **Leave it, and let the subscriber's fault cover it.** This option lost. A subscriber that
  is told of each image that goes before its end was seen would be told of this one, and
  nothing was missing. The cause is Cavalry's own, so a user could do nothing about it.
- **Keep the linger open until a heartbeat with EOS has gone.** It closes the same case, and
  holds the publication for up to 100 ms longer. This option lost because the heartbeat can
  go at once, for one small datagram.
- **Send several at once, against loss.** This option lost for now. Copies sent together are
  often lost together, and within the linger the heartbeats repeat anyway.
- **Count the linger from the moment when everything was sent.** That changes how long a
  closed publication may live, and has to have a bound of its own. It would be a mend of the
  cut ("Context"), which work item 886 leaves open, and not of this case.

## Consequences

- **Cost:** one datagram of 32 bytes for each destination, once for each closed publication
  and once more each time that its sender goes back for a receiver, and one flag in the
  sender's state. Nothing is added for a message.
- **On a plain endpoint the linger can end sooner,** by one status message interval (200 ms)
  at most, since the receiver's answer to that heartbeat ends it (ADR 0054) and goes with its
  next status message.
- **If the heartbeat overtakes the last data on the network,** the receiver sees a gap. It
  may count one in `receiver.gaps_detected` with no loss, and send a NAK that it did not
  need. The sender answers the NAK while the linger lasts.
- **What stays:** it is one datagram. When it is lost, or the socket has no room for it, and
  the linger is over, nobody repeats it, and the image times out as today. The same holds
  when the publisher's driver dies. So an image that went before its end was seen still does
  not prove that messages are missing.
- **It brings back nothing that was not sent.** A stream that is cut ("Context") stays cut.
- **ADR 0220 is changed in two sentences.** It says that the heartbeat with the end of stream
  goes 100 ms after the last data, and that a stream that closed normally gives its fault
  when the last data was sent in the last 100 ms of the linger. Neither holds from this
  change on. What it says of a lost heartbeat stands.

## Evidence

- **Red first,** on 2027-01-01, on a Mac. Two tests of the sender, with a clock that the
  test sets. In `a_stream_whose_last_data_goes_at_the_end_of_the_linger_is_told_as_ended`
  the last message goes 50 ms before the linger ends. In
  `the_first_heartbeat_with_eos_goes_at_once_and_the_next_after_the_interval` it goes 1 s
  after the close. Against the sender before this change the receiver got no heartbeat with
  EOS in either. With it, it gets one at once, and the next at the interval.
- **Two more tests** hold the close that comes after everything was sent, and the sender
  that goes back for a receiver. A reader found the second case, in which the first form of
  this change still waited for the interval.
- **The receiver's side** is held by tests that were there before: a heartbeat with EOS
  names the end of stream, and the image ends once it is rebuilt up to there.
- **The run in "Context"** was between drivers on one Mac over loopback, in a debug build.
  It was not repeated with this change: whether the last data falls into the last 100 ms is
  chance there, and the tests above set it.

## Revisit when

- A decision changes when a closed publication's linger begins or ends, for example so that a
  stream whose sender is held back is no longer cut ("Context"; work item 886). The order of
  the heartbeat and the end of the linger has to be looked at again then.

## References

- Work item 886.
- ADR 0220, the faults for an image that went; ADR 0195, what 0.1.x promises; ADR 0054, the
  linger of a control channel; ADR 0098, a receiver that returns.
- `spec/udp.md`, "The sender", step 3.
