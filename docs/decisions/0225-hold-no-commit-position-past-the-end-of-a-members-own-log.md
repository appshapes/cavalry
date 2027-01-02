# 0225. Hold no commit position past the end of a member's own log

- **Status:** Accepted
- **Date:** 2027-01-01
- **Invariants affected:** 1, 4
- **Supersedes:** none

## Context

A leader tells its commit position to every follower. One that is catching up holds less, and
so it holds a position past the end of its own log. Until now it kept that position for as
long as it ran, whoever led next.

In ordinary running that does no harm. The entries below the position are on a quorum, no
voter votes for a log that is behind its own, and a voter that lost its log, or the end of it,
withholds its vote (ADRs 0145, 0161 and 0213). So the next leader holds those entries. But the
voters that held them can all have lost their logs, or the ends of them: a truncation by command
takes an end that the next start does not miss. Two of three hosts can lose their log
directories by themselves, or an operator starts those members on new ones, as
`docs/how-to/run-a-cluster.md` says for a voter that is gone for good. Then the member that was behind is
elected. The entries are gone, and the cluster has to go on without them.

The member went on from the old position. Each entry that it wrote below it was committed as
it was written, on one member. When that member then stopped, the others elected without an
entry that had been called committed. A service is handed what its member calls committed, and
a client is answered from it.

## Decision

As a member begins to lead a term, and as it takes a leader, its commit position becomes the
lesser of that position and its own append position. It does so before it reads the position
that the new leader names. A member that begins to lead adds the bytes by which the position
fell to `cluster.committed_bytes_given_up`.

`spec/cluster.md` stays at version 3 (ADR 0195). No message, field, encoding or file changes, so
members with this rule and without it work together, and every message that a member accepted it
accepts as before. The rule is about a number that a member keeps in memory. A member of an
earlier build that leads can still call such an entry committed, until it runs this build.

## Alternatives considered

- **Mend the page alone:** have the operator start the member that was behind again on its own
  log directory first, which clears the position. Green in memory too. Lost: a step can be
  left out, and hosts that lose their directories by themselves have no operator in between.
- **Hold each position that a leader tells to the end of the member's log as it is told.** Lost:
  a member that replicates an older term compares the two to know when it may join the log, and
  a member that catches up takes the position as its target.
- **Lower the position as each election begins.** Lost: the member's recording can still grow
  then, and its service can have read to the recording's end. Where a member leads or takes a
  leader, the recording of the term before has ended.
- **The leader's half alone.** Lost: with five voters, a second member that was behind follows
  the new leader and keeps its own old position. Its service would be handed entries that no
  quorum holds.
- **Count at a follower too.** Lost: a follower that was behind lowers its position in ordinary
  elections as well, and its new leader has the entries. Only at a member that leads does the
  fall say that they are gone.

## Evidence

In memory, on 2027-01-01, in `crates/cavalry-raft/tests/commit_past_the_log.rs`, ten seeds of
each. The voters that held the whole log start on new log directories, and one of those that
were behind leads.

| Test | Without this change | The leader's half alone | The follower's half alone | Both |
| --- | --- | --- | --- | --- |
| Three voters: the leader takes an entry that nobody else hears, and stops. The two others elect, commit, and do not hold it | red: it had been called committed | green | red | green |
| Five voters: the leader and a follower that were behind hold the entry, no quorum does | red at the leader | red at the follower | red at the leader | green |
| Three and five voters: no member's position is past the leader's log, all commit, and the leader alone counts bytes | red | red | red | green |

Each red test stopped at its first seed. A member takes a leader in two places, as it goes to
follower replay and as it goes to follower log replication. Without the line in the first, two of
the three tests are red. Without the line in the second all three stay green: by reading, a member
that replicates takes its leader again in follower replay, and no service reads meanwhile. The
line stands in both, so that the rule has no exception. What the tests read is the commit position of each
member. That a service is handed the entry, and that a client is answered, is by reading the
code: no run of a cluster on drivers made this fault.

The service's side of the change is held on a driver, in
`crates/cavalry-client/tests/committed_log.rs`, by `a_service_that_opens_the_log_again_takes_the_commit_position_that_fell`.
The test plays the member. A handle has taken a position far past the log, the member goes on
with the lowered one, and the handle that the same process opens next is given nothing above
it. The test is red when a handle begins from the highest position an earlier one took.

**Who reads the commit position, now that it can fall.** By reading:

| Reader | When the position falls |
| --- | --- |
| A service's reading (`CommittedLog`, in Rust and over the C ABI) | It keeps the highest position it took, for one live recording of the member's. The member names no recording between two terms and another one after, so each handle that reads on is a new one and takes the position anew. It never read past the end of the member's log. |
| The gauge `cluster.commit_position` | It falls with it. |
| `cavalry doctor` | It prints the two positions of a member, and compares no position with an earlier one. |
| The module, as it lists a service's snapshot | It takes a snapshot of a position up to the commit position. A service's snapshot is of a position that it read, so at or below the end of the log. |
| The module's own read of its log, for its sessions and snapshots | It reads up to the commit position. A leader serves clients once that read has reached its term's base, and the commit position reaches the base as a quorum records the term. |
| The leader, as it tells its followers | It tells the lowered position. A follower takes the higher of that and its own, which it has lowered as it took this leader. |
| A follower told to truncate | It refuses below its commit position. Lowered to its own end, the position still covers every entry it holds that it knew as committed. |
| A follower that replicates, and one that catches up | They read the position after the new leader named it. |
| A client's session | It reads no commit position. |

"The end of its log" is the end at the member's last duty cycle. In the cycle in which it reads
where a recording stopped, the log can end a little further on, and a service can have read
there. That service waits for the position to come back, and a snapshot it reports meanwhile is
rejected and counted. No entry is handed over wrongly.

The change adds no work for a message. It runs once as a member leads a term or takes a leader.

## Consequences

- A cluster that lost the logs of a quorum goes on without the entries that only those held, as
  before. What comes from then on is committed as before.
- `cluster.committed_bytes_given_up` above 0 says that committed entries are gone, at least that
  many bytes of the log. The member knows only the last position it was told. What was committed
  after that and is gone too is not in the count, which can be 0 then. `cavalry doctor` has no
  finding for it yet: work item 897 is to add one.
- The stored vote floor is the other number that a member keeps from a leader that is gone. It
  only holds a vote back, for longer than is needed when it is past the new leader's log.
- The searches in memory never take the logs of a quorum, so none of them reaches this fault.

Revisit when a member can keep its commit position across a start.

## References

- Work item 896. Found by reading, while the page was held against the rules for work item 852.
- `spec/cluster.md`, "The commit position".
- ADRs 0083, 0145, 0161, 0213 and 0214.
