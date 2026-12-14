#!/usr/bin/env bash
# The clients' packages, each built with the native library inside and installed as a
# user installs it (work item 469, the first part of work item 369; ADR 0166). `just
# package` runs it; CI runs it on Linux for every pull request and every commit on
# `master`, and on macOS each week at `master`'s head and at no other time, as it runs
# the other gates (ADRs 0170 and 0182). Before a release a Mac runs it in `just
# pre-release` (docs/how-to/check-a-commit-before-a-release.md).
#
# Five clients' packages: the Python client's, the .NET client's, the JVM client's and
# the Node client's (each client's README, "The package"), and the Go module's
# (clients/go/README.md, "The module"); and the driver's binary, as the release file a
# release attaches to its GitHub Release. The script builds the driver and cavalry-ffi's
# shared library in release, starts a driver on a directory of its own, and runs
# scripts/package-python.py, which builds the wheel, installs it into a new environment
# outside the checkout, runs the client README's example there against this driver, and
# shows that the same wheel without its library fails; then scripts/package-dotnet.py,
# which does the same for the .NET client's NuGet package; then scripts/package-jvm.py,
# which does the same for the JVM client's jar; then scripts/package-node.py, which does
# the same for the Node client's package; then `scripts/go-module.py trial`, which makes
# a release's tagged commit of the Go module for this platform and builds the README's
# example from it alone; then `scripts/binaries.py`, which packs the driver's release file and
# runs the binary from it unpacked outside the checkout (ADR 0196). A client's package
# joins here with a script of its own. Last, scripts/publish-dry-run.py dry-runs the
# publish of the nine crates (ADR 0192).
#
# On Linux all of this runs at the floor, glibc 2.28, in the container that
# scripts/floor.sh starts, which needs Docker (ADR 0178;
# docs/how-to/build-a-native-artefact-at-the-floor.md).
#
# Nothing is published. Only the last step reads a package index: the publish dry run
# reads crates.io's, to resolve the nine crates' dependencies.
set -euo pipefail
cd "$(dirname "$0")/.."

# On Linux the whole of this runs at the floor, glibc 2.28, in the container that
# scripts/floor.sh starts: what is built below is linked there, and the package is
# installed and run there (ADR 0178). On macOS it runs as it is.
# scripts/floor.sh sets CAVALRY_AT_FLOOR to the floor's glibc, and this system is the
# floor's container when that is the glibc it has: a variable left in a shell does not
# keep the run on the host.
if [ "$(uname -s)" = Linux ] && [ "${CAVALRY_AT_FLOOR:-}" != "$(ldd --version 2>/dev/null | sed -n '1s/.* //p')" ]; then
    exec scripts/floor.sh bash scripts/package.sh
fi

if [ -d /dev/shm ]; then base=/dev/shm; else base="${TMPDIR:-/tmp}"; fi
export CAVALRY_DIR="${base%/}/cavalry-package-$$"
export CAVALRY_LOG_DIR="${CAVALRY_DIR}.log"
rm -rf "$CAVALRY_DIR" "$CAVALRY_LOG_DIR"
cleanup() {
    if [ -n "${driver_pid:-}" ] && kill -0 "$driver_pid" 2>/dev/null; then
        kill -TERM "$driver_pid" 2>/dev/null || true
        wait "$driver_pid" 2>/dev/null || true
    fi
    rm -rf "$CAVALRY_DIR" "$CAVALRY_LOG_DIR"
}
trap cleanup EXIT

echo "package: build the driver and the library"
cargo build --release -p cavalry --bin cavalry
cargo build --release -p cavalry-ffi --lib

# The floor's check (ADR 0178): neither file may need a newer glibc than the floor's,
# nor load a library a system of the floor may lack. Here it is true by how they were
# built; the check is what fails when the image, the toolchain or a dependency moves.
if [ "$(uname -s)" = Linux ]; then
    python3 scripts/glibc-floor.py target/release/libcavalry_ffi.so target/release/cavalry
fi

echo "package: cavalry run, in the background, on $CAVALRY_DIR"
target/release/cavalry run &
driver_pid=$!
for _ in $(seq 1 100); do
    if target/release/cavalry doctor >/dev/null 2>&1; then break; fi
    sleep 0.1
done
# Doctor's whole output first, as scripts/quickstart.sh reads it (conformance/c/run.sh).
running=$(target/release/cavalry doctor || true)
grep -q 'is running' <<<"$running" || { echo "package: the driver did not report running" >&2; exit 1; }

echo "package: the Python client's package, with $(python3 --version)"
python3 scripts/package-python.py

# The .NET client's package (work item 483; clients/dotnet/README.md, "The package"):
# AppShapes.Cavalry, packed with the library under runtimes/<rid>/native/, restored from
# a folder into a new project outside the checkout, and the README's example run there;
# then the same package without its library, which must fail. At the floor the .NET SDK
# is the host's, which scripts/floor.sh mounts as a tool root.
# From a Mac, scripts/floor.sh runs this in the floor's container with a toolchain it
# installs there (CAVALRY_FLOOR_INSTALL), and the Mac's own .NET SDK cannot run in a
# Linux container: there alone the .NET package is left out, and the line says so. On
# Linux a missing SDK fails the gate. The SDK's version is printed by
# scripts/package-dotnet.py, which runs `dotnet --version` with the environment the
# floor needs, invariant globalization, and says whether the SDK is not on the path or
# does not run: run here, without it, the floor's SDK would fail for want of ICU.
if [ -n "${CAVALRY_FLOOR_INSTALL:-}" ] && ! command -v dotnet >/dev/null 2>&1; then
    echo "package: the .NET client's package is left out: this is the floor's container started from a Mac, where the Mac's .NET SDK cannot run; just package builds it on macOS itself and on Linux"
