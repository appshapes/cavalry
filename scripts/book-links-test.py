#!/usr/bin/env python3
"""Tests of scripts/book-links.py, the preprocessor that points a page's links out of
docs/ at GitHub in the built book (ADR 0197). `just test-scripts` runs it."""

from __future__ import annotations

import importlib.util
import json
import os
import subprocess
import sys
import unittest
from pathlib import Path

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("book_links", HERE / "book-links.py")
book_links = importlib.util.module_from_spec(spec)
spec.loader.exec_module(book_links)

GITHUB = "https://github.com/appshapes/cavalry"


class Outward(unittest.TestCase):
    def test_a_link_out_of_docs_is_the_file_on_github_at_the_ref_with_its_anchor(self):
        self.assertEqual(
            book_links.outward("../../README.md#without-rust", "how-to/install-cavalry.md", "v0.1.0"),
            f"{GITHUB}/blob/v0.1.0/README.md#without-rust")
        self.assertEqual(
            book_links.outward("../../spec/udp.md", "how-to/run-the-driver.md", "master"),
            f"{GITHUB}/blob/master/spec/udp.md")

    def test_a_directory_is_githubs_tree(self):
        self.assertEqual(book_links.outward("../../crates/", "how-to/x.md", "master"),
                         f"{GITHUB}/tree/master/crates")

    def test_a_link_inside_docs_an_address_and_an_anchor_are_left(self):
        for target in ("run-the-driver.md#when-it-does-not-work", "../reference/c-abi.md",
                       "#steps", "https://example.com/a", "mailto:a@example.com", "/abs", ""):
            self.assertEqual(book_links.outward(target, "how-to/x.md", "master"), target, target)

    def test_a_spec_pages_links_are_read_from_spec(self):
        # docs/reference/durable-log.md is `{{#include ../../spec/durable-log.md}}` alone.
        chapter = "reference/durable-log.md"
        self.assertEqual(book_links.spec_page(chapter), "spec/durable-log.md")
        self.assertEqual(book_links.outward("../docs/glossary.md", chapter, "master"), "../glossary.md")
        self.assertEqual(book_links.outward("../docs/decisions/0024-lay-out-the-durable-log.md#x", chapter,
                                            "master"), "../decisions/0024-lay-out-the-durable-log.md#x")
        self.assertEqual(book_links.outward("frame.md#the-header", chapter, "master"), "frame.md#the-header")
        self.assertEqual(book_links.outward("vectors/client-protocol.py", chapter, "v0.1.0"),
                         f"{GITHUB}/blob/v0.1.0/spec/vectors/client-protocol.py")
        self.assertEqual(book_links.outward("../README.md", chapter, "master"), f"{GITHUB}/blob/master/README.md")

    def test_a_page_that_is_not_one_include_of_a_spec_page_is_no_spec_page(self):
        self.assertIsNone(book_links.spec_page("how-to/run-the-driver.md"))
        self.assertIsNone(book_links.spec_page("reference/no-such-page.md"))

    def test_a_link_above_the_repository_is_left(self):
        self.assertEqual(book_links.outward("../../../elsewhere.md", "how-to/x.md", "master"),
                         "../../../elsewhere.md")


class Rewrite(unittest.TestCase):
    def test_links_in_prose_change_and_links_in_code_do_not(self):
        page = (
            "See [the README](../../README.md \"title\") and [run](run-the-driver.md).\n"
            "`[not a link](../../README.md)`\n"
            "```md\n[in a block](../../README.md)\n```\n"
            "[ref]: ../../spec/udp.md#the-sender\n"
        )
        self.assertEqual(
            book_links.rewrite(page, "how-to/x.md", "master"),
            f"See [the README]({GITHUB}/blob/master/README.md \"title\") and [run](run-the-driver.md).\n"
            "`[not a link](../../README.md)`\n"
            "```md\n[in a block](../../README.md)\n```\n"
            f"[ref]: {GITHUB}/blob/master/spec/udp.md#the-sender\n")


class Preprocessor(unittest.TestCase):
    def run_it(self, book, ref=None):
        env = dict(os.environ)
        env.pop("CAVALRY_BOOK_REF", None)
        if ref is not None:
            env["CAVALRY_BOOK_REF"] = ref
        p = subprocess.run([sys.executable, str(HERE / "book-links.py")], input=json.dumps([{"renderer": "html"}, book]),
                           capture_output=True, text=True, env=env, check=True)
        return json.loads(p.stdout)

    def test_every_chapter_below_another_is_read_at_the_ref_it_is_given_or_master(self):
        book = {"items": [{"Chapter": {"path": "how-to/a.md", "source_path": "how-to/a.md",
                                       "content": "[r](../../README.md)", "sub_items": [
                                           {"Chapter": {"path": "how-to/b.md", "source_path": "how-to/b.md",
                                                        "content": "[s](../../spec/frame.md)", "sub_items": []}}]}},
                          "Separator"]}
        tagged = self.run_it(book, "v0.1.0")
        self.assertEqual(tagged["items"][0]["Chapter"]["content"], f"[r]({GITHUB}/blob/v0.1.0/README.md)")
        self.assertEqual(tagged["items"][0]["Chapter"]["sub_items"][0]["Chapter"]["content"],
                         f"[s]({GITHUB}/blob/v0.1.0/spec/frame.md)")
        self.assertEqual(self.run_it(book)["items"][0]["Chapter"]["content"],
                         f"[r]({GITHUB}/blob/master/README.md)")

    def test_it_says_yes_to_every_renderer(self):
        p = subprocess.run([sys.executable, str(HERE / "book-links.py"), "supports", "html"])
        self.assertEqual(p.returncode, 0)


if __name__ == "__main__":
    unittest.main()
