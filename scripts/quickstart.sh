#!/usr/bin/env bash
# The README's ten-minute path, end to end and timed (CLAUDE.md, gate 5). `just
# quickstart` runs it; CI runs it on Linux and macOS. Every step is one the README tells
# a reader to type, running the binaries `cargo build --release` puts under
# `target/release/` where a release would put `cavalry` on the PATH, and the script fails on the first step that does not do what the README says it does.
#
# The driver gets a directory of its own under the temporary directory (or /dev/shm when
# it exists), through CAVALRY_DIR, so that a driver already running for the user on this
# host is left alone, and the directory is removed at the end.
set -euo pipefail

cd "$(dirname "$0")/.."
started=$(date +%s)

if [ -d /dev/shm ]; then base=/dev/shm; else base="${TMPDIR:-/tmp}"; fi
export CAVALRY_DIR="${base%/}/cavalry-quickstart-$$"
# The driver's log directory follows XDG_DATA_HOME (ADR 0025), so the run's recording
# lands beside its driver directory and never under the user's home.
export XDG_DATA_HOME="${CAVALRY_DIR}-data"
# The path without Rust starts its own driver, on a directory of its own.
without="${CAVALRY_DIR}-without-rust"
stubs=""
downloads=""
rm -rf "$CAVALRY_DIR" "$XDG_DATA_HOME" "$without" "$without-data"
cleanup() {
    if [ -n "${driver_pid:-}" ] && kill -0 "$driver_pid" 2>/dev/null; then
        kill -TERM "$driver_pid" 2>/dev/null || true
        wait "$driver_pid" 2>/dev/null || true
    fi
    rm -rf "$CAVALRY_DIR" "$XDG_DATA_HOME" "$without" "$without-data"
    if [ -n "$downloads" ]; then rm -rf "$downloads"; fi
    if [ -n "$stubs" ]; then rm -rf "$stubs"; fi
}
trap cleanup EXIT

step() { printf '\nquickstart: %s\n' "$1"; }

step "1. build the binary and the example (the README's cargo build --release)"
cargo build --release -p cavalry --bin cavalry --example quickstart

cavalry=target/release/cavalry
step "2. cavalry run, in the background, on $CAVALRY_DIR"
"$cavalry" run &
driver_pid=$!
for _ in $(seq 1 100); do
    if "$cavalry" doctor >/dev/null 2>&1; then break; fi
    sleep 0.1
done
running=$("$cavalry" doctor || true)
grep -q 'is running' <<<"$running" || { echo "quickstart: the driver did not report running" >&2; exit 1; }

step "3. the program: record the stream, publish 1,000 messages and read them back, then the same over UDP"
program=$(target/release/examples/quickstart)
printf '%s\n' "$program"
grep -q 'by session .* and received once, in order, in' <<<"$program" || {
    echo "quickstart: the program did not report every message once, in order" >&2; exit 1; }
recording=$(sed -n 's/^quickstart: recording \([0-9]*\) of stream .* stopped;.*/\1/p' <<<"$program")
[ -n "$recording" ] || { echo "quickstart: the program did not report its recording" >&2; exit 1; }
# The third slice's acceptance test (ADR 0039, ADR 0044): the same stream over UDP on
# this host, through the driver's sender and receiver.
grep -q 'over cavalry:udp?endpoint=127.0.0.1:40123 by session .* received once, in order, through the driver' <<<"$program" || {
    echo "quickstart: the program did not report every message once, in order, over UDP" >&2; exit 1; }

step "4. cavalry replay: the recording played back from the durable log"
replayed=$("$cavalry" replay --recording "$recording" --from 0)
tail -2 <<<"$replayed"
grep -q "ended at position 64000: 1000 messages from position 0" <<<"$replayed" || {
    echo "quickstart: the replay did not end at 64000 with 1000 messages" >&2; exit 1; }
grep -q '^63936 e703000000000000$' <<<"$replayed" || {
    echo "quickstart: the thousandth message is not at position 63936 with the body 999" >&2; exit 1; }
