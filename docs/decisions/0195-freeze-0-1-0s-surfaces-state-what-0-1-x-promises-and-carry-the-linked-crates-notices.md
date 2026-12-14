# 0195. Freeze 0.1.0's surfaces, state what 0.1.x promises, and carry the linked crates' notices

- **Status:** Accepted
- **Date:** 2026-12-14
- **Invariants affected:** 1, 3, 6
- **Supersedes:** none. It changes three sentences that called the C ABI "the one
  surface frozen between releases" (`spec/c-abi.md`,
  `docs/explanation/why-cavalry.md` and `crates/cavalry-ffi/README.md`), and adds a
  convention to `spec/README.md`. No page's version moves.

## Context

ADR 0138's condition 4 asks that the frozen surfaces be named before the first
release. ADR 0187 holds it for 0.1.0 in a smaller form: this ADR names the version
of every `spec/` page and freezes the C ABI's, and ADR 0194 says which driver a
client works with. Work item 491's release workflow acts on this ADR. Release 0.1.0
is a beta (ADR 0187). No release candidate is published: 491's dry run is the
rehearsal.

Until now a page could change its text within a version on the ground that nothing
was released: `spec/c-abi.md` changed within version 7 (ADR 0168), and
`spec/cluster.md` stayed at version 3 through the statement of ADR 0173. From 0.1.0
on something is released, so what may change within a version needs saying.

ADR 0166 left the notices to the release. The wheel carries Cavalry's `LICENSE` and
no notice for the crates its library is linked from. An artefact that links code
under the MIT or the Apache-2.0 licence must carry that licence's notice. Read from
`cargo metadata --filter-platform` at master's a76642c, the `cavalry-ffi` library
and the `cavalry` binary are built from 13 crates on `x86_64-unknown-linux-gnu`.
Eight of them are linked: `bitflags`, `cfg-if`, `ctrlc`, `libc`, `memmap2`,
`memoffset`, `nix` and `zerocopy`. Five are procedural macros that run at compile
time: `proc-macro2`, `quote`, `syn`, `unicode-ident` and `zerocopy-derive`. On
`aarch64-apple-darwin`, `ctrlc` adds four more, 17 in all: `block2`, `dispatch2`,
`objc2` and `objc2-encode`. Those four ship no licence file in their published
source. Every artefact also links Rust's standard library.

Two work items that the cut to 0.1.0's scope moved off the Board ask this ADR to say
what they leave open on a surface: 372 (which publication a `start recording` takes)
and 529 (what ties a recording to one image). 529 said its safety rests on work item
528 having landed. It has not: ADR 0187 leaves 528 for after the beta, with work
item 510's fix for a lingering image.

## Decision

0.1.0 ships the ten `spec/` pages at the versions below, the C ABI at version 8
among them. A 0.1.x release moves none of those versions and breaks no public API of
the `cavalry` crate or of a client; a change that does is 0.2.0. Each registry
spells the release `0.1.0`. The macOS packages ship. This ADR names what work items
372 and 529 leave open on a surface, why 0.1.0 is safe without 528 and 529, and what
0.1.0 does not hold. Every artefact will carry the notices of the code it is built
from, which the second change of work item 490 builds.

### The surfaces 0.1.0 ships, and their versions

These are the versions at master's a76642c. The release's commit holds them. A
change that moves one before the release's tag is a change to this table, by an ADR
that supersedes this one's row.

| Page | What it fixes | Version |
| --- | --- | --- |
| `spec/frame.md` | the data frame header, on the wire | 0 |
| `spec/udp.md` | the UDP transport, on the wire | 4 |
| `spec/cluster.md` | the cluster protocol between members, and a member's files | 3 |
| `spec/log-buffer.md` | the log buffer, in shared memory | 1 |
| `spec/counters-file.md` | the counters file, in shared memory | 1 |
| `spec/command-ring.md` | the command ring, in shared memory | 1 |
| `spec/broadcast-buffer.md` | the broadcast buffer, in shared memory | 0 |
| `spec/client-protocol.md` | the commands, events and files between a client and its driver | 11 |
| `spec/durable-log.md` | the durable log, on disk | 6 |
| `spec/c-abi.md` | the C ABI | 8 |

The C ABI's names are those that `crates/cavalry-ffi/include/cavalry.h` declares at
version 8, `CAVALRY_ERR_FAULT_IMAGE_REFUSED` (123) among them (ADR 0190).

