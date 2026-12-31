# 0201. Have a leader that can no longer write its log give up leadership

- **Status:** Accepted
- **Date:** 2026-12-31
- **Invariants affected:** 1, 3, 4, 5
- **Supersedes:** none. Refines `spec/cluster.md`, "The commit position", within version 3, and adds two rows to its "Counters", one to its "Values" and one value to `cluster.election_cause`.

## Context

A leader's commit position is the lesser of the quorum position and the leader's own append position. The append position is what its own recording of the log has synced. A recording stops at a write or a sync that fails, and it does not start again (`spec/client-protocol.md`). So a leader whose recording has stopped commits nothing more, whatever the other members record.

It also led on. It sent its heartbeats, so no follower held an election, and its quorum was active, so it held none itself. Seen on 2026-12-31 with three members started by `cavalry run` (work item 808): the leader's log directory was filled, `recording.write_failed` rose to 1, and the commit position stood still for the 90 s it was watched. The followers went on recording. Room on the disk did not mend it. Stopping that member did: the other two elected a leader and committed what they held.

One member with a full disk stopped a cluster of three, for as long as nobody noticed. That is the case replication is for.

## Decision

A leader reads on each duty cycle whether its own recording of the log has stopped, and gives up leadership in the cycle that finds it so, by the path of a lost quorum. It leads on only while fewer than a quorum of the voters could vote for another leader, and the gauge `cluster.leader_waits_for_voters` is 1 meanwhile. Afterwards it stands aside: it canvasses and votes, and does not stand for leader until a time has passed, 20 s at first and twice as long each time after, up to 5,120 s. The counter `cluster.leader_recordings_stopped` counts it, `cluster.election_cause` reads 6, and `cavalry doctor` reports `cluster-leader-cannot-write` during the wait and `cluster-recording-stopped` after it, each with what to do. No page's version moves.

## Why nothing committed is lost

One value carries this: the leader's own append position, which bounds its commit position.

- **Who reads it, and when.** The core reads it once, at the top of each duty cycle. In that cycle it then reads whether the recording has stopped, and only after that the members' positions. The cycle that finds the stop computes no commit position.
- **What can move in between.** The recording can sync more, or stop, after the append position was read. Its stop position is at or above every position it had synced, so a commit position from an earlier cycle is at or below what the recording holds.
- **A leader that stood still.** Its followers can have recorded and reported entries past the stop meanwhile. It reads those reports, then the stop, and commits none of the entries. `a_stalled_leader_that_finds_its_recording_stopped_commits_nothing_more` holds it.

The rest is the election's. The rule changes who stands and when, and no vote: a member votes by the rules it had.

## Why it stands again, and what bounds that

**A member that never stood again could block the cluster.** The leader's log can be the longest among the members that run, when its last entries reached nobody. It then votes against every other candidate, and a ballot with one vote against makes no leader (`spec/cluster.md`, state 3). Three running members would elect nobody.

**One term is enough, with the disk still full.** Each term makes a new recording, and only a write stops it. A leader appends its first entry once a quorum has reached the end of its log (states 5 to 8). So the member passes its log on, appends, finds its recording stopped, and gives up again. The others are then no longer behind it. The tests `a_member_without_room_whose_log_is_longest_leads_once_to_pass_its_log_on` and `a_member_without_room_passes_committed_entries_on_to_the_only_other_that_runs` hold it.

**20 s, because the others need less.** Two members of three elect without the third within the leader heartbeat timeout, 10 s, a nomination delay of at most 0.5 s and the election timeout, 1 s.

**Twice as long each time, because each term costs a recording.** A member keeps the last 1,024 recordings of its log, and one that holds nothing counts (ADR 0091). A full table forgets its oldest, and the member then starts again only from a snapshot (`cluster.log_recordings_forgotten`). At one attempt every 20 s, a cluster of one with a full disk would lose the beginning of its log in under six hours. With the doubling it takes about 60 days: 8 waits of 20 s to 2,560 s, then 5,120 s each. So the doubling slows that loss and does not end it. The driver's catalog is the later bound: each attempt takes a slot, a slot is never used again, and the catalog holds 1,048,576 (`spec/durable-log.md`, "Catalog header"), as many as the terms file has entries. At 5,120 s for each, that is about 170 years. At that bound a start of a recording is refused with `catalog full`, the operator starts a new directory, and `doctor` warns from 90 percent of it. `cluster-recording-stopped` warns of both from the first attempt on, more than a thousand attempts before the nearer one. A start of the member sets the time back to 20 s.

