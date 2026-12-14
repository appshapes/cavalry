#!/usr/bin/env python3
"""What the release workflow asks before it publishes anything: is this tag a release's,
what would it publish, and what does each registry already hold under that version
(work item 491; ADR 0198).

A release publishes fifteen names in six places, and most of a publish cannot be taken
back. So every publish reads first, and step 0 reads all fifteen before the first. A
name the registry does not hold is published; a name it holds with the same files is
skipped, and the run says so; a name it holds with other files, or a registry that
cannot say, stops the release. "Re-run failed jobs" then reads again and skips what the
first attempt published.

Subcommands:

- `tag <tag>`: the tag that started the run, `v<version>` or
  `v<version>-preflight.<n>`. Its version must be the workspace's and every package's,
  and its commit, this checkout's `HEAD`, must be on `origin/master`. Prints `release
  <version>` or `preflight <version>`.
- `manifest <directory> <version> <manifest.json>`: what the release would publish,
  with each file's SHA-256, from the build and gather jobs' files in `<directory>`:

      crates/<crate>-<version>.crate          the nine crates
      wheels/cavalry_client-<version>-*.whl   one wheel for each platform
      npm/appshapes-cavalry-<version>.tgz
      nuget/AppShapes.Cavalry.<version>.nupkg
      maven/cavalry-<version>.jar, .pom, -sources.jar, -javadoc.jar
      release/<file>                          the GitHub Release's assets
      go/commit                               the Go module tag's commit, one line

  Every one must be there, and nothing else.
- `read <manifest.json> [<name>]`: reads each name, or the one named, and prints one
  line for each: `publish`, `skip` or `stop`, with what was found. Exits 0 when no name
  stops, and 1 when one does.
- `release-ready <manifest.json>`: exits 0 when the Release at the tag, read with the
  github job's token (`GITHUB_TOKEN`), which a draft needs, holds every asset of the
  manifest with its bytes and nothing else. The github job asks it between the
  draft's upload and its publish.
- `crates <manifest.json>`: packs the nine crates at this checkout with `cargo package
  --no-verify --locked` and requires each `.crate` to have the SHA-256 the manifest
  holds. `--no-verify` writes the file from the sources without a build, so it runs no
  dependency's code in the job that holds the tokens.
- `prove pypi` and `prove npm`: step 0's proof of the two sign-ins this script makes. It
  asks GitHub for the job's OIDC token with the registry's audience and exchanges it at
  the registry for a short-lived token, which it never prints and then drops. The other
  three sign-ins are proved by their own actions (crates.io's and NuGet's) and by the
  upload of Maven Central's bundle. Neither request follows a redirect, so the bearer
  GitHub gives for asking and the OIDC token go to GitHub's token service and to the
  registry and to no other host: a 3xx is an answer, and the proof fails on it.
- `maven-bundle <manifest.json> <bundle.zip>`: Maven Central's bundle of the four files,
  each with the `.asc` signature the workflow made beside it and the `.md5` and `.sha1`
  this writes, under `com/appshapes/cavalry/<version>/`.
- `maven-upload <bundle.zip>`, `maven-wait <id> <state> <seconds>`, `maven-publish
  <id>`, `maven-drop <id>`: the Portal's publisher API, signed in by the environment's
  `MAVEN_CENTRAL_TOKEN_USERNAME` and `MAVEN_CENTRAL_TOKEN_PASSWORD`, which go to
  central.sonatype.com and to no other host, not even through a redirect: no Portal
  request follows one, and a 3xx is an answer the step fails on. The upload is
  `USER_MANAGED`, so the Portal validates the bundle and publishes nothing until
  `maven-publish`. `maven-upload` prints the deployment's id, which step 0 keeps in a
  file of its job for the Maven Central publish or the preflight's drop; a re-run
  uploads a new bundle (docs/how-to/cut-a-release.md). `maven-wait` polls every 10 seconds until the state is
  reached, and fails at `FAILED`, with the Portal's errors, or at the bound, with the
  state, or, when the last request gave none, its HTTP status or that no answer came.
- `nuget-signed <package.nupkg>`: the test of the NuGet read that ADR 0198's
  Consequences asks for. It signs a copy of the package with `dotnet nuget sign` and a
  self-signed code-signing certificate that `openssl` makes for this run alone, then
  requires the signed copy to hold `.signature.p7s` and `entries()` to find the same
  entries in both. nuget.org adds its repository signature as that same entry, so this
  says the read of NuGet below, and the verify job's, would say `skip` for nuget.org's
  package of this release, not `stop`. Everything it writes is in a temporary
  directory: the package and every certificate store are left as they were, and it
  signs in to nothing.

How each place is read. No read needs a sign-in; GitHub's alone sends a token when the
environment holds one, since without one it cannot see a draft:

- crates.io: its sparse index, `https://index.crates.io/<a>/<b>/<crate>`, one JSON line
  for each version, whose `cksum` is the SHA-256 of the `.crate` crates.io received.
- PyPI: `https://pypi.org/pypi/cavalry-client/<version>/json`, whose `urls` give each
  file's name and `digests.sha256`; 404 when PyPI holds no such version. A version that
  holds some of the wheels and not the rest is published for the rest.
- npm: the package's document, `https://registry.npmjs.org/@appshapes%2fcavalry`, whose
  `versions[<version>].dist.integrity` is the SHA-512 of the tarball.
- NuGet: the flat container, `https://api.nuget.org/v3-flatcontainer/appshapes.cavalry/`.
  nuget.org signs every package it accepts, which adds `.signature.p7s` to it, so the
  package is compared entry by entry, without that one.
- Maven Central: `https://repo1.maven.org/maven2/com/appshapes/cavalry/<version>/`, each
  file's bytes.
- GitHub: the Release at the tag, found by its `tag_name` in the API's list of
  Releases, `https://api.github.com/repos/appshapes/cavalry/releases`, and each asset
  by its `digest` or its bytes. The API's endpoint for one tag serves a published
  Release alone, and the list shows a draft only to a token that can push to the
  repository: the `github` job's, which holds `contents: write`, and not the `publish`
  job's `contents: read` (ADR 0198). So the read sends `GITHUB_TOKEN`, when the
  environment holds it, as an `Authorization` header to api.github.com and to no other
  host, not even through a redirect. A token also raises GitHub's bound on reads from
  60 an hour for each address, past which GitHub answers 403 and the release stops. A
  read that finds no Release at the tag says it found no published one, or none its
  token can see, and never that the repository has none.
- Go: the module's tag, by the Go proxy's `.info`, whose `Origin.Hash` is the tag's
  commit, and by `git ls-remote`.

Every read has a bound: three tries, five seconds apart, for an answer of 5xx or none,
and 30 seconds for each wait on the network within a try, to connect or for the next
bytes. That bounds each wait, not a whole answer that keeps arriving slowly, nor
`crates`'s `cargo package`: the job that runs this bounds the whole with its
`timeout-minutes`. A registry that still does not answer cannot say,
and stops the release. So does one that answers 200 without a field the read needs, or
with that field `null` or of another type: the Go proxy's `.info` without a commit in
`Origin.Hash`, npm's document or NuGet's index without `versions`. A missing field is
never read as "nothing held". Python 3.9 standard library only (ADR 0003).
"""

