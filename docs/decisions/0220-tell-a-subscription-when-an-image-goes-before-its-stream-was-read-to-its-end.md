# 0220. Tell a subscription when an image goes before its stream was read to its end

- **Status:** Accepted
- **Date:** 2027-01-01
- **Invariants affected:** 1, 2, 3, 6
- **Supersedes:** one row of ADR 0195's table, which froze the C ABI for 0.1.0 at
  version 8: it is 9. The rest of ADR 0195 stands. Amends `spec/log-buffer.md`,
  `spec/client-protocol.md`, `spec/udp.md` and `spec/cluster.md` within their versions,
  1, 11, 4 and 3, and moves `spec/c-abi.md` to version 9. It is the ADR that ADR 0195
  asks for when a page's text changes within its version: "Why four pages keep their
  versions", below, says why they stay.

## Context

A subscription loses an image when the driver sends `unavailable image`. The client's
next poll takes the image out before it reads, and returns no fault. So the program
sees the same thing whether the stream was read to its end or not. Invariant 1 says
that a message is delivered once, or its absence is reported to the subscriber. Here it
is not reported. Work item 886 has the finding.

The driver withdraws an image in these cases:

| The image went because | The end of stream position in its log | What the reader can lack |
| --- | --- | --- |
| every subscriber of the stream read to the end | stored | nothing |
| over `cavalry:ipc`, 5 s passed since the publication closed (the publication linger) | stored at the close | what it had not read, at most a window |
| over `cavalry:udp`, the whole stream arrived and then no datagram for 10 s (the image liveness timeout) | stored | what it had not read |
| over `cavalry:udp`, nothing arrived for 10 s and the end had not been reached | not stored | what it had not read, and what never arrived |

The last row has several causes: the publisher's driver or host stopped, the network
was cut for 10 s, the publisher removed this host from its destinations, or the linger
ended with a tail that was never sent. A slow subscriber holds the sender back so, and
under `fc=min` another destination that went silent does too. The linger can also end
after the whole stream was sent and before the heartbeat that says so, which goes 100 ms
after the last data.

A publisher's process that dies is not in the last row. Its driver times the client
out, closes its publications and ends their streams.

The client can tell the rows apart with no new event. It maps the log until it retires
the image. The driver removes a log by unlinking its file, which leaves the mapping as
it was. It stores the end of stream position before it sends the event.

## Decision

An image that goes before its stream is known to be read to its end is a fault that a
poll of the subscription returns: the poll that applies its going, or a later one when
older faults wait ("One poll applies every event, and returns one fault", below). When a
poll applies `unavailable image`, and before it retires the image, it passes any padding
at the reader's position and then decides:

1. **Unread.** A message stands at the reader's position, or the position is below the
   stored end. The fault is `Fault::Image` with the reason `Fault::UNREAD`, `unread`.
2. **End not seen.** No message stands there, and no end is stored. The fault is
   `Fault::Image` with the reason `Fault::END_NOT_SEEN`, `end-not-seen`.
3. **Whole.** Otherwise the poll returns no fault, as today.

So an image that goes with no fault had its stream read to its end, and a program knows
that it got no fault for an image once a poll returns none. The image is retired in
every case, one fault is returned for each image, and the subscription, its
other images and its client go on. The fault's position is where the reader stood: the
position from which a replay gives the rest, where somebody recorded the stream.

A message that stands unread in an image with no stored end is case 1. So `unread` does
not say that the end was seen, and its text says that nothing sent later is delivered
either.

**A message behind a gap is not looked for.** Over `cavalry:udp` a datagram can be lost,
the next one arrive, and the publisher's host go before it sends the first again. The
reader stands at the gap, no end is stored, and the fault is `end-not-seen`, though a
message stands behind the gap. It is not delivered, because a stream is ordered. So no
text says that everything that arrived was read.

**Why the first test looks for a message and does not compare positions alone.** When
the driver finds a publication's tail damaged, it stores the slowest subscriber's
position as the end (`spec/log-buffer.md`, "The driver", "Checks"). By the positions
alone that subscriber would be told that it read everything.

### The words

The message carries the whole meaning, for whoever reads a log. It never says "cut" or
"lost" where the client cannot know it:

- `unread`: "the image of session S went with messages unread from position P on; neither
  they nor any sent later are delivered".
- `end-not-seen`: "the image of session S went before its end of stream was seen; all was
  read up to position P, and the publisher may have sent more; what came behind a gap is
  not delivered".

`Fault::reason()` gives the name that the text begins with, `image-unread` or
`image-end-not-seen`.

Each then says that the subscription and the client go on, what to do, and the docs
anchor. Each fits the 511 bytes that the C ABI's buffer holds.

The message does not give the number of bytes unread. `Fault::Image` has no field for
it, and `cavalry_fault_t` has none. The position is what a program needs to go on from.

### One poll applies every event, and returns one fault

The client's conductor hands a subscription its images through a queue of 64 events, and
a full queue closes the client with `overrun`. A poll that stopped at each image that
went would take one event from it, and a host that stops with many publications on one
stream could then close the client that is to be told. So a poll applies every event
that waits, keeps the faults in a list, and returns the oldest. The next polls return
the others before they read. A refused image (ADR 0190) comes first and alone: the poll
that returns it applies no event, and the next one does.

**An image is out of the subscription before its fault may have been returned.** The poll
that applies the events takes out every image that went, and returns one fault. A program
that passes one fault over and then finds another image gone must not conclude that it was
read whole. Only a poll that returns no fault says that no fault waits.

The list is made with room for 256 when the subscription is made, the images that a
subscription holds, so that a poll allocates nothing.

**A poll that returns a fault hands no message to the handler,** so no count is lost with
the error. While faults wait, no poll reads the subscription's other images: for 256
polls at most. No message of theirs is passed over, and the first poll after the last
fault reads on from where the reader stood.

**A fault in the list holds the session, the position and the reason, and no text.** The
reason is a constant of the library. The text is made when a program asks for it: in
Rust when the fault is displayed, and across the C ABI by the poll that returns the
fault, into the thread's buffer of 512 bytes. Neither is on the path of a message that
is delivered.

**When the list is full, the poll leaves the next event in the queue.** More than 256
faults can wait: each poll returns one, and new images can join and go meanwhile. The
queue then fills as it does for a subscriber that does not poll, and at 64 more events
the client closes with `overrun`, which is an error the program gets. Once a client has
closed, every poll says so, and the faults that still waited are not returned. The close
is the report, and the pages say that.

### The C ABI moves to version 9, with a code for each kind

| Code | Name | Session and position |
| --- | --- | --- |
| 124 | `CAVALRY_ERR_FAULT_IMAGE_UNREAD` | the image's, and where the reader stood |
| 125 | `CAVALRY_ERR_FAULT_IMAGE_END_NOT_SEEN` | the same |

Code 120 keeps its two cases, a check that failed and an image that was gone. Every
other declaration of version 8 is unchanged.

A program has to tell a publisher's host that went away, which is routine, from a log
that is damaged. With 120 for both it could tell them by the message's text alone. The
five clients return −1 from `poll` and give the code, the session and the position in
`fault()`. The Go, JVM and .NET clients can also give the message, and the Python and
Node clients have no call for it. So a code is what a program in any language can act on.

Before the tag of 0.1.0 nobody has a version 8 library, so the move breaks nobody.
Afterwards it would be 0.2.0.

### Why four pages keep their versions

ADR 0195, "What frozen means in a beta", lets a page's text change within its version by
an ADR that says why the version stays, and ADR 0204 did so before the tag as well.
`spec/log-buffer.md`, `spec/client-protocol.md`, `spec/udp.md` and `spec/cluster.md`
keep 1, 11, 4 and 3, because what changes is what a client does with an `unavailable
image` that it already reads.

The client reads only what the pages already have the driver write. The driver stores
the end of stream position at a close, before it sends the event (`spec/log-buffer.md`,
"The driver", "Closing"), and the receiver stores it when the stream ends
(`spec/log-buffer.md`, "The receiver"). The client keeps its mapping of the log until it
retires the image, as it does today. No command, event, field, layout, encoding or check
changes between a driver and a client, and no message between a cluster's members and its
clients does. So a driver and a client at these versions work with each other as before,
whichever of them has this change. Each reader inside a member acts at either reason as
it did when it was told nothing ("The readers inside Cavalry", below).

