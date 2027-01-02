# cavalry, the Python client

## What this does

A Python package over the C ABI of `spec/c-abi.md`, generated from the committed
header by `clients/generate.py`: `ctypes` loads `libcavalry_ffi` and declares every
function, struct and constant of the header (`cavalry/_abi.py`), and the client's own
code (`cavalry/__init__.py`) gives the handles the forms a Python user expects. A
`Client` is a context manager that closes itself; a `Publication` claims a slice of the
log as a writable `memoryview` or offers `bytes`; a `Subscription` polls with a callable
fragment handler that receives the body as a `memoryview` into the log and the frame's
header; a `Recording` and a `Replay` wrap the driver's archive; a `CommittedLog` is a
service's read of a cluster's committed log beside a member; a `ClusterSession` is a
client's session with a cluster; a `ClusterService` is a cluster's service beside a
member, handed each committed entry and answering the sessions (all three below). Every message the
client sends or receives goes through one `extern "C"` call on the caller's thread, as
the ABI's page promises (ADR 0046's boundary; ADR 0051). The package has no dependency:
`ctypes` is in Python's standard library, and both CI runners carry Python 3 already.

The package loads the library at its first use, `cavalry.Client()`,
`cavalry.library()`, `cavalry.version()` or `cavalry.abi_version()`, and calls
`cavalry_abi_version()` before any other function. A process keeps the first library
that loads. A
library of another ABI version than the header the package was generated from raises
`cavalry.CavalryError` with code `CAVALRY_ERR_ABI_VERSION` and both numbers. In a
checkout, load the library built from the same checkout, or run `just
generate-clients` against the library's header (`spec/c-abi.md`, "Versions and what a
reader rejects"). An installed package loads its own library before it reads
`CAVALRY_FFI_LIBRARY`, so there the remedy is to build the package again after the
library and install that one. Where the package looks for the library, and how the
package a user installs carries one, is "The package" below.

