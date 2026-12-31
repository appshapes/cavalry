#!/usr/bin/env python3
"""Dry-run the publish of the nine crates to crates.io, in dependency order, and fail
when crates.io would refuse one (work item 488; ADR 0192). `scripts/package.sh` runs it,
so `just package` does, on Linux for every pull request and every commit on `master`.
Nothing is published and nothing needs an account: `cargo publish --dry-run` stops
before the upload, and no runner holds a token.

It does four things, in order, and reports every finding before it fails:

1. It checks each crate's manifest for what crates.io refuses and cargo does not
   check: a description and a licence, at most five keywords of crates.io's shape,
   categories from crates.io's list, `documentation` at the crate's docs.rs page, its
   README, the docs.rs targets, and an exact version, the workspace's, on each
   dependency between the family's crates. The nine are the publishable members,
   and no tenth is (`bench` is not).
2. It runs `cargo publish --workspace --dry-run`. Since cargo 1.90 that packages every
   publishable member, verifies each by building it against a local overlay of the
   members packaged before it, and stops at each upload, in dependency order. A crate
   is checked although its dependencies are not on crates.io at that version yet.
   The verify build starts from nothing in every run (work item 573): a target
   directory and a cargo home of its own, in a temporary directory removed at the end.
   Cargo takes a registry's crate of one version as never changing, and the overlay is
   a registry at the workspace's version, 0.1.0 until the release. So a target
   directory or a cargo home kept from an earlier run gives the verify build a
   sibling's source as it was then, unpacked under the cargo home's `registry/src`,
   and its build in the target directory: the dry run could fail on a change the
   sibling's source explains, or pass while a crate would not build against the
   sibling that would be published. The run's cargo home links the real one's
   `registry/index`, `registry/cache` and `git` and its configuration, so that
   crates.io's crates are not downloaded again, but not its `registry/src`. Building
   the dependencies again is what the certainty costs. It links no credentials,
   `credentials.toml` or `credentials`, on purpose: the dry run uploads nothing, and a
   gate that every pull request runs keeps no token in reach.
3. It checks that each packaged crate is under crates.io's limit of 10 MiB, and holds
   the licence, and the notice where the repository's `NOTICE` names the crate, as
   regular files with the bytes of the repository's. In the checkout they are links.
   It prints the order the nine would be uploaded in.
4. It builds each crate's documentation as docs.rs does, alone, with its own
   features, `--cfg docsrs` and warnings denied, for each of the docs.rs targets whose
   standard library is installed, and says which it left out.

Usage: python3 scripts/publish-dry-run.py

The working tree's changes are in the packages (`--allow-dirty`), so that a laptop
can run it before a commit. docs/how-to/check-that-the-crates-would-publish.md says
what each failure means. Standard library only (ADR 0003).
"""

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
HELP = "see docs/how-to/check-that-the-crates-would-publish.md"

# The family (ADR 0002), each held on crates.io by a 0.0.0 placeholder since 2026-10-10.
FAMILY = ("cavalry", "cavalry-proto", "cavalry-shm", "cavalry-driver", "cavalry-client", "cavalry-log",
          "cavalry-raft", "cavalry-control", "cavalry-ffi")

# The two platforms of 0.1.0 (ADR 0178), which docs.rs builds the documentation for.
DOCS_RS_TARGETS = ["x86_64-unknown-linux-gnu", "aarch64-apple-darwin"]

# crates.io refuses a keyword that is longer than 20 characters or is not ASCII letters,
# digits, `_`, `-` and `+` beginning with a letter or digit, and more than five of them.
KEYWORD = re.compile(r"^[A-Za-z0-9][A-Za-z0-9_+-]{0,19}$")
MOST_KEYWORDS = 5
MOST_CATEGORIES = 5

# crates.io's categories, as https://crates.io/category_slugs lists them. A slug that is
# not on the list is dropped from the crate's page with a warning: a category written
# wrong is a category lost. One not listed here is added once it is checked there.
CATEGORIES = frozenset((
    "algorithms", "api-bindings", "asynchronous", "authentication", "caching", "command-line-interface",
    "command-line-utilities", "compression", "concurrency", "config", "cryptography", "data-structures",
    "database", "database-implementations", "date-and-time", "development-tools", "development-tools::debugging",
    "development-tools::ffi", "development-tools::profiling", "development-tools::testing", "embedded",
    "encoding", "external-ffi-bindings", "filesystem", "memory-management", "network-programming",
    "no-std", "os", "os::linux-apis", "os::macos-apis", "os::unix-apis", "parser-implementations",
    "parsing", "simulation", "web-programming",
))

