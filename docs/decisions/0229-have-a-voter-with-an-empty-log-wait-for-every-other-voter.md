# 0229. Have a voter with an empty log wait for every other voter, whatever term it stores

- **Status:** Accepted
- **Date:** 2027-01-02
- **Invariants affected:** 1, 4, 6
- **Supersedes:** ADR 0174 on one point: its narrowing of the wait to a member that stores no
  candidate term. Its point 2 on late reports is corrected under "What it does not close".
  ADR 0134 on one point: its rule that no member is started with an older string gets one
  exception. Their other rules stand.

## Context

ADR 0174 has a member whose log is empty stand and vote only once every voter has reported in
its election. It narrowed that to a member that stores no candidate term. Its reason is right
for votes: a stored candidate term is at or above every term the member could have voted in, so
it votes in no term twice.

It is no reason for the entries. A candidate term says which votes a member cast since it had
its log directory. It does not say that the member never lost another one, with entries that it
had acknowledged. Work item 908 found what follows with one log lost of three:

1. Members 0 and 1 commit an entry. Member 2 voted, and then held no byte of the log.
2. Member 0 loses its log directory. Members 0 and 2, both with empty logs, hear member 1 in an
   election, and each stores a candidate term.
3. Member 1 is stopped. Members 0 and 2 are started again on the directories they have.
4. Each stores a term, so neither waits. No log is heard. They elect a leader between them, and
   it writes other entries at the positions of the committed one. Member 1 kept its log all the
   time.

`docs/how-to/run-a-cluster.md` said of this state that the two elect nothing. That was not so.

## Decision

**A voter whose log is empty neither stands nor votes until every other voter of its members
string has reported in its present election, whatever candidate term it stores.** Then it votes
by ADR 0145's guarded case, as before. `withholds` loses the input `candidate_term`.
`cluster.voters_unheard` counts the voters for every member whose log is empty. The term in
which a member stands does not change: `candidacy_term` keeps ADR 0174's rule.

**It waits for every voter, and not for every member.** A standby counts toward no commit.

**One exception to ADR 0134's third rule.** A voter waits for the voters of its own string, and
no message carries a string. When a change makes a voter that still runs a standby, and another
voter loses its log directory before the change is complete, that other voter is started with
the older string. It goes to the new string once its election is closed behind a leader and it
holds no vote floor. The voter that becomes a standby is started with the older string too, when
nobody is elected without it. In every other change, a promotion among them, the voter that lost
its log is started with the new string. `docs/how-to/promote-a-standby.md` has the steps. The
strings stay one mark apart, because a change is not complete while a member runs with the older
one.

**The page stays at version 3** (ADR 0195). No message, field or encoding changes, and nothing
that a reader of that version accepts. A member withholds in more cases than before, which
every member of version 3 has to expect of another. A member built before this change stands and
votes as it did, so the rule holds what it promises once every voter is of a build that has it.

## What it does not close

**A message that is late,** one that its sender wrote before it lost its log, or before its log
held an entry that it holds now. It can be read late, or read in time and still counted, since a
report counts for as long as the election of its reader lasts. A vote names a term and not the
run whose request it answers. A report, a commit position and a new leadership term name a term
and not which leadership of it. And no report says what it answers, so the emptied voter cannot
tell a report that was written before its own run began. Such a message can still cost a
committed entry while a voter that holds it kept its log. `spec/cluster.md` says it under "What
a late message can do". The cases below are those known on 2027-01-02, and the list is not known
to be whole.

**One lost log of three voters is enough for it** where a report is read late, with this rule.
The emptied voter waits for every voter's report, and a late one counts as the report of its
sender. The change's reader ran it in memory, with the late message put in place by hand: the
voter that holds everything had reported a shorter log, before it held the last committed
entries, and its host then went out of reach. The entries were written over in 199 of 199 seeds,
and in 0 of 199 without the late report. In a new cluster, with a late report of an empty log, a
leader without the entries was elected in 579 of 579.

**Two lost logs of five voters are enough with no message read late.** An emptied voter heard a
third voter, which then took the entry and committed it with the leader, and was cut off. The
leader lost its log. The emptied voter still counted the older report, and the entries were
written over in 100 of 100 seeds, in memory. Where it heard the third voter once more, nobody
was elected, in 100 of 100. The search of work item 913 led to it, by a second vote in a term
in a cluster of three.

**What follows for the voter that kept its log,** with one lost log of three, 199 seeds. Started
again, it cut the committed entries, in 199 of 199. Running on, it refused the cut, in 199 of 199,
and `cluster.truncations_refused` rose.

**No clock bounds such a message, and no rule may rest on one.** An image ends 10 s after its
last activity by the reading driver's clock. But a member reads its streams before its timers,
and a report's age counts from when it is read. So a member whose process stood still reads a
frame of any age as fresh.

**ADR 0174's reason why a late report needs no check does not hold whole.** Its point 2 says that a
datagram still on its way at a member's start is dropped below the new image. That holds for a
datagram of data, and not where the setup frame that makes the image is itself late: the image
begins at the position that the frame names. Runs on drivers, ten rounds a case, had a new run
read the peer's stream from its first message after one late setup frame, in 10 of 10. They had it
read what the peer's sender had held back in 10 of 10, and a late datagram of data alone in 0 of
20. No cluster ran in them. How a network comes to hold a setup frame for so long was not shown.