**Which driver it works with.** A client is supported with the driver of its own
release: for 0.1.0, the driver of 0.1.0 (`spec/client-protocol.md`, "Which driver a
client works with"; ADR 0194). Against a driver whose counters file is of another
version, `cavalry.Client()` raises `cavalry.CavalryError` from `cavalry_init`, with
code `CAVALRY_ERR_COUNTERS`, before it sends a command; the message gives both
versions, says which of the two is the older build, and says to stop the driver and
every client of it and start them from one build, the driver first.
`conformance/python/version.py` shows the refusal for a driver of an older build and
for one of a newer build.

### When an image goes

A subscription has one image for each publisher that it reads. When an image goes before
its stream was read to its end, a `subscription.poll` returns −1, and `subscription.fault()` gives the code, the
image's session and the position that was read to. It is a report and no end: the
subscription's other images go on, and so does the program, which polls again.

| Code | What happened |
| --- | --- |
| `CAVALRY_ERR_FAULT_IMAGE_UNREAD`, 124 | messages from the position on were not read: the publication closed, or its publisher went silent, while the program was behind |
| `CAVALRY_ERR_FAULT_IMAGE_END_NOT_SEEN`, 125 | everything up to the position was read, and the end of the stream was not seen, so the publisher may have sent more: its host, its driver or the network went away, it removed this host from its destinations, or it closed and its end did not arrive |

Nothing is raised, so a program that does not look at the result is not told. Each
`subscription.poll` returns one fault at most, so an image that went with no fault was
read to its end once one has returned 0 or more
(`spec/client-protocol.md`, "An image that goes"; ADR 0220).

Of the two, a cluster session's `session.poll` gives only `CAVALRY_ERR_FAULT_IMAGE_UNREAD`:
a leader, or the service beside it, closed its stream or went, and the program had not
read its replies. They are not handed over. The session stays open: poll on, and send
again what has no answer.

### The committed log

A service is a program beside a cluster member that applies the entries the cluster
has committed (`docs/how-to/read-the-committed-log.md`). `client.committed_log(position)`
opens the log of the member on the client's driver at a position, 0 or the
`position()` an earlier run reached, and returns `None` while the driver hosts no
member with a log, so a service started before its member asks again. `log.poll(handler,
fragment_limit)` calls `handler(body, header, position)` for each committed entry, in
order, none at or past the member's commit position; `position` is the entry's
position in the log. It returns the entry count, or −1 when the ABI's poll stopped on
a fault, which `log.fault()` gives as `(code, session_id, position)` until the next
poll. `log.position()` is the position after the last entry delivered, the one a
service keeps for its next start, and `log.commit_position()` the bound of the last
poll. `log.is_ended` says that no poll will deliver another entry: stop reading when
it is true, not when a poll returns 0, then close the log and open another from
`log.position()`. `log.close()` stops the driver's replay and is idempotent; a log
closed after its client is freed, and the driver ends the replay by itself. When the
ABI could not stop the replay, `log.close()` raises `CavalryError` after it has freed
the log, and a second close does nothing. `log.member_id` and `log.recording_id` say
whose log it is (`spec/c-abi.md`, "Functions", committed log; ADR 0070).

An ended log delivered every committed entry it may read only when three things hold:

- `log.failed_at()` is `None`. A position is where the driver's replay of the member's
  recording failed, and no entry from it on was delivered.
- `log.withdrawn_at()` is `None`. A position is where the entries begin that the log
  was not given, because the driver withdrew the replay, 5 s after it ended, before
  the service had read it.
- `log.faulted()` is `None`. A fault, `(code, session_id, position)`, is where this
  client's read of the replay's image, the log's own, stopped: the code is
  `CAVALRY_ERR_FAULT_IMAGE` when a frame of the image failed a check, or when the
  image was gone before this client read it, `CAVALRY_ERR_FAULT_IMAGES_FULL` when
  the image could not join, and `CAVALRY_ERR_FAULT_IMAGE_REFUSED`, with session 0,
  when the driver refused an image of the log's subscription and the log then
  ended, at the replay's end or 5 s after the open, with its image never joined: the refused image may have
  been that one. No entry from the fault on was delivered.

Read the three reports once `log.is_ended` is true. The driver withdraws a replay that
failed as it does any other, so the first two can both be positions:
`log.withdrawn_at()` is then the lower, and the entries from it on, those below
`log.failed_at()` among them, were not delivered. The poll that meets the image's
fault returns −1 once, `log.fault()` answers it until the next poll, and the next poll
returns 0 and clears it there. `log.faulted()` answers it from that poll on, for as
long as the log is held (ADR 0080). `log.withdrawn_at()` is `None` for such a log,
and `log.failed_at()` is a position only when the driver's replay failed as well,
which is then the cause to look at first. In every case what the log delivered ends at `log.position()`.

The handler's exceptions go where a subscription's go ("The exception"): every entry
the ABI delivers reaches the handler, and `poll` raises `HandlerError` once the ABI has
returned, with the poll's result as its `fragments`, the −1 of a fault included. An
entry whose handler call raised was delivered and is not delivered again:
`log.position()` is past it, and past every entry the same poll delivered after it. A
handler cannot stop a poll: the ABI goes on handing it entries up to the fragment
limit. So a service that must apply every entry, in order, does this:

1. The handler catches its own exceptions. When it cannot apply an entry, it keeps
   that entry's `position` and sets a flag.
2. While the flag is set the handler applies nothing and returns at once, for the rest
   of that poll: the poll still hands it the entries after the one that failed.
3. After the poll, the service closes the log and opens a new one at the position it
   kept.

With entries at 0, 96 and 192 and a failure at 96, opening again at `log.position()`
would lose the entry at 96, and applying 192 before opening again at 96 would apply
192 twice. A `fragment_limit` of 1 is the simple form: a poll then delivers at most
one entry, and the service decides after each.

### The cluster session

A cluster session is a client's connection to a cluster: it sends the leader messages,
which the leader appends to the cluster's log, and reads the replies of the service
beside the leader (`spec/cluster.md`, "Sessions"). `client.connect_cluster(members,
response_channel)` opens one and returns a `ClusterSession`. `members` is the members
string the cluster's members were started with (`docs/how-to/run-a-cluster.md`), and
`response_channel` a channel of this host for the cluster's answers,
`cavalry:udp?endpoint=<host>:<port>`. Give each open session a response channel of its
own: two sessions with two clusters on one channel take each other's replies, and nothing
refuses the second
([ADR 0230](../../docs/decisions/0230-give-each-cluster-session-a-response-channel-of-its-own.md)).
The call returns once the leader has opened the
session and waits for that for 20 s at most; it raises `CavalryError` with
`CAVALRY_ERR_CLUSTER_MEMBERS`, `CAVALRY_ERR_CLUSTER_REFUSED`,
`CAVALRY_ERR_CLUSTER_VERSION` or `CAVALRY_ERR_CLUSTER_CONNECT_TIMEOUT`.

`session.offer(message)` sends the leader `bytes` of at most
`session.max_message_length`, and returns the position after the message on the
session's publication to the leader, or a publication's result code below zero:
`cavalry.CLOSED` for a session that is closed, and `cavalry.ERROR` with
`CAVALRY_ERR_TOO_LONG` for a message that is too long. A message taken is on its way to
the leader and is not committed. `session.poll(handler, fragment_limit)` calls
`handler(body, reply)` for each reply: `body` is the reply's payload, a `memoryview`
into the log for the call, and `reply` carries `reply.leadership_term_id`, the term of
the entry the reply answers, and `reply.timestamp`, the cluster's time when its leader
appended that entry, in milliseconds since 1970-01-01T00:00:00Z. The poll returns the
count of replies handed over, or −1 when it stopped on a fault, which `session.fault()`
gives until the next poll. The poll is the session's duty cycle as well: it sends the
keepalive, follows a new leader and closes the session when the cluster says so. Call
it at least every 500 ms.

A reply is no delivery. The terms of the replies a handler is given never fall: a
reply of a term below one already handed over is stale, is passed over, and is counted
in `session.stale_replies()` (ADR 0121). A message whose leader was lost before it
committed is answered by nobody. A program that needs an answer offers again when
none comes.

A missing answer does not say that the message is not in the log. A message sent again
can be there twice, and a service then applies it twice. Give each message an id that
no other message of any client has, and send it again with the same id. The id is part
of the message's own bytes, and of the answer's: no call takes one. When an id comes
again, the service gives its answer again and does not apply the message again.
[`crates/cavalry-client/README.md`](../../crates/cavalry-client/README.md) says which
ids a service keeps.

`session.closed()` is `None` while the session is open, and then the
reason: `"TIMEOUT"`, `"NO LEADER"` or the detail of the cluster's closed event.
`session.leader_member_id()` and `session.leadership_term_id()` say whom the session
sends to. `session.close()` offers the leader a session close for at most 500 ms and
frees the session; it is idempotent. Close a session before its client
(`spec/c-abi.md`, "Functions", cluster session; ADR 0122).

### The cluster service

A cluster's service is the program beside each member that applies the committed
entries and answers the sessions (`spec/cluster.md`, "The service" and "Replies").
`client.cluster_service()` makes one beside the member on the client's driver and
returns a `ClusterService`; it sends nothing. `service.poll(handler, fragment_limit)`
opens the member's log when the member has one, and calls `handler(body, entry,
service)` for each committed entry, in order:

- `body` is a session message's payload, a `memoryview` into the log for the call. It
  is empty for every other entry.
- `entry` carries the entry's values: `entry.type`, one of
  `CAVALRY_CLUSTER_ENTRY_SESSION_MESSAGE`, `_SESSION_OPEN`, `_SESSION_CLOSE`,
  `_NEW_LEADERSHIP_TERM`, `_OTHER`, `_SNAPSHOT` and `_TIMER`, a timer of the program's
  that is due, with its id in `entry.correlation_id`, which is 0 for every other
  entry ("A service's timers", below); `entry.position`;
  `entry.leadership_term_id`;
  `entry.timestamp`, the cluster's time, the one clock a service reads, so that every
  member's service reaches the same state; `entry.session_id`, −1 where the entry has
  no session; `entry.leader_member_id`, for a new leadership term; and
  `entry.timed_out`, for a session close.
  `_SNAPSHOT` is the leader's request for a snapshot: the poll ends after it, and
  the program gives its state to `service.snapshot` before its next poll ("A
  service's snapshot and its start", below).
- `service` is the service that was polled, for `service.reply`,
  `service.schedule_timer` and `service.cancel_timer`.

What the handler returns says what becomes of the entry. `None` or `cavalry.CONTINUE`
takes it, and the poll goes on. `cavalry.BREAK` takes it and ends the poll.
`cavalry.ABORT` leaves it and ends the poll, and the next poll hands it over again.
The poll returns the count of entries taken, or −1 when it stopped, on a fault or at
a client its driver closed, which `service.fault()` gives until the next poll. A poll the ABI refuses before it reads is −1 too, and leaves `service.fault()` as it
was: a poll after the program's own `client.close()` and a poll from inside a
handler of the same service among them.

`service.reply(session_id, message)` answers a session from inside the handler and
returns what became of the reply: `CAVALRY_CLUSTER_REPLY_SENT`;
`CAVALRY_CLUSTER_REPLY_NOT_ANSWERING`, from a service whose member did not lead the
entry's term, which sends nothing and
changes its state all the same; `CAVALRY_CLUSTER_REPLY_RETRY`, when the
session's response channel did not take the reply now, for which the handler returns
`cavalry.ABORT`; `CAVALRY_CLUSTER_REPLY_DROPPED`; `CAVALRY_CLUSTER_REPLY_NO_SESSION`;
or `CAVALRY_CLUSTER_REPLY_TOO_LONG`. Every member's service makes the same calls for
the same entry, and one of them sends: the one beside the leader of the entry's term.
So a handler does this, in this order:

1. It replies. When the reply answers `CAVALRY_CLUSTER_REPLY_RETRY` it returns
   `cavalry.ABORT` and changes nothing.
2. It changes the service's state.
3. It returns.

An entry that was aborted is handed over again, and a reply that an earlier handling
of the same entry sent is not sent twice: the second answers
`CAVALRY_CLUSTER_REPLY_SENT` and sends nothing. A handler that raises, or returns
anything that is no action, has its entry aborted too, and `poll` raises `HandlerError`
("The exception"): an entry is taken only by a handler that finished with it, so
`service.position()`, the position after the last entry taken, never passes an entry
whose handler failed. An action is an `int`. `True` is no action, though it equals 1,
the value of `cavalry.ABORT`: a handler that returns `True` to say that it handled the
entry would otherwise leave the entry at every poll, with nothing raised. `False` and
every other value that is no `int` are no action either.

The service's poll and its close are calls on the client the service was made on
("Threads"). `service.close()` is idempotent; close a service before its client
(`spec/c-abi.md`, "Functions", cluster service; ADR 0123; ADR 0124).
`conformance/python/cluster.py` is a program that runs three services and a session
through every call above.

### A service's timers

A program that must act at a time, a session it gives up on or an order that
expires, asks for a timer. It never reads a clock of its own: every member's
service must reach the same state, and the cluster's time is the one clock they
share. From inside the handler:

- `service.schedule_timer(correlation_id, deadline)` schedules the timer
  `correlation_id`, any int64 the program chooses, for `deadline`, in the cluster's
  time, the clock of `entry.timestamp`, in milliseconds. It returns
  `CAVALRY_CLUSTER_TIMER_SCHEDULED`: the timer is pending with that deadline,
  whether the id was pending before or not. Or it returns
  `CAVALRY_CLUSTER_TIMER_REFUSED`: the service holds its 1,024 pending timers, the
  id is none of them, and nothing changed.
- `service.cancel_timer(correlation_id)` makes the timer pending no more, and
  returns 0, whether it was pending or not.

When the deadline has come, the handler is handed an entry whose `entry.type` is
`CAVALRY_CLUSTER_ENTRY_TIMER` and whose `entry.correlation_id` is the timer's id,
with an empty `body`. Every member's service is handed it once, at one position of
the log, never before its deadline and never after its cancel. `entry.timestamp`
is the leader's clock when it appended the timer's entry, at or after the
deadline: later by as long as the leader's member took to be told of the timer and
to reach it, and by more where the cluster had no leader meanwhile. The handler
is called later again, once the entry is committed and read. A timer that repeats
is scheduled again by the handling of its own entry. A deadline at or before the
entry's time is due at once.

```python
def on_entry(body, entry, service):
    if entry.type == cavalry.CAVALRY_CLUSTER_ENTRY_SESSION_OPEN:
        # Give the session a minute, by the cluster's clock, under an id of its own.
        service.schedule_timer(entry.session_id, entry.timestamp + 60_000)
    elif entry.type == cavalry.CAVALRY_CLUSTER_ENTRY_SESSION_CLOSE:
        service.cancel_timer(entry.session_id)
    elif entry.type == cavalry.CAVALRY_CLUSTER_ENTRY_TIMER:
        expire(entry.correlation_id)   # the program's own: the minute is over
