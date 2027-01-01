# 0211. Ship 0.1.0 with the known limits of its cluster, and say them in its pages

- **Status:** Accepted
- **Date:** 2027-01-01
- **Invariants affected:** 3, 4, 5, 6
- **Supersedes:** none. It adds to ADR 0195, "What 0.1.0 does not hold".

## Context

Every check of 0.1.0 was green at commit fc18ee8a. In the night before the tag, these
limits of a cluster were found in that commit's code:

1. `cavalry doctor` can give a wrong reason when a cluster elects no leader.
2. A cluster of one member starts and leads, and commits nothing.
3. A new cluster can elect no leader when its first leader loses its log directory in the
   cluster's first moments.
4. A cluster can go without a leader for a minute or longer when its leader stops and is
   back about 10 s later, as the others begin to vote.
5. A cluster of five can elect no leader, or commit nothing, while two members are stopped and a
   third has an empty log directory: when the two were stopped before the third started, and
   also where one link is about 100 ms slower than the others.
6. After a network cut, a cluster of three can be without a settled leader for a time that grows
   with the cut.

None of them delivers a message wrongly or loses a committed entry, so none of them blocks
a release by itself (`CLAUDE.md`, invariant 1). One way out of the third, a new cluster, can
give up committed entries. It is a way out in the cluster's first moments alone, and for a
member whose log directory is gone for good.

