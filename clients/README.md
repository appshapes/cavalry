# clients

The language clients over the C ABI (`spec/c-abi.md`; ADR 0046, ADR 0051): thin
wrappers, each generated from the committed header
`crates/cavalry-ffi/include/cavalry.h`, each passing one conformance runner on both CI
runners, all released together. Everything a message does happens in `cavalry-ffi` and
the Rust behind it; a client here turns the ABI's handles into the forms its language's
users expect and nothing more.

## How a client is generated

`python3 clients/generate.py <language>` reads the header, the eleven opaque handle
types, the thirteen structs with their fields, the fragment handler's type, the 96
functions with their return and parameter types and the 103 defines, and writes the
client's package: the binding, which declares every function and struct to the
language's foreign-function layer, and the client's own code, the wrapper types that
hold invariant 2's per-message rules between the user's code and the ABI. The
generator writes every file of the package; nothing in a package is edited by hand.
`just generate-clients` writes every package; commit what it writes. `just lint`
regenerates each package in memory and fails when a committed file differs, naming the
command that fixes it. The generator writes Python (`python/`, by `write_python` in
`generate.py`), Node (`node/`, by `generate_node.py` beside it, which `generate.py`
imports), Go (`go/`, by `generate_go.py`), the JVM (`jvm/`, by `generate_jvm.py`) and
.NET (`dotnet/`, by `generate_dotnet.py`).

## What every client must pass

- `just conformance` runs the client's runner under `conformance/<language>/`: the
  ten-minute path's shape through the client, publish and subscribe over `cavalry:ipc`
  and `cavalry:udp`, record and replay, every message once and in order, the
  fragment handler's header fields against `spec/frame.md`'s vectors, a package of
  another ABI version refused when it loads the library, the calls `spec/c-abi.md`
  refuses during a claim or a poll leaving the client's state as they found it, and a
  report,
  printed and never gated, from two rounds that check nothing else. The one-way p50,
  p99, p99.99 and max, over 100,000 messages so that ten samples lie above the p99.99,
  with the runtime's allocation counters off. The allocations per message on the
  client's side of the boundary, the client's code and the runtime's together,
  counted with what the runtime counts, switched on for that round alone and read
  with nothing else between the two reads; the README says which objects a message
  makes and frees that such a net count cannot see. Where the runtime frees what a
  message makes natively later than a collection, as Node does when its event loop
  turns, the runner counts what is held, shows that the loop the client's README
  gives keeps it bounded, and fails when it does not (invariant 3).
- `conformance/<language>/run.sh` runs the client README's example as written against
  the runner's driver, and fails unless it prints the line the README says the reader
  will see (`conformance/python/readme.py` is the shape).
- `just lint` runs `scripts/lint-api.py`, which compares the public declarations of each
  client with those of the last release of the same minor version, by its tag. One that
  is gone or reads otherwise fails it, because a patch release breaks no client's public
  API (ADR 0195). A new one passes, except in an interface or in a Go struct whose fields
  are all exported, where it breaks a program. `python3 scripts/lint-api.py --print go`
  prints what the script reads of a client.
