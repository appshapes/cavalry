# 0240. Give up no client that was not heard

- **Status:** Accepted
- **Date:** 2027-01-02
- **Invariants affected:** 1, 3, 4
- **Supersedes:** ADR 0018 on one point: that a late commit never leaves a record behind
  the head, which does not hold with two producers ("What this does not mend"). ADR 0230
  on one point, the time in its rule 4: 40 s and not 20 s ("What it costs"). The rest of
  both stands. Amends `spec/command-ring.md` within its version 1, "Unblocking",
  `spec/client-protocol.md` within its version 11, "Liveness and timeouts", and
  `spec/cluster.md`, "Sessions" and "The log". No layout changes, and nothing that a client
  stores or loads.

## Context

Every client of a host sends its commands through one ring, and its keepalives with them.
The driver reads the ring in order. When a client is killed between claiming a command and
committing it, the driver stands at that claim until it unblocks it, after 10 s. A client
is given up after 10 s as well.

So the other clients' time ran out first. They live, and their keepalives lay in the ring
behind the dead claim. **One client that was killed at the wrong moment ended every client
of its host** (work item 956). In the test that showed it, the three clients of a driver
were all given up at second 16.6, 9.6 s after one of them was killed.

A claim can be left in a second way. The client moved the tail and was killed before it
stored its claim word. The driver finds a 0 there and cannot tell where that claim ends
until another one stands behind it. So it writes nothing.

## Decision

**The driver gives up no client that it may not have heard.** When a client's time is out,
it notes the tail of the ring for that client, once. It gives the client up when it has read
to there. A command of the client that it reads before that begins the client's time again.

Two cases need no wait, since nothing that will be read lies in the ring:

- **Nothing was sent.** The claim at the head is older than 10 s, and every word from the
  head to the tail is 0. Without this, a host whose last client was killed before its claim
  word would keep that client for good.
- **The ring is corrupt,** and read no more.

**Claims that were left at one moment cost one timeout together.** The unblock began to
count anew at each claim, so forty dead claims cost 400 s. A container that is stopped leaves
such claims, and the ring has room for over 40,000 of them. The driver now keeps a mark: the
tail when it first found something unread, and its clock then. Every claim below the mark is
at least that old. A claim above it is not unblocked with them.

**No padding reaches past the mark.** The unblock used to pad a gap up to the next word that
was not 0. So behind a dead claim it could cover the place of a client that lives and had moved
the tail a moment before. That client lost its command, or stored it behind the head as below,
and it had never stood still. The reading of this change by another session found that.

**So the wait has a bound that does not depend on the number of claims.** What is in the ring
at any moment is read or padded within 20 s. A client that ended is given up at most 30 s
after its last command was read, and after 10 s where no claim was left.

**A client that stood still inside a command and goes on** is told `unblocked`, and is given
up if it was silent for as long. `spec/command-ring.md`, "What the producer finds", has each
case. The safety argument of the record's bytes no longer says that such a client was given up
before its claim is padded. It never rested on that alone: giving a client up does not stop its
process.

**Counted:** nothing new. `command_ring.unblocked` and `client.timed_out` both move, and
`cavalry doctor` says under the second what the first has to do with it.

## What this does not mend

**The driver answers nobody while it waits.** A call of another client that waits for an
answer, an `add` for instance, waits up to 10 s behind one dead claim and can time out. Its
program makes it again. Messages are not touched: they do not go through this ring.

**ADR 0018 says that a late commit never leaves a record behind the head. That holds for one
producer alone, as its model had.** With a second producer whose record bounds the gap, the
driver pads the first one's place, reads past it and clears it. A claim word that is stored
after that finds the 0 it expects. So does one under a padding that begins at the place of
another client, which stood still before it in the same gap. The producer is told that its
command was delivered, and nobody reads it. One lap later its bytes can make the ring corrupt
for every client of the host. ADR 0018 accepted message bytes that are stored that late, and by
reading they can end the same way.

It takes a process that was stopped within a few instructions, for over 10 s, and goes on. A
killed one does nothing of this. It was so before this record. Work item 957 has it, with what
was run. The model of two producers in `cells.rs` holds what is true today and names it.

## What it costs

Nothing on a message's path, and nothing for a client. On each duty cycle the driver compares
two positions more for a client whose time is out, and for no other. The look from the head to
the tail is done only while a claim is older than 10 s. It loads at most one word for each 8
bytes of the ring, 131,072 of them, and stops at the first that is not 0. By reading, it goes
on for more than a few words only when many clients died before their claim words.

