"""The book's address in the messages the generated clients write (ADR 0197).

A message names the section that explains it by its URL in the book of the version the
clients are released at, the workspace's: what `cavalry_proto::doc_url!` gives a
message of the Rust. A writer's template writes `@BOOK@` where the book's address and
version go, as `see @BOOK@reference/c-abi.html#constants`, and the writer replaces it
with `book_root()`, as it replaces its other `@...@` marks. `just docs` checks every
URL of the written clients against the built book (`scripts/lint-docs.py urls`), and
a new version makes `just lint` find the written clients stale until they are written
again.
"""

from __future__ import annotations

import os
import re

from generate_python_package import ROOT, workspace_version


def book_root() -> str:
    """The book of the workspace's version: `BOOK` of `cavalry-proto`, the version, `/`."""
    with open(os.path.join(ROOT, "crates", "cavalry-proto", "src", "lib.rs"), encoding="utf-8") as f:
        book = re.search(r'^pub const BOOK: &str = "([^"]+)";', f.read(), re.M)
    if book is None:
        raise SystemExit("generate: crates/cavalry-proto/src/lib.rs has no `pub const BOOK`")
    with open(os.path.join(ROOT, "Cargo.toml"), encoding="utf-8") as f:
        return f"{book.group(1)}{workspace_version(f.read())}/"


def with_book(text: str) -> str:
    """The text with every `@BOOK@` made the book's address at the workspace's version."""
    return text.replace("@BOOK@", book_root())
