# 0187. Redraw the beta's finish line at what the first release must have

- **Status:** Accepted
- **Date:** 2026-12-13
- **Invariants affected:** 1, 3, 5, 6
- **Supersedes:** ADR 0138 in part, as the Decision below names each part: its
  conditions 2, 7 and 8; the parts named below of its conditions 1, 3, 4, 5, 6 and 9;
  its features 4, 5, 7 and 9; the rest of its feature 6; the parts named below of its
  features 8, 11 and 12; its three chains; and its feature 10's wait for features 6
  and 7. What stays of ADR 0138 is its version, its beta user, the invariant-1 chain,
  the packages, the release and its list of what is out

## Context

ADR 0138 drew the finish line of the first release on 2026-11-21: version 0.1.0, a
beta, with nine conditions under three milestones and twelve features in three
chains. Twenty-two days later, at `master` b7dd9d2, two features are in Done (1 and
2) and the parts of a third are (feature 3: work items 287, 286, 277, 288, 282, 281,
405 and 411). Ten of feature 6's fifteen parts are in Done, among them a service's
snapshot and its timers through the C ABI and the five clients (ADRs 0146, 0149,
0151, 0157). Features 4, 5, 7 and 9 were not done: two parts of feature 4 had landed
(work items 445 and 447; ADRs 0153 and 0154), and feature 5's command that asks for a
snapshot landed with feature 6 (ADR 0147).

On 2026-12-13 the owner told the leader session of the release team to release with
what the release must have, and to move the rest to a later audit. The sessions
before had filed more than a release needs. The leader session put five questions to
the owner the same day, each with its options, and the owner chose one option of
each. Work item 562 carries the rulings in the owner's own words:

1. The review loop: an Actions policy on the repository allows `pull_request_target`
   for `dispatch-review.yml` alone. Work item 561 and
   [ADR 0184](0184-allow-pull-request-target-for-dispatch-review-by-an-actions-policy.md)
   record it; it is not this decision's.
2. The version: "0.1.0, a beta", ADR 0138 as written. "1.0" in the instruction means
   the first release.
3. The cluster's high availability: "Ship without both". Feature 4, a leader replaced
   however it stops, and feature 5, redundancy restored while the cluster runs,
   follow the beta.
4. What a user from another product meets first: "None: ship without them". The rest
   of feature 6, feature 7 and a term length on `cavalry:ipc` follow the beta.
5. The proof: "The gates, and read the old soak". The beta is released on the gates
   at its commit and on one read of the soak that has run on `kip` since 2026-10-31.

An accepted ADR is immutable, so the line moves by a new one. Until it does,
`/next-task` and [Where is Cavalry, and what is left before the
beta?](../explanation/where-cavalry-is-and-what-is-left.md) hand out features that
were cut.

## Decision

The finish line stays version 0.1.0, published as a beta, for ADR 0138's beta user: a
team that would otherwise run another product, on a network it trusts, in a place
where a fault costs time and not money. The beta ships the cluster's failover that is
on `master`: a leader whose process or host is lost is replaced in about 11 s, a
heartbeat timeout of 10 s and then an election of under 1 s. It does not ship the rest
of ADR 0138's second milestone, nor the tools that a user from that product reaches
for first. The README's status paragraph names each thing the beta does not have, and
the README and the cluster's pages give each limit's workaround where there is one:
for a container whose `/dev/shm` cannot hold a `cavalry:ipc` log of 192 MiB, a larger
`/dev/shm` or another `--dir` (work item 370). The beta is proved by the gates at its
commit, the heavy tests on `kip` and `just pre-release` on a Mac
(`docs/how-to/check-a-commit-before-a-release.md`), and by one read of the old soak.
No release candidate is published: work item 491's dry run, which builds every
artefact and stops before the publish, is the rehearsal.

### The nine conditions, for 0.1.0