import base64
import hashlib
import http.client
import io
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
import zipfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
HELP = "see docs/decisions/0198-release-from-a-tag-through-one-approval-and-read-every-registry-before-each-publish.md"
REPOSITORY = "appshapes/cavalry"
AGENT = f"cavalry-release (+https://github.com/{REPOSITORY})"
# The nine crates in the order the release publishes them, each after those it depends
# on (ADR 0192; ADR 0198).
CRATES = ("cavalry-proto", "cavalry-log", "cavalry-shm", "cavalry-client", "cavalry-driver", "cavalry-control",
          "cavalry-ffi", "cavalry-raft", "cavalry")
PYPI = "cavalry-client"
NPM = "@appshapes/cavalry"
NUGET = "AppShapes.Cavalry"
MAVEN = ("com.appshapes", "cavalry")
GO_MODULE = "github.com/appshapes/cavalry/clients/go"
# Each name keyed by its place, since a crate and the PyPI package share
# `cavalry-client`.
CRATE_KEYS = {f"crates.io:{crate}": crate for crate in CRATES}
PYPI_KEY = f"pypi:{PYPI}"
NPM_KEY = f"npm:{NPM}"
NUGET_KEY = f"nuget:{NUGET}"
MAVEN_KEY = "maven:" + ":".join(MAVEN)
RELEASE_KEY = "github:release"
GO_KEY = f"go:{GO_MODULE}"
TAG = re.compile(r"v(\d+\.\d+\.\d+)(?:-preflight\.(\d+))?")
SECONDS = 30
TRIES = 3
PAUSE = 5
# The list of Releases is read a page at a time, to a bound of pages.
RELEASES_PAGE = 100
RELEASES_PAGES = 10
# The entry a NuGet signature is, at the root of the package, nuget.org's among them.
SIGNATURE = ".signature.p7s"


class ReleaseError(Exception):
    """A tag, a manifest or a checkout the release must not go on from."""


class CannotSay(Exception):
    """A registry that did not answer within the bound, or answered in a way this does
    not read."""


def names():
    """The fifteen names, in the order the release publishes them."""
    return list(CRATE_KEYS) + [PYPI_KEY, NPM_KEY, NUGET_KEY, MAVEN_KEY, RELEASE_KEY, GO_KEY]


# The version of each package, as its file states it.

def versions():
    """{where: version} for the workspace and every package that states its own."""
    def read(path):
        with open(os.path.join(ROOT, path), encoding="utf-8") as f:
            return f.read()

    def found(path, pattern):
        match = re.search(pattern, read(path), flags=re.M)
        return match.group(1) if match else None

    said = {
        "Cargo.toml [workspace.package]": found("Cargo.toml", r'^\[workspace\.package\][^\[]*?^version = "([^"]+)"'),
        "clients/python/pyproject.toml": found("clients/python/pyproject.toml", r'^version = "([^"]+)"'),
        "clients/node/package.json": json.loads(read("clients/node/package.json")).get("version"),
        "clients/dotnet/Cavalry.csproj": found("clients/dotnet/Cavalry.csproj", r"<Version>([^<]+)</Version>"),
        "clients/jvm/pom.xml": found("clients/jvm/pom.xml", r"^  <version>([^<]+)</version>"),
    }
    for crate in CRATES:
        manifest = os.path.join("crates", crate, "Cargo.toml")
        if not re.search(r"^version\.workspace = true$", read(manifest), flags=re.M):
            said[manifest] = found(manifest, r'^version = "([^"]+)"') or "(none)"
    # The family's pins of each other, which every crate takes from the workspace
    # (ADR 0192); scripts/publish-dry-run.py checks that each crate does.
    for name, pin in re.findall(r'^(cavalry[a-z-]*) = \{[^}]*version = "=([^"]+)"', read("Cargo.toml"), flags=re.M):
        said[f"Cargo.toml [workspace.dependencies] {name}"] = pin
    return said


def tag(text, on_master):
    """("release" or "preflight", version) of a tag the release goes on from; a
    ReleaseError for any other. `on_master` says whether HEAD is on origin/master."""
    match = TAG.fullmatch(text)
    if match is None:
        raise ReleaseError(f"the tag {text!r} is neither v<version> nor v<version>-preflight.<n>, with <version> three "
                           f"numbers; a release starts from such a tag alone")
    version = match.group(1)
    other = {where: said for where, said in versions().items() if said != version}
    if other:
        raise ReleaseError(f"the tag's version is {version}, and "
                           + "; ".join(f"{where} says {said}" for where, said in sorted(other.items()))
                           + ": a release publishes one version under every name, so tag the commit that states it")
    if not on_master:
        raise ReleaseError(f"the tag {text}'s commit is not on origin/master: a release, and its preflight, are cut from "
                           f"a commit on master alone")
    return ("preflight" if match.group(2) else "release"), version


