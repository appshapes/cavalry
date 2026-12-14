# 0196. Ship the driver as one release file for each platform

- **Status:** Accepted
- **Date:** 2026-12-14
- **Invariants affected:** 5, 6
- **Supersedes:** none

## Context

Every client needs a driver on its host: one `cavalry run`, which every client in any
language connects to through shared memory. Until work item 489 the only way to get
that binary was a Rust toolchain: `cargo build` in a checkout, or `cargo install
cavalry` once the crates are published (ADR 0192). So the ten-minute path of the
README needed Rust even for a reader who writes Python, and each client's README said
that `cavalry run` "still comes from a checkout". Invariant 5 asks that `cavalry`
works on a laptop and on a cloud VM with no arguments. A reader without Rust could not
reach that point.

The clients' packages already run without Rust. The wheel, the NuGet package, the jar,
the npm package and the Go module at its tag each carry `cavalry-ffi`'s library for
Linux on x86-64 at the glibc floor and for macOS on Apple silicon from macOS 11 (ADRs
0166, 0178, 0193). ADR 0194 ties a client of one release to the driver of the same
release. ADR 0195 decides that every artefact carries `THIRD-PARTY-NOTICES.txt` and
names this work item's binaries among them. Work item 491 builds the release's
workflow, which tags `v<version>` and publishes the packages. In Aeron, the media
driver is a program of its own too, `aeronmd` in C and `MediaDriver` in Java, apart from
the client libraries.

The word for the file matters. In Cavalry, as in Aeron, "archive" names the driver's
recordings: each client's README says "a `Recording` and a `Replay` wrap the driver's
archive". So the file this decision ships is called the driver's *release file* on
every page, and never an archive. ADR 0195's "the binaries' archive" is this release
file.

## Decision

