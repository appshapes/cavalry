#!/usr/bin/env python3
"""Tests of `scripts/lint-names.py`, on made-up names (ADR 0203).

Run by `just test` through `test-scripts`. Python 3.9 standard library (ADR 0003).
"""

import importlib.util
import subprocess
import sys
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent


def load():
    spec = importlib.util.spec_from_file_location("lint_names", HERE / "lint-names.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class Names(unittest.TestCase):
    def setUp(self):
        self.lint = load()
        self.find = self.lint.finder(tuple((len(n), self.lint.digest(n)) for n in ("blorpo", "zqv")))

    def read(self, text, path="a.md"):
        return self.lint.read(path, text, self.find)

    def test_a_long_name_is_found_in_any_case_and_joined_to_other_words(self):
        for text in ("Blorpo", "BLORPO_DIR", "blorpo_header_t", "libblorpo", "BlorpoStat", "io.blorpo.x", "a-blorpo's"):
            with self.subTest(text=text):
                self.assertEqual(self.read("one\n" + text), ["a.md:2 names `blorpo`"])

    def test_a_short_name_is_found_as_a_whole_word_alone(self):
        self.assertEqual(self.read("uses ZQV, not"), ["a.md:1 names `zqv`"])
        self.assertEqual(self.read("azqvb zqvs blorp"), [])

    def test_an_ordinary_word_with_a_name_inside_is_passed_and_nothing_longer(self):
        self.lint.ORDINARY = {self.lint.digest("blorpology")}
        self.assertEqual(self.read("Blorpology"), [])
        self.assertEqual(self.read("blorpologyx"), ["a.md:1 names `blorpo`"])

    def test_a_path_is_read_and_so_is_a_file_that_is_not_text(self):
        self.assertEqual(self.read(None, "docs/why-not-blorpo.png"),
                         ["docs/why-not-blorpo.png: its file name names `blorpo`"])

    def test_a_line_has_one_finding_for_each_name(self):
        self.assertEqual(self.read("zqv blorpo Blorpo"), ["a.md:1 names `blorpo`", "a.md:1 names `zqv`"])

    def test_the_summarys_title_of_a_record_waits_and_its_other_lines_do_not(self):
        title = "- [0008. Adopt Blorpo's header](decisions/0008-adopt-a-header.md)"
        self.assertEqual(self.read(title, "docs/SUMMARY.md"), [])
        self.assertEqual(self.read("- [Why not Blorpo](explanation/why.md)", "docs/SUMMARY.md"),
                         ["docs/SUMMARY.md:1 names `blorpo`"])
        self.lint.WAITS = ()
        self.assertEqual(self.read(title, "docs/SUMMARY.md"), ["docs/SUMMARY.md:1 names `blorpo`"])

    def test_what_waits_is_a_directory_or_one_file(self):
        self.assertTrue(self.lint.held("spec/a.md", ("spec/",)))
        self.assertFalse(self.lint.held("specs.md", ("spec/",)))
        self.assertFalse(self.lint.held("crates/x/README.md", ("README.md",)))

    def test_the_digest_command_prints_an_entry_that_finds_the_word(self):
        ran = subprocess.run([sys.executable, str(HERE / "lint-names.py"), "--digest"], input="Blorpo\n", text=True,
                             capture_output=True, check=True)
        self.assertEqual(ran.stdout, f'    (6, "{self.lint.digest("blorpo")}"),\n')

    def test_every_entry_is_a_length_and_a_digest(self):
        for length, value in self.lint.NAMES:
            self.assertRegex(value, r"^[0-9a-f]{64}$")
            self.assertGreater(length, 2)


if __name__ == "__main__":
    unittest.main()
