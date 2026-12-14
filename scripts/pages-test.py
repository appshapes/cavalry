#!/usr/bin/env python3
"""Tests of scripts/pages.py, the site of every release's book (ADR 0197).
`just test-scripts` runs it. No test reads the network: `check`'s reads are replaced."""

from __future__ import annotations

import importlib.util
import io
import re
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("pages", HERE / "pages.py")
pages = importlib.util.module_from_spec(spec)
spec.loader.exec_module(pages)


def book_file(directory: Path, version: str, extra: dict[str, bytes] | None = None) -> Path:
    """A book file as `scripts/book-file.py` writes it, with an index and a 404 page."""
    path = directory / f"cavalry-book-{version}.tar.gz"
    top = f"cavalry-book-{version}"
    files = {f"{top}/index.html": f"<h1>{version}</h1>".encode(), f"{top}/404.html": b"<p>404</p>",
             f"{top}/reference/client-protocol.html": b'<h2 id="the-driver-directory">x</h2>'}
    files.update(extra or {})
    with tarfile.open(path, "w:gz") as tar:
        info = tarfile.TarInfo(top)
        info.type = tarfile.DIRTYPE
        tar.addfile(info)
        for name, data in files.items():
            info = tarfile.TarInfo(name)
            info.size = len(data)
            tar.addfile(info, io.BytesIO(data))
    return path


class Versions(unittest.TestCase):
    def test_numbers_order_as_numbers_and_a_release_above_its_pre_releases(self):
        versions = ["0.2.0", "0.10.0", "0.10.0-rc.1", "1.0.0", "0.9.9"]
        self.assertEqual(sorted(versions, key=pages.version_key, reverse=True),
                         ["1.0.0", "0.10.0", "0.10.0-rc.1", "0.9.9", "0.2.0"])