Each release attaches one release file for each platform to its GitHub Release at the
tag `v<version>`. The file is `cavalry-<version>-<target>.tar.gz`, with
`cavalry-<version>-<target>.tar.gz.sha256` beside it in the form `sha256sum -c` and
`shasum -a 256 -c` read, for two targets: `x86_64-unknown-linux-gnu`, built at the
glibc floor, 2.28, and `aarch64-apple-darwin`, built for macOS 11. The file holds one
directory, `cavalry-<version>-<target>/`, and in it the `cavalry` binary as cargo's
release profile builds it, `LICENSE`, `THIRD-PARTY-NOTICES.txt` and a short
`README.md`, nothing else. `scripts/binaries.py pack` makes it, with the same bytes
from the same binary and files. `scripts/binaries.py check` unpacks it outside the
checkout and checks its sum, its entries, the floor and `--help`. Then it runs the
unpacked binary as a driver until `cavalry doctor` reports no failed check, and stops
it with SIGTERM. `just package` runs both: on Linux at the floor, for every change,
and on macOS each week and before a release (ADRs 0170 and 0182).
The clients' packages do not carry the driver. The README's ten-minute path gains a
second path, "Without Rust": download and verify the release file, `cavalry run &`,
`pip install cavalry-client`, the Python client's example, `cavalry doctor`. `just
quickstart` runs that path with stubs of `cargo`, `rustc` and `rustup` first on the
`PATH`, which answer as commands that are not installed. Until a release
exists it uses two stand-ins, the release file packed from the checkout's binary and
the wheel built from it. Work item 491 uploads the files. This decision publishes
nothing.

## Alternatives considered

- **The driver inside each client's package.** pip alone would put a `cavalry`
  command on the `PATH`; npm, NuGet, Maven and Go have no common way to do it. Five
  copies of one binary would be released, and a host that runs a Python program and a
  Java program would hold two drivers of possibly different releases, where one driver
  serves every client of a host (ADR 0194). It lost on all three counts.
- **`cargo install cavalry` alone.** It works once the crates are published (ADR
  0192), and it stays a way to get the driver. It needs a Rust toolchain and a build
  of several minutes, which is what this work item removes for a reader of another
  language.
- **An install script, `curl ... | sh`, or a package manager's formula (Homebrew, a
  Debian package).** Each is a further surface to maintain and to secure, and each
  sits on top of a release file like this one. Left for after 0.1.0. A `.zip` for
  Windows is not built: Cavalry has no Windows target.
- **A fully stripped binary.** `strip` removes the symbols that name the functions of
  a panic's backtrace. On macOS it saves 416,032 bytes of 3,169,360, and 73,610 bytes
  of the compressed file, 6%. The names are worth more to a user who reports a crash.
- **A static binary for Linux, built against musl.** It would run on any Linux
  without a glibc floor. Every other artefact of Cavalry is built at the glibc floor
  (ADR 0178), and a second C library would be a second set of system behaviours to
  test. The floor, glibc 2.28, is RHEL 8's, and Debian 10, Ubuntu 20.04 and every later
  release of each have it or newer (ADR 0178).

## Evidence

- **Sizes.** On macOS on Apple silicon the binary is 3,169,360 bytes and its release
  file about 1,151,500 bytes. On Linux at the floor, built on GitHub's hosted runner,
  the binary is 3,685,360 bytes and its release file about 1,254,650 bytes, with a
  notices file of 70 bytes in the place of the real one, which adds about 4.6 KB
  compressed, as it did on macOS. A release file's size moves by a few bytes from one
  commit to the next, since its entries carry the commit's date. A full `strip` would
  make the macOS binary 2,753,328 bytes and the Linux binary 3,130,016. `pack` refuses a
  binary over 12 MiB: one that big holds what it should not, such as the debug
  information.
- **The floor and the control.** `check` read the Linux binary as needing glibc 2.28
  at most. A binary built on the runner's own glibc, 2.39, was refused with the
  functions that need it, which is the control. On macOS, `otool -l` reads `minos
  11.0`, Rust's default for the target.
- **Twenty runs of `check` in a row**, which each start the unpacked driver, at the
  change's code on 2026-12-14:
  - on GitHub's hosted Linux runner at the floor, 20 of 20, 308 to 332 ms each, with
    `doctor` reporting `0 failed, 2 warnings` (throwaway run 49299981816);
  - on an Apple silicon Mac, 20 of 20 twice, 386 to 403 ms each, with `doctor`
    reporting `0 failed, 0 warnings`.

  An earlier run at a first draft, 49295091972, passed 20 of 20 too.
- **`just quickstart` with the second path, 20 of 20 in a row** on the hosted Linux
  runner (the same run), 15 to 47 s each. The path without Rust took 6 s on the first
  run, which builds `cavalry-ffi`'s library, and 2 to 3 s on the others. On the Mac,
  20 of 20, 15 to 21 s each, the path without Rust 2 to 3 s, at a one-minute load of
  5.4 to 8.1.
- **Cost in CI.** `pack` takes under 1 s and `check` 0.33 s on the runner, inside
  `just package`, which builds the driver already. The second path adds 6 s to `just
  quickstart`, whose first path took 22 s in the same run.
- **The same bytes.** Two `pack` runs on one binary gave the same file: the entries
  are sorted, owned by user 0, and dated by `HEAD`'s commit, and the gzip header's
  date is 0.

## Consequences

- A reader without Rust runs the driver and a client in a few minutes, from two
  downloads. Each client's README now says where the driver comes from.
- The release has two more files to build, check and upload for each platform.
  Work item 491's workflow builds them on the runners `just package` already uses and
  uploads them with the packages.
- `just package` fails on a release file that lacks the notices, holds an extra
  entry, misses the floor, or holds a driver that does not start and stop cleanly.
- The README's program for the path without Rust is the Python client's example, byte
  for byte, and `just quickstart` fails if the two differ.
- A third platform, such as Linux on 64-bit ARM, is a new target in `binaries.py`, in
  the README's path and in the release's workflow. Until then `just package` and `just
  quickstart` leave the release file and the path out there, with a line that says so.
- The macOS binary is signed ad hoc by the linker, as every binary for Apple silicon
  must be, and not by a developer's certificate, and Apple has not notarized it. So
  macOS may refuse it from a file a web browser downloaded and marked as quarantined.
  The README says how to download it with `curl`, which sets no such mark, and how to
  remove the mark. Signing and notarizing need an Apple developer account, the
  owner's, and are not part of this decision.
- **Revisit** when a user asks for an install command or a package manager, when a
  user cannot run the macOS binary for want of notarization, or when Cavalry adds a
  platform. The release file stays the source either of those would
  start from.

## References

- Work item 489, which carried this decision; the leader's ruling on its design and
  conditions is a comment there. Work item 491 uploads the files.
- `scripts/binaries.py`, `scripts/binaries-test.py`, `scripts/package.sh`,
  `scripts/quickstart.sh`.
- `README.md`, "Without Rust"; `docs/how-to/check-the-drivers-binaries.md`.
- ADR 0166 (the Python package), ADR 0178 (the glibc floor), ADR 0192 (the crates'
  publish), ADR 0193 (the Go module's tag), ADR 0194 (a client and its driver), ADR
  0195 (the notices).
