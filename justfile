# Cavalry task runner. This file is the single entry point named in CLAUDE.md.
#
# Every recipe below is a gate from the "Gates" table in CLAUDE.md. A recipe that
# prints "not built yet" is a to-do, not a pass: building it is part of the first
# feature that needs it. Do not make a recipe exit 0 until it does what its line in
# CLAUDE.md says.

set shell := ["bash", "-euo", "pipefail", "-c"]

default:
    @just --list

# Workspace build, release profile for driver and bench.
build:
    cargo build --workspace --release

# Unit and integration tests, excluding bench and conformance, after the scripts' own
# tests; then the harness's own unit tests, which run no benchmark: the clock-step reading
# over the bench hosts' advance histograms (ADR 0029).
test *ARGS: test-scripts
    cargo test --workspace --exclude cavalry-bench --exclude cavalry-conformance {{ARGS}}
    cargo test -p cavalry-bench {{ARGS}}

# `just test` without the heavy tests, the tests that start cluster members on drivers,
# which heavy-tests.txt lists (ADR 0183; work item 553): what CI's hosted runners run
# for every pull request and every commit on `master`, since those tests' verdicts
# came and went with a hosted runner's memory and disk. `just test` above runs every
# test, on a developer's machine before a commit and on the host `kip` each night
# (.github/workflows/heavy.yml). scripts/test-light.py selects the light tests with
# cargo's own flags, a package at a time, and prints each command before it runs it.
test-light: test-scripts
    python3 scripts/test-light.py

# heavy-tests.txt against the tree (ADR 0183): every line names a test program that is
# there, every test name on a line is in its program's source, and test code that calls
# `ConsensusModule::start` is listed: a test program whole, a library's unit tests by
# their module. The script's header says what a reading of the source cannot see, which
# is the author's to list.
lint-tests:
    python3 scripts/test-light.py --check

# Fail if a tracked file names a product that Cavalry is compared with or modelled on
# (ADR 0203).
lint-names:
    python3 scripts/lint-names.py

# The CPU-throttle test of CLAUDE.md's gate 3 as the kernel throttles: one member of a
# cluster of three under a cgroup's `CPUQuota` (crates/cavalry-raft/tests/throttle.rs).
# The test is a heavy one, and `just test` runs it wherever it runs; but it takes a
# cgroup only where `sudo` asks no password and `systemd-run` is there, which of the
# machines that run the tests is CI's hosted Linux runner alone. On `kip` and on a Mac
# it throttles by stopping and continuing the member's process. So this recipe is a
# step of CI's Linux job, and it fails when the test passed without a cgroup, since
# then nothing ran gate 3's own case (ADR 0183).
throttle-cgroup:
    #!/usr/bin/env bash
    set -euo pipefail
    said=$(cargo test -p cavalry-raft --test throttle 2>&1 | tee /dev/stderr)
    if ! grep -q -F "was throttled by its cgroup" <<<"$said"; then
        echo "throttle-cgroup: the test passed, and it throttled its member without a cgroup. This recipe is for a host where 'sudo -n systemd-run --scope' runs: CI's Linux runner. The test's first line says what this host refused (crates/cavalry-raft/tests/throttle.rs)" >&2
        exit 1
    fi

# Every gate that runs on any machine, at one commit, on the machine it is run on
# (ADR 0183): the four that `/commit` runs, then the gates that CI's hosted runners
# run for every change, then the bench harness as a report. The two steps of CI's that
# need a Linux host's own means, `just shm-exhaustion` and `just throttle-cgroup`, are
# not in it. It is the Mac's half of the check before a release
# (docs/how-to/check-a-commit-before-a-release.md): no hosted macOS runner runs the
# heavy tests, and none runs anything at a release (ADR 0182). It stops at the first
# gate that fails. On Linux it needs what CI's job sets up, Docker for `just package`
# among it.
pre-release:
    just lint
    just test
    just docs
    just lint-docs
    just conformance
    just loom
    just miri
    just quickstart
    just package
    just replay-check
    just bench --messages 5000000

