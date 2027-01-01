# 0214. Raise the leader's commit position once a quorum has recorded its term

- **Status:** Accepted
- **Date:** 2027-01-01
- **Invariants affected:** 3 (bounded everything), 1 (never lie about delivery)
- **Supersedes:** none

## Context

On 2027-01-01 a cluster on three drivers lost its leader under load and never committed
again. Two members were left, and the log of one was shorter. A start of all three members
did the same.

Two waits held each other:

- The new leader, in leader ready (state 8), appends its term's first entry, and only then
  closes its election. A publication takes nothing while no receiver is connected, so a
  follower has to join the log first.
- The follower had replicated to the leader's base, in follower log replication (state 9).
  It joins the log only once it was told a commit position that reaches the base (ADR 0086).

The leader raised its commit position only after its election had closed. Each of its
heartbeats started the follower's timeout again, so neither gave up.

`spec/cluster.md`, "The commit position", has said otherwise since its version 0: during an
election the position stays where it was until a quorum has recorded the leader's term, and
then it becomes the term base log position. The code was behind the page. No test held that
sentence.

## Decision

In leader log replication (state 5), once a quorum has recorded the leader's term, the
leader raises its commit position to the term's base and tells it at once. Its heartbeats in
states 5 to 8 tell it again. The follower's wait then ends, it joins the log, and the
leader's first entry goes through. The page does not change, and no message, layout or
version does.

**Why it is safe.** The leader counts the same quorum with the same function as in its first
duty cycle after the election has closed. It appends nothing in between, so the position is
the same one, told earlier. A quorum that recorded the term at its base holds every entry
below it. A later leader needs the vote of one of them, and a member votes for no log whose
highest term is lower ("Logs compared"). That holds for a member that still has its record of
the term, or withholds its vote. ADR 0145 and ADR 0213 are what make a member that lost its
log, or the end of it, withhold. So every later leader holds those entries, also when the
election in which the position was told fails.

**Who reads further, sooner.** Whoever reads a member's committed log reads up to the
member's commit position, in every state. By reading the code, these can now reach the end
of the terms before while the election still runs:

- **The new leader's consensus module,** for its table of sessions. Where it meets an
  earlier term's entry that asks for a snapshot, it takes that snapshot sooner.
- **The new leader's service,** which applies those entries sooner.
- **Not the service of a follower in follower log replication (state 9).** Its member names
  no live recording until it has joined the log, and a service starts no replay without one.

**What a client sees does not come before the election has closed,** by reading. A service answers an
entry only while its member leads that entry's term, and the new leader leads a later one. It
accepts connects, sends the new leader event, and appends timer events and the entries that
ask for a snapshot only with its election closed. The new leader event can follow the close
sooner, since the read it waits for may be done by then.

**The cluster in memory refuses an append while no other member has joined the log,** as a
real publication does. Before, it took one, and no test or search in memory could find this
fault.

## Alternatives considered

- **Connect the leader's log by its own recording, `ssc=true`.** One run of each of the two
  cases on drivers was green with it. Lost. The leader would still not do what the page says.
  It would take its clients' entries while no member follows, until it loses its quorum
  after 10 s. And a follower that joins late joins past its own end, fails an election and
  has to catch up.
- **Let the follower join without the wait.** Green in memory too. Lost. ADR 0086 has the
  wait so that a member knows how far the log it replicated is committed, since it never
  truncates below a commit position it knows.

## Evidence

In memory, on commit fc18ee8a with ADR 0213's change, `tests/shorter_follower.rs`:

- With one entry of difference, and the new leader not told that it is committed: no commit
  within 90 s without this change, the logs of both members at 288 and the commit position
  at 192. The same test was green with the in-memory append as it was before.
- With this change it commits in 30 of 30 runs: 1, 2 and 50 entries of difference, ten seeds
  each.
- When the new leader already knew its whole log as committed, it did not stand still
  without this change either, in 30 of 30.

The runs on drivers are on work item 857 and in the pull request.

The change adds no work for a message. It runs once in an election, in leader log
replication, and sends one commit position more to each other member. A leader whose election
has closed runs the code it ran before. That is a reading. No bench row covers it, since the
bench links no `cavalry-raft` (ADR 0052). The allocation tests cover the closed path.

## Consequences

- A failover no longer depends on two followers holding the same last entry.
- By reading, a new leader of this version frees a follower of an earlier build that waits,
  and a new leader of an earlier build still holds its follower: there, start the follower
  again. No test mixes the two.
- The searches in memory run on other paths than before, since the model refuses an append
  that it took.

Revisit when a leader may append before a member has joined its log.

## References

- Work items 857, 854 and 855.
- `spec/cluster.md`, "The commit position" and the rows of states 5, 8 and 9.
- ADRs 0058, 0083, 0086, 0098, 0145 and 0213.
