# 0213. Withhold the vote of a member whose last recordings are missing

- **Status:** Accepted
- **Date:** 2027-01-01
- **Invariants affected:** 1 (never lie about delivery), 6 (understandable by a stranger)
- **Supersedes:** none. It adds to ADR 0108 and ADR 0145, which stay in force

## Context

A cluster member's log is a list of recordings. Its start reads the list and asks its
driver's catalog for each one (ADR 0108). When the last ones were missing, the start took
them for a truncation that the member's stop had cut short. The member then voted with the
shorter log.

Recordings that an operator deleted look the same. On 2027-01-01 a test on three drivers
deleted a follower's recording, with `cavalry record`, and then lost the leader. The two
members that were left elected a leader. Of 822 numbers answered to the client, 707 were
in no log. `cavalry doctor` itself named the command, as a way to free disk space.

ADR 0145 has a member that lost its whole log directory withhold its vote. It did not see
this member: its record of terms was whole, so its log did not read as empty.

## Decision

A member that starts with the last recordings of its list missing from the catalog stores
a vote floor of 0 before it writes the list, and so withholds its vote and its candidacy
until it has joined a leader's live log and passed that leader's floor answer. A floor it
holds already stays. The order matters: once the list is written, a later start finds
nothing missing. That order is held by reading; no test stops a start between the two.

**And it keeps the highest term it knew.** A member that follows a term without voting in it
has that term in its record of terms alone. A start deletes each term based above the end of
the log, and that one can be among them. So the start first stores the record's highest term
as the candidate term, whenever it will delete a term. Without that, the member could take a
leader that the lost term deposed and that has not noticed yet, clear its floor behind it,
and give that leader's log a quorum without a committed entry. Five voters are enough for it.

No file format and no message changes, so the page is amended within its version, as ADR
0174 amended it.

Beside it, `cavalry record` is to refuse to cut a recording of a member's log. The next
section has that rule.

## The refusal in `cavalry record`

This section is the rule that the command is to follow. Work items 852 and 858 bring its
code and its tests, in a change of their own.

The command refuses `--stop`, `--truncate` and `--purge` for every recording of a cluster
member's log, before anything is sent. It lets `--delete` through for a whole stopped
recording when all before it in the member's list have gone, and when both its stop and the
start of the next one, which has to be held, are at or below `cluster.log_purge_position`.

The newest listed snapshot of each state, the member's own or a service's, is cut by none of
the four commands. Once the log below it was deleted, it is this member's only copy of what
that log held. An older one may be cut, unless the member does not run or one of its starts
passed a newer one over, since a start can then need the older one. `cavalry doctor` names
no cut for any recording that the member's two lists name.

**It is in the command and not in the driver.** The member cuts its own log with the same
driver commands when it truncates. A driver does not know which client is the member, or
which recordings are its log. The list of them is the member's file.

**The log directory has to prove that it is the member's.** The command is not told where
its driver records. Where the driver hosts a member, the list in the directory has to be of
that member's id and to name the recording in `cluster.log_recording_id`. Where it does not,
every cut is refused, and the message asks for `--log-dir`. And the directory's catalog has
to hold that recording as live, of the session that the driver records. While the member
records no live log, nothing shows that a directory is the one it runs on, and every cut is
refused, also of a recording that is no member's. Where the driver hosts no member, the
command still reads the lists in the directory, and refuses what they name. A list that is
there and cannot be read refuses every cut.

**A `--delete` needs the member running,** since the position is a gauge that goes with the
member. It is refused too while `cluster.snapshots_passed_over` or
`cluster.service_snapshots_passed_over` is above 0, since the next start can then read from
below the position. A service that takes snapshots and never starts from one needs the log
from position 0, and the member cannot see that. Such a service never adds
`cluster.service_snapshots_passed_over`, and the command refuses a `--delete` while that
counter is missing. A service that began before the first snapshot has to be started again
first, for the same reason.

## What a start sees, and what stays open

