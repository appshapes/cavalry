#!/usr/bin/env python3
"""pages: the site `.github/workflows/pages.yml` deploys to GitHub Pages, every release's
book under its version (ADR 0197).

    pages.py published <run-id>
        print `published=true` when that run of the workflow `release` published its
        Release, which its job `github` did if it succeeded, whatever its later jobs
        found (ADR 0198), and `published=false` otherwise: a line for $GITHUB_OUTPUT
    pages.py gather <books-dir>
        download the book file of every published release, `cavalry-book-<version>.tar.gz`,
        with `gh release download`; a release without one is named and passed over, and
        any other failure of a download stops the deploy
    pages.py site <books-dir> <site-dir> [--preview <built-book-dir> <ref>]
        unpack each book file into <site-dir>/<version>/, add a built book under
        <site-dir>/preview/, and write the root page, which lists the versions newest
        first and sends the reader to the newest, and the site's 404 page; in a
        workflow run, the root page carries the run's id, GITHUB_RUN_ID
    pages.py check [<version>]
        read one page and one section of the newest version's book at its URL, or of
        <version>'s, and fail when either does not answer; with no version and no book,
        the root page. With no version, in a workflow run, the newest is the one that
        the root page of the run's own deploy names, once Pages serves that page

The site's address is `BOOK` in crates/cavalry-proto/src/lib.rs, the address every
message names a section under. A run without a preview makes the site from the
published Releases alone, so two such runs with the same Releases deploy the same
books, and the second changes nothing but the run's id on the root page. A preview
stays until the next run without one.

Standard library only, like scripts/lint-docs.py (ADR 0003).
"""

from __future__ import annotations

import html
import http.client
import json
import os
import re
import shutil
import subprocess
import sys
import tarfile
import time
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
_PROTO = (ROOT / "crates" / "cavalry-proto" / "src" / "lib.rs").read_text(encoding="utf-8")
BOOK = re.search(r'^pub const BOOK: &str = "([^"]+)";', _PROTO, re.M).group(1)
FILE = re.compile(r"^cavalry-book-(\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?)\.tar\.gz$")
# The page and section `check` reads: the section every client's first refusal names.
CHECKED = ("reference/client-protocol.html", "the-driver-directory")
# How long `check` waits for a deploy to answer: Pages serves a deploy within a minute
# or two. Bounded, so that a site that never answers fails the run.
TRIES, WAIT_SECONDS = 20, 15
# How long one read waits for the site. `check` reads at most TRIES + 1 times, so it
# ends within (TRIES - 1) * WAIT_SECONDS + (TRIES + 1) * READ_SECONDS, 495 s, even when
# every read hangs: inside the `check` job's timeout-minutes in pages.yml, so that the
# job prints what to do next instead of being cancelled first.
READ_SECONDS = 10
# The root page names the newest version by sending the reader to it.
NEWEST = re.compile(r'<meta http-equiv="refresh" content="0; url=([^/"]+)/">')
ROOT_TITLE = "<h1>Cavalry</h1>"
# The root page's mark of the workflow run that made it. Every job of a run reads the
# run's id in GITHUB_RUN_ID, and a re-run of one job keeps it, so `check` knows the
# root page of its own run's deploy from an earlier deploy's that Pages still serves.
# An earlier root names an older version, or none, and the check would read that.
RUN_STAMP = '<meta name="cavalry-run" content="{}">'


class Fail(Exception):
    pass


def version_key(version: str):
    """A release orders above its own pre-releases, and numbers order as numbers."""
    core, _, pre = version.partition("-")
    return tuple(int(n) for n in core.split(".")), (1,) if not pre else (0, pre)


def books(books_dir: Path) -> dict[str, Path]:
    found = {}
    for path in sorted(books_dir.glob("*.tar.gz")):
        m = FILE.match(path.name)
        if not m:
            raise Fail(f"{path.name} is not cavalry-book-<version>.tar.gz")
        found[m.group(1)] = path
    return found


def unpack(path: Path, version: str, into: Path) -> None:
    """The book file's `cavalry-book-<version>/` as `into`, refusing any member outside it."""
    top = f"cavalry-book-{version}"
    with tarfile.open(path, "r:gz") as tar:
        members = tar.getmembers()
        for member in members:
            name = member.name.rstrip("/")
            if not (name == top or name.startswith(top + "/")) or ".." in name.split("/") \
                    or not (member.isfile() or member.isdir()):
                raise Fail(f"{path.name} holds {member.name!r}, outside {top}/ or not a file")
        if not any(m.name == f"{top}/index.html" for m in members):
            raise Fail(f"{path.name} holds no {top}/index.html")
        staging = into.parent / f".{into.name}.unpack"
        tar.extractall(staging, filter="data")
    shutil.move(str(staging / top), str(into))
    staging.rmdir()