### What frozen means in a beta

A surface is frozen when it is named here with its version. A change to a field, a
layout, an encoding or a declaration is a new version, as `spec/README.md`'s
conventions and each page say. A change of that kind is never in a 0.1.x. A change
to a page's text that moves no version, a behaviour stated more exactly or a rule
refined within what the version's readers accept, may land in a 0.1.x, by its own
ADR, which says why the version stays. A beta's surfaces may still change before
1.0.0. Frozen means no more than that.

### What 0.1.x promises

A 0.1.x release moves the version of no `spec/` page, so of no wire format,
shared-memory layout or on-disk format, nor the C ABI's. It breaks no public API of
the `cavalry` crate or of a client. The nine crates and the five clients of a 0.1.x
release are released together, at one version. A change that moves one of those
versions, or breaks one of those APIs, is released as 0.2.0, with its upgrade rule
in its own ADR.

The API promise is the `cavalry` crate's and the five clients' alone. `cavalry` is
the one crate a user depends on (ADR 0002). Its public API is what its rustdoc
shows, with its default features, `cli` among them. That includes the modules it
re-exports whole:

- `cavalry::cluster`, which is all of `cavalry-raft`'s public API, its `consensus`,
  `memory`, `module`, `sessions` and `timers` modules among it;
- `cavalry::spec`, `cavalry-driver`'s 38 constants of `spec/client-protocol.md`,
  `spec/udp.md` and `spec/log-buffer.md`;
- `cavalry::index`, `cavalry-log`'s index;
- under the `cli` feature, `cavalry::config` and `cavalry::doctor`, from
  `cavalry-control`.

The promise covers all of it, and that has a cost. A 0.1.x fix in those modules may
add a public item, and changes none. Three kinds of addition count as changes:

- a new required method of a public trait, such as
  `cavalry::cluster::consensus::Io`;
- a new variant of a public enum;
- a new field of a struct whose fields are all public.

So a new field of one of a member's five count structs is 0.2.0: `Counts`,
`SessionCounts`, `TimerCounts`, `SnapshotCounts` and `ServiceSnapshotCounts`, all
under `cavalry::cluster`. So is a new `cavalry::cluster::ElectionCause`. The C ABI
maps each variant of `cavalry::Fault`, `cavalry::ClientError` and `cavalry::Offer`
to a code, so a new variant of one is 0.2.0, and a C ABI change too when it takes a
code of its own. A driver's counter is not among these: it is an entry of
`counters.toml`, not public API, and the counters file stays at version 1. No type
is `#[non_exhaustive]` in 0.1.0, and the first 0.2.0 decides which become so. A fix
that changes a public item is 0.2.0 too.

What the other eight crates hold that `cavalry` does not re-export carries no
promise of its own: those crates are published because Cargo needs them, and they
pin each other at one exact version (ADR 0192).

The promise is needed because Cargo's caret requirement and npm's `^` take 0.1.1 as
a compatible update of 0.1.0: a user's `cavalry = "0.1"` picks up a 0.1.x by itself.
Go goes further: `go get -u` takes the newest minor version of a v0 module, so a Go
user who runs it meets a 0.2.0 too.

No gate holds the API promise today, and none can before 0.1.0 exists to compare
with. The first 0.1.x release after 0.1.0 builds it, as `CLAUDE.md` asks of the
first feature that needs a gate. For the crate the usual tool is
`cargo-semver-checks`, which compares a crate's public API with its last published
version. Each client needs a check of its own, since no one tool reads Python,
JavaScript, C#, Java and Go.

A 0.1.x client attaches to a 0.1.y driver, because no version it reads moves (ADR
0194). No gate runs that pair until the upgrade gate after the beta does (ADR 0187),
so the pair is not promised. The pairs Cavalry supports stay ADR 0194's: a release's
clients and that release's driver.

### How each registry spells it

0.1.0 is spelled `0.1.0` in all six places:

| Registry | Name | Version |
| --- | --- | --- |
| crates.io | the nine crates, `cavalry` among them (ADR 0192) | `0.1.0` |
| PyPI | `cavalry-client` | `0.1.0` |
| npm | `@appshapes/cavalry` | `0.1.0` |
| NuGet | `AppShapes.Cavalry` | `0.1.0` |
| Maven Central | `com.appshapes:cavalry` | `0.1.0` |
| Go | `github.com/appshapes/cavalry/clients/go` | `v0.1.0`, at the tag `clients/go/v0.1.0` |