The bound of 256 faults is the client's own. The queue of 64 image events, which closes a
client whose subscription is not polled, is as the client protocol already had it
(`spec/client-protocol.md`, "The records a client writes").

What a program sees change is what a poll returns: in Rust, `Fault::Image` with two new
reasons, and across the C ABI, two new codes. A declaration of the C ABI is a new version
of its page, so `spec/c-abi.md` moves to 9, and the four pages do not.

**Where the version or the codes are written by hand:** `crates/cavalry-ffi/src/codes.rs`
and `src/error.rs`; `spec/c-abi.md` (its title, the release's version, the codes, the
constant and the history of versions) and `spec/vectors/c-abi.py`; `spec/README.md`, the
table of pages; `crates/cavalry-ffi/README.md`, three lines, one of them a refusal's
text; and the list of fault codes in each of the five conformance runners. The header,
`c-abi.json` and the five clients are generated.

### The readers inside Cavalry

Each was written when a poll said nothing of an image that went. Each is made ready in a
commit before the poll begins to return the two kinds.

| Reader | `unread` | `end-not-seen` |
| --- | --- | --- |
| a consensus module's polls: the consensus stream, the leader's log, the catch-up's replay, the cluster clients' messages, the service's acks | passed over. Each loss shows already: by the election's timeouts, by `cluster.log_images_lost`, or as an offer that is not committed | the same. Without this, each image that went would fail one duty cycle of the member. Under `cavalry run` that costs a line on stderr and a pause of 100 ms. A program that runs a member itself and ends at its first error ends there. No run shows what a burst of them costs |
| a member's and a service's snapshot load | passed over for another session's replay; for its own, the load ends with nothing read, as today | the same |
| `CommittedLog` | not a fault: `withdrawn_at` tells it, with the position, as today. Entries past the commit position are left unread on purpose, so this is an ordinary end | the same |
| `ClusterSession`, its connect | passed over: the connect timeout tries the next member | the same |
| `ClusterSession`, its poll | the program gets the fault, and the session stays open: replies were there and were not handed over | passed over, as today. The session learns of its leader's loss by the image going, and a message of an earlier term with no answer will have none (ADR 0121) |
| `cavalry replay` | its own summary tells it, with the positions not printed | the same |
| the bench's echo across two hosts | of the stream it echoes, the run ends; of the other image, passed over | of the stream it echoes, its own error with the two counters, as today; of the other image, passed over |
| `replay-check`, the bench's other rows, the conformance runners | the fault ends the run: a lost message there is a failure | the same |

The driver's recorder polls no subscription. It reads the log itself, and the log stays
until the recording has stopped.

`CommittedLog` keeps what it reports today. A program that uses a `ClusterSession` can
meet `unread` from its poll.

**One case stays silent, and is open.** A network gap of more than 10 s takes the
leader's image, and the same leader's image comes back in the same term. By reading,
the replies sent in the gap are lost, and the session goes on. To tell it, the session
would keep the fault until a new leader's event or the image's return. That is new logic
in a fail-over, and it is not taken with this change. It breaks no promise:
`spec/cluster.md`, "Replies", says that replies are lost at a change of leader, and that
a client that needs an answer waits no longer than it chooses and sends again. This is
one more way of losing a reply, which that page does not name yet. It is work item 888.

### What this does not do

- **The publisher is not told.** `close` still returns `Ok` when a tail is dropped.
- **No counter moves, and `doctor` has no finding for it.** Invariant 4 asks for both.
  They are the second part of work item 886. They change no program's behaviour, so a
  0.1.x may add them (ADR 0195).
- **Nothing is delivered that was not delivered before.** See the third alternative.

## Alternatives considered

- **`unread` alone.** It is almost never false, and it covers `cavalry:ipc` and a stream
  that arrived whole. It lost because it leaves silent the case the finding began with,
  a tail that was never sent. Silence would then still mean two things, and no page
  could say "an image that goes without a fault was read whole".
- **A variant of `Fault` for each kind.** The compiler would then name every place that
  does not handle it. It lost because `Fault::Image` already has the fields, and
  `Fault::GONE` is the precedent for a reason of its own. The C ABI's codes are mapped
  from the reason, and a test holds that each reason has its code.
