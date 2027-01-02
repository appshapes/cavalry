# Where is Cavalry, and what is left before the beta?

This page answers one question: where is Cavalry now, measured from where it started,
and what work is left before a team can run its own work on it. It was read again
for work item 360 on 2026-11-21, against `master` at commit 20741de3. Every state on
this page is the state at that commit, but for a state that a feature changed when it
landed, which gives the date. The line itself is decided in
[ADR 0138](../decisions/0138-draw-the-finish-line-at-a-beta-and-build-it-sixth.md);
this page is the reading of the repository behind that decision, and the order of the
work that reaches the line. On 2026-12-13 [ADR 0187](../decisions/0187-redraw-the-betas-finish-line-at-what-the-first-release-must-have.md) redrew that line by the owner's
rulings of that day: the cluster's high availability beyond the failover on `master`,
part of what a user reaches for first, and the soak of a release candidate follow the
beta. Where this page names a feature or a condition, the state it gives for 0.1.0 is
ADR 0187's. The page was first written on 2026-11-09 for the line of
[ADR 0061](../decisions/0061-draw-the-finish-line-for-early-testers-at-the-first-release.md),
which ADR 0138 supersedes.

Three terms. A *slice* is a part of the product that works from end to end, decided
by one ADR, with its own acceptance test. A *beta user* is a team that brings its own
work: it installs Cavalry on its own hosts, writes its service in one of six
languages, runs it for weeks on a network it trusts, and reports what it finds, with
nobody to ask. The *finish line* is the state in which Cavalry is ready for beta
users: version 0.1.0, published.

## Answer

- **Where it started.** On 2026-10-10 the repository held a brief, six invariants and
  nine empty crates. Nothing ran.
- **Where it is.** Forty-two days and 364 commits later, the five slices that the
  product's first sentence names work and are gated in CI: publish and subscribe over
  shared memory, the durable log and replay, UDP between hosts, the C ABI with
  clients in five languages, and Raft replication, which is gated on one host's
  loopback so far. The fifth slice has seven of its eight features. The eighth, a
  gate across three hosts, has not started.
