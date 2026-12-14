#!/usr/bin/env python3
"""book-links: the mdBook preprocessor that points a page's links out of docs/ at GitHub
(ADR 0197).

A page of docs/ links a file outside it relatively, `../../README.md#without-rust` or
`../../spec/udp.md`, so that the link works in a checkout and on GitHub, and
`scripts/lint-docs.py` checks it there. In a book published at a URL, such a link
names a file the site does not hold. As mdBook builds the book, this preprocessor
rewrites each one to the file on GitHub, at the ref the book is of:

    https://github.com/appshapes/cavalry/blob/<ref>/<path>[#<anchor>]

`tree` in the place of `blob` for a directory. The ref is $CAVALRY_BOOK_REF, which
`just book-file` sets to the release's tag, `v<version>`; `master` when it is unset.
A link inside docs/, an absolute URL, and a link in code are left as they are. It
runs after mdBook's `links` preprocessor, so a page that a reference page includes
with `{{#include}}` is read with the page that includes it.

A reference page that is a spec page, `{{#include ../../spec/<page>.md}}` and nothing
else, holds links written from spec/, as `../docs/glossary.md`, which mdBook would
read from the reference page's directory. Its links are read from spec/: one into
docs/ is written from the reference page's directory, and one to a spec page that the
book holds as a reference page goes to that page.

    book-links.py supports <renderer>   mdBook's question before it; always yes
    book-links.py                       [context, book] on stdin, the book on stdout

Standard library only, like scripts/lint-docs.py (ADR 0003).
"""

from __future__ import annotations

import json
import os
import posixpath
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
REPOSITORY = "https://github.com/appshapes/cavalry"
SRC = "docs"

# A fenced block, or an inline code span: left as written.
CODE = re.compile(r"^(```|~~~)[^\n]*\n.*?^\1[ \t]*$|`[^`\n]*`", re.S | re.M)
INLINE = re.compile(r"(\]\()([^)\s]+)((?:\s+\"[^\"]*\")?\))")
REFERENCE = re.compile(r"^(\s*\[[^\]]+\]:\s*)(\S+)", re.M)
SCHEME = re.compile(r"^[a-z][a-z0-9+.-]*:")


def book_ref() -> str:
    return os.environ.get("CAVALRY_BOOK_REF") or "master"


INCLUDED = re.compile(r"\s*\{\{#include \.\./\.\./spec/([\w.-]+\.md)\}\}\s*")


def spec_page(chapter: str, root: str = ROOT) -> str | None:
    """The spec page a chapter is, when its source is that page's `{{#include}}` alone."""
    try:
        with open(os.path.join(root, SRC, chapter), encoding="utf-8") as f:
            m = INCLUDED.fullmatch(f.read())
    except OSError:
        return None
    return f"spec/{m.group(1)}" if m else None


def held(spec: str, root: str = ROOT) -> str | None:
    """The reference page under docs/ that is the spec page `spec`, if the book has one."""
    page = f"{SRC}/reference/{posixpath.basename(spec)}"
    return page if spec_page(page[len(SRC) + 1:], root) == spec else None


def outward(target: str, chapter: str, ref: str, root: str = ROOT) -> str:
    """The link `target` of the chapter at `chapter` (a path under docs/), as the book
    should hold it: a GitHub URL when it leaves docs/, else unchanged; read from spec/
    when the chapter is a spec page."""
    if not target or target.startswith(("#", "/", "<")) or SCHEME.match(target):
        return target
    path, hash_, anchor = target.partition("#")
    here = posixpath.dirname(posixpath.join(SRC, chapter))
    spec = spec_page(chapter, root)
    base = posixpath.dirname(spec) if spec else here
    resolved = posixpath.normpath(posixpath.join(base, path))
    if spec and resolved.startswith("spec/") and held(resolved, root):
        resolved = held(resolved, root)
    if resolved == SRC or resolved.startswith(SRC + "/"):
        return target if not spec else posixpath.relpath(resolved, here) + hash_ + anchor
    if resolved.startswith("../"):
        return target
    kind = "tree" if os.path.isdir(os.path.join(root, resolved)) else "blob"
    return f"{REPOSITORY}/{kind}/{ref}/{resolved}{hash_}{anchor}"


def rewrite(content: str, chapter: str, ref: str, root: str = ROOT) -> str:
    """The chapter's text with its links out of docs/ made GitHub's, its code untouched."""
    out, last = [], 0
    for code in CODE.finditer(content):
        out.append(prose(content[last:code.start()], chapter, ref, root))
        out.append(code.group(0))
        last = code.end()
    out.append(prose(content[last:], chapter, ref, root))
    return "".join(out)


def prose(text: str, chapter: str, ref: str, root: str) -> str:
    text = INLINE.sub(lambda m: m.group(1) + outward(m.group(2), chapter, ref, root) + m.group(3), text)
    return REFERENCE.sub(lambda m: m.group(1) + outward(m.group(2), chapter, ref, root), text)


def chapters(items):
    for item in items:
        chapter = item.get("Chapter") if isinstance(item, dict) else None
        if chapter is not None:
            yield chapter
            yield from chapters(chapter.get("sub_items", []))


def preprocess(book: dict, ref: str) -> dict:
    for chapter in chapters(book["items"]):
        path = chapter.get("source_path") or chapter.get("path")
        if path and chapter.get("content"):
            chapter["content"] = rewrite(chapter["content"], path, ref)
    return book


def main(argv: list[str]) -> int:
    if len(argv) >= 2 and argv[1] == "supports":
        return 0
    if len(argv) != 1:
        sys.stderr.write("usage: book-links.py [supports <renderer>]\n")
        return 2
    context, book = json.load(sys.stdin)
    json.dump(preprocess(book, book_ref()), sys.stdout)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
