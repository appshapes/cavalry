# Check that the crates would publish

A how-to page: one task, checking that crates.io would take the nine crates of the
workspace, without publishing any of them and without an account. `just package` does
this on every runner where it runs, Linux for every pull request among them. This page
is for running the check alone, and for reading its failures. Why the crates are
publishable before the first release, and why the check is built this way, is
[ADR 0192](../decisions/0192-make-the-nine-crates-publishable-and-dry-run-their-publish-in-ci.md).

The nine crates are `cavalry`, `cavalry-proto`, `cavalry-shm`, `cavalry-driver`,
`cavalry-client`, `cavalry-log`, `cavalry-raft`, `cavalry-control` and `cavalry-ffi`
([ADR 0002](../decisions/0002-one-crate-named-cavalry.md)). They are released
together, at one version, and each depends on the others at exactly that version.

**How a crate is checked before its dependencies are on crates.io.** A dry run of one
crate builds it from its packaged files against its dependencies at the version it
asks for. Before the first release `cavalry-proto 0.1.0` is not on crates.io, so every
crate after it would fail. `cargo publish --workspace --dry-run`, in cargo 1.90 and
later, packages all nine first, puts them in a registry of its own on disk, and builds
each against the ones packaged before it, in dependency order. It stops at each
upload. So the nine are checked as crates.io would get them, in the order they would
be published in.

**Why each run builds from nothing.** cargo takes a registry's crate of one version as
never changing. The dry run's registry holds the nine at the workspace's version, 0.1.0
until the release, so cargo would take a crate it unpacked or built in an earlier run
as this run's. It unpacks a crate of a registry under its home's `registry/src`, and
builds it in the target directory, and keeps both. A check that reused them would
build each crate against a sibling as it was then. It could fail on a change that the
sibling's own source explains, or pass while a crate would not build against the
sibling that would be published. So the check gives the dry run a target directory and
a cargo home of its own, in a temporary directory that it removes at the end. That home
shares the downloads of yours, `registry/index`, `registry/cache` and `git`, and your
configuration, so crates.io's crates are not downloaded again. The cost is a build of
the nine and their dependencies in every run (work item 573).

## Prerequisites

- A checkout of this repository. Every command below runs at its root.
- cargo 1.90 or later, the first with `cargo publish --workspace`. `cargo --version`
  prints it. The workspace builds with 1.89; only this check needs 1.90.
- A connection to crates.io's index, which cargo reads to resolve the dependencies. No
  account and no token: nothing is uploaded.
- For the documentation of both platforms, the standard library of each:
  `rustup target add x86_64-unknown-linux-gnu aarch64-apple-darwin`. No linker is
  needed. A target without it is left out, and a line says so.

## Steps

1. Run the check:

   ```sh
   # ignore: takes a minute and reads crates.io's index
   python3 scripts/publish-dry-run.py
   ```

   It checks each crate's `Cargo.toml` for what crates.io refuses and cargo does not
   check:
   - a description and a licence;
   - at most five keywords, each at most 20 characters of ASCII letters, digits,
     `_`, `-` and `+`, beginning with a letter or digit;
   - categories from crates.io's list;
   - `documentation` at the crate's docs.rs page, and its `README.md`;
   - the docs.rs targets;
   - the exact version on each dependency between the nine.

   Then it runs the dry run and checks that each packaged crate is under crates.io's 10
   MiB. It checks that each holds `LICENSE`, and that a crate which the repository's
   `NOTICE` names holds `NOTICE`, each with the repository's bytes. Last, it builds each crate's documentation as docs.rs does: one crate at a time,
   with its own features alone, `--cfg docsrs` and warnings denied, for the two
   platforms of 0.1.0.

   Changes not yet committed are in the packages. Commit first to check what a
   commit holds.

## How to verify it worked

It exits 0 and prints three lines:

```text
publish: the nine crates' manifests give crates.io what it asks for, at version 0.1.0, each dependency between them at =0.1.0; nothing else is publishable
publish: cargo packaged and verified the nine, each against the ones before it, and stopped at each upload, in this order: cavalry-proto, cavalry-log, cavalry-shm, cavalry-client, cavalry-driver, cavalry-control, cavalry-ffi, cavalry-raft, cavalry; the largest is ... bytes, under 10485760; each holds LICENSE, and cavalry-proto, cavalry-log, cavalry-shm, cavalry-driver, cavalry-raft hold NOTICE; the verify build started from nothing, with a target directory and a cargo home of its own
publish: the documentation of the nine builds as docs.rs builds it, for x86_64-unknown-linux-gnu, aarch64-apple-darwin
```

The order in the second line is the order the release publishes them in.

## When it does not work

- **`publish: crates/<name>/Cargo.toml: ...`.** A manifest lacks what crates.io asks
  for, or has what it refuses. The line names the field and what to change. Every
  finding is listed before the check fails.
- **`category '<slug>' is not one of crates.io's`.** crates.io drops a category it
  does not know, so a misspelt one is lost. Check the slug at
  `https://crates.io/category_slugs`. If it is there, add it to `CATEGORIES` in
  `scripts/publish-dry-run.py`.
- **`the dependency on <crate> requires ...`.** A crate takes a family crate by path,
  or with a version other than the exact one. Take it as `<crate> = { workspace =
  true }`: the root `Cargo.toml`'s `[workspace.dependencies]` gives the path and
  `=0.1.0`. That table lists only the crates a member takes, so the first dependency on
  `cavalry` or `cavalry-ffi` adds its line there, in the shape of the others. A
  dev-dependency between the nine stays a path alone, which packaging removes.
- **`` `cargo publish --workspace --dry-run` exited ... ``.** cargo refused a crate.
  Its own output, printed above the line, names the crate and why. A crate that does
  not build from its packaged files usually reads a file outside its own directory,
  which the package does not hold.
- **`<crate>'s package holds no LICENSE`, or `no NOTICE`.** The crate would be published
  without its licence, or without the notice of the works that parts of its source
  follow, and a published crate cannot be changed. Both are links in the crate's
  directory to the repository's own file, and cargo packages the file. The line gives
  the command that makes the link.
- **`cargo ... is older than 1.90`.** Run the check with a newer toolchain:
  `rustup run stable python3 scripts/publish-dry-run.py`.
- **`not for <target>, whose standard library is not installed here`.** Not a
  failure: that platform's documentation was not built. `rustup target add <target>`
  adds it.

What the check cannot show: whether the account that publishes owns each name on
crates.io, and whether crates.io takes the upload on the day. The release's publish is
work item 491's.