# crates.io's largest upload, 10 MiB, by its default `max_upload_size`.
MOST_BYTES = 10 * 1024 * 1024

# `cargo publish --workspace` came in cargo 1.90.
LEAST_CARGO = (1, 90)


def fail(lines):
    for line in lines:
        print(f"publish: {line}", file=sys.stderr)
    print(f"publish: {len(lines)} finding(s); {HELP}", file=sys.stderr)
    sys.exit(1)


def cargo_version(text):
    """(major, minor) of `cargo --version`'s output, or None."""
    m = re.match(r"cargo (\d+)\.(\d+)", text)
    return (int(m.group(1)), int(m.group(2))) if m else None


def publishable(package):
    """cargo metadata's `publish`: null is any registry, [] is none."""
    return package.get("publish") is None or bool(package.get("publish"))


def check_manifests(packages, version):
    """Every finding about the manifests, as sentences that say what to change."""
    findings = []
    by_name = {p["name"]: p for p in packages}
    for name in FAMILY:
        if name not in by_name:
            findings.append(f"{name} is not a member of the workspace; the family is the nine of ADR 0002")
    for p in packages:
        name = p["name"]
        if name not in FAMILY:
            if publishable(p):
                findings.append(f"{name} is publishable and is not one of the nine; set `publish = false` in its "
                                f"Cargo.toml, or add it to the family with an ADR (ADR 0192, Revisit)")
            continue
        where = f"crates/{name}/Cargo.toml"
        if p.get("publish") != ["crates-io"]:
            findings.append(f"{where}: `publish` is {p.get('publish')!r}; it is [\"crates-io\"] (ADR 0192)")
        if p.get("version") != version:
            findings.append(f"{where}: version {p.get('version')} is not the workspace's, {version} (ADR 0003)")
        if not (p.get("description") or "").strip():
            findings.append(f"{where}: no `description`, which crates.io refuses a crate without")
        if not p.get("license"):
            findings.append(f"{where}: no `license`, which crates.io refuses a crate without; take the "
                            f"workspace's with `license.workspace = true`")
        if not p.get("repository"):
            findings.append(f"{where}: no `repository`; take the workspace's with `repository.workspace = true`")
        if p.get("documentation") != f"https://docs.rs/{name}":
            findings.append(f"{where}: `documentation` is {p.get('documentation')!r}, not "
                            f"\"https://docs.rs/{name}\"")
        readme = p.get("readme")
        if not readme or not (Path(p["manifest_path"]).parent / readme).is_file():
            findings.append(f"{where}: `readme` is {readme!r}, and it names no file beside the manifest; "
                            f"every crate has a README.md (CLAUDE.md, Documentation)")
        keywords = p.get("keywords") or []
        if not keywords:
            findings.append(f"{where}: no `keywords`; give up to {MOST_KEYWORDS}, so the crate is found")
        if len(keywords) > MOST_KEYWORDS:
            findings.append(f"{where}: {len(keywords)} keywords, and crates.io refuses more than {MOST_KEYWORDS}")
        for k in keywords:
            if not KEYWORD.match(k):
                findings.append(f"{where}: keyword {k!r}, which crates.io refuses: at most 20 characters, ASCII "
                                f"letters, digits, `_`, `-` and `+`, beginning with a letter or digit")
        categories = p.get("categories") or []
        if not categories:
            findings.append(f"{where}: no `categories`; give one or more from https://crates.io/category_slugs")
        if len(categories) > MOST_CATEGORIES:
            findings.append(f"{where}: {len(categories)} categories, and crates.io takes at most "
                            f"{MOST_CATEGORIES}")
        for c in categories:
            if c not in CATEGORIES:
                findings.append(f"{where}: category {c!r} is not one of crates.io's; check "
                                f"https://crates.io/category_slugs, and add it to CATEGORIES in "
                                f"scripts/publish-dry-run.py once it is there")
        targets = (((p.get("metadata") or {}).get("docs") or {}).get("rs") or {}).get("targets")
        if targets != DOCS_RS_TARGETS:
            findings.append(f"{where}: [package.metadata.docs.rs] targets is {targets!r}, not {DOCS_RS_TARGETS!r}, "
                            f"the two platforms of 0.1.0")
        for d in p.get("dependencies") or []:
            if d["name"] not in FAMILY:
                continue
            if d.get("kind") == "dev":
                if d.get("req") not in ("*", None):
                    findings.append(f"{where}: the dev-dependency on {d['name']} has the version {d['req']}; a "
                                    f"dev-dependency between the family's crates is a path alone, which "
                                    f"packaging removes (ADR 0192)")
                continue
            if d.get("req") != f"={version}":
                findings.append(f"{where}: the dependency on {d['name']} requires {d.get('req')!r}, not "
                                f"\"={version}\"; take it with `{d['name']} = {{ workspace = true }}` "
                                f"(ADR 0192)")
    return findings


