#!/usr/bin/env python3
"""Tests of lint-docs' two checks of the book's URLs (ADR 0197): `paths`, that no
message names a page as a path, and `urls`, that every `doc_url!` and every URL of the
book written out names a page of the built book and an id mdBook wrote in it. Run by
`just test-scripts`."""

from __future__ import annotations

import importlib.util
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("lint_docs", HERE / "lint-docs.py")
lint_docs = importlib.util.module_from_spec(spec)
spec.loader.exec_module(lint_docs)


def write(path: Path, text: str) -> Path:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")
    return path


class Lines(unittest.TestCase):
    def test_a_comment_is_cut_off_and_a_url_in_a_string_is_not_one(self):
        with tempfile.TemporaryDirectory() as tmp:
            rust = write(Path(tmp) / "a.rs", "\n".join([
                "/// see docs/reference/udp.md",
                'let a = "see https://example.com/x"; // docs/reference/udp.md',
                '    "and docs/reference/frame.md#x"',
            ]))
            self.assertEqual(list(lint_docs.code_lines(rust)), [
                (2, 'let a = "see https://example.com/x"; '),
                (3, '    "and docs/reference/frame.md#x"'),
            ])
            python = write(Path(tmp) / "a.py", '# docs/reference/udp.md\nx = "a#b"  # docs/x\n')
            self.assertEqual(list(lint_docs.code_lines(python)), [(2, 'x = "a#b"  ')])


class Paths(unittest.TestCase):
    def test_a_path_in_a_message_is_a_finding_and_a_relative_file_path_is_not(self):
        with tempfile.TemporaryDirectory() as tmp:
            rust = write(Path(tmp) / "crates" / "c" / "src" / "lib.rs", "\n".join([
                'const A: &str = "see docs/reference/udp.md#the-sender";',
                'const B: &str = include_str!("../../docs/reference/udp.md");',
                'const C: &str = cavalry_proto::doc_url!("reference/udp", "the-sender");',
            ]))
            with mock.patch.object(lint_docs, "ROOT", Path(tmp)), \
                    mock.patch.object(lint_docs, "message_sources", return_value=[rust]), \
                    mock.patch.object(lint_docs, "findings", []) as found:
                lint_docs.check_paths()
            self.assertEqual(len(found), 1)
            self.assertIn("crates/c/src/lib.rs:1 names docs/reference/udp.md as a path", found[0])
            self.assertIn('doc_url!("reference/udp", "<section>")', found[0])

    def test_a_path_in_an_example_is_a_finding(self):
        with tempfile.TemporaryDirectory() as tmp:
            write(Path(tmp) / "crates" / "c" / "examples" / "e.rs",
                  'fn main() { eprintln!("see docs/how-to/run-the-driver.md#x"); }\n')
            with mock.patch.object(lint_docs, "ROOT", Path(tmp)), \
                    mock.patch.object(lint_docs, "message_sources", return_value=[]), \
                    mock.patch.object(lint_docs, "findings", []) as found:
                lint_docs.check_paths()
            self.assertEqual(len(found), 1, found)
            self.assertIn("crates/c/examples/e.rs:1 names docs/how-to/run-the-driver.md", found[0])


class Decisions(unittest.TestCase):
    def test_a_decisions_urls_are_not_read_since_it_is_not_edited(self):
        tmp = Path(tempfile.mkdtemp())
        write(tmp / "book" / "index.html", "<h1>Cavalry</h1>")
        write(tmp / "Cargo.toml", '[workspace.package]\nversion = "0.2.0"\n')
        adr = write(tmp / "docs" / "decisions" / "0001-a.md",
                    f"{lint_docs.BOOK}0.1.0/reference/gone.html#x\n")
        with mock.patch.object(lint_docs, "ROOT", tmp), mock.patch.object(lint_docs, "DECISIONS", adr.parent), \
                mock.patch.object(lint_docs, "message_sources", return_value=[]), \
                mock.patch.object(lint_docs, "link_sources", return_value=[adr]), \
                mock.patch.object(lint_docs, "findings", []) as found:
            lint_docs.check_urls(tmp / "book")
        self.assertEqual(found, [])


class BuiltLinks(unittest.TestCase):
    def test_every_link_of_the_built_book_names_a_file_of_it_and_an_id_of_that_page(self):
        book = Path(tempfile.mkdtemp()) / "book"
        write(book / "glossary.html", '<h1 id="glossary">Glossary</h1>')
        write(book / "css" / "a.css", "")
        write(book / "tutorials" / "t.html",
              '<link href="../css/a.css"><a href="../glossary.html#glossary">ok</a>'
              '<a href="#here">ok</a><h2 id="here"></h2><a href="https://example.com/x">out</a>'
              '<a href="../glossary.html#gone">anchor</a>')
        write(book / "index.html", '<a href="../glossary.html">one level too high</a><a href="glossary.html">ok</a>')
        write(book / "404.html", '<base href="/"><a href="/">root</a><a href="/glossary.html">root page</a>')
        write(book.parent / "outside.html", "")
        write(book / "escape.html", '<a href="../outside.html">leaves the book</a>')
        with mock.patch.object(lint_docs, "findings", []) as found:
            n = lint_docs.check_built_links(book)
        self.assertEqual(n, 10)
        self.assertEqual(sorted(found), [
            "urls: the built book's escape.html links ../outside.html, which is no file of the book",
            "urls: the built book's index.html links ../glossary.html, which is no file of the book",
            "urls: the built book's tutorials/t.html links ../glossary.html#gone, whose page has no id gone",
        ])


