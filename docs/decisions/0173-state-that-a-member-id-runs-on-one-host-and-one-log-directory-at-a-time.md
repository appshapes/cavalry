# 0173. State that a member id runs on one host and one log directory at a time

- **Status:** Accepted
- **Date:** 2026-12-14
- **Invariants affected:** 1, 6
- **Supersedes:** none

## Context

A member id is one member of a cluster: an integer of the members string, unique
within it (`spec/cluster.md`, "Members and streams"). Until now the spec said
nothing of what happens when two hosts are started as one member id. Work item 470
found, on 2026-11-25, that this can lose an entry the cluster committed. Pull request
378 then put the second run into the in-memory cluster and the binds into tests.

- **The bind decides which hosts can run a member id.** A member binds each endpoint
  of its line at the address its own host resolves the endpoint's host to, with a
  plain `UdpSocket::bind` and no option that lets a second socket share it
  (`cavalry-driver`, `ReceiveSocket::open`). A refused bind ends the start with the
  driver's error code 4. So on one host a member id runs once. A host that does not
  hold the address cannot bind it, by an address literal or by a host name that
  resolves to another host. Two hosts can both run the member id only when each
  holds the address there: a host name that each resolves to itself, through a hosts
  file or split DNS, or an address that moves from one host to the other.
- **Peers cannot tell the two runs apart.** A peer sends to the one address it
  resolved, so only the run that holds it follows, acknowledges and is asked for a
  vote. The other run hears nothing and canvasses on. A leader counts the
  acknowledgements of whichever run its messages reach as the member id's.
- **The loss.** A run on a new log directory takes its vote floor, catches up and
  clears it (ADR 0145), and its acknowledgements commit an entry that the other run's
  log lacks. The address then reaches the other run, left running or started again
  on its own log directory. That run holds a log, so it takes no floor and votes as
  any member does. Once the leader's host is gone, it and the third member are a
  quorum without the entry, and the leader they elect lacks it. The root is a run
  whose log is not empty and is older than what its member id acknowledged. An older
  copy of a member's log directory, from a backup, reaches the same root.

ADR 0187 drew the line of the first release, 0.1.0. Its condition 6 keeps this an
operator's rule for 0.1.0, with the check after the beta. That check is a log
directory's identity that the cluster records, which moves the cluster protocol and
the record of terms. Before 0.1.0, feature 3 states the rule in `spec/cluster.md`,
"A member's start", and in `docs/how-to/promote-a-standby.md`. ADR 0187 kept this
number, 0173, for that statement.

Two pages already state parts of the rule. The prerequisites of
`docs/how-to/run-a-cluster.md`, written with ADR 0187, hold the rule and the
binds. `spec/cluster.md`, "The log's recordings", names the one file that a member
writes by name in its driver's directory as an exception that only this rule holds
(ADR 0186; work item 509). That section points at the how-to for the rule.

## Decision

`spec/cluster.md`, "A member's start", states the rule once, as the operator's rule
of this version. A member id runs on one host and on one log directory at a time.
Once it has run on another log directory, it never starts on the one before again,
or on an older copy of it. An address that names it is not moved to a host whose
log directory for it is another.

The page says what each form of endpoint does at the bind, what peers do with two
runs, how the entry is lost, and the one sign `cavalry doctor` names:
`cluster.floor_answers_ignored` rising while `cluster.floor_answer` stays −1. It also
says that a member id run on two hosts one after the other may show no sign.

The other pages point at it and write no second wording:

- **`docs/how-to/run-a-cluster.md`, prerequisites:** keeps the operator's steps and
  the sign, and links the statement.
- **`docs/how-to/promote-a-standby.md`, "Replace a lost voter with a standby":**
  gains a paragraph beside its rule that the lost member does not run. A lost
  voter's member id started on another host instead is held by the same rule.
- **`spec/cluster.md`, "The log's recordings":** the exception of ADR 0186 now
  points at "A member's start".

A test in memory holds the loss.

No message, field, layout or behaviour of a member changes, so the page's version
stays 3. No counter and no `doctor` finding is added, and no code outside a test
changes.

## Alternatives considered

- **The check now.** This was the direction of the manager session on work item
  470, 2026-11-26. A log directory gets an identity when it is created, and the
  replicated log records the identity that each member id's acknowledgements come
  from. It closes the loss. It is also a new version of the cluster protocol and
  of the record of terms, an upgrade rule beside version 3, and answers to the
  seven questions that direction put, the first records of a new cluster among
  them. ADR 0187 moved it after the beta, in its "Left for after the beta", and
  this decision keeps it there.