- **Version 8 of the C ABI, with code 120 for both kinds.** The message would be the only
  difference between four cases. It fits a 0.1.x, where no declaration may be added. It
  lost because this lands before the tag, when a code costs two lines in each client.
- **Version 8, with a fixed word at the head of the message** that the page promises. It
  adds no declaration either. It lost because a program would take a text apart where it
  can compare a code, and because the Python and Node clients do not hand on the message.
- **Read a withdrawn image on to its end, and retire it then.** The log is still mapped,
  so this would deliver what `unread` reports, which is better for the reader. It lost
  for now because an image would stay after the driver withdrew it. The cluster and the
  committed log act on an image going. A committed log's read is bounded by the commit
  position, so its image could stay for as long as that stands. And the image counts
  against the subscription's 256. It does nothing for a tail that never arrived, so this
  decision is needed with it too, and it can follow alone.
- **Report every image that goes, a whole one too.** It lost because the silence of a
  whole stream now says the same, and a fault for a stream that ended well would end
  every `poll(..)?`.
- **A method that a program asks, such as `Image::is_end_of_stream`.** It exists, and it
  is the fault in question: the image can go before the program asks.

## Evidence

**The loss, before this decision.** Work item 886's test `closed_tail.rs` ran on
2027-01-01 on one Mac, over loopback, in a debug build, with the driver's sender and
receiver of 0.1.0's last tree. The publisher offers its messages of 1 KiB and closes.

| Case | Read |
| --- | --- |
| one endpoint, a reader that keeps up (control) | 4,096 of 4,096 |
| one endpoint, a reader of one message each 5 ms | 956 of 4,096 |
| `fc=min`, two destinations, both read (control) | 4,196 of 4,196 |
| the other destination stops reading, and lives or stops 0.5 s after the close | 224 of 4,196 |
| the other destination's driver stops before the close, five rounds | 679, 715, 4,196, 663, 555 |

In every cut the program saw each message up to it, then polls of 0 with no fault. The
image went about 15 s after the close, and `is_end_of_stream` was never true. The one
round that was whole looked the same to the program: its last message came 4.978 s
after the close, so the linger ended before the heartbeat with the end of stream.

The same day `closed_tail_pause.rs` published 110 messages, and its reader read 10,
paused until after the close, and went on.

| Case | Read | The first poll after the pause |
| --- | --- | --- |
| `cavalry:ipc`, 3 s (control) | 110 of 110 | 64 messages |
| `cavalry:ipc`, 7 s | 10 of 110 | 0, and the image gone |
| `cavalry:udp`, 3 s (control) | 110 of 110 | 64 messages |
| `cavalry:udp`, 13 s | 10 of 110 | 0, and the image gone |

Over `cavalry:udp` all 110 had arrived in both cases, and the driver's static counters
moved alike in both. So nothing that an operator reads told the two apart.

**This change, in debug builds on the same Mac.** Each test named as red ran first with
the client's poll as it was, and failed for want of a fault.

| What | Test | Before | With the change |
| --- | --- | --- | --- |
| `cavalry:ipc`, held past the linger: one `unread`, its position, the other image read on | `image_went.rs` | red | green |
| each of the four kinds of poll returns it, a poll with a limit of 0 among them | `image_went.rs` | red | green |
| `cavalry:udp`, arrived whole and not read: `unread` | `image_went.rs` | red | green |
| `cavalry:udp`, the publisher's driver stops: `end-not-seen`; a close: nothing | `image_went.rs` | red | green |
| a stream read to its end, an empty one, and one that ends in unread padding: nothing | `image_went.rs` | green | green |
| 275 faults against a list of 256, in bursts of 51: each once and in order, nothing handed over, no allocation, the client open | `image_went_bursts.rs` | red | green |
| the code, the session, the position and the message through the C ABI | `cavalry-ffi`, `abi.rs` | red | green |

**The readers inside Cavalry, on drivers.** "Before" is the changed poll with the readers
as they were.

| What | Test | Before | With the change |
| --- | --- | --- | --- |
| a leader's driver stops: no fault of its followers, nor of a client's session | `images_that_go.rs` | red | green |
| a cluster client's driver stops: no fault of a member | `images_that_go.rs` | red | green |
| a service held below the end of a stopped recording opens it again | `committed_log.rs` | red | green |
| a reply unread when its publication went: `unread`, and the session goes on | `cluster_session.rs` | green | green |
| `cavalry replay` held past the linger: its own summary | `cli.rs` | not run | green |

