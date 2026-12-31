#!/usr/bin/env python3
"""lint-docs: the documentation gate CLAUDE.md names for invariant 6 (ADR 0006).

Three modes:

  lint-docs.py          every check below but urls, including the change check over a
                        diff range
  lint-docs.py links    the pages, links, ADR and paths checks only; what `just docs`
                        runs
  lint-docs.py urls <book>
                        the urls check alone, against a book mdBook built in <book>;
                        what `just docs` runs after it builds the book (ADR 0197)

Checks:

  pages   every page under docs/ is listed in docs/SUMMARY.md, and every page SUMMARY.md
          lists exists, so the book has no orphan and no hole
  links   every relative link in docs/, README.md and crates/*/README.md resolves to a
          file or directory, and every anchor names a heading in its target
  paths   no string in the Rust of crates/*/src, generated files included, nor in an
          example of crates/*/examples, a client's code or its generator, names a page
          as a path, `docs/<kind>/<page>.md`: a message names its page by its URL in
          the book of its version, `cavalry_proto::doc_url!` in Rust (ADR 0197)
  urls    every `doc_url!` in the Rust of crates/*/src, and every URL of the book
          written out in docs/, a README, a client's code or an example, names a page
          of the built book and, after its `#`, the id mdBook gave one of that page's
          headings, not one that `canon` alone would match. A section joined to a
          page's constant, `{DOC}#<section>`, or to a page's `doc_url!` in a `concat!`,
          is read the same way; one chosen at run time, or joined to a constant that
          names a section already, is a finding. A URL is at most 122 bytes, the most
          the C ABI keeps whole at a message's end (spec/c-abi.md), and a URL written
          out names the workspace's version, the one `doc_url!` puts in a message of
          this tree. A decision's URLs are not read: an Accepted ADR is not edited.
          Then every link of the built book, each page read as a reader clicks it,
          names a file of the book and an id of that page (ADR 0197)
  adrs    every file in docs/decisions/ is NNNN-title.md with a matching "# NNNN." title
          and a Status of Accepted, Superseded by NNNN or Rejected; numbers are
          unique; and docs/SUMMARY.md lists each under its title, word for word. A file
          is never Proposed: a decision that waits is a work item on
          the Brigade Board (.claude/rules/docs.md, Decisions; ADR 0119)
  glossary
          the first dotted segment of every counter name in counters.toml, underscores
          read as spaces, is a term in docs/glossary.md or the first word of one
          (`counters.allocated` needs "counters file", `log_buffer.rejected_frame` needs
          "log buffer"), so every counter name has a row; and the `term` of every key in
          config.toml is a term in docs/glossary.md (.claude/rules/docs.md, Glossary;
          CLAUDE.md, invariant 6)
  change  over the range: a change to a public item (a line with `pub ` in a crate's
          src/), to spec/, counters.toml or config.toml needs a change under docs/ or to
          a README; a change to spec/ needs an ADR in the same change whose Status is
          Accepted and that was not there before the change; an ADR that was already
          Accepted may change only its Status line, its own file name, and in a path a
          record's file name before the change for the same record's after it (ADR
          0203). For the records of `REWORDED`, and as long as that list is there, the
          words may change once more, so that a record names no other product (ADR 0209):
          `reworded` says what of such a record is still held;
          and CHANGELOG.md gains no entry line, one that begins `- ` or two spaces,
          but a fold's, which moves it out of the entry files under changelog.d/ in
          the same change, and a correction's, which replaces a line where it
          stands: a change's entry is a file of its own (ADR 0075, ADR 0076; `grown`
          in scripts/changelog.py, which reads the change's two ends, from the
          commit where its head left the base's history)

The range: $LINT_DOCS_RANGE if set; in CI, origin/<base>...HEAD for a pull request,
which begins at the merge base of the two, so that what lands on the base while the
run waits is not read, backwards, as the pull request's own (work item 568);
<before>..<after> for a push (HEAD~1..HEAD when <before> is the null commit), and for
a run by hand, by a schedule or by a call, origin/<default>...HEAD at a branch that is
not the default one and HEAD~1..HEAD at the default branch or a tag; on a
laptop, HEAD against the working tree when anything is modified or untracked, else
HEAD~1..HEAD, which checks the commit just made.

Standard library only, like scripts/lint-workspace.py (ADR 0003).
"""

from __future__ import annotations

import functools
import hashlib
import html
import importlib.util
import json
import os
import re
import subprocess
import sys
import urllib.parse
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DOCS = ROOT / "docs"
SUMMARY = DOCS / "SUMMARY.md"
DECISIONS = DOCS / "decisions"
GLOSSARY = DOCS / "glossary.md"
COUNTERS = ROOT / "counters.toml"
CONFIG = ROOT / "config.toml"

STATUSES = re.compile(r"^- \*\*Status:\*\* (Accepted|Superseded by \d{4}|Rejected)\s*$")
# The one status a file carried until ADR 0119, named so that the finding can say what
# to do with it.
PROPOSED = re.compile(r"^- \*\*Status:\*\* Proposed\s*$")
ADR_NAME = re.compile(r"^(\d{4})-[a-z0-9-]+\.md$")
# What may be a record's file name inside a path. `followed` asks whether it is one. The
# group keeps each such name in what `split` returns, at an odd index.
RECORD_FILE = re.compile(r"(?<![\w-])(\d{4}-[a-z0-9-]+\.md)\b")
LINK = re.compile(r"\[[^\]]*\]\(([^)\s]+)(?:\s+\"[^\"]*\")?\)")
REF_DEF = re.compile(r"^\s*\[[^\]]+\]:\s*(\S+)", re.M)
PUB_LINE = re.compile(r"^[+-]\s*pub\s")
SCHEME = re.compile(r"^[a-z][a-z0-9+.-]*:")