[ "$(grep -c '^[0-9]* [0-9a-f]*$' <<<"$replayed")" = 1000 ] || {
    echo "quickstart: the replay did not print 1000 message lines" >&2; exit 1; }

step "5. cavalry doctor"
report=$("$cavalry" doctor)
printf '%s\n' "$report"
grep -q '0 failed' <<<"$report" || { echo "quickstart: doctor reported a failure" >&2; exit 1; }

step "6. stop the driver with SIGTERM"
kill -TERM "$driver_pid"
wait "$driver_pid"
driver_pid=""
if "$cavalry" doctor >/dev/null 2>&1; then
    echo "quickstart: doctor should exit 1 on a closed driver" >&2; exit 1
fi

sixth=$(date +%s)
printf '\nquickstart: the six commands took %s s\n' "$(( sixth - started ))"

# The path without Rust (README.md, "Without Rust"; work item 489, ADR 0196): the driver
# from a release file and the Python client from its wheel, with no cargo. Nothing
# is released yet, so the two downloads have stand-ins made here from what step 1 and
# `cargo build -p cavalry-ffi` built: the release file scripts/binaries.py packs, as the
# release does, and the wheel the Python client's backend writes. They are put in a
# directory outside the checkout, as `curl -fLO` would put them. Every other command is
# the README's, and each is checked to be in the README's block, so that the block and
# this script move together. They run with stubs of cargo, rustc and rustup first on
# the PATH, which answer as a command that is not installed does, so the path passes
# only if it needs none of them. pip asks `rustc --version` for its user agent and goes
# on without it, as it does on a machine with no Rust. Taking the toolchain's directory
# off the PATH instead would take /usr/bin with it where Rust is the system's own.
# A platform the release has no file for, such as Linux on 64-bit ARM, leaves the path
# out with a line, as `just package` leaves out the release file there.
t=""
case "$(uname -s)-$(uname -m)" in
    Linux-x86_64) t=x86_64-unknown-linux-gnu ;;
    Darwin-arm64) t=aarch64-apple-darwin ;;
esac
if [ -z "$t" ]; then
    echo "quickstart: the path without Rust is left out: the release has no file for $(uname -s) on $(uname -m); it has one for Linux on x86-64 and for macOS on Apple silicon"
