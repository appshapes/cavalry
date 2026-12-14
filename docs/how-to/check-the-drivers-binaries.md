# Check the driver's release files

A how-to page: one task, packing the driver's binary into the file a release attaches
to its GitHub Release, and checking that file as a user who downloads it would use it.
`just package` does both on every runner where it runs, Linux for every pull request
among them. This page is for running them alone, and for reading their failures. Why
the driver ships this way is
[ADR 0196](../decisions/0196-ship-the-driver-as-one-release-file-for-each-platform.md).
How a user runs the file is the README's
[path without Rust](../../README.md#without-rust).

A release file is `cavalry-<version>-<target>.tar.gz`, a gzip-compressed tar file,
with `cavalry-<version>-<target>.tar.gz.sha256` beside it. It holds one directory,
`cavalry-<version>-<target>/`, and in it four files: the `cavalry` binary, `LICENSE`,
`THIRD-PARTY-NOTICES.txt` and a short `README.md`. These pages call it a release file
and never an archive: in Cavalry, as in Aeron, the archive is the driver's
recordings. There are two targets:

| Target | Built | Runs on |
| --- | --- | --- |
| `x86_64-unknown-linux-gnu` | At the glibc floor, in the container of `scripts/floor.sh` ([how-to](build-a-native-artefact-at-the-floor.md)) | Linux on x86-64 with glibc 2.28 or later |
| `aarch64-apple-darwin` | On a Mac, for macOS 11, Rust's default | macOS 11 or later on Apple silicon |

## Prerequisites

- A checkout of this repository. Every command below runs at its root.
- Python 3.9 or later.
- `THIRD-PARTY-NOTICES.txt` at the root, which every artefact carries ([ADR
  0195](../decisions/0195-freeze-0-1-0s-surfaces-state-what-0-1-x-promises-and-carry-the-linked-crates-notices.md)).
  `python3 scripts/notices.py` writes it.
- For the Linux file, Docker, as for any artefact at the floor, and `objdump`, which
  the package `binutils` holds. The floor's container has both.

## Steps

1. Build the driver. On a Mac:

   ```sh
   # ignore: builds the workspace in release, several minutes
   cargo build --release -p cavalry --bin cavalry
   ```

   On Linux, build it at the floor and run the next two steps there too, with
   `scripts/floor.sh` in front of each command, as `just package` does.

2. Pack it. The second argument is the directory to write into:

   ```sh
   # ignore: needs the binary of step 1
   python3 scripts/binaries.py pack target/release/cavalry target/package
   ```

   It prints a line with the file's size and its SHA-256, then the file's path.

3. Check the file:

   ```sh
   # ignore: needs the file of step 2, and starts a driver
   python3 scripts/binaries.py check target/package/cavalry-0.1.0-aarch64-apple-darwin.tar.gz
   ```

   The check unpacks the file in a temporary directory outside the checkout, as a
   download. It checks that the `.sha256` names the file and matches it, that the
   file holds the four files and nothing else, and that `LICENSE` and the notices are
   the checkout's. Then it checks the floor: glibc 2.28 at most on Linux, or macOS
   11 on macOS. It runs `cavalry --help`. Last it starts the unpacked binary as a
   driver on a directory of its own, waits up to 10 s for `cavalry doctor` to say the
   driver is running, needs no failed check, stops the driver with SIGTERM, and needs
   `doctor` to exit 1 on the closed driver. A driver already running on the machine
   is not touched. The check runs the binary, so it checks the release file of the
   platform it runs on alone: a Mac checks the macOS file, and Linux on x86-64 the
   Linux file.

Or run all of `just package`, which does steps 1 to 3 after the clients' packages.

## How to verify it worked

Step 3 exits 0 and prints two lines like these, from a Mac:

```text
binaries: cavalry-0.1.0-aarch64-apple-darwin.tar.gz: its SHA-256 matches its .sha256; it holds cavalry, LICENSE, THIRD-PARTY-NOTICES.txt and README.md alone, the two the checkout's; <unpacked>/cavalry-0.1.0-aarch64-apple-darwin/cavalry loads on macOS 11.0 and later
binaries: the unpacked cavalry ran as a driver: `cavalry doctor` said it was running and `0 failed, 0 warnings`; it exited 0 on SIGTERM, and `doctor` then exited 1
```

On Linux the first line carries the floor's check instead of the macOS version:
`glibc-floor: <unpacked>/... needs glibc 2.28 at most, and the floor is 2.28; it loads
...`. `doctor` may report warnings there, such as a small
`/dev/shm` on a runner; a warning does not fail the check.

The same binary packs to the same bytes: run step 2 twice and compare the two files
with `cmp`. A user checks a download with `sha256sum -c
cavalry-0.1.0-<target>.tar.gz.sha256`, or `shasum -a 256 -c` with the same file on a
system without `sha256sum`; either prints the file's name and `OK`.

## When it does not work

Every message begins with `binaries:` and ends with this page's path.

- **`... is neither an ELF file for x86-64 nor a Mach-O file for arm64`.** The binary
  is for a platform the release has no file for, such as Linux on 64-bit ARM: the
  floor's container started from a Mac on Apple silicon is one. `just package` leaves
  the file out there, with a line that says so. Pack the Linux file on Linux on
  x86-64.
- **`... is for x86_64-unknown-linux-gnu, and this is Darwin on arm64`.** `check`
  runs the binary, so it checks a release file on the platform the file is for.
  Check the Linux file on Linux on x86-64, at the floor, as `just package` does.
- **`... is ... bytes, over the bound of 12582912`.** The binary holds the debug
  information. Build it with cargo's release profile, as in step 1.
- **`the repository's THIRD-PARTY-NOTICES.txt ... cannot be read`.** Write it with
  `python3 scripts/notices.py`, then pack again.
- **`... is named ..., and the release's are ...`, `...'s LICENSE is not the
  checkout's LICENSE`, or the same for `THIRD-PARTY-NOTICES.txt`.** The checkout
  changed after the file was packed: the workspace's version in `Cargo.toml`, or the
  licence or the notices, which `python3 scripts/notices.py` rewrites. Pack again from
  the checkout as it is now, then check.
- **`... holds [...] in cavalry-.../, not [...]`, `...'s cavalry is not executable`,
  or `... is named for ..., and its cavalry is built for ...`.** The file was made or
  changed by something other than `pack`, or renamed. Pack it again.
- **`the release file's .sha256, ..., cannot be read`.** The `.sha256` is not beside
  the release file. Keep the two together: download both, or pack again.
- **`... is not a gzip-compressed tar file`** or **`...'s name does not end in
  .tar.gz`.** The path is not a release file, or the download is cut short. Download
  it again, or pack again.
- **`... .sha256 reads ...`.** The sum file does not match the file, or names another
  file. Pack again: the two are written together, and a file copied or renamed
  without its sum fails here.
- **`... holds '...', and the release file holds the directory ... and four files in
  it alone`.** The file holds a link, another directory, or a path that leaves its
  directory. `scripts/binaries.py pack` never writes such a file: make it again with
  `pack`.
- **`` `objdump` did not run ``**, **`` `objdump -p ...` exited ... ``** or
  **`` `otool -l ...` did not run ``.** The check reads the binary's floor with them,
  and the message says what the tool printed. Install `binutils` on Linux, or Apple's
  command line tools on a Mac, `xcode-select --install`.
- **`... needs glibc 2.34: it asks for ...`.** The binary was linked on a newer
  system than the floor. Build it at the floor, as
  [the floor's how-to](build-a-native-artefact-at-the-floor.md) says.
- **`... loads on macOS 12.0 and later, and the release promises macOS 11`.** The
  build set a newer deployment target. Unset `MACOSX_DEPLOYMENT_TARGET` and build
  again.
- **`` `cavalry --help` from the release file exited ... ``** or **`the driver
  exited ... at its start`.** The binary does not run here. The message shows what
  it printed.
- **`` `cavalry ...` did not finish in 10 s ``.** `--help` or `doctor` hung. That
  is a bug in the binary, and it blocks the release; run the same command by hand on
  the unpacked binary to see where it waits.
- **`` `cavalry doctor` did not say the driver is running within 10 s ``.** The
  unpacked driver did not start, or did not create its directory. The message shows
  what `doctor` printed; run the unpacked binary with `run` by hand to see why.
- **`` `cavalry doctor` exited ... on the running driver ``.** A check of `doctor`
  failed. The message shows the report: each failed line names the docs section that
  explains it.
- **`the driver did not exit within 10 s of SIGTERM`**, or **`exited ... on
  SIGTERM`.** The driver did not stop cleanly: that is a bug in the driver, and it
  blocks the release. The second message shows what the driver printed.
- **`` `cavalry doctor` exited ... on the closed driver, and it exits 1 there ``.**
  `doctor` found a driver running after this one stopped: the driver left its
  directory as if it were still running. That is a bug in the driver or in `doctor`,
  and it blocks the release.
- **`the temporary directory, ..., is inside the checkout`.** `TMPDIR` points into
  the checkout, and the check would not show a download outside it. Set `TMPDIR` to
  a directory outside the checkout.
