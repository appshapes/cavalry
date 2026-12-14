# 0190. Make an image the driver refuses a fault on its subscription's poll, and name the event that evicts a client

- **Status:** Accepted
- **Date:** 2026-12-14
- **Invariants affected:** 1, 3, 4, 6
- **Supersedes:** none. Amends `spec/client-protocol.md` and `spec/log-buffer.md`
  within their versions, 11 and 1, and moves `spec/c-abi.md` to version 8.

## Context

The driver makes an image for every pair of a subscription and a publication that
match. No command asks for an image. The image follows the answer to the command
that added the subscription or the publication: `subscription ready`, `publication
ready`, `replay ready`, or for a subscription over UDP its join of an image the
receiver already holds. The driver may be unable to make the image. Its images
registry may hold its capacity, 2,048, or its counters file may have no free record
for the pair's `subscription.position`. It then makes no image. It adds one to
`driver.registry_full` and sends `error`, code 10, under the subscription's
registration id. The subscription and the publication both stand. The driver does
not try the pair again unless one of the two is added again.

Neither page said this. Issue 16 asked which id the `error` names, and whether the
registration stands. The client dropped the `error`. It acted on an `error` only when
the error answered the command its user's thread waited on, or a recording's second
answer. So a subscription that the driver refused an image for was never told, and the
publisher's messages never reached it. That is a message neither delivered nor
reported (invariant 1). Aeron's client does the same: its `DriverEventsAdapter` acts
on `ON_ERROR` only for the active correlation id or an asynchronous command it sent,
and drops the rest.

The order of events made it worse. The `error` carries the subscription's registration
id, which is also the correlation id of its `add subscription`. A refusal read in the
same batch as `subscription ready` found the user's thread still naming that id as
pending. It was queued as a second answer to the add, and the user's thread clears
such answers before its next command.

Issue 16 also found a second gap. `spec/log-buffer.md` said that a client whose
subscriber position is outside its bound "is evicted", and named no event. The driver
removes the client as `client close` would, and then sends `client timeout`. The same
sentence said that a tail outside its bound evicts the client. It does not: the driver
closes that publication at its consumer position.

The driver sends every `error` through one function, `send_error` in
`crates/cavalry-driver/src/conductor.rs`. The conductor calls it in 77 places. Two of
those are in `registry_full` and `counters_full`, which the conductor calls in 14 and 9
more. Of all these, five send an `error` that answers no command, and each names a
subscription's registration id:

| Function | Cause | Who is told, and how, before this ADR |
| --- | --- | --- |
| `add_image` | the images registry holds 2,048 | the subscription's client, by an `error` it dropped |
| `add_image` | the counters file has no record for the image's position | the same |
| `join_udp_image` | the images registry holds 2,048 | the same |
| `join_udp_image` | the counters file has no record for the position | the same |
| `on_setup` | the counters file has no record for one subscriber's position, while the image is made for the others | the same |

Every other `error` answers a command:
- The handler's own answer carries the command's correlation id.
- A deferred answer goes to a command the client still waits on: a sync, a check, a
  repair, a start, an add that timed out or waits behind another, and a replay that
  fails before `replay ready`, under its start's correlation id.
- An armed recording's second answer carries the arming command's correlation id,
  which the client waits on.

None of them names anything but a subscription and loses a message unreported. A
full images registry at a UDP setup frame sends no `error`. The receiver refuses the
image, the sender's next setup frame asks again, and a publisher with no receiver is
not connected.

## Decision

An `error` whose offending correlation id is the registration id of a subscription of
the client's own is a refusal of one of that subscription's images, whatever its code,
when the client reads it after that subscription's `subscription ready`. The driver
sends the answer to an `add subscription` before any image, so the order tells a
refusal from the answer. The client checks for a refusal before it checks for the
pending answer. A subscription added at a full registry is refused right after its
`subscription ready`, perhaps in the same batch of events, before the client's
conductor has taken the subscription from the user's thread. So the conductor takes
every subscription the user's thread has queued before it marks one as answered, and
no refusal finds its subscription missing. The subscription's next poll reports the refusal as
`Fault::ImageRefused { error_code, count }`, named `image-refused`: the number of
images refused since the poll before it, and the latest code. The subscription and the
client go on.

The refusal reaches the subscription through a slot of one, a 64-bit word per
subscription. The conductor adds one to its count and stores the code. The poll takes
the whole word, so refusals that arrive between two polls merge into one fault. The
slot is never full. Its count stops at 2³² − 1, which is more images than the driver
holds. A subscription whose handle is gone, which nothing polls, has its refusals
dropped.

