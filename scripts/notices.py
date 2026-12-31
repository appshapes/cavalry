#!/usr/bin/env python3
"""Write THIRD-PARTY-NOTICES.txt, the notices of the code that Cavalry's artefacts are
built from, or check that the committed file is what this script writes (ADR 0195).

    python3 scripts/notices.py           # write THIRD-PARTY-NOTICES.txt
    python3 scripts/notices.py --check   # exit 1 when it is out of step (just lint)

The file holds every crate in the normal dependency graph of the `cavalry-ffi` library
and of the `cavalry` binary on each shipped target, read from `cargo metadata --locked
--filter-platform <target>`: the crates each artefact links, and the procedural macros
that run while it is built. Dev- and build-dependencies are not in it. For each crate
it gives the name, the version, the licence expression, and the text of every licence,
notice or copyright file in the crate's published source. A crate whose source holds
none is given the standard text of its licence from STANDARD_TEXTS below, with its
authors, by name, as the copyright holders; a licence the table lacks stops the script,
which names the crate. Three entries are fixed here, not read from a crate. Two are so
that the check does not move with the toolchain or with Node's headers: Rust's standard
library, which every artefact links, and Node.js's N-API headers, whose `NAPI_MODULE`
macro puts Node's registration code in the Node client's addon. The third is the notice
in the repository's `NOTICE`, of the works whose algorithms parts of Cavalry's own
source follow, with the licence's text from `LICENSE`. `NOTICE` is that text's one home:
the crates it names carry it as a link, and `scripts/publish-dry-run.py` fails when a
packaged crate lacks it. SOURCE_NOTICE below is the short form that stands at the top of
each source file the notice names, and SOURCE_NOTICE_FILES the files that have it.

The Python, Node, .NET and Java packages carry the file, and so does the Go module's
release tag, as `clients/go/THIRD-PARTY-NOTICES.txt` beside the libraries; each
package's script fails when its package lacks it (ADR 0195, "The licence notices"). The
driver's release file carries it beside the binary, and `scripts/binaries.py` fails
when the file lacks it or holds another than this one (ADR 0196). The Python client
holds a copy, `clients/python/THIRD-PARTY-NOTICES.txt`, which `clients/generate.py
python` writes from this one.

`cargo metadata` fetches what a cold Cargo home lacks, so the check holds on a fresh
runner. Python 3.9 standard library only (ADR 0003).
"""

import json
import os
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUTPUT = os.path.join(ROOT, "THIRD-PARTY-NOTICES.txt")
NAME = "THIRD-PARTY-NOTICES.txt"

# The targets 0.1.0 ships (ADR 0195, "Platforms").
TARGETS = ("x86_64-unknown-linux-gnu", "aarch64-apple-darwin")

# The workspace's packages whose artefacts ship: the library every client loads or
# links, and the driver's binary.
ROOTS = ("cavalry-ffi", "cavalry")

# File names, upper-cased, that hold a licence, a notice or a copyright statement.
LICENCE_PREFIXES = ("LICENSE", "LICENCE", "COPYING", "NOTICE", "COPYRIGHT", "UNLICENSE")

MIT_PERMISSION = """Permission is hereby granted, free of charge, to any
person obtaining a copy of this software and associated
documentation files (the "Software"), to deal in the
Software without restriction, including without
limitation the rights to use, copy, modify, merge,
publish, distribute, sublicense, and/or sell copies of
the Software, and to permit persons to whom the Software
is furnished to do so, subject to the following
conditions:

The above copyright notice and this permission notice
shall be included in all copies or substantial portions
of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF
ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED
TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A
PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT
SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY
CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION
OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR
IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER
DEALINGS IN THE SOFTWARE.
"""

# The standard texts for a crate whose source holds no licence file: the licence's
# SPDX identifier, and its text with `{holders}` for the copyright line.
STANDARD_TEXTS = {
    "MIT": "MIT License\n\nCopyright (c) {holders}\n\n" + MIT_PERMISSION,
}

# The entries fixed here: name, what it is, licence expression, and the text.
FIXED = (
    (
        "Rust's standard library",
        "linked into every artefact by the Rust compiler",
        "MIT OR Apache-2.0, used here under MIT",
        "Copyrights in the Rust project are retained by their contributors.\n\n" + MIT_PERMISSION,
    ),
    (
        "Node.js's N-API headers",
        "compiled into the Node client's addon through the NAPI_MODULE macro",
        "MIT",
        "Copyright Node.js contributors. All rights reserved.\n\n" + MIT_PERMISSION,
    ),
)