| What happened to the member's disk | At the start |
| --- | --- |
| The last recordings, or the only one, deleted | withholds (this record) |
| A truncation that the member's stop cut short | withholds too: nothing tells the two apart |
| A recording missing in the middle | refused (ADR 0108) |
| The first recordings missing, and the next one begins at or below the member's snapshot | starts and votes: taken for a purge below the snapshot (ADR 0130), by reading |
| A log that ends below the newest snapshot | refused (ADR 0130) |
| `terms` or `log-recordings` gone | refused (ADR 0108) |
| The whole directory gone | withholds once it hears a log (ADR 0145) |
| A recording cut with `truncate recording` by another client, above the snapshot or with none | **open** |
| The bytes of a recording purged, with `purge segments` by another client | **open** |
| The newest segment files removed by hand after a crash | **open** |
| A first recording deleted that reached past the end of the ones after it | **open** |
| An older copy of the directory put back | **open** |

Work item 856 has every open row but the last. A purge can be seen with what the disk holds
now: the catalog has the position where a recording's bytes begin, and the start does not
read it. The other three need a field on disk. No record on a disk can show the last row.

The row on a missing start of the log is not an open one. What is missing lies below a
snapshot, and a snapshot is of a committed position. Where a missing recording reached past
the end of the ones after it, it is the open row on a first recording. The start reads the
member's own snapshot and not its service's, so a service whose snapshot is older cannot
read the missing part.

Open beside the command:

- A program that sends the driver's cutting commands itself is not refused. The rule at the
  start covers the recordings that it deletes, and not the ones that it truncates.
- A driver that hosts no member at that moment, started on a member's log directory without
  the cluster's keys or with its member still starting, and that records into another
  directory than the one the command reads: the one named with `--log-dir`, or else the
  default. The command then sees neither the member nor its lists, and the cut goes through.
  To refuse it would refuse users who have no cluster. Work item 860 is to have the driver
  say where it records.
- The list can change between the check and the command.
- An older log directory of the same member can still pass, when it was left by a kill, its
  list names the same recording id, and the same leader's session was recorded in both.

## Alternatives considered

- **A field on disk that says how far the log was known to reach.** It would close three
  more rows of the table. It changes the on-disk format, with a version and an upgrade
  test, and this loss needed a mend that does not. It is work item 856.
- **Mark a truncation before it begins,** so that a start can tell it from a deleted
  recording. It is a format change too. It saves a member that stopped in the middle of a
  truncation its wait. And where another voter is gone for good and the third voter's log
  is shorter than what this member has left, it saves the step that gives up this member's
  log, from which the truncation took nothing committed.
- **Refuse the start.** A truncation that a stop cut short is ordinary, and its member would
  need an operator each time. A member that withholds catches up by itself.
- **Withhold at every start.** Two of three members could then never elect after a stop of
  all three, until each had been heard.
- **In the command: a warning, and a flag to go on.** `cavalry doctor` named the command, so
  an operator who follows advice would follow the flag too.
- **In the command: refuse every cut on a host with a member.** Another program's recordings
  there would have no way to be freed.

## Evidence

In memory, on 2027-01-01, with this change and with ADR 0214's, on which the tests and the
searches also stand. "Without" is the same source with that one rule taken out.

- **A deleted recording,** `tests/deleted_recordings.rs`. Without the floor a member leads
  without an entry that two of three had committed. With it nobody leads until the member
  that holds the entry is back. That holds with the deleted recording being the only one and
  the last of two, and with the member started once and twice. The member then clears its
  floor and votes.
- **A term that the record loses,** in the same file, with five voters. Without the candidate
  term the member clears its floor behind the deposed leader on 5 of 5 seeds, and past that
  point a leader without the committed entry is elected on 5 of 5. With it neither happens.
- **The start itself, on a driver,** two tests in `src/module/tests.rs`. Without the candidate
  term both are red.
- **A search with three voters,** `tests/lost_log_search.rs`, its second form, seeds 1 to
  1,000 of 60 s each. Without the floor 240 elect a leader that lacks a committed entry, or
  end with such a log. With it none does. The first form of this search deleted a recording
  only at moments when both other members held every entry. A deletion could then cost
  nothing, so that form was green without the floor as well. It is not evidence.

A search with five voters, `tests/election_search.rs`, comes with ADR 0214's change. Its
counts, and the runs on real members, are in the pull request.

## Consequences

- **A member whose truncation was cut short withholds** until it has caught up, where it
  voted at once before. While it waits, the cluster elects with its other voters, or once
  every voter has reported to it.
