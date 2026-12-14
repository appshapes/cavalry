#!/usr/bin/env python3
"""book-file: write the book of this tree's version as one file for its release
(ADR 0197).

    book-file.py [<out-dir>]   build the book and write <out-dir>/cavalry-book-<version>.tar.gz,
                               target/package by default

The version is the workspace's, from the root Cargo.toml, which every crate and client
is released at. The book is built with mdBook as `just docs` builds it, with two
settings of its own: its links out of docs/ name the release's tag, `v<version>`
(CAVALRY_BOOK_REF, scripts/book-links.py), and its site address is
`/cavalry/<version>/`, where Pages serves it, so that its 404 page finds its files.
The file unpacks to `cavalry-book-<version>/`, the book's own files, in the order of
their names and with no owner, so that two builds of one tree hold the same names.
It goes on the GitHub Release: the workflow `release` writes it in its gather job and
uploads it with the driver's release files (ADR 0198); for a release without one, a
person does, with `gh release upload` (docs/how-to/publish-the-book.md, step 1). `.github/workflows/pages.yml` puts every
release's book on the site.

Standard library only, like scripts/lint-docs.py (ADR 0003).
"""

from __future__ import annotations

import os
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
# The address of the site under its host, from `BOOK` in crates/cavalry-proto/src/lib.rs.
_PROTO = (ROOT / "crates" / "cavalry-proto" / "src" / "lib.rs").read_text(encoding="utf-8")
BOOK = re.search(r'^pub const BOOK: &str = "([^"]+)";', _PROTO, re.M).group(1)
SITE_PATH = "/" + BOOK.split("://", 1)[1].split("/", 1)[1]


def workspace_version(root: Path = ROOT) -> str:
    text = (root / "Cargo.toml").read_text(encoding="utf-8")
    m = re.search(r'^\[workspace\.package\][^\[]*?^version\s*=\s*"([^"]+)"', text, re.M | re.S)
    if not m:
        raise SystemExit("book-file: no version in Cargo.toml's [workspace.package]")
    return m.group(1)


def build(version: str, dest: Path, root: Path = ROOT) -> None:
    """mdBook's build of the tree at `root` into `dest`, for the release of `version`."""
    if shutil.which("mdbook") is None:
        raise SystemExit("book-file: mdbook is not installed. brew install mdbook, or "
                         "cargo install --locked mdbook@0.5.4")
    env = dict(os.environ)
    env["CAVALRY_BOOK_REF"] = f"v{version}"
    env["MDBOOK_OUTPUT__HTML__SITE_URL"] = f"{SITE_PATH}{version}/"
    p = subprocess.run(["mdbook", "build", "--dest-dir", str(dest), str(root)], cwd=root, env=env,
                       capture_output=True, text=True)
    out = p.stdout + p.stderr
    if p.returncode != 0 or re.search(r"(^ *|\[)(WARN|ERROR)(\]| )", out, re.M):
        raise SystemExit(f"book-file: mdbook did not build the book cleanly:\n{out}")
    if not (dest / "index.html").is_file():
        raise SystemExit(f"book-file: mdbook wrote no index.html in {dest}")


def pack(book: Path, version: str, out_dir: Path) -> Path:
    """The built book as `<out_dir>/cavalry-book-<version>.tar.gz`, under
    `cavalry-book-<version>/`."""
    top = f"cavalry-book-{version}"
    out_dir.mkdir(parents=True, exist_ok=True)
    path = out_dir / f"{top}.tar.gz"

    def plain(info: tarfile.TarInfo) -> tarfile.TarInfo:
        info.uid = info.gid = 0
        info.uname = info.gname = ""
        return info

    with tarfile.open(path, "w:gz") as tar:
        tar.add(book, arcname=top, recursive=False, filter=plain)
        for file in sorted(book.rglob("*")):
            tar.add(file, arcname=f"{top}/{file.relative_to(book).as_posix()}", recursive=False, filter=plain)
    return path


def main(argv: list[str]) -> int:
    if len(argv) > 2:
        sys.stderr.write("usage: book-file.py [<out-dir>]\n")
        return 2
    out_dir = Path(argv[1]) if len(argv) == 2 else ROOT / "target" / "package"
    version = workspace_version()
    with tempfile.TemporaryDirectory() as tmp:
        book = Path(tmp) / "book"
        build(version, book)
        path = pack(book, version, out_dir)
    print(f"book-file: wrote {path} ({path.stat().st_size} bytes), the book of {version} "
          f"for {BOOK}{version}/")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