else
    step "7. without Rust: the stand-ins for the two downloads, the release file and the wheel"
    cargo build --release -p cavalry-ffi --lib
    v=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"$/\1/p' Cargo.toml)
    downloads=$(mktemp -d "${TMPDIR:-/tmp}/cavalry-quickstart-downloads-XXXXXX")
    python3 scripts/binaries.py pack target/release/cavalry "$downloads" | sed '$d'
    wheel=$(python3 clients/python/cavalry_package.py "$downloads")
    echo "quickstart: the stand-ins: $downloads/cavalry-$v-$t.tar.gz and its .sha256, and $(basename "$wheel")"

    readme_block=$(sed -n '/^### Without Rust$/,/^## License$/p' README.md)
    program=$(python3 - <<'READER'
import re
text = open("README.md", encoding="utf-8").read()
section = text[text.index("### Without Rust"):]
block = re.search(r"^cavalry-venv/bin/python - <<'PY'\n(.*?)^PY$", section, flags=re.S | re.M)
spec = __import__("importlib.util").util.spec_from_file_location("readme", "conformance/python/readme.py")
reader = __import__("importlib.util").util.module_from_spec(spec)
spec.loader.exec_module(reader)
own, expected = reader.example()
if block is None or block.group(1) != own:
    raise SystemExit("quickstart: README.md's program without Rust is not clients/python/README.md's example, "
                     "byte for byte; keep the two the same")
print(own, end="")
READER
    )
    verify='if command -v sha256sum >/dev/null; then sha256sum -c cavalry-$v-$t.tar.gz.sha256; else shasum -a 256 -c cavalry-$v-$t.tar.gz.sha256; fi'
    for line in "$verify" 'tar -xzf cavalry-$v-$t.tar.gz' 'cavalry-$v-$t/cavalry run &' \
        'python3 -m venv cavalry-venv && cavalry-venv/bin/python -m pip install cavalry-client==$v' \
        "cavalry-venv/bin/python - <<'PY'" 'cavalry-$v-$t/cavalry doctor' 'kill -TERM $!'; do
        grep -qF -- "$line" <<<"$readme_block" || { echo "quickstart: README.md's path without Rust has no line \`$line\`" >&2; exit 1; }
    done

    # The stubs: each says it is not installed and exits 127, as the shell does for a
    # command it cannot find. They live under TMPDIR and not beside the driver's
    # directory, which is on /dev/shm on Linux: where that is mounted noexec, the shell
    # would pass over a stub and run the real tool.
    stubs=$(mktemp -d "${TMPDIR:-/tmp}/cavalry-quickstart-no-rust-XXXXXX")
    for tool in cargo rustc rustup; do
        printf '#!/bin/sh\necho "%s: not installed on the path without Rust (a stub of scripts/quickstart.sh)" >&2\nexit 127\n' \
            "$tool" > "$stubs/$tool"
        chmod +x "$stubs/$tool"
    done
    (
        cd "$downloads"
        export PATH="$stubs:$PATH" CAVALRY_DIR="$without" XDG_DATA_HOME="$without-data"
        for tool in cargo rustc rustup; do
            [ "$(command -v "$tool")" = "$stubs/$tool" ] || {
                echo "quickstart: the PATH finds $(command -v "$tool") for $tool, not the stub in $stubs" >&2; exit 1; }
        done
        step "8. without Rust: check and unpack the release file, start its driver"
        if command -v sha256sum >/dev/null; then sha256sum -c "cavalry-$v-$t.tar.gz.sha256"; else shasum -a 256 -c "cavalry-$v-$t.tar.gz.sha256"; fi
        tar -xzf "cavalry-$v-$t.tar.gz"
        "cavalry-$v-$t/cavalry" run &
        driver_pid=$!
        trap 'kill -TERM "$driver_pid" 2>/dev/null || true; wait "$driver_pid" 2>/dev/null || true' EXIT
        report=""
        for _ in $(seq 1 100); do
            report=$("cavalry-$v-$t/cavalry" doctor 2>&1 || true)
            if grep -q 'is running' <<<"$report"; then break; fi
            sleep 0.1
        done
        grep -q 'is running' <<<"$report" || {
            printf '%s\n' "$report"; echo "quickstart: the driver from the release file did not start within 10 s" >&2; exit 1; }
        step "9. without Rust: the Python client in an environment of its own, and its program"
        # The stand-in for `pip install cavalry-client==$v`: the same name and version,
        # from the wheel above and no index.
        python3 -m venv cavalry-venv
        cavalry-venv/bin/python -m pip install --quiet --no-index "$wheel"
        printed=$(cavalry-venv/bin/python - <<<"$program")
        printf '%s\n' "$printed"
        grep -qx '1000 messages over cavalry:ipc, position 64000' <<<"$printed" || {
            echo "quickstart: the Python program did not print the README's line" >&2; exit 1; }
        step "10. without Rust: cavalry doctor, then stop the driver"
        # The README says doctor exits 0 on a healthy driver: keep its status, print the
        # report, and require both.
        status=0
        report=$("cavalry-$v-$t/cavalry" doctor 2>&1) || status=$?
        grep -q ' 0 failed' <<<"$report" || { printf '%s\n' "$report"; echo "quickstart: doctor reported a failure" >&2; exit 1; }
        tail -1 <<<"$report"
        [ "$status" -eq 0 ] || { printf '%s\n' "$report"; echo "quickstart: doctor exited $status, and the README says it exits 0" >&2; exit 1; }
        kill -TERM "$driver_pid"
        wait "$driver_pid"
        trap - EXIT
    )
    printf '\nquickstart: the path without Rust took %s s\n' "$(( $(date +%s) - sixth ))"
fi
printf '\nquickstart: the ten-minute path took %s s\n' "$(( $(date +%s) - started ))"
