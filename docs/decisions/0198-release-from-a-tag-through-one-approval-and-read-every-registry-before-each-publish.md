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
  (ADR 0196) and the book's file (ADR 0197);
- the Go module at the tag `clients/go/v<version>` (ADR 0193).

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
- crates.io and PyPI by their trusted publishers;
- npm by its trusted publisher, which the owner sets up just before the first run;
- NuGet by its trusted publishing login.

Maven Central takes a token and a signing key, which are secrets of the environment.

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
- **Preflight.** A tag `v<version>-preflight.<n>`. It runs the builds and step 0, then
  stops.
- **Release.** A tag `v<version>`, whose commit is on `master`. Its version is the
  workspace's and every package's; the workflow refuses anything else.

No permission is given at the top of the file. Every action is pinned by commit. A tag
or an input reaches a step through the environment, never inside `run:` text.

**The jobs, in order:**
1. **Build**, one job on each platform. It runs `just package`'s gate there, then keeps:
   - the platform's natives, the library and the addon, which `scripts/natives.py
     collect` places under `<rid>/`;
   - its wheel (`scripts/package-python.py wheel`);
   - its Go static library;
   - its driver release file (`scripts/binaries.py pack`).

   The Linux job also packages and verifies the crates.
2. **Gather**, on Linux. From a natives directory of both platforms it packs the jar,
   the NuGet package and the npm package (`scripts/package-jvm.py`,
   `scripts/package-dotnet.py`, `scripts/package-node.py`, each `gather <natives>
   <directory>`). Each refuses a natives directory that lacks either platform, or holds
   a file whose header names another platform than its directory. It also makes the Go
   module's commit (`scripts/go-module.py commit`).
3. **Check**, one job on each platform. It unpacks that platform's release file and
   starts its driver. Against it, the job runs the `check` of each package script on the
   very files the release would publish. A check is the README's example installed as a
   user installs it, and the control: the same package with its native files taken out,
   which must fail with the client's error. The job also runs `scripts/go-module.py
   check` on the Go commit.
4. **`publish`**, in the environment `release`. It holds `id-token: write` and nothing
   else, and compiles nothing:
   - crates go up by `cargo publish --no-verify`, since the build job verified them at
     the same commit;
   - npm publishes the packed file with scripts ignored;
   - the jar is signed here, not built here.

   Its only actions are the registries' own sign-in and upload actions. Step 0 runs
   before any publish:
   - it proves the five sign-ins;
   - it reads all fifteen names;
   - it uploads Maven Central's bundle for the Portal to check and waits until the
     Portal reads it as valid, which publishes nothing.

   A preflight stops after step 0 and drops that bundle. A release goes on in this
   order: the nine crates (proto, log, shm, client, driver, control, ffi, raft,
   `cavalry`), PyPI, npm, NuGet, then Maven Central's validated bundle.
5. **`github`**, which needs `publish` and runs for a `v<version>` tag alone, outside the
   environment. It holds `contents: write` and nothing else, in this order:
   - it makes the Release as a draft, with the release files and the book's file;
   - it reads the assets back, compares them, and publishes the Release;
   - last, it pushes the Go module's tag.

   Nothing in it runs unless `publish` succeeded. So the owner's one approval gates
   all of it, while the registries' job cannot write to the repository and the
   repository's job holds no secret of the environment.

**Every publish reads first.** Before each publish, and in step 0 for all fifteen names,
the workflow reads what the registry holds under the name and version:
- nothing: it publishes;
- the same files, compared by content: it skips the publish and says so;
- other files, or a registry that cannot say: it stops.

So a failed run is run again with "Re-run failed jobs", which keeps the built
artefacts. A second attempt of `publish` asks for the owner's approval again.

**No step compares a file against a second build of it.** A build is not always
byte-for-byte the same: the Linux Go library has had three SHA-256s at one size from
three builds of the same sources. So every file the release publishes is made once, by
the build and gather jobs. That includes the Go tag's commit, which is tried on both
platforms and carried to the job that pushes it. A second attempt compares the
registry's files against what the first attempt made, never against a rebuild. A run of
every job from the start builds other bytes, so it stops at the first name that already
holds files. That is the safe way to fail.

**A release that cannot be finished.** A `v<version>` tag is never moved or deleted. A
fault that needs a new commit is released as the next patch version, under all fifteen
names. What reached a registry under the unfinished version is marked where that
registry allows it: yanked, deprecated or unlisted. The preflight exists so that this
does not happen.

**Pages.** The book's site is not deployed from the tag's run. The Pages workflow of work
item 370 starts
when this workflow completes with success for a `v<version>` tag, runs at `master`, and
reads each release's book from its published Release (ADR 0197).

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
  the bundle. Without the preflight, the release itself would be the first run of all
  six.
- **Each package's check only in `just package`, before the release.** Lost: `just
  package` packs one platform's file. The release publishes a jar, a NuGet package and
  an npm package of both platforms, gathered on Linux. Only a check of those very files
  on each platform shows that each holds what its platform loads.
- **A release tool, such as cargo-release or GoReleaser.** Lost: none of them publishes
  to all six places. Each would be a dependency holding the job's tokens.

## Evidence

On a MacBook Pro (Apple silicon), macOS 26:
- The four package gates pass, each now packing from a natives directory: `python3
  scripts/package-{python,dotnet,jvm,node}.py` against a running driver. The .NET gate
  packs both ways, the README's `CavalryNativeLibrary` and the release's
  `CavalryNatives`, and finds the same library at the same place.
- `gather` packed the jar, the NuGet package and the npm tarball from a natives directory
  of this Mac's library and addon, plus Linux stand-ins with an x86-64 ELF header. The
  jar holds `native/linux-x64/` and `native/osx-arm64/`. The NuGet package holds
  `runtimes/linux-x64/native/` and `runtimes/osx-arm64/native/`. The tarball holds
  `prebuilds/linux-x64/` and `prebuilds/darwin-arm64/`.
- `check` then passed on each of the three and on the kept wheel. Each README's example
  printed `1000 messages over cavalry:ipc, position 64000`. Each control failed with
  its client's error.
- The first `CavalryNatives` item put the library at
  `runtimes/osx-arm64/native/osx-arm64/`, because NuGet appends a wildcard's directory to
  a `PackagePath` that ends in `/`. The package path now names the file.

The Linux side, with both platforms built on GitHub's runners, is in the pull request's
body.

## Consequences

- A package of a release is checked on each platform as the file that is published, not
  as a file like it.
- Every package script now has the same three forms: the gate, `gather` where a package
  holds both platforms, and `check`. The gate runs `check` itself, so a change that
  breaks `check` fails `just package` in every pull request.
- The release needs the owner twice: to set npm's trusted publisher just before the
  first run, and to approve each deployment to `release`, the preflight's and the
  release's.
- Revisit when a third platform joins the release: `scripts/natives.py`'s `RELEASE` is
  the one list.

## References

- Work item 491, the release's workflow, and its comments of 2026-12-14: the leader's
  conditions and rulings.
- Work item 482, the registries' accounts.
- ADRs 0166, 0178, 0192, 0193, 0195, 0196, 0197.
- `scripts/natives.py`, `scripts/package-python.py`, `scripts/package-dotnet.py`,
  `scripts/package-jvm.py`, `scripts/package-node.py`.
