# Why Cavalry?

This page answers: what is Cavalry for, what does it promise, and why is it built the way
it is. It takes the place of the brief the project started from in October 2026, and it
says what Cavalry aims at. What works today, what does not yet, and what comes after the
first release, the console and Kubernetes among it, is in
[Where is Cavalry, and what is left before the beta?](where-cavalry-is-and-what-is-left.md)

## Answer

Cavalry is for a team that needs messages in order, kept, and fast, and that has nobody
to spare for running the thing that carries them. It promises *industry-leading low
latency, without the specialist expertise it usually takes*.

Two parts of that sentence pull against each other. Low latency comes from shared memory,
dedicated threads and no broker, and to run those well takes knowledge of the kernel, the
processor and the network. Cavalry takes that knowledge on itself. Its defaults are meant to be right, it detects what it can, and one command says
what is wrong when something is.

## Who it is for

- **A team that runs an ordered, durable event log** and needs it within a millisecond, on
  commodity cloud hosts or its own: telemetry from industry, robotics, game back ends,
  advertising exchanges, medical devices, defence, trading.
- **A team that has settled for a broker** and pays for it in latency, and in the
  reconciliation work that an ordered log with replay would have made unnecessary.
- **A team that must explain itself afterwards.** The question "what did this service
  see between 09:30:00.000 and 09:30:00.250" has an answer, because the log replays to
  the same state.

It is not for a team that wants a broker with topics, consumer groups and a schema
registry. No message passes through a central server.

## The promises

These are aims. Where a gate already holds one, the proof is named.

1. **A working system in ten minutes.** One program on each host, and defaults that are
   correct on a laptop and on a cloud host. The proof is the README's path, which CI runs
   (`just quickstart`).
2. **An explanation in place of a specialist.** `cavalry doctor` reads the counters and
   the host and says what is wrong and what to do: a processor governor, a shared memory
   size, a CPU limit. The proof is a test for each known fault.
3. **What production needs is in the open core.** Encryption between hosts, a standby,
   health and metrics are not add-ons. Encryption and the export of metrics are not built
   yet.
4. **The cloud and containers are ordinary places to run.** A driver under a CPU limit or
   short of shared memory degrades, and does not fall over. One publication reaches
   several hosts without multicast, which cloud networks do not carry.
5. **Every language is a first-class client.** Rust, Python, Node, Go, the JVM and .NET
   share one core. The proof is one conformance suite that every client passes.
6. **Its state can be read, and it is upgraded while it runs.** Every change of state has a counter. Mixed
   versions run during an upgrade, one host at a time.

## The design that carries them

**No broker, and shared memory.** One [driver](../glossary.md) on each host owns the
sockets. Clients map log buffers in shared memory. A publish is a write into a term buffer
and a commit, and shared memory and UDP have one API. On one host no process stands
between the publisher and the subscriber. Between hosts each host's driver sends and
receives, and there is no broker's hop. This shape is where the latency comes from.

**No copy and no allocation for a message.** The publisher claims a slice of the log
buffer, writes into it and commits it. The subscriber's handler reads the message where
it lies. Nothing is allocated for a message.

**The receiver drives recovery and flow control.** A receiver detects a gap and sends a
NAK, and the sender sends again from its own term buffer, so reliability costs no second
store. Status messages from the receivers limit the sender, and a named strategy decides
how a group of receivers treats a slow one.

**A published, versioned protocol.** The specification comes first and the code second.
It is published with the conformance suite, and a behaviour it does not state is a fault
in the specification.

**The log and the state machine are the point.** An ordered input log feeds a
deterministic state machine that Raft replicates. A service is rebuilt by replaying its
log, and fails over without losing a committed message. The same log in gives the same
state out. So the durable log and Raft are core parts and not a later phase.

**The tail, not the mean.** Every design decision is judged at p99.99 and at the maximum.
The benchmark harness is in the repository, writes HdrHistograms and names the hardware.
A mean is never quoted.

## Why Rust

- **No collector and no warm-up.** A runtime that collects garbage or compiles as it runs
  has pauses in its tail that its users then engineer around. In Rust a cold start is
  already the steady state.
- **Memory safety is something a team can show.** A daemon that runs all day, with a small
  and audited `unsafe` surface, is an easier conversation with a security team.
