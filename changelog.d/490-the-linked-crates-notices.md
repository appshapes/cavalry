- The Python, Node, .NET and Java packages now carry `THIRD-PARTY-NOTICES.txt`: the
  licence notices of the 17 crates the native library and the driver's binary are
  built from, of Rust's standard library, and of Node's N-API headers. It is in the
  wheel's `.dist-info`, at the root of the npm and NuGet packages, and under the jar's
  `META-INF`. `scripts/notices.py` writes the file from `Cargo.lock`. `just lint`
  fails when the file is out of step, and `just package` fails when a package lacks
  it. Packing the .NET client by hand now takes `-p:CavalryNotices=`, naming the file.
  The Go module and the binaries' archive follow with their own work.
  [ADR 0195](docs/decisions/0195-freeze-0-1-0s-surfaces-state-what-0-1-x-promises-and-carry-the-linked-crates-notices.md)