# The tests of the Python scripts that have them (ADR 0026): the release-notes email's
# layout and its deterministic steps, against a made-up checkout and a fake GitHub API on
# loopback, the latency gate's rule on made-up results (ADR 0029), and the udp pair's wait
# for each other against a fake GitHub API and a fake clock (card 212), and the fixer
# workflow's approval of the run GitHub held on its push, the step's own script against
# a fake `gh` (card 215), and which pages of spec/ the loop's agent may write, by the
# ADRs of a made-up branch (ADR 0140), and `just tidy`'s
# matching of a merged pull request's head to what is here, against a made-up origin
# and a fake `gh` (card 262), and the counters lint's reading of the counters that a
# sentence of counters.toml names (work item 230), and the script that points Brigade's
# server at this tree, against a made-up checkout and a fake `cargo`, with the nightly
# workflow that runs it (work item 362), and where the macOS gates run, by the two
# workflows' own lines, and the range `just lint-docs` reads in a run by hand, in a
# made-up repository (work item 479), and the book's pages of the decisions and the
# check of the built book, on a made-up book and made-up built pages (work item 474),
# and the Python client's package: its manifest, its build backend's reading of made-up
# libraries, the wheel it writes and the client's search for its library in a made-up
# tree (work item 469), and the rule that a commit and a pull request body carry no
# attribution lines: the project's settings, the skills' words and the check `/pr`
# gives (work item 475), and the check of the glibc a native artefact needs, on what
# objdump prints, with the one floor that three files name (work item 481), and the
# light tests' selection: the list of the heavy tests read, checked and turned into
# cargo's commands on a made-up workspace, and where the heavy tests run, by the
# workflows' own lines (work item 553), and the committed log round's choice again in
# conformance/committed-log-round.sh, against a stub round and made-up files of the
# members' log's recordings (work item 566), and the publish dry run's checks of what
# crates.io refuses, on made-up manifests (work item 488), and the driver's release
# file: its target, its entries, its bytes and its refusals, on made-up binaries (work
# item 489). Standard library only, no network.
test-scripts:
    python3 scripts/release-notes-email-test.py
    python3 scripts/release-notes-test.py
    python3 scripts/bench-compare-test.py
    python3 scripts/changelog-test.py
    python3 scripts/wait-for-partner-job-test.py
    python3 scripts/claude-workflow-test.py
    python3 scripts/fixer-spec-pages-test.py
    python3 scripts/brigade-server-patch-test.py
    python3 scripts/macos-workflow-test.py
    python3 scripts/lint-docs-range-test.py
    python3 scripts/lint-names-test.py
    python3 scripts/lint-api-test.py
    python3 scripts/tidy-test.py
    python3 scripts/gen-counters-test.py
    python3 scripts/decisions-index-test.py
    python3 scripts/attribution-test.py
    python3 scripts/glibc-floor-test.py
    python3 scripts/test-light-test.py
    python3 scripts/heavy-workflow-test.py
    python3 clients/generate-test.py
    python3 clients/lint-test.py
    python3 clients/package-test.py
    python3 scripts/package-dotnet-test.py
    python3 conformance/committed-log-round-test.py
    python3 scripts/publish-dry-run-test.py
    python3 scripts/package-node-test.py
    python3 scripts/package-jvm-test.py
    python3 scripts/natives-test.py
    python3 scripts/go-module-test.py
    python3 scripts/notices-test.py
    python3 scripts/binaries-test.py
    python3 scripts/release-test.py
    python3 scripts/book-links-test.py
    python3 scripts/pages-test.py
    python3 scripts/lint-docs-urls-test.py

