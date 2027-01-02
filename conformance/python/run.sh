#!/usr/bin/env bash
# Builds the driver and cavalry-ffi's shared library in release, starts a driver on a
# directory of its own, runs conformance/python/quickstart.py through clients/python with
# the runner's Python 3, then clients/python/README.md's example through
# conformance/python/readme.py; then conformance/python/image.py, the image round (work
# item 922); then conformance/python/version.py, the version round,
# beside a driver of its own whose counters file says another version
# (conformance/version-round.sh; ADR 0194); then starts three cluster members on the
# loopback, each a
# `cavalry run` in a member's role, and runs conformance/python/committed_log.py beside
# one of them, member 1 unless it joined late (conformance/log-member.sh), the client's
# committed log against a cluster (spec/c-abi.md, version 2; ADR 0070), and then
# conformance/python/cluster.py, the cluster round: the client's service beside each
# member and its session on the first driver (spec/c-abi.md, versions 4, 5 and 7; ADR
# 0124; ADR 0157);
# then conformance/python/snapshot.py, the snapshot round, beside the same three members
# on the log the cluster round left (spec/c-abi.md, version 6; ADR 0149); then
# conformance/python/howto.py, the program of docs/how-to/take-a-services-snapshot.md as
# that page's steps run it, beside three members of its own, and
# conformance/python/howto_timers.py, the program of
# docs/how-to/schedule-a-services-timer.md, beside three more; then
# conformance/python/closed.py, the closed round: a service's poll after its driver's
# stop, on the first driver, which the program stops itself (ADR 0155); and cleans up.
# `just conformance` runs this after conformance/c (clients/README.md; ADR 0046, card
# 205). Nothing is installed: ctypes is in the standard library.
set -euo pipefail
cd "$(dirname "$0")/../.."

if [ -d /dev/shm ]; then base=/dev/shm; else base="${TMPDIR:-/tmp}"; fi
export CAVALRY_DIR="${base%/}/cavalry-conformance-python-$$"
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

echo "conformance/python: build the driver and the library"
cargo build --release -p cavalry --bin cavalry
cargo build --release -p cavalry-ffi --lib

# The Python client loads the library at the path in CAVALRY_FFI_LIBRARY when that is set,
# before it looks in the checkout. A value from the caller's shell, as one left after a
# packaged library was tried by hand, would have this runner test that library and say
# ok of it. So the runner names the library it has just built (work item 504). The README's
# example is the one program that runs without it, as the reader runs it, so that the
# client's own search for the checkout's library is tested too (readme.py).
case "$(uname -s)" in Darwin) suffix=dylib ;; *) suffix=so ;; esac
export CAVALRY_FFI_LIBRARY="$PWD/target/release/libcavalry_ffi.$suffix"
# One thing comes before the variable for the Python client: a library packaged beside
# the module, as in a wheel (clients/python/README.md, "The package"). A checkout has
# none; one left there would be loaded and not the library built above, so the runner
# stops and says so.
packaged=$(find clients/python/cavalry -maxdepth 1 -name 'libcavalry_ffi.*' | head -n 1)
if [ -n "$packaged" ]; then
    echo "conformance/python: $packaged is beside the module, and the client loads it before any other: this runner would test it and not the library it has just built. Remove it." >&2
    exit 1
fi

echo "conformance/python: cavalry run, in the background, on $CAVALRY_DIR"
target/release/cavalry run &
driver_pid=$!
for _ in $(seq 1 100); do
    if target/release/cavalry doctor >/dev/null 2>&1; then break; fi
    sleep 0.1
done
# Doctor's whole output first, as scripts/quickstart.sh reads it (conformance/c/run.sh).
running=$(target/release/cavalry doctor || true)
grep -q 'is running' <<<"$running" || {
    echo "conformance/python: the driver did not report running" >&2; exit 1; }

echo "conformance/python: run quickstart.py with $(python3 --version)"
PYTHONPATH=clients/python python3 conformance/python/quickstart.py

# The README's example against the same driver: it fails unless the program prints the
# line the README says the reader will see (conformance/python/readme.py).
echo "conformance/python: run clients/python/README.md's example"
python3 conformance/python/readme.py

# The image round, on the same driver: an image kept past its subscription's next poll or
# close is refused before the library is called (spec/c-abi.md, "Lifetimes"; work item 922).
echo "conformance/python: run image.py"
python3 conformance/python/image.py

