#!/usr/bin/env python3
"""Fail when a tracked file names a product that Cavalry is compared with or modelled on
(ADR 0203: what Cavalry publishes names none). Run by `just lint` as `lint-names`.

The names are held as SHA-256 digests of the lower-case word, with its length, because
this file is published too. A digest keeps the name out of the tree and out of a search;
it is no secret, since anybody can hash a word they already have.

How a file is read: its path and its text, in lower case, as runs of the letters a to z
and digits. A name of five letters or more is found anywhere inside a run, so that a name
joined to another word (`somename_t`, `libsomename`, `SomeNameStat`) is found too. A
shorter one is found only as a whole run, because four letters occur inside other words.
A company's name that is words of the language is found as those words in a row.
A file that is not UTF-8 text is read by its path alone.

    python3 scripts/lint-names.py              every tracked file but those in LEAVES and WAITS
    python3 scripts/lint-names.py <path>...    these files or directories, WAITS or not;
                                               LEAVES, and a record's title in
                                               docs/SUMMARY.md, are still passed over
    python3 scripts/lint-names.py --digest     the entry for the word on stdin, for NAMES,
                                               or for the words on it, for PHRASES

One thing may name another project: a licence's notice (ADR 0203). The whole of it is the
file NOTICE. The lines that a source file begins with, and the list of those files, are in
`scripts/notices.py`, in assignments whose names begin with SOURCE_NOTICE, and this check
reads them there. It passes over those
assignments, and over the lines of SOURCE_NOTICE where they are the first lines of a file
in SOURCE_NOTICE_FILES. A file on that list that does not begin with them is a finding.

A word of the language that is also a product's name cannot be here: it would refuse
honest sentences. The review of a change is what finds one of those.

Standard library only (ADR 0003).
"""

from __future__ import annotations

import ast
import hashlib
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# (length, SHA-256 of the lower-case name)
NAMES = (
    (4, "8aba625add8cc9d0ef6225c764192f8faacd063e86b450facc5e69a1b3a53a1f"),
    (5, "591c54b8181c049ff5c856b87acab878dd2ee79072717013ee3bde3cb447d2b1"),
    (5, "5bf26aa45ad088506eac99e07bdd48261099f5df1c2ab983428a4272bf204cb7"),
    (5, "cbbf241eebedba6fd5e657b3c560fc9dd63c0d3e0de6f816be60e86157ec872c"),
    (5, "cd85fced937e83962dcf5a3ebee2a8dfc7dfe7690a71ebffd0fe9979c2a714ad"),
    (6, "f988d8c7695566eefc7bb801434346990e76e52f4c26893b8402356fe542e580"),
    (7, "15fd40cd7433b2d7463bb1258a1ab55e74d34d34034a31dfee8b7fe389221ba1"),
    (7, "870fd00168f5528618a7fa4b5d407f6de4b126a728650ea0b3fc98cef03a717b"),
    (8, "57d2228804ff2b9057190eee4f309960fd762387758bc0f413c6b32c524e897d"),
    (9, "2a5901dc7d0436f7fa4fdd092d5fe0052d7434df0805cf3ad73c0888b09f2024"),
    (18, "95a7f5e5596e3a8dac79b314b20acdeae61f9fb7eddb67ccbf0f56cefe591f6c"),
)

# (how many words, SHA-256 of the lower-case words with one space between them)
PHRASES = (
    (3, "bcacdce90c98709569e7974408a3be7986f3b9050046b6a6d4f764c251bac4b7"),
    (3, "4e1e208c02fd44636bdea2e07f1c2f8d06da0ff38f5baafe9179cb95b826728e"),
)

# The digests of ordinary words that have one of the names inside them.
ORDINARY = {
    "394e9d3a9c4287d6e96f546f5908cfbc4161006a8447e68ae45f0a40794fa3e1",
    "53eecc993a8a8d8eb6508c9368273e9da3b65c520a7b4d7d6d85a304713afd62",
    "696233b916410bcd8309d8bb2f77e9ca483da90febdd3c71a6c90b88b93a6380",
    "83a168a5286ac58d0bec93e360bdc559aa6d1d8aaee6ca1da9431d49f52a8068",
    "c128b77fc1a54bed4fe85e5c6f0ebe792ca177855cd4f955314236ebde98c42b",
}

