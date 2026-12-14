#!/usr/bin/env bash
# Builds the driver and cavalry-ffi's static library in release, vets, builds and tests the
# Go client (cgo against the header and the library; nothing from a module proxy), its
# tests being the subscription table at its bound, the trampolines' refusal of a slot
# the table does not hold and what a cluster service's trampoline answers for its entry,
# which need no driver; checks that
# its generated files are gofmt's, starts a driver on a directory of its own, runs
# conformance/go/quickstart through clients/go with the runner's Go, then
# clients/go/README.md's example through conformance/go/readme; then conformance/go/version,
# the version round, beside a driver of its own whose counters file says another version
# (conformance/version-round.sh; ADR 0194); then starts three cluster
# members on the loopback, each a `cavalry run` in a member's role, and runs beside one of
# them, member 1 unless it joined late (conformance/log-member.sh), the package's one
# test that needs a member, a committed log's open with the table
# full, and then conformance/go/committed_log, the client's committed log against a
# cluster (spec/c-abi.md, version 2; ADR 0070), and then conformance/go/cluster, the
# cluster round: the client's service beside each member and its session on the first
# driver (spec/c-abi.md, versions 4, 5 and 7; ADR 0124; ADR 0157), and then
# conformance/go/snapshot, the snapshot round: a service's snapshot and its start from one
# beside the same three members, on the log the cluster round left (spec/c-abi.md, version
# 6; ADR 0149); then conformance/go/closed, the closed round: a service's poll after its
# driver's stop, on the first driver, which the program stops itself (ADR 0155); and
# cleans up.
# `just conformance` runs this after conformance/node (clients/README.md; ADR 0046, card
# 207).
set -euo pipefail
cd "$(dirname "$0")/../.."

if [ -d /dev/shm ]; then base=/dev/shm; else base="${TMPDIR:-/tmp}"; fi
export CAVALRY_DIR="${base%/}/cavalry-conformance-go-$$"
export CAVALRY_LOG_DIR="${CAVALRY_DIR}.log"
cluster="${CAVALRY_DIR}.cluster"
rm -rf "$CAVALRY_DIR" "$CAVALRY_LOG_DIR" "$cluster"
member_pids=""
cleanup() {
    for pid in ${driver_pid:-} $member_pids; do
        if kill -0 "$pid" 2>/dev/null; then
            kill -TERM "$pid" 2>/dev/null || true
            wait "$pid" 2>/dev/null || true
        fi
    done
    rm -rf "$CAVALRY_DIR" "$CAVALRY_LOG_DIR" "$cluster"
}
trap cleanup EXIT

echo "conformance/go: build the driver and the library"
cargo build --release -p cavalry --bin cavalry
cargo build --release -p cavalry-ffi --lib

# Go's build cache does not see a C library that cgo links by its path (`go help cache`,
# "does not detect changes to C libraries imported with cgo"): with no Go source changed,
# `go run` hands back the program it linked with the library of an earlier build, and
# this runner would test that library and not the one built above. So the contents of
# the library and of the header are named in the build's own flags, which the cache does
# account for: a define that the client's C never reads, so that the package is compiled
# against this header, and the linker's value of `linked.Library`, so that every program
# is linked again, with this library. Each program that links the library then holds
# itself to it: `linked.Check` (conformance/go/linked) stops one whose value is not the
# one exported here, as when a `-ldflags` on a `go` line of this file, which replaces the
# one in GOFLAGS, has taken the value away. What `go env` reports is kept, so that a
# caller's own flags stay, except a caller's `-ldflags`, which this one replaces (work
# item 503).
library=$(git hash-object target/release/libcavalry_ffi.a)
header=$(git hash-object crates/cavalry-ffi/include/cavalry.h)
CGO_CFLAGS="$(go env CGO_CFLAGS) -DCAVALRY_FFI_HEADER_IS=$header"
# Every build here is a checkout's: -tags cavalry_checkout links the library cargo built
# above, where a build of the module from a release's tag links the one the tag holds
# (clients/go/README.md, "The module"; ADR 0193).
GOFLAGS="$(go env GOFLAGS) -tags=cavalry_checkout -ldflags=-X=github.com/appshapes/cavalry/conformance/go/linked.Library=$library"
export CGO_CFLAGS GOFLAGS CAVALRY_GO_LINKED_LIBRARY="$library"