# The version round (conformance/version-round.sh; ADR 0194): a client meets a driver it
# cannot work with as an error. A driver of the round's own, whose counters file is
# written to version 0 and then to one above its own; the client is refused each time,
# with CAVALRY_ERR_COUNTERS and the core's words for the older side.
. conformance/version-round.sh
version_round python python3 conformance/python/version.py || exit 1

# The committed log: three members of one cluster, each with five loopback ports, its own
# driver directory and its own log directory, started together as
# docs/how-to/run-a-cluster.md starts them. A member's output goes to a file beside its
# directories, printed if the cluster does not form or the round fails.
#
# The sixteen ports, fifteen for the members and one for the session's response channel,
# are counted out of 10000 to 19999, never bound to be chosen, as
# `loopback_ports` in crates/cavalry/tests/cli.rs counts its own: a port found by binding
# to port 0 is one of those the kernel gives each driver's own send sockets, so another
# member could be given it before its owner binds it. The shell's process id picks where
# the count starts, through that function's hash, so each runner starts elsewhere.
echo "conformance/python: cavalry run, three cluster members, in the background, under $cluster"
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
    echo "conformance/python: member 1 did not close its election in 60 s; the members said:" >&2
    cat "$cluster"/member-*.out >&2 || true
    exit 1
}

# The committed log round beside one member and the recording that holds its log:
# member 1, unless it joined its leader's log late and so holds its log in two
# recordings, and then another (conformance/log-member.sh; ADR 0103). The round is run
# again, at most three rounds in all, when a later term moved that member's log to
# another of its recordings after the choice (conformance/committed-log-round.sh).
. conformance/committed-log-round.sh
committed_log_round python committed_log.py "$cluster" python3 conformance/python/committed_log.py || exit 1

# The cluster round, after the committed log's: a service beside each member and a
# session on the runner's first driver. The committed log round left the cluster as it
# found it, one entry, the term's first.
echo "conformance/python: run cluster.py, a service beside each member and a session on $CAVALRY_DIR"
python3 conformance/python/cluster.py "$cluster" "$CAVALRY_CLUSTER_MEMBERS" "$response" || {
    echo "conformance/python: cluster.py failed; the members said:" >&2
    cat "$cluster"/member-*.out >&2 || true
    exit 1
}

# The snapshot round, on the log the cluster round left: `cavalry snapshot` asks the
# leader for a snapshot, each member's service takes one through the client, and a
# new service beside each member starts from it (spec/c-abi.md, version 6; ADR 0146;
# ADR 0147).
echo "conformance/python: run snapshot.py, a service's snapshot and its start from one beside each member"
python3 conformance/python/snapshot.py "$cluster" target/release/cavalry || {
    echo "conformance/python: snapshot.py failed; the members said:" >&2
    cat "$cluster"/member-*.out >&2 || true
    exit 1
}

# The how-to's program, as its page's steps run it, beside three members of its own:
# the round's members list a snapshot whose state is the round's, not the page's. Its
# fifteen ports are counted on from the sixteen above.
echo "conformance/python: run docs/how-to/take-a-services-snapshot.md's program beside three members of its own"
python3 conformance/python/howto.py target/release/cavalry "$cluster/how-to" "$(( start + 16 ))" || {
    echo "conformance/python: howto.py failed; its members said:" >&2
    cat "$cluster"/how-to/member-*.out >&2 || true
    exit 1
}

# The timers how-to's program, as its page's steps run it, beside three members of its
# own: the page's first position is that of a cluster that has committed nothing else.
# Its fifteen ports are counted on from the thirty-one above.
echo "conformance/python: run docs/how-to/schedule-a-services-timer.md's program beside three members of its own"
python3 conformance/python/howto_timers.py target/release/cavalry "$cluster/how-to-timers" "$(( start + 31 ))" || {
    echo "conformance/python: howto_timers.py failed; its members said:" >&2
    cat "$cluster"/how-to-timers/member-*.out >&2 || true
    exit 1
}

# The closed round, last, since it stops the first driver: a poll of a service whose
# client is closed is one answer, -1 with CAVALRY_ERR_CLOSED (spec/c-abi.md, "cluster
# service"; ADR 0155). The program sends the driver its SIGTERM, by the process id.
echo "conformance/python: run closed.py, a service's poll after its driver's stop, on $CAVALRY_DIR"
python3 conformance/python/closed.py "$driver_pid"
wait "$driver_pid" 2>/dev/null || true