# Latency and throughput harness (CLAUDE.md, gate 2; ADR 0015): HdrHistogram p50, p99,
# p99.99 and max of claim and commit, of publish to delivery, and of the slot-padding
# microbench, with zero allocations per message asserted; writes
# bench/results/<profile>-<unix time>.json. Arguments pass through:
# `just bench --messages 5000000`. docs/how-to/run-the-bench.md is the page.
bench *ARGS:
    cargo run --release -p cavalry-bench -- {{ARGS}}

# The same harness with the data-plane checks built out, `cfg(cavalry_unchecked)`, for
# one purpose: what ADR 0010's checks cost at p99.99. The profile gets the suffix
# -unchecked, so it compares against its own baseline. Its own target directory keeps
# the flag from rebuilding the default one. Never run anything else with this cfg.
bench-unchecked *ARGS:
    RUSTFLAGS="--cfg cavalry_unchecked" cargo run --release -p cavalry-bench --target-dir target/unchecked -- --profile-suffix -unchecked {{ARGS}}

# Diff the newest result in bench/results/ against bench/baseline.json for its profile;
# fail on a p99.99 regression over 50 percent on any benchmark, the coarse size until
# the latency gate is armed again (ADR 0139). What the nightly bench workflow runs
# after bench.
bench-compare:
    python3 scripts/bench-compare.py

# Wire-spec conformance: every implementation against every vector in spec/vectors/
# (spec/README.md). Today the implementations are cavalry-proto's (the frame header,
# the client protocol, and the UDP transport's frames, datagram and channel URI),
# cavalry-shm's (the counters file, the log buffer, the command ring and the broadcast
# buffer), cavalry-log's, and cavalry-ffi's (the committed C header against the C ABI's
# vectors, spec/c-abi.md); every vector test also runs in `just test`. Then each
# client's runner under conformance/ (conformance/README.md): today
# conformance/c/run.sh, a C program over the header against a driver of its own
# (ADR 0051), then conformance/python/run.sh, the Python client's runner over the shared
# library (ADR 0046, card 205), then conformance/node/run.sh, the Node client's runner
# over its addon (card 206), then conformance/go/run.sh, the Go client's runner through
# cgo (card 207), then conformance/jvm/run.sh, the JVM client's runner through
# java.lang.foreign (card 208), then conformance/dotnet/run.sh, the .NET client's runner
# through P/Invoke (card 209). A client in clients/ joins here with its own runner.
# Last, conformance/upgrade/run.sh, the gate of CLAUDE.md's invariant 3, "Mixed
# versions run during an upgrade" (work item 231; ADR 0136): it builds the last tree
# of the cluster protocol's version before this one beside this tree, and upgrades a
# cluster of three members on the loopback from the one to the other, one member at a
# time. It needs the repository's whole history to name that tree. Then
# conformance/upgrade/log-directory.sh, the log directory's half of that gate (work
# item 362; ADR 0141, ADR 0156): it builds the trees that Brigade's servers in
# production have run, 620a2e29, the pin of server 0.9.0, and d265af82, the pin of
# server 0.10.0, has them write the log directories a server holds, each tree's alone
# and the two in turn, with purges in them, stopped and killed, and holds that this
# tree opens each in place, reads back every record at its position and takes a new
# recording. It needs the whole history too.
conformance:
    cargo test -p cavalry-proto --test conformance
    cargo test -p cavalry-proto --test client_protocol_conformance
    cargo test -p cavalry-proto --test udp_conformance
    cargo test -p cavalry-proto --test cluster_conformance
    cargo test -p cavalry-shm --test conformance
    cargo test -p cavalry-shm --test log_buffer_conformance
    cargo test -p cavalry-shm --test command_ring_conformance
    cargo test -p cavalry-shm --test broadcast_buffer_conformance
    cargo test -p cavalry-log --test conformance
    cargo test -p cavalry-ffi --test conformance
    conformance/c/run.sh
    conformance/python/run.sh
    conformance/node/run.sh
    conformance/go/run.sh
    conformance/jvm/run.sh
    conformance/dotnet/run.sh
    conformance/upgrade/run.sh
    conformance/upgrade/log-directory.sh