```

The block is a fragment, and nothing runs it: `expire` is the program's own. A whole
program, in Python, which `just conformance` runs, is in [Schedule a timer in a
cluster's service](../../docs/how-to/schedule-a-services-timer.md).

Four rules come with them (`spec/cluster.md`, "The service", "Timers"; ADR 0151;
ADR 0157):

- **Only inside the handler.** The timers are then a function of the entries
  taken, as the program's state is, and the same beside every member. From
  outside the handler both calls return −1, with `CAVALRY_ERR_CLUSTER_NO_ENTRY`
  as `cavalry.library().cavalry_errcode()`. A handler that returns
  `cavalry.ABORT`, or raises, is handed its entry again with every timer as it
  was before that handling. The timers are part of what `service.snapshot`
  writes and `service.restore` reads, with no call of the program's.
- **An id and a deadline are int64.** A value that is no integer raises `TypeError`,
  a `float` such as `entry.timestamp + seconds * 1000.0` and a `bool` among them,
  and an integer
  outside −2^63 to 2^63 − 1 raises `OverflowError`, before the ABI is called:
  `ctypes` would pass such an `int` as its low 64 bits, another timer or a deadline
  long past, and say nothing. Either message names the argument, says what to pass,
  such as `entry.timestamp + round(seconds * 1000)` for a deadline, and names this
  section. Every other integer argument of the package is held to its range as
  well ("What it must never do"). Raised in the handler, it aborts the entry as any exception of the
  handler's does ("The exception").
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
`conformance/python/cluster.py` schedules timers and cancels one beside three
members; what it holds, and what rests on the library's own tests, is in
`conformance/README.md`. The how-to above is the task from its start, with a program
that keeps any number of deadlines behind one timer.

### A service's snapshot and its start

A service's program holds the cluster's state, and a snapshot is that state as the
program's own bytes at one position of the log, the same beside every member. A
service that starts again takes its state from its last snapshot and reads the log
after it, where it would read the log from position 0 (`spec/c-abi.md`, "A service's
snapshot and its start"; ADR 0146; ADR 0149). Three calls, none of them from inside
the handler:

- `service.restore()`, before the first poll, returns `(restored, state)`.
  `CAVALRY_CLUSTER_RESTORED_STATE`: `state` is the program's state as it gave it, as
  `bytes`, a copy the caller owns; the polls read the log from the snapshot's
  position. `CAVALRY_CLUSTER_RESTORED_FROM_START`: `state` is `None`, and the polls
  read from position 0. `CAVALRY_CLUSTER_RESTORED_NO_MEMBER`: `state` is `None`; the
  driver hosts no member with a log yet, and the program calls again before it polls.
- `service.snapshot_due()`, after a poll, is the snapshot's log position when the
  poll ended at the leader's request, an entry whose `type` is
  `CAVALRY_CLUSTER_ENTRY_SNAPSHOT`, and `None` otherwise.
- `service.snapshot(state)`, before the next poll, writes the snapshot and tells the
  member, which lists it. `state` is `bytes`, 1 GiB at the most. It returns `True`,
  or `False` when the member lists one at or past that position already.

So a program's loop is this:

```python
restored, state = service.restore()
while restored == cavalry.CAVALRY_CLUSTER_RESTORED_NO_MEMBER:
    time.sleep(0.001)                  # no member with a log yet: ask again
    restored, state = service.restore()
if state is not None:
    load(state)                        # the program's own: bytes to its state
while running:
    if service.poll(on_entry, 10) < 0:
        report(service.fault())        # the poll stopped: (code, session_id, position)
        break
    if service.snapshot_due() is not None:
        try:
            service.snapshot(dump())   # the program's own: its state to bytes
        except cavalry.CavalryError as failed:
            report(failed)             # nothing committed is lost: poll on, and the
                                       # next request asks again
