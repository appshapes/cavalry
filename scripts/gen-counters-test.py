#!/usr/bin/env python3
"""Tests of gen-counters.py's reading of the counters that a sentence names: a `doc` or
a `doctor` sentence of counters.toml that names a counter the file does not hold is
refused, and a path, a file's name and a family written with a star are not read as
counters. The repository's own counters.toml passes. No network. Standard library only;
`just test-scripts` runs it.

    python3 scripts/gen-counters-test.py
"""
import importlib.util
import sys
import unittest
from pathlib import Path

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("gen_counters", HERE / "gen-counters.py")
gen_counters = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gen_counters)


def counter(name, doc="What a change in the value means.", doctor=""):
    return {"id": 0, "name": name, "kind": "counter", "scope": "static", "doc": doc,
            "doctor": doctor}


class Named(unittest.TestCase):
    def refused(self, counters):
        with self.assertRaises(gen_counters.Fail) as raised:
            gen_counters.check_named(counters)
        return str(raised.exception)

    def test_a_sentence_that_names_counters_of_the_file_passes(self):
        gen_counters.check_named([
            counter("recording.write_failed"),
            counter("driver.registry_full"),
            counter("cluster.snapshots_failed",
                    doc="A snapshot given up; see recording.write_failed.",
                    doctor="Check driver.registry_full, then recording.write_failed."),
        ])

    def test_a_doctor_sentence_that_names_no_counter_is_refused_with_the_name(self):
        message = self.refused([
            counter("recording.write_failed"),
            counter("cluster.snapshots_failed",
                    doctor="Check recording.write_failures for a disk that refuses writes."),
        ])
        self.assertIn("[[counter]] 2 ('cluster.snapshots_failed')", message)
        self.assertIn("its doctor names `recording.write_failures`", message)
        self.assertIn("no [[counter]] has that name", message)

    def test_a_doc_sentence_is_read_as_a_doctor_sentence_is(self):
        message = self.refused([
            counter("recording.write_failed", doc="Counted with recording.sync_failures."),
        ])
        self.assertIn("its doc names `recording.sync_failures`", message)

    def test_a_name_at_a_sentences_end_is_read_without_the_full_stop(self):
        gen_counters.check_named([
            counter("recording.write_failed"),
            counter("cluster.snapshots_failed", doctor="See recording.write_failed."),
        ])
        message = self.refused([
            counter("recording.write_failed"),
            counter("cluster.snapshots_failed", doctor="See recording.write_failures."),
        ])
        self.assertIn("`recording.write_failures`", message)

    def test_a_longer_name_is_not_passed_for_the_counter_it_begins_with(self):
        message = self.refused([
            counter("recording.write_failed"),
            counter("cluster.snapshots_failed", doctor="See recording.write_failed_twice."),
        ])
        self.assertIn("`recording.write_failed_twice`", message)

    def test_a_path_a_files_name_and_a_family_are_no_counters(self):
        gen_counters.check_named([
            counter("cluster.elections",
                    doc="Elections begun (spec/cluster.md, Counters; docs/reference/counters.md)."),
            counter("counters.allocated", doc="Read from counters.toml, as counters.md says."),
            counter("receiver.dropped_runt",
                    doctor="The driver's receiver.dropped_* counters say which."),
        ])

    def test_a_word_of_another_component_is_no_counter(self):
        # `i.e`, a method of a type, a version: nothing a counter's name begins with.
        gen_counters.check_named([
            counter("cluster.elections",
                    doc="An election, i.e. a ballot, of version 1.2 and module.rs."),
        ])

    def test_the_repositorys_own_file_passes(self):
        doc = gen_counters.load(gen_counters.SOURCE.read_text(encoding="utf-8"))
        gen_counters.check_named(doc["counter"])
        self.assertGreater(len(doc["counter"]), 100)


class PagesOfTheBook(unittest.TestCase):
    """A counter's text that names a page of the book as a path: a URL in the Rust, which
    `cavalry doctor` prints, and a link on the reference page (ADR 0197)."""

    def test_a_text_with_no_page_is_one_literal(self):
        self.assertEqual(gen_counters.rust_text('a "quoted" text'), '"a \\"quoted\\" text"')

    def test_a_page_and_its_section_are_doc_url_between_the_texts_literals(self):
        self.assertEqual(
            gen_counters.rust_text("which docs/how-to/run-a-cluster.md#when-it-does-not-work explains."),
            'concat!("which ", cavalry_proto::doc_url!("how-to/run-a-cluster", '
            '"when-it-does-not-work"), " explains.")')

    def test_a_page_alone_and_a_page_at_either_end_leave_no_empty_literal(self):
        self.assertEqual(gen_counters.rust_text("docs/reference/counters.md"),
                         'concat!(cavalry_proto::doc_url!("reference/counters"))')
        self.assertEqual(gen_counters.rust_text("see docs/how-to/promote-a-standby.md"),
                         'concat!("see ", cavalry_proto::doc_url!("how-to/promote-a-standby"))')

    def test_a_path_of_another_tree_is_no_page_of_the_book(self):
        for text in ("spec/cluster.md, Counters", "../docs/reference/counters.md",
                     "the file docs/notes.md"):
            self.assertEqual(gen_counters.rust_text(text), gen_counters.rust_str(text), text)

    def test_the_page_links_the_path_from_docs_reference(self):
        self.assertEqual(
            gen_counters.md_cell("see docs/how-to/run-a-cluster.md#when-it-does-not-work | now"),
            "see [docs/how-to/run-a-cluster.md#when-it-does-not-work]"
            "(../how-to/run-a-cluster.md#when-it-does-not-work) \\| now")
        self.assertEqual(gen_counters.md_cell("docs/reference/counters.md, State machines"),
                         "[docs/reference/counters.md](../reference/counters.md), State machines")


if __name__ == "__main__":
    unittest.main()
