# 0198. Release from a tag through one approval, and read every registry before each publish

- **Status:** Accepted
- **Date:** 2026-12-14
- **Invariants affected:** 1, 5, 6
- **Supersedes:** none

## Context

Cavalry 0.1.0 is published under fifteen names:
- the nine crates on crates.io (ADR 0192);
- `cavalry-client` on PyPI, `AppShapes.Cavalry` on NuGet and `com.appshapes:cavalry`
  on Maven Central (ADR 0166);
- `@appshapes/cavalry` on npm (work item 485);
- the GitHub Release at the tag `v<version>`, which holds the driver's release files
  (ADR 0196) and the book's file (work item 370);
- the Go module at the tag `clients/go/v<version>` (ADR 0193).

They are in six places: crates.io, PyPI, npm, NuGet, Maven Central and the GitHub
repository, which holds the Release and the Go module's tag.

Most of a publish cannot be taken back:
- crates.io can yank a version, but never replaces it;
- PyPI never takes a file name twice;
- npm and NuGet never take a version twice;
- Maven Central keeps what it publishes;
- Go's proxy and checksum database keep the first version they see (ADR 0193).

A mistake at a release is kept, under the name a user asks for.

The owner holds every account (work item 482). The repository's GitHub environment
`release` admits tags `v*` alone, with the owner as its required reviewer. No session
approves a deployment to it. Four registries take a short-lived token from the job's
OIDC identity, with no stored secret:
- crates.io by the trusted publisher each of the nine crates has had since 2026-12-13,
  and PyPI by its trusted publisher;
- npm by its trusted publisher, which the owner sets up immediately before the first
  run;
- NuGet by its trusted publishing login.

Maven Central takes a token and a signing key, which are secrets of the environment.
Those five sign-ins, one for each registry, are the release's.

A job's token is the job's: any step of a job that may ask for an OIDC token can ask
for one. And `contents: write`, which a GitHub Release and a tag need, is a job's
permission, not a step's.

Three of the packages hold a native file of each platform the release supports: the
jar, the NuGet package and the npm package. Each file is built on its own platform:
- Linux on x86-64 at the glibc floor (ADR 0178);
- macOS on Apple silicon.

Until this decision, each package script packed its own platform alone. The wheels
are one for each platform, and the Go module's commit takes both platforms' static
libraries (ADR 0193).

## Decision

**The workflow.** `.github/workflows/release.yml` releases a version. It starts in one
of three ways:
- **Dry run.** Started by hand on any branch. It builds every artefact on both
  platforms, checks each one there, and prints what it would publish, with SHA-256.
  It signs in to nothing and reaches no environment.
- **Preflight.** A tag `v<version>-preflight.<n>`, held to the release's rules: its
  commit is on `master`, and its version is the workspace's and every package's. It
  runs the builds and step 0, then stops. It makes no GitHub Release of any kind.
- **Release.** A tag `v<version>`, whose commit is on `master`. Its version is the
  workspace's and every package's; the workflow refuses anything else.

No permission is given at the top of the file, and no job may write but the one that
must. Every action is pinned by commit. A tag or an input reaches a step through the
environment, never inside `run:` text.

