# Cavalry

[![ci](https://github.com/appshapes/cavalry/actions/workflows/ci.yml/badge.svg)](https://github.com/appshapes/cavalry/actions/workflows/ci.yml)

Send in the cavalry. Aeron-class latency without Aeron-class expertise.

Cavalry is a brokerless, low-latency message transport with a durable log and Raft
replication, written in Rust. One daemon per host; clients map shared-memory log
buffers; IPC and UDP share one API. Encrypted, observable and highly available in the
open core, with first-class clients in every language.

**Status:** the five slices work, the cluster on one host so far, and nothing is
released yet. `cavalry run` starts a driver; a Rust client publishes and subscribes over shared memory on one
host and over UDP between hosts, on one API, with back-pressure returned to the
caller; the driver records a stream to the durable log and replays it; `cavalry
doctor` explains the driver from its counters; a C ABI over the client,
`cavalry-ffi`, carries the same API to Python, Node, Go, the JVM and .NET, each client
generated from the header and run against a driver by `just conformance`; three
drivers, each started as a member, form a cluster over Raft: they elect a leader,
replicate one log, serve sessions and services in the six languages, catch a member
up, take snapshots, run a standby and upgrade one member at a time, gated on one
host's loopback; the ten-minute path below runs in CI on Linux for every commit and
on macOS each week, and the
latency gate runs each night on two dedicated hosts and across the cable between
them, as a coarse check. Not yet:
a release on any registry, a cluster gated across hosts, wire encryption and
authentication, an export of metrics, a console and discovery. The first release is
a beta, version 0.1.0, and
[what is left before it](docs/explanation/where-cavalry-is-and-what-is-left.md) is
what ADR 0187 keeps of ADR 0138's twelve features
([ADR 0007](docs/decisions/0007-build-ipc-pub-sub-first.md),
[ADR 0023](docs/decisions/0023-build-the-durable-log-second.md),
[ADR 0039](docs/decisions/0039-build-udp-between-hosts-third.md),
[ADR 0046](docs/decisions/0046-build-the-c-abi-and-the-clients-fourth.md),
[ADR 0052](docs/decisions/0052-build-raft-on-the-durable-log-fifth.md),
[ADR 0138](docs/decisions/0138-draw-the-finish-line-at-a-beta-that-is-an-alternative-to-aeron-and-build-it-sixth.md),
[ADR 0187](docs/decisions/0187-redraw-the-betas-finish-line-at-what-the-first-release-must-have.md)).

## Start here

| If you want to | Read |
| --- | --- |
| Understand why Cavalry exists and what it must beat | [`docs/explanation/why-cavalry.md`](docs/explanation/why-cavalry.md) |
| Know what works today, and what is left before the beta | [`docs/explanation/where-cavalry-is-and-what-is-left.md`](docs/explanation/where-cavalry-is-and-what-is-left.md) |
| Work on the code, human or agent | [`CLAUDE.md`](CLAUDE.md), the invariants and gates |
| Know what a word means | [`docs/glossary.md`](docs/glossary.md) |
| Know what each crate does and must never do | [`crates/*/README.md`](crates/) |
| Know why something was decided | [`docs/decisions/`](docs/decisions/) |
| Write documentation | [`.claude/rules/docs.md`](.claude/rules/docs.md) |
| Ask the agent to make a change | [`docs/how-to/ask-the-agent.md`](docs/how-to/ask-the-agent.md) |
| Implement a feature, from work item to commit | [`docs/how-to/implement-a-feature.md`](docs/how-to/implement-a-feature.md) |
| Publish and subscribe, in ten minutes | [`docs/tutorials/publish-and-subscribe.md`](docs/tutorials/publish-and-subscribe.md) |
| Run a cluster of three members with a service and a client, in ten minutes | [`docs/tutorials/run-a-cluster.md`](docs/tutorials/run-a-cluster.md) |
| Get the week's changes by email, or send them | [`docs/how-to/send-the-release-notes.md`](docs/how-to/send-the-release-notes.md) |
| Read the documentation as a book | `just docs`, then open `target/book/index.html` |

## The ten-minute path

Six commands, from a checkout, on a laptop or a cloud VM; `just quickstart` runs the
same six in CI, on Linux for every commit and on macOS each week, and
[the tutorial](docs/tutorials/publish-and-subscribe.md) says what each one shows.

```sh
cargo build --release -p cavalry --bin cavalry --example quickstart
target/release/cavalry run &            # one driver per host; Ctrl-C or SIGTERM stops it
target/release/examples/quickstart      # records the stream, publishes 1,000 messages and reads them back, then the same over UDP
target/release/cavalry replay --recording 0 --from 0 | tail -2   # the id the program printed; the last message and the summary
target/release/cavalry doctor           # explains the driver from its counters; exit 0
kill -TERM %1                           # the driver closes and leaves its directory for doctor
```

The program is [`crates/cavalry/examples/quickstart.rs`](crates/cavalry/examples/quickstart.rs),
a page with `cavalry::Cavalry`: connect, add a subscription and a publication on
a stream, start a recording of the stream, claim a frame and write in place, poll the
subscription, every message once and in order, wait until the recorder has written up
to the publication's position, stop the recording; then add a subscription and a
publication on `cavalry:udp?endpoint=127.0.0.1:40123`, the same stream over UDP on this
host, and publish and read the 1,000 messages again through the driver's sender and
receiver, with nothing in the program changed but the channel. The replay plays the
recording back from the durable log and prints each message's position and body. No
configuration: the driver's directory is `/dev/shm/cavalry-<user>` on Linux and
under the temporary directory elsewhere, and `CAVALRY_DIR` moves it
([configuration](docs/reference/config.md)).

## License

Apache-2.0, with no relicensing clause. See [`LICENSE`](LICENSE).
[`THIRD-PARTY-NOTICES.txt`](THIRD-PARTY-NOTICES.txt) holds the notices of the code
Cavalry's native library and driver are built from, which the Python, Node, .NET and
Java packages and the Go module's release tag carry ([ADR 0195](docs/decisions/0195-freeze-0-1-0s-surfaces-state-what-0-1-x-promises-and-carry-the-linked-crates-notices.md)).