# The lines at the top of a source file that `NOTICE` names, and the files that begin
# with them, by path from the repository's root. Plain literals: a lint reads them.
SOURCE_NOTICE = (
    "// Parts of this file follow algorithms in Aeron and Agrona, Copyright 2014-2025 Real",
    "// Logic Limited, licensed under the Apache License, Version 2.0. They were rewritten in",
    "// Rust and changed. The NOTICE file has the whole notice.",
)
SOURCE_NOTICE_FILES = (
    "crates/cavalry-driver/src/sender.rs",
    "crates/cavalry-log/src/layout.rs",
    "crates/cavalry-proto/src/cluster.rs",
    "crates/cavalry-raft/src/consensus.rs",
    "crates/cavalry-shm/src/broadcast/cells.rs",
    "crates/cavalry-shm/src/broadcast/layout.rs",
    "crates/cavalry-shm/src/command_ring/cells.rs",
    "crates/cavalry-shm/src/command_ring/layout.rs",
    "crates/cavalry-shm/src/log/file.rs",
    "crates/cavalry-shm/src/log/layout.rs",
    "crates/cavalry-shm/src/spsc.rs",
)

RULE = "-" * 80


class NoticesError(Exception):
    """What stops the script, said so that the reader knows what to do next."""


def source_entry():
    """The entry of the works that Cavalry's own source follows, in the shape of FIXED's:
    the text of `NOTICE`, then the licence it names, from `LICENSE`."""
    texts = []
    for name in ("NOTICE", "LICENSE"):
        try:
            with open(os.path.join(ROOT, name), encoding="utf-8") as handle:
                texts.append(handle.read().strip("\n"))
        except FileNotFoundError:
            raise NoticesError(f"{name} is not at the repository's root, and {NAME} holds its text; restore it "
                               f"with `git checkout -- {name}`") from None
    return ("Works whose algorithms parts of Cavalry's source follow",
            "in the source of the crates the notice names", "Apache-2.0", "\n\n".join(texts))


def metadata(target):
    """`cargo metadata` for one target, locked to Cargo.lock."""
    result = subprocess.run(
        ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", target],
        cwd=ROOT, capture_output=True, text=True)
    if result.returncode != 0:
        raise NoticesError(f"cargo metadata --locked --filter-platform {target} failed; fix what it "
                           f"reported, then run the script again:\n{result.stderr}")
    return json.loads(result.stdout)


def crates_of(meta):
    """The registry packages in the normal dependency graph of ROOTS, by package id."""
    packages = {package["id"]: package for package in meta["packages"]}
    nodes = {node["id"]: node for node in meta["resolve"]["nodes"]}
    roots = [ident for ident, package in packages.items()
             if package["name"] in ROOTS and package["source"] is None]
    if len(roots) != len(ROOTS):
        raise NoticesError(f"found {len(roots)} of the workspace's packages {', '.join(ROOTS)} in "
                           f"cargo metadata; scripts/notices.py names them in ROOTS")
    seen, stack = set(), list(roots)
    while stack:
        for dep in nodes[stack.pop()]["deps"]:
            normal = any(kind["kind"] is None for kind in dep["dep_kinds"])
            if normal and dep["pkg"] not in seen:
                seen.add(dep["pkg"])
                stack.append(dep["pkg"])
    return {ident: packages[ident] for ident in seen if packages[ident]["source"] is not None}


def licence_files(package):
    """The licence, notice and copyright files of a crate's source, by name, sorted, as
    (name, text) with line ends made `\\n`."""
    directory = os.path.dirname(package["manifest_path"])
    names = sorted(name for name in os.listdir(directory)
                   if name.upper().startswith(LICENCE_PREFIXES)
                   and os.path.isfile(os.path.join(directory, name)))
    files = []
    for name in names:
        try:
            with open(os.path.join(directory, name), encoding="utf-8") as handle:
                files.append((name, handle.read().replace("\r\n", "\n").rstrip() + "\n"))
        except UnicodeDecodeError:
            raise NoticesError(f"{package['name']} {package['version']}'s {name} is not UTF-8 text; teach "
                               f"licence_files in scripts/notices.py its encoding") from None
    return files


def standard_text(package):
    """The standard text for a crate whose source holds no licence file, as (licence,
    text)."""
    expression = package.get("license") or ""
    if re.search(r"\bAND\b", expression):
        raise NoticesError(f"{package['name']} {package['version']} holds no licence file, and its licence, "
                           f"{expression}, joins licences with AND, so every one of them applies; this script "
                           f"gives a standard text only for a choice among licences. Teach standard_text in "
                           f"scripts/notices.py to give each licence of the AND, each with its text in "
                           f"STANDARD_TEXTS")
    offered = {part.strip() for part in re.split(r"\s+OR\s+|[()]", expression)}
    for licence, text in STANDARD_TEXTS.items():
        if licence in offered:
            holders = ", ".join(re.sub(r"\s*<[^>]*>", "", author).strip()
                                for author in package.get("authors") or [])
            return licence, text.format(holders=holders or f"the authors of {package['name']}")
    raise NoticesError(f"{package['name']} {package['version']} holds no licence file, and its "
                       f"licence, {expression or 'none'}, has no standard text in "
                       f"scripts/notices.py: add the text of one licence it offers to STANDARD_TEXTS")