# Deterministic replay test (CLAUDE.md, gate 1; ADR 0030): a driver on a directory of
# its own records 100,000 hash-chained messages while a live subscriber prints them,
# `cavalry replay` plays the recording twice from the start and once from an instant,
# and the script fails unless the live lines and both replays hash the same and the
# replay from the instant starts where the time index says. Then a cluster (ADR 0052,
# feature 3): three members on the loopback replicate and commit 100,000 hash-chained
# entries while a service beside each reads the committed log (ADR 0066), a driver on
# each member's directories replays that member's recording, and the script fails
# unless the three members' lines hash the same, each service's lines are its
# member's, and their payloads are the ones the leader was offered. Then a service's
# timers (ADR 0151): three members and a program beside each that schedules 200
# timers, one program started again from its snapshot, the leader stopped while half
# are pending, and a program that reads the log from position 0; the script fails
# unless the two members left and the replay were handed the same 200 timers at the
# same positions and times, each once. What CI runs on
# Linux and macOS. docs/how-to/replay-a-recording.md, docs/how-to/run-a-cluster.md and
# docs/how-to/read-the-committed-log.md are the pages.
replay-check:
    bash scripts/replay-check.sh

# The README's ten-minute path, timed, end to end (CLAUDE.md, gate 5): build the binary
# and the example, start a driver on a directory of its own, run the example against it
# through CAVALRY_DIR, read doctor, stop the driver, and fail on any step that does not
# do what the README says it does. What CI runs on Linux and macOS. Then the cluster
# tutorial's path, docs/tutorials/run-a-cluster.md, the same way: three members, a
# service beside each, a client, the leader stopped and started again (ADR 0126).
quickstart:
    bash scripts/quickstart.sh
    bash scripts/run-a-cluster.sh

# The clients' packages, each built with the native library inside and installed as a
# user installs it (work item 469, the first part of the release's dry run, work item
# 369; ADR 0166). For each of the five clients, scripts/package.sh builds the driver and
# the shared library, starts a driver on a directory of its own, builds the client's
# package with the library inside, installs it outside the checkout as a user installs
# it, runs the client README's example there, and fails unless it prints the line the
# README promises with the library the package holds; then the control, the same
# package without its library, which must fail. For the Go module, the package is a
# release's tagged commit of the module made on HEAD and never pushed to origin (ADR
# 0193). Then the driver's binary, packed as the release file a release attaches to its
# GitHub Release, unpacked outside the checkout and run as a driver of its own (ADR
# 0196; docs/how-to/check-the-drivers-binaries.md). Nothing is published, and only the
# last step, the nine crates' publish dry run (ADR 0192), reads a package index,
# crates.io's. What CI runs on Linux and macOS. Each
# client's README, "The package" ("The module" for Go), is the page.
# On Linux all of it runs at the floor, in a container of glibc 2.28 that
# scripts/floor.sh starts, so it needs Docker there: the driver and the library are
# linked against that glibc, scripts/glibc-floor.py fails either that needs a newer
# one, and the package is installed and run on it (ADR 0178;
# docs/how-to/build-a-native-artefact-at-the-floor.md).
package:
    bash scripts/package.sh

# clippy with workspace lints, fmt, the workspace lint, the counters lint and the
# configuration lint below, the header's, the licence notices' and the clients', and the
# list of the heavy tests above. The notices come before the clients, whose Python
# package holds a copy of them, so that a stale file is named where it is written.
lint: fmt-check clippy lint-workspace lint-counters lint-config lint-header lint-notices lint-clients lint-tests lint-names lint-api