# The records whose words may change once more, so that they name no other product (ADR
# 0203, "The two steps"; ADR 0209): those in which scripts/lint-names.py found a name at
# `UNWORDED`, the commit whose text each is read against. The gate reads the Accepted ones,
# with `reworded`, and scripts/reworded.py reads all of them. When the last is reworded, a
# change of its own takes all of this away, with `blocks`, `reworded`, their tests and
# scripts/reworded.py (work item 811): a change that rewords a record needs the list.
UNWORDED = "93666d0"
REWORDED = frozenset("""
    0001 0007 0008 0009 0010 0011 0012 0013 0014 0015 0016 0018 0019 0020 0021 0022 0023
    0024 0025 0027 0030 0031 0039 0040 0041 0042 0043 0044 0045 0046 0051 0052 0053 0054
    0057 0058 0059 0060 0061 0062 0063 0066 0067 0070 0072 0077 0078 0081 0082 0083 0085
    0086 0087 0088 0089 0092 0096 0097 0098 0099 0103 0104 0105 0106 0108 0109 0111 0114
    0115 0116 0117 0118 0121 0122 0123 0124 0128 0129 0130 0131 0134 0138 0139 0144 0145
    0146 0147 0151 0152 0153 0164 0167 0174 0179 0187 0189 0190 0194 0196
""".split())
# The passages of those records that name no product and give one away, such as the name of
# a function of its API: the record's number and the passage's `digest`.
ALSO_REWORDED = frozenset({
    ("0011", "6db0d89c0b35"),  # "Keep 64 bytes": two other products, called systems
    ("0018", "a0f9eddf2405"),  # Decision: "the design this copies"
    ("0018", "ee9fd8715a94"),  # Easier: a comparison with the design it copies
    ("0021", "4e2a9f05cf8c"),  # "A callback for events": the name of a class
    ("0023", "3ebb3d038e7f"),  # Context: the names of two parts, in a quotation
    ("0051", "073a3b7edcb5"),  # Revisit: the name of a function
    ("0164", "a442f2ddcd42"),  # Context: what a client of another product does, its functions named
    ("0164", "fa6f6125bc47"),  # Context: the same list, of a second client
    ("0164", "7f54f44232d4"),  # Context: the same list, of a third
})
STARTS = re.compile(r"[-*+] |\d+[.)] |\||#{1,6}(?: |$)|>|(?:=+|-+|(?:\* ?){3,}|(?:_ ?){3,})$")
MARK = re.compile(r"#{1,6}(?= |$)|[-*+](?= )|\d+[.)](?= )|\||>|```|~~~|[-=*_ ]+$|")
TAG = re.compile(r"<(?!https?:)[A-Za-z/!?][\w-]*|\{\{")
LABEL = re.compile(r"^- \*\*([^*]+):\*\*", re.M)
NUMBER = re.compile(r"(?<![A-Za-z\d])\d+(?:[.,]\d+)*")  # not the 64 of `i64`

# The book's address, `BOOK` in crates/cavalry-proto/src/lib.rs, which a test there holds
# equal to the address `doc_url!` writes (ADR 0197).
_PROTO = (ROOT / "crates" / "cavalry-proto" / "src" / "lib.rs").read_text(encoding="utf-8")
BOOK = re.search(r'^pub const BOOK: &str = "([^"]+)";', _PROTO, re.M).group(1)
DOC_PATH = re.compile(r"(?<![\w./])docs/(?:reference|how-to|tutorials|explanation)/[a-z0-9-]+\.md")
DOC_URL = re.compile(r'doc_url!\(\s*"([^"]*)"\s*(?:,\s*"([^"]*)"\s*)?,?\s*\)')
# A version begins with a digit: `<version>` in a page is a placeholder, not a URL.
BOOK_URL = re.compile(re.escape(BOOK) + r"(\d[^/\s\"'`]*)/([a-z0-9/-]+)\.html(?:#([A-Za-z0-9_-]+))?")
# A constant of the book, `const DOC: &str = doc_url!("<page>"[, "<section>"]);`, and
# a section a message joins to one, `{DOC}#<section>`, or to a page's `doc_url!` in a
# `concat!` (ADR 0197).
DOC_CONST = re.compile(r'const ([A-Z][A-Z0-9_]*): &str =\s*[\w:$]*doc_url!\(\s*"([^"]*)"\s*'
                       r'(?:,\s*"([^"]*)"\s*)?,?\s*\)')
JOINED = re.compile(r"\{([A-Z][A-Z0-9_]*)\}#([A-Za-z0-9_-]*)")
CONCAT_JOINED = re.compile(r'doc_url!\(\s*"([^"]*)"\s*,?\s*\)\s*,\s*"#([A-Za-z0-9_-]+)')
CLIENT_CODE = (".py", ".js", ".ts", ".cs", ".java", ".go")
CLIENT_SKIP = re.compile(r"(^|/)(build|bin|obj|node_modules|tests?|example|examples)/|[-_]test\.")

findings: list[str] = []


def find(msg: str) -> None:
    findings.append(msg)


def git(*args: str, check: bool = True) -> str:
    p = subprocess.run(["git", *args], cwd=ROOT, capture_output=True, text=True)
    if check and p.returncode != 0:
        sys.exit(f"lint-docs: git {' '.join(args)} failed: {p.stderr.strip()}")
    return p.stdout


def strip_code(text: str) -> str:
    """Drop fenced blocks and inline code: links and headings inside them are not links."""
    text = re.sub(r"^```.*?^```[ \t]*$", "", text, flags=re.S | re.M)
    text = re.sub(r"^~~~.*?^~~~[ \t]*$", "", text, flags=re.S | re.M)
    return re.sub(r"`[^`\n]*`", "", text)


