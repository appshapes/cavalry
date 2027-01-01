# 0201. Have a leader that can no longer write its log give up leadership

- **Status:** Accepted
- **Date:** 2026-12-31
- **Invariants affected:** 1, 3, 4, 5
- **Supersedes:** none. Refines `spec/cluster.md`, "The commit position", within version 3, and adds four rows to its "Counters", one to its "Values" and one value to `cluster.election_cause`.

## Context

A leader's commit position is the lesser of the quorum position and the leader's own append position. The append position is what its own recording of the log has synced. A recording stops at a write or a sync that fails, and it does not start again (`spec/client-protocol.md`). So a leader whose recording has stopped commits nothing more, whatever the other members record.

It also led on. It sent its heartbeats, so no follower held an election, and its quorum was active, so it held none itself. Seen on 2026-12-31 with three members started by `cavalry run` (work item 808): the leader's log directory was filled, `recording.write_failed` rose to 1, and the commit position stood still for the 90 s it was watched. The followers went on recording. Room on the disk did not mend it. Stopping that member did: the other two elected a leader and committed what they held.

One member with a full disk stopped a cluster of three, for as long as nobody noticed. That is the case replication is for.

## Decision

A leader whose own recording of the log has stopped, or was refused for want of room, gives up leadership by the path of a lost quorum. It does so once it has seen that the others can elect a leader without it:

1. **A quorum has shown that it holds no vote floor.** This is the usual case, and it holds in the cycle that finds the stop.
2. **Or, for the leader heartbeat timeout on end, 10 s, an election in which every voter reports could make a leader.** No new constant: it is the time after which a member that says nothing no longer counts.

Before its election has closed, it first waits until a quorum has reached the end of its log.

Afterwards it stands aside: it canvasses and votes, and does not stand for leader until a time has passed, 20 s at first and twice as long each time after, up to 5,120 s.

An operator sees each part from counters: `cluster.leader_recordings_stopped` counts the times, `cluster.election_cause` reads 6, `cluster.leader_waits_for_voters` is 1 while it leads on, and `cluster.leader_waits_on_member` names a member that no election gets past. `cavalry doctor` reports `cluster-leader-cannot-write` during the wait and `cluster-recording-stopped` after it, each with what to do. No page's version moves.

## Why nothing committed is lost

One value carries this: the leader's own append position, which bounds its commit position.

- **Who reads it, and when.** The core reads it once, at the top of each duty cycle. In that cycle it then reads whether the recording has stopped, and only after that the members' positions. The cycle that finds the stop computes no commit position.
- **What can move in between.** The recording can sync more, or stop, after the append position was read. Its stop position is at or above every position it had synced, so a commit position from an earlier cycle is at or below what the recording holds.
- **A leader that stood still.** Its followers can have recorded and reported entries past the stop meanwhile. It reads those reports, then the stop, and commits none of the entries. `a_stalled_leader_that_finds_its_recording_stopped_commits_nothing_more` holds it.

The rest is the election's. The rule changes who stands and when, and no vote: a member votes by the rules it had.

## Why it stands again, and what bounds that

**A member that never stood again could block the cluster.** The leader's log can be the longest among the members that run, when its last entries reached nobody. It then votes against every other candidate, and a ballot with one vote against makes no leader (`spec/cluster.md`, state 3). Three running members would elect nobody.

**One term is enough, with the disk still full.** The followers take its log from its older recordings, by replays. A leader appends its first entry only once a quorum has reached the end of its log (states 5 to 8). So the member passes its log on, and then gives up again. The others are no longer behind it. It does not matter whether the new recording starts and stops at its first entry, or is refused. A leader that acted on the stop before then would win every election and pass nothing on. Three tests of `leader_without_room.rs` hold this.

**A refused recording was a fault that never ended.** Before this record the module returned the driver's refusal as an error of the duty cycle, with the term's log publication already made. The core did not know of that publication and did not give it up, and the module then refused every later term. `cavalry run` did not end the member either: one good cycle between two elections sets its 10 s back. Each failing cycle, one every 100 ms, also took a slot of the driver's catalog, which takes the slot before it makes a file. That is up to ten slots a second, and the whole catalog in about 29 hours. Now a refused recording is one that has stopped, a term costs one slot, and init gives up a publication that was only half made.

**20 s, because the others need less.** Two members of three elect without the third within the leader heartbeat timeout, 10 s, a nomination delay of at most 0.5 s and the election timeout, 1 s.

**Twice as long each time, because each term costs a recording.** A member keeps the last 1,024 recordings of its log, and one that holds nothing counts (ADR 0091). A full table forgets its oldest, and the member then starts again only from a snapshot (`cluster.log_recordings_forgotten`). At one attempt every 20 s, a cluster of one with a full disk would lose the beginning of its log in under six hours. With the doubling it takes about 60 days: 8 waits of 20 s to 2,560 s, then 5,120 s each. So the doubling slows that loss and does not end it. The driver's catalog is the later bound: each attempt takes a slot, a slot is never used again, and the catalog holds 1,048,576 (`spec/durable-log.md`, "Catalog header"), as many as the terms file has entries. At 5,120 s for each, that is about 170 years. At that bound a start of a recording is refused with `catalog full`, the operator starts a new directory, and `doctor` warns from 90 percent of it. `cluster-recording-stopped` warns of both from the first attempt on, more than a thousand attempts before the nearer one. A start of the member sets the time back to 20 s.

