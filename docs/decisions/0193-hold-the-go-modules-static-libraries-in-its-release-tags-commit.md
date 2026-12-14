# 0193. Hold the Go module's static libraries in its release tag's commit alone

- **Status:** Accepted
- **Date:** 2026-12-14
- **Invariants affected:** 3, 5, 6
- **Supersedes:** none

## Context

The Go client, `github.com/appshapes/cavalry/clients/go`, links `cavalry-ffi`'s static
library through cgo. Until work item 486 its cgo flags named
`../../target/release/libcavalry_ffi.a` and `../../crates/cavalry-ffi/include`, paths
outside the module, so it built only in a checkout after `cargo build`. Work item 486
asks that `go get` on the module's path give a module that builds, with no checkout
beside it, and that CI build the README's example from a copy of `clients/go` alone.

Three facts of Go decide the shape of it (`go help modules`, `go help goproxy`):

- `go get` fetches the module's tree at a version's tag, `clients/go/v0.1.0` for a
  module in the directory `clients/go`, and nothing outside that directory.
- Go runs no step of the module's own at `go get` or at build: no script, no download,
  no `cargo`. What cgo links has to be a file of the module's tree, or a file the user
  put on the system.
- Go's module proxy and its checksum database keep the first tree they see for a
  version, for good. A tag that is wrong once cannot be replaced: its version is spent.

`cargo build --release -p cavalry-ffi --lib` writes a library of 19,884,744 bytes for
macOS on Apple silicon, most of it debug information. Stripped, it is 3,378,208 bytes,
and zlib, which git uses to store a file, makes that 967,581 bytes. For Linux on
x86-64, built at the floor, it is 25,480,418 bytes, and 5,923,858 stripped of its
debug information and of the LLVM bitcode `rustc` embeds in each object; on Linux on
Arm the same library is 6,331,372 bytes stripped and 1,282,913 compressed. A release
that supports the two platforms of ADR 0166 adds about 2.3 MB to the repository's
history: macOS's 967,581 compressed bytes and, for Linux, Arm's 1,282,913. `library`
prints each library's compressed size, the x86-64 one's in every run of `just package`
on Linux. These numbers are for one codegen unit; see Evidence.

## Decision

A release's tag of the Go module, `clients/go/v<version>`, points at a commit made on the
release's commit by `scripts/go-module.py`, and only that tag reaches it. That commit
has the release's commit as its one parent and changes files under `clients/go/` alone.
It adds the stripped static library of each platform as
`clients/go/lib/<goos>_<goarch>/libcavalry_ffi.a`. It replaces each platform's
`library_<goos>_<goarch>.h` with a header that names the library and its SHA-256.
`master` holds no library. On `master` that header is a guard whose `#error` stops a
build and names `clients/go/README.md#the-module`. So `go get ...@master`, or a build
on a platform the tag holds no library for (`link_other.go`, Android and iOS among
them), fails at compile time with a message that names the README. A build with cgo
off is the one Go stops before any message of the module's: every file of the module
uses cgo. A checkout builds with `-tags cavalry_checkout`
and links `target/release/libcavalry_ffi.a`.

The script holds the rest of the decision:

- **A size bound.** It refuses a library over 8 MiB, which refuses a library as `cargo`
  builds it, with its debug information, by a factor of more than two.
- **The build.** It builds each library with one codegen unit and strips it. On Linux,
  at the glibc floor of ADR 0178, `strip --strip-debug --remove-section=.llvmbc
  --remove-section=.llvmcmd` drops its debug information and the LLVM bitcode `rustc`
  embeds in each object. On macOS, for macOS 11, the target of the other packages,
  `strip -S` drops its debug information. A library that still holds bitcode is
  refused.
- **The commit's shape.** It refuses a commit with more than one parent, one that
  changes a file outside `clients/go/`, one that lacks a platform's library, a library
  over the bound, a header that does not name its library's SHA-256, and a trial's
  commit. The tag's version is the one the release's commit holds.
- **A check before the tag.** It builds the README's example from the commit's
  `clients/go` alone. Go fetches the module from a proxy of files that serves that
  commit's tree as the module's zip. The example is built with no build tag and none
  of the caller's Go settings. It runs against a driver, which must be running, and
  must print the line the commit's README promises. Two controls follow: the module
  without its library must fail to link for want of it, and the release's own
  `clients/go` must stop at its guard. The check builds for the platform it runs on,
  so the release runs it on each platform.
- **The record.** The commit's message names the release's commit and each library's
  size and SHA-256.
- **The push.** It checks the commit's shape, refuses a tag the remote already has, and
  runs the check above on its own platform before it pushes. It pushes the one tag and
  no other.

`just package` runs the whole of it on `HEAD` for one platform, and pushes to a bare
repository in a temporary directory. `just lint` fails on a tracked file under
`clients/go/lib/` that is not text. Work item 491 runs the script at the release.

## Alternatives considered

- **A, the libraries in the release tag's commit alone (chosen).** The cost is about
  2.3 MB of history for each release, reached from the tags, so every clone
  fetches it; a shallow or single-branch clone does not. It needs no account and no
  second repository, keeps the module's path, and `go get` alone builds.
