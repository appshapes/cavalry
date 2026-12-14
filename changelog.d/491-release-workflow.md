- `.github/workflows/release.yml` publishes a version under its fifteen names from a tag
  `v<version>`, after the owner's one approval, and reads every registry before each
  publish; run by hand, it is a dry run that builds and checks every file on Linux and
  macOS and publishes nothing ([Cut a release](docs/how-to/cut-a-release.md)). The
  Release it publishes holds the version's book, `cavalry-book-<version>.tar.gz`, for
  the book's site. The JVM
  package script has `maven <directory>`, which writes the pom, the sources jar and the
  javadoc jar that Maven Central requires. No release is published yet.
- The path without Rust of `just quickstart` now requires `cavalry doctor` to exit 0, as
  the README says it does.