In the same night two runs showed a fault that is no limit of this kind: `cavalry record
--delete` on the recording of a member's own log can lose committed entries, and `cavalry
doctor` names that command on a filling disk. That is a fault of invariant 1. This record
gives its evidence below, and does not decide what 0.1.0 does about it.

Two runs more showed a cluster that elects a new leader and then commits nothing, because no
running follower holds all of that leader's log. This record does not decide that either.

The pages at fc18ee8a said things that these limits make untrue. The README said that a
leader whose process ends "is replaced in about 11 s". A release's README, book and packages
are frozen at its tag.

## Decision

0.1.0 ships with these limits, and its own pages say them. The README names the two that
a reader is most likely to meet. [Known limits of a cluster in
0.1.0](../explanation/where-cavalry-is-and-what-is-left.md#known-limits-of-a-cluster-in-010)
names them all, and beside them two that were known before: a leader, and a follower, whose
log directory has no room. [Run a cluster of three
members](../how-to/run-a-cluster.md#when-it-does-not-work) has the steps. The how-to pages
that stop a leader say when to start it again. No behaviour changes, and every check of a
release runs again at the new commit.

Work item 371 holds the owner's decision.

## Alternatives considered

- **Ship fc18ee8a, and name the limits in the GitHub Release's text alone.** That text can
  be changed after the release, and the packages cannot. Lost: a reader of the README or the
  book would be promised what the fourth limit breaks, for as long as 0.1.0 is used.
- **Hold 0.1.0 until the limits are mended.** The mends of the limits of the election
  change its rules, and each needs a seeded search of its own. Lost: that is about a
  week by the leading session's reckoning, and no limit is a wrong delivery.
- **Mend the first or the second before the tag.** Lost: either is a change of behaviour or
  of a counter, which needs its own tests, and the limits of the election would stay.

## Evidence

All of it is at fc18ee8a, on one Mac, on 2027-01-01, with two exceptions. The runs of a
follower without room, and those of a deleted log, ran on product code that differs in
comments and message wording, as they say below. And the seeded search that found the third
and led to the fourth ran 2,000 seeds on the code of work item 808, which is for a later
version. Five were red, and three of the five were red on fc18ee8a's consensus code too, by
the third limit.

The search then ran on fc18ee8a's own consensus code, in memory, 1,000 seeds without full
disks: 997 were green, and three were red, 466, 639 and 700, all by the third limit. No
check of safety failed. That counts the faults the search draws, and not what 0.1.0 does
under every fault. It deletes no recording, and it does not run the code by which a member
reads its log back at a start, so it could not have found the loss of entries below. Nor
does it ever refuse an append, as a real publication does while nobody has joined it (work
item 855). Work item 824 has the run.

- **The first limit.** Three `cavalry run` processes: two of three ran, nobody led, and both
  printed that fewer than a quorum run or reach each other. The stopped member was started
  on the log directory it kept, and every election was closed 1.1 s later. In memory, five
  seeds held that no committed entry is lost. With the member started at once in place of 20 s
  after its stop, the old leader led on, and `doctor` on the new member counted it among the
  members to start or restart: one run of three processes, and five seeds in memory in which
  it committed nothing it appended until the third member was back (work item 808).
- **The second.** One `cavalry run` process led for 30 s with its append and commit position
  at 0, and a client was refused after 20 s (work item 847).
- **The third.** Three seeds of a seeded search in memory, with messages up to 200 ms late. In two,
  the leader's log directory was lost 17 or 18 ms after its election closed. In the third it
  was lost before a follower had taken that leader. Nothing was committed in any. Then on
  drivers, three drivers and three members in one test process, twice at the first try: a
  relay lost the first leader's answers and nothing else, three entries were committed, the
  leader's log directory was replaced, and nobody led in the 25 s watched. Started again on
  the directory it had lost, the member ended it 20 of 20 times in memory and once on drivers,
  where a leader came after 0.5 s and every service read all the entries. Without the relay
  a try on drivers did not make the state. Starting each member again on the directory it has
  then changes nothing (work item 824).
- **The third, later in a cluster's life, in memory alone.** Three voters that had served: one
  on a new log directory and still holding its vote floor, one that lagged by a committed
  entry, and then the leader's log directory lost. In 20 of 20 cases no leader was elected in
  240 s. With that floor already ended, 0 of 20 were without a leader.
  The lost leader, started again on the directory it had lost, ended it in 20 of 20, with every
  committed entry on every member.
- **A follower without room.** Work item 807's test of three `cavalry run` processes, 20
  runs on one Mac and 2 in a Linux container, on product code that differs from fc18ee8a in
  comments and message wording alone. The test is not in the tree yet. In all 22 the
  follower's append position was the same 12 s after the space was freed, and the other two
  went on committing. Stopped and started again on its log directory, it followed the
  leader, and its service read every entry. In one run more, `cavalry doctor` on that member
  printed `WARN recording-write-failed`, did not say that it was behind, and printed
  `recording-over-half` with the commands that stop and delete a recording, for the member's
  own log. By the code, `log-directory-space` names `--purge` and `--delete` in the same
  way (work item 852). That it stays behind for longer than 12 s is by reading (work item 528).
- **Deleting a member's own log.** Three `cavalry run` processes on one Mac, two runs, on
  product code that differs from fc18ee8a in comments and message wording alone. In the
  first run member 2 was stopped, with the log to position 10592. Members 0, the leader, and
  1 committed past 75488. `cavalry record --stop 0` and `--delete 0` on member 1 were both
  done. Member 1 was stopped, the leader was killed, and members 1 and 2 were started.
  Member 1 held no vote floor and voted, and member 2 was elected in term 1. Of the numbers
  answered to the client, 734, from 108 to 841, were in no member's log at the end. The 734
  come from the counts of the logs. In the second run the test's own check named the loss:
  707 of 822 answered entries were in no member's log. `cavalry doctor` on member 1 exited 0
  and warned of connections alone. By the code, a start takes a member's missing last
  recordings for a truncation that its stop cut short (`spec/cluster.md`, "A member's
  start"), so the log does not count as lost and the vote is not withheld (work item 853).
  By the same reading `--truncate` shortens the log with no sign at all, unless the log then
  ends below the member's snapshot.
- **The same with member 1's whole log directory removed,** one run: the member withheld its
  vote, and no entry was lost. Nobody was elected for 85 s without the old leader. When it
  came back it was elected, but the election did not close within 90 s, and the cluster
  answered nobody: the members stood as in the next entry.
- **A new leader that commits nothing.** Three `cavalry run` processes on one Mac, one run
  of each case, on the same product code, 90 s watched in each (work item 857):
  - The followers were killed 2 s before the leader, with their logs at 10208 and 11168 and
    the leader's at 47936. All three were started on their own directories. All logs reached
    48416, and the commit position stayed at 0.
  - One follower had been killed earlier, with its log at 10016. The leader was killed and
    stayed down, and that follower was started again. Both logs reached 57920, and the
    commit position stayed at 57344.
  - In neither did the check for lost entries run, since it comes after the cluster has
    settled. Both ended with logs past the last answered entry. A leader killed while both
    followers kept up was replaced in every run of work item 807's tests.
- **A follower without room, moved to a copy of its log directory,** one run: stopped,
  copied whole to a disk with room, and started on the copy, it came level, and its service
  read all 3,396 entries.
- **The fourth, in memory alone,** over 20 seeds, three voters and five, and messages up to
  1, 20 and 200 ms late:
  - A leader back 0.1 s to 9.5 s after it stopped: 0 of 840 cases had no leader within 5 s.
  - A leader back 0 to 90 ms before the others' first vote, messages up to 20 ms late, ten
    cases at each moment. With five voters, 10, 10, 6 and 2 of them had no leader for about
    60 s or longer, at 0, 10, 50 and 90 ms. In 19 of those 28 none came in 120 s, and none
    came in 300 s where a test waited that long. With three voters, 7, 7, 4 and 0 of them had
    none for about 60 s, the startup canvass timeout.
  - Three voters, messages up to 200 ms late, 0 to 2 s before that vote: 6 of 220 had no
    leader in the 90 s tried.
  - A leader back 100 ms to 2 s before the others' first vote: 1 of 840, with five voters and
    messages up to 200 ms late. It was back 9.9 s after its stop and 200 ms before the vote,
    and a leader came after 64.6 s.
  - A leader back after the others' first vote: 84 of 240 with five voters and messages up to
    200 ms late, up to a second after it, and 0 of 1,200 in every other setting.
  - A leader back once another member leads: 0 of 720.
  - The way out that the page gives ended 466 of 466 cases without a leader, the slowest
    after 4.4 s. Starting another voter again failed in 39 of 294, so the page does not give
    it.
  - No committed entry was missing in any case.
- **The fifth, in memory alone.** Two of five voters stopped after they had reported, one of the
  other three with an empty log. Only the candidate's messages to that one were late, and every
  other message took 1 to 2 ms. 20 seeds at each delay.
  - Late by 110, 150, 200 and 300 ms: no leader in 60 s, in 20 of 20 at each.
  - Late by 90 ms: a leader every time, after up to 49 s. By 50 ms: after up to 7.4 s. With no
    delay: within 1.3 s.
  - The same member with its log kept: a leader in all 80, within 1.9 s.
  - One of the two stopped voters started again, and the messages fast again: each ended 40 of
    40 within 2.5 s.
  - The two stopped before the third started, every link 1 to 2 ms, 60 s watched. With the leader
    started again too: no leader in 20 of 20. With the leader running on: it led and committed
    nothing in 20 of 20. With the third member's log kept: 0 of 40. One of the two started again
    ended it in 40 of 40, within 2.4 s. The member with the empty log is right to give no vote,
    since a stopped voter can hold a committed entry that the others lack (`spec/cluster.md`, "A
    member that lost its log").
  - Every link late by 110, 150 and 200 ms, or the members in two regions, in four ways: a leader
    in every one of 300 cases, within 1.7 s. So it needs one link slower than the others. The
    delays were fixed for each link. One that changes from message to message was not run.
- **The sixth, in memory alone.** Three voters. The one with the shorter log is cut off as it is
  about to stand, and stands alone for the whole cut.
  - Cuts of 60 to 65 s, ended at 200 moments spread over 5 s: longer than 10 s without one
    settled leader in 11, and 15.6 s at most. The others settled within 2 s.
  - Cuts of 60 s ended at a chosen moment: longer than 10 s in 1 of 10 in its ballot, 12.4 s, and
    in 0 of 10 in its nomination delay and in canvass.
  - Cuts of 10 minutes: 125 s when the cut ended in that member's nomination delay, in 1 of 10,
    124 s in its ballot, in 1 of 10, and 0 of 10 in canvass.
  - The shares are of cuts that begin as that member is about to stand, and not of all cuts.
  - No check of safety failed in the fifth or the sixth, and no committed entry was lost.

## Consequences

- The list has the main limits found by 2027-01-01, and is not complete. The book says so. Work
  items 824 and 850 hold more that were known on that day, by reading the code and not by a run.
- A reader of 0.1.0's packages finds the limits without a network.
- An operator has a rule to keep: start a stopped leader again at once, or wait until
  another member leads. No check holds it. A service manager that waits about 10 s before
  it starts a process again can break it.
- Every run had one members string. None had two side by side, as the promotion of a
  standby has while its last member is started again.
- `cavalry doctor` keeps its wrong reason in 0.1.0. No code changes, so the code is the code
  that every check had passed.
- The third can also come later in a cluster's life, and then 0.1.0 has one step alone: the
  lost log directory. Without it there is none, since a new cluster would give up all that
  the cluster committed: a committed entry can be on the member with the vote floor alone.
  The how-to says so, and
  `cavalry doctor` does not: its text for `cluster.vote_floor` names a new cluster, with what
  that gives up.
- The fourth, the fifth and the sixth have not been made on running drivers. Their words say so.
- The third is work item 824's to mend, the fourth and the fifth are work item 850's, and the
  sixth is work item 851's. Work item 824 has the tables.
- Revisit when a later version mends one of them: its page then says which version does.

## References

- Work items 371, 528, 807, 808, 824, 847, 850, 851, 852, 853, 855 and 857.
- [ADR 0195](0195-freeze-0-1-0s-surfaces-state-what-0-1-x-promises-and-carry-the-linked-crates-notices.md),
  "What 0.1.0 does not hold".
- [ADR 0161](0161-hold-a-members-vote-floor-until-it-has-joined-the-live-log-and-then-clear-it.md),
  whose Consequences accept that a new cluster's followers can elect no leader.
- [Cut a release](../how-to/cut-a-release.md).