def canon(s: str) -> str:
    """Anchor comparison that survives GitHub's and mdBook's slug differences."""
    return re.sub(r"[^a-z0-9]", "", s.lower())


def headings(path: Path, depth: int = 0) -> set[str]:
    """The headings of a page, and of every page it includes with mdBook's
    `{{#include <path>}}`, since a reference page is one include of its spec page and a
    link to a heading of the spec page lands on it in the book."""
    out: set[str] = set()
    for line in strip_code(path.read_text(encoding="utf-8")).splitlines():
        m = re.match(r"^#{1,6}\s+(.*?)\s*#*\s*$", line)
        if m:
            title = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", m.group(1))
            out.add(canon(title))
            continue
        include = re.match(r"^\s*\{\{#include\s+([^}:\s]+)[^}]*\}\}\s*$", line)
        if include and depth < 4:
            target = (path.parent / include.group(1)).resolve()
            if target.is_file():
                out |= headings(target, depth + 1)
    return out


def rel(path: Path) -> str:
    return path.relative_to(ROOT).as_posix()


# ---- pages ------------------------------------------------------------------------

def check_pages() -> int:
    if not SUMMARY.exists():
        find("pages: docs/SUMMARY.md is missing")
        return 0
    listed: set[Path] = set()
    for target in LINK.findall(strip_code(SUMMARY.read_text(encoding="utf-8"))):
        target = target.split("#", 1)[0]
        if not target or SCHEME.match(target):
            continue
        p = (SUMMARY.parent / target).resolve()
        listed.add(p)
        if not p.is_file():
            find(f"pages: docs/SUMMARY.md lists {target}, which does not exist")
    pages = sorted(p for p in DOCS.rglob("*.md") if p != SUMMARY)
    for p in pages:
        if p.resolve() not in listed:
            find(f"pages: {rel(p)} is not listed in docs/SUMMARY.md")
    return len(pages)


# ---- links ------------------------------------------------------------------------

def link_sources() -> list[Path]:
    srcs = sorted(DOCS.rglob("*.md")) + [ROOT / "README.md"]
    srcs += sorted((ROOT / "crates").glob("*/README.md"))
    return [p for p in srcs if p.is_file()]


def check_links() -> int:
    n = 0
    for src in link_sources():
        text = strip_code(src.read_text(encoding="utf-8"))
        targets = LINK.findall(text) + REF_DEF.findall(text)
        for target in targets:
            if SCHEME.match(target) or target.startswith("<"):
                continue
            n += 1
            path_part, _, anchor = target.partition("#")
            dest = src if not path_part else (src.parent / path_part).resolve()
            if not dest.exists():
                find(f"links: {rel(src)} links to {target}, which does not exist")
                continue
            if anchor:
                if dest.is_dir() or dest.suffix != ".md":
                    find(f"links: {rel(src)} links to {target}: an anchor on a non-page")
                elif canon(anchor) not in headings(dest):
                    find(f"links: {rel(src)} links to {target}: no heading matches #{anchor}")
    return n


# ---- paths and urls ---------------------------------------------------------------

def message_sources() -> list[Path]:
    """The Rust of every crate's src/, and each client's code and its generator, but
    their tests and examples: the code that writes a message a reader sees."""
    out = sorted((ROOT / "crates").glob("*/src/**/*.rs"))
    for p in sorted((ROOT / "clients").rglob("*")):
        if p.is_file() and p.suffix in CLIENT_CODE and not CLIENT_SKIP.search(rel(p)):
            out.append(p)
    return out


def code_lines(path: Path):
    """Each line of a file with its number, and with a comment cut off: a line that
    begins as a comment is left out, and a `//` or `#` after an even number of quote
    marks ends the line's code."""
    marks = ("//", "#") if path.suffix == ".py" else ("//",)
    for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        start = line.lstrip()
        if start.startswith(marks) or start.startswith(("*", "/*")):
            continue
        quotes = 0
        for i, ch in enumerate(line):
            if ch == '"' and (i == 0 or line[i - 1] != "\\"):
                quotes += 1
            elif quotes % 2 == 0 and any(line.startswith(m, i) for m in marks):
                line = line[:i]
                break
        yield number, line


def check_paths() -> int:
    n = 0
    # An example of crates/*/examples too, which a reader copies into a program of
    # their own: its messages write the URL out (ADR 0197).
    for src in message_sources() + sorted((ROOT / "crates").glob("*/examples/**/*.rs")):
        n += 1
        for number, line in code_lines(src):
            for m in DOC_PATH.finditer(line):
                page = m.group(0)[len("docs/"):-len(".md")]
                find(f"paths: {rel(src)}:{number} names {m.group(0)} as a path; name it by "
                     f"its URL, cavalry_proto::doc_url!(\"{page}\", \"<section>\") in Rust "
                     f"(ADR 0197)")
    return n


@functools.cache
def book_ids(book: Path, page: str) -> set[str] | None:
    """The ids of a page's headings, the sections a URL may name: mdBook's own ids, of its
    menus and buttons, are no section."""
    path = book / f"{page}.html"
    if not path.is_file():
        return None
    return set(re.findall(r'<h[1-6]\b[^>]*\bid="([^"]+)"', path.read_text(encoding="utf-8")))


def workspace_version() -> str:
    text = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
    m = re.search(r'^\[workspace\.package\][^\[]*?^version\s*=\s*"([^"]+)"', text, re.M | re.S)
    if not m:
        sys.exit("lint-docs: no version in Cargo.toml's [workspace.package]")
    return m.group(1)