# THIRD-PARTY-NOTICES.txt holds the notice of every crate the native library and the
# driver's binary are built from on each shipped target, and the Python, Node, .NET and
# Java packages and the Go module's release tag carry it (ADR 0195): the script rebuilds
# it from `cargo metadata --locked` and compares.
lint-notices:
    python3 scripts/notices.py --check

# The committed C header is what cbindgen 0.29.4 writes from crates/cavalry-ffi, and
# nothing else (spec/c-abi.md; ADR 0051): regenerate it to a temporary file and diff.
# cbindgen is a tool, pinned, installed as mdbook is, not a dependency of the crate.
lint-header:
    #!/usr/bin/env bash
    set -euo pipefail
    command -v cbindgen >/dev/null || { echo "lint-header: cbindgen is not installed. cargo install --locked cbindgen@0.29.4" >&2; exit 1; }
    version=$(cbindgen --version | awk '{print $2}')
    [ "$version" = "0.29.4" ] || { echo "lint-header: cbindgen $version is installed and the header is written by 0.29.4; cargo install --locked cbindgen@0.29.4" >&2; exit 1; }
    tmp=$(mktemp)
    trap 'rm -f "$tmp"' EXIT
    cbindgen --config crates/cavalry-ffi/cbindgen.toml --crate cavalry-ffi --output "$tmp" 2>"$tmp.err" || { cat "$tmp.err" >&2; echo "lint-header: cbindgen could not write the header from crates/cavalry-ffi; fix what it reported above, then run just lint-header again" >&2; rm -f "$tmp.err"; exit 1; }
    rm -f "$tmp.err"
    if ! diff -u crates/cavalry-ffi/include/cavalry.h "$tmp"; then
        echo "lint-header: crates/cavalry-ffi/include/cavalry.h differs from what cbindgen writes; regenerate it with 'cbindgen --config crates/cavalry-ffi/cbindgen.toml --crate cavalry-ffi --output crates/cavalry-ffi/include/cavalry.h' and commit it with its ADR (spec/c-abi.md)" >&2
        exit 1
    fi
    echo "lint-header: crates/cavalry-ffi/include/cavalry.h is what cbindgen 0.29.4 writes"

# The generated clients are what the committed header gives, and their per-message
# functions hold no lock, no await and no raise (clients/README.md; ADR 0046): the
# generator regenerates each package in memory and compares it with the committed files,
# then clients/lint.py reads the generated code for the language's forms of each, in the
# per-message functions and in the package's functions they call. Last, master holds no
# binary under clients/go/lib/, which a release's tagged commit alone holds (ADR 0193).
lint-clients:
    python3 clients/generate.py python --check
    python3 clients/generate.py node --check
    python3 clients/generate.py go --check
    python3 clients/generate.py jvm --check
    python3 clients/generate.py dotnet --check
    python3 clients/lint.py
    python3 scripts/go-module.py lint

# A patch release moves no spec/ page's version, nor the C ABI's, and breaks no public API
# of a client (ADR 0195, "What 0.1.x promises"; work item 845): the script compares the
# tree with the newest release's tag of the same minor version, with git alone, so a
# checkout needs its tags (`git fetch --tags origin`).
lint-api:
    python3 scripts/lint-api.py

# Regenerate every client's package from the committed header (clients/README.md): what
# to run after a change to the header or to clients/generate.py, then commit the result.
generate-clients:
    python3 clients/generate.py python
    python3 clients/generate.py node
    python3 clients/generate.py go
    python3 clients/generate.py jvm
    python3 clients/generate.py dotnet

# The CLAUDE.md rules rustc and clippy cannot see: data-plane flags, the dependency
# allowlist, no async on the data plane, unsafe only in two crates, the lock ban's
# scope, and `cavalry` as re-exports only. The script's header lists each check.
lint-workspace:
    python3 scripts/lint-workspace.py

fmt-check:
    cargo fmt --all -- --check

clippy:
    cargo clippy --workspace --all-targets -- -D warnings