def head_on_master(cwd=ROOT):
    """Whether this checkout's HEAD is an ancestor of origin/master, which the workflow
    fetches before it asks; a ReleaseError when the checkout holds no origin/master."""
    held = subprocess.run(["git", "rev-parse", "--verify", "--quiet", "origin/master^{commit}"], cwd=cwd,
                          stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0
    if not held:
        raise ReleaseError("this checkout holds no origin/master, so whether the tag's commit is on master is "
                           "unknown: run `git fetch origin master` first, as release.yml does")
    return subprocess.run(["git", "merge-base", "--is-ancestor", "HEAD", "origin/master"], cwd=cwd,
                          stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0


# What the release would publish.

def digest(data, algorithm="sha256"):
    return hashlib.new(algorithm, data).hexdigest()


def expected(version):
    """{name: [file names the manifest must hold for it]}, with the wheels and the
    Release's assets as patterns, since their names carry a platform or are the build's."""
    files = {key: [f"crates/{crate}-{version}.crate"] for key, crate in CRATE_KEYS.items()}
    files[PYPI_KEY] = [f"wheels/cavalry_client-{version}-*.whl"]
    files[NPM_KEY] = [f"npm/appshapes-cavalry-{version}.tgz"]
    files[NUGET_KEY] = [f"nuget/{NUGET}.{version}.nupkg"]
    files[MAVEN_KEY] = [f"maven/cavalry-{version}{suffix}" for suffix in
                        (".jar", ".pom", "-sources.jar", "-javadoc.jar")]
    files[RELEASE_KEY] = ["release/*"]
    files[GO_KEY] = ["go/commit"]
    return files


def manifest(directory, version):
    """{"version", "names": {name: {path: sha256}}, "commit"} of a directory of the build
    and gather jobs' files, laid out as the docstring says."""
    present = set()
    for base, _, files in os.walk(directory):
        for name in files:
            present.add(os.path.relpath(os.path.join(base, name), directory).replace(os.sep, "/"))
    taken, made = set(), {}
    for name, patterns in expected(version).items():
        made[name] = {}
        for pattern in patterns:
            if "*" in pattern:
                prefix, suffix = pattern.split("*", 1)
                matched = sorted(path for path in present if path.startswith(prefix) and path.endswith(suffix)
                                 and "/" not in path[len(prefix):])
            else:
                matched = [pattern] if pattern in present else []
            if not matched:
                raise ReleaseError(f"{directory} holds no {pattern}, which the release publishes for {name}")
            for path in matched:
                with open(os.path.join(directory, path), "rb") as f:
                    made[name][path] = digest(f.read())
                taken.add(path)
    if len(made[PYPI_KEY]) != 2:
        raise ReleaseError(f"{directory} holds {len(made[PYPI_KEY])} wheels, and a release publishes one for each of "
                           f"its two platforms: {sorted(made[PYPI_KEY])}")
    stray = sorted(present - taken)
    if stray:
        raise ReleaseError(f"{directory} holds files the release does not publish: {stray}")
    with open(os.path.join(directory, "go", "commit"), encoding="utf-8") as f:
        commit = f.read().strip()
    if not re.fullmatch(r"[0-9a-f]{40}", commit):
        raise ReleaseError(f"{directory}/go/commit holds {commit!r}, and it must hold the Go tag's commit, 40 hex digits")
    return {"version": version, "names": made, "commit": commit, "directory": os.path.abspath(directory)}


# Reading the registries.

def github_token():
    """The token release.yml gives the read in GITHUB_TOKEN, or None."""
    return os.environ.get("GITHUB_TOKEN") or None


def fetch(url, accept=None):
    """(status, body) of a GET, within the bound; 404 and 410 are answers. A CannotSay
    when no answer came, or only 5xx ones. A request to api.github.com carries
    GITHUB_TOKEN when the environment holds it, and a request to any other host does
    not."""
    headers = {"User-Agent": AGENT}
    if accept:
        headers["Accept"] = accept
    where = urllib.parse.urlsplit(url)
    token = github_token() if (where.scheme, where.hostname) == ("https", "api.github.com") else None
    last = None
    for attempt in range(TRIES):
        if attempt:
            time.sleep(PAUSE)
        request = urllib.request.Request(url, headers=headers)
        if token:
            # Unredirected: urllib carries the other headers to the host a redirect
            # names, and this one stays with api.github.com.
            request.add_unredirected_header("Authorization", f"Bearer {token}")
        try:
            with urllib.request.urlopen(request, timeout=SECONDS) as answer:
                return answer.status, answer.read()
        except urllib.error.HTTPError as error:
            if error.code < 500:
                return error.code, error.read()
            last = f"HTTP {error.code}"
        except (urllib.error.URLError, OSError, http.client.HTTPException) as error:
            # HTTPException: an answer cut short (IncompleteRead) or with no status line
            # (BadStatusLine), neither of which is an OSError.
            last = str(error) or type(error).__name__
    raise CannotSay(f"{url} gave no answer in {TRIES} tries of {SECONDS} seconds: {last}")


def found(status, url):
    """Whether a status says the thing at `url` is there (200) or not (404, 410)."""
    if status == 200:
        return True
    if status in (404, 410):
        return False
    raise CannotSay(f"{url} answered {status}")


def index_path(crate):
    """The sparse index's path of a crate whose name has four or more characters."""
    return f"{crate[0:2]}/{crate[2:4]}/{crate}"


def read_crate(get, crate, version, files):
    url = f"https://index.crates.io/{index_path(crate)}"
    status, body = get(url)
    if not found(status, url):
        return "publish", "crates.io has no such crate"
    want = next(iter(files.values()))
    for line in body.decode("utf-8").splitlines():
        # Indexed, not defaulted: a line without `vers` or `cksum` cannot say.
        entry = json.loads(line)
        if entry["vers"] == version:
            if entry["cksum"] == want:
                return "skip", f"crates.io holds {version} with the same SHA-256"
            return "stop", f"crates.io holds {version} with SHA-256 {entry['cksum']}, and this release's is {want}"
    return "publish", f"crates.io holds no {version}"


def read_pypi(get, version, files):
    url = f"https://pypi.org/pypi/{PYPI}/{version}/json"
    status, body = get(url)
    if not found(status, url):
        return "publish", f"PyPI holds no {version}"
    held = {entry["filename"]: entry["digests"]["sha256"] for entry in json.loads(body)["urls"]}
    ours = {os.path.basename(path): sha for path, sha in files.items()}
    other = sorted(name for name in held if ours.get(name) != held[name])
    if other:
        return "stop", f"PyPI holds {version} with files this release did not make, or other bytes: {other}"
    missing = sorted(set(ours) - set(held))
    if missing:
        return "publish", f"PyPI holds {version} with {sorted(held)} alone, the same bytes; it lacks {missing}"
    return "skip", f"PyPI holds {version} with the same wheels"


def read_npm(get, version, files):
    url = f"https://registry.npmjs.org/{NPM.replace('/', '%2f')}"
    status, body = get(url, "application/json")
    if not found(status, url):
        return "publish", "npm has no such package"
    # Indexed, not defaulted: a document without `versions` cannot say what npm holds.
    listed = json.loads(body)["versions"]
    if not isinstance(listed, dict):
        raise CannotSay(f"{url} answered with `versions` that is not an object")
    if version not in listed:
        return "publish", f"npm holds no {version}"
    ours = "sha512-" + base64.b64encode(hashlib.sha512(manifest_file(files)).digest()).decode("ascii")
    held = listed[version]["dist"]["integrity"]
    if held == ours:
        return "skip", f"npm holds {version} with the same SHA-512"
    return "stop", f"npm holds {version} with integrity {held}, and this release's is {ours}"


def entries(data):
    """{name: bytes} of a NuGet package's entries, without the signature nuget.org adds."""
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        return {name: archive.read(name) for name in archive.namelist() if name != SIGNATURE}


def read_nuget(get, version, files):
    lower = NUGET.lower()
    url = f"https://api.nuget.org/v3-flatcontainer/{lower}/index.json"
    status, body = get(url)
    if not found(status, url):
        return "publish", "nuget.org has no such package"
    # Indexed, not defaulted: an index without `versions` cannot say what nuget.org holds.
    listed = json.loads(body)["versions"]
    if not isinstance(listed, list):
        raise CannotSay(f"{url} answered with `versions` that is not a list")
    if version not in listed:
        return "publish", f"nuget.org holds no {version}"
    url = f"https://api.nuget.org/v3-flatcontainer/{lower}/{version}/{lower}.{version}.nupkg"
    status, body = get(url)
    if not found(status, url):
        raise CannotSay(f"nuget.org lists {version} and serves no package at {url}")
    ours = entries(manifest_file(files))
    held = entries(body)
    if held == ours:
        return "skip", f"nuget.org holds {version} with the same entries, its signature aside"
    differ = sorted(name for name in set(held) | set(ours) if held.get(name) != ours.get(name))
    return "stop", f"nuget.org holds {version} with other entries: {differ}"


def read_maven(get, version, files):
    group, artifact = MAVEN
    base = f"https://repo1.maven.org/maven2/{group.replace('.', '/')}/{artifact}/{version}"
    held, absent = {}, []
    for path, sha in files.items():
        url = f"{base}/{os.path.basename(path)}"
        status, body = get(url)
        if found(status, url):
            held[path] = digest(body)
        else:
            absent.append(path)
    if not held:
        return "publish", f"Maven Central holds no {version}"
    other = sorted(path for path, sha in held.items() if files[path] != sha)
    if other or absent:
        return "stop", (f"Maven Central holds {version} with "
                        + (f"other bytes in {[os.path.basename(p) for p in other]}" if other else "some files")
                        + (f" and without {[os.path.basename(p) for p in absent]}" if absent else ""))
    return "skip", f"Maven Central holds {version} with the same files"


def releases_at(get, tag):
    """Every Release in the repository's list of Releases whose tag name is `tag`. The
    list holds the drafts when the token can push to the repository, and the published
    Releases alone otherwise; the endpoint for one tag serves a published Release alone
    whatever the token."""
    held = []
    for page in range(1, RELEASES_PAGES + 1):
        url = f"https://api.github.com/repos/{REPOSITORY}/releases?per_page={RELEASES_PAGE}&page={page}"
        status, body = get(url, "application/vnd.github+json")
        if status != 200:
            raise CannotSay(f"{url} answered {status}")
        listed = json.loads(body)
        if not isinstance(listed, list):
            raise CannotSay(f"{url} answered with no list of Releases")
        held += [release for release in listed if release["tag_name"] == tag]
        if len(listed) < RELEASES_PAGE:
            return held
    raise CannotSay(f"the repository lists more than {RELEASES_PAGE * RELEASES_PAGES} Releases, and this reads "
                    f"that many alone")


def read_github_release(get, version, files):
    tag = f"v{version}"
    at_tag = releases_at(get, tag)
    if not at_tag:
        if github_token():
            return "publish", (f"the repository has no Release at {tag} that this token can see; a token sees a draft "
                               f"only if it can push to the repository, as the github job's contents: write can")
        return "publish", (f"the repository has no published Release at {tag}; a draft cannot be seen from here, "
                           f"since the environment holds no GITHUB_TOKEN")
    if len(at_tag) > 1:
        return "stop", (f"the repository has {len(at_tag)} Releases at {tag}: "
                        + ", ".join(f"id {release['id']}, " + ("a draft" if release["draft"] else "published")
                                    for release in at_tag)
                        + "; a release finishes one Release at its tag, so delete the drafts it must not finish "
                          "in the repository's Releases, then re-run")
    release = at_tag[0]
    ours = {os.path.basename(path): sha for path, sha in files.items()}
    held = {}
    for asset in release["assets"]:
        said = asset.get("digest") or ""
        if said.startswith("sha256:"):
            held[asset["name"]] = said[len("sha256:"):]
        else:
            status, data = get(asset["browser_download_url"])
            if not found(status, asset["browser_download_url"]):
                raise CannotSay(f"the Release v{version} lists {asset['name']} and serves no file for it")
            held[asset["name"]] = digest(data)
    other = sorted(name for name in held if ours.get(name) != held[name])
    if other:
        return "stop", f"the Release v{version} holds assets this release did not make, or other bytes: {other}"
    if release["draft"]:
        return "publish", f"the Release v{version} is a draft, with {sorted(held)}; the release finishes it"
    missing = sorted(set(ours) - set(held))
    if missing:
        return "stop", f"the Release v{version} is published without {missing}"
    return "skip", f"the Release v{version} is published with the same assets"


def read_go(get, version, commit, remote_tag):
    """`remote_tag` is the commit origin's tag clients/go/v<version> names, or None."""
    url = f"https://proxy.golang.org/{GO_MODULE}/@v/v{version}.info"
    status, body = get(url)
    proxy = None
    if found(status, url):
        # The GOPROXY protocol requires `Version` and `Time` alone. A proxy that holds the
        # version and gives no commit cannot say whether it is this release's, and it
        # keeps the first one it saw (ADR 0193).
        info = json.loads(body)
        origin = info.get("Origin") if isinstance(info, dict) else None
        proxy = origin.get("Hash") if isinstance(origin, dict) else None
        if not isinstance(proxy, str) or not re.fullmatch(r"[0-9a-f]{40}", proxy):
            raise CannotSay(f"the Go proxy holds v{version}, and its .info gives no commit in Origin.Hash "
                            f"({body[:200]!r}), so whether it holds this release's commit is unknown")
    if remote_tag is None and proxy is None:
        return "publish", f"neither the repository nor the Go proxy has clients/go/v{version}"
    said = {where: hash_ for where, hash_ in (("the repository's tag", remote_tag), ("the Go proxy", proxy)) if hash_}
    other = {where: hash_ for where, hash_ in said.items() if hash_ != commit}
    if other:
        return "stop", ("clients/go/v" + version + " names another commit: "
                        + ", ".join(f"{where} says {hash_}" for where, hash_ in other.items())
                        + f", and this release made {commit}")
    return "skip", f"clients/go/v{version} names this release's commit {commit}"


def load(path):
    """The manifest at `path`, carried from one job to another. Its directory is stored
    relative to the manifest's own, since a macOS runner's workspace is not Linux's, and
    every file is checked against the manifest's SHA-256 before anything reads it: the
    file compared with a registry is the manifest's file."""
    with open(path, encoding="utf-8") as f:
        made = json.load(f)
    made["directory"] = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(path)), made["directory"]))
    for name in names():
        for file, sha in made["names"][name].items():
            with open(os.path.join(made["directory"], file), "rb") as f:
                if digest(f.read()) != sha:
                    raise ReleaseError(f"{file} under {made['directory']} is not the file the manifest names: "
                                       f"its SHA-256 differs. Download the run's artefact `release` again")
    return made


