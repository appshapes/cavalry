- The publish dry run in `just package` (`scripts/publish-dry-run.py`) no longer checks a
  crate against a build of a sibling left from an earlier run. Its verify build now
  starts from nothing every time, with a target directory and a cargo home of its own.
  Before, on a machine that keeps its target directory and cargo home, the check could
  fail on a change that the sibling's source explains, or pass while a crate would not
  build against the sibling that would be published.
  [Check that the crates would publish](docs/how-to/check-that-the-crates-would-publish.md)