# Read for good by nobody here: a notice that a licence asks for stays as the licence
# wants it, whatever it names (ADR 0203).
LEAVES = ("NOTICE", "THIRD-PARTY-NOTICES.txt", "LICENSE")

# Not read yet. Each entry goes with the change that takes the names out of it, and the
# last of the first step goes before the tag v0.1.0 (work item 810). `docs/decisions/`
# and the records' titles in docs/SUMMARY.md are the second step (work item 811).
WAITS = (
    "docs/decisions/",
    # 810, part 2
    "README.md", "CHANGELOG.md", "changelog.d/", "docs/tutorials/", "docs/how-to/", "docs/README.md",
    "scripts/", ".github/", "crates/cavalry/Cargo.toml", "clients/python/README.md", "clients/node/README.md",
    "clients/go/README.md", "clients/jvm/README.md", "clients/dotnet/README.md",
    # 810, parts 2 and 4: they begin with a licence's notice, and each goes from here to
    # SOURCE_NOTICE_FILES in scripts/notices.py when part 2 brings that list
    "crates/cavalry-driver/src/sender.rs", "crates/cavalry-log/src/layout.rs",
    "crates/cavalry-proto/src/cluster.rs", "crates/cavalry-raft/src/consensus.rs",
    "crates/cavalry-shm/src/broadcast/cells.rs", "crates/cavalry-shm/src/broadcast/layout.rs",
    "crates/cavalry-shm/src/command_ring/cells.rs", "crates/cavalry-shm/src/command_ring/layout.rs",
    "crates/cavalry-shm/src/log/file.rs", "crates/cavalry-shm/src/log/layout.rs",
    "crates/cavalry-shm/src/spsc.rs",
    # 810, part 5
    "spec/",
)

RUN = re.compile(r"[a-z0-9]+")
WHOLE = 5  # a name shorter than this is found only as a whole run
RECORD_TITLE = re.compile(r"^- \[\d{4}\. .*\]\(decisions/\d{4}-[a-z0-9-]+\.md\)$")


def digest(word: str) -> str:
    return hashlib.sha256(word.encode()).hexdigest()


def finder(names: tuple[tuple[int, str], ...]):
    """A function from a lower-case run to the name inside it, or None. A run is looked at
    once however often it occurs."""
    long: dict[int, set[str]] = {}
    short: set[str] = set()
    for length, value in names:
        if length < WHOLE:
            short.add(value)
        else:
            long.setdefault(length, set()).add(value)
    seen: dict[str, str | None] = {}

    def look(run: str) -> str | None:
        if len(run) < WHOLE:
            return run if digest(run) in short else None
        if digest(run) in ORDINARY:
            return None
        for length, values in long.items():
            for at in range(len(run) - length + 1):
                part = run[at:at + length]
                if digest(part) in values:
                    return part
        return None

    def find(run: str) -> str | None:
        if run not in seen:
            seen[run] = look(run)
        return seen[run]

    return find


def phrases(runs: list[str]) -> set[str]:
    """The names of PHRASES that are in a line's runs."""
    found = set()
    for count, value in PHRASES:
        for at in range(len(runs) - count + 1):
            words = " ".join(runs[at:at + count])
            if digest(words) == value:
                found.add(words)
    return found


