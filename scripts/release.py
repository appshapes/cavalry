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
  github job's token (`GH_TOKEN`), which a draft needs, holds every asset of the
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
  upload of Maven Central's bundle.
- `maven-bundle <manifest.json> <bundle.zip>`: Maven Central's bundle of the four files,
  each with the `.asc` signature the workflow made beside it and the `.md5` and `.sha1`
  this writes, under `com/appshapes/cavalry/<version>/`.
- `maven-upload <bundle.zip>`, `maven-wait <id> <state> <seconds>`, `maven-publish
  <id>`, `maven-drop <id>`: the Portal's publisher API, signed in by the environment's
  `MAVEN_CENTRAL_TOKEN_USERNAME` and `MAVEN_CENTRAL_TOKEN_PASSWORD`. The upload is
  `USER_MANAGED`, so the Portal validates the bundle and publishes nothing until
  `maven-publish`. `maven-upload` prints the deployment's id, which the workflow keeps as
  an artefact of the run. `maven-wait` polls every 10 seconds until the state is
  reached, and fails at the bound or at `FAILED`, with the Portal's errors.
- `maven-earlier <record> <id>... [dropped <id>...]`: before a re-run uploads the bundle
  again, the deployments of the run's earlier attempts, less the ones after `dropped`,
  which an earlier attempt dropped. One `VALIDATED` or `FAILED` is dropped. One
  `PUBLISHING` or `PUBLISHED` stops the step: wait until repo1.maven.org serves the
  version, and run again; the read then says `skip`, and step 0 leaves Maven Central
  alone. Every deployment dropped, now or before, is appended to `<record>`, which the
  attempt keeps for the next.

How each place is read, with no sign-in (the reads need none):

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
- GitHub: the Release at the tag, by the API, each asset by its `digest` or its bytes;
  and the Go module's tag, by the Go proxy's `.info`, whose `Origin.Hash` is the tag's
  commit, and by `git ls-remote`.

Every read has a bound: 30 seconds for each request, and three tries, five seconds
apart, for an answer of 5xx or none. A registry that still does not answer cannot say,
and stops the release. Python 3.9 standard library only (ADR 0003).
"""

import base64
import hashlib
import io
import json
import os
import re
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


def head_on_master():
    """Whether this checkout's HEAD is an ancestor of origin/master, which the workflow
    fetches before it asks."""
    return subprocess.run(["git", "merge-base", "--is-ancestor", "HEAD", "origin/master"], cwd=ROOT,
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

def fetch(url, accept=None):
    """(status, body) of a GET, within the bound; 404 and 410 are answers. A CannotSay
    when no answer came, or only 5xx ones."""
    headers = {"User-Agent": AGENT}
    if accept:
        headers["Accept"] = accept
    token = os.environ.get("GH_TOKEN")
    if token and url.startswith("https://api.github.com/"):
        # A draft Release is seen only with a token of the repository: the github job's.
        headers["Authorization"] = f"Bearer {token}"
    last = None
    for attempt in range(TRIES):
        if attempt:
            time.sleep(PAUSE)
        try:
            with urllib.request.urlopen(urllib.request.Request(url, headers=headers), timeout=SECONDS) as answer:
                return answer.status, answer.read()
        except urllib.error.HTTPError as error:
            if error.code < 500:
                return error.code, error.read()
            last = f"HTTP {error.code}"
        except (urllib.error.URLError, OSError) as error:
            last = str(error)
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
        entry = json.loads(line)
        if entry.get("vers") == version:
            if entry.get("cksum") == want:
                return "skip", f"crates.io holds {version} with the same SHA-256"
            return "stop", f"crates.io holds {version} with SHA-256 {entry.get('cksum')}, and this release's is {want}"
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
    entry = json.loads(body).get("versions", {}).get(version)
    if entry is None:
        return "publish", f"npm holds no {version}"
    path = next(iter(files))
    with open(path_in(files, path), "rb") as f:
        ours = "sha512-" + base64.b64encode(hashlib.sha512(f.read()).digest()).decode("ascii")
    held = entry.get("dist", {}).get("integrity")
    if held == ours:
        return "skip", f"npm holds {version} with the same SHA-512"
    return "stop", f"npm holds {version} with integrity {held}, and this release's is {ours}"


def entries(data):
    """{name: bytes} of a NuGet package's entries, without the signature nuget.org adds."""
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        return {name: archive.read(name) for name in archive.namelist() if name != ".signature.p7s"}


