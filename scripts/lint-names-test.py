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

    def test_a_phrase_is_found_as_its_words_in_a_row(self):
        self.lint.PHRASES = ((3, self.lint.digest("plain words limited")),)
        self.assertEqual(self.read("by Plain Words, Limited."), ["a.md:1 names `plain words limited`"])
        self.assertEqual(self.read("plain words are limited"), [])

    def test_a_phrase_broken_over_lines_is_found_at_the_line_it_begins_on(self):
        self.lint.PHRASES = ((3, self.lint.digest("plain words limited")),)
        for text in ("a\nby Plain\nWords, Limited.", "//! a\n//! by Plain Words,\n//! Limited, and", "a\nPlain\nwords\nlimited"):
            with self.subTest(text=text):
                self.assertEqual(self.read(text), ["a.md:2 names `plain words limited`"])
        self.assertEqual(self.read("by plain words\n\nLimited room"), [])
        self.assertEqual(self.read("words limited", "plain.md"), [])

    def test_a_phrase_does_not_run_over_a_line_that_is_passed(self):
        self.lint.PHRASES = ((3, self.lint.digest("plain words limited")),)
        self.assertEqual(self.lint.read("a.md", "plain words\nX\nlimited", self.find, {2}), [])

    NOTICE = ('X = 1\nSOURCE_NOTICE = (\n    "// From Blorpo.",\n    "// Changed.",\n)\n'
              'SOURCE_NOTICE_FILES = ("src/a.rs",)\nSOURCE_NOTICE_ENTRY = "Blorpo"\nY = "Blorpo"\n')

    def test_the_notice_passes_at_the_top_of_a_listed_file_and_nowhere_else(self):
        notice = self.lint.Notice(self.NOTICE)
        found = lambda path, text: self.lint.read(path, text, self.find, notice.passes(path, text))
        top = "// From Blorpo.\n// Changed.\n"
        self.assertEqual(found("src/a.rs", top + "\nfn a() {}\n"), [])
        self.assertEqual(found("src/a.rs", top + "// as Blorpo does\n"), ["src/a.rs:3 names `blorpo`"])
        self.assertEqual(found("src/a.rs", "\n" + top), ["src/a.rs:2 names `blorpo`"])
        self.assertEqual(found("src/b.rs", top), ["src/b.rs:1 names `blorpo`"])

    def test_the_notices_script_may_hold_the_text_and_no_more(self):
        notice = self.lint.Notice(self.NOTICE)
        path = self.lint.Notice.PATH
        self.assertEqual(self.lint.read(path, self.NOTICE, self.find, notice.passes(path, self.NOTICE)),
                         [f"{path}:8 names `blorpo`"])

    def test_a_licences_own_files_are_left_out_by_their_name_wherever_they_lie(self):
        for path in ("NOTICE", "crates/x/NOTICE", "crates/x/LICENSE", "clients/y/THIRD-PARTY-NOTICES.txt"):
            self.assertIn(Path(path).name, self.lint.LEAVES)
        self.assertNotIn(Path("docs/NOTICE.md").name, self.lint.LEAVES)

    def test_a_script_with_no_notice_passes_nothing(self):
        notice = self.lint.Notice("X = 1\n")
        self.assertEqual((notice.passes("src/a.rs", "// a\n"), notice.files), (set(), ()))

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
