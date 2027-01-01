# 0211. Ship 0.1.0 with four known limits of a cluster, and say them in its pages

- **Status:** Accepted
- **Date:** 2027-01-01
- **Invariants affected:** 3, 4, 5, 6
- **Supersedes:** none. It adds to ADR 0195, "What 0.1.0 does not hold".

## Context

Every check of 0.1.0 was green at commit fc18ee8a. In the night before the tag, four limits
of a cluster were found in that commit's code:

1. `cavalry doctor` can give a wrong reason when a cluster elects no leader.
2. A cluster of one member starts and leads, and commits nothing.
3. A new cluster can elect no leader when its first leader loses its log directory in the
   cluster's first moments.
4. A cluster can go without a leader for a minute or longer when its leader stops and is
   back about 10 s later, as the others begin to vote.

None of them delivers a message wrongly or loses a committed entry, so none of them blocks
a release by itself (`CLAUDE.md`, invariant 1). One way out of the third, a new cluster, can
give up committed entries. It is a way out in the cluster's first moments alone, and for a
member whose log directory is gone for good.

The pages at fc18ee8a said things that these limits make untrue. The README said that a
leader whose process ends "is replaced in about 11 s". A release's README, book and packages
are frozen at its tag.

## Decision

0.1.0 ships with the four limits, and its own pages say them. The README names the two that
a reader is most likely to meet. [Known limits of a cluster in
0.1.0](../explanation/where-cavalry-is-and-what-is-left.md#known-limits-of-a-cluster-in-010)
names all four, and beside them one that was known before: a leader whose log directory has no
room. [Run a cluster of three members](../how-to/run-a-cluster.md#when-it-does-not-work) has
the steps. The how-to pages that stop a leader say when to start it again. No behaviour changes, and every check of a release runs again at the new commit.

Work item 371 holds the owner's decision.

## Alternatives considered

- **Ship fc18ee8a, and name the limits in the GitHub Release's text alone.** That text can
  be changed after the release, and the packages cannot. Lost: a reader of the README or the
  book would be promised what the fourth limit breaks, for as long as 0.1.0 is used.
- **Hold 0.1.0 until the limits are mended.** The mends of the third and the fourth change
  the rules of the election, and each needs a seeded search of its own. Lost: that is about a
  week by the leading session's reckoning, and no limit is a wrong delivery.
- **Mend the first or the second before the tag.** Lost: either is a change of behaviour or
  of a counter, which needs its own tests, and the third and the fourth would stay.

## Evidence

All of it is at fc18ee8a, on one Mac, on 2027-01-01, but for the seeded search that found the
third and led to the fourth. That search ran 2,000 seeds on the code of work item 808, which
is for a later version, and five were red. The five ran again on fc18ee8a's consensus code.
Three of them were red there by the third limit. The whole search has not run on fc18ee8a's
code. The tests of the fourth were written for it, and ran on that code.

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

## Consequences

- The list has the main limits found by 2027-01-01, and is not complete. The book says so. Work
  items 528, 824 and 850 hold more that were known on that day, most of them by reading the
  code and not by a run.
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
- The fourth has not been made on running drivers. Its words say so.
- The third is work item 824's to mend, and the fourth is work item 850's.
- Revisit when a later version mends one of them: its page then says which version does.

## References

- Work items 371, 528, 808, 824, 847 and 850.
- [ADR 0195](0195-freeze-0-1-0s-surfaces-state-what-0-1-x-promises-and-carry-the-linked-crates-notices.md),
  "What 0.1.0 does not hold".
- [ADR 0161](0161-hold-a-members-vote-floor-until-it-has-joined-the-live-log-and-then-clear-it.md),
  whose Consequences accept that a new cluster's followers can elect no leader.
- [Cut a release](../how-to/cut-a-release.md).
