# 0215. Cut nothing of a cluster member's log by command

- **Status:** Accepted
- **Date:** 2027-01-01
- **Invariants affected:** 1 (never lie about delivery), 3 (bounded everything), 6
  (understandable by a stranger)
- **Supersedes:** three records on one point each, with the sentences named under "Decision".
  ADR 0213, in its section "The refusal in `cavalry record`": that a `--delete` goes through
  for a whole recording of a member's log below `cluster.log_purge_position`. ADR 0130,
  under "Consequences": that an operator can purge a member's log below its snapshot. ADR
  0132, under "Consequences": that the log below the lower of the two snapshots may be
  purged. The rest of the three stands.
  Other records repeat the last two in passing, and "Decision" names them.

## Context

ADR 0213 has `cavalry record` refuse `--stop`, `--truncate` and `--purge` for a recording of
a cluster member's log, and let `--delete` through for a whole recording that the member and
its service no longer need. The how-to page on a member's disk was to have the steps: a
snapshot, a restart of the member and its service, a second snapshot, and the deletion.

Four readers read those steps on 2027-01-01, before they landed. Three of them found the
same thing. What a member no longer needs, another one can need: a member on an empty log
directory is caught up from position 0 alone, by a leader whose log begins there. No member
starts from a peer's snapshot. So a deletion on every member takes away every way back for a
member that loses its directory. To keep that way, as many members as the cluster can lose
and one more have to keep the whole log. Without them no quorum is left. The logs of a
cluster grow alike, so the disks of these members fill all the same, and the cluster stands
still with the steps as without them.

## Decision