def root_page(versions: list[str], preview: str | None, run: str | None = None) -> str:
    newest = versions[0] if versions else None
    items = "\n".join(f'    <li><a href="{v}/">Cavalry {v}</a>{" (the newest)" if v == newest else ""}</li>'
                      for v in versions)
    if preview:
        items += (f'\n    <li><a href="preview/">A preview at {html.escape(preview)}</a>, '
                  f"which is no release</li>")
    refresh = f'\n  <meta http-equiv="refresh" content="0; url={newest}/">' if newest else ""
    stamp = f"\n  {RUN_STAMP.format(run)}" if run else ""
    lead = (f'<p>The book of each release of Cavalry. The newest is <a href="{newest}/">{newest}</a>.</p>'
            if newest else "<p>No release of Cavalry has a book here yet.</p>")
    return f"""<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <title>Cavalry</title>{refresh}{stamp}
</head>
<body>
  {ROOT_TITLE}
  {lead}
  <ul>
{items}
  </ul>
  <p>Every error message and <code>cavalry doctor</code> finding names its section in the
  book of its own version. The source is <a href="https://github.com/appshapes/cavalry">on GitHub</a>.</p>
</body>
</html>
"""


def site(books_dir: Path, site_dir: Path, preview: tuple[Path, str] | None,
         run: str | None = None) -> list[str]:
    found = books(books_dir)
    if site_dir.exists():
        raise Fail(f"{site_dir} exists; the site is written into a new directory")
    site_dir.mkdir(parents=True)
    versions = sorted(found, key=version_key, reverse=True)
    for version in versions:
        unpack(found[version], version, site_dir / version)
    if preview:
        built, ref = preview
        if not (built / "index.html").is_file():
            raise Fail(f"{built} holds no built book")
        shutil.copytree(built, site_dir / "preview")
    (site_dir / "index.html").write_text(root_page(versions, preview[1] if preview else None, run),
                                         encoding="utf-8")
    newest = site_dir / versions[0] / "404.html" if versions else None
    if newest and newest.is_file():
        shutil.copyfile(newest, site_dir / "404.html")
    # No Jekyll: the files are served as they are.
    (site_dir / ".nojekyll").write_text("", encoding="utf-8")
    return versions


# What `gh release download` says of a release that holds no file of the pattern
# (cli/cli, pkg/cmd/release/download/download.go, at v2.96.0): one with other files,
# and one with none. Any other failure stops the deploy.
NO_BOOK = ("no assets match the file pattern", "no assets to download")


def gather(books_dir: Path) -> list[str]:
    listed = subprocess.run(["gh", "release", "list", "--limit", "1000", "--json", "tagName,isDraft"],
                            capture_output=True, text=True)
    if listed.returncode != 0:
        raise Fail(f"gh release list failed: {listed.stderr.strip()}; nothing was deployed: "
                   f"once GitHub answers, run `gh workflow run pages.yml`")
    books_dir.mkdir(parents=True, exist_ok=True)
    got = []
    for release in json.loads(listed.stdout):
        tag = release["tagName"]
        if release["isDraft"]:
            continue
        p = subprocess.run(["gh", "release", "download", tag, "--pattern", "cavalry-book-*.tar.gz",
                            "--dir", str(books_dir)], capture_output=True, text=True)
        if p.returncode != 0:
            if not any(m in p.stderr for m in NO_BOOK):
                raise Fail(f"gh release download {tag} failed: {p.stderr.strip()}; nothing was "
                           f"deployed, since a site made now would lose that version's book. "
                           f"Once GitHub answers, run `gh workflow run pages.yml`. If gh says "
                           f"the release has no file of the pattern in words other than "
                           f"NO_BOOK's in scripts/pages.py, add them there")
            print(f"pages: release {tag} has no book file, so the site has no book of it: "
                  f"{p.stderr.strip()}")
            continue
        got.append(tag)
    return got


# The job of the workflow `release` that publishes the GitHub Release, with its book
# file (ADR 0198). Its later job, `verify`, reads the registries after the release is
# out, and what it finds does not hold back the book. The jobs API names a job by its
# `name:`, or by its key when it has none, so that job keeps the name `github`: a run
# that lists no job of that name fails `published`, since the name has drifted. A job
# skipped because a job it needs failed is still listed, as skipped.
PUBLISHING_JOB = "github"


