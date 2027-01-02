# Promote a standby to a voter

A how-to page: one task, change which members of a running cluster have a vote. You
give a standby a vote, or you make a voter a standby, by a change of the members
string, and you start the members again with it one at a time. A standby is a member
that follows the log and has no vote ([glossary](../glossary.md)). What a standby
does and the rules of the change are
[`spec/cluster.md`](../reference/cluster.md), "Standbys" and "Changing a standby's
mark"; why they are these rules is
[ADR 0134](../decisions/0134-mark-a-standby-in-the-members-string-and-change-one-mark-at-a-time.md).

The page runs four members on one host: voters 0, 1 and 2, and member 3, a standby.
It promotes member 3. Then it shows the two changes that replace a lost voter.

## Prerequisites

- A cluster that runs, started as [Run a cluster of three members](run-a-cluster.md)
  starts one, with a fourth member whose entry in the members string ends in
  `,standby`:

  ```sh
  export CAVALRY_CLUSTER_MEMBERS='0,127.0.0.1:9000,127.0.0.1:9001,127.0.0.1:9002,127.0.0.1:9003,127.0.0.1:9004|1,127.0.0.1:9010,127.0.0.1:9011,127.0.0.1:9012,127.0.0.1:9013,127.0.0.1:9014|2,127.0.0.1:9020,127.0.0.1:9021,127.0.0.1:9022,127.0.0.1:9023,127.0.0.1:9024|3,127.0.0.1:9030,127.0.0.1:9031,127.0.0.1:9032,127.0.0.1:9033,127.0.0.1:9034,standby'
  CAVALRY_CLUSTER_MEMBER_ID=3 target/release/cavalry run --dir /tmp/cavalry-member-3 --log-dir /tmp/cavalry-member-3-log
  ```

  The three voters elect a leader as three members do. The standby follows it.
- The standby on a host and a link as fast as a voter's. Members that run with
  the same string wait for a standby in no election, and the commit position
  waits for none. The leader's log does: the
  leader sends its log to every member, the standby among them, no faster than
  the slowest of them takes it. A standby that runs slowly, on a loaded host or
  over a slow link, holds the leader's log back as a slow follower does. When the
  log's window is full the leader appends no new entry and reads no more from
  its clients, whose offers are then back-pressured, until the standby has taken
  more. A standby that stops answering holds the log for up to 5 s, and the leader
  then sends without it
  ([ADR 0134](../decisions/0134-mark-a-standby-in-the-members-string-and-change-one-mark-at-a-time.md),
  Consequences). `cavalry doctor` on the leader's host reports a member it
  dropped at the 5 s as `WARN udp-flow-control-receiver-timed-out`. It has no
  finding for a member that runs slowly. The leader's driver counts each time a
  publication's sender limit is reached in `sender.flow_control_limited`, which
  `doctor` does not print: read it from the `counters` file in the driver's
  directory ([the counters file](../reference/counters-file.md);
  [counters](../reference/counters.md) says what each counter means).
- Every member on a version of Cavalry that knows the mark. A member of a version
  before it refuses the string, `members-grammar`, and does not start. A client
  reads the string too, and a client of a version before the mark refuses a
  string that has it. Move the clients to this version first, or give such a
  client the string without the marks: it names the same members and endpoints,
  and a client asks a standby as it asks any member.
- `cavalry doctor` on every member that runs prints one `note cluster-member` line,
  with `election closed`, and no `WARN` or `FAIL` line whose check begins `cluster-`.
  Every line names the same voters: `its members string gives a vote to members
  0, 1 and 2`.
  The standby's line says `a standby, which follows the log and has no vote,` and the
  same `commit position` as the leader's line: it has caught up.
