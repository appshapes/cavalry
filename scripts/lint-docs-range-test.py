#!/usr/bin/env python3
"""Tests of the range `scripts/lint-docs.py` reads in a run that is neither a pull
request's nor a push's: at a branch it is the branch's own change, and at the default
branch or a tag the last commit (work item 479). And of a pull request's: it begins
at the merge base, so a change that lands on the base during the run is not read as
the pull request's (work item 568). And of what an Accepted record may change: its
file name and another record's in a path, and no word (ADR 0203); and, for a record of
`REWORDED`, the words that name another product and nothing of what the record is (work
item 811, whose last share takes `Reworded` away). In a made-up repository with a made-up
origin.

Run by `just test` through `test-scripts`. Python 3.9 standard library and `git`
(ADR 0003).
"""

import importlib.util
import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
KEYS = ("LINT_DOCS_RANGE", "GITHUB_EVENT_NAME", "GITHUB_REF", "GITHUB_EVENT_PATH", "GITHUB_BASE_REF")


def load():
    spec = importlib.util.spec_from_file_location("lint_docs", HERE / "lint-docs.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class Repository(unittest.TestCase):
    """A made-up repository, with `scripts/lint-docs.py` pointed at it."""

    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.root = Path(self.directory.name)
        self.kept = {key: os.environ.pop(key, None) for key in KEYS}
        self.git("init", "-q", "-b", "master")
        self.master = [self.commit("one"), self.commit("two")]
        self.git("update-ref", "refs/remotes/origin/master", self.master[-1])
        self.lint = load()
        self.lint.ROOT = self.root
        self.lint.REWORDED = frozenset()  # the list is of the real repository's records

    def tearDown(self):
        for key, value in self.kept.items():
            os.environ.pop(key, None)
            if value is not None:
                os.environ[key] = value
        self.directory.cleanup()

    def git(self, *args):
        return subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@example.org", *args], cwd=self.root,
                              check=True, capture_output=True, text=True).stdout.strip()

    def commit(self, name, text=None):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text or name + "\n", encoding="utf-8")
        self.git("add", name)
        self.git("commit", "-q", "-m", name)
        return self.git("rev-parse", "HEAD")