# counters.toml is the single source of every counter and of every data-plane state
# machine (ADR 0012). gen-counters checks it and writes docs/reference/counters.md and the
# constants in cavalry-shm from it; lint-counters runs the same checks and fails when
# either generated file is stale, when a doc or doctor sentence names a counter that
# the file does not hold, when a [[transition]] names no counter, when the enum
# marked `// state machine: <name>` does not have the machine's states as variants, or
# when an enum named *State, *Status or *Phase has neither that mark nor
# `// not a state machine: <why>`.
gen-counters:
    python3 scripts/gen-counters.py

lint-counters:
    python3 scripts/gen-counters.py --check

# config.toml is the single source of every configuration key (ADR 0020). gen-config
# checks it and writes docs/reference/config.md and the key table in cavalry-control from
# it; lint-config runs the same checks, fails when either generated file is stale, and
# fails a key whose doctor check is not in doctor.rs with a test, whose flag the binary
# does not parse, or whose constant the config module does not read.
gen-config:
    python3 scripts/gen-config.py

lint-config:
    python3 scripts/gen-config.py --check

# rustdoc with warnings denied; the mdBook under target/book with any warning denied;
# the book's Rust code blocks; every relative link and anchor in docs/ and the READMEs
# (scripts/lint-docs.py links); and last, so that it hides no other result, the built
# book's index of the decisions (scripts/decisions-index.py --check; ADR 0165): every
# decision reads on the page the book's preprocessor makes for it as its Decision
# section reads on its own page, text and links, the search index holds those pages
# and none of the decisions' own, and the index's file is under an early bound set
# well under the size at which mdBook warns, with the size printed on every run.
# External links are `just docs-links`, not a gate: a site going down is not a bug in
# this repository (ADR 0006). The mdbook version named below is the one CI pins in
# .github/workflows/ci.yml; bump both, and scripts/decisions-index.py reads that
# version's pages and search index. Every message names its section by its URL in the
# book (ADR 0197), and `lint-docs.py urls` reads each `doc_url!` and each URL written out
# against the ids mdBook wrote in the built pages.
docs:
    #!/usr/bin/env bash
    set -euo pipefail
    command -v mdbook >/dev/null || { echo "docs: mdbook is not installed. brew install mdbook, or cargo install --locked mdbook@0.5.4" >&2; exit 1; }
    RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps
    out=$(mdbook build 2>&1) || { printf '%s\n' "$out" >&2; exit 1; }
    printf '%s\n' "$out"
    if grep -qE '(^ *|\[)(WARN|ERROR)(\]| )' <<<"$out"; then echo "docs: mdbook warned; warnings are denied" >&2; exit 1; fi
    mdbook test
    python3 scripts/lint-docs.py links
    python3 scripts/lint-docs.py urls target/book
    python3 scripts/decisions-index.py --check target/book

# The book of this tree's version as one file for its release,
# target/package/cavalry-book-<version>.tar.gz, which unpacks to cavalry-book-<version>/
# (ADR 0197). Its links out of docs/ name the release's tag, and its site address is
# the one Pages serves the version at. It goes on the GitHub Release: the workflow
# `release` writes it in its gather job and uploads it with the driver's release files
# (ADR 0198); for a release without one, a person does, with `gh release upload`
# (docs/how-to/publish-the-book.md, step 1).
# .github/workflows/pages.yml puts every release's book on the site.
book-file:
    python3 scripts/book-file.py

# The test of the NuGet read on a signed package that ADR 0198's Consequences asks for.
# A copy of the package is signed by `dotnet nuget sign`, with a certificate that
# openssl makes for this run alone. The copy must hold .signature.p7s, and its other
# entries must be the package's, byte for byte. nuget.org adds its signature as that
# same entry, so its package of a release then reads `skip`, not `stop`. Give it a
# release's gathered package, from the artefact `release` of a run of release.yml:
# `gh run download <run> -n release -D target/run`, then
# `just nuget-signed target/run/release/nuget/AppShapes.Cavalry.<version>.nupkg`.
# Needs the .NET SDK and openssl. It signs in to nothing and changes no file outside a
# temporary directory.
nuget-signed PACKAGE:
    python3 scripts/release.py nuget-signed {{quote(PACKAGE)}}