## Why it waits for a quorum that can vote

A new cluster's followers take their first leader with their logs empty, so each holds a vote floor, and votes for nobody, until that leader has answered it (ADR 0161, ADR 0163). A leader that gave up in those first moments left a cluster that could never elect again. The seeded search found it: 6 of its first 300 seeds ended with no leader, each with two members that held a floor. Without the rule of this record, the same seeds passed that moment and went on. So the fault was this rule's, and not the price ADR 0161 names for a first leader that is lost for good.

A leader can tell, and it counts a voter only on evidence that the voter holds no floor. A member that holds one says so in each append position until it has the leader's answer. Every answer is at or below the leader's append position when the last such report arrived. So an append position in the leader's term with no flag shows one of two things. From a member that never asked, that it had no floor. From one that asked, that its floor is gone, once it is at or past that position and its catch-up is over. While the leader waits, it commits nothing, as before this record.

Two weaker forms of this lost, each to a seed of the search:

- **Wait for the next answer to be sent** (seeds 184 and 212). A report that came late, too soon after the last answer to be answered again, was the last with the flag. The leader waited for ever.
- **Count a voter until it says that it holds a floor** (seed 614). A follower took the leader with its log empty, stored a floor, failed to join the log, and canvassed. It had sent no append position, so nothing had told the leader. The leader gave up, and nobody was elected again. A catch-up has the same gap: a member that a replay alone has brought to the answer still holds its floor.

The price is a wait in one double fault: a leader without room, whose only follower with its floor cleared is gone, does not count another member until that member follows it. `doctor`'s finding stands meanwhile.

**The wait is bounded by a condition and not by a time.** While it lasts, no election could make a leader, so to give up would only take away the one member that can answer the floors. It ends in the first of two cycles:

- the one in which a quorum can vote: the member gives up, by this record;
- the one in which its active members have fallen below a quorum, 10 s after too few report: the member gives up, by the rule of the lost quorum.

A voter that keeps its floor and goes on reporting holds the wait open, as on a path that loses every answer. The gauge then stays at 1, and `doctor`'s finding tells the operator to start the stopped voters, to mend the paths, and not to stop this member first. `a_new_clusters_leader_without_room_waits_until_a_quorum_can_vote` holds the wait, over a time in which the leader stands still, and its end.

The other cases in which a member withholds were read against this rule:

- **A member that lost its log (ADR 0145)** withholds while its log is empty. The leader does not count it: its last report is of a log that holds nothing.
- **A member that holds nothing (ADR 0174)** waits for every voter's report. A member that stands aside goes on canvassing, so it is heard.
- **A member that owes a truncation (ADR 0148)** does not stand either. The two reasons are independent, and each ends by itself.
- **The member that gives up** led, so its log holds something and it held no floor. Standing aside is in memory alone: a restart forgets it, and the member then stands as any member does.

## Why no version moves

- **`spec/cluster.md` stays at version 3.** No message, field, entry or file changes. The other members see a log publication that closes and a canvass position, as from a leader that lost its quorum. A cluster whose members are of both builds elects as before. ADR 0195 lets a behaviour refined within what a version's readers accept land in a 0.1.x by its own ADR.
- **A new value of a gauge follows ADR 0102.** An older `doctor` that reads 6 says that it does not know the cause and to run the driver's own version.
- **The public API only grows.** In a 0.1.x a new field of a public struct, a new variant of a public enum and a new required method of a public trait are each a change, and not an addition, by ADR 0195. So the count and the wait are methods, `Consensus::leader_recordings_stopped` and `Consensus::leader_waits_for_voters`, and no fields of `Counts`. The gauge's value is `Consensus::election_cause_code`. `ElectionCause` keeps its variants, so `election_cause` returns `QuorumLost` for this cause and says so. `Io::log_recording_stopped` has a default, which says that no recording stops. 0.2.0 can give each its natural place.

## Alternatives considered