class Range(Repository):
    def picked(self, event, ref, default=None):
        os.environ["GITHUB_EVENT_NAME"] = event
        os.environ["GITHUB_REF"] = ref
        if default:
            path = self.root / "event.json"
            path.write_text(json.dumps({"repository": {"default_branch": default}}), encoding="utf-8")
            os.environ["GITHUB_EVENT_PATH"] = str(path)
        return self.lint.pick_range()

    def test_a_run_by_hand_at_a_branch_reads_the_branchs_own_change(self):
        """Two commits on the branch, the second of which edits what the first added:
        the range begins where the branch left `master`, not at the commit before."""
        self.git("switch", "-q", "-c", "work")
        self.commit("three")
        self.commit("four")
        for event in ("workflow_dispatch", "schedule"):
            self.assertEqual(self.picked(event, "refs/heads/work"), (self.master[-1], "HEAD"), event)

    def test_a_branch_that_is_behind_master_still_reads_its_own_change_alone(self):
        self.git("switch", "-q", "-c", "work", self.master[0])
        self.commit("three")
        self.assertEqual(self.picked("workflow_dispatch", "refs/heads/work"), (self.master[0], "HEAD"))

    def test_at_the_default_branch_it_reads_the_last_commit(self):
        for event in ("workflow_dispatch", "schedule"):
            self.assertEqual(self.picked(event, "refs/heads/master"), ("HEAD~1", "HEAD"), event)

    def test_the_default_branch_is_the_one_the_event_names(self):
        self.git("update-ref", "refs/remotes/origin/main", self.master[0])
        self.assertEqual(self.picked("workflow_dispatch", "refs/heads/master", default="main"), (self.master[0], "HEAD"))
        self.assertEqual(self.picked("workflow_dispatch", "refs/heads/main", default="main"), ("HEAD~1", "HEAD"))

    def test_at_a_tag_it_reads_the_last_commit(self):
        self.git("switch", "-q", "-c", "release")
        self.commit("three")
        self.assertEqual(self.picked("workflow_dispatch", "refs/tags/v0.1.0"), ("HEAD~1", "HEAD"))

    def test_a_branch_with_nothing_of_its_own_reads_the_last_commit(self):
        self.git("switch", "-q", "-c", "work")
        self.assertEqual(self.picked("workflow_dispatch", "refs/heads/work"), ("HEAD~1", "HEAD"))

    def test_a_checkout_without_the_default_branch_reads_the_last_commit(self):
        self.git("update-ref", "-d", "refs/remotes/origin/master")
        self.git("switch", "-q", "-c", "work")
        self.commit("three")
        self.assertEqual(self.picked("workflow_dispatch", "refs/heads/work"), ("HEAD~1", "HEAD"))

    def pull_request_merged_before_master_moved(self):
        """A pull request's run as GitHub makes it: the checkout is the merge of the
        branch into `master` as it was when the run began; then a change with a page
        under spec/ and its accepted ADR lands on `master` before the job fetches it."""
        self.git("switch", "-q", "-c", "work")
        self.commit("three")
        self.git("switch", "-q", "--detach", self.master[-1])
        self.git("merge", "-q", "--no-ff", "-m", "merge work into master", "work")
        merge = self.git("rev-parse", "HEAD")
        self.git("switch", "-q", "master")
        self.commit("spec/a-page.md")
        moved = self.commit("docs/decisions/0001-a-decision.md", "# 1. A decision\n\n- **Status:** Accepted\n")
        self.git("update-ref", "refs/remotes/origin/master", moved)
        self.git("switch", "-q", "--detach", merge)
        os.environ["GITHUB_BASE_REF"] = "master"
        return merge

    def test_a_pull_request_reads_from_the_merge_base(self):
        self.pull_request_merged_before_master_moved()
        self.assertEqual(self.picked("pull_request", "refs/pull/1/merge"), (self.master[-1], "HEAD"))
        self.assertEqual(self.picked("pull_request_target", "refs/pull/1/merge"), (self.master[-1], "HEAD"))
        self.assertEqual(self.lint.changed_files(self.master[-1], "HEAD"), ["three"])

    def test_a_change_that_lands_on_the_base_during_the_run_is_not_the_pull_requests(self):
        """Run 49157612768 of pull request 418: spec/ changed on `master` with its ADR
        after the merge was made, and the pull request touched neither. It gave
        "spec/ changed with no ADR" when the range was the base's tip against HEAD."""
        self.pull_request_merged_before_master_moved()
        os.environ["GITHUB_EVENT_NAME"] = "pull_request"
        os.environ["GITHUB_REF"] = "refs/pull/1/merge"
        self.lint.findings.clear()
        label, count = self.lint.check_change()
        self.assertEqual(self.lint.findings, [])
        self.assertEqual(count, 1, label)

    def test_a_pull_request_without_its_base_in_the_checkout_gets_the_finding_that_says_so(self):
        """As in a checkout of depth 1: the run goes on to its other checks and prints
        the finding that names LINT_DOCS_RANGE, instead of stopping at git's error."""
        self.git("update-ref", "-d", "refs/remotes/origin/master")
        os.environ["GITHUB_BASE_REF"] = "master"
        os.environ["GITHUB_EVENT_NAME"] = "pull_request"
        os.environ["GITHUB_REF"] = "refs/pull/1/merge"
        self.assertEqual(self.lint.pick_range(), ("origin/master", "HEAD"))
        self.lint.findings.clear()
        self.lint.check_change()
        self.assertEqual(self.lint.findings, ["change: base origin/master is not a commit; set LINT_DOCS_RANGE"])

    def test_a_set_range_is_read_as_given(self):
        os.environ["LINT_DOCS_RANGE"] = "HEAD~1..HEAD"
        self.assertEqual(self.picked("workflow_dispatch", "refs/heads/work"), ("HEAD~1", "HEAD"))

    RECORD = "# 0001. One\n\n- **Status:** Accepted\n\nSee [ADR 0002](0002-%s.md).\n"

    def changed_record(self, first, second):
        """The findings on a change of one Accepted record, each side a (path, text)."""
        self.git("rm", "-q", "--ignore-unmatch", "docs/decisions/0001-one.md")
        self.commit("docs/decisions/" + first[0], first[1])
        if first[0] != second[0]:
            self.git("rm", "-q", "docs/decisions/" + first[0])
        self.commit("docs/decisions/" + second[0], second[1])
        os.environ["LINT_DOCS_RANGE"] = "HEAD~1..HEAD"
        self.lint.findings.clear()
        self.lint.check_change()
        return self.lint.findings

    def renamed(self, text, after, old="0002-old.md", new="0002-new.md"):
        """The findings when 0001 goes from `text` to `after` in the change that renames 0002."""
        self.git("rm", "-q", "-r", "--ignore-unmatch", "docs/decisions")
        self.git("commit", "-q", "--allow-empty", "-m", "none")
        self.commit("docs/decisions/0001-one.md", text)
        self.commit("docs/decisions/" + old, "# 0002. Two\n\n- **Status:** Accepted\n")
        self.git("mv", "docs/decisions/" + old, "docs/decisions/" + new)
        self.commit("docs/decisions/0001-one.md", after)
        os.environ["LINT_DOCS_RANGE"] = "HEAD~1..HEAD"
        self.lint.findings.clear()
        self.lint.check_change()
        return self.lint.findings

    def test_an_accepted_record_may_follow_another_records_new_file_name(self):
        self.assertEqual(self.renamed(self.RECORD % "old", self.RECORD % "new"), [])

    def test_a_name_that_is_no_records_file_may_not_change(self):
        for before, after in (("bench/results/2026-11-08-ipc.md", "bench/results/2026-12-30-udp.md"),
                              ("`0002-do-it.md`", "`0002-do-not-do-it.md`"), ("0002-old.md", "0002-other.md")):
            with self.subTest(before=before):
                found = self.renamed(self.RECORD % "old" + before + "\n", self.RECORD % "new" + after + "\n")
                self.assertEqual(len(found), 1)

    def test_a_records_file_name_and_its_number_alone_are_not_one(self):
        """A number in the text is a word, and a record's file name is not one: neither
        may become the other, for a renamed record or one that is not."""
        for before, after in (("ADR 0002", "ADR 0002-new.md"), ("ADR 0002-old.md", "ADR 0002"),
                              ("`0001-one.md`", "`0001`"), ("`0001`", "`0001-one.md`")):
            with self.subTest(before=before, after=after):
                found = self.renamed(self.RECORD % "old" + before + "\n", self.RECORD % "new" + after + "\n")
                self.assertEqual(len(found), 1)

    def test_an_accepted_record_may_not_name_another_record_or_change_a_word(self):
        """Records 0002 and 0003 are at both ends, so that each path names a record's file."""
        for number, title in (("0002", "Two"), ("0003", "Three")):
            self.commit(f"docs/decisions/{number}-old.md", f"# {number}. {title}\n\n- **Status:** Accepted\n")
        text = self.RECORD % "old"
        for after in (text.replace("0002-old", "0003-old"), text.replace("See", "Read")):
            with self.subTest(after=after):
                found = self.changed_record(("0001-one.md", text), ("0001-one.md", after))
                self.assertEqual(len(found), 1)
                self.assertIn("was Accepted at HEAD~1 and changed beyond its Status line", found[0])

    def test_a_renamed_record_is_still_read_against_its_own_words(self):
        text = self.RECORD % "old"
        self.assertEqual(self.changed_record(("0001-one.md", text), ("0001-uno.md", text)), [])
        self.git("rm", "-q", "docs/decisions/0001-uno.md")
        found = self.changed_record(("0001-one.md", text), ("0001-uno.md", text.replace("See", "Read")))
        self.assertEqual(len(found), 1)
        self.assertIn("docs/decisions/0001-uno.md was Accepted", found[0])