- `just lint` runs `clients/lint.py` over the generated per-message functions, the
  wrapper of each of the ABI's eighteen, in every client (`crates/cavalry-ffi/README.md`: the
  claim, the reserved value, the commit and abort, the offer, the poll and the
  header's values; the committed log's poll and an entry's position, ADR 0070; and a
  cluster session's offer, its poll and a reply's values, with the client's session
  object, and a cluster service's poll, an entry's values, its reply and its action,
  with its service object, ADR 0124; and the two that schedule and cancel a service's
  timer, ADR 0157, which are `schedule_timer` and `cancel_timer` on the Python
  service, `scheduleTimer` and `cancelTimer` on the Node and the JVM services, and
  `ScheduleTimer` and `CancelTimer` on the Go and the .NET services),
  and each
  trampoline that calls the user's handler: no lock, no `await`, no raise, in
  the language's forms, in the function's own body or in any function of the package
  it calls. An argument reader that the rule names may raise, for the functions the
  rule names with it and before the function's ABI call: it refuses an argument
  that the ABI's parameter cannot take, in the Python client an integer its
  parameter cannot hold
  ([ADR 0162](../docs/decisions/0162-refuse-in-a-generated-client-an-integer-argument-its-parameter-cannot-hold-before-the-abi-is-called.md)).
  The Node addon's readers are held the same way in its C: a reader is called by a
  function the addon gives N-API, which N-API calls with the caller's arguments,
  by that function itself and before its ABI call, and never by a trampoline or a
  function one calls. The JVM and the .NET client have one reader each, of a count
  below zero, named with the claim and the four polls and held to a line before the
  method's ABI call
  ([ADR 0164](../docs/decisions/0164-refuse-a-count-below-zero-in-the-go-the-jvm-and-the-dotnet-client-before-the-abi-is-called.md)).
  The Go client refuses such a count in its C shim, with no panic.
  A poll's own raise, once its ABI call has returned, is the other one allowed
  (below).
  Generated code of the client in another language on the same path is read
  in that language's forms, as the Node addon's C is. It fails on generated code in a
  language it has no rules for, on a package in which it finds none of the
  per-message functions, and on one that is missing.
- The client's README answers the four questions every crate README answers, with the
  ten-minute path's program in its language as the example, and records the
  runtime's side of the boundary: how the runtime calls the fragment handler back,
  what that costs in locks, allocations and system calls per message and when the
  runtime frees what it allocated, whether the view over a
  claimed slice is one object per publication or a new one per claim, and where an
  exception the user's handler raises goes.
- A client with a session object and a service object runs the cluster round in its
  runner (`conformance/README.md`, "The cluster round"). The two objects have one
  shape in every client (ADR 0124): a session's handler is given a reply's payload
  and its values; a service's handler is given a session message's payload, the
  entry's values and the service, and what it returns is its action; and a service's
  handler that fails has its entry aborted, so the poll ends at it, raises once the
  ABI has returned, and the next poll hands the entry over again. Every client has
  both.
- A client whose service object takes a snapshot runs the snapshot round in its
  runner (`conformance/README.md`, "The snapshot round"). The three calls have one
  shape in every client (ADR 0149): `snapshot_due` gives the snapshot's log position
  or nothing; `snapshot` takes the program's bytes and gives whether the snapshot
  was written; and `restore` gives the restored code and the state together, the
  state a copy the caller owns. Each of the five clients has them.

## The package a user installs