**Not shown by a run:** a snapshot's load beside another replay that goes unread; an image
that had already failed a check before it went; and what the bench's echo does when the
other host stops. The three are by reading.

**Green with the change as well:** every allocation test of the client (8 programs), of the
C ABI (1) and of `cavalry-raft` (3), each holding its path to 0; `just conformance`, with
the runners of the five clients; `just replay-check`; and `just bench`, which counted 0
allocations in 10,200,000 messages. The bench ran on a Mac that was not idle, so its
latencies say nothing here, and no claim is made of them.

## Consequences

A subscriber learns of every image that went before it is known to be whole, by a fault
that one of its polls returns, the oldest first. A poll that returns no fault says that
none waits, so "no fault" becomes a statement that a page can make.

**A program that did nothing wrong meets `end-not-seen`.** It comes once for each image
whenever a publisher's driver or host stops, the network between the two is cut for 10 s,
or the publisher removes this host from its destinations, also when every message was
read. The client cannot know that there was no more.

A stream that closes normally gives one when every heartbeat with the end of stream was
lost. It also gives one when its last data was sent in the last 100 ms of the linger, for
as long as the sender waits for its next heartbeat's turn to say that the stream ended. A
sender that says it at once ends this second case. That changes what a driver sends, and
is a decision of its own.

**A loop that ends on any fault now ends there.** With `poll(..)?` a program goes on
today when a publisher's host is lost, and waits for it to come back. With this it
stops, unless it takes `Fault::Image` as a report and polls on. This is why the decision
belongs before 0.1.0: afterwards it would reach every `cavalry = "0.1"` by an update.

**A program that stops its own replay early meets `unread`.** When it stops a replay that
it has not read to its end and keeps the subscription, the fault comes about 5 s later.

**A loop that does not look at the result sees nothing.** The five clients return −1 and
raise nothing, so a program in them has to read the result to be told.

The pages that show a poll, and what changes in each:

| Page | Its loop | Change |
| --- | --- | --- |
| `docs/how-to/publish-between-two-hosts.md`, step 3 | Rust, `poll(..)?`, across two hosts | takes `Fault::Image` as a report and goes on; step 4 says what the subscriber sees at a close |
| `docs/how-to/replay-a-recording.md`, the note on a poll with a limit of 0 | Rust, `poll(..)?` | says that this poll too returns the fault of an image that went |
| `README.md` and the READMEs of the Python, Node, Go, JVM and .NET clients, the first example | the result is not looked at | the code stays: the publisher is open in the same process, so no image goes. Each README says that −1 is a report and where to read it |
| `crates/cavalry-client/README.md`, its example | Rust, `poll(..)?`, one process | none |
| `crates/cavalry-ffi/README.md`, its example | the result is asserted | none in the code; its line on what a subscriber is told becomes true |
| the services' loops: `take-a-services-snapshot.md`, `schedule-a-services-timer.md`, `read-the-committed-log.md`, and the service example of each client's README | the result is looked at | none: a service's own image going is no fault |
| the example programs `quickstart.rs`, `replay-check.rs` and `soak.rs`, and each client's example | one process or one host | none expected; each is run |

**One false `unread` remains.** A publisher that died between a claim and its commit
leaves a hole below the end. A reader at the hole is told `unread`, and there may be no
message in it. Messages behind the hole are not delivered either, so the report errs to
the safe side.

A delivered message costs nothing more. The work is done once for each image, when it
goes: at most the padding of the log's three terms is passed, with no allocation, lock
or system call.

We would revisit this when a withdrawn image is read on to its end.

## References

- Work item 886: the finding, its tests, and the sizing of this decision.
- `spec/log-buffer.md`, "Reading" and "Closing"; `spec/client-protocol.md`, "Events";
  `spec/udp.md`, "The sender" and "The receiver", step 5; `spec/c-abi.md`, "Error codes".
- ADR 0054, the linger of a control channel; ADR 0078, an image that is gone; ADR 0080,
  a committed log's lasting fault; ADR 0190, an image the driver refuses; ADR 0195, what
  0.1.x promises.
