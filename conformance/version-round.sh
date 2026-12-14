# Sourced by each client's conformance/<client>/run.sh, from the repository's root, after
# it has built target/release/cavalry (conformance/README.md; ADR 0194).
#
#     version_round <client> <command and arguments>
#
# The version round: a client meets a driver it cannot work with as an error. A client
# reads the driver's counters file when it attaches, before it sends a command, and
# refuses a file of another version with `version` (spec/counters-file.md, "What a
# reader rejects"); through the C ABI that is `cavalry_init`'s CAVALRY_ERR_COUNTERS,
# 109, with the core's message, which says which side is the older build and what to do
# (spec/client-protocol.md, "Which driver a client works with").
#
# A client reads the command ring before the counters file, so a directory with no
# command ring is refused as CAVALRY_ERR_NOT_FOUND, and one whose ring holds -1 or a
# stale heartbeat as CAVALRY_ERR_DRIVER_GONE, before the version is read: the round
# needs a driver that runs. This function starts one on a driver directory and a log directory of
# its own, both beside the runner's CAVALRY_DIR, with no cluster member's variables, and
# waits until `cavalry doctor` says it is running. It then writes the counters file's
# version, the header's i32 at offset 8, little-endian (spec/counters-file.md,
# "Header"): first 0, a driver of an older build than the client, then one above the
# file's own, a client of an older build than the driver. After each write it runs
# `<command and arguments> <version written> <the file's own version>` with CAVALRY_DIR
# set to that directory. The command attaches a client of its language, expects its
# error form with code 109 and the core's words for that side, and prints the refusal.
#
# The write races nothing of the driver's. The creator of the counters file writes the
# header's fields before it writes magic, and the header never changes after magic is
# written (spec/counters-file.md, "Header"). The driver creates the counters file first
# and finishes it before it creates the command ring (spec/client-protocol.md, "The
# driver directory"), and `cavalry doctor` says a driver is running only from a command
# ring whose magic is set and whose heartbeat is fresh. So the driver had written its
# header, for the last time, before the write here. No client of this driver is
# attached while the header changes, since each command runs after the write it reads,
# and each write is read back before the command runs.
#
# The driver is stopped with SIGTERM at the end, and on every failure, and both
# directories are removed. A Ctrl-C reaches the driver as it reaches the runner's own,
# since the driver is in the runner's process group; the directories of a run stopped
# that way stay, under the runner's CAVALRY_DIR with `.version` after it.
#
# Returns 1 on any failure, after it has said what failed. Callers run it as
# `version_round ... || exit 1`.
version_round() {
    local client=$1
    shift
    local dir="${CAVALRY_DIR}.version"
    local log="${CAVALRY_DIR}.version.log"
    rm -rf "$dir" "$log"
    echo "conformance/$client: the version round: cavalry run, in the background, on $dir"
    env -u CAVALRY_CLUSTER_MEMBERS -u CAVALRY_CLUSTER_MEMBER_ID \
        target/release/cavalry run --dir "$dir" --log-dir "$log" >"$dir.out" 2>&1 &
    local pid=$!
    local running="" status=0
    for _ in $(seq 1 100); do
        # Doctor's whole output first, then the match, as the runners read it.
        running=$(target/release/cavalry doctor --dir "$dir" --log-dir "$log" 2>/dev/null || true)
        if grep -q 'is running' <<<"$running"; then break; fi
        running=""
        # A driver that has exited will not report running: stop waiting for it.
        if ! kill -0 "$pid" 2>/dev/null; then break; fi
        sleep 0.1
    done
    if [ -z "$running" ]; then
        echo "conformance/$client: the version round's driver did not report running; it said:" >&2
        cat "$dir.out" >&2 || true
        status=1
    fi
    local own=""
    if [ "$status" -eq 0 ]; then
        own=$(od -An -t d4 -j 8 -N 4 "$dir/counters" | tr -d ' ')
        case "$own" in
            '' | *[!0-9]*)
                echo "conformance/$client: the version round read no version from $dir/counters: '$own'" >&2
                status=1 ;;
            *)
                # The write below sets the low byte alone.
                if [ "$own" -ge 255 ]; then
                    echo "conformance/$client: the counters file's version, $own, is above what the round writes; write the four bytes" >&2
                    status=1
                fi ;;
        esac
    fi
    if [ "$status" -eq 0 ]; then
        local version
        for version in 0 $(( own + 1 )); do
            # The i32 as four bytes, the least significant first; both values are below 256.
            printf "\\$(printf '%03o' "$version")\\000\\000\\000" |
                dd of="$dir/counters" bs=1 seek=8 count=4 conv=notrunc 2>/dev/null
            local written
            written=$(od -An -t d4 -j 8 -N 4 "$dir/counters" | tr -d ' ')
            if [ "$written" != "$version" ]; then
                echo "conformance/$client: the version round wrote $version into $dir/counters and read back '$written'" >&2
                status=1
                break
            fi
            # A subshell, so that the command may be a shell function of the runner's.
            if ! (export CAVALRY_DIR="$dir"; "$@" "$version" "$own"); then
                echo "conformance/$client: the version round failed against a counters file of version $version" >&2
                status=1
                break
            fi
        done
    fi
    kill -TERM "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
    rm -rf "$dir" "$log" "$dir.out"
    return "$status"
}