class Urls(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.book = self.tmp / "book"
        write(self.book / "index.html", "<h1>Cavalry</h1>")
        write(self.book / "reference" / "udp.html",
              '<h2 id="the-sender">The sender</h2><h2 id="whats-new-in-11">What\'s new</h2>')
        write(self.tmp / "Cargo.toml", '[workspace.package]\nversion = "0.1.0"\n')

    def run_check(self, rust: str, written: str = "") -> list[str]:
        write(self.tmp / "crates" / "c" / "src" / "lib.rs", rust)
        page = write(self.tmp / "docs" / "page.md", written)
        with mock.patch.object(lint_docs, "ROOT", self.tmp), \
                mock.patch.object(lint_docs, "message_sources", return_value=[]), \
                mock.patch.object(lint_docs, "link_sources", return_value=[page]), \
                mock.patch.object(lint_docs, "findings", []) as found:
            lint_docs.book_ids.cache_clear()
            lint_docs.check_urls(self.book)
        return found

    def test_a_section_mdbook_wrote_passes_on_one_line_or_over_several(self):
        self.assertEqual(self.run_check(
            'const A: &str = doc_url!("reference/udp", "the-sender");\n'
            'const B: &str = doc_url!(\n    "reference/udp",\n    "whats-new-in-11",\n);\n'
            'const C: &str = doc_url!("reference/udp");\n'), [])

    def test_an_id_mdbook_did_not_write_is_a_finding_with_the_one_it_did(self):
        found = self.run_check('const A: &str = doc_url!("reference/udp", "whats-new-in-1-1");\n')
        self.assertEqual(len(found), 1)
        self.assertIn("names reference/udp#whats-new-in-1-1, which is no id of that page", found[0])
        self.assertIn("mdBook wrote whats-new-in-11", found[0])

    def test_a_page_the_book_does_not_hold_is_a_finding(self):
        found = self.run_check('const A: &str = doc_url!("reference/gone", "x");\n')
        self.assertEqual(found, ["urls: crates/c/src/lib.rs:1 names the page reference/gone, "
                                 "which the book has no reference/gone.html for"])

    def test_a_url_written_out_names_this_trees_version_and_a_section_of_the_book(self):
        book = lint_docs.BOOK
        self.assertEqual(self.run_check("", f"see {book}0.1.0/reference/udp.html#the-sender\n"), [])
        found = self.run_check("", f"see {book}0.0.9/reference/udp.html#the-sender\n")
        self.assertEqual(len(found), 1)
        self.assertIn("names the book of 0.0.9; this tree is 0.1.0", found[0])
        self.assertEqual(self.run_check("", f"see {book}<version>/reference/udp.html#the-sender\n"), [])


    def test_a_section_joined_to_a_pages_constant_is_checked_and_one_at_run_time_is_a_finding(self):
        found = self.run_check(
            'const DOC: &str = cavalry_proto::doc_url!("reference/udp");\n'
            'fn a() { format!("see {DOC}#the-sender"); }\n'
            'fn b() { format!("see {DOC}#the-sendr"); }\n'
            'fn c(anchor: &str) { format!("see {DOC}#{anchor}"); }\n')
        self.assertEqual(len(found), 2, found)
        self.assertIn("lib.rs:3 names reference/udp#the-sendr, which is no id of that page", found[0])
        self.assertIn("lib.rs:4 joins a section to DOC at run time", found[1])

    def test_a_section_joined_to_a_constant_that_names_one_already_is_a_finding(self):
        found = self.run_check(
            'const DOC: &str = cavalry_proto::doc_url!("reference/udp", "the-sender");\n'
            'fn a() { format!("see {DOC}#whats-new-in-11"); }\n')
        self.assertEqual(len(found), 1, found)
        self.assertIn("lib.rs:2 joins a section to DOC, which names a section already", found[0])

    def test_a_section_joined_in_concat_is_checked(self):
        self.assertEqual(self.run_check(
            'const A: &str = concat!(doc_url!("reference/udp"), "#the-sender");\n'), [])
        found = self.run_check('const A: &str = concat!(doc_url!("reference/udp"), "#the-sendr");\n')
        self.assertEqual(len(found), 1, found)
        self.assertIn("lib.rs:1 names reference/udp#the-sendr, which is no id of that page", found[0])

    def test_an_id_that_is_no_heading_is_no_section(self):
        write(self.book / "reference" / "udp.html", '<h2 id="the-sender">x</h2><div id="mdbook-menu-bar"></div>')
        found = self.run_check('const A: &str = doc_url!("reference/udp", "mdbook-menu-bar");\n')
        self.assertEqual(len(found), 1, found)
        self.assertIn("names reference/udp#mdbook-menu-bar, which is no id of that page", found[0])

    def test_a_url_longer_than_the_c_abi_keeps_whole_is_a_finding(self):
        long = "a" * 80
        write(self.book / "reference" / "udp.html", f'<h2 id="{long}">x</h2>')
        found = self.run_check(f'const A: &str = doc_url!("reference/udp", "{long}");\n')
        self.assertEqual(len(found), 1, found)
        self.assertIn("the C ABI keeps a message's section whole up to 122 bytes of URL", found[0])


if __name__ == "__main__":
    unittest.main()