echo "conformance/go: vet, build and test the client with $(go version)"
unformatted=$(gofmt -l clients/go conformance/go)
if [ -n "$unformatted" ]; then
    echo "conformance/go: not gofmt's: $unformatted; the generator writes gofmt's own layout, so fix clients/generate_go.py" >&2
    exit 1
fi
(cd clients/go && go vet ./... && go build ./... && go test -count=1 ./...)

echo "conformance/go: cavalry run, in the background, on $CAVALRY_DIR"
target/release/cavalry run &
driver_pid=$!
for _ in $(seq 1 100); do
    if target/release/cavalry doctor >/dev/null 2>&1; then break; fi
    sleep 0.1
done
# Doctor's whole output first, as scripts/quickstart.sh reads it (conformance/c/run.sh).
running=$(target/release/cavalry doctor || true)
grep -q 'is running' <<<"$running" || {
    echo "conformance/go: the driver did not report running" >&2; exit 1; }

echo "conformance/go: run quickstart"
(cd conformance/go && go run ./quickstart)

# The README's example against the same driver: it fails unless the program prints the
# line the README says the reader will see (conformance/go/readme).
echo "conformance/go: run clients/go/README.md's example"
(cd conformance/go && go run ./readme)

# The version round (conformance/version-round.sh; ADR 0194): a client meets a driver it
# cannot work with as an error. A driver of the round's own, whose counters file is
# written to version 0 and then to one above its own; the client is refused each time,
# with CAVALRY_ERR_COUNTERS and the core's words for the older side.
. conformance/version-round.sh
version_go() { (cd conformance/go && go run ./version "$@"); }
version_round go version_go || exit 1

# The committed log: three members of one cluster, each with five loopback ports, its own
# driver directory and its own log directory, started together as
# docs/how-to/run-a-cluster.md starts them (conformance/python/run.sh is the shape). A
# member's output goes to a file beside its directories, printed if the cluster does not
# form or the round fails.
#
# The fifteen ports are counted out of 10000 to 19999, never bound to be chosen, as
# `loopback_ports` in crates/cavalry/tests/cli.rs counts its own: a port found by binding
# to port 0 is one of those the kernel gives each driver's own send sockets, so another
# member could be given it before its owner binds it. The shell's process id picks where
# the count starts, through that function's hash, so each runner starts elsewhere.
echo "conformance/go: cavalry run, three cluster members, in the background, under $cluster"
mkdir -p "$cluster"
start=$(( ($$ * 2654435761) % 10000 ))
CAVALRY_CLUSTER_MEMBERS=""
for id in 0 1 2; do
    member="$id"
    for i in 0 1 2 3 4; do
        member="$member,127.0.0.1:$(( 10000 + (start + id * 5 + i) % 10000 ))"
    done
    CAVALRY_CLUSTER_MEMBERS="${CAVALRY_CLUSTER_MEMBERS:+$CAVALRY_CLUSTER_MEMBERS|}$member"
done
export CAVALRY_CLUSTER_MEMBERS
response="cavalry:udp?endpoint=127.0.0.1:$(( 10000 + (start + 15) % 10000 ))"
for id in 0 1 2; do
    CAVALRY_CLUSTER_MEMBER_ID=$id target/release/cavalry run --dir "$cluster/member-$id" \
        --log-dir "$cluster/member-$id-log" >"$cluster/member-$id.out" 2>&1 &
    member_pids="$member_pids $!"
done
# Doctor's whole output first, then the match, as above: doctor exits 1 on any failed
# finding, and a `grep -q` that ends at its match can fail doctor's write, so under
# pipefail a pipe of the two could fail for a cluster whose election had closed.
formed=""
for _ in $(seq 1 600); do
    election=$(CAVALRY_CLUSTER_MEMBER_ID=1 target/release/cavalry doctor --dir "$cluster/member-1" \
        --log-dir "$cluster/member-1-log" 2>/dev/null || true)
    if grep -q 'election closed' <<<"$election"; then formed=yes; break; fi
    sleep 0.1
