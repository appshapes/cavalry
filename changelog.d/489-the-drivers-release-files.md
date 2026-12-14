- The driver runs without a Rust toolchain: from a release's version on, each release
  attaches `cavalry-<version>-<target>.tar.gz` and its `.sha256` to its GitHub
  Release, for Linux on x86-64 (glibc 2.28 or later) and macOS 11 or later on Apple
  silicon, holding the `cavalry` binary, `LICENSE`, `THIRD-PARTY-NOTICES.txt` and a
  `README.md`. No
  release is published yet ([Without Rust](README.md#without-rust);
  [ADR 0196](docs/decisions/0196-ship-the-driver-as-one-release-file-for-each-platform.md)).
- `just quickstart` also runs the README's path without Rust, with `cargo`, `rustc` and
  `rustup` answering as commands that are not installed: the driver from its release
  file, and the Python client's example from its wheel in a new environment.
- `just package` also packs the driver's release file and checks it as a download: its
  sum, its files, the floor, and the unpacked driver started, checked by `cavalry
  doctor` and stopped
  ([Check the driver's release files](docs/how-to/check-the-drivers-binaries.md)).