- One place that holds the members string for every host, such as the file your
  deployment sets `CAVALRY_CLUSTER_MEMBERS` from. Keep the older string at hand until
  this page is done: [a voter that loses its log directory during the
  change](#if-a-voter-loses-its-log-directory-during-the-change) can need it. After this
  page, no member may start with the older string again.
- No voter's log was cut at its end, as far as you know, and you have no reason to
  suspect it.
  `doctor` does not show such a log, and the stop of another voter can then lose a
  committed entry. [Before you stop a member](run-a-cluster.md#before-you-stop-a-member)
  names the reasons, and what to do first.
- No quorum of the voters lost its log directories while this standby kept its log. If one
  did, the standby can hold other entries than the leader, and no counter says so. Promoted,
  it can have the cluster lose committed entries. Start it on a new, empty log directory
  first, as [After a quorum has lost its log
  directories](run-a-cluster.md#after-a-quorum-has-lost-its-log-directories) says.

## Steps

1. Write the new string. It is the string the cluster runs with, with one member's
   mark changed and nothing else. To promote member 3, take `,standby` off its entry:

   ```sh
   export CAVALRY_CLUSTER_MEMBERS='0,127.0.0.1:9000,127.0.0.1:9001,127.0.0.1:9002,127.0.0.1:9003,127.0.0.1:9004|1,127.0.0.1:9010,127.0.0.1:9011,127.0.0.1:9012,127.0.0.1:9013,127.0.0.1:9014|2,127.0.0.1:9020,127.0.0.1:9021,127.0.0.1:9022,127.0.0.1:9023,127.0.0.1:9024|3,127.0.0.1:9030,127.0.0.1:9031,127.0.0.1:9032,127.0.0.1:9033,127.0.0.1:9034'
   ```

   Change one mark and no more. Do not add a member, remove one, or change an id or
   an endpoint: a cluster keeps its members for as long as it keeps its log.

   Put the new string in the one place of the Prerequisites now, before step 4.
   From here on, whatever starts a member, you or a service manager after a crash
   or a reboot, must start it with the new string and never with the older one. There is
   one exception: [a voter that loses its log directory during the
   change](#if-a-voter-loses-its-log-directory-during-the-change).
   A member that is started early that way has had its turn: of step 4, or of
   step 5 when it is the leader of step 3.

2. Check the string, and see which members run with the older one:

   ```sh
   CAVALRY_CLUSTER_MEMBER_ID=0 target/release/cavalry doctor --dir /tmp/cavalry-member-0 --log-dir /tmp/cavalry-member-0-log
   ```

   You will see no line that begins `FAIL cluster-members`, and one that begins `WARN
   cluster-voters`: `member 0 runs with a members string that gives a vote to members
   0, 1 and 2, and CAVALRY_CLUSTER_MEMBERS on this host gives one to members 0, 1, 2
   and 3`. That line is this page's progress. A member has it until it is started
   with the new string.

3. Find the leader. Run the command of step 2 for each member, with its own id and
   directories. One `note cluster-member` line says `the leader`. Write down that
   member's id and its term, the number after `in term`.

4. Start each member other than the leader you wrote down in step 3 again with the
   new string, one at a time, the standby first. Stop it with Ctrl-C or SIGTERM,
   wait for `cavalry run: closed`, and start it with the same id and the same two
   directories, from a
   shell in which `CAVALRY_CLUSTER_MEMBERS` is the new string of step 1. The
   terminal a member ran in still holds the older one. Where a service manager
   starts the member, have it start the member again once the place it reads
   holds the new string:

   ```sh
   CAVALRY_CLUSTER_MEMBER_ID=3 target/release/cavalry run --dir /tmp/cavalry-member-3 --log-dir /tmp/cavalry-member-3-log
   ```

   It prints `cavalry run: cluster member 3 started`. Within a second, `doctor` on it
   says `election closed` and `it follows member`, with the leader's id, and prints no
   `WARN cluster-voters`, and its `note cluster-member` line names the new
   voters, `its members string gives a vote to members 0, 1, 2 and 3`. Then do the
   same for the next member. Do not stop two members at once. While one voter is
   stopped, the leader keeps its quorum when the voters that still run, the leader
   among them, are a quorum of the string the leader runs with, such as 2 of 3
   voters or 3 of 4. When they are fewer, as with a string of two voters, or of
   three with one of them lost, the leader has no quorum until that voter runs
   again: start it again at once ("Replace a lost voter with a standby").

5. Start the leader again with the new string, last. It is the one member that still
   prints `WARN cluster-voters` when `doctor` is run as in step 2, with the new
   string: the leader of step 3, whether it still leads or the lead moved to another
   member during step 4. When no member prints `WARN cluster-voters`, a service
   manager has started it already: go to step 6.

   Stop it, and start it again at once, so that it runs again within about 5 s. A leader
   that is back about 10 s after it stopped can leave the cluster without a leader for a
   minute or longer ([Known limits of a
   cluster](../explanation/where-cavalry-is-and-what-is-left.md#known-limits-of-a-cluster)).
   If you cannot start it at once, count the other voters of the new string that run,
   and no standby. Where they are a quorum of the new string without it, wait until
   `doctor` on one of them says `the leader` and `election closed`, and then start it.
   Do not count a member for which `doctor` prints `WARN cluster.vote_floor`. Where they
   are no quorum, do not wait: start it. When it still led, the other members hear
   nothing from it for 10 s, the leader heartbeat timeout, and the members elect a
   leader: about 11 s after you stopped it, `doctor` on one member says `the leader`,
   with a term above the one you wrote down in step 3. Where the others are not a quorum
   without it, no member leads until it runs again.

6. Wait until the change is complete, and make no other change before it is. It is
   complete when `doctor` on every member that runs says `election closed`, exactly
   one says `the leader`, every other says `it follows member` with that leader's
   id, every `note cluster-member` line names the same voters, the new string's,
   and none prints `WARN cluster-voters`. And the voters among the members that say
   so are a quorum of the new string's voters: 3 of the 4 here. Count the voters,
   not the members. A member that is stopped is not one of them, whatever string
   it had. Stopped means that its process has ended and you saw it end: a member
   on a host that does not answer may still run, with the older string, and the
   change is not complete while it does ("Replace a lost voter with a standby"
   says how to make sure). A standby that runs is not one of them either: the new
   string gives it no vote, so it is no part of a quorum. If fewer than a quorum
   of voters run, start the others with the new string and wait for them, since
   the stopped ones may have elected a leader among themselves that the running
   ones never heard of. Check every member, on its own host: one
   member that says `the leader` is not enough, since a leader that cannot reach
   the others says so for up to 10 s, and longer when its process was stopped. And
   `WARN cluster-voters` alone is not enough: it compares a member with the string
   on its own host, so a member that was started with the older string on a host
   that still holds it prints none. Its line names the older voters, and that is
   how you find it. The member you promoted now says `a follower` or `the leader`,
   and no longer `a standby`.

## Replace a lost voter with a standby

A voter whose host is gone for good still has its vote. A cluster of three voters
that has lost one needs both of the others for every commit and every election. To
give the standby that vote, make two changes, each by steps 1 to 6, the first complete
before the second begins. The log of each voter that is left has to be whole: when one
of them was cut, or you have a reason to suspect it, begin neither change, and read
[Before you stop a member](run-a-cluster.md#before-you-stop-a-member) first.

Before the first change, make sure that the lost member does not run and cannot
run again with the string it has. A host that does not answer is not proof. A
member whose host is parted from the others, or whose host is paused, still runs,
and it looks the same from the other hosts.

- If its host answers, stop the member there and wait for `cavalry run: closed`.
  Then keep whatever starts it on that host, a service manager or a script, from
  starting it again until the host holds the cluster's newest string.
- If its host does not answer, make sure that the member cannot come back
  running: power the host off or terminate its instance, by a means that does not
  need the host to answer. A host that is powered on again starts the member
  with the string it had: before that host runs again, give it the cluster's
  newest string or disable what starts the member there.
- If you can do neither, the voter is not lost, and the change waits. Do not
  begin it.

Without this the two changes can lose a committed entry. The two changes count
that member out, and nothing starts it again, so nothing gives it a newer string:
it runs with a string two marks from the one the second change ends with. When
it reaches the others again it follows their leader. At a later election it counts
the voters of its own string, one voter of the new string votes for it, and the
two are a quorum of the older string with no member in common with a quorum of
the new one. The leader they elect can lack an entry that the others committed
(`spec/cluster.md`, "Changing a standby's mark", rules 1 and 2). No counter
counts it.

The lost member must not run in another case too. If you start the lost voter's
member id on another host instead of these changes, as [Run a cluster of three
members](run-a-cluster.md#prerequisites) allows for a member whose host is gone, its
old host must not run it again, then or later, on the log directory it has there. One member id runs on one host and one log directory at a
time, and two runs of it, at once or one after the other, can lose a committed entry
([`spec/cluster.md`, "A member's start"](../reference/cluster.md#roles-and-the-election);
[ADR 0173](../decisions/0173-state-that-a-member-id-runs-on-one-host-and-one-log-directory-at-a-time.md)).

Then the two changes:

1. Make the lost voter a standby: add `,standby` to its entry. The cluster then has two
   voters, and needs both, as it does now: the change is complete when both run and
   follow one leader, 2 of 2. The lost member does not run, as you made sure, so steps 4
   and 5 start the three that do. While the one voter that follows is stopped in step 4,
   the leader has no quorum: start that voter again at once. If more than 10 s pass, the
   leader stops leading, and the two voters elect a leader when both run again. Nothing
   committed is lost. In step 5 the same holds for the leader you stop: no member leads
   until it runs again.
2. Promote the standby: take `,standby` off its entry. The cluster then has three
   voters and needs two, so the change is complete when at least 2 of the 3 run and
   follow one leader. The string before this change has two voters, so here too the
   leader has no quorum while the voter that follows is stopped in step 4: start that
   voter again at once.

Do not make both changes in one string. Two strings that differ by two marks can
each elect a leader with no voter in common, and the second leader then lacks what
the first committed. `spec/cluster.md`, "Changing a standby's mark", has the
example, and a test of `cavalry-raft` runs it.

## If a voter loses its log directory during the change

A voter can lose its log directory before the change is complete, on a disk that fails for
example. Do these steps before any other step of this page. Do not stop the leader
meanwhile, and make no second change.

1. Choose the string for that voter. It decides whose log the voter waits for:
   - **The older string,** when the change makes another voter a standby and that other
     voter still runs, or can run again. The older string is the one from before the
     change.
   - **The new string, in every other case:** when the change promotes a standby, when the
     voter that becomes a standby is gone for good ("Replace a lost voter with a standby",
     the first change), and when the voter that lost its directory is itself the one that
     becomes a standby.
2. Set `CAVALRY_CLUSTER_MEMBERS` to that string on this voter's host, and on no other, so
   that a service manager starts it with the same one. Start the voter on a new, empty log
   directory. If it was started already with the other string, by a service manager for
   example, stop it, and start it again with this one on the log directory it has now.
3. Wait until `cavalry doctor` on it says `election closed` and `it follows member`, and
   prints no `WARN cluster.vote_floor`. While it runs with the older string and its host is
   given the new one, `doctor` prints `WARN cluster-voters` for it, with what to wait for
   before you start it with the new one.
4. If you chose the older string, set the variable on this host to the new one now, and
   start the voter again with it, on the same log directory. Then go on with the steps
   above.

If you chose the older string, and the voter that becomes a standby then turns out to be gone
for good, the cluster can stay without a leader while the emptied voter waits for it. Start
the emptied voter again with the new string, on the same log directory. Make sure first that
the lost voter cannot run again ("Replace a lost voter with a standby"). With three voters, this gives up
what only those two of them held.

If the leader stops in this time, start it again at once, and with the older string if it is
the voter that becomes a standby. If every member runs and none says `the leader` for more
than two minutes, the voter that becomes a standby can be the only one that still holds what
was committed, and with the new string it cannot lead. Start it again with the older string
as well, on the log directory it has. Once a member says `the leader`, go on with step 3, and
then start each member with the new string, the leader last.

Why the string matters: a voter with an empty log cannot know what it held. It waits for
every voter that its own string names, and then elects only a leader whose log is as long as
each of theirs. With the wrong string it does not ask the one member that still holds a
committed entry, and the entry is lost; or it waits for a member that never comes. Runs of
three and five members in memory show both
([ADR 0229](../decisions/0229-have-a-voter-with-an-empty-log-wait-for-every-other-voter.md)).
It was not made on running drivers.

## How to verify it worked

- `cavalry doctor` on every member, with the new string set, prints one `note
  cluster-member` line with `election closed`, and no `WARN cluster-voters`.
- Every member's line names the same voters, those of the new string.
- The voters among the members that run are a quorum of the new string's voters,
  3 of 4 here. Count only the members the new string gives a vote to: a standby
  that runs is not one of them. Fewer voters do not make the change complete,
  however the members agree.
- Exactly one member says `the leader`. Its term is above the term the cluster had
  before the change.
- Every member reports the same `commit position` once its recorder has synced.
- The promoted member votes. You need not try it. To see it all the same, and where the
  last prerequisite holds, stop the leader: about 11 s later one of the
  members that still run says `the leader`, in a higher term. Of four voters, three must
  run for that, so the promoted member's vote is one of them. Then start the member you
  stopped again, with the new string.

## When it does not work

If a voter lost its log directory during the change, do first what "If a voter loses its log
directory during the change" above says. Until that is done, two members can have to run with
strings that differ, and what the lines below say of the cluster's string does not hold for
them.

- `WARN cluster-voters`: this member runs with another string than the one in
  `CAVALRY_CLUSTER_MEMBERS` on its host. During steps 4 and 5 that is a member you
  have not started again yet. After step 6 it is a member that was started with an
  older string, or a host whose variable is not the cluster's string: correct the
  variable, and start the member again.
- `WARN cluster-leader-standby`: this member lost its log directory during the change, and
  was started with the string that does not give its leader a vote. Do not stop that
  leader. Start this member again with the other string, as "If a voter loses its log
  directory during the change" above says, before any other step.
- A `note cluster-member` line that names other voters than the other members'
  lines, with no `WARN cluster-voters`: that member's host holds an older string,
  and the member was started with it. Set the variable on that host to the
  cluster's string and start the member again. Make no other change before that:
  a second change would put this member two marks from the others.
- `WARN cluster.standby_vote_requests`: a candidate asked this member for a vote,
  and this member is a standby by its own string, so two members ran with strings
  that differ. Two changes of this page do not cause it. The promotion in "Steps"
  starts the standby with the new string first. The voter that "Replace a lost voter
  with a standby" makes a standby does not run. The count rises when a voter that
  runs is made a standby and an election falls before every member has the new
  string. A candidate that had heard this member in that election waited 1 s, the
  election timeout, for the vote. It is a count, and it stays until this member starts
  again. If you made no such change since this member started, read the voters in
  every member's `note cluster-member` line and start the member whose line
  differs with the cluster's string.
- `FAIL cluster-members`, with `members-voters`: every member of the string is
  marked `standby`, so no member can lead. Take `,standby` off the members that
  vote.
- `WARN cluster-no-leader` on every member after step 5, for longer than a minute:
  fewer than a quorum of the new string's voters run or reach each other. The line
  names the quorum, such as `3 of 4`. A cluster of four voters needs three. Start the
  members that are stopped, with the new string. When every voter runs and reaches the
  others, and the leader you started again in step 5 was back about 10 s after it
  stopped, the reason is another one:
  "A cluster can go without a leader after its leader restarts" in
  [Run a cluster of three members](run-a-cluster.md#when-it-does-not-work) has the step.
- A member that was away during the change starts with the string it had. Give it
  the new string before you start it. On the log directory it kept, it then
  follows the leader and replicates what it missed. Do not start a voter alone
  on a new log directory:
  [Run a cluster of three members](run-a-cluster.md#when-it-does-not-work) says
  why.
- A member that you counted as stopped or lost runs again and you did not start
  it, as when a paused host resumes or a parted host reaches the others again.
  Its `note cluster-member` line names older voters than the other members'
  lines. Stop it at once and wait for `cavalry run: closed`. Set
  `CAVALRY_CLUSTER_MEMBERS` on its host to the cluster's newest string, and start
  it. Make no other change before that. While it runs with the older string, an
  election can give it the lead by that string's voters, and its log can lack an
  entry the others committed.
- Anything else a member or `doctor` prints:
  [Run a cluster of three members](run-a-cluster.md#when-it-does-not-work).