A user installs a client from its language's package, with the native library inside,
and a client finds that library in its own package before it looks anywhere else
([ADR 0166](../docs/decisions/0166-carry-the-native-library-inside-a-clients-package-and-look-for-it-there-first.md)).
The Python client is the first with such a package: the generator writes its manifest,
`python/pyproject.toml`, its build backend, `python/cavalry_package.py`,
`python/LICENSE`, a copy of the repository's that the wheel carries, and
`python/THIRD-PARTY-NOTICES.txt`, a copy of the notices of the code the library is
built from, which it carries too
([ADR 0195](../docs/decisions/0195-freeze-0-1-0s-surfaces-state-what-0-1-x-promises-and-carry-the-linked-crates-notices.md))
(`generate_python_package.py` beside `generate.py`), and `python/README.md`, "The
package", says how the wheel is built and where the library is found. `just package`
builds the wheel, installs it into a new environment outside the checkout and runs
the client README's example there, on both CI runners; then it installs the same
wheel without its library, which must fail. `clients/package-test.py`, which `just
test` runs, holds the backend and the search to made-up libraries and trees.
`clients/lint.py` reads none of the four generated files: nothing in them runs when a
message does. The .NET client is the second: its generated project file,
`dotnet/Cavalry.csproj`, packs as the NuGet package `AppShapes.Cavalry` with the
library under `runtimes/<rid>/native/`, where the runtime finds it, and
`dotnet/README.md`, "The package", says how it is packed and where the library is
found. `just package` packs it, restores it from a folder into a new project outside
the checkout and runs the client README's example there, then does the same with a
copy of that package with its libraries taken out, which must fail
(`scripts/package-dotnet.py`). The
JVM client is the third: `jvm/pom.xml`, generated, describes the jar
`com.appshapes:cavalry`, which the JDK's own `javac` and `jar` build with the library
under `com/appshapes/cavalry/native/<rid>/`. The client copies the library out of the
jar to a directory of its own, loads it, and removes the copy at once, and
`jvm/README.md`, "The package", says how it is built and where the library is found.
`just package` builds it, runs the client README's example from a directory outside the
checkout with the jar alone, shows on Linux that a temporary directory mounted noexec
is refused with the client's error, and runs a copy of that jar with its libraries
taken out, which must fail (`scripts/package-jvm.py`). The Node client is the fourth: `node/package.json`,
generated, describes the npm package `@appshapes/cavalry`, which holds the addon built
for each platform under `prebuilds/<platform>-<arch>/`, so nothing runs at install, and
`node/README.md`, "The package", says how it is built and where the addon is found.
`just package` packs it with `npm pack`, installs the tarball into a new project
outside the checkout with no registry and runs the client README's example there, then
does the same with a copy of that tarball with its prebuilds taken out, which must fail
(`scripts/package-node.py`). Each of the three controls is made from the package that
passed, not packed again, so that each script's `check` runs on a package packed
anywhere, the one a release publishes among them
([ADR 0198](../docs/decisions/0198-release-from-a-tag-through-one-approval-and-read-every-registry-before-each-publish.md)). The Go client is the fifth: Go fetches a module's tree at
its tag and runs no build step, so a release's tag of the module, `clients/go/v<version>`,
points at a commit that adds the static library of each platform under
`go/lib/<goos>_<goarch>/`, made on the release's commit by `scripts/go-module.py`, and
`master` holds none ([ADR 0193](../docs/decisions/0193-hold-the-go-modules-static-libraries-in-its-release-tags-commit.md)).
The generator writes the module's copy of the header, `go/cavalry.h`, a link file for
each platform, and each platform's guard, which stops a build on `master` with a message
that names `go/README.md`, "The module"; a checkout builds with `-tags
cavalry_checkout`. `just package` makes such a commit on `HEAD` for its platform and
builds the client README's example from that commit's module alone, served by a proxy
of files, then the module without its library, which must fail to link, and `HEAD`'s
own module, which must stop at its guard.

## Released together

The clients version with `cavalry-ffi` and are released with it, at the version the
ABI freezes at (ADR 0046's Revisit; the release's ADR). A client's package carries
the header's `CAVALRY_ABI_VERSION`. When it loads the library it calls
`cavalry_abi_version()` before any other function and refuses a library of another
version with an error that names both numbers and says what to do: load the library
built from the same checkout, or regenerate the package from the library's header
(`spec/c-abi.md`, "Versions and what a reader rejects"). It also passes its version to
`cavalry_context_init_v`, which refuses a mismatch again at each client it makes.

| Client | Package | Runner | Decided in |
| --- | --- | --- | --- |
| `python/` | `cavalry`, `ctypes` over the shared library; installed as the wheel `cavalry-client` | `conformance/python/` | ADR 0046 (card 205); ADR 0124 (work item 229) |
| `node/` | `@appshapes/cavalry`, an N-API addon in C over the header, linked with the static library | `conformance/node/` | ADR 0046 (card 206); ADR 0124 (work item 229) |
| `go/` | `github.com/appshapes/cavalry/clients/go`, cgo over the header, linked with the static library | `conformance/go/` | ADR 0046 (card 207); ADR 0124 (work item 229) |
| `jvm/` | `com.appshapes.cavalry`, `java.lang.foreign` over the shared library, Java 25 and nothing else; added as the jar `com.appshapes:cavalry` | `conformance/jvm/` | ADR 0046 (card 208); ADR 0124 (work item 229) |
| `dotnet/` | `Cavalry`, P/Invoke with the source-generated marshalling over the shared library, .NET 10 and nothing else; added as the NuGet package `AppShapes.Cavalry` | `conformance/dotnet/` | ADR 0046 (card 209); ADR 0124 (work item 229) |