def read_nuget(get, version, files):
    lower = NUGET.lower()
    url = f"https://api.nuget.org/v3-flatcontainer/{lower}/index.json"
    status, body = get(url)
    if not found(status, url) or version not in json.loads(body).get("versions", []):
        return "publish", f"nuget.org holds no {version}"
    url = f"https://api.nuget.org/v3-flatcontainer/{lower}/{version}/{lower}.{version}.nupkg"
    status, body = get(url)
    if not found(status, url):
        raise CannotSay(f"nuget.org lists {version} and serves no package at {url}")
    path = next(iter(files))
    with open(path_in(files, path), "rb") as f:
        ours = entries(f.read())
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


def read_github_release(get, version, files):
    url = f"https://api.github.com/repos/{REPOSITORY}/releases/tags/v{version}"
    status, body = get(url, "application/vnd.github+json")
    if not found(status, url):
        return "publish", f"the repository has no Release at v{version}"
    release = json.loads(body)
    ours = {os.path.basename(path): sha for path, sha in files.items()}
    held = {}
    for asset in release.get("assets", []):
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
    if release.get("draft"):
        return "publish", f"the Release v{version} is a draft, with {sorted(held)}; the release finishes it"
    missing = sorted(set(ours) - set(held))
    if missing:
        return "stop", f"the Release v{version} is published without {missing}"
    return "skip", f"the Release v{version} is published with the same assets"


def read_go(get, version, commit, remote_tag):
    """`remote_tag` is the commit origin's tag clients/go/v<version> names, or None."""
    url = f"https://proxy.golang.org/{GO_MODULE}/@v/v{version}.info"
    status, body = get(url)
    proxy = json.loads(body).get("Origin", {}).get("Hash") if found(status, url) else None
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
        status, body = get(f"https://api.github.com/repos/{REPOSITORY}/releases/tags/v{made['version']}",
                           "application/vnd.github+json")
        held = {asset["name"] for asset in json.loads(body).get("assets", [])}
        missing = sorted({os.path.basename(path) for path in made["names"][RELEASE_KEY]} - held)
        return f"the draft lacks {missing}" if missing else None
    return said


def remote_go_tag(version):
    """The commit origin's tag clients/go/v<version> names, or None."""
    run = subprocess.run(["git", "ls-remote", "origin", f"refs/tags/clients/go/v{version}"], cwd=ROOT,
                         capture_output=True, text=True, timeout=SECONDS)
    if run.returncode != 0:
        raise CannotSay(f"git ls-remote origin failed: {run.stderr.strip()}")
    line = run.stdout.strip()
    return line.split()[0] if line else None


def path_in(files, path):
    """The file on disk of a manifest's path; `files` carries the manifest's directory."""
    return os.path.join(files.directory, path) if hasattr(files, "directory") else path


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
    except (ValueError, KeyError, zipfile.BadZipFile) as error:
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


# Step 0's sign-ins, and Maven Central's Portal.

def send(method, url, headers=None, body=None):
    """(status, body) of one request, within the bound; any status is an answer. A
    CannotSay when no answer came."""
    request = urllib.request.Request(url, data=body, method=method, headers=dict({"User-Agent": AGENT},
                                                                                 **(headers or {})))
    try:
        with urllib.request.urlopen(request, timeout=SECONDS) as answer:
            return answer.status, answer.read()
    except urllib.error.HTTPError as error:
        return error.code, error.read()
    except (urllib.error.URLError, OSError) as error:
        raise CannotSay(f"{method} {url} gave no answer in {SECONDS} seconds: {error}") from None