class Specification(Repository):
    """A change to spec/ comes with a record that the change itself brings to Accepted."""

    def findings_of(self, record):
        path = "docs/decisions/0001-one.md"
        before = "# 0001. Wait, as Blorpo\n\n- **Status:** Accepted\n"
        self.lint.REWORDED = frozenset(("0001",))
        names = self.lint.script("lint-names")
        names.NAMES = ((6, names.digest("blorpo")),)
        self.lint.UNWORDED = self.commit(path, before)
        (self.root / "spec").mkdir(exist_ok=True)
        (self.root / "spec/a.md").write_text("a\n", encoding="utf-8")
        self.git("add", "spec")
        self.commit(*record)
        os.environ["LINT_DOCS_RANGE"] = "HEAD~1..HEAD"
        self.lint.findings.clear()
        self.lint.check_change()
        return self.lint.findings

    def test_a_new_accepted_record_answers_for_it(self):
        self.assertEqual(self.findings_of(("docs/decisions/0002-two.md", "# 0002. Two\n\n- **Status:** Accepted\n")), [])

    def test_a_page_that_is_no_record_does_not(self):
        self.assertEqual(len(self.findings_of(("docs/decisions/notes.md", "- **Status:** Accepted\n"))), 1)

    def test_an_old_record_that_was_reworded_does_not(self):
        found = self.findings_of(("docs/decisions/0001-one.md", "# 0001. Wait\n\n- **Status:** Accepted\n"))
        self.assertEqual(len(found), 1, found)
        self.assertIn("a record that was there before the change does not count", found[0])


