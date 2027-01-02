# 0226. Judge an open client's driver by a heartbeat that stopped changing

- **Status:** Accepted
- **Date:** 2027-01-01
- **Invariants affected:** 1, 2, 3, 6
- **Supersedes:** none. It amends ADR 0109 in one timeout: the driver timeout of an open
  client moves from the epoch clock to the nano clock. ADR 0109's "Revisit" asked for it.
  It amends `spec/client-protocol.md`, "Liveness and timeouts", and the sentence of
  `spec/command-ring.md` on the clock a producer uses, with no new version: no byte of a
  file moves, and the driver does nothing that it did not do before.

## Context

The driver stores its wall clock in the command ring once a second, the consumer
heartbeat. A client closed with `driver-timeout` when that value was more than 10 s older
than its own wall clock.

A wall clock can be set, and it jumps when a suspended host wakes. After a jump forward of
more than 10 s the heartbeat looks too old until the driver stores the next one, which it
does on its next cycle, within about a millisecond. ADR 0109 knew of that window, called it
short and left it open.

**The window is short, and it is hit often,** because a client looks at the heartbeat as
often as the driver runs its cycle. Work item 285 has the count of 2027-01-01, on a Mac,
with the clock of one cluster member and of the service beside it moved by an hour:

| | |
| --- | --- |
| Steps forward | 152 |
| Member processes that ended, because their own client had closed | 63 |
| Services that closed where the member had not ended | 16, in 56 steps |

No answered entry was lost in them. But somebody had to start each member again, and a
laptop whose lid was closed is such a host.

## Decision

**An open client judges its driver by whether the heartbeat still changes.** Its conductor
keeps the value it saw last, and for how long it has seen it on its own nano clock, which no
step moves. More than the driver timeout, 10 s, is `driver-timeout`. Any other value begins
again at 0, and −1 is `driver-closed` at once.

**One look adds one heartbeat interval, 1 s, at most.** A process that was frozen together
with its driver, as a container can be, finds the old value at its first look and a long
time on its clock. The driver had no chance to store another.

**The first value begins with its age at the connect.** Otherwise a driver that stopped
just before a client came would be given 10 s more.

**Every command uses the conductor's reading.** The ring's producer still checks the
heartbeat's age, and is handed a clock reading that gives the age the conductor has seen.
So the ring refuses a command only when the client is about to close. This half matters by
itself: when a publication, a subscription or a counter is dropped, a refused remove command
has nobody to report it. In a client that stays open, a publication that its program had
closed would then never end for its subscribers.

**A reader that looks once keeps the age:** `connect`, `cavalry doctor`, and a starting
driver that finds no `pid`. It has nothing to compare the value with. It can still be wrong
in the millisecond after a step, and a second try is right.

### When a driver that stopped is found

10 s after its last heartbeat, as before, for a client whose looks are 1 s apart or less.
They are: the conductor is a thread of the client's own, no program drives it, and it parks
for 1 ms at most. On macOS, where a park has been seen to outlive its time, the client's
watch ends one after 300 ms at most (ADR 0177).

A client whose looks are further apart finds it at the eleventh look after the one that
first saw the value, so after eleven times the gap. A client that was itself stopped while
its driver went finds it within the driver timeout of running again.

## Alternatives considered

- **Look a second time before reporting.** A client that finds the heartbeat too old waits
  a little and reports only if the value is still the same. The wait has to outlast a driver
  that is held up, so its length is a guess, and it delays every report that is true.
- **The conductor alone, and not the commands.** It would take every close that the count
  shows. It would also open the case above, a lost remove command in a client that stays
  open.
- **No limit on what one look adds.** One line less. A process that is stopped for more
  than 10 s together with its driver would then close on its first look, as it did before.
  `cavalry run` with a cluster member is such a process.
- **A heartbeat on a clock that does not step.** ADR 0109 has why not: it is a new protocol
  version, with no path for a client of an earlier release.

## Evidence

Each on a Mac on 2027-01-01.

- `crates/cavalry-client/tests/clock_step.rs` plays the driver, so no clock is set. With a
  heartbeat an hour old the client closed with `driver-timeout` before this change. With it
  the client stays open, with a heartbeat an hour old and with one an hour ahead. Its
  keepalives go, a command is answered, and the remove command of a dropped subscription
  arrives.
- The same file holds what must not change: an open client finds a driver that stopped 10 s
  after its last heartbeat, and a client that connects 8 s after it finds it 2 s later. No
  test held the first for an open client.
- The unit test `a_heartbeat_is_as_old_as_the_conductor_has_seen_it_stand` holds the limit
  on what one look adds.
- Two breaks of the second half, each with the conductor mended. With the clock reading of
  every command taken from the wall clock again, the keepalive closes the client. With that
  of the dropped handles alone, the client stays open and the remove command never reaches
  the driver: the lost command of "Decision".

Two clock tests of a cluster of `cavalry run` processes belong to work item 807 and come
with its change, not with this one. On one Mac they ran ten times each with this change and
ten times without it, within half an hour. A test is red when a member's process ends by
itself, or when a service closes and starts again:

| | Without | With |
| --- | --- | --- |
| Tests | 19 red, 1 green | 20 green |
| Steps of an hour forward | 29, since a red test ends early | 40 |
| Members that ended by themselves | 12 | 0 |
| Tests in which a service closed, and its member had not ended | 7 | 0 |

One more run without the change, made before these, was green in both tests, with four steps.
The tests can still fail with the change: with a driver that measures its intervals on the
wall clock, both are red. They step the clock that a member and its service read, and not
the host's own.

On Linux, `clock_step.rs` runs in the gates of every pull request. Of a cluster whose clock
steps this record claims nothing there: what the two tests of work item 807 showed on Linux,
and what they have not shown, is on work item 898.

By reading alone:

- A suspended host, and a container that is frozen. The nano clock is `CLOCK_MONOTONIC` on
  Linux and `CLOCK_UPTIME_RAW` on macOS, and neither counts a suspension (ADR 0109).
- The second try of a command whose two loads of the heartbeat found two values, which
  needs a step back between them.
- The order in which the conductor stores the two words that a command loads: the time
  first and the value after it, with release, so that no command pairs a new value with the
  time the old one stood.

## Consequences

- A step of the host's clock, or a suspend, closes no open client. `cavalry run` with a
  cluster member goes on across one.
- After a step back, a driver that stopped is found after 10 s. Before, it was found later
  by the length of the step.
- A client that was itself stopped while its driver went takes up to 10 s to find it once it
  runs again, where it closed at its first look. Until then it can still take offers that go
  nowhere, as every client does in the first 10 s after its driver stops.
- A client whose conductor hangs no longer learns from a command that its driver is gone. Its
  command ends at the response timeout, 10 s, and the caller is told.
- No message pays for this. The conductor adds two loads and a store to its cycle, and reads
  one clock where it read two. A command adds three loads and reads one clock less.
- ADR 0109 expected the vectors of `spec/command-ring.md` and the rounds of the five clients
  to change. Neither does: no vector holds a heartbeat, and the clients run on the Rust core.
- Nothing counts a step yet. Work item 285 has that, and its finding in `cavalry doctor`.

## References

Work items 898 and 285. ADR 0109, the two clocks. ADR 0155, what a command does that finds
the driver gone. ADR 0177, a client's watch. ADR 0179, what a dropped handle sends.
`spec/client-protocol.md`, "Liveness and timeouts". `spec/command-ring.md`, "Claim, commit
and abort" and "Heartbeat and correlation ids".