def release_ready(made, get=fetch):
    """None when the Release at the tag is a draft, or published, holding every asset of
    the manifest with its bytes and nothing else; otherwise what it lacks."""
    verdict, said = read_github_release(get, made["version"], Files(made["names"][RELEASE_KEY], made["directory"]))
    if verdict == "skip":
        return None
    if verdict == "publish" and "is a draft" in said:
        held = {asset["name"] for asset in releases_at(get, f"v{made['version']}")[0]["assets"]}
        missing = sorted({os.path.basename(path) for path in made["names"][RELEASE_KEY]} - held)
        return f"the draft lacks {missing}" if missing else None
    return said


def remote_go_tag(version):
    """The commit origin's tag clients/go/v<version> names, or None."""
    try:
        run = subprocess.run(["git", "ls-remote", "origin", f"refs/tags/clients/go/v{version}"], cwd=ROOT,
                             capture_output=True, text=True, timeout=SECONDS)
    except (subprocess.SubprocessError, OSError) as error:
        raise CannotSay(f"git ls-remote origin gave no answer within {SECONDS} seconds: {error}")
    if run.returncode != 0:
        raise CannotSay(f"git ls-remote origin failed: {run.stderr.strip()}")
    line = run.stdout.strip()
    return line.split()[0] if line else None


