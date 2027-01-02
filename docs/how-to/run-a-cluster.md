# Run a cluster of three members

A how-to page: one task, start three drivers as one cluster, see which member the
others elected to lead, stop the leader and see another take its place, start the
member that was stopped again, and read what `cavalry doctor` says when a member
cannot join. What the members say to each other is
[`spec/cluster.md`](../reference/cluster.md); how they elect a leader is its section
"Roles and the election", and why the consensus module elects is
[ADR 0104](../decisions/0104-have-the-consensus-module-elect-its-leader-and-take-the-appointed-leader-out.md).
To learn what a cluster is by
running one with a service and a client, take
[Run a cluster in ten minutes](../tutorials/run-a-cluster.md) first.

A cluster is three or more drivers that keep one log between them. Each driver is a
member. One member, the leader, writes the log; every member records it; an entry is
committed once a quorum, two of three, has it on disk.

## Prerequisites

- Cavalry built on every host: `cargo build --release -p cavalry`. The steps below run
  all three members on one host, on the loopback, each with a driver directory and a
  log directory of its own. On three hosts the steps are the same with each host's
  address in place of `127.0.0.1`.
- Five free UDP ports for each member. The steps use 9000 to 9004, 9010 to 9014 and
  9020 to 9024. On several hosts, each member's five ports must also be reachable over
  UDP from every other member's host: open them in each host's firewall and in any
  cloud security group between the hosts. A member whose `log` port the leader's host
  cannot reach does not join, and `doctor` reports it as `cluster-joining`, with how
  many of its elections have failed.
- A log directory for each member. A new cluster starts on log directories that hold
  no cluster yet. A member that was stopped starts again on the log directory it had,
  and on no other (step 7).