# The C ABI writes a message longer than its buffer as its head, `...` and its tail from
# its last `; see `, when that tail is at most 128 bytes (spec/c-abi.md,
# `cavalry_errmsg`): a URL past 122 bytes would lose its section there.
URL_MOST = 128 - len("; see ")


def check_url(book: Path, where: str, page: str, section: str | None) -> None:
    url = f"{BOOK}{workspace_version()}/{page}.html" + (f"#{section}" if section else "")
    if len(url.encode()) > URL_MOST:
        find(f"urls: {where} names {url}, {len(url.encode())} bytes: the C ABI keeps a "
             f"message's section whole up to {URL_MOST} bytes of URL (spec/c-abi.md); name "
             f"a shorter section")
    ids = book_ids(book, page)
    if ids is None:
        find(f"urls: {where} names the page {page}, which the book has no {page}.html for")
    elif section is not None and section not in ids:
        near = sorted(i for i in ids if canon(i) == canon(section))
        hint = f"; mdBook wrote {near[0]}" if near else ""
        find(f"urls: {where} names {page}#{section}, which is no id of that page{hint}")


def check_urls(book: Path) -> int:
    if not (book / "index.html").is_file():
        sys.exit(f"lint-docs: urls: no book at {book}; build it with mdbook build first")
    version = workspace_version()
    n = 0
    for crate in sorted((ROOT / "crates").glob("*/src")):
        files = sorted(crate.glob("**/*.rs"))
        texts = {src: src.read_text(encoding="utf-8") for src in files}
        # A page's constant, `const DOC: &str = doc_url!("reference/c-abi");`, which a
        # message joins to its section, `see {DOC}#strings`: by the file's own, else by
        # the crate's when every one of that name names one page.
        pages: dict[str, dict[Path, str]] = {}
        sections: dict[Path, set[str]] = {}
        for src, text in texts.items():
            for m in DOC_CONST.finditer(text):
                if m.group(3) is None:
                    pages.setdefault(m.group(1), {})[src] = m.group(2)
                else:
                    sections.setdefault(src, set()).add(m.group(1))
        for src, text in texts.items():
            # The whole file, comments too, since rustfmt can break a call over lines.
            for m in DOC_URL.finditer(text):
                n += 1
                number = text.count("\n", 0, m.start()) + 1
                check_url(book, f"{rel(src)}:{number}", m.group(1), m.group(2))
            for m in CONCAT_JOINED.finditer(text):
                n += 1
                check_url(book, f"{rel(src)}:{text.count(chr(10), 0, m.start()) + 1}",
                          m.group(1), m.group(2))
            for m in JOINED.finditer(text):
                n += 1
                where = f"{rel(src)}:{text.count(chr(10), 0, m.start()) + 1}"
                named = pages.get(m.group(1), {})
                page = named.get(src) or (next(iter(named.values()))
                                          if len(set(named.values())) == 1 else None)
                if m.group(1) in sections.get(src, set()):
                    find(f"urls: {where} joins a section to {m.group(1)}, which names a "
                         f"section already; name one section with "
                         f"cavalry_proto::doc_url!(\"<page>\", \"<section>\")")
                elif page is None:
                    find(f"urls: {where} joins a section to {m.group(1)}, which names no one "
                         f"page of the book here; write its URL with "
                         f"cavalry_proto::doc_url!(\"<page>\", \"<section>\")")
                elif not m.group(2):
                    find(f"urls: {where} joins a section to {m.group(1)} at run time, which "
                         f"no check can read; name each section with "
                         f"cavalry_proto::doc_url!(\"{page}\", \"<section>\")")
                else:
                    check_url(book, where, page, m.group(2))
    # A URL written out: in a page, a README, a client's code or an example, which a
    # reader copies into a program of their own, where `doc_url!` would name that
    # program's version.
    # A decision is left out: it is not edited once Accepted, and its URLs name the
    # version it was written at.
    written = message_sources() + [p for p in link_sources() if DECISIONS not in p.parents]
    written += sorted((ROOT / "clients").glob("*/README.md"))
    written += sorted((ROOT / "crates").glob("*/examples/**/*.rs"))
    for src in written:
        for number, line in enumerate(src.read_text(encoding="utf-8").splitlines(), 1):
            for m in BOOK_URL.finditer(line):
                n += 1
                where = f"{rel(src)}:{number}"
                if m.group(1) != version:
                    find(f"urls: {where} names the book of {m.group(1)}; this tree is "
                         f"{version}, so write {BOOK}{version}/")
                check_url(book, where, m.group(2), m.group(3))
    return n


HREF = re.compile(r'\bhref="([^"]*)"')
ID = re.compile(r'\bid="([^"]+)"')


@functools.cache
def page_ids(page: Path) -> frozenset[str]:
    return frozenset(ID.findall(page.read_text(encoding="utf-8")))


def check_built_links(book: Path) -> int:
    """Every link of the built book, as a reader clicks it: a relative `href` names a
    file of the book, and its anchor an id of that page. The pages are checked in
    docs/ by `links`, but mdBook reads a link from the page it builds, so a link that
    resolves in a checkout can name no page in the book, as a spec page's did when a
    reference page included it (ADR 0197)."""
    root = book.resolve()
    n = 0
    for page in sorted(root.rglob("*.html")):
        for m in HREF.finditer(page.read_text(encoding="utf-8")):
            href = html.unescape(m.group(1))
            if not href or href.startswith("//") or re.match(r"[a-z][a-z0-9+.-]*:", href):
                continue
            n += 1
            path, _, anchor = href.partition("#")
            target = page
            if path.split("?")[0]:
                # A link from the site's root, as 404.html's, is read from the book's:
                # `just docs` builds the book at the root, and `just book-file` at its
                # version's address, which is that book's root on the site.
                start = root if path.startswith("/") else page.parent
                target = (start / urllib.parse.unquote(path.split("?")[0]).lstrip("/")).resolve()
                if target.is_dir():
                    target = target / "index.html"
            where = f"{page.relative_to(root)} links {href}"
            if root not in target.parents or not target.is_file():
                find(f"urls: the built book's {where}, which is no file of the book")
            elif anchor and target.suffix == ".html" and urllib.parse.unquote(anchor) not in page_ids(target):
                find(f"urls: the built book's {where}, whose page has no id {anchor}")
    return n