class Site(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.books = self.tmp / "books"
        self.books.mkdir()

    def test_each_book_is_under_its_version_and_the_root_sends_to_the_newest(self):
        book_file(self.books, "0.1.0")
        book_file(self.books, "0.2.0")
        versions = pages.site(self.books, self.tmp / "site", None)
        self.assertEqual(versions, ["0.2.0", "0.1.0"])
        site = self.tmp / "site"
        self.assertEqual((site / "0.1.0" / "index.html").read_text(), "<h1>0.1.0</h1>")
        self.assertTrue((site / "0.2.0" / "reference" / "client-protocol.html").is_file())
        root = (site / "index.html").read_text()
        self.assertIn('<meta http-equiv="refresh" content="0; url=0.2.0/">', root)
        self.assertLess(root.index('href="0.2.0/"'), root.index('href="0.1.0/"'))
        self.assertEqual((site / "404.html").read_text(), "<p>404</p>")
        self.assertTrue((site / ".nojekyll").is_file())

    def test_a_preview_is_under_preview_and_named_as_no_release(self):
        built = self.tmp / "built"
        built.mkdir()
        (built / "index.html").write_text("<h1>preview</h1>")
        versions = pages.site(self.books, self.tmp / "site", (built, "370-a-branch"))
        self.assertEqual(versions, [])
        root = (self.tmp / "site" / "index.html").read_text()
        self.assertIn("No release of Cavalry has a book here yet.", root)
        self.assertIn('<a href="preview/">A preview at 370-a-branch</a>, which is no release', root)
        self.assertNotIn("http-equiv", root)
        self.assertEqual((self.tmp / "site" / "preview" / "index.html").read_text(), "<h1>preview</h1>")

    def test_a_file_of_another_name_or_a_member_outside_its_directory_is_refused(self):
        (self.books / "cavalry-0.1.0-x86_64.tar.gz").write_bytes(b"")
        with self.assertRaisesRegex(pages.Fail, "is not cavalry-book-<version>.tar.gz"):
            pages.site(self.books, self.tmp / "site", None)
        (self.books / "cavalry-0.1.0-x86_64.tar.gz").unlink()
        book_file(self.books, "0.1.0", {"cavalry-book-0.1.0/../../escape.html": b"x"})
        with self.assertRaisesRegex(pages.Fail, "outside cavalry-book-0.1.0/"):
            pages.site(self.books, self.tmp / "site2", None)
        self.assertFalse((self.tmp / "escape.html").exists())

    def test_the_site_is_written_into_a_new_directory(self):
        (self.tmp / "site").mkdir()
        with self.assertRaisesRegex(pages.Fail, "exists"):
            pages.site(self.books, self.tmp / "site", None)


class Check(unittest.TestCase):
    def test_the_newest_versions_section_answers_after_the_site_did_not_at_first(self):
        reads = iter([None, "<p>old</p>", '<h2 id="the-driver-directory">'])
        root = '<meta http-equiv="refresh" content="0; url=0.2.0/">'
        with mock.patch.object(pages, "answer", side_effect=lambda url: root if url == pages.BOOK else next(reads)):
            self.assertEqual(pages.check(None, tries=3, wait=0),
                             f"{pages.BOOK}0.2.0/reference/client-protocol.html#the-driver-directory")

    def test_a_site_that_never_answers_fails_after_the_bounded_reads(self):
        with mock.patch.object(pages, "answer", return_value=None) as answer:
            with self.assertRaisesRegex(pages.Fail, "did not answer .* in 4 reads"):
                pages.check("0.1.0", tries=4, wait=0)
        self.assertEqual(answer.call_count, 4)

    def test_with_no_release_the_root_page_is_read(self):
        with mock.patch.object(pages, "answer", return_value="<h1>Cavalry</h1>"):
            self.assertEqual(pages.check(None, tries=1, wait=0), pages.BOOK)


WORKFLOW = HERE.parent / ".github" / "workflows" / "pages.yml"


def code_of(path: Path) -> str:
    """A workflow's lines that are not comments, read as text: the standard library
    reads no YAML."""
    return "\n".join(line for line in path.read_text(encoding="utf-8").splitlines()
                     if not line.lstrip().startswith("#")) + "\n"


def job(code: str, name: str) -> str:
    found = re.search(rf"^  {name}:\n(?:(?:    .*)?\n)*", code, re.M)
    if found is None:
        raise AssertionError(f"pages.yml has no job {name}")
    return found.group(0)


class Workflow(unittest.TestCase):
    code = code_of(WORKFLOW)

    def test_it_runs_after_release_and_by_hand_and_for_nothing_else(self):
        on = re.search(r"^on:\n((?:  .*\n)+)", self.code, re.M).group(1)
        self.assertEqual(re.findall(r"^  ([a-z_]+):", on, re.M), ["workflow_run", "workflow_dispatch"])
        self.assertIn("workflows: [release]", on)
        self.assertIn("types: [completed]", on)

    def test_the_site_is_made_for_a_release_that_succeeded_and_never_for_a_preflight(self):
        site = job(self.code, "site")
        for condition in ("github.event.workflow_run.conclusion == 'success'",
                          "startsWith(github.event.workflow_run.head_branch, 'v')",
                          "!contains(github.event.workflow_run.head_branch, '-preflight')",
                          "github.event_name == 'workflow_dispatch'"):
            self.assertIn(condition, site)

    def test_only_the_deploy_job_may_write_pages_and_it_deploys_through_the_environment(self):
        self.assertRegex(self.code, r"(?m)^permissions: \{\}$")
        deploy = job(self.code, "deploy")
        self.assertIn("pages: write", deploy)
        self.assertIn("id-token: write", deploy)
        self.assertIn("name: github-pages", deploy)
        for other in ("site", "check"):
            self.assertNotIn("pages: write", job(self.code, other))
            self.assertNotIn("id-token", job(self.code, other))

    def test_the_jobs_run_in_order_and_the_last_reads_the_site(self):
        self.assertIn("needs: site", job(self.code, "deploy"))
        self.assertIn("needs: deploy", job(self.code, "check"))
        self.assertIn("python3 scripts/pages.py check", job(self.code, "check"))

    def test_every_action_is_pinned_to_a_commit_and_names_its_version(self):
        uses = re.findall(r"uses: (.+)", self.code)
        self.assertTrue(uses)
        for use in uses:
            self.assertRegex(use, r"^\S+@[0-9a-f]{40} # v\d+\.\d+\.\d+$")

    def test_no_script_reads_an_input_but_through_its_environment(self):
        for script in re.findall(r"run: (?:\|\n(?:\s{10,}.*\n)+|.*)", self.code):
            self.assertNotIn("${{", script)


if __name__ == "__main__":
    unittest.main()