In the C ABI the fault is code 123, `CAVALRY_ERR_FAULT_IMAGE_REFUSED`, beside 120 to
122, with nothing moved. `cavalry_fault_t` gives it a `session_id` of 0 and a
`position` of `CAVALRY_NULL_POSITION`. The message gives the count, the latest code,
what to do next, and the docs anchor. The page moves to version 8.

A committed log holds a refusal that it meets before its replay's image joins. The
refused image may be the replay's own, or another session's on the stream, and the
refusal does not say which. When the image joins, the refusal was another session's,
and the log drops it. When the image has still not joined at the replay's end, or
5 s after the open, whichever comes first, the refusal is the log's own fault. One
poll returns it, and `faulted` keeps it. That poll is one that has applied every
event of the driver's, so an image that was queued has joined first; the replay's end
alone does not end the log, so `is_ended` is never true while a refusal waits to be
reported. A log that has ended, on its own fault, on the refusal or at its replay's
end, holds no later refusal and takes no later fault of its own, so it reports one
fault at most and its later polls return 0. Nor does a log that has ended before its
image joined ever join it. The 5 s limit below ends a log whose replay plays on, so
its image can still arrive after the end. Read then, it would deliver entries after
the poll that returned the fault. Refused then, because the subscription holds its
256 images, the image's log cannot be read, or the image has gone before the client's
conductor read its announcement, it would be a second fault.

The 5 s is the driver's replay connect timeout. A replay whose image was refused for
the log's subscription usually has no subscriber, and the driver ends it after that
time. But another subscription on the log's stream on the same driver, such as a
second service's on stream 104, may hold an image of the replay. The replay then has
a subscriber, follows the member's live recording, and never ends. The limit on the
hold ends the log in that case too. Either way such a log ends at the replay's end or
5 s after it was opened, whichever comes first. A service, or a consensus module,
then opens the log again
where it stopped, as it does after any fault, and so at the driver's pace. Before
this decision, the same log ended at the same moment with no fault, or, when another
reader kept its replay playing, never ended. A log that ended at the refusal would
instead be opened again in every duty cycle, each time with a new subscription and a
new replay, on a driver that has no room.

The consensus module of `cavalry-raft` passes a refusal over and does not stop its
member. A refused image there is a cluster session that never connects, or a peer the
member does not hear. Each looks like a partition, and the protocol's own timeouts
report it. The two loads of a snapshot pass a refusal over too: a member's in
`cavalry-raft` and a service's in `cavalry-client`. The refusal may be another
replay's on the stream. When the load's own replay image was refused, the load ends
with nothing read, as it did before this decision: at the replay's end, if the driver
ends the replay first for want of a subscriber, or else by its own timer, which stops
the replay, a member's 5 s from its start and a service's after 5 s with no message.
The driver may not end that replay itself, since another subscription on the stream
can hold an image of it.

Both pages now state eviction as the driver does it. A subscriber position outside its
bound adds one to `log_buffer.rejected_position`. The driver then removes the client
as `client close` would, and sends `client timeout` with the client's id. Eviction has
no event of its own. A tail outside its bound adds one to `log_buffer.rejected_tail`,
and the driver closes the publication at its consumer position.

## Alternatives considered

- **The subscription's image queue**, of 64 events, which carries `available image`
  and `unavailable image`. A queue that is full closes the client with `overrun`. So a
  driver short of room would close the clients that subscribe on it, which invariant 3
  forbids: the driver degrades, and does not take its clients down. What closes a
  client at that queue is issue 274's question, and this decision does not change it.
- **A fault for each refused image.** The `error` names no session, so a second
  fault would say nothing that the first did not. The count says how many.
- **An event of its own for the refusal, with the session id.** That is a wire change
  and a new client protocol version, for a fact the subscriber cannot act on more
  precisely: it removes the subscription and adds it again in either case. The
  `error` the driver sends today carries everything the fault needs.
- **Let the client report the `error` only through a log line or a counter.** A
  counter is the driver's already, `driver.registry_full`. The subscriber, who loses
  the messages, reads its poll, not the counters file.
- **The name `Fault::Refused`.** `Fault::Closed`'s message begins "poll refused", so
  `refused` alone reads as two things. The longer name says what was refused, beside
  `Image` and `ImagesFull`. The C ABI freezes the name at the release (work item 490).
- **End a committed log at a refusal that comes before its image joins.** This was
  the first form of this decision, and the review before its merge found two faults.
  The log ended at its next poll, and its callers open it again at once. So on a full
  driver they would add a subscription and start a replay in every duty cycle, where
  the driver's connect timeout had paced them at 5 s (invariant 3). And the poll
  reports a refusal before it applies the queued image events, so a refusal of
  another session's image could end a log whose own image was already queued.