def render(metas):
    """The file's text, from each target's `cargo metadata`: {target: metadata}."""
    fixed = FIXED + (source_entry(),)
    crates = {}
    for target in TARGETS:
        for package in crates_of(metas[target]).values():
            key = (package["name"], package["version"])
            crates.setdefault(key, (package, []))[1].append(target)
    lines = [
        "Third-party notices for Cavalry",
        "",
        "Generated by scripts/notices.py from Cargo.lock (ADR 0195); do not edit by hand.",
        "",
        "Cavalry's own code is under the licence in LICENSE. Its native library",
        "(cavalry-ffi) and its driver's binary (cavalry), as built for",
        f"{' and '.join(TARGETS)}, and its Node client's addon",
        "include code from the works below, each under the licence its authors chose.",
        "The crates are every crate in the normal dependency graph of the library and the",
        "binary, procedural macros included.",
        "",
    ]
    for name, what, expression, _ in fixed:
        lines.append(f"- {name}: {expression}; {what}")
    for (name, version), (package, targets) in sorted(crates.items()):
        on = "both targets" if len(targets) == len(TARGETS) else " and ".join(targets)
        lines.append(f"- {name} {version}: {package['license']}; {on}")
    lines.append("")
    for name, _, expression, text in fixed:
        lines += [RULE, name, f"Licence: {expression}", "", text.rstrip(), ""]
    texts = {}
    for (name, version), (package, _) in sorted(crates.items()):
        lines += [RULE, f"{name} {version}", f"Licence: {package['license']}",
                  f"Source: https://crates.io/crates/{name}/{version}", ""]
        files = [(file_name, f"{name} {version}'s {file_name}", text) for file_name, text in licence_files(package)]
        if not files:
            licence, text = standard_text(package)
            files = [(f"{licence}, the licence's standard text: the crate's source holds no licence file",
                      f"{name} {version}'s standard {licence} text", text)]
        for heading, label, text in files:
            lines.append(f"[{heading}]")
            first = texts.get(text)
            if first is not None:
                lines += [f"The same text as {first}, above.", ""]
                continue
            texts[text] = label
            lines += [text.rstrip(), ""]
    return "\n".join(lines).rstrip() + "\n"


def summary_change(held, text):
    """The crates whose summary line differs between the committed file and what
    Cargo.lock gives, said as a clause; empty when only the texts differ."""
    def summary(file_text):
        return {line for line in file_text.split(RULE, 1)[0].splitlines() if line.startswith("- ")}
    gone, came = sorted(summary(held) - summary(text)), sorted(summary(text) - summary(held))
    if not gone and not came:
        return ""
    parts = ([f"it lists {line[2:]!r}, which Cargo.lock does not give" for line in gone]
             + [f"Cargo.lock gives {line[2:]!r}" for line in came])
    return ": " + "; ".join(parts)


def main(argv):
    check = argv == ["--check"]
    if argv and not check:
        print("usage: python3 scripts/notices.py [--check]", file=sys.stderr)
        return 2
    try:
        text = render({target: metadata(target) for target in TARGETS})
    except NoticesError as error:
        print(f"notices: {error}", file=sys.stderr)
        return 1
    entries = text.count(RULE)
    if check:
        try:
            with open(OUTPUT, encoding="utf-8") as handle:
                held = handle.read()
        except FileNotFoundError:
            held = None
        if held is None:
            print(f"notices: {NAME} does not exist; run `python3 scripts/notices.py`, then "
                  f"`python3 clients/generate.py python` for the Python client's copy, and commit both "
                  f"files (ADR 0195)", file=sys.stderr)
            return 1
        if held != text:
            moved = summary_change(held, text)
            print(f"notices: {NAME} is not what Cargo.lock gives{moved}; run `python3 scripts/notices.py`, "
                  f"then `python3 clients/generate.py python` for the Python client's copy, and commit both "
                  f"files (ADR 0195)", file=sys.stderr)
            return 1
        print(f"notices: {NAME} is what Cargo.lock gives, {entries} entries")
        return 0
    with open(OUTPUT, "w", encoding="utf-8") as handle:
        handle.write(text)
    print(f"notices: wrote {NAME}, {entries} entries, {len(text)} bytes")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