- **B, a second repository for the module.** The tags and their libraries would not
  weigh on this repository's clones. It needs the owner's hand twice: the repository,
  and a key for the release's run to push to it with. It also moves the module's path
  away from the client's source, which is generated here, so every release copies the
  generated tree across. This is where the module goes if the cost of A grows; see
  Consequences.
- **C, the user supplies the library.** The module would link a library the user built
  with `cargo` or downloaded, named by `CGO_LDFLAGS`. `go get` alone would not build,
  which fails work item 486's "Done when". Every Go user would need a Rust toolchain
  or a download by hand, and a mismatch between the library and the module's header
  would be theirs to find.
- **D, fetch the library at build.** Go runs nothing at `go get` or at build, so there
  is no step to fetch it in. `go generate` runs only when a user runs it, in a module's
  own checkout, and never in a dependency.
- **Libraries on `master` too.** Each change to `cavalry-ffi` would add two libraries to
  the history of every branch. A pull request would carry binaries a reviewer cannot
  read. And `master`'s libraries would differ from its source between builds. The
  guard on `master`, and the commit made at the release from the release's own commit,
  keep one library for each release.

## Evidence

Measured on 2026-12-14. The Mac is an Apple silicon laptop with macOS 26. Linux is
GitHub's `ubuntu-24.04` runner, at the floor's image of `scripts/floor.sh`.

- **Size.** With the workspace's release profile, the macOS library was 20,367,232
  bytes as built and 3,828,856 after `strip -S`. That stripped library does not link
  (next item). With one codegen unit it is 19,884,744 bytes as built, 3,378,208
  stripped, and 967,581 compressed. For Linux on x86-64 at the floor: 25,480,418 as
  built and 5,923,858 stripped (trial run 49255101090).
- **The codegen unit.** With several codegen units, LLVM gives a function that two units
  share, made local to the crate, a `.llvm.<number>` suffix. Apple's `strip -S` drops
  the suffix, so the stripped library held 11 names twice, for example
  `drop_glue<ClientError>`, and the link failed with "11 duplicate symbols". With one
  codegen unit no name has the suffix (0 of them in `nm`), and the stripped library
  links. It ran the README's example, which printed
  `1000 messages over cavalry:ipc, position 64000`.
- **The bitcode.** On Linux, `strip --strip-debug` left the library at 15,979,946 bytes,
  over the bound. 10,023,684 bytes of a 16,413,196-byte library on Linux on Arm were
  `.llvmbc`, the LLVM bitcode `rustc` embeds in each object for a later link-time
  optimization. cgo's link does not read it. Removed with `--remove-section=.llvmbc`,
  the library was 6,331,372 bytes, and a C program linked with it called
  `cavalry_abi_version()` and printed 8. Fat LTO did not make it smaller: stripped of
  its debug information alone, it was 18,789,052 bytes with it and 16,413,196 without.
  Apple's objects hold no such
  section, and the script refuses a library that holds `.llvmbc`.
- **The trial.** `scripts/go-module.py trial` passed on the Mac in 19 s. It built the
  library, made the commit, and built the example from the commit's `clients/go`
  served by a proxy of files, with no build tag. The example ran against a driver. The
  module without its library failed to link. `HEAD`'s own `clients/go` stopped at its
  guard with the message that names the README. Then it pushed to a bare repository
  and checked again from there. On Linux at the floor it passed 20 times in a row, 25 s
  to 35 s each (run 49255101090). There the example needed glibc 2.28 at most, and a
  control showed that `library` refuses to build on the runner's own glibc, 2.39.

## Consequences

- `go get github.com/appshapes/cavalry/clients/go@v0.1.0` builds on Linux x86-64 and on
  macOS on Apple silicon with Go and a C compiler alone, and the program runs with
  nothing of Cavalry installed beside it.
- Each release adds about 2.3 MB to the history every clone fetches, for good.
  Deleting a tag later does not take it out of clones already made, and Go's proxy
  keeps the version.
- `master`'s Go module does not build without `-tags cavalry_checkout`, so every `go`
  command in a checkout takes it: `conformance/go/run.sh`, the generator's `go vet`,
  and the README's example.
- A header change regenerates the module's copy, `clients/go/cavalry.h`. `just
  lint-clients` fails until it is regenerated.
- The script leaves room for more files under `clients/go/`, the licence notices that
  work item 490 decides among them. It refuses a file outside that directory.
- Revisit when the platforms grow past two, or when a stripped library passes 8 MiB,
  or when a release's libraries add more than 5 MB of history. Option B is where the
  module then goes.

## References

- Work item 486, its ruling of 2026-12-14 with the four options, and its eight
  conditions.
- ADR 0166 (the clients' packages and their two platforms), ADR 0178 (the glibc floor).
- `scripts/go-module.py`, `scripts/go-module-test.py`, `scripts/package.sh`,
  `clients/generate_go.py`, `clients/go/README.md` ("The module"),
  `clients/go/lib/README.md`.
- Work item 491, the release that runs the script and pushes the first tag.