A client that died is given up up to 20 s later than before, where a claim was left in the
ring. Its publications end that much later for their subscribers.

**A new cluster at the addresses of an old one starts later.** ADR 0230 lets it start once no
program that held a session of the old one has run for 20 s. That was the 10 s after which
a killed program was given up, the publication linger of 5 s, and a margin of 5 s. The first
can now be 30 s. What the program had offered could then still reach the new cluster's leader
after 20 s, as a message of a new client's session. So the time is 40 s, with the same margin.

## Alternatives considered

- **A shorter unblock timeout.** Lost: it only moves the race. A client that is slow, as one
  on a host that is overloaded, would lose its command.
- **A longer liveness timeout.** Lost: every client that dies would be found later, for a case
  that is rare. Two claims in a row would end every client again.
- **Begin every client's time again after an unblock.** Lost: claims that keep coming would
  keep a dead client for good, and it says that a client was heard that was not.
- **Look through the ring for keepalives past the claim.** Lost: the driver would read records
  that it has not reached, twice, and a gap of zeros hides where the next one begins.
- **Give up at once whoever holds the dead claim.** Lost: the record does not say whose it is,
  and a layout that did would be a new version of the ring.
- **Pad zeros up to the tail after the timeout.** Lost: a client that lives can have moved the
  tail a moment ago, and its command would be lost.

## Evidence

On a Mac on 2027-01-02, debug builds but for the models.

The rule was written first as tests, and each part of it was taken out once:

| Taken out | Red |
| --- | --- |
| the wait for what the ring held | a client that is killed in a command beside two that live, and five more tests |
| "nothing was sent" | every client died, the last one between the two stores of its claim |
| the corrupt ring | a client that ended on a corrupt ring |
| the tail is noted once, and not moved on | a ring that is never empty keeps a client that ended |
| one mark for all the claims below it | forty clients that are killed together, and a hundred claims in `cavalry-shm` |
| the look at every word | both models of "nothing was sent" |
| a padding ends at the mark | two vectors, a test of the plan, one on the file, and the model with a dead place and two clients that live |

The bound of 30 s is a test at the worst case: a claim is left just before the client's time
runs out, and a second one just after the mark.

**With real processes,** release builds: two programs that publish and read 1,000 messages a
second each for 40 s beside a third that ends inside a command at second 5. One of the two was
built before this change and one with it.

| The driver | The two programs |
| --- | --- |
| before | both end with `the client is closed`; `client.timed_out` 2 |
| with this change | both go on to the end, every message once and in order; no client timed out |

The upgrade gate does not cover an older client on a newer driver: it pairs each program with a
driver of its own build.

**Models, `loom`, release build:** a producer whose claim word lands late, alone and beside a
second producer. Nothing that was committed before the driver looked is passed over, and no
command is read twice. A third model holds the fault of work item 957 as it is.

A fourth has a dead claim, a mark behind it, and two clients that live. Without the mark's
bound, which is how the driver padded before this record, the first of the two is told that its
command was delivered and nobody reads it. It was never stopped.

**The fault of 957, one lap later,** on a ring of 1 MiB whose late bytes the test wrote itself:
with a late message of 100 bytes among messages of 16, the driver read the late command as a new
one. It is longer than the record that now begins at its place, so the head came to stand inside
another client's message, and the driver took that for a record and read nothing more. A test
holds this on a small ring. With a late message of 16 bytes the old command was read as a new
one, and one command of the other client was refused.

**How often, by arithmetic and not measured:** a lap takes 6 hours with one client that only
sends keepalives, 36 minutes with ten and 85 seconds with 256. The window is the few instructions
between the tail's swap and the claim word, or between the last check and the message's last
byte. No system call lies in them, and the ring's pages are touched when a client maps it.

## Consequences

- A client that is killed inside a command ends no other client.
- A client that died can stay in the driver for up to 30 s. Its streams end later, and its
  counters' records are free later.
- An older client works with this driver and the other way round: the ring's words are the
  same. Under an older driver the fault remains.

Revisit with work item 957, whose mend may need a field in the ring's trailer.

## References

Work items 956, for this record, and 957; `spec/command-ring.md`, "Unblocking";
`spec/client-protocol.md`, "Liveness and timeouts"; ADRs 0014, 0018, 0109, 0230 and 0231.