| Condition of ADR 0138 | What 0.1.0 holds |
| --- | --- |
| 1. Installed, not cloned | **As written, but for where its proof runs.** Every package and binary of ADR 0138's condition 1 ships, the macOS ones included, and the book is at a URL with every error's and `doctor` finding's anchor there. The proof runs on CI's Linux runner at the release's commit, in `just pre-release` on a Mac (ADRs 0182 and 0183), and in the release workflow's own builds, and not on both hosted runners. |
| 2. What a user who comes from another product reaches for first is there, or is named as absent | **Not held by 0.1.0.** There: a service's timers and its snapshot in each of the six languages. Absent, and named so in the README's status paragraph by 0.1.0, which work item 370 writes: a whole message handed to a subscriber that was sent in fragments, a list and a description of recordings, `cavalry counters`, more than 10 sessions, a session message longer than one frame, a term length on `cavalry:ipc`, and the page for the reader who comes from that product with its generated reference of channel parameters. |
| 3. Nothing known lies about delivery | **In a smaller form.** No open work item or issue is an invariant-1 defect. Issues 17, 14 and 16 are closed, and work items 506, 509 and 496 are in Done (work item 368, its scope of 2026-12-13). Issue 238 is closed (work item 492), and so is issue 245, the hang that work item 338 closed (ADRs 0171, 0176 and 0177). Not held: issues 252 and 274, each a failure seen once, stay open and are not the release's; work items 279, 283, 285 and 334 follow the beta. |
| 4. The frozen surfaces are named, and an upgrade across them has run | **In a smaller form.** The release ADR names the version of every `spec/` page and freezes the C ABI's (work item 490), and a client meets a driver it cannot work with as an error (work item 487). In place of a run from a candidate to 0.1.0, the upgrade gates run at the release's commit as they run on every pull request: a cluster upgraded one member at a time from the last tree of the cluster protocol's version before, and the log directories that Brigade's servers' trees wrote opened in place. A client against a driver of the other version follows the beta. |
| 5. Honest and explainable to a stranger | **In a smaller form.** The README's status paragraph, `SECURITY.md` and the how-to for reporting a problem ship. The generated page of the release's own latency numbers follows the beta; the status paragraph says that 0.1.0 makes no claim against another product's numbers. |
| 6. No fault is left to an operator's rule where a check can hold it | **In a smaller form.** A power loss, a lost log directory, a truncation that faulted midway and a second consensus module on one log directory are each held by a test and named by `doctor` (feature 3; ADRs 0143, 0144, 0145, 0148, 0152). Members started with different members strings (ADR 0134), and one member id run on two hosts with different logs (work item 470), stay an operator's rule, and their checks follow the beta. The members string's rules are stated in `spec/cluster.md`, "Changing a standby's mark", with `docs/how-to/promote-a-standby.md` as the procedure that keeps them, and in step 1 of `docs/how-to/run-a-cluster.md`: every member is given the same string. The member id's rule is stated in the prerequisites of `docs/how-to/run-a-cluster.md`, written with this decision: each member id runs on one host at a time, and a member that has run on another host is not started again on the log directory of the host before. Before 0.1.0, as feature 3's part that is left, work item 470 states the same rule in `spec/cluster.md`, "A member's start", with its ADR, 0173. It also adds a line to `docs/how-to/promote-a-standby.md`, "Replace a lost voter with a standby", beside that section's rule that the lost member does not run. |
| 7. A leader that stops, in any way, is replaced within a stated bound | **Not held by 0.1.0.** A leader whose process ends or whose host is lost is replaced in about 11 s, and its sessions follow the next leader in each of the six languages. A leader stopped on purpose, one whose consensus module is silent while its driver runs, one whose service is gone and one whose recorder cannot sync have no bound that `spec/cluster.md` states and no test that holds one. The fault suite over `cavalry run` processes, and what a client is told about a message in flight, follow the beta. |
| 8. Redundancy is restored while the cluster runs, and the cluster runs for days | **Not held by 0.1.0.** A standby is promoted by restarts (ADR 0134), and `cavalry snapshot` asks the leader for a snapshot (ADR 0147). A start from a peer's snapshot, a lost member replaced on a new host, a purge while a member runs, a command that shows a cluster, the job across three hosts and the candidate's soak are not. What a run of weeks shows is the old soak's: one driver recording on `kip` since 2026-10-31, read once and ended cleanly (work item 525). |
| 9. What Brigade's server runs is a gate here, and the release carries its data | **In a smaller form.** The feed's shape is a test in `just test`, the log directories of 620a2e29 and d265af82 open in place in `just conformance`, and Brigade's server suite against `master` is green at the release's commit. After the publish, Brigade's server is built once from the published crates, beside `just quickstart` from the published artefacts (work item 371). That build is a trial here. Moving the server's own dependency to the published version is a change for Brigade's team, not Cavalry's. The server of AppShapes' own team does not run a candidate through a soak week. The notice to the owner at the release says which of conditions 6 to 8 hold and which do not. It does not say that the cluster is ready for the server's second node: that notice, which work item 312 asks for, waits on conditions 7 and 8. |

