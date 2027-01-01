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
nothing missing. No file format and no message changes, so the page is amended within its
version, as ADR 0174 amended it.

Beside it, `cavalry record` refuses to cut a recording of a member's log. The next section
has that rule.

## The refusal in `cavalry record`

The command refuses `--stop`, `--truncate` and `--purge` for every recording of a cluster
member's log, before anything is sent. It lets `--delete` through for a whole stopped
recording when all before it in the member's list have gone, and when both its stop and the
start of the next one, which has to be held, are at or below `cluster.log_purge_position`.
`cavalry doctor` names none of the four commands for a recording of a member's log.

**It is in the command and not in the driver.** The member cuts its own log with the same
driver commands when it truncates. A driver does not know which client is the member, or
which recordings are its log. The list of them is the member's file.

**The log directory has to prove that it is the member's.** The command is not told where
its driver records. Where the driver hosts a member, the list in the directory has to be of
that member's id and to name the recording in `cluster.log_recording_id`. Where it does
not, every cut is refused, and the message asks for `--log-dir`.

**A `--delete` needs the member running,** since the position is a gauge that goes with the
member. It is refused too while `cluster.snapshots_passed_over` or
`cluster.service_snapshots_passed_over` is above 0, since the next start can then read from
below the position.

## What a start sees, and what stays open

| What happened to the member's disk | At the start |
| --- | --- |
| The last recordings, or the only one, deleted | withholds (this record) |
| A truncation that the member's stop cut short | withholds too: nothing tells the two apart |
| A recording missing in the middle | refused (ADR 0108) |
| A log that ends below the newest snapshot | refused (ADR 0130) |
| `terms` or `log-recordings` gone | refused (ADR 0108) |
| The whole directory gone | withholds once it hears a log (ADR 0145) |
| A recording cut with `truncate recording` by another client, above the snapshot or with none | **open** |
| The newest segment files removed by hand after a crash | **open** |
| A first recording deleted that reached past the end of the ones after it | **open** |
| An older copy of the directory put back | **open** |

Work item 856 has the first three open rows, which need a field on disk. No record on a
disk can show the fourth.

Open beside the command:

- A program that sends the driver's cutting commands itself is not refused. The rule at the
  start covers the recordings that it deletes, and not the ones that it truncates.
- With the member down and no `--log-dir` given, nothing tells the command that a member
  was there, and the cut goes through.
- A service that never starts from a snapshot needs the log from position 0, and neither
  the member nor the command can see that.
- The list can change between the check and the command.
- The recordings of a member's newest snapshots are not refused yet. Without them one
  member does not start, and loses nothing. Cut on a quorum after the log below them was
  deleted, the state can be lost.

## Alternatives considered

- **A field on disk that says how far the log was known to reach.** It would close three
  more rows of the table. It changes the on-disk format, with a version and an upgrade
  test, and this loss needed a mend that does not. It is work item 856.
- **Mark a truncation before it begins,** so that a start can tell it from a deleted
  recording. It is a format change too, and it saves only the wait of a member that stopped
  in the middle of a truncation.
- **Refuse the start.** A truncation that a stop cut short is ordinary, and its member would
  need an operator each time. A member that withholds catches up by itself.
- **Withhold at every start.** Two of three members could then never elect after a stop of
  all three, until each had been heard.
- **In the command: a warning, and a flag to go on.** `cavalry doctor` named the command, so
  an operator who follows advice would follow the flag too.
- **In the command: refuse every cut on a host with a member.** Another program's recordings
  there would have no way to be freed.

## Evidence

All on commit fc18ee8a with this change, in memory, on 2027-01-01.

- `tests/deleted_recordings.rs`: without the rule a member leads without an entry that two
  of three had committed. With it nobody leads until the member that holds the entry is
  back, with the recording deleted being the only one and the last of two, and with the
  member started once and twice. The member then clears its floor and votes.
- `tests/lost_log_search.rs`, its second form, seeds 1 to 719 of 60 s each: without the rule
  168 elect a leader that lacks a committed entry or end with such a log. With it none does.
  Its first form had drawn a deletion only while both other members held everything, and
  found nothing without the rule.

The runs on drivers are in the pull request.

## Consequences

- **A member whose truncation was cut short withholds** until it has caught up, where it
  voted at once before. While it waits, the cluster elects only with its other voters.
- **When every voter lost recordings, nobody is elected.** Before, the cluster went on
  without the entries and said nothing. `docs/how-to/run-a-cluster.md` says what is left to
  do.
- **The only voter of a cluster leads with what it has left.** It asks nobody, and no leader
  answers it, so it holds the floor from then on.
- A leader of a version before 3 of the cluster protocol sends no floor answer, so the
  member waits for one of version 3, as ADR 0163 has it.

Revisit when the on-disk format next changes, with work item 856.

## References

- Work items 853, 852 and 856.
- `spec/cluster.md`, "A member's start" and "A member that lost its log".
- [Run a cluster](../how-to/run-a-cluster.md), `WARN cluster.vote_floor`.
- ADRs 0083, 0095, 0108, 0130, 0145, 0161, 0163 and 0174.