- Each member's log directory on storage that outlives the member's host or
  container: a volume, not the container's own file system. The directory holds the
  member's votes and its log. A member that comes back on an empty one, beside the
  others, has no record of them. It takes a leader only once it has heard every
  other member, so it waits, and `cluster.leaders_withheld` rises, while another
  member is stopped. Then it replicates the log, and it withholds its vote and seeks no
  leadership until it has caught up, joined its leader's live log, and reached the
  position its leader answered it with, which clears the vote floor
  `cluster.vote_floor` holds and counts it in `cluster.vote_floors_cleared`
  ([ADR 0145](../decisions/0145-withhold-the-vote-of-a-member-that-lost-its-log-until-it-holds-what-the-cluster-held.md),
  [ADR 0161](../decisions/0161-hold-a-members-vote-floor-until-it-has-joined-the-live-log-and-then-clear-it.md),
  [ADR 0163](../decisions/0163-clear-a-vote-floor-only-on-a-leaders-answer-to-the-present-run.md)).
  While you change a standby's mark, read [If a voter loses its log directory during the
  change](promote-a-standby.md#if-a-voter-loses-its-log-directory-during-the-change) before
  you start it: the members string it starts with decides whether committed entries are
  kept. Until it has caught up, the cluster tolerates one failed member fewer. That is
  safe while each other member holds the log it kept, a new leadership term that the
  leader's sender held back by flow control included, and a report of its earlier run
  that reaches the leader late included. One case is not safe: this member counts what
  another member said of its log before it held a committed entry, and that other member
  then stops ([the known
  limits](../explanation/where-cavalry-is-and-what-is-left.md), work item 908). So stop no
  other member until this one has caught up. Beside another member that holds no log
  either, because it started late and has not yet caught up, while the member that
  holds the log is stopped, the two elect nothing: a member whose log is empty
  waits for every voter's report, also when it is started again, and
  `cluster.voters_unheard` counts the voters it waits for. Once the stopped member runs
  again, it leads
  ([ADR 0174](../decisions/0174-have-a-member-that-holds-nothing-vote-only-once-every-voter-has-reported.md),
  [ADR 0229](../decisions/0229-have-a-voter-with-an-empty-log-wait-for-every-other-voter.md)).
  A volume spares the wait.
- Each member id run on one host, and on one log directory, at a time. No member
  checks this in this version, and a cluster that breaks the rule can lose an entry
  it committed. [`spec/cluster.md`, "A member's
  start"](../reference/cluster.md#roles-and-the-election) states the rule: which
  forms of endpoint let two hosts run one member id, and how the entry is lost
  ([ADR 0173](../decisions/0173-state-that-a-member-id-runs-on-one-host-and-one-log-directory-at-a-time.md)).
  To move a member to another host, first read [Before you stop a
  member](#before-you-stop-a-member). Then end its process on the first host, and make
  sure
  that it has ended, before you start the member on the second host, on the log
  directory it had or on a new one, as the bullet before says. Once it has run on the
  second host, do not start it on the first host's log directory again, nor on an
  older copy of a log directory it had, such as a backup: that directory can lack
  entries the member acknowledged since. No counter names the loss. A count of
  `cluster.floor_answers_ignored` that keeps rising in `cavalry doctor` while
  `cluster.floor_answer` stays −1 can be the sign of two hosts that run as one member
  id, each on a new log directory. A count of 0 proves nothing.
- Every member on this version of Cavalry. A member of a version in which the member
  with the lowest id was the leader casts no vote, so the two are not one cluster,
  and a log directory that version wrote is refused here. To move a cluster from
  that version, stop every member and start the cluster again as a new one, every
  member on a new log directory. That gives up everything the cluster has committed:
  the new cluster holds none of it. Keep the old log directories, which hold the only
  copies, and never start a member of the new cluster on one of them.
- Before a new cluster starts at the addresses of an old one: every client of the old
  cluster stopped, and 20 s passed since the last one ended. A client that still holds a
  session of the old cluster can write into a session of the new one, since no message
  between them names the cluster
  ([ADR 0230](../decisions/0230-give-each-cluster-session-a-response-channel-of-its-own.md)).
  Where a client's host was suspended or its clock was set back in those 20 s, stop that
  host's driver too before you start the new cluster.

## Steps

1. Write the members string, once, for every member. Each member is its id and five
   endpoints, `id,ingress,consensus,log,catchup,archive`, and members are separated by
   `|`:

   ```sh
   export CAVALRY_CLUSTER_MEMBERS='0,127.0.0.1:9000,127.0.0.1:9001,127.0.0.1:9002,127.0.0.1:9003,127.0.0.1:9004|1,127.0.0.1:9010,127.0.0.1:9011,127.0.0.1:9012,127.0.0.1:9013,127.0.0.1:9014|2,127.0.0.1:9020,127.0.0.1:9021,127.0.0.1:9022,127.0.0.1:9023,127.0.0.1:9024'
   ```

   Every member must be given the same string. The members elect one of them as the
   leader; which one is not the same at every start. A member whose entry ends in a
   seventh field, `,standby`, is a standby: it follows the log and has no vote, and
   [Promote a standby to a voter](promote-a-standby.md) gives it one.

2. Check the string before anything starts:

   ```sh
   CAVALRY_CLUSTER_MEMBER_ID=0 target/release/cavalry doctor --dir /tmp/cavalry-member-0
   ```

   You will see `FAIL driver-directory`, since no driver runs there yet, and no line
   that begins `FAIL cluster-members` or `FAIL cluster-member-id`. One of those two
   names what is wrong with the string or the id.

3. Start the three members, each in a terminal of its own, with the same string and
   its own id, driver directory and log directory:

   ```sh
   CAVALRY_CLUSTER_MEMBER_ID=0 target/release/cavalry run --dir /tmp/cavalry-member-0 --log-dir /tmp/cavalry-member-0-log
   CAVALRY_CLUSTER_MEMBER_ID=1 target/release/cavalry run --dir /tmp/cavalry-member-1 --log-dir /tmp/cavalry-member-1-log
   CAVALRY_CLUSTER_MEMBER_ID=2 target/release/cavalry run --dir /tmp/cavalry-member-2 --log-dir /tmp/cavalry-member-2-log
   ```

   Each prints `cavalry run: driver started on ...` and then `cavalry run: cluster
   member <id> started`. Start all three, from one build of `cavalry`: a build from
   before work item 476 votes at a new cluster's start as this one does not, and
   nothing tells the two apart. A new cluster elects its first leader only
   once every member has started: three members that have heard one another elect a
   leader within a second, and two that run while the third has not started wait
   for it, for as long as it takes. About 1 start in 100 takes one leader heartbeat
   timeout more, about 11 s, and an election after a lost leader can take about 21 s
   in place of 11 s. In both, a follower is handed a log image of a term its leader
   gave up, waits out the timeout, and then elects again; nothing is lost (work item
   510, [ADR 0187](../decisions/0187-redraw-the-betas-finish-line-at-what-the-first-release-must-have.md)).
   Before its first vote a member of a new cluster
   holds nothing, its log empty and no
   [candidate term](../glossary.md) stored, and it votes only once it has heard
   every member (work item 476).
   Once every member has followed the first leader and has had its answer, so that
   `doctor` says `election closed` for every member and prints
   `WARN cluster.vote_floor` for none, a member that stops or starts
   late no longer holds the others back: two of three elect while the third is
   stopped, and the third catches up from the leader when it starts. If the first
   leader stops before that, the others can wait for it: start it again on the log
   directory it had.

4. Ask each member what it is:

   ```sh
   CAVALRY_CLUSTER_MEMBER_ID=0 target/release/cavalry doctor --dir /tmp/cavalry-member-0 --log-dir /tmp/cavalry-member-0-log
   ```

   You will see a line that begins `note cluster-member`. Run the command for members
   1 and 2 too, with their own id and directories. The member that leads also prints
   a line that begins `note cluster-no-service`: no program runs beside it yet, and
   there is nothing to do. One of the three lines says `the
   leader`: `this driver is cluster member 2, the leader in term 0, election closed:
   append position 96, commit position 96; its last election began because the member
   started`, when member 2 was elected. The other two say `a follower in term 0,
   election closed`, with the same two positions once their recorders have synced,
   which each member asks its recorder for as soon as an entry is written, and name
   the leader: `; it follows member 2; its last election began because the member
   started`. Every line then names the members that the member's own string gives a
   vote to, `; its members string gives a vote to members 0, 1 and 2`, the same on
   the three, and the version of the cluster protocol that the member runs, `; it
   runs version 3 of the cluster protocol, 0.3.0`. The term is 1 or more where two
   members asked for votes at the same moment and another ballot was taken. Each
   line ends with `; see` and the page that explains it, as every finding does.

5. Stop a follower with Ctrl-C or SIGTERM. It prints `cavalry run: stopping` and
   `cavalry run: closed`. The other two are a quorum and go on.

6. Start a new cluster, and stop the leader this time. Stop the two members that
   still run, remove every member's directories, and start the three again with
   the commands of step 3:

   ```sh
   rm -rf /tmp/cavalry-member-0 /tmp/cavalry-member-0-log /tmp/cavalry-member-1 /tmp/cavalry-member-1-log /tmp/cavalry-member-2 /tmp/cavalry-member-2-log
   ```

   The command removes the six directories of step 3 with every recording in them. Another
   cluster on this host that was made at the same paths loses its log too.

   Without the `rm`, the members start again on the log they kept, as step 7
   shows, and the positions below are higher. Stop the leader that `doctor` names.
   The two followers hear nothing from it for 10 s, the leader heartbeat timeout, and
   elect one of them. About 11 s after the stop, `doctor` on one of them says `the
   leader in term 1, election closed: append position 192, commit position 192; its
   last election began because its leader said nothing for the leader heartbeat
   timeout`, and on the other `a follower in term 1`, which `follows` the new leader.
   Both also print `WARN cluster.leader_heartbeat_timeouts`, once, for the leader
   they lost. A member can notice the loss the other way first: it then says `its
   last election began because its image of the leader's log was no longer
   available`, and prints `WARN cluster.log_images_lost` in place of that line. Both
   mean that the leader is gone.

7. Start the member you stopped again, with its command of step 3: the same id, the
   same driver directory and the log directory it had. When member 2 led and was
   stopped:

   ```sh
   CAVALRY_CLUSTER_MEMBER_ID=2 target/release/cavalry run --dir /tmp/cavalry-member-2 --log-dir /tmp/cavalry-member-2-log
   ```

   It prints `cavalry run: cluster member 2 started`. The member reads back the log
   its log directory holds, joins the leader the other two elected, and replicates
   from it what was committed while it was away. Within a second, `doctor` on it
   says `a follower in term 1, election closed: append position 192, commit position
   192; it follows member 0; its last election began because the member started`,
   with the id of the member that leads now in place of 0.

   Do the same for a member that was stopped, whose process was ended, or whose host
   lost power or whose operating system crashed while it ran. After such a crash its
   driver cuts each recording that was being made to the position the recording had
   synced, and counts each cut in `recording.cut_to_synced`. While that driver runs,
   `cavalry doctor` on it prints a `WARN` line for the counter, which explains the
   cut and asks nothing of you unless the count climbs at every start: then the
   line says to find what stops the driver without `close`. A host that lost power
   starts again, and the directories of this page are under `/tmp`, which macOS and
   many Linux systems empty when a host starts. When this page's one host empties
   it, the three members' directories go together, and no member is left with the
   cluster's log: start the three again as a new cluster, with the commands of step
   3, as step 6 does. What the cluster had committed is gone with them. On three
   hosts, keep each log directory on storage that outlives its host, as the
   prerequisites say. A member whose log directory is gone all the same starts as
   one whose directory has no `log-recordings` file, under "When it does not work",
   while the other two run. That section, under "The member's host lost power", also
   names the one member that starts on a new log directory instead: one that ran a
   driver of an earlier version when the power was lost.

## How to verify it worked

- `cavalry doctor` on each member's directory, with the member's two variables set as
  in step 4, prints one `note cluster-member` line and no `WARN` or `FAIL` line whose
  check begins `cluster-` or `cluster.`.
- Exactly one member says `the leader`, and the other two name it after `it follows
  member`.
- Every member reports `election closed` and the same `commit position`.
- `ls /tmp/cavalry-member-1-log` lists `terms`, the member's record of the terms it
  has joined, and `log-recordings`, its record of which recordings hold its log,
  beside `catalog` and the recording of the leader's log, `0-0.rec` with its time
  index `0.idx`. A member that was started again holds more recordings: one for each
  time it joined a log or caught up.
- A member that started before another may show `WARN receiver.receive_failed`: the
  datagrams it sent before the other member listened were refused by this host's
  kernel. The count stops rising once every member runs.
- Every member's recording holds the same entries at the same positions. To see it,
  stop the three members. Start a driver on one member's directories, in a terminal
  where neither variable is set:

  ```sh
  target/release/cavalry run --dir /tmp/cavalry-member-1 --log-dir /tmp/cavalry-member-1-log
  ```

  In a second terminal, replay that member's recording, as
  [Replay a recording](replay-a-recording.md) says:

  ```sh
  target/release/cavalry replay --dir /tmp/cavalry-member-1 --log-dir /tmp/cavalry-member-1-log --recording 0 --from 0
  ```

  You will see one line, position `0` and a body in hex, and then `replay 3 of
  recording 0 ended at position 96: 1 messages from position 0`. The line is the
  term's first entry, which the leader appended when its election closed. Every
  member's recording gives the same line. `just replay-check` is that check as a gate:
  three members replicate and commit 100,000 entries whose payloads carry a hash
  chain, each member's log is replayed through a driver of its own, across its
  recordings where it holds two, and the gate
  fails unless the three members' lines hash the same and their payloads are the ones
  the leader was offered, in order (`scripts/replay-check.sh`). Its last step holds
  a service's timers the same way: three members with a program beside each that
  schedules 200 timers, one program started again from its snapshot, the leader
  stopped while half of them are pending, and a program that reads the log from
  position 0, and the gate fails unless the two members left and that replay were
  handed the same 200 timers, each once, at the same positions and times.
- A program beside a member reads the entries as the cluster commits them:
  [Read a cluster's committed log from a service](read-the-committed-log.md).
- To have the cluster take a snapshot now, and not at the next 256 MiB of its log:
  [Ask a cluster for a snapshot](ask-for-a-snapshot.md).

## Before you stop a member

**A member whose log was cut at its end runs, follows and votes like any other, and no sign
shows it reliably.** Another member's log can then be the only one left with a committed
entry. When you stop that other member, the cut one can help to elect a leader that lacks
the entry, and the entry is lost. The stop of a leader is the worst case.

So ask two things before you stop a voter that runs, whatever the reason:

1. **Do you know that a voter's log was cut at its end, or do you have a reason to suspect
   it?** Ask it of every voter, the one you want to stop among them. Each of these is a
   reason:

   - A program other than the member truncated a recording of the member's log, or
     deleted whole ones. A job that deletes recordings by age or by size is such
     a program. The last recording can go too: while the member is down, in an election,
     and once its recording stopped on a full disk. So is `cavalry
     record`, where it cannot see that the log is a member's, and every program of which
     you cannot tell what it cut. It is a reason too when only the oldest recordings
     seem to be gone: one of them can have reached past the ones after it, and nothing
     shows that afterwards.
   - Somebody removed or replaced files in a member's log directory by hand.
   - The member was started on an older copy of its log directory. That is one from a backup,
     or one that the member had left, as after a move, or when a service manager started it
     on the default directory.
   - The disk or the virtual machine of a member's host was restored to an earlier state.
   - `cavalry run` ended with `its slot is deleted`, or the append position of a leader
     stands still while clients send and `cavalry doctor` prints no `WARN
     recording-write-failed` for it. With that line the member could not write its log,
     as on a full disk, and that is no reason.

   These are no reason:

   - You do not know. When you took the cluster over, look for a job that removes old files
     or recordings, for a disk that was restored, and at the log directory that each member
     runs on. If you find nothing, go on with question 2.
   - A recording of the log was stopped, and nothing else was done to it. The log is
     whole up to there, but the member records no more of it. When you have a reason for
     no voter, stop that member, the leader too, and start it again on the log directory
     it has, before you stop any other. When you cannot tell whether more was done to
     it, take the log for one that was cut.
   - Older snapshots were deleted as this page says, or a program cut recordings that it
     had started itself.
   - The front of a recording of the log was purged, by `cavalry record --purge` or
     `Cavalry::purge_segments`, and nothing else. The position where the log ends stays
     as it was, and an election compares that one alone in two logs of one term.
     `Cavalry::purge_recording` is another command: it deletes the whole recording. What
     a purge does cost is in the section that the next sentence names.

   When you have a reason, also when you are not sure, do not stop the member yet. [When a
   recording of a member's log was
   deleted](#when-a-recording-of-a-members-log-was-deleted) says what to do in each case, and
   when you can go on.
2. **Does every other voter run, and does it keep up?** `cavalry doctor` on each of them says
   `election closed`, and prints no `WARN cluster.vote_floor` and no `WARN
   recording-write-failed`. Its append position is level with the leader's, or moves with it.
   If not, see to that voter first, unless the step that sent you here says otherwise.

   When that voter cannot come back or cannot catch up, you can stop this member all the
   same. A cluster of three then stands still until this member runs again with its whole
   log. Nothing committed is lost, by the rules of the election. No run has tried it.

Work item 856 is to have a member see at its start that its log was cut.

## When it does not work

**Every step below that starts a member on the log directory it kept is for a log that
nobody cut.** When a recording of a member's log was deleted, truncated or purged, or
may have been, read
[When a recording of a member's log was
deleted](#when-a-recording-of-a-members-log-was-deleted) first. When a quorum of the voters
lost their log directories, read [After a quorum has lost its log
directories](#after-a-quorum-has-lost-its-log-directories) first.

- `cavalry run: CAVALRY_CLUSTER_MEMBERS is set and CAVALRY_CLUSTER_MEMBER_ID is not`,
  or the other way round: a member needs both. Set the one that is missing. Nothing
  was started.
- `FAIL cluster-members` in `doctor`: the members string is one the cluster protocol
  refuses, and the message says why. Or a host name in it resolves to no address on
  this host: `doctor` looks each host name up once, and one finding names the host
  and every member's endpoints that it is the host of. Correct the string on every
  member.
- `FAIL cluster-member-id` in `doctor`: the id is not one of the string's, and the
  message lists the ids it holds; or the string is set and the id is not.
- `cavalry run: member stopped (recordings): the log directory holds a term in its record
  of terms and no log recordings file`: the member's log directory holds `terms` and no
  `log-recordings`. A version of Cavalry before this one wrote the directory, or the file
  was removed. Without it the member cannot tell which recordings hold its log, and it
  does not start. The cluster goes on without this member while the other two run. To
  have three members again, start this member on a new log directory while the other two
  run. It takes a leader once it has heard both, joins them and replicates the log, and
  it withholds its vote and seeks no leadership until it has caught up and joined its
  leader's live log: then `cluster.vote_floor` on its host reads −1 and
  `cluster.vote_floors_cleared` reads 1. While one of the other two is stopped it takes
  no leader, and `cluster.leaders_withheld` on its host rises: start the stopped member
  on the log directory it kept, unless its log was cut at its end, or may have been. It
  catches up only while the leader's log begins at position 0. A member's log no longer
  does once recordings of it were deleted or purged, or once
  `cluster.log_recordings_forgotten` on that member was above 0. That count begins again
  at 0 when the member starts, so 0 proves nothing. When the log of one of the other two
  does begin there, this member can catch up once that one leads. Do not stop the leader
  to bring that about: while it is stopped, this member withholds its vote, so the
  cluster elects no leader and commits nothing. Once the leader runs again, it can be
  elected again. The other member can be elected only if its log holds everything that
  the leader's log does. Leave all three running: this member can catch up if the other
  one comes to lead. Until then the cluster tolerates no failed member.

  While a leader runs, when neither of the other two has a log that begins at position
  0, this member cannot come back to this cluster in this version. You then have two
  choices:
  - Stop this member, or leave it running: it counts toward no commit. The cluster goes
    on with the two other members, and keeps everything it has committed. It then
    tolerates no failed member: when one of the two stops, the cluster commits nothing
    until that one runs again on the log directory it kept. If one of the two loses its
    log directory, that one cannot come back either, and the cluster commits nothing more
    in this version. Before you stop either of the two, ask the cluster for a snapshot,
    as `WARN cluster.log_recordings_forgotten` below says: without one, that member can
    be refused with `log-forgotten` when it starts. If you do not know where a log
    begins, take this choice and leave this member running: it gives up nothing that the
    cluster has committed.
  - Start the cluster again as a new cluster, to have three members: stop every member,
    give every member a new log directory, stop the old cluster's clients as
    "Prerequisites" says, and start the members together. That gives up
    everything the cluster has committed: the new cluster holds none of it. Keep the
    old log directories, which hold the only copies, and never start a member of the
    new cluster on one of them.
- `cavalry run: member stopped (recordings)` with any other message. Read the
  message, since three causes share the prefix:
  - It begins `could not` and names the file and the operating system's reason. The
    member could not open, read, write or sync `log-recordings`: the log directory
    is not writable by the member's user, or its file system is full. Correct the
    permissions or free space, and start the member again on the same log
    directory. A running member prints the same message after `cavalry run: cluster
    member <id>:` and is not stopped by it: it tries the write again in each duty
    cycle, and `cavalry run` gives the member up after 10 s of cycles that fail.
    Start it again on the same log directory once the directory can be written.
  - It says the log directory is another member's, and names both members. Start
    the member with its own log directory.
  - It says the file is damaged, and names the check it failed. Do as for a
    directory with no file, above.
- `cavalry run: member refused (start-stop-timeout)`: the member's driver was still
  making a recording of the member's log, which happens when the member's process
  was ended and its driver ran on. The start stopped the recording, and the driver
  did not say where it stopped within 1 s. Nothing else was changed. Start the
  member again. If the message repeats, run `cavalry doctor --dir` on the member's
  driver directory: the driver is starved of CPU or cannot write its log directory.
- `cavalry run: member refused (terms-lost)`: the member's log directory holds its
  log and no record of its terms. Either there is no `terms` file, or the file holds
  no term: it was removed or replaced, and the member's votes and the terms of its
  log were in it. Start the member with the log directory it had, whole. If the file
  is lost, do as for a directory with no `log-recordings` file, above. Do not put an
  older copy of the file back.
- `member refused (log-directory-held)`: another process holds the lock a
  consensus module takes on the member's log directory. Normally a member runs on
  it, started by `cavalry run` or by a program that embeds a member as a client of
  the host's driver, with this member id or another. A log directory holds one member's files, so this member did not start,
  and it wrote nothing. `cavalry doctor --log-dir <path>` names the holder's pid on
  Linux (`log-directory-held`), and `lsof <path>` names it on any host. Stop that
  process before you start this member on the directory, or start this member with a
  driver and a log directory of its own. A member whose process ended, however it
  ended, holds nothing, so a killed member starts again at once.
- `member refused (log-directory-lock)`: the member's log directory could not be
  opened, or its filesystem refused the lock by which a member holds it. Nothing was
  written, and the member does not start without the lock, as a driver does not start
  without its own. A network filesystem refuses it: on NFS an exclusive lock of
  `flock(2)` needs a descriptor open for writing, which a directory never is, so a
  member that ran on NFS before ADR 0152 meets this at its first start under it.
  `cavalry doctor --log-dir <path>` warns of such a directory in
  `log-directory-backing`. Give the member a log directory on a disk of this host: stop
  its driver, copy the whole directory there as [Copy a member's log
  directory](#copy-a-members-log-directory) says, and start the driver and the member on
  the copy, and never on the old directory again. In an upgrade one member at a time,
  do this for each member before you upgrade it, and read [Before you stop a
  member](#before-you-stop-a-member) first.
- `cavalry run: member refused (listed-recording)`: the `catalog` in the member's
  log directory does not hold the recordings that its `log-recordings` file names.
  The message names the recording and what the catalog holds in its place. The
  directory is not as the member left it: files were removed from it, or it was put
  together from two directories. Start the member with the log directory it had,
  whole. If that directory is lost, do as for a directory with no file, above.
  If a recording of the member's log was deleted while the member ran, [When a recording
  of a member's log was deleted](#when-a-recording-of-a-members-log-was-deleted) has the
  steps.
  One of its messages can come from a directory that nobody changed: `the
  recordings before it ending at` a position, `below where it begins`. A
  truncation of this member's log stopped on a fault part way, and the member then
  led a term or joined one, so its file names a recording that begins past the cut.
  A member of a build since ADR 0148 does neither until the truncation finishes
  (`WARN cluster.truncation_owed`, below), so this comes from a directory an older
  build ran on. Start this member on a new log directory, as for a directory that
  is lost.
  Another names a position `below position` of `the newest snapshot the member can
  read`: the last recordings of the member's log are gone, and the log that is left
  ends below the position the member's start would read it from. A truncation
  never cuts that far, but for [the known limit on a late
  message](../explanation/where-cavalry-is-and-what-is-left.md). So a recording at or above
  the snapshot's position was removed, as by a `purge recording` that a program sent. Cut
  nothing of a member's log: `cavalry record` refuses it, and a program that calls the
  client's functions itself is not refused.
  Start the member with the log directory it had, whole. If that directory is
  lost, do as for a directory with no file, above.
- `cavalry run: member refused (log-short)`: the `catalog` in the member's log
  directory holds every recording that its `log-recordings` file names, and the
  log they hold ends below the position of the member's newest snapshot. The
  message names both positions. The member read its log to the snapshot's position
  before it took the snapshot, so the end of its log has gone since: a recording of
  the log was cut, as by a `truncate recording`, or the `log-recordings` file and
  the `catalog` were put back from a copy older than the `snapshots` file. Never
  truncate a recording of a member's log. Start the member with the log directory
  it had, whole. If that directory is lost, do as for a directory with no file,
  above.
- `cavalry run: cluster member <id>: member stopped (append)`: the member leads, and
  its log publication refused an entry for a reason that waiting does not mend. The
  message names the reason and says what to do:
  - `closed`: the member's client is closed, because its driver stopped answering it
    or was closed. Run `cavalry doctor --dir <the member's driver directory>` to see
    whether the driver runs, and start the member again with its command of step 3,
    unless its log was cut at its end, or may have been. It starts on the log directory
    it had.
  - `max-position-exceeded`: the cluster's log is at the largest position its term
    length allows, and no leader can append past it. Stop every member and start a new
    cluster: use the commands of step 3, each with a new directory after `--log-dir`.
    Do not run the `rm` of step 6, which removes the log. A new cluster gives up
    everything the cluster has committed: it holds none of it. Keep the old log
    directories, which hold the only copies, and never start a member of the new cluster
    on one of them. Stop the old cluster's clients first, as "Prerequisites" says. From
    then on, start each member with its new command.
  - `too-long`: the consensus module appended an entry longer than its own bound.
    That is a fault of Cavalry: report it, with the message.

  `cavalry run` tries the member's cycle again every 100 ms and stops the member
  after 10 s of failures on end. The other two elect a leader meanwhile.
- The cluster commits nothing, every member runs, and `cavalry doctor` on the leader's
  driver directory reports `recording-write-failed`: the leader could not write its
  log, normally because the file system of its log directory is full. It stays leader,
  and `cavalry run` prints nothing. Nothing committed is lost. First read [Before you
  stop a member](#before-you-stop-a-member). Then stop that member with `SIGTERM`: the
  other two elect a leader and commit the entries they hold. Room on
  the disk alone does not mend it, since the stopped recording does not start again by
  itself. Free space as [Free room on a member's disk](#free-room-on-a-members-disk)
  says. Wait until `doctor` on another member says `the leader` and `election
  closed`, before you start the member again. When `doctor` prints `WARN
  cluster.vote_floor` for another member, do not wait for a leader, since none comes
  while this one is stopped. The reason to wait: a leader that is back as the others
  begin to vote can leave the cluster without one ("A cluster can go without a leader
  after its leader restarts", below).
- No client is answered for about 10 s after every member was killed and started again
  at once. Run `cavalry doctor` on each member: it is this when every member that runs
  says `election closed`.

  Here the cluster commits. The service program beside a killed member ran on, or was
  started before its member, and it holds on to the killed driver until the driver
  timeout, 10 s. Where the program connects again by itself when its client closes,
  the wait then ends. To shorten it, start the service program again **after** its
  `cavalry run` has started. By the code, a program that does not connect again stays
  away until you start it again, after a kill and after a stop with `SIGTERM` alike.

  In one run of each on three members, the client had no answer for 1.2 s with the
  service started after its member, 10.1 s with the service left running, and 9.4 s
  with the service started first. After a stop of every member with `SIGTERM` it was
  0.8 s, with the service left running.

  What the cluster committed before the service was back is in the log and is never
  answered. A client that sends such a message again has it in the log twice:
  [`crates/cavalry-client/README.md`](../../crates/cavalry-client/README.md) says what
  to do about it.
- The cluster commits, and one follower stays behind. `cavalry doctor` on that member
  prints `WARN recording-write-failed`, and does not say that the member is behind:
  run it twice, and in the `note cluster-member` line the append position stays the
  same while the commit position moves. The member could not write its log, normally
  because the file system of its log directory is full. It stays behind, also once
  there is room again. The other two go on committing, and until this member has
  caught up the cluster tolerates no failed member.

  Free space as [Free room on a member's disk](#free-room-on-a-members-disk) says. Read
  [Before you stop a member](#before-you-stop-a-member). Then stop that member with
  `SIGTERM`, and start it again on the log directory it had. It
  then follows the leader and catches up, and nothing committed is lost.
- `cavalry run: member refused (log-forgotten)`: the member's log no longer reaches
  back to where its start reads it from. A member that starts takes its sessions
  from its newest snapshot and reads its log from that snapshot's position, or from
  position 0 when it has no snapshot it can read. The refusal names where the log
  begins and which position the start would read from. A log begins above 0 for
  two reasons. A member makes one recording each time it joins a log, catches up or
  leads a term, and it keeps 1,024 of them; past that it forgets the oldest, which
  `cluster.log_recordings_forgotten` counts while it runs. Or recordings were deleted. A
  leader asks for a snapshot every 256 MiB of log, so the refusal means
  that this member's snapshots are gone or older than its log: the cluster goes on
  while the other two run. When the refusal says that the start passed snapshots
  over, start the member once more first: a snapshot that the driver did not play
  back within 5 s, as on a loaded host, is one the next start reads. When the
  member is refused again, or the refusal names no snapshot passed over, do as for
  a directory with no `log-recordings` file, above, to have three members again.
- The member's host lost power, or its operating system crashed, while the member
  ran. Start the member again on its log directory, as after any stop. When its
  driver opens the log directory, it cuts each recording that was being made to the
  position the recording had synced, and drops the frames past it, which the crash
  may have left with no body. `recording.cut_to_synced` on that driver counts each
  recording it cut, and `cavalry doctor` explains it. The member's log then holds
  every entry the member reported and nothing past it, and the member takes what it
  lacks from its leader. The same holds when every host lost power together
  ([ADR 0144](../decisions/0144-keep-a-recordings-synced-position-in-its-time-index-and-cut-a-recording-a-crash-left-live-to-it.md)).
  This holds for a recording that this version's driver was making. A driver of an
  earlier version, version 4 of the durable log or before, kept no synced position,
  so a recording it was making when the power was lost cannot be cut. No release of
  Cavalry carries such a driver: it is a build of `master` that does not hold commit
  dfbbe930, `287: Cut a recording a crash left live to the position it had synced`,
  of 2026-11-22. The date alone does not tell: `master` has earlier commits of that
  day. In the checkout the driver was built from, at the commit it was built at,
  `git merge-base --is-ancestor dfbbe930 HEAD` exits with 0 when the build holds
  that commit. It exits with 1, or prints a `fatal:` line and exits with 128, for
  such a build. A shallow checkout lacks old commits and prints `fatal:` for any
  build: run `git fetch --unshallow` in it first.
  When the member ran such a driver at the loss, do not start it on that log
  directory again, even under a newer driver: start it on a new log directory, as
  for a directory with no `log-recordings` file, above.
- `cavalry run: the cluster member stopped, so the driver stops`, and the process exits
  with 1. The member could not go on, so `cavalry run` gave it up and closed its driver:
  a driver that runs on with the cluster's keys set and no member is not the member you
  started. The rest of the line says why. Either the member's duty cycle failed for 10 s
  on end, and the line ends with the last error, which an entry above explains. Or the
  member's thread panicked, which is a fault of Cavalry: report it with the panic's
  message, which the process printed before that line. Correct what the line names, then
  start `cavalry run` again with the same directories. The other two members elect a
  leader meanwhile. When the line says `its slot is deleted`, a recording of the
  member's log was deleted. Then, and when the log was cut at its end in another way, or
  may have been, do not start it yet: [When a recording of a member's log was
  deleted](#when-a-recording-of-a-members-log-was-deleted) has the order of the steps.
  The line `cavalry run: the cluster member's thread panicked as the member stopped` is
  the same fault, met while `cavalry run` was already stopping the member: for a signal,
  or after it gave the member up for duty cycles that failed. In the second case the
  process printed the line this entry begins with first. The driver closes all the same,
  the exit is 1, and the report is the same.
- `WARN run.member_given_up` in `doctor`, beside `FAIL driver-heartbeat`: the driver
  that made this directory closed because `cavalry run` gave its cluster member up,
  as the entry above says. The count is in the directory the closed driver left, so
  `doctor` says it after the process has gone, until the next `cavalry run` remakes
  the directory. Read the line the process printed that begins `cavalry run: the
  cluster member stopped`.
- `WARN run.member_refused` in `doctor`, beside `FAIL driver-heartbeat`: the driver
  that made this directory closed because its cluster member's start failed. The
  member never ran a duty cycle, so none of its own counters is in the directory:
  this count, which `cavalry run` adds to the driver's file before it closes the
  driver, is the only sign there. Read the line the process printed after the driver
  started; under systemd, `journalctl -u` with the unit reads it again. A line
  beginning `cavalry run: member refused (` or `cavalry run: member stopped (` names
  the reason in its brackets, which an entry above explains. A line beginning
  `cavalry run: the cluster member's thread could not start` means the host had no
  thread to give the member: free one. Correct what the line names, then start
  `cavalry run` again with the same directories.
- `WARN cluster-no-leader`: the member is in an election and has no leader to follow.
  The message says which state its election is in and why it began, from
  `cluster.election_cause`. A leader needs the votes of two of three members. A
  cluster with a quorum that runs, and reaches each other, can stay without a leader
  too: the entries in bold after this one have the cases, and what to do. A
  voter whose log is empty waits until it has heard every other voter, for as long as
  that takes: `cluster.voters_unheard` on it is above 0, and the message says how many it
  has not heard. That is so in a new cluster until every voter has started. It is so too
  when a new cluster's first leader stops before the others hold any of its log and they
  are started again: the two that run are a quorum, and they still wait for that leader,
  because a member that lost its log looks the same. Start the voter it has not heard,
  on the log directory it has, unless its log was cut at its end, or may have been. At a
  start, a member that holds a log waits 60 s, the startup canvass timeout, for a member
  it has not heard, before two of them elect. Run `doctor` on each member's host, and
  check that each host reaches the `consensus` endpoint of every other, the second port
  of each entry in step 1. In canvass the message has one more sentence, for a member
  that has replicated a term it missed: it canvasses again with no leader, in the same
  election, until the leader it replicated from answers it. A member that stays there
  waits for that one member and not for votes, so check the `consensus` endpoints
  between the two hosts. The message ends with how many of the member's elections have
  failed. Three counters each count one rule that fails an election:
  `cluster.join_position_mismatches`, `cluster.truncations_refused` and
  `cluster.log_replications_unavailable`. They do not hold every failure. When more
  elections failed than the three count, the message says how many and what else fails
  an election: a step that made no progress for 10 s, a log the member cannot join its
  leader with, or, on a member that led before its election closed, a term above its own
  or the loss of its quorum, which `cluster.leader_quorum_losses` counts.
- **`cavalry doctor` can give a wrong reason when a cluster elects no leader.** When
  one of three members starts on a new, empty log directory while another member is
  stopped, the two that run may elect no leader. The `cluster-no-leader` finding then
  says that fewer than a quorum of the members run or reach each other. That is not
  the reason: the member on the empty log directory gives no vote until it has heard
  every member, and `cavalry doctor` on that member says so.

  Start the stopped member on the log directory it kept, unless its log was cut at its
  end, or may have been: the cluster then elects a leader. No committed entry is lost.
  If it was or may have been cut, see
  [When a recording of a member's log was
  deleted](#when-a-recording-of-a-members-log-was-deleted) first.

  When the member with the empty log directory was started again at once after its
  stop, the old leader can lead on and commit nothing, and `cavalry doctor` on the
  member with the empty log directory counts the members it has not heard, the leader
  among them. Do not stop the leader: the step is the same, start the stopped member.

  The finding gives the same wrong reason in the cases below in which a quorum of the
  members runs, and reaches each other, and none leads.
- **A new cluster can elect no leader when its first leader loses its log in the
  cluster's first moments.** Another member of a new cluster does not stand for leader
  until it follows the first leader's log and has had that leader's answer. If the first
  leader's log directory is lost before that, and the member starts again on an empty
  one, every member can run and none is elected. The same happens when the recordings of
  its log are deleted before that. It does not end by itself.

  Starting the members again on the log directories they have now does not help. If you
  still have that log directory, with the recordings in it, start the member again on
  it, and the cluster elects.

  If not, start the cluster again as a new cluster: stop every member, give every member
  a new log directory, stop the old cluster's clients as "Prerequisites" says, and start
  the members together. That gives up the entries the cluster
  held from those first moments, and some or all of them can be committed and answered
  to a client. Keep the old log directories: one of them can hold the only copy. This
  page has no step yet that takes it back into a cluster. Never start a member of the
  new cluster on one of them. This step is for a cluster in its first moments alone. In
  a cluster that has run for longer, it gives up everything the cluster has committed.

  This was found by a seeded search in memory, was shown there on 0.1.0's own consensus
  code, and was then made on running drivers by losing the first leader's answers on the
  network. On drivers it was made with a lost log directory. With deleted recordings it
  was made in memory alone.

  The same can come later in a cluster's life, when three things meet: a member that was
  given a new log directory still holds its vote floor, so that `cavalry doctor` prints
  `WARN cluster.vote_floor` for it, another voter lacks an entry that this member holds,
  and the leader's log directory is lost. Nobody is elected then, and rightly: a
  committed entry can be on that member alone. If you still have the lost leader's log
  directory, and that member was not started on another one since, start it again on the
  directory it had: the cluster then elects, and no committed entry is lost. This is the
  one state that step 2 of [After a quorum has lost its log
  directories](#after-a-quorum-has-lost-its-log-directories) allows. If the member was
  started on another directory meanwhile, do what that section says. Without that
  directory, `WARN cluster.vote_floor` below has a step, which gives up the entries that
  only this member still holds. Do not start a new cluster, though the text of that
  `WARN` line names one, and keep every log directory. This was shown in memory, and has
  not been made on running drivers.
- **A cluster can go without a leader after its leader restarts.** It needs a leader
  that stops while it holds an entry no other member has, and that is back about 10 s
  later: within about a tenth of a second of the others' first vote, or up to about a
  second after it where messages take up to 200 ms. With three voters the cluster can
  then be without a leader for about a minute, and for longer where messages take up
  to 200 ms. With five voters it can stay without one: in some cases none came in the
  300 s tried.

  To avoid it, start a stopped leader again at once, so that it runs again within
  about 5 s. If that is not possible, and the others are a quorum without it, wait
  until `cavalry doctor` on another member says `the leader` and `election closed`,
  and then start it. Do not count toward that quorum a member for which `cavalry
  doctor` prints `WARN cluster.vote_floor`. Where the others are no quorum, none of
  them can lead without the stopped member: do not wait, and start it.

  If the cluster has no leader because of this, every voter runs. Read [Before you stop
  a member](#before-you-stop-a-member): its second question has its answer here, since
  no election is closed. Then stop the member that had stopped, wait until `cavalry
  doctor` on another member says `the leader` and
  `election closed`, and start it again on its log directory. When `cavalry doctor`
  prints `WARN cluster.vote_floor` for another member, do not take this step: no
  leader comes while the member you stopped is down. If you have stopped it already,
  start it again on its log directory. No run has tried that case, and 0.1.0 has no
  step for it.

  In every case tried, the cluster then elected and no committed entry was lost; the
  entry that only that member held, which was never committed, is dropped. This was
  found by a seeded search and shown by tests of 0.1.0's own consensus code, both in
  memory. It has not been made on running drivers.
- **A cluster of five can elect no leader, or commit nothing, while two members are
  stopped and a third has an empty log directory.** When the two were stopped before
  the third started on it, the network does not matter: a member with an empty log
  directory gives no vote until it has heard every member, since a stopped one can
  hold a committed entry that the others lack. If the leader was started again too,
  none is elected. If the leader ran on, it leads on and still takes what clients
  offer, and nothing is committed. Each was so in 20 of 20 cases, for the 60 s
  watched.

  When the two stopped after the third had heard them, it needs one link that is
  slower than the others: where a candidate's messages to that third member took 110
  ms or longer, and all others 1 to 2 ms, no leader came in the 60 s watched, in every
  case tried. At 90 ms a leader came every time, after up to 49 s. Where every link
  was slow alike, or the members were in two regions, a leader came within 1.7 s in
  every case tried.

  Start one of the two stopped members again on the log directory it kept, unless its
  log was cut at its end, or may have been: the cluster then commits again. In the
  case of the slower link, it also elects once that link is fast again.

  This was shown in memory on 0.1.0's own election code, and has not been made on
  running drivers.
- **After a network cut, a cluster of three can be without a settled leader for a time
  that grows with the cut.** It needs a member with a shorter log that is cut off at
  the moment it is about to stand for leader, and that stands alone for as long as the
  cut lasts.

  Once the cut has ended, the cluster settles on a leader by itself, and there is no
  step to take. After such cuts of 60 to 65 s it took longer than 10 s in 11 of 200
  cases, 15.6 s at most. After such cuts of 10 minutes it took up to 125 s.

  This was shown in memory on 0.1.0's own election code, and has not been made on
  running drivers.
- `note cluster-joining`: the member has taken its leader, which the message names
  from `cluster.leader_member_id`, and joins the leader's log. The message says what
  the state the member is in waits for: an image of the leader's log on the member's
  `log` endpoint, the fourth field of its entry in `CAVALRY_CLUSTER_MEMBERS`, or the
  leader's replay on its `catchup` endpoint, the fifth, when the member replicates a
  term it missed or begins a catch-up, or both in `follower catch-up`, the last
  state of a catch-up. The two states of a catch-up before it wait on the `catchup`
  endpoint alone: the member subscribes to the live log only when the replay has
  brought its log near the leader's position. The check at the end of the message
  names the endpoints of that state. In `follower ready` the image has arrived, and
  the message names the append position alone and the leader's `consensus` endpoint
  as the one to check. Each must arrive, and the member's append position must then
  reach the leader, within 10 s. Once they have, the election closes, and
  the next `doctor` shows `election closed` and no `cluster-joining`. An election
  that fails begins again by itself, so the message never says to start the cluster
  again; it ends with how many elections have failed, as `cluster-no-leader`
  does. A count that keeps rising is a path that stays closed:
  the leader's host must reach the member's `log` and `catchup` endpoints over UDP,
  9022 and 9023 for member 2 in step 1, and the member's host must reach the
  leader's `consensus` endpoint.
- `WARN cluster-quorum-lost`: the leader heard from fewer than two of three members
  within 10 s, and nothing was committed while that lasted. The leader stopped
  leading each time and held an election, and the finding is on a member that leads
  again. Check that two members run and that each reaches the leader's consensus
  endpoint.
- `WARN cluster.messages_rejected`: the member rejected consensus messages it cannot
  read, and acted on none of them. Members of one major of the cluster protocol read
  each other, whatever their versions, as during an upgrade. So a rejected consensus
  message is usually from a member of another major, and the member may canvass with
  no leader for as long as that member runs. `cavalry doctor` on each member names the
  version that member runs, in its `note cluster-member` line: `it runs version 3 of
  the cluster protocol, 0.3.0`, where the major is the first number of `0.3.0`. Of
  a member that has no `cluster.protocol_version` counter, `doctor` says that `it
  runs a build older than that counter: version 0 of the cluster protocol, or the
  first build of version 1`. Both are of major 0. Start every member on one major:
  [Upgrade a cluster one member at a time](upgrade-a-cluster.md) has what to do when
  two builds are not of one major.
- `WARN cluster.images_beyond_bound`: more than 256 publications reached one of this
  member's endpoints at one time, nearly always its ingress endpoint. The member goes on
  with the 256 that were there first, and never reads the others, though each of them
  says that it is connected. A cluster has at most 10 sessions, so look for a program
  that adds publications and does not close them, and for a few hundred programs that
  connect at one moment: each that is trying to connect holds one publication to every
  member. Let only the cluster's own programs reach the ingress ports. A client that was
  among the others connects again once fewer than 256 are there ([ADR
  0223](../decisions/0223-go-on-past-an-image-that-a-member-cannot-read.md)).
- `WARN cluster.images_gone`: a peer or a cluster client left while this member's process
  was held up for more than 1 s. Nothing committed is lost. Look for what holds the process
  up: `doctor` on this host reports CPU throttling.
- `cluster.committed_bytes_given_up` above 0: this member was elected without entries that
  the cluster had committed, and at least that many bytes of them are gone from the
  cluster's log. It happens only when the voters that held them lost their log
  directories, were started on new ones, or had the end of their logs truncated. Keep
  every old log directory of the cluster, since one of them can hold the entries. No
  command of this version puts them back. What comes from then on is committed as before.
  A count of 0 does not show that nothing is gone: the member counts from the last
  position it was told. It starts again at 0 with the member. `doctor` does not print that
  counter: read it from the `counters` file in the driver's directory ([the counters
  file](../reference/counters-file.md)). [ADR
  0225](../decisions/0225-hold-no-commit-position-past-the-end-of-a-members-own-log.md)
  has the reason.
- `WARN cluster.leader_heartbeat_timeouts`: the follower heard nothing from its leader
  for 10 s and began its election again. Check that the leader runs, that `doctor` on
  the leader's host shows no `cluster-quorum-lost`, and that this host reaches the
  leader's consensus endpoint.
- `WARN cluster.log_images_lost`: the follower lost its image of the leader's log
  stream and began its election again. Check the network path from the leader's log
  endpoint to this host, and the image counters of stream 100 on this member's driver.
- `WARN cluster.log_recordings_unwritten`: the member could not write the file of
  its log's recordings in its driver directory, and no service beside it read the
  log while that lasted. The member's own message begins `member stopped
  (log-recordings)` and names the file and the cause. Check that the driver
  directory is writable by the member's user and that its file system has room. The
  member tries again every 100 ms, so the count rises by about ten a second. After
  10 s of cycles that fail, `cavalry run` stops the member: start it again once the
  directory can be written. A count that no longer rises is a fault that has passed.
- `WARN cluster.log_recordings_unsynced`: the member could not write or sync
  `log-recordings` in its log directory, and the count says how many times. While
  that lasted it reported no position from the recording it was making, so it could
  not follow or lead. Check that the log directory is writable by the member's user,
  that its file system has room and that its device reports no error. After 10 s of
  cycles that fail, `cavalry run` stops the member with `member stopped
  (recordings)` and a message that begins `could not`, above: start it again on the
  same log directory once the directory can be written. A count that no longer
  rises is a fault that has passed.
- `WARN cluster.log_recordings_forgotten`: the member's log is in more than 1,024
  recordings, and it has forgotten the oldest. It runs on. Before you stop it, read
  [Before you stop a member](#before-you-stop-a-member). It also needs a new snapshot,
  so that it can start again. Run `cavalry doctor` on this member, and
  write down the count of `WARN cluster.snapshots_failed`, 0 when the line is absent.
  Then [ask the cluster for a snapshot](ask-for-a-snapshot.md), and after 5 s run
  `cavalry doctor` on this member again. Its `note cluster-member` line has to say
  `election closed`, and its append position and its commit position both have to be at
  or past the position that the command printed. If the election is open or a position is
  lower, wait and run `cavalry doctor` again, until one run shows all of this. The member
  may only now have begun its snapshot. So wait 5 s more, and run `cavalry doctor` once
  more. Stop the member only when this last run shows all of this again, and the count
  has not risen. If the count rose, ask for a snapshot again, and begin these runs again.
  These signs do not prove that a member has the snapshot. Its own read of its log can be
  further behind, as when it started moments ago, or its disk can be very slow. If it is
  refused after all, the entry `member refused (log-forgotten)` above says what to do,
  and the cluster goes on with the other two. The program beside the member needs a
  [snapshot of its own](take-a-services-snapshot.md): without one it cannot start again
  beside this log. Two requests fail meanwhile. A member that asks it for the log below
  the oldest recording it kept receives none, and counts
  `cluster.log_replications_unavailable` when its wait ends. A service that asks for that
  part of the log is refused by start replay with code 23. The member starts again on
  this log directory from its newest snapshot, when that snapshot is of a position at or
  above where its log now begins. When it is not, `cavalry run` refuses the member with
  `member refused (log-forgotten)`, above, and the cluster goes on with the other two. To
  have three members again then, do as that entry says, for one member at a time. Before
  you stop another, wait until `cavalry doctor` on this one says `election closed` in its
  `note cluster-member` line and prints no `WARN cluster.vote_floor`. The gauge
  `cluster.vote_floor` alone does not tell: it reads −1 too on a member that holds
  nothing yet.
- `WARN cluster.snapshots_failed`: the member gave up a snapshot of its sessions
  that the leader's log asked for, and the count says how many times. The member's
  log is whole, nothing committed is lost, and the member runs on. Read three
  counters of this member's driver, which the same `doctor` prints when they are
  above 0. `driver.registry_full`: the driver had no room for the snapshot's
  recording. `recording.start_failed`: the recording's files could not be created
  in the log directory. `recording.write_failed`: a write or a sync to the log
  directory failed. Check that the log directory is writable by the driver's user
  and that its file system has room. Where one of the three is above 0, this
  member took no snapshot where the others did: until it takes one, a start of
  this member reads more of its log than a start of the others does. If none of
  the three is above 0, one of three causes explains the count. A step took the
  driver longer than a second, as on a loaded host or a slow disk. Or the
  recorder took longer than 2 s to sync this member's log to the snapshot's
  position, as on a loaded host or a slow disk: a member lists a snapshot only
  once its own log has synced to the snapshot's position
  ([ADR 0143](../decisions/0143-list-a-members-snapshot-once-its-log-has-synced-to-the-snapshots-position.md)).
  Or the leader was asked for a second snapshot while the first was being taken:
  `cluster.snapshot_actions` on the leader then rose twice within a few seconds,
  every member counts one snapshot given up, and each still takes the first. For
  the first two, check the load of this host and the latency of the log
  directory's device. The leader asks for the next snapshot when its log has
  grown by 256 MiB, and the member takes that one by itself. A count that no
  longer rises is a fault that has passed.
- `WARN cluster.snapshots_passed_over`: when this member started, it could not
  read its newest snapshot, and the count says how many snapshots it passed over.
  It started from an older snapshot, or from none, and read more of its log.
  Nothing committed is lost. The member's counter `cluster.snapshot_start_position`
  holds the position it started from, or -1 when it started from none. A start
  passes a snapshot over
  for one of three reasons. The snapshot's recording is gone from the log
  directory, as after a `purge recording` of the snapshot itself. The driver found
  the recording damaged, which `recording.invalidated` on this member's driver
  counts: check the log directory's device. Or the driver did not play the
  recording back within 5 s: check the load of this host. A start waits those 5 s
  for each snapshot that the driver does not play back, and a member lists 64
  snapshots at most, so such a start takes up to 320 s before the member runs. When
  none of the three
  explains the count, the recording holds something that no member writes as a
  snapshot. That is a fault of Cavalry, or a file of the log directory that was
  changed by hand: report it, with the log directory. There is nothing to do for
  the member. Its next snapshot is listed after the ones it passed over, and its
  next start takes that one. The count stays until the member starts again.
- `WARN cluster.service_snapshots_failed`: the service beside this member gave up
  a snapshot of its program's state, and the count says how many times. Nothing
  committed is lost, and the service reads on. The service's own error names the
  step. Check first that the member runs: a service whose member is stopped writes
  its recording and has nobody to tell. Then read three counters of this member's
  driver, which the same `doctor` prints when they are above 0.
  `driver.registry_full`: the driver had no room for the snapshot's publication or
  its recording. `recording.start_failed`: the recording's files could not be
  created in the log directory. `recording.write_failed`: a write or a sync to the
  log directory failed. The service takes the next snapshot by itself, when the
  leader's log has grown by 256 MiB. A count that no longer rises is a fault that
  has passed.
- `WARN cluster-voters`: this member runs with a members string that gives a vote
  to other members than `CAVALRY_CLUSTER_MEMBERS` does on its host. The line names
  both sets. A member takes the string when it starts. While a standby is promoted,
  the members are started with the new string one at a time, and each has this line
  until its turn: [Promote a standby to a voter](promote-a-standby.md). With no
  change under way, one of the two strings is older. Read the voters in
  the other members' `note cluster-member` lines: with no change under way they
  are one set, those of the cluster's newest string. If the variable on this host
  is the older, correct the variable and start nothing. If the member runs the older,
  read [Before you stop a member](#before-you-stop-a-member), and start the member again
  with the newest. Never start a member with the
  older one, but for [a voter that loses its log directory during a
  change](promote-a-standby.md#if-a-voter-loses-its-log-directory-during-the-change), which
  can have to run with it until it has caught up. Do not leave it: two members whose strings differ by more than one
  member's `standby` mark can elect a leader that lacks an entry the cluster
  committed.
- `WARN cluster-leader-standby`: this member lost its log directory while a standby's mark
  was changed, and it follows a leader that its own members string marks a standby. With
  that string it can help to elect a leader that lacks an entry the cluster committed, and
  the leader it follows can be the only member that still holds the entry. Do not stop that
  leader. Start this member again with the members string that gives that leader a vote, on
  the log directory it has now. The line says whether `CAVALRY_CLUSTER_MEMBERS` on this host
  is that string. Then go on with [If a voter loses its log directory during the
  change](promote-a-standby.md#if-a-voter-loses-its-log-directory-during-the-change).
- `WARN cluster.standby_vote_requests`: this member is a standby, and a member
  whose string gives it a vote asked it for one. It gave none. The two ran with
  strings that differ. That is so while a voter that runs is made a standby: go on with
  the steps of that change. When a voter has lost its log directory during the change, do
  first what [If a voter loses its log directory during the
  change](promote-a-standby.md#if-a-voter-loses-its-log-directory-during-the-change) says:
  that voter can have to run with the older string until it has caught up, and with the
  cluster's string too early it can cost a committed entry. If no such change was made since
  this member started, read the voters in every member's `note
  cluster-member` line, which are one set where the strings agree. Read [Before you stop
  a member](#before-you-stop-a-member), and start the member whose line differs with the
  cluster's string. A member whose host holds
  an older string prints no `WARN cluster-voters`. The count stays until this
  member starts again: [Promote a standby to a voter](promote-a-standby.md).
- `WARN cluster.vote_floor`: this member took a leader with its log empty, or its start
  found the last recordings of its log missing, and since it started it has not caught
  up past its vote floor and its leader's answer to its present run, and joined its
  leader's live log. The line says one of five things:
  - how many bytes its `cluster.append_position` is short of its vote floor;
  - that it runs a build before ADR 0161, which never clears its floor: start it on
    the last build of version 2 of the cluster protocol before an upgrade to version 3,
    since a build of version 3 withholds on that floor until a leader of version 3
    answers it;
  - that no leader has answered it yet: a leader of a version of the cluster protocol
    before 3 answers none, so it waits for a leader of version 3 (see
    [Upgrade a cluster](upgrade-a-cluster.md));
  - how many bytes it is short of its leader's answer, which it reaches as it
    catches up;
  - or that it has not yet joined the live log.

  It lost its log directory, it joined a new cluster after the first term began, or it
  is a new cluster's follower that has not been answered yet. Or recordings at the end
  of its log are missing from its driver's catalog: they were deleted, or the member
  stopped while it cut its log to join a leader. It cannot tell which, so it takes the
  log it has left for one that may lack a committed entry ([ADR
  0213](../decisions/0213-withhold-the-vote-of-a-member-whose-last-recordings-are-missing.md)).
  Until its floor clears, it does not stand for leader, and it votes only once every
  voter has reported and no voter's log is longer than the candidate's. So both other
  members have to run for an election to succeed, and that is not always enough. A
  member at or past its floor withholds still after a start that came before it joined:
  it waits for the live log too, not for the position alone. It catches up and joins
  from its leader by itself, and the line goes once it has. If its leader is lost for
  good before it joins, no member that prints this line can stand in the election that
  follows. First start every stopped voter on the log directory it kept: a quorum of
  voters that hold the log elects without this member. Do not do that with one whose log
  was cut at its end, or may have been: [When a recording of a member's log was
  deleted](#when-a-recording-of-a-members-log-was-deleted) has what to do with it. Then:
  - When every voter but the lost leader runs and prints this line with a
    `cluster.append_position` of 0, as a new cluster's followers do whose first leader
    was lost, no voter that runs holds an entry: whatever the cluster committed is on
    the lost leader alone. If you still have that leader's log directory, and it was not
    started on another one since, start it again on the directory it had. If it was
    started on another one, do what [After a quorum has lost its log
    directories](#after-a-quorum-has-lost-its-log-directories) says, and in a new cluster
    the step of "A new cluster can elect no leader", above. If the directory stays lost,
    start the cluster again as a new cluster, every member on a new log directory, which
    gives up what that leader held: everything the cluster committed. Stop the old
    cluster's clients first, as "Prerequisites" says. Keep the old log directories, and
    never start a member of the new cluster on one of them.
  - When you have only now started a new cluster, every voter runs, none leads, and the
    first leader lost its log directory, or the recordings in it were deleted: do the
    step of "A new cluster can elect no leader", above.
  - When the members were upgraded all at once from a build before ADR 0161, each
    holds the floor that build stored and never cleared. With every voter running,
    start again on that build before ADR 0161 the member whose
    `cluster.append_position` is at least every other's: it votes and stands once its
    log is at or past its floor. Start the others on the last build of version 2 of
    the cluster protocol, a build of ADR 0161, which votes for it by the one voting
    case and clears its floor once it has joined that leader's live log, with no
    answer needed. Then start that member on the same build of version 2, and once
    every member's line has gone, upgrade to version 3 one member at a time
    ([Upgrade a cluster](upgrade-a-cluster.md)). A member of version 3 started beside
    a leader before version 3 would wait for an answer that never comes.
  - When a voter's host, or its log directory, is gone for good. First check that this
    is your case. Every voter but the lost one runs, or its start was refused with
    `listed-recording` after a deletion. At least one that runs does not print this
    line, has a `cluster.append_position` above 0, and no recording of its log was
    truncated, purged or deleted. Otherwise this is not your case. If the log directory
    can come back, take no step: that member, started on the directory it had, ends the wait and
    gives up nothing. If it cannot, take these steps in this order:
    1. Start the lost voter on a new log directory, at its address in the members
       string. Do the same with a voter whose start was refused, and keep its old
       directory: what only that one held is given up here. Wait until every voter runs
       and reaches the others, and then five minutes more: a try to elect that fails can
       cost 60 s, and the next one can succeed. With every voter running that is a wide
       margin, but it is not a bound: it was tried in memory with three voters, and not
       with five or over a slow network. If a leader is elected, the others catch up
       with it: go on with "Once a leader is elected", below.
    2. If none is, and no voter without this line has a log of which a recording was
       truncated, purged or deleted, stop each voter that prints this line and has a
       `cluster.append_position` above 0.
       Keep its log directory, and start it on a new one
       too. A voter without the line is then elected. **This gives up every entry that it
       does not hold, and committed ones can be among them.** A new cluster would give
       up all. When a voter without this line has such a log, stop nothing, and keep
       every log directory: this version has no step for it. What is left is a new
       cluster, every member on a new log directory, which gives up everything that this
       one committed. Stop the old cluster's clients first, as "Prerequisites" says.

    Do not choose between the two steps by the positions. Two logs are compared by their
    last term first, and `cavalry doctor` cannot show that term for a member that has no
    leader. An entry that only the lost host and the members with this line held is gone
    after either step, and nothing says so. Where recordings were deleted, a voter
    without this line that was below another, in the positions written down before the
    first start, shows that there can have been such entries. Both steps were run in
    memory, with three voters.

    Once a leader is elected after these steps, count the voters that began on an empty
    log directory since the cluster last had a leader that all of them had caught up
    with: those you started on a new one, and each that printed this line, or had a
    `cluster.append_position` of 0, before these steps. When they are more than half of
    the voters, standbys not counted, a quorum has lost its logs. Do step 3 of [After a
    quorum has lost its log directories](#after-a-quorum-has-lost-its-log-directories)
    for each standby, also one that never stopped. And when a directory that counted as
    gone turns up later, start no member on it, and keep it.
  - When recordings were deleted from the logs of some voters, every voter was started
    again and runs, each voter's host reaches the `consensus` endpoint of every other, and
    nobody was elected within five minutes of that. At least one voter does not print
    this line and has a `cluster.append_position` above 0. Take step 2 of the entry
    before this one. It gives up the same: every entry that the voter which is then
    elected does not hold. Where a host does not reach another, mend that first: an
    election can still keep what the step gives up. Then do what the entry before this one
    says under "Once a leader is elected".
  - Only when you know that recordings were deleted from the end of every voter's log,
    or of every voter's that is left when the log directories of the others are gone for
    good: every voter that runs prints this line, and nobody leads. Nothing ends that by
    itself. Start the cluster again as a new cluster, every member on a new log
    directory, which gives up everything the cluster committed. Stop the old cluster's
    clients first, as "Prerequisites" says.
  - The only voter of a cluster leads with the log it has left, and prints this line from
    then on. A cluster of one member commits nothing, with this line or without it.

  Where a step gives a member a new log directory, keep the old one, and never start a
  member on it again.

  If no leader runs, every voter does, and one of them has a `cluster.append_position`
  above 0, do not start a new cluster, unless you have only now started this one, or
  recordings were deleted from the end of every voter's log, or of every voter's that is
  left. When the leader's log directory was lost, the last paragraph of "A new cluster
  can elect no leader", above, has the step. What follows here is for a cluster whose
  leader runs.

  If a leader runs, and the bytes short stay the same while the cluster appends, find
  out why before you change anything:
  - The leader's host may not reach this member. Check this member's `log` and `catchup`
    endpoints, as `note cluster-joining` above says.
  - The leader's log may no longer reach back to this member's `cluster.append_position`,
    which is 0 when this member's log is empty. That can be so once recordings of
    it were deleted or purged, or once
    `cluster.log_recordings_forgotten` on the leader was above 0. That count begins again
    at 0 when the leader starts, so 0 proves nothing. This member then cannot catch up
    while that member leads. When the log of the other member does reach back that far,
    this member can catch up once that one leads. Do not stop the leader to bring that
    about: while it is stopped, this member withholds its vote, so the cluster elects no
    leader and commits nothing. Once the leader runs again, it can be elected again. The
    other member can be elected only if its log holds everything that the leader's log
    does. Leave all three running: this member can catch up if the other one comes to
    lead. Until then the cluster tolerates no failed member.

  While a leader runs, when neither of the other two has a log that reaches back that
  far, this member cannot catch up in this version. You then have two choices:
  - Stop this member, or leave it running: it counts toward no commit. The cluster goes
    on with the two other members, and keeps everything it has committed. It then
    tolerates no failed member: when one of the two stops, the cluster commits nothing
    until that one runs again on the log directory it kept. If one of the two loses its
    log directory, that one cannot come back either, and the cluster commits nothing more
    in this version. Before you stop either of the two, ask the cluster for a snapshot,
    as `WARN cluster.log_recordings_forgotten` above says: without one, that member can
    be refused with `log-forgotten` when it starts. If you do not know where a log
    begins, take this choice and leave this member running: it gives up nothing that the
    cluster has committed.
  - Start the cluster again as a new cluster, to have three members: stop every member,
    give every member a new log directory, stop the old cluster's clients as
    "Prerequisites" says, and start the members together. That gives up
    everything the cluster has committed: the new cluster holds none of it. Keep the
    old log directories, which hold the only copies, and never start a member of the
    new cluster on one of them.

  The reasons for the vote floor are in three decisions
  ([ADR 0145](../decisions/0145-withhold-the-vote-of-a-member-that-lost-its-log-until-it-holds-what-the-cluster-held.md),
  [ADR 0161](../decisions/0161-hold-a-members-vote-floor-until-it-has-joined-the-live-log-and-then-clear-it.md),
  [ADR 0163](../decisions/0163-clear-a-vote-floor-only-on-a-leaders-answer-to-the-present-run.md)).
  A standby that starts on an empty log directory stores a vote floor too, and
  `cavalry doctor` prints no line for it: a standby has no vote to withhold. Once
  it is promoted to a voter ([Promote a standby to a voter](promote-a-standby.md)),
  the line applies to it as written.
- `WARN cluster.votes_withheld`: this member, holding a vote floor or with its log
  empty, answered a candidate's request with no vote, and the count says how many times.
  A vote from it could have elected a leader that lacks an entry the cluster committed
  with its acknowledgement before it lost its log, or the last recordings of it. An
  election succeeds without it while a quorum of the other members votes. If no leader
  is elected while the count rises, start every stopped voter on the log directory it
  kept, but none whose log was cut at its end, or may have been. The count stays until
  this member
  starts again. When this member's `note cluster-member` line says `election closed` and
  `cavalry doctor` prints no `WARN cluster.vote_floor` for it, the count is history: the
  member has caught up and votes again.
- `WARN cluster.leaders_withheld`: this member started on an empty log directory, a
  leader answered it, and it has not taken that leader yet; the count says how many
  times it passed one over. It takes a leader only once it has heard every other voter,
  since only a voter it has not heard could show that a later term was elected without
  that leader. Run `cavalry doctor` on each other member's host: the member whose driver
  is stopped, or whose host cannot reach this one, is the one it waits for. Start that
  member on the log directory it kept, unless its log was cut at its end or may have
  been, or mend the path between the two, and this member takes its leader within 100
  ms. When another member leads, every member runs and reaches this one, and this member's
  `cluster.leaders_withheld` still rises after a minute, start this member again on the
  log directory it has: it heard a term from a voter that has lost its log since, and
  waits for it. That was run in memory (work item 907). A member of a build before ADR
  0145 does not answer it until that member canvasses in an election or is upgraded.
  `cavalry doctor` prints the line only while this member's log is empty and it has no
  leader. The count stays until this member starts again, so in a later election it says
  nothing of why there is no leader.
- `WARN cluster.truncation_owed`: a truncation of this member's log, which a new
  leader asked for, faulted part way, and the member owes it; the line names the
  position it owes and the end it reports. The driver refused a command, did not
  answer in time, or a write to the log directory failed: `cavalry run` printed that
  error for the member. Until the truncation finishes the member neither leads nor
  joins a log, so the cluster elects a leader only while both other members run.
  The member asks for the truncation again at each duty cycle, and the line goes
  once it finishes. While it keeps failing the member reads and sends nothing, and
  `cavalry run` gives it up after 10 s of failed cycles: mend what the error names,
  then start the member again on the log directory it kept. Its start makes that
  directory agree with itself, and the next leader asks for whatever the fault left
  uncut
  ([ADR 0148](../decisions/0148-keep-a-member-whose-truncation-faulted-out-of-the-log-until-it-finishes-the-truncation.md)).
- `WARN cluster.truncations_faulted`: how many truncations of this member's log
  faulted part way. With no `WARN cluster.truncation_owed` line for the member,
  each one finished, and the count is history. It stays until this member starts
  again. A count that rises often names a driver or a disk to look at: the line
  `cavalry run` printed for each fault says which.
- `WARN cluster-no-service`: this member leads and holds timers, which a service
  told it of, and no service runs beside it now. The program beside this member
  has stopped. A member is told of timers only by the service beside it, and only
  a leader appends a timer's event, so where the program runs beside the other
  members, its timers wait while this member leads. Nothing answers what is
  appended in the term meanwhile either: a reply is sent by the service beside
  the leader. Start the program beside this member. A client whose message got no
  reply sends it again, with the same id, since the message can be in the log all the
  same: [`crates/cavalry-client/README.md`](../../crates/cavalry-client/README.md) says
  what the service does with it.
  `cavalry doctor` reads this from the driver's counters: a service adds counters
  of its own there, keyed by its member's id, `cluster.replies_dropped` when it
  first opens its member's log, and holds them until it closes. A program that
  only reads the committed log, as that of [Read a cluster's committed log from a
  service](read-the-committed-log.md) does, adds none of them and is not seen as
  one.
  A program that was killed, with no close, is seen about 10 s later, when the
  driver has timed its client out, and one that started a moment ago has not added
  them yet
  ([ADR 0167](../decisions/0167-have-doctor-name-a-leader-beside-which-no-service-runs.md)).
- `note cluster-no-service`: this member leads, holds no timer, and no service
  runs beside it. In a cluster that runs no program yet, that is how it is, and
  there is nothing to do. Where a program runs beside the other members, start
  it beside this member too: until then its timers wait and nothing answers
  what is appended in the term, as for the warning above. The leader's host
  cannot tell the two cases apart, which is why this is a note
  ([ADR 0167](../decisions/0167-have-doctor-name-a-leader-beside-which-no-service-runs.md)).
- `WARN cluster.timers`: this member leads and holds no timer, while the service
  beside it has timers pending; the line names how many. A service sends its member
  every pending timer again each second, and tells it nothing while it reads its
  history after a start, so a first run of `cavalry doctor` may catch the second
  after a member started or a service that is still reading. When a second run,
  after the service has read its log to its end, says the same, the
  member is not told: an application's timers wait while this member leads, since
  only a leader appends a timer's event. Check that the service beside this member
  runs and reads its log, and that `cluster.messages_rejected` on this host does
  not rise, which is a service of another build than its member
  ([ADR 0151](../decisions/0151-give-a-clusters-service-timers-that-every-service-decides-from-the-log.md)).
- `WARN cluster.timers_cleared`: this member's table of timers was full, 2,048,
  with no timer in it whose event the member had appended. That is more than the
  service beside it can have pending, so some of them were pending nowhere, and
  the member could not tell which: it removed them all and kept the one it was
  sent. No timer is lost: a service sends every pending timer again each second,
  and a timer may be late by that much. A count that keeps rising is a service
  whose cancels do not reach this member: check that the service beside it runs
  and reads its log, and look for `WARN cluster.service_timer_cancels_dropped` on
  this host
  ([ADR 0151](../decisions/0151-give-a-clusters-service-timers-that-every-service-decides-from-the-log.md)).
- `WARN cluster.service_timer_cancels_dropped`: the service beside this member
  held 1,024 cancels that its member had not read, and dropped the oldest for the
  next. No timer is handed to a program wrongly: the member keeps each such timer
  until it appends an event for it, which every service passes over. Check that
  the member runs.
- `WARN cluster.service_snapshots_passed_over`: the service beside this member was
  told of a snapshot when it started, and could not take it. It read the log from
  position 0. Nothing committed is lost. If this member's log no longer begins at
  0, the service's own error says that its replay was refused, and the service
  does not run. Start the service once more first: a snapshot that the driver did
  not play back within 5 s, as on a loaded host, is one the next start reads, and
  so is one whose replay another client stopped before the recording's end. When
  it is passed over again, the snapshot's recording is gone from the log
  directory, or the driver found it damaged, which `recording.invalidated` on this
  member's driver counts: check the log directory's device. The service takes its
  next snapshot by itself, and its next start reads that one. Where the service's own
  error says that its replay was refused, and this member's log no longer begins at 0,
  the service does not run and takes none. Nothing on this host brings it back then: do
  as `member refused (log-forgotten)`, above, says for a member that is refused again, with
  its conditions, and read [Before you stop a member](#before-you-stop-a-member) first. Only
  a refusal for
  the recording itself, error code 21 or 23, is counted here. A driver that had no
  room for the replay, error code 10, which `driver.registry_full` counts, or that
  refused it for another reason, made `ClusterService::restore` return the
  driver's error: the service did not start, and the program calls `restore`
  again.
- `note log-directory-snapshots`: the numbers of the recordings that hold older snapshots
  of this member or of its service. Nothing is wrong. They can be deleted to free room,
  and nothing else of a member can: [Delete a member's older
  snapshots](#delete-a-members-older-snapshots).
- `WARN cluster.service_acks_rejected`: a service beside this member said that it
  took a snapshot, and the member listed nothing for it. Nothing committed is
  lost. A count that rises with every snapshot has one of two causes. More than
  one service beside this member takes snapshots, where one does in this version:
  run one. Or the service is of another version than the member: run
  `cavalry --version` on the host and start both on one version. A count that
  rose once is a service's snapshot whose recording the driver found damaged,
  which `recording.invalidated` on this member's driver counts: check the log
  directory's device.
- `WARN cluster-leader-not-recorded`: this member leads, and its driver is not making the
  recording that the member holds as that of its log. Nothing that it appends is recorded
  on this host. Run `cavalry doctor` once more, since a leader that is just leaving can show
  it for a moment. If it stays, look for `WARN recording-write-failed` and check the disk of
  the log directory. Then read [Before you stop a member](#before-you-stop-a-member), and
  start this member again on its log directory.
- `WARN cluster-earlier-publications`, and the error `member stopped (earlier-publications)`
  that `do_work` returns to the member's program: this member was elected to lead, and its
  process was killed 16 times or more in the last 10 s while it led or began to lead. Its
  driver still holds the log publications of those runs, and the member appends nothing
  until the driver has removed them. Call `do_work` again. Both end once the member leads. If they come back, find
  what kills the process. Only a program that embeds a member as a
  client of a driver in another process can meet this, and not `cavalry run`, which holds both
  in one process ([ADR
  0231](../decisions/0231-have-a-leader-record-its-own-publication-alone.md)).
- `note cluster-commit-waits`: the leader has appended more than a quorum has
  recorded. Each member asks its recorder to sync an entry as soon as it is written,
  so what waits at any moment is what was appended since the syncs now running began.
  A request that a member's driver refused, its recorder's queue of requests full,
  leaves the entry to the recorder's own sync, within a second; `driver.registry_full`
  on that member's driver counts the refusals. If the commit position stays where it
  is while the append position moves, run `doctor` on each member's host: the leader's
  own disk is one of the quorum's.

## Free room on a member's disk

**In 0.1.0 nothing makes a member's log shorter, and it grows until the disk is full.**
Every member's disk has to hold the whole log for as long as the cluster lives ([ADR
0215](../decisions/0215-cut-nothing-of-a-cluster-members-log-by-command.md)). It also holds
every snapshot taken, unless you delete the older ones. So plan the disk for the log's
growth, delete the older snapshots, and move a member to a larger disk in time. Work item
873 is for a log that can be made shorter.

**Begin at the first warning.** `cavalry doctor` prints `recording-over-half` when one
recording takes over half of its file system, and `log-directory-space` when under a tenth
is free. It does not know how fast your log grows: when it writes a tenth of the disk
within a day, begin earlier. All the logs of a cluster grow alike, so the other members
need the same soon.

If there are files on the disk that are not in the member's log directory, removing them
frees room too. If the member could not write its log already, it then has to be stopped
and started again: the entries on `recording-write-failed`, above, say when.

**Give `cavalry doctor` the member's log directory each time,** in this section and its
parts, for the member that you move and for every other one:

```text
target/release/cavalry doctor --dir <driver directory> --log-dir <the member's log directory>
```

Without `--log-dir` it reads the directory that the driver in `--dir` records into, or did
last. It reads the default directory when that driver's counters file is gone or names no
log directory, when the path is over 110 bytes, and when the path does not lead to the
driver's log from where you run `doctor`. When the member does not run on the default one,
nothing there tells `doctor` that a member is concerned. It can then say to use another log
directory, or to purge a recording. Do neither for a member.

### Delete a member's older snapshots

A member and the service beside it each write a snapshot for every 256 MiB of log, and for
each one you ask for. Nothing removes them by itself. With a large state they can take more
room than the log. While the log is whole, a start needs the newest of each alone, and
deleting the older ones loses nothing.

**Do it before the disk is full.** Once the member could not write its log, `cavalry record`
refuses this too, and a move to a larger disk is what is left.

**Delete none when the member's log may no longer begin at 0.** That is so when `cavalry
doctor` prints `WARN cluster.log_recordings_forgotten` for the member, or has printed it
before, when a program deleted the log's first recordings, and when one removed the first
bytes of a recording, as `cavalry record --purge` and the client's `purge_segments` do. When
you cannot tell, delete none. An older snapshot can be the member's only way to start then.

1. Run `cavalry doctor` with the member's log directory. Where there are older snapshots, it
   prints a `note log-directory-snapshots` line with their numbers:

   ```text
   target/release/cavalry doctor --dir <driver directory> --log-dir <log directory>
   ```

2. Delete each of those numbers, and no other one, while the member runs:

   ```text
   target/release/cavalry record --delete <number> --dir <driver directory> --log-dir <log directory>
   ```

3. When that is refused with `a start can need it`, a start passed the newest snapshot over,
   or the service has not started from one yet. Stop the service beside the member and start
   it again, and give the command again. Do this on a follower where you have the choice:
   the service beside the leader is the one that answers the clients, and what the cluster
   commits before it is back is never answered. When the command is still refused, leave the
   snapshots, and read the entry on `cluster.snapshots_passed_over` or
   `cluster.service_snapshots_passed_over`, above.

**Beside some services no snapshot can be deleted at all,** the member's own ones included:
when no service runs beside the member, when its program takes no snapshots, or when the
program never calls `ClusterService::restore`. The command then refuses every one with the
same words, and `doctor` names them all the same. Plan the disk for them too.

A member lists its newest 64 snapshots. `doctor` does not name one that it no longer lists,
so delete the older ones before that. Work item 874 is to change it.

### Move a member to a larger disk

The cluster is without the member while it is stopped and until it has caught up, and a
cluster of three then tolerates no failed member. So do it for one member at a time, and
where you have the choice, move a follower. When the leader is stopped, the others notice
it after 10 s, and until they have elected a new one the cluster answers nothing. Messages
that clients had sent and that were not answered yet can be lost then: a client sends them
again when no answer comes.

1. Ask the two questions of [Before you stop a member](#before-you-stop-a-member). When the
   first one gives you a reason, for this member or for another, do not stop this member, and
   do first what that section says. Step 2 has two exceptions to its second question.
2. Look at every other member too, with `cavalry doctor` and that member's `--log-dir`. In
   the `note cluster-member` line its append position is level with the leader's, or moves
   with it, and there is no `WARN recording-write-failed`. Otherwise see to that one first,
   with these exceptions:

   - **Its disk is full as well.** Then the cluster may commit nothing already. When the
     leader's disk is one of the full ones, move the leader first: a leader that cannot
     write its log stays leader and commits nothing, whatever the others have. When the
     leader's is not, move the one with the highest append position first, since it has the
     least to catch up. That is by the code, and no run has tried it.
   - **It cannot come back.** You can still move this member, and nothing committed is lost
     by it. In a cluster of three the cluster then stands still from step 4 until this
     member runs again.

3. Run `doctor` with the `--log-dir` of the member to move, while it runs. When it prints
   `WARN cluster.log_recordings_forgotten`, the member needs a new snapshot before it is
   stopped, or its start can be refused. That entry, above, says how to ask for one and how to see that the member has it. A member that could not
   write its log, on a full disk, takes none: it has the snapshots it has, and when its
   start is refused with `log-forgotten`, that entry, above, says what to do.
4. Stop the member. Where a service manager starts it, first take the member out of its
   hands, or it is started on the old directory again. Stop the member with `SIGTERM`, and
   the service beside it. Make sure that the member's process has ended. Everything that
   another program recorded through this driver ends here too, and has to be started again
   after step 7.
5. Copy the log directory to the larger disk of this host, as [Copy a member's log
   directory](#copy-a-members-log-directory) says, with all its steps.
6. When the member led, wait until `cavalry doctor` on another member, with that member's
   `--log-dir`, says `the leader` and `election closed`. When none does within a minute, do
   not wait longer.
7. Start the member on the copy, with `--log-dir` or `CAVALRY_LOG_DIR`, also where a service
   manager starts it, and then its service. When the start is refused, read the refusal. As
   long as the member never ran on the copy, the old directory is the whole log: keep it,
   and make a new copy in another new directory. When you cannot tell, take it that the
   member ran. Once the member has run on the copy, start it only there. **Never start it on
   the old directory again,** also not once there is room: that one lacks what the member
   acknowledged since, and the cluster could lose a committed entry.
8. Wait until `cavalry doctor`, given the new directory with `--log-dir`, says `election
   closed` for the member, prints no `WARN cluster.vote_floor`, and shows its append
   position level with the leader's, or moving with it. Run `doctor` on the leader too, with
   the leader's `--log-dir`. When it prints `WARN recording-write-failed` there, the leader's own disk is full and the
   member cannot catch up: move the leader next. When neither comes within five minutes,
   leave the other members running, and read the entry above on what `doctor` prints.
9. Keep the old directory until then, and until the copy is known to be on the disk: the
   copy's last step says when that is. Then remove it, so that nobody starts a member on it
   and no command reads it. It is often the default one, on which a member starts again that
   is started without `--log-dir` and `CAVALRY_LOG_DIR`.
10. **Move the next member only once this one's copy is known to be on its disk.** When two
    members run on copies that are not, one loss of power on both hosts can leave too few
    members that may start again.

On 2027-01-01 two of three members on one Mac were moved, first the leader and then a
follower, with the copy, the look and the `sync` that this page has for macOS. Each log had
about 150 MiB. At the leader's move the cluster had no leader for 10.3 s. Step 8 held for
each member within 4 s of its start, and no answered message was missing. The follower was
moved at once, without the wait of step 10, which a real move needs. The copies stayed on
the same disk, so the run says nothing of the time that a copy to another disk takes. The
exceptions of step 2, a member with a full disk and a loss of power were not part of it. On
Linux the commands of the copy alone were typed that day, with a made-up log directory and
no member.

When there is no larger disk and nothing to remove, leave the member stopped until there
is room, and keep its directory. Nothing committed is lost, and the others go on while a
quorum of them runs. When the disks of a quorum are full, the cluster commits nothing until
there is room on enough of them.

### Copy a member's log directory

Only while the member is stopped, and as the user that the member runs as, who has to be
allowed to write there. A copy that lacks a part of the log, or that is not on the disk yet
when the host loses its power, can cost entries that the member acknowledged.

1. **Copy.** The new directory must not exist yet. On a disk that is mounted for it, give a
   new name below the mount point:

   ```text
   mkdir <new log directory> && cp -a <log directory>/. <new log directory>
   ```

   When `mkdir` says that the directory exists, nothing was copied: take another name. Any
   other error means that the copy is not whole: never start the member on it, and begin
   again with another name. You can remove the one that failed. Give its name in full, and
   see first that it is not the old directory.
2. **See that the log is there,** directly in the new directory and not one deeper:

   ```text
   ls <new log directory>/log-recordings <new log directory>/terms <new log directory>/catalog
   ```

   It has to print the three names and no error. Otherwise do not start the member: on a
   directory without its log it starts as one that has lost it.
3. **Sync.** `cp` ends before its bytes are on the disk. What shows that they are depends on
   the host:

   - **Linux 5.8 and later,** by `uname -r`. Run this, and go on when it has ended without an
     error:

     ```text
     sync -f <new log directory>
     ```

     The copy is on the disk then. By the manual page `sync(2)`, Linux waits for the writes,
     and "Since Linux 5.8, syncfs() will also report an error if one or more inodes failed to
     be written back since the last syncfs() call." **So when the command prints an error, do
     not run it again:** it reports the failure once, and a second run can end without an
     error. The copy is not whole. Look at the disk, and begin again with another name. `sync`
     without `-f` never reports a failure.
   - **Linux before 5.8.** Run the same command. It does not report a write that failed, so it
     does not prove that the copy is on the disk. Keep the old directory as on macOS.
   - **macOS.** Run `sync`. That does not prove it either: the manual page `sync(2)` says that
     the call may return before everything is written. Keep the old directory after the move
     until the host has been shut down or restarted in the ordinary way, by its menu or with
     `shutdown`. That writes out what is left, by the manual page `reboot(8)`.
4. **When the host loses its power or stops dead before the copy is known to be on the
   disk,** look first whether the member had been started on the copy. When it had not, the
   old directory is whole: make a new copy. When it had, start the member on neither of the
   two, and keep both: the copy can lack old entries, and the old directory lacks the new
   ones. Do as for a member that lost its log directory, in the entry on a directory with
   no `log-recordings` file, above.

### What cavalry record refuses

**Never cut a member's log: committed entries can be lost, or a member that loses its log
directory cannot come back.** `cavalry record` refuses a cut when it can see that the
recording is a member's. What it refuses, it does not send, and it says why:

- `--stop`, `--truncate`, `--purge` and `--delete` are refused for every recording of a
  member's log. To end the member's recording, stop the member.
- All four are refused for the newest snapshot of the member and of its service. An older
  one can go while the member runs, its service has started from a snapshot, and no start
  passed one over.
- The command reads the log directory that the driver says it records into, and needs no
  `--log-dir`. When you name another one, it refuses.
- While the member records no live log, every cut on that driver is refused, a recording of
  another program included, since nothing shows then which recordings are the member's. That
  is so in an election, while the member catches up, and once its recording stopped on a
  full disk. Wait until `cavalry doctor` says `election closed`. When that does not come
  within five minutes, read the entry above on what `doctor` prints for the member. When
  another program recorded stream 100 on this driver before the member did, stop that
  program, read [Before you stop a member](#before-you-stop-a-member), and start `cavalry
  run` again. When the disk is full, move the member as above.

**Two ways stay open, and nothing refuses them:**

- **A program that calls the client's functions itself,** such as
  `Cavalry::purge_recording`, cuts whatever it names. A job that removes old recordings by
  age or by size does this to a member's log. [Record a stream](record-a-stream.md) has the
  rule for such a program, in the step that cuts a recording.
- **Files removed by hand, or an older copy of the log directory put back.** The command
  has no part in it, and a start does not see every case of it.

A member that has lost its newest snapshot starts from an older one, or reads its log
from position 0. Where its log no longer reaches back that far, it cannot run. After whole
recordings were deleted, its start is refused. After a purge of a recording's first bytes
it starts and votes, but cannot read its log: `cavalry run` ends 10 s after the member
joined a leader's log or was elected. When that is so on two of three members, the state
that the cut part of the log had built can be lost, since the snapshots were the only
copies of it that those members had. It can be lost with one such member too, when
another's log directory is gone for good and the third is behind the cut. This is by the
code, and no run has tried it.

A member whose last recordings were deleted finds them missing at its next start, and
gives no vote until it has caught up with a leader ([ADR
0213](../decisions/0213-withhold-the-vote-of-a-member-whose-last-recordings-are-missing.md)).
In one run on three members, before the command refused it, the recording of a
follower's log was deleted, a third member was behind, and the leader was then lost.
Nobody was elected in 85 s without the old leader, and all 817 answered entries were
kept. **A start does not see a truncation or a purge.** The command refuses both where
it can see that the log is a member's, and the ways above stay open. By the code, a
start takes a log that a truncation shortened as it is, unless the log then ends below
the member's snapshot. It takes a log whose first bytes a purge removed for a whole one.
In both cases the member votes. Where the recording was only stopped, a follower records
no more of the log, and a leader commits nothing. Read [Before you stop a
member](#before-you-stop-a-member), stop that member and start it again on its log
directory, and it catches up. Neither a purge nor a truncation has been tried.

`WARN recording-write-failed` on a driver that hosts a member says to give the file
system room and to start `cavalry run` again on the same log directory. Never start it on
an empty directory in its place: the member then starts without its log and without a
vote.

## After a quorum has lost its log directories

Use this section when a quorum of the voters, two of three, has lost its log directories,
and the member that led was one of them, or you do not know which one led. What only the
lost directories held is gone from the cluster. Two kinds of old log directory can do harm
now: **one that is found again, and the one of a standby that kept its log.** The cluster can
write other entries at the positions that they hold, under the same term number, and no
member notices ([`spec/cluster.md`](../reference/cluster.md#roles-and-the-election), "A term
that is led again").

**Four rules hold in every case:**

- Delete no log directory. An old one can hold the only copy of a committed entry.
- Stop no voter that kept its log while a voter runs that was started on an empty directory.
  Such voters can elect a leader without it, and then write over what it holds. This rule
  ends when `cavalry doctor` prints no `WARN cluster.vote_floor` for any voter and one says
  `the leader`.
- Give no voter an empty directory a second time, unless a step under
  `WARN cluster.vote_floor`, above, says so.
- Promote no standby that kept its log, until it was started on an empty directory as step 3
  says.

**1. Was any voter started on a new, empty log directory since the loss?** Find out for each
voter that lost its directory, also whether a service manager started it. Where the
voters lost their directories at different times, count from the first of these losses.
Leave out a voter that had caught up on its new directory before the next voter lost its
own, so that `cavalry doctor` printed no `WARN cluster.vote_floor` for it any more: it
counts as one that kept its log. A voter for which `cavalry doctor` prints that line now
is a yes. That the line is missing says nothing. A driver that was started as a member
leaves the files `log-recordings`, `terms` and `catalog` in the directory it was given,
also where that is the empty place on which a disk was mounted before. When you do not
know, take it as yes, and go to step 2.

**If no voter was, and a lost directory is found again,** use it:

1. Take each of these voters out of a service manager's hands.
2. See that the directory is the one the member ran on last, and not a backup or an older
   copy, and that nobody cut its log. When you are not sure, do not use it.
3. Start each member whose directory is found on that directory, and each voter that kept its
   log on its own, but none whose log was cut at its end, or may have been ([When a recording
   of a member's log was deleted](#when-a-recording-of-a-members-log-was-deleted)). Do it
   before any voter starts on an empty directory.
4. When `cavalry doctor` shows that all of these run, go to step 2 for the voters whose
   directory stays lost. When every lost directory was found, you are done: leave out the
   other steps.

**2. Have every voter run.** If a voter was ever started on an empty directory since the loss,
start no member on a lost directory that is found again, now or later, but in the one state
below. In every other state 0.1.0 has no way to bring its entries back that was shown to be
safe. Copy the directory and keep it.

**The one state in which the found directory is used** is that all of these hold:

- It is the directory of the member that led last, and no member has led since that one
  stopped. It is not a backup or an older copy, and nobody cut its log.
- That member was not started on any other directory since.
- Every other voter runs, and `cavalry doctor` prints `WARN cluster.vote_floor` for each of
  them that was started on an empty directory.

Then those voters withhold their votes, and no leader can have been elected without the
directory. Start the member on it. The cluster elects, and you are done: leave out the other
steps. When you do not know one of the three, take it as not so, and go on here:

1. Start each voter that kept its log and does not run, on that log, but none whose log was
   cut at its end, or may have been.
2. When `cavalry doctor` shows that these run, start each voter that does not run and that
   lost its directory, on the directory it has now, or on a new, empty one if it has none. A
   voter with an empty log can wait for every other voter, so all of them have to run. A
   voter whose log was cut, or may have been, is not one of these: [When a recording of a
   member's log was deleted](#when-a-recording-of-a-members-log-was-deleted) has what to do
   with it.

**3. Give each standby that kept its log a new directory.** When `cavalry doctor` on one
voter says `the leader`, and `election closed` on every voter, take each such standby: stop
it, make sure that its process has ended, and start it on a new, empty log directory. Do it
for each of them, because nothing shows which of them differ from the leader. Keep the old
directory.

**How to see that it worked.** `cavalry doctor` on each member says `election closed`. One
voter says `the leader`, and every other member's `commit position` is the leader's, or
moves with it. The line of a standby says `a standby, which follows the log and has no
vote,`. No voter prints `WARN cluster.vote_floor`. A member that does not catch up on its
empty directory is in the entry on a directory with no `log-recordings` file, above. When
every voter runs and none leads after five minutes, `WARN cluster.vote_floor`, above, has the
steps.

**Two mistakes have no way back in 0.1.0:** a standby was promoted on its old log, or a
member was started on a found directory where step 2 forbids it. Stop nothing, and keep
every directory. A voter that was given an empty directory twice goes on with step 2.

**What was tried.** Clusters of three and of five voters, in memory, on 2027-01-02, each
with a standby that ran or was stopped meanwhile, 300 seeds a case. Done as this section
says, no seed lost an entry that was committed since or that a kept log held, and no log
differed at the end. Where no voter had been started on an empty directory, the found one
brought back what it held, each time. In the one state of step 2 it did so too, and no
member led before it was back. Where the last leader had run on an empty directory
meanwhile, another leader was elected in up to 285 of 300. The runs of that one state,
and runs in which a found directory costs committed entries, are in the test
`crates/cavalry-raft/tests/found_log_directory.rs`. Its first lines say how to run all
300 seeds. Three things lost committed entries in such runs: to stop a voter that kept
its log while voters ran that were started on empty directories, to promote a standby on
its old log, and to start a member on a found directory after a leader was elected
without it. The other rules are precautions, and no run here shows a loss from one of
them alone. Work item 909 is to bring steps that use a found directory in more cases.
None of this was made on running drivers.

## When a recording of a member's log was deleted

First end the job or the program that cuts the log, on every member's host, or it goes
on while you read. Do not stop a member for that. Keep every log directory of the
cluster, and find out what was done. When you know that none of the reasons under
[Before you stop a member](#before-you-stop-a-member), question 1, holds for any member,
and no log was purged, this section is not yours: go back to where you came from, and
take nothing from below. When only the front of a recording was purged, read the next two
paragraphs.
Otherwise the log was **cut at its end**, or has to be taken for one that was, and one of
the two cases after them is yours. When you cannot tell which, or when both were done on
one member, take the second. When they were done on different members, take "More than
one member", below.

**Only the front of a recording was purged,** by `cavalry record --purge` or
`Cavalry::purge_segments`. `Cavalry::purge_recording` is another command: it deletes the
whole recording, and one of the two cases is yours then. After a purge the position
where the log ends stays as it was. An election compares the last terms of two logs and
then their ends, and nothing else of them. So this member still votes, and helps to
elect no leader whose log is behind. Do not stop the member for it. You can stop another
member when every voter that runs on has a log that reaches the cut: one that is behind
it cannot catch up while this member leads, and the cluster then stands still until the
one you stopped runs again. That is by [the
rules](../reference/cluster.md#roles-and-the-election) and the code, and no run has
tried a purge. Tests start a member whose first recordings were deleted below its
snapshot, and none of them reached past the ones after it. It follows a leader, and in
one test it is elected: the member that was behind took from it the two committed
entries that it lacked, and no entry was lost.

It costs four things:

- What is gone is on one member fewer. Where no snapshot covers it and a third member is
  behind, the loss of one more member can take the last copy of an entry.
- No member can copy the part that is gone from this one. A member on a new, empty log
  directory needs a leader whose log begins at position 0, and a follower whose log ends
  below the cut needs another leader too. So never start a member on a new, empty log
  directory then, unless a member whose log begins at position 0 leads.
- A service beside this member that has to read from below the cut, as one without a
  snapshot does, is refused its replay. When this member leads, no client is answered
  then.
- Where the cut went past the member's newest snapshot, the member cannot run on after
  its next start. It starts, its reads of the log are refused with error code 23, and
  after 10 s `cavalry run` ends with `the cluster member stopped, so the driver stops`.
  A service manager starts it again, and the same follows. Until each end it votes, and
  it can be elected and
  serve no client. When whole recordings are gone as well, the start itself is refused,
  with `listed-recording` for the one that is missing, or with `log-forgotten`. In each
  of the three do as for `member refused (log-forgotten)`, above.

**The last recordings of the log were deleted.** Until the member is started again, it
votes and can be elected as if it still had them. `cavalry run` mostly ends by itself
about 10 s after the deletion, or 10 s after the member was elected, with `the cluster
member stopped, so the driver stops` and `its slot is deleted`. Then the member is
stopped already. First write down the `cluster.append_position` of every member that
runs: after a start, nothing shows what was lost. Then start the member again, before
you stop any other. But when it is the leader, or was when it stopped, and every other
voter runs, do not stop it and do not start it yet: take the case below that fits, and
do its steps in their order. The member finds its recordings missing at that start.
`cavalry doctor` then prints `WARN cluster.vote_floor` for it, and the member gives no
vote until it has caught up.

If that start is refused with `listed-recording` after the last recordings were deleted,
the member has recorded more of the log since the deletion: it was elected, or it joined
a leader's log again. Keep its log directory. While another member leads, or once every
other voter runs on the log directory it kept and no recording of its log was cut, start
it on a new, empty one. Until then leave it stopped, unless a step below says to start
it at once, and go on with the steps below.

- **A follower, and a leader runs.** Stop the member, and start it again on the log
  directory it has. Wait until the line has gone. When it cannot catch up, the entry on
  `WARN cluster.vote_floor`, above, says what to do.
- **The leader.** Mostly it has stopped by itself. In a run of three members its process
  ended 10 s after the deletion, and the other two elected a leader 10 s later. While it
  runs it can look well: if its recordings were deleted while it led, it commits nothing
  more, and its own append position stands still. If they were deleted before it was
  elected, it can commit with one other voter, while a voter that is behind never
  catches up. Whether it runs or has stopped, check first that every other voter runs on
  the log directory it kept, that no recording of its log was cut, and that it does not
  print `WARN cluster.vote_floor`. Then those voters hold every committed entry between
  them, and the rules of the election choose one that has them all. If a voter does not
  run, and its log was not cut at its end and cannot have been, start it first, on the
  log
  directory it kept, and check again. If the check fails, go to the case below that
  fits. If it holds and the leader still runs, stop the leader. Then wait until `cavalry
  doctor` on another member says `the leader` and `election closed`, and start the one
  you stopped again on the log directory it has. If none leads within a minute, do not
  wait longer, and start it. Until every other member has caught up, do not stop the new
  leader: it can hold the only whole copy.
- **More than one member, and every voter can run.** If the second case is that of a
  member, look at the leader first. When the leader's own recordings are
  whole, see to that follower before the others, by the second case, below. When they
  are not, stop nothing and start nothing, and keep every log directory: a cut log can
  be the best copy left, and this page has no step for that. Start the followers among
  them again first, one at a time, each on the log directory it has. If the leader's own
  recordings are whole, wait after each start until the line has gone, and leave the
  leader running: nothing more is to do. Wait like that only while the leader leads. If
  it does not, because the followers among them have stopped by themselves, do not wait
  for the line: start each of them, one after another. If the leader's recordings were
  deleted too, before it was elected or after, no follower can catch up from it. Do not
  wait for the line then, go on once the member runs, and start the leader again last.
  If a start is refused with `listed-recording`, start that member on a new, empty log
  directory at once, since nobody is elected before every voter runs. Then one whose
  recordings were not deleted is elected, and the others catch up with it. **If its
  position was below another's in what you wrote down, committed entries can be gone
  with the recordings, and no step brings them back.** Where a position is missing,
  because that member had stopped, you cannot tell. If nobody is elected within five
  minutes, the voters with whole logs can be behind what the others have left. Under
  `WARN cluster.vote_floor`, above, the entry on recordings that were deleted from the
  logs of some voters has the step, and what it gives up.
- **The leader is lost too.** First start the member whose recordings were deleted
  again, on the log directory it has. If it goes on as it is, it can be elected, and the
  other members cannot copy from it what was deleted. Then start the lost leader again
  on the log directory it had. If the start of the first one was refused, start that one
  now, on a new, empty log directory: with every voter running, the election closed
  within 9 s in every case tried in memory, with three voters and with five. While a
  voter stays stopped, it can take minutes, and nothing bounds it: in a run of three
  members it took 120 s. Until the lost leader runs, it can be that nobody is elected,
  and rightly: that leader can be the only member with the last committed entries. When
  its host, or its log directory, is gone for good, or when recordings were deleted from
  every voter's log, the entry on `WARN cluster.vote_floor` has the step, and what it
  gives up.

**A recording was truncated, files were removed by hand, a first recording was deleted,
or an older copy of the directory was put back.** The member does not see this at its
start, and votes. A first recording counts because it can have reached past the ones
after it, and nothing shows that afterwards. Work item 856 is to have the member see it.
Do not start the member on that directory. What to do depends on the other members. The
cases that were run say so, each in memory after a cut that the member did not see. No
run has tried the others after a truncation.

**The cases below count three voters:** "the other two" and "both others" are the two
others of three. **With five voters** take from them only the two that begin "The member
was started again", and this one. Where the first of them says "as for a follower", it
means this paragraph for you. When one member alone was cut, no other leader was
elected since, the four others run and none of them prints `WARN cluster.vote_floor`,
stop the cut one, also when it leads, and keep its directory. Where a service manager
starts it, take it out of its hands. The four others hold every committed entry between
them, and elect a leader that has them all, or follow the one they have. Once one leads
and commits, start the member that you stopped on a new, empty log directory. That was
run in memory, with the cut one stopped before its log was cut and never started on it.
In every other state with five voters 0.1.0 has no step: stop nothing,
start nothing, and keep every log directory.

**When one member alone was cut, every other voter has its log, no other leader was
elected since, and a step below needs what you do not have or do not know, such as a
leader whose log begins at position 0:** stop that member, keep its log directory, and
leave it stopped. Where a service manager starts it, take it out of its hands first, or
a restart of the host starts it again. While it is stopped it helps to elect nobody, and
the other voters hold every committed entry between them. So you can then stop another
member too, for an upgrade or a move. A cluster of three stands still until that other
member, the one with the whole log, runs again. **Do not start the cut one meanwhile, or
a committed entry can be lost.** Without it nothing committed is lost. That is by the
rules of the election, and no run has tried it. When the cut member leads, first see
that no other voter prints `WARN cluster.vote_floor`, as below.

- **One follower, and both others run and one leads.** Stop the member, and start it
  on a new, empty log directory, as `member refused` for a directory with no
  `log-recordings` file says, above, with the case in which it cannot catch up. Keep
  the others running until it has caught up. If the other follower is stopped, start
  that one first, on the log directory it kept.
- **The leader, and both others run.** If its newest recording was cut, it commits
  nothing more, and its own append position stands still. First see that neither of the
  others prints `WARN cluster.vote_floor`: one that does gives no vote, and nobody is
  elected while the leader is stopped. Wait until the line has gone. When it does not
  go, leave the leader running: this version has no step for that. Without such a line,
  stop the leader, wait until another
  member leads and commits, and then start it on a new, empty log directory.
- **The member was started again on the old directory or on an older copy already, and
  the same leader has led all the time.** It has the log again when all of these hold: a
  program or a command truncated or deleted recordings, or an older copy was put back,
  and no file was removed, by hand or by a job; nothing was cut since the member's last
  start; and `doctor` shows its append position level with the leader's commit position.
  Then leave it, and take it for one that was not cut at its end. Where files were
  removed, the position still counts what is gone. When one of these does not hold, or
  you cannot tell, do as for a follower. That is by the rules, and no run has tried it.
- **The member was started again already, and another member was elected since.**
  Committed entries may be lost, also when every member is level. Nothing shows it
  reliably: a `cluster.committed_bytes_given_up` above 0 says that entries are gone, and
  0 does not say that none are. The log directory of the member that led before can hold
  the only copy. **Copy it before that member starts,** since its log is then cut back
  to the new leader's. In memory, in every case tried, the stopped leader's log held the
  last committed entry, the two others did not, and once the leader had been started the
  entry was on no member. If it has started already, keep what there is. 0.1.0 has no
  step that puts the entries back.
- **One member alone was cut and it runs, no member leads, and every other voter runs.**
  When more than one was cut, stop nothing, and take "It was done on more than one
  member", below. When none was, this section is not yours: take `WARN
  cluster-no-leader`, above. Otherwise look at each of the other two members with
  `cavalry doctor` and that member's `--log-dir`, and see whether it prints `WARN
  cluster.vote_floor`. Then take the one step for what you saw:
  - **Neither of the other two prints it.** Stop the member whose log was cut, and keep
    its directory. The other two elect a leader. While a voter is stopped that can take
    minutes, and nothing bounds it. When they have elected no leader after five minutes,
    0.1.0 has no other step: leave the cut one stopped and the other two running, start
    no new cluster, and keep every log directory. Once one leads, go on as for a
    follower. That is by the rules of the election, and no run has tried it.
  - **One of the other two prints it, or both do.** Stop nothing, and wait five minutes.
    With every voter running, a leader can still be elected. Where the cut member prints
    no line, and one of the other two prints none, has its whole log and a
    `cluster.append_position` above 0, that is what to expect: these two both vote, and in
    memory one of them led within a second of their start in every case tried.
    **Committed entries can be gone then, and nothing shows it reliably:** the members are
    level, and the cluster goes on. A `cluster.committed_bytes_given_up` above 0 says that
    entries are gone, and 0 does not say that none are. In memory the last committed entry
    was on none of the three in every case where the whole one had been behind. Then the
    case for that leader is yours. A member whose log was cut, or may have been, is not
    started again on that log once it is stopped. When no leader
    is elected within those five minutes, keep every log directory. **First check that
    each member's host reaches the `consensus` endpoint of both others,** as `WARN
    cluster-no-leader`, above, says. Where one does not, mend that, take none of the
    steps below, and wait five minutes again: the steps give up entries that an election
    can still keep. When every host reaches both others and still no leader is elected,
    take the first of these that fits:
    - The cut member prints the line too, and a member without it has its whole log: take
      the entry on recordings that were deleted from the logs of some voters, under `WARN
      cluster.vote_floor`, above. It was run in memory, with two voters that printed the
      line and a third that had its whole log.
    - The cut member prints no line, and one of the other two prints none, has its whole
      log and a `cluster.append_position` above 0. These two elect as soon as they reach
      each other, so look at the paths between their two hosts once more. When nobody is
      elected all the same, stop the cut one, take it out of its service manager's hands,
      and do as in the next case when one of them prints it.
    - Otherwise 0.1.0 has no step for this. Start nothing and stop nothing. Do not start a
      new cluster as a way out: that gives up everything that this one committed.
- **One member alone was cut and it is stopped, no member leads, and every other voter
  runs.** Leave it stopped, and keep its directory. Where a service manager starts it,
  take it out of its hands. Look at each of the other two as in the case before this one:
  - **Neither of them prints `WARN cluster.vote_floor`.** They elect a leader without the
    cut one, as in that case, and what it says of them holds here.
  - **One of them prints it, and the other one has its whole log and a
    `cluster.append_position` above 0.** Whole means here that nothing of it was
    truncated, purged or deleted, no file was removed by hand, and no older copy was put
    back. The one with the line gives no vote until every voter runs, so the two elect
    nobody. Take the entry on a voter whose host, or log directory, is gone for good,
    under `WARN cluster.vote_floor`, above, and read this first. **Take the cut member
    for the lost voter. Its directory counts as gone for good, though you still have it:
    keep it, and never start it. What that entry says of a directory that can come back
    is not for you.** A committed entry can be lost otherwise. The entry's steps start
    the cut member on a new log directory, and say what they give up: what only the kept
    directory still holds is given up with it. Once the member runs on the new directory,
    its log is no longer a cut one, and step 2 is for you too. Afterwards
    `cluster.committed_bytes_given_up`, above, can show that committed entries are gone,
    and a count of 0 does not show that none are. The steps were run in memory after a
    cut that the member did not see, with the cut member stopped before it had run, or
    up to 0.4 s later. Where the member that prints the line held no more of the log
    than the whole one, step 1 was enough, and otherwise step 2 was needed. The whole
    one led then, every entry that it held was on all three, and they committed what
    came next. None of it was on real members.
  - **In every other case,** as when both of them print it, 0.1.0 has no step. Start
    nothing, stop nothing, and keep every log directory. Never start the cut member on
    its directory again: a committed entry can be lost that way. Do not start a new
    cluster as a way out: that gives up everything that this one committed.
- **One member alone was cut, no member leads, and another voter is stopped.** Do not
  start that other voter yet: with the cut one running, the two can elect a leader that
  lacks a committed entry. First see that its host and its log directory are there. If
  they are gone for good, the next case is yours, and stop nothing. If they are there,
  copy that directory, since it can hold the only copy of a committed entry. If the cut
  one runs, stop it, keep its directory, and take it out of the hands of a service
  manager that starts it. Then start the other voter on the log directory it has, and
  take the case before this one. If its start is refused, 0.1.0 has no step: leave the
  cut one stopped, and keep every log directory. That is by the rules of the election,
  and no run has tried it.
- **Another voter is gone for good.** Stop nothing. 0.1.0 has no step for this: a member
  on an empty directory takes no leader before it has heard every other voter. Two ways
  are left. The cluster runs on as it is, and then no member may fail. Or you start a
  new cluster, every member on a new log directory, which gives up everything that this
  one committed. Stop the old cluster's clients first, as "Prerequisites" says. Keep the
  old directories in both.
- **It was done on more than one member.** First take each of them by itself through the
  case "The member was started again on the old directory", above, and count only those
  that it does not clear. When one is left, its case is yours. When more are left, stop
  nothing. 0.1.0 has no step for this: a member on an empty directory would follow a log
  that can lack committed entries. The two ways of the case before this one are left. A
  job that ran on every host mostly ends here, since it cut while the members ran, and
  ending the job does not lead out of it. Do not start the members again to have them
  cleared: one whose log no longer reaches back to its snapshot is refused, and then no
  member may have a log from position 0 for it to copy. A later version is to have the
  step: work item 856.
- **The leader is lost too.** If the member whose recording was cut runs, stop it. Do
  not start it, neither on its directory nor on an empty one. The lost leader's
  directory can be the only one that holds the last committed entries. Copy it before
  anything starts on it. Then start that leader again on the directory it had, beside
  the third member. By the rules of the election nothing committed is lost that way.
  Without the lost leader's directory 0.1.0 has no step.