## Why it waits for a quorum that can vote

A member clears its vote floor only behind a leader (ADR 0161, ADR 0163), and while it holds one it does not stand. A new cluster's followers take their first leader with their logs empty, so each holds one. A leader that gave up in those first moments left a cluster that could never elect again. The seeded search found it at 6 of its first 300 seeds. Without the rule of this record, the same seeds passed that moment and went on. So the fault was this rule's, and not the price ADR 0161 names for a first leader that is lost for good.

**The first way out counts a voter only on evidence.** A member that holds a floor says so in each append position until it has the leader's answer. So one with no flag, in the leader's term, shows one of two things. From a member that never asked, that it had no floor. From one that asked, that its floor is gone, once it is at or past the highest answer it can have had and its catch-up is over. Two weaker forms lost, each to a seed of the search:

- **Wait for the next answer to be sent** (seeds 184 and 212). A report that came late, too soon after the last answer to be answered again, was the last with the flag. The leader waited for ever.
- **Count a voter until it says that it holds a floor** (seed 614). A follower took the leader with its log empty, stored a floor, failed to join the log, and canvassed. It had sent no append position, so nothing had told the leader. The leader gave up, and nobody was elected again.

**The second way out is for voters that can no longer join.** The live log goes on past where the leader's recording stopped, for as long as one member follows it. A replay of that recording ends at the stop. A member below it can then reach the live log by no path, and never clears its floor behind this leader. It goes on canvassing, which keeps the leader's quorum active. An election can still make a leader: a member that holds a floor votes once every voter has reported, for a candidate whose log is at least every other's (ADR 0145). So the leader leaves when every other voter reports, each that may hold a floor is off its live log, and none of those has the longest log. It waits 10 s first, because a member that is joining passes through the same state for a moment.

**One state needs an operator.** A member that may hold a floor has recorded past the leader's stop, and lost its image of the log before its floor cleared. It has the longest log of those that count, does not stand, and votes for nobody behind it. The window is short: a floor clears in well under a second after a member joins. The leader can tell, from that member's reports. `cluster.leader_waits_on_member` names it, `doctor` says to replace its log directory, and `docs/how-to/run-a-cluster.md` has the step.

**That step must not cost a committed entry, with one more failure either.** What the member holds past the leader's log was never committed. What it holds below that may be, and its copy goes with the directory. So the leader names it only while a quorum without it holds all that the leader's recording does, and every voter is heard. An earlier form named it with a voter stopped and far behind. Had the leader's disk then been lost, that voter could have been elected without entries the cluster had committed. With two such members the leader names the second once the first is replaced and has taken that log again.

**The wait has no time limit.** It ends by the ways above, or when the leader's active members fall below a quorum. It lasts while a voter that is needed is stopped or out of reach, which `doctor` says too.

**A voter stopped just before the disk fills leaves nobody leading.** The leader counts a voter that it heard within the last 10 s, so with the first way out it can give up on the word of a voter that has stopped since. When the one other voter that runs may hold a floor, nobody leads until the stopped voter runs again. The cluster could commit nothing in that state if the leader led on, and nothing is lost. But two of three run, and no counter said which member to start. `cluster.voters_silent` (id 215) now has a bit for each voter that a member without a leader has not heard for 10 s, and `cluster-no-leader` in `doctor` names them. That finding used to say that fewer than a quorum run, which is false here. The gauge shows what a member has heard, and no rule reads it.

**What stays open.** Two reads of the code asked in which states no member could be elected again. These are left, none of them reproduced: they are reasoned and not shown. Each needs a member that holds a vote floor, in a new cluster or after a log directory was replaced, and at least one failure more.

- **A floor above all that this leader has.** An earlier leader with a longer log gave it, and that log was lost. The member stops asking once this leader answers, so this leader takes it that the floor is gone, and gives up too early.
- **The leader is stopped, or loses its quorum, while it names a member.** No leader is left to name it. The same two members could stop a cluster before this record, when any leader was lost.
- **A second member without room.** If its recording as a follower stopped below its floor's answer, or was refused, it neither shows that it holds no floor nor stays active for the 10 s. `doctor` on the leader says to run `doctor` on each voter, and a restart with room ends it. Work item 528 is about that follower.
- **A log that no longer begins at position 0.** An empty member cannot take it by a replay. That was so before this record, and is work item 365's.

In the first two no counter names the member to act on once nobody leads. That is work item 824, with a record of its own.

The other cases in which a member withholds were read against this rule:

- **A member that lost its log (ADR 0145)** withholds while its log is empty. The first way out does not count it, and the second counts it as one that may hold a floor.
- **A member that holds nothing (ADR 0174)** waits for every voter's report. A member that stands aside goes on canvassing, so it is heard.
- **A member that owes a truncation (ADR 0148)** does not stand either. The two reasons are independent, and each ends by itself.
- **The member that gives up** led, so its log holds something and it held no floor. Standing aside is in memory alone: a restart forgets it, and the member then stands as any member does.

## Why no version moves

- **`spec/cluster.md` stays at version 3.** No message, field, entry or file changes. The other members see a log publication that closes and a canvass position, as from a leader that lost its quorum. A cluster whose members are of both builds elects as before. ADR 0195 lets a behaviour refined within what a version's readers accept land in a 0.1.x by its own ADR.
- **A new value of a gauge follows ADR 0102.** An older `doctor` that reads 6 says that it does not know the cause and to run the driver's own version.
- **The public API only grows.** In a 0.1.x a new field of a public struct, a new variant of a public enum and a new required method of a public trait are each a change, and not an addition, by ADR 0195. So the count, the wait and the member it waits on are methods, `Consensus::leader_recordings_stopped`, `Consensus::leader_waits_for_voters` and `Consensus::leader_waits_on_member`, and no fields of `Counts`. The gauge's value is `Consensus::election_cause_code`. `ElectionCause` keeps its variants, so `election_cause` returns `QuorumLost` for this cause and says so. `Io::log_recording_stopped` has a default, which says that no recording stops. 0.2.0 can give each its natural place.

## Alternatives considered

- **Not stand while its recording is stopped.** No timer and no repeat, and the remedy is a restart. It lost to the longest log: three running members would elect nobody until an operator came.
- **Stand again after 20 s each time.** Simpler by one shift. It lost because it uses up a member's 1,024 recordings within hours.
- **Not keep a recording that holds nothing.** It would end that path in the member's own table, and it needs no new version. It lost for two reasons. The table names an empty recording so that a truncation purges it in order, and one left out could stay in the catalog after a recording that was purged, which a start refuses. And each attempt also takes a slot of the driver's catalog, which nothing gives back, so the attempts need a pace in any case.
- **Give up at once, whoever can vote.** It lost to the search above.
- **The first way out alone.** An earlier form of this record had only that, and argued that no other election could make a leader. That was wrong: ADR 0145's case can. Five voters in memory waited for ever.
- **A time limit on the wait.** It would promise that no leader without room leads for longer than a stated time. It lost because it trades a leader that waits for followers that can never vote: where a member off the live log has the longest log and may hold a floor, no leader would come.
- **Have the leader append nothing once its recording has stopped.** It would keep the live log at the stop, so that members could still join. It lost because entries already in the publication when the write fails are past the stop in any case.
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

- A cluster of three whose leader's disk fills commits again by itself. A cluster's only voter has nobody else to elect. It waits all the same, since it finds out whether it can record only by leading a term, and each try costs a recording.
- `cavalry run` does not end the member. It ends a member whose duty cycles fail for 10 s, and one that gave up has none that fail. If the full disk also refuses a file the member must write, its cycles do fail, and `cavalry run` ends it with that error.
- The member that gave up follows with a disk that is still full. Its recording as a follower stops too, and it stays behind until it is started again. That is work item 528's.
- With one member stopped and another without room, no quorum can write, and nothing commits until one of them can.
- **One case waits for a mend in the driver (work item 821).** When the driver could not write a recording's stop, it refuses the replays of that recording until it starts again. A member with the longest log then leads and cannot pass it on. The remedy is the one `doctor` gives for `cluster-recording-stopped`: free space, stop the member, and start it again. This was found by reading the code and has not been reproduced.
- **Open client sessions end in one case: when the member without room holds entries that no other running member has.** The cluster then has no leader that serves for the 20 s the member stands aside, the term in which it passes its log on, and the election after it: about 30 s in memory. A client waits 20 s for the next leader's event, reports the session closed, and has to connect again. Where the others hold the whole log, one of them leads within a second and the sessions go on. Before this record the same state ended no session and committed nothing until an operator came.
- **The two 20 s have different reasons.** The client's is twice the leader heartbeat timeout, so that an election after a lost leader fits into it (ADR 0117). The member's is the same figure, so that the others have time to elect without it: they need at most the leader heartbeat timeout, a nomination delay and the election timeout, 11.5 s. So the time aside could be shorter than the client's wait. That alone keeps no session: with 12 s in place of 20 s the 30 s become about 22 s.
- Revisit when a member can take a new recording for a stopped one, or when 0.2.0 reopens the API. Revisit the 20 s when what follows the time aside, the term that passes the log on and the election after it, fits into what a client's wait leaves: below 8 s, with 12 s aside.

## References

- Work item 808. Work item 807's test of a full disk under `cavalry run`. Work item 528, the follower's half.
- `spec/cluster.md`, "The commit position", states 0, 1, 5 and 8, "Counters" and "Values".
- ADRs 0082, 0089, 0091, 0102, 0145, 0148, 0161, 0163, 0174 and 0195.
- `docs/how-to/run-a-cluster.md`.