```

A poll that returns −1 has stopped, and the loop ends on it: code 102,
`CAVALRY_ERR_CLOSED`, is the close of the service's client, which every poll after it
answers again, as when the member's driver has stopped (ADR 0155). A loop that does
not look at what the poll returned polls a stopped driver for ever.

The state must be a function of the entries the handler was handed, and of nothing
else: every member's service gives its own, and a start from any of them must reach
what the others hold. A program that never calls `restore` reads the log from
position 0 at every start, which takes longer as the log grows.

`snapshot` and `restore` wait for the driver with the GIL released and the client's
lock held ("Threads"): a snapshot a second at the most for each step of its own, and
the response timeout, 10 s, for an add or a command that a driver does not answer; a
start for as long as the snapshot's recording takes to play back. Each raises
`CavalryError` with the ABI's code: `CAVALRY_ERR_CLUSTER_NO_SNAPSHOT_DUE`,
`CAVALRY_ERR_CLUSTER_SNAPSHOT_TOO_LONG`, `CAVALRY_ERR_CLUSTER_SNAPSHOT_FAILED` with
the step in the message, `CAVALRY_ERR_CLUSTER_RESTORE_TOO_LATE` once the service has
begun, and `CAVALRY_ERR_POLLING` from inside a handler. After an error of `snapshot`
the snapshot is still due, and the program calls again or polls on.

`snapshot_due` waits for nothing, and releases the GIL as every call that is not a
message's does ("Threads"): beside another Python thread that is busy, the loop above
can wait a switch interval, 5 ms by default, to take the GIL back after each poll. A
program with such a thread has its handler note an entry whose `type` is
`CAVALRY_CLUSTER_ENTRY_SNAPSHOT`, and asks `snapshot_due` after a poll only then.
`conformance/python/snapshot.py` is a program that runs every call above beside
three members, and [Take a snapshot of a service's state](../../docs/how-to/take-a-services-snapshot.md)
is the task from its start.

## What it must never do

- Never run a message through anything but one ABI call: no lock, no `await`, no
  thread, no copy of a fragment into a new array for the handler. `clients/lint.py`
  reads the per-message functions, `try_claim`, `set_reserved_value`, `commit`,
  `abort`, `offer`, a subscription's and a committed log's `poll` and trampoline, a
  cluster session's `offer`, `poll` and trampoline, a cluster service's `poll`, `reply`,
  `schedule_timer`, `cancel_timer` and trampoline, and
  `Header.values` with the `Header` properties that call it, for Python's forms of each (`threading`'s locks,
  `async def`, `await`, `raise`, and building `CavalryError`), in their own bodies and
  in every function of the package they call, such as `_check`; `just lint` fails on
  any of them. The raises on that path are in the two argument readers, `_int64` and
  `_size`, which refuse an integer argument its parameter cannot hold before the ABI
  is called (the next rule); the lint allows each reader its raise for the functions
  the rule names and no other, and none in a trampoline. `Header.values()` is None when the ABI refuses the header's pointer,
  which inside the handler's call it cannot. Otherwise it is the one frame struct the
  header keeps, rewritten by each call, so copy a field out to keep it.
- Never pass the ABI another integer than the caller gave. `ctypes` converts a
  Python `int` that a C parameter cannot hold by keeping its low bits, and says
  nothing: a truncate at `2 ** 64 + 96` would be a truncate at 96, which removes
  all of a recording past its first 96 bytes, and a subscription to stream
  `2 ** 32 + 1001` one to stream 1001. So every integer argument is held to its parameter's range
  before the ABI is called: −2^63 to 2^63 − 1 for an int64 (a position, a
  recording's id, a replay's length and its session, a service's session, the
  reserved value, a timer's id and its deadline), −2^31 to 2^31 − 1 for an int32 (a
  stream id), and 0 to 2^64 − 1, the greatest `size_t`, for a count or a length (a
  fragment limit, a claim's length, an image's index). An integer is an `int`, or
  a value with an `__index__`, such as a numpy integer or an `IntEnum`'s member:
  it is read as the exact `int` it gives, and passed when that is in range, as
  `ctypes` passed it before. A value of the parameter's own `ctypes` type, a
  `ctypes.c_int64` for an int64, is passed as it is, and an object with `ctypes`'
  `_as_parameter_` is read as what that names. Anything else is refused. A
  `float` such as `96.0`, a `str` and `None` were refused by `ctypes` already, and
  still are. A `bool` was passed as 0 or 1 and is now refused: `True` as a position or a length is a
  mistake, as it is no action for a service's handler. Who refuses depends on the
  function, so that a message's path gains no call:
  - An add, a command and every other function that is not per-message: the
    binding's checking type, `_checked` in `_abi.py`, which the generator writes
    from the header's type for each integer parameter. `ctypes` calls it as it
    converts the argument, so the refusal reaches the caller as
    `ctypes.ArgumentError`, with the message after the argument's number.
  - `try_claim`, `set_reserved_value`, the four `poll`s, `reply` and the two calls
    of a timer: the package's readers, `_size` and `_int64`, which raise
    `OverflowError`, or `TypeError` for what is no integer. Each function tests
    its argument in line, a type and two comparisons, and calls its reader only
    for a value that failed the test, so an `int` in range costs no call.

  Every message names the parameter and its range, says to pass an `int` in that
  range, and names this section; a timer's names "A service's timers". Two kinds of
  integer on a message's path are not an argument and have no reader: the length of
  a message offered or replied is the package's own `len` of it, and the action a
  service's handler returned is held to an int32 in the trampoline, where one
  outside it is no action and aborts the entry (the rule on a failed handler,
  below). The generator fails on a per-message function's integer parameter that
  its list, `PER_MESSAGE_INTEGERS`, does not account for, on a reader that is not
  the one for the parameter's C type, and on a line whose test and read, or whose
  `len`, is not in the text of the function at the ABI call's argument; `clients/generate-test.py`
  holds each refusal, through `ctypes` itself for a checking type, and the
  conformance runner makes five such calls through the package, two truncates, two
  purges and an add, against a recording that the replay then reads whole.
- Never raise for an `Offer` code: `try_claim` and `offer` return the position after
  the frame or the code below zero (`cavalry.BACK_PRESSURED`, `NOT_CONNECTED`,
  `ADMIN_ACTION`, `CLOSED`, `MAX_POSITION_EXCEEDED`, `ERROR`), as the ABI does; the
  caller branches, as a Rust caller matches `Offer`. A cluster session's `offer`
  returns the same codes, and a cluster service's `reply` returns its
  `CAVALRY_CLUSTER_REPLY_*` code, `schedule_timer` its `CAVALRY_CLUSTER_TIMER_*`
  code and `cancel_timer` 0, or −1 from outside the handler.
- Never publish bytes the caller did not offer: `offer` takes `bytes`, or a `ctypes`
  `c_char` array such as `ctypes.create_string_buffer(n)`, which a caller may reuse
  across offers. A `str`, a `bytearray`, a `memoryview` or anything else is refused
  by `ctypes` with `ctypes.ArgumentError` before the ABI is called, so nothing is
  published; pass `bytes(view)`, or claim and write into `publication.claim`. A
  cluster session's `offer` and a cluster service's `reply` take the same and refuse
  the same.
- Never let a view or a header outlive its call unnoticed. The views and the header
  point into the log, which is reused and unmapped later. Once the handler returns,
  the trampoline releases `body` and clears the header's pointer, so a kept `body`
  raises `ValueError` when used, and a kept header's `values()` is None (its
  properties raise `AttributeError`). `commit`, `abort` and the publication's `close`,
  which aborts a claim still outstanding, release `publication.claim` in the same way.
  This costs one call per message on each side. A slice of a view,
  or an export of it such as a `numpy.frombuffer` array, is not released and must not
  outlive the call: copy with `bytes(body)`. A handler that still holds an export of
  `body` when it returns makes `poll` raise `HandlerError` with a `BufferError`; an
  export of the claim held across `commit` is left to the caller to drop before the
  next claim. The close zeroes the claim struct too, so `commit`, `abort` and
  `set_reserved_value` after it answer -1 with `CAVALRY_ERR_NO_CLAIM` and the ABI reads
  no freed handle through the struct's `publication` (`spec/c-abi.md`, "Which claim a
  struct names"). A reply's values and an entry's values are no pointer into the
  log: `reply` and `entry` are the one struct the session or the service keeps,
  rewritten for the next reply or entry, so copy a field out to keep it.
- Never read an image that a program kept too long. An `Image` is good until its
  subscription's next `poll` or its `close()`, since the library may free what the image
  reads once its subscription lists other images (`spec/c-abi.md`, "Lifetimes"). After
  that `image.position()` and `image.is_end_of_stream` raise `CavalryError` with
  `CAVALRY_ERR_NULL`, before the ABI is called. Take the image again from
  `subscription.images()` after the `poll`. Its session id, its source and its other
  constants are the object's own copy and stay readable.
- Never let a call the ABI refuses change a claim or a poll (`spec/c-abi.md`, "Calls
  during a claim or a poll"). A `try_claim` while a claim is outstanding returns
  `cavalry.ERROR` with `CAVALRY_ERR_CLAIM_OUTSTANDING`, and `publication.claim` stays
  the outstanding claim's view until its `commit` or `abort` releases it. A `poll`
  from inside a handler of the same subscription returns −1 with
  `CAVALRY_ERR_POLLING`. `subscription.image_count()` returns −1 there, and
  `subscription.images()` and `subscription.image_at_index(i)` raise `CavalryError`
  with that code, where they returned an empty list and `None`: the ABI answers no
  image for a refusal as for an index past the count, so the client asks the count,
  and the count's refusal is the answer. The three answer the same way after the
  subscription's own `close()`, with `CAVALRY_ERR_NULL`. A handler that asks raises
  at that line, as for any exception of its own ("The exception"). The poll in
  progress goes on with its own handler and
  its own count of raises. A committed log's handler is held to the same rule. From
  inside it, a `poll` of the same log, `log.position()` and `log.commit_position()`
  return −1, `log.is_ended` is `False`, `log.failed_at()`, `log.withdrawn_at()` and
  `log.faulted()` are `None`, and `log.fault()` and `log.close()` raise `CavalryError`,
  each with `CAVALRY_ERR_POLLING`, and the log stays open. The `False` and the three
  `None` are refusals there, not answers: read the four after the poll has returned.
  The handler has each entry's own `position`. A cluster session's handler and a
  cluster service's are held to it as well. From inside a session's handler, `offer`
  returns `cavalry.ERROR`, a `poll` of the same session, `leadership_term_id()`,
  `leader_member_id()` and `stale_replies()` return −1, `closed()` is `None`, a
  refusal there, and `fault()` and `close()` raise `CavalryError`, each with
  `CAVALRY_ERR_POLLING`: a handler that answers a reply with a message keeps what it
  needs and offers after the poll has returned. From inside a service's handler, a
  `poll` of the same service, `position()` and `sessions()` return −1, `answers()` is
  `False`, a refusal there, and `fault()` and `close()` raise `CavalryError`. The
  service's poll holds its client too, so every call on that client from inside the
  handler is refused the same way: `client.is_closed` is `False`, a refusal, and an
  add, a command, `client.committed_log`, `client.connect_cluster` and
  `client.cluster_service` raise `CavalryError` with `CAVALRY_ERR_POLLING`. Make them
  after the poll has returned.
- Never drop a fragment and never swallow the user's exception: the ABI's poll
  consumes every fragment it delivers, so every one reaches the handler, once and in
  order, even after a call raised; `poll` raises once the ABI has returned, the one
  raise the per-message path allows ("The exception", below).
- Never take an entry for a cluster service's handler that failed. The handler's
  return value is the entry's action, so the trampoline answers for a handler that
  raised or returned no action: it aborts the entry, the poll ends there, and `poll`
  raises. The entry is handed over again; it is never skipped.
- Never edit a generated file by hand: `just lint` regenerates the package and fails
  when the committed files differ.

## Example

The ten-minute path's program (the README's `cavalry run`, plus the one command that
builds the library from the same checkout), as `conformance/python/quickstart.py` runs
it with its checks:

```sh
cargo build --release -p cavalry --bin cavalry   # the driver
cargo build --release -p cavalry-ffi --lib       # libcavalry_ffi, which the package loads
target/release/cavalry run &                     # one driver per host
PYTHONPATH=clients/python python3 - <<'PY'
import cavalry