- **The finish line.** Version 0.1.0 as a beta. ADR 0138 drew it with nine
  conditions under three milestones: a team can run its own work on it, its cluster is
  highly available and fails over by itself, and Brigade's server keeps working.
  Since 2026-12-13, ADR 0187 holds conditions 2, 7 and 8 after the line and others in
  a smaller form: the beta's cluster fails over as it does on `master`, in about 11 s
  when a leader's process or host is lost, but for the cases in [Known limits of a
  cluster](#known-limits-of-a-cluster).
- **What is left.** Since 2026-12-14, four of ADR 0138's twelve features, two of
  them in part. Feature 8 is the debts a beta user would meet. Features 10, 11 and 12
  are the release itself. Features 1, 2 and 3 are done: feature 3, the faults an
  operator's rule held, closed with work item 470's statement of the rule of one
  member id on one host, in `spec/cluster.md`, "A member's start", and in [Promote a
  standby to a
  voter](../how-to/promote-a-standby.md#replace-a-lost-voter-with-a-standby)
  ([ADR 0173](../decisions/0173-state-that-a-member-id-runs-on-one-host-and-one-log-directory-at-a-time.md)). Features 4, 5, 7 and 9, and the rest of feature 6, follow the
  beta (ADR 0187, "Left for after the beta").
- **When.** No estimate for ADR 0187's line is on this page. The estimate of
  2026-11-21, three to five weeks for twelve features and a week of soak, was for ADR
  0138's line, and "The estimate" below keeps it as it was.
- **What waits on a person.** An account and a credential on each package registry,
  the setting that publishes the book and a contact address for `SECURITY.md`, a stop
  of the soak that has run on `kip` since 2026-10-31 once work item 525 has read it,
  and the choice of whom to invite. Since 2026-12-13 (ADR 0187) the three hosts'
  addresses for the job across hosts and a restart of AppShapes' own Brigade server on
  a candidate are not asked for. The table below has each.
- **What the plan no longer does.** It measures no pull request on the bench hosts.
  The latency gate runs each night as a coarse check until the slice after the line,
  in which the numbers are worked on.

## Where it started

The first commit, 1100d76 on 2026-10-10, held `CLAUDE.md` with its six invariants and
the gates that enforce them, the documentation rules, the ADR template, and
[the brief](why-cavalry.md), which says what the product promises. By
2026-10-11 the repository had "its invariants, four of its twelve gates, an agent loop
and nine empty crates", and of the promise, transports over shared memory and UDP, a
durable log, Raft replication, a C ABI and clients in five languages, "none of it
exists" (ADR 0007, Context).

Two decisions of the first days shaped everything after them. Work goes in slices,
each with one ADR that orders its features and names its acceptance test, and a slice's
last sentence, its Revisit clause, names the next. And a gate that does not exist is
built by the first feature that needs it, so the gates grew with the product and none
was left for later.

## What was built, slice by slice

| Slice | Decided | Done | What works | Acceptance test |
| --- | --- | --- | --- | --- |
| 1. Publish and subscribe over shared memory | ADR 0007, 2026-10-11 | 2026-10-13, at 2a3d9cb | One [driver](../glossary.md) per host, a Rust client, the `cavalry:ipc` channel, claim and commit, back-pressure returned to the caller, a counter for every transition, `cavalry doctor` | `just quickstart` on Linux and macOS |
| 2. The durable log and replay | ADR 0023, 2026-10-13 | 2026-10-31 | The driver records a stream and replays it into a subscription; truncate, purge and delete; replay is deterministic | `just replay-check`; the ten-minute path records and replays |
| 3. UDP between hosts | ADR 0039, 2026-10-31 | 2026-11-04, at 61fbfdd | `cavalry:udp` unicast on the same API, a sender thread and a receiver thread, loss recovered by the receiver, replay over UDP | The ten-minute path over UDP; the UDP rows of the bench |
| 4. The C ABI and the clients | ADR 0046, 2026-11-05 | 2026-11-06, at f7e1014 | `cavalry-ffi` and its header; Python, Node, Go, JVM and .NET clients generated from the header | `just conformance` passes for all five on both runners |
| 5. Raft on the durable log | ADR 0052, 2026-11-06 | Seven of eight features, at 20741de3 | One publication sent to several destinations; the cluster protocol; the replicated log; election in under a second after the timeout; sessions and services in six languages; catch-up, snapshots and a standby; an upgrade one member at a time | Changed by ADR 0138: the job across three hosts runs each night and for the release candidate, and is feature 9 of the sixth slice. Since 2026-12-13 feature 9 follows the beta (ADR 0187) |

Beside the slices, the project built the way it works: agents on branches with a
review loop (ADR 0004, ADR 0005), the documentation gate (ADR 0006), a latency gate on
dedicated hosts (ADR 0016, ADR 0034, ADR 0044), a weekly email of the changes (ADR
0026), and its work on the Brigade Board (ADR 0113).

## What the gates hold today

- **Decisions.** 137 ADRs, 0001 to 0137, all Accepted but four that later ones
  superseded.
- **Specification.** Ten pages under `spec/`, each with a version. The client
  protocol is at version 10, the C ABI at 6 since 2026-11-22, the UDP transport at 4, the durable log
  at 6 since 2026-11-22, and the cluster protocol at 1.
- **Code.** 97,279 lines of Rust under `crates/*/src`, unit tests included, and 969
  test functions under `crates/`. `cavalry-raft` is 15,851 lines; on 2026-11-09 it
  was two.
- **Counters.** 179 counters, and 11 state machines with 113 transitions, each
  transition with a counter, in `counters.toml`.
- **Configuration.** Five keys in `config.toml`. Zero configuration is the supported
  default, and the two cluster keys have no default a host could guess.
- **CI.** `gates (linux)` on every pull request and `gates (macos)` on every commit
  of `master`, about 11 and 13 minutes; since 2026-11-26 the macOS gates run each
  week
  ([ADR 0170](../decisions/0170-run-the-macos-gates-each-week-and-at-a-release-and-not-for-every-commit.md)),
  and since 2026-12-04 not at a release either ([ADR 0182](../decisions/0182-run-the-macos-gates-each-week-and-not-at-a-release.md)).
  `just conformance` in them runs ten vector
  suites, six runners with a cluster of three on the loopback, and an upgrade of a
  cluster one member at a time. At this commit three bench jobs on two dedicated hosts
  are required checks; feature 1 below changed that on 2026-11-21.

## The latency rows, and why none is a condition

The rows below are 32-byte messages on `grip`, an Intel Core i7-10700 with isolated
cores. A sample is the time from the publisher's timestamp to the subscriber's
handler. The rows were recorded on 2026-11-15 at 6e4cc7ba from 8 processes, each of 21
runs, and each number is the largest the host measured over those processes, so a
number is the slow edge of the host's band and not a typical run.

| Row | Path | p50 | p99 | p99.99 | max |
| --- | --- | --- | --- | --- | --- |
| `one_way_32_exclusive` | Shared memory, in one process | 90 ns | 136 ns | 398 ns | 711 ns |
| `one_way_32_client` | Shared memory, through the client API | 122 ns | 194 ns | 473 ns | 938 ns |
| `one_way_32_ffi` | The same, through the C ABI | 124 ns | 222 ns | 479 ns | 1,393 ns |
| `one_way_32_recorded` | The same, while the driver records the stream | 110 ns | 187 ns | 495 ns | 1,090 ns |
| `one_way_32_udp` | UDP on the loopback, through the sender and the receiver | 2,475 ns | 2,683 ns | 5,747 ns | 6,591 ns |

Across the cable between the two bench hosts, at 1 Gb/s, the round trip
`udp_round_trip_32` reads p50 111,807 ns, p99 161,535 ns, p99.99 207,231 ns and max
421,631 ns, measured from `bench`, an AMD Ryzen 7 2700X, on 2026-11-15 from 3
processes. Work item 358 holds the evidence that most of that round trip is the two
network cards' interrupt moderation and not Cavalry's path; it is parked.

No condition of the line names one of these numbers. The owner ruled on 2026-11-15 and
again on 2026-11-21 that features come first and that the numbers are worked on later,
when they have a target to meet. The reading behind that ruling:

- Of the 253 commits since 2026-10-28, 29 are about the bench, a baseline or a bench
  host by their subject, 53 name a re-record of a baseline in their message, and 14
  changed `bench/baseline.json`. In all, 217 name the bench, since every change
  under a data-plane crate carries its histograms.
- At this commit, a pull request under `crates/` takes both bench hosts at every push,
  about 16 minutes, one run at a time across every session, and its merge waits on
  three bench checks. On 2026-11-10 one commit took 81 minutes from its push to its last check
  for 21 minutes of work on the hosts (ADR 0071).
- The gate fails with no instruction changed. Six of eight processes at one head
  failed a row by 5.6% to 8.1% with the same instructions on the message path (ADR
  0125). A re-record takes two hours of both hosts (ADR 0110).

What holds invariant 2 in every pull request meanwhile needs no quiet host: the
allocation tests in `just test-light`, the bench's own refusal of an allocation in a
measured loop, which `gates (linux)` runs on a hosted runner, and the lints of `just
lint` for `async`, locks, the dependency allowlist and the padded slots.

## What a team finds, and what is absent

Read on 2026-11-21 against what a team needs from a transport, a durable log and a
cluster. "Feature n" is a feature of the roadmap below. "Out" is the list in ADR 0138 of
what is after the line. "After the beta" is what ADR 0187 moved after it on 2026-12-13. By 0.1.0
the README's status paragraph is to name each such row as absent, with its
workaround where there is one: work item 370 writes that paragraph, and at the
commit of ADR 0187 it does not yet name them.

| What the team reaches for | State at 20741de3 | Lands |
| --- | --- | --- |
| Shared memory and UDP unicast on one API | Works | Done |
| One publication to several destinations | Works in manual control mode, 64 destinations; the dynamic control mode is refused | Done; the rest is out |
| Multicast | A multicast address is refused | Out |
| Claim and commit; an offer that fragments | Works; an offer carries up to the lesser of a term ÷ 8 and 16 MiB | Done |
| A whole message handed to the subscriber | Absent: the handler is handed fragments | After the beta |
| Channel parameters | Ten keys are read; any other is refused with error code 1; `cavalry:ipc` takes none, and its publication holds three terms of 64 MiB | After the beta |
| Flow control | `max` and `min`; `tagged` is refused | Out |
| A publisher that learns whether its closed stream was read | Absent: `close` succeeds whatever was left unsent or unread. Each subscriber is told by its next poll ([ADR 0220](../decisions/0220-tell-a-subscription-when-an-image-goes-before-its-stream-was-read-to-its-end.md)). No counter on either host counts what was left, and `cavalry doctor` names a close only as one possible cause of an image that timed out, over UDP. Until then, close only once each subscriber has answered that it has the last message | After the beta, work item 951 |
| Loss recovered by the receiver | Works | Done |
| A tool that prints every counter | Absent; `cavalry doctor` explains, and prints only what it finds | After the beta |
| An embedded driver | Works in Rust; `cavalry run` elsewhere | Done |
| Record and replay | Works: from a position or an instant, bounded, following a live recording, onto shared memory or UDP | Done |
| List and describe recordings | `cavalry doctor` lists the live ones; no call and no command lists the stopped ones, and the id of one is what `cavalry record` printed | After the beta |
| Truncate, purge and delete | Works on a stopped recording, by command | Done |
| A checksum beside recorded frames | None, and none is planned. Since 2026-11-22 a recording that this version's recorder was making at a crash ends at the position it had synced, so a power loss leaves in it no frame whose body was lost (ADR 0144). A recording that a driver of an earlier version was making at the loss keeps what its files hold. Nothing checks a frame below the synced position, so a disk that keeps bytes wrongly goes unseen | Done, by the synced position |
| A client that drives a remote driver's recordings; a replay that merges into a live stream | Absent | Out |
| Election and a commit by quorum | Works; the membership is a string of up to 8 members | Done |
| Sessions in six languages | Work: connect, redirect, follow the leader, keepalive, close. At most 10 sessions; a message of at most 1,344 bytes | After the beta |
| A service in six languages | Works: session open and close, message, new term, the cluster's time, replies. Timers work in Rust, through the C ABI at version 7 and in the five clients (ADR 0151, ADR 0157): a program schedules and cancels them in its handler and is handed each once, at one position beside every member; the service of each of the five clients has them | Done |
| A service's snapshot | Works in Rust, through the C ABI since version 6 (ADR 0146) and in the five clients (ADR 0149): a service gives its program's state at the leader's request, which `cavalry snapshot` asks for, and starts from it | Done |
| Catch-up, a restart on the log a member kept, a start from its own snapshot | Work | Done |
| A start from a peer's snapshot | Absent | After the beta |
| A standby | Works: marked in the members string, promoted by restarts | Done |
| An upgrade one member at a time | Works within one major version, gated on the loopback | Done |
| Commands that show a cluster or ask for a snapshot | `cavalry snapshot` asks the leader for a snapshot and waits until it lists its own (ADR 0147); no command shows a cluster | After the beta |
| A log made shorter below a snapshot | Absent: every member keeps the whole log ([ADR 0215](../decisions/0215-cut-nothing-of-a-cluster-members-log-by-command.md)) | After the beta |
| Dynamic membership, authentication, suspend and resume | Absent | Out |
| Encryption, a metrics export, a console, discovery, Kubernetes, kernel bypass, Windows | Absent | Out |
| Packages | 0.1.0 is the first version to install, as [Install Cavalry](../how-to/install-cavalry.md) says. The nine crates are publishable, and `just package` dry-runs their publish to crates.io in dependency order (ADR 0192). The Python client's wheel, the .NET client's NuGet package, `AppShapes.Cavalry`, the JVM client's jar, `com.appshapes:cavalry`, and the Node client's npm package, `@appshapes/cavalry`, are built, installed and run in CI by `just package` (ADR 0166, ADR 0178). So is the Go module as a release's tag will hold it, with the static library of each platform in the tag's commit alone, which `just package` makes on `HEAD` and never pushes to origin (ADR 0193). So is the driver's release file for each platform, the `cavalry` binary a release attaches to its GitHub Release for a user without Rust, which `just package` packs and runs unpacked outside the checkout (ADR 0196). One development build of the Python wheel, version 0.0.0, is on PyPI to hold the name `cavalry-client`: it is not to be installed. On npm, version 0.0.0 of `@appshapes/cavalry`, a manifest and a README with no code, holds that name the same way and is not to be installed either | Feature 10 |

## What the cluster does when something fails

| Fault | Today | The line asks | Lands |
| --- | --- | --- | --- |
| The leader's process ends, or its host is lost | Replaced in about 11 s: a timeout of 10 s, then an election of under 1 s. Tests over three drivers on the loopback. It takes a minute or longer where the old leader comes back and another voter is stopped, and messages that take about a second can keep the members from electing one ([Known limits](#known-limits-of-a-cluster)) | The bound stated, and held with processes ended | The beta ships this; the rest after it |
| The leader is stopped on purpose | The same 11 s, and the same exceptions | It hands the lead over at once | After the beta |
| The leader's consensus module is silent while its driver runs | Replaced after 10.3 s to 52.2 s in 17 runs (work item 280) | Within the bound | After the beta |
| The leader's service is gone, or its recorder cannot sync | Nothing detects a service that is gone (ADR 0118), and no test holds what a member does whose recorder cannot sync. Seen on 2026-12-31 (work item 808): a leader whose log directory has no room stays leader, and the cluster commits nothing until that member is stopped. Nothing committed was lost, and `cavalry doctor` on that member reports `recording-write-failed` | It gives the lead up | After the beta |
| A follower is cut off or started again | It rejoins about 10 s after the cut is mended, but for one case in which the cluster settles later ([Known limits](#known-limits-of-a-cluster)); tests over drivers | As today | Done |
| A member takes the log slowly | It paces the whole cluster under `fc=min`; `doctor` has no finding | `doctor` names the member | After the beta |
| A host loses power | Since 2026-11-22, held by work item 287, three pull requests on `master`: the driver cuts each recording a crash left live to what it had synced, and the member starts on its directory again (ADR 0143, ADR 0144). A test over three drivers has all three hosts lose power together. A member that lost power under a driver of an earlier version, a build of `master` before commit dfbbe930 of 2026-11-22 that no release carries, is not started on its directory, which nothing refuses: it is started on a new one, as the next row says | A check at the start | Done |
| A member's log directory is lost | Since 2026-11-22 the member is started on a new log directory, and it comes back with no vote on what it forgot (ADR 0145). It takes a leader only once it has heard every other member, so it follows no leader that a later term deposed. Then it withholds its vote and seeks no leadership for as long as it holds its vote floor, which it clears once it has joined its leader's live log in one run with its log at or past the floor and past its leader's answer to that run, and so holds every committed entry it could have acknowledged, a new leadership term the leader's sender held back by flow control included, and an entry a late report of its earlier run commits (since 2026-11-25, ADR 0161, ADR 0163, work items 411 and 463). `cluster.vote_floor`, `cluster.floor_answer`, `cluster.vote_floors_cleared`, `cluster.votes_withheld` and `cluster.leaders_withheld` say so, and `cavalry doctor` names a member that holds a vote floor, with where its log is and whether its leader has answered it, and one that has taken no leader yet. While another member is stopped it follows no leader, and while it withholds, a cluster of three elects a leader only while both other members run. Since 2026-11-26 a member that holds nothing, its log empty and no candidate term stored, stands and votes only once every other voter has reported in its election (ADR 0174, work item 476). Since 2027-01-02 that holds for every voter whose log is empty, whatever candidate term it stores (ADR 0229, work item 908). So two members of three whose logs are empty, both lost or one lost and the other never caught up, wait for the third, which holds the log, while it is stopped; before, they elected as a new cluster and started an empty history. Once the third runs, they withhold and it leads. A new cluster elects only once each of its members has run. `cluster.voters_unheard` and `cavalry doctor`'s `cluster-no-leader` show the wait. Tests of three members in memory hold each of these cases | The member comes back with no vote on what it forgot | Done, feature 3 |
| Members are started with different members strings | Three rules that no member checks (ADR 0134) | Members tell each other, and `doctor` names the one | After the beta; `spec/cluster.md`, "Changing a standby's mark", states the rules, and [Promote a standby to a voter](../how-to/promote-a-standby.md) is the procedure that keeps them |
| One member id is run on two hosts with different logs | Found on 2026-11-25 (work item 470): a second run on one host is refused, but two hosts that each hold the address of the member's endpoints can both run it, and no member checks that. A committed entry can then be lost | Refused, with a counter and a `doctor` finding | After the beta; `spec/cluster.md`, "A member's start", states the rule, one host and one log directory at a time ([ADR 0173](../decisions/0173-state-that-a-member-id-runs-on-one-host-and-one-log-directory-at-a-time.md)), and the prerequisites of [Run a cluster of three members](../how-to/run-a-cluster.md) give the steps |
| A member is lost after the logs were purged | It cannot be replaced: no member starts from a peer's snapshot | Replaced on a new host while the cluster runs | After the beta |
| A client has messages in flight at a leader change | Its session follows the next leader. A message in an entry that was cut is lost, and the client is not told which | Specified, and held in six languages | After the beta |

No cluster test crosses hosts and none runs for days. Feature 9 and the release
candidate's soak were to be those two; both follow the beta (ADR 0187), and work item
525's one read of the soak that has run on `kip` since 2026-10-31 stands in for the
soak.

### Known limits of a cluster

The table above has what the cluster does at each fault. These limits are beside it. They
are the main ones found by 2027-01-02, and the list is not complete. Most of them say one
thing: the elections of 0.1.0 are not yet robust under faults. After some losses, restarts
and cuts, a cluster can stay without a leader for a minute or longer, or until an operator
acts, and in some cases no step is known. Some of them can lose a committed entry, or leave
a member with entries that the cluster does not have, and each of those says so. They were
found in the code of 0.1.0 before its release, and work items 807, 808, 824, 847, 851, 862,
899, 908, 943 and 953 have the evidence. The first two were known on 2026-12-31, and the
others were found on 2027-01-01 and 2027-01-02.

- **A leader whose log directory has no room stays leader, and the cluster commits
  nothing until you stop that member.**
- **A follower whose log directory has no room stays behind, also once there is room
  again.** The cluster goes on with the other two members, and then tolerates no
  failed member. That member catches up once it is stopped and started again with
  room.
- **Nothing makes a member's log shorter, and it grows until the disk is full.** Every
  member's disk has to hold the whole log for as long as the cluster lives, and every
  snapshot taken, unless you delete the older ones. Where no service runs beside a member,
  or its program takes no snapshots or never calls `ClusterService::restore`, `cavalry
  record` refuses that too, and every snapshot stays. Plan the disk for the log's growth,
  watch for `recording-over-half` and `log-directory-space` in `cavalry doctor`, and [move a
  member to a larger disk in
  time](../how-to/run-a-cluster.md#free-room-on-a-members-disk). When the disks of a quorum
  are full, the cluster commits nothing until there is room. Nothing committed is lost.
  This is by the code, and no run has filled the disks of a quorum.
- **`cavalry doctor` can give a wrong reason when a cluster elects no leader.** The
  `cluster-no-leader` finding says that fewer than a quorum of the members run or
  reach each other. It says so too when one of three members started on an empty log
  directory while another is stopped, and in the cases below in which a quorum of the
  members runs, and reaches each other, and none leads.
- **A cluster of one member commits nothing.** 0.1.0 accepts a members string with one
  member: the member starts and leads, but it commits nothing, and a client that
  connects is refused after 20 s. Neither `cavalry run` nor `cavalry doctor` says so.
  Run three members.
- **A new cluster can elect no leader when its first leader loses its log in the
  cluster's first moments.** That is its log directory, or the recordings in it. With
  that directory whole the cluster elects again. Without it the one step is a new
  cluster, which gives up the entries of those first moments, and some or all of them
  can be committed and answered to a client. The same can come later in a cluster's
  life, while `cavalry doctor` still prints `WARN cluster.vote_floor` for a member that
  was given a new log directory. Without that directory there is a step that gives up
  the entries that only this member still holds, and a new cluster would give up
  everything committed.
- **When recordings were deleted from the end of every voter's log, nobody leads.** A
  member that finds the end of its log missing at its start gives no vote until it has
  caught up with a leader. When every voter is in that state, nothing ends it by itself.
  The one step is a new cluster, which gives up everything committed. Work item 859 is to
  bring a better one.
- **A member does not see every cut of its log.** It starts and votes as if it had lost
  nothing after a recording of its log was truncated or purged, after its newest segment
  files were removed by hand, after a first recording was deleted that reached past the
  ones after it, and on an older copy of its log directory. A committed entry can then
  be lost. After a purge of a recording's front that takes the loss of other members
  too, since an election compares the ends of the logs, and the end is still there. No
  sign shows such a log reliably while the member runs, so one that nobody knows of can
  cost committed entries later, when another member is stopped. [Before you stop a
  member](../how-to/run-a-cluster.md#before-you-stop-a-member) has what to ask first.
  Work item 856 is to have the member see it. Never do any of these to a member's log
  directory. `cavalry record` refuses the first two, and the delete, in the log directory
  that its driver records into. Nothing refuses a program that calls the client's
  functions itself, and the command has no part in files that somebody removes by hand
  or in an older copy that is put back. [Free room on a member's
  disk](../how-to/run-a-cluster.md#free-room-on-a-members-disk) has what to do instead.
- **After a follower stops, a cluster can commit nothing for up to 5 s.** The leader
  waits 5 s from the last sign of life of a follower or a standby, whether it was
  stopped or failed, and also when it is back sooner. Until then the leader's log
  publication sends no member more than 128 KiB of the live log past the place that the
  stopped one had reached, because its `min` flow control counts every destination. At
  more than about 26 KB of log a second that is used up before the 5 s are over, and what
  clients send after it is answered late. A member that catches up is also sent the
  leader's [catch-up](../glossary.md) replay, which is a publication of its own, and this
  bound does not cover it (`spec/cluster.md`, "Roles and the election"). The cluster goes
  on by itself, and nothing committed is lost. In two runs on three members it was about
  3.3 s, worked out from the members' files. Work item 880 is to measure it, and to
  decide whether a follower's stop may hold the cluster back.
- **A member whose disk hangs without an error can hold a cluster of three still for as
  long as it hangs.** A follower does it by the flow control: it runs and takes no more of
  the log, and the leader's log publication sends no member more than 128 KiB of the live
  log past it. A catch-up replay to a member is a publication of its own, and that bound
  does not cover it. A leader does it as one whose log directory has no room does. A full
  disk is not this state, since a write to it fails. The commit position stands still
  while clients send. `cavalry doctor` on the leader can
  say `note cluster-commit-waits`, or `WARN recording-stalled` when the disk is its own.
  For a follower no member's `doctor` names the cause, and `doctor` on the host with that
  disk may not end. This is by the code, and no run has made it. 0.1.0 has no tried step
  for it. [Before you stop a member](../how-to/run-a-cluster.md#before-you-stop-a-member)
  can take this state for a log that was cut, and the steps for a cut log can then have
  you give up a whole one: keep every log directory. By the code, nothing committed is
  lost while the cluster stands still, and the others go on once that member's process has
  ended. Work item 882 is to make the state in a test and to write the step.
- **A leader that comes back while another voter is stopped can be waited for, a minute or
  longer.** It needs a leader that stops while it holds an entry no other member has, and
  that is back about 10 s later, as the others begin to vote. Its log is the longest, so
  it votes against the others. And a member that has just started stands at once only when
  it has heard every voter. While one is stopped it waits 60 s, and 60 s more for each
  ballot that it loses to another candidate. In 139 of 140 cases in memory a leader came
  within 60.5 s, and in one after 120.6 s. Start the stopped voter, and the wait ends.
  Nothing committed is lost. Work item 953 is to shorten it. With every voter running, a
  member led within 3.3 s of such a start in memory, with messages of up to 200 ms, and on
  drivers on one host within 4 s of the moment when every member ran. After a cut in place
  of a start it took up to 13.6 s in memory where messages were up to 200 ms late, and
  28.1 s at 500 ms.
- **Where messages between the members take about a second, a cluster can elect no
  leader.** A vote then misses its ballot, which lasts 1 s. In memory every cluster tried
  elected within 30 s while messages took at most 500 ms, and within 36 s at 700 ms. With
  messages of up to 1 s, 4 of 300 had no leader after a minute, and with up to 2 s, 259 of
  300. Nothing committed is lost. Put the voters where messages between them take less.
- **A cluster of five can elect no leader, or commit nothing, while two members are
  stopped and a third has an empty log directory.** It is so when the two were stopped
  before the third started, and also where one link is about 100 ms slower than the
  others. In the first case a leader that runs on can still lead while nothing is
  committed. A stopped member that starts again ends it. This was shown in memory, and
  has not been made on running drivers.
- **After a network cut, a cluster of three can be without a settled leader for a time
  that grows with the cut.** It ends by itself: after up to 15.6 s in the cuts of
  about a minute that were tried, and after up to 125 s in those of 10 minutes. This
  was shown in memory, and has not been made on running drivers.
- **After every member was killed and started again at once, no client is answered for
  about 10 s, though the cluster commits.** A service program that ran on beside a
  killed member notices only when that driver's last sign of life is older than the
  driver timeout, 10 s. What was committed before the service opened its log again is
  never answered: nothing is lost, but the client does not learn that its entry was
  committed. In one run on three members the cluster had a leader after 1.5 s and the
  client had no answer for 10.1 s; 1,939 of its messages were in the log, and 405 were
  answered. A service started after its member avoids the wait. It does not come after a
  stop with `SIGTERM`, nor when the leader alone is back at once: the others then elect
  another member, in about 11 s.
- **After a quorum has lost its logs, a member that kept its own can differ for good.** The
  committed entries that only the lost logs held are gone from the cluster. Once
  every voter that knew a term has lost its log directory, the term can be led a second time,
  and its positions are written again. A standby that kept its log follows the new leader and
  keeps the old entries, and no counter says so once the leader's log is the longer one. Ten
  runs in memory show it. Promoted to a voter, such a standby has the cluster lose
  entries committed since. A lost log directory that is found again does the same, when its
  member is started on it after a leader was elected without it. Once a voter was started on an
  empty directory since the loss, 0.1.0 has no way to bring those entries back that was shown
  to be safe, but in one state that the steps name. By reading, a client cannot tell a late
  reply of the first leader from one of the second. [After a quorum has lost its log
  directories](../how-to/run-a-cluster.md#after-a-quorum-has-lost-its-log-directories) says how
  the cluster runs again, and what never to do. [ADR
  0227](../decisions/0227-count-a-members-report-and-not-its-log-toward-a-commit.md) has the
  reason. Work item 909 is to mend it.
- **After a voter lost its log, a late message can still cost a committed entry.** The
  voter with the empty log counts what each other voter says of its log. Such a report can
  be older than an entry that its sender holds now. A leader without that entry can then
  be elected, and other entries are written over committed ones, while a member that holds
  them kept its log. So 0.1.0 does not show that a cluster keeps every committed entry
  once a voter has lost its log directory. The cases known are these, and the list is not
  known to be whole.

  With three voters, one lost log is enough, where the report is read late. It takes a
  network, or a sender, that holds the report until the voter has come back. With five
  voters, two lost logs are enough, and nothing has to be read late: the voter counts what
  it read for as long as its election lasts, and a partition at that time keeps the newer
  report from it. Where several voters lost their logs, a late vote, commit position or
  new leadership term can do the same.

  It was shown in a cluster in memory, and where a message is read late it was put in its
  place by hand. Runs on drivers, with the transport alone and no cluster, have shown that
  a member's new run can read what a peer wrote before that run began, where the peer's
  sender held it back or the peer's setup frame came late.

  What shows it: a member that holds the entries and ran on refuses the new leader's cut,
  and `cluster.truncations_refused` rises on it. Do not start that member again, since it
  then cuts them, and copy its log directory. Nothing else shows it. Keep each member's
  log directory on storage that outlives its host, so that no voter loses its log. If one
  does, stop no other member until it has caught up. Work item 908 is to close this, and
  work item 913 is to have the searches find it: today they cannot.
- **A member that catches up does not check which leader's replay it reads.** By reading, and
  not by a run, it can take the replay of a leader that was deposed meanwhile, and hold that
  leader's entries as the new leader's. It needs the old leader's process to have stood still
  with the replay begun, and the member to start again within seconds. No log has to be lost
  for it. Work item 912 is to show it or to rule it out.
- **No member checks which members string the others run with.** While you change a standby's
  mark, a voter that loses its log directory has to be started with the right one of the two
  strings. With the wrong one the cluster can lose a committed entry, and nothing says so.
  [Promote a
  standby](../how-to/promote-a-standby.md#if-a-voter-loses-its-log-directory-during-the-change)
  has the choice.
- **A cluster does not pass over a message that a client sent twice.** A missing
  answer does not say that the message is not in the log: in the run above, 1,534
  messages were in it and had no answer. A program that sends a message again sends it
  with the same id, and its service gives its answer again and does not apply it
  again.
- **A member reads at most 256 publications on its ingress endpoint at one time.** One
  beyond them says that it is connected, and nobody reads it. The member goes on, and
  `cavalry doctor` prints `WARN cluster.images_beyond_bound` for it. A cluster has at
  most 10 sessions, but each program that is trying to connect holds one publication to
  every member. So a few hundred programs that connect at one moment pass the bound too.
  Do not have that many connect at one moment, and let only the cluster's own programs
  reach the ingress ports. While 256 publications that nobody closes hold the endpoint,
  no new client reaches that member. Three more things are by the code, and no run shows
  them. A program whose publication the leader does not read fails its connect after 20
  s, and can connect again once fewer are there. A session that was opened in the crowd
  can have a publication that a follower never reads: if that follower leads later, the
  session is closed after 10 s, and the program connects again. And when more than 64
  announcements, of publications that come or go, wait in the client's queue at once,
  its client closes, and `cavalry run` gives the member up after 10 s. A poll empties
  that queue, and keeps the faults in a list of 256. So it needs the member's thread or
  its client's to be held up, by a slow disk or a throttled CPU, or that list to be
  full. At the fastest rate run on one Mac, 64 came in about 41 ms. Start that member
  again.
  Before the mend of work item 887, a leader was given up in this way in a run on one
  Mac, and another member led when the test looked, 26 s after the burst. Work item 890
  is to mend the rest.

The steps, where there are any, are in
[Run a cluster of three members](../how-to/run-a-cluster.md#when-it-does-not-work).

## What Brigade's server runs

Brigade's server is a Rust process that embeds the driver. Its ordered log, the
feed, is one recorded publication. It depends on Cavalry by a git dependency pinned
to one commit. Two teams' servers ran its release 0.9.0 in production, built at
620a2e29, `master` of 2026-11-12, each on a log directory it keeps. Since 2026-11-24
both run its release 0.10.0 of 2026-11-22, built at d265af82, each started in place on
the directory that 0.9.0 wrote.

- It uses the embedded driver, an exclusive publication in manual control mode
  created at a position, a subscription to its own feed, a recording for each run, a
  sync before each answer, a replay of the earlier recordings, and a purge of what
  its snapshots cover. It uses no cluster call.
- It reads the catalog through `cavalry-log`, because the client lists no
  recordings. Feature 7 was to give it that call; since 2026-12-13 that follows the
  beta (ADR 0187), and the server goes on reading the catalog.
- The durable log's format has moved from version 2 to 6 since 620a2e29. Versions 3
  and 4 each added a file for cluster members and changed nothing a server's
  directory holds. Since 2026-11-22, version 5 keeps each recording's synced position
  in bytes of its time index that were reserved. No index the pin wrote has a synced
  position, and version 5 recovers such an index as version 4 did (ADR 0144). The tree
  that server 0.10.0 pins writes version 5.
  Version 6, of the same day, adds a cluster member's vote floor to its terms file,
  which a directory with no cluster member does not have, so it changes nothing a
  server's directory holds (ADR 0145). So such a directory opens under `master`. Since 2026-11-22,
  `conformance/upgrade/log-directory.sh` holds that in every pull request: it builds
  the trees at 620a2e29 and d265af82, has them write the directories a server holds,
  each tree's alone and the two in turn, and opens each in place under the tree under
  test
  ([ADR 0141](../decisions/0141-open-in-place-a-log-directory-written-by-the-tree-that-servers-run-and-build-that-tree-on-every-run.md),
  [ADR 0156](../decisions/0156-hold-in-the-upgrade-gate-every-directory-a-server-holds-each-trees-alone-and-the-trees-in-turn.md)).
  Version 5 changes one thing a server's directory keeps: after `master`'s driver
  crashes, by its process or by its host, the driver's next start cuts the recording
  that the crash left live to the position it had synced. A power loss then leaves
  no frame whose body was lost. A crash of the process alone drops at most 1 s of
  the feed, which version 4 kept. The server syncs before each answer, so no record
  it answered is dropped.
- Its standby, work item 312, waits on Cavalry's cluster. Condition 9 of the line
  ends by telling the owner that the cluster is ready for the second node.

Feature 2 holds what the server runs, since 2026-11-22 (work item 362). The server's
use of Cavalry is a test of `just test`, copied from its code call for call. Its log
directory is held as the third point above says. A workflow builds the server at its
`master` against this `master` each night and runs its suite.
[What does Brigade's server rely on?](what-brigades-server-relies-on.md) lists the
calls and what the server relies on in each, and
[Read the nightly run of Brigade's server](../how-to/read-the-nightly-run-of-brigades-server.md)
says what a red night means and who acts. Two things that the server's code expects do
not hold. The first page names both, and work item 372 carries the first. The second,
a read of a recording that ends in padding, Brigade fixed in server 0.10.0, and the
copy follows that release since work item 410.

## The finish line

ADR 0138 gives the nine conditions in full, with the gate or the record that proves
each, and ADR 0187 says, for each, whether 0.1.0 holds it as written, in a smaller
form, or not:

| Condition | What 0.1.0 holds, by ADR 0187 |
| --- | --- |
| 1. Installed, not cloned | As written, but for where its proof runs: CI's Linux runner, `just pre-release` on a Mac and the release workflow's builds |
| 2. What a user reaches for first is there, or is named as absent | Not held: timers and snapshots are there in six languages; the rest is to be named as absent in the README's status paragraph by 0.1.0 (work item 370) |
| 3. Nothing known lies about delivery | Smaller: issues 17, 14 and 16 and work items 506, 509 and 496 (work item 368). Issues 252 and 274 and work items 279, 283, 285 and 334 follow the beta |
| 4. The frozen surfaces are named and an upgrade across them has run | Smaller: the release ADR names every page's version and what 0.1.x promises ([ADR 0195](../decisions/0195-freeze-0-1-0s-surfaces-state-what-0-1-x-promises-and-carry-the-linked-crates-notices.md)), and a client refuses a driver whose files are of a version it does not read ([ADR 0194](../decisions/0194-state-which-driver-a-client-works-with-and-show-its-refusal-in-every-client.md)); the upgrade gates at the release's commit, with no candidate |
| 5. Honest and explainable to a stranger | Smaller: no generated latency page |
| 6. No fault is left to an operator's rule where a check can hold it | Smaller: two faults stay an operator's rule. The members string's rules are in `spec/cluster.md`, "Changing a standby's mark", and [Promote a standby to a voter](../how-to/promote-a-standby.md). The rule of one member id on one host and one log directory at a time is in `spec/cluster.md`, "A member's start", since work item 470, feature 3's last part ([ADR 0173](../decisions/0173-state-that-a-member-id-runs-on-one-host-and-one-log-directory-at-a-time.md)), with the steps in the prerequisites of [Run a cluster of three members](../how-to/run-a-cluster.md) and in [Promote a standby to a voter](../how-to/promote-a-standby.md#replace-a-lost-voter-with-a-standby), "Replace a lost voter with a standby" |
| 7. A leader that stops, in any way, is replaced within a stated bound | Not held: a lost leader is replaced in about 11 s, but for [the cases found](#known-limits-of-a-cluster), and the other ways follow the beta |
| 8. Redundancy is restored while the cluster runs, and the cluster runs for days | Not held: one read of the old soak (work item 525) |
| 9. What Brigade's server runs is a gate here, and the release carries its data | Smaller: one trial build of the server from the published crates after the publish; no soak week for the server of AppShapes' own team; the notice at the release says which conditions hold, and the notice of work item 312, that the cluster is ready for the server's second node, waits on conditions 7 and 8 |

Their state as it was read for ADR 0138:

| Condition | State at 20741de3 |
| --- | --- |
| 1. Installed, not cloned | Not started |
| 2. What a user reaches for first is there, or is named as absent | The table above: ten rows wait on features 5, 6 and 7; the README does not name them yet |
| 3. Nothing known lies about delivery | Issues 14, 16 and 17 are open; issues 245, 252 and 274 and work items 334 and 338 are tests that failed with no cause found yet |
| 4. The frozen surfaces are named and an upgrade across them has run | The upgrade gate runs a cluster across two trees; nothing is frozen, and a client and a driver of different builds have never met |
| 5. Honest and explainable to a stranger | The README's status is corrected with this page; no page for reporting a problem, no `SECURITY.md`, no generated latency page; errors name pages by a path in the repository |
| 6. No fault is left to an operator's rule where a check can hold it | Two faults are held by rules: work item 288 and the members string. Since work item 277 a member whose truncation faulted part way leads and joins no log until it finishes, with a counter and a `doctor` finding (ADR 0148) |
| 7. A leader that stops, in any way, is replaced within a stated bound | Two of six ways are held by tests; a planned stop costs 11 s; work item 280 is open |
| 8. Redundancy is restored while the cluster runs, and the cluster runs for days | Not started: no start from a peer's snapshot, no purge while running, no job across hosts, no cluster soak |
| 9. What Brigade's server runs is a gate here, and the release carries its data | The three gates are in since 2026-11-22 (feature 2): the feed's shape in `just test`, a log directory of 620a2e29 opened in place in `just conformance`, and since work item 441 those that 620a2e29 and d265af82 wrote alone and in turn, but for CI's macOS runner, which writes 620a2e29's alone ([ADR 0160](../decisions/0160-keep-the-log-directorys-gate-on-one-tree-on-cis-macos-runner-and-track-the-lost-runner-as-a-fault-of-its-own.md), work item 456), and the server's suite against `master` each night. Left for features 10 and 12: the server builds from the published crates, the candidate's soak, and the notice of work item 312 |

Row 9 is the state on 2026-11-25, when work item 441 landed. Row 3 is the state on
2026-11-25, when work item 411 cleared the vote floor at the live join, and row 6 on 2026-11-23, when work
item 277 landed. Every other row is the state at
20741de3.

## The roadmap

Twelve features, in ADR 0138's order. Each is one work item on the Brigade Board,
whose number the table gives, and several pull requests. The size is a count of pull requests, read from the fifth
slice, whose seven features took 98 commits. Since 2026-12-13, ADR 0187 keeps features
3, 8 and 10 whole or as their scope comments of that day name them, keeps features 11
and 12 in part, and moves features 4, 5, 7 and 9, and the rest of feature 6, after the
beta. A feature after the beta is closed on the Board and is not work for 0.1.0.

| # | Feature | Work item | Takes in | Size | Chain |
| --- | --- | --- | --- | --- | --- |
| 1 | Run the latency gate each night as a coarse check. **Done on 2026-11-21** | 361 | Parks work item 198 beside 358 | 2 | First |
| 2 | Hold what Brigade's server runs. **Done on 2026-11-22** | 362 | | 3 | Release |
| 3 | Hold invariant 1 through the faults that an operator's rule holds today. **Done on 2026-12-14**, with work item 470's statement of the rule of one member id on one host, which ADR 0187 placed in it (ADR 0173) | 363 | Work items 287, 286, 277, 288, 282, 281 | 13 | Cluster |
| 4 | Replace a leader however it stops. **After the beta (ADR 0187)** | 364 | Work items 280, 343, 355 | 11 | Cluster |
| 5 | Restore a cluster's redundancy while it runs. **After the beta (ADR 0187)** | 365 | | 13 | Cluster |
| 6 | Finish the service and the session in every language. **Ten of fifteen parts done, and work item 325's fault closed by work item 460; the rest, work item 322 among it, after the beta (ADR 0187)** | 366 | Work items 335, 322, 325 | 18 | Client |
| 7 | Give a user what they reach for first. **After the beta (ADR 0187)** | 367 | Work item 478 | 12 | Client |
| 8 | Clear the debts a beta user would meet. **For 0.1.0: issues 17, 14 and 16, work items 506, 509 and 496; issues 252 and 274 and work items 279, 283, 285 and 334 after the beta (ADR 0187)** | 368 | Issues 14, 16, 17, 238, 245, 252, 274; work items 279, 283, 285, 334, 338 | 10 | Any |
| 9 | Prove the cluster under faults, on one host and across three. **After the beta (ADR 0187)** | 232 | The gate across three hosts of ADR 0052, changed | 6 | Cluster |
| 10 | Freeze the surfaces and package the release | 369 | | 13 | Release |
| 11 | Write for the stranger. **In part for 0.1.0 (ADR 0187)** | 370 | | 8 | Release |
| 12 | Cut the candidate, soak it, and release 0.1.0. **In part for 0.1.0, with no candidate and no soak of it; work item 525 reads the old soak (ADR 0187)** | 371 | | 5 | Last |

What has landed:

- **Feature 1, on 2026-11-21**
  ([ADR 0139](../decisions/0139-run-the-latency-gate-each-night-as-a-coarse-check.md)).
  No change takes a bench host. The gate runs in `.github/workflows/bench.yml` at
  07:17 UTC each day and on demand for a branch, and fails a row whose p99.99 is more
  than 50 percent above the slowest run recorded. Branch protection on `master`
  requires `gates (linux)` alone: the owner dropped the three bench names from the
  rule with this change. What was found: the coarse check does not see a regression
  under half again, and may not see one added system call on a row of 500 ns. The
  lints and the allocation tests hold those rules by reading the code, and the slice
  after the line measures what they cannot.
- **Feature 2, on 2026-11-22**
  ([ADR 0141](../decisions/0141-open-in-place-a-log-directory-written-by-the-tree-that-servers-run-and-build-that-tree-on-every-run.md)
  and
  [ADR 0142](../decisions/0142-build-brigades-server-against-master-each-night-through-a-cargo-patch.md)).
  What Brigade's server runs is held in three places. `just test` runs the server's
  use of Cavalry, copied from its code call for call, in both shapes of its feed.
  `just conformance` builds the trees at 620a2e29 and d265af82, has them write the
  log directories a server holds, and opens each in place under the tree under
  test. `.github/workflows/brigade-server.yml` builds the server at Brigade's
  `master` against this `master` at 06:43 UTC each night and runs the server's own
  suite, reported and not required. What was found: two things that the server's
  code expects do not hold. A recording started beside an earlier client that the
  driver still has is of that client's publication, which work item 372 carries.
  The server's read of a recording that ends in padding can fail its start, which
  was the server's own to change: Brigade fixed it in server 0.10.0, and the copy
  follows that release since work item 410.
  [What Brigade's server runs](#what-brigades-server-runs) has the rest.
- **Feature 3, on 2026-12-14**
  ([ADR 0173](../decisions/0173-state-that-a-member-id-runs-on-one-host-and-one-log-directory-at-a-time.md)).
  The faults that an operator's rule held are held by a test and named by `doctor`:
  a power loss, a lost log directory, a truncation that faulted midway and a second
  consensus module on one log directory (ADRs 0143, 0144, 0145, 0148 and 0152). Two
  stay an operator's rule for 0.1.0, as ADR 0187's condition 6 has it, each stated in
  `spec/cluster.md`. Members started with different members strings are in "Changing
  a standby's mark". One member id run on two hosts with different logs is in "A
  member's start", with a test in memory that loses a committed entry when the rule
  is broken. What was found: that loss needs no two runs at once, so a check of two
  runs heard at once would not hold it, and no counter names it in this version.
  `cluster.floor_answers_ignored` rises only on a run that holds a vote floor. The
  check of the rule follows the beta.

How the order was chosen, for ADR 0138's twelve features. Since 2026-12-13 the order
is ADR 0187's: feature 3 first, its last part, work item 470's statement of the rule
of one member id on one host, before the release ADR; feature 8 anywhere but issues
14 and 16 before the release ADR; feature 10 and then feature 11; and feature 12
last, after work item 525. The release ADR, work item 490, names the version of every
`spec/` page ([ADR 0195](../decisions/0195-freeze-0-1-0s-surfaces-state-what-0-1-x-promises-and-carry-the-linked-crates-notices.md)), so each change to `spec/` that
0.1.0 holds lands before it.


- **Feature 1 is first** because every later change under `crates/` is paced by the
  bench hosts until it lands. After it, a pull request waits on `gates (linux)`
  alone, and the three chains run side by side.
- **Feature 2 is second** because feature 3 changes the log's format, and two
  servers hold their teams' data in the format before it. A driver must open such a
  directory in place, with no step by an operator.
- **Feature 3 leads the cluster chain** because invariant 1 outranks the others: a
  defect there blocks a release, and nothing else does automatically.
- **Features 6 and 7 are a chain of their own** because each moves the C ABI's
  version and generates the five clients again, one change at a time. Feature 10's
  freeze waits for both.
- **Features 10 and 11 start early.** The package names are reserved first, and one
  client's package with the native library inside is built before the others. Five
  registries are the largest unknown of the slice.
- **Feature 12 is last** and holds the one fixed cost in wall-clock time, the soak.

## After the line

ADR 0138 recommends the first two items and decides none. The others keep the order
this page gave under ADR 0061. Each item is a slice with its own ADR, written when
the one before it ends. The parts that [ADR 0187](../decisions/0187-redraw-the-betas-finish-line-at-what-the-first-release-must-have.md) moved after the line, its section
"Left for after the beta", are taken up by the slice after the line as well: the
cluster's high availability beyond the failover on `master`, what a user reaches for
first, and the proof across hosts and over days.

1. **Bring the numbers to their target, and publish them.** The latency gate is armed
   again, with what work items 198 and 358 found about the two hosts settled first. ADR
   0138 has the target and how it is measured. The public benchmark page gives Cavalry's
   own numbers, on hardware it names
   ([ADR 0203](../decisions/0203-name-no-other-product-in-what-cavalry-publishes.md)).
2. **Wire encryption and authentication, on by default.** It is the largest promise
   the release does not keep, and it is what moves a beta user from a network it
   trusts to a real one.
3. **`cavalry-control`: the OpenTelemetry export, the console and discovery.** With
   the ADR that decides whether topics and request and reply belong in the API.
4. **Kubernetes: the operator and the Helm chart.** They package a release.
5. **The clauses that wait on a user.** Multicast, the dynamic control mode, tagged
   flow control, dynamic cluster membership, kernel bypass, Windows. Beta users are
   how those clauses fire.

## What needs a person's hand

Everything else on this page a session does on its own, and records.

| What | For | When |
| --- | --- | --- |
| The owner's leave to change the bench's workflows and rules | Feature 1 | Given on 2026-11-21, and used: feature 1 is on `master`, and the owner dropped the three bench names from branch protection the same day |
| A ruling on work item 340, whether the review loop's fixer may write `spec/` | Every feature that changes `spec/` | Ruled on 2026-11-21: it may, when the pull request's branch holds an Accepted ADR that names the page. Landed the same day ([ADR 0140](../decisions/0140-let-the-fixer-write-a-spec-page-that-an-accepted-adr-on-its-branch-names.md)) |
| An account, a name and a publishing credential on crates.io, PyPI, npm, Maven Central and NuGet, stored as secrets of the repository | Feature 10 | At its start: the names are reserved first, and Maven Central asks for a verified namespace |
| The setting that publishes the book, and a contact address for `SECURITY.md` | Feature 11 | At its start |
| A runner on `kip` with its own label, and the three hosts' addresses on the lab's network | Feature 9 | The runner on `kip` is there since 2026-11-26 and runs the heavy tests each night (ADR 0183). Feature 9 follows the beta (ADR 0187), so the three hosts' addresses are not asked for |
| A stop and a start of AppShapes' own Brigade server on the candidate's build | Feature 12 | Not asked for: no candidate is published and no soak week is run (ADR 0187) |
| A stop of the soak that has run on `kip` since 2026-10-31, once it has been read | Work item 525 | When work item 525 has read it (ADR 0187) |
| Whom to invite as beta users, and how | The finish line | Any time before 0.1.0 |

The repository is public today, so a person can find Cavalry before the line. The
line is when the project invites them.

## The estimate, and what it rests on

The estimate is a reading of the pace so far. It is not a gate, and no date is a
condition of ADR 0138.

- From 2026-11-09 to 2026-11-15, `master` took 147 commits in seven days, about 20 a
  day, while every change under `crates/` waited on the bench hosts. The page's
  first estimate, of 2026-11-09, gave the rest of the fifth slice 15 to 20 days. All
  of it but the gate across hosts took seven.
- The twelve features are about 115 pull requests. At half that pace they are
  twelve days of landings. The estimate allows two to four weeks, for what the count
  leaves out: a feature that grows, the review loop's cycles, and the hands in the
  table above.
- Then the seven days of soak.
- The sum is three to five weeks: 0.1.0 between about 2026-12-14 and 2026-12-28 if
  work starts on 2026-11-23, and into January if a second candidate must soak or a
  registry refuses a package's shape.

## What could move the line

- **The size of features 5 and 6.** A start from a peer's snapshot and a session
  message longer than one frame each change the cluster protocol. Timers add an
  entry to the log, and the first version that does so must say when a leader may
  use it (ADR 0136, Revisit). Since 2026-12-13 neither feature moves the line: ADR
  0187 moved feature 5 and the rest of feature 6 after it.
- **The native library in five package formats.** Nothing in the repository has
  tried it.
- **A package name that is taken.** Feature 10 finds out first.
- **The review loop.** The reviewer and the fixer have stopped for a night before on
  a usage limit.
- **A finding in the soak.** That is what the week is for. Since 2026-12-13 there is
  no week of soak on the candidate (ADR 0187); work item 525 reads the old soak once.
- **A beta user who needs encryption before they can start.** ADR 0138 keeps ADR
  0061's answer: a new ADR supersedes it and moves the line.

## How this page stays true

The work item that lands a feature of "The roadmap" marks the feature done on this
page in the same change, with the date and what was found, and gives the date of any
other state on the page that it changes. The sections above "The finish line" stay
the reading at the commit the first paragraph names, but for those dated states; they
are read again, and the date and the commit moved, when the candidate is cut. When
0.1.0 is published and the nine conditions hold as ADR 0187 states them, ADR 0138's
Revisit fires, and this page becomes the survey for the slice after it.

## Decisions behind this page

- [ADR 0138](../decisions/0138-draw-the-finish-line-at-a-beta-and-build-it-sixth.md),
  the finish line and the sixth slice.
- [ADR 0187](../decisions/0187-redraw-the-betas-finish-line-at-what-the-first-release-must-have.md), the finish line redrawn by the owner's rulings of 2026-12-13, and what
  it leaves for after the beta.
- [ADR 0061](../decisions/0061-draw-the-finish-line-for-early-testers-at-the-first-release.md),
  the first finish line, superseded.
- [ADR 0052](../decisions/0052-build-raft-on-the-durable-log-fifth.md), the fifth
  slice.
- [ADR 0003](../decisions/0003-lay-out-the-workspace.md), why nothing is published
  yet.
- [ADR 0007](../decisions/0007-build-ipc-pub-sub-first.md),
  [ADR 0023](../decisions/0023-build-the-durable-log-second.md),
  [ADR 0039](../decisions/0039-build-udp-between-hosts-third.md) and
  [ADR 0046](../decisions/0046-build-the-c-abi-and-the-clients-fourth.md), the first
  four slices.
- [The brief](why-cavalry.md), the promises this page measures against.