# ---- adrs -------------------------------------------------------------------------

def adr_status(text: str) -> str | None:
    for line in text.splitlines():
        m = STATUSES.match(line)
        if m:
            return m.group(1)
    return None


def check_adrs() -> int:
    seen: dict[str, Path] = {}
    files = sorted(p for p in DECISIONS.glob("*.md") if p.name != "0000-template.md")
    summary = SUMMARY.read_text(encoding="utf-8") if SUMMARY.exists() else ""
    for p in files:
        m = ADR_NAME.match(p.name)
        if not m:
            find(f"adrs: {rel(p)} is not named NNNN-short-title.md")
            continue
        num = m.group(1)
        if num in seen:
            find(f"adrs: {rel(p)} reuses number {num} of {rel(seen[num])}")
        seen[num] = p
        text = p.read_text(encoding="utf-8")
        first = text.splitlines()[0] if text else ""
        if not first.startswith(f"# {num}. "):
            find(f"adrs: {rel(p)} first line must start with '# {num}. '")
        elif f"(decisions/{p.name})" in summary and f"[{first[2:]}](decisions/{p.name})" not in summary:
            find(f"adrs: docs/SUMMARY.md lists {rel(p)} under another title than its own: write its line as "
                 f"- [{first[2:]}](decisions/{p.name})")
        if adr_status(text) is None:
            if any(PROPOSED.match(line) for line in text.splitlines()):
                find(f"adrs: {rel(p)} has the Status Proposed, which a file does not carry: "
                     "keep a decision that waits as a work item on the Brigade Board tagged "
                     "`decision` and `cavalry`, and land its ADR Accepted with the change it "
                     "explains (.claude/rules/docs.md, Decisions; ADR 0119)")
            else:
                find(f"adrs: {rel(p)} has no '- **Status:**' line with a valid status")
    return len(files)


# ---- glossary ---------------------------------------------------------------------

def glossary_terms() -> set[str]:
    """The first column of the glossary table, lowercased, each alternative of a
    "claim / commit" row on its own."""
    terms: set[str] = set()
    if not GLOSSARY.exists():
        return terms
    for line in GLOSSARY.read_text(encoding="utf-8").splitlines():
        m = re.match(r"^\|\s*([^|]+?)\s*\|", line)
        if not m:
            continue
        cell = m.group(1).strip().strip("`").lower()
        if cell in ("cavalry term", "---") or not cell:
            continue
        for term in re.split(r"\s*/\s*", cell):
            terms.add(term.strip())
    return terms


def check_glossary() -> tuple[int, int]:
    terms = glossary_terms()
    first_words = {t.split()[0] for t in terms if t}
    names: list[str] = []
    if COUNTERS.exists():
        # The names of [[counter]] tables only: a [[state_machine]] names a machine, not a
        # counter, and its transitions name counters that are checked here through theirs.
        text = COUNTERS.read_text(encoding="utf-8")
        for block in re.split(r"^\[\[", text, flags=re.M)[1:]:
            if block.startswith("counter]]"):
                names += re.findall(r'^name\s*=\s*"([^"]+)"', block, re.M)
    for name in names:
        segment = name.split(".", 1)[0].replace("_", " ")
        if segment not in terms and segment not in first_words:
            find(f"glossary: counter `{name}` begins with `{segment}`, which is not a term in "
                 "docs/glossary.md or the first word of one; add a row (.claude/rules/docs.md, "
                 "Glossary)")
    config_terms: list[str] = []
    if CONFIG.exists():
        text = CONFIG.read_text(encoding="utf-8")
        keys = re.findall(r'^name\s*=\s*"([^"]+)"', text, re.M)
        config_terms = re.findall(r'^term\s*=\s*"([^"]+)"', text, re.M)
        for key, term in zip(keys, config_terms):
            if term.lower() not in terms:
                find(f"glossary: config key `{key}` names the term `{term}`, which is not a row "
                     "in docs/glossary.md; add the row, or name the one that defines what the "
                     "key sets (.claude/rules/docs.md, Glossary)")
    return len(names), len(config_terms)


# ---- change -----------------------------------------------------------------------

def pick_range() -> tuple[str | None, str | None]:
    """Return (base, head); head None means the working tree."""
    env = os.environ.get("LINT_DOCS_RANGE")
    if env:
        return split_range(env)
    event = os.environ.get("GITHUB_EVENT_NAME")
    if event == "pull_request" or event == "pull_request_target":
        # From the merge base, not from the base's tip: the checkout's HEAD is the merge
        # made when the run began, and origin/<base> is fetched later (work item 568).
        # With no merge base, as in a checkout without origin/<base>, the base's name is
        # returned, and check_change says it is not a commit and to set LINT_DOCS_RANGE.
        base = f"origin/{os.environ['GITHUB_BASE_REF']}"
        return git("merge-base", base, "HEAD", check=False).strip() or base, "HEAD"
    if event == "push":
        before = None
        path = os.environ.get("GITHUB_EVENT_PATH")
        if path and Path(path).exists():
            before = json.loads(Path(path).read_text()).get("before")
        if not before or set(before) == {"0"}:
            return "HEAD~1", "HEAD"
        return before, "HEAD"
    if event:
        return other_event_range()
    dirty = git("status", "--porcelain", "--untracked-files=all").strip()
    if dirty:
        return "HEAD", None
    return "HEAD~1", "HEAD"


