# 0192. Make the nine crates publishable, pin the family to one exact version, and dry-run their publish in CI

- **Status:** Accepted
- **Date:** 2026-12-13
- **Invariants affected:** 5, 6
- **Supersedes:** the sentence of ADR 0003's Decision "Every crate is `publish =
  false` until the first release", which ADR 0003's Revisit leaves to a new ADR when
  `publish` flips. The rest of ADR 0003 stands, its one version for the whole family
  included.

## Context

The first release, 0.1.0, publishes the nine crates of ADR 0002 to crates.io, where
`0.0.0` placeholders have held their names since 2026-10-10. Work item 488 asks that CI
dry-run that publish, in dependency order, and fail when crates.io would refuse a crate,
with no account and nothing published. Work item 491 does the publish itself, by
Trusted Publishing, so no token is stored.

Three facts of `cargo` decide the shape of it. They were measured with cargo 1.99 on a
Mac, macOS arm64, on 2026-12-13:

- `cargo publish --dry-run` refuses a crate that is `publish = false`, and that is
  every crate today: "nothing to publish, but found 10 unpublishable packages".
- `cargo package` refuses a dependency given by `path` alone: "all dependencies must
  have a version requirement specified when packaging". Every dependency between the
  nine crates is given that way today. A dev-dependency given by path alone is
  removed from the packaged manifest instead.
- Since cargo 1.90, `cargo publish --workspace` packages every publishable member,
  then verifies each one by building it against a local overlay of the members
  packaged before it, and uploads them in dependency order. A dry run of it therefore
  checks a crate whose dependencies are not on crates.io at that version yet, which
  is the question work item 488 asks to settle first. With one crate at a time, a
  crate's verification would look for `cavalry-proto 0.1.0` on crates.io and fail
  until that crate was really published.

The workspace's `rust-version` is 1.89 (ADR 0025), which is what a user's compiler has
to be. The dry run needs cargo 1.90 or later.

## Decision

The nine crates, `cavalry`, `cavalry-proto`, `cavalry-shm`, `cavalry-driver`,
`cavalry-client`, `cavalry-log`, `cavalry-raft`, `cavalry-control` and `cavalry-ffi`, are
`publish = ["crates-io"]`, and `bench` stays `publish = false`. Each dependency of one
of the nine on another is taken from `[workspace.dependencies]` in the root
`Cargo.toml`, with its path and the exact version `=0.1.0`, the version of
`[workspace.package]`. The family is released together, and a mix of versions is
never a combination that was tested. Dev-dependencies between them stay given by path
alone, so the packaged manifests carry none, and no cycle through a test-only
dependency enters the publish order. Each crate carries the metadata crates.io shows:
- its description;
- the workspace's licence and repository;
- `documentation` at its docs.rs page;
- its own `README.md`;
- up to five keywords and its categories;
- the docs.rs targets it builds for: Linux x86-64 and macOS on Apple silicon, the two
  platforms of 0.1.0.
No `authors`: no person's name is in a manifest.
`scripts/publish-dry-run.py`, run by `just package` on every runner where that runs,
does four things:
1. It checks what crates.io refuses and cargo does not check.
2. It runs `cargo publish --workspace --dry-run`.
3. It checks that each packaged crate is under crates.io's limit of 10 MiB, and prints
   the order the nine would be uploaded in.
4. It builds each publishable crate's documentation as docs.rs does, one crate at a
   time with its own features, with `--cfg docsrs`, for each docs.rs target whose
   standard library is installed.
The dry run uses the toolchain of the runner or the laptop: CI's current stable, and
whatever the laptop has, which must be cargo 1.90 or later. The script refuses an
older cargo, saying so. The workspace's `rust-version` stays 1.89.

## Alternatives considered

- **Keep `publish = false` until the release, and flip it in a copy for the dry run.**
  Lost: the dry run would check manifests that are not the ones in the repository. The
  release's own commit would then be the first to contain the real ones. A slip of
  the flip at the release would be the first time it was tried.
- **`cargo publish --dry-run` one crate at a time, in an order the script works out.**
  Lost: each crate after the first fails its verification, looking for its
  dependencies at 0.1.0 on crates.io. `--no-verify` would pass it, but nothing would
  then be built from the packaged files. The overlay of `--workspace` does both.
- **Caret requirements between the family's crates (`0.1.0`).** Lost: `cargo update`
  in a user's project could then pair `cavalry 0.1.1` with `cavalry-driver 0.1.0`.
  Nothing tests that pairing, and the shared-memory layouts move together. The exact
  pin says what ADR 0003's one version says.
- **Raise `rust-version` to 1.90 for `--workspace`.** Lost: a user's compiler would
  have to be newer for a step only the release takes. The dry run states its own
  need instead.

## Evidence

`cargo publish --workspace --dry-run` on this branch, cargo 1.99, macOS arm64:
- all nine packaged and verified in 21 s;
- packaged sizes 424.6 KiB to 2.0 MiB, compressed 104.2 KiB to 455.4 KiB, all under
  crates.io's 10 MiB;
- the upload order: `cavalry-proto`, `cavalry-log`, `cavalry-shm`, `cavalry-client`,
  `cavalry-driver`, `cavalry-control`, `cavalry-ffi`, `cavalry-raft`, `cavalry`;
- no warning but four yanked versions in `Cargo.lock` (`serde`, `serde_core`,
  `serde_derive` 1.0.229 and `pin-project-lite` 0.2.17), which crates.io does not
  refuse.

The documentation of the nine for `x86_64-unknown-linux-gnu`, from the same Mac with
`--cfg docsrs -D warnings`, built in 7 s.

## Consequences

- A crate that crates.io would refuse fails `just package`, on Linux for every pull
  request: a missing description or licence, more than five keywords or a malformed
  one, an unknown category, a packaged crate over 10 MiB, or a dependency on a family
  crate without the exact version.
- A dependency between the nine is added in `[workspace.dependencies]` once, and taken
  with `workspace = true`; the version is bumped there with `[workspace.package]`'s.
- What the dry run cannot show: whether the account that publishes owns each name
  (work item 482 set a Trusted Publisher on each), and whether crates.io accepts the
  upload on the day. Both are work item 491's.
- Revisit when a crate leaves the family's version, or when a tenth crate joins.

## References

- Work item 488 (this decision), part 8 of feature 10's remaining parts, work item
  369. Work item 491 publishes; work item 482 holds the Trusted Publishers.
- ADR 0002, one crate named `cavalry` and the placeholders. ADR 0003, one version and
  `publish = false`. ADR 0025, `rust-version`.
- [Check that the crates would publish](../how-to/check-that-the-crates-would-publish.md).
- `scripts/publish-dry-run.py`, `scripts/publish-dry-run-test.py`.