else
    echo "package: the .NET client's package"
    python3 scripts/package-dotnet.py
fi

# The JVM client's jar (work item 484; clients/jvm/README.md, "The package"):
# com.appshapes:cavalry, built with the JDK's own javac and jar, with the library under
# com/appshapes/cavalry/native/<rid>/, and the README's example run from a directory
# outside the checkout with the jar alone; on Linux a java.io.tmpdir mounted noexec,
# which must be refused with the client's error; then the same jar without its library,
# which must fail. At the floor the JDK is the host's, which scripts/floor.sh mounts as a
# tool root. From a Mac, as for .NET, the Mac's JDK cannot run in the floor's Linux
# container, and there alone the jar is left out. The JDK's version is printed by
# scripts/package-jvm.py, which runs `java -version` and says whether the JDK is not on
# the path or does not run.
if [ -n "${CAVALRY_FLOOR_INSTALL:-}" ] && ! command -v java >/dev/null 2>&1; then
    echo "package: the JVM client's jar is left out: this is the floor's container started from a Mac, where the Mac's JDK cannot run; just package builds it on macOS itself and on Linux"
else
    echo "package: the JVM client's jar"
    python3 scripts/package-jvm.py
fi

# The Node client's package (work item 485; clients/node/README.md, "The package"):
# @appshapes/cavalry, packed by npm with the addon under prebuilds/<platform>-<arch>/,
# installed from the tarball alone into a new project outside the checkout with no
# install script, and the README's example run there; then the same package without its
# prebuilds, which must fail. The addon is built by npm's own node-gyp against the
# headers Node ships with, so nothing is downloaded. At the floor Node is the host's,
# which scripts/floor.sh mounts as a tool root; from a Mac, as for the jar, the Mac's
# Node cannot run in the floor's Linux container, and there alone the package is left out.
if [ -n "${CAVALRY_FLOOR_INSTALL:-}" ] && ! command -v node >/dev/null 2>&1; then
    echo "package: the Node client's package is left out: this is the floor's container started from a Mac, where the Mac's Node cannot run; just package builds it on macOS itself and on Linux"
else
    echo "package: the Node client's package"
    python3 scripts/package-node.py
fi

# The Go module (work item 486; ADR 0193; clients/go/README.md, "The module"): Go
# fetches a module's tree at its tag and builds it with no step of its own, so a
# release's tagged commit holds the static library of each platform, and master holds
# none. `scripts/go-module.py trial` builds this platform's library, stripped, makes
# that commit on HEAD, and checks it as Go's proxy would serve it: the README's example,
# a new program outside the checkout that requires the module from a proxy of files that
# serves the commit's clients/go alone, built with no build tag and run against this
# driver; then the same module without its library, which must fail to link, and HEAD's
# own clients/go, which must stop at its guard with the message that names the README.
# Last it pushes the commit as the tag to a bare repository in a temporary directory, and
# checks it again from there. Nothing reaches origin and no ref of the checkout moves. At
# the floor Go is the host's, which scripts/floor.sh mounts as a tool root; from a Mac,
# as for the jar, the Mac's Go cannot run in the floor's Linux container, and there alone
# the module is left out.
if [ -n "${CAVALRY_FLOOR_INSTALL:-}" ] && ! command -v go >/dev/null 2>&1; then
    echo "package: the Go module is left out: this is the floor's container started from a Mac, where the Mac's Go cannot run; just package builds it on macOS itself and on Linux"
else
    echo "package: the Go module, with $(go version)"
    python3 scripts/go-module.py trial
fi

# The driver's binary, as its release file (work item 489; ADR 0196):
# cavalry-<version>-<target>.tar.gz, the binary built above with LICENSE,
# THIRD-PARTY-NOTICES.txt and a README, and its .sha256 beside it in target/package/.
# `scripts/binaries.py check` unpacks it outside the checkout as a download, checks the
# floor (glibc 2.28, or macOS 11), and runs the unpacked binary as a driver of its own,
# beside this one, until `doctor` says it runs and it stops on SIGTERM. The release has
# a file for Linux on x86-64 and for macOS on Apple silicon alone. Elsewhere, such as in
# the floor's container started from a Mac on Apple silicon, which is Linux on arm64, or
# on an Intel Mac, the release file is left out with a line.
case "$(uname -s)-$(uname -m)" in
    Linux-x86_64 | Darwin-arm64) release_file=yes ;;
    *) release_file="" ;;
esac
if [ -z "$release_file" ]; then
    echo "package: the driver's release file is left out: this is $(uname -s) on $(uname -m), and the release has a file for Linux on x86-64 and for macOS on Apple silicon alone"
else
    echo "package: the driver's binary, as its release file"
    packed=$(python3 scripts/binaries.py pack target/release/cavalry target/package)
    sed '$d' <<<"$packed"
    python3 scripts/binaries.py check "$(tail -1 <<<"$packed")"
fi

# The crates' publish, dry (work item 488; ADR 0192): the nine crates' manifests checked
# for what crates.io refuses and cargo does not, then `cargo publish --workspace
# --dry-run`, which packages each crate, verifies it by building it against the ones
# packaged before it, and stops at each upload, in dependency order; then their
# documentation as docs.rs builds it, for each docs.rs target installed. Nothing is
# published and no token is used. It needs cargo 1.90 or later, and crates.io's index.
echo "package: the crates' publish, dry, with $(cargo --version)"
python3 scripts/publish-dry-run.py