class Notice:
    """The licence's notice, as `scripts/notices.py` has it: the lines a source file begins
    with, the files that do, and the lines of the script itself that hold its text. All are
    empty for a script that has none."""

    PATH = "scripts/notices.py"

    def __init__(self, source: str):
        values, self.own = {}, set()
        for node in ast.parse(source).body:
            if isinstance(node, ast.Assign) and isinstance(node.targets[0], ast.Name):
                name = node.targets[0].id
                if name.startswith("SOURCE_NOTICE"):
                    self.own.update(range(node.lineno, node.end_lineno + 1))
                    if name in ("SOURCE_NOTICE", "SOURCE_NOTICE_FILES"):
                        values[name] = tuple(ast.literal_eval(node.value))
        self.lines = values.get("SOURCE_NOTICE", ())
        self.files = values.get("SOURCE_NOTICE_FILES", ())

    def begins(self, path: str, text: str) -> bool:
        return bool(self.lines) and path in self.files and tuple(text.splitlines()[:len(self.lines)]) == self.lines

    def passes(self, path: str, text: str) -> set[int]:
        """The numbers of the lines of a file that may name what the notice names."""
        if path == self.PATH:
            return self.own
        return set(range(1, len(self.lines) + 1)) if self.begins(path, text) else set()


def read(path: str, text: str | None, find, passed: set[int] = frozenset()) -> list[str]:
    """The findings on one file, each `path:line: ...`; line 0 is the path itself. The
    lines in `passed` are not read."""
    lines = [(0, path)] + list(enumerate((text or "").splitlines(), 1))
    out = []
    for number, line in lines:
        if number in passed:
            continue
        if path == "docs/SUMMARY.md" and "docs/decisions/" in WAITS and RECORD_TITLE.match(line):
            continue
        runs = RUN.findall(line.lower())
        names = {name for name in map(find, runs) if name} | phrases(runs)
        for name in sorted(names):
            where = f"{path}:{number}" if number else f"{path}: its file name"
            out.append(f"{where} names `{name}`")
    return out


def held(path: str, entries: tuple[str, ...]) -> bool:
    return any(path.startswith(e) if e.endswith("/") else path == e for e in entries)


def main(argv: list[str]) -> int:
    if argv == ["--digest"]:
        words = sys.stdin.read().lower().split()
        if not words or not all(map(RUN.fullmatch, words)):
            print("lint-names: --digest takes words of letters a to z and digits on stdin", file=sys.stderr)
            return 2
        print(f'    ({len(words) if words[1:] else len(words[0])}, "{digest(" ".join(words))}"),')
        return 0
    tracked = subprocess.run(["git", "ls-files", "-z", "--", *argv], cwd=ROOT, check=True,
                             capture_output=True).stdout.decode().split("\0")
    if argv and tracked == [""]:
        print(f"lint-names: git tracks nothing at {' '.join(argv)}: name a tracked file or directory", file=sys.stderr)
        return 2
    find, notice = finder(NAMES), Notice((ROOT / Notice.PATH).read_text(encoding="utf-8"))
    findings, count = [], 0
    for path in filter(None, tracked):
        if Path(path).name in LEAVES or (not argv and held(path, WAITS)) or not (ROOT / path).is_file():
            continue
        try:
            text = (ROOT / path).read_text(encoding="utf-8")
        except UnicodeDecodeError:
            text = None
        findings += read(path, text, find, notice.passes(path, text or ""))
        count += 1
    bare = [] if argv else [f for f in notice.files if not (ROOT / f).is_file()
                            or not notice.begins(f, (ROOT / f).read_text(encoding="utf-8"))]
    for path in bare:
        print(f"lint-names: {path} is in SOURCE_NOTICE_FILES of {Notice.PATH} and does not begin with the lines of "
              "SOURCE_NOTICE: put them at its top, or take the path off the list when the code the notice is for "
              "has gone (docs/decisions/0203-name-no-other-product-in-what-cavalry-publishes.md)")
    for finding in findings:
        print(f"lint-names: {finding}")
    if bare and not findings:
        return 1
    if findings:
        print(f"lint-names: {len(findings)} finding(s) in {count} files. What Cavalry publishes names no product that "
              "it is compared with or modelled on: say what Cavalry does, and why, without the name "
              "(docs/decisions/0203-name-no-other-product-in-what-cavalry-publishes.md, \"What a sentence becomes\")",
              file=sys.stderr)
        return 1
    waits = "" if argv or not WAITS else f", {len(WAITS)} paths wait"
    if not count:
        print("lint-names: read no file: a path given is one that this check always passes over", file=sys.stderr)
        return 2
    print(f"lint-names: {count} files name no such product{waits}, ok")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