def published(run_id: str) -> bool:
    """Whether the run of `release` published its Release: its `github` job succeeded,
    in the run's latest attempt, whatever its other jobs did."""
    p = subprocess.run(["gh", "api", "--paginate", f"repos/{{owner}}/{{repo}}/actions/runs/{run_id}/jobs",
                        "--jq", ".jobs[] | [.name, .conclusion // \"\"] | @tsv"],
                       capture_output=True, text=True)
    if p.returncode != 0:
        raise Fail(f"could not read the jobs of run {run_id}: {p.stderr.strip()}; nothing was "
                   f"deployed: once GitHub answers, re-run this run's failed jobs, or start the "
                   f"deploy with `gh workflow run pages.yml`")
    jobs = dict(line.split("\t", 1) for line in p.stdout.splitlines() if "\t" in line)
    if PUBLISHING_JOB not in jobs:
        raise Fail(f"run {run_id} of `release` lists no job named {PUBLISHING_JOB}, which "
                   f"publishes the Release (ADR 0198); its jobs: "
                   f"{', '.join(sorted(jobs)) or 'none'}. Nothing was deployed. If that job "
                   f"was renamed, name it again in PUBLISHING_JOB in scripts/pages.py, then "
                   f"start the deploy with `gh workflow run pages.yml`")
    print(f"pages: run {run_id}'s job {PUBLISHING_JOB} concluded {jobs[PUBLISHING_JOB] or 'nothing'}",
          file=sys.stderr)
    return jobs[PUBLISHING_JOB] == "success"


def answer(url: str) -> str | None:
    """The page at `url`, or None when it did not answer, which `check` reads again.

    `urlopen` wraps a failure to send the request in URLError, but not one in reading
    the response: a connection reset before it, `http.client.RemoteDisconnected`, and
    one cut short in it, `http.client.IncompleteRead`. URLError, a timeout and a reset
    are OSErrors, and a malformed response is an HTTPException."""
    try:
        with urllib.request.urlopen(url, timeout=READ_SECONDS) as response:
            return response.read().decode("utf-8", "replace")
    except (OSError, http.client.HTTPException):
        return None


def check(version: str | None, run: str | None = None, tries: int = TRIES,
          wait: float = WAIT_SECONDS) -> str:
    """The URL that answered, after at most `tries` rounds of reads `wait` seconds apart,
    each read waiting at most READ_SECONDS.

    With no version, the root page names the newest, read in the same bounded rounds:
    with `run`, only the root page stamped with that run's id, which is this run's
    deploy, and with none, as on a person's machine, whichever root page Pages serves.
    A root page that names no version is the whole site, and is what answers."""
    page, section = CHECKED
    want = f'id="{section}"'
    root_reads = section_reads = 0
    for attempt in range(tries):
        if attempt:
            time.sleep(wait)
        if version is None:
            root_reads += 1
            root = answer(BOOK) or ""
            if ROOT_TITLE not in root or (run is not None and RUN_STAMP.format(run) not in root):
                continue
            newest = NEWEST.search(root)
            if newest is None:
                return BOOK
            version = newest.group(1)
        section_reads += 1
        url = f"{BOOK}{version}/{page}"
        if want in (answer(url) or ""):
            return f"{url}#{section}"
    if version is None:
        which = f"this run's root page, stamped {run}," if run else "its root page"
        raise Fail(f"{BOOK} did not answer with {which} in {root_reads} reads {wait:g} s apart: "
                   f"Pages may not be enabled for the repository, or the deploy did not take. "
                   f"Read the deploy job's log and the repository's Pages settings, then "
                   + ("re-run this job alone, which keeps the run's id" if run else "check again"))
    raise Fail(f"{BOOK}{version}/{page} did not answer with {want} in {section_reads} reads "
               f"{wait:g} s apart: the deploy did not take, or the book of {version} has no such "
               f"section. Read the deploy job's log, and the book file of {version}, then check again")


def run_id() -> str | None:
    """This workflow run's id, which `site` puts on the root page and `check` waits for,
    or None outside a workflow run."""
    run = os.environ.get("GITHUB_RUN_ID", "")
    if run and not re.fullmatch(r"[0-9]+", run):
        raise Fail(f"GITHUB_RUN_ID is {run!r}, which is no run's id: run pages.py in a workflow "
                   f"run, which sets it, or with it unset")
    return run or None


def main(argv: list[str]) -> int:
    try:
        if len(argv) == 3 and argv[1] == "gather":
            got = gather(Path(argv[2]))
            print(f"pages: book files of {len(got)} release(s) in {argv[2]}")
        elif argv[1:2] == ["site"] and len(argv) in (4, 7) and (len(argv) == 4 or argv[4] == "--preview"):
            preview = (Path(argv[5]), argv[6]) if len(argv) == 7 else None
            versions = site(Path(argv[2]), Path(argv[3]), preview, run_id())
            print(f"pages: the site in {argv[3]} holds the book of {', '.join(versions) or 'no release'}"
                  + (f" and a preview at {preview[1]}" if preview else ""))
        elif len(argv) == 3 and argv[1] == "published":
            # A line for $GITHUB_OUTPUT.
            print(f"published={'true' if published(argv[2]) else 'false'}")
        elif argv[1:2] == ["check"] and len(argv) in (2, 3):
            print(f"pages: {check(argv[2] if len(argv) == 3 else None, run_id())} answers")
        else:
            sys.stderr.write("usage: pages.py published <run-id> | gather <books-dir> | "
                             "site <books-dir> <site-dir> [--preview <built-book-dir> <ref>] | "
                             "check [<version>]\n")
            return 2
    except Fail as e:
        print(f"pages: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