with cavalry.Client() as client:                              # the driver at CAVALRY_DIR, or its default
    subscription = client.add_subscription("cavalry:ipc", 1001)
    publication = client.add_publication("cavalry:ipc", 1001)
    received = []

    def on_fragment(body, header):                            # body: a memoryview into the log, for the call
        received.append(int.from_bytes(body[:4], "little"))

    sent = 0
    while sent < 1000:
        result = publication.try_claim(32)                    # the position after the frame, or a code below 0
        if result < 0:
            subscription.poll(on_fragment, 10)                # back-pressured or not yet connected: drain, retry
            continue
        publication.claim[:4] = sent.to_bytes(4, "little")    # write into the log
        publication.commit()
        sent += 1
    while len(received) < 1000:
        subscription.poll(on_fragment, 10)
    assert received == list(range(1000)), "every message once, in order"
    print(f"{len(received)} messages over cavalry:ipc, position {publication.position()}")
PY
kill -TERM $!
```

You will see `1000 messages over cavalry:ipc, position 64000`.

`just conformance` runs this program as written, through
`conformance/python/readme.py`, against the runner's driver, and fails unless it prints
that line within 10 s: change the program or the line, and the run says which.

## The package

A user installs the client from a wheel, the file format of a built Python package. The
wheel is named `cavalry-client`, since the name `cavalry` on PyPI, Python's package
index, is another project's; the import stays `cavalry`. It holds the two generated
files and, beside them, the shared library they load, so a program that uses it needs no
checkout and no Rust toolchain. It does not hold the driver: the driver comes from [its
release file](../../README.md#without-rust), one for each platform, which a release
attaches to its GitHub Release (ADR 0196), or from a checkout. A release publishes a
wheel for each platform to PyPI, and 0.1.0 is the first version to install. PyPI also
lists one development build, version 0.0.0 for Linux on x86-64, published on 2026-11-26
for one reason: PyPI holds a name for nobody until a version is published under it. That
build is not to be installed, and its page there says so.

### Where it runs

| System | The oldest it runs on | The wheel's platform tag |
| --- | --- | --- |
| Linux on x86-64 | glibc 2.28 | `manylinux_2_28_x86_64` |
| macOS on Apple silicon | macOS 11 | `macosx_11_0_arm64` |

glibc is the C library of most Linux systems, and `ldd --version` prints a system's.
2.28 is the floor of every native file of Cavalry, the oldest glibc one is built for
and run on
([ADR 0178](../../docs/decisions/0178-build-every-native-artefact-for-glibc-2-28-in-an-image-of-it-and-run-it-there.md)).
RHEL 8 and its rebuilds, Debian 10, Ubuntu 20.04 and every later release of the three
have it or a newer one. The client needs Python 3.9 and pip 20.3, and the Python
that RHEL 8, Debian 10 and Ubuntu 20.04 install by default is older, 3.6, 3.7 and
3.8, so on those three it needs a newer Python as well. Amazon Linux 2, RHEL 7 and
Ubuntu 18.04 have an older glibc, and nothing of Cavalry is built for them: the
driver does not start there, and the loader's message names `GLIBC_2.28` as not
found. Alpine Linux has
another C library, musl, and no wheel is built for it. Linux on 64-bit ARM is built
and run at the same floor from a checkout, tagged `manylinux_2_28_aarch64`, and CI
does not run it.

The floor is the C library's. What the driver asks of a Linux kernel, and what holds
it on an older one, is in ADR 0178.

### How it is built

Run both commands from the checkout's root:

```sh
cargo build --release -p cavalry-ffi --lib                  # libcavalry_ffi, which the wheel will hold
python3 clients/python/cavalry_package.py target/package    # writes the wheel and prints its path
```

On macOS on Apple silicon the second command prints
`target/package/cavalry_client-0.1.0-py3-none-macosx_11_0_arm64.whl`.

`cavalry_package.py` is the package's build backend, the program a Python installer
calls to build a package (PEP 517), and `pyproject.toml` beside it, the package's
manifest, names it. So an installer builds the same wheel, byte for byte:

```sh
python3 -m pip wheel --no-deps --no-index --wheel-dir target/package clients/python
```

The first way needs Python alone. The second needs pip, which a Python of Debian or
Ubuntu has only with the package `python3-pip`.

Both files are generated, like the rest of the package, and so are `LICENSE` and
`THIRD-PARTY-NOTICES.txt` beside them, copies of the repository's, which the wheel
carries in its `.dist-info` directory. The second holds the notices of the crates the
library is built from
([ADR 0195](../../docs/decisions/0195-freeze-0-1-0s-surfaces-state-what-0-1-x-promises-and-carry-the-linked-crates-notices.md)),
and a wheel is not built without either. The backend uses Python's
standard library alone: the build installs nothing and asks no package index for
anything. Everything the wheel holds but the library is in `clients/python`. The
library it puts in the wheel is the file at `CAVALRY_FFI_LIBRARY` when that is set,
and `target/release/libcavalry_ffi` of the checkout otherwise. A pip before 21.3
builds from a copy of `clients/python`, from which the checkout's `target/` cannot be
reached, so with such a pip set the variable to the library's path. The package has
no source distribution: the library is Rust, and a source distribution would hold
none.

A wheel with a library inside runs on one platform, and the last part of its file
name, the platform tag, says which. The backend reads the tag from the library's own
bytes, never from the machine that builds. A shared library is a Mach-O file on macOS
and an ELF file on Linux, and each format records what the library needs of the
system it is loaded on:

| Library | Tag | Read from |
| --- | --- | --- |
| Mach-O, macOS | `macosx_11_0_arm64` | The least macOS version the file says it runs on, in the part of its header named `LC_BUILD_VERSION`, or `LC_VERSION_MIN_MACOSX` in a file from an older linker, and its CPU. A tag has no third number, and from macOS 11 on an installer knows the tags `macosx_<major>_0` alone, so a least version that a tag cannot say is written as the next that it can: 11.3 as `macosx_12_0`. macOS on Apple silicon begins at 11.0, so a library for it is never tagged older. |
| ELF, Linux | `manylinux_2_28_x86_64` | The newest version of glibc among the versions the file asks its functions in (`GLIBC_2.28` for one that glibc 2.28 added), so the oldest glibc it runs on (PEP 600), and its machine. No tag is older than the floor, `manylinux_2_28`: a library that asks for less is tagged for the floor, since Cavalry runs its packages on nothing older. A library that asks for more keeps what it asks for, so one linked on Ubuntu 24.04 is tagged `manylinux_2_34`, and `just package` refuses it. A version with a third number is written as the next a tag can say, and `GLIBC_ABI_DT_RELR`, which a link with packed relative relocations asks for, as the glibc that first has it, 2.36. |

The two tags are those of the wheels CI builds, on its macOS runner and, in a
container of glibc 2.28, on its Linux runner. The two build commands above, run on a
Linux system as they are, link the library against that system's glibc and tag the
wheel for it or for the floor, whichever is newer. `scripts/floor.sh` runs a command
in the floor's container, so on any Linux with Docker these give the wheel CI builds
([Build a native artefact at the floor](../../docs/how-to/build-a-native-artefact-at-the-floor.md)):

```sh
# ignore: needs Docker, and its first run pulls an image of 556 MB
scripts/floor.sh cargo build --release -p cavalry-ffi --lib
scripts/floor.sh python3 clients/python/cavalry_package.py target/package
```

The wheel is then at `target/floor/package/`, since the container's `target/` is the
checkout's `target/floor/`.

A library the backend has no tag for is refused, with no wheel written: one built
for musl, the C library of Alpine Linux, one for Windows, one for a machine other
than x86-64 and 64-bit ARM, a file that is not a shared library, and one cut short or
without the part the tag is read from. The message says which, and what to build.

### Where the library is found

`cavalry.find_library()` returns the first of these that is a file:

1. `libcavalry_ffi.so`, or `libcavalry_ffi.dylib` on macOS, in the package's own
   directory, beside `__init__.py`. A package installed from a wheel has it there.
2. The path in `CAVALRY_FFI_LIBRARY`, when that is set. A path with no file at it is
   an error, not a reason to look further. A bare name, with no directory in it, is
   returned as it is, for the system's loader to find where it looks for libraries.
3. `target/release/libcavalry_ffi.so`, or `.dylib`, under one of the six directories
   above the package's own, the nearest first. That is where `cargo build --release -p
   cavalry-ffi --lib` writes it in the checkout the package sits in.

The package's own library comes first so that an installed package loads the library
it was built with, whatever the environment it runs in says: a variable left in a
shell cannot give it another one. The package from a checkout holds no library, so
there the variable decides, and then the checkout's build. To run an installed
package over another library, pass the path to the first client the program makes,
`cavalry.Client(library_path=...)`, before any `cavalry.library()`, `cavalry.version()`
or `cavalry.abi_version()`. A process keeps the first library that loads, at the first
of these calls that succeeds, and a path passed after that is not read. A library
refused for its ABI version is not kept, so the next of these calls searches again
and reads the path it is given.

When none of the three is a file, `find_library` raises `cavalry.CavalryError` whose
message names every path it tried, in this order, and what to do: install the package
from a wheel built for this platform, or build the library in the checkout, or set
`CAVALRY_FFI_LIBRARY`.

### How it is installed, and how that is checked

A virtual environment is a directory with a Python of its own and the packages
installed for it alone. These two commands make one and install the wheel into it:

```sh
python3 -m venv /tmp/cavalry-client
/tmp/cavalry-client/bin/python -m pip install --no-index target/package/cavalry_client-*.whl
```

The install needs pip 20.3 or later, the first that knows both tags above; an older
pip says the wheel `is not a supported wheel on this platform`.
`/tmp/cavalry-client/bin/python -m pip --version` prints the environment's.

The Example's program then runs from any directory with `/tmp/cavalry-client/bin/python
- <<'PY'` as its first line, in place of `PYTHONPATH=clients/python python3 - <<'PY'`,
and prints the same line.

`just package` does all of this with a driver of its own
(`scripts/package.sh`, `scripts/package-python.py`), and CI runs it on Linux for every
pull request and every commit on `master`, and on macOS each week at `master`'s head,
and at no other time
([ADR 0182](../../docs/decisions/0182-run-the-macos-gates-each-week-and-not-at-a-release.md)).
Before a release, a Mac runs it in `just pre-release`
([Check a commit before a release](../../docs/how-to/check-a-commit-before-a-release.md)).
On Linux it runs in the floor's container, so it needs Docker: the library and the
driver are linked against glibc 2.28, `scripts/glibc-floor.py` fails either that needs
a newer one, and the install and the example below run on glibc 2.28 with the
image's Python 3.12.
It builds the wheel
through pip and again with the backend run as a program, and fails unless the two are
the same bytes. It checks that the wheel holds the repository's
`THIRD-PARTY-NOTICES.txt` byte for byte, and the library `cargo` built under the tag
that a second reader gives it, `objdump` on Linux, read by `scripts/glibc-floor.py`,
and `otool` on macOS, and on Linux
that the library loads no library but glibc's own and `libgcc_s`, which is what a
`manylinux` tag promises. It installs the wheel into a
new virtual environment in a directory outside the checkout, and runs the Example's program
there with neither `PYTHONPATH` nor `CAVALRY_FFI_LIBRARY` set. It fails unless the
program prints the Example's line and the library the client names is the one inside
the environment. Then it runs a control: the same wheel with the library taken out,
in a second new environment, must fail with the error above. A control that passed
would mean a library could be reached by another path, and the first run would have
proven nothing.

The script does the two halves on their own too. `python3 scripts/package-python.py
wheel <directory>` builds the wheel and checks it as above, with no driver, keeps it in
`<directory>` and prints its SHA-256. `python3 scripts/package-python.py check
<wheel>`, with a driver running, installs a wheel built anywhere, runs the Example's
program and runs the control. The gate runs those steps through `check` itself, so a
change that breaks `check` fails the gate. A wheel is one platform's, so a release
builds one on each platform with `wheel` and runs `check` on each there, on the wheel
it publishes
([ADR 0198](../../docs/decisions/0198-release-from-a-tag-through-one-approval-and-read-every-registry-before-each-publish.md)).

## The runtime's side of the boundary

What `ctypes` does per message, and what `conformance/python/quickstart.py`'s report
measures of it. The figures below are one Linux CI runner's; every CI run prints its
runners'.

### The call

The package opens the library twice, which the loader maps once. The eighteen
per-message functions of `crates/cavalry-ffi/README.md`, a committed log's poll and an
entry's position, a cluster session's offer, its poll and a reply's values, and a
cluster service's poll, an entry's values, its reply, its action and the two calls
of its timers among them, come
through `ctypes.PyDLL`,
which keeps the GIL held across the foreign call, so an offer, a claim, a commit or
abort and a poll's call-backs run with no GIL release and re-acquire pair per message.
`ctypes.CDLL` would release the GIL around each call and take it back in each
call-back, two lock operations per message. Every other function comes through
`ctypes.CDLL`: `cavalry_init`, the adds, the recording and replay commands and the
closes wait on the driver, for up to 10 s on a timeout (`spec/c-abi.md`, "Threads"),
and with the GIL held every other Python thread of the process would stop for that
long, one polling another subscription included. The cost is the pair on each of those
calls, which are not per message. Every per-message function makes one call; `poll`'s
call-backs are the ABI calling the trampoline, not calls of their own. A committed
log's trampoline makes one call of its own per entry,
`cavalry_committed_log_entry_position`, for the position it hands the handler. A
cluster session's trampoline makes one per reply, `cavalry_cluster_reply_values`, and
a cluster service's one per entry, `cavalry_cluster_entry_values`, and a second,
`cavalry_cluster_service_action`, for a handler that returned `BREAK` or `ABORT`. The
runner checks each function's loader.

A cluster service's poll is the one per-message function that can wait for the driver.
It sends commands with the service's client when it opens the member's log, at a
session's opening, where a term's leader changes and at a recording's end, and six
more, its five counters and its publication to its member, in the poll that first
opens the member's log, before that poll's entries (ADR 0168). It waits for each
answer with the GIL held, so every other Python thread of the process stops for that
wait. A driver that refuses one of the six is that poll's −1, after the entries its
handler took are taken, and the service asks again at its first poll a second later,
with no error from a poll between (ADR 0159, ADR 0168). The publication's log is 192
MiB in the driver's directory, every page of it resident, and every service holds it
from that poll on, a program with no timer and no snapshot too; where the directory
has no room for it, the refusal is `CAVALRY_ERR_STORAGE_SPACE`, code 12, and `cavalry
doctor` names it with `driver.log_create_failed`. The driver leaves no file for a log
it could not create, however often it is asked (ADR 0172). What a service tells its
member of its timers, each pending timer again every second among it, is offered and
waits for nothing, a program's first timer too. It holds the GIL all the same, because releasing it would cost
every entry: through `ctypes.CDLL` each call-back takes the GIL back, and beside one
Python thread that computes, a poll of 10 messages then took 5.8 to 6.3 ms at its p99,
the interpreter's switch interval of 5 ms and more, against 4.4 to 4.6 µs with the GIL
held (ADR 0124 has the measurement, on an Apple M5 Pro laptop with Python 3.14.6). The
runner's cluster round reports the waits. On that laptop, in each of 10 runs, 4 of
about 126,200 to 149,800 polls of three services took over 1 ms. The report names the
longest poll alone: in nine of the ten it was the poll in which a service first opened
its member's log, with the six adds in it, 28.1 to 47.5 ms, and in one a later poll
that took one entry, 134.2 ms, which the report does not explain. Before ADR 0168 it
was the poll in which a service's program first scheduled a timer, 24.5 to 34.0 ms.
The round's last 200 messages, each of which schedules one more timer, are among those
polls. A program whose other threads cannot stop for that long runs its service in a
process of its own.

### Threads

Releasing the GIL lets two Python threads be inside the ABI at once, and the ABI runs
one call on a handle at a time (`spec/c-abi.md`, "Threads"). A `Client` takes its own
lock around every call on its handle, never on a message's path, so threads may share
it. A `Publication`, `Subscription`, `Recording`, `Replay`, `Image`, `CommittedLog`
or `ClusterSession`
is used from one thread at a time; give each thread its own. A `CommittedLog`'s open
and close are calls on the client and take its lock; its poll is not. A
`ClusterSession`'s connect is a call on the client and takes its lock; nothing else of
a session is. A `ClusterService`'s poll is a call on its client as well as on the
service, and it is on a message's path, so it takes no lock: from
`client.cluster_service()` until the service's close, that client is used by the
thread that polls the service and by no other. A program whose other threads add or
command gives them a `Client` of their own. The service's open and close take the
client's lock, as a committed log's do, and so do its `snapshot` and its `restore`,
which are made between polls by the thread that polls. `Client.add_destination` and
`remove_destination` are calls on the client, not on the `Publication` they name: they
may run beside that publication's `offer` or `try_claim` in another thread, but not
beside its `close` (`spec/c-abi.md`, "Threads"; ADR 0057).

### The call-back, by construction

For each received message `ctypes` builds the call's argument tuple and a new `int`
for each of the two pointers, the buffer's and the header's; the length is an `int`
too, one CPython keeps cached below 257. The trampoline then builds the view over the
body: a `c_uint8` array at the buffer's address, the `memoryview` over it with the
managed buffer CPython keeps behind a view, and that view cast to the native byte
format. That is seven objects per received message, the runtime's three and the
client's four, each freed before the next fragment, plus whatever `ctypes` makes inside
its own steps, such as finding the array type for the length, which this list does not
count. A committed log's trampoline builds the same seven and makes one ABI call more
per entry, `cavalry_committed_log_entry_position` on the header, with what `ctypes`
makes for a call and the `int` its result comes back as, the handler's third argument.
A cluster session's trampoline and a cluster service's build the same seven and make
one ABI call more per reply or entry, which fills the one struct the object keeps;
the handler is handed that struct, and the service's handler the service itself, a
reference and no new object. Reading a field of the struct gives an `int`.

The client's four cannot be one view kept per subscription, which ADR 0046 asks for
where the runtime allows it: the ABI hands the handler an address, not a term buffer
and an offset into it, and Python has no view whose address can be moved, so each body
needs a view of its own. What can be kept is kept, once per subscription: the
trampoline, the `Header`, its `cavalry_header_values_t` and the one frame struct over
it that every `header.values()` returns. ctypes builds a new object on each read of a
struct field, so the header keeps that one rather than reading the field per call.
Reading the header therefore makes no object of the client's own; each field read
gives an `int`, which CPython builds for a value above 256.

### The view over a claimed slice, by construction

`publication.claim` is a new `memoryview` per claim, built the same four-object way
from the pointer the ABI filled into the one `cavalry_buffer_claim_t` the publication
keeps: Python has no view that can be moved to a new address, so the one object per
publication the card asks for is the struct, and the view is the client's own code's
allocation per sent message, four objects plus the `int` the position comes back as,
recorded here with that reason. `ctypes` also converts each argument of each call into
an object of its own for the call.

### The count, measured

No counter in Python's standard library sees an object made and freed within one
message, so the runner reports net figures. Its allocation round sends 10,000 messages
whose handler only counts and whose publisher writes one constant, with `tracemalloc`
on for that round alone. On a Linux CI runner (Python 3.12.3): `sys.getallocatedblocks`,
read before and after the round with nothing read between, +0.000 live blocks per
message; `tracemalloc`, its own snapshots left out, +0.001 traced blocks and +0.0 bytes
per message, and a peak of 1,084 bytes traced above the round's start. So every object
a message makes is freed before the next, and no more than about 1 KB of them is alive
at once. The objects listed above are the per-message churn behind those net figures.

### The latency, measured

The runner's latency round sends 100,000 messages over `cavalry:ipc`, one at a time on
one thread, with `tracemalloc` off. The publisher writes `perf_counter_ns` into the
claim before its commit, and the handler reads the clock first. On the same runner,
unpinned: p50 1,022 ns, p99 1,503 ns, p99.99 6,342 ns (10 samples above it, nearest
rank), max 23,364 ns. That is the whole path through Python, the claim, the commit, the
poll and the call-back, the release of each view included ("What it must never do").
The bench's `one_way_<body>_ffi` row measures the path through the C ABI alone, with
the publisher and the subscriber pinned on threads of their own
(`docs/how-to/run-the-bench.md`).

### The exception

The trampoline wraps the user's handler in `try`; an exception is kept on the
subscription and the trampoline returns, so no Python frame unwinds through C. The
handler returns nothing the ABI reads, so the ABI's poll goes on delivering up to its
`fragment_limit`, and every fragment it delivers is consumed: the image's position
moves past it. The trampoline therefore calls the handler for every one of them, the
ones after a raise included, so that no message is lost (invariant 1). Once the ABI has
returned, `poll` raises `HandlerError`, with the first exception as its `__cause__`,
the poll's result as `fragments` (the count, or −1 when the poll also stopped on a
fault, which `fault()` reads) and the number of handler calls that raised as `raised`.
An exception that is not an `Exception`, a `KeyboardInterrupt` or a `SystemExit`, is
raised as itself and outranks the others, so Ctrl-C and `sys.exit(2)` in a handler do
what they do anywhere else. The runner checks both: a handler that raises on message 3
of a poll of 10 sees all 10, and a `SystemExit(2)` after a `ValueError` in one poll
comes out as `SystemExit(2)`.

When `poll` raises `HandlerError`, fix the handler. Python prints the first
exception's traceback above the `HandlerError`'s, as `The above exception was the
direct cause of the following exception`, and that traceback ends at the handler's
line that raised. The fragments the poll delivered were all handed to the handler, so
do not poll again to retry them: the next poll reads the fragments after them. A
handler that must not lose a message to its own failure catches its own exceptions and
copies the message with `bytes(body)` to handle later. A committed log's handler, which
must apply its entries in order, does what "The committed log" says instead. For a
committed log the `HandlerError` speaks of entries, and when `fragments` is −1 it names
`log.fault()`, to read before the next poll, and `log.faulted()`, which keeps the
fault of the log's own image. A cluster session's handler is held as a subscription's
is: every reply the poll hands over reaches it, and the `HandlerError`, whose `cluster`
is `"session"`, speaks of replies and names `session.fault()`.

A cluster service's handler is the one whose failure stops its poll, because what it
returns is read: it is the entry's action. When the handler raises, the trampoline
keeps the exception and aborts the entry, so the ABI ends the poll there with the
entry not taken. `poll` then raises `HandlerError`, whose `cluster` is `"service"`:
`fragments` is the count of entries the poll took before that entry, `raised` is 1,
and `__cause__` is the handler's exception. A handler that returns a value that is no
action is treated the same way. The cause is then a `CavalryError` with
`CAVALRY_ERR_CLUSTER_ACTION` that names the value: an `int` that the ABI refused, such
as 3, or an `int` outside int32 or a value that is no `int`, such as `True`, neither
of which the client passes to the ABI. The next poll hands the aborted entry over again, and raises
again until the handler takes it: the service does not skip an entry, since every
member's service must apply the same entries. A reply the failed handling sent is not
sent twice. What the handler changed of its own state before it raised is the
handler's to guard, which is why it replies first and changes its state last ("The
cluster service"). The runner checks it: a handler that replies and then raises is
handed its entry twice at one position, and the session reads one reply.

## What to read next

- `spec/c-abi.md`: the page the package wraps, function for function.
- `clients/README.md`: how a client is generated and what every client passes.
- `conformance/python/`: the runner and its report.
- `docs/decisions/0166-carry-the-native-library-inside-a-clients-package-and-look-for-it-there-first.md`:
  why the wheel holds the library, why the package's own comes before
  `CAVALRY_FFI_LIBRARY`, and why the build uses no packaging tool.
- `docs/decisions/0046-build-the-c-abi-and-the-clients-fourth.md`: the slice this
  client is the second feature of, and what the boundary's three parts are.
- `docs/decisions/0124-give-each-client-a-session-object-and-a-service-object-whose-handlers-failure-aborts-its-entry.md`:
  why a service's handler returns its action, why its failure aborts the entry, and
  why the service's poll holds the GIL and takes no lock.
- `docs/how-to/run-a-cluster.md`: how to start the three members a session connects
  to and a service runs beside.
