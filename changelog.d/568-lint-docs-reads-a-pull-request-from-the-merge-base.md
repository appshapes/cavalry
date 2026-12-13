- `just lint-docs` reads a pull request's change from where its branch left the
  base, the merge base, and no longer from the base's newest commit. A change that
  landed on `master` while a pull request's run waited was read, backwards, as the
  pull request's own, and failed it with a finding that was not its own: a page
  under `spec/` with no accepted ADR, for a pull request that touched neither.
