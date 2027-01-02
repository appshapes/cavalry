# cavalry, the Go client

## What this does

A Go module over the C ABI of `spec/c-abi.md`, generated from the committed header by
`clients/generate.py go`: the package `cavalry` (module
`github.com/appshapes/cavalry/clients/go`) reaches the ABI through cgo, compiled
against the header and linked with `cavalry-ffi`'s static library, and gives the
handles the forms a Go user expects. A `Client` closes with `Close`; a `Publication`
claims a slice of the log as a `[]byte` over it or offers a `[]byte`; a `Subscription`
polls with a fragment handler function that receives the body as a `[]byte` into the
log and the frame's `Header`; a `Recording` and a `Replay` wrap the driver's archive; a
`CommittedLog` is a service's read of a cluster's committed log beside a member; a
`ClusterSession` is a client's session with a cluster; a `ClusterService` is a
cluster's service beside a member, handed each committed entry and answering the
sessions (all three below).
Every message the client sends or receives goes through one `extern "C"` call on the
caller's goroutine, as the ABI's page promises (ADR 0046's boundary; ADR 0051). The
module has no dependency beyond Go's standard library: cgo is part of the Go toolchain,
and the C compiler it needs is the one `cavalry-ffi`'s own build needs.

cgo's pointer rules decide what crosses the boundary (ADR 0046, the Go client). The ABI
keeps the `clientd` it is given for the length of a poll and hands it back to the
handler, and C must not hold a Go pointer, so the client passes the subscription's
index in a bounded table of 4,096 entries, and the trampoline reads the subscription
back from the table with one atomic load. A slice over the log is made with
`unsafe.Slice` from the address the ABI gives, which allocates nothing; a slice of the
caller's bytes is passed to `cavalry_publication_offer` as the address of its first
element, which cgo allows because the bytes hold no Go pointer and the ABI copies them
before it returns.

**Which driver it works with.** A client is supported with the driver of its own
release: for 0.1.0, the driver of 0.1.0 (`spec/client-protocol.md`, "Which driver a
client works with"; ADR 0194). Against a driver whose counters file is of another
version, `cavalry.NewClient` returns a `*cavalry.Error` from `cavalry_init`, whose
`Code` is `cavalry.ErrCounters`, before it sends a command; the message gives both
versions, says which of the two is the older build, and says to stop the driver and
every client of it and start them from one build, the driver first.
`conformance/go/version` shows the refusal for a driver of an older build and for one
of a newer build.

### When an image goes

A subscription has one image for each publisher that it reads. When an image goes before
its stream was read to its end, a `subscription.Poll` returns a count of −1, and `subscription.Fault()` gives the code, the
image's session and the position that was read to. It is a report and no end: the
subscription's other images go on, and so does the program, which polls again.

| Code | What happened |
| --- | --- |
| `cavalry.ErrFaultImageUnread`, 124 | messages from the position on were not read: the publication closed, or its publisher went silent, while the program was behind |
| `cavalry.ErrFaultImageEndNotSeen`, 125 | everything up to the position was read, and the end of the stream was not seen, so the publisher may have sent more: its host, its driver or the network went away, it removed this host from its destinations, or it closed and its end did not arrive |

The error that `Poll` returns is `nil` then, so a program that does not look at the count is not told. Each
`subscription.Poll` returns one fault at most, so an image that went with no fault was
read to its end once one has returned 0 or more
(`spec/client-protocol.md`, "An image that goes"; ADR 0220).

Of the two, a cluster session's `session.Poll` gives only `cavalry.ErrFaultImageUnread`:
a leader, or the service beside it, closed its stream or went, and the program had not
read its replies. They are not handed over. The session stays open: poll on, and send
again what has no answer.

### The committed log

A service is a program beside a cluster member that applies the entries the cluster
has committed (`docs/how-to/read-the-committed-log.md`). `client.CommittedLog(position)`
opens the log of the member on the client's driver at a position, 0 or the `Position`
an earlier run reached, and returns `nil` and no error while the driver hosts no
member with a log, so a service started before its member asks again. `log.Poll(handler,
fragmentLimit)` calls `handler(body, header, position)` for each committed entry, in
order, none at or past the member's commit position; `position` is the entry's
position in the log. It returns the entry count and an error. The count is −1 when the
ABI's poll stopped on a fault, and the error is then `nil`: the error `Poll` returns
is a handler's panic alone, so check the count. After a −1, `log.Err()` is the
failure, an `*Error` whose `Code` is the fault's, kept until the log's next failure,
and `log.Fault()` gives the fault's code, session and position until the next poll.
`log.Position()` is the position after the last entry delivered, the one a service
keeps for its next start, and `log.CommitPosition()` the bound of the last poll.
`log.IsEnded()` says that no poll will deliver another entry: stop reading when it is
true, not when a poll returns 0, then close the log and open another from
`log.Position()`. `log.Close()` stops the driver's replay and is idempotent; a log
closed after its client is freed, and the driver ends the replay by itself. When the
ABI could not stop the replay, `log.Close()` returns the `*Error` after it has freed
the log and its slot, and a second `Close` returns `nil`. `log.MemberID` and
`log.RecordingID` say whose log it is (`spec/c-abi.md`, "Functions", committed log;
ADR 0070).

An ended log delivered every committed entry it may read only when three things hold:

- `log.FailedAt()` is 0 and `false`. A position and `true` is where the driver's
  replay of the member's recording failed, and no entry from it on was delivered.
- `log.WithdrawnAt()` is 0 and `false`. A position and `true` is where the entries
  begin that the log was not given, because the driver withdrew the replay, 5 s after
  it ended, before the service had read it.
- `log.Faulted()` is zeros and `false`. A code, a session, a position and `true` is
  where this client's read of the replay's image, the log's own, stopped: the code is
  `ErrFaultImage` when a frame of the image failed a check, or when the image was gone
  before this client read it, `ErrFaultImagesFull` when the image could not join,
  and `ErrFaultImageRefused`, with session 0, when the driver refused an image of
  the log's subscription and the log then ended, at the replay's end or 5 s after the open, with its
  image never joined: the refused image may have been that one. No entry from the
  fault on was delivered.

Read the three reports once `log.IsEnded()` is true. The driver withdraws a replay
that failed as it does any other, so the first two can both be `true`: the position of
`log.WithdrawnAt()` is then the lower, and the entries from it on, those below the
position of `log.FailedAt()` among them, were not delivered. The poll that meets the
image's fault returns −1 once, `log.Fault()` answers it until the next poll, which
returns 0 and clears it there, and `log.Err()` until the log's next failure.
`log.Faulted()` answers it from that poll on, for as long as the log is held
(ADR 0080). `log.WithdrawnAt()` is `false` for such a log, and `log.FailedAt()` is
`true` only when the driver's replay failed as well, which is then the cause to look
at first. In every case what the log delivered ends at `log.Position()`.

A committed log is found by its poll's call-back as a subscription is, by its slot in
the table, so an open log holds one slot of the table of 4,096 ("Threads"), which its
`Close` frees, and `Registered` counts it; its trampoline is its own ("The call-back,
by construction"). A handler's panic goes where a subscription's goes ("The
panic"): every entry the ABI delivers reaches the handler, and `Poll` returns a
`*HandlerError` once the ABI has returned, with the poll's count as its `Fragments`,
the −1 of a fault included. An entry whose handler call panicked was delivered and is
not delivered again: `log.Position()` is past it, and past every entry the same poll
delivered after it. A handler cannot stop a poll: the ABI goes on handing it entries
up to the fragment limit. So a service that must apply every entry, in order, does
this:

1. The handler recovers its own panics and handles its own errors. When it cannot
   apply an entry, it keeps that entry's `position` and sets a flag.
2. While the flag is set the handler applies nothing and returns at once, for the rest
   of that poll: the poll still hands it the entries after the one that failed.
3. After the poll, the service closes the log and opens a new one at the position it
   kept.

With entries at 0, 96 and 192 and a failure at 96, opening again at `log.Position()`
would lose the entry at 96, and applying 192 before opening again at 96 would apply
192 twice. A `fragmentLimit` of 1 is the simple form: a poll then delivers at most one
entry, and the service decides after each.

### The cluster session

A cluster session is a client's connection to a cluster: it sends the leader messages,
which the leader appends to the cluster's log, and reads the replies of the service
beside the leader (`spec/cluster.md`, "Sessions"). `client.ConnectCluster(members,
responseChannel)` opens one and returns a `*ClusterSession`. `members` is the members
string the cluster's members were started with (`docs/how-to/run-a-cluster.md`), and
`responseChannel` a channel of this host for the cluster's answers,
`cavalry:udp?endpoint=<host>:<port>`. Give each open session a response channel of its
own: two sessions with two clusters on one channel take each other's replies, and nothing
refuses the second
([ADR 0230](../../docs/decisions/0230-give-each-cluster-session-a-response-channel-of-its-own.md)).
The call returns once the leader has opened the
session and waits for that for 20 s at most; its `*Error` has `ErrClusterMembers`,
`ErrClusterRefused`, `ErrClusterVersion` or `ErrClusterConnectTimeout`.

`session.Offer(message)` sends the leader a `[]byte` of at most
`session.MaxMessageLength` bytes, and returns the position after the message on the
session's publication to the leader, or a publication's result code below zero:
`PublicationClosed` for a session that is closed, and `PublicationError`, with
`ErrTooLong` in `session.Err()`, for a message that is too long. A message taken is on
its way to the leader and is not committed. `session.Poll(handler, fragmentLimit)`
calls `handler(body, reply)` for each reply: `body` is the reply's payload, a `[]byte`
into the log for the call, and `reply` is a `*ClusterReplyValues` with
`reply.LeadershipTermID`, the term of the entry the reply answers, and
`reply.Timestamp`, the cluster's time when its leader appended that entry, in
milliseconds since 1970-01-01T00:00:00Z. `reply` is the one struct the session keeps,
written for each reply, so copy a field out to keep it. The poll returns the count of
replies handed over, or −1 when it stopped on a fault, with `session.Err()` saying why
and `session.Fault()` giving the fault until the next poll. The poll is the session's
duty cycle as well: it sends the keepalive, follows a new leader and closes the
session when the cluster says so. Call it at least every 500 ms.

A reply is no delivery. The terms of the replies a handler is given never fall: a
reply of a term below one already handed over is stale, is passed over, and is counted
in `session.StaleReplies()` (ADR 0121). A message whose leader was lost before it
committed is answered by nobody. A program that needs an answer offers again when
none comes.

A missing answer does not say that the message is not in the log. A message sent again
can be there twice, and a service then applies it twice. Give each message an id that
no other message of any client has, and send it again with the same id. The id is part
of the message's own bytes, and of the answer's: no call takes one. When an id comes
again, the service gives its answer again and does not apply the message again.
[`crates/cavalry-client/README.md`](../../crates/cavalry-client/README.md) says which
ids a service keeps.

`session.Closed()` is `""` and `false` while the session is open, and then
the reason and `true`: `"TIMEOUT"`, `"NO LEADER"` or the detail of the cluster's closed
event. `session.LeaderMemberID()` and `session.LeadershipTermID()` say whom the
session sends to, and `session.SessionID` is the id the leader gave it.
`session.Close()` offers the leader a session close for at most 500 ms and frees the
session; it is idempotent. Close a session before its client (`spec/c-abi.md`,
"Functions", cluster session; ADR 0122).

### The cluster service

A cluster's service is the program beside each member that applies the committed
entries and answers the sessions (`spec/cluster.md`, "The service" and "Replies").
`client.ClusterService()` makes one beside the member on the client's driver and
returns a `*ClusterService`; it sends nothing. `service.Poll(handler, fragmentLimit)`
opens the member's log when the member has one, and calls `handler(body, entry,
service)` for each committed entry, in order:

- `body` is a session message's payload, a `[]byte` into the log for the call. It is
  `nil` for every other entry.
- `entry` is a `*ClusterEntryValues`: `entry.Type`, one of `ClusterEntrySessionMessage`,
  `ClusterEntrySessionOpen`, `ClusterEntrySessionClose`, `ClusterEntryNewLeadershipTerm`,
  `ClusterEntryOther`, `ClusterEntrySnapshot` and `ClusterEntryTimer`, a timer of the
  program's that is due, with its id in `entry.CorrelationID`, which is 0 for every
  other entry ("A service's timers", below); `entry.Position`;
  `entry.LeadershipTermID`;
  `entry.Timestamp`, the cluster's time, the one clock a service reads, so that every
  member's service reaches the same state; `entry.SessionID`, −1 where the entry has
  no session; `entry.LeaderMemberID`, for a new leadership term; and `entry.TimedOut`,
  for a session close. It is the one struct the service keeps, written for each
  entry, so copy a field out to keep it.
  `ClusterEntrySnapshot` is the leader's request for a snapshot: the poll ends after
  it, and the program gives its state to `service.Snapshot` before its next poll ("A
  service's snapshot and its start", below).
- `service` is the service that was polled, for `service.Reply`,
  `service.ScheduleTimer` and `service.CancelTimer`.

What the handler returns says what becomes of the entry. `ActionContinue` takes it,
and the poll goes on. `ActionBreak` takes it and ends the poll. `ActionAbort` leaves it
and ends the poll, and the next poll hands it over again. The poll returns the count
of entries taken, or −1 when it stopped, on a fault or at a client its driver closed,
with `service.Err()` saying why and `service.Fault()` giving the fault until the next
poll. A poll with a client its driver closed, as when the member's driver has stopped,
is −1 with `ErrClosed` as both, at every poll, so a program's loop ends on it (ADR
0155). A poll the ABI refuses before it reads is −1 too, with `service.Err()` saying
why, and leaves `service.Fault()` as it was: a poll after the program's own
`client.Close()` and a poll from inside a handler of the same service among them.

`service.Reply(sessionID, message)` answers a session from inside the handler and
returns what became of the reply: `ClusterReplySent`; `ClusterReplyNotAnswering`, from
a service whose member did not lead the entry's term, which sends nothing and
changes its state all the same;
`ClusterReplyRetry`, when the session's response channel did not take the reply now,
for which the handler returns `ActionAbort`; `ClusterReplyDropped`;
`ClusterReplyNoSession`; or `ClusterReplyTooLong`. Every member's service makes the
same calls for the same entry, and one of them sends: the one beside the leader of the
entry's term. So a handler does this, in this order:

1. It replies. When the reply answers `ClusterReplyRetry` it returns `ActionAbort`
   and changes nothing.
2. It changes the service's state.
3. It returns.

An entry that was aborted is handed over again, and a reply that an earlier handling
of the same entry sent is not sent twice: the second answers `ClusterReplySent` and
sends nothing. A handler that panics, or returns a value that is no action, has its
entry aborted too, and `Poll` returns a `*HandlerError` ("The panic"): an entry is
taken only by a handler that finished with it, so `service.Position()`, the position
after the last entry taken, never passes an entry whose handler failed.

The service's `Poll` and its `Close` are calls on the client the service was made on
("Threads"). `service.Close()` is idempotent; close a service before its client
(`spec/c-abi.md`, "Functions", cluster service; ADR 0123; ADR 0124).
`conformance/go/cluster` is a program that runs three services and a session through
every call above.

### A service's timers

A program that must act at a time, a session it gives up on or an order that
expires, asks for a timer. It never reads a clock of its own: every member's
service must reach the same state, and the cluster's time is the one clock they
share. From inside the handler:

- `service.ScheduleTimer(correlationID, deadline)` schedules the timer
  `correlationID`, any `int64` the program chooses, for `deadline`, in the cluster's
  time, the clock of `entry.Timestamp`, in milliseconds. It returns
  `ClusterTimerScheduled`: the timer is pending with that deadline, whether the id
  was pending before or not. Or it returns `ClusterTimerRefused`: the service holds
  its 1,024 pending timers, the id is none of them, and nothing changed.
- `service.CancelTimer(correlationID)` makes the timer pending no more, and returns
  0, whether it was pending or not.

When the deadline has come, the handler is handed an entry whose `entry.Type` is
`ClusterEntryTimer` and whose `entry.CorrelationID` is the timer's id, with a `nil`
`body`. Every member's service is handed it once, at one position of the log,
never before its deadline and never after its cancel. `entry.Timestamp` is the
leader's clock when it appended the timer's entry, at or after the deadline: later
by as long as the leader's member took to be told of the timer and to reach it,
and by more where the cluster had no leader meanwhile. The handler is called later
again, once the entry is committed and read. A timer that repeats is scheduled
again by the handling of its own entry. A deadline at or before the entry's time
is due at once.

```go
func onEntry(body []byte, entry *cavalry.ClusterEntryValues, service *cavalry.ClusterService) int32 {
	switch entry.Type {
	case cavalry.ClusterEntrySessionOpen:
		// Give the session a minute, by the cluster's clock, under an id of its own.
		service.ScheduleTimer(entry.SessionID, entry.Timestamp+60000)
	case cavalry.ClusterEntrySessionClose:
		service.CancelTimer(entry.SessionID)
	case cavalry.ClusterEntryTimer:
		expire(entry.CorrelationID) // the program's own: the minute is over
	}
	return cavalry.ActionContinue
}
```

The block is a fragment, and nothing runs it: `expire` is the program's own. A whole
program, in Python, which `just conformance` runs, is in [Schedule a timer in a
cluster's service](../../docs/how-to/schedule-a-services-timer.md).

Three rules come with them (`spec/cluster.md`, "The service", "Timers"; ADR 0151;
ADR 0157). An id and a deadline are `int64`, which is the ABI's own type, so the
compiler holds what the Python and the Node clients check at the call.

- **Only inside the handler.** The timers are then a function of the entries
  taken, as the program's state is, and the same beside every member. From
  outside the handler both calls return −1, and `service.Err()` says
  `ErrClusterNoEntry`. A handler that returns `ActionAbort`, or panics, is handed
  its entry again with every timer as it was before that handling. The timers are
  part of what `service.Snapshot` writes and `service.Restore` reads, with no call
  of the program's.
- **At most 1,024 pending.** A program with more deadlines than that keeps them
  in its own state and schedules one timer, for the earliest: when it is handed
  that timer it acts on every deadline that has come and schedules the timer
  again for the earliest that is left.
- **Every member at version 2 first.** A program schedules its first timer only
  once every member of its cluster, with the service beside it, runs version 2 of
  the cluster protocol, and from that entry on no member is stepped back to
  version 1 (`docs/how-to/upgrade-a-cluster.md`): a service of version 1 hands its
  program no timer, so its program would compute another state from the same log.

Both calls are one cgo call each, to `shim.c`'s one ABI call, which allocates
nothing and waits for nothing. What they changed is told to the service's member
by the poll, once the handler has taken the entry. That poll sends the driver no
command for it, a program's first timer included: the service added its counters
and its publication to its member when it first opened its member's log ("The
call"; ADR 0168). `conformance/go/cluster` schedules timers and cancels one beside three
members; what it holds, and what rests on the library's own tests, is in
`conformance/README.md`.

### A service's snapshot and its start

A service's program holds the cluster's state, and a snapshot is that state as the
program's own bytes at one position of the log, the same beside every member. A
service that starts again takes its state from its last snapshot and reads the log
after it, where it would read the log from position 0 (`spec/c-abi.md`, "A service's
snapshot and its start"; ADR 0146; ADR 0149). Three calls, none of them from inside
the handler:

- `service.Restore()`, before the first poll, returns `restored`, `state` and an
  error. With `ClusterRestoredState`, `state` is the program's state as it gave it, a
  copy the caller owns, never `nil`; the polls read the log from the snapshot's
  position. With `ClusterRestoredFromStart`, `state` is `nil`, and the polls read from
  position 0. With `ClusterRestoredNoMember`, `state` is `nil`; the driver hosts no
  member with a log yet, and the program calls again before it polls.
- `service.SnapshotDue()`, after a poll, returns the snapshot's log position and
  `true` when the poll ended at the leader's request, an entry whose `Type` is
  `ClusterEntrySnapshot`, and `false` otherwise.
- `service.Snapshot(state)`, before the next poll, writes the snapshot and tells the
  member, which lists it. `state` is a `[]byte`, 1 GiB at the most. It returns `true`,
  or `false` when the member lists one at or past that position already.

So a program's loop is this, where `load`, `dump`, `report`, `onEntry` and `running`
are the program's own:

```go
func run(service *cavalry.ClusterService) error {
	restored, state, err := service.Restore()
	for err == nil && restored == cavalry.ClusterRestoredNoMember {
		time.Sleep(time.Millisecond) // no member with a log yet: ask again
		restored, state, err = service.Restore()
	}
	if err != nil {
		return err // the service has not started: call Restore again before any poll, or stop
	}
	if state != nil {
		load(state) // bytes to the program's state
	}
	for running {
		count, err := service.Poll(onEntry, 10)
		if err != nil {
			return err // a *HandlerError: the handler failed, and its entry was not taken
		}
		if count < 0 {
			return service.Err() // the poll stopped on a fault, which service.Fault() gives
		}
		if _, due := service.SnapshotDue(); due {
			if _, err := service.Snapshot(dump()); err != nil { // the program's state to bytes
				report(err) // nothing committed is lost: poll on, and the next request asks again
			}
		}
	}
	return nil
}
```

The state must be a function of the entries the handler was handed, and of nothing
else: every member's service gives its own, and a start from any of them must reach
what the others hold. A program that never calls `Restore` reads the log from
position 0 at every start, which takes longer as the log grows.

`Snapshot` and `Restore` wait for the driver under the client's lock ("Threads"): a
second at the most for each step of a snapshot's own, the response timeout, 10 s, for an
add or a command that a driver does not answer, and for as long as the snapshot's
recording takes to play back at a start. Each returns an `*Error` with the ABI's code:
`ErrClusterNoSnapshotDue`, `ErrClusterSnapshotTooLong`, `ErrClusterSnapshotFailed`
with the step in the message, `ErrClusterRestoreTooLate` once the service has begun,
and `ErrPolling` from inside a handler. After an error of `Snapshot` the snapshot is
still due, and the program calls again or polls on. After an error of `Restore` the
service has not started, and the program calls again or stops, as the loop does: it
never polls, because a poll reads the log from position 0, and every `Restore` after
it returns `ErrClusterRestoreTooLate` (`spec/c-abi.md`, "A service's snapshot and its
start", item 4). `conformance/go/snapshot` is a program that runs every call above
beside three members.

## What it must never do

- Never run a message through anything but one ABI call: no lock, no goroutine, no
  channel, no allocation, no copy of a fragment for the handler. `clients/lint.py`
  reads the per-message functions of `cavalry.go` and `trampoline.go`, the claim, the
  reserved value, the commit, the abort, the offer, a subscription's and a committed
  log's poll, the header's values and the trampoline, a cluster session's offer and
  poll, a cluster service's poll and reply and the schedule and the cancel of its
  timers, the two functions that call their
  handlers and the two exported functions the C trampolines call, for Go's forms of each (`sync`, a lock or a wait through a variable
  or a field, such as `registryMu.Lock()`, which names no `sync.`, a `go` statement, a
  channel send or receive, `select`, `panic`, and `make`, `new` and `append`), and
  those of `shim.c`, the C trampoline and the poll, for C's (`pthread_mutex_*`,
  `pthread_rwlock_*`, `mtx_*`). `just lint` fails on any of them, in the function's
  own body or in a function of the package it calls.
- Never pass the ABI another count than the caller gave
  ([ADR 0164](../../docs/decisions/0164-refuse-a-count-below-zero-in-the-go-the-jvm-and-the-dotnet-client-before-the-abi-is-called.md)).
  The ABI takes a count or a length as a `size_t`, and the package's functions take
  an `int`, as `len` gives one: an `int` below zero, converted for the ABI, is a
  count near 2^64. `TryClaim(-1)` would be a claim of 2^64 − 1 bytes, which the ABI
  refuses with a length the caller never gave, and `Poll(handler, -1)` a poll with
  no limit. So the count crosses to `shim.c` as an int64, which holds every `int`,
  and the shim refuses one below zero before the ABI is called. The refusal is the
  function's own failure, with no panic: `TryClaim` returns the ABI's code for an
  error, and each of the four `Poll`s −1, and `Err` is an `*Error` whose `Code` is
  `ErrNegative`. That code is the client's own and none of the ABI's, no code of
  which is below zero (`spec/c-abi.md`, "Error codes"); `Fn` is the ABI function the call
  would have made, and `Message` names the parameter as the function names it,
  `length` or `fragmentLimit`, the value given, what to pass and this section.
  `ImageAt` with an index below zero returns the same `*Error` as its error. A count
  from 0 costs one comparison in the shim. A limit below zero is refused, and not
  read as a poll that takes nothing: a poll loop that takes nothing for ever would
  say nothing. An `int32` and an `int64` that the ABI takes as such, a
  stream id, a position, a timer's id, are held to their type by the compiler.
  `clients/generate-test.py` compiles `shim.c` against a stand-in for the ABI and
  drives each of the five counts below zero and from zero, and the conformance runner
  makes three of the refusals through the built library: a claim, a subscription's
  poll and the image at an index.
- Never return an error for an `Offer` code: `TryClaim` and `Offer` return the position
  after the frame or the code below zero (`PublicationNotConnected`,
  `PublicationBackPressured`, `PublicationAdminAction`, `PublicationClosed`,
  `PublicationMaxPositionExceeded`, `PublicationError`), as the ABI does; the caller
  branches. A cluster session's `Offer` returns the same codes, and a cluster
  service's `Reply` returns its `ClusterReply*` code, `ScheduleTimer` its
  `ClusterTimer*` code and `CancelTimer` 0, or −1 from outside the handler.
- Never swallow the handler's panic, or a fragment: a fragment handler that panics
  keeps every later fragment of that poll reaching the handler, and `Poll` returns a
  `*HandlerError` once the ABI has returned, with the first panic's value as its
  `Cause` and the counts. A panic must not unwind through the ABI's frames, so the
  trampoline recovers every one.
- Never take an entry for a cluster service's handler that failed. The handler's
  return value is the entry's action, so the client answers for a handler that
  panicked, with `ActionAbort`, and the C trampoline aborts an entry whose action the
  ABI refused: the poll ends there, and `Poll` returns a `*HandlerError`. The entry is
  handed over again; it is never skipped.
- Never make a slice at an address that holds no byte. For an entry that is no
  session's message the ABI's buffer is an address of 1 with a length of 0. Go ends
  the process when it copies a goroutine's stack and finds a pointer below 4,096 on
  it, so the trampolines of a cluster session and of a cluster service hand the
  handler `nil` for a body of no bytes and make no slice.
- Never read the ABI's error on another thread than the failing call's. The error is
  the calling OS thread's and Go moves goroutines between threads, so a call that is
  not a message holds its goroutine's thread from the call to the read, and a
  per-message call's error is copied in the C call that failed ("The thread's
  error"). `just lint` fails a function that reads the error without the lock.
- Never lose a handle the ABI keeps open. Every close frees its handle, whatever it
  returns, so `Close` forgets the handle once the ABI's close has returned. The one
  exception is a close that the ABI refuses with `ErrPolling`, which frees nothing
  and leaves the handle open (`spec/c-abi.md`, "Calls during a claim or a poll"). The
  ABI refuses three kinds of close. The first is the close of a subscription, of a
  committed log, of a cluster session or of a cluster service from inside a handler
  of its own poll. The second is a cluster service's close from inside the handler of
  another service whose poll holds its client. The third is a `Client`'s close from
  inside the handler of a cluster service whose poll holds that client. `Close` then
  returns the `*Error` and keeps the handle, so that the program can still use the
  handle, and close it, after the poll has returned. A `Client`'s `Close` does not
  close the handles it made: each `Publication`, `Subscription`, `Recording`,
  `Replay`, `CommittedLog`, `ClusterSession` and `ClusterService` is freed by
  its own `Close` and by nothing else, and a publication or a subscription answers as
  closed from the client's close until then (`spec/c-abi.md`, "Lifetimes"). An
  unclosed `Subscription`, `CommittedLog`, `ClusterSession` or `ClusterService` also
  keeps its slot in the table
  ("Threads"), so a program that closes only its clients fills the table, and
  `AddSubscription`, `CommittedLog`, `ConnectCluster` and `ClusterService` return
  `ErrSubscriptionsFull`. A publication's
  close zeroes the claim struct too, so `Commit`, `Abort` and `SetReservedValue`
  after it answer -1 with `ErrNoClaim` in `Err` and the ABI reads no freed handle
  through the struct's `publication` (`spec/c-abi.md`, "Which claim a struct names").
- Never read an image that a program kept too long. An `Image` is good until its
  subscription's next `Poll` or its `Close()`, since the library may free what the image
  reads once its subscription lists other images (`spec/c-abi.md`, "Lifetimes"). After
  that `image.Position()` and `image.IsEndOfStream()` return an `*Error` with `ErrNull`,
  before the ABI is called. Take the image again from `subscription.Images()` after the
  `Poll`. Its session id, its source and its other constants are the value's own copy
  and stay readable.
- Never read a refusal as an answer. A `Poll` from inside a handler of the same
  subscription returns −1 with `ErrPolling` in `Err`, or with `ErrNegative` for a
  fragment limit below zero, which the client refuses first, and the poll in progress
  goes on. `subscription.ImageCount()` returns −1 there, and `subscription.Images()`
  and `subscription.ImageAt(i)` return the ABI's `*Error` with `ErrPolling`, and no
  slice and no image, where `Images` panicked on a capacity of −1 and `ImageAt`
  returned no image and no error: the ABI answers no image for a refusal as for an
  index past the count, so the client asks the count, and the count's refusal is the
  answer. The three answer the same way after the subscription's own `Close`, with
  `ErrNull`. A committed log's handler is held to the same rule. From inside it, a `Poll` of
  the same log, `log.Position()` and `log.CommitPosition()` return −1, `log.IsEnded()`
  is `false`, `log.FailedAt()`, `log.WithdrawnAt()` and `log.Faulted()` are zeros and
  `false`, and `log.Fault()` and `log.Close()` return an `*Error`, each with
  `ErrPolling`, and the log stays open. The four `false` are refusals there, not
  answers: read the four after the poll has returned. The handler has each entry's own
  `position`. A cluster session's handler and a cluster service's are held to it as
  well. From inside a session's handler, `Offer` returns `PublicationError`, a `Poll`
  of the same session, `LeadershipTermID()`, `LeaderMemberID()` and `StaleReplies()`
  return −1, `Closed()` is `""` and `false`, a refusal there, and `Fault()` and
  `Close()` return an `*Error`, each with `ErrPolling`: a handler that answers a reply
  with a message keeps what it needs and offers after the poll has returned. From
  inside a service's handler, a `Poll` of the same service, `Position()` and
  `Sessions()` return −1, `Answers()` is `false`, a refusal there, and `Fault()` and
  `Close()` return an `*Error`. The service's poll holds its client too, so every call
  on that client from inside the handler is refused the same way: `client.IsClosed()`
  is `false`, a refusal, `client.Closed()` is −1, and an add, a command,
  `client.CommittedLog`, `client.ConnectCluster`, `client.ClusterService` and
  `client.Close()` return an `*Error` with `ErrPolling`. A refused `client.Close()`
  frees nothing, and the client stays open. Make these calls after the poll has
  returned.
- Never edit a generated file by hand: `just lint` regenerates the module and fails
  when the committed files differ. `example/main.go` is the one file written by hand,
  and it is this README's program.

## Example

The ten-minute path's program (the README's `cavalry run`, the command that builds
the library from the same checkout, and `go run`), as `conformance/go/quickstart`
runs it with its checks. The program is `clients/go/example/main.go`;
`conformance/go/readme` checks that this page shows that file and that it prints the
line below:

```sh
cargo build --release -p cavalry --bin cavalry   # the driver
cargo build --release -p cavalry-ffi --lib       # libcavalry_ffi.a, which cgo links
target/release/cavalry run &                     # one driver per host
(cd clients/go && go run -tags cavalry_checkout ./example)  # links the library cargo built
kill -TERM $!
```

In a checkout every `go` command takes `-tags cavalry_checkout`, which links the
library `cargo` built. Without the tag, the module links the library a release's tag
holds, and on `master` there is none, so a guard stops the build with a message that
names [The module](#the-module), below.

After the library is built again, Go's own cache can still hand back what it made
with the library before. cgo links `libcavalry_ffi.a` by its path, and the cache does
not see that file change (`go help cache`: it "does not detect changes to C libraries
imported with cgo"). With no Go source changed, and each command with `-tags
cavalry_checkout`:

- `go run` runs the program it linked before. `go run -a` once links it again, and a
  `go run` without `-a` after that runs the new one.
- `go test` prints the result it cached. `go test -count=1` links and runs again each
  time; `-a` once is not enough, since the next `go test` without it prints the older
  cached result.
- `go build -o` onto a program that is already there leaves it as it is. Build to a
  new path, or with `-a`.

`go clean -cache` cures the first two, at the cost of every package's next build,
and not the third: a program that is already at the path stays.
`conformance/go/run.sh` names the contents of the library and of the header in its
build's flags, and each of its programs that links the library stops unless it was
linked with the one just built (`conformance/go/linked`).

```go
package main

import (
	"encoding/binary"
	"fmt"

	cavalry "github.com/appshapes/cavalry/clients/go"
)

func main() {
	client, err := cavalry.NewClient("") // the driver at CAVALRY_DIR, or its default
	if err != nil {
		panic(err)
	}
	defer client.Close()
	subscription, err := client.AddSubscription("cavalry:ipc", 1001)
	if err != nil {
		panic(err)
	}
	publication, err := client.AddPublication("cavalry:ipc", 1001)
	if err != nil {
		panic(err)
	}
	received := make([]uint32, 0, 1000)
	onFragment := func(body []byte, header *cavalry.Header) { // body: a slice into the log, for the call
		received = append(received, binary.LittleEndian.Uint32(body))
	}
	for sent := uint32(0); sent < 1000; {
		if publication.TryClaim(32) < 0 { // the position after the frame, or a code below 0
			subscription.Poll(onFragment, 10) // back-pressured or not yet connected: drain, retry
			continue
		}
		binary.LittleEndian.PutUint32(publication.Claim, sent) // write into the log
		publication.Commit()
		sent++
	}
	for len(received) < 1000 {
		subscription.Poll(onFragment, 10)
	}
	for i, value := range received {
		if value != uint32(i) {
			panic("every message once, in order")
		}
	}
	fmt.Printf("%d messages over cavalry:ipc, position %d\n", len(received), publication.Position())
}
```

You will see `1000 messages over cavalry:ipc, position 64000`.

## The module

A program adds the client with `go get github.com/appshapes/cavalry/clients/go@v0.1.0`,
or `@latest`. Go fetches the module's tree at the tag `clients/go/v0.1.0` and nothing
beside it, and runs no build step of its own: no `cargo`, no script, no download. So the
release's tagged commit holds `cavalry-ffi`'s static library for each platform, under
`lib/<platform>/libcavalry_ffi.a`, and cgo links it into the program. The program needs
no checkout and no Rust toolchain. It needs Go 1.24 or later and a C compiler, which cgo
needs for any package that uses C: `gcc` or `clang` on Linux, and Apple's command line
tools on macOS (`xcode-select --install`). The program is linked statically with the
library, so nothing of Cavalry is installed beside it. The module does not hold the
driver: the driver comes from [its release file](../../README.md#without-rust), one for
each platform, which a release attaches to its GitHub Release (ADR 0196), or from a
checkout. The first release's tag is `clients/go/v0.1.0`.

### Where it builds

| System | Go's name for it | The oldest the program runs on |
| --- | --- | --- |
| Linux on x86-64 | `linux/amd64` | glibc 2.28 |
| macOS on Apple silicon | `darwin/arm64` | macOS 11 |

glibc is the C library of most Linux systems, and `ldd --version` prints a system's.
2.28 is the floor of every native file of Cavalry
([ADR 0178](../../docs/decisions/0178-build-every-native-artefact-for-glibc-2-28-in-an-image-of-it-and-run-it-there.md)):
RHEL 8, Debian 10, Ubuntu 20.04 and every later release of the three have it or a
newer one. The library for macOS is built for macOS 11. A build for any other platform,
Android and iOS among them, stops at compile time with the message of the file
`link_other.go`: `github.com/appshapes/cavalry/clients/go holds the Cavalry library for
linux/amd64 and darwin/arm64 alone, and this build is for another platform`. A build
with cgo off, `CGO_ENABLED=0` or a cross-compile with no C compiler for the target,
cannot reach that message: Go leaves out every file of the module and says `build
constraints exclude all Go files`. The client needs cgo on every platform.

### Master, a release's tag and a checkout

`master` holds no library: `clients/go/lib/` there holds its README alone. Each
platform's `library_<platform>.h` on `master` is a guard: it stops a build with
`#error`, and the message names this section. So `go get ...@master`, or a version Go
makes up for a commit of `master`, fails at compile time with:

```text
github.com/appshapes/cavalry/clients/go at this version holds no Cavalry library for linux/amd64: use a release's version, go get github.com/appshapes/cavalry/clients/go@latest, or in a checkout of the repository build with -tags cavalry_checkout; see https://github.com/appshapes/cavalry/blob/master/clients/go/README.md#the-module
```

A release's tag points at a commit made by `scripts/go-module.py` on the release's
commit, and that commit changes files under `clients/go/` alone. It adds each
platform's library and replaces each guard with a header that names the library's
SHA-256. It adds `THIRD-PARTY-NOTICES.txt`, the licence notices of the crates the
library is built from, a copy of the repository's own
([ADR 0195](../../docs/decisions/0195-freeze-0-1-0s-surfaces-state-what-0-1-x-promises-and-carry-the-linked-crates-notices.md)). Its commit message names the commit of `master` that the libraries were built
from, and each library's size and SHA-256; `clients/go/lib/README.md` says how to
compare them. Each library holds no debug information and none of the LLVM bitcode
`rustc` embeds, which no link of the module reads: on Linux the system's `strip` removes
the `.llvmbc` and `.llvmcmd` sections, and on macOS `rust-objcopy`, which rustup installs
with `rustc`, removes `__LLVM,__bitcode` and `__LLVM,__cmdline`, because Apple's
`strip -S` keeps them in some versions. The script refuses a library that still holds
one, and a library over 8 MiB. In a checkout, `-tags cavalry_checkout` takes `link_checkout.go` in the
place of the per-platform files: it links `target/release/libcavalry_ffi.a`, which
`cargo build --release -p cavalry-ffi --lib` writes, and none of `lib/`.

Each link file names the library first, and on the line after it the system libraries
the library needs: `-lpthread -ldl -lm` on Linux, and the frameworks CoreFoundation and
Security on macOS. No other file of the module names a library, because Go collects
the link flags file by file in name order. Debian's and Ubuntu's `gcc` link with
`--as-needed`: the linker keeps a shared library only if an object before it on the
line needs it. Before glibc 2.34 the library's `dlsym` is in libdl and not in libc, so
with `-ldl` before the library a build on Ubuntu 20.04 fails with an undefined `dlsym`.

### A vendored copy does not link

`go mod vendor` copies a module's package directories alone, and `lib/<platform>/`
holds the library and no Go file. So a program's `vendor/` has no library, and a build
from it, `go build -mod=vendor` or any build of a module with a `vendor/` directory,
fails at the link. On macOS the message is:

```text
clang: error: no such file or directory: '<your module>/vendor/github.com/appshapes/cavalry/clients/go/lib/darwin_arm64/libcavalry_ffi.a'
```

On Linux `gcc` names the same path, with `lib/linux_amd64/`, and says `No such file or
directory`. Build from the module cache instead: remove `vendor/`, or build with
`-mod=mod`. Go then links the library from the module's own copy, which `go get`
put in the module cache, `go env GOMODCACHE`.

### Why the library is in the tag's tree

Go has no place for a native file of a module other than the module's own tree, and no
step that could build or fetch one at install. The other ways were a separate
repository for the module, a download at first use, and asking each user to build the
library with `cargo` first.
[ADR 0193](../../docs/decisions/0193-hold-the-go-modules-static-libraries-in-its-release-tags-commit.md)
weighs them. Stripped, the library is 3.4 MB for macOS and 5.9 MB for Linux, and the
two are about 2.2 MB more in the repository's history for each release, as git
compresses them. A clone fetches
them, since the tags are reached from the repository's refs.

`just package` builds this platform's library, makes a release's tagged commit of the
module on `HEAD`, and builds the example above from that commit's `clients/go` alone.
Go fetches it there from a proxy of files that serves the module as its proxy would,
and builds it with no build tag; the example is run against a driver. On Linux it links
with `--as-needed`, as Debian's and Ubuntu's `gcc` does and the floor's does not, so a
link file that names a system library before the library fails there. Then it checks
that the module without its library fails to link, and that `master`'s `clients/go`
stops at its guard. CI runs it on Linux at the floor for every change.

## The runtime's side of the boundary

What cgo does per message, and what `conformance/go/quickstart`'s report measures of
it. The figures below are one run's, on the laptop (Go 1.27.0, macOS 26.6 on arm64,
unpinned); every CI run prints its runners'.

### The call

Each per-message function is one cgo call, to a function of `shim.c` that makes the
one ABI call with the arguments as they are: the handle as the C pointer the ABI
returned, the claim struct as the address of the one `cavalry_buffer_claim_t` the
publication keeps, the offered bytes as the address of the slice's first element. The
shim's last argument is the address of the one `cavalry_go_error_t` the handle keeps,
which the shim writes only when the call failed ("The thread's error"); a call that
succeeds costs one C function call and one comparison more than the ABI's own. A cgo
call switches the goroutine to the system stack and back, which Go's runtime does in
14 ns on this laptop for a call that returns at once (`cavalry_abi_version`, 5,000,000
calls), and cgo's pointer check, on by default, reads each pointer argument once. The
ABI's reply comes back as the Go integer of the C type. Around the call the runtime
marks the goroutine as in a system call, `entersyscall`, and back, `exitsyscall`; on
their fast path these take no lock and make no syscall, and "The call-back, by
construction" says when their slow path runs and what it costs. An add, a command or a
close waits on the driver for up to 10 s (`spec/c-abi.md`, "Threads"); the goroutine
blocks in the call and the scheduler runs the program's other goroutines meanwhile.
`client.ConnectCluster` waits until the leader has opened the session, 20 s at most.

A cluster service's `Poll` is the one per-message function that can wait for the
driver. It sends commands with the service's client when it opens the member's log, at
a session's opening, where a term's leader changes and at a recording's end, and six
more, its five counters and its publication to its member, in the poll that first
opens the member's log, before that poll's entries (ADR 0168). It waits for each
answer in the call, as an add does; a session message costs no command. A driver that
refuses one of the six is that poll's −1, after the entries its handler took are
taken, and the service asks again at its first poll a second later, with no error from
a poll between (ADR 0159, ADR 0168). The publication's log is 192 MiB in the driver's
directory, every page of it resident, and every service holds it from that poll on, a
program with no timer and no snapshot too; where the directory has no room for it, the
refusal is `ErrStorageSpace`, code 12, and `cavalry doctor` names it with
`driver.log_create_failed`. The driver leaves no file for a log it could not create,
however often it is asked (ADR 0172). What a service tells its member of its timers,
each pending timer again every second among it, is offered and waits for nothing, a
program's first timer too. The runner's cluster round reports the waits. On this
laptop (Apple M5 Pro), in each of 10 runs, 4 of about 43,300 to 47,800 polls of three
services took over 1 ms. The report names the longest poll alone: in every run it was
the poll in which a service first opened its member's log, with the six adds in it,
27.5 to 32.2 ms. Before ADR 0168 it was the poll in which a service's program first
scheduled a timer, 22.7 to 37.8 ms. The program's other goroutines run meanwhile.

### Threads

The ABI runs one call on a handle at a time, and a read of a client, such as
`cavalry_is_closed`, never runs beside an add or a command (`spec/c-abi.md`,
"Threads"); it serialises nothing itself. So a `Client` takes its own `sync.Mutex`
around every call on its handle, as the Python client takes its lock, and goroutines
may share it. A call on a shared client waits for the call another goroutine is
making on it, an add or a command for up to 10 s; no message passes through a
`Client`, so the mutex is never on a message's path. `conformance/go/quickstart`
shares one client among eight goroutines that add and close at once.

A `Publication`, `Subscription`, `CommittedLog`, `ClusterSession`, `ClusterService`,
`Recording`, `Replay` or `Image` is
used from one goroutine at a time, as the Rust API's handles are: the client adds no lock to them.
A program with several goroutines gives each its own `Publication` and
`Subscription`. Two handles may be used from two goroutines at once, a client and its
publications and subscriptions among them. `Client.AddDestination` and
`RemoveDestination` are calls on the client, not on the `Publication` they name: they
may run beside that publication's `Offer` or `TryClaim` in another goroutine, but not
beside its `Close` (`spec/c-abi.md`, "Threads"; ADR 0057).

A `ClusterService` changes that for one client. Its `Poll` is a call on its client as
well as on the service: the ABI's poll sends its commands with the client and holds it
for the run of the handler. `Poll` is on every entry's path, so it takes no lock, the
client's mutex among them. So from `client.ClusterService()` until the service's
`Close`, that client is used by the goroutine that polls the service and by no other.
A program whose other goroutines add or command gives them a `Client` of their own,
as `spec/c-abi.md`, "Threads", says for a program in C. A mutex in `Poll` would not
make the client safe to share. A handler that calls its client must reach the ABI,
which refuses the call with `ErrPolling`; behind a mutex that its own poll held, the
same call would stop the goroutine for ever, since a `sync.Mutex` is not taken twice
(ADR 0124, Alternatives). The service's open and its close take the client's mutex,
as a committed log's do, and so do its `Snapshot` and its `Restore`: each sends
commands with the client and waits for the driver (`spec/c-abi.md`, "Threads"; ADR
0149), and the goroutine that polls makes them between its polls ("A service's
snapshot and its start"). A `ClusterSession`'s connect is a call on the client and
takes its mutex; nothing else of a session is.

The table the trampoline reads subscriptions from holds 4,096 subscriptions, committed
logs, cluster sessions and cluster services together: `AddSubscription`,
`CommittedLog`, `ConnectCluster` or `ClusterService` above that returns an
`*Error` with `ErrSubscriptionsFull`, and each `Close` frees a slot. The table is written under a lock when a
subscription is added or closed, never on a message's path, and read with one atomic
load per fragment. The package's own test, `cavalry_test.go`, which
`conformance/go/run.sh` runs with `go test` and which needs no driver, fills the
table to its bound. It checks the refusal past the bound and its message, that a freed
slot is the next one taken, and that the trampoline calls no handler for a slot of 0,
a slot past the table or an empty slot.

### The thread's error

The ABI keeps one error per OS thread: `cavalry_errcode` and `cavalry_errmsg` describe
the last call that failed on the calling thread, and a success clears nothing
(`spec/c-abi.md`, "Error codes"). Go runs a goroutine on whichever OS thread its
scheduler picks, and may run the goroutine's next cgo call on another thread than its
last. A read of the error in a second cgo call, after the call that failed, could then
read another thread's failure, or none. The client never reads the error that way:

- A call that is not a message (`NewClient`, an add, a command, a close, `Fault`,
  `ImageAt`, `Images`) holds the goroutine to its OS thread with `runtime.LockOSThread` from
  before its first ABI call until it returns. The `*Error` it returns is read on the
  thread of the call that failed. The lock nests, so it holds inside a fragment
  handler too. `clients/lint.py` fails a function of `cavalry.go` that reads the
  error through `check` or `lastError` without `runtime.LockOSThread()` and a
  deferred `runtime.UnlockOSThread()` before its first ABI call.
- A per-message call goes through a function of `shim.c`. When the ABI call failed,
  the shim copies the code, the message and the ABI function's name into the one
  `cavalry_go_error_t` the handle keeps, in the same C call, so on the same thread.
  `Publication.Err`, `Subscription.Err` and `CommittedLog.Err` return that copy as an
  `*Error`, kept until the handle's next failure, as the ABI keeps a thread's; they
  return `nil` before the first failure. The copy is bounded by the struct, 48 bytes
  of function name and 512 bytes of message, the size of the ABI's own buffer; it
  allocates nothing, and a call that succeeds copies nothing. `Err` builds the
  `*Error` when it is called.
- `Errcode` and `Errmsg` are the ABI's two functions as they are: they read the
  calling thread's error. They describe the goroutine's own failure in two places
  only. One is inside a fragment handler, where cgo holds the goroutine to the poll's
  thread for the call, as after a `Header.Values` that returned `false`. The other is
  between `runtime.LockOSThread` and `runtime.UnlockOSThread` around both the failing
  call and the read.

One failure of a per-message call is not the ABI's, and is read from no thread: a
count below zero, which the shim refuses before the ABI is called. The shim writes the
handle's kept error itself, with the code `ErrNegative`, the ABI function the call
would have made and its own message ("What it must never do").

### The call-back, by construction

The ABI calls the C trampoline in `shim.c` with the body's address and length and the
frame's header. That function calls the exported Go function `cavalryGoFragment`, a
cgo call-back: Go's runtime switches from the system stack to the goroutine that
called `Poll`, which is what the call costs, and nothing is allocated for it. The Go
trampoline reads the subscription from the table by the index the ABI handed back as
`clientd`, which the C trampoline passes as a `uintptr_t`, never as a pointer, since
Go's stack copier ends the process on a value below 4,096 in a pointer's place. It
makes the body's `[]byte` over the log's bytes with `unsafe.Slice`, no copy and no
allocation, points the subscription's one `Header` at the frame, and calls the
handler inside a function that recovers a panic ("The panic"). By construction, no
object per received message. A committed log's poll has a C trampoline of its own in
`shim.c`. It reads the entry's position from the header with
`cavalry_committed_log_entry_position`, a C call inside the ABI's call-back, and
calls the exported Go function `cavalryGoEntry` with it, so an entry crosses into Go
once, as a fragment does, and the Go side makes no cgo call for the position. Until
card 260 the Go trampoline made that call itself, one cgo call more for each entry,
at what "The call" says one costs.

Each call-back crosses the boundary twice more, in Go's runtime (`cgocallbackg` in
`runtime/cgocall.go`). The runtime first holds the goroutine to the polling thread
for the call-back, since the C frames below it are on that thread's stack: a count on
the thread, not a lock and not a syscall. It then calls `exitsyscall` to take back the
goroutine's P, the runtime's processor, which Go code needs in order to run and which
the poll's cgo call gave up in `entersyscall`. After the handler, `reentersyscall`
gives the P up again for the rest of the poll. A poll of n fragments is therefore one
`entersyscall` and `exitsyscall` pair for the call and n more for the call-backs. A
committed log's poll of n entries is the same: the position is read in C, inside the
call-back, and crosses nothing. The client's own `runtime.LockOSThread` ("The
thread's error") is on none of them.

`exitsyscall` has a fast path and a slow one (`runtime/proc.go`):

- The fast path takes back the P the call gave up, with a compare-and-swap of the P's
  status and one of the goroutine's. It takes no lock and makes no syscall, and it is
  part of the 14 ns of "The call". `entersyscall` stores the two statuses and takes no
  lock either.
- The slow path runs when that P is gone. Go's monitor thread, sysmon, retakes the P
  of a call that is still in C at two of its looks, 20 µs apart at the shortest and
  10 ms apart once sysmon has had nothing to do for a while (`retake`). It does so
  only while the P has goroutines waiting in its run queue, or no other P is idle, or
  sysmon has seen the call for 10 ms. The returning goroutine then takes the
  scheduler's lock, `sched.lock`, to find an idle P. With none, it waits in the
  global run queue while its thread parks, on a futex on Linux and a semaphore on
  macOS, until another thread runs it; inside a call-back the thread is held, so it
  parks until another thread hands it a P (`stoplockedm`). That is a lock, a sleep
  and a wake: two context switches and the wait for a free P, all in that message's
  latency. The retake itself may wake or start a thread to run the P meanwhile, on
  sysmon's thread, not the caller's.

A per-message call returns in nanoseconds, so the slow path needs the OS to stop the
thread inside the ABI for at least one of sysmon's intervals, by preemption or by a
cgroup's CPU throttling, while other goroutines wait for the P. The report's latency
round runs one goroutine with idle Ps, so sysmon leaves the P with the call unless it
has seen the call for 10 ms. Two more steps take `sched.lock` with no message as their
cause: the first cgo call after every P was idle wakes sysmon, once per idle period,
and a call that begins while the collector is stopping the world gives its P to the
collector, once per stop. A call that is not a message waits on the driver for long
enough to take the slow path when other goroutines are runnable; under its
`runtime.LockOSThread` its thread then parks in `stoplockedm` until a P is handed to
it, on the control plane.

The `Header`'s `Values` reads `cavalry_header_values` once per fragment, on the first
call, into the one `cavalry_header_values_t` the subscription keeps, and returns the
`Frame` by value, a struct of nine integers that lives on the caller's stack. Outside
the handler call `Values` returns `false`, since the header is valid for the call
alone. The body's slice is valid for the call alone too: it points into the log,
which the publisher writes over once the subscription's position has moved past it.
Go has no view that can be detached, so a slice kept past the call reads whatever the
log holds later; copy what must outlive the handler.

A cluster session's poll and a cluster service's each have a C trampoline of their
own in `shim.c`. It reads the reply's values or the entry's from the header, with one
ABI call, `cavalry_cluster_reply_values` or `cavalry_cluster_entry_values`, and hands
them to the exported Go function as integers, so the Go side makes no cgo call of its
own for them. The Go function writes them into the one `ClusterReplyValues` or
`ClusterEntryValues` the session or the service keeps, and the handler is handed that
struct's address and, for a service, the service: nothing is allocated. A service's
Go function returns the handler's action to the C trampoline, which passes it to the
ABI with `cavalry_cluster_service_action`, unless it is `ActionContinue`, which the
ABI does with no call. For a service the poll's `clientd` is the address of a small C
struct on the stack of the shim's poll, which holds the table index, the service's
handle and where an aborted entry is told; it is C memory and holds no Go pointer.
The package's own test calls both exported functions as the C trampolines do, and
`clients/generate-test.py` compiles `shim.c` against a stand-in for the ABI and for
the Go side and checks each action.

### The view over a claimed slice, by construction

`publication.Claim` is a `[]byte` over the bytes the ABI reserved, made with
`unsafe.Slice` from the pointer the ABI filled into the one `cavalry_buffer_claim_t`
the publication keeps, no allocation; `Commit`, `Abort` and `Close` set it to `nil`.
A slice kept past the commit points into the log, as a body does.

### The count, measured

The runner's allocation round sends 10,000 messages whose handler only counts and whose
publisher copies one constant, with `runtime.ReadMemStats` read before and after the
round with nothing between, which counts every allocation Go's heap made. On the
laptop: 0 allocations and 0 bytes per message over 9,999 messages, so a message
allocates nothing on either side of the boundary; a `runtime.GC` before the round
and the reads are the round's own cost.

### The latency, measured

The runner's latency round sends 100,000 messages over `cavalry:ipc`, one at a time on
one goroutine. The publisher writes the monotonic clock, `time.Since` a start, into
the claim before its commit, and the handler reads the clock first. On the laptop,
unpinned: p50 83 ns, p99 125 ns, p99.99 3,583 ns (10 samples above it, nearest
rank), max 5,500 ns. That is two cgo calls and one call-back per message
over the ABI's own one-way latency, which `just bench`'s `one_way_32_ffi` row
measures. The laptop's run came before the per-message calls went through `shim.c`,
which adds one C call and one comparison to each. One run with the shim, on a CI
runner (Go 1.24.13, Linux on amd64, unpinned), printed p50 111 ns, p99 210 ns,
p99.99 6,442 ns and max 21,771 ns, and 0 allocations and 0 bytes per message.

### The panic

A panic in the handler must not unwind through the ABI's frames: Go's runtime would
end the process at the first C frame it met. The Go trampoline calls the handler
inside a function that recovers, keeps the first panic's value, counts every one, and
goes on calling the handler for every later fragment of the poll, so that no fragment
is consumed unseen; `Poll` returns the count and a `*HandlerError` once the ABI has
returned, with `Fragments`, `Raised`, the first value as `Cause`, and a message that
says what to do. `Fragments` is the poll's count, −1 when the poll also stopped on a
fault. A committed log's `*HandlerError` has `CommittedLog` true and speaks of entries,
and when `Fragments` is −1 it names the log's `Fault` and `Err`, to read before the
next poll ("The committed log"). The value is kept as it was panicked, an `error`, a
string or anything else, and stays the first when an `error` follows it in the same
poll. A cluster session's handler is held as a subscription's is: every reply the poll
hands over reaches it, and the `*HandlerError`, whose `Cluster` is `"session"`, speaks
of replies and names the session's `Fault` and `Err`.

A cluster service's handler is the one whose failure stops its poll, because what it
returns is read: it is the entry's action. When the handler panics, the client
recovers the panic, keeps its value, and answers `ActionAbort` for the entry, so the
ABI ends the poll there with the entry not taken. `Poll` then returns a
`*HandlerError`, whose `Cluster` is `"service"`: `Fragments` is the count of entries
the poll took before that entry, `Raised` is 1, and `Cause` is the panic's value. A
handler that returns a value that is no action, such as 3, is treated the same way.
The ABI refuses the value, the C trampoline keeps the ABI's error and aborts the
entry, and `Cause` is that `*Error`, with `ErrClusterAction` and a message that names
the value. The next poll hands the aborted entry over again, and returns the error
again until the handler takes it: the service does not skip an entry, since every
member's service must apply the same entries. A reply the failed handling sent is not
sent twice. What the handler changed of its own state before it panicked is the
handler's to guard, which is why it replies first and changes its state last ("The
cluster service"). The runner checks it: a handler that replies and then panics is
handed its entry twice at one position, and the session reads one reply.
`runtime.Goexit` in a handler is not a panic and is not recovered; a program that
calls it from a handler ends the goroutine that called `Poll` inside the ABI, which
the ABI's page does not allow.

## What to read next

- `spec/c-abi.md`: the page the module wraps, function for function.
- `clients/README.md`: how a client is generated and what every client passes.
- `clients/python/README.md`: the first client, whose shape this one copies.
- `conformance/go/`: the runner and its report.
- `docs/decisions/0046-build-the-c-abi-and-the-clients-fourth.md`: the slice this
  client is the fourth feature of.
- `docs/decisions/0124-give-each-client-a-session-object-and-a-service-object-whose-handlers-failure-aborts-its-entry.md`:
  the shape of the cluster session and the cluster service in every client, why a
  failed handler's entry is aborted, and why a service's poll takes no lock.
- `docs/how-to/run-a-cluster.md`: how to start the members a session connects to.