- **Not stand while its recording is stopped.** No timer and no repeat, and the remedy is a restart. It lost to the longest log: three running members would elect nobody until an operator came.
- **Stand again after 20 s each time.** Simpler by one shift. It lost because it uses up a member's 1,024 recordings within hours.
- **Not keep a recording that holds nothing.** It would end that path in the member's own table, and it needs no new version. It lost for two reasons. The table names an empty recording so that a truncation purges it in order, and one left out could stay in the catalog after a recording that was purged, which a start refuses. And each attempt also takes a slot of the driver's catalog, which nothing gives back, so the attempts need a pace in any case.
- **Give up at once, whoever can vote.** It lost to the search above.
- **A time limit on the wait.** It would promise that no leader without room leads for longer than a stated time. It lost because it trades a leader that waits for followers that can never vote: their floors need a leader's answer, and no leader would come.
- **Start a new recording and lead on.** It lost because on a full disk that recording stops too, and the entries between the two would be in no recording of the leader's.
- **End the member's process.** A supervisor would start it again. It lost because the process holds a vote, and because an embedded driver has no process of its own to end.
- **Wait before giving up, in case the disk recovers.** It lost because a stopped recording does not start again, so the wait buys nothing.

## Evidence

All on 2026-12-31, on one Mac.

**Three members on three drivers, in one process.** `a_leader_whose_own_recording_stops_is_replaced_and_the_cluster_commits_again` stops a leader's own recording. Before this record no member replaced that leader within the test's 15 s. After it, the cluster committed again 785 ms after the stop, in one run.

**Three `cavalry run` processes on file systems of their own.** Work item 807's test fills the leader's log directory. In one run the client went without an answer for 630 ms at most, and the cluster answered 2,134 numbers in the 12 s for which there was no room. Every service read the same 5,196 entries.

**The in-memory cluster.** Over 20 seeds the others committed again 32 to 501 ms after the leader's disk was full. Over 10 seeds in which that leader held the longest log, they did so after 30.2 to 30.8 s: the 20 s aside and an election.

**The seeded search,** `crates/cavalry-raft/tests/leader_without_room_search.rs`. Each seed runs three members for 120 s with lost and late messages, members halted, parted and stalled, and one disk at a time full. Then every fault but a full disk ends, and the cluster has 240 s to commit. A seed is stuck when it does not. No seed under any rule committed past its leader's own log or lost a committed entry.

| Rule | Seeds | Stuck |
| --- | --- | --- |
| none, as before this record | 28 | 19 |
| it never stands again | 69 | 33 |
| it gives up at once, whoever can vote | 300 | 6: 103, 137, 140, 150, 160 and 223 |
| this record's | 400 | 0 |

In the last row 1,657 leaders gave up, 335 of them again, and the slowest cluster committed 88.9 s after the faults ended. In 15 seeds a leader waited for voters. The longest wait was 34.6 s, at seed 126: the search held that leader's sender for its whole term, longer than the 5 s for which the transport lets one stand still, so its followers could not reach the position it had answered. `just test` runs seeds 103, 140 and 184. The first two get stuck without the wait, and 184 with a wait for the next answer.

## Consequences

- A cluster of three whose leader's disk fills commits again by itself. A cluster of one does so within its waiting time once there is room.
- `cavalry run` does not end the member. It ends a member whose duty cycles fail for 10 s, and one that gave up has none that fail. If the full disk also refuses a file the member must write, its cycles do fail, and `cavalry run` ends it with that error.
- The member that gave up follows with a disk that is still full. Its recording as a follower stops too, and it stays behind until it is started again. That is work item 528's.
- With one member stopped and another without room, no quorum can write, and nothing commits until one of them can.
- An embedded module whose driver refuses even to start the recording of a term it was elected to returns that error from each duty cycle. Its caller stops it, as `cavalry run` does.
- Revisit when a member can take a new recording for a stopped one, or when 0.2.0 reopens the API.

## References

- Work item 808. Work item 807's test of a full disk under `cavalry run`. Work item 528, the follower's half.
- `spec/cluster.md`, "The commit position", states 0, 1, 5 and 8, "Counters" and "Values".
- ADRs 0082, 0089, 0091, 0102, 0145, 0148, 0161, 0163, 0174 and 0195.
- `docs/how-to/run-a-cluster.md`.