- **One core for every language.** An `extern "C"` ABI and a generated header give thin
  clients in Python, Node, .NET, the JVM and Go, each through its language's own way to
  call C. They share one implementation of the protocol, so their behaviour cannot drift.
- **The parts exist.** `zerocopy` for wire structures, `memmap2` for shared memory,
  io_uring and AF_XDP for the network, HdrHistogram and OpenTelemetry for measurement.

Rust is not the reason to choose Cavalry. It is how the reasons get built without a
collector in the way.

## Design rules for the core

- **The data plane is synchronous.** Dedicated, pinned threads with busy-spin, yield and
  backoff idle strategies. No `async` on the data plane; the control plane may use it, for
  the admin API, discovery and the export of metrics.
- **The unsafe code is in two crates.** Ring buffers shared between processes are `unsafe`
  by nature: `#[repr(C)]` layouts, explicit `Acquire` and `Release` atomics, a versioned
  header. They are in `cavalry-shm`, which is tested under `loom` and run under Miri
  where Miri can. The C ABI, `cavalry-ffi`, is the other crate. Every field another process can write is untrusted input, and is
  validated before use ([ADR 0010](../decisions/0010-validate-peer-written-shared-memory.md)).
- **No lock where a message passes.** Lock-free queues, 64-byte alignment on shared state,
  and a 128-byte slot for every field that one party writes and another reads in its hot
  loop ([ADR 0011](../decisions/0011-pad-peer-shared-fields-to-128-bytes.md)).
- **A stable ABI only at the C boundary.** Rust programs use the `cavalry` crate, under
  semantic versioning. Everything else goes through the C ABI. Release 0.1.0's promise
  holds both ([ADR 0195](../decisions/0195-freeze-0-1-0s-surfaces-state-what-0-1-x-promises-and-carry-the-linked-crates-notices.md)).
  A 0.1.x release moves the version of no `spec/` page, so of no wire format,
  shared-memory layout or on-disk format, nor the C ABI's. It breaks no public API of
  the `cavalry` crate or of a client. The nine crates and the five clients of a 0.1.x
  release are released together, at one version. A change that moves one of those
  versions, or breaks one of those APIs, is released as 0.2.0, with its upgrade rule in
  its own ADR.
- **Use what the kernel offers now.** io_uring for batched sends, AF_XDP to pass by the
  kernel's network stack, eBPF to observe, and the CPU limits of cgroup v2, so that a
  throttled container slows down in good order.
- **Measure the tail.** HdrHistogram at p50, p99, p99.99 and max, with the hardware named.

## What this costs

- **`async` pulls at everything.** Most of the Rust ecosystem assumes it. Holding the
  data plane synchronous is the decision that most determines the tail, and it has to be
  defended again with each dependency.
- **A buffer's lifetime across C is a convention.** The borrow checker does not see past
  the C ABI, so a program can use a claimed buffer after it gave it back. Debug builds
  poison a released buffer, which makes the misuse loud.
- **Defaults that are right are more work than settings.** Every setting needs a written
  reason why its default cannot be right, and a `doctor` check that fires when it is wrong.

## What stays open

The core is Apache-2.0, with no clause that changes its licence later. The standby and the
counters are in it, and encryption and the export of metrics will be. Design documents, the specification and the
method of every benchmark are in the repository. What may be sold beside it is a managed
control plane, long-term support, and features for audit and retention.

## Why the name

The cavalry is the fast unit of an army. "Send in the cavalry" means that help arrives
quickly and handles the situation, and that the people on the ground do not have to become
experts first. A charge is a formation, which fits ordered delivery, and mounted troops
were the first dispatch riders. The binary and the command are `cavalry`.

## Decisions behind this page

- [ADR 0007](../decisions/0007-build-ipc-pub-sub-first.md), what was built first and why.
- [ADR 0046](../decisions/0046-build-the-c-abi-and-the-clients-fourth.md), one core and
  its clients.
- [ADR 0052](../decisions/0052-build-raft-on-the-durable-log-fifth.md), Raft on the
  durable log.
- [ADR 0203](../decisions/0203-name-no-other-product-in-what-cavalry-publishes.md), why
  this page makes Cavalry's case without a comparison.