In this version `cavalry record` refuses all four cuts, `--stop`, `--truncate`, `--purge` and
`--delete`, for every recording of a cluster member's log, whatever the member's snapshots
and its service's. A cluster's log is kept whole on every member for as long as the cluster
lives. Every member's disk has to hold it. When `cavalry doctor` warns of the room, an
operator moves the member to a larger disk, by the steps of
[Free room on a member's disk](../how-to/run-a-cluster.md#free-room-on-a-members-disk).

These sentences of ADR 0213 go:

- "It lets `--delete` through for a whole stopped recording when all before it in the
  member's list have gone, and when both its stop and the start of the next one, which has
  to be held, are at or below `cluster.log_purge_position`."
- The paragraph "A `--delete` needs the member running", whole.

This sentence of ADR 0130 goes, with the one after it:

- "An operator can purge the recordings of a member's log that end below its snapshot, with
  the client's command, while the member is stopped." The member itself starts again after
  that, as ADR 0130 says. Another member that lost its log directory cannot come back from
  it.

And this one, in the point after it:

- "Until a service takes snapshots, which is the next change of work item 230, a purge below a
  member's snapshot is for members whose services need not start again from position 0."

And this sentence of ADR 0132:

- "A member's log below the lower of the two snapshots may be purged, when the service's
  program calls `restore`."

Other records repeat these in passing. What they repeat goes too, and what they decide
stands. A search of the records for the purge on 2027-01-01 found these:

- ADR 0131, under "Consequences": "the log below a snapshot is still purged only where no
  service reads it from its start".
- ADR 0133, in its context: "An operator may purge the log below it."
- ADR 0135, under "Evidence": "`cluster.log_purge_position`'s rule is to purge a recording of
  a member's log while the member is stopped".
- ADR 0138, in its context: "A member's log is purged by hand, with the member stopped." It
  also plans a member that purges its own log below its snapshots. No member does so in this
  version.
- ADR 0143, under its alternatives: "an operator who purges by `cluster.log_purge_position`".

ADR 0213's rules on snapshots stand: the newest of each state is cut by none of the four, and
an older one can go while the member runs, its service has started from a snapshot, and no
start passed one over. So do ADR 0213's rules on the log directory, and its list of what the
command does not see. A program that sends the driver's commands itself is not refused.

**One of ADR 0213's open rows costs no election: a purge of the front of a recording,** with
`purge segments`. An election compares the last terms and the ends of two logs, and nothing
of where a log begins. What the purge costs is this:

- one copy fewer of what lay below the cut;
- the way back for a member that is behind the cut or on an empty log directory, which needs
  another leader;
- the replay of a service that has to read from below the cut, so that no client is answered
  while that member leads;
- when the cut went past the member's newest snapshot, the member itself after its next
  start. It starts and votes, but cannot read its log, and `cavalry run` ends 10 s after the
  member joined a leader's log or was elected.

That is by two readings of the code. No test purges the front of a recording of a member's
log. Whole recordings deleted are another matter, the first ones too: one of them can have
reached past the ones after it, and nothing shows that afterwards.

**`cavalry doctor`'s part of this decision lands after it,** in the third pull request of
work item 852. Three things come there: `doctor`'s part, the tests of its findings, and
`record_cuts_no_recording_of_a_cluster_members_log`, the test that runs the real command. The
step of [Free room on a member's disk](../how-to/run-a-cluster.md#free-room-on-a-members-disk)
that removes the older snapshots comes with them, since it takes their numbers from
`doctor`. Until then `cavalry doctor` still names `cavalry record --stop`, `--purge` and
`--delete` for a recording of a member's log. The command refuses each of them, sends
nothing and names the page. Nothing of the log is cut by that.

Where the disk is nearly full and the member's log is one live recording, `doctor` says
until then to set the log directory to one with room. On an empty one the member has lost
its log. From the third pull request on, `doctor` names the page there instead. So do its
other findings on a log directory that is full, cannot be written or is in the wrong place,
and no text of it tells a member's operator to put an older copy back. Beside a driver that
hosts a member, a directory without a member's list gets no such advice either: `doctor`
asks to be run again with the directory that the member was started with. One test there
brings about each of these findings, in all three cases, and reads its text.

From the third pull request on, `doctor` also names the recordings that hold a member's
older snapshots, and takes them from the same list, by the same rule, as the command does.

A program is told the rule that holds without the command: it cuts only the recordings that
it started itself, by their ids. The how-to on recordings and the documentation of the Rust
client's three calls say so. Work item 876 takes it to the C header and the other clients.

`cluster.log_purge_position` keeps its name and its value. It says from where the member's
own start and its service's read the log. Nothing is deleted by it.

## Alternatives considered

- **The steps as written, on one member of three or two of five.** They free room where it
  does not help: on a member whose disk is smaller than its peers'. A larger disk does the
  same for that member. Against that stood six steps, a restart, a table of refusals, and a
  command that lets through what can take away a copy that nothing makes again. One reader
  found steps in it that could do harm, as the restart of a member whose log was cut before.
- **A deletion on every member, at the stated price that a lost member cannot come back.**
  The release was held for a cut of a member's log after which answered entries were lost.
  Each first recording that is deleted takes away a copy that cannot be made again, and a
  page that states the price does not bring it back.

## Evidence

- The refusal, by test. `a_members_log_is_never_cut` holds the rule.
  `the_member_is_read_from_its_drivers_counters` holds what the command reads of the member
  from the counters of its driver, in a counters file with the keys and the labels that the
  member, its service and the driver write.
  `record_cuts_no_recording_of_a_cluster_members_log` is to hold the rule with the real
  command, and with every condition met under which ADR 0213 let a deletion through. It
  lands with `doctor`'s part, as "Decision" says.
- On three real members of one Mac, with the real commands, on 2027-01-01, at the tree
  `527a1cc2`, which held the three pull requests of work item 852 as they stood that day.
  All four cuts of the log were refused on a follower and on the leader. While a member
  recorded no live log, one cut was tried, a deletion of another program's recording, and it
  was refused. The older snapshots went by the numbers that `cavalry doctor` gave at that
  tree, and the member and its service then started from the newest. The leader was moved to
  a copy of its log directory, and then a follower, by the page's commands, each with about
  150 MiB of log: the follower at once, without the wait that the page asks for between two
  members. The cluster had no leader for 10.3 s at the leader's move. Every answered number
  is in all three logs, 130,310 of them. A reader held the logs and the answered numbers
  against the members' files. The rest is from the run's output. The run had no full disk,
  no loss of power and no copy to a second disk.
- Three earlier runs of this test came that day. The first two moved the leader alone. One
  ended red in its own comparison, which took the padding at the end of a term for a gap,
  and two readers found nothing lost in its files. The next one passed. The third was
  stopped by its time limit while a follower's directory was copied, and shows nothing.
- The commands that copy a log directory, typed on Linux on 2027-01-01 as the page prints
  them, with a made-up log directory of seven files and no member. A directory that existed
  already stopped the copy, and the look found no log in an empty one or one level deeper. A
  sync that was made to fail was reported.

## Consequences

- **A member's log is bounded by its disk and by nothing else in this version.** That is a
  known limit of 0.1.0, and it stands with the others. When the disks of a quorum are full,
  the cluster commits nothing until there is room, and nothing committed is lost.
- Nothing removes an older snapshot by itself either. A snapshot is as large as the
  cluster's state, and a leader asks for one each 256 MiB of log, so with a large state the
  snapshots grow faster than the log. They are what a member can spare. From the third pull
  request of work item 852 on, `cavalry doctor` names them by number, in the finding
  `log-directory-snapshots`, since a wrong number can be another program's recording. It
  names what the member lists, its newest 64. They stay where the log may no longer begin
  at 0, since an older one can then be the only way to start. They stay too where the
  command cannot see that the service started from a snapshot: beside no service, and
  beside a program that never calls `ClusterService::restore`.
- The command has one rule for a member's log. The page has one way to get room with this
  change, the move to a larger disk, and a second with `doctor`'s part: the older snapshots
  go.
- Revisit when a member can start from a peer's snapshot. Then no member needs a log that
  begins at position 0, and the deletion below `cluster.log_purge_position` can come back,
  by the conditions that ADR 0213 wrote down. Work item 873 is for that.

## References

- Work items 852, 853 and 858. Work item 870, for `cavalry doctor` to say that a log no
  longer begins at 0.
- ADR 0130 and ADR 0132, superseded on one point each, on what a start reads; ADR 0145, on a
  member that lost its log directory; ADR 0134, which says that no snapshot comes from
  another member.
- `spec/cluster.md`, "A member's start" and "Counters"; `crates/cavalry/src/member_log.rs`.
