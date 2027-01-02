# 0231. Have a leader record its own publication alone

- **Status:** Accepted
- **Date:** 2027-01-02
- **Invariants affected:** 1, 3, 4
- **Supersedes:** none

## Context

A member that begins to lead adds its log publication and asks its driver for a recording of
it. `start recording` names a channel and a stream, and no publication: the driver starts a
recording of the oldest live publication of the stream that none records, from where that
publication's producer stands.

A driver keeps the publications of a process that was killed until the client liveness
timeout, 10 s. So a member whose process is killed while it leads, beside a driver that runs
on, and that leads again within that time, was given a recording of the killed run's
publication. It took that recording for its own. Two things followed:

- **It committed nothing more.** Its append position is the recording's, and nothing is
  written to the killed run's publication. It reported no error, its append and commit
  positions were equal, as an idle leader's are, and it did not recover when the driver
  removed the old publication.
- **It could call committed what nobody holds.** The producer's position moves at a claim,
  before the entry's bytes are there. After a kill between the two, the new recording begins
  past the end of the member's log. A voter that is its own quorum, beside a standby, then
  commits up to there.

Only a member that is a client of a driver in another process can meet it. `cavalry run`
holds both in one process, and they end together.

## Decision

A leader compares the session id of the recording it is given with that of its own
publication. A recording of another session it turns away: it holds it, counts it in
`cluster.log_recordings_turned_away`, and asks again. It appends nothing until it holds the
recording of its own publication, and then it stops the ones it turned away. It holds 16 at
most. With 16 live it asks for none, and the step fails with the error `earlier-publications`
and is tried again in the next duty cycle, until the driver has removed the earlier
publications. `cavalry doctor` gets a check of the state itself: a leader that holds a
recording which its driver is not making (`cluster-leader-not-recorded`).

## Alternatives considered

- **Stop the wrong recording, then ask again.** The driver would start the same one again,
  since it is the oldest that none records, until the client liveness timeout. Each
  attempt would take a slot of the catalog.
- **Name the publication in `start recording`.** It would be exact, and needs no second
  request. It changes the client protocol, for a case that the member can settle alone.
- **Wait out the client liveness timeout before leading.** Every restart of a leader would
  cost up to 10 s, also where no earlier publication is there.
- **Have the driver end a killed client's publications at once.** The driver learns of the
  end of a client by its silence, and the time is what lets a client that was held up go
  on.
- **Compare where the recording begins with the term's base as well.** The publication of
  this run begins at the base and nothing is offered before the recording is there, so the
  session id settles it. A second check would have no case of its own.
- **A `doctor` check by session id too,** for the first 10 s. With this decision no leader
  holds another session's recording.

## Evidence

Tests in `crates/cavalry-raft/tests/log_directory.rs`, one voter and one standby, each on a
driver of its own on the loopback, the voter's process killed while it leads. Before the
kill the voter led and committed, in each run. Without the change, on a Mac, a debug build,
one run each:

| | Killed between two entries | Killed between a claim and its commit |
| --- | --- | --- |
| The voter's log ended at | 1120 | 1120 |
| The new recording | of the killed run's session, from 1120 | of the killed run's session, from 1216 |
| Commit position 20 s after the kill | 1120, none of the 8 entries offered | 1216, and the standby held 1120 |
| The voter's next start | starts | refused, `listed-recording` |

With the change, the voter's recording is of its own publication, the 8 entries are
committed, the standby holds them, and the next start succeeds, in both. The standby held
none of them without the change, since it catches up from a replay of the leader's recording.

The claim in the second case was made by the test: a kill does not meet that moment by
chance. A third test has a killed process leave 20 publications. The voter turns 16
recordings away, fails its step, starts no recording more, and leads once the driver has
removed them. Each of the three reads `cluster.log_recordings_turned_away` from the driver's
counters file and holds it to the recordings in the catalog.

Not shown: a service that was handed something nobody holds, since none ran in these tests;
and three voters, where by reading a leader stands still and calls nothing committed, since
no follower has recorded up to that position.

## Consequences

- A leader killed and started again leads as soon as before. Each recording it turns away
  costs one request more, and one empty recording in the driver's catalog.
- A member that is killed 16 times or more within 10 s, leading each time, waits for the
  client liveness timeout.
- A `start recording` that named its publication would make this rule unnecessary. Revisit
  it when the client protocol's version moves.

## References

- Work item 914.
- `spec/cluster.md`, "The log" and "Counters"; `spec/client-protocol.md`, "Commands".
- `docs/how-to/run-a-cluster.md`, "When it does not work".
- ADR 0025 (which publication a recording is of), ADR 0108 (the list of a member's
  recordings).
