# Cavalry, the .NET client

## What this does

A .NET library over the C ABI of `spec/c-abi.md`, generated from the committed header
by `clients/generate.py dotnet`: the namespace `Cavalry`, project
`clients/dotnet/Cavalry.csproj`, reaches the shared library `libcavalry_ffi` through
P/Invoke with the source-generated marshalling (`LibraryImport`, .NET 7 and later;
this library takes .NET 10, the current long-term release, and nothing else: no
package reference, no native shim, no build step beyond `dotnet build`), and gives the
handles the forms a .NET user expects. `Abi` is the binding, a `LibraryImport` per
ABI function and a struct per struct, which refuses a library of another ABI version
when it loads, before any other function; the rest is the client's own code. A
`Client` closes with `Close()` or `using`; a `Publication` claims a slice of the log
as a `Span<byte>` over it or offers a `ReadOnlySpan<byte>`; a `Subscription` polls
with a `FragmentHandler` that receives the body as a `ReadOnlySpan<byte>` into the
log and the frame's `Header`; a `Recording` and a `Replay` wrap the driver's archive; a
`CommittedLog` is a service's read of a cluster's committed log beside a member; a
`ClusterSession` is a client's session with a cluster; a `ClusterService` is a
cluster's service beside a member, handed each committed entry and answering the
sessions (all three below).
Every message the client sends or receives goes through one `extern "C"` call on the
caller's thread, as the ABI's page promises (ADR 0046's boundary; ADR 0051). The
handler receives a buffer it must not keep, and `TryClaim` and `Offer` return a
position or a code below zero.

The source-generated marshalling is the card's choice over the runtime's
(`DllImport`): a `LibraryImport` is compiled to a stub at build time, so the call
needs no IL stub generated at run time and nothing the compiler cannot see, and a
blittable parameter, a handle as `nint`, a struct by `ref`, a function pointer, a
byte pointer, is passed as it is, copied nowhere (ADR 0046, the .NET client). The
cost is the .NET release: 7 brought `LibraryImport`, and this library takes 10, the
long-term release that holds it.

**Which driver it works with.** A client is supported with the driver of its own
release: for 0.1.0, the driver of 0.1.0 (`spec/client-protocol.md`, "Which driver a
client works with"; ADR 0194). Against a driver whose counters file is of another
version, `new Client()` throws `CavalryException` from `cavalry_init`, whose `Code` is
`Abi.ERR_COUNTERS`, before it sends a command; the message gives both versions, says
which of the two is the older build, and says to stop the driver and every client of
it and start them from one build, the driver first. `conformance/dotnet/Version` shows
the refusal for a driver of an older build and for one of a newer build.

### When an image goes

A subscription has one image for each publisher that it reads. When an image goes before
its stream was read to its end, a `subscription.Poll` returns −1, and `subscription.GetFault()` gives the code, the
image's session and the position that was read to. It is a report and no end: the
subscription's other images go on, and so does the program, which polls again.

| Code | What happened |
| --- | --- |
| `Abi.ERR_FAULT_IMAGE_UNREAD`, 124 | messages from the position on were not read: the publication closed, or its publisher went silent, while the program was behind |
| `Abi.ERR_FAULT_IMAGE_END_NOT_SEEN`, 125 | everything up to the position was read, and the end of the stream was not seen, so the publisher may have sent more: its host, its driver or the network went away, it removed this host from its destinations, or it closed and its end did not arrive |

Nothing is thrown, so a program that does not look at the result is not told. Each
`subscription.Poll` returns one fault at most, so an image that went with no fault was
read to its end once one has returned 0 or more
(`spec/client-protocol.md`, "An image that goes"; ADR 0220).

Of the two, a cluster session's `session.Poll` gives only `Abi.ERR_FAULT_IMAGE_UNREAD`:
a leader, or the service beside it, closed its stream or went, and the program had not
read its replies. They are not handed over. The session stays open: poll on, and send
again what has no answer.

### The committed log

A service is a program beside a cluster member that applies the entries the cluster
has committed (`docs/how-to/read-the-committed-log.md`). `client.CommittedLog(position)`
opens the log of the member on the client's driver at a position, 0 or the
`Position()` an earlier run reached, and returns `null` while the driver hosts no
member with a log, so a service started before its member asks again. `log.Poll(handler,
fragmentLimit)` calls the `EntryHandler`, `handler(body, header, position)`, for each
committed entry, in order, none at or past the member's commit position; `position` is
the entry's position in the log. It returns the entry count, or −1 when the ABI's poll
stopped on a fault, which `log.GetFault()` gives, its `Code`, `SessionId` and
`Position`, until the next poll. `log.Position()` is the position after the last entry
delivered, the one a service keeps for its next start, and `log.CommitPosition()` the
bound of the last poll. `log.IsEnded()` says that no poll will deliver another entry:
stop reading when it is true, not when a poll returns 0, then close the log and open
another from `log.Position()`. `log.Close()`, or `using`, stops the driver's replay and
is idempotent; a log closed after its client is freed, and the driver ends the replay
by itself. When the ABI could not stop the replay, `log.Close()` throws
`CavalryException` after it has freed the log, and a second close does nothing.
`log.MemberId` and `log.RecordingId` say whose log it is (`spec/c-abi.md`,
"Functions", committed log; ADR 0070).

An ended log delivered every committed entry it may read only when three things hold:

- `log.FailedAt()` is `null`. A position is where the driver's replay of the member's
  recording failed, and no entry from it on was delivered.
- `log.WithdrawnAt()` is `null`. A position is where the entries begin that the log
  was not given, because the driver withdrew the replay, 5 s after it ended, before
  the service had read it.
- `log.Faulted()` is `null`. A `Subscription.Fault` is where this client's read of the
  replay's image, the log's own, stopped: its `Code` is `Abi.ERR_FAULT_IMAGE` when a
  frame of the image failed a check, or when the image was gone before this client
  read it, `Abi.ERR_FAULT_IMAGES_FULL` when the image could not join, and
  `Abi.ERR_FAULT_IMAGE_REFUSED`, with session 0, when the driver refused an image of
  the log's subscription and the log then ended, at the replay's end or 5 s after the open, with its
  image never joined: the refused image may have been that one. No entry from the
  fault on was delivered.

Read the three reports once `log.IsEnded()` is true. The driver withdraws a replay
that failed as it does any other, so the first two can both be positions:
`log.WithdrawnAt()` is then the lower, and the entries from it on, those below
`log.FailedAt()` among them, were not delivered. The poll that meets the image's fault
returns −1 once, `log.GetFault()` answers it until the next poll, and the next poll
returns 0 and clears it there. `log.Faulted()` answers it from that poll on, for as
long as the log is held (ADR 0080). `log.WithdrawnAt()` is `null` for such a log, and
`log.FailedAt()` is a position only when the driver's replay failed as well, which is
then the cause to look at first. In every case what the log delivered ends at `log.Position()`.

A committed log has an `UnmanagedCallersOnly` trampoline of its own, as a subscription
has. A handler's exception goes where a subscription's goes ("The exception"): every
entry the ABI delivers reaches the handler, and `Poll` throws `HandlerException` once
the ABI has returned, with the poll's result as its `Fragments`, the −1 of a fault
included. An entry whose handler call threw was delivered and is not delivered again:
`log.Position()` is past it, and past every entry the same poll delivered after it. A
handler cannot stop a poll: the ABI goes on handing it entries up to the fragment
limit. So a service that must apply every entry, in order, does this:

1. The handler catches its own exceptions. When it cannot apply an entry, it keeps
   that entry's `position` and sets a flag.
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
responseChannel)` opens one and returns a `ClusterSession`. `members` is the members
string the cluster's members were started with (`docs/how-to/run-a-cluster.md`), and
`responseChannel` a channel of this host for the cluster's answers,
`cavalry:udp?endpoint=<host>:<port>`. Give each open session a response channel of its
own: two sessions with two clusters on one channel take each other's replies, and nothing
refuses the second
([ADR 0230](../../docs/decisions/0230-give-each-cluster-session-a-response-channel-of-its-own.md)).
The call returns once the leader has opened the
session and waits for that for 20 s at most; it throws `CavalryException` with
`Abi.ERR_CLUSTER_MEMBERS`, `ERR_CLUSTER_REFUSED`, `ERR_CLUSTER_VERSION` or
`ERR_CLUSTER_CONNECT_TIMEOUT`.

`session.Offer(message)` sends the leader a `ReadOnlySpan<byte>` of at most
`session.MaxMessageLength` bytes, and returns the position after the message on the
session's publication to the leader, or a publication's result code below zero:
`Abi.PUBLICATION_CLOSED` for a session that is closed, and `Abi.PUBLICATION_ERROR`,
with `Abi.ERR_TOO_LONG` as `Abi.Errcode()`, for a message that is too long. A message
taken is on its way to the leader and is not committed. `session.Poll(handler,
fragmentLimit)` calls `handler(body, reply)` for each reply: `body` is the reply's
payload, a `ReadOnlySpan<byte>` into the log for the call, and `reply` is a
`ClusterReplyValues` with `reply.LeadershipTermId`, the term of the entry the reply
answers, and `reply.Timestamp`, the cluster's time when its leader appended that
entry, in milliseconds since 1970-01-01T00:00:00Z. `reply` is the one object the
session keeps, over a struct filled for each reply, so copy a value out to keep it.
The poll returns the count of replies handed over, or −1 when it stopped on a fault,
which `session.GetFault()` gives until the next poll. The poll is the session's duty
cycle as well: it sends the keepalive, follows a new leader and closes the session
when the cluster says so. Call it at least every 500 ms.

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

`session.Closed()` is `null` while the session is open, and then the
reason: `"TIMEOUT"`, `"NO LEADER"` or the detail of the cluster's closed event.
`session.LeaderMemberId()` and `session.LeadershipTermId()` say whom the session
sends to, and `session.SessionId` is the id the leader gave it. `session.Close()`
offers the leader a session close for at most 500 ms and frees the session; it is
idempotent, and a `ClusterSession` is an `IDisposable`. Close a session before its
client (`spec/c-abi.md`, "Functions", cluster session; ADR 0122).

### The cluster service

A cluster's service is the program beside each member that applies the committed
entries and answers the sessions (`spec/cluster.md`, "The service" and "Replies").
`client.ClusterService()` makes one beside the member on the client's driver and
returns a `ClusterService`; it sends nothing. `service.Poll(handler, fragmentLimit)`
opens the member's log when the member has one, and calls `handler(body, entry,
service)` for each committed entry, in order:

- `body` is a session message's payload, a `ReadOnlySpan<byte>` into the log for the
  call. It is empty for every other entry.
- `entry` is a `ClusterEntryValues`: `entry.Type`, one of
  `Abi.CLUSTER_ENTRY_SESSION_MESSAGE`, `_SESSION_OPEN`, `_SESSION_CLOSE`,
  `_NEW_LEADERSHIP_TERM`, `_OTHER`, `_SNAPSHOT` and `_TIMER`, a timer of the program's
  that is due, with its id in `entry.CorrelationId`, which is 0 for every other
  entry ("A service's timers", below); `entry.Position`;
  `entry.LeadershipTermId`;
  `entry.Timestamp`, the cluster's time, the one clock a service reads, so that every
  member's service reaches the same state; `entry.SessionId`, −1 where the entry has
  no session; `entry.LeaderMemberId`, for a new leadership term; and `entry.TimedOut`,
  for a session close. It is the one object the service keeps, over a struct filled
  for each entry, so copy a value out to keep it.
  `_SNAPSHOT` is the leader's request for a snapshot: the poll ends after it, and
  the program gives its state to `service.Snapshot` before its next poll ("A
  service's snapshot and its start", below).
- `service` is the service that was polled, for `service.Reply`,
  `service.ScheduleTimer` and `service.CancelTimer`.

What the handler returns says what becomes of the entry. `Abi.ACTION_CONTINUE` takes
it, and the poll goes on. `Abi.ACTION_BREAK` takes it and ends the poll.
`Abi.ACTION_ABORT` leaves it and ends the poll, and the next poll hands it over again.
The poll returns the count of entries taken, or −1 when it stopped, on a fault or at
a client its driver closed, which `service.GetFault()` gives until the next poll. A
poll with a client its driver closed, as when the member's driver has stopped, is −1
with `Abi.ERR_CLOSED` as the fault's code, at every poll, so a program's loop ends on
it (ADR 0155). A poll the ABI refuses before it reads is −1 too, and leaves
`service.GetFault()` as it was: a poll after the program's own `client.Close()` and a
poll from inside a handler of the same service among them.

`service.Reply(sessionId, message)` answers a session from inside the handler and
returns what became of the reply: `Abi.CLUSTER_REPLY_SENT`;
`CLUSTER_REPLY_NOT_ANSWERING`, from a service whose member did not lead the entry's
term, which sends nothing and
changes its state all the same; `CLUSTER_REPLY_RETRY`, when the session's response
channel did not take the reply now, for which the handler returns `Abi.ACTION_ABORT`;
`CLUSTER_REPLY_DROPPED`; `CLUSTER_REPLY_NO_SESSION`; or `CLUSTER_REPLY_TOO_LONG`. Every
member's service makes the same calls for the same entry, and one of them sends: the
one beside the leader of the entry's term. So a handler does this, in this order:

1. It replies. When the reply answers `CLUSTER_REPLY_RETRY` it returns
   `Abi.ACTION_ABORT` and changes nothing.
2. It changes the service's state.
3. It returns.

An entry that was aborted is handed over again, and a reply that an earlier handling
of the same entry sent is not sent twice: the second answers `CLUSTER_REPLY_SENT` and
sends nothing. A handler that throws, or returns a value that is no action, has its
entry aborted too, and `Poll` throws `HandlerException` ("The exception"): an entry is
taken only by a handler that finished with it, so `service.Position()`, the position
after the last entry taken, never passes an entry whose handler failed.

The service's `Poll` and its `Close` are calls on the client the service was made on
("Threads"). `service.Close()` is idempotent, and a `ClusterService` is an
`IDisposable`; close a service before its client (`spec/c-abi.md`, "Functions",
cluster service; ADR 0123; ADR 0124). `conformance/dotnet/Cluster/Program.cs` is a
program that runs three services and a session through every call above.

### A service's timers

A program that must act at a time, a session it gives up on or an order that
expires, asks for a timer. It never reads a clock of its own: every member's
service must reach the same state, and the cluster's time is the one clock they
share. From inside the handler:

- `service.ScheduleTimer(correlationId, deadline)` schedules the timer
  `correlationId`, any `long` the program chooses, for `deadline`, in the cluster's
  time, the clock of `entry.Timestamp`, in milliseconds. It returns
  `Abi.CLUSTER_TIMER_SCHEDULED`: the timer is pending with that deadline, whether
  the id was pending before or not. Or it returns `Abi.CLUSTER_TIMER_REFUSED`: the
  service holds its 1,024 pending timers, the id is none of them, and nothing
  changed.
- `service.CancelTimer(correlationId)` makes the timer pending no more, and returns
  0, whether it was pending or not.

When the deadline has come, the handler is handed an entry whose `entry.Type` is
`Abi.CLUSTER_ENTRY_TIMER` and whose `entry.CorrelationId` is the timer's id, with
an empty `body`. Every member's service is handed it once, at one position of the
log, never before its deadline and never after its cancel. `entry.Timestamp` is
the leader's clock when it appended the timer's entry, at or after the deadline:
later by as long as the leader's member took to be told of the timer and to reach
it, and by more where the cluster had no leader meanwhile. The handler is called
later again, once the entry is committed and read. A timer that repeats is
scheduled again by the handling of its own entry. A deadline at or before the
entry's time is due at once.

```csharp
static int OnEntry(ReadOnlySpan<byte> body, ClusterEntryValues entry, ClusterService service)
{
    switch (entry.Type)
    {
        case Abi.CLUSTER_ENTRY_SESSION_OPEN:
            // Give the session a minute, by the cluster's clock, under an id of its own.
            service.ScheduleTimer(entry.SessionId, entry.Timestamp + 60_000);
            break;
        case Abi.CLUSTER_ENTRY_SESSION_CLOSE:
            service.CancelTimer(entry.SessionId);
            break;
        case Abi.CLUSTER_ENTRY_TIMER:
            Expire(entry.CorrelationId); // the program's own: the minute is over
            break;
    }
    return Abi.ACTION_CONTINUE;
}
```

The block is a fragment, and nothing runs it: `Expire` is the program's own. A whole
program, in Python, which `just conformance` runs, is in [Schedule a timer in a
cluster's service](../../docs/how-to/schedule-a-services-timer.md).

Three rules come with them (`spec/cluster.md`, "The service", "Timers"; ADR 0151;
ADR 0157). An id and a deadline are `long`, which is the ABI's own type, so the
compiler holds what the Python and the Node clients check at the call.

- **Only inside the handler.** The timers are then a function of the entries
  taken, as the program's state is, and the same beside every member. From
  outside the handler both calls return −1, with `Abi.ERR_CLUSTER_NO_ENTRY` as
  `Abi.Errcode()`. A handler that returns `Abi.ACTION_ABORT`, or throws, is handed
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

Both calls are one ABI call each, which allocates nothing and waits for nothing.
What they changed is told to the service's member by the poll, once the handler
has taken the entry. That poll sends the driver no command for it, a program's
first timer included: the service added its counters and its publication to its
member when it first opened its member's log ("The call"; ADR 0168).
`conformance/dotnet/Cluster` schedules timers and cancels one beside three
members; what it holds, and what rests on the library's own tests, is in
`conformance/README.md`.

### A service's snapshot and its start

A service's program holds the cluster's state, and a snapshot is that state as the
program's own bytes at one position of the log, the same beside every member. A
service that starts again takes its state from its last snapshot and reads the log
after it, where it would read the log from position 0 (`spec/c-abi.md`, "A service's
snapshot and its start"; ADR 0146; ADR 0149). Three calls, none of them from inside
the handler:

- `service.Restore()`, before the first poll, returns `(Restored, State)`. With
  `Abi.CLUSTER_RESTORED_STATE`, `State` is the program's state as it gave it, a
  `byte[]` that is a copy the caller owns; the polls read the log from the
  snapshot's position. With `Abi.CLUSTER_RESTORED_FROM_START`, `State` is null, and
  the polls read from position 0. With `Abi.CLUSTER_RESTORED_NO_MEMBER`, `State` is
  null; the driver hosts no member with a log yet, and the program calls again
  before it polls.
- `service.SnapshotDue()`, after a poll, is the snapshot's log position when the
  poll ended at the leader's request, an entry whose `Type` is
  `Abi.CLUSTER_ENTRY_SNAPSHOT`, and null otherwise.
- `service.Snapshot(state)`, before the next poll, writes the snapshot and tells the
  member, which lists it. `state` is a `ReadOnlySpan<byte>`, 1 GiB at the most. It
  returns `true`, or `false` when the member lists one at or past that position already.

So a program's loop is this:

```csharp
(int restored, byte[]? state) = service.Restore();
while (restored == Abi.CLUSTER_RESTORED_NO_MEMBER)
{
    Thread.Sleep(1);                 // no member with a log yet: ask again
    (restored, state) = service.Restore();
}
if (state != null)
{
    Load(state);                     // the program's own: bytes to its state
}
while (running)
{
    if (service.Poll(OnEntry, 10) < 0)
    {
        Report(service.GetFault());      // the poll stopped: the fault's code says on what
        break;
    }
    if (service.SnapshotDue() != null)
    {
        try
        {
            service.Snapshot(Dump());    // the program's own: its state to bytes
        }
        catch (CavalryException failed)
        {
            Report(failed);              // nothing committed is lost: poll on, and the
        }                                // next request asks again
    }
}
```

A poll that returns −1 has stopped, and the loop ends on it: code 102,
`Abi.ERR_CLOSED`, is the close of the service's client, which every poll after it
answers again, as when the member's driver has stopped (ADR 0155). A loop that does
not look at what the poll returned polls a stopped driver for ever.

The state must be a function of the entries the handler was handed, and of nothing
else: every member's service gives its own, and a start from any of them must reach
what the others hold. A program that never calls `Restore` reads the log from
position 0 at every start, which takes longer as the log grows.

`Snapshot` and `Restore` wait for the driver under the client's lock: a second at the
most for each step of a snapshot's own, the response timeout, 10 s, for an add or a
command that a driver does not answer, and for as long as the snapshot's recording
takes to play back at a start. Each throws `CavalryException` with the ABI's code:
`Abi.ERR_CLUSTER_NO_SNAPSHOT_DUE`, `Abi.ERR_CLUSTER_SNAPSHOT_TOO_LONG`,
`Abi.ERR_CLUSTER_SNAPSHOT_FAILED` with the step in the message,
`Abi.ERR_CLUSTER_RESTORE_TOO_LATE` once the service has begun, and `Abi.ERR_POLLING`
from inside a handler. After an exception of `Snapshot` the snapshot is still due, and
the program calls again or polls on. `conformance/dotnet/Snapshot/Program.cs` is a
program that runs every call above beside three members.

## What it must never do

- Never run a message through anything but one ABI call: no lock, no `lock`
  statement, no wait, no task, no thread, no copy of a fragment into a new array for
  the handler. `clients/lint.py` reads the per-message members of `Publication`,
  `Subscription`, `CommittedLog`, `ClusterSession`, `ClusterService` and `Header`, the
  claim, its span, the reserved value, the commit, the abort, the offer, a session's
  offer and a service's reply and the schedule and the cancel of its timers, each poll, the header's nine getters, the getters of a
  reply's values and of an entry's, and each
  trampoline that calls a handler, for C#'s forms of each: `lock`, `Monitor`, `Mutex`, `Semaphore`,
  `SpinLock` and the other waits of `System.Threading`, `async`, `await`, `Task`,
  `ValueTask`, `.Wait(`, `.Result`, `Thread.Sleep`, a thread started, `throw`, `new`,
  and an interpolated string. An exception is built on the path after an ABI call only
  by a poll, once its ABI call has returned: the `HandlerException` it throws, and in a
  service's poll the `CavalryException` for a value that is no action; a `Span<byte>` or
  `ReadOnlySpan<byte>` made with `new` over bytes the ABI handed over is a view, on the
  stack, not an allocation; and `Header`'s guard, `Ensure`, throws for a getter
  called outside its handler call, before the ABI is reached. The reader of a count,
  `Abi.Negative`, throws for one below zero: the lint allows a call of it by the claim
  and the four polls, which it names, on a line before the member's ABI call (the
  next rule). A call of it by another per-message member, by a trampoline, or not
  before the ABI call is a finding. The lint reads a member's own text for its ABI
  call, `Abi.cavalry_*`. `just lint` fails on any other throw or exception, and on any
  other of the forms above, in the member's own body or in a method of the package it
  calls.
- Never pass the ABI another count than the caller gave
  ([ADR 0164](../../docs/decisions/0164-refuse-a-count-below-zero-in-the-go-the-jvm-and-the-dotnet-client-before-the-abi-is-called.md)).
  The ABI takes a count or a length as a `size_t`, and the client's members take an
  `int`, as a span's `Length` is one: an `int` below zero, cast to `nuint` for the
  ABI, is a count near 2^64. `TryClaim(-1)` would be a claim of 2^64 − 1 bytes, which
  the ABI refuses with a length the caller never gave, and `Poll(handler, -1)` a poll
  with no limit. So `TryClaim`, each of the four `Poll`s and `ImageAt` test their
  `int` in line, and one below zero throws `ArgumentOutOfRangeException` before the
  ABI is called. The exception names the parameter as the member names it, `length`,
  `fragmentLimit` or `index`, and its message the range, the value given, what to
  pass and this section. A count from 0 costs the one comparison and no call. A
  limit below zero is refused, and not read as a poll that takes nothing: a poll
  loop that takes nothing for ever would say nothing. An `int` and a `long` that the ABI takes as
  an int32 or an int64, a stream id, a position, a timer's id, are held to their
  type by the compiler. `clients/generate-test.py` holds the test in each member,
  and the conformance runner makes three of the refusals through the built library: a
  claim, a subscription's poll and the image at an index.
- Never throw for an `Offer` code: `TryClaim` and `Offer` return the position after
  the frame or the code below zero (`Abi.PUBLICATION_NOT_CONNECTED`,
  `PUBLICATION_BACK_PRESSURED`, `PUBLICATION_ADMIN_ACTION`, `PUBLICATION_CLOSED`,
  `PUBLICATION_MAX_POSITION_EXCEEDED`, `PUBLICATION_ERROR`), as the ABI does; the
  caller branches. A cluster session's `Offer` returns the same codes, and a cluster
  service's `Reply` returns its `Abi.CLUSTER_REPLY_*` code, `ScheduleTimer` its
  `Abi.CLUSTER_TIMER_*` code and `CancelTimer` 0, or −1 from outside the handler.
- Never write into a received body: the handler's `body` is a `ReadOnlySpan<byte>`, so
  the compiler refuses a write, which is what the log allows, since the subscriber maps
  it read-only and a write through it would end the process.
- Never swallow the handler's exception, or a fragment: a fragment handler that throws
  keeps every later fragment of that poll reaching the handler, and `Poll` throws a
  `HandlerException` once the ABI has returned, with the first exception as its inner
  exception and the counts. An exception must not unwind through the ABI's frames,
  where the runtime would end the process, so the trampoline catches every one.
- Never take an entry for a cluster service's handler that failed. The handler's
  return value is the entry's action, so the method the trampoline calls answers for a
  handler that threw, with `Abi.ACTION_ABORT`, and aborts an entry whose action the
  ABI refused: the poll ends there, and `Poll` throws. The entry is handed over again;
  it is never skipped.
- Never lose a handle the ABI keeps open. Every close frees its handle, whatever it
  returns, so `Close()` forgets the handle once the ABI's close has returned. The one
  exception is a close that the ABI refuses with `Abi.ERR_POLLING`, which frees
  nothing and leaves the handle open (`spec/c-abi.md`, "Calls during a claim or a
  poll"). The ABI refuses three kinds of close. The first is the close of a
  subscription, of a committed log, of a cluster session or of a cluster service from
  inside a handler of its own poll. The second is a cluster service's close from
  inside the handler of another service whose poll holds its client. The third is a
  `Client`'s close from inside the handler of a cluster service whose poll holds that
  client. `Close()` then throws `CavalryException` and keeps the handle, so that the
  program can still use the handle, and close it, after the poll has returned. A call
  after a close hands the ABI a null handle, as the Python and Go clients do, and the
  ABI refuses it with `Abi.ERR_NULL`: a poll answers -1, a claim
  `PUBLICATION_ERROR`, never a delivery and never a frame. The close clears the claim
  struct too, so `Commit`, `Abort` and `SetReservedValue` after it answer -1 with
  `Abi.ERR_NO_CLAIM` and the ABI reads no freed handle through the struct's
  `publication` (`spec/c-abi.md`, "Which claim a struct names").
- Never read an image that a program kept too long. An `Image` is good until its
  subscription's next `Poll` or its `Close()`, since the library may free what the image
  reads once its subscription lists other images (`spec/c-abi.md`, "Lifetimes"). After
  that `image.Position()` and `image.IsEndOfStream()` throw `CavalryException` with
  `Abi.ERR_NULL`, before the ABI is called. Take the image again from
  `subscription.Images()` after the `Poll`. Its session id, its source and its other
  constants are the object's own copy and stay readable.
- Never read a refusal as an answer. A `Poll` from inside a handler of the same
  subscription returns −1 with `Abi.ERR_POLLING`, and the poll in progress goes on.
  `subscription.ImageCount()` returns −1 there, and `subscription.Images()` and
  `subscription.ImageAt(i)` throw `CavalryException` with that code, where `Images`
  threw `ArgumentOutOfRangeException` for a capacity of −1 and `ImageAt` returned
  `null`: the ABI answers no image for a refusal as for an index past the count, so
  the client asks the count, and the count's refusal is the answer. The three answer
  the same way after the subscription's own `Close()`, with `Abi.ERR_NULL`. A handler
  that asks throws at that line, as for any exception of its own ("The exception"). A
  committed log's handler is held to the same rule. From inside it, a `Poll` of the
  same log, `log.Position()` and `log.CommitPosition()` return −1, `log.IsEnded()` is
  `false`, `log.FailedAt()`, `log.WithdrawnAt()` and `log.Faulted()` are `null`, and
  `log.GetFault()` and `log.Close()` throw `CavalryException`, each with
  `Abi.ERR_POLLING`, and the log stays open. The `false` and the three `null` are
  refusals there, not answers: read the four after the poll has returned. The handler
  has each entry's own `position`. A cluster session's handler and a cluster
  service's are held to it as well. From inside a session's handler, `Offer` returns
  `Abi.PUBLICATION_ERROR`, a `Poll` of the same session, `LeadershipTermId()`,
  `LeaderMemberId()` and `StaleReplies()` return −1, `Closed()` is `null`, a refusal
  there, and `GetFault()` and `Close()` throw `CavalryException`, each with
  `Abi.ERR_POLLING`: a handler that answers a reply with a message keeps what it needs
  and offers after the poll has returned. From inside a service's handler, a `Poll` of
  the same service, `Position()` and `Sessions()` return −1, `Answers()` is `false`, a
  refusal there, and `GetFault()` and `Close()` throw `CavalryException`. The
  service's poll holds its client too, so every call on that client from inside the
  handler is refused the same way: `client.IsClosed()` is `false`, a refusal,
  `client.Closed()` is −1, and an add, a command, `client.CommittedLog`,
  `client.ConnectCluster`, `client.ClusterService` and `client.Close()` throw
  `CavalryException` with `Abi.ERR_POLLING`. A refused `client.Close()` frees nothing,
  and the client stays open. Make these calls after the poll has returned.
- Never edit a generated file by hand: `just lint` regenerates the library and fails
  when the committed files differ. `example/Program.cs` and `example/Example.csproj`
  are the files written by hand, and the program is this README's.

## Example

The ten-minute path's program (the README's `cavalry run`, the command that builds
the library from the same checkout, and `dotnet run`), as
`conformance/dotnet/Quickstart` runs it with its checks. The program is
`clients/dotnet/example/Program.cs`; `conformance/dotnet/Readme` checks that this page
shows that file and that it prints the line below:

```sh
cargo build --release -p cavalry --bin cavalry   # the driver
cargo build --release -p cavalry-ffi --lib       # libcavalry_ffi, which Abi loads
target/release/cavalry run &                     # one driver per host
dotnet run --project clients/dotnet/example      # builds the library and the program, then runs it
kill -TERM $!
```

```csharp
using System.Buffers.Binary;
using Cavalry;

int[] received = new int[1000];
int count = 0;
using Client client = new(); // the driver at CAVALRY_DIR, or its default
Subscription subscription = client.AddSubscription("cavalry:ipc", 1001);
Publication publication = client.AddPublication("cavalry:ipc", 1001);
FragmentHandler onFragment = (body, header) => // body: a span over the log, for the call
    received[count++] = BinaryPrimitives.ReadInt32LittleEndian(body);
for (int sent = 0; sent < 1000;)
{
    if (publication.TryClaim(32) < 0) // the position after the frame, or a code below 0
    {
        subscription.Poll(onFragment, 10); // back-pressured or not yet connected: drain, retry
        continue;
    }
    BinaryPrimitives.WriteInt32LittleEndian(publication.Claim, sent); // write into the log
    publication.Commit();
    sent++;
}
while (count < 1000)
{
    subscription.Poll(onFragment, 10);
}
for (int i = 0; i < 1000; i++)
{
    if (received[i] != i)
    {
        throw new InvalidOperationException("every message once, in order");
    }
}
Console.WriteLine($"{count} messages over cavalry:ipc, position {publication.Position()}");
```

You will see `1000 messages over cavalry:ipc, position 64000`.

## The package

A program adds the client as a NuGet package, the file format of a built .NET library,
named `AppShapes.Cavalry`. It holds the client's assembly, `Cavalry.dll`, and beside it
the shared library that assembly loads, under `runtimes/<rid>/native/`. A runtime
identifier (RID), such as `linux-x64` or `osx-arm64`, names a platform: .NET copies a
package's library for the platform a program runs on into the program's own output, and
lists that directory among the places native libraries are looked for. So a program that
uses the package needs no checkout and no Rust toolchain. The package does not hold the
driver: the driver comes from [its release file](../../README.md#without-rust), one for
each platform, which a release attaches to its GitHub Release (ADR 0196), or from a
checkout. A release publishes the package to nuget.org, and the first version there is
0.1.0.

### Where it runs

| System | RID | The oldest it runs on |
| --- | --- | --- |
| Linux on x86-64 | `linux-x64` | glibc 2.28 |
| macOS on Apple silicon | `osx-arm64` | macOS 11 |

glibc is the C library of most Linux systems, and `ldd --version` prints a system's.
2.28 is the floor of every native file of Cavalry
([ADR 0178](../../docs/decisions/0178-build-every-native-artefact-for-glibc-2-28-in-an-image-of-it-and-run-it-there.md)):
RHEL 8, Debian 10, Ubuntu 20.04 and every later release of the three have it or a
newer one. A RID says nothing of glibc, so nothing in the package states the floor:
this table does. The client needs .NET 10, whose own list of the systems it runs on is
Microsoft's. A system without ICU, the library .NET reads cultures from, runs .NET with
`DOTNET_SYSTEM_GLOBALIZATION_INVARIANT=1`, and the client reads no culture.

### How it is built

Run both commands from the checkout's root. On macOS on Apple silicon:

```sh
cargo build --release -p cavalry-ffi --lib       # libcavalry_ffi, which the package will hold
dotnet pack clients/dotnet/Cavalry.csproj -c Release -o target/package \
    -p:CavalryNativeLibrary="$PWD/target/release/libcavalry_ffi.dylib" -p:CavalryRid=osx-arm64 \
    -p:CavalryNotices="$PWD/THIRD-PARTY-NOTICES.txt"
```

On Linux on x86-64, the library is `libcavalry_ffi.so` and the RID `linux-x64`. The
second command prints `Successfully created package` and the path of
`target/package/AppShapes.Cavalry.0.1.0.nupkg`. `CavalryNativeLibrary` names the
library to put in the package and `CavalryRid` the platform it is for, and the pack
refuses the first without the second. `CavalryNotices` names the repository's
`THIRD-PARTY-NOTICES.txt`, the notices of the crates the library is built from, which
the package carries at its root
([ADR 0195](../../docs/decisions/0195-freeze-0-1-0s-surfaces-state-what-0-1-x-promises-and-carry-the-linked-crates-notices.md)),
and the pack refuses to run without it. Packed without `CavalryNativeLibrary` and
`CavalryRid`, or `CavalryNatives` below, the package holds no library, and a program
that adds it fails with the error below. The package's version is the workspace's, the version every client is
released at. Its licence is
Apache-2.0, given as an SPDX expression, and it carries this page as its README.

A release's package holds the library of both platforms the table above names, each
built on its own platform. `CavalryNatives` names a directory holding each platform's
library under `<rid>/`, such as `linux-x64/libcavalry_ffi.so` and
`osx-arm64/libcavalry_ffi.dylib`, and puts each at `runtimes/<rid>/native/`. `python3
scripts/package-dotnet.py gather <natives> <directory>` packs that way, and refuses a
directory without both. `python3 scripts/package-dotnet.py check <nupkg>`, with a
driver running, restores the package into a new project and runs the example on the
platform it runs on, and then the same package without its libraries, which must
fail. The release runs `check` on each platform before it publishes the package
([ADR 0198](../../docs/decisions/0198-release-from-a-tag-through-one-approval-and-read-every-registry-before-each-publish.md)).

### Where the library is found

`Abi.FindLibrary` looks in three places, in order, and loads the first library it
finds:

1. The directories the runtime lists for native libraries. A program that added the
   package has the package's library there, under its own
   `bin/<configuration>/net10.0/runtimes/<rid>/native/`. Only those directories are
   looked in, never the system loader's path, so a library of the same name elsewhere
   on the host is not loaded by mistake.
2. `CAVALRY_FFI_LIBRARY`, when it is set: a path, or a bare name with no directory in
   it, which the system loader finds. A path with no file at it is an error, not a
   reason to look further.
3. `target/release/libcavalry_ffi` of a checkout, found by walking up from the
   directory `Cavalry.dll` was loaded from, which is how the Example finds the library
   `cargo` built.

The package comes first so that a program that added it loads the library it was
built with, whatever its environment says: a `CAVALRY_FFI_LIBRARY` left in a shell by
work in a checkout would otherwise give it another build of the library, and the ABI
version check passes two builds of one version
([ADR 0166](../../docs/decisions/0166-carry-the-native-library-inside-a-clients-package-and-look-for-it-there-first.md)).
The cost: a program that added the package cannot load another library through the
variable, and the .NET client has no other way to name one yet.
When no place holds a library, the `CavalryException` from `FindLibrary` names every
path it tried, in order, and what to do.

### How it is installed, and how that is checked

A NuGet source can be a folder. In a new console project outside the checkout, the
first command writes the project a `nuget.config`, which names nuget.org, and adds the
folder the package was written to as a second source; the second command adds the
package, which only the folder holds. Replace the path with the checkout's:

```sh
dotnet new nugetconfig && dotnet nuget add source /path/to/cavalry/target/package --name cavalry
dotnet add package AppShapes.Cavalry --version 0.1.0
```

The Example's `Program.cs` then runs in that project with `dotnet run`, against a
driver started with `cavalry run`, and prints the same line. NuGet keeps a package it
has restored in its cache, `~/.nuget/packages`, by name and version: after a new pack
of the same version, run `dotnet nuget locals all --clear`, or the project restores
the old one.

`just package` does all of this with a driver of its own (`scripts/package.sh`,
`scripts/package-dotnet.py`), after the Python client's package. CI runs it on Linux
for every pull request and every commit on `master`, and on macOS each week at
`master`'s head, and at no other time
([ADR 0182](../../docs/decisions/0182-run-the-macos-gates-each-week-and-not-at-a-release.md)).
Before a release, a Mac runs it in `just pre-release`
([Check a commit before a release](../../docs/how-to/check-a-commit-before-a-release.md)).
On Linux it runs in the floor's container, glibc 2.28, with the runner's own
.NET SDK mounted there (`scripts/floor.sh`, its tool roots). The script packs a copy of
`clients/dotnet`, without its build output and its example, with the library `cargo`
built and the RID read from that library's own header, never from the machine that
packs. It fails unless the package holds that library byte for byte under
`runtimes/<rid>/native/`, with `lib/net10.0/Cavalry.dll`, this page,
`THIRD-PARTY-NOTICES.txt` byte for byte, and a manifest
that gives the name, the version and the licence. It packs twice more. With
`CavalryNatives` naming a directory that holds the same library under `<rid>/`, as the
release packs, the package must hold the same library at the same place. With none of
`CavalryNativeLibrary`, `CavalryRid` and `CavalryNatives`, the package must hold
nothing under `runtimes/`. Then it runs `check` on the first package. It restores the
package into a new project in a directory outside the checkout from the folder alone,
with a `nuget.config` that clears every other source and a package directory of its
own, and runs the Example's program there without `CAVALRY_FFI_LIBRARY`. It fails
unless the program prints the Example's line. A second program prints the library the
client loads with `CAVALRY_FFI_LIBRARY` set to a copy of the package's own library,
taken out of the package into a directory of its own, and it must be the one under
the project's own `runtimes/<rid>/native/`. Then it runs a control: a copy of the same
package with every file under `runtimes/` taken out, restored into a second new
project, must fail with the error above. The control is made from the package the
first project ran, not packed again, so the package that passed is the package that
was checked. A control that passed would mean a library could be reached by another
path, and the first run would have proven nothing. Last, the control's project runs
again with `CAVALRY_FFI_LIBRARY` set to a path where there is no file, and must fail
with the error that names that path, not look for a library anywhere else.

`python3 scripts/package-dotnet.py check <nupkg>` is the steps from the restore on,
on a package packed anywhere. The gate runs them through `check` itself, so a change
that breaks `check` fails the gate. The release runs `check` on each platform, on the
package `gather` packed.

## The runtime's side of the boundary

What P/Invoke does per message, and what `conformance/dotnet/Quickstart`'s report
measures of it. The figures below are one run's, on the laptop (.NET 10.0.9, SDK
10.0.301, macOS 26.6 on arm64, unpinned); every CI run prints its runners'.

### The call

Each per-message method is one call through a `LibraryImport` stub the compiler
generated at build time, with its arguments as they are: the handle as the `nint` the
ABI returned, the claim struct as a `ref` to the one `cavalry_buffer_claim_t` the
publication keeps, which the stub pins for the call and copies nowhere, the offered
bytes as the address of the span's first byte, pinned by `fixed` for the call. No
marshalling code runs, since every parameter is blittable; no IL stub is made at run
time.

What the runtime does around the call: it moves the thread from cooperative to
preemptive mode before the call, one store, so that a collection need not wait for
the call, and back after it, one store and one check of whether a collection asked
the threads to stop; when one did, the thread waits in that check until the
collection ends, the one wait the runtime can add to a crossing. No lock and no
system call otherwise; the runtime frees nothing later for a call, since a call
allocates nothing. A call costs 0.8 ns on this laptop for a function that
returns at once (`cavalry_abi_version`, 5,000,000 calls after 100,000 that warm the
compiler). An add, a command or a close waits on the driver for up to 10 s
(`spec/c-abi.md`, "Threads"); the thread blocks in the call. `client.ConnectCluster`
waits until the leader has opened the session, 20 s at most.

A cluster service's `Poll` is the one per-message method that can wait for the driver.
It sends commands with the service's client when it opens the member's log, at a
session's opening, where a term's leader changes and at a recording's end, and six
more, its five counters and its publication to its member, in the poll that first
opens the member's log, before that poll's entries (ADR 0168). It waits for each
answer in the call, as an add does; a session message costs no command. A driver that
refuses one of the six is that poll's −1, after the entries its handler took are
taken, and the service asks again at its first poll a second later, with no error from
a poll between (ADR 0159, ADR 0168). The publication's log is 192 MiB in the driver's
directory, every page of it resident, and every service holds it from that poll on, a
program with no timer and no snapshot too; where the directory has no room for it, the
refusal is `Abi.ERR_STORAGE_SPACE`, code 12, and `cavalry doctor` names it with
`driver.log_create_failed`. The driver leaves no file for a log it could not create,
however often it is asked (ADR 0172). What a service tells its member of its timers,
each pending timer again every second among it, is offered and waits for nothing, a
program's first timer too. The runner's cluster round reports the waits. On this
laptop (Apple M5 Pro, .NET 10.0.9), in each of 10 runs, 5 of about 8,000 to 9,200
polls of three services took over 1 ms. The report names the longest poll alone: in
every run it was the poll in which a service first opened its member's log, with the
six adds in it, 29.0 to 33.0 ms. Before ADR 0168 it was the poll in which a service's
program first scheduled a timer, 23.8 to 36.9 ms. The round sleeps 1 ms between its
duty cycles, the shortest sleep `Thread.Sleep` makes, so it counts fewer polls than
another client's round, which sleeps 200 µs.

### Threads

A `Client`'s methods hold the client's lock, a `System.Threading.Lock`, so threads may
share one: an add, a command or a close holds it for its one ABI call, which the ABI
serialises anyway, and the lock is never on a message's path. A `Publication`, a
`Subscription` or a `CommittedLog` and its `Header` are used from one thread at a time, the ABI's rule
for every handle; a program with several threads gives each its own, as the Rust
API's are used. `Client.AddDestination` and `RemoveDestination` are calls on the
client, not on the `Publication` they name: they may run beside that publication's
`Offer` or `TryClaim` in another thread, but not beside its `Close` or `Dispose`
(`spec/c-abi.md`, "Threads"; ADR 0057). A `ClusterSession` and a `ClusterService` are
used from one thread at a time too.

A `ClusterService` changes what holds for one client. Its `Poll` is a call on its
client as well as on the service: the ABI's poll sends its commands with the client
and holds it for the run of the handler. `Poll` is on every entry's path, so it takes
no lock: it reads the client's handle through a property that takes none. So from
`client.ClusterService()` until the service's `Close()`, that client is used by the
thread that polls the service and by no other. A program whose other threads add or
command gives them a `Client` of their own, as `spec/c-abi.md`, "Threads", says for a
program in C. The lock would be on a message's path, where another thread's add could
hold it for up to 10 s (ADR 0124, Alternatives). The service's open and its close
take the client's lock, as a committed log's do, and so do its `Snapshot` and its
`Restore`, which the thread that polls makes between polls: each sends commands with
the client and waits for the driver. A `ClusterSession`'s connect is a
call on the client and takes its lock; nothing else of a session is.

The ABI's error, `Abi.Errcode()` and `Abi.Errmsg()`, is per operating-system thread,
and a .NET thread, a pool thread included, is one operating-system thread for its
life, so the error waits as long as the program likes. This library reads it on the
line after the call that failed, and a program reads it the same way after a
`PUBLICATION_ERROR` from `TryClaim` or `Offer`; an `await` between the call and the
read may resume on another thread, whose error is another one. Read the error first.

### The call-back, by construction

The ABI calls the one trampoline, a static method marked `UnmanagedCallersOnly`
whose address the poll passes as the handler, with the body's address and length and
the frame's header, and with the `clientd` the poll handed it: the subscription's
`GCHandle`, allocated once with the subscription and freed by its close. The
runtime's reverse P/Invoke moves the thread from preemptive to cooperative mode, one
store and the same check for a collection in progress, and the trampoline reads the
subscription back from the handle, one lookup in the handle table and one cast, no
allocation, then calls `Subscription.Deliver`, which makes a `ReadOnlySpan<byte>` over
the log's bytes, a struct on the stack, no copy and no allocation, points the
subscription's one `Header` at the frame and calls the handler, a delegate
invocation, inside a `try`/`catch (Exception)` ("The exception"). A committed log's
trampoline does the same through `CommittedLog.Deliver`, which makes one call more
per entry before the handler: `cavalry_committed_log_entry_position` on the header,
for the position it hands the handler, a `long`, no object. By construction, no
object per received message. There is no one view per subscription reused across
messages, as the card asked: a span is made per fragment, on the stack, which costs
nothing a collection would see.

The `Header`'s getters read `cavalry_header_values` once per fragment, on the first
getter, into the one struct the subscription keeps, pinned for that call, and return
the field as a primitive, no object. Outside the handler call every getter throws
`InvalidOperationException`, since the header is valid for the call alone. The body's
span is valid for the call alone too: it points into the log, which the publisher
writes over once the subscription's position has moved past it. A span cannot leave
the handler, since a `ReadOnlySpan<byte>` lives on the stack and the compiler refuses
to store it in a field or capture it; what must outlive the handler is copied out.

A cluster session's trampoline and a cluster service's make the body's span in the
same way, and one ABI call more for each reply or entry, `cavalry_cluster_reply_values`
or `cavalry_cluster_entry_values`, which fills the one struct the session's
`ClusterReplyValues` or the service's `ClusterEntryValues` holds, pinned for that
call. The handler is handed that object, whose properties read a field as a
primitive, and a service's handler the service itself: no object is made for them. A
service's trampoline then makes one ABI call more for a handler that returned
`Abi.ACTION_BREAK` or `Abi.ACTION_ABORT`, `cavalry_cluster_service_action`;
`Abi.ACTION_CONTINUE` makes none. An entry that is no session's message has an empty
body: the ABI's address for it is 1, and the span made there has a length of 0, so
nothing is read through it.

### The view over a claimed slice, by construction

`publication.Claim` is a `Span<byte>` over the bytes the ABI reserved, made on each
read of the property from the address and length the ABI filled into the one
`cavalry_buffer_claim_t` the publication keeps, a struct on the stack, no allocation;
`Commit`, `Abort` and `Close` leave it empty. A span cannot be kept past the commit,
as a body cannot leave its handler.

### The count, measured

The runner's allocation round sends 10,000 messages whose handler only counts and whose
publisher copies one constant, with the thread's allocated bytes read from
`GC.GetAllocatedBytesForCurrentThread` before and after the round with nothing
between, which counts every object the thread allocated, freed or not. On the laptop:
0.0 bytes per message over 9,999, so a message allocates nothing on either side of the
boundary; and 0 collections during the round.

### The latency, measured

The runner's latency round sends 100,000 messages over `cavalry:ipc`, one at a time on
one thread. The publisher writes `Stopwatch.GetTimestamp()` into the claim before its
commit, and the handler reads the clock first. On the laptop, unpinned: p50 42 ns, p99
125 ns, p99.99 1,166 ns (10 samples above it, nearest rank), max 87,458 ns. That is two calls and one call-back per message over the ABI's own one-way
latency, which `just bench`'s `one_way_32_ffi` row measures. The round warms nothing
first, so it holds the compiler's work on the first messages, from the first tier
through the second, each replacement installed as the method is next called; a
program that has run for long measures the ABI's tail plus the transitions of "The
call".

### The exception

An exception in the handler must not unwind through the ABI's frames: an exception
that leaves an `UnmanagedCallersOnly` method ends the process. `Subscription.Deliver`
calls the handler inside a `try`/`catch (Exception)`, keeps the first exception,
counts every one, and goes on calling the handler for every later fragment of the
poll, so that no fragment is consumed unseen; `Poll` throws `HandlerException` once
the ABI has returned, with `Fragments`, `Raised`, the first exception as its
`InnerException`, and a message that says what to do. `Fragments` is the poll's
result: the count, or −1 when the poll also stopped on a fault, which `GetFault()`
reads. A committed log's `HandlerException` has `CommittedLog` true and speaks of
entries, and when `Fragments` is −1 it names `log.GetFault()`, to read before the next
poll ("The committed log"). The exception is kept as thrown and stays the first when
another follows it in the same poll. A cluster session's handler is held as a
subscription's is: every reply the poll hands over reaches it, and the
`HandlerException`, whose `Cluster` is `"session"`, speaks of replies and names
`session.GetFault()`.

A cluster service's handler is the one whose failure stops its poll, because what it
returns is read: it is the entry's action. When the handler throws,
`ClusterService.Deliver` keeps the exception and answers `Abi.ACTION_ABORT` for the
entry, so the ABI ends the poll there with the entry not taken. `Poll` then throws
`HandlerException`, whose `Cluster` is `"service"`: `Fragments` is the count of
entries the poll took before that entry, `Raised` is 1, and the inner exception is
what the handler threw. A handler that returns a value that is no action, such as 3,
is treated the same way. The ABI refuses the value, `Deliver` reads the thread's
error where the call failed and aborts the entry, and the inner exception is a
`CavalryException` with `Abi.ERR_CLUSTER_ACTION` and the ABI's message, which names
the value. The next poll hands the aborted entry over again, and throws again until
the handler takes it: the service does not skip an entry, since every member's
service must apply the same entries. A reply the failed handling sent is not sent
twice. What the handler changed of its own state before it threw is the handler's to
guard, which is why it replies first and changes its state last ("The cluster
service"). The runner checks it: a handler that replies and then throws is handed its
entry twice at one position, and the session reads one reply.

## What to read next

- `spec/c-abi.md`: the page the library wraps, function for function.
- `clients/README.md`: how a client is generated and what every client passes.
- `clients/python/README.md`: the first client, whose shape this one copies.
- `conformance/dotnet/`: the runner and its report.
- `docs/decisions/0046-build-the-c-abi-and-the-clients-fourth.md`: the slice this
  client is the sixth feature of.
- `docs/decisions/0124-give-each-client-a-session-object-and-a-service-object-whose-handlers-failure-aborts-its-entry.md`:
  the shape of the cluster session and the cluster service in every client, why a
  failed handler's entry is aborted, and why a service's poll takes no lock.
- `docs/how-to/run-a-cluster.md`: how to start the members a session connects to.
