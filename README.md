# Cavalry

[![ci](https://github.com/appshapes/cavalry/actions/workflows/ci.yml/badge.svg)](https://github.com/appshapes/cavalry/actions/workflows/ci.yml)

Send in the cavalry. Industry-leading low latency, without the specialist
expertise it usually takes.

Cavalry is a brokerless, low-latency message transport with a durable log and Raft
replication, written in Rust. One daemon per host; clients map shared-memory log
buffers; IPC and UDP share one API. Encrypted, observable and highly available in the
open core, with first-class clients in every language.

**Status:** the first release is a beta, version 0.1.0. The five slices work, the
cluster on one host so far. `cavalry run` starts a driver; a Rust client publishes and
subscribes over shared memory on one host and over UDP between hosts, on one API, with
back-pressure returned to the caller; the driver records a stream to the durable log and
replays it; `cavalry doctor` explains the driver from its counters; a C ABI over the
client, `cavalry-ffi`, carries the same API to Python, Node, Go, the JVM and .NET, each
client generated from the header and run against a driver by `just conformance`; three
drivers, each started as a member, form a cluster over Raft: they elect a leader,
replicate one log, serve sessions and services in the six languages, catch a member up,
take snapshots, run a standby and upgrade one member at a time, gated on one host's
loopback; the ten-minute path below runs in CI on Linux for every commit and on macOS
each week, and the latency gate runs each night on two dedicated hosts and across the
cable between them, as a coarse check. Not yet: a cluster gated across hosts, wire
encryption and authentication, an export of metrics, a console and discovery.
[What the first release holds and what follows it](docs/explanation/where-cavalry-is-and-what-is-left.md)
is what ADR 0187 keeps of ADR 0138's twelve features
([ADR 0007](docs/decisions/0007-build-ipc-pub-sub-first.md),
[ADR 0023](docs/decisions/0023-build-the-durable-log-second.md),
[ADR 0039](docs/decisions/0039-build-udp-between-hosts-third.md),
[ADR 0046](docs/decisions/0046-build-the-c-abi-and-the-clients-fourth.md),
[ADR 0052](docs/decisions/0052-build-raft-on-the-durable-log-fifth.md),
[ADR 0138](docs/decisions/0138-draw-the-finish-line-at-a-beta-and-build-it-sixth.md),
[ADR 0187](docs/decisions/0187-redraw-the-betas-finish-line-at-what-the-first-release-must-have.md)).

**What 0.1.0 does not have.** The paragraph under the title says what Cavalry is for,
and 0.1.0 does not keep all of it:

- **The transport is neither encrypted nor authenticated.** A process that reaches a
  host's UDP port can send to a subscriber there, and one on the path can read what a
  publication sends. On the host, the driver makes its directory and files with the
  modes the user's umask leaves: under the common umask 022, every user of a Linux
  host can read every stream in `/dev/shm/cavalry-<user>`. On macOS the default
  directory is in the user's own `$TMPDIR`, which only that user can read. Run 0.1.0
  on a network and hosts you trust.
- **A cluster is not highly available in every way.** A leader whose process ends or
  whose host is lost is replaced in about 11 s, and later when a follower that the
  quorum needs still has to catch up. When the old leader is back about 10 s after it
  stopped, as the others begin to vote, the cluster can go without a leader for a minute
  or longer. A leader stopped any other way, on purpose among them, has no stated bound.
  A cluster of one member commits nothing: run three. [Known limits of a
  cluster](docs/explanation/where-cavalry-is-and-what-is-left.md#known-limits-of-a-cluster)
  has these cases and more, and a link to what to do. A leader whose log directory has
  no room stays leader, and the cluster commits nothing until you stop that member;
  nothing committed is lost, and `cavalry doctor` on that member reports
  `recording-write-failed`. Nothing makes a member's log shorter, and it grows
  until the disk is full: plan the disk for it, and [move a member to a larger one in
  time](docs/how-to/run-a-cluster.md#free-room-on-a-members-disk). A lost voter is replaced only by a standby that already
  runs, when the members are started again with a new members string, and not by a new
  member on a new host ([ADR
  0187](docs/decisions/0187-redraw-the-betas-finish-line-at-what-the-first-release-must-have.md),
  conditions 7 and 8, and its "Left for after the beta").
- **No latency comparison.** 0.1.0 publishes no measurement of its latency beside
  another transport's. The nightly gate measures Cavalry against its own baseline
  ([ADR 0139](docs/decisions/0139-run-the-latency-gate-each-night-as-a-coarse-check.md)).
- **What a program may need, and 0.1.0 lacks**
  ([ADR 0187](docs/decisions/0187-redraw-the-betas-finish-line-at-what-the-first-release-must-have.md), condition 2):
  a whole message handed to a subscriber when it was sent in fragments; a list and a
  description of recordings; `cavalry counters`; more than 10 sessions of a cluster; a
  session message longer than one frame; a term length on `cavalry:ipc`; and a
  reference of the channel parameters.
- **What 0.1.0 does not hold of its own promise** is in
  [ADR 0195, "What 0.1.0 does not hold"](docs/decisions/0195-freeze-0-1-0s-surfaces-state-what-0-1-x-promises-and-carry-the-linked-crates-notices.md#what-010-does-not-hold).

## Start here

| If you want to | Read |
| --- | --- |
| Understand why Cavalry exists, what it promises and why it is built so | [`docs/explanation/why-cavalry.md`](docs/explanation/why-cavalry.md) |
| Know what works today, and what is left before the beta | [`docs/explanation/where-cavalry-is-and-what-is-left.md`](docs/explanation/where-cavalry-is-and-what-is-left.md) |
| Install the driver and a client, without a checkout | [`docs/how-to/install-cavalry.md`](docs/how-to/install-cavalry.md) |
| Report a problem, with what its reader needs | [`docs/how-to/report-a-problem.md`](docs/how-to/report-a-problem.md) |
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

Six commands, from a checkout, on a laptop or a cloud VM. Without a Rust toolchain, the
path [without Rust](#without-rust) below takes the driver from a release file.
`just quickstart` runs both in CI, on Linux for every commit and on macOS each week, and
[the tutorial](docs/tutorials/publish-and-subscribe.md) says what each of the six shows.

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

### Without Rust

The same driver from a release file, and a program of the Python client from its
package: no checkout, no `cargo`. It needs Python 3.9 or later with its `venv` module,
which Debian and Ubuntu install as the package `python3-venv`. On Linux it needs x86-64
and glibc 2.28 or later, and on macOS, Apple silicon and macOS 11 or later. `v` is the
release to install. Set `t` to `x86_64-unknown-linux-gnu` on Linux or
`aarch64-apple-darwin` on macOS. The block downloads the release file and its SHA-256,
and checks the one against the other with `sha256sum`, or with `shasum` on a system that
lacks `sha256sum`. It unpacks the file into `cavalry-$v-$t/`, which holds `cavalry`,
`LICENSE`, `THIRD-PARTY-NOTICES.txt` and a `README.md`, starts the driver in the
background, installs the Python client into an environment of its own, runs its
program, asks `cavalry doctor` about the driver, which exits 0, and stops the driver:

```sh
v=0.1.0 t=x86_64-unknown-linux-gnu
curl -fLO https://github.com/appshapes/cavalry/releases/download/v$v/cavalry-$v-$t.tar.gz
curl -fLO https://github.com/appshapes/cavalry/releases/download/v$v/cavalry-$v-$t.tar.gz.sha256
if command -v sha256sum >/dev/null; then sha256sum -c cavalry-$v-$t.tar.gz.sha256; else shasum -a 256 -c cavalry-$v-$t.tar.gz.sha256; fi
tar -xzf cavalry-$v-$t.tar.gz
cavalry-$v-$t/cavalry run &
python3 -m venv cavalry-venv && cavalry-venv/bin/python -m pip install cavalry-client==$v
cavalry-venv/bin/python - <<'PY'
import cavalry

with cavalry.Client() as client:                              # the driver at CAVALRY_DIR, or its default
    subscription = client.add_subscription("cavalry:ipc", 1001)
    publication = client.add_publication("cavalry:ipc", 1001)
    received = []

    def on_fragment(body, header):                            # body: a memoryview into the log, for the call
        received.append(int.from_bytes(body[:4], "little"))

    sent = 0
    while sent < 1000:
        result = publication.try_claim(32)                    # the position after the frame, or a code below 0
        if result < 0:
            subscription.poll(on_fragment, 10)                # back-pressured or not yet connected: drain, retry
            continue
        publication.claim[:4] = sent.to_bytes(4, "little")    # write into the log
        publication.commit()
        sent += 1
    while len(received) < 1000:
        subscription.poll(on_fragment, 10)
    assert received == list(range(1000)), "every message once, in order"
    print(f"{len(received)} messages over cavalry:ipc, position {publication.position()}")
PY
cavalry-$v-$t/cavalry doctor
kill -TERM $!
```

The check prints the file's name and `OK`, and the program prints `1000 messages over
cavalry:ipc, position 64000`. It is the Python
client's example ([`clients/python/README.md`](clients/python/README.md#example)). A
client of any language works with this driver, and each client's README says how to
install its package. A client's package does not hold the driver: one driver serves
every client on a host ([ADR 0196](docs/decisions/0196-ship-the-driver-as-one-release-file-for-each-platform.md)).

The program above does not look at what `poll` returns, because its publisher is open in
the same process. Across hosts a program looks: a `poll` of −1 is a report, such as a
publisher whose host went away, and
[the client's README](clients/python/README.md#when-an-image-goes) says how to read it.

The first release is 0.1.0. Each release attaches the two release files and their
`.sha256` files to its GitHub Release. Before a release, `just quickstart` runs
this path from a release file and a wheel it builds from the checkout, in the places the
two downloads would put them, with `cargo`, `rustc` and `rustup` made to answer as
commands that are not installed.

On macOS, a web browser marks the file it downloads as quarantined, and macOS may then
refuse to run the `cavalry` binary from it, which Apple has not notarized. `curl`, as
above, sets no such mark. For a file downloaded in a browser, remove the mark from the
unpacked binary: `xattr -d com.apple.quarantine cavalry-$v-$t/cavalry`.

## License

Apache-2.0, with no relicensing clause. See [`LICENSE`](LICENSE).
[`THIRD-PARTY-NOTICES.txt`](THIRD-PARTY-NOTICES.txt) holds the notices of the code
Cavalry's native library and driver are built from, which the Python, Node, .NET and
Java packages and the Go module's release tag carry ([ADR 0195](docs/decisions/0195-freeze-0-1-0s-surfaces-state-what-0-1-x-promises-and-carry-the-linked-crates-notices.md)).
