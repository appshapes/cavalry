- The nine crates are publishable to crates.io, with the metadata crates.io shows:
  description, licence, repository, documentation at docs.rs, README, keywords and
  categories. Each depends on the others at exactly the workspace's version, so the
  family is always used together. `just package` dry-runs their publish in dependency
  order, with `cargo publish --workspace --dry-run`, and fails when crates.io would
  refuse one. It also builds their documentation as docs.rs does, for Linux x86-64 and
  macOS on Apple silicon. Nothing is published, and no account is needed
  ([ADR 0192](docs/decisions/0192-make-the-nine-crates-publishable-and-dry-run-their-publish-in-ci.md);
  [Check that the crates would publish](docs/how-to/check-that-the-crates-would-publish.md)).