def upload_order(output):
    """The crates in the order `cargo publish --workspace --dry-run` stopped at their upload."""
    return [m.group(1) for m in re.finditer(r"^\s*Uploading (\S+) v", output, re.MULTILINE)]


def carried(root):
    """What each of the nine carries beside its source: {crate: {file: bytes}}. Every one
    carries `LICENSE`; a crate that `NOTICE` names carries `NOTICE` too. The names are
    read from the notice's own text, so a crate added there is asked for here."""
    licence, notice = (root / "LICENSE").read_bytes(), (root / "NOTICE").read_bytes()
    named = set(re.findall(r"\bcavalry(?:-[a-z]+)?\b", notice.decode("utf-8")))
    return {name: {"LICENSE": licence, **({"NOTICE": notice} if name in named else {})} for name in FAMILY}


def check_carried(crate, name, version, files):
    """Every finding about the files a packaged crate must carry."""
    findings = []
    with tarfile.open(crate, "r:gz") as archive:
        members = {member.name: member for member in archive.getmembers()}
        for file, wanted in sorted(files.items()):
            member = members.get(f"{name}-{version}/{file}")
            mend = f"`ln -s ../../{file} crates/{name}/{file}`, and commit it"
            if member is None:
                findings.append(f"{name}'s package holds no {file}, and a published crate cannot be mended: {mend}")
            elif not member.isfile():
                findings.append(f"{name}'s package holds {file} as something else than a regular file; cargo "
                                f"packages a link as the file it leads to, so look at crates/{name}/{file}")
            elif archive.extractfile(member).read() != wanted:
                findings.append(f"{name}'s package holds a {file} that is not the repository's; make it a link "
                                f"again: remove crates/{name}/{file}, then {mend}")
    return findings


def cargo_home():
    """The cargo home cargo would use here: CARGO_HOME, or ~/.cargo."""
    return Path(os.environ.get("CARGO_HOME") or Path.home() / ".cargo")


# What the run's own cargo home links from the real one. Nothing unpacked:
# `registry/src` is where cargo unpacks the overlay's crates and keeps them. And no
# credentials, `credentials.toml` or `credentials`, on purpose: the dry run uploads
# nothing, and a gate every pull request runs keeps no token in reach.
SHARED = ("registry/index", "registry/cache", "git", "config.toml", "config")


def fresh_home(real, home):
    """Make `home`, a cargo home for one dry run, whose downloads are `real`'s and whose
    unpacked sources start empty. A path `real` does not have is left out, and cargo
    makes it in `home` if it needs it."""
    for shared in SHARED:
        source = real / shared
        if source.exists():
            link = home / shared
            link.parent.mkdir(parents=True, exist_ok=True)
            link.symlink_to(source, target_is_directory=source.is_dir())
    return home


def installed_targets():
    """The targets whose standard library is installed: rustup's list, or the host alone."""
    if shutil.which("rustup"):
        listed = subprocess.run(["rustup", "target", "list", "--installed"], capture_output=True, text=True)
        if listed.returncode == 0 and listed.stdout.strip():
            return set(listed.stdout.split())
    host = subprocess.run(["rustc", "-vV"], capture_output=True, text=True).stdout
    m = re.search(r"^host: (\S+)", host, re.MULTILINE)
    return {m.group(1)} if m else set()