- **End the hold only at the replay's end, and state the case where it never ends.**
  This was the form the third review read, and found wanting. A replay that another
  reader's subscription holds an image of plays on, so the log would hold the refusal
  and never end: the silence that issue 16 is about, for the committed log. The limit
  costs one read of the monotonic clock per poll, and only while the log holds a
  refusal and its image has not joined, when no entry can be delivered.
- **Stop the consensus module's member on a refusal**, as it stops on any other fault.
  A cluster client that connected to a leader whose driver was full would then stop
  the leader.

## Evidence

`cavalry-client`'s test `an_image_past_the_images_registry_is_a_fault_on_its_subscription`
(`tests/image_refused.rs`) runs against a driver of its own. It fills the images
registry to 2,048 on one stream: 4 exclusive publications times 512 subscriptions.
511 of the subscriptions are a filler's. The filler is a second client that writes
`add subscription` to the command ring and maps no image. The test's client holds the
4 publications and the 512th subscription. The test takes 0.25 s on a laptop.
- A fifth publication is added, and each of its 512 images is refused:
  `driver.registry_full` reads 512. The next poll of the test's subscription returns
  `ImageRefused` with a count of 1 and code 10. The subscription still holds its 4
  images, and a message on the first publication then reaches it.
- A second subscription of the test's client, added at the full registry, is refused
  an image of each of the 5 publications right after its `subscription ready`:
  `driver.registry_full` reads 517. Its polls report all 5 refusals, and it holds no
  image. Three more polls return 0, and the client is still open.
- The fifth publication's offer returns `not connected`. None of its images was made,
  so it has no subscriber.

Three stand-ins were each run once and then removed:
- The client's check for a refusal moved after its check for the pending answer.
  The second subscription then reported 0 of its 5 refusals in 20 s: each was taken as
  a second answer to its add.
- The refusal dropped where the conductor reads it, as before this decision. The
  first subscription's refusal was then never reported.
- No admission of the queued subscriptions before the answer marks one. The test above
  still passed, since the conductor also admits them on every cycle. The unit test
  `a_queued_registration_is_admitted_before_its_answer_marks_it` failed, and it holds
  that order.

The unit test `an_error_after_its_subscriptions_answer_refuses_an_image_even_while_the_add_is_pending`
holds the order of events: an `error` before the subscription's `subscription ready`
answers the add, and after it is a refusal, while the add is still pending.

The first form of the test filled the registry through the test's own client, which
maps every image of its own: 2,048 mappings of logs of 192 MiB. It took 30 s to 106 s
on a laptop:
14 s to add the subscriptions and 16 s for the client's close. The same cost falls on
each language's client, which runs the same Rust client through the C ABI. So the test
at capacity through the C ABI runs once, in `cavalry-ffi`'s `tests/image_refused.rs`,
with the same filler, in 0.24 s. `cavalry_subscription_poll` returns −1 with
`cavalry_errcode` 123, and `cavalry_subscription_fault` gives 123, session 0 and
`CAVALRY_NULL_POSITION`. With the fault mapped to 121 instead, the test failed. Each of
the five clients' conformance runners checks that its package's four fault codes are
those of `spec/vectors/c-abi.json`. No client branches on a fault's code: each passes
the ABI's code through, so the constant is its whole mapping.

Two of `cavalry-client`'s tests, in the same file, hold the committed log's rule. In
each, a client plays the member: a recording of three entries that stays live, the two
counters a service finds a member by, and the member's file.

`a_committed_log_whose_replays_image_is_refused_ends_on_it_when_the_replay_ends` takes
about 6.5 s. The registry is filled with 683 subscriptions of a filler times 3
publications, one pair past 2,048. The service then opens two logs. Each log's
subscription is refused its own replay's image and the other's, a count of 2.
- Log A is polled throughout. For 4 s every poll returns 0, and the log is not ended.
  Then one poll returns `ImageRefused` with a count of 2 and code 10, at least 5 s
  after the open, and `faulted` keeps it.
- Log B is not polled until the driver has counted both replays' ends in
  `replay.not_connected`, so its refusals and its replay's end both arrive first. Its
  first poll returns 0, and the log is not ended and has no fault. Its second poll
  returns the refusal. B was opened more than 5 s before it, so the hold's limit and
  the replay's end both end it there; the unit tests below hold the replay's end
  alone.
- A publication then added on the stream is refused for both subscriptions. Over
  100 ms of polls neither log reports it, and each keeps its first fault.