AUDIENCES = {"pypi": ("pypi", "https://pypi.org/_/oidc/mint-token"),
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
    oidc = json.loads(body)["value"]
    if registry == "pypi":
        status, body = request("POST", url, {"Content-Type": "application/json"},
                               json.dumps({"token": oidc}).encode())
    else:
        status, body = request("POST", url, {"Authorization": f"Bearer {oidc}"})
    if status not in (200, 201) or not json.loads(body).get("token"):
        said = body.decode("utf-8", "replace")[:300]
        raise ReleaseError(f"{registry} refused this job's sign-in, HTTP {status}: {said}. Its trusted publisher must "
                           f"name this repository, the workflow release.yml and the environment release (work item "
                           f"482)")
    return json.loads(body).get("expires") or "a token"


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
    return answer.decode("utf-8").strip()


def maven_state(deployment, request=send, environ=os.environ):
    """(state, errors) of a deployment."""
    status, answer = request("POST", f"{PORTAL}/status?id={urllib.parse.quote(deployment)}", portal_headers(environ))
    if status != 200:
        raise CannotSay(f"the Portal gave no state for {deployment}: HTTP {status}")
    said = json.loads(answer)
    if said.get("deploymentState") not in STATES:
        raise CannotSay(f"the Portal gave the state {said.get('deploymentState')!r}, which is none of {STATES}")
    return said["deploymentState"], said.get("errors")


def maven_wait(deployment, wanted, seconds, request=send, environ=os.environ, sleep=time.sleep, clock=time.monotonic):
    """Polls until the deployment reaches `wanted` or a later state, within `seconds`."""
    end = clock() + seconds
    while True:
        try:
            state, errors = maven_state(deployment, request, environ)
        except CannotSay as error:
            state, errors = None, str(error)
        if state == "FAILED":
            raise ReleaseError(f"the Portal failed deployment {deployment}: {json.dumps(errors)}")
        if state is not None and state != "FAILED" and STATES.index(state) >= STATES.index(wanted):
            return state
        if clock() >= end:
            raise ReleaseError(f"deployment {deployment} is {state or 'unknown'} after {seconds} seconds, not "
                               f"{wanted}: the Portal page for it says why, and the run can be re-run once it is")
        sleep(10)


def maven_act(deployment, method, request=send, environ=os.environ):
    """Publishes (POST) or drops (DELETE) a deployment."""
    status, answer = request(method, f"{PORTAL}/deployment/{urllib.parse.quote(deployment)}", portal_headers(environ))
    if status != 204:
        raise ReleaseError(f"the Portal refused to {'publish' if method == 'POST' else 'drop'} {deployment}, "
                           f"HTTP {status}: {answer.decode('utf-8', 'replace')[:300]}")


def maven_earlier(deployments, dropped=(), request=send, environ=os.environ):
    """Before step 0 uploads a bundle again, the deployments of the run's earlier
    attempts, less those an attempt already dropped (`dropped`, which each attempt
    records, so no attempt asks the Portal about a deployment it no longer keeps): each
    VALIDATED or FAILED one is dropped; one PUBLISHING or PUBLISHED stops the step, since
    Maven Central then holds or will hold the version. Step 0 runs this only while the
    read of Maven Central says `publish`: once repo1.maven.org serves the release's
    files, the read says `skip` and step 0 leaves Maven Central alone. Their states."""
    seen = {}
    for deployment in deployments:
        if deployment in dropped:
            continue
        state, _ = maven_state(deployment, request, environ)
        seen[deployment] = state
        if state in ("PUBLISHING", "PUBLISHED"):
            raise ReleaseError(f"an earlier attempt's deployment {deployment} is {state}: Maven Central holds this "
                               f"version or soon will. Wait until repo1.maven.org serves it, then run the failed jobs "
                               f"again: the read will skip Maven Central")
        if state in ("VALIDATED", "FAILED"):
            maven_act(deployment, "DELETE", request, environ)
    return seen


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
        if len(argv) >= 2 and argv[0] == "maven-earlier":
            # maven-earlier <record> <id>...: ids that follow `dropped` were dropped before.
            ids = argv[2:]
            earlier, dropped = (ids[:ids.index("dropped")], ids[ids.index("dropped") + 1:]) if "dropped" in ids \
                else (ids, [])
            with open(argv[1], "a", encoding="utf-8") as record:
                for deployment in dropped:
                    record.write(deployment + "\n")
                for deployment, state in maven_earlier(earlier, set(dropped)).items():
                    if state in ("VALIDATED", "FAILED"):
                        record.write(deployment + "\n")
                    print(f"release: an earlier attempt's deployment {deployment} was {state}"
                          + ("; dropped" if state in ("VALIDATED", "FAILED") else ""))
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
          "read <manifest.json> [<name>] | release-ready <manifest.json> | crates <manifest.json> | prove pypi|npm | "
          "maven-bundle <manifest.json> <bundle.zip> | maven-upload <bundle.zip> | maven-wait <id> <state> <seconds> | "
          "maven-earlier <record> <id>... [dropped <id>...] | maven-publish <id> | maven-drop <id>", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
