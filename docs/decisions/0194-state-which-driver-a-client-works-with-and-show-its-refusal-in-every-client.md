# 0194. State which driver a client works with, and show its refusal in every client

- **Status:** Accepted
- **Date:** 2026-12-14
- **Invariants affected:** 3, 6
- **Supersedes:** none. Adds "Which driver a client works with" to
  `spec/client-protocol.md`, "The driver directory", within version 11, and a
  paragraph to `spec/c-abi.md`, "Versions and what a reader rejects", within version
  8. No file, field, byte, command, event, error code or message changes, and a
  client meets nothing new.

## Context

ADR 0187 holds condition 4 of ADR 0138 for release 0.1.0 in a smaller form: the
release ADR names the version of every `spec/` page (work item 490), and "a client
meets a driver it cannot work with as an error" (work item 487). A client against a
driver of the other version, run as an upgrade, follows the beta.

Work item 487's brief said that nothing tells a client what to read to know the
driver's version. That stopped being true with ADR 0179. Since then a client reads the
version of each of the driver's three files as it attaches, the command ring's, the
broadcast buffer's and the counters file's, before it makes its lock file or sends a
command, and refuses a file of another version with `version` (`spec/command-ring.md`,
`spec/broadcast-buffer.md` and `spec/counters-file.md`, each "What a reader rejects").
The counters file's message gives both versions, says which of the two programs is the
older build, and says to stop the driver and every client of it and start them from
one build, the driver first (`cavalry-shm`, `CountersError::Version`). Through the C
ABI the refusal is `cavalry_init`'s −1 with `CAVALRY_ERR_COUNTERS`, 109, and the
core's message as `cavalry_errmsg` gives it (`cavalry-ffi`, `error.rs`). What was
missing was a statement of this in one place in `spec/`, a statement of which pairs
are supported, and a test that shows the refusal reaching each of the five generated
clients in its own error form. Only the Rust client had one
(`crates/cavalry-client/tests/stray_store.rs`,
`a_client_refuses_an_older_drivers_counters_file_before_it_sends_a_command`).

A test of the refusal needs a driver that runs. A client opens the command ring and
loads its consumer heartbeat before it opens the counters file
(`spec/client-protocol.md`, the attach order). So a directory that holds a counters
file and no command ring is refused as no driver, `CAVALRY_ERR_NOT_FOUND`, and one
whose ring holds −1 or a heartbeat older than the driver timeout is refused as a
driver that has gone, `CAVALRY_ERR_DRIVER_GONE`. In each case the counters file's
version is never read.

## Decision

`spec/client-protocol.md` gets a subsection, "Which driver a client works with", at
the end of "The driver directory". It says that a client attaches to a driver only
when each of the driver's three files is of the version the client reads. It says
that the client reads the three versions as it attaches, before its lock file and its
first command, and that each refusal reaches a client of the C ABI as
`cavalry_init`'s −1 with the file's error code and the core's message. It says that
the C ABI's version is between a package and its library and says nothing of the
driver. And it says which pairs Cavalry supports: a release's clients and that
release's driver. For 0.1.0 that is one pair, the clients and the driver of 0.1.0. A
client and a driver of two releases are not supported, even where the three versions
agree and the client attaches, and a later release states the pairs it supports in
an ADR of its own. `spec/c-abi.md` points at the subsection, with code 109. No
version moves.

Each of the five client runners of `conformance/`, Python, Node, .NET, JVM and Go,
runs a version round (`conformance/version-round.sh`). The round starts a driver on a
driver directory and a log directory of its own and waits until `cavalry doctor`
says it is running. It then writes the counters file's version, the header's `i32`
at offset 8: first 0, a driver of an older build than the client, then one above the
file's own, a client of an older build than the driver. After each write a program of
the client's language makes a client on that directory. It expects the language's
error from `cavalry_init`, with code 109 and the core's words for the side that is
older and for what to do, and it prints the refusal. The round then stops the driver
and removes its directories. Each client's README says which driver it works with.

The write cannot race the driver's own writes. The creator of the counters file
writes the header's fields before magic, and writes magic last with a release store.
The header never changes after magic is written (`spec/counters-file.md`, "Header").
The driver creates the counters file first, and finishes it before it creates the
command ring (`spec/client-protocol.md`, "The driver directory", the table of
entries; `cavalry-driver`, `conductor.rs`). The round waits until `cavalry doctor`
says the driver is running, which needs a command ring whose magic is set and whose
heartbeat is fresh (`cavalry-control`, `doctor.rs`). So by then the driver has
written the counters file's header and will not write it again; it writes only the
metadata and values regions. No client of the round's driver is attached while the
header changes: the round's client is a new process, started after the write it
reads.