def path_in(files, path):
    """The file on disk of a manifest's path; `files` carries the manifest's directory."""
    return os.path.join(files.directory, path) if hasattr(files, "directory") else path


def manifest_file(files):
    """The bytes of a name's one file, which must still have the SHA-256 the manifest
    holds for it, so that what a read compares is the file the release publishes."""
    path = next(iter(files))
    with open(path_in(files, path), "rb") as f:
        data = f.read()
    if digest(data) != files[path]:
        raise CannotSay(f"{path_in(files, path)} has SHA-256 {digest(data)}, and the manifest holds {files[path]} for "
                        f"it: read with the directory the manifest was written from")
    return data


class Files(dict):
    """A name's {path: sha256}, knowing the directory its paths are under."""

    def __init__(self, items, directory):
        super().__init__(items)
        self.directory = directory


def read(made, name, get=fetch, go_tag=remote_go_tag):
    """("publish" | "skip" | "stop", what was found) for one name of a manifest."""
    version = made["version"]
    if name not in made["names"]:
        raise ReleaseError(f"{name} is not one of the release's names: {', '.join(names())}")
    files = Files(made["names"][name], made["directory"])
    try:
        if name in CRATE_KEYS:
            return read_crate(get, CRATE_KEYS[name], version, files)
        if name == PYPI_KEY:
            return read_pypi(get, version, files)
        if name == NPM_KEY:
            return read_npm(get, version, files)
        if name == NUGET_KEY:
            return read_nuget(get, version, files)
        if name == MAVEN_KEY:
            return read_maven(get, version, files)
        if name == RELEASE_KEY:
            return read_github_release(get, version, files)
        if name == GO_KEY:
            return read_go(get, version, made["commit"], go_tag(version))
    except CannotSay as error:
        return "stop", f"cannot say: {error}"
    except (ValueError, KeyError, TypeError, AttributeError, zipfile.BadZipFile) as error:
        # A field missing, `null`, or of another type: the registry answered, but not in
        # the shape this reads, so it cannot say what it holds.
        return "stop", f"cannot say: the answer is not what this reads ({type(error).__name__}: {error})"
    raise ReleaseError(f"{name} is not one of the release's names: {', '.join(names())}")


# Step 0's crates.

def crates(made, run=subprocess.run):
    """Packs the nine at this checkout without a build and requires each SHA-256 to be
    the manifest's; the findings, empty when every crate is the same."""
    findings = []
    with tempfile.TemporaryDirectory(prefix="cavalry-release-crates-") as target:
        packed = run(["cargo", "package", "--no-verify", "--locked", "--target-dir", target]
                     + [argument for crate in CRATES for argument in ("-p", crate)],
                     cwd=ROOT, capture_output=True, text=True)
        if packed.returncode != 0:
            return [f"cargo package --no-verify failed: {packed.stderr.strip()}"]
        for crate in CRATES:
            path = os.path.join(target, "package", f"{crate}-{made['version']}.crate")
            want = made["names"][f"crates.io:{crate}"][f"crates/{crate}-{made['version']}.crate"]
            if not os.path.isfile(path):
                findings.append(f"{crate}: cargo package wrote no {os.path.basename(path)}")
                continue
            with open(path, "rb") as f:
                got = digest(f.read())
            if got != want:
                findings.append(f"{crate}: packed here with SHA-256 {got}, and the build job's is {want}")
    return findings


# The NuGet read, tried on a signed package (ADR 0198, Consequences).