def other_event_range() -> tuple[str, str]:
    """The range of a run that is neither a pull request's nor a push's: one started by
    hand, by a schedule, or by a workflow that calls `ci.yml`, as `macos.yml` does.

    At a branch that is not the default one, it is the branch's own change, from where
    the branch left the default branch, as a pull request's run reads it. The last
    commit alone would read a branch's second edit of its own new ADR as a change to
    an accepted decision, and stop the job before its later steps (work item 479). At
    the default branch, at a tag, or at a branch that has nothing of its own, it is
    the last commit, as before."""
    ref = os.environ.get("GITHUB_REF", "")
    default = "master"
    path = os.environ.get("GITHUB_EVENT_PATH")
    if path and Path(path).exists():
        try:
            default = json.loads(Path(path).read_text()).get("repository", {}).get("default_branch") or default
        except (ValueError, AttributeError):
            pass
    if ref.startswith("refs/heads/") and ref != f"refs/heads/{default}":
        base = git("merge-base", f"origin/{default}", "HEAD", check=False).strip()
        if base and base != git("rev-parse", "HEAD").strip():
            return base, "HEAD"
    return "HEAD~1", "HEAD"


def split_range(spec: str) -> tuple[str, str]:
    if "..." in spec:
        a, b = spec.split("...", 1)
        return git("merge-base", a, b or "HEAD").strip(), b or "HEAD"
    if ".." in spec:
        a, b = spec.split("..", 1)
        return a, b or "HEAD"
    return spec, "HEAD"


def changed_files(base: str, head: str | None) -> list[str]:
    if head is None:
        files = set(git("diff", "--name-only", base).split())
        files |= set(git("ls-files", "--others", "--exclude-standard").split())
        return sorted(files)
    if base.startswith("origin/") or "..." not in base:
        pass
    return sorted(set(git("diff", "--name-only", base, head).split()))


def file_diff(base: str, head: str | None, path: str) -> str:
    if head is None:
        if git("ls-files", "--error-unmatch", path, check=False) == "" and not (ROOT / path).exists():
            return ""
        tracked = subprocess.run(["git", "ls-files", "--error-unmatch", path], cwd=ROOT,
                                 capture_output=True).returncode == 0
        if not tracked:
            p = ROOT / path
            return "".join("+" + line for line in p.read_text(encoding="utf-8", errors="replace").splitlines(True))
        return git("diff", base, "--", path)
    return git("diff", base, head, "--", path)


def content_at(rev: str | None, path: str) -> str | None:
    if rev is None:
        p = ROOT / path
        return p.read_text(encoding="utf-8") if p.exists() else None
    p = subprocess.run(["git", "show", f"{rev}:{path}"], cwd=ROOT, capture_output=True, text=True)
    return p.stdout if p.returncode == 0 else None


def record_names(rev: str | None) -> set[str]:
    """The file names of the decision records that `rev` holds; the working tree's for None."""
    if rev is None:
        return {p.name for p in (ROOT / "docs/decisions").glob("*.md") if ADR_NAME.match(p.name)}
    names = git("ls-tree", "--name-only", rev, "docs/decisions/", check=False).split()
    return {n for n in (Path(name).name for name in names) if ADR_NAME.match(n)}


def followed(text: str, records: set[str]) -> list[list]:
    """The lines of a record that may not change: all but its Status, each split at what may
    be a record's file name. The file name of a record in `records` is read as its number in
    a tuple, which no text equals, so that a path may follow a rename and nothing else may
    change: not a name that only looks like a record's, and not a record's file name for its
    number written alone in the text, or the reverse (ADR 0203)."""
    name = lambda i, part: (part[:4],) if i % 2 and part in records else part
    return [[name(i, part) for i, part in enumerate(RECORD_FILE.split(line))]
            for line in text.splitlines() if not STATUSES.match(line)]


def record_at(rev: str, path: str) -> str | None:
    """The decision record at `path` as `rev` holds it, under the name it has there: a
    record that is renamed keeps its number (ADR 0203)."""
    text = content_at(rev, path)
    if text is not None:
        return text
    number = Path(path).name[:4]
    for name in sorted(record_names(rev)):
        if name.startswith(number + "-"):
            return content_at(rev, "docs/decisions/" + name)
    return None


