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
- `brigade`, in a checkout that has joined the team, for the steps on the Brigade Board,
  the team's board of work items. The release to cut stands there on the project
  `Cavalry` as one that is not out: `brigade release Cavalry` lists it. When this release
  takes another number than the one listed, rename that one first, so that the work in it
  stays in it: `brigade release rename Cavalry <listed> <version>`.
- The release's own change, landed on `master` before the commit to release. It is a
  pull request of its own (for 0.1.0, work item 371's), and it does three things:
  - It folds the changelog. The command below moves every entry of `changelog.d/` to
    the end of `CHANGELOG.md`'s section `## Unreleased`, in the order the entries
    landed, and removes their files
    ([Changelog entries](../../changelog.d/README.md), "At a release"):

    ```sh
    # ignore: rewrites CHANGELOG.md and removes the entries of changelog.d/
    python3 scripts/changelog.py fold
    ```

  - It heads the folded entries with the release. Put `## <version> - <date>` on the
    line below `## Unreleased`, with one empty line above it and one below. Every entry
    is then under the release, and Unreleased is empty again, ready for the next
    landing. The date is the day the tag is to be pushed, written as `2027-01-01`. If
    the tag is pushed on another day, correct the date in a change of its own before
    the commit to release. A heading is not an entry line, so `just lint-docs` passes
    that change.
  - It changes the pages that say what the release is. The book, the README and the
    five clients' READMEs are frozen at the tag. So a sentence in them that says
    nothing is released yet, or that names no version to install, stays wrong for as
    long as the release is used. Say what holds before the tag and after it, and what
    the release does not have. For 0.1.0 these pages were the README's status and its
    "Without Rust", the five clients' READMEs, [Install Cavalry](install-cavalry.md),
    [Run a driver and read doctor](run-the-driver.md), the tutorial
    [Publish and subscribe in ten minutes](../tutorials/publish-and-subscribe.md), and
    the row "Packages" of
    [Where is Cavalry, and what is left before the beta?](../explanation/where-cavalry-is-and-what-is-left.md).

  The fold does not correct an entry or add one in the same change: `just lint-docs`
  passes a folded line only when an entry file held that line where the change began.
  An entry that should not ship as it is gets corrected in `CHANGELOG.md` after the
  fold has landed and before the tag.

  An entry that lands after that change and before the commit to release waits in
  `changelog.d/`, and `fold` alone would put it under Unreleased. So it is folded in a
  change of its own: take the release's heading out of `CHANGELOG.md`, so that its
  entries are Unreleased's again, run `fold`, and put the heading back where it was.
  The entry is then the release's last.

  After the change has landed,
  `grep -m 2 '^## ' CHANGELOG.md` prints `## Unreleased` and then
  `## <version> - <date>`, and `changelog.d/` holds its `README.md` alone.
- The commit to release, on `master`, checked as
  [Check a commit before a release](check-a-commit-before-a-release.md) says.
- The version in every place a release reads it: the workspace's
  `[workspace.package]` and its `cavalry-*` pins in `Cargo.toml`,
  `clients/python/pyproject.toml`, `clients/node/package.json`,
  `clients/dotnet/Cavalry.csproj` and `clients/jvm/pom.xml`. The workflow's first job
  refuses a tag whose version is not all of these.
- For a patch release, one whose last number is not 0: `just lint-api` exits 0 at the
  commit to release. It compares the commit with the newest release of the same minor
  version, by that release's tag. A patch release moves the version of no page of `spec/`
  and breaks no public API of a client
  ([ADR 0195](../decisions/0195-freeze-0-1-0s-surfaces-state-what-0-1-x-promises-and-carry-the-linked-crates-notices.md),
  "What 0.1.x promises"). `just lint` runs it, so CI runs it for every pull request. When
  it fails, it names each change. Then the release is not a patch: it takes the next minor
  version, or the change is taken out first.
- The GitHub environment `release`, set up once by the owner: it admits tags `v*` alone,
  it asks for the owner's approval, and it holds Maven Central's token and signing key
  as secrets and the NuGet account's name as the variable `NUGET_USER`. Each registry trusts the
  workflow `release.yml` in this repository, in that environment, to publish its
  names: crates.io, PyPI, npm and NuGet take no long-lived token. No session approves
  a deployment to `release`.
- For a first publish to npm by the workflow, the trusted publisher of
  `@appshapes/cavalry`, which the owner sets no more than two days before the release's
  run: npm drops a new one that has published nothing within two days
  ([npm's page](https://docs.npmjs.com/trusted-publishers)). On npmjs.com it is in the
  package's settings, under "Trusted Publisher", with GitHub Actions as the publisher:
  organization `appshapes`, repository `cavalry`, workflow filename `release.yml`,
  environment name `release`, each written exactly so. Under "Allowed actions", allow
  `npm publish`: a new one allows `npm stage publish` alone, and the workflow runs
  `npm publish`. npm checks none of this when it is saved. The preflight below proves
  the sign-in, and not that `npm publish` is allowed. One saved wrong cannot be
  edited: delete it and make it again.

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

   Then add the next release to the board, at once:

   ```sh
   # ignore: writes on the team's board
   brigade release add Cavalry 0.2.0
   ```

   What lands from now on is not in the tag, and it needs a release to go into. Until
   step 7, two releases are not out. A landing goes into the lowest one whose tag
   `v<version>` is not pushed, which is this new one: the tagged one takes no more work.
   The number is the one the next release is expected to take. After 0.1.0 that is 0.2.0,
   unless a 0.1.x is to be cut first
   ([ADR 0195](../decisions/0195-freeze-0-1-0s-surfaces-state-what-0-1-x-promises-and-carry-the-linked-crates-notices.md)
   says which change needs which).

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

7. **Say on the board that the release is out**, once both `verify` jobs have ended and
   you have read them. No workflow does this
   ([ADR 0199](../decisions/0199-keep-the-release-to-come-on-the-board-with-the-landed-work-that-waits-for-it.md)).
   First read what the board says this release and the next one carry, and which work
   is finished:

   ```sh
   # ignore: reads the team's board
   brigade release show Cavalry 0.1.0
   brigade release show Cavalry 0.2.0
   brigade work-item list --list done --tag cavalry
   ```

   The tag decides where each work item goes. After `git fetch origin`, `git tag
   --contains <its commit>`, with the commit its landing comment names, prints `v0.1.0`
   when this release carries the work item. `brigade work-item show <number>` prints that
   comment, and the release the work item is in. Correct the board in both directions:

   - A work item in Done that changed something a user of this release gets, and that is
     in no release, was forgotten. Put it into the release that carries it: `brigade
     work-item release <number> Cavalry 0.1.0` when the tag carries it, and `0.2.0` in
     place of `0.1.0` when it does not.
   - A work item in this release that the tag does not carry landed after the commit
     you tagged. Put it into the next one, and take it out of this one with the same
     command and `--not`: `brigade work-item release <number> Cavalry 0.2.0`, then
     `brigade work-item release <number> Cavalry 0.1.0 --not`.
   - A work item in the next release that the tag carries belongs to this one. This
     happens when a fault stopped an earlier tag and this release was renamed to the next
     patch version (see "When a job fails"): work that landed between the failed tag and
     the rename went into the next release. Put it into this one, and take it out of the
     next: `brigade work-item release <number> Cavalry 0.1.0`, then `brigade work-item
     release <number> Cavalry 0.2.0 --not`.

   Then publish it there:

   ```sh
   # ignore: writes on the team's board
   brigade release publish Cavalry 0.1.0
   ```

   It releases nothing: it writes down that the release came out. It names the finished
   work the release carried, and that work leaves the board's lists. It asks two things,
   and both answers are the owner's:

   - It refuses with `unfinished` while a work item in the release is not done. The owner
     says whether that one goes into the next release or into none. Move it with the
     commands above, and run `publish` again.
   - It lists the requirements that somebody said, ahead of the release, would hold. The
     owner says which of them hold now, and `brigade release confirm Cavalry 0.1.0
     <label>` writes that down for each. No session answers that from its own reading.

## When a job fails

- **Before the approval** (`plan`, `build`, `gather`, `check`): nothing was published.
  A runner lost or a download refused, with nothing wrong at the commit, is run again
  with "Re-run failed jobs". A fault at the commit is fixed on `master`; the tag cannot
  be moved, so the release is then the next patch version, from a new commit and a new
  tag.
- **A release that goes on as the next patch version**, for this or any later fault, is
  renamed on the board before its new tag is pushed: `brigade release rename Cavalry 0.1.0
  0.1.1`. The work in it stays in it. Step 4 has added the next release already, so do not
  add it again. If that next release is itself 0.1.1, rename it first, to 0.1.2, so that
  the number is free. From the rename on, a landing goes into 0.1.1, the lowest release whose
  tag is not pushed. Work that landed between the failed tag and the rename went into
  0.2.0, and the new tag may carry it: step 7 moves what the new tag carries into 0.1.1.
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
  is, and the finding is a work item. The release is out all the same: go on with step 7
  once that work item exists.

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

On the board, `brigade release Cavalry` shows this release as out and the next one as
not out.

When something here does not behave as this page says, [Report a problem](report-a-problem.md)
says what to send.
