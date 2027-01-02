# 0238. Have a candidate that a longer log voted against wait before it stands again

- **Status:** Accepted
- **Date:** 2027-01-02
- **Invariants affected:** 3, 6
- **Supersedes:** none. Amends ADR 0105 in one rule: when a candidate that lost its
  ballot may stand again. Changes `spec/cluster.md`: the rows of states 1 and 3 in
  "Roles and the election", "How long an election takes", and the row of the election
  timeout. No message changes, no vector changes, and the page stays at version 3.

## Context

**A cluster of five could elect no leader for good, with every member running and no log
lost.** A leader holds entries that no other voter holds, and the others stop hearing it.
As they begin to elect, about 10 s later, it is heard again. Call it L, and the first of
the others that stands A.

1. L's log is ahead of A's, so L votes against A. A vote against ends the ballot at once
   (ADR 0105). A canvasses, and stands again within half the election timeout, 500 ms, on
   the reports that it still holds (ADR 0106).
2. The three that voted for A are in follower ballot. They wait the election timeout,
   1 s, for A, and they send no canvass position while they wait. A's next request
   arrives before that second is over, they vote for it, and their wait begins again.
3. L began its election after the three had stopped canvassing. It has heard A alone. L
   and A are two of five, which is no quorum, so L may not stand ("Logs compared"). Two of
   four are none either.

A wins no ballot that L's vote reaches in time, L can never stand, and nothing else ends
it. In a cluster of three, L and A are a quorum, and L stands. That is so after a cut.
Where L was stopped and started again, it stands only once it has heard every other voter,
or on a quorum's reports after the startup canvass timeout, 60 s. So three voters had no
leader for a minute too, and that after a plain restart.

**The old leader need not come back for it.** Any voter with the longest log can be L. A
reader of this change stopped the leader for good, in memory, with the others' logs cut off
from it one after the other, so that their ends differed. 90 s later 98 of 1,500 seeds had
no leader with five voters, and 320 of 1,500 with seven. With the rule below none had.

Work item 850 had found it after a restart, and no mend was built. The search of work item
913 found it after a cut, in a seed in which the cluster still had no leader
13 minutes after every fault was gone, more than 800 terms later. Any start of one member
other than L ended it, and a start of L did not. An operator cannot be asked to know that.

**What has to hold,** as work item 943 states it: where every member runs and hears every
other, with messages at most 500 ms late, and a quorum of the voters holds a log and no
vote floor, every member follows one leader within 30 s, or within 90 s where a member was
started in the minute before.

## Decision

**A candidate that a voter with a log ahead of its own voted against does not move to
nominate until the election timeout, 1 s, has passed since it read that vote.** The vote
message carries the voter's log, so the candidate can tell. The voters that voted for it
began their wait before it read the vote against, or a message's way later, so they
canvass before it asks them again. L then hears them and stands, and no voter's log is
ahead of it.

**Where messages arrive late the rule still holds, up to a limit.** A voter that reads
the request after the candidate has read the vote against begins its wait later than the
candidate does, and the next request can reach it first. The candidate asks again only
after its wait and a delay of up to 500 ms, drawn anew each round, so a later round leaves
such a voter the time to canvass. One is enough in a cluster of five: L, A and it are a
quorum. That is by reasoning. In the test below every seed elects within 30 s while
messages are up to 500 ms late. Where they are as late as the election timeout, 1 s, votes
miss their ballots, and some seeds elect nobody within a minute with the rule or without.

The wait is one election's: a member that begins again at init does not have it. In the
wait the member canvasses, votes and follows a leader as any member in canvass does.

**Nothing else changes.** Who may win, the one vote a member casts in a term, and what is
stored before it is sent are as they were. Two candidates whose logs are the same, which
is the split vote that ADR 0105 is for, stand again at once as before.

**A cluster of mixed versions** works, and has the rule for each candidate that runs this
build. A candidate of an older build stands again at once, so the case can still come
while one runs. No message and no version number changes.

## Alternatives considered

- **Have a member in follower ballot canvass too.** Lost. L would hear the three at once.
  But a canvass position names the term its sender voted in. In a cluster of five with two
  voters stopped, a voter that holds a vote floor can read that before the candidate's
  request, and then refuses its vote: a new way to stand still. It also adds a message to
  each other member to every election.
- **Have a member in follower ballot answer the canvass position of a member whose log is
  ahead of its candidate's.** Lost. It was read and not broken. It adds a message that is
  sent in one state alone, where this rule changes no message and moves one member.
- **Keep the voters' wait running when they vote for a second request.** Lost. They would
  canvass after 1 s whatever the candidate does. A voter would then leave a candidate that
  has just asked and may win, and a healthy election after a split vote would lose votes.
- **Have every beaten candidate wait.** Lost. It is the second that ADR 0105 took out of
  the split vote, which is not rare.
- **Have a candidate that has heard a longer log never stand.** Lost. The member with the
  longer log may stop, or owe a truncation, and then nobody would stand. The wait ends by
  itself.
- **Let a quorum lead over a vote against.** Lost in ADR 0105, for its reason: a vote
  against can come from a log that is ahead.
- **Tell the operator which member to start again.** Lost. It is an outage that does not
  end by itself, and the one member a person would think of first, L, is the one whose
  start does not end it.

## Evidence