Two designs against late messages were worded while this change was made, and each was broken by
its next reader. None is part of this change. Work item 913 first gives the search the means to
find such cases, and work item 908 stays open for the mend, which changes the protocol's version.

## Alternatives considered

- **Wait for every member, standbys too.** It also closes the case of the two strings with no
  step of an operator, and it keeps an entry that a standby alone still holds. It lost on what
  it stops. The repair of a lost voter leaves that voter in the string as a standby that never
  runs, and then each voter that loses its log would wait for it for ever. A new cluster would
  not elect before its standbys run, which two tests of `standby.rs` hold the other way.
- **Keep ADR 0174's narrowing, and have the operator keep the third member running.** It lost: a
  member stops by itself, and the cost is a committed entry.
- **Say in the how-to alone that the emptied voter starts with the older string "until it
  follows".** It lost in a run: the voter follows a leader before it has caught up, and going
  back to the new string then lost the committed entries in each of 199 seeds.
- **Carry the members string's voters in a message, so that a member can check them.** Not for
  0.1.0: it changes the protocol. It is a candidate for the version that closes late messages.

## Evidence

All of it is in memory, on one Mac. Nothing of it was made on running drivers.

**One log lost of three, no message late:** a leader without the committed entries in 199 of 199
seeds before, and in 0 of 199 with the rule.

**The two strings,** a leader that becomes a standby, one log lost, 399 seeds of a scene by the
change's reader: with the new string the entries were written over in 399, and with the older
string in 0. The rule alone does not change the first number.

**What the tests hold,** 8 seeds each:

| Case, `crates/cavalry-raft/tests/` | Outcome |
| --- | --- |
| `empty_log_waits.rs`: two voters with empty logs and a stored vote, the third stopped | They wait for it, and it then leads with everything. Red under ADR 0174's rule |
| `empty_log_waits.rs`: a new cluster's first leader stops, the two that voted for it start again | They wait for it. Red under ADR 0174's rule |
| `lost_log_and_marks.rs`: a running voter becomes a standby; the emptied voter on the older string | Waits, then everything is kept |
| The same, on the new string | Committed entries written over |
| The same, and the new standby comes back with the new string | Nobody is elected until it starts with the older one; then everything is kept |
| The emptied voter goes to the new string while it still catches up | Committed entries written over |
| The same, once its floor is cleared | Kept |
| The new standby is gone for good; the emptied voter on the new string, on the older one | Follows with everything; waits for ever |
| A promotion from two voters to three; on the new string, on the older one | Kept; committed entries written over |
| Five voters, either string | Kept: a third holder is in both strings |

The change's reader ran two cases more, 100 seeds each, which no test holds. With three voters or
four, an emptied voter on the older string, whose new standby never comes back, elects nobody.
With five, the others elected a leader without it. Each time the cluster settled once that voter
started with the new string. And one that was started with the new string first is
whole after a start with the older one, before it took a leader and while it still catches up.

The cases of `lost_log_and_marks.rs` have the same outcome with and without the rule: what
decides them is the string.

**The searches, with the rule, in a release build:**

| Search | Seeds | Outcome |
| --- | --- | --- |
| `quorum_loss_search` | 1 to 3,000 | 0 findings |
| `timer_search` | 1 to 198 | Passed |
| `lost_log_search`, both tests | 1 to 3,000 | No committed entry lost or replaced. Ten of the twelve runs of 500 seeds then failed on another check |

That other check is that the streams which the search holds lose no message to the bounds of the
in-memory network. The same ten runs fail on it without the rule too. So those runs say what
they say of the entries under a network that drops messages as well. The seeds that the test
runs by default pass.

None of these searches can deliver a message of a lost run: the in-memory network drops what an
earlier run of its sender wrote. Work item 913 is to change that.

## Consequences

- **A new cluster whose first leader stops before the others hold any of its log can wait for
  it.** It did so before when one of the two had not voted. Now it does so too when both voted
  and one was started again or began another election since. In the election in which both heard
  the leader, they still elect between them. Nothing was committed in that state, and the two
  cannot know it. `cluster.voters_unheard` counts the voters a member waits for, and `cavalry
  doctor`'s `cluster-no-leader` names the wait and its end.
- The wait has no bound in time, and nothing grows while it lasts.
- Nothing changes for a cluster in which no voter's log is empty, and nothing is added per
  message.
- Entries that a standby alone still holds are not waited for. Promoting the standby keeps them,
  while nobody was elected without them.
- An upgrade that gives each member an empty log directory in turn is not supported, as
  `docs/how-to/upgrade-a-cluster.md` now says.
- Revisit when a message names the run it comes from, or the string its sender runs with.

## References

- Work items 908, 913 and 476.
- ADRs 0134, 0145, 0174, 0195 and 0227.
- `spec/cluster.md`, "A member that lost its log", "Changing a standby's mark" and "What a late
  message can do".
- `docs/how-to/promote-a-standby.md`, "If a voter loses its log directory during the change".