done
[ -n "$formed" ] || {
    echo "conformance/go: member 1 did not close its election in 60 s; the members said:" >&2
    cat "$cluster"/member-*.out >&2 || true
    exit 1
}

# The member the package's test below reads beside: member 1, unless it joined its
# leader's log late and so holds its log in two recordings, and then another
# (conformance/log-member.sh; ADR 0103). The test needs a member with a log and checks
# no recording, so one choice serves it; the committed log round after it chooses for
# itself.
chosen=$(conformance/log-member.sh "$cluster") || {
    echo "conformance/go: no member holds its log in one recording; the members said:" >&2
    cat "$cluster"/member-*.out >&2 || true
    exit 1
}
read -r member recording <<<"$chosen"

echo "conformance/go: the package's test of a committed log's open with the table full, beside member $member"
# The test must have run and passed: `go test` exits 0 for a name that matches nothing and
# for a test that skipped itself, so its own line is asked for.
bound=$(cd clients/go && CAVALRY_GO_MEMBER_DIR="$cluster/member-$member" go test -count=1 -run '^TestACommittedLogAtTheTablesBound$' -v ./... 2>&1) || {
    echo "$bound"
    echo "conformance/go: the package's test failed beside member $member; the members said:" >&2
    cat "$cluster"/member-*.out >&2 || true
    exit 1
}
echo "$bound"
grep -q '^--- PASS: TestACommittedLogAtTheTablesBound ' <<<"$bound" || {
    echo "conformance/go: TestACommittedLogAtTheTablesBound did not run and pass beside member $member: it was renamed in clients/generate_go.py, or it skipped itself; fix the name here or CAVALRY_GO_MEMBER_DIR above" >&2
    exit 1
}

# The committed log round beside one member and the recording that holds its log, run
# again, at most three rounds in all, when a later term moved that member's log to
# another of its recordings after the choice (conformance/committed-log-round.sh). Go
# runs the program from its module's directory.
. conformance/committed-log-round.sh
go_committed_log() {
    (cd conformance/go && go run ./committed_log "$@")
}
committed_log_round go committed_log "$cluster" go_committed_log || exit 1

# The cluster round, after the committed log's: a service beside each member and a
# session on the runner's first driver. The committed log round left the cluster as it
# found it, one entry, the term's first.
echo "conformance/go: run cluster, a service beside each member and a session on $CAVALRY_DIR"
(cd conformance/go && go run ./cluster "$cluster" "$CAVALRY_CLUSTER_MEMBERS" "$response") || {
    echo "conformance/go: cluster failed; the members said:" >&2
    cat "$cluster"/member-*.out >&2 || true
    exit 1
}

# The snapshot round, on the log the cluster round left: `cavalry snapshot` asks the
# leader for a snapshot, each member's service takes one through the client, and a
# new service beside each member starts from it (spec/c-abi.md, version 6; ADR 0146;
# ADR 0147; ADR 0149). The binary's path is given whole: the round runs in
# conformance/go.
echo "conformance/go: run snapshot, a service's snapshot and its start from one beside each member"
(cd conformance/go && go run ./snapshot "$cluster" "$OLDPWD/target/release/cavalry") || {
    echo "conformance/go: snapshot failed; the members said:" >&2
    cat "$cluster"/member-*.out >&2 || true
    exit 1
}

# The closed round, last, since it stops the first driver: a poll of a service whose
# client is closed is one answer, -1 with CAVALRY_ERR_CLOSED (spec/c-abi.md, "cluster
# service"; ADR 0155). The program sends the driver its SIGTERM, by the process id.
echo "conformance/go: run closed, a service's poll after its driver's stop, on $CAVALRY_DIR"
(cd conformance/go && go run ./closed "$driver_pid")
wait "$driver_pid" 2>/dev/null || true