def nuget_signed(package, run=subprocess.run):
    """Signs a copy of the NuGet package at `package` and compares the two as the NuGet
    read compares nuget.org's package with the release's: (findings, what was found).
    The findings are empty when signing added `.signature.p7s` and `entries()` finds the
    same entries in both."""
    name = os.path.basename(package)
    with open(package, "rb") as f:
        unsigned = f.read()
    if not zipfile.is_zipfile(io.BytesIO(unsigned)):
        return [f"{package} is no zip file, so it is no NuGet package"], ""
    # Telemetry off and no banner: the job's log holds what signing said, and nothing else.
    environment = dict(os.environ, DOTNET_CLI_TELEMETRY_OPTOUT="1", DOTNET_NOLOGO="1")
    with tempfile.TemporaryDirectory(prefix="cavalry-release-nuget-") as temp:
        key, certificate, pfx = (os.path.join(temp, part) for part in ("signer.key", "signer.pem", "signer.pfx"))
        copy, signed = os.path.join(temp, "unsigned"), os.path.join(temp, "signed")
        os.mkdir(copy)
        os.mkdir(signed)
        shutil.copyfile(package, os.path.join(copy, name))
        # A key of 3072 bits and SHA-256, valid for two days, for code signing alone:
        # what `dotnet nuget sign` asks of an author's certificate. The PKCS #12 file has
        # an empty password, so no password reaches a command line.
        steps = (
            ["openssl", "req", "-x509", "-newkey", "rsa:3072", "-sha256", "-days", "2", "-nodes",
             "-subj", "/CN=Cavalry release test signer", "-addext", "basicConstraints=critical,CA:FALSE",
             "-addext", "keyUsage=critical,digitalSignature", "-addext", "extendedKeyUsage=codeSigning",
             "-keyout", key, "-out", certificate],
            ["openssl", "pkcs12", "-export", "-inkey", key, "-in", certificate, "-out", pfx, "-passout", "pass:"],
            ["dotnet", "nuget", "sign", os.path.join(copy, name), "--certificate-path", pfx, "--output", signed],
        )
        said = []
        for step in steps:
            try:
                done = run(step, cwd=temp, env=environment, capture_output=True, text=True)
            except OSError as error:
                return [f"{step[0]} could not start: {error}. This needs the .NET SDK's `dotnet` and `openssl` "
                        f"on the PATH"], ""
            if done.returncode != 0:
                return [f"`{' '.join(step[:3])}` failed with exit status {done.returncode}: "
                        f"{(done.stderr.strip() or done.stdout.strip())[-2000:]}"], ""
            if step[0] == "dotnet":
                # Its warnings by their codes alone, and not the certificate it prints:
                # NU3002 for no timestamp, NU3018 and NU3042 for a root it does not trust.
                said = [line.strip() for line in (done.stdout + done.stderr).splitlines()
                        if re.search(r"\bNU\d{4}\b", line)]
        written = os.path.join(signed, name)
        if not os.path.isfile(written):
            return [f"dotnet nuget sign wrote no {name} under its --output directory"], ""
        with open(written, "rb") as f:
            data = f.read()
    if not zipfile.is_zipfile(io.BytesIO(data)):
        return [f"the {name} dotnet nuget sign wrote is no zip file"], ""
    with zipfile.ZipFile(io.BytesIO(unsigned)) as archive:
        before = archive.namelist()
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        after = archive.namelist()
        signature = archive.getinfo(SIGNATURE).file_size if SIGNATURE in after else None
    findings = []
    if SIGNATURE in before:
        findings.append(f"{name} holds {SIGNATURE} already, so it is not the unsigned package the gather job makes")
    if signature is None:
        findings.append(f"the package dotnet nuget sign wrote holds no {SIGNATURE}, so the comparison was not tried "
                        f"on a signed package")
    ours, theirs = entries(unsigned), entries(data)
    differ = sorted(entry for entry in set(ours) | set(theirs) if ours.get(entry) != theirs.get(entry))
    if differ:
        findings.append(f"signing changed entries other than {SIGNATURE}: {differ}, so the NuGet read would say "
                        f"`stop` for nuget.org's package of every release")
    summary = (f"{name}: {len(unsigned):,} bytes, SHA-256 {digest(unsigned)}, {len(before)} entries; signed by "
               f"dotnet nuget sign: {len(data):,} bytes, SHA-256 {digest(data)}, {len(after)} entries, {SIGNATURE} "
               f"of {signature or 0:,} bytes added; entries() the same: {'yes' if not differ else 'no'}"
               + (f". dotnet nuget sign said: {' | '.join(said)}" if said else ""))
    return findings, summary


# Step 0's sign-ins, and Maven Central's Portal.

class FollowNoRedirect(urllib.request.HTTPRedirectHandler):
    """urllib follows a redirect of a GET, and of a POST as a GET, and carries the
    request's headers to the host the redirect names. What `send` carries is a credential
    for one host, GitHub's token service, PyPI, npm or the Portal, so it follows none: a
    3xx comes back as the answer, which every caller refuses."""

    def redirect_request(self, request, fp, code, msg, headers, newurl):
        return None


# build_opener leaves out the default redirect handler, since this one is a subclass of it.
SENDER = urllib.request.build_opener(FollowNoRedirect)


def send(method, url, headers=None, body=None):
    """(status, body) of one request, within the bound; any status is an answer, a
    redirect's among them, since none is followed. A CannotSay when no answer came."""
    request = urllib.request.Request(url, data=body, method=method, headers=dict({"User-Agent": AGENT},
                                                                                 **(headers or {})))
    try:
        with SENDER.open(request, timeout=SECONDS) as answer:
            return answer.status, answer.read()
    except urllib.error.HTTPError as error:
        return error.code, error.read()
    except (urllib.error.URLError, OSError, http.client.HTTPException) as error:
        raise CannotSay(f"{method} {url} gave no answer in {SECONDS} seconds: {error}") from None


def json_object(body):
    """The JSON object an answer holds, or None when it holds none: not JSON, or JSON of
    another type."""
    try:
        said = json.loads(body)
    except ValueError:
        return None
    return said if isinstance(said, dict) else None


AUDIENCES = {"pypi":("pypi", "https://pypi.org/_/oidc/mint-token"),
             "npm": ("npm:registry.npmjs.org",
                     "https://registry.npmjs.org/-/npm/v1/oidc/token/exchange/package/" + NPM.replace("/", "%2f"))}