@functools.lru_cache(maxsize=None)
def script(name: str):
    """Another script of this directory as a module, loaded once: changelog.py, which holds
    the rule on what CHANGELOG.md may gain, and lint-names.py, which finds a product's name."""
    path = Path(__file__).resolve().parent / f"{name}.py"
    spec = importlib.util.spec_from_file_location(name.replace("-", "_"), path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def changelog():
    return script("changelog")


def blocks(text: str) -> list[str]:
    """A record's paragraphs, list items, table rows and headings, in order, each with its
    indent and with its line breaks read as spaces, so that a text may be wrapped again. A
    line inside a fence is a block as it stands, and so is a line of a quote, and a line
    of `-` or `=`, which makes a heading of the paragraph above it. A wrapped line that
    begins with a number and a full stop is no item, unless the number is 1 or the block
    above it is of a list that it can go on with: Markdown reads it so."""
    out, fence, open_block = [], False, False
    for line in text.splitlines():
        words = " ".join(line.split())
        indent = len(line) - len(line.lstrip())
        if line.lstrip().startswith(("```", "~~~")) or fence:
            out.append(line)
            fence, open_block = fence != line.lstrip().startswith(("```", "~~~")), False
        elif not words:
            open_block = False
        elif open_block and not (STARTS.match(words) and goes_on(kind(out[-1]), indent, words)):
            out[-1] += " " + words
        else:
            out.append(line[:indent] + words)
            open_block = not words.startswith(("#", ">"))
    return out


def goes_on(above: tuple[int, str], indent: int, words: str) -> bool:
    """Whether a line with a mark begins a block right under the open block `above`."""
    number = re.match(r"\d+(?=[.)] )", words)
    return (number is None or int(number[0]) == 1 or indent < above[0]
            or (indent == above[0] and above[1][:1].isdigit()))


def kind(block: str) -> tuple[int, str]:
    """A block's indent and its mark: the `##` of a heading, the `-` or the `2.` of a list
    item, the mark of a table row, a quote, a fence or a line of `-`, `=`, `*` or `_`, and
    none for a paragraph."""
    text = block.lstrip()
    return len(block) - len(text), MARK.match(text)[0]


def miscounted(some: list[str]) -> int:
    """How many numbered items the page shows under another number than the text has: a list
    counts on from its first item, whatever the numbers after it are."""
    count, wrong = {}, 0
    for block in some:
        indent, mark = kind(block)
        number = int(mark[:-1]) if mark[:1].isdigit() else None
        count = {i: n for i, n in count.items() if i < indent or (i == indent and number is not None)}
        if number is not None:
            count[indent] = count.get(indent, number - 1) + 1
            wrong += count[indent] != number
    return wrong


def parent(run: list[str], block: str | None) -> tuple[int, str] | None:
    """The kind of the block in `run` that `block`, which follows the run, stands under."""
    under = [kind(b) for b in run if block and kind(b)[0] < kind(block)[0]]
    return under[-1] if under else None


def in_order(few: list, many: list) -> bool:
    """`few` is `many` with some left out."""
    rest = iter(many)
    return all(one in rest for one in few)


def stretches(path: str, before: str, after: str, named) -> tuple[list[tuple], list[str]]:
    """The two texts of a record side by side: each run of blocks that named a product, with
    the blocks in its place now and the block that stands after it, None at the end; and the
    blocks that named none and do not stand where they stood."""
    old, new = blocks(before), blocks(after)
    pairs, lost, at, gap = [], [], 0, []
    for block in old:
        if named(block) or (Path(path).name[:4], digest(block)) in ALSO_REWORDED:
            gap.append(block)
        elif block in new[at:]:
            here = new.index(block, at)
            pairs.append((gap, new[at:here], block))
            at, gap = here + 1, []
        else:
            lost.append(block)
    return pairs + [(gap, new[at:], None)], lost


def by_number(text: str, records: set[str]) -> str:
    """A record's text with each file name of a record in `records` read as its number, so
    that a path may follow a rename."""
    return RECORD_FILE.sub(lambda m: f"{m[1][:4]}-*.md" if m[1] in records else m[1], text)


def reworded(path: str, before: str, after: str, records: set[str]) -> list[str]:
    """What the edit of a record of `REWORDED` broke, empty when it broke nothing. `before`
    is the record as `UNWORDED` has it, however often it was edited since, and `records`
    the file names of the records there were.

    A block that named no product stands as it stood and where it stood, a heading and a
    line of the list at the top among them. A block that named one may change its words or
    go; there are no more than there were, and none has a number that the blocks it stands
    for did not have. What is left is of the kinds there were, in their order, and has no
    HTML tag, comment or `{{` that was not there: a new heading, an item that becomes a
    paragraph or a `<!--` would change how the blocks after it read, and those stand. So
    would an item that goes when a block that stands is indented under it, or when the items
    after it in a numbered list would count on from another number. The list at the top
    keeps every label, the record cites the records it cited, and no name is left.

    It does not hold the meaning: in a block that named a product, a sentence can come to
    say something else and pass, and so can the one that says what a list under it is of. A
    second session reads each record against the one before it for that."""
    names = script("lint-names")
    find = names.finder(names.NAMES)
    named = lambda text: bool(names.read("", " ".join(text.split()), find))
    broke = []
    if before.split(". ", 1)[0] != after.split(". ", 1)[0]:
        broke.append("its number in the title changed")
    pairs, lost = stretches(path, before, after, named)
    for block in lost:
        broke.append(f"a passage that named no product changed, moved or went: {block.strip()[:60]!r} "
                     f"(digest {digest(block)})")
    if miscounted(blocks(after)) > miscounted(blocks(before)):
        broke.append("a numbered item is gone, so the page gives the ones after it other numbers: keep the item in "
                     "other words")
    for was, now, then in pairs:
        if parent(now, then) != parent(was, then):
            broke.append(f"the item is gone that this passage stands under: {then.strip()[:60]!r}")
        if len(now) > len(was):
            broke.append(f"it gained a passage: {now[len(was)].strip()[:60]!r}")
        elif not in_order([kind(b) for b in now], [kind(b) for b in was]):
            broke.append("a passage became one of another kind, a heading, a list item, a table row or a paragraph, "
                         f"or has another indent: {' / '.join(b.strip()[:40] for b in now)!r}")
        gained = set(NUMBER.findall(" ".join(now))) - set(NUMBER.findall(" ".join(was)))
        if gained:
            broke.append(f"a passage gained a number: {' '.join(sorted(gained))}")
        tags = set(TAG.findall(" ".join(now))) - set(TAG.findall(" ".join(was)))
        if tags:
            broke.append(f"a passage gained an HTML tag or comment: {' '.join(sorted(tags))}")
    labels = lambda text: LABEL.findall(text.split("\n## ", 1)[0])
    if labels(before) != labels(after):
        broke.append("a label of the list at its top changed")
    numbers = {name[:4] for name in records}
    cited = lambda text: numbers & set(re.findall(r"(?<!\d)\d{4}(?!\d)", text.split("\n", 1)[-1]))
    if cited(before) != cited(after):
        broke.append(f"the decision records it cites changed: {' '.join(sorted(cited(before) ^ cited(after)))}")
    if named(after):
        broke.append(f"it still names a product: run python3 scripts/lint-names.py {path}")
    return broke


def reworded_since(path: str, after: str, records: set[str]) -> list[str] | None:
    """`reworded` of a record against its text at `UNWORDED`; None when that cannot be read.
    `records` has the file names of the records there are beside `after`."""
    before, then = record_at(UNWORDED, path), record_names(UNWORDED)
    return None if before is None else reworded(path, by_number(before, then), by_number(after, records), then)


def digest(block: str) -> str:
    return hashlib.sha256(block.encode()).hexdigest()[:12]


def check_change() -> tuple[str, int]:
    base, head = pick_range()
    label = f"{base}..{head or 'working tree'}"
    if git("rev-parse", "--verify", "--quiet", base, check=False).strip() == "":
        find(f"change: base {base} is not a commit; set LINT_DOCS_RANGE")
        return label, 0
    files = changed_files(base, head)
    code_triggers: list[str] = []
    for f in files:
        if f.endswith(".rs") and f.startswith("crates/") and "/src/" in f:
            if any(PUB_LINE.match(line) for line in file_diff(base, head, f).splitlines()):
                code_triggers.append(f"{f} (public item)")
        elif f.startswith("spec/") or f in ("counters.toml", "config.toml"):
            code_triggers.append(f)
    docs_changed = [f for f in files if f.startswith("docs/") or Path(f).name == "README.md"]
    if code_triggers and not docs_changed:
        find("change: " + ", ".join(code_triggers) + " changed with no change under docs/ or "
             "to a README (CLAUDE.md, invariant 6: docs ship in the same commit)")
    if any(f.startswith("spec/") for f in files):
        accepted = [f for f in files if f.startswith("docs/decisions/") and f.endswith(".md")
                    and adr_status(content_at(head, f) or "") == "Accepted"
                    and ADR_NAME.match(Path(f).name) and adr_status(record_at(base, f) or "") is None]
        if not accepted:
            find("change: spec/ changed with no ADR in the same change whose Status is Accepted "
                 "(CLAUDE.md, Protocol: spec first, with an accepted ADR); a record that was there before the "
                 "change does not count")
    # ADR 0075, ADR 0076: a change's changelog entry is a file under changelog.d/, and
    # CHANGELOG.md grows by entry lines only as a fold moves them out of entry files.
    # scripts/changelog.py has the rule and scripts/changelog-test.py its tests.
    if "CHANGELOG.md" in files:
        try:
            appended = changelog().grown(ROOT, base, head)
        except changelog().Unreadable as e:
            appended = 0
            find(f"change: what CHANGELOG.md gained from {label} could not be read, so its gate has no "
                 f"answer: {e}; set LINT_DOCS_RANGE to a range this checkout holds, as in "
                 "LINT_DOCS_RANGE=origin/master...HEAD (changelog.d/README.md, \"When it does not work\")")
        if appended:
            find(f"change: CHANGELOG.md gained {appended} entry line(s) that are neither a fold's nor a "
                 "correction's; a change's entry is a file of its own, changelog.d/<work item>-<a few words>.md "
                 "(changelog.d/README.md, \"When it does not work\"; ADR 0075, ADR 0076)")
    for f in files:
        if not (f.startswith("docs/decisions/") and ADR_NAME.match(Path(f).name)):
            continue
        before = record_at(base, f)
        after = content_at(head, f)
        if before is None or after is None or adr_status(before) != "Accepted":
            continue
        if followed(before, record_names(base)) == followed(after, record_names(head)):
            continue
        if Path(f).name[:4] in REWORDED:
            broken = reworded_since(f, after, record_names(head))
            if broken is None:
                find(f"change: {f} as {UNWORDED} has it could not be read, so its edit has no answer: fetch the "
                     "whole history (git fetch --unshallow)")
                continue
            for broke in broken:
                find(f"change: {f} is an Accepted record, and against {UNWORDED} {broke}; a passage that named "
                     "another product may change its words or go, and the rest of the record stands (docs/decisions/"
                     "0209-reword-the-decision-records-before-the-first-tag.md)")
        else:
            find(f"change: {f} was Accepted at {base} and changed beyond its Status line and the "
                 "new file name of a record in a path; "
                 "accepted ADRs are immutable, write a new one (.claude/rules/docs.md)")
    return label, len(files)


# ---- main -------------------------------------------------------------------------

def main(argv: list[str]) -> int:
    mode = argv[1] if len(argv) > 1 else "all"
    if mode not in ("all", "links", "urls") or (mode == "urls") != (len(argv) == 3):
        sys.exit("usage: lint-docs.py [all|links|urls <book>]")
    if mode == "urls":
        urls = check_urls(Path(argv[2]))
        built = check_built_links(Path(argv[2]))
        summary = f"{urls} URLs of the book, {built} links in it"
        for f in findings:
            print(f"lint-docs: {f}")
        print(f"lint-docs: {summary}, " + (f"{len(findings)} finding(s)" if findings else "ok"))
        return 1 if findings else 0
    pages = check_pages()
    links = check_links()
    adrs = check_adrs()
    counters, keys = check_glossary()
    sources = check_paths()
    summary = (f"{pages} pages, {links} links, {adrs} ADRs, {counters} counters, "
               f"{keys} config keys, {sources} files of messages")
    if mode == "all":
        label, n = check_change()
        summary += f", {n} files changed in {label}"
    if findings:
        for f in findings:
            print(f"lint-docs: {f}")
        print(f"lint-docs: {summary}, {len(findings)} finding(s)")
        return 1
    print(f"lint-docs: {summary}, ok")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