Go names the version of a module in a subdirectory of its repository by a tag with
the subdirectory's path before it, so the Go client's tag is `clients/go/v0.1.0`.

No release candidate is published, so no pre-release spelling is decided now. The
registries do not spell or order a pre-release alike, so the first release that
publishes one decides its spelling, by an ADR.

### Platforms

The packages for macOS on arm64 ship beside those for Linux on x86_64, built at the
release's own commit, as work item 369 asks. The Linux ones are built at the floor,
glibc 2.28 (ADR 0178).

### What two work items leave open on a surface

- **Which publication a `start recording` takes (work item 372).** It takes the live
  publication on the channel and stream with the lowest registration id that is not
  yet recorded, whoever sends the command (ADR 0025). Where an earlier client's
  publication is still the driver's, that is not the sender's own. The rule may
  still be refined to take the sender's publication first. That needs no wire
  change. It lands by its own ADR, under the rule above: in a 0.1.x if the client
  protocol's version stays, and as 0.2.0 if it moves.
- **What ties a recording to one image (work item 529).** A recording may later
  carry the image's registration id, or the correlation id of the start that made
  it. That is an addition to the C ABI, which moves its version (`spec/c-abi.md`),
  so it is a 0.2.0 change.

0.1.0 ships without 529 and without 528, and that is safe. 529's case was found by
work item 510. A driver retires an image when its session goes quiet, and puts the
session on cool-down for 10 s, the image cool-down (`spec/udp.md`, "The receiver"),
before a setup for it can make a second image. The case needs three things at once:

1. the recorder of the first image announces its stop more than the cool-down after
   the retire;
2. the member's consensus module stalls across the retire and the cool-down;
3. the stall begins in the one duty cycle in which the module holds a recording of
   the session its election asked for while it has noted another image of that
   session.

The member then follows a recording that has stopped. A member whose recording's
write failed, 528's other case, is in the same state:

- **Invariant 1 holds.** The member's append position is the synced position of the
  recording it follows (`ClientIo::append_position`, `cavalry-raft`'s `module.rs`),
  so it reports only what it holds. The cluster commits on the quorum of the other
  members.
- **No other member is held back.** A recording that stops, for any reason, leaves
  its image's readers: the recorder's `Stopped` reply reaches the conductor's
  `on_stopped`, whose `drop_recording_reader` removes the reader
  (`cavalry-driver`'s `conductor.rs`). The member stays in this state only while its
  noted image is there: `observe_log` reads that image each duty cycle
  (`module.rs`), and when the image goes, the member holds an election and counts
  `cluster.log_images_lost` (`consensus.rs`). So under `fc=min` the leader's log is
  not held at the stopped recording's position.
- **What an operator sees.** On that member, `cluster.append_position` stays at the
  recording's stop while the leader's moves on. Its driver counts the stop in
  `recording.stopped`, and a failed write in `recording.write_failed`. No `doctor`
  finding names this state in 0.1.0. The operator reads those counters beside each
  other. `doctor`'s finding for a member whose own read waits for its recording is
  in ADR 0187's first line after the beta.
- **What ends it.** The member's next election, or a restart of the member. While
  its leader leads, nothing else ends it, and no bound is stated. Work item 528 is
  what would end it.

This was read from the code, not run: no test starts a member and stops its
recording. Work item 528's "Done when" asks for that test.

### What 0.1.0 does not hold

ADR 0187's "Left for after the beta" lists what the beta leaves out. Since it was
written, one of its lines has been stated, two more things have been found, and this
ADR's promise adds one:

- **One member id on two hosts.** ADR 0187 leaves the check of this rule for after
  the beta. ADR 0173 has since stated the rule and the loss: one member id run on
  two hosts can lose a committed entry, whether the two runs overlap or not, and no
  counter names that loss (`spec/cluster.md`, "A member's start").
- **Issue 274 is not a failure seen once,** as ADR 0187 counts it. Work item 572
  measured master's test failing 7 of 200 runs on GitHub's hosted Linux runner,
  found the cause, and paced the test (commit 2c9a1b3). A subscriber's conductor
  that its host holds for 32 rounds or more reads a backlog of more than 64 image
  events, and closes the client. Whether a client that polls each round should ever
  be closed that way is the product's question, open on issue 274.
- **A vendored copy of the Go module does not link.** `go mod vendor` leaves out the
  module's static libraries. In 0.1.0 a program builds from the module cache instead
  (work item 486).
- **A fix that needs a new field of a member's count structs, a new election cause
  or a new fault waits for 0.2.0.** A new field of one of a member's five count
  structs, or a new variant of `ElectionCause`, `Fault`, `ClientError` or `Offer`,
  breaks the promise above. A driver's counter does not: it is an entry of
  `counters.toml`, and the counters file stays at version 1. Work item 528's fix is
  the first known case.

### The licence notices

These are decided here and built by the second change of work item 490. Until it
lands, no artefact carries the notices and nothing checks them.

- **One file.** `THIRD-PARTY-NOTICES.txt` at the repository's root holds the notice
  of every crate in the normal dependency graph of the `cavalry-ffi` library and of
  the `cavalry` binary, on either shipped target, `x86_64-unknown-linux-gnu` and
  `aarch64-apple-darwin`. The procedural macros are included. Dev- and
  build-dependencies are not. For each crate the file gives its name, its version,
  its licence expression and the text of each licence or notice file in its source.
- **Two fixed entries**, kept in the script's own text so that the check does not
  move with the toolchain. One is Rust's standard library, MIT OR Apache-2.0, which
  every artefact links. The other is Node.js's MIT notice, for the N-API headers the
  Node addon is compiled with: their `NAPI_MODULE` macro puts Node's registration
  code in the addon.
- **The script.** `scripts/notices.py`, Python's standard library alone, writes the
  file from `cargo metadata --locked`, filtered to each shipped target. A crate
  whose source holds no licence file is given the standard text of its licence from
  a table in the script, MIT where its expression offers MIT, with the crate's
  authors, by name, as the copyright holders. A licence that the table lacks fails
  the script, which names the crate.
- **The gate.** `python3 scripts/notices.py --check` in `just lint` will fail when
  the file is out of step with `Cargo.lock` or with a crate's licence text. `cargo
  metadata` fetches what a cold Cargo home lacks, so the check holds on a fresh
  runner.
- **Every artefact carries the file**, and each package's script fails when its
  artefact lacks it. The artefacts are the wheel, the npm package, the NuGet
  package, the jar, the Go module at its tag, and the binaries' archive (work item
  489).

What each client's artefact links or bundles beyond the Rust library:

| Artefact | Beyond the Rust library |
| --- | --- |
| the wheel | nothing: the package's own Python, which loads the library through `ctypes` |
| the npm package | the addon: Cavalry's own C, compiled against Node's N-API headers and linked with the system's libraries |
| the NuGet package | nothing: the package's own C#, which binds the library through P/Invoke |
| the jar | nothing: the package's own Java, which binds the library through `java.lang.foreign` |
| the Go module | the module's own C shim, compiled by cgo |
| the binaries' archive | nothing |

## Alternatives considered

- **`cargo-about` for the notices.** It is the usual tool, and it reads licence
  texts and templates them. It lost for 17 crates. It is a new tool to install and
  pin in CI, and it can fetch licence texts from a crate's repository. A script of
  the house's form (`clients/generate.py --check`) reads what Cargo has already
  fetched, and nothing else. Like `cargo-about`, it falls back to a licence's
  standard text for the four crates that ship none.
- **An API promise on all nine crates.** It lost because a promise on every public
  item of the driver's and the shared-memory crate's would make most fixes a 0.2.0,
  and nothing would hold it.
- **Leaving parts of `cavalry`'s re-exports outside the promise**, such as
  `cavalry::cluster::consensus` and `cavalry::cluster::memory`. It lost because an
  exception that rustdoc still shows is one the later gate cannot tell apart from
  the rest. Making it real needs those modules hidden or behind a feature, a change
  to the crates' surfaces that this ADR does not make. And Cargo's caret takes a
  0.1.x whatever an ADR says, so a break there reaches a user's build at `cargo
  update`, promised or not. Nothing known today needs the exception. The module's
  half of work item 510, which lands with 528 (commits 736c3ee and f844623 on
  origin's `476-cli-election-report`), changes no public item. 528's own change
  would add to a member's public types, and this ADR makes that 0.2.0, not an
  exception.
- **Marking the types that will grow `#[non_exhaustive]` before the tag.** A new
  variant or field of such a type is then an addition, so a fix that adds one could
  ship in a 0.1.x. It lost, for reasons that differ by type:
  - **The client's `Fault`, `ClientError` and `Offer` stay exhaustive.**
    `cavalry-ffi` maps each to a C ABI code in an exhaustive match, across the crate
    boundary (`fault_code` and its neighbours in `crates/cavalry-ffi/src/error.rs`).
    Outside its own crate a `#[non_exhaustive]` enum needs a wildcard arm, so the
    compiler would no longer say that a new fault has no code. That check is part of
    how invariant 1 reaches five clients. A new one is a C ABI change too when it
    takes a code of its own.
  - **A member's types, `ElectionCause` and the five count structs, cost no such
    check.** Deferring their attribute adds no break of its own: the first 0.2.0
    carries it. What deferring costs is that a fix that adds an election cause or a
    member's counter, 528's among them, ships as 0.2.0 and not as a 0.1.x. That cost
    is small. A 0.1.x can be cut from `master` only until the first 0.2.0 change
    lands there, and what follows the beta (ADR 0187) is likely to move `spec/`
    pages early. One of the six, `ElectionCause`, could be marked with nothing else
    changed. `Counts` is built literally in its own doctest, and the other four at
    13 places in `cavalry-raft`'s integration tests (`tests/sessions.rs` and
    `tests/snapshot.rs`), which the attribute refuses, and `tests/snapshot.rs` holds
    heavy tests. It is a finding made at the end of the release, not work that 0.1.0
    needs.
- **Promising a 0.1.x client with a 0.1.y driver.** Nothing would hold that promise
  before the upgrade gate that ADR 0187 leaves for after the beta.
- **Waiting for 528 and 529.** ADR 0187 placed both after the beta. What they leave
  is a stall of one follower, in which invariant 1 holds.

## Evidence

- The pages' versions: `spec/README.md`'s table and each page's title at a76642c.
- The crates: the normal dependency graph of `cavalry-ffi` and `cavalry` in `cargo
  metadata --locked --filter-platform` for each of the two targets at a76642c, with
  each crate's licence files listed from its source. `cargo tree -e normal --target
  x86_64-unknown-linux-gnu` gives the same 13 for Linux.
- `cavalry`'s re-exports: `crates/cavalry/src/lib.rs`.
- The reading of 528's state: `cavalry-driver`'s `conductor.rs` (`on_stopped`,
  `drop_recording_reader`), `recorder.rs` (a failed write stops the recording
  through `Reply::Stopped`) and `receiver.rs` (a recording is a reader by
  `ReaderKey::Recording`); `cavalry-raft`'s `module.rs` (`observe_log`,
  `ClientIo::append_position`) and `consensus.rs` (`cluster.log_images_lost`);
  `counters.toml`'s `cluster.append_position`.
- Issue 274's rate: work item 572's commit, 2c9a1b3.

## Consequences

- Work item 491's workflow has one ADR to act on: the versions, the spelling and the
  artefacts that carry the notices.
- A change that moves a `spec/` page's version after 0.1.0 is a 0.2.0 change. A fix
  that keeps every version and every promised API is a 0.1.x.
- A public item of `cavalry-raft`, of the driver's constants or of the log's index
  is kept through 0.1.x, since `cavalry` re-exports them. Which of `cavalry-raft`'s
  modules are meant as public API is decided before 1.0.0: `memory` and `consensus`
  are the ones to hide or put behind a feature. 528's fix is the first that meets
  this rule. 510's half of it adds no public item. Its own election on a stopped
  recording would likely add an `ElectionCause` variant and a `Counts` field, as
  `cluster.log_images_lost` did, and then it waits for 0.2.0.
- Once the notices are built, the file moves with `Cargo.lock`, and `just lint` says
  when it has not.
- Once `master` holds a change that moves a version, no 0.1.x can be cut from its
  head. How a 0.1.x would be cut then is decided when it is first needed.
- Revisit when the first 0.1.x after 0.1.0 is cut: it builds the API gate. Revisit
  when the upgrade gate runs a client against a driver of another release, which can
  then promise that pair.

## References

- Work item 490 on the Brigade Board; work items 369, 372, 486, 489, 491, 510, 528,
  529 and 572; GitHub issue 274.
- ADR 0138, condition 4; ADR 0187; ADR 0194; ADR 0002; ADR 0025; ADR 0166; ADR 0168;
  ADR 0173; ADR 0178; ADR 0190; ADR 0192.
- `spec/README.md`, "Pages" and "Conventions"; `spec/c-abi.md`; `spec/udp.md`, "The
  receiver"; `crates/cavalry/src/lib.rs`.
