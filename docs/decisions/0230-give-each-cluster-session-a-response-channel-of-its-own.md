# 0230. Give each cluster session a response channel of its own, and say what keeps two streams apart

- **Status:** Accepted
- **Date:** 2027-01-02
- **Invariants affected:** 1, 6
- **Supersedes:** none

## Context

A reading of `spec/` on 2027-01-02 asked of each place that takes a stream, an image or a
replay: what does it compare, and what could a late or a foreign one do there? At some
places nothing is compared, or an id that two sources can share. The pages did not say so.
Unspecified behaviour is a bug in the specification.

One of them can deliver a wrong message today. No message that a cluster sends to a client
names the cluster. Each new cluster gives session ids from 0 and counts terms from 0. So
two sessions with two clusters on one response channel take each other's replies. The mend
is a field in the session messages, which changes the wire protocol, and is work item 915.
Until then only a rule for the user keeps a program out of it.

## Decision

**The pages say what is compared today, and set four rules that no code checks.**

The rules are new:

1. **A response channel is one session's own,** for as long as the cluster holds the
   session, and for the publication linger, 5 s, after it (`spec/cluster.md`, "Sessions";
   `spec/c-abi.md`; every client's text). It holds until the session messages name their
   session, which work item 915 is to bring.
2. **Every call of a cluster's service gets the client that made the service**
   (`spec/c-abi.md`; the Rust client's text). The five generated clients do so already.
3. **The snapshots beside a member are one program's** (`spec/cluster.md`, "Snapshots").
   The page had said that one service takes them. It now says that a different program must
   not.
4. **A cluster starts on empty log directories under addresses in use before only once no
   program that held a session of the old cluster has run for 20 s** (`spec/cluster.md`,
   "Sessions"; the how-to guides on running and on upgrading a cluster). Until then such a
   program can write into a new client's session.

The rest says what the code does, and sets nothing:

- **`spec/udp.md`, "The receiver":** the session id alone tells two senders apart. The
  source address is not compared.
- **`spec/client-protocol.md`, "start replay":** the receiving program of a replay over
  `cavalry:udp` is not told which image is the replay's or where the replay began.
- **`spec/cluster.md`, "Sessions":** what a connect's correlation id is, and who compares
  it.

No page's version moves, since no byte on the wire or on the disk changes.

## Alternatives considered

- **Wait for the field of work item 915.** A program could take a wrong reply until then,
  with nothing on any page to warn its author.
- **Refuse a second subscription on the egress stream of one endpoint, in the client or
  the driver.** That would hold the rule for two sessions of one driver at one time. It
  does not see a program that was killed and another that takes its port, and it is a
  change of source that the field makes unneeded.
- **Allow two sessions of one cluster on one channel,** since their ids differ. The rule
  would need a second sentence on when it does not hold. A session that is not polled also
  holds back the other's replies there.
- **Compare the source address in the receiver.** A sender behind an address translation
  that changes its port would lose its image. It is a change of the protocol, and not of
  its description.

## Evidence

All of it is by reading the code at the commit before this one. Nothing was run.

- The client's comparison: `crates/cavalry-client/src/cluster.rs`, `poll`. The leader's:
  `crates/cavalry-raft/src/sessions.rs`, `acting`, and its first session id, 0.
- The correlation id: `cluster.rs`, `connect`, and `crates/cavalry-shm/src/clock.rs`,
  `nano_time`.
- The receiver's key, `SessionKey`, and `on_data`, `on_setup` and `on_heartbeat`:
  `crates/cavalry-driver/src/receiver.rs`. The driver's session ids:
  `crates/cavalry-driver/src/conductor.rs`, `first_session_id` and `advance_session_id`.
- The service's client: `crates/cavalry-client/src/service.rs`, `poll_entries`.

## Consequences

- An author who reads the text of the connect call learns the rule there.
- A program that breaks a rule is not stopped, and no counter tells it.
- The change that brings the field of work item 915 takes rules 1 and 4 back from every
  text that has them: the two pages, the Rust client, the C header, the five clients and
  their READMEs.
- We would revisit this if a driver or a client came to check one of the four rules.

## References

- Work item 916, and work items 913 (the table of the reading) and 915 (the field).
- `spec/cluster.md`, "Sessions" and "Snapshots"; `spec/udp.md`, "The receiver";
  `spec/client-protocol.md`, "Commands"; `spec/c-abi.md`, "Functions".
- [Replay a recording into a subscription](../how-to/replay-a-recording.md)