def main():
    if len(sys.argv) != 1:
        fail(["usage: python3 scripts/publish-dry-run.py"])
    os.chdir(ROOT)
    found = cargo_version(subprocess.run(["cargo", "--version"], capture_output=True, text=True).stdout)
    if found is None or found < LEAST_CARGO:
        fail([f"cargo {found} is older than {LEAST_CARGO[0]}.{LEAST_CARGO[1]}, the first with "
              f"`cargo publish --workspace`; the workspace's rust-version is lower, and only this dry run needs "
              f"it (ADR 0192): run it with a newer toolchain, as `rustup run stable`"])

    # 1. The manifests.
    metadata = json.loads(subprocess.run(["cargo", "metadata", "--format-version", "1", "--no-deps"],
                                         capture_output=True, text=True, check=True).stdout)
    version = next(p["version"] for p in metadata["packages"] if p["name"] == "cavalry")
    findings = check_manifests(metadata["packages"], version)
    if findings:
        fail(findings)
    print(f"publish: the nine crates' manifests give crates.io what it asks for, at version {version}, each "
          f"dependency between them at ={version}; nothing else is publishable")

    # 2. The dry run, in dependency order, from nothing (the header says why).
    with tempfile.TemporaryDirectory(prefix="cavalry-publish-dry-run-") as work:
        return dry_run(version, findings, fresh_home(cargo_home(), Path(work) / "cargo-home"),
                       Path(work) / "target")


def dry_run(version, findings, home, target_directory):
    # No colour, whatever CARGO_TERM_COLOR says (CI sets it to always): the order is read
    # from the status lines.
    dry = subprocess.run(["cargo", "publish", "--workspace", "--dry-run", "--allow-dirty", "--locked",
                          "--color", "never", "--target-dir", str(target_directory)],
                         capture_output=True, text=True, env={**os.environ, "CARGO_HOME": str(home)})
    output = dry.stdout + dry.stderr
    if dry.returncode != 0:
        sys.stderr.write(output)
        fail([f"`cargo publish --workspace --dry-run` exited {dry.returncode}: its own output above says which "
              f"crate it refused, and why"])
    order = upload_order(output)
    if sorted(order) != sorted(FAMILY):
        sys.stderr.write(output)
        fail([f"the dry run stopped at the upload of {order}, not of the nine, {sorted(FAMILY)}"])

    # 3. The packaged sizes, the licence and the notice in each, and the order.
    sizes, files = [], carried(ROOT)
    for name in order:
        # `--workspace` leaves each packaged crate under <target>/package/tmp-crate/ (cargo
        # 1.99); a single crate's is under <target>/package/. The target directory is the
        # run's own.
        tried = [target_directory / "package" / where / f"{name}-{version}.crate" for where in ("tmp-crate", ".")]
        crate = next((c for c in tried if c.is_file()), None)
        if crate is None:
            fail([f"the dry run left no {name}-{version}.crate in "
                  f"{' or '.join(str(c.parent) for c in tried)}, which the size check reads"])
        size = crate.stat().st_size
        if size > MOST_BYTES:
            findings.append(f"{crate} is {size} bytes, and crates.io refuses an upload over "
                            f"{MOST_BYTES}; leave out what the crate does not need with `exclude` or `include`")
        findings += check_carried(crate, name, version, files[name])
        sizes.append(size)
    if findings:
        fail(findings)
    print(f"publish: cargo packaged and verified the nine, each against the ones before it, and stopped at each "
          f"upload, in this order: {', '.join(order)}; the largest is {max(sizes)} bytes, under "
          f"{MOST_BYTES}; each holds LICENSE, and {', '.join(n for n in order if 'NOTICE' in files[n])} hold "
          f"NOTICE; the verify build started from nothing, with a target directory and a cargo home "
          f"of its own")

    # 4. The documentation, as docs.rs builds it.
    installed = installed_targets()
    built, left = [], []
    for target in DOCS_RS_TARGETS:
        if target not in installed:
            left.append(target)
            continue
        # One crate at a time, as docs.rs builds it: together, cargo would give each
        # dependency the features any of the nine asks for, and a crate could build here
        # on a feature only a sibling turns on.
        for name in FAMILY:
            doc = subprocess.run(["cargo", "doc", "--no-deps", "--locked", "--target", target, "-p", name],
                                 capture_output=True, text=True,
                                 env={**os.environ, "RUSTDOCFLAGS": "--cfg docsrs -D warnings"})
            if doc.returncode != 0:
                sys.stderr.write(doc.stdout + doc.stderr)
                fail([f"the documentation of {name} for {target}, built alone as docs.rs builds it, failed: its "
                      f"output above says where"])
        built.append(target)
    line = f"publish: the documentation of the nine builds as docs.rs builds it, for {', '.join(built) or 'no target'}"
    if left:
        line += (f"; not for {', '.join(left)}, whose standard library is not installed here "
                 f"(`rustup target add {' '.join(left)}`)")
    print(line)
    return 0


if __name__ == "__main__":
    sys.exit(main())