- **Where another voter's host is gone for good, nobody may lead until that voter is started
  on a new log directory.** In a cluster of three it takes one member that withholds and one
  lost host. The third voter holds the whole log and has nobody to vote for it. A voter on a
  new log directory reports, both then vote for the one that holds the log, and it leads.
- **When that third voter's log is shorter than what the withholding member has left, that
  is not enough.** The member gives no vote to a shorter log, and does not stand itself. The
  way out is to start the withholding member on a new log directory too: the third voter
  then leads. A run in memory for this record had nobody lead in 300 s without that step, on
  20 of 20 seeds, and the third voter lead with it, on 20 of 20. The test that is kept,
  `a_voter_shorter_than_the_one_that_withholds_leads_only_once_that_one_starts_anew`, has 5
  seeds and waits 120 s. The step gives up every entry the third voter lacks, and a
  committed one can be among them. Before this record, the cluster could have gone on
  without such entries and said nothing.
- **A member that runs on after the deletion is not held by this rule.** It remembers the
  end that its log had, votes, and can be elected. In memory it was, on 160 of 160 runs with
  three voters, one of them behind and the leader lost. It told nothing above the last
  answered entry as committed. With the old leader back no answered entry was lost, in the
  80 runs in which the member was not started again before that. In the other 80 the member
  was started again first. The model allows that start and a driver refuses it, so those
  runs show nothing here. The model has no process that gives up, either. On a driver the
  member does not run on for long: it also reads its own log, that read fails, and `cavalry
  run` gives the member up after 10 s and ends. In one run of three members that came before
  any election. In another the leader was lost first: the member was elected 6.5 s after the
  deletion, led for 10 s, committed nothing, and then its process ended. But the voter that
  is behind cannot copy from it what was deleted. So the page has an operator start that
  member again before any other step. **Once it was elected, or joined a leader's log again,
  that start is refused** with `listed-recording` (ADR 0108), as it was in that second run:
  its list then names the deleted recording before one that is held. That run shows it for a
  member that was elected. For one that joined another leader's log it is by reading. By
  reading too, one start is not refused: when the later recording begins at or below the
  member's snapshot, the missing ones are taken for purged. The model in memory refuses
  nothing here, and takes the floor. The seeded search does not draw this case: after each
  deletion it starts that member again.
- **When every voter of two or more lost recordings, nobody is elected.** That is the
  price of this record. Before, such a cluster went on without the entries and said
  nothing. The way out is a new log directory on every member, which gives up what the
  logs still hold (`docs/how-to/run-a-cluster.md`).

  | Voters that lost their last recordings, all started again | Result |
  | --- | --- |
  | all but one, or fewer, of 2, 3 or 5 | the one with its whole log leads, the others catch up |
  | the only voter | leads with what it has left |
  | every voter, of 2, 3 or 5 | nobody leads |

  It takes a hand on the disk of every voter, or a program that sends each driver the
  commands that `cavalry record` is to refuse. By reading, neither a power loss nor a
  truncation does it. A new recording's entry in the catalog is synced before the driver
  reports the recording's id, and the member's list names it only after that, so a list on
  the disk never names a recording that the catalog did not hold. And a member truncates
  only under a leader, which holds no floor and owes no truncation itself. The test of
  three hosts that lose power together,
  `three_members_whose_hosts_lost_power_together_start_again_on_what_they_synced`, runs on
  drivers and holds that the members start on what they synced. It does not stop a member
  between those two writes, and no test does.
- **The only voter of a cluster leads with what it has left.** It asks nobody, and no leader
  answers it, so by reading it holds the floor from then on, and `cavalry doctor` says so.
- A leader of a version before 3 of the cluster protocol sends no floor answer, so the
  member waits for one of version 3, as ADR 0163 has it.

Revisit when the on-disk format next changes, with work item 856.

## References

- Work items 852, 853, 856, 858, 859 and 860.
- `spec/cluster.md`, "A member's start" and "A member that lost its log".
- [Run a cluster](../how-to/run-a-cluster.md), `WARN cluster.vote_floor`.
- ADRs 0083, 0095, 0108, 0130, 0145, 0161, 0163 and 0174.