### The twelve features, for 0.1.0

| # | Feature of ADR 0138 | Work item | For 0.1.0 |
| --- | --- | --- | --- |
| 1 | Run the latency gate each night as a coarse check | 361 | Done on 2026-11-21 |
| 2 | Hold what Brigade's server runs | 362 | Done on 2026-11-22 |
| 3 | Hold invariant 1 through the faults that an operator's rule holds today | 363 | Stays whole, and takes in one part that is not done: work item 470's statement of condition 6's rule of one member id on one host, in `spec/cluster.md` and in `docs/how-to/promote-a-standby.md`. This decision places that statement in feature 3, the feature of the faults that an operator's rule holds. Its other parts are in Done. It closes when that statement has landed and its own "Done when" holds |
| 4 | Replace a leader however it stops | 364 | Follows the beta, with work items 280, 343 and 355 |
| 5 | Restore a cluster's redundancy while it runs | 365 | Follows the beta |
| 6 | Finish the service and the session in every language | 366 | Ten of its fifteen parts are in Done. Work item 325's fault, a Python handler's integer that does not fit 32 bits, is closed on `master`: since work item 460 the Python client's trampoline holds the action a service's handler returned to an int32 and treats one outside it as no action (ADR 0162). The rest follows the beta: more than 10 sessions, a session message longer than one frame, work item 322, a session's refusal of a message that is too long, which still gives a Rust caller the frame's lengths and not the message's, and the cluster round of `just conformance` that ends the leader |
| 7 | Give a user who comes from another product what they reach for first | 367 | Follows the beta, with work item 478 |
| 8 | Clear the debts a beta user would meet | 368 | Stays as its scope of 2026-12-13 names it: issues 17, 14 and 16, work items 506, 509 and 496 |
| 9 | Prove the cluster under faults, on one host and across three | 232 | Follows the beta |
| 10 | Freeze the surfaces and package the release | 369 | Stays whole. Its release ADR, work item 490, waits for no feature of the C ABI |
| 11 | Write for the stranger who comes from another product | 370 | Stays in part: the install page, the book at a URL with its anchors, `SECURITY.md`, the how-to for reporting a problem, the README's status paragraph and `cavalry-control`'s description |
| 12 | Cut the candidate, soak it, and release 0.1.0 | 371 | Stays in part: the changelog's fold, the version's heading, the tag, `just quickstart` from the published artefacts, one build of Brigade's server from the published crates, the release's commit checked as `docs/how-to/check-a-commit-before-a-release.md` says, Brigade's server suite green at it, and the notice to the owner of which conditions hold. Work item 525, one read of the old soak, stands in for the candidate's soak |

The order is short. Feature 3 is first in the order of work, since a defect of
invariant 1 blocks a release. Its part that is left, work item 470's statement,
changes `spec/cluster.md`, so it comes before the release ADR, work item 490, which
names the version of every `spec/` page (condition 4). Feature 8 fits anywhere, but
issues 14 and 16 change `spec/client-protocol.md`, so they come before the release ADR
as well. Feature 10 comes before feature 11, which names the packages' pages. Feature
12 waits for all, and for work item 525. ADR 0138's order across chains, feature 2's
gate before work item 287, is kept and is done; its other, feature 10's freeze after
features 6 and 7, goes with them.

### Left for after the beta

Each line is a promise of an Accepted ADR, or a part that the owner's rulings or the
release team's cut moved after the line. A later slice's ADR takes them up.

- A leader replaced however it stops, each way within a bound that `spec/cluster.md`
  states, and `doctor`'s findings for a member that holds the leader's log back and
  for one whose own read waits for its live recording (ADR 0138, feature 4).
- The bound within which a stopped leader is replaced, with a member that withholds
  its vote named beside it (ADR 0145).
- A follower that waits for its leader's log image by the log session id, as
  `spec/cluster.md`'s state 15, follower log await, says. The module on `master` takes
  the first image on its subscription, so a follower that is given a still-lingering
  image of a term its leader gave up waits out the leader heartbeat timeout, 10 s, and
  fails its election, and the cluster recovers by itself. The fix lands together with
  a follower that holds an election when its told recording stops while its image
  stands (work items 510 and 528).