**The jobs, in order:**
1. **Build**, one job on each platform. It runs `just package`'s gate there, so the
   glibc floor and the oldest macOS are read on the very files it then keeps:
   - the platform's natives, the library and the addon, which `scripts/natives.py
     collect` places under `<rid>/`;
   - its wheel (`scripts/package-python.py wheel`);
   - its Go static library;
   - its driver release file (`scripts/binaries.py pack`).

   The Linux job also packs and verifies the crates with `cargo package`, which builds
   each crate from the `.crate` file it wrote, and keeps each file's SHA-256.
2. **Gather**, on Linux. From a natives directory of both platforms it packs the jar,
   the NuGet package and the npm package (`scripts/package-jvm.py`,
   `scripts/package-dotnet.py`, `scripts/package-node.py`, each `gather <natives>
   <directory>`). Each refuses a natives directory that lacks either platform, or holds
   a file whose header names another platform than its directory. On Linux the JVM's
   and Node's `gather` read the glibc floor of the Linux files again. The job also
   makes the jar's sources and javadoc jars, which Maven Central requires beside the
   jar, and the Go module's commit (`scripts/go-module.py commit`).
3. **Check**, one job on each platform. It unpacks that platform's release file and
   starts its driver. Against it, the job runs the `check` of each package script on the
   very files the release would publish. A check is the README's example installed as a
   user installs it, and the control: the same package with its native files taken out,
   which must fail with the client's error. The job also runs `scripts/go-module.py
   check` on the Go commit.
4. **`publish`**, in the environment `release`. It holds `id-token: write`, and
   `contents: read` to check out the scripts that read the registries; it can write
   nothing to the repository. It compiles nothing:
   - crates go up by `cargo publish --no-verify`, since the build job verified them at
     the same commit. `cargo publish` packs a crate from the job's own checkout and
     cannot upload a file made elsewhere, so step 0 packs the nine first with `cargo
     package --no-verify`, as below. `--no-verify` writes the `.crate` file from the
     sources without a build. Without it, `cargo package` builds the crate from that
     file, and so runs the build scripts and procedural macros of its dependencies in
     the job that holds the token;
   - npm publishes the packed file with scripts ignored;
   - the jar, its pom and its sources and javadoc jars are signed here, not built here.

   Its actions are the checkout, the download of the build and gather jobs' files, and
   the registries' own sign-in and upload actions. Step 0 runs before any publish:
   - it proves the five sign-ins;
   - it packs all nine crates at the tag's commit with `cargo package --no-verify`, and
     compares each one's SHA-256 with the one the build job kept for it, before the
     first publish of any name;
   - it reads all fifteen names;
   - it uploads Maven Central's bundle for the Portal to check and waits until the
     Portal reads it as valid, which publishes nothing.

   A preflight stops after step 0 and drops that bundle. A release goes on in this
   order: the nine crates (proto, log, shm, client, driver, control, ffi, raft,
   `cavalry`), PyPI, npm, NuGet, then Maven Central's validated bundle.
5. **`github`**, which needs `publish` and runs for a `v<version>` tag alone, outside the
   environment. It holds `contents: write` and nothing else. Its actions are the
   checkout and the download of the files it publishes. In this order:
   - it makes the Release as a draft, with the release files and the book's file;
   - it reads the assets back, compares them, and publishes the Release;
   - last, it pushes the Go module's tag.

   Nothing in it runs unless `publish` succeeded. So the owner's one approval gates
   all of it, while the registries' job cannot write to the repository and the
   repository's job holds no secret of the environment.
6. **Verify**, one job on each platform, which needs `github` and runs for a
   `v<version>` tag alone. It holds no permission and no secret. It takes each of the
   fifteen names from where a user takes it, and runs the README's example from it
   against a driver: the driver from the Release's own release file, by the path
   without Rust, and each client from its registry. It also compares what each registry
   serves under the version with the file the build and gather jobs made, by the rule of
   "Every publish reads first" below, NuGet's exception included. For the crates, this
   checks what `cargo publish` packed itself: crates.io's index records the SHA-256 of
   each `.crate` it received. Each wait on a registry that has not yet served the
   version has a bound, and the step that runs out of it fails with the name it waited
   on.

   The release is out when this job runs. So a failure here is a finding for a person,
   in the work item the run names. It is never a reason to move a tag, or to publish a
   name again. It does not hold back the book's site either ("Pages", below).

**Every publish reads first.** Before each publish, and in step 0 for all fifteen names,
the workflow reads what the registry holds under the name and version:
- nothing: it publishes;
- the same files, compared by content, and NuGet's by its entries (below): it skips
  the publish and says so;
- other files, or a registry that cannot say: it stops.

So a failed run is run again with "Re-run failed jobs", which keeps the built
artefacts. A second attempt of `publish` asks for the owner's approval again.

**nuget.org signs what it is given, so NuGet's package is compared by its entries.**
crates.io, PyPI, npm and Maven Central serve the file they were given, unchanged, and
so does the Release for its assets. For each of them, "the same files" means the whole
file, compared by the checksum the registry records for it. nuget.org does not serve
the file it was given. It adds its repository signature to every package uploaded to
it. A NuGet signature is not a file beside the package: it is an entry inside the
`.nupkg`, `.signature.p7s`. So the package nuget.org serves, and the hash in its
catalog, belong to a file the gather job never made. For NuGet, the read before a
publish and the verify job download the package and compare its entries, not its
file:
- the served package holds the gathered package's entries and `.signature.p7s`, and
  nothing else;
- each other entry has the gathered entry's name and content, byte for byte.

The workflow does not check the signature itself: it is nuget.org's, not the release's.
The verify job's install from nuget.org meets it as a user's install does. Compared as
a whole file, NuGet's package would differ at every release. The verify job would fail
each time. A re-run after a failed Maven Central publish would stop at NuGet, which
comes before it, and Maven Central would never be published.

**No published file is compared against a rebuild of it.** A build is not always
byte-for-byte the same. The Linux Go library came out at 5,923,858 bytes with two
SHA-256s from two builds of the same sources and lock file: master's run 49313869632 at
006d2c8b, and trial run 49314625009 at 203dbd9b, whose `Cargo.lock` and `crates/` are
006d2c8b's. So every file the release publishes is made once, by the build and gather
jobs, and carried to the job that publishes it. That includes the Go tag's commit, which
is tried on both platforms. A second attempt compares the registry's files against what
the first attempt made, never against a second run's build. A run of every job from the
start builds other bytes, so it stops at the first name that already holds files. That
is the safe way to fail. A check inside one build, such as the Python gate's two builds
of the wheel in one job, is no such comparison.

The nine crates are the one exception, because `cargo publish` packs from a checkout. A
crate is source, not a build. `cargo package` writes the `.crate` file from the sources
without a build, with the same modification time, owner and order for every file, so
one commit packs to the same bytes. Only its verification, which `--no-verify` leaves
out, builds, and it builds from that file after the file is written, so the file is
the same either way. Step 0 packs all nine at the tag's commit with `cargo package
--no-verify` and compares each with the SHA-256 the build job kept, so a difference
stops the release before any name is published. The verify job then reads, in
crates.io's index, the SHA-256 of what `cargo publish` packed and sent.

**A release that cannot be finished.** A `v<version>` tag is never moved or deleted, nor
pushed again, even when its run published nothing; the owner confirmed it on work item
491 on 2026-12-14. A
fault that needs a new commit is released as the next patch version, under all fifteen
names. What reached a registry under the unfinished version is marked where that
registry allows it: yanked, deprecated or unlisted. The preflight exists so that this
does not happen.

**Pages.** The book's site is not deployed from the tag's run. The Pages workflow of work
item 370 starts when a run of this workflow for a `v<version>` tag completes, runs at
`master`, and reads each release's book from its published Release. It reads that run's
jobs, and deploys when the run's `github` job succeeded, whatever the verify job found.
By then the Release is published, and a finding of the verify job is about a registry's
file, not about the book. A run whose `github` job did not succeed deploys nothing.

## Alternatives considered

- **One publishing job holding both `id-token: write` and `contents: write`.** Lost: the
  job that holds the environment's secrets could also write to the repository. Two
  jobs keep one approval, since only the job that names the environment waits for it.
- **Maven Central last, as the registry most likely to refuse.** Lost: a refusal after
  the crates were out would need a new commit, and so a new version. 0.1.0 would stay
  half released. The Portal's check of an uploaded bundle publishes nothing, so it runs
  in step 0, before any publish.
- **The Release made and published in one step at the end.** Lost: a draft is not
  public. Making it first lets the job read its assets back before anyone can
  download them.
- **Build in the publishing job.** Lost: a build runs the code of every build script
  and procedural macro of every dependency, in a job whose token any step may take.
  The build jobs build. The publishing job uploads what they built and what the check
  jobs tried.
- **A release started by hand, with the version as an input.** Lost: the tag is the
  record of what was released. An input reaches shell text more easily than a tag,
  and the environment's rule admits tags.
- **No preflight: the dry run on a branch is enough.** Lost: every sign-in names the
  environment, so a branch's run can prove none of them, nor Maven Central's check of
  the bundle. Without the preflight, the release itself would be the first run of the
  five sign-ins and of the Portal's check.
- **Each package's check only in `just package`, before the release.** Lost: `just
  package` packs one platform's file. The release publishes a jar, a NuGet package and
  an npm package of both platforms, gathered on Linux. Only a check of those very files
  on each platform shows that each holds what its platform loads.
- **A release tool, such as cargo-release or GoReleaser.** Lost: none of them publishes
  to all six places. Each would be a dependency holding the job's tokens.
- **NuGet's package compared as a whole file, by nuget.org's catalog hash.** Lost: that
  hash is of the package nuget.org signed, never of the gathered one, so the comparison
  would fail at every release (above).
- **NuGet's signature checked by `dotnet nuget verify` in the verify job.** Lost: it
  checks nuget.org's certificate, and each runner's trust of it. That says who served
  the package, not that the package is the release's, which its entries say.
- **Pages after the whole run's success.** Lost: a failure of the verify job, even a
  registry slower than its bound, would leave a published release without its book
  until a person ran the job again.

## Evidence

On a MacBook Pro (Apple silicon), macOS 26:
- The four package gates pass against a running driver: `python3
  scripts/package-{python,dotnet,jvm,node}.py`. The JVM and .NET gates now pack from a
  natives directory of this platform alone. The Node gate packs its one built addon, by
  the code `gather` packs both platforms' with. The Python gate builds its wheel from
  `target/release`, one wheel for each platform as before. The .NET gate packs both
  ways, the README's `CavalryNativeLibrary` and the release's `CavalryNatives`, and finds
  the same library at the same place. Packed with none of `CavalryNativeLibrary`,
  `CavalryRid` and `CavalryNatives`, the package holds no library.
- `gather` packed the jar, the NuGet package and the npm tarball from a natives directory
  of this Mac's library and addon, plus Linux stand-ins with an x86-64 ELF header. The
  jar holds `native/linux-x64/` and `native/osx-arm64/`. The NuGet package holds
  `runtimes/linux-x64/native/` and `runtimes/osx-arm64/native/`. The tarball holds
  `prebuilds/linux-x64/` and `prebuilds/darwin-arm64/`.
- `check` then passed on each of the three and on the kept wheel. Each README's example
  printed `1000 messages over cavalry:ipc, position 64000`. Each control failed with
  its client's error.
- `cargo package` of `cavalry-proto` and `cavalry-shm` twice, once from a new clone whose
  sources had other modification times, gave the same SHA-256 for each crate.
- The first `CavalryNatives` item put the library at
  `runtimes/osx-arm64/native/osx-arm64/`, because NuGet appends a wildcard's directory to
  a `PackagePath` that ends in `/`. The package path now names the file.

On GitHub's runners, trial run 49333593408 (ubuntu-24.04, and macos-15 with Xcode 16.4),
on a commit whose tree is this branch's at 7122698a with the trial's workflow added:
- Each platform's build job ran `just package`, then collected its natives, kept its
  wheel and its release file. Each .NET gate packed with none of the three properties
  and found no library.
- The gather job read the four real files of both platforms, each of its kind and its
  platform, and packed the jar (804,593 bytes), the NuGet package (814,703 bytes) and
  the npm tarball (1,903,427 bytes) from them. It refused a natives directory of one
  platform.
- On each platform, the check job verified the release file's SHA-256, started its
  driver, and ran the `check` of all four packages: each example printed its line, and
  each control failed with its client's error.

On GitHub's ubuntu runner of run 49345703036, with cargo 1.100.1, at 51373fd5:
- `cargo package -p cavalry-proto --locked --no-verify` printed `Packaged`, and no
  `Verifying` or `Compiling` line. `cargo package -p cavalry-proto --locked` printed
  `Verifying` and `Compiling` after `Packaged`: the verification builds. Both wrote
  `cavalry-proto-0.1.0.crate` with SHA-256
  `e91f779244a23517d7c17ca4b01f0f847e83b6a9058f481e7c52384b2f1330aa`.

NuGet's signature, as NuGet documents it. No package was signed for this decision; the
pull request that adds `release.yml` measures it (Consequences).
- Microsoft Learn's NuGet reference "Signed packages",
  <https://learn.microsoft.com/en-us/nuget/reference/signed-packages-reference>, says
  that nuget.org repository-signs every package uploaded to it.
- A NuGet signature is the entry `.signature.p7s` at the root of the package, not a
  file beside it. That is why `dotnet nuget sign`,
  <https://learn.microsoft.com/en-us/dotnet/core/tools/dotnet-nuget-sign>, overwrites
  the package it was given, unless `--output` names another directory.

## Consequences

- A package of a release is checked on each platform as the file that is published, not
  as a file like it, and again after the release, as a user takes it from its registry.
- NuGet is the one registry whose served file is not the file the release made. The
  release compares its package by entries, without nuget.org's `.signature.p7s`. The
  pull request that adds `release.yml` tests that comparison on a package signed by
  `dotnet nuget sign` with a test certificate, which adds the same entry.
- A failure of the verify job leaves the release's book deployed, since Pages waits on
  the `github` job alone.
- Every package script has the gate and `check`, and the gate runs `check` itself, so a
  change that breaks `check` fails `just package` in every pull request. The three that
  hold both platforms also have `gather`. The Python script also has `wheel`, and the JVM
  script `build`.
- Maven Central's sources and javadoc jars are made by the gather job. Before this they
  were made nowhere.
- The release needs the owner twice: to set npm's trusted publisher immediately before
  the first run, and to approve each deployment to `release`, the preflight's and the
  release's.
- Revisit when a third platform joins the release: `scripts/natives.py`'s `RELEASE` is
  the one list.

## References

- Work item 491, the release's workflow, and its comments of 2026-12-14: the leader's
  conditions and rulings.
- Work item 482, the registries' accounts and the trusted publishers.
- Work item 370, the book's file and the Pages workflow.
- ADRs 0166, 0178, 0192, 0193, 0195, 0196.
- `scripts/natives.py`, `scripts/package-python.py`, `scripts/package-dotnet.py`,
  `scripts/package-jvm.py`, `scripts/package-node.py`.
