# clients/go/lib

This directory holds the Cavalry library that the Go module links, in a release's tagged
commit alone. On `master` it holds this file and nothing else (ADR 0193).

## What a release's tag holds here

`go get github.com/appshapes/cavalry/clients/go@v0.1.0` fetches the tree of `clients/go`
at the tag `clients/go/v0.1.0`, and nothing beside it. Go runs no build step of its own,
so the static library that cgo links has to be in that tree. The tag's commit holds one
library for each platform a release supports:

| Platform | File |
| --- | --- |
| Linux on x86-64 | `lib/linux_amd64/libcavalry_ffi.a` |
| macOS on Apple silicon | `lib/darwin_arm64/libcavalry_ffi.a` |

`scripts/go-module.py` makes the tag's commit at a release. Its one parent is the
release's commit on `master`, and it changes files under `clients/go/` alone. It adds
the libraries above. It also replaces `library_linux_amd64.h` and
`library_darwin_arm64.h`. On `master` these two headers stop a build with a message
that names the README. In the tag's commit, each names its library and the library's
SHA-256 instead.

## How to know what a library is

The tag's commit message names two things:

- the commit on `master` that the libraries were built from;
- each library's size and SHA-256.

Each platform's `library_<platform>.h` in the tagged tree says the same. To compare a
library you fetched with what the release recorded:

```sh
git show --no-patch clients/go/v0.1.0
shasum -a 256 lib/linux_amd64/libcavalry_ffi.a lib/darwin_arm64/libcavalry_ffi.a
```

Each library is `cavalry-ffi`'s static library, built in release with one codegen unit
and stripped of its debug information. On Linux it is also stripped of the LLVM
bitcode that `rustc` embeds in each object for a later link-time optimization, which no
link of the module reads. It is built:

- on Linux at glibc 2.28, the floor of ADR 0178;
- on macOS for macOS 11, as the other packages are.

`scripts/go-module.py` refuses a library over 8 MiB, because what a tag holds stays in
the repository's history for good.

## In a checkout

A checkout of the repository links the library that `cargo` built: build with
`-tags cavalry_checkout` (`clients/go/README.md`, "The module"). `.gitignore` ignores
everything here but this file. `python3 scripts/go-module.py lint`, which `just lint`
runs, fails when a file here that is not text is tracked.