- **A counter and a `doctor` finding for two runs heard at once.** A peer can see
  two sessions of consensus publications name one member id. The loss needs no
  concurrent runs, though: a member id run on two hosts one after the other loses
  the entry the same way. So the finding would name only some of the cases. It is
  code beside a statement that ADR 0187 asked to be a statement alone, and it
  follows the beta with the check.
- **A new version of `spec/cluster.md` for the statement.** A version tells a
  reader which messages and layouts to expect, and a member which peers it can run
  beside. The statement changes neither. Version 3 was amended once before with no
  version moved, by ADR 0174, which changed what a member does. This decision
  changes less than that.
- **The rule written in the how-to alone, as before.** A reader of the spec, the
  page that is the protocol, found nothing of the rule. "The log's recordings" had
  to cite a how-to for a rule its exception rests on. Two wordings drift.
- **The statement without the test.** The page would then claim a loss that no
  test on `master` shows. Pull request 378's tests stop at the commit on the second
  run. The schedule that loses the entry was a probe on that branch and never
  landed.

## Evidence

- **The binds** are held by `crates/cavalry-raft/tests/member_id_hosts.rs` (pull
  request 378, a heavy test):
  - `a_member_id_runs_once_on_one_host`: a second module on the first's driver is
    refused, and a member on a second driver finds its endpoint in use, error code
    4;
  - `a_member_whose_endpoints_are_another_hosts_is_refused_at_its_start`: an address
    of TEST-NET-1 is refused, error code 4, "assign requested address".
  - `crates/cavalry-raft/tests/log_directory.rs` holds the refusal of a second
    member on one log directory (ADR 0152).
- **What peers do with two runs** is held by
  `crates/cavalry-raft/tests/member_id_twice.rs`, in memory:
  - `a_run_without_its_member_ids_address_hears_nothing_and_canvasses_on`: it
    canvasses for 120 s and stands no candidacy;
  - `a_leader_counts_the_acknowledgements_of_the_run_the_address_reaches`: an entry
    is committed on the second run's acknowledgement, and the first run and the
    third member lack it.
- **The loss** is held by a new test in that file:
  `an_address_moved_back_to_a_run_whose_log_lacks_a_committed_entry_loses_the_entry`.
  After that commit, the address moves back to the first run, which is left running
  or started again on its log directory. The leader's host is gone, cut and halted.
  The leader elected next is the first run or the third member, and its log lacks
  the entry. This holds at seeds 7, 11 and 13, in both forms, six cases.
- **The test's first draft halted the leader without cutting it.** In the three
  cases where the first run was left running, the leader's driver still sent its
  log, and the first run, holding the address again, received the entry through its
  image and kept it. A leader whose host is gone sends nothing, as the probe of
  2026-11-26 had it. So the test cuts the leader as well.
- **The gates ran on a Mac:** `just lint`, `just test`, `just docs` and `just
  lint-docs` over CI's range.

## Consequences

- A reader of `spec/cluster.md` finds the rule where a member's start is specified,
  with each form of endpoint and the loss. The how-to keeps what an operator does,
  and the exception of "The log's recordings" rests on a rule stated in the spec.
- The loss is a test. When the check lands after the beta, that test is turned
  round, to a cluster that keeps the entry, and it fails without the check.
- Nothing is added to maintain beyond the test and the text.
- A cluster can still lose an entry when an operator breaks the rule, and
  `cavalry doctor` names a sign only while two runs are heard at once.
- Revisit when the check of work item 470 is built after the beta: it supersedes
  this decision's "the operator's rule" with a refusal, and moves the page's version.

## References

- Work item 470 on the Brigade Board: its brief, the trace of 2026-11-26, the
  manager session's direction and its correction, and the scope for 0.1.0 of
  2026-12-13.
- Work item 509 and its rulings of 2026-12-13: the exception of "The log's
  recordings" stands under this rule.
- ADR 0187: condition 6, and feature 3's last part.
- ADR 0145: a member on an empty log directory takes a vote floor.
- ADR 0152: the hold on a member's log directory.
- ADR 0163: the floor answer, and `cluster.floor_answers_ignored`.
- ADR 0174: version 3 amended with no version moved.
- ADR 0186: a member's file in its driver's directory.
- Pull request 378, squash 63a2a41.
- `spec/cluster.md`, "A member's start", "Members and streams" and "The log's
  recordings". `docs/how-to/run-a-cluster.md`, prerequisites.
  `docs/how-to/promote-a-standby.md`, "Replace a lost voter with a standby".