- A leader with no working service beside it giving the lead up, and `doctor` then
  reading the member's own sign of it (ADR 0151; ADR 0167, Revisit).
- A start from a peer's snapshot, a lost member replaced on a new host, members that
  tell each other the voters their strings name, a purge while a member runs, and a
  command that shows a cluster (ADR 0138, feature 5; ADRs 0145 and 0152).
- The check that one member id does not run on two hosts with different logs, its
  counter and its `doctor` finding (work item 470). Work item 470's statement of the
  rule is not on this list: it is feature 3's, before 0.1.0.
- More than 10 sessions, a session message longer than one frame, a session's
  refusal of a message that is too long that gives a Rust caller the message's
  lengths and not the frame's (work item 322), and the cluster round of `just
  conformance` that ends the leader while each client has messages in flight, with
  what a client is told about a message that was in flight (ADR 0138, feature 6 and
  condition 7).
- A whole message handed to a subscriber, a list and a description of recordings,
  `cavalry counters`, an `alias` on any channel and a refusal of each channel key of
  another product that names its page (ADR 0138, feature 7).
- A term length on `cavalry:ipc` (ADR 0168, which placed it next).
- The fault suite over `cavalry run` processes, and the job `cluster (hosts)` across
  three hosts (ADR 0138, feature 9).
- The page for the reader who comes from another product, the generated reference
  pages for the channel parameters and the command line, the generated latency page,
  and the how-to for a container (ADR 0138, feature 11).
- A soak of the candidate, three members for seven days with a fault each day, and the
  server of AppShapes' own team on the candidate (ADR 0138, feature 12 and condition
  9).
- The notice to the owner that the cluster is ready for Brigade's server's second
  node, once conditions 7 and 8 hold (ADR 0138, condition 9; work item 312).
- The cause of issues 252 and 274 and of work item 334, each a test that failed with
  no cause found yet, found or bounded; and work items 279, 283 and 285, which ADR
  0138 named among the known defects that a user would meet first (ADR 0138, feature
  8 and condition 3).
- A client against a driver of the other version in `conformance/upgrade/` (ADR 0138,
  condition 4).
- The division of `cavalry-ffi`'s allocation test, so that its windows on one driver
  run for every pull request again (ADR 0183, Consequences).

ADR 0138's list of what is out stays out, and its recommended order after the line
stands: the slice that measures Cavalry against another product, then wire
encryption.

## Alternatives considered

Each alternative below is an option that the leader session put to the owner on
2026-12-13 and that the owner did not choose. Work item 562 has each question and each
option word for word. The estimates of time are the leader session's own, labelled so
when they were put, and are not measurements. The first question, the review loop, is
work item 561's.

- **Version 1.0.0.** The leader session's recommendation, and the version the owner's
  instruction named. The wire protocol, the on-disk log format and the C ABI would be
  frozen under a 1.x promise, so later changes to them must be additions that older
  clients and logs survive. Lost: the owner chose 0.1.0. ADR 0138's reason stands, for
  the second time: 0.1.0 says what is true, that a surface can still move with a
  version and a tested upgrade.
- **Version 1.0.0 after a release candidate.** 1.0.0-rc.1 published to every
  registry, the README's path run from the published packages, then 1.0.0 from the
  same commit: one more publishing round, which catches a packaging mistake before the
  number is used. Lost with 1.0.0. Work item 491's dry run builds every artefact and
  stops before the publish, which is the part of that rehearsal that needs no
  registry.
- **Keep feature 4 only.** Several pull requests in the consensus module and
  `spec/cluster.md`, with an ADR and a minor version of the cluster protocol: one to
  two weeks of one worker, by the leader's estimate. Lost.
- **Keep feature 5 only.** New replication of snapshot recordings, a how-to run by a
  test, and two commands: one to two weeks of one worker, by the leader's estimate.
  Lost.
- **Keep both, ADR 0138's conditions 7 and 8 as written.** Three to four weeks before
  the release work could finish, by the leader's estimate, and six work items that the
  release team had moved to its audit folder, and on which these features rest, come
  back: 458, 406, 420, 466, 512 and 528. Lost.
- **A term length on `cavalry:ipc` before the beta (work item 478).** One change to
  the channel grammar and the driver, with its ADR and its conformance test: a few
  days, by the leader's estimate, the smallest of the three. It removes a failure a
  new user meets at once: each `cavalry:ipc` log is 192 MiB, so a cluster's service
  does not fit a container's default 64 MiB `/dev/shm`. Lost: the beta states the
  limit and its workaround instead, a larger `/dev/shm` or another `--dir`.
- **The session limits before the beta (the rest of work item 366).** More than 10
  sessions and a session message longer than one frame move `spec/cluster.md` and the
  C ABI through all five clients: about a week of one worker, by the leader's
  estimate. Lost.
- **Reassembly, a list of recordings and `cavalry counters` before the beta (work item
  367).** Three additions through Rust, the C ABI and the five clients, each with its
  `spec/` text and its conformance test: one to two weeks of one worker, by the
  leader's estimate. Lost.
- **A short soak of the candidate.** The candidate run as three members on `kip` for
  48 hours with one leader killed, before the tag is published: two days of waiting
  and about a day of work, and `kip`'s nightly heavy run paused for those nights.
  Lost.
- **The short soak and the job across three hosts.** The job across `bench`, `grip`
  and `kip` built and green at the candidate as well. It needs the owner's hand on the
  hosts, and about a week of one worker by the leader's estimate. Lost.
- **All of ADR 0138's proof.** The fault suite over `cavalry run` processes, the job
  across three hosts each night, and the soak of seven days with a fault each day: two
  to three weeks by the leader's estimate, one of them the soak's wall-clock time.
  Lost.

## Evidence

None measured: a scope decision. What informed it: the owner's instruction and the
five rulings of 2026-12-13, given to the leader session of the release team and
recorded in the owner's chosen words on work item 562; the leader's scope comments of
the same day on work items 363, 368, 369, 370, 371, 470 and 525; the work items closed
into the release team's audit folder that day, among them 232, 280, 343, 355, 364,
365, 366, 367 and 478; and `master` at b7dd9d2, `ci` run 49111309714 green. The old
soak's week on `kip`, from its close-out of 2026-11-10: 6,048,000,000 messages sent
and received, 10,000 a second for 604,800 s, none behind, back-pressured or not
connected (work item 525).

## Consequences

Easier: the release waits on the work that is left of features 3, 8, 10, 11 and 12,
and on work item 525, where ADR 0138's line waited on twelve features and a week of
soak. What is left of feature 3 is work item 470's statement of the rule of one
member id on one host, before the release ADR. `/next-task` hands out none of the cut
features. The C ABI and the cluster protocol can be frozen without waiting for
features 6 and 7.

Harder: a beta user's cluster replaces a lost leader in about 11 s, and nothing more.
A leader stopped on purpose costs the same 11 s, a member lost after its peers purged
their logs cannot be replaced, and no test has crossed hosts or run a cluster for
days. A team that starts with the beta meets a handler of fragments, ten sessions and
no list of recordings in its first hour. The README must say so, and work item 370
owns that paragraph. Brigade's server waits for its second node until conditions 7
and 8 hold.

Revisit: when 0.1.0 is published, for ADR 0138's Revisit and the slice after the line,
which takes up "Left for after the beta"; when a beta user's report shows that a part
left after the line is needed before they can run, for the ADR that brings it back.

## References

- Work item 562 on the Brigade Board, which carried this decision; work items 361 to
  371, 232, 470, 478 and 525, which it places; work items 279, 283, 285, 312, 322 and
  334 and GitHub issues 252 and 274, which it leaves for after the beta; work item 325,
  whose fault work item 460 closed (ADR 0162); work item 561 and ADR 0184, the owner's
  first ruling
- [ADR 0138](0138-draw-the-finish-line-at-a-beta-and-build-it-sixth.md),
  the line this decision redraws in part
- ADR 0134, ADR 0143, ADR 0144, ADR 0145, ADR 0146, ADR 0147, ADR 0148, ADR 0149,
  ADR 0151, ADR 0152, ADR 0153, ADR 0154, ADR 0157, ADR 0162, ADR 0167, ADR 0168,
  ADR 0171, ADR 0176, ADR 0177, ADR 0182, ADR 0183
- [Where is Cavalry, and what is left before the beta?](../explanation/where-cavalry-is-and-what-is-left.md);
  `docs/how-to/check-a-commit-before-a-release.md`; `README.md`