class Titles(Repository):
    """docs/SUMMARY.md lists a decision record under the record's own title."""

    def listed(self, title):
        self.lint.SUMMARY = self.root / "docs/SUMMARY.md"
        self.lint.DECISIONS = self.root / "docs/decisions"
        self.lint.DECISIONS.mkdir(parents=True, exist_ok=True)
        (self.lint.DECISIONS / "0001-one.md").write_text("# 0001. Wait `n` times\n\n- **Status:** Accepted\n")
        self.lint.SUMMARY.write_text(f"- [{title}](decisions/0001-one.md)\n")
        self.lint.findings.clear()
        self.lint.check_adrs()
        return self.lint.findings

    def test_the_title_there_is_the_records(self):
        self.assertEqual(self.listed("0001. Wait `n` times"), [])
        found = self.listed("0001. Wait")
        self.assertEqual(len(found), 1)
        self.assertIn("- [0001. Wait `n` times](decisions/0001-one.md)", found[0])


class Reworded(Repository):
    """The one edit of an Accepted record's words (ADR 0203, "The two steps"), on a made-up
    name. 0001 and 0004 are on the list, 0005 is not."""

    BEFORE = """# %s. Copy Blorpo's rule

- **Status:** Accepted
- **Date:** 2026-10-09
- **Supersedes:** ADR 0002, a departure
  from Blorpo

## Context

Blorpo waits 10 s (ADR 0003).

There is no key to turn
it off, and it costs 600 ns.

## Decision

Wait 5 s, as Blorpo 1.44 does.

- **Wait for good, as Blorpo.** Lost.
- **Never wait.** Lost: it spins.

### Detail

See `docs/decisions/0002-old.md`.
"""
    AFTER = """# %s. Wait before a retry

- **Status:** Accepted
- **Date:** 2026-10-09
- **Supersedes:** ADR 0002

## Context

The wait is bounded (ADR 0003).

There is no key to turn it off,
and it costs 600 ns.

## Decision

Wait 5 s.

- **Never wait.** Lost: it spins.

### Detail

See `docs/decisions/0002-old.md`.
"""

    def setUp(self):
        super().setUp()
        self.names = self.lint.script("lint-names")
        self.names.NAMES = ((6, self.names.digest("blorpo")),)
        self.lint.REWORDED = frozenset(("0001", "0004"))
        self.lint.ALSO_REWORDED = frozenset()
        for number in ("0002", "0003"):
            self.commit(f"docs/decisions/{number}-old.md", f"# {number}. Old\n\n- **Status:** Accepted\n")

    def edit(self, after, before=None, number="0001"):
        """The findings when a record goes from `before`, its text at UNWORDED, to `after`."""
        path = f"docs/decisions/{number}-one.md"
        self.lint.UNWORDED = self.commit(path, before or self.BEFORE % number)
        return self.again(after, path)

    def again(self, after, path="docs/decisions/0001-one.md"):
        self.commit(path, after)
        os.environ["LINT_DOCS_RANGE"] = "HEAD~1..HEAD"
        self.lint.findings.clear()
        self.lint.check_change()
        return self.lint.findings

    def broken(self, old, new, what):
        after = self.AFTER % "0001"
        self.assertEqual(after.count(old), 1, old)
        with self.subTest(old=old, new=new):
            found = self.edit(after.replace(old, new))
            self.assertTrue(any(what in finding for finding in found), found)

    def test_a_listed_record_may_lose_a_name_with_its_title_and_be_wrapped_again(self):
        self.assertEqual(self.edit(self.AFTER % "0001"), [])

    def test_a_record_that_is_not_on_the_list_may_not(self):
        found = self.edit(self.AFTER % "0005", number="0005")
        self.assertEqual(len(found), 1)
        self.assertIn("changed beyond its Status line", found[0])

    HELD = "a passage that named no product changed, moved or went"

    def test_a_passage_that_named_no_product_stands(self):
        self.broken("no key to turn", "a key to turn", self.HELD)
        self.broken("600 ns", "250 ns", self.HELD)
        self.broken("There is no key to turn it off,\nand it costs 600 ns.\n\n", "", self.HELD)
        self.broken("Lost: it spins", "Chosen: it spins", self.HELD)

    def test_the_number_the_date_the_status_and_the_headings_stand(self):
        self.assertIn("its number in the title", self.edit(self.AFTER % "0004")[0])
        for old, new in (("2026-10-09", "2026-10-10"), ("Status:** Accepted", "Status:** Rejected"),
                         ("### Detail\n\n", ""), ("## Decision", "## Choice"), ("### Detail", "## Detail"),
                         ("## Decision", "    ## Decision")):
            self.broken(old, new, self.HELD)
        swapped = (self.AFTER % "0001").replace("## Context", "@").replace("## Decision", "## Context")
        self.assertTrue(any(self.HELD in f for f in self.edit(swapped.replace("@", "## Decision"))))

    def test_a_title_that_named_no_product_stands(self):
        plain = (self.BEFORE % "0001").replace("Copy Blorpo's rule", "Wait before a retry")
        found = self.edit((self.AFTER % "0001").replace("Wait before a retry", "Never wait"), before=plain)
        self.assertTrue(any(self.HELD in f for f in found), found)

    def test_a_line_at_the_top_keeps_its_label(self):
        self.broken("**Supersedes:** ADR 0002", "**Amends:** ADR 0002", "a label of the list at its top changed")

    def test_no_passage_is_added(self):
        self.broken("Wait 5 s.\n", "Wait 5 s.\n\nOr do not.\n\nAs you like.\n", "it gained a passage: 'As you like.'")
        self.broken("it spins.\n", "it spins.\n\n<!--\n", "it gained a passage: '<!--'")

    KIND = "a passage became one of another kind"

    def test_a_passage_stays_what_it_was_on_the_page(self):
        """Each of these would change how the passages after it read, which stand."""
        for new in ("## Decision", "- **Chosen:**", "    It is bounded.", "| Chosen |", "> Withdrawn:", "1. Chosen:",
                    "---"):
            self.broken("The wait is bounded (ADR 0003).\n", new + "\n", self.KIND)
        self.broken("The wait is bounded (ADR 0003).\n", "```\n", self.HELD)
        self.broken("Wait 5 s.\n", "Wait 5 s.\n\n## Decision\n", self.KIND)
        self.broken("Wait 5 s.\n", "Wait 5 s.\n---\n", self.KIND)

    LIST = """
1. **One.** Blorpo's.
2. **Two.** Blorpo's.
   - Under two.
3. **Three.** Ours.
"""

    def test_an_item_that_others_stand_under_or_count_from_does_not_go(self):
        before = self.BEFORE % "0001" + self.LIST
        kept = self.AFTER % "0001" + self.LIST.replace(" Blorpo's", " His")
        self.assertEqual(self.edit(kept, before=before), [])
        found = self.edit(kept.replace("2. **Two.** His.\n", ""), before=before)
        self.assertTrue(any("other numbers" in f for f in found), found)
        found = self.edit(self.AFTER % "0001" + "\n   - Under two.\n3. **Three.** Ours.\n", before=before)
        self.assertTrue(any("stands under: '- Under two.'" in f for f in found), found)

    def test_a_wrapped_line_that_begins_with_a_number_is_no_item(self):
        blocks = self.lint.blocks
        self.assertEqual(blocks("At most\n16384. The rest"), ["At most 16384. The rest"])
        self.assertEqual(blocks("- At most\n  7. The rest"), ["- At most 7. The rest"])
        self.assertEqual(blocks("1. a\n2. b\n   - c\n3. d"), ["1. a", "2. b", "   - c", "3. d"])

    def test_the_script_shows_a_passage_that_leads_to_a_list(self):
        find = self.names.finder(self.names.NAMES)
        pairs, _ = self.lint.stretches("0001-one.md", "Blorpo's clients:\n\n- C does.\n", "The clients:\n\n- C does.\n",
                                       lambda t: bool(self.names.read("", t, find)))
        self.assertEqual(self.reworded_script().left(pairs, self.lint),
                         ["list: \"Blorpo's clients:\" is now 'The clients:', before '- C does.'"])

    def test_a_passage_gains_no_html(self):
        self.broken("Wait 5 s.\n", "<!--\n", "gained an HTML tag or comment: <!--")
        self.broken("Wait 5 s.\n", "Wait 5 s.\n<!--\n", "gained an HTML tag or comment: <!--")
        self.broken("Wait 5 s.\n", "<details><summary>Withdrawn</summary>\n",
                    "gained an HTML tag or comment: </summary <details <summary")
        self.assertEqual(self.edit((self.AFTER % "0001").replace("Wait 5 s.", "Wait 5 s (<https://a.example>).")), [])

    def test_a_passage_gains_no_number_from_another_passage(self):
        """10 is in the record, in another passage; 7 is nowhere in it."""
        self.broken("Wait 5 s", "Wait 10 s", "a passage gained a number: 10")
        self.broken("Wait 5 s", "Wait 7 s", "a passage gained a number: 7")

    def test_the_64_of_a_type_is_no_number(self):
        self.assertEqual(self.edit((self.AFTER % "0001").replace("Wait 5 s", "Wait an `i64`")), [])

    def test_a_listed_record_cites_what_it_cited(self):
        self.broken(" (ADR 0003)", "", "cites changed: 0003")

    def test_a_listed_record_keeps_no_name_and_none_of_two_words_over_a_line_break(self):
        self.broken("The wait is bounded", "Blorpo waits", "it still names a product")
        self.names.PHRASES = ((2, self.names.digest("plain words")),)
        self.broken("The wait is", "The plain\nwords are", "it still names a product")

    def test_a_second_edit_is_read_against_the_first_text(self):
        """An edit after the rewording landed: a passage may come back as it was, and what
        named no product still stands."""
        lost = "There is no key to turn it off,\nand it costs 600 ns.\n\n"
        self.assertEqual(len(self.edit((self.AFTER % "0001").replace(lost, ""))), 1)
        self.assertEqual(self.again(self.AFTER % "0001"), [])
        self.assertIn(self.HELD, self.again((self.AFTER % "0001").replace("600 ns", "250 ns"))[0])

    def test_a_passage_on_the_second_list_may_change_and_adds_no_number(self):
        block = "There is no key to turn it off, and it costs 600 ns."
        self.lint.ALSO_REWORDED = frozenset({("0001", self.lint.digest(block))})
        self.assertEqual(self.edit((self.AFTER % "0001").replace("There is no key", "No key is there")), [])
        self.broken("600 ns", "250 ns", "a passage gained a number: 250")

    def test_a_path_in_a_listed_record_may_follow_another_records_new_file_name(self):
        self.lint.UNWORDED = self.commit("docs/decisions/0001-one.md", self.BEFORE % "0001")
        self.git("mv", "docs/decisions/0002-old.md", "docs/decisions/0002-new.md")
        self.assertEqual(self.again((self.AFTER % "0001").replace("0002-old", "0002-new")), [])

    def test_a_listed_records_status_may_change_alone_as_any_records(self):
        text = self.BEFORE % "0001"
        self.assertEqual(self.edit(text.replace("Status:** Accepted", "Status:** Superseded by 0002")), [])

    def test_a_listed_record_that_was_not_accepted_is_not_read(self):
        before = (self.BEFORE % "0001").replace("Status:** Accepted", "Status:** Rejected")
        self.assertEqual(self.edit("# 0001. Another\n\n- **Status:** Rejected\n", before=before), [])

    def test_without_the_first_text_the_finding_says_what_to_fetch(self):
        self.commit("docs/decisions/0001-one.md", self.BEFORE % "0001")
        self.lint.UNWORDED = "0" * 40
        self.assertIn("git fetch --unshallow", self.again(self.AFTER % "0001")[0])

    def reworded_script(self):
        spec = importlib.util.spec_from_file_location("reworded", HERE / "reworded.py")
        script = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(script)
        return script

    def test_the_script_says_where_passages_are_fewer_and_which_numbers_left(self):
        """A decision whose own sentence named the product can go whole, and the gate lets it."""
        after = (self.AFTER % "0001").replace("Wait 5 s.\n\n", "")
        self.assertEqual(self.edit(after), [])
        find = self.names.finder(self.names.NAMES)
        pairs, lost = self.lint.stretches("0001-one.md", self.BEFORE % "0001", after,
                                          lambda t: bool(self.names.read("", t, find)))
        self.assertEqual(lost, [])
        self.assertEqual(self.reworded_script().left(pairs, self.lint), [
            "numbers: 10: from 'Blorpo waits 10 s (ADR 0003).'",
            "fewer: 2 passage(s), now 0: 'Wait 5 s, as Blorpo 1.44 does.' / '- **Wait for good, as Blorpo.** Lost.'",
            "numbers: 5 1.44: from 'Wait 5 s, as Blorpo 1.44 does.'"])

    def test_the_script_lists_a_sentence_of_our_own_that_went_with_a_name(self):
        script = self.reworded_script()
        find = self.names.finder(self.names.NAMES)
        before = ["Blorpo waits 10 s. We wait 5 s, since a member answers within 2 s. The wait is bounded."]
        self.assertEqual(script.gone(before, "The wait\nis bounded.", lambda t: bool(self.names.read("", t, find))),
                         ["We wait 5 s, since a member answers within 2 s."])

    def test_the_list_is_of_records_there_are_and_goes_when_none_of_them_names_a_product(self):
        lint = load()
        self.assertEqual(sorted(lint.REWORDED - {name[:4] for name in lint.record_names(None)}), [])
        names = lint.script("lint-names")
        find = names.finder(names.NAMES)
        left = [p.name for p in (HERE.parent / "docs/decisions").glob("[0-9]*.md")
                if p.name[:4] in lint.REWORDED and names.read(p.name, p.read_text(encoding="utf-8"), find)]
        self.assertTrue(left, "no record of REWORDED names a product now: take away REWORDED, reworded and what "
                              "only they use from scripts/lint-docs.py, with this class (work item 811)")


if __name__ == "__main__":
    unittest.main()