def prove(registry, environ=os.environ, request=send):
    """Exchanges the job's OIDC token at `registry` and returns what the registry said
    the token is good until, or "a token"; the token itself is never returned."""
    audience, url = AUDIENCES[registry]
    asked, bearer = environ.get("ACTIONS_ID_TOKEN_REQUEST_URL"), environ.get("ACTIONS_ID_TOKEN_REQUEST_TOKEN")
    if not asked or not bearer:
        raise ReleaseError("this job has no OIDC token to ask for: it needs `permissions: id-token: write`, which "
                           "the publish job alone holds")
    status, body = request("GET", f"{asked}&audience={urllib.parse.quote(audience)}",
                           {"Authorization": f"bearer {bearer}"})
    if status != 200:
        raise ReleaseError(f"GitHub gave no OIDC token for the audience {audience}: HTTP {status}")
    oidc = (json_object(body) or {}).get("value")
    if not isinstance(oidc, str) or not oidc:
        # The answer is not printed: it may hold the token under another name.
        raise CannotSay(f"GitHub's token service answered HTTP 200 with no OIDC token in `value` for the audience "
                        f"{audience}: re-run the job, and if it answers so again, its answer has changed shape")
    if registry == "pypi":
        status, body = request("POST", url, {"Content-Type": "application/json"},
                               json.dumps({"token": oidc}).encode())
    else:
        status, body = request("POST", url, {"Authorization": f"Bearer {oidc}"})
    granted = json_object(body) if status in (200, 201) else None
    if not granted or not granted.get("token"):
        # A refusal's answer is printed, and a 2xx's is not: it may hold a token.
        said = (body.decode("utf-8", "replace")[:300] if status not in (200, 201)
                else "an answer with no token in `token`")
        raise ReleaseError(f"{registry} refused this job's sign-in, HTTP {status}: {said}. Its trusted publisher must "
                           f"name this repository, the workflow release.yml and the environment release (work item "
                           f"482)")
    return granted.get("expires") or "a token"


PORTAL = "https://central.sonatype.com/api/v1/publisher"
STATES = ("PENDING", "VALIDATING", "VALIDATED", "PUBLISHING", "PUBLISHED", "FAILED")


def portal_headers(environ=os.environ):
    user, token = environ.get("MAVEN_CENTRAL_TOKEN_USERNAME"), environ.get("MAVEN_CENTRAL_TOKEN_PASSWORD")
    if not user or not token:
        raise ReleaseError("MAVEN_CENTRAL_TOKEN_USERNAME and MAVEN_CENTRAL_TOKEN_PASSWORD are not both set: they are "
                           "secrets of the environment release, which the publish job alone reads")
    return {"Authorization": "Bearer " + base64.b64encode(f"{user}:{token}".encode()).decode("ascii")}


def maven_bundle(made, bundle):
    """Writes Maven Central's bundle; its entries."""
    group, artifact = MAVEN
    under = f"{group.replace('.', '/')}/{artifact}/{made['version']}/"
    written = []
    with zipfile.ZipFile(bundle, "w", zipfile.ZIP_DEFLATED) as archive:
        for path in sorted(made["names"][MAVEN_KEY]):
            full = os.path.join(made["directory"], path)
            with open(full, "rb") as f:
                data = f.read()
            if digest(data) != made["names"][MAVEN_KEY][path]:
                raise ReleaseError(f"{full} is not the file the manifest names")
            if not os.path.isfile(full + ".asc"):
                raise ReleaseError(f"{full}.asc does not exist: every file of the bundle is signed beside it first, "
                                   f"with the environment's MAVEN_GPG_PRIVATE_KEY")
            name = under + os.path.basename(path)
            with open(full + ".asc", "rb") as f:
                archive.writestr(name + ".asc", f.read())
            archive.writestr(name, data)
            archive.writestr(name + ".md5", digest(data, "md5"))
            archive.writestr(name + ".sha1", digest(data, "sha1"))
            written += [name, name + ".asc", name + ".md5", name + ".sha1"]
    return written


def maven_upload(bundle, name, request=send, environ=os.environ):
    """Uploads the bundle as USER_MANAGED; the deployment's id."""
    boundary = "cavalry-" + hashlib.sha256(name.encode()).hexdigest()[:24]
    with open(bundle, "rb") as f:
        data = f.read()
    body = (f"--{boundary}\r\nContent-Disposition: form-data; name=\"bundle\"; filename=\"{os.path.basename(bundle)}\"\r\n"
            f"Content-Type: application/octet-stream\r\n\r\n").encode() + data + f"\r\n--{boundary}--\r\n".encode()
    status, answer = request("POST", f"{PORTAL}/upload?publishingType=USER_MANAGED&name={urllib.parse.quote(name)}",
                             dict(portal_headers(environ), **{"Content-Type": f"multipart/form-data; boundary={boundary}"}),
                             body)
    if status != 201:
        raise ReleaseError(f"the Portal refused the bundle, HTTP {status}: {answer.decode('utf-8', 'replace')[:300]}")
    deployment = answer.decode("utf-8", "replace").strip()
    # The id is one token, a UUID as the Portal gives it today: an empty or other answer
    # is no id, and the steps after it would only run out on its refusals.
    if not re.fullmatch(r"[0-9A-Za-z][0-9A-Za-z._-]{0,127}", deployment):
        raise ReleaseError(f"the Portal accepted the bundle, HTTP 201, and gave no deployment id: {answer[:200]!r}. "
                           f"Look for the deployment on the Portal's Deployments page, drop it, and run the job again")
    return deployment


def maven_state(deployment, request=send, environ=os.environ):
    """(state, errors) of a deployment; a CannotSay with the HTTP status and what the
    Portal said, when it gave no state."""
    status, answer = request("POST", f"{PORTAL}/status?id={urllib.parse.quote(deployment)}", portal_headers(environ))
    if status != 200:
        said = answer.decode("utf-8", "replace")[:300].strip()
        raise CannotSay(f"the Portal gave no state for {deployment}: HTTP {status}" + (f": {said}" if said else ""))
    said = json_object(answer)
    if said is None:
        raise CannotSay(f"the Portal answered the status of {deployment} with no JSON object: {answer[:200]!r}")
    if said.get("deploymentState") not in STATES:
        raise CannotSay(f"the Portal gave the state {said.get('deploymentState')!r}, which is none of {STATES}")
    return said["deploymentState"], said.get("errors")