## Alternatives considered

- **A version handshake in the first command**, the client's version in its first
  command and the driver's answer. It lost because it is a wire change, which moves
  the client protocol's version, and 0.1.0 freezes that surface. The files' versions
  already refuse before any command. In Aeron, a client compares the major part of the
  CnC file's semantic version with its own when it connects, and refuses a driver
  whose major part differs: a like check on a file, at the same moment, though Aeron
  accepts another minor version where Cavalry needs the same number.
- **Promising a range of pairs for 0.1.0**, a client of one release against the
  driver of the next. It lost because 0.1.0 is the first release, so there is no other
  release to pair with. A promise needs a run of a client against a driver of another
  build, which ADR 0187 leaves to after the beta.
- **A conformance case that writes a counters file with no driver beside it.** It
  lost because the client refuses such a directory at the command ring, before it
  reads the counters file: the case would test `CAVALRY_ERR_NOT_FOUND` or
  `CAVALRY_ERR_DRIVER_GONE`. A command ring written by the test, with a heartbeat kept
  fresh, would reach the version check, but it would be a second driver, written for
  the test, and harder to keep true than the driver itself.
- **A case for each of the three files.** It lost because the counters file is the
  one whose version distinguishes the client protocol's versions 10 and 11, and the
  only one whose message names the older side. The other two pages' refusals use the
  same path through `cavalry_init` and the same mapping from the core's error to a
  code. They are stated in the subsection and not run in each client.
- **Making the command ring's and the broadcast buffer's messages name the older
  side, as the counters file's does.** It lost for this work item, which states
  today's behaviour and changes no message. It is recorded under Consequences.

## Evidence

- The version round of each runner, on the laptop, a Mac, in `just conformance` at
  this change's commit: each of the five clients printed both refusals, with code
  109. For a file of version 0: "version 0, this program reads version 1; the driver
  of this directory is of an older build of Cavalry than this program". For a file of
  version 2: "version 2, this program reads version 1; this program is of an older
  build of Cavalry than the driver of this directory".
- Twenty runs in a row of the five rounds on each of GitHub's hosted runners, Linux
  and macOS, through a trial branch deleted after, are named with their run ids in the
  pull request's body.
- `crates/cavalry-client/tests/stray_store.rs` holds the same refusal for the Rust
  client against a driver that runs.

## Consequences

- A reader of `spec/` finds in one place what a client reads to know its driver, and
  that 0.1.0 promises one pair. The release ADR (work item 490) can name the pages'
  versions without saying this again.
- Each client's runner shows the refusal in the client's own error form, so a
  generated client that loses the core's code or words fails `just conformance`.
- The command ring's and the broadcast buffer's version messages say "upgrade the
  older side". They do not say which side is older, or that the driver and its
  clients stop and start together. A client refuses at the first of the three files
  whose version differs, so a release that moves the command ring's or the broadcast
  buffer's version gives a client of the other build that message, and never the
  counters file's. Revisit then: their messages take the counters file's words.
- Revisit when a release after 0.1.0 promises a client and a driver of two releases.
  That needs an upgrade test of a client against a driver of the other version, the
  part of condition 4 that ADR 0187 leaves to after the beta.

## References

- Work item 487 on the Brigade Board, part of feature 10 (work item 369) and of
  condition 4 in ADR 0187.
- ADR 0138, condition 4; ADR 0187, its smaller form for 0.1.0; ADR 0179, which moved
  the counters file to version 1 and the client protocol to version 11.
- `spec/client-protocol.md`, "Which driver a client works with" and "Crossing to
  this version"; `spec/counters-file.md`, "Header" and "What a reader rejects";
  `spec/c-abi.md`, "Versions and what a reader rejects".
- `conformance/version-round.sh` and the five programs: `conformance/python/version.py`,
  `conformance/node/version.js`, `conformance/dotnet/Version/`,
  `conformance/jvm/VersionRound.java` and `conformance/go/version/`.
- `crates/cavalry-shm/src/counters/mod.rs`, `CountersError::Version`'s message;
  `crates/cavalry-ffi/src/error.rs`, the mapping to `CAVALRY_ERR_COUNTERS`.
