# 0227. Count a member's report, and not its log, toward a commit

- **Status:** Accepted
- **Date:** 2027-01-01
- **Invariants affected:** 1
- **Supersedes:** ADR 0121 on one point: its promise on stale replies ends at a term that is
  led again. It states what ADRs 0083, 0145 and 0174 rest on

## Context

A leader calls an entry committed when a quorum of members has reported a position past it. A
member can lose its log just after it reported, and its report can still be on its way. Then the
leader counts a log that is gone. ADR 0145 knew of that, and answers it with the vote that such
a member withholds. `spec/cluster.md` did not say it. A reader could take "committed" to mean
that a quorum of logs holds the entry at that moment.

The search of work item 899 took it so, and one of its first 2,400 seeds was red for it.

The page also said that a term is never reused. ADR 0174 knew better: a quorum that loses its
logs loses the terms it stored with them. Its test
`a_quorum_that_lost_its_logs_leads_a_term_a_second_time_and_the_check_fails` shows a term led
twice. The search met it too, once its members were started again in the course of a seed.

## Decision

`spec/cluster.md` says it under "The commit position": the leader counts the report and not the
log. A member that lost its log counts at the position it reported until the leader reads its next
report, a lower one included, or until the last one is as old as the leader heartbeat timeout,
10 s. So fewer logs than a quorum can hold an entry as it is called committed. What is to keep
the entry, while a voter that holds it keeps its log, is the vote that such a member withholds.
Work item 908 has cases in which it does not. A member whose log was truncated at its end, which
its start does not miss, withholds nothing.

**A term can be led again,** and the page says so under "A term that is led again". When every
voter that stored a term has lost its log directory, a member that never heard of the term can
lead it. The positions are then written again under the same term. The page names what follows
for a member that kept entries of the first leadership, for a client and for a session id.

**The search's check** allows one leader and one vote to a term for as long as any member, a
stopped one and a standby among them, stores that term or a later one. After that it forgets
the term.

No code changes. The page stays at version 3 (ADR 0195): no message, field or encoding changes,
and nothing that a reader of that version accepts. What members do already is stated more exactly.

## Alternatives considered

- **Leave the page as it was.** Lost: what the page does not say is a fault in the page, and a
  test was written against the wrong reading of it.
- **Have a leader count a log only while it is there.** Lost: a leader knows of a log by its
  reports alone, and a report is on its way for some time.
- **Have a member compare the first event of its term with the leader's.** It names the leader
  and the session of its log, so the two leaderships can be told apart with no change of a
  message. Not for 0.1.0: nobody has written it. Work item 909 has it, and a second way, in which
  a candidate takes a term that no lost leadership can have used.
- **Excuse a second leader once the first leader's voters lost their logs.** Lost to the
  narrower rule: a member that kept its log and stores the term would then go unnoticed.

## Evidence

**Seed 2818 of the search,** five voters, so three are a quorum. Times are the run's own, in ms.

| Time | What |
| --- | --- |
| 234706 | Member 1's log ends at 386784 |
| 234759 | Member 1 loses its log directory |
| 235316 | Member 0's log reaches 385344 |
| 235763 | Member 1's report of 386784 arrives at the leader, member 2, which calls the entry that ends at 385344 committed |

Members 2 and 0 hold the entry then. Each report was true when it was made.

**A term led again.** In seeds 1001 to 4000, with members started again in the course of a seed, a
term was led twice in 17 seeds: 15 with three voters and 2 with five. Each time no member stored
that term or a later one when the second leader stood for it.

**What the search has not been seen to find.** In seeds 1 to 100 it found nothing with either of
two changes that let a member vote twice in a term: a member that lost its log votes whatever
term a voter named, and a vote is sent before it is stored. Its check of one leader to a term was
seen red in a scene written for it, in 5 of 8 seeds: a stopped voter still stored the term.

**A standby that kept the first leadership's entries.** In ten runs in memory, three voters and a
standby, it joined the second leader of the same term and truncated nothing, and its log differed
from the leader's. While the leader's log was the shorter one, `cluster.join_position_mismatches`
rose about ten times a second. Once it was longer, nothing said it. That a log directory that is
found again does the same is by reading.

**Which test holds which end:**

- **A report as old as the timeout counts no more:** the vector `commit-position-inactive-member`
  of `spec/vectors/cluster.json`, with a report 10 s old.
- **A newer report takes the older one's place, a lower one included:** no test holds it for the
  count. It is so by reading. With a leader that counted a member's higher report until it was
  10 s old, every test in memory stayed green. Work item 904 is to add one.

## Consequences

- "Committed" says what a quorum reported. A test that compares it with the logs has to count a
  member that lost its log for as long as its report can count.
- After the voters of a leadership have lost their logs, a standby that kept its log, and a
  log directory that is found again, are not started beside the new leader. Each of those two
  members starts on an empty log directory. A directory that is found again is started on only
  before a leader has been elected without it. An operator cannot see that none was, once a
  voter was started on an empty directory since the loss. So the directory is used only while
  no voter was, and in one state besides: it is the last leader's, that member was started on
  no other directory since, and every voter that was started on an empty one still holds its
  vote floor, so that it withholds its vote. `docs/how-to/run-a-cluster.md` has the steps,
  under "After a quorum has lost its log directories".
- A program that has read replies of the first leadership can read a later one of the second as
  if it were of the same one.
- This is the case in which no voter that held the entries kept its log. Work item 908 is for the
  other: a voter kept its log, and runs in memory show the entry written over all the same.

## References

- Work item 899, and `crates/cavalry-raft/tests/quorum_loss_search.rs`.
- `spec/cluster.md`, "The commit position", "A term that is led again" and "A member that lost
  its log".
- ADRs 0083, 0121, 0145, 0174, 0195 and 0225. Work items 908 and 909.