def maven_wait(deployment, wanted, seconds, request=send, environ=os.environ, sleep=time.sleep, clock=time.monotonic):
    """Polls until the deployment reaches `wanted` or a later state, within `seconds`.
    At the bound it names the state, or, when the last answer gave none, why: the HTTP
    status that answer had, or that none came."""
    end = clock() + seconds
    seen = None
    while True:
        try:
            state, errors = maven_state(deployment, request, environ)
            unread = None
        except CannotSay as error:
            state, errors, unread = None, None, error
        seen = state or seen
        if state == "FAILED":
            raise ReleaseError(f"the Portal failed deployment {deployment}: {json.dumps(errors)}")
        if state is not None and STATES.index(state) >= STATES.index(wanted):
            return state
        if clock() >= end:
            if unread is not None:
                raise ReleaseError(
                    f"deployment {deployment}'s state is unknown after {seconds} seconds, not {wanted}"
                    + (f" (the last the Portal gave was {seen})" if seen else "")
                    + f", since the last request for it gave none: {unread}. A 401 or 403 says the environment's "
                      f"MAVEN_CENTRAL_TOKEN_USERNAME and MAVEN_CENTRAL_TOKEN_PASSWORD are not a Portal user token's "
                      f"(work item 482); a 5xx or no answer says the Portal is down, and the run can be re-run once "
                      f"it answers")
            raise ReleaseError(f"deployment {deployment} is {state} after {seconds} seconds, not {wanted}: the Portal "
                               f"page for it says why, and the run can be re-run once it is")
        sleep(10)


def maven_act(deployment, method, request=send, environ=os.environ):
    """Publishes (POST) or drops (DELETE) a deployment."""
    status, answer = request(method, f"{PORTAL}/deployment/{urllib.parse.quote(deployment)}", portal_headers(environ))
    if status != 204:
        raise ReleaseError(f"the Portal refused to {'publish' if method == 'POST' else 'drop'} {deployment}, "
                           f"HTTP {status}: {answer.decode('utf-8', 'replace')[:300]}")


def main(argv):
    try:
        if len(argv) == 2 and argv[0] == "tag":
            kind, version = tag(argv[1], head_on_master())
            print(f"{kind} {version}")
            return 0
        if len(argv) == 4 and argv[0] == "manifest":
            made = manifest(argv[1], argv[2])
            stored = dict(made, directory=os.path.relpath(made["directory"], os.path.dirname(os.path.abspath(argv[3]))))
            with open(argv[3], "w", encoding="utf-8") as f:
                json.dump(stored, f, indent=2, sort_keys=True)
            for name in names():
                for path, sha in sorted(made["names"][name].items()):
                    print(f"release: {name}: {path} SHA-256 {sha}")
            print(f"release: {GO_KEY}: commit {made['commit']}")
            return 0
        if len(argv) in (2, 3) and argv[0] == "read":
            made = load(argv[1])
            stops = 0
            for name in ([argv[2]] if len(argv) == 3 else names()):
                verdict, said = read(made, name)
                stops += verdict == "stop"
                print(f"release: {verdict} {name}: {said}")
            if stops:
                print(f"release: {stops} name(s) stop the release; nothing is published while one does; {HELP}",
                      file=sys.stderr)
            return 1 if stops else 0
        if len(argv) == 2 and argv[0] == "release-ready":
            made = load(argv[1])
            lacking = release_ready(made)
            if lacking:
                print(f"release: the Release v{made['version']} is not ready to publish: {lacking}", file=sys.stderr)
                return 1
            print(f"release: the Release v{made['version']} holds every asset with this release's bytes")
            return 0
        if len(argv) == 2 and argv[0] == "crates":
            made = load(argv[1])
            findings = crates(made)
            for finding in findings:
                print(f"release: {finding}", file=sys.stderr)
            if findings:
                print(f"release: a crate packed here is not the one the build job verified, so none is published; "
                      f"{HELP}", file=sys.stderr)
                return 1
            print(f"release: the nine crates packed here have the build job's SHA-256s")
            return 0
        if len(argv) == 2 and argv[0] == "nuget-signed":
            findings, summary = nuget_signed(argv[1])
            for finding in findings:
                print(f"release: {finding}", file=sys.stderr)
            if findings:
                print(f"release: the NuGet read compares nuget.org's package with this one by its entries, "
                      f"{SIGNATURE} aside, and a signed copy of this one does not compare so; {HELP}", file=sys.stderr)
                return 1
            print(f"release: {summary}")
            print(f"release: signing added {SIGNATURE} and changed no other entry, so the NuGet read says `skip` "
                  f"for this package once nuget.org has signed it")
            return 0
        if len(argv) == 2 and argv[0] == "prove" and argv[1] in AUDIENCES:
            print(f"release: {argv[1]} took this job's sign-in, and gave {prove(argv[1])}")
            return 0
        if len(argv) == 3 and argv[0] == "maven-bundle":
            made = load(argv[1])
            for name in maven_bundle(made, argv[2]):
                print(f"release: {argv[2]}: {name}")
            return 0
        if len(argv) == 2 and argv[0] == "maven-upload":
            print(maven_upload(argv[1], f"cavalry {os.path.basename(argv[1])}"))
            return 0
        if len(argv) == 4 and argv[0] == "maven-wait" and argv[2] in STATES:
            print(f"release: deployment {argv[1]} is {maven_wait(argv[1], argv[2], int(argv[3]))}")
            return 0
        if len(argv) == 2 and argv[0] in ("maven-publish", "maven-drop"):
            maven_act(argv[1], "POST" if argv[0] == "maven-publish" else "DELETE")
            print(f"release: deployment {argv[1]} {'published' if argv[0] == 'maven-publish' else 'dropped'}")
            return 0
    except CannotSay as error:
        print(f"release: cannot say: {error}; {HELP}", file=sys.stderr)
        return 1
    except ReleaseError as error:
        print(f"release: {error}; {HELP}", file=sys.stderr)
        return 1
    except (OSError, json.JSONDecodeError) as error:
        print(f"release: {error}: the manifest is written by `manifest`, and the directory holds the build and gather "
              f"jobs' files; {HELP}", file=sys.stderr)
        return 1
    print("usage: python3 scripts/release.py tag <tag> | manifest <directory> <version> <manifest.json> | "
          "read <manifest.json> [<name>] | release-ready <manifest.json> | crates <manifest.json> | "
          "nuget-signed <package.nupkg> | prove pypi|npm | "
          "maven-bundle <manifest.json> <bundle.zip> | maven-upload <bundle.zip> | maven-wait <id> <state> <seconds> | "
          "maven-publish <id> | maven-drop <id>", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
