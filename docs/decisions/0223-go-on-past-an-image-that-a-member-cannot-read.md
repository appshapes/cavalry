# 0223. Go on past an image that a member cannot read

- **Status:** Accepted
- **Date:** 2027-01-01
- **Invariants affected:** 3 (bounded everything), 4 (explainable from counters)
- **Supersedes:** none. It adds to ADR 0190 and ADR 0220

## Context

A subscription holds at most 256 images. Another one is the fault `images-full`, once. An
image whose log was removed before the client could open it is the fault `gone`, once. A
cluster member took both as a duty cycle that failed.

`cavalry run` pauses a member for 100 ms after a cycle that fails. In that pause the
member's client goes on taking up images, and the queue for them holds 64. A full queue
closes the client for good. Every cycle then fails, and after 10 s the member is given up.

So a program that reached a member's ingress endpoint could stop the member by adding many
publications. A member that ends at a bound breaks invariant 3.

## Decision

**A member passes both faults over and counts each.** `cluster.images_beyond_bound` counts
the images beyond the 256, and `cluster.images_gone` those that were gone. The duty cycle
does not fail, so there is no pause, and the next poll goes on.

**An image that is passed over counts as work of the duty cycle,** as does one of ADR 0190
or ADR 0220. A poll takes one such image and reads no message. A cycle that said it had done
nothing would let `cavalry run` idle for up to 1 ms before the next image, and a burst comes
faster than that.

The 256 images that were there first are read as before. `cavalry doctor` names each count
above 0. `spec/cluster.md` states the bound and what the publisher beyond it meets.

**What still fails the duty cycle:** an image whose frame fails a check, and a client that
is closed.

**A snapshot's load** goes on past such an image of another replay. When the image was its
own replay's, the load ends with nothing read.

**Why `spec/cluster.md` stays at version 3** (ADR 0195): no message, field, encoding or
layout changes, so members with this change and without it work together. The page states a
bound that a subscription has already, and what a member does at it.

## What the publisher beyond the bound is told

Little. It says that it is connected, because the driver of the member's host holds its
image. Nobody reads it, so its offers are refused as back-pressured once its window is full.
A cluster session's connect times out and tries the next member. The publication is not read
later either, when fewer are there: its publisher closes it and adds it again.

## Alternatives considered

- **Tell the publisher.** The driver would have to take the image back on the word of a
  client that cannot hold it. No command says that, so it is a new version of
  `spec/client-protocol.md`, which no 0.1.x carries (ADR 0195).
- **Raise the bound.** A larger one is reached by the same program a moment later.
- **Keep the fault and take the pause out of `cavalry run`.** The pause is right for a cycle
  that fails, and a program that embeds the module may end at its first fault.
- **Count both in `cluster.messages_rejected`.** Its text sends the operator to the version
  of the cluster protocol, which has nothing to do with it.

## Evidence

Runs of 2027-01-01 on a Mac: three members on real drivers, each driven by the rule of
`cavalry run`, but with a sleep of 200 µs after a cycle that did nothing, and 256
publications to the leader's ingress endpoint. Two runs without the
decision, and five with it, one of them in a run of the whole test suite. The first run
without it looked at the cluster as the member was given up, and found no other leader yet.
Every other run watched for 25 s.

| | Before | With the decision |
| --- | --- | --- |
| The 256 alone | no fault | no fault |
| One more | one failed cycle, and the leader led on | no fault, the same leader, the count 1 |
| 150 more at once | the member's client closed, the member was given up after about 10 s. In the run that watched for 25 s, another member led by then | no fault, the same leader, the count 150 |

With the decision the 256 stayed connected. The first of them had 18,871 to 20,699 messages
of 32 bytes taken in 25 s, in the two runs that show it: it is read on. The publication
that was added last said that it was connected too. Nobody reads it: it had between 961 and
1,024 taken, and then an offer was refused as back-pressured.

**A burst that `cavalry run` would idle in.** Runs of 2027-01-02 on the same Mac, with the
backoff that `cavalry run` idles by, up to 1 ms, and 400 publications beyond the 256. They
were added in 273 to 310 ms, which is 1.3 to 1.5 in a millisecond.

| | Passed over as no work | Passed over as work |
| --- | --- | --- |
| Runs | 2 | 2 |
| The member | its client closed, and it was given up after about 10 s | no fault, the same leader, the count 400 |

**An image that was gone.** A member ran in a process of its own, its driver outside it.
That process was stopped for about 1 s, while a publication came to its consensus endpoint
and went, until the driver had freed the image's position counter. Without the decision the
member's next duty cycles met one fault, `gone`. With it they met none, the count was 1,
and the member ran on. Two runs of each, the first two with a stop of 2.5 s.

The same fault was met by chance, without the decision, in a run of the whole test suite on
that Mac on the same day. Under a load average of about 30, the members of one test stood
still five times, for 1.0 to 2.0 s, and a member's duty cycle then failed with `gone`.

## Consequences

- A publication beyond the 256 costs a member one poll and no failed cycle, and the member
  does not idle after it.
- **A burst can still close the member's client,** and the member is then given up. Its
  queue holds 64 images, and a full one closes the client for good (ADR 0021). So it takes
  more than 64 that wait at once. That needs them to come faster than the member's duty
  cycles pass them over, or a duty cycle that is held up, by a slow sync or a throttled CPU.
  In the runs 150 publications came in 96 to 740 ms. At the fastest, 64 come in about 41 ms,
  and a cycle held up for longer than that fills the queue, below 256 images too. This is by
  reading, and no run shows it. Work item 890 is to mend it.
- **A session can have a publication that a follower never reads,** when the follower was full
  as the session opened. If that follower leads later, the session's messages go there
  unread, and the session timeout closes it after 10 s. The program connects again. This is
  by reading too.
- While 256 publications that nobody closes hold the endpoint, no new client reaches that
  member. Only the operator can end that, and `doctor` says how.
- Two counters, each a compare and a store for a cycle. Nothing for a message.

## References

Work items 887 and 886. ADR 0021, the queue of images and its bound. `spec/cluster.md`,
"Values" and "Counters"; `spec/c-abi.md`, "Constants", the 256 images of a subscription.