`a_committed_log_whose_replay_another_reader_keeps_playing_ends_on_its_refusal_after_5_s`
takes about 6.3 s. The registry is left three images short of full: three subscriptions
on a stream of their own take an image each, the filler's 682 subscriptions times 3
publications fill the rest, one pair past it, and the three subscriptions are closed.
Log B, the other reader, opens and reads the three entries: its image takes the first
of the three free images. Log A then opens. Its subscription takes an image of B's
replay. Its replay's images are made in the driver's order of subscriptions: B's
subscription takes the last free image, and A's is refused. A's replay so has a
subscriber, B's, and plays on. Log A's polls return 0 until one returns `ImageRefused`
with a count of 1, at least 5 s after the open. `replay.not_connected` has not moved,
so the driver did not end A's replay: the limit on the hold ended the log. Log B reads
on, with no fault.

Six unit tests in `committed_log.rs` drive the rule's one place, `Ending`, step by
step: a hold that ends at the limit or at the replay's end and reports once, an end
with no refusal that holds none after it, an own fault that drops a refusal held
before it and reports no second, a join that drops every refusal held, a log ended
before its image joined that does not join it when it arrives, ended at the hold's
limit, on its own fault, or at the replay's end, and a log that has ended that
reports no fault of its own after its end and keeps none, for each of the three
faults an image can have as it is announced, ended at the hold's limit or at the
replay's end. A closure stands for the clock and fails a test that reads it with no
refusal held.

Ten stand-ins were each run once and then removed:
- No limit on the hold. The second test failed: log A never ended. A unit test failed
  too.
- An own fault that keeps a refusal held before it. A unit test failed: the refusal
  was reported after the own fault.
- A refusal held after the log's end. The first test failed: log A reported again.
  A unit test failed too.
- The clock read with no refusal held. A unit test failed.
- The replay's end alone ending a log whose image never joined. The first test
  failed: log B ended before a poll reported its refusal.
- The refusal taken as the log's own at once, before its image joined. Both tests
  failed; the first at "log A reported the refusal before its replay ended".
- No report at the end. Both tests failed; the first at "log A ended with no fault".
- A join with no guard for a log that has ended. A unit test failed: "a log ended at
  the hold's limit joined its image".
- An own fault reported after the log's end. Two unit tests failed: "a log ended at
  the hold's limit reported a second fault", and a second own fault reported after
  the first.
- An own fault after the log's end not reported, but kept in `faulted`. A unit test
  failed: "a log ended with no fault kept one after its end".

`cavalry-raft`'s unit test `a_refused_image_is_passed_over_and_every_other_fault_is_not`
holds the function every one of the module's polls goes through, `passed_over`. It
does not show that each poll uses the function: a search of `crates/cavalry-raft/src/`
for its polls does. Each of the module's eight polls, and the snapshot load's,
answers through it.

## Consequences

A subscriber learns of every image the driver could not make for it, at its next poll,
and its other images go on. A program that matched the three faults by name must
handle a fourth. The C ABI's generated clients gain code 123 when they are generated
again from version 8's header, and refuse a version 7 library when they load.

The client holds one more word per subscription, and its poll makes one more load,
which is the cost of the rule.

A committed log can name the wrong cause in one case. A refusal of another session's
image is held, and the log's own image then comes and goes before any poll, which
takes more than 5 s without one. The log then reports `ImageRefused`, where
`withdrawn_at` would have been the cause. Either way the log reports that it ended
short. And a log whose own image the driver announces more than 5 s after the open,
behind a driver or a client conductor held that long, ends on a held refusal of
another session's image, where its image would have joined. The image may then be
announced to the ended log's subscription, but the log never reads it, reports no
fault of it, and its later polls return 0. The caller opens the log again where it stopped, and nothing is delivered twice or
left out. A member's
snapshot load, which passes a refusal over, still passes a valid snapshot over when
its own replay's image is refused, as it did before this decision.

A cluster session's connect now fails with the fault when the driver refuses the image
of a member's answer on its response channel. Before, it waited until its timeout. A
session's poll returns such a refusal once, and the session goes on.

A refusal names no session. If a subscriber must know which publisher it cannot read,
the driver's `error` needs the session id, a new client protocol version, and a
revision of this decision. The consensus module's choice is for 0.1.0. A member that
must report a refused peer would need a counter of its own, and that is a new decision.

## References

- Issue 16, raised on pull request 15, and the ruling to fix it now, as one decision in
  one pull request.
- Issue 274, the image queue at 64.
- `spec/client-protocol.md`, "Events", "An image the driver could not make", "Error
  codes" and "Sizes"; `spec/log-buffer.md`, "The driver"; `spec/c-abi.md`, "Error
  codes" and "Versions and what a reader rejects".
- ADR 0010, a reader bounds what its peer writes; ADR 0078, an image that is gone;
  ADR 0080, a committed log's lasting fault; ADR 0179, a subscription's removal.
- Aeron's `DriverEventsAdapter`, `ON_ERROR`:
  `aeron-client/src/main/java/io/aeron/DriverEventsAdapter.java`.