Every number is of 2027-01-02. The runs in memory are on GitHub's Linux and macOS runners,
with the same counts on both, in the model's own milliseconds.

- **The case alone, in memory,** `crates/cavalry-raft/tests/outvoted_candidate.rs`, 300
  seeds each, the leader heard again 9.8 to 10.1 s after it was cut off. "No leader" is none
  within 60 s. In the last rows each message takes up to that much longer, from the cut on:

  | Voters | Entries at the leader alone | Messages late by up to | No leader, before | No leader, with this rule | The longest, with this rule |
  | --- | --- | --- | --- | --- | --- |
  | 5 | 3 | 0 | 40 of 300 | 0 of 300 | 1,736 ms |
  | 5 | none | 0 | 0 | 0 | 477 ms |
  | 3 | 3 | 0 | 0 | 0 | 785 ms |
  | 5 | 3 | 50 ms | 14 | 0 | 1,914 ms |
  | 5 | 3 | 100 ms | 1 | 0 | 2,701 ms |
  | 5 | 3 | 200 ms | 2 | 0 | 13,534 ms |
  | 5 | 3 | 500 ms | 0 | 0 | 28,082 ms |
  | 5 | 3 | 700 ms | 0 | 0 | 35,139 ms |
  | 5 | 3 | 1 s | 10 | 4 | not within 60 s |
  | 5 | 3 | 2 s | 255 | 259 | not within 60 s |

  The test holds the rows to 50 ms and the one of 500 ms. The others were measured once.
  With four voters a reader's own cut left 214 of 1,500 seeds with no leader within 60 s
  without this rule, and none of 1,500 with it.
- **After a restart, in memory,** `crates/cavalry-raft/tests/longest_log_back.rs`, 70 cases
  each: L is stopped, and started again up to 400 ms before the first of the others stands.
  "No leader" is none within 30 s:

  | Voters | Messages take up to | No leader, before | No leader, with this rule | The longest, with this rule |
  | --- | --- | --- | --- | --- |
  | 3 | 20 ms | 28 of 70 | 0 of 70 | 1,676 ms |
  | 3 | 200 ms | 7 | 0 | 3,093 ms |
  | 5 | 20 ms | 34 | 0 | 1,771 ms |
  | 5 | 200 ms | 17 | 0 | 3,261 ms |
- **The same with one more voter stopped,** which is outside what has to hold, measured
  once. L cannot hear every voter, so it waits the 60 s. Before, 7 of 70 with three voters
  and 70 of 70 with five had no leader within 90 s. With this rule one of the 140 had none:
  L lost its ballot to a candidate that stood at the same moment and waited another 60 s,
  and a leader came after 120.6 s. That second wait is work item 953.
- **Over drivers, after a restart of L,** `crates/cavalry-raft/tests/outvoted_drivers.rs`,
  which runs each member's duty cycles in the order that makes the case. On GitHub's Linux
  runner, without the rule, no leader came within 30 s in 10 of 10 runs with five voters
  and in 9 of 10 with three; in the tenth one came after 10.6 s. With it L led in 20 of 20
  with five and in 20 of 20 with three, after 1.5 to 3.0 s. An earlier form of the scene,
  with five voters alone, ran on the macOS runner too: no leader in 10 of 10 without the
  rule, and one in 20 of 20 with it.
- **The search of work item 913,** seeds 1 to 23,000, each run without late messages and
  with them. It ends each seed by taking every fault away. Without this rule 5 of the
  46,000 runs had no leader at the end for this reason, and with it none.
- **The promises of delivery** are broken about as often, and in the same kinds. The search
  plans schedules that break one, which work items 908 and 913 are for. In the 20,000 seeds
  from 3,001 on without late messages, 2,619 broke one without this rule and 2,627 with it:
  57 only without, 65 only with. With late messages it was 4,774 and 4,777: 64 and 67. A
  seed's run differs from the first ballot that the rule changes, so seeds move in both
  directions.
- **Not shown:** how often a cluster over drivers meets the case. L has to come back
  within the fraction of a second in which the others elect, and has to miss what they
  canvassed before. In memory a cut of 10 s loses those messages. By reading, a driver
  brings them after a shorter cut, and after a longer one holds the images back for 10 s
  more, so a plain cut should hardly make it. A restart of L at that moment makes it, and
  that is the scene over drivers.

## Consequences

An election in which a longer log that had not been heard votes against the first
candidate takes up to about a second longer where messages are on time, and ends. No
person is needed for it. The operator's pages no longer say to start a stopped leader
within 5 s, or to wait until another leads.

The wait and the voters' wait are both the election timeout. Whoever makes one of them
shorter or longer has to keep the candidate's at least the voters': the test in memory is
red otherwise.

**Revisit** when the election timeout is made a configuration key, or when a cluster is
seen whose candidates lose ballots for longer than the bound above while every member runs
and hears every other.

## References

- Work item 943, with the property, its bound and the runs; work item 850, which had it
  after a restart; work item 913, whose search found it; work item 953.
- `spec/cluster.md`, "Roles and the election", states 1, 3 and 4, "How long an election
  takes", and "Logs compared".
- ADR 0077, which set the ballot; ADR 0081, which set nominate; ADR 0105, which this
  amends; ADR 0106, which has a beaten candidate keep its reports.