# Fail if a public item, counter, config key or spec/ changed without docs, a page is
# missing from docs/SUMMARY.md, an ADR is malformed, or an accepted ADR was edited. The
# range it checks is described in the script's header. And fail if a changelog entry
# under changelog.d/ has a name or a shape the release's fold could not place (ADR
# 0075). What CI runs.
lint-docs:
    python3 scripts/lint-docs.py
    python3 scripts/changelog.py check

# External links in docs/ and the READMEs, checked online. Not a gate: run it before a
# release.
docs-links:
    command -v lychee >/dev/null || { echo "docs-links: lychee is not installed. brew install lychee, or cargo install --locked lychee" >&2; exit 1; }
    lychee --no-progress docs README.md crates/*/README.md

# Run cavalry doctor against the local driver: the one on the default directory
# (docs/how-to/run-the-driver.md). Exits 1 when a check failed.
doctor:
    cargo run --quiet -p cavalry -- doctor

# The driver on a directory with no room for a log, the "shm exhaustion" of CLAUDE.md's
# gate 3 (ADR 0172, ADR 0175): `dir` is a directory on a filesystem with less room than
# a `cavalry:ipc` log's 192 MiB, as a container's default /dev/shm of 64 MiB is. A
# driver whose directory is under it is asked five times for such a log: each ask is
# error code 12, no log file is left, and the filesystem has afterwards the room it
# had. It is Linux's test: there the driver asks the filesystem for a new file's room
# before it maps it, and is refused. On macOS a file is given its length alone and the
# log is created (work item 505), so the test fails there; on a directory with room it
# fails and says that the directory has room. A test cannot mount a small filesystem
# for itself, so `just test` passes this one over, CI's Linux job mounts 64 MiB and runs
# this, and the test's comment in crates/cavalry-client/tests/publication.rs has the
# container to run it in by hand.
#
# On Linux it then runs the test again as a kernel before 5.14 runs it, one without the
# populate advice, under scripts/no-populate-advice.c: there the pages of a mapping are
# touched one by one, and before ADR 0175 the first touch of a page the filesystem could
# not back killed the driver with a bus error. No runner has such a kernel, so the
# advice is refused for the run. The other tests of that program then run under it too,
# so that a log that does fit is created and used by the path such a kernel takes.
# Last, on Linux, the three tests of crates/cavalry-shm/src/allocate.rs that need a
# tmpfs with no room run in `dir`, which CI's is: the allocation refuses by itself with
# no look at the free room before it, a file written through is refused by a write, and
# a file removed and asked for again at once is given. They run one at a time, since
# each counts the room the others take.
# The recipe fails unless each test it names ran and passed each time: a filter that
# matches no test passes with nothing run.
shm-exhaustion dir:
    #!/usr/bin/env bash
    set -euo pipefail
    no_room() {
        local said
        said=$(CAVALRY_CLIENT_TEST_FULL_DIR={{dir}}/cavalry ${1+"$@"} cargo test -p cavalry-client --test publication a_driver_whose_directory_has_no_room_leaves_no_log_file -- --exact --ignored --nocapture 2>&1) || { echo "$said"; exit 1; }
        echo "$said"
        grep -q "^test result: ok. 1 passed" <<<"$said" || { echo "shm-exhaustion: the test of a driver whose directory has no room did not run; its name is in the justfile's recipe and in crates/cavalry-client/tests/publication.rs" >&2; exit 1; }
    }
    no_room
    if [ "$(uname -s)" = Linux ]; then
        without="${CARGO_TARGET_DIR:-target}/no-populate-advice"
        mkdir -p "$(dirname "$without")"
        cc -O2 -Wall -Wextra -Werror -o "$without" scripts/no-populate-advice.c
        echo "shm-exhaustion: again without the populate advice, as a kernel before 5.14 runs it"
        no_room "$without"
        "$without" cargo test -p cavalry-client --test publication
        echo "shm-exhaustion: the allocation itself in a tmpfs with no room"
        said=$(CAVALRY_SHM_TEST_FULL_DIR={{dir}}/cavalry-shm cargo test -p cavalry-shm --lib allocate::linux::tests -- --ignored --test-threads=1 2>&1) || { echo "$said"; exit 1; }
        echo "$said"
        grep -q "^test result: ok. 3 passed" <<<"$said" || { echo "shm-exhaustion: the three tests of the allocation in a directory with no room did not all run; they are the ignored tests of crates/cavalry-shm/src/allocate.rs" >&2; exit 1; }
        echo "shm-exhaustion: doctor's finding of a driver directory with no room for a log (work item 496)"
        said=$(CAVALRY_CONTROL_TEST_FULL_DIR={{dir}}/cavalry-control cargo test -p cavalry-control --lib doctor::tests::doctor_says_that_a_filesystem_smaller_than_a_log_holds_none -- --exact --ignored 2>&1) || { echo "$said"; exit 1; }
        echo "$said"
        grep -q "^test result: ok. 1 passed" <<<"$said" || { echo "shm-exhaustion: doctor's test of a filesystem smaller than a log did not run; its name is in the justfile's recipe and in crates/cavalry-control/src/doctor.rs" >&2; exit 1; }
    fi

# Miri on the unsafe crate: the layout, cell and conformance tests, which run on plain
# memory. Miri has no file-backed mapping, so the file tests carry
# `#[cfg_attr(miri, ignore)]` and the README's doctest, which creates a file, is left
# out by naming the lib and test targets. Needs `rustup +nightly component add miri`.
miri:
    cargo +nightly miri test -p cavalry-shm --lib --tests

# loom on the publish protocols of every shared layout in cavalry-shm (the counters file,
# the log buffer, the command ring and the broadcast buffer, each in its cells.rs):
# `cfg(loom)` swaps the atomics for loom's, which explores every interleaving of the
# parties. Run it after any change to a protocol in cavalry-shm.
loom:
    RUSTFLAGS="--cfg loom" cargo test -p cavalry-shm --lib --release

# cargo-fuzz over every parser in cavalry-proto, a minute each, on nightly. Not in CI
# (ADR 0008): the no-panic tests in `just test` cover the same property on every
# commit; run this after a parser change and before a release. Needs
# `rustup toolchain install nightly` and `cargo install cargo-fuzz`.
fuzz:
    cargo +nightly fuzz run --fuzz-dir crates/cavalry-proto/fuzz frame_header -- -max_total_time=60
    cargo +nightly fuzz run --fuzz-dir crates/cavalry-proto/fuzz client_protocol -- -max_total_time=60
    cargo +nightly fuzz run --fuzz-dir crates/cavalry-proto/fuzz udp -- -max_total_time=60
    cargo +nightly fuzz run --fuzz-dir crates/cavalry-proto/fuzz channel -- -max_total_time=60
    cargo +nightly fuzz run --fuzz-dir crates/cavalry-proto/fuzz cluster -- -max_total_time=60

# Retire branches whose work is on master, locally and on origin: every branch whose
# pull request merged, or the one named. GitHub deletes a merged pull request's branch
# on origin by itself; the local branch, its worktree and a working branch that never
# became a pull request linger until this runs. Never rebases, force-pushes or aborts a
# merge; a worktree with changes or a merge in progress is named and left alone.
tidy *BRANCH:
    python3 scripts/tidy.py {{BRANCH}}
