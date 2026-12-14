# Cut a release

A how-to page: one task, publishing a version of Cavalry under its fifteen names with
`.github/workflows/release.yml`, from its dry run to the read of what each registry
serves. Why the workflow is built as it is, and what it never does, is
[ADR 0198](../decisions/0198-release-from-a-tag-through-one-approval-and-read-every-registry-before-each-publish.md).

Most of a publish cannot be taken back. crates.io never replaces a version, PyPI never
takes a file name twice, npm and NuGet never take a version twice, Maven Central keeps
what it publishes, and Go's proxy keeps the first version it sees. So every step below
before the tag only reads, and the one step that publishes waits for the owner's
approval.

## Prerequisites

- `gh`, signed in, with write access to this repository.
- The commit to release, on `master`, checked as
  [Check a commit before a release](check-a-commit-before-a-release.md) says.
- The version in every place a release reads it: the workspace's
  `[workspace.package]` and its `cavalry-*` pins in `Cargo.toml`,
  `clients/python/pyproject.toml`, `clients/node/package.json`,
  `clients/dotnet/Cavalry.csproj` and `clients/jvm/pom.xml`. The workflow's first job
  refuses a tag whose version is not all of these.
- The GitHub environment `release`, set up once by the owner: it admits tags `v*` alone,
  it asks for the owner's approval, and it holds Maven Central's token and signing key
  as secrets and the NuGet account's name as the variable `NUGET_USER`. Each registry trusts the
  workflow `release.yml` in this repository, in that environment, to publish its
  names: crates.io, PyPI, npm and NuGet take no long-lived token. No session approves
  a deployment to `release`.

## Steps

1. **Run the dry run** at the commit to release, from `master`:

   ```sh
   # ignore: starts a workflow on GitHub
   gh workflow run release.yml --ref master
   gh run list --workflow release.yml --limit 1
   ```

   It builds every file on Linux and on macOS, gathers both platforms into the jar, the
   NuGet package and the npm tarball, and checks each file on each platform against
   that platform's driver. It signs in to nothing and reaches no environment. Every job
   but `publish`, `github` and `verify` is green, and those three are skipped.

2. **Read what it would publish.** The `gather` job's step "what each registry holds
   now" prints one line for each of the fifteen names:

   ```text
   release: publish crates.io:cavalry-proto: crates.io holds no 0.1.0
   ```

   Before a first release every line says `publish`. A line that says `stop` names a
   registry that holds this version with other bytes, or that cannot say what it holds:
   the release would stop there, so read the line and settle it first. The run's
   artefact `release` holds every file with its SHA-256 in `manifest.json`.

3. **Optionally, a preflight.** A tag `v<version>-preflight.<n>` runs the builds and
   step 0 in the environment `release`: the sign-ins, the crates packed again and
   compared, the fifteen names read, and Maven Central's bundle uploaded and validated,
   then dropped. No version is published. It asks for the owner's approval, as a
   release does. One sign-in can leave a mark: while PyPI's trusted publisher for
   `cavalry-client` is still pending, the first exchange of the job's token creates the
   project on PyPI, with no file in it.

   ```sh
   # ignore: pushes a tag to GitHub
   git tag v0.1.0-preflight.1 <commit>
   git push origin v0.1.0-preflight.1
   ```

4. **Push the release's tag** at the same commit:

   ```sh
   # ignore: pushes a tag to GitHub
   git tag v0.1.0 <commit>
   git push origin v0.1.0
   ```

   A `v<version>` tag is never moved, deleted or pushed again, even when its run
   published nothing. A release that cannot go on from its tag goes on as the next
   patch version.

5. **The owner approves** the deployment to `release` on the run's page. The `publish`
   job then runs step 0, and stops before any publish if a sign-in, a crate, a read or
   Maven Central's validation fails. Then it publishes in ADR 0198's order: the nine
   crates, PyPI, npm, NuGet and Maven Central, each read again right before its publish.

6. **Deploy the book's site** as soon as the `github` job is green. That job publishes
   the Release, with the book's file `cavalry-book-<version>.tar.gz` beside the
   driver's release files, and pushes the Go module's tag `clients/go/v<version>`
   last.

   ```sh
   # ignore: starts a workflow on GitHub
   gh workflow run pages.yml
   ```

   `.github/workflows/pages.yml` also deploys by itself when the release's run
   completes, but the run completes only after `verify`, which waits up to 45 minutes
   for the registries; running it now puts the book in front of users with the
   release. A second deploy is harmless. [Publish the book](publish-the-book.md) says
   how to read the deploy and what the site serves.

## When a job fails

- **Before the approval** (`plan`, `build`, `gather`, `check`): nothing was published.
  A runner lost or a download refused, with nothing wrong at the commit, is run again
  with "Re-run failed jobs". A fault at the commit is fixed on `master`; the tag cannot
  be moved, so the release is then the next patch version, from a new commit and a new
  tag.
- **In `publish` or `github`**: read the failed step's log, settle its cause, and use
  "Re-run failed jobs" on the run's page. The re-run keeps the built files, so every
  registry is compared against the same bytes, and each name already published reads
  `skip`. A second attempt of `publish` asks for the owner's approval again.
- **Maven Central on a re-run.** Until repo1.maven.org serves the release's files, a
  re-run uploads a new bundle, and the deployment an earlier attempt left at the Portal
  stays there. Drop it on the Portal's Deployments page (central.sonatype.com) when its
  state is VALIDATED or FAILED. When the Maven Central step failed after it asked the
  Portal to publish, wait until repo1.maven.org serves the version before the re-run:
  the read then says `skip`, and step 0 makes no bundle.
- **A registry that accepted a publish and does not list it yet.** crates.io, npm and
  NuGet may take some minutes to list a version they accepted. A re-run in those
  minutes reads `publish`, and the registry refuses the second publish. Wait until it
  lists the version, and run it again.
- **In `verify`**: a registry serves bytes this release did not make, or does not serve
  them within 45 minutes, or a client taken from its registry fails its example. That
  is a finding for a person, never a reason to publish again. The release stays as it
  is, and the finding is a work item.

## How to verify it worked

The run's `verify (linux)` and `verify (macos)` jobs are green. Each read every
registry until it served this release's files. Then it took the driver from the
Release, the Python, Node, .NET and JVM clients from their registries, the Go module
from Go's proxy and the `cavalry` crate from crates.io, as a user does, and ran each
one's example against that driver.

Then read one name yourself:

```sh
# ignore: reads the registries
curl -fsS https://index.crates.io/ca/va/cavalry | tail -1
gh release view v0.1.0
```

You will see the crate's entry for the version, and the Release with the driver's
release file for each platform beside its `.sha256`.

When something here does not behave as this page says, [Report a problem](report-a-problem.md)
says what to send.
